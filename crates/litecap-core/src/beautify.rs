//! Putting a capture on a background, so it can be posted as it is.
//!
//! A raw screenshot is a rectangle of someone's screen with a hard edge. On a
//! blog, in a slide, in a chat window it reads as an accident — the crop lands
//! flush against whatever is behind it and there is nothing to say where the
//! picture starts. Padding, a rounded corner and a shadow are what turn it
//! into something deliberate, and they are the difference between a capture
//! people paste and a capture people re-take in a different tool.
//!
//! Everything here is arithmetic on a [`Bgra8`], which is what makes this the
//! right place for it: both platforms compose the same way, both call this,
//! and a unit test can check the result without a screen.
//!
//! Two things are deliberately not offered:
//!
//! * **A colour picker.** The background is derived from the capture's own
//!   edges, so it belongs to the picture instead of being a decision the user
//!   has to make on every screenshot. A wrong-looking background is a bug in
//!   the derivation, not a setting the user forgot to change.
//! * **Sizes in points.** Padding is a fraction of the capture, so the same
//!   switch produces the same proportions from a 200-pixel crop and a 5K one.

use crate::image::{Bgra8, ImageError};

/// How much air goes around the capture, as a fraction of its longer side.
const PADDING_RATIO: f64 = 0.055;
/// Padding stays inside this range whatever the capture's size.
///
/// Without a floor, a small crop gets a border too thin to read as one; without
/// a ceiling, a 5K capture gets a margin wider than most of what is in it.
const PADDING_MIN: f64 = 24.0;
const PADDING_MAX: f64 = 160.0;

/// Corner radius, as a fraction of the capture's shorter side.
const CORNER_RATIO: f64 = 0.022;
const CORNER_MIN: f64 = 8.0;
const CORNER_MAX: f64 = 40.0;

/// The backdrop's lightness, as `FLOOR + RANGE * the capture's own`.
///
/// The range is deliberately short of 0..1: the ends are where a backdrop
/// stops being a backdrop, either blowing out to white or going black enough
/// to lose the shadow.
const BACKDROP_FLOOR: f64 = 0.30;
const BACKDROP_RANGE: f64 = 0.54;
/// How much darker the bottom of the gradient is than the top.
const BACKDROP_FALL: f64 = 0.13;

/// The shadow, all as fractions of the padding — which is what keeps it in
/// proportion when the padding itself is clamped.
const SHADOW_BLUR: f64 = 0.55;
const SHADOW_DROP: f64 = 0.22;
const SHADOW_ALPHA: f64 = 0.38;

/// The measurements one capture gets, all in output pixels.
///
/// Derived rather than configured. They are public so the renderer can size
/// the result before it has one, and so the tests can state what they expect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub padding: u32,
    pub corner: f64,
    pub shadow_blur: u32,
    pub shadow_drop: i32,
}

impl Metrics {
    pub fn for_size(width: u32, height: u32) -> Metrics {
        let long = width.max(height) as f64;
        let short = width.min(height) as f64;
        let padding = (long * PADDING_RATIO).clamp(PADDING_MIN, PADDING_MAX);
        Metrics {
            padding: padding.round() as u32,
            corner: (short * CORNER_RATIO).clamp(CORNER_MIN, CORNER_MAX),
            shadow_blur: (padding * SHADOW_BLUR).round().max(1.0) as u32,
            shadow_drop: (padding * SHADOW_DROP).round() as i32,
        }
    }

    /// The size of the finished picture.
    pub fn output_size(&self, width: u32, height: u32) -> (u32, u32) {
        (width + self.padding * 2, height + self.padding * 2)
    }
}

/// Put `capture` on a background derived from its own edges.
///
/// The result is always opaque: this is the thing that gets pasted, and a
/// transparent margin would come out as whatever is behind it — which is the
/// problem the padding was added to solve.
pub fn apply(capture: &Bgra8) -> Result<Bgra8, ImageError> {
    let (w, h) = (capture.width(), capture.height());
    let m = Metrics::for_size(w, h);
    let (out_w, out_h) = m.output_size(w, h);

    let (top, bottom) = backdrop_colours(capture);
    let mut out = gradient(out_w, out_h, top, bottom)?;

    // The shadow first, then the capture over it: the capture's own corners
    // are what the shadow is cast by, so they have to agree.
    let mask = rounded_mask(w, h, m.corner);
    cast_shadow(&mut out, &mask, w, h, &m);
    place(&mut out, capture, &mask, m.padding);

    Ok(out)
}

/// The two ends of the background gradient, from the capture's own border.
///
/// Sampling the border rather than the whole image is what makes the backdrop
/// feel connected to the picture: a screenshot of a dark editor gets a dark
/// surround, one of a white page gets a light one, and neither needs asking.
///
/// The sampled hue is kept; the lightness is re-mapped. Used raw it gives a
/// white card behind a white capture, with nothing but the shadow to say where
/// one ends — but pinning it to one fixed value is worse in the other
/// direction: a screenshot of a white page then comes back on a mid-grey slab
/// that looks like a mistake. So the backdrop follows the capture's lightness
/// and is compressed towards the middle, which keeps a light capture on a
/// light background and a dark one on a dark background while never reaching
/// either extreme. The corner and the shadow are what separate the two.
fn backdrop_colours(capture: &Bgra8) -> ([u8; 3], [u8; 3]) {
    let (w, h) = (capture.width(), capture.height());
    let mut total = [0f64; 3];
    let mut count = 0f64;
    // Every edge, at a stride that keeps this bounded on huge captures.
    let step = (w.max(h) / 64).max(1);
    let mut add = |x: u32, y: u32| {
        if let Some(px) = capture.pixel(x, y) {
            total[0] += f64::from(px[2]);
            total[1] += f64::from(px[1]);
            total[2] += f64::from(px[0]);
            count += 1.0;
        }
    };
    for x in (0..w).step_by(step as usize) {
        add(x, 0);
        add(x, h - 1);
    }
    for y in (0..h).step_by(step as usize) {
        add(0, y);
        add(w - 1, y);
    }
    if count == 0.0 {
        count = 1.0;
    }
    let base = [
        total[0] / count / 255.0,
        total[1] / count / 255.0,
        total[2] / count / 255.0,
    ];

    let (hue, sat, lightness) = to_hsl(base);
    // Enough colour to be a hue, not enough to compete with the capture.
    let sat = sat.clamp(0.14, 0.38);
    let top = BACKDROP_FLOOR + BACKDROP_RANGE * lightness;
    (
        to_rgb8(hue, sat, top),
        to_rgb8(hue, sat, top - BACKDROP_FALL),
    )
}

/// A vertical gradient. Diagonal was tried and is worse: on a wide capture the
/// corners end up far apart in lightness and the top edge stops being level.
fn gradient(width: u32, height: u32, top: [u8; 3], bottom: [u8; 3]) -> Result<Bgra8, ImageError> {
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height {
        let t = if height > 1 {
            f64::from(y) / f64::from(height - 1)
        } else {
            0.0
        };
        let row = [
            lerp8(top[0], bottom[0], t),
            lerp8(top[1], bottom[1], t),
            lerp8(top[2], bottom[2], t),
        ];
        let start = y as usize * width as usize * 4;
        for x in 0..width as usize {
            let i = start + x * 4;
            pixels[i] = row[2];
            pixels[i + 1] = row[1];
            pixels[i + 2] = row[0];
            pixels[i + 3] = 0xFF;
        }
    }
    Bgra8::from_raw(width, height, pixels)
}

/// Coverage of a rounded rectangle, 0-255 per pixel.
///
/// Anti-aliased along the curve by measuring how far each pixel centre is
/// outside it: a hard mask leaves stair-steps on the corners, which is exactly
/// the detail the rounding was added for.
fn rounded_mask(width: u32, height: u32, radius: f64) -> Vec<u8> {
    let radius = radius.min(f64::from(width.min(height)) / 2.0).max(0.0);
    let mut mask = vec![0u8; width as usize * height as usize];
    for y in 0..height {
        for x in 0..width {
            mask[y as usize * width as usize + x as usize] =
                (coverage(f64::from(x) + 0.5, f64::from(y) + 0.5, width, height, radius) * 255.0)
                    .round() as u8;
        }
    }
    mask
}

/// How much of the pixel at `(px, py)` is inside the rounded rectangle.
fn coverage(px: f64, py: f64, width: u32, height: u32, radius: f64) -> f64 {
    if radius <= 0.0 {
        return 1.0;
    }
    // Distance from the pixel to the rounded rectangle's edge, positive
    // outside. Only the corners can be outside, so this measures against the
    // nearest corner centre and is exact everywhere else.
    let cx = (radius - px).max(px - (f64::from(width) - radius)).max(0.0);
    let cy = (radius - py).max(py - (f64::from(height) - radius)).max(0.0);
    let distance = cx.hypot(cy);
    (radius + 0.5 - distance).clamp(0.0, 1.0)
}

/// Darken the background where the capture will throw a shadow.
fn cast_shadow(out: &mut Bgra8, mask: &[u8], width: u32, height: u32, m: &Metrics) {
    let blurred = blur(mask, width, height, m.shadow_blur);
    let (out_w, out_h) = (out.width(), out.height());
    let bytes = out.as_bytes_mut();
    for y in 0..height {
        for x in 0..width {
            let a = f64::from(blurred[y as usize * width as usize + x as usize]) / 255.0;
            if a <= 0.0 {
                continue;
            }
            let ox = x as i64 + m.padding as i64;
            let oy = y as i64 + m.padding as i64 + i64::from(m.shadow_drop);
            if ox < 0 || oy < 0 || ox >= i64::from(out_w) || oy >= i64::from(out_h) {
                continue;
            }
            let i = (oy as usize * out_w as usize + ox as usize) * 4;
            let k = 1.0 - a * SHADOW_ALPHA;
            bytes[i] = (f64::from(bytes[i]) * k).round() as u8;
            bytes[i + 1] = (f64::from(bytes[i + 1]) * k).round() as u8;
            bytes[i + 2] = (f64::from(bytes[i + 2]) * k).round() as u8;
        }
    }
}

/// Draw the capture at `padding`, rounded off by `mask`.
fn place(out: &mut Bgra8, capture: &Bgra8, mask: &[u8], padding: u32) {
    let (w, h) = (capture.width(), capture.height());
    let out_w = out.width();
    let source = capture.as_bytes().to_vec();
    let bytes = out.as_bytes_mut();
    for y in 0..h {
        for x in 0..w {
            let a = f64::from(mask[y as usize * w as usize + x as usize]) / 255.0;
            if a <= 0.0 {
                continue;
            }
            let s = (y as usize * w as usize + x as usize) * 4;
            let d = ((y + padding) as usize * out_w as usize + (x + padding) as usize) * 4;
            for c in 0..3 {
                let over = f64::from(source[s + c]);
                let under = f64::from(bytes[d + c]);
                bytes[d + c] = (over * a + under * (1.0 - a)).round() as u8;
            }
        }
    }
}

/// Three box blurs, which is the standard cheap approximation of a Gaussian
/// and is indistinguishable from one at the sizes a shadow uses.
fn blur(mask: &[u8], width: u32, height: u32, radius: u32) -> Vec<u8> {
    let mut buffer = mask.to_vec();
    if radius == 0 {
        return buffer;
    }
    for _ in 0..3 {
        buffer = box_pass(&buffer, width, height, radius);
        buffer = transpose(&buffer, width, height);
        buffer = box_pass(&buffer, height, width, radius);
        buffer = transpose(&buffer, height, width);
    }
    buffer
}

/// One horizontal box blur, as a running sum: the cost does not grow with the
/// radius, which matters because the radius here scales with the capture.
fn box_pass(src: &[u8], width: u32, height: u32, radius: u32) -> Vec<u8> {
    let (w, r) = (width as i64, radius as i64);
    let span = (r * 2 + 1) as f64;
    let mut out = vec![0u8; src.len()];
    for y in 0..height as i64 {
        let row = y * w;
        let at = |x: i64| f64::from(src[(row + x.clamp(0, w - 1)) as usize]);
        let mut sum: f64 = (-r..=r).map(at).sum();
        for x in 0..w {
            out[(row + x) as usize] = (sum / span).round() as u8;
            sum += at(x + r + 1) - at(x - r);
        }
    }
    out
}

fn transpose(src: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0u8; src.len()];
    for y in 0..height as usize {
        for x in 0..width as usize {
            out[x * height as usize + y] = src[y * width as usize + x];
        }
    }
    out
}

fn lerp8(a: u8, b: u8, t: f64) -> u8 {
    (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as u8
}

/// RGB in 0..1 to hue (0..1), saturation, lightness.
fn to_hsl(rgb: [f64; 3]) -> (f64, f64, f64) {
    let (r, g, b) = (rgb[0], rgb[1], rgb[2]);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let delta = max - min;
    if delta <= f64::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = delta / (1.0 - (2.0 * l - 1.0).abs()).max(f64::EPSILON);
    let h = if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    } / 6.0;
    (h, s.clamp(0.0, 1.0), l)
}

/// Hue, saturation, lightness back to 8-bit RGB.
fn to_rgb8(h: f64, s: f64, l: f64) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h * 6.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, rgb: [u8; 3]) -> Bgra8 {
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for _ in 0..width * height {
            pixels.extend_from_slice(&[rgb[2], rgb[1], rgb[0], 0xFF]);
        }
        Bgra8::from_raw(width, height, pixels).unwrap()
    }

    fn rgb_at(image: &Bgra8, x: u32, y: u32) -> [u8; 3] {
        let px = image.pixel(x, y).expect("in bounds");
        [px[2], px[1], px[0]]
    }

    #[test]
    fn the_capture_is_centred_in_its_padding() {
        let capture = solid(120, 80, [0x30, 0x60, 0x90]);
        let m = Metrics::for_size(120, 80);
        let out = apply(&capture).unwrap();
        assert_eq!(
            (out.width(), out.height()),
            m.output_size(120, 80),
            "the result is the capture plus a margin on all four sides"
        );

        // The middle of the result is the middle of the capture, untouched.
        let centre = rgb_at(&out, out.width() / 2, out.height() / 2);
        assert_eq!(centre, [0x30, 0x60, 0x90]);
    }

    fn luma(c: [u8; 3]) -> f64 {
        0.2126 * f64::from(c[0]) + 0.7152 * f64::from(c[1]) + 0.0722 * f64::from(c[2])
    }

    /// The backdrop goes the same way as the capture -- a dark capture must
    /// not come back on a white card -- without ever reaching either end,
    /// where it would blow out or swallow the shadow.
    #[test]
    fn the_backdrop_follows_the_captures_own_lightness() {
        let dark = rgb_at(&apply(&solid(200, 140, [0x10, 0x10, 0x12])).unwrap(), 2, 2);
        let light = rgb_at(&apply(&solid(200, 140, [0xF4, 0xF4, 0xF0])).unwrap(), 2, 2);
        assert!(
            luma(dark) < luma(light) - 40.0,
            "the backdrop ignored the capture: dark {dark:?}, light {light:?}"
        );
        for corner in [dark, light] {
            assert!(
                (40.0..230.0).contains(&luma(corner)),
                "backdrop {corner:?} reached an extreme"
            );
        }
    }

    /// A backdrop identical to the capture would leave the edge invisible
    /// wherever the shadow is weakest.
    #[test]
    fn the_backdrop_is_never_the_captures_own_colour() {
        for ink in [[0x10u8, 0x10, 0x12], [0xF4, 0xF4, 0xF0], [0x80, 0x40, 0xC0]] {
            let corner = rgb_at(&apply(&solid(200, 140, ink)).unwrap(), 2, 2);
            assert_ne!(corner, ink, "backdrop matches the capture exactly");
        }
    }

    /// The corners are rounded, so the pixel at the very corner of where the
    /// capture sits belongs to the background, not to the capture.
    #[test]
    fn the_capture_gets_rounded_corners() {
        let capture = solid(200, 140, [0xFF, 0x00, 0x00]);
        let m = Metrics::for_size(200, 140);
        let out = apply(&capture).unwrap();
        let p = m.padding;

        assert_ne!(
            rgb_at(&out, p, p),
            [0xFF, 0x00, 0x00],
            "the top-left corner was not rounded off"
        );
        // Well inside the same corner, it is the capture again.
        let inset = m.corner.ceil() as u32 + 2;
        assert_eq!(rgb_at(&out, p + inset, p + inset), [0xFF, 0x00, 0x00]);
    }

    /// A shadow is a gradient under the capture, not a hard band: the pixels
    /// just below it must be darker than the ones further away.
    #[test]
    fn the_shadow_falls_below_the_capture_and_fades() {
        let capture = solid(200, 140, [0x80, 0x80, 0x80]);
        let m = Metrics::for_size(200, 140);
        let out = apply(&capture).unwrap();

        let x = out.width() / 2;
        let bottom = m.padding + 140;
        let near = luma(rgb_at(&out, x, bottom + 2));
        let far = luma(rgb_at(&out, x, out.height() - 2));
        assert!(
            near < far - 5.0,
            "no shadow under the capture: near {near}, far {far}"
        );
    }

    /// Padding is a fraction of the capture, but a tiny crop still gets a
    /// usable border and a huge one does not get a comical one.
    #[test]
    fn padding_stays_within_its_limits() {
        assert_eq!(Metrics::for_size(10, 10).padding, PADDING_MIN as u32);
        assert_eq!(Metrics::for_size(8000, 6000).padding, PADDING_MAX as u32);
        let mid = Metrics::for_size(1000, 700).padding;
        assert!((PADDING_MIN as u32..PADDING_MAX as u32).contains(&mid), "{mid}");
    }

    /// The smallest thing a user can crop must not panic or come back empty.
    #[test]
    fn a_one_pixel_capture_still_produces_a_picture() {
        let out = apply(&solid(1, 1, [0x20, 0x90, 0x40])).unwrap();
        let m = Metrics::for_size(1, 1);
        assert_eq!((out.width(), out.height()), m.output_size(1, 1));
    }
}
