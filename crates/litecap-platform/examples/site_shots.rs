//! Render one picture of the overlay for the website.
//!
//! The scene is described in a small text file rather than compiled in, so the
//! marks can be moved over the screenshot they sit on without a rebuild. Raw
//! BGRA in, PNG out, the same way `beautify_probe` takes its input:
//!
//! ```text
//! cargo run -p litecap-platform --features shots --example site_shots \
//!     -- desktop.bgra <w> <h> scene.txt out.png
//! ```
//!
//! The scene file, one command per line, coordinates in desktop units with the
//! origin at the top left (`#` starts a comment):
//!
//! ```text
//! scale 2                  pixels per desktop unit in the input image
//! dim 45                   how far the surroundings are dimmed, in percent
//! select X Y W H [hint]    a rectangle being dragged out
//! edit X Y W H             a region being marked up
//! send 1                   "send to a device" is on, so the toolbar is wider
//! tool arrow               which tool is held down in the toolbar
//! style 0 1                palette index, weight index — for the marks below
//! rect|ellipse X Y W H
//! arrow X1 Y1 X2 Y2 [BX BY]        the last pair bends the shaft
//! pen X1 Y1 X2 Y2 ...
//! mosaic WIDTH BLOCK X1 Y1 X2 Y2 ...
//! counter X Y N
//! text X Y the words to draw
//! loupe X Y                        the magnifier, on that pixel
//! colour hex|rgb                   how its readout spells the colour
//! copied 1                         it shows the tick that follows C
//! hover copy                       the tooltip of the button under the pointer
//! ```

use litecap_core::annotate::{Pt, Shape, Style, Tool, PALETTE};
use litecap_core::editor::Editor;
use litecap_core::geom::{Point, Rect};
use litecap_core::image::Bgra8;
use litecap_core::loupe::ColourFormat;
use litecap_core::toolbar::Item;
use litecap_platform::shots::{self, Act, Scene};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [raw, width, height, spec, output] = args.as_slice() else {
        eprintln!("usage: site_shots <desktop.bgra> <width> <height> <scene.txt> <out.png>");
        std::process::exit(2);
    };

    let desktop = Bgra8::from_raw(
        width.parse().expect("width"),
        height.parse().expect("height"),
        std::fs::read(raw).expect("read raw"),
    )
    .expect("raw size does not match the dimensions given");

    let text = std::fs::read_to_string(spec).expect("read scene");
    let scene = build(desktop, &text);
    let image = shots::render(scene).expect("render");
    std::fs::write(output, image.to_png().expect("encode")).expect("write");
    println!("{output}: {} x {}", image.width(), image.height());
}

/// Everything the scene file can set, collected before the `Scene` is built:
/// `edit` may come before the marks it holds, and `tool` after them.
#[derive(Default)]
struct Spec {
    scale: Option<f64>,
    dim: Option<f64>,
    select: Option<(Rect, bool)>,
    edit: Option<Rect>,
    send: bool,
    tool: Option<Tool>,
    shapes: Vec<Shape>,
    loupe: Option<Point>,
    colour: ColourFormat,
    copied: bool,
    hover: Option<Item>,
}

fn build(desktop: Bgra8, text: &str) -> Scene {
    let mut spec = Spec::default();
    let mut style = Style::default();

    for (number, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut words = line.split_whitespace();
        let command = words.next().unwrap();
        let rest: Vec<&str> = words.collect();
        let fail = |what: &str| -> ! {
            eprintln!("scene line {}: {what}: {line}", number + 1);
            std::process::exit(2);
        };
        let numbers: Vec<f64> = rest
            .iter()
            .map_while(|w| w.parse::<f64>().ok())
            .collect();
        let point_pairs = |from: usize| -> Vec<Pt> {
            numbers[from..]
                .chunks_exact(2)
                .map(|c| Pt::new(c[0], c[1]))
                .collect()
        };

        match command {
            "scale" => spec.scale = Some(*numbers.first().unwrap_or(&1.0)),
            "dim" => spec.dim = Some(numbers.first().copied().unwrap_or(45.0) / 100.0),
            "select" | "edit" => {
                if numbers.len() < 4 {
                    fail("needs X Y W H");
                }
                let r = Rect::new(
                    numbers[0] as i32,
                    numbers[1] as i32,
                    numbers[2] as i32,
                    numbers[3] as i32,
                );
                if command == "select" {
                    spec.select = Some((r, rest.contains(&"hint")));
                } else {
                    spec.edit = Some(r);
                }
            }
            "send" => spec.send = numbers.first().copied().unwrap_or(1.0) != 0.0,
            "tool" => {
                spec.tool = match rest.first().copied().unwrap_or("none") {
                    "none" => None,
                    "rect" => Some(Tool::Rect),
                    "ellipse" => Some(Tool::Ellipse),
                    "arrow" => Some(Tool::Arrow),
                    "pen" => Some(Tool::Pen),
                    "mosaic" => Some(Tool::Mosaic),
                    "text" => Some(Tool::Text),
                    "counter" => Some(Tool::Counter),
                    other => fail(&format!("no tool called {other}")),
                }
            }
            "style" => {
                style = Style {
                    color: PALETTE[(numbers.first().copied().unwrap_or(0.0) as usize)
                        .min(PALETTE.len() - 1)],
                    weight: numbers.get(1).copied().unwrap_or(1.0) as usize,
                };
            }
            "rect" | "ellipse" => {
                if numbers.len() < 4 {
                    fail("needs X Y W H");
                }
                let a = Pt::new(numbers[0], numbers[1]);
                let b = Pt::new(numbers[0] + numbers[2], numbers[1] + numbers[3]);
                spec.shapes.push(if command == "rect" {
                    Shape::Rect { a, b, style }
                } else {
                    Shape::Ellipse { a, b, style }
                });
            }
            "arrow" => {
                if numbers.len() < 4 {
                    fail("needs X1 Y1 X2 Y2");
                }
                spec.shapes.push(Shape::Arrow {
                    from: Pt::new(numbers[0], numbers[1]),
                    to: Pt::new(numbers[2], numbers[3]),
                    bend: (numbers.len() >= 6).then(|| Pt::new(numbers[4], numbers[5])),
                    style,
                });
            }
            "pen" => spec.shapes.push(Shape::Pen {
                points: point_pairs(0),
                style,
            }),
            "mosaic" => {
                if numbers.len() < 6 {
                    fail("needs WIDTH BLOCK and at least two points");
                }
                spec.shapes.push(Shape::Mosaic {
                    width: numbers[0],
                    block: numbers[1],
                    points: point_pairs(2),
                });
            }
            "counter" => {
                if numbers.len() < 3 {
                    fail("needs X Y N");
                }
                spec.shapes.push(Shape::Counter {
                    at: Pt::new(numbers[0], numbers[1]),
                    number: numbers[2] as u32,
                    style,
                });
            }
            "text" => {
                if numbers.len() < 2 {
                    fail("needs X Y and the words");
                }
                let words = rest[2..].join(" ");
                spec.shapes.push(Shape::Text {
                    at: Pt::new(numbers[0], numbers[1]),
                    size: shots::measure(&words, style),
                    text: words,
                    style,
                });
            }
            "loupe" => {
                if numbers.len() < 2 {
                    fail("needs X Y");
                }
                spec.loupe = Some(Point::new(numbers[0] as i32, numbers[1] as i32));
            }
            "colour" => {
                spec.colour = match rest.first().copied().unwrap_or("hex") {
                    "hex" => ColourFormat::Hex,
                    "rgb" => ColourFormat::Rgb,
                    other => fail(&format!("no colour format called {other}")),
                }
            }
            "copied" => spec.copied = numbers.first().copied().unwrap_or(1.0) != 0.0,
            "hover" => {
                spec.hover = match rest.first().copied().unwrap_or("") {
                    "undo" => Some(Item::Undo),
                    "beautify" => Some(Item::Beautify),
                    "pin" => Some(Item::Pin),
                    "send" => Some(Item::Send),
                    "save" => Some(Item::Save),
                    "copy" => Some(Item::Copy),
                    "cancel" => Some(Item::Cancel),
                    other => fail(&format!("no button called {other}")),
                }
            }
            other => fail(&format!("no command called {other}")),
        }
    }

    let scale = spec.scale.unwrap_or(1.0);
    let bounds = Rect::new(
        0,
        0,
        (desktop.width() as f64 / scale).round() as i32,
        (desktop.height() as f64 / scale).round() as i32,
    );

    let act = match (spec.select, spec.edit) {
        (Some((region, hint)), None) => Act::Selecting { region, hint },
        (None, Some(region)) => {
            let mut editor = Editor::new(region, bounds);
            editor.tool = spec.tool;
            for shape in spec.shapes {
                editor.doc.push(shape);
            }
            Act::Editing {
                editor,
                send: spec.send,
                hovered: spec.hover,
            }
        }
        _ => {
            eprintln!("the scene needs exactly one of `select` or `edit`");
            std::process::exit(2);
        }
    };

    Scene {
        desktop,
        scale,
        dim: spec.dim.unwrap_or(0.45),
        act,
        loupe: spec.loupe,
        colour_format: spec.colour,
        colour_copied: spec.copied,
    }
}
