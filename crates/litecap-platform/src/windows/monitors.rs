//! Monitor enumeration.
//!
//! Runs only after [`super::dpi::make_process_dpi_aware`], so every rectangle
//! Windows hands back is already in physical pixels — the coordinate space the
//! rest of LiteCap uses.

use windows_sys::Win32::Foundation::{BOOL, LPARAM, RECT, TRUE};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

use litecap_core::geom::{Monitor, Rect, VirtualDesktop};

use super::util::os_err;
use crate::Result;

/// Enumerate every monitor on the virtual desktop.
pub(crate) fn enumerate() -> Result<VirtualDesktop> {
    let mut monitors: Vec<Monitor> = Vec::new();
    let ok = unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enum_proc),
            &mut monitors as *mut Vec<Monitor> as LPARAM,
        )
    };
    if ok == 0 {
        return Err(os_err("EnumDisplayMonitors"));
    }
    // Primary first, then left-to-right: stable ordering makes logs readable.
    monitors.sort_by_key(|m| (!m.is_primary, m.bounds.x, m.bounds.y));
    Ok(VirtualDesktop::new(monitors))
}

unsafe extern "system" fn enum_proc(
    monitor: HMONITOR,
    _dc: HDC,
    _clip: *mut RECT,
    data: LPARAM,
) -> BOOL {
    let out = &mut *(data as *mut Vec<Monitor>);

    let mut info: MONITORINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(monitor, &mut info) == 0 {
        // Skip a monitor we cannot describe rather than aborting the capture.
        return TRUE;
    }

    let r = info.rcMonitor;
    out.push(Monitor {
        id: monitor as usize as i64,
        bounds: Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top),
        scale_percent: effective_scale_percent(monitor),
        // Windows lays monitors out in physical pixels once the process is
        // per-monitor-DPI-aware, so a desktop unit already *is* a pixel.
        pixel_scale_percent: 100,
        is_primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
    });
    TRUE
}

/// DPI scale in percent; 100 when the shell will not say.
fn effective_scale_percent(monitor: HMONITOR) -> u32 {
    let mut dpi_x: u32 = 0;
    let mut dpi_y: u32 = 0;
    let hr = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    if hr < 0 || dpi_x == 0 {
        return 100;
    }
    dpi_x * 100 / 96
}
