//! Small helpers shared by the Windows modules.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Graphics::Gdi::{
    CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
};

use litecap_core::image::{Bgra8, BPP};

use crate::PlatformError;

/// A NUL-terminated UTF-16 string for the `...W` APIs.
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn os_err(what: &'static str) -> PlatformError {
    PlatformError::Os {
        what,
        code: unsafe { GetLastError() },
    }
}

/// Header for a top-down 32-bit BGRA DIB.
///
/// Negative height is what makes it top-down, which matches [`Bgra8`]'s layout
/// exactly — so capture and painting both avoid a row-flip pass.
pub(crate) fn bgra_header(width: i32, height: i32) -> BITMAPINFO {
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width,
        biHeight: -height, // top-down
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: 0,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    info
}

/// A DIB section plus the pixels the GDI object is backed by.
pub(crate) struct DibSection {
    pub(crate) bitmap: HBITMAP,
    pub(crate) bits: *mut c_void,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl DibSection {
    /// Allocate a top-down 32bpp DIB section compatible with `hdc`.
    pub(crate) fn new(hdc: HDC, width: u32, height: u32) -> Result<Self, PlatformError> {
        let info = bgra_header(width as i32, height as i32);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = unsafe {
            CreateDIBSection(
                hdc,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            )
        };
        if bitmap.is_null() || bits.is_null() {
            return Err(os_err("CreateDIBSection"));
        }
        Ok(Self {
            bitmap,
            bits,
            width,
            height,
        })
    }

    /// Allocate and fill from an existing buffer.
    pub(crate) fn from_image(hdc: HDC, image: &Bgra8) -> Result<Self, PlatformError> {
        let dib = Self::new(hdc, image.width(), image.height())?;
        unsafe {
            std::ptr::copy_nonoverlapping(
                image.as_bytes().as_ptr(),
                dib.bits as *mut u8,
                image.as_bytes().len(),
            );
        }
        Ok(dib)
    }

    pub(crate) fn byte_len(&self) -> usize {
        self.width as usize * self.height as usize * BPP
    }

    /// Copy the pixels out into an owned buffer.
    pub(crate) fn to_image(&self) -> Result<Bgra8, PlatformError> {
        let mut buffer = vec![0u8; self.byte_len()];
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.bits as *const u8,
                buffer.as_mut_ptr(),
                buffer.len(),
            );
        }
        Bgra8::from_raw(self.width, self.height, buffer).map_err(PlatformError::Image)
    }

    /// Overwrite the pixels with zeroes before the object is released.
    ///
    /// Cheap hygiene so a cancelled capture is not left sitting in a GDI
    /// allocation that the heap may hand to another part of the process.
    pub(crate) fn wipe(&self) {
        unsafe { std::ptr::write_bytes(self.bits as *mut u8, 0, self.byte_len()) };
    }
}

impl Drop for DibSection {
    fn drop(&mut self) {
        use windows_sys::Win32::Graphics::Gdi::DeleteObject;
        self.wipe();
        unsafe { DeleteObject(self.bitmap as _) };
    }
}
