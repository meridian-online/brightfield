//! **The column explorer**: one row per column of a table, painted from its
//! profile, and a card under each row the reader opens.
//!
//! A closed row is about 25 points tall and carries the column's type glyph,
//! its name, a small picture of its values, one summary figure and the share
//! of its rows that are not valid. A click on a row, or Enter or Space on a
//! focused one, opens its card beneath it, and several cards may stay open: a
//! numeric card draws a step histogram with a rug, a quartile ladder, a scale
//! switch and nine statistics; a temporal card its histogram, span and
//! quantiles; a categorical card its top values with exact counts. Up and
//! down arrows on a focused row move focus through the whole kept list and
//! scroll the focused row into view, even past rows the scroll had left off
//! screen.
//!
//! Above the rows a header strip filters the columns by name or type, sorts
//! them, and switches the closed rows to example values. Rows the scroll
//! leaves off screen are neither laid out nor painted, so a table of hundreds
//! of columns costs what the visible rows cost.
//!
//! The module is pure painting over [`ColumnProfile`] values and what the
//! opened table knows of each column ([`ColumnBandFacts`]): it reads no
//! database. A `log` or `symlog` picture needs the column binned again in the
//! transformed space, which the caller reads on a worker; [`ExplorerInput`]
//! says which of those are held, and [`ColumnExplorerDrawn::rebins_wanted`]
//! says which the frame asked for.
//!
//! Everything a frame drew is returned as [`ColumnExplorerDrawn`], so a test
//! reads the frame off the record rather than off a screenshot.

use std::collections::{BTreeMap, BTreeSet};

use brightfield_engine::semantic::SchemaCatalogue;
use brightfield_engine::{ColumnProfile, NumericRebin, RebinScale, SemanticType};
use brightfield_spec::layout::ScaleType;
use brightfield_workbench::chrome;
use brightfield_workbench::persist::{GridSort, SortField};
use meridian_design::colour::Rgba;
use meridian_design::{control, radius, semantic, spacing, typography};

use crate::column_header::ColumnBandFacts;
use crate::column_mark::{ColumnMark, ColumnMarkDrawn, MarkPaint, MarkShape};
use crate::dashboard::coordinate_pair;
use crate::design::Mode;
use crate::explorer_filter::{ExplorerFilterState, RangeFilter};
use crate::filter_profiles::FilterProfileStatus;
use crate::grid_scale::GridScale;
use crate::representation::Representation;
use crate::text_ink;
use crate::type_glyph::Glyph;

mod card;
mod row;
mod words;

pub use card::{
    CardDrawn, CardHeaderDrawn, CardParts, CategoryRowDrawn, CategoryValue, LadderDrawn,
    NumericCardDrawn, Picture, TemporalCardDrawn,
};
pub use row::{RowDrawn, VisualKind};
pub use words::{
    compact_count, compact_number, is_known_sentinel, not_valid_share, value_label, ALL_VALID,
    EMPTY_LABEL, NULL_LABEL,
};

/// A closed row's height, in points.
pub const ROW_HEIGHT: f32 = 25.0;

/// The narrowest the explorer is drawn: the right rail's minimum width.
pub const MIN_WIDTH: f32 = 220.0;

/// What the filter box shows while it is empty.
pub const FILTER_HINT: &str = "Filter columns\u{2026}";

/// What the list says when the filter leaves no column.
pub const NO_MATCH: &str = "No columns match";

/// The word of the switch that puts example values in the closed rows.
pub const EXAMPLES_LABEL: &str = "Examples";

/// The word of the control that keeps the active filter as a step.
pub const KEEP_FILTER_LABEL: &str = "Keep as a step";

/// The word of the control that lets go of the active filter.
pub const CLEAR_FILTER_LABEL: &str = "Clear filter";

/// What the filter bar says while the rows the filter keeps are being read.
pub const FILTER_BAR_READING: &str = "Reading the filtered rows\u{2026}";

/// What the filter bar says over a selection made on a chart alone.
pub const CHART_SELECTION: &str = "Chart selection";

/// The fields the sort control offers, in its order.
pub const SORT_FIELDS: [SortField; 4] = [
    SortField::Index,
    SortField::Name,
    SortField::Valid,
    SortField::Distinct,
];

/// The left and right inset of every row, card and the header strip.
const INSET_X: f32 = spacing::SPACE_4;

/// The gap between two words of the sort control.
const SORT_GAP: f32 = spacing::SPACE_4;

/// The height the filter bar adds to the header strip while a filter holds:
/// its row and the inset under it.
const FILTER_BAR_HEIGHT: f32 = control::CHROME_SM + spacing::SPACE_2;

/// The header strip's height: the filter row and the sort row with their
/// insets.
const HEADER_HEIGHT: f32 = spacing::SPACE_2
    + control::CHROME_SM
    + spacing::SPACE_2
    + control::HEIGHT_XS
    + spacing::SPACE_2;

/// The face of a column's name in a row.
fn name_font() -> egui::FontId {
    egui::FontId::proportional(typography::UI_SIZE)
}

/// The face of a row's figures and of the header strip's words.
fn figure_font() -> egui::FontId {
    egui::FontId::proportional(typography::LABEL_SIZE)
}

fn examples_id() -> egui::Id {
    egui::Id::new("column-list-show-example")
}

fn last_focused_id() -> egui::Id {
    egui::Id::new("column-explorer-last-focused")
}

/// Clear the explorer's remembered focused row id when the explorer does not
/// draw on a frame (such as when the rail is on Inspector, collapsed, or
/// hidden behind the front door), so returning to a row later scrolls it into
/// view cleanly.
pub fn clear_focus_memory(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.remove_temp::<Option<egui::Id>>(last_focused_id());
    });
}

/// Whether the closed rows show each column's example value in place of its
/// picture. One choice for the window, held for the session and never saved.
#[must_use]
pub fn showing_examples(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(examples_id()).unwrap_or(false))
}

/// Set whether the closed rows show example values in place of their pictures.
pub fn set_showing_examples(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(examples_id(), on));
}

// ---------------------------------------------------------------------------
// What the explorer is given.
// ---------------------------------------------------------------------------

/// One column as the explorer draws it: its profile beside what the opened
/// table knows of it.
#[derive(Clone, Debug)]
pub struct ExplorerColumn<'a> {
    /// The column's profile: the whole table's, or the rows a filter keeps.
    pub profile: &'a ColumnProfile,
    /// Its 1-based position in the table.
    pub source_index: usize,
    /// The name the grid's header draws for it: the name, and its unit where
    /// its representation names one.
    pub heading: String,
    /// Its resolved shared column mark (table name, display heading, colour
    /// kind, and FineType glyph).
    pub mark: ColumnMark,
    /// Its type glyph (same as `mark.glyph`).
    pub glyph: Glyph,
    /// Its DuckDB storage type.
    pub storage: String,
    /// The whole FineType label, when one was accepted for it.
    pub label: Option<String>,
    /// The label's leaf (`decimal_number`), when there is a label.
    pub leaf: Option<String>,
    /// The catalogue's title for the label (`Decimal Number`), when it has
    /// one.
    pub title: Option<String>,
    /// How many of its values fail its FineType type, from the table's facts,
    /// because a filtered profile carries no type check of its own. Never
    /// more than the profile's non-null rows.
    pub invalid: u64,
    /// How its values are printed.
    pub representation: Representation,
}

impl ExplorerColumn<'_> {
    /// The column's name, as the table spells it.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.profile.name
    }

    /// Rows in the profile, null and not.
    #[must_use]
    pub fn rows(&self) -> u64 {
        self.profile.non_null.saturating_add(self.profile.nulls)
    }

    /// Whether the filter box's `needle`, already lowercased, finds this
    /// column: in its name, its FineType leaf or its title, ignoring case.
    #[must_use]
    pub fn matches(&self, needle: &str) -> bool {
        if needle.is_empty() {
            return true;
        }
        let has = |text: &str| text.to_lowercase().contains(needle);
        has(&self.profile.name)
            || self.leaf.as_deref().is_some_and(has)
            || self.title.as_deref().is_some_and(has)
    }

    /// What hovering the glyph says: the whole FineType type, then the
    /// storage type.
    #[must_use]
    pub fn type_hover(&self) -> String {
        match (&self.title, &self.label) {
            (Some(title), Some(label)) => format!("{title} ({label}) \u{b7} {}", self.storage),
            (None, Some(label)) => format!("{label} \u{b7} {}", self.storage),
            _ => self.storage.clone(),
        }
    }
}

/// The columns of `profiles`, in their order, joined to what `facts` knows of
/// each by name; a column `facts` does not name draws from its profile alone.
#[must_use]
pub fn explorer_columns<'a>(
    profiles: &'a [ColumnProfile],
    facts: &ColumnBandFacts,
    catalogue: Option<&SchemaCatalogue>,
) -> Vec<ExplorerColumn<'a>> {
    let pair = coordinate_pair(profiles);
    profiles
        .iter()
        .enumerate()
        .map(|(i, profile)| {
            let fact = facts.get(&profile.name);
            let profile_label = match &profile.semantic {
                SemanticType::Labelled { label, .. } => Some(label.clone()),
                _ => None,
            };
            let label = fact.and_then(|f| f.label.clone()).or(profile_label);
            let leaf = label
                .as_deref()
                .map(|l| l.rsplit('.').next().unwrap_or(l).to_owned());
            let title = fact.and_then(|f| f.title.clone()).or_else(|| {
                let title = catalogue?.title(label.as_deref()?)?;
                Some(title.to_owned())
            });
            let heading = fact.map_or_else(
                || profile.name.clone(),
                crate::one_step::ColumnFacts::header_name,
            );
            let coord = pair.is_some_and(|(lon, lat, _)| lon == i || lat == i);
            let mark = ColumnMark::from_profile(profile, fact, catalogue, coord, heading.clone());
            let glyph = mark.glyph;
            ExplorerColumn {
                profile,
                source_index: i + 1,
                heading,
                mark,
                glyph,
                storage: profile.type_name.clone(),
                label,
                leaf,
                title,
                invalid: fact
                    .map_or_else(|| crate::receipt::invalid_values(profile), |f| f.invalid)
                    .min(profile.non_null),
                representation: fact.map(|f| f.representation.clone()).unwrap_or_default(),
            }
        })
        .collect()
}

/// Whether a column's values binned again on a `log` or `symlog` scale are
/// held.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RebinState<'a> {
    /// Nobody has asked for them.
    None,
    /// A worker is reading them.
    Pending,
    /// They are here.
    Ready(&'a NumericRebin),
    /// The read failed, for this reason.
    Failed(&'a str),
}

/// **The filter the explorer draws and edits**: what the reader has chosen,
/// whether a click may change it, and how the figures stand against it.
///
/// A column that holds a filter is given to the explorer profiled over the
/// rows every other condition keeps, so its card still lists the values
/// beside the chosen ones; the explorer marks the chosen ones and quietens
/// the rest.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExplorerFilter<'a> {
    /// The values and ranges chosen, when the rows can hold a filter.
    pub state: Option<&'a ExplorerFilterState>,
    /// Why a value or a histogram takes no click, when it takes none.
    pub refusal: Option<&'static str>,
    /// Whether a selection made on a chart narrows the rows too, which the
    /// filter bar's two controls also keep and clear.
    pub chart_selection: bool,
    /// How the figures stand against the filter.
    pub status: FilterProfileStatus,
    /// Why `Keep as filter` cannot take what is held, when it cannot.
    pub keep_refusal: Option<&'static str>,
}

impl ExplorerFilter<'_> {
    /// Whether `column` holds a filter.
    #[must_use]
    pub fn filters(&self, column: &str) -> bool {
        self.state.is_some_and(|state| state.filters(column))
    }

    /// Whether `value` (`None` for SQL NULL) is chosen in `column`.
    #[must_use]
    pub fn holds(&self, column: &str, value: Option<&str>) -> bool {
        self.state.is_some_and(|state| state.holds(column, value))
    }

    /// The range brushed on `column`.
    #[must_use]
    pub fn range_of(&self, column: &str) -> Option<&RangeFilter> {
        self.state.and_then(|state| state.range_of(column))
    }

    /// Whether anything the bar's controls keep or clear is held.
    #[must_use]
    pub fn active(&self) -> bool {
        self.chart_selection || self.state.is_some_and(|state| !state.is_empty())
    }

    /// What the filter bar says is held: the filtered columns by name, or
    /// that a chart's selection is.
    #[must_use]
    pub fn summary(&self) -> String {
        let columns = self
            .state
            .map(ExplorerFilterState::columns)
            .unwrap_or_default();
        if columns.is_empty() {
            CHART_SELECTION.to_owned()
        } else {
            format!("Filtered by {}", columns.join(", "))
        }
    }
}

/// What one frame of the explorer draws from.
pub struct ExplorerInput<'a, 'r> {
    /// The table's columns, in table order.
    pub columns: &'a [ExplorerColumn<'a>],
    /// Light or dark.
    pub mode: Mode,
    /// Which re-binned pictures are held, by column name and scale.
    pub rebin_of: &'a dyn Fn(&str, RebinScale) -> RebinState<'r>,
    /// The filter the cards draw and edit.
    pub filter: ExplorerFilter<'a>,
    /// Whether the explorer may read keyboard navigation keys this frame:
    /// `false` while an overlay owns the keyboard over the window.
    pub takes_keys: bool,
    /// Optional suggested reference-dataset joins keyed by column name.
    pub reference_joins:
        Option<&'a BTreeMap<String, Vec<crate::reference_joins::ReferenceSuggestionItem>>>,
}

impl<'a> ExplorerInput<'a, '_> {
    /// Suggested reference-dataset joins for `column`, or an empty slice.
    #[must_use]
    pub fn reference_joins_for(
        &self,
        column: &str,
    ) -> &[crate::reference_joins::ReferenceSuggestionItem] {
        self.reference_joins
            .and_then(|map| map.get(column))
            .map_or(&[], Vec::as_slice)
    }
}

/// What the reader keeps of the explorer between frames: which cards are
/// open, the filter, each card's scale, the sort and the scroll.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnExplorerState {
    /// The columns whose cards are open, by name.
    pub open: BTreeSet<String>,
    /// The columns listed before the others, in this order, whose open cards'
    /// pictures take the list's spare height: the charts the window links to
    /// the one on the canvas. Empty over a grid.
    pub leading: Vec<String>,
    /// The filter box's text.
    pub filter: String,
    /// Each open numeric card's scale choice, by column name; `auto` where
    /// none was made.
    pub scale: BTreeMap<String, GridScale>,
    /// The order the rows are listed in.
    pub sort: GridSort,
    /// How far the rows are scrolled, in points.
    pub scroll: f32,
}

impl ColumnExplorerState {
    /// Forget what belonged to the table the explorer was over: its open
    /// cards, their scales, the filter and the scroll. The sort is the
    /// caller's to restore, since it is saved with the document.
    pub fn table_changed(&mut self) {
        self.open.clear();
        self.leading.clear();
        self.scale.clear();
        self.filter.clear();
        self.scroll = 0.0;
    }

    /// The scale chosen for `column`'s card.
    #[must_use]
    pub fn scale_of(&self, column: &str) -> GridScale {
        self.scale.get(column).copied().unwrap_or_default()
    }
}

/// What the reader asked of the window through the explorer this frame.
#[derive(Clone, Debug, PartialEq)]
pub enum ExplorerAction {
    /// A row was clicked, or toggled from the keyboard: the column it names
    /// becomes the window's selected column.
    SelectColumn(String),
    /// The pinned auto-chart mini-map preview or `Expand ↗` control was clicked.
    ExpandMiniMap,
    /// The pinned auto-chart mini-map card's collapse chevron was clicked.
    ToggleMiniMapCollapsed,
    /// A value row of a categorical card was clicked: the value joins the
    /// column's filter, or leaves it when it was already chosen.
    ToggleValue {
        /// The column the card is of.
        column: String,
        /// Struct leaf field path when the card describes a field inside a
        /// `STRUCT` column; empty for top-level columns.
        struct_path: Vec<String>,
        /// The value clicked; `None` for the SQL NULL row.
        value: Option<String>,
    },
    /// A range was brushed on a numeric or temporal card's histogram.
    BrushRange {
        /// The column the card is of.
        column: String,
        /// Struct leaf field path when the card describes a field inside a
        /// `STRUCT` column; empty for top-level columns.
        struct_path: Vec<String>,
        /// The range and its condition.
        range: RangeFilter,
    },
    /// A brushed histogram was clicked: the column's filter is let go.
    ClearColumnFilter(String),
    /// The filter bar's `Keep as filter` was clicked.
    KeepFilter,
    /// The filter bar's `Clear filter` was clicked.
    ClearFilter,
    /// A reference-join suggestion's Join button inside an open card was clicked.
    AcceptReferenceJoin(Box<crate::reference_joins::ReferenceJoinRequest>),
}

/// The filter bar as a frame drew it.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterBarDrawn {
    /// The bar's row.
    pub rect: egui::Rect,
    /// What it said was held, or that the filtered rows are being read.
    pub said: String,
    /// Column marks painted inside the filter bar for active filtered columns.
    pub column_marks: Vec<ColumnMarkDrawn>,
    /// The `Keep as filter` control.
    pub keep: egui::Rect,
    /// Whether `Keep as filter` takes a click.
    pub keep_enabled: bool,
    /// The `Clear filter` control.
    pub clear: egui::Rect,
}

/// Everything one frame of the explorer drew, in window space.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnExplorerDrawn {
    /// The explorer's whole rect.
    pub rect: egui::Rect,
    /// The filter box.
    pub filter_rect: Option<egui::Rect>,
    /// The sort control's words, each with the field it sorts by.
    pub sort_words: Vec<(SortField, egui::Rect)>,
    /// The `Examples` switch.
    pub examples_switch: Option<egui::Rect>,
    /// Whether the closed rows showed example values.
    pub examples: bool,
    /// The filter bar, on a frame a filter or a chart's selection held.
    pub filter_bar: Option<FilterBarDrawn>,
    /// Where the rows are listed.
    pub list_rect: egui::Rect,
    /// Where [`NO_MATCH`] was drawn, when the filter left no column.
    pub no_match: Option<egui::Rect>,
    /// How many columns the filter kept.
    pub matched: usize,
    /// The rows drawn this frame, top to bottom: only those on screen.
    pub rows: Vec<RowDrawn>,
    /// The open cards drawn this frame, top to bottom: only those on screen.
    pub cards: Vec<CardDrawn>,
    /// Every control the frame drew, with its name.
    pub controls: Vec<chrome::NamedControl>,
    /// The re-binned pictures the open cards need and nobody has asked for.
    pub rebins_wanted: Vec<(String, RebinScale)>,
    /// What the reader asked of the window.
    pub action: Option<ExplorerAction>,
    /// Whether the sort changed this frame, so the caller can save it.
    pub sort_changed: bool,
    /// The scroll the rows were drawn at.
    pub scroll: f32,
    /// The height of every kept row and open card together.
    pub content_height: f32,
}

// ---------------------------------------------------------------------------
// The palette.
// ---------------------------------------------------------------------------

/// Every colour the explorer paints, as tokens, resolved once per frame so
/// the contrast test reads the pairs the painting uses.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Palette {
    /// Theme mode for resolving [`crate::column_mark::ColumnInks`] per column kind.
    pub mode: Mode,
    /// The rail's ground.
    pub ground: Rgba,
    /// Neutral card header ground for columns with no colour kind.
    pub neutral_header: Rgba,
    /// Names, values and the active word of a control.
    pub primary: Rgba,
    /// Labels, summaries and the resting words of a control. The quietest
    /// ink the explorer sets text in: the muted ink falls under 4.5:1 on
    /// the rail's light ground.
    pub secondary: Rgba,
    /// The hairline between rows and under the strip.
    pub hairline: Rgba,
    /// A hovered or focused row's ground.
    pub hover: Rgba,
    /// The ground of a switch that is on.
    pub control_on: Rgba,
    /// The outline of a switch that is on.
    pub control_border: Rgba,
    pub sentinel_ink: Rgba,
    pub sentinel_fill: Rgba,
    pub other_hatch: Rgba,
    /// The wash of a brushed range and of a chosen value's row.
    pub filter_wash: Rgba,
    /// The edge of a brushed range and the mark beside a chosen value.
    pub filter_bar: Rgba,
}

impl Palette {
    /// The explorer's colours in `mode`.
    pub(crate) fn of(mode: Mode) -> Self {
        let dark = mode.is_dark();
        let sem = semantic(dark);
        let shade = sem.column_shading;
        Self {
            mode,
            ground: sem.surfaces.raised,
            neutral_header: sem.rows.header_background,
            primary: sem.text.primary,
            secondary: sem.text.secondary,
            hairline: sem.rows.row_border,
            hover: sem.rows.hover_background,
            control_on: sem.rows.hover_background,
            control_border: sem.borders.control,
            sentinel_ink: shade.sentinel_ink,
            sentinel_fill: shade.sentinel_fill,
            other_hatch: shade.other_hatch,
            filter_wash: shade.source_wash,
            filter_bar: shade.source_bar,
        }
    }
}

/// A token as egui paints it.
fn paint(c: Rgba) -> egui::Color32 {
    chrome::colour(c)
}

// ---------------------------------------------------------------------------
// The frame.
// ---------------------------------------------------------------------------

/// The indices into `columns` of those the filter keeps: the leading ones
/// first, in their own order, then the rest in the sort's.
#[must_use]
pub fn listed(columns: &[ExplorerColumn<'_>], state: &ColumnExplorerState) -> Vec<usize> {
    let profiles: Vec<&ColumnProfile> = columns.iter().map(|c| c.profile).collect();
    let needle = state.filter.trim().to_lowercase();
    let mut order: Vec<usize> =
        crate::column_order::ordered_counting(&profiles, state.sort, |i| columns[i].invalid)
            .into_iter()
            .filter(|&i| columns[i].matches(&needle))
            .collect();
    // Stable, so the columns that do not lead keep the sort's order.
    order.sort_by_key(|&i| {
        state
            .leading
            .iter()
            .position(|name| name == columns[i].name())
            .unwrap_or(state.leading.len())
    });
    order
}

/// The words the sort control draws for `field`.
#[must_use]
pub const fn sort_word(field: SortField) -> &'static str {
    match field {
        SortField::Index => "Source",
        SortField::Name => "Name",
        SortField::Valid => "Valid",
        SortField::Distinct => "Distinct",
    }
}

/// What hovering a sort word says.
const fn sort_hover(field: SortField) -> &'static str {
    match field {
        SortField::Index => "Sort columns in the table's order",
        SortField::Name => "Sort columns by name",
        SortField::Valid => "Sort columns by the share of valid rows",
        SortField::Distinct => "Sort columns by distinct values",
    }
}

/// Draw the explorer into `area` and report what it drew.
pub fn draw_column_explorer(
    ui: &mut egui::Ui,
    area: egui::Rect,
    input: &ExplorerInput<'_, '_>,
    state: &mut ColumnExplorerState,
) -> ColumnExplorerDrawn {
    let palette = Palette::of(input.mode);
    let mut drawn = ColumnExplorerDrawn {
        rect: area,
        filter_rect: None,
        sort_words: Vec::new(),
        examples_switch: None,
        examples: showing_examples(ui.ctx()),
        filter_bar: None,
        list_rect: egui::Rect::NOTHING,
        no_match: None,
        matched: 0,
        rows: Vec::new(),
        cards: Vec::new(),
        controls: Vec::new(),
        rebins_wanted: Vec::new(),
        action: None,
        sort_changed: false,
        scroll: state.scroll,
        content_height: 0.0,
    };
    if area.width() <= 0.0 || area.height() <= 0.0 {
        clear_focus_memory(ui.ctx());
        return drawn;
    }
    // The rail's own ground, painted here so every text the explorer sets
    // sits on a ground the contrast test measures: the foot of the rail's
    // sheet, in the sheet's tone, which is what `palette.ground` holds.
    ui.painter()
        .with_clip_rect(area.intersect(ui.clip_rect()))
        .rect_filled(area, chrome::sheet_foot_corners(), paint(palette.ground));
    let bar_h = if input.filter.active() {
        FILTER_BAR_HEIGHT
    } else {
        0.0
    };
    let header =
        egui::Rect::from_min_size(area.min, egui::vec2(area.width(), HEADER_HEIGHT + bar_h));
    let reset = draw_header(ui, header, state, &palette, &mut drawn);
    if input.filter.active() {
        let bar = egui::Rect::from_min_size(
            egui::pos2(header.left() + INSET_X, header.bottom() - FILTER_BAR_HEIGHT),
            egui::vec2(header.width() - 2.0 * INSET_X, control::CHROME_SM),
        );
        draw_filter_bar(ui, bar, input, &palette, &mut drawn);
    }
    if reset {
        state.scroll = 0.0;
    }
    let list = egui::Rect::from_min_max(
        egui::pos2(area.left(), header.bottom().min(area.bottom())),
        area.max,
    );
    drawn.list_rect = list;
    row::draw_list(ui, list, input, state, &palette, &mut drawn);
    drawn
}

/// Draw the header strip: the filter box and the `Examples` switch on one
/// row, the sort control on the next. Returns whether the filter or the sort
/// changed, which puts the scroll back at the top.
fn draw_header(
    ui: &mut egui::Ui,
    strip: egui::Rect,
    state: &mut ColumnExplorerState,
    palette: &Palette,
    drawn: &mut ColumnExplorerDrawn,
) -> bool {
    let painter = ui.painter().with_clip_rect(strip.intersect(ui.clip_rect()));
    painter.line_segment(
        [strip.left_bottom(), strip.right_bottom()],
        egui::Stroke::new(control::HAIRLINE, paint(palette.hairline)),
    );
    let inner = strip.shrink2(egui::vec2(INSET_X, 0.0));
    let filter_row = egui::Rect::from_min_size(
        egui::pos2(inner.left(), strip.top() + spacing::SPACE_2),
        egui::vec2(inner.width(), control::CHROME_SM),
    );
    let sort_row = egui::Rect::from_min_size(
        egui::pos2(inner.left(), filter_row.bottom() + spacing::SPACE_2),
        egui::vec2(inner.width(), control::HEIGHT_XS),
    );

    // The `Examples` switch at the filter row's end, the box filling the rest.
    let examples_w = painter
        .layout_no_wrap(
            EXAMPLES_LABEL.to_owned(),
            figure_font(),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x
        + 2.0 * spacing::SPACE_2;
    let switch = egui::Rect::from_min_max(
        egui::pos2(filter_row.right() - examples_w, filter_row.top()),
        filter_row.max,
    );
    let field = egui::Rect::from_min_max(
        filter_row.min,
        egui::pos2(
            (switch.left() - spacing::SPACE_3).max(filter_row.left()),
            filter_row.bottom(),
        ),
    );
    let filter_changed = draw_filter(ui, field, state, drawn);
    draw_examples_switch(ui, switch, palette, drawn);

    let sort_changed = draw_sort(ui, sort_row, state, palette, drawn);
    drawn.sort_changed = sort_changed;
    filter_changed || sort_changed
}

/// The filter box. Returns whether its text changed.
fn draw_filter(
    ui: &mut egui::Ui,
    field: egui::Rect,
    state: &mut ColumnExplorerState,
    drawn: &mut ColumnExplorerDrawn,
) -> bool {
    let visible = field.intersect(ui.clip_rect());
    if visible.width() <= 0.0 || visible.height() <= 0.0 {
        return false;
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("column-explorer-filter")
            .max_rect(field)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let response = meridian_egui::text_field::text_field(
        &mut child,
        meridian_egui::text_field::TextField::new(&mut state.filter)
            .placeholder(FILTER_HINT)
            .dense(),
    );
    response
        .response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, FILTER_HINT));
    drawn.filter_rect = Some(visible);
    drawn
        .controls
        .push(chrome::NamedControl::hovered(visible, FILTER_HINT));
    response.changed
}

/// The `Examples` switch, filled while on. Clicking it flips
/// [`showing_examples`] for the window.
fn draw_examples_switch(
    ui: &mut egui::Ui,
    switch: egui::Rect,
    palette: &Palette,
    drawn: &mut ColumnExplorerDrawn,
) {
    let on = showing_examples(ui.ctx());
    let hit = switch.intersect(ui.clip_rect());
    if hit.width() <= 0.0 || hit.height() <= 0.0 {
        drawn.examples = on;
        return;
    }
    let response = ui
        .interact(
            hit,
            egui::Id::new("column-explorer-examples"),
            egui::Sense::click(),
        )
        .on_hover_text(if on {
            "Show each column's picture"
        } else {
            "Show one value from each column in place of its picture"
        });
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, EXAMPLES_LABEL)
    });
    let on = if response.clicked() {
        set_showing_examples(ui.ctx(), !on);
        !on
    } else {
        on
    };
    let painter = ui.painter().with_clip_rect(hit);
    if on {
        painter.rect_filled(switch, radius::CONTROL, paint(palette.control_on));
        painter.rect_stroke(
            switch,
            radius::CONTROL,
            egui::Stroke::new(control::HAIRLINE, paint(palette.control_border)),
            egui::StrokeKind::Inside,
        );
    }
    let ink = if on {
        palette.primary
    } else {
        palette.secondary
    };
    let galley = text_ink::fit(
        &painter,
        EXAMPLES_LABEL,
        figure_font(),
        switch.width(),
        paint(ink),
    );
    painter.galley(switch.center() - galley.size() * 0.5, galley, paint(ink));
    meridian_egui::widgets::focus_ring_for(ui, &response);
    drawn.examples_switch = Some(hit);
    drawn.examples = on;
    drawn
        .controls
        .push(chrome::NamedControl::labelled(hit, EXAMPLES_LABEL));
}

/// The sort control: one word per field, the active one in primary ink with
/// an arrow for its direction. Returns whether the sort changed.
fn draw_sort(
    ui: &mut egui::Ui,
    row: egui::Rect,
    state: &mut ColumnExplorerState,
    palette: &Palette,
    drawn: &mut ColumnExplorerDrawn,
) -> bool {
    let clip = row.intersect(ui.clip_rect());
    let painter = ui.painter().with_clip_rect(clip);
    let arrow = |descending: bool| if descending { "\u{2193}" } else { "\u{2191}" };
    let mut x = row.left();
    let mut picked = None;
    for field in SORT_FIELDS {
        let active = state.sort.field == field;
        let word = if active {
            format!("{} {}", sort_word(field), arrow(state.sort.descending))
        } else {
            sort_word(field).to_owned()
        };
        let galley_w = painter
            .layout_no_wrap(word.clone(), figure_font(), egui::Color32::PLACEHOLDER)
            .size()
            .x;
        let room = (row.right() - x).max(0.0);
        let rect = egui::Rect::from_min_size(
            egui::pos2(x, row.top()),
            egui::vec2(galley_w.min(room), row.height()),
        );
        x = rect.right() + SORT_GAP;
        let hit = rect.intersect(clip);
        if hit.width() <= 0.0 || hit.height() <= 0.0 {
            continue;
        }
        let response = ui
            .interact(
                hit,
                egui::Id::new(("column-explorer-sort", sort_word(field))),
                egui::Sense::click(),
            )
            .on_hover_text(sort_hover(field));
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, sort_word(field))
        });
        if response.clicked() {
            picked = Some(field);
        }
        let ink = if active {
            palette.primary
        } else {
            palette.secondary
        };
        let galley = text_ink::fit(&painter, &word, figure_font(), rect.width(), paint(ink));
        painter.galley(
            egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0),
            galley,
            paint(ink),
        );
        meridian_egui::widgets::focus_ring_for(ui, &response);
        drawn.sort_words.push((field, hit));
        drawn
            .controls
            .push(chrome::NamedControl::labelled(hit, sort_word(field)));
    }
    let Some(field) = picked else {
        return false;
    };
    state.sort = crate::column_order::clicked(state.sort, field);
    true
}

/// One word of the filter bar as a `meridian_egui::Button`: its click, weight,
/// and name.
#[allow(clippy::too_many_arguments)]
fn bar_button(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    label: &'static str,
    hover: &str,
    enabled: bool,
    primary: bool,
    drawn: &mut ColumnExplorerDrawn,
) -> bool {
    let hit = rect.intersect(ui.clip_rect());
    if hit.width() <= 0.0 || hit.height() <= 0.0 {
        return false;
    }
    let mut button = meridian_egui::Button::new(label)
        .weight(if primary && enabled {
            meridian_egui::Weight::Primary
        } else {
            meridian_egui::Weight::Quiet
        })
        .dense();
    if !enabled {
        button = button.unavailable(hover);
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("column-explorer-filter-bar", label))
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.shrink_clip_rect(hit);
    let result = meridian_egui::button(&mut child, button);
    let _ = result.response.on_hover_text(hover);
    if enabled {
        drawn
            .controls
            .push(chrome::NamedControl::labelled(hit, label));
    }
    enabled && result.clicked
}

/// **The filter bar**, drawn under the sort words while a filter or a chart's
/// selection holds: what is held, or that the rows it keeps are being read,
/// then `Keep as filter` and `Clear filter` at the row's end. The words give
/// way to the two controls, which are never clipped to nothing while the bar
/// is at least the rail's narrowest.
fn draw_filter_bar(
    ui: &mut egui::Ui,
    bar: egui::Rect,
    input: &ExplorerInput<'_, '_>,
    palette: &Palette,
    drawn: &mut ColumnExplorerDrawn,
) {
    if bar.width() <= 0.0 || bar.height() <= 0.0 {
        return;
    }
    let filter = &input.filter;
    let measure = |ui: &egui::Ui, text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), name_font(), egui::Color32::PLACEHOLDER)
            .size()
            .x
            + 2.0 * spacing::SPACE_4
    };
    let clear_w = measure(ui, CLEAR_FILTER_LABEL).min(bar.width() / 2.0);
    let keep_w = measure(ui, KEEP_FILTER_LABEL).min(bar.width() / 2.0);
    let clear = egui::Rect::from_min_max(egui::pos2(bar.right() - clear_w, bar.top()), bar.max);
    let keep = egui::Rect::from_min_max(
        egui::pos2(
            (clear.left() - spacing::SPACE_2 - keep_w).max(bar.left()),
            bar.top(),
        ),
        egui::pos2(
            (clear.left() - spacing::SPACE_2).max(bar.left()),
            bar.bottom(),
        ),
    );
    let said = if filter.status == FilterProfileStatus::Loading {
        FILTER_BAR_READING.to_owned()
    } else {
        filter.summary()
    };
    let words = egui::Rect::from_min_max(
        bar.min,
        egui::pos2(
            (keep.left() - spacing::SPACE_3).max(bar.left()),
            bar.bottom(),
        ),
    );
    let mut column_marks = Vec::new();
    if words.width() > 1.0 {
        let painter = ui.painter().with_clip_rect(words.intersect(ui.clip_rect()));
        let filtered_cols: Vec<&str> =
            if filter.status == FilterProfileStatus::Loading || filter.chart_selection {
                Vec::new()
            } else {
                filter
                    .state
                    .map(ExplorerFilterState::columns)
                    .unwrap_or_default()
            };
        let resolved: Vec<&ColumnMark> = filtered_cols
            .iter()
            .filter_map(|name| {
                input
                    .columns
                    .iter()
                    .find(|c| c.name() == *name)
                    .map(|c| &c.mark)
            })
            .collect();
        let min_chip = ColumnMark::min_chip_width(&painter, &figure_font(), control::ICON_XS);
        let prefix = text_ink::fit(
            &painter,
            "Filtered by ",
            figure_font(),
            words.width(),
            paint(palette.secondary),
        );
        let chips_fit = !resolved.is_empty()
            && resolved.len() == filtered_cols.len()
            && !prefix.elided
            && words.width() >= prefix.size().x + min_chip;
        let cut = if chips_fit {
            let mut x = words.left();
            let mut clipped = false;
            if prefix.size().x > 0.0 {
                painter.galley(
                    egui::pos2(x, words.center().y - prefix.size().y / 2.0),
                    prefix.clone(),
                    paint(palette.secondary),
                );
                x += prefix.size().x;
            }
            let paint_params = MarkPaint::new(
                figure_font(),
                control::ICON_XS,
                MarkShape::Chip,
                palette.mode,
            );
            for (idx, mark) in resolved.iter().enumerate() {
                if idx > 0 {
                    x += spacing::SPACE_1;
                }
                let room = (words.right() - x).max(0.0);
                if room < min_chip {
                    clipped = true;
                    break;
                }
                let bare = mark.with_label(mark.column.clone());
                let nat_w = bare.natural_width(
                    &painter,
                    &paint_params.font,
                    paint_params.icon_size,
                    paint_params.shape,
                );
                if nat_w > room {
                    clipped = true;
                }
                let slot = egui::Rect::from_min_max(
                    egui::pos2(x, words.top()),
                    egui::pos2(words.right(), words.bottom()),
                );
                let chip = bare.paint(&painter, slot, &paint_params);
                x = chip.rect.right();
                column_marks.push(chip);
            }
            clipped
        } else {
            let galley = text_ink::fit(
                &painter,
                &said,
                figure_font(),
                words.width(),
                paint(palette.secondary),
            );
            let cut = galley.elided;
            painter.galley(
                egui::pos2(words.left(), words.center().y - galley.size().y / 2.0),
                galley,
                paint(palette.secondary),
            );
            cut
        };
        // Words cut short are whole on hover, as a row's name is.
        let hit = words.intersect(ui.clip_rect());
        if cut && hit.width() > 0.0 && hit.height() > 0.0 {
            ui.interact(
                hit,
                egui::Id::new("column-explorer-filter-bar-said"),
                egui::Sense::hover(),
            )
            .on_hover_text(&said);
        }
    }
    if bar_button(
        ui,
        keep,
        KEEP_FILTER_LABEL,
        filter
            .keep_refusal
            .unwrap_or("Keep the filter as an unsaved step (\u{21e7}W)"),
        filter.keep_refusal.is_none(),
        true,
        drawn,
    ) {
        drawn.action = Some(ExplorerAction::KeepFilter);
    }
    if bar_button(
        ui,
        clear,
        CLEAR_FILTER_LABEL,
        "Show every row again",
        true,
        false,
        drawn,
    ) {
        drawn.action = Some(ExplorerAction::ClearFilter);
    }
    drawn.filter_bar = Some(FilterBarDrawn {
        rect: bar,
        said,
        column_marks,
        keep,
        keep_enabled: filter.keep_refusal.is_none(),
        clear,
    });
}

/// The scale a numeric card is drawn on, resolved from the reader's choice
/// and the column's moments as the grid's columns resolve it.
fn resolved_scale(column: &ExplorerColumn<'_>, chosen: GridScale) -> crate::grid_scale::Resolved {
    crate::grid_scale::resolve(chosen, column.profile.moments.as_ref())
}

/// The transform a resolved scale bins the column again in, or `None` for
/// linear.
const fn rebin_scale(scale: ScaleType) -> Option<RebinScale> {
    match scale {
        ScaleType::Log => Some(RebinScale::Log),
        ScaleType::Symlog => Some(RebinScale::Symlog),
        ScaleType::Linear | ScaleType::Pow | ScaleType::Sqrt => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::profile::{TemporalDistribution, TemporalQuantiles};
    use brightfield_engine::profile::{BIN_RESOLUTION, DISPLAY_BINS};
    use brightfield_engine::{ColumnMoments, Distribution, TopValue};

    // -- Profiles -----------------------------------------------------------

    fn bare(
        name: &str,
        type_name: &str,
        non_null: u64,
        nulls: u64,
        distinct: u64,
    ) -> ColumnProfile {
        ColumnProfile {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
            non_null,
            nulls,
            distinct,
            distinct_approximate: false,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            top_values: Vec::new(),
            example: None,
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    fn numeric(name: &str, min: f64, max: f64) -> ColumnProfile {
        let mut p = bare(name, "DOUBLE", 100, 0, 80);
        p.min = Some(format!("{min}"));
        p.max = Some(format!("{max}"));
        let span = max - min;
        let at = |t: f64| t.mul_add(span, min);
        let mut bins = vec![0u64; BIN_RESOLUTION];
        for (i, b) in bins.iter_mut().enumerate() {
            *b = (i % 7) as u64 + 1;
        }
        p.moments = Some(ColumnMoments {
            mean: at(0.4),
            median: at(0.5),
            upper_quartile: Some(at(0.75)),
            p5: Some(at(0.05)),
            lower_quartile: Some(at(0.25)),
            p95: Some(at(0.95)),
            skew: Some(0.2),
            sd: Some(span / 4.0),
            distinct: 80,
            min,
            max,
            distribution: Distribution::Bins(bins),
        });
        p.example = Some(format!("{}", at(0.5)));
        p
    }

    fn constant_number(name: &str) -> ColumnProfile {
        let mut p = numeric(name, 7.0, 7.0);
        p.distinct = 1;
        if let Some(m) = p.moments.as_mut() {
            m.distinct = 1;
            m.distribution = Distribution::Values(vec![(7.0, 100)]);
        }
        p
    }

    fn temporal(name: &str) -> ColumnProfile {
        let mut p = bare(name, "DATE", 100, 0, 90);
        p.min = Some("2021-01-01".to_owned());
        p.max = Some("2024-03-15".to_owned());
        let mut bins = [0u64; DISPLAY_BINS];
        for (i, b) in bins.iter_mut().enumerate() {
            *b = i as u64 % 5 + 1;
        }
        p.temporal = Some(TemporalQuantiles {
            p5: "2021-02-01".to_owned(),
            p25: "2022-01-01".to_owned(),
            median: "2022-07-01".to_owned(),
            p75: "2023-06-01".to_owned(),
            p95: "2024-02-01".to_owned(),
            distribution: Some(TemporalDistribution {
                min_us: 1_609_459_200_000_000,
                max_us: 1_710_460_800_000_000,
                bins,
            }),
        });
        p
    }

    fn text(
        name: &str,
        non_null: u64,
        nulls: u64,
        distinct: u64,
        tops: &[(&str, u64)],
    ) -> ColumnProfile {
        let mut p = bare(name, "VARCHAR", non_null, nulls, distinct);
        p.top_values = tops
            .iter()
            .map(|(v, n)| TopValue {
                value: (*v).to_owned(),
                count: *n,
            })
            .collect();
        p.top = p.top_values.first().map(|t| t.value.clone());
        p.example = p.top.clone();
        p
    }

    fn column(profile: &ColumnProfile, index: usize) -> ExplorerColumn<'_> {
        let mark = ColumnMark::from_profile(profile, None, None, false, profile.name.clone());
        let glyph = mark.glyph;
        ExplorerColumn {
            profile,
            source_index: index + 1,
            heading: profile.name.clone(),
            mark,
            glyph,
            storage: profile.type_name.clone(),
            label: None,
            leaf: None,
            title: None,
            invalid: 0,
            representation: Representation::default(),
        }
    }

    fn columns(profiles: &[ColumnProfile]) -> Vec<ExplorerColumn<'_>> {
        profiles
            .iter()
            .enumerate()
            .map(|(i, p)| column(p, i))
            .collect()
    }

    // -- Frames -------------------------------------------------------------

    fn no_rebins(_: &str, _: RebinScale) -> RebinState<'static> {
        RebinState::None
    }

    struct Bench {
        ctx: egui::Context,
        area: egui::Rect,
        /// The texts the last frame painted, read inside that frame.
        texts: std::cell::RefCell<Vec<text_ink::DrawnText>>,
        /// The filter the frames draw, and why clicks are refused, if they are.
        filter: std::cell::RefCell<ExplorerFilterState>,
        refusal: std::cell::Cell<Option<&'static str>>,
        /// Why `Keep as filter` takes no click, if it takes none.
        keep_refusal: std::cell::Cell<Option<&'static str>>,
    }

    impl Bench {
        fn new(width: f32, height: f32) -> Self {
            let ctx = egui::Context::default();
            crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
            Self {
                ctx,
                area: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height)),
                texts: std::cell::RefCell::new(Vec::new()),
                filter: std::cell::RefCell::default(),
                refusal: std::cell::Cell::new(None),
                keep_refusal: std::cell::Cell::new(None),
            }
        }

        fn frame_with<'r>(
            &self,
            cols: &[ExplorerColumn<'_>],
            state: &mut ColumnExplorerState,
            rebin_of: &dyn Fn(&str, RebinScale) -> RebinState<'r>,
            events: Vec<egui::Event>,
        ) -> ColumnExplorerDrawn {
            let filter = self.filter.borrow();
            let input = ExplorerInput {
                columns: cols,
                mode: Mode::Light,
                rebin_of,
                filter: ExplorerFilter {
                    state: Some(&filter),
                    refusal: self.refusal.get(),
                    keep_refusal: self.keep_refusal.get(),
                    ..ExplorerFilter::default()
                },
                takes_keys: true,
                reference_joins: None,
            };
            let mut out = None;
            let screen = egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.area.width() + 40.0, self.area.height() + 40.0),
            );
            let _ = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    out = Some(draw_column_explorer(ui, self.area, &input, state));
                    *self.texts.borrow_mut() = text_ink::frame_text(ui.ctx());
                },
            );
            out.expect("drawn")
        }

        fn frame(
            &self,
            cols: &[ExplorerColumn<'_>],
            state: &mut ColumnExplorerState,
            events: Vec<egui::Event>,
        ) -> ColumnExplorerDrawn {
            self.frame_with(cols, state, &no_rebins, events)
        }

        /// Two frames: the first lays out, the second carries `events`.
        fn settle(
            &self,
            cols: &[ExplorerColumn<'_>],
            state: &mut ColumnExplorerState,
            events: Vec<egui::Event>,
        ) -> ColumnExplorerDrawn {
            self.frame(cols, state, Vec::new());
            self.frame(cols, state, events)
        }
    }

    fn click(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn row<'d>(drawn: &'d ColumnExplorerDrawn, name: &str) -> &'d RowDrawn {
        drawn
            .rows
            .iter()
            .find(|r| r.column == name)
            .unwrap_or_else(|| panic!("row {name} drawn"))
    }

    fn card<'d>(drawn: &'d ColumnExplorerDrawn, name: &str) -> &'d CardDrawn {
        drawn
            .cards
            .iter()
            .find(|c| c.column == name)
            .unwrap_or_else(|| panic!("card {name} drawn"))
    }

    fn mixture() -> Vec<ColumnProfile> {
        let mut missing = text("missing", 0, 10, 0, &[]);
        missing.example = None;
        let mut nested = bare("meta", "STRUCT(a INTEGER)", 100, 0, 0);
        nested.example = None;
        vec![
            numeric("balance", -1300.0, 14_000.0),
            temporal("opened"),
            text("iata", 100, 0, 60, &[("\\N", 21), ("LHR", 3)]),
            text("name", 7698, 0, 7680, &[("Springfield", 3)]),
            text("status", 100, 0, 1, &[("active", 100)]),
            constant_number("version"),
            missing,
            bare("empty", "VARCHAR", 0, 0, 0),
            nested,
            text("note", 100, 0, 40, &[("", 30), ("ok", 20)]),
            text("flag", 60, 40, 3, &[("NULL", 40), ("Y", 15), ("N", 5)]),
        ]
    }

    // -- Closed rows --------------------------------------------------------

    #[test]
    fn every_kind_of_column_draws_its_own_picture_and_figures() {
        let profiles = mixture();
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 600.0);
        let mut state = ColumnExplorerState::default();
        let drawn = bench.settle(&cols, &mut state, Vec::new());

        let expect = |name: &str, kind: VisualKind, summary: &str, share: &str| {
            let r = row(&drawn, name);
            assert_eq!(r.visual, kind, "{name}'s picture");
            assert_eq!(r.summary, summary, "{name}'s summary");
            assert_eq!(r.share, share, "{name}'s share not valid");
        };
        expect(
            "balance",
            VisualKind::NumericHistogram,
            "-1.3k..14k",
            ALL_VALID,
        );
        expect("iata", VisualKind::TopShare, "\\N 21%", ALL_VALID);
        expect("name", VisualKind::Cardinality, "7.68K", ALL_VALID);
        expect("status", VisualKind::Constant, "1 const", ALL_VALID);
        expect("version", VisualKind::Constant, "1 const", ALL_VALID);
        expect("missing", VisualKind::Words, "all null", "100%");
        expect("empty", VisualKind::Words, "no rows", ALL_VALID);
        expect("meta", VisualKind::Words, "STRUCT(a INTEGER)", ALL_VALID);
        expect("note", VisualKind::TopShare, "(empty) 30%", ALL_VALID);
        expect("flag", VisualKind::TopShare, "\"NULL\" 40%", "40%");

        assert!(row(&drawn, "iata").sentinel, "\\N is tinted as a sentinel");
        assert!(
            row(&drawn, "note").sentinel,
            "the empty string is a sentinel"
        );
        assert!(row(&drawn, "flag").sentinel, "a literal NULL is a sentinel");
        assert!(!row(&drawn, "status").sentinel);

        let opened = row(&drawn, "opened");
        assert_eq!(opened.visual, VisualKind::TemporalHistogram);
        assert!(
            opened.summary == "2021-01-01..2024-03-15" || opened.summary == "3.2 years",
            "a temporal summary is its fitted range or its span: {}",
            opened.summary
        );

        // A picture or words in every row: no row leaves its visual and its
        // summary both empty.
        for r in &drawn.rows {
            assert!(!r.summary.is_empty(), "{} says something", r.column);
            assert!(
                r.visual_marks > 0 || r.visual == VisualKind::Words,
                "{} draws a mark",
                r.column
            );
        }
    }

    #[test]
    fn an_estimated_distinct_count_carries_a_tilde() {
        let mut p = text("name", 7698, 0, 7680, &[("Springfield", 3)]);
        p.distinct_approximate = true;
        let profiles = vec![p];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 200.0);
        let drawn = bench.settle(&cols, &mut ColumnExplorerState::default(), Vec::new());
        assert_eq!(row(&drawn, "name").summary, "~7.68K");
    }

    #[test]
    fn the_share_not_valid_counts_failed_values_from_the_table_s_facts() {
        let profiles = vec![numeric("amount", 1.0, 9.0)];
        let mut cols = columns(&profiles);
        cols[0].invalid = 4;
        let bench = Bench::new(348.0, 200.0);
        let drawn = bench.settle(&cols, &mut ColumnExplorerState::default(), Vec::new());
        assert_eq!(row(&drawn, "amount").share, "4%");
    }

    #[test]
    fn examples_put_one_value_in_place_of_the_picture() {
        let profiles = mixture();
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 600.0);
        set_showing_examples(&bench.ctx, true);
        let drawn = bench.settle(&cols, &mut ColumnExplorerState::default(), Vec::new());
        assert!(drawn.examples);
        let balance = row(&drawn, "balance");
        assert_eq!(balance.visual, VisualKind::Example);
        assert_eq!(balance.example.as_deref(), Some("6350"));
        // A column with no example keeps what it says.
        assert_eq!(row(&drawn, "missing").visual, VisualKind::Words);
    }

    #[test]
    fn a_cut_example_says_the_whole_value_on_hover_and_never_the_hidden_picture() {
        let long = "a reference number far too long for the picture's slot";
        let mut profiles = vec![text(
            "reference",
            100,
            0,
            3,
            &[("short", 90), ("other", 10)],
        )];
        for (example, said) in [(long, Some(long)), ("ok", None)] {
            profiles[0].example = Some(example.to_owned());
            let cols = columns(&profiles);
            let bench = Bench::new(348.0, 600.0);
            let mut state = ColumnExplorerState::default();
            set_showing_examples(&bench.ctx, true);
            let drawn = bench.settle(&cols, &mut state, Vec::new());
            let over = row(&drawn, "reference").visual_rect.center();
            let drawn = bench.settle(&cols, &mut state, vec![egui::Event::PointerMoved(over)]);
            assert_eq!(row(&drawn, "reference").hover.as_deref(), said);
        }
    }

    #[test]
    fn the_examples_switch_flips_the_window_s_choice() {
        let profiles = mixture();
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 600.0);
        let mut state = ColumnExplorerState::default();
        let first = bench.settle(&cols, &mut state, Vec::new());
        let switch = first.examples_switch.expect("the switch draws");
        bench.frame(&cols, &mut state, click(switch.center()));
        assert!(showing_examples(&bench.ctx));
        assert!(bench.frame(&cols, &mut state, Vec::new()).examples);
    }

    // -- Cards --------------------------------------------------------------

    #[test]
    fn a_click_opens_a_card_and_selects_the_column_and_a_second_closes_it() {
        let profiles = mixture();
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        let first = bench.settle(&cols, &mut state, Vec::new());
        let at = row(&first, "iata").name_rect.center();
        let opened = bench.frame(&cols, &mut state, click(at));
        assert!(state.open.contains("iata"));
        assert_eq!(
            opened.action,
            Some(ExplorerAction::SelectColumn("iata".to_owned()))
        );
        let shown = bench.frame(&cols, &mut state, Vec::new());
        let iata = card(&shown, "iata");
        assert!(iata.rect.top() >= row(&shown, "iata").rect.bottom() - 0.5);
        // Several cards may stay open.
        let at = row(&shown, "balance").name_rect.center();
        bench.frame(&cols, &mut state, click(at));
        assert!(state.open.contains("iata") && state.open.contains("balance"));
        let shown = bench.frame(&cols, &mut state, Vec::new());
        let at = row(&shown, "iata").name_rect.center();
        bench.frame(&cols, &mut state, click(at));
        assert!(!state.open.contains("iata"));
    }

    #[test]
    fn enter_on_a_focused_row_toggles_it() {
        let profiles = mixture();
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 600.0);
        let mut state = ColumnExplorerState::default();
        let first = bench.settle(&cols, &mut state, Vec::new());
        let id = row(&first, "name").id;
        bench.ctx.memory_mut(|m| m.request_focus(id));
        bench.frame(&cols, &mut state, Vec::new());
        let key = |pressed| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let drawn = bench.frame(&cols, &mut state, vec![key(true), key(false)]);
        assert!(state.open.contains("name"));
        assert_eq!(
            drawn.action,
            Some(ExplorerAction::SelectColumn("name".to_owned()))
        );
    }

    #[test]
    fn a_categorical_card_counts_every_row_once_and_tells_a_literal_null_from_a_missing_one() {
        let profiles = vec![text(
            "flag",
            60,
            40,
            14,
            &[
                ("NULL", 20),
                ("Y", 9),
                ("N", 5),
                ("\\N", 4),
                ("a", 3),
                ("b", 3),
                ("c", 2),
                ("d", 2),
                ("e", 1),
                ("f", 1),
            ],
        )];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("flag".to_owned());
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        let CardParts::Categorical(rows) = &card(&drawn, "flag").parts else {
            panic!("a text column opens a categorical card");
        };
        assert_eq!(rows.len(), 12, "ten values, Other and NULL");
        let total: u64 = rows.iter().map(|r| r.count).sum();
        assert_eq!(total, 100, "the rows sum to the row count");
        assert_eq!(rows[0].value, CategoryValue::Value("NULL".to_owned()));
        assert_eq!(rows[0].label, "\"NULL\"");
        assert_eq!(rows[0].share, "20%");
        let other = &rows[10];
        assert_eq!(other.value, CategoryValue::Other { values: 4 });
        assert_eq!(other.label, "Other (4 values)");
        assert_eq!(other.count, 10);
        let null = &rows[11];
        assert_eq!(null.value, CategoryValue::Null);
        assert_eq!(null.label, NULL_LABEL);
        assert_eq!(null.count, 40);
        assert_ne!(rows[0].label, null.label);
        assert!(rows[3].sentinel, "\\N is tinted");
        // Each value's bar is its share of the card's width.
        let full = rows[0].rect.width();
        assert!((rows[0].bar.width() - full * 0.2).abs() < 1.0);
    }

    #[test]
    fn a_numeric_card_draws_its_histogram_rug_ladder_switch_and_nine_statistics() {
        let profiles = vec![numeric("balance", -1300.0, 14_000.0)];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("balance".to_owned());
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        let c = card(&drawn, "balance");
        assert!(c.header.distinct.contains("80"));
        let CardParts::Numeric(n) = &c.parts else {
            panic!("a numeric card");
        };
        assert_eq!(n.picture, Picture::Linear);
        assert_eq!(n.bars.len(), DISPLAY_BINS);
        let stat_labels: Vec<&str> = n.stats.iter().map(|(l, _)| *l).collect();
        assert_eq!(
            stat_labels,
            ["min", "max", "p5", "p25", "median", "p75", "p95", "mean", "sd"]
        );
        let switch: Vec<GridScale> = n.switch.iter().map(|(s, _)| *s).collect();
        assert_eq!(switch, GridScale::ALL);
        assert!(n.zero_line.is_some(), "the range spans zero");
        assert!(!n.gridlines.is_empty());
        assert!(n.rug_ticks > 0);
        // The ladder and the bars share one x mapping.
        let h = n.histogram;
        let x_of = |v: f64| h.left() + h.width() * ((v + 1300.0) / 15_300.0) as f32;
        let median = x_of(6350.0);
        assert!((n.ladder.median_x.expect("median") - median).abs() < 1.0);
        assert!((n.zero_line.expect("zero") - x_of(0.0)).abs() < 1.0);
        assert!(drawn.rebins_wanted.is_empty(), "linear needs no re-binning");
    }

    /// **A filtered column whose card is only words keeps a way to let its own
    /// filter go**: the other conditions leave it no values to click off, so
    /// the line under the words clears that column's filter alone.
    #[test]
    fn a_card_of_words_lets_its_columns_filter_go() {
        let profiles = vec![
            bare("gone", "VARCHAR", 0, 100, 0),
            numeric("price", 1.0, 9.0),
        ];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("gone".to_owned());
        let plain = bench.settle(&cols, &mut state, Vec::new());
        assert_eq!(card(&plain, "gone").filter_note, None);
        let plain_height = card(&plain, "gone").rect.height();

        bench
            .filter
            .borrow_mut()
            .toggle_value("gone", Some("a".to_owned()));
        let held = bench.settle(&cols, &mut state, Vec::new());
        let noted = card(&held, "gone");
        assert_eq!(
            noted.filter_note.as_deref(),
            Some(crate::explorer_filter::CLEAR_COLUMN_FILTER)
        );
        assert!(
            noted.rect.height() > plain_height,
            "the line has its own row"
        );
        let at = held
            .controls
            .iter()
            .find(|control| control.name == "Stop filtering by gone")
            .expect("the line is a control")
            .rect
            .center();
        let clicked = bench.frame(&cols, &mut state, click(at));
        assert_eq!(
            clicked.action,
            Some(ExplorerAction::ClearColumnFilter("gone".to_owned()))
        );
    }

    /// **A held range the picture does not reach paints no brush**, and one
    /// it does reach is painted inside the plot.
    #[test]
    fn a_range_outside_the_picture_paints_no_brush() {
        let profiles = vec![numeric("price", 0.0, 1000.0)];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("price".to_owned());
        state.scale.insert("price".to_owned(), GridScale::Linear);
        let brush_of = |lo: f64, hi: f64, state: &mut ColumnExplorerState| {
            bench.filter.borrow_mut().set_range(
                "price",
                crate::explorer_filter::numeric_range("price", lo, hi, false),
            );
            let drawn = bench.settle(&cols, state, Vec::new());
            let CardParts::Numeric(n) = &card(&drawn, "price").parts else {
                panic!("numeric");
            };
            (n.brush, n.histogram)
        };
        assert_eq!(brush_of(5000.0, 6000.0, &mut state).0, None);
        assert_eq!(brush_of(-90.0, -10.0, &mut state).0, None);
        let (inside, plot) = brush_of(250.0, 500.0, &mut state);
        let inside = inside.expect("a brush");
        assert!(inside.left() >= plot.left() && inside.right() <= plot.right());
        assert!((inside.width() - plot.width() / 4.0).abs() < 1.5);
        // A range that ends at the picture's right edge stays inside it.
        let (edge, plot) = brush_of(1000.0, 2000.0, &mut state);
        let edge = edge.expect("a brush at the edge");
        assert!(edge.right() <= plot.right() + 0.01 && edge.width() >= 1.0);
    }

    /// **A picture of one value offers no brush**: its plot names no control
    /// to drag across, where a picture with a range names one.
    #[test]
    fn a_picture_of_one_value_offers_no_brush() {
        let profiles = vec![numeric("price", 1.0, 1000.0)];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("price".to_owned());
        state.scale.insert("price".to_owned(), GridScale::Log);
        let brushes = |drawn: &ColumnExplorerDrawn| {
            drawn
                .controls
                .iter()
                .any(|control| control.name == "Brush a range of price")
        };
        let mut edges = [0.0; DISPLAY_BINS + 1];
        for (i, e) in edges.iter_mut().enumerate() {
            *e = 10f64.powf(3.0 * i as f64 / DISPLAY_BINS as f64);
        }
        let ranged = NumericRebin {
            scale: RebinScale::Log,
            edges,
            bins: [4; DISPLAY_BINS],
            included: 96,
            excluded_non_positive: 0,
            t_min: 0.0,
            t_max: 1000f64.ln(),
        };
        let ready = |_: &str, _: RebinScale| RebinState::Ready(&ranged);
        assert!(brushes(&bench.frame_with(
            &cols,
            &mut state,
            &ready,
            Vec::new()
        )));

        let mut one_bin = [0; DISPLAY_BINS];
        one_bin[0] = 96;
        let one_value = NumericRebin {
            edges: [7.0; DISPLAY_BINS + 1],
            bins: one_bin,
            t_min: 7f64.ln(),
            t_max: 7f64.ln(),
            ..ranged.clone()
        };
        let ready = |_: &str, _: RebinScale| RebinState::Ready(&one_value);
        assert!(!brushes(&bench.frame_with(
            &cols,
            &mut state,
            &ready,
            Vec::new()
        )));
    }

    #[test]
    fn a_log_card_asks_for_its_rebin_draws_linear_meanwhile_and_the_rebin_once_held() {
        let profiles = vec![numeric("price", 1.0, 1000.0)];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("price".to_owned());
        state.scale.insert("price".to_owned(), GridScale::Log);

        let wanting = bench.settle(&cols, &mut state, Vec::new());
        assert_eq!(
            wanting.rebins_wanted,
            [("price".to_owned(), RebinScale::Log)]
        );
        let CardParts::Numeric(n) = &card(&wanting, "price").parts else {
            panic!("numeric");
        };
        assert_eq!(n.picture, Picture::Linear);
        assert!(n.note.as_deref().is_some_and(|t| t.contains("Reading")));

        let pending = |_: &str, _: RebinScale| RebinState::Pending;
        let drawn = bench.frame_with(&cols, &mut state, &pending, Vec::new());
        assert!(
            drawn.rebins_wanted.is_empty(),
            "a pending read is not asked again"
        );

        let failed = |_: &str, _: RebinScale| RebinState::Failed("the file moved");
        let drawn = bench.frame_with(&cols, &mut state, &failed, Vec::new());
        let CardParts::Numeric(n) = &card(&drawn, "price").parts else {
            panic!("numeric");
        };
        assert!(n
            .note
            .as_deref()
            .is_some_and(|t| t.contains("the file moved")));

        let mut edges = [0.0; DISPLAY_BINS + 1];
        for (i, e) in edges.iter_mut().enumerate() {
            *e = 10f64.powf(3.0 * i as f64 / DISPLAY_BINS as f64);
        }
        let rebin = NumericRebin {
            scale: RebinScale::Log,
            edges,
            bins: [4; DISPLAY_BINS],
            included: 96,
            excluded_non_positive: 3,
            t_min: 0.0,
            t_max: 1000f64.ln(),
        };
        let ready = |_: &str, _: RebinScale| RebinState::Ready(&rebin);
        let drawn = bench.frame_with(&cols, &mut state, &ready, Vec::new());
        let CardParts::Numeric(n) = &card(&drawn, "price").parts else {
            panic!("numeric");
        };
        assert_eq!(n.picture, Picture::Rebinned(RebinScale::Log));
        assert!(
            n.note.as_deref().is_some_and(|t| t.contains('3')),
            "{:?}",
            n.note
        );
        let median = profiles[0].moments.as_ref().expect("moments").median;
        let want = n.histogram.left()
            + n.histogram.width() * rebin.position_of(median).expect("positive") as f32;
        assert!((n.ladder.median_x.expect("median") - want).abs() < 1.0);
    }

    #[test]
    fn a_scale_that_cannot_apply_says_so() {
        let profiles = vec![numeric("balance", -5.0, 5.0)];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("balance".to_owned());
        state.scale.insert("balance".to_owned(), GridScale::Log);
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        let CardParts::Numeric(n) = &card(&drawn, "balance").parts else {
            panic!("numeric");
        };
        assert_eq!(n.note.as_deref(), Some("linear: has zeros or negatives"));
        assert!(drawn.rebins_wanted.is_empty());
    }

    #[test]
    fn clicking_a_scale_word_changes_that_card_s_scale() {
        let profiles = vec![numeric("price", 1.0, 1000.0)];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("price".to_owned());
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        let CardParts::Numeric(n) = &card(&drawn, "price").parts else {
            panic!("numeric");
        };
        let symlog = n.switch[3].1.center();
        bench.frame(&cols, &mut state, click(symlog));
        assert_eq!(state.scale_of("price"), GridScale::Symlog);
        assert!(state.open.contains("price"), "the card stays open");
    }

    #[test]
    fn the_frame_a_scale_is_clicked_on_marks_the_scale_it_draws() {
        let profiles = vec![numeric("price", 1.0, 1000.0)];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("price".to_owned());
        state.scale.insert("price".to_owned(), GridScale::Log);
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        let CardParts::Numeric(n) = &card(&drawn, "price").parts else {
            panic!("numeric");
        };
        assert_eq!(n.marked, GridScale::Log);
        let linear = n.switch[1].1.center();
        let drawn = bench.frame(&cols, &mut state, click(linear));
        let CardParts::Numeric(n) = &card(&drawn, "price").parts else {
            panic!("numeric");
        };
        assert_eq!(n.picture, Picture::Linear);
        assert_eq!(n.marked, GridScale::Linear, "the switch lags its histogram");
    }

    #[test]
    fn a_temporal_card_states_its_span_and_quantiles() {
        let profiles = vec![temporal("opened")];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("opened".to_owned());
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        let CardParts::Temporal(t) = &card(&drawn, "opened").parts else {
            panic!("temporal");
        };
        assert_eq!(t.bars.len(), DISPLAY_BINS);
        assert_eq!(t.span, "3.2 years");
        let labels: Vec<&str> = t.stats.iter().map(|(l, _)| *l).collect();
        assert_eq!(
            labels,
            ["earliest", "latest", "p5", "p25", "median", "p75", "p95"]
        );
        assert_eq!(t.stats[0].1, "2021-01-01");
    }

    #[test]
    fn columns_with_nothing_to_picture_open_onto_words() {
        let profiles = mixture();
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 2000.0);
        let mut state = ColumnExplorerState::default();
        for name in ["missing", "empty", "meta"] {
            state.open.insert(name.to_owned());
        }
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        for name in ["missing", "empty", "meta"] {
            assert!(
                matches!(&card(&drawn, name).parts, CardParts::Words(w) if !w.is_empty()),
                "{name} says why there is no picture"
            );
        }
    }

    // -- Header strip -------------------------------------------------------

    fn many(n: usize) -> Vec<ColumnProfile> {
        (0..n)
            .map(|i| {
                text(
                    &format!("c{i:03}"),
                    100,
                    0,
                    (i as u64 % 90) + 2,
                    &[("x", 1)],
                )
            })
            .collect()
    }

    #[test]
    fn a_sort_word_sorts_flips_and_puts_the_scroll_at_the_top() {
        let mut profiles = many(60);
        profiles.reverse();
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 400.0);
        let mut state = ColumnExplorerState {
            scroll: 300.0,
            ..ColumnExplorerState::default()
        };
        let first = bench.settle(&cols, &mut state, Vec::new());
        assert!(first.scroll > 0.0);
        let name = first
            .sort_words
            .iter()
            .find(|(f, _)| *f == SortField::Name)
            .expect("Name")
            .1;
        let sorted = bench.frame(&cols, &mut state, click(name.center()));
        assert!(sorted.sort_changed);
        assert_eq!(state.scroll, 0.0);
        assert_eq!(sorted.scroll, 0.0);
        assert_eq!(state.sort.field, SortField::Name);
        let shown = bench.frame(&cols, &mut state, Vec::new());
        assert_eq!(shown.rows[0].column, "c000");

        bench.frame(&cols, &mut state, click(name.center()));
        assert!(state.sort.descending, "the active field flips");

        let source = shown
            .sort_words
            .iter()
            .find(|(f, _)| *f == SortField::Index)
            .expect("Source")
            .1;
        bench.frame(&cols, &mut state, click(source.center()));
        assert_eq!(state.sort, GridSort::default());
        let back = bench.frame(&cols, &mut state, Vec::new());
        assert_eq!(back.rows[0].column, "c059", "source order is the table's");
    }

    #[test]
    fn the_distinct_sort_orders_by_distinct_values() {
        let profiles = mixture();
        let cols = columns(&profiles);
        let state = ColumnExplorerState {
            sort: GridSort {
                field: SortField::Distinct,
                descending: true,
            },
            ..ColumnExplorerState::default()
        };
        let order = listed(&cols, &state);
        assert_eq!(cols[order[0]].name(), "name");
    }

    /// **`Keep as filter` takes a click only while the filter can be kept**:
    /// refused, it names no control, draws dimmed and answers a click with
    /// nothing, while `Clear filter` beside it still clears.
    #[test]
    fn keep_as_filter_takes_no_click_while_it_is_refused() {
        let profiles = many(4);
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 400.0);
        let mut state = ColumnExplorerState::default();
        bench
            .filter
            .borrow_mut()
            .toggle_value(cols[0].name(), Some("a".to_owned()));

        let offered = bench.settle(&cols, &mut state, Vec::new());
        let bar = offered.filter_bar.clone().expect("the filter bar");
        assert!(bar.keep_enabled);
        let named = |drawn: &ColumnExplorerDrawn, label: &str| {
            drawn.controls.iter().any(|control| control.name == label)
        };
        assert!(named(&offered, KEEP_FILTER_LABEL));
        let kept = bench.frame(&cols, &mut state, click(bar.keep.center()));
        assert_eq!(kept.action, Some(ExplorerAction::KeepFilter));

        bench
            .keep_refusal
            .set(Some(crate::explorer_filter::WHERE_ALREADY_RECORDED));
        let refused = bench.settle(&cols, &mut state, Vec::new());
        let bar = refused.filter_bar.clone().expect("the filter bar");
        assert!(!bar.keep_enabled);
        assert!(!named(&refused, KEEP_FILTER_LABEL));
        assert!(named(&refused, CLEAR_FILTER_LABEL));
        let clicked = bench.frame(&cols, &mut state, click(bar.keep.center()));
        assert_eq!(clicked.action, None);
        let cleared = bench.frame(&cols, &mut state, click(bar.clear.center()));
        assert_eq!(cleared.action, Some(ExplorerAction::ClearFilter));
    }

    /// **A brush over a re-binned picture's outer bins keeps the column's own
    /// extremes**, whose edges come back through the scale a rounding away; a
    /// `log` picture of a column with rows at or below zero starts above
    /// zero and under its first edge; and a picture of one value has no
    /// range.
    #[test]
    fn a_rebinned_brush_keeps_the_columns_extremes() {
        let profile = numeric("price", 3.0, 14472.0);
        let moments = profile.moments.as_ref().expect("moments");
        let mut edges = [0.0; DISPLAY_BINS + 1];
        let (t_min, t_max) = (3f64.ln(), 14472f64.ln());
        for (i, e) in edges.iter_mut().enumerate() {
            *e = (t_min + (t_max - t_min) * i as f64 / DISPLAY_BINS as f64).exp();
        }
        // The rounding the fix is for: the outer edges miss the extremes.
        edges[0] = 3.000_000_000_000_000_4;
        edges[DISPLAY_BINS] = 14_471.999_999;
        let rebin = NumericRebin {
            scale: RebinScale::Log,
            edges,
            bins: [4; DISPLAY_BINS],
            included: 96,
            excluded_non_positive: 0,
            t_min,
            t_max,
        };
        let range = |rebin: &NumericRebin, moments, first, last| {
            card::numeric_bins_range("price", &[], moments, Some(rebin), first, last)
        };
        let whole = range(&rebin, moments, 0, DISPLAY_BINS - 1).expect("a range");
        assert_eq!((whole.lo, whole.hi), (3.0, 14472.0));
        assert_eq!(
            whole.sql, "\"price\" >= 3 AND \"price\" <= 14472",
            "the last bin is closed"
        );
        let inner = range(&rebin, moments, 2, 5).expect("a range");
        assert_eq!((inner.lo, inner.hi), (edges[2], edges[6]));

        let with_zeros = numeric("price", -5.0, 14472.0);
        let below = with_zeros.moments.as_ref().expect("moments");
        let from_first = range(&rebin, below, 0, 3).expect("a range");
        assert!(from_first.lo > 0.0 && from_first.lo < edges[0]);
        assert_eq!(from_first.hi, edges[4]);

        // Moments of an older read, over fewer rows than the picture: the
        // picture's own edges are the wider, and they stand.
        let narrower = numeric("price", 50.0, 9000.0);
        let stale = narrower.moments.as_ref().expect("moments");
        let over_stale = range(&rebin, stale, 0, DISPLAY_BINS - 1).expect("a range");
        assert_eq!(
            (over_stale.lo, over_stale.hi),
            (edges[0], edges[DISPLAY_BINS])
        );

        let one_value = NumericRebin {
            t_max: t_min,
            edges: [3.0; DISPLAY_BINS + 1],
            ..rebin
        };
        assert_eq!(range(&one_value, moments, 0, 0), None);
    }

    #[test]
    fn typing_in_the_filter_narrows_the_list_and_puts_the_scroll_at_the_top() {
        let profiles = many(60);
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 400.0);
        let mut state = ColumnExplorerState {
            scroll: 300.0,
            ..ColumnExplorerState::default()
        };
        let first = bench.settle(&cols, &mut state, Vec::new());
        let field = first.filter_rect.expect("filter box");
        bench.frame(&cols, &mut state, click(field.center()));
        let typed = bench.frame(&cols, &mut state, vec![egui::Event::Text("C05".to_owned())]);
        assert_eq!(state.filter, "C05");
        assert_eq!(state.scroll, 0.0);
        assert_eq!(typed.scroll, 0.0);
        let shown = bench.frame(&cols, &mut state, Vec::new());
        assert_eq!(shown.matched, 10, "c050 to c059, ignoring case");
    }

    #[test]
    fn the_filter_finds_a_type_leaf_or_title_and_says_when_nothing_matches() {
        let profiles = mixture();
        let mut cols = columns(&profiles);
        cols[0].leaf = Some("decimal_number".to_owned());
        cols[1].title = Some("Opening Date".to_owned());
        let bench = Bench::new(348.0, 600.0);
        let mut state = ColumnExplorerState {
            filter: "DECIMAL".to_owned(),
            ..ColumnExplorerState::default()
        };
        assert_eq!(listed(&cols, &state), [0]);
        state.filter = "opening".to_owned();
        assert_eq!(listed(&cols, &state), [1]);
        state.filter = "zzz".to_owned();
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        assert_eq!(drawn.matched, 0);
        assert!(drawn.rows.is_empty());
        assert!(drawn.no_match.is_some(), "says {NO_MATCH}");
    }

    // -- Geometry -----------------------------------------------------------

    fn overlaps(a: egui::Rect, b: egui::Rect) -> bool {
        a.intersect(b).width() > 0.5 && a.intersect(b).height() > 0.5
    }

    #[test]
    fn at_the_rail_s_narrowest_nothing_overlaps_or_clips_to_nothing() {
        let mut profiles = mixture();
        profiles.push(text(
            "country",
            100,
            0,
            40,
            &[("United States of America", 20)],
        ));
        let cols = columns(&profiles);
        let bench = Bench::new(MIN_WIDTH, 4000.0);
        let mut state = ColumnExplorerState::default();
        for p in &profiles {
            state.open.insert(p.name.clone());
        }
        // With several columns filtered the filter bar is drawn too, its
        // words giving way to its two controls.
        for column in ["country", "balance", "opened"] {
            bench
                .filter
                .borrow_mut()
                .toggle_value(column, Some("a".to_owned()));
        }
        let drawn = bench.settle(&cols, &mut state, Vec::new());

        let mut header: Vec<egui::Rect> = drawn.sort_words.iter().map(|(_, r)| *r).collect();
        header.extend(drawn.filter_rect);
        header.extend(drawn.examples_switch);
        let bar = drawn.filter_bar.as_ref().expect("the filter bar");
        header.extend([bar.keep, bar.clear]);
        assert_eq!(
            header.len(),
            SORT_FIELDS.len() + 4,
            "every header control drew"
        );
        for (i, a) in header.iter().enumerate() {
            assert!(a.width() > 4.0, "a header control keeps its width");
            assert!(a.right() <= drawn.rect.right() + 0.5, "inside the explorer");
            for b in &header[i + 1..] {
                assert!(!overlaps(*a, *b), "{a:?} overlaps {b:?}");
            }
        }
        for r in &drawn.rows {
            let slots = [
                r.glyph_rect,
                r.name_rect,
                r.visual_rect,
                r.summary_rect,
                r.share_rect,
            ];
            for (i, a) in slots.iter().enumerate() {
                assert!(a.width() > 4.0, "{}: a slot keeps its width", r.column);
                for b in &slots[i + 1..] {
                    assert!(!overlaps(*a, *b), "{}: {a:?} overlaps {b:?}", r.column);
                }
            }
            assert!(
                r.share_ink.width() <= r.share_rect.width() + 0.5,
                "{}: the share is never clipped",
                r.column
            );
        }
        assert!(drawn.cards.len() >= 5, "cards drew at the narrowest width");
        for c in &drawn.cards {
            assert!(
                c.content_bottom <= c.rect.bottom() + 0.5,
                "{}: the card's parts fit the height it was laid out at ({} > {})",
                c.column,
                c.content_bottom,
                c.rect.bottom()
            );
            for r in &drawn.rows {
                assert!(
                    !overlaps(c.rect, r.rect),
                    "{} card overlaps row {}",
                    c.column,
                    r.column
                );
            }
        }
        let texts = bench.texts.borrow();
        assert!(
            texts.len() > 100,
            "the frame's texts were read: {}",
            texts.len()
        );
        let collisions = text_ink::collisions(&texts);
        assert!(collisions.is_empty(), "texts collide: {collisions:#?}");
        // A leading value too long for the summary gives way; its share does
        // not.
        assert!(
            texts.iter().any(|t| !t.elided && t.text.ends_with(" 20%")),
            "the share 20% is drawn whole"
        );
    }

    #[test]
    fn a_wide_table_lays_out_and_paints_only_the_rows_on_screen() {
        let profiles = many(500);
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 400.0);
        let mut state = ColumnExplorerState {
            scroll: 5000.0,
            ..ColumnExplorerState::default()
        };
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        assert_eq!(drawn.matched, 500);
        let fits = (drawn.list_rect.height() / ROW_HEIGHT).ceil() as usize + 1;
        assert!(
            drawn.rows.len() <= fits,
            "{} rows drawn where {fits} fit",
            drawn.rows.len()
        );
        assert!(drawn
            .rows
            .iter()
            .all(|r| r.rect.intersects(drawn.list_rect)));
        assert!((drawn.content_height - 500.0 * ROW_HEIGHT).abs() < 1.0);
        let first = &drawn.rows[0].column;
        assert!(
            first.as_str() > "c150",
            "scrolled rows start part way: {first}"
        );
        let galleys = bench.texts.borrow().len();
        assert!(galleys > fits, "the frame's texts were read: {galleys}");
        assert!(
            galleys < fits * 6 + 20,
            "{galleys} texts painted for {fits} rows"
        );
    }

    #[test]
    fn every_control_has_a_name() {
        let profiles = mixture();
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("balance".to_owned());
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        assert!(drawn.controls.iter().all(|c| !c.name.trim().is_empty()));
        for word in [
            "Source",
            "Name",
            "Valid",
            "Distinct",
            EXAMPLES_LABEL,
            FILTER_HINT,
        ] {
            assert!(
                drawn.controls.iter().any(|c| c.name == word),
                "{word} is named"
            );
        }
        for word in ["auto", "linear", "log", "symlog"] {
            assert!(
                drawn.controls.iter().any(|c| c.name == word),
                "{word} is named"
            );
        }
        assert!(
            drawn.controls.iter().any(|c| c.name.contains("iata")),
            "a row is named for its column"
        );
    }

    // -- Ink ----------------------------------------------------------------

    #[test]
    fn every_text_clears_four_and_a_half_to_one_over_the_fills_it_sits_on() {
        use crate::column_mark::{category_label_bar_fill, ColumnInks};
        use meridian_design::semantic::ColumnKind;
        use meridian_design::validate::contrast;
        for mode in [Mode::Light, Mode::Dark] {
            let p = Palette::of(mode);
            let grounds = [
                ("ground", p.ground),
                ("hover", p.hover),
                (
                    "numeric wash",
                    ColumnInks::of(Some(ColumnKind::Number), mode)
                        .wash
                        .expect("wash"),
                ),
                (
                    "text wash",
                    ColumnInks::of(Some(ColumnKind::Words), mode)
                        .wash
                        .expect("wash"),
                ),
                (
                    "temporal wash",
                    ColumnInks::of(Some(ColumnKind::DateTime), mode)
                        .wash
                        .expect("wash"),
                ),
                (
                    "place wash",
                    ColumnInks::of(Some(ColumnKind::Place), mode)
                        .wash
                        .expect("wash"),
                ),
                (
                    "categorical bar",
                    category_label_bar_fill(Some(ColumnKind::Words), mode),
                ),
                (
                    "place categorical bar",
                    category_label_bar_fill(Some(ColumnKind::Place), mode),
                ),
                ("sentinel fill", p.sentinel_fill),
                ("other hatch", p.other_hatch),
                ("filter wash", p.filter_wash),
            ];
            for (ink_name, ink) in [
                ("primary", p.primary),
                ("secondary", p.secondary),
                ("sentinel", p.sentinel_ink),
            ] {
                for (ground_name, ground) in grounds {
                    let ratio = contrast(ink, ground);
                    assert!(
                        ratio >= 4.5,
                        "{mode:?}: {ink_name} on {ground_name} is {ratio:.2}:1"
                    );
                }
            }
        }
    }

    /// A closed row's histogram bars, one to three pixels wide, take an ink
    /// that clears 3:1 on the rail's ground and on a hovered or focused
    /// row's, in both modes.
    #[test]
    fn a_closed_rows_histogram_clears_three_to_one_at_rest_and_selected() {
        use meridian_design::semantic::ColumnKind;
        use meridian_design::validate::contrast;
        for mode in [Mode::Light, Mode::Dark] {
            let p = Palette::of(mode);
            for kind in ColumnKind::ALL {
                let ink = row::histogram_ink(Some(kind), mode);
                for (ground_name, ground) in [("ground", p.ground), ("selected", p.hover)] {
                    let ratio = contrast(ink, ground);
                    assert!(
                        ratio >= 3.0,
                        "{mode:?}: {kind:?} bars on {ground_name} are {ratio:.2}:1"
                    );
                }
            }
        }
    }

    // -- State --------------------------------------------------------------

    #[test]
    fn a_new_table_forgets_cards_scales_filter_and_scroll_but_not_the_sort() {
        let sort = GridSort {
            field: SortField::Valid,
            descending: true,
        };
        let mut state = ColumnExplorerState {
            open: BTreeSet::from(["a".to_owned()]),
            leading: vec!["a".to_owned()],
            filter: "x".to_owned(),
            scale: BTreeMap::from([("a".to_owned(), GridScale::Log)]),
            sort,
            scroll: 40.0,
        };
        state.table_changed();
        assert_eq!(
            state,
            ColumnExplorerState {
                sort,
                ..ColumnExplorerState::default()
            }
        );
    }

    #[test]
    fn explorer_columns_take_failures_and_the_unit_from_the_table_s_facts() {
        let profiles = vec![numeric("revenue", 1.0, 9.0), temporal("opened")];
        let facts = crate::one_step::ColumnFacts {
            column: "revenue".to_owned(),
            label: Some("finance.currency.amount".to_owned()),
            leaf: "amount".to_owned(),
            storage: "DOUBLE".to_owned(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows: 100,
            nulls: 0,
            invalid: 500,
            min: None,
            max: None,
            moments: None,
            distinct: 0,
            distinct_approximate: false,
            top_values: Vec::new(),
            temporal: None,
            title: Some("Amount".to_owned()),
            icon: None,
            representation: Representation {
                title_unit: Some("£".to_owned()),
                ..Representation::default()
            },
            struct_path: Vec::new(),
        };
        let band = ColumnBandFacts::new(&[facts]);
        let cols = explorer_columns(&profiles, &band, None);
        assert_eq!(cols[0].invalid, 100, "never more than the non-null rows");
        assert_eq!(cols[0].leaf.as_deref(), Some("amount"));
        assert_eq!(cols[0].title.as_deref(), Some("Amount"));
        assert_eq!(cols[0].heading, "revenue £");
        assert_eq!(cols[1].source_index, 2);
        assert_eq!(cols[1].invalid, 0);
        assert_eq!(cols[1].heading, "opened");
    }

    #[test]
    fn a_filtered_column_keeps_the_glyph_the_grid_header_draws() {
        // A profile of the rows a `where` keeps carries no FineType type: the
        // label and icon are the opened table's, in its facts.
        let profiles = vec![text("opened", 10, 0, 10, &[])];
        assert_eq!(
            profiles[0].semantic,
            brightfield_engine::SemanticType::NotAsked
        );
        let mut facts = crate::one_step::ColumnFacts {
            column: "opened".to_owned(),
            label: Some("datetime.date.iso".to_owned()),
            leaf: "iso".to_owned(),
            storage: "VARCHAR".to_owned(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows: 10,
            nulls: 0,
            invalid: 0,
            min: None,
            max: None,
            moments: None,
            distinct: 0,
            distinct_approximate: false,
            top_values: Vec::new(),
            temporal: None,
            title: None,
            icon: None,
            representation: Representation::default(),

            struct_path: Vec::new(),
        };
        let catalogue = brightfield_engine::semantic::parse_schema_catalogue(
            r#"[{"x-finetype-label": "finance.currency.amount", "pattern": ".+", "title": "Amount"}]"#,
        )
        .expect("the catalogue parses");
        for icon in [None, Some("mail".to_owned())] {
            facts.icon = icon;
            let header = crate::column_header::glyph_for(&facts);
            let band = ColumnBandFacts::new(std::slice::from_ref(&facts));
            for catalogue in [None, Some(&catalogue)] {
                let cols = explorer_columns(&profiles, &band, catalogue);
                assert_eq!(cols[0].glyph, header, "icon {:?}", facts.icon);
            }
        }
    }

    #[test]
    fn a_column_no_fact_names_takes_its_title_from_the_catalogue() {
        let catalogue = brightfield_engine::semantic::parse_schema_catalogue(
            r#"[{"x-finetype-label": "finance.currency.amount", "pattern": ".+", "title": "Amount"}]"#,
        )
        .expect("the catalogue parses");
        let mut labelled = numeric("revenue", 1.0, 9.0);
        labelled.semantic = brightfield_engine::SemanticType::Labelled {
            label: "finance.currency.amount".to_owned(),
            confidence: 1.0,
            check: brightfield_engine::ValueCheck::Checked {
                checked: 10,
                failed: 0,
            },
        };
        let profiles = vec![labelled];
        let cols = explorer_columns(&profiles, &ColumnBandFacts::default(), Some(&catalogue));
        assert_eq!(cols[0].title.as_deref(), Some("Amount"));
    }

    #[test]
    fn a_column_no_fact_names_takes_its_failures_from_its_profile() {
        let mut checked = numeric("revenue", 1.0, 9.0);
        checked.semantic = brightfield_engine::SemanticType::Labelled {
            label: "finance.currency.amount".to_owned(),
            confidence: 1.0,
            check: brightfield_engine::ValueCheck::Checked {
                checked: 10,
                failed: 2,
            },
        };
        let profiles = vec![checked];
        let cols = explorer_columns(&profiles, &ColumnBandFacts::default(), None);
        assert_eq!(cols[0].invalid, 20, "a fifth of the checked sample failed");
    }

    #[test]
    fn other_never_counts_more_values_than_the_rows_it_holds() {
        let profiles = vec![text("code", 60, 0, 900, &[("a", 50), ("b", 7)])];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 900.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("code".to_owned());
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        let CardParts::Categorical(rows) = &card(&drawn, "code").parts else {
            panic!("categorical");
        };
        let other = rows.last().expect("an Other row");
        assert_eq!(other.value, CategoryValue::Other { values: 3 });
        assert_eq!(other.label, "Other (3 values)");
    }

    #[test]
    fn a_categorical_card_lists_at_most_ten_values() {
        let tops: Vec<(String, u64)> = (0..12).map(|i| (format!("v{i}"), 10)).collect();
        let tops: Vec<(&str, u64)> = tops.iter().map(|(v, n)| (v.as_str(), *n)).collect();
        let profiles = vec![text("code", 200, 0, 40, &tops)];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 1200.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("code".to_owned());
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        let CardParts::Categorical(rows) = &card(&drawn, "code").parts else {
            panic!("categorical");
        };
        let values = rows
            .iter()
            .filter(|r| matches!(r.value, CategoryValue::Value(_)))
            .count();
        assert_eq!(values, 10);
        let total: u64 = rows.iter().map(|r| r.count).sum();
        assert_eq!(total, 200, "the values past ten fold into Other");
    }

    #[test]
    fn a_cardinality_summary_never_counts_more_values_than_rows() {
        let mut p = text("id", 100, 0, 104, &[("x", 1)]);
        p.distinct_approximate = true;
        let profiles = vec![p];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 400.0);
        let mut state = ColumnExplorerState::default();
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        let r = row(&drawn, "id");
        assert_eq!(r.visual, VisualKind::Cardinality);
        assert_eq!(r.summary, "~100");
    }

    #[test]
    fn an_open_card_clamps_and_marks_approximate_distinct_counts() {
        let mut hi = text("name", 7_698, 0, 7_871, &[("Springfield", 3)]);
        hi.distinct_approximate = true;
        let exact_cat = text(
            "region",
            7_698,
            0,
            12,
            &[
                ("a", 760),
                ("b", 760),
                ("c", 760),
                ("d", 760),
                ("e", 760),
                ("f", 760),
                ("g", 760),
                ("h", 760),
                ("i", 760),
                ("j", 760),
            ],
        );
        let mut num = numeric("id", 0.0, 7_697.0);
        num.non_null = 7_698;
        num.nulls = 0;
        num.distinct = 7_698;
        if let Some(m) = num.moments.as_mut() {
            m.distinct = 7_698;
        }

        let profiles = vec![hi, exact_cat, num];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 1_800.0);
        let mut state = ColumnExplorerState::default();
        for col in ["name", "region", "id"] {
            state.open.insert(col.to_owned());
        }
        let drawn = bench.settle(&cols, &mut state, Vec::new());

        assert_eq!(row(&drawn, "name").summary, "~7.7K");
        let name_card = card(&drawn, "name");
        assert_eq!(name_card.header.distinct, "~7,698 distinct");
        let CardParts::Categorical(name_rows) = &name_card.parts else {
            panic!("name is categorical");
        };
        let other = name_rows
            .iter()
            .find(|r| matches!(r.value, CategoryValue::Other { .. }))
            .expect("name has an Other row");
        assert_eq!(other.label, "Other (~7,695 values)");

        let region_card = card(&drawn, "region");
        assert_eq!(region_card.header.distinct, "12 distinct");
        let CardParts::Categorical(region_rows) = &region_card.parts else {
            panic!("region is categorical");
        };
        let region_other = region_rows
            .iter()
            .find(|r| matches!(r.value, CategoryValue::Other { .. }))
            .expect("region has an Other row");
        assert_eq!(region_other.label, "Other (2 values)");

        let id_card = card(&drawn, "id");
        assert_eq!(id_card.header.distinct, "7,698 distinct");
    }

    #[test]
    fn a_missing_bound_or_quantile_reads_as_a_plain_dash() {
        let mut number = numeric("balance", 1.0, 9.0);
        if let Some(m) = number.moments.as_mut() {
            m.p5 = None;
        }
        let mut when = temporal("opened");
        when.max = None;
        if let Some(t) = when.temporal.as_mut() {
            t.distribution = None;
        }
        let profiles = vec![number, when];
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 1200.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("balance".to_owned());
        state.open.insert("opened".to_owned());
        let drawn = bench.settle(&cols, &mut state, Vec::new());
        let CardParts::Numeric(n) = &card(&drawn, "balance").parts else {
            panic!("numeric");
        };
        let p5 = n.stats.iter().find(|(l, _)| *l == "p5").expect("p5");
        assert_eq!(p5.1, "-");
        let r = row(&drawn, "opened");
        assert!(r.summary.ends_with("..-"), "{}", r.summary);
        let CardParts::Words(w) = &card(&drawn, "opened").parts else {
            panic!("an unbinned temporal card says its range");
        };
        assert!(w.ends_with("to -"), "{w}");
        for text in bench.texts.borrow().iter() {
            assert!(!text.text.contains('\u{2014}'), "{}", text.text);
        }
    }

    // -- The histogram's outline ---------------------------------------------

    /// That `points` repeats no point and has no point midway along a
    /// straight run, either of which the line tessellator draws as a blob.
    fn assert_clean_outline(points: &[egui::Pos2]) {
        for pair in points.windows(2) {
            assert!(pair[0] != pair[1], "a repeated point: {points:?}");
        }
        for three in points.windows(3) {
            let (a, b, c) = (three[0], three[1], three[2]);
            let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
            assert!(
                cross.abs() > f32::EPSILON,
                "{b:?} is midway along a run: {points:?}"
            );
        }
    }

    #[test]
    fn the_outline_repeats_no_point_over_empty_neighbours() {
        let plot = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(240.0, 60.0));
        let points = card::step_outline(plot, &[0, 4, 0, 0, 7, 0]);
        assert_clean_outline(&points);
        assert_eq!(points.first(), Some(&plot.left_bottom()));
        assert_eq!(points.last(), Some(&plot.right_bottom()));
    }

    #[test]
    fn the_outline_repeats_no_point_over_equal_neighbours() {
        let plot = egui::Rect::from_min_size(egui::pos2(10.3, 20.0), egui::vec2(241.7, 60.0));
        let counts = [3, 5, 5, 5, 2, 2, 9];
        let points = card::step_outline(plot, &counts);
        assert_clean_outline(&points);
        // The three bars of 5 are one flat top: its two ends and nothing
        // between. No other bar stands at their height.
        let top = card::step_bars(plot, &counts)[1].top();
        let flat: Vec<_> = points.iter().filter(|p| (p.y - top).abs() < 1e-3).collect();
        assert_eq!(flat.len(), 2, "{points:?}");
    }

    #[test]
    fn the_outline_repeats_no_point_when_the_first_or_last_bar_is_empty() {
        let plot = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 50.0));
        for counts in [&[0, 3, 4, 0][..], &[0, 0, 2], &[2, 0, 0], &[0, 0, 0], &[6]] {
            let points = card::step_outline(plot, counts);
            assert_clean_outline(&points);
            assert_eq!(points.first(), Some(&plot.left_bottom()), "{counts:?}");
            assert_eq!(points.last(), Some(&plot.right_bottom()), "{counts:?}");
        }
    }

    // -- Keyboard navigation and scroll-to-focus ----------------------------

    fn key_press(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        vec![
            egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            },
            egui::Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            },
        ]
    }

    #[test]
    fn down_and_up_arrows_move_focus_past_off_screen_rows_and_scroll_them_into_view() {
        let profiles = many(60);
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 260.0);
        let mut state = ColumnExplorerState::default();
        let first = bench.settle(&cols, &mut state, Vec::new());
        let visible_at_top = first.rows.len();
        assert!(
            visible_at_top < 15,
            "c015 must start off screen ({visible_at_top} rows fit)"
        );

        bench.ctx.memory_mut(|m| m.request_focus(first.rows[0].id));
        bench.frame(&cols, &mut state, Vec::new());

        let mut drawn = first;
        for _ in 0..15 {
            drawn = bench.frame(
                &cols,
                &mut state,
                key_press(egui::Key::ArrowDown, egui::Modifiers::NONE),
            );
        }
        assert_eq!(
            bench.ctx.memory(|m| m.focused()),
            Some(row::row_id("c015")),
            "15 down presses reach c015"
        );
        assert!(state.scroll > 0.0, "list scrolled to follow focus");
        let focused = row(&drawn, "c015");
        assert!(
            focused.rect.top() >= drawn.list_rect.top() - 0.5
                && focused.rect.bottom() <= drawn.list_rect.bottom() + 0.5,
            "c015 is fully inside the list viewport: row {:?} vs list {:?}",
            focused.rect,
            drawn.list_rect
        );
        assert!(
            drawn.rows.len() <= visible_at_top + 2,
            "off-screen rows stay virtualised: {} drawn",
            drawn.rows.len()
        );

        let opened = bench.frame(
            &cols,
            &mut state,
            key_press(egui::Key::Enter, egui::Modifiers::NONE),
        );
        assert!(state.open.contains("c015"));
        assert_eq!(
            opened.action,
            Some(ExplorerAction::SelectColumn("c015".to_owned()))
        );
        // Close c015 again before walking back to the top.
        bench.frame(
            &cols,
            &mut state,
            key_press(egui::Key::Enter, egui::Modifiers::NONE),
        );
        assert!(!state.open.contains("c015"));

        for _ in 0..15 {
            drawn = bench.frame(
                &cols,
                &mut state,
                key_press(egui::Key::ArrowUp, egui::Modifiers::NONE),
            );
        }
        assert_eq!(bench.ctx.memory(|m| m.focused()), Some(row::row_id("c000")));
        assert_eq!(state.scroll, 0.0);
        let top_row = row(&drawn, "c000");
        assert!(
            top_row.rect.top() >= drawn.list_rect.top() - 0.5
                && top_row.rect.bottom() <= drawn.list_rect.bottom() + 0.5
        );
    }

    #[test]
    fn arrows_clamp_at_the_ends_of_the_list() {
        let profiles = many(20);
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 260.0);
        let mut state = ColumnExplorerState::default();
        let first = bench.settle(&cols, &mut state, Vec::new());

        bench.ctx.memory_mut(|m| m.request_focus(first.rows[0].id));
        bench.frame(&cols, &mut state, Vec::new());
        bench.frame(
            &cols,
            &mut state,
            key_press(egui::Key::ArrowUp, egui::Modifiers::NONE),
        );
        assert_eq!(
            bench.ctx.memory(|m| m.focused()),
            Some(row::row_id("c000")),
            "ArrowUp at row 0 stays on row 0 instead of jumping to the header"
        );

        for _ in 0..25 {
            bench.frame(
                &cols,
                &mut state,
                key_press(egui::Key::ArrowDown, egui::Modifiers::NONE),
            );
        }
        assert_eq!(
            bench.ctx.memory(|m| m.focused()),
            Some(row::row_id("c019")),
            "ArrowDown past the last row clamps on the last row"
        );
    }

    #[test]
    fn arrows_step_over_an_open_card_and_scroll_the_next_row_into_view() {
        let profiles = vec![
            numeric("balance", -100.0, 500.0),
            text("region", 100, 0, 5, &[("north", 60), ("south", 40)]),
            text("note", 100, 0, 20, &[("ok", 10)]),
        ];
        let cols = columns(&profiles);
        // Short enough that an open numeric card pushes `region` off screen.
        let bench = Bench::new(348.0, 220.0);
        let mut state = ColumnExplorerState::default();
        state.open.insert("balance".to_owned());
        let first = bench.settle(&cols, &mut state, Vec::new());
        assert!(
            !first.rows.iter().any(|r| r.column == "region"),
            "region starts off screen under the open numeric card"
        );

        bench
            .ctx
            .memory_mut(|m| m.request_focus(row::row_id("balance")));
        bench.frame(&cols, &mut state, Vec::new());

        let down = bench.frame(
            &cols,
            &mut state,
            key_press(egui::Key::ArrowDown, egui::Modifiers::NONE),
        );
        assert_eq!(
            bench.ctx.memory(|m| m.focused()),
            Some(row::row_id("region")),
            "ArrowDown jumps straight to the next row, not into the card's scale buttons"
        );
        assert!(state.scroll > 0.0);
        let region = row(&down, "region");
        assert!(
            region.rect.top() >= down.list_rect.top() - 0.5
                && region.rect.bottom() <= down.list_rect.bottom() + 0.5
        );

        let up = bench.frame(
            &cols,
            &mut state,
            key_press(egui::Key::ArrowUp, egui::Modifiers::NONE),
        );
        assert_eq!(
            bench.ctx.memory(|m| m.focused()),
            Some(row::row_id("balance"))
        );
        assert_eq!(state.scroll, 0.0);
        let balance = row(&up, "balance");
        assert!(
            balance.rect.top() >= up.list_rect.top() - 0.5
                && balance.rect.bottom() <= up.list_rect.bottom() + 0.5
        );
    }

    #[test]
    fn arrows_are_ignored_when_takes_keys_is_false_or_modifiers_are_held() {
        let profiles = many(10);
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 300.0);
        let mut state = ColumnExplorerState::default();
        let first = bench.settle(&cols, &mut state, Vec::new());

        bench.ctx.memory_mut(|m| m.request_focus(first.rows[0].id));
        bench.frame(&cols, &mut state, Vec::new());

        // Modified arrow press must not move focus.
        bench.frame(
            &cols,
            &mut state,
            key_press(egui::Key::ArrowDown, egui::Modifiers::SHIFT),
        );
        assert_eq!(bench.ctx.memory(|m| m.focused()), Some(row::row_id("c000")));

        // With `takes_keys: false` (e.g. an overlay open over the window), the
        // explorer neither moves focus nor consumes the arrow key.
        let mut remaining_down = false;
        let input = ExplorerInput {
            columns: &cols,
            mode: Mode::Light,
            rebin_of: &no_rebins,
            filter: ExplorerFilter::default(),
            takes_keys: false,
            reference_joins: None,
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 400.0));
        let _ = bench.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: key_press(egui::Key::ArrowDown, egui::Modifiers::NONE),
                ..Default::default()
            },
            |ui| {
                let _ = draw_column_explorer(ui, bench.area, &input, &mut state);
                remaining_down = ui.ctx().input(|i| i.key_pressed(egui::Key::ArrowDown));
            },
        );
        assert!(
            remaining_down,
            "ArrowDown stays unconsumed for the overlay above"
        );
        assert_eq!(bench.ctx.memory(|m| m.focused()), Some(row::row_id("c000")));
    }

    #[test]
    fn wheel_scrolling_while_a_row_is_focused_is_not_pulled_back() {
        let profiles = many(40);
        let cols = columns(&profiles);
        let bench = Bench::new(348.0, 260.0);
        let mut state = ColumnExplorerState::default();
        let first = bench.settle(&cols, &mut state, Vec::new());

        // Focus the top row (0..25 pt), then wheel-scroll down by 10 pt so it
        // is partly clipped at the top edge: without the `focused_before !=
        // last_focused` guard, the next frame would snap `scroll` back to 0.
        bench.ctx.memory_mut(|m| m.request_focus(first.rows[0].id));
        bench.frame(&cols, &mut state, Vec::new());

        let over = first.list_rect.center();
        bench.frame(&cols, &mut state, vec![egui::Event::PointerMoved(over)]);
        let scrolled = bench.frame(
            &cols,
            &mut state,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -10.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            }],
        );
        assert!(
            scrolled.scroll > 0.0 && scrolled.scroll < ROW_HEIGHT,
            "wheel scroll partly clipped row 0: {}",
            scrolled.scroll
        );
        let mut settled = scrolled.clone();
        for _ in 0..5 {
            settled = bench.frame(&cols, &mut state, Vec::new());
        }
        assert_eq!(
            bench.ctx.memory(|m| m.focused()),
            Some(row::row_id("c000")),
            "the partly clipped row kept focus"
        );
        assert!(
            settled.scroll >= scrolled.scroll && settled.scroll < ROW_HEIGHT,
            "wheel scroll stayed past {} without snapping back to 0 (got {})",
            scrolled.scroll,
            settled.scroll
        );
    }

    #[test]
    fn tab_onto_a_partially_clipped_row_scrolls_it_fully_into_view() {
        let profiles = many(20);
        let cols = columns(&profiles);
        // Header + 4 full rows + 10 pt of the 5th row (`c004`).
        let bench = Bench::new(348.0, HEADER_HEIGHT + 4.0 * ROW_HEIGHT + 10.0);
        let mut state = ColumnExplorerState::default();
        let first = bench.settle(&cols, &mut state, Vec::new());
        let clipped = row(&first, "c004");
        assert!(
            clipped.rect.bottom() > first.list_rect.bottom() + 1.0,
            "c004 starts clipped at the bottom"
        );

        bench
            .ctx
            .memory_mut(|m| m.request_focus(row::row_id("c003")));
        bench.frame(&cols, &mut state, Vec::new());

        bench.frame(
            &cols,
            &mut state,
            key_press(egui::Key::Tab, egui::Modifiers::NONE),
        );
        let settled = bench.frame(&cols, &mut state, Vec::new());
        assert_eq!(bench.ctx.memory(|m| m.focused()), Some(row::row_id("c004")));
        let c004 = row(&settled, "c004");
        assert!(
            c004.rect.bottom() <= settled.list_rect.bottom() + 0.5,
            "Tab scrolled c004 fully into view: row {:?} vs list {:?}",
            c004.rect,
            settled.list_rect
        );
    }

    #[test]
    fn rows_card_headers_and_filter_bar_record_shared_column_marks() {
        use brightfield_engine::{SemanticType, ValueCheck};
        use meridian_design::semantic::ColumnKind;

        let mut city = text("city", 100, 0, 5, &[("Sydney", 40)]);
        city.semantic = SemanticType::Labelled {
            label: "geography.location.city".to_owned(),
            confidence: 0.99,
            check: ValueCheck::NoConstraint,
        };
        let lat = numeric("latitude", -35.0, -32.0);
        let lon = numeric("longitude", 150.0, 152.0);
        let struct_col = bare("payload", "STRUCT(a INT)", 100, 0, 10);
        let profiles = vec![
            numeric("balance", 0.0, 100.0),
            temporal("opened"),
            text("status", 100, 0, 3, &[("ok", 80)]),
            city,
            lat,
            lon,
            struct_col,
        ];
        let empty_facts = ColumnBandFacts::default();
        let cols = explorer_columns(&profiles, &empty_facts, None);
        let bench = Bench::new(360.0, 2400.0);
        let mut state = ColumnExplorerState::default();
        // Check closed rows first, then open cards.
        let closed_drawn = bench.settle(&cols, &mut state, Vec::new());
        let expected = [
            ("balance", Some(ColumnKind::Number), "hash"),
            ("opened", Some(ColumnKind::DateTime), "clock"),
            ("status", Some(ColumnKind::Words), "letter-case"),
            ("city", Some(ColumnKind::Place), "map-pin"),
            ("latitude", Some(ColumnKind::Place), "current-location"),
            ("longitude", Some(ColumnKind::Place), "current-location"),
            ("payload", None, "question-mark"),
        ];
        for (name, kind, glyph) in expected {
            let inks = crate::column_mark::ColumnInks::of(kind, Mode::Light);
            let r = row(&closed_drawn, name);
            assert_eq!(r.mark.kind, kind, "row {name} kind");
            assert_eq!(r.mark.glyph, glyph, "row {name} glyph");
            assert_eq!(r.mark.glyph_colour, chrome::colour(inks.bar));
            assert_eq!(r.mark.text_colour, chrome::colour(inks.text));
        }

        for col in &cols {
            state.open.insert(col.name().to_owned());
        }
        bench
            .filter
            .borrow_mut()
            .toggle_value("city", Some("Sydney".to_owned()));
        bench
            .filter
            .borrow_mut()
            .toggle_value("latitude", Some("-33.8".to_owned()));

        let drawn = bench.settle(&cols, &mut state, Vec::new());
        for (name, kind, glyph) in expected {
            let inks = crate::column_mark::ColumnInks::of(kind, Mode::Light);
            let c = card(&drawn, name);
            assert_eq!(c.header.mark.kind, kind, "card {name} kind");
            assert_eq!(c.header.mark.glyph, glyph, "card {name} glyph");
            assert_eq!(c.header.mark.glyph_colour, chrome::colour(inks.bar));
            assert_eq!(c.header.mark.text_colour, chrome::colour(inks.text));
        }

        let bar = drawn.filter_bar.as_ref().expect("filter bar");
        let chip_names: Vec<&str> = bar.column_marks.iter().map(|m| m.column.as_str()).collect();
        assert_eq!(chip_names, vec!["city", "latitude"]);
        for chip in &bar.column_marks {
            assert_eq!(chip.kind, Some(ColumnKind::Place));
            assert!(
                chip.name_rect.right() <= chip.rect.right() + 0.5,
                "chip {} name overflowed chip rect",
                chip.column
            );
            let g = chip.glyph_rect.expect("chip glyph");
            assert!((g.width() - control::ICON_XS).abs() < 0.1);
        }

        // Loading and chart-selection fallback keep column_marks empty.
        for (status, chart) in [
            (FilterProfileStatus::Loading, false),
            (FilterProfileStatus::Current, true),
        ] {
            let filter = bench.filter.borrow();
            let input = ExplorerInput {
                columns: &cols,
                mode: Mode::Light,
                rebin_of: &no_rebins,
                filter: ExplorerFilter {
                    state: Some(&filter),
                    status,
                    chart_selection: chart,
                    ..ExplorerFilter::default()
                },
                takes_keys: true,
                reference_joins: None,
            };
            let mut out = None;
            let _ = bench.ctx.run_ui(egui::RawInput::default(), |ui| {
                out = Some(draw_column_explorer(ui, bench.area, &input, &mut state));
            });
            assert!(
                out.expect("frame")
                    .filter_bar
                    .expect("filter bar")
                    .column_marks
                    .is_empty(),
                "status={status:?} chart={chart} must fall back to plain text without chips"
            );
        }

        // At MIN_WIDTH (220 pt) `"Filtered by "` plus one chip does not fit beside
        // the two buttons, so the filter bar falls back cleanly to plain text.
        let narrow = Bench::new(MIN_WIDTH, 400.0);
        for column in ["city", "latitude", "longitude", "balance"] {
            narrow
                .filter
                .borrow_mut()
                .toggle_value(column, Some("1".to_owned()));
        }
        let narrow_drawn = narrow.settle(&cols, &mut state, Vec::new());
        let narrow_bar = narrow_drawn.filter_bar.as_ref().expect("narrow filter bar");
        assert!(
            narrow_bar.column_marks.is_empty(),
            "at MIN_WIDTH the filter bar falls back to plain text without squished chips"
        );

        // At a mid-narrow width where `"Filtered by "` plus 1..3 chips fit but
        // all 4 do not, painted chips keep full icon size and stay inside their rects.
        let mid = Bench::new(340.0, 400.0);
        for column in ["city", "latitude", "longitude", "balance"] {
            mid.filter
                .borrow_mut()
                .toggle_value(column, Some("1".to_owned()));
        }
        let mid_drawn = mid.settle(&cols, &mut state, Vec::new());
        let mid_bar = mid_drawn.filter_bar.as_ref().expect("mid filter bar");
        assert!(
            !mid_bar.column_marks.is_empty() && mid_bar.column_marks.len() < 4,
            "mid-narrow width must exercise partial chip truncation, got {}",
            mid_bar.column_marks.len()
        );
        for chip in &mid_bar.column_marks {
            assert!(
                chip.name_rect.right() <= chip.rect.right() + 0.5,
                "mid chip {} name overflowed chip rect",
                chip.column
            );
            let g = chip.glyph_rect.expect("mid chip glyph");
            assert!(
                (g.width() - control::ICON_XS).abs() < 0.1,
                "mid chip {} icon squished: {}",
                chip.column,
                g.width()
            );
        }
    }
}
