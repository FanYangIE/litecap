//! The overlay's selection state machine.
//!
//! Kept out of the Windows layer on purpose: "what should a drag do" is the
//! part of the overlay most likely to grow subtle bugs, and here it can be
//! tested exhaustively on any host. The Windows overlay is then a thin shell
//! that turns messages into [`Selection`] calls and paints the result.

use crate::geom::{Point, Rect};

/// A drag smaller than this in either axis is treated as a stray click and
/// cancels the capture. Without it, a mis-fired click would silently replace
/// the user's clipboard with a few pixels.
pub const MIN_SELECTION_PX: i32 = 4;

/// What the overlay should do after an input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Keep showing the overlay; repaint if `redraw` is set.
    Continue { redraw: bool },
    /// Close the overlay, copy nothing, write nothing.
    Cancel,
    /// Close the overlay and copy this rectangle (virtual-desktop pixels).
    Capture(Rect),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Dragging { anchor: Point, current: Point },
}

/// Tracks one region-selection interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    bounds: Rect,
    phase: Phase,
    cursor: Point,
    /// The on-screen windows, front to back, in desktop units. Empty when the
    /// platform cannot say — snapping then simply never happens.
    windows: Vec<Rect>,
    /// The screens, in desktop units. Where no window is under the pointer,
    /// the screen it is on is offered instead -- the bare desktop is
    /// something to take a picture of, not a place where a click means
    /// nothing. Empty when the platform does not say, and then a click on
    /// nothing cancels as it always did.
    screens: Vec<Rect>,
    /// The window (or screen) the pointer is over, ready to be taken with a
    /// click.
    snapped: Option<Rect>,
}

impl Selection {
    /// `bounds` is the whole virtual desktop; selections are clamped to it.
    pub fn new(bounds: Rect) -> Self {
        Self {
            bounds,
            phase: Phase::Idle,
            cursor: Point::new(bounds.x, bounds.y),
            windows: Vec::new(),
            screens: Vec::new(),
            snapped: None,
        }
    }

    /// Offer the windows the pointer can snap to, front to back.
    pub fn with_windows(mut self, windows: Vec<Rect>) -> Self {
        self.windows = windows;
        self
    }

    /// Offer the screens, so a click over no window takes the screen it is on.
    pub fn with_screens(mut self, screens: Vec<Rect>) -> Self {
        self.screens = screens;
        self
    }

    /// The window the pointer is over, if the next click would take it.
    pub fn snapped(&self) -> Option<Rect> {
        self.snapped
    }

    pub fn is_dragging(&self) -> bool {
        matches!(self.phase, Phase::Dragging { .. })
    }

    /// Where the cursor last was, clamped to the desktop.
    pub fn cursor(&self) -> Point {
        self.cursor
    }

    /// The rectangle to highlight right now, if any.
    ///
    /// While idle that is the window under the pointer; while dragging it is
    /// the drag — except that a press which has not yet grown into a drag
    /// keeps showing the window, so a click on one does not flicker.
    pub fn current_rect(&self) -> Option<Rect> {
        match self.phase {
            Phase::Idle => self.snapped,
            Phase::Dragging { anchor, current } => {
                let rect = Rect::from_corners_inclusive(anchor, current);
                match self.snapped {
                    Some(window) if !is_a_drag(rect) => Some(window),
                    _ => Some(rect),
                }
            }
        }
    }

    pub fn on_press(&mut self, p: Point) -> Outcome {
        let p = self.clamp(p);
        self.cursor = p;
        self.phase = Phase::Dragging {
            anchor: p,
            current: p,
        };
        Outcome::Continue { redraw: true }
    }

    pub fn on_move(&mut self, p: Point) -> Outcome {
        let p = self.clamp(p);
        let moved = p != self.cursor;
        self.cursor = p;
        let before = self.snapped;
        match self.phase {
            Phase::Idle => self.snapped = self.offer_at(p),
            Phase::Dragging { anchor, .. } => {
                self.phase = Phase::Dragging { anchor, current: p };
                // Once the press has grown into a real drag the user is
                // framing by hand, and the window highlight gets out of the
                // way for good.
                if is_a_drag(Rect::from_corners_inclusive(anchor, p)) {
                    self.snapped = None;
                }
            }
        }
        Outcome::Continue {
            redraw: moved || self.snapped != before,
        }
    }

    pub fn on_release(&mut self, p: Point) -> Outcome {
        let p = self.clamp(p);
        self.cursor = p;
        let Phase::Dragging { anchor, .. } = self.phase else {
            // A release without a press (e.g. the button went down before the
            // overlay appeared) must not capture anything.
            return Outcome::Cancel;
        };
        self.phase = Phase::Idle;

        let rect = Rect::from_corners_inclusive(anchor, p);
        if !is_a_drag(rect) {
            // Not a drag: a click on a highlighted window takes the window,
            // a click on the bare desktop takes that screen, and a click on
            // nothing at all is the stray click it always was. Worked out
            // again here if nothing was offered yet -- a click before the
            // pointer has moved, say -- so where it lands still decides.
            let offered = self.snapped.take().or_else(|| self.offer_at(p));
            return match offered {
                Some(window) => Outcome::Capture(window),
                None => Outcome::Cancel,
            };
        }
        match rect.intersect(&self.bounds) {
            Some(clipped) => Outcome::Capture(clipped),
            None => Outcome::Cancel,
        }
    }

    /// Esc, right-click, or losing focus: always a clean exit.
    pub fn on_cancel(&mut self) -> Outcome {
        self.phase = Phase::Idle;
        self.snapped = None;
        Outcome::Cancel
    }

    /// What a click at `p` would take: the window in front there, or failing
    /// that the screen.
    fn offer_at(&self, p: Point) -> Option<Rect> {
        window_at(&self.windows, p, self.bounds).or_else(|| screen_at(&self.screens, p, self.bounds))
    }

    fn clamp(&self, p: Point) -> Point {
        Point::new(
            p.x.clamp(self.bounds.x, self.bounds.right() - 1),
            p.y.clamp(self.bounds.y, self.bounds.bottom() - 1),
        )
    }
}

/// Whether a rectangle is big enough to count as a deliberate drag.
fn is_a_drag(rect: Rect) -> bool {
    rect.width >= MIN_SELECTION_PX && rect.height >= MIN_SELECTION_PX
}

/// The window `at` is over, clipped to the desktop.
///
/// `windows` is front to back, so the first hit is the one the user can see —
/// which is the only one they could mean. A window clipped to nothing, or to
/// less than the smallest selection, is skipped rather than offered.
pub fn window_at(windows: &[Rect], at: Point, bounds: Rect) -> Option<Rect> {
    windows
        .iter()
        .filter(|window| window.contains(at))
        .find_map(|window| window.intersect(&bounds).filter(|r| is_a_drag(*r)))
}

/// The screen `at` is on, clipped to the desktop.
pub fn screen_at(screens: &[Rect], at: Point, bounds: Rect) -> Option<Rect> {
    screens
        .iter()
        .filter(|screen| screen.contains(at))
        .find_map(|screen| screen.intersect(&bounds))
}

/// The live size readout, e.g. `1920 × 1080`.
pub fn size_label(rect: Rect) -> String {
    format!("{} × {}", rect.width, rect.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop() -> Rect {
        Rect::new(-1920, 0, 3840, 1080)
    }

    fn drag(from: Point, to: Point) -> Outcome {
        let mut s = Selection::new(desktop());
        s.on_press(from);
        s.on_move(to);
        s.on_release(to)
    }

    #[test]
    fn a_normal_drag_captures_the_inclusive_rect() {
        let out = drag(Point::new(100, 100), Point::new(299, 249));
        assert_eq!(out, Outcome::Capture(Rect::new(100, 100, 200, 150)));
    }

    #[test]
    fn dragging_up_and_left_captures_the_same_rect() {
        let out = drag(Point::new(299, 249), Point::new(100, 100));
        assert_eq!(out, Outcome::Capture(Rect::new(100, 100, 200, 150)));
    }

    #[test]
    fn drag_across_monitors_with_negative_origin() {
        let out = drag(Point::new(-500, 40), Point::new(199, 539));
        assert_eq!(out, Outcome::Capture(Rect::new(-500, 40, 700, 500)));
    }

    #[test]
    fn a_stray_click_cancels_instead_of_copying() {
        let p = Point::new(500, 500);
        assert_eq!(drag(p, p), Outcome::Cancel);
        assert_eq!(drag(p, Point::new(502, 502)), Outcome::Cancel);
        // One pixel past the threshold does capture.
        assert_eq!(
            drag(p, Point::new(503, 503)),
            Outcome::Capture(Rect::new(500, 500, 4, 4))
        );
    }

    #[test]
    fn escape_cancels_mid_drag_and_leaves_no_rect() {
        let mut s = Selection::new(desktop());
        s.on_press(Point::new(10, 10));
        s.on_move(Point::new(400, 400));
        assert!(s.current_rect().is_some());
        assert_eq!(s.on_cancel(), Outcome::Cancel);
        assert!(s.current_rect().is_none());
        assert!(!s.is_dragging());
    }

    #[test]
    fn release_without_press_cancels() {
        let mut s = Selection::new(desktop());
        assert_eq!(s.on_release(Point::new(50, 50)), Outcome::Cancel);
    }

    #[test]
    fn pointer_is_clamped_to_the_desktop() {
        let mut s = Selection::new(desktop());
        s.on_press(Point::new(-9999, -9999));
        assert_eq!(s.cursor(), Point::new(-1920, 0));
        let out = s.on_release(Point::new(9999, 9999));
        assert_eq!(out, Outcome::Capture(Rect::new(-1920, 0, 3840, 1080)));
    }

    #[test]
    fn moves_only_request_a_redraw_when_the_cursor_actually_moved() {
        let mut s = Selection::new(desktop());
        s.on_press(Point::new(10, 10));
        assert_eq!(
            s.on_move(Point::new(10, 10)),
            Outcome::Continue { redraw: false }
        );
        assert_eq!(
            s.on_move(Point::new(11, 10)),
            Outcome::Continue { redraw: true }
        );
    }

    #[test]
    fn hovering_before_pressing_shows_no_rectangle() {
        let mut s = Selection::new(desktop());
        s.on_move(Point::new(300, 300));
        assert!(s.current_rect().is_none());
    }

    fn windows() -> Vec<Rect> {
        vec![
            // Front to back: a small window on top of a big one.
            Rect::new(200, 150, 400, 300),
            Rect::new(100, 100, 900, 600),
        ]
    }

    /// The feature: hover a window and it is offered whole, with a click.
    #[test]
    fn hovering_a_window_offers_it_and_a_click_takes_it() {
        let mut s = Selection::new(desktop()).with_windows(windows());
        s.on_move(Point::new(300, 250));
        assert_eq!(s.current_rect(), Some(Rect::new(200, 150, 400, 300)));

        let p = Point::new(300, 250);
        s.on_press(p);
        // A press that has not moved keeps showing the window rather than a
        // one-pixel rectangle.
        assert_eq!(s.current_rect(), Some(Rect::new(200, 150, 400, 300)));
        assert_eq!(
            s.on_release(p),
            Outcome::Capture(Rect::new(200, 150, 400, 300))
        );
    }

    /// The window in front wins, because it is the one that can be seen.
    #[test]
    fn the_front_window_wins_where_they_overlap() {
        let mut s = Selection::new(desktop()).with_windows(windows());
        s.on_move(Point::new(300, 250));
        assert_eq!(s.snapped(), Some(Rect::new(200, 150, 400, 300)));
        // Clear of the small one, the big one behind it is offered.
        s.on_move(Point::new(700, 250));
        assert_eq!(s.snapped(), Some(Rect::new(100, 100, 900, 600)));
        // Clear of both, nothing is.
        s.on_move(Point::new(1500, 900));
        assert_eq!(s.snapped(), None);
        assert!(s.current_rect().is_none());
    }

    /// Dragging is still dragging: the highlight gets out of the way and the
    /// drag is what gets captured.
    #[test]
    fn a_real_drag_beats_the_window_under_it() {
        let mut s = Selection::new(desktop()).with_windows(windows());
        s.on_move(Point::new(300, 250));
        s.on_press(Point::new(300, 250));
        s.on_move(Point::new(500, 400));
        assert_eq!(s.snapped(), None, "the highlight went away");
        assert_eq!(
            s.on_release(Point::new(500, 400)),
            Outcome::Capture(Rect::new(300, 250, 201, 151))
        );
    }

    /// A drag that ends up tiny is still a stray click, and if it happens to
    /// be over a window that window is what the user meant.
    #[test]
    fn a_click_over_nothing_still_cancels() {
        let mut s = Selection::new(desktop()).with_windows(windows());
        let p = Point::new(1500, 900);
        s.on_move(p);
        s.on_press(p);
        assert_eq!(s.on_release(p), Outcome::Cancel);
    }

    /// A window hanging off the desktop is offered as the part that exists.
    #[test]
    fn a_window_is_clipped_to_the_desktop() {
        let half_off = vec![Rect::new(-2400, -200, 800, 600)];
        let mut s = Selection::new(desktop()).with_windows(half_off);
        s.on_move(Point::new(-1800, 100));
        assert_eq!(s.snapped(), Some(Rect::new(-1920, 0, 320, 400)));
    }

    /// Windows that are slivers once clipped are not worth offering.
    #[test]
    fn a_window_clipped_to_almost_nothing_is_not_offered() {
        let sliver = vec![Rect::new(-1922, 0, 4, 600)];
        assert_eq!(window_at(&sliver, Point::new(-1921, 100), desktop()), None);
    }

    #[test]
    fn escape_forgets_the_highlighted_window() {
        let mut s = Selection::new(desktop()).with_windows(windows());
        s.on_move(Point::new(300, 250));
        assert!(s.snapped().is_some());
        s.on_cancel();
        assert!(s.snapped().is_none());
        assert!(s.current_rect().is_none());
    }

    /// With no window list — a platform that cannot say, or a click on the
    /// desktop — everything behaves exactly as it did before.
    #[test]
    fn without_windows_nothing_changes() {
        let mut s = Selection::new(desktop());
        s.on_move(Point::new(300, 250));
        assert!(s.current_rect().is_none());
        let p = Point::new(300, 250);
        s.on_press(p);
        assert_eq!(s.on_release(p), Outcome::Cancel);
    }

    fn screens() -> Vec<Rect> {
        // The two halves of `desktop()`: one left of the origin, one right.
        vec![Rect::new(-1920, 0, 1920, 1080), Rect::new(0, 0, 1920, 1080)]
    }

    /// The bare desktop is offered as the screen it is on, and a click
    /// takes that screen -- not the whole desktop, and not nothing.
    #[test]
    fn a_click_on_the_bare_desktop_takes_that_screen() {
        let mut s = Selection::new(desktop()).with_screens(screens());
        let p = Point::new(500, 500);
        s.on_move(p);
        assert_eq!(s.current_rect(), Some(Rect::new(0, 0, 1920, 1080)));
        s.on_press(p);
        assert_eq!(s.on_release(p), Outcome::Capture(Rect::new(0, 0, 1920, 1080)));

        let mut s = Selection::new(desktop()).with_screens(screens());
        let p = Point::new(-500, 500);
        s.on_move(p);
        s.on_press(p);
        assert_eq!(
            s.on_release(p),
            Outcome::Capture(Rect::new(-1920, 0, 1920, 1080))
        );
    }

    /// A window under the pointer still beats the screen behind it, and
    /// clear of every window the screen is what is offered.
    #[test]
    fn a_window_beats_the_screen_it_is_on() {
        let mut s = Selection::new(desktop())
            .with_windows(windows())
            .with_screens(screens());
        s.on_move(Point::new(300, 250));
        assert_eq!(s.snapped(), Some(Rect::new(200, 150, 400, 300)));
        s.on_move(Point::new(1500, 900));
        assert_eq!(s.snapped(), Some(Rect::new(0, 0, 1920, 1080)));
    }

    /// A click before the pointer has moved still lands on something.
    #[test]
    fn a_click_without_a_move_first_still_takes_the_screen() {
        let mut s = Selection::new(desktop()).with_screens(screens());
        let p = Point::new(500, 500);
        s.on_press(p);
        assert_eq!(s.on_release(p), Outcome::Capture(Rect::new(0, 0, 1920, 1080)));
    }

    /// Dragging is untouched by any of this.
    #[test]
    fn a_drag_on_the_bare_desktop_is_still_a_drag() {
        let mut s = Selection::new(desktop()).with_screens(screens());
        s.on_move(Point::new(100, 100));
        s.on_press(Point::new(100, 100));
        s.on_move(Point::new(300, 200));
        assert_eq!(
            s.on_release(Point::new(300, 200)),
            Outcome::Capture(Rect::new(100, 100, 201, 101))
        );
    }

    #[test]
    fn size_label_reads_like_the_image() {
        assert_eq!(size_label(Rect::new(0, 0, 1920, 1080)), "1920 × 1080");
    }
}
