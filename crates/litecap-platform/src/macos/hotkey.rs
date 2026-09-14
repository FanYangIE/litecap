//! The global hotkey.
//!
//! Carbon's `RegisterEventHotKey` is used rather than an `NSEvent` global
//! monitor or a `CGEventTap`, and the reason is the product's own rule about
//! minimal permissions: the event-monitoring routes require **Accessibility**
//! access — permission to observe every keystroke the user types anywhere —
//! while `RegisterEventHotKey` asks the window server to notify the app about
//! one specific combination and needs no permission at all.
//!
//! The API is old, but it is the only one macOS offers with these semantics,
//! and it is what every hotkey library on the platform ultimately calls.

use std::ffi::c_void;

use litecap_core::Hotkey;

/// `kEventClassKeyboard` — the four-character code `'keyb'`.
const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
/// `kEventHotKeyPressed`.
const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
/// Four-character code identifying our hotkey, `'LCap'`.
///
/// Carbon wants exactly four bytes, so this is a fixed-width identifier rather
/// than the product name — it only has to be distinct from other applications'.
const SIGNATURE: u32 = u32::from_be_bytes(*b"LCap");

#[repr(C)]
#[derive(Clone, Copy)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

type EventHandlerProc = unsafe extern "C-unwind" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
extern "C-unwind" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: EventHandlerProc,
        num_types: u32,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        handler_ref: *mut *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        hot_key_id: EventHotKeyID,
        target: *mut c_void,
        options: u32,
        hot_key_ref: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hot_key_ref: *mut c_void) -> i32;
}

/// A registered hotkey. Dropping it releases the registration, so quitting —
/// or crashing — never leaves the combination claimed.
pub(crate) struct HotkeyRegistration {
    hot_key: *mut c_void,
    handler: *mut c_void,
}

impl HotkeyRegistration {
    /// Claim `hotkey`, calling `on_press` from the main run loop.
    ///
    /// The callback is a plain `fn` rather than a closure: Carbon stores a raw
    /// user-data pointer, and a plain function needs no allocation to outlive
    /// the call.
    pub(crate) fn register(hotkey: Hotkey, on_press: fn()) -> Option<Self> {
        let key_code = hotkey.key.mac_key_code()?;

        let spec = EventTypeSpec {
            event_class: K_EVENT_CLASS_KEYBOARD,
            event_kind: K_EVENT_HOT_KEY_PRESSED,
        };
        let mut handler: *mut c_void = std::ptr::null_mut();
        let status = unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                hotkey_handler,
                1,
                &spec,
                on_press as *mut c_void,
                &mut handler,
            )
        };
        if status != 0 {
            return None;
        }

        let mut hot_key: *mut c_void = std::ptr::null_mut();
        let status = unsafe {
            RegisterEventHotKey(
                key_code,
                hotkey.carbon_modifiers(),
                EventHotKeyID {
                    signature: SIGNATURE,
                    id: 1,
                },
                GetApplicationEventTarget(),
                0,
                &mut hot_key,
            )
        };
        if status != 0 || hot_key.is_null() {
            // Almost always "another app already owns this combination".
            unsafe { remove_handler(handler) };
            return None;
        }

        Some(Self { hot_key, handler })
    }
}

impl Drop for HotkeyRegistration {
    fn drop(&mut self) {
        unsafe {
            if !self.hot_key.is_null() {
                UnregisterEventHotKey(self.hot_key);
            }
            remove_handler(self.handler);
        }
    }
}

unsafe fn remove_handler(handler: *mut c_void) {
    if handler.is_null() {
        return;
    }
    #[link(name = "Carbon", kind = "framework")]
    extern "C-unwind" {
        fn RemoveEventHandler(handler_ref: *mut c_void) -> i32;
    }
    RemoveEventHandler(handler);
}

/// Carbon calls this on the main thread, from the run loop.
unsafe extern "C-unwind" fn hotkey_handler(
    _call_ref: *mut c_void,
    _event: *mut c_void,
    user_data: *mut c_void,
) -> i32 {
    if !user_data.is_null() {
        let callback: fn() = std::mem::transmute(user_data);
        callback();
    }
    0 // noErr: the event is ours, do not pass it on.
}
