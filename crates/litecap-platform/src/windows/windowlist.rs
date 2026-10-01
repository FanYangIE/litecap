//! What is on screen, so a capture can snap to a whole window.
//!
//! `EnumWindows` walks top-level windows in Z order, front to back, which is
//! exactly the order [`litecap_core::selection`] wants: the first window a
//! point falls inside is the one the user can actually see, and therefore the
//! only one they could have meant.
//!
//! Geometry comes from `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`
//! rather than `GetWindowRect`. Since Vista the latter includes the invisible
//! resize border and drop shadow -- on Windows 11 that is around 7 physical
//! pixels of nothing on three sides, so snapping to it would frame every
//! window with a margin of desktop the user did not ask for.
//!
//! The bounds are already in LiteCap's units: physical pixels, virtual-desktop
//! space, top-left origin, because the process is per-monitor-v2 DPI aware.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, TRUE};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
};

use litecap_core::geom::Rect;

/// The smallest window worth offering, in pixels. Below this it is a helper
/// window nobody wants a picture of.
const MIN_SIDE: i32 = 40;

/// Every on-screen window, front to back.
///
/// Empty when nothing qualifies, which leaves snapping switched off rather
/// than snapping to something wrong.
pub(crate) fn onscreen() -> Vec<Rect> {
    let mut found: Vec<Rect> = Vec::new();
    unsafe {
        EnumWindows(
            Some(collect),
            &mut found as *mut Vec<Rect> as isize as LPARAM,
        );
    }
    found
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let found = &mut *(lparam as *mut Vec<Rect>);

    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return TRUE;
    }
    // Tool windows are palettes and helpers that never appear in the task
    // switcher; the taskbar and the desktop host are both caught here too.
    if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 {
        return TRUE;
    }
    // LiteCap's own windows are offered like anyone else's -- Settings, a
    // message box, a pin are things a user may want a picture of -- all but
    // the overlay. It does not exist yet when this runs, and the tray's host
    // window is invisible; the class check keeps it out regardless.
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == GetCurrentProcessId() {
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if len > 0 && String::from_utf16_lossy(&class[..len as usize]) == super::overlay::CLASS_NAME {
            return TRUE;
        }
    }
    // "Cloaked" is how Windows hides a window that still exists and still
    // reports a position: a UWP app suspended in the background, or a window
    // living on another virtual desktop. Without this check, switching desktops
    // leaves a full-size phantom that swallows every hover.
    let mut cloaked = 0u32;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED as u32,
        &mut cloaked as *mut u32 as *mut c_void,
        std::mem::size_of::<u32>() as u32,
    ) == 0
        && cloaked != 0
    {
        return TRUE;
    }

    let mut rect: RECT = std::mem::zeroed();
    // The DWM answer is the visible frame; GetWindowRect is the fallback for
    // the windows DWM will not describe, shadow and all.
    let ok = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS as u32,
        &mut rect as *mut RECT as *mut c_void,
        std::mem::size_of::<RECT>() as u32,
    ) == 0;
    if !ok && GetWindowRect(hwnd, &mut rect) == 0 {
        return TRUE;
    }

    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width >= MIN_SIDE && height >= MIN_SIDE {
        found.push(Rect::new(rect.left, rect.top, width, height));
    }
    TRUE
}
