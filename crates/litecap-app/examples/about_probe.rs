//! Checks that the About box's address really is a link.
//!
//! Builds the same accessory label the backend builds, hands it to AppKit,
//! and reads the attributes back off it. A link that AppKit quietly dropped
//! renders as ordinary text and looks fine until somebody clicks it, so what
//! matters is whether `NSLinkAttributeName` survived the round trip -- which
//! is a question with an answer, unlike "does it look blue".
//!
//! Nothing is shown on screen and nothing is photographed.
//!
//! ```text
//! cargo run --release --example about_probe
//! ```

fn main() {
    #[cfg(target_os = "macos")]
    probe::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("about_probe only runs on macOS");
}

#[cfg(target_os = "macos")]
mod probe {
    use std::thread;
    use std::time::Duration;

    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

    use litecap_core::HOMEPAGE;

    pub fn run() {
        use objc2_app_kit::{NSLinkAttributeName, NSTextField};
        use objc2_foundation::{NSMutableAttributedString, NSRange, NSString, NSURL};

        let mtm = MainThreadMarker::new().expect("main thread");
        let _app = NSApplication::sharedApplication(mtm);
        // Accessory, and never activated: this must not steal the screen.
        _app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(15));
            eprintln!("FAIL watchdog");
            std::process::exit(3);
        });

        // The same construction `MacBackend::show_about` performs.
        let attributed =
            NSMutableAttributedString::from_nsstring(&NSString::from_str(HOMEPAGE));
        let range = NSRange::new(0, attributed.length());
        let url = NSURL::URLWithString(&NSString::from_str(HOMEPAGE)).expect("a valid URL");
        unsafe { attributed.addAttribute_value_range(NSLinkAttributeName, &url, range) };

        let label = NSTextField::labelWithAttributedString(&attributed, mtm);
        label.setSelectable(true);
        label.setAllowsEditingTextAttributes(true);
        label.sizeToFit();

        // Read it back off the live control, not off the string we made.
        let shown = label.attributedStringValue();
        let mut effective = NSRange::new(0, 0);
        let value = unsafe {
            shown.attribute_atIndex_effectiveRange(NSLinkAttributeName, 0, &mut effective)
        };
        println!("text            {}", shown.string());
        println!("link attribute  {}", if value.is_some() { "present" } else { "MISSING" });
        println!("covers          {} of {} characters", effective.length, shown.length());
        println!("selectable      {}", label.isSelectable());
        println!("keeps attrs     {}", label.allowsEditingTextAttributes());
        println!(
            "laid out        {:.0} x {:.0}",
            label.frame().size.width,
            label.frame().size.height
        );

        let ok = value.is_some()
            && effective.length == shown.length()
            && label.isSelectable()
            && label.allowsEditingTextAttributes()
            && label.frame().size.width > 1.0;
        println!("{}", if ok { "PASS" } else { "FAIL" });
        std::process::exit(if ok { 0 } else { 1 });
    }
}
