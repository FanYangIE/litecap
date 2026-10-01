//! The platform boundary.
//!
//! `litecap-core` is pure logic; `litecap-app` is product wiring. Everything that
//! has to talk to an operating system lives here, behind one small trait so a
//! future macOS or Linux backend is an added module rather than a rewrite.
//!
//! The boundary is split along the seams named in the product brief:
//!
//! | Concern     | Trait method                                  |
//! |-------------|-----------------------------------------------|
//! | capture     | [`Backend::monitors`], [`Backend::capture_desktop`] |
//! | overlay     | [`Backend::select_region`]                    |
//! | hotkey      | [`Backend::run_event_loop`] (emits [`Event::Capture`]) |
//! | clipboard   | [`Backend::copy_image`]                       |
//! | storage     | [`Backend::ask_save_path`]                    |
//! | transfer    | [`transfer`] — interface only, no implementation |

use std::fmt;
use std::path::PathBuf;

use litecap_core::frame::Frame;
use litecap_core::geom::{Rect, VirtualDesktop};
use litecap_core::i18n;
use litecap_core::image::Bgra8;
use litecap_core::Config;

pub mod localserve;
pub mod transfer;

#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
mod macos;

/// Off-screen renders of the overlay, for the website's screenshots. Behind a
/// feature: the overlay draws itself into a window everywhere else.
#[cfg(all(target_os = "macos", feature = "shots"))]
pub use macos::shots;

#[cfg(not(any(windows, target_os = "macos")))]
mod unsupported;

/// Everything that can go wrong at the OS boundary.
#[derive(Debug)]
pub enum PlatformError {
    /// The current platform has no backend compiled in.
    Unsupported(&'static str),
    /// A Win32/GDI call failed. `code` is `GetLastError` where meaningful.
    Os { what: &'static str, code: u32 },
    /// The hotkey is already owned by another application.
    HotkeyTaken { hotkey: String },
    /// The OS refused an operation because the user has not granted a
    /// permission. macOS gates screen capture this way; Windows does not.
    ///
    /// `guidance` travels with the error so whatever surfaces it can tell the
    /// user what to actually do, instead of a dead end.
    PermissionDenied {
        what: &'static str,
        guidance: String,
    },
    /// The clipboard was locked by another process for too long.
    ClipboardBusy,
    /// Pixel handling failed (bad dimensions, encoder error).
    Image(litecap_core::ImageError),
    /// Writing an explicitly requested file failed.
    Io(std::io::Error),
    /// An update check or download failed. The only error that can involve
    /// the network at all.
    Network(String),
}

impl PlatformError {
    /// The message to put in front of a user, in the language they chose.
    ///
    /// `Display` stays as it is: it is the developer-facing form that goes to
    /// `--diagnose` and to stderr, where an English string is what someone
    /// searching for the cause actually wants. Anything shown in a dialog
    /// goes through here instead, because a translated app that reports its
    /// failures in English is only translated until something goes wrong.
    ///
    /// The technical tail is kept, untranslated, after the localized
    /// sentence: it is a filename or an OS error code, and losing it would
    /// make a report unactionable.
    pub fn localized(&self) -> String {
        let c = i18n::current();
        match self {
            PlatformError::ClipboardBusy => c.error_clipboard.to_string(),
            PlatformError::HotkeyTaken { hotkey } => i18n::fill(c.error_hotkey_taken, &[hotkey]),
            PlatformError::Io(e) => i18n::fill(c.error_write, &[&e.to_string()]),
            PlatformError::Network(e) => i18n::fill(c.update_failed, &[e]),
            PlatformError::PermissionDenied { guidance, .. } => guidance.clone(),
            // The rest can only arise on the capture path.
            other => i18n::fill(c.error_capture, &[&other.to_string()]),
        }
    }
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlatformError::Unsupported(p) => write!(f, "{p} is not supported by this build"),
            PlatformError::Os { what, code } => write!(f, "{what} failed (os error {code})"),
            PlatformError::HotkeyTaken { hotkey } => {
                write!(f, "another application already owns {hotkey}")
            }
            PlatformError::PermissionDenied { what, guidance } => {
                write!(f, "{what} permission has not been granted.\n\n{guidance}")
            }
            PlatformError::ClipboardBusy => write!(f, "the clipboard is locked by another app"),
            PlatformError::Image(e) => write!(f, "{e}"),
            PlatformError::Io(e) => write!(f, "{e}"),
            PlatformError::Network(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PlatformError {}

impl From<litecap_core::ImageError> for PlatformError {
    fn from(e: litecap_core::ImageError) -> Self {
        PlatformError::Image(e)
    }
}

impl From<std::io::Error> for PlatformError {
    fn from(e: std::io::Error) -> Self {
        PlatformError::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, PlatformError>;

/// Product name, duplicated here so the default `report_error` can title a
/// dialog without `litecap-platform` depending on the app crate.
const APP_NAME_FALLBACK: &str = litecap_core::APP_NAME;

/// Something the user asked for, from the tray or the global hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Start a region capture.
    Capture,
    /// Start a region capture that also opens "Save as" when it commits.
    CaptureAndSave,
    /// Show the about/help box.
    About,
    /// Open the settings window.
    OpenSettings,
    /// Ask the update feed whether there is a newer version, because the user
    /// picked it from the menu. Says so either way, and offers to install.
    CheckForUpdates,
    /// The same question, asked by the clock rather than by the user.
    ///
    /// Answered silently: nothing is shown, nothing is installed, and the only
    /// visible effect is what the menu item says afterwards.
    UpdateCheckDue,
    /// Leave.
    Quit,
}

/// What the app wants the event loop to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Quit,
}

/// Result of one overlay session.
#[derive(Debug, Default)]
pub struct OverlayOutcome {
    /// The selected region in desktop units, or `None` if cancelled.
    pub region: Option<Rect>,
    /// The user asked for "Save as" as well as the clipboard copy.
    pub save_requested: bool,
    /// The user asked to offer it to another device on this network.
    pub deliver_requested: bool,
    /// The user asked to leave it floating on the screen instead of copying.
    pub pin_requested: bool,
    /// The finished pixels. Always present when `region` is.
    pub image: Option<Bgra8>,
    /// A colour taken from the magnifier, already on the clipboard.
    ///
    /// Its own ending, and the only one with no `region`: taking a colour ends
    /// the capture precisely so that nothing else can land on the clipboard
    /// afterwards and take the colour away again.
    pub colour: Option<String>,
}

impl OverlayOutcome {
    /// Nothing selected, nothing drawn, nothing to write anywhere.
    pub fn cancelled() -> Self {
        Self::default()
    }
}

/// The operations LiteCap needs from an operating system.
pub trait Backend {
    /// Human-readable backend name, for `--version` and the about box.
    fn name(&self) -> &'static str;

    /// Make the process DPI-aware. Must run before any window exists.
    fn prepare(&self) -> Result<()>;

    /// Claim the single-instance slot.
    ///
    /// `false` means another copy of LiteCap already owns the hotkey, and this
    /// process should exit quietly rather than fight it.
    fn claim_single_instance(&self) -> Result<bool>;

    /// Enumerate monitors in virtual-desktop physical pixels.
    fn monitors(&self) -> Result<VirtualDesktop>;

    /// Grab the whole virtual desktop as it looks right now.
    ///
    /// One tile per monitor, each at that monitor's native pixel density; see
    /// [`litecap_core::frame`] for why this is not a single buffer.
    fn capture_desktop(&self, desktop: &VirtualDesktop) -> Result<Frame>;

    /// Show the selection overlay over `frame` and block until the user commits
    /// or cancels.
    ///
    /// Takes the frame **by value**: an overlay with an annotation editor has
    /// to crop, pixelate and re-render those pixels itself, and handing it
    /// ownership is also what guarantees the frozen desktop is dropped when
    /// the overlay closes rather than lingering in the caller.
    fn select_region(
        &self,
        frame: Frame,
        desktop: &VirtualDesktop,
        config: &Config,
        save_mode: bool,
    ) -> Result<OverlayOutcome>;

    /// Put an image on the system clipboard.
    fn copy_image(&self, image: &Bgra8) -> Result<()>;

    /// Leave an image on the screen as a floating window that stays on top.
    ///
    /// Takes ownership: the window outlives this call — that is the whole
    /// point of it — and it has to be able to hand its own pixels back to the
    /// clipboard or to "Save as" long after the capture that made it is gone.
    ///
    /// `at` is where the region was captured from, in desktop units, so the
    /// pin appears exactly over the pixels it was cut out of.
    fn pin_image(&self, image: Bgra8, at: Rect) -> Result<()> {
        let _ = (image, at);
        Err(PlatformError::Unsupported("pinning to the screen"))
    }

    /// Show the system "Save as" dialog. `None` means the user cancelled.
    fn ask_save_path(&self, suggested_file_name: &str) -> Result<Option<PathBuf>>;

    /// Brief, non-interactive confirmation. Never steals focus.
    fn confirm(&self, text: &str, near: Option<Rect>) -> Result<()>;

    /// Show a modal message (errors, about box).
    fn message_box(&self, title: &str, text: &str) -> Result<()>;

    /// The About box: `text`, then `url` as something the user can click.
    ///
    /// Separate from [`Backend::message_box`] because a plain modal cannot
    /// carry a link, and the two platforms make one in entirely different
    /// ways — a task dialog with hyperlinks enabled, an alert with an
    /// accessory view. The default keeps the address visible on a backend
    /// that can do neither: unclickable is worse than absent, but only just.
    fn show_about(&self, text: &str, url: &str) -> Result<()> {
        self.message_box(APP_NAME_FALLBACK, &format!("{text}\n{url}"))
    }

    /// Report a failure, offering whatever remedies the platform can.
    ///
    /// A plain message is the floor; a backend that can do better — open the
    /// right settings pane, restart itself — should. Handing the user a dead
    /// end is the failure mode this exists to prevent.
    fn report_error(&self, error: &PlatformError) -> Result<()> {
        self.message_box(APP_NAME_FALLBACK, &error.localized())
    }

    /// Ask the copy that is already running to show itself.
    ///
    /// Called by the second launch, just before it exits. With the status
    /// icon hidden this is the *only* way back to Settings, so a backend that
    /// cannot do it leaves the user stranded: the default is a no-op only
    /// because a platform may genuinely have no channel for it.
    fn nudge_running_instance(&self) {}

    /// The local wall clock, for the default "Save as" file name.
    fn now(&self) -> WallClock;

    /// Download a URL.
    ///
    /// The only method in the whole trait that touches the network, and it is
    /// only ever reached from the menu's "Check for Updates".
    fn fetch(&self, _url: &str) -> Result<Vec<u8>> {
        Err(PlatformError::Unsupported("network access"))
    }

    /// Replace the running application with the one in `image`.
    ///
    /// `version` is what the signed manifest says the replacement is. It has
    /// to be passed in: the only version this process knows is its own, and
    /// writing that into the system's list of installed programs — which is
    /// what the Windows backend did — records the number it was trying to
    /// correct.
    /// Say in the menu that `version` is available, or take it back with
    /// `None`. A no-op on a backend with no menu to say it in.
    fn note_update(&self, _version: Option<&str>) {}

    fn install_update(&self, _image: &[u8], _version: &str) -> Result<()> {
        Err(PlatformError::Unsupported("self-update"))
    }

    /// Show the settings window and block until the user closes it.
    ///
    /// Returns the settings as the user left them, or `None` when nothing
    /// changed. Applying them to the running app — re-registering the hotkey,
    /// relabelling the menu — is the backend's job, because only it knows
    /// what it installed; persisting them is the caller's.
    fn show_settings(&self, current: &Config) -> Result<Option<Config>> {
        let _ = current;
        Err(PlatformError::Unsupported("settings window"))
    }

    /// Offer one capture to another device on the local network.
    ///
    /// Blocks while the panel is open, exactly like "Save as" does, and
    /// everything it starts — a socket, a share sheet — is over before it
    /// returns. Only ever called when the user has turned delivery on *and*
    /// pressed the button.
    fn deliver(&self, png: &[u8], file_name: &str) -> Result<()> {
        let _ = (png, file_name);
        Err(PlatformError::Unsupported("local delivery"))
    }

    /// A yes/no question. `true` means the user chose `confirm`.
    fn ask(&self, title: &str, text: &str, confirm: &str, cancel: &str) -> Result<bool> {
        let _ = (confirm, cancel);
        self.message_box(title, text)?;
        Ok(false)
    }

    /// The user's preferred languages, best first, as BCP 47 tags.
    ///
    /// Empty when the platform will not say, which leaves LiteCap in English.
    fn preferred_languages(&self) -> Vec<String> {
        Vec::new()
    }

    /// A caveat about reading `--diagnose` output, when the platform has one.
    ///
    /// Kept out of [`Backend::notes`] on purpose: notes also feed the About
    /// box, where a paragraph about running from a terminal is nonsense.
    fn diagnostic_caveat(&self) -> Option<&'static str> {
        None
    }

    /// Platform notes worth showing the user in `--diagnose`.
    ///
    /// Where a backend depends on something outside its control — a macOS
    /// permission, a hotkey another app may own — this is where it says so.
    fn notes(&self) -> Vec<String> {
        Vec::new()
    }

    /// Install the tray icon and the global hotkey, then pump messages.
    ///
    /// `handler` is called on the loop thread, never re-entrantly from inside
    /// a window procedure, so it is free to open its own nested loops.
    fn run_event_loop(&self, config: &Config, handler: &mut dyn FnMut(Event) -> Flow)
        -> Result<()>;

    /// `run_event_loop`, plus a way to capture while one of LiteCap's own
    /// modal windows is up.
    ///
    /// A modal window -- Settings, About, an alert, the save panel -- runs a
    /// loop of its own, and `handler` is not called until it closes, so the
    /// capture shortcut would do nothing for as long as one is open. Where
    /// the backend supports it, `capture` is run in place instead, inside the
    /// modal loop, and the window stays where it is: often it is the very
    /// thing being captured. It runs the whole capture flow and is never
    /// called re-entrantly. The default ignores it.
    fn run_event_loop_with_modal_capture(
        &self,
        config: &Config,
        handler: &mut dyn FnMut(Event) -> Flow,
        capture: &dyn Fn(),
    ) -> Result<()> {
        let _ = capture;
        self.run_event_loop(config, handler)
    }
}

/// The backend for the platform this binary was built for.
/// Where the pinned windows currently are, in desktop units.
///
/// Diagnostics: `--diagnose` reports them, and it is the only way to check a
/// pin's geometry from outside the process that owns it. Empty on a platform
/// with no pinning, and empty when nothing is pinned.
pub fn pinned_rects() -> Vec<Rect> {
    #[cfg(windows)]
    {
        windows::pinned_rects()
    }
    #[cfg(target_os = "macos")]
    {
        macos::pinned_rects()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Vec::new()
    }
}

pub fn backend() -> Box<dyn Backend> {
    #[cfg(windows)]
    {
        Box::new(windows::WindowsBackend::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacBackend::new())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Box::new(unsupported::UnsupportedBackend)
    }
}

/// A broken-down local date and time.
///
/// LiteCap needs a clock for exactly one thing — a readable default file name for
/// "Save as" — so it carries six integers instead of a date-time dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WallClock {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl WallClock {
    /// Break down a UTC timestamp. Used by backends without a local clock.
    pub fn from_unix_utc(seconds_since_epoch: u64) -> Self {
        let (year, month, day, hour, minute, second) = civil_from_unix(seconds_since_epoch);
        Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        }
    }

    /// A default file name for "Save as", e.g. `LiteCap 2026-09-08 14-05-33.png`.
    ///
    /// Sorts chronologically and contains no character Windows forbids in a
    /// file name — which rules out the obvious `HH:MM:SS`.
    pub fn suggested_file_name(&self) -> String {
        format!(
            "LiteCap {:04}-{:02}-{:02} {:02}-{:02}-{:02}.png",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// Days-from-civil algorithm (Howard Hinnant), UTC.
/// Everything that happens to a capture between composing it and handing it
/// over, in one place so both platforms cannot disagree about it.
///
/// A backdrop that fails to build is not worth losing the capture over -- the
/// only ways it can fail are a zero-size or absurdly large image -- so the
/// plain crop goes out instead.
pub(crate) fn finish_export(image: Bgra8, beautify: bool) -> Bgra8 {
    if !beautify {
        return image;
    }
    match litecap_core::beautify::apply(&image) {
        Ok(done) => done,
        Err(_) => image,
    }
}

fn civil_from_unix(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_is_sortable_and_valid_on_windows() {
        // 2026-09-08T12:34:56Z
        let name = WallClock::from_unix_utc(1_788_870_896).suggested_file_name();
        assert_eq!(name, "LiteCap 2026-09-08 12-34-56.png");
        // Windows forbids these in file names; a colon from a naive time
        // format would be the easy mistake here.
        assert!(!name.contains([':', '/', '\\', '*', '?', '"', '<', '>', '|']));
    }

    #[test]
    fn epoch_and_leap_day_are_handled() {
        assert_eq!(
            WallClock::from_unix_utc(0).suggested_file_name(),
            "LiteCap 1970-01-01 00-00-00.png"
        );
        assert_eq!(
            WallClock::from_unix_utc(1_709_164_800).suggested_file_name(),
            "LiteCap 2024-02-29 00-00-00.png"
        );
    }

    #[test]
    fn cancelled_outcome_writes_nothing() {
        let o = OverlayOutcome::cancelled();
        assert!(o.region.is_none());
        assert!(!o.save_requested);
        assert!(o.image.is_none());
    }
}
