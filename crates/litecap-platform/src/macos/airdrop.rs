//! AirDrop, which is the right answer between Apple devices.
//!
//! It is already installed, already encrypted, already peer-to-peer, and works
//! with no network at all. LiteCap asks for *that one service* rather than
//! opening the whole share sheet: the sheet would put Mail and Messages — and
//! therefore the internet — one click away inside a feature that says it is
//! local.
//!
//! The image is handed over as an `NSImage`, so nothing is written to disk.
//! The cost is the file name: AirDrop names an image it was given in memory
//! itself, rather than using LiteCap's `LiteCap <date>.png`.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSImage, NSSharingService, NSSharingServiceNameSendViaAirDrop};
use objc2_foundation::{NSArray, NSData};

use crate::{PlatformError, Result};

/// Open the AirDrop sheet for one PNG.
pub(crate) fn send(mtm: MainThreadMarker, png: &[u8]) -> Result<()> {
    let data = NSData::with_bytes(png);
    let image: Retained<NSImage> = NSImage::initWithData(NSImage::alloc(), &data).ok_or(
        PlatformError::Unsupported("the capture could not be shared"),
    )?;

    let service =
        unsafe { NSSharingService::sharingServiceNamed(NSSharingServiceNameSendViaAirDrop) }
            .ok_or(PlatformError::Unsupported("AirDrop is not available"))?;

    // The sheet belongs to the active application; an accessory app has to
    // say so or the window opens behind whatever the user was looking at.
    super::activate_app(&NSApplication::sharedApplication(mtm));

    let item: &AnyObject = &image;
    let items = NSArray::from_slice(&[item]);
    unsafe { service.performWithItems(&items) };
    Ok(())
}
