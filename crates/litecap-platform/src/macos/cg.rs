//! Core Graphics bitmap plumbing.
//!
//! Two conversions, both going through a bitmap context whose format we choose
//! ourselves. That is what makes the rest of the macOS code able to ignore
//! whatever pixel format the compositor happened to produce.

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreateImage, CGBitmapContextGetData, CGBitmapInfo, CGColorSpace, CGContext,
    CGImage, CGImageAlphaInfo,
};

use litecap_core::image::{Bgra8, BPP};

/// `kCGImageAlphaNoneSkipFirst | kCGBitmapByteOrder32Little`.
///
/// On a little-endian machine that word order puts the bytes in memory as
/// B, G, R, unused — exactly [`Bgra8`]'s layout, so redrawing through a bitmap
/// context doubles as the format conversion.
#[allow(deprecated)]
fn bitmap_info() -> u32 {
    CGImageAlphaInfo::NoneSkipFirst.0 | CGBitmapInfo::ByteOrder32Little.0
}

extern "C-unwind" {
    /// Not exposed by `objc2-core-graphics`; its modern replacements do not
    /// let a caller pick the buffer, and passing `NULL` lets Core Graphics own
    /// the allocation, which is what image ownership needs.
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: Option<&CGColorSpace>,
        bitmap_info: u32,
    ) -> Option<NonNull<CGContext>>;
}

fn bitmap_context(data: *mut c_void, width: usize, height: usize) -> Option<CFRetained<CGContext>> {
    // Device RGB rather than the display's own profile: LiteCap writes untagged
    // PNGs, and an untagged file is read as sRGB everywhere. Carrying a P3
    // display's numbers without its profile would silently shift every colour.
    let space = CGColorSpace::new_device_rgb()?;
    let context = unsafe {
        CGBitmapContextCreate(
            data,
            width,
            height,
            8,
            width.checked_mul(BPP)?,
            Some(&space),
            bitmap_info(),
        )
    }?;
    Some(unsafe { CFRetained::from_raw(context) })
}

/// Decode any `CGImage` into LiteCap's pixel layout.
pub(crate) fn cgimage_to_bgra(image: &CGImage) -> Option<Bgra8> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    if width == 0 || height == 0 {
        return None;
    }

    let mut pixels = vec![0u8; width.checked_mul(height)?.checked_mul(BPP)?];
    let context = bitmap_context(pixels.as_mut_ptr() as *mut c_void, width, height)?;

    CGContext::draw_image(
        Some(&context),
        CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(width as f64, height as f64),
        ),
        Some(image),
    );
    // Release the context before the buffer is handed to `Bgra8`, so nothing
    // holds a second reference to those bytes.
    drop(context);

    let mut out = Bgra8::from_raw(width as u32, height as u32, pixels).ok()?;
    // The skipped alpha byte is undefined; clipboard and PNG both want opaque.
    out.make_opaque();
    Some(out)
}

/// A bitmap context LiteCap draws into, plus the buffer behind it.
///
/// The buffer is a plain `Vec` rather than a Core Graphics allocation so the
/// finished pixels can be handed to [`Bgra8`] without another copy. Moving the
/// returned `Vec` does not move its heap allocation, so the context's pointer
/// stays valid.
pub(crate) fn owned_bitmap_context(
    width: usize,
    height: usize,
) -> Option<(CFRetained<CGContext>, Vec<u8>)> {
    let mut pixels = vec![0u8; width.checked_mul(height)?.checked_mul(BPP)?];
    let context = bitmap_context(pixels.as_mut_ptr() as *mut c_void, width, height)?;
    Some((context, pixels))
}

/// Release the context and take its pixels.
///
/// The context is dropped first so nothing holds a second reference to the
/// bytes once they belong to the image.
pub(crate) fn finish_bitmap(
    context: CFRetained<CGContext>,
    width: usize,
    height: usize,
    pixels: Vec<u8>,
) -> Option<Bgra8> {
    drop(context);
    let mut out = Bgra8::from_raw(width as u32, height as u32, pixels).ok()?;
    out.make_opaque();
    Some(out)
}

/// Wrap LiteCap's pixels back up as a `CGImage` the overlay can draw.
///
/// Core Graphics allocates the backing store (`data` is null) so the resulting
/// image owns its bytes and outliving the source `Bgra8` is safe.
pub(crate) fn bgra_to_cgimage(image: &Bgra8) -> Option<CFRetained<CGImage>> {
    let width = image.width() as usize;
    let height = image.height() as usize;
    let context = bitmap_context(std::ptr::null_mut(), width, height)?;

    let destination = CGBitmapContextGetData(Some(&context));
    if destination.is_null() {
        return None;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(
            image.as_bytes().as_ptr(),
            destination as *mut u8,
            image.as_bytes().len(),
        );
    }
    CGBitmapContextCreateImage(Some(&context))
}
