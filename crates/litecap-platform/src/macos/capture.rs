//! Screen capture.
//!
//! **ScreenCaptureKit wherever it can be.** `SCScreenshotManager`, the one-shot
//! capture API, arrived in macOS 14; on 13 the class does not exist at all, so
//! that system is served by the deprecated `CGDisplayCreateImage` instead.
//!
//! That fallback carries a trap severe enough to have kept it out of this file
//! entirely until macOS 13 became a supported target: **without Screen
//! Recording permission it does not fail.** It *succeeds*, and returns an image
//! containing only the desktop wallpaper, every other application's windows
//! removed. A screenshot tool that silently hands back a blank desktop is worse
//! than one that says it cannot capture.
//!
//! So the legacy path is gated on the preflight *before* the call, and refuses
//! rather than guesses — the one place in this app where the preflight is
//! allowed to veto an attempt. See `capture_with_cg`. ScreenCaptureKit needs no
//! such gate: it reports its own failures honestly, which is why the modern
//! path still tries first and asks questions afterwards.
//!
//! Each display is captured separately, at its own native pixel density, and
//! becomes one [`Tile`]. That is the whole reason [`litecap_core::frame`] exists:
//! a Retina laptop next to a 1x monitor has no single pixel grid to capture
//! into.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2::{AnyThread, MainThreadMarker};
use objc2_core_foundation::{CFRetained, CFRunLoop};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};

use litecap_core::frame::{Frame, Tile};
use litecap_core::geom::VirtualDesktop;
use litecap_core::image::Bgra8;

use super::cg::cgimage_to_bgra;
use super::monitors;
use super::permission;
use crate::{PlatformError, Result};

thread_local! {
    /// What ScreenCaptureKit last complained about.
    ///
    /// Its errors arrive on a completion handler, far from the call that has
    /// to explain the failure, so the message is parked here on the way past.
    static LAST_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn note_error(error: *mut NSError) {
    let message = if error.is_null() {
        None
    } else {
        Some(unsafe { &*error }.localizedDescription().to_string())
    };
    LAST_ERROR.with(|slot| *slot.borrow_mut() = message);
}

fn last_error() -> Option<String> {
    LAST_ERROR.with(|slot| slot.borrow().clone())
}

/// How long to wait for an asynchronous ScreenCaptureKit call.
///
/// Generous, because it is only ever hit when something is wrong; the run loop
/// is pumped while waiting so the wait cannot deadlock the main thread.
const SCK_TIMEOUT: Duration = Duration::from_secs(4);

/// Capture every display into one [`Frame`].
pub(crate) fn capture_desktop(mtm: MainThreadMarker, _desktop: &VirtualDesktop) -> Result<Frame> {
    // Deliberately no permission gate here. The preflight answers from a cache
    // fixed at process start, so letting it veto the attempt would refuse
    // captures that would have worked. Try first; explain afterwards.
    let displays = monitors::displays(mtm)?;

    // macOS 13 has no `SCScreenshotManager`. Its fallback is only safe behind
    // the preflight, so unlike the modern path it must be asked first -- see
    // the module comment for why this one gate is not the mistake it looks
    // like. Checked once for the whole desktop rather than per display: the
    // permission is a property of the process.
    let legacy = !has_screenshot_manager();
    if legacy && permission::check() == permission::Access::Denied {
        // Raise the system prompt before refusing.
        //
        // Without this the gate is a deadlock, and it shipped as one: nothing
        // on the macOS 13 path ever prompts (CGDisplayCreateImage does not,
        // and the gate stops it being called anyway), TCC only lists an app
        // once its prompt has been answered, so the app never appears in
        // System Settings and the permission can never be granted. The user
        // is left pressing the hotkey against a permission list that does not
        // contain LiteCap. See `permission`.
        //
        // The answer is not read: a "yes" still does not help this process,
        // because TCC decided at launch. Either way the capture fails here and
        // `report_error` offers the relaunch, exactly as on macOS 14+.
        permission::request();
        return Err(permission::explain_failure(None));
    }

    // Fetching the shareable content once and reusing it keeps a multi-display
    // capture to a single round trip through ScreenCaptureKit.
    let content = if legacy {
        None
    } else {
        shareable_content(&displays)
    };

    let mut tiles = Vec::with_capacity(displays.len());
    for display in &displays {
        let (pixel_width, pixel_height) = display.monitor.pixel_size();
        if pixel_width == 0 || pixel_height == 0 {
            continue;
        }

        let image = if legacy {
            capture_with_cg(display.display_id)
        } else {
            content
                .as_ref()
                .and_then(|c| sck_display(c, display.display_id))
                .and_then(|sc| capture_with_sck(&sc, pixel_width, pixel_height))
        }
        // The permission module turns the failure into something the user
        // can act on, using whatever ScreenCaptureKit said went wrong.
        .ok_or_else(|| permission::explain_failure(last_error()))?;

        // The density is derived from the pixels actually returned rather than
        // from what the display claimed, so a tile can never disagree with its
        // own image.
        let scale = if display.monitor.bounds.width > 0 {
            (image.width() as i64 * 100 / display.monitor.bounds.width as i64) as u32
        } else {
            100
        };
        tiles.push(Tile {
            bounds: display.monitor.bounds,
            pixel_scale_percent: scale.max(1),
            image,
        });
    }

    if tiles.is_empty() {
        return Err(PlatformError::Os {
            what: "no display could be captured",
            code: 0,
        });
    }
    Ok(Frame::new(tiles))
}

// --- ScreenCaptureKit -------------------------------------------------------

/// Which displays there are and how big each one is: the thing that decides
/// whether ScreenCaptureKit's answer is still good.
type LayoutKey = Vec<(u32, i32, i32)>;

/// A cached answer, and the layout it was asked about.
type CachedContent = (LayoutKey, Retained<SCShareableContent>);

thread_local! {
    /// The last answer from ScreenCaptureKit, and the display layout it was
    /// asked about.
    ///
    /// Enumerating shareable content costs about 40 ms — a quarter of the time
    /// between pressing the hotkey and the screen freezing — and the answer
    /// only changes when the displays do. It is kept until the layout differs,
    /// which covers a monitor being plugged in, unplugged, or resized.
    static CONTENT: RefCell<Option<CachedContent>> = const { RefCell::new(None) };
}

/// The layout key: which displays there are, and how big each one is.
fn layout_key(displays: &[monitors::Display]) -> LayoutKey {
    displays
        .iter()
        .map(|d| {
            (
                d.display_id,
                d.monitor.bounds.width,
                d.monitor.bounds.height,
            )
        })
        .collect()
}

fn shareable_content(displays: &[monitors::Display]) -> Option<Retained<SCShareableContent>> {
    let key = layout_key(displays);
    if let Some(cached) = CONTENT.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|(cached_key, _)| *cached_key == key)
            .map(|(_, content)| content.clone())
    }) {
        return Some(cached);
    }

    let content = fetch_shareable_content()?;
    CONTENT.with(|slot| *slot.borrow_mut() = Some((key, content.clone())));
    Some(content)
}

fn fetch_shareable_content() -> Option<Retained<SCShareableContent>> {
    let (tx, rx) = mpsc::channel::<usize>();
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, _error: *mut NSError| {
            // The callback runs on ScreenCaptureKit's own queue. `Retained` is not
            // `Send`, so ownership is handed over as a raw +1 pointer and rebuilt
            // on the main thread.
            let raw = match unsafe { Retained::retain(content) } {
                Some(owned) => Retained::into_raw(owned) as usize,
                None => 0,
            };
            let _ = tx.send(raw);
        },
    );

    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };

    let raw = wait_pumping_run_loop(&rx)?;
    if raw == 0 {
        return None;
    }
    unsafe { Retained::from_raw(raw as *mut SCShareableContent) }
}

fn sck_display(content: &SCShareableContent, display_id: u32) -> Option<Retained<SCDisplay>> {
    unsafe { content.displays() }
        .iter()
        .find(|d| unsafe { d.displayID() } == display_id)
}

fn capture_with_sck(display: &SCDisplay, pixel_width: u32, pixel_height: u32) -> Option<Bgra8> {
    // A pool around the whole capture, and this is the one that matters.
    //
    // ScreenCaptureKit hands back a CGImage backed by an **IOSurface** — one
    // screen's worth of GPU memory, 45 MB on a Retina display — and releases
    // it through the autorelease machinery. LiteCap drives its own event loop, so
    // outside this pool there is no pool at all on the thread and those
    // surfaces are never freed: measured at +45 MB per capture, climbing
    // without bound for as long as the app is running.
    //
    // It goes here rather than around the event handler because a capture
    // opens the overlay, which runs a nested event loop; pools that span that
    // re-entry stop nesting in the order the runtime requires, and popping one
    // segfaults in `objc_autoreleasePoolPop`. This function re-enters nothing.
    objc2::rc::autoreleasepool(|_| capture_inner(display, pixel_width, pixel_height))
}

fn capture_inner(display: &SCDisplay, pixel_width: u32, pixel_height: u32) -> Option<Bgra8> {
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            display,
            &NSArray::new(),
        )
    };

    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        // Ask for the display's true pixel dimensions: SCK works in points and
        // would otherwise hand back a 1x image on a Retina screen.
        config.setWidth(pixel_width as usize);
        config.setHeight(pixel_height as usize);
        // The pointer is not part of the screenshot — the overlay replaces it
        // with a crosshair anyway.
        config.setShowsCursor(false);
        config.setScalesToFit(false);
    }

    let (tx, rx) = mpsc::channel::<usize>();
    let handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        note_error(error);
        let raw = match NonNull::new(image) {
            Some(p) => unsafe { CFRetained::into_raw(CFRetained::retain(p)).as_ptr() as usize },
            None => 0,
        };
        let _ = tx.send(raw);
    });

    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&handler),
        )
    };

    let raw = wait_pumping_run_loop(&rx)?;
    let image = unsafe { CFRetained::from_raw(NonNull::new(raw as *mut CGImage)?) };
    cgimage_to_bgra(&image)
}

/// Wait for a completion handler without blocking the main run loop.
///
/// A plain blocking receive would stop the main thread servicing its queue,
/// which is exactly the situation some ScreenCaptureKit callbacks need in
/// order to arrive. Pumping the run loop in short slices avoids that deadlock
/// and still returns promptly.
fn wait_pumping_run_loop(rx: &Receiver<usize>) -> Option<usize> {
    let deadline = Instant::now() + SCK_TIMEOUT;
    loop {
        match rx.try_recv() {
            Ok(value) => return Some(value),
            Err(mpsc::TryRecvError::Disconnected) => return None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        if Instant::now() >= deadline {
            // Giving up leaks the object the handler will retain if it ever
            // does fire, because the receiver is gone by then. One bounded
            // leak on a path that means "ScreenCaptureKit is wedged" is a
            // better trade than keeping the main thread parked forever.
            return None;
        }
        unsafe {
            CFRunLoop::run_in_mode(objc2_core_foundation::kCFRunLoopDefaultMode, 0.005, true)
        };
    }
}

// --- macOS 13 ---------------------------------------------------------------

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    /// Deprecated in macOS 14, and the only way to screenshot a display on 13.
    ///
    /// Follows the Create rule: the caller owns the returned image.
    fn CGDisplayCreateImage(display: u32) -> *mut CGImage;
}

/// Whether this system has the one-shot ScreenCaptureKit API (macOS 14+).
///
/// Asked of the runtime rather than of the OS version. The version number is
/// only a proxy for the thing that actually matters, and the class is the
/// thing itself; this also mirrors how `overlay.rs` tests for the macOS 15
/// resize cursors.
fn has_screenshot_manager() -> bool {
    AnyClass::get(c"SCScreenshotManager").is_some()
}

/// Capture one display the pre-14 way.
///
/// **The caller must have established that Screen Recording is granted.**
/// Without it this function does not fail — it returns a photograph of the
/// desktop wallpaper with every window missing, which is the whole reason the
/// gate in `capture_desktop` exists.
fn capture_with_cg(display_id: u32) -> Option<Bgra8> {
    // CGDisplayCreateImage itself follows the Create rule, so its result is
    // owned outright rather than autoreleased. The pool is here for what it
    // allocates on the way: this process drives its own event loop, so outside
    // a pool of our own making there is no pool on the thread at all, and any
    // temporary CoreGraphics puts in one is never freed. The same measurement
    // that found the ScreenCaptureKit leak applies here.
    objc2::rc::autoreleasepool(|_| {
        let raw = unsafe { CGDisplayCreateImage(display_id) };
        let image = unsafe { CFRetained::from_raw(NonNull::new(raw)?) };
        cgimage_to_bgra(&image)
    })
}
