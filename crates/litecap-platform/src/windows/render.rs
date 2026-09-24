//! Drawing the editor: annotations, the crop frame, the toolbar.
//!
//! The counterpart of `macos/render.rs`, and deliberately the same shape — it
//! draws the same [`litecap_core`] types in the same order, so the two platforms
//! cannot drift into looking like different products. Every measurement comes
//! from the core layout functions; nothing here decides where anything goes.
//!
//! Coordinates arrive in desktop units and are drawn in *client* pixels of the
//! overlay window, which spans the whole virtual desktop — the difference is
//! the desktop's origin, applied once by [`Frame::to_client`].

use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, GdiFlush, SelectObject, SetStretchBltMode, StretchBlt,
    COLORONCOLOR, HDC, SRCCOPY,
};
use windows_sys::Win32::Graphics::GdiPlus::PointF;

use litecap_core::annotate::{
    self, Document, Pt, Rgba, Shape, ShapeHandle, Style, PALETTE, WEIGHTS,
};
use litecap_core::editor::{handles, Editor, SHAPE_GRIP};
use litecap_core::frame::Frame;
use litecap_core::geom::{Point, Rect, RectF};
use litecap_core::icon::{self, Path};
use litecap_core::image::Bgra8;
use litecap_core::loupe;
use litecap_core::toolbar::{weight_meaning, Item, Layout, WeightMeaning};

use super::gdiplus::Pen;
use super::gdiplus::{point, Brush, Canvas, Font};
use super::util::DibSection;

const BORDER: Rgba = Rgba::rgb(0x2E, 0x9E, 0x4A);
const HANDLE_FILL: Rgba = Rgba::rgb(0xFF, 0xFF, 0xFF);
const HANDLE_EDGE: Rgba = Rgba::rgb(0x21, 0x21, 0x21);
const TOOLBAR_BG: Rgba = Rgba::rgb(0x22, 0x22, 0x22);
const TOOLBAR_FG: Rgba = Rgba::rgb(0xE8, 0xE8, 0xE8);
const TOOLBAR_ACTIVE: Rgba = Rgba::rgb(0x1E, 0x88, 0xE5);
const TOOLBAR_DISABLED: Rgba = Rgba::rgb(0x6A, 0x6A, 0x6A);
/// Bright enough to read on the panel, dim enough not to compete with the
/// colour it is explaining.
const TOOLBAR_HINT: Rgba = Rgba::rgb(0x9A, 0x9A, 0x9A);
/// The magnifier's key hint, a step down from the readout above it.
const HINT_SIZE: f32 = 9.5;
/// The readout's own size, and how far each may shrink to fit the 128-unit
/// lens. "Shift+C" is wider than the "\u{21e7}C" macOS writes, and a four-digit
/// coordinate with a tick and a hex value does not fit at full size either;
/// past the floors the readout is left as it is and the hint is cut back to
/// its first clause.
const LABEL_SIZE: f32 = 12.0;
const LABEL_FLOOR: f32 = 9.5;
const HINT_FLOOR: f32 = 8.0;

/// The largest size at or below `size` that fits `room`, never below `floor`.
///
/// Proportional rather than a fixed step down: one step is a guess that holds
/// for one string in one language, and the strings here are translated.
fn fitted(size: f32, floor: f32, width: f32, room: f32) -> f32 {
    if width <= room || width <= 0.0 {
        return size;
    }
    (size * room / width).max(floor).min(size)
}

/// The toolbar's own surface, and the ink on it. Light, and matching the
/// macOS panel: the badges, the tooltip and the magnifier stay dark plates
/// read against the dimmed screen, but the toolbar is a panel the eye returns
/// to, and the two platforms are not allowed to disagree about how it looks.
const PANEL_BG: Rgba = Rgba::rgb(0xF4, 0xF4, 0xF7);
const PANEL_FG: Rgba = Rgba::rgb(0x2A, 0x2A, 0x2E);
const PANEL_DISABLED: Rgba = Rgba::rgb(0xAF, 0xAF, 0xB6);
const PANEL_LINE: Rgba = Rgba::rgb(0x8E, 0x8E, 0x96);
/// The tick next to Copy: the dark toolbar's bright green would disappear
/// against a pale panel.
const PANEL_DONE: Rgba = Rgba::rgb(0x2E, 0x9E, 0x4A);
/// The cross that throws the capture away -- red, because it sits beside the
/// green tick and colour is what tells the pair apart.
const PANEL_DISCARD: Rgba = Rgba::rgb(0xD9, 0x3B, 0x36);

/// Turns desktop units into client pixels for one overlay window.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Origin {
    pub(crate) desktop: Rect,
}

impl Origin {
    pub(crate) fn x(&self, x: f64) -> f32 {
        (x - self.desktop.x as f64) as f32
    }

    pub(crate) fn y(&self, y: f64) -> f32 {
        (y - self.desktop.y as f64) as f32
    }

    fn pt(&self, p: Pt) -> PointF {
        point(p.x - self.desktop.x as f64, p.y - self.desktop.y as f64)
    }

    fn rect(&self, r: RectF) -> (f32, f32, f32, f32) {
        (self.x(r.x), self.y(r.y), r.width as f32, r.height as f32)
    }
}

/// Draw every mark on the capture.
///
/// `hidden` is the label currently open in a text field, which the field draws
/// instead; `preview` is the shape being dragged out right now.
pub(crate) fn draw_document(
    canvas: &Canvas,
    origin: Origin,
    doc: &Document,
    preview: Option<&Shape>,
    region: Rect,
    hidden: Option<usize>,
) {
    canvas.clip(
        origin.x(region.x as f64) as i32,
        origin.y(region.y as f64) as i32,
        region.width,
        region.height,
    );
    for (index, shape) in doc.shapes().iter().enumerate() {
        if Some(index) == hidden {
            continue;
        }
        draw_shape(canvas, origin, shape);
    }
    if let Some(shape) = preview {
        draw_shape(canvas, origin, shape);
    }
    canvas.reset_clip();
}

fn draw_shape(canvas: &Canvas, origin: Origin, shape: &Shape) {
    match shape {
        Shape::Rect { a, b, style } => {
            if let Some(pen) = Pen::new(style.color, style.stroke_width() as f32) {
                let (x, y, w, h) = box_of(origin, *a, *b);
                canvas.rect(&pen, x, y, w, h);
            }
        }
        Shape::Ellipse { a, b, style } => {
            if let Some(pen) = Pen::new(style.color, style.stroke_width() as f32) {
                let (x, y, w, h) = box_of(origin, *a, *b);
                canvas.ellipse(&pen, x, y, w, h);
            }
        }
        Shape::Arrow {
            from,
            to,
            bend,
            style,
        } => draw_arrow(canvas, origin, *from, *to, *bend, *style),
        Shape::Pen { points, style } => {
            if let Some(pen) = Pen::new(style.color, style.stroke_width() as f32) {
                let path: Vec<PointF> = points.iter().map(|p| origin.pt(*p)).collect();
                canvas.line(&pen, &path);
            }
        }
        // The mosaic's pixels are blitted by the overlay before this runs;
        // there is nothing vector about them.
        Shape::Mosaic { .. } => {}
        Shape::Counter { at, number, style } => draw_counter(canvas, origin, *at, *number, *style),
        Shape::Text {
            at, text, style, ..
        } => {
            if let (Some(font), Some(brush)) = (
                Font::new("Segoe UI", style.font_size() as f32),
                Brush::new(style.color),
            ) {
                canvas.text(text, &font, &brush, origin.x(at.x), origin.y(at.y));
            }
        }
    }
}

/// A filled disc with its number in the middle -- the same construction as the
/// macOS side, down to the proportions, so a numbered series looks the same on
/// both platforms.
fn draw_counter(canvas: &Canvas, origin: Origin, at: Pt, number: u32, style: Style) {
    let diameter = style.counter_diameter();
    let r = diameter / 2.0;
    let Some(brush) = Brush::new(style.color) else {
        return;
    };
    canvas.fill_ellipse(
        &brush,
        origin.x(at.x - r),
        origin.y(at.y - r),
        diameter as f32,
        diameter as f32,
    );
    let label = number.to_string();
    let Some(font) = Font::new("Segoe UI", (diameter * 0.58) as f32) else {
        return;
    };
    let Some(ink) = Brush::new(style.color.contrasting()) else {
        return;
    };
    // Measured rather than offset by half the font size: GDI+ lays a string
    // out inside a box taller than the glyphs, and centring on the nominal
    // size puts the digit low in the disc.
    let (w, h) = canvas.measure(&label, &font);
    canvas.text(
        &label,
        &font,
        &ink,
        origin.x(at.x) - w / 2.0,
        origin.y(at.y) - h / 2.0,
    );
}

/// The shaft, then a filled head — the same construction as the macOS side, so
/// an arrow drawn on one platform looks like an arrow drawn on the other.
fn draw_arrow(canvas: &Canvas, origin: Origin, from: Pt, to: Pt, bend: Option<Pt>, style: Style) {
    let width = style.stroke_width();
    let path = annotate::arrow_path(from, to, bend);
    let length: f64 = path.windows(2).map(|p| p[0].distance_to(p[1])).sum();
    if length < 0.5 {
        return;
    }
    let head = (width * 3.2).min(length * 0.5);
    let half = head * 0.42;
    let shaft = annotate::trim_end(&path, head);
    // The head follows the end of the shaft, which on a bent arrow is the
    // tangent of the curve rather than the line between the two ends.
    let base = *shaft.last().unwrap_or(&from);
    let span = base.distance_to(to).max(f64::EPSILON);
    let (ux, uy) = ((to.x - base.x) / span, (to.y - base.y) / span);

    if let Some(pen) = Pen::new(style.color, width as f32) {
        let points: Vec<_> = shaft.iter().map(|p| origin.pt(*p)).collect();
        canvas.line(&pen, &points);
    }
    if let Some(brush) = Brush::new(style.color) {
        canvas.fill_polygon(
            &brush,
            &[
                origin.pt(to),
                origin.pt(Pt::new(base.x - uy * half, base.y + ux * half)),
                origin.pt(Pt::new(base.x + uy * half, base.y - ux * half)),
            ],
        );
    }
}

fn box_of(origin: Origin, a: Pt, b: Pt) -> (f32, f32, f32, f32) {
    let left = a.x.min(b.x);
    let top = a.y.min(b.y);
    (
        origin.x(left),
        origin.y(top),
        (a.x - b.x).abs() as f32,
        (a.y - b.y).abs() as f32,
    )
}

/// The crop's border and its eight round grips.
pub(crate) fn draw_crop_frame(canvas: &Canvas, origin: Origin, region: Rect) {
    if let Some(pen) = Pen::new(BORDER, 2.0) {
        canvas.rect(
            &pen,
            origin.x(region.x as f64),
            origin.y(region.y as f64),
            region.width as f32,
            region.height as f32,
        );
    }
    let (Some(fill), Some(edge)) = (Brush::new(HANDLE_FILL), Pen::new(BORDER, 1.5)) else {
        return;
    };
    for (_, grip) in handles(region) {
        let (x, y, w, h) = origin.rect(grip);
        canvas.fill_ellipse(&fill, x, y, w, h);
        canvas.ellipse(&edge, x + 0.75, y + 0.75, w - 1.5, h - 1.5);
    }
}

/// The selected mark's own grips: small squares, so they read as belonging to
/// the mark rather than to the crop.
pub(crate) fn draw_shape_handles(canvas: &Canvas, origin: Origin, shape: &Shape) {
    let (Some(fill), Some(edge)) = (Brush::new(HANDLE_FILL), Pen::new(HANDLE_EDGE, 1.0)) else {
        return;
    };
    for (_, at) in shape.handles() {
        let size = (SHAPE_GRIP * 2.0) as f32;
        let x = origin.x(at.x - SHAPE_GRIP);
        let y = origin.y(at.y - SHAPE_GRIP);
        canvas.fill_rect(&fill, x, y, size, size);
        canvas.rect(&edge, x + 0.5, y + 0.5, size - 1.0, size - 1.0);
    }
}

/// The two toolbar panels and every button on them.
pub(crate) fn draw_toolbar(
    canvas: &Canvas,
    origin: Origin,
    layout: &Layout,
    at: Point,
    editor: &Editor,
) {
    let ox = origin.x(at.x as f64);
    let oy = origin.y(at.y as f64);
    let panel = |rect: RectF| {
        if let Some(brush) = Brush::new(PANEL_BG) {
            canvas.fill_rect(
                &brush,
                ox + rect.x as f32,
                oy + rect.y as f32,
                rect.width as f32,
                rect.height as f32,
            );
        }
    };
    panel(layout.tools_panel);
    if let Some(options) = layout.options_panel {
        panel(options);
    }

    if let Some(pen) = Pen::new(PANEL_LINE, 1.0) {
        for separator in &layout.separators {
            canvas.line(
                &pen,
                &[
                    point(ox as f64 + separator.x, oy as f64 + separator.y),
                    point(
                        ox as f64 + separator.x,
                        oy as f64 + separator.y + separator.height,
                    ),
                ],
            );
        }
    }

    for button in &layout.buttons {
        let rect = RectF::new(
            ox as f64 + button.rect.x,
            oy as f64 + button.rect.y,
            button.rect.width,
            button.rect.height,
        );
        draw_button(canvas, rect, button.item, editor);
    }
}

fn draw_button(canvas: &Canvas, rect: RectF, item: Item, editor: &Editor) {
    let active = match item {
        Item::Tool(tool) => editor.tool == Some(tool),
        Item::Color(index) => editor.style.color == PALETTE[index.min(PALETTE.len() - 1)],
        Item::Weight(index) => editor.style.weight == index.min(WEIGHTS.len() - 1),
        // A toggle, so its own lit state is the only thing that says the
        // export will differ from what the overlay shows.
        Item::Beautify => editor.beautify,
        _ => false,
    };
    if active {
        if let Some(brush) = Brush::new(TOOLBAR_ACTIVE) {
            canvas.fill_rect(
                &brush,
                rect.x as f32 - 3.0,
                rect.y as f32 - 3.0,
                rect.width as f32 + 6.0,
                rect.height as f32 + 6.0,
            );
        }
    }

    match item {
        Item::Color(index) => {
            // A disc of the same size macOS draws, centred: filling the button
            // rect instead made an oval, because the swatch buttons are
            // narrower than they are tall.
            let colour = PALETTE[index.min(PALETTE.len() - 1)];
            let (cx, cy) = rect.centre();
            const DISC: f32 = 14.0;
            let (x, y) = (cx as f32 - DISC / 2.0, cy as f32 - DISC / 2.0);
            if let Some(brush) = Brush::new(colour) {
                canvas.fill_ellipse(&brush, x, y, DISC, DISC);
            }
            // Ringed for the reason the macOS renderer gives: on a pale panel
            // the white swatch would otherwise be an invisible hole, and
            // ringing only that one would make it look like the chosen one.
            if let Some(pen) = Pen::new(PANEL_LINE, 1.0) {
                canvas.ellipse(&pen, x, y, DISC, DISC);
            }
        }
        Item::Weight(index) => draw_weight(canvas, rect, index, active, editor),
        _ => draw_icon(canvas, rect, item, active, editor),
    }
}

/// A weight button shows what the weight *means* for the tool in hand: a dot
/// for a stroke, a block for the mosaic, a letter for text.
fn draw_weight(canvas: &Canvas, rect: RectF, index: usize, active: bool, editor: &Editor) {
    let meaning = editor
        .tool
        .map(weight_meaning)
        .unwrap_or(WeightMeaning::Stroke);
    let (cx, cy) = rect.centre();
    let scale = 0.4 + 0.3 * index as f64;
    // On the blue chip of a chosen button the panel's dark ink would be
    // unreadable, so the glyph flips to white there.
    let Some(brush) = Brush::new(if active { HANDLE_FILL } else { PANEL_FG }) else {
        return;
    };
    match meaning {
        // A disc that grows is already the right picture for both: how thick
        // the ink is, and how big the numbered marker is.
        WeightMeaning::Stroke | WeightMeaning::Counter => {
            let d = (rect.width * 0.55 * scale) as f32;
            canvas.fill_ellipse(&brush, cx as f32 - d / 2.0, cy as f32 - d / 2.0, d, d);
        }
        WeightMeaning::Mosaic => {
            let d = (rect.width * 0.62 * scale) as f32;
            canvas.fill_rect(&brush, cx as f32 - d / 2.0, cy as f32 - d / 2.0, d, d);
        }
        WeightMeaning::Text => {
            let size = (rect.height * (0.45 + 0.22 * index as f64)) as f32;
            if let Some(font) = Font::new("Segoe UI", size) {
                let (w, h) = canvas.measure("A", &font);
                canvas.text("A", &font, &brush, cx as f32 - w / 2.0, cy as f32 - h / 2.0);
            }
        }
    }
}

/// The vector icons, drawn from the same paths macOS uses.
fn draw_icon(canvas: &Canvas, rect: RectF, item: Item, active: bool, _editor: &Editor) {
    let paths = icon::toolbar_icon(item);
    let colour = match item {
        Item::Undo if !_editor.doc.can_undo() => PANEL_DISABLED,
        _ if active => HANDLE_FILL,
        Item::Copy => PANEL_DONE,
        Item::Cancel => PANEL_DISCARD,
        _ => PANEL_FG,
    };
    let (Some(pen), Some(brush)) = (
        Pen::new(colour, (rect.width * 0.075).max(1.4) as f32),
        Brush::new(colour),
    ) else {
        return;
    };

    let at = |p: [f64; 2]| point(rect.x + p[0] * rect.width, rect.y + p[1] * rect.height);
    let boxed = |b: [f64; 4]| {
        (
            (rect.x + b[0] * rect.width) as f32,
            (rect.y + b[1] * rect.height) as f32,
            (b[2] * rect.width) as f32,
            (b[3] * rect.height) as f32,
        )
    };

    for path in paths {
        match path {
            Path::Stroke(points) => {
                let line: Vec<PointF> = points.into_iter().map(at).collect();
                canvas.line(&pen, &line);
            }
            Path::Fill(points) => {
                let poly: Vec<PointF> = points.into_iter().map(at).collect();
                canvas.fill_polygon(&brush, &poly);
            }
            Path::Rect(b) => {
                let (x, y, w, h) = boxed(b);
                canvas.rect(&pen, x, y, w, h);
            }
            Path::Ellipse(b) => {
                let (x, y, w, h) = boxed(b);
                canvas.ellipse(&pen, x, y, w, h);
            }
            Path::Cell(b) => {
                let (x, y, w, h) = boxed(b);
                canvas.fill_rect(&brush, x, y, w, h);
            }
            Path::GlyphBox(c, b) => {
                let (x, y, w, h) = boxed(b);
                let size = (h * 0.78) as f32;
                if let Some(font) = Font::new("Segoe UI", size) {
                    let text = c.to_string();
                    let (tw, th) = canvas.measure(&text, &font);
                    canvas.text(
                        &text,
                        &font,
                        &brush,
                        x as f32 + (w as f32 - tw) / 2.0,
                        y as f32 + (h as f32 - th) / 2.0,
                    );
                }
            }
            Path::Glyph(c) => {
                let size = (rect.height * 0.78) as f32;
                if let Some(font) = Font::new("Segoe UI", size) {
                    let text = c.to_string();
                    let (w, h) = canvas.measure(&text, &font);
                    let (cx, cy) = rect.centre();
                    canvas.text(
                        &text,
                        &font,
                        &brush,
                        cx as f32 - w / 2.0,
                        cy as f32 - h / 2.0,
                    );
                }
            }
        }
    }
}

/// A rounded-looking label plate with text on it, for the badge and the hint.
pub(crate) fn draw_plate(canvas: &Canvas, x: f32, y: f32, text: &str, size: f32) -> (f32, f32) {
    let Some(font) = Font::new("Segoe UI", size) else {
        return (0.0, 0.0);
    };
    let (text_width, text_height) = canvas.measure(text, &font);
    let pad = 6.0;
    let (width, height) = (text_width + pad * 2.0, text_height + pad);
    if let Some(brush) = Brush::new(Rgba {
        r: 0x1A,
        g: 0x1A,
        b: 0x1A,
        a: 0xE0,
    }) {
        canvas.fill_rect(&brush, x, y, width, height);
    }
    if let Some(brush) = Brush::new(TOOLBAR_FG) {
        canvas.text(text, &font, &brush, x + pad, y + pad / 2.0);
    }
    (width, height)
}

/// Tooltip type size, matching the loupe readout rather than the badge:
/// a label that sits under the toolbar should not outweigh it.
const TOOLTIP_FONT: f32 = 12.0;

/// The label for the toolbar button the pointer is resting on.
///
/// `button` and `desktop` are in desktop units; `origin` is the window's own
/// top-left, since the canvas draws in window coordinates.
pub(crate) fn draw_tooltip(
    canvas: &Canvas,
    origin: Origin,
    text: &str,
    button: RectF,
    desktop: Rect,
) {
    let Some(font) = Font::new("Segoe UI", TOOLTIP_FONT) else {
        return;
    };
    let (tw, th) = canvas.measure(text, &font);
    let plate = litecap_core::toolbar::tooltip_rect(button, (tw as f64, th as f64), desktop);
    let pad = litecap_core::toolbar::TIP_PADDING as f32;
    let (x, y) = (origin.x(plate.x) as f32, origin.y(plate.y) as f32);

    if let Some(brush) = Brush::new(Rgba {
        r: 0x1A,
        g: 0x1A,
        b: 0x1A,
        a: 0xF0,
    }) {
        canvas.fill_rect(&brush, x, y, plate.width as f32, plate.height as f32);
    }
    if let Some(brush) = Brush::new(TOOLBAR_FG) {
        canvas.text(text, &font, &brush, x + pad, y + pad / 2.0);
    }
}

/// Where the marks' grips are, so the overlay can ask what is under a press
/// without duplicating the geometry.
pub(crate) fn shape_handle_positions(shape: &Shape) -> Vec<(ShapeHandle, Pt)> {
    shape.handles()
}

// --- The finished image ------------------------------------------------------

/// The magnifier that follows the pointer while a region is being framed.
///
/// Two drawing systems, on purpose. The zoomed pixels are a `StretchBlt` from
/// the frozen desktop, because GDI can copy a rectangle of pixels faster than
/// anything else here and this runs on every pointer move; everything drawn
/// over them is GDI+, because a crosshair and a label want anti-aliasing.
///
/// `source_dc` holds the captured desktop in client pixels; `hdc` is the back
/// buffer, and `canvas` must be the same DC wrapped for GDI+.
pub(crate) fn draw_loupe(
    hdc: HDC,
    source_dc: HDC,
    canvas: &Canvas,
    origin: Origin,
    cursor: Point,
    desktop: Rect,
    readout: loupe::Readout,
) {
    let frame = loupe::frame(cursor, desktop);
    let viewport = loupe::viewport(frame);
    let magnification = loupe::magnification() as f32;

    // The panel behind it, so the lens reads as an instrument rather than a
    // hole cut in the screenshot.
    if let Some(brush) = Brush::new(TOOLBAR_BG) {
        let (x, y, w, h) = origin.rect(RectF::new(
            frame.x as f64,
            frame.y as f64,
            frame.width as f64,
            frame.height as f64,
        ));
        canvas.fill_rect(&brush, x, y, w, h);
    }

    unsafe {
        // Nearest-neighbour. The default mode interpolates, and an interpolated
        // magnifier defeats the entire point of having one: the single pixel
        // under the pointer has to stay a hard-edged square.
        SetStretchBltMode(hdc, COLORONCOLOR);
        let half = loupe::SPAN / 2;
        StretchBlt(
            hdc,
            origin.x(viewport.x as f64) as i32,
            origin.y(viewport.y as f64) as i32,
            viewport.width,
            viewport.height,
            source_dc,
            origin.x((cursor.x - half) as f64) as i32,
            origin.y((cursor.y - half) as f64) as i32,
            loupe::SPAN,
            loupe::SPAN,
            SRCCOPY,
        );
    }

    let (vx, vy) = (origin.x(viewport.x as f64), origin.y(viewport.y as f64));
    let (cx, cy) = (
        vx + viewport.width as f32 / 2.0,
        vy + viewport.height as f32 / 2.0,
    );

    // Crosshair, then a box around the exact pixel the pointer is on.
    if let Some(pen) = Pen::new(BORDER, 1.0) {
        canvas.line(
            &pen,
            &[
                point(vx as f64, cy as f64),
                point((vx + viewport.width as f32) as f64, cy as f64),
            ],
        );
        canvas.line(
            &pen,
            &[
                point(cx as f64, vy as f64),
                point(cx as f64, (vy + viewport.height as f32) as f64),
            ],
        );
    }
    if let Some(pen) = Pen::new(BORDER, 1.5) {
        canvas.rect(
            &pen,
            cx - magnification / 2.0,
            cy - magnification / 2.0,
            magnification,
            magnification,
        );
    }
    if let Some(pen) = Pen::new(TOOLBAR_DISABLED, 1.0) {
        canvas.rect(&pen, vx, vy, viewport.width as f32, viewport.height as f32);
    }

    // Readout: where the pointer is, and the colour under it.
    let strip = loupe::readout(frame);
    let mut text_x = origin.x(strip.x as f64) + 8.0;
    let strip_y = origin.y(strip.y as f64);
    if let Some(bgra) = readout.sample {
        let swatch = Rgba::rgb(bgra[2], bgra[1], bgra[0]);
        if let Some(brush) = Brush::new(swatch) {
            canvas.fill_rect(&brush, text_x, strip_y + 7.0, 10.0, 10.0);
        }
        if let Some(pen) = Pen::new(TOOLBAR_DISABLED, 1.0) {
            canvas.rect(&pen, text_x, strip_y + 7.0, 10.0, 10.0);
        }
        text_x += 15.0;
    }
    // The readout has to fit inside the lens it belongs to: a four-digit
    // coordinate, a tick and a hex value together run past the panel at the
    // full size, and a colour value cut off at the edge is unreadable in the
    // one place it has to be read.
    let label = readout.label(cursor);
    let room = origin.x(strip.right() as f64) - text_x - 6.0;
    let size = Font::new("Segoe UI", LABEL_SIZE)
        .map(|font| fitted(LABEL_SIZE, LABEL_FLOOR, canvas.measure(&label, &font).0, room))
        .unwrap_or(LABEL_SIZE);
    if let (Some(font), Some(brush)) = (Font::new("Segoe UI", size), Brush::new(TOOLBAR_FG)) {
        canvas.text(&label, &font, &brush, text_x, strip_y + 4.0);
    }

    // The two colour keys, under the readout. Dim and small: it is a label on
    // an instrument, not something to read every time.
    let keys = loupe::hint(frame);
    let (full, short) = loupe::hint_labels("Shift+");
    let room = keys.width as f32 - 12.0;
    let size = Font::new("Segoe UI", HINT_SIZE)
        .map(|font| fitted(HINT_SIZE, HINT_FLOOR, canvas.measure(&full, &font).0, room))
        .unwrap_or(HINT_SIZE);
    if let (Some(font), Some(brush)) = (Font::new("Segoe UI", size), Brush::new(TOOLBAR_HINT)) {
        // Below the floor the sentence is dropped rather than shrunk further:
        // a hint too small to read is worse than a shorter one that can be.
        let text = if canvas.measure(&full, &font).0 <= room {
            full
        } else {
            short
        };
        canvas.text(
            &text,
            &font,
            &brush,
            origin.x(keys.x as f64) + 6.0,
            origin.y(keys.y as f64) - 1.0,
        );
    }
}

/// How much room a label needs, in desktop units.
///
/// Only the platform can measure a font, and the editor stores the answer so
/// the label can be hit-tested and dragged later. Measured with the same
/// family and size the label will be drawn with, or the box will not match
/// what appears.
pub(crate) fn measure_text(text: &str, style: Style) -> (f64, f64) {
    let fallback = (
        (text.chars().count() as f64 * style.font_size() * 0.6).max(style.font_size()),
        style.font_size() * 1.4,
    );
    unsafe {
        let hdc = CreateCompatibleDC(std::ptr::null_mut());
        if hdc.is_null() {
            return fallback;
        }
        let measured = Canvas::from_hdc(hdc).and_then(|canvas| {
            Font::new("Segoe UI", style.font_size() as f32).map(|font| canvas.measure(text, &font))
        });
        DeleteDC(hdc);
        match measured {
            Some((w, h)) if w > 0.0 && h > 0.0 => (w as f64, h as f64),
            _ => fallback,
        }
    }
}

/// Render the finished image: the crop, with every annotation baked in.
///
/// The counterpart of `macos/render.rs`'s `compose`, and the reason the editor
/// can produce a file at all. Everything above draws *previews* onto the
/// overlay's back buffer at screen scale; this draws the real thing at capture
/// scale, which on a 150% display is not the same number of pixels.
pub(crate) fn compose(frame: &Frame, doc: &Document, region: Rect) -> Option<Bgra8> {
    let scale = frame.output_scale_for(region) as f64 / 100.0;
    let mut crop = frame.crop(region)?;

    // The mosaic first: its pixels are not vector marks, and anything drawn
    // over them has to stay on top.
    apply_mosaics(&mut crop, doc, region, scale);

    unsafe {
        let hdc = CreateCompatibleDC(std::ptr::null_mut());
        if hdc.is_null() {
            return None;
        }
        let dib = match DibSection::from_image(hdc, &crop) {
            Ok(dib) => dib,
            Err(_) => {
                DeleteDC(hdc);
                return None;
            }
        };
        let previous = SelectObject(hdc, dib.bitmap as _);

        if let Some(canvas) = Canvas::from_hdc(hdc) {
            // One world transform instead of scaling every coordinate: pen
            // widths and glyph sizes have to scale too, and a call site cannot
            // reach those.
            canvas.scale(scale as f32);
            draw_document(&canvas, Origin { desktop: region }, doc, None, region, None);
            canvas.reset_transform();
        }
        // GDI+ buffers; the bits are not final until this returns.
        GdiFlush();

        let result = dib_to_bgra(&dib);
        SelectObject(hdc, previous);
        DeleteDC(hdc);
        result
    }
}

/// Bake every mosaic stroke into an image of the crop.
///
/// Pixels, not a clip region. The first version of this widened a GDI path and
/// blitted through it, which type-checks, compiles, and quietly does nothing on
/// a memory DC -- the strokes simply never appeared, on screen or in the file.
/// [`Bgra8::stamp_along`] does the same job where it can be tested.
///
/// `preview` is the stroke being dragged right now, which is not in the
/// document yet.
pub(crate) fn apply_mosaics(base: &mut Bgra8, doc: &Document, region: Rect, scale: f64) {
    apply_mosaics_with(base, doc.shapes().iter(), region, scale)
}

pub(crate) fn apply_mosaics_with<'a>(
    base: &mut Bgra8,
    shapes: impl Iterator<Item = &'a Shape>,
    region: Rect,
    scale: f64,
) {
    let mut pixelated: Vec<(u32, Bgra8)> = Vec::new();
    // Every pixelated copy comes from the untouched crop, so two overlapping
    // strokes cannot pixelate each other's output twice.
    let mut original: Option<Bgra8> = None;

    for shape in shapes {
        let Shape::Mosaic {
            points,
            width,
            block,
        } = shape
        else {
            continue;
        };
        if points.is_empty() {
            continue;
        }
        let source = original.get_or_insert_with(|| base.clone());
        let block_px = (block * scale).round().max(1.0) as u32;
        if !pixelated.iter().any(|(b, _)| *b == block_px) {
            pixelated.push((block_px, source.pixelated(block_px)));
        }
        let Some((_, pixels)) = pixelated.iter().find(|(b, _)| *b == block_px) else {
            continue;
        };
        let pts: Vec<(f64, f64)> = points
            .iter()
            .map(|p| {
                (
                    (p.x - region.x as f64) * scale,
                    (p.y - region.y as f64) * scale,
                )
            })
            .collect();
        base.stamp_along(pixels, &pts, width * scale);
    }
}

/// Copy a top-down 32bpp DIB back out into an owned image.
unsafe fn dib_to_bgra(dib: &DibSection) -> Option<Bgra8> {
    let len = (dib.width as usize)
        .checked_mul(dib.height as usize)?
        .checked_mul(4)?;
    let mut pixels = vec![0u8; len];
    std::ptr::copy_nonoverlapping(dib.bits as *const u8, pixels.as_mut_ptr(), len);
    let mut image = Bgra8::from_raw(dib.width, dib.height, pixels).ok()?;
    // GDI leaves the alpha byte of a DIB untouched, so what comes back can be
    // transparent everywhere despite looking right on screen. A screenshot has
    // no transparency to preserve.
    image.make_opaque();
    Some(image)
}
