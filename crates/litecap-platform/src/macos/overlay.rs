//! The selection overlay and the annotation editor.
//!
//! One borderless window per screen, at screen-saver level, showing the frame
//! that was captured *before* the windows appeared. Per-screen rather than one
//! window spanning everything, because a macOS window has a single backing
//! scale factor: a window straddling a Retina and a 1x display would draw one
//! of them at the wrong resolution.
//!
//! The session has two phases. In **Selecting**, a drag frames the shot. On
//! release the overlay moves to **Editing**: the crop stays put, resize grips
//! and a toolbar appear, and the user can draw on the capture. Nothing is
//! copied or written until they commit — Return, a double-click, or the ✓
//! button — and Escape still leaves without touching anything.
//!
//! Both phases keep their decisions in `litecap-core` ([`Selection`], [`Editor`]);
//! this module translates AppKit events and paints.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{
    define_class, msg_send, sel, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSColor, NSCursor, NSCursorFrameResizeDirections,
    NSCursorFrameResizePosition, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType,
    NSGraphicsContext, NSScreenSaverWindowLevel, NSView, NSWindow, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGImage};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode};

use litecap_core::annotate::{ShapeHandle, Tool};
use litecap_core::editor::{EditAction, Editor, EditorKey};
use litecap_core::frame::Frame;
use litecap_core::geom::{Handle, Point, Rect, VirtualDesktop};
use litecap_core::selection::{size_label, Outcome, Selection};
use litecap_core::toolbar::{self, Item, Layout};
use litecap_core::Config;

use super::cg;
use super::coords;
use super::monitors;
use super::render::{self, MosaicCache};
use super::textinput::{self, TextInput};
use super::windowlist;
use crate::{OverlayOutcome, PlatformError, Result};

/// macOS virtual key codes. Positional, so they are spelled out.
const KEY_RETURN: u16 = 36;
const KEY_ENTER: u16 = 76;
const KEY_ESCAPE: u16 = 53;
const KEY_S: u16 = 1;
const KEY_P: u16 = 35;
const KEY_Z: u16 = 6;
const KEY_C: u16 = 8;
const KEY_LEFT: u16 = 123;
const KEY_RIGHT: u16 = 124;
const KEY_DOWN: u16 = 125;
const KEY_UP: u16 = 126;

thread_local! {
    /// The overlay in progress. Only ever one, always on the main thread; the
    /// views read it while drawing and the event loop writes it between
    /// events, so no borrow is ever held across an AppKit call.
    static ACTIVE: RefCell<Option<OverlayState>> = const { RefCell::new(None) };
    /// The windows, reachable from the handlers that need to place a text
    /// field or ask for a repaint.
    static WINDOWS: RefCell<Vec<Retained<OverlayWindow>>> = const { RefCell::new(Vec::new()) };
}

/// One screen's frozen pixels, ready to draw.
struct ScreenRender {
    bounds: Rect,
    image: CFRetained<CGImage>,
}

// There is exactly one of these per capture, held in a thread-local, so the
// size difference between the two phases buys nothing worth an allocation.
#[allow(clippy::large_enum_variant)]
enum Phase {
    Selecting(Selection),
    Editing(Editor),
}

struct OverlayState {
    frame: Frame,
    screens: Vec<ScreenRender>,
    phase: Phase,
    dim_alpha: f64,
    /// "Save as" was requested before the overlay opened (tray menu).
    save_mode: bool,
    outcome: Option<OverlayOutcome>,
    primary_height: f64,
    desktop: Rect,
    toolbar: Layout,
    toolbar_origin: Point,
    mosaic: Option<MosaicCache>,
    text: Option<TextInput>,
    /// Whether the toolbar carries the Send button at all.
    transfer_enabled: bool,
    /// The label the open field is editing, if it is not a new one.
    editing_text: Option<usize>,
    /// The toolbar button the pointer is resting on, if any.
    hovered: Option<Item>,
    /// How the magnifier spells the colour it is sampling.
    colour_format: litecap_core::loupe::ColourFormat,
    /// Whether the colour now under the crosshair has just been copied.
    ///
    /// Cleared by the next pointer move rather than by a timer: the tick
    /// belongs to the pixel it was taken from, and moving off that pixel is
    /// exactly when it stops being true.
    colour_copied: bool,
    /// A copied colour, and when the overlay should leave because of it.
    ///
    /// Taking a colour ends the capture: what the user asked for is already on
    /// the clipboard, and staying would leave it one Enter away from being
    /// overwritten by the image. The wait is only long enough for the tick to
    /// be seen — the acknowledgement has to happen while the readout is still
    /// on screen, because afterwards there is no readout to put it in.
    colour_ending: Option<(String, Instant)>,
}

/// How long the tick stays up before the overlay leaves.
const COLOUR_LINGER: Duration = Duration::from_millis(400);

impl OverlayState {
    fn region(&self) -> Option<Rect> {
        match &self.phase {
            Phase::Selecting(selection) => selection.current_rect(),
            Phase::Editing(editor) => Some(editor.region),
        }
    }

    fn editor(&mut self) -> Option<&mut Editor> {
        match &mut self.phase {
            Phase::Editing(editor) => Some(editor),
            Phase::Selecting(_) => None,
        }
    }

    /// Where the magnifier should sit, if it should be shown at all.
    ///
    /// The whole of the framing phase, and the moments in the editor when a
    /// crop grip is being dragged — both are when the pointer is covering the
    /// very pixel the user is trying to place. Not while drawing, where it
    /// would sit on top of the work.
    ///
    /// It used to go away whenever a window was highlighted, on the grounds
    /// that there was no edge left to place by eye. But the pointer is over
    /// some window almost every time a capture opens, so the magnifier — and
    /// with it the only way to take a colour — was missing exactly when the
    /// user had not yet done anything. Every other tool shows it from the
    /// first frame.
    fn loupe_cursor(&self) -> Option<Point> {
        match &self.phase {
            Phase::Selecting(selection) => Some(selection.cursor()),
            Phase::Editing(editor) => editor.is_resizing().then(|| editor.cursor()),
        }
    }

    /// Everything that may need repainting right now, in desktop units.
    fn reposition_toolbar(&mut self) {
        let active = match &self.phase {
            Phase::Editing(editor) => editor.tool,
            Phase::Selecting(_) => None,
        };
        self.toolbar = toolbar::layout(active, self.transfer_enabled);
        if let Some(region) = self.region() {
            self.toolbar_origin = toolbar::place(&self.toolbar, region, self.desktop);
        }
    }

    /// Keep the pixelated copies in step with the crop and the weights in use.
    ///
    /// Rebuilding is only worth avoiding, not optimising: it happens when the
    /// user picks the mosaic tool or resizes the crop, never per mouse move.
    fn refresh_mosaic(&mut self) {
        let Phase::Editing(editor) = &self.phase else {
            self.mosaic = None;
            return;
        };

        let mut wanted: Vec<f64> = editor
            .doc
            .shapes()
            .iter()
            .filter_map(|s| match s {
                litecap_core::annotate::Shape::Mosaic { block, .. } => Some(*block),
                _ => None,
            })
            .collect();
        if editor.tool == Some(Tool::Mosaic) {
            wanted.push(editor.style.mosaic_block());
        }
        if wanted.is_empty() {
            self.mosaic = None;
            return;
        }

        let region = editor.region;
        let scale = self.frame.output_scale_for(region) as f64 / 100.0;
        let cache = self.mosaic.get_or_insert_with(|| MosaicCache::new(region));
        if cache.region != region {
            *cache = MosaicCache::new(region);
        }

        let Some(crop) = self.frame.crop(region) else {
            return;
        };
        for block in wanted {
            let key = block.round().max(1.0) as u32;
            if cache.contains(key) {
                continue;
            }
            let block_px = (block * scale).round().max(1.0) as u32;
            if let Some(image) = cg::bgra_to_cgimage(&crop.pixelated(block_px)) {
                cache.insert(key, image);
            }
        }
    }
}

// --- AppKit subclasses ------------------------------------------------------

define_class!(
    /// A borderless window that can still take key events.
    ///
    /// Without `canBecomeKeyWindow` a borderless window never becomes key, and
    /// neither Escape nor the text field would ever see a keystroke.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapOverlayWindow"]
    struct OverlayWindow;

    impl OverlayWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            true
        }

        /// A capture can start while one of LiteCap's modal windows is up
        /// (see `capture_in_modal`); without this the overlay could not
        /// become key or take a click until that window closed.
        #[unsafe(method(worksWhenModal))]
        fn works_when_modal(&self) -> bool {
            true
        }
    }
);

define_class!(
    /// Draws one screen's share of the overlay.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapOverlayView"]
    #[ivars = usize]
    struct OverlayView;

    impl OverlayView {
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            // The captured frame covers every pixel, so AppKit can skip
            // whatever is behind the window.
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            let index = *self.ivars();
            ACTIVE.with(|active| {
                if let Some(state) = active.borrow().as_ref() {
                    draw_screen(state, index);
                }
            });
        }
    }
);

// --- entry point ------------------------------------------------------------

/// Show the overlay and block until the user commits or cancels.
pub(crate) fn select_region(
    mtm: MainThreadMarker,
    frame: Frame,
    desktop: &VirtualDesktop,
    config: &Config,
    save_mode: bool,
) -> Result<OverlayOutcome> {
    // Set up in a pool of its own, and torn down in another. This runs in
    // the capture handler, outside the tray loop's pool (see `pump` in
    // mod.rs), so nothing would otherwise drain what AppKit autoreleases
    // while the overlay is put up and taken down -- the window list, the
    // frozen frame's images, the cursor. The event loop between the two stays
    // outside both: it pools each event itself, and a pool spanning it is the
    // nesting that segfaults.
    let (app, windows, crosshair) = objc2::rc::autoreleasepool(|_| -> Result<_> {
        if frame.is_empty() {
            return Err(PlatformError::Os {
                what: "nothing was captured",
                code: 0,
            });
        }

        let primary_height = monitors::primary_height(mtm);
        let screens: Vec<ScreenRender> = frame
            .tiles()
            .iter()
            .filter_map(|tile| {
                Some(ScreenRender {
                    bounds: tile.bounds,
                    image: cg::bgra_to_cgimage(&tile.image)?,
                })
            })
            .collect();
        if screens.is_empty() {
            return Err(PlatformError::Os {
                what: "the captured frame could not be prepared for display",
                code: 0,
            });
        }

        let bounds = desktop.bounds();
        // Asked for before the overlay's own windows exist, so the list is the
        // one the user is looking at in the frozen frame.
        let windows = windowlist::onscreen(&overlay_window_numbers());
        ACTIVE.with(|active| {
            *active.borrow_mut() = Some(OverlayState {
                hovered: None,
                colour_format: litecap_core::loupe::ColourFormat::default(),
                colour_copied: false,
                colour_ending: None,
                frame,
                screens,
                phase: Phase::Selecting(
                Selection::new(bounds)
                    .with_windows(windows)
                    .with_screens(desktop.monitors.iter().map(|m| m.bounds).collect()),
            ),
                dim_alpha: config.overlay_dim_percent.min(100) as f64 / 100.0,
                save_mode,
                outcome: None,
                primary_height,
                desktop: bounds,
                toolbar: toolbar::layout(None, config.transfer_enabled),
                toolbar_origin: Point::new(bounds.x, bounds.y),
                mosaic: None,
                text: None,
                editing_text: None,
                transfer_enabled: config.transfer_enabled,
            });
        });

        // The bounds are copied out first so the state is not borrowed while the
        // windows are built — painting one calls back into `drawRect`, which
        // borrows it again.
        let layout: Vec<Rect> = ACTIVE.with(|active| {
            active
                .borrow()
                .as_ref()
                .map(|state| state.screens.iter().map(|s| s.bounds).collect())
                .unwrap_or_default()
        });
        let mut windows = windows_for(mtm, &layout, primary_height);
        show_windows(&windows);
        // A cached window can lose its place on every Space. Shown once inside a
        // full-screen app, it is moved onto an ordinary desktop when that app
        // leaves full screen, and from then on it belongs to that one desktop
        // only, `CanJoinAllSpaces` or not: the capture runs, the overlay is drawn
        // on a desktop the user is not looking at, and the hotkey seems to do
        // nothing. Setting the behaviour again in `show_windows` is the cheap
        // repair; if the server still has it elsewhere, the set is rebuilt. That
        // costs the closed windows -- AppKit never frees them, see `windows_for`
        // -- but only once per stranding, not once per capture.
        if windows.iter().any(|w| !w.isOnActiveSpace()) {
            for window in &windows {
                window.orderOut(None);
                window.close();
            }
            WINDOWS.with(|w| w.borrow_mut().clear());
            windows = windows_for(mtm, &layout, primary_height);
            show_windows(&windows);
        }

        // Put the magnifier under the pointer straight away, rather than in a
        // corner until the first mouse move.
        let pointer = NSEvent::mouseLocation();
        with_state(|state| {
            if let Phase::Selecting(selection) = &mut state.phase {
                selection.on_move(coords::point_to_desktop(
                    pointer.x,
                    pointer.y,
                    primary_height,
                ));
            }
        });

        let app = NSApplication::sharedApplication(mtm);
        super::activate_app(&app);
        if let Some(first) = windows.first() {
            first.makeKeyAndOrderFront(None);
        }
        let crosshair = NSCursor::crosshairCursor();
        crosshair.push();
        Ok((app, windows, crosshair))
    })?;

    let result = run_event_loop(&app, mtm);

    let outcome = objc2::rc::autoreleasepool(|_| {
        crosshair.pop();
        // Hidden, not destroyed: see `windows_for`.
        hide_windows(&windows);
        // Dropping the state releases the frozen screen images and wipes the
        // captured pixels immediately, rather than at the next capture.
        ACTIVE.with(|active| {
            let mut taken = active.borrow_mut().take();
            if let Some(state) = taken.as_mut() {
                state.frame.wipe();
                state.outcome.take()
            } else {
                None
            }
        })
    });

    result.map(|_| outcome.unwrap_or_default())
}

/// The window numbers of the cached overlay, which snapping must never offer.
pub(crate) fn overlay_window_numbers() -> Vec<i64> {
    WINDOWS.with(|w| w.borrow().iter().map(|w| w.windowNumber() as i64).collect())
}

/// Paint the overlay and put it on the screen.
fn show_windows(windows: &[Retained<OverlayWindow>]) {
    // In a pool of its own. This runs in the capture handler, which the
    // tray loop leaves outside its pool (see `pump`), and the first paint
    // hands the frozen frame to drawing machinery that autoreleases it: with
    // nothing to drain that, every capture left one screen-sized image
    // behind for good. Nothing in here runs an event loop, so the pool is
    // safe -- the overlay's own loop starts after this returns.
    objc2::rc::autoreleasepool(|_| {
        // Paint before showing. An opaque window that is ordered in before its
        // first `drawRect` composites whatever its backing store happens to hold —
        // in practice one black frame across the whole screen, which is exactly
        // the flash people notice just before the picture freezes.
        for window in windows {
            // Undo whatever `hide_windows` did to the last capture's copy of this
            // window; a reused window arrives transparent and click-through.
            window.setAlphaValue(1.0);
            window.setIgnoresMouseEvents(false);
            window.setCollectionBehavior(overlay_behavior());
            if let Some(view) = window.contentView() {
                view.display();
            }
        }
        for window in windows {
            window.orderFrontRegardless();
        }
    });
}

/// Follow the user onto whatever Space or full-screen app is in front, and
/// never show up in Mission Control as a window of its own.
fn overlay_behavior() -> NSWindowCollectionBehavior {
    NSWindowCollectionBehavior::CanJoinAllSpaces
        | NSWindowCollectionBehavior::Stationary
        | NSWindowCollectionBehavior::FullScreenAuxiliary
        | NSWindowCollectionBehavior::IgnoresCycle
}

/// Take the overlay off the screen, and make sure it cannot hold the screen
/// hostage if it stays there anyway.
///
/// `orderOut:` used to be the whole of this. Then a capture on macOS 27 left
/// the overlay composited over the entire display after the modal loop had
/// already returned: AppKit had stopped counting the window — it went back to
/// reporting no windows open — while the window server went on drawing it and
/// routing clicks to it. Nothing was reading those events by then, so
/// every click landed on a window with no handler, every keystroke reached an
/// app with no key window, and the machine could only be recovered by holding
/// the power button.
///
/// The order below is what makes that survivable. Transparency and
/// click-through are properties of the window the compositor applies to what
/// it is *already* showing, so they take hold even when the order-out does
/// not: a stranded overlay then covers nothing and swallows nothing. Ordering
/// out comes last, and on a healthy system is still the thing that does the
/// work.
fn hide_windows(windows: &[Retained<OverlayWindow>]) {
    for window in windows {
        window.setIgnoresMouseEvents(true);
        window.setAlphaValue(0.0);
        window.orderOut(None);
    }
}

/// Whether the window server still shows any of `windows`.
///
/// Asked of the server rather than of `-[NSWindow isVisible]`, which answers
/// from AppKit's own bookkeeping and was exactly what disagreed with the
/// screen the user was looking at.
fn still_on_screen(windows: &[Retained<OverlayWindow>]) -> bool {
    if windows.is_empty() {
        return false;
    }
    let onscreen = windowlist::own_onscreen(std::process::id() as i64);
    windows
        .iter()
        .any(|window| onscreen.contains(&(window.windowNumber() as i64)))
}

/// Get the screen back from an overlay that is no longer answering.
///
/// Reachable from outside the overlay's own event loop — the capture shortcut
/// pressed a second time — because the failure this exists for is precisely
/// the one where that loop has stopped reading events. Setting the outcome
/// ends the loop cleanly if it *is* still running.
pub(crate) fn force_dismiss() {
    let windows = WINDOWS.with(|w| w.borrow().clone());
    hide_windows(&windows);
    // An open text field is a live subview of a window that is about to be
    // reused. Escape closes it on the ordinary path, so this is the only way
    // one can outlive its capture.
    let stray = ACTIVE.with(|active| {
        active
            .try_borrow_mut()
            .ok()
            .and_then(|mut a| a.as_mut().and_then(|s| s.text.take()))
    });
    if let (Some(input), Some(window)) = (stray, windows.first()) {
        input.end(window);
    }
    if still_on_screen(&windows) {
        // Stranded despite all of the above. It is already invisible and
        // click-through, so it can do no harm where it is; it is closed and
        // dropped so the next capture builds windows the server has not gone
        // wrong about, and the leak that `windows_for` exists to avoid is
        // accepted this once.
        for window in &windows {
            window.close();
        }
        WINDOWS.with(|w| w.borrow_mut().clear());
    }
    ACTIVE.with(|active| {
        // `try_`, because this can be reached from a hotkey handler and a
        // borrow held by `drawRect:` must not turn a rescue into a panic.
        if let Ok(mut active) = active.try_borrow_mut() {
            if let Some(state) = active.as_mut() {
                state.outcome.get_or_insert_with(OverlayOutcome::cancelled);
            }
        }
    });
}

/// The overlay windows for this screen layout, built once and kept.
///
/// They used to be created per capture and closed afterwards, and that leaked
/// a full-screen window every single time. A closed overlay window still has
/// around thirty-five outstanding retains from inside AppKit — it sits at
/// `NSScreenSaverWindowLevel`, joins all Spaces and is stationary, and the
/// window server holds on accordingly — so it never deallocates and its
/// CoreAnimation backing store stays resident. Measured: 1:1, one stranded
/// layer per capture, 2.1 GB after twenty-four of them.
///
/// Nothing here has to be released for that to stop mattering. A window that
/// is reused is a window that is not allocated again, so the count is fixed at
/// one per screen for the life of the process. It is also faster: creating a
/// full-screen window is most of the work of opening the overlay.
///
/// The cache is keyed on the layout. Plugging in a display, or changing the
/// arrangement, builds a fresh set — and drops the old one, which will not
/// deallocate either, but that happens when the user rearranges their desk
/// rather than every time they take a screenshot.
fn windows_for(
    mtm: MainThreadMarker,
    layout: &[Rect],
    primary_height: f64,
) -> Vec<Retained<OverlayWindow>> {
    let matches = WINDOWS.with(|w| {
        let cached = w.borrow();
        cached.len() == layout.len()
            && cached.iter().zip(layout).all(|(window, bounds)| {
                let frame = coords::to_appkit(*bounds, primary_height);
                let actual = window.frame();
                (actual.origin.x - frame.x).abs() < 0.5
                    && (actual.origin.y - frame.y).abs() < 0.5
                    && (actual.size.width - frame.width).abs() < 0.5
                    && (actual.size.height - frame.height).abs() < 0.5
            })
    });
    if matches {
        // Reused even when the window server still lists them after the last
        // `orderOut:` -- which on macOS 27 is after every capture that ends
        // in a copy. `hide_windows` has already made such a window
        // transparent and click-through, and this capture is about to show
        // it again anyway. Closing and rebuilding it instead leaked the whole
        // set every time: AppKit never frees a closed overlay window.
        return WINDOWS.with(|w| w.borrow().clone());
    }

    let windows: Vec<Retained<OverlayWindow>> = layout
        .iter()
        .enumerate()
        .map(|(index, bounds)| make_window(mtm, index, *bounds, primary_height))
        .collect();
    WINDOWS.with(|w| *w.borrow_mut() = windows.clone());
    windows
}

fn make_window(
    mtm: MainThreadMarker,
    index: usize,
    bounds: Rect,
    primary_height: f64,
) -> Retained<OverlayWindow> {
    let frame = coords::to_appkit(bounds, primary_height);
    let rect = CGRect::new(
        CGPoint::new(frame.x, frame.y),
        CGSize::new(frame.width, frame.height),
    );

    let window: Retained<OverlayWindow> = unsafe {
        msg_send![
            OverlayWindow::alloc(mtm),
            initWithContentRect: rect,
            styleMask: NSWindowStyleMask::Borderless,
            backing: NSBackingStoreType::Buffered,
            defer: false,
        ]
    };

    let view = OverlayView::alloc(mtm).set_ivars(index);
    let view: Retained<OverlayView> = unsafe { msg_send![super(view), init] };

    window.setLevel(NSScreenSaverWindowLevel);
    // A programmatically created window releases itself when it is closed,
    // which would leave the `Retained` here pointing at freed memory. Nothing
    // closes an overlay window on the ordinary path; the rescue in
    // `force_dismiss` does, and it must not trade a wedged screen for a crash.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setOpaque(true);
    // Black, not clear. The window is declared opaque, so whatever is in its
    // backing store is what the compositor shows — and a clear background on
    // an opaque window is a contradiction the window server resolves however
    // it likes. Nothing should ever see this: the view is painted before the
    // window is ordered in.
    window.setBackgroundColor(Some(&NSColor::blackColor()));
    // No fade-in. AppKit animates a new window by default, which on a
    // full-screen overlay reads as the screen flashing.
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    window.setHasShadow(false);
    window.setAcceptsMouseMovedEvents(true);
    window.setIgnoresMouseEvents(false);
    window.setCollectionBehavior(overlay_behavior());
    window.setContentView(Some(&view));
    // Deliberately not ordered in here; see `select_region`.
    window
}

// --- the modal loop ---------------------------------------------------------

fn run_event_loop(app: &NSApplication, mtm: MainThreadMarker) -> Result<()> {
    loop {
        let finished = ACTIVE.with(|a| {
            a.borrow()
                .as_ref()
                .map(|s| s.outcome.is_some())
                .unwrap_or(true)
        });
        if finished {
            return Ok(());
        }

        // A colour has been taken and the tick is on screen: the session is
        // over, and the only thing left is to let it be seen. The deadline is
        // handed to the loop that is already waiting, as the toast does —
        // a timer object would be one more lifetime to get wrong for a wait
        // that never outlives this function.
        let deadline = with_state(|s| s.colour_ending.as_ref().map(|(_, at)| *at));
        if let Some(at) = deadline {
            if Instant::now() >= at {
                finish_with_colour();
                continue;
            }
        }

        // A pool per event. Unlike the tray's loop this one may wrap its
        // handler: nothing the overlay does re-enters another event loop —
        // it queues outcomes and returns — and this is the loop that matters,
        // because it runs for every mouse move while the pointer is dragging
        // and repaints the magnifier each time.
        objc2::rc::autoreleasepool(|_| {
            let until = match deadline {
                Some(at) => NSDate::dateWithTimeIntervalSinceNow(
                    at.saturating_duration_since(Instant::now()).as_secs_f64(),
                ),
                None => NSDate::distantFuture(),
            };
            let event = unsafe {
                app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&until),
                    NSDefaultRunLoopMode,
                    true,
                )
            };
            // Nothing arrived before the deadline: the next turn of the loop
            // sees it has passed and ends the session.
            let Some(event) = event else { return };

            if !handle_event(&event, mtm) {
                // Not ours: let AppKit do whatever it would normally do, so
                // the rest of the system — and the text field's input method —
                // keeps working while the overlay is up.
                app.sendEvent(&event);
            }
        });
    }
}

/// Returns true when the overlay consumed the event.
fn handle_event(event: &NSEvent, mtm: MainThreadMarker) -> bool {
    let event_type = event.r#type();

    // A colour has been taken and the overlay is on its way out. Swallow
    // everything: a pointer move would retire the tick that is the whole
    // acknowledgement, and a key would start something there is no session
    // left to finish.
    if with_state(|s| s.colour_ending.is_some()) {
        return true;
    }

    // A text field on screen owns the keyboard until it is dismissed.
    if ACTIVE.with(|a| a.borrow().as_ref().is_some_and(|s| s.text.is_some())) {
        return handle_while_typing(event, event_type, mtm);
    }

    match event_type {
        NSEventType::LeftMouseDown => {
            let clicks = event.clickCount();
            let at = desktop_location(event, mtm);
            press(at, clicks >= 2, mtm);
            true
        }
        NSEventType::LeftMouseDragged | NSEventType::MouseMoved => {
            let at = desktop_location(event, mtm);
            let dragging = event.r#type() == NSEventType::LeftMouseDragged;
            let action = with_state(|s| match &mut s.phase {
                Phase::Selecting(selection) => selection_action(selection.on_move(at)),
                Phase::Editing(editor) => editor.on_move(at, shift_held()),
            });
            // Hover only tracks a bare move: during a drag the pointer is
            // busy resizing a mark and a label popping up would be noise.
            let hover_changed = with_state(|s| {
                let now = if dragging || !matches!(s.phase, Phase::Editing(_)) {
                    None
                } else {
                    toolbar::hit(&s.toolbar, s.toolbar_origin, at)
                };
                let changed = now != s.hovered;
                s.hovered = now;
                changed
            });
            // Moving off the sampled pixel retires the copy acknowledgement.
            let tick_cleared = with_state(|s| std::mem::take(&mut s.colour_copied));
            update_cursor(at);
            let idle = matches!(action, EditAction::Idle);
            after(action, mtm);
            // A redraw per pointer sample would be wasteful; only the frames
            // where the label actually appears or changes need one.
            if (hover_changed || tick_cleared) && idle {
                invalidate(mtm);
            }
            true
        }
        NSEventType::LeftMouseUp => {
            let at = desktop_location(event, mtm);
            release(at, mtm);
            true
        }
        NSEventType::RightMouseDown => {
            finish_cancelled();
            true
        }
        NSEventType::KeyDown => {
            let key = event.keyCode();
            let flags = event.modifierFlags();
            let action = with_state(|s| key_action(s, key, flags));
            after(action, mtm);
            true
        }
        // Key-up and modifier changes belong to the overlay too, silently.
        NSEventType::KeyUp | NSEventType::FlagsChanged => true,
        _ => false,
    }
}

/// While a text field is open, only Return and Escape are the overlay's — and
/// not even those while an input method is composing.
fn handle_while_typing(event: &NSEvent, event_type: NSEventType, mtm: MainThreadMarker) -> bool {
    match event_type {
        NSEventType::KeyDown => {
            let key = event.keyCode();
            let composing = ACTIVE
                .with(|a| {
                    a.borrow()
                        .as_ref()
                        .and_then(|s| s.text.as_ref().map(|t| t.is_composing()))
                })
                .unwrap_or(false);
            if composing {
                return false; // Return confirms a candidate; hands off.
            }
            match key {
                KEY_RETURN | KEY_ENTER => {
                    end_text(true, mtm);
                    true
                }
                KEY_ESCAPE => {
                    end_text(false, mtm);
                    true
                }
                _ => false,
            }
        }
        NSEventType::LeftMouseDown | NSEventType::RightMouseDown => {
            // Clicking away commits what was typed, as every text field does.
            end_text(true, mtm);
            true
        }
        _ => false,
    }
}

/// Show what the pointer would do here.
///
/// A hand over an annotation is the only hint that it can be dragged
/// somewhere else; without it the gesture is there but invisible.
fn update_cursor(at: Point) {
    use litecap_core::editor::Gesture;

    let shows = with_state(|s| match &s.phase {
        // Dragging out a selection: the crosshair is the whole point.
        Phase::Selecting(_) => None,
        Phase::Editing(editor) => {
            // The toolbar is a strip of buttons, not canvas.
            if toolbar::covers(&s.toolbar, s.toolbar_origin, at) {
                return Some(Gesture::Outside);
            }
            Some(editor.gesture_at(at))
        }
    });
    let dragging = with_state(|s| match &s.phase {
        Phase::Editing(editor) => editor.is_dragging(),
        Phase::Selecting(_) => false,
    });

    let frame = |grip: Handle| {
        frame_resize_cursor(match grip {
            Handle::NorthWest => NSCursorFrameResizePosition::TopLeft,
            Handle::North => NSCursorFrameResizePosition::Top,
            Handle::NorthEast => NSCursorFrameResizePosition::TopRight,
            Handle::East => NSCursorFrameResizePosition::Right,
            Handle::SouthEast => NSCursorFrameResizePosition::BottomRight,
            Handle::South => NSCursorFrameResizePosition::Bottom,
            Handle::SouthWest => NSCursorFrameResizePosition::BottomLeft,
            Handle::West => NSCursorFrameResizePosition::Left,
        })
        .unwrap_or_else(NSCursor::crosshairCursor)
    };

    let cursor = match shows {
        // Off the crop, or over the toolbar: the pointer should stop
        // suggesting that a click here would do something.
        Some(Gesture::Outside) => NSCursor::arrowCursor(),
        Some(Gesture::Draw) | None => NSCursor::crosshairCursor(),
        Some(Gesture::TypeText) => NSCursor::IBeamCursor(),
        Some(Gesture::ResizeCrop(grip)) => frame(grip),
        Some(Gesture::ReshapeMark(ShapeHandle::Grip(grip))) => frame(grip),
        // An arrow's ends are placed, not resized, and its middle grip is
        // dragged to wherever the shaft should pass through.
        Some(Gesture::ReshapeMark(
            ShapeHandle::Start | ShapeHandle::End | ShapeHandle::Bend,
        )) => NSCursor::crosshairCursor(),
        Some(Gesture::GrabMark) => NSCursor::openHandCursor(),
        // The same two gestures whether the button is down or not, so the
        // hand has to say which: open offers, closed is holding.
        Some(Gesture::MoveMark) | Some(Gesture::MoveCrop) => {
            if dragging {
                NSCursor::closedHandCursor()
            } else {
                NSCursor::openHandCursor()
            }
        }
    };
    cursor.set();
}

/// The proper edge-or-corner resize cursor, on the systems that have one.
///
/// `frameResizeCursorFromPosition:inDirections:` arrived in macOS 15; older
/// systems get the crosshair rather than a crash.
fn frame_resize_cursor(position: NSCursorFrameResizePosition) -> Option<Retained<NSCursor>> {
    let selector = sel!(frameResizeCursorFromPosition:inDirections:);
    if !NSCursor::class().metaclass().responds_to(selector) {
        return None;
    }
    Some(NSCursor::frameResizeCursorFromPosition_inDirections(
        position,
        NSCursorFrameResizeDirections::All,
    ))
}

fn press(at: Point, double_click: bool, mtm: MainThreadMarker) {
    // The toolbar is checked first: it floats over the canvas, so a press on
    // it is never a drawing gesture.
    let on_toolbar = with_state(|s| match s.phase {
        Phase::Editing(_) => toolbar::hit(&s.toolbar, s.toolbar_origin, at),
        Phase::Selecting(_) => None,
    });
    if let Some(item) = on_toolbar {
        let action = with_state(|s| match s.editor() {
            Some(editor) => editor.apply(item),
            None => EditAction::Idle,
        });
        // Choosing the mosaic tool is the moment to prepare its pixels.
        if matches!(item, Item::Tool(_) | Item::Weight(_)) {
            with_state(|s| s.refresh_mosaic());
        }
        after(action, mtm);
        return;
    }
    // A press on a toolbar panel that missed a button must still not fall
    // through to the canvas underneath it. The strip *between* the two rows is
    // not the toolbar, so `covers` is asked rather than the bounding box.
    if with_state(|s| {
        matches!(s.phase, Phase::Editing(_)) && toolbar::covers(&s.toolbar, s.toolbar_origin, at)
    }) {
        return;
    }

    if double_click {
        let action = with_state(|s| match s.editor() {
            Some(editor) => editor.on_double_click(at),
            None => EditAction::Idle,
        });
        after(action, mtm);
        return;
    }

    let action = with_state(|s| match &mut s.phase {
        Phase::Selecting(selection) => selection_action(selection.on_press(at)),
        Phase::Editing(editor) => editor.on_press(at),
    });
    // Closing the hand the instant a shape is picked up, rather than on the
    // next mouse move, is what makes the grab feel like it took hold.
    update_cursor(at);
    after(action, mtm);
}

fn release(at: Point, mtm: MainThreadMarker) {
    let mut entered_editing = false;
    let action = with_state(|s| match &mut s.phase {
        Phase::Selecting(selection) => match selection.on_release(at) {
            Outcome::Capture(region) => {
                // The drag framed a shot; hand over to the editor rather than
                // finishing the capture.
                s.phase = Phase::Editing(Editor::new(region, s.desktop));
                s.reposition_toolbar();
                entered_editing = true;
                EditAction::Redraw
            }
            other => selection_action(other),
        },
        Phase::Editing(editor) => editor.on_release(at, shift_held()),
    });
    if entered_editing {
        with_state(|s| s.refresh_mosaic());
    }
    update_cursor(at);
    after(action, mtm);
}

fn selection_action(outcome: Outcome) -> EditAction {
    match outcome {
        Outcome::Continue { redraw: true } => EditAction::Redraw,
        Outcome::Continue { redraw: false } => EditAction::Idle,
        Outcome::Cancel => EditAction::Cancel,
        // Handled by the caller, which needs to switch phase.
        Outcome::Capture(_) => EditAction::Redraw,
    }
}

/// Arrows, with the two modifiers Snipaste trained people on: plain moves the
/// crop, Command grows it, Shift shrinks it -- one unit at a time, which is
/// the only way to land on an exact pixel.
/// Whether Shift is down right now.
///
/// Read at the moment the event is handled rather than carried in the event:
/// a drag is a stream of moves, and the user may press or release the
/// modifier part way through one.
fn shift_held() -> bool {
    NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Shift)
}

fn arrow_key(key: u16, grow: bool, shrink: bool) -> Option<EditorKey> {
    let (dx, dy) = match key {
        KEY_LEFT => (-1, 0),
        KEY_RIGHT => (1, 0),
        KEY_UP => (0, -1),
        KEY_DOWN => (0, 1),
        _ => return None,
    };
    Some(match (grow, shrink) {
        (true, _) => EditorKey::Grow { dx, dy },
        (_, true) => EditorKey::Shrink { dx, dy },
        _ => EditorKey::Nudge { dx, dy },
    })
}

fn key_action(state: &mut OverlayState, key: u16, flags: NSEventModifierFlags) -> EditAction {
    let command = flags.contains(NSEventModifierFlags::Command);
    let control = flags.contains(NSEventModifierFlags::Control);
    let shift = flags.contains(NSEventModifierFlags::Shift);

    // The magnifier's two keys work in either phase: the colour under the
    // crosshair is on screen whichever one is running, so being able to take
    // it should not depend on that.
    if key == KEY_C && !command && !control {
        if shift {
            // Cycle rather than copy, and repaint: the readout is how the
            // user sees which spelling the next C will give them.
            state.colour_format = state.colour_format.next();
            state.colour_copied = false;
            return EditAction::Redraw;
        }
        let sampled = state
            .loupe_cursor()
            .and_then(|cursor| state.frame.sample(cursor));
        if let Some(bgra) = sampled {
            let text = litecap_core::loupe::colour_label_as(bgra, state.colour_format);
            if super::clipboard::copy_text(&text).is_ok() {
                // Acknowledged in the readout the user is already reading,
                // and only on a copy that actually happened. The session then
                // ends on its own; see `colour_ending`.
                state.colour_copied = true;
                state.colour_ending = Some((text, Instant::now() + COLOUR_LINGER));
                return EditAction::Redraw;
            }
        }
        return EditAction::Idle;
    }

    match &mut state.phase {
        Phase::Selecting(selection) => {
            if key == KEY_ESCAPE {
                selection.on_cancel();
                EditAction::Cancel
            } else {
                EditAction::Idle
            }
        }
        Phase::Editing(editor) => {
            let editor_key = match key {
                KEY_ESCAPE => Some(EditorKey::Escape),
                KEY_RETURN | KEY_ENTER => Some(EditorKey::Enter),
                // Command-S is the macOS spelling; Control-S is accepted too
                // so a habit built on Windows still works.
                // The shortcut everyone tries first. Return has always done
                // this; nothing on the keyboard said so.
                KEY_C if command || control => Some(EditorKey::Enter),
                KEY_S if command || control => Some(EditorKey::Save),
                // Command-P pins, next to Command-S for the other ending
                // that keeps the capture rather than just copying it.
                KEY_P if command || control => Some(EditorKey::Pin),
                KEY_Z if (command || control) && shift => Some(EditorKey::Redo),
                KEY_Z if command || control => Some(EditorKey::Undo),
                _ => arrow_key(key, command || control, shift),
            };
            match editor_key {
                Some(k) => editor.on_key(k),
                None => EditAction::Idle,
            }
        }
    }
}

/// How the user chose to finish a capture.
///
/// Three booleans threaded through one function is how a fourth ending would
/// have become `commit(false, false, true)`; naming them keeps the call sites
/// readable and makes an unhandled ending a compile error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The clipboard, and "Save as" too when `save`.
    Copy { save: bool },
    /// The clipboard, and then the delivery panel.
    Send,
    /// The screen. Nothing else is touched.
    Pin,
}

/// Act on whatever the core state machines decided.
fn after(action: EditAction, mtm: MainThreadMarker) {
    match action {
        EditAction::Idle => {}
        EditAction::Redraw => {
            with_state(|s| {
                s.reposition_toolbar();
                s.refresh_mosaic();
            });
            invalidate(mtm);
        }
        EditAction::Cancel => finish_cancelled(),
        EditAction::Commit { save } => commit(Ending::Copy { save }),
        EditAction::Send => commit(Ending::Send),
        EditAction::Pin => commit(Ending::Pin),
        EditAction::RequestText(at) => {
            begin_text(at, None, None, mtm);
            invalidate(mtm);
        }
        EditAction::EditText {
            index,
            at,
            text,
            style,
        } => {
            begin_text(at, Some((index, text)), Some(style), mtm);
            invalidate(mtm);
        }
    }
}

fn finish_cancelled() {
    with_state(|s| s.outcome = Some(OverlayOutcome::cancelled()));
}

/// End the session with the colour that was copied, and nothing else.
///
/// No region and no image: the clipboard already holds the colour, and the
/// point of ending here is that nothing replaces it.
fn finish_with_colour() {
    with_state(|s| {
        let colour = s.colour_ending.take().map(|(text, _)| text);
        s.outcome = Some(OverlayOutcome {
            colour,
            ..OverlayOutcome::cancelled()
        });
    });
}

/// Render the final image and end the session.
fn commit(ending: Ending) {
    with_state(|state| {
        let Phase::Editing(editor) = &state.phase else {
            return;
        };
        let region = editor.region;
        // The backdrop is applied to the finished picture rather than drawn
        // into the overlay, so every way out of the editor -- copy, save, pin,
        // send -- gets the same result.
        let image = render::compose(&state.frame, &editor.doc, region)
            .map(|image| crate::finish_export(image, editor.beautify));

        state.outcome = Some(OverlayOutcome {
            region: Some(region),
            save_requested: matches!(ending, Ending::Copy { save: true }) || state.save_mode,
            deliver_requested: ending == Ending::Send,
            pin_requested: ending == Ending::Pin,
            image,
            colour: None,
        });
    });
}

// --- text input -------------------------------------------------------------

/// Open the text field.
///
/// `editing` is `Some((index, text))` when an existing label was double-clicked
/// rather than a new one placed, and `style` overrides the toolbar's — an
/// edited label keeps the colour and size it was written with, because
/// changing them was not what the double-click asked for.
fn begin_text(
    at: litecap_core::annotate::Pt,
    editing: Option<(usize, String)>,
    style: Option<litecap_core::annotate::Style>,
    mtm: MainThreadMarker,
) {
    let placement = with_state(|s| {
        let Phase::Editing(editor) = &s.phase else {
            return None;
        };
        let style = style.unwrap_or(editor.style);
        let point = Point::new(at.x.round() as i32, at.y.round() as i32);
        let index = s
            .screens
            .iter()
            .position(|screen| screen.bounds.contains(point))?;
        let screen = s.screens[index].bounds;
        let size = textinput::field_size(
            style,
            (editor.region.right() as f64 - at.x).max(80.0),
            (editor.region.bottom() as f64 - at.y).max(24.0),
        );
        // The field is placed in desktop units and flipped into that window's
        // view space by the same helper every other conversion goes through.
        let in_view = coords::desktop_rect_in_view(
            Rect::new(
                at.x.round() as i32,
                at.y.round() as i32,
                size.width.round() as i32,
                size.height.round() as i32,
            ),
            screen,
        );
        let frame = CGRect::new(
            CGPoint::new(in_view.x, in_view.y),
            CGSize::new(in_view.width, in_view.height),
        );
        Some((index, frame, style))
    });

    let Some((index, frame, style)) = placement else {
        return;
    };
    let window = WINDOWS.with(|w| w.borrow().get(index).cloned());
    let Some(window) = window else { return };

    let initial = editing
        .as_ref()
        .map(|(_, text)| text.as_str())
        .unwrap_or("");
    if let Some(input) = textinput::begin(mtm, &window, frame, at, style, initial) {
        with_state(|s| {
            s.text = Some(input);
            s.editing_text = editing.map(|(index, _)| index);
        });
    }
}

fn end_text(keep: bool, mtm: MainThreadMarker) {
    // Cleared whatever happens next: the label it names is hidden while the
    // field is open, and an abandoned edit must not leave it invisible.
    let (taken, editing) = with_state(|s| (s.text.take(), s.editing_text.take()));
    let Some(input) = taken else { return };

    let text = input.text();
    let at = input.at;
    let window = WINDOWS.with(|w| w.borrow().first().cloned());
    // The field lives on whichever window is key; asking that window to give
    // up first responder is what dismisses the input method cleanly.
    if let Some(window) = window {
        input.end(&window);
    }

    if keep {
        let action = with_state(|s| match s.editor() {
            Some(editor) => {
                // Only the platform can measure a font; the editor stores the
                // size so the label can be hit-tested and dragged later.
                match editing {
                    // An edited label keeps its own style, so it has to be
                    // measured with that style rather than the toolbar's.
                    Some(index) => {
                        let style = editor.text_style(index).unwrap_or(editor.style);
                        let size = render::measure_text(&text, style);
                        editor.replace_text(index, &text, size)
                    }
                    None => {
                        let size = render::measure_text(&text, editor.style);
                        editor.add_text(at, &text, size)
                    }
                }
            }
            None => EditAction::Idle,
        });
        after(action, mtm);
    }
    invalidate(mtm);
}

// --- plumbing ---------------------------------------------------------------

fn with_state<T>(f: impl FnOnce(&mut OverlayState) -> T) -> T
where
    T: Default,
{
    ACTIVE.with(|active| match active.borrow_mut().as_mut() {
        Some(state) => f(state),
        None => T::default(),
    })
}

/// Repaint the area the selection, toolbar and readout occupy.
/// Ask every overlay window to repaint.
///
/// Deliberately the whole view rather than the rectangles that changed. An
/// earlier version invalidated only the selection, the toolbar and the
/// magnifier, and the magnifier smeared a trail across the screen as it
/// moved — the arithmetic was right and the rectangles were right, but
/// something between `setNeedsDisplayInRect` and the window server was not
/// putting the old area back. Repainting everything is one image blit and one
/// fill on a frozen frame, so the simple version is fast enough to be the
/// right answer.
fn invalidate(mtm: MainThreadMarker) {
    let windows = NSApplication::sharedApplication(mtm).windows();
    for window in windows.iter() {
        let Some(view) = window.contentView() else {
            continue;
        };
        if let Ok(view) = view.downcast::<OverlayView>() {
            view.setNeedsDisplay(true);
        }
    }
}

/// Where an event happened, in desktop units.
fn desktop_location(event: &NSEvent, mtm: MainThreadMarker) -> Point {
    let local = event.locationInWindow();
    let (x, y) = match event.window(mtm) {
        // `locationInWindow` stays relative to the window that received the
        // mouse-down even when the pointer has left it, which is exactly what
        // a drag across screens needs.
        Some(window) => {
            let origin = window.frame().origin;
            (origin.x + local.x, origin.y + local.y)
        }
        None => {
            // An event with no window reports `locationInWindow` in screen
            // coordinates already, which is what AppKit documents and what
            // makes synthetic events land where they say they do.
            (local.x, local.y)
        }
    };
    let primary_height =
        ACTIVE.with(|a| a.borrow().as_ref().map(|s| s.primary_height).unwrap_or(0.0));
    coords::point_to_desktop(x, y, primary_height)
}

// --- drawing ----------------------------------------------------------------

fn draw_screen(state: &OverlayState, index: usize) {
    let Some(screen) = state.screens.get(index) else {
        return;
    };
    let Some(graphics) = NSGraphicsContext::currentContext() else {
        return;
    };
    let context = graphics.CGContext();

    CGContext::save_g_state(Some(&context));
    render::apply_desktop_transform(&context, screen.bounds, 1.0);

    // 1. The frozen desktop, then a wash of black over it.
    render::draw_image(&context, &screen.image, screen.bounds);
    render::fill(&context, screen.bounds, render::SHADE, state.dim_alpha);

    match &state.phase {
        Phase::Selecting(selection) => {
            render::draw_hint(&context, screen.bounds, state.desktop);
            if let Some(region) = selection.current_rect() {
                render::clipped(&context, region, || {
                    render::draw_image(&context, &screen.image, screen.bounds);
                });
                render::draw_selection_border(&context, region);
                // Say so when "Save as" is already armed. Without this, a
                // capture started from the menu's save entry looks exactly
                // like an ordinary one, and the user finds out only when a
                // file dialog appears.
                let label = if state.save_mode {
                    format!(
                        "{}   ·   {}",
                        size_label(region),
                        litecap_core::i18n::current().badge_save_as
                    )
                } else {
                    size_label(region)
                };
                render::draw_badge(&context, &label, region, screen.bounds, state.desktop);
            }
        }
        Phase::Editing(editor) => {
            render::clipped(&context, editor.region, || {
                render::draw_image(&context, &screen.image, screen.bounds);
            });
            render::draw_document(
                &context,
                &editor.doc,
                editor.preview(),
                editor.region,
                state.mosaic.as_ref(),
                state.editing_text,
            );
            render::draw_crop_frame(&context, editor.region);
            // After the crop frame, so a mark's grips sit on top of the
            // crop's where the two overlap — which matches what a press does.
            if let Some(shape) = editor.selected_shape() {
                render::draw_shape_handles(&context, shape);
            }
            render::draw_badge(
                &context,
                &size_label(editor.region),
                editor.region,
                screen.bounds,
                state.desktop,
            );
            render::draw_toolbar(
                &context,
                &state.toolbar,
                toolbar::frame(&state.toolbar, state.toolbar_origin),
                editor,
            );
            if let Some(item) = state.hovered {
                if let Some(button) =
                    toolbar::button_rect(&state.toolbar, state.toolbar_origin, item)
                {
                    render::draw_tooltip(
                        &context,
                        item.tooltip(editor.tool, litecap_core::i18n::current()),
                        button,
                        screen.bounds,
                        state.desktop,
                    );
                }
            }
        }
    }

    // Drawn last so it sits over everything, and in both phases from one
    // place — the rule for when it appears lives in `loupe_cursor`.
    if let Some(cursor) = state.loupe_cursor() {
        render::draw_loupe(
            &context,
            &screen.image,
            screen.bounds,
            cursor,
            state.desktop,
            litecap_core::loupe::Readout {
                sample: state.frame.sample(cursor),
                format: state.colour_format,
                copied: state.colour_copied,
            },
        );
    }

    CGContext::restore_g_state(Some(&context));
}

#[cfg(test)]
mod key_mapping_tests {
    use super::*;

    /// The arrow codes are positional and easy to transpose; a swapped pair
    /// moves the crop the wrong way and nothing else notices.
    #[test]
    fn each_arrow_moves_the_way_it_points() {
        for (code, dx, dy) in [
            (KEY_LEFT, -1, 0),
            (KEY_RIGHT, 1, 0),
            (KEY_UP, 0, -1),
            (KEY_DOWN, 0, 1),
        ] {
            assert_eq!(
                arrow_key(code, false, false),
                Some(EditorKey::Nudge { dx, dy }),
                "key code {code}"
            );
        }
    }

    #[test]
    fn the_modifiers_pick_grow_or_shrink_and_command_wins() {
        assert_eq!(
            arrow_key(KEY_RIGHT, true, false),
            Some(EditorKey::Grow { dx: 1, dy: 0 })
        );
        assert_eq!(
            arrow_key(KEY_RIGHT, false, true),
            Some(EditorKey::Shrink { dx: 1, dy: 0 })
        );
        // Both down at once is ambiguous; growing is the one that cannot
        // silently destroy a careful selection.
        assert_eq!(
            arrow_key(KEY_RIGHT, true, true),
            Some(EditorKey::Grow { dx: 1, dy: 0 })
        );
    }

    #[test]
    fn nothing_else_is_swallowed() {
        for code in [KEY_S, KEY_Z, KEY_C, KEY_P, KEY_RETURN, KEY_ESCAPE] {
            assert_eq!(arrow_key(code, false, false), None, "key code {code}");
        }
    }
}
