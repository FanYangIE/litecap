//! Screen enumeration.
//!
//! `NSScreen` is the single source of truth: it gives the layout, the backing
//! scale factor, and — through `deviceDescription` — the `CGDirectDisplayID`
//! that Core Graphics and ScreenCaptureKit need. Mixing `NSScreen` for some
//! facts and `CGDisplayBounds` for others is how the two coordinate spaces get
//! silently crossed, so everything comes from one place.

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSNumber, NSString};

use litecap_core::geom::{Monitor, VirtualDesktop};

use super::coords::{self, AppKitRect};
use crate::{PlatformError, Result};

/// A display, paired with the Core Graphics id needed to capture it.
pub(crate) struct Display {
    pub(crate) monitor: Monitor,
    pub(crate) display_id: u32,
}

/// Height of the screen that owns the AppKit origin, in points.
///
/// Every coordinate conversion needs it, and it changes when the user drags
/// the menu bar to another display, so it is read fresh rather than cached.
pub(crate) fn primary_height(mtm: MainThreadMarker) -> f64 {
    NSScreen::screens(mtm)
        .iter()
        .find(|s| {
            let f = s.frame();
            f.origin.x == 0.0 && f.origin.y == 0.0
        })
        .or_else(|| NSScreen::screens(mtm).iter().next())
        .map(|s| s.frame().size.height)
        .unwrap_or(0.0)
}

/// Every attached display, in LiteCap's coordinate space.
pub(crate) fn displays(mtm: MainThreadMarker) -> Result<Vec<Display>> {
    let height = primary_height(mtm);
    let screens = NSScreen::screens(mtm);
    if screens.is_empty() {
        return Err(PlatformError::Os {
            what: "no displays are attached",
            code: 0,
        });
    }

    let mut out = Vec::with_capacity(screens.len());
    for screen in screens.iter() {
        let frame = screen.frame();
        let bounds = coords::to_desktop(
            AppKitRect::new(
                frame.origin.x,
                frame.origin.y,
                frame.size.width,
                frame.size.height,
            ),
            height,
        );
        let scale = (screen.backingScaleFactor() * 100.0).round().max(100.0) as u32;
        let is_primary = frame.origin.x == 0.0 && frame.origin.y == 0.0;

        let display_id = screen_number(&screen).unwrap_or(0);
        out.push(Display {
            monitor: Monitor {
                id: display_id as i64,
                bounds,
                // On macOS the UI scale and the pixel scale are the same
                // number: a Retina screen draws text twice as large *and*
                // captures twice as many pixels per point.
                scale_percent: scale,
                pixel_scale_percent: scale,
                is_primary,
            },
            display_id,
        });
    }

    // Primary first, then left to right, so logs and tile order are stable.
    out.sort_by_key(|d| {
        (
            !d.monitor.is_primary,
            d.monitor.bounds.x,
            d.monitor.bounds.y,
        )
    });
    Ok(out)
}

pub(crate) fn enumerate(mtm: MainThreadMarker) -> Result<VirtualDesktop> {
    Ok(VirtualDesktop::new(
        displays(mtm)?.into_iter().map(|d| d.monitor).collect(),
    ))
}

/// The `CGDirectDisplayID` behind an `NSScreen`.
fn screen_number(screen: &Retained<NSScreen>) -> Option<u32> {
    let key = NSString::from_str("NSScreenNumber");
    let description = screen.deviceDescription();
    let value = description.objectForKey(&key)?;
    let number = value.downcast::<NSNumber>().ok()?;
    Some(number.unsignedIntValue())
}
