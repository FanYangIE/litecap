//! Write the application icon as a Windows `.ico`.
//!
//! Run by `scripts/make-windows-exe.sh` before the build, so the executable
//! carries an icon in Explorer, the taskbar and the Alt-Tab switcher instead of
//! the blank default. Every size is rendered from the geometry rather than
//! resampled from one master, so 16px stays legible.
//!
//! The container is deliberately simple: an `ICONDIR`, one `ICONDIRENTRY` per
//! size, then PNG payloads. Windows has accepted PNG inside ICO since Vista,
//! which saves writing the BMP-with-upside-down-rows-and-a-phantom-mask format
//! the older path requires.

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| "icon.ico".into());
    // 48 is what Explorer shows at "medium icons", 256 what it shows at
    // "extra large"; the rest are the sizes Windows picks between.
    let sizes: [u32; 6] = [16, 24, 32, 48, 64, 256];

    let images: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .map(|size| {
            let png = litecap_core::icon::app_icon(*size)
                .to_png_rgba()
                .expect("encode icon");
            (*size, png)
        })
        .collect();

    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // 1 = icon, 2 = cursor
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());

    // Payloads start after the directory; each entry needs its own offset, so
    // the running total is tracked as the entries are written.
    let header = 6 + images.len() * 16;
    let mut offset = header as u32;
    for (size, png) in &images {
        // 0 means 256 in a single byte, which is why 256 is the largest an ICO
        // can describe here.
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        out.push(dim); // width
        out.push(dim); // height
        out.push(0); // palette size: none, it is truecolour
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // colour planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in &images {
        out.extend_from_slice(png);
    }

    std::fs::write(&path, &out).expect("write .ico");
    println!("{path}  ({} sizes, {} bytes)", images.len(), out.len());
}
