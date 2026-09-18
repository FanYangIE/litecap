//! Run the backdrop over a real capture and write the result out, because the
//! only way to judge padding, rounding and a shadow is to look at them.
//!
//! Takes raw BGRA in, writes a PNG out, so it needs no image decoder:
//!
//!   python3 -c "from PIL import Image; import sys; \
//!     im = Image.open('shot.png').convert('RGBA'); \
//!     w, h = im.size; \
//!     open('shot.bgra','wb').write(bytes([b for r,g,b_,a in im.getdata() \
//!         for b in (b_,g,r,a)])); print(w, h)"
//!   cargo run --example beautify_probe -- shot.bgra <w> <h> out.png

use litecap_core::beautify;
use litecap_core::image::Bgra8;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, width, height, output] = args.as_slice() else {
        eprintln!("usage: beautify_probe <raw.bgra> <width> <height> <out.png>");
        std::process::exit(2);
    };
    let pixels = std::fs::read(input).expect("read raw");
    let capture = Bgra8::from_raw(
        width.parse().expect("width"),
        height.parse().expect("height"),
        pixels,
    )
    .expect("raw size");

    let metrics = beautify::Metrics::for_size(capture.width(), capture.height());
    let done = beautify::apply(&capture).expect("beautify");
    std::fs::write(output, done.to_png().expect("encode")).expect("write");
    println!(
        "{} x {} -> {} x {}  (padding {}, corner {:.1}, blur {}, drop {})",
        capture.width(),
        capture.height(),
        done.width(),
        done.height(),
        metrics.padding,
        metrics.corner,
        metrics.shadow_blur,
        metrics.shadow_drop
    );
}
