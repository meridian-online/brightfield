//! Spec → composited Vello scene (framework-free).
//!
//! A focused port of the app's `build_everything` plot-composition path, using
//! only the framework-free crates (`brightfield-spec` / `-engine` / `-sql` /
//! `-render`). It parses a Mosaic spec, executes each mark's query on the
//! engine, builds one Vello scene per plot (its own axes/scales/legend, titles
//! and axis insets resolved via the same public helpers the app uses), and
//! composites them into a single dashboard scene the egui host presents.
//!
//! Scope for the loop-first phase: projection / highlight are NOT ported (the
//! golden `dashboard.yaml` and the simple examples do not exercise them). A
//! plot's `colorDomain` and `colorRange` are ported for its dot and hexbin
//! marks: the ends of a number ramp, the order of a string column's categories
//! and the colours both draw in. A line, an area, a bar, a rectangle, a cell or
//! text takes the categories and colours they write for a categorical colour
//! scale and leaves a fill ramp alone; a line split by a number `stroke` column
//! takes them all on its stroke ramp. A plot's `colorScale: quantize` with
//! `colorN` cuts a dot's or hexbin's number ramp into steps.
//! Standalone-legend relocation is ported for one placement: a colour
//! legend under the plot it is for in a `vconcat` is drawn in the band the layout
//! reserved for it ([`PlotHandle::legend_below`]). A standalone legend placed
//! any other way is drawn at the plot's right, in a band the plot gives up out
//! of its own box ([`PlotHandle::legend_right`]). A plot's `colorScheme` is ported:
//! it reaches the ramps of its dot, raster, heatmap, cell, hexbin and geo marks,
//! and so their legend. Each mark
//! draws EVERY materialised chunk — its result batches are assembled into one
//! drawable batch via [`assemble_batches`](brightfield_engine::assemble_batches), so a row-per-mark chart wider than a
//! single ~2048-row chunk draws all its rows, and an assembly that cannot
//! proceed fails loudly by name rather than silently drawing the first chunk.

mod compose;
mod density_notes;
mod frame_shape;
mod handles;
mod highlight;
mod live;
mod ramp_notes;
mod reshape;
mod scale_notes;
pub mod tips;

use std::path::{Path, PathBuf};

use brightfield_conformance::LoadDiagnostics;
use brightfield_engine::coordinator::Interaction;
use brightfield_engine::{Engine, RowsAudience, Session};
use brightfield_spec::analysis::{analyse_spec, BrushKind, ChannelField, ComponentPath, PanAxes};
use brightfield_spec::ast::{declared_table, Mark, MarkData};
use brightfield_spec::layout::Rect;
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::{parse_spec, parse_spec_path, Format, ParseOutput, Spec};
use brightfield_sql::collect_marks;
use brightfield_sql::ir::SampleRate;
use brightfield_workbench::subject::RunState;
use vello::Scene;

use crate::design::Mode;
use crate::pictures::PictureStore;
pub(crate) use compose::page_has_no_charts;
use compose::{
    compose_from_results, marks_beyond_frame, resolved_sample, rows_without_selection,
    unsampled_facts, ComposeInputs,
};
pub use handles::{
    units_per_pixel, AxisHit, AxisPart, HoverKind, HoverLayer, PlotHandle, ShapeLayer,
};
pub(crate) use live::{hero_placements, mini_hero_placements, opening_placements};
pub use live::{
    view_extent_of, LiveDashboard, PlotPins, PlotPlacement, UnsampledDashboard, ViewExtents,
};

/// **The most times composing a dashboard's first screen reads the data
/// file** — whatever the file, and whatever the tile count.
///
/// Zero, and it is zero rather than small for a reason worth stating: a
/// composition that read the file *once* would still read it once per tile
/// the moment somebody added a statement, because "once" does not say where
/// the once comes from. `data_file::open` reads the file into a
/// session-scoped table before the first composition, so a tile's query scans
/// memory and the composition touches the file at no leaf of any plan — see
/// [`brightfield_engine::Session::materialise_source`].
///
/// **This is not a bound on statements or on leaves.** The composition still
/// issues one query per tile and the status band's two counts beside them,
/// and their plans still have leaves; what those leaves read is a table this
/// session built. `ScanTally::file_reads` is the number, `ScanTally::scans`
/// is the other one, and
/// `composing_a_wide_dashboard_reads_the_file_no_more_often_than_a_narrow_one`
/// in the open-scan harness is what holds them apart.
///
/// A file that was not copied is not bounded by this, and the harness does not
/// measure it there. Two branches leave a file uncopied: one too large on disk
/// to attempt ([`crate::data_file::MATERIALISE_UNDER_BYTES`]) and one whose
/// table would not fit the memory budget
/// ([`crate::data_file::MATERIALISE_BUDGET_BYTES`]).
pub const COMPOSITION_FILE_READS: u32 = 0;

/// How an interval brush writes a continuous axis's bounds into a
/// [`brightfield_engine::SqlPredicate::Interval`].
///
/// Read from the Arrow schema of the mark that draws the axis rather than from
/// [`brightfield_render::scale::Scale::Time`] alone: a drawn time scale does
/// not say whether the column carries a time zone (`TIMESTAMPTZ` versus naive
/// `TIMESTAMP` or `DATE`), and a plot panned past its rows draws a
/// [`brightfield_render::scale::Scale::Linear`] whose domain is still
/// microseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AxisBound {
    /// A numeric axis (`ScalarValue::Float`).
    #[default]
    Number,
    /// A temporal axis whose bounds are microseconds: naive
    /// (`make_timestamp(us)`) when `zoned` is `false` (`DATE`, `TIMESTAMP`),
    /// or UTC (`ScalarValue::TimestampTzMicros`, written as text with its
    /// `+00` offset rather than `AT TIME ZONE`, which needs the `icu`
    /// extension) when `zoned` is `true` (`TIMESTAMPTZ`).
    Time {
        /// Whether the column carries a time zone (`TIMESTAMPTZ`).
        zoned: bool,
    },
}

/// A plot's declared interaction, resolved from the spec's brushable-interactor
/// analysis to exactly what the coordinator seam consumes: which selection the
/// gesture writes, as which contributor, over which columns.
#[derive(Clone, Debug)]
pub struct GestureBinding {
    /// The selection name the gesture writes to (`as: $brush` → `"brush"`).
    pub selection: String,
    /// The name the gesture's clause is held under, which also says what it
    /// spares under a crossfilter ([`brightfield_spec::contributor`]). Carried,
    /// never re-derived.
    pub contributor: ComponentPath,
    /// Which gesture the interactor declared (interval axes / point toggle).
    pub kind: BrushKind,
    /// The x channel's field — a column, or a binned expression — when the
    /// marks the interactor acts on name one.
    pub x_field: Option<ChannelField>,
    /// The y channel's field, when those marks name one.
    pub y_field: Option<ChannelField>,
    /// How `x_field`'s interval bounds are written, read from the mark's Arrow
    /// schema.
    pub x_bound: AxisBound,
    /// How `y_field`'s interval bounds are written, read from the mark's Arrow
    /// schema.
    pub y_bound: AxisBound,
    /// The drawn marks a click, a hover or a region picks from. `None` for a
    /// brush and for a click on a shape.
    pub pick: Option<crate::pick::Pick>,
}

/// A plot's declared pan or pan-and-zoom interactor, resolved with its axes'
/// column types so the shell can publish interval clauses in the column's own
/// units and keep linked plots in step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanZoomBinding {
    /// The contributor name this interactor publishes clauses under.
    pub contributor: ComponentPath,
    /// Which axes this interactor moves (`pan`, `panX`, `panY`, `panZoom`,
    /// `panZoomX`, `panZoomY`).
    pub axes: PanAxes,
    /// Whether wheel zoom is allowed in addition to drag panning.
    pub zoom: bool,
    /// Selection name bound to `x:` (e.g. `x: $xs` → `Some("xs")`).
    pub x_selection: Option<String>,
    /// Selection name bound to `y:` (e.g. `y: $ys` → `Some("ys")`).
    pub y_selection: Option<String>,
    /// Field published on `x` (`xfield:` if given, else the mark's `x` channel).
    pub x_field: Option<ChannelField>,
    /// Field published on `y` (`yfield:` if given, else the mark's `y` channel).
    pub y_field: Option<ChannelField>,
    /// How `x_field`'s interval bounds are written, read from the mark's Arrow
    /// schema.
    pub x_bound: AxisBound,
    /// How `y_field`'s interval bounds are written, read from the mark's Arrow
    /// schema.
    pub y_bound: AxisBound,
    /// The plot's own drawn x column (from the nearest prior mark), for
    /// navigation extent pushdown on this plot.
    pub plot_x_column: Option<String>,
    /// The plot's own drawn y column (from the nearest prior mark), for
    /// navigation extent pushdown on this plot.
    pub plot_y_column: Option<String>,
}

/// One spec-declared scalar parameter with a slider widget behind it: what the
/// controls rail binds instead of its worked example, when the spec declares
/// anything to bind.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamControl {
    /// The parameter name (`$threshold` → `"threshold"`).
    pub name: String,
    /// Its current value.
    pub value: f64,
    /// Slider minimum, from the input widget's `min:` (0 when unstated).
    pub min: f64,
    /// Slider maximum, from the input widget's `max:` (1 when unstated).
    pub max: f64,
    /// Slider step, from the input widget's `step:` (`None` = continuous).
    pub step: Option<f64>,
}

/// One spec-declared **interval slider**: a single-handle widget whose value is
/// the moving end of an interval pushed into a named *selection*, rather than a
/// scalar written into a param.
///
/// The vendored upstream corpus declares it as ONE node carrying BOTH
/// discriminators — `input: slider` for the widget, `select: …` for what the
/// widget writes — plus `column:` naming the column the interval is over. This
/// crate's component discriminator tests `select` before `input`, so such a
/// node parses as an [`Interactor`](brightfield_spec::ast::Component::Interactor)
/// and can never reach the scalar-param collector, which matches
/// [`Input`](brightfield_spec::ast::Component::Input) only. That is why this is
/// a second control type collected on the interactor side, not a widened
/// `ParamControl`.
///
/// The collection itself lives in the spec crate
/// ([`build_interval_sliders`](brightfield_spec::analysis::build_interval_sliders));
/// this type is the rail's view of it. It used to be collected here, and the
/// cost was that spec analysis could not see a slider's `column:` — so the
/// cross-filter column check, derived from plot channels, never looked at it.
///
/// **Deviation from the upstream node, deliberately.** Upstream writes
/// `select: interval`. In this build `interval` is registered Unimplemented —
/// in the plot-brush position nothing consumes it — so a spec declaring it
/// draws a "Cannot show" banner, and promoting the name to Implemented to
/// silence the banner would publish a capability the brush position does not
/// have. The shipped example therefore declares `intervalX`, which is already
/// Implemented and already maps to a real brush kind. The axis letter is inert
/// here: a slider's interval is over the column `column:` names, not over a
/// plotted axis.
#[derive(Clone, Debug, PartialEq)]
pub struct IntervalControl {
    /// The selection this slider contributes to (`as: $window` → `"window"`).
    pub selection: String,
    /// The column the pushed interval is over (`column: elapsed`).
    pub column: String,
    /// The contributor identity crossfilter self-exclusion compares against.
    ///
    /// A standalone slider has **no plot of its own**, so unlike a brush it
    /// cannot borrow a parent plot's path — and it must not, because a slider
    /// with no picture has no picture to spare: it has to filter *every*
    /// subscriber, including a plot that declares it as a child. The path is
    /// therefore synthetic — the widget's own position with an `input[slider]`
    /// leaf — and the leaf is what makes it safe: the engine compares this
    /// string RAW against
    /// [`plot_node_path`](brightfield_spec::analysis::plot_node_path) of each
    /// subscriber mark, and that function's output always ends at a `/plot[i]`
    /// boundary (or at a `/mark[…]` leaf), so it can never equal a path ending
    /// `/input[slider]`.
    ///
    /// Held by `a_plot_that_declares_the_slider_is_still_filtered_by_it`, and
    /// by that one specifically. The structural sibling
    /// (`an_interval_sliders_contributor_matches_no_plot_in_the_spec`) reads
    /// like the guard and is not: give this field `plot_node_path(path)` —
    /// which is exactly what a brush legitimately does — and the structural
    /// test stays GREEN, because in the shipped example the slider and the
    /// plot differ by accident of layout and collide with nothing. Only the
    /// behavioural test, over a plot that declares the slider as its own
    /// child, goes red. Name the test that fails, not the one that looks
    /// like it would.
    pub contributor: ComponentPath,
    /// The widget's `label:`, when it declared one. The rail falls back to the
    /// selection name.
    pub label: Option<String>,
    /// The interval's FIXED end, from the widget's `min:` — a slider's value is
    /// one bound, so the other has to come from the declared range.
    pub min: f64,
    /// The widget's `max:` — the top of the handle's travel.
    pub max: f64,
    /// The widget's `step:` (`None` = continuous).
    pub step: Option<f64>,
    /// The handle's value as the spec declared it (`value:`, defaulting to
    /// `max:` — the whole range admitted, which is what an untouched slider
    /// should mean).
    pub value: f64,
    /// `true` when `select: point` (equality predicate), `false` for interval.
    pub is_point: bool,
}

impl IntervalControl {
    /// The stable key this control's UI-owned drag state is filed under. The
    /// contributor path is already unique per widget, so it is the key.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.contributor.0
    }

    /// Resting handle value when no selection clause is held: the upper bound
    /// for interval sliders (all rows admitted), or the declared/default value
    /// for `select: point` sliders.
    #[must_use]
    pub fn resting_default(&self) -> f64 {
        let (lo, hi) = (self.min.min(self.max), self.min.max(self.max));
        if self.is_point {
            self.value.clamp(lo, hi)
        } else {
            self.max.clamp(lo, hi)
        }
    }

    /// The clause this slider means at `value` — `[min, value]` for an interval
    /// slider, or `column = value` for a `select: point` slider.
    #[must_use]
    pub fn predicate(&self, value: f64) -> brightfield_engine::SqlPredicate {
        let quoted = crate::sql_ident::quote(&self.column);
        if self.is_point {
            brightfield_engine::SqlPredicate::Point {
                column: quoted,
                values: vec![brightfield_sql::ir::ScalarValue::Float(value)],
                meta: None,
            }
        } else {
            brightfield_engine::SqlPredicate::Interval {
                column: quoted,
                lo: brightfield_sql::ir::ScalarValue::Float(self.min),
                hi: brightfield_sql::ir::ScalarValue::Float(value),
                meta: None,
            }
        }
    }

    /// The whole interaction this slider means at `value`.
    #[must_use]
    pub fn interaction(&self, value: f64) -> Interaction {
        Interaction::Select {
            name: self.selection.clone(),
            contributor: self.contributor.clone(),
            predicate: self.predicate(value),
        }
    }
}

/// One composited dashboard ready to present: the merged Vello scene, its
/// logical bounding size, and the spec's declared title (for the window chrome).
pub struct Composed {
    /// The single composited Vello scene (all plots placed on the page plane).
    pub scene: Scene,
    /// [`Self::scene`] before the overlays a live dashboard draws over it (the
    /// dense regions and the committed selections), when a live dashboard
    /// composed it. [`LiveDashboard::reink`] draws the overlays again over a
    /// copy of it, so a region answer that lands changes the page without the
    /// marks being queried and composed again.
    pub(crate) bare: Option<Scene>,
    /// Dashboard width in logical pixels.
    pub width: u32,
    /// Dashboard height in logical pixels.
    pub height: u32,
    /// The spec's `meta.title`, if declared.
    pub title: Option<String>,
    /// The spec's `meta.description`, if declared.
    pub description: Option<String>,
    /// The placed plots, with the scales and gesture bindings each was
    /// composed against. Empty for [`Composed::empty`] and for a page with no
    /// charts. A plot the placements skip stays here as a zero-sized handle.
    pub plots: Vec<PlotHandle>,
    /// The spec's slider-backed scalar params, for the controls rail.
    pub params: Vec<ParamControl>,
    /// The spec's interval sliders — the selection-writing half of the rail.
    pub intervals: Vec<IntervalControl>,
    /// Composition-level page inputs placed by layout (`menu`, `slider`,
    /// `search`, `table`), with their page-space bounding rects.
    pub page_inputs: Vec<brightfield_spec::layout::PlacedInput>,
    /// What the load of this spec had to SAY: the parts of it brightfield
    /// cannot draw, and every warning the parse and the analysis produced.
    ///
    /// It rides on the composition because the composition is what the window
    /// receives, and a diagnostic that arrives separately from the picture it
    /// is about is a diagnostic that arrives at the wrong time. Empty for a
    /// spec that renders whole — which is most of them, and is why a surface
    /// can draw this unconditionally without becoming noise.
    pub diagnostics: LoadDiagnostics,
    /// The run-state of materialised data this preview shows, when it shows
    /// any — the honesty channel at the preview surface.
    ///
    /// `None` means the preview makes **no currency claim**: the compose
    /// paths in this module set `None` because they execute their queries
    /// live for this very composition (nothing previewed here outlived an
    /// edit). A caller whose spec reads output materialised by a pipeline
    /// run annotates via [`Composed::with_run_state`], **ingesting** the
    /// state from that run's contract — it is never computed here.
    ///
    /// The render is [`Composed::run_state_line`]: minimal but real, so an
    /// annotated stale preview is never presented bare. Fuller status chrome
    /// arrives with the chart-side status work and must consume this same
    /// vocabulary rather than define a second one.
    pub run_state: Option<RunState>,
    /// The marks whose query the engine REFUSED for this composition — empty
    /// for every composition that ran whole, which is nearly all of them.
    ///
    /// A mark whose query fails is dropped from the picture and the rest of
    /// the dashboard still draws, which is the right posture: one bad mark
    /// must not take a window down. What was missing is the other half. The
    /// drop went to stderr and nowhere else, so the visible result of, say, an
    /// interval slider naming a column its source does not have was a chart
    /// that emptied itself under a handle that claimed to be filtering it —
    /// indistinguishable, on screen, from a filter that matched no rows.
    ///
    /// It rides on the composition for the reason [`Self::diagnostics`] does:
    /// a diagnostic that arrives separately from the picture it is about
    /// arrives at the wrong time.
    pub mark_faults: Vec<MarkFault>,
    /// **The legends that stand on the page in boxes of their own**: those of
    /// each plot that holds legends and no mark, which the composition places
    /// no chart for, and so no band beside one. Each is drawn into its box by
    /// [`crate::legend::draw_page_legends`], with what it shows read from the
    /// plot's own keys. Empty on a generated dashboard.
    pub page_legends: Vec<crate::legend::PageLegend>,
    /// **The legends that publish**: each legend of the file that names a
    /// selection, with what that selection held of the legend's column when
    /// this page was composed. The legends are drawn from it (the rows not
    /// chosen dimmed, the brushed range on the ramp) and a click or a drag on
    /// one is resolved against it, so what is drawn and what a pointer does
    /// read one record. Empty for a page composed with no session behind it,
    /// where nothing can be published.
    pub legend_acts: Vec<crate::legend::LegendAct>,
    /// **The mode this picture's ink was resolved in.** The colours in
    /// [`Self::scene`] — the chart surface, the grid, the axes, the marks, the
    /// legend — came from this mode's tokens, and the scene is a finished
    /// raster-ready object that cannot be re-inked in place.
    /// `no_light_paint_reaches_the_dark_canvas` in `brightfield-render`'s
    /// `tests/dark_canvas.rs` is what holds the enumeration.
    ///
    /// It rides on the composition because a surface that draws the scene knows
    /// which mode the WINDOW is in and, without this, has no way to tell
    /// whether the picture it is about to paint agrees. That is the whole of
    /// the defect: the chart raster's cache key already carried `dark`, so a
    /// theme switch re-rastered — the same light scene, onto a differently
    /// toned base.
    ///
    /// [`crate::app::ChartDoc::set_mode`] is the reader: it re-presents through
    /// the live session when this disagrees with the mode in force, and the
    /// crate-private `ChartDoc::present` calls it before it rasters.
    pub mode: Mode,
    /// How many of the table's rows are currently selected, against the
    /// table's own total — both counted by the engine, never by measuring a
    /// batch this composition already fetched. `None` when the spec has no
    /// ghost/subset device for `ghost_subset_marks` to find (a hand-authored
    /// plot with one layer, say), which is the honest answer: there is no
    /// predicate seam here to read a count off.
    pub rows: Option<RowCount>,
    /// Internal per-tile query and compose timing breakdown from the pass that
    /// built this dashboard. While [`LiveDashboard::present`] executes and
    /// composes tiles synchronously before returning one scene,
    /// `first_tile_ms` equals `all_tiles_ms`; these fields report individual
    /// tile durations inside that pass.
    pub timings: ComposeTimings,
}

/// Internal timing breakdown for one tile inside a single composition pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TileTiming {
    /// Component path of the placed plot (e.g. `root/hconcat[0]/plot[0]`).
    pub tile_id: String,
    /// Sum of mark-query execution durations for this tile's marks, ms.
    pub query_ms: f64,
    /// Vello scene composition duration for this tile, ms.
    pub compose_ms: f64,
    /// Total internal duration (`query_ms + compose_ms`) for this tile, ms.
    pub total_ms: f64,
}

/// Per-tile internal timing telemetry collected during one composition pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComposeTimings {
    /// Internal time (query + compose) for tile 0 (`0.0` when there are no tiles).
    pub tile_0_internal_ms: f64,
    /// Slowest single tile's internal time (query + compose), ms.
    pub worst_tile_ms: f64,
    /// Plot component path of the slowest tile (empty when there are no tiles).
    pub worst_tile_id: String,
    /// Per-tile timings in placed-plot order.
    pub per_tile: Vec<TileTiming>,
    /// Total DuckDB query phase duration for the enclosing `present` or `apply`
    /// call (mark queries, automatic sample estimation on settled navigation,
    /// unsampled facts, and status row counts), ms.
    pub duckdb_query_ms: f64,
    /// Total scene composition duration for the enclosing `present` or `apply`
    /// call (Arrow batch assembly, layout, scale/axis build, Vello scene
    /// encoding, and overlays), ms.
    pub compose_ms: f64,
}

/// The status band's row count: how many of [`Self::total`] the current
/// selection state admits.
///
/// Both counted the SAME way [`brightfield_engine::Session::step_rows_count`]
/// counts a mark's step — `count(*)` over the exact SQL that mark's own rows
/// query runs, not a client-side count of a fetched batch — the test
/// `computing_the_row_count_fetches_no_full_table_result` holds that. So this
/// reads the same predicate a brush pushed rather than a second compilation
/// of it. See `compute_row_count` (this module) for where the two marks come
/// from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowCount {
    /// Rows the current selection state admits — the count under the ghost
    /// device's subset layer (`filterBy: $sel`), which is the compiled
    /// predicate a brush pushed.
    pub selected: u64,
    /// The table's own total — the count under the same device's ghost layer,
    /// which never narrows. Read from the engine, not from a file's own
    /// metadata: a Parquet's row-group header can be stale or absent, and this
    /// is the number DuckDB itself just counted.
    pub total: u64,
}

/// The table a mark's `from` reads now: the live session's current parameter
/// value when a session is in scope, or the value declared in `params`
/// otherwise.
pub(super) fn resolved_table<'a>(
    source: &'a str,
    session: Option<&'a Session>,
    params: &'a indexmap::IndexMap<String, brightfield_spec::ast::ParamNode>,
) -> &'a str {
    session.map_or_else(
        || declared_table(source, params),
        |session| session.table_read(source),
    )
}

/// **The fault a map says when its table has no outlines and no key to a table of them**, in
/// place of DuckDB's missing-column error, or `None` for any other fault
/// (`a_choropleth_whose_join_lost_its_relationship_says_so`).
///
/// A country join holds each row's code and no outline: a map over it takes each outline from the
/// countries through the relationship the Protocol's model records
/// ([`crate::boundaries::geometry_keys`]). With that relationship gone, or the model unreadable,
/// the layer would read an outline column the table does not have.
fn unkeyed_outline_fault(
    mark: &brightfield_spec::ast::Mark,
    params: &indexmap::IndexMap<String, brightfield_spec::ast::ParamNode>,
    session: Option<&Session>,
    error: &str,
) -> Option<String> {
    if mark.kind != MarkKind::Geo {
        return None;
    }
    let Some(MarkData::From { source, .. }) = &mark.data else {
        return None;
    };
    let table = resolved_table(source, session, params);
    if session.is_some_and(|s| s.geometry_keys().contains_key(table)) {
        return None;
    }
    let column = brightfield_spec::layout::resolve_geometry_column(mark);
    let missing = error.contains(&format!("\"{column}\"")) && error.contains("not found");
    missing.then(|| {
        format!(
            "{table} has no column {column} of outlines, and the Protocol's model records no \
             relationship from {table} to a table of shapes such as {countries}, so the map has \
             no outlines to draw; choose the choropleth again to record it",
            countries = crate::boundaries::COUNTRIES
        )
    })
}

/// One mark the engine would not run, and what it said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkFault {
    /// The mark's index in the spec's mark order.
    pub mark: usize,
    /// The engine's own words — for a cross-filter onto a column the source
    /// does not expose, DuckDB's binder names the column and lists the ones
    /// that exist, which is the whole of what an author needs.
    pub message: String,
    /// Whether `message` is Brightfield's own sentence in place of the
    /// engine's, which a banner says whole.
    pub own: bool,
}

impl std::fmt::Display for MarkFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mark {} did not run: {}", self.mark, self.message)
    }
}

impl Composed {
    /// A dashboard with no plots on it: an empty scene, no area, no title.
    ///
    /// [`compose_spec`] does not produce this: it returns `Err` when it lays
    /// plots out and draws no mark, a dashboard's size is the union of its
    /// placed plots' rects, and a page with no charts is a blank page of one
    /// pixel, so a success has area. This exists for
    /// [`brightfield_workbench::audit`], which constructs every pane of a view
    /// and asks it what it shows over a document with nothing in it, and so
    /// needs "nothing in it" to be a value that can be built without a spec, a
    /// device or a window.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            scene: Scene::new(),
            bare: None,
            width: 0,
            height: 0,
            title: None,
            description: None,
            plots: Vec::new(),
            params: Vec::new(),
            intervals: Vec::new(),
            page_inputs: Vec::new(),
            diagnostics: LoadDiagnostics::default(),
            run_state: None,
            mark_faults: Vec::new(),
            page_legends: Vec::new(),
            legend_acts: Vec::new(),
            mode: Mode::Light,
            rows: None,
            timings: ComposeTimings::default(),
        }
    }

    /// Attach what the load of this spec had to say. Consumes and returns
    /// `self` for the reason [`Composed::with_run_state`] does: the
    /// attachment happens at the compose call site rather than as a mutation
    /// something else can forget to make.
    ///
    /// What the composition itself found (a tick format on an axis of the
    /// other kind, known only once the data has typed the axes) is kept and put
    /// after the load's, so attaching the load's diagnostics does not drop it.
    #[must_use]
    pub fn with_diagnostics(mut self, diagnostics: LoadDiagnostics) -> Self {
        self.diagnostics = diagnostics.merged(std::mem::take(&mut self.diagnostics));
        self
    }

    /// Attach the status band's row count. Consumes and returns `self` for the
    /// reason [`Composed::with_diagnostics`] does: the compose call site is
    /// where the `Session` `compute_row_count` needs is still in scope, so
    /// the attachment has to happen there rather than as a mutation something
    /// else could forget to make.
    #[must_use]
    pub fn with_row_count(mut self, rows: Option<RowCount>) -> Self {
        self.rows = rows;
        self
    }

    /// Annotate this preview with the run-state of the materialised data it
    /// shows, read off the run's contract by the caller. Consumes and returns
    /// `self` so the annotation happens at the compose call site, not as a
    /// mutation something else can forget to make.
    #[must_use]
    pub fn with_run_state(mut self, state: RunState) -> Self {
        self.run_state = Some(state);
        self
    }

    /// The one-line run-state banner this preview draws, when it previews
    /// materialised run output at all. `None` for a live-queried dashboard —
    /// no claim is made, so no label is owed.
    ///
    /// The words and tone come from the workbench vocabulary
    /// ([`RunState::label`] / [`RunState::gloss`]), so a stale preview here
    /// and a stale step in the inspector say it the same way — and a preview
    /// annotated stale can never render the fresh line.
    #[must_use]
    pub fn run_state_line(&self) -> Option<String> {
        self.run_state
            .map(|s| format!("data {}: {}", s.label(), s.gloss()))
    }
}

/// Run a Mosaic spec at `spec_path` through parse → analyse → engine → execute →
/// per-plot scene → composite, returning the [`Composed`] dashboard.
///
/// # Errors
///
/// Returns a human-readable message if any pipeline stage fails or no mark
/// renders.
pub fn compose_spec(spec_path: &str) -> Result<Composed, String> {
    compose_spec_sampled(spec_path, None)
}

/// [`compose_spec`] with the ink resolved for `mode`.
///
/// The one-shot composition is the path with no session behind it — the capture
/// tiers and the pixel baselines — so it is the path that cannot be re-inked
/// later. A caller here says which mode it is photographing and gets that
/// picture; [`compose_spec`] is this at [`Mode::Light`], which is what the light
/// baselines are recorded against.
///
/// # Errors
///
/// As [`compose_spec`].
pub fn compose_spec_in_mode(spec_path: &str, mode: Mode) -> Result<Composed, String> {
    let parsed = parse_spec_path(spec_path).map_err(|e| format!("Parse error: {e}"))?;
    compose(
        parsed,
        Some(source_name(spec_path)),
        Path::new(spec_path).parent(),
        None,
        Rect::zero(),
        mode,
    )
}

/// [`compose_spec`] at an explicit pushed-down sample rate.
///
/// `None` is [`compose_spec`] exactly. `Some(rate)` makes every row-level mark
/// draw one row in `rate.modulus()` and say so in its own ink — the switch
/// `--force-sample` turns, so that ONE spec can produce a complete PNG and a
/// sampled PNG over the SAME rows. That comparison is the point: judging the
/// treatment against a different, denser dataset would confound it with the
/// density.
///
/// # Errors
///
/// As [`compose_spec`].
pub fn compose_spec_sampled(
    spec_path: &str,
    sample: Option<SampleRate>,
) -> Result<Composed, String> {
    let parsed = parse_spec_path(spec_path).map_err(|e| format!("Parse error: {e}"))?;
    compose(
        parsed,
        Some(source_name(spec_path)),
        Path::new(spec_path).parent(),
        sample,
        Rect::zero(),
        Mode::Light,
    )
}

/// [`compose_spec`], with the session **kept**: the live dashboard holding
/// the DuckDB session for interaction, plus its first composite. What the
/// window boots a command-line chart spec through, so a brush has something
/// to re-query; the one-shot [`compose_spec`] remains the capture tiers'
/// deterministic path.
///
/// # Errors
///
/// As [`compose_spec`].
pub fn live_spec(spec_path: &str) -> Result<(LiveDashboard, Composed), String> {
    live_spec_sampled(spec_path, None)
}

/// [`live_spec`] at an explicit pushed-down sample rate — the live window's
/// half of `--force-sample`, so the window and the captures are judged at the
/// same rate rather than one of them being taken on trust.
///
/// # Errors
///
/// As [`live_spec`].
pub fn live_spec_sampled(
    spec_path: &str,
    sample: Option<SampleRate>,
) -> Result<(LiveDashboard, Composed), String> {
    live_spec_sampled_in_mode(spec_path, sample, Mode::Light)
}

/// [`live_spec_sampled`] with the first composition inked directly for `mode`,
/// avoiding a second composition on the first frame of a dark window.
///
/// # Errors
///
/// As [`live_spec`].
pub fn live_spec_sampled_in_mode(
    spec_path: &str,
    sample: Option<SampleRate>,
    mode: Mode,
) -> Result<(LiveDashboard, Composed), String> {
    let parsed = parse_spec_path(spec_path).map_err(|e| format!("Parse error: {e}"))?;
    let mut dash = LiveDashboard::load_parsed(
        parsed,
        Some(source_name(spec_path)),
        Path::new(spec_path).parent(),
    )?;
    // Only when the caller named one. The constructor has already applied the
    // policy's answer, and `set_sample(None)` would erase it — turning an
    // automatic sample off is not what "no `--force-sample` on the command
    // line" means.
    if sample.is_some() {
        dash.set_sample(sample);
    }
    let _ = dash.set_mode(mode);
    let composed = dash.present()?;
    Ok((dash, composed))
}

/// The same pipeline over spec **text** rather than a file.
///
/// What it exists for: the starting points in [`crate::starts`] are
/// `include_str!`-ed into the binary, so there is no path to hand
/// [`compose_spec`] — and inventing one by resolving `examples/` relative to
/// the working directory is exactly the decoy this replaces, since it works
/// from the repo root and nowhere else.
///
/// `base_dir` is where relative `file:` paths in the spec resolve; `None` for
/// a spec whose data is inline, which every embedded start's is.
///
/// # Errors
///
/// As [`compose_spec`].
pub fn compose_spec_str(source: &str, base_dir: Option<&Path>) -> Result<Composed, String> {
    compose_spec_str_at(source, base_dir, Rect::zero())
}

/// [`compose_spec_str`] into a box the caller names, in logical pixels.
///
/// [`Rect::zero`] is [`compose_spec_str`] exactly. A positive extent on an axis
/// is the size the composition is laid out to on that axis, whatever the spec
/// declares — the one-shot half of what a resizable pane does through
/// [`LiveDashboard::set_viewport`].
///
/// # Errors
///
/// As [`compose_spec`].
pub fn compose_spec_str_at(
    source: &str,
    base_dir: Option<&Path>,
    viewport: Rect,
) -> Result<Composed, String> {
    compose_spec_str_in(source, base_dir, viewport, Mode::Light)
}

/// [`compose_spec_str_at`] with the ink resolved for `mode`, for a one-shot
/// picture drawn in a window of either mode: the reason
/// [`compose_spec_in_mode`] gives, over spec text.
///
/// # Errors
///
/// As [`compose_spec`].
pub fn compose_spec_str_in(
    source: &str,
    base_dir: Option<&Path>,
    viewport: Rect,
    mode: Mode,
) -> Result<Composed, String> {
    let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("Parse error: {e}"))?;
    compose(parsed, None, base_dir, None, viewport, mode)
}

/// [`compose_spec_str_in`] with the session confined to the folders in `allowed`, with other
/// files, the network and extension loading closed to it
/// ([`brightfield_engine::LoadOptions::confined_to`],
/// `restricted_drawing_reads_only_shipped_results`). What a Protocol nobody has trusted is drawn
/// through, from the result files it carries.
///
/// # Errors
///
/// As [`compose_spec_str_in`], and a source outside `allowed`, which DuckDB refuses.
pub fn compose_spec_str_confined(
    source: &str,
    base_dir: Option<&Path>,
    viewport: Rect,
    mode: Mode,
    allowed: &[PathBuf],
) -> Result<Composed, String> {
    compose_panel(
        source,
        base_dir,
        viewport,
        mode,
        Some(allowed),
        &PictureStore::new(base_dir, true),
    )
}

/// [`compose_spec_str_confined`] with `allowed`, or [`compose_spec_str_in`]
/// without, drawing from `pictures`: what a chart composed again at another size
/// is drawn through, so its pictures are not read again.
pub(crate) fn compose_panel(
    source: &str,
    base_dir: Option<&Path>,
    viewport: Rect,
    mode: Mode,
    allowed: Option<&[PathBuf]>,
    pictures: &PictureStore,
) -> Result<Composed, String> {
    let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("Parse error: {e}"))?;
    let options = match allowed {
        Some(allowed) => brightfield_engine::LoadOptions {
            network: brightfield_engine::NetworkPolicy::Disabled,
            confined_to: Some(allowed.to_vec()),
            ..brightfield_engine::LoadOptions::default()
        },
        None => brightfield_engine::LoadOptions::default(),
    };
    compose_with(
        parsed,
        &OneShot {
            source: None,
            spec_dir: base_dir,
            sample: None,
            viewport,
            mode,
            options: &options,
            pictures,
        },
    )
}

/// The name a diagnostic cites for a spec loaded from a path: its file name,
/// which is what the reader has open, not the absolute path they did not type.
fn source_name(spec_path: &str) -> String {
    Path::new(spec_path).file_name().map_or_else(
        || spec_path.to_string(),
        |n| n.to_string_lossy().to_string(),
    )
}

/// Everything after the parse, shared by both entry points above.
///
/// Takes the whole [`ParseOutput`] rather than `.spec` out of it, and that is
/// the point: the previous signature took a `Spec`, so `.warnings` had to be
/// dropped at each call site to satisfy it, and all four of them did. A
/// function that cannot be called without the warnings is the only version of
/// this that stays fixed.
fn compose(
    parsed: ParseOutput,
    source: Option<String>,
    spec_dir: Option<&Path>,
    sample: Option<SampleRate>,
    viewport: Rect,
    mode: Mode,
) -> Result<Composed, String> {
    compose_with(
        parsed,
        &OneShot {
            source,
            spec_dir,
            sample,
            viewport,
            mode,
            options: &brightfield_engine::LoadOptions::default(),
            pictures: &PictureStore::new(spec_dir, false),
        },
    )
}

/// What a page composed once, with no session kept, is drawn with.
struct OneShot<'a> {
    source: Option<String>,
    spec_dir: Option<&'a Path>,
    sample: Option<SampleRate>,
    viewport: Rect,
    mode: Mode,
    options: &'a brightfield_engine::LoadOptions,
    /// The pictures its `image` marks draw, each of which it waits for.
    pictures: &'a PictureStore,
}

/// [`compose()`], loading the session with `page.options` and drawing from
/// `page.pictures`.
fn compose_with(parsed: ParseOutput, page: &OneShot<'_>) -> Result<Composed, String> {
    let OneShot {
        source,
        spec_dir,
        sample,
        viewport,
        mode,
        options,
        pictures,
    } = page;
    let (spec_dir, sample, viewport, mode) = (*spec_dir, *sample, *viewport, *mode);
    let spec = parsed.spec;
    let analysis = analyse_spec(&spec).map_err(|e| format!("analysis error: {e}"))?;
    let diagnostics =
        LoadDiagnostics::collect(source.clone(), &spec, &parsed.warnings, &analysis.warnings);

    let engine = Engine::new();
    let load = engine
        .load_spec_with(spec.clone(), analysis, spec_dir, options)
        .map_err(|e| format!("engine error: {e}"))?;
    let mut session = load.session;
    if let Some(dir) = spec_dir {
        session.set_geometry_keys(crate::boundaries::geometry_keys_in(dir));
    }
    // Resolved BEFORE `execute_all`, which is the whole of the requirement: the
    // first SQL each row-level mark issues already carries the predicate, so no
    // full result set is ever materialised and discarded.
    session.set_sample(resolved_sample(&session, sample));

    // Execute every mark; assemble all its result chunks into one drawable batch.
    let results = session.execute_all();
    let mark_query_ms = session.take_mark_query_timings(results.len());
    let facts = unsampled_facts(&mut session, results.len());
    let unselected = rows_without_selection(&mut session, &spec, &results, None);
    // A one-shot compose never navigates, so nothing can have declined; read it
    // through the same helper anyway rather than hard-coding the empty answer.
    let beyond = marks_beyond_frame(&session, &spec, results.len());
    // Read BEFORE `results` is moved into `compose_from_results` below.
    let rows = compute_row_count(&session, &spec);
    let extents = ViewExtents::new();
    let wanted = crate::pictures::wanted(&spec, &results);
    pictures.request(&wanted);
    pictures.wait();
    let left_out: Vec<_> = pictures.left_out(&wanted).into_iter().collect();
    Ok(compose_from_results(
        &spec,
        results,
        &ComposeInputs {
            facts: &facts,
            extents: &extents,
            beyond_frame: &beyond,
            viewport,
            mode,
            // A one-shot compose passes an empty `ViewExtents::new()` above, so
            // the empty-under-navigation fallback below has no navigated plot to
            // act on — passed anyway rather than `None`, so this path is
            // exercised against a real session shape here, not just the live one.
            session: Some(&session),
            plot_placements: None,
            mark_query_ms: &mark_query_ms,
            pictures: pictures.snapshot().0,
            unselected: &unselected,
        },
        &mut PlotPins::new(),
        &mut None,
    )?
    .with_diagnostics(diagnostics.merged(LoadDiagnostics::from_composition(&left_out)))
    .with_row_count(rows))
}

/// The local files `spec` reads through `file:` data sources, resolved
/// against `spec_dir` — the list the document's file watcher watches. URLs
/// are not files and are skipped; whether a listed path exists is the
/// watcher's business (a file appearing where the spec expects one is a
/// change worth noticing).
#[must_use]
pub fn spec_data_files(spec: &Spec, spec_dir: Option<&Path>) -> Vec<PathBuf> {
    use brightfield_spec::ast::DataSourceKind;
    spec.data
        .values()
        .filter_map(|source| match &source.kind {
            DataSourceKind::File(f) if !f.contains("://") => Some(match spec_dir {
                Some(dir) => dir.join(f),
                None => PathBuf::from(f),
            }),
            _ => None,
        })
        .collect()
}

/// The `(ghost, subset)` mark indices of the first ghost/subset device this
/// spec's marks contain, `None` when there is no such pair.
///
/// **This is the device three of the generated tiles draw** —
/// [`crate::dashboard::histogram_tile`], [`crate::chart_kinds::point_map_tile`]
/// and the scatter's own tile: two adjacent marks over the SAME `from:`
/// source, the first with no `filterBy:` (the ghost, the whole table, does
/// not narrow) and the second `filterBy:`-bound to a selection (the subset,
/// what a brush leaves). The other generated tiles
/// (`crate::dashboard::time_bars_tile`, `crate::ranked_bars::RankedCategoryBars`)
/// use one mark and `highlight` instead, so a dashboard built from just
/// those tiles gets no row count from this seam. That shape is what this
/// reads back,
/// rather than re-deriving it from [`crate::dashboard::SELECTION`] by name: a
/// hand-authored spec can name its selection whatever it likes, and the
/// pairing the status band needs is structural, not nominal.
///
/// The FIRST such pair, because every tile a generated dashboard writes reads
/// the one opened table through the one shared crossfilter selection — a
/// brush on any tile narrows the same predicate, so any one tile's pair
/// answers for the whole document. A hand-authored spec with several
/// unrelated sources is not this card's scope; see the card for why one
/// figure is what the band owes.
pub(crate) fn ghost_subset_marks(spec: &Spec) -> Option<(usize, usize)> {
    let marks = collect_marks(spec);
    for i in 0..marks.len().checked_sub(1)? {
        let (
            Some(MarkData::From {
                source: ghost_source,
                filter_by: None,
                ..
            }),
            Some(MarkData::From {
                source: subset_source,
                filter_by: Some(_),
                ..
            }),
        ) = (&marks[i].data, &marks[i + 1].data)
        else {
            continue;
        };
        if ghost_source == subset_source {
            return Some((i, i + 1));
        }
    }
    None
}

/// Whether `mark` is the countries backdrop layer behind a map
/// ([`crate::chart_kinds::backdrop_layer`]): a `geo` layer over
/// [`crate::boundaries::COUNTRIES`] filled in a literal colour, or not filled.
/// One whose fill reads a column, an aggregate or a `$param` is a map of its
/// own and is not a backdrop.
#[must_use]
pub(crate) fn is_countries_backdrop(mark: &Mark) -> bool {
    brightfield_spec::vocab::is_countries_backdrop(mark)
}

/// **The mark index a surface that is not a plot reads the presenting step's
/// rows at** — the layer that carries `filterBy:`, resolved from the composed
/// spec rather than written down as a literal.
///
/// The subset mark of the first ghost/subset device `ghost_subset_marks`
/// finds; otherwise the first mark that is not a countries backdrop layer
/// (`is_countries_backdrop`), falling back to mark `0` when no non-backdrop
/// mark is present
/// (`presenting_rows_mark_falls_back_to_zero_when_only_a_countries_backdrop_is_present`).
/// A one-mark spec therefore resolves to its only mark, a hand-authored
/// single layer bound `filterBy:` resolves to itself, and a choropleth whose
/// mark `0` is the literal-filled `countries` backdrop resolves to its data
/// layer rather than the 176-row geometry backdrop
/// (`presenting_rows_mark_and_reads_source_skip_the_countries_backdrop_on_a_choropleth`).
///
/// # Why a literal was wrong, and why the obvious repair is also wrong
///
/// A generated tile writes its ghost first and its subset second — see
/// [`crate::chart_kinds::point_map_tile`] and the histogram and scatter tiles
/// beside it — so mark `0` of a generated dashboard is the hero's **ghost** —
/// `data: { from: opened }` and no `filterBy:`. A surface reading it
/// reads the whole table whatever anybody brushes, and that is what the rows
/// pane did: it listed 240 of 240 rows beside a status band saying 45 were
/// selected.
///
/// Moving to the subset mark is necessary and not sufficient, and this is the
/// half that is easy to miss. The generated selection is `select: crossfilter`,
/// under which every consumer drops the clause its own plot published, so the
/// hero's subset layer answers 240 under a brush **on the hero** — measured, at
/// the fixture in `tests/canvas_pane_group.rs`: after one interval on
/// `longitude` the sixteen marks count
/// `[240, 240, 240, 45, 240, 45, 240, 45, 240, 45, 240, 45, 240, 45, 240, 45]`,
/// and marks 0 and 1 are the hero's pair. So the mark index answers *which
/// materialisation*, and
/// [`RowsAudience`] answers *whose clause is
/// dropped*; a reader needs both and passes `Reader` for the second.
#[must_use]
pub fn presenting_rows_mark(spec: &Spec) -> usize {
    if let Some((_ghost, subset)) = ghost_subset_marks(spec) {
        return subset;
    }
    let marks = collect_marks(spec);
    marks
        .iter()
        .position(|mark| !is_countries_backdrop(mark))
        .unwrap_or(0)
}

/// The mark a reader names the chart's table by, and that table's `data:`
/// name: the mark at [`presenting_rows_mark`] where it reads a source, then
/// the first non-backdrop mark that does, and otherwise the first mark that
/// does.
///
/// A hand-written spec may draw its first layer from rows written on the
/// mark itself, an annotation rule say, and its later layers from a table.
/// That chart still reads the table, so the presenting mark's inline rows
/// pass it to the next mark rather than answer that there is none. `None`
/// when no mark reads a source. A page with no charts reads the table it was
/// written for ([`brightfield_spec::analysis::rows_page`]).
#[must_use]
pub fn reads_source(spec: &Spec) -> Option<(usize, String)> {
    if let Some(page) = brightfield_spec::analysis::rows_page(spec) {
        return Some((0, page.source.to_string()));
    }
    let marks = collect_marks(spec);
    let from = |at: usize| match marks.get(at)?.data.as_ref()? {
        MarkData::From { source, .. } => {
            Some((at, declared_table(source, &spec.params).to_string()))
        }
        MarkData::Inline(_) => None,
    };
    from(presenting_rows_mark(spec))
        .or_else(|| {
            (0..marks.len())
                .filter(|&at| !is_countries_backdrop(marks[at]))
                .find_map(from)
        })
        .or_else(|| (0..marks.len()).find_map(from))
}

/// The status band's row count, read off `session` under its CURRENT
/// interaction state — the one query this seam owes, at the ghost/subset
/// device [`ghost_subset_marks`] finds.
///
/// Both figures ride [`brightfield_engine::Session::step_rows_count`], the
/// same `count(*)`-over-the-emitted-SQL seam the data grid sizes its scroll
/// range with: `count(*)` inside DuckDB, not a materialised batch counted on
/// this side — `computing_the_row_count_fetches_no_full_table_result` is the
/// test that holds that. The subset mark's own `filterBy:` is what makes its
/// count move under a brush — the SAME predicate the mark's own query is
/// filtered by, not a second compilation of it — and the ghost mark declares
/// no `filterBy:` at all, so its count is the table's total regardless of
/// what is currently held.
///
/// `None` when the spec has no such device, or when either count fails (the
/// mark's source has since vanished, say) — a band that cannot ask the engine
/// stays quiet rather than say something it did not check.
fn compute_row_count(session: &Session, spec: &Spec) -> Option<RowCount> {
    let (ghost, subset) = ghost_subset_marks(spec)?;
    let total = session.step_rows_count(ghost, RowsAudience::Reader).ok()?;
    let selected = session.step_rows_count(subset, RowsAudience::Reader).ok()?;
    Some(RowCount { selected, total })
}

/// The spec's slider-backed scalar params: every `input: slider` widget bound
/// `as: $param` whose param currently holds a number, with the widget's own
/// `min:`/`max:`/`step:` range (or data-derived range when `from:` + `column:`
/// are declared and `session` is present).
fn param_controls(spec: &Spec, session: Option<&Session>) -> Vec<ParamControl> {
    use brightfield_model::inputs::slider::{PageSliderModel, SliderSelectMode};
    use brightfield_model::inputs::InputTarget;
    use brightfield_spec::ast::{Component, Input, ParamNode, SpecValue};
    use brightfield_spec::vocab::InputKind;

    fn collect<'s>(component: &'s Component, path: &str, out: &mut Vec<(String, &'s Input)>) {
        match component {
            Component::Input(input) => out.push((path.to_string(), input)),
            Component::Plot(node) => {
                for (i, item) in node.items.iter().enumerate() {
                    collect(item, &format!("{path}/plot[{i}]"), out);
                }
            }
            Component::HConcat(node) => {
                for (i, item) in node.items.iter().enumerate() {
                    collect(item, &format!("{path}/hconcat[{i}]"), out);
                }
            }
            Component::VConcat(node) => {
                for (i, item) in node.items.iter().enumerate() {
                    collect(item, &format!("{path}/vconcat[{i}]"), out);
                }
            }
            _ => {}
        }
    }

    let mut inputs = Vec::new();
    if let Some(root) = &spec.root {
        collect(root, "root", &mut inputs);
    }

    let mut out = Vec::new();
    for (path, input) in inputs {
        if input.kind != InputKind::Slider {
            continue;
        }
        let Some(mut model) = PageSliderModel::from_input(spec, &path, input) else {
            continue;
        };
        let Some(InputTarget::Param(name)) = model.target.clone() else {
            continue;
        };
        if model.mode != SliderSelectMode::Param {
            continue;
        }
        let is_numeric_param = matches!(
            spec.params.get(&name),
            Some(ParamNode::Value(
                SpecValue::Integer(_) | SpecValue::Float(_)
            ))
        );
        if !is_numeric_param {
            continue;
        }
        if let Some(session) = session {
            let _ = model.refresh(session);
        }
        if !model.range_ready {
            continue;
        }
        out.push(ParamControl {
            name,
            value: model.value,
            min: model.min,
            max: model.max,
            step: model.step,
        });
    }
    out
}

/// The spec's selection sliders as the rail's control type.
///
/// Maps [`brightfield_spec::analysis::build_interval_sliders`], filling in
/// data-derived `min`/`max` and default 1/500th `step` from `session` when the
/// spec declares `from:` + `column:` without literal bounds.
fn interval_controls(spec: &Spec, session: Option<&Session>) -> Vec<IntervalControl> {
    let mut sink = Vec::new();
    brightfield_spec::analysis::build_interval_sliders(spec, &mut sink)
        .into_iter()
        .filter_map(|s| {
            let (mut min, mut max) = (s.min, s.max);
            let mut derived_from_data = false;
            if min.is_none() || max.is_none() {
                if let (Some(session), Some(from), Some(col)) =
                    (session, s.from.as_ref(), s.source_column.as_deref())
                {
                    if let Ok(Some((lo, hi))) =
                        session.column_min_max(from, col, s.filter_by.as_deref(), &s.path.0)
                    {
                        if min.is_none() {
                            min = Some(lo);
                            derived_from_data = true;
                        }
                        if max.is_none() {
                            max = Some(hi);
                            derived_from_data = true;
                        }
                    }
                }
            }
            let (Some(min), Some(max)) = (min, max) else {
                return None;
            };
            let step = s.step.or_else(|| {
                if derived_from_data && max > min {
                    Some((max - min) / 500.0)
                } else {
                    None
                }
            });
            let default_value = if s.is_point { (min + max) / 2.0 } else { max };
            let value = s
                .value
                .unwrap_or(default_value)
                .clamp(min.min(max), min.max(max));
            Some(IntervalControl {
                selection: s.selection,
                column: s.column,
                contributor: s.path,
                label: s.label,
                min,
                max,
                step,
                value,
                is_point: s.is_point,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use arrow::record_batch::RecordBatch;
    use brightfield_engine::SqlPredicate;
    use brightfield_spec::analysis::ComponentPath;

    use super::compose::tests::DOT_SPEC;
    use super::*;

    const SPEC: &str = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
    - { x: 4, y: 40 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;

    #[test]
    fn live_dashboard_holds_session_and_re_queries_on_interaction() {
        // The seam at the presentation layer: the session is held across frames
        // and a brush resolves to a pushed predicate + a re-composite, rather
        // than the one-shot compose_spec path that drops the session.
        let mut dash = LiveDashboard::load_str(SPEC, None).expect("load");
        let first = dash.present().expect("first paint");
        assert!(first.width > 0 && first.height > 0, "first paint has area");
        assert_eq!(dash.coordinator().generation(), 0);

        let after = dash
            .apply(Interaction::Select {
                name: "brush".to_string(),
                contributor: ComponentPath("root/plot[99]".to_string()),
                predicate: SqlPredicate::Expr("x > 2".to_string()),
            })
            .expect("re-paint after brush");
        assert!(after.width > 0 && after.height > 0, "re-paint has area");
        assert_eq!(
            dash.coordinator().generation(),
            1,
            "the interaction advanced the materialisation generation"
        );

        // The re-composite drew from a DuckDB-filtered batch: 2 rows kept, and
        // no Rust-side path filtered a materialised batch.
        let rows: usize = dash
            .coordinator()
            .chart_rows(0)
            .expect("chart rows")
            .iter()
            .map(RecordBatch::num_rows)
            .sum();
        assert_eq!(rows, 2, "brush kept x in {{3,4}} via a pushed predicate");
    }

    /// The same seam, driven with the STRUCTURED clause the chart gestures
    /// prefer: a `Predicate::Interval` keeps exactly the rows its hand-written
    /// string form would — the variants render byte-identical SQL — while the
    /// column and bounds stay machine-readable end to end.
    #[test]
    fn a_structured_interval_selects_the_same_rows_as_its_string_form() {
        use brightfield_sql::ir::ScalarValue;
        let mut dash = LiveDashboard::load_str(SPEC, None).expect("load");
        let _ = dash.present().expect("first paint");

        let interval = SqlPredicate::Interval {
            column: "x".to_string(),
            lo: ScalarValue::Float(2.0),
            hi: ScalarValue::Float(3.0),
            meta: None,
        };
        assert_eq!(
            interval.to_string(),
            "(x >= 2 AND x <= 3)",
            "the structured clause renders exactly the string form"
        );
        let after = dash
            .apply(Interaction::Select {
                name: "brush".to_string(),
                contributor: ComponentPath("root/plot[99]".to_string()),
                predicate: interval,
            })
            .expect("re-paint after structured brush");
        assert!(after.width > 0 && after.height > 0);
        let rows: usize = dash
            .coordinator()
            .chart_rows(0)
            .expect("chart rows")
            .iter()
            .map(RecordBatch::num_rows)
            .sum();
        assert_eq!(rows, 2, "the interval kept x in {{2,3}} in DuckDB");
    }

    /// A live-queried dashboard makes no currency claim — its queries ran for
    /// this very composition, so there is no materialised run output whose
    /// staleness could be misrepresented, and no banner is owed.
    #[test]
    fn a_live_queried_preview_makes_no_run_state_claim() {
        let mut dash = LiveDashboard::load_str(SPEC, None).expect("load");
        let composed = dash.present().expect("paint");
        assert_eq!(composed.run_state, None);
        assert_eq!(composed.run_state_line(), None);
        assert_eq!(Composed::empty().run_state, None, "empty claims nothing");
    }

    /// A preview annotated with run output's state renders that state's own
    /// words: a stale annotation can never produce the fresh line, and a
    /// never-run annotation is not the fresh line either — the preview
    /// surface cannot show materialised data as though it were current.
    #[test]
    fn an_annotated_preview_is_labelled_not_merely_rendered() {
        let stale = Composed::empty().with_run_state(RunState::StaleUpstream);
        let line = stale.run_state_line().expect("an annotated preview labels");
        assert!(line.contains("stale"), "the stale line says stale: {line}");
        assert!(
            !stale.run_state.expect("annotated").is_current(),
            "a stale preview may never claim current"
        );

        let fresh_line = Composed::empty()
            .with_run_state(RunState::Fresh)
            .run_state_line()
            .expect("labelled");
        let never_line = Composed::empty()
            .with_run_state(RunState::NeverRun)
            .run_state_line()
            .expect("labelled");
        assert_ne!(line, fresh_line, "stale and fresh are different words");
        assert_ne!(
            never_line, fresh_line,
            "never-run is visibly distinct from fresh"
        );
    }

    // -----------------------------------------------------------------
    // The status band's row count — the ghost/subset device
    // -----------------------------------------------------------------

    /// A minimal ghost/subset device over ten known rows: mark 0 the ghost
    /// (`data: { from: t }`, no `filterBy:`), mark 1 the subset
    /// (`filterBy: $sel`) — the shape `dashboard::histogram_tile` and
    /// `chart_kinds::point_map_tile` write, over a table small enough to
    /// hand-count.
    const ROW_COUNT_DEVICE: &str = r#"
params:
  sel:
    select: intersect
data:
  t:
    - { x: 1 }
    - { x: 2 }
    - { x: 3 }
    - { x: 4 }
    - { x: 5 }
    - { x: 6 }
    - { x: 7 }
    - { x: 8 }
    - { x: 9 }
    - { x: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: x
  - mark: dot
    data: { from: t, filterBy: $sel }
    x: x
    y: x
"#;

    /// [`ghost_subset_marks`] finds the pair by SHAPE — no `filterBy:` beside
    /// a `filterBy:` over the same source, adjacent in mark order — not by
    /// the selection's name, so a spec naming its selection whatever it
    /// likes still earns a row count.
    #[test]
    fn ghost_subset_marks_finds_the_pair_by_shape_not_by_name() {
        let spec = parse_spec(ROW_COUNT_DEVICE, Format::Yaml)
            .expect("parse")
            .spec;
        assert_eq!(ghost_subset_marks(&spec), Some((0, 1)));
    }

    /// A spec with one layer and no `filterBy:` anywhere has no predicate
    /// seam for the band to read a count off — `None`, not a guess.
    #[test]
    fn a_spec_with_no_filter_by_mark_has_no_row_count_device() {
        let spec = parse_spec(DOT_SPEC, Format::Yaml).expect("parse").spec;
        assert_eq!(ghost_subset_marks(&spec), None);
    }

    /// A freshly opened document with a ghost/subset device reads its
    /// row count straight off the engine — selected equal to total, because
    /// nobody has brushed yet, over a fixture with no file metadata at all
    /// (the rows are inline literals) to prove the number cannot have come
    /// from one.
    #[test]
    fn a_freshly_opened_document_reads_selected_equal_to_total() {
        let mut dash = LiveDashboard::load_str(ROW_COUNT_DEVICE, None).expect("load");
        let composed = dash.present().expect("first paint");
        assert_eq!(
            composed.rows,
            Some(RowCount {
                selected: 10,
                total: 10
            }),
            "ten inline rows, nobody has brushed"
        );
    }

    /// A brush moves the selected figure to exactly the compiled
    /// predicate's `COUNT(*)` and leaves the total where it was — proof that
    /// the total is the table's own count, not re-derived under the brush.
    #[test]
    fn a_brush_moves_selected_to_the_compiled_predicates_count_and_leaves_total() {
        let mut dash = LiveDashboard::load_str(ROW_COUNT_DEVICE, None).expect("load");
        let _ = dash.present().expect("first paint");

        let after = dash
            .apply(Interaction::Select {
                name: "sel".to_string(),
                contributor: ComponentPath("root/plot[99]".to_string()),
                predicate: SqlPredicate::Expr("x > 5".to_string()),
            })
            .expect("re-paint after brush");
        assert_eq!(
            after.rows,
            Some(RowCount {
                selected: 5,
                total: 10
            }),
            "x > 5 admits {{6,7,8,9,10}} — five of the table's ten rows — and \
             the total must not move under a brush that never touches it"
        );
    }

    /// The same device under `select: crossfilter`, brushed from **its own
    /// plot** — the shape every generated dashboard writes, and the one the
    /// `intersect` fixture above cannot see.
    ///
    /// Under crossfilter a consumer drops the clause its own plot published, so
    /// asking the subset layer as the plot answers ten under this brush: the
    /// figure a status band would report is `10 of 10 rows` beside a chart in
    /// which everything outside the brush has gone grey. That was live until
    /// this round. `compute_row_count` asks as a [`RowsAudience::Reader`] — no
    /// plot, so no contribution of its own to drop — and the first assertion
    /// here holds the fixture's self-exclusion so this cannot go green by the
    /// selection quietly ceasing to be a crossfilter.
    #[test]
    fn a_crossfilter_brush_from_the_plot_itself_still_moves_the_selected_figure() {
        let src = ROW_COUNT_DEVICE.replace("select: intersect", "select: crossfilter");
        let mut dash = LiveDashboard::load_str(&src, None).expect("load");
        let composed = dash.present().expect("first paint");
        let plot = ComponentPath(composed.plots[0].path.clone());

        let after = dash
            .apply(Interaction::Select {
                name: "sel".to_string(),
                contributor: plot,
                predicate: SqlPredicate::Expr("x > 5".to_string()),
            })
            .expect("re-paint after brush");

        let spec = parse_spec(&src, Format::Yaml).expect("parse").spec;
        let (_, subset) = ghost_subset_marks(&spec).expect("the device");
        assert_eq!(
            dash.coordinator()
                .session()
                .step_rows_count(subset, RowsAudience::Plot)
                .expect("subset as the plot"),
            10,
            "the subset layer asked as its own plot must still drop this \
             plot's clause, or the fixture is no longer a crossfilter and \
             nothing below is a claim about one"
        );
        assert_eq!(
            after.rows,
            Some(RowCount {
                selected: 5,
                total: 10
            }),
            "the band reports the selection's own count — reading the subset \
             layer as its plot would report ten of ten under this brush"
        );
    }

    /// The count is issued to the engine and not computed from a batch
    /// this side already fetched. `Session::duckdb_execute_count` advances on
    /// the cached mark-execution path (`execute_mark`/`execute_emitted`) and
    /// not on the raw query path `step_rows_count` rides (see its own doc),
    /// so reading the row count off a session that has executed no mark yet
    /// leaves that counter at zero — which this test asserts directly, at the
    /// crosswalk's own magnitude (207,099 rows, `crosswalk_chart.rs`'s
    /// `CROSSWALK_ROWS`), where a client-side count would mean fetching and
    /// counting that many rows rather than asking DuckDB for one number.
    #[test]
    fn computing_the_row_count_fetches_no_full_table_result() {
        let spec_src = "params:\n  sel:\n    select: intersect\ndata:\n  t:\n    query: \
             \"SELECT i AS x FROM range(207099) t(i)\"\nplot:\n  - mark: dot\n    \
             data: { from: t }\n    x: x\n    y: x\n  - mark: dot\n    data: \
             { from: t, filterBy: $sel }\n    x: x\n    y: x\n";
        let parsed = parse_spec(spec_src, Format::Yaml).expect("parse").spec;
        let analysis = analyse_spec(&parsed).expect("analyse");
        let session = Engine::new()
            .load_spec(parsed.clone(), analysis, None)
            .expect("load")
            .session;
        assert_eq!(session.duckdb_execute_count(), 0, "nothing executed yet");

        let rows = compute_row_count(&session, &parsed).expect("device found");
        assert_eq!(rows.total, 207_099);
        assert_eq!(rows.selected, 207_099, "nothing brushed yet");
        assert_eq!(
            session.duckdb_execute_count(),
            0,
            "the row count must ride the raw count(*) path — a materialised \
             fetch of any of the 207,099 rows would show up here"
        );
    }

    #[test]
    fn presenting_rows_mark_and_reads_source_skip_the_countries_backdrop_on_a_choropleth() {
        let join = crate::boundaries::CountryJoin {
            step: "orders_filtered_countries".to_string(),
            key: "iso_a3".to_string(),
        };
        let block = crate::chart_kinds::choropleth_block(&join, None);
        let spec = parse_spec(&block, Format::Yaml).expect("parse").spec;
        assert_eq!(
            presenting_rows_mark(&spec),
            1,
            "choropleth must read its joined data layer (mark 1), not the countries backdrop (mark 0)"
        );
        assert_eq!(
            reads_source(&spec),
            Some((1, "orders_filtered_countries".to_string())),
            "Inspector READS must resolve the choropleth's joined data layer, not countries"
        );
    }

    #[test]
    fn presenting_rows_mark_keeps_a_data_filled_countries_map() {
        let spec_src = "\
plot:
  - mark: geo
    data: { from: countries }
    fill: continent
";
        let spec = parse_spec(spec_src, Format::Yaml).expect("parse").spec;
        assert_eq!(presenting_rows_mark(&spec), 0);
        assert_eq!(reads_source(&spec), Some((0, "countries".to_string())));
    }

    #[test]
    fn presenting_rows_mark_falls_back_to_zero_when_only_a_countries_backdrop_is_present() {
        let spec_src = "\
plot:
  - mark: geo
    data: { from: countries, filter: \"iso_a3 <> 'ATA'\" }
    fill: \"#7f7a7530\"
";
        let spec = parse_spec(spec_src, Format::Yaml).expect("parse").spec;
        assert_eq!(presenting_rows_mark(&spec), 0);
        assert_eq!(reads_source(&spec), Some((0, "countries".to_string())));
    }
}
