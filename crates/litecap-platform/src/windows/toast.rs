//! The "Copied" confirmation.
//!
//! Deliberately the smallest thing that can still be seen: a rounded,
//! click-through, never-activating window that fades out on a timer. It cannot
//! take focus, cannot be clicked, and cannot interrupt what the user does with
//! the clipboard next — which is the whole point of the product.

use std::cell::Cell;

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, FillRect, SelectObject, SetBkMode, SetTextColor,
    SetWindowRgn, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DT_CALCRECT, DT_CENTER, DT_SINGLELINE, FF_DONTCARE, FW_SEMIBOLD, HBRUSH, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, KillTimer, LoadCursorW,
    RegisterClassExW, SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, ShowWindow,
    GWLP_USERDATA, IDC_ARROW, LWA_ALPHA, SW_SHOWNOACTIVATE, WM_DESTROY, WM_PAINT, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use litecap_core::geom::{Rect, VirtualDesktop};

use super::util::{os_err, wide};
use crate::Result;

const CLASS_NAME: &str = "SnapConfirmation";
const TIMER_ID: usize = 1;
/// Long enough to register, short enough never to be in the way.
const VISIBLE_MS: u32 = 1_100;
const ALPHA: u8 = 235;

const COLOR_BG: COLORREF = 0x1A1A1A;
const COLOR_TEXT: COLORREF = 0x00F2F2F2;

thread_local! {
    /// At most one confirmation exists; a second capture replaces the first.
    static CURRENT: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
}

struct Toast {
    text: Vec<u16>,
    font: windows_sys::Win32::Graphics::Gdi::HFONT,
    background: HBRUSH,
}

/// Show the confirmation near `near` (the region just captured), or centred on
/// the primary monitor when there is no region.
pub(crate) fn show(text: &str, near: Option<Rect>, desktop: &VirtualDesktop) -> Result<()> {
    register_class()?;
    dismiss();

    let scale = desktop
        .primary()
        .map(|m| m.scale_percent)
        .unwrap_or(100)
        .max(50) as i32;
    let font = unsafe { make_font((14 * scale / 100).max(12)) };
    let wtext = wide(text);

    let (text_w, text_h) = unsafe { measure(font, &wtext) };
    let pad_x = 18 * scale / 100;
    let pad_y = 10 * scale / 100;
    let width = text_w + pad_x * 2;
    let height = text_h + pad_y * 2;

    let anchor = near
        .or_else(|| desktop.primary().map(|m| m.bounds))
        .unwrap_or_default();
    let x = anchor.x + (anchor.width - width) / 2;
    let y = anchor.bottom() + 12 * scale / 100;
    // Keep it on the desktop even when the selection touched the bottom edge.
    let desktop_bounds = desktop.bounds();
    let y = y
        .min(desktop_bounds.bottom() - height - 8)
        .max(desktop_bounds.y);
    let x = x.max(desktop_bounds.x).min(desktop_bounds.right() - width);

    let class = wide(CLASS_NAME);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            x,
            y,
            width,
            height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        // Nothing has been attached to the window yet, so release the GDI
        // objects here rather than leaking them on the error path.
        unsafe { DeleteObject(font as _) };
        return Err(os_err("CreateWindowExW(confirmation)"));
    }

    let state = Box::new(Toast {
        text: wtext,
        font,
        background: unsafe { CreateSolidBrush(COLOR_BG) },
    });

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        let radius = height.min(24);
        SetWindowRgn(
            hwnd,
            CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius),
            1,
        );
        SetLayeredWindowAttributes(hwnd, 0, ALPHA, LWA_ALPHA);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, TIMER_ID, VISIBLE_MS, None);
    }
    CURRENT.with(|c| c.set(hwnd));
    Ok(())
}

/// Remove the confirmation if one is on screen.
pub(crate) fn dismiss() {
    CURRENT.with(|c| {
        let hwnd = c.replace(std::ptr::null_mut());
        if !hwnd.is_null() {
            unsafe { DestroyWindow(hwnd) };
        }
    });
}

fn register_class() -> Result<()> {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    let mut failed = false;
    ONCE.call_once(|| {
        let class = wide(CLASS_NAME);
        let mut wc: WNDCLASSEXW = unsafe { std::mem::zeroed() };
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = unsafe { GetModuleHandleW(std::ptr::null()) };
        wc.hCursor = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) };
        wc.lpszClassName = class.as_ptr();
        if unsafe { RegisterClassExW(&wc) } == 0 {
            failed = true;
        }
    });
    if failed {
        return Err(os_err("RegisterClassExW(confirmation)"));
    }
    Ok(())
}

unsafe fn make_font(pixel_height: i32) -> windows_sys::Win32::Graphics::Gdi::HFONT {
    let face = wide("Segoe UI");
    CreateFontW(
        -pixel_height,
        0,
        0,
        0,
        FW_SEMIBOLD as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        (DEFAULT_PITCH | FF_DONTCARE) as u32,
        face.as_ptr(),
    )
}

unsafe fn measure(font: windows_sys::Win32::Graphics::Gdi::HFONT, text: &[u16]) -> (i32, i32) {
    let dc = CreateCompatibleDC(std::ptr::null_mut());
    if dc.is_null() {
        return (160, 32);
    }
    let previous = SelectObject(dc, font as _);
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    DrawTextW(dc, text.as_ptr(), -1, &mut r, DT_CALCRECT | DT_SINGLELINE);
    SelectObject(dc, previous);
    DeleteDC(dc);
    (r.right - r.left, r.bottom - r.top)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Toast;
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() && !ptr.is_null() {
                let toast = &*ptr;
                let mut client = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);
                FillRect(hdc, &client, toast.background);
                let previous = SelectObject(hdc, toast.font as _);
                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, COLOR_TEXT);
                let mut text_rect = client;
                DrawTextW(
                    hdc,
                    toast.text.as_ptr(),
                    -1,
                    &mut text_rect,
                    DT_SINGLELINE | DT_CENTER | windows_sys::Win32::Graphics::Gdi::DT_VCENTER,
                );
                SelectObject(hdc, previous);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_TIMER => {
            KillTimer(hwnd, TIMER_ID);
            dismiss();
            0
        }
        WM_DESTROY => {
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Toast;
            if !ptr.is_null() {
                let toast = Box::from_raw(ptr);
                DeleteObject(toast.font as _);
                DeleteObject(toast.background as _);
            }
            CURRENT.with(|c| {
                if c.get() == hwnd {
                    c.set(std::ptr::null_mut());
                }
            });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
