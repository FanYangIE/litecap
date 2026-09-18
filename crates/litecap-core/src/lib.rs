//! LiteCap's platform-independent core.
//!
//! Everything here is pure logic: geometry on the virtual desktop, the
//! selection state machine, pixel buffers and their encodings, and config
//! parsing. It contains no `unsafe`, no I/O, and no OS calls, so it builds and
//! is tested on every host — including the parts that only ever run on Windows.
//!
//! Platform code lives in `litecap-platform`; wiring and UI live in `litecap-app`.

pub mod annotate;
pub mod beautify;
pub mod config;
pub mod editor;
pub mod frame;
pub mod geom;
pub mod hotkey;
pub mod i18n;
pub mod icon;
pub mod image;
pub mod loupe;
pub mod pin;
pub mod qr;
pub mod selection;
pub mod toolbar;
pub mod transfer;
pub mod update;

pub use config::{Config, ConfigLocation};
pub use frame::{Frame, Tile};
pub use geom::{Monitor, Point, Rect, VirtualDesktop};
pub use hotkey::Hotkey;
pub use image::{Bgra8, ImageError};
pub use selection::{Outcome, Selection};

/// Product name shown in the tray tooltip and dialogs.
pub const APP_NAME: &str = "LiteCap";

/// Version, taken from the crate manifest.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where the product lives. Shown in the About box as a link, so a user who
/// wants the documentation, the checksums or a newer build can just click.
///
/// The scheme is part of it: a bare host is not something a dialog can hand
/// to a browser, and it is not what a person can copy out and paste either.
pub const HOMEPAGE: &str = "https://litecap.app";
