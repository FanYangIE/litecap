//! Write the application icon as a macOS `.iconset` directory.
//!
//! Run by `scripts/make-app-bundle.sh`, which then calls `iconutil` to turn
//! the directory into `AppIcon.icns`. Every size is rendered from the geometry
//! rather than resampled from one master, so the small ones stay crisp.

fn main() {
    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "LiteCap.iconset".to_string());
    std::fs::create_dir_all(&dir).expect("create iconset directory");

    // The set macOS expects: each nominal size at 1x and 2x.
    for size in [16u32, 32, 128, 256, 512] {
        for (scale, suffix) in [(1u32, String::new()), (2, "@2x".to_string())] {
            let pixels = size * scale;
            let image = litecap_core::icon::app_icon(pixels);
            let path = format!("{dir}/icon_{size}x{size}{suffix}.png");
            std::fs::write(&path, image.to_png_rgba().expect("encode")).expect("write");
            println!("{path}  ({pixels}x{pixels})");
        }
    }
}
