//! Does the overlay actually leave the screen after a commit?
//!
//! Shows the overlay over a synthetic (all-black) frame — so no Screen
//! Recording permission is needed — commits it with Return, and then asks
//! *the window server*, not AppKit, whether LiteCap still owns anything that
//! is on screen. Runs the round trip twice, because the overlay windows are
//! cached and reused and the reported hang happened on a repeat capture.
//!
//! ```text
//! cargo run --release --example dismiss_probe
//! ```

fn main() {
    #[cfg(target_os = "macos")]
    probe::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("dismiss_probe only runs on macOS");
}

#[cfg(target_os = "macos")]
mod probe {
    use std::ptr::NonNull;

    use objc2::rc::Retained;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventModifierFlags, NSEventType,
    };
    use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFType, CGPoint};
    use objc2_core_graphics::{
        kCGWindowBounds, kCGWindowNumber, kCGWindowOwnerPID, CGWindowListCopyWindowInfo,
        CGWindowListOption,
    };

    use litecap_core::frame::{Frame, Tile};
    use litecap_core::geom::Rect;
    use litecap_core::image::Bgra8;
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

    /// What the window server says this process still has on screen, as
    /// `(window number, width, height)`.
    fn onscreen_windows() -> Vec<(i64, i32, i32)> {
        let me = std::process::id() as i64;
        let Some(list) = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, 0)
        else {
            return Vec::new();
        };
        let mut layers = Vec::new();
        for index in 0..list.count() {
            let value = unsafe { list.value_at_index(index) };
            let Some(entry) = NonNull::new(value as *mut CFType) else {
                continue;
            };
            let entry: &CFDictionary =
                unsafe { std::mem::transmute::<&CFType, &CFDictionary>(entry.as_ref()) };
            if number(entry, unsafe { kCGWindowOwnerPID }) != Some(me) {
                continue;
            }
            let Some(bounds) = bounds(entry) else { continue };
            layers.push((
                number(entry, unsafe { kCGWindowNumber }).unwrap_or(-1),
                bounds.0,
                bounds.1,
            ));
        }
        layers
    }

    /// The `kCGWindowBounds` sub-dictionary, as `(width, height)`.
    fn bounds(entry: &CFDictionary) -> Option<(i32, i32)> {
        let key: &objc2_core_foundation::CFString = unsafe { kCGWindowBounds };
        let value = unsafe { entry.value(key as *const _ as *const _) };
        let dict = NonNull::new(value as *mut CFDictionary)?;
        let mut rect = objc2_core_foundation::CGRect::default();
        let ok = unsafe {
            objc2_core_graphics::CGRectMakeWithDictionaryRepresentation(
                Some(dict.as_ref()),
                &mut rect,
            )
        };
        ok.then_some((rect.size.width as i32, rect.size.height as i32))
    }

    fn number(entry: &CFDictionary, key: &objc2_core_foundation::CFString) -> Option<i64> {
        let value = unsafe { entry.value(key as *const _ as *const _) };
        let number = NonNull::new(value as *mut CFNumber)?;
        unsafe { CFRetained::retain(number) }.as_i64()
    }

    fn report(when: &str, mtm: MainThreadMarker) {
        let app = NSApplication::sharedApplication(mtm);
        let described: Vec<String> = app
            .windows()
            .iter()
            .map(|w| {
                format!(
                    "#{} visible={} level={}",
                    w.windowNumber(),
                    w.isVisible(),
                    w.level()
                )
            })
            .collect();
        println!("{when}:");
        println!("  AppKit windows: {described:?}");
        println!(
            "  on screen per window server (number, w, h): {:?}",
            onscreen_windows()
        );
    }

    fn round_trip(mtm: MainThreadMarker, pass: u32, real: bool) {
        let app = NSApplication::sharedApplication(mtm);
        let backend = litecap_platform::backend();
        let desktop = backend.monitors().unwrap();

        // Either the real capture path -- which is what drags
        // ScreenCaptureKit and ReplayKit across the app's window list -- or a
        // synthetic all-black frame, which needs no permission.
        let frame = if real {
            match backend.capture_desktop(&desktop) {
                Ok(frame) => frame,
                Err(e) => {
                    println!("pass {pass}: capture_desktop failed: {e}");
                    return;
                }
            }
        } else {
            let tiles: Vec<Tile> = desktop
                .monitors
                .iter()
                .map(|m| {
                    let (w, h) = m.pixel_size();
                    Tile {
                        bounds: m.bounds,
                        pixel_scale_percent: m.pixel_scale_percent,
                        image: Bgra8::black(w, h).unwrap(),
                    }
                })
                .collect();
            Frame::new(tiles)
        };

        let height = desktop.bounds().height as f64;
        let to_screen = |x: f64, y: f64| (x, height - y);
        let region = Rect::new(300, 300, 401, 301);
        let (ax, ay) = to_screen(300.0, 300.0);
        let (bx, by) = to_screen(700.0, 600.0);
        for event in [
            mouse(NSEventType::LeftMouseDown, ax, ay),
            mouse(NSEventType::LeftMouseDragged, (ax + bx) / 2.0, (ay + by) / 2.0),
            mouse(NSEventType::LeftMouseDragged, bx, by),
            mouse(NSEventType::LeftMouseUp, bx, by),
        ] {
            app.postEvent_atStart(&event, false);
        }
        // Commit the way the user did: a click on the green tick, not Return.
        let closed = litecap_core::toolbar::layout(None, Config::default().transfer_enabled);
        let origin = litecap_core::toolbar::place(&closed, region, desktop.bounds());
        let tick = closed
            .buttons
            .iter()
            .find(|b| b.item == litecap_core::toolbar::Item::Copy)
            .expect("tick button");
        let (cx, cy) = tick.rect.centre();
        let (tx, ty) = to_screen(origin.x as f64 + cx, origin.y as f64 + cy);
        for event in [
            mouse(NSEventType::LeftMouseDown, tx, ty),
            mouse(NSEventType::LeftMouseUp, tx, ty),
        ] {
            app.postEvent_atStart(&event, false);
        }

        let outcome = backend
            .select_region(frame, &desktop, &Config::default(), false)
            .expect("overlay");
        println!("pass {pass}: committed region {:?}", outcome.region);
        assert_eq!(outcome.region, Some(region));

        report(&format!("pass {pass}: straight after select_region returned"), mtm);

        // The rest of the real flow, which is what runs before the tray loop
        // gets its next turn: the clipboard, then the confirmation toast.
        if let Some(image) = outcome.image.as_ref() {
            match backend.copy_image(image) {
                Ok(()) => println!("pass {pass}: copied to the clipboard"),
                Err(e) => println!("pass {pass}: copy_image failed: {e}"),
            }
        }
        match backend.confirm("probe", outcome.region) {
            Ok(()) => println!("pass {pass}: confirmation shown"),
            Err(e) => println!("pass {pass}: confirm failed: {e}"),
        }
        report(&format!("pass {pass}: after clipboard + toast"), mtm);

        // Give AppKit and the window server a moment, the way the tray loop
        // would, then ask again.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(600);
        while std::time::Instant::now() < deadline {
            let event = unsafe {
                app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    objc2_app_kit::NSEventMask::Any,
                    Some(&objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(0.05)),
                    objc2_foundation::NSDefaultRunLoopMode,
                    true,
                )
            };
            if let Some(event) = event {
                app.sendEvent(&event);
            }
        }
        report(&format!("pass {pass}: 600ms later"), mtm);
        // The confirmation toast is allowed to still be up; a window the size
        // of a screen is not -- that is the bug this probe exists for.
        let desktop = desktop.bounds();
        let covering: Vec<_> = onscreen_windows()
            .into_iter()
            .filter(|(_, w, h)| *w >= desktop.width / 2 && *h >= desktop.height / 2)
            .collect();
        assert!(
            covering.is_empty(),
            "pass {pass}: the overlay is still on the screen after the capture ended: {covering:?}"
        );
    }

    pub fn run() {
        // Nothing may leave the screen covered, whatever happens below.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(20));
            eprintln!("dismiss_probe: watchdog fired, aborting so the screen comes back");
            std::process::abort();
        });

        let mtm = MainThreadMarker::new().expect("must run on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();

        let real = std::env::args().any(|a| a == "--real");
        println!("real capture: {real}");
        report("before any overlay", mtm);
        round_trip(mtm, 1, real);
        round_trip(mtm, 2, real);
        round_trip(mtm, 3, real);
        println!("done");
    }
}
