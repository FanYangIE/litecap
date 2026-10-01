//! The settings window.
//!
//! Small on purpose: five things, applied as they are changed, and a Done
//! button. LiteCap has no preferences it needs to explain, and a settings panel
//! that has to be explained is a sign the product grew something it should not
//! have.
//!
//! The interesting part is the hotkey recorder. A shortcut cannot be typed
//! into a text field — the whole point is to press the combination — so the
//! window intercepts key events while recording and turns the macOS key code
//! back into LiteCap's own [`Hotkey`].

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::runtime::{AnyObject, Bool, NSObject};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSButton, NSControl, NSControlStateValueOff,
    NSControlStateValueOn, NSEvent, NSEventModifierFlags, NSFont, NSLineBreakMode, NSPopUpButton,
    NSTextAlignment, NSTextField, NSView, NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSNotification, NSObjectProtocol, NSString};

use super::loginitem;
use litecap_core::hotkey::Hotkey;
use litecap_core::i18n::{self, Language};
use litecap_core::Config;

/// The Escape key's ADB code.
const KEY_ESCAPE: u32 = 53;

/// How much the overlay can be dimmed, as offered in the popup.
const DIM_CHOICES: [u8; 6] = [0, 25, 35, 45, 60, 75];

thread_local! {
    static STATE: RefCell<Option<SettingsState>> = const { RefCell::new(None) };
}

struct SettingsState {
    config: Config,
    /// Set while the window is swallowing keys to record a shortcut.
    recording: bool,
    /// Everything that carries text or a value: changing the language has to
    /// reach all of it, or the window ends up half translated.
    window: Retained<NSWindow>,
    row_labels: Vec<Retained<NSTextField>>,
    hotkey_button: Retained<NSButton>,
    status: Retained<NSTextField>,
    language_popup: Retained<NSPopUpButton>,
    dim_popup: Retained<NSPopUpButton>,
    confirmation: Retained<NSButton>,
    transfer: Retained<NSButton>,
    launch: Retained<NSButton>,
    tray: Retained<NSButton>,
    updates: Retained<NSButton>,
    done: Retained<NSButton>,
}

define_class!(
    /// A window that can take over the keyboard while recording a shortcut.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapSettingsWindow"]
    struct SettingsWindow;

    impl SettingsWindow {
        /// Ordinary keys, once the window is key and nothing else wants them.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if record(event) {
                return;
            }
            if event.keyCode() as u32 == KEY_ESCAPE {
                // Not recording, so Escape means "I am done here".
                stop_modal();
                return;
            }
            unsafe { msg_send![super(self), keyDown: event] }
        }

        /// Anything with Command in it arrives here first, before the menu.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> Bool {
            if record(event) {
                return Bool::YES;
            }
            unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapSettingsTarget"]
    struct SettingsTarget;

    unsafe impl NSObjectProtocol for SettingsTarget {}

    /// Closing the window with the title bar button has to end the modal
    /// session as well, or the app would keep running a loop with nothing in
    /// it and the menu bar would stop responding.
    unsafe impl NSWindowDelegate for SettingsTarget {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            // Only while the session is live: `show` tears the state down
            // before it closes the window itself.
            if STATE.with(|slot| slot.borrow().is_some()) {
                stop_modal();
            }
        }
    }

    impl SettingsTarget {
        #[unsafe(method(snapRecord:))]
        fn start_recording(&self, _sender: Option<&AnyObject>) {
            // Let go of the shortcut only while recording: otherwise pressing
            // the current combination to record it again would start a
            // capture, and the availability check would find it taken -- by
            // LiteCap.
            super::release_hotkey();
            with_state(|state| {
                state.recording = true;
                let strings = i18n::current();
                state
                    .hotkey_button
                    .setTitle(&NSString::from_str(strings.settings_recording));
                state.status.setStringValue(&NSString::from_str(""));
            });
            // Take focus off the button so the next keystroke — Space or
            // Return included — reaches the window instead of pressing it.
            if let Some(mtm) = MainThreadMarker::new() {
                if let Some(window) = NSApplication::sharedApplication(mtm).keyWindow() {
                    window.makeFirstResponder(None);
                }
            }
        }

        #[unsafe(method(snapLanguage:))]
        fn language_changed(&self, _sender: Option<&AnyObject>) {
            let language = with_state(|state| {
                let index = state.language_popup.indexOfSelectedItem().max(0) as usize;
                if index == 0 {
                    // Back to following the system, which means resolving what
                    // the system currently asks for so the window can relabel.
                    state.config.language = None;
                    let tags = super::preferred_language_tags();
                    let refs: Vec<&str> = tags.iter().map(String::as_str).collect();
                    return Some(Language::preferred(&refs));
                }
                let language = Language::ALL.get(index - 1).copied();
                if let Some(language) = language {
                    state.config.language = Some(language);
                }
                language
            });
            // Applied at once, so the window relabels itself in the language
            // that was just chosen — which is also the proof it worked.
            if let Some(language) = language {
                i18n::use_language(language);
                relabel();
            }
        }

        #[unsafe(method(snapDim:))]
        fn dim_changed(&self, _sender: Option<&AnyObject>) {
            with_state(|state| {
                let index = state.dim_popup.indexOfSelectedItem().max(0) as usize;
                state.config.overlay_dim_percent =
                    DIM_CHOICES.get(index).copied().unwrap_or(45);
            });
        }

        #[unsafe(method(snapConfirmation:))]
        fn confirmation_changed(&self, _sender: Option<&AnyObject>) {
            with_state(|state| {
                state.config.show_confirmation = state.confirmation.state() == NSControlStateValueOn;
            });
        }

        #[unsafe(method(snapTransfer:))]
        fn transfer_changed(&self, _sender: Option<&AnyObject>) {
            with_state(|state| {
                state.config.transfer_enabled = state.transfer.state() == NSControlStateValueOn;
            });
        }

        #[unsafe(method(snapLaunch:))]
        fn launch_changed(&self, _sender: Option<&AnyObject>) {
            with_state(|state| {
                let wanted = state.launch.state() == NSControlStateValueOn;
                let actual = loginitem::set(wanted);
                show_launch_state(state, actual);
            });
        }

        #[unsafe(method(snapUpdates:))]
        fn updates_changed(&self, _sender: Option<&AnyObject>) {
            with_state(|state| {
                state.config.check_for_updates =
                    state.updates.state() == NSControlStateValueOn;
            });
        }

        #[unsafe(method(snapTray:))]
        fn tray_changed(&self, _sender: Option<&AnyObject>) {
            with_state(|state| {
                let shown = state.tray.state() == NSControlStateValueOn;
                state.config.show_tray_icon = shown;
                // Hiding it removes the only visible way in, so say what is
                // left before the window is closed on it.
                let text = if shown {
                    String::new()
                } else {
                    litecap_core::i18n::fill(
                        litecap_core::i18n::current().settings_tray_warning,
                        &[&state.config.capture_hotkey.label()],
                    )
                };
                state.status.setStringValue(&NSString::from_str(&text));
            });
        }

        #[unsafe(method(snapDone:))]
        fn done(&self, _sender: Option<&AnyObject>) {
            stop_modal();
        }
    }
);

fn stop_modal() {
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).stopModal();
    }
}

fn with_state<T: Default>(f: impl FnOnce(&mut SettingsState) -> T) -> T {
    STATE.with(|slot| match slot.borrow_mut().as_mut() {
        Some(state) => f(state),
        None => T::default(),
    })
}

/// Turn a key event into a hotkey, while recording. Returns true if consumed.
fn record(event: &NSEvent) -> bool {
    if !with_state(|state| state.recording) {
        return false;
    }

    let code = event.keyCode() as u32;
    let flags = event.modifierFlags();

    // Escape abandons the recording rather than becoming the shortcut.
    if code == KEY_ESCAPE && !flags.contains(NSEventModifierFlags::Command) {
        with_state(|state| state.recording = false);
        relabel();
        reclaim_hotkey();
        return true;
    }

    // A key LiteCap cannot register — a modifier pressed on its own, say. Keep
    // waiting rather than accepting something that will not work.
    let Some(candidate) = Hotkey::from_mac_event(code, flags.0 as u64) else {
        return true;
    };
    let strings = i18n::current();
    if !candidate.is_valid_global() {
        with_state(|state| {
            state
                .status
                .setStringValue(&NSString::from_str(&litecap_core::i18n::fill(
                    strings.settings_needs_modifier,
                    &[litecap_core::hotkey::MODIFIER_NAMES],
                )));
        });
        return true;
    }

    // Ask the system for it before promising it to the user: a combination
    // another app already owns would silently do nothing.
    match super::hotkey::HotkeyRegistration::register(candidate, || {}) {
        Some(probe) => drop(probe),
        None => {
            with_state(|state| {
                state
                    .status
                    .setStringValue(&NSString::from_str(strings.settings_hotkey_busy));
            });
            return true;
        }
    }

    with_state(|state| {
        state.config.capture_hotkey = candidate;
        state.recording = false;
        state.status.setStringValue(&NSString::from_str(""));
    });
    relabel();
    reclaim_hotkey();
    true
}

/// Take the shortcut back once recording is over, as the window now shows
/// it, so it captures again while the window stays open.
fn reclaim_hotkey() {
    let hotkey = STATE.with(|slot| slot.borrow().as_ref().map(|s| s.config.capture_hotkey));
    if let Some(hotkey) = hotkey {
        super::install_hotkey(hotkey);
    }
}

/// Margins, in points. The window is sized around its text rather than the
/// other way round: LiteCap's labels are translated into 19 languages, and a
/// fixed column would truncate half of them.
const MARGIN: f64 = 20.0;
const GAP: f64 = 14.0;
const ROW: f64 = 34.0;
const FIELD_HEIGHT: f64 = 26.0;
const MIN_FIELD_WIDTH: f64 = 220.0;

/// Measure every control and rebuild the window around them.
///
/// Called after each relabel, so switching the language re-sizes the window
/// instead of clipping the new text.
fn layout() {
    with_state(|state| {
        let natural = |control: &NSControl| {
            control.sizeToFit();
            control.frame().size
        };

        let mut label_width: f64 = 0.0;
        for label in &state.row_labels {
            label_width = label_width.max(natural(label).width);
        }
        let mut field_width = MIN_FIELD_WIDTH;
        for field in [
            &*state.hotkey_button as &NSControl,
            &state.language_popup,
            &state.dim_popup,
        ] {
            field_width = field_width.max(natural(field).width);
        }
        let confirmation = natural(&state.confirmation);
        let transfer = natural(&state.transfer);
        let launch = natural(&state.launch);
        let tray = natural(&state.tray);
        let updates = natural(&state.updates);
        let done = natural(&state.done);
        let done_width = done.width.max(90.0);

        let width = (MARGIN + label_width + GAP + field_width + MARGIN)
            .max(MARGIN * 2.0 + confirmation.width)
            .max(MARGIN * 2.0 + transfer.width)
            .max(MARGIN * 2.0 + launch.width)
            .max(MARGIN * 2.0 + tray.width)
            .max(MARGIN * 2.0 + updates.width)
            .max(MARGIN * 2.0 + done_width)
            .ceil();

        // Laid out from the top down, then flipped: AppKit's y grows upward.
        let field_x = MARGIN + label_width + GAP;
        let rows_top = 18.0;
        let confirm_top = rows_top + 3.0 * ROW + 4.0;
        let transfer_top = confirm_top + confirmation.height + 6.0;
        let launch_top = transfer_top + transfer.height + 6.0;
        let tray_top = launch_top + launch.height + 6.0;
        let updates_top = tray_top + tray.height + 6.0;
        let status_top = updates_top + updates.height + 10.0;
        let done_top = status_top + 34.0 + 8.0;
        let height = (done_top + 28.0 + 18.0).ceil();

        state.window.setContentSize(CGSize::new(width, height));
        let place = |view: &NSView, x: f64, top: f64, w: f64, h: f64| {
            view.setFrame(CGRect::new(
                CGPoint::new(x, height - top - h),
                CGSize::new(w, h),
            ));
        };

        for (i, label) in state.row_labels.iter().enumerate() {
            let top = rows_top + i as f64 * ROW;
            // Vertically centred against the control beside it.
            place(label, MARGIN, top + 4.0, label_width, 18.0);
        }
        let fields: [&NSView; 3] = [
            &state.hotkey_button,
            &state.language_popup,
            &state.dim_popup,
        ];
        for (i, field) in fields.into_iter().enumerate() {
            place(
                field,
                field_x,
                rows_top + i as f64 * ROW,
                field_width,
                FIELD_HEIGHT,
            );
        }
        place(
            &state.confirmation,
            MARGIN,
            confirm_top,
            width - MARGIN * 2.0,
            confirmation.height,
        );
        place(
            &state.transfer,
            MARGIN,
            transfer_top,
            width - MARGIN * 2.0,
            transfer.height,
        );
        place(
            &state.launch,
            MARGIN,
            launch_top,
            width - MARGIN * 2.0,
            launch.height,
        );
        place(
            &state.tray,
            MARGIN,
            tray_top,
            width - MARGIN * 2.0,
            tray.height,
        );
        place(
            &state.updates,
            MARGIN,
            updates_top,
            width - MARGIN * 2.0,
            updates.height,
        );
        place(
            &state.status,
            MARGIN,
            status_top,
            width - MARGIN * 2.0,
            34.0,
        );
        place(
            &state.done,
            width - MARGIN - done_width,
            done_top,
            done_width,
            28.0,
        );
    });
}

/// Put the login-item checkbox in step with what the system says.
///
/// The system is asked again after every change rather than trusted to have
/// done what was asked. Registering can succeed and still leave the item
/// switched off in System Settings, and a tick beside an app that never starts
/// is a lie the user only discovers after the next reboot.
fn show_launch_state(state: &mut SettingsState, actual: loginitem::State) {
    use loginitem::State;
    state.launch.setState(match actual {
        State::Enabled | State::NeedsApproval => NSControlStateValueOn,
        State::Disabled | State::Unavailable => NSControlStateValueOff,
    });
    // Nothing to manage when running as a bare binary rather than a bundle:
    // a checkbox that cannot do anything is worse than one that is visibly out
    // of service.
    state.launch.setEnabled(actual != State::Unavailable);
    if actual == State::NeedsApproval {
        state.status.setStringValue(&NSString::from_str(
            i18n::current().settings_launch_needs_approval,
        ));
    }
}

/// Put the current language and values back on every control.
fn relabel() {
    with_state(|state| {
        let strings = i18n::current();
        let title = if state.recording {
            strings.settings_recording.to_string()
        } else {
            state.config.capture_hotkey.label()
        };
        state.hotkey_button.setTitle(&NSString::from_str(&title));
        // The first item in the language popup is itself translated, so it has
        // to follow the language that was just chosen like everything else.
        if let Some(item) = state.language_popup.itemAtIndex(0) {
            item.setTitle(&NSString::from_str(strings.settings_language_auto));
        }
        state
            .hotkey_button
            .setToolTip(Some(&NSString::from_str(strings.settings_record)));
        state
            .confirmation
            .setTitle(&NSString::from_str(strings.settings_confirmation));
        state
            .transfer
            .setTitle(&NSString::from_str(strings.settings_transfer));
        state
            .launch
            .setTitle(&NSString::from_str(strings.settings_launch_at_login));
        state
            .tray
            .setTitle(&NSString::from_str(strings.settings_tray_icon));
        state
            .updates
            .setTitle(&NSString::from_str(strings.settings_check_updates));
        state
            .done
            .setTitle(&NSString::from_str(strings.settings_done));
        state
            .window
            .setTitle(&NSString::from_str(strings.settings_title));
        for (label, text) in state.row_labels.iter().zip([
            strings.settings_hotkey,
            strings.settings_language,
            strings.settings_dim,
        ]) {
            label.setStringValue(&NSString::from_str(text));
        }
    });
    layout();
}

/// Show the settings window and block until it is closed.
///
/// Returns the settings as the user left them, or `None` if nothing changed.
pub(crate) fn show(mtm: MainThreadMarker, current: &Config) -> Option<Config> {
    // Built in a pool of its own: this runs from a handler outside the tray
    // loop's pool (see `pump` in mod.rs), and everything AppKit autoreleases
    // while the window is put together would otherwise live for good. The
    // modal loop stays outside the pool -- a pool spanning a nested event
    // loop is the nesting that segfaults. `target` comes out with the window
    // because the window and its controls only point at it weakly: it has to
    // outlive the modal loop, not just the build.
    let (window, _target, app) = objc2::rc::autoreleasepool(|_| -> Option<_> {
        let strings = i18n::current();

        // Any starting size: `layout` measures the text and replaces it.
        let window: Retained<SettingsWindow> = unsafe {
            msg_send![
                SettingsWindow::alloc(mtm),
                initWithContentRect: CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(420.0, 240.0)),
                styleMask: NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ]
        };
        window.setTitle(&NSString::from_str(strings.settings_title));

        let target: Retained<SettingsTarget> = unsafe { msg_send![SettingsTarget::alloc(mtm), init] };
        let content = window.contentView()?;

        let mut row_labels = Vec::new();
        let mut label = |text: &str, mtm: MainThreadMarker| {
            let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
            // Right-aligned against the controls, the way macOS lays out its own
            // settings: the eye follows one edge down the column.
            label.setAlignment(NSTextAlignment::Right);
            content.addSubview(&label);
            row_labels.push(label);
        };

        label(strings.settings_hotkey, mtm);
        let hotkey_button = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str(&current.capture_hotkey.label()),
                Some(&target),
                Some(sel!(snapRecord:)),
                mtm,
            )
        };
        // The button shows the shortcut, which leaves nothing on it to say what
        // clicking does; the tooltip is where that goes.
        hotkey_button.setToolTip(Some(&NSString::from_str(strings.settings_record)));
        content.addSubview(&hotkey_button);

        label(strings.settings_language, mtm);
        let language_popup = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm),
            CGRect::new(CGPoint::ZERO, CGSize::new(MIN_FIELD_WIDTH, FIELD_HEIGHT)),
            false,
        );
        // Index 0 is "follow the system"; the languages start at 1. Selecting a
        // language used to be a one-way door -- the config accepts "auto" but
        // nothing in the window could set it back.
        language_popup.addItemWithTitle(&NSString::from_str(strings.settings_language_auto));
        for language in Language::ALL {
            language_popup.addItemWithTitle(&NSString::from_str(language.endonym()));
        }
        // Target/action is unsafe only because objc2 cannot prove the target
        // outlives the control; `target` is retained by every control here.
        unsafe {
            language_popup.setTarget(Some(&target));
            language_popup.setAction(Some(sel!(snapLanguage:)));
        }
        content.addSubview(&language_popup);

        label(strings.settings_dim, mtm);
        let dim_popup = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm),
            CGRect::new(CGPoint::ZERO, CGSize::new(MIN_FIELD_WIDTH, FIELD_HEIGHT)),
            false,
        );
        for percent in DIM_CHOICES {
            dim_popup.addItemWithTitle(&NSString::from_str(&format!("{percent}%")));
        }
        let language_index = match current.language {
            None => 0,
            Some(chosen) => Language::ALL
                .iter()
                .position(|l| *l == chosen)
                .map(|i| i + 1)
                .unwrap_or(0),
        };
        language_popup.selectItemAtIndex(language_index as isize);

        let dim_index = DIM_CHOICES
            .iter()
            .position(|p| *p == current.overlay_dim_percent)
            .unwrap_or(3);
        dim_popup.selectItemAtIndex(dim_index as isize);
        unsafe {
            dim_popup.setTarget(Some(&target));
            dim_popup.setAction(Some(sel!(snapDim:)));
        }
        content.addSubview(&dim_popup);

        let confirmation = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &NSString::from_str(strings.settings_confirmation),
                Some(&target),
                Some(sel!(snapConfirmation:)),
                mtm,
            )
        };
        confirmation.setState(if current.show_confirmation {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        content.addSubview(&confirmation);

        let transfer = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &NSString::from_str(strings.settings_transfer),
                Some(&target),
                Some(sel!(snapTransfer:)),
                mtm,
            )
        };
        transfer.setState(if current.transfer_enabled {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        content.addSubview(&transfer);

        // Unlike every other control here, this one's value does not come from
        // `current`: the system owns it, and the user can change it from System
        // Settings while LiteCap is not running. It is read fresh, every time the
        // window opens. See `loginitem`.
        let launch = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &NSString::from_str(strings.settings_launch_at_login),
                Some(&target),
                Some(sel!(snapLaunch:)),
                mtm,
            )
        };
        content.addSubview(&launch);

        let tray = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &NSString::from_str(strings.settings_tray_icon),
                Some(&target),
                Some(sel!(snapTray:)),
                mtm,
            )
        };
        tray.setState(if current.show_tray_icon {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        content.addSubview(&tray);

        let updates = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &NSString::from_str(strings.settings_check_updates),
                Some(&target),
                Some(sel!(snapUpdates:)),
                mtm,
            )
        };
        updates.setState(if current.check_for_updates {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        content.addSubview(&updates);

        // A line for "that one is taken" and friends, under everything.
        let status = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        // A label is single-line by default, and the guidance lines are long
        // sentences in some languages: let them wrap instead of running off the
        // edge of the window.
        status.setUsesSingleLineMode(false);
        status.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
        status.setMaximumNumberOfLines(2);
        let small = NSFont::systemFontOfSize(NSFont::smallSystemFontSize());
        status.setFont(Some(&small));
        content.addSubview(&status);

        let done = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str(strings.settings_done),
                Some(&target),
                Some(sel!(snapDone:)),
                mtm,
            )
        };
        content.addSubview(&done);

        STATE.with(|slot| {
            *slot.borrow_mut() = Some(SettingsState {
                config: current.clone(),
                recording: false,
                window: Retained::into_super(window.clone()),
                row_labels,
                hotkey_button: hotkey_button.clone(),
                status: status.clone(),
                language_popup: language_popup.clone(),
                dim_popup: dim_popup.clone(),
                confirmation: confirmation.clone(),
                transfer: transfer.clone(),
                launch: launch.clone(),
                tray: tray.clone(),
                updates: updates.clone(),
                done: done.clone(),
            })
        });

        with_state(|state| {
            let actual = loginitem::state();
            show_launch_state(state, actual);
        });
        // Sizes and places everything, in whatever language is current.
        relabel();
        window.setDelegate(Some(ProtocolObject::from_ref(&*target)));
        done.setKeyEquivalent(&NSString::from_str("\r"));

        let app = NSApplication::sharedApplication(mtm);
        super::activate_app(&app);
        window.center();
        window.makeKeyAndOrderFront(None);
        Some((window, target, app))
    })?;
    app.runModalForWindow(&window);

    // Cleared first: closing the window notifies the delegate, and by then
    // there is no session left for it to stop.
    let result = STATE
        .with(|slot| slot.borrow_mut().take())
        .map(|s| s.config);
    objc2::rc::autoreleasepool(|_| {
        window.orderOut(None);
        window.close();
    });
    match result {
        Some(config) if config != *current => Some(config),
        _ => None,
    }
}
