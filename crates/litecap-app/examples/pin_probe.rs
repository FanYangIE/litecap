//! Pins a synthetic image and drives it through every gesture, so the pin
//! window can be photographed without taking the screen over with an overlay.
//!
//! Each step prints what it did and pauses, and the caller screenshots
//! between steps. The image is a coarse checkerboard with a bright cross
//! through the middle: at 1:1 the squares are exact, so a wrong scale or a
//! wrong flip is obvious in a photograph rather than a matter of opinion.
//!
//! ```text
//! cargo build --release --example pin_probe
//! cp target/release/examples/pin_probe target/release/LiteCap.app/Contents/MacOS/
//! codesign --force --sign - target/release/LiteCap.app
//! target/release/LiteCap.app/Contents/MacOS/pin_probe
//! ```

fn main() {
    #[cfg(target_os = "macos")]
    probe::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("pin_probe only runs on macOS");
}

#[cfg(target_os = "macos")]
mod probe {
    use std::time::Duration;

    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

    use litecap_core::geom::Rect;
    use litecap_core::image::Bgra8;

    /// A checkerboard with a cross through it, at `scale` pixels per unit.
    fn test_image(width: u32, height: u32, scale: u32) -> Bgra8 {
        let (w, h) = (width * scale, height * scale);
        let cell = 20 * scale;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let dark = ((x / cell) + (y / cell)) % 2 == 0;
                let on_cross = (x as i64 - (w / 2) as i64).abs() < scale as i64
                    || (y as i64 - (h / 2) as i64).abs() < scale as i64;
                let o = ((y * w + x) * 4) as usize;
                let (b, g, r) = if on_cross {
                    (0x2E, 0x9E, 0x4A)
                } else if dark {
                    (0x28, 0x28, 0x2C)
                } else {
                    (0xEC, 0xEC, 0xF0)
                };
                pixels[o] = b;
                pixels[o + 1] = g;
                pixels[o + 2] = r;
                pixels[o + 3] = 0xFF;
            }
        }
        Bgra8::from_raw(w, h, pixels).expect("test image")
    }

    /// Let the run loop breathe so AppKit actually draws.
    fn pump(app: &NSApplication, seconds: f64) {
        use objc2_foundation::{NSDate, NSDefaultRunLoopMode};
        let deadline = std::time::Instant::now() + Duration::from_secs_f64(seconds);
        while std::time::Instant::now() < deadline {
            let until = NSDate::dateWithTimeIntervalSinceNow(0.02);
            let event = unsafe {
                app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    objc2_app_kit::NSEventMask::Any,
                    Some(&until),
                    NSDefaultRunLoopMode,
                    true,
                )
            };
            if let Some(event) = event {
                app.sendEvent(&event);
            }
        }
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

        let backend = litecap_platform::backend();
        backend.prepare().expect("prepare");

        // Two pins at once: the second must not disturb the first.
        let scale = std::env::args()
            .nth(1)
            .and_then(|a| a.parse().ok())
            .unwrap_or(2);
        backend
            .pin_image(test_image(300, 220, scale), Rect::new(160, 140, 300, 220))
            .expect("pin one");
        backend
            .pin_image(test_image(200, 160, scale), Rect::new(520, 260, 200, 160))
            .expect("pin two");

        report("up");
        pump(&app, 2.0);
        wait_for_step(&app);

        // Drag the big pin down-right by 120,90 -- real CGEvents, so the whole
        // AppKit path is exercised rather than the state machine alone.
        drag(&app, (310, 250), (430, 340));
        report("dragged the big pin by 120,90 -> expect 280,230 300x220");
        pump(&app, 1.0);
        wait_for_step(&app);

        // Zoom the small pin in, anchored at its own centre.
        for _ in 0..6 {
            scroll(&app, (620, 340), 1);
        }
        report("zoomed the small pin in six notches -> expect it larger, still 2 pins");
        pump(&app, 1.0);
        wait_for_step(&app);

        // Close the big pin with a double click; the small one must survive.
        double_click(&app, (430, 340));
        report("double-clicked the big pin -> expect 1 pin left");
        pump(&app, 1.0);
        wait_for_step(&app);
        println!("STEP done");
    }

    /// Print what is actually pinned, so a step is checked by arithmetic
    /// rather than by measuring a photograph.
    fn report(what: &str) {
        let rects: Vec<String> = litecap_platform::pinned_rects()
            .iter()
            .map(|r| format!("{}x{}@{},{}", r.width, r.height, r.x, r.y))
            .collect();
        println!("STEP {what}  |  pins: [{}]", rects.join(", "));
    }

    /// Wait for the caller to take its photograph.
    fn wait_for_step(app: &NSApplication) {
        let marker = std::env::temp_dir().join(format!("litecap-pin-step-{}", std::process::id()));
        while !marker.exists() {
            pump(app, 0.1);
        }
        let _ = std::fs::remove_file(&marker);
    }

    // --- synthetic input ----------------------------------------------------

    fn post(event: objc2_core_foundation::CFRetained<objc2_core_graphics::CGEvent>) {
        use objc2_core_graphics::{CGEvent, CGEventTapLocation};
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }

    fn mouse_event(kind: objc2_core_graphics::CGEventType, at: (i32, i32), clicks: i64) {
        use objc2_core_foundation::CGPoint;
        use objc2_core_graphics::{CGEvent, CGEventField, CGMouseButton};
        let Some(event) = CGEvent::new_mouse_event(
            None,
            kind,
            CGPoint::new(at.0 as f64, at.1 as f64),
            CGMouseButton::Left,
        ) else {
            return;
        };
        if clicks > 1 {
            CGEvent::set_integer_value_field(Some(&event), CGEventField::MouseEventClickState, clicks);
        }
        post(event);
    }

    fn drag(app: &NSApplication, from: (i32, i32), to: (i32, i32)) {
        use objc2_core_graphics::CGEventType;
        mouse_event(CGEventType::MouseMoved, from, 1);
        pump(app, 0.2);
        mouse_event(CGEventType::LeftMouseDown, from, 1);
        pump(app, 0.2);
        for step in 1..=8 {
            let at = (
                from.0 + (to.0 - from.0) * step / 8,
                from.1 + (to.1 - from.1) * step / 8,
            );
            mouse_event(CGEventType::LeftMouseDragged, at, 1);
            pump(app, 0.05);
        }
        mouse_event(CGEventType::LeftMouseUp, to, 1);
        pump(app, 0.3);
    }

    fn double_click(app: &NSApplication, at: (i32, i32)) {
        use objc2_core_graphics::CGEventType;
        mouse_event(CGEventType::MouseMoved, at, 1);
        pump(app, 0.2);
        mouse_event(CGEventType::LeftMouseDown, at, 1);
        mouse_event(CGEventType::LeftMouseUp, at, 1);
        pump(app, 0.05);
        mouse_event(CGEventType::LeftMouseDown, at, 2);
        mouse_event(CGEventType::LeftMouseUp, at, 2);
        pump(app, 0.3);
    }

    fn scroll(app: &NSApplication, at: (i32, i32), notches: i32) {
        use objc2_core_graphics::{CGEvent, CGEventType, CGScrollEventUnit};
        mouse_event(CGEventType::MouseMoved, at, 1);
        pump(app, 0.05);
        if let Some(event) =
            CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Line, 1, notches, 0, 0)
        {
            post(event);
        }
        pump(app, 0.15);
    }
}
