//! Typing on a capture.
//!
//! A real `NSTextView` is put on the overlay for the duration, rather than
//! LiteCap collecting keystrokes itself. That is the only way to get input
//! methods: typing Chinese, Japanese or Korean means a composition buffer,
//! candidate windows and a marked-text range, all of which AppKit already
//! implements and none of which a hand-rolled key handler would.
//!
//! The one thing the overlay must respect is that composition: while the field
//! has marked text, Return and Escape belong to the input method — Return
//! confirms a candidate — so the overlay may not treat them as "finish" and
//! "cancel" until the composition is over.

use objc2::rc::Retained;
use objc2::{msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSColor, NSFont, NSTextView, NSWindow};
use objc2_core_foundation::{CGRect, CGSize};

use litecap_core::annotate::{Pt, Style};

/// An open text field, waiting for the user to finish typing.
pub(crate) struct TextInput {
    view: Retained<NSTextView>,
    /// Where the text will be anchored, in desktop units.
    pub(crate) at: Pt,
}

/// Put a text field on `window` at `frame` (that window's view coordinates).
///
/// `initial` is empty for a new label and the current wording when an existing
/// one is being edited; in that case it starts out selected, so retyping
/// replaces it and an arrow key keeps it.
pub(crate) fn begin(
    mtm: MainThreadMarker,
    window: &NSWindow,
    frame: CGRect,
    at: Pt,
    style: Style,
    initial: &str,
) -> Option<TextInput> {
    let view = NSTextView::initWithFrame(NSTextView::alloc(mtm), frame);
    let colour = NSColor::colorWithSRGBRed_green_blue_alpha(
        style.color.r as f64 / 255.0,
        style.color.g as f64 / 255.0,
        style.color.b as f64 / 255.0,
        1.0,
    );
    view.setFont(Some(&NSFont::boldSystemFontOfSize(style.font_size())));
    view.setTextColor(Some(&colour));
    view.setRichText(false);
    view.setDrawsBackground(true);
    // Faint backing so it is obvious where the caret is over a busy
    // screenshot, without hiding what is underneath.
    let backing = NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.28);
    view.setBackgroundColor(&backing);
    view.setInsertionPointColor(Some(&colour));

    if !initial.is_empty() {
        view.setString(&objc2_foundation::NSString::from_str(initial));
        unsafe { view.selectAll(None) };
    }

    let content = window.contentView()?;
    content.addSubview(&view);
    window.makeFirstResponder(Some(&view));
    Some(TextInput { view, at })
}

impl TextInput {
    /// What has been typed so far.
    pub(crate) fn text(&self) -> String {
        self.view.string().to_string()
    }

    /// True while an input method is mid-composition.
    ///
    /// Not in the generated bindings because it comes from the
    /// `NSTextInputClient` protocol, but it is there at runtime.
    pub(crate) fn is_composing(&self) -> bool {
        unsafe { msg_send![&*self.view, hasMarkedText] }
    }

    /// Take the field off screen.
    pub(crate) fn end(self, window: &NSWindow) {
        window.makeFirstResponder(None);
        self.view.removeFromSuperview();
    }
}

/// A sensible box for the field: wide enough to type into, clipped to the
/// crop so it cannot hang off the edge of what is being captured.
pub(crate) fn field_size(style: Style, room_right: f64, room_down: f64) -> CGSize {
    let height = (style.font_size() * 1.9).min(room_down.max(style.font_size() * 1.9));
    CGSize::new(room_right.clamp(80.0, 420.0), height)
}
