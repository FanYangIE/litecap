//! The magnifier that follows the pointer while a region is being framed.
//!
//! Selecting an exact rectangle by eye is the one part of taking a screenshot
//! that is genuinely hard: the pointer covers the pixel it is on, and a window
//! edge one pixel out is invisible until you paste the result. Every serious
//! screenshot tool answers this the same way — a small zoomed view pinned to
//! the pointer, with a crosshair on the exact pixel and a readout of where it
//! is.
//!
//! Only the geometry is here. Where the magnifier goes, and what happens when
//! the pointer reaches the edge of a screen, is the part that breaks quietly
//! and so is the part worth testing.

use crate::geom::{Point, Rect};

/// Side of the zoomed square, in desktop units.
pub const SIZE: i32 = 128;
/// Height of the readout strip beneath it.
pub const READOUT: i32 = 24;
/// Height of the key hint under the readout.
///
/// The colour keys are worth nothing if nobody knows they exist: before this
/// line the only place C and Shift+C were written down was the website, which
/// is not where anyone is looking while a capture is on screen.
pub const HINT: i32 = 15;
/// How many desktop units the zoomed square shows across.
///
/// 16 units at 128 points is 8x, which is enough to count individual pixels
/// without the view becoming an abstract pattern.
pub const SPAN: i32 = 16;
/// Distance from the pointer to the nearest corner of the magnifier.
pub const OFFSET: i32 = 18;

/// Points on screen per desktop unit shown.
pub fn magnification() -> f64 {
    SIZE as f64 / SPAN as f64
}

/// The whole magnifier, readout included, in absolute desktop units.
///
/// Below and right of the pointer by default, because that is where there is
/// usually room and where it does not cover the region being dragged out.
/// Near an edge it flips to the other side rather than sliding, so it never
/// sits under the pointer.
pub fn frame(cursor: Point, desktop: Rect) -> Rect {
    let width = SIZE;
    let height = SIZE + READOUT + HINT;

    let right = cursor.x + OFFSET;
    let left = cursor.x - OFFSET - width;
    let x = if right + width <= desktop.right() {
        right
    } else if left >= desktop.x {
        left
    } else {
        // Neither side fits: keep it on screen and accept the overlap.
        (desktop.right() - width).max(desktop.x)
    };

    let below = cursor.y + OFFSET;
    let above = cursor.y - OFFSET - height;
    let y = if below + height <= desktop.bottom() {
        below
    } else if above >= desktop.y {
        above
    } else {
        (desktop.bottom() - height).max(desktop.y)
    };

    Rect::new(x, y, width, height)
}

/// The zoomed square on its own, without the readout strip.
pub fn viewport(frame: Rect) -> Rect {
    Rect::new(frame.x, frame.y, SIZE, SIZE)
}

/// The strip that carries the coordinates and colour.
pub fn readout(frame: Rect) -> Rect {
    Rect::new(frame.x, frame.y + SIZE, SIZE, READOUT)
}

/// The line under it that names the two colour keys.
pub fn hint(frame: Rect) -> Rect {
    Rect::new(frame.x, frame.y + SIZE + READOUT, SIZE, HINT)
}

/// What the hint line says, spelled for this platform's Shift key.
///
/// `modifier` is what goes in front of the C — `⇧` on macOS, `Shift+` on
/// Windows — so one translation serves both.
///
/// The second string is the same line cut back to its first clause, for the
/// languages that cannot say both in 128 points. Which one fits is a question
/// only a renderer that can measure a font may answer, so both are returned
/// and neither platform has to know how the sentence is built.
pub fn hint_labels(modifier: &str) -> (String, String) {
    split_hint(crate::i18n::fill(
        crate::i18n::current().loupe_hint,
        &[modifier],
    ))
}

/// The hint and its first clause. Split on the separator the catalogs use.
fn split_hint(full: String) -> (String, String) {
    let short = match full.split('\u{b7}').next() {
        Some(clause) if clause.len() < full.len() => clause.trim().to_string(),
        _ => full.clone(),
    };
    (full, short)
}

/// `1234, 567` — where the pointer is, in desktop units.
pub fn position_label(cursor: Point) -> String {
    format!("{}, {}", cursor.x, cursor.y)
}

/// How the sampled colour is written out.
///
/// Two, because the two things people paste a colour into want different
/// spellings: a stylesheet wants hex, a colour picker or a design tool
/// usually wants the three numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColourFormat {
    #[default]
    Hex,
    Rgb,
}

impl ColourFormat {
    pub fn next(self) -> Self {
        match self {
            ColourFormat::Hex => ColourFormat::Rgb,
            ColourFormat::Rgb => ColourFormat::Hex,
        }
    }
}

/// `#RRGGBB` from a BGRA sample.
pub fn colour_label(bgra: [u8; 4]) -> String {
    colour_label_as(bgra, ColourFormat::Hex)
}

/// The sampled colour, written the way `format` asks for.
pub fn colour_label_as(bgra: [u8; 4], format: ColourFormat) -> String {
    let (r, g, b) = (bgra[2], bgra[1], bgra[0]);
    match format {
        ColourFormat::Hex => format!("#{r:02X}{g:02X}{b:02X}"),
        ColourFormat::Rgb => format!("{r}, {g}, {b}"),
    }
}

/// The tick that says the colour just went to the clipboard.
///
/// Plain U+2713, which both system UI fonts have. Anything more decorative
/// risks a missing glyph box in the one place the user is looking.
pub const COPIED_MARK: char = '\u{2713}';

/// What the readout strip has to say, beyond where the pointer is.
///
/// One type rather than three arguments threaded through both renderers: they
/// are read together, they change together, and passing them separately is how
/// one of them ends up forgotten on one platform.
#[derive(Debug, Clone, Copy, Default)]
pub struct Readout {
    /// The pixel under the crosshair, if the pointer is over the desktop.
    pub sample: Option<[u8; 4]>,
    pub format: ColourFormat,
    /// Whether that colour has just gone to the clipboard.
    pub copied: bool,
}

impl Readout {
    /// Everything the strip says: where the pointer is, the colour under it,
    /// and whether that colour has just been copied.
    ///
    /// Built here rather than in each platform's renderer so the two strips
    /// cannot drift apart, and so the acknowledgement is testable without a
    /// screen.
    ///
    /// The tick is the whole acknowledgement. Pressing C used to do its work
    /// in silence, which leaves the user with no way to tell a copy from a key
    /// that did not register, and it clears itself the moment the pointer
    /// moves — a notification would outlive the moment it belongs to.
    pub fn label(&self, cursor: Point) -> String {
        let position = position_label(cursor);
        match self.sample {
            Some(bgra) => {
                let colour = colour_label_as(bgra, self.format);
                if self.copied {
                    format!("{position}  {COPIED_MARK} {colour}")
                } else {
                    format!("{position}  {colour}")
                }
            }
            None => position,
        }
    }
}

#[cfg(test)]
mod readout_tests {
    use super::*;

    #[test]
    fn the_tick_appears_only_after_a_copy() {
        let at = Point::new(12, 34);
        let mut readout = Readout {
            sample: Some([0x11, 0x22, 0x33, 0xFF]),
            format: ColourFormat::Hex,
            copied: false,
        };
        assert_eq!(readout.label(at), "12, 34  #332211");
        readout.copied = true;
        assert_eq!(readout.label(at), "12, 34  \u{2713} #332211");
    }

    /// Off the edge of the desktop there is no pixel to sample, and a tick
    /// with nothing after it would be a claim that something was copied.
    #[test]
    fn with_nothing_under_the_pointer_only_the_position_is_shown() {
        let readout = Readout {
            copied: true,
            ..Readout::default()
        };
        assert_eq!(readout.label(Point::new(1, 2)), "1, 2");
    }
}

#[cfg(test)]
mod colour_tests {
    use super::*;

    /// BGRA in, RGB out. Getting the order wrong is invisible on greys, which
    /// is most of a screenshot, and wrong on everything that matters.
    #[test]
    fn both_formats_read_the_channels_the_right_way_round() {
        let orange = [0x00, 0x80, 0xFF, 0xFF]; // B=00 G=80 R=FF
        assert_eq!(colour_label_as(orange, ColourFormat::Hex), "#FF8000");
        assert_eq!(colour_label_as(orange, ColourFormat::Rgb), "255, 128, 0");
        assert_eq!(colour_label(orange), "#FF8000", "the default stays hex");
    }

    #[test]
    fn the_two_formats_cycle() {
        let f = ColourFormat::default();
        assert_eq!(f, ColourFormat::Hex);
        assert_eq!(f.next(), ColourFormat::Rgb);
        assert_eq!(f.next().next(), ColourFormat::Hex);
    }

    #[test]
    fn every_channel_is_two_digits() {
        assert_eq!(
            colour_label_as([0, 0, 0, 255], ColourFormat::Hex),
            "#000000"
        );
        assert_eq!(
            colour_label_as([9, 9, 9, 255], ColourFormat::Hex),
            "#090909"
        );
        assert_eq!(
            colour_label_as([255, 255, 255, 255], ColourFormat::Hex),
            "#FFFFFF"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop() -> Rect {
        Rect::new(0, 0, 1512, 982)
    }

    fn height() -> i32 {
        SIZE + READOUT + HINT
    }

    #[test]
    fn it_sits_below_and_right_of_the_pointer() {
        let at = frame(Point::new(400, 300), desktop());
        assert_eq!(at, Rect::new(418, 318, SIZE, height()));
    }

    #[test]
    fn it_flips_at_the_right_edge() {
        let cursor = Point::new(1500, 300);
        let at = frame(cursor, desktop());
        assert_eq!(at.x, cursor.x - OFFSET - SIZE);
        assert!(at.right() <= desktop().right());
    }

    #[test]
    fn it_flips_at_the_bottom_edge() {
        let cursor = Point::new(400, 970);
        let at = frame(cursor, desktop());
        assert_eq!(at.y, cursor.y - OFFSET - height());
        assert!(at.bottom() <= desktop().bottom());
    }

    #[test]
    fn it_flips_on_both_axes_in_the_corner() {
        let cursor = Point::new(1508, 978);
        let at = frame(cursor, desktop());
        assert!(at.right() <= desktop().right() && at.bottom() <= desktop().bottom());
        assert!(at.x < cursor.x && at.y < cursor.y);
    }

    /// A desktop narrower than the magnifier is absurd but must not produce a
    /// rectangle off the side of the screen.
    #[test]
    fn it_stays_on_a_desktop_too_small_to_hold_it() {
        let tiny = Rect::new(0, 0, 100, 100);
        let at = frame(Point::new(50, 50), tiny);
        assert!(at.x >= tiny.x && at.y >= tiny.y);
    }

    /// Second monitor to the left: the desktop origin is negative, and
    /// clamping against zero instead of the desktop would hide it.
    #[test]
    fn it_works_on_a_monitor_left_of_the_primary() {
        let desktop = Rect::new(-1920, 0, 3432, 1080);
        let at = frame(Point::new(-1910, 500), desktop);
        assert!(at.x >= desktop.x, "{at:?}");
        assert!(at.right() <= desktop.right());
    }

    #[test]
    fn the_viewport_readout_and_hint_tile_the_frame() {
        let at = frame(Point::new(400, 300), desktop());
        let view = viewport(at);
        let strip = readout(at);
        let keys = hint(at);
        assert_eq!(view.y, at.y);
        assert_eq!(strip.y, view.bottom());
        assert_eq!(keys.y, strip.bottom());
        assert_eq!(keys.bottom(), at.bottom());
        assert_eq!(view.width, strip.width);
        assert_eq!(view.width, keys.width);
    }

    /// The short form exists for the strip that cannot hold the long one; a
    /// translation that lost its separator would hand the renderer the whole
    /// sentence again and overflow the very case the short form is for.
    #[test]
    fn every_hint_has_a_form_short_enough_for_a_narrow_strip() {
        for language in crate::i18n::Language::ALL {
            let template = crate::i18n::catalog(language).loupe_hint;
            let (full, short) = split_hint(crate::i18n::fill(template, &["\u{21e7}"]));
            assert!(!short.is_empty(), "no short hint in {}", language.tag());
            assert!(
                short.chars().count() < full.chars().count(),
                "the hint in {} has no separator to cut at: {full}",
                language.tag()
            );
        }
    }

    #[test]
    fn the_readouts_say_what_they_should() {
        assert_eq!(position_label(Point::new(-12, 480)), "-12, 480");
        // BGRA in, #RRGGBB out.
        assert_eq!(colour_label([0x33, 0x22, 0x11, 0xFF]), "#112233");
        assert_eq!(magnification(), 8.0);
    }
}
