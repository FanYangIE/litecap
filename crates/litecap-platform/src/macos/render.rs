//! Drawing the overlay and the finished image.
//!
//! One module draws both, on purpose. The preview the user annotates and the
//! PNG that lands on the clipboard go through the same functions with a
//! different transform, so "what you saw" and "what you got" cannot drift
//! apart — which is the failure mode every annotation tool eventually has.
//!
//! # Coordinates
//!
//! Everything below [`apply_desktop_transform`] is drawn in **desktop units**,
//! the same space `litecap-core` stores shapes in. The transform folds in the
//! y-flip (AppKit's y grows upward, LiteCap's grows downward) and, for export,
//! the pixel density. Only images and text carry an inherent "up" of their
//! own, so those go through [`flipped`], which undoes the flip locally.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSGraphicsContext,
    NSStringDrawing,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGImage, CGInterpolationQuality, CGLineCap, CGLineJoin};
use objc2_foundation::{NSDictionary, NSString};

use litecap_core::annotate::{self, Document, Pt, Rgba, Shape, Style};
use litecap_core::editor::{handles, Editor, SHAPE_GRIP};
use litecap_core::frame::Frame;
use litecap_core::geom::Point;
use litecap_core::geom::Rect;
use litecap_core::icon;
use litecap_core::image::Bgra8;
use litecap_core::loupe;
use litecap_core::toolbar::{weight_meaning, Button, Item, Layout, RectF, WeightMeaning};

use super::cg::bgra_to_cgimage;

/// The wash drawn over everything outside the selection.
pub(crate) const SHADE: Rgba = Rgba::rgb(0, 0, 0);

/// Pixelated copies of the crop, one per mosaic block size in use.
///
/// Keyed by block size in desktop units, so two strokes drawn at different
/// weights keep the granularity they were drawn with instead of the last one
/// winning. There are only three weights, so this never grows past three
/// entries.
pub(crate) struct MosaicCache {
    pub(crate) region: Rect,
    images: Vec<(u32, CFRetained<CGImage>)>,
}

impl MosaicCache {
    pub(crate) fn new(region: Rect) -> Self {
        Self {
            region,
            images: Vec::new(),
        }
    }

    pub(crate) fn contains(&self, key: u32) -> bool {
        self.images.iter().any(|(k, _)| *k == key)
    }

    pub(crate) fn insert(&mut self, key: u32, image: CFRetained<CGImage>) {
        if !self.contains(key) {
            self.images.push((key, image));
        }
    }

    fn get(&self, block: f64) -> Option<&CGImage> {
        let key = block.round().max(1.0) as u32;
        self.images
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, image)| &**image)
    }
}

/// Font size for the badges and the magnifier's readout, in desktop units.
const LABEL_SIZE: f64 = 12.0;
/// The magnifier's key hint, a step down from the readout above it.
const HINT_SIZE: f64 = 9.5;
/// How far each may shrink to fit the 128-point lens. A four-digit coordinate,
/// a tick and a hex value together do not fit at full size, and a value cut off
/// at the panel edge is unreadable in the one place it has to be read. The
/// floors are where legibility ends; past them the text is left as it is (the
/// readout) or cut back to its first clause (the hint).
const LABEL_FLOOR: f64 = 9.5;
const HINT_FLOOR: f64 = 8.5;

/// Selection border colour, matching the tray glyph.
const BORDER: Rgba = Rgba::rgb(0x2E, 0x9E, 0x4A);
/// The cross that throws the capture away.
///
/// Red because it sits right beside the green tick: they are one pair with
/// opposite meanings, and colour is what separates them at a glance.
const PANEL_DISCARD: Rgba = Rgba::rgb(0xD9, 0x3B, 0x36);
const HANDLE_FILL: Rgba = Rgba::rgb(0xFF, 0xFF, 0xFF);
/// The outline of a mark's grip. Near-black rather than the crop's green, so
/// the two kinds of grip cannot be mistaken for each other.
const HANDLE_EDGE: Rgba = Rgba::rgb(0x21, 0x21, 0x21);
const TOOLBAR_BG: Rgba = Rgba::rgb(0x24, 0x24, 0x26);
const TOOLBAR_FG: Rgba = Rgba::rgb(0xE8, 0xE8, 0xEA);
const TOOLBAR_ACTIVE: Rgba = Rgba::rgb(0x3A, 0x7A, 0xF0);
const TOOLBAR_DIM: Rgba = Rgba::rgb(0x6E, 0x6E, 0x74);
/// Bright enough to read on the panel, dim enough not to compete with the
/// colour it is explaining.
const TOOLBAR_HINT: Rgba = Rgba::rgb(0x9A, 0x9A, 0xA2);

/// The toolbar's own surface, and the ink on it.
///
/// Light where the badges, tooltip and magnifier stay dark: those are
/// momentary labels read against the dimmed screen, while the toolbar is a
/// panel the eye keeps coming back to, and a pale panel is the easier of the
/// two to sit in front of. The dark tooltip then reads as a label *about* the
/// toolbar rather than as more of it.
const PANEL_BG: Rgba = Rgba::rgb(0xF4, 0xF4, 0xF7);
const PANEL_FG: Rgba = Rgba::rgb(0x2A, 0x2A, 0x2E);
/// A disabled glyph: still legible as a shape, plainly not pressable.
const PANEL_DIM: Rgba = Rgba::rgb(0xAF, 0xAF, 0xB6);
/// The group dividers, and the hairline that keeps a pale panel from melting
/// into a pale screenshot behind it.
const PANEL_LINE: Rgba = Rgba::rgb(0x8E, 0x8E, 0x96);

/// Corner radii and the icon's breathing room, in desktop units. The button's
/// radius is roughly the panel's, scaled down: a selected button then looks
/// like a smaller version of the plate it sits on rather than a pill.
const PANEL_RADIUS: f64 = 10.0;
const BUTTON_RADIUS: f64 = 7.0;
/// Inset from the button's edge to the icon. A quarter of the button, so the
/// icons kept their proportions when the buttons grew.
const BUTTON_PAD: f64 = 8.0;

// --- primitives -------------------------------------------------------------

pub(crate) fn rect(r: Rect) -> CGRect {
    CGRect::new(
        CGPoint::new(r.x as f64, r.y as f64),
        CGSize::new(r.width as f64, r.height as f64),
    )
}

fn rectf(r: RectF) -> CGRect {
    CGRect::new(CGPoint::new(r.x, r.y), CGSize::new(r.width, r.height))
}

fn set_fill(ctx: &CGContext, c: Rgba, alpha: f64) {
    CGContext::set_rgb_fill_color(
        Some(ctx),
        c.r as f64 / 255.0,
        c.g as f64 / 255.0,
        c.b as f64 / 255.0,
        alpha,
    );
}

/// Fill a desktop-space rectangle.
pub(crate) fn fill(ctx: &CGContext, area: Rect, colour: Rgba, alpha: f64) {
    set_fill(ctx, colour, alpha);
    CGContext::fill_rect(Some(ctx), rect(area));
}

/// Run `body` clipped to a desktop-space rectangle.
///
/// `begin_path` first, always: `clip` intersects with whatever path the
/// context happens to be carrying, and AppKit's text drawing is entitled to
/// leave one behind. Clipping to a stale path lets a later draw escape the
/// rectangle it was supposed to be confined to.
pub(crate) fn clipped(ctx: &CGContext, area: Rect, body: impl FnOnce()) {
    CGContext::save_g_state(Some(ctx));
    CGContext::begin_path(Some(ctx));
    CGContext::add_rect(Some(ctx), rect(area));
    CGContext::clip(Some(ctx));
    body();
    CGContext::restore_g_state(Some(ctx));
}

fn set_stroke(ctx: &CGContext, c: Rgba, alpha: f64) {
    CGContext::set_rgb_stroke_color(
        Some(ctx),
        c.r as f64 / 255.0,
        c.g as f64 / 255.0,
        c.b as f64 / 255.0,
        alpha,
    );
}

/// Map desktop units onto the current context.
///
/// `origin` is the desktop rectangle the context covers — a screen when
/// drawing the overlay, the crop when exporting — and `scale` is pixels per
/// desktop unit. Call inside a saved graphics state.
pub(crate) fn apply_desktop_transform(ctx: &CGContext, origin: Rect, scale: f64) {
    CGContext::scale_ctm(Some(ctx), scale, scale);
    CGContext::translate_ctm(
        Some(ctx),
        -origin.x as f64,
        (origin.y + origin.height) as f64,
    );
    CGContext::scale_ctm(Some(ctx), 1.0, -1.0);
}

/// Run `body` in a locally un-flipped space whose origin is the *bottom-left*
/// of the desktop-space box at `(x, y_top)` with height `height`.
///
/// Images and text are the only things that care which way is up.
fn flipped(ctx: &CGContext, x: f64, y_top: f64, height: f64, body: impl FnOnce()) {
    CGContext::save_g_state(Some(ctx));
    CGContext::translate_ctm(Some(ctx), x, y_top + height);
    CGContext::scale_ctm(Some(ctx), 1.0, -1.0);
    body();
    CGContext::restore_g_state(Some(ctx));
}

/// Captured pixels per desktop unit for a screen, from the image it produced.
fn pixel_scale_of(screen: Rect, image: &CGImage) -> f64 {
    if screen.width <= 0 {
        return 1.0;
    }
    CGImage::width(Some(image)) as f64 / screen.width as f64
}

/// Draw an image right way up into a box given in the current space.
fn draw_flipped_image(
    ctx: &CGContext,
    image: &CGImage,
    x: f64,
    y_top: f64,
    width: f64,
    height: f64,
) {
    flipped(ctx, x, y_top, height, || {
        CGContext::draw_image(
            Some(ctx),
            CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, height)),
            Some(image),
        );
    });
}

/// Draw an image so it exactly covers a desktop-space rectangle.
pub(crate) fn draw_image(ctx: &CGContext, image: &CGImage, area: Rect) {
    flipped(
        ctx,
        area.x as f64,
        area.y as f64,
        area.height as f64,
        || {
            CGContext::draw_image(
                Some(ctx),
                CGRect::new(
                    CGPoint::new(0.0, 0.0),
                    CGSize::new(area.width as f64, area.height as f64),
                ),
                Some(image),
            );
        },
    );
}

// --- annotations ------------------------------------------------------------

/// Draw every committed shape plus the one being dragged.
///
/// `mosaic` is a pixelated copy of `region`; it is only consulted when a
/// mosaic stroke exists, so the caller can skip building it.
/// Draw every mark on the capture.
///
/// `hidden` is the label currently open in a text field: it is drawn by the
/// field instead, and drawing it twice would show the old wording behind the
/// new one.
pub(crate) fn draw_document(
    ctx: &CGContext,
    doc: &Document,
    preview: Option<&Shape>,
    region: Rect,
    mosaic: Option<&MosaicCache>,
    hidden: Option<usize>,
) {
    CGContext::save_g_state(Some(ctx));
    // Nothing the user draws may spill outside the crop.
    CGContext::begin_path(Some(ctx));
    CGContext::add_rect(Some(ctx), rect(region));
    CGContext::clip(Some(ctx));

    for (index, shape) in doc.shapes().iter().enumerate() {
        if Some(index) == hidden {
            continue;
        }
        draw_shape(ctx, shape, region, mosaic);
    }
    if let Some(shape) = preview {
        draw_shape(ctx, shape, region, mosaic);
    }
    CGContext::restore_g_state(Some(ctx));
}

fn draw_shape(ctx: &CGContext, shape: &Shape, region: Rect, mosaic: Option<&MosaicCache>) {
    match shape {
        Shape::Rect { a, b, style } => {
            prepare_stroke(ctx, *style);
            CGContext::stroke_rect(Some(ctx), bounds_of(*a, *b));
        }
        Shape::Ellipse { a, b, style } => {
            prepare_stroke(ctx, *style);
            CGContext::stroke_ellipse_in_rect(Some(ctx), bounds_of(*a, *b));
        }
        Shape::Arrow {
            from,
            to,
            bend,
            style,
        } => draw_arrow(ctx, *from, *to, *bend, *style),
        Shape::Pen { points, style } => {
            prepare_stroke(ctx, *style);
            stroke_polyline(ctx, points);
        }
        Shape::Mosaic {
            points,
            width,
            block,
        } => {
            if let Some(image) = mosaic.and_then(|cache| cache.get(*block)) {
                draw_mosaic(ctx, points, *width, region, image);
            }
        }
        Shape::Counter { at, number, style } => draw_counter(ctx, *at, *number, *style),
        Shape::Text {
            at,
            text,
            size,
            style,
        } => draw_text(ctx, *at, text, *size, *style),
    }
}

fn prepare_stroke(ctx: &CGContext, style: Style) {
    set_stroke(ctx, style.color, 1.0);
    set_fill(ctx, style.color, 1.0);
    CGContext::set_line_width(Some(ctx), style.stroke_width());
    CGContext::set_line_cap(Some(ctx), CGLineCap::Round);
    CGContext::set_line_join(Some(ctx), CGLineJoin::Round);
}

fn bounds_of(a: Pt, b: Pt) -> CGRect {
    CGRect::new(
        CGPoint::new(a.x.min(b.x), a.y.min(b.y)),
        CGSize::new((a.x - b.x).abs(), (a.y - b.y).abs()),
    )
}

fn stroke_polyline(ctx: &CGContext, points: &[Pt]) {
    let Some(first) = points.first() else { return };
    CGContext::begin_path(Some(ctx));
    CGContext::move_to_point(Some(ctx), first.x, first.y);
    for p in &points[1..] {
        CGContext::add_line_to_point(Some(ctx), p.x, p.y);
    }
    CGContext::stroke_path(Some(ctx));
}

/// A shaft with a solid triangular head, sized from the stroke weight.
///
/// The shaft is a polyline so that a straight arrow and a bent one are drawn
/// by the same code: `arrow_path` gives two points for the first and a
/// sampled curve for the second.
fn draw_arrow(ctx: &CGContext, from: Pt, to: Pt, bend: Option<Pt>, style: Style) {
    let width = style.stroke_width();
    let path = annotate::arrow_path(from, to, bend);
    let length: f64 = path.windows(2).map(|p| p[0].distance_to(p[1])).sum();
    if length < 0.5 {
        return;
    }
    let head = (width * 4.0).min(length * 0.6).max(width * 2.0);
    // Stop the shaft short of the head so the two do not overlap and thicken.
    let shaft = annotate::trim_end(&path, head);
    // The head points along the last of the shaft, which on a bent arrow is
    // the tangent of the curve rather than the line between its ends.
    let base = *shaft.last().unwrap_or(&from);
    let span = base.distance_to(to).max(f64::EPSILON);
    let (dx, dy) = ((to.x - base.x) / span, (to.y - base.y) / span);

    prepare_stroke(ctx, style);
    stroke_polyline(ctx, &shaft);

    let half = head * 0.45;
    CGContext::begin_path(Some(ctx));
    CGContext::move_to_point(Some(ctx), to.x, to.y);
    CGContext::add_line_to_point(Some(ctx), base.x - dy * half, base.y + dx * half);
    CGContext::add_line_to_point(Some(ctx), base.x + dy * half, base.y - dx * half);
    CGContext::close_path(Some(ctx));
    CGContext::fill_path(Some(ctx));
}

/// Reveal the pixelated copy along a brush stroke.
fn draw_mosaic(ctx: &CGContext, points: &[Pt], width: f64, region: Rect, mosaic: &CGImage) {
    if points.len() < 2 {
        return;
    }
    CGContext::save_g_state(Some(ctx));

    // Turn the stroke into a clip: paint the pixelated image only where the
    // brush went. Widening the path first is what gives the brush its size.
    CGContext::set_line_width(Some(ctx), width.max(1.0));
    CGContext::set_line_cap(Some(ctx), CGLineCap::Round);
    CGContext::set_line_join(Some(ctx), CGLineJoin::Round);
    CGContext::begin_path(Some(ctx));
    CGContext::move_to_point(Some(ctx), points[0].x, points[0].y);
    for p in &points[1..] {
        CGContext::add_line_to_point(Some(ctx), p.x, p.y);
    }
    CGContext::replace_path_with_stroked_path(Some(ctx));
    CGContext::clip(Some(ctx));

    // Nearest neighbour, or the blocks come back softened at the edges and
    // the mosaic stops doing its job.
    CGContext::set_interpolation_quality(Some(ctx), CGInterpolationQuality::None);
    draw_image(ctx, mosaic, region);

    CGContext::restore_g_state(Some(ctx));
}

/// A filled disc with its number in the middle.
///
/// The digit is drawn in whichever of black or white stays readable on the
/// disc, so the marker works with the white and near-black ends of the palette
/// as well as the colours in between.
fn draw_counter(ctx: &CGContext, at: Pt, number: u32, style: Style) {
    let diameter = style.counter_diameter();
    let r = diameter / 2.0;
    set_fill(ctx, style.color, 1.0);
    CGContext::fill_ellipse_in_rect(
        Some(ctx),
        CGRect::new(
            CGPoint::new(at.x - r, at.y - r),
            CGSize::new(diameter, diameter),
        ),
    );
    // Proportional to the disc rather than to the font-size table: the disc is
    // what the digit has to fit inside, and both come from the same weight.
    draw_glyph(
        ctx,
        &number.to_string(),
        at.x,
        at.y,
        diameter * 0.58,
        style.color.contrasting(),
    );
}

/// `size` is what [`measure_text`] returned when the string was typed. Using
/// the stored size rather than measuring again keeps what is drawn and what
/// the editor lets the user grab in exactly the same place.
fn draw_text(ctx: &CGContext, at: Pt, text: &str, size: (f64, f64), style: Style) {
    let label = NSString::from_str(text);
    let attributes = text_attributes(style.font_size(), style.color);
    flipped(ctx, at.x, at.y, size.1, || unsafe {
        label.drawAtPoint_withAttributes(CGPoint::new(0.0, 0.0), Some(&attributes));
    });
}

fn text_attributes(size: f64, color: Rgba) -> Retained<NSDictionary<NSString, AnyObject>> {
    let font = NSFont::boldSystemFontOfSize(size);
    let colour = NSColor::colorWithSRGBRed_green_blue_alpha(
        color.r as f64 / 255.0,
        color.g as f64 / 255.0,
        color.b as f64 / 255.0,
        1.0,
    );
    NSDictionary::from_slices(
        &[unsafe { NSFontAttributeName }, unsafe {
            NSForegroundColorAttributeName
        }],
        &[&*font as &AnyObject, &*colour as &AnyObject],
    )
}

/// Measure a string as [`draw_text`] would lay it out.
pub(crate) fn measure_text(text: &str, style: Style) -> (f64, f64) {
    let label = NSString::from_str(text);
    let attributes = text_attributes(style.font_size(), style.color);
    let size = unsafe { label.sizeWithAttributes(Some(&attributes)) };
    (size.width, size.height)
}

// --- the crop frame ---------------------------------------------------------

/// The plain border shown while the user is still dragging a selection.
pub(crate) fn draw_selection_border(ctx: &CGContext, region: Rect) {
    set_stroke(ctx, BORDER, 1.0);
    CGContext::set_line_width(Some(ctx), 2.0);
    CGContext::stroke_rect(Some(ctx), rect(region));
}

/// The live `W x H` readout, just outside the selection when there is room.
pub(crate) fn draw_badge(ctx: &CGContext, text: &str, near: Rect, screen: Rect, desktop: Rect) {
    let style = Style::default();
    let (text_width, text_height) = measure_text(text, style);
    let pad = 6.0;
    let width = text_width + pad * 2.0;
    let height = text_height + pad;

    // Above the selection by default, below it when that would fall off the
    // top of the desktop.
    let mut y = near.y as f64 - height - 6.0;
    if y < desktop.y as f64 {
        y = near.y as f64 + 6.0;
    }
    let x = (near.x as f64)
        .min(desktop.right() as f64 - width)
        .max(desktop.x as f64);

    // Only the screen that actually contains the badge should draw it.
    if !overlaps(screen, x, y, width, height) {
        return;
    }

    set_fill(ctx, TOOLBAR_BG, 0.88);
    fill_rounded(ctx, RectF::new(x, y, width, height), 5.0);
    draw_label(ctx, text, x + pad, y + pad / 2.0, style, TOOLBAR_FG);
}

/// The label for the toolbar button the pointer is resting on.
pub(crate) fn draw_tooltip(
    ctx: &CGContext,
    text: &str,
    button: RectF,
    screen: Rect,
    desktop: Rect,
) {
    let style = Style::default();
    let size = measure_text(text, style);
    let plate = litecap_core::toolbar::tooltip_rect(button, size, desktop);

    if !overlaps(screen, plate.x, plate.y, plate.width, plate.height) {
        return;
    }

    set_fill(ctx, TOOLBAR_BG, 0.94);
    fill_rounded(ctx, plate, 5.0);
    draw_label(
        ctx,
        text,
        plate.x + litecap_core::toolbar::TIP_PADDING,
        plate.y + litecap_core::toolbar::TIP_PADDING / 2.0,
        style,
        TOOLBAR_FG,
    );
}

/// One line of guidance, centred on the screen holding the desktop origin.
pub(crate) fn draw_hint(ctx: &CGContext, screen: Rect, desktop: Rect) {
    if screen.x != desktop.x || screen.y != desktop.y {
        return;
    }
    let text = litecap_core::i18n::current().hint;
    let style = Style::default();
    let (text_width, text_height) = measure_text(text, style);
    let pad = 12.0;
    let width = text_width + pad * 2.0;
    let height = text_height + pad;
    let x = screen.x as f64 + (screen.width as f64 - width) / 2.0;
    let y = screen.y as f64 + screen.height as f64 * 0.12;

    set_fill(ctx, TOOLBAR_BG, 0.88);
    fill_rounded(ctx, RectF::new(x, y, width, height), 6.0);
    draw_label(ctx, text, x + pad, y + pad / 2.0, style, TOOLBAR_FG);
}

fn overlaps(screen: Rect, x: f64, y: f64, width: f64, height: f64) -> bool {
    x + width > screen.x as f64
        && x < screen.right() as f64
        && y + height > screen.y as f64
        && y < screen.bottom() as f64
}

/// Draw a string with its top-left at a desktop-space point.
fn draw_label(ctx: &CGContext, text: &str, x: f64, y_top: f64, style: Style, colour: Rgba) {
    let _ = style;
    draw_label_sized(ctx, text, x, y_top, LABEL_SIZE, colour);
}

/// The same, at a size the caller picks. Returns how wide the string was.
fn draw_label_sized(
    ctx: &CGContext,
    text: &str,
    x: f64,
    y_top: f64,
    size: f64,
    colour: Rgba,
) -> f64 {
    let label = NSString::from_str(text);
    let attributes = text_attributes(size, colour);
    let measured = unsafe { label.sizeWithAttributes(Some(&attributes)) };
    flipped(ctx, x, y_top, measured.height, || unsafe {
        label.drawAtPoint_withAttributes(CGPoint::new(0.0, 0.0), Some(&attributes));
    });
    measured.width
}

/// The largest size at or below `size` that fits `room`, never below `floor`.
///
/// Proportional rather than a fixed step down: one step is a guess that holds
/// for one string in one language, and the strings here are translated.
fn fitted(size: f64, floor: f64, width: f64, room: f64) -> f64 {
    if width <= room || width <= 0.0 {
        return size;
    }
    (size * room / width).max(floor).min(size)
}

/// How wide a string would be at `size`.
fn label_width(text: &str, size: f64) -> f64 {
    let label = NSString::from_str(text);
    let attributes = text_attributes(size, TOOLBAR_FG);
    unsafe { label.sizeWithAttributes(Some(&attributes)) }.width
}

/// The selection border and its eight resize grips.
pub(crate) fn draw_crop_frame(ctx: &CGContext, region: Rect) {
    set_stroke(ctx, BORDER, 1.0);
    CGContext::set_line_width(Some(ctx), 2.0);
    CGContext::stroke_rect(Some(ctx), rect(region));

    for (_, grip) in handles(region) {
        set_fill(ctx, HANDLE_FILL, 1.0);
        CGContext::fill_ellipse_in_rect(Some(ctx), rectf(grip));
        set_stroke(ctx, BORDER, 1.0);
        CGContext::set_line_width(Some(ctx), 1.5);
        CGContext::stroke_ellipse_in_rect(Some(ctx), rectf(grip.inset(0.75)));
    }
}

/// The grips of the selected mark.
///
/// Square and small, so they never read as the crop's round ones: those
/// change what is captured, these change one mark inside it.
pub(crate) fn draw_shape_handles(ctx: &CGContext, shape: &Shape) {
    for (_, point) in shape.handles() {
        let grip = RectF::new(
            point.x - SHAPE_GRIP,
            point.y - SHAPE_GRIP,
            SHAPE_GRIP * 2.0,
            SHAPE_GRIP * 2.0,
        );
        set_fill(ctx, HANDLE_FILL, 1.0);
        CGContext::fill_rect(Some(ctx), rectf(grip));
        set_stroke(ctx, HANDLE_EDGE, 1.0);
        CGContext::set_line_width(Some(ctx), 1.0);
        CGContext::stroke_rect(Some(ctx), rectf(grip.inset(0.5)));
    }
}

// --- the toolbar ------------------------------------------------------------

/// Draw the toolbar with its origin at `origin` in desktop units.
///
/// Two panels: the tools, and — only once a tool is chosen — that tool's
/// options. Drawing them as separate rounded panels rather than one tall one
/// is what makes the second row read as "belonging to" the button above it.
pub(crate) fn draw_toolbar(ctx: &CGContext, layout: &Layout, origin: Rect, editor: &Editor) {
    CGContext::save_g_state(Some(ctx));
    CGContext::translate_ctm(Some(ctx), origin.x as f64, origin.y as f64);

    draw_panel(ctx, layout.tools_panel);
    if let Some(panel) = layout.options_panel {
        draw_panel(ctx, panel);
    }

    for separator in &layout.separators {
        set_stroke(ctx, PANEL_LINE, 0.4);
        CGContext::set_line_width(Some(ctx), 1.0);
        CGContext::begin_path(Some(ctx));
        CGContext::move_to_point(Some(ctx), separator.x, separator.y);
        CGContext::add_line_to_point(Some(ctx), separator.x, separator.y + separator.height);
        CGContext::stroke_path(Some(ctx));
    }

    for button in &layout.buttons {
        draw_button(ctx, button, editor);
    }

    CGContext::restore_g_state(Some(ctx));
}

/// One rounded panel: a near-opaque pale fill, plus a hairline so its edge
/// survives over a light screenshot.
fn draw_panel(ctx: &CGContext, panel: RectF) {
    set_fill(ctx, PANEL_BG, 0.97);
    fill_rounded(ctx, panel, PANEL_RADIUS);
    set_stroke(ctx, PANEL_LINE, 0.35);
    CGContext::set_line_width(Some(ctx), 1.0);
    stroke_rounded(ctx, panel.inset(0.5), PANEL_RADIUS - 0.5);
}

fn draw_button(ctx: &CGContext, button: &Button, editor: &Editor) {
    let r = button.rect;
    let enabled = match button.item {
        Item::Undo => editor.doc.can_undo(),
        _ => true,
    };
    let selected = match button.item {
        Item::Tool(tool) => editor.tool == Some(tool),
        // Only ever drawn when a tool is active, so these cannot imply a
        // choice the user has not made.
        Item::Color(index) => litecap_core::annotate::PALETTE[index] == editor.style.color,
        Item::Weight(index) => index == editor.style.weight,
        // A toggle, so its own lit state is the only thing that says the
        // export will differ from what the overlay shows.
        Item::Beautify => editor.beautify,
        _ => false,
    };

    if selected && !matches!(button.item, Item::Color(_)) {
        set_fill(ctx, TOOLBAR_ACTIVE, 0.92);
        fill_rounded(ctx, r, BUTTON_RADIUS);
    }

    let ink = if !enabled {
        PANEL_DIM
    } else if selected {
        HANDLE_FILL
    } else if matches!(button.item, Item::Copy) {
        BORDER
    } else if matches!(button.item, Item::Cancel) {
        PANEL_DISCARD
    } else {
        PANEL_FG
    };

    let inner = r.inset(BUTTON_PAD);
    match button.item {
        // The value *is* the icon for these two.
        Item::Color(index) => {
            let (cx, cy) = r.centre();
            let colour = litecap_core::annotate::PALETTE[index];
            let disc = RectF::new(cx - 7.0, cy - 7.0, 14.0, 14.0);
            set_fill(ctx, colour, 1.0);
            CGContext::fill_ellipse_in_rect(Some(ctx), rectf(disc));
            // Every swatch is ringed, not just the pale ones: without it the
            // white swatch would be an invisible hole in a pale panel, and
            // ringing only that one would make it look like the chosen one.
            set_stroke(ctx, PANEL_LINE, 0.55);
            CGContext::set_line_width(Some(ctx), 1.0);
            CGContext::stroke_ellipse_in_rect(Some(ctx), rectf(disc.inset(0.5)));
            if selected {
                set_stroke(ctx, PANEL_FG, 1.0);
                CGContext::set_line_width(Some(ctx), 1.6);
                CGContext::stroke_ellipse_in_rect(
                    Some(ctx),
                    rectf(RectF::new(cx - 11.0, cy - 11.0, 22.0, 22.0)),
                );
            }
        }
        // What "weight" adjusts depends on the tool, so the button says which.
        Item::Weight(index) => {
            let (cx, cy) = r.centre();
            set_fill(ctx, ink, 1.0);
            match editor.tool.map(weight_meaning) {
                Some(WeightMeaning::Text) => {
                    draw_glyph(ctx, "A", cx, cy, 12.0 + index as f64 * 5.0, ink)
                }
                Some(WeightMeaning::Mosaic) => {
                    let cell = 3.5 + index as f64 * 2.5;
                    let side = cell * 2.0;
                    for row in 0..2 {
                        for col in 0..2 {
                            if (row + col) % 2 == 0 {
                                CGContext::fill_rect(
                                    Some(ctx),
                                    rectf(RectF::new(
                                        cx - side / 2.0 + col as f64 * cell,
                                        cy - side / 2.0 + row as f64 * cell,
                                        cell - 0.8,
                                        cell - 0.8,
                                    )),
                                );
                            }
                        }
                    }
                }
                _ => {
                    let radius = 3.0 + index as f64 * 2.5;
                    CGContext::fill_ellipse_in_rect(
                        Some(ctx),
                        rectf(RectF::new(
                            cx - radius,
                            cy - radius,
                            radius * 2.0,
                            radius * 2.0,
                        )),
                    );
                }
            }
        }
        item => draw_icon(ctx, &icon::toolbar_icon(item), inner, ink),
    }
}

/// Draw an icon's unit-box paths into a button.
///
/// The shapes come from `litecap-core`, so the two platforms cannot drift into
/// having different-looking toolbars, and the geometry is testable without a
/// screen.
fn draw_icon(ctx: &CGContext, paths: &[icon::Path], area: RectF, ink: Rgba) {
    set_stroke(ctx, ink, 1.0);
    set_fill(ctx, ink, 1.0);
    CGContext::set_line_width(Some(ctx), 1.9);
    CGContext::set_line_cap(Some(ctx), CGLineCap::Round);
    CGContext::set_line_join(Some(ctx), CGLineJoin::Round);

    let map = |p: &[f64; 2]| (area.x + p[0] * area.width, area.y + p[1] * area.height);
    let map_rect = |r: &[f64; 4]| {
        RectF::new(
            area.x + r[0] * area.width,
            area.y + r[1] * area.height,
            r[2] * area.width,
            r[3] * area.height,
        )
    };

    for path in paths {
        match path {
            icon::Path::Stroke(points) => {
                let Some(first) = points.first() else {
                    continue;
                };
                let (x, y) = map(first);
                CGContext::begin_path(Some(ctx));
                CGContext::move_to_point(Some(ctx), x, y);
                for point in &points[1..] {
                    let (x, y) = map(point);
                    CGContext::add_line_to_point(Some(ctx), x, y);
                }
                CGContext::stroke_path(Some(ctx));
            }
            icon::Path::Fill(points) => {
                let Some(first) = points.first() else {
                    continue;
                };
                let (x, y) = map(first);
                CGContext::begin_path(Some(ctx));
                CGContext::move_to_point(Some(ctx), x, y);
                for point in &points[1..] {
                    let (x, y) = map(point);
                    CGContext::add_line_to_point(Some(ctx), x, y);
                }
                CGContext::close_path(Some(ctx));
                CGContext::fill_path(Some(ctx));
            }
            icon::Path::Rect(r) => CGContext::stroke_rect(Some(ctx), rectf(map_rect(r))),
            icon::Path::Ellipse(r) => {
                CGContext::stroke_ellipse_in_rect(Some(ctx), rectf(map_rect(r)))
            }
            icon::Path::Cell(r) => CGContext::fill_rect(Some(ctx), rectf(map_rect(r))),
            icon::Path::Glyph(c) => {
                let (cx, cy) = area.centre();
                draw_glyph(ctx, &c.to_string(), cx, cy, area.height * 1.3, ink);
            }
            icon::Path::GlyphBox(c, b) => {
                let box_ = map_rect(b);
                let (cx, cy) = (box_.x + box_.width / 2.0, box_.y + box_.height / 2.0);
                draw_glyph(ctx, &c.to_string(), cx, cy, box_.height * 1.3, ink);
            }
        }
    }
}

/// A single character centred on a point, for the T and A buttons.
fn draw_glyph(ctx: &CGContext, text: &str, cx: f64, cy: f64, size: f64, colour: Rgba) {
    let label = NSString::from_str(text);
    let attributes = text_attributes(size, colour);
    let measured = unsafe { label.sizeWithAttributes(Some(&attributes)) };
    flipped(
        ctx,
        cx - measured.width / 2.0,
        cy - measured.height / 2.0,
        measured.height,
        || unsafe {
            label.drawAtPoint_withAttributes(CGPoint::new(0.0, 0.0), Some(&attributes));
        },
    );
}

fn fill_rounded(ctx: &CGContext, r: RectF, radius: f64) {
    rounded_path(ctx, r, radius);
    CGContext::fill_path(Some(ctx));
}

fn stroke_rounded(ctx: &CGContext, r: RectF, radius: f64) {
    rounded_path(ctx, r, radius);
    CGContext::stroke_path(Some(ctx));
}

fn rounded_path(ctx: &CGContext, r: RectF, radius: f64) {
    let radius = radius.max(0.0).min(r.width / 2.0).min(r.height / 2.0);
    let (l, b) = (r.x, r.y);
    let (right, top) = (r.x + r.width, r.y + r.height);
    CGContext::begin_path(Some(ctx));
    CGContext::move_to_point(Some(ctx), l + radius, b);
    CGContext::add_line_to_point(Some(ctx), right - radius, b);
    arc_corner(ctx, right - radius, b + radius, radius, -90.0, 0.0);
    CGContext::add_line_to_point(Some(ctx), right, top - radius);
    arc_corner(ctx, right - radius, top - radius, radius, 0.0, 90.0);
    CGContext::add_line_to_point(Some(ctx), l + radius, top);
    arc_corner(ctx, l + radius, top - radius, radius, 90.0, 180.0);
    CGContext::add_line_to_point(Some(ctx), l, b + radius);
    arc_corner(ctx, l + radius, b + radius, radius, 180.0, 270.0);
    CGContext::close_path(Some(ctx));
}

/// Approximate a quarter circle with short segments; a rounded panel does not
/// need a real arc primitive.
fn arc_corner(ctx: &CGContext, cx: f64, cy: f64, radius: f64, from: f64, to: f64) {
    for step in 0..=6 {
        let deg = from + (to - from) * step as f64 / 6.0;
        let rad = deg.to_radians();
        CGContext::add_line_to_point(Some(ctx), cx + radius * rad.cos(), cy + radius * rad.sin());
    }
}

// --- the magnifier ----------------------------------------------------------

/// The zoomed view pinned to the pointer while a region is being framed.
///
/// It shows the frozen frame, not the live screen, so what it magnifies is
/// exactly what will be captured. Interpolation is turned off: the point is to
/// see individual pixels, and a smoothed magnifier would defeat it.
pub(crate) fn draw_loupe(
    ctx: &CGContext,
    image: &CGImage,
    screen: Rect,
    cursor: Point,
    desktop: Rect,
    readout: loupe::Readout,
) {
    let frame = loupe::frame(cursor, desktop);
    // Each screen draws its own share of the overlay; skip the ones the
    // magnifier does not reach.
    if frame.intersect(&screen).is_none() {
        return;
    }
    let viewport = loupe::viewport(frame);
    let magnification = loupe::magnification();

    set_fill(ctx, TOOLBAR_BG, 0.94);
    fill_rounded(
        ctx,
        RectF::new(
            frame.x as f64,
            frame.y as f64,
            frame.width as f64,
            frame.height as f64,
        ),
        7.0,
    );

    // The zoomed pixels. The source is cropped first rather than drawn whole
    // under an 8x transform: scaling a full-screen image and clipping it to a
    // 128-point square makes Core Graphics set up a rasterisation the size of
    // the whole desktop times eight, on every pointer move.
    let pixel_scale = pixel_scale_of(screen, image);
    let half = loupe::SPAN as f64 / 2.0;
    let source = CGRect::new(
        CGPoint::new(
            ((cursor.x - screen.x) as f64 - half) * pixel_scale,
            ((cursor.y - screen.y) as f64 - half) * pixel_scale,
        ),
        CGSize::new(
            loupe::SPAN as f64 * pixel_scale,
            loupe::SPAN as f64 * pixel_scale,
        ),
    );
    if let Some(cropped) = CGImage::with_image_in_rect(Some(image), source) {
        CGContext::save_g_state(Some(ctx));
        CGContext::begin_path(Some(ctx));
        CGContext::add_rect(Some(ctx), rect(viewport));
        CGContext::clip(Some(ctx));
        CGContext::set_interpolation_quality(Some(ctx), CGInterpolationQuality::None);
        // `with_image_in_rect` clamps to the image, so a crop near an edge
        // comes back smaller; drawing it into the square it *asked* for keeps
        // the centre of the view on the pointer either way.
        let requested = loupe::SPAN as f64 * pixel_scale;
        let scale = loupe::SIZE as f64 / requested.max(1.0);
        let width = CGImage::width(Some(&cropped)) as f64 * scale;
        let height = CGImage::height(Some(&cropped)) as f64 * scale;
        let left = viewport.x as f64
            + (source.origin.x.min(0.0).abs() * scale).min(loupe::SIZE as f64 - width);
        draw_flipped_image(ctx, &cropped, left, viewport.y as f64, width, height);
        CGContext::restore_g_state(Some(ctx));
    }

    // Crosshair, and a box around the exact pixel under the pointer.
    let (cx, cy) = (
        viewport.x as f64 + viewport.width as f64 / 2.0,
        viewport.y as f64 + viewport.height as f64 / 2.0,
    );
    set_stroke(ctx, BORDER, 0.55);
    CGContext::set_line_width(Some(ctx), 1.0);
    CGContext::begin_path(Some(ctx));
    CGContext::move_to_point(Some(ctx), viewport.x as f64, cy);
    CGContext::add_line_to_point(Some(ctx), viewport.right() as f64, cy);
    CGContext::move_to_point(Some(ctx), cx, viewport.y as f64);
    CGContext::add_line_to_point(Some(ctx), cx, viewport.bottom() as f64);
    CGContext::stroke_path(Some(ctx));

    set_stroke(ctx, BORDER, 1.0);
    CGContext::set_line_width(Some(ctx), 1.5);
    CGContext::stroke_rect(
        Some(ctx),
        CGRect::new(
            CGPoint::new(cx - magnification / 2.0, cy - magnification / 2.0),
            CGSize::new(magnification, magnification),
        ),
    );

    // A border, so the magnifier reads as a lens rather than a hole.
    set_stroke(ctx, TOOLBAR_DIM, 0.9);
    CGContext::set_line_width(Some(ctx), 1.0);
    CGContext::stroke_rect(Some(ctx), rect(viewport));

    // Readout: where the pointer is, and the colour under it.
    let strip = loupe::readout(frame);
    let style = Style::default();
    let mut text_x = strip.x as f64 + 8.0;
    if let Some(bgra) = readout.sample {
        let swatch = RectF::new(text_x, strip.y as f64 + 7.0, 10.0, 10.0);
        set_fill(ctx, Rgba::rgb(bgra[2], bgra[1], bgra[0]), 1.0);
        CGContext::fill_rect(Some(ctx), rectf(swatch));
        set_stroke(ctx, TOOLBAR_DIM, 1.0);
        CGContext::set_line_width(Some(ctx), 1.0);
        CGContext::stroke_rect(Some(ctx), rectf(swatch));
        text_x += 15.0;
    }
    // The readout has to fit inside the lens it belongs to: a four-digit
    // coordinate, a tick and a hex value together run past the panel at the
    // full size, and a colour value cut off at the edge is unreadable in the
    // one place it has to be read.
    let label = readout.label(cursor);
    let _ = style;
    let room = strip.right() as f64 - text_x - 6.0;
    let size = fitted(LABEL_SIZE, LABEL_FLOOR, label_width(&label, LABEL_SIZE), room);
    draw_label_sized(ctx, &label, text_x, strip.y as f64 + 4.0, size, TOOLBAR_FG);

    // The two colour keys, under the readout. Dim and small: it is a label on
    // an instrument, not something to read every time.
    let keys = loupe::hint(frame);
    let (full, short) = loupe::hint_labels("\u{21e7}");
    let room = keys.width as f64 - 12.0;
    let size = fitted(HINT_SIZE, HINT_FLOOR, label_width(&full, HINT_SIZE), room);
    // Below the floor the sentence is dropped rather than shrunk further: a
    // hint too small to read is worse than a shorter one that can be.
    let text = if label_width(&full, size) <= room {
        full
    } else {
        short
    };
    draw_label_sized(
        ctx,
        &text,
        keys.x as f64 + 6.0,
        keys.y as f64 - 1.0,
        size,
        TOOLBAR_HINT,
    );
}

// --- export -----------------------------------------------------------------

/// Build the finished image for a crop: the pixels plus everything drawn on
/// them.
///
/// Used both when the user commits and by the render probe, so there is one
/// definition of what "the result" means. The mosaic copies are rebuilt here
/// rather than reused from the overlay's cache: it costs one pass over the
/// crop, only when a mosaic stroke exists, and in exchange the exported file
/// cannot depend on the state of a cache.
pub(crate) fn compose(frame: &Frame, doc: &Document, region: Rect) -> Option<Bgra8> {
    let scale = frame.output_scale_for(region) as f64 / 100.0;
    let crop = frame.crop(region)?;
    let base = bgra_to_cgimage(&crop)?;

    let mut cache = MosaicCache::new(region);
    if doc.needs_mosaic() {
        for shape in doc.shapes() {
            if let Shape::Mosaic { block, .. } = shape {
                let key = block.round().max(1.0) as u32;
                if cache.contains(key) {
                    continue;
                }
                let block_px = (block * scale).round().max(1.0) as u32;
                if let Some(image) = bgra_to_cgimage(&crop.pixelated(block_px)) {
                    cache.insert(key, image);
                }
            }
        }
    }

    render_final(&base, Some(&cache), region, scale, doc)
}

/// Render the finished image: the crop with every annotation baked in.
///
/// `base` and `mosaic` are already cropped to `region` at `scale` pixels per
/// desktop unit; this only composites and draws.
fn render_final(
    base: &CGImage,
    mosaic: Option<&MosaicCache>,
    region: Rect,
    scale: f64,
    doc: &Document,
) -> Option<Bgra8> {
    let width = (region.width as f64 * scale).round().max(1.0) as usize;
    let height = (region.height as f64 * scale).round().max(1.0) as usize;

    let (context, pixels) = super::cg::owned_bitmap_context(width, height)?;

    // The capture itself, right side up, before any transform is applied.
    CGContext::draw_image(
        Some(&context),
        CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(width as f64, height as f64),
        ),
        Some(base),
    );

    // AppKit text drawing needs a current graphics context, and the annotation
    // pass may contain text.
    let graphics = NSGraphicsContext::graphicsContextWithCGContext_flipped(&context, false);
    let previous = NSGraphicsContext::currentContext();
    NSGraphicsContext::setCurrentContext(Some(&graphics));

    CGContext::save_g_state(Some(&context));
    apply_desktop_transform(&context, region, scale);
    draw_document(&context, doc, None, region, mosaic, None);
    CGContext::restore_g_state(Some(&context));

    NSGraphicsContext::setCurrentContext(previous.as_deref());

    super::cg::finish_bitmap(context, width, height, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use litecap_core::annotate::{Pt, Style, PALETTE};
    use litecap_core::frame::{Frame, Tile};
    use litecap_core::image::{Bgra8, BPP};

    /// A Retina tile with a fine checkerboard, so pixelation has something to
    /// average and a stroke has something to cover.
    fn checkerboard(bounds: Rect, scale: u32) -> Frame {
        let w = (bounds.width as u32) * scale / 100;
        let h = (bounds.height as u32) * scale / 100;
        let mut pixels = Vec::with_capacity((w * h) as usize * BPP);
        for y in 0..h {
            for x in 0..w {
                let on = (x / 2 + y / 2) % 2 == 0;
                let v = if on { 0x20 } else { 0xD0 };
                pixels.extend_from_slice(&[v, v, v, 0xFF]);
            }
        }
        Frame::new(vec![Tile {
            bounds,
            pixel_scale_percent: scale,
            image: Bgra8::from_raw(w, h, pixels).unwrap(),
        }])
    }

    fn changed(a: &Bgra8, b: &Bgra8, x: u32, y: u32) -> bool {
        a.pixel(x, y) != b.pixel(x, y)
    }

    fn changed_ratio(a: &Bgra8, b: &Bgra8, x0: u32, y0: u32, x1: u32, y1: u32) -> f64 {
        let mut diff = 0u32;
        let mut total = 0u32;
        for y in y0..y1 {
            for x in x0..x1 {
                total += 1;
                if changed(a, b, x, y) {
                    diff += 1;
                }
            }
        }
        diff as f64 / total.max(1) as f64
    }

    /// Text is left out: AppKit's string drawing wants the main thread, and
    /// the test harness does not run there. It is covered by the manual pass.
    #[test]
    fn annotations_land_where_they_were_drawn_at_native_density() {
        let bounds = Rect::new(0, 0, 200, 120);
        let frame = checkerboard(bounds, 200);
        let region = Rect::new(20, 20, 160, 80);

        let plain = compose(&frame, &Document::default(), region).expect("plain render");
        // A 160 x 80 point crop off a Retina tile is 320 x 160 pixels.
        assert_eq!((plain.width(), plain.height()), (320, 160));

        let mut doc = Document::default();
        doc.push(Shape::Rect {
            a: Pt::new(40.0, 40.0),
            b: Pt::new(120.0, 80.0),
            style: Style::default(),
        });
        let drawn = compose(&frame, &doc, region).expect("annotated render");
        assert_eq!((drawn.width(), drawn.height()), (320, 160));

        // Desktop point -> output pixel, at 2 pixels per unit.
        let px = |v: i32, origin: i32| ((v - origin) * 2) as u32;

        // The outline moved; the inside of the outline did not.
        let edge = changed_ratio(
            &plain,
            &drawn,
            px(50, region.x),
            px(38, region.y),
            px(110, region.x),
            px(42, region.y),
        );
        assert!(edge > 0.8, "top edge barely changed: {edge}");
        let inside = changed_ratio(
            &plain,
            &drawn,
            px(60, region.x),
            px(50, region.y),
            px(100, region.x),
            px(70, region.y),
        );
        assert!(
            inside < 0.02,
            "the rectangle was filled, not stroked: {inside}"
        );

        // Drawn in the palette's first colour, in LiteCap's BGRA order.
        let ink = drawn
            .pixel(px(80, region.x), px(40, region.y))
            .expect("edge pixel");
        assert_eq!(
            [ink[2], ink[1], ink[0]],
            [PALETTE[0].r, PALETTE[0].g, PALETTE[0].b],
            "stroke is not the selected colour"
        );
    }

    /// The disc is filled in the chosen colour and stays inside its diameter.
    ///
    /// The digit itself is not asserted on, for the same reason the text tool
    /// is not: drawing a string is AppKit's job and wants the main thread.
    #[test]
    fn a_numbered_marker_fills_a_disc_of_the_style_size() {
        let bounds = Rect::new(0, 0, 200, 120);
        let frame = checkerboard(bounds, 200);
        let region = Rect::new(0, 0, 200, 120);
        let plain = compose(&frame, &Document::default(), region).expect("plain render");

        let style = Style::default();
        let radius = style.counter_diameter() / 2.0;
        let mut doc = Document::default();
        doc.push(Shape::Counter {
            at: Pt::new(100.0, 60.0),
            number: 1,
            style,
        });
        let drawn = compose(&frame, &doc, region).expect("annotated render");
        let px = |v: f64| (v * 2.0) as u32;

        // Inside the disc but clear of the digit: the palette colour, solid.
        let ink = drawn
            .pixel(px(100.0 - radius * 0.7), px(60.0))
            .expect("disc pixel");
        assert_eq!(
            [ink[2], ink[1], ink[0]],
            [PALETTE[0].r, PALETTE[0].g, PALETTE[0].b],
            "the disc is not the selected colour"
        );

        // Just outside it, the picture is untouched.
        assert!(
            !changed(&plain, &drawn, px(100.0 + radius + 4.0), px(60.0)),
            "the marker painted outside its diameter"
        );
    }

    /// A bent arrow is drawn along its curve, which is the whole point of the
    /// middle grip: the shaft has to leave the straight line between the ends.
    #[test]
    fn a_bent_arrow_is_drawn_along_its_curve() {
        let bounds = Rect::new(0, 0, 200, 120);
        let frame = checkerboard(bounds, 200);
        let region = Rect::new(0, 0, 200, 120);
        let plain = compose(&frame, &Document::default(), region).expect("plain render");

        let (from, to) = (Pt::new(20.0, 60.0), Pt::new(180.0, 60.0));
        let apex = Pt::new(100.0, 20.0);
        let mut doc = Document::default();
        doc.push(Shape::Arrow {
            from,
            to,
            bend: Some(litecap_core::annotate::control_through(from, to, apex)),
            style: Style::default(),
        });
        let drawn = compose(&frame, &doc, region).expect("annotated render");
        let px = |v: f64| (v * 2.0) as u32;

        assert!(
            changed(&plain, &drawn, px(apex.x), px(apex.y)),
            "nothing was drawn at the top of the curve"
        );
        assert!(
            !changed(&plain, &drawn, px(100.0), px(60.0)),
            "the shaft still runs along the straight line between the ends"
        );
        // The head is still at the tip. It is checked over an area rather
        // than at a point: the head of a bent arrow is tilted to the tangent
        // of the curve, so it does not sit on the line between the two ends.
        let tip = changed_ratio(&plain, &drawn, px(168.0), px(48.0), px(182.0), px(62.0));
        assert!(tip > 0.15, "the head left the end of the arrow: {tip}");
    }

    /// The switch has to reach the exported picture, not just the button: the
    /// backdrop is applied after composing, on the path every way out of the
    /// editor shares.
    #[test]
    fn the_backdrop_switch_changes_what_is_exported() {
        let bounds = Rect::new(0, 0, 200, 120);
        let frame = checkerboard(bounds, 200);
        let region = Rect::new(20, 20, 160, 80);
        let plain = compose(&frame, &Document::default(), region).expect("render");
        let (w, h) = (plain.width(), plain.height());

        let off = crate::finish_export(plain.clone(), false);
        assert_eq!((off.width(), off.height()), (w, h), "off must change nothing");

        let on = crate::finish_export(plain, true);
        let m = litecap_core::beautify::Metrics::for_size(w, h);
        assert_eq!((on.width(), on.height()), m.output_size(w, h));
    }

    /// The two ways out of the editor sit next to each other, so the only
    /// thing keeping them apart is the colour. Rendered for real rather than
    /// asserted on the palette constants, because what matters is the pixels
    /// that reach the screen.
    #[test]
    fn the_cancel_cross_is_red_and_the_tick_beside_it_is_green() {
        use litecap_core::toolbar::{self, Item};

        let editor = Editor::new(Rect::new(0, 0, 400, 200), Rect::new(0, 0, 1000, 800));
        let layout = toolbar::layout(None, true);
        let (w, h) = (
            layout.width.ceil() as usize + 8,
            layout.height.ceil() as usize + 8,
        );
        let (context, pixels) = super::super::cg::owned_bitmap_context(w, h).expect("context");
        draw_toolbar(&context, &layout, Rect::new(0, 0, w as i32, h as i32), &editor);
        let image = super::super::cg::finish_bitmap(context, w, h, pixels).expect("bitmap");

        // The strongest ink inside a button, which for these two is the mark.
        let boldest = |item: Item| {
            let r = layout
                .buttons
                .iter()
                .find(|b| b.item == item)
                .expect("button")
                .rect;
            let mut best = ([0u8; 3], 0i32);
            for y in r.y as u32..(r.y + r.height) as u32 {
                for x in r.x as u32..(r.x + r.width) as u32 {
                    let Some(px) = image.pixel(x, y) else { continue };
                    let (r8, g8, b8) = (px[2] as i32, px[1] as i32, px[0] as i32);
                    // How far this pixel is from grey, in either direction.
                    let cast = (r8 - g8).abs().max((g8 - b8).abs());
                    if cast > best.1 {
                        best = ([px[2], px[1], px[0]], cast);
                    }
                }
            }
            best.0
        };

        let cancel = boldest(Item::Cancel);
        assert!(
            cancel[0] > 150 && cancel[1] < 110 && cancel[2] < 110,
            "the cancel cross is not red: {cancel:?}"
        );
        let copy = boldest(Item::Copy);
        assert!(
            copy[1] > 110 && copy[0] < 110,
            "the tick is not green: {copy:?}"
        );
    }

    #[test]
    fn a_mosaic_stroke_flattens_only_what_it_covers() {
        let bounds = Rect::new(0, 0, 200, 120);
        let frame = checkerboard(bounds, 200);
        let region = Rect::new(0, 0, 200, 120);

        let plain = compose(&frame, &Document::default(), region).unwrap();
        let mut doc = Document::default();
        doc.push(Shape::Mosaic {
            points: vec![Pt::new(30.0, 60.0), Pt::new(150.0, 60.0)],
            width: 20.0,
            block: 10.0,
        });
        let drawn = compose(&frame, &doc, region).unwrap();

        let under = changed_ratio(&plain, &drawn, 80, 110, 280, 130);
        assert!(under > 0.5, "the brush did not cover its own path: {under}");

        // Well away from the stroke, nothing moved.
        let elsewhere = changed_ratio(&plain, &drawn, 20, 10, 200, 40);
        assert_eq!(elsewhere, 0.0, "the mosaic leaked outside its stroke");

        // The result is flat where the brush went: a checkerboard averaged
        // over a block is uniform, so neighbouring pixels now match.
        let a = drawn.pixel(150, 120).unwrap();
        let b = drawn.pixel(151, 120).unwrap();
        assert_eq!(a, b, "the covered area is still detailed");
    }

    /// Catches an icon that draws nothing, or one that turns into a blob.
    ///
    /// Glyph icons are skipped: AppKit's text drawing wants the main thread,
    /// and the test harness does not run there.
    #[test]
    fn every_icon_draws_something_recognisable() {
        use litecap_core::icon;
        use litecap_core::toolbar::Item;

        let mut items: Vec<Item> = litecap_core::annotate::Tool::ALL
            .iter()
            .map(|t| Item::Tool(*t))
            .collect();
        items.extend([Item::Cancel, Item::Undo, Item::Beautify, Item::Save, Item::Copy]);

        const SIDE: usize = 40;
        for item in items {
            let paths = icon::toolbar_icon(item);
            if paths.iter().any(|p| matches!(p, icon::Path::Glyph(_))) {
                continue;
            }

            let (context, pixels) =
                super::super::cg::owned_bitmap_context(SIDE, SIDE).expect("context");
            draw_icon(
                &context,
                &paths,
                RectF::new(4.0, 4.0, 32.0, 32.0),
                Rgba::rgb(0xFF, 0xFF, 0xFF),
            );
            let image =
                super::super::cg::finish_bitmap(context, SIDE, SIDE, pixels).expect("bitmap");

            let inked = image
                .as_bytes()
                .chunks_exact(4)
                .filter(|px| px[0] > 40 || px[1] > 40 || px[2] > 40)
                .count();
            let total = SIDE * SIDE;
            assert!(
                inked > 40,
                "{item:?} drew almost nothing ({inked} of {total} pixels)"
            );
            assert!(
                inked < total * 6 / 10,
                "{item:?} filled its button ({inked} of {total} pixels)"
            );
        }
    }

    /// The bug this guards against showed up as the magnifier smearing a long
    /// trail across the screen: `clip` intersects with the context's *current
    /// path*, so a path left behind by earlier drawing widens the clip and
    /// lets the next paint escape the rectangle it was meant to stay in.
    #[test]
    fn a_clip_ignores_whatever_path_was_left_behind() {
        const SIDE: usize = 40;
        let (context, pixels) =
            super::super::cg::owned_bitmap_context(SIDE, SIDE).expect("context");

        // Something earlier — AppKit's text drawing, say — leaves a path
        // covering everything, and never consumes it.
        CGContext::add_rect(
            Some(&context),
            CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(40.0, 40.0)),
        );

        clipped(&context, Rect::new(4, 4, 8, 8), || {
            set_fill(&context, Rgba::rgb(0xFF, 0xFF, 0xFF), 1.0);
            CGContext::fill_rect(
                Some(&context),
                CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(40.0, 40.0)),
            );
        });

        let image = super::super::cg::finish_bitmap(context, SIDE, SIDE, pixels).expect("bitmap");
        let painted = image
            .as_bytes()
            .chunks_exact(4)
            .filter(|px| px[0] > 40 || px[1] > 40 || px[2] > 40)
            .count();
        assert_eq!(
            painted,
            8 * 8,
            "the fill escaped its clip and covered {painted} pixels"
        );
    }

    /// The magnifier has to actually magnify: draw it over a checkerboard and
    /// check the view is neither blank nor a copy of the unzoomed image.
    #[test]
    fn the_magnifier_shows_zoomed_pixels_and_marks_the_centre() {
        let bounds = Rect::new(0, 0, 400, 300);
        let frame = checkerboard(bounds, 200);
        let tile = &frame.tiles()[0];
        let image = super::super::cg::bgra_to_cgimage(&tile.image).expect("image");

        let (width, height) = (bounds.width as usize, bounds.height as usize);
        let (context, pixels) =
            super::super::cg::owned_bitmap_context(width, height).expect("context");
        apply_desktop_transform(&context, bounds, 1.0);

        let cursor = Point::new(200, 150);
        draw_loupe(
            &context,
            &image,
            bounds,
            cursor,
            bounds,
            loupe::Readout {
                sample: frame.sample(cursor),
                ..loupe::Readout::default()
            },
        );
        let out = super::super::cg::finish_bitmap(context, width, height, pixels).expect("bitmap");

        let lens = loupe::frame(cursor, bounds);
        let view = loupe::viewport(lens);

        // Inside the zoomed view: several distinct colours, and blocks far
        // larger than the one-pixel checks of the source.
        let mut colours = std::collections::HashSet::new();
        for y in (view.y + 8)..(view.bottom() - 8) {
            for x in (view.x + 8)..(view.right() - 8) {
                colours.insert(out.pixel(x as u32, y as u32).unwrap());
            }
        }
        assert!(
            colours.len() > 1,
            "the magnifier is blank ({} colours)",
            colours.len()
        );
        assert!(
            colours.len() < 40,
            "the magnifier is not magnifying: {} colours where a zoomed \
             checkerboard should show a handful",
            colours.len()
        );

        // The crosshair and the centre-pixel box are the only green things in
        // a grey checkerboard. Tested by hue rather than exact value, because
        // both are drawn anti-aliased and one of them is semi-transparent.
        let accent = (0..view.width)
            .flat_map(|dx| (0..view.height).map(move |dy| (dx, dy)))
            .filter(|(dx, dy)| {
                let px = out
                    .pixel((view.x + dx) as u32, (view.y + dy) as u32)
                    .unwrap();
                // BGRA: green clearly ahead of both red and blue.
                px[1] as i32 > px[2] as i32 + 20 && px[1] as i32 > px[0] as i32 + 20
            })
            .count();
        assert!(
            accent > 100,
            "no crosshair or centre box was drawn ({accent} green pixels)"
        );
    }

    #[test]
    fn an_empty_document_leaves_the_capture_untouched() {
        let bounds = Rect::new(0, 0, 64, 64);
        let frame = checkerboard(bounds, 100);
        let region = Rect::new(8, 8, 32, 32);

        let composed = compose(&frame, &Document::default(), region).unwrap();
        let cropped = frame.crop(region).unwrap();
        assert_eq!(composed.as_bytes(), cropped.as_bytes());
    }
}
