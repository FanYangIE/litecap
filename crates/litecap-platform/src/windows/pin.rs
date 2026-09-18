//! Pinned captures: floating windows that stay on the screen.
//!
//! Unlike the overlay, a pin outlives the call that created it and runs no
//! event loop of its own — its messages are pumped by the application's main
//! loop, which is already sitting in `GetMessageW` with a null window filter
//! and so picks up every window on the thread.
//!
//! What a gesture *means* is [`litecap_core::pin`], shared with the macOS
//! backend; this only turns messages into it and paints the answer.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, Ellipse,
    EndPaint, FrameRect, InvalidateRect, LineTo, MoveToEx, SelectObject, SetStretchBltMode,
    StretchBlt, COLORONCOLOR, HALFTONE, HGDIOBJ, PAINTSTRUCT, PS_SOLID, SRCCOPY,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_OEM_4,
    VK_OEM_6, VK_OEM_MINUS, VK_OEM_PLUS, VK_RIGHT, VK_UP,
};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, LoadCursorW,
    RegisterClassExW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    CS_DBLCLKS, CS_DROPSHADOW, GWLP_USERDATA, IDC_SIZEALL, LWA_ALPHA, SWP_NOACTIVATE, SWP_NOZORDER,
    SW_SHOWNOACTIVATE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY,
    WM_PAINT, WM_RBUTTONDOWN, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use litecap_core::geom::{Point, Rect, RectF};
use litecap_core::image::Bgra8;
use litecap_core::pin::{Pin, PinEffect, PinKey};

use super::util::{os_err, wide, DibSection};
use super::{clipboard, monitors, save};
use crate::Result;

const CLASS_NAME: &str = "LiteCapPinWindow";

/// The hairline round a pin, so it reads as an object sitting on the desktop
/// rather than as part of it. A pale capture over a pale desktop has no edge
/// of its own at all.
const BORDER: COLORREF = 0x0055_5555;

/// Win32 stores a colour as `0x00BBGGRR`, which is the reverse of how it is
/// written down anywhere else.
const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as COLORREF) | ((g as COLORREF) << 8) | ((b as COLORREF) << 16)
}

/// Everything one pinned capture owns.
struct Entry {
    hwnd: HWND,
    /// The pixels, kept so the pin can still be copied or saved later.
    image: Bgra8,
    pin: Pin,
}

thread_local! {
    static PINS: RefCell<Vec<Box<Entry>>> = const { RefCell::new(Vec::new()) };
}

fn instance() -> windows_sys::Win32::Foundation::HMODULE {
    unsafe { GetModuleHandleW(std::ptr::null()) }
}

/// Where every pin currently sits, oldest first.
pub(crate) fn rects() -> Vec<Rect> {
    PINS.with(|pins| pins.borrow().iter().map(|e| e.pin.rect()).collect())
}

fn register_class() -> Result<()> {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    let mut failed = false;
    ONCE.call_once(|| {
        let class = wide(CLASS_NAME);
        let mut wc: WNDCLASSEXW = unsafe { std::mem::zeroed() };
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        // CS_DBLCLKS so two clicks arrive as a double click rather than as two
        // presses; CS_DROPSHADOW so the pin has a shadow the way every other
        // floating thing on Windows does.
        wc.style = CS_DBLCLKS | CS_DROPSHADOW;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = instance();
        // The pointer over a pin is always about moving it.
        wc.hCursor = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_SIZEALL) };
        wc.lpszClassName = class.as_ptr();
        if unsafe { RegisterClassExW(&wc) } == 0 {
            failed = true;
        }
    });
    if failed {
        return Err(os_err("RegisterClassExW(pin)"));
    }
    Ok(())
}

/// Put `image` on the screen as a floating window over `at`.
pub(crate) fn show(image: Bgra8, at: Rect) -> Result<()> {
    register_class()?;

    let mut pin = Pin::new(at);
    if let Ok(desktop) = monitors::enumerate() {
        pin.keep_reachable(&desktop);
    }
    let rect = pin.rect();

    let mut entry = Box::new(Entry {
        hwnd: std::ptr::null_mut(),
        image,
        pin,
    });

    let class = wide(CLASS_NAME);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance(),
            std::ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        return Err(os_err("CreateWindowExW(pin)"));
    }
    entry.hwnd = hwnd;

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, entry.as_mut() as *mut Entry as isize);
        SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        // No activation: a pin appears over whatever the user was doing and
        // leaves their keyboard where it was.
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    PINS.with(|pins| pins.borrow_mut().push(entry));
    Ok(())
}

/// Where the pointer is, in desktop units (physical pixels on Windows).
fn pointer() -> Point {
    let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut p) } == 0 {
        return Point::new(0, 0);
    }
    Point::new(p.x, p.y)
}

fn held(key: i32) -> bool {
    (unsafe { GetKeyState(key) } as u16 & 0x8000) != 0
}

/// Which [`PinKey`], if any, a virtual-key code stands for.
///
/// Control is the Windows spelling — Ctrl+C copies here exactly as it does
/// everywhere else on the system.
fn key_for(vk: u32, control: bool) -> Option<PinKey> {
    match (vk as u16, control) {
        (k, _) if k == VK_ESCAPE => Some(PinKey::Close),
        (k, _) if k == VK_LEFT => Some(PinKey::Nudge { dx: -1, dy: 0 }),
        (k, _) if k == VK_RIGHT => Some(PinKey::Nudge { dx: 1, dy: 0 }),
        (k, _) if k == VK_UP => Some(PinKey::Nudge { dx: 0, dy: -1 }),
        (k, _) if k == VK_DOWN => Some(PinKey::Nudge { dx: 0, dy: 1 }),
        (k, true) if k == b'W' as u16 => Some(PinKey::Close),
        (k, true) if k == b'C' as u16 => Some(PinKey::Copy),
        (k, true) if k == b'S' as u16 => Some(PinKey::Save),
        (k, _) if k == b'0' as u16 => Some(PinKey::ActualSize),
        (k, _) if k == VK_OEM_PLUS || k == 0x6B => Some(PinKey::ZoomIn),
        (k, _) if k == VK_OEM_MINUS || k == 0x6D => Some(PinKey::ZoomOut),
        (k, _) if k == VK_OEM_4 => Some(PinKey::Fade),
        (k, _) if k == VK_OEM_6 => Some(PinKey::Solidify),
        _ => None,
    }
}

fn apply(entry: &mut Entry, effect: PinEffect) {
    match effect {
        PinEffect::Idle => {}
        PinEffect::Redraw => reposition(entry),
        PinEffect::Close => unsafe {
            DestroyWindow(entry.hwnd);
        },
        PinEffect::Copy => {
            let _ = clipboard::copy_image(&entry.image);
        }
        PinEffect::Save => save_pin(entry),
    }
}

/// Move and resize the window to wherever the pin now says it belongs.
fn reposition(entry: &Entry) {
    let rect = entry.pin.rect();
    let alpha = (entry.pin.opacity() * 255.0).round().clamp(0.0, 255.0) as u8;
    unsafe {
        SetLayeredWindowAttributes(entry.hwnd, 0, alpha, LWA_ALPHA);
        SetWindowPos(
            entry.hwnd,
            std::ptr::null_mut(),
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        InvalidateRect(entry.hwnd, std::ptr::null(), 0);
    }
}

fn save_pin(entry: &Entry) {
    let suggested = super::wall_clock().suggested_file_name();
    let Ok(Some(path)) = save::ask_save_path(entry.hwnd, &suggested) else {
        return;
    };
    if let Ok(png) = entry.image.to_png() {
        let _ = std::fs::write(path, png);
    }
}

fn paint(entry: &Entry, hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }
        let rect = entry.pin.rect();
        let (dst_w, dst_h) = (rect.width.max(1), rect.height.max(1));

        if let Ok(dib) = DibSection::from_image(hdc, &entry.image) {
            let mem = CreateCompatibleDC(hdc);
            if !mem.is_null() {
                let previous: HGDIOBJ = SelectObject(mem, dib.bitmap as HGDIOBJ);
                // Enlarging a screenshot should stay crisp so single pixels
                // can be read; shrinking one needs smoothing or the text in
                // it turns to noise.
                let shrinking =
                    dst_w < entry.image.width() as i32 || dst_h < entry.image.height() as i32;
                SetStretchBltMode(hdc, if shrinking { HALFTONE } else { COLORONCOLOR });
                StretchBlt(
                    hdc,
                    0,
                    0,
                    dst_w,
                    dst_h,
                    mem,
                    0,
                    0,
                    entry.image.width() as i32,
                    entry.image.height() as i32,
                    SRCCOPY,
                );
                SelectObject(mem, previous);
                DeleteDC(mem);
            }
        }

        let brush = CreateSolidBrush(BORDER);
        if !brush.is_null() {
            let frame = RECT {
                left: 0,
                top: 0,
                right: dst_w,
                bottom: dst_h,
            };
            FrameRect(hdc, &frame, brush);
            DeleteObject(brush as HGDIOBJ);
        }

        if let Some(b) = entry.pin.is_hovered().then(|| entry.pin.close_button()).flatten() {
            draw_close_button(hdc, b);
        }

        EndPaint(hwnd, &ps);
    }
}

/// The close button: a dark disc with a white cross, drawn only while the
/// pointer is on the pin.
///
/// Plain GDI rather than the GDI+ the editor uses: this window paints with
/// GDI already, and one shape and two lines do not pay for a second graphics
/// stack being started up inside a paint handler.
unsafe fn draw_close_button(hdc: windows_sys::Win32::Graphics::Gdi::HDC, b: RectF) {
    let (l, t) = (b.x as i32, b.y as i32);
    let (r, bot) = (l + b.width as i32, t + b.height as i32);

    // Dark disc with a pale rim: the disc alone has no edge on a dark
    // screenshot, and the rim is what stops it reading as a hole on a light
    // one.
    let rim = CreatePen(PS_SOLID, 1, rgb(0xC8, 0xC8, 0xC8));
    let disc = CreateSolidBrush(rgb(0x18, 0x18, 0x1C));
    if !rim.is_null() && !disc.is_null() {
        let old_pen = SelectObject(hdc, rim as HGDIOBJ);
        let old_brush = SelectObject(hdc, disc as HGDIOBJ);
        Ellipse(hdc, l, t, r, bot);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
    }
    DeleteObject(rim as HGDIOBJ);
    DeleteObject(disc as HGDIOBJ);

    let cross = CreatePen(PS_SOLID, 2, rgb(0xFF, 0xFF, 0xFF));
    if !cross.is_null() {
        let old = SelectObject(hdc, cross as HGDIOBJ);
        let pad = (b.width * 0.33) as i32;
        MoveToEx(hdc, l + pad, t + pad, std::ptr::null_mut());
        LineTo(hdc, r - pad, bot - pad);
        MoveToEx(hdc, l + pad, bot - pad, std::ptr::null_mut());
        LineTo(hdc, r - pad, t + pad);
        SelectObject(hdc, old);
        DeleteObject(cross as HGDIOBJ);
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Entry;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let entry = &mut *ptr;

    match msg {
        // The image covers every pixel, so erasing first only flickers.
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint(entry, hwnd);
            0
        }
        WM_LBUTTONDOWN => {
            // The button first: a press on it closes the pin rather than
            // starting to drag it.
            if entry.pin.hit_close(pointer()) {
                ReleaseCapture();
                DestroyWindow(hwnd);
                return 0;
            }
            SetCapture(hwnd);
            entry.pin.press(pointer());
            0
        }
        WM_MOUSEMOVE => {
            if entry.pin.is_dragging() {
                if entry.pin.drag_to(pointer()) {
                    reposition(entry);
                }
                return 0;
            }
            // Windows sends no "the pointer left" message unless it is asked
            // to, once, each time the pointer comes back.
            if entry.pin.set_hovered(true) {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut track);
            0
        }
        WM_MOUSELEAVE => {
            if entry.pin.set_hovered(false) {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            entry.pin.release();
            if let Ok(desktop) = monitors::enumerate() {
                entry.pin.keep_reachable(&desktop);
            }
            reposition(entry);
            0
        }
        // Two clicks means "put it away", the gesture people reach for before
        // they have learned that Escape works.
        WM_LBUTTONDBLCLK | WM_RBUTTONDOWN => {
            ReleaseCapture();
            DestroyWindow(hwnd);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as u16 as i16;
            let notches = (delta as i32) / 120;
            // lparam already carries screen coordinates for this one message.
            let x = (lparam & 0xFFFF) as u16 as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
            let effect = entry.pin.wheel(notches, Point::new(x, y), held(VK_CONTROL as i32));
            apply(entry, effect);
            0
        }
        WM_KEYDOWN => {
            if let Some(key) = key_for(wparam as u32, held(VK_CONTROL as i32)) {
                let effect = entry.pin.on_key(key);
                apply(entry, effect);
            }
            0
        }
        WM_DESTROY => {
            // Drop the back-pointer before the window goes, so nothing that
            // arrives afterwards reaches an entry that is about to be freed.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            0
        }
        WM_NCDESTROY => {
            PINS.with(|pins| {
                let mut pins = pins.borrow_mut();
                if let Some(i) = pins.iter().position(|e| std::ptr::eq(e.hwnd, hwnd)) {
                    pins.remove(i);
                }
            });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
