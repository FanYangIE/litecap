//! Screen Recording permission.
//!
//! macOS gates every form of screen capture behind a TCC permission the user
//! grants in System Settings. Two things about it are easy to get wrong, and
//! both of them bit this app:
//!
//! 1. **The answer is decided once per process.** A copy of LiteCap that was
//!    running before the permission was granted keeps being refused until it
//!    is relaunched — which is why Apple's own dialog offers "Quit & Reopen".
//!    LiteCap therefore treats a permission failure as *possibly stale* and
//!    offers to relaunch itself, rather than telling the user to go and enable
//!    a setting that is already enabled.
//! 2. **The preflight is advisory.** It is a question to a cache, not to the
//!    window server, so it must never be allowed to veto a capture that would
//!    have succeeded — nor to claim one will. LiteCap attempts the capture first
//!    and only consults the preflight afterwards, to decide what to *say*
//!    about a failure.
//!
//! LiteCap never asks for the permission *at launch*. That becomes a prompt on
//! every launch whenever the grant does not stick, and at that moment there is
//! nothing useful to tell the user anyway. On macOS 14 and later it never asks
//! at all: ScreenCaptureKit raises the system prompt on its own the first time
//! a capture needs it.
//!
//! **macOS 13 is the exception, and it has to be.** There is no
//! ScreenCaptureKit call on that path -- `CGDisplayCreateImage` does not
//! prompt, it just quietly returns the wallpaper -- and `capture.rs` gates it
//! behind the preflight so that never reaches the user. Which means that
//! without [`request`], nothing in the entire app would ever raise the prompt
//! on 13: the gate refuses, no prompt appears, and by rule 3 below the app is
//! therefore never listed in System Settings, so the user cannot grant the
//! permission that would open the gate. That deadlock shipped once. It is the
//! reason [`request`] exists, and it is called from the capture path -- when
//! the user has just pressed the hotkey and is asking for exactly this -- and
//! never from startup.
//!
//! That has a consequence for how failures are reported, handled in
//! `mod.rs`'s `report_error`: the *first* failure of a run is the one that
//! coincides with the system's own prompt, so it gets a toast rather than a
//! dialog. A modal at that moment lands squarely on top of the thing the user
//! has to answer.
//!
//! And it is not only a matter of tidiness. **TCC lists an application in
//! System Settings only once its prompt has been answered.** (Rule 3.) Anything that
//! takes the user away from that prompt without answering it — including,
//! embarrassingly, LiteCap's own "Open System Settings" button — leaves them
//! looking at a list that does not contain LiteCap, with no way to add it and no
//! explanation. That loop was reported from a real machine before this was
//! understood. The system prompt must be allowed to stand.

use crate::PlatformError;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    /// Whether this process has Screen Recording. Does not prompt. Reflects
    /// the state as of this process's launch.
    fn CGPreflightScreenCaptureAccess() -> bool;

    /// Raises the system prompt, if it has never been answered on this
    /// machine. If it has, this returns the standing answer without showing
    /// anything.
    fn CGRequestScreenCaptureAccess() -> bool;
}

/// What the user has to do, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Granted,
    Denied,
}

pub(crate) fn check() -> Access {
    if unsafe { CGPreflightScreenCaptureAccess() } {
        Access::Granted
    } else {
        Access::Denied
    }
}

/// Ask the system to put the question to the user.
///
/// Only for the macOS 13 capture path, and only from a capture the user just
/// asked for -- see the module comment. The answer is deliberately ignored by
/// the caller: even a "yes" does not help *this* process, because TCC decides
/// at launch, so the capture fails either way and the existing relaunch offer
/// takes it from there. What matters is that the prompt was shown at all,
/// because that is what puts LiteCap in the System Settings list.
pub(crate) fn request() -> bool {
    unsafe { CGRequestScreenCaptureAccess() }
}

/// System Settings, opened straight at the right pane.
pub(crate) const SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// Where to send the user. Not translated: it is the literal path through a
/// settings app whose own labels are already in the user's language.
const SETTINGS_PATH: &str =
    "System Settings > Privacy & Security > Screen & System Audio Recording";

/// Turn a failed capture into the most useful error available.
///
/// The explanation comes from the translation catalogue; the settings path and
/// whatever ScreenCaptureKit said are appended, so a failure that is *not*
/// about permission is still diagnosable.
pub(crate) fn explain_failure(detail: Option<String>) -> PlatformError {
    let mut guidance = format!(
        "{}\n\n{}",
        litecap_core::i18n::current().permission_body,
        SETTINGS_PATH
    );
    if let Some(detail) = detail.filter(|d| !d.is_empty()) {
        guidance.push_str("\n\n");
        guidance.push_str(&detail);
    }
    PlatformError::PermissionDenied {
        what: "Screen Recording",
        guidance,
    }
}
