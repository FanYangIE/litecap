//! Clipboard output.
//!
//! Two formats are published for one image:
//!
//! * `CF_DIB` — a 24-bit bottom-up DIB. Every Win32 app understands it, and
//!   24-bit sidesteps the "32-bit DIB with an undefined alpha byte pastes as
//!   an empty rectangle" bug that bites Office and older editors.
//! * `PNG` — the registered format modern apps (browsers, Figma, Slack,
//!   Chromium-based editors) prefer.
//!
//! Nothing else is written: no file, no history, no temp path.

use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Threading::Sleep;

use litecap_core::image::Bgra8;

use super::util::{os_err, wide};
use crate::{PlatformError, Result};

/// `CF_DIB`, the packed-DIB clipboard format.
const CF_DIB: u32 = 8;

/// The clipboard is a single global lock; another app may hold it for a moment
/// (clipboard managers are the usual culprit). Retry briefly instead of
/// failing the capture the user just made.
const OPEN_ATTEMPTS: u32 = 12;
const OPEN_RETRY_MS: u32 = 20;

/// Put plain text on the clipboard.
///
/// Only used by the delivery panel's "copy link". Nothing else in LiteCap
/// writes text, and the link it writes is short-lived by design.
pub(crate) fn copy_text(text: &str) -> Result<()> {
    /// `CF_UNICODETEXT`.
    const CF_UNICODETEXT: u32 = 13;
    let utf16 = wide(text);
    let bytes = std::mem::size_of_val(&utf16[..]);

    let _guard = ClipboardGuard::open()?;
    unsafe {
        EmptyClipboard();
        let handle = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if handle.is_null() {
            return Err(os_err("GlobalAlloc(text)"));
        }
        let locked = GlobalLock(handle);
        if locked.is_null() {
            GlobalFree(handle);
            return Err(os_err("GlobalLock(text)"));
        }
        std::ptr::copy_nonoverlapping(utf16.as_ptr() as *const u8, locked as *mut u8, bytes);
        GlobalUnlock(handle);
        if SetClipboardData(CF_UNICODETEXT, handle as HANDLE).is_null() {
            // Ownership passes to the clipboard only on success; until then
            // the block is still ours to free.
            GlobalFree(handle);
            return Err(os_err("SetClipboardData(text)"));
        }
    }
    Ok(())
}

pub(crate) fn copy_image(image: &Bgra8) -> Result<()> {
    let dib = image.to_dib_bgr24();
    let png = image.to_png().map_err(PlatformError::Image)?;
    let png_format = unsafe { RegisterClipboardFormatW(wide("PNG").as_ptr()) };

    let _guard = ClipboardGuard::open()?;
    unsafe {
        if EmptyClipboard() == 0 {
            return Err(os_err("EmptyClipboard"));
        }
        publish(CF_DIB, &dib)?;
        if png_format != 0 {
            publish(png_format, &png)?;
        }
    }
    Ok(())
}

/// Hand one buffer to the clipboard. On success the OS owns the memory.
unsafe fn publish(format: u32, bytes: &[u8]) -> Result<()> {
    let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
    if handle.is_null() {
        return Err(os_err("GlobalAlloc"));
    }
    let dest = GlobalLock(handle);
    if dest.is_null() {
        GlobalFree(handle);
        return Err(os_err("GlobalLock"));
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), dest as *mut u8, bytes.len());
    GlobalUnlock(handle);

    if SetClipboardData(format, handle as HANDLE).is_null() {
        // Ownership did not transfer, so the block is still ours to release.
        let err = os_err("SetClipboardData");
        GlobalFree(handle);
        return Err(err);
    }
    Ok(())
}

/// Closes the clipboard however the caller leaves the function.
struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self> {
        for attempt in 0..OPEN_ATTEMPTS {
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return Ok(ClipboardGuard);
            }
            if attempt + 1 < OPEN_ATTEMPTS {
                unsafe { Sleep(OPEN_RETRY_MS) };
            }
        }
        Err(PlatformError::ClipboardBusy)
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}
