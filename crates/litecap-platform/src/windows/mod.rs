//! The Windows backend.
//!
//! Layout mirrors the seams in the product brief: `capture`, `overlay`,
//! `clipboard`, `save` (storage) and the hotkey/tray host in this file. Nothing
//! here reaches for the network or installs a service. The one registry key
//! LiteCap touches is its own startup entry under HKCU, written only when
//! the user ticks "start when I log in" (`loginitem`).
//!
//! Threading model: everything runs on the process's main thread. Window
//! procedures only *record* what happened; the event loop calls the app's
//! handler afterwards, so the handler is free to open the overlay's own nested
//! message loop without re-entering a window procedure.

mod capture;
mod clipboard;
mod dpi;
mod gdiplus;
mod monitors;
mod loginitem;
mod overlay;
mod pin;
mod render;
mod save;
mod sendpanel;
mod settings;
mod textinput;
mod toast;
mod update;
mod util;
mod windowlist;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::Globalization::GetUserPreferredUILanguages;
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD,
};
use windows_sys::Win32::UI::Controls::{
    TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS,
    TDCBF_OK_BUTTON, TDF_ENABLE_HYPERLINKS, TDF_RTL_LAYOUT, TDN_HYPERLINK_CLICKED,
    TD_INFORMATION_ICON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST,
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics,
    LoadCursorW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW,
    GetForegroundWindow, KillTimer, RegisterWindowMessageW, SetForegroundWindow, SetTimer, TrackPopupMenu,
    TranslateMessage, HICON,
    ICONINFO, SW_SHOWNORMAL,
    IDC_ARROW, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MF_SEPARATOR, MF_STRING, MSG,
    SM_CXSMICON, SM_CYSMICON, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_COMMAND,
    WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW,
    WS_OVERLAPPED,
};

use litecap_core::frame::Frame;
use litecap_core::geom::{Rect, VirtualDesktop};
use litecap_core::image::Bgra8;
use litecap_core::{i18n, icon, Config, APP_NAME, VERSION};

use util::{os_err, wide};

use crate::{Backend, Event, Flow, OverlayOutcome, Result, WallClock};

const HOST_CLASS: &str = "SnapHostWindow";
/// Sent by a second launch to the copy already running, so the user has a
/// way back to Settings when the status icon is hidden.
const SHOW_SETTINGS_MESSAGE: &str = "LiteCap.ShowSettings";
/// Sent by the installer and the uninstaller, which cannot replace or delete
/// an executable that is running. Asking beats telling the user to go and
/// find a tray icon they may have hidden.
const QUIT_MESSAGE: &str = "LiteCap.Quit";
const TRAY_CALLBACK: u32 = WM_APP + 1;
const TRAY_ICON_ID: u32 = 1;
const HOTKEY_ID: i32 = 1;

const MENU_CAPTURE: usize = 0x1001;
const MENU_CAPTURE_SAVE: usize = 0x1002;
const MENU_SETTINGS: usize = 0x1005;
const MENU_CHECK_UPDATES: usize = 0x1006;
const MENU_ABOUT: usize = 0x1003;
const MENU_QUIT: usize = 0x1004;

thread_local! {
    /// Events recorded by window procedures, drained by the event loop.
    static PENDING: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    /// The tray/hotkey host window.
    static HOST: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
    /// True while the overlay owns the screen; hotkey presses are ignored then.
    static OVERLAY_ACTIVE: Cell<bool> = const { Cell::new(false) };
    /// True while an event handler runs. A hotkey that arrives then has been
    /// dispatched by some nested loop inside it -- Settings, a message box,
    /// the save dialog -- and would otherwise wait in the queue until that
    /// window closed.
    static IN_HANDLER: Cell<bool> = const { Cell::new(false) };
    /// The app's capture flow, for exactly that case. Set only for as long
    /// as `run_event_loop_with_modal_capture` runs.
    static MODAL_CAPTURE: Cell<Option<*const (dyn Fn() + 'static)>> = const { Cell::new(None) };
    /// The version an automatic check found, if one has. Read when the tray
    /// menu is built, which on Windows happens fresh on every click.
    static UPDATE_AVAILABLE: RefCell<Option<String>> = const { RefCell::new(None) };
    /// When to ask the feed next. `None` on a build with no feed compiled in.
    static UPDATE_SCHEDULE: RefCell<Option<litecap_core::update::Schedule>> =
        const { RefCell::new(None) };
    /// `TaskbarCreated`, broadcast when Explorer restarts.
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    /// Tooltip text, kept so the icon can be re-added after an Explorer restart.
    static TRAY_TIP: RefCell<String> = const { RefCell::new(String::new()) };
    /// Whether the icon is currently in the notification area, so a
    /// redraw after Explorer restarts does not put back an icon the
    /// user asked to hide.
    static TRAY_SHOWN: Cell<bool> = const { Cell::new(false) };
    static SHOW_SETTINGS: Cell<u32> = const { Cell::new(0) };
    static QUIT_REQUEST: Cell<u32> = const { Cell::new(0) };
    /// The tray icon handle, owned for the lifetime of the loop.
    static TRAY_ICON: Cell<HICON> = const { Cell::new(std::ptr::null_mut()) };
}

pub(crate) struct WindowsBackend {
    /// GDI+ must be started once per process before the editor can draw a
    /// single anti-aliased pixel, and stays up for the life of the app:
    /// starting it per capture would put its cost on the one path where
    /// latency is visible. Held here so it is shut down when the backend is.
    ///
    /// `None` means GDI+ refused to start. Capture and selection are plain GDI
    /// and still work; only the annotation editor would be blank, which is
    /// better than refusing to run at all.
    _gdiplus: Option<gdiplus::Runtime>,
}

impl WindowsBackend {
    pub(crate) fn new() -> Self {
        Self {
            _gdiplus: gdiplus::Runtime::start(),
        }
    }
}

/// The user's local clock, not UTC: the file name they are about to approve
/// should match the time on their taskbar.
///
/// A free function because a pinned window needs it too, and a pin has no
/// backend to ask -- it outlives the call that made it.
pub(crate) fn wall_clock() -> WallClock {
    let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    WallClock {
        year: t.wYear as i64,
        month: t.wMonth as u32,
        day: t.wDay as u32,
        hour: t.wHour as u32,
        minute: t.wMinute as u32,
        second: t.wSecond as u32,
    }
}

/// Where the pinned windows are. See [`crate::pinned_rects`].
pub(crate) fn pinned_rects() -> Vec<Rect> {
    pin::rects()
}

impl Backend for WindowsBackend {
    fn name(&self) -> &'static str {
        "windows-gdi"
    }

    fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        update::fetch(url)
    }

    fn install_update(&self, image: &[u8], version: &str) -> Result<()> {
        update::install(image, version)
    }

    fn deliver(&self, png: &[u8], file_name: &str) -> Result<()> {
        sendpanel::show(png, file_name)
    }

    fn show_settings(&self, current: &Config) -> Result<Option<Config>> {
        let hwnd = host_hwnd();
        // The shortcut stays registered while the window is open, so the
        // window can be captured; the recorder lets go of it only while a new
        // one is being recorded.
        let changed = settings::show(current);

        let applied = changed.as_ref().unwrap_or(current);
        set_tray_visible(hwnd, applied.show_tray_icon);
        if !register_capture_hotkey(hwnd, applied) {
            let text = i18n::fill(
                i18n::current().error_hotkey_taken,
                &[&applied.capture_hotkey.label()],
            );
            self.message_box(APP_NAME, &text)?;
        }
        Ok(changed)
    }

    fn preferred_languages(&self) -> Vec<String> {
        preferred_language_tags()
    }

    fn notes(&self) -> Vec<String> {
        vec![
            {
                // Only what the system asked for. The interface language is
                // not decided yet when `--diagnose` runs -- it is chosen after
                // the config file is read, further down `main` -- so printing
                // it here would report English no matter what is configured.
                let asked = self.preferred_languages();
                format!(
                    "System prefers: {}",
                    if asked.is_empty() {
                        "nothing — GetUserPreferredUILanguages returned none".to_string()
                    } else {
                        asked.join(", ")
                    }
                )
            },
            {
                // Worth reporting because it is the one thing that silently does
                // nothing when it comes back empty: snapping just stops working,
                // with no error anywhere to say why.
                let count = windowlist::onscreen().len();
                format!("Windows offered for snapping: {count}")
            },
        ]
    }

    fn prepare(&self) -> Result<()> {
        dpi::make_process_dpi_aware();
        // If the last run was an update, the version it replaced is still on
        // disk under a `.old` name -- a running executable can be renamed but
        // not deleted, so the copy that replaces it does the deleting.
        update::clean_previous();
        Ok(())
    }

    fn claim_single_instance(&self) -> Result<bool> {
        // A named mutex in the session namespace: per-user, no registry key,
        // no file, and released by the kernel when the process ends — so a
        // crash cannot leave a stale lock behind.
        let name = wide("Local\\LiteCap.SingleInstance");
        let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
        if handle.is_null() {
            // Fail open: a broken mutex must not stop the tool from running.
            return Ok(true);
        }
        Ok(unsafe { GetLastError() } != ERROR_ALREADY_EXISTS)
    }

    fn nudge_running_instance(&self) {
        // Broadcast rather than look the window up.
        //
        // `FindWindow` matches a class by atom, and a class registered with
        // `RegisterClassExW` is private to the process that registered it, so
        // resolving the name from *outside* that process is not dependable --
        // measured: `EnumWindows` finds a top-level window of class
        // `SnapHostWindow` while `FindWindowW` with the same string returns
        // null. A registered window message has the opposite property: the
        // string maps to one id system-wide, so broadcasting it reaches the
        // running copy and means nothing to anyone else.
        let msg = unsafe { RegisterWindowMessageW(wide(SHOW_SETTINGS_MESSAGE).as_ptr()) };
        if msg != 0 {
            unsafe { PostMessageW(HWND_BROADCAST, msg, 0, 0) };
        }
    }

    fn monitors(&self) -> Result<VirtualDesktop> {
        monitors::enumerate()
    }

    fn capture_desktop(&self, desktop: &VirtualDesktop) -> Result<Frame> {
        // Under per-monitor-v2 awareness the whole virtual desktop is one
        // uniform pixel grid, so Windows always produces exactly one tile.
        let image = capture::capture_desktop(desktop)?;
        Ok(Frame::single(desktop.bounds(), image))
    }

    fn select_region(
        &self,
        frame: Frame,
        desktop: &VirtualDesktop,
        config: &Config,
        save_mode: bool,
    ) -> Result<OverlayOutcome> {
        toast::dismiss();
        OVERLAY_ACTIVE.with(|f| f.set(true));
        // The whole frame goes in: the editor renders the finished image from
        // it, rather than the caller cropping afterwards.
        let result = overlay::select_region(frame, desktop, config, save_mode);
        OVERLAY_ACTIVE.with(|f| f.set(false));
        // Any hotkey press that arrived while the overlay was up would start a
        // second capture the moment this one ended; drop those.
        PENDING.with(|q| {
            q.borrow_mut()
                .retain(|e| !matches!(e, Event::Capture | Event::CaptureAndSave))
        });

        Ok(result?)
    }

    fn pin_image(&self, image: Bgra8, at: Rect) -> Result<()> {
        pin::show(image, at)
    }

    fn note_update(&self, version: Option<&str>) {
        UPDATE_AVAILABLE.with(|u| *u.borrow_mut() = version.map(str::to_string));
    }

    fn copy_image(&self, image: &Bgra8) -> Result<()> {
        clipboard::copy_image(image)
    }

    fn ask_save_path(&self, suggested_file_name: &str) -> Result<Option<PathBuf>> {
        save::ask_save_path(host_hwnd(), suggested_file_name)
    }

    fn confirm(&self, text: &str, near: Option<Rect>) -> Result<()> {
        let desktop = monitors::enumerate()?;
        toast::show(text, near, &desktop)
    }

    fn ask(&self, title: &str, text: &str, confirm: &str, cancel: &str) -> Result<bool> {
        // A task dialog, so the buttons can say what the question is about.
        //
        // `MessageBox` cannot be given button labels: it offers Yes and No in
        // the language *Windows* is in, which for someone who has chosen a
        // different language inside LiteCap is the wrong one, and "Yes" is a
        // poor answer to "shall I install this and restart?" in any language.
        // The words used to be printed in the body above a pair of Yes/No
        // buttons, which read like a mistake because it was one.
        //
        // Needs comctl32 v6, which the application manifest asks for; see
        // build.rs. If that ever fails to take effect the call returns an
        // error rather than a wrong answer, and the old dialog stands in.
        const CONFIRM_ID: i32 = 1000;
        const CANCEL_ID: i32 = 1001;

        let title_w = wide(title);
        let text_w = wide(text);
        let confirm_w = wide(confirm);
        let cancel_w = wide(cancel);

        let buttons = [
            TASKDIALOG_BUTTON {
                nButtonID: CONFIRM_ID,
                pszButtonText: confirm_w.as_ptr(),
            },
            TASKDIALOG_BUTTON {
                nButtonID: CANCEL_ID,
                pszButtonText: cancel_w.as_ptr(),
            },
        ];

        let mut config: TASKDIALOGCONFIG = unsafe { std::mem::zeroed() };
        config.cbSize = std::mem::size_of::<TASKDIALOGCONFIG>() as u32;
        config.hwndParent = host_hwnd();
        config.Anonymous1.pszMainIcon = TD_INFORMATION_ICON;
        config.pszMainInstruction = title_w.as_ptr();
        config.pszContent = text_w.as_ptr();
        config.pButtons = buttons.as_ptr();
        config.cButtons = buttons.len() as u32;
        config.nDefaultButton = CONFIRM_ID;
        // Windows mirrors dialogs for right-to-left languages -- icon on the
        // right, buttons on the left. The text renders correctly either way,
        // so this is the difference between a dialog that reads as Arabic and
        // one that reads as an English dialog with Arabic in it.
        if i18n::language().is_rtl() {
            config.dwFlags |= TDF_RTL_LAYOUT;
        }

        let app_name_w = wide(APP_NAME);
        config.pszWindowTitle = app_name_w.as_ptr();

        let mut pressed = 0i32;
        let hr = unsafe {
            TaskDialogIndirect(&config, &mut pressed, std::ptr::null_mut(), std::ptr::null_mut())
        };
        if hr == 0 {
            return Ok(pressed == CONFIRM_ID);
        }

        // Only reachable if comctl32 v6 did not activate. Better a dialog
        // with the wrong button words than no dialog at all.
        let body = format!("{text}\n\n{confirm} / {cancel}");
        let body = wide(&body);
        const IDYES: i32 = 6;
        let answer = unsafe {
            MessageBoxW(
                host_hwnd(),
                body.as_ptr(),
                title_w.as_ptr(),
                MB_YESNO | MB_ICONQUESTION,
            )
        };
        Ok(answer == IDYES)
    }

    fn message_box(&self, title: &str, text: &str) -> Result<()> {
        let title = wide(title);
        let text = wide(text);
        unsafe {
            MessageBoxW(
                host_hwnd(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONINFORMATION,
            )
        };
        Ok(())
    }

    fn show_about(&self, text: &str, url: &str) -> Result<()> {
        // A task dialog, because `MessageBox` renders every character
        // literally and so cannot make a link out of anything. With
        // TDF_ENABLE_HYPERLINKS the one markup a task dialog understands --
        // `<a href="...">` -- becomes a real link, and the click arrives as
        // TDN_HYPERLINK_CLICKED on the callback below.
        let title_w = wide(APP_NAME);
        let content = format!("{text}\n<a href=\"{url}\">{url}</a>");
        let content_w = wide(&content);
        let url_w = wide(url);

        let mut config: TASKDIALOGCONFIG = unsafe { std::mem::zeroed() };
        config.cbSize = std::mem::size_of::<TASKDIALOGCONFIG>() as u32;
        config.hwndParent = host_hwnd();
        config.Anonymous1.pszMainIcon = TD_INFORMATION_ICON;
        config.pszMainInstruction = title_w.as_ptr();
        config.pszContent = content_w.as_ptr();
        config.dwCommonButtons = TDCBF_OK_BUTTON;
        config.dwFlags |= TDF_ENABLE_HYPERLINKS;
        if i18n::language().is_rtl() {
            config.dwFlags |= TDF_RTL_LAYOUT;
        }
        config.pszWindowTitle = title_w.as_ptr();
        config.pfCallback = Some(about_callback);
        config.lpCallbackData = url_w.as_ptr() as isize;

        let hr = unsafe {
            TaskDialogIndirect(
                &config,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if hr == 0 {
            return Ok(());
        }
        // comctl32 v6 did not activate. An unclickable address still tells
        // the user where to go, which is more than nothing.
        self.message_box(APP_NAME, &format!("{text}\n{url}"))
    }

    fn now(&self) -> WallClock {
        wall_clock()
    }

    fn run_event_loop_with_modal_capture(
        &self,
        config: &Config,
        handler: &mut dyn FnMut(Event) -> Flow,
        capture: &dyn Fn(),
    ) -> Result<()> {
        // Cleared on the way out however the loop ends, so the pointer never
        // outlives the closure it points at.
        struct Clear;
        impl Drop for Clear {
            fn drop(&mut self) {
                MODAL_CAPTURE.with(|c| c.set(None));
            }
        }
        let _clear = Clear;
        // SAFETY: only the lifetime is erased. The pointer is read solely by
        // the host window procedure, on this thread, inside the loop below.
        let erased: *const (dyn Fn() + 'static) = unsafe {
            std::mem::transmute::<*const (dyn Fn() + '_), *const (dyn Fn() + 'static)>(capture)
        };
        MODAL_CAPTURE.with(|c| c.set(Some(erased)));
        self.run_event_loop(config, handler)
    }

    fn run_event_loop(
        &self,
        config: &Config,
        handler: &mut dyn FnMut(Event) -> Flow,
    ) -> Result<()> {
        let hwnd = create_host_window()?;
        HOST.with(|h| h.set(hwnd));
        if litecap_core::update::is_configured() {
            UPDATE_SCHEDULE.with(|s| {
                *s.borrow_mut() = Some(litecap_core::update::Schedule::new(
                    std::time::Instant::now(),
                ))
            });
            arm_update_timer(hwnd, None);
        }
        TASKBAR_CREATED
            .with(|m| m.set(unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) }));
        SHOW_SETTINGS.with(|m| {
            m.set(unsafe { RegisterWindowMessageW(wide(SHOW_SETTINGS_MESSAGE).as_ptr()) })
        });
        QUIT_REQUEST
            .with(|m| m.set(unsafe { RegisterWindowMessageW(wide(QUIT_MESSAGE).as_ptr()) }));

        let tip = i18n::fill(
            i18n::current().tooltip,
            &[&config.capture_hotkey.label()],
        );
        TRAY_TIP.with(|t| *t.borrow_mut() = tip);
        if config.show_tray_icon {
            add_tray_icon(hwnd)?;
        }

        let hotkey_ok = register_capture_hotkey(hwnd, config);
        if !hotkey_ok {
            // The same message as the settings path takes, from the same
            // catalog entry: an English-only copy lived here and drifted.
            self.message_box(
                APP_NAME,
                &i18n::fill(
                    i18n::current().error_hotkey_taken,
                    &[&config.capture_hotkey.label()],
                ),
            )?;
        }

        let result = pump_messages(handler);

        if hotkey_ok {
            unsafe { UnregisterHotKey(hwnd, HOTKEY_ID) };
        }
        toast::dismiss();
        remove_tray_icon(hwnd);
        unsafe { DestroyWindow(hwnd) };
        HOST.with(|h| h.set(std::ptr::null_mut()));
        result
    }
}

fn host_hwnd() -> HWND {
    HOST.with(|h| h.get())
}

/// Timer id for the update check. Its own id so nothing else can cancel it.
const UPDATE_TIMER: u32 = 1;

/// Wake this window when the next check is due.
///
/// `override_ms` is for the one case that is not the schedule: a check that
/// came round while the overlay was up, which is put off rather than skipped.
/// The timer is re-armed each time rather than left repeating, so an idle
/// LiteCap sleeps until there is a reason to wake rather than ticking.
fn arm_update_timer(hwnd: HWND, override_ms: Option<u32>) {
    let ms = override_ms.or_else(|| {
        UPDATE_SCHEDULE.with(|s| {
            s.borrow().as_ref().map(|schedule| {
                let left = schedule
                    .next()
                    .saturating_duration_since(std::time::Instant::now());
                left.as_millis().clamp(1, u32::MAX as u128) as u32
            })
        })
    });
    let Some(ms) = ms else { return };
    unsafe {
        KillTimer(hwnd, UPDATE_TIMER as usize);
        SetTimer(hwnd, UPDATE_TIMER as usize, ms, None);
    }
}

fn pump_messages(handler: &mut dyn FnMut(Event) -> Flow) -> Result<()> {
    loop {
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        let got = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if got == 0 {
            return Ok(()); // WM_QUIT
        }
        if got < 0 {
            return Err(os_err("GetMessageW"));
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Handlers run here, outside any window procedure.
        while let Some(event) = PENDING.with(|q| q.borrow_mut().pop_front()) {
            IN_HANDLER.with(|f| f.set(true));
            let flow = handler(event);
            IN_HANDLER.with(|f| f.set(false));
            if flow == Flow::Quit {
                unsafe { PostQuitMessage(0) };
                break;
            }
        }
    }
}

/// Run a capture in place if the hotkey arrived from inside a nested loop --
/// one of LiteCap's own modal windows. Returns whether it did.
///
/// The window stays where it is, because it is often the thing being
/// captured, and gets the foreground back afterwards.
fn capture_in_modal() -> bool {
    if !IN_HANDLER.with(|f| f.get()) {
        return false;
    }
    let Some(capture) = MODAL_CAPTURE.with(|c| c.get()) else {
        return false;
    };
    let modal = unsafe { GetForegroundWindow() };
    // SAFETY: see `run_event_loop_with_modal_capture`.
    unsafe { (*capture)() };
    if !modal.is_null() {
        unsafe { SetForegroundWindow(modal) };
    }
    true
}

fn push(event: Event) {
    PENDING.with(|q| q.borrow_mut().push_back(event));

    // Wake the pump.
    //
    // `GetMessageW` blocks, and a *sent* message -- one that arrives by
    // `SendMessage` from another process rather than through the queue --
    // runs the window procedure while it is still blocked. The event lands in
    // PENDING, nothing is posted, `GetMessageW` never returns, and the drain
    // below it never runs: the event sits there until some unrelated message
    // happens along. That is how the installer's polite "please quit" came to
    // be ignored while the identical request from a second launch, which
    // posts, worked. Posting a WM_NULL costs one loop iteration and closes
    // the hole for every caller rather than the two that found it.
    let hwnd = HOST.with(|h| h.get());
    if !hwnd.is_null() {
        unsafe { PostMessageW(hwnd, WM_NULL, 0, 0) };
    }
}

fn create_host_window() -> Result<HWND> {
    let class = wide(HOST_CLASS);
    let mut wc: WNDCLASSEXW = unsafe { std::mem::zeroed() };
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(host_wndproc);
    wc.hInstance = unsafe { GetModuleHandleW(std::ptr::null()) };
    wc.hCursor = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) };
    wc.lpszClassName = class.as_ptr();
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err(os_err("RegisterClassExW(host)"));
    }

    // A real (never shown) window rather than a message-only one: tray menus
    // need a window that can be brought to the foreground.
    let title = wide(APP_NAME);
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        return Err(os_err("CreateWindowExW(host)"));
    }
    Ok(hwnd)
}

/// Give the shortcut back to the system while a new one is being recorded.
///
/// Otherwise pressing the current combination to re-record it fires a capture.
fn release_capture_hotkey(hwnd: HWND) {
    unsafe { UnregisterHotKey(hwnd, HOTKEY_ID) };
}

/// Claim the shortcut, replacing whatever this window held before.
///
/// Released first, because `RegisterHotKey` refuses an id that is already
/// taken -- by us as much as by anyone -- and that refusal is reported to
/// the user as the shortcut belonging to another application. Settings no
/// longer lets go of it while open, so this is routinely called with it
/// still held.
fn register_capture_hotkey(hwnd: HWND, config: &Config) -> bool {
    release_capture_hotkey(hwnd);
    let hotkey = config.capture_hotkey;
    // MOD_NOREPEAT: holding the keys down must not queue a burst of captures.
    let modifiers = hotkey.modifiers | MOD_NOREPEAT;
    unsafe { RegisterHotKey(hwnd, HOTKEY_ID, modifiers, hotkey.key.virtual_key()) != 0 }
}

// --- tray -------------------------------------------------------------------

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ICON_ID;
    data
}

/// Which green the notification area glyph should be drawn in.
///
/// Windows has no template-image equivalent of macOS's: an app that wants its
/// tray icon to survive both taskbar themes has to look the theme up and draw
/// accordingly. `SystemUsesLightTheme` is the value the taskbar itself follows;
/// absent (older builds, or a policy that removed it) means the dark taskbar
/// that Windows 11 ships with.
fn tray_ink() -> [u8; 3] {
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize").as_ptr(),
            wide("SystemUsesLightTheme").as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut value as *mut u32 as *mut std::ffi::c_void,
            &mut size,
        )
    };
    // ERROR_SUCCESS
    if status == 0 && value == 1 {
        icon::TRAY_INK_ON_LIGHT
    } else {
        icon::TRAY_INK_ON_DARK
    }
}

fn add_tray_icon(hwnd: HWND) -> Result<()> {
    let icon = TRAY_ICON.with(|c| {
        if c.get().is_null() {
            let size = unsafe { GetSystemMetrics(SM_CXSMICON) }
                .max(unsafe { GetSystemMetrics(SM_CYSMICON) })
                .max(16) as u32;
            c.set(create_icon(size));
        }
        c.get()
    });

    let mut data = tray_data(hwnd);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = TRAY_CALLBACK;
    data.hIcon = icon;
    TRAY_TIP.with(|tip| {
        for (slot, ch) in data.szTip.iter_mut().zip(tip.borrow().encode_utf16()) {
            *slot = ch;
        }
    });

    if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
        return Err(os_err("Shell_NotifyIconW(NIM_ADD)"));
    }
    TRAY_SHOWN.with(|f| f.set(true));
    Ok(())
}

/// Put the icon in the notification area or take it out, to match the setting.
///
/// Idempotent: `NIM_ADD` on an icon that is already there fails, and
/// `NIM_DELETE` on one that is not is a no-op that still returns an error, so
/// the current state is tracked rather than asked for.
fn set_tray_visible(hwnd: HWND, visible: bool) {
    if visible == TRAY_SHOWN.with(|f| f.get()) {
        return;
    }
    if visible {
        let _ = add_tray_icon(hwnd);
    } else {
        let data = tray_data(hwnd);
        unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
        TRAY_SHOWN.with(|f| f.set(false));
    }
}

fn remove_tray_icon(hwnd: HWND) {
    let data = tray_data(hwnd);
    unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
    TRAY_ICON.with(|c| {
        let icon = c.replace(std::ptr::null_mut());
        if !icon.is_null() {
            unsafe { DestroyIcon(icon) };
        }
    });
}

/// Turn the procedurally drawn glyph into an `HICON`.
///
/// A DIB section rather than `CreateBitmap`: the colour bitmap has to keep its
/// alpha channel byte-for-byte, and a device-dependent bitmap is only 32-bit
/// by coincidence of the current display mode.
fn create_icon(size: u32) -> HICON {
    let glyph = icon::tray_icon(size, tray_ink());
    let Ok(color) = util::DibSection::from_image(std::ptr::null_mut(), &glyph) else {
        return std::ptr::null_mut();
    };
    unsafe {
        // An all-zero 1bpp mask means "fully opaque"; the alpha channel in the
        // colour bitmap does the actual shaping.
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, std::ptr::null());
        if mask.is_null() {
            return std::ptr::null_mut();
        }
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color.bitmap,
        };
        // CreateIconIndirect copies both bitmaps, so ours are freed right after
        // (the DibSection wipes and deletes itself on drop).
        let handle = CreateIconIndirect(&info);
        DeleteObject(mask as _);
        handle
    }
}

fn show_tray_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        // Nineteen translated catalogues existed while this menu said "Quit"
        // in every locale; the strings were always there, nothing was reading
        // them.
        let strings = i18n::current();
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_CAPTURE,
            wide(strings.capture_label()).as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_CAPTURE_SAVE,
            wide(strings.capture_save_label()).as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_SETTINGS,
            wide(strings.settings_label()).as_ptr(),
        );
        // Shown even when no feed is compiled in: picking it then says so,
        // which is more use than an item that quietly is not there.
        let updates_label = UPDATE_AVAILABLE.with(|u| match u.borrow().as_deref() {
            Some(version) => i18n::fill(strings.update_available, &[version]),
            None => strings.check_updates_label().to_string(),
        });
        AppendMenuW(menu, MF_STRING, MENU_CHECK_UPDATES, wide(&updates_label).as_ptr());
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_ABOUT,
            wide(&format!("{} {VERSION}", strings.menu_about)).as_ptr(),
        );
        AppendMenuW(menu, MF_STRING, MENU_QUIT, wide(strings.quit_label()).as_ptr());

        let mut cursor = POINT { x: 0, y: 0 };
        GetCursorPos(&mut cursor);
        // Documented dance: the menu only dismisses correctly when its owner is
        // in the foreground, and needs a nudge afterwards.
        SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN,
            cursor.x,
            cursor.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match chosen as usize {
            MENU_CAPTURE => push(Event::Capture),
            MENU_CAPTURE_SAVE => push(Event::CaptureAndSave),
            MENU_SETTINGS => push(Event::OpenSettings),
            MENU_CHECK_UPDATES => push(Event::CheckForUpdates),
            MENU_ABOUT => push(Event::About),
            MENU_QUIT => push(Event::Quit),
            _ => {}
        }
    }
}

/// Opens the address when the link in the About box is clicked.
///
/// `lpCallbackData` carries the URL, already wide and NUL-terminated, and
/// outlives the modal call that set it -- `TaskDialogIndirect` does not
/// return until the dialog is gone.
unsafe extern "system" fn about_callback(
    _hwnd: HWND,
    msg: TASKDIALOG_NOTIFICATIONS,
    _wparam: WPARAM,
    _lparam: LPARAM,
    data: isize,
) -> windows_sys::core::HRESULT {
    if msg == TDN_HYPERLINK_CLICKED && data != 0 {
        let open = wide("open");
        ShellExecuteW(
            std::ptr::null_mut(),
            open.as_ptr(),
            data as *const u16,
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
    0
}

unsafe extern "system" fn host_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg != 0 && msg == SHOW_SETTINGS.with(|m| m.get()) {
        push(Event::OpenSettings);
        return 0;
    }

    if msg != 0 && msg == QUIT_REQUEST.with(|m| m.get()) {
        push(Event::Quit);
        return 0;
    }

    if msg == TASKBAR_CREATED.with(|m| m.get()) && msg != 0 {
        // Explorer restarted and forgot about us — but only put the icon
        // back if it was there to begin with.
        if TRAY_SHOWN.with(|f| f.get()) {
            let _ = add_tray_icon(hwnd);
        }
        return 0;
    }

    match msg {
        WM_HOTKEY => {
            if !OVERLAY_ACTIVE.with(|f| f.get()) && !capture_in_modal() {
                push(Event::Capture);
            }
            0
        }
        WM_TIMER if wparam == UPDATE_TIMER as usize => {
            // A capture on screen owns the machine; the check can wait for it.
            if OVERLAY_ACTIVE.with(|f| f.get()) {
                arm_update_timer(hwnd, Some(60_000));
            } else {
                let now = std::time::Instant::now();
                UPDATE_SCHEDULE.with(|s| {
                    if let Some(schedule) = s.borrow_mut().as_mut() {
                        schedule.checked(now);
                    }
                });
                push(Event::UpdateCheckDue);
                arm_update_timer(hwnd, None);
            }
            0
        }
        TRAY_CALLBACK => {
            // Either button opens the menu, which is what a status icon is
            // for and what the macOS one has always done. Left-click used to
            // start a capture outright: a single stray click put a
            // full-screen overlay over whatever the user was doing, with no
            // warning and with nothing else on the icon behaving that way.
            // The hotkey is how you capture without going through the menu.
            if matches!(lparam as u32, WM_LBUTTONUP | WM_RBUTTONUP) {
                show_tray_menu(hwnd);
            }
            0
        }
        WM_COMMAND => {
            match wparam & 0xFFFF {
                MENU_CAPTURE => push(Event::Capture),
                MENU_CAPTURE_SAVE => push(Event::CaptureAndSave),
                MENU_SETTINGS => push(Event::OpenSettings),
                MENU_CHECK_UPDATES => push(Event::CheckForUpdates),
                MENU_ABOUT => push(Event::About),
                MENU_QUIT => push(Event::Quit),
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// The system's ordered preferred UI languages, as BCP 47 tags.
///
/// A free function as well as a trait method: the settings window needs it
/// to resolve "follow the system" the moment it is chosen, and it has no
/// backend to ask.
pub(crate) fn preferred_language_tags() -> Vec<String> {
        // `MUI_LANGUAGE_NAME` gives BCP 47 tags ("zh-Hans-CN", "en-GB"), which
        // is what `Language::from_tag` expects. The buffer is a run of
        // null-terminated strings ending in a second null.
        const MUI_LANGUAGE_NAME: u32 = 0x8;
        unsafe {
            let mut count = 0u32;
            let mut chars = 0u32;
            if GetUserPreferredUILanguages(
                MUI_LANGUAGE_NAME,
                &mut count,
                std::ptr::null_mut(),
                &mut chars,
            ) == 0
                || chars == 0
            {
                return Vec::new();
            }
            let mut buffer = vec![0u16; chars as usize];
            if GetUserPreferredUILanguages(
                MUI_LANGUAGE_NAME,
                &mut count,
                buffer.as_mut_ptr(),
                &mut chars,
            ) == 0
            {
                return Vec::new();
            }
            buffer
                .split(|c| *c == 0)
                .filter(|part| !part.is_empty())
                .map(String::from_utf16_lossy)
                .collect()
        }
}
