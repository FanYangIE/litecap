//! DPI awareness.
//!
//! LiteCap declares per-monitor-aware v2 **before creating any window**. That one
//! call is what makes every other coordinate in the program trustworthy: the
//! virtual desktop, monitor rectangles, cursor positions and the overlay's own
//! geometry all become physical pixels, so a 150% laptop screen next to a 100%
//! external monitor needs no scaling arithmetic anywhere.
//!
//! It is done at runtime instead of through an application manifest so the
//! build needs no resource compiler; the fallbacks cover the (unsupported, but
//! harmless) case of an older Windows.

use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SetProcessDPIAware;

/// Returns true when full per-monitor v2 awareness was granted.
pub(crate) fn make_process_dpi_aware() -> bool {
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0 {
            return true;
        }
        // Windows 8.1 and older: system-DPI awareness is the best available.
        // Coordinates stay consistent, they are just not per-monitor.
        SetProcessDPIAware();
        false
    }
}
