//! Shelf column, mark, and settings list state, filtering, and keyboard handling.

use brightfield_engine::ColumnMoments;
use brightfield_keys::dispatch::DispatchContext;
use brightfield_render::past_ends::PastEnds;
use brightfield_render::scale::log_ends_refused;
use brightfield_workbench::channel::ShelfChannel;

use super::settings::{
    end_number, end_text, format_specifier, log_refusal, opacity_number, pivot_number, row_key,
    size_number, steps_count, ticks_count, ChannelSettings, ColourScaleFacts, Ends,
    FormatPreferenceOffer, Number, RowEdit, RowStep, SettingRow, SettingValue, DOMAIN_ROW,
    FORMAT_ROW, LEGEND_ROW, LOG_CANNOT, NO_TITLE, OPACITY_ROW, PIVOT_ROW, RANGE_ROW, SCALE_ROW,
    SIZE_ROW, STEPS_ROW, SUMMARY_ROW, TITLE_NEEDS_TEXT, TITLE_ROW,
};
use super::{chord_token, key_token, shelf_keys, ShelfChannels, UNDO};
use crate::column_mark::ColumnMarkIndex;
use crate::shelf_edit::{default_marks, ListMark};

// ---------------------------------------------------------------------------
// The column list.
// ---------------------------------------------------------------------------

/// One column of the table, as the list offers it.
#[derive(Clone, Debug, PartialEq)]
pub struct ListColumn {
    /// The column's name.
    pub name: String,
    /// What the row says at its trailing end: the column's type — unless
    /// [`Self::moments`] is held, which the row draws a rug of in its place.
    pub kind: String,
    /// The numbers behind the column's spread, from the same profile the grid
    /// head's rug is drawn from. `Some` for a column the engine defines moments
    /// over, which is a numeric column with a value in it; `None` for any other,
    /// whose row keeps its type.
    pub moments: Option<ColumnMoments>,
}

/// What the window asks the list to open on.
#[derive(Clone, Debug)]
pub struct ColumnListRequest {
    /// The tile the cell belongs to, as the heading names it.
    pub tile: String,
    /// The channel whose list opens.
    pub channel: ShelfChannel,
    /// What each channel of the tile's mark is bound to, so the cursor opens on
    /// the column the channel holds and a switch of channel finds the next one's.
    pub channels: ShelfChannels,
    /// The table's columns, in the table's order.
    pub columns: Vec<ListColumn>,
}

/// What a key or a click decided, for the window to act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListReport {
    /// The cursor moved to this column — by a key, or by the pointer moving
    /// over its row — which the chart draws as a preview.
    Moved(String),
    /// `Enter`, or a click on its row, kept this column.
    Kept(String),
    /// `Esc` with the query empty: the reader backs out of the list.
    BackedOut,
    /// A channel's letter named this channel, and the list moved onto it.
    GoTo(ShelfChannel),
    /// `h` or `l` named the channel beside, and the list stays open on it.
    Beside(ShelfChannel),
    /// `u`, or `⌘Z` from the query: take back the last kept column, which is
    /// the window's to do, as the kept columns are the window's.
    Undo,
    /// `Tab`, or a click on the tab's word, turned the list to this tab. A
    /// column the cursor was previewing belongs to the columns, so the window
    /// backs it out when the list turns to the settings; turning back, the list
    /// reports the column its cursor lands on as it does when the query moves
    /// it.
    Turned(ListTab),
    /// A settings row was stepped, by `h` `l` or a click on its value, set to a
    /// value typed into its field and kept by `Enter`, or put back to auto by
    /// `⌫`: the window writes it to the plot.
    Set(RowEdit),
    /// A typed row's field holds a value the chart can draw: draw it, without
    /// keeping it. `None` takes the preview back, because the field was dropped,
    /// emptied, or holds a value the row refuses.
    Preview(Option<RowEdit>),
    /// The range row refused a range the axis cannot draw, and the field stays
    /// open: the window drops any preview, while the status band derives its
    /// refusal line each frame from the open field.
    Refused(String),
    /// The explorer accepted the offer beneath the format row to keep the
    /// axis's format specifier as the column's recorded preference.
    PreferFormat(FormatPreferenceOffer),
}

/// Which of its three states a channel's list is in: the table's columns, the
/// channel's settings, or every setting set on the chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListTab {
    /// The table's columns, offered to the channel.
    Columns,
    /// The channel's settings rows.
    Settings,
    /// Every value set on the chart, under its channel's name, the open
    /// channel's first.
    Set,
}

impl ListTab {
    /// The word the tab strip prints for this tab. On [`Self::Set`] the strip
    /// follows the word with the count of set rows across the chart.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Columns => "columns",
            Self::Settings => "settings",
            Self::Set => "set",
        }
    }
}

/// **A typed settings row's field while it is open**: the title's words or the
/// tick count, being typed.
///
/// The field opens on `Enter` with the row's value selected, so the first thing
/// typed replaces it and `⌫` clears it. While it is open it has the keys, as the
/// query line does: a letter is text, `Enter` keeps the value, `Esc` drops it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowField {
    /// The row the field is on: `title`, `ticks`, `size`.
    pub row: &'static str,
    /// What has been typed.
    pub text: String,
    /// Whether the whole text is selected, which the first key typed replaces.
    pub selected: bool,
    /// The sentence the row prints under itself while the field holds a value
    /// the row refuses, in words.
    pub refusal: Option<String>,
    /// The range row's second field. `None` on a row that holds one field.
    pub ends: Option<EndFields>,
}

/// Which end of a range the open field is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The low end, which opens first.
    Low,
    /// The high end, which `Enter` on the low moves to.
    High,
}

/// **The range row's two fields**: [`RowField::text`] holds the end under the
/// caret, and this holds the text of the other, so both are drawn side by side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndFields {
    /// The end the caret is in.
    pub on: End,
    /// What the other field holds.
    pub other: String,
}

/// The list of a channel's columns, with a query line.
///
/// Two states say who has the keys. While the rows have them, a letter is a
/// verb: `j` `k` move the cursor, `h` `l` and the channel letters go to another
/// channel, `/` gives the keys to the query. While the query has them, a letter
/// is text, and `Enter`, `Esc`, `Backspace` and the up and down arrows act as
/// keys: `a_letter_typed_in_the_query_is_text_and_not_a_verb` holds it.
/// The rows hold no query: leaving the query clears it.
#[derive(Clone, Debug)]
pub struct ColumnList {
    /// The verbs a key performed since the model last took them.
    keys_answered: Vec<&'static str>,
    pub(super) tile: String,
    pub(super) channel: ShelfChannel,
    pub(super) channels: ShelfChannels,
    pub(super) columns: Vec<ListColumn>,
    /// Every Mosaic mark, with why a greyed-out one cannot draw on the current
    /// plot. Populated with [`default_marks`] until [`Self::set_marks`] hands
    /// in the plot's own assessment.
    pub(super) marks: Vec<ListMark>,
    pub(super) query: String,
    pub(super) querying: bool,
    /// The row under the cursor, as an index into `columns` (or `marks` when
    /// `channel == ShelfChannel::Mark`).
    pub(super) cursor: Option<usize>,
    /// The cursor moved, so the next frame scrolls its row into view.
    pub(super) scroll: bool,
    /// Which list is showing: the columns, the channel's settings, or every
    /// setting set on the chart.
    pub(super) tab: ListTab,
    /// What the settings of each channel read, handed in by the window, which
    /// holds the plot. Empty until [`Self::set_settings`], and then a channel with no
    /// rows has no settings tab.
    pub(super) settings: ChannelSettings,
    /// The settings row under the cursor, as an index into the channel's rows.
    pub(super) row: Option<usize>,
    /// The set row under the cursor on [`ListTab::Set`], as `(channel, index)`
    /// into that channel's rows.
    pub(super) set_row: Option<(ShelfChannel, usize)>,
    /// A row kept visible on [`ListTab::Set`] after a step or scheme pick put
    /// it back to auto, so a second `h` or `l` acts on that row rather than
    /// jumping to whichever row shifted into its slot
    /// (`stepping_a_set_row_to_auto_keeps_it_under_the_cursor_until_moved`).
    pub(super) set_pinned: Option<(ShelfChannel, &'static str)>,
    /// Shared column marks for the table's columns, so the picker draws the
    /// same glyph and colour kind as the grid and Column Explorer.
    pub(super) column_marks: ColumnMarkIndex,
    /// The open field of a typed row, which has the keys while it is open.
    pub(super) field: Option<RowField>,
    /// The channel that owns the row whose field is open.
    pub(super) field_channel: Option<ShelfChannel>,
}

impl ColumnList {
    /// A list open on `request`'s channel, the cursor on the column it holds.
    #[must_use]
    pub fn new(request: ColumnListRequest) -> Self {
        let mut list = Self {
            keys_answered: Vec::new(),
            tile: request.tile,
            channel: request.channel,
            channels: request.channels,
            columns: request.columns,
            marks: default_marks(),
            query: String::new(),
            querying: false,
            cursor: None,
            scroll: true,
            tab: ListTab::Columns,
            settings: ChannelSettings::default(),
            row: None,
            set_row: None,
            set_pinned: None,
            column_marks: ColumnMarkIndex::new(),
            field: None,
            field_channel: None,
        };
        list.cursor = list.held();
        list
    }

    /// Hand the list the table's [`ColumnMarkIndex`] so column rows paint
    /// their shared glyph and kind colour.
    pub fn set_column_marks(&mut self, marks: ColumnMarkIndex) {
        self.column_marks = marks;
    }

    /// Hand the list every Mosaic mark judged against the plot on the shelf.
    /// When the list is on the mark cell with nothing typed, the cursor moves
    /// to the mark the plot holds now; with a query typed, the cursor stays on
    /// the same mark kind across reordering.
    pub fn set_marks(&mut self, marks: Vec<ListMark>) {
        let prev_kind = self
            .is_marks()
            .then(|| self.cursor.and_then(|i| self.marks.get(i)).map(|m| m.kind))
            .flatten();
        self.marks = marks;
        if self.is_marks() {
            if self.query.is_empty() {
                self.cursor = self.held();
                self.scroll = true;
            } else {
                self.cursor = prev_kind
                    .and_then(|k| self.marks.iter().position(|m| m.kind == k))
                    .or_else(|| {
                        let (order, matched) = self.order();
                        (matched > 0).then(|| order[0])
                    });
            }
        }
    }

    /// The marks offered on the mark cell's list, in their default order.
    #[must_use]
    pub fn marks(&self) -> &[ListMark] {
        &self.marks
    }

    /// Whether the list is open on the mark cell rather than a column channel.
    pub(super) fn is_marks(&self) -> bool {
        self.channel == ShelfChannel::Mark
    }

    /// Hand the list what the settings of each channel read. The cursor stays
    /// on its row by name; if that row is gone it stays where it was, as an index, and
    /// moves to the first row if the rows are fewer. On the set tab,
    /// the cursor stays on the same `(channel, row)` if still set, else lands on the same
    /// visual position among the remaining set rows (or clears to `None` once the list empties,
    /// as `window_set_tab_lists_resets_and_undoes_across_channels` checks).
    pub fn set_settings(&mut self, settings: ChannelSettings) {
        let prev_set_order = self.set_order();
        let prev_set_pos = self
            .set_row
            .and_then(|cur| prev_set_order.iter().position(|item| *item == cur));
        let prev_set_target = self
            .set_row
            .and_then(|(ch, i)| self.settings.rows(ch).get(i).map(|r| (ch, r.name)));
        // The cursor stays on its row by name: the summary row comes and goes at
        // the head of an axis, which moves the rows under it.
        let on = self
            .row
            .and_then(|r| self.settings.rows(self.channel).get(r))
            .map(|row| row.name);
        self.settings = settings;
        let rows = self.settings.rows(self.channel).len();
        self.row = on
            .and_then(|name| {
                self.settings
                    .rows(self.channel)
                    .iter()
                    .position(|row| row.name == name)
            })
            .or(self.row);
        if self.tab != ListTab::Columns && rows == 0 {
            self.tab = ListTab::Columns;
        }
        if self.tab != ListTab::Set {
            self.set_pinned = None;
        }
        self.row = self.row.filter(|r| *r < rows);
        if self.tab == ListTab::Settings && self.row.is_none() {
            self.row = self.setting_order().first().copied();
        }
        let new_set_order = self.set_order();
        self.set_row = prev_set_target
            .and_then(|(ch, name)| {
                new_set_order
                    .iter()
                    .copied()
                    .find(|&(c, i)| c == ch && self.settings.rows(c)[i].name == name)
            })
            .or_else(|| {
                prev_set_pos
                    .filter(|_| !new_set_order.is_empty())
                    .map(|pos| new_set_order[pos.min(new_set_order.len() - 1)])
            })
            .or_else(|| new_set_order.first().copied());
        if self.field.is_some() && self.active_setting().is_none() {
            self.field = None;
            self.field_channel = None;
        }
    }

    /// Update the out-of-range row counts held on the x and y range rows
    /// without disturbing the list's tab, cursor, or open field.
    pub fn set_rows_past(&mut self, past: PastEnds) {
        self.settings.set_rows_past(past);
    }

    /// **Turn the list to the channel's settings with the cursor on `row`**, as
    /// `Tab` and then `j` for each row down would: a click on a part of the
    /// axis lands on the row that part belongs to. The query and an open field
    /// are dropped, because the rows it narrowed to are not the ones the click
    /// asked for. Says whether the channel has a settings row of that name; a
    /// channel without one stays on the tab it was on.
    pub fn open_on_row(&mut self, row: &str) -> bool {
        let Some(at) = self.settings().iter().position(|r| r.name == row) else {
            return false;
        };
        self.query.clear();
        self.querying = false;
        self.field = None;
        self.field_channel = None;
        self.set_pinned = None;
        self.tab = ListTab::Settings;
        self.row = Some(at);
        self.scroll = true;
        true
    }

    /// The tab the list is on.
    #[must_use]
    pub fn tab(&self) -> ListTab {
        self.tab
    }

    /// The channel's settings rows, in the channel's order.
    #[must_use]
    pub fn settings(&self) -> &[SettingRow] {
        self.settings.rows(self.channel)
    }

    /// The channel and settings row under the cursor, on either the settings
    /// tab or the set tab.
    fn active_setting(&self) -> Option<(ShelfChannel, &SettingRow)> {
        match self.tab {
            ListTab::Set => self
                .set_row
                .and_then(|(ch, i)| self.settings.rows(ch).get(i).map(|r| (ch, r))),
            ListTab::Settings | ListTab::Columns => self
                .row
                .and_then(|i| self.settings().get(i).map(|r| (self.channel, r))),
        }
    }

    /// The settings row under the cursor, on either the settings tab or the set
    /// tab.
    #[must_use]
    pub fn setting_cursor(&self) -> Option<&SettingRow> {
        self.active_setting().map(|(_, row)| row)
    }

    /// The channel of the settings row under the cursor, on either the settings
    /// tab or the set tab.
    #[must_use]
    pub fn setting_cursor_channel(&self) -> Option<ShelfChannel> {
        self.active_setting().map(|(ch, _)| ch)
    }

    /// Whether the list has a settings tab: the channel has rows to show.
    pub(super) fn has_settings(&self) -> bool {
        !self.settings().is_empty()
    }

    /// The settings rows in the order the list draws them, as indices into
    /// [`Self::settings`]: with no query the channel's head rows in the
    /// channel's order, and with one the rows, found by name or not, whose name
    /// begins with the letters, then those that hold them. A row the query does
    /// not match is not drawn, as it is a name being looked for among a handful
    /// and not a column among a table's.
    pub(super) fn setting_order(&self) -> Vec<usize> {
        let rows = self.settings();
        let all: Vec<usize> = (0..rows.len()).collect();
        if self.query.is_empty() {
            return all.into_iter().filter(|i| !rows[*i].by_name).collect();
        }
        let named = |i: &usize| rows[*i].name.to_lowercase();
        let mut order: Vec<usize> = all
            .iter()
            .copied()
            .filter(|i| named(i).starts_with(&self.query))
            .collect();
        order.extend(
            all.iter()
                .copied()
                .filter(|i| !named(i).starts_with(&self.query) && named(i).contains(&self.query)),
        );
        order
    }

    /// The set rows across the chart in the order [`ListTab::Set`] draws them:
    /// grouped under their channels with the open channel first and the others
    /// in the band's order, narrowed by the query when one is typed. A row
    /// pinned by a step to auto stays in place until the cursor moves off it.
    pub(super) fn set_order(&self) -> Vec<(ShelfChannel, usize)> {
        let mut order = Vec::new();
        for channel in ChannelSettings::set_channels(self.channel) {
            let rows = self.settings.rows(channel);
            let set_indices: Vec<usize> = (0..rows.len())
                .filter(|&i| rows[i].set || self.set_pinned == Some((channel, rows[i].name)))
                .collect();
            if self.query.is_empty() {
                order.extend(set_indices.into_iter().map(|i| (channel, i)));
            } else {
                let named = |i: &usize| rows[*i].name.to_lowercase();
                order.extend(
                    set_indices
                        .iter()
                        .copied()
                        .filter(|i| named(i).starts_with(&self.query))
                        .map(|i| (channel, i)),
                );
                order.extend(
                    set_indices
                        .iter()
                        .copied()
                        .filter(|i| {
                            !named(i).starts_with(&self.query) && named(i).contains(&self.query)
                        })
                        .map(|i| (channel, i)),
                );
            }
        }
        order
    }

    /// The channel the list is on.
    #[must_use]
    pub fn channel(&self) -> ShelfChannel {
        self.channel
    }

    /// The tile the heading names.
    #[must_use]
    pub fn tile(&self) -> &str {
        &self.tile
    }

    /// What has been typed.
    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Whether the query has the keys.
    #[must_use]
    pub fn querying(&self) -> bool {
        self.querying
    }

    /// The open field of a typed settings row, with what has been typed in it.
    #[must_use]
    pub fn field(&self) -> Option<&RowField> {
        self.field.as_ref()
    }

    /// Whether text typed is taken as text: the query has the keys, or a typed
    /// row's field is open. The window leaves every key of such a frame to the
    /// list.
    #[must_use]
    pub fn typing(&self) -> bool {
        self.querying || self.field.is_some()
    }

    /// The channels the plot now binds, after an edit the list did not make
    /// — a column kept taken back. With nothing typed the cursor goes to the
    /// column its channel holds now; a query typed keeps the cursor where the
    /// query put it. Reports nothing: the page is already drawn from the
    /// channels the list was handed.
    pub fn rebind(&mut self, channels: ShelfChannels) {
        self.take_channels(channels);
        if self.query.is_empty() {
            self.cursor = self.held();
            self.scroll = true;
        }
    }

    /// Whether the band draws a cell for `channel`.
    fn has_cell(&self, channel: ShelfChannel) -> bool {
        self.channels.cells().contains(&channel)
    }

    /// Hold `channels`. A list open on a cell the mark no longer has goes to
    /// the mark's, as [`super::ShelfBand::set_channels`] puts the band.
    fn take_channels(&mut self, channels: ShelfChannels) {
        self.channels = channels;
        if !self.has_cell(self.channel) {
            self.channel = ShelfChannel::Mark;
            self.tab = ListTab::Columns;
            self.query.clear();
            self.querying = false;
            self.cursor = self.held();
        }
    }

    /// The channels the plot now binds after a keep landed late, and the
    /// settings and marks read from them, as [`Self::rebind`],
    /// [`Self::set_settings`] and [`Self::set_marks`] take them. A cursor
    /// resting on the row the list held, with no query, goes to the row it
    /// holds now, as [`Self::rebind`] puts it; one the reader moved off it
    /// stays where it is, on the mark cell on the same mark kind, since moving
    /// it would undo the move.
    pub fn rehold(
        &mut self,
        channels: ShelfChannels,
        settings: Option<ChannelSettings>,
        marks: Option<Vec<ListMark>>,
    ) {
        let on_held = self.query.is_empty() && self.cursor == self.held();
        let cursor = self.cursor;
        let mark = self
            .is_marks()
            .then(|| self.cursor.and_then(|i| self.marks.get(i)).map(|m| m.kind))
            .flatten();
        self.take_channels(channels);
        if let Some(settings) = settings {
            self.set_settings(settings);
        }
        if let Some(marks) = marks {
            self.set_marks(marks);
        }
        if on_held {
            self.cursor = self.held();
            self.scroll = true;
        } else if self.is_marks() {
            self.cursor = mark
                .and_then(|k| self.marks.iter().position(|m| m.kind == k))
                .or(self.cursor);
        } else {
            self.cursor = cursor;
        }
    }

    /// The column (or mark, on the mark cell) under the cursor.
    #[must_use]
    pub fn cursor(&self) -> Option<&str> {
        if self.is_marks() {
            self.cursor
                .and_then(|i| self.marks.get(i))
                .map(|m| m.kind.wire_name())
        } else {
            self.cursor
                .and_then(|i| self.columns.get(i))
                .map(|c| c.name.as_str())
        }
    }

    /// The column (or mark, on the mark cell) the list's channel holds: the
    /// row the list marks as held, which may differ from the cursor's.
    #[must_use]
    pub fn held_name(&self) -> Option<&str> {
        let i = self.held()?;
        if self.is_marks() {
            self.marks.get(i).map(|m| m.kind.wire_name())
        } else {
            self.columns.get(i).map(|c| c.name.as_str())
        }
    }

    /// The columns (or marks, on the mark cell) in the order the list draws
    /// them: those the query matches, then the rest. With no query it is the
    /// table's order (or, for marks, available marks ahead of greyed-out ones).
    #[must_use]
    pub fn display(&self) -> Vec<&str> {
        if self.is_marks() {
            self.order()
                .0
                .into_iter()
                .map(|i| self.marks[i].kind.wire_name())
                .collect()
        } else {
            self.order()
                .0
                .into_iter()
                .map(|i| self.columns[i].name.as_str())
                .collect()
        }
    }

    /// The index of the column (or mark) the list's channel holds.
    fn held(&self) -> Option<usize> {
        if self.is_marks() {
            return self
                .marks
                .iter()
                .position(|m| m.kind.wire_name() == self.channels.mark);
        }
        let name = self.channels.binding(self.channel)?.column()?;
        self.columns.iter().position(|c| c.name == name)
    }

    /// The columns (or marks) in drawing order, and how many of them the query
    /// matched.
    ///
    /// A name that begins with the letters leads one that only contains them,
    /// and every item is listed: one the query does not match is below the
    /// divider, not gone.
    pub(super) fn order(&self) -> (Vec<usize>, usize) {
        let len = if self.is_marks() {
            self.marks.len()
        } else {
            self.columns.len()
        };
        if self.query.is_empty() {
            return ((0..len).collect(), 0);
        }
        let named = |i: &usize| -> String {
            if self.is_marks() {
                self.marks[*i].kind.wire_name().to_lowercase()
            } else {
                self.columns[*i].name.to_lowercase()
            }
        };
        let all: Vec<usize> = (0..len).collect();
        let mut order: Vec<usize> = all
            .iter()
            .copied()
            .filter(|i| named(i).starts_with(&self.query))
            .collect();
        order.extend(
            all.iter()
                .copied()
                .filter(|i| !named(i).starts_with(&self.query) && named(i).contains(&self.query)),
        );
        let matched = order.len();
        order.extend(
            all.iter()
                .copied()
                .filter(|i| !named(i).contains(&self.query)),
        );
        (order, matched)
    }

    /// Put the cursor on `to`, and report the choice when it is a new one.
    ///
    /// On the mark cell, landing on an available mark previews it; landing on a
    /// greyed-out mark drops any standing preview so the chart stays drawn as
    /// kept while the reader inspects why the mark cannot draw.
    pub(super) fn land(&mut self, to: Option<usize>, out: &mut Vec<ListReport>) {
        if self.cursor == to {
            return;
        }
        self.cursor = to;
        self.scroll = true;
        if let Some(i) = to {
            if self.is_marks() {
                if let Some(mark) = self.marks.get(i) {
                    if mark.available() {
                        out.push(ListReport::Moved(mark.kind.wire_name().to_string()));
                    } else {
                        out.push(ListReport::Preview(None));
                    }
                }
            } else {
                out.push(ListReport::Moved(self.columns[i].name.clone()));
            }
        }
    }

    /// Move the cursor `by` rows through the rows as drawn, and stop at the ends.
    /// On the settings and set tabs the cursor moves and nothing is reported: a
    /// settings row has no column to preview.
    fn step(&mut self, by: isize, out: &mut Vec<ListReport>) {
        match self.tab {
            ListTab::Settings => {
                self.step_setting(by);
                return;
            }
            ListTab::Set => {
                self.step_set(by);
                return;
            }
            ListTab::Columns => {}
        }
        let (order, _) = self.order();
        let Some(last) = order.len().checked_sub(1) else {
            return;
        };
        let at = self.cursor.and_then(|c| order.iter().position(|i| *i == c));
        let next = match at {
            None if by > 0 => 0,
            None => last,
            Some(i) => i.saturating_add_signed(by).min(last),
        };
        self.land(Some(order[next]), out);
    }

    /// Move the settings cursor `by` rows through the rows as drawn, and stop at
    /// the ends.
    fn step_setting(&mut self, by: isize) {
        let order = self.setting_order();
        let Some(last) = order.len().checked_sub(1) else {
            return;
        };
        let at = self.row.and_then(|r| order.iter().position(|i| *i == r));
        let next = match at {
            None if by > 0 => 0,
            None => last,
            Some(i) => i.saturating_add_signed(by).min(last),
        };
        self.row = Some(order[next]);
        self.scroll = true;
    }

    /// Move the set tab's cursor `by` rows through the set rows as drawn, and
    /// stop at the ends. Leaving a row pinned after a step to auto drops its
    /// pin so it leaves the list cleanly.
    fn step_set(&mut self, by: isize) {
        let order = self.set_order();
        let Some(last) = order.len().checked_sub(1) else {
            return;
        };
        let at = self
            .set_row
            .and_then(|r| order.iter().position(|i| *i == r));
        let next = match at {
            None if by > 0 => 0,
            None => last,
            Some(i) => i.saturating_add_signed(by).min(last),
        };
        let target = order[next];
        if self.set_row != Some(target) {
            let (ch, i) = target;
            if self.set_pinned != Some((ch, self.settings.rows(ch)[i].name)) {
                self.set_pinned = None;
            }
        }
        self.set_row = Some(target);
        self.scroll = true;
    }

    /// `Tab`: turn the list from the channel's columns to its settings, to
    /// the chart's set rows, and back to its columns
    /// (`tab_turns_the_x_list_to_its_settings_and_tab_again_turns_it_back`).
    ///
    /// A channel the list was handed no settings rows for stays on its columns.
    fn turn(&mut self, out: &mut Vec<ListReport>) {
        let next = match self.tab {
            ListTab::Columns => ListTab::Settings,
            ListTab::Settings => ListTab::Set,
            ListTab::Set => ListTab::Columns,
        };
        self.turn_to(next, out);
    }

    /// Turn the list to `tab`, as `Tab` does to the next one and a click on a
    /// word of the strip does to the tab it names. The tab the list is already
    /// on is left as it is, and so is a list with no settings rows.
    ///
    /// The query is kept across each turn and narrows the rows of the tab it
    /// turns to. Turning away from the columns reports [`ListReport::Turned`],
    /// so the window backs out a preview that belongs to the columns; turning
    /// back, the cursor goes where the columns' own rule puts it (the column the
    /// channel holds, or the best match for a query still typed), and a column
    /// that is not the held one is reported as a move, so the chart previews it
    /// again.
    pub(super) fn turn_to(&mut self, tab: ListTab, out: &mut Vec<ListReport>) {
        if tab == self.tab || !self.has_settings() {
            return;
        }
        self.set_pinned = None;
        self.tab = tab;
        self.scroll = true;
        out.push(ListReport::Turned(tab));
        match tab {
            ListTab::Settings => self.row = self.setting_order().first().copied(),
            ListTab::Set => self.set_row = self.set_order().first().copied(),
            ListTab::Columns => {
                self.cursor = self.held();
                self.requery(out);
            }
        }
    }

    /// The query changed: the cursor goes to the best match, and with an empty
    /// query back to the column the channel holds.
    fn requery(&mut self, out: &mut Vec<ListReport>) {
        match self.tab {
            ListTab::Settings => {
                self.row = self.setting_order().first().copied();
                self.scroll = true;
                return;
            }
            ListTab::Set => {
                self.set_pinned = None;
                self.set_row = self.set_order().first().copied();
                self.scroll = true;
                return;
            }
            ListTab::Columns => {}
        }
        let to = if self.query.is_empty() {
            self.held()
        } else {
            let (order, matched) = self.order();
            (matched > 0).then(|| order[0])
        };
        self.land(to, out);
    }

    /// `Enter`, or a click on a row: keep the row under the cursor. A greyed-out
    /// mark on the mark cell cannot be kept and reports nothing.
    pub(super) fn keep(&mut self, out: &mut Vec<ListReport>) {
        // On a settings or set row `Enter` sets no value of its own, since a step
        // is kept as it is made; it ends the query's typing and leaves the rows it
        // narrowed to, so `h` `l` and `⌫` reach the row it found. With no query
        // typing it opens the field of a row that takes typed text.
        if matches!(self.tab, ListTab::Settings | ListTab::Set) {
            if !std::mem::take(&mut self.querying) {
                self.open_field();
            }
            return;
        }
        if self.is_marks() {
            if let Some(mark) = self.cursor.and_then(|i| self.marks.get(i)) {
                if mark.available() {
                    out.push(ListReport::Kept(mark.kind.wire_name().to_string()));
                    self.querying = false;
                }
            }
            return;
        }
        if let Some(name) = self.cursor() {
            out.push(ListReport::Kept(name.to_string()));
            self.querying = false;
        }
    }

    /// `Enter` on a row that takes typed text and applies to the axis: open its
    /// field on the value the row reads, selected. A title the axis does not draw
    /// opens on brightfield's own, the column's name, or on nothing where the
    /// channel holds no column to name it from.
    pub(super) fn open_field(&mut self) {
        let Some((channel, row)) = self.active_setting() else {
            return;
        };
        if !row.takes_field() {
            return;
        }
        if row.range.is_some() {
            // Both ends open at once, on the ends the axis runs over, with the low
            // selected.
            let shown = row
                .range
                .as_ref()
                .and_then(|facts| facts.set.or(facts.drawn));
            let (low, high) = shown.map_or_else(
                || (String::new(), String::new()),
                |ends| (end_text(ends.lo), end_text(ends.hi)),
            );
            self.field = Some(RowField {
                row: row.name,
                selected: !low.is_empty(),
                text: low,
                refusal: None,
                ends: Some(EndFields {
                    on: End::Low,
                    other: high,
                }),
            });
            self.field_channel = Some(channel);
            return;
        }
        if row.name == SCALE_ROW {
            // A diverging, stepped or quantile scale opens on its parameter, which the
            // field keeps under the pivot's or the steps' own name.
            if let Some(facts) = &row.colour {
                let diverging = row.value == "diverging";
                let text = if diverging {
                    facts.pivot.map(end_text).unwrap_or_default()
                } else {
                    facts.count.map(|n| n.to_string()).unwrap_or_default()
                };
                self.field = Some(RowField {
                    row: if diverging { PIVOT_ROW } else { STEPS_ROW },
                    selected: !text.is_empty(),
                    text,
                    refusal: None,
                    ends: None,
                });
                self.field_channel = Some(channel);
                return;
            }
        }
        let text = if row.name == FORMAT_ROW {
            // The specifier the file holds, which every preset is one of; auto
            // holds none, so its field opens empty.
            row.format
                .as_ref()
                .and_then(|facts| facts.specifier.clone())
                .unwrap_or_default()
        } else if row.name == PIVOT_ROW {
            // The pivot the file holds, as the scale row opens on: the row
            // displays four figures, and keeping that would round the file's.
            row.colour
                .as_ref()
                .and_then(|f| f.pivot)
                .map(end_text)
                .unwrap_or_default()
        } else if row.name == TITLE_ROW && row.value == NO_TITLE {
            self.channels
                .binding(channel)
                .and_then(|held| held.derived_title())
                .unwrap_or_default()
                .to_string()
        } else {
            row.value.clone()
        };
        self.field = Some(RowField {
            row: row.name,
            selected: !text.is_empty(),
            text,
            refusal: None,
            ends: None,
        });
        self.field_channel = Some(channel);
    }

    /// What the open field holds, as the edit it would keep: the title's trimmed
    /// words, or the count. `Err` carries the sentence for a value the row
    /// refuses, and `Ok(None)` a field with no text in it to keep.
    fn field_edit(&self) -> Result<Option<RowEdit>, String> {
        let Some(field) = &self.field else {
            return Ok(None);
        };
        let value = match field.row {
            TITLE_ROW => {
                let words = field.text.trim();
                if words.is_empty() {
                    return Ok(None);
                }
                SettingValue::Text(words.to_string())
            }
            FORMAT_ROW => {
                if field.text.is_empty() {
                    return Ok(None);
                }
                SettingValue::Text(format_specifier(&field.text)?)
            }
            RANGE_ROW | DOMAIN_ROW => return self.range_edit(),
            PIVOT_ROW => {
                if field.text.trim().is_empty() {
                    return Ok(None);
                }
                SettingValue::Number(pivot_number(&field.text)?)
            }
            SIZE_ROW | OPACITY_ROW => {
                if field.text.trim().is_empty() {
                    return Ok(None);
                }
                SettingValue::Number(if field.row == SIZE_ROW {
                    size_number(&field.text)?
                } else {
                    opacity_number(&field.text)?
                })
            }
            STEPS_ROW => {
                if field.text.trim().is_empty() {
                    return Ok(None);
                }
                SettingValue::Count(steps_count(&field.text)?)
            }
            _ => {
                if field.text.trim().is_empty() {
                    return Ok(None);
                }
                SettingValue::Count(ticks_count(&field.text)?)
            }
        };
        Ok(Some(RowEdit {
            channel: self.field_channel.unwrap_or(self.channel),
            row: field.row,
            value,
        }))
    }

    /// What the range row's two fields hold, as the edit they would keep: the two
    /// ends, low first. `Err` is the sentence for an end the row refuses: not a
    /// number, a high end at or below the low, or an end a log axis cannot draw.
    /// A low end typed above the high is no edit and no refusal, since the high is
    /// asked next.
    fn range_edit(&self) -> Result<Option<RowEdit>, String> {
        let Some(field) = &self.field else {
            return Ok(None);
        };
        let Some(fields) = &field.ends else {
            return Ok(None);
        };
        if field.text.trim().is_empty() {
            return Ok(None);
        }
        let typed = end_number(&field.text)?;
        let other = end_number(&fields.other).ok();
        let log = self
            .setting_cursor()
            .and_then(|row| row.range.as_ref())
            .is_some_and(|facts| facts.log);
        let (lo, hi) = match fields.on {
            End::Low => {
                if log && log_ends_refused(typed) {
                    return Err(log_refusal(typed));
                }
                (Some(typed), other)
            }
            End::High => (other, Some(typed)),
        };
        let (Some(lo), Some(hi)) = (lo, hi) else {
            return Ok(None);
        };
        if fields.on == End::High && hi <= lo {
            return Err(format!(
                "the high end must be above the low end, and {} is not above {}",
                end_text(hi),
                end_text(lo)
            ));
        }
        if log && log_ends_refused(lo) {
            return Err(log_refusal(lo));
        }
        Ok(Ends::new(lo, hi).map(|ends| RowEdit {
            channel: self.field_channel.unwrap_or(self.channel),
            row: field.row,
            value: SettingValue::Ends(ends),
        }))
    }

    /// `Enter` in the range row's low field: keep the low as typed and move to the
    /// high, with the drawn high selected. A low that is no number, or that a log
    /// axis cannot draw, is refused under the row and the field stays on it.
    fn keep_low(&mut self, out: &mut Vec<ListReport>) {
        let log = self
            .setting_cursor()
            .and_then(|row| row.range.as_ref())
            .is_some_and(|facts| facts.log);
        let Some(field) = self.field.as_mut() else {
            return;
        };
        let low = match end_number(&field.text) {
            Ok(low) => low,
            Err(sentence) => {
                field.refusal = Some(sentence);
                return;
            }
        };
        if log && log_ends_refused(low) {
            let sentence = log_refusal(low);
            field.refusal = Some(sentence.clone());
            out.push(ListReport::Refused(sentence));
            return;
        }
        if let Some(fields) = field.ends.as_mut() {
            let high = std::mem::replace(&mut fields.other, field.text.clone());
            fields.on = End::High;
            field.selected = !high.is_empty();
            field.text = high;
            field.refusal = None;
        }
        out.push(ListReport::Preview(self.field_edit().ok().flatten()));
    }

    /// The field's text changed: say what the chart should draw, and what the row
    /// refuses. A value the row keeps is previewed on the axis as it is typed; a
    /// value it refuses, or nothing, takes the preview back so the axis reads as
    /// before. A title emptied on the way to its replacement is not refused
    /// until `Enter`; a count that is not one is refused as it is typed.
    fn refresh_field(&mut self, out: &mut Vec<ListReport>) {
        let edit = self.field_edit();
        if let Some(field) = self.field.as_mut() {
            field.refusal = edit.as_ref().err().cloned();
        }
        out.push(ListReport::Preview(edit.ok().flatten()));
    }

    /// `Enter` in the open field: keep a value the row takes, and refuse the rest
    /// under the row, leaving the field open.
    fn keep_field(&mut self, out: &mut Vec<ListReport>) {
        if self
            .field
            .as_ref()
            .and_then(|f| f.ends.as_ref())
            .is_some_and(|fields| fields.on == End::Low)
        {
            self.keep_low(out);
            return;
        }
        match self.field_edit() {
            Ok(Some(edit)) => {
                self.field = None;
                self.field_channel = None;
                self.set_pinned = None;
                out.push(ListReport::Set(edit));
            }
            Ok(None) => {
                let sentence = match self.field.as_ref().map(|f| f.row) {
                    Some(TITLE_ROW) => TITLE_NEEDS_TEXT.to_string(),
                    Some(FORMAT_ROW) => format_specifier("").unwrap_err(),
                    Some(RANGE_ROW | DOMAIN_ROW) => end_number("").unwrap_err(),
                    Some(PIVOT_ROW) => pivot_number("").unwrap_err(),
                    Some(SIZE_ROW) => size_number("").unwrap_err(),
                    Some(OPACITY_ROW) => opacity_number("").unwrap_err(),
                    Some(STEPS_ROW) => steps_count("").unwrap_err(),
                    _ => ticks_count("").unwrap_err(),
                };
                if let Some(field) = self.field.as_mut() {
                    field.refusal = Some(sentence);
                }
            }
            Err(sentence) => {
                if sentence.starts_with(LOG_CANNOT) {
                    out.push(ListReport::Refused(sentence.clone()));
                }
                if let Some(field) = self.field.as_mut() {
                    field.refusal = Some(sentence);
                }
            }
        }
    }

    /// A key press while the field has the keys. `Enter` keeps, `Esc` drops the
    /// field and the preview with it, `⌫` clears a selection and then takes the
    /// last letter; every other key is left to the text it types.
    fn field_press(
        &mut self,
        key: egui::Key,
        modifiers: egui::Modifiers,
        out: &mut Vec<ListReport>,
    ) {
        if !modifiers.is_none() {
            return;
        }
        match key {
            egui::Key::Enter => self.keep_field(out),
            egui::Key::Escape => {
                self.field = None;
                self.field_channel = None;
                out.push(ListReport::Preview(None));
            }
            egui::Key::Backspace => {
                if let Some(field) = self.field.as_mut() {
                    if std::mem::take(&mut field.selected) {
                        field.text.clear();
                    } else {
                        field.text.pop();
                    }
                }
                self.refresh_field(out);
            }
            _ => {}
        }
    }

    /// Text typed while the field has the keys: the first of it replaces a
    /// selection.
    fn field_type(&mut self, text: &str, out: &mut Vec<ListReport>) {
        if let Some(field) = self.field.as_mut() {
            if std::mem::take(&mut field.selected) {
                field.text.clear();
            }
            field.text.extend(text.chars().filter(|c| !c.is_control()));
        }
        self.refresh_field(out);
    }

    /// `h` or `l` on the settings or set tab: step the row under the cursor `by`
    /// values and report the write. A row that does not apply, one that takes
    /// typed text, and a scale at the end of its values report nothing.
    fn step_row(&mut self, by: isize, out: &mut Vec<ListReport>) {
        let Some((channel, row)) = self.active_setting() else {
            return;
        };
        let (name, step) = (row.name, row.step_to(by));
        match step {
            Some(RowStep::Set(value)) => {
                if self.tab == ListTab::Set {
                    self.set_pinned = Some((channel, name));
                }
                out.push(ListReport::Set(RowEdit {
                    channel,
                    row: name,
                    value,
                }));
            }
            Some(RowStep::Field) => self.open_field(),
            None => {}
        }
    }

    /// `⌫` on the settings or set tab: put the row under the cursor back to
    /// auto. A row that does not apply reports nothing.
    fn row_to_auto(&mut self, out: &mut Vec<ListReport>) {
        if let Some(edit) = self
            .active_setting()
            .and_then(|(channel, row)| self.auto_edit_for(channel, row))
        {
            if self.tab == ListTab::Set {
                self.set_pinned = None;
                // If the row was already pinned at auto (so the write is a
                // no-op on the spec), drop it from the cursor right away.
                if self.active_setting().is_some_and(|(_, r)| !r.set) {
                    self.set_row = self.set_order().first().copied();
                }
            }
            out.push(ListReport::Set(edit));
        }
    }

    /// The edit that puts `row` on `channel` back to auto, or `None` where the
    /// row does not apply or has no key to write.
    pub(super) fn auto_edit_for(&self, channel: ShelfChannel, row: &SettingRow) -> Option<RowEdit> {
        // Colour's scale row has no key of its own: it takes three out, and the
        // window answers it by writing linear. Its legend row has none either,
        // and the window answers it by placing the legend at the right.
        // The summary is an option of the mark, and its auto is what the mark
        // starts on, which the window works out.
        let writes = row_key(channel, row.name).is_some()
            || row.name == SUMMARY_ROW
            || (channel == ShelfChannel::Colour && matches!(row.name, SCALE_ROW | LEGEND_ROW));
        if row.reason.is_some() || !writes {
            return None;
        }
        // The pivot and the count are written as soon as their scale is chosen,
        // since Mosaic's defaults differ from brightfield's, so their auto is
        // auto's value written by name rather than the key taken out.
        let value = match (channel, row.name) {
            (ShelfChannel::Colour, PIVOT_ROW) => SettingValue::Number(
                row.colour
                    .as_ref()
                    .and_then(|facts| facts.auto_pivot)
                    .and_then(Number::new)?,
            ),
            (ShelfChannel::Colour, STEPS_ROW) => {
                SettingValue::Count(row.colour.as_ref().map(ColourScaleFacts::auto_count)?)
            }
            // A format the column's type chose is put back by writing it, so the
            // row reads auto and the type's format is kept; with none to write,
            // the key comes out.
            (_, FORMAT_ROW) => row
                .format
                .as_ref()
                .and_then(|facts| facts.rule.clone())
                .map_or(SettingValue::Auto, SettingValue::Text),
            _ => SettingValue::Auto,
        };
        Some(RowEdit {
            channel,
            row: row.name,
            value,
        })
    }

    /// `Esc`: clear the query first, and with the query empty, back out of the
    /// list: `esc_with_the_query_empty_reports_backing_out`.
    fn back(&mut self, out: &mut Vec<ListReport>) {
        if self.querying || !self.query.is_empty() {
            self.querying = false;
            self.query.clear();
            self.requery(out);
        } else {
            out.push(ListReport::BackedOut);
        }
    }

    /// Name `to`, and move the list onto it.
    fn go_to(&mut self, to: ShelfChannel, beside: bool, out: &mut Vec<ListReport>) {
        if to == self.channel {
            return;
        }
        self.channel = to;
        self.query.clear();
        self.querying = false;
        self.cursor = self.held();
        self.scroll = true;
        // The tab is kept where the channel has it: x's settings or set tab to
        // y's, colour's and the mark's; a channel the list holds no rows for is
        // left on its items.
        match self.tab {
            ListTab::Settings => {
                if self.has_settings() {
                    self.row = self.setting_order().first().copied();
                } else {
                    self.tab = ListTab::Columns;
                }
            }
            ListTab::Set => {
                self.set_pinned = None;
                if self.has_settings() {
                    self.set_row = self.set_order().first().copied();
                } else {
                    self.tab = ListTab::Columns;
                }
            }
            ListTab::Columns => {}
        }
        out.push(if beside {
            ListReport::Beside(to)
        } else {
            ListReport::GoTo(to)
        });
    }

    /// The channel `by` places from this one, where there is one.
    fn go_beside(&mut self, by: isize, out: &mut Vec<ListReport>) {
        let to = self
            .channel
            .index()
            .checked_add_signed(by)
            .and_then(|i| self.channels.cells().get(i).copied());
        if let Some(to) = to {
            self.go_to(to, true, out);
        }
    }

    /// Answer the registry's Shelf-context verb `verb`, and say whether the list
    /// answers it.
    fn dispatch(&mut self, verb: &str, out: &mut Vec<ListReport>) -> bool {
        match verb {
            "move-shelf-next-row" => self.step(1, out),
            "move-shelf-prev-row" => self.step(-1, out),
            // On a settings or set row `h` and `l` step the value, and on the
            // columns they name the channel beside.
            "move-shelf-left" if matches!(self.tab, ListTab::Settings | ListTab::Set) => {
                self.step_row(-1, out);
            }
            "move-shelf-right" if matches!(self.tab, ListTab::Settings | ListTab::Set) => {
                self.step_row(1, out);
            }
            "move-shelf-left" => self.go_beside(-1, out),
            "move-shelf-right" => self.go_beside(1, out),
            "set-shelf-setting-to-auto"
                if !matches!(self.tab, ListTab::Settings | ListTab::Set) =>
            {
                return false;
            }
            "set-shelf-setting-to-auto" => self.row_to_auto(out),
            "narrow-shelf-list" => self.querying = true,
            "turn-shelf-list" => self.turn(out),
            "keep-shelf-choice" => self.keep(out),
            "back-out-of-shelf" => self.back(out),
            "go-to-mark-cell" => self.go_to(ShelfChannel::Mark, false, out),
            "go-to-x-cell" => self.go_to(ShelfChannel::X, false, out),
            "go-to-y-cell" => self.go_to(ShelfChannel::Y, false, out),
            "go-to-colour-cell" => self.go_to(ShelfChannel::Colour, false, out),
            "go-to-label-cell" if self.has_cell(ShelfChannel::Label) => {
                self.go_to(ShelfChannel::Label, false, out);
            }
            "go-to-size-cell" if self.has_cell(ShelfChannel::Size) => {
                self.go_to(ShelfChannel::Size, false, out);
            }
            UNDO => out.push(ListReport::Undo),
            _ => return false,
        }
        true
    }

    /// Resolve `key` through the registry's Shelf context and answer the first
    /// verb the list takes.
    fn resolve(&mut self, key: egui::Key, out: &mut Vec<ListReport>) {
        if let Some(token) = key_token(key) {
            self.resolve_token(token, out);
        }
    }

    /// Answer the first verb the list takes that the registry's Shelf context
    /// binds to `token`.
    fn resolve_token(&mut self, token: &str, out: &mut Vec<ListReport>) {
        for verb in shelf_keys().resolves(token, DispatchContext::ShelfFocused) {
            if self.dispatch(verb, out) {
                self.keys_answered.push(verb);
                return;
            }
        }
    }

    /// The verbs a key performed on the list since this was last called.
    pub fn take_keys_answered(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.keys_answered)
    }

    /// A key press. With the command held it is a chord the registry binds
    /// where a bare letter would be typed, and acts from the query too; with no
    /// modifier, while the query has the keys, a letter is text, so the registry
    /// is asked only about the keys that are not one.
    fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers, out: &mut Vec<ListReport>) {
        if self.field.is_some() {
            self.field_press(key, modifiers, out);
            return;
        }
        if let Some(token) = chord_token(key, modifiers) {
            self.resolve_token(token, out);
            return;
        }
        if !modifiers.is_none() {
            return;
        }
        if !self.querying {
            self.resolve(key, out);
            return;
        }
        match key {
            egui::Key::Backspace => {
                if self.query.pop().is_none() {
                    self.querying = false;
                }
                self.requery(out);
            }
            egui::Key::Enter
            | egui::Key::Escape
            | egui::Key::ArrowUp
            | egui::Key::ArrowDown
            | egui::Key::Tab => self.resolve(key, out),
            // The arrows step a settings or set row from the query, where `h`
            // and `l` are text.
            egui::Key::ArrowLeft | egui::Key::ArrowRight
                if matches!(self.tab, ListTab::Settings | ListTab::Set) =>
            {
                self.resolve(key, out);
            }
            _ => {}
        }
    }

    /// Text typed while the query has the keys.
    fn type_text(&mut self, text: &str, out: &mut Vec<ListReport>) {
        for ch in text.chars().filter(|c| !c.is_control()) {
            self.query.extend(ch.to_lowercase());
        }
        self.requery(out);
    }

    /// Take the events a frame brought, in order, and report what they did.
    ///
    /// A key press goes through the registry while the rows have the keys. Text
    /// goes to the query while the query has them, and is dropped otherwise, so
    /// the letter that named a channel is not also typed. The one text that is
    /// not dropped is `/`, for a keyboard whose slash needs a modifier and so
    /// arrives as text alone. The `/` text that follows the `/` key press in one
    /// frame is the same keystroke and is not typed into the query it opened.
    pub fn feed_events(&mut self, events: &[egui::Event]) -> Vec<ListReport> {
        let mut out = Vec::new();
        let mut opened_by_key = false;
        // Whether the last key was the `l` that stepped onto the format's custom
        // and opened its field: the `l` text that follows it in the frame is the
        // same keystroke and is not typed into the field it opened.
        let mut stepped_into_field = false;
        for event in events {
            match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let (was, had_field) = (self.querying, self.field.is_some());
                    self.press(*key, *modifiers, &mut out);
                    opened_by_key = !was && self.querying;
                    stepped_into_field = !had_field && self.field.is_some() && *key == egui::Key::L;
                }
                egui::Event::Text(text) if self.field.is_some() => {
                    if std::mem::take(&mut stepped_into_field) && text == "l" {
                        continue;
                    }
                    self.field_type(text, &mut out);
                }
                egui::Event::Text(text) if self.querying => {
                    if std::mem::take(&mut opened_by_key) && text == "/" {
                        continue;
                    }
                    self.type_text(text, &mut out);
                }
                egui::Event::Text(text) if text == "/" => self.querying = true,
                _ => {}
            }
        }
        out
    }
}
