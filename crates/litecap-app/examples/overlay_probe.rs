//! Drives the whole overlay — select, pick a tool, draw, commit — with
//! synthetic events, so the interactive path can be smoke-tested without
//! hands. See `docs/MANUAL-TESTS.md`.
//!
//! It has to run from inside `LiteCap.app` (macOS grants Screen Recording to an
//! application identity, not to a file):
//!
//! ```text
//! cargo build --release --example overlay_probe
//! cp target/release/examples/overlay_probe target/release/LiteCap.app/Contents/MacOS/
//! codesign --force --sign - target/release/LiteCap.app
//! target/release/LiteCap.app/Contents/MacOS/overlay_probe
//! ```

fn main() {
    #[cfg(target_os = "macos")]
    probe::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("overlay_probe only runs on macOS");
}

#[cfg(target_os = "macos")]
mod probe {
    use objc2::rc::Retained;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventModifierFlags, NSEventType,
    };
    use objc2_core_foundation::CGPoint;
    use objc2_foundation::NSString;

    use litecap_core::annotate::{Tool, PALETTE};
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

    fn key(code: u16) -> Retained<NSEvent> {
        let characters = NSString::from_str("\r");
        NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            CGPoint::new(0.0, 0.0),
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            &characters,
            &characters,
            false,
            code,
        )
        .expect("key event")
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("must run on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();

        let backend = litecap_platform::backend();
        backend.prepare().unwrap();
        let desktop = backend.monitors().unwrap();
        let frame = backend.capture_desktop(&desktop).unwrap();
        println!("desktop {:?}", desktop.bounds());

        // AppKit screen coordinates grow upward from the bottom of the
        // primary display; LiteCap's grow downward from its top-left.
        let height = desktop.bounds().height as f64;
        let to_screen = |x: f64, y: f64| (x, height - y);

        // The drag that frames the shot. `from_corners_inclusive` makes the
        // result one unit wider and taller than the distance dragged.
        let region = Rect::new(300, 300, 401, 301);
        let (ax, ay) = to_screen(300.0, 300.0);
        let (bx, by) = to_screen(700.0, 600.0);
        for event in [
            mouse(NSEventType::LeftMouseDown, ax, ay),
            mouse(
                NSEventType::LeftMouseDragged,
                (ax + bx) / 2.0,
                (ay + by) / 2.0,
            ),
            mouse(NSEventType::LeftMouseDragged, bx, by),
            mouse(NSEventType::LeftMouseUp, bx, by),
        ] {
            app.postEvent_atStart(&event, false);
        }

        // The toolbar's position follows from the crop, so its buttons can be
        // clicked without looking at the screen. Its *layout* follows from the
        // active tool, so each click is aimed using the layout that will be on
        // screen at that moment — which is also the two-step flow under test:
        // no options exist until a tool has been chosen.
        let closed = toolbar::layout(None, false);
        assert!(
            closed.options_panel.is_none(),
            "a fresh selection must not offer colours"
        );
        let closed_origin = toolbar::place(&closed, region, desktop.bounds());
        let tool_button = closed
            .buttons
            .iter()
            .find(|b| b.item == Item::Tool(Tool::Rect))
            .expect("rectangle button");
        let (bx, by) = tool_button.rect.centre();
        let (tool_x, tool_y) = to_screen(closed_origin.x as f64 + bx, closed_origin.y as f64 + by);
        println!("tool row at {closed_origin:?}; rectangle button at ({tool_x}, {tool_y})");

        // Once the rectangle tool is on, the options row exists and the whole
        // toolbar has been re-placed because it is taller.
        let opened = toolbar::layout(Some(Tool::Rect), false);
        assert!(
            opened.options_panel.is_some(),
            "choosing a tool must open its options"
        );
        let opened_origin = toolbar::place(&opened, region, desktop.bounds());
        let colour_index = 4; // blue, so it cannot be confused with the default
        let colour_button = opened
            .buttons
            .iter()
            .find(|b| b.item == Item::Color(colour_index))
            .expect("colour button");
        let (bx, by) = colour_button.rect.centre();
        let (col_x, col_y) = to_screen(opened_origin.x as f64 + bx, opened_origin.y as f64 + by);
        println!("options row opened; colour button at ({col_x}, {col_y})");

        let (dx0, dy0) = to_screen(350.0, 350.0);
        let (dx1, dy1) = to_screen(500.0, 430.0);
        let (dx2, dy2) = to_screen(600.0, 500.0);
        for event in [
            mouse(NSEventType::LeftMouseDown, tool_x, tool_y),
            mouse(NSEventType::LeftMouseUp, tool_x, tool_y),
            mouse(NSEventType::LeftMouseDown, col_x, col_y),
            mouse(NSEventType::LeftMouseUp, col_x, col_y),
            mouse(NSEventType::LeftMouseDown, dx0, dy0),
            mouse(NSEventType::LeftMouseDragged, dx1, dy1),
            mouse(NSEventType::LeftMouseUp, dx2, dy2),
        ] {
            app.postEvent_atStart(&event, false);
        }
        app.postEvent_atStart(&key(36), false); // Return commits.

        let outcome = backend
            .select_region(frame, &desktop, &Config::default(), false)
            .expect("overlay");

        println!("region: {:?}", outcome.region);
        assert_eq!(outcome.region, Some(region));
        let image = outcome.image.expect("the overlay produced no image");
        println!("image: {}x{}", image.width(), image.height());
        // This display is Retina, so the crop comes back at twice its size in
        // desktop units.
        assert_eq!(
            (image.width(), image.height()),
            (region.width as u32 * 2, region.height as u32 * 2)
        );

        // The rectangle must be in the colour chosen from the *options* row,
        // which is what proves the second level of the toolbar works.
        let want = PALETTE[colour_index];
        let ink = image
            .as_bytes()
            .chunks_exact(4)
            .filter(|px| px[0] == want.b && px[1] == want.g && px[2] == want.r)
            .count();
        println!("pixels in the chosen colour: {ink}");
        assert!(
            ink > 500,
            "the tool click, the colour click, or the drawing did not take effect"
        );

        // And nothing may be drawn in the default colour: that would mean the
        // options row was ignored and the style never changed.
        let default = PALETTE[0];
        let stray = image
            .as_bytes()
            .chunks_exact(4)
            .filter(|px| px[0] == default.b && px[1] == default.g && px[2] == default.r)
            .count();
        println!("pixels in the default colour: {stray}");
        assert!(
            stray < 100,
            "the colour choice from the options row was ignored"
        );

        println!("overlay round trip ok: tool row -> options row -> draw -> commit");
    }
}
