//! The one place LiteCap uses the network.
//!
//! Two ways in. [`check_and_offer`] is the menu item: it says what it is
//! doing, reports the answer either way, and offers to install. [`quietly`] is
//! the one the clock asks, and it is silent in every direction -- no toast, no
//! dialog, no error box, nothing installed. All it can do is change what the
//! menu item says.
//!
//! Everything that arrives is treated as hostile until the signature check in
//! [`litecap_core::update`] says otherwise, on both paths.

use litecap_core::i18n;
use litecap_core::update::{self, Manifest};
use litecap_platform::Backend;

/// Check the feed and, if there is something newer, offer to install it.
///
/// Returns whether an update was installed. The caller has to quit when it
/// was: the replacement has already been spawned and is waiting for this
/// process to let go of the single-instance claim. Staying alive leaves the
/// old code running against a new executable on disk, which reads to the user
/// as "the update did nothing".
pub fn check_and_offer(backend: &dyn Backend) -> bool {
    let strings = i18n::current();

    let Some(feed) = update::FEED_URL else {
        let _ = backend.message_box(litecap_core::APP_NAME, strings.update_disabled);
        return false;
    };
    if !update::is_configured() {
        let _ = backend.message_box(litecap_core::APP_NAME, strings.update_disabled);
        return false;
    }

    match run(backend, feed) {
        Ok(Outcome::UpToDate) => {
            let _ = backend.message_box(litecap_core::APP_NAME, strings.update_current);
            false
        }
        Ok(Outcome::Declined) => false,
        Ok(Outcome::Installed) => true,
        Err(message) => {
            let _ = backend.message_box(
                litecap_core::APP_NAME,
                &i18n::fill(strings.update_failed, &[&message]),
            );
            false
        }
    }
}

/// Ask the feed, tell nobody, and report a newer version if there is one.
///
/// Every failure is swallowed on purpose. This runs without the user having
/// asked for anything, so there is no error here worth interrupting them for:
/// a laptop that is offline, a feed that is briefly unreachable, a signature
/// that does not check out -- all of them mean the same thing today, which is
/// that the menu item keeps saying what it said before. The next check comes
/// round in a day.
pub fn quietly(backend: &dyn Backend) -> Option<String> {
    let feed = update::FEED_URL?;
    if !update::is_configured() {
        return None;
    }
    let manifest_bytes = backend.fetch(feed).ok()?;
    let signature = backend.fetch(&update::signature_url(feed)).ok()?;
    let signature = String::from_utf8(signature).ok()?;
    let manifest = update::read_manifest(&manifest_bytes, signature.trim()).ok()?;
    update::is_newer(&manifest).then(|| manifest.version.to_string())
}

enum Outcome {
    UpToDate,
    Declined,
    Installed,
}

fn run(backend: &dyn Backend, feed: &str) -> Result<Outcome, String> {
    let strings = i18n::current();

    // Every step below blocks, and LiteCap has no window to spin in: without
    // these the user picks "Check for Updates" from the menu and nothing
    // whatsoever happens until the answer arrives. The confirmation toast is
    // non-modal and already knows how to get out of the way.
    let _ = backend.confirm(strings.update_checking, None);

    // Two fetches: the manifest, and the signature over exactly those bytes.
    let manifest_bytes = backend.fetch(feed).map_err(|e| e.to_string())?;
    let signature = backend
        .fetch(&update::signature_url(feed))
        .map_err(|e| e.to_string())?;
    let signature =
        String::from_utf8(signature).map_err(|_| "the signature is not text".to_string())?;

    // Nothing in the manifest is believed before this line.
    let manifest =
        update::read_manifest(&manifest_bytes, signature.trim()).map_err(|e| e.to_string())?;

    if !update::is_newer(&manifest) {
        return Ok(Outcome::UpToDate);
    }

    if !offer(backend, &manifest)? {
        return Ok(Outcome::Declined);
    }

    let _ = backend.confirm(strings.update_downloading, None);
    let image = backend.fetch(&manifest.url).map_err(|e| e.to_string())?;
    // The signed manifest vouches for the payload, so this ties the two
    // together: a download that does not match it never reaches the installer.
    update::check_download(&manifest, &image).map_err(|e| e.to_string())?;

    let _ = backend.confirm(strings.update_installing, None);
    backend
        .install_update(&image, &manifest.version.to_string())
        .map_err(|e| e.to_string())?;
    // Deliberately *not* modal. The replacement has already been spawned and
    // is waiting for this process to release the single-instance claim, so a
    // dialog here holds the new version off the screen for as long as the box
    // sits unanswered -- and past the point where it gives up waiting. The
    // toast says the same thing without blocking anything.
    let _ = backend.confirm(strings.update_restart, None);
    Ok(Outcome::Installed)
}

fn offer(backend: &dyn Backend, manifest: &Manifest) -> Result<bool, String> {
    let strings = i18n::current();
    let title = i18n::fill(strings.update_available, &[&manifest.version.to_string()]);
    backend
        .ask(
            &title,
            &manifest.notes,
            strings.button_install,
            strings.button_skip,
        )
        .map_err(|e| e.to_string())
}
