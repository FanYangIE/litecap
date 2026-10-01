//! Does a capture leave a screen-sized image behind?
//!
//! Runs the overlay round trip of `dismiss_probe` -- a synthetic black frame,
//! a dragged region, the tick, the clipboard, the confirmation -- several
//! times, and after each pass counts the screen-sized "CG Raster Data"
//! regions `vmmap` finds in this process, with the footprint beside it. A
//! count that climbs one per pass is a frame image nobody released.
//!
//! ```text
//! cargo run --release --example leak_probe -- [passes]
//! ```

fn main() {
    #[cfg(target_os = "macos")]
    probe::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("leak_probe only runs on macOS");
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
            let Some(bounds) = bounds(entry) else {
                continue;
            };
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

        report(
            &format!("pass {pass}: straight after select_region returned"),
            mtm,
        );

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
        // One pool per dispatch, as the tray loop does it.
        while std::time::Instant::now() < deadline {
            objc2::rc::autoreleasepool(|_| {
                let event = unsafe {
                    app.nextEventMatchingMask_untilDate_inMode_dequeue(
                        objc2_app_kit::NSEventMask::Any,
                        Some(&objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(
                            0.05,
                        )),
                        objc2_foundation::NSDefaultRunLoopMode,
                        true,
                    )
                };
                if let Some(event) = event {
                    app.sendEvent(&event);
                }
            });
        }
        let _ = report;
        println!("pass {pass}: {}", memory());
    }

    /// Screen-sized CG raster regions, and the footprint, of this process.
    fn memory() -> String {
        let pid = std::process::id().to_string();
        let vmmap = std::process::Command::new("vmmap")
            .arg(&pid)
            .output()
            .expect("vmmap");
        let text = String::from_utf8_lossy(&vmmap.stdout);
        let frames = text
            .lines()
            .filter(|l| l.starts_with("CG Raster Data"))
            .filter(|l| {
                l.split('[')
                    .nth(1)
                    .and_then(|r| r.split_whitespace().next())
                    .is_some_and(|size| {
                        size.ends_with('M')
                            && size[..size.len() - 1]
                                .parse::<f64>()
                                .is_ok_and(|m| m >= 20.0)
                    })
            })
            .count();
        let fp = std::process::Command::new("footprint")
            .args(["-p", &pid])
            .output()
            .expect("footprint");
        let fp = String::from_utf8_lossy(&fp.stdout);
        let total = fp
            .lines()
            .find_map(|l| l.split("Footprint: ").nth(1))
            .and_then(|r| r.split(" (").next())
            .unwrap_or("?")
            .to_string();
        format!("screen-sized CG raster regions = {frames}, footprint = {total}")
    }

    pub fn run() {
        // Nothing may leave the screen covered, whatever happens below.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(40));
            eprintln!("leak_probe: watchdog fired, aborting so the screen comes back");
            std::process::abort();
        });

        let mtm = MainThreadMarker::new().expect("must run on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();

        let real = std::env::args().any(|a| a == "--real");
        println!("real capture: {real}");
        let passes: u32 = std::env::args()
            .filter_map(|a| a.parse().ok())
            .next()
            .unwrap_or(6);
        println!("before: {}", memory());
        for pass in 1..=passes {
            round_trip(mtm, pass, real);
        }
        println!("done");
    }
}
