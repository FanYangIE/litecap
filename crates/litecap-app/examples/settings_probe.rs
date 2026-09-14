//! Opens the Settings window and leaves it there to be photographed.
//!
//! The window sizes itself to its contents and relabels itself when the
//! language changes, so a new row and a new translated control are exactly
//! the kind of change that looks fine in the code and wrong on screen.
//!
//! Takes an optional BCP 47 tag -- `settings_probe fr` -- because the row
//! that fits in English is the row that overflows in French.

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
    if let Some(tag) = std::env::args().nth(1) {
        match litecap_core::i18n::Language::from_tag(&tag) {
            Some(language) => litecap_core::i18n::use_language(language),
            None => eprintln!("no such language: {tag}"),
        }
    }
    let backend = litecap_platform::backend();
    let _ = backend.show_settings(&litecap_core::Config::default());
}
