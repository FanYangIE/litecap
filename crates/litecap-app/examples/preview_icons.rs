//! Render every toolbar icon to a PNG, so a change to one can be judged
//! against the other nine rather than in isolation.
//!
//! The overlay draws these with GDI+ or Core Graphics; this is a crude
//! rasteriser that exists only to answer "does it look right next to the
//! others" without building the app and taking a screenshot of a virtual
//! machine. Anti-aliasing is by 3x supersampling, which is enough to judge
//! shape and weight.

use litecap_core::icon::{self, Path};
use litecap_core::image::Bgra8;
use litecap_core::annotate::Tool;
use litecap_core::toolbar::Item;

const CELL: u32 = 64;
const PAD: u32 = 10;
const SS: u32 = 3; // supersampling

struct Canvas {
    w: u32,
    h: u32,
    px: Vec<u8>, // coverage, 0..255
}

impl Canvas {
    fn new(w: u32, h: u32) -> Self {
        Self { w, h, px: vec![0; (w * h) as usize] }
    }
    fn set(&mut self, x: i64, y: i64) {
        if x >= 0 && y >= 0 && (x as u32) < self.w && (y as u32) < self.h {
            self.px[(y as u32 * self.w + x as u32) as usize] = 255;
        }
    }
    fn disc(&mut self, cx: f64, cy: f64, r: f64) {
        let r2 = r * r;
        for y in (cy - r).floor() as i64..=(cy + r).ceil() as i64 {
            for x in (cx - r).floor() as i64..=(cx + r).ceil() as i64 {
                let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                if dx * dx + dy * dy <= r2 {
                    self.set(x, y);
                }
            }
        }
    }
    fn line(&mut self, a: [f64; 2], b: [f64; 2], width: f64) {
        let steps = (((b[0] - a[0]).abs() + (b[1] - a[1]).abs()) * 2.0).ceil().max(1.0) as i64;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            self.disc(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, width / 2.0);
        }
    }
    fn polyline(&mut self, pts: &[[f64; 2]], width: f64) {
        for pair in pts.windows(2) {
            self.line(pair[0], pair[1], width);
        }
    }
    /// Even-odd fill of a closed polygon.
    fn fill(&mut self, pts: &[[f64; 2]]) {
        if pts.len() < 3 {
            return;
        }
        let min_y = pts.iter().map(|p| p[1]).fold(f64::MAX, f64::min).floor() as i64;
        let max_y = pts.iter().map(|p| p[1]).fold(f64::MIN, f64::max).ceil() as i64;
        for y in min_y..=max_y {
            let yc = y as f64 + 0.5;
            let mut xs: Vec<f64> = Vec::new();
            for i in 0..pts.len() {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                if (a[1] <= yc) != (b[1] <= yc) {
                    xs.push(a[0] + (yc - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
                }
            }
            xs.sort_by(|p, q| p.partial_cmp(q).unwrap());
            for pair in xs.chunks(2) {
                if pair.len() == 2 {
                    for x in pair[0].round() as i64..=pair[1].round() as i64 {
                        self.set(x, y);
                    }
                }
            }
        }
    }
}

fn draw(item: Item, canvas: &mut Canvas, ox: f64, oy: f64, size: f64) {
    let stroke = size * 0.075;
    let map = |p: [f64; 2]| [ox + p[0] * size, oy + p[1] * size];
    for path in icon::toolbar_icon(item) {
        match path {
            Path::Stroke(pts) => {
                let mapped: Vec<[f64; 2]> = pts.iter().map(|p| map(*p)).collect();
                canvas.polyline(&mapped, stroke);
            }
            Path::Fill(pts) => {
                let mapped: Vec<[f64; 2]> = pts.iter().map(|p| map(*p)).collect();
                canvas.fill(&mapped);
            }
            Path::Rect([x, y, w, h]) => {
                let c = [map([x, y]), map([x + w, y]), map([x + w, y + h]), map([x, y + h]), map([x, y])];
                canvas.polyline(&c, stroke);
            }
            Path::Ellipse([x, y, w, h]) => {
                let pts: Vec<[f64; 2]> = (0..=48)
                    .map(|i| {
                        let t = i as f64 / 48.0 * std::f64::consts::TAU;
                        map([x + w / 2.0 + w / 2.0 * t.cos(), y + h / 2.0 + h / 2.0 * t.sin()])
                    })
                    .collect();
                canvas.polyline(&pts, stroke);
            }
            Path::Cell([x, y, w, h]) => {
                let c = [map([x, y]), map([x + w, y]), map([x + w, y + h]), map([x, y + h])];
                canvas.fill(&c);
            }
            // Text is the platform's job; a box stands in for it here.
            Path::Glyph(_) => {
                let c = [map([0.3, 0.2]), map([0.7, 0.2]), map([0.7, 0.8]), map([0.3, 0.8])];
                canvas.polyline(&[c[0], c[1], c[2], c[3], c[0]], stroke);
            }
            Path::GlyphBox(_, [x, y, w, h]) => {
                let c = [map([x, y]), map([x + w, y]), map([x + w, y + h]), map([x, y + h])];
                canvas.polyline(&[c[0], c[1], c[2], c[3], c[0]], stroke);
            }
        }
    }
}

fn main() {
    let items = [
        Item::Cancel,
        Item::Tool(Tool::Rect),
        Item::Tool(Tool::Ellipse),
        Item::Tool(Tool::Arrow),
        Item::Tool(Tool::Pen),
        Item::Tool(Tool::Mosaic),
        Item::Tool(Tool::Counter),
        Item::Tool(Tool::Text),
        Item::Undo,
        Item::Beautify,
        Item::Send,
        Item::Save,
        Item::Copy,
    ];
    let cols = items.len() as u32;
    let w = cols * (CELL + PAD) + PAD;
    let h = CELL + PAD * 2;
    let mut canvas = Canvas::new(w * SS, h * SS);

    for (i, item) in items.iter().enumerate() {
        let ox = (PAD + i as u32 * (CELL + PAD)) as f64 * SS as f64;
        let oy = PAD as f64 * SS as f64;
        draw(*item, &mut canvas, ox, oy, (CELL * SS) as f64);
    }

    // Downsample: dark panel, light ink, like the real toolbar.
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0u32;
            for sy in 0..SS {
                for sx in 0..SS {
                    sum += canvas.px[((y * SS + sy) * canvas.w + (x * SS + sx)) as usize] as u32;
                }
            }
            let a = (sum / (SS * SS)) as u8;
            let bg = 0x22u8;
            let ink = 0xE8u8;
            let v = bg as u32 + (ink as u32 - bg as u32) * a as u32 / 255;
            let o = ((y * w + x) * 4) as usize;
            out[o] = v as u8;
            out[o + 1] = v as u8;
            out[o + 2] = v as u8;
            out[o + 3] = 0xFF;
        }
    }
    let image = Bgra8::from_raw(w, h, out).expect("image");
    let path = std::env::args().nth(1).unwrap_or_else(|| "icons.png".into());
    std::fs::write(&path, image.to_png().expect("encode")).expect("write");
    println!("{path}  ({w}x{h}, {} icons)", items.len());
}
