//! Clipboard output.
//!
//! Two representations are published for one image, in preference order:
//! PNG, which every modern macOS app reads, and TIFF, which is what the
//! older AppKit-era pasteboard contract expects. Publishing both means the
//! paste works in Preview, Pages, Sketch and a Chromium text box alike.
//!
//! Nothing else is written: no file, no pasteboard name, no history.

use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_app_kit::{
    NSImage, NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
};
use objc2_foundation::{NSArray, NSData, NSString};

use litecap_core::image::Bgra8;

use crate::{PlatformError, Result};

/// Put plain text on the pasteboard, replacing whatever was there.
///
/// Used by the send panel's "Copy link" and nothing else — LiteCap never touches
/// the clipboard on its own.
pub(crate) fn copy_text(text: &str) -> Result<()> {
    let pasteboard = NSPasteboard::generalPasteboard();
    unsafe {
        let types = NSArray::from_slice(&[NSPasteboardTypeString]);
        pasteboard.declareTypes_owner(&types, None);
        if !pasteboard.setString_forType(&NSString::from_str(text), NSPasteboardTypeString) {
            return Err(PlatformError::Os {
                what: "the pasteboard rejected the link",
                code: 0,
            });
        }
    }
    Ok(())
}

/// Runs inside its own autorelease pool. It is called from a capture
/// handler, which the tray loop deliberately leaves outside its pool (see
/// `pump`), and `TIFFRepresentation` hands back an autoreleased, uncompressed
/// copy of the whole image -- tens of megabytes per full-screen capture that
/// would otherwise live until the process exits.
pub(crate) fn copy_image(image: &Bgra8) -> Result<()> {
    objc2::rc::autoreleasepool(|_| publish_image(image))
}

fn publish_image(image: &Bgra8) -> Result<()> {
    let png = image.to_png().map_err(PlatformError::Image)?;
    let png_data = NSData::with_bytes(&png);

    let pasteboard = NSPasteboard::generalPasteboard();
    unsafe {
        // Declaring the types up front, most-preferred first, is what lets a
        // pasting app pick PNG over TIFF.
        let types = NSArray::from_slice(&[NSPasteboardTypePNG, NSPasteboardTypeTIFF]);
        pasteboard.declareTypes_owner(&types, None);

        if !pasteboard.setData_forType(Some(&png_data), NSPasteboardTypePNG) {
            return Err(PlatformError::Os {
                what: "the pasteboard rejected the image",
                code: 0,
            });
        }

        // TIFF is best-effort: losing it costs compatibility with old apps,
        // not the capture the user just took.
        if let Some(tiff) = tiff_representation(&png_data) {
            pasteboard.setData_forType(Some(&tiff), NSPasteboardTypeTIFF);
        }
    }
    Ok(())
}

fn tiff_representation(png: &NSData) -> Option<Retained<NSData>> {
    let image = NSImage::initWithData(NSImage::alloc(), png)?;
    image.TIFFRepresentation()
}
