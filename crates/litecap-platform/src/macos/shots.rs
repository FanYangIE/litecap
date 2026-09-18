//! Off-screen renders of the overlay, for the pictures on the website.
//!
//! The overlay window sits at `NSScreenSaverWindowLevel`, and a screen capture
//! taken while it is up comes back with the desktop underneath and none of
//! LiteCap on top — the interface cannot be photographed from the outside. So
//! the scene is drawn a second time here, through the same `render` calls the
//! overlay itself uses, into a bitmap context instead of a window: every pixel
//! of the toolbar, the badge, the magnifier and the marks comes from the code
//! that paints them on a real capture.
//!
//! Behind the `shots` feature, so the shipped binary links none of it.

use litecap_core::annotate::Shape;
use litecap_core::editor::Editor;
use litecap_core::frame::{Frame, Tile};
use litecap_core::geom::{Point, Rect};
use litecap_core::image::Bgra8;
use litecap_core::loupe::{ColourFormat, Readout};
use litecap_core::selection::size_label;
use litecap_core::toolbar::{self, Item};
use litecap_core::i18n;

use objc2_app_kit::NSGraphicsContext;
use objc2_core_graphics::CGContext;

use super::cg;
use super::render::{self, MosaicCache};

/// Which half of the capture the picture is of.
pub enum Act {
    /// A rectangle being dragged out: border, live size, and the hint line
    /// that stands at the top of the screen until the drag begins.
    Selecting { region: Rect, hint: bool },
    /// A chosen region being marked up: crop frame, marks, toolbar.
    Editing {
        editor: Editor,
        /// Whether "send to a device" is turned on, which puts one more
        /// button in the toolbar and shifts the whole row.
        send: bool,
        /// The button the pointer is resting on, whose tooltip is shown.
        hovered: Option<Item>,
    },
}

/// One picture: a frozen desktop and what LiteCap is doing on top of it.
pub struct Scene {
    /// The desktop as the capture froze it. Its size in pixels is the scene's
    /// size in desktop units times `scale`.
    pub desktop: Bgra8,
    /// Pixels per desktop unit: 2.0 renders the scene as a Retina display
    /// would, which is what the site wants to serve.
    pub scale: f64,
    /// How far the surroundings are dimmed, 0.0..=1.0. `Config`'s default is
    /// 45%.
    pub dim: f64,
    pub act: Act,
    /// Where the magnifier is, if it is up.
    pub loupe: Option<Point>,
    pub colour_format: ColourFormat,
    /// Whether the magnifier shows the tick that follows pressing C.
    pub colour_copied: bool,
}

impl Scene {
    /// The desktop rectangle the picture covers, in desktop units.
    fn bounds(&self) -> Rect {
        Rect::new(
            0,
            0,
            (self.desktop.width() as f64 / self.scale).round() as i32,
            (self.desktop.height() as f64 / self.scale).round() as i32,
        )
    }
}

/// Draw the scene. The result is the whole desktop at `scale`, ready to be
/// written out as a PNG.
pub fn render(scene: Scene) -> Option<Bgra8> {
    let bounds = scene.bounds();
    let width_px = scene.desktop.width() as usize;
    let height_px = scene.desktop.height() as usize;

    let frame = Frame::new(vec![Tile {
        bounds,
        pixel_scale_percent: (scene.scale * 100.0).round() as u32,
        image: scene.desktop,
    }]);
    let tile = frame.single_tile()?;
    let image = cg::bgra_to_cgimage(&tile.image)?;

    let (context, pixels) = cg::owned_bitmap_context(width_px, height_px)?;
    // AppKit draws text into whatever `NSGraphicsContext` is current, not into
    // the `CGContext` the renderer passes around. On screen the view's
    // `drawRect:` has already set one; without this, every label here — the
    // size badge, the numbers in the counters, the magnifier's readout —
    // silently draws nothing.
    let graphics = NSGraphicsContext::graphicsContextWithCGContext_flipped(&context, false);
    NSGraphicsContext::setCurrentContext(Some(&graphics));

    CGContext::save_g_state(Some(&context));
    render::apply_desktop_transform(&context, bounds, scene.scale);

    // The frozen desktop, then the wash of black over it. Same two calls, same
    // order, as `overlay::draw_screen`.
    render::draw_image(&context, &image, bounds);
    render::fill(&context, bounds, render::SHADE, scene.dim);

    match &scene.act {
        Act::Selecting { region, hint } => {
            if *hint {
                render::draw_hint(&context, bounds, bounds);
            }
            render::clipped(&context, *region, || {
                render::draw_image(&context, &image, bounds);
            });
            render::draw_selection_border(&context, *region);
            render::draw_badge(&context, &size_label(*region), *region, bounds, bounds);
        }
        Act::Editing {
            editor,
            send,
            hovered,
        } => {
            let mosaic = mosaic_cache(&frame, editor);
            render::clipped(&context, editor.region, || {
                render::draw_image(&context, &image, bounds);
            });
            render::draw_document(
                &context,
                &editor.doc,
                editor.preview(),
                editor.region,
                mosaic.as_ref(),
                None,
            );
            render::draw_crop_frame(&context, editor.region);
            if let Some(shape) = editor.selected_shape() {
                render::draw_shape_handles(&context, shape);
            }
            render::draw_badge(
                &context,
                &size_label(editor.region),
                editor.region,
                bounds,
                bounds,
            );
            let layout = toolbar::layout(editor.tool, *send);
            let origin = toolbar::place(&layout, editor.region, bounds);
            render::draw_toolbar(&context, &layout, toolbar::frame(&layout, origin), editor);
            if let Some(item) = *hovered {
                if let Some(button) = toolbar::button_rect(&layout, origin, item) {
                    render::draw_tooltip(
                        &context,
                        item.tooltip(editor.tool, i18n::current()),
                        button,
                        bounds,
                        bounds,
                    );
                }
            }
        }
    }

    if let Some(cursor) = scene.loupe {
        render::draw_loupe(
            &context,
            &image,
            bounds,
            cursor,
            bounds,
            Readout {
                sample: frame.sample(cursor),
                format: scene.colour_format,
                copied: scene.colour_copied,
            },
        );
    }

    CGContext::restore_g_state(Some(&context));
    NSGraphicsContext::setCurrentContext(None);
    drop(graphics);
    cg::finish_bitmap(context, width_px, height_px, pixels)
}

/// The pixelated copies a mosaic stroke reveals, built the way the overlay
/// builds them in `refresh_mosaic`.
fn mosaic_cache(frame: &Frame, editor: &Editor) -> Option<MosaicCache> {
    let blocks: Vec<f64> = editor
        .doc
        .shapes()
        .iter()
        .filter_map(|shape| match shape {
            Shape::Mosaic { block, .. } => Some(*block),
            _ => None,
        })
        .collect();
    if blocks.is_empty() {
        return None;
    }

    let scale = frame.output_scale_for(editor.region) as f64 / 100.0;
    let crop = frame.crop(editor.region)?;
    let mut cache = MosaicCache::new(editor.region);
    for block in blocks {
        let key = block.round().max(1.0) as u32;
        if cache.contains(key) {
            continue;
        }
        let block_px = (block * scale).round().max(1.0) as u32;
        if let Some(image) = cg::bgra_to_cgimage(&crop.pixelated(block_px)) {
            cache.insert(key, image);
        }
    }
    Some(cache)
}

/// How wide and tall the platform lays a string out, which is what a text mark
/// has to store: only the platform can measure a font.
pub fn measure(text: &str, style: litecap_core::annotate::Style) -> (f64, f64) {
    render::measure_text(text, style)
}
