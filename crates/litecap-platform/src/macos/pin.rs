//! Pinned captures: floating windows that stay on the screen.
//!
//! Unlike every other window in this backend, a pin outlives the call that
//! created it. It is not modal, it runs no nested event loop, and it is still
//! there after the capture that made it has been forgotten — so it is driven
//! by ordinary responder methods on a view, pumped by the application's own
//! run loop, and its pixels are owned here rather than borrowed.
//!
//! What a gesture *means* is [`litecap_core::pin`]; this only translates
//! AppKit events into it and paints the answer.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSCursor, NSEvent, NSEventModifierFlags, NSFloatingWindowLevel,
    NSPanel, NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindowCollectionBehavior,
    NSWindowStyleMask,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGImage};

use litecap_core::geom::{Point, Rect};
use litecap_core::image::Bgra8;
use litecap_core::pin::{Pin, PinEffect, PinKey};

use super::{cg, clipboard, coords, monitors, save};
use crate::Result;

/// Everything one pinned capture owns.
struct Entry {
    id: usize,
    window: Retained<PinWindow>,
    /// The pixels, kept so the pin can still be copied or saved later.
    image: Bgra8,
    drawable: CFRetained<CGImage>,
    pin: Pin,
    primary_height: f64,
}

thread_local! {
    static PINS: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    /// Closed pins, held until the next event.
    ///
    /// A pin is closed from inside one of its own view's methods, and dropping
    /// the window there would free the object whose method is running. They
    /// are parked here instead and released at the top of the next event,
    /// by which time no frame of theirs is on the stack.
    static DOOMED: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    static NEXT_ID: RefCell<usize> = const { RefCell::new(1) };
}

fn reap() {
    DOOMED.with(|d| d.borrow_mut().clear());
}

// --- AppKit subclasses ------------------------------------------------------

define_class!(
    /// A borderless panel that can still take key events.
    ///
    /// `NonactivatingPanel` is what keeps a pin from yanking the user out of
    /// whatever they were doing when it appears; `canBecomeKeyWindow` is what
    /// lets it answer a keystroke once they click on it anyway.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "LiteCapPinWindow"]
    struct PinWindow;

    impl PinWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            true
        }

        /// A pin made while a modal window is up can still be moved and
        /// closed.
        #[unsafe(method(worksWhenModal))]
        fn works_when_modal(&self) -> bool {
            true
        }
    }
);

define_class!(
    /// The image, and every gesture that acts on it.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "LiteCapPinView"]
    #[ivars = usize]
    struct PinView;

    impl PinView {
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            // Only while solid: a faded pin has to let the desktop through.
            with_pin(*self.ivars(), |e| e.pin.opacity() >= 1.0).unwrap_or(false)
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        /// Act on the first click rather than spending it on focus. A pin the
        /// user has to click twice to drag feels broken.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: *mut NSEvent) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            draw(*self.ivars());
        }

        /// The pointer came onto the pin: show the close button.
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            reap();
            hover(*self.ivars(), true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            hover(*self.ivars(), false);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            reap();
            let id = *self.ivars();
            // The button first: a press on it closes the pin rather than
            // starting to drag it.
            let at = pointer(id);
            if with_pin(id, |e| e.pin.hit_close(at)).unwrap_or(false) {
                close(id);
                return;
            }
            // Two clicks means "put it away", which is the gesture people
            // reach for before they have learned that Escape works.
            if event.clickCount() >= 2 {
                close(id);
                return;
            }
            NSCursor::closedHandCursor().push();
            with_pin_mut(id, |e| e.pin.press(at));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _event: &NSEvent) {
            let id = *self.ivars();
            let at = pointer(id);
            let moved = with_pin_mut(id, |e| e.pin.drag_to(at)).unwrap_or(false);
            if moved {
                reposition(id);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            let id = *self.ivars();
            NSCursor::closedHandCursor().pop();
            with_pin_mut(id, |e| {
                e.pin.release();
                e.pin.keep_reachable(&monitors_or_empty());
            });
            reposition(id);
        }

        /// Right-click puts a pin away, the same as Escape.
        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _event: &NSEvent) {
            reap();
            close(*self.ivars());
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            reap();
            let id = *self.ivars();
            let dy = event.scrollingDeltaY();
            // Trackpads report fractions of a line; a notch is whatever adds
            // up to one, so a slow two-finger drag zooms smoothly instead of
            // doing nothing until it crosses an integer.
            let notches = if dy > 0.0 {
                dy.clamp(1.0, 3.0) as i32
            } else if dy < 0.0 {
                dy.clamp(-3.0, -1.0) as i32
            } else {
                return;
            };
            let flags = event.modifierFlags();
            let fade = flags.contains(NSEventModifierFlags::Command);
            let at = pointer(id);
            let effect = with_pin_mut(id, |e| e.pin.wheel(notches, at, fade));
            apply(id, effect.unwrap_or_default());
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            reap();
            let id = *self.ivars();
            let flags = event.modifierFlags();
            let command = flags.contains(NSEventModifierFlags::Command);
            let Some(key) = key_for(event, command) else {
                return;
            };
            let effect = with_pin_mut(id, |e| e.pin.on_key(key));
            apply(id, effect.unwrap_or_default());
        }
    }
);

/// Which [`PinKey`], if any, a keystroke stands for.
///
/// Command is the macOS spelling throughout — Command-C copies here exactly
/// as it does everywhere else on the system.
fn key_for(event: &NSEvent, command: bool) -> Option<PinKey> {
    const KEY_ESCAPE: u16 = 53;
    const KEY_LEFT: u16 = 123;
    const KEY_RIGHT: u16 = 124;
    const KEY_DOWN: u16 = 125;
    const KEY_UP: u16 = 126;

    let code = event.keyCode();
    match code {
        KEY_ESCAPE => return Some(PinKey::Close),
        KEY_LEFT => return Some(PinKey::Nudge { dx: -1, dy: 0 }),
        KEY_RIGHT => return Some(PinKey::Nudge { dx: 1, dy: 0 }),
        KEY_UP => return Some(PinKey::Nudge { dx: 0, dy: -1 }),
        KEY_DOWN => return Some(PinKey::Nudge { dx: 0, dy: 1 }),
        _ => {}
    }
    let characters = event.charactersIgnoringModifiers()?;
    let text = characters.to_string();
    let ch = text.chars().next()?.to_ascii_lowercase();
    match (ch, command) {
        ('w', true) => Some(PinKey::Close),
        ('c', true) => Some(PinKey::Copy),
        ('s', true) => Some(PinKey::Save),
        ('0', _) => Some(PinKey::ActualSize),
        ('=', _) | ('+', _) => Some(PinKey::ZoomIn),
        ('-', _) | ('_', _) => Some(PinKey::ZoomOut),
        ('[', _) => Some(PinKey::Fade),
        (']', _) => Some(PinKey::Solidify),
        _ => None,
    }
}

// --- the registry -----------------------------------------------------------

fn with_pin<T>(id: usize, body: impl FnOnce(&Entry) -> T) -> Option<T> {
    PINS.with(|pins| pins.borrow().iter().find(|e| e.id == id).map(body))
}

fn with_pin_mut<T>(id: usize, body: impl FnOnce(&mut Entry) -> T) -> Option<T> {
    PINS.with(|pins| pins.borrow_mut().iter_mut().find(|e| e.id == id).map(body))
}

fn monitors_or_empty() -> litecap_core::geom::VirtualDesktop {
    MainThreadMarker::new()
        .and_then(|mtm| monitors::enumerate(mtm).ok())
        .unwrap_or_else(|| litecap_core::geom::VirtualDesktop::new(Vec::new()))
}

/// Where the pointer is, in desktop units.
fn pointer(id: usize) -> Point {
    let height = with_pin(id, |e| e.primary_height).unwrap_or(0.0);
    let location = NSEvent::mouseLocation();
    coords::point_to_desktop(location.x, location.y, height)
}

fn apply(id: usize, effect: PinEffect) {
    match effect {
        PinEffect::Idle => {}
        PinEffect::Redraw => reposition(id),
        PinEffect::Close => close(id),
        PinEffect::Copy => {
            let _ = with_pin(id, |e| clipboard::copy_image(&e.image));
        }
        PinEffect::Save => save_pin(id),
    }
}

/// Note that the pointer came or went, and repaint if that changed anything.
fn hover(id: usize, inside: bool) {
    if with_pin_mut(id, |e| e.pin.set_hovered(inside)).unwrap_or(false) {
        redraw(id);
    }
}

/// Repaint without touching the frame, for things that change what the pin
/// looks like rather than where it is.
fn redraw(id: usize) {
    let Some(window) = with_pin(id, |e| e.window.clone()) else {
        return;
    };
    if let Some(view) = window.contentView() {
        view.setNeedsDisplay(true);
    }
}

/// Move and resize the window to wherever the pin now says it belongs.
fn reposition(id: usize) {
    let Some((rect, opacity, window)) = with_pin(id, |e| {
        (e.pin.rect(), e.pin.opacity(), e.window.clone())
    }) else {
        return;
    };
    let height = with_pin(id, |e| e.primary_height).unwrap_or(0.0);
    let placed = coords::to_appkit(rect, height);
    {
        window.setAlphaValue(opacity);
        window.setFrame_display(
            CGRect::new(
                CGPoint::new(placed.x, placed.y),
                CGSize::new(placed.width, placed.height),
            ),
            true,
        );
        // The shadow is computed from the old shape otherwise, so a zoomed
        // pin keeps the outline of the size it used to be.
        window.invalidateShadow();
    }
}

fn close(id: usize) {
    let taken = PINS.with(|pins| {
        let mut pins = pins.borrow_mut();
        pins.iter().position(|e| e.id == id).map(|i| pins.remove(i))
    });
    let Some(entry) = taken else { return };
    entry.window.orderOut(None);
    // Parked, not dropped: this runs inside the view's own method.
    DOOMED.with(|d| d.borrow_mut().push(entry));
}

fn save_pin(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some((image, suggested)) = with_pin(id, |e| {
        (e.image.clone(), super::wall_clock().suggested_file_name())
    }) else {
        return;
    };
    let Ok(Some(path)) = save::ask_save_path(mtm, &suggested) else {
        return;
    };
    if let Ok(png) = image.to_png() {
        let _ = std::fs::write(path, png);
    }
}

fn draw(id: usize) {
    use objc2_app_kit::NSGraphicsContext;

    let Some((drawable, size, button)) = with_pin(id, |e| {
        let r = e.pin.rect();
        let button = e.pin.is_hovered().then(|| e.pin.close_button()).flatten();
        (e.drawable.clone(), (r.width as f64, r.height as f64), button)
    }) else {
        return;
    };
    let Some(graphics) = NSGraphicsContext::currentContext() else {
        return;
    };
    let context = graphics.CGContext();
    // A plain, unflipped view: Core Graphics draws the image the right way up
    // without the local flip the overlay needs.
    CGContext::draw_image(
        Some(&context),
        CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(size.0, size.1)),
        Some(&drawable),
    );

    // A hairline, because a pin has to read as an object sitting on the
    // desktop rather than as part of it. Without one, a screenshot of a pale
    // window pinned over a pale desktop has no edge at all.
    CGContext::set_rgb_stroke_color(Some(&context), 0.0, 0.0, 0.0, 0.35);
    CGContext::set_line_width(Some(&context), 1.0);
    CGContext::stroke_rect(
        Some(&context),
        CGRect::new(
            CGPoint::new(0.5, 0.5),
            CGSize::new(size.0 - 1.0, size.1 - 1.0),
        ),
    );

    if let Some(b) = button {
        draw_close_button(&context, b, size.1);
    }
}

/// The close button: a dark disc with a white cross, drawn only while the
/// pointer is on the pin.
///
/// `view_height` flips the button's top-left origin into this view's own
/// bottom-left one. It is drawn rather than made a real `NSButton` because the
/// pin is one borderless view that already owns every click on it, and a
/// subview would take its own share of them.
fn draw_close_button(ctx: &CGContext, b: litecap_core::geom::RectF, view_height: f64) {
    let rect = CGRect::new(
        CGPoint::new(b.x, view_height - b.y - b.height),
        CGSize::new(b.width, b.height),
    );

    // Dark disc, then a pale rim: on a dark screenshot the disc alone has no
    // edge, and on a light one the rim is what stops it looking like a hole.
    CGContext::set_rgb_fill_color(Some(ctx), 0.09, 0.09, 0.11, 0.78);
    CGContext::fill_ellipse_in_rect(Some(ctx), rect);
    CGContext::set_rgb_stroke_color(Some(ctx), 1.0, 1.0, 1.0, 0.5);
    CGContext::set_line_width(Some(ctx), 1.0);
    CGContext::stroke_ellipse_in_rect(
        Some(ctx),
        CGRect::new(
            CGPoint::new(rect.origin.x + 0.5, rect.origin.y + 0.5),
            CGSize::new(rect.size.width - 1.0, rect.size.height - 1.0),
        ),
    );

    let pad = b.width * 0.33;
    let (l, r) = (rect.origin.x + pad, rect.origin.x + b.width - pad);
    let (bt, tp) = (rect.origin.y + pad, rect.origin.y + b.height - pad);
    CGContext::set_rgb_stroke_color(Some(ctx), 1.0, 1.0, 1.0, 0.95);
    CGContext::set_line_width(Some(ctx), 1.8);
    CGContext::set_line_cap(Some(ctx), objc2_core_graphics::CGLineCap::Round);
    CGContext::begin_path(Some(ctx));
    CGContext::move_to_point(Some(ctx), l, bt);
    CGContext::add_line_to_point(Some(ctx), r, tp);
    CGContext::move_to_point(Some(ctx), l, tp);
    CGContext::add_line_to_point(Some(ctx), r, bt);
    CGContext::stroke_path(Some(ctx));
}

/// Where every pin currently sits, oldest first.
pub(crate) fn rects() -> Vec<Rect> {
    PINS.with(|pins| pins.borrow().iter().map(|e| e.pin.rect()).collect())
}

// --- entry point ------------------------------------------------------------

/// Put `image` on the screen as a floating window over `at`.
pub(crate) fn show(mtm: MainThreadMarker, image: Bgra8, at: Rect) -> Result<()> {
    reap();

    let Some(drawable) = cg::bgra_to_cgimage(&image) else {
        return Err(crate::PlatformError::Os {
            what: "the capture could not be prepared for pinning",
            code: 0,
        });
    };

    let mut pin = Pin::new(at);
    let desktop = monitors::enumerate(mtm)?;
    pin.keep_reachable(&desktop);
    let primary_height = monitors::primary_height(mtm);
    let placed = coords::to_appkit(pin.rect(), primary_height);

    let frame = CGRect::new(
        CGPoint::new(placed.x, placed.y),
        CGSize::new(placed.width, placed.height),
    );
    let window: Retained<PinWindow> = unsafe {
        msg_send![
            PinWindow::alloc(mtm),
            initWithContentRect: frame,
            styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            backing: NSBackingStoreType::Buffered,
            defer: false,
        ]
    };

    let id = NEXT_ID.with(|n| {
        let mut n = n.borrow_mut();
        let id = *n;
        *n += 1;
        id
    });

    let view = PinView::alloc(mtm).set_ivars(id);
    let view: Retained<PinView> = unsafe {
        msg_send![
            super(view),
            initWithFrame: CGRect::new(
                CGPoint::new(0.0, 0.0),
                CGSize::new(placed.width, placed.height),
            ),
        ]
    };

    unsafe {
        window.setLevel(NSFloatingWindowLevel);
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(true);
        window.setMovableByWindowBackground(false);
        window.setReleasedWhenClosed(false);
        // Follow the user between spaces, and stay out of Mission Control's
        // window shuffling: a pin is a note stuck to the screen, not a
        // document window.
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        // Hover has to work while the pin is not the key window, and the
        // area has to follow the view when a zoom resizes it -- which is what
        // `InVisibleRect` does, so there is nothing to rebuild later.
        let tracking = NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0)),
            NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect,
            Some(&view),
            None,
        );
        view.addTrackingArea(&tracking);
        window.setContentView(Some(&view));
        // Ordered front without activating: the pin appears over everything
        // and the user keeps typing wherever they were.
        window.orderFrontRegardless();
    }

    PINS.with(|pins| {
        pins.borrow_mut().push(Entry {
            id,
            window,
            image,
            drawable,
            pin,
            primary_height,
        })
    });
    Ok(())
}
