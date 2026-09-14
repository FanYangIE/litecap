//! Starting LiteCap when the user logs in.
//!
//! LiteCap is driven entirely by a global hotkey, which means a copy that is not
//! running is not merely absent — it is a hotkey that does nothing. The user
//! presses `⌃⌥A`, no overlay appears, and there is nothing on screen to explain
//! why. Every reboot would put them back in that state. So for this app a login
//! item is not a convenience: it is the difference between working and appearing
//! broken.
//!
//! **The system owns this setting, not the config file.** `SMAppService` keeps
//! the state, and the user can change it from System Settings › General ›
//! Login Items without LiteCap ever running. Mirroring it into `litecap.toml`
//! would create a second answer that goes stale the moment they do — so nothing
//! here is persisted by LiteCap, and the checkbox in Settings reads the system
//! every time it is shown.
//!
//! Off until the user asks. Registering a login item at install time is
//! something a screenshot tool has no business doing unasked.

use objc2_foundation::NSBundle;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

/// What the system says about our login item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    /// Runs at login.
    Enabled,
    /// Does not run at login.
    Disabled,
    /// Registered, but switched off by the user in System Settings. Toggling
    /// the checkbox cannot override that, and pretending otherwise would leave
    /// a ticked box next to an app that never starts.
    NeedsApproval,
    /// No login item can be managed — LiteCap is running as a bare binary
    /// rather than from an app bundle, which is normal during development.
    Unavailable,
}

fn service() -> objc2::rc::Retained<SMAppService> {
    unsafe { SMAppService::mainAppService() }
}

pub(crate) fn state() -> State {
    // Asked of the bundle rather than of SMAppService, because the status code
    // cannot tell these apart: a bare executable and an app that has simply
    // never been registered both answer `NotFound`.
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return State::Unavailable;
    }
    match unsafe { service().status() } {
        SMAppServiceStatus::Enabled => State::Enabled,
        SMAppServiceStatus::RequiresApproval => State::NeedsApproval,
        // Two codes mean "does not start at login", and which one comes back
        // depends on history rather than on anything the user could see: an app
        // that has never been registered answers `NotFound`, one that was
        // registered and then unregistered answers `NotRegistered`. Both are
        // the same fact. Measured on macOS 26 -- reading `NotFound` as a
        // failure instead is what made this module look broken on first run.
        _ => State::Disabled,
    }
}

/// Turn the login item on or off.
///
/// Returns what the system reports *afterwards* rather than what was asked
/// for: registering can succeed and still land in `NeedsApproval`, and the
/// checkbox must show what is true, not what was intended.
pub(crate) fn set(enabled: bool) -> State {
    let service = service();
    let result = if enabled {
        unsafe { service.registerAndReturnError() }
    } else {
        unsafe { service.unregisterAndReturnError() }
    };
    if let Err(error) = result {
        // Not fatal and not worth a dialog: the checkbox re-reads the system
        // below and will simply fail to move, which is the honest outcome.
        eprintln!(
            "litecap: login item {}: {error}",
            if enabled { "register" } else { "unregister" }
        );
    }
    state()
}
