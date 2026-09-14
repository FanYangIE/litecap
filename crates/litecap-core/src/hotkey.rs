//! Platform-neutral description of a global hotkey.
//!
//! The values happen to line up with the Win32 `MOD_*` and `VK_*` constants
//! because those are just numbers; keeping them here means the parser (and its
//! tests) run on any host, and the Windows layer only has to call
//! `RegisterHotKey`.

use std::fmt;

/// Win32 `MOD_ALT`.
pub const MOD_ALT: u32 = 0x0001;
/// Win32 `MOD_CONTROL`.
pub const MOD_CONTROL: u32 = 0x0002;
/// Win32 `MOD_SHIFT`.
pub const MOD_SHIFT: u32 = 0x0004;
/// Win32 `MOD_WIN`.
pub const MOD_WIN: u32 = 0x0008;

/// Carbon `cmdKey`, for `RegisterEventHotKey` on macOS.
pub const CARBON_CMD: u32 = 0x0100;
/// Carbon `shiftKey`.
pub const CARBON_SHIFT: u32 = 0x0200;
/// Carbon `optionKey` — the key labelled Alt or Option.
pub const CARBON_OPTION: u32 = 0x0800;
/// Carbon `controlKey`.
pub const CARBON_CONTROL: u32 = 0x1000;

/// `NSEventModifierFlags` bits, from `NSEvent.h`. Named here rather than
/// imported so this crate stays free of platform bindings.
const COCOA_SHIFT: u64 = 1 << 17;
const COCOA_CONTROL: u64 = 1 << 18;
const COCOA_OPTION: u64 = 1 << 19;
const COCOA_COMMAND: u64 = 1 << 20;

/// The non-modifier part of a hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// `A`-`Z` or `0`-`9`, stored upper-cased.
    Char(char),
    /// `F1`-`F24`.
    Function(u8),
    PrintScreen,
    Insert,
}

impl Key {
    /// The Win32 virtual-key code.
    pub fn virtual_key(self) -> u32 {
        match self {
            // VK codes for 0-9 and A-Z are their ASCII values.
            Key::Char(c) => c as u32,
            Key::Function(n) => 0x70 + (n as u32 - 1), // VK_F1 = 0x70
            Key::PrintScreen => 0x2C,                  // VK_SNAPSHOT
            Key::Insert => 0x2D,                       // VK_INSERT
        }
    }

    /// Every key a hotkey may use, for reverse lookup and for tests.
    pub fn all() -> Vec<Key> {
        let mut keys: Vec<Key> = ('A'..='Z').map(Key::Char).collect();
        keys.extend(('0'..='9').map(Key::Char));
        keys.extend((1..=20).map(Key::Function));
        keys.push(Key::PrintScreen);
        keys.push(Key::Insert);
        keys
    }

    /// The key a macOS virtual key code stands for.
    ///
    /// Derived from [`Key::mac_key_code`] by search rather than from a second
    /// table: two tables would eventually disagree, and this one is fifty-odd
    /// entries scanned once when the user records a shortcut.
    ///
    /// Not quite the inverse. [`Key::PrintScreen`] and [`Key::Insert`] exist so
    /// a config written on Windows still works, and they map onto keys a Mac
    /// keyboard really has — so a recorded key code comes back as the Mac name
    /// (`F13`, not `PrintScreen`), which is what the user sees printed on the
    /// key in front of them.
    pub fn from_mac_key_code(code: u32) -> Option<Key> {
        Key::all()
            .into_iter()
            .find(|key| key.mac_key_code() == Some(code))
    }

    /// The macOS virtual key code, for Carbon's `RegisterEventHotKey`.
    ///
    /// Unlike Windows, these are *positional* codes from the original ADB
    /// keyboard and follow no pattern at all — hence the table. `None` means
    /// the key does not exist on a Mac keyboard.
    pub fn mac_key_code(self) -> Option<u32> {
        let code = match self {
            Key::Char(c) => match c.to_ascii_uppercase() {
                'A' => 0x00,
                'B' => 0x0B,
                'C' => 0x08,
                'D' => 0x02,
                'E' => 0x0E,
                'F' => 0x03,
                'G' => 0x05,
                'H' => 0x04,
                'I' => 0x22,
                'J' => 0x26,
                'K' => 0x28,
                'L' => 0x25,
                'M' => 0x2E,
                'N' => 0x2D,
                'O' => 0x1F,
                'P' => 0x23,
                'Q' => 0x0C,
                'R' => 0x0F,
                'S' => 0x01,
                'T' => 0x11,
                'U' => 0x20,
                'V' => 0x09,
                'W' => 0x0D,
                'X' => 0x07,
                'Y' => 0x10,
                'Z' => 0x06,
                '0' => 0x1D,
                '1' => 0x12,
                '2' => 0x13,
                '3' => 0x14,
                '4' => 0x15,
                '5' => 0x17,
                '6' => 0x16,
                '7' => 0x1A,
                '8' => 0x1C,
                '9' => 0x19,
                _ => return None,
            },
            Key::Function(n) => match n {
                1 => 0x7A,
                2 => 0x78,
                3 => 0x63,
                4 => 0x76,
                5 => 0x60,
                6 => 0x61,
                7 => 0x62,
                8 => 0x64,
                9 => 0x65,
                10 => 0x6D,
                11 => 0x67,
                12 => 0x6F,
                13 => 0x69,
                14 => 0x6B,
                15 => 0x71,
                16 => 0x6A,
                17 => 0x40,
                18 => 0x4F,
                19 => 0x50,
                20 => 0x5A,
                _ => return None,
            },
            // Mac keyboards have no Print Screen or Insert. PC keyboards
            // attached to a Mac report those keys as F13 and Help, so a config
            // written on Windows keeps working.
            Key::PrintScreen => 0x69, // F13
            Key::Insert => 0x72,      // Help
        };
        Some(code)
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Char(c) => write!(f, "{c}"),
            Key::Function(n) => write!(f, "F{n}"),
            Key::PrintScreen => write!(f, "PrintScreen"),
            Key::Insert => write!(f, "Insert"),
        }
    }
}

/// A modifier combination plus one key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: u32,
    pub key: Key,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HotkeyParseError {
    Empty,
    /// No non-modifier key was given, e.g. `"Ctrl+Alt"`.
    MissingKey,
    /// More than one non-modifier key was given.
    MultipleKeys,
    UnknownToken(String),
}

impl fmt::Display for HotkeyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyParseError::Empty => write!(f, "hotkey is empty"),
            HotkeyParseError::MissingKey => write!(f, "hotkey has no non-modifier key"),
            HotkeyParseError::MultipleKeys => write!(f, "hotkey has more than one key"),
            HotkeyParseError::UnknownToken(t) => write!(f, "unknown hotkey token `{t}`"),
        }
    }
}

impl std::error::Error for HotkeyParseError {}

impl Hotkey {
    /// LiteCap's default: `Ctrl+Alt+A`.
    pub const fn default_capture() -> Self {
        Self {
            modifiers: MOD_CONTROL | MOD_ALT,
            key: Key::Char('A'),
        }
    }

    /// Parse a human-written combination such as `"Ctrl + Alt + A"`.
    ///
    /// Case-insensitive; `Ctrl`/`Control`, `Alt`/`Option`, `Win`/`Super`/`Meta`
    /// and `Cmd` are accepted spellings so a future macOS build can read the
    /// same config file.
    pub fn parse(input: &str) -> Result<Self, HotkeyParseError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(HotkeyParseError::Empty);
        }

        let mut modifiers = 0u32;
        let mut key: Option<Key> = None;

        for raw in trimmed.split('+') {
            let token = raw.trim();
            if token.is_empty() {
                continue;
            }
            let lower = token.to_ascii_lowercase();
            let modifier = match lower.as_str() {
                "ctrl" | "control" => Some(MOD_CONTROL),
                "alt" | "option" => Some(MOD_ALT),
                "shift" => Some(MOD_SHIFT),
                "win" | "super" | "meta" | "cmd" | "command" => Some(MOD_WIN),
                _ => None,
            };
            if let Some(m) = modifier {
                modifiers |= m;
                continue;
            }

            let parsed = parse_key(token)
                .ok_or_else(|| HotkeyParseError::UnknownToken(token.to_string()))?;
            if key.replace(parsed).is_some() {
                return Err(HotkeyParseError::MultipleKeys);
            }
        }

        match key {
            Some(key) => Ok(Self { modifiers, key }),
            None => Err(HotkeyParseError::MissingKey),
        }
    }

    pub fn has(&self, modifier: u32) -> bool {
        self.modifiers & modifier != 0
    }

    /// Whether this is safe to claim system-wide.
    ///
    /// A hotkey with no modifier would take that key away from every other
    /// application — typing the letter would open the overlay instead of
    /// typing. Function keys are the exception: they are not letters anyone
    /// types into a document.
    pub fn is_valid_global(&self) -> bool {
        if self.modifiers != 0 {
            return true;
        }
        matches!(self.key, Key::Function(_) | Key::PrintScreen | Key::Insert)
    }

    /// Build a hotkey from a macOS key event.
    ///
    /// `cocoa_flags` is an `NSEventModifierFlags` bit mask. Only the four
    /// modifiers LiteCap can register are read: the device-dependent bits and
    /// Caps Lock are ignored, so a shortcut recorded with Caps Lock on is the
    /// same shortcut as one recorded without it.
    ///
    /// Returns `None` for a key LiteCap cannot register — a modifier pressed on
    /// its own, or a key that has no place in a hotkey.
    pub fn from_mac_event(key_code: u32, cocoa_flags: u64) -> Option<Hotkey> {
        let key = Key::from_mac_key_code(key_code)?;
        let mut modifiers = 0;
        for (flag, modifier) in [
            (COCOA_COMMAND, MOD_WIN),
            (COCOA_OPTION, MOD_ALT),
            (COCOA_CONTROL, MOD_CONTROL),
            (COCOA_SHIFT, MOD_SHIFT),
        ] {
            if cocoa_flags & flag != 0 {
                modifiers |= modifier;
            }
        }
        Some(Hotkey { modifiers, key })
    }

    /// The Carbon modifier mask for `RegisterEventHotKey`.
    ///
    /// `Win` maps to Command, which is what a user writing `Cmd+Shift+4` in
    /// the config means and also what a Windows config's `Win+...` should do
    /// on a Mac.
    pub fn carbon_modifiers(&self) -> u32 {
        let mut mask = 0;
        if self.has(MOD_CONTROL) {
            mask |= CARBON_CONTROL;
        }
        if self.has(MOD_ALT) {
            mask |= CARBON_OPTION;
        }
        if self.has(MOD_SHIFT) {
            mask |= CARBON_SHIFT;
        }
        if self.has(MOD_WIN) {
            mask |= CARBON_CMD;
        }
        mask
    }
}

fn parse_key(token: &str) -> Option<Key> {
    let lower = token.to_ascii_lowercase();
    match lower.as_str() {
        "printscreen" | "prtsc" | "prtscn" | "snapshot" => return Some(Key::PrintScreen),
        "insert" | "ins" => return Some(Key::Insert),
        _ => {}
    }

    if let Some(rest) = lower.strip_prefix('f') {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(n) = rest.parse::<u8>() {
                if (1..=24).contains(&n) {
                    return Some(Key::Function(n));
                }
            }
            return None;
        }
    }

    let mut chars = token.chars();
    let (c, rest) = (chars.next()?, chars.next());
    if rest.is_some() {
        return None;
    }
    if c.is_ascii_alphanumeric() {
        Some(Key::Char(c.to_ascii_uppercase()))
    } else {
        None
    }
}

/// The modifier names this platform's users expect, for a message that has to
/// name them. macOS labels the keys with symbols; Windows spells them out.
pub const MODIFIER_NAMES: &str = if cfg!(target_os = "macos") {
    "\u{2303} / \u{2325} / \u{21e7} / \u{2318}"
} else {
    "Ctrl / Alt / Shift / Win"
};

impl Key {
    /// How this key is labelled on the current platform.
    ///
    /// Mac keyboards have no Print Screen or Insert; LiteCap registers those
    /// as F13 and Help, so naming them that way is what the user will actually
    /// find printed on the key.
    pub fn label(self) -> String {
        if cfg!(target_os = "macos") {
            match self {
                Key::PrintScreen => return "F13".to_string(),
                Key::Insert => return "Help".to_string(),
                _ => {}
            }
        }
        self.to_string()
    }
}

impl Hotkey {
    /// The combination as this platform writes it.
    ///
    /// Not `Display`: that is the canonical spelling that goes into the config
    /// file, which has to stay the same on both platforms so one config can be
    /// carried between them. This is the one for human eyes -- macOS uses
    /// symbols in Apple's fixed order and no separators (`\u{2303}\u{2325}A`),
    /// Windows spells the modifiers out and joins them with `+`.
    pub fn label(&self) -> String {
        let mut out = String::new();
        if cfg!(target_os = "macos") {
            // Apple's order, which is not the order the bits are declared in.
            for (bit, symbol) in [
                (MOD_CONTROL, '\u{2303}'),
                (MOD_ALT, '\u{2325}'),
                (MOD_SHIFT, '\u{21e7}'),
                (MOD_WIN, '\u{2318}'),
            ] {
                if self.has(bit) {
                    out.push(symbol);
                }
            }
        } else {
            for (bit, name) in [
                (MOD_CONTROL, "Ctrl"),
                (MOD_ALT, "Alt"),
                (MOD_SHIFT, "Shift"),
                (MOD_WIN, "Win"),
            ] {
                if self.has(bit) {
                    out.push_str(name);
                    out.push('+');
                }
            }
        }
        out.push_str(&self.key.label());
        out
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The canonical spelling: what `hotkey = ...` in the config file looks
        // like, identical on every platform so the file stays portable.
        // `Hotkey::label()` is the one shown to the user.
        for (bit, name) in [
            (MOD_CONTROL, "Ctrl"),
            (MOD_ALT, "Alt"),
            (MOD_SHIFT, "Shift"),
            (MOD_WIN, "Win"),
        ] {
            if self.has(bit) {
                write!(f, "{name}+")?;
            }
        }
        write!(f, "{}", self.key)
    }
}

#[cfg(test)]
mod tests {
    /// The config spelling and the on-screen spelling are different jobs. The
    /// file has to read the same on both platforms; the screen has to match
    /// the keys the user is looking at.
    #[test]
    fn label_follows_the_platform_but_display_does_not() {
        let hk = super::Hotkey::parse("Ctrl+Alt+A").unwrap();
        assert_eq!(hk.to_string(), "Ctrl+Alt+A");
        if cfg!(target_os = "macos") {
            assert_eq!(hk.label(), "\u{2303}\u{2325}A");
        } else {
            assert_eq!(hk.label(), "Ctrl+Alt+A");
        }
    }

    /// Apple prints the modifiers in one order regardless of how they were
    /// typed, and so must we.
    #[test]
    fn mac_labels_use_apples_order() {
        let hk = super::Hotkey::parse("Win+Shift+Alt+Ctrl+4").unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(hk.label(), "\u{2303}\u{2325}\u{21e7}\u{2318}4");
        } else {
            assert_eq!(hk.label(), "Ctrl+Alt+Shift+Win+4");
        }
    }

    /// The recorder's whole job: a key event in, the shortcut the user meant
    /// out. Cmd+Shift+4 is macOS's own screenshot shortcut, and a user who
    /// wants LiteCap on it should be able to record it.
    #[test]
    fn a_key_event_becomes_the_shortcut_that_was_pressed() {
        let flags = (1 << 20) | (1 << 17) | (1 << 16); // Command, Shift, Caps Lock
        let hotkey = Hotkey::from_mac_event(0x15, flags).unwrap();
        assert_eq!(hotkey, Hotkey::parse("Win+Shift+4").unwrap());
        // Caps Lock is not a modifier LiteCap records.
        assert!(!hotkey.has(MOD_CONTROL) && !hotkey.has(MOD_ALT));
        assert!(hotkey.is_valid_global());
    }

    #[test]
    fn a_modifier_on_its_own_is_not_a_shortcut() {
        // 0x38 is the left Shift key: pressing it must not end a recording.
        assert!(Hotkey::from_mac_event(0x38, 1 << 17).is_none());
    }

    /// A bare letter would swallow that key in every other application.
    #[test]
    fn a_recorded_key_without_modifiers_is_rejected_unless_it_is_a_function_key() {
        assert!(!Hotkey::from_mac_event(0x00, 0).unwrap().is_valid_global());
        // 0x7A is F1.
        assert!(Hotkey::from_mac_event(0x7A, 0).unwrap().is_valid_global());
    }

    /// What the recorder does with every combination it can produce: the round
    /// trip through the config file has to come back unchanged.
    #[test]
    fn every_recordable_shortcut_survives_the_config_file() {
        for key in Key::all() {
            let hotkey = Hotkey {
                modifiers: MOD_CONTROL | MOD_ALT,
                key,
            };
            let printed = hotkey.to_string();
            assert_eq!(Hotkey::parse(&printed), Ok(hotkey), "{printed}");
        }
    }

    use super::*;

    #[test]
    fn default_is_ctrl_alt_a() {
        let hk = Hotkey::default_capture();
        assert_eq!(hk.to_string(), "Ctrl+Alt+A");
        assert_eq!(hk.key.virtual_key(), 0x41);
        assert_eq!(hk.modifiers, 0x0003);
    }

    #[test]
    fn parses_spelling_variants_and_whitespace() {
        let expected = Hotkey::default_capture();
        for s in [
            "Ctrl+Alt+A",
            "ctrl+alt+a",
            " CONTROL + ALT + a ",
            "Alt+Ctrl+A",
        ] {
            assert_eq!(Hotkey::parse(s).unwrap(), expected, "input: {s}");
        }
    }

    #[test]
    fn parses_function_and_named_keys() {
        assert_eq!(Hotkey::parse("F12").unwrap().key, Key::Function(12));
        assert_eq!(Hotkey::parse("F12").unwrap().key.virtual_key(), 0x7B);
        assert_eq!(Hotkey::parse("Ctrl+F1").unwrap().key.virtual_key(), 0x70);
        assert_eq!(
            Hotkey::parse("Ctrl+Shift+PrintScreen").unwrap().key,
            Key::PrintScreen
        );
        assert_eq!(
            Hotkey::parse("Win+Shift+S").unwrap().modifiers,
            MOD_WIN | MOD_SHIFT
        );
    }

    #[test]
    fn digit_virtual_keys_match_ascii() {
        assert_eq!(Hotkey::parse("Ctrl+Alt+1").unwrap().key.virtual_key(), 0x31);
    }

    #[test]
    fn rejects_malformed_input() {
        assert_eq!(Hotkey::parse(""), Err(HotkeyParseError::Empty));
        assert_eq!(Hotkey::parse("Ctrl+Alt"), Err(HotkeyParseError::MissingKey));
        assert_eq!(
            Hotkey::parse("Ctrl+A+B"),
            Err(HotkeyParseError::MultipleKeys)
        );
        assert_eq!(
            Hotkey::parse("F99"),
            Err(HotkeyParseError::UnknownToken("F99".into()))
        );
        assert_eq!(
            Hotkey::parse("Ctrl+@"),
            Err(HotkeyParseError::UnknownToken("@".into()))
        );
    }

    #[test]
    fn mac_key_codes_are_positional_not_ascii() {
        // The three that catch a table typo: A is 0, and S/Z are nowhere near
        // their alphabetical neighbours.
        assert_eq!(Key::Char('A').mac_key_code(), Some(0x00));
        assert_eq!(Key::Char('S').mac_key_code(), Some(0x01));
        assert_eq!(Key::Char('Z').mac_key_code(), Some(0x06));
        assert_eq!(Key::Char('4').mac_key_code(), Some(0x15));
        assert_eq!(Key::Function(1).mac_key_code(), Some(0x7A));
        assert_eq!(Key::Function(12).mac_key_code(), Some(0x6F));
        assert_eq!(Key::Function(20).mac_key_code(), Some(0x5A));
    }

    #[test]
    fn every_parsable_key_has_a_mac_code() {
        let mut keys: Vec<Key> = ('A'..='Z').map(Key::Char).collect();
        keys.extend(('0'..='9').map(Key::Char));
        keys.extend((1..=20).map(Key::Function));
        keys.push(Key::PrintScreen);
        keys.push(Key::Insert);
        for key in keys {
            assert!(key.mac_key_code().is_some(), "no mac code for {key}");
        }
        // F21-F24 exist on Windows but not on any Mac keyboard.
        assert_eq!(Key::Function(21).mac_key_code(), None);
    }

    #[test]
    fn a_mac_key_code_maps_back_to_the_key_it_came_from() {
        for key in Key::all() {
            // The two PC aliases share a Mac key with something else; they are
            // checked separately below.
            if matches!(key, Key::PrintScreen | Key::Insert) {
                continue;
            }
            let code = key.mac_key_code().expect("every listed key has a code");
            assert_eq!(
                Key::from_mac_key_code(code),
                Some(key),
                "{key} did not survive the round trip"
            );
        }
        // A code no key uses.
        assert_eq!(Key::from_mac_key_code(0xFFFF), None);
    }

    /// Recording a key must name it the way the keyboard does.
    #[test]
    fn the_pc_aliases_come_back_as_their_mac_equivalents() {
        // Print Screen is F13 on a Mac keyboard, and that is what the user
        // sees written on the key.
        let f13 = Key::PrintScreen.mac_key_code().unwrap();
        assert_eq!(Key::from_mac_key_code(f13), Some(Key::Function(13)));
        // Insert is Help, which no function key claims, so it stays itself.
        let help = Key::Insert.mac_key_code().unwrap();
        assert_eq!(Key::from_mac_key_code(help), Some(Key::Insert));
        // Either spelling still registers the same physical key.
        assert_eq!(
            Key::Function(13).mac_key_code(),
            Key::PrintScreen.mac_key_code()
        );
    }

    #[test]
    fn a_bare_letter_is_not_allowed_as_a_global_shortcut() {
        assert!(!Hotkey::parse("A").unwrap().is_valid_global());
        assert!(!Hotkey::parse("7").unwrap().is_valid_global());
        // With any modifier it is fine.
        for spelling in ["Ctrl+A", "Alt+A", "Shift+A", "Cmd+A", "Ctrl+Alt+A"] {
            assert!(
                Hotkey::parse(spelling).unwrap().is_valid_global(),
                "{spelling}"
            );
        }
        // Keys nobody types into a document are fine on their own.
        assert!(Hotkey::parse("F5").unwrap().is_valid_global());
        assert!(Hotkey::parse("PrintScreen").unwrap().is_valid_global());
    }

    #[test]
    fn mac_key_codes_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for c in ('A'..='Z').chain('0'..='9') {
            let code = Key::Char(c).mac_key_code().unwrap();
            assert!(seen.insert(code), "duplicate mac key code for {c}");
        }
    }

    #[test]
    fn carbon_modifiers_map_alt_to_option_and_win_to_command() {
        assert_eq!(
            Hotkey::default_capture().carbon_modifiers(),
            CARBON_CONTROL | CARBON_OPTION
        );
        assert_eq!(
            Hotkey::parse("Cmd+Shift+4").unwrap().carbon_modifiers(),
            CARBON_CMD | CARBON_SHIFT
        );
        assert_eq!(Hotkey::parse("F5").unwrap().carbon_modifiers(), 0);
    }

    #[test]
    fn display_roundtrips_through_parse() {
        for s in [
            "Ctrl+Alt+A",
            "Ctrl+Shift+F5",
            "Win+Insert",
            "Alt+PrintScreen",
        ] {
            let hk = Hotkey::parse(s).unwrap();
            assert_eq!(Hotkey::parse(&hk.to_string()).unwrap(), hk);
        }
    }
}
