//! Optional configuration.
//!
//! Rules that follow from the product principles:
//!
//! * LiteCap creates a config file only when the user changes a setting — never
//!   at launch, never on a timer. Defaults live in code, so an install nobody
//!   configures writes nothing to disk at all.
//! * A single file, in one of exactly two places, so "where is my data" has a
//!   one-line answer (see [`ConfigLocation`]).
//! * A broken config never breaks capture: unparsable values fall back to the
//!   default and are reported as warnings.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::hotkey::Hotkey;
use crate::i18n::Language;

/// File name used in both portable and per-user mode.
pub const CONFIG_FILE_NAME: &str = "litecap.toml";

/// Directory created under the per-user config root.
pub const APP_DIR_NAME: &str = "LiteCap";

/// Effective settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Global hotkey that starts a region capture.
    pub capture_hotkey: Hotkey,
    /// How much the overlay darkens the un-selected area, in percent.
    pub overlay_dim_percent: u8,
    /// Show the brief "Copied" confirmation.
    pub show_confirmation: bool,
    /// `None` follows the system's preferred languages.
    pub language: Option<Language>,
    /// Whether the editor offers to send a capture to another device on the
    /// local network. **Off unless the user turns it on**, and the only
    /// setting in LiteCap that can cause a socket to exist.
    pub transfer_enabled: bool,
    /// Whether the status icon is shown at all.
    ///
    /// With it hidden the hotkey is the only way to capture, so the app must
    /// keep a way back: starting LiteCap again opens Settings instead of
    /// doing nothing, which is the only route to un-hiding the icon.
    pub show_tray_icon: bool,
    /// Whether LiteCap looks for a new version on its own.
    ///
    /// On by default, because an update nobody is told about is an update
    /// nobody installs: before this existed, a fix reached only the users who
    /// happened to open the menu and pick "Check for Updates". Checking is
    /// still nothing but a GET of a small signed text file, it never installs
    /// anything by itself -- it only changes what the menu item says -- and
    /// turning it off here restores the old behaviour exactly.
    pub check_for_updates: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            capture_hotkey: Hotkey::default_capture(),
            overlay_dim_percent: 45,
            show_confirmation: true,
            language: None,
            transfer_enabled: false,
            show_tray_icon: true,
            check_for_updates: true,
        }
    }
}

/// A non-fatal problem found while reading the config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigWarning {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ConfigWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl Config {
    /// Parse a config file, keeping defaults for anything missing or invalid.
    pub fn parse(text: &str) -> (Config, Vec<ConfigWarning>) {
        let mut config = Config::default();
        let mut warnings = Vec::new();

        for (index, raw_line) in text.lines().enumerate() {
            let line_no = index + 1;
            let line = strip_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                warnings.push(ConfigWarning {
                    line: line_no,
                    message: format!("ignored, expected `key = value`: `{line}`"),
                });
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = unquote(value.trim());

            match key.as_str() {
                "hotkey" => match Hotkey::parse(value) {
                    Ok(hk) => config.capture_hotkey = hk,
                    Err(e) => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("hotkey: {e}; keeping {}", config.capture_hotkey),
                    }),
                },
                "overlay_dim_percent" => match value.parse::<u8>() {
                    Ok(v) if v <= 100 => config.overlay_dim_percent = v,
                    _ => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("overlay_dim_percent: expected 0-100, got `{value}`"),
                    }),
                },
                "show_confirmation" => match parse_bool(value) {
                    Some(v) => config.show_confirmation = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("show_confirmation: expected true/false, got `{value}`"),
                    }),
                },
                "transfer_enabled" => match parse_bool(value) {
                    Some(v) => config.transfer_enabled = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("transfer_enabled: expected true/false, got `{value}`"),
                    }),
                },
                "check_for_updates" => match parse_bool(value) {
                    Some(v) => config.check_for_updates = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("check_for_updates: expected true/false, got `{value}`"),
                    }),
                },
                "show_tray_icon" => match parse_bool(value) {
                    Some(v) => config.show_tray_icon = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("show_tray_icon: expected true/false, got `{value}`"),
                    }),
                },
                "language" => match value {
                    "" | "auto" | "system" => config.language = None,
                    tag => match Language::from_tag(tag) {
                        Some(language) => config.language = Some(language),
                        None => warnings.push(ConfigWarning {
                            line: line_no,
                            message: format!("language: `{tag}` is not one LiteCap has"),
                        }),
                    },
                },
                _ => warnings.push(ConfigWarning {
                    line: line_no,
                    message: format!("unknown key `{key}`"),
                }),
            }
        }

        (config, warnings)
    }

    /// A documented config file with the current values, for `--print-config`.
    pub fn to_annotated_toml(&self) -> String {
        format!(
            "# LiteCap configuration. Every key is optional.\n\
             # LiteCap only writes it when you change a setting in the app;\n\
             # delete it to return to defaults.\n\
             \n\
             # Global capture hotkey. Written the same way on both platforms so\n\
             # one file can be carried between them: Ctrl, Alt, Shift, Win.\n\
             # On a Mac those are Control, Option, Shift and Command; the\n\
             # Mac names are accepted here too.\n\
             hotkey = \"{}\"\n\
             \n\
             # How much the overlay darkens the un-selected area (0-100).\n\
             overlay_dim_percent = {}\n\
             \n\
             # Show the brief confirmation after copying.\n\
             show_confirmation = {}\n\
             \n\
             # Interface language: a BCP 47 tag such as en, zh-Hans, ja, de.\n\
             # \"auto\" follows the system.\n\
             language = \"{}\"\n\
             \n\
             # Offer \"Send to a device\" after a capture. When it is used, LiteCap\n\
             # serves that one image on your local network for two minutes,\n\
             # unencrypted, at an unguessable address. Off unless you say so.\n\
             transfer_enabled = {}\n\
             \n\
             # Show the status icon. With it hidden the capture hotkey is the\n\
             # only way in; starting LiteCap again opens Settings.\n\
             show_tray_icon = {}\n\
             \n\
             # Look for a new version now and then, and say so in the menu when\n\
             # there is one. It never installs anything on its own. Turn this\n\
             # off and LiteCap only ever checks when you ask it to.\n\
             check_for_updates = {}\n",
            self.capture_hotkey,
            self.overlay_dim_percent,
            self.show_confirmation,
            match self.language {
                Some(language) => language.tag(),
                None => "auto",
            },
            self.transfer_enabled,
            self.show_tray_icon,
            self.check_for_updates,
        )
    }
}

/// Where the config file was found, if anywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigLocation {
    /// `litecap.toml` sits next to the executable: portable mode, nothing is
    /// stored in the user profile.
    Portable(PathBuf),
    /// `<config root>/LiteCap/litecap.toml`.
    PerUser(PathBuf),
    /// No file exists; built-in defaults are in use and nothing was written.
    Defaults,
}

impl ConfigLocation {
    pub fn path(&self) -> Option<&Path> {
        match self {
            ConfigLocation::Portable(p) | ConfigLocation::PerUser(p) => Some(p),
            ConfigLocation::Defaults => None,
        }
    }
}

/// Decide which config file to use.
///
/// Portable wins over per-user so a copy on a USB stick stays self-contained.
/// `exists` is injected instead of hitting the filesystem, which keeps this
/// decision testable on any host.
pub fn resolve_location(
    exe_dir: &Path,
    user_config_root: Option<&Path>,
    exists: &dyn Fn(&Path) -> bool,
) -> ConfigLocation {
    let portable = exe_dir.join(CONFIG_FILE_NAME);
    if exists(&portable) {
        return ConfigLocation::Portable(portable);
    }
    if let Some(root) = user_config_root {
        let per_user = root.join(APP_DIR_NAME).join(CONFIG_FILE_NAME);
        if exists(&per_user) {
            return ConfigLocation::PerUser(per_user);
        }
    }
    ConfigLocation::Defaults
}

/// Where a setting the user changes should be written.
///
/// Beside the executable when a portable config is already in use, otherwise
/// the per-user directory. This is only reached when someone changes a
/// setting, and the answer is the same path [`resolve_location`] would have
/// read — so configuring LiteCap can never leave a second file behind.
pub fn write_location(
    exe_dir: &Path,
    user_config_root: Option<&Path>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let portable = exe_dir.join(CONFIG_FILE_NAME);
    if exists(&portable) {
        return Some(portable);
    }
    user_config_root.map(|root| root.join(APP_DIR_NAME).join(CONFIG_FILE_NAME))
}

fn strip_comment(line: &str) -> &str {
    match line.find('#') {
        Some(i) => &line[..i],
        None => line,
    }
}

fn unquote(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        if (first == b'"' || first == b'\'') && bytes[bytes.len() - 1] == first {
            return &value[1..value.len() - 1];
        }
    }
    value
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::Key;

    #[test]
    fn defaults_match_the_spec() {
        let c = Config::default();
        assert_eq!(c.capture_hotkey.to_string(), "Ctrl+Alt+A");
        assert!(c.show_confirmation);
        assert_eq!(c.overlay_dim_percent, 45);
    }

    #[test]
    fn parses_a_full_file() {
        let (c, w) = Config::parse(
            "# comment line\n\
             hotkey = \"Ctrl+Shift+4\"   # trailing comment\n\
             overlay_dim_percent = 30\n\
             show_confirmation = off\n\
             \n",
        );
        assert!(w.is_empty(), "unexpected warnings: {w:?}");
        assert_eq!(c.capture_hotkey.key, Key::Char('4'));
        assert_eq!(c.overlay_dim_percent, 30);
        assert!(!c.show_confirmation);
    }

    #[test]
    fn empty_file_yields_defaults() {
        assert_eq!(Config::parse("").0, Config::default());
    }

    /// A broken config must never take the hotkey down with it.
    #[test]
    fn bad_values_warn_and_keep_defaults() {
        let (c, w) = Config::parse(
            "hotkey = Ctrl+Alt\n\
             overlay_dim_percent = 900\n\
             show_confirmation = maybe\n\
             nonsense\n\
             unknown_key = 1\n",
        );
        assert_eq!(c, Config::default());
        assert_eq!(w.len(), 5);
        assert_eq!(w[0].line, 1);
        assert!(w[0].message.contains("no non-modifier key"));
        assert!(w[3].message.contains("expected `key = value`"));
        assert!(w[4].message.contains("unknown key"));
    }

    #[test]
    fn the_language_can_be_pinned_or_left_to_the_system() {
        assert_eq!(
            Config::parse("language = zh-Hant").0.language,
            Some(Language::TraditionalChinese)
        );
        assert_eq!(Config::parse("language = auto").0.language, None);
        assert_eq!(Config::default().language, None);

        let (config, warnings) = Config::parse("language = klingon");
        assert_eq!(config.language, None, "an unknown tag must not stick");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].message.contains("not one LiteCap has"));
    }

    #[test]
    fn accepts_single_quotes_and_no_quotes() {
        assert_eq!(
            Config::parse("hotkey = 'Ctrl+Alt+B'").0.capture_hotkey.key,
            Key::Char('B')
        );
        assert_eq!(
            Config::parse("HOTKEY = Ctrl+Alt+C").0.capture_hotkey.key,
            Key::Char('C')
        );
    }

    #[test]
    fn annotated_toml_reparses_to_the_same_config() {
        let c = Config {
            capture_hotkey: Hotkey::parse("Win+Shift+S").unwrap(),
            overlay_dim_percent: 10,
            show_confirmation: false,
            language: Some(Language::Japanese),
            transfer_enabled: true,
            show_tray_icon: false,
            check_for_updates: false,
        };
        let (round, warnings) = Config::parse(&c.to_annotated_toml());
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(round, c);
    }

    /// The one setting that can make LiteCap open a socket must be off in a
    /// file that does not mention it, and must survive a round trip.
    #[test]
    fn transfer_is_off_unless_the_file_says_otherwise() {
        assert!(!Config::default().transfer_enabled);
        assert!(!Config::parse("hotkey = \"Ctrl+Alt+A\"").0.transfer_enabled);
        assert!(Config::parse("transfer_enabled = true").0.transfer_enabled);
    }

    /// Hiding the icon is opt-in: an install that has never been told to
    /// hide it must never come up with no way in.
    #[test]
    fn the_status_icon_is_shown_unless_asked_otherwise() {
        assert!(Config::default().check_for_updates);
        assert!(!Config::parse("check_for_updates = false").0.check_for_updates);
        let (c, warnings) = Config::parse("check_for_updates = sometimes");
        assert!(
            c.check_for_updates,
            "a bad value must leave update checking on, not silently off"
        );
        assert_eq!(warnings.len(), 1);

        assert!(Config::default().show_tray_icon);
        assert!(!Config::parse("show_tray_icon = false").0.show_tray_icon);
        let (c, warnings) = Config::parse("show_tray_icon = perhaps");
        assert!(c.show_tray_icon, "a bad value must not hide the icon");
        assert_eq!(warnings.len(), 1);

        let (c, warnings) = Config::parse("transfer_enabled = maybe");
        assert!(!c.transfer_enabled, "a bad value must not enable it");
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn portable_config_beats_per_user() {
        let exe = Path::new("/apps/litecap");
        let roaming = Path::new("/users/me/AppData/Roaming");
        let both = |_: &Path| true;
        assert_eq!(
            resolve_location(exe, Some(roaming), &both),
            ConfigLocation::Portable(exe.join("litecap.toml"))
        );

        let only_per_user = |p: &Path| p.starts_with(roaming);
        assert_eq!(
            resolve_location(exe, Some(roaming), &only_per_user),
            ConfigLocation::PerUser(roaming.join("LiteCap").join("litecap.toml"))
        );
    }

    #[test]
    fn a_changed_setting_is_written_where_it_would_be_read() {
        let exe = Path::new("/apps/litecap");
        let roaming = Path::new("/users/me/config");

        // A portable file already exists: keep the install self-contained.
        assert_eq!(
            write_location(exe, Some(roaming), &|p: &Path| p.starts_with(exe)),
            Some(exe.join("litecap.toml"))
        );
        // Nothing exists yet: the per-user path, which is what would be read.
        assert_eq!(
            write_location(exe, Some(roaming), &|_| false),
            Some(roaming.join("LiteCap").join("litecap.toml"))
        );
        // Nowhere to put it.
        assert_eq!(write_location(exe, None, &|_| false), None);
    }

    #[test]
    fn no_file_means_defaults_and_no_path() {
        let loc = resolve_location(Path::new("/apps/litecap"), None, &|_| false);
        assert_eq!(loc, ConfigLocation::Defaults);
        assert!(loc.path().is_none());
    }
}
