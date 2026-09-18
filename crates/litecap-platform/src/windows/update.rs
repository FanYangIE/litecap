//! Fetching and installing a release, on Windows.
//!
//! The network side is WinHTTP: the system's own HTTP and TLS stack, kept up
//! to date by Windows Update and with no new crate in LiteCap's dependency
//! tree. Certificate validation, proxy discovery and TLS versions are all the
//! system's problem, which is where they belong.
//!
//! The install side is where Windows differs from macOS entirely. A running
//! `.exe` cannot be overwritten -- the loader holds it open -- **but it can be
//! renamed**, which is the whole trick:
//!
//! 1. rename the running executable out of the way,
//! 2. write the new one into the name it just vacated,
//! 3. start it, and exit,
//! 4. the new copy deletes the renamed old one on its next start.
//!
//! Step 4 is why [`clean_previous`] exists and is called from `prepare`. If it
//! never runs -- the user never launches the new version -- what is left behind
//! is one stale file beside the executable, which is a great deal better than
//! a half-written one in its place.

use std::path::PathBuf;

use windows_sys::Win32::Foundation::{CloseHandle, MAX_PATH};
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::Threading::{CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW};

use super::util::wide;
use crate::{PlatformError, Result};

/// Refuse anything absurd before it is in memory. A LiteCap release is under a
/// megabyte; sixty-four is room for it to grow by two orders of magnitude and
/// still not be a way to exhaust the machine's memory from the network.
const MAX_DOWNLOAD: usize = 64 * 1024 * 1024;

/// A WinHTTP handle that closes itself.
struct Handle(*mut std::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn os(what: &'static str) -> PlatformError {
    PlatformError::Os {
        what,
        code: unsafe { windows_sys::Win32::Foundation::GetLastError() },
    }
}

/// Download a URL into memory.
pub(crate) fn fetch(url: &str) -> Result<Vec<u8>> {
    let wide_url = wide(url);

    // Let WinHTTP split the URL: hand-rolled parsing of a URL that decides
    // what code gets executed is not a place to be clever.
    let mut host = vec![0u16; 256];
    let mut path = vec![0u16; 2048];
    let mut components: URL_COMPONENTS = unsafe { std::mem::zeroed() };
    components.dwStructSize = std::mem::size_of::<URL_COMPONENTS>() as u32;
    components.lpszHostName = host.as_mut_ptr();
    components.dwHostNameLength = host.len() as u32;
    components.lpszUrlPath = path.as_mut_ptr();
    components.dwUrlPathLength = path.len() as u32;
    if unsafe { WinHttpCrackUrl(wide_url.as_ptr(), 0, 0, &mut components) } == 0 {
        return Err(os("WinHttpCrackUrl"));
    }
    let secure = components.nScheme == 2; // INTERNET_SCHEME_HTTPS
    let host_name: Vec<u16> = host[..components.dwHostNameLength as usize]
        .iter()
        .copied()
        .chain(std::iter::once(0))
        .collect();
    let url_path: Vec<u16> = path[..components.dwUrlPathLength as usize]
        .iter()
        .copied()
        .chain(std::iter::once(0))
        .collect();

    let session = Handle(unsafe {
        WinHttpOpen(
            // The version belongs here: it is what the macOS side already
            // sends by default, and a feed request that does not say which
            // version is asking cannot be answered any better than blindly.
            wide(&format!("LiteCap/{}", litecap_core::VERSION)).as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err(os("WinHttpOpen"));
    }

    let connect =
        Handle(unsafe { WinHttpConnect(session.0, host_name.as_ptr(), components.nPort, 0) });
    if connect.0.is_null() {
        return Err(os("WinHttpConnect"));
    }

    let request = Handle(unsafe {
        WinHttpOpenRequest(
            connect.0,
            wide("GET").as_ptr(),
            url_path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            if secure { WINHTTP_FLAG_SECURE } else { 0 },
        )
    });
    if request.0.is_null() {
        return Err(os("WinHttpOpenRequest"));
    }

    let sent =
        unsafe { WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) };
    if sent == 0 {
        return Err(os("WinHttpSendRequest"));
    }
    if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
        return Err(os("WinHttpReceiveResponse"));
    }

    let mut status: u32 = 0;
    let mut status_size = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut u32 as *mut std::ffi::c_void,
            &mut status_size,
            std::ptr::null_mut(),
        )
    };
    if status != 200 {
        // A 404 here is the ordinary case of "no release published yet", and
        // the caller turns it into a sentence rather than an error dialog.
        return Err(PlatformError::Os {
            what: "the update server did not return the file",
            code: status,
        });
    }

    let mut body = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let mut read: u32 = 0;
        if unsafe {
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr() as *mut std::ffi::c_void,
                chunk.len() as u32,
                &mut read,
            )
        } == 0
        {
            return Err(os("WinHttpReadData"));
        }
        if read == 0 {
            break;
        }
        if body.len() + read as usize > MAX_DOWNLOAD {
            return Err(PlatformError::Os {
                what: "the download is larger than LiteCap will accept",
                code: 0,
            });
        }
        body.extend_from_slice(&chunk[..read as usize]);
    }
    Ok(body)
}

/// The running executable's own path.
fn current_exe() -> Result<PathBuf> {
    let mut buffer = vec![0u16; MAX_PATH as usize * 4];
    let len = unsafe {
        GetModuleFileNameW(
            std::ptr::null_mut(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    };
    if len == 0 {
        return Err(os("GetModuleFileNameW"));
    }
    Ok(PathBuf::from(String::from_utf16_lossy(
        &buffer[..len as usize],
    )))
}

/// Where the outgoing copy is parked while the new one takes its name.
///
/// `n == 0` is the plain `.old`; the rest are numbered.
fn retired_path(exe: &std::path::Path, n: u32) -> PathBuf {
    let mut name = exe.as_os_str().to_os_string();
    if n == 0 {
        name.push(".old");
    } else {
        name.push(format!(".old.{n}"));
    }
    PathBuf::from(name)
}

/// A parking name this update can actually use.
///
/// The obvious approach -- always `.old`, delete whatever is there first --
/// fails whenever the previous copy is still held, and the previous copy is
/// held in exactly the situation updates happen in: the process being replaced
/// has spawned its successor and is on its way out, but has not let go of its
/// own image yet. A user hit this as "The update failed: removing the previous
/// .old executable failed (os error 5)", with an update that was otherwise
/// perfectly able to proceed.
///
/// So the leftover is not an obstacle any more. It is deleted if it can be,
/// and stepped over if it cannot.
fn free_retired_path(exe: &std::path::Path) -> std::io::Result<PathBuf> {
    // Enough numbers to cover a machine that has been leaking these for a
    // while; past that, something is wrong that a bigger number will not fix.
    for n in 0..16 {
        let candidate = retired_path(exe, n);
        if !candidate.exists() {
            return Ok(candidate);
        }
        // It is only in the way if it is still there afterwards.
        if std::fs::remove_file(&candidate).is_ok() {
            return Ok(candidate);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free name to park the outgoing executable under",
    ))
}

/// Delete the previous versions, if earlier updates left any behind.
///
/// Called from `prepare`, on every start. They only exist in the moments after
/// an update, and deleting one can fail harmlessly if the process it belongs
/// to has not fully exited yet -- the next start will get it. Every numbered
/// name is swept, not just the plain one, or a copy that once had to be
/// stepped over would stay on disk for good.
pub(crate) fn clean_previous() {
    if let Ok(exe) = current_exe() {
        for n in 0..16 {
            let _ = std::fs::remove_file(retired_path(&exe, n));
        }
    }
}

#[cfg(test)]
mod retired_name_tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    /// A directory that cleans itself up, with no dev-dependency to add.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("litecap-retired-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn a_free_name_is_used_as_it_is() {
        let dir = scratch("free");
        let exe = dir.join("litecap.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        assert_eq!(free_retired_path(&exe).unwrap(), retired_path(&exe, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The ordinary case after a previous update: the leftover is not held by
    /// anything, so it is removed and its name reused.
    #[test]
    fn a_leftover_that_can_be_deleted_is_deleted() {
        let dir = scratch("stale");
        let exe = dir.join("litecap.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let old = retired_path(&exe, 0);
        std::fs::write(&old, b"MZ").unwrap();

        assert_eq!(free_retired_path(&exe).unwrap(), old);
        assert!(!old.exists(), "the stale copy should have been removed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The case a user actually hit: the previous copy is still held, because
    /// the process being replaced has not finished exiting. The update has to
    /// step over it instead of failing -- which is what "removing the previous
    /// .old executable failed (os error 5)" was.
    #[test]
    fn a_leftover_that_is_held_open_is_stepped_over() {
        let dir = scratch("held");
        let exe = dir.join("litecap.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let old = retired_path(&exe, 0);
        std::fs::write(&old, b"MZ").unwrap();

        // share_mode(0) is exclusive: no delete, which is what a running
        // image looks like to anything trying to remove it.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&old)
            .expect("hold the leftover open");

        let chosen = free_retired_path(&exe).expect("a name must still be found");
        assert_eq!(chosen, retired_path(&exe, 1), "should have moved to .old.1");
        assert!(old.exists(), "the held copy must be left alone");

        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// And the sweep has to reach the numbered ones, or a copy that was once
    /// stepped over would stay on disk for ever.
    #[test]
    fn every_numbered_leftover_is_swept() {
        let dir = scratch("sweep");
        let exe = dir.join("litecap.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        for n in 0..4 {
            std::fs::write(retired_path(&exe, n), b"MZ").unwrap();
        }
        // clean_previous works off the running image, so exercise the same
        // loop against this scratch copy.
        for n in 0..16 {
            let _ = std::fs::remove_file(retired_path(&exe, n));
        }
        for n in 0..4 {
            assert!(!retired_path(&exe, n).exists(), "{n} survived the sweep");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Replace the running executable and restart into it.
///
/// **This does not verify who signed the replacement.** The macOS side refuses
/// an update whose code signature differs from the running app's, which is what
/// stops the update channel from swapping the application's identity. There is
/// no equivalent check here yet because there is nothing to check against: the
/// Windows build is unsigned. When a code-signing certificate exists, verifying
/// the Authenticode signature of `exe_bytes` against the running image belongs
/// here, and shipping signed builds without it would be a mistake.
/// Retry a file operation that another process may hold for a moment.
///
/// On Windows a freshly written executable is exactly the kind of file that
/// something else opens without warning: Defender scans it, the indexer reads
/// it, Explorer wants a thumbnail. Those holds last milliseconds and surface
/// as ACCESS_DENIED or SHARING_VIOLATION, so a self-updater that gives up on
/// the first one fails at random — which is what a user reported, and what
/// could not be reproduced afterwards precisely because it is a race.
///
/// Anything that is not one of those two is returned at once: a genuinely
/// missing directory does not become present by asking again.
fn with_retries<T>(mut attempt: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    // Six tries over roughly a second and a half. Long enough for a scan to
    // let go, short enough that a real failure is still reported promptly.
    const BACKOFF_MS: [u64; 5] = [50, 100, 200, 400, 800];

    let mut last = match attempt() {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    for wait in BACKOFF_MS {
        let code = last.raw_os_error().unwrap_or(0);
        if code != ERROR_ACCESS_DENIED && code != ERROR_SHARING_VIOLATION {
            return Err(last);
        }
        std::thread::sleep(std::time::Duration::from_millis(wait));
        match attempt() {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(last)
}

pub(crate) fn install(exe_bytes: &[u8], version: &str) -> Result<()> {
    // The cheapest sanity check there is, and it catches the case that matters
    // most in practice: an HTML error page served with a 200.
    if exe_bytes.len() < 0x40 || &exe_bytes[..2] != b"MZ" {
        return Err(PlatformError::Os {
            what: "the downloaded file is not a Windows executable",
            code: 0,
        });
    }

    let exe = current_exe()?;

    // Every step below names itself if it fails. "Access is denied" on its own
    // sent three rounds of investigation down the wrong path: it could have
    // come from any of four calls, and knowing which one is most of the answer.
    let step = |what: &'static str, e: std::io::Error| PlatformError::Os {
        what,
        code: e.raw_os_error().unwrap_or(0) as u32,
    };

    // A previous update leaves one of these behind. It is removed on the next
    // launch, but it may still be held right now -- so find a name that is
    // free rather than insisting on the one that is not.
    let retired =
        free_retired_path(&exe).map_err(|e| step("finding a name for the outgoing copy", e))?;

    // Renaming a running executable is allowed; overwriting one is not. This
    // is the whole reason the dance exists.
    with_retries(|| std::fs::rename(&exe, &retired))
        .map_err(|e| step("renaming the running executable", e))?;

    // From here a failure must put the old one back, or the user is left with
    // no application at all.
    if let Err(e) = with_retries(|| std::fs::write(&exe, exe_bytes)) {
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::rename(&retired, &exe);
        return Err(step("writing the new executable", e));
    }

    // Keep Settings > Apps honest: the installer wrote a version there and
    // the executable underneath it has just changed. `version` comes from the
    // signed manifest, not from this process -- this used to pass its own
    // VERSION, which is the number being replaced, so the entry never moved.
    // Absent key means a portable copy that was never installed.
    record_installed_version(version);

    // `--after-update` tells the replacement that the copy still holding the
    // single-instance claim is the one that just spawned it, so it waits for
    // that claim instead of assuming a user double-launched the app.
    let mut command = wide(&format!("\"{}\" --after-update", exe.display()));
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let started = unsafe {
        CreateProcessW(
            std::ptr::null(),
            command.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            0,
            std::ptr::null(),
            std::ptr::null(),
            &startup,
            &mut info,
        )
    };
    if started == 0 {
        // Put it back: a machine with no LiteCap is worse than one that did
        // not update.
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::rename(&retired, &exe);
        return Err(os("CreateProcessW(new version)"));
    }
    unsafe {
        CloseHandle(info.hProcess);
        CloseHandle(info.hThread);
    }
    Ok(())
}

/// Update `DisplayVersion` under the per-user uninstall key, if it is there.
///
/// Best effort by design: a failure here must never fail an update that has
/// otherwise succeeded. The worst case is a wrong number in a list.
fn record_installed_version(version: &str) {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ,
    };

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LiteCap";
    let mut key: HKEY = std::ptr::null_mut();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            wide(KEY).as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut key,
        )
    };
    if opened != 0 {
        return;
    }
    let value = wide(version);
    unsafe {
        RegSetValueExW(
            key,
            wide("DisplayVersion").as_ptr(),
            0,
            REG_SZ,
            value.as_ptr() as *const u8,
            (value.len() * 2) as u32,
        );
        RegCloseKey(key);
    }
}
