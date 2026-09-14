//! Anti-aliased drawing for the annotation editor.
//!
//! The selection overlay is plain GDI — blitting a frozen desktop and filling
//! rectangles is exactly what GDI is good at. Annotations are not: an ellipse
//! or a pen stroke drawn with GDI has hard, stepped edges, and a screenshot
//! tool whose arrows look worse than the screenshot is not finished.
//!
//! GDI+ draws anti-aliased geometry and text straight onto the same `HDC`, so
//! the two coexist in one back buffer with no compositing of our own. It ships
//! with Windows, needs no COM, and its flat C API maps cleanly onto safe
//! wrappers that free what they own.
//!
//! Everything here is a thin handle type. The drawing *decisions* — what a
//! rectangle looks like, where the toolbar sits — stay in `litecap-core`, shared
//! with macOS.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::HDC;
use windows_sys::Win32::Graphics::GdiPlus::{
    CombineModeReplace, FillModeAlternate, FontStyleBold, GdipCreateFont,
    GdipCreateFontFamilyFromName, GdipCreateFromHDC, GdipCreatePen1, GdipCreateSolidFill,
    GdipCreateStringFormat, GdipDeleteBrush, GdipDeleteFont, GdipDeleteFontFamily,
    GdipDeleteGraphics, GdipDeletePen, GdipDeleteStringFormat, GdipDrawEllipse, GdipDrawLines,
    GdipDrawRectangle, GdipDrawString, GdipFillEllipse, GdipFillPolygon, GdipFillRectangle,
    GdipMeasureString, GdipResetClip, GdipResetWorldTransform, GdipScaleWorldTransform,
    GdipSetClipRectI, GdipSetPenEndCap, GdipSetPenLineJoin, GdipSetPenStartCap,
    GdipSetSmoothingMode, GdipSetTextRenderingHint, GdipTranslateWorldTransform, GdiplusShutdown,
    GdiplusStartup, GdiplusStartupInput, GpBrush, GpFont, GpFontFamily, GpGraphics, GpPen,
    GpStringFormat, LineCapRound, LineJoinRound, MatrixOrderPrepend, PointF, RectF,
    SmoothingModeAntiAlias, TextRenderingHintClearTypeGridFit, UnitPixel,
};

use litecap_core::annotate::Rgba;

/// GDI+ has to be started once per process before anything below is called.
///
/// Held for the life of the process: starting and stopping it around each
/// capture would trade a one-off cost for a per-capture one, and the overlay
/// is the one place where latency is visible.
pub(crate) struct Runtime {
    token: usize,
}

impl Runtime {
    pub(crate) fn start() -> Option<Runtime> {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        let mut token: usize = 0;
        let mut output = unsafe { std::mem::zeroed() };
        let status = unsafe { GdiplusStartup(&mut token, &input, &mut output) };
        (status == 0).then_some(Runtime { token })
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe { GdiplusShutdown(self.token) };
    }
}

/// A surface to draw on, borrowed from a device context.
pub(crate) struct Canvas {
    graphics: *mut GpGraphics,
}

impl Canvas {
    /// Wrap a device context. Anti-aliasing on, because that is the entire
    /// reason this module exists.
    pub(crate) fn from_hdc(hdc: HDC) -> Option<Canvas> {
        let mut graphics: *mut GpGraphics = std::ptr::null_mut();
        let status = unsafe { GdipCreateFromHDC(hdc, &mut graphics) };
        if status != 0 || graphics.is_null() {
            return None;
        }
        unsafe {
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            GdipSetTextRenderingHint(graphics, TextRenderingHintClearTypeGridFit);
        }
        Some(Canvas { graphics })
    }

    /// Restrict drawing to `rect`, in client pixels.
    /// Scale everything drawn afterwards.
    ///
    /// This is a *world* transform rather than a multiplication applied at each
    /// call site, because it has to reach the things a call site cannot scale:
    /// pen widths and glyph sizes. A 2x display renders the finished image at
    /// twice the logical size, and an arrow whose shaft scaled but whose line
    /// weight did not would come out hairline-thin.
    pub(crate) fn scale(&self, factor: f32) {
        unsafe { GdipScaleWorldTransform(self.graphics, factor, factor, MatrixOrderPrepend) };
    }

    pub(crate) fn translate(&self, dx: f32, dy: f32) {
        unsafe { GdipTranslateWorldTransform(self.graphics, dx, dy, MatrixOrderPrepend) };
    }

    pub(crate) fn reset_transform(&self) {
        unsafe { GdipResetWorldTransform(self.graphics) };
    }

    pub(crate) fn clip(&self, x: i32, y: i32, width: i32, height: i32) {
        unsafe { GdipSetClipRectI(self.graphics, x, y, width, height, CombineModeReplace) };
    }

    pub(crate) fn reset_clip(&self) {
        unsafe { GdipResetClip(self.graphics) };
    }

    pub(crate) fn line(&self, pen: &Pen, points: &[PointF]) {
        if points.len() < 2 {
            return;
        }
        unsafe { GdipDrawLines(self.graphics, pen.pen, points.as_ptr(), points.len() as i32) };
    }

    pub(crate) fn rect(&self, pen: &Pen, x: f32, y: f32, width: f32, height: f32) {
        unsafe { GdipDrawRectangle(self.graphics, pen.pen, x, y, width, height) };
    }

    pub(crate) fn fill_rect(&self, brush: &Brush, x: f32, y: f32, width: f32, height: f32) {
        unsafe { GdipFillRectangle(self.graphics, brush.brush, x, y, width, height) };
    }

    pub(crate) fn ellipse(&self, pen: &Pen, x: f32, y: f32, width: f32, height: f32) {
        unsafe { GdipDrawEllipse(self.graphics, pen.pen, x, y, width, height) };
    }

    pub(crate) fn fill_ellipse(&self, brush: &Brush, x: f32, y: f32, width: f32, height: f32) {
        unsafe { GdipFillEllipse(self.graphics, brush.brush, x, y, width, height) };
    }

    pub(crate) fn fill_polygon(&self, brush: &Brush, points: &[PointF]) {
        if points.len() < 3 {
            return;
        }
        unsafe {
            GdipFillPolygon(
                self.graphics,
                brush.brush,
                points.as_ptr(),
                points.len() as i32,
                FillModeAlternate,
            )
        };
    }

    pub(crate) fn text(&self, text: &str, font: &Font, brush: &Brush, x: f32, y: f32) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let layout = RectF {
            X: x,
            Y: y,
            Width: 0.0,
            Height: 0.0,
        };
        unsafe {
            GdipDrawString(
                self.graphics,
                wide.as_ptr(),
                wide.len() as i32,
                font.font,
                &layout,
                font.format,
                brush.brush,
            )
        };
    }

    /// What [`Canvas::text`] would occupy, in pixels.
    pub(crate) fn measure(&self, text: &str, font: &Font) -> (f32, f32) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let layout = RectF {
            X: 0.0,
            Y: 0.0,
            Width: 4096.0,
            Height: 4096.0,
        };
        let mut bounds = RectF {
            X: 0.0,
            Y: 0.0,
            Width: 0.0,
            Height: 0.0,
        };
        let status = unsafe {
            GdipMeasureString(
                self.graphics,
                wide.as_ptr(),
                wide.len() as i32,
                font.font,
                &layout,
                font.format,
                &mut bounds,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status != 0 {
            return (0.0, 0.0);
        }
        (bounds.Width, bounds.Height)
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe { GdipDeleteGraphics(self.graphics) };
    }
}

pub(crate) struct Pen {
    pen: *mut GpPen,
}

impl Pen {
    /// A stroke with round caps and joins, which is what a drawing tool
    /// should look like: a pen stroke with mitred corners reads as a diagram.
    pub(crate) fn new(color: Rgba, width: f32) -> Option<Pen> {
        let mut pen: *mut GpPen = std::ptr::null_mut();
        let status = unsafe { GdipCreatePen1(argb(color), width.max(0.5), UnitPixel, &mut pen) };
        if status != 0 || pen.is_null() {
            return None;
        }
        unsafe {
            GdipSetPenStartCap(pen, LineCapRound);
            GdipSetPenEndCap(pen, LineCapRound);
            GdipSetPenLineJoin(pen, LineJoinRound);
        }
        Some(Pen { pen })
    }
}

impl Drop for Pen {
    fn drop(&mut self) {
        unsafe { GdipDeletePen(self.pen) };
    }
}

pub(crate) struct Brush {
    brush: *mut GpBrush,
}

impl Brush {
    pub(crate) fn new(color: Rgba) -> Option<Brush> {
        let mut brush: *mut c_void = std::ptr::null_mut();
        let status = unsafe { GdipCreateSolidFill(argb(color), &mut brush as *mut _ as *mut _) };
        if status != 0 || brush.is_null() {
            return None;
        }
        Some(Brush {
            brush: brush as *mut GpBrush,
        })
    }
}

impl Drop for Brush {
    fn drop(&mut self) {
        unsafe { GdipDeleteBrush(self.brush) };
    }
}

/// A font plus the string format it is drawn with; the two always travel
/// together, and neither is useful alone.
pub(crate) struct Font {
    family: *mut GpFontFamily,
    font: *mut GpFont,
    format: *mut GpStringFormat,
}

impl Font {
    /// `size` is in pixels, so text scales with the display the same way the
    /// annotations do.
    pub(crate) fn new(name: &str, size: f32) -> Option<Font> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut family: *mut GpFontFamily = std::ptr::null_mut();
        let status = unsafe {
            GdipCreateFontFamilyFromName(wide.as_ptr(), std::ptr::null_mut(), &mut family)
        };
        if status != 0 || family.is_null() {
            return None;
        }

        let mut font: *mut GpFont = std::ptr::null_mut();
        let status = unsafe { GdipCreateFont(family, size, FontStyleBold, UnitPixel, &mut font) };
        if status != 0 || font.is_null() {
            unsafe { GdipDeleteFontFamily(family) };
            return None;
        }

        let mut format: *mut GpStringFormat = std::ptr::null_mut();
        let status = unsafe { GdipCreateStringFormat(0, 0, &mut format) };
        if status != 0 || format.is_null() {
            unsafe {
                GdipDeleteFont(font);
                GdipDeleteFontFamily(family);
            }
            return None;
        }

        Some(Font {
            family,
            font,
            format,
        })
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            GdipDeleteStringFormat(self.format);
            GdipDeleteFont(self.font);
            GdipDeleteFontFamily(self.family);
        }
    }
}

/// LiteCap's colours are straight 8-bit sRGB; GDI+ wants them packed as ARGB.
fn argb(color: Rgba) -> u32 {
    (color.a as u32) << 24 | (color.r as u32) << 16 | (color.g as u32) << 8 | color.b as u32
}

pub(crate) fn point(x: f64, y: f64) -> PointF {
    PointF {
        X: x as f32,
        Y: y as f32,
    }
}

/// Unused today; kept so the signature of [`Canvas::from_hdc`] can grow a
/// window-relative variant without a second import list.
#[allow(dead_code)]
pub(crate) fn client_of(_hwnd: HWND) {}
