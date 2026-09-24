//! The capture flow: hotkey to clipboard.
//!
//! Written against the [`Backend`] trait rather than any OS, so the rules that
//! matter most — *cancelling writes nothing*, *a capture never touches the
//! disk unless the user asked* — are covered by tests that run anywhere.

use std::path::PathBuf;

use litecap_core::geom::Rect;
use litecap_core::selection::size_label;
use litecap_core::Config;
use litecap_platform::{Backend, Result};

/// What one capture ended up doing. Also what the confirmation reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureReport {
    /// The user pressed Esc, right-clicked, or dragged nothing.
    Cancelled,
    /// Copied to the clipboard. Nothing was written to disk.
    Copied { region: Rect },
    /// Copied to the clipboard *and* written to a file the user chose.
    Saved { region: Rect, path: PathBuf },
    /// Left on the screen as a floating window. The clipboard is untouched:
    /// the user picked pinning instead of copying.
    Pinned { region: Rect },
    /// A colour was taken from the magnifier, and that ended the capture.
    ///
    /// Nothing was cropped and nothing was written: the clipboard holds the
    /// colour, which is the whole reason the session stopped here rather than
    /// carrying on towards an image that would replace it.
    ColourCopied { colour: String },
}

impl CaptureReport {
    /// The line shown in the brief confirmation, if there is one to show.
    pub fn confirmation(&self) -> Option<String> {
        match self {
            CaptureReport::Cancelled => None,
            CaptureReport::Copied { region } => Some(litecap_core::i18n::fill(
                litecap_core::i18n::current().confirm_copied,
                &[&size_label(*region)],
            )),
            // A pin is its own confirmation -- it is on the screen, under
            // the pointer. A toast on top of it would only be in the way.
            CaptureReport::Pinned { .. } => None,
            // The same line as a copied image, with the colour in place of the
            // size: what reached the clipboard is what the confirmation says.
            CaptureReport::ColourCopied { colour } => Some(litecap_core::i18n::fill(
                litecap_core::i18n::current().confirm_copied,
                &[colour],
            )),
            CaptureReport::Saved { path, .. } => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".to_string());
                Some(litecap_core::i18n::fill(
                    litecap_core::i18n::current().confirm_saved,
                    &[&name],
                ))
            }
        }
    }

    pub fn region(&self) -> Option<Rect> {
        match self {
            // No region means the confirmation is centred on the primary
            // screen. A colour has no rectangle to sit beside, and the
            // magnifier it was taken from is already gone.
            CaptureReport::Cancelled | CaptureReport::ColourCopied { .. } => None,
            CaptureReport::Copied { region }
            | CaptureReport::Saved { region, .. }
            | CaptureReport::Pinned { region } => Some(*region),
        }
    }
}

/// Run one capture from start to finish.
///
/// Order matters: the desktop is frozen *before* the overlay is shown, so the
/// overlay can never appear in the image, and the clipboard is written before
/// any dialog opens, so a slow "Save as" never delays the paste the user is
/// already reaching for.
pub fn perform(backend: &dyn Backend, config: &Config, save_mode: bool) -> Result<CaptureReport> {
    let desktop = backend.monitors()?;
    let frame = backend.capture_desktop(&desktop)?;

    // The frame is handed to the overlay, which owns it for the rest of the
    // capture: after annotation, only the overlay knows what the result should
    // look like, so it returns finished pixels rather than a region to crop.
    let outcome = backend.select_region(frame, &desktop, config, save_mode)?;
    let (Some(region), Some(cropped)) = (outcome.region, outcome.image) else {
        // A colour ends the session in place of an image, and the overlay has
        // already put it on the clipboard: there is nothing left to copy, and
        // copying anything here is exactly what must not happen.
        if let Some(colour) = outcome.colour {
            return Ok(CaptureReport::ColourCopied { colour });
        }
        // Cancelled: nothing touches the clipboard or the filesystem.
        return Ok(CaptureReport::Cancelled);
    };

    // Pinning is the one ending that does not go to the clipboard. Whatever
    // the user had copied before is still there, which is the point: they
    // asked to put this on the screen, not to take the clipboard away.
    if outcome.pin_requested {
        backend.pin_image(cropped, region)?;
        return Ok(CaptureReport::Pinned { region });
    }

    backend.copy_image(&cropped)?;

    // The clipboard first, always: a delivery panel must never delay the
    // paste the user is already reaching for.
    if outcome.deliver_requested {
        let png = cropped
            .to_png()
            .map_err(litecap_platform::PlatformError::Image)?;
        let suggested = backend.now().suggested_file_name();
        backend.deliver(&png, &suggested)?;
    }

    if !outcome.save_requested {
        return Ok(CaptureReport::Copied { region });
    }

    let suggested = backend.now().suggested_file_name();
    match backend.ask_save_path(&suggested)? {
        // The user cancelled the dialog: the clipboard copy still stands, and
        // still nothing was written.
        None => Ok(CaptureReport::Copied { region }),
        Some(path) => {
            let png = cropped
                .to_png()
                .map_err(litecap_platform::PlatformError::Image)?;
            std::fs::write(&path, png)?;
            Ok(CaptureReport::Saved { region, path })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::RefCell;
    use std::path::Path;

    use litecap_core::frame::{Frame, Tile};
    use litecap_core::geom::{Monitor, VirtualDesktop};
    use litecap_core::image::Bgra8;
    use litecap_platform::{Event, Flow, OverlayOutcome, WallClock};

    /// A backend that records what the flow asked it to do.
    struct FakeBackend {
        desktop: VirtualDesktop,
        outcome: FakeOutcome,
        save_path: Option<PathBuf>,
        copied: RefCell<Vec<(u32, u32)>>,
        save_prompts: RefCell<Vec<String>>,
        pinned: RefCell<Vec<(Rect, u32, u32)>>,
    }

    impl FakeBackend {
        fn new(outcome: FakeOutcome) -> Self {
            Self {
                desktop: VirtualDesktop::new(vec![
                    Monitor {
                        id: 1,
                        bounds: Rect::new(0, 0, 800, 600),
                        scale_percent: 100,
                        pixel_scale_percent: 100,
                        is_primary: true,
                    },
                    // Deliberately to the left of the primary: negative
                    // coordinates are where cropping goes wrong.
                    Monitor {
                        id: 2,
                        bounds: Rect::new(-640, 0, 640, 600),
                        scale_percent: 150,
                        // A Retina-style display, so the flow is exercised
                        // against a frame whose densities differ.
                        pixel_scale_percent: 200,
                        is_primary: false,
                    },
                ]),
                outcome,
                save_path: None,
                copied: RefCell::new(Vec::new()),
                save_prompts: RefCell::new(Vec::new()),
                pinned: RefCell::new(Vec::new()),
            }
        }
    }

    impl Backend for FakeBackend {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn prepare(&self) -> Result<()> {
            Ok(())
        }
        fn claim_single_instance(&self) -> Result<bool> {
            Ok(true)
        }
        fn monitors(&self) -> Result<VirtualDesktop> {
            Ok(self.desktop.clone())
        }
        fn capture_desktop(&self, desktop: &VirtualDesktop) -> Result<Frame> {
            let tiles = desktop
                .monitors
                .iter()
                .map(|m| {
                    let (w, h) = m.pixel_size();
                    Tile {
                        bounds: m.bounds,
                        pixel_scale_percent: m.pixel_scale_percent,
                        image: Bgra8::black(w, h).unwrap(),
                    }
                })
                .collect();
            Ok(Frame::new(tiles))
        }
        fn select_region(
            &self,
            frame: Frame,
            _: &VirtualDesktop,
            _: &Config,
            _: bool,
        ) -> Result<OverlayOutcome> {
            Ok(OverlayOutcome {
                region: self.outcome.region,
                save_requested: self.outcome.save_requested,
                deliver_requested: false,
                pin_requested: self.outcome.pin_requested,
                image: self.outcome.region.and_then(|r| frame.crop(r)),
                colour: self.outcome.colour.clone(),
            })
        }
        fn copy_image(&self, image: &Bgra8) -> Result<()> {
            self.copied
                .borrow_mut()
                .push((image.width(), image.height()));
            Ok(())
        }
        fn pin_image(&self, image: Bgra8, at: Rect) -> Result<()> {
            self.pinned
                .borrow_mut()
                .push((at, image.width(), image.height()));
            Ok(())
        }
        fn ask_save_path(&self, suggested: &str) -> Result<Option<PathBuf>> {
            self.save_prompts.borrow_mut().push(suggested.to_string());
            Ok(self.save_path.clone())
        }
        fn confirm(&self, _: &str, _: Option<Rect>) -> Result<()> {
            Ok(())
        }
        fn message_box(&self, _: &str, _: &str) -> Result<()> {
            Ok(())
        }
        fn now(&self) -> WallClock {
            WallClock::from_unix_utc(1_788_870_896)
        }
        fn run_event_loop(&self, _: &Config, _: &mut dyn FnMut(Event) -> Flow) -> Result<()> {
            Ok(())
        }
    }

    /// The parts of an outcome a test cares about; `OverlayOutcome` itself
    /// carries an image and so cannot be copied.
    #[derive(Debug, Clone, Default)]
    struct FakeOutcome {
        region: Option<Rect>,
        save_requested: bool,
        pin_requested: bool,
        colour: Option<String>,
    }

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("litecap-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn pinning_puts_it_on_the_screen_and_leaves_the_clipboard_alone() {
        let region = Rect::new(10, 20, 300, 200);
        let backend = FakeBackend::new(FakeOutcome {
            region: Some(region),
            pin_requested: true,
            ..Default::default()
        });
        let report = perform(&backend, &Config::default(), false).unwrap();

        assert_eq!(report, CaptureReport::Pinned { region });
        assert_eq!(backend.pinned.borrow().len(), 1, "nothing was pinned");
        assert_eq!(backend.pinned.borrow()[0].0, region, "pinned in the wrong place");
        // The two rules this ending exists to keep.
        assert!(
            backend.copied.borrow().is_empty(),
            "pinning took the clipboard away"
        );
        assert!(backend.save_prompts.borrow().is_empty(), "a dialog opened");
        // The pin is on the screen; a toast on top of it says nothing new.
        assert!(report.confirmation().is_none());
    }

    #[test]
    fn a_pin_carries_the_pixels_the_region_was_cut_from() {
        // The left-hand monitor is Retina in this fixture, so a pin taken
        // there must hand over the denser image, not a region-sized one.
        let region = Rect::new(-400, 100, 200, 150);
        let backend = FakeBackend::new(FakeOutcome {
            region: Some(region),
            pin_requested: true,
            ..Default::default()
        });
        perform(&backend, &Config::default(), false).unwrap();
        let (at, w, h) = backend.pinned.borrow()[0];
        assert_eq!(at, region);
        assert_eq!(
            (w, h),
            (400, 300),
            "a Retina pin must keep its extra pixels"
        );
    }

    #[test]
    fn cancelling_writes_nothing_anywhere() {
        let backend = FakeBackend::new(FakeOutcome::default());
        let report = perform(&backend, &Config::default(), false).unwrap();
        assert_eq!(report, CaptureReport::Cancelled);
        assert!(backend.copied.borrow().is_empty(), "clipboard was touched");
        assert!(backend.save_prompts.borrow().is_empty(), "a dialog opened");
        assert!(report.confirmation().is_none());
    }

    #[test]
    fn a_capture_copies_and_leaves_no_file() {
        let region = Rect::new(100, 50, 320, 240);
        let backend = FakeBackend::new(FakeOutcome {
            region: Some(region),
            save_requested: false,
            pin_requested: false,
            colour: None,
        });
        let report = perform(&backend, &Config::default(), false).unwrap();
        assert_eq!(report, CaptureReport::Copied { region });
        assert_eq!(*backend.copied.borrow(), vec![(320, 240)]);
        // The default path must never open a file dialog or write a file.
        assert!(backend.save_prompts.borrow().is_empty());
        assert_eq!(report.confirmation().unwrap(), "Copied  320 × 240");
    }

    /// The regression this whole coordinate design exists to prevent: a region
    /// on the monitor left of the primary must crop the right pixels — and
    /// because that monitor is Retina, at twice the resolution.
    #[test]
    fn a_region_at_negative_coordinates_crops_at_native_density() {
        let region = Rect::new(-600, 20, 200, 100);
        let backend = FakeBackend::new(FakeOutcome {
            region: Some(region),
            save_requested: false,
            pin_requested: false,
            colour: None,
        });
        perform(&backend, &Config::default(), false).unwrap();
        assert_eq!(*backend.copied.borrow(), vec![(400, 200)]);
    }

    #[test]
    fn save_mode_writes_exactly_one_png_where_the_user_chose() {
        let path = temp_path("saved.png");
        let _ = std::fs::remove_file(&path);
        let region = Rect::new(0, 0, 64, 48);
        let mut backend = FakeBackend::new(FakeOutcome {
            region: Some(region),
            save_requested: true,
            pin_requested: false,
            colour: None,
        });
        backend.save_path = Some(path.clone());

        let report = perform(&backend, &Config::default(), true).unwrap();
        assert_eq!(
            report,
            CaptureReport::Saved {
                region,
                path: path.clone()
            }
        );
        // The clipboard copy happens regardless of the save.
        assert_eq!(*backend.copied.borrow(), vec![(64, 48)]);
        assert_eq!(
            backend.save_prompts.borrow()[0],
            "LiteCap 2026-09-08 12-34-56.png"
        );

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn cancelling_the_save_dialog_still_leaves_the_clipboard_copy() {
        let region = Rect::new(10, 10, 100, 100);
        let backend = FakeBackend::new(FakeOutcome {
            region: Some(region),
            save_requested: true,
            pin_requested: false,
            colour: None,
        });
        // save_path stays None: the user pressed Cancel.
        let report = perform(&backend, &Config::default(), true).unwrap();
        assert_eq!(report, CaptureReport::Copied { region });
        assert_eq!(*backend.copied.borrow(), vec![(100, 100)]);
    }

    /// Taking a colour is the one ending that must leave the clipboard exactly
    /// as the overlay left it: the colour is already there, and an image
    /// copied on the way out would be the bug this ending exists to prevent.
    #[test]
    fn a_colour_ends_the_capture_without_copying_an_image() {
        let backend = FakeBackend::new(FakeOutcome {
            region: None,
            save_requested: true,
            pin_requested: false,
            colour: Some("#3A7BD5".to_string()),
        });
        let report = perform(&backend, &Config::default(), true).unwrap();
        assert_eq!(
            report,
            CaptureReport::ColourCopied {
                colour: "#3A7BD5".to_string()
            }
        );
        assert!(backend.copied.borrow().is_empty());
        assert!(backend.save_prompts.borrow().is_empty());
    }

    #[test]
    fn the_confirmation_for_a_colour_says_which_colour() {
        let report = CaptureReport::ColourCopied {
            colour: "#3A7BD5".to_string(),
        };
        assert_eq!(report.confirmation().unwrap(), "Copied  #3A7BD5");
        assert_eq!(report.region(), None, "a colour has no rectangle");
    }

    #[test]
    fn confirmation_for_a_saved_file_names_the_file() {
        let report = CaptureReport::Saved {
            region: Rect::new(0, 0, 10, 10),
            path: Path::new("/tmp/LiteCap 2026-09-08 12-34-56.png").to_path_buf(),
        };
        assert_eq!(
            report.confirmation().unwrap(),
            "Copied and saved  LiteCap 2026-09-08 12-34-56.png"
        );
    }
}
