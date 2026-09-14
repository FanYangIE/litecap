//! Explicit "Save as".
//!
//! The only code path in LiteCap that touches the filesystem. `NSSavePanel`
//! writes wherever the user chose — LiteCap never picks a folder, never remembers
//! one, and never lists a directory of its own accord.

use std::path::PathBuf;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSModalResponse, NSModalResponseOK, NSSavePanel};
use objc2_foundation::NSString;
use objc2_uniform_type_identifiers::UTType;

use crate::Result;

pub(crate) fn ask_save_path(
    mtm: MainThreadMarker,
    suggested_file_name: &str,
) -> Result<Option<PathBuf>> {
    let panel = NSSavePanel::savePanel(mtm);

    panel.setMessage(Some(&NSString::from_str(
        litecap_core::i18n::current().save_panel_title,
    )));
    panel.setNameFieldStringValue(&NSString::from_str(suggested_file_name));
    panel.setCanCreateDirectories(true);
    panel.setExtensionHidden(false);
    if let Some(png) = UTType::typeWithIdentifier(&NSString::from_str("public.png")) {
        // Keeps the .png extension attached even if the user retypes the
        // name without one.
        panel.setAllowedContentTypes(&objc2_foundation::NSArray::from_retained_slice(&[png]));
    }

    // An accessory app has no windows and is not frontmost, so the panel would
    // otherwise open behind whatever the user was looking at.
    let app = NSApplication::sharedApplication(mtm);
    super::activate_app(&app);

    let response: NSModalResponse = panel.runModal();
    if response != NSModalResponseOK {
        return Ok(None);
    }

    let Some(url) = panel.URL() else {
        return Ok(None);
    };
    let Some(path) = url.path() else {
        return Ok(None);
    };
    Ok(Some(PathBuf::from(path.to_string())))
}
