//! Drives the overlay through the pixel-adjustment keys and prints the crop
//! it ended up with, so the arithmetic is checked against a number rather
//! than against a photograph.
//!
//! The overlay runs its own event loop on the main thread, so the keystrokes
//! come from a second thread posting real CGEvents — the same path a keyboard
//! takes, which is what makes this a test of the wiring and not of the core.
//!
//! ```text
//! cargo build --release --example adjust_probe
//! cp target/release/examples/adjust_probe target/release/LiteCap.app/Contents/MacOS/
//! codesign --force --sign - target/release/LiteCap.app
//! target/release/LiteCap.app/Contents/MacOS/adjust_probe
//! ```

fn main() {
    #[cfg(target_os = "macos")]
    probe::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("adjust_probe only runs on macOS");
}

#[cfg(target_os = "macos")]
mod probe {
    use std::thread;
    use std::time::Duration;

    use objc2_core_foundation::CGPoint;
    use objc2_core_graphics::{
        CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton,
    };

    use litecap_core::frame::{Frame, Tile};
    use litecap_core::image::Bgra8;
    use litecap_core::geom::VirtualDesktop;
    use litecap_core::Config;

    /// A frame the probe draws itself.
    ///
    /// Capturing the real desktop needs Screen Recording, and re-signing the
    /// bundle to carry a probe revokes that grant. Nothing here is testing the
    /// capture path, so it supplies its own pixels instead of asking for a
    /// permission it does not need.
    fn synthetic(desktop: &VirtualDesktop) -> Frame {
        let tiles = desktop
            .monitors
            .iter()
            .map(|m| {
                let (w, h) = m.pixel_size();
                let mut pixels = vec![0u8; (w * h * 4) as usize];
                for y in 0..h {
                    for x in 0..w {
                        let dark = ((x / 40) + (y / 40)) % 2 == 0;
                        let o = ((y * w + x) * 4) as usize;
                        let v = if dark { 0x30 } else { 0xD0 };
                        pixels[o] = v;
                        pixels[o + 1] = v;
                        pixels[o + 2] = v;
                        pixels[o + 3] = 0xFF;
                    }
                }
                Tile {
                    bounds: m.bounds,
                    pixel_scale_percent: m.pixel_scale_percent,
                    image: Bgra8::from_raw(w, h, pixels).expect("tile"),
                }
            })
            .collect();
        Frame::new(tiles)
    }

    const KEY_RIGHT: u16 = 124;
    const KEY_DOWN: u16 = 125;
    const KEY_RETURN: u16 = 36;

    fn post(event: objc2_core_foundation::CFRetained<CGEvent>) {
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }

    fn mouse(kind: CGEventType, at: (i32, i32)) {
        if let Some(e) = CGEvent::new_mouse_event(
            None,
            kind,
            CGPoint::new(at.0 as f64, at.1 as f64),
            CGMouseButton::Left,
        ) {
            post(e);
        }
    }

    fn key(code: u16, flags: CGEventFlags) {
        for down in [true, false] {
            if let Some(e) = CGEvent::new_keyboard_event(None, code, down) {
                CGEvent::set_flags(Some(&e), flags);
                post(e);
            }
            thread::sleep(Duration::from_millis(30));
        }
        thread::sleep(Duration::from_millis(90));
    }

    fn script() {
        thread::sleep(Duration::from_secs(4));

        // A selection from 300,250 to 700,500. Corners are inclusive, so the
        // crop is 401 x 251.
        mouse(CGEventType::MouseMoved, (300, 250));
        thread::sleep(Duration::from_millis(200));
        mouse(CGEventType::LeftMouseDown, (300, 250));
        for step in 1..=8 {
            mouse(
                CGEventType::LeftMouseDragged,
                (300 + 50 * step, 250 + 31 * step),
            );
            thread::sleep(Duration::from_millis(50));
        }
        mouse(CGEventType::LeftMouseUp, (700, 498));
        thread::sleep(Duration::from_millis(600));

        // Five nudges right, three grows right, two shrinks from the bottom.
        for _ in 0..5 {
            key(KEY_RIGHT, CGEventFlags::empty());
        }
        for _ in 0..3 {
            key(KEY_RIGHT, CGEventFlags::MaskCommand);
        }
        for _ in 0..2 {
            key(KEY_DOWN, CGEventFlags::MaskShift);
        }
        key(KEY_RETURN, CGEventFlags::empty());
    }

    pub fn run() {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

        let mtm = MainThreadMarker::new().expect("main thread");
        let app = NSApplication::sharedApplication(mtm);
        // Regular, not Accessory: synthetic keystrokes go to whatever is
        // frontmost, and an accessory app that never truly activates sends
        // them into somebody else's window.
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.activate();

        let backend = litecap_platform::backend();
        backend.prepare().expect("prepare");
        let desktop = backend.monitors().expect("monitors");
        let frame = synthetic(&desktop);

        // A watchdog, because this probe puts a full-screen window over
        // everything: if the synthetic events do not land, it must take the
        // screen back by itself rather than wait to be killed.
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(25));
            eprintln!("REGION watchdog: the overlay never committed");
            std::process::exit(3);
        });
        thread::spawn(script);

        let outcome = backend
            .select_region(frame, &desktop, &Config::default(), false)
            .expect("overlay");
        match outcome.region {
            Some(r) => {
                println!("REGION {}x{}@{},{}", r.width, r.height, r.x, r.y);
                println!("EXPECT 404x249@305,250");
            }
            None => println!("REGION cancelled"),
        }
    }
}
