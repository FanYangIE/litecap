//! Icons, drawn in code.
//!
//! Two kinds live here: the tray glyph, rasterised to pixels, and the toolbar
//! icons, which are vector paths in a unit box. Both are code rather than
//! image files so the repository carries no binary blobs and nothing needs a
//! resource pipeline — and, for the toolbar, so the shapes are data a second
//! platform can draw without reinventing them.
//!
//! # The unit box
//!
//! Toolbar icons are described in a 0..1 square with **y growing downward**,
//! matching LiteCap's desktop coordinates. A renderer maps that square onto the
//! button's inner rectangle; nothing here knows how large a button is.
//!
//! ## The original tray glyph
//!
//! LiteCap ships no image assets: the icon is a few dozen lines of pixel math, so
//! there is no resource compiler in the build, no binary blob in the repo, and
//! the icon can be regenerated at whatever size the shell asks for (which is
//! what a DPI change does).
//!
//! The glyph is a pair of crop marks — the gesture the product is about.

use crate::annotate::Tool;
use crate::image::Bgra8;
use crate::toolbar::Item;

/// The one description of the crop mark, as fractions of the square it is
/// drawn in. Both icons derive their geometry from these, so they cannot drift
/// apart again.
///
/// `ARM` stops well short of half the span on purpose. Let the arms reach the
/// midpoint of an edge and the four brackets close into a plain square — which
/// is exactly what the menu bar glyph did, silently, while the application
/// icon showed the mark it was supposed to.
const MARK_INSET: f64 = 0.145;
const MARK_ARM: f64 = 0.225;

/// Bar thickness, as a fraction of the square. The two icons differ here and
/// only here: the application tile is hundreds of pixels across, the menu bar
/// glyph is eighteen, and the fraction that reads at 512 is a hairline at 18.
const STROKE_ON_TILE: f64 = 0.082;
const STROKE_ALONE: f64 = 0.095;

/// The tile of the application icon, and the marks knocked out of it.
///
/// Brand green as a *field* rather than an accent, so it is the darker of the
/// two greens; the marks are off-white rather than near-black because black on
/// saturated green is the harshest pairing available and reads as a warning
/// label. RGB here — `Bgra8` wants the channels the other way round, which is
/// done at the point of writing a pixel.
const TILE_GREEN: [u8; 3] = [0x2E, 0x9E, 0x4A];
const MARK_ON_TILE: [u8; 3] = [0xF6, 0xFA, 0xF5];

/// The glyph's ink, for the two kinds of bar it can land on.
///
/// No single green survives both: the brand green disappears into a dark
/// Windows 11 taskbar, and the lighter one goes washy on a light one. macOS
/// never faces the question — it is handed a template image and tints the
/// glyph itself — so this is a Windows decision, made from the system theme.
///
/// The value here was `#4A9E2E` for three releases: the brand green's digits
/// written straight into a BGRA array without swapping them.
pub const TRAY_INK_ON_LIGHT: [u8; 3] = [0x2E, 0x9E, 0x4A];
pub const TRAY_INK_ON_DARK: [u8; 3] = [0x3F, 0xC5, 0x63];

/// Samples per pixel per axis. Enough that a 16-point icon has clean edges.
const SUPERSAMPLE: u32 = 3;

/// Four L-shaped brackets inside a square, as a coverage test.
struct Mark {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    arm: f64,
    stroke: f64,
}

impl Mark {
    /// The mark that belongs in the `span`-wide square at (`left`, `top`).
    fn in_square(left: f64, top: f64, span: f64, stroke: f64) -> Mark {
        let inset = span * MARK_INSET;
        Mark {
            left: left + inset,
            top: top + inset,
            right: left + span - inset,
            bottom: top + span - inset,
            arm: span * MARK_ARM,
            stroke: span * stroke,
        }
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        let bar =
            |x0: f64, y0: f64, w: f64, h: f64| x >= x0 && x <= x0 + w && y >= y0 && y <= y0 + h;
        let (l, t, r, b, a, k) = (
            self.left,
            self.top,
            self.right,
            self.bottom,
            self.arm,
            self.stroke,
        );
        bar(l, t, a, k)
            || bar(l, t, k, a)
            || bar(r - a, t, a, k)
            || bar(r - k, t, k, a)
            || bar(l, b - k, a, k)
            || bar(l, b - a, k, a)
            || bar(r - a, b - k, a, k)
            || bar(r - k, b - a, k, a)
    }
}

/// Render the menu bar / tray glyph at `size` x `size` pixels.
///
/// Fully transparent background: the shell composites it over the bar.
pub fn tray_icon(size: u32, ink: [u8; 3]) -> Bgra8 {
    let size = size.max(1);
    let n = size as f64;
    let mark = Mark::in_square(0.0, 0.0, n, STROKE_ALONE);
    let mut pixels = vec![0u8; (size as usize) * (size as usize) * 4];

    let step = 1.0 / SUPERSAMPLE as f64;
    let total = (SUPERSAMPLE * SUPERSAMPLE) as f64;
    for y in 0..size {
        for x in 0..size {
            let mut covered = 0u32;
            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let px = x as f64 + (sx as f64 + 0.5) * step;
                    let py = y as f64 + (sy as f64 + 0.5) * step;
                    if mark.contains(px, py) {
                        covered += 1;
                    }
                }
            }
            if covered == 0 {
                continue;
            }
            let o = ((y * size + x) * 4) as usize;
            pixels[o] = ink[2];
            pixels[o + 1] = ink[1];
            pixels[o + 2] = ink[0];
            pixels[o + 3] = ((covered as f64 / total) * 255.0).round() as u8;
        }
    }

    Bgra8::from_raw(size, size, pixels).expect("icon buffer is well formed")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read a pixel as RGB, undoing the BGRA storage order.
    fn rgb(icon: &Bgra8, x: u32, y: u32) -> [u8; 3] {
        let px = icon.pixel(x, y).unwrap();
        [px[2], px[1], px[0]]
    }

    /// The failure this whole module was rewritten for.
    ///
    /// Four corner brackets are crop marks. Arms long enough to meet at the
    /// midpoint of an edge are a square, and a square says nothing about
    /// screenshots. The menu bar glyph shipped as a square for three releases
    /// because nothing checked, so this checks both icons at once.
    #[test]
    fn both_marks_are_open_at_the_middle_of_every_edge() {
        for (name, icon, span) in [
            ("tray", tray_icon(64, TRAY_INK_ON_LIGHT), (0u32, 64u32)),
            // The application mark sits inside the tile, so sample within it.
            ("app", app_icon(256), (23u32, 233u32)),
        ] {
            let (lo, hi) = span;
            let mid = (lo + hi) / 2;
            // A little inside each edge, where the arms would be if they ran
            // the whole way. Transparent for the tray; tile-coloured, not
            // mark-coloured, for the application icon.
            let near = (hi - lo) / 12;
            for (x, y, edge) in [
                (mid, lo + near, "top"),
                (mid, hi - near, "bottom"),
                (lo + near, mid, "left"),
                (hi - near, mid, "right"),
            ] {
                let px = icon.pixel(x, y).unwrap();
                let inked = if name == "tray" {
                    px[3] > 40
                } else {
                    // Off-white marks on a green tile: high blue means mark.
                    px[0] > 0xC0
                };
                assert!(
                    !inked,
                    "{name}: the {edge} edge is filled at its midpoint — \
                     the brackets have closed into a square"
                );
            }
        }
    }

    /// One geometry, two icons. If someone edits the mark for one of them,
    /// the proportions stop matching and this fails.
    #[test]
    fn the_two_icons_share_the_marks_geometry() {
        let tray = Mark::in_square(0.0, 0.0, 100.0, STROKE_ALONE);
        let app = Mark::in_square(0.0, 0.0, 100.0, STROKE_ON_TILE);
        assert_eq!(tray.left, app.left);
        assert_eq!(tray.top, app.top);
        assert_eq!(tray.right, app.right);
        assert_eq!(tray.bottom, app.bottom);
        assert_eq!(tray.arm, app.arm);
        // The arms must not reach halfway along the span, in either icon.
        let half = (tray.right - tray.left) / 2.0;
        assert!(tray.arm < half * 0.8, "arms too long: {} vs {half}", tray.arm);
    }

    #[test]
    fn the_tray_glyph_has_ink_in_the_corners_and_none_in_the_middle() {
        let icon = tray_icon(32, TRAY_INK_ON_LIGHT);
        assert_eq!((icon.width(), icon.height()), (32, 32));
        assert_eq!(icon.pixel(16, 16).unwrap()[3], 0, "the centre must be clear");
        for (x, y) in [(6, 6), (25, 6), (6, 25), (25, 25)] {
            assert!(
                icon.pixel(x, y).unwrap()[3] > 200,
                "corner {x},{y} has no ink"
            );
            assert_eq!(rgb(&icon, x, y), TRAY_INK_ON_LIGHT, "corner {x},{y} is the wrong green");
        }
    }

    #[test]
    fn renders_at_every_shell_icon_size() {
        for size in [16, 20, 24, 32, 48, 64, 256] {
            let icon = tray_icon(size, TRAY_INK_ON_DARK);
            assert_eq!(icon.width(), size);
            let opaque = icon
                .as_bytes()
                .chunks_exact(4)
                .filter(|px| px[3] > 0x80)
                .count();
            assert!(opaque > 0, "size {size} produced an empty icon");
            // Crop marks are an outline: they must not fill the square.
            assert!(opaque < (size * size / 2) as usize, "size {size} too dense");
        }
    }

    #[test]
    fn the_app_icon_is_a_green_tile_with_the_marks_knocked_out() {
        let icon = app_icon(256);
        assert_eq!((icon.width(), icon.height()), (256, 256));

        // The corners are outside the tile, so they stay transparent.
        for (x, y) in [(1, 1), (254, 1), (1, 254), (254, 254)] {
            assert_eq!(icon.pixel(x, y).unwrap()[3], 0, "corner {x},{y} is not clear");
        }

        // The field is flat brand green, top and bottom alike: the gradient
        // this icon used to carry was dropped with the dark ground.
        for y in [40, 128, 215] {
            assert_eq!(rgb(&icon, 128, y), TILE_GREEN, "the tile is not flat at y={y}");
        }

        // And the marks are knocked out of it, in a sane amount.
        let pale = icon
            .as_bytes()
            .chunks_exact(4)
            .filter(|px| px[0] > 0xC0 && px[1] > 0xC0 && px[2] > 0xC0)
            .count();
        assert!(pale > 400, "the crop marks are missing ({pale} pixels)");
        assert!(pale < 256 * 256 / 4, "the marks swamp the icon ({pale})");
    }

    #[test]
    fn the_app_icon_renders_at_every_size_macos_asks_for() {
        for size in [16, 32, 64, 128, 256, 512, 1024] {
            let icon = app_icon(size);
            assert_eq!(icon.width(), size);
            let opaque = icon
                .as_bytes()
                .chunks_exact(4)
                .filter(|px| px[3] > 200)
                .count();
            let total = (size * size) as usize;
            assert!(opaque > total / 3, "size {size} is mostly empty");
            assert!(opaque < total, "size {size} has no transparent margin");
        }
    }

    #[test]
    fn tiny_sizes_do_not_panic() {
        let _ = tray_icon(0, TRAY_INK_ON_LIGHT);
        let _ = tray_icon(1, TRAY_INK_ON_DARK);
    }
}

// --- the application icon ---------------------------------------------------

/// How much of the square the rounded tile occupies. macOS icons sit inside a
/// margin; filling the canvas makes an app look oversized next to its
/// neighbours in the Dock and the Finder.
const TILE_INSET: f64 = 0.09;
/// Corner radius as a fraction of the tile, close to the system's squircle.
const CORNER: f64 = 0.2237;

/// Render the application icon at `size` x `size` pixels.
///
/// Generated rather than shipped as a file: there is then no binary blob in
/// the repository to review, the mark is the same geometry as the menu bar
/// glyph — literally, both go through [`Mark`] — and every size is rendered
/// rather than resampled from one master.
pub fn app_icon(size: u32) -> Bgra8 {
    let size = size.max(16);
    let n = size as f64;
    let mut pixels = vec![0u8; (size as usize) * (size as usize) * 4];

    let inset = n * TILE_INSET;
    let (left, top) = (inset, inset);
    let (right, bottom) = (n - inset, n - inset);
    let span = right - left;
    let radius = span * CORNER;
    let mark = Mark::in_square(left, top, span, STROKE_ON_TILE);

    let step = 1.0 / SUPERSAMPLE as f64;
    let total = (SUPERSAMPLE * SUPERSAMPLE) as f64;
    for y in 0..size {
        for x in 0..size {
            let mut inside = 0u32;
            let mut ink = 0u32;
            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let px = x as f64 + (sx as f64 + 0.5) * step;
                    let py = y as f64 + (sy as f64 + 0.5) * step;
                    if !in_rounded_rect(px, py, left, top, right, bottom, radius) {
                        continue;
                    }
                    inside += 1;
                    if mark.contains(px, py) {
                        ink += 1;
                    }
                }
            }
            if inside == 0 {
                continue;
            }

            let alpha = (inside as f64 / total).clamp(0.0, 1.0);
            let coverage = ink as f64 / inside as f64;
            let colour = blend(TILE_GREEN, MARK_ON_TILE, coverage);

            let o = ((y * size + x) * 4) as usize;
            // Premultiplied is not wanted here; the caller makes the icon.
            pixels[o] = colour[2];
            pixels[o + 1] = colour[1];
            pixels[o + 2] = colour[0];
            pixels[o + 3] = (alpha * 255.0).round() as u8;
        }
    }

    Bgra8::from_raw(size, size, pixels).expect("icon buffer is well formed")
}

fn blend(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f64 + (b[0] as f64 - a[0] as f64) * t).round() as u8,
        (a[1] as f64 + (b[1] as f64 - a[1] as f64) * t).round() as u8,
        (a[2] as f64 + (b[2] as f64 - a[2] as f64) * t).round() as u8,
    ]
}

#[allow(clippy::too_many_arguments)]
fn in_rounded_rect(
    x: f64,
    y: f64,
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    radius: f64,
) -> bool {
    if x < left || x > right || y < top || y > bottom {
        return false;
    }
    // Only the four corner squares need the distance test.
    let cx = if x < left + radius {
        left + radius
    } else if x > right - radius {
        right - radius
    } else {
        return true;
    };
    let cy = if y < top + radius {
        top + radius
    } else if y > bottom - radius {
        bottom - radius
    } else {
        return true;
    };
    (x - cx).hypot(y - cy) <= radius
}


// --- toolbar icons ----------------------------------------------------------

/// One element of an icon, in the unit box.
#[derive(Debug, Clone, PartialEq)]
pub enum Path {
    /// An open path, stroked.
    Stroke(Vec<[f64; 2]>),
    /// A closed path, filled.
    Fill(Vec<[f64; 2]>),
    /// A stroked rectangle: x, y, width, height.
    Rect([f64; 4]),
    /// A stroked ellipse in a bounding box.
    Ellipse([f64; 4]),
    /// A filled rectangle, for the mosaic's cells.
    Cell([f64; 4]),
    /// A character from the system font, centred.
    Glyph(char),
    /// A character from the system font, centred in a box of its own and
    /// sized to it.
    ///
    /// [`Path::Glyph`] fills the whole button, which is what the T wants. A
    /// digit inside a ring wants the opposite: the ring is the icon, and the
    /// digit has to stay clear of it at every size.
    GlyphBox(char, [f64; 4]),
}

/// Points along a circular arc, in the unit box.
///
/// Angles are degrees with 0 pointing right and increasing *clockwise on
/// screen*, because y grows downward here.
fn arc(cx: f64, cy: f64, r: f64, from: f64, to: f64) -> Vec<[f64; 2]> {
    let steps = 24;
    (0..=steps)
        .map(|i| {
            let deg = from + (to - from) * i as f64 / steps as f64;
            let rad = deg.to_radians();
            [cx + r * rad.cos(), cy + r * rad.sin()]
        })
        .collect()
}

/// An arrowhead: a filled triangle whose tip is at `tip`, pointing along
/// `(dx, dy)`, with the given length and half-width.
fn head(tip: [f64; 2], dx: f64, dy: f64, length: f64, half: f64) -> Vec<[f64; 2]> {
    let len = (dx * dx + dy * dy).sqrt().max(f64::EPSILON);
    let (ux, uy) = (dx / len, dy / len);
    let base = [tip[0] - ux * length, tip[1] - uy * length];
    vec![
        tip,
        [base[0] - uy * half, base[1] + ux * half],
        [base[0] + uy * half, base[1] - ux * half],
    ]
}

/// A filled circle, as a closed path of points.
///
/// [`Path::Ellipse`] is stroked, and a ring that small is a smudge; the share
/// glyph's nodes have to be solid to read as nodes.
fn disc(centre: [f64; 2], r: f64) -> Vec<[f64; 2]> {
    arc(centre[0], centre[1], r, 0.0, 360.0)
}

/// The icon for a toolbar button.
///
/// Colour and weight buttons return nothing: they are drawn from the value
/// they represent, not from a fixed shape.
pub fn toolbar_icon(item: Item) -> Vec<Path> {
    match item {
        // A plain cross, the same mark the pin's close button carries, so
        // "this throws it away" looks the same wherever it appears.
        Item::Cancel => vec![
            Path::Stroke(vec![[0.18, 0.18], [0.82, 0.82]]),
            Path::Stroke(vec![[0.18, 0.82], [0.82, 0.18]]),
        ],
        Item::Tool(Tool::Rect) => vec![Path::Rect([0.10, 0.16, 0.80, 0.68])],
        Item::Tool(Tool::Ellipse) => vec![Path::Ellipse([0.10, 0.16, 0.80, 0.68])],
        Item::Tool(Tool::Arrow) => {
            // A shaft with a solid head, so the button looks like what the
            // tool actually draws.
            let tip = [0.88, 0.12];
            let (dx, dy) = (1.0, -1.0);
            let shaft_end = [0.66, 0.34];
            vec![
                Path::Stroke(vec![[0.13, 0.87], shaft_end]),
                Path::Fill(head(tip, dx, dy, 0.30, 0.115)),
            ]
        }
        Item::Tool(Tool::Pen) => {
            // A pencil: a slanted body, a nib, and the line where they meet.
            // Recognisable at 27 points in a way a squiggle is not.
            vec![
                Path::Stroke(vec![
                    [0.13, 0.87],
                    [0.22, 0.61],
                    [0.69, 0.14],
                    [0.86, 0.31],
                    [0.39, 0.78],
                    [0.13, 0.87],
                ]),
                Path::Stroke(vec![[0.22, 0.61], [0.39, 0.78]]),
            ]
        }
        Item::Tool(Tool::Mosaic) => {
            // The checkerboard everyone uses for "pixelate".
            let mut cells = Vec::new();
            let step = 0.26;
            let origin = 0.11;
            for row in 0..3 {
                for col in 0..3 {
                    if (row + col) % 2 == 0 {
                        cells.push(Path::Cell([
                            origin + col as f64 * step,
                            origin + row as f64 * step,
                            step - 0.03,
                            step - 0.03,
                        ]));
                    }
                }
            }
            cells
        }
        Item::Tool(Tool::Text) => vec![Path::Glyph('T')],
        Item::Tool(Tool::Counter) => {
            // A ring with a 1 in it: what the tool puts on the picture, and
            // the same thing every other editor draws for this.
            vec![
                Path::Ellipse([0.09, 0.13, 0.82, 0.74]),
                Path::GlyphBox('1', [0.30, 0.28, 0.40, 0.44]),
            ]
        }
        Item::Beautify => {
            // A filled picture inset in an empty frame: the margin is the
            // whole feature, so the icon is mostly margin.
            vec![
                Path::Rect([0.08, 0.14, 0.84, 0.72]),
                Path::Cell([0.26, 0.32, 0.48, 0.36]),
            ]
        }
        Item::Undo => {
            // A three-quarter turn anticlockwise with a head on the leading
            // end, sized like the arrow tool's so the two read as the same
            // family. Two earlier attempts failed the same way: a short arc
            // with a small head on its endpoint merges into an anonymous hook
            // at 27 points. The arc has to be long enough to read as a turn,
            // and the head has to sit past the end of it rather than on it.
            let start = 200f64;
            let (cx, cy, r) = (0.52, 0.56, 0.32);
            let (sin, cos) = (start.to_radians().sin(), start.to_radians().cos());
            // Travelling backwards along the arc, which is what "undo" means.
            let (tx, ty) = (sin, -cos);
            let end = [cx + r * cos, cy + r * sin];
            // The head's *base* sits on the arc's end and the tip points past
            // it, so the two form one continuous stroke. Overlapping them --
            // tip on the endpoint, base back along the arc -- is what made the
            // second attempt look like a flag on a pole.
            let tip = [end[0] + tx * 0.30, end[1] + ty * 0.30];
            vec![
                Path::Stroke(arc(cx, cy, r, start, 420.0)),
                Path::Fill(head(tip, tx, ty, 0.30, 0.115)),
            ]
        }
        Item::Save => vec![
            // Download into a tray.
            Path::Stroke(vec![[0.50, 0.10], [0.50, 0.58]]),
            Path::Fill(head([0.50, 0.64], 0.0, 1.0, 0.22, 0.13)),
            Path::Stroke(vec![[0.14, 0.66], [0.14, 0.88], [0.86, 0.88], [0.86, 0.66]]),
        ],
        Item::Send => {
            // The share graph: one node passing to two others. The tray with
            // an arrow out of it that stood here reads as "export to a file"
            // -- it is Save with the arrow flipped -- and this button hands
            // the picture to another machine, which is what the three-node
            // mark means everywhere it appears.
            //
            // The connecting lines run node centre to node centre and the
            // discs are drawn over them. Same ink, so the overlap is
            // invisible and no trimming maths is needed.
            let source = [0.26, 0.50];
            let (upper, lower) = ([0.70, 0.24], [0.70, 0.76]);
            let radius = 0.13;
            vec![
                Path::Stroke(vec![source, upper]),
                Path::Stroke(vec![source, lower]),
                Path::Fill(disc(source, radius)),
                Path::Fill(disc(upper, radius)),
                Path::Fill(disc(lower, radius)),
            ]
        }
        Item::Copy => vec![Path::Stroke(vec![[0.14, 0.52], [0.39, 0.79], [0.87, 0.19]])],
        Item::Pin => {
            // A pushpin seen from the side, standing upright: a broad flat
            // head, a narrow neck, the cone that widens out to the shoulder,
            // and the needle below it.
            //
            // It was drawn on the diagonal for three releases -- a slab of a
            // head on a slanted shaft -- and what that reads as at 16 points
            // is a mallet. Upright, the silhouette is the one every other
            // application uses for "keep this on top", and the symmetry is
            // what keeps it from turning into a tool again.
            vec![
                Path::Fill(vec![
                    [0.30, 0.08],
                    [0.70, 0.08],
                    [0.70, 0.19],
                    [0.58, 0.19],
                    [0.58, 0.44],
                    [0.80, 0.60],
                    [0.80, 0.67],
                    [0.20, 0.67],
                    [0.20, 0.60],
                    [0.42, 0.44],
                    [0.42, 0.19],
                    [0.30, 0.19],
                ]),
                Path::Stroke(vec![[0.50, 0.67], [0.50, 0.90]]),
            ]
        }
        Item::Color(_) | Item::Weight(_) => Vec::new(),
    }
}

#[cfg(test)]
mod toolbar_icon_tests {
    use super::*;
    use crate::annotate::{PALETTE, WEIGHTS};

    /// Every button that is drawn from a shape.
    ///
    /// One list, because three hand-written copies of it is how `Item::Send`
    /// went uncovered: adding a button and forgetting one of them is silent.
    fn drawn_items() -> Vec<Item> {
        let mut items: Vec<Item> = Tool::ALL.iter().map(|t| Item::Tool(*t)).collect();
        items.push(Item::Cancel);
        items.extend([
            Item::Undo,
            Item::Beautify,
            Item::Pin,
            Item::Send,
            Item::Save,
            Item::Copy,
        ]);
        items
    }

    fn points(path: &Path) -> Vec<[f64; 2]> {
        match path {
            Path::Stroke(p) | Path::Fill(p) => p.clone(),
            Path::Rect(r) | Path::Ellipse(r) | Path::Cell(r) => {
                vec![[r[0], r[1]], [r[0] + r[2], r[1] + r[3]]]
            }
            // The box is the icon's footprint, so it gets checked for
            // staying inside the button like any other shape.
            Path::GlyphBox(_, r) => vec![[r[0], r[1]], [r[0] + r[2], r[1] + r[3]]],
            Path::Glyph(_) => Vec::new(),
        }
    }

    #[test]
    fn every_button_that_needs_an_icon_has_one() {
        for item in drawn_items() {
            assert!(!toolbar_icon(item).is_empty(), "{item:?} has no icon");
        }
    }

    #[test]
    fn colour_and_weight_are_drawn_from_their_value_not_a_shape() {
        assert!(toolbar_icon(Item::Color(0)).is_empty());
        assert!(toolbar_icon(Item::Weight(0)).is_empty());
        // ... and every one of them is a real index.
        assert!(PALETTE.len() >= 8 && WEIGHTS.len() == 3);
    }

    #[test]
    fn every_icon_stays_inside_the_unit_box() {
        for item in drawn_items() {
            for path in toolbar_icon(item) {
                for [x, y] in points(&path) {
                    assert!(x.is_finite() && y.is_finite(), "{item:?} has a bad point");
                    assert!(
                        (-0.001..=1.001).contains(&x) && (-0.001..=1.001).contains(&y),
                        "{item:?} draws outside its button at {x},{y}"
                    );
                }
            }
        }
    }

    #[test]
    fn strokes_and_fills_have_enough_points_to_draw() {
        for item in drawn_items() {
            for path in toolbar_icon(item) {
                match &path {
                    Path::Stroke(p) => assert!(p.len() >= 2, "{item:?} has a one-point stroke"),
                    Path::Fill(p) => assert!(p.len() >= 3, "{item:?} has a degenerate fill"),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn an_arrowhead_points_where_it_is_told() {
        // Pointing straight down: the tip is below the base corners.
        let tri = head([0.5, 0.9], 0.0, 1.0, 0.3, 0.1);
        assert_eq!(tri[0], [0.5, 0.9]);
        assert!(tri[1][1] < 0.9 && tri[2][1] < 0.9);
        assert!(
            (tri[1][0] - tri[2][0]).abs() > 0.15,
            "the head has no width"
        );
    }

    #[test]
    fn an_arc_starts_and_ends_where_it_is_told() {
        let a = arc(0.5, 0.5, 0.25, 180.0, 360.0);
        assert!((a[0][0] - 0.25).abs() < 1e-9 && (a[0][1] - 0.5).abs() < 1e-9);
        let last = a.last().unwrap();
        assert!((last[0] - 0.75).abs() < 1e-9 && (last[1] - 0.5).abs() < 1e-9);
        // Sweeping 180 -> 360 with y down passes over the top of the circle.
        assert!(a[a.len() / 2][1] < 0.5);
    }
}
