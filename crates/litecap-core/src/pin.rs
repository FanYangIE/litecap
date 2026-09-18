//! A pinned capture: a floating window that stays on the screen after the
//! overlay is gone.
//!
//! Only the arithmetic and the interaction rules live here. The window itself
//! is a platform object — an `NSWindow`, a layered `HWND` — but *where* it
//! sits, how far it may zoom, and what a keystroke means are the same on both,
//! and getting them from one tested place is what keeps the two backends from
//! drifting into two subtly different products.
//!
//! # Units
//!
//! Everything is in desktop units, the same as [`crate::geom`]: points on
//! macOS, physical pixels on Windows. A pin's *natural* size is the region it
//! was captured from, so at scale 1 it covers exactly the pixels it was cut
//! out of and looks like the screen underneath it. The image behind it may
//! hold more pixels than that — a Retina capture does — which is what makes a
//! pin stay sharp rather than soft.

use crate::geom::{Point, Rect, RectF, VirtualDesktop};

/// How far a pin may be zoomed. The floor is small enough to park a capture
/// out of the way, the ceiling large enough to read a single pixel.
pub const MIN_SCALE: f64 = 0.1;
pub const MAX_SCALE: f64 = 8.0;

/// One wheel notch. Multiplicative, so zooming in and back out lands where it
/// started rather than drifting.
const ZOOM_STEP: f64 = 1.1;

/// How transparent a pin may be made. Never fully invisible: a window that
/// cannot be seen still swallows clicks, and a user who cannot find it cannot
/// close it either.
pub const MIN_OPACITY: f64 = 0.2;
pub const MAX_OPACITY: f64 = 1.0;
const OPACITY_STEP: f64 = 0.1;

/// The close button's diameter, in desktop units.
///
/// A fixed size rather than a fraction of the pin: it is a control, and a
/// control that shrinks with its window becomes unclickable on exactly the
/// pins that are hardest to grab any other way.
pub const CLOSE_DIAMETER: f64 = 22.0;
/// Gap between the button and the pin's top-left corner.
pub const CLOSE_INSET: f64 = 8.0;

/// The smallest pin that carries a button.
///
/// Below this the button would cover most of what was pinned, which defeats
/// the point of pinning it. Those pins still close by double-click, right
/// click, or Escape.
const CLOSE_MIN_SIDE: f64 = (CLOSE_DIAMETER + CLOSE_INSET) * 2.0;

/// How much of a pin has to stay within reach of the pointer.
///
/// A pin dragged past the edge of the desktop is not recoverable by mouse, so
/// this much of it is always kept on some monitor.
const KEEP_VISIBLE: i32 = 28;

/// A key press inside a pinned window, already normalised by the platform.
///
/// The platform decides which physical combination produced it — Command on
/// macOS, Control on Windows — and this decides what it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinKey {
    Close,
    Copy,
    Save,
    ZoomIn,
    ZoomOut,
    /// Back to the size the region was captured at.
    ActualSize,
    Fade,
    Solidify,
    /// Arrow keys, one desktop unit at a time.
    Nudge {
        dx: i32,
        dy: i32,
    },
}

/// What the host must do after handing the pin an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PinEffect {
    /// Nothing changed; do not repaint.
    #[default]
    Idle,
    /// Geometry or opacity changed.
    Redraw,
    /// Destroy the window.
    Close,
    /// Put this pin's image on the clipboard.
    Copy,
    /// Open "Save as" for this pin's image.
    Save,
}

/// One pinned capture.
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    /// The size the capture was taken at, in desktop units. Never changes:
    /// zoom is a multiplier on it, so "actual size" is always recoverable.
    natural: (i32, i32),
    /// Top-left in desktop units, kept fractional so that repeated zooming
    /// around a point does not walk the window a pixel at a time.
    origin: (f64, f64),
    scale: f64,
    opacity: f64,
    /// Where the pointer went down, and the origin at that moment.
    drag: Option<(Point, (f64, f64))>,
    /// Whether the pointer is over the pin.
    ///
    /// The close button is only drawn while it is. A pin is something to look
    /// at, and a button parked permanently over its top-left corner covers
    /// part of what was worth keeping on screen — but a control that is only
    /// there on hover is discoverable in the one moment the user is reaching
    /// for it anyway.
    hovered: bool,
}

impl Pin {
    /// A pin covering exactly the region it was captured from.
    pub fn new(region: Rect) -> Self {
        Self {
            natural: (region.width.max(1), region.height.max(1)),
            origin: (region.x as f64, region.y as f64),
            scale: 1.0,
            opacity: MAX_OPACITY,
            drag: None,
            hovered: false,
        }
    }

    /// Where the window belongs right now, in desktop units.
    pub fn rect(&self) -> Rect {
        Rect::new(
            self.origin.0.round() as i32,
            self.origin.1.round() as i32,
            ((self.natural.0 as f64 * self.scale).round() as i32).max(1),
            ((self.natural.1 as f64 * self.scale).round() as i32).max(1),
        )
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }

    pub fn opacity(&self) -> f64 {
        self.opacity
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn is_hovered(&self) -> bool {
        self.hovered
    }

    /// Note whether the pointer is over the pin. `true` means repaint.
    pub fn set_hovered(&mut self, hovered: bool) -> bool {
        if self.hovered == hovered {
            return false;
        }
        self.hovered = hovered;
        // Nothing to show or hide on a pin too small for the button, so
        // nothing to repaint either.
        self.close_button().is_some()
    }

    /// The close button, in units measured from the pin's own top-left
    /// corner, or `None` on a pin too small to carry one.
    ///
    /// Local rather than absolute because this is what the two backends draw
    /// with, and each has its own idea of where a window's origin is.
    pub fn close_button(&self) -> Option<RectF> {
        let r = self.rect();
        if (r.width as f64) < CLOSE_MIN_SIDE || (r.height as f64) < CLOSE_MIN_SIDE {
            return None;
        }
        Some(RectF::new(
            CLOSE_INSET,
            CLOSE_INSET,
            CLOSE_DIAMETER,
            CLOSE_DIAMETER,
        ))
    }

    /// Whether `at`, in desktop units, is on the close button.
    ///
    /// Only while the button is showing: a press that lands where an unseen
    /// button would be has to drag the pin, not close it.
    pub fn hit_close(&self, at: Point) -> bool {
        if !self.hovered {
            return false;
        }
        let Some(button) = self.close_button() else {
            return false;
        };
        let r = self.rect();
        let (cx, cy) = (
            r.x as f64 + button.x + button.width / 2.0,
            r.y as f64 + button.y + button.height / 2.0,
        );
        // Round, so the corner of its box is not a dead spot that drags the
        // pin when the user meant to close it.
        (at.x as f64 - cx).hypot(at.y as f64 - cy) <= button.width / 2.0
    }

    /// The pointer went down inside the pin.
    pub fn press(&mut self, at: Point) {
        self.drag = Some((at, self.origin));
    }

    /// The pointer moved. `false` means no press is in progress.
    pub fn drag_to(&mut self, at: Point) -> bool {
        let Some((from, origin)) = self.drag else {
            return false;
        };
        self.origin = (
            origin.0 + (at.x - from.x) as f64,
            origin.1 + (at.y - from.y) as f64,
        );
        true
    }

    pub fn release(&mut self) {
        self.drag = None;
    }

    /// A wheel notch. `opacity` picks which of the two things the wheel does;
    /// the platform sets it from whichever modifier its users expect.
    ///
    /// `at` is the pointer in desktop units, and the image pixel under it does
    /// not move — zooming towards the corner you are looking at is the whole
    /// reason a pin is worth zooming at all.
    pub fn wheel(&mut self, notches: i32, at: Point, opacity: bool) -> PinEffect {
        if notches == 0 {
            return PinEffect::Idle;
        }
        if opacity {
            return self.fade_by(notches);
        }
        self.zoom_by(notches, at)
    }

    /// Zoom, keeping the image pixel under `anchor` where it is.
    pub fn zoom_by(&mut self, notches: i32, anchor: Point) -> PinEffect {
        let before = self.scale;
        let wanted = self.scale * ZOOM_STEP.powi(notches);
        self.scale = wanted.clamp(MIN_SCALE, MAX_SCALE);
        if self.scale == before {
            return PinEffect::Idle;
        }
        // origin' = anchor - (anchor - origin) * new/old
        let ratio = self.scale / before;
        self.origin = (
            anchor.x as f64 - (anchor.x as f64 - self.origin.0) * ratio,
            anchor.y as f64 - (anchor.y as f64 - self.origin.1) * ratio,
        );
        PinEffect::Redraw
    }

    /// Back to 1:1, about the centre so the pin does not jump across the
    /// screen when it snaps back.
    pub fn actual_size(&mut self) -> PinEffect {
        if self.scale == 1.0 {
            return PinEffect::Idle;
        }
        let r = self.rect();
        let centre = Point::new(r.x + r.width / 2, r.y + r.height / 2);
        let ratio = 1.0 / self.scale;
        self.origin = (
            centre.x as f64 - (centre.x as f64 - self.origin.0) * ratio,
            centre.y as f64 - (centre.y as f64 - self.origin.1) * ratio,
        );
        self.scale = 1.0;
        PinEffect::Redraw
    }

    fn fade_by(&mut self, notches: i32) -> PinEffect {
        let before = self.opacity;
        self.opacity =
            (self.opacity + OPACITY_STEP * notches as f64).clamp(MIN_OPACITY, MAX_OPACITY);
        // Float steps of .1 never land exactly on the bounds; round to the
        // step so "all the way up" really is opaque.
        self.opacity = (self.opacity / OPACITY_STEP).round() * OPACITY_STEP;
        if (self.opacity - before).abs() < f64::EPSILON {
            PinEffect::Idle
        } else {
            PinEffect::Redraw
        }
    }

    pub fn on_key(&mut self, key: PinKey) -> PinEffect {
        match key {
            PinKey::Close => PinEffect::Close,
            PinKey::Copy => PinEffect::Copy,
            PinKey::Save => PinEffect::Save,
            PinKey::ZoomIn | PinKey::ZoomOut => {
                let r = self.rect();
                let centre = Point::new(r.x + r.width / 2, r.y + r.height / 2);
                let notches = if key == PinKey::ZoomIn { 1 } else { -1 };
                self.zoom_by(notches, centre)
            }
            PinKey::ActualSize => self.actual_size(),
            PinKey::Fade => self.fade_by(-1),
            PinKey::Solidify => self.fade_by(1),
            PinKey::Nudge { dx, dy } => {
                if dx == 0 && dy == 0 {
                    return PinEffect::Idle;
                }
                self.origin = (self.origin.0 + dx as f64, self.origin.1 + dy as f64);
                PinEffect::Redraw
            }
        }
    }

    /// Pull the pin back until enough of it is on a monitor to grab again.
    ///
    /// Called after a move rather than during one: shoving the window back
    /// under a pointer that is still dragging it feels like a fight.
    pub fn keep_reachable(&mut self, desktop: &VirtualDesktop) {
        let bounds = desktop.bounds();
        if bounds.width <= 0 || bounds.height <= 0 {
            return;
        }
        let r = self.rect();
        // Never demand more slack than the pin has to give.
        let slack_x = KEEP_VISIBLE.min(r.width);
        let slack_y = KEEP_VISIBLE.min(r.height);
        let min_x = (bounds.x - r.width + slack_x) as f64;
        let max_x = (bounds.right() - slack_x) as f64;
        let min_y = (bounds.y - r.height + slack_y) as f64;
        let max_y = (bounds.bottom() - slack_y) as f64;
        self.origin = (
            self.origin.0.clamp(min_x, max_x),
            self.origin.1.clamp(min_y, max_y),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Monitor;

    fn pin() -> Pin {
        Pin::new(Rect::new(100, 80, 400, 300))
    }

    fn desktop() -> VirtualDesktop {
        VirtualDesktop::new(vec![Monitor {
            id: 1,
            bounds: Rect::new(0, 0, 1920, 1080),
            scale_percent: 100,
            pixel_scale_percent: 100,
            is_primary: true,
        }])
    }

    #[test]
    fn a_fresh_pin_covers_the_region_it_came_from() {
        assert_eq!(pin().rect(), Rect::new(100, 80, 400, 300));
        assert_eq!(pin().scale(), 1.0);
        assert_eq!(pin().opacity(), MAX_OPACITY);
    }

    #[test]
    fn dragging_moves_by_the_pointer_delta() {
        let mut p = pin();
        p.press(Point::new(150, 120));
        assert!(p.drag_to(Point::new(170, 100)));
        assert_eq!(p.rect(), Rect::new(120, 60, 400, 300));
        p.release();
        // A move with no press does nothing: the window is not being dragged.
        assert!(!p.drag_to(Point::new(500, 500)));
        assert_eq!(p.rect(), Rect::new(120, 60, 400, 300));
    }

    #[test]
    fn a_drag_is_measured_from_where_it_started() {
        // Accumulating deltas per event drifts; the whole drag is one offset
        // from the press, so the pin lands where the pointer says.
        let mut p = pin();
        p.press(Point::new(200, 200));
        for step in 1..=10 {
            p.drag_to(Point::new(200 + step, 200 + step * 2));
        }
        assert_eq!(p.rect(), Rect::new(110, 100, 400, 300));
    }

    #[test]
    fn the_pixel_under_the_pointer_does_not_move_when_zooming() {
        let mut p = pin();
        let anchor = Point::new(300, 230);
        // Which image pixel is under the anchor, as a fraction of the pin.
        let before = {
            let r = p.rect();
            (
                (anchor.x - r.x) as f64 / r.width as f64,
                (anchor.y - r.y) as f64 / r.height as f64,
            )
        };
        for _ in 0..7 {
            p.zoom_by(1, anchor);
        }
        let r = p.rect();
        let after = (
            (anchor.x - r.x) as f64 / r.width as f64,
            (anchor.y - r.y) as f64 / r.height as f64,
        );
        assert!((before.0 - after.0).abs() < 0.01, "{before:?} {after:?}");
        assert!((before.1 - after.1).abs() < 0.01, "{before:?} {after:?}");
    }

    #[test]
    fn zooming_in_and_back_out_returns_to_where_it_started() {
        let mut p = pin();
        let anchor = Point::new(250, 200);
        let start = p.rect();
        for _ in 0..5 {
            p.zoom_by(1, anchor);
        }
        for _ in 0..5 {
            p.zoom_by(-1, anchor);
        }
        assert!((p.scale() - 1.0).abs() < 1e-9);
        assert_eq!(p.rect(), start);
    }

    #[test]
    fn zoom_stops_at_the_limits() {
        let mut p = pin();
        let a = Point::new(100, 80);
        for _ in 0..500 {
            p.zoom_by(1, a);
        }
        assert_eq!(p.scale(), MAX_SCALE);
        assert_eq!(p.zoom_by(1, a), PinEffect::Idle);
        for _ in 0..500 {
            p.zoom_by(-1, a);
        }
        assert_eq!(p.scale(), MIN_SCALE);
        assert_eq!(p.zoom_by(-1, a), PinEffect::Idle);
    }

    #[test]
    fn a_pin_never_shrinks_to_nothing() {
        // A 3-unit sliver at the minimum scale rounds to zero, and a window
        // with no width cannot be grabbed or closed.
        let mut p = Pin::new(Rect::new(0, 0, 3, 3));
        for _ in 0..500 {
            p.zoom_by(-1, Point::new(0, 0));
        }
        assert!(p.rect().width >= 1 && p.rect().height >= 1);
    }

    #[test]
    fn actual_size_returns_to_the_captured_size_about_the_centre() {
        let mut p = pin();
        for _ in 0..6 {
            p.zoom_by(1, Point::new(120, 90));
        }
        // The centre it holds is the one it has now, not the one it was
        // captured at: snapping back must not also teleport the window to
        // wherever it happened to start.
        let centre_before = {
            let r = p.rect();
            (r.x + r.width / 2, r.y + r.height / 2)
        };
        assert_eq!(p.on_key(PinKey::ActualSize), PinEffect::Redraw);
        assert_eq!(p.rect().width, 400);
        assert_eq!(p.rect().height, 300);
        let r = p.rect();
        assert!(((r.x + r.width / 2) - centre_before.0).abs() <= 1);
        assert!(((r.y + r.height / 2) - centre_before.1).abs() <= 1);
        // Already 1:1: nothing to redraw.
        assert_eq!(p.on_key(PinKey::ActualSize), PinEffect::Idle);
    }

    #[test]
    fn fading_stops_short_of_invisible() {
        let mut p = pin();
        for _ in 0..50 {
            p.on_key(PinKey::Fade);
        }
        assert!((p.opacity() - MIN_OPACITY).abs() < 1e-9, "{}", p.opacity());
        assert_eq!(p.on_key(PinKey::Fade), PinEffect::Idle);
        for _ in 0..50 {
            p.on_key(PinKey::Solidify);
        }
        assert!((p.opacity() - MAX_OPACITY).abs() < 1e-9, "{}", p.opacity());
        assert_eq!(p.on_key(PinKey::Solidify), PinEffect::Idle);
    }

    #[test]
    fn the_wheel_zooms_unless_told_to_fade() {
        let mut p = pin();
        p.wheel(1, Point::new(200, 200), false);
        assert!(p.scale() > 1.0);
        assert_eq!(p.opacity(), MAX_OPACITY);

        let mut q = pin();
        q.wheel(-1, Point::new(200, 200), true);
        assert_eq!(q.scale(), 1.0);
        assert!(q.opacity() < MAX_OPACITY);

        assert_eq!(q.wheel(0, Point::new(200, 200), false), PinEffect::Idle);
    }

    #[test]
    fn the_terminal_keys_ask_the_host_rather_than_acting() {
        // Closing, copying and saving need the image and the OS; the pin can
        // only say which was asked for.
        let mut p = pin();
        assert_eq!(p.on_key(PinKey::Close), PinEffect::Close);
        assert_eq!(p.on_key(PinKey::Copy), PinEffect::Copy);
        assert_eq!(p.on_key(PinKey::Save), PinEffect::Save);
        assert_eq!(p.rect(), Rect::new(100, 80, 400, 300));
    }

    #[test]
    fn arrow_keys_move_it_and_a_zero_nudge_does_not_repaint() {
        let mut p = pin();
        assert_eq!(p.on_key(PinKey::Nudge { dx: -5, dy: 3 }), PinEffect::Redraw);
        assert_eq!(p.rect(), Rect::new(95, 83, 400, 300));
        assert_eq!(p.on_key(PinKey::Nudge { dx: 0, dy: 0 }), PinEffect::Idle);
    }

    #[test]
    fn a_pin_dragged_off_the_desktop_is_pulled_back_within_reach() {
        let d = desktop();
        for (dx, dy) in [(-5000, 0), (5000, 0), (0, -5000), (0, 5000), (9000, 9000)] {
            let mut p = pin();
            p.press(Point::new(0, 0));
            p.drag_to(Point::new(dx, dy));
            p.release();
            p.keep_reachable(&d);
            let overlap = p
                .rect()
                .intersect(&d.bounds())
                .expect("a pin must stay reachable");
            assert!(
                overlap.width >= KEEP_VISIBLE.min(p.rect().width)
                    && overlap.height >= KEEP_VISIBLE.min(p.rect().height),
                "moved by {dx},{dy} left only {overlap:?}"
            );
        }
    }

    #[test]
    fn a_pin_already_on_screen_is_left_alone() {
        let mut p = pin();
        let before = p.rect();
        p.keep_reachable(&desktop());
        assert_eq!(p.rect(), before);
    }

    #[test]
    fn a_pin_bigger_than_the_desktop_is_not_dragged_around_by_the_clamp() {
        // The slack cannot exceed the window, or a huge pin gets pinned to a
        // corner it never asked for.
        let mut p = Pin::new(Rect::new(-200, -200, 4000, 3000));
        let before = p.rect();
        p.keep_reachable(&desktop());
        assert_eq!(p.rect(), before);
    }
}

#[cfg(test)]
mod close_button_tests {
    use super::*;

    fn pin() -> Pin {
        Pin::new(Rect::new(100, 100, 400, 300))
    }

    /// The button is a control, so a press only reaches it while it is on
    /// screen -- otherwise the top-left corner of every pin would be a dead
    /// spot that closes instead of dragging.
    #[test]
    fn the_button_is_only_hittable_while_the_pointer_is_over_the_pin() {
        let mut p = pin();
        let centre = Point::new(
            100 + (CLOSE_INSET + CLOSE_DIAMETER / 2.0) as i32,
            100 + (CLOSE_INSET + CLOSE_DIAMETER / 2.0) as i32,
        );
        assert!(!p.hit_close(centre), "not hovered, so not hittable");
        assert!(p.set_hovered(true), "showing it needs a repaint");
        assert!(p.hit_close(centre));
        assert!(!p.set_hovered(true), "no change, no repaint");
    }

    /// Round, so the corner of its box drags the pin like the rest of the
    /// edge does.
    #[test]
    fn the_hit_area_is_a_circle() {
        let mut p = pin();
        p.set_hovered(true);
        let button = p.close_button().expect("big enough");
        let corner = Point::new(
            100 + button.x as i32,
            100 + button.y as i32,
        );
        assert!(!p.hit_close(corner), "the corner of the box is not the button");
    }

    /// A pin small enough for the button to cover it gets none: it still
    /// closes by double-click, right click or Escape.
    #[test]
    fn a_tiny_pin_carries_no_button() {
        let mut small = Pin::new(Rect::new(0, 0, 40, 40));
        assert!(small.close_button().is_none());
        assert!(!small.set_hovered(true), "nothing appeared, so nothing to repaint");
        assert!(!small.hit_close(Point::new(10, 10)));
    }

    /// Zooming a pin down past the threshold takes the button away, and
    /// zooming back in brings it back -- the button is sized in desktop
    /// units, not in the image's own pixels.
    #[test]
    fn the_button_comes_and_goes_with_the_zoom() {
        let mut p = pin();
        p.set_hovered(true);
        assert!(p.close_button().is_some());
        for _ in 0..30 {
            p.zoom_by(-1, Point::new(100, 100));
        }
        assert!(p.rect().width < CLOSE_MIN_SIDE as i32);
        assert!(p.close_button().is_none(), "a shrunken pin is all button otherwise");
        p.actual_size();
        assert!(p.close_button().is_some());
    }
}
