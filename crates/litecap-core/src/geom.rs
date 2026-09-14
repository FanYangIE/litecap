//! Geometry for the virtual desktop.
//!
//! # Coordinate contract
//!
//! Every coordinate in `litecap-core` is a **desktop unit in virtual-desktop
//! space**, with the origin (0, 0) at the top-left corner of the *primary*
//! monitor. Monitors placed to the left of or above the primary one therefore
//! have negative coordinates, and the whole desktop is one continuous plane.
//!
//! A "desktop unit" is whatever unit the operating system lays its monitors
//! out in, and each platform states which:
//!
//! * **Windows** — one physical pixel. The process declares per-monitor-DPI
//!   awareness v2 before creating any window, after which Win32 reports
//!   physical pixels everywhere and monitors tile without gaps.
//! * **macOS** — one point in the global display space. AppKit and Core
//!   Graphics lay displays out in points, so a Retina display occupies half as
//!   many units as it has pixels.
//!
//! The two scales a monitor carries are therefore *not* the same thing, and
//! confusing them is the classic source of DPI bugs:
//!
//! * [`Monitor::scale_percent`] is a **UI** scale — how large text should be
//!   drawn. On Windows it is the monitor's DPI scale; on macOS the backing
//!   scale factor.
//! * [`Monitor::pixel_scale_percent`] is an **image** scale — how many captured
//!   pixels there are per desktop unit. On Windows it is always 100 (units are
//!   already pixels); on macOS it is the backing scale factor.
//!
//! Selection math uses neither: it works purely in desktop units, and
//! [`crate::frame::Frame`] is the only place that converts units to pixels.

/// The eight grips of a rectangle, in reading order from the top-left.
///
/// Used both for the crop and for the marks drawn on it, which is why it lives
/// here rather than with either of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    NorthWest,
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
}

impl Handle {
    pub const ALL: [Handle; 8] = [
        Handle::NorthWest,
        Handle::North,
        Handle::NorthEast,
        Handle::East,
        Handle::SouthEast,
        Handle::South,
        Handle::SouthWest,
        Handle::West,
    ];

    pub fn moves_left(self) -> bool {
        matches!(self, Handle::NorthWest | Handle::West | Handle::SouthWest)
    }
    pub fn moves_right(self) -> bool {
        matches!(self, Handle::NorthEast | Handle::East | Handle::SouthEast)
    }
    pub fn moves_top(self) -> bool {
        matches!(self, Handle::NorthWest | Handle::North | Handle::NorthEast)
    }
    pub fn moves_bottom(self) -> bool {
        matches!(self, Handle::SouthWest | Handle::South | Handle::SouthEast)
    }
}

impl Handle {
    /// True for the four corners, which move two edges at once.
    pub fn is_corner(self) -> bool {
        matches!(
            self,
            Handle::NorthWest | Handle::NorthEast | Handle::SouthEast | Handle::SouthWest
        )
    }
}

/// A rectangle with sub-unit precision.
///
/// [`Rect`] snaps to whole units because selections do; toolbars, annotation
/// bounds and hit areas do not.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl RectF {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    pub fn centre(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// The same rectangle shrunk by `by` on every side.
    pub fn inset(&self, by: f64) -> RectF {
        RectF::new(
            self.x + by,
            self.y + by,
            (self.width - by * 2.0).max(0.0),
            (self.height - by * 2.0).max(0.0),
        )
    }
}

/// A point in virtual-desktop units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// An axis-aligned rectangle with non-negative width/height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Build the normalized rectangle spanned by two drag corners.
    ///
    /// The user may drag in any of the four directions; the result always has
    /// a non-negative width and height.
    pub fn from_corners(a: Point, b: Point) -> Self {
        let x = a.x.min(b.x);
        let y = a.y.min(b.y);
        Self {
            x,
            y,
            width: (a.x - b.x).abs(),
            height: (a.y - b.y).abs(),
        }
    }

    /// Rectangle spanned by two corners, inclusive of the pixel under both
    /// corners. This is what a drag selection means to a user: pressing and
    /// releasing on the same pixel selects a 1x1 image, not an empty one.
    pub fn from_corners_inclusive(a: Point, b: Point) -> Self {
        let r = Self::from_corners(a, b);
        Self {
            width: r.width + 1,
            height: r.height + 1,
            ..r
        }
    }

    pub const fn right(&self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(&self) -> i32 {
        self.y + self.height
    }

    pub const fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    pub fn translate(&self, dx: i32, dy: i32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            ..*self
        }
    }

    /// Intersection, or `None` when the rectangles do not overlap.
    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= x || bottom <= y {
            return None;
        }
        Some(Rect::new(x, y, right - x, bottom - y))
    }

    /// Smallest rectangle containing both.
    pub fn union(&self, other: &Rect) -> Rect {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Rect::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }
}

/// One physical display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// Opaque platform handle value, only used for logging/diagnostics.
    pub id: i64,
    /// Bounds in virtual-desktop units.
    pub bounds: Rect,
    /// UI scale in percent (100 == unscaled). Used for text sizing only.
    pub scale_percent: u32,
    /// Captured pixels per desktop unit, in percent. Windows: always 100.
    /// macOS: 200 on a Retina display.
    pub pixel_scale_percent: u32,
    pub is_primary: bool,
}

impl Monitor {
    /// The monitor's size in captured pixels.
    pub fn pixel_size(&self) -> (u32, u32) {
        (
            units_to_pixels(self.bounds.width, self.pixel_scale_percent),
            units_to_pixels(self.bounds.height, self.pixel_scale_percent),
        )
    }
}

/// Convert a length in desktop units to a length in captured pixels.
///
/// Saturating and never negative: a bad scale must not be able to produce a
/// buffer size that overflows or a negative allocation.
pub fn units_to_pixels(units: i32, pixel_scale_percent: u32) -> u32 {
    if units <= 0 {
        return 0;
    }
    // A zero scale means the platform could not tell us; identity is the only
    // safe reading — collapsing the image to nothing certainly is not.
    let scale = if pixel_scale_percent == 0 {
        100
    } else {
        pixel_scale_percent
    };
    let scaled = units as i64 * scale as i64 / 100;
    scaled.clamp(0, u32::MAX as i64) as u32
}

/// The set of monitors that make up the virtual desktop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VirtualDesktop {
    pub monitors: Vec<Monitor>,
}

impl VirtualDesktop {
    pub fn new(monitors: Vec<Monitor>) -> Self {
        Self { monitors }
    }

    /// Bounding box of all monitors. This is the size of the capture buffer.
    pub fn bounds(&self) -> Rect {
        self.monitors
            .iter()
            .fold(Rect::default(), |acc, m| acc.union(&m.bounds))
    }

    pub fn monitor_at(&self, p: Point) -> Option<&Monitor> {
        self.monitors.iter().find(|m| m.bounds.contains(p))
    }

    pub fn primary(&self) -> Option<&Monitor> {
        self.monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| self.monitors.first())
    }

    /// Translate a virtual-desktop point into an index into the capture buffer.
    ///
    /// The capture buffer's (0, 0) is the top-left of [`VirtualDesktop::bounds`],
    /// which is *not* the same as virtual-desktop (0, 0) whenever a monitor sits
    /// left of or above the primary one.
    pub fn to_buffer(&self, p: Point) -> Point {
        let b = self.bounds();
        Point::new(p.x - b.x, p.y - b.y)
    }

    /// Translate a virtual-desktop rectangle into capture-buffer space.
    pub fn rect_to_buffer(&self, r: Rect) -> Rect {
        let b = self.bounds();
        r.translate(-b.x, -b.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: i64, x: i32, y: i32, w: i32, h: i32, scale: u32, primary: bool) -> Monitor {
        Monitor {
            id,
            bounds: Rect::new(x, y, w, h),
            scale_percent: scale,
            pixel_scale_percent: 100,
            is_primary: primary,
        }
    }

    #[test]
    fn corners_normalize_in_every_drag_direction() {
        let a = Point::new(100, 100);
        let b = Point::new(40, 30);
        let expected = Rect::new(40, 30, 60, 70);
        assert_eq!(Rect::from_corners(a, b), expected);
        assert_eq!(Rect::from_corners(b, a), expected);
        assert_eq!(
            Rect::from_corners(Point::new(40, 100), Point::new(100, 30)),
            expected
        );
    }

    #[test]
    fn single_pixel_click_selects_one_pixel() {
        let p = Point::new(7, 9);
        assert_eq!(Rect::from_corners_inclusive(p, p), Rect::new(7, 9, 1, 1));
    }

    #[test]
    fn intersect_and_union() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert_eq!(a.intersect(&b), Some(Rect::new(5, 5, 5, 5)));
        assert_eq!(a.intersect(&Rect::new(20, 20, 5, 5)), None);
        // Touching edges do not overlap.
        assert_eq!(a.intersect(&Rect::new(10, 0, 5, 5)), None);
        assert_eq!(a.union(&b), Rect::new(0, 0, 15, 15));
    }

    #[test]
    fn contains_is_half_open() {
        let r = Rect::new(0, 0, 4, 4);
        assert!(r.contains(Point::new(0, 0)));
        assert!(r.contains(Point::new(3, 3)));
        assert!(!r.contains(Point::new(4, 3)));
    }

    /// The regression that matters: a second monitor to the *left* of the
    /// primary one gives negative virtual coordinates. Selections there must
    /// still land inside the capture buffer.
    #[test]
    fn secondary_monitor_left_of_primary_maps_into_buffer() {
        let desktop = VirtualDesktop::new(vec![
            mon(1, 0, 0, 2560, 1440, 150, true),
            mon(2, -1920, 120, 1920, 1080, 100, false),
        ]);
        assert_eq!(desktop.bounds(), Rect::new(-1920, 0, 4480, 1440));

        let sel = Rect::new(-1900, 200, 300, 200);
        let in_buffer = desktop.rect_to_buffer(sel);
        assert_eq!(in_buffer, Rect::new(20, 200, 300, 200));
        assert!(in_buffer.x >= 0 && in_buffer.y >= 0);
        assert!(in_buffer.right() <= desktop.bounds().width);
    }

    #[test]
    fn monitor_above_primary_maps_into_buffer() {
        let desktop = VirtualDesktop::new(vec![
            mon(1, 0, 0, 1920, 1080, 100, true),
            mon(2, 0, -1200, 1920, 1200, 200, false),
        ]);
        assert_eq!(desktop.bounds(), Rect::new(0, -1200, 1920, 2280));
        assert_eq!(desktop.to_buffer(Point::new(0, -1200)), Point::new(0, 0));
        assert_eq!(desktop.to_buffer(Point::new(10, 0)), Point::new(10, 1200));
    }

    #[test]
    fn mixed_dpi_monitors_do_not_scale_coordinates() {
        // A 150% monitor reports physical pixels under per-monitor-v2 awareness.
        // Nothing in the mapping may multiply by the scale factor.
        let desktop = VirtualDesktop::new(vec![
            mon(1, 0, 0, 3840, 2160, 200, true),
            mon(2, 3840, 0, 1920, 1080, 100, false),
        ]);
        assert_eq!(desktop.bounds(), Rect::new(0, 0, 5760, 2160));
        let p = Point::new(4000, 500);
        assert_eq!(desktop.monitor_at(p).unwrap().id, 2);
        assert_eq!(desktop.to_buffer(p), p);
    }

    #[test]
    fn monitor_lookup_outside_all_monitors_is_none() {
        let desktop = VirtualDesktop::new(vec![mon(1, 0, 0, 100, 100, 100, true)]);
        assert!(desktop.monitor_at(Point::new(500, 500)).is_none());
    }

    #[test]
    fn empty_desktop_has_empty_bounds() {
        assert!(VirtualDesktop::default().bounds().is_empty());
    }

    #[test]
    fn pixel_size_follows_the_image_scale_not_the_ui_scale() {
        // A Retina display: 1512 x 982 points, 3024 x 1964 pixels, and a UI
        // scale that has nothing to do with either conversion.
        let retina = Monitor {
            id: 1,
            bounds: Rect::new(0, 0, 1512, 982),
            scale_percent: 200,
            pixel_scale_percent: 200,
            is_primary: true,
        };
        assert_eq!(retina.pixel_size(), (3024, 1964));

        // Windows: units are already pixels even at 150% UI scale.
        let windows = Monitor {
            id: 2,
            bounds: Rect::new(0, 0, 2560, 1440),
            scale_percent: 150,
            pixel_scale_percent: 100,
            is_primary: true,
        };
        assert_eq!(windows.pixel_size(), (2560, 1440));
    }

    #[test]
    fn units_to_pixels_is_saturating() {
        assert_eq!(units_to_pixels(-5, 200), 0);
        assert_eq!(units_to_pixels(0, 200), 0);
        assert_eq!(units_to_pixels(10, 0), 10);
        // Doubling i32::MAX still fits in u32, and must not wrap.
        assert_eq!(units_to_pixels(i32::MAX, 200), 4_294_967_294);
        // Beyond u32 it clamps instead of overflowing.
        assert_eq!(units_to_pixels(i32::MAX, 100_000), u32::MAX);
    }
}
