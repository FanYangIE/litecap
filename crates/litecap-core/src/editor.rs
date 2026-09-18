//! What happens after the mouse comes up.
//!
//! Releasing the drag no longer finishes the capture: the selection stays put,
//! a toolbar appears, and the user can adjust the crop and draw on it. That is
//! the whole of that interaction, as a state machine with no OS in it — press,
//! move, release, a key, a toolbar button — so the behaviour that is hardest
//! to get right (resize handles that flip through their own edges, strokes
//! that must not escape the crop, undo) is covered by tests rather than by
//! clicking around.
//!
//! The renderers own only two things this file cannot express: pixels, and the
//! native text field used for typing.

use crate::annotate::{clamp_to, Document, Pt, Shape, ShapeHandle, Style, Tool, PALETTE, WEIGHTS};
pub use crate::geom::Handle;
use crate::geom::RectF;
use crate::geom::{Point, Rect};
use crate::selection::MIN_SELECTION_PX;
use crate::toolbar::Item;

/// Half the side of a resize grip, in desktop units.
const GRIP: f64 = 5.0;
/// Half the side of a grip's *hit* area. Bigger than the grip it serves: a
/// 10-point target is fussy to hit, and missing one starts drawing instead.
const GRIP_HIT: f64 = 11.0;

/// Where each grip is drawn, in absolute desktop units.
pub fn handles(region: Rect) -> Vec<(Handle, RectF)> {
    let (l, t) = (region.x as f64, region.y as f64);
    let (r, b) = (region.right() as f64, region.bottom() as f64);
    let (cx, cy) = ((l + r) / 2.0, (t + b) / 2.0);
    let at = |x: f64, y: f64| RectF::new(x - GRIP, y - GRIP, GRIP * 2.0, GRIP * 2.0);
    vec![
        (Handle::NorthWest, at(l, t)),
        (Handle::North, at(cx, t)),
        (Handle::NorthEast, at(r, t)),
        (Handle::East, at(r, cy)),
        (Handle::SouthEast, at(r, b)),
        (Handle::South, at(cx, b)),
        (Handle::SouthWest, at(l, b)),
        (Handle::West, at(l, cy)),
    ]
}

/// Which grip is under a point, if any. Corners win over edges when the hit
/// areas overlap on a small selection.
pub fn hit_handle(region: Rect, at: Point) -> Option<Handle> {
    let (x, y) = (at.x as f64, at.y as f64);
    let mut best: Option<(Handle, f64)> = None;
    for (handle, rect) in handles(region) {
        let (cx, cy) = rect.centre();
        if (x - cx).abs() <= GRIP_HIT && (y - cy).abs() <= GRIP_HIT {
            let distance = (x - cx).hypot(y - cy);
            // Corners are ranked ahead of edges by biasing their distance.
            let score = if handle.is_corner() {
                distance
            } else {
                distance + 1000.0
            };
            if best.is_none_or(|(_, b)| score < b) {
                best = Some((handle, score));
            }
        }
    }
    best.map(|(handle, _)| handle)
}

/// Apply a grip drag. The result is normalised, clamped to the desktop and
/// never smaller than the minimum selection.
pub fn resize(region: Rect, handle: Handle, to: Point, bounds: Rect) -> Rect {
    let mut left = region.x;
    let mut top = region.y;
    let mut right = region.right();
    let mut bottom = region.bottom();

    if handle.moves_left() {
        left = to.x;
    }
    if handle.moves_right() {
        right = to.x;
    }
    if handle.moves_top() {
        top = to.y;
    }
    if handle.moves_bottom() {
        bottom = to.y;
    }

    // Dragging a grip past the opposite edge flips the rectangle rather than
    // producing a negative size.
    if left > right {
        std::mem::swap(&mut left, &mut right);
    }
    if top > bottom {
        std::mem::swap(&mut top, &mut bottom);
    }

    let left = left.clamp(bounds.x, bounds.right());
    let top = top.clamp(bounds.y, bounds.bottom());
    let right = right.clamp(bounds.x, bounds.right());
    let bottom = bottom.clamp(bounds.y, bounds.bottom());

    Rect::new(
        left,
        top,
        (right - left).max(MIN_SELECTION_PX),
        (bottom - top).max(MIN_SELECTION_PX),
    )
}

/// What the pointer would do here, for choosing a cursor.
///
/// The platforms map this to their own cursors and share nothing else about
/// it; the decision itself lives here so the two cannot drift apart, and so
/// it can be tested against `on_press` without a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    /// Drag out a new mark.
    Draw,
    /// Place a text label.
    TypeText,
    /// Move the crop itself. Also what an empty crop interior offers when no
    /// tool is in hand.
    MoveCrop,
    ResizeCrop(Handle),
    /// A mark is under the pointer, waiting to be picked up.
    GrabMark,
    MoveMark,
    ReshapeMark(ShapeHandle),
    /// Off the crop entirely: a press here does nothing, so the pointer
    /// should stop suggesting otherwise.
    Outside,
}

/// What the editor wants the overlay to do next.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum EditAction {
    /// Nothing changed; do not repaint.
    #[default]
    Idle,
    Redraw,
    /// Finish: copy to the clipboard, and open "Save as" if `save`.
    Commit {
        save: bool,
    },
    /// Finish, and offer the result to another device on this network.
    ///
    /// The clipboard copy happens either way: sending is an extra, never a
    /// replacement for the thing the user already expects.
    Send,
    /// Finish by leaving the result on the screen as a floating window.
    ///
    /// Unlike [`EditAction::Send`] this does *not* also copy: the user picked
    /// pinning instead of copying, and a pin they can see is not improved by
    /// silently replacing whatever was on their clipboard.
    Pin,
    /// Leave without writing anything anywhere.
    Cancel,
    /// Put a native text field at this point and hand back what is typed.
    RequestText(Pt),
    /// Re-open the label at `index` for editing, filled in with `text`.
    EditText {
        index: usize,
        at: Pt,
        text: String,
        style: Style,
    },
}

/// Keys the editor understands. Chords are resolved by the platform, which is
/// the only layer that knows whether the user pressed Command or Control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKey {
    Escape,
    Enter,
    Undo,
    Redo,
    Save,
    Pin,
    /// Slide the crop by one desktop unit.
    ///
    /// The magnifier reports the exact pixel under the crosshair, which is a
    /// promise the mouse alone cannot keep: a pointer cannot reliably be put
    /// on one particular pixel. These three are how the promise is kept.
    Nudge { dx: i32, dy: i32 },
    /// Push the edge in that direction outward by one unit.
    Grow { dx: i32, dy: i32 },
    /// Pull the edge in that direction inward by one unit.
    Shrink { dx: i32, dy: i32 },
}

/// How far from a shape the pointer may be and still grab it, on top of the
/// shape's own width. Matches the slack the resize grips get: a thin pen line
/// is otherwise a two-point target.
const SHAPE_HIT_SLACK: f64 = 5.0;

/// Half the side of a mark's grip, and of its hit area. Smaller than the
/// crop's, because a mark can be small and eight big targets around a small
/// mark would leave nothing of the mark itself to grab.
pub const SHAPE_GRIP: f64 = 3.5;
const SHAPE_GRIP_HIT: f64 = 6.0;

#[derive(Debug, Clone, PartialEq)]
enum Drag {
    Shape(Shape),
    Grip {
        handle: Handle,
    },
    MoveRegion {
        start: Rect,
        grab: Point,
    },
    /// A grip of the selected annotation is being dragged.
    ReshapeShape {
        index: usize,
        handle: ShapeHandle,
        /// What the mark looked like before this drag, for undo and so that a
        /// long drag cannot accumulate rounding.
        original: Shape,
    },
    /// An existing annotation is being dragged somewhere else.
    MoveShape {
        index: usize,
        /// Where the pointer went down, so the shape follows the pointer
        /// rather than jumping its origin under it.
        grab: Point,
        /// The shape as it was before this drag: every mouse move is applied
        /// to *this*, so rounding cannot accumulate over a long drag.
        original: Shape,
    },
}

/// The post-selection editing session.
#[derive(Debug, Clone, PartialEq)]
pub struct Editor {
    /// The crop, in absolute desktop units.
    pub region: Rect,
    bounds: Rect,
    /// `None` means "no tool": dragging inside the selection moves it, which
    /// is what a user reaches for right after framing a shot.
    pub tool: Option<Tool>,
    pub style: Style,
    pub doc: Document,
    /// The mark whose grips are showing, if any.
    ///
    /// Selection exists only so a mark can be reshaped after the fact: it is
    /// set by pressing a mark and cleared by pressing anything else, so there
    /// is no mode to get stuck in.
    selected: Option<usize>,
    drag: Option<Drag>,
    /// Where the pointer last was, so the magnifier can follow it while a
    /// grip is being dragged — the moment the exact edge matters most.
    cursor: Point,
    /// Whether the result goes out on a backdrop.
    ///
    /// It changes the exported picture, not the crop, so nothing on the
    /// overlay moves when it is switched: the button's own state is the
    /// feedback. Previewing it would mean drawing the capture smaller than
    /// the rectangle the user is still dragging, which is a worse lie than
    /// showing nothing.
    pub beautify: bool,
}

impl Editor {
    pub fn new(region: Rect, bounds: Rect) -> Self {
        Self {
            region,
            bounds,
            tool: None,
            style: Style::default(),
            doc: Document::default(),
            selected: None,
            drag: None,
            beautify: false,
            cursor: Point::new(region.x, region.y),
        }
    }

    /// Where the pointer last was, in desktop units.
    pub fn cursor(&self) -> Point {
        self.cursor
    }

    /// True while one of the eight grips is being dragged.
    pub fn is_resizing(&self) -> bool {
        matches!(self.drag, Some(Drag::Grip { .. }))
    }

    /// The shape currently being dragged, for the renderer to preview.
    pub fn preview(&self) -> Option<&Shape> {
        match &self.drag {
            Some(Drag::Shape(shape)) => Some(shape),
            _ => None,
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// A press on the canvas. The overlay must have already ruled out the
    /// toolbar, which owns its own hit-testing.
    pub fn on_press(&mut self, at: Point) -> EditAction {
        self.cursor = at;
        // The grips of the selected mark come first: they are small, they are
        // only there because the user just picked that mark, and they sit on
        // top of everything else including the crop's own grips.
        if let (Some(handle), Some(index)) = (self.shape_handle_at(at), self.selected) {
            self.drag = Some(Drag::ReshapeShape {
                index,
                handle,
                original: self.doc.shapes()[index].clone(),
            });
            return EditAction::Redraw;
        }
        if let Some(handle) = hit_handle(self.region, at) {
            self.drag = Some(Drag::Grip { handle });
            return EditAction::Redraw;
        }

        if !self.region.contains(at) {
            // Outside the crop and off the toolbar: ignore rather than guess.
            return EditAction::Idle;
        }

        // A mark under the pointer is picked up, whatever tool is in hand,
        // and selecting it puts its grips on screen.
        if let Some(index) = self.shape_at(at) {
            self.selected = Some(index);
            self.drag = Some(Drag::MoveShape {
                index,
                grab: at,
                original: self.doc.shapes()[index].clone(),
            });
            return EditAction::Redraw;
        }
        // Pressing anywhere else puts the grips away.
        let had_selection = self.selected.take().is_some();

        match self.tool {
            Some(Tool::Text) => {
                EditAction::RequestText(clamp_to(self.region, Pt::new(at.x as f64, at.y as f64)))
            }
            Some(tool) => {
                let start = clamp_to(self.region, Pt::new(at.x as f64, at.y as f64));
                let mut shape = Shape::start(tool, start, self.style);
                // Only the document knows how far the series has counted, and
                // `Shape::start` cannot see it. Numbering here — before the
                // shape is ever previewed — means the disc shows its real
                // number while it is still being positioned.
                if let Some(Shape::Counter { number, .. }) = &mut shape {
                    *number = self.doc.next_counter_number();
                }
                self.drag = shape.map(Drag::Shape);
                EditAction::Redraw
            }
            None => {
                // No tool and no mark here: the drag moves the crop.
                self.drag = Some(Drag::MoveRegion {
                    start: self.region,
                    grab: at,
                });
                if had_selection {
                    EditAction::Redraw
                } else {
                    EditAction::Idle
                }
            }
        }
    }

    pub fn on_move(&mut self, at: Point, constrain: bool) -> EditAction {
        self.cursor = at;
        match &mut self.drag {
            None => EditAction::Idle,
            Some(Drag::Shape(shape)) => {
                shape.extend_with(
                    clamp_to(self.region, Pt::new(at.x as f64, at.y as f64)),
                    constrain,
                );
                EditAction::Redraw
            }
            Some(Drag::Grip { handle }) => {
                self.region = resize(self.region, *handle, at, self.bounds);
                EditAction::Redraw
            }
            Some(Drag::ReshapeShape {
                index,
                handle,
                original,
            }) => {
                let mut to = clamp_to(self.region, Pt::new(at.x as f64, at.y as f64));
                if constrain {
                    to = constrained_handle_target(original, *handle, to);
                }
                self.doc.set_shape(*index, original.resized(*handle, to));
                EditAction::Redraw
            }
            Some(Drag::MoveShape {
                index,
                grab,
                original,
            }) => {
                let (dx, dy) = ((at.x - grab.x) as f64, (at.y - grab.y) as f64);
                let moved = offset_within(original, dx, dy, self.region);
                self.doc.set_shape(*index, moved);
                EditAction::Redraw
            }
            Some(Drag::MoveRegion { start, grab }) => {
                let dx = at.x - grab.x;
                let dy = at.y - grab.y;
                let moved = start.translate(dx, dy);
                self.region = clamp_inside(moved, self.bounds);
                EditAction::Redraw
            }
        }
    }

    pub fn on_release(&mut self, at: Point, constrain: bool) -> EditAction {
        let action = self.on_move(at, constrain);
        match self.drag.take() {
            Some(Drag::Shape(shape)) => {
                if shape.is_meaningful() {
                    // Selected straight away: the moment right after drawing
                    // is when a mark most often needs adjusting -- but only if
                    // it is a mark that *can* be adjusted. A freehand stroke
                    // otherwise came to rest wearing eight grips that distort
                    // it, which is the opposite of what it needs.
                    let adjustable = shape.is_adjustable();
                    self.doc.push(shape);
                    self.selected = adjustable.then(|| self.doc.shapes().len() - 1);
                }
                EditAction::Redraw
            }
            Some(Drag::ReshapeShape {
                index, original, ..
            }) => {
                self.doc.record_replace(index, original);
                EditAction::Redraw
            }
            Some(Drag::MoveShape {
                index, original, ..
            }) => {
                // The offset that actually stuck, which is not the pointer's:
                // the shape was held inside the crop on the way.
                let now = &self.doc.shapes()[index];
                let (dx, dy) = (
                    now.bounds().x - original.bounds().x,
                    now.bounds().y - original.bounds().y,
                );
                self.doc.record_move(index, dx, dy);
                EditAction::Redraw
            }
            _ => action,
        }
    }

    /// The annotation the pointer could pick up right now, if any.
    ///
    /// A mark can be picked up whatever tool is in hand. Having to put the
    /// tool away first is a mode the user has to know about, and the marks
    /// are the most obvious thing on the screen to reach for — so pressing on
    /// one means *that* mark, and pressing anywhere else means the tool.
    ///
    /// The cost is that a new mark cannot be started from exactly on top of an
    /// existing one; start it a few points clear instead.
    pub fn shape_at(&self, at: Point) -> Option<usize> {
        if !self.region.contains(at) {
            return None;
        }
        let point = Pt::new(at.x as f64, at.y as f64);
        // Freehand marks do not take part: a click on a pen stroke passes
        // through to whatever adjustable mark is under it, rather than
        // selecting something that cannot be adjusted anyway. Front to back,
        // so the one the user can see is the one they get.
        self.doc
            .shapes()
            .iter()
            .enumerate()
            .rev()
            .find(|(_, shape)| shape.is_adjustable() && shape.hit_test(point, SHAPE_HIT_SLACK))
            .map(|(index, _)| index)
    }

    /// Drop the selection when undo has taken the mark away, so no grips are
    /// left floating around a mark that is no longer there.
    fn forget_missing_selection(&mut self) {
        if self.selected.is_some_and(|i| i >= self.doc.shapes().len()) {
            self.selected = None;
        }
    }

    /// The style the label at `index` was written with.
    pub fn text_style(&self, index: usize) -> Option<Style> {
        self.text_of(index).map(|(_, _, style)| style)
    }

    /// The text of the label at `index`, if that is what it is.
    fn text_of(&self, index: usize) -> Option<(Pt, String, Style)> {
        match self.doc.shapes().get(index)? {
            Shape::Text {
                at, text, style, ..
            } => Some((*at, text.clone(), *style)),
            _ => None,
        }
    }

    /// True while an annotation is being dragged to a new place.
    pub fn is_moving_shape(&self) -> bool {
        matches!(self.drag, Some(Drag::MoveShape { .. }))
    }

    /// True while one of a mark's own grips is being dragged.
    pub fn is_reshaping(&self) -> bool {
        matches!(self.drag, Some(Drag::ReshapeShape { .. }))
    }

    /// The mark whose grips should be drawn, if any.
    pub fn selected_shape(&self) -> Option<&Shape> {
        self.doc.shapes().get(self.selected?)
    }

    /// What a press at `at` would begin — or, while a drag is running, what
    /// that drag is doing.
    ///
    /// Exists so the pointer can promise the next click honestly. The order
    /// below mirrors [`Editor::on_press`] exactly, and a test presses at a
    /// grid of points and fails if the two ever disagree: a cursor that shows
    /// a resize arrow where a click would draw a rectangle is worse than no
    /// cursor at all.
    ///
    /// The overlay must rule out the toolbar first; hit-testing that is not
    /// the editor's business.
    pub fn gesture_at(&self, at: Point) -> Gesture {
        // A drag in progress wins outright: the pointer has usually left
        // whatever it grabbed, and what matters is what it is still doing.
        match &self.drag {
            Some(Drag::Shape(_)) => return Gesture::Draw,
            Some(Drag::Grip { handle }) => return Gesture::ResizeCrop(*handle),
            Some(Drag::MoveRegion { .. }) => return Gesture::MoveCrop,
            Some(Drag::ReshapeShape { handle, .. }) => return Gesture::ReshapeMark(*handle),
            Some(Drag::MoveShape { .. }) => return Gesture::MoveMark,
            None => {}
        }

        if self.selected.is_some() {
            if let Some(handle) = self.shape_handle_at(at) {
                return Gesture::ReshapeMark(handle);
            }
        }
        if let Some(handle) = hit_handle(self.region, at) {
            return Gesture::ResizeCrop(handle);
        }
        if !self.region.contains(at) {
            return Gesture::Outside;
        }
        if self.shape_at(at).is_some() {
            return Gesture::GrabMark;
        }
        match self.tool {
            Some(Tool::Text) => Gesture::TypeText,
            Some(_) => Gesture::Draw,
            None => Gesture::MoveCrop,
        }
    }

    /// The grip of the selected mark under `at`, if any.
    ///
    /// Corners win over edges on a small mark, the same way the crop's do.
    pub fn shape_handle_at(&self, at: Point) -> Option<ShapeHandle> {
        let shape = self.selected_shape()?;
        let (x, y) = (at.x as f64, at.y as f64);
        let mut best: Option<(ShapeHandle, f64)> = None;
        for (handle, point) in shape.handles() {
            if (x - point.x).abs() > SHAPE_GRIP_HIT || (y - point.y).abs() > SHAPE_GRIP_HIT {
                continue;
            }
            let distance = (x - point.x).hypot(y - point.y);
            let edge = matches!(handle, ShapeHandle::Grip(grip) if !grip.is_corner());
            let score = if edge { distance + 1000.0 } else { distance };
            if best.is_none_or(|(_, b)| score < b) {
                best = Some((handle, score));
            }
        }
        best.map(|(handle, _)| handle)
    }

    /// Store the text a native field produced. Empty input adds nothing.
    ///
    /// `size` is the laid-out size of `text` in desktop units; only the
    /// platform can measure a font, so it comes in from outside.
    pub fn add_text(&mut self, at: Pt, text: &str, size: (f64, f64)) -> EditAction {
        let shape = Shape::Text {
            at,
            text: text.to_string(),
            size,
            style: self.style,
        };
        if shape.is_meaningful() {
            self.doc.push(shape);
            EditAction::Redraw
        } else {
            EditAction::Idle
        }
    }

    /// A toolbar button was pressed.
    pub fn apply(&mut self, item: Item) -> EditAction {
        match item {
            Item::Tool(tool) => {
                // Pressing the active tool again turns it off, which is how a
                // user gets back to moving the selection.
                self.tool = if self.tool == Some(tool) {
                    None
                } else {
                    Some(tool)
                };
                EditAction::Redraw
            }
            Item::Color(index) => {
                self.style.color = PALETTE[index.min(PALETTE.len() - 1)];
                EditAction::Redraw
            }
            Item::Weight(index) => {
                self.style.weight = index.min(WEIGHTS.len() - 1);
                EditAction::Redraw
            }
            Item::Undo => {
                self.doc.undo();
                self.forget_missing_selection();
                EditAction::Redraw
            }
            // Exactly what Escape does, and it must stay exactly that: the
            // capture is dropped and nothing reaches the clipboard.
            Item::Cancel => EditAction::Cancel,
            Item::Beautify => {
                self.beautify = !self.beautify;
                EditAction::Redraw
            }
            Item::Pin => EditAction::Pin,
            Item::Send => EditAction::Send,
            Item::Save => EditAction::Commit { save: true },
            Item::Copy => EditAction::Commit { save: false },
        }
    }

    pub fn on_key(&mut self, key: EditorKey) -> EditAction {
        match key {
            EditorKey::Escape => EditAction::Cancel,
            EditorKey::Enter => EditAction::Commit { save: false },
            EditorKey::Save => EditAction::Commit { save: true },
            EditorKey::Pin => EditAction::Pin,
            EditorKey::Undo => {
                self.doc.undo();
                self.forget_missing_selection();
                EditAction::Redraw
            }
            EditorKey::Redo => {
                self.doc.redo();
                self.forget_missing_selection();
                EditAction::Redraw
            }
            EditorKey::Nudge { dx, dy } => self.slide_region(dx, dy),
            EditorKey::Grow { dx, dy } => self.stretch_region(dx, dy, true),
            EditorKey::Shrink { dx, dy } => self.stretch_region(dx, dy, false),
        }
    }

    /// Move the whole crop, keeping it on the desktop.
    fn slide_region(&mut self, dx: i32, dy: i32) -> EditAction {
        if dx == 0 && dy == 0 {
            return EditAction::Idle;
        }
        let moved = clamp_inside(self.region.translate(dx, dy), self.bounds);
        if moved == self.region {
            return EditAction::Idle;
        }
        self.region = moved;
        EditAction::Redraw
    }

    /// Move one edge of the crop by a unit, without moving the other three.
    ///
    /// `outward` decides which way: growing pushes the edge in the direction
    /// pressed, shrinking pulls it back. Only one edge moves per press, so the
    /// opposite one stays exactly where the user put it.
    fn stretch_region(&mut self, dx: i32, dy: i32, outward: bool) -> EditAction {
        let mut left = self.region.x;
        let mut top = self.region.y;
        let mut right = self.region.right();
        let mut bottom = self.region.bottom();
        let step = if outward { 1 } else { -1 };

        match (dx, dy) {
            (d, 0) if d < 0 => left -= step,
            (d, 0) if d > 0 => right += step,
            (0, d) if d < 0 => top -= step,
            (0, d) if d > 0 => bottom += step,
            _ => return EditAction::Idle,
        }

        // Never past the desktop, and never smaller than a pixel: a crop with
        // no width cannot be seen, resized or committed.
        left = left.clamp(self.bounds.x, self.bounds.right());
        top = top.clamp(self.bounds.y, self.bounds.bottom());
        right = right.clamp(self.bounds.x, self.bounds.right());
        bottom = bottom.clamp(self.bounds.y, self.bounds.bottom());
        let adjusted = Rect::new(left, top, (right - left).max(1), (bottom - top).max(1));
        if adjusted == self.region {
            return EditAction::Idle;
        }
        self.region = adjusted;
        EditAction::Redraw
    }

    /// A double-click inside the crop commits, the way it does in the tools
    /// people already have muscle memory for — unless it lands on a label,
    /// which opens it for editing instead. Retyping a word is otherwise
    /// undo-and-type-it-all-again.
    pub fn on_double_click(&mut self, at: Point) -> EditAction {
        if !self.region.contains(at) {
            return EditAction::Idle;
        }
        // A double-click also delivered a press, which may have picked the
        // label up; drop that drag so it cannot follow the pointer while the
        // field is open.
        if let Some(index) = self.shape_at(at) {
            if let Some((at, text, style)) = self.text_of(index) {
                self.drag = None;
                return EditAction::EditText {
                    index,
                    at,
                    text,
                    style,
                };
            }
        }
        EditAction::Commit { save: false }
    }

    /// Store the edited text of the label at `index`.
    ///
    /// Blank input leaves the label alone: a mark is deleted with undo, not by
    /// clearing it and hoping that is what was meant.
    pub fn replace_text(&mut self, index: usize, text: &str, size: (f64, f64)) -> EditAction {
        let Some((at, _, style)) = self.text_of(index) else {
            return EditAction::Idle;
        };
        if text.trim().is_empty() {
            return EditAction::Idle;
        }
        self.doc.replace_shape(
            index,
            Shape::Text {
                at,
                text: text.to_string(),
                size,
                style,
            },
        );
        EditAction::Redraw
    }
}

/// Offset a shape, stopping it at the edges of the crop.
///
/// The shape is clamped as a whole rather than point by point: clamping the
/// points would deform a stroke pushed against an edge instead of stopping it.
fn offset_within(shape: &Shape, dx: f64, dy: f64, region: Rect) -> Shape {
    let bounds = shape.bounds();
    let (left, top) = (region.x as f64, region.y as f64);
    let (right, bottom) = (region.right() as f64, region.bottom() as f64);

    // A shape wider than the crop — a pen stroke drawn before the crop was
    // shrunk — cannot be contained; leave it free rather than pinning it.
    let dx = if bounds.width <= right - left {
        dx.clamp(left - bounds.x, right - (bounds.x + bounds.width))
    } else {
        dx
    };
    let dy = if bounds.height <= bottom - top {
        dy.clamp(top - bounds.y, bottom - (bounds.y + bounds.height))
    } else {
        dy
    };
    shape.translated(dx, dy)
}

/// Keep `rect` inside `bounds` by translation only; it is never resized.
/// Where a grip drag should land when the modifier is held.
///
/// The same regular forms drawing uses, applied to the point that is *not*
/// moving: a corner grip squares the mark against the opposite corner, an
/// arrow end locks to 45 degrees about the other end.
fn constrained_handle_target(original: &Shape, handle: ShapeHandle, to: Pt) -> Pt {
    match (original, handle) {
        (Shape::Arrow { to: end, .. }, ShapeHandle::Start) => crate::annotate::snap_to_45(*end, to),
        (Shape::Arrow { from, .. }, ShapeHandle::End) => crate::annotate::snap_to_45(*from, to),
        (Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. }, ShapeHandle::Grip(grip)) => {
            // An edge grip moves one side; there is no opposite corner to
            // square against, so it stays free.
            let corner = grip.moves_left() != grip.moves_right()
                && grip.moves_top() != grip.moves_bottom();
            if !corner {
                return to;
            }
            // The two points as drawn, not `bounds()`: that one is padded by
            // the stroke width on purpose, and squaring against a padded
            // corner is off by half a pen.
            let (left, right) = (a.x.min(b.x), a.x.max(b.x));
            let (top, bottom) = (a.y.min(b.y), a.y.max(b.y));
            let anchor = Pt::new(
                if grip.moves_left() { right } else { left },
                if grip.moves_top() { bottom } else { top },
            );
            crate::annotate::square_from(anchor, to)
        }
        _ => to,
    }
}

fn clamp_inside(rect: Rect, bounds: Rect) -> Rect {
    let x = rect.x.min(bounds.right() - rect.width).max(bounds.x);
    let y = rect.y.min(bounds.bottom() - rect.height).max(bounds.y);
    Rect::new(x, y, rect.width, rect.height)
}

#[cfg(test)]
mod pixel_adjust_tests {
    use super::*;

    fn editor() -> Editor {
        Editor::new(Rect::new(100, 100, 200, 150), Rect::new(0, 0, 1000, 800))
    }

    #[test]
    fn arrows_slide_the_crop_without_resizing_it() {
        let mut e = editor();
        assert_eq!(e.on_key(EditorKey::Nudge { dx: 1, dy: 0 }), EditAction::Redraw);
        assert_eq!(e.region, Rect::new(101, 100, 200, 150));
        e.on_key(EditorKey::Nudge { dx: 0, dy: -1 });
        assert_eq!(e.region, Rect::new(101, 99, 200, 150));
        assert_eq!(e.on_key(EditorKey::Nudge { dx: 0, dy: 0 }), EditAction::Idle);
    }

    #[test]
    fn growing_moves_only_the_edge_that_was_pressed() {
        // The point of adjusting by key is that the *other* three edges stay
        // exactly where the user already put them.
        let mut e = editor();
        e.on_key(EditorKey::Grow { dx: 1, dy: 0 });
        assert_eq!(e.region, Rect::new(100, 100, 201, 150), "right edge only");
        e.on_key(EditorKey::Grow { dx: -1, dy: 0 });
        assert_eq!(e.region, Rect::new(99, 100, 202, 150), "left edge only");
        e.on_key(EditorKey::Grow { dx: 0, dy: -1 });
        assert_eq!(e.region, Rect::new(99, 99, 202, 151), "top edge only");
        e.on_key(EditorKey::Grow { dx: 0, dy: 1 });
        assert_eq!(e.region, Rect::new(99, 99, 202, 152), "bottom edge only");
    }

    #[test]
    fn shrinking_is_the_exact_inverse_of_growing() {
        let mut e = editor();
        let start = e.region;
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            e.on_key(EditorKey::Grow { dx, dy });
            e.on_key(EditorKey::Shrink { dx, dy });
            assert_eq!(e.region, start, "grow then shrink {dx},{dy} did not cancel");
        }
    }

    #[test]
    fn the_crop_never_slides_off_the_desktop() {
        let mut e = Editor::new(Rect::new(0, 0, 200, 150), Rect::new(0, 0, 1000, 800));
        for _ in 0..50 {
            e.on_key(EditorKey::Nudge { dx: -1, dy: -1 });
        }
        assert_eq!(e.region, Rect::new(0, 0, 200, 150));
        assert_eq!(e.on_key(EditorKey::Nudge { dx: -1, dy: 0 }), EditAction::Idle);
        for _ in 0..2000 {
            e.on_key(EditorKey::Nudge { dx: 1, dy: 1 });
        }
        assert_eq!(e.region, Rect::new(800, 650, 200, 150));
    }

    #[test]
    fn shrinking_stops_at_one_unit_rather_than_inverting() {
        let mut e = editor();
        for _ in 0..500 {
            e.on_key(EditorKey::Shrink { dx: 1, dy: 0 });
            e.on_key(EditorKey::Shrink { dx: 0, dy: 1 });
        }
        assert!(e.region.width >= 1 && e.region.height >= 1, "{:?}", e.region);
        assert_eq!(e.on_key(EditorKey::Shrink { dx: 1, dy: 0 }), EditAction::Idle);
    }

    #[test]
    fn a_corner_grip_squares_against_the_opposite_corner_not_a_padded_box() {
        use crate::annotate::Style;
        let mark = Shape::Rect {
            a: Pt::new(100.0, 100.0),
            b: Pt::new(200.0, 160.0),
            style: Style::default(),
        };
        // Dragging the bottom-right corner: the top-left stays put, and the
        // result is square measured from *that* point.
        let to = Pt::new(260.0, 190.0);
        let got = constrained_handle_target(&mark, ShapeHandle::Grip(Handle::SouthEast), to);
        assert_eq!(got, Pt::new(260.0, 260.0));
        let (w, h) = ((got.x - 100.0).abs(), (got.y - 100.0).abs());
        assert!((w - h).abs() < 1e-9, "{w} x {h}");

        // Dragging the top-left instead: the bottom-right is the anchor.
        let got = constrained_handle_target(
            &mark,
            ShapeHandle::Grip(Handle::NorthWest),
            Pt::new(40.0, 80.0),
        );
        let (w, h) = ((got.x - 200.0).abs(), (got.y - 160.0).abs());
        assert!((w - h).abs() < 1e-9, "{w} x {h}");
    }

    #[test]
    fn an_edge_grip_is_left_free_because_it_has_no_opposite_corner() {
        use crate::annotate::Style;
        let mark = Shape::Rect {
            a: Pt::new(100.0, 100.0),
            b: Pt::new(200.0, 160.0),
            style: Style::default(),
        };
        let to = Pt::new(275.0, 133.0);
        for edge in [Handle::East, Handle::West, Handle::North, Handle::South] {
            assert_eq!(
                constrained_handle_target(&mark, ShapeHandle::Grip(edge), to),
                to,
                "{edge:?} should not be squared"
            );
        }
    }

    #[test]
    fn growing_stops_at_the_edge_of_the_desktop() {
        let mut e = Editor::new(Rect::new(0, 0, 1000, 800), Rect::new(0, 0, 1000, 800));
        assert_eq!(e.on_key(EditorKey::Grow { dx: 1, dy: 0 }), EditAction::Idle);
        assert_eq!(e.on_key(EditorKey::Grow { dx: -1, dy: 0 }), EditAction::Idle);
        assert_eq!(e.region, Rect::new(0, 0, 1000, 800));
    }
}

#[cfg(test)]
mod tests {
    /// The cursor is a promise about the next click, so `gesture_at` has to
    /// agree with `on_press` everywhere — including the awkward places: the
    /// grip overlaps, the crop edge, the point just outside it.
    ///
    /// Hovering and dragging are not always the same word — offering to pick
    /// a mark up becomes moving it — so the table below is the intended
    /// transition, and anything else is a cursor that lied.
    ///
    /// Pressing is destructive, so each probe runs on a fresh clone.
    #[test]
    fn the_gesture_matches_what_pressing_actually_does() {
        use super::*;

        fn after_press(promised: Gesture) -> Gesture {
            match promised {
                // The only place the word changes: the offer becomes the act.
                Gesture::GrabMark => Gesture::MoveMark,
                other => other,
            }
        }

        let region = Rect::new(100, 100, 200, 150);
        let bounds = Rect::new(0, 0, 800, 600);

        let plain = Editor::new(region, bounds);

        let mut with_tool = Editor::new(region, bounds);
        with_tool.apply(Item::Tool(Tool::Rect));

        let mut with_mark = Editor::new(region, bounds);
        with_mark.apply(Item::Tool(Tool::Rect));
        with_mark.on_press(Point::new(150, 150));
        with_mark.on_move(Point::new(220, 200), false);
        with_mark.on_release(Point::new(220, 200), false);
        with_mark.apply(Item::Tool(Tool::Rect));

        let points = [
            Point::new(10, 10),    // far outside
            Point::new(100, 100),  // the crop's top-left grip
            Point::new(300, 250),  // the crop's bottom-right grip
            Point::new(200, 100),  // the crop's top edge grip
            // On the drawn rectangle's top edge — a rectangle is hit on its
            // stroke, not its fill — and more than the 6px grip radius away
            // from both the corner grip at x=150 and the edge grip at x=185.
            Point::new(168, 150),
            Point::new(220, 200),  // a grip of the drawn mark
            Point::new(280, 240),  // inside the crop, empty in every case
            Point::new(99, 175),   // one pixel outside the left edge
        ];

        let mut seen = std::collections::HashSet::new();
        for (name, editor) in [
            ("no tool", &plain),
            ("tool in hand", &with_tool),
            ("mark selected", &with_mark),
        ] {
            for at in points {
                let promised = editor.gesture_at(at);
                seen.insert(std::mem::discriminant(&promised));
                let mut probe = editor.clone();
                probe.on_press(at);
                let actual = probe.gesture_at(at);
                assert_eq!(
                    after_press(promised),
                    actual,
                    "{name} at {at:?}: the pointer promised {promised:?}, pressing began {actual:?}"
                );
            }
        }

        // A table this size is worthless if the interesting rows never ran.
        for expected in [
            Gesture::Outside,
            Gesture::Draw,
            Gesture::MoveCrop,
            Gesture::ResizeCrop(Handle::NorthWest),
            Gesture::GrabMark,
            Gesture::ReshapeMark(ShapeHandle::Start),
        ] {
            assert!(
                seen.contains(&std::mem::discriminant(&expected)),
                "no probe ever produced {expected:?}; the test is not covering it"
            );
        }
    }

    /// The specific complaint this was written for: off the crop, the pointer
    /// must stop offering to do something.
    #[test]
    fn leaving_the_crop_offers_nothing() {
        use super::*;
        let editor = Editor::new(Rect::new(100, 100, 200, 150), Rect::new(0, 0, 800, 600));
        assert_eq!(editor.gesture_at(Point::new(10, 10)), Gesture::Outside);
        assert_eq!(editor.gesture_at(Point::new(500, 400)), Gesture::Outside);
        // Just inside is emphatically not outside.
        assert_ne!(editor.gesture_at(Point::new(200, 175)), Gesture::Outside);
    }

    use super::*;
    use crate::annotate::Tool;

    fn bounds() -> Rect {
        Rect::new(0, 0, 1512, 982)
    }

    fn editor() -> Editor {
        Editor::new(Rect::new(200, 200, 400, 300), bounds())
    }

    #[test]
    fn every_handle_gets_a_grip_and_they_are_all_distinct() {
        let grips = handles(Rect::new(0, 0, 100, 100));
        assert_eq!(grips.len(), Handle::ALL.len());
        for (i, (ha, ra)) in grips.iter().enumerate() {
            for (hb, rb) in &grips[i + 1..] {
                assert_ne!(ha, hb);
                assert_ne!(ra.centre(), rb.centre());
            }
        }
    }

    #[test]
    fn grips_are_hit_from_slightly_outside_the_selection() {
        let region = Rect::new(100, 100, 200, 150);
        assert_eq!(
            hit_handle(region, Point::new(100, 100)),
            Some(Handle::NorthWest)
        );
        assert_eq!(
            hit_handle(region, Point::new(300, 250)),
            Some(Handle::SouthEast)
        );
        assert_eq!(
            hit_handle(region, Point::new(200, 100)),
            Some(Handle::North)
        );
        // A few points outside the edge still count, or the target is fussy.
        assert_eq!(
            hit_handle(region, Point::new(94, 96)),
            Some(Handle::NorthWest)
        );
        // The middle of the selection is canvas, not a grip.
        assert_eq!(hit_handle(region, Point::new(200, 175)), None);
    }

    #[test]
    fn resizing_moves_only_the_edges_that_handle_owns() {
        let region = Rect::new(100, 100, 200, 200);
        let resized = resize(region, Handle::East, Point::new(400, 999), bounds());
        assert_eq!(
            resized,
            Rect::new(100, 100, 300, 200),
            "east must not move y"
        );

        let resized = resize(region, Handle::North, Point::new(999, 50), bounds());
        assert_eq!(
            resized,
            Rect::new(100, 50, 200, 250),
            "north must not move x"
        );
    }

    #[test]
    fn dragging_a_grip_through_the_far_edge_flips_instead_of_going_negative() {
        let region = Rect::new(100, 100, 200, 200);
        let flipped = resize(region, Handle::West, Point::new(500, 0), bounds());
        assert_eq!(flipped, Rect::new(300, 100, 200, 200));
        assert!(flipped.width > 0 && flipped.height > 0);
    }

    #[test]
    fn resizing_is_clamped_to_the_desktop_and_to_a_minimum() {
        let region = Rect::new(100, 100, 200, 200);
        let huge = resize(
            region,
            Handle::SouthEast,
            Point::new(99_999, 99_999),
            bounds(),
        );
        assert_eq!(huge.right(), bounds().right());
        assert_eq!(huge.bottom(), bounds().bottom());

        let tiny = resize(region, Handle::SouthEast, Point::new(100, 100), bounds());
        assert_eq!(tiny.width, MIN_SELECTION_PX);
        assert_eq!(tiny.height, MIN_SELECTION_PX);
    }

    #[test]
    fn the_magnifier_follows_a_grip_and_only_a_grip() {
        let mut e = editor();
        assert!(!e.is_resizing());

        // Dragging a corner is when the exact edge matters, so the magnifier
        // is wanted; dragging the middle to move the crop is not.
        e.on_press(Point::new(200, 200)); // the north-west grip
        assert!(e.is_resizing());
        e.on_move(Point::new(180, 190), false);
        assert_eq!(e.cursor(), Point::new(180, 190));
        e.on_release(Point::new(180, 190), false);
        assert!(!e.is_resizing());

        e.on_press(Point::new(400, 350)); // inside, no tool: a move
        assert!(!e.is_resizing());
        e.on_release(Point::new(410, 360), false);
        assert_eq!(e.cursor(), Point::new(410, 360));
    }

    #[test]
    fn with_no_tool_dragging_inside_moves_the_crop() {
        let mut e = editor();
        assert_eq!(e.tool, None);
        e.on_press(Point::new(300, 300));
        e.on_move(Point::new(350, 320), false);
        e.on_release(Point::new(350, 320), false);
        assert_eq!(e.region, Rect::new(250, 220, 400, 300));
        assert!(e.doc.is_empty(), "moving must not draw anything");
    }

    #[test]
    fn moving_the_crop_stops_at_the_desktop_edge() {
        let mut e = editor();
        e.on_press(Point::new(300, 300));
        e.on_move(Point::new(-9999, -9999), false);
        assert_eq!(e.region, Rect::new(0, 0, 400, 300));
        e.on_move(Point::new(9999, 9999), false);
        assert_eq!(e.region.right(), bounds().right());
        assert_eq!(e.region.bottom(), bounds().bottom());
    }

    #[test]
    fn choosing_a_tool_makes_the_same_drag_draw_instead() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        let region_before = e.region;
        e.on_press(Point::new(250, 250));
        e.on_move(Point::new(400, 380), false);
        assert!(e.preview().is_some());
        e.on_release(Point::new(400, 380), false);
        assert_eq!(e.region, region_before, "drawing must not move the crop");
        assert_eq!(e.doc.shapes().len(), 1);
        assert!(e.preview().is_none());
    }

    #[test]
    fn pressing_the_active_tool_again_turns_it_off() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Arrow));
        assert_eq!(e.tool, Some(Tool::Arrow));
        e.apply(Item::Tool(Tool::Arrow));
        assert_eq!(e.tool, None);
        e.apply(Item::Tool(Tool::Pen));
        assert_eq!(e.tool, Some(Tool::Pen));
    }

    #[test]
    fn strokes_cannot_escape_the_crop() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Pen));
        e.on_press(Point::new(250, 250));
        e.on_move(Point::new(-500, -500), false);
        e.on_release(Point::new(9999, 9999), false);
        match &e.doc.shapes()[0] {
            Shape::Pen { points, .. } => {
                for p in points {
                    assert!(
                        p.x >= e.region.x as f64 && p.x <= e.region.right() as f64,
                        "{p:?}"
                    );
                    assert!(
                        p.y >= e.region.y as f64 && p.y <= e.region.bottom() as f64,
                        "{p:?}"
                    );
                }
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_bare_click_with_a_tool_leaves_nothing_behind() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(300, 300));
        e.on_release(Point::new(301, 300), false);
        assert!(e.doc.is_empty());
    }

    /// The point of this change: a marker can be dragged somewhere else.
    #[test]
    fn dragging_an_annotation_moves_it() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(250, 250));
        e.on_move(Point::new(350, 320), false);
        e.on_release(Point::new(350, 320), false);
        let drawn = e.doc.shapes()[0].clone();

        // Put the tool away: with a pen in hand a drag still draws.
        e.apply(Item::Tool(Tool::Rect));
        assert_eq!(e.tool, None);

        // Grab the rectangle by its left edge, clear of the eight grips the
        // freshly drawn mark is showing, and drag it 40 x 20.
        e.on_press(Point::new(250, 266));
        assert!(e.is_moving_shape());
        e.on_move(Point::new(290, 286), false);
        e.on_release(Point::new(290, 286), false);

        assert_eq!(e.doc.shapes().len(), 1, "the drag must not add a shape");
        assert_eq!(e.doc.shapes()[0], drawn.translated(40.0, 20.0));
        assert!(!e.is_moving_shape());

        // And one undo puts it back, rather than deleting it.
        e.on_key(EditorKey::Undo);
        assert_eq!(e.doc.shapes()[0], drawn);
    }

    /// The rule the user asked for: no mode switch. A mark is grabbed even
    /// with a tool still selected, and only empty canvas draws.
    #[test]
    fn a_mark_is_moved_without_putting_the_tool_away() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(250, 250));
        e.on_release(Point::new(350, 320), false);
        let drawn = e.doc.shapes()[0].clone();
        assert_eq!(e.tool, Some(Tool::Rect), "the tool stays in hand");

        // Straight onto the rectangle's edge, no toolbar click in between,
        // and clear of the grips it is showing.
        e.on_press(Point::new(250, 266));
        assert!(e.is_moving_shape());
        e.on_move(Point::new(280, 281), false);
        e.on_release(Point::new(280, 281), false);

        assert_eq!(e.doc.shapes().len(), 1, "no second rectangle was drawn");
        assert_eq!(e.doc.shapes()[0], drawn.translated(30.0, 15.0));

        // Clear of the mark, the tool still draws.
        e.on_press(Point::new(500, 450));
        assert!(!e.is_moving_shape());
        e.on_move(Point::new(560, 500), false);
        e.on_release(Point::new(560, 500), false);
        assert_eq!(e.doc.shapes().len(), 2);
    }

    /// The text tool is no different: pressing on a mark moves it rather than
    /// opening a field on top of it.
    #[test]
    fn the_text_tool_also_grabs_a_mark_instead_of_typing_on_it() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(250, 250));
        e.on_release(Point::new(350, 320), false);
        e.apply(Item::Tool(Tool::Text));

        let action = e.on_press(Point::new(250, 266));
        assert_eq!(action, EditAction::Redraw);
        assert!(e.is_moving_shape());

        // And empty canvas still asks for a field.
        e.on_release(Point::new(250, 266), false);
        assert!(matches!(
            e.on_press(Point::new(500, 450)),
            EditAction::RequestText(_)
        ));
    }

    /// The whole point of the tool: drop three markers, get 1, 2, 3 without
    /// having chosen any of those numbers.
    #[test]
    fn numbered_markers_count_up_as_they_are_placed() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Counter));

        for (i, x) in [250, 300, 350].iter().enumerate() {
            e.on_press(Point::new(*x, 260));
            e.on_release(Point::new(*x, 260), false);
            assert_eq!(e.doc.shapes().len(), i + 1);
        }
        assert_eq!(numbers(&e), vec![1, 2, 3]);

        // Undo hands the number back, so the next one placed is a 3 again
        // rather than a second 4 appearing later in the series.
        e.on_key(EditorKey::Undo);
        assert_eq!(numbers(&e), vec![1, 2]);
        e.on_press(Point::new(400, 260));
        e.on_release(Point::new(400, 260), false);
        assert_eq!(numbers(&e), vec![1, 2, 3]);
    }

    /// A press that never turns into a drag still has to leave a marker: for
    /// every other tool that gesture is a cancelled shape.
    #[test]
    fn a_marker_is_placed_by_a_click_and_positioned_by_the_drag() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Counter));
        e.on_press(Point::new(250, 260));
        e.on_move(Point::new(320, 280), false);
        e.on_release(Point::new(320, 280), false);

        match &e.doc.shapes()[0] {
            Shape::Counter { at, number, .. } => {
                assert_eq!(*number, 1);
                assert_eq!(*at, Pt::new(320.0, 280.0), "it follows the pointer");
            }
            other => panic!("{other:?}"),
        }
    }

    /// Markers are picked up and moved like any other mark, but they have no
    /// grips: a numbered series has to stay one size.
    #[test]
    fn a_marker_moves_but_does_not_resize() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Counter));
        e.on_press(Point::new(300, 260));
        e.on_release(Point::new(300, 260), false);

        e.on_press(Point::new(300, 260));
        assert!(e.is_moving_shape());
        e.on_move(Point::new(330, 290), false);
        e.on_release(Point::new(330, 290), false);
        match &e.doc.shapes()[0] {
            Shape::Counter { at, .. } => assert_eq!(*at, Pt::new(330.0, 290.0)),
            other => panic!("{other:?}"),
        }
        assert!(
            e.doc.shapes()[0].handles().is_empty(),
            "a marker must not offer grips to scale it"
        );
    }

    fn numbers(e: &Editor) -> Vec<u32> {
        e.doc
            .shapes()
            .iter()
            .filter_map(|s| match s {
                Shape::Counter { number, .. } => Some(*number),
                _ => None,
            })
            .collect()
    }

    /// Double-clicking a label re-opens it instead of finishing the capture,
    /// so a typo is a correction rather than undo-and-retype.
    #[test]
    fn double_clicking_a_label_edits_it() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Text));
        e.on_press(Point::new(300, 300));
        e.add_text(Pt::new(300.0, 300.0), "helo", (60.0, 24.0));

        // The double-click arrives as a press and then the double-click.
        e.on_press(Point::new(320, 310));
        let action = e.on_double_click(Point::new(320, 310));
        let EditAction::EditText { index, text, .. } = action else {
            panic!("expected an edit, got {action:?}");
        };
        assert_eq!(text, "helo");
        assert!(!e.is_dragging(), "the label must not follow the pointer");

        e.replace_text(index, "hello", (72.0, 24.0));
        match &e.doc.shapes()[0] {
            Shape::Text { text, at, .. } => {
                assert_eq!(text, "hello");
                assert_eq!(*at, Pt::new(300.0, 300.0), "it stays where it was");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(e.doc.shapes().len(), 1, "editing must not add a mark");

        // One undo puts the old wording back, and redo re-applies it.
        e.on_key(EditorKey::Undo);
        match &e.doc.shapes()[0] {
            Shape::Text { text, .. } => assert_eq!(text, "helo"),
            other => panic!("{other:?}"),
        }
        e.on_key(EditorKey::Redo);
        match &e.doc.shapes()[0] {
            Shape::Text { text, .. } => assert_eq!(text, "hello"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn blank_input_leaves_a_label_alone() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Text));
        e.add_text(Pt::new(300.0, 300.0), "keep me", (80.0, 24.0));
        assert_eq!(e.replace_text(0, "   ", (10.0, 24.0)), EditAction::Idle);
        match &e.doc.shapes()[0] {
            Shape::Text { text, .. } => assert_eq!(text, "keep me"),
            other => panic!("{other:?}"),
        }
    }

    /// A double-click that is not on a label still finishes the capture.
    #[test]
    fn double_clicking_empty_canvas_still_commits() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Text));
        e.add_text(Pt::new(300.0, 300.0), "hello", (60.0, 24.0));
        assert_eq!(
            e.on_double_click(Point::new(500, 450)),
            EditAction::Commit { save: false }
        );
    }

    #[test]
    fn pressing_empty_canvas_still_moves_the_selection() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(250, 250));
        e.on_release(Point::new(350, 320), false);
        e.apply(Item::Tool(Tool::Rect));

        let before = e.region;
        // The middle of the rectangle is see-through, so this is the crop.
        e.on_press(Point::new(300, 285));
        assert!(!e.is_moving_shape());
        e.on_move(Point::new(310, 295), false);
        e.on_release(Point::new(310, 295), false);
        assert_eq!(e.region, before.translate(10, 10));
        assert_eq!(e.doc.shapes().len(), 1);
    }

    /// A shape dragged at the edge stops there instead of leaving the picture
    /// — and undo still knows how far it actually went.
    #[test]
    fn a_dragged_annotation_stops_at_the_edge_of_the_crop() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(300, 300));
        e.on_release(Point::new(400, 400), false);
        let drawn = e.doc.shapes()[0].clone();
        e.apply(Item::Tool(Tool::Rect));

        e.on_press(Point::new(300, 320));
        e.on_move(Point::new(-4000, 320), false);
        e.on_release(Point::new(-4000, 320), false);

        let moved = e.doc.shapes()[0].bounds();
        assert!(
            moved.x >= e.region.x as f64 - 0.01,
            "the shape escaped the crop: {moved:?}"
        );
        assert_eq!(moved.width, drawn.bounds().width, "and it was not squashed");

        e.on_key(EditorKey::Undo);
        assert_eq!(e.doc.shapes()[0], drawn);
    }

    #[test]
    fn text_is_dragged_from_anywhere_in_it() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Text));
        e.on_press(Point::new(300, 300));
        e.add_text(Pt::new(300.0, 300.0), "hello", (80.0, 24.0));
        e.apply(Item::Tool(Tool::Text));

        e.on_press(Point::new(340, 310));
        assert!(e.is_moving_shape(), "the middle of a label is part of it");
        e.on_move(Point::new(345, 315), false);
        e.on_release(Point::new(345, 315), false);
        match &e.doc.shapes()[0] {
            Shape::Text { at, .. } => assert_eq!(*at, Pt::new(305.0, 305.0)),
            other => panic!("{other:?}"),
        }
    }

    /// Drawing a mark leaves it selected, so it can be adjusted immediately
    /// — that is the moment it usually needs adjusting.
    #[test]
    fn a_freshly_drawn_mark_shows_its_grips() {
        let mut e = editor();
        assert!(e.selected_shape().is_none());
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(250, 250));
        e.on_release(Point::new(350, 320), false);
        assert!(e.selected_shape().is_some());
        assert_eq!(e.selected_shape().unwrap().handles().len(), 8);

        // Grips are the mark's, so they go away with the selection.
        e.on_press(Point::new(500, 450));
        e.on_release(Point::new(500, 450), false);
        assert!(e.selected_shape().is_none());
    }

    /// The point of this change: after drawing, a grip changes the size and
    /// the proportions without any mode switch.
    #[test]
    fn dragging_a_grip_resizes_the_mark() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(250, 250));
        e.on_release(Point::new(350, 320), false);
        let drawn = e.doc.shapes()[0].clone();

        // The south-east grip sits exactly on the corner it was drawn to.
        assert_eq!(
            e.shape_handle_at(Point::new(350, 320)),
            Some(ShapeHandle::Grip(Handle::SouthEast))
        );
        e.on_press(Point::new(350, 320));
        assert!(e.is_reshaping());
        e.on_move(Point::new(450, 340), false);
        e.on_release(Point::new(450, 340), false);

        assert_eq!(e.doc.shapes().len(), 1, "resizing must not add a mark");
        let now = e.doc.shapes()[0].bounds();
        assert_eq!(now.width - drawn.bounds().width, 100.0);
        assert_eq!(now.height - drawn.bounds().height, 20.0);
        assert_eq!(now.x, drawn.bounds().x, "the far corner is the anchor");

        // And one undo restores the mark as it was drawn.
        e.on_key(EditorKey::Undo);
        assert_eq!(e.doc.shapes()[0], drawn);
    }

    /// A grip belongs to the mark, and beats the crop's own grip underneath
    /// it: the user just chose that mark.
    #[test]
    fn a_marks_grip_wins_over_the_crops_grip() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        // Drawn out to the crop's own south-east corner.
        e.on_press(Point::new(400, 400));
        e.on_release(Point::new(600, 500), false);
        assert_eq!(
            hit_handle(e.region, Point::new(600, 500)),
            Some(Handle::SouthEast)
        );

        let before = e.region;
        e.on_press(Point::new(600, 500));
        assert!(e.is_reshaping(), "the mark, not the crop");
        e.on_move(Point::new(560, 470), false);
        e.on_release(Point::new(560, 470), false);
        assert_eq!(e.region, before, "the crop was left alone");
    }

    /// A grip drag is clamped to the crop, like everything else the editor
    /// does: a mark cannot be stretched out of the picture.
    #[test]
    fn a_grip_cannot_pull_a_mark_out_of_the_crop() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(300, 300));
        e.on_release(Point::new(400, 400), false);

        e.on_press(Point::new(400, 400));
        e.on_move(Point::new(5000, 5000), false);
        e.on_release(Point::new(5000, 5000), false);
        // The mark's own edge stops on the crop's, exactly as it would have
        // if it had been drawn that far in the first place.
        let box_ = e.doc.shapes()[0].frame();
        assert_eq!(box_.x + box_.width, e.region.right() as f64, "{box_:?}");
        assert_eq!(box_.y + box_.height, e.region.bottom() as f64, "{box_:?}");
    }

    /// Undo that takes the selected mark away must take its grips with it.
    #[test]
    fn undoing_the_selected_mark_puts_its_grips_away() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(250, 250));
        e.on_release(Point::new(350, 320), false);
        assert!(e.selected_shape().is_some());
        e.on_key(EditorKey::Undo);
        assert!(e.doc.shapes().is_empty());
        assert!(e.selected_shape().is_none());
        assert!(e.shape_handle_at(Point::new(350, 320)).is_none());
    }

    #[test]
    fn the_text_tool_asks_for_a_field_instead_of_dragging() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Text));
        let action = e.on_press(Point::new(300, 320));
        assert_eq!(action, EditAction::RequestText(Pt::new(300.0, 320.0)));
        assert!(!e.is_dragging());

        assert_eq!(
            e.add_text(Pt::new(300.0, 320.0), "hello", (48.0, 24.0)),
            EditAction::Redraw
        );
        assert_eq!(e.doc.shapes().len(), 1);
        // An empty field must not leave an invisible shape behind.
        assert_eq!(
            e.add_text(Pt::new(0.0, 0.0), "  ", (12.0, 24.0)),
            EditAction::Idle
        );
        assert_eq!(e.doc.shapes().len(), 1);
    }

    #[test]
    fn presses_outside_the_crop_are_ignored() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        assert_eq!(e.on_press(Point::new(20, 20)), EditAction::Idle);
        assert!(!e.is_dragging());
    }

    #[test]
    fn toolbar_and_keys_agree_on_what_finishes_the_capture() {
        let mut e = editor();
        assert_eq!(e.apply(Item::Copy), EditAction::Commit { save: false });
        assert_eq!(e.apply(Item::Save), EditAction::Commit { save: true });
        assert_eq!(
            e.on_key(EditorKey::Enter),
            EditAction::Commit { save: false }
        );
        assert_eq!(e.on_key(EditorKey::Save), EditAction::Commit { save: true });
        assert_eq!(e.on_key(EditorKey::Escape), EditAction::Cancel);
        assert_eq!(
            e.on_double_click(Point::new(300, 300)),
            EditAction::Commit { save: false }
        );
        assert_eq!(e.on_double_click(Point::new(10, 10)), EditAction::Idle);
    }

    #[test]
    fn undo_reaches_the_document_from_both_the_toolbar_and_the_keyboard() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(250, 250));
        e.on_release(Point::new(400, 380), false);
        assert_eq!(e.doc.shapes().len(), 1);

        e.apply(Item::Undo);
        assert!(e.doc.is_empty());
        e.on_key(EditorKey::Redo);
        assert_eq!(e.doc.shapes().len(), 1);
        e.on_key(EditorKey::Undo);
        assert!(e.doc.is_empty());
    }

    #[test]
    fn style_choices_apply_to_the_next_shape_only() {
        let mut e = editor();
        e.apply(Item::Tool(Tool::Rect));
        e.on_press(Point::new(250, 250));
        e.on_release(Point::new(400, 380), false);

        e.apply(Item::Color(4));
        e.apply(Item::Weight(2));
        e.on_press(Point::new(260, 260));
        e.on_release(Point::new(410, 390), false);

        let styles: Vec<Style> = e
            .doc
            .shapes()
            .iter()
            .map(|s| match s {
                Shape::Rect { style, .. } => *style,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(styles[0], Style::default());
        assert_eq!(styles[1].color, PALETTE[4]);
        assert_eq!(styles[1].weight, 2);
    }

    /// The user's rule: rectangles, ellipses and arrows are adjustable after
    /// the fact; freehand marks are not.
    #[test]
    fn a_pen_stroke_cannot_be_picked_up() {
        let mut editor = Editor::new(Rect::new(0, 0, 400, 300), Rect::new(0, 0, 400, 300));
        editor.apply(Item::Tool(Tool::Pen));
        editor.on_press(Point::new(50, 50));
        editor.on_move(Point::new(150, 150), false);
        editor.on_release(Point::new(150, 150), false);
        assert_eq!(editor.doc.shapes().len(), 1, "the stroke was drawn");
        // Right on top of it.
        assert_eq!(editor.shape_at(Point::new(100, 100)), None);
    }

    #[test]
    fn a_mosaic_cannot_be_picked_up() {
        let mut editor = Editor::new(Rect::new(0, 0, 400, 300), Rect::new(0, 0, 400, 300));
        editor.apply(Item::Tool(Tool::Mosaic));
        editor.on_press(Point::new(50, 50));
        editor.on_move(Point::new(150, 150), false);
        editor.on_release(Point::new(150, 150), false);
        assert_eq!(editor.doc.shapes().len(), 1);
        assert_eq!(editor.shape_at(Point::new(100, 100)), None);
    }

    /// The one the first attempt missed: a mark is selected the instant it is
    /// drawn, so a freehand stroke came to rest already wearing grips. Testing
    /// it by clicking afterwards hid the bug, because the click cleared the
    /// selection before the screenshot was taken.
    #[test]
    fn a_freehand_mark_is_not_selected_when_it_is_drawn() {
        for tool in [Tool::Pen, Tool::Mosaic] {
            let mut editor = Editor::new(Rect::new(0, 0, 400, 300), Rect::new(0, 0, 400, 300));
            editor.apply(Item::Tool(tool));
            editor.on_press(Point::new(50, 50));
            editor.on_move(Point::new(150, 150), false);
            editor.on_release(Point::new(150, 150), false);
            assert_eq!(editor.doc.shapes().len(), 1, "{tool:?} drew nothing");
            assert!(
                editor.selected_shape().is_none(),
                "{tool:?} was left selected, so it has grips"
            );
        }
    }

    /// ... and even if something did select one, it must offer nothing to drag.
    #[test]
    fn a_freehand_mark_has_no_grips_at_all() {
        let stroke = Shape::Pen {
            points: vec![Pt::new(10.0, 10.0), Pt::new(90.0, 90.0)],
            style: Style::default(),
        };
        assert!(stroke.handles().is_empty());
        let mosaic = Shape::Mosaic {
            points: vec![Pt::new(10.0, 10.0), Pt::new(90.0, 90.0)],
            width: 16.0,
            block: 10.0,
        };
        assert!(mosaic.handles().is_empty());
    }

    /// A drawn rectangle *is* still selected straight away: that is the moment
    /// it most often needs nudging, and this must not have been broken above.
    #[test]
    fn a_rectangle_is_still_selected_when_it_is_drawn() {
        let mut editor = Editor::new(Rect::new(0, 0, 400, 300), Rect::new(0, 0, 400, 300));
        editor.apply(Item::Tool(Tool::Rect));
        editor.on_press(Point::new(50, 50));
        editor.on_move(Point::new(250, 200), false);
        editor.on_release(Point::new(250, 200), false);
        assert!(editor.selected_shape().is_some());
        assert_eq!(editor.selected_shape().unwrap().handles().len(), 8);
    }

    /// And the click goes through to something that *is* adjustable, rather
    /// than being swallowed by the stroke on top.
    #[test]
    fn a_click_on_a_stroke_reaches_the_rectangle_under_it() {
        let mut editor = Editor::new(Rect::new(0, 0, 400, 300), Rect::new(0, 0, 400, 300));
        editor.apply(Item::Tool(Tool::Rect));
        editor.on_press(Point::new(40, 40));
        editor.on_move(Point::new(200, 200), false);
        editor.on_release(Point::new(200, 200), false);
        editor.apply(Item::Tool(Tool::Pen));
        editor.on_press(Point::new(30, 40));
        editor.on_move(Point::new(210, 40), false);
        editor.on_release(Point::new(210, 40), false);
        // On the rectangle's top edge, where the pen stroke also runs.
        assert_eq!(editor.shape_at(Point::new(120, 40)), Some(0));
    }

    #[test]
    fn rectangles_ellipses_and_arrows_stay_adjustable() {
        for tool in [Tool::Rect, Tool::Ellipse, Tool::Arrow] {
            let mut editor = Editor::new(Rect::new(0, 0, 400, 300), Rect::new(0, 0, 400, 300));
            editor.apply(Item::Tool(tool));
            editor.on_press(Point::new(50, 50));
            editor.on_move(Point::new(250, 200), false);
            editor.on_release(Point::new(250, 200), false);
            let probe = match tool {
                // On the edge for a box, on the line for an arrow.
                Tool::Arrow => Point::new(150, 125),
                _ => Point::new(50, 125),
            };
            assert_eq!(editor.shape_at(probe), Some(0), "{tool:?} should be adjustable");
        }
    }
}
