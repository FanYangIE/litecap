//! Stub backend for platforms LiteCap has not been ported to yet.
//!
//! It exists so the workspace builds and the core test-suite runs on any host
//! (a Windows-only tree would be untestable from a Mac or a Linux CI runner),
//! and so the shape of a future macOS/Linux port is already visible: implement
//! this trait, nothing else moves.

use std::path::PathBuf;

use litecap_core::frame::Frame;
use litecap_core::geom::{Rect, VirtualDesktop};
use litecap_core::Config;

use crate::{Backend, Event, Flow, OverlayOutcome, PlatformError, Result, WallClock};

pub struct UnsupportedBackend;

const WHY: &str = if cfg!(target_os = "macos") {
    "macOS"
} else if cfg!(target_os = "linux") {
    "Linux"
} else {
    "this platform"
};

fn no() -> PlatformError {
    PlatformError::Unsupported(WHY)
}

impl Backend for UnsupportedBackend {
    fn name(&self) -> &'static str {
        "unsupported"
    }
    fn prepare(&self) -> Result<()> {
        Err(no())
    }
    fn claim_single_instance(&self) -> Result<bool> {
        Err(no())
    }
    fn monitors(&self) -> Result<VirtualDesktop> {
        Err(no())
    }
    fn capture_desktop(&self, _: &VirtualDesktop) -> Result<Frame> {
        Err(no())
    }
    fn select_region(
        &self,
        _: Frame,
        _: &VirtualDesktop,
        _: &Config,
        _: bool,
    ) -> Result<OverlayOutcome> {
        Err(no())
    }
    fn copy_image(&self, _: &litecap_core::image::Bgra8) -> Result<()> {
        Err(no())
    }
    fn ask_save_path(&self, _: &str) -> Result<Option<PathBuf>> {
        Err(no())
    }
    fn confirm(&self, _: &str, _: Option<Rect>) -> Result<()> {
        Err(no())
    }
    fn message_box(&self, _: &str, _: &str) -> Result<()> {
        Err(no())
    }
    fn now(&self) -> WallClock {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        WallClock::from_unix_utc(secs)
    }
    fn run_event_loop(&self, _: &Config, _: &mut dyn FnMut(Event) -> Flow) -> Result<()> {
        Err(no())
    }
}
