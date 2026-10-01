//! The "Send to a device" panel.
//!
//! One window, open for as long as the offer is: a QR code, the link under it
//! in plain text, what the link is worth (nothing is encrypted), how long is
//! left, and the three things the user can do — AirDrop it instead, copy the
//! link, or stop.
//!
//! The panel *is* the socket's lifetime. There is no state to leave behind: it
//! opens, it serves, it closes, and the bytes go with it.

use std::cell::RefCell;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSButton, NSControl, NSFont, NSImage, NSImageView,
    NSLineBreakMode, NSModalResponseContinue, NSTextField, NSView, NSWindow, NSWindowDelegate,
    NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSNotification, NSObjectProtocol, NSString};

use litecap_core::transfer::{OfferState, Payload};
use litecap_core::{i18n, qr};

use super::{airdrop, cg, clipboard};
use crate::localserve::LiveOffer;
use crate::{PlatformError, Result};

/// Pixels per QR module. Two device pixels per module on a Retina screen is
/// the point where phone cameras stop struggling.
const QR_SCALE: u32 = 8;
/// How wide the QR is drawn, in points.
const QR_POINTS: f64 = 210.0;
const MARGIN: f64 = 20.0;
const BUTTON_GAP: f64 = 8.0;
const BUTTON_HEIGHT: f64 = 28.0;
/// How often the panel looks at the clock and the delivery count.
const TICK: Duration = Duration::from_millis(120);

thread_local! {
    static STATE: RefCell<Option<PanelState>> = const { RefCell::new(None) };
}

struct PanelState {
    /// `None` when there is no network to serve on; AirDrop still works.
    live: Option<LiveOffer>,
    png: Vec<u8>,
    status: Retained<NSTextField>,
    link: Retained<NSTextField>,
    /// Cleared when the offer expires: a QR code that no longer works is
    /// worse than none, because someone will scan it and wait.
    qr: Retained<NSImageView>,
    copy: Retained<NSButton>,
    stop_pressed: bool,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapSendTarget"]
    struct SendTarget;

    unsafe impl NSObjectProtocol for SendTarget {}

    unsafe impl NSWindowDelegate for SendTarget {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            stop();
        }
    }

    impl SendTarget {
        #[unsafe(method(snapAirDrop:))]
        fn airdrop(&self, _sender: Option<&AnyObject>) {
            let png = STATE.with(|s| s.borrow().as_ref().map(|s| s.png.clone()));
            if let (Some(png), Some(mtm)) = (png, MainThreadMarker::new()) {
                let _ = airdrop::send(mtm, &png);
            }
        }

        #[unsafe(method(snapCopyLink:))]
        fn copy_link(&self, _sender: Option<&AnyObject>) {
            let url = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .and_then(|s| s.live.as_ref().map(|l| l.offer.url()))
            });
            if let Some(url) = url {
                let _ = clipboard::copy_text(&url);
            }
        }

        #[unsafe(method(snapStop:))]
        fn stop_button(&self, _sender: Option<&AnyObject>) {
            stop();
        }
    }
);

/// End the offer. The socket closes with the [`LiveOffer`] it belongs to.
fn stop() {
    STATE.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            state.live = None;
            state.stop_pressed = true;
        }
    });
}

/// Show the panel and stay until the user closes it.
pub(crate) fn show(mtm: MainThreadMarker, png: &[u8], file_name: &str) -> Result<()> {
    // Built in a pool of its own: this runs from a handler outside the tray
    // loop's pool (see `pump` in mod.rs), and everything AppKit autoreleases
    // while the window is put together would otherwise live for good. The
    // modal loop stays outside the pool -- a pool spanning a nested event
    // loop is the nesting that segfaults. `target` comes out with the window
    // because the window and its controls only point at it weakly: it has to
    // outlive the modal loop, not just the build.
    let (window, _target, app) = objc2::rc::autoreleasepool(|_| -> Result<_> {
        let strings = i18n::current();

        // Start serving before the window exists: if there is no network to serve
        // on, the panel says so instead of showing a link to nowhere.
        let live = LiveOffer::start(
            Payload {
                png: png.to_vec(),
                file_name: file_name.to_string(),
            },
            random_bytes()?,
        )
        .ok();

        let width = QR_POINTS + MARGIN * 2.0;
        let window: Retained<NSWindow> = unsafe {
            msg_send![
                NSWindow::alloc(mtm),
                initWithContentRect: CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, 460.0)),
                styleMask: NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ]
        };
        window.setTitle(&NSString::from_str(strings.send_title));
        let target: Retained<SendTarget> = unsafe { msg_send![SendTarget::alloc(mtm), init] };
        let content = window
            .contentView()
            .ok_or(PlatformError::Unsupported("no window content"))?;

        // --- the QR code, or the reason there is none.
        let qr_view = NSImageView::new(mtm);
        if let Some(image) = live
            .as_ref()
            .and_then(|live| qr::encode(&live.offer.url()))
            .map(|grid| qr::render(&grid, QR_SCALE))
            .and_then(|bitmap| cg::bgra_to_cgimage(&bitmap))
            .map(|cgimage| {
                NSImage::initWithCGImage_size(
                    NSImage::alloc(),
                    &cgimage,
                    CGSize::new(QR_POINTS, QR_POINTS),
                )
            })
        {
            qr_view.setImage(Some(&image));
        }
        content.addSubview(&qr_view);

        let scan = label(mtm, strings.send_scan, 13.0, false);
        let link = label(mtm, "", 12.0, true);
        let plaintext = label(mtm, strings.send_plaintext, 11.0, false);
        let status = label(mtm, strings.send_waiting, 13.0, false);
        if live.is_none() {
            scan.setStringValue(&NSString::from_str(strings.send_no_network));
            status.setStringValue(&NSString::from_str(""));
            plaintext.setStringValue(&NSString::from_str(""));
        } else if let Some(live) = live.as_ref() {
            link.setStringValue(&NSString::from_str(&live.offer.url()));
        }
        for view in [&scan, &link, &plaintext, &status] {
            content.addSubview(view);
        }

        let airdrop_button = button(mtm, strings.send_airdrop, sel!(snapAirDrop:), &target);
        let copy_button = button(mtm, strings.send_copy_link, sel!(snapCopyLink:), &target);
        let stop_button = button(mtm, strings.send_stop, sel!(snapStop:), &target);
        copy_button.setEnabled(live.is_some());
        for view in [&airdrop_button, &copy_button, &stop_button] {
            content.addSubview(view);
        }

        // --- lay it out, top down, sizing the window around its text.
        let natural = |control: &NSControl| {
            control.sizeToFit();
            control.frame().size
        };
        let button_sizes: Vec<CGSize> = [&airdrop_button, &copy_button, &stop_button]
            .iter()
            .map(|b| natural(b))
            .collect();
        let buttons_width: f64 = button_sizes.iter().map(|s| s.width).sum::<f64>() + BUTTON_GAP * 2.0;
        // Wide enough for the QR, the buttons, and a link that wraps to two
        // lines rather than being cut in half.
        let width = (QR_POINTS + MARGIN * 2.0)
            .max(buttons_width + MARGIN * 2.0)
            .max(320.0);
        let text_width = width - MARGIN * 2.0;

        let mut rows: Vec<(&NSTextField, f64)> = Vec::new();
        for field in [&scan, &link, &plaintext, &status] {
            // Two lines of this font, so nothing is clipped in any language.
            let height = (field.font().map(|f| f.pointSize()).unwrap_or(13.0) * 1.35 * 2.0).ceil();
            rows.push((field, height));
        }

        let mut top = MARGIN;
        let qr_top = top;
        top += QR_POINTS + 16.0;
        let mut text_top = top;
        for (_, height) in &rows {
            text_top += height + 4.0;
        }
        let buttons_top = text_top + 8.0;
        let height = buttons_top + BUTTON_HEIGHT + MARGIN;

        window.setContentSize(CGSize::new(width, height));
        place(
            &qr_view,
            (width - QR_POINTS) / 2.0,
            qr_top,
            QR_POINTS,
            QR_POINTS,
            height,
        );
        let mut y = top;
        for (field, row_height) in rows {
            place(field, MARGIN, y, text_width, row_height, height);
            y += row_height + 4.0;
        }
        let mut x = MARGIN;
        for (button, size) in [&airdrop_button, &copy_button, &stop_button]
            .into_iter()
            .zip(button_sizes)
        {
            place(button, x, buttons_top, size.width, BUTTON_HEIGHT, height);
            x += size.width + BUTTON_GAP;
        }

        STATE.with(|slot| {
            *slot.borrow_mut() = Some(PanelState {
                live,
                png: png.to_vec(),
                status: status.clone(),
                link: link.clone(),
                qr: qr_view.clone(),
                copy: copy_button.clone(),
                stop_pressed: false,
            })
        });

        window.setDelegate(Some(ProtocolObject::from_ref(&*target)));
        let app = NSApplication::sharedApplication(mtm);
        super::activate_app(&app);
        window.center();
        window.makeKeyAndOrderFront(None);
        Ok((window, target, app))
    })?;

    // A modal *session* rather than a modal loop: the panel has a countdown
    // and a delivery count to keep up to date, so it needs to be handed the
    // thread back between events.
    let session = app.beginModalSessionForWindow(&window);
    loop {
        // A pool per turn, as the tray loop does it: each turn runs the
        // session once and returns, so nothing re-enters across it.
        let carry_on = objc2::rc::autoreleasepool(|_| {
            let response = unsafe { app.runModalSession(session) };
            response == NSModalResponseContinue && tick()
        });
        if !carry_on {
            break;
        }
        std::thread::sleep(TICK);
    }
    unsafe { app.endModalSession(session) };

    // Taking the state closes the socket, whatever ended the loop.
    objc2::rc::autoreleasepool(|_| {
        STATE.with(|slot| slot.borrow_mut().take());
        window.orderOut(None);
        window.close();
    });
    Ok(())
}

/// Update the countdown and the delivery count. Returns false when done.
fn tick() -> bool {
    STATE.with(|slot| {
        let mut borrowed = slot.borrow_mut();
        let Some(state) = borrowed.as_mut() else {
            return false;
        };
        if state.stop_pressed {
            return false;
        }
        let strings = i18n::current();
        let Some(live) = state.live.as_ref() else {
            // No network: nothing to count down, and AirDrop is still there.
            return true;
        };
        let text = match live.state() {
            OfferState::Waiting => {
                let left = live.remaining().as_secs();
                format!(
                    "{}  ·  {}:{:02}",
                    strings.send_waiting,
                    left / 60,
                    left % 60
                )
            }
            OfferState::Delivered(n) => {
                let left = live.remaining().as_secs();
                let mut text = strings.send_delivered.to_string();
                if n > 1 {
                    text.push_str(&format!(" ×{n}"));
                }
                if !live.remaining().is_zero() {
                    text.push_str(&format!("  ·  {}:{:02}", left / 60, left % 60));
                }
                text
            }
            OfferState::Expired => {
                state.link.setStringValue(&NSString::from_str(""));
                state.qr.setImage(None);
                state.copy.setEnabled(false);
                strings.send_expired.to_string()
            }
        };
        state.status.setStringValue(&NSString::from_str(&text));
        true
    })
}

/// 16 bytes from the operating system's randomness, for the URL's token.
fn random_bytes() -> Result<[u8; 16]> {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut bytes = [0u8; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(bytes)
    }
    #[cfg(not(unix))]
    {
        Err(PlatformError::Unsupported("no randomness source"))
    }
}

fn label(mtm: MainThreadMarker, text: &str, size: f64, selectable: bool) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setFont(Some(&NSFont::systemFontOfSize(size)));
    field.setUsesSingleLineMode(false);
    field.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    field.setMaximumNumberOfLines(2);
    // The link is selectable so it can be typed out or copied by hand on a
    // machine with no camera in the room.
    field.setSelectable(selectable);
    field
}

fn button(
    mtm: MainThreadMarker,
    title: &str,
    action: objc2::runtime::Sel,
    target: &SendTarget,
) -> Retained<NSButton> {
    unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str(title),
            Some(target),
            Some(action),
            mtm,
        )
    }
}

/// Place a view from the top down; AppKit's y grows upward.
fn place(view: &NSView, x: f64, top: f64, w: f64, h: f64, height: f64) {
    view.setFrame(CGRect::new(
        CGPoint::new(x, height - top - h),
        CGSize::new(w, h),
    ));
}
