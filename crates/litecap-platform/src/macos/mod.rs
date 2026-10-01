//! The macOS backend.
//!
//! Layout mirrors the seams in the product brief: `capture`, `overlay`,
//! `clipboard`, `save` (storage), `hotkey`, and the menu bar item in
//! `statusitem`. Nothing here reaches for a launch agent or a preference
//! domain.
//!
//! Two things this comment used to rule out are now here, both of them off
//! until the user asks: the network (`update`, `sendpanel`) and a login item
//! (`loginitem`). Neither is a default. A stale principle is worse than an
//! honest one -- see `docs/RELEASING.md` on not claiming LiteCap never
//! connects to the internet.
//!
//! Threading model: everything runs on the main thread, and nothing runs from
//! inside an AppKit callback. Menu actions and the Carbon hotkey handler only
//! *queue* an [`Event`]; the loop below drains the queue between events, so a
//! handler is free to open the overlay's own modal loop without nesting inside
//! a menu tracking session.

mod airdrop;
mod capture;
mod cg;
mod clipboard;
mod coords;
mod hotkey;
mod loginitem;
mod monitors;
mod overlay;
mod permission;
mod pin;
mod render;
mod save;
mod sendpanel;
mod settings;
#[cfg(feature = "shots")]
pub mod shots;
mod statusitem;
mod textinput;
mod toast;
mod update;
mod windowlist;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSApplication,
    NSApplicationActivationOptions, NSApplicationActivationPolicy, NSApplicationDelegate, NSEvent,
    NSEventMask,
    NSEventModifierFlags, NSEventType, NSLinkAttributeName, NSModalResponse, NSRunningApplication, NSTextField,
    NSWorkspace,
};
use objc2_core_foundation::CGPoint;
use objc2_foundation::{
    NSBundle, NSDate, NSDefaultRunLoopMode, NSLocale, NSMutableAttributedString, NSObject,
    NSObjectProtocol, NSRange, NSString, NSTimeZone, NSURL,
};

use litecap_core::frame::Frame;
use litecap_core::geom::{Rect, VirtualDesktop};
use litecap_core::image::Bgra8;
use litecap_core::{i18n, Config, Hotkey, APP_NAME};

use crate::{Backend, Event, Flow, OverlayOutcome, PlatformError, Result, WallClock};

/// Bring LiteCap to the front.
///
/// `-[NSApplication activate]` arrived in macOS 14. On 13 there is only
/// `activateIgnoringOtherApps:`, which is what the newer call does anyway at
/// every site LiteCap uses it: each one runs in direct response to the user
/// pressing the hotkey or picking a menu item, which is precisely the case
/// where taking the front is correct rather than rude.
///
/// Asked of the runtime rather than of the OS version, as in `capture.rs` and
/// `overlay.rs` -- what matters is whether the selector is there.
pub(crate) fn activate_app(app: &NSApplication) {
    if app.class().responds_to(sel!(activate)) {
        app.activate();
    } else {
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}

/// Show an alert and wait for the answer.
///
/// Built in a pool of its own, because the handlers that ask for alerts run
/// outside the tray loop's pool (see `pump`) and everything AppKit
/// autoreleases while the alert is put together would otherwise live
/// forever. `runModal` itself stays outside: it is a nested event loop, and
/// a pool spanning one is the nesting that segfaults.
fn run_alert(mtm: MainThreadMarker, build: impl FnOnce(&NSAlert)) -> NSModalResponse {
    let alert = objc2::rc::autoreleasepool(|_| {
        activate_app(&NSApplication::sharedApplication(mtm));
        let alert = NSAlert::new(mtm);
        build(&alert);
        alert
    });
    alert.runModal()
}

define_class!(
    /// Answers the one delegate message LiteCap needs.
    ///
    /// The app is an accessory with no windows of its own, so AppKit has
    /// nothing to restore when the user opens it again. Without this, opening
    /// LiteCap while it is already running does visibly nothing -- which is
    /// fine when the menu bar icon is there to click, and a dead end when the
    /// user has hidden it.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LiteCapAppDelegate"]
    struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
            push_event(Event::OpenSettings);
            true
        }
    }
);

thread_local! {
    /// The app's capture flow, for the shortcut pressed while a modal window
    /// is up. Set only for as long as `run_event_loop_with_modal_capture`
    /// runs, which is the only time the hotkey handler can fire.
    static MODAL_CAPTURE: Cell<Option<*const (dyn Fn() + 'static)>> = const { Cell::new(None) };
    /// Held for the life of the process: AppKit keeps only a weak reference
    /// to the delegate, and a dropped one is a silent no-op later.
    static DELEGATE: RefCell<Option<Retained<AppDelegate>>> = const { RefCell::new(None) };
    /// Events recorded by AppKit and Carbon callbacks, drained by the loop.
    static PENDING: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    /// Whether this process actually got the global hotkey.
    ///
    /// Reported in the About box, because "the shortcut does nothing" and
    /// "another app owns the shortcut" look identical from outside and there
    /// is no other way for a user to tell them apart.
    static HOTKEY_HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// True while the overlay owns the screen; hotkey presses are ignored then.
    static OVERLAY_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether a permission failure has already been explained in this run.
    ///
    /// The first one is special: it is the one that coincides with macOS's own
    /// permission prompt. See `report_error`.
    static PERMISSION_EXPLAINED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The live hotkey claim. Dropping it hands the combination back.
    static HOTKEY: RefCell<Option<hotkey::HotkeyRegistration>> = const { RefCell::new(None) };
}

/// Claim `combination` for capture, replacing whatever was claimed before.
///
/// Returns false when the system refused — almost always because another app
/// owns it. The old registration is dropped first either way, so a refusal
/// leaves the app with no hotkey rather than a stale one.
fn install_hotkey(combination: Hotkey) -> bool {
    release_hotkey();
    let registration = hotkey::HotkeyRegistration::register(combination, || {
        if OVERLAY_ACTIVE.with(|f| f.get()) {
            // The way out when the overlay has stopped answering. It is
            // dispatched from the run loop rather than from the overlay's own
            // event loop, which is what makes it work in the one case that
            // needs it -- and pressing capture again during a capture the
            // user has changed their mind about should cancel it anyway.
            overlay::force_dismiss();
            return;
        }
        if capture_in_modal() {
            return;
        }
        push_event(Event::Capture);
    });
    let held = registration.is_some();
    HOTKEY.with(|h| *h.borrow_mut() = registration);
    HOTKEY_HELD.with(|h| h.set(held));
    held
}

/// Give the combination back to the system.
/// Run a capture in place if one of LiteCap's modal windows is up. Returns
/// whether it did.
///
/// The modal loop would otherwise hold the queued capture until the window
/// closed. Run from inside it instead, the overlay comes up over the window
/// -- which `worksWhenModal` lets it take keys and clicks through -- and
/// afterwards the window gets the keyboard back and its loop carries on.
fn capture_in_modal() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(modal) = objc2::rc::autoreleasepool(|_| app.modalWindow()) else {
        return false;
    };
    let Some(capture) = MODAL_CAPTURE.with(|c| c.get()) else {
        return false;
    };
    // SAFETY: see `run_event_loop_with_modal_capture`.
    unsafe { (*capture)() };
    objc2::rc::autoreleasepool(|_| {
        activate_app(&app);
        modal.makeKeyAndOrderFront(None);
    });
    true
}

fn release_hotkey() {
    HOTKEY.with(|h| h.borrow_mut().take());
    HOTKEY_HELD.with(|h| h.set(false));
}

pub(crate) struct MacBackend;

impl MacBackend {
    pub(crate) fn new() -> Self {
        Self
    }
}

pub(crate) fn push_event(event: Event) {
    PENDING.with(|q| q.borrow_mut().push_back(event));
    wake_event_loop();
}

/// Nudge an event loop that is asleep waiting for the next event.
///
/// The queue is drained after `nextEventMatchingMask` returns, and that call
/// blocks until an `NSEvent` arrives. A menu click is itself an event, so the
/// loop wakes on its own — but the Carbon hotkey handler is a run-loop
/// callback that produces no event at all, so without this its capture would
/// sit in the queue until something unrelated happened to wake the loop. That
/// is exactly what "the menu works but the shortcut does nothing" looks like.
fn wake_event_loop() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let nudge = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        NSEventType::ApplicationDefined,
        CGPoint::new(0.0, 0.0),
        NSEventModifierFlags::empty(),
        0.0,
        0,
        None,
        0,
        0,
        0,
    );
    if let Some(nudge) = nudge {
        NSApplication::sharedApplication(mtm).postEvent_atStart(&nudge, true);
    }
}

/// Open System Settings at the Screen Recording pane.
fn open_screen_recording_settings() {
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(permission::SETTINGS_URL)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

/// Quit and come back.
///
/// macOS decides at launch whether a process may record the screen, so this is
/// the only way a copy that started before the permission was granted can
/// recover. The new instance is started by a detached shell after a moment,
/// because the single-instance check would otherwise see this process still
/// winding down and the new one would exit immediately.
fn relaunch() {
    let path = NSBundle::mainBundle().bundlePath().to_string();
    let quoted = path.replace('\'', "'\\''");
    let _ = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("sleep 1; /usr/bin/open -n '{quoted}'"))
        .spawn();
    push_event(Event::Quit);
}

fn main_thread() -> Result<MainThreadMarker> {
    MainThreadMarker::new().ok_or(PlatformError::Os {
        what: "LiteCap must run on the main thread",
        code: 0,
    })
}

/// Where the pinned windows are. See [`crate::pinned_rects`].
pub(crate) fn pinned_rects() -> Vec<Rect> {
    pin::rects()
}

/// The local wall clock, without a date-time dependency: the shared UTC
/// breakdown, shifted by the zone offset macOS reports.
///
/// A free function because a pinned window needs it too, and a pin has no
/// backend to ask -- it outlives the call that made it.
pub(crate) fn wall_clock() -> WallClock {
    let utc = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let offset = NSTimeZone::localTimeZone().secondsFromGMT() as i64;
    WallClock::from_unix_utc((utc + offset).max(0) as u64)
}

impl Backend for MacBackend {
    fn name(&self) -> &'static str {
        "macos-screencapturekit"
    }

    fn prepare(&self) -> Result<()> {
        let mtm = main_thread()?;
        let app = NSApplication::sharedApplication(mtm);
        // Accessory: a menu bar item, no Dock tile, no app menu. Set before
        // anything is shown, or the Dock icon flashes on launch.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        Ok(())
    }

    fn claim_single_instance(&self) -> Result<bool> {
        // No lock file and no port: ask the system whether another copy of
        // this bundle is already running. Nothing to clean up afterwards, and
        // a crash cannot leave a stale claim.
        objc2::rc::autoreleasepool(|_| {
            let Some(bundle_id) = NSBundle::mainBundle().bundleIdentifier() else {
                // Running as a bare executable, which has no identity to compare.
                return Ok(true);
            };
            let others = NSRunningApplication::runningApplicationsWithBundleIdentifier(&bundle_id);
            Ok(others.len() <= 1)
        })
    }

    fn monitors(&self) -> Result<VirtualDesktop> {
        let mtm = main_thread()?;
        objc2::rc::autoreleasepool(|_| monitors::enumerate(mtm))
    }

    fn capture_desktop(&self, desktop: &VirtualDesktop) -> Result<Frame> {
        capture::capture_desktop(main_thread()?, desktop)
    }

    fn select_region(
        &self,
        frame: Frame,
        desktop: &VirtualDesktop,
        config: &Config,
        save_mode: bool,
    ) -> Result<OverlayOutcome> {
        let mtm = main_thread()?;
        objc2::rc::autoreleasepool(|_| toast::dismiss());
        // Noted before the overlay takes the front, so it can be given back.
        // A capture that ends with LiteCap still frontmost leaves an app with
        // no windows owning the keyboard: every keystroke the user types next
        // goes nowhere and AppKit beeps at them, which is how the overlay
        // failing to leave the screen turned into a machine that looked dead.
        let previous =
            objc2::rc::autoreleasepool(|_| NSWorkspace::sharedWorkspace().frontmostApplication());
        OVERLAY_ACTIVE.with(|f| f.set(true));
        let result = overlay::select_region(mtm, frame, desktop, config, save_mode);
        OVERLAY_ACTIVE.with(|f| f.set(false));
        // Except when a panel of ours is about to open: those need the front.
        let keeps_front = result
            .as_ref()
            .is_ok_and(|o| o.save_requested || o.deliver_requested);
        if !keeps_front {
            if let Some(previous) = previous {
                if previous.processIdentifier() != std::process::id() as i32 {
                    objc2::rc::autoreleasepool(|_| {
                        #[allow(deprecated)]
                        previous.activateWithOptions(NSApplicationActivationOptions::empty());
                    });
                }
            }
        }
        // A hotkey press that arrived while the overlay was up would start a
        // second capture the moment this one ended; drop those.
        PENDING.with(|q| {
            q.borrow_mut()
                .retain(|e| !matches!(e, Event::Capture | Event::CaptureAndSave))
        });
        result
    }

    fn note_update(&self, version: Option<&str>) {
        objc2::rc::autoreleasepool(|_| statusitem::set_update_available(version));
    }

    fn copy_image(&self, image: &Bgra8) -> Result<()> {
        clipboard::copy_image(image)
    }

    fn pin_image(&self, image: Bgra8, at: Rect) -> Result<()> {
        let mtm = main_thread()?;
        objc2::rc::autoreleasepool(|_| pin::show(mtm, image, at))
    }

    fn ask_save_path(&self, suggested_file_name: &str) -> Result<Option<PathBuf>> {
        save::ask_save_path(main_thread()?, suggested_file_name)
    }

    fn confirm(&self, text: &str, near: Option<Rect>) -> Result<()> {
        let mtm = main_thread()?;
        objc2::rc::autoreleasepool(|_| {
            let desktop = monitors::enumerate(mtm)?;
            toast::show(mtm, text, near, &desktop)
        })
    }

    fn message_box(&self, title: &str, text: &str) -> Result<()> {
        let mtm = main_thread()?;
        run_alert(mtm, |alert| {
            alert.setMessageText(&NSString::from_str(title));
            alert.setInformativeText(&NSString::from_str(text));
        });
        Ok(())
    }

    fn show_about(&self, text: &str, url: &str) -> Result<()> {
        let mtm = main_thread()?;
        run_alert(mtm, |alert| {
            alert.setMessageText(&NSString::from_str(APP_NAME));
            alert.setInformativeText(&NSString::from_str(text));

            // An alert's own text is plain, so the link goes in an accessory
            // view underneath it: a label whose whole string carries a link
            // attribute. Selectable and allowed to keep its attributes, or
            // AppKit renders it as ordinary text and swallows the click.
            let attributed = NSMutableAttributedString::from_nsstring(&NSString::from_str(url));
            let range = NSRange::new(0, attributed.length());
            if let Some(link) = NSURL::URLWithString(&NSString::from_str(url)) {
                unsafe {
                    attributed.addAttribute_value_range(NSLinkAttributeName, &link, range);
                }
            }
            let label = NSTextField::labelWithAttributedString(&attributed, mtm);
            label.setSelectable(true);
            label.setAllowsEditingTextAttributes(true);
            label.sizeToFit();
            alert.setAccessoryView(Some(&label));
        });
        Ok(())
    }

    fn report_error(&self, error: &PlatformError) -> Result<()> {
        let Ok(mtm) = main_thread() else {
            return Ok(());
        };
        // A plain message is right for everything except the one failure the
        // user cannot act on from a dialog with only an OK button.
        let PlatformError::PermissionDenied { guidance, .. } = error else {
            return self.message_box(APP_NAME, &error.localized());
        };

        let strings = i18n::current();

        // The first permission failure of a run is the one that happens while
        // macOS is putting up its *own* prompt — ScreenCaptureKit raises it on
        // the first capture that needs it, and fails that capture immediately.
        // A modal of ours at that moment lands on top of the system's and
        // hides the thing the user actually has to answer: two dialogs asking
        // for the same permission, one of them covering the other.
        //
        // So the first one is a toast. It cannot obscure anything, it does not
        // take focus, and it still says that something went wrong rather than
        // leaving the hotkey looking dead. By the time the user tries again,
        // the system prompt has been answered and the full dialog — with
        // Relaunch, which is usually the right answer — is what they need.
        if !PERMISSION_EXPLAINED.replace(true) {
            objc2::rc::autoreleasepool(|_| {
                if let Ok(desktop) = monitors::enumerate(mtm) {
                    let _ = toast::show(mtm, strings.permission_title, None, &desktop);
                }
            });
            return Ok(());
        }

        let response = run_alert(mtm, |alert| {
            alert.setMessageText(&NSString::from_str(strings.permission_title));
            alert.setInformativeText(&NSString::from_str(guidance));
            alert.addButtonWithTitle(&NSString::from_str(strings.button_relaunch));
            alert.addButtonWithTitle(&NSString::from_str(strings.button_open_settings));
            alert.addButtonWithTitle(&NSString::from_str(strings.button_later));
        });
        match response {
            r if r == NSAlertFirstButtonReturn => relaunch(),
            r if r == NSAlertSecondButtonReturn => open_screen_recording_settings(),
            // Nothing for "Later": the point of the button is that LiteCap stops
            // talking about it.
            _ => {}
        }
        Ok(())
    }

    fn now(&self) -> WallClock {
        objc2::rc::autoreleasepool(|_| wall_clock())
    }

    fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        update::fetch(url)
    }

    fn install_update(&self, image: &[u8], _version: &str) -> Result<()> {
        objc2::rc::autoreleasepool(|_| update::install(image))
    }

    fn ask(&self, title: &str, text: &str, confirm: &str, cancel: &str) -> Result<bool> {
        let Ok(mtm) = main_thread() else {
            return Ok(false);
        };
        let response = run_alert(mtm, |alert| {
            alert.setMessageText(&NSString::from_str(title));
            alert.setInformativeText(&NSString::from_str(text));
            alert.addButtonWithTitle(&NSString::from_str(confirm));
            alert.addButtonWithTitle(&NSString::from_str(cancel));
        });
        Ok(response == NSAlertFirstButtonReturn)
    }

    fn preferred_languages(&self) -> Vec<String> {
        objc2::rc::autoreleasepool(|_| preferred_language_tags())
    }

    fn diagnostic_caveat(&self) -> Option<&'static str> {
        // Learned the hard way: macOS attributes a permission to the
        // *responsible* process, which for a binary started from a shell is
        // the terminal rather than LiteCap. Read from a terminal, the line
        // below can say "granted" while the app launched from Finder has
        // nothing.
        Some(
            "NOTE: run from a terminal, the permission below may be the terminal's, \
             not LiteCap's. macOS attributes it to the responsible process. The capture \
             test at the end is the honest check.",
        )
    }

    fn notes(&self) -> Vec<String> {
        vec![
            match permission::check() {
                permission::Access::Granted => "Screen Recording: granted".to_string(),
                permission::Access::Denied => {
                    "Screen Recording: NOT granted - capture will fail".to_string()
                }
            },
            if HOTKEY_HELD.with(|h| h.get()) {
                "Capture hotkey: registered".to_string()
            } else {
                // Deliberately not phrased as "free": two processes can each
                // register the same combination, so a successful test here
                // proves nothing about who receives it.
                "Capture hotkey: NOT registered by this process".to_string()
            },
            {
                // Worth reporting because it is the one thing that silently
                // does nothing when the window server declines to answer.
                let count = windowlist::onscreen(&overlay::overlay_window_numbers()).len();
                format!("Windows offered for snapping: {count}")
            },
            match loginitem::state() {
                loginitem::State::Enabled => "Start at login: yes".to_string(),
                loginitem::State::Disabled => "Start at login: no".to_string(),
                // Worth its own wording: the app believes it is registered and
                // will still not start, which from the user's side looks
                // exactly like the setting having been ignored.
                loginitem::State::NeedsApproval => "Start at login: registered, but \
                     switched off in System Settings > General > Login Items"
                    .to_string(),
                loginitem::State::Unavailable => {
                    "Start at login: unavailable (running as a bare executable)".to_string()
                }
            },
            match NSBundle::mainBundle().bundleIdentifier() {
                Some(id) => format!("Bundle identifier: {id}"),
                // Without a bundle there is no identity for macOS to attach
                // the permission to, so it can never be granted.
                None => "Bundle identifier: none (running as a bare executable, \
                         which macOS cannot grant Screen Recording to)"
                    .to_string(),
            },
        ]
    }

    fn deliver(&self, png: &[u8], file_name: &str) -> Result<()> {
        let mtm = main_thread()?;
        sendpanel::show(mtm, png, file_name)
    }

    fn show_settings(&self, current: &Config) -> Result<Option<Config>> {
        let mtm = main_thread()?;
        // The shortcut stays live while the window is open, so the window can
        // be captured; it is let go only while a new one is being recorded
        // (see `settings`).
        let changed = settings::show(mtm, current);

        let applied = changed.as_ref().unwrap_or(current);
        // Pools around everything here but the alert, which is modal.
        if !objc2::rc::autoreleasepool(|_| install_hotkey(applied.capture_hotkey)) {
            let text = i18n::fill(
                i18n::current().error_hotkey_taken,
                &[&applied.capture_hotkey.label()],
            );
            self.message_box(APP_NAME, &text)?;
        }
        // The menu carries the shortcut and is written in the chosen
        // language, so both changes have to reach it.
        objc2::rc::autoreleasepool(|_| {
            statusitem::relabel(mtm, applied);
            statusitem::set_visible(applied.show_tray_icon);
        });
        Ok(changed)
    }

    fn run_event_loop_with_modal_capture(
        &self,
        config: &Config,
        handler: &mut dyn FnMut(Event) -> Flow,
        capture: &dyn Fn(),
    ) -> Result<()> {
        // Cleared on the way out however the loop ends, panics included, so
        // the pointer never outlives the closure it points at.
        struct Clear;
        impl Drop for Clear {
            fn drop(&mut self) {
                MODAL_CAPTURE.with(|c| c.set(None));
            }
        }
        let _clear = Clear;
        // SAFETY: only the lifetime is erased. The pointer is read solely by
        // the hotkey handler, which runs on this thread inside the loop
        // below, and `Clear` removes it before `capture` can go away.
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
        let mtm = main_thread()?;
        let app = NSApplication::sharedApplication(mtm);
        // Initialise AppKit without handing it the run loop: LiteCap drives the
        // loop itself so it can drain its own queue between events.
        app.finishLaunching();

        // Launching an app that is already running does not start a second
        // process on macOS -- the system activates this one and sends
        // `applicationShouldHandleReopen:`. That is the only route back to
        // Settings once the menu bar icon is hidden, so it must be answered.
        let delegate: Retained<AppDelegate> =
            unsafe { objc2::msg_send![AppDelegate::alloc(mtm), init] };
        app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        DELEGATE.with(|d| *d.borrow_mut() = Some(delegate));

        objc2::rc::autoreleasepool(|_| -> Result<()> {
            statusitem::install(mtm, config)?;
            statusitem::set_visible(config.show_tray_icon);
            Ok(())
        })?;

        // The registration lives in a thread-local rather than a local
        // binding so settings can drop and replace it while the loop runs.
        if !install_hotkey(config.capture_hotkey) {
            let text = i18n::fill(
                i18n::current().error_hotkey_taken,
                &[&config.capture_hotkey.label()],
            );
            self.message_box(APP_NAME, &text)?;
        }

        // No permission request here. Asking at launch turns into a prompt on
        // every launch whenever the grant does not stick, and it tells the
        // user nothing they can act on at that moment. ScreenCaptureKit
        // raises the system prompt by itself the first time a capture needs
        // it, and the dialog on failure offers the remedies.

        // Say where LiteCap went, once.
        //
        // A menu bar app that has just been installed is invisible to someone
        // who has never used one: no Dock tile, no app switcher entry, and no
        // Launchpad entry -- on macOS 26 there is no Launchpad at all. The
        // moment it starts is the only moment to say so, and a hotkey nobody
        // knows about is the same as no hotkey.
        //
        // "First run" is read off the absence of Screen Recording rather than
        // a marker of our own: no copy that has ever taken a screenshot can
        // lack it, and LiteCap writes nothing to disk until a setting is
        // changed. A file just to remember this would be the first exception
        // to that, for a message the user has by then already seen.
        //
        // It is not the system's own permission prompt -- that one appears on
        // the first *capture*, and permission.rs explains at length why
        // nothing may compete with it. This fires before any of that.
        if objc2::rc::autoreleasepool(|_| permission::check()) == permission::Access::Denied {
            objc2::rc::autoreleasepool(|_| {
                if let Ok(desktop) = monitors::enumerate(mtm) {
                    let text = i18n::fill(
                        i18n::current().first_run_hint,
                        &[&config.capture_hotkey.label()],
                    );
                    // Anchored under the right end of the menu bar, where the icon
                    // is, so the toast points at what it is talking about rather
                    // than sitting in the middle of the screen.
                    let anchor = desktop.primary().map(|m| {
                        let bar = m.bounds;
                        Rect::new(bar.right() - 260, bar.y, 240, 24)
                    });
                    let _ = toast::show(mtm, &text, anchor, &desktop);
                }
            });
        }

        let result = pump(&app, handler);

        toast::dismiss();
        statusitem::remove();
        release_hotkey();
        result
    }
}

fn pump(app: &NSApplication, handler: &mut dyn FnMut(Event) -> Flow) -> Result<()> {
    // Held here rather than in a thread-local: it belongs to this loop, it
    // dies with it, and nothing else has any business moving it.
    let mut schedule = litecap_core::update::Schedule::new(std::time::Instant::now());
    loop {
        // One autorelease pool per event, around the *dispatch only*.
        //
        // `-[NSApplication run]` wraps each turn of its loop in a pool, and
        // LiteCap drives the loop itself, so it inherits the job: without this
        // every autoreleased object AppKit hands back lives until the process
        // exits, which for a menu bar app means hundreds of megabytes.
        //
        // The handler is deliberately outside it. Wrapping the handler too is
        // the obvious thing to write, and it segfaults in
        // `objc_autoreleasePoolPop`: a capture opens the overlay, which runs a
        // nested event loop of its own, and pools that are entered and left
        // across that re-entry stop nesting in the strict order the runtime
        // requires. Dispatch is not re-entrant; handlers are.
        objc2::rc::autoreleasepool(|_| {
            // Wake up when the confirmation is due to disappear, otherwise
            // sleep until something happens. An idle LiteCap does not poll.
            // Whichever comes first: retiring the confirmation, or asking the
            // feed. An idle LiteCap still does not poll -- it sleeps until it
            // has a reason to wake, and now it has two.
            let next = match (toast::deadline(), Some(schedule.next())) {
                (Some(toast), Some(check)) => Some(toast.min(check)),
                (toast, check) => toast.or(check),
            };
            let until = match next {
                Some(at) => {
                    let seconds = at
                        .saturating_duration_since(std::time::Instant::now())
                        .as_secs_f64();
                    NSDate::dateWithTimeIntervalSinceNow(seconds)
                }
                None => NSDate::distantFuture(),
            };

            let event = unsafe {
                app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&until),
                    NSDefaultRunLoopMode,
                    true,
                )
            };
            if let Some(event) = event {
                // The wake-up nudges are ours and mean nothing to AppKit.
                if event.r#type() != NSEventType::ApplicationDefined {
                    app.sendEvent(&event);
                }
            }
            toast::tick();
        });

        // Queued rather than run here: the check blocks for as long as the
        // network takes, and everything in this file that blocks runs from the
        // handler loop below instead of from inside a pool that AppKit may
        // have opened. The overlay's own loop is not this one, so a capture in
        // progress is left alone -- the event waits for it to end.
        let now = std::time::Instant::now();
        if schedule.due(now) && !OVERLAY_ACTIVE.with(|f| f.get()) {
            schedule.checked(now);
            push_event(Event::UpdateCheckDue);
        }

        // Handlers run here, outside any AppKit callback and outside the pool
        // above, because a capture re-enters this whole machinery.
        while let Some(event) = PENDING.with(|q| q.borrow_mut().pop_front()) {
            if handler(event) == Flow::Quit {
                return Ok(());
            }
        }
    }
}

/// The system's ordered preferred UI languages, as BCP 47 tags.
///
/// A free function as well as a trait method: the settings window needs it
/// to resolve "follow the system" the moment it is chosen, and it has no
/// backend to ask.
pub(crate) fn preferred_language_tags() -> Vec<String> {
        NSLocale::preferredLanguages()
            .iter()
            .map(|tag| tag.to_string())
            .collect()
}
