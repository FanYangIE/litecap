//! The menu bar item.
//!
//! LiteCap has no dock icon and no main window: the status item is the whole
//! visible surface of the app when it is not capturing.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{define_class, sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_core_foundation::CGSize;
use objc2_foundation::NSString;

use litecap_core::{i18n, icon, Config, APP_NAME, VERSION};

use super::cg;
use crate::{Event, Result};

/// Points; macOS menu bar icons are 18pt tall.
const ICON_POINTS: f64 = 18.0;
/// Rendered at 2x so it stays sharp on a Retina menu bar.
const ICON_PIXELS: u32 = 36;

define_class!(
    /// Receives the menu actions and turns them into [`Event`]s.
    ///
    /// The events are queued rather than handled here: an action fires from
    /// inside AppKit's menu tracking loop, and running a capture from there
    /// would open the overlay inside a nested modal session.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapMenuTarget"]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(snapCapture:))]
        fn capture(&self, _sender: Option<&AnyObject>) {
            super::push_event(Event::Capture);
        }

        #[unsafe(method(snapCaptureAndSave:))]
        fn capture_and_save(&self, _sender: Option<&AnyObject>) {
            super::push_event(Event::CaptureAndSave);
        }

        #[unsafe(method(snapSettings:))]
        fn settings(&self, _sender: Option<&AnyObject>) {
            super::push_event(Event::OpenSettings);
        }

        #[unsafe(method(snapCheckUpdates:))]
        fn check_updates(&self, _sender: Option<&AnyObject>) {
            super::push_event(Event::CheckForUpdates);
        }

        #[unsafe(method(snapAbout:))]
        fn about(&self, _sender: Option<&AnyObject>) {
            super::push_event(Event::About);
        }

        #[unsafe(method(snapQuit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            super::push_event(Event::Quit);
        }
    }
);

thread_local! {
    /// Held for the lifetime of the event loop; dropping it removes the icon.
    static ITEM: RefCell<Option<Retained<NSStatusItem>>> = const { RefCell::new(None) };
    static TARGET: RefCell<Option<Retained<MenuTarget>>> = const { RefCell::new(None) };
    /// Held so its title can change when a check finds something.
    static UPDATE_ITEM: RefCell<Option<Retained<NSMenuItem>>> = const { RefCell::new(None) };
}

pub(crate) fn install(mtm: MainThreadMarker, config: &Config) -> Result<()> {
    let bar = NSStatusBar::systemStatusBar();
    let item = bar.statusItemWithLength(NSVariableStatusItemLength);

    if let Some(button) = item.button(mtm) {
        if let Some(image) = tray_image() {
            button.setImage(Some(&image));
        }
    }

    let target: Retained<MenuTarget> = unsafe { objc2::msg_send![MenuTarget::alloc(mtm), init] };

    ITEM.with(|i| *i.borrow_mut() = Some(item));
    TARGET.with(|t| *t.borrow_mut() = Some(target));
    relabel(mtm, config);
    Ok(())
}

/// Show or hide the menu bar item without giving it up.
///
/// `setVisible:` rather than removing and re-adding: the slot is remembered,
/// so an icon that comes back lands where it was rather than jumping to the
/// end of the menu bar.
pub(crate) fn set_visible(visible: bool) {
    ITEM.with(|i| {
        if let Some(item) = i.borrow().as_ref() {
            item.setVisible(visible);
        }
    });
}

/// Rebuild the menu and tooltip from the current language and settings.
///
/// The status item itself is kept: removing and re-adding it would move the
/// icon to the end of the menu bar, which looks like a glitch to anyone who
/// has just changed a setting.
pub(crate) fn relabel(mtm: MainThreadMarker, config: &Config) {
    let (Some(item), Some(target)) = (
        ITEM.with(|i| i.borrow().clone()),
        TARGET.with(|t| t.borrow().clone()),
    ) else {
        return;
    };

    if let Some(button) = item.button(mtm) {
        button.setToolTip(Some(&NSString::from_str(&i18n::fill(
            i18n::current().tooltip,
            &[&config.capture_hotkey.label()],
        ))));
    }

    let strings = i18n::current();
    let menu = NSMenu::new(mtm);
    unsafe {
        add_item(
            &menu,
            mtm,
            strings.capture_label(),
            sel!(snapCapture:),
            &target,
        );
        add_item(
            &menu,
            mtm,
            strings.capture_save_label(),
            sel!(snapCaptureAndSave:),
            &target,
        );
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add_item(
            &menu,
            mtm,
            strings.settings_label(),
            sel!(snapSettings:),
            &target,
        );
        let update_item = add_item(
            &menu,
            mtm,
            strings.check_updates_label(),
            sel!(snapCheckUpdates:),
            &target,
        );
        UPDATE_ITEM.with(|u| *u.borrow_mut() = Some(update_item));
        add_item(
            &menu,
            mtm,
            &format!("{} {VERSION}", strings.menu_about),
            sel!(snapAbout:),
            &target,
        );
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add_item(&menu, mtm, strings.quit_label(), sel!(snapQuit:), &target);
        item.setMenu(Some(&menu));
    }
    let _ = APP_NAME;
}

/// Remove the status item. Called on quit so the icon never lingers.
pub(crate) fn remove() {
    ITEM.with(|i| {
        if let Some(item) = i.borrow_mut().take() {
            NSStatusBar::systemStatusBar().removeStatusItem(&item);
        }
    });
    TARGET.with(|t| t.borrow_mut().take());
}

unsafe fn add_item(
    menu: &NSMenu,
    mtm: MainThreadMarker,
    title: &str,
    action: objc2::runtime::Sel,
    target: &MenuTarget,
) -> Retained<NSMenuItem> {
    let item = NSMenuItem::initWithTitle_action_keyEquivalent(
        NSMenuItem::alloc(mtm),
        &NSString::from_str(title),
        Some(action),
        &NSString::from_str(""),
    );
    item.setTarget(Some(target));
    menu.addItem(&item);
    item
}

/// The crop-mark glyph, drawn in code and handed to AppKit as a template.
///
/// A template image is tinted by the system, so the icon follows a light or
/// dark menu bar automatically — which is why the colour in the shared glyph
/// does not matter here, only its alpha.
fn tray_image() -> Option<Retained<NSImage>> {
    // The ink is irrelevant here: the image is handed to AppKit as a
    // template, which discards the colour and tints the glyph to suit the
    // menu bar. Passing the light-bar value keeps the choice explicit.
    let glyph = icon::tray_icon(ICON_PIXELS, icon::TRAY_INK_ON_LIGHT);
    let cgimage = cg::bgra_to_cgimage(&glyph)?;
    let image = NSImage::initWithCGImage_size(
        NSImage::alloc(),
        &cgimage,
        CGSize::new(ICON_POINTS, ICON_POINTS),
    );
    image.setTemplate(true);
    Some(image)
}

/// Say in the menu that a version is waiting, or go back to the plain wording.
///
/// The whole of what an automatic check is allowed to do to the screen. No
/// dialog, no notification, no badge that follows the user around: the menu
/// item they would have used anyway now says there is a reason to.
pub(crate) fn set_update_available(version: Option<&str>) {
    let strings = i18n::current();
    let title = match version {
        Some(version) => i18n::fill(strings.update_available, &[version]),
        None => strings.check_updates_label().to_string(),
    };
    UPDATE_ITEM.with(|item| {
        if let Some(item) = item.borrow().as_ref() {
            item.setTitle(&NSString::from_str(&title));
        }
    });
}
