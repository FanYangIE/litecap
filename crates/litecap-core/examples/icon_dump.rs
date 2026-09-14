//! Write the two icons out as PNGs, at the sizes they are actually seen at.
fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    for size in [18u32, 36, 64, 128, 512] {
        let png = litecap_core::icon::app_icon(size).to_png_rgba().unwrap();
        std::fs::write(format!("{out}/app-{size}.png"), png).unwrap();
    }
    for size in [18u32, 36, 64, 128] {
        let png = litecap_core::icon::tray_icon(size, litecap_core::icon::TRAY_INK_ON_DARK).to_png_rgba().unwrap();
        std::fs::write(format!("{out}/tray-{size}.png"), png).unwrap();
    }
    println!("done");
}
