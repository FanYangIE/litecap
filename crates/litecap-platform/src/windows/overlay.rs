//! The selection overlay.
//!
//! One borderless, top-most window spanning the entire virtual desktop, so a
//! drag can cross monitors without any hand-off logic. It shows the frame that
//! was captured *before* the window appeared, which is what makes the overlay
//! feel instant and keeps the overlay itself out of the screenshot.
//!
//! The session has two phases. While selecting, every decision about what a
//! drag means lives in [`litecap_core::selection`]; once a region is committed
//! the same window becomes the annotation editor, and the decisions move to
//! [`litecap_core::editor`]. This module only translates messages into calls
//! and paints the result -- it decides nothing about either.

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    AlphaBlend, BeginPaint, BitBlt, CreateCompatibleDC, CreateFontW, CreateSolidBrush, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, SelectObject, SetBkMode,
    SetTextColor, AC_SRC_OVER, BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DT_CALCRECT, DT_LEFT, DT_SINGLELINE, FF_DONTCARE, FW_SEMIBOLD,
    HBRUSH, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, IsChild, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassExW,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, ShowWindow, TranslateMessage,
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, IDC_ARROW, IDC_CROSS, IDC_IBEAM,
    IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, MSG, SW_SHOW, WM_CTLCOLOREDIT,
    WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WM_SETFOCUS, WM_TIMER,
    WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use litecap_core::annotate::{Pt, Shape, ShapeHandle, Style};
use litecap_core::editor::{EditAction, Editor, EditorKey, Handle};
use litecap_core::frame::Frame;
use litecap_core::geom::{Point, Rect, VirtualDesktop};
use litecap_core::selection::{size_label, Outcome, Selection};
use litecap_core::toolbar::{self, Item, Layout};
use litecap_core::{i18n, Config};

use super::gdiplus::Canvas;
use super::render::{self, Origin};
use super::textinput::{self, TextInput};
use super::util::{os_err, wide, DibSection};
use super::windowlist;
use crate::PlatformError;
use crate::{OverlayOutcome, Result};

pub(crate) const CLASS_NAME: &str = "SnapRegionOverlay";

/// Selection border, in physical pixels at 100% scale.
const BORDER_PX: i32 = 2;
/// How far outside the selection a repaint has to reach to cover the readout.
const DIRTY_MARGIN_PX: i32 = 96;

const COLOR_BORDER: COLORREF = rgb(0x4A, 0x9E, 0x2E);
const COLOR_HUD_BG: COLORREF = rgb(0x1A, 0x1A, 0x1A);
const COLOR_HUD_TEXT: COLORREF = rgb(0xF2, 0xF2, 0xF2);

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// The crop with every mosaic stroke already baked into it.
struct MosaicLayer {
    dc: HDC,
    previous: HGDIOBJ,
    /// Selected into `dc`; held so GDI keeps the pixels alive, and wiped on
    /// drop like every other copy of the desktop in this module.
    #[allow(dead_code)]
    dib: DibSection,
}

impl Drop for MosaicLayer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteDC(self.dc);
        }
    }
}

/// A ready-to-blit copy of the crop with the mosaic applied.
///
/// Rebuilding it means pixelating a full-screen crop, which costs milliseconds;
/// the editor repaints on every mouse move, so it is keyed and reused. The key
/// is the crop plus the total number of points in every mosaic stroke -- the
/// stroke being dragged grows by a point per move, so that alone catches every
/// change that matters.
struct MosaicCache {
    key: Option<(Rect, usize)>,
    layer: Option<MosaicLayer>,
}

impl MosaicCache {
    fn new() -> Self {
        Self {
            key: None,
            layer: None,
        }
    }

    fn clear(&mut self) {
        self.key = None;
        self.layer = None;
    }
}

/// Which half of the session is running.
enum Phase {
    Selecting(Selection),
    Editing(Editor),
}

/// Everything one overlay session owns. Dropped — and wiped — when it ends.
struct Overlay {
    phase: Phase,
    /// The captured desktop, kept whole: the editor renders the finished image
    /// from it at capture scale, which is not the scale it is displayed at.
    frame: Frame,
    /// Where the toolbar sits, recomputed whenever the crop moves.
    toolbar: Layout,
    toolbar_origin: Point,
    /// A ready-to-blit copy of the crop with the mosaic baked in.
    mosaic: MosaicCache,
    /// The label being typed right now, if any.
    text: Option<TextInput>,
    bounds: Rect,
    desktop: VirtualDesktop,
    dim_percent: u8,
    save_mode: bool,
    /// Whether the toolbar offers "send to a device"; fixed for the session.
    transfer_enabled: bool,
    outcome: Option<OverlayOutcome>,
    had_focus: bool,
    /// The toolbar button the pointer is resting on, if any.
    hovered: Option<Item>,
    /// How the magnifier spells the colour it is sampling.
    colour_format: litecap_core::loupe::ColourFormat,
    /// Whether the colour now under the crosshair has just been copied.
    /// Cleared by the next pointer move, like the macOS side.
    colour_copied: bool,
    /// A copied colour, waiting for the tick to have been seen.
    ///
    /// Taking a colour ends the capture: what the user asked for is already on
    /// the clipboard, and staying would leave it one Enter away from being
    /// replaced by the image. The wait is only long enough for the
    /// acknowledgement to register, and it has to happen here because once the
    /// overlay is gone there is no readout left to put a tick in.
    colour_ending: Option<String>,

    // `base` and `shade` are selected into the DCs below; they are held so
    // GDI keeps the pixels alive for as long as the DCs are used.
    #[allow(dead_code)]
    base: DibSection,
    back: DibSection,
    base_dc: HDC,
    back_dc: HDC,
    prev_base: HGDIOBJ,
    prev_back: HGDIOBJ,
    #[allow(dead_code)]
    shade: DibSection,
    shade_dc: HDC,
    prev_shade: HGDIOBJ,

    border_brush: HBRUSH,
    hud_brush: HBRUSH,
    font: HFONT,
    hint_font: HFONT,

    /// Client-space rectangle painted last time, so the next move can erase it.
    last_dirty: Option<Rect>,
    /// The same, for the magnifier: it follows the pointer rather than the
    /// selection, so the two trails have nothing to do with each other.
    last_loupe: Option<Rect>,
}

/// Show the overlay and block until the user commits or cancels.
pub(crate) fn select_region(
    frame: Frame,
    desktop: &VirtualDesktop,
    config: &Config,
    save_mode: bool,
) -> Result<OverlayOutcome> {
    let bounds = desktop.bounds();
    register_class()?;

    let mut overlay = Box::new(Overlay::new(frame, desktop, config, save_mode, bounds)?);

    let class = wide(CLASS_NAME);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance(),
            std::ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        return Err(os_err("CreateWindowExW(overlay)"));
    }

    unsafe {
        SetWindowLongPtrW(
            hwnd,
            GWLP_USERDATA,
            overlay.as_mut() as *mut Overlay as isize,
        );
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        SetCapture(hwnd);
    }

    // Nested loop: the overlay is modal to the app but never to the system.
    let mut requeue_quit: Option<WPARAM> = None;
    while overlay.outcome.is_none() {
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        let got = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if got == 0 {
            requeue_quit = Some(msg.wParam);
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
        ReleaseCapture();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);
        if let Some(code) = requeue_quit {
            // Someone asked the app to quit while the overlay was up; let the
            // outer loop see it.
            PostQuitMessage(code as i32);
        }
    }

    Ok(overlay.outcome.take().unwrap_or_default())
}

/// The timer that ends a session once a colour has been taken, and how long
/// the tick stays up before it fires. Long enough to be seen, short enough
/// that the overlay does not feel stuck.
const COLOUR_TIMER: usize = 1;
const COLOUR_LINGER_MS: u32 = 400;

/// Whether Shift is down right now.
///
/// Read at the moment the event is handled rather than carried in the message:
/// a drag is a stream of moves, and the user may press or release the modifier
/// part way through one.
/// Arrows, with the two modifiers Snipaste trained people on: plain moves the
/// crop, Ctrl grows it, Shift shrinks it -- one unit at a time, which is the
/// only way to land on an exact pixel.
fn arrow_key(vk: u32, ctrl: bool, shift: bool) -> Option<EditorKey> {
    let (dx, dy) = match vk as u16 {
        k if k == VK_LEFT => (-1, 0),
        k if k == VK_RIGHT => (1, 0),
        k if k == VK_UP => (0, -1),
        k if k == VK_DOWN => (0, 1),
        _ => return None,
    };
    Some(match (ctrl, shift) {
        (true, _) => EditorKey::Grow { dx, dy },
        (_, true) => EditorKey::Shrink { dx, dy },
        _ => EditorKey::Nudge { dx, dy },
    })
}

fn shift_held() -> bool {
    unsafe { GetKeyState(VK_SHIFT as i32) < 0 }
}

fn instance() -> windows_sys::Win32::Foundation::HMODULE {
    unsafe { GetModuleHandleW(std::ptr::null()) }
}

fn register_class() -> Result<()> {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    let mut failed = false;
    ONCE.call_once(|| {
        let class = wide(CLASS_NAME);
        let mut wc: WNDCLASSEXW = unsafe { std::mem::zeroed() };
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        // CS_DBLCLKS: the editor reopens a label on a double click, and
        // without this the second click arrives as another plain press.
        wc.style = CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = instance();
        // The overlay picks its own cursor per position in WM_SETCURSOR, and
        // returning TRUE from there keeps DefWindowProcW from reimposing this
        // one. It is the fallback for anything that route misses: a null class
        // cursor would leave whatever the pointer happened to be — including
        // the startup hourglass — or hide it outright.
        wc.hCursor = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) };
        wc.lpszClassName = class.as_ptr();
        if unsafe { RegisterClassExW(&wc) } == 0 {
            failed = true;
        }
    });
    if failed {
        return Err(os_err("RegisterClassExW(overlay)"));
    }
    Ok(())
}

/// How the user chose to finish a capture.
///
/// Three booleans threaded through one function is how a fourth ending would
/// have become `commit(false, false, true)`; naming them keeps the call sites
/// readable and makes an unhandled ending a compile error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The clipboard, and "Save as" too when `save`.
    Copy { save: bool },
    /// The clipboard, and then the delivery panel.
    Send,
    /// The screen. Nothing else is touched.
    Pin,
}

impl Overlay {
    fn new(
        frame: Frame,
        desktop: &VirtualDesktop,
        config: &Config,
        save_mode: bool,
        bounds: Rect,
    ) -> Result<Self> {
        let snapshot = &frame
            .single_tile()
            .ok_or(PlatformError::Os {
                what: "expected one desktop-wide tile",
                code: 0,
            })?
            .image;
        // Text is sized from the monitor the pointer is most likely on; the
        // difference between 100% and 200% is the difference between a
        // readable badge and an unreadable one.
        let scale = desktop
            .primary()
            .map(|m| m.scale_percent)
            .unwrap_or(100)
            .max(50);

        unsafe {
            let base_dc = CreateCompatibleDC(std::ptr::null_mut());
            let back_dc = CreateCompatibleDC(std::ptr::null_mut());
            let shade_dc = CreateCompatibleDC(std::ptr::null_mut());
            if base_dc.is_null() || back_dc.is_null() || shade_dc.is_null() {
                return Err(os_err("CreateCompatibleDC(overlay)"));
            }

            let base = DibSection::from_image(base_dc, snapshot)?;
            let back = DibSection::new(back_dc, snapshot.width(), snapshot.height())?;
            // A 1x1 black tile stretched under AlphaBlend is how the backdrop
            // is dimmed: no second full-desktop buffer is allocated.
            let shade = DibSection::new(shade_dc, 1, 1)?;
            std::ptr::write_bytes(shade.bits as *mut u8, 0, 4);

            let prev_base = SelectObject(base_dc, base.bitmap as _);
            let prev_back = SelectObject(back_dc, back.bitmap as _);
            let prev_shade = SelectObject(shade_dc, shade.bitmap as _);

            let font_px = (14 * scale as i32 / 100).max(12);
            let hint_px = (13 * scale as i32 / 100).max(11);

            Ok(Self {
                hovered: None,
                colour_format: litecap_core::loupe::ColourFormat::default(),
                colour_copied: false,
                // Enumerated here rather than at capture time: this runs
                // before the overlay window exists, so the list cannot contain
                // the overlay itself.
                phase: Phase::Selecting(
                    Selection::new(bounds)
                        .with_windows(windowlist::onscreen())
                        .with_screens(desktop.monitors.iter().map(|m| m.bounds).collect()),
                ),
                toolbar: toolbar::layout(None, config.transfer_enabled),
                toolbar_origin: Point::new(0, 0),
                mosaic: MosaicCache::new(),
                text: None,
                bounds,
                desktop: desktop.clone(),
                dim_percent: config.overlay_dim_percent,
                save_mode,
                transfer_enabled: config.transfer_enabled,
                outcome: None,
                colour_ending: None,
                had_focus: false,
                base,
                back,
                base_dc,
                back_dc,
                prev_base,
                prev_back,
                shade,
                shade_dc,
                prev_shade,
                frame,
                border_brush: CreateSolidBrush(COLOR_BORDER),
                hud_brush: CreateSolidBrush(COLOR_HUD_BG),
                font: make_font(font_px),
                hint_font: make_font(hint_px),
                last_dirty: None,
                last_loupe: None,
            })
        }
    }

    /// Virtual-desktop point for a mouse message's client coordinates.
    fn point_from_lparam(&self, lparam: LPARAM) -> Point {
        let x = (lparam & 0xFFFF) as u16 as i16 as i32;
        let y = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
        Point::new(x + self.bounds.x, y + self.bounds.y)
    }

    fn to_client(&self, r: Rect) -> Rect {
        r.translate(-self.bounds.x, -self.bounds.y)
    }

    /// The rectangle being worked on, in whichever phase is running.
    fn region(&self) -> Option<Rect> {
        match &self.phase {
            Phase::Selecting(selection) => selection.current_rect(),
            Phase::Editing(editor) => Some(editor.region),
        }
    }

    fn cursor(&self) -> Point {
        match &self.phase {
            Phase::Selecting(selection) => selection.cursor(),
            Phase::Editing(editor) => editor.cursor(),
        }
    }

    fn border_px(&self) -> i32 {
        let scale = self
            .desktop
            .monitor_at(self.cursor())
            .map(|m| m.scale_percent)
            .unwrap_or(100);
        (BORDER_PX * scale as i32 / 100).max(1)
    }

    /// Client rectangle that must be repainted for the current selection.
    fn dirty(&self) -> Option<Rect> {
        let rect = self.to_client(self.region()?);
        let m = DIRTY_MARGIN_PX;
        Some(Rect::new(
            rect.x - m,
            rect.y - m,
            rect.width + m * 2,
            rect.height + m * 2,
        ))
    }

    /// Where the magnifier is now, in client pixels.
    /// Put the colour under the crosshair on the clipboard.
    ///
    /// The magnifier has always shown it; until now there was no way to take
    /// it, which made the readout something to squint at and retype.
    fn copy_sampled_colour(&mut self, hwnd: HWND) {
        // Only while the magnifier is up: that is the only time the user can
        // see which pixel they are taking, and with the copy now ending the
        // session, a key pressed blind would throw the capture away.
        if !matches!(self.phase, Phase::Selecting(_)) {
            return;
        }
        let Some(bgra) = self.frame.sample(self.cursor()) else {
            return;
        };
        let text = litecap_core::loupe::colour_label_as(bgra, self.colour_format);
        // The tick in the readout is the acknowledgement, so it goes up only
        // when the clipboard actually took the text.
        if super::clipboard::copy_text(&text).is_ok() {
            self.colour_copied = true;
            self.colour_ending = Some(text);
            unsafe { SetTimer(hwnd, COLOUR_TIMER, COLOUR_LINGER_MS, None) };
        }
    }

    /// End the session with the colour, and with nothing else.
    ///
    /// No region and no image: the clipboard already holds the colour, and the
    /// point of ending here is that nothing replaces it.
    fn finish_with_colour(&mut self, hwnd: HWND) {
        unsafe { KillTimer(hwnd, COLOUR_TIMER) };
        let colour = self.colour_ending.take();
        self.finish(OverlayOutcome {
            colour,
            ..OverlayOutcome::cancelled()
        });
    }

    fn invalidate_loupe(&mut self, hwnd: HWND) {
        if let Some(area) = self.loupe_dirty() {
            let local = self.to_client(area);
            let rect = RECT {
                left: local.x,
                top: local.y,
                right: local.right(),
                bottom: local.bottom(),
            };
            unsafe { InvalidateRect(hwnd, &rect, 0) };
        }
    }

    fn loupe_dirty(&self) -> Option<Rect> {
        if !matches!(self.phase, Phase::Selecting(_)) {
            return None;
        }
        let frame = self.to_client(litecap_core::loupe::frame(self.cursor(), self.bounds));
        Some(Rect::new(
            frame.x - 2,
            frame.y - 2,
            frame.width + 4,
            frame.height + 4,
        ))
    }

    fn invalidate_selection(&mut self, hwnd: HWND) {
        let next = self.dirty();
        let next_loupe = self.loupe_dirty();
        for area in [self.last_loupe, next_loupe].into_iter().flatten() {
            let r = RECT {
                left: area.x,
                top: area.y,
                right: area.right(),
                bottom: area.bottom(),
            };
            unsafe { InvalidateRect(hwnd, &r, 0) };
        }
        self.last_loupe = next_loupe;
        for area in [self.last_dirty, next].into_iter().flatten() {
            let r = RECT {
                left: area.x,
                top: area.y,
                right: area.right(),
                bottom: area.bottom(),
            };
            unsafe { InvalidateRect(hwnd, &r, 0) };
        }
        self.last_dirty = next;
    }

    fn finish(&mut self, outcome: OverlayOutcome) {
        self.outcome = Some(outcome);
    }

    fn on_outcome(&mut self, outcome: Outcome, hwnd: HWND) {
        match outcome {
            Outcome::Continue { redraw } => {
                if redraw {
                    self.invalidate_selection(hwnd);
                }
            }
            Outcome::Cancel => self.finish(OverlayOutcome::cancelled()),
            // Committing a selection no longer ends the session: the same
            // window becomes the annotation editor, exactly as on macOS.
            Outcome::Capture(region) => {
                self.phase = Phase::Editing(Editor::new(region, self.bounds));
                self.reposition_toolbar();
                self.invalidate_all(hwnd);
            }
        }
    }

    /// Repaint everything.
    ///
    /// The editor draws a toolbar, marks and grips that can each sit anywhere
    /// inside the crop, so the tight dirty rectangle the selection phase
    /// computes no longer describes what changed.
    fn invalidate_all(&mut self, hwnd: HWND) {
        self.last_dirty = None;
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }

    /// Put the toolbar where the core layout says it goes, and tell the mosaic
    /// cache which crop it is caching.
    fn reposition_toolbar(&mut self) {
        let Phase::Editing(editor) = &self.phase else {
            return;
        };
        let region = editor.region;
        self.toolbar = toolbar::layout(editor.tool, self.transfer_enabled);
        self.toolbar_origin = toolbar::place(&self.toolbar, region, self.bounds);
    }

    /// Act on what the editor decided.
    fn after(&mut self, action: EditAction, hwnd: HWND) {
        match action {
            EditAction::Idle => {}
            EditAction::Redraw => {
                self.reposition_toolbar();
                self.invalidate_all(hwnd);
            }
            EditAction::Cancel => self.finish(OverlayOutcome::cancelled()),
            EditAction::Commit { save } => self.commit(Ending::Copy { save }),
            EditAction::Send => self.commit(Ending::Send),
            EditAction::Pin => self.commit(Ending::Pin),
            EditAction::RequestText(at) => self.begin_text(at, None, None, hwnd),
            EditAction::EditText {
                index,
                at,
                text,
                style,
            } => self.begin_text(at, Some((index, text)), Some(style), hwnd),
        }
    }

    /// Render the finished image and end the session.
    fn commit(&mut self, ending: Ending) {
        let Phase::Editing(editor) = &self.phase else {
            return;
        };
        let region = editor.region;
        // Applied to the finished picture, not drawn into the overlay, so
        // copy, save, pin and send all get the same result.
        let image = render::compose(&self.frame, &editor.doc, region)
            .map(|image| crate::finish_export(image, editor.beautify));
        self.finish(OverlayOutcome {
            region: Some(region),
            save_requested: matches!(ending, Ending::Copy { save: true }) || self.save_mode,
            deliver_requested: ending == Ending::Send,
            pin_requested: ending == Ending::Pin,
            image,
            colour: None,
        });
    }

    // --- Typing --------------------------------------------------------------

    fn begin_text(
        &mut self,
        at: Pt,
        editing: Option<(usize, String)>,
        style: Option<Style>,
        hwnd: HWND,
    ) {
        let Phase::Editing(editor) = &self.phase else {
            return;
        };
        let style = style.unwrap_or(editor.style);
        let region = editor.region;
        // Wide enough to type into, clipped to the crop so the field cannot
        // hang off the edge of what is being captured.
        let width = (region.right() as f64 - at.x).clamp(80.0, 420.0);
        let height = (style.font_size() * 1.9).max(24.0);
        let frame = Rect::new(
            at.x.round() as i32 - self.bounds.x,
            at.y.round() as i32 - self.bounds.y,
            width.round() as i32,
            height.round() as i32,
        );
        // Split before the call: `initial` borrows the string that `editing`
        // owns, and the index is all the field needs to keep afterwards.
        let (index, initial) = match editing {
            Some((index, text)) => (Some(index), text),
            None => (None, String::new()),
        };
        let font = unsafe { make_font(style.font_size().round() as i32) };
        // The overlay holds the mouse for the whole session; the field cannot
        // be clicked into while it does.
        unsafe { ReleaseCapture() };
        match textinput::begin(hwnd, instance(), frame, at, style, &initial, font, index) {
            Some(input) => self.text = Some(input),
            None => unsafe {
                DeleteObject(font as _);
                SetCapture(hwnd);
            },
        }
        self.invalidate_all(hwnd);
    }

    fn end_text(&mut self, keep: bool, hwnd: HWND) {
        let Some(input) = self.text.take() else {
            return;
        };
        let text = input.text();
        let at = input.at;
        let editing = input.editing;
        input.end(hwnd);
        unsafe { SetCapture(hwnd) };

        if !keep {
            self.invalidate_all(hwnd);
            return;
        }
        let action = match &mut self.phase {
            Phase::Editing(editor) => match editing {
                // An edited label keeps its own style, so it has to be
                // measured with that rather than the toolbar's.
                Some(index) => {
                    let style = editor.text_style(index).unwrap_or(editor.style);
                    let size = render::measure_text(&text, style);
                    editor.replace_text(index, &text, size)
                }
                None => {
                    let size = render::measure_text(&text, editor.style);
                    editor.add_text(at, &text, size)
                }
            },
            Phase::Selecting(_) => EditAction::Idle,
        };
        self.after(action, hwnd);
        self.invalidate_all(hwnd);
    }

    // --- Pointer and key routing ---------------------------------------------

    fn press(&mut self, at: Point, hwnd: HWND) {
        // A click anywhere else finishes the label, the same way clicking off
        // a field commits it everywhere else on the system.
        if self.text.is_some() {
            self.end_text(true, hwnd);
            return;
        }
        if let Phase::Selecting(selection) = &mut self.phase {
            let outcome = selection.on_press(at);
            self.on_outcome(outcome, hwnd);
            return;
        }
        // The toolbar floats over the canvas, so a press on it is never a
        // drawing gesture; a press on the panel that misses a button must
        // still not fall through to the canvas underneath.
        let item = toolbar::hit(&self.toolbar, self.toolbar_origin, at);
        let covered = toolbar::covers(&self.toolbar, self.toolbar_origin, at);
        let action = match &mut self.phase {
            Phase::Editing(editor) => match item {
                Some(item) => editor.apply(item),
                None if covered => EditAction::Idle,
                None => editor.on_press(at),
            },
            Phase::Selecting(_) => EditAction::Idle,
        };
        self.after(action, hwnd);
    }

    fn drag(&mut self, at: Point, hwnd: HWND) {
        match &mut self.phase {
            Phase::Selecting(selection) => {
                let outcome = selection.on_move(at);
                self.on_outcome(outcome, hwnd);
            }
            Phase::Editing(editor) => {
                let action = editor.on_move(at, shift_held());
                self.after(action, hwnd);
            }
        }
    }

    /// Track which toolbar button the pointer rests on, repainting only on
    /// the frames where the answer changes.
    /// Point the cursor at whatever a click here would do.
    ///
    /// The decision itself is `Editor::gesture_at`, shared with macOS and
    /// tested against `on_press`; this only maps it onto the stock cursors.
    fn apply_cursor(&self, at: Point) {
        use litecap_core::editor::Gesture;

        let idc = match &self.phase {
            // Dragging out a selection: the crosshair is the whole point.
            Phase::Selecting(_) => IDC_CROSS,
            Phase::Editing(editor) => {
                if toolbar::covers(&self.toolbar, self.toolbar_origin, at) {
                    IDC_ARROW
                } else {
                    match editor.gesture_at(at) {
                        // Off the crop: stop suggesting a click does something.
                        Gesture::Outside => IDC_ARROW,
                        Gesture::Draw => IDC_CROSS,
                        Gesture::TypeText => IDC_IBEAM,
                        Gesture::GrabMark | Gesture::MoveMark | Gesture::MoveCrop => IDC_SIZEALL,
                        Gesture::ResizeCrop(grip) => resize_cursor(grip),
                        Gesture::ReshapeMark(ShapeHandle::Grip(grip)) => resize_cursor(grip),
                        // An arrow's ends are placed, not resized.
                        Gesture::ReshapeMark(_) => IDC_CROSS,
                    }
                }
            }
        };
        unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), idc)) };
    }

    fn hover(&mut self, at: Point, button_held: bool, hwnd: HWND) {
        let now = if button_held || !matches!(self.phase, Phase::Editing(_)) {
            None
        } else {
            toolbar::hit(&self.toolbar, self.toolbar_origin, at)
        };
        if now != self.hovered {
            self.hovered = now;
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
        }
    }

    fn release(&mut self, at: Point, hwnd: HWND) {
        match &mut self.phase {
            Phase::Selecting(selection) => {
                let outcome = selection.on_release(at);
                self.on_outcome(outcome, hwnd);
            }
            Phase::Editing(editor) => {
                let action = editor.on_release(at, shift_held());
                self.after(action, hwnd);
            }
        }
    }

    fn key(&mut self, key: EditorKey, hwnd: HWND) {
        match &mut self.phase {
            // Escape during selection cancels the whole session; the other
            // keys mean nothing until there is something to edit.
            Phase::Selecting(selection) => {
                if key == EditorKey::Escape {
                    let outcome = selection.on_cancel();
                    self.on_outcome(outcome, hwnd);
                }
            }
            Phase::Editing(editor) => {
                let action = editor.on_key(key);
                self.after(action, hwnd);
            }
        }
    }

    fn double_click(&mut self, at: Point, hwnd: HWND) {
        let action = match &mut self.phase {
            Phase::Editing(editor) => editor.on_double_click(at),
            Phase::Selecting(_) => EditAction::Idle,
        };
        self.after(action, hwnd);
    }

    fn paint(&mut self, hwnd: HWND) {
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                let area = Rect::new(
                    ps.rcPaint.left,
                    ps.rcPaint.top,
                    ps.rcPaint.right - ps.rcPaint.left,
                    ps.rcPaint.bottom - ps.rcPaint.top,
                );
                if !area.is_empty() {
                    self.compose(area);
                    BitBlt(
                        hdc,
                        area.x,
                        area.y,
                        area.width,
                        area.height,
                        self.back_dc,
                        area.x,
                        area.y,
                        SRCCOPY,
                    );
                }
            }
            EndPaint(hwnd, &ps);
        }
    }

    /// Draw the dirty region into the back buffer.
    fn compose(&mut self, area: Rect) {
        unsafe {
            // 1. The frozen desktop, dimmed.
            BitBlt(
                self.back_dc,
                area.x,
                area.y,
                area.width,
                area.height,
                self.base_dc,
                area.x,
                area.y,
                SRCCOPY,
            );
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: (self.dim_percent.min(100) as u32 * 255 / 100) as u8,
                AlphaFormat: 0,
            };
            AlphaBlend(
                self.back_dc,
                area.x,
                area.y,
                area.width,
                area.height,
                self.shade_dc,
                0,
                0,
                1,
                1,
                blend,
            );

            // The hint explains how to *select*; once a region is committed it
            // is describing gestures that no longer apply, and it sits over the
            // editor's own canvas while doing it.
            if matches!(self.phase, Phase::Selecting(_)) {
                self.draw_hint();
            }

            // 2. The crop, at full brightness.
            if let Some(region) = self.region() {
                let client = self.to_client(region);
                if let Some(visible) = client.intersect(&area) {
                    BitBlt(
                        self.back_dc,
                        visible.x,
                        visible.y,
                        visible.width,
                        visible.height,
                        self.base_dc,
                        visible.x,
                        visible.y,
                        SRCCOPY,
                    );
                }
                // 3. Either the selection's frame and readout, or the editor.
                if matches!(self.phase, Phase::Selecting(_)) {
                    self.draw_border(client);
                    let label = if self.save_mode {
                        format!("{}   ·   Save as…", size_label(region))
                    } else {
                        size_label(region)
                    };
                    self.draw_readout(client, &label);
                } else {
                    self.draw_editor();
                }
            }

            // The magnifier is drawn last and outside the `region` branch: it
            // is there from the moment the overlay opens, before any rectangle
            // exists, which is exactly when it is most needed.
            if matches!(self.phase, Phase::Selecting(_)) {
                self.draw_loupe();
            }
        }
    }

    unsafe fn draw_loupe(&mut self) {
        let cursor = self.cursor();
        let sample = self.frame.sample(cursor);
        let Some(canvas) = Canvas::from_hdc(self.back_dc) else {
            return;
        };
        render::draw_loupe(
            self.back_dc,
            self.base_dc,
            &canvas,
            Origin {
                desktop: self.bounds,
            },
            cursor,
            self.bounds,
            litecap_core::loupe::Readout {
                sample,
                format: self.colour_format,
                copied: self.colour_copied,
            },
        );
    }

    /// Paint the annotation editor over the crop.
    ///
    /// Order matters and matches macOS: the mosaic is pixels and goes down
    /// first, everything vector goes on top of it, and the toolbar goes on top
    /// of everything because it floats.
    unsafe fn draw_editor(&mut self) {
        self.draw_mosaic_preview();

        let hidden = self.text.as_ref().and_then(|input| input.editing);
        let Phase::Editing(editor) = &self.phase else {
            return;
        };
        let Some(canvas) = Canvas::from_hdc(self.back_dc) else {
            return;
        };
        let origin = Origin {
            desktop: self.bounds,
        };
        render::draw_document(
            &canvas,
            origin,
            &editor.doc,
            editor.preview(),
            editor.region,
            // The label being re-typed is drawn by the field, not by us; two
            // copies half a pixel apart look like a rendering fault.
            hidden,
        );
        render::draw_crop_frame(&canvas, origin, editor.region);
        if let Some(shape) = editor.selected_shape() {
            render::draw_shape_handles(&canvas, origin, shape);
        }
        render::draw_toolbar(&canvas, origin, &self.toolbar, self.toolbar_origin, editor);
        if let Some(item) = self.hovered {
            if let Some(button) =
                toolbar::button_rect(&self.toolbar, self.toolbar_origin, item)
            {
                render::draw_tooltip(
                    &canvas,
                    origin,
                    item.tooltip(editor.tool, &i18n::current()),
                    button,
                    self.desktop.bounds(),
                );
            }
        }
    }

    /// Blit the crop with its mosaic strokes baked in.
    ///
    /// One rectangle, no clipping. The first version widened a GDI path into a
    /// region and blitted through it -- which compiles, runs, and silently
    /// draws nothing on a memory DC. Doing it on pixels moved the work into
    /// `Bgra8::stamp_along`, where it has a test.
    unsafe fn draw_mosaic_preview(&mut self) {
        let Phase::Editing(editor) = &self.phase else {
            return;
        };
        let region = editor.region;
        let points: usize = editor
            .doc
            .shapes()
            .iter()
            .chain(editor.preview())
            .filter_map(|shape| match shape {
                Shape::Mosaic { points, .. } => Some(points.len()),
                _ => None,
            })
            .sum();
        if points == 0 {
            self.mosaic.clear();
            return;
        }

        let key = (region, points);
        if self.mosaic.key != Some(key) {
            let scale = self.frame.output_scale_for(region) as f64 / 100.0;
            let shapes: Vec<Shape> = editor
                .doc
                .shapes()
                .iter()
                .chain(editor.preview())
                .cloned()
                .collect();
            self.mosaic.clear();
            if let Some(mut crop) = self.frame.crop(region) {
                render::apply_mosaics_with(&mut crop, shapes.iter(), region, scale);
                let dc = CreateCompatibleDC(std::ptr::null_mut());
                if !dc.is_null() {
                    match DibSection::from_image(dc, &crop) {
                        Ok(dib) => {
                            let previous = SelectObject(dc, dib.bitmap as _);
                            self.mosaic.layer = Some(MosaicLayer { dc, previous, dib });
                            self.mosaic.key = Some(key);
                        }
                        Err(_) => {
                            DeleteDC(dc);
                        }
                    }
                }
            }
        }

        let Some(layer) = &self.mosaic.layer else {
            return;
        };
        let client = self.to_client(region);
        BitBlt(
            self.back_dc,
            client.x,
            client.y,
            client.width,
            client.height,
            layer.dc,
            0,
            0,
            SRCCOPY,
        );
    }

    unsafe fn draw_border(&self, client: Rect) {
        let b = self.border_px();
        for edge in [
            Rect::new(client.x - b, client.y - b, client.width + b * 2, b),
            Rect::new(client.x - b, client.bottom(), client.width + b * 2, b),
            Rect::new(client.x - b, client.y, b, client.height),
            Rect::new(client.right(), client.y, b, client.height),
        ] {
            let r = RECT {
                left: edge.x,
                top: edge.y,
                right: edge.right(),
                bottom: edge.bottom(),
            };
            FillRect(self.back_dc, &r, self.border_brush);
        }
    }

    /// The live `W × H` badge, placed just outside the selection when there is
    /// room and just inside it when there is not.
    unsafe fn draw_readout(&self, client: Rect, label: &str) {
        let text = wide(label);
        let previous_font = SelectObject(self.back_dc, self.font as _);

        let mut measure = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        DrawTextW(
            self.back_dc,
            text.as_ptr(),
            -1,
            &mut measure,
            DT_CALCRECT | DT_SINGLELINE | DT_LEFT,
        );
        let pad = self.border_px() * 3;
        let width = measure.right - measure.left + pad * 2;
        let height = measure.bottom - measure.top + pad;

        let mut x = client.x - self.border_px();
        let mut y = client.y - self.border_px() - height - 4;
        if y < 0 {
            y = client.y + self.border_px() + 4;
        }
        x = x.clamp(0, (self.back.width as i32 - width).max(0));
        y = y.clamp(0, (self.back.height as i32 - height).max(0));

        let box_rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        FillRect(self.back_dc, &box_rect, self.hud_brush);

        let mut text_rect = RECT {
            left: x + pad,
            top: y + pad / 2,
            right: x + width - pad,
            bottom: y + height,
        };
        SetBkMode(self.back_dc, TRANSPARENT as i32);
        SetTextColor(self.back_dc, COLOR_HUD_TEXT);
        DrawTextW(
            self.back_dc,
            text.as_ptr(),
            -1,
            &mut text_rect,
            DT_SINGLELINE | DT_LEFT,
        );
        SelectObject(self.back_dc, previous_font);
    }

    /// One line of guidance, centred on the primary monitor.
    unsafe fn draw_hint(&self) {
        let Some(primary) = self.desktop.primary() else {
            return;
        };
        // The catalogue's wording, so the overlay is not the one place that
        // stays English while everything else translates. `Ctrl+S` used to be
        // spelled out here too; it lives in the badge now, where it changes to
        // show that the mode is armed rather than just claiming it exists.
        let hint = wide(litecap_core::i18n::current().hint);
        let previous_font = SelectObject(self.back_dc, self.hint_font as _);

        let mut measure = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        DrawTextW(
            self.back_dc,
            hint.as_ptr(),
            -1,
            &mut measure,
            DT_CALCRECT | DT_SINGLELINE | DT_LEFT,
        );

        let area = self.to_client(primary.bounds);
        let pad = 14 * primary.scale_percent as i32 / 100;
        let width = measure.right + pad * 2;
        let height = measure.bottom + pad;
        let x = area.x + (area.width - width) / 2;
        let y = area.y + area.height / 12;

        let box_rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        FillRect(self.back_dc, &box_rect, self.hud_brush);

        let mut text_rect = RECT {
            left: x + pad,
            top: y + pad / 2,
            right: x + width - pad,
            bottom: y + height,
        };
        SetBkMode(self.back_dc, TRANSPARENT as i32);
        SetTextColor(self.back_dc, COLOR_HUD_TEXT);
        DrawTextW(
            self.back_dc,
            hint.as_ptr(),
            -1,
            &mut text_rect,
            DT_SINGLELINE | DT_LEFT,
        );
        SelectObject(self.back_dc, previous_font);
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.base_dc, self.prev_base);
            SelectObject(self.back_dc, self.prev_back);
            SelectObject(self.shade_dc, self.prev_shade);
            DeleteDC(self.base_dc);
            DeleteDC(self.back_dc);
            DeleteDC(self.shade_dc);
            DeleteObject(self.border_brush as _);
            DeleteObject(self.hud_brush as _);
            DeleteObject(self.font as _);
            DeleteObject(self.hint_font as _);
        }
        // The DibSections wipe their own pixels on drop, but `Frame` holds a
        // plain `Bgra8` with no destructor of its own -- a whole-desktop
        // screenshot that would otherwise be left in freed heap. It used to be
        // scrubbed by the caller, which no longer owns it.
        self.frame.wipe();
        self.mosaic.clear();
    }
}

unsafe fn make_font(pixel_height: i32) -> HFONT {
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

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Overlay;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let overlay = &mut *ptr;

    // A colour has been taken and the overlay is on its way out. Only the
    // timer and the repaint it asked for still matter: a pointer move would
    // retire the tick that is the whole acknowledgement, and a key would start
    // something there is no session left to finish.
    if overlay.colour_ending.is_some() {
        return match msg {
            WM_TIMER if wparam == COLOUR_TIMER => {
                overlay.finish_with_colour(hwnd);
                0
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                overlay.paint(hwnd);
                0
            }
            WM_KILLFOCUS | WM_DESTROY => DefWindowProcW(hwnd, msg, wparam, lparam),
            _ => 0,
        };
    }

    match msg {
        WM_ERASEBKGND => 1, // every pixel is painted in WM_PAINT
        WM_PAINT => {
            overlay.paint(hwnd);
            0
        }
        WM_SETFOCUS => {
            overlay.had_focus = true;
            0
        }
        WM_KILLFOCUS => {
            // Something else took over the screen (UAC, a lock, Win+D). Leave
            // rather than stranding a full-screen top-most window.
            //
            // Except when the something else is our own text field: opening it
            // takes the focus by design, and treating that as an interruption
            // cancelled the whole capture the moment the text tool was used.
            //
            // Asked of the window tree rather than of `overlay.text`: the
            // field takes the focus from inside `textinput::begin`, before
            // that field has been stored, so checking the handle we know about
            // is checking a `None` -- which cancelled the capture the instant
            // the text tool was used.
            let taking_over = wparam as HWND;
            let is_own_field = !taking_over.is_null() && IsChild(hwnd, taking_over) != 0;
            if overlay.had_focus && !is_own_field {
                overlay.finish(OverlayOutcome::cancelled());
            }
            0
        }
        // The field paints itself; without this it is white-on-white against
        // the dark backing.
        WM_CTLCOLOREDIT => {
            if let Some(input) = &overlay.text {
                return input.colour_control(wparam as _) as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        textinput::WM_TEXT_DONE => {
            overlay.end_text(true, hwnd);
            0
        }
        textinput::WM_TEXT_CANCEL => {
            overlay.end_text(false, hwnd);
            0
        }
        WM_LBUTTONDOWN => {
            let p = overlay.point_from_lparam(lparam);
            overlay.press(p, hwnd);
            0
        }
        WM_LBUTTONDBLCLK => {
            let p = overlay.point_from_lparam(lparam);
            overlay.double_click(p, hwnd);
            0
        }
        WM_SETCURSOR => {
            // Only the client area; the frame keeps the system's arrows.
            const HTCLIENT: usize = 1;
            if (lparam as usize) & 0xFFFF == HTCLIENT {
                let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
                if windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) != 0 {
                    overlay.apply_cursor(Point::new(p.x, p.y));
                    return 1;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let p = overlay.point_from_lparam(lparam);
            // Moving off the sampled pixel retires the copy acknowledgement.
            // The magnifier follows the pointer, so the repaint that clears
            // the tick is the one that was happening anyway.
            overlay.colour_copied = false;
            overlay.drag(p, hwnd);
            // Only a bare move: while a button is held the pointer is
            // resizing a mark, and a label popping up would be noise.
            // MK_LBUTTON, which windows-sys does not re-export here.
            const MK_LBUTTON: usize = 0x0001;
            let held = wparam & MK_LBUTTON != 0;
            overlay.hover(p, held, hwnd);
            // Windows sends no WM_SETCURSOR while the mouse is captured, which
            // is exactly the stretch — the drag — where the pointer most needs
            // to say what it is doing.
            overlay.apply_cursor(p);
            0
        }
        WM_LBUTTONUP => {
            let p = overlay.point_from_lparam(lparam);
            overlay.release(p, hwnd);
            0
        }
        WM_RBUTTONDOWN => {
            overlay.key(EditorKey::Escape, hwnd);
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u32;
            let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
            let shift = GetKeyState(VK_SHIFT as i32) < 0;
            // Chords are resolved here because this is the only layer that
            // knows Windows spells "undo" as Ctrl+Z; the core only sees intent.
            let key = if vk == VK_ESCAPE as u32 {
                Some(EditorKey::Escape)
            } else if vk == VK_RETURN as u32 {
                Some(EditorKey::Enter)
            } else if ctrl && vk == b'Z' as u32 {
                Some(if shift {
                    EditorKey::Redo
                } else {
                    EditorKey::Undo
                })
            } else if ctrl && vk == b'Y' as u32 {
                Some(EditorKey::Redo)
            } else if ctrl && vk == b'C' as u32 {
                // The shortcut everyone tries first. Enter has always done
                // this; nothing on the keyboard said so.
                Some(EditorKey::Enter)
            } else if ctrl && vk == b'S' as u32 {
                Some(EditorKey::Save)
            } else if ctrl && vk == b'P' as u32 {
                Some(EditorKey::Pin)
            } else if let Some(key) = arrow_key(vk, ctrl, shift) {
                Some(key)
            } else {
                None
            };
            // The magnifier's two keys, which work in either phase: the
            // colour under the crosshair is on screen whichever one is
            // running, so being able to take it should not depend on that.
            if key.is_none() && !ctrl && vk == b'C' as u32 {
                if shift {
                    // Cycle rather than copy, and repaint: the readout is how
                    // the user sees which spelling the next C will give them.
                    overlay.colour_format = overlay.colour_format.next();
                    overlay.colour_copied = false;
                    overlay.invalidate_loupe(hwnd);
                } else {
                    overlay.copy_sampled_colour(hwnd);
                    // The readout carries the acknowledgement, so it has to be
                    // repainted for the tick to appear at all.
                    overlay.invalidate_loupe(hwnd);
                }
                return 0;
            }
            match key {
                // Ctrl+S while still selecting has no editor to save from; it
                // arms "Save as" for the capture instead, as it always did.
                Some(EditorKey::Save) if matches!(overlay.phase, Phase::Selecting(_)) => {
                    overlay.save_mode = !overlay.save_mode;
                    overlay.invalidate_selection(hwnd);
                }
                Some(key) => overlay.key(key, hwnd),
                None => {}
            }
            0
        }
        WM_DESTROY => 0,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Which double-headed arrow belongs to a grip.
fn resize_cursor(grip: Handle) -> *const u16 {
    match grip {
        Handle::NorthWest | Handle::SouthEast => IDC_SIZENWSE,
        Handle::NorthEast | Handle::SouthWest => IDC_SIZENESW,
        Handle::North | Handle::South => IDC_SIZENS,
        Handle::East | Handle::West => IDC_SIZEWE,
    }
}

#[cfg(test)]
mod key_mapping_tests {
    use super::*;

    /// The arrow codes are easy to transpose; a swapped pair moves the crop
    /// the wrong way and nothing else notices.
    #[test]
    fn each_arrow_moves_the_way_it_points() {
        for (vk, dx, dy) in [
            (VK_LEFT, -1, 0),
            (VK_RIGHT, 1, 0),
            (VK_UP, 0, -1),
            (VK_DOWN, 0, 1),
        ] {
            assert_eq!(
                arrow_key(vk as u32, false, false),
                Some(EditorKey::Nudge { dx, dy }),
                "vk {vk}"
            );
        }
    }

    #[test]
    fn the_modifiers_pick_grow_or_shrink_and_control_wins() {
        assert_eq!(
            arrow_key(VK_RIGHT as u32, true, false),
            Some(EditorKey::Grow { dx: 1, dy: 0 })
        );
        assert_eq!(
            arrow_key(VK_RIGHT as u32, false, true),
            Some(EditorKey::Shrink { dx: 1, dy: 0 })
        );
        // Both down at once is ambiguous; growing is the one that cannot
        // silently destroy a careful selection.
        assert_eq!(
            arrow_key(VK_RIGHT as u32, true, true),
            Some(EditorKey::Grow { dx: 1, dy: 0 })
        );
    }

    #[test]
    fn nothing_else_is_swallowed() {
        for vk in [b'C' as u16, b'S' as u16, b'P' as u16, VK_RETURN, VK_ESCAPE] {
            assert_eq!(arrow_key(vk as u32, false, false), None, "vk {vk}");
        }
    }
}
