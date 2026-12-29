//! The shelf's list as a card hung from the open cell of the band.

use brightfield_workbench::chrome;
use meridian_design::{elevation, radius, spacing, Elevation};

use super::list::{ColumnList, ListReport};
use super::list_ui::ListDrawn;
use crate::design::Mode;

// ---------------------------------------------------------------------------
// The list as a card hung from its cell
// ---------------------------------------------------------------------------

/// How wide the card is, rule to rule.
pub const CARD_WIDTH: f32 = 320.0;

/// The card's surface ring, `0.5 px` in the warm overlay surface-ring ink.
const CARD_RULE: f32 = elevation::SURFACE_RING;

/// How far the card's foot, its rule included, stands from the window's when the
/// list is longer than the room under the cell: the design system's `SPACE_4`.
const CARD_MARGIN: f32 = spacing::SPACE_4;

/// The least height the card gives its list when the window has that much:
/// enough for the heading, the tabs, the query line and a few rows, so a cell
/// low in the window never opens a list with no row to click.
pub const CARD_MIN_LIST_HEIGHT: f32 = 180.0;

/// Where a card hangs against its cell, and how tall its list may grow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardPlacement {
    /// The corner of the card that is pinned.
    pub pivot: egui::Align2,
    /// Where that corner is pinned.
    pub at: egui::Pos2,
    /// The most height the list takes before its rows scroll.
    pub room: f32,
}

/// **Place a card for `cell` inside `bounds`.**
///
/// The card hangs under the cell when the room there is at least
/// [`CARD_MIN_LIST_HEIGHT`]. Where it is not, the card stands on the cell's
/// top edge if the room above reaches that height. Where neither side does,
/// the card is pinned to the foot of `bounds` and covers the cell, with as
/// much of [`CARD_MIN_LIST_HEIGHT`] as `bounds` holds. The list is never given
/// more height than `bounds` has, whichever way it hangs.
#[must_use]
pub fn card_placement(cell: egui::Rect, bounds: egui::Rect) -> CardPlacement {
    let spare = CARD_MARGIN + 2.0 * CARD_RULE;
    let below = (bounds.bottom() - cell.bottom() - spare).max(0.0);
    let above = (cell.top() - bounds.top() - spare).max(0.0);
    let left = cell.left().clamp(
        bounds.left(),
        (bounds.right() - CARD_WIDTH).max(bounds.left()),
    );
    if below >= CARD_MIN_LIST_HEIGHT {
        CardPlacement {
            pivot: egui::Align2::LEFT_TOP,
            at: egui::pos2(left, cell.bottom()),
            room: below,
        }
    } else if above >= CARD_MIN_LIST_HEIGHT {
        CardPlacement {
            pivot: egui::Align2::LEFT_BOTTOM,
            at: egui::pos2(left, cell.top()),
            room: above,
        }
    } else {
        CardPlacement {
            pivot: egui::Align2::LEFT_BOTTOM,
            at: egui::pos2(left, bounds.bottom() - CARD_MARGIN),
            room: (bounds.height() - 2.0 * spare).clamp(0.0, CARD_MIN_LIST_HEIGHT.max(below)),
        }
    }
}

/// The frame of a floating card: the workbench's overlay fill, a `0.5 px`
/// warm surface ring (`elevation::SURFACE_RING`), the panel corner radius
/// (`10 px`), and the diffused shadow [`Elevation::Overlay`] declares.
///
/// Read off the design system rather than typed here, so a change to what an
/// overlay looks like moves the card with the rest of the chrome. It carries no
/// inner margin: the card's contents are the list's, which pads its own rows.
pub fn floating_card_frame(mode: Mode) -> egui::Frame {
    let dark = mode.is_dark();
    let mut frame = chrome::overlay_frame(mode)
        .inner_margin(egui::Margin::ZERO)
        .stroke(egui::Stroke::new(
            CARD_RULE,
            chrome::colour(elevation::overlay(dark).ring),
        ))
        .corner_radius(radius::PANEL);
    if let Some(shadow) = Elevation::Overlay.shadow(dark) {
        frame = frame.shadow(egui::epaint::Shadow {
            offset: [shadow.x.round() as i8, shadow.y.round() as i8],
            blur: shadow.blur.round() as u8,
            spread: 0,
            color: chrome::colour(shadow.colour),
        });
    }
    frame
}

/// What the card drew in one frame.
#[derive(Clone, Debug)]
pub struct CardDrawn {
    /// The whole card, its rule included and its shadow not.
    pub rect: egui::Rect,
    /// The cell the card hangs from, as the band drew it.
    pub cell: egui::Rect,
    /// The list inside it. Its [`ListDrawn::reports`] are empty: the card
    /// hands them on, to be acted on with the keys' on the next frame.
    pub list: ListDrawn,
}

impl ColumnList {
    /// **Draw the list as a card hung from `cell`**, the band's cell for the
    /// list's channel: its heading, query line, rows and keys, in
    /// [`CARD_WIDTH`], over whatever is under it. It takes no layout space. It
    /// is placed inside `bounds` by [`card_placement`], and its rows scroll
    /// past the height that gives.
    ///
    /// The keys are the list's own ([`Self::feed_events`]); what the card adds
    /// is the place they act on.
    ///
    /// **A press and release outside the card back out of the list**, as `Esc`
    /// does with the query empty: [`ListReport::BackedOut`] is among the
    /// reports. That is a press anywhere but on the card, the cell it hangs
    /// from included; a click on another cell is the band's, which opens that
    /// cell's list in its place.
    pub fn show_card(
        &mut self,
        ctx: &egui::Context,
        cell: egui::Rect,
        bounds: egui::Rect,
        mode: Mode,
    ) -> CardDrawn {
        self.show_card_with_dismiss(ctx, cell, bounds, mode, true)
    }

    /// [`Self::show_card`], with control over whether a primary click outside
    /// the card on this frame backs out of the list. Pass `false` on the frame
    /// the list was opened from another region (such as a chart's axis title)
    /// so that opening click does not immediately dismiss the card.
    pub fn show_card_with_dismiss(
        &mut self,
        ctx: &egui::Context,
        cell: egui::Rect,
        bounds: egui::Rect,
        mode: Mode,
        allow_outside_close: bool,
    ) -> CardDrawn {
        let frame = floating_card_frame(mode);
        let placed = card_placement(cell, bounds);
        let room = placed.room;
        let shown = egui::Area::new(egui::Id::new("shelf-column-card"))
            .order(egui::Order::Foreground)
            .pivot(placed.pivot)
            .fixed_pos(placed.at)
            .constrain_to(bounds)
            .fade_in(false)
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(CARD_WIDTH - 2.0 * CARD_RULE);
                    egui::ScrollArea::vertical()
                        .max_height(room)
                        .auto_shrink([false, true])
                        .show(ui, |ui| self.show_in_card(ui, mode))
                        .inner
                })
            });
        let card = shown.inner;
        let mut list = card.inner;
        let rect = card.response.rect;
        let outside = allow_outside_close
            && ctx.input(|i| {
                i.pointer.primary_clicked()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|at| !rect.contains(at))
            });
        if outside {
            list.reports.push(ListReport::BackedOut);
        }
        CardDrawn { rect, cell, list }
    }
}
