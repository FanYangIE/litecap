//! What is on screen, so a capture can snap to a whole window.
//!
//! `CGWindowListCopyWindowInfo` is used rather than the Accessibility API,
//! and that is the point: reading the window *geometry* needs no permission
//! at all, while asking the Accessibility API the same question would put
//! LiteCap in the list of apps allowed to observe every keystroke and read every
//! window's contents. A screenshot tool has no business being in that list.
//!
//! The bounds it returns are already in LiteCap's units — points, global display
//! space, top-left origin — so nothing here converts coordinates.

use std::ptr::NonNull;

use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFType, CGRect};
use objc2_core_graphics::{
    kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
};

use litecap_core::geom::Rect;

/// Only ordinary application windows are offered: layer 0 is a normal window,
/// 3 is a floating panel or palette, and 8 is a modal panel -- an alert, an
/// About box -- all of them windows the user can point at and recognise.
///
/// Everything above is system furniture, and the Dock is the reason this
/// ceiling exists: its window (layer 20) covers the *entire screen* even
/// though what you see of it is a strip at the bottom, so including it would
/// snap every hover to the whole display. The menu bar (24) and the status
/// items (25) are left out with it, for one rule instead of a list of
/// exceptions.
const MAX_LAYER: i64 = 8;

/// The smallest window worth offering, in points. Below this it is a helper
/// window nobody wants a picture of.
const MIN_SIDE: i32 = 40;

/// Every on-screen window, front to back, in desktop units.
///
/// Empty when the window server will not say, which leaves snapping switched
/// off rather than the capture broken.
///
/// LiteCap's own windows are offered like anyone else's -- Settings, About,
/// an alert are things a user may well want a picture of -- except the
/// windows in `exclude`, which are the overlay's. Those would be left out
/// anyway, by their level and, once hidden, their transparency; naming them
/// keeps that from resting on either.
pub(crate) fn onscreen(exclude: &[i64]) -> Vec<Rect> {
    let Some(list) = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    ) else {
        return Vec::new();
    };

    let mut rects = Vec::new();
    for index in 0..list.count() {
        // The array holds `CFDictionary`s describing one window each.
        let value = unsafe { list.value_at_index(index) };
        let Some(entry) = NonNull::new(value as *mut CFType) else {
            continue;
        };
        let entry: &CFDictionary =
            unsafe { std::mem::transmute::<&CFType, &CFDictionary>(entry.as_ref()) };

        if number(entry, unsafe { kCGWindowNumber }).is_some_and(|n| exclude.contains(&n)) {
            // The overlay covers every screen and sits on top of everything;
            // snapping to it would capture the dimming.
            continue;
        }
        match number(entry, unsafe { kCGWindowLayer }) {
            Some(layer) if (0..=MAX_LAYER).contains(&layer) => {}
            _ => continue,
        }
        // A fully transparent window is not on screen in any sense the user
        // would recognise, whatever the window server thinks.
        if let Some(alpha) = float(entry, unsafe { kCGWindowAlpha }) {
            if alpha <= 0.01 {
                continue;
            }
        }
        let Some(bounds) = rect(entry) else { continue };
        if bounds.width < MIN_SIDE || bounds.height < MIN_SIDE {
            continue;
        }
        rects.push(bounds);
    }
    rects
}

/// The window numbers this process still has on screen, as the *window
/// server* sees them.
///
/// Not the same question as `-[NSWindow isVisible]`, and that difference is
/// the point: AppKit answers from its own bookkeeping, which can say a window
/// has been ordered out while the compositor is still showing it. Only the
/// window server can be asked whether something is really on the screen.
pub(crate) fn own_onscreen(pid: i64) -> Vec<i64> {
    let Some(list) = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, 0) else {
        return Vec::new();
    };
    let mut numbers = Vec::new();
    for index in 0..list.count() {
        let value = unsafe { list.value_at_index(index) };
        let Some(entry) = NonNull::new(value as *mut CFType) else {
            continue;
        };
        let entry: &CFDictionary =
            unsafe { std::mem::transmute::<&CFType, &CFDictionary>(entry.as_ref()) };
        if number(entry, unsafe { kCGWindowOwnerPID }) != Some(pid) {
            continue;
        }
        if let Some(window) = number(entry, unsafe { kCGWindowNumber }) {
            numbers.push(window);
        }
    }
    numbers
}

/// The `kCGWindowBounds` sub-dictionary, as a rectangle in desktop units.
fn rect(entry: &CFDictionary) -> Option<Rect> {
    let key: &objc2_core_foundation::CFString = unsafe { kCGWindowBounds };
    let value = unsafe { entry.value(key as *const _ as *const _) };
    let dict = NonNull::new(value as *mut CFDictionary)?;
    let mut cg = CGRect::default();
    let ok = unsafe {
        CGRectMakeWithDictionaryRepresentation(Some(dict.as_ref()), &mut cg as *mut CGRect)
    };
    if !ok {
        return None;
    }
    Some(Rect::new(
        cg.origin.x.round() as i32,
        cg.origin.y.round() as i32,
        cg.size.width.round() as i32,
        cg.size.height.round() as i32,
    ))
}

fn number(entry: &CFDictionary, key: &objc2_core_foundation::CFString) -> Option<i64> {
    cf_number(entry, key)?.as_i64()
}

fn float(entry: &CFDictionary, key: &objc2_core_foundation::CFString) -> Option<f64> {
    cf_number(entry, key)?.as_f64()
}

fn cf_number(
    entry: &CFDictionary,
    key: &objc2_core_foundation::CFString,
) -> Option<CFRetained<CFNumber>> {
    let value = unsafe { entry.value(key as *const _ as *const _) };
    let number = NonNull::new(value as *mut CFNumber)?;
    Some(unsafe { CFRetained::retain(number) })
}
