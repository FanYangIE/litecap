//! Toolbar layout and hit-testing.
//!
//! The toolbar is drawn by LiteCap rather than assembled from native controls:
//! it has to float over a full-screen overlay, follow the selection around,
//! and look the same on both platforms. That makes its geometry pure data —
//! which is why the layout, the placement rules and the hit-testing all live
//! here, tested, instead of being re-derived in each renderer.
//!
//! # Two rows, and why the second one is conditional
//!
//! The first row offers only the *tools*, because when a selection has just
//! been made there is no way to know what the user wants to do with it.
//! Nothing is armed, nothing is highlighted, and dragging inside the selection
//! still moves it.
//!
//! Choosing a tool then opens a second row with the options that tool actually
//! has: colour and weight for the drawing tools, brush size alone for the
//! mosaic (which has no colour), colour and size for text. Showing those
//! before a tool is picked would claim a choice the user has not made — and
//! worse, make the toolbar look as though a pen were ready when it is not.
//!
//! All measurements are in desktop units (points), so the toolbar is the same
//! physical size on a Retina display and a 1x monitor.

use crate::annotate::{Tool, PALETTE, WEIGHTS};
use crate::geom::{Point, Rect};
use crate::i18n::Catalog;

pub use crate::geom::RectF;

/// One thing the user can press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// Throw the capture away: the same thing Escape does, for people who
    /// never learned that Escape does it.
    Cancel,
    Tool(Tool),
    /// Index into [`PALETTE`].
    Color(usize),
    /// Index into [`WEIGHTS`].
    Weight(usize),
    Undo,
    /// Put the result on a backdrop -- padding, a rounded corner and a shadow
    /// -- instead of exporting the bare crop. A toggle, not an action: it
    /// stays on until it is pressed again.
    Beautify,
    /// Leave the capture on the screen as a floating window instead of
    /// putting it on the clipboard.
    Pin,
    /// Offer the capture to another device on this network. Only present when
    /// the user has turned local delivery on, so the toolbar of an install
    /// that never uses it looks exactly as it did before.
    Send,
    Save,
    Copy,
}

impl Item {
    /// The label to show when the pointer rests on this button.
    ///
    /// The tool row is icons, and an icon only teaches what it does after you
    /// have already pressed it once. `active` decides what the size buttons
    /// are called: the same three dots set stroke width, mosaic coarseness or
    /// font size depending on the tool they belong to.
    pub fn tooltip(self, active: Option<Tool>, c: &Catalog) -> &'static str {
        match self {
            Item::Cancel => c.action_cancel,
            Item::Tool(Tool::Rect) => c.tool_rect,
            Item::Tool(Tool::Ellipse) => c.tool_ellipse,
            Item::Tool(Tool::Arrow) => c.tool_arrow,
            Item::Tool(Tool::Pen) => c.tool_pen,
            Item::Tool(Tool::Mosaic) => c.tool_mosaic,
            Item::Tool(Tool::Text) => c.tool_text,
            Item::Tool(Tool::Counter) => c.tool_counter,
            Item::Color(_) => c.label_colour,
            Item::Weight(_) => match active.map(weight_meaning) {
                Some(WeightMeaning::Mosaic) => c.label_block_size,
                Some(WeightMeaning::Text) => c.label_text_size,
                Some(WeightMeaning::Counter) => c.label_marker_size,
                _ => c.label_thickness,
            },
            Item::Undo => c.action_undo,
            Item::Beautify => c.action_beautify,
            Item::Pin => c.action_pin,
            Item::Send => c.tool_send,
            Item::Save => c.action_save,
            Item::Copy => c.action_copy,
        }
    }
}

/// A divider between groups. Not pressable, so not an [`Item`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Separator {
    pub x: f64,
    pub y: f64,
    pub height: f64,
}

/// One rhythm for the whole toolbar: the space around the outside, between
/// two neighbouring buttons, and between the two rows is the same number, so
/// nothing reads as accidentally crowded or accidentally loose.
const GAP: f64 = 7.0;
const PADDING: f64 = GAP + 1.0;
/// Vertical space between the tool row and the options row.
const ROW_GAP: f64 = GAP;
/// A group break is one ordinary gap on each side of the hairline, so the
/// divider costs the same rhythm the buttons do.
const SEPARATOR_GAP: f64 = GAP * 2.0 + 2.0;
/// How far the hairline stops short of the panel's top and bottom.
const SEPARATOR_INSET: f64 = PADDING + 4.0;

const BUTTON: f64 = 32.0;
/// Slightly smaller than a tool button: the swatch is a disc rather than an
/// icon, and eight of them at full width would make the options row wider
/// than the row it hangs under.
const COLOR_BUTTON: f64 = 28.0;

/// A laid-out button.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Button {
    pub item: Item,
    /// Toolbar-local rectangle.
    pub rect: RectF,
}

/// The toolbar's own geometry, independent of where it ends up on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// Bounding size of both rows together.
    pub width: f64,
    pub height: f64,
    /// The tool row's panel, in local coordinates.
    pub tools_panel: RectF,
    /// The options row's panel, when a tool is active.
    pub options_panel: Option<RectF>,
    pub buttons: Vec<Button>,
    pub separators: Vec<Separator>,
}

/// Lay the toolbar out for the currently active tool.
///
/// `active` is `None` right after a selection is made: only the tool row is
/// produced, and nothing in it is shown as chosen.
pub fn layout(active: Option<Tool>, send: bool) -> Layout {
    let row_height = BUTTON + PADDING * 2.0;
    let mut buttons = Vec::new();
    let mut separators = Vec::new();

    // --- row one: cancel, the tools, undo, then the ways to finish.
    let mut x = PADDING;
    let mut place_in_row = |x: &mut f64, item: Item, width: f64, y: f64| {
        buttons.push(Button {
            item,
            rect: RectF::new(*x, y + PADDING, width, BUTTON),
        });
        *x += width + GAP;
    };

    for tool in Tool::ALL {
        place_in_row(&mut x, Item::Tool(tool), BUTTON, 0.0);
    }
    x += SEPARATOR_GAP - GAP;
    separators.push(Separator {
        x: x - SEPARATOR_GAP / 2.0,
        y: SEPARATOR_INSET,
        height: row_height - SEPARATOR_INSET * 2.0,
    });
    place_in_row(&mut x, Item::Undo, BUTTON, 0.0);

    x += SEPARATOR_GAP - GAP;
    separators.push(Separator {
        x: x - SEPARATOR_GAP / 2.0,
        y: SEPARATOR_INSET,
        height: row_height - SEPARATOR_INSET * 2.0,
    });
    place_in_row(&mut x, Item::Beautify, BUTTON, 0.0);
    place_in_row(&mut x, Item::Pin, BUTTON, 0.0);
    if send {
        place_in_row(&mut x, Item::Send, BUTTON, 0.0);
    }
    place_in_row(&mut x, Item::Save, BUTTON, 0.0);
    // Beside the tick, where the eye ends up once the capture is framed: the
    // two ways out of the editor are a pair, and the red cross is what keeps
    // them apart rather than the distance between them.
    place_in_row(&mut x, Item::Cancel, BUTTON, 0.0);
    place_in_row(&mut x, Item::Copy, BUTTON, 0.0);

    let tools_width = x - GAP + PADDING;
    let tools_panel = RectF::new(0.0, 0.0, tools_width, row_height);

    // --- row two: whatever the chosen tool can be adjusted by.
    let options_panel = active.map(|tool| {
        let top = row_height + ROW_GAP;
        let mut x = PADDING;

        if tool_has_colour(tool) {
            for index in 0..PALETTE.len() {
                place_in_row(&mut x, Item::Color(index), COLOR_BUTTON, top);
            }
            x += SEPARATOR_GAP - GAP;
            separators.push(Separator {
                x: x - SEPARATOR_GAP / 2.0,
                y: top + SEPARATOR_INSET,
                height: row_height - SEPARATOR_INSET * 2.0,
            });
        }
        for index in 0..WEIGHTS.len() {
            place_in_row(&mut x, Item::Weight(index), BUTTON, top);
        }

        RectF::new(0.0, top, x - GAP + PADDING, row_height)
    });

    let width = tools_width.max(options_panel.map(|p| p.width).unwrap_or(0.0));
    let height = options_panel
        .map(|p| p.y + p.height)
        .unwrap_or(tools_panel.height);

    Layout {
        width,
        height,
        tools_panel,
        options_panel,
        buttons,
        separators,
    }
}

/// Whether a tool's appearance depends on a colour.
///
/// The mosaic is the exception: it replaces pixels with an average of their
/// neighbours, so a colour would be meaningless.
pub fn tool_has_colour(tool: Tool) -> bool {
    !matches!(tool, Tool::Mosaic)
}

/// What the weight buttons mean for a given tool, for labelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightMeaning {
    /// Stroke thickness.
    Stroke,
    /// Brush width and block size.
    Mosaic,
    /// Font size.
    Text,
    /// Diameter of a numbered disc.
    Counter,
}

pub fn weight_meaning(tool: Tool) -> WeightMeaning {
    match tool {
        Tool::Mosaic => WeightMeaning::Mosaic,
        Tool::Text => WeightMeaning::Text,
        Tool::Counter => WeightMeaning::Counter,
        _ => WeightMeaning::Stroke,
    }
}

/// Cancel sits immediately left of the tick, as the last pair in the row.
#[cfg(test)]
mod cancel_tests {
    use super::*;

    #[test]
    fn cancel_is_the_button_before_the_tick() {
        for send in [false, true] {
            let l = layout(None, send);
            let items: Vec<Item> = l.buttons.iter().map(|b| b.item).collect();
            let last_two = &items[items.len() - 2..];
            assert_eq!(
                last_two,
                [Item::Cancel, Item::Copy],
                "the row must end with cancel then the tick (send = {send})"
            );

            // Adjacent, so the only thing telling them apart is the colour
            // and the mark -- there is no separator to lean on.
            let cancel = l.buttons[l.buttons.len() - 2].rect;
            let copy = l.buttons[l.buttons.len() - 1].rect;
            assert!(copy.x > cancel.x, "cancel is on the left of the two");
            assert!(
                !l.separators
                    .iter()
                    .any(|s| s.x > cancel.x && s.x < copy.x + copy.width),
                "nothing is drawn between the pair"
            );
        }
    }

    /// Whatever else it is, it is Escape.
    #[test]
    fn pressing_it_cancels() {
        use crate::editor::{EditAction, Editor};
        use crate::geom::Rect;

        let mut e = Editor::new(Rect::new(10, 10, 100, 80), Rect::new(0, 0, 500, 400));
        assert_eq!(e.apply(Item::Cancel), EditAction::Cancel);
    }
}

/// Gap between a button and its tooltip.
const TIP_GAP: f64 = 6.0;
/// Padding inside the tooltip plate.
pub const TIP_PADDING: f64 = 6.0;

/// Where the tooltip for a button goes, in absolute desktop units.
///
/// Below the button, which is away from the pointer's approach and away from
/// the selection the toolbar is describing; above it when there is no room
/// below, and always clamped inside the desktop so a button at the right edge
/// does not push its own label off the screen.
///
/// Here rather than in each platform so the two agree, and so the awkward
/// cases can be tested without a screen.
pub fn tooltip_rect(button: RectF, text: (f64, f64), desktop: Rect) -> RectF {
    let width = text.0 + TIP_PADDING * 2.0;
    let height = text.1 + TIP_PADDING;

    let mut y = button.y + button.height + TIP_GAP;
    if y + height > desktop.bottom() as f64 {
        y = button.y - height - TIP_GAP;
    }
    let x = (button.x + (button.width - width) / 2.0)
        .min(desktop.right() as f64 - width)
        .max(desktop.x as f64);

    RectF::new(x, y, width, height)
}

/// Gap between the selection and the toolbar, in desktop units.
const OFFSET: i32 = 10;

/// Decide where the toolbar goes, in absolute desktop units.
///
/// Below the selection and right-aligned to it, which is where the pointer
/// already is after a drag. When the selection is too close to the bottom of
/// the desktop the toolbar flips above it, and when there is no room either
/// way it sits inside the selection's bottom edge — always fully on screen,
/// because a toolbar half off the display is a toolbar the user cannot use.
pub fn place(layout: &Layout, region: Rect, desktop: Rect) -> Point {
    let width = layout.width.ceil() as i32;
    let height = layout.height.ceil() as i32;

    let below = region.bottom() + OFFSET;
    let above = region.y - OFFSET - height;
    let y = if below + height <= desktop.bottom() {
        below
    } else if above >= desktop.y {
        above
    } else {
        // Neither side fits: tuck it inside the selection.
        (region.bottom() - height - OFFSET).max(desktop.y)
    };

    let x = (region.right() - width)
        .min(desktop.right() - width)
        .max(desktop.x);

    Point::new(x, y.min(desktop.bottom() - height).max(desktop.y))
}

/// The toolbar's absolute rectangle once placed.
pub fn frame(layout: &Layout, origin: Point) -> Rect {
    Rect::new(
        origin.x,
        origin.y,
        layout.width.ceil() as i32,
        layout.height.ceil() as i32,
    )
}

/// Which button, if any, is under an absolute desktop point.
/// A button's rectangle in absolute desktop units, for anything that has to
/// be drawn next to it.
pub fn button_rect(layout: &Layout, origin: Point, item: Item) -> Option<RectF> {
    layout.buttons.iter().find(|b| b.item == item).map(|b| {
        RectF::new(
            origin.x as f64 + b.rect.x,
            origin.y as f64 + b.rect.y,
            b.rect.width,
            b.rect.height,
        )
    })
}

pub fn hit(layout: &Layout, origin: Point, at: Point) -> Option<Item> {
    let local_x = (at.x - origin.x) as f64;
    let local_y = (at.y - origin.y) as f64;
    layout
        .buttons
        .iter()
        .find(|b| b.rect.contains(local_x, local_y))
        .map(|b| b.item)
}

/// Whether a point lands on one of the toolbar's panels.
///
/// Not the same as [`frame`]: the two rows can be different widths, and the
/// gap between them belongs to the overlay, not the toolbar.
pub fn covers(layout: &Layout, origin: Point, at: Point) -> bool {
    let local_x = (at.x - origin.x) as f64;
    let local_y = (at.y - origin.y) as f64;
    layout.tools_panel.contains(local_x, local_y)
        || layout
            .options_panel
            .is_some_and(|panel| panel.contains(local_x, local_y))
}

#[cfg(test)]
mod tests {
    /// A button at the right-hand end must not push its own label off screen.
    #[test]
    fn a_tooltip_stays_inside_the_desktop() {
        let desktop = super::Rect::new(0, 0, 800, 600);
        let button = super::RectF::new(780.0, 100.0, 27.0, 27.0);
        let tip = super::tooltip_rect(button, (120.0, 14.0), desktop);
        assert!(tip.x >= 0.0);
        assert!(tip.x + tip.width <= 800.0, "{tip:?}");
    }

    /// Near the bottom the tooltip flips above the button rather than going
    /// under the edge of the screen, where nobody would see it.
    #[test]
    fn a_tooltip_flips_above_when_there_is_no_room_below() {
        let desktop = super::Rect::new(0, 0, 800, 600);
        let button = super::RectF::new(100.0, 580.0, 27.0, 27.0);
        let tip = super::tooltip_rect(button, (60.0, 14.0), desktop);
        assert!(tip.y + tip.height <= 580.0, "{tip:?}");
    }

    /// Every button the user can hover has to say something. A missing label
    /// is the icon-only state this feature exists to fix.
    #[test]
    fn every_button_has_a_tooltip() {
        let c = crate::i18n::ENGLISH;
        for tool in [None, Some(super::Tool::Mosaic), Some(super::Tool::Text)] {
            let layout = super::layout(tool, true);
            for button in &layout.buttons {
                assert!(
                    !button.item.tooltip(tool, &c).is_empty(),
                    "{:?} has no tooltip",
                    button.item
                );
            }
        }
    }

    /// The same three dots mean three different things.
    #[test]
    fn the_size_buttons_are_named_after_the_tool_they_serve() {
        let c = crate::i18n::ENGLISH;
        let weight = super::Item::Weight(0);
        assert_eq!(weight.tooltip(Some(super::Tool::Rect), &c), c.label_thickness);
        assert_eq!(weight.tooltip(Some(super::Tool::Mosaic), &c), c.label_block_size);
        assert_eq!(weight.tooltip(Some(super::Tool::Text), &c), c.label_text_size);
    }

    use super::*;

    /// The Send button exists only for an install that asked for it: an
    /// untouched LiteCap must look exactly as it did before the feature.
    #[test]
    fn the_send_button_is_absent_unless_delivery_is_on() {
        let without = layout(None, false);
        assert!(!without.buttons.iter().any(|b| b.item == Item::Send));

        let with = layout(None, true);
        assert!(with.buttons.iter().any(|b| b.item == Item::Send));
        assert_eq!(
            with.buttons.len(),
            without.buttons.len() + 1,
            "nothing else changed"
        );
        assert!(with.tools_panel.width > without.tools_panel.width);
    }

    /// It sits with the other two ways of finishing, not among the tools.
    #[test]
    fn send_sits_next_to_save_and_copy() {
        let layout = layout(None, true);
        let x = |item: Item| {
            layout
                .buttons
                .iter()
                .find(|b| b.item == item)
                .map(|b| b.rect.x)
                .unwrap()
        };
        assert!(x(Item::Undo) < x(Item::Send));
        assert!(x(Item::Send) < x(Item::Save));
        assert!(x(Item::Save) < x(Item::Copy));
    }

    fn desktop() -> Rect {
        Rect::new(0, 0, 1512, 982)
    }

    fn items(layout: &Layout) -> Vec<Item> {
        layout.buttons.iter().map(|b| b.item).collect()
    }

    /// The point of the redesign: a fresh selection arms nothing.
    #[test]
    fn with_no_tool_there_are_no_options_at_all() {
        let layout = layout(None, false);
        assert!(layout.options_panel.is_none());
        let items = items(&layout);
        assert!(
            !items
                .iter()
                .any(|i| matches!(i, Item::Color(_) | Item::Weight(_))),
            "colour and weight must not be offered before a tool is chosen"
        );
        for tool in Tool::ALL {
            assert!(items.contains(&Item::Tool(tool)));
        }
        for item in [Item::Undo, Item::Save, Item::Copy] {
            assert!(items.contains(&item), "{item:?}");
        }
        assert_eq!(layout.height, layout.tools_panel.height);
    }

    #[test]
    fn choosing_a_drawing_tool_opens_colour_and_weight() {
        let layout = layout(Some(Tool::Rect), false);
        assert!(layout.options_panel.is_some());
        let items = items(&layout);
        for index in 0..PALETTE.len() {
            assert!(items.contains(&Item::Color(index)), "colour {index}");
        }
        for index in 0..WEIGHTS.len() {
            assert!(items.contains(&Item::Weight(index)), "weight {index}");
        }
        assert!(layout.height > layout.tools_panel.height);
    }

    /// The mosaic averages pixels; a colour for it would be a lie.
    #[test]
    fn the_mosaic_offers_size_but_no_colour() {
        let layout = layout(Some(Tool::Mosaic), false);
        let items = items(&layout);
        assert!(!items.iter().any(|i| matches!(i, Item::Color(_))));
        assert!(items.contains(&Item::Weight(0)));
        assert!(!tool_has_colour(Tool::Mosaic));
        assert_eq!(weight_meaning(Tool::Mosaic), WeightMeaning::Mosaic);
    }

    #[test]
    fn text_offers_colour_and_size() {
        let layout = layout(Some(Tool::Text), false);
        let items = items(&layout);
        assert!(items.contains(&Item::Color(0)));
        assert!(items.contains(&Item::Weight(2)));
        assert_eq!(weight_meaning(Tool::Text), WeightMeaning::Text);
        assert_eq!(weight_meaning(Tool::Pen), WeightMeaning::Stroke);
    }

    #[test]
    fn the_tool_row_is_identical_whatever_is_active() {
        let bare = layout(None, false);
        for tool in Tool::ALL {
            let open = layout(Some(tool), false);
            for button in &bare.buttons {
                let same = open
                    .buttons
                    .iter()
                    .find(|b| b.item == button.item)
                    .unwrap_or_else(|| panic!("{:?} vanished for {tool:?}", button.item));
                assert_eq!(
                    same.rect, button.rect,
                    "{:?} moved when {tool:?} was chosen",
                    button.item
                );
            }
        }
    }

    #[test]
    fn buttons_never_overlap() {
        for active in [None, Some(Tool::Rect), Some(Tool::Mosaic), Some(Tool::Text)] {
            let layout = layout(active, false);
            for (i, a) in layout.buttons.iter().enumerate() {
                assert!(a.rect.x >= 0.0 && a.rect.y >= 0.0);
                assert!(a.rect.x + a.rect.width <= layout.width + 0.001);
                assert!(a.rect.y + a.rect.height <= layout.height + 0.001);
                for b in &layout.buttons[i + 1..] {
                    let apart = a.rect.x + a.rect.width <= b.rect.x
                        || b.rect.x + b.rect.width <= a.rect.x
                        || a.rect.y + a.rect.height <= b.rect.y
                        || b.rect.y + b.rect.height <= a.rect.y;
                    assert!(apart, "{:?} and {:?} overlap ({active:?})", a.item, b.item);
                }
            }
        }
    }

    /// The toolbar is meant to read as an even strip: every gap between two
    /// neighbouring buttons is the same, a group break is the same again plus
    /// its hairline, and the space left of the first button matches the space
    /// right of the last. A stray number anywhere in `layout` shows up here.
    #[test]
    fn the_spacing_is_even_across_every_row() {
        for active in [None, Some(Tool::Rect), Some(Tool::Mosaic), Some(Tool::Text)] {
            for send in [false, true] {
                let layout = layout(active, send);
                let mut rows: Vec<Vec<&Button>> = Vec::new();
                for button in &layout.buttons {
                    match rows.iter_mut().find(|r| r[0].rect.y == button.rect.y) {
                        Some(row) => row.push(button),
                        None => rows.push(vec![button]),
                    }
                }

                for row in &rows {
                    for pair in row.windows(2) {
                        let gap = pair[1].rect.x - (pair[0].rect.x + pair[0].rect.width);
                        // Both rows can hold a divider, so a divider only
                        // counts when it is in this row's band.
                        let divided = layout.separators.iter().any(|s| {
                            s.x > pair[0].rect.x
                                && s.x < pair[1].rect.x
                                && s.y >= pair[0].rect.y
                                && s.y < pair[0].rect.y + pair[0].rect.height
                        });
                        let want = if divided { SEPARATOR_GAP } else { GAP };
                        assert!(
                            (gap - want).abs() < 0.001,
                            "{:?} to {:?} is {gap}, not {want} ({active:?}, send {send})",
                            pair[0].item,
                            pair[1].item
                        );
                    }

                    let panel = if row[0].rect.y < layout.tools_panel.height {
                        layout.tools_panel
                    } else {
                        layout.options_panel.expect("a second row needs its panel")
                    };
                    let first = row[0].rect;
                    let last = row[row.len() - 1].rect;
                    assert!((first.x - panel.x - PADDING).abs() < 0.001);
                    assert!(
                        (panel.x + panel.width - (last.x + last.width) - PADDING).abs() < 0.001,
                        "the row does not end where it began ({active:?})"
                    );
                    assert!((first.y - panel.y - PADDING).abs() < 0.001);
                    assert!(
                        (panel.y + panel.height - (first.y + first.height) - PADDING).abs() < 0.001,
                        "a button is not centred in its row ({active:?})"
                    );
                }
            }
        }
    }

    #[test]
    fn hit_testing_finds_the_button_under_the_pointer() {
        let layout = layout(Some(Tool::Pen), false);
        let origin = Point::new(300, 400);
        for button in &layout.buttons {
            let (cx, cy) = button.rect.centre();
            let at = Point::new(origin.x + cx as i32, origin.y + cy as i32);
            assert_eq!(hit(&layout, origin, at), Some(button.item));
            assert!(covers(&layout, origin, at));
        }
        assert_eq!(hit(&layout, origin, Point::new(9999, 9999)), None);
    }

    /// The strip between the two rows is not the toolbar, so a press there
    /// must reach the canvas.
    #[test]
    fn the_gap_between_the_rows_is_not_the_toolbar() {
        let layout = layout(Some(Tool::Rect), false);
        let origin = Point::new(0, 0);
        let between = layout.tools_panel.height + ROW_GAP / 2.0;
        let at = Point::new(10, between as i32);
        assert!(!covers(&layout, origin, at));
        assert_eq!(hit(&layout, origin, at), None);
    }

    #[test]
    fn the_toolbar_sits_below_the_selection_and_right_aligned() {
        let layout = layout(None, false);
        let region = Rect::new(200, 100, 600, 300);
        let at = place(&layout, region, desktop());
        assert_eq!(at.y, region.bottom() + OFFSET);
        assert_eq!(at.x, region.right() - layout.width.ceil() as i32);
    }

    #[test]
    fn it_flips_above_a_selection_at_the_bottom_of_the_screen() {
        let layout = layout(Some(Tool::Rect), false);
        let region = Rect::new(200, 700, 600, 282);
        let at = place(&layout, region, desktop());
        assert_eq!(at.y, region.y - OFFSET - layout.height.ceil() as i32);
    }

    /// Opening the options row must not push the toolbar off the screen.
    #[test]
    fn a_full_screen_selection_keeps_both_rows_on_screen() {
        for active in [None, Some(Tool::Rect)] {
            let layout = layout(active, false);
            let at = place(&layout, desktop(), desktop());
            let frame = frame(&layout, at);
            assert!(frame.y >= desktop().y, "{frame:?} ({active:?})");
            assert!(
                frame.bottom() <= desktop().bottom(),
                "{frame:?} ({active:?})"
            );
            assert!(frame.x >= desktop().x && frame.right() <= desktop().right());
        }
    }

    #[test]
    fn a_narrow_selection_at_the_left_edge_does_not_push_it_off_screen() {
        let layout = layout(Some(Tool::Text), false);
        let region = Rect::new(0, 100, 40, 40);
        let at = place(&layout, region, desktop());
        assert_eq!(at.x, desktop().x);
        assert!(frame(&layout, at).right() <= desktop().right());
    }

    /// Second monitor to the left: the desktop origin is negative, and a
    /// toolbar clamped against zero instead of the desktop would vanish.
    #[test]
    fn it_works_on_a_monitor_left_of_the_primary() {
        let layout = layout(Some(Tool::Pen), false);
        let desktop = Rect::new(-1920, 0, 3432, 1080);
        let region = Rect::new(-1900, 100, 200, 150);
        let at = place(&layout, region, desktop);
        let frame = frame(&layout, at);
        assert!(frame.x >= desktop.x, "{frame:?}");
        assert!(frame.right() <= desktop.right());
    }
}
