//! LiteCap — one shortcut. Capture, copy, continue.
//!
//! The binary is deliberately thin: read an optional config file, pick the
//! platform backend, and pump events. All the interesting behaviour lives in
//! `litecap-core` (pure logic) and `litecap-platform` (OS calls).
//!
//! Startup does not create a window, a file, a registry key, a service, a
//! scheduled task or a network connection. On a machine with no config file,
//! running LiteCap leaves no trace behind except the process itself.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod capture;
mod update;

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use litecap_core::config::{self, ConfigLocation};
use litecap_core::i18n::{self, Language};
use litecap_core::hotkey::Hotkey;
use litecap_core::{Config, APP_NAME, VERSION};
use litecap_platform::{Backend, Event, Flow};

fn main() -> std::process::ExitCode {
    let backend = litecap_platform::backend();

    match Cli::parse(std::env::args().skip(1)) {
        Cli::Run => run(backend.as_ref(), false),
        Cli::RunAfterUpdate => run(backend.as_ref(), true),
        Cli::Help => {
            show(backend.as_ref(), &format!("{APP_NAME} {VERSION}"), &help_text());
            std::process::ExitCode::SUCCESS
        }
        Cli::Version => {
            show(
                backend.as_ref(),
                APP_NAME,
                &format!("{APP_NAME} {VERSION} ({})", backend.name()),
            );
            std::process::ExitCode::SUCCESS
        }
        Cli::PrintConfig => {
            let (settings, _, _) = load_config();
            show(
                backend.as_ref(),
                "LiteCap configuration",
                &settings.to_annotated_toml(),
            );
            std::process::ExitCode::SUCCESS
        }
        Cli::ConfigPath => {
            let (_, location, _) = load_config();
            show(
                backend.as_ref(),
                "LiteCap configuration",
                &describe_location(&location),
            );
            std::process::ExitCode::SUCCESS
        }
        Cli::Diagnose => {
            let report = diagnose(backend.as_ref());
            show(backend.as_ref(), "LiteCap diagnostics", &report);
            std::process::ExitCode::SUCCESS
        }
        Cli::Unknown(arg) => {
            show(
                backend.as_ref(),
                APP_NAME,
                &format!("Unknown option `{arg}`.\n\n{}", help_text()),
            );
            std::process::ExitCode::from(2)
        }
    }
}

/// `--help`, in the vocabulary of the platform it is printed on.
///
/// Built rather than a `const` because the two platforms disagree about what
/// to call the place LiteCap lives and what is printed on the keys: a Mac has
/// no Alt key to press and no notification area to look in.
fn help_text() -> String {
    let home = if cfg!(target_os = "macos") {
        "the menu bar"
    } else {
        "the notification area"
    };
    let capture = Hotkey::default_capture().label();
    let (save, enter) = if cfg!(target_os = "macos") {
        ("\u{2318}S", "Return")
    } else {
        ("Ctrl+S", "Enter")
    };
    // Only the macOS backend answers the shortcut while the overlay is up.
    let second_press = if cfg!(target_os = "macos") {
        format!("\nPressing {capture} again while a capture is on screen cancels it.\n")
    } else {
        String::new()
    };
    format!(
        "\
One shortcut. Capture, copy, continue.

LiteCap runs in {home} with no main window. Its menu has
Settings…, where the capture shortcut and the language can be changed.

  {capture:<14} capture a region (configurable)
  {drag:<14} select; the size is shown while you drag
  {release:<14} the selection stays put and the mark-up tools appear
  {enter:<14} copy to the clipboard and close
  {save:<14} copy and open \"Save as\"
  {esc:<14} cancel; nothing is copied and nothing is written
{second_press}
Options:
  --print-config   show the current settings as a config file
  --config-path    show which config file is in use
  --diagnose       show the detected screens, scales and permissions
  --version        show the version
  --help           show this text

LiteCap does not upload screenshots and collects no data about how you use it.
It reaches the network to ask whether there is a newer version -- now and then
on its own, which you can turn off in Settings, and whenever you pick Check for
Updates -- and when you send a capture to a device on your own network. Asking
about a version fetches a small signed text file; like any HTTP client it sends
the version it is asking on behalf of, and nothing else about you.",
        drag = "drag",
        release = "release",
        esc = "Esc",
    )
}

enum Cli {
    Run,
    /// The relaunch that finishes a self-update.
    ///
    /// Not documented in `--help`: nobody types it. It exists because the
    /// copy that spawns this one is still running for a moment, and without
    /// it this process looks exactly like a user double-launching the app.
    RunAfterUpdate,
    Help,
    Version,
    PrintConfig,
    ConfigPath,
    Diagnose,
    Unknown(String),
}

impl Cli {
    /// LiteCap takes at most one flag; anything after the first is ignored, and
    /// no flag at all means "run".
    fn parse<I: Iterator<Item = String>>(mut args: I) -> Cli {
        let Some(arg) = args.next() else {
            return Cli::Run;
        };
        match arg.as_str() {
            "--help" | "-h" | "/?" => Cli::Help,
            "--version" | "-V" => Cli::Version,
            "--print-config" => Cli::PrintConfig,
            "--config-path" => Cli::ConfigPath,
            "--diagnose" => Cli::Diagnose,
            "--after-update" => Cli::RunAfterUpdate,
            other => Cli::Unknown(other.to_string()),
        }
    }
}

/// Claim the single-instance slot, waiting for the previous copy when this
/// process is the one finishing an update.
///
/// The updater spawns the new version and only then quits, so for a moment
/// there are two. Giving up immediately leaves the old executable running
/// against a new file on disk: the update looks like it worked and nothing
/// changed until the next manual restart.
fn claim_instance(backend: &dyn Backend, after_update: bool) -> litecap_platform::Result<bool> {
    let mut claimed = backend.claim_single_instance()?;
    if claimed || !after_update {
        return Ok(claimed);
    }
    // Twenty seconds is far longer than a quit takes -- the old copy now goes
    // away without waiting for anyone to dismiss anything -- and still
    // bounded, so a wedged predecessor cannot hang this process forever.
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        claimed = backend.claim_single_instance()?;
        if claimed {
            break;
        }
    }
    Ok(claimed)
}

fn run(backend: &dyn Backend, after_update: bool) -> std::process::ExitCode {
    if let Err(e) = backend.prepare() {
        show(backend, APP_NAME, &format!("LiteCap cannot start: {e}"));
        return std::process::ExitCode::FAILURE;
    }

    match claim_instance(backend, after_update) {
        // Another copy already owns the hotkey. Quietly handing over used to
        // be enough; with the status icon hidden, launching again is the only
        // route back to Settings, so tell the running copy to show itself.
        //
        // Except after an update, where the copy still holding the claim is
        // the one that spawned this process and is on its way out. Nudging it
        // would pop its Settings window and leave the old version running --
        // which is exactly what a user reported: "I clicked install and the
        // Settings window appeared".
        //
        // Reaching here means the predecessor outlived the twenty seconds it
        // is given, which should not happen -- but it did, on Windows, and the
        // silence was the worst part of it: the new version vanished without a
        // word, the old one carried on, and the update looked like it had done
        // nothing at all. Saying so costs one dialog in a case that is already
        // wrong, and turns an invisible failure into an instruction.
        Ok(false) if after_update => {
            show(backend, APP_NAME, i18n::current().update_predecessor_stuck);
            return std::process::ExitCode::SUCCESS;
        }
        Ok(false) => {
            backend.nudge_running_instance();
            return std::process::ExitCode::SUCCESS;
        }
        Ok(true) => {}
        Err(e) => {
            show(backend, APP_NAME, &format!("LiteCap cannot start: {e}"));
            return std::process::ExitCode::FAILURE;
        }
    }

    let (settings, location, warnings) = load_config();
    // Decide the language before anything is shown: an explicit setting wins,
    // otherwise the platform's ordered preferences, otherwise English.
    i18n::use_language(match settings.language {
        Some(language) => language,
        None => {
            let tags = backend.preferred_languages();
            let refs: Vec<&str> = tags.iter().map(String::as_str).collect();
            Language::preferred(&refs)
        }
    });

    if !warnings.is_empty() {
        let detail = warnings
            .iter()
            .map(|w| format!("  {w}"))
            .collect::<Vec<_>>()
            .join("\n");
        let _ = backend.message_box(
            APP_NAME,
            &format!(
                "{}\n\n{detail}\n\n{}",
                i18n::current().error_config_ignored,
                describe_location(&location)
            ),
        );
    }

    // Settings can change while the loop runs, so the live copy sits behind a
    // cell the handler can write. The loop keeps the copy it started with,
    // which is only used to install the hotkey and label the menu — both of
    // which the backend redoes itself when a setting changes.
    let initial = settings.clone();
    let settings = RefCell::new(settings);

    // Set once an update has been installed, from which point this process is
    // only on its way out.
    //
    // A user pressed "Check for Updates" twice: the first one installed 0.9.14
    // and asked the loop to quit, the second arrived before the quit had taken
    // effect and started the whole thing over. The second attempt then failed
    // on the leftover the first one had just made -- "removing the previous
    // .old executable failed (os error 5)" -- and left the old copy running.
    // Whatever kept the first quit from landing, a second install had nothing
    // to gain: the new version is already on disk and already spawned.
    let handing_over = std::cell::Cell::new(false);

    // The capture shortcut pressed while a modal window of ours is open. The
    // settings are cloned out rather than borrowed across the capture, and a
    // capture is skipped rather than panicking if they are being written.
    let capture_in_modal = || {
        let Ok(current) = settings.try_borrow().map(|s| s.clone()) else {
            return;
        };
        handle_capture(backend, &current, false);
    };

    let result = backend.run_event_loop_with_modal_capture(&initial, &mut |event| match event {
        Event::Capture => {
            handle_capture(backend, &settings.borrow(), false);
            Flow::Continue
        }
        Event::CaptureAndSave => {
            handle_capture(backend, &settings.borrow(), true);
            Flow::Continue
        }
        Event::About => {
            let text = about_text(backend, &settings.borrow(), &location);
            let _ = backend.show_about(&text, litecap_core::HOMEPAGE);
            Flow::Continue
        }
        Event::OpenSettings => {
            // The borrow is released before the window opens: it runs a modal
            // loop, and a capture from the menu behind it would borrow again.
            let current = settings.borrow().clone();
            match backend.show_settings(&current) {
                Ok(Some(updated)) => {
                    if let Err(e) = save_config(&updated) {
                        let _ = backend.message_box(
                            APP_NAME,
                            &i18n::fill(i18n::current().error_config_save, &[&e.to_string()]),
                        );
                    }
                    *settings.borrow_mut() = updated;
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = backend.report_error(&e);
                }
            }
            Flow::Continue
        }
        // Same reasoning as the menu item: once the handover has started,
        // the scheduled check has nothing left to do either.
        Event::UpdateCheckDue if handing_over.get() => Flow::Quit,
        Event::UpdateCheckDue => {
            // The setting is read here rather than in the event loop that
            // raised this, so turning it off in Settings takes effect on the
            // very next check instead of at the next launch.
            if settings.borrow().check_for_updates {
                if let Some(version) = update::quietly(backend) {
                    backend.note_update(Some(&version));
                }
            }
            Flow::Continue
        }
        Event::CheckForUpdates => {
            if handing_over.get() {
                return Flow::Quit;
            }
            if update::check_and_offer(backend) {
                // The new version is already running and waiting for this
                // process to release the single-instance claim.
                handing_over.set(true);
                Flow::Quit
            } else {
                Flow::Continue
            }
        }
        Event::Quit => Flow::Quit,
    }, &capture_in_modal);

    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            show(backend, APP_NAME, &format!("LiteCap stopped: {e}"));
            std::process::ExitCode::FAILURE
        }
    }
}

fn handle_capture(backend: &dyn Backend, settings: &Config, save_mode: bool) {
    match capture::perform(backend, settings, save_mode) {
        Ok(report) => {
            if settings.show_confirmation {
                if let Some(text) = report.confirmation() {
                    let _ = backend.confirm(&text, report.region());
                }
            }
        }
        Err(e) => {
            // The backend knows which remedies it can offer for this failure.
            let _ = backend.report_error(&e);
        }
    }
}

/// Write the settings the user just changed.
///
/// This is the *only* place LiteCap creates a file of its own, and it happens
/// solely because someone changed a setting — never at launch, never on a
/// timer. The file is the same one `--config-path` names, so uninstalling
/// stays a matter of deleting one directory.
fn save_config(settings: &Config) -> std::io::Result<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let path = config::write_location(&exe_dir, user_config_root().as_deref(), &|p| p.exists())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no writable configuration directory",
            )
        })?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, settings.to_annotated_toml())?;
    Ok(path)
}

/// Read the optional config file. Never creates it.
fn load_config() -> (Config, ConfigLocation, Vec<config::ConfigWarning>) {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let user_root = user_config_root();

    let location = config::resolve_location(&exe_dir, user_root.as_deref(), &|p| p.exists());
    match location
        .path()
        .and_then(|p| std::fs::read_to_string(p).ok())
    {
        Some(text) => {
            let (settings, warnings) = Config::parse(&text);
            (settings, location, warnings)
        }
        None => (Config::default(), ConfigLocation::Defaults, Vec::new()),
    }
}

/// `%APPDATA%` on Windows, `$XDG_CONFIG_HOME` (or `~/.config`) elsewhere.
fn user_config_root() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(PathBuf::from);
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

fn describe_location(location: &ConfigLocation) -> String {
    let strings = i18n::current();
    match location {
        ConfigLocation::Portable(p) | ConfigLocation::PerUser(p) => {
            i18n::fill(strings.about_config_at, &[&p.display().to_string()])
        }
        ConfigLocation::Defaults => strings.about_no_config.to_string(),
    }
}

/// The About box: what LiteCap is, the one key that starts it, and where to
/// find the rest.
///
/// Four short lines, because that is the whole job. Three things have been
/// taken out of it over time, each for the same reason — a dialog that
/// describes the application is not a place to file everything true about it:
///
/// * `backend.notes()`, which showed the bundle identifier and a count of
///   snappable windows. Untranslated debug output; it belongs to `--diagnose`.
/// * The config file's path. Also troubleshooting, and Settings now covers
///   what people actually wanted from it.
/// * The privacy paragraph. Three lines of prose in a small dialog; the
///   website carries it in full, which is why the address is here instead.
///   `Catalog::privacy_note` is kept rather than deleted — nineteen
///   translations are expensive to recreate and cheap to leave in place.
///
/// The address is not in here. It is a link, and only the backend knows how
/// to make one, so it is passed to [`Backend::show_about`] alongside this.
fn about_text(_backend: &dyn Backend, settings: &Config, _location: &ConfigLocation) -> String {
    let strings = i18n::current();
    format!(
        "{APP_NAME} {VERSION}\n\
         {tagline}\n\n\
         {hotkey}",
        tagline = strings.tagline,
        hotkey = i18n::fill(strings.about_hotkey, &[&settings.capture_hotkey.label()]),
    )
}

/// A report of what LiteCap can see: the exact numbers behind the screen layout,
/// which is the only practical way to check multi-monitor and mixed-DPI
/// behaviour without taking a screenshot of the thing being tested.
fn diagnose(backend: &dyn Backend) -> String {
    let mut out = format!("{APP_NAME} {VERSION} ({})\n", backend.name());

    if let Err(e) = backend.prepare() {
        out.push_str(&format!("\nprepare() failed: {e}\n"));
    }
    // Asked of the backend rather than printed unconditionally: the caveat
    // below is about how *macOS* attributes a permission to the responsible
    // process, and it was being printed on Windows, which has no such
    // permission and no such attribution.
    if let Some(caveat) = backend.diagnostic_caveat() {
        out.push_str(caveat);
        out.push('\n');
    }
    for note in backend.notes() {
        out.push_str(&format!("{note}\n"));
    }

    let (settings, location, warnings) = load_config();
    out.push_str(&format!("\nCapture hotkey: {}\n", settings.capture_hotkey));
    out.push_str(&format!("{}\n", describe_location(&location)));
    for warning in &warnings {
        out.push_str(&format!("  config {warning}\n"));
    }

    match backend.monitors() {
        Err(e) => out.push_str(&format!("\nScreens could not be read: {e}\n")),
        Ok(desktop) => {
            out.push_str(&format!(
                "\nVirtual desktop: {:?}\n{} screen(s), in desktop units:\n",
                desktop.bounds(),
                desktop.monitors.len()
            ));
            for monitor in &desktop.monitors {
                let (pw, ph) = monitor.pixel_size();
                out.push_str(&format!(
                    "  {}{:>6},{:<6} {:>5}x{:<5} units   {pw}x{ph} px   ui {}%   pixels {}%\n",
                    if monitor.is_primary { "*" } else { " " },
                    monitor.bounds.x,
                    monitor.bounds.y,
                    monitor.bounds.width,
                    monitor.bounds.height,
                    monitor.scale_percent,
                    monitor.pixel_scale_percent,
                ));
            }
            out.push_str("  (* = primary; the desktop origin is its top-left corner)\n");

            // Actually take a frame. The permission preflight has been caught
            // reporting success while the capture came back as a bare desktop,
            // so the only trustworthy check is the capture itself.
            out.push_str("\nCapture test:\n");
            match backend.capture_desktop(&desktop) {
                Ok(frame) => {
                    for tile in frame.tiles() {
                        out.push_str(&format!(
                            "  ok  {:>5}x{:<5} units -> {}x{} px at {}%\n",
                            tile.bounds.width,
                            tile.bounds.height,
                            tile.image.width(),
                            tile.image.height(),
                            tile.pixel_scale_percent,
                        ));
                    }
                }
                Err(e) => out.push_str(&format!("  FAILED: {e}\n")),
            }
        }
    }
    out
}

/// Print the output of a command-line flag.
///
/// Always to stdout, never a dialog. LiteCap is a GUI process, so an earlier
/// version popped a message box when stdout was not a terminal — reasoning
/// that a double-clicked app has nowhere to print. But Finder cannot pass
/// arguments to an app, so these flags only ever arrive from a shell or a
/// script; the dialog could only ever appear where nobody wanted it, and in a
/// script it blocked forever waiting for a click.
fn show(_backend: &dyn Backend, _title: &str, text: &str) {
    println!("{text}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn no_arguments_runs_the_tray_app() {
        assert!(matches!(parse(&[]), Cli::Run));
    }

    #[test]
    fn recognises_its_flags() {
        assert!(matches!(parse(&["--help"]), Cli::Help));
        assert!(matches!(parse(&["-h"]), Cli::Help));
        assert!(matches!(parse(&["--version"]), Cli::Version));
        assert!(matches!(parse(&["--print-config"]), Cli::PrintConfig));
        assert!(matches!(parse(&["--config-path"]), Cli::ConfigPath));
        assert!(matches!(parse(&["--diagnose"]), Cli::Diagnose));
    }

    #[test]
    fn rejects_unknown_flags_instead_of_silently_running() {
        match parse(&["--upload"]) {
            Cli::Unknown(a) => assert_eq!(a, "--upload"),
            _ => panic!("unknown flag was accepted"),
        }
    }

    #[test]
    fn describe_location_says_nothing_was_written_by_default() {
        let text = describe_location(&ConfigLocation::Defaults);
        assert!(text.contains("written nothing"));
    }

    /// The about box must state the privacy position *accurately*. This test
    /// used to assert "does not connect to the network", which stopped being
    /// The About box is four lines, and each one earns its place: what this
    /// is, what it does, the key that starts it, and — added by the backend
    /// as a link — where to find the rest.
    ///
    /// The negative assertions matter as much as the positive ones. An
    /// earlier version of this test locked in "does not connect to the
    /// network", which stopped being true the day update checks landed and
    /// was still being asserted months later — a test can lock in a lie as
    /// easily as a truth. So this one checks that the things deliberately
    /// removed have stayed removed, rather than that a paragraph is present.
    #[test]
    fn about_says_the_three_things_and_nothing_it_was_trimmed_of() {
        let backend = litecap_platform::backend();
        let text = about_text(
            backend.as_ref(),
            &Config::default(),
            &ConfigLocation::Defaults,
        );

        assert!(text.contains(litecap_core::APP_NAME), "{text}");
        assert!(text.contains(litecap_core::VERSION), "{text}");
        assert!(text.contains(i18n::current().tagline), "{text}");
        assert!(
            text.contains(&Hotkey::default_capture().label()),
            "the one key that starts it: {text}"
        );
        // The address is rendered by the backend as a clickable link, so it
        // is deliberately absent here; what this can check is that what gets
        // handed over is something a browser will actually take.
        assert!(
            !text.contains(litecap_core::HOMEPAGE),
            "the address is the backend's to draw: {text}"
        );
        assert!(
            litecap_core::HOMEPAGE.starts_with("https://"),
            "a dialog cannot open a bare host: {}",
            litecap_core::HOMEPAGE
        );

        // Trimmed on purpose: diagnostics and prose both have better homes.
        assert!(
            !text.contains("No config file"),
            "the config path is troubleshooting, not a description: {text}"
        );
        assert!(
            !text.contains("does not upload screenshots"),
            "the privacy paragraph belongs on the website: {text}"
        );
        assert!(
            !text.contains("does not connect to the network"),
            "LiteCap does reach the network for updates and local delivery: {text}"
        );

        // Short enough to read at a glance, which is the point of the trim.
        assert_eq!(
            text.lines().count(),
            4,
            "expected three lines and a gap, with the link added by the backend: {text}"
        );
    }

    /// The relaunch flag has to be recognised — an unknown option makes the
    /// replacement print usage and exit, which is a self-update that silently
    /// does nothing — and it has to stay out of `--help`, because it is not
    /// something a person ever types.
    #[test]
    fn the_relaunch_flag_is_accepted_but_not_advertised() {
        assert!(matches!(
            Cli::parse(["--after-update".to_string()].into_iter()),
            Cli::RunAfterUpdate
        ));
        assert!(matches!(
            Cli::parse(std::iter::empty()),
            Cli::Run
        ));
        assert!(!help_text().contains("after-update"));
    }

    #[test]
    fn help_documents_every_default_key() {
        let help = help_text();
        let keys: [&str; 3] = if cfg!(target_os = "macos") {
            ["\u{2303}\u{2325}A", "\u{2318}S", "Esc"]
        } else {
            ["Ctrl+Alt+A", "Ctrl+S", "Esc"]
        };
        for key in keys {
            assert!(help.contains(key), "help text is missing {key}");
        }
    }
}
