//! Opens the Settings window and leaves it there to be photographed.
//!
//! The window sizes itself to its contents and relabels itself when the
//! language changes, so a new row and a new translated control are exactly
//! the kind of change that looks fine in the code and wrong on screen.

fn main() {
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
        let mtm = MainThreadMarker::new().expect("main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
    }
    let backend = litecap_platform::backend();
    let _ = backend.show_settings(&litecap_core::Config::default());
}
