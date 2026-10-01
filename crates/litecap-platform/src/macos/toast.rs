//! The "Copied" confirmation.
//!
//! A rounded, click-through, never-activating panel that disappears on its
//! own. It cannot take focus and cannot be clicked, so it never interrupts the
//! paste the user is already reaching for.
//!
//! There is no `NSTimer`: the panel's deadline is handed to the main event
//! loop, which is already waiting on `nextEventMatchingMask` and simply wakes
//! up then. One fewer object with a lifetime to get wrong.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSFont, NSPanel, NSScreenSaverWindowLevel, NSTextField, NSView,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use std::ptr::NonNull;

use block2::RcBlock;
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer};

use litecap_core::geom::{Rect, VirtualDesktop};

use super::coords;
use crate::Result;

/// Long enough to register, short enough never to be in the way.
const VISIBLE: Duration = Duration::from_millis(1_100);

thread_local! {
    static PANEL: RefCell<Option<Retained<NSPanel>>> = const { RefCell::new(None) };
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Show the confirmation near `near`, or centred on the primary screen.
pub(crate) fn show(
    mtm: MainThreadMarker,
    text: &str,
    near: Option<Rect>,
    desktop: &VirtualDesktop,
) -> Result<()> {
    dismiss();

    let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    label.setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
    label.setTextColor(Some(&NSColor::whiteColor()));
    label.sizeToFit();
    let text_size = label.frame().size;

    let pad_x = 18.0;
    let pad_y = 10.0;
    let width = text_size.width + pad_x * 2.0;
    let height = text_size.height + pad_y * 2.0;

    let anchor = near
        .or_else(|| desktop.primary().map(|m| m.bounds))
        .unwrap_or_default();
    let desktop_bounds = desktop.bounds();
    let x = (anchor.x + (anchor.width - width as i32) / 2)
        .clamp(desktop_bounds.x, desktop_bounds.right() - width as i32);
    let y = (anchor.bottom() + 12).clamp(
        desktop_bounds.y,
        (desktop_bounds.bottom() - height as i32 - 8).max(desktop_bounds.y),
    );
    let placed = coords::to_appkit(
        Rect::new(x, y, width as i32, height as i32),
        super::monitors::primary_height(mtm),
    );

    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        CGRect::new(CGPoint::new(placed.x, placed.y), CGSize::new(width, height)),
        // NonactivatingPanel is what keeps the user's frontmost app front.
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );

    let container = NSView::initWithFrame(
        NSView::alloc(mtm),
        CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, height)),
    );
    container.setWantsLayer(true);
    if let Some(layer) = container.layer() {
        // A pill, so the confirmation reads as a notification rather than a
        // window that failed to draw its title bar.
        layer.setCornerRadius((height / 2.0).min(14.0));
        layer.setMasksToBounds(true);
        layer.setBackgroundColor(Some(&NSColor::colorWithWhite_alpha(0.1, 0.9).CGColor()));
    }
    label.setFrameOrigin(CGPoint::new(pad_x, pad_y));
    container.addSubview(&label);

    panel.setContentView(Some(&container));
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(true);
    panel.setLevel(NSScreenSaverWindowLevel);
    panel.setIgnoresMouseEvents(true);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    panel.orderFrontRegardless();

    PANEL.with(|p| *p.borrow_mut() = Some(panel));
    DEADLINE.with(|d| d.set(Some(Instant::now() + VISIBLE)));
    // The tray loop retires the panel on its own schedule, but a capture
    // taken while a modal window is up ends inside that window's loop, and
    // the tray loop does not run until it closes. A timer in the common
    // modes fires in either. A little late on purpose, so it finds the
    // deadline passed; a stale one from an earlier toast finds it in the
    // future, or gone, and does nothing.
    //
    // SAFETY: the timer goes on the main run loop, so the block -- which
    // touches main-thread-only state -- only ever runs on this thread.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(
            VISIBLE.as_secs_f64() + 0.05,
            false,
            &RcBlock::new(|_: NonNull<NSTimer>| tick()),
        );
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
    }
    Ok(())
}

/// When the event loop should next wake up to retire the confirmation.
pub(crate) fn deadline() -> Option<Instant> {
    DEADLINE.with(|d| d.get())
}

/// Called from the event loop; removes the panel once its time is up.
pub(crate) fn tick() {
    let expired = DEADLINE.with(|d| d.get().is_some_and(|at| Instant::now() >= at));
    if expired {
        dismiss();
    }
}

pub(crate) fn dismiss() {
    DEADLINE.with(|d| d.set(None));
    PANEL.with(|p| {
        if let Some(panel) = p.borrow_mut().take() {
            panel.orderOut(None);
            panel.close();
        }
    });
}
