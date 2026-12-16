//! The chart's shelf in the window: the band under the hero's header and what it reads from the
//! page, its keys, its list and the card it hangs as, what the list decides, and the Outline's
//! chips.

use brightfield_workbench::channel::{ShelfChannel, BAND_HEIGHT};
use brightfield_workbench::PaneKey;

use crate::app::{ChartDoc, CHART};
use crate::design::Mode;
use crate::pipeline::Composed;
use crate::protocol::OUTLINE;
use crate::shelf::{
    BandDrawn, Binding, CardDrawn, ChannelSettings, ListReport, ListTab, RowEdit, ShelfBand,
    ShelfChannels,
};

use super::{is_bare_tab, node_move, shelf_entry_key, ChartView, MeridianApp};

/// Whether the shelf takes `event` out of the frame's input when it holds the
/// keys: a bare key press, and the text a keystroke makes. With the query or a
/// typed row's field typing, a shifted key is text too, so a `?` typed in it is
/// not a help sheet, and so is a key held with ⌥, which types characters on
/// macOS: ⌥C typed there opens no ribbon tab. A key with the command or control
/// held is the window's and is left.
fn shelf_owns(event: &egui::Event, typing: bool) -> bool {
    match event {
        egui::Event::Key {
            pressed: true,
            modifiers,
            ..
        } => modifiers.is_none() || (typing && !modifiers.command && !modifiers.ctrl),
        egui::Event::Text(_) => true,
        _ => false,
    }
}

/// **The hero pane's shelf, as the window holds it.**
///
/// The band's own state — which cell is open, which column is a preview — is
/// [`ShelfBand`]'s. What this adds is what only the window knows: whether the
/// band has the keys, the title the Outline's list is headed with, and what the
/// band drew on the last frame, so a click on a cell and a key that opens one
/// reach the same list.
///
/// **Three levels, and `Esc` takes one a press.** The pane holds the keys until
/// `e` hands them to the band; a cell opened from the band opens the Outline's
/// list, which then holds them; `Esc` leaves the list for the band, and the band
/// for the pane. `back-out-of-shelf` is the registry's verb for each step.
#[derive(Default)]
pub(super) struct ShelfHold {
    /// The band over the hero's channels, built on the first frame that has a
    /// hero to read them from.
    pub(super) band: Option<ShelfBand>,
    /// Whether the band has the keys: the first level, and the second while no
    /// list is open.
    pub(super) holds: bool,
    /// The title the Outline's list is headed with: the hero pane's own.
    tile: String,
    /// What the band drew on the last frame. `None` on a frame that drew no band:
    /// cleared with the frame's other records and written by
    /// [`carve_shelf_band`].
    pub(super) drawn: Option<BandDrawn>,
    /// Whether the window draws the band at all. A capture clears it: the band
    /// is authoring chrome, and a picture of the dashboard derives from the spec
    /// alone.
    pub(super) enabled: bool,
    /// The column and channel of the Outline chip the pointer is on, while the
    /// hero is drawn with it as a preview. The preview is the chart document's
    /// one record; this says it is the chip's, so the band's list does not
    /// back out of it as its own and the chip's does not back out of the
    /// list's.
    chip_preview: Option<(ShelfChannel, String)>,
    /// The card the list was drawn as on the last frame, with the navigator rail
    /// shut. `None` on a frame that drew the list in the Outline, or had no list
    /// open: cleared with the frame's other records and written by
    /// [`MeridianApp::shelf_card`].
    card: Option<CardDrawn>,
    /// The channel, tab and typing state of the Outline's open list as the
    /// frame's canvas begins: [`carve_shelf_band`] reads it, since the list is
    /// the model's and the carving is not handed the model.
    pub(super) list_state: Option<crate::app::ShelfListState>,
    /// Whether the shelf list was opened on this frame from outside the card
    /// (for instance, by clicking an Inspector Encoding row), so a floating
    /// card drawn at the end of the same frame does not mistake that click for
    /// an outside-click dismiss. Cleared at the head of every frame.
    pub(super) opened_this_frame: bool,
}

impl ShelfHold {
    /// A shelf that draws, with no cell open and the keys with the pane.
    pub(super) fn new() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }
}

/// **The shelf band, carved out of the head of the hero pane's body**, and the
/// body that is left.
///
/// The band is [`BAND_HEIGHT`] high and the pane's width, directly under the
/// pane's header, and the hero's plot gives up that height: the rect handed back
/// is `body` with its top moved down by it, and the page is composed in that.
/// The header is derived from the body `pane_body_drawn` returned, not from this one,
/// so the band does not read as a taller header.
///
/// **The channels come from the hero's own plot**, the first the composition
/// placed, read out of the live spec. A document with no live dashboard behind it
/// (a shipped start, a capture's) has no spec to read and gets no band, as does a
/// window whose shelf is switched off: both hand `body` back whole.
pub(super) fn carve_shelf_band(
    ui: &mut egui::Ui,
    body: egui::Rect,
    charts: &mut ChartView,
    table: &[brightfield_engine::ColumnProfile],
    title: &str,
    mode: Mode,
) -> egui::Rect {
    charts.shelf.drawn = None;
    if !charts.shelf.enabled {
        return body;
    }
    let Some(channels) = hero_shelf_channels(&charts.doc) else {
        return body;
    };
    let height = BAND_HEIGHT.min(body.height());
    let band_rect = egui::Rect::from_min_size(body.min, egui::vec2(body.width(), height));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(band_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let band = charts
        .shelf
        .band
        .get_or_insert_with(|| ShelfBand::new(channels.clone()));
    band.set_channels(channels.clone());
    // A cell marks what is set on its channel: the dot, and a scale that is not
    // linear. A hero with no spec to read from has nothing set to mark.
    let settings = hero_axis_settings(&charts.doc, &channels, table).unwrap_or_default();
    charts.doc.axis_row_values = crate::app::AxisRowValues::from_settings(&settings);
    band.set_settings(settings);
    // The cell says *preview* while the chart document draws a column it has
    // not kept, and only then: the document's preview is the one record of it.
    match charts.doc.shelf_preview() {
        Some((channel, column)) => band.set_preview(channel, column),
        None => band.clear_preview(),
    }
    let drawn = band.show(&mut child, mode);
    if drawn.clicked.is_some() {
        ui.ctx().request_repaint();
    }
    charts.shelf.drawn = Some(drawn);
    // The axes are targets for the rest of this frame; `draw` clears the flag at
    // the head of the next.
    charts.doc.axis_targets_live = true;
    let open_channel = charts.shelf.list_state.map(|s| s.channel);
    charts.doc.colour_list_open = open_channel == Some(ShelfChannel::Colour);
    charts.doc.axis_list_open = match open_channel {
        Some(ShelfChannel::X) => Some(brightfield_render::channel::Channel::X),
        Some(ShelfChannel::Y) => Some(brightfield_render::channel::Channel::Y),
        _ => None,
    };
    charts.doc.shelf_list_state = charts.shelf.list_state;
    charts.doc.shelf_holds_keys = charts.shelf.holds;
    charts.shelf.tile = title.to_string();
    egui::Rect::from_min_max(egui::pos2(body.left(), body.top() + height), body.max)
}

/// What the hero's plot takes on the shelf's channels, read from the live spec
/// at the path the composition placed the hero at.
/// The hero's plot, as an index into the page's plots: the first the page
/// composes, which is the plot the band reads its channels from and the plot a
/// column the shelf's list previews or keeps is put on.
pub(crate) const HERO_PLOT: usize = 0;

pub(crate) fn hero_shelf_channels(doc: &ChartDoc) -> Option<ShelfChannels> {
    page_shelf_channels(doc.live_dashboard()?, &doc.composed)
}

/// [`hero_shelf_channels`], read from the page `live` and `composed` draw: the
/// page drawn, or the kept page a shelf preview replaced.
fn page_shelf_channels(
    live: &crate::pipeline::LiveDashboard,
    composed: &Composed,
) -> Option<ShelfChannels> {
    let path = &composed.plots.get(HERO_PLOT)?.path;
    // A dashboard that names charts takes no edits, so it offers no shelf.
    if live.names_charts() {
        return None;
    }
    let spec = live.spec();
    let plot = brightfield_spec::edit::plot_at_path(spec, path)?;
    ShelfChannels::of_plot(plot)
}

/// What the hero's axes and colour read on their settings lists, from the live
/// spec at the hero's path: the values the plot resolves to, with `channels`
/// saying what each axis holds, so a title can be told from the column's own
/// name.
///
/// The rows found by name are judged against the scales the hero was drawn
/// against, which the composed plot holds, so a row the render crate says does
/// not apply to the axis it drew carries its reason. Colour's are judged by the
/// same scales and by the marks the hero drew.
fn hero_axis_settings(
    doc: &ChartDoc,
    channels: &ShelfChannels,
    table: &[brightfield_engine::ColumnProfile],
) -> Option<ChannelSettings> {
    page_axis_settings(doc, doc.live_dashboard()?, &doc.composed, channels, table)
}

/// [`hero_axis_settings`], read from the page `live` and `composed` draw.
fn page_axis_settings(
    doc: &ChartDoc,
    live: &crate::pipeline::LiveDashboard,
    composed: &Composed,
    channels: &ShelfChannels,
    table: &[brightfield_engine::ColumnProfile],
) -> Option<ChannelSettings> {
    let hero = composed.plots.get(HERO_PLOT)?;
    let spec = live.spec();
    let plot = brightfield_spec::edit::plot_at_path(spec, &hero.path)?;
    // Colour's auto pivot is read from the whole table's profile of its column.
    let moments = match &channels.colour {
        Binding::Column(name) => table
            .iter()
            .find(|p| &p.name == name)
            .and_then(|p| p.moments.as_ref()),
        _ => None,
    };
    // The format the rule gives each axis's column from its type, which a format row
    // holding exactly it reads as auto.
    let (x, y) = doc.rule_formats(HERO_PLOT, plot, channels);
    Some(
        ChannelSettings::of_plot_profiled(
            spec,
            plot,
            &hero.path,
            channels,
            &hero.scales,
            &hero.marks,
            moments,
        )
        .with_rule_formats(x.as_deref(), y.as_deref())
        .with_rows_past(hero.rows_past),
    )
}

/// Every Mosaic mark judged against the hero plot's current channels, column
/// types and projection, for the mark cell's list.
fn hero_offered_marks(
    doc: &ChartDoc,
    table: &[brightfield_engine::ColumnProfile],
) -> Option<Vec<crate::shelf::ListMark>> {
    page_offered_marks(doc.live_dashboard()?, &doc.composed, table)
}

/// [`hero_offered_marks`], read from the page `live` and `composed` draw.
fn page_offered_marks(
    live: &crate::pipeline::LiveDashboard,
    composed: &Composed,
    table: &[brightfield_engine::ColumnProfile],
) -> Option<Vec<crate::shelf::ListMark>> {
    let hero = composed.plots.get(HERO_PLOT)?;
    let spec = live.spec();
    let plot = brightfield_spec::edit::plot_at_path(spec, &hero.path)?;
    Some(crate::shelf::offer_marks(plot, table))
}

impl MeridianApp {
    /// Load the page the chart's shelf draws (a column under the list's cursor or a chip's, a
    /// column kept, a typed settings row) on a worker, drawing the page the window has until it
    /// lands (`ChartDoc::poll_shelf_load`). A page's load opens a DuckDB session over the chart's
    /// data and runs every mark, which over a file of thousands of rows held the window's thread
    /// long enough for macOS to show the wait cursor on each column changed.
    ///
    /// `main` turns it on. It is off by default so a suite that previews or keeps a column in
    /// one frame reads the page in the next without waiting on a thread.
    #[must_use]
    pub fn loading_shelf_pages_on_a_worker(mut self) -> Self {
        self.shelf_pages_on_a_worker = true;
        self
    }

    /// [`Self::loading_shelf_pages_on_a_worker`] for a window already built, or `false` to load
    /// them on the window's thread again.
    pub fn set_loading_shelf_pages_on_a_worker(&mut self, on: bool) {
        self.shelf_pages_on_a_worker = on;
    }

    /// **Take back the last column kept from the shelf**, from whichever way
    /// `undo` was asked: the key with the pane or the band holding the keys,
    /// the list's `u` or `⌘Z`, or a click on the status band.
    ///
    /// The page is redrawn by [`ChartDoc::undo_shelf_edit`]; what it leaves for
    /// the window is the band, whose cells read the channels the spec binds
    /// and so name the column taken back to, and an open list, whose cursor
    /// goes to the column its channel holds again. Returns whether an edit was
    /// taken back.
    pub(super) fn shelf_undo(&mut self) -> bool {
        if self.charts.doc.undo_shelf_edit().is_none() {
            return false;
        }
        self.rebind_shelf();
        true
    }

    /// Rebind the shelf to a keep that landed after its page loaded on a
    /// worker. The band and an open list take the channels, settings and marks
    /// of the page kept, which a preview asked for over the keep may have
    /// replaced on screen. The list's cursor goes to the column kept if it
    /// rested on the column held before; one the reader moved stays.
    pub(super) fn rebind_shelf_after_keep(&mut self) {
        let Some((live, composed)) = self.charts.doc.shelf_kept_page() else {
            return;
        };
        let Some(channels) = page_shelf_channels(live, composed) else {
            return;
        };
        let (settings, marks) = {
            let table = node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
            (
                page_axis_settings(&self.charts.doc, live, composed, &channels, table),
                page_offered_marks(live, composed, table),
            )
        };
        if let Some(band) = self.charts.shelf.band.as_mut() {
            band.set_channels(channels.clone());
        }
        self.protocol
            .doc
            .model
            .rehold_column_list(channels, settings, marks);
    }

    /// Set the shelf band's cells, and an open list's cursor, to the channels
    /// the page drawn binds: what a page loaded by `u` or by the Versions panel
    /// leaves for the window, since the band reads what it was last given.
    pub(super) fn rebind_shelf(&mut self) {
        // This rebinds to any keep that landed too, so the next frame need not.
        self.charts.doc.take_shelf_keep_landed();
        if let Some(channels) = hero_shelf_channels(&self.charts.doc) {
            if let Some(band) = self.charts.shelf.band.as_mut() {
                band.set_channels(channels.clone());
            }
            let (settings, marks) = {
                let table = node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
                (
                    hero_axis_settings(&self.charts.doc, &channels, table),
                    hero_offered_marks(&self.charts.doc, table),
                )
            };
            if let Some(settings) = settings {
                self.protocol.doc.model.set_column_list_settings(settings);
            }
            if let Some(marks) = marks {
                self.protocol.doc.model.set_column_list_marks(marks);
            }
            self.protocol.doc.model.rebind_column_list(channels);
        }
    }

    /// Whether the hero's pane is the focused one — the pane the shelf band
    /// hangs in, and the situation `e` is taken in.
    pub(super) fn hero_has_focus(&self) -> bool {
        self.ws().focus() == Some(PaneKey::new(CHART))
    }

    /// **Give the shelf band and its list their keys**, ahead of every other
    /// bare key.
    ///
    /// Three levels, one a press. With the hero's pane focused, `e` — the
    /// registry's key for `set-channel` — hands the keys to the band; the band's
    /// own keys then open a cell, and a cell opens the Outline's list of that
    /// channel's columns, which takes the keys from there. `Esc` steps back the
    /// same way: the list's query, the list, the band's cell, the band, then the
    /// pane. While the shelf holds them its bare keys are its own and no other
    /// handler sees them, so `x` opens the x cell and does not cycle the axis
    /// lock; with the pane holding them `x` is the axis lock's as before.
    ///
    /// **Why this runs before [`Self::overlay_open_keys`]**: `/` is the list's
    /// query and the registry's jump, and a space or a `?` typed into a query is
    /// text and not a palette or a help sheet.
    ///
    /// The shelf lets go where the pane does: another pane takes focus, the
    /// graph takes the canvas, or the frame before drew no band. **A press in
    /// the Outline while it draws the shelf's list is not another pane taking
    /// focus**: the list is the shelf's, so the press is the shelf's and the
    /// hero's pane keeps the focus, which is how a click on a row reaches the
    /// list and keeps its column.
    ///
    /// What the list reported — a key's, or the pointer's on the frame before —
    /// is acted on here, on a frame with a key in it and on one without:
    /// [`Self::shelf_apply`].
    pub(super) fn shelf_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        let last = self.charts.shelf.drawn.take();
        // A click on a cell opened it on the band, which is the same way in as
        // the key: the pane is focused, the band holds the keys, the list opens.
        if last.as_ref().is_some_and(|d| d.clicked.is_some()) {
            self.ws_mut().set_focus(PaneKey::new(CHART));
            self.charts.shelf.holds = true;
            self.shelf_sync_list();
        }
        // A click on a part of an axis is the same way in again, on that part's
        // row. It is taken whether or not a band was drawn, so a request made on
        // a frame the band was not drawn on is not held for a later one.
        if let Some(hit) = self.charts.doc.take_axis_request() {
            if last.is_some() {
                self.shelf_open_axis(hit);
            }
        }
        if self.ws().focus() == Some(PaneKey::new(OUTLINE))
            && self.protocol.doc.model.column_list().is_some()
        {
            self.ws_mut().set_focus(PaneKey::new(CHART));
        }
        if graph_on_canvas || last.is_none() || !self.hero_has_focus() {
            self.shelf_release();
            // A chart that draws no band, such as one with no live spec behind
            // it, has no shelf for `e` to open, and `e` says so.
            let on_chart = self
                .situation()
                .selected
                .contains(&brightfield_keys::Selected::Chart);
            if on_chart
                && last.is_none()
                && self.hero_has_focus()
                && self.overlay.is_none()
                && !ctx.egui_wants_keyboard_input()
                && shelf_entry_key()
                    .is_some_and(|key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)))
            {
                self.refuse_key(ctx, "set-channel");
            }
            return;
        }
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let mut owned = self.charts.shelf.holds;
        let mut at = 0;
        let mut fed = false;
        while at < events.len() {
            if self.protocol.doc.model.column_list().is_some() {
                let reports = self.protocol.doc.model.feed_column_list(&events[at..]);
                self.shelf_apply(reports);
                fed = true;
                break;
            }
            let event = &events[at];
            at += 1;
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            // `u` and `⌘Z` take back the last kept column from the band at any
            // level, with a cell open or none.
            if self.charts.shelf.holds && crate::shelf::undoes(*key, *modifiers) {
                owned = true;
                self.answered(crate::shelf::UNDO);
                self.shelf_undo();
                continue;
            }
            if !modifiers.is_none() {
                continue;
            }
            if self.charts.shelf.holds {
                owned = true;
                self.shelf_band_key(*key, *modifiers);
            } else if shelf_entry_key() == Some(*key) {
                self.charts.shelf.holds = true;
                owned = true;
                self.answered("set-channel");
            }
        }
        // A frame with no key for the list still carries what the pointer
        // did to it on the frame before: a row moved over, a row clicked.
        if !fed && self.protocol.doc.model.column_list().is_some() {
            let reports = self.protocol.doc.model.feed_column_list(&[]);
            if !reports.is_empty() {
                self.shelf_apply(reports);
                ctx.request_repaint();
            }
        }
        if owned {
            let typing = self
                .protocol
                .doc
                .model
                .column_list()
                .is_some_and(crate::shelf::ColumnList::typing);
            // egui reads `Tab` at the head of a pass, before any code of ours
            // runs, as a request to move focus to the next widget that takes
            // it. A key the shelf owns must not also be that: the widget that
            // took focus would hold the keyboard, `egui_wants_keyboard_input`
            // would answer for it, and the next `j` would reach no list. The
            // request is withdrawn here, ahead of the pass's widgets.
            if events.iter().any(is_bare_tab) {
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            ctx.input_mut(|i| i.events.retain(|e| !shelf_owns(e, typing)));
        }
    }

    /// **Open the settings of the axis a click landed on, on the row its part
    /// belongs to**: the title to `title`, the tick labels to `format`, the axis
    /// line to `range`. It is the way `x` or `y`, `Tab` and the `j`s down to the
    /// row would go: the pane is focused, the band holds the keys and has the
    /// channel's cell open, and the list is turned to the settings with its
    /// cursor on the row. A preview of a column belongs to the columns, so it is
    /// backed out of, as `Tab` backs it out. With the navigator rail shut the
    /// list is the card hung from the cell, which draws the same list.
    fn shelf_open_axis(&mut self, hit: crate::pipeline::AxisHit) {
        use brightfield_render::channel::Channel;
        let channel = match hit.channel {
            Channel::X => ShelfChannel::X,
            Channel::Y => ShelfChannel::Y,
            _ => return,
        };
        let row = match hit.part {
            crate::pipeline::AxisPart::Title => crate::shelf::TITLE_ROW,
            crate::pipeline::AxisPart::Labels => crate::shelf::FORMAT_ROW,
            crate::pipeline::AxisPart::Line => crate::shelf::RANGE_ROW,
        };
        if !self.shelf_go_to(channel) {
            return;
        }
        if self.protocol.doc.model.open_column_list_on_row(row) {
            self.charts.doc.drop_shelf_preview();
        }
    }

    /// **Open `channel`'s cell on the shelf**, as its key does from the band:
    /// the hero pane is focused, the band holds the keys, and the cell's list
    /// opens. `false` when no band has been drawn to open it on.
    pub(super) fn shelf_go_to(&mut self, channel: ShelfChannel) -> bool {
        let Some(band) = self.charts.shelf.band.as_mut() else {
            return false;
        };
        band.activate(channel);
        self.ws_mut().set_focus(PaneKey::new(CHART));
        self.charts.shelf.holds = true;
        self.charts.shelf.opened_this_frame = true;
        self.shelf_sync_list();
        true
    }

    /// A bare key while the band has the keys and no list is open.
    ///
    /// `Esc` with no cell open hands the keys back to the pane, which is the
    /// level the band's own `back-out-of-shelf` has no cell left to leave.
    fn shelf_band_key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let Some(band) = self.charts.shelf.band.as_mut() else {
            return;
        };
        if key == egui::Key::Escape && band.active().is_none() {
            self.charts.shelf.holds = false;
            self.answered("back-out-of-shelf");
            return;
        }
        band.press(key, modifiers);
        self.shelf_sync_list();
    }

    /// Open the Outline's list on the band's open cell, or close it where no
    /// cell is open. Switching onto a different cell drops any standing shelf
    /// preview first so settings and mark availability are always judged
    /// against the kept plot rather than another cell's preview.
    fn shelf_sync_list(&mut self) {
        let Some(active) = self.charts.shelf.band.as_ref().map(|b| b.active()) else {
            return;
        };
        match active {
            Some(channel) => {
                let open = self.protocol.doc.model.column_list().map(|l| l.channel());
                if open != Some(channel) {
                    self.charts.doc.drop_shelf_preview();
                    if let Some(channels) = hero_shelf_channels(&self.charts.doc) {
                        if let Some(band) = self.charts.shelf.band.as_mut() {
                            band.set_channels(channels);
                        }
                    }
                    let channels = self
                        .charts
                        .shelf
                        .band
                        .as_ref()
                        .expect("band checked above")
                        .channels()
                        .clone();
                    self.protocol.doc.model.open_column_list(
                        &self.charts.shelf.tile,
                        channel,
                        channels.clone(),
                    );
                    let (settings, marks) = {
                        let table =
                            node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
                        (
                            hero_axis_settings(&self.charts.doc, &channels, table),
                            hero_offered_marks(&self.charts.doc, table),
                        )
                    };
                    if let Some(settings) = settings {
                        self.protocol.doc.model.set_column_list_settings(settings);
                    }
                    if let Some(marks) = marks {
                        self.protocol.doc.model.set_column_list_marks(marks);
                    }
                }
            }
            None => self.protocol.doc.model.close_column_list(),
        }
    }

    /// **Act on what the list decided**, by its keys or by the pointer.
    ///
    /// - The cursor moved to a column: the hero is drawn with it on the open
    ///   cell's channel, as a preview ([`ChartDoc::preview_shelf_column`]),
    ///   and the window is not marked unsaved. Of the moves in one batch only
    ///   the last is drawn, so a key held down loads the page once a frame and
    ///   not once a row.
    /// - A column kept, by `Enter` or a click: it is kept
    ///   ([`ChartDoc::keep_shelf_column`]), which joins its edits to the edits
    ///   Save writes; the list closes and the band keeps the keys, as the cell
    ///   is left with its column chosen.
    /// - `Esc` out of the list: the preview is backed out of, and the hero is
    ///   drawn as it was kept; the list closes and the band's cell with it.
    /// - Another channel named, by letter or by `h` `l`: the preview, which
    ///   belongs to the cell it was made in, is backed out of, and that cell
    ///   opens.
    /// - `u`, or `⌘Z` from the query: the preview is backed out of and the last
    ///   kept column is taken back ([`Self::shelf_undo`]); the list stays open
    ///   with its cursor on the column the channel holds again.
    /// - `Tab` turned the list to the channel's settings, an axis's or colour's:
    ///   the preview is backed out of, and the rows read the chart as it was kept.
    /// - A typed settings row's field holds a value (the title's words, a tick
    ///   count): the hero is drawn with it as a preview
    ///   ([`ChartDoc::preview_axis_row`]), and of the previews in one batch the
    ///   last is the one drawn; the field emptied, refused or dropped by `Esc`
    ///   backs the preview out, and `Enter` keeps the value as a step is kept.
    fn shelf_apply(&mut self, reports: Vec<ListReport>) {
        let Some(band) = self.charts.shelf.band.as_mut() else {
            return;
        };
        let table: &[brightfield_engine::ColumnProfile] =
            node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
        let mut moved: Option<(ShelfChannel, String)> = None;
        // Whether the batch leaves the list closed — the last report that
        // decides it wins. Closed once the batch is read, because the profile
        // the columns are checked against is borrowed from the same model.
        let mut close = false;
        // Whether the batch asked to take back the last kept column, done once
        // the batch is read for the reason `close` is.
        let mut undo = false;
        // Whether a settings row was written, so the open list reads the chart as
        // it is now.
        let mut rewrote = false;
        // The last typed-row preview of the batch: `Some(None)` takes the preview
        // back, `None` leaves the page as it is.
        let mut previewed: Option<Option<RowEdit>> = None;
        for report in reports {
            match report {
                ListReport::Moved(column) => {
                    previewed = None;
                    moved = band.active().map(|channel| (channel, column));
                }
                ListReport::Kept(column) => {
                    moved = None;
                    if let Some(channel) = band.active() {
                        if channel == ShelfChannel::Mark {
                            if let Some(kind) =
                                brightfield_spec::vocab::MarkKind::from_wire(&column)
                            {
                                self.charts.doc.keep_shelf_mark(HERO_PLOT, kind);
                            }
                        } else {
                            self.charts
                                .doc
                                .keep_shelf_column(HERO_PLOT, channel, &column, table);
                        }
                    }
                    band.leave();
                    close = true;
                }
                ListReport::BackedOut => {
                    moved = None;
                    self.charts.doc.drop_shelf_preview();
                    band.leave();
                    close = true;
                }
                ListReport::GoTo(channel) | ListReport::Beside(channel) => {
                    moved = None;
                    self.charts.doc.drop_shelf_preview();
                    band.activate(channel);
                    close = false;
                }
                ListReport::Undo => {
                    moved = None;
                    undo = true;
                }
                // A preview belongs to the columns: turned to the settings or
                // set tab, the chart is drawn as it was kept, and those tabs
                // read that chart. Turned back, the list reports the column its
                // cursor lands on, which is drawn as a preview as any move is.
                ListReport::Turned(ListTab::Settings | ListTab::Set) => {
                    moved = None;
                    self.charts.doc.drop_shelf_preview();
                }
                ListReport::Turned(ListTab::Columns) => {}
                // A settings row stepped, clicked or put back to auto: written to
                // the plot and drawn at once. The list is handed the rows again
                // once the batch is read, below.
                ListReport::Set(edit) => {
                    moved = None;
                    previewed = None;
                    rewrote |= self.charts.doc.set_axis_row(HERO_PLOT, &edit);
                }
                // A typed row's field holds a value: drawn, not kept. Of the
                // previews in one batch only the last is drawn, as of the moves.
                ListReport::Preview(edit) => {
                    moved = None;
                    previewed = Some(edit);
                }
                // The status band derives its refusal line each frame from the
                // open field's own refusal, so this report only drops any
                // standing preview.
                ListReport::Refused(_) => {
                    moved = None;
                    previewed = Some(None);
                }
            }
        }
        match previewed {
            Some(Some(edit)) => {
                self.charts.doc.preview_axis_row(HERO_PLOT, &edit);
            }
            Some(None) => {
                self.charts.doc.drop_shelf_preview();
            }
            None => {}
        }
        if let Some((channel, column)) = moved {
            if channel == ShelfChannel::Mark {
                if let Some(kind) = brightfield_spec::vocab::MarkKind::from_wire(&column) {
                    self.charts.doc.preview_shelf_mark(HERO_PLOT, kind);
                }
            } else {
                self.charts
                    .doc
                    .preview_shelf_column(HERO_PLOT, channel, &column, table);
            }
        }
        if undo {
            self.shelf_undo();
        }
        if rewrote {
            self.rebind_shelf();
        }
        if close {
            self.protocol.doc.model.close_column_list();
        }
    }

    /// Hand every key back to the pane: the band's cell closes, its list closes,
    /// a column it was previewing is backed out of, and the band lets go.
    fn shelf_release(&mut self) {
        if let Some(band) = self.charts.shelf.band.as_mut() {
            band.leave();
        }
        // A column the list drew and nobody kept goes with the list. A column
        // an Outline chip is drawing is the chip's, and goes with the pointer.
        #[cfg(feature = "bench-hooks")]
        let pinned_by_bench = self.charts.doc.bench_preview_pinned();
        #[cfg(not(feature = "bench-hooks"))]
        let pinned_by_bench = false;
        if !self.chip_preview_is_up() && !pinned_by_bench {
            self.charts.doc.drop_shelf_preview();
        }
        if self.charts.shelf.holds {
            self.charts.shelf.holds = false;
            self.protocol.doc.model.close_column_list();
        }
        self.charts.doc.set_shelf_refusal(None);
    }

    /// **Hang the shelf's list from its cell as a card, while the navigator rail
    /// is shut or too short to host the picker.**
    ///
    /// The list is the Outline's, and the Outline lives in the navigator rail:
    /// when the rail is shut (or too short beneath open places and a multi-step
    /// spine to give the picker its minimum visible height), the Outline skips
    /// drawing it and the list is drawn as a card, [`crate::shelf::CARD_WIDTH`]
    /// wide, from the open cell down over the plot
    /// ([`crate::protocol::ProtocolModel::show_column_list_card`]). When the
    /// Outline draws the list in the rail this returns early, so the list is on
    /// screen once whichever way the rail is set.
    ///
    /// Drawn after the panes, over them, with the band's cells as this frame
    /// drew them. What the card decides is acted on with the keys', on the
    /// next frame: [`Self::shelf_apply`].
    pub(super) fn shelf_card(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        self.charts.shelf.card = None;
        if graph_on_canvas
            || (self.spine_width == crate::spine::SpineWidth::List
                && !self.protocol.doc.shelf_list_needs_card)
        {
            return;
        }
        let Some(band) = self.charts.shelf.drawn.as_ref() else {
            return;
        };
        let allow_outside_close = !self.charts.shelf.opened_this_frame;
        self.charts.shelf.card = self.protocol.doc.model.show_column_list_card_with_dismiss(
            ctx,
            &band.cells,
            self.mode,
            allow_outside_close,
        );
    }

    /// The card the shelf's list was drawn as on the last frame, with the
    /// navigator rail shut. `None` with the rail open, where the Outline draws
    /// the list, and on a frame with no list open.
    #[must_use]
    pub fn shelf_card_drawn(&self) -> Option<&CardDrawn> {
        self.charts.shelf.card.as_ref()
    }

    /// **Give the Outline its `z` and a channel while a dashboard holds the
    /// canvas.**
    ///
    /// The Protocol grammar is fed while the graph is on the canvas (see the
    /// comment over that feed in [`Self::draw`]), and the Outline's rows answer
    /// in the Protocol context. So with the dashboard there, the Outline
    /// holding the keys — its pane focused, no list of the shelf's drawn in it,
    /// no overlay open and no widget typing — is fed the chord: `z`, then `x`,
    /// `y` or `c`, through [`crate::protocol::ProtocolModel::feed_column_chord`]. The rest of
    /// the grammar drives the graph, which is not on the canvas to be driven.
    ///
    /// The keys the chord takes are taken out of the frame's input, so the
    /// `x` after a `z` does not also cycle the axis lock. A `z` left pending
    /// when the Outline lets go of the keys is let go with them: the next
    /// letter typed elsewhere is not the chord's.
    pub(super) fn outline_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if graph_on_canvas {
            return;
        }
        if self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.front_door_is_live()
            || self.ws().focus() != Some(PaneKey::new(OUTLINE))
            || self.protocol.doc.model.column_list().is_some()
        {
            self.protocol.doc.model.drop_chord();
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let taken: Vec<bool> = events
            .iter()
            .map(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => self.protocol.doc.model.feed_column_chord(*key, *modifiers),
                _ => false,
            })
            .collect();
        if taken.contains(&true) {
            let mut at = 0;
            ctx.input_mut(|i| {
                i.events.retain(|_| {
                    let keep = !taken.get(at).copied().unwrap_or(false);
                    at += 1;
                    keep
                });
            });
            ctx.request_repaint();
        }
    }

    /// Whether the chart document's preview is the one an Outline chip put up.
    fn chip_preview_is_up(&self) -> bool {
        match (
            &self.charts.shelf.chip_preview,
            self.charts.doc.shelf_preview_asked(),
        ) {
            (Some((channel, column)), Some((up, shown))) => *channel == up && column == shown,
            _ => false,
        }
    }

    /// **Keep a column put on a channel from the Outline** — by `z` and the
    /// channel, by a chip on its row, or by the palette — on the hero, as the
    /// band's list keeps one: [`ChartDoc::keep_shelf_column`] on the hero's
    /// plot, which draws it, joins its edits to the edits Save writes and marks
    /// the window unsaved. One route for the list's keep and this one, so the
    /// two leave the same spec for the same column.
    ///
    /// Only while the hero is drawn with its band, which is the dashboard on
    /// the canvas: a column put while the graph holds it is dropped, because a
    /// chart edit nobody can see, and that `u` there would not take back, is
    /// not one the window makes.
    pub(super) fn outline_put(&mut self, graph_on_canvas: bool) {
        let Some((channel, column)) = self.protocol.doc.model.take_column_put() else {
            return;
        };
        if graph_on_canvas || self.charts.shelf.drawn.is_none() {
            return;
        }
        let table: &[brightfield_engine::ColumnProfile] =
            node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
        self.charts.shelf.chip_preview = None;
        self.charts
            .doc
            .keep_shelf_column(HERO_PLOT, channel, &column, table);
    }

    /// **Draw the hero with the column of the Outline chip the pointer is on**,
    /// on the chip's channel, as a preview: [`ChartDoc::preview_shelf_column`],
    /// the route the band's list previews by, so the band's cell for that
    /// channel says *preview* and names the column, and Save's edits are left
    /// as they were. The pointer leaving the chip backs out of it
    /// ([`ChartDoc::drop_shelf_preview`]) and the kept chart is drawn again.
    pub(super) fn outline_chip_preview(&mut self, graph_on_canvas: bool) {
        let on = self
            .protocol
            .doc
            .outline_chips
            .iter()
            .find(|c| c.hovered)
            .map(|c| (c.channel, c.column.clone()))
            .filter(|_| !graph_on_canvas && self.charts.shelf.drawn.is_some());
        match on {
            Some((channel, column)) => {
                if self.charts.shelf.chip_preview.as_ref() == Some(&(channel, column.clone())) {
                    return;
                }
                let table: &[brightfield_engine::ColumnProfile] =
                    node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
                self.charts
                    .doc
                    .preview_shelf_column(HERO_PLOT, channel, &column, table);
                self.charts.shelf.chip_preview = Some((channel, column));
            }
            None => {
                if self.chip_preview_is_up() {
                    self.charts.doc.drop_shelf_preview();
                }
                self.charts.shelf.chip_preview = None;
            }
        }
    }

    /// The column verbs the Outline drew on the last frame — the chips on the
    /// column row under the pointer, and which the pointer was on.
    #[must_use]
    pub fn outline_chips(&self) -> &[crate::protocol::OutlineChipDrawn] {
        &self.protocol.doc.outline_chips
    }

    /// The band under the hero's header, as the last frame drew it. `None` on a
    /// frame whose canvas drew no band: a document with no live spec, a window
    /// whose shelf is switched off, or a canvas that is not the dashboard.
    #[must_use]
    pub fn shelf_drawn(&self) -> Option<&BandDrawn> {
        self.charts.shelf.drawn.as_ref()
    }

    /// The shelf band's state, once a frame has drawn it.
    #[must_use]
    pub fn shelf_band(&self) -> Option<&ShelfBand> {
        self.charts.shelf.band.as_ref()
    }

    /// Whether the band has the keys, as `e` gives them and `Esc` takes them
    /// back.
    #[must_use]
    pub fn shelf_holds_keys(&self) -> bool {
        self.charts.shelf.holds
    }

    /// Whether the shelf's column list takes the typing: its query, or a typed
    /// row's field, while the shelf holds the keys. Neither is an egui text
    /// field.
    pub(super) fn shelf_takes_typing(&self) -> bool {
        self.charts.shelf.holds
            && self
                .protocol
                .doc
                .model
                .column_list()
                .is_some_and(crate::shelf::ColumnList::typing)
    }

    /// Draw the shelf band under the hero's header, or draw none.
    ///
    /// The band is authoring chrome: a picture of the dashboard that derives
    /// from the spec alone, as `brightfield-shot` makes it, draws none, and the
    /// capture path switches it off. It is on in a live window.
    pub fn set_shelf_band_drawn(&mut self, drawn: bool) {
        self.charts.shelf.enabled = drawn;
        if !drawn {
            self.shelf_release();
            self.charts.shelf.drawn = None;
        }
    }
}
