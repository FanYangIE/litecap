//! A minimal 32-bit pixel buffer plus the two encodings LiteCap needs.
//!
//! LiteCap never decodes images and never touches files it did not create, so the
//! whole image story is: hold what the compositor gave us, crop it, darken a
//! copy for the overlay, and hand out a DIB (for the Windows clipboard) or a
//! PNG (for the clipboard's `PNG` format and for "Save as").

use std::fmt;

/// Bytes per pixel in a [`Bgra8`] buffer.
pub const BPP: usize = 4;

/// A top-down, tightly packed BGRA8 buffer.
///
/// BGRA top-down is what `GetDIBits` hands back for a negative-height DIB
/// section, so the Windows capture path needs no conversion at all.
#[derive(Clone, PartialEq, Eq)]
pub struct Bgra8 {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ImageError {
    /// Width or height was zero.
    Empty,
    /// The buffer length did not match `width * height * 4`.
    BadLength { expected: usize, got: usize },
    /// Dimensions overflowed `usize`.
    TooLarge,
    /// The PNG encoder failed.
    Encode(String),
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageError::Empty => write!(f, "image has zero width or height"),
            ImageError::BadLength { expected, got } => {
                write!(f, "buffer length {got} does not match expected {expected}")
            }
            ImageError::TooLarge => write!(f, "image dimensions are too large"),
            ImageError::Encode(e) => write!(f, "png encoding failed: {e}"),
        }
    }
}

impl std::error::Error for ImageError {}

impl fmt::Debug for Bgra8 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bgra8")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.pixels.len())
            .finish()
    }
}

impl Bgra8 {
    /// Wrap raw BGRA bytes. The buffer must be tightly packed and top-down.
    pub fn from_raw(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self, ImageError> {
        if width == 0 || height == 0 {
            return Err(ImageError::Empty);
        }
        let expected = byte_len(width, height).ok_or(ImageError::TooLarge)?;
        if pixels.len() != expected {
            return Err(ImageError::BadLength {
                expected,
                got: pixels.len(),
            });
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// An opaque black buffer, used as a safe fallback when capture fails.
    pub fn black(width: u32, height: u32) -> Result<Self, ImageError> {
        let len = byte_len(width, height).ok_or(ImageError::TooLarge)?;
        if len == 0 {
            return Err(ImageError::Empty);
        }
        let mut pixels = vec![0u8; len];
        for px in pixels.chunks_exact_mut(BPP) {
            px[3] = 0xFF;
        }
        Self::from_raw(width, height, pixels)
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.pixels
    }

    pub fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    fn offset(&self, x: u32, y: u32) -> usize {
        (y as usize * self.width as usize + x as usize) * BPP
    }

    /// The BGRA pixel at `(x, y)`, or `None` when out of bounds.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let o = self.offset(x, y);
        Some([
            self.pixels[o],
            self.pixels[o + 1],
            self.pixels[o + 2],
            self.pixels[o + 3],
        ])
    }

    /// Copy a sub-rectangle, given in *image* coordinates.
    ///
    /// The rectangle is clipped to the image; `None` means it fell entirely
    /// outside, which is what a zero-area selection at the desktop edge does.
    pub fn crop(&self, rect: crate::geom::Rect) -> Option<Bgra8> {
        let bounds = crate::geom::Rect::new(0, 0, self.width as i32, self.height as i32);
        let r = rect.intersect(&bounds)?;
        let (w, h) = (r.width as u32, r.height as u32);
        let row_bytes = w as usize * BPP;
        let mut out = Vec::with_capacity(row_bytes * h as usize);
        for y in 0..h {
            let start = self.offset(r.x as u32, r.y as u32 + y);
            out.extend_from_slice(&self.pixels[start..start + row_bytes]);
        }
        Bgra8::from_raw(w, h, out).ok()
    }

    /// A darkened copy used as the overlay backdrop.
    ///
    /// `percent` is how much light to remove: 0 leaves the image untouched,
    /// 100 makes it black. Alpha is forced opaque because the overlay window
    /// paints this buffer directly.
    pub fn dimmed(&self, percent: u8) -> Bgra8 {
        let keep = 100u32.saturating_sub(percent.min(100) as u32);
        let mut out = self.pixels.clone();
        for px in out.chunks_exact_mut(BPP) {
            px[0] = (px[0] as u32 * keep / 100) as u8;
            px[1] = (px[1] as u32 * keep / 100) as u8;
            px[2] = (px[2] as u32 * keep / 100) as u8;
            px[3] = 0xFF;
        }
        Bgra8 {
            width: self.width,
            height: self.height,
            pixels: out,
        }
    }

    /// Force every pixel opaque.
    ///
    /// `BitBlt` from the desktop leaves the alpha channel undefined; apps that
    /// read a 32-bit DIB would otherwise show a fully transparent image.
    pub fn make_opaque(&mut self) {
        for px in self.pixels.chunks_exact_mut(BPP) {
            px[3] = 0xFF;
        }
    }

    /// A pixelated copy, for the mosaic tool.
    ///
    /// Whole-image rather than per-stroke on purpose: the renderer builds this
    /// once and then clips it to whatever the user has brushed, which keeps a
    /// long mosaic stroke as cheap as a short one and makes the preview and
    /// the exported file identical by construction.
    ///
    /// Each block takes the mean of the pixels it covers, so the result is
    /// stable — brushing the same area twice cannot darken it.
    pub fn pixelated(&self, block: u32) -> Bgra8 {
        let block = block.max(1);
        let mut out = self.pixels.clone();
        let width = self.width as usize;
        let height = self.height as usize;
        let step = block as usize;

        for top in (0..height).step_by(step) {
            let bottom = (top + step).min(height);
            for left in (0..width).step_by(step) {
                let right = (left + step).min(width);

                let mut sum = [0u64; 3];
                let count = ((right - left) * (bottom - top)) as u64;
                for y in top..bottom {
                    let row = y * width;
                    for x in left..right {
                        let o = (row + x) * BPP;
                        sum[0] += self.pixels[o] as u64;
                        sum[1] += self.pixels[o + 1] as u64;
                        sum[2] += self.pixels[o + 2] as u64;
                    }
                }
                let mean = [
                    (sum[0] / count) as u8,
                    (sum[1] / count) as u8,
                    (sum[2] / count) as u8,
                ];
                for y in top..bottom {
                    let row = y * width;
                    for x in left..right {
                        let o = (row + x) * BPP;
                        out[o] = mean[0];
                        out[o + 1] = mean[1];
                        out[o + 2] = mean[2];
                        out[o + 3] = 0xFF;
                    }
                }
            }
        }

        Bgra8 {
            width: self.width,
            height: self.height,
            pixels: out,
        }
    }

    /// Best-effort scrub of pixel data once a capture is no longer needed.
    ///
    /// Not a security guarantee (the OS may have copied pages elsewhere), but
    /// it keeps a cancelled capture from lingering in a long-lived allocation.
    /// Copy pixels from `source` wherever a round brush of diameter `width`,
    /// swept along `points`, covers them.
    ///
    /// This is how a mosaic stroke is applied: `source` is a pixelated copy of
    /// the same image, and the brush decides which of its pixels replace the
    /// original. Coordinates are in this image's own pixels.
    ///
    /// Done here, on pixels, rather than by clipping to a widened path in the
    /// platform layer -- that is what Windows did first, and `BeginPath` /
    /// `WidenPath` / `PathToRegion` silently produced nothing on a memory DC,
    /// which cost a round trip through a virtual machine to discover. Pixels
    /// have a test.
    pub fn stamp_along(&mut self, source: &Bgra8, points: &[(f64, f64)], width: f64) {
        if points.is_empty() || source.width() != self.width || source.height() != self.height {
            return;
        }
        let radius = (width / 2.0).max(0.5);
        let r2 = radius * radius;
        // A single tap still leaves a dot: treat it as a segment of zero length.
        let segments: Vec<((f64, f64), (f64, f64))> = if points.len() == 1 {
            vec![(points[0], points[0])]
        } else {
            points.windows(2).map(|w| (w[0], w[1])).collect()
        };

        for (a, b) in segments {
            let min_x = ((a.0.min(b.0) - radius).floor().max(0.0)) as u32;
            let max_x =
                ((a.0.max(b.0) + radius).ceil().min(self.width as f64 - 1.0)).max(0.0) as u32;
            let min_y = ((a.1.min(b.1) - radius).floor().max(0.0)) as u32;
            let max_y =
                ((a.1.max(b.1) + radius).ceil().min(self.height as f64 - 1.0)).max(0.0) as u32;

            let dx = b.0 - a.0;
            let dy = b.1 - a.1;
            let len2 = dx * dx + dy * dy;

            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    let px = x as f64 + 0.5;
                    let py = y as f64 + 0.5;
                    // Distance from the pixel centre to the segment.
                    let t = if len2 > 0.0 {
                        (((px - a.0) * dx + (py - a.1) * dy) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let cx = a.0 + dx * t;
                    let cy = a.1 + dy * t;
                    if (px - cx).powi(2) + (py - cy).powi(2) <= r2 {
                        let o = ((y * self.width + x) * BPP as u32) as usize;
                        self.pixels[o..o + BPP].copy_from_slice(&source.pixels[o..o + BPP]);
                    }
                }
            }
        }
    }

    pub fn wipe(&mut self) {
        self.pixels.fill(0);
        self.pixels.shrink_to_fit();
    }

    /// Encode as a packed DIB: `BITMAPINFOHEADER` followed by bottom-up 24-bit
    /// rows. This is the payload for the `CF_DIB` clipboard format.
    ///
    /// 24-bit is deliberate. A 32-bit `BI_RGB` DIB has an ambiguous alpha byte
    /// that older Office/Win32 apps render as fully transparent; screenshots
    /// have no transparency to preserve, so the compatible encoding wins.
    pub fn to_dib_bgr24(&self) -> Vec<u8> {
        let stride = dib_stride_24(self.width);
        let image_size = stride * self.height as usize;
        let mut out = Vec::with_capacity(BITMAPINFOHEADER_SIZE + image_size);

        out.extend_from_slice(&(BITMAPINFOHEADER_SIZE as u32).to_le_bytes()); // biSize
        out.extend_from_slice(&(self.width as i32).to_le_bytes()); // biWidth
        out.extend_from_slice(&(self.height as i32).to_le_bytes()); // biHeight (+ => bottom-up)
        out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
        out.extend_from_slice(&24u16.to_le_bytes()); // biBitCount
        out.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
        out.extend_from_slice(&(image_size as u32).to_le_bytes()); // biSizeImage
        out.extend_from_slice(&PELS_PER_METER_96DPI.to_le_bytes()); // biXPelsPerMeter
        out.extend_from_slice(&PELS_PER_METER_96DPI.to_le_bytes()); // biYPelsPerMeter
        out.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
        out.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

        for y in (0..self.height).rev() {
            let row = self.offset(0, y);
            let mut written = 0usize;
            for x in 0..self.width as usize {
                let o = row + x * BPP;
                out.extend_from_slice(&self.pixels[o..o + 3]); // B, G, R
                written += 3;
            }
            out.extend(std::iter::repeat_n(0u8, stride - written));
        }
        out
    }

    /// Encode as an 8-bit RGB PNG.
    /// Encode as PNG **with** the alpha channel.
    ///
    /// [`to_png`](Self::to_png) drops it, which is right for a screenshot —
    /// every pixel is opaque and the file is a quarter smaller. It is wrong
    /// for an icon: the corners outside a rounded tile are transparent, and
    /// writing them as RGB turns them black. Both icon writers used `to_png`,
    /// so every shipped .ico and .icns carried a black square behind the tile.
    pub fn to_png_rgba(&self) -> Result<Vec<u8>, ImageError> {
        let mut rgba = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        for px in self.pixels.chunks_exact(BPP) {
            rgba.push(px[2]);
            rgba.push(px[1]);
            rgba.push(px[0]);
            rgba.push(px[3]);
        }

        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|e| ImageError::Encode(e.to_string()))?;
            writer
                .write_image_data(&rgba)
                .map_err(|e| ImageError::Encode(e.to_string()))?;
            writer
                .finish()
                .map_err(|e| ImageError::Encode(e.to_string()))?;
        }
        Ok(out)
    }

    pub fn to_png(&self) -> Result<Vec<u8>, ImageError> {
        let mut rgb = Vec::with_capacity(self.width as usize * self.height as usize * 3);
        for px in self.pixels.chunks_exact(BPP) {
            rgb.push(px[2]);
            rgb.push(px[1]);
            rgb.push(px[0]);
        }

        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|e| ImageError::Encode(e.to_string()))?;
            writer
                .write_image_data(&rgb)
                .map_err(|e| ImageError::Encode(e.to_string()))?;
            writer
                .finish()
                .map_err(|e| ImageError::Encode(e.to_string()))?;
        }
        Ok(out)
    }
}

/// Size of a `BITMAPINFOHEADER`.
pub const BITMAPINFOHEADER_SIZE: usize = 40;

/// 96 DPI expressed in pixels per meter, as Windows writes it into DIBs.
const PELS_PER_METER_96DPI: i32 = 3780;

/// Row stride of a 24-bit DIB: rows are padded to a 4-byte boundary.
pub fn dib_stride_24(width: u32) -> usize {
    ((width as usize * 3) + 3) & !3
}

fn byte_len(width: u32, height: u32) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(BPP)
}

#[cfg(test)]
mod tests {
    /// The distinction the icon writers got wrong: RGB flattens a transparent
    /// corner to black, RGBA keeps it.
    #[test]
    fn rgba_encoding_keeps_transparency_and_rgb_does_not() {
        let mut px = vec![0u8; 4 * 4];
        // One opaque green pixel; the other three stay fully transparent.
        px[0..4].copy_from_slice(&[0x4A, 0x9E, 0x2E, 0xFF]);
        let image = super::Bgra8::from_raw(2, 2, px).unwrap();

        let rgba = image.to_png_rgba().unwrap();
        let rgb = image.to_png().unwrap();
        assert!(!rgba.is_empty() && !rgb.is_empty());

        let decode = |bytes: &[u8]| {
            let decoder = png::Decoder::new(std::io::Cursor::new(bytes.to_vec()));
            let mut reader = decoder.read_info().unwrap();
            let mut buf = vec![0; reader.output_buffer_size()];
            let info = reader.next_frame(&mut buf).unwrap();
            (info.color_type, buf)
        };
        let (kind, buf) = decode(&rgba);
        assert_eq!(kind, png::ColorType::Rgba);
        // The last pixel was transparent and must still be.
        assert_eq!(buf[buf.len() - 1], 0, "alpha was dropped");

        let (kind, _) = decode(&rgb);
        assert_eq!(kind, png::ColorType::Rgb, "to_png must stay opaque RGB");
    }

    use super::*;
    use crate::geom::Rect;

    /// 2x2: red, green / blue, white (BGRA, alpha garbage on purpose).
    fn sample() -> Bgra8 {
        Bgra8::from_raw(
            2,
            2,
            vec![
                0, 0, 255, 0, // red
                0, 255, 0, 0, // green
                255, 0, 0, 0, // blue
                255, 255, 255, 0, // white
            ],
        )
        .unwrap()
    }

    #[test]
    fn rejects_mismatched_buffers() {
        assert_eq!(
            Bgra8::from_raw(2, 2, vec![0; 4]),
            Err(ImageError::BadLength {
                expected: 16,
                got: 4
            })
        );
        assert_eq!(Bgra8::from_raw(0, 5, vec![]), Err(ImageError::Empty));
    }

    #[test]
    fn crop_takes_the_right_pixels() {
        let img = sample();
        let c = img.crop(Rect::new(1, 0, 1, 2)).unwrap();
        assert_eq!((c.width(), c.height()), (1, 2));
        assert_eq!(c.pixel(0, 0).unwrap()[..3], [0, 255, 0]); // green
        assert_eq!(c.pixel(0, 1).unwrap()[..3], [255, 255, 255]); // white
    }

    #[test]
    fn crop_clips_to_the_image_and_never_panics() {
        let img = sample();
        let c = img.crop(Rect::new(-5, -5, 100, 100)).unwrap();
        assert_eq!((c.width(), c.height()), (2, 2));
        assert!(img.crop(Rect::new(50, 50, 10, 10)).is_none());
        assert!(img.crop(Rect::new(0, 0, 0, 0)).is_none());
    }

    #[test]
    fn dimmed_darkens_and_forces_opacity() {
        let d = sample().dimmed(60);
        assert_eq!(d.pixel(0, 0).unwrap(), [0, 0, 102, 255]);
        assert_eq!(d.pixel(1, 1).unwrap(), [102, 102, 102, 255]);
        assert_eq!(
            sample().dimmed(0).pixel(1, 1).unwrap(),
            [255, 255, 255, 255]
        );
        assert_eq!(sample().dimmed(100).pixel(1, 1).unwrap(), [0, 0, 0, 255]);
    }

    #[test]
    fn make_opaque_fixes_bitblt_alpha() {
        let mut img = sample();
        assert_eq!(img.pixel(0, 0).unwrap()[3], 0);
        img.make_opaque();
        assert!((0..2).all(|y| (0..2).all(|x| img.pixel(x, y).unwrap()[3] == 0xFF)));
    }

    #[test]
    fn dib_header_is_well_formed() {
        let dib = sample().to_dib_bgr24();
        let hdr = &dib[..BITMAPINFOHEADER_SIZE];
        let u32_at = |o: usize| u32::from_le_bytes(hdr[o..o + 4].try_into().unwrap());
        let u16_at = |o: usize| u16::from_le_bytes(hdr[o..o + 2].try_into().unwrap());
        assert_eq!(u32_at(0), 40); // biSize
        assert_eq!(u32_at(4), 2); // biWidth
        assert_eq!(u32_at(8), 2); // biHeight, positive => bottom-up
        assert_eq!(u16_at(12), 1); // biPlanes
        assert_eq!(u16_at(14), 24); // biBitCount
        assert_eq!(u32_at(16), 0); // BI_RGB
        assert_eq!(u32_at(20) as usize, dib.len() - BITMAPINFOHEADER_SIZE);
    }

    #[test]
    fn dib_rows_are_bottom_up_and_padded() {
        // 1x2 image: rows must appear in reverse and be padded to 4 bytes.
        let img = Bgra8::from_raw(1, 2, vec![1, 2, 3, 0, 4, 5, 6, 0]).unwrap();
        let dib = img.to_dib_bgr24();
        let px = &dib[BITMAPINFOHEADER_SIZE..];
        assert_eq!(dib_stride_24(1), 4);
        assert_eq!(px, &[4, 5, 6, 0, 1, 2, 3, 0]);
    }

    #[test]
    fn dib_stride_matches_windows_rules() {
        assert_eq!(dib_stride_24(1), 4);
        assert_eq!(dib_stride_24(2), 8);
        assert_eq!(dib_stride_24(4), 12);
        assert_eq!(dib_stride_24(1920), 5760);
    }

    #[test]
    fn png_roundtrips_to_the_original_pixels() {
        let img = sample();
        let bytes = img.to_png().unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");

        let decoder = png::Decoder::new(bytes.as_slice());
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 2));
        assert_eq!(info.color_type, png::ColorType::Rgb);
        // BGRA red -> RGB red, etc.
        assert_eq!(
            &buf[..info.buffer_size()],
            &[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]
        );
    }

    #[test]
    fn pixelation_averages_each_block() {
        // 2x2 image, one 2x2 block: every pixel becomes the mean.
        let img = sample();
        let flat = img.pixelated(2);
        // Blue, green and red channels of red/green/blue/white, averaged.
        let mean: [u8; 3] = [(510u32 / 4) as u8, (510u32 / 4) as u8, (510u32 / 4) as u8];
        for y in 0..2 {
            for x in 0..2 {
                let px = flat.pixel(x, y).unwrap();
                assert_eq!(&px[..3], &mean[..], "at {x},{y}");
                assert_eq!(px[3], 0xFF);
            }
        }
    }

    #[test]
    fn pixelation_is_idempotent() {
        // Brushing the same area twice must not keep darkening it.
        let img = sample();
        let once = img.pixelated(2);
        let twice = once.pixelated(2);
        assert_eq!(once.as_bytes(), twice.as_bytes());
    }

    #[test]
    fn pixelation_handles_a_partial_block_at_the_edge() {
        // 3x1 with a block of 2: the last block covers a single pixel.
        let img = Bgra8::from_raw(3, 1, vec![10, 10, 10, 0, 20, 20, 20, 0, 90, 90, 90, 0]).unwrap();
        let flat = img.pixelated(2);
        assert_eq!(flat.pixel(0, 0).unwrap()[..3], [15, 15, 15]);
        assert_eq!(flat.pixel(1, 0).unwrap()[..3], [15, 15, 15]);
        assert_eq!(flat.pixel(2, 0).unwrap()[..3], [90, 90, 90]);
    }

    #[test]
    fn a_zero_block_does_not_divide_by_zero() {
        let img = sample();
        let flat = img.pixelated(0);
        // Treated as a block of one, i.e. unchanged apart from opaque alpha.
        assert_eq!(flat.pixel(0, 0).unwrap(), [0, 0, 255, 0xFF]);
    }

    #[test]
    fn pixelation_preserves_the_image_size() {
        let img = Bgra8::black(37, 19).unwrap();
        let flat = img.pixelated(8);
        assert_eq!((flat.width(), flat.height()), (37, 19));
    }

    #[test]
    fn wipe_clears_pixels() {
        let mut img = sample();
        img.wipe();
        assert!(img.as_bytes().iter().all(|b| *b == 0));
    }

    #[test]
    fn black_is_opaque() {
        let img = Bgra8::black(3, 3).unwrap();
        assert_eq!(img.pixel(2, 2).unwrap(), [0, 0, 0, 255]);
    }

    /// The failure this replaced: a fast drag samples few points, and anything
    /// that stamps one blob per point draws a dotted line where the user drew
    /// a continuous one. Two points far apart must still leave a solid band.
    #[test]
    fn a_stroke_between_two_distant_points_is_continuous() {
        let mut base = Bgra8::black(100, 40).unwrap();
        let mut source = Bgra8::black(100, 40).unwrap();
        for p in source.as_bytes_mut().chunks_exact_mut(BPP) {
            p.copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        }
        base.stamp_along(&source, &[(10.0, 20.0), (90.0, 20.0)], 8.0);
        // Every pixel along the centre line, end to end, must have been copied.
        for x in 10..=90 {
            assert_eq!(
                base.pixel(x, 20),
                Some([0xFF, 0xFF, 0xFF, 0xFF]),
                "gap at x={x}"
            );
        }
        // And the brush has a width: 6 above the line is inside, 20 is not.
        assert_eq!(base.pixel(50, 17), Some([0xFF, 0xFF, 0xFF, 0xFF]));
        assert_eq!(base.pixel(50, 0), Some([0, 0, 0, 0xFF]));
    }

    #[test]
    fn a_single_tap_still_leaves_a_dot() {
        let mut base = Bgra8::black(40, 40).unwrap();
        let mut source = Bgra8::black(40, 40).unwrap();
        for p in source.as_bytes_mut().chunks_exact_mut(BPP) {
            p.copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        }
        base.stamp_along(&source, &[(20.0, 20.0)], 10.0);
        assert_eq!(base.pixel(20, 20), Some([0xFF, 0xFF, 0xFF, 0xFF]));
        assert_eq!(base.pixel(20, 0), Some([0, 0, 0, 0xFF]));
    }
}
