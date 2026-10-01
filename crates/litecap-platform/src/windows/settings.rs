//! The settings window.
//!
//! Small on purpose: five things, applied as they are changed, and a Done
//! button. The counterpart of `macos/settings.rs`, and deliberately the same
//! shape -- same rows, same order, same wording, because the two platforms
//! must not grow into different products.
//!
//! The interesting part is the hotkey recorder. A shortcut cannot be typed
//! into a text field -- the whole point is to press the combination -- so the
//! button is subclassed and swallows every key while recording, turning the
//! Win32 virtual-key code back into LiteCap's own [`Hotkey`].
//!
//! Widths are measured rather than guessed. A fixed layout that fits English
//! clips German and Russian, and the catalogue has both.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, DrawTextW, GetDC, ReleaseDC, SelectObject, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CALCRECT, DT_LEFT, DT_SINGLELINE,
    FF_DONTCARE, FW_NORMAL, HFONT, OUT_DEFAULT_PRECIS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, LoadCursorW, PostQuitMessage, RegisterClassExW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, GWLP_USERDATA, GWLP_WNDPROC, IDC_ARROW, MSG, SM_CXSCREEN, SM_CYSCREEN,
    SWP_NOMOVE, SWP_NOZORDER, SW_SHOW, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_KEYDOWN, WM_SETFONT,
    WM_SYSKEYDOWN, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU,
    WS_TABSTOP, WS_VISIBLE,
};

use litecap_core::hotkey::{Hotkey, Key, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
use litecap_core::i18n::{self, Language};
use litecap_core::Config;

use super::loginitem;
use super::util::wide;

const CLASS_NAME: &str = "LiteCapSettings";

// Control ids.
const ID_HOTKEY: usize = 0x2001;
const ID_LANGUAGE: usize = 0x2002;
const ID_DIM: usize = 0x2003;
const ID_CONFIRM: usize = 0x2004;
const ID_TRANSFER: usize = 0x2005;
const ID_LAUNCH: usize = 0x2006;
const ID_TRAY: usize = 0x2007;
const ID_UPDATES: usize = 0x2009;
const ID_DONE: usize = 0x2008;

// Messages and styles the windows-sys surface does not export where expected.
const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETCURSEL: u32 = 0x014E;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const CBS_DROPDOWNLIST: u32 = 0x0003;
const BS_AUTOCHECKBOX: u32 = 0x0003;
const BS_PUSHBUTTON: u32 = 0x0000;
const BS_DEFPUSHBUTTON: u32 = 0x0001;
const CBN_SELCHANGE: u16 = 1;
const BN_CLICKED: u16 = 0;

const MARGIN: i32 = 18;
const GAP: i32 = 14;
const ROW: i32 = 34;
const FIELD_HEIGHT: i32 = 26;
const MIN_FIELD: i32 = 190;

/// Percentages offered for the dim slider, matching macOS exactly.
const DIM_CHOICES: [u8; 6] = [0, 25, 35, 45, 60, 75];

struct SettingsState {
    config: Config,
    recording: bool,
    hotkey_button: HWND,
    language: HWND,
    dim: HWND,
    confirm: HWND,
    transfer: HWND,
    launch: HWND,
    tray: HWND,
    updates: HWND,
    status: HWND,
    row_labels: Vec<HWND>,
    done_button: HWND,
    languages: Vec<Language>,
    done: bool,
}

thread_local! {
    static STATE: RefCell<Option<SettingsState>> = const { RefCell::new(None) };
}

fn with_state<T: Default>(f: impl FnOnce(&mut SettingsState) -> T) -> T {
    STATE.with(|slot| match slot.borrow_mut().as_mut() {
        Some(state) => f(state),
        None => T::default(),
    })
}

/// Show the window and block until the user closes it.
///
/// Returns the settings as the user left them, or `None` when nothing changed.
pub(crate) fn show(current: &Config) -> Option<Config> {
    register_class().ok()?;
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let strings = i18n::current();
    let font = unsafe { make_font() };

    let title = wide(strings.settings_title);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            wide(CLASS_NAME).as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            0,
            0,
            480,
            320,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        unsafe { DeleteObject(font as _) };
        return None;
    }

    let labels = [
        strings.settings_hotkey,
        strings.settings_language,
        strings.settings_dim,
    ];
    let label_width = labels
        .iter()
        .map(|text| measure(hwnd, font, text).0)
        .max()
        .unwrap_or(120)
        .max(90);

    let field_x = MARGIN + label_width + GAP;
    let field_width = MIN_FIELD
        .max(measure(hwnd, font, strings.settings_confirmation).0)
        .min(260);

    let make = |class: &str, text: &str, style: u32, id: usize, x, y, w, h| unsafe {
        let child = CreateWindowExW(
            0,
            wide(class).as_ptr(),
            wide(text).as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            w,
            h,
            hwnd,
            id as *mut _,
            instance,
            std::ptr::null_mut(),
        );
        SendMessageW(child, WM_SETFONT, font as WPARAM, 1);
        child
    };

    // Kept, not discarded: switching the language relabels the window, and a
    // label nobody holds a handle to stays in the language it was born in.
    let row_labels: Vec<HWND> = labels
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let y = MARGIN + index as i32 * ROW + 5;
            make("STATIC", text, 0, 0, MARGIN, y, label_width, 20)
        })
        .collect();

    let hotkey_button = make(
        "BUTTON",
        &current.capture_hotkey.label(),
        BS_PUSHBUTTON | WS_TABSTOP,
        ID_HOTKEY,
        field_x,
        MARGIN,
        field_width,
        FIELD_HEIGHT,
    );
    let language = make(
        "COMBOBOX",
        "",
        CBS_DROPDOWNLIST | WS_TABSTOP,
        ID_LANGUAGE,
        field_x,
        MARGIN + ROW,
        field_width,
        // A dropdown's height is the *open* list, not the closed box.
        FIELD_HEIGHT + 200,
    );
    let dim = make(
        "COMBOBOX",
        "",
        CBS_DROPDOWNLIST | WS_TABSTOP,
        ID_DIM,
        field_x,
        MARGIN + ROW * 2,
        field_width,
        FIELD_HEIGHT + 160,
    );

    let checks_top = MARGIN + ROW * 3 + 4;
    let check_width = (field_x + field_width) - MARGIN;
    let confirm = make(
        "BUTTON",
        strings.settings_confirmation,
        BS_AUTOCHECKBOX | WS_TABSTOP,
        ID_CONFIRM,
        MARGIN,
        checks_top,
        check_width,
        22,
    );
    let transfer = make(
        "BUTTON",
        strings.settings_transfer,
        BS_AUTOCHECKBOX | WS_TABSTOP,
        ID_TRANSFER,
        MARGIN,
        checks_top + 26,
        check_width,
        22,
    );
    let launch = make(
        "BUTTON",
        strings.settings_launch_at_login,
        BS_AUTOCHECKBOX | WS_TABSTOP,
        ID_LAUNCH,
        MARGIN,
        checks_top + 52,
        check_width,
        22,
    );
    let tray = make(
        "BUTTON",
        strings.settings_tray_icon,
        BS_AUTOCHECKBOX | WS_TABSTOP,
        ID_TRAY,
        MARGIN,
        checks_top + 78,
        check_width,
        22,
    );
    let updates = make(
        "BUTTON",
        strings.settings_check_updates,
        BS_AUTOCHECKBOX | WS_TABSTOP,
        ID_UPDATES,
        MARGIN,
        checks_top + 104,
        check_width,
        22,
    );
    let status = make("STATIC", "", 0, 0, MARGIN, checks_top + 136, check_width, 52);
    let done_width = 96;
    let done = make(
        "BUTTON",
        strings.settings_done,
        BS_DEFPUSHBUTTON | WS_TABSTOP,
        ID_DONE,
        field_x + field_width - done_width,
        checks_top + 168,
        done_width,
        30,
    );

    // Row 0 follows the system; the catalogues, each in its own name, start at
    // 1. Without row 0 the default state is unreachable: the config accepts
    // "auto" but picking a language here could never put it back.
    let languages = Language::ALL.to_vec();
    unsafe {
        SendMessageW(
            language,
            CB_ADDSTRING,
            0,
            wide(strings.settings_language_auto).as_ptr() as LPARAM,
        );
        for lang in &languages {
            SendMessageW(
                language,
                CB_ADDSTRING,
                0,
                wide(lang.endonym()).as_ptr() as LPARAM,
            );
        }
        let selected = match current.language {
            None => 0,
            Some(chosen) => languages
                .iter()
                .position(|l| *l == chosen)
                .map(|i| i + 1)
                .unwrap_or(0),
        };
        SendMessageW(language, CB_SETCURSEL, selected as WPARAM, 0);

        for percent in DIM_CHOICES {
            SendMessageW(
                dim,
                CB_ADDSTRING,
                0,
                wide(&format!("{percent}%")).as_ptr() as LPARAM,
            );
        }
        let dim_index = DIM_CHOICES
            .iter()
            .position(|p| *p == current.overlay_dim_percent)
            .unwrap_or(3);
        SendMessageW(dim, CB_SETCURSEL, dim_index as WPARAM, 0);

        SendMessageW(confirm, BM_SETCHECK, current.show_confirmation as WPARAM, 0);
        SendMessageW(transfer, BM_SETCHECK, current.transfer_enabled as WPARAM, 0);
        SendMessageW(tray, BM_SETCHECK, current.show_tray_icon as WPARAM, 0);
        SendMessageW(
            updates,
            BM_SETCHECK,
            current.check_for_updates as WPARAM,
            0,
        );
        // The system is the authority on the startup entry, not our config:
        // the user can switch it off in Task Manager behind our back.
        let launch_state = loginitem::state();
        SendMessageW(
            launch,
            BM_SETCHECK,
            matches!(launch_state, loginitem::State::Enabled) as WPARAM,
            0,
        );
        if matches!(launch_state, loginitem::State::Unavailable) {
            EnableWindow(launch, 0);
        }

        // The recorder has to see keys that a button would otherwise eat, and
        // Alt combinations arrive as WM_SYSKEYDOWN, which no button forwards.
        let original = SetWindowLongPtrW(
            hotkey_button,
            GWLP_WNDPROC,
            hotkey_proc as *const () as isize,
        );
        SetWindowLongPtrW(hotkey_button, GWLP_USERDATA, original);
    }

    STATE.with(|slot| {
        *slot.borrow_mut() = Some(SettingsState {
            config: current.clone(),
            recording: false,
            hotkey_button,
            language,
            dim,
            confirm,
            transfer,
            launch,
            tray,
            updates,
            status,
            row_labels,
            done_button: done,
            languages,
            done: false,
        })
    });

    // Size to the content, then centre.
    let width = field_x + field_width + MARGIN;
    let height = checks_top + 194 + 30 + MARGIN;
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
        let _ = SWP_NOMOVE;
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(done);
    }

    // Modal to the app, never to the system.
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

    let result = STATE
        .with(|slot| slot.borrow_mut().take())
        .map(|s| s.config);
    unsafe {
        DestroyWindow(hwnd);
        DeleteObject(font as _);
        if let Some(code) = requeue {
            PostQuitMessage(code as i32);
        }
    }
    match result {
        Some(config) if config != *current => Some(config),
        _ => None,
    }
}

/// The UI font. Regular weight, unlike the overlay's semibold badges.
///
/// Shared with the delivery panel: two windows in the same product must not
/// disagree about what the system font is.
pub(crate) fn ui_font() -> HFONT {
    unsafe { make_font() }
}

unsafe fn make_font() -> HFONT {
    CreateFontW(
        -15,
        0,
        0,
        0,
        FW_NORMAL as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        DEFAULT_PITCH as u32 | FF_DONTCARE as u32,
        wide("Segoe UI").as_ptr(),
    )
}

fn measure(hwnd: HWND, font: HFONT, text: &str) -> (i32, i32) {
    unsafe {
        let hdc = GetDC(hwnd);
        let previous = SelectObject(hdc, font as _);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let wide_text = wide(text);
        DrawTextW(
            hdc,
            wide_text.as_ptr(),
            -1,
            &mut rect,
            DT_CALCRECT | DT_SINGLELINE | DT_LEFT,
        );
        SelectObject(hdc, previous);
        ReleaseDC(hwnd, hdc);
        (rect.right - rect.left + 4, rect.bottom - rect.top)
    }
}

fn register_class() -> Result<(), ()> {
    unsafe {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = GetModuleHandleW(std::ptr::null());
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        // COLOR_BTNFACE + 1: the standard dialog background.
        wc.hbrBackground = 16_isize as _;
        let name = wide(CLASS_NAME);
        wc.lpszClassName = name.as_ptr();
        RegisterClassExW(&wc);
        // A second registration fails harmlessly; the class is already there.
        Ok(())
    }
}

fn set_status(text: &str) {
    with_state(|state| unsafe {
        SetWindowTextW(state.status, wide(text).as_ptr());
    });
}

/// Turn a key press into a hotkey while recording. Returns true if consumed.
fn record(vk: u32) -> bool {
    if !with_state(|state| state.recording) {
        return false;
    }
    if vk == VK_ESCAPE as u32 {
        stop_recording();
        return true;
    }
    // Modifiers alone are not a shortcut; keep waiting.
    if matches!(
        vk as u16,
        VK_CONTROL | VK_MENU | VK_SHIFT | VK_LWIN | VK_RWIN
    ) {
        return true;
    }
    let Some(key) = Key::all().into_iter().find(|k| k.virtual_key() == vk) else {
        return true;
    };
    let mut modifiers = 0;
    unsafe {
        if GetKeyState(VK_CONTROL as i32) < 0 {
            modifiers |= MOD_CONTROL;
        }
        if GetKeyState(VK_MENU as i32) < 0 {
            modifiers |= MOD_ALT;
        }
        if GetKeyState(VK_SHIFT as i32) < 0 {
            modifiers |= MOD_SHIFT;
        }
        if GetKeyState(VK_LWIN as i32) < 0 || GetKeyState(VK_RWIN as i32) < 0 {
            modifiers |= MOD_WIN;
        }
    }
    let candidate = Hotkey { modifiers, key };
    if !candidate.is_valid_global() {
        set_status(&i18n::fill(
            i18n::current().settings_needs_modifier,
            &[litecap_core::hotkey::MODIFIER_NAMES],
        ));
        return true;
    }
    with_state(|state| {
        state.config.capture_hotkey = candidate;
    });
    stop_recording();
    true
}

fn start_recording() {
    // Let go of the shortcut only while recording, so pressing the current
    // combination records it instead of starting a capture.
    super::release_capture_hotkey(super::host_hwnd());
    with_state(|state| unsafe {
        state.recording = true;
        SetWindowTextW(
            state.hotkey_button,
            wide(i18n::current().settings_recording).as_ptr(),
        );
    });
    set_status("");
}

fn stop_recording() {
    let config = with_state(|state| unsafe {
        state.recording = false;
        SetWindowTextW(
            state.hotkey_button,
            wide(&state.config.capture_hotkey.label()).as_ptr(),
        );
        Some(state.config.clone())
    });
    // Take the shortcut back, as the window now shows it, so it captures
    // again while the window stays open.
    if let Some(config) = config {
        super::register_capture_hotkey(super::host_hwnd(), &config);
    }
}

/// The hotkey button's subclass: while recording it swallows every key, so a
/// shortcut can be pressed rather than typed.
unsafe extern "system" fn hotkey_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let original = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN) && record(wparam as u32) {
        return 0;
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
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as usize;
            let code = ((wparam >> 16) & 0xFFFF) as u16;
            match (id, code) {
                (ID_HOTKEY, BN_CLICKED) => {
                    if with_state(|s| s.recording) {
                        stop_recording();
                    } else {
                        start_recording();
                    }
                }
                (ID_LANGUAGE, CBN_SELCHANGE) => {
                    with_state(|state| {
                        let index = SendMessageW(state.language, CB_GETCURSEL, 0, 0).max(0) as usize;
                        let chosen = if index == 0 {
                            // Following the system again: resolve what it asks
                            // for now, so the window can relabel into it.
                            state.config.language = None;
                            let tags = super::preferred_language_tags();
                            let refs: Vec<&str> = tags.iter().map(String::as_str).collect();
                            Some(Language::preferred(&refs))
                        } else {
                            let picked = state.languages.get(index - 1).copied();
                            state.config.language = picked;
                            picked
                        };
                        // Applied at once, like every other row: the window
                        // relabels itself, so the choice is shown rather than
                        // promised.
                        if let Some(language) = chosen {
                            i18n::use_language(language);
                        }
                    });
                    relabel(hwnd);
                }
                (ID_DIM, CBN_SELCHANGE) => with_state(|state| {
                    let index = SendMessageW(state.dim, CB_GETCURSEL, 0, 0);
                    state.config.overlay_dim_percent = DIM_CHOICES
                        .get(index.max(0) as usize)
                        .copied()
                        .unwrap_or(45);
                }),
                (ID_CONFIRM, BN_CLICKED) => with_state(|state| {
                    state.config.show_confirmation =
                        SendMessageW(state.confirm, BM_GETCHECK, 0, 0) == 1;
                }),
                (ID_TRANSFER, BN_CLICKED) => with_state(|state| {
                    state.config.transfer_enabled =
                        SendMessageW(state.transfer, BM_GETCHECK, 0, 0) == 1;
                }),
                (ID_LAUNCH, BN_CLICKED) => {
                    let wanted = with_state(|state| {
                        SendMessageW(state.launch, BM_GETCHECK, 0, 0) == 1
                    });
                    // Report what the system did, not what was asked.
                    let actual = loginitem::set(wanted);
                    with_state(|state| {
                        SendMessageW(
                            state.launch,
                            BM_SETCHECK,
                            matches!(actual, loginitem::State::Enabled) as WPARAM,
                            0,
                        );
                    });
                    if matches!(actual, loginitem::State::NeedsApproval) {
                        set_status(i18n::current().settings_launch_needs_approval);
                    } else {
                        set_status("");
                    }
                }
                (ID_UPDATES, BN_CLICKED) => with_state(|state| {
                    state.config.check_for_updates =
                        SendMessageW(state.updates, BM_GETCHECK, 0, 0) == 1;
                }),
                (ID_TRAY, BN_CLICKED) => {
                    let shown = with_state(|state| {
                        let shown = SendMessageW(state.tray, BM_GETCHECK, 0, 0) == 1;
                        state.config.show_tray_icon = shown;
                        shown
                    });
                    // Hiding the icon takes away the only visible way in, so
                    // say what is left before the window is closed on it.
                    if shown {
                        set_status("");
                    } else {
                        let hotkey =
                            with_state(|state| state.config.capture_hotkey.label());
                        set_status(&i18n::fill(
                            i18n::current().settings_tray_warning,
                            &[&hotkey],
                        ));
                    }
                }
                (ID_DONE, BN_CLICKED) => with_state(|state| state.done = true),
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

/// Put the current language back on every control.
fn relabel(_hwnd: HWND) {
    let strings = i18n::current();
    with_state(|state| unsafe {
        SetWindowTextW(state.confirm, wide(strings.settings_confirmation).as_ptr());
        SetWindowTextW(state.transfer, wide(strings.settings_transfer).as_ptr());
        SetWindowTextW(state.launch, wide(strings.settings_launch_at_login).as_ptr());
        SetWindowTextW(state.tray, wide(strings.settings_tray_icon).as_ptr());
        SetWindowTextW(state.updates, wide(strings.settings_check_updates).as_ptr());
        SetWindowTextW(state.done_button, wide(strings.settings_done).as_ptr());
        SetWindowTextW(state.hotkey_button, wide(&state.config.capture_hotkey.label()).as_ptr());

        for (label, text) in state.row_labels.iter().zip([
            strings.settings_hotkey,
            strings.settings_language,
            strings.settings_dim,
        ]) {
            SetWindowTextW(*label, wide(text).as_ptr());
        }

        // A combo item's text cannot be edited in place; the row is replaced
        // and the selection put back.
        const CB_DELETESTRING: u32 = 0x0144;
        const CB_INSERTSTRING: u32 = 0x014A;
        let selected = SendMessageW(state.language, CB_GETCURSEL, 0, 0);
        SendMessageW(state.language, CB_DELETESTRING, 0, 0);
        SendMessageW(
            state.language,
            CB_INSERTSTRING,
            0,
            wide(strings.settings_language_auto).as_ptr() as LPARAM,
        );
        SendMessageW(state.language, CB_SETCURSEL, selected.max(0) as WPARAM, 0);
    });
}
