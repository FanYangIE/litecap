//! Screen capture.
//!
//! One `BitBlt` from the desktop DC into a top-down 32bpp DIB section covering
//! the whole virtual desktop. GDI rather than DXGI Desktop Duplication: the
//! duplication API needs a COM/D3D stack, per-adapter bookkeeping and its own
//! recovery paths for mode changes, which is a large amount of surface for a
//! tool whose job is one still frame. The known cost is documented in the
//! README (some hardware-protected content blits as black).
//!
//! `CAPTUREBLT` is included so layered windows (tooltips, some overlays) are
//! part of the frame, matching what the user sees.

use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, DeleteDC, GetDC, ReleaseDC, SelectObject, CAPTUREBLT, SRCCOPY,
};

use litecap_core::geom::{Rect, VirtualDesktop};
use litecap_core::image::Bgra8;

use super::util::{os_err, DibSection};
use crate::{PlatformError, Result};

/// Capture the whole virtual desktop.
///
/// The returned image's (0, 0) is the top-left of `desktop.bounds()`, i.e. the
/// mapping in [`VirtualDesktop::rect_to_buffer`].
pub(crate) fn capture_desktop(desktop: &VirtualDesktop) -> Result<Bgra8> {
    let bounds = desktop.bounds();
    if bounds.is_empty() {
        return Err(PlatformError::Os {
            what: "virtual desktop has zero area",
            code: 0,
        });
    }
    capture_rect(bounds)
}

/// Capture an arbitrary rectangle of the virtual desktop, in physical pixels.
fn capture_rect(rect: Rect) -> Result<Bgra8> {
    let width = rect.width as u32;
    let height = rect.height as u32;

    unsafe {
        let screen_dc = GetDC(std::ptr::null_mut());
        if screen_dc.is_null() {
            return Err(os_err("GetDC(desktop)"));
        }
        // From here on every early return has to release the screen DC, so the
        // work is done in a closure and the cleanup happens once.
        let result = (|| -> Result<Bgra8> {
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                return Err(os_err("CreateCompatibleDC"));
            }
            let dib = DibSection::new(mem_dc, width, height);
            let out = match dib {
                Err(e) => Err(e),
                Ok(dib) => {
                    let previous = SelectObject(mem_dc, dib.bitmap as _);
                    let ok = BitBlt(
                        mem_dc,
                        0,
                        0,
                        rect.width,
                        rect.height,
                        screen_dc,
                        rect.x,
                        rect.y,
                        SRCCOPY | CAPTUREBLT,
                    );
                    let image = if ok == 0 {
                        Err(os_err("BitBlt(desktop)"))
                    } else {
                        dib.to_image()
                    };
                    SelectObject(mem_dc, previous);
                    image
                }
            };
            DeleteDC(mem_dc);
            out
        })();
        ReleaseDC(std::ptr::null_mut(), screen_dc);

        result.map(|mut image| {
            // BitBlt leaves the alpha byte undefined; a 32bpp DIB with zero
            // alpha renders as an empty image in apps that honour it.
            image.make_opaque();
            image
        })
    }
}
