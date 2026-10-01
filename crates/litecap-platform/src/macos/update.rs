//! Fetching and installing a release, on macOS.
//!
//! The network side is `NSURLSession`: the system's own HTTP and TLS stack,
//! kept up to date by Apple and with no new crate in LiteCap's dependency tree.
//!
//! The install side is the dangerous part, so it is paranoid in one specific
//! way that only this layer can be: **the replacement must be signed by the
//! same certificate as the copy that is running.** Without that check, a
//! release that verified against the update key could still be a differently
//! signed application, which on macOS is a different application — it would
//! lose the Screen Recording permission, and worse, it would mean the update
//! channel could swap LiteCap's identity out from under the user.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2_core_foundation::CFRunLoop;
use objc2_foundation::{NSBundle, NSData, NSError, NSString, NSURLResponse, NSURLSession, NSURL};

use crate::{PlatformError, Result};

/// Long enough for a slow connection, short enough that a wedged request does
/// not look like a hang.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Download a URL. Blocking, but the run loop keeps turning while it waits.
/// Runs in pools of its own: an update check is started from a handler
/// outside the tray loop's pool (see `pump` in mod.rs), and it runs now and
/// then for as long as LiteCap does. Without them the URL objects and the
/// task piled up with every check.
pub(crate) fn fetch(url: &str) -> Result<Vec<u8>> {
    let rx = objc2::rc::autoreleasepool(|_| start(url))?;
    match wait(&rx) {
        Some(Ok(bytes)) => Ok(bytes),
        Some(Err(message)) => Err(PlatformError::Network(message)),
        None => Err(PlatformError::Network("the request timed out".to_string())),
    }
}

/// Start the request; the receiver gets its result.
fn start(url: &str) -> Result<Receiver<std::result::Result<Vec<u8>, String>>> {
    let Some(url_object) = NSURL::URLWithString(&NSString::from_str(url)) else {
        return Err(PlatformError::Os {
            what: "the update URL is not a URL",
            code: 0,
        });
    };

    let (tx, rx) = mpsc::channel::<std::result::Result<Vec<u8>, String>>();
    let handler = RcBlock::new(
        move |data: *mut NSData, _response: *mut NSURLResponse, error: *mut NSError| {
            let result = if !error.is_null() {
                Err(unsafe { &*error }.localizedDescription().to_string())
            } else if data.is_null() {
                Err("the server returned nothing".to_string())
            } else {
                Ok(unsafe { &*data }.to_vec())
            };
            let _ = tx.send(result);
        },
    );

    let session = NSURLSession::sharedSession();
    let task = unsafe { session.dataTaskWithURL_completionHandler(&url_object, &handler) };
    task.resume();
    Ok(rx)
}

/// Wait for a completion handler without parking the main thread.
fn wait<T>(rx: &Receiver<T>) -> Option<T> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match rx.try_recv() {
            Ok(value) => return Some(value),
            Err(mpsc::TryRecvError::Disconnected) => return None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        if Instant::now() >= deadline {
            return None;
        }
        // A pool per turn, as the tray loop does it.
        objc2::rc::autoreleasepool(|_| unsafe {
            CFRunLoop::run_in_mode(objc2_core_foundation::kCFRunLoopDefaultMode, 0.02, true)
        });
    }
}

/// Replace this application with the one inside `dmg`, then relaunch.
///
/// Never returns on success: the process is asked to quit by the caller once
/// the swap has been staged.
pub(crate) fn install(dmg: &[u8]) -> Result<()> {
    let bundle = current_bundle()?;
    let requirement = designated_requirement(&bundle)?;

    let staging = std::env::temp_dir().join(format!("litecap-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let image = staging.join("LiteCap.dmg");
    std::fs::write(&image, dmg)?;

    let mount = staging.join("mount");
    std::fs::create_dir_all(&mount)?;
    run(
        "hdiutil",
        &[
            "attach",
            image.to_str().unwrap_or_default(),
            "-nobrowse",
            "-readonly",
            "-mountpoint",
            mount.to_str().unwrap_or_default(),
        ],
    )?;

    let result = (|| -> Result<()> {
        let new_app = mount.join("LiteCap.app");
        if !new_app.exists() {
            return Err(PlatformError::Os {
                what: "the disk image has no LiteCap.app in it",
                code: 0,
            });
        }

        // The check that matters: same identity, or this is not our update.
        let new_requirement = designated_requirement(&new_app)?;
        if new_requirement != requirement {
            return Err(PlatformError::Os {
                what: "the update is signed by a different certificate",
                code: 0,
            });
        }

        // Stage beside the installed copy, then swap, so a failure part-way
        // through cannot leave a half-written application behind.
        let staged = bundle.with_extension("app.incoming");
        let _ = std::fs::remove_dir_all(&staged);
        run(
            "ditto",
            &[
                new_app.to_str().unwrap_or_default(),
                staged.to_str().unwrap_or_default(),
            ],
        )?;

        let outgoing = bundle.with_extension("app.outgoing");
        let _ = std::fs::remove_dir_all(&outgoing);
        std::fs::rename(&bundle, &outgoing)?;
        if let Err(e) = std::fs::rename(&staged, &bundle) {
            // Put the old one back rather than leaving nothing installed.
            let _ = std::fs::rename(&outgoing, &bundle);
            return Err(PlatformError::Io(e));
        }
        let _ = std::fs::remove_dir_all(&outgoing);
        Ok(())
    })();

    let _ = run(
        "hdiutil",
        &["detach", mount.to_str().unwrap_or_default(), "-quiet"],
    );
    let _ = std::fs::remove_dir_all(&staging);
    result?;

    // Come back as the new version once this process is gone.
    let path = bundle.to_string_lossy().replace('\'', "'\\''");
    let _ = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!(
            "sleep 1; /usr/bin/open -n '{path}' --args --after-update"
        ))
        .spawn();
    Ok(())
}

fn current_bundle() -> Result<PathBuf> {
    let path = NSBundle::mainBundle().bundlePath().to_string();
    if path.ends_with(".app") {
        Ok(PathBuf::from(path))
    } else {
        Err(PlatformError::Os {
            what: "LiteCap is not running from an application bundle, so it cannot update itself",
            code: 0,
        })
    }
}

/// `codesign -d -r-` for a bundle, as a comparable string.
fn designated_requirement(app: &Path) -> Result<String> {
    let output = Command::new("/usr/bin/codesign")
        .args(["-d", "-r-", app.to_str().unwrap_or_default()])
        .output()?;
    let text = String::from_utf8_lossy(&output.stderr) + String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find_map(|line| line.strip_prefix("designated => "))
        .map(|line| line.trim().to_string())
        .ok_or(PlatformError::Os {
            what: "could not read an application's code signature",
            code: 0,
        })
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let status = Command::new(program).args(args).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(PlatformError::Os {
            what: "an update step failed",
            code: status.code().unwrap_or(-1) as u32,
        })
    }
}
