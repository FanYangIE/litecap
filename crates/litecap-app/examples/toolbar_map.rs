//! Print where every toolbar button lands for a given crop, so an automated
//! pass can click them without first taking a screenshot to find them.
//!
//!   cargo run --example toolbar_map -- <region x y w h> <desktop x y w h>

use litecap_core::geom::{Point, Rect};
use litecap_core::toolbar;

fn main() {
    let a: Vec<i32> = std::env::args()
        .skip(1)
        .map(|v| v.parse().expect("number"))
        .collect();
    let [rx, ry, rw, rh, dx, dy, dw, dh, send] = a[..] else {
        eprintln!("usage: toolbar_map <rx ry rw rh> <dx dy dw dh> <send 0|1>");
        std::process::exit(2);
    };
    let send = send != 0;
    let region = Rect::new(rx, ry, rw, rh);
    let desktop = Rect::new(dx, dy, dw, dh);

    for tool in [None, Some(litecap_core::annotate::Tool::Counter)] {
        let layout = toolbar::layout(tool, send);
        let origin: Point = toolbar::place(&layout, region, desktop);
        println!("--- tool = {tool:?}");
        for button in &layout.buttons {
            let r = button.rect;
            println!(
                "{:?}\t{}\t{}",
                button.item,
                origin.x as f64 + r.x + r.width / 2.0,
                origin.y as f64 + r.y + r.height / 2.0
            );
        }
    }
}
