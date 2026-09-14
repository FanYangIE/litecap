//! Sending one capture to another device on this network.
//!
//! The server is [`crate::localserve`], which is portable and already tested;
//! everything here is the panel around it. It exists to make three things
//! impossible to miss: the address is unguessable, the offer expires on its
//! own, and **the transfer is not encrypted**. That last line is not buried in
//! a README -- it is on the panel, every time, because a plaintext transfer the
//! user did not know about is the kind of surprise that ends trust in a tool.
//!
//! The window blocks until it is closed, and closing it drops the [`LiteOffer`]
//! -- which is what stops the socket. There is no "stop" that leaves anything
//! running behind it.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, DeleteDC, DeleteObject, DrawTextW, EndPaint, GetDC,
    InvalidateRect, ReleaseDC, SelectObject, DT_CALCRECT, DT_LEFT, DT_SINGLELINE, HDC, HFONT,
    HGDIOBJ, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::Security::Cryptography::{
    BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassExW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage,
    IDC_ARROW, MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOZORDER, SW_SHOW, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_PAINT, WM_SETFONT, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_CHILD,
    WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use litecap_core::i18n;
use litecap_core::qr;
use litecap_core::transfer::{OfferState, Payload};

use super::util::{os_err, wide, DibSection};
use crate::localserve::LiveOffer;
use crate::{PlatformError, Result};

const CLASS_NAME: &str = "LiteCapSendPanel";
const ID_COPY: usize = 0x3001;
const ID_STOP: usize = 0x3002;
const TIMER_ID: usize = 1;

/// Pixels per QR module. Eight keeps a phone's camera happy across a desk.
const QR_SCALE: u32 = 8;
const MARGIN: i32 = 20;
const GAP: i32 = 10;

struct PanelState {
    live: Option<LiveOffer>,
    /// The rendered code, ready to blit. `None` when there is no network.
    qr: Option<QrBitmap>,
    link_text: String,
    scan: HWND,
    link: HWND,
    plaintext: HWND,
    status: HWND,
    copy: HWND,
    done: bool,
}

struct QrBitmap {
    dc: HDC,
    previous: HGDIOBJ,
    width: i32,
    height: i32,
    #[allow(dead_code)]
    dib: DibSection,
}

impl Drop for QrBitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteDC(self.dc);
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<PanelState>> = const { RefCell::new(None) };
}

fn with_state<T: Default>(f: impl FnOnce(&mut PanelState) -> T) -> T {
    STATE.with(|slot| match slot.borrow_mut().as_mut() {
        Some(state) => f(state),
        None => T::default(),
    })
}

/// Serve one image and block until the panel is closed.
pub(crate) fn show(png: &[u8], file_name: &str) -> Result<()> {
    let strings = i18n::current();

    // Start serving before the window exists: with no network to serve on the
    // panel says so, instead of showing a link to nowhere.
    let live = LiveOffer::start(
        Payload {
            png: png.to_vec(),
            file_name: file_name.to_string(),
        },
        random_bytes()?,
    )
    .ok();

    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    register_class();
    let font = super::settings::ui_font();

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            wide(CLASS_NAME).as_ptr(),
            wide(strings.send_title).as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            0,
            0,
            360,
            520,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        unsafe { DeleteObject(font as _) };
        return Err(os_err("CreateWindowExW(send panel)"));
    }

    let qr = live
        .as_ref()
        .and_then(|live| qr::encode(&live.offer.url()))
        .map(|grid| qr::render(&grid, QR_SCALE))
        .and_then(|bitmap| make_qr(&bitmap));
    let qr_side = qr.as_ref().map(|q| q.width).unwrap_or(0);

    let content_width = qr_side.max(300);
    let width = content_width + MARGIN * 2;

    let make = |class: &str, text: &str, style: u32, id: usize, y: i32, h: i32| unsafe {
        let child = CreateWindowExW(
            0,
            wide(class).as_ptr(),
            wide(text).as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            MARGIN,
            y,
            content_width,
            h,
            hwnd,
            id as *mut _,
            instance,
            std::ptr::null_mut(),
        );
        SendMessageW(child, WM_SETFONT, font as WPARAM, 1);
        child
    };

    // Laid out top down: code, what to do with it, the address, the warning,
    // then what is happening.
    //
    // The address and the warning get two lines each, and are measured rather
    // than assumed. A URL with a random token is long enough to wrap, and the
    // first version clipped it mid-token and let the warning's second line
    // disappear under the status -- on the one line that has to be read.
    let mut y = MARGIN + qr_side + GAP;
    let scan = make("STATIC", strings.send_scan, 0, 0, y, 20);
    y += 24;
    let link_text = live.as_ref().map(|l| l.offer.url()).unwrap_or_default();
    let link_lines = wrapped_lines(hwnd, font, &link_text, content_width);
    // SS_EDITCONTROL: a plain STATIC only breaks at spaces, and a URL with a
    // random token has none -- it was being clipped mid-token, which makes the
    // address useless to anyone typing it by hand.
    const SS_EDITCONTROL: u32 = 0x2000;
    let link = make("STATIC", &link_text, SS_EDITCONTROL, 0, y, 20 * link_lines);
    y += 20 * link_lines + 4;
    let warn_lines = wrapped_lines(hwnd, font, strings.send_plaintext, content_width);
    let plaintext = make("STATIC", strings.send_plaintext, 0, 0, y, 20 * warn_lines);
    y += 20 * warn_lines + 8;
    let status = make("STATIC", strings.send_waiting, 0, 0, y, 20);
    y += 30;

    let button_width = 120;
    let copy = unsafe {
        let b = CreateWindowExW(
            0,
            wide("BUTTON").as_ptr(),
            wide(strings.send_copy_link).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            MARGIN,
            y,
            button_width,
            30,
            hwnd,
            ID_COPY as *mut _,
            instance,
            std::ptr::null_mut(),
        );
        SendMessageW(b, WM_SETFONT, font as WPARAM, 1);
        EnableWindow(b, live.is_some() as i32);
        b
    };
    unsafe {
        let b = CreateWindowExW(
            0,
            wide("BUTTON").as_ptr(),
            wide(strings.send_stop).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            MARGIN + content_width - button_width,
            y,
            button_width,
            30,
            hwnd,
            ID_STOP as *mut _,
            instance,
            std::ptr::null_mut(),
        );
        SendMessageW(b, WM_SETFONT, font as WPARAM, 1);
    }
    let height = y + 30 + MARGIN;

    if live.is_none() {
        unsafe {
            SetWindowTextW(scan, wide(strings.send_no_network).as_ptr());
            SetWindowTextW(status, wide("").as_ptr());
            SetWindowTextW(plaintext, wide("").as_ptr());
        }
    }

    STATE.with(|slot| {
        *slot.borrow_mut() = Some(PanelState {
            live,
            qr,
            link_text,
            scan,
            link,
            plaintext,
            status,
            copy,
            done: false,
        })
    });

    unsafe {
        let frame_w = width + 16;
        let frame_h = height + 40;
        let x = (GetSystemMetrics(SM_CXSCREEN) - frame_w) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - frame_h) / 2;
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            x,
            y,
            frame_w,
            frame_h,
            SWP_NOZORDER,
        );
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        // Twice a second: fast enough that the countdown does not visibly
        // stutter, slow enough to be free.
        SetTimer(hwnd, TIMER_ID, 500, None);
    }

    let mut requeue: Option<WPARAM> = None;
    while !with_state(|s| s.done) {
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        let got = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if got == 0 {
            requeue = Some(msg.wParam);
            break;
        }
        if got < 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        KillTimer(hwnd, TIMER_ID);
        DestroyWindow(hwnd);
        DeleteObject(font as _);
        if let Some(code) = requeue {
            PostQuitMessage(code as i32);
        }
    }
    // Dropping the state drops the LiveOffer, which is what closes the socket.
    STATE.with(|slot| slot.borrow_mut().take());
    Ok(())
}

/// Turn the rendered code into something blittable.
fn make_qr(bitmap: &litecap_core::image::Bgra8) -> Option<QrBitmap> {
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let Ok(dib) = DibSection::from_image(dc, bitmap) else {
            DeleteDC(dc);
            return None;
        };
        let previous = SelectObject(dc, dib.bitmap as _);
        Some(QrBitmap {
            dc,
            previous,
            width: bitmap.width() as i32,
            height: bitmap.height() as i32,
            dib,
        })
    }
}

/// Sixteen bytes from the system CSPRNG.
///
/// The token is the only thing standing between this image and anyone else on
/// the network, so it comes from `BCryptGenRandom` rather than anything
/// derived from the clock.
fn random_bytes() -> Result<[u8; 16]> {
    let mut bytes = [0u8; 16];
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(PlatformError::Unsupported("no randomness source"));
    }
    Ok(bytes)
}

fn register_class() {
    unsafe {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = GetModuleHandleW(std::ptr::null());
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = 16_isize as _; // COLOR_BTNFACE + 1
        let name = wide(CLASS_NAME);
        wc.lpszClassName = name.as_ptr();
        RegisterClassExW(&wc);
    }
}

/// Update the countdown and the delivered count.
fn tick() {
    let strings = i18n::current();
    with_state(|state| {
        let Some(live) = state.live.as_ref() else {
            return;
        };
        let text = match live.state() {
            OfferState::Waiting => {
                let left = live.remaining().as_secs();
                format!(
                    "{}  ·  {}:{:02}",
                    strings.send_waiting,
                    left / 60,
                    left % 60
                )
            }
            OfferState::Delivered(n) => {
                let left = live.remaining().as_secs();
                let mut text = strings.send_delivered.to_string();
                if n > 1 {
                    text.push_str(&format!(" ×{n}"));
                }
                if !live.remaining().is_zero() {
                    text.push_str(&format!("  ·  {}:{:02}", left / 60, left % 60));
                }
                text
            }
            OfferState::Expired => {
                // Nothing is being served any more; the panel must stop
                // showing an address that no longer answers.
                unsafe {
                    SetWindowTextW(state.link, wide("").as_ptr());
                    EnableWindow(state.copy, 0);
                }
                state.qr = None;
                strings.send_expired.to_string()
            }
        };
        unsafe { SetWindowTextW(state.status, wide(&text).as_ptr()) };
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                with_state(|state| {
                    if let Some(qr) = &state.qr {
                        BitBlt(
                            hdc, MARGIN, MARGIN, qr.width, qr.height, qr.dc, 0, 0, SRCCOPY,
                        );
                    }
                });
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_TIMER => {
            tick();
            // The code disappears when the offer expires, so the area it
            // occupied has to be repainted.
            InvalidateRect(hwnd, std::ptr::null(), 1);
            0
        }
        WM_COMMAND => {
            match (wparam & 0xFFFF) as usize {
                ID_COPY => {
                    let link = with_state(|state| state.link_text.clone());
                    if !link.is_empty() {
                        let _ = super::clipboard::copy_text(&link);
                    }
                }
                ID_STOP => with_state(|state| state.done = true),
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            with_state(|state| state.done = true);
            0
        }
        WM_DESTROY => 0,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// How many lines `text` needs at `width`, so a label can be given room for
/// all of them.
///
/// Capped at three: past that the layout is wrong in some other way, and a
/// panel that grows without limit is worse than one that clips.
fn wrapped_lines(hwnd: HWND, font: HFONT, text: &str, width: i32) -> i32 {
    if text.is_empty() {
        return 1;
    }
    let needed = measure(hwnd, font, text);
    ((needed + width - 1) / width.max(1)).clamp(1, 3)
}

fn measure(hwnd: HWND, font: HFONT, text: &str) -> i32 {
    unsafe {
        let hdc = GetDC(hwnd);
        let previous = SelectObject(hdc, font as _);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        DrawTextW(
            hdc,
            wide(text).as_ptr(),
            -1,
            &mut rect,
            DT_CALCRECT | DT_SINGLELINE | DT_LEFT,
        );
        SelectObject(hdc, previous);
        ReleaseDC(hwnd, hdc);
        rect.right - rect.left
    }
}
