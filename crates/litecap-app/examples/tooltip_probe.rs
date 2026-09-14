//! Opens the overlay, parks the pointer on one toolbar button, and holds it
//! there so the tooltip can be photographed from outside.
//!
//! The toolbar's geometry is derived, not guessed, so the button really is
//! under the pointer. The process is meant to be killed by whatever took the
//! screenshot -- there is no commit, because committing would close the
//! overlay and the tooltip with it.
//!
//! ```text
//! cargo build --release --example tooltip_probe
//! cp target/release/examples/tooltip_probe target/release/LiteCap.app/Contents/MacOS/
//! codesign --force --sign - target/release/LiteCap.app
//! target/release/LiteCap.app/Contents/MacOS/tooltip_probe mosaic
//! ```

fn main() {
    #[cfg(target_os = "macos")]
    probe::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("tooltip_probe only runs on macOS");
}

#[cfg(target_os = "macos")]
mod probe {
    use objc2::rc::Retained;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventModifierFlags, NSEventType,
    };
    use objc2_core_foundation::CGPoint;

    use litecap_core::annotate::Tool;
    use litecap_core::geom::Rect;
    use litecap_core::toolbar::{self, Item};
    use litecap_core::Config;

    fn mouse(kind: NSEventType, x: f64, y: f64) -> Retained<NSEvent> {
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            CGPoint::new(x, y),
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            0,
            1,
            1.0,
        )
        .expect("mouse event")
    }

    pub fn run() {
        let which = std::env::args().nth(1).unwrap_or_else(|| "mosaic".into());
        let item = match which.as_str() {
            "rect" => Item::Tool(Tool::Rect),
            "arrow" => Item::Tool(Tool::Arrow),
            "pen" => Item::Tool(Tool::Pen),
            "text" => Item::Tool(Tool::Text),
            "undo" => Item::Undo,
            "save" => Item::Save,
            "copy" => Item::Copy,
            "weight" => Item::Weight(2),
            _ => Item::Tool(Tool::Mosaic),
        };

        let mtm = MainThreadMarker::new().expect("must run on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();

        let backend = litecap_platform::backend();
        backend.prepare().unwrap();
        let desktop = backend.monitors().unwrap();
        let frame = backend.capture_desktop(&desktop).unwrap();

        let height = desktop.bounds().height as f64;
        let to_screen = |x: f64, y: f64| (x, height - y);

        let region = Rect::new(300, 300, 401, 301);
        let (ax, ay) = to_screen(300.0, 300.0);
        let (bx, by) = to_screen(700.0, 600.0);

        // "weight" first picks the mosaic tool, so the options row exists and
        // its three dots are called after the tool they serve.
        let weight = which == "weight";
        let active = weight.then_some(Tool::Mosaic);
        let layout = toolbar::layout(active, false);
        let origin = toolbar::place(&layout, region, desktop.bounds());
        let button = layout
            .buttons
            .iter()
            .find(|b| b.item == item)
            .expect("button not in this layout");
        let (cx, cy) = button.rect.centre();
        let (hx, hy) = to_screen(origin.x as f64 + cx, origin.y as f64 + cy);
        println!("hovering {item:?} at ({hx}, {hy})");

        let mut events = vec![
            mouse(NSEventType::LeftMouseDown, ax, ay),
            mouse(NSEventType::LeftMouseDragged, (ax + bx) / 2.0, (ay + by) / 2.0),
            mouse(NSEventType::LeftMouseUp, bx, by),
        ];
        if weight {
            // Click the mosaic tool first; the toolbar grows a second row and
            // is re-placed, which is why the hover point was computed from the
            // layout that will be on screen rather than the one that is.
            let closed = toolbar::layout(None, false);
            let closed_origin = toolbar::place(&closed, region, desktop.bounds());
            let tool = closed
                .buttons
                .iter()
                .find(|b| b.item == Item::Tool(Tool::Mosaic))
                .expect("mosaic button");
            let (tcx, tcy) = tool.rect.centre();
            let (tx, ty) = to_screen(closed_origin.x as f64 + tcx, closed_origin.y as f64 + tcy);
            events.push(mouse(NSEventType::LeftMouseDown, tx, ty));
            events.push(mouse(NSEventType::LeftMouseUp, tx, ty));
        }
        // A bare move, which is what the hover path listens for.
        events.push(mouse(NSEventType::MouseMoved, hx, hy));
        for event in events {
            app.postEvent_atStart(&event, false);
        }

        // Blocks with the overlay on screen and the label showing. Whoever
        // started this takes the picture and then kills it.
        let _ = backend.select_region(frame, &desktop, &Config::default(), false);
    }
}
