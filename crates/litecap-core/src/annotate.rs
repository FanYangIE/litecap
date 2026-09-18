//! The annotation document: what the user has drawn on a capture.
//!
//! Everything here is geometry and data — no rendering, no OS calls.
//!
//! Two decisions shape the rest:
//!
//! * Shapes are stored in **desktop units** (points), not pixels. A 4-point
//!   arrow should be 4 points thick on a Retina display and on a 1x monitor
//!   alike; rasterising at the output density only at export time is what
//!   keeps annotations crisp instead of doubled.
//! * Shapes are stored in **absolute** desktop coordinates, not relative to
//!   the selection. The selection can still be resized after drawing, and
//!   absolute coordinates mean the annotations stay where the user put them on
//!   the *screen* rather than sliding around with the crop rectangle.

use crate::geom::{Handle, Rect, RectF};

/// A point on the virtual desktop, in desktop units, with sub-unit precision.
///
/// Separate from [`crate::geom::Point`] on purpose: selections snap to whole
/// units, but a freehand stroke sampled at integer coordinates looks like a
/// staircase.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
}

impl Pt {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn distance_to(self, other: Pt) -> f64 {
        ((self.x - other.x).powi(2) + (self.y - other.y).powi(2)).sqrt()
    }
}

/// Straight 8-bit colour. No colour management: annotations are drawn in the
/// same sRGB space the capture was converted to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 0xFF }
    }

    /// Black or white, whichever stays readable *on* this colour.
    ///
    /// A numbered marker paints its digit inside a filled disc, and the
    /// palette runs from near-black to white: one fixed ink colour would
    /// vanish at one end of it. Rec. 709 luma, which is close enough for a
    /// two-way choice and needs no colour management.
    pub fn contrasting(self) -> Rgba {
        let luma = 0.2126 * f64::from(self.r)
            + 0.7152 * f64::from(self.g)
            + 0.0722 * f64::from(self.b);
        if luma > 140.0 {
            Rgba::rgb(0x21, 0x21, 0x21)
        } else {
            Rgba::rgb(0xFF, 0xFF, 0xFF)
        }
    }
}

/// The colours offered in the toolbar.
///
/// Red first because it is what almost every annotation actually uses; the
/// rest are picked to stay legible on both light and dark screenshots.
pub const PALETTE: [Rgba; 8] = [
    Rgba::rgb(0xE5, 0x39, 0x35), // red
    Rgba::rgb(0xFB, 0x8C, 0x00), // orange
    Rgba::rgb(0xFD, 0xD8, 0x35), // yellow
    Rgba::rgb(0x43, 0xA0, 0x47), // green
    Rgba::rgb(0x1E, 0x88, 0xE5), // blue
    Rgba::rgb(0x8E, 0x24, 0xAA), // purple
    Rgba::rgb(0xFF, 0xFF, 0xFF), // white
    Rgba::rgb(0x21, 0x21, 0x21), // near-black
];

/// The three stroke weights, in desktop units.
pub const WEIGHTS: [f64; 3] = [2.0, 4.0, 7.0];

/// Text size for each stroke weight, in desktop units.
pub const FONT_SIZES: [f64; 3] = [14.0, 20.0, 28.0];

/// Mosaic block size for each stroke weight, in desktop units.
pub const MOSAIC_BLOCKS: [f64; 3] = [6.0, 10.0, 16.0];

/// Diameter of a numbered marker for each stroke weight, in desktop units.
///
/// Wider than the matching font size rather than derived from it: the digit
/// has to sit inside the disc with air around it, and a two-digit number has
/// to fit the same disc a one-digit number did — a marker that grows when the
/// count reaches ten would make a numbered series look ragged.
pub const COUNTER_SIZES: [f64; 3] = [24.0, 32.0, 44.0];

/// Which tool the next drag will use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Mosaic,
    Text,
    /// Numbered discs that count up on their own: 1, 2, 3 as they are placed.
    Counter,
}

impl Tool {
    /// The order they appear in the toolbar.
    pub const ALL: [Tool; 7] = [
        Tool::Rect,
        Tool::Ellipse,
        Tool::Arrow,
        Tool::Pen,
        Tool::Mosaic,
        Tool::Text,
        Tool::Counter,
    ];

    /// Tooltip / accessibility label.
    pub fn label(self) -> &'static str {
        match self {
            Tool::Rect => "Rectangle",
            Tool::Ellipse => "Ellipse",
            Tool::Arrow => "Arrow",
            Tool::Pen => "Pen",
            Tool::Mosaic => "Mosaic",
            Tool::Text => "Text",
            Tool::Counter => "Number",
        }
    }
}

/// Colour and weight shared by every new shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    pub color: Rgba,
    /// Index into [`WEIGHTS`], [`FONT_SIZES`] and [`MOSAIC_BLOCKS`].
    pub weight: usize,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            color: PALETTE[0],
            weight: 1,
        }
    }
}

impl Style {
    pub fn stroke_width(&self) -> f64 {
        WEIGHTS[self.weight.min(WEIGHTS.len() - 1)]
    }

    pub fn font_size(&self) -> f64 {
        FONT_SIZES[self.weight.min(FONT_SIZES.len() - 1)]
    }

    pub fn mosaic_block(&self) -> f64 {
        MOSAIC_BLOCKS[self.weight.min(MOSAIC_BLOCKS.len() - 1)]
    }

    pub fn counter_diameter(&self) -> f64 {
        COUNTER_SIZES[self.weight.min(COUNTER_SIZES.len() - 1)]
    }
}

/// The smallest a mark may be dragged down to, in desktop units. Small enough
/// to be deliberate, large enough to still be grabbable afterwards.
pub const MIN_SHAPE_SIZE: f64 = 8.0;

/// Something on a selected mark that can be dragged to reshape it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeHandle {
    /// One of the eight grips of the mark's box. Marks that are defined by a
    /// rectangle — and freehand strokes, which are scaled inside theirs.
    Grip(Handle),
    /// The tail of an arrow.
    Start,
    /// The head of an arrow.
    End,
    /// The middle of an arrow's shaft, which bends it.
    Bend,
}

/// The corner that makes `a`..`b` a square, on the side the pointer is on.
///
/// The larger of the two spans wins, so the shape follows the gesture rather
/// than collapsing to whichever axis moved less.
pub fn square_from(a: Pt, b: Pt) -> Pt {
    let side = (b.x - a.x).abs().max((b.y - a.y).abs());
    Pt::new(
        a.x + side * if b.x < a.x { -1.0 } else { 1.0 },
        a.y + side * if b.y < a.y { -1.0 } else { 1.0 },
    )
}

/// How many segments a bent shaft is drawn with.
///
/// Both platforms stroke the same polyline rather than each calling its own
/// curve primitive: an arrow drawn on one has to look like an arrow drawn on
/// the other, and at this many segments the difference from a true curve is
/// well under a pixel.
const CURVE_STEPS: usize = 32;

/// A point on the quadratic curve `p0`-`p1`-`p2` at `t`.
pub fn quad_point(p0: Pt, p1: Pt, p2: Pt, t: f64) -> Pt {
    let u = 1.0 - t;
    Pt::new(
        u * u * p0.x + 2.0 * u * t * p1.x + t * t * p2.x,
        u * u * p0.y + 2.0 * u * t * p1.y + t * t * p2.y,
    )
}

/// The polyline an arrow's shaft follows, straight or bent.
pub fn arrow_path(from: Pt, to: Pt, bend: Option<Pt>) -> Vec<Pt> {
    let Some(control) = bend else {
        return vec![from, to];
    };
    (0..=CURVE_STEPS)
        .map(|i| quad_point(from, control, to, i as f64 / CURVE_STEPS as f64))
        .collect()
}

/// Where the grip that bends a shaft sits: the middle of the curve.
///
/// Putting it *on* the shaft rather than out beside it as a control point is
/// what makes the gesture direct — the grip is the part of the arrow the
/// pointer drags, and it follows the pointer exactly.
pub fn arrow_midpoint(from: Pt, to: Pt, bend: Option<Pt>) -> Pt {
    match bend {
        Some(control) => quad_point(from, control, to, 0.5),
        None => Pt::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0),
    }
}

/// The control point that puts the middle of the curve exactly on `mid`.
///
/// At t = 0.5 a quadratic is `(p0 + 2*p1 + p2) / 4`, so the control point is
/// twice the midpoint less the average of the ends.
pub fn control_through(from: Pt, to: Pt, mid: Pt) -> Pt {
    Pt::new(
        2.0 * mid.x - (from.x + to.x) / 2.0,
        2.0 * mid.y - (from.y + to.y) / 2.0,
    )
}

/// The polyline with `distance` of its length removed from the end.
///
/// The head of an arrow is drawn as a solid triangle, and the shaft has to
/// stop where the head begins or the two overlap and thicken. On a bent shaft
/// that point is not on the straight line between the ends, so it is walked
/// back along the path itself.
pub fn trim_end(points: &[Pt], distance: f64) -> Vec<Pt> {
    if points.len() < 2 || distance <= 0.0 {
        return points.to_vec();
    }
    let mut left = distance;
    let mut out = points.to_vec();
    while out.len() >= 2 {
        let last = out[out.len() - 1];
        let previous = out[out.len() - 2];
        let segment = previous.distance_to(last);
        if segment >= left {
            let t = if segment <= f64::EPSILON {
                0.0
            } else {
                (segment - left) / segment
            };
            let end = Pt::new(
                previous.x + (last.x - previous.x) * t,
                previous.y + (last.y - previous.y) * t,
            );
            let n = out.len();
            out[n - 1] = end;
            return out;
        }
        left -= segment;
        out.pop();
    }
    out
}

/// `b` rotated onto the nearest multiple of 45 degrees about `a`, keeping the
/// distance the pointer travelled.
pub fn snap_to_45(a: Pt, b: Pt) -> Pt {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx.hypot(dy);
    if length < f64::EPSILON {
        return b;
    }
    let step = std::f64::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    Pt::new(a.x + length * angle.cos(), a.y + length * angle.sin())
}

/// One drawn thing.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Rect {
        a: Pt,
        b: Pt,
        style: Style,
    },
    Ellipse {
        a: Pt,
        b: Pt,
        style: Style,
    },
    Arrow {
        from: Pt,
        to: Pt,
        /// The quadratic control point that bends the shaft, if the user has
        /// dragged the middle grip. `None` is a straight arrow, which is what
        /// every arrow starts as.
        ///
        /// The *control* point is stored rather than the point on the curve
        /// the grip sits on, because that is what drawing needs; the grip
        /// converts between the two.
        bend: Option<Pt>,
        style: Style,
    },
    Pen {
        points: Vec<Pt>,
        style: Style,
    },
    /// A brush stroke that reveals a pre-pixelated copy of the image.
    Mosaic {
        points: Vec<Pt>,
        /// Brush diameter in desktop units.
        width: f64,
        /// Pixelation block size in desktop units.
        block: f64,
    },
    /// A filled disc with a number in it, for pointing at steps in order.
    ///
    /// `at` is the **centre**, not a corner: the disc is placed by pointing at
    /// where it should sit, and its size comes from the style rather than from
    /// a drag.
    Counter {
        at: Pt,
        number: u32,
        style: Style,
    },
    Text {
        at: Pt,
        text: String,
        /// Width and height as the platform laid the string out, in desktop
        /// units. Stored rather than re-derived because only the platform can
        /// measure a font, and moving or hit-testing the text needs a box.
        size: (f64, f64),
        style: Style,
    },
}

impl Shape {
    /// Start a shape for `tool` at `at`. Text is not included: it is placed by
    /// a click and filled in by a native text field, not by dragging.
    pub fn start(tool: Tool, at: Pt, style: Style) -> Option<Shape> {
        Some(match tool {
            Tool::Rect => Shape::Rect {
                a: at,
                b: at,
                style,
            },
            Tool::Ellipse => Shape::Ellipse {
                a: at,
                b: at,
                style,
            },
            Tool::Arrow => Shape::Arrow {
                from: at,
                to: at,
                bend: None,
                style,
            },
            Tool::Pen => Shape::Pen {
                points: vec![at],
                style,
            },
            Tool::Mosaic => Shape::Mosaic {
                points: vec![at],
                width: style.stroke_width() * 4.0,
                block: style.mosaic_block(),
            },
            // Numbered from the document, which is the only thing that knows
            // how many are already down. Placed as 0 and renumbered by the
            // editor the moment it is created.
            Tool::Counter => Shape::Counter {
                at,
                number: 0,
                style,
            },
            Tool::Text => return None,
        })
    }

    /// Extend the shape as the pointer moves.
    pub fn extend(&mut self, to: Pt) {
        self.extend_with(to, false)
    }

    /// Grow the shape towards `to`, optionally constrained.
    ///
    /// Constrained means whatever the shape's natural regular form is: a
    /// square, a circle, an arrow locked to the nearest 45 degrees. Freehand
    /// strokes get a straight segment from where they started, which is how
    /// a pen draws a ruled line without a separate line tool.
    ///
    /// The regular form is computed from the anchor every time rather than
    /// accumulated, so releasing the modifier mid-drag returns to exactly the
    /// free shape the pointer describes.
    pub fn extend_with(&mut self, to: Pt, constrain: bool) {
        match self {
            Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } => {
                *b = if constrain { square_from(*a, to) } else { to };
            }
            Shape::Arrow { from, to: end, .. } => {
                *end = if constrain { snap_to_45(*from, to) } else { to };
            }
            Shape::Pen { points, .. } | Shape::Mosaic { points, .. } => {
                if constrain {
                    // A ruled segment from the stroke's origin: keep the first
                    // point and replace the rest, so letting go of the
                    // modifier resumes freehand from the same place.
                    let origin = points.first().copied().unwrap_or(to);
                    points.truncate(1);
                    if points.is_empty() {
                        points.push(origin);
                    }
                    points.push(snap_to_45(origin, to));
                    return;
                }
                // Drop samples the renderer cannot tell apart; a stroke with
                // thousands of coincident points is slow and no smoother.
                if points.last().is_none_or(|last| last.distance_to(to) >= 1.0) {
                    points.push(to);
                }
            }
            // The disc has no second corner to drag towards, so the drag
            // moves it instead: press, slide it into place, let go.
            Shape::Counter { at, .. } => *at = to,
            Shape::Text { .. } => {}
        }
    }

    /// The rectangle the shape occupies, stroke width included.
    ///
    /// Used to keep a shape inside the crop while it is being dragged, so it
    /// is deliberately generous rather than exact: a bounding box that is a
    /// point too large stops a stroke a point early, which nobody notices,
    /// while one that is too small lets ink escape the picture.
    pub fn bounds(&self) -> RectF {
        let pad = self.hit_width() / 2.0;
        match self {
            Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } => span(&[*a, *b], pad),
            Shape::Arrow {
                from,
                to,
                bend,
                style,
            } => {
                // The head is wider than the line it sits on.
                span(
                    &arrow_path(*from, *to, *bend),
                    pad.max(style.stroke_width() * 2.5),
                )
            }
            Shape::Pen { points, .. } | Shape::Mosaic { points, .. } => span(points, pad),
            Shape::Counter { at, style, .. } => {
                let r = style.counter_diameter() / 2.0;
                RectF::new(at.x - r, at.y - r, r * 2.0, r * 2.0)
            }
            Shape::Text { at, size, .. } => RectF::new(at.x, at.y, size.0, size.1),
        }
    }

    /// The points that can be dragged to reshape this mark.
    ///
    /// Empty for text: a label's size is its font size, chosen before it is
    /// typed, and scaling glyphs by a drag would either blur them or quietly
    /// re-flow the line.
    /// Whether this mark can be picked up and reshaped after it is drawn.
    ///
    /// A pen stroke and a mosaic are freehand: each is a list of sample points
    /// the hand actually travelled, and dragging a grip does not adjust that,
    /// it distorts it. Worse, a mosaic that is scaled up no longer covers the
    /// pixels it was drawn to hide. Both are drawn where they are drawn; to
    /// change one, undo it.
    pub fn is_adjustable(&self) -> bool {
        !matches!(self, Shape::Pen { .. } | Shape::Mosaic { .. })
    }

    pub fn handles(&self) -> Vec<(ShapeHandle, Pt)> {
        // Belt and braces: nothing should be able to select a freehand mark,
        // but if anything ever does, it must not come with grips that reshape
        // it. The rule lives on the shape, not on the code paths that reach it.
        if !self.is_adjustable() {
            return Vec::new();
        }
        match self {
            Shape::Arrow {
                from, to, bend, ..
            } => {
                // The ends come first: on a short arrow all three grips are
                // close together, and hit-testing takes the first match.
                vec![
                    (ShapeHandle::Start, *from),
                    (ShapeHandle::End, *to),
                    (ShapeHandle::Bend, arrow_midpoint(*from, *to, *bend)),
                ]
            }
            // Both are sized by the style, not by a box: there is nothing to
            // drag an edge of. A disc scaled by a grip would also break the
            // one thing a numbered series has to do — look identical.
            Shape::Counter { .. } | Shape::Text { .. } => Vec::new(),
            _ => {
                let box_ = self.frame();
                let (l, t) = (box_.x, box_.y);
                let (r, b) = (box_.x + box_.width, box_.y + box_.height);
                let (cx, cy) = ((l + r) / 2.0, (t + b) / 2.0);
                vec![
                    (ShapeHandle::Grip(Handle::NorthWest), Pt::new(l, t)),
                    (ShapeHandle::Grip(Handle::North), Pt::new(cx, t)),
                    (ShapeHandle::Grip(Handle::NorthEast), Pt::new(r, t)),
                    (ShapeHandle::Grip(Handle::East), Pt::new(r, cy)),
                    (ShapeHandle::Grip(Handle::SouthEast), Pt::new(r, b)),
                    (ShapeHandle::Grip(Handle::South), Pt::new(cx, b)),
                    (ShapeHandle::Grip(Handle::SouthWest), Pt::new(l, b)),
                    (ShapeHandle::Grip(Handle::West), Pt::new(l, cy)),
                ]
            }
        }
    }

    /// The rectangle the mark is *defined* by, without the stroke padding
    /// [`Shape::bounds`] adds.
    ///
    /// This is what the grips sit on, so that dragging one puts the edge of
    /// the mark where the pointer is rather than half a stroke away. It is
    /// also the honest answer to "how big is this mark": [`Shape::bounds`]
    /// adds the stroke, which the crop clips anyway.
    pub fn frame(&self) -> RectF {
        match self {
            Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } => span(&[*a, *b], 0.0),
            Shape::Arrow {
                from, to, bend, ..
            } => span(&arrow_path(*from, *to, *bend), 0.0),
            Shape::Pen { points, .. } | Shape::Mosaic { points, .. } => span(points, 0.0),
            Shape::Counter { .. } => self.bounds(),
            Shape::Text { at, size, .. } => RectF::new(at.x, at.y, size.0, size.1),
        }
    }

    /// Reshape the mark by dragging `handle` to `to`.
    ///
    /// Box grips move the edges they own, exactly like the crop's; an arrow's
    /// grips move its two ends. A freehand stroke has no edges to move, so its
    /// points are scaled inside its box instead — which is what makes a
    /// squiggle stretch rather than deform.
    pub fn resized(&self, handle: ShapeHandle, to: Pt) -> Shape {
        let mut shape = self.clone();
        match (&mut shape, handle) {
            (Shape::Arrow { from, .. }, ShapeHandle::Start) => *from = to,
            (Shape::Arrow { to: end, .. }, ShapeHandle::End) => *end = to,
            (
                Shape::Arrow {
                    from,
                    to: end,
                    bend,
                    ..
                },
                ShapeHandle::Bend,
            ) => {
                // Dragging the middle grip back onto the straight line makes
                // the arrow straight again, rather than leaving a control
                // point that rounds to the same thing but is not it.
                let straight = Pt::new((from.x + end.x) / 2.0, (from.y + end.y) / 2.0);
                *bend = if straight.distance_to(to) < 1.0 {
                    None
                } else {
                    Some(control_through(*from, *end, to))
                };
            }
            (Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. }, ShapeHandle::Grip(grip)) => {
                let box_ = resize_box(span(&[*a, *b], 0.0), grip, to);
                *a = Pt::new(box_.x, box_.y);
                *b = Pt::new(box_.x + box_.width, box_.y + box_.height);
            }
            (Shape::Pen { points, .. } | Shape::Mosaic { points, .. }, ShapeHandle::Grip(grip)) => {
                let before = span(points, 0.0);
                let after = resize_box(before, grip, to);
                for p in points.iter_mut() {
                    *p = remap(*p, before, after);
                }
            }
            _ => {}
        }
        shape
    }

    /// How close the pointer has to be to count as "on" the shape.
    fn hit_width(&self) -> f64 {
        match self {
            Shape::Rect { style, .. }
            | Shape::Ellipse { style, .. }
            | Shape::Arrow { style, .. }
            | Shape::Pen { style, .. } => style.stroke_width(),
            Shape::Mosaic { width, .. } => *width,
            Shape::Counter { .. } | Shape::Text { .. } => 0.0,
        }
    }

    /// Whether `at` is on the shape, within `slack` extra units.
    ///
    /// Outlines are hit on their **stroke**, not their interior: an empty
    /// rectangle is see-through, and a user dragging inside one means the
    /// thing they can see through it, not the rectangle. Text and mosaic are
    /// the exceptions — they cover what is under them, so their whole area is
    /// theirs.
    pub fn hit_test(&self, at: Pt, slack: f64) -> bool {
        let tolerance = self.hit_width() / 2.0 + slack;
        match self {
            Shape::Rect { a, b, .. } => {
                let outer = span(&[*a, *b], tolerance);
                let inner = span(&[*a, *b], -tolerance);
                contains(outer, at) && !contains(inner, at)
            }
            Shape::Ellipse { a, b, .. } => {
                let (cx, cy) = ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                let (rx, ry) = ((a.x - b.x).abs() / 2.0, (a.y - b.y).abs() / 2.0);
                if rx <= 0.0 || ry <= 0.0 {
                    return false;
                }
                let (dx, dy) = (at.x - cx, at.y - cy);
                let distance = dx.hypot(dy);
                if distance <= f64::EPSILON {
                    return false;
                }
                // The ellipse's radius in the direction of the pointer.
                let (cos, sin) = (dx / distance, dy / distance);
                let radius = 1.0 / ((cos / rx).powi(2) + (sin / ry).powi(2)).sqrt();
                (distance - radius).abs() <= tolerance
            }
            Shape::Arrow {
                from, to, bend, ..
            } => arrow_path(*from, *to, *bend)
                .windows(2)
                .any(|pair| distance_to_segment(at, pair[0], pair[1]) <= tolerance),
            Shape::Pen { points, .. } | Shape::Mosaic { points, .. } => points
                .windows(2)
                .any(|pair| distance_to_segment(at, pair[0], pair[1]) <= tolerance),
            // Filled, so the whole disc is the mark -- not just its rim.
            Shape::Counter {
                at: centre, style, ..
            } => at.distance_to(*centre) <= style.counter_diameter() / 2.0 + slack,
            Shape::Text { .. } => contains(self.bounds().inset(-slack), at),
        }
    }

    /// Move every point of the shape by the same offset.
    pub fn translate(&mut self, dx: f64, dy: f64) {
        let shift = |p: &mut Pt| {
            p.x += dx;
            p.y += dy;
        };
        match self {
            Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } => {
                shift(a);
                shift(b);
            }
            Shape::Arrow {
                from, to, bend, ..
            } => {
                shift(from);
                shift(to);
                if let Some(control) = bend {
                    shift(control);
                }
            }
            Shape::Pen { points, .. } | Shape::Mosaic { points, .. } => {
                points.iter_mut().for_each(shift)
            }
            Shape::Counter { at, .. } | Shape::Text { at, .. } => shift(at),
        }
    }

    pub fn translated(&self, dx: f64, dy: f64) -> Shape {
        let mut moved = self.clone();
        moved.translate(dx, dy);
        moved
    }

    /// Whether the shape amounts to anything once the drag ends.
    ///
    /// A click that was not a drag must not leave an invisible zero-size
    /// rectangle in the document for the user to wonder about later.
    pub fn is_meaningful(&self) -> bool {
        const MIN_DRAG: f64 = 3.0;
        match self {
            Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } => {
                (a.x - b.x).abs() >= MIN_DRAG && (a.y - b.y).abs() >= MIN_DRAG
            }
            Shape::Arrow { from, to, .. } => from.distance_to(*to) >= MIN_DRAG,
            Shape::Pen { points, .. } | Shape::Mosaic { points, .. } => points.len() >= 2,
            // A click is the whole gesture: there is no drag to be too short.
            Shape::Counter { .. } => true,
            Shape::Text { text, .. } => !text.trim().is_empty(),
        }
    }
}

/// The bounding box of some points, grown by `pad` on every side.
fn span(points: &[Pt], pad: f64) -> RectF {
    let (mut left, mut top) = (f64::MAX, f64::MAX);
    let (mut right, mut bottom) = (f64::MIN, f64::MIN);
    for p in points {
        left = left.min(p.x);
        top = top.min(p.y);
        right = right.max(p.x);
        bottom = bottom.max(p.y);
    }
    if points.is_empty() {
        return RectF::new(0.0, 0.0, 0.0, 0.0);
    }
    RectF::new(
        left - pad,
        top - pad,
        (right - left + pad * 2.0).max(0.0),
        (bottom - top + pad * 2.0).max(0.0),
    )
}

/// Move the edges `grip` owns to `to`, normalised and never smaller than
/// [`MIN_SHAPE_SIZE`].
fn resize_box(box_: RectF, grip: Handle, to: Pt) -> RectF {
    let mut left = box_.x;
    let mut top = box_.y;
    let mut right = box_.x + box_.width;
    let mut bottom = box_.y + box_.height;

    if grip.moves_left() {
        left = to.x;
    }
    if grip.moves_right() {
        right = to.x;
    }
    if grip.moves_top() {
        top = to.y;
    }
    if grip.moves_bottom() {
        bottom = to.y;
    }
    if left > right {
        std::mem::swap(&mut left, &mut right);
    }
    if top > bottom {
        std::mem::swap(&mut top, &mut bottom);
    }

    RectF::new(
        left,
        top,
        (right - left).max(MIN_SHAPE_SIZE),
        (bottom - top).max(MIN_SHAPE_SIZE),
    )
}

/// Where `p` lands when the box `before` becomes the box `after`.
///
/// A degenerate side — a perfectly straight pen stroke has no height — is
/// carried along rather than scaled, because there is no ratio to scale by.
fn remap(p: Pt, before: RectF, after: RectF) -> Pt {
    let x = if before.width > f64::EPSILON {
        after.x + (p.x - before.x) * after.width / before.width
    } else {
        after.x + (p.x - before.x)
    };
    let y = if before.height > f64::EPSILON {
        after.y + (p.y - before.y) * after.height / before.height
    } else {
        after.y + (p.y - before.y)
    };
    Pt::new(x, y)
}

/// Inclusive on all four edges, unlike [`RectF::contains`]: a click exactly on
/// the right edge of a shape is on the shape.
fn contains(rect: RectF, at: Pt) -> bool {
    at.x >= rect.x && at.x <= rect.x + rect.width && at.y >= rect.y && at.y <= rect.y + rect.height
}

/// Distance from `p` to the segment `a`-`b`.
fn distance_to_segment(p: Pt, a: Pt, b: Pt) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length_squared = dx * dx + dy * dy;
    if length_squared <= f64::EPSILON {
        return p.distance_to(a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / length_squared).clamp(0.0, 1.0);
    p.distance_to(Pt::new(a.x + t * dx, a.y + t * dy))
}

/// One reversible change to the document.
///
/// Undo used to be "drop the last shape", which was right while drawing was
/// the only thing a user could do. Now that a shape can be dragged somewhere
/// else, undo has to be able to put it back — so the document keeps a log of
/// edits rather than a stack of shapes.
#[derive(Debug, Clone, PartialEq)]
enum Edit {
    /// A shape was appended. Once undone, the shape that was removed travels
    /// with the record, so redo can put the same shape back.
    Add(Option<Shape>),
    /// The shape at `index` was moved by this offset.
    Move { index: usize, dx: f64, dy: f64 },
    /// The shape at `index` was replaced; `previous` is what it was before,
    /// and undo swaps the two so redo can swap them back.
    Replace { index: usize, previous: Shape },
}

/// The shapes drawn on one capture, with undo and redo.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Document {
    shapes: Vec<Shape>,
    history: Vec<Edit>,
    undone: Vec<Edit>,
}

impl Document {
    pub fn shapes(&self) -> &[Shape] {
        &self.shapes
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// Add a shape. Anything previously undone is now unreachable, which is
    /// what every editor does and what users expect.
    pub fn push(&mut self, shape: Shape) {
        self.undone.clear();
        self.shapes.push(shape);
        self.history.push(Edit::Add(None));
    }

    /// The topmost shape `at` is on, if any.
    ///
    /// Last drawn wins, because that is the one on top and the one the user
    /// is looking at.
    /// The number the next marker should carry.
    ///
    /// One past the highest already down, rather than a running count: after
    /// deleting the marker in the middle of a series the next one placed
    /// continues the sequence instead of repeating a number that is still on
    /// screen. Undoing the last one does hand its number back, which is what
    /// undo is for.
    pub fn next_counter_number(&self) -> u32 {
        self.shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Counter { number, .. } => Some(*number),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1
    }

    pub fn hit_test(&self, at: Pt, slack: f64) -> Option<usize> {
        self.shapes
            .iter()
            .rposition(|shape| shape.hit_test(at, slack))
    }

    /// Replace one shape without touching the history.
    ///
    /// This is how a drag previews itself: every mouse move would otherwise
    /// leave an undo step, and undoing a drag one mouse sample at a time is
    /// not undo.
    pub fn set_shape(&mut self, index: usize, shape: Shape) {
        if let Some(slot) = self.shapes.get_mut(index) {
            *slot = shape;
        }
    }

    /// Replace a shape with an edited version of itself, undoably.
    ///
    /// Used when a label's text is changed: the mark keeps its place in the
    /// stack, so nothing that was drawn over it moves.
    pub fn replace_shape(&mut self, index: usize, shape: Shape) {
        let Some(slot) = self.shapes.get_mut(index) else {
            return;
        };
        if *slot == shape {
            return;
        }
        let previous = std::mem::replace(slot, shape);
        self.record_replace(index, previous);
    }

    /// Record a finished reshape, so one undo restores the mark as it was.
    ///
    /// `previous` is the mark before the drag began; the document already
    /// holds the new one, having previewed it through [`Document::set_shape`].
    pub fn record_replace(&mut self, index: usize, previous: Shape) {
        let Some(current) = self.shapes.get(index) else {
            return;
        };
        if *current == previous {
            return;
        }
        self.undone.clear();
        self.history.push(Edit::Replace { index, previous });
    }

    /// Record a finished drag, so one undo puts the shape back where it was.
    pub fn record_move(&mut self, index: usize, dx: f64, dy: f64) {
        if index >= self.shapes.len() || (dx == 0.0 && dy == 0.0) {
            return;
        }
        self.undone.clear();
        self.history.push(Edit::Move { index, dx, dy });
    }

    pub fn undo(&mut self) -> bool {
        let Some(edit) = self.history.pop() else {
            return false;
        };
        let undone = match edit {
            // Adds are undone newest first, so the shape being removed is
            // always the last one in the vector.
            Edit::Add(_) => Edit::Add(self.shapes.pop()),
            Edit::Move { index, dx, dy } => {
                if let Some(shape) = self.shapes.get_mut(index) {
                    shape.translate(-dx, -dy);
                }
                Edit::Move { index, dx, dy }
            }
            Edit::Replace { index, previous } => Edit::Replace {
                index,
                previous: self.swap(index, previous),
            },
        };
        self.undone.push(undone);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.undone.pop() else {
            return false;
        };
        let redone = match edit {
            Edit::Add(shape) => {
                if let Some(shape) = shape {
                    self.shapes.push(shape);
                }
                Edit::Add(None)
            }
            Edit::Move { index, dx, dy } => {
                if let Some(shape) = self.shapes.get_mut(index) {
                    shape.translate(dx, dy);
                }
                Edit::Move { index, dx, dy }
            }
            Edit::Replace { index, previous } => Edit::Replace {
                index,
                previous: self.swap(index, previous),
            },
        };
        self.history.push(redone);
        true
    }

    /// Put `shape` at `index` and hand back what was there.
    fn swap(&mut self, index: usize, shape: Shape) -> Shape {
        match self.shapes.get_mut(index) {
            Some(slot) => std::mem::replace(slot, shape),
            None => shape,
        }
    }

    /// True when any shape needs the pixelated copy of the image, so the
    /// renderer can skip building one for the common case.
    pub fn needs_mosaic(&self) -> bool {
        self.shapes
            .iter()
            .any(|s| matches!(s, Shape::Mosaic { .. }))
    }

    /// The largest mosaic block any stroke asks for, in desktop units.
    pub fn mosaic_block(&self) -> f64 {
        self.shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Mosaic { block, .. } => Some(*block),
                _ => None,
            })
            .fold(0.0, f64::max)
    }
}

/// Clamp a point to the selection, so a stroke cannot escape the image.
///
/// Both are absolute desktop coordinates.
pub fn clamp_to(region: Rect, p: Pt) -> Pt {
    Pt::new(
        p.x.clamp(region.x as f64, region.right() as f64),
        p.y.clamp(region.y as f64, region.bottom() as f64),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> Style {
        Style::default()
    }

    #[test]
    fn defaults_are_red_and_medium() {
        let s = Style::default();
        assert_eq!(s.color, PALETTE[0]);
        assert_eq!(s.stroke_width(), 4.0);
        assert_eq!(s.font_size(), 20.0);
    }

    #[test]
    fn an_out_of_range_weight_cannot_panic() {
        let s = Style {
            weight: 99,
            ..style()
        };
        assert_eq!(s.stroke_width(), *WEIGHTS.last().unwrap());
        assert_eq!(s.mosaic_block(), *MOSAIC_BLOCKS.last().unwrap());
    }

    #[test]
    fn dragging_extends_each_shape_in_its_own_way() {
        let mut rect = Shape::start(Tool::Rect, Pt::new(0.0, 0.0), style()).unwrap();
        rect.extend(Pt::new(30.0, 20.0));
        assert_eq!(
            rect,
            Shape::Rect {
                a: Pt::new(0.0, 0.0),
                b: Pt::new(30.0, 20.0),
                style: style()
            }
        );

        let mut arrow = Shape::start(Tool::Arrow, Pt::new(1.0, 1.0), style()).unwrap();
        arrow.extend(Pt::new(9.0, 9.0));
        match arrow {
            Shape::Arrow { from, to, .. } => {
                assert_eq!(from, Pt::new(1.0, 1.0));
                assert_eq!(to, Pt::new(9.0, 9.0));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_pen_stroke_drops_samples_too_close_to_matter() {
        let mut pen = Shape::start(Tool::Pen, Pt::new(0.0, 0.0), style()).unwrap();
        for _ in 0..50 {
            pen.extend(Pt::new(0.2, 0.2)); // all within one unit of the start
        }
        pen.extend(Pt::new(40.0, 0.0));
        match pen {
            Shape::Pen { points, .. } => assert_eq!(points.len(), 2),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn text_is_not_started_by_dragging() {
        assert!(Shape::start(Tool::Text, Pt::new(0.0, 0.0), style()).is_none());
    }

    #[test]
    fn a_click_without_a_drag_produces_nothing_meaningful() {
        let p = Pt::new(10.0, 10.0);
        for tool in [
            Tool::Rect,
            Tool::Ellipse,
            Tool::Arrow,
            Tool::Pen,
            Tool::Mosaic,
        ] {
            let shape = Shape::start(tool, p, style()).unwrap();
            assert!(!shape.is_meaningful(), "{tool:?} survived a bare click");
        }
        assert!(!Shape::Text {
            at: p,
            text: "   ".into(),
            size: (30.0, 20.0),
            style: style()
        }
        .is_meaningful());
    }

    fn rect(a: (f64, f64), b: (f64, f64)) -> Shape {
        Shape::Rect {
            a: Pt::new(a.0, a.1),
            b: Pt::new(b.0, b.1),
            style: style(),
        }
    }

    /// An empty rectangle is see-through: the pointer grabs its edge, and a
    /// press in the middle belongs to whatever is underneath.
    #[test]
    fn a_rectangle_is_grabbed_by_its_outline_not_its_middle() {
        let shape = rect((100.0, 100.0), (300.0, 200.0));
        assert!(shape.hit_test(Pt::new(100.0, 150.0), 0.0), "left edge");
        assert!(shape.hit_test(Pt::new(200.0, 200.0), 0.0), "bottom edge");
        assert!(shape.hit_test(Pt::new(300.0, 100.0), 0.0), "corner");
        assert!(!shape.hit_test(Pt::new(200.0, 150.0), 0.0), "middle");
        assert!(!shape.hit_test(Pt::new(340.0, 150.0), 0.0), "well outside");
        // Slack widens the target without swallowing the interior.
        assert!(shape.hit_test(Pt::new(96.0, 150.0), 5.0));
        assert!(!shape.hit_test(Pt::new(200.0, 150.0), 5.0));
    }

    #[test]
    fn an_ellipse_is_grabbed_on_its_curve() {
        let shape = Shape::Ellipse {
            a: Pt::new(0.0, 0.0),
            b: Pt::new(200.0, 100.0),
            style: style(),
        };
        assert!(shape.hit_test(Pt::new(100.0, 0.0), 0.0), "top of the curve");
        assert!(shape.hit_test(Pt::new(200.0, 50.0), 0.0), "right of it");
        assert!(!shape.hit_test(Pt::new(100.0, 50.0), 0.0), "centre");
        // The corner of the bounding box is outside the ellipse itself.
        assert!(!shape.hit_test(Pt::new(0.0, 0.0), 0.0));
    }

    #[test]
    fn a_pen_stroke_is_grabbed_anywhere_along_it() {
        let shape = Shape::Pen {
            points: vec![Pt::new(0.0, 0.0), Pt::new(100.0, 0.0), Pt::new(100.0, 80.0)],
            style: style(),
        };
        assert!(shape.hit_test(Pt::new(50.0, 0.0), 0.0));
        assert!(shape.hit_test(Pt::new(100.0, 40.0), 0.0));
        assert!(!shape.hit_test(Pt::new(50.0, 40.0), 0.0), "inside the bend");
    }

    /// Text covers what is under it, so all of it is a target — unlike the
    /// outline shapes.
    #[test]
    fn text_is_grabbed_anywhere_in_its_box() {
        let shape = Shape::Text {
            at: Pt::new(50.0, 60.0),
            text: "hello".into(),
            size: (80.0, 24.0),
            style: style(),
        };
        assert!(shape.hit_test(Pt::new(90.0, 70.0), 0.0), "middle");
        assert!(shape.hit_test(Pt::new(50.0, 60.0), 0.0), "top-left");
        assert!(!shape.hit_test(Pt::new(140.0, 70.0), 0.0), "past the end");
    }

    #[test]
    fn the_topmost_shape_wins_a_hit() {
        let mut doc = Document::default();
        doc.push(rect((0.0, 0.0), (100.0, 100.0)));
        doc.push(rect((0.0, 0.0), (100.0, 100.0)));
        assert_eq!(doc.hit_test(Pt::new(0.0, 50.0), 2.0), Some(1));
        assert_eq!(doc.hit_test(Pt::new(50.0, 50.0), 2.0), None);
    }

    #[test]
    fn translating_moves_every_kind_of_shape_rigidly() {
        let shapes = [
            rect((10.0, 10.0), (30.0, 40.0)),
            Shape::Arrow {
                bend: None,
                from: Pt::new(0.0, 0.0),
                to: Pt::new(10.0, 10.0),
                style: style(),
            },
            Shape::Pen {
                points: vec![Pt::new(1.0, 2.0), Pt::new(3.0, 4.0)],
                style: style(),
            },
            Shape::Mosaic {
                points: vec![Pt::new(1.0, 2.0), Pt::new(3.0, 4.0)],
                width: 8.0,
                block: 6.0,
            },
            Shape::Text {
                at: Pt::new(5.0, 6.0),
                text: "x".into(),
                size: (10.0, 12.0),
                style: style(),
            },
        ];
        for shape in shapes {
            let before = shape.bounds();
            let after = shape.translated(7.0, -3.0).bounds();
            assert_eq!(after.x, before.x + 7.0, "{shape:?}");
            assert_eq!(after.y, before.y - 3.0, "{shape:?}");
            // Rigid: the size is untouched.
            assert_eq!(after.width, before.width, "{shape:?}");
            assert_eq!(after.height, before.height, "{shape:?}");
        }
    }

    /// One undo has to put a dragged shape back, not delete the shape drawn
    /// before it.
    #[test]
    fn undo_reverses_a_move_and_leaves_the_shape_in_place() {
        let mut doc = Document::default();
        doc.push(rect((0.0, 0.0), (50.0, 50.0)));
        let original = doc.shapes()[0].clone();

        doc.set_shape(0, original.translated(20.0, 10.0));
        doc.record_move(0, 20.0, 10.0);
        assert_eq!(doc.shapes()[0], original.translated(20.0, 10.0));

        assert!(doc.undo());
        assert_eq!(doc.shapes().len(), 1, "undoing a move must not delete it");
        assert_eq!(doc.shapes()[0], original);

        assert!(doc.redo());
        assert_eq!(doc.shapes()[0], original.translated(20.0, 10.0));
    }

    /// A drag that went nowhere is not an edit, and must not eat an undo.
    #[test]
    fn a_move_of_nothing_is_not_recorded() {
        let mut doc = Document::default();
        doc.push(rect((0.0, 0.0), (50.0, 50.0)));
        doc.record_move(0, 0.0, 0.0);
        assert!(doc.undo());
        assert!(doc.shapes().is_empty(), "the undo should have been the add");
    }

    /// Dragging a corner changes the size *and* the proportions, which is
    /// what the grips are for.
    #[test]
    fn a_corner_grip_resizes_a_rectangle_freely() {
        let shape = rect((100.0, 100.0), (200.0, 200.0));
        let wider = shape.resized(ShapeHandle::Grip(Handle::SouthEast), Pt::new(400.0, 250.0));
        assert_eq!(wider.bounds().width - shape.bounds().width, 200.0);
        assert_eq!(wider.bounds().height - shape.bounds().height, 50.0);
        // The opposite corner is an anchor: it must not move.
        assert_eq!(wider.bounds().x, shape.bounds().x);
        assert_eq!(wider.bounds().y, shape.bounds().y);
    }

    #[test]
    fn an_edge_grip_changes_one_dimension_only() {
        let shape = rect((100.0, 100.0), (200.0, 200.0));
        let taller = shape.resized(ShapeHandle::Grip(Handle::South), Pt::new(999.0, 300.0));
        assert_eq!(taller.bounds().width, shape.bounds().width, "width held");
        assert_eq!(taller.bounds().height - shape.bounds().height, 100.0);
    }

    /// Dragging a grip past the opposite edge flips the mark rather than
    /// giving it a negative size.
    #[test]
    fn a_grip_dragged_through_the_shape_flips_it_and_keeps_a_minimum() {
        let shape = rect((100.0, 100.0), (200.0, 200.0));
        let flipped = shape.resized(ShapeHandle::Grip(Handle::East), Pt::new(40.0, 150.0));
        let box_ = flipped.bounds();
        assert!(box_.width >= MIN_SHAPE_SIZE, "{box_:?}");
        assert!(box_.height > 0.0);

        // Collapsed onto its own edge, it stays grabbable rather than
        // vanishing into nothing.
        let squashed = shape.resized(ShapeHandle::Grip(Handle::SouthEast), Pt::new(100.0, 100.0));
        assert_eq!(squashed.frame().width, MIN_SHAPE_SIZE);
        assert_eq!(squashed.frame().height, MIN_SHAPE_SIZE);
    }

    /// An arrow is reshaped by its two ends, and each end moves alone.
    #[test]
    fn an_arrow_is_reshaped_by_its_ends() {
        let shape = Shape::Arrow {
            bend: None,
            from: Pt::new(0.0, 0.0),
            to: Pt::new(100.0, 0.0),
            style: style(),
        };
        assert_eq!(shape.handles().len(), 3, "two ends and the bend");
        let moved = shape.resized(ShapeHandle::End, Pt::new(50.0, 80.0));
        match moved {
            Shape::Arrow { from, to, .. } => {
                assert_eq!(from, Pt::new(0.0, 0.0), "the tail stayed put");
                assert_eq!(to, Pt::new(50.0, 80.0));
            }
            other => panic!("{other:?}"),
        }
    }

    /// The middle grip is on the shaft and follows the pointer exactly, so a
    /// bent arrow passes through the place it was dragged to.
    #[test]
    fn dragging_an_arrows_middle_bends_it_through_that_point() {
        let straight = Shape::Arrow {
            from: Pt::new(0.0, 0.0),
            to: Pt::new(100.0, 0.0),
            bend: None,
            style: style(),
        };
        // The grip starts on the straight line between the ends.
        let middle = straight.handles()[2];
        assert_eq!(middle.0, ShapeHandle::Bend);
        assert_eq!(middle.1, Pt::new(50.0, 0.0));

        let bent = straight.resized(ShapeHandle::Bend, Pt::new(50.0, 40.0));
        let Shape::Arrow { bend: Some(_), .. } = bent else {
            panic!("expected a bent arrow, got {bent:?}");
        };
        let on_curve = bent.handles()[2].1;
        assert!(
            on_curve.distance_to(Pt::new(50.0, 40.0)) < 1e-9,
            "the curve must pass through the grip, got {on_curve:?}"
        );
        // Ends are untouched by the bend.
        match bent {
            Shape::Arrow { from, to, .. } => {
                assert_eq!(from, Pt::new(0.0, 0.0));
                assert_eq!(to, Pt::new(100.0, 0.0));
            }
            other => panic!("{other:?}"),
        }
    }

    /// Dragging the grip back onto the line straightens the arrow rather than
    /// leaving a control point that merely looks straight.
    #[test]
    fn a_bend_dragged_back_onto_the_line_is_removed() {
        let bent = Shape::Arrow {
            from: Pt::new(0.0, 0.0),
            to: Pt::new(100.0, 0.0),
            bend: Some(Pt::new(50.0, 80.0)),
            style: style(),
        };
        let straightened = bent.resized(ShapeHandle::Bend, Pt::new(50.0, 0.0));
        assert!(matches!(straightened, Shape::Arrow { bend: None, .. }));
    }

    /// A bent shaft is hit along the curve, not along the chord: the visible
    /// arrow is what the pointer has to be able to grab.
    #[test]
    fn a_bent_arrow_is_hit_on_its_curve() {
        let bent = Shape::Arrow {
            from: Pt::new(0.0, 0.0),
            to: Pt::new(100.0, 0.0),
            bend: Some(Pt::new(50.0, 80.0)),
            style: style(),
        };
        assert!(bent.hit_test(Pt::new(50.0, 40.0), 2.0), "on the curve");
        assert!(!bent.hit_test(Pt::new(50.0, 0.0), 2.0), "on the chord only");
        // The curve is inside the bounds, so a crop sized to the mark keeps it.
        let b = bent.bounds();
        assert!(b.height > 39.0, "bounds must follow the curve, got {b:?}");
    }

    /// A freehand stroke has no edges to move, so it is scaled inside its box
    /// — every point keeps its relative place, which is what makes it stretch
    /// instead of deform.
    #[test]
    fn a_pen_stroke_scales_inside_its_box() {
        let shape = Shape::Pen {
            points: vec![Pt::new(0.0, 0.0), Pt::new(50.0, 100.0), Pt::new(100.0, 0.0)],
            style: style(),
        };
        let stretched = shape.resized(ShapeHandle::Grip(Handle::SouthEast), Pt::new(200.0, 50.0));
        match stretched {
            Shape::Pen { points, .. } => {
                assert_eq!(points[0], Pt::new(0.0, 0.0));
                // Twice as wide, half as tall: the middle sample follows.
                assert_eq!(points[1], Pt::new(100.0, 50.0));
                assert_eq!(points[2], Pt::new(200.0, 0.0));
            }
            other => panic!("{other:?}"),
        }
    }

    /// A stroke drawn perfectly straight has a zero-height box; scaling it
    /// must not turn its coordinates into NaN.
    #[test]
    fn a_flat_stroke_survives_being_resized() {
        let shape = Shape::Pen {
            points: vec![Pt::new(0.0, 50.0), Pt::new(100.0, 50.0)],
            style: style(),
        };
        let resized = shape.resized(ShapeHandle::Grip(Handle::SouthEast), Pt::new(200.0, 90.0));
        match resized {
            Shape::Pen { points, .. } => {
                for p in points {
                    assert!(p.x.is_finite() && p.y.is_finite(), "{p:?}");
                }
            }
            other => panic!("{other:?}"),
        }
    }

    /// Text has no grips: its size is its font size.
    #[test]
    fn a_label_offers_no_grips() {
        let shape = Shape::Text {
            at: Pt::new(0.0, 0.0),
            text: "hello".into(),
            size: (80.0, 24.0),
            style: style(),
        };
        assert!(shape.handles().is_empty());
        assert_eq!(
            shape.resized(ShapeHandle::Grip(Handle::East), Pt::new(500.0, 0.0)),
            shape,
            "a stray drag must leave a label alone"
        );
    }

    #[test]
    fn undo_reverses_a_reshape() {
        let mut doc = Document::default();
        doc.push(rect((0.0, 0.0), (50.0, 50.0)));
        let original = doc.shapes()[0].clone();

        let bigger = original.resized(ShapeHandle::Grip(Handle::SouthEast), Pt::new(90.0, 70.0));
        doc.set_shape(0, bigger.clone());
        doc.record_replace(0, original.clone());
        assert_eq!(doc.shapes()[0], bigger);

        assert!(doc.undo());
        assert_eq!(doc.shapes()[0], original);
        assert_eq!(doc.shapes().len(), 1);
        assert!(doc.redo());
        assert_eq!(doc.shapes()[0], bigger);
    }

    #[test]
    fn undo_and_redo_walk_the_stack() {
        let mut doc = Document::default();
        assert!(!doc.can_undo() && !doc.can_redo());

        let a = Shape::Rect {
            a: Pt::new(0.0, 0.0),
            b: Pt::new(9.0, 9.0),
            style: style(),
        };
        let b = Shape::Arrow {
            bend: None,
            from: Pt::new(0.0, 0.0),
            to: Pt::new(9.0, 9.0),
            style: style(),
        };
        doc.push(a.clone());
        doc.push(b.clone());
        assert_eq!(doc.shapes(), &[a.clone(), b.clone()]);

        assert!(doc.undo());
        assert_eq!(doc.shapes(), std::slice::from_ref(&a));
        assert!(doc.can_redo());
        assert!(doc.redo());
        assert_eq!(doc.shapes(), &[a.clone(), b]);

        assert!(doc.undo() && doc.undo());
        assert!(!doc.undo(), "undo past the start must not panic");
    }

    #[test]
    fn drawing_after_an_undo_discards_the_redo_branch() {
        let mut doc = Document::default();
        let shape = |n: f64| Shape::Arrow {
            bend: None,
            from: Pt::new(n, n),
            to: Pt::new(n + 1.0, n),
            style: style(),
        };
        doc.push(shape(1.0));
        doc.undo();
        assert!(doc.can_redo());
        doc.push(shape(2.0));
        assert!(!doc.can_redo(), "the redo branch should be gone");
        assert_eq!(doc.shapes(), &[shape(2.0)]);
    }

    #[test]
    fn mosaic_reporting_lets_the_renderer_skip_the_expensive_copy() {
        let mut doc = Document::default();
        doc.push(Shape::Rect {
            a: Pt::new(0.0, 0.0),
            b: Pt::new(1.0, 1.0),
            style: style(),
        });
        assert!(!doc.needs_mosaic());

        doc.push(Shape::Mosaic {
            points: vec![Pt::new(0.0, 0.0), Pt::new(5.0, 5.0)],
            width: 20.0,
            block: 10.0,
        });
        assert!(doc.needs_mosaic());
        assert_eq!(doc.mosaic_block(), 10.0);
    }

    #[test]
    fn strokes_are_clamped_inside_the_selection() {
        let region = Rect::new(100, 100, 300, 200);
        // Absolute coordinates, so the clamp is to the selection's own edges.
        assert_eq!(
            clamp_to(region, Pt::new(-40.0, 5000.0)),
            Pt::new(100.0, 300.0)
        );
        assert_eq!(
            clamp_to(region, Pt::new(150.0, 120.0)),
            Pt::new(150.0, 120.0)
        );
        // A selection on a monitor left of the primary has negative x.
        let left = Rect::new(-800, 0, 400, 300);
        assert_eq!(clamp_to(left, Pt::new(-900.0, 50.0)), Pt::new(-800.0, 50.0));
    }

    #[test]
    fn the_palette_has_no_duplicates() {
        for (i, a) in PALETTE.iter().enumerate() {
            for b in &PALETTE[i + 1..] {
                assert_ne!(a, b, "duplicate colour in the palette");
            }
        }
    }
}

#[cfg(test)]
mod constrain_tests {
    use super::*;

    fn style() -> Style {
        Style::default()
    }

    #[test]
    fn a_constrained_rectangle_is_a_square_on_the_side_the_pointer_is_on() {
        let a = Pt::new(100.0, 100.0);
        for (to, expect) in [
            // The longer span wins, so the shape follows the gesture.
            (Pt::new(180.0, 130.0), Pt::new(180.0, 180.0)),
            (Pt::new(130.0, 180.0), Pt::new(180.0, 180.0)),
            // ... in every quadrant.
            (Pt::new(20.0, 70.0), Pt::new(20.0, 20.0)),
            (Pt::new(170.0, 40.0), Pt::new(170.0, 30.0)),
        ] {
            let got = square_from(a, to);
            assert_eq!(got, expect, "square_from({a:?}, {to:?})");
            let (w, h) = ((got.x - a.x).abs(), (got.y - a.y).abs());
            assert!((w - h).abs() < 1e-9, "not square: {w} x {h}");
        }
    }

    #[test]
    fn a_constrained_arrow_locks_to_45_degrees_without_changing_length() {
        let a = Pt::new(0.0, 0.0);
        for (to, expect) in [
            (Pt::new(100.0, 8.0), (100.0, 0.0)),      // nearly horizontal
            (Pt::new(8.0, 100.0), (0.0, 100.0)),      // nearly vertical
            (Pt::new(100.0, 90.0), (95.0, 95.0)),     // nearly diagonal
            (Pt::new(-100.0, 5.0), (-100.0, 0.0)),    // leftwards
        ] {
            let got = snap_to_45(a, to);
            let length_before = (to.x * to.x + to.y * to.y).sqrt();
            let length_after = (got.x * got.x + got.y * got.y).sqrt();
            assert!(
                (length_before - length_after).abs() < 1e-9,
                "length changed: {length_before} -> {length_after}"
            );
            assert!(
                (got.x - expect.0).abs() < 0.6 && (got.y - expect.1).abs() < 0.6,
                "snap_to_45({to:?}) = {got:?}, wanted about {expect:?}"
            );
            // On an axis or on a diagonal, never anything between.
            let (dx, dy) = (got.x.abs(), got.y.abs());
            let axis = dx < 1e-9 || dy < 1e-9;
            assert!(axis || (dx - dy).abs() < 1e-9, "off the 45s: {got:?}");
        }
    }

    #[test]
    fn a_zero_length_arrow_is_left_alone_rather_than_dividing_by_zero() {
        let a = Pt::new(50.0, 50.0);
        assert_eq!(snap_to_45(a, a), a);
    }

    #[test]
    fn releasing_the_modifier_returns_to_the_free_shape() {
        // The regular form is derived from the anchor every time, never
        // accumulated, so a constrained stretch leaves no trace behind.
        let mut shape = Shape::Rect {
            a: Pt::new(10.0, 10.0),
            b: Pt::new(10.0, 10.0),
            style: style(),
        };
        shape.extend_with(Pt::new(90.0, 40.0), true);
        shape.extend_with(Pt::new(90.0, 40.0), false);
        match shape {
            Shape::Rect { b, .. } => assert_eq!(b, Pt::new(90.0, 40.0)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_constrained_pen_stroke_is_one_straight_segment_from_where_it_started() {
        let mut shape = Shape::Pen {
            points: vec![Pt::new(0.0, 0.0)],
            style: style(),
        };
        for x in 1..40 {
            shape.extend_with(Pt::new(x as f64 * 3.0, 5.0), false);
        }
        let freehand = match &shape {
            Shape::Pen { points, .. } => points.len(),
            _ => 0,
        };
        assert!(freehand > 10, "freehand collected {freehand} points");

        shape.extend_with(Pt::new(120.0, 4.0), true);
        match &shape {
            Shape::Pen { points, .. } => {
                assert_eq!(points.len(), 2, "a ruled line is two points");
                assert_eq!(points[0], Pt::new(0.0, 0.0), "it starts where the stroke did");
                assert!(points[1].y.abs() < 1e-9, "and it is ruled: {:?}", points[1]);
            }
            other => panic!("{other:?}"),
        }
    }
}
