//! Start LiteCap when the user logs in.
//!
//! The per-user `Run` key, not a service and not a scheduled task: it needs no
//! administrator, it is visible to the user in Task Manager where they would
//! look for it, and removing it removes every trace. LiteCap installs per user
//! for the same reason, so the path it records is one the user owns.
//!
//! Windows keeps a second opinion about the entry. Switching an app off under
//! Task Manager's *Startup apps* does not delete the `Run` value; it writes a
//! flag under `StartupApproved\Run` that overrules it. Reading only the first
//! would leave a ticked checkbox next to an app that never starts, so this
//! reports that state instead of lying about it — the same distinction macOS
//! draws with `SMAppService`.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_BINARY,
};

use super::util::wide;

/// What Windows says about our startup entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Enabled,
    Disabled,
    /// The entry exists, but the user has switched it off in Task Manager.
    /// Ticking our own checkbox cannot override that.
    NeedsApproval,
    /// LiteCap cannot tell where its own executable is, so it has nothing to
    /// register. Should not happen outside a broken environment.
    Unavailable,
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const VALUE: &str = "LiteCap";

fn exe_path() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// The command line to register: the executable in quotes, so a path with a
/// space in it (`C:\Users\Some Name\...`) is still one argument.
fn command() -> Option<String> {
    let exe = exe_path()?;
    Some(format!("\"{}\"", exe.display()))
}

fn open(path: &str, access: u32) -> Option<HKEY> {
    let mut key: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            wide(path).as_ptr(),
            0,
            access,
            &mut key,
        )
    };
    (status == ERROR_SUCCESS).then_some(key)
}

/// Whether Task Manager has vetoed the entry.
///
/// The value is a twelve-byte blob whose first byte is the flag: even means
/// enabled, odd means the user turned it off. Absent means never touched,
/// which is the same as enabled.
fn user_disabled() -> bool {
    let mut data = [0u8; 12];
    let mut size = data.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(APPROVED_KEY).as_ptr(),
            wide(VALUE).as_ptr(),
            RRF_RT_REG_BINARY,
            std::ptr::null_mut(),
            data.as_mut_ptr() as *mut c_void,
            &mut size,
        )
    };
    status == ERROR_SUCCESS && data[0] % 2 == 1
}

fn registered() -> bool {
    let mut size = 0u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            wide(VALUE).as_ptr(),
            // RRF_RT_REG_SZ
            0x0000_0002,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    status == ERROR_SUCCESS
}

pub(crate) fn state() -> State {
    if command().is_none() {
        return State::Unavailable;
    }
    if !registered() {
        return State::Disabled;
    }
    if user_disabled() {
        return State::NeedsApproval;
    }
    State::Enabled
}

/// Turn the entry on or off, and report what the system says afterwards
/// rather than what was asked for.
pub(crate) fn set(enabled: bool) -> State {
    let Some(command) = command() else {
        return State::Unavailable;
    };
    let Some(key) = open(RUN_KEY, KEY_SET_VALUE | KEY_READ) else {
        return State::Unavailable;
    };

    unsafe {
        if enabled {
            let value: Vec<u16> = std::ffi::OsStr::new(&command)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            RegSetValueExW(
                key,
                wide(VALUE).as_ptr(),
                0,
                REG_SZ,
                value.as_ptr() as *const u8,
                (value.len() * 2) as u32,
            );
        } else {
            // Absent is the off state; a value of "" would still be launched.
            RegDeleteValueW(key, wide(VALUE).as_ptr());
        }
        RegCloseKey(key);
    }

    state()
}
