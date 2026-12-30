//! The Data pane — the chart's peer — and the one Meridian table chrome.
//!
//! # Two queries over one materialisation
//!
//! A step's output is a table in DuckDB, and the chart and this grid are two
//! queries over that same materialisation: the chart projects channels, the
//! grid keeps the row shape. Both are compiled by the one emission path in
//! `brightfield-sql` (the chart through `emit_query`, the grid through
//! `emit_rows_query`, sharing one `compile_selection`), and neither ever
//! filters a materialised batch client-side — the predicate lives in the SQL
//! `WHERE`. That is why they are peers: two readings of one step, side by side
//! on the canvas, the grid being the grid pane of the canvas's own group,
//! beside the map.
//!
//! ## Which step, and whose clause it drops
//!
//! Two questions the pane has to answer before it reads anything, and reading
//! either off a literal is what made it list the whole table under a brush.
//!
//! **The step** is the presenting plot's *filtered* layer, resolved from the
//! composed spec by [`crate::pipeline::presenting_rows_mark`]. Every generated
//! tile writes its ghost first and its subset second, so depth-first mark 0 is
//! the hero's ghost — `data: { from: opened }` with no `filterBy:` — and a
//! grid reading it narrows under nothing at all. A one-mark spec resolves to
//! its only mark.
//!
//! **The clause** is the selection's whole value: this pane reads as
//! [`RowsAudience::Reader`]. Under `select: crossfilter` each consumer drops the
//! clause its OWN plot published, so the hero's subset layer keeps drawing 240
//! points under a brush on the hero — right for the mark, because a plot that
//! erased the points the hand is holding would fight the gesture, and wrong
//! here, because this pane published nothing and has nothing to drop.
//!
//! So the honest statement is the conditional one: **grid and chart cannot
//! disagree about the predicate when both ask as the same audience**, and where
//! they differ it is because they were asked two different questions. The
//! sampling clause below is the other, unconditional difference.
//!
//! ## The sampling clause is the other deliberate divergence
//!
//! The second of the two, and it applies whatever audience is asked. Above the renderer's drawable ceiling the chart draws a pushed-down
//! sample — a `hash(row) % 2^k = 0` clause the chart's query carries and this
//! grid's does not — and the chart says so in its own ink. **The grid never
//! samples.** It is the unsampled view: the place someone goes precisely
//! because they doubt the picture, and a grid that quietly agreed with a
//! sampled chart would answer the doubt with the same partial evidence that
//! caused it. So the honest statement is the narrow one above: same predicate,
//! same materialisation, and one clause the chart adds and labels.
//!
//! # The visible window is all that ever exists client-side
//!
//! The grid renders by querying the engine for the **visible window**
//! ([`brightfield_engine::Session::execute_step_rows_window`] — `LIMIT`/
//! `OFFSET` under the deterministic total order that seam imposes, wrapped
//! around the identical emitted rows SQL) and sizes its scroll range from a
//! `count(*)` over the same SQL. Scrolling a table larger
//! than memory therefore never materialises it on this side of the seam: the
//! page cache below holds the fetched window and nothing else, bounded by the
//! viewport plus [`PAGE_PAD`] rows of scroll margin. There is deliberately no
//! full-result `Vec` anywhere in this module — a grid that materialises a
//! result set to scroll it is the client-side architecture the engine seam
//! exists to reject, and at crosswalk scale it is the first thing that would
//! fall over.
//!
//! **A scroll is drawn from rows already read** (`tests/grid_fast_scroll.rs`
//! holds it over the housing Parquet). Once the screen comes within
//! three quarters of the margin of an edge of the held window, the next window
//! is read on a worker thread through a second connection
//! ([`brightfield_engine::Session::region_reader`]) and held when it lands, so
//! the rows a scroll reaches are already held. A frame reads for itself only
//! when the screen is past the held window, after a jump, and then it draws the
//! rows with their values on that frame rather than leaving them blank. The
//! read grows with how deep the window is, because the order that keeps windows
//! stable is a sort over everything before it, which is why it is kept off the
//! frame. The red outlines a debug build draws around rows during a scroll are
//! egui's check that a widget's rect kept its id, which a scrolled row trips by
//! landing where another was; a release build does not draw them.
//!
//! # A view, and a preview
//!
//! **A view** is the condition and order the grid's foot row asks
//! ([`crate::grid_foot`]). It is passed to each read
//! ([`brightfield_engine::Session::execute_step_rows_window_view`] and its
//! count) rather than held on the step, so a chart over the same step keeps
//! its rows. [`GridCache`] is keyed on the view beside the session, the
//! generation and the mark, so a page read through one view, or from another
//! file's session, is not served under this one. An
//! order is read with every column by position after it, so pages over ties
//! do not tear.
//!
//! **A preview** is what a generated step nobody has run shows, since it has
//! no table yet: the step's first page, recomputed from the data file on a
//! connection of its own ([`brightfield_engine::preview_first_page`]) off the
//! UI thread, under [`PREVIEW_LABEL`]. It does not scroll past
//! [`PREVIEW_ROWS`], and the foot row's count reads [`PREVIEW_COUNT`] where a
//! table's grid counts its rows, because a preview claims no count. A file too
//! large to preview, or a condition DuckDB refuses there, leaves an empty grid
//! that says why and offers Run. The step still reads *not run*: a preview
//! writes no run record and does not touch arc's working database.
//!
//! # Meridian cell chrome
//!
//! One table treatment, used by the DuckDB grid **and** the protocol Steps
//! sheet (whose bespoke `egui::Grid` this module retires):
//!
//! - the dense row rung, whole: every dimension comes from
//!   `control::binding(spacing::ROW_DENSE)`, so row height, padding and text
//!   size agree by construction;
//! - tabular numerals + slashed zero **declared at table scope, never
//!   globally** ([`NUMERIC_FEATURES`], from the token layer — see the note
//!   below);
//! - numeric columns right-aligned — tabular figures align digits, right
//!   alignment aligns magnitudes;
//! - alignment **never** via a monospace face. The density guideline is
//!   explicit that a mono UI font is not the way to align numbers (too wide,
//!   reads as "technical"); the retired Steps grid set its order column in
//!   `mono_font()`, and that treatment ends here.
//!
//! ## The `tnum`/`zero` wiring point
//!
//! epaint 0.35 shapes text through HarfBuzz (`harfrust`) but exposes no
//! OpenType feature list — its shaper is invoked with an empty feature slice
//! — so the declared features cannot reach glyph selection yet.
//! [`NUMERIC_FEATURES`] is the **single wiring point**: the table-scope
//! declaration, consumed from `meridian_design::typography` (`TNUM` + `ZERO`),
//! pinned by test to exactly that pair and to table scope (the global egui
//! style declares none). When epaint grows a feature API, this constant is
//! where it plugs in; until then the cell chrome still delivers the
//! rest of the density contract (dense rung, right-aligned numerics, no
//! monospace alignment) with the proportional UI face.

use std::ops::Range;

use arrow::array::{Array, StringArray};
use arrow::compute::cast;
use arrow::datatypes::DataType;

use brightfield_engine::error::EngineError;
use brightfield_engine::{RecordBatch, RowsAudience, RowsView, Session};
use brightfield_keys::BindingContext;
use brightfield_protocol::{sheet, StepRow};
use brightfield_spec::date_format::DateFormat;
use brightfield_workbench::registry::Slot;
use brightfield_workbench::{
    chrome, Activity, EmptyState, Icon, Item, ItemCtx, ItemId, ItemSpec, Subject, Verb,
};

use meridian_design::typography::{self, FontFeature};
use meridian_design::{control, radius, semantic, spacing};

use crate::app::ChartDoc;
use crate::chart_item::run_state_pill;
use crate::column_header::{
    band_content_width, column_header_frame, draw_column_band_with_role, format_value,
    ColumnBandDrawn, ColumnBandFacts, ColumnHeaderFrame, GridDensity,
};
use crate::column_mark::{kind_for_data_type, kind_for_facts, kind_for_storage};
use crate::design::Mode;
use crate::grid_foot::{foot_band, FootBandInput, FOOT_BAND_HEIGHT};
use crate::grid_shading::{
    cell_ink_for_kind, derive_column_roles, invalid_cell_wash, resolve_column_wash_for_row,
    sentinel_pill_fill, CellValidatorCache,
};
pub use crate::grid_shading::{
    is_known_sentinel, resolve_cell_ink, resolve_column_wash, resolve_header_bar, CellShadingDrawn,
    ColumnRoleWash, ColumnRoles, ColumnShadingDrawn,
};
use crate::pipeline::LiveDashboard;
use crate::representation::{format_cell, Representation};
pub use meridian_design::semantic::ColumnKind;

// ---------------------------------------------------------------------------
// Cell chrome — the table-scope typography and geometry.
// ---------------------------------------------------------------------------

/// The OpenType features every numeric cell in a Meridian table declares —
/// tabular numerals plus slashed zero, straight from the token layer, **at
/// table scope only** (the global style declares no features; prose keeps
/// proportional figures). See the module note for what "declared" can and
/// cannot mean under epaint 0.35.
pub const NUMERIC_FEATURES: [FontFeature; 2] = [typography::TNUM, typography::ZERO];

/// The one cell face: the proportional UI sans at the UI base size. Never a
/// monospace face — column alignment comes from right alignment and the
/// tabular-figure declaration, not from a fixed-advance font.
#[must_use]
pub fn cell_font() -> egui::FontId {
    egui::FontId::new(typography::UI_SIZE, egui::FontFamily::Proportional)
}

/// One column of a Meridian table: its header text and whether its cells are
/// numeric (right-aligned, tabular-figure scope).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridColumn {
    /// The header label.
    pub name: String,
    /// Whether cells right-align and sit in the tabular-numeral scope.
    pub numeric: bool,
    /// What the header names after the name (`revenue · £`): the currency symbol or `%` of a
    /// column shown as its label implies. `None` for a column shown as it is stored.
    pub unit: Option<String>,
    /// The DuckDB-spelled storage type of the batch's column (`BIGINT`, `DOUBLE`, `VARCHAR`, …)
    /// when read from Arrow batches, or `None` for synthetic row sources or unmapped types.
    pub storage: Option<String>,
}

impl GridColumn {
    /// The header text: the name, and ` · ` and the unit where there is one.
    #[must_use]
    pub fn header_text(&self) -> String {
        crate::one_step::header_name(&self.name, self.unit.as_deref())
    }

    /// The header text over the column's cells as they are drawn: the name
    /// alone while the grid shows stored values, since the unit names how the
    /// formatted values read (`rate · %` over a stored `0.45` would read as
    /// under half a percent), and [`GridColumn::header_text`] otherwise.
    #[must_use]
    pub fn header_text_shown(&self, stored: bool) -> String {
        if stored {
            self.name.clone()
        } else {
            self.header_text()
        }
    }
}

fn stored_id() -> egui::Id {
    egui::Id::new("grid-show-stored-values")
}

/// Whether the grid shows each cell's stored value in place of the text its
/// column's type formats it as. One choice for the window, shared by every
/// grid, held for the session and never saved, as the Columns tab's example
/// values are.
#[must_use]
pub fn showing_stored(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(stored_id()).unwrap_or(false))
}

/// Set whether the grid shows stored values in place of formatted ones.
pub fn set_showing_stored(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(stored_id(), on));
}

/// How each column of a table is shown, by column name: what [`fetch_page_shown`] prints the
/// cells of a labelled column by. A column with no entry is shown as it is stored.
pub type Shown = std::collections::BTreeMap<String, Representation>;

/// Which ink a cell's text takes, resolved against the mode's semantic set at
/// draw time — neutral primary/secondary for untyped or supporting columns,
/// storage-type inks (`Numeric`, `Text`, `Temporal`) from `ColumnShading`,
/// amber pill styling (`Sentinel`) for literal missing-value tokens, and
/// muted (italic for SQL `NULL`) for absence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellInk {
    /// Neutral data ink (fallback for `Other` storage types and synthetic tables).
    Primary,
    /// Supporting detail beside it.
    Secondary,
    /// Absence or metadata — a SQL `NULL` (rendered italic) or a not-yet state.
    Muted,
    /// Numeric storage column value (`column_shading.numeric_ink`).
    Numeric,
    /// Text or categorical storage column value (`column_shading.text_ink`).
    Text,
    /// Temporal storage column value (`column_shading.temporal_ink`).
    Temporal,
    /// Place column value (`column_shading.place_ink`).
    Place,
    /// Known literal sentinel token (`\N`, `NA`, `N/A`, `NULL`, `null`,
    /// `None`, `NaN`), rendered in `sentinel_ink` over a `sentinel_fill` pill.
    Sentinel,
}

/// One cell's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellText {
    /// The text the cell shows.
    pub text: String,
    /// Its ink.
    pub ink: CellInk,
    /// The value written out in full, where [`CellText::text`] rounds it: a
    /// double the grid shows at two places. `None` where the text is already
    /// the whole value.
    pub exact: Option<String>,
    /// Whether this cell fails its column's FineType semantic constraint and
    /// should wear `column_shading.invalid_wash`.
    pub invalid: bool,
}

impl CellText {
    /// Data ink.
    #[must_use]
    pub fn primary(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ink: CellInk::Primary,
            exact: None,
            invalid: false,
        }
    }

    /// Supporting ink.
    #[must_use]
    pub fn secondary(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ink: CellInk::Secondary,
            exact: None,
            invalid: false,
        }
    }

    /// Absence ink.
    #[must_use]
    pub fn muted(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ink: CellInk::Muted,
            exact: None,
            invalid: false,
        }
    }

    /// Numeric storage-type ink.
    #[must_use]
    pub fn numeric(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ink: CellInk::Numeric,
            exact: None,
            invalid: false,
        }
    }

    /// Text / categorical storage-type ink.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ink: CellInk::Text,
            exact: None,
            invalid: false,
        }
    }

    /// Temporal storage-type ink.
    #[must_use]
    pub fn temporal(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ink: CellInk::Temporal,
            exact: None,
            invalid: false,
        }
    }

    /// Place column kind ink.
    #[must_use]
    pub fn place(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ink: CellInk::Place,
            exact: None,
            invalid: false,
        }
    }

    /// Literal sentinel token ink and pill treatment.
    #[must_use]
    pub fn sentinel(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ink: CellInk::Sentinel,
            exact: None,
            invalid: false,
        }
    }

    /// Mark whether this cell fails its semantic type constraint.
    #[must_use]
    pub const fn with_invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// The value in full: [`CellText::exact`] where the shown text rounds
    /// it, and the shown text where it does not.
    #[must_use]
    pub fn full(&self) -> &str {
        self.exact.as_deref().unwrap_or(&self.text)
    }

    /// The text the grid draws: the stored value, [`CellText::full`], while
    /// the grid shows stored values, and the formatted text otherwise.
    #[must_use]
    pub fn drawn(&self, stored: bool) -> &str {
        if stored {
            self.full()
        } else {
            &self.text
        }
    }
}

// ---------------------------------------------------------------------------
// The row source seam — what a table renders over.
// ---------------------------------------------------------------------------

/// Inputs that affect [`ColumnWidths::Natural`] text measurement for a held
/// window: stored-values mode, display scale, horizontal cell padding, and the
/// active font stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NaturalWidthKey {
    stored: bool,
    pixels_per_point_bits: u32,
    pad_x_bits: u32,
    font_fingerprint: u64,
}

impl NaturalWidthKey {
    fn of(ui: &egui::Ui, stored: bool, pad_x: f32) -> Self {
        let font = cell_font();
        let font_fingerprint = ui.fonts(|fonts| {
            let defs = fonts.definitions();
            let mut hash = 0xcbf2_9ce4_8422_2325_u64;
            let mix = |h: &mut u64, bytes: &[u8]| {
                for &b in bytes {
                    *h ^= u64::from(b);
                    *h = h.wrapping_mul(0x0100_0000_01b3);
                }
            };
            mix(&mut hash, &font.size.to_bits().to_le_bytes());
            if let Some(names) = defs.families.get(&font.family) {
                for name in names {
                    mix(&mut hash, name.as_bytes());
                    mix(&mut hash, &[0]);
                    if let Some(data) = defs.font_data.get(name) {
                        mix(&mut hash, &(data.font.len() as u64).to_le_bytes());
                        mix(&mut hash, &data.tweak.scale.to_bits().to_le_bytes());
                    }
                }
            }
            hash
        });
        Self {
            stored,
            pixels_per_point_bits: ui.ctx().pixels_per_point().to_bits(),
            pad_x_bits: pad_x.to_bits(),
            font_fingerprint,
        }
    }
}

/// A windowed row supplier for [`show_table`]: the engine-backed grid and the
/// in-memory Steps sheet both speak this, so there is exactly one table
/// treatment in the shell.
pub trait RowSource {
    /// Load whatever `visible` needs before cells draw. The engine source
    /// fetches a window from DuckDB here; an in-memory source does nothing.
    fn prepare(&mut self, visible: Range<u64>);
    /// Total rows — the scroll range, not what is held client-side.
    fn total_rows(&self) -> u64;
    /// The columns.
    fn columns(&self) -> &[GridColumn];
    /// The cell at (`row`, `col`), or `None` when the row is outside the
    /// currently held window (the frame after a jump paints it blank once;
    /// [`RowSource::prepare`] has already been asked for the window).
    fn cell_text(&self, row: u64, col: usize) -> Option<CellText>;
    /// The row wearing the selection wash, if any.
    fn selected_row(&self) -> Option<u64> {
        None
    }
    /// The marks the row carries, for a source that knows them.
    fn marks(&self, _row: u64) -> crate::row_marks::Marks {
        crate::row_marks::Marks::default()
    }
    /// Borrow the cell at (`row`, `col`) without cloning, when the source holds
    /// its cells in memory. Defaults to `None`, in which case callers fall back
    /// to [`RowSource::cell_text`].
    fn cell_ref(&self, _row: u64, _col: usize) -> Option<&CellText> {
        None
    }
    /// Cached natural content widths (the wider of each column's header and its
    /// widest held value, plus padding either side, clamped to
    /// `[min_column_width(), NATURAL_MAX_COLUMN_WIDTH]`) for the currently held
    /// window under `key`. Returns `None` when this source does not cache
    /// widths or the cache is cold.
    fn cached_natural_widths(&self, _key: NaturalWidthKey) -> Option<&[f32]> {
        None
    }
    /// Store natural content widths computed for the currently held window
    /// under `key`. Sources without a cache ignore this.
    fn cache_natural_widths(&mut self, _key: NaturalWidthKey, _widths: Vec<f32>) {}
    /// The rows this source can answer [`RowSource::cell_text`] for without
    /// going back to its store — the window [`ColumnWidths::Natural`] measures
    /// a column's values over.
    ///
    /// It contains the visible range, because the engine source fetches
    /// [`PAGE_PAD`] rows of margin around that range, and it is bounded by the
    /// same thing: the viewport plus that margin. The default is the whole
    /// source, which is what an in-memory one holds anyway.
    fn held_rows(&self) -> Range<u64> {
        0..self.total_rows()
    }
}

/// How a table decides how wide each of its columns is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnWidths {
    /// One declared width per column, resizable by the pointer from there —
    /// the Steps sheet's treatment, where the columns are a fixed vocabulary
    /// rather than a table's own.
    Declared,
    /// Each column as wide as its content: the wider of its header and its
    /// widest value among the rows [`RowSource::held_rows`] reports, plus the
    /// cell padding, held between [`min_column_width`] and
    /// [`NATURAL_MAX_COLUMN_WIDTH`]. A reader can still drag any column edge
    /// wider up to [`MAX_COLUMN_WIDTH`].
    ///
    /// Capping auto-sized columns at [`NATURAL_MAX_COLUMN_WIDTH`] keeps a
    /// single long text column from consuming a widened pane instead of
    /// revealing adjacent columns, while shorter columns stay wide enough for
    /// their held values (`a_columns_width_covers_its_widest_value_not_just_its_header`).
    /// What does not fit across is reached by scrolling sideways rather than
    /// by squeezing the columns until they stop reading.
    Natural,
}

/// What a table draws for a header row.
///
/// Two shapes, and which one a table gets is the caller's to say. The Steps
/// sheet has a fixed vocabulary of columns and no profile behind them, so it
/// asks for [`HeaderStyle::Plain`] and gets the header this module drew before
/// the band existed;
/// the grid pane of a data file has the whole column profile and asks for the
/// band.
#[derive(Clone, Copy, Debug)]
pub enum HeaderStyle<'a> {
    /// The column's name in muted ink, one dense row tall.
    Plain,
    /// The column header band — see [`crate::column_header`] — at a density,
    /// over the facts of the table's own columns.
    Band {
        /// How much of each column's profile the band has room to state.
        density: GridDensity,
        /// The profile of each column, looked up by the name the table spells.
        facts: &'a ColumnBandFacts,
    },
}

impl HeaderStyle<'_> {
    /// The band's style, or `None` for the plain header.
    fn frame(&self, mode: Mode) -> Option<ColumnHeaderFrame> {
        match self {
            Self::Plain => None,
            Self::Band { density, .. } => Some(column_header_frame(*density, mode)),
        }
    }

    /// The facts of the table's columns, or `None` for the plain header.
    const fn facts(&self) -> Option<&ColumnBandFacts> {
        match self {
            Self::Plain => None,
            Self::Band { facts, .. } => Some(facts),
        }
    }
}

/// A column's floor in logical points under [`ColumnWidths::Natural`]: the
/// cell padding either side of one icon slot, which is the room a header of
/// one character still has to reserve. Derived from the dense rung's binding,
/// like the rest of this module's geometry.
#[must_use]
pub fn min_column_width() -> f32 {
    let b = control::binding(spacing::ROW_DENSE);
    2.0f32.mul_add(b.pad_x, b.icon)
}

/// The height the table gives one data row, in logical points: the dense
/// rung's binding, which is what [`show_table`] hands `egui_table` per row.
///
/// Public for the reason [`chrome::header_band_height`] is: a rail that opens
/// tall enough for a number of rows has to know what a row costs, and a copy of
/// the rung at that call site is how the two answers drift apart.
#[must_use]
pub fn row_height() -> f32 {
    control::binding(spacing::ROW_DENSE).row
}

/// Maximum auto-sized column width in logical points under
/// [`ColumnWidths::Natural`]. Keeps one long free-text column (such as an
/// airport or model name) from absorbing an entire widened pane instead of
/// exposing adjacent columns, while staying wide enough for normal labels and
/// header range rows. A reader can still drag any column wider up to
/// [`MAX_COLUMN_WIDTH`].
pub const NATURAL_MAX_COLUMN_WIDTH: f32 = 240.0;

/// Maximum column width in logical points, including manual drag-resizing and
/// [`ColumnWidths::Declared`] tables.
pub const MAX_COLUMN_WIDTH: f32 = 480.0;

/// What one frame of [`show_table`] laid out, for a caller that has to say how
/// much of the table is on screen.
///
/// Recorded from the cells the table drew rather than derived from the widths
/// handed to it: whether a column fits is a fact about the frame, and a
/// caller that recomputed it from the declared widths would be reporting its
/// own arithmetic back to itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableDrawn {
    /// One entry per column the table drew, in column order: the column's
    /// index, its header cell's rect, and the clip that cell was drawn under.
    /// A column scrolled halfway off has a clip narrower than its rect; one
    /// scrolled off entirely is not here at all. See `widest_per_column` in
    /// this module for which of a cell's several offers is the one kept.
    pub header_cells: Vec<(usize, egui::Rect, egui::Rect)>,
    /// The table's own column count — how many there are to fit.
    pub columns: usize,
    /// The table's own row count, as [`RowSource::total_rows`] reported it to
    /// the widget — the number of rows the query behind this pane selected,
    /// not the number that fit on screen. Read rather than counted off the
    /// drawn cells for the reason the count exists at all: the table is
    /// virtualised, so the cells are the window and this is the answer. For a
    /// typed filter's preview it is the count of the rows the condition keeps,
    /// though the table holds and scrolls through their first page.
    pub rows: u64,
    /// The height the table told the widget its header row is, in logical
    /// points — the dense rung for the plain header, and the band's summed
    /// extent for the band. Read rather than restated: this is the number
    /// `egui_table` was handed, not the one a style function computed.
    pub header_height: f32,
    /// One entry per column the band drew, in column order — empty for a table
    /// drawn under [`HeaderStyle::Plain`]. Reduced per column by
    /// `widest_band_per_column` in this module, for the reason
    /// `widest_per_column` reduces the header cells.
    pub band: Vec<ColumnBandDrawn>,
    /// One entry per data row the table laid out this frame, in row order: the
    /// row's index, its rect and the clip it was drawn under. The table is
    /// virtualised, so these are the rows in and around the viewport, not the
    /// result set — [`Self::rows`] is that. Reduced per row by
    /// `most_visible_per_row` in this module, because a row is offered once per
    /// scrolling region as a header cell is.
    pub row_cells: Vec<(u64, egui::Rect, egui::Rect)>,
    /// What each data row the table laid out this frame was drawn standing
    /// on, by the row's index — see [`RowGround`]. Written where the ground is
    /// painted, so it is what the frame drew rather than what a caller asked
    /// for.
    pub row_grounds: std::collections::BTreeMap<u64, RowGround>,
    /// The marks drawn at each marked row's leading edge, by the row's index.
    pub row_marks: std::collections::BTreeMap<u64, crate::row_marks::Marks>,
    /// The cell cursor's marks as this frame drew them, or `None` for a table
    /// drawn with no cursor — see [`CursorDrawn`].
    pub cursor: Option<CursorDrawn>,
    /// One named control per cell a press can put the cursor on, named by the
    /// value the cell drew — for the window's list of the controls it drew.
    /// Empty for a table drawn without a cursor.
    pub controls: Vec<brightfield_workbench::chrome::NamedControl>,
    /// The cell a press landed on this frame, for a table drawn with a cursor
    /// to answer. `None` on a frame with no press on a cell, and for a table
    /// drawn without one.
    pub pressed: Option<GridCursor>,
    /// The cell a double-click landed on this frame, when one occurred.
    pub double_clicked: Option<GridCursor>,
    /// Per-column shading drawn this frame (storage family, active role,
    /// effective wash and top header bar), deduplicated in column order.
    pub column_shading: Vec<ColumnShadingDrawn>,
    /// Per-cell shading drawn this frame for visible viewport cells.
    pub cell_shading: Vec<CellShadingDrawn>,
}

impl TableDrawn {
    /// The shading record drawn for column `name`, if any.
    #[must_use]
    pub fn column_shading_named(&self, name: &str) -> Option<&ColumnShadingDrawn> {
        self.column_shading.iter().find(|s| s.name == name)
    }

    /// The shading record drawn for the cell at `(row, col)`, if visible this frame.
    #[must_use]
    pub fn cell_shading_at(&self, row: u64, col: usize) -> Option<&CellShadingDrawn> {
        self.cell_shading
            .iter()
            .find(|s| s.row == row && s.col == col)
    }

    /// Whether a header cell `(rect, clip)` shows enough of its column inside
    /// `clip` to count as visible on screen rather than as a heavily clipped
    /// stub or bare padding sliver at the viewport edge.
    ///
    /// A column drawn wholly inside `clip` (within [`CLIP_SLACK`]) counts, and
    /// a partially clipped column counts once at least half of its width and
    /// at least [`min_column_width`] are visible
    /// (`on_screen_counts_partially_clipped_columns_and_ignores_bare_slivers`).
    #[must_use]
    pub fn header_cell_visible(rect: egui::Rect, clip: egui::Rect) -> bool {
        let shown = clip.intersect(rect);
        if shown.height() <= CLIP_SLACK || shown.width() <= CLIP_SLACK {
            return false;
        }
        clip.contains_rect(rect.shrink(CLIP_SLACK))
            || (shown.width() >= min_column_width() && shown.width() * 2.0 >= rect.width())
    }

    /// How many columns are visible on screen: columns whose header cell drew
    /// whole inside its clip or exposes at least half of its width and at least
    /// [`min_column_width`]
    /// (`on_screen_counts_partially_clipped_columns_and_ignores_bare_slivers`).
    /// When the viewport is too narrow to show half of any column yet still
    /// paints part of a column, returns `1` rather than reporting zero visible
    /// columns.
    #[must_use]
    pub fn on_screen(&self) -> usize {
        let count = self
            .header_cells
            .iter()
            .filter(|(_, rect, clip)| Self::header_cell_visible(*rect, *clip))
            .count();
        if count > 0 {
            return count;
        }
        let any_drawn = self.header_cells.iter().any(|(_, rect, clip)| {
            let shown = clip.intersect(*rect);
            shown.width() > CLIP_SLACK && shown.height() > CLIP_SLACK
        });
        usize::from(any_drawn)
    }

    /// How many data rows drew **whole** inside `within`: the row's rect
    /// entirely inside both the clip the table drew it under and `within`.
    ///
    /// `within` is the caller's, because what counts as seen is a fact about
    /// the window around the table — a layer floated over the table's foot
    /// hides rows the table's own clip still admits.
    #[must_use]
    pub fn rows_whole_within(&self, within: egui::Rect) -> usize {
        self.row_cells
            .iter()
            .filter(|(_, rect, clip)| {
                let seen = rect.shrink(CLIP_SLACK);
                clip.contains_rect(seen) && within.contains_rect(seen)
            })
            .count()
    }

    /// The band cell the table drew for column `col`, if it drew one.
    #[must_use]
    pub fn band_cell(&self, col: usize) -> Option<&ColumnBandDrawn> {
        self.band.iter().find(|cell| cell.column == col)
    }

    /// The band cell the table drew for the column named `name`.
    #[must_use]
    pub fn band_named(&self, name: &str) -> Option<&ColumnBandDrawn> {
        self.band.iter().find(|cell| cell.name == name)
    }

    /// Whether some column of the table is off screen, so the header notes how
    /// many of the table's columns are currently visible.
    #[must_use]
    pub fn some_column_is_off_screen(&self) -> bool {
        self.on_screen() < self.columns
    }
}

/// Where the grid's cursor is: one cell of the table, so a row and a column at
/// once.
///
/// Held on the document rather than in the grid — see
/// [`ChartDoc::grid_cursor`](crate::app::ChartDoc::grid_cursor) — because
/// what reads the cursor's column and value is another pane. It is not the
/// selection: a selected row is one the analyst chose, and the cursor is
/// where they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridCursor {
    /// The row's index in the table, from 0.
    pub row: u64,
    /// The column's index in the table, from 0.
    pub col: usize,
}

/// One cell's move of the cursor, as the grid's keys ask for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStep {
    /// To the cell below.
    Down,
    /// To the cell above.
    Up,
    /// To the cell on the left.
    Left,
    /// To the cell on the right.
    Right,
}

impl CursorStep {
    /// The step a verb of the registry's Grid context asks for, or `None` for
    /// a verb that is not one of the cursor's.
    #[must_use]
    pub fn of_verb(longname: &str) -> Option<Self> {
        Some(match longname {
            "move-cursor-down" => Self::Down,
            "move-cursor-up" => Self::Up,
            "move-cursor-left" => Self::Left,
            "move-cursor-right" => Self::Right,
            _ => return None,
        })
    }
}

impl GridCursor {
    /// The cursor one cell along `step` in a table of `rows` rows and
    /// `columns` columns, or `None` where that cell is past the table's edge —
    /// a move off the table leaves the cursor where it was.
    #[must_use]
    pub fn moved(self, step: CursorStep, rows: u64, columns: usize) -> Option<Self> {
        let to = match step {
            CursorStep::Down => Self {
                row: self.row.checked_add(1)?,
                ..self
            },
            CursorStep::Up => Self {
                row: self.row.checked_sub(1)?,
                ..self
            },
            CursorStep::Left => Self {
                col: self.col.checked_sub(1)?,
                ..self
            },
            CursorStep::Right => Self {
                col: self.col.checked_add(1)?,
                ..self
            },
        };
        (to.row < rows && to.col < columns).then_some(to)
    }
}

/// The cell cursor a table is drawn with: where it is, and whether this draw
/// scrolls the table so its cell is drawn.
///
/// Handed to [`show_table_sized`] by the grid, and not by the Steps sheet,
/// whose cursor is its selected row. A table drawn without one draws no
/// cursor's marks and answers no press on a cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TableCursor {
    /// Where the cursor is, or `None` before a press has put it on a cell.
    pub at: Option<GridCursor>,
    /// Whether this draw scrolls the table just far enough that the cursor's
    /// cell is drawn — set by a key's move, and by nothing else, so a reader
    /// scrolling with the wheel is not pulled back to the cursor.
    pub reveal: bool,
}

/// What a data row of the table was drawn standing on, under its cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowGround {
    /// The selection wash, for the row the source reports selected. It is
    /// kept on the cursor's row; the cursor's ring is drawn over it.
    Selection,
    /// The cursor's row: the row hover ground at [`CURSOR_GROUND_OPACITY`].
    Cursor,
    /// The row under the pointer: the row hover ground, whole.
    Hover,
    /// The zebra stripe of an odd row.
    Stripe,
    /// Nothing painted: an even row with no other claim on it.
    Plain,
}

/// The cell cursor's marks as one frame of a table drew them.
///
/// Each mark is recorded where it is painted, with the stroke or fill it was
/// painted in, so a criterion reads what the frame drew rather than what the
/// cursor asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct CursorDrawn {
    /// The cell the cursor is on.
    pub at: GridCursor,
    /// The name of the cursor's column, or `None` where the table has no
    /// column at that index.
    pub column: Option<String>,
    /// The cursor cell's value in full ([`CellText::full`]), not rounded as
    /// the cell shows it, or `None` where the cell is outside the rows the
    /// source holds. The status band writes it out, which is where a value
    /// the cell rounds can still be read whole.
    pub value: Option<String>,
    /// The cursor cell's rect and the stroke its ring was drawn in, or `None`
    /// where the cell was not among the cells drawn this frame.
    pub ring: Option<(egui::Rect, egui::Stroke)>,
    /// The clip rect `egui_table` gave the cursor's cell, or `None` when not drawn.
    pub ring_clip: Option<egui::Rect>,
    /// The strip along the foot of the cursor column's header and the fill it
    /// was drawn in, or `None` where that header was not drawn.
    pub header_foot: Option<(egui::Rect, egui::Color32)>,
    /// The rows, other than the cursor's own, whose cell in the cursor's column
    /// took the ground — the column's half of the cross.
    pub column_ground: Vec<u64>,
    /// The ground the cursor's row and column were drawn on.
    pub ground: egui::Color32,
}

/// The width of the ring around the cursor's cell, in logical points.
pub const CURSOR_RING_WIDTH: f32 = 1.5;

/// The height of the focus ink along the foot of the cursor column's header,
/// in logical points.
pub const CURSOR_FOOT_HEIGHT: f32 = 2.0;

/// The opacity the row hover ground is drawn at under the cursor's row and
/// down its column, so the cursor's cross reads quieter than the row under the
/// pointer.
pub const CURSOR_GROUND_OPACITY: f32 = 0.7;

/// The ground the cursor's row and column stand on, in `mode`.
fn cursor_ground(mode: Mode) -> egui::Color32 {
    let sem = semantic(mode.is_dark());
    chrome::colour(sem.rows.hover_background).gamma_multiply(CURSOR_GROUND_OPACITY)
}

/// The focus ink, in `mode` — the cursor's ring and its header's foot.
fn focus_ink(mode: Mode) -> egui::Color32 {
    chrome::colour(semantic(mode.is_dark()).borders.focus)
}

/// How far inside its clip a header cell may fall and still count as whole,
/// in logical points. The scroll area's own rounding, not a tolerance for a
/// column that is really cut off: a half-point is a hairline and a clipped
/// column is short by whole points.
pub const CLIP_SLACK: f32 = 0.5;

/// Render `source` as the one Meridian table: `egui_table` (sticky header,
/// virtualised rows) under the dense-rung cell chrome.
///
/// Reports what it laid out — see [`TableDrawn`] — so the caller that has to
/// say *"five of nine columns"* answers from the cells the table drew rather
/// than from the widths it was handed.
pub fn show_table(
    ui: &mut egui::Ui,
    salt: &str,
    mode: Mode,
    source: &mut dyn RowSource,
    widths: ColumnWidths,
    header: HeaderStyle<'_>,
) -> TableDrawn {
    show_table_sized(
        ui,
        salt,
        mode,
        source,
        TableOptions {
            widths,
            header,
            set: &SetWidths::new(),
            cursor: None,
            column_roles: None,
        },
    )
}

/// The widths a reader has dragged columns to, by column name — what a column
/// is drawn at in place of its natural width. See [`DataGridItem`].
pub type SetWidths = std::collections::BTreeMap<String, f32>;

/// Column-width, header-style, reader-width, cell-cursor, and role-wash options
/// for [`show_table_sized`].
pub struct TableOptions<'a> {
    /// How column widths are chosen (`Declared` or `Natural`).
    pub widths: ColumnWidths,
    /// Plain single-row header or column statistics band.
    pub header: HeaderStyle<'a>,
    /// Reader-dragged column widths by column name.
    pub set: &'a SetWidths,
    /// Optional cell cursor state; `None` draws a non-pointable table.
    pub cursor: Option<TableCursor>,
    /// Optional per-column active role washes (`Source`, `Filtered`, `Preview`),
    /// overriding resting storage-type shading.
    pub column_roles: Option<&'a ColumnRoles>,
}

/// [`show_table`], with the widths a reader has set standing in for the natural
/// width of the columns they name. [`ColumnWidths::Natural`] reads
/// [`TableOptions::set`]; a declared table ignores it and is resized by
/// `egui_table`'s own handle.
///
/// And with the cell cursor [`TableOptions::cursor`], where the caller has one:
/// its cell ringed, its row and column on a quiet ground, its column's header
/// with the focus ink along its foot, and a press on a cell reported back as
/// [`TableDrawn::pressed`]. Passed `None`, the table is drawn as the Steps
/// sheet draws it.
pub fn show_table_sized(
    ui: &mut egui::Ui,
    salt: &str,
    mode: Mode,
    source: &mut dyn RowSource,
    options: TableOptions<'_>,
) -> TableDrawn {
    show_table_inner(ui, salt, mode, source, options, None)
}

fn show_table_inner(
    ui: &mut egui::Ui,
    salt: &str,
    mode: Mode,
    source: &mut dyn RowSource,
    options: TableOptions<'_>,
    validators: Option<&CellValidatorCache>,
) -> TableDrawn {
    let TableOptions {
        widths,
        header,
        set,
        cursor,
        column_roles,
    } = options;
    let binding = control::binding(spacing::ROW_DENSE);
    let stored = showing_stored(ui.ctx());
    let frame = header.frame(mode).map(|mut frame| {
        frame.stored = stored;
        frame
    });
    // The one place the widget is told how tall its header is. The dense rung
    // for the plain header; the band's own summed extent otherwise.
    let header_height = frame
        .as_ref()
        .map_or(binding.row, ColumnHeaderFrame::extent);
    let num_rows = source.total_rows();
    let num_columns = source.columns().len();
    if num_columns == 0 {
        // Nothing fetched yet, or a schema-less result — there is no table to
        // draw. The engine source reports its state through the pane around
        // this call; an empty reserve here would be a table-shaped lie. The
        // row count still goes back: what the source reported is the source's
        // answer whether or not a column arrived to draw it under.
        return TableDrawn {
            rows: num_rows,
            ..TableDrawn::default()
        };
    }
    let columns: Vec<egui_table::Column> = match widths {
        ColumnWidths::Declared => (0..num_columns)
            .map(|_| {
                egui_table::Column::new(120.0)
                    .range(egui::Rangef::new(min_column_width(), MAX_COLUMN_WIDTH))
                    .resizable(true)
            })
            .collect(),
        ColumnWidths::Natural => {
            natural_widths(ui, source, binding, &header, frame.as_ref(), stored)
                .into_iter()
                .zip(source.columns())
                .map(|(natural, column)| {
                    set.get(&column.name)
                        .map_or(natural, |w| w.clamp(min_column_width(), MAX_COLUMN_WIDTH))
                })
                .map(|w| {
                    // Pinned rather than seeded, and **the column-resize drag is
                    // the price**. `egui_table` stores a resizable column's width
                    // per table id and reads it back over whatever it is handed
                    // next frame, so a natural width offered as a starting point
                    // would be overwritten by the first frame's and stop tracking
                    // the content — and the content moves, because a brush
                    // re-queries the rows the width is measured over. A range of
                    // one value is what makes the drawn width the measured width on
                    // every frame, and `resizable(false)` follows from it: the
                    // widget draws no resize handle and no vertical separator
                    // between columns where one cannot be dragged. A width a
                    // person set is therefore kept by the caller rather than by
                    // the widget — `set`, above — and dragged at the header cell's
                    // trailing edge by `drag_column_edges`.
                    egui_table::Column::new(w)
                        .range(egui::Rangef::new(w, w))
                        .resizable(false)
                })
                .collect()
        }
    };
    let at = cursor.and_then(|c| c.at);
    let mut delegate = MeridianTableDelegate {
        source,
        mode,
        binding,
        stored,
        header,
        frame,
        pointable: cursor.is_some(),
        column_roles,
        validators,
        ground_shown: std::collections::BTreeMap::new(),
        drawn: TableDrawn {
            header_cells: Vec::new(),
            columns: num_columns,
            rows: num_rows,
            header_height,
            band: Vec::new(),
            row_cells: Vec::new(),
            row_grounds: std::collections::BTreeMap::new(),
            row_marks: std::collections::BTreeMap::new(),
            cursor: at.map(|at| CursorDrawn {
                at,
                column: None,
                value: None,
                ring: None,
                ring_clip: None,
                header_foot: None,
                column_ground: Vec::new(),
                ground: cursor_ground(mode),
            }),
            controls: Vec::new(),
            pressed: None,
            double_clicked: None,
            column_shading: Vec::new(),
            cell_shading: Vec::new(),
        },
    };
    let mut table = egui_table::Table::new()
        .id_salt(salt)
        .num_rows(num_rows)
        .headers([egui_table::HeaderRow::new(header_height)])
        .columns(columns);
    // Scrolled only on the frame a key moved the cursor, and only as far as
    // brings its cell into view: a table told to scroll to the cursor on every
    // frame could not be scrolled away from it with the wheel.
    if let (Some(at), true) = (at, cursor.is_some_and(|c| c.reveal)) {
        table = table
            .scroll_to_row(at.row, None)
            .scroll_to_column(at.col, None);
    }
    let _ = table.show(ui, &mut delegate);
    delegate.drawn.header_cells = widest_per_column(&delegate.drawn.header_cells);
    delegate.drawn.band = widest_band_per_column(&delegate.drawn.band);
    delegate.drawn.row_cells = most_visible_per_row(&delegate.drawn.row_cells);
    delegate.drawn.column_shading = unique_column_shading(&delegate.drawn.column_shading);
    delegate.drawn.cell_shading = unique_cell_shading(&delegate.drawn.cell_shading);
    // The cursor's column and value, read off the source rather than off the
    // cell the table drew: a cursor scrolled out of view still has an
    // address, and the source answers for the rows it holds either way.
    if let Some(drawn) = delegate.drawn.cursor.as_mut() {
        drawn.column = delegate
            .source
            .columns()
            .get(drawn.at.col)
            .map(|c| c.name.clone());
        drawn.value = delegate
            .source
            .cell_text(drawn.at.row, drawn.at.col)
            .map(|c| c.full().to_owned());
    }
    delegate.drawn
}

/// One entry per row out of the several a row is offered under, keeping the
/// one whose clip shows most of it — `widest_per_column`'s rule, turned to the
/// rows: `egui_table` hands `row_ui` a row once per scrolling region it spans
/// and once more on its invisible sizing pass.
fn most_visible_per_row(
    cells: &[(u64, egui::Rect, egui::Rect)],
) -> Vec<(u64, egui::Rect, egui::Rect)> {
    let seen = |rect: &egui::Rect, clip: &egui::Rect| {
        let shown = clip.intersect(*rect);
        shown.width().max(0.0) * shown.height().max(0.0)
    };
    let mut best: std::collections::BTreeMap<u64, (egui::Rect, egui::Rect)> =
        std::collections::BTreeMap::new();
    for (row, rect, clip) in cells {
        match best.get(row) {
            Some((held, held_clip)) if seen(held, held_clip) >= seen(rect, clip) => {}
            _ => {
                best.insert(*row, (*rect, *clip));
            }
        }
    }
    best.into_iter()
        .map(|(row, (rect, clip))| (row, rect, clip))
        .collect()
}

/// One entry per column out of the several the band is painted under, keeping
/// the one that shows most of it — `widest_per_column`'s rule, over the band's
/// own record.
///
/// A header cell is offered to the delegate once per scrolling region it falls
/// in, and once more on the invisible sizing pass the widget runs before it
/// lays anything out. A record that kept every offer would carry two or three
/// entries per column per frame, and a test counting the band's cells would
/// read duplicates as a drawing fault.
fn widest_band_per_column(cells: &[ColumnBandDrawn]) -> Vec<ColumnBandDrawn> {
    let mut best: std::collections::BTreeMap<usize, ColumnBandDrawn> =
        std::collections::BTreeMap::new();
    for cell in cells {
        let seen = cell.clip.intersect(cell.cell).width().max(0.0);
        match best.get(&cell.column) {
            Some(held) if held.clip.intersect(held.cell).width().max(0.0) >= seen => {}
            _ => {
                best.insert(cell.column, cell.clone());
            }
        }
    }
    best.into_values().collect()
}

/// One entry per column out of the several offers `egui_table` makes for
/// header cells, keeping the latest in column order.
fn unique_column_shading(entries: &[ColumnShadingDrawn]) -> Vec<ColumnShadingDrawn> {
    let mut by_col: std::collections::BTreeMap<usize, ColumnShadingDrawn> =
        std::collections::BTreeMap::new();
    for entry in entries {
        by_col.insert(entry.column, entry.clone());
    }
    by_col.into_values().collect()
}

/// One entry per visible `(row, col)` cell drawn this frame, in row-major order.
fn unique_cell_shading(entries: &[CellShadingDrawn]) -> Vec<CellShadingDrawn> {
    let mut by_cell: std::collections::BTreeMap<(u64, usize), CellShadingDrawn> =
        std::collections::BTreeMap::new();
    for entry in entries {
        by_cell.insert((entry.row, entry.col), *entry);
    }
    by_cell.into_values().collect()
}

/// One entry per column out of the several `egui_table` draws each header cell
/// under, keeping the one that shows most of it.
///
/// A table is split into scrolling regions — a fixed corner, the sticky
/// header, the body — and a column's header cell is offered to the delegate
/// once per region it falls in, under that region's own clip. A table with no
/// sticky columns has a zero-width corner, so one of those offers carries a
/// clip that shows nothing at all. Keeping the widest visible slice per column
/// is what makes the record read as *"how much of this column reaches the
/// reader"* rather than as one row per region.
fn widest_per_column(
    cells: &[(usize, egui::Rect, egui::Rect)],
) -> Vec<(usize, egui::Rect, egui::Rect)> {
    let mut best: std::collections::BTreeMap<usize, (egui::Rect, egui::Rect)> =
        std::collections::BTreeMap::new();
    for (col, rect, clip) in cells {
        let seen = clip.intersect(*rect).width().max(0.0);
        match best.get(col) {
            Some((held, held_clip)) if held_clip.intersect(*held).width().max(0.0) >= seen => {}
            _ => {
                best.insert(*col, (*rect, *clip));
            }
        }
    }
    best.into_iter()
        .map(|(col, (rect, clip))| (col, rect, clip))
        .collect()
}

/// One width per column of `source`, in column order: the wider of the header
/// and the widest held value, plus the cell padding either side, clamped.
///
/// Reuses the source's cached content widths for the currently held window when
/// the draw inputs ([`NaturalWidthKey`]) match, so steady frames drawn from
/// held rows skip per-cell measurement
/// (`natural_column_widths_are_cached_per_held_window_and_invalidated_on_changes`
/// in `tests/grid_fast_scroll.rs`). When the cache is cold (a new held window
/// landed, or a source without a cache), [`measure_content_widths`] scans each
/// column using per-glyph advance widths under one font-lock acquisition and
/// shapes headers and winning candidates with `layout_no_wrap`
/// (`measure_content_widths_matches_naive_layout_no_wrap`).
fn natural_widths(
    ui: &egui::Ui,
    source: &mut dyn RowSource,
    binding: control::Binding,
    header: &HeaderStyle<'_>,
    frame: Option<&ColumnHeaderFrame>,
    stored: bool,
) -> Vec<f32> {
    let key = NaturalWidthKey::of(ui, stored, binding.pad_x);
    let mut widths = if let Some(cached) = source.cached_natural_widths(key) {
        cached.to_vec()
    } else {
        let measured = measure_content_widths(ui, source, binding.pad_x, stored);
        source.cache_natural_widths(key, measured.clone());
        measured
    };
    // The band's own claim on the width, and the density's floor. A band cell
    // stacks more than a name, so a column narrow enough for its values can
    // still be too narrow for its header; and the floor is what stops a column
    // of one-character values drawing a rug two points across.
    if let (Some(frame), Some(facts)) = (frame, header.facts()) {
        for (column, width) in source.columns().iter().zip(widths.iter_mut()) {
            if let Some(column_facts) = facts.get(&column.name) {
                *width = width.max(band_content_width(ui.painter(), column_facts, frame));
            }
            *width = width.max(frame.floor()).min(NATURAL_MAX_COLUMN_WIDTH);
        }
    }
    widths
}

/// Whether `c` is a non-ASCII character whose unkerned single-glyph advance
/// reliably approximates its shaped width (Latin-1/Latin Extended letters and
/// common punctuation/currency symbols used in formatted cells). Complex
/// scripts, combining marks, and emoji fall back to exact shaping.
fn is_simple_non_ascii(c: char) -> bool {
    matches!(
        c,
        '\u{00A0}'..='\u{024F}'
            | '\u{2013}'..='\u{2026}'
            | '\u{20AC}'
            | '\u{20B9}'
            | '\u{2212}'
    )
}

/// Unkerned advance-width estimate for `text` at `font`, returning `None` when
/// `text` contains tabs, control characters, or complex scripts that require
/// direct HarfBuzz shaping.
fn estimate_text_width(
    fonts: &mut egui::epaint::FontsView<'_>,
    font: &egui::FontId,
    ascii_widths: &[f32; 128],
    text: &str,
) -> Option<f32> {
    if text.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
        let mut sum = 0.0_f32;
        for &b in text.as_bytes() {
            sum += ascii_widths[b as usize];
        }
        return Some(sum);
    }
    let mut max_line = 0.0_f32;
    let mut line = 0.0_f32;
    for ch in text.chars() {
        match ch {
            '\n' => {
                max_line = max_line.max(line);
                line = 0.0;
            }
            ' '..='~' => {
                line += ascii_widths[ch as usize];
            }
            c if is_simple_non_ascii(c) => {
                line += fonts.glyph_width(font, c);
            }
            _ => return None,
        }
    }
    Some(max_line.max(line))
}

/// Borrow the cell at `(row, col)` when `source` holds it in memory, falling
/// back to [`RowSource::cell_text`] otherwise.
fn cell_at(source: &dyn RowSource, row: u64, col: usize) -> Option<std::borrow::Cow<'_, CellText>> {
    if let Some(cell) = source.cell_ref(row, col) {
        Some(std::borrow::Cow::Borrowed(cell))
    } else {
        source.cell_text(row, col).map(std::borrow::Cow::Owned)
    }
}

/// Maximum number of top unkerned-estimate candidates shaped per column when
/// measuring natural widths. One candidate suffices when there is no heavy
/// negative kerning; keeping four handles columns where the highest-estimate
/// string shrinks under kerning/ligatures while keeping shaping strictly O(1)
/// per column regardless of `PAGE_PAD`.
const TOP_WIDTH_CANDIDATES: usize = 4;

/// Bounded descending list of the widest unkerned-estimate rows seen for one
/// column.
struct TopWidthCandidates {
    entries: [(f32, u64); TOP_WIDTH_CANDIDATES],
    len: usize,
}

impl TopWidthCandidates {
    const fn new() -> Self {
        Self {
            entries: [(0.0, 0); TOP_WIDTH_CANDIDATES],
            len: 0,
        }
    }

    fn as_slice(&self) -> &[(f32, u64)] {
        &self.entries[..self.len]
    }

    /// Insert `(est, row)` if it beats the smallest kept entry and does not
    /// duplicate an already kept candidate with the same estimate and text.
    fn record(&mut self, est: f32, row: u64, mut same_text: impl FnMut(u64) -> bool) {
        if self.len == TOP_WIDTH_CANDIDATES && est <= self.entries[TOP_WIDTH_CANDIDATES - 1].0 {
            return;
        }
        if self.entries[..self.len]
            .iter()
            .any(|&(existing_est, existing_row)| {
                existing_est.to_bits() == est.to_bits() && same_text(existing_row)
            })
        {
            return;
        }
        let pos = self.entries[..self.len].partition_point(|&(existing, _)| existing >= est);
        if pos >= TOP_WIDTH_CANDIDATES {
            return;
        }
        let new_len = (self.len + 1).min(TOP_WIDTH_CANDIDATES);
        if pos + 1 < new_len {
            self.entries.copy_within(pos..new_len - 1, pos + 1);
        }
        self.entries[pos] = (est, row);
        self.len = new_len;
    }
}

/// Measure each column's natural content width (the wider of its header and its
/// widest held cell value, plus `2 * pad_x`, clamped to
/// `[min_column_width(), NATURAL_MAX_COLUMN_WIDTH]`).
///
/// Acquires `ui.fonts_mut` once, precomputes printable ASCII glyph advances,
/// scans each column to track the top [`TOP_WIDTH_CANDIDATES`] rows by unkerned
/// advance, short-circuits once a column reaches the natural ceiling, and
/// shapes the header and winning candidates with `layout_no_wrap`
/// (`measure_content_widths_matches_naive_layout_no_wrap`).
fn measure_content_widths(
    ui: &egui::Ui,
    source: &dyn RowSource,
    pad_x: f32,
    stored: bool,
) -> Vec<f32> {
    let font = cell_font();
    let max_content = (NATURAL_MAX_COLUMN_WIDTH - 2.0 * pad_x).max(0.0);
    // Test ceiling early-exit inline when the unkerned estimate clears
    // `max_content` with room for kerning, avoiding repeated shaping of rows
    // hovering right below the ceiling.
    let eager_ceiling = max_content * 1.15;
    let held = source.held_rows();
    let columns = source.columns();
    let mut widths = Vec::with_capacity(columns.len());

    ui.fonts_mut(|fonts| {
        let mut ascii_widths = [0.0_f32; 128];
        for b in 0x20u8..=0x7Eu8 {
            ascii_widths[b as usize] = fonts.glyph_width(&font, b as char);
        }
        let exact_width = |fonts: &mut egui::epaint::FontsView<'_>, text: &str| -> f32 {
            fonts
                .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
                .size()
                .x
        };
        let cell_pad = |ink: CellInk| -> f32 {
            if ink == CellInk::Sentinel {
                2.0 * spacing::SPACE_2
            } else {
                0.0
            }
        };

        for (col, column) in columns.iter().enumerate() {
            let mut exact_max = exact_width(fonts, &column.header_text_shown(stored));
            if exact_max >= max_content {
                widths.push(NATURAL_MAX_COLUMN_WIDTH);
                continue;
            }
            let mut top = TopWidthCandidates::new();

            for row in held.clone() {
                let Some(cell) = cell_at(source, row, col) else {
                    continue;
                };
                let text = cell.drawn(stored);
                let pad = cell_pad(cell.ink);
                match estimate_text_width(fonts, &font, &ascii_widths, text) {
                    None => {
                        let w = exact_width(fonts, text) + pad;
                        exact_max = exact_max.max(w);
                        if exact_max >= max_content {
                            exact_max = max_content;
                            break;
                        }
                    }
                    Some(est_raw) => {
                        let est = est_raw + pad;
                        if est >= eager_ceiling {
                            let w = exact_width(fonts, text) + pad;
                            exact_max = exact_max.max(w);
                            if exact_max >= max_content {
                                exact_max = max_content;
                                break;
                            }
                        } else {
                            top.record(est, row, |existing_row| {
                                cell_at(source, existing_row, col)
                                    .is_some_and(|c| c.drawn(stored) == text)
                            });
                        }
                    }
                }
            }

            if exact_max < max_content {
                for &(est, row) in top.as_slice() {
                    if est + 1.0 <= exact_max {
                        break;
                    }
                    if let Some(cell) = cell_at(source, row, col) {
                        let w = exact_width(fonts, cell.drawn(stored)) + cell_pad(cell.ink);
                        exact_max = exact_max.max(w);
                        if exact_max >= max_content {
                            exact_max = max_content;
                            break;
                        }
                    }
                }
            }

            widths.push(
                2.0f32
                    .mul_add(pad_x, exact_max)
                    .clamp(min_column_width(), NATURAL_MAX_COLUMN_WIDTH),
            );
        }
    });

    widths
}

/// A row's marks, one under another in the leading padding of its first cell:
/// a square for selected, a flag for flagged and a star for starred, each in its
/// own place so one is told from another by where it is as well as its shape.
/// In the text's ink, since a colour in the grid means a column's kind.
fn paint_row_marks(
    painter: &egui::Painter,
    row: egui::Rect,
    pad: f32,
    marks: crate::row_marks::Marks,
    mode: Mode,
) {
    use crate::row_marks::Mark;
    let ink = chrome::colour(semantic(mode.is_dark()).text.primary);
    let step = row.height() / 3.0;
    let r = (step.min(pad) / 2.0 - 0.5).max(1.5);
    for (at, mark) in Mark::ALL.into_iter().enumerate() {
        if !marks.has(mark) {
            continue;
        }
        let centre = egui::pos2(row.left() + pad / 2.0, row.top() + step * (at as f32 + 0.5));
        match mark {
            Mark::Selected => {
                let side = r * 1.7;
                painter.rect_filled(
                    egui::Rect::from_center_size(centre, egui::vec2(side, side)),
                    0.0,
                    ink,
                );
            }
            Mark::Flagged => {
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        centre + egui::vec2(-r, -r),
                        centre + egui::vec2(r, 0.0),
                        centre + egui::vec2(-r, r),
                    ],
                    ink,
                    egui::Stroke::NONE,
                ));
            }
            Mark::Starred => {
                // Four thin rays: a five-pointed star is a blot at this size.
                let stroke = egui::Stroke::new(1.0, ink);
                for ray in [
                    egui::vec2(r, 0.0),
                    egui::vec2(0.0, r),
                    egui::vec2(r, r) * 0.7,
                    egui::vec2(r, -r) * 0.7,
                ] {
                    painter.line_segment([centre - ray, centre + ray], stroke);
                }
            }
        }
    }
}

/// The delegate `egui_table` calls back into: window prefetch, the dense row
/// rung, and the cell chrome.
struct MeridianTableDelegate<'a> {
    source: &'a mut dyn RowSource,
    mode: Mode,
    binding: control::Binding,
    /// Whether the cells draw their stored values ([`showing_stored`]), read
    /// once per table draw.
    stored: bool,
    /// Which header this table draws.
    header: HeaderStyle<'a>,
    /// The band's style, resolved once per table draw so two columns of one
    /// band cannot answer a token differently. `None` under
    /// [`HeaderStyle::Plain`].
    frame: Option<ColumnHeaderFrame>,
    /// Whether a press on a cell is taken as the cursor's — true for a table
    /// drawn with a [`TableCursor`].
    pointable: bool,
    /// Optional per-column active role washes (`Source`, `Filtered`, `Preview`).
    column_roles: Option<&'a ColumnRoles>,
    /// Optional compiled FineType cell validators for columns with `invalid > 0`.
    validators: Option<&'a CellValidatorCache>,
    /// How much of each row the offer its ground was recorded from showed —
    /// see `row_ui`.
    ground_shown: std::collections::BTreeMap<u64, f32>,
    /// What this frame laid out, filled in as the header cells draw.
    drawn: TableDrawn,
}

impl MeridianTableDelegate<'_> {
    /// The cell the cursor is on, if this table draws one.
    fn cursor_at(&self) -> Option<GridCursor> {
        self.drawn.cursor.as_ref().map(|c| c.at)
    }

    /// Lay one cell out: leading pad, vertical centre, and right alignment for
    /// numerics — magnitude alignment, per the density guideline, with no
    /// monospace anywhere near it.
    fn cell_layout(&self, ui: &mut egui::Ui, numeric: bool, add: impl FnOnce(&mut egui::Ui)) {
        let pad = self.binding.pad_x;
        if numeric {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(pad);
                add(ui);
            });
        } else {
            ui.add_space(pad);
            add(ui);
        }
    }
}

impl egui_table::TableDelegate for MeridianTableDelegate<'_> {
    fn prepare(&mut self, info: &egui_table::PrefetchInfo) {
        self.source.prepare(info.visible_rows.clone());
    }

    fn default_row_height(&self) -> f32 {
        row_height()
    }

    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        self.header_content(ui, cell);
        // The cursor column's header carries the focus ink along its foot,
        // painted after the content so the band's own fill cannot cover it.
        if self.cursor_at().map(|c| c.col) == Some(cell.col_range.start) {
            let rect = ui.max_rect();
            let foot = egui::Rect::from_min_max(
                egui::pos2(rect.left(), rect.bottom() - CURSOR_FOOT_HEIGHT),
                rect.right_bottom(),
            );
            let ink = focus_ink(self.mode);
            ui.painter().rect_filled(foot, 0.0, ink);
            if let Some(drawn) = self.drawn.cursor.as_mut() {
                drawn.header_foot = Some((foot, ink));
            }
        }
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, row_nr: u64) {
        // The full-width underlays, painted before any cell draws over them:
        // the one selection wash for the selected row, the cursor's quiet
        // ground on its row, the hover fill under the pointer, a zebra stripe
        // otherwise. The selected row keeps its wash under the cursor and
        // under the pointer, as a picked row keeps its mark; the cursor's row
        // keeps its ground under the pointer, so the row the pointer is on is
        // drawn apart from the row the cursor is on. A striped row under the
        // pointer takes the hover fill in place of its stripe.
        // The retired egui::Grid had to reserve a wash slot and fill it after
        // layout because a grid row's width is unknown until its widest cell
        // is measured; here the row rect is handed in whole.
        let rect = ui.max_rect();
        self.drawn.row_cells.push((row_nr, rect, ui.clip_rect()));
        let sem = semantic(self.mode.is_dark());
        let ground = if self.source.selected_row() == Some(row_nr) {
            chrome::selection_wash(ui, rect, self.mode);
            RowGround::Selection
        } else if self.cursor_at().map(|c| c.row) == Some(row_nr) {
            ui.painter()
                .rect_filled(rect, 0.0, cursor_ground(self.mode));
            RowGround::Cursor
        } else if ui.rect_contains_pointer(rect) {
            ui.painter()
                .rect_filled(rect, 0.0, chrome::colour(sem.rows.hover_background));
            RowGround::Hover
        } else if row_nr % 2 == 1 {
            ui.painter()
                .rect_filled(rect, 0.0, ui.visuals().faint_bg_color);
            RowGround::Stripe
        } else {
            RowGround::Plain
        };
        // Kept from the offer that shows most of the row, as `row_cells` is
        // reduced: `egui_table` offers a row once more on an invisible sizing
        // pass, where no pointer is over it, and that offer comes last.
        let shown = ui.clip_rect().intersect(rect).area().max(0.0);
        if self
            .ground_shown
            .get(&row_nr)
            .is_none_or(|was| shown >= *was)
        {
            self.ground_shown.insert(row_nr, shown);
            self.drawn.row_grounds.insert(row_nr, ground);
        }
        let marks = self.source.marks(row_nr);
        if !marks.is_empty() {
            paint_row_marks(ui.painter(), rect, self.binding.pad_x, marks, self.mode);
            self.drawn.row_marks.insert(row_nr, marks);
        }
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::CellInfo) {
        let rect = ui.max_rect();
        let here = GridCursor {
            row: cell.row_nr,
            col: cell.col_nr,
        };
        let value = self.source.cell_text(cell.row_nr, cell.col_nr);
        // A press takes a cell that drew a value, and the value is the cell's
        // name in the window's list of controls. A cell whose row the source
        // has not fetched yet draws nothing to press on, for the one frame
        // before it does.
        if let Some(name) = value
            .as_ref()
            .map(|v| v.drawn(self.stored).to_owned())
            .filter(|_| self.pointable)
            .filter(|text| !text.trim().is_empty())
        {
            let response = ui.interact(rect, ui.id().with("cell-press"), egui::Sense::click());
            if response.clicked() {
                self.drawn.pressed = Some(here);
            }
            if response.double_clicked() {
                self.drawn.double_clicked = Some(here);
            }
            self.drawn
                .controls
                .push(brightfield_workbench::chrome::NamedControl::labelled(
                    response.interact_rect,
                    name,
                ));
        }
        let at = self.cursor_at();
        let col_shading = self.source.columns().get(cell.col_nr).map(|c| {
            let facts = self.header.facts().and_then(|f| f.get(&c.name));
            let storage = c
                .storage
                .as_deref()
                .or_else(|| facts.map(|f| f.storage.as_str()))
                .map(str::to_owned);
            let kind = facts.map_or_else(|| kind_for_storage(storage.as_deref()), kind_for_facts);
            let role = self
                .column_roles
                .and_then(|r| r.get(&c.name).copied())
                .unwrap_or(ColumnRoleWash::None);
            (c.name.clone(), storage, kind, role)
        });
        let row_ground = self
            .drawn
            .row_grounds
            .get(&cell.row_nr)
            .copied()
            .unwrap_or(RowGround::Plain);
        // Resting kind wash or active Source/Filtered/Preview role wash,
        // painted over plain and striped rows (with a subtle striped tint on
        // odd rows so zebra striping stays visible) while preserving row
        // selection, hover, and cursor row highlights.
        let mut painted_wash = None;
        if let Some((_, _, kind, role)) = &col_shading {
            if matches!(row_ground, RowGround::Plain | RowGround::Stripe) {
                let striped = row_ground == RowGround::Stripe;
                if let Some(wash) = resolve_column_wash_for_row(*kind, *role, striped, self.mode) {
                    ui.painter().rect_filled(rect, 0.0, wash);
                    painted_wash = Some(wash);
                }
            }
        }
        // Per-cell FineType invalid wash overrides resting column wash while
        // keeping row selection intact.
        let mut painted_invalid = None;
        if let (Some(val), Some((col_name, col_storage, _, _))) = (&value, &col_shading) {
            let is_null = val.ink == CellInk::Muted && val.text == "NULL";
            let is_invalid = val.invalid
                || (!is_null
                    && self.validators.is_some_and(|v| {
                        v.is_invalid(col_name, col_storage.as_deref(), val.full())
                    }));
            if is_invalid && row_ground != RowGround::Selection {
                let wash = invalid_cell_wash(self.mode);
                ui.painter().rect_filled(rect, 0.0, wash);
                painted_invalid = Some(wash);
            }
        }
        // The column's half of the cross: the cursor column's cell on the quiet
        // ground, in every row but the cursor's own, which its row's ground
        // already covers, and a selected row, which keeps its wash.
        if let Some(at) = at {
            if at.col == cell.col_nr
                && at.row != cell.row_nr
                && self.source.selected_row() != Some(cell.row_nr)
            {
                let ground = cursor_ground(self.mode);
                ui.painter().rect_filled(rect, 0.0, ground);
                if let Some(drawn) = self.drawn.cursor.as_mut() {
                    drawn.column_ground.push(cell.row_nr);
                }
            }
        }
        if let Some(mut value) = value {
            // Upgrade storage-level cell ink to the column's resolved semantic
            // kind (for example Place for latitude/longitude/city or DateTime
            // for a labelled date string), leaving NULL, sentinels, and
            // secondary inks untouched.
            if let Some((_, _, Some(kind), _)) = &col_shading {
                if !matches!(
                    value.ink,
                    CellInk::Muted | CellInk::Sentinel | CellInk::Secondary
                ) {
                    value.ink = cell_ink_for_kind(Some(*kind));
                }
            }
            let (ink_colour, italic, sentinel_pill) = self.cell_content(ui, cell.col_nr, &value);
            if ui.clip_rect().intersect(rect).area() > 0.0 {
                self.drawn.cell_shading.push(CellShadingDrawn {
                    row: cell.row_nr,
                    col: cell.col_nr,
                    ink: value.ink,
                    ink_colour,
                    italic,
                    wash: painted_wash,
                    sentinel_pill,
                    invalid_wash: painted_invalid,
                });
            }
        }
        // The ring, last, so it is drawn over the cell's ground, the selection
        // wash and the value alike.
        if at == Some(here) {
            let stroke = egui::Stroke::new(CURSOR_RING_WIDTH, focus_ink(self.mode));
            ui.painter()
                .rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Inside);
            if let Some(drawn) = self.drawn.cursor.as_mut() {
                drawn.ring = Some((rect, stroke));
                drawn.ring_clip = Some(ui.clip_rect());
            }
        }
    }
}

impl MeridianTableDelegate<'_> {
    /// A header cell's content: the band, where this table has one, or the
    /// column's name.
    fn header_content(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        // The cell's own box and the clip it is drawn under, recorded before
        // the paint below: `egui_table` hands each header cell the rect the
        // column occupies and shrinks the clip to what survives the scroll, so
        // the pair is exactly "where this column is" and "how much of it the
        // reader can see".
        self.drawn
            .header_cells
            .push((cell.col_range.start, ui.max_rect(), ui.clip_rect()));
        let Some(column) = self.source.columns().get(cell.col_range.start) else {
            return;
        };
        let (name, numeric, col_storage) =
            (column.name.clone(), column.numeric, column.storage.clone());
        let text = column.header_text_shown(self.stored);
        let role = self
            .column_roles
            .and_then(|r| r.get(&name).copied())
            .unwrap_or(ColumnRoleWash::None);
        let col_facts = self.header.facts().and_then(|f| f.get(&name));
        let storage_for_kind = col_storage
            .as_deref()
            .or_else(|| col_facts.map(|f| f.storage.as_str()));
        let kind = col_facts.map_or_else(|| kind_for_storage(storage_for_kind), kind_for_facts);
        let header_wash = resolve_column_wash(kind, role, self.mode);
        let header_bar = resolve_header_bar(kind, role, self.mode);
        self.drawn.column_shading.push(ColumnShadingDrawn {
            column: cell.col_range.start,
            name: name.clone(),
            kind,
            role,
            wash: header_wash,
            header_bar,
        });
        // The band, where this table has one and the table's column is one the
        // profile knows. Painted against the cell's own box rather than laid
        // out, because `egui_table` gives a header cell a centred
        // left-to-right layout and the band is a stack of rows.
        if let (Some(frame), Some(facts)) = (self.frame.as_ref(), self.header.facts()) {
            if let Some(column_facts) = facts.get(&name) {
                let drawn = draw_column_band_with_role(
                    ui.painter(),
                    ui.max_rect(),
                    cell.col_range.start,
                    column_facts,
                    facts.tint_index(column_facts),
                    role,
                    frame,
                );
                let hover_rect = ui.max_rect().intersect(ui.clip_rect());
                if hover_rect.is_positive() {
                    let _ = ui
                        .interact(
                            hover_rect,
                            ui.id()
                                .with(("grid-header-band-hover", cell.col_range.start)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(drawn.hover_text.clone());
                }
                self.drawn.band.push(drawn);
                return;
            }
        }
        let rect = ui.max_rect();
        if let Some(wash) = header_wash {
            ui.painter().rect_filled(rect, 0.0, wash);
        }
        if let Some(bar) = header_bar {
            let top_bar = egui::Rect::from_min_size(
                rect.left_top(),
                egui::vec2(rect.width(), crate::column_header::HEADER_BAR_HEIGHT),
            );
            ui.painter().rect_filled(top_bar, 0.0, bar);
        }
        let sem = semantic(self.mode.is_dark());
        self.cell_layout(ui, numeric, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .font(cell_font())
                    .color(chrome::colour(sem.text.muted)),
            );
        });
    }

    /// A data cell's content: its value, in the ink the source gives it,
    /// drawing muted italics for SQL `NULL` and an amber pill for literal
    /// sentinel tokens. Returns `(ink_colour, italic, sentinel_pill)`.
    fn cell_content(
        &self,
        ui: &mut egui::Ui,
        col: usize,
        value: &CellText,
    ) -> (egui::Color32, bool, Option<(egui::Rect, egui::Color32)>) {
        let ink_colour = resolve_cell_ink(value.ink, self.mode);
        let italic = value.ink == CellInk::Muted && value.text == "NULL";
        let Some(column) = self.source.columns().get(col) else {
            return (ink_colour, italic, None);
        };
        let numeric = column.numeric;
        let mut sentinel_pill = None;
        if value.ink == CellInk::Sentinel {
            let pill_fill = sentinel_pill_fill(self.mode);
            let pad_x = spacing::SPACE_2 as i8;
            let pad_y = spacing::SPACE_1 as i8;
            self.cell_layout(ui, numeric, |ui| {
                let frame_resp = egui::Frame::NONE
                    .fill(pill_fill)
                    .corner_radius(radius::CHIP)
                    .inner_margin(egui::Margin::symmetric(pad_x, pad_y))
                    .show(ui, |ui| {
                        let label = egui::Label::new(
                            egui::RichText::new(value.drawn(self.stored))
                                .font(egui::FontId::monospace(typography::LABEL_SIZE))
                                .color(ink_colour),
                        );
                        ui.add(if self.pointable {
                            label.selectable(false)
                        } else {
                            label
                        });
                    });
                sentinel_pill = Some((frame_resp.response.rect, pill_fill));
            });
            return (ink_colour, false, sentinel_pill);
        }
        self.cell_layout(ui, numeric, |ui| {
            let mut rich = egui::RichText::new(value.drawn(self.stored))
                .font(cell_font())
                .color(ink_colour);
            if italic {
                rich = rich.italics();
            }
            let mut label = egui::Label::new(rich);
            // When the cell itself is a click/double-click target, keep the
            // text non-selectable so clicks on the words reach `"cell-press"`
            // instead of starting label text selection.
            if self.pointable {
                label = label.selectable(false);
            }
            if numeric {
                ui.add(label);
            } else {
                // Scope truncation to a child rect starting at the post-pad
                // cursor so the left `pad_x` inset from `cell_layout` is kept
                // and trailing `pad_x` stays clear before the next column.
                let avail = ui.available_rect_before_wrap();
                let inner = egui::Rect::from_min_max(
                    avail.min,
                    egui::pos2(
                        (avail.max.x - self.binding.pad_x).max(avail.min.x),
                        avail.max.y,
                    ),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(inner)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        ui.add(label.truncate());
                    },
                );
            }
        });
        (ink_colour, italic, None)
    }
}

// ---------------------------------------------------------------------------
// The engine-backed source — the visible-window read path.
// ---------------------------------------------------------------------------

/// Scroll margin fetched around the visible window, in rows, each side. The
/// bound on what this module ever holds client-side is therefore
/// `visible + 2 * PAGE_PAD` rows — a function of the viewport, never of the
/// result set.
///
/// It is as wide as it is so a scroll is served from held rows while the next
/// window is read on a worker: the read starts 192 rows (three quarters of the margin) from an
/// edge, which a wheel turned faster than a hand turns one (twenty rows a
/// frame) takes about ten frames to cross, while reading a window past row
/// 8,000 of the California Housing Parquet's 16,640 took 10 to 20 ms in a
/// release build.
pub const PAGE_PAD: u64 = 256;

/// One fetched window of a step's rows.
#[derive(Clone, Debug, Default)]
pub struct GridPage {
    /// Which rows of the materialisation this page holds.
    pub window: Range<u64>,
    /// The step's columns.
    pub columns: Vec<GridColumn>,
    /// The window's cells, `rows[row - window.start][col]`.
    pub rows: Vec<Vec<CellText>>,
}

/// Fetch `window` of the step's rows through the engine's windowed seam and
/// tabulate it for the cell chrome.
///
/// This is the grid's whole read path, and it is deliberately a free function
/// over `&Session`: the tests exercise the exact code the pane scrolls with —
/// including the grid/chart agreement re-exercised from this side — rather
/// than a lookalike.
///
/// `audience` is not a default this function may pick. The pane passes
/// [`RowsAudience::Reader`] because it draws no mark and publishes no clause;
/// a caller re-exercising the chart's own WHERE passes
/// [`RowsAudience::Plot`]. See the enum for why those are two different
/// queries under `select: crossfilter`.
///
/// # Errors
///
/// As [`Session::execute_step_rows_window`].
// The Err variant is the engine's own error type, at the engine's own size —
// boxing it at this one seam would make the grid the only consumer to receive
// it boxed, for a path taken once per scroll page.
#[allow(clippy::result_large_err)]
pub fn fetch_page(
    session: &Session,
    mark_index: usize,
    window: Range<u64>,
    audience: RowsAudience,
    view: &RowsView,
) -> Result<GridPage, EngineError> {
    fetch_page_shown(session, mark_index, window, audience, view, &Shown::new())
}

/// [`fetch_page`], with each column in `shown` printed the way its representation says: money
/// with the symbol its source wrote, a rate as a percentage, a date in its format.
///
/// # Errors
///
/// As [`Session::execute_step_rows_window`].
#[allow(clippy::result_large_err)]
pub fn fetch_page_shown(
    session: &Session,
    mark_index: usize,
    window: Range<u64>,
    audience: RowsAudience,
    view: &RowsView,
    shown: &Shown,
) -> Result<GridPage, EngineError> {
    let limit = window.end.saturating_sub(window.start);
    let batches =
        session.execute_step_rows_window_view(mark_index, window.start, limit, audience, view)?;
    let (columns, rows) = tabulate(&batches, session.hidden_columns(), shown);
    let held = window.start..window.start + rows.len() as u64;
    Ok(GridPage {
        window: held,
        columns,
        rows,
    })
}

/// The DuckDB `DESCRIBE` spelling of an Arrow batch column's storage type,
/// used by the Outline for a previewed step before or without a full profile.
fn duckdb_type_name(dt: &DataType) -> Option<String> {
    match dt {
        DataType::Boolean => Some("BOOLEAN".to_owned()),
        DataType::Int8 => Some("TINYINT".to_owned()),
        DataType::Int16 => Some("SMALLINT".to_owned()),
        DataType::Int32 => Some("INTEGER".to_owned()),
        DataType::Int64 => Some("BIGINT".to_owned()),
        DataType::UInt8 => Some("UTINYINT".to_owned()),
        DataType::UInt16 => Some("USMALLINT".to_owned()),
        DataType::UInt32 => Some("UINTEGER".to_owned()),
        DataType::UInt64 => Some("UBIGINT".to_owned()),
        DataType::Float16 | DataType::Float32 => Some("FLOAT".to_owned()),
        DataType::Float64 => Some("DOUBLE".to_owned()),
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => Some("VARCHAR".to_owned()),
        DataType::Binary
        | DataType::LargeBinary
        | DataType::BinaryView
        | DataType::FixedSizeBinary(_) => Some("BLOB".to_owned()),
        DataType::Date32 | DataType::Date64 => Some("DATE".to_owned()),
        DataType::Time32(_) | DataType::Time64(_) => Some("TIME".to_owned()),
        DataType::Timestamp(_, Some(_)) => Some("TIMESTAMP WITH TIME ZONE".to_owned()),
        DataType::Timestamp(_, None) => Some("TIMESTAMP".to_owned()),
        DataType::Decimal128(precision, scale) | DataType::Decimal256(precision, scale) => {
            Some(format!("DECIMAL({precision},{scale})"))
        }
        DataType::Interval(_) | DataType::Duration(_) => Some("INTERVAL".to_owned()),
        DataType::Dictionary(_, value) => duckdb_type_name(value),
        DataType::List(_) | DataType::LargeList(_) | DataType::FixedSizeList(_, _) => {
            Some("LIST".to_owned())
        }
        DataType::Struct(_) => Some("STRUCT".to_owned()),
        DataType::Map(_, _) => Some("MAP".to_owned()),
        _ => None,
    }
}

/// Turn Arrow batches into columns + cells. Every column is rendered through
/// one universal path — an Arrow cast to `Utf8` — so a type this module never
/// anticipated still displays rather than panicking; a NULL is spelled `NULL`
/// in muted ink, never an empty cell a reader could mistake for an empty
/// string.
///
/// A column of fractional numbers, a float or a decimal, then has its cast
/// text read back and shown by [`format_value`], the rule the header band's
/// range uses, so `21.63157894736842` shows as `21.63` and a whole `10.0` as
/// `10`; the cast text is kept as the cell's [`CellText::exact`]. Integers,
/// dates and everything else show the cast text as it is.
///
/// A column named in `hidden` is left out.
///
/// A column with an entry in `shown` is printed the way its representation says. A number goes
/// through [`format_cell`], so a sterling column reads `(£12.00)` and a rate `45%`; a date goes
/// through its date format. The stored value is kept as the cell's [`CellText::exact`] where the
/// two differ, and the representation's unit is named in the column's header. A column with no
/// entry, or whose representation has no format, is shown as above.
pub(crate) fn tabulate(
    batches: &[RecordBatch],
    hidden: &std::collections::BTreeSet<String>,
    shown: &Shown,
) -> (Vec<GridColumn>, Vec<Vec<CellText>>) {
    let Some(first) = batches.first() else {
        return (Vec::new(), Vec::new());
    };
    let schema = first.schema();
    // A column the session hides is not one of the table's own: the text a cast column was read
    // from, kept beside it so the cast can be undone (`Session::hidden_columns`).
    let kept: Vec<usize> = schema
        .fields()
        .iter()
        .enumerate()
        .filter(|(_, f)| !hidden.contains(f.name()))
        .map(|(at, _)| at)
        .collect();
    let looks: Vec<Look> = kept
        .iter()
        .map(|&at| {
            let field = schema.field(at);
            Look::of(field.data_type(), shown.get(field.name()))
        })
        .collect();
    let is_geoarrow = |f: &arrow::datatypes::Field| {
        f.metadata()
            .get("ARROW:extension:name")
            .is_some_and(|ext| ext.starts_with("geoarrow."))
    };
    let kinds: Vec<Option<ColumnKind>> = kept
        .iter()
        .map(|&at| {
            let field = schema.field(at);
            if is_geoarrow(field) {
                None
            } else {
                kind_for_data_type(field.data_type())
            }
        })
        .collect();
    // A unit is named only over cells printed by the representation: a column read as text
    // (a preview of the file as it was written) shows its cells as the file wrote them.
    let columns: Vec<GridColumn> = kept
        .iter()
        .zip(&looks)
        .map(|(&at, look)| {
            let f = schema.field(at);
            GridColumn {
                name: f.name().clone(),
                numeric: f.data_type().is_numeric(),
                unit: match look {
                    Look::Number(rep) => rep.grid_unit(),
                    _ => None,
                },
                storage: if is_geoarrow(f) {
                    Some("GEOMETRY".to_owned())
                } else {
                    duckdb_type_name(f.data_type())
                },
            }
        })
        .collect();

    let mut rows: Vec<Vec<CellText>> = Vec::new();
    for batch in batches {
        let as_text: Vec<Option<StringArray>> = kept
            .iter()
            .map(|&at| batch.column(at))
            .map(|col| {
                cast(col, &DataType::Utf8)
                    .ok()
                    .and_then(|c| c.as_any().downcast_ref::<StringArray>().cloned())
            })
            .collect();
        for row in 0..batch.num_rows() {
            let cells: Vec<CellText> = as_text
                .iter()
                .zip(&looks)
                .zip(&kinds)
                .map(|((col, look), kind)| match col {
                    Some(col) if col.is_null(row) => CellText::muted("NULL"),
                    Some(col) => look.cell(col.value(row), *kind),
                    // A column whose type would not cast to text — display
                    // its absence honestly rather than guessing at bytes.
                    None => CellText::muted("?"),
                })
                .collect();
            rows.push(cells);
        }
    }
    (columns, rows)
}

/// How one column's cast text becomes its cell.
enum Look<'a> {
    /// A column of fractional numbers: rounded by [`format_value`].
    Fractional,
    /// A number printed by its representation.
    Number(&'a Representation),
    /// A date printed by its date format.
    Date(DateFormat),
    /// The cast text as it is.
    Plain,
}

impl<'a> Look<'a> {
    fn of(data_type: &DataType, shown: Option<&'a Representation>) -> Self {
        if let Some(rep) = shown.filter(|r| r.cell_format.is_some()) {
            if data_type.is_numeric() {
                return Self::Number(rep);
            }
            // A timestamp's text carries a time of day this format does not read back, so only
            // a date is formatted.
            if matches!(data_type, DataType::Date32 | DataType::Date64) {
                if let Some(format) = rep
                    .cell_format
                    .as_deref()
                    .and_then(|f| DateFormat::parse(f).ok())
                {
                    return Self::Date(format);
                }
            }
        }
        if is_fractional(data_type) {
            Self::Fractional
        } else {
            Self::Plain
        }
    }

    fn cell(&self, cast: &str, kind: Option<ColumnKind>) -> CellText {
        let mut cell = match self {
            Self::Fractional => number_cell(cast),
            Self::Number(rep) => represented_cell(cast, |v| {
                match rep.cell_format.as_deref().and_then(|f| widened(f, cast)) {
                    Some(spec) => format_cell(
                        &Representation {
                            cell_format: Some(spec),
                            ..(*rep).clone()
                        },
                        v,
                    ),
                    None => format_cell(rep, v),
                }
            }),
            Self::Date(format) => match format.format_iso_date(cast) {
                Some(text) => with_exact(text, cast),
                None => CellText::primary(cast),
            },
            Self::Plain => CellText::primary(cast),
        };
        cell.ink = if is_known_sentinel(cast) {
            CellInk::Sentinel
        } else {
            cell_ink_for_kind(kind)
        };
        cell
    }
}

/// `cast` read back as a finite number and printed by `print`, with `cast` kept as the exact
/// value; text that is not a finite number, or an integer too large for a double to hold, is
/// shown as it is.
fn represented_cell(cast: &str, print: impl Fn(f64) -> String) -> CellText {
    /// The largest magnitude at which every integer is a double.
    const EXACT_INTEGER: f64 = 9_007_199_254_740_992.0;
    match cast.parse::<f64>() {
        Ok(v) if v.is_finite() && v.abs() <= EXACT_INTEGER => with_exact(print(v), cast),
        _ => CellText::primary(cast),
    }
}

/// The most decimals a grid cell is widened to.
const MOST_CELL_DECIMALS: usize = 4;

/// `spec` with the precision a cell needs to keep the decimals of the stored value `cast`, up
/// to [`MOST_CELL_DECIMALS`]; `None` when `spec`'s own precision already keeps them, or `spec`
/// has no precision to widen. A percentage prints two fewer decimals than the fraction it is read
/// from has; `a_cell_format_is_widened_to_the_stored_decimals_and_no_further` holds each case.
fn widened(spec: &str, cast: &str) -> Option<String> {
    // Only fixed-point types count decimals; `s`, `e`, `g` and `r` count significant digits.
    if !spec.ends_with(['f', '%']) {
        return None;
    }
    let dot = spec.find('.')?;
    let digits = spec[dot + 1..]
        .chars()
        .take_while(char::is_ascii_digit)
        .count();
    if digits == 0 {
        return None;
    }
    let have: usize = spec[dot + 1..dot + 1 + digits].parse().ok()?;
    let stored = stored_decimals(cast.parse().ok()?);
    let needed = if spec.ends_with('%') {
        stored.saturating_sub(2)
    } else {
        stored
    }
    .min(MOST_CELL_DECIMALS);
    (needed > have).then(|| format!("{}{needed}{}", &spec[..=dot], &spec[dot + 1 + digits..]))
}

/// The decimals `value` has once floating-point noise past its twelfth significant digit is
/// set aside: 0.011000000000000001 has three, 1481.3999999999999 has one.
fn stored_decimals(value: f64) -> usize {
    if value == 0.0 || !value.is_finite() {
        return 0;
    }
    let text = format!("{value:.11e}");
    let Some((mantissa, exponent)) = text.split_once('e') else {
        return 0;
    };
    let digits = mantissa
        .chars()
        .filter(char::is_ascii_digit)
        .collect::<String>()
        .trim_end_matches('0')
        .len() as i64;
    let exponent: i64 = exponent.parse().unwrap_or(0);
    usize::try_from(digits - 1 - exponent).unwrap_or(0)
}

/// A cell showing `text`, with `cast` kept as its exact value where the two differ.
fn with_exact(text: String, cast: &str) -> CellText {
    let mut cell = CellText::primary(text);
    if cell.text != cast {
        cell.exact = Some(cast.to_owned());
    }
    cell
}

/// Whether a column of `data_type` holds fractional numbers, the cells
/// [`format_value`] rounds.
fn is_fractional(data_type: &DataType) -> bool {
    data_type.is_floating()
        || matches!(
            data_type,
            DataType::Decimal32(..)
                | DataType::Decimal64(..)
                | DataType::Decimal128(..)
                | DataType::Decimal256(..)
        )
}

/// A fractional number's cell from its cast text: shown by [`format_value`],
/// with the cast text kept as [`CellText::exact`] where the two differ. Text
/// that does not read back as a finite number, `NaN` or `inf`, is shown as
/// it is.
fn number_cell(cast: &str) -> CellText {
    let Some(shown) = cast
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(format_value)
    else {
        return CellText::primary(cast);
    };
    let mut cell = CellText::primary(shown);
    if cell.text != cast {
        cell.exact = Some(cast.to_owned());
    }
    cell
}

/// Natural content widths cached for the currently held window, keyed by the
/// draw inputs that affect text measurement. Cleared whenever the held window
/// or schema changes (`GridCache::clear_page` / `GridCache::set_page`).
#[derive(Clone, Debug, PartialEq)]
struct CachedNaturalWidths {
    key: NaturalWidthKey,
    widths: Vec<f32>,
}

/// The pane's view-local cache: the fetched window and nothing else. Keyed to
/// the coordinator's interaction generation, so a brush/param re-query drops
/// it and the next frame reads the new materialisation state.
#[derive(Default)]
pub struct GridCache {
    /// The [`Coordinator::serial`](brightfield_engine::coordinator::Coordinator::serial)
    /// of the session the held rows were read from; `None` before the first
    /// read.
    ///
    /// The first key, because the generation and the mark below say nothing
    /// about which session they belong to. Every coordinator starts at
    /// generation 0 with its rows at mark 0, so a file opened after another
    /// presented the same key as the first, and the pane went on drawing the
    /// previous file's rows under the new file's header band until an
    /// interaction moved the generation.
    instance: Option<u64>,
    /// The generation the cache was read at; `None` before the first read.
    generation: Option<u64>,
    /// The mark index the held rows were read at; `None` before the first
    /// read.
    ///
    /// A second key beside the generation because the mark is now resolved from
    /// the document rather than fixed at `0`: adopting a different document
    /// into the same pane can move it, and a generation that happens to match
    /// would otherwise serve the previous document's rows under the new one's
    /// mark.
    mark: Option<usize>,
    /// The view the held rows were read through, a third key beside the
    /// generation and the mark: a condition or an order changes which rows
    /// the window holds, so rows read through another view must never be
    /// served under this one.
    view: RowsView,
    /// Whether the held rows were read in the order they are stored in
    /// ([`Session::stored_row_order`]), a key because it changes which rows a
    /// window holds.
    stored_row_order: bool,
    /// `count(*)` over the step's rows SQL at that generation.
    total: u64,
    /// The step's columns.
    columns: Vec<GridColumn>,
    /// The held window.
    window: Range<u64>,
    /// The held cells — bounded by the viewport plus scroll margin.
    rows: Vec<Vec<CellText>>,
    /// How the held cells were printed, so a change to it reads the window again.
    shown: Shown,
    /// The last read failure, shown under the table until a read succeeds.
    error: Option<String>,
    /// The window being read ahead of the scroll on a worker, if one is.
    ahead: Option<ReadAhead>,
    /// Each read-ahead worker started and not yet seen to finish, so dropping
    /// the cache can wait for them after interrupting the active query.
    ahead_workers: Vec<std::thread::JoinHandle<()>>,
    /// Whether a read ahead failed under this key, so none is tried again
    /// until the key changes and the frame reads for itself as before.
    ahead_failed: bool,
    /// How many times a frame waited on a read because the rows it showed
    /// were not held: a jump, or a scroll that outran the read ahead.
    waits: u64,
    /// The marks of the table the grid is on. While it is empty the pages carry
    /// no row keys (`crate::row_marks`).
    marks: std::sync::Arc<crate::row_marks::TableMarks>,
    /// What reads a row's key, while the table has a mark.
    row_key: Option<std::sync::Arc<str>>,
    /// Each held row's key, while the table has marks.
    keys: Vec<u64>,
    /// Natural content widths cached for the currently held window.
    natural_widths: Option<CachedNaturalWidths>,
    /// How many times natural content widths have been measured on a cold
    /// window cache.
    width_measures: u64,
}

/// Dropping the cache interrupts any active read-ahead query and waits, with a
/// bound, for its workers to leave DuckDB before the process tears down.
impl Drop for GridCache {
    fn drop(&mut self) {
        self.ahead = None;
        join_preview_workers(self.ahead_workers.drain(..));
    }
}

/// A window read on a worker thread, through a second connection, while the
/// held window still covers the screen. It lands on a later frame.
struct ReadAhead {
    /// The rows it reads.
    window: Range<u64>,
    /// Where the worker sends the page, or why it could not read it.
    landed: std::sync::mpsc::Receiver<Result<KeyedPage, String>>,
    /// Stops the worker's query when the read is no longer wanted.
    interrupt: std::sync::Arc<duckdb::InterruptHandle>,
}

impl Drop for ReadAhead {
    fn drop(&mut self) {
        // A read whose page was taken has finished, and an interrupt then
        // reaches no query; one still running is no longer wanted.
        self.interrupt.interrupt();
    }
}

/// A page, and each of its rows' keys where they were asked for.
type KeyedPage = (GridPage, Vec<u64>);

/// `sql`'s rows with each one's key, read by `row_key`, beside it.
fn keyed_sql(sql: &str, row_key: &str) -> String {
    format!(
        "SELECT *, {row_key} AS {} FROM ({sql})",
        crate::row_marks::KEY_COLUMN
    )
}

/// The page [`keyed_sql`]'s `batches` hold from row `start`, the keys apart
/// from the table's own columns.
fn keyed_page(
    batches: &[RecordBatch],
    start: u64,
    hidden: &std::collections::BTreeSet<String>,
    shown: &Shown,
) -> KeyedPage {
    let mut hidden = hidden.clone();
    hidden.insert(crate::row_marks::KEY_COLUMN.to_owned());
    let (columns, rows) = tabulate(batches, &hidden, shown);
    let page = GridPage {
        window: start..start + rows.len() as u64,
        columns,
        rows,
    };
    (page, crate::row_marks::page_keys(batches))
}

/// [`fetch_page_shown`], with the rows' keys where `row_key` reads them.
fn fetch_page_keyed(
    session: &Session,
    mark_index: usize,
    window: Range<u64>,
    view: &RowsView,
    shown: &Shown,
    row_key: Option<&str>,
) -> Result<KeyedPage, String> {
    let Some(row_key) = row_key else {
        return fetch_page_shown(
            session,
            mark_index,
            window,
            RowsAudience::Reader,
            view,
            shown,
        )
        .map(|page| (page, Vec::new()))
        .map_err(|e| e.to_string());
    };
    let sql = session
        .step_rows_window_view_sql(
            mark_index,
            window.start,
            window.end.saturating_sub(window.start),
            RowsAudience::Reader,
            view,
        )
        .map_err(|e| e.to_string())?;
    let batches = session
        .region_reader()
        .map_err(|e| e.to_string())?
        .query(&keyed_sql(&sql, row_key))
        .map_err(|e| e.to_string())?;
    Ok(keyed_page(
        &batches,
        window.start,
        session.hidden_columns(),
        shown,
    ))
}

/// How close the screen may come to an edge of the held window, in rows,
/// before the next window is read ahead of it. Three quarters of the margin,
/// so the read starts after the first few rows of a scroll and has the rest of
/// the margin to land in.
const READ_AHEAD_AT: u64 = PAGE_PAD * 3 / 4;

impl GridCache {
    /// How many rows are held client-side right now — what the
    /// larger-than-memory test bounds.
    #[must_use]
    pub fn held_rows(&self) -> usize {
        self.rows.len()
    }

    /// How many times a frame waited on a read for rows it was about to
    /// show. A scroll that the read ahead keeps up with adds none; a jump
    /// past the held window adds one.
    #[must_use]
    pub const fn waits(&self) -> u64 {
        self.waits
    }

    /// How many times natural content widths have been measured for a held
    /// window (cache misses). Steady frames drawn from the same held window
    /// reuse the cached widths and do not increment this counter.
    #[must_use]
    pub const fn width_measures(&self) -> u64 {
        self.width_measures
    }

    /// Clear the held window, schema, keys, and cached natural widths together.
    fn clear_page(&mut self) {
        self.columns.clear();
        self.window = 0..0;
        self.rows.clear();
        self.keys.clear();
        self.natural_widths = None;
    }

    /// Replace the held window, schema, and keys, invalidating cached natural
    /// widths for the previous window.
    fn set_page(&mut self, page: GridPage, keys: Vec<u64>) {
        self.window = page.window;
        self.columns = page.columns;
        self.rows = page.rows;
        self.keys = keys;
        self.natural_widths = None;
    }

    /// Hold the table's `marks`. The first mark on a table reads its rows again
    /// with their keys, and a later one only draws differently.
    pub(crate) fn hold_marks(&mut self, marks: &crate::row_marks::RowMarks) {
        let row_key = marks.row_key().filter(|_| !marks.here().is_empty());
        if self.row_key.as_ref() != row_key {
            self.instance = None;
            self.row_key = row_key.cloned();
        }
        self.marks = std::sync::Arc::clone(marks.here());
    }
}

/// The engine-backed [`RowSource`]: windowed reads over the live session, at
/// one mark, as a [`RowsAudience::Reader`].
///
/// The audience is fixed here rather than passed in because this source IS the
/// grid pane's read: the pane draws no mark, so it has no clause of its own to
/// drop. `mark_index` is the caller's — [`DataGridItem::ui`] resolves it from
/// the document through
/// [`LiveDashboard::rows_mark`](crate::pipeline::LiveDashboard::rows_mark) —
/// and a test driving this directly says which mark it means.
pub struct EngineRows<'a> {
    session: &'a Session,
    instance: u64,
    mark_index: usize,
    generation: u64,
    view: &'a RowsView,
    shown: &'a Shown,
    cache: &'a mut GridCache,
}

impl<'a> EngineRows<'a> {
    /// A source over `session`'s step at `mark_index`, caching into `cache`
    /// keyed by the coordinator's `instance` (its
    /// [`serial`](brightfield_engine::coordinator::Coordinator::serial)) and
    /// `generation`.
    ///
    /// Construction refreshes the count when the generation moved (an
    /// interaction re-queried the materialisation), so the scroll range is
    /// already right when the table lays out.
    pub fn new(
        session: &'a Session,
        instance: u64,
        mark_index: usize,
        generation: u64,
        view: &'a RowsView,
        shown: &'a Shown,
        cache: &'a mut GridCache,
    ) -> Self {
        if cache.instance != Some(instance)
            || cache.generation != Some(generation)
            || cache.mark != Some(mark_index)
            || cache.view != *view
            || cache.stored_row_order != session.stored_row_order()
            || cache.shown != *shown
        {
            match session.step_rows_count_view(mark_index, RowsAudience::Reader, view) {
                Ok(total) => {
                    cache.total = total;
                    cache.error = None;
                }
                Err(e) => {
                    cache.total = 0;
                    cache.error = Some(e.to_string());
                }
            }
            cache.clear_page();
            cache.ahead = None;
            cache.ahead_failed = false;
            cache.instance = Some(instance);
            cache.generation = Some(generation);
            cache.mark = Some(mark_index);
            cache.view = view.clone();
            cache.stored_row_order = session.stored_row_order();
            cache.shown.clone_from(shown);
        }
        // The schema has to exist before the table can lay out at all — the
        // column count is the table's shape — and it only arrives with a
        // fetched page, so seed the head of the materialisation here. The
        // window [`RowSource::prepare`] asks for replaces this immediately
        // when the scroll position is elsewhere.
        if cache.error.is_none() && cache.columns.is_empty() && cache.total > 0 {
            match fetch_page_keyed(
                session,
                mark_index,
                0..cache.total.min(PAGE_PAD),
                view,
                shown,
                cache.row_key.as_deref(),
            ) {
                Ok((page, keys)) => {
                    cache.set_page(page, keys);
                }
                Err(e) => {
                    cache.error = Some(e);
                }
            }
        }
        Self {
            session,
            instance,
            mark_index,
            generation,
            view,
            shown,
            cache,
        }
    }

    /// The last read failure, if the cache holds one.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.cache.error.as_deref()
    }

    /// Whether a window is being read ahead on a worker and has not been held
    /// yet: [`RowSource::prepare`] holds it on the first call after it lands.
    #[must_use]
    pub const fn reading_ahead(&self) -> bool {
        self.cache.ahead.is_some()
    }

    /// Hold the page a read ahead brought back, if it has landed. With
    /// `wait`, block until it does. Whether a page was taken.
    ///
    /// A read ahead that failed is dropped and not tried again under this
    /// key: the frame reads for itself, and says why when that fails too.
    fn take_landed(&mut self, wait: bool) -> bool {
        let Some(ahead) = &self.cache.ahead else {
            return false;
        };
        let landed = if wait {
            ahead.landed.recv().map_err(|_| String::new())
        } else {
            match ahead.landed.try_recv() {
                Ok(landed) => Ok(landed),
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(String::new()),
            }
        };
        self.cache.ahead = None;
        match landed.and_then(|page| page) {
            Ok((page, keys)) if !page.columns.is_empty() || self.cache.columns.is_empty() => {
                self.cache.set_page(page, keys);
                self.cache.error = None;
                true
            }
            _ => {
                self.cache.ahead_failed = true;
                false
            }
        }
    }

    /// Start reading the window around `visible` on a worker when the screen
    /// has come within [`READ_AHEAD_AT`] rows of an edge of the held window
    /// that is not an end of the table, and no read is under way.
    fn read_ahead(&mut self, visible: &Range<u64>) {
        let cache = &*self.cache;
        if cache.ahead.is_some() || cache.ahead_failed {
            return;
        }
        let total = cache.total;
        let held = &cache.window;
        let near_top = held.start > 0 && visible.start - held.start < READ_AHEAD_AT;
        let near_foot = held.end < total && held.end - visible.end < READ_AHEAD_AT;
        if !near_top && !near_foot {
            return;
        }
        let start = visible.start.saturating_sub(PAGE_PAD).min(total);
        let end = visible.end.saturating_add(PAGE_PAD).min(total);
        let sql = self.session.step_rows_window_view_sql(
            self.mark_index,
            start,
            end - start,
            RowsAudience::Reader,
            self.view,
        );
        let (Ok(sql), Ok(reader)) = (sql, self.session.region_reader()) else {
            self.cache.ahead_failed = true;
            return;
        };
        let hidden = self.session.hidden_columns().clone();
        let shown = self.shown.clone();
        let sql = match &self.cache.row_key {
            Some(row_key) => keyed_sql(&sql, row_key),
            None => sql,
        };
        let interrupt = reader.interrupt_handle();
        let (send, landed) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("grid-read-ahead".to_owned())
            .stack_size(crate::window::WORKER_STACK_BYTES)
            .spawn(move || {
                let page = reader
                    .query(&sql)
                    .map_err(|e| e.to_string())
                    .map(|batches| keyed_page(&batches, start, &hidden, &shown));
                // The grid may have moved on and dropped the receiver.
                let _ = send.send(page);
            });
        let Ok(worker) = spawned else {
            self.cache.ahead_failed = true;
            return;
        };
        self.cache.ahead_workers.retain(|w| !w.is_finished());
        self.cache.ahead_workers.push(worker);
        self.cache.ahead = Some(ReadAhead {
            window: start..end,
            landed,
            interrupt,
        });
    }
}

impl RowSource for EngineRows<'_> {
    /// Serves `visible` from the held window when it can, and reads the next
    /// window on a worker while the held one still covers the screen, so a
    /// scroll is drawn from rows already held. Only rows the held window does not cover
    /// are read on this frame: a jump, or a scroll faster than the read ahead.
    fn prepare(&mut self, visible: Range<u64>) {
        debug_assert_eq!(
            (self.cache.instance, self.cache.generation, self.cache.mark),
            (
                Some(self.instance),
                Some(self.generation),
                Some(self.mark_index)
            ),
            "EngineRows::new keys the cache before the table draws"
        );
        self.take_landed(false);
        let held = &self.cache.window;
        if visible.start >= held.start && visible.end <= held.end {
            self.read_ahead(&visible);
            return; // served from the held window
        }
        let total = self.cache.total;
        let start = visible.start.saturating_sub(PAGE_PAD).min(total);
        let end = visible.end.saturating_add(PAGE_PAD).min(total);
        if start >= end {
            return; // an empty materialisation has no window to fetch
        }
        self.cache.waits += 1;
        // A read ahead already under way over these rows lands sooner than a
        // new read would.
        if self
            .cache
            .ahead
            .as_ref()
            .is_some_and(|a| a.window.start <= visible.start && visible.end <= a.window.end)
            && self.take_landed(true)
        {
            return;
        }
        self.cache.ahead = None;
        match fetch_page_keyed(
            self.session,
            self.mark_index,
            start..end,
            self.view,
            self.shown,
            self.cache.row_key.as_deref(),
        ) {
            Ok((page, keys)) => {
                self.cache.set_page(page, keys);
                self.cache.error = None;
            }
            Err(e) => {
                self.cache.error = Some(e);
            }
        }
    }

    fn total_rows(&self) -> u64 {
        self.cache.total
    }

    fn columns(&self) -> &[GridColumn] {
        &self.cache.columns
    }

    fn cell_text(&self, row: u64, col: usize) -> Option<CellText> {
        self.cell_ref(row, col).cloned()
    }

    fn cell_ref(&self, row: u64, col: usize) -> Option<&CellText> {
        let offset = row.checked_sub(self.cache.window.start)?;
        let row = self.cache.rows.get(usize::try_from(offset).ok()?)?;
        row.get(col)
    }

    fn cached_natural_widths(&self, key: NaturalWidthKey) -> Option<&[f32]> {
        let cached = self.cache.natural_widths.as_ref()?;
        if cached.key == key && cached.widths.len() == self.cache.columns.len() {
            Some(&cached.widths)
        } else {
            None
        }
    }

    fn cache_natural_widths(&mut self, key: NaturalWidthKey, widths: Vec<f32>) {
        self.cache.natural_widths = Some(CachedNaturalWidths { key, widths });
        self.cache.width_measures += 1;
    }

    fn held_rows(&self) -> Range<u64> {
        self.cache.window.clone()
    }

    fn marks(&self, row: u64) -> crate::row_marks::Marks {
        row.checked_sub(self.cache.window.start)
            .and_then(|at| self.cache.keys.get(usize::try_from(at).ok()?))
            .and_then(|key| self.cache.marks.get(key))
            .copied()
            .unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// The preview — the first page of a generated step nobody has run.
// ---------------------------------------------------------------------------

/// How many rows a preview reads: the first page.
pub const PREVIEW_ROWS: u64 = 128;

/// The line a preview's rows stand under, saying what they are and what they
/// are not.
pub const PREVIEW_LABEL: &str =
    "Preview \u{b7} the first page, computed by brightfield from the data file \u{b7} not a run";

/// What the band's trailing end says over a preview, where a table's grid
/// counts its rows: a preview claims no count.
pub const PREVIEW_COUNT: &str = "first page \u{b7} preview";

/// What a step's grid says while its preview is being read.
pub const PREVIEW_READING: &str = "Reading a preview\u{2026}";

/// The line over a typed statement's rows once the column band is drawn from
/// their own profile: whose figures the band states.
pub const PREVIEW_STATISTICS: &str =
    "Column statistics \u{b7} every row of the typed statement, not the loaded table";

/// What that line says while the statement's rows are being profiled, when
/// the grid draws the plain header.
pub const PREVIEW_STATISTICS_READING: &str =
    "Reading the typed statement's column statistics\u{2026}";

/// What that line says when the text changed before the rows were profiled:
/// nothing failed, and coming back to the text profiles them.
pub const PREVIEW_STATISTICS_STOPPED: &str =
    "Column statistics \u{b7} not read, since the statement was edited";

/// What that line says before the reason when the rows could not be profiled.
pub const PREVIEW_STATISTICS_FAILED: &str = "The typed statement's column statistics were not read";

/// The line over the rows of the part of a typed statement at the cursor once
/// the band is drawn from their own profile ([`PreviewStatistics::part_line`]).
pub const PART_STATISTICS: &str =
    "Column statistics \u{b7} every row of the part at the cursor, not the whole statement";

/// What that line says while the part's rows are being profiled.
pub const PART_STATISTICS_READING: &str =
    "Reading the column statistics of the part at the cursor\u{2026}";

/// What that line says before the reason when the part's rows could not be
/// profiled.
pub const PART_STATISTICS_FAILED: &str =
    "The column statistics of the part at the cursor were not read";

/// **The column band of a typed statement's rows**: their profile, being read,
/// or why it could not be.
#[derive(Clone, Debug)]
pub enum PreviewStatistics {
    /// The rows are being profiled.
    Reading,
    /// The facts the band draws: each column's counts, range and shape from
    /// the statement's rows.
    Read(std::rc::Rc<ColumnBandFacts>),
    /// Why the rows could not be profiled.
    Failed(String),
    /// The profile was stopped before it landed, because the text changed or
    /// nothing would draw it.
    Stopped,
}

impl PreviewStatistics {
    /// The band of the statement rows `profile` describes. A column taken from
    /// one of the `loaded` table's, with its storage type, keeps that column's
    /// type, label and way of being shown, as the preview's cells do, and takes
    /// its counts, range and shape from `profile`; any other column is named by
    /// its storage type.
    #[must_use]
    pub fn of(profile: &crate::typed_sql::TypedProfile, loaded: &ColumnBandFacts) -> Self {
        use crate::typed_sql::TypedProfile;
        match profile {
            TypedProfile::Reading => Self::Reading,
            // Not a failure, and not a read under way either.
            TypedProfile::Stopped => Self::Stopped,
            TypedProfile::Failed(why) => Self::Failed(why.clone()),
            TypedProfile::Read(columns, profiles, taken) => {
                let pair = crate::dashboard::coordinate_pair(profiles);
                let columns: Vec<_> = columns
                    .iter()
                    .enumerate()
                    .map(|(i, preview)| {
                        let preview_coord = preview.coordinate
                            || pair.is_some_and(|(lon, lat, _)| lon == i || lat == i);
                        match taken
                            .get(&preview.column.to_lowercase())
                            .and_then(|source| loaded.get(source))
                        {
                            Some(known) if known.storage == preview.storage => {
                                // The loaded column's invalid count is of its own
                                // rows: the statement's rows carry it at the same rate.
                                crate::one_step::ColumnFacts {
                                    column: preview.column.clone(),
                                    rows: preview.rows,
                                    nulls: preview.nulls,
                                    invalid: crate::column_header::invalid_share_of(
                                        known.invalid,
                                        known.rows.saturating_sub(known.nulls),
                                        preview.rows.saturating_sub(preview.nulls),
                                    ),
                                    coordinate: known.coordinate || preview_coord,
                                    min: preview.min.clone(),
                                    max: preview.max.clone(),
                                    moments: preview.moments.clone(),
                                    distinct: preview.distinct,
                                    distinct_approximate: preview.distinct_approximate,
                                    top_values: preview.top_values.clone(),
                                    temporal: preview.temporal.clone(),
                                    ..known.clone()
                                }
                            }
                            _ => {
                                let mut fact = preview.clone();
                                fact.coordinate = preview_coord;
                                fact
                            }
                        }
                    })
                    .collect();
                Self::Read(std::rc::Rc::new(ColumnBandFacts::new(&columns)))
            }
        }
    }

    /// The band's facts, once the rows are profiled.
    #[must_use]
    pub fn facts(&self) -> Option<&ColumnBandFacts> {
        match self {
            Self::Read(facts) => Some(facts),
            Self::Reading | Self::Failed(_) | Self::Stopped => None,
        }
    }

    /// The line the grid draws over the rows, saying whose figures the band
    /// states, that they are being read, or why they are not.
    #[must_use]
    pub fn line(&self) -> String {
        match self {
            Self::Read(_) => PREVIEW_STATISTICS.to_string(),
            Self::Reading => PREVIEW_STATISTICS_READING.to_string(),
            Self::Stopped => PREVIEW_STATISTICS_STOPPED.to_string(),
            Self::Failed(why) => format!("{PREVIEW_STATISTICS_FAILED}: {why}"),
        }
    }

    /// [`Self::line`] over the rows of the part of the statement at the
    /// cursor, whose figures are the part's and not the whole statement's.
    #[must_use]
    pub fn part_line(&self) -> String {
        match self {
            Self::Read(_) => PART_STATISTICS.to_string(),
            Self::Reading => PART_STATISTICS_READING.to_string(),
            Self::Stopped => PREVIEW_STATISTICS_STOPPED.to_string(),
            Self::Failed(why) => format!("{PART_STATISTICS_FAILED}: {why}"),
        }
    }

    /// The header the grid draws over the rows at `density`: the band over
    /// the statement's own facts once they are read, else the plain header,
    /// since the loaded table's figures are not these rows'.
    fn header(&self, density: Option<GridDensity>) -> HeaderStyle<'_> {
        match (density, self.facts()) {
            (Some(density), Some(facts)) if !facts.is_empty() => {
                HeaderStyle::Band { density, facts }
            }
            _ => HeaderStyle::Plain,
        }
    }
}

/// How many previews' pages the document keeps, so going back to a step's
/// grid shows its page without reading the file again.
const PREVIEW_PAGES_KEPT: usize = 8;

/// **What the window asks the grid to preview**: a generated step, and the
/// chain from the data file that makes it.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewRequest {
    /// The step's name, which is also its table's.
    pub step: String,
    /// The data file the load reads.
    pub data: std::path::PathBuf,
    /// The table the load makes.
    pub root_table: String,
    /// Each generated step from the load to this one, in order, with what it
    /// does.
    pub chain: Vec<(String, brightfield_engine::PreviewOp)>,
    /// What the band's `where` and `order by` fields show: the step's own
    /// argument in the field of its operation.
    pub fields: [String; 2],
    /// Whether the run record says the step ran.
    pub ran: bool,
    /// Whether a file records the step: false for a statement kept from the
    /// palette and not yet saved.
    pub recorded: bool,
    /// Whether the step writes a file and makes no table.
    pub writes_file: bool,
    /// The key that runs the Protocol, when one is bound.
    pub run_key: Option<String>,
    /// How the applied grid shows each column, so the preview's cells and header agree with it.
    pub shown: Shown,
    /// DuckDB extensions to verify and load before locking the preview connection.
    pub extensions: Vec<brightfield_engine::PreviewExtensionRequest>,
    /// Protocol folder passed as `--dir` when Studio auto-installs missing extensions.
    pub protocol_dir: Option<std::path::PathBuf>,
    /// Program `arc` runs as, for Studio auto-install.
    pub runner: Option<crate::run::Runner>,
    /// Trust, edition, and coordinator policy governing extension auto-install.
    pub extension_config: crate::extensions_ensure::PreviewExtensionConfig,
}

impl PreviewRequest {
    /// Whether `other` previews the same rows, so a page read for this one
    /// serves it.
    fn same_rows(&self, other: &Self) -> bool {
        self.step == other.step
            && self.data == other.data
            && self.root_table == other.root_table
            && self.chain == other.chain
    }

    /// How the Run verb is named in a sentence: with its key, when it has one.
    fn run_named(&self) -> String {
        match &self.run_key {
            Some(key) => format!("Run ({key})"),
            None => "Run".to_string(),
        }
    }
}

/// What one preview read gave: the page, or why there is none.
type PreviewRead = std::sync::Arc<Result<GridPage, brightfield_engine::PreviewRefusal>>;

/// Where a preview stands.
#[derive(Clone, Debug)]
enum PreviewShown {
    /// The read is under way on a worker, with an optional calm progress line
    /// (for example `"Installing webbed…"` while Studio installs a missing
    /// DuckDB extension).
    Reading(Option<String>),
    /// The read finished.
    Read(PreviewRead),
}

/// What a read is kept under: the rows asked for, the data file as it stood
/// when it was read (so a file changed on disk is read again), each further
/// file a step of the chain loads as it stood then, for the same reason
/// (`a_second_file_changed_on_disk_is_read_again`), the size limit it was
/// read under, and its extension / trust / edition inputs.
#[derive(Clone, Debug, PartialEq)]
struct PreviewKey {
    step: String,
    data: std::path::PathBuf,
    root_table: String,
    chain: Vec<(String, brightfield_engine::PreviewOp)>,
    modified: Option<std::time::SystemTime>,
    len: Option<u64>,
    /// The modified time and length (or directory digest) of each file, folder,
    /// or glob a [`brightfield_engine::PreviewOp::ReadFile`],
    /// [`brightfield_engine::PreviewOp::ReadDelimited`],
    /// [`brightfield_engine::PreviewOp::ListFiles`],
    /// [`brightfield_engine::PreviewOp::ReadColumnar`], or
    /// [`brightfield_engine::PreviewOp::ReadLocal`] step of the chain reads,
    /// in the chain's order; `None` for one that is not there.
    further: Vec<Option<(Option<std::time::SystemTime>, u64)>>,
    limit: u64,
    shown: Shown,
    extensions: Vec<brightfield_engine::PreviewExtensionRequest>,
    protocol_trusted: bool,
    edition: crate::edition::Edition,
}

impl PreviewKey {
    fn of(request: &PreviewRequest, limit: u64) -> Self {
        let meta = std::fs::metadata(&request.data).ok();
        let further = request
            .chain
            .iter()
            .filter_map(|(_, op)| crate::column_profiles::op_file_stamp(op))
            .collect();
        Self {
            step: request.step.clone(),
            data: request.data.clone(),
            root_table: request.root_table.clone(),
            chain: request.chain.clone(),
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
            len: meta.map(|m| m.len()),
            further,
            limit,
            shown: request.shown.clone(),
            extensions: request.extensions.clone(),
            protocol_trusted: request.extension_config.protocol_trusted,
            edition: request.extension_config.edition,
        }
    }
}

/// The answer a preview worker sends back.
type PreviewAnswer = Result<GridPage, brightfield_engine::PreviewRefusal>;

/// Messages sent from a preview worker back to [`PreviewReads`].
enum PreviewWorkerMsg {
    Status(String),
    Done(PreviewAnswer),
    /// Install finished while detached; post-install DuckDB read was skipped cleanly.
    Detached,
}

/// How long dropping a preview reader waits for its stopped workers to finish
/// before leaving them. A stopped read ends at its next check of the stop, so
/// this is a bound for a worker held behind the preview gate, not the wait a
/// read normally takes.
pub(crate) const PREVIEW_WORKERS_AWAITED: std::time::Duration = std::time::Duration::from_secs(10);

/// Wait, up to [`PREVIEW_WORKERS_AWAITED`] in total, for each worker in
/// `workers` to finish and join it, so no worker is left inside DuckDB when
/// the process tears down.
pub(crate) fn join_preview_workers(workers: impl IntoIterator<Item = std::thread::JoinHandle<()>>) {
    let until = std::time::Instant::now() + PREVIEW_WORKERS_AWAITED;
    for worker in workers {
        while !worker.is_finished() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        if worker.is_finished() {
            let _ = worker.join();
        }
    }
}

/// **The document's preview reads**: the pages read so far, the newest last,
/// the one read under way on a worker, and the one request waiting behind it.
///
/// A read runs off the UI thread because it loads the whole data file, and a
/// file near the size limit would hold a frame for as long as that takes. It
/// also loads that file under a memory limit of its own, so **one worker runs
/// at a time**: a request for another step while a read is under way waits
/// behind it, replacing any request already waiting, and a key that is kept or
/// being read is never read again. A finished read is kept whether or not its
/// step is still on screen, so going back to it reads nothing. The worker asks
/// for a repaint when it is done, so the page lands on the next frame.
///
/// That bound is **process-wide**, not per document: each worker reads inside
/// a [`PreviewGate`] the documents share, so a document opened while the one it replaced still has
/// a worker reading waits for that worker before its own read begins, and
/// shows its reading state meanwhile.
///
/// A worker that ended without an answer (it panicked) is not kept: the visit
/// that asked shows why, and the next visit reads again.
#[derive(Default)]
pub(crate) struct PreviewReads {
    kept: Vec<(PreviewKey, PreviewRead)>,
    in_flight: Option<InFlightPreview>,
    /// Reads moved aside while waiting outside the preview gate in
    /// `arc extensions ensure` so visiting another step previews immediately
    /// without killing the in-flight extension download.
    background: Vec<InFlightPreview>,
    queued: Option<(PreviewKey, PreviewRequest)>,
    /// A read the worker under way ended without an answer for, handed to the
    /// visit that asked for it once and then forgotten.
    lost: Option<PreviewKey>,
    /// A transient extension refusal handed to the visit that asked for it once
    /// and not kept in `kept`, so a fresh visit retries after the analyst goes
    /// online or installs the extension.
    passing: Option<(PreviewKey, PreviewRead)>,
    started: usize,
    hooks: PreviewHooks,
    /// Each worker started and not yet seen to finish, so dropping the preview
    /// reads can wait for them after stopping the active read.
    workers: Vec<std::thread::JoinHandle<()>>,
}

/// An in-flight preview worker tracked by [`PreviewReads`].
struct InFlightPreview {
    key: PreviewKey,
    stop: brightfield_engine::PreviewStop,
    answer: std::sync::mpsc::Receiver<PreviewWorkerMsg>,
    status: Option<String>,
    /// True while the worker is blocked outside the preview gate inside
    /// `arc extensions ensure` (even before the child emits its first status line).
    ensuring: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// True after this read was moved to [`PreviewReads::background`] because
    /// the analyst navigated away during an install. If still `true` when
    /// `ensure_extensions` finishes, the worker skips the post-install DuckDB
    /// read so unvisited steps do not compete for the preview gate.
    detached: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl InFlightPreview {
    fn is_ensuring(&self) -> bool {
        self.ensuring.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn active_status(&self) -> Option<String> {
        self.is_ensuring().then(|| self.status.clone()).flatten()
    }

    fn set_detached(&self, value: bool) {
        self.detached
            .store(value, std::sync::atomic::Ordering::SeqCst);
    }
}

/// **The one preview read that runs at a time.** A worker holds `read` from
/// before it reads until it has its answer, whichever document started it, so
/// a worker left reading by a document since replaced still counts. `live`
/// counts the workers inside it, and `most_live` the most there have been.
#[derive(Default)]
pub(crate) struct PreviewGate {
    read: std::sync::Mutex<()>,
    live: std::sync::atomic::AtomicUsize,
    most_live: std::sync::atomic::AtomicUsize,
}

/// The gate every document in the process reads behind, unless a test gave
/// its thread one of its own.
static SHARED_PREVIEW_GATE: std::sync::LazyLock<std::sync::Arc<PreviewGate>> =
    std::sync::LazyLock::new(std::sync::Arc::default);

thread_local! {
    /// The gate documents made on this thread read behind, in place of
    /// [`SHARED_PREVIEW_GATE`], once [`use_own_preview_gate_on_this_thread`]
    /// has been called on it.
    static THREADS_PREVIEW_GATE: std::cell::RefCell<Option<std::sync::Arc<PreviewGate>>> =
        const { std::cell::RefCell::new(None) };
}

/// Give the documents made on this thread from now on a preview gate of their
/// own, shared with each other and with no other thread's; a second call keeps
/// the gate the first made. Tests in one binary run on threads of their own,
/// so with this none waits behind another's reads, while two documents made
/// within one test still read behind one gate.
#[doc(hidden)]
pub fn use_own_preview_gate_on_this_thread() {
    THREADS_PREVIEW_GATE.with(|gate| {
        gate.borrow_mut()
            .get_or_insert_with(std::sync::Arc::default);
    });
}

/// Test-only controls over the preview worker: holding it before it reads,
/// making the next one panic, and counting this document's workers from
/// their start to their answer. The gate is not test-only: it is the shared
/// one outside a test.
#[derive(Clone)]
pub(crate) struct PreviewHooks {
    gate: std::sync::Arc<PreviewGate>,
    held: std::sync::Arc<std::sync::atomic::AtomicBool>,
    panic_next: std::sync::Arc<std::sync::atomic::AtomicBool>,
    live: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    most_live: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// The preview gate a reader made on this thread reads behind: the thread's
/// own once [`use_own_preview_gate_on_this_thread`] has been called on it,
/// otherwise the one the process shares.
pub(crate) fn preview_gate() -> std::sync::Arc<PreviewGate> {
    THREADS_PREVIEW_GATE
        .with(|gate| gate.borrow().clone())
        .unwrap_or_else(|| SHARED_PREVIEW_GATE.clone())
}

impl Default for PreviewHooks {
    fn default() -> Self {
        Self {
            gate: preview_gate(),
            held: std::sync::Arc::default(),
            panic_next: std::sync::Arc::default(),
            live: std::sync::Arc::default(),
            most_live: std::sync::Arc::default(),
        }
    }
}

impl PreviewHooks {
    /// Hooks for reads that are not this document's grid previews, such as
    /// the inspector's column profiles: they wait at the same gate and behind
    /// the same hold, but are not counted among the grid's preview workers,
    /// and a panic set for the grid's next worker is not theirs to take.
    pub(crate) fn beside_the_grid(&self) -> Self {
        Self {
            gate: self.gate.clone(),
            held: self.held.clone(),
            ..Self::default()
        }
    }

    /// Whether a test hold is currently pausing workers inside these hooks
    /// before they enter DuckDB.
    pub(crate) fn is_held(&self) -> bool {
        self.held.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn isolated() -> Self {
        Self {
            gate: std::sync::Arc::default(),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn live_count(&self) -> usize {
        self.live.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn gate_live_count(&self) -> usize {
        self.gate.live.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Run `read` on this worker inside the gate, returning `None` without
    /// entering `read` if `stopped()` becomes true before or while waiting for
    /// the gate, or once `held` is released.
    pub(crate) fn read_inside_until<T>(
        &self,
        stopped: impl Fn() -> bool,
        read: impl FnOnce() -> T,
    ) -> Option<T> {
        use std::sync::atomic::Ordering;
        if stopped() {
            return None;
        }
        let mine = self.live.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_live.fetch_max(mine, Ordering::SeqCst);
        let gate = loop {
            if stopped() {
                self.live.fetch_sub(1, Ordering::SeqCst);
                return None;
            }
            match self.gate.read.try_lock() {
                Ok(guard) => break guard,
                // A worker that panicked inside the gate poisons it; the gate
                // guards no data, so the next worker goes in anyway.
                Err(std::sync::TryLockError::Poisoned(poisoned)) => break poisoned.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        };
        let live = self.gate.live.fetch_add(1, Ordering::SeqCst) + 1;
        self.gate.most_live.fetch_max(live, Ordering::SeqCst);
        while self.held.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let answer = (!stopped()).then(read);
        self.gate.live.fetch_sub(1, Ordering::SeqCst);
        drop(gate);
        self.live.fetch_sub(1, Ordering::SeqCst);
        answer
    }
}

impl PreviewReads {
    fn finish_worker(
        &mut self,
        key: PreviewKey,
        outcome: Option<PreviewAnswer>,
        visited: Option<&PreviewKey>,
    ) {
        match outcome {
            Some(read) => {
                let is_passing = matches!(
                    &read,
                    Err(brightfield_engine::PreviewRefusal::ExtensionsMissing(_)
                        | brightfield_engine::PreviewRefusal::ExtensionRefused(_))
                );
                let read = std::sync::Arc::new(read);
                if is_passing {
                    if visited == Some(&key) {
                        self.passing = Some((key, read));
                    }
                } else {
                    self.keep(key, read);
                }
            }
            None => {
                if visited == Some(&key) {
                    self.lost = Some(key);
                }
            }
        }
    }

    /// Take a finished read off the worker, if one has finished: keep its
    /// page, or forget a worker that ended without an answer, noting it as
    /// lost only when `visited` is the step it was reading; then start the
    /// request waiting behind it.
    fn poll(&mut self, ctx: &egui::Context, visited: Option<&PreviewKey>) {
        // Drain background reads moved aside during extension installs.
        enum BgDone {
            Answer(PreviewAnswer),
            Detached,
            Lost,
        }
        let mut idx = 0;
        while idx < self.background.len() {
            let mut completed: Option<BgDone> = None;
            loop {
                match self.background[idx].answer.try_recv() {
                    Ok(PreviewWorkerMsg::Status(msg)) => {
                        self.background[idx].status = Some(msg);
                    }
                    Ok(PreviewWorkerMsg::Done(read)) => {
                        completed = Some(BgDone::Answer(read));
                        break;
                    }
                    Ok(PreviewWorkerMsg::Detached) => {
                        completed = Some(BgDone::Detached);
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        completed = Some(BgDone::Lost);
                        break;
                    }
                }
            }
            match completed {
                Some(BgDone::Answer(read)) => {
                    let bg = self.background.remove(idx);
                    self.finish_worker(bg.key, Some(read), visited);
                }
                Some(BgDone::Detached) => {
                    let _ = self.background.remove(idx);
                }
                Some(BgDone::Lost) => {
                    let bg = self.background.remove(idx);
                    self.finish_worker(bg.key, None, visited);
                }
                None => {
                    idx += 1;
                }
            }
        }
        // Keep detached state in sync with `visited` (including `None` when no
        // step preview is shown) so returning to a background step and then
        // navigating away re-detaches it cleanly.
        for bg in &self.background {
            bg.set_detached(Some(&bg.key) != visited);
        }

        if let Some(in_flight) = &mut self.in_flight {
            let outcome = loop {
                match in_flight.answer.try_recv() {
                    Ok(PreviewWorkerMsg::Status(msg)) => {
                        in_flight.status = Some(msg);
                    }
                    Ok(PreviewWorkerMsg::Done(read)) => break Some(Some(read)),
                    Ok(PreviewWorkerMsg::Detached) => break None,
                    Err(std::sync::mpsc::TryRecvError::Empty) => return,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => break Some(None),
                }
            };
            let done = self.in_flight.take().expect("in_flight present");
            if let Some(outcome) = outcome {
                self.finish_worker(done.key, outcome, visited);
            }
        }
        if let Some((key, request)) = self.queued.take() {
            if !self.is_kept(&key) && !self.background.iter().any(|bg| bg.key == key) {
                self.start(key, &request, ctx);
            }
        }
    }

    /// Signal any in-flight preview read to stop without waiting for it.
    pub(crate) fn stop(&mut self) {
        if let Some(in_flight) = self.in_flight.take() {
            in_flight.stop.stop();
        }
        for bg in self.background.drain(..) {
            bg.stop.stop();
        }
        self.queued = None;
    }

    fn is_kept(&self, key: &PreviewKey) -> bool {
        self.kept.iter().any(|(k, _)| k == key)
    }

    fn keep(&mut self, key: PreviewKey, read: PreviewRead) {
        if self.kept.len() >= PREVIEW_PAGES_KEPT {
            self.kept.remove(0);
        }
        self.kept.push((key, read));
    }

    /// Start reading `request` under `key` on a worker.
    fn start(&mut self, key: PreviewKey, request: &PreviewRequest, ctx: &egui::Context) {
        let (send, answer) = std::sync::mpsc::channel();
        let stop = brightfield_engine::PreviewStop::default();
        let stopped = stop.clone();
        let asked = request.clone();
        let limit = key.limit;
        let wake = ctx.clone();
        let hooks = self.hooks.clone();
        let ensuring = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_ensuring = std::sync::Arc::clone(&ensuring);
        let detached = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_detached = std::sync::Arc::clone(&detached);
        self.workers.retain(|worker| !worker.is_finished());
        let worker = crate::window::spawn_worker("grid-preview", move || {
            let mut on_status = |msg: &str| {
                let _ = send.send(PreviewWorkerMsg::Status(msg.to_owned()));
                wake.request_repaint();
            };
            let read = if hooks
                .panic_next
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                match hooks
                    .read_inside_until(|| stopped.is_stopped(), || None::<PreviewAnswer>)
                    .flatten()
                {
                    Some(answer) => crate::extensions_ensure::GatedEnsure::Done(answer),
                    None => crate::extensions_ensure::GatedEnsure::Stopped,
                }
            } else {
                read_preview(
                    &asked,
                    limit,
                    &stopped,
                    &hooks,
                    &worker_ensuring,
                    &worker_detached,
                    &mut on_status,
                )
            };
            // A worker told to fail drops its sender unsent, which is what a
            // panic leaves the receiver with.
            match read {
                crate::extensions_ensure::GatedEnsure::Done(read) => {
                    let _ = send.send(PreviewWorkerMsg::Done(read));
                }
                crate::extensions_ensure::GatedEnsure::Detached => {
                    let _ = send.send(PreviewWorkerMsg::Detached);
                }
                crate::extensions_ensure::GatedEnsure::Stopped => {}
            }
            wake.request_repaint();
        });
        self.workers.push(worker);
        self.in_flight = Some(InFlightPreview {
            key,
            stop,
            answer,
            status: None,
            ensuring,
            detached,
        });
        self.started += 1;
    }

    /// Where the read of `request` under `key` stands: kept, being read, or
    /// waiting behind the read under way. When the read under way is waiting on
    /// `arc extensions ensure` for a different step, visiting a new step moves
    /// that read to the background (keeping its download running uninterrupted)
    /// and starts the new step immediately so other steps do not stall behind a
    /// slow download
    /// (`visiting_another_step_while_extension_install_blocks_previews_immediately`).
    fn shown(
        &mut self,
        key: &PreviewKey,
        request: &PreviewRequest,
        ctx: &egui::Context,
    ) -> PreviewShown {
        self.poll(ctx, Some(key));
        // A lost read is told only to a visit to its own step that is waiting
        // for it; any other visit forgets it, and its step is read afresh.
        if self.lost.take().as_ref() == Some(key) {
            return PreviewShown::Read(std::sync::Arc::new(Err(
                brightfield_engine::PreviewRefusal::Engine(
                    "the preview's read stopped without an answer".to_string(),
                ),
            )));
        }
        // A transient extension refusal is likewise handed to the current visit
        // once (held by `DataGridItem::show_preview` for the rest of that visit)
        // and not kept in `kept`, so the next visit retries cleanly.
        if let Some((passing_key, read)) = self.passing.take() {
            if passing_key == *key {
                return PreviewShown::Read(read);
            }
        }
        if let Some((_, read)) = self.kept.iter().find(|(k, _)| k == key) {
            return PreviewShown::Read(read.clone());
        }
        // Returning to a step whose install was moved to the background
        // reattaches to its live progress without restarting the download.
        if let Some(bg) = self.background.iter().find(|bg| bg.key == *key) {
            self.queued = None;
            return PreviewShown::Reading(bg.active_status());
        }
        let status = match &self.in_flight {
            // The step on screen is the one being read: a request queued
            // before the visit came back to it is no longer wanted.
            Some(in_flight) if in_flight.key == *key => {
                let s = in_flight.active_status();
                self.queued = None;
                s
            }
            // Do not let an unbounded extension install for another step stall
            // the step the analyst just navigated to: detach the installing
            // read into `background` (keeping at most one background holder per
            // extension list so its download carries on without competing for
            // the preview gate once it finishes), and start the newly visited
            // step at once.
            Some(in_flight) if in_flight.is_ensuring() => {
                if let Some(old) = self.in_flight.take() {
                    old.set_detached(true);
                    let mut i = 0;
                    while i < self.background.len() {
                        if self.background[i].key.extensions == old.key.extensions {
                            let duplicate = self.background.remove(i);
                            duplicate.stop.stop();
                        } else {
                            i += 1;
                        }
                    }
                    self.background.push(old);
                }
                self.queued = None;
                self.start(key.clone(), request, ctx);
                None
            }
            Some(_) => {
                self.queued = Some((key.clone(), request.clone()));
                None
            }
            None => {
                self.start(key.clone(), request, ctx);
                None
            }
        };
        PreviewShown::Reading(status)
    }
}

/// Dropping the preview reads stops any read under way and waits for every
/// worker to finish: a worker still inside DuckDB when the process exits
/// crashes it on the way out. When a test hold is pausing the worker before
/// DuckDB, the stop is still set so releasing the hold exits immediately
/// without entering DuckDB.
impl Drop for PreviewReads {
    fn drop(&mut self) {
        self.stop();
        if !self.hooks.is_held() {
            join_preview_workers(self.workers.drain(..));
        }
    }
}

/// **A generated step's grid, while it shows a preview**: what was asked, and
/// the page read for it, why there is none, or that it is still being read.
#[derive(Clone, Debug)]
pub struct GridPreview {
    request: PreviewRequest,
    /// What `shown` was read under, so a file changed on disk is read again.
    key: PreviewKey,
    shown: PreviewShown,
    /// Whether a key asked the band to filter or sort this step, so the status
    /// band says why it cannot.
    said: bool,
    /// Whether these are a typed statement's rows ([`Self::of_typed`]) rather
    /// than a generated step's.
    typed: bool,
    /// **What an operation being made adds to its preview**
    /// ([`Self::of_draft`]): `None` for a step's or a statement's preview.
    draft: Option<DraftShown>,
    /// The column band of a typed statement's rows
    /// ([`Self::with_statistics`]): `None` for any other preview, which draws
    /// the plain header.
    statistics: Option<PreviewStatistics>,
    /// Whether the rows are an earlier edit's, kept on screen while the edit
    /// as it stands is refused.
    faded: bool,
    /// The line above a typed statement's rows naming the part of it the
    /// statement form's caret is in ([`Self::with_part_line`]): `None` while
    /// the rows are the whole statement's.
    part_line: Option<String>,
    /// Whether the rows are the part of a typed statement at the caret
    /// ([`Self::of_a_part`]) rather than the whole statement's.
    of_part: bool,
    /// The line over the rows a step left out, or the values it could not
    /// convert ([`Self::of_lost`]): `None` for a preview of a step's own rows.
    lost_line: Option<String>,
}

/// What the preview of an operation being made carries beside its page.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DraftShown {
    /// Each column of the page with its count of missing values.
    missing: Vec<(String, u64)>,
}

/// The opacity the preview of an operation or a typed statement is drawn at
/// while its rows are an earlier edit's: present, and plainly not the answer
/// to what is typed.
pub const FADED_PREVIEW_OPACITY: f32 = 0.45;

/// What the grid says under the header when a typed statement was read and
/// returned nothing, so the empty table is not taken for one still being read.
pub const TYPED_NO_ROWS: &str = "This statement returned no rows.";

/// What the grid says over the empty page of the part of a statement at the
/// cursor, which says nothing of the whole statement's rows.
pub const PART_NO_ROWS: &str = "This part of the statement returned no rows.";

/// Say [`TYPED_NO_ROWS`] at the leading edge of `table_rect`, under the header
/// `drawn` drew, or under the statement form where the form would cover it
/// (`the_no_rows_message_stands_below_a_form_that_would_cover_it` in
/// `tests/typed_sql_palette.rs`). `faded` as the table is, when the statement
/// is an earlier one. `words` is [`TYPED_NO_ROWS`], or [`PART_NO_ROWS`] over
/// a part's rows.
fn say_no_rows(
    ui: &egui::Ui,
    table_rect: egui::Rect,
    drawn: &TableDrawn,
    faded: bool,
    mode: Mode,
    words: &str,
) {
    let header = drawn
        .header_cells
        .iter()
        .map(|(_, rect, _)| rect.bottom())
        .fold(table_rect.top(), f32::max);
    let mut painter = ui.painter_at(table_rect);
    if faded {
        painter.multiply_opacity(FADED_PREVIEW_OPACITY);
    }
    let ink = chrome::colour(semantic(mode.is_dark()).text.muted);
    let words = painter.layout_no_wrap(words.to_owned(), cell_font(), ink);
    let mut at = egui::Rect::from_min_size(
        egui::pos2(
            table_rect.left() + spacing::SPACE_2,
            header + spacing::SPACE_2,
        ),
        words.size(),
    );
    let form = ui
        .ctx()
        .memory(|m| m.area_rect(egui::Id::new(crate::typed_card::STATEMENT_CARD_ID)));
    if let Some(form) = form.filter(|form| form.intersects(at)) {
        at = at.translate(egui::vec2(0.0, form.bottom() + spacing::SPACE_2 - at.top()));
    }
    painter.galley(at.min, words, ink);
}

/// The words before the missing counts of an operation's preview.
pub const PREVIEW_MISSING: &str = "Missing values";

/// What an operation's preview says when no column of it has a missing value.
pub const PREVIEW_NONE_MISSING: &str = "No missing values";

impl GridPreview {
    /// **The grid's view of a statement typed on the palette's query line**:
    /// `page`, shown as read under the name `step` the statement would be kept
    /// as, its band read-only and counted with [`PREVIEW_COUNT`] as any
    /// preview's is. Its rows were read by [`crate::typed_sql::TypedReads`],
    /// not by the document's own preview reads, so it names no data file.
    pub(crate) fn of_typed(step: String, page: GridPage) -> Self {
        let request = PreviewRequest {
            step,
            data: std::path::PathBuf::new(),
            root_table: String::new(),
            chain: Vec::new(),
            fields: [String::new(), String::new()],
            ran: false,
            recorded: false,
            writes_file: false,
            run_key: None,
            shown: Shown::new(),
            extensions: Vec::new(),
            protocol_dir: None,
            runner: None,
            extension_config: crate::extensions_ensure::PreviewExtensionConfig::default(),
        };
        let key = PreviewKey {
            step: request.step.clone(),
            data: request.data.clone(),
            root_table: String::new(),
            chain: Vec::new(),
            modified: None,
            len: None,
            further: Vec::new(),
            limit: 0,
            shown: Shown::new(),
            extensions: Vec::new(),
            protocol_trusted: false,
            edition: crate::edition::current(),
        };
        Self {
            request,
            key,
            shown: PreviewShown::Read(std::sync::Arc::new(Ok(page))),
            said: false,
            typed: true,
            draft: None,
            statistics: None,
            faded: false,
            part_line: None,
            of_part: false,
            lost_line: None,
        }
    }

    /// **The rows the saved step `step` left out**, or the values it could not
    /// convert, under `line`, which says so. They are of no table, so the band
    /// is read-only and the operations over a table do not take them.
    pub(crate) fn of_lost(step: String, page: GridPage, line: String) -> Self {
        let mut preview = Self::of_typed(step, page);
        preview.typed = false;
        preview.lost_line = Some(line);
        preview
    }

    /// The line over the rows a step left out, or the values it could not
    /// convert: `None` for any other preview.
    #[must_use]
    pub fn lost_line(&self) -> Option<&str> {
        self.lost_line.as_deref()
    }

    /// This typed statement's preview with the column band of its rows.
    #[must_use]
    pub(crate) fn with_statistics(mut self, statistics: PreviewStatistics) -> Self {
        self.statistics = Some(statistics);
        self
    }

    /// The column band of a typed statement's rows: `None` for any other
    /// preview.
    #[must_use]
    pub fn statistics(&self) -> Option<&PreviewStatistics> {
        self.statistics.as_ref()
    }

    /// This typed statement's preview under `line`, which names the part of
    /// the statement its rows are, or says why that part's are not shown.
    #[must_use]
    pub(crate) fn with_part_line(mut self, line: String) -> Self {
        self.part_line = Some(line);
        self
    }

    /// This typed statement's preview as the rows of the part of it at the
    /// caret, so the band's line and the no-rows message speak of the part.
    #[must_use]
    pub(crate) const fn of_a_part(mut self) -> Self {
        self.of_part = true;
        self
    }

    /// Whether these are the rows of the part of a typed statement at the
    /// caret.
    #[must_use]
    pub const fn is_part(&self) -> bool {
        self.of_part
    }

    /// The line naming the part of a typed statement these rows are: `None`
    /// for the whole statement's rows and for any other preview.
    #[must_use]
    pub fn part_line(&self) -> Option<&str> {
        self.part_line.as_deref()
    }

    /// **The grid's view of an operation being made**: `page`, shown under
    /// the name `step` the operation would be kept as, as a statement's rows
    /// are ([`Self::of_typed`]), with each column's count of missing values,
    /// which are the preview's own and not the loaded table's, and `faded`
    /// while the rows are an earlier edit's.
    pub(crate) fn of_draft(
        step: String,
        page: GridPage,
        missing: Vec<(String, u64)>,
        faded: bool,
    ) -> Self {
        let mut preview = Self::of_typed(step, page);
        preview.draft = Some(DraftShown { missing });
        preview.faded = faded;
        preview
    }

    /// Whether the rows are drawn faded: the preview of an operation or a
    /// typed statement whose rows are an earlier edit's.
    #[must_use]
    pub const fn is_faded(&self) -> bool {
        self.faded
    }

    /// How many values of `column` are missing in an operation's preview:
    /// `None` for another preview, or a column the preview lacks.
    #[must_use]
    pub fn missing_of(&self, column: &str) -> Option<u64> {
        self.draft
            .as_ref()?
            .missing
            .iter()
            .find(|(name, _)| name == column)
            .map(|(_, count)| *count)
    }

    /// The line an operation's preview states its missing values in: each
    /// column that has some with its count, or that no column has one. `None`
    /// for another preview.
    #[must_use]
    pub fn missing_line(&self) -> Option<String> {
        let draft = self.draft.as_ref()?;
        let with_some: Vec<String> = draft
            .missing
            .iter()
            .filter(|(_, count)| *count > 0)
            .map(|(column, count)| format!("{column} {count}"))
            .collect();
        Some(if with_some.is_empty() {
            PREVIEW_NONE_MISSING.to_string()
        } else {
            format!("{PREVIEW_MISSING} \u{b7} {}", with_some.join(" \u{b7} "))
        })
    }

    /// The previewed step's name.
    #[must_use]
    pub fn step(&self) -> &str {
        &self.request.step
    }

    /// Whether these are the rows of a statement typed on the palette's query
    /// line, named after the step it would be kept as.
    #[must_use]
    pub const fn is_typed(&self) -> bool {
        self.typed
    }

    /// The page read, or `None` when the step could not be previewed.
    #[must_use]
    pub fn page(&self) -> Option<&GridPage> {
        match &self.shown {
            PreviewShown::Read(read) => read.as_ref().as_ref().ok(),
            PreviewShown::Reading(_) => None,
        }
    }

    /// Why the step could not be previewed, when it could not.
    #[must_use]
    pub fn refusal(&self) -> Option<&brightfield_engine::PreviewRefusal> {
        match &self.shown {
            PreviewShown::Read(read) => read.as_ref().as_ref().err(),
            PreviewShown::Reading(_) => None,
        }
    }

    /// Whether the page is still being read.
    #[must_use]
    pub const fn is_reading(&self) -> bool {
        matches!(self.shown, PreviewShown::Reading(_))
    }

    /// Calm status text while reading (for example `"Installing webbed…"`),
    /// when a step is installing a missing DuckDB extension.
    #[must_use]
    pub fn reading_label(&self) -> Option<&str> {
        match &self.shown {
            PreviewShown::Reading(Some(label)) => Some(label.as_str()),
            _ => None,
        }
    }

    /// Whether the run record says the step ran.
    #[must_use]
    pub const fn ran(&self) -> bool {
        self.request.ran
    }

    /// Whether the step is recorded in the Protocol's manifest (rather than a
    /// kept step that has not been saved yet).
    #[must_use]
    pub const fn recorded(&self) -> bool {
        self.request.recorded
    }

    /// One-line summary of what a file-writing sink writes on Run, when this
    /// preview's step is a [`brightfield_engine::PreviewOp::Sink`].
    #[must_use]
    pub fn sink_summary(&self) -> Option<&str> {
        match self.request.chain.last() {
            Some((_, brightfield_engine::PreviewOp::Sink { summary, .. }))
                if !summary.is_empty() =>
            {
                Some(summary.as_str())
            }
            _ => None,
        }
    }

    /// What the band's two fields show.
    pub(crate) const fn fields(&self) -> &[String; 2] {
        &self.request.fields
    }

    /// What the status band says to a key that asks the band to filter or
    /// sort this step: a step that has not run offers Run, because filtering
    /// starts from the step's table and never from a preview. A step no file
    /// records offers Save, since Run runs what the folder records.
    #[must_use]
    pub fn offer(&self) -> String {
        if self.lost_line.is_some() {
            format!(
                "these rows are not in {}; go back to its table to filter or sort it",
                self.request.step
            )
        } else if self.request.writes_file {
            format!(
                "{} writes a file and makes no table to filter or sort",
                self.request.step
            )
        } else if !self.request.recorded {
            "this step is not recorded yet; Save records it".to_string()
        } else if self.request.ran {
            format!(
                "{} has no table from its last run; {} the Protocol to filter or sort its rows",
                self.request.step,
                self.request.run_named()
            )
        } else {
            format!(
                "{} has not been run; {} the Protocol to filter or sort its rows",
                self.request.step,
                self.request.run_named()
            )
        }
    }

    /// The empty state a step that could not be previewed draws: why, and Run
    /// as the way on, worded for whether the step has run.
    fn refused_state(&self, refusal: &brightfield_engine::PreviewRefusal) -> EmptyState {
        use brightfield_model::profile_model::thousands;
        let run = self.request.run_named();
        let way_on = if !self.request.recorded {
            "It is not recorded yet; Save records it.".to_string()
        } else if self.request.writes_file {
            format!("{run} writes its output.")
        } else if self.request.ran {
            format!("Its table is missing from the last run's database; {run} the Protocol to make it again.")
        } else {
            format!("It has not been run; {run} the Protocol to make its table.")
        };
        match refusal {
            brightfield_engine::PreviewRefusal::TooLarge { bytes } => EmptyState::new(
                ICON_DATA,
                "The data file is too large to preview",
                format!(
                    "It is {} bytes on disk, more than brightfield previews. {way_on}",
                    thousands(*bytes)
                ),
            ),
            brightfield_engine::PreviewRefusal::TookTooLong { deadline } => EmptyState::new(
                ICON_DATA,
                "This step takes too long to preview",
                format!(
                    "Its preview ran past {} seconds and was stopped. {way_on}",
                    deadline.as_secs()
                ),
            ),
            // These say what Run does themselves.
            brightfield_engine::PreviewRefusal::Engine(msg)
                if [crate::generated::SINK_EDITED, crate::generated::SINK_UNREAD]
                    .contains(&msg.as_str()) =>
            {
                EmptyState::new(ICON_DATA, "This step cannot be previewed", msg.clone())
            }
            brightfield_engine::PreviewRefusal::Engine(msg) => EmptyState::new(
                ICON_DATA,
                "This step cannot be previewed",
                format!("{msg}. {way_on}"),
            ),
            // The grid reads its previews without a stop, so this arm is for
            // completeness: the text is the refusal's own.
            brightfield_engine::PreviewRefusal::Superseded => EmptyState::new(
                ICON_DATA,
                "The preview was stopped",
                format!("{refusal}. {way_on}"),
            ),
            brightfield_engine::PreviewRefusal::ExtensionsMissing(names) => EmptyState::new(
                ICON_DATA,
                "This step needs a DuckDB extension",
                format!("Install {} to preview it. {way_on}", names.join(", ")),
            ),
            brightfield_engine::PreviewRefusal::ExtensionRefused(msg) => EmptyState::new(
                ICON_DATA,
                "This step cannot be previewed",
                format!("{}. {way_on}", msg.trim_end_matches('.')),
            ),
            brightfield_engine::PreviewRefusal::InPlaceMutation { table } => EmptyState::new(
                ICON_DATA,
                "This step modifies a table in place",
                format!("This step modifies `{table}` in place; {run} to preview."),
            ),
            brightfield_engine::PreviewRefusal::RunInProgress => EmptyState::new(
                ICON_DATA,
                "Run in progress",
                format!("{refusal} Previews resume when the run finishes."),
            ),
        }
    }
}

/// Read the preview `request` asks for, under a file-size limit of `limit`,
/// stopping when `stop` is signalled and auto-installing missing extensions on
/// trusted Studio Protocols outside the preview gate.
fn read_preview(
    request: &PreviewRequest,
    limit: u64,
    stop: &brightfield_engine::PreviewStop,
    hooks: &PreviewHooks,
    ensuring: &std::sync::atomic::AtomicBool,
    detached: &std::sync::atomic::AtomicBool,
    on_status: &mut dyn FnMut(&str),
) -> crate::extensions_ensure::GatedEnsure<GridPage> {
    let Some(reader) = brightfield_engine::FileReader::for_path(&request.data) else {
        return crate::extensions_ensure::GatedEnsure::Done(Err(
            brightfield_engine::PreviewRefusal::Engine(format!(
                "{} is not a file brightfield previews",
                request.data.display()
            )),
        ));
    };
    let ctx = crate::extensions_ensure::EnsureContext {
        runner: request.runner.as_ref(),
        protocol_dir: request.protocol_dir.as_deref(),
        protocol_trusted: request.extension_config.protocol_trusted,
        edition: request.extension_config.edition,
    };
    match crate::extensions_ensure::run_inside_gate_with_ensure_flag(
        hooks,
        &request.extension_config.coordinator,
        &ctx,
        &request.extensions,
        stop,
        Some(ensuring),
        Some(detached),
        on_status,
        |preview_exts| {
            brightfield_engine::preview_first_page_traced(
                &request.data,
                reader,
                &request.root_table,
                &request.chain,
                (&request.root_table, 0),
                PREVIEW_ROWS,
                brightfield_engine::PreviewBounds {
                    file_limit_bytes: limit,
                    deadline: brightfield_engine::PREVIEW_DEADLINE,
                    stop,
                },
                preview_exts,
            )
        },
    ) {
        crate::extensions_ensure::GatedEnsure::Done(batches) => {
            crate::extensions_ensure::GatedEnsure::Done(batches.map(|(batches, sources)| {
                let shown = shown_by_source(&request.shown, &sources, &batches);
                page_of(&batches, &shown)
            }))
        }
        crate::extensions_ensure::GatedEnsure::Stopped => {
            crate::extensions_ensure::GatedEnsure::Stopped
        }
        crate::extensions_ensure::GatedEnsure::Detached => {
            crate::extensions_ensure::GatedEnsure::Detached
        }
    }
}

/// The formats of `shown`, which are the loaded table's columns, for the columns of
/// `batches`, keyed by the column each result column is taken from
/// ([`brightfield_engine::ColumnSources`]) rather than by its name.
pub(crate) fn shown_by_source(
    shown: &Shown,
    sources: &brightfield_engine::ColumnSources,
    batches: &[RecordBatch],
) -> Shown {
    let Some(first) = batches.first() else {
        return Shown::new();
    };
    first
        .schema()
        .fields()
        .iter()
        .filter_map(|field| {
            let rep = shown.get(sources.get(&field.name().to_lowercase())?)?;
            (*rep != Representation::default()).then(|| (field.name().clone(), rep.clone()))
        })
        .collect()
}

/// The first page of a preview, tabulated from the batches its read returned.
#[must_use]
pub fn page_of(batches: &[RecordBatch], shown: &Shown) -> GridPage {
    page_of_hiding(batches, shown, &std::collections::BTreeSet::new())
}

/// [`page_of`], leaving out each column named in `hidden`, as the applied grid leaves out the
/// columns its session hides.
#[must_use]
pub fn page_of_hiding(
    batches: &[RecordBatch],
    shown: &Shown,
    hidden: &std::collections::BTreeSet<String>,
) -> GridPage {
    let (columns, rows) = tabulate(batches, hidden, shown);
    GridPage {
        window: 0..rows.len() as u64,
        columns,
        rows,
    }
}

impl ChartDoc {
    /// The preview the grid shows, while it shows one.
    #[must_use]
    pub fn grid_preview(&self) -> Option<&GridPreview> {
        self.grid_preview.as_ref()
    }

    /// **Show `request`'s preview in the grid**, or the session's rows again
    /// with `None`. A page read for the same rows from the same file is kept,
    /// so a frame that asks again, or a return to the step's grid, reads
    /// nothing; otherwise the page is read on a worker, on a connection of its
    /// own (see [`brightfield_engine::preview_first_page`]), and the grid says
    /// it is reading until the page lands. `ctx` is what the worker wakes.
    ///
    /// The cursor and any field being edited named cells of other rows, so
    /// either change of what the grid shows lets go of them.
    pub fn show_preview(&mut self, request: Option<PreviewRequest>, ctx: &egui::Context) {
        let Some(request) = request else {
            // A read under way still lands, and the one waiting still starts.
            self.preview_reads.poll(ctx, None);
            if self.grid_preview.take().is_some() {
                self.grid_cursor = None;
            }
            return;
        };
        let said = match &self.grid_preview {
            Some(held) if held.request.same_rows(&request) => held.said,
            _ => {
                self.grid_foot.cancel();
                self.grid_cursor = None;
                false
            }
        };
        // A visit that already has its answer keeps it, so an answer that is
        // not kept (a read that ended without one) is shown for this visit
        // and read again on the next.
        // The key is taken afresh each frame, so a data file rewritten while
        // its step's grid is open is read again.
        let key = PreviewKey::of(&request, self.preview_file_limit);
        let answered = match &self.grid_preview {
            Some(held)
                if held.request.same_rows(&request) && held.key == key && !held.is_reading() =>
            {
                Some(held.shown.clone())
            }
            _ => None,
        };
        let shown = match answered {
            Some(shown) => {
                self.preview_reads.poll(ctx, Some(&key));
                shown
            }
            None => self.preview_reads.shown(&key, &request, ctx),
        };
        self.grid_preview = Some(GridPreview {
            request,
            key,
            shown,
            said,
            typed: false,
            draft: None,
            statistics: None,
            faded: false,
            part_line: None,
            of_part: false,
            lost_line: None,
        });
    }

    /// The typed statement's column band from `profile`, the profile of its
    /// rows, which lands after them: the rows and the cursor stay as they are.
    /// Nothing for a preview that is not a typed statement's.
    pub(crate) fn set_typed_preview_statistics(
        &mut self,
        profile: &crate::typed_sql::TypedProfile,
    ) {
        let statistics = PreviewStatistics::of(profile, &self.column_facts());
        if let Some(preview) = self
            .grid_preview
            .as_mut()
            .filter(|p| p.typed && p.draft.is_none())
        {
            preview.statistics = Some(statistics);
        }
    }

    /// Draw the typed statement's rows the grid previews, its own or those a
    /// typed filter keeps, faded or whole: the rows, the cursor and a field
    /// being edited stay as they are.
    pub(crate) fn set_typed_faded(&mut self, faded: bool) {
        if let Some(preview) = self
            .grid_preview
            .as_mut()
            .filter(|p| p.typed && p.draft.is_none())
        {
            preview.faded = faded;
        }
        if let Some(typed) = self.grid_foot.typed.as_mut() {
            typed.faded = faded;
        }
    }

    /// **Show a typed statement's rows in the grid**: `preview`, built by
    /// [`GridPreview::of_typed`]. The caller hands a page over when it changes,
    /// and as with [`Self::show_preview`] that change of what the grid shows
    /// cancels any foot-row field being edited and lets go of the cursor,
    /// except while a `patch-rows` session is open so the Selected Cell and
    /// inline editor stay on the edited cell across preview refreshes.
    pub(crate) fn show_typed_preview(&mut self, preview: GridPreview) {
        self.grid_foot.cancel();
        if self.making().is_none_or(|m| m.patch.is_none()) {
            self.grid_cursor = None;
        }
        self.grid_preview = Some(preview);
    }

    /// The hooks this document's preview workers read behind: its gate and
    /// the switch [`Self::hold_preview_reads`] sets. A typed statement's reads
    /// are handed them too, so they take turns with this document's own.
    pub(crate) fn preview_hooks(&self) -> &PreviewHooks {
        &self.preview_reads.hooks
    }

    /// Signal this document's active grid preview read to stop without waiting
    /// for its worker.
    pub(crate) fn stop_preview_reads(&mut self) {
        self.preview_reads.stop();
    }

    /// How many preview reads this document has started — what a test reads to
    /// see a return to a step's grid served from the page already read.
    #[doc(hidden)]
    #[must_use]
    pub const fn preview_reads_started(&self) -> usize {
        self.preview_reads.started
    }

    /// Hold every preview worker before it reads while `held`, so a test can
    /// ask for other steps while a read is under way.
    #[doc(hidden)]
    pub fn hold_preview_reads(&self, held: bool) {
        self.preview_reads
            .hooks
            .held
            .store(held, std::sync::atomic::Ordering::SeqCst);
    }

    /// Make the next preview worker end without an answer, as a panic would.
    #[doc(hidden)]
    pub fn fail_next_preview_read(&self) {
        self.preview_reads
            .hooks
            .panic_next
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The switch [`Self::hold_preview_reads`] sets, so a test can release a
    /// worker this document started after the document has been replaced.
    #[doc(hidden)]
    #[must_use]
    pub fn preview_hold(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.preview_reads.hooks.held.clone()
    }

    /// How many preview workers are reading inside this document's gate now,
    /// whichever documents started them.
    #[doc(hidden)]
    #[must_use]
    pub fn preview_gate_live(&self) -> usize {
        self.preview_reads
            .hooks
            .gate
            .live
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The most preview workers that have read inside this document's gate at
    /// once, whichever documents started them.
    #[doc(hidden)]
    #[must_use]
    pub fn preview_gate_most_live(&self) -> usize {
        self.preview_reads
            .hooks
            .gate
            .most_live
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The most preview workers this document has had between their start
    /// and their answer at once, waiting at the gate or reading inside it.
    #[doc(hidden)]
    #[must_use]
    pub fn preview_workers_most_live(&self) -> usize {
        self.preview_reads
            .hooks
            .most_live
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Preview only files of at most `bytes` on disk, in place of
    /// [`brightfield_engine::PREVIEW_FILE_LIMIT_BYTES`], so a test reaches the
    /// refusal without a file that large. A preview already read is read
    /// again under the new limit, which is part of what its page is kept under.
    #[doc(hidden)]
    pub fn set_preview_file_limit(&mut self, bytes: u64) {
        self.preview_file_limit = bytes;
        self.grid_preview = None;
    }

    /// When the grid shows a preview, note that a key asked the band of it,
    /// and say so: the band of a preview is read-only.
    pub(crate) fn preview_refuses_ask(&mut self) -> bool {
        match self.grid_preview.as_mut() {
            Some(preview) => {
                preview.said = true;
                true
            }
            None => false,
        }
    }

    /// What the status band says for the preview's band, once a key asked it.
    pub(crate) fn preview_said(&self) -> Option<String> {
        self.grid_preview
            .as_ref()
            .filter(|p| p.said)
            .map(GridPreview::offer)
    }
}

/// A preview page as a [`RowSource`] of the page's own rows, so the table ends
/// at the last row the preview read rather than drawing blank rows below it
/// (`a_typed_filters_preview_ends_at_the_last_row_it_read` in
/// `tests/typed_sql_where.rs`).
pub(crate) struct PreviewRows<'a> {
    page: &'a GridPage,
}

impl<'a> PreviewRows<'a> {
    /// The page as the whole table.
    pub(crate) fn whole(page: &'a GridPage) -> Self {
        Self { page }
    }
}

impl RowSource for PreviewRows<'_> {
    fn prepare(&mut self, _visible: Range<u64>) {}

    fn total_rows(&self) -> u64 {
        self.page.rows.len() as u64
    }

    fn columns(&self) -> &[GridColumn] {
        &self.page.columns
    }

    fn cell_text(&self, row: u64, col: usize) -> Option<CellText> {
        self.cell_ref(row, col).cloned()
    }

    fn cell_ref(&self, row: u64, col: usize) -> Option<&CellText> {
        self.page.rows.get(usize::try_from(row).ok()?)?.get(col)
    }
}

// ---------------------------------------------------------------------------
// A check's failing rows — the grid over the rows a run recorded.
// ---------------------------------------------------------------------------

/// The rows a check's query returned, as the run record keeps them (at most
/// 20, each cell text cut to 200 characters, `None` for SQL `NULL`), as a
/// [`RowSource`]: the grid's own table over a page held in memory, so the
/// analyst reads what was wrong without writing a query.
pub struct SampleRows {
    columns: Vec<GridColumn>,
    rows: Vec<Vec<CellText>>,
}

impl SampleRows {
    /// The sample `rows` under the column names `columns`.
    #[must_use]
    pub fn new(columns: &[String], rows: &[Vec<Option<String>>]) -> Self {
        Self {
            columns: columns
                .iter()
                .map(|name| GridColumn {
                    name: name.clone(),
                    numeric: false,
                    unit: None,
                    storage: None,
                })
                .collect(),
            rows: rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| {
                            cell.as_ref()
                                .map_or_else(|| CellText::muted("NULL"), CellText::primary)
                        })
                        .collect()
                })
                .collect(),
        }
    }
}

impl RowSource for SampleRows {
    fn prepare(&mut self, _visible: Range<u64>) {}

    fn total_rows(&self) -> u64 {
        self.rows.len() as u64
    }

    fn columns(&self) -> &[GridColumn] {
        &self.columns
    }

    fn cell_text(&self, row: u64, col: usize) -> Option<CellText> {
        self.cell_ref(row, col).cloned()
    }

    fn cell_ref(&self, row: u64, col: usize) -> Option<&CellText> {
        self.rows.get(usize::try_from(row).ok()?)?.get(col)
    }
}

/// Draw `source` in a band exactly as tall as its header and rows, so a short
/// sample sits inside a scrolling section rather than taking the rest of it.
pub fn show_sample(
    ui: &mut egui::Ui,
    salt: &str,
    mode: Mode,
    source: &mut SampleRows,
) -> TableDrawn {
    let row = control::binding(spacing::ROW_DENSE).row;
    let height = row * (source.total_rows() as f32 + 1.0) + spacing::SPACE_4;
    let width = ui.available_width();
    ui.allocate_ui(egui::vec2(width, height), |ui| {
        ui.set_min_height(height);
        show_table(
            ui,
            salt,
            mode,
            source,
            ColumnWidths::Natural,
            HeaderStyle::Plain,
        )
    })
    .inner
}

// ---------------------------------------------------------------------------
// The Steps-sheet source — the same chrome over the in-memory sheet.
// ---------------------------------------------------------------------------

/// The protocol Steps sheet as a [`RowSource`]: the sheet core stays in
/// `brightfield-protocol` untouched; this adapter is only the projection into
/// the one table chrome. The order column is numeric — right-aligned in the
/// tabular-numeral scope — where the retired render set it in a monospace
/// face, which is exactly the alignment-by-font the density guideline forbids.
pub struct StepSheetRows<'a> {
    rows: &'a [StepRow],
    cursor: Option<u64>,
    columns: Vec<GridColumn>,
}

impl<'a> StepSheetRows<'a> {
    /// A source over the sheet's rows with `cursor` wearing the wash.
    #[must_use]
    pub fn new(rows: &'a [StepRow], cursor: usize) -> Self {
        let columns = sheet::COLUMNS
            .iter()
            .enumerate()
            .map(|(i, name)| GridColumn {
                name: (*name).to_string(),
                numeric: i == 0,
                unit: None,
                storage: None,
            })
            .collect();
        Self {
            rows,
            cursor: (cursor < rows.len()).then_some(cursor as u64),
            columns,
        }
    }
}

impl RowSource for StepSheetRows<'_> {
    fn prepare(&mut self, _visible: Range<u64>) {}

    fn total_rows(&self) -> u64 {
        self.rows.len() as u64
    }

    fn columns(&self) -> &[GridColumn] {
        &self.columns
    }

    fn selected_row(&self) -> Option<u64> {
        self.cursor
    }

    fn cell_text(&self, row: u64, col: usize) -> Option<CellText> {
        let row = self.rows.get(usize::try_from(row).ok()?)?;
        Some(match col {
            0 => CellText::primary(row.order.to_string()),
            1 => CellText::primary(if row.gate {
                format!("{} ◈", row.name)
            } else {
                row.name.clone()
            }),
            2 => CellText::secondary(row.kind),
            3 => CellText::secondary(truncate(&row.detail, 40)),
            4 => CellText::secondary(row.status),
            _ => CellText::muted(
                row.live_state
                    .clone()
                    .or_else(|| row.skip_reason.clone())
                    .unwrap_or_default(),
            ),
        })
    }
}

/// Ellipsise `s` to at most `max` characters.
pub(crate) fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

// ---------------------------------------------------------------------------
// The Data pane.
// ---------------------------------------------------------------------------

/// The table's grid — one view of the table node, drawn in one place per frame.
pub const DATA: ItemId = ItemId::new("chart-data-grid");

/// The id of the ledger rail's retired Rows pane, where the grid could once be
/// sent. No item is made under it: it stays published so a layout file whose
/// tile tree names it still parses, and its tile falls back to the orphan-pane
/// treatment, as the gallery's does with its flag off.
pub const ROWS: ItemId = ItemId::new("chart-rows");

/// The pane's icon name, from the Meridian icon set.
const ICON_DATA: Icon = Icon("table");

/// The grid's registry entry: a centre tab beside the chart, which is what
/// gives it a tile in the window's tree. The window draws it beside the hero,
/// as the canvas split's second pane, rather than through the dock, the way it
/// draws the chart; `split-canvas` is what shows and hides it.
#[must_use]
pub fn data_grid_spec() -> ItemSpec<ChartDoc> {
    ItemSpec {
        id: DATA,
        slot: Slot::CentreTab,
        toggle: Some(Verb::new(brightfield_keys::activity::SPLIT_CANVAS)),
        make: || Box::new(DataGridItem::new()),
    }
}

/// The `egui` id every draw of the grid's table is scoped under, **whichever
/// pane draws it**: beside the hero, or as the node's whole grid view.
///
/// `egui_table` keys its state — the scroll offset, the stored column widths —
/// off the id of the `Ui` it is shown in, and that id is otherwise derived from
/// the parent: the grid beside the hero and the same grid as the node's view
/// would be two states, and a switch between them would reset the scroll. An id
/// independent of the parent is `egui`'s own mechanism for a widget that moves
/// in the tree, on the condition that it is drawn in one place per frame.
#[must_use]
pub fn grid_state_id() -> egui::Id {
    egui::Id::new(("brightfield-grid", DATA.as_str()))
}

/// How far either side of a header cell's trailing edge a press takes that
/// column's width, in logical points — `egui`'s own resize grab radius.
const EDGE_GRAB: f32 = 3.0;

/// The grid pane. Holds only view-local state — the page cache and the widths
/// a reader has dragged columns to — per the workbench aliasing rule; the
/// session it reads belongs to the document and is borrowed for the duration
/// of one draw.
///
/// **One item, under one id, in either spot.** The widths live here and the
/// scroll lives under [`grid_state_id`], so both go wherever the grid goes.
pub struct DataGridItem {
    cache: GridCache,
    /// The widths a reader has dragged columns to, by column name.
    set_widths: SetWidths,
    /// The columns `set_widths` was dragged over. A table with other columns
    /// is another table, and a width set on a column of the last one does not
    /// carry to a column that happens to share its name.
    widths_over: Vec<String>,
    /// Compiled FineType JSON Schema validators for columns reporting `invalid > 0`.
    validators: CellValidatorCache,
}

impl DataGridItem {
    /// The grid, with nothing fetched and no width set.
    #[must_use]
    pub fn new() -> Self {
        Self {
            cache: GridCache::default(),
            set_widths: SetWidths::new(),
            widths_over: Vec::new(),
            validators: CellValidatorCache::default(),
        }
    }

    /// How many rows the pane holds client-side — test access to the bound.
    #[must_use]
    pub fn held_rows(&self) -> usize {
        self.cache.held_rows()
    }

    /// How many times a frame waited on a read for rows it was about to show
    /// — see [`GridCache::waits`].
    #[must_use]
    pub const fn waits(&self) -> u64 {
        self.cache.waits()
    }

    /// How many times natural content widths have been measured for a held
    /// window — see [`GridCache::width_measures`].
    #[must_use]
    pub const fn width_measures(&self) -> u64 {
        self.cache.width_measures()
    }
}

impl DataGridItem {
    /// **The grid of a generated step nobody has run**: the preview's page
    /// under the label that says what it is, with the plain header (the
    /// column band's figures are the whole table's, not this step's) and the
    /// band read-only beneath. A step that could not be previewed draws why,
    /// with Run as the way on, in place of the rows.
    fn preview_ui(
        &mut self,
        doc: &mut ChartDoc,
        preview: &GridPreview,
        ui: &mut egui::Ui,
        cx: &mut ItemCtx<'_>,
    ) {
        let mode = cx.mode;
        let sem = semantic(mode.is_dark());
        // The part of a typed statement the rows are, named first, since it
        // changes as the caret moves and the label under it does not.
        if let Some(line) = preview.part_line().filter(|_| preview.page().is_some()) {
            ui.label(
                egui::RichText::new(line)
                    .font(cell_font())
                    .color(chrome::colour(sem.text.primary)),
            );
        }
        if preview.page().is_some() {
            let label = match (preview.lost_line(), preview.sink_summary()) {
                (Some(line), _) => line.to_string(),
                (None, Some(summary)) => {
                    format!("Preview of rows to be written \u{b7} {summary}")
                }
                (None, None) => PREVIEW_LABEL.to_string(),
            };
            ui.label(
                egui::RichText::new(label)
                    .font(cell_font())
                    .color(chrome::colour(sem.text.muted)),
            );
        }
        // A typed statement's column band states its own rows' figures, and
        // says so, or says they are being read or why they are not.
        if let Some(statistics) = preview.statistics().filter(|_| preview.page().is_some()) {
            ui.label(
                egui::RichText::new(if preview.of_part {
                    statistics.part_line()
                } else {
                    statistics.line()
                })
                .font(cell_font())
                .color(chrome::colour(sem.text.muted)),
            );
        }
        // An operation being made states its own missing values: the header
        // band's counts are the loaded table's, and the operation may have
        // changed them.
        if let Some(line) = preview.missing_line() {
            ui.label(
                egui::RichText::new(line)
                    .font(cell_font())
                    .color(chrome::colour(sem.text.muted)),
            );
        }
        let faded = preview.is_faded();
        let room = ui.available_rect_before_wrap();
        let foot_rect = egui::Rect::from_min_max(
            egui::pos2(
                room.left(),
                room.bottom() - FOOT_BAND_HEIGHT.min(room.height()),
            ),
            room.max,
        );
        // A gutter after the columns for the new-column cell, while an operation starts there.
        let gutter = crate::operation_ui::header::new_column_gutter(doc);
        let table_rect =
            egui::Rect::from_min_max(room.min, egui::pos2(room.right() - gutter, foot_rect.top()));
        let mut drawn = None;
        match (preview.page(), preview.refusal()) {
            (Some(page), _) => {
                let cursor = TableCursor {
                    at: doc.grid_cursor,
                    reveal: std::mem::take(&mut doc.grid_cursor_reveal),
                };
                let mut source = PreviewRows::whole(page);
                let set = &self.set_widths;
                let header = preview
                    .statistics()
                    .map_or(HeaderStyle::Plain, |s| s.header(doc.grid_density));
                let preview_names: Vec<String> =
                    page.columns.iter().map(|c| c.name.clone()).collect();
                let column_roles = derive_column_roles(
                    &preview_names,
                    doc.grid_read_view().condition.as_deref(),
                    doc.making(),
                    preview.draft.is_some().then_some(preview_names.as_slice()),
                );
                if let Some(band_facts) = header.facts() {
                    self.validators.sync(band_facts, doc.catalogue());
                } else {
                    self.validators.clear();
                }
                let validators = &self.validators;
                drawn = Some(
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .id(grid_state_id())
                            .max_rect(table_rect),
                        |ui| {
                            if faded {
                                ui.multiply_opacity(FADED_PREVIEW_OPACITY);
                            }
                            show_table_inner(
                                ui,
                                DATA.as_str(),
                                mode,
                                &mut source,
                                TableOptions {
                                    widths: ColumnWidths::Natural,
                                    header,
                                    set,
                                    cursor: Some(cursor),
                                    column_roles: Some(&column_roles),
                                },
                                Some(validators),
                            )
                        },
                    )
                    .inner,
                );
                // Not an operation's preview, whose page is also empty when
                // its rows were not read.
                if let Some(table) = drawn
                    .as_ref()
                    .filter(|_| preview.typed && preview.draft.is_none() && page.rows.is_empty())
                {
                    let words = if preview.of_part {
                        PART_NO_ROWS
                    } else {
                        TYPED_NO_ROWS
                    };
                    say_no_rows(ui, table_rect, table, faded, mode, words);
                }
            }
            (None, Some(refusal)) => {
                let mut inside = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(table_rect)
                        .layout(egui::Layout::top_down(egui::Align::Center)),
                );
                chrome::empty_state(&mut inside, &preview.refused_state(refusal), mode);
            }
            (None, None) => {
                let mut inside = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(table_rect)
                        .layout(egui::Layout::top_down(egui::Align::Center)),
                );
                inside.add_space(spacing::SPACE_2);
                let label = preview.reading_label().unwrap_or(PREVIEW_READING);
                inside.label(
                    egui::RichText::new(label)
                        .font(cell_font())
                        .color(chrome::colour(sem.text.muted)),
                );
            }
        }
        let counts = drawn.as_ref().map_or((0, 0), |d| (d.rows, d.columns));
        let mut foot = std::mem::take(&mut doc.grid_foot);
        let col_marks = foot.column_marks_for(&doc.column_facts());
        let outcome = foot_band(
            ui,
            foot_rect,
            doc,
            &mut foot,
            FootBandInput {
                counts,
                fixed: Some(preview.fields()),
                mode,
                column_marks: col_marks.as_ref(),
            },
        );
        if let Some(field) = outcome.clicked_fixed {
            foot.preview_foot_click = Some(field);
        }
        doc.grid_foot = foot;
        if outcome.take_focus {
            cx.take_focus();
        }
        if outcome.repaint {
            cx.request_repaint();
        }
        if let Some(drawn) = &drawn {
            doc.controls.extend(drawn.controls.iter().cloned());
            if let Some(cell) = drawn.pressed {
                doc.grid_cursor = Some(cell);
                cx.take_focus();
                cx.request_repaint();
            }
            if let Some(cell) = drawn.double_clicked {
                doc.grid_cursor = Some(cell);
                cx.take_focus();
                cx.request_repaint();
            }
            if let Some(at) = doc.grid_cursor.as_mut() {
                if drawn.rows > 0 && drawn.columns > 0 {
                    at.row = at.row.min(drawn.rows - 1);
                    at.col = at.col.min(drawn.columns - 1);
                }
            }
            // A preview's plain header offers its names, and the field in place.
            let names: Vec<String> = preview
                .page()
                .map(|page| page.columns.iter().map(|c| c.name.clone()).collect())
                .unwrap_or_default();
            if let Some(page) = preview.page() {
                let row_source = PreviewRows::whole(page);
                patch_grid_pass(ui, doc, drawn, &names, &row_source, mode, cx);
            }
            crate::operation_ui::header::header_pass(ui, doc, drawn, &names, mode);
        }
        doc.file_table_drawn(drawn);
    }
}

/// Extract the exact stored cell values for `row` across `columns` from
/// `source`, returning `None` if the row is not currently fetched.
fn row_values_from_source(
    source: &dyn RowSource,
    columns: &[String],
    row: u64,
) -> Option<std::collections::BTreeMap<String, Option<String>>> {
    if columns.is_empty() || row >= source.total_rows() {
        return None;
    }
    let mut map = std::collections::BTreeMap::new();
    let mut any = false;
    for (col_idx, name) in columns.iter().enumerate() {
        if let Some(cell) = source.cell_text(row, col_idx) {
            any = true;
            let stored = if cell.ink == CellInk::Muted && cell.text == "NULL" {
                None
            } else {
                Some(cell.full().to_string())
            };
            map.insert(name.clone(), stored);
        }
    }
    any.then_some(map)
}

/// Stored row values captured during the grid draw for `patch-rows`.
struct PatchRowSnapshot {
    cursor_row: Option<std::collections::BTreeMap<String, Option<String>>>,
    dbl_row: Option<std::collections::BTreeMap<String, Option<String>>>,
}

/// Sync `patch-rows` selected cell and inline grid editor over a `RowSource`.
fn patch_grid_pass(
    ui: &mut egui::Ui,
    doc: &mut ChartDoc,
    drawn: &TableDrawn,
    columns: &[String],
    source: &dyn RowSource,
    mode: Mode,
    cx: &mut ItemCtx<'_>,
) {
    if doc.making().is_none_or(|m| m.patch.is_none()) {
        return;
    }
    let cursor_row = doc
        .grid_cursor
        .and_then(|at| row_values_from_source(source, columns, at.row));
    let dbl_row = drawn
        .double_clicked
        .and_then(|at| row_values_from_source(source, columns, at.row));
    patch_grid_pass_values(
        ui,
        doc,
        drawn,
        columns,
        PatchRowSnapshot {
            cursor_row,
            dbl_row,
        },
        mode,
        cx,
    );
}

/// Sync `patch-rows` selected cell, handle double-click to open an inline cell
/// editor, and draw any open inline cell editor directly over its grid cell.
fn patch_grid_pass_values(
    ui: &mut egui::Ui,
    doc: &mut ChartDoc,
    drawn: &TableDrawn,
    columns: &[String],
    rows: PatchRowSnapshot,
    mode: Mode,
    cx: &mut ItemCtx<'_>,
) {
    let cursor = doc.grid_cursor;
    let Some(making) = doc.making_mut() else {
        return;
    };
    let Some(patch) = making.patch.as_mut() else {
        return;
    };
    if patch.mode != crate::operation_ui::patch_rows::PatchMode::Grid {
        return;
    }
    let drawn_cursor_row = rows.cursor_row.clone();
    patch.sync_selected_cell(cursor, columns, rows.cursor_row);
    let mut just_opened = false;
    if let (Some(cell), Some(row_values)) = (drawn.double_clicked, rows.dbl_row) {
        patch.begin_inline_edit(cell, columns, row_values);
        cx.request_repaint();
        just_opened = true;
    }
    let Some(inline_pos) = patch.inline_edit.as_ref().map(|i| GridCursor {
        row: i.row,
        col: i.col,
    }) else {
        patch.inline_was_focused = false;
        return;
    };
    let row_shifted = !just_opened
        && cursor == Some(inline_pos)
        && drawn_cursor_row
            .as_ref()
            .is_some_and(|drawn_row| !patch.sync_inline_row_identity(drawn_row));
    let cursor_drawn = drawn.cursor.as_ref().filter(|c| c.at == inline_pos);
    let ring = cursor_drawn.and_then(|c| c.ring);
    let ring_clip = cursor_drawn.and_then(|c| c.ring_clip);
    if just_opened && ring.is_none() {
        // Double-clicking a cell outside the previous cursor moves the cursor
        // onto it; the ring (and inline editor rect) draws on the next frame.
        return;
    }
    let visible = match (ring, ring_clip) {
        (Some((rect, _)), Some(clip)) => {
            let overlap = rect.intersect(clip);
            overlap.width() > CLIP_SLACK && overlap.height() > CLIP_SLACK
        }
        (Some(_), None) => true,
        (None, _) => false,
    };
    if cursor != Some(inline_pos) || !visible || row_shifted {
        // Cursor left the edited cell, the cell scrolled wholly out of its
        // viewport clip, or a preview refresh moved a different row into this
        // position: commit to the pinned row identity and close the inline
        // editor so no hidden or mismatched widget stays drawn or captures
        // Enter/Esc. Partly visible cells stay open and are clipped to
        // `area_rect` in the grid's own layer (`ui.scope_builder` below).
        let prev_rev = patch.revision;
        patch.commit_inline_edit();
        if patch.revision != prev_rev {
            let table_columns = making.with.columns.clone();
            patch.sync_draft(&mut making.draft, &table_columns);
        }
        ui.ctx()
            .memory_mut(|m| m.surrender_focus(crate::operation_ui::patch_rows::inline_cell_id()));
        cx.request_repaint();
        return;
    }
    let Some((rect, _)) = ring else {
        return;
    };
    let Some(inline) = patch.inline_edit.as_mut() else {
        return;
    };
    let area_rect = ring_clip.map_or(rect, |clip| rect.intersect(clip));
    let sem = semantic(mode.is_dark());
    let bg = chrome::colour(sem.surfaces.raised);
    let fg = chrome::colour(sem.text.primary);
    let stroke = egui::Stroke::new(CURSOR_RING_WIDTH, focus_ink(mode));
    let id = crate::operation_ui::patch_rows::inline_cell_id();
    let mut still_focused = false;
    let mut should_close = false;
    // Draw directly in the grid's own layer clipped to `area_rect` rather than
    // in a Foreground `Area`, so both painting and `TextEdit`'s hit rect stay
    // inside the visible portion of the cell and do not swallow clicks on the
    // sticky header or neighbouring rails
    // (`patch_rows_partly_visible_cell_keeps_inline_editor_open`).
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(area_rect);
        egui::Frame::NONE.fill(bg).stroke(stroke).show(ui, |ui| {
            ui.set_min_size(rect.size());
            ui.set_max_size(rect.size());
            let resp = ui.add(
                egui::TextEdit::singleline(&mut inline.text)
                    .id(id)
                    .font(cell_font())
                    .text_color(fg)
                    .frame(egui::Frame::NONE)
                    .desired_width(rect.width()),
            );
            if std::mem::take(&mut inline.needs_focus) {
                resp.request_focus();
                still_focused = true;
            } else if resp.has_focus() {
                still_focused = true;
            } else {
                should_close = true;
            }
        });
    });
    if should_close {
        // Focus moved to another widget (such as Selected Cell or an insert
        // field): commit any changed text and close the inline editor so
        // Enter/Esc route to the widget that actually holds focus.
        let prev_rev = patch.revision;
        patch.commit_inline_edit();
        if patch.revision != prev_rev {
            let table_columns = making.with.columns.clone();
            patch.sync_draft(&mut making.draft, &table_columns);
        }
        cx.request_repaint();
    } else {
        patch.inline_was_focused = still_focused;
    }
}

impl Default for DataGridItem {
    fn default() -> Self {
        Self::new()
    }
}

/// Take a drag on any header cell's trailing edge as that column's width.
///
/// Registered after the table has drawn, so each edge sits over the cells it
/// divides, and painted only while the pointer is on it: at rest the grid
/// draws no rule between its columns, as it did before a width could be set.
/// The width applies from the next frame, which is when the table is next
/// handed its widths.
fn drag_column_edges(
    ui: &egui::Ui,
    drawn: &TableDrawn,
    names: &[String],
    set: &mut SetWidths,
    mode: Mode,
) {
    let sem = semantic(mode.is_dark());
    for (col, rect, clip) in &drawn.header_cells {
        let Some(name) = names.get(*col) else {
            continue;
        };
        if !clip.x_range().contains(rect.right()) {
            continue;
        }
        let edge = egui::Rect::from_x_y_ranges(
            rect.right() - EDGE_GRAB..=rect.right() + EDGE_GRAB,
            rect.y_range(),
        );
        let response = ui.interact(
            edge,
            grid_state_id().with(("column-edge", name.as_str())),
            egui::Sense::drag(),
        );
        if response.dragged() {
            if let Some(pointer) = ui.ctx().pointer_latest_pos() {
                let width = (pointer.x - rect.left()).clamp(min_column_width(), MAX_COLUMN_WIDTH);
                set.insert(name.clone(), width);
                ui.ctx().request_repaint();
            }
        }
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeColumn);
            ui.painter().vline(
                rect.right(),
                rect.y_range(),
                egui::Stroke::new(1.0, chrome::colour(sem.text.muted)),
            );
        }
    }
}

impl Item<ChartDoc> for DataGridItem {
    fn item_id(&self) -> ItemId {
        DATA
    }

    fn empty_state(&self, doc: &ChartDoc) -> Option<EmptyState> {
        // Empty means NOTHING IS OPEN — the same predicate the chart answers
        // with, so the two peers agree about whether there is a document at
        // all. A composed-but-not-live dashboard is not empty; that case is
        // the body's to explain (see `ui`), the way the canvas pane renders
        // a quiet surface rather than an apology over a headless document.
        doc.is_empty().then(|| {
            EmptyState::new(
                ICON_DATA,
                "No data to tabulate",
                "This grid shows the rows behind the chart beside it. Open a \
                 spec from the chart pane.",
            )
        })
    }

    /// No run-state line here, and that is the whole of it: the run state is
    /// the *document's*, and the chart pane declares it for the view. Both
    /// panes read `doc.composed.run_state` and both draw `run_state_pill` in
    /// their own body — but the rail collects the status lines of each placed
    /// pane, so two declarations of one document-level fact draw the same line
    /// twice. `brightfield_shell::chart_item` carries the argument for why the
    /// centre pane is the one that owns it, and
    /// `tests/rail_entry_ids.rs` reddens if a second declaration reappears.
    ///
    /// What this pane says about the run state, it says in `ui` below, where
    /// a state the record cannot vouch for stops the rows being fetched.
    /// Dropping the rail entry costs the grid nothing it was telling anyone.
    fn describe(&self, _doc: &ChartDoc) -> Subject {
        Subject::new("Data", ICON_DATA, BindingContext::Grid)
    }

    fn ui(&mut self, doc: &mut ChartDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        let mode = cx.mode;
        let sem = semantic(mode.is_dark());

        // A generated step's preview is not the session's rows, so it is drawn
        // apart from them and before anything asks the session.
        // What the header pass drew is this frame's: a frame that draws no
        // table leaves no field or menu on record from the frame before.
        doc.header.clear_drawn();
        if let Some(preview) = doc.grid_preview.take() {
            self.preview_ui(doc, &preview, ui, cx);
            doc.grid_preview = Some(preview);
            return;
        }

        // The honesty gate, before any row is fetched: when the preview
        // carries a recorded run-state, render it — and when that state says
        // the materialisation is not there to be trusted at all (never run,
        // or the run failed), the state IS the content. Materialised rows are
        // never presented as current unless the record proves currency;
        // stale rows render, but only under the stale banner beside them.
        if let Some(state) = doc.composed.run_state {
            run_state_pill(ui, state);
            if !(state.is_current() || state.is_stale()) {
                ui.add_space(spacing::SPACE_2);
                ui.label(
                    egui::RichText::new(state.gloss())
                        .font(cell_font())
                        .color(chrome::colour(sem.text.muted)),
                );
                return;
            }
        }

        if doc.live_coordinator().is_none() {
            // A one-shot composition (a capture, a shipped still) carries no
            // session, so there is nothing to query — and pretending
            // otherwise with a frozen copy would be exactly the client-side
            // grid this pane exists not to be. Say so, quietly.
            ui.label(
                egui::RichText::new(
                    "A still frame: this dashboard was composed without a \
                     live query session, so its rows cannot be read back.",
                )
                .font(cell_font())
                .color(chrome::colour(sem.text.muted)),
            );
            return;
        }
        if doc
            .live_coordinator()
            .is_some_and(|c| c.session().mark_count() == 0)
            && !doc.has_no_charts()
        {
            ui.label(
                egui::RichText::new("This spec declares no marks, so no step to tabulate.")
                    .font(cell_font())
                    .color(chrome::colour(sem.text.muted)),
            );
            return;
        }

        // **Which step this grid projects, and whose clause it drops.** Two
        // separate questions, and reading either off a literal is what made
        // this pane list the whole table under a brush.
        //
        // The mark comes from the document — `LiveDashboard::rows_mark`, the
        // layer carrying `filterBy:` — because a generated dashboard's mark 0
        // is the hero's ghost, which declares no `filterBy:` and so does not
        // narrow. The audience is `Reader`, fixed inside `EngineRows`,
        // because this pane draws no mark and therefore has no crossfilter
        // contribution to exclude; asking as the hero would answer with the
        // hero's own WHERE, which drops the brush the reader just drew.
        // `the_rows_pane_lists_the_rows_the_brush_selects` reads both off the
        // drawn frame.
        //
        // The read marks itself as engine work — resolved within the frame
        // today (see the activity module for why a synchronous read owes no
        // cue), begun and ended around the borrow so the seam is already
        // marked when this read moves off the UI thread.
        let mark = doc.live_dashboard().map_or(0, LiveDashboard::rows_mark);
        // **Which header this draw gets.** The band needs two things and draws
        // the plain header without either: a density, which the canvas writes
        // before it draws because the item cannot see where it is; and the
        // profile of the table's columns, which a document composed from an
        // authored spec rather than opened from a data file does not carry.
        //
        // **A typed filter's rows** were read and counted on a worker by the
        // statement's reads, so this draw does not ask the session for them
        // (`typed_where_preview_does_not_block_the_ui_thread` in
        // `tests/typed_sql_where.rs`), and its band is drawn from their own
        // profile, never the loaded table's: until that lands, the plain header.
        // Otherwise, while a `where` holds, the profile is of the rows it keeps.
        let typed = doc.grid_foot.typed.take();
        let facts = doc.grid_band_facts();
        let header = match (&typed, doc.grid_density) {
            (Some(typed), density) => typed.statistics.header(density),
            (None, Some(density)) if !facts.is_empty() => HeaderStyle::Band {
                density,
                facts: &facts,
            },
            (None, _) => HeaderStyle::Plain,
        };
        if let Some(typed) = &typed {
            ui.label(
                egui::RichText::new(typed.statistics.line())
                    .font(cell_font())
                    .color(chrome::colour(sem.text.muted)),
            );
        }
        // The cursor, read off the document before the session borrows it.
        // A key's move asks for one scroll to the cursor's cell, and this draw
        // is where it is spent. While a field of the row at the foot holds the
        // keyboard the grid draws no cursor: the keys are the field's.
        let asking = doc.foot_asking().is_some();
        let cursor = TableCursor {
            at: doc.grid_cursor.filter(|_| !asking),
            reveal: std::mem::take(&mut doc.grid_cursor_reveal),
        };
        // The view the rows are read through: the one applied, or while a
        // field is edited, the last text of it that parsed, with what narrows
        // it outside the band.
        let view = doc.grid_shown_view();
        // The columns a filter names are washed; the marks' own condition names
        // none of the reader's.
        let filtered_by = doc.grid_unmarked_view().condition;
        self.cache.hold_marks(doc.row_marks());
        // **The row at the foot**, carved off the bottom of the pane as the
        // shelf band is carved off the head of the hero's: the table is drawn
        // in what is left.
        let room = ui.available_rect_before_wrap();
        let foot_rect = egui::Rect::from_min_max(
            egui::pos2(
                room.left(),
                room.bottom() - FOOT_BAND_HEIGHT.min(room.height()),
            ),
            room.max,
        );
        // A gutter after the columns for the new-column cell, while an operation starts there.
        let gutter = crate::operation_ui::header::new_column_gutter(doc);
        let table_rect =
            egui::Rect::from_min_max(room.min, egui::pos2(room.right() - gutter, foot_rect.top()));
        let mut drawn = None;
        let mut names = Vec::new();
        if let Some(band_facts) = header.facts() {
            self.validators.sync(band_facts, doc.catalogue());
        } else {
            self.validators.clear();
        }
        // Under the grid's own id rather than the spot's, so the scroll and
        // the widths are the grid's wherever it is — see `grid_state_id`.
        let set = &self.set_widths;
        let validators = &self.validators;
        let faded = typed.as_ref().is_some_and(|typed| typed.faded);
        let draw = |ui: &mut egui::Ui, source: &mut dyn RowSource, column_roles: &ColumnRoles| {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .id(grid_state_id())
                    .max_rect(table_rect),
                |ui| {
                    if faded {
                        ui.multiply_opacity(FADED_PREVIEW_OPACITY);
                    }
                    show_table_inner(
                        ui,
                        DATA.as_str(),
                        mode,
                        source,
                        TableOptions {
                            widths: ColumnWidths::Natural,
                            header,
                            set,
                            cursor: Some(cursor),
                            column_roles: Some(column_roles),
                        },
                        Some(validators),
                    )
                },
            )
            .inner
        };
        let mut patch_cursor_row: Option<std::collections::BTreeMap<String, Option<String>>> = None;
        let mut patch_dbl_row: Option<std::collections::BTreeMap<String, Option<String>>> = None;
        if let Some(typed) = &typed {
            let mut source = PreviewRows::whole(&typed.page);
            names = source.columns().iter().map(|c| c.name.clone()).collect();
            let column_roles =
                derive_column_roles(&names, filtered_by.as_deref(), doc.making(), None);
            let mut table = draw(ui, &mut source, &column_roles);
            // The table scrolls through the page it holds; the rows recorded
            // as drawn are the condition's, which the bands say.
            table.rows = typed.rows.unwrap_or(table.rows);
            if table.rows == 0 {
                say_no_rows(ui, table_rect, &table, faded, mode, TYPED_NO_ROWS);
            }
            drawn = Some(table);
            if doc.making().is_some_and(|m| m.patch.is_some()) {
                let cursor = drawn
                    .as_ref()
                    .and_then(|d| d.double_clicked.or(d.pressed))
                    .or(doc.grid_cursor);
                if let Some(at) = cursor {
                    patch_cursor_row = row_values_from_source(&source, &names, at.row);
                }
                if let Some(at) = drawn.as_ref().and_then(|d| d.double_clicked) {
                    patch_dbl_row = row_values_from_source(&source, &names, at.row);
                }
            }
        } else {
            let was_querying = doc.activity.is_live(Activity::EngineQuery);
            if !was_querying {
                doc.activity.begin(Activity::EngineQuery);
            }
            let has_patch = doc.making().is_some_and(|m| m.patch.is_some());
            let saved_cursor = doc.grid_cursor;
            let making_snapshot = doc.making().cloned();
            // The columns the column explorer filters carry the same wash as
            // those the grid's `where` names.
            let explorer_filtered: Vec<String> = doc
                .explorer_filter()
                .columns()
                .into_iter()
                .map(str::to_owned)
                .collect();
            if let Some(coordinator) = doc.live_coordinator() {
                let generation = coordinator.generation();
                let instance = coordinator.serial();
                let session = coordinator.session();
                let mut source = EngineRows::new(
                    session,
                    instance,
                    mark,
                    generation,
                    &view,
                    facts.shown(),
                    &mut self.cache,
                );
                names = source.columns().iter().map(|c| c.name.clone()).collect();
                let mut column_roles = derive_column_roles(
                    &names,
                    filtered_by.as_deref(),
                    making_snapshot.as_ref(),
                    None,
                );
                for column in &explorer_filtered {
                    if names.contains(column) {
                        column_roles
                            .entry(column.clone())
                            .or_insert(ColumnRoleWash::Filtered);
                    }
                }
                drawn = Some(draw(ui, &mut source, &column_roles));
                if has_patch {
                    let cursor = drawn
                        .as_ref()
                        .and_then(|d| d.double_clicked.or(d.pressed))
                        .or(saved_cursor);
                    if let Some(at) = cursor {
                        patch_cursor_row = row_values_from_source(&source, &names, at.row);
                    }
                    if let Some(at) = drawn.as_ref().and_then(|d| d.double_clicked) {
                        patch_dbl_row = row_values_from_source(&source, &names, at.row);
                    }
                }
            }
            if !was_querying {
                doc.activity.end(Activity::EngineQuery);
            }
        }
        let typed_drawn = typed.is_some();
        doc.grid_foot.typed = typed;
        // The band reads the counts off the table this frame drew, and the
        // columns a key on the cursor's cell names.
        let counts = drawn.as_ref().map_or((0, 0), |d| (d.rows, d.columns));
        let mut foot = std::mem::take(&mut doc.grid_foot);
        let col_marks = foot.column_marks_for(&doc.column_facts());
        if !names.is_empty() {
            foot.columns.clone_from(&names);
        }
        let outcome = foot_band(
            ui,
            foot_rect,
            doc,
            &mut foot,
            FootBandInput {
                counts,
                fixed: None,
                mode,
                column_marks: col_marks.as_ref(),
            },
        );
        doc.grid_foot = foot;
        if let Some(clear) = doc
            .grid_foot
            .drawn
            .as_ref()
            .map(|d| d.clear_rect)
            .filter(|r| r.is_positive())
        {
            doc.controls.push(chrome::NamedControl::labelled(
                clear,
                crate::grid_foot::CLEAR_SELECTION_WORDS,
            ));
        }
        if let Some(marks) = doc
            .grid_foot
            .drawn
            .as_ref()
            .filter(|d| d.marks_rect.is_positive())
        {
            let named = chrome::NamedControl::labelled(marks.marks_rect, marks.marks_text.clone());
            doc.controls.push(named);
        }
        if outcome.marks {
            cx.request_by_pointer(brightfield_workbench::subject::Verb::new(
                crate::row_marks::SHOW_MARKED,
            ));
        }
        if outcome.clear_selection {
            cx.request_by_pointer(brightfield_workbench::subject::Verb::new(
                crate::window::CLEAR_SELECTION,
            ));
        }
        if outcome.take_focus {
            cx.take_focus();
        }
        if outcome.repaint {
            cx.request_repaint();
        }
        if let Some(drawn) = &drawn {
            // A frame whose rows have not arrived draws no columns, and that
            // is not a different table — only a different set of names is.
            if !names.is_empty() && names != self.widths_over {
                self.set_widths.clear();
                self.widths_over.clone_from(&names);
            }
            drag_column_edges(ui, drawn, &names, &mut self.set_widths, mode);
            // The parts of a header an operation starts from, its menu, and a field in place.
            crate::operation_ui::header::header_pass(ui, doc, drawn, &names, mode);
            // The cells a press can take, into the window's list of the
            // controls this frame drew.
            doc.controls.extend(drawn.controls.iter().cloned());
            // A press on a cell puts the cursor there and gives the grid the
            // keyboard. The ring draws from the next frame, which the repaint
            // asks for.
            if let Some(cell) = drawn.pressed {
                doc.grid_cursor = Some(cell);
                cx.take_focus();
                cx.request_repaint();
            }
            if let Some(cell) = drawn.double_clicked {
                doc.grid_cursor = Some(cell);
                cx.take_focus();
                cx.request_repaint();
            }
            // A table that has narrowed under the cursor — a brush, a smaller
            // result — keeps the cursor on its last row or column rather than
            // on a cell it no longer has.
            if let Some(at) = doc.grid_cursor.as_mut() {
                if drawn.rows > 0 && drawn.columns > 0 {
                    at.row = at.row.min(drawn.rows - 1);
                    at.col = at.col.min(drawn.columns - 1);
                }
            }
            patch_grid_pass_values(
                ui,
                doc,
                drawn,
                &names,
                PatchRowSnapshot {
                    cursor_row: patch_cursor_row,
                    dbl_row: patch_dbl_row,
                },
                mode,
                cx,
            );
        }
        // What the frame laid out, back on the document: the frame around this
        // pane draws the readout that says how much of the table is on screen,
        // and it has to read that off the cells rather than off the widths
        // this pane asked for. One record, because there is one grid — see
        // `ChartDoc::table_drawn`.
        doc.file_table_drawn(drawn);

        if !typed_drawn && self.cache.error.is_none() && self.cache.total == 0 {
            // A real answer, not an empty pane: the query ran and selected
            // nothing, under the grid's own condition when it has one and
            // otherwise under the current interaction state.
            let said = if self.cache.view.condition.is_some() {
                "0 rows match the grid's condition."
            } else {
                "0 rows under the current selection."
            };
            ui.label(
                egui::RichText::new(said)
                    .font(cell_font())
                    .color(chrome::colour(sem.text.muted)),
            );
        }
        if let Some(error) = self.cache.error.as_ref().filter(|_| !typed_drawn) {
            ui.add_space(spacing::SPACE_2);
            ui.label(
                egui::RichText::new(format!("Grid read failed: {error}"))
                    .font(cell_font())
                    .color(chrome::colour(sem.text.muted)),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests — the pure pieces; the engine-backed path is exercised in
// `tests/data_grid.rs` against a live session.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// A kept preview page was tabulated under the representations of its time, so a request
    /// under others is another read; it previews the same rows, so the cursor stays.
    #[test]
    fn a_preview_under_other_representations_is_not_the_kept_read() {
        let request = PreviewRequest {
            step: "s".to_string(),
            data: std::path::PathBuf::new(),
            root_table: "t".to_string(),
            chain: Vec::new(),
            fields: [String::new(), String::new()],
            ran: false,
            recorded: false,
            writes_file: false,
            run_key: None,
            shown: Shown::new(),
            extensions: Vec::new(),
            protocol_dir: None,
            runner: None,
            extension_config: crate::extensions_ensure::PreviewExtensionConfig::default(),
        };
        let mut labelled = request.clone();
        labelled
            .shown
            .insert("share".to_string(), Representation::default());
        assert!(request.same_rows(&request.clone()));
        assert!(request.same_rows(&labelled));
        assert_ne!(PreviewKey::of(&request, 1), PreviewKey::of(&labelled, 1));
    }

    #[test]
    fn a_cell_format_is_widened_to_the_stored_decimals_and_no_further() {
        assert_eq!(widened(".0%", "0.455").as_deref(), Some(".1%"));
        assert_eq!(widened(".0%", "0.45"), None);
        assert_eq!(widened(",.2f", "1234.50"), None);
        assert_eq!(widened(",.2f", "1234.5678").as_deref(), Some(",.4f"));
        assert_eq!(widened(",.2f", "1.123456789").as_deref(), Some(",.4f"));
        assert_eq!(widened(",", "1.5"), None);
        assert_eq!(widened(".1f", "45.25").as_deref(), Some(".2f"));
        // Floating-point noise past the twelfth significant digit is not a stored decimal.
        assert_eq!(widened(".1%", "0.011000000000000001"), None);
        assert_eq!(widened(",.2f", "1481.3999999999999"), None);
        assert_eq!(
            widened(".0%", "0.011000000000000001").as_deref(),
            Some(".1%")
        );
        let printed = |spec: &str, stored: &str| {
            let rep = Representation {
                cell_format: Some(spec.to_string()),
                ..Representation::default()
            };
            Look::Number(&rep)
                .cell(stored, Some(ColumnKind::Number))
                .text
        };
        assert_eq!(printed(".1%", "0.011000000000000001"), "1.1%");
        assert_eq!(printed(",.2f", "1481.3999999999999"), "1,481.40");
        // Precision of the other d3 types counts significant digits, not decimals.
        assert_eq!(widened(".3s", "1.23456"), None);
        assert_eq!(widened(".2e", "1.23456"), None);
        assert_eq!(widened(".2g", "1.23456"), None);
    }

    /// The table-scope feature declaration is exactly the token pair, from
    /// the token layer — tabular numerals plus slashed zero, nothing else,
    /// nothing invented here.
    #[test]
    fn numeric_features_are_the_design_tokens_at_table_scope() {
        assert_eq!(NUMERIC_FEATURES, [typography::TNUM, typography::ZERO]);
        assert_eq!(&NUMERIC_FEATURES[0].tag, b"tnum");
        assert_eq!(NUMERIC_FEATURES[0].value, 1);
        assert_eq!(&NUMERIC_FEATURES[1].tag, b"zero");
        assert_eq!(NUMERIC_FEATURES[1].value, 1);
    }

    /// Table scope, never globally: the global egui style this shell installs
    /// declares no OpenType features anywhere — the pair above exists only on
    /// this module's numeric-cell declaration.
    #[test]
    fn the_global_style_carries_no_font_features() {
        // egui's Style has no feature field at all (see the module note on
        // epaint's shaper), so "globally declared features" cannot exist by
        // construction — the assertion that matters is that the CELL font is
        // the proportional UI face, not a monospace one smuggling alignment.
        let font = cell_font();
        assert_eq!(font.family, egui::FontFamily::Proportional);
        assert_eq!(font.size, typography::UI_SIZE);
    }

    /// The steps adapter: order is the one numeric column, the cursor maps to
    /// the wash, a gate wears its shield, and the columns are the sheet's own.
    #[test]
    fn step_sheet_rows_project_the_sheet_into_the_chrome() {
        let rows = vec![
            StepRow {
                order: 0,
                name: "load".into(),
                label: "load".into(),
                kind: "sql",
                detail: "models/load.sql".into(),
                status: "ok",
                live_state: None,
                skip_reason: Some("hash_clean".into()),
                gate: false,
            },
            StepRow {
                order: 1,
                name: "validate".into(),
                label: "validate".into(),
                kind: "op",
                detail: "finetype_validate".into(),
                status: "ok",
                live_state: None,
                skip_reason: None,
                gate: true,
            },
        ];
        let source = StepSheetRows::new(&rows, 1);
        assert_eq!(source.total_rows(), 2);
        assert_eq!(source.selected_row(), Some(1));
        let names: Vec<&str> = source.columns().iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, sheet::COLUMNS);
        let numeric: Vec<bool> = source.columns().iter().map(|c| c.numeric).collect();
        assert_eq!(
            numeric,
            [true, false, false, false, false, false],
            "the order column is numeric — right-aligned tabular figures, \
             never the monospace face the retired render used"
        );
        assert_eq!(source.cell_text(0, 0).unwrap().text, "0");
        assert_eq!(
            source.cell_text(1, 1).unwrap().text,
            "validate ◈",
            "a gate wears its shield"
        );
        assert_eq!(
            source.cell_text(0, 5).unwrap().text,
            "hash_clean",
            "the live column falls back to the skip reason"
        );
        assert_eq!(source.cell_text(2, 0), None, "past the sheet is no cell");
    }

    /// A cursor past the rows wears no wash rather than washing a phantom row.
    #[test]
    fn an_out_of_range_cursor_selects_nothing() {
        let source = StepSheetRows::new(&[], 0);
        assert_eq!(source.selected_row(), None);
        assert_eq!(source.total_rows(), 0);
    }

    /// The audit's requirements on this pane over an empty document, checked
    /// here as well so a failure names this file: a real empty state, house
    /// style prose.
    #[test]
    fn the_grid_answers_an_empty_document_with_a_real_empty_state() {
        let item = DataGridItem::new();
        let doc = ChartDoc::empty();
        let empty = item.empty_state(&doc).expect("an empty doc has an answer");
        assert_eq!(empty.headline, "No data to tabulate");
        let subject = item.describe(&doc);
        assert_eq!(subject.title, "Data");
    }

    /// The run-state honesty gate in `ui` keys off the vocabulary's own
    /// predicates: exactly Fresh presents as current, exactly the two stales
    /// present rows under a banner, and the remaining two states present no
    /// rows at all.
    #[test]
    fn the_row_presenting_states_are_exactly_fresh_and_stale() {
        use brightfield_workbench::subject::RunState;
        let presents_rows: Vec<RunState> = RunState::ALL
            .into_iter()
            .filter(|s| s.is_current() || s.is_stale())
            .collect();
        assert_eq!(
            presents_rows,
            [
                RunState::Fresh,
                RunState::StaleOwnEdit,
                RunState::StaleUpstream
            ]
        );
    }

    /// A double column's cells read at two places, or as digits where the
    /// value is whole, and keep the stored value in full; a date and an
    /// integer show their own text, untouched.
    #[test]
    fn a_double_rounds_to_two_places_and_a_date_keeps_its_text() {
        use std::sync::Arc;

        use arrow::array::{ArrayRef, Date32Array, Float64Array, Int64Array};
        use arrow::datatypes::{Field, Schema};

        let schema = Arc::new(Schema::new(vec![
            Field::new("income", DataType::Float64, true),
            Field::new("day", DataType::Date32, true),
            Field::new("year", DataType::Int64, true),
        ]));
        let columns: Vec<ArrayRef> = vec![
            Arc::new(Float64Array::from(vec![
                Some(21.631_578_947_368_42),
                Some(10.0),
                Some(1_160.0),
                None,
            ])),
            // 2026-10-16 is day 20,742 of the epoch.
            Arc::new(Date32Array::from(vec![Some(20_742), None, None, None])),
            Arc::new(Int64Array::from(vec![Some(2024), None, None, None])),
        ];
        let batch = RecordBatch::try_new(schema, columns).expect("a batch");
        let (columns, rows) = tabulate(&[batch], &std::collections::BTreeSet::new(), &Shown::new());

        assert_eq!(
            columns.iter().map(|c| c.numeric).collect::<Vec<_>>(),
            [true, false, true]
        );
        let income: Vec<&CellText> = rows.iter().map(|r| &r[0]).collect();
        assert_eq!(income[0].text, "21.63");
        assert_eq!(income[0].full(), "21.63157894736842");
        assert_eq!(income[1].text, "10", "a whole double drops its `.0`");
        assert_eq!(income[1].exact.as_deref(), Some("10.0"));
        assert_eq!(income[2].text, "1,160");
        assert_eq!(income[3], &CellText::muted("NULL"));

        assert_eq!(rows[0][1], CellText::temporal("2026-10-16"));
        assert_eq!(rows[0][2], CellText::numeric("2024"), "an integer is exact");
    }

    /// With stored values showing, a rounded cell draws its stored value and a
    /// cell already whole draws as it did; a column's header drops the unit
    /// that names how its formatted values read.
    #[test]
    fn stored_values_draw_the_full_value_and_a_header_without_its_unit() {
        let mut rounded = CellText::primary("45%");
        rounded.exact = Some("0.45".to_owned());
        assert_eq!(rounded.drawn(false), "45%");
        assert_eq!(rounded.drawn(true), "0.45");
        let whole = CellText::primary("2024");
        assert_eq!(whole.drawn(true), "2024");

        let share = GridColumn {
            name: "share".to_owned(),
            numeric: true,
            unit: Some("%".to_owned()),
            storage: None,
        };
        assert_eq!(share.header_text_shown(false), "share %");
        assert_eq!(share.header_text_shown(true), "share");
    }

    #[test]
    fn tabulate_records_duckdb_storage_type_names() {
        use arrow::array::{
            BooleanArray, Decimal128Array, Float64Array, Int64Array, StringArray,
            TimestampMicrosecondArray,
        };
        use arrow::datatypes::{Field, Schema, TimeUnit};
        use std::sync::Arc;

        let schema = Arc::new(Schema::new(vec![
            Field::new("n", DataType::Int64, false),
            Field::new("house_age", DataType::Float64, false),
            Field::new("name", DataType::Utf8, false),
            Field::new("ok", DataType::Boolean, false),
            Field::new(
                "ts",
                DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
                false,
            ),
            Field::new("amount", DataType::Decimal128(10, 2), false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int64Array::from(vec![1])),
                Arc::new(Float64Array::from(vec![2.5])),
                Arc::new(StringArray::from(vec!["a"])),
                Arc::new(BooleanArray::from(vec![true])),
                Arc::new(TimestampMicrosecondArray::from(vec![0]).with_timezone("UTC")),
                Arc::new(
                    Decimal128Array::from(vec![1234])
                        .with_precision_and_scale(10, 2)
                        .expect("valid decimal"),
                ),
            ],
        )
        .expect("valid batch");
        let page = page_of(&[batch], &Shown::new());
        let types: Vec<(&str, Option<&str>)> = page
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c.storage.as_deref()))
            .collect();
        assert_eq!(
            types,
            vec![
                ("n", Some("BIGINT")),
                ("house_age", Some("DOUBLE")),
                ("name", Some("VARCHAR")),
                ("ok", Some("BOOLEAN")),
                ("ts", Some("TIMESTAMP WITH TIME ZONE")),
                ("amount", Some("DECIMAL(10,2)")),
            ]
        );
    }

    fn column(name: &str, storage: &str, rows: u64, nulls: u64) -> crate::one_step::ColumnFacts {
        crate::one_step::ColumnFacts {
            column: name.to_string(),
            label: None,
            leaf: storage.to_string(),
            storage: storage.to_string(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows,
            nulls,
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
            representation: crate::representation::Representation::default(),

            struct_path: Vec::new(),
        }
    }

    /// The band of typed rows takes its counts from their profile, and keeps
    /// the loaded table's label for a column taken from one of its columns,
    /// with its storage type; a column the statement made, or one whose type
    /// it changed, is named by its storage type.
    #[test]
    fn typed_rows_band_counts_its_own_rows_and_keeps_a_known_columns_label() {
        use crate::typed_sql::TypedProfile;
        let mut labelled = column("age", "BIGINT", 100, 4);
        labelled.label = Some("representation.numeric.integer_number".to_string());
        labelled.leaf = "integer_number".to_string();
        labelled.invalid = 48;
        let mut price = column("price", "DOUBLE", 100, 0);
        price.label = Some("representation.numeric.decimal_number".to_string());
        let loaded = ColumnBandFacts::new(&[labelled, price]);
        let profile = TypedProfile::Read(
            vec![
                column("age", "BIGINT", 12, 1),
                column("price", "VARCHAR", 12, 0),
                column("n", "BIGINT", 12, 0),
                column("years", "BIGINT", 12, 0),
                column("made", "BIGINT", 12, 0),
            ]
            .into(),
            Vec::new().into(),
            std::sync::Arc::new(
                [("age", "age"), ("price", "price"), ("years", "age")]
                    .map(|(column, source)| (column.to_string(), source.to_string()))
                    .into(),
            ),
        );
        let statistics = PreviewStatistics::of(&profile, &loaded);
        let facts = statistics.facts().expect("read");
        let age = facts.get("age").expect("age");
        assert_eq!((age.rows, age.nulls), (12, 1), "the typed rows' counts");
        assert_eq!(age.leaf, "integer_number", "the loaded column's label");
        assert_eq!(
            age.invalid, 5,
            "48 of 96 values failed the type, carried to 11 at the same rate, not copied"
        );
        assert_eq!(facts.get("price").expect("price").label, None);
        assert_eq!(facts.get("price").expect("price").leaf, "VARCHAR");
        assert_eq!(facts.get("n").expect("n").rows, 12);
        assert_eq!(
            facts.get("years").expect("years").leaf,
            "integer_number",
            "a column taken from `age` under another name keeps its label"
        );
        assert_eq!(facts.get("made").expect("made").label, None);
        assert_eq!(statistics.line(), PREVIEW_STATISTICS);
        assert!(matches!(
            statistics.header(Some(GridDensity::Full)),
            HeaderStyle::Band { .. }
        ));
    }

    /// Until the typed rows are profiled, or when they could not be, the
    /// grid draws the plain header and says why, never the loaded table's band.
    #[test]
    fn typed_rows_draw_the_plain_header_until_their_profile_lands() {
        use crate::typed_sql::TypedProfile;
        let loaded = ColumnBandFacts::new(&[column("age", "BIGINT", 100, 4)]);
        let reading = PreviewStatistics::of(&TypedProfile::Reading, &loaded);
        assert!(matches!(
            reading.header(Some(GridDensity::Full)),
            HeaderStyle::Plain
        ));
        assert_eq!(reading.line(), PREVIEW_STATISTICS_READING);
        let stopped = PreviewStatistics::of(&TypedProfile::Stopped, &loaded);
        assert_eq!(
            stopped.line(),
            PREVIEW_STATISTICS_STOPPED,
            "a profile an edit stopped neither failed nor is being read"
        );
        assert!(matches!(
            stopped.header(Some(GridDensity::Full)),
            HeaderStyle::Plain
        ));
        let failed = PreviewStatistics::of(&TypedProfile::Failed("too slow".into()), &loaded);
        assert!(matches!(
            failed.header(Some(GridDensity::Full)),
            HeaderStyle::Plain
        ));
        assert_eq!(
            failed.line(),
            format!("{PREVIEW_STATISTICS_FAILED}: too slow")
        );
    }

    /// Dropping [`PreviewReads`] mid-query stops its worker and waits for it
    /// to leave the preview gate (and DuckDB) before `drop` returns.
    #[test]
    fn dropping_preview_reads_waits_for_its_worker_to_leave_the_gate() {
        let data = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing.parquet");
        let hooks = PreviewHooks::isolated();
        let mut reads = PreviewReads::default();
        reads.hooks = hooks.clone();
        let request = PreviewRequest {
            step: "slow".to_owned(),
            data,
            root_table: "california_housing".to_owned(),
            chain: vec![(
                "slow".to_owned(),
                brightfield_engine::PreviewOp::Statement(
                    "select count(*) from range(1000000) a, range(1000000) b".to_owned(),
                ),
            )],
            fields: [String::new(), String::new()],
            ran: false,
            recorded: true,
            writes_file: false,
            run_key: None,
            shown: Shown::new(),
            extensions: Vec::new(),
            protocol_dir: None,
            runner: None,
            extension_config: crate::extensions_ensure::PreviewExtensionConfig::default(),
        };
        let key = PreviewKey::of(&request, brightfield_engine::PREVIEW_FILE_LIMIT_BYTES);
        let ctx = egui::Context::default();
        reads.start(key, &request, &ctx);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while hooks.gate_live_count() == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "preview worker never entered the gate"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        drop(reads);
        assert_eq!(
            hooks.gate_live_count(),
            0,
            "worker still inside DuckDB after PreviewReads dropped"
        );
        assert_eq!(
            hooks.live_count(),
            0,
            "worker still live after PreviewReads dropped"
        );
    }

    /// Per-phase wait budget for extension-ensure preview tests. Each phase
    /// (starting the stub, completing an independent DuckDB preview, or
    /// settling after release) gets its own budget matching
    /// [`brightfield_engine::PREVIEW_DEADLINE`] so slow startup under heavy
    /// machine load cannot starve a later phase.
    #[cfg(unix)]
    const EXTENSION_PREVIEW_WAIT: std::time::Duration = brightfield_engine::PREVIEW_DEADLINE;

    #[cfg(unix)]
    #[test]
    fn preview_reads_streams_ensure_status_and_clears_on_completion() {
        use std::os::unix::fs::PermissionsExt;

        struct HomeGuard(Option<std::ffi::OsString>);
        impl Drop for HomeGuard {
            fn drop(&mut self) {
                match &self.0 {
                    Some(prev) => std::env::set_var("HOME", prev),
                    None => std::env::remove_var("HOME"),
                }
            }
        }

        let dir = tempfile::tempdir().expect("temp dir");
        let fake_home = dir.path().join("home");
        std::fs::create_dir_all(&fake_home).expect("create fake home");
        let _home_guard = HomeGuard(std::env::var_os("HOME"));
        std::env::set_var("HOME", &fake_home);

        let csv = dir.path().join("items.csv");
        std::fs::write(&csv, "v\n1\n2\n").expect("write csv");
        let release = dir.path().join("release.flag");
        let count_file = dir.path().join("count.txt");
        let stub_path = dir.path().join("stub-arc");
        let script = format!(
            "#!/usr/bin/env python3\n\
             import json, os, sys, time\n\
             n = 1\n\
             if os.path.exists({count:?}):\n\
             \x20   n = int(open({count:?}).read().strip()) + 1\n\
             open({count:?}, 'w').write(str(n))\n\
             print(json.dumps({{'event':'installing','extension':'fts','source':'core'}}), flush=True)\n\
             deadline = time.time() + 60\n\
             while not os.path.exists({gate:?}) and time.time() < deadline:\n\
             \x20   time.sleep(0.01)\n\
             msg = f'DuckDB extension fts attempt {{n}} offline.'\n\
             print(json.dumps({{'event':'refused','extension':'fts','code':'offline_missing','message':msg}}), flush=True)\n\
             print(json.dumps({{'event':'done','ok':False}}), flush=True)\n\
             sys.exit(1)\n",
            count = count_file.to_string_lossy(),
            gate = release.to_string_lossy(),
        );
        std::fs::write(&stub_path, script).expect("write stub");
        let mut perms = std::fs::metadata(&stub_path)
            .expect("stub metadata")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub_path, perms).expect("chmod stub");

        let hooks = PreviewHooks::isolated();
        let mut reads = PreviewReads::default();
        reads.hooks = hooks.clone();
        let request = PreviewRequest {
            step: "stemmed".to_owned(),
            data: csv,
            root_table: "items".to_owned(),
            chain: vec![(
                "stemmed".to_owned(),
                brightfield_engine::PreviewOp::Statement(
                    "SELECT stem('running', 'english') AS s FROM items".to_owned(),
                ),
            )],
            fields: [String::new(), String::new()],
            ran: false,
            recorded: true,
            writes_file: false,
            run_key: None,
            shown: Shown::new(),
            extensions: vec![brightfield_engine::PreviewExtensionRequest {
                name: "fts".to_owned(),
                pin_sha256: None,
            }],
            protocol_dir: Some(dir.path().to_path_buf()),
            runner: Some(crate::run::Runner::at(&stub_path)),
            extension_config: crate::extensions_ensure::PreviewExtensionConfig {
                protocol_trusted: true,
                edition: crate::edition::Edition::Full,
                coordinator: crate::extensions_ensure::ExtensionEnsureCoordinator::new(),
                ..Default::default()
            },
        };
        let key = PreviewKey::of(&request, brightfield_engine::PREVIEW_FILE_LIMIT_BYTES);
        let ctx = egui::Context::default();

        let install_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        let mut saw_installing = false;
        while std::time::Instant::now() < install_deadline {
            let shown = reads.shown(&key, &request, &ctx);
            let preview = GridPreview {
                request: request.clone(),
                key: key.clone(),
                shown,
                said: false,
                typed: false,
                draft: None,
                statistics: None,
                faded: false,
                part_line: None,
                of_part: false,
                lost_line: None,
            };
            if preview.reading_label() == Some("Installing fts\u{2026}") {
                assert_eq!(
                    hooks.gate_live_count(),
                    0,
                    "grid preview worker must release preview gate while installing"
                );
                saw_installing = true;
                break;
            }
            if preview.refusal().is_some() || preview.page().is_some() {
                panic!(
                    "preview settled before streaming install status: refusal={:?}",
                    preview.refusal()
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(saw_installing, "never observed Installing fts status");

        std::fs::write(&release, "go").expect("release stub");
        let settle_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        let mut final_preview = None;
        while std::time::Instant::now() < settle_deadline {
            let shown = reads.shown(&key, &request, &ctx);
            let preview = GridPreview {
                request: request.clone(),
                key: key.clone(),
                shown,
                said: false,
                typed: false,
                draft: None,
                statistics: None,
                faded: false,
                part_line: None,
                of_part: false,
                lost_line: None,
            };
            if !preview.is_reading() {
                final_preview = Some(preview);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let preview = final_preview.expect("preview never settled after releasing stub");
        assert_eq!(preview.reading_label(), None);
        assert_eq!(
            preview.refusal(),
            Some(&brightfield_engine::PreviewRefusal::ExtensionRefused(
                "DuckDB extension fts attempt 1 offline.".to_owned()
            ))
        );

        // A fresh visit to the same key must retry instead of returning a
        // permanently cached refusal.
        let retry_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        let mut second_preview = None;
        while std::time::Instant::now() < retry_deadline {
            let shown = reads.shown(&key, &request, &ctx);
            let preview = GridPreview {
                request: request.clone(),
                key: key.clone(),
                shown,
                said: false,
                typed: false,
                draft: None,
                statistics: None,
                faded: false,
                part_line: None,
                of_part: false,
                lost_line: None,
            };
            if !preview.is_reading() {
                second_preview = Some(preview);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let second = second_preview.expect("second visit never settled");
        assert_eq!(
            second.refusal(),
            Some(&brightfield_engine::PreviewRefusal::ExtensionRefused(
                "DuckDB extension fts attempt 2 offline.".to_owned()
            ))
        );
    }

    #[cfg(unix)]
    #[test]
    fn visiting_another_step_while_extension_install_blocks_previews_immediately() {
        use std::os::unix::fs::PermissionsExt;

        struct HomeGuard(Option<std::ffi::OsString>);
        impl Drop for HomeGuard {
            fn drop(&mut self) {
                match &self.0 {
                    Some(prev) => std::env::set_var("HOME", prev),
                    None => std::env::remove_var("HOME"),
                }
            }
        }

        let dir = tempfile::tempdir().expect("temp dir");
        let fake_home = dir.path().join("home");
        std::fs::create_dir_all(&fake_home).expect("create fake home");
        let _home_guard = HomeGuard(std::env::var_os("HOME"));
        std::env::set_var("HOME", &fake_home);

        let csv = dir.path().join("items.csv");
        std::fs::write(&csv, "v\n1\n2\n").expect("write csv");
        let started = dir.path().join("started.flag");
        let release = dir.path().join("release.flag");
        let invocations = dir.path().join("invocations.log");
        let stub_path = dir.path().join("stub-arc");
        // Intentionally blocks without printing a status line until `release`
        // exists, verifying `in_flight.ensuring` unblocks step B immediately
        // while keeping step A's child alive in the background past CANCEL_GRACE.
        let script = format!(
            "#!/usr/bin/env python3\n\
             import json, os, sys, time\n\
             with open({inv:?}, 'a') as f:\n\
             \x20   f.write('1\\n')\n\
             open({started:?}, 'w').close()\n\
             deadline = time.time() + 90\n\
             while not os.path.exists({gate:?}) and time.time() < deadline:\n\
             \x20   time.sleep(0.02)\n\
             print(json.dumps({{'event':'refused','extension':'fts','code':'offline_missing','message':'step A finished after background install'}}), flush=True)\n\
             print(json.dumps({{'event':'done','ok':False}}), flush=True)\n\
             sys.exit(1)\n",
            inv = invocations.to_string_lossy(),
            started = started.to_string_lossy(),
            gate = release.to_string_lossy(),
        );
        std::fs::write(&stub_path, script).expect("write stub");
        let mut perms = std::fs::metadata(&stub_path)
            .expect("stub metadata")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub_path, perms).expect("chmod stub");

        let hooks = PreviewHooks::isolated();
        let mut reads = PreviewReads::default();
        reads.hooks = hooks.clone();

        let ext_config = crate::extensions_ensure::PreviewExtensionConfig {
            protocol_trusted: true,
            edition: crate::edition::Edition::Full,
            coordinator: crate::extensions_ensure::ExtensionEnsureCoordinator::new(),
            ..Default::default()
        };
        let req_a = PreviewRequest {
            step: "needs_fts".to_owned(),
            data: csv.clone(),
            root_table: "items".to_owned(),
            chain: vec![(
                "needs_fts".to_owned(),
                brightfield_engine::PreviewOp::Statement(
                    "SELECT stem('running', 'english') AS s FROM items".to_owned(),
                ),
            )],
            fields: [String::new(), String::new()],
            ran: false,
            recorded: true,
            writes_file: false,
            run_key: None,
            shown: Shown::new(),
            extensions: vec![brightfield_engine::PreviewExtensionRequest {
                name: "fts".to_owned(),
                pin_sha256: None,
            }],
            protocol_dir: Some(dir.path().to_path_buf()),
            runner: Some(crate::run::Runner::at(&stub_path)),
            extension_config: ext_config.clone(),
        };
        let req_b = PreviewRequest {
            step: "plain_step".to_owned(),
            data: csv,
            root_table: "items".to_owned(),
            chain: vec![(
                "plain_step".to_owned(),
                brightfield_engine::PreviewOp::Statement(
                    "SELECT count(*) AS n FROM items".to_owned(),
                ),
            )],
            fields: [String::new(), String::new()],
            ran: false,
            recorded: true,
            writes_file: false,
            run_key: None,
            shown: Shown::new(),
            extensions: Vec::new(),
            protocol_dir: Some(dir.path().to_path_buf()),
            runner: Some(crate::run::Runner::at(&stub_path)),
            extension_config: ext_config,
        };
        let key_a = PreviewKey::of(&req_a, brightfield_engine::PREVIEW_FILE_LIMIT_BYTES);
        let key_b = PreviewKey::of(&req_b, brightfield_engine::PREVIEW_FILE_LIMIT_BYTES);
        let ctx = egui::Context::default();

        // Start step A and wait until the stub `arc` is actively blocked.
        let _ = reads.shown(&key_a, &req_a, &ctx);
        let start_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        while !started.exists() {
            assert!(
                std::time::Instant::now() < start_deadline,
                "step A stub never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // Now visit step B without releasing step A's stub: step B must finish
        // and return its rows immediately.
        let step_b_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        let mut page_b = None;
        while std::time::Instant::now() < step_b_deadline {
            if let PreviewShown::Read(read) = reads.shown(&key_b, &req_b, &ctx) {
                page_b = Some(
                    read.as_ref()
                        .as_ref()
                        .expect("step B preview must succeed")
                        .clone(),
                );
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let page = page_b.expect("step B stalled behind step A's extension install");
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0][0].full(), "2");

        // Wait past `CANCEL_GRACE` (500 ms) while on step B, then return to
        // step A and release the stub: step A's download stayed alive in the
        // background and lands without spawning a second `arc` child.
        std::thread::sleep(std::time::Duration::from_millis(650));
        assert!(matches!(
            reads.shown(&key_a, &req_a, &ctx),
            PreviewShown::Reading(_)
        ));
        std::fs::write(&release, "go").expect("release stub");
        let settle_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        let mut landed_a = None;
        while std::time::Instant::now() < settle_deadline {
            if let PreviewShown::Read(read) = reads.shown(&key_a, &req_a, &ctx) {
                landed_a = Some(read);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let landed_a = landed_a.expect("step A never settled after returning");
        assert_eq!(
            landed_a.as_ref().as_ref().err(),
            Some(&brightfield_engine::PreviewRefusal::ExtensionRefused(
                "step A finished after background install".to_owned()
            ))
        );
        let invocation_count = std::fs::read_to_string(&invocations)
            .expect("read invocations")
            .lines()
            .count();
        assert_eq!(
            invocation_count, 1,
            "returning to step A must reuse its background install instead of restarting"
        );
    }

    #[cfg(unix)]
    #[test]
    fn detached_background_install_skips_post_install_read_and_deduplicates_holders() {
        use std::os::unix::fs::PermissionsExt;

        struct HomeGuard(Option<std::ffi::OsString>);
        impl Drop for HomeGuard {
            fn drop(&mut self) {
                match &self.0 {
                    Some(prev) => std::env::set_var("HOME", prev),
                    None => std::env::remove_var("HOME"),
                }
            }
        }

        let dir = tempfile::tempdir().expect("temp dir");
        let fake_home = dir.path().join("home");
        std::fs::create_dir_all(&fake_home).expect("create fake home");
        let _home_guard = HomeGuard(std::env::var_os("HOME"));
        std::env::set_var("HOME", &fake_home);

        let csv = dir.path().join("items.csv");
        std::fs::write(&csv, "v\n1\n2\n").expect("write csv");
        let started = dir.path().join("started.flag");
        let release = dir.path().join("release.flag");
        let invocations = dir.path().join("invocations.log");
        let stub_path = dir.path().join("stub-arc");
        let script = format!(
            "#!/usr/bin/env python3\n\
             import json, os, time\n\
             with open({inv:?}, 'a') as f:\n\
             \x20   f.write('1\\n')\n\
             print(json.dumps({{'event':'installing','extension':'fts','source':'core'}}), flush=True)\n\
             open({started:?}, 'w').close()\n\
             deadline = time.time() + 120\n\
             while not os.path.exists({gate:?}) and time.time() < deadline:\n\
             \x20   time.sleep(0.01)\n\
             print(json.dumps({{'event':'ready','extension':'fts','source':'core','status':'installed','pinned':False}}), flush=True)\n\
             print(json.dumps({{'event':'done','ok':True}}), flush=True)\n",
            inv = invocations.to_string_lossy(),
            started = started.to_string_lossy(),
            gate = release.to_string_lossy(),
        );
        std::fs::write(&stub_path, script).expect("write stub");
        let mut perms = std::fs::metadata(&stub_path)
            .expect("stub metadata")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub_path, perms).expect("chmod stub");

        let hooks = PreviewHooks::isolated();
        let mut reads = PreviewReads::default();
        reads.hooks = hooks.clone();
        let ext_config = crate::extensions_ensure::PreviewExtensionConfig {
            protocol_trusted: true,
            edition: crate::edition::Edition::Full,
            coordinator: crate::extensions_ensure::ExtensionEnsureCoordinator::new(),
            ..Default::default()
        };
        let make_req = |step: &str, sql: &str, exts: Vec<&str>| PreviewRequest {
            step: step.to_owned(),
            data: csv.clone(),
            root_table: "items".to_owned(),
            chain: vec![(
                step.to_owned(),
                brightfield_engine::PreviewOp::Statement(sql.to_owned()),
            )],
            fields: [String::new(), String::new()],
            ran: false,
            recorded: true,
            writes_file: false,
            run_key: None,
            shown: Shown::new(),
            extensions: exts
                .into_iter()
                .map(|name| brightfield_engine::PreviewExtensionRequest {
                    name: name.to_owned(),
                    pin_sha256: None,
                })
                .collect(),
            protocol_dir: Some(dir.path().to_path_buf()),
            runner: Some(crate::run::Runner::at(&stub_path)),
            extension_config: ext_config.clone(),
        };

        let req_a1 = make_req(
            "fts_a1",
            "SELECT stem('running', 'english') AS s FROM items",
            vec!["fts"],
        );
        let req_a2 = make_req(
            "fts_a2",
            "SELECT stem('walking', 'english') AS s FROM items",
            vec!["fts"],
        );
        let req_b = make_req("plain_b", "SELECT count(*) AS n FROM items", vec![]);
        let req_c = make_req("plain_c", "SELECT sum(v) AS total FROM items", vec![]);

        let key_a1 = PreviewKey::of(&req_a1, brightfield_engine::PREVIEW_FILE_LIMIT_BYTES);
        let key_a2 = PreviewKey::of(&req_a2, brightfield_engine::PREVIEW_FILE_LIMIT_BYTES);
        let key_b = PreviewKey::of(&req_b, brightfield_engine::PREVIEW_FILE_LIMIT_BYTES);
        let key_c = PreviewKey::of(&req_c, brightfield_engine::PREVIEW_FILE_LIMIT_BYTES);
        let ctx = egui::Context::default();

        // 1. Start A1 and wait until it is actively inside `ensure`.
        let _ = reads.shown(&key_a1, &req_a1, &ctx);
        let a1_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        while !started.exists() {
            assert!(
                std::time::Instant::now() < a1_deadline,
                "A1 stub never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // 2. Visit A2 (same extension list) -> A1 moves to background; wait until
        //    A2 attaches to the shared ensure job.
        let _ = reads.shown(&key_a2, &req_a2, &ctx);
        let a2_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        while !reads
            .in_flight
            .as_ref()
            .is_some_and(InFlightPreview::is_ensuring)
        {
            assert!(
                std::time::Instant::now() < a2_deadline,
                "A2 never entered ensure"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // 3. Visit plain step B -> A2 replaces A1 as the sole background holder
        //    for `["fts"]` and B returns rows immediately.
        let b_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        let mut got_b = false;
        while std::time::Instant::now() < b_deadline {
            if let PreviewShown::Read(read) = reads.shown(&key_b, &req_b, &ctx) {
                assert!(read.is_ok(), "B must succeed");
                got_b = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(got_b, "B never settled");
        assert_eq!(
            reads.background.len(),
            1,
            "duplicate background holders for the same extension list must be deduplicated"
        );
        assert_eq!(reads.background[0].key, key_a2);

        // 4. Return to A2 (clears detached), then navigate to plain step C
        //    (re-detaches A2 before install completes).
        assert!(matches!(
            reads.shown(&key_a2, &req_a2, &ctx),
            PreviewShown::Reading(_)
        ));
        let c_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        let mut got_c = false;
        while std::time::Instant::now() < c_deadline {
            if let PreviewShown::Read(read) = reads.shown(&key_c, &req_c, &ctx) {
                assert!(read.is_ok(), "C must succeed");
                got_c = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(got_c, "C never settled");

        // 5. Hold the preview gate before releasing the stub with `done: ok: true`.
        //    If A2 were still attached and attempted its post-install DuckDB
        //    retry, it would block behind `hooks.held` until timeout; because A2
        //    was re-detached when visiting C, it skips the gate, sends
        //    `PreviewWorkerMsg::Detached`, and drains cleanly with `lost == None`.
        hooks.held.store(true, std::sync::atomic::Ordering::SeqCst);
        std::fs::write(&release, "go").expect("release stub");
        let drain_deadline = std::time::Instant::now() + EXTENSION_PREVIEW_WAIT;
        while !reads.background.is_empty() {
            reads.poll(&ctx, Some(&key_c));
            assert!(
                std::time::Instant::now() < drain_deadline,
                "detached background worker entered the held preview gate instead of skipping retry"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        hooks.held.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(reads.lost.is_none(), "detached exit must not mark lost");
        assert!(!reads.is_kept(&key_a1));
        assert!(!reads.is_kept(&key_a2));
        assert!(reads.is_kept(&key_b));
        assert!(reads.is_kept(&key_c));
        assert_eq!(
            std::fs::read_to_string(&invocations)
                .expect("read invocations")
                .lines()
                .count(),
            1,
            "shared arc child must run only once"
        );
    }

    #[test]
    fn on_screen_counts_partially_clipped_columns_and_ignores_bare_slivers() {
        let cell = |left: f32, width: f32| {
            egui::Rect::from_min_size(egui::pos2(left, 0.0), egui::vec2(width, 40.0))
        };
        let make = |columns: usize, viewport_w: f32, widths: &[f32]| {
            let viewport =
                egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(viewport_w, 40.0));
            let mut x = 0.0;
            let header_cells = widths
                .iter()
                .enumerate()
                .map(|(idx, &w)| {
                    let rect = cell(x, w);
                    x += w;
                    (idx, rect, viewport.intersect(rect))
                })
                .collect();
            TableDrawn {
                header_cells,
                columns,
                ..TableDrawn::default()
            }
        };

        // Empty table reports zero visible columns and nothing off screen.
        let empty = TableDrawn::default();
        assert_eq!(empty.on_screen(), 0);
        assert!(!empty.some_column_is_off_screen());

        // One wide column overflowing a narrower viewport still counts as 1 of 10, never 0 of 10.
        let one_overflowing = make(10, 200.0, &[240.0, 120.0, 120.0]);
        assert_eq!(one_overflowing.on_screen(), 1);
        assert!(one_overflowing.some_column_is_off_screen());

        // Two drawn columns (one whole, second partially clipped) report 2 of 14, not 1 of 14.
        let two_drawn = make(14, 300.0, &[96.0, 240.0, 120.0, 120.0]);
        assert_eq!(two_drawn.on_screen(), 2);
        assert!(two_drawn.some_column_is_off_screen());

        // Four-column grid where all 4 columns are visible with 8 pt of the 4th column's right
        // padding clipped reports 4 of 4 (nothing off screen).
        let four_visible = make(4, 680.0, &[180.0, 180.0, 200.0, 128.0]);
        assert_eq!(four_visible.on_screen(), 4);
        assert!(!four_visible.some_column_is_off_screen());

        // A bare 6 pt sliver of leading padding at the right edge does not count as visible.
        let bare_sliver = make(4, 566.0, &[180.0, 180.0, 200.0, 128.0]);
        assert_eq!(bare_sliver.on_screen(), 3);
        assert!(bare_sliver.some_column_is_off_screen());

        // A 4-column table whose last 240 pt column exposes only 40 pt (200 pt clipped) keeps
        // the off-screen readout active so the reader knows sideways scrolling is needed.
        let mostly_clipped = make(4, 400.0, &[120.0, 120.0, 120.0, 240.0]);
        assert_eq!(mostly_clipped.on_screen(), 3);
        assert!(mostly_clipped.some_column_is_off_screen());

        // A column scrolled mostly off the left edge (40 of 240 pt left) is not counted either.
        let viewport = egui::Rect::from_min_size(egui::pos2(200.0, 0.0), egui::vec2(400.0, 40.0));
        let scrolled_left = TableDrawn {
            header_cells: vec![
                (0, cell(0.0, 240.0), viewport.intersect(cell(0.0, 240.0))),
                (
                    1,
                    cell(240.0, 120.0),
                    viewport.intersect(cell(240.0, 120.0)),
                ),
                (
                    2,
                    cell(360.0, 120.0),
                    viewport.intersect(cell(360.0, 120.0)),
                ),
                (
                    3,
                    cell(480.0, 120.0),
                    viewport.intersect(cell(480.0, 120.0)),
                ),
            ],
            columns: 4,
            ..TableDrawn::default()
        };
        assert_eq!(scrolled_left.on_screen(), 3);
        assert!(scrolled_left.some_column_is_off_screen());

        // Even in a tiny viewport narrower than min_column_width(), a painted column reports 1.
        let tiny_viewport = make(10, 12.0, &[120.0, 120.0]);
        assert_eq!(tiny_viewport.on_screen(), 1);
        assert!(tiny_viewport.some_column_is_off_screen());
    }

    #[test]
    fn measure_content_widths_matches_naive_layout_no_wrap() {
        struct MixedSource {
            columns: Vec<GridColumn>,
            rows: Vec<Vec<CellText>>,
        }

        impl RowSource for MixedSource {
            fn prepare(&mut self, _visible: Range<u64>) {}
            fn total_rows(&self) -> u64 {
                self.rows.len() as u64
            }
            fn columns(&self) -> &[GridColumn] {
                &self.columns
            }
            fn cell_text(&self, row: u64, col: usize) -> Option<CellText> {
                self.cell_ref(row, col).cloned()
            }
            fn cell_ref(&self, row: u64, col: usize) -> Option<&CellText> {
                self.rows.get(usize::try_from(row).ok()?)?.get(col)
            }
        }

        let col = |name: &str, numeric: bool, unit: Option<&str>| GridColumn {
            name: name.to_owned(),
            numeric,
            unit: unit.map(str::to_owned),
            storage: None,
        };
        let columns = vec![
            col("id", true, None),
            col("very_long_column_header_name", false, None),
            col("free_text", false, None),
            col("missing_token", false, None),
            col("rate", true, Some("%")),
            col("currency_utf8", true, Some("£")),
            col("complex_text", false, None),
            col("kerning_mix", false, None),
        ];
        let mut exact_rate = CellText::numeric("45%");
        exact_rate.exact = Some("0.451234567890123".to_owned());
        let rows = vec![
            vec![
                CellText::numeric("1"),
                CellText::text("a"),
                CellText::text("short"),
                CellText::sentinel("N/A"),
                exact_rate.clone(),
                CellText::numeric("(£1,234.56)"),
                CellText::text("line1\nlonger second line"),
                CellText::text("AVAVAVAVAV"),
            ],
            vec![
                CellText::numeric("999999"),
                CellText::text("b"),
                CellText::text(
                    "An exceptionally long free-text description that must clamp at the natural width ceiling",
                ),
                CellText::sentinel("\\N"),
                CellText::numeric("5%"),
                CellText::text("São Paulo — München"),
                CellText::text("tab\tseparated"),
                CellText::text("AVAVAVAVAV"),
            ],
            vec![
                CellText::numeric("42"),
                CellText::text("c"),
                CellText::text("medium"),
                CellText::text("ok"),
                CellText::numeric("12%"),
                CellText::numeric("€9,876.54"),
                CellText::text("العربية"),
                CellText::text("AVAVAVAVAV"),
            ],
            vec![
                CellText::numeric("7"),
                CellText::text("d"),
                CellText::text("tiny"),
                CellText::text("x"),
                CellText::numeric("3%"),
                CellText::numeric("£5.00"),
                CellText::text("plain"),
                CellText::text("AVAVAVAVAV"),
            ],
            vec![
                CellText::numeric("8"),
                CellText::text("e"),
                CellText::text("tiny"),
                CellText::text("y"),
                CellText::numeric("4%"),
                CellText::numeric("£6.00"),
                CellText::text("plain"),
                CellText::text("WWWWWWWW"),
            ],
        ];
        let source = MixedSource { columns, rows };
        let ctx = egui::Context::default();
        crate::design::apply(&ctx, Mode::Light);
        let pad_x = control::binding(spacing::ROW_DENSE).pad_x;

        for stored in [false, true] {
            let mut fast = Vec::new();
            let mut naive = Vec::new();
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                fast = measure_content_widths(ui, &source, pad_x, stored);
                let font = cell_font();
                let width_of = |text: &str| {
                    ui.painter()
                        .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
                        .size()
                        .x
                };
                naive = source
                    .columns()
                    .iter()
                    .map(|c| width_of(&c.header_text_shown(stored)))
                    .collect();
                for row in source.held_rows() {
                    for (c, width) in naive.iter_mut().enumerate() {
                        if let Some(cell) = source.cell_text(row, c) {
                            let mut w = width_of(cell.drawn(stored));
                            if cell.ink == CellInk::Sentinel {
                                w += 2.0 * spacing::SPACE_2;
                            }
                            *width = width.max(w);
                        }
                    }
                }
                for width in &mut naive {
                    *width = 2.0f32
                        .mul_add(pad_x, *width)
                        .clamp(min_column_width(), NATURAL_MAX_COLUMN_WIDTH);
                }
            });
            assert_eq!(fast.len(), naive.len());
            for (c, (&got, &want)) in fast.iter().zip(&naive).enumerate() {
                assert!(
                    (got - want).abs() <= 0.5,
                    "column {} (stored={stored}): fast={got} vs naive={want}",
                    source.columns[c].name
                );
            }
            // The free-text column clamps cleanly to NATURAL_MAX_COLUMN_WIDTH.
            assert!(
                (fast[2] - NATURAL_MAX_COLUMN_WIDTH).abs() < 0.01,
                "free_text should hit ceiling, got {}",
                fast[2]
            );
        }
    }
}
