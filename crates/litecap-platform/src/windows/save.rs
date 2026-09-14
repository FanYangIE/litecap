//! Explicit "Save as".
//!
//! The only code path in LiteCap that touches the filesystem, and it only runs
//! when the user asks for it. The common file dialog is used so the file lands
//! wherever the user chose — LiteCap never picks a folder, never remembers one,
//! and never enumerates the user's directories.

use std::path::PathBuf;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};

use super::util::wide;
use crate::Result;

/// Maximum path length the dialog may hand back.
const PATH_BUFFER: usize = 32_768;

/// Show the system save dialog. `Ok(None)` means the user cancelled.
pub(crate) fn ask_save_path(owner: HWND, suggested_file_name: &str) -> Result<Option<PathBuf>> {
    // "Label\0pattern\0...\0\0"
    let filter: Vec<u16> = "PNG image (*.png)\0*.png\0All files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title = wide("Save screenshot");
    let default_extension = wide("png");

    let mut file_buffer: Vec<u16> = vec![0; PATH_BUFFER];
    for (slot, ch) in file_buffer
        .iter_mut()
        .zip(suggested_file_name.encode_utf16())
    {
        *slot = ch;
    }

    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = file_buffer.as_mut_ptr();
    ofn.nMaxFile = PATH_BUFFER as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.lpstrDefExt = default_extension.as_ptr();
    // NOCHANGEDIR matters: without it the dialog would move the process's
    // working directory to wherever the user last browsed.
    ofn.Flags = OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;

    let chosen = unsafe { GetSaveFileNameW(&mut ofn) };
    if chosen == 0 {
        // Either cancelled or an extended error; both mean "no file".
        return Ok(None);
    }

    let end = file_buffer.iter().position(|c| *c == 0).unwrap_or(0);
    if end == 0 {
        return Ok(None);
    }
    Ok(Some(PathBuf::from(String::from_utf16_lossy(
        &file_buffer[..end],
    ))))
}
