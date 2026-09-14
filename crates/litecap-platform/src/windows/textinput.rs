//! Typing on a capture.
//!
//! A real `EDIT` control is put on the overlay for the duration, rather than
//! LiteCap collecting keystrokes itself. That is the only way to get input
//! methods: typing Chinese, Japanese or Korean means a composition buffer,
//! candidate windows and an undetermined string, all of which Windows already
//! implements and none of which a hand-rolled key handler would.
//!
//! The one thing the overlay must respect is that composition: while the IME
//! is composing, Return and Escape belong to it -- Return confirms a candidate
//! -- so they may not be read as "finish" and "cancel" until it is over. The
//! control is subclassed for exactly that: it forwards those two keys to the
//! overlay as [`WM_TEXT_DONE`] / [`WM_TEXT_CANCEL`], but only when
//! [`is_composing`] says the IME is not holding them.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, SetBkColor, SetTextColor, HBRUSH, HDC, HFONT,
};
use windows_sys::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, GCS_COMPSTR,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_RETURN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DestroyWindow, GetWindowLongPtrW, GetWindowTextLengthW,
    GetWindowTextW, PostMessageW, SendMessageW, SetWindowLongPtrW, ES_AUTOHSCROLL, ES_MULTILINE,
    GWLP_USERDATA, GWLP_WNDPROC, WM_APP, WM_KEYDOWN, WM_SETFONT, WS_CHILD, WS_VISIBLE,
};

/// `EM_SETSEL`. Lives in the Controls header rather than WindowsAndMessaging,
/// and pulling in that whole feature for one constant is not worth it.
const EM_SETSEL: u32 = 0x00B1;

use litecap_core::annotate::{Pt, Style};
use litecap_core::geom::Rect;

use super::util::wide;

/// Posted to the overlay when the user is done typing.
pub(crate) const WM_TEXT_DONE: u32 = WM_APP + 1;
/// Posted to the overlay when the user abandons the label.
pub(crate) const WM_TEXT_CANCEL: u32 = WM_APP + 2;

/// An open text field, waiting for the user to finish typing.
pub(crate) struct TextInput {
    hwnd: HWND,
    font: HFONT,
    brush: HBRUSH,
    /// Where the text will be anchored, in desktop units.
    pub(crate) at: Pt,
    /// The label being re-edited, if this is not a new one.
    pub(crate) editing: Option<usize>,
    /// Text colour, for `WM_CTLCOLOREDIT`.
    pub(crate) colour: u32,
}

/// Put a text field on `parent` at `frame` (client pixels of that window).
///
/// `initial` is empty for a new label and the current wording when an existing
/// one is being edited; in that case it starts out selected, so retyping
/// replaces it and an arrow key keeps it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn begin(
    parent: HWND,
    instance: *mut c_void,
    frame: Rect,
    at: Pt,
    style: Style,
    initial: &str,
    font: HFONT,
    editing: Option<usize>,
) -> Option<TextInput> {
    let class = wide("EDIT");
    let text = wide(initial);
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32 | ES_MULTILINE as u32,
            frame.x,
            frame.y,
            frame.width,
            frame.height,
            parent,
            std::ptr::null_mut(),
            instance as _,
            std::ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        return None;
    }

    let colour = (style.color.b as u32) << 16 | (style.color.g as u32) << 8 | style.color.r as u32;
    // Faint backing so the caret is findable over a busy screenshot, without
    // hiding what is underneath. GDI has no alpha here, so this is a flat dark
    // grey rather than the translucent panel macOS gets.
    let brush = unsafe { CreateSolidBrush(0x1C_1C_1C) };

    unsafe {
        SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
        if !initial.is_empty() {
            // Select it all: retyping replaces, an arrow key keeps.
            SendMessageW(hwnd, EM_SETSEL, 0, -1);
        }
        // Subclassed so Return and Escape can reach the overlay. Stored in
        // USERDATA so the replacement proc can chain to the original.
        let original = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, edit_proc as *const () as isize);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, original);
        SetFocus(hwnd);
    }

    Some(TextInput {
        hwnd,
        font,
        brush,
        at,
        editing,
        colour,
    })
}

impl TextInput {
    pub(crate) fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// What has been typed so far.
    pub(crate) fn text(&self) -> String {
        unsafe {
            let len = GetWindowTextLengthW(self.hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buffer = vec![0u16; len as usize + 1];
            let written = GetWindowTextW(self.hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
            String::from_utf16_lossy(&buffer[..written.max(0) as usize])
        }
    }

    /// Paint the field's own text and background.
    pub(crate) fn colour_control(&self, hdc: HDC) -> HBRUSH {
        unsafe {
            SetTextColor(hdc, self.colour);
            SetBkColor(hdc, 0x1C_1C_1C);
        }
        self.brush
    }

    /// Take the field off screen.
    pub(crate) fn end(self, parent: HWND) {
        unsafe {
            // Order matters: the control has to go before the font it is
            // using, or GDI is asked to delete an object still selected.
            DestroyWindow(self.hwnd);
            DeleteObject(self.font as _);
            DeleteObject(self.brush as _);
            SetFocus(parent);
        }
    }
}

/// True while an input method is mid-composition.
///
/// Return and Escape belong to the IME then: Return confirms a candidate, and
/// treating it as "finish typing" would commit half a word and close the field
/// out from under someone typing Chinese.
fn is_composing(hwnd: HWND) -> bool {
    unsafe {
        let context = ImmGetContext(hwnd);
        if context.is_null() {
            return false;
        }
        let len = ImmGetCompositionStringW(context, GCS_COMPSTR, std::ptr::null_mut(), 0);
        ImmReleaseContext(hwnd, context);
        len > 0
    }
}

/// The subclass procedure: lifts Return and Escape out, passes everything else
/// to the real `EDIT` -- including every IME message, which is the whole point
/// of using a real control.
unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let original = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if msg == WM_KEYDOWN && !is_composing(hwnd) {
        let parent = windows_sys::Win32::UI::WindowsAndMessaging::GetParent(hwnd);
        if wparam as u32 == VK_RETURN as u32 {
            PostMessageW(parent, WM_TEXT_DONE, 0, 0);
            return 0;
        }
        if wparam as u32 == VK_ESCAPE as u32 {
            PostMessageW(parent, WM_TEXT_CANCEL, 0, 0);
            return 0;
        }
    }
    if original != 0 {
        CallWindowProcW(
            Some(std::mem::transmute(original)),
            hwnd,
            msg,
            wparam,
            lparam,
        )
    } else {
        windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}
