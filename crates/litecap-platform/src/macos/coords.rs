//! The one place where AppKit's coordinate system is converted to LiteCap's.
//!
//! AppKit lays screens out with a **bottom-left** origin: `NSScreen.frame`
//! gives y growing upward, with (0, 0) at the bottom-left of the screen that
//! holds the menu bar. LiteCap's contract (see [`litecap_core::geom`]) is a
//! **top-left** origin with (0, 0) at the top-left of that same screen.
//!
//! Every conversion goes through the two functions below, and the flip needs
//! exactly one number: the height of the primary screen. Getting that flip
//! wrong is silent — captures land on the wrong part of the screen only when a
//! second display is involved — so both directions are unit-tested, including
//! the round trip.

use litecap_core::geom::Rect;

/// An AppKit rectangle: bottom-left origin, points, possibly fractional.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppKitRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl AppKitRect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// AppKit (bottom-left) to LiteCap desktop units (top-left).
///
/// `primary_height` is the height of the screen whose AppKit origin is (0, 0).
pub fn to_desktop(rect: AppKitRect, primary_height: f64) -> Rect {
    let top = primary_height - (rect.y + rect.height);
    Rect::new(
        rect.x.round() as i32,
        top.round() as i32,
        rect.width.round() as i32,
        rect.height.round() as i32,
    )
}

/// LiteCap desktop units (top-left) back to AppKit (bottom-left).
///
/// Used to place the overlay and confirmation windows.
pub fn to_appkit(rect: Rect, primary_height: f64) -> AppKitRect {
    AppKitRect::new(
        rect.x as f64,
        primary_height - (rect.y as f64 + rect.height as f64),
        rect.width as f64,
        rect.height as f64,
    )
}

/// An AppKit *point* (as `NSEvent` reports mouse locations) to desktop units.
///
/// A screen point sits on the boundary between pixels, so the y flip also has
/// to step one unit back: AppKit's y = `primary_height` is the topmost row,
/// which is desktop y = 0.
pub fn point_to_desktop(x: f64, y: f64, primary_height: f64) -> litecap_core::geom::Point {
    litecap_core::geom::Point::new(x.floor() as i32, (primary_height - y).floor() as i32)
}

/// A desktop rectangle expressed inside one screen's own view.
///
/// The overlay uses one window per screen, and an `NSView` has a bottom-left
/// origin, so the global top-left rectangle has to be flipped again — this
/// time against the height of *that* screen rather than the primary one.
pub fn desktop_rect_in_view(rect: Rect, screen_bounds: Rect) -> AppKitRect {
    AppKitRect::new(
        (rect.x - screen_bounds.x) as f64,
        (screen_bounds.height - (rect.y - screen_bounds.y) - rect.height) as f64,
        rect.width as f64,
        rect.height as f64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1512x982 laptop as the primary screen, with a 1920x1080 display
    /// placed above and to the left of it — the arrangement that breaks naive
    /// flip code.
    const PRIMARY_HEIGHT: f64 = 982.0;

    #[test]
    fn the_primary_screen_starts_at_the_origin() {
        let frame = AppKitRect::new(0.0, 0.0, 1512.0, 982.0);
        assert_eq!(
            to_desktop(frame, PRIMARY_HEIGHT),
            Rect::new(0, 0, 1512, 982)
        );
    }

    #[test]
    fn a_screen_above_the_primary_gets_a_negative_y() {
        // AppKit: sits on top of the primary, so its y starts at 982.
        let frame = AppKitRect::new(0.0, 982.0, 1920.0, 1080.0);
        assert_eq!(
            to_desktop(frame, PRIMARY_HEIGHT),
            Rect::new(0, -1080, 1920, 1080)
        );
    }

    #[test]
    fn a_screen_left_of_the_primary_gets_a_negative_x() {
        let frame = AppKitRect::new(-1920.0, -98.0, 1920.0, 1080.0);
        // Bottom-aligned 98 points below the primary's bottom edge.
        assert_eq!(
            to_desktop(frame, PRIMARY_HEIGHT),
            Rect::new(-1920, 0, 1920, 1080)
        );
    }

    #[test]
    fn conversion_round_trips() {
        for rect in [
            Rect::new(0, 0, 1512, 982),
            Rect::new(0, -1080, 1920, 1080),
            Rect::new(-1920, 200, 1920, 1080),
            Rect::new(37, -13, 640, 480),
        ] {
            let there = to_appkit(rect, PRIMARY_HEIGHT);
            assert_eq!(
                to_desktop(there, PRIMARY_HEIGHT),
                rect,
                "round trip: {rect:?}"
            );
        }
    }

    #[test]
    fn the_top_left_of_the_primary_screen_is_the_origin() {
        // AppKit's top-left corner of the primary screen is (0, height).
        assert_eq!(
            point_to_desktop(0.0, PRIMARY_HEIGHT, PRIMARY_HEIGHT),
            litecap_core::geom::Point::new(0, 0)
        );
        // Its bottom-left corner is one unit above the bottom edge.
        assert_eq!(
            point_to_desktop(0.0, 1.0, PRIMARY_HEIGHT),
            litecap_core::geom::Point::new(0, 981)
        );
    }

    #[test]
    fn a_rect_is_flipped_against_its_own_screen() {
        // A screen sitting above the primary; its own top-left is the origin
        // of the view, and the view's y still grows upward.
        let screen = Rect::new(0, -1080, 1920, 1080);
        // A selection at the very top of that screen.
        let top = desktop_rect_in_view(Rect::new(100, -1080, 200, 50), screen);
        assert_eq!(top, AppKitRect::new(100.0, 1030.0, 200.0, 50.0));
        // ... and one at its very bottom.
        let bottom = desktop_rect_in_view(Rect::new(100, -100, 200, 100), screen);
        assert_eq!(bottom, AppKitRect::new(100.0, 0.0, 200.0, 100.0));
    }

    #[test]
    fn fractional_mouse_positions_land_on_a_unit() {
        let p = point_to_desktop(100.75, 500.25, PRIMARY_HEIGHT);
        assert_eq!(p, litecap_core::geom::Point::new(100, 481));
    }
}
