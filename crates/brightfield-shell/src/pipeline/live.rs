//! Live session-holding dashboard, re-querying, overlay inking, and region/shape queries.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use arrow::record_batch::RecordBatch;
use brightfield_conformance::LoadDiagnostics;
use brightfield_engine::coordinator::{Coordinator, Interaction};
use brightfield_engine::error::EngineError;
use brightfield_engine::facts::MarkFacts;
use brightfield_engine::nearest::{BinProbe, BinRead, NearestProbe, NearestRead};
use brightfield_engine::{AxisExtent, DeclinedMark, NavigationExtent, ScanTally, Session};
use brightfield_render::canvas_host::SurfaceRect;
use brightfield_render::channel::Channel;
use brightfield_render::scale::{PinnedDomains, ViewExtent};
use brightfield_render::selection::{
    committed_selection_rect, render_committed_selection, CommittedSelection, Selected,
};
use brightfield_spec::analysis::{
    analyse_spec, build_pan_zoom_bindings, plot_node_path, rows_page, BrushKind, ChannelField,
    ComponentPath, SpecAnalysis,
};
use brightfield_spec::ast::{Component, MarkData, ParamNode, SpecValue};
use brightfield_spec::contributor::from_plot;
use brightfield_spec::edit::plot_at_path;
use brightfield_spec::expr::without_source;
use brightfield_spec::layout::{
    collect_plot_nodes, resolve_fixed_domains, resolve_plot_stack_offset, Rect, StackOffset,
    STACK_OFFSET_KEY,
};
use brightfield_spec::{parse_spec, Format, ParseOutput, Spec};
use brightfield_sql::collect_marks;
use brightfield_sql::emit::{collect_marks_with_paths, interpolate_params, selection_node};
use brightfield_sql::ir::{Predicate, SampleRate, ScalarValue};
use brightfield_sql::lower::{compile_selection, NO_SELF_EXCLUDE};
use vello::Scene;

use super::compose::{
    active_marks_for_placements, automatic_sample, compose_from_results, marks_beyond_frame,
    rows_without_selection, unsampled_facts, ComposeInputs,
};
use super::handles::{dead_shape_toggles, text_column, PlotHandle, ShapeLayer};
use super::reshape::set_declared_width;
use super::{
    compute_row_count, presenting_rows_mark, spec_data_files, AxisBound, Composed, GestureBinding,
};
use crate::chart_item::RegionDrawn;
use crate::design::Mode;
use crate::pictures::PictureStore;
use crate::regions::{ink_regions, KnownColumn, RegionJob, RegionsWorker};

/// A live, session-holding dashboard — the push-down seam at the presentation
/// layer (per the push-down architecture: interactions are queries).
///
/// The one-shot [`compose_spec`](super::compose_spec) path parses, executes once, composites, and
/// **drops the session**: there is no path for a later brush or slider to
/// re-query. [`LiveDashboard`] instead HOLDS a [`Coordinator`] — and therefore
/// the live DuckDB session — across frames. An interaction is handed to
/// [`LiveDashboard::apply`], which resolves it to a predicate/param the engine
/// pushes into DuckDB, re-queries the affected marks, and re-composites through
/// the identical layout/scene path the first paint took (`compose_from_results`).
/// No frame is ever built by filtering a materialised batch in Rust — the filter
/// is in the emitted SQL.
///
/// This is the synchronous handle a single-window presenter drives on its own
/// thread. The off-UI-thread interaction path (coalescing + interrupt +
/// generation-stamped supersession, forced by a sustained drag) is
/// [`brightfield_engine::coordinator::QueryLoop`]; wiring its channels into a
/// specific egui event loop is the chrome layer's concern, not this seam's.
pub struct LiveDashboard {
    coordinator: Coordinator,
    /// Whether the reader has used a control of the page, or cleared one:
    /// what loading the page again would undo. A value the page set itself is
    /// not theirs.
    controls_used: bool,
    /// Whether a banner has since told the reader that a run kept the page for
    /// that, and that the next one will not.
    controls_told: bool,
    spec: Spec,
    diagnostics: LoadDiagnostics,
    /// **The directory this dashboard's relative `file:` sources were resolved
    /// against**: the `spec_dir` its own load was handed, kept so a later load
    /// off the same document cannot resolve them against a different one.
    ///
    /// It lives here for the reason [`Self::mode`] does — a re-load after a
    /// gesture has to carry it, and a base a gesture path re-derives is a base
    /// that can differ from the one the picture was built on. It did:
    /// [`crate::app::ChartDoc::set_plot_scale`] took the parent of the
    /// document's spec file, which for a dashboard generated from a data file
    /// is the scratch directory that generated spec was written to and is
    /// nowhere near the data. A table opened by a relative path drew its
    /// picture and then lost it on the first switch thrown, because the
    /// re-load asked DuckDB for the relative path under the scratch directory.
    ///
    /// `None` is the process's working directory — what the file readers
    /// resolve a relative path against when no base is given, which is an
    /// answer and not a missing one.
    base_dir: Option<PathBuf>,
    /// What each plot's axes are DRAWN at, keyed by plot node path — the
    /// render-side half of navigation.
    ///
    /// It exists beside the session's own extent store for one reason: a pan
    /// moves the frame on every pointer sample and re-queries once, when the
    /// gesture settles. Between those two moments the axes have to be somewhere,
    /// and that somewhere cannot be the session — writing the session per sample
    /// is the per-frame re-query the settle rule exists to prevent.
    ///
    /// The two cannot drift, because [`LiveDashboard::apply`] writes this one
    /// from the settled interaction itself rather than trusting a caller to
    /// keep them in step. At rest they are equal, and
    /// `the_two_extent_stores_agree_once_a_gesture_has_settled` holds that.
    view_extents: ViewExtents,
    /// Unnavigated baseline continuous domains for plots declaring pan/zoom,
    /// so panning or zooming one axis alone holds the other axis steady instead
    /// of rescaling it to the rows surviving the navigated axis's query.
    pan_zoom_base: HashMap<String, ViewExtent>,
    /// Local extents for unnamed axes of plots declaring pan/zoom (such as
    /// `panX` with no `x:` selection, or `panZoom` naming `x:` alone).
    pan_zoom_local: HashMap<String, ViewExtent>,
    /// What each `Domain: Fixed` plot's axes are pinned to — the frame of
    /// reference a spec asked to hold while filters move the rows.
    ///
    /// It lives here because it is the only thing in the composition that is
    /// deliberately NOT a function of the current query: a pin is captured
    /// from the first composition and re-applied to every later one, so it has
    /// to outlive the composition that produced it. The one-shot compose path
    /// holds no equivalent and needs none.
    pins: PlotPins,
    /// The rectangle each region was drawn as, one for each selection and
    /// contributor. Its clause does not say it, and the clause is held in this
    /// session, so the two are set aside and put back together.
    regions_drawn: Vec<RegionDrawn>,
    /// How each legend's column writes a value, as [`Self::legend_bound`]
    /// found it, by the legend's path, its plot's path and the column. Emptied
    /// when the spec is loaded again, since a legend at the same place can
    /// then read a column of the same name from another table.
    legend_bounds: std::sync::Mutex<HashMap<LegendBoundKey, AxisBound>>,
    /// The plots the last composition drew a legend at the right of, by path,
    /// each with the width its band took, or `None` before the first. The next composition carves its bands from
    /// these first, so a plot whose file and scales disagree about its legend
    /// (a legend item left over a plot with nothing on colour) is drawn once
    /// per composition rather than twice. Like [`Self::pins`], it outlives the
    /// composition that produced it; the one-shot path starts from the file.
    right_legends: Option<Vec<crate::legend::RightBand>>,
    /// The box this dashboard composes into, in logical pixels — what a
    /// surface hands over through [`LiveDashboard::set_viewport`] once it
    /// knows how much room the chart has.
    ///
    /// [`Rect::zero`] until one does, which is the offer that means "no offer":
    /// a dashboard nobody has sized composes at the spec's own declared size,
    /// so the capture tiers and the boot paint are unchanged by the existence
    /// of this field.
    viewport: Rect,
    /// Whether the session's current sample rate is [`automatic_sample`]'s
    /// answer, rather than one a caller named through [`LiveDashboard::set_sample`]
    /// (which is how `--force-sample` reaches here — see [`live_spec_sampled`](super::live_spec_sampled)).
    ///
    /// The ceiling policy is a function of the row count INSIDE the current
    /// extent, so a settled navigation — the one interaction that changes what
    /// is inside the extent — re-derives it. But `an_explicit_rate_outranks_the_policy`
    /// holds in both directions: a rate someone named must not be quietly
    /// refined, or coarsened, the next time the reader zooms. This flag is how
    /// [`LiveDashboard::apply`] tells "the policy chose this, re-ask it" from
    /// "a caller chose this, leave it alone".
    sample_is_automatic: bool,
    /// **The mode a composition off this dashboard is inked in.**
    ///
    /// [`Mode::Light`] until a surface says otherwise through
    /// [`LiveDashboard::set_mode`], which is what keeps a caller that has not
    /// been taught the mode drawing exactly what it drew before.
    ///
    /// It lives here rather than being handed to [`LiveDashboard::present`] per
    /// call for the reason [`Self::viewport`] does: a re-present after a gesture
    /// has to carry it too, and a parameter the gesture path could forget is a
    /// dashboard that reverts to light on the first brush.
    mode: Mode,
    /// How many pages [`LiveDashboard::present`] has composed, for
    /// [`LiveDashboard::composes`].
    composes: usize,
    /// The region runs of this dashboard's plots, and their answers, which
    /// [`LiveDashboard::present`] draws. Here rather than on the document so
    /// that every re-present draws them, and a dashboard rebuilt from a new
    /// spec starts with none.
    regions: RegionsWorker,
    /// The pictures the `image` marks draw, shared with a page rebuilt from
    /// this one so an edit reads none of them again.
    pictures: PictureStore,
    /// The pictures' revision the last page was drawn with, and when.
    pictures_drawn: (u64, std::time::Instant),
    /// The table's columns as the open profiled them, with how each one's
    /// axis prints it, which the region names are read through. Empty for a
    /// dashboard no data file was opened into; a region run then profiles the
    /// rows it reads.
    region_columns: Vec<KnownColumn>,
    /// The analyst's column each table that takes its shapes through a key was
    /// matched from, as the model in [`Self::base_dir`] records it
    /// ([`crate::boundaries::source_columns_in`]): the column a click on one of
    /// its shapes selects rows by. Empty with no model.
    source_columns: indexmap::IndexMap<String, String>,
    /// The rows of each keyed table that matched no shape, as
    /// [`brightfield_engine::Session::unmatched`] counted them, keyed by the
    /// table. Counted once and kept, since a selection does not move the count
    /// and a whole-table read on every gesture would slow the page; emptied
    /// when the spec is reloaded, as the tables may have been made again.
    unmatched: HashMap<String, Option<brightfield_engine::Unmatched>>,
    /// Component paths of `chart:` entries resolved when this dashboard was
    /// loaded. Plots at or inside these paths come from saved chart files and
    /// take no edits here.
    named_chart_paths: Vec<String>,
    /// Per-plot placement override that composes the hero alone (`None` uses
    /// the full spec layout).
    plot_placements: Option<Vec<PlotPlacement>>,
    /// Uncapped per-mark SQL-keyed result cache used during scoped composition
    /// so unchanged ghost/contributor marks and previously queried visible marks
    /// avoid redundant DuckDB execution.
    mark_cache: Vec<Option<(String, Vec<RecordBatch>)>>,
    /// Session sample rate last held when `mark_cache` was populated.
    mark_cache_sample: Option<SampleRate>,
}

/// Per-plot placement instruction for a composition that draws some of the
/// page's plots: draw the hero at its spec rect, or skip composing and
/// querying a plot no surface draws while keeping `Composed::plots` indices
/// aligned with tile columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlotPlacement {
    /// Compose at the spec's hero rect with full appearance.
    Hero,
    /// Compose at mini-card dimensions with axes, titles, legends, and
    /// dense-region overlays stripped while preserving data marks and
    /// geographic backdrops.
    MiniHero,
    /// Drawn nowhere: skip query and composition, emitting a zero-sized stub
    /// [`PlotHandle`].
    Skip,
}

/// Placements that compose a generated dashboard's first plot alone, when
/// `has_hero`, and skip each of its column tiles, whatever the table's width:
/// `a_wide_table_composes_its_hero_alone_in_the_grid_the_chart_and_the_split`
/// reads the count composed. The first plot is the hero, or the sole tile of
/// a table that earned one, which is the whole picture.
#[must_use]
pub(crate) fn hero_placements(plot_len: usize, has_hero: bool) -> Vec<PlotPlacement> {
    let mut placements = vec![PlotPlacement::Skip; plot_len];
    if has_hero && plot_len > 0 {
        placements[0] = PlotPlacement::Hero;
    }
    placements
}

/// Placements that compose a generated dashboard's first plot at mini-card
/// dimensions with stripped chrome and skip every remaining plot.
#[must_use]
pub(crate) fn mini_hero_placements(plot_len: usize) -> Vec<PlotPlacement> {
    let mut placements = vec![PlotPlacement::Skip; plot_len];
    if plot_len > 0 {
        placements[0] = PlotPlacement::MiniHero;
    }
    placements
}

/// **What a generated dashboard of `plot_len` plots is composed with when it
/// is opened**, before its first `present`: its first plot, the hero or a sole
/// tile, and no column tile. Every route that builds a generated dashboard's
/// session reads this (opening a data file, and a move to a ran step's table),
/// so no first frame composes the tiles the window does not draw.
#[must_use]
pub(crate) fn opening_placements(plot_len: usize) -> Vec<PlotPlacement> {
    hero_placements(plot_len, true)
}

/// What a legend's kept bound is found by: the legend's path, its plot's path
/// and the column its clause compares.
type LegendBoundKey = (String, String, String);

type ExecutedMarks = (
    Vec<Result<Vec<RecordBatch>, EngineError>>,
    Vec<Option<MarkFacts>>,
    Vec<f64>,
);

/// What each plot's axes are drawn at, keyed by plot node path.
pub type ViewExtents = HashMap<String, ViewExtent>;

/// What each plot's `Domain: Fixed` axes are pinned to, keyed by plot node
/// path. Absent for a plot whose spec asks for no pin.
pub type PlotPins = HashMap<String, PinnedDomains>;

/// The render-side extent of an engine-side navigation extent — the one
/// conversion between the two, so a bound cannot be transcribed differently in
/// two places.
#[must_use]
pub fn view_extent_of(extent: &NavigationExtent) -> ViewExtent {
    ViewExtent {
        x: extent.x.as_ref().map(|a| (a.min, a.max)),
        y: extent.y.as_ref().map(|a| (a.min, a.max)),
    }
}

/// A loaded dashboard whose automatic sample is not decided yet, from
/// [`LiveDashboard::load_parsed_unsampled`] or [`LiveDashboard::load_str_unsampled`].
///
/// An open copies each small file it reads into the session before anything is drawn over it.
/// The sample is decided by counting the rows each row-level mark would draw, so deciding it at
/// load would read the file once per such mark ahead of the copy. This holds the dashboard while
/// its sources are copied, and the field is private, so the dashboard is reached through
/// [`UnsampledDashboard::sampled`], which decides the sample.
#[must_use = "a dashboard is drawn only once its sample is decided by `sampled`"]
pub struct UnsampledDashboard(LiveDashboard);

impl UnsampledDashboard {
    /// [`LiveDashboard::materialise_source`].
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::materialise_source`]: the view is left in place.
    pub fn materialise_source(&mut self, name: &str, budget_bytes: u64) -> Result<(), String> {
        self.0.materialise_source(name, budget_bytes)
    }

    /// Materialise local `file:` data sources whose size on disk is at or
    /// below [`crate::data_file::MATERIALISE_UNDER_BYTES`], leaving any larger
    /// or refused source as a view. Returns `(source, error)` for each copy
    /// DuckDB refused so callers that log warnings can report them.
    ///
    /// Keeps multi-mark charts and four-square previews from re-parsing a local
    /// CSV or Parquet file on each mark query, row count, and sample estimate.
    pub fn materialise_small_files(&mut self) -> Vec<(String, String)> {
        let base = self.0.base_dir.clone();
        let small: Vec<String> = self
            .0
            .spec
            .data
            .iter()
            .filter_map(|(name, source)| match &source.kind {
                brightfield_spec::ast::DataSourceKind::File(path) if !path.contains("://") => {
                    let file = std::path::Path::new(path);
                    let at = match &base {
                        Some(dir) if file.is_relative() => dir.join(file),
                        _ => file.to_path_buf(),
                    };
                    let bytes = std::fs::metadata(at).map_or(u64::MAX, |m| m.len());
                    (bytes <= crate::data_file::MATERIALISE_UNDER_BYTES).then(|| name.clone())
                }
                _ => None,
            })
            .collect();
        let mut refused = Vec::new();
        for source in small {
            if let Err(e) = self
                .0
                .materialise_source(&source, crate::data_file::MATERIALISE_BUDGET_BYTES)
            {
                refused.push((source, e));
            }
        }
        refused
    }

    /// Decide the automatic sample over the sources as they now stand, and hand the dashboard
    /// over.
    pub fn sampled(self) -> LiveDashboard {
        LiveDashboard::sampled_by_policy(self.0)
    }
}

impl LiveDashboard {
    /// Load a spec and hold its session live for interaction. `spec_dir` is
    /// where relative `file:` paths resolve (`None` for inline-data specs).
    ///
    /// The caller here holds an already-parsed [`Spec`] and therefore no
    /// parse warnings, so the diagnostics this dashboard reports cover the
    /// preflight walk and the analysis only. A caller that still has its
    /// `ParseOutput` should use [`LiveDashboard::load_parsed`] and keep the
    /// whole picture.
    ///
    /// # Errors
    ///
    /// As [`compose_spec`](super::compose_spec): a human-readable message on analyse / load failure.
    pub fn load(spec: Spec, spec_dir: Option<&Path>) -> Result<Self, String> {
        let analysis = analyse_spec(&spec).map_err(|e| format!("analysis error: {e}"))?;
        let diagnostics = LoadDiagnostics::collect(None, &spec, &[], &analysis.warnings);
        let coordinator = Coordinator::load(spec.clone(), analysis, spec_dir)
            .map_err(|e| format!("engine error: {e}"))?;
        Ok(Self::sampled_by_policy(Self::keyed_by_model(
            Self::raw_hidden(Self {
                coordinator,
                controls_used: false,
                controls_told: false,
                spec,
                diagnostics,
                base_dir: spec_dir.map(Path::to_path_buf),
                view_extents: ViewExtents::new(),
                pan_zoom_base: HashMap::new(),
                pan_zoom_local: HashMap::new(),
                pins: PlotPins::new(),
                regions_drawn: Vec::new(),
                legend_bounds: std::sync::Mutex::default(),
                right_legends: None,
                viewport: Rect::zero(),
                sample_is_automatic: false,
                mode: Mode::Light,
                composes: 0,
                regions: RegionsWorker::default(),
                pictures: PictureStore::new(spec_dir, false),
                pictures_drawn: (0, std::time::Instant::now()),
                region_columns: Vec::new(),
                source_columns: indexmap::IndexMap::new(),
                unmatched: HashMap::new(),
                named_chart_paths: Vec::new(),
                plot_placements: None,
                mark_cache: Vec::new(),
                mark_cache_sample: None,
            }),
        )))
    }

    /// `dash`, with its session told which tables take their outlines from
    /// another table through a key, as the model file in its spec's folder
    /// records them ([`crate::boundaries::geometry_keys_in`]). A folder with
    /// no model file names none, and every query is emitted as before.
    fn keyed_by_model(mut dash: Self) -> Self {
        if let Some(dir) = &dash.base_dir {
            let keys = crate::boundaries::geometry_keys_in(dir);
            dash.coordinator.session_mut().set_geometry_keys(keys);
            dash.source_columns = crate::boundaries::source_columns_in(dir);
        }
        dash
    }

    /// `dash`, with the text its source's casts keep beside each cast column
    /// hidden from the grid — see [`crate::flat_cast::raw_columns_declared`].
    fn raw_hidden(mut dash: Self) -> Self {
        dash.tell_session_of_rows();
        dash.seed_initial_menu_selections();
        dash
    }

    /// Tell the session what its spec says of the rows a grid reads: the raw
    /// columns to hide, and whether they are read in the order a run stored
    /// them ([`Self::rows_from_run`]). Each load and reload of a spec comes
    /// through here, so a read made before the grid next draws, as `where` at
    /// the cursor is, finds the same rows the grid will.
    fn tell_session_of_rows(&mut self) {
        let from_run = self.rows_from_run();
        self.coordinator
            .session_mut()
            .set_stored_row_order(from_run);
        let raw = crate::flat_cast::raw_columns_declared(&self.spec);
        self.coordinator.session_mut().set_hidden_columns(raw);
    }

    /// Publish initial clauses for any `input: menu` that declares an explicit
    /// `value:` bound to a selection (such as `sorted-bars.yaml`), so the first
    /// paint opens already filtered to that value.
    fn seed_initial_menu_selections(&mut self) {
        use brightfield_model::inputs::menu::PageMenuModel;
        use brightfield_model::inputs::InputAction;
        use brightfield_spec::layout::collect_input_nodes;

        let actions: Vec<InputAction> = collect_input_nodes(&self.spec)
            .into_iter()
            .filter_map(|(path, inp)| PageMenuModel::from_input(&self.spec, &path, inp))
            .filter_map(|model| model.initial_action())
            .collect();
        let session = self.coordinator.session_mut();
        for action in actions {
            if let InputAction::Select {
                name,
                contributor,
                predicate,
            } = action
            {
                session.set_selection_state(&name, contributor, predicate);
            }
        }
    }

    /// Put the automatic rate on a freshly-loaded dashboard, before anything
    /// has executed.
    ///
    /// [`LiveDashboard::load`] goes through here, and [`LiveDashboard::load_parsed`]
    /// and [`LiveDashboard::load_str`] do by way of [`UnsampledDashboard::sampled`],
    /// which a file-opening path that copies its file calls once the copy is made,
    /// so a document opened from a file, from spec text or from an embedded start
    /// is decided the same way.
    /// A caller with a rate of its own overrides afterwards with
    /// [`LiveDashboard::set_sample`] — see [`live_spec_sampled`](super::live_spec_sampled), which is why
    /// that call is conditional there rather than unconditional.
    fn sampled_by_policy(mut dash: Self) -> Self {
        let rate = automatic_sample(dash.coordinator.session());
        dash.coordinator.session_mut().set_sample(rate);
        dash.sample_is_automatic = true;
        dash
    }

    /// Load from a whole [`ParseOutput`], keeping its warnings.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::load`].
    pub fn load_parsed(
        parsed: ParseOutput,
        source: Option<String>,
        spec_dir: Option<&Path>,
    ) -> Result<Self, String> {
        Ok(Self::load_parsed_unsampled(parsed, source, spec_dir)?.sampled())
    }

    /// [`LiveDashboard::load_parsed`], with the automatic sample left to decide until
    /// [`UnsampledDashboard::sampled`], so the sources it reads can be copied into the session
    /// first.
    ///
    /// The sample is decided by counting what each row-level mark would draw, and over a view on a
    /// file each count reads and parses the file. Decided after the copy, the counts read the copy.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::load`].
    pub fn load_parsed_unsampled(
        parsed: ParseOutput,
        source: Option<String>,
        spec_dir: Option<&Path>,
    ) -> Result<UnsampledDashboard, String> {
        let spec = parsed.spec;
        let analysis = analyse_spec(&spec).map_err(|e| format!("analysis error: {e}"))?;
        let diagnostics =
            LoadDiagnostics::collect(source, &spec, &parsed.warnings, &analysis.warnings);
        let coordinator = Coordinator::load(spec.clone(), analysis, spec_dir)
            .map_err(|e| format!("engine error: {e}"))?;
        Ok(UnsampledDashboard(Self::keyed_by_model(Self::raw_hidden(
            Self {
                coordinator,
                controls_used: false,
                controls_told: false,
                spec,
                diagnostics,
                base_dir: spec_dir.map(Path::to_path_buf),
                view_extents: ViewExtents::new(),
                pan_zoom_base: HashMap::new(),
                pan_zoom_local: HashMap::new(),
                pins: PlotPins::new(),
                regions_drawn: Vec::new(),
                legend_bounds: std::sync::Mutex::default(),
                right_legends: None,
                viewport: Rect::zero(),
                sample_is_automatic: false,
                mode: Mode::Light,
                composes: 0,
                regions: RegionsWorker::default(),
                pictures: PictureStore::new(spec_dir, false),
                pictures_drawn: (0, std::time::Instant::now()),
                region_columns: Vec::new(),
                source_columns: indexmap::IndexMap::new(),
                unmatched: HashMap::new(),
                named_chart_paths: Vec::new(),
                plot_placements: None,
                mark_cache: Vec::new(),
                mark_cache_sample: None,
            },
        ))))
    }

    /// Load from spec text (mirrors [`compose_spec_str`](super::compose_spec_str)).
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::load`].
    pub fn load_str(source: &str, spec_dir: Option<&Path>) -> Result<Self, String> {
        let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("Parse error: {e}"))?;
        Self::load_parsed(parsed, None, spec_dir)
    }

    /// [`LiveDashboard::load_str`], with the automatic sample left to decide as
    /// [`LiveDashboard::load_parsed_unsampled`] says.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::load`].
    pub fn load_str_unsampled(
        source: &str,
        spec_dir: Option<&Path>,
    ) -> Result<UnsampledDashboard, String> {
        let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("Parse error: {e}"))?;
        Self::load_parsed_unsampled(parsed, None, spec_dir)
    }

    /// What this dashboard's load had to say.
    #[must_use]
    pub fn diagnostics(&self) -> &LoadDiagnostics {
        &self.diagnostics
    }

    /// The spec this dashboard is composing — the parse the engine was built
    /// from, after any rewriting a caller did before handing it over.
    ///
    /// Public for the reason [`crate::app::ChartDoc::live_coordinator`] is:
    /// *what is this document actually reading* has exactly one honest answer,
    /// and it is this. A gate that asked the caller instead would be asking the
    /// code under test to confirm its own intention —
    /// `crate::remote::repointed` rewrites a fetched source's `file:` to the
    /// local path it was written to, and
    /// `crates/brightfield-shell/tests/remote_start.rs` reads that back through
    /// [`spec_data_files`] to say the engine bound a file and not a URL.
    #[must_use]
    pub fn spec(&self) -> &Spec {
        &self.spec
    }

    /// Read-only access to the live DuckDB [`Session`], used by page inputs to
    /// query option lists, column ranges, and table batches.
    #[must_use]
    pub fn session(&self) -> &Session {
        self.coordinator.session()
    }

    /// The coordinator's current interaction generation, incremented on every
    /// applied selection or parameter change.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.coordinator.generation()
    }

    /// **The source the rows at [`Self::rows_mark`] are read from**, by its
    /// name in the session: the table whose columns the grid's band and the
    /// column explorer describe. `None` for a rows mark with inline data.
    #[must_use]
    pub fn rows_source(&self) -> Option<&str> {
        self.rows_read().map(|(source, _)| source)
    }

    /// The source the rows at [`Self::rows_mark`] are read from and the
    /// selection they are filtered by: the mark's own, or, on a page with no
    /// charts, the page's ([`rows_page`]).
    fn rows_read(&self) -> Option<(&str, Option<&str>)> {
        if let Some(page) = rows_page(&self.spec) {
            return Some((page.source, page.filter_by));
        }
        let marks = collect_marks(&self.spec);
        match marks.get(self.rows_mark())?.data.as_ref()? {
            MarkData::From {
                source, filter_by, ..
            } => Some((
                self.coordinator.session().table_read(source),
                filter_by.as_ref().map(|by| by.0.as_str()),
            )),
            MarkData::Inline(_) => None,
        }
    }

    /// **Whether the rows at [`Self::rows_mark`] are a table a run made**, read
    /// from the copy Brightfield took of it, which the grid then shows in the
    /// order the run stored them.
    ///
    /// Read off the path of the source's file ([`crate::node_rows::is_run_copy`])
    /// rather than kept by the window, so the answer changes with the document
    /// and does not depend on how a run's table was opened. A copy
    /// opened with columns cast or derived is read under
    /// [`crate::data_file::ROWS`], with [`crate::data_file::SOURCE`] a
    /// projection of it that keeps its rows in place, and a chart with derived
    /// columns reads the same projection over the table under the name
    /// [`crate::chart_kinds::rebind_source`] gives it. A source that is any
    /// other query answers `false`, because it may not.
    fn rows_from_run(&self) -> bool {
        use crate::data_file::{ROWS, SOURCE};
        use brightfield_spec::ast::DataSourceKind::{File, Query, Shorthand};
        let file = |name: &str| match &self.spec.data.get(name)?.kind {
            File(path) => Some(path.as_str()),
            _ => None,
        };
        // The name alone could be a query someone wrote, so its text is held
        // to the shape Brightfield writes too.
        let derived_over = |source: &str| {
            let (Shorthand(sql) | Query(sql)) = &self.spec.data.get(source)?.kind else {
                return None;
            };
            self.spec.data.keys().find_map(|table| {
                let from = format!(" FROM \"{}\"", table.replace('"', "\"\""));
                let projects = sql
                    .trim()
                    .strip_prefix("SELECT *, ")
                    .is_some_and(|rest| rest.ends_with(&from));
                (projects && crate::chart_kinds::is_derived_source_of(source, table))
                    .then(|| file(table))
                    .flatten()
            })
        };
        self.rows_source()
            .and_then(|source| {
                file(source)
                    .or_else(|| (source == SOURCE).then(|| file(ROWS)).flatten())
                    .or_else(|| derived_over(source))
            })
            .is_some_and(|path| crate::node_rows::is_run_copy(std::path::Path::new(path)))
    }

    /// The serial of the session behind this dashboard: another session is
    /// another set of rows, whatever its tables are called.
    #[must_use]
    pub fn serial(&self) -> u64 {
        self.coordinator.serial()
    }

    /// A reader on a second connection to this dashboard's session, for a
    /// worker ([`brightfield_engine::Session::region_reader`]).
    ///
    /// # Errors
    ///
    /// Why DuckDB would not open the second connection.
    pub fn region_reader(&self) -> Result<brightfield_engine::RegionReader, String> {
        self.coordinator
            .session()
            .region_reader()
            .map_err(|e| e.to_string())
    }

    /// The box the next composite will be laid out into.
    #[must_use]
    pub fn viewport(&self) -> Rect {
        self.viewport
    }

    /// The directory a relative `file:` source in this dashboard's spec
    /// resolves against. `None` is the process's working directory.
    #[must_use]
    pub fn base_dir(&self) -> Option<&Path> {
        self.base_dir.as_deref()
    }

    /// The mode the next composite will be inked in.
    #[must_use]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Tell this dashboard which mode it is being drawn in, and say whether
    /// that is news — the [`LiveDashboard::set_viewport`] shape, for the same
    /// reason: a surface reports the mode once a frame and must not re-query
    /// once a frame.
    ///
    /// The re-query is unavoidable when it IS news. A composed scene is a
    /// finished list of drawing commands with their brushes already resolved;
    /// there is no in-place re-ink, so a new mode means a new composition, and
    /// a new composition means the batches it draws. No code path switches mode
    /// mid-process today — the window takes a mode at boot and
    /// `crate::app::CanvasKey`'s own note records the same — so in practice this
    /// fires at most once, on the first frame of a dark boot.
    pub fn set_mode(&mut self, mode: Mode) -> bool {
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        true
    }

    /// Offer this dashboard a box to compose into, and say whether that is
    /// news. A caller re-presents on `true` and does nothing on `false`, which
    /// is what keeps a surface that reports its size every frame from
    /// re-querying every frame.
    pub fn set_viewport(&mut self, viewport: Rect) -> bool {
        if self.viewport == viewport {
            return false;
        }
        self.viewport = viewport;
        true
    }

    /// Declare the hero `hero` points wide and each stacked tile `tile` points
    /// wide, and say whether that is news — the [`LiveDashboard::set_viewport`]
    /// shape, for the same reason and on the same frame.
    ///
    /// A constrained `hconcat` shares its residual out in proportion to its
    /// items' declared widths, so these two numbers are the split of the page
    /// between the hero and the column beside it. The emitted spec's own pair
    /// puts the hero at [`crate::dashboard::HERO_SHARE`] of the page; the
    /// canvas writes the hero pane's own width, so the hero fills that pane.
    ///
    /// **Numeric, not structural**: the value already there is read through
    /// the same two arms the layout reads it through, so a spec that declares
    /// `width: 620` as an integer is not rewritten as a float it agrees with,
    /// and a frame that asks for the width already declared reports no news. A
    /// re-present per frame is what a structural comparison would cost.
    ///
    /// `false`, and no write, for a spec whose root is not the shape
    /// [`crate::dashboard::Dashboard::to_spec`] emits.
    pub fn set_page_widths(&mut self, hero: f64, tile: f64) -> bool {
        let Some(Component::HConcat(row)) = self.spec.root.as_mut() else {
            return false;
        };
        let [Component::VConcat(left), Component::HSpace(_), Component::VConcat(right)] =
            row.items.as_mut_slice()
        else {
            return false;
        };
        if !matches!(left.items.last(), Some(Component::VSpace(_))) {
            return false;
        }
        let set_item_width = |item: &mut Component, width: f64| -> bool {
            match item {
                Component::Plot(plot) => set_declared_width(plot, width),
                Component::VConcat(nested) => nested
                    .items
                    .first_mut()
                    .and_then(|first| match first {
                        Component::Plot(plot) => Some(set_declared_width(plot, width)),
                        _ => None,
                    })
                    .unwrap_or(false),
                _ => false,
            }
        };
        let mut news = false;
        if let Some(first) = left.items.first_mut() {
            news |= set_item_width(first, hero);
        }
        for item in &mut right.items {
            news |= set_item_width(item, tile);
        }
        news
    }

    /// Clear cached per-mark query results when underlying session tables,
    /// sample rates, or specs change.
    pub(crate) fn invalidate_mark_cache(&mut self) {
        self.mark_cache.clear();
        self.mark_cache_sample = self.coordinator.session().sample();
    }

    /// Current per-plot placement instructions, when active.
    #[must_use]
    pub(crate) fn plot_placements(&self) -> Option<&[PlotPlacement]> {
        self.plot_placements.as_deref()
    }

    /// Whether the current placements compose only a stripped mini-hero plot.
    #[must_use]
    pub(crate) fn is_mini_hero(&self) -> bool {
        self.plot_placements.as_deref().is_some_and(|ps| {
            ps.contains(&PlotPlacement::MiniHero) && !ps.contains(&PlotPlacement::Hero)
        })
    }

    /// Set per-plot placement instructions, returning whether any placement
    /// changed and the page needs re-composing.
    pub(crate) fn set_plot_placements(&mut self, next: Option<Vec<PlotPlacement>>) -> bool {
        if self.plot_placements == next {
            return false;
        }
        if next.is_none() {
            self.invalidate_mark_cache();
        }
        self.plot_placements = next;
        true
    }

    /// Apply a view-only `stackOffset` toggle on the plot at `path` in memory
    /// without recording a persistent document edit or dropping active
    /// crossfilter selections. Returns `Ok(None)` when the plot already shows
    /// `offset`, leaving domain pins and zoom extents untouched.
    pub(crate) fn set_plot_stack_offset(
        &mut self,
        path: &str,
        offset: StackOffset,
    ) -> Result<Option<Composed>, String> {
        if plot_at_path(&self.spec, path).map(resolve_plot_stack_offset) == Some(offset) {
            return Ok(None);
        }
        let mut new_spec = self.spec.clone();
        let edit = brightfield_spec::edit::ChartEdit::SetPlotAttribute {
            plot: ComponentPath(path.to_string()),
            key: STACK_OFFSET_KEY.to_string(),
            value: SpecValue::String(offset.wire_name().to_string()),
        };
        brightfield_spec::edit::apply(&mut new_spec, &edit)
            .map_err(|reason| reason.reason().to_string())?;
        let analysis = analyse_spec(&new_spec).map_err(|e| e.to_string())?;

        let prev_spec = self.spec.clone();
        let prev_pins = self.pins.get(path).cloned();
        let prev_extent = self.view_extents.get(path).cloned();
        let prev_nav = self
            .coordinator
            .session()
            .navigation_extents()
            .get(path)
            .cloned();
        let prev_right_legends = self.right_legends.clone();

        let bins_y = plot_at_path(&new_spec, path).is_some_and(|plot| {
            plot.items.iter().any(|item| {
                matches!(
                    item,
                    Component::Mark(mark)
                        if matches!(
                            mark.options.get("y"),
                            Some(brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::Bin { .. }))
                        ) || matches!(
                            mark.options.get("y"),
                            Some(brightfield_spec::ast::ValueOrParamRef::Value(
                                SpecValue::Transform(computed)
                            )) if computed.as_bin().is_some()
                        )
                )
            })
        });
        // Clear any non-written value-axis pin or zoom extent on this plot so
        // switching between raw counts and `[0, 1]` shares rescales the value
        // axis cleanly while keeping fixed bin axes (such as `xDomain: Fixed`)
        // and active crossfilter selections intact.
        if let Some(pin) = self.pins.get_mut(path) {
            if bins_y {
                if pin.x_written.is_none() {
                    pin.x = None;
                }
            } else if pin.y_written.is_none() {
                pin.y = None;
            }
        }
        if let Some(extent) = self.view_extents.get_mut(path) {
            if bins_y {
                extent.x = None;
            } else {
                extent.y = None;
            }
            if extent.x.is_none() && extent.y.is_none() {
                self.view_extents.remove(path);
            }
        }
        self.right_legends = None;
        self.reload_preserving_state(new_spec, analysis);
        if let Some(mut nav) = prev_nav.clone() {
            if bins_y {
                nav.x = None;
            } else {
                nav.y = None;
            }
            self.coordinator
                .session_mut()
                .set_navigation_extent(path, nav);
        }

        match self.present() {
            Ok(composed) => Ok(Some(composed)),
            Err(e) => {
                if let Ok(prev_analysis) = analyse_spec(&prev_spec) {
                    self.reload_preserving_state(prev_spec, prev_analysis);
                }
                match prev_pins {
                    Some(pin) => {
                        self.pins.insert(path.to_string(), pin);
                    }
                    None => {
                        self.pins.remove(path);
                    }
                }
                match prev_extent {
                    Some(extent) => {
                        self.view_extents.insert(path.to_string(), extent);
                    }
                    None => {
                        self.view_extents.remove(path);
                    }
                }
                if let Some(nav) = prev_nav {
                    self.coordinator
                        .session_mut()
                        .set_navigation_extent(path, nav);
                }
                self.right_legends = prev_right_legends;
                Err(e)
            }
        }
    }

    /// Load `new_spec` into the session in place, keeping the held
    /// selections, so a view-only change leaves a brush where it was
    /// (`count_and_share_then_a_shelf_undo_keep_the_hero_alone`). The plots'
    /// navigation extents are put back after the reload too.
    fn reload_preserving_state(&mut self, new_spec: Spec, analysis: SpecAnalysis) {
        let saved_nav: Vec<(String, NavigationExtent)> = self
            .coordinator
            .session()
            .navigation_extents()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let saved_selections = self
            .coordinator
            .session()
            .selection_contributions()
            .to_vec();
        for (old_k, _) in &saved_nav {
            self.coordinator
                .session_mut()
                .set_navigation_extent(old_k, NavigationExtent::default());
        }
        // Swap selection state without executing subscriber marks: the reload
        // immediately retires derived state and the caller re-presents, so
        // the marks run once, in that `present()`.
        for (name, contrib, _) in &saved_selections {
            self.coordinator
                .session_mut()
                .clear_selection_state(name, contrib.clone());
        }
        self.coordinator
            .session_mut()
            .reload_spec(new_spec.clone(), analysis);
        for (path, extent) in saved_nav {
            self.coordinator
                .session_mut()
                .set_navigation_extent(&path, extent);
        }
        for (name, contrib, pred) in saved_selections {
            self.coordinator
                .session_mut()
                .set_selection_state(&name, contrib, pred);
        }

        self.spec = new_spec;
        self.forget_legend_bounds();
        self.pan_zoom_base.clear();
        self.pan_zoom_local.clear();
        self.tell_session_of_rows();
        self.invalidate_mark_cache();
    }

    fn execute_for_present(&mut self) -> ExecutedMarks {
        let mark_count = collect_marks(&self.spec).len();
        let Some(placements) = self.plot_placements.as_deref() else {
            let results = self.coordinator.session_mut().execute_all();
            let mark_query_ms = self
                .coordinator
                .session_mut()
                .take_mark_query_timings(mark_count);
            let facts = unsampled_facts(self.coordinator.session_mut(), results.len());
            return (results, facts, mark_query_ms);
        };

        let active_marks = active_marks_for_placements(&self.spec, placements);
        let current_sample = self.coordinator.session().sample();
        if self.mark_cache_sample != current_sample || self.mark_cache.len() != mark_count {
            self.mark_cache.clear();
            self.mark_cache.resize(mark_count, None);
            self.mark_cache_sample = current_sample;
        }

        let mut results = Vec::with_capacity(mark_count);
        let mut facts = Vec::with_capacity(mark_count);
        for mi in 0..mark_count {
            if !active_marks.contains(&mi) {
                results.push(Ok(Vec::new()));
                facts.push(None);
                continue;
            }
            let sql = self.coordinator.session().emitted_sql_for_mark(mi).ok();
            let cached = sql.as_deref().and_then(|s| {
                self.mark_cache[mi]
                    .as_ref()
                    .filter(|(cached_sql, _)| cached_sql == s)
                    .map(|(_, batches)| batches.clone())
            });
            let result = match cached {
                Some(hit) => Ok(hit),
                None => {
                    let fresh = self.coordinator.session_mut().execute_mark(mi);
                    match (&fresh, sql) {
                        (Ok(batches), Some(s)) => {
                            self.mark_cache[mi] = Some((s, batches.clone()));
                        }
                        (Err(_), _) => self.mark_cache[mi] = None,
                        _ => {}
                    }
                    fresh
                }
            };
            results.push(result);
            let fact = match self.coordinator.session_mut().unsampled_mark_facts(mi) {
                None => None,
                Some(Ok(f)) => Some(f),
                Some(Err(e)) => {
                    eprintln!("warning: unsampled facts for mark {mi}: {e}");
                    None
                }
            };
            facts.push(fact);
        }
        let mark_query_ms = self
            .coordinator
            .session_mut()
            .take_mark_query_timings(mark_count);
        (results, facts, mark_query_ms)
    }

    /// Composite the CURRENT materialisation into a dashboard scene — the first
    /// paint and every post-interaction re-paint go through here.
    ///
    /// Every composite carries the load's diagnostics, including the ones
    /// after an interaction: the spec did not become renderable because
    /// someone dragged a brush, so a re-present that dropped the warnings
    /// would let a single gesture silence them.
    ///
    /// The committed selections are inked here for the same reason, and it is
    /// the same obligation: the picture is rebuilt from scratch on every
    /// gesture, so a path that composed without them would erase the band on
    /// the next brush and leave a filtered dashboard looking unfiltered.
    ///
    /// # Errors
    ///
    /// As [`compose_spec`](super::compose_spec) (returns `Err` when composition fails).
    pub fn present(&mut self) -> Result<Composed, String> {
        self.present_inner(0.0)
    }

    /// [`Self::present`] for a page just loaded, with `clauses` already held by
    /// its selections, so the page composes once and not again when they are
    /// published over it.
    ///
    /// Two pages are composed without them, and the caller publishes them
    /// after. One draws a plot with a `Domain: Fixed` axis or colour, which is
    /// pinned to what its first composition drew and so has to see every row.
    /// The other does not draw under the clauses: the refusal is the clause's,
    /// and is not a reason to refuse the page. That page is tried once more
    /// when the caller publishes them, which is what records the refusal.
    ///
    /// # Errors
    ///
    /// As [`Self::present`], for the page without the clauses.
    pub(crate) fn present_holding(
        &mut self,
        clauses: Vec<(String, ComponentPath, Predicate)>,
    ) -> Result<Composed, String> {
        if clauses.is_empty() || self.first_present_pins_a_domain() {
            return self.present();
        }
        let session = self.coordinator.session_mut();
        for (name, contributor, predicate) in &clauses {
            session.set_selection_state(name, contributor.clone(), predicate.clone());
        }
        if let Ok(composed) = self.present() {
            return Ok(composed);
        }
        let session = self.coordinator.session_mut();
        for (name, contributor, _) in clauses {
            session.clear_selection_state(&name, contributor);
        }
        self.present()
    }

    /// Whether a plot the next [`Self::present`] composes asks for a
    /// `Domain: Fixed`, which that composition pins.
    fn first_present_pins_a_domain(&self) -> bool {
        let placements = self.plot_placements.as_deref();
        collect_plot_nodes(&self.spec)
            .iter()
            .enumerate()
            .filter(|(i, _)| placements.and_then(|p| p.get(*i)) != Some(&PlotPlacement::Skip))
            .any(|(_, (_, node))| !resolve_fixed_domains(node).is_empty())
    }

    fn present_inner(&mut self, pre_query_ms: f64) -> Result<Composed, String> {
        self.composes += 1;
        let query_started = std::time::Instant::now();
        let (results, facts, mark_query_ms) = self.execute_for_present();
        let unselected = rows_without_selection(
            self.coordinator.session_mut(),
            &self.spec,
            &results,
            self.plot_placements.as_deref(),
        );
        // Same reasoning, same seam: a mark that could not be narrowed to the
        // frame has to keep saying so on every repaint, not only the first.
        let beyond = marks_beyond_frame(self.coordinator.session(), &self.spec, results.len());
        // Read on each re-present, the same as the first: this IS the seam
        // that makes the band move under a brush — an interaction lands on
        // the session before `present` is called (see `LiveDashboard::apply`),
        // so the count read here is already under the settled predicate. The
        // test `a_brush_moves_selected_to_the_compiled_predicates_count_and_leaves_total`
        // drives a brush through exactly this second call and reads a moved
        // count back.
        let rows = compute_row_count(self.coordinator.session(), &self.spec);
        let duckdb_query_ms = pre_query_ms + query_started.elapsed().as_secs_f64() * 1000.0;
        let compose_started = std::time::Instant::now();
        // A picture not read yet is drawn by a later page, once it has landed.
        let wanted = crate::pictures::wanted(&self.spec, &results);
        self.pictures.let_go_of_others(&wanted);
        self.pictures.request(&wanted);
        let (pictures, revision) = self.pictures.snapshot();
        self.pictures_drawn = (revision, compose_started);
        let mut composed = compose_from_results(
            &self.spec,
            results,
            &ComposeInputs {
                facts: &facts,
                extents: &self.view_extents,
                beyond_frame: &beyond,
                viewport: self.viewport,
                mode: self.mode,
                session: Some(self.coordinator.session()),
                plot_placements: self.plot_placements.as_deref(),
                mark_query_ms: &mark_query_ms,
                pictures,
                unselected: &unselected,
            },
            &mut self.pins,
            &mut self.right_legends,
        )?
        .with_diagnostics(
            self.diagnostics
                .clone()
                .merged(LoadDiagnostics::from_composition(
                    self.pictures.left_out(&wanted).as_slice(),
                )),
        )
        .with_row_count(rows);
        self.count_unmatched(&mut composed.plots);
        for plot in &composed.plots {
            if plot.pan_zoom.is_empty() || !plot.is_drawn() {
                continue;
            }
            let nav = self.coordinator.session().navigation_extent(&plot.path);
            let view = self.view_extents.get(&plot.path);
            let x_free = nav.is_none_or(|n| n.x.is_none()) && view.is_none_or(|v| v.x.is_none());
            let y_free = nav.is_none_or(|n| n.y.is_none()) && view.is_none_or(|v| v.y.is_none());
            let base = self.pan_zoom_base.entry(plot.path.clone()).or_default();
            if x_free {
                base.x = plot
                    .scales
                    .get(Channel::X)
                    .and_then(|s| s.domain_min().zip(s.domain_max()));
            }
            if y_free {
                base.y = plot
                    .scales
                    .get(Channel::Y)
                    .and_then(|s| s.domain_min().zip(s.domain_max()));
            }
        }
        let dead = dead_shape_toggles(&composed.plots, &self.source_columns);
        if !dead.is_empty() {
            composed = composed.with_diagnostics(LoadDiagnostics::from_composition(&dead));
        }
        // The rows each plot is drawn over now, so an answer found over other
        // rows (before a parameter moved) is not drawn over these. Mini-map
        // previews omit dense-region overlays.
        if !self.is_mini_hero() {
            self.regions
                .note_shown(self.coordinator.session(), &self.spec, &composed.plots);
        }
        composed.legend_acts = self.legend_acts();
        composed.bare = Some(composed.scene.clone());
        self.ink_overlays(&mut composed);
        composed.timings.duckdb_query_ms = duckdb_query_ms;
        composed.timings.compose_ms = compose_started.elapsed().as_secs_f64() * 1000.0;
        Ok(composed)
    }

    /// Draw the overlays again over `composed`, a page this dashboard composed:
    /// its scene becomes its bare scene with the dense regions and committed
    /// selections inked over it as they stand now. The page is not composed
    /// again and no mark is queried (`the_frame_the_regions_land_on_composes_no_page`),
    /// so this is what a region answer that lands costs the window's thread,
    /// in place of a whole [`Self::present`].
    ///
    /// The rows each plot was drawn over are left as [`Self::present`] noted
    /// them, since the page is still that page: an answer found over other
    /// rows is still not drawn over it.
    ///
    /// False, with `composed` unchanged, when it carries no bare scene (it was
    /// not composed by a live dashboard), and the caller presents instead.
    pub fn reink(&self, composed: &mut Composed) -> bool {
        let Some(bare) = composed.bare.as_ref() else {
            return false;
        };
        composed.scene = bare.clone();
        self.ink_overlays(composed);
        true
    }

    /// The overlays [`Self::present`] and [`Self::reink`] draw over the bare
    /// page, in the one order both keep: the regions, then the committed
    /// selections over them. Mini-map previews omit dense-region labels and
    /// contours while keeping committed selections live.
    fn ink_overlays(&self, composed: &mut Composed) {
        if !self.is_mini_hero() {
            ink_regions(composed, &self.regions, self.coordinator.session());
        }
        ink_committed_selections(composed, self.coordinator.session());
    }

    /// Read `name` once into a session-scoped table and point the view at it,
    /// spending at most `budget_bytes` of memory on the copy —
    /// [`brightfield_engine::Session::materialise_source`] on this dashboard's
    /// session, which is where the budget is imposed and what the two units
    /// mean.
    ///
    /// # Errors
    ///
    /// DuckDB's own words when it refuses the copy, including the refusal that
    /// is the budget doing its job: a table that does not fit `budget_bytes`.
    /// The source is left as it was, serving the file.
    pub fn materialise_source(&mut self, name: &str, budget_bytes: u64) -> Result<(), String> {
        // The copy narrows the database's memory settings while it runs.
        // This signals any region run to stop and does not wait for it; every
        // caller today materialises during an open, before a document is
        // attached and so before any region run has started.
        self.regions.stop_all();
        let res = self
            .coordinator
            .session_mut()
            .materialise_source(name, budget_bytes)
            .map_err(|e| e.to_string());
        if res.is_ok() {
            self.invalidate_mark_cache();
        }
        res
    }

    /// Compose `source` from here on, over this dashboard's session and the
    /// views it already holds: the spec is parsed, analysed and swapped into
    /// the session ([`brightfield_engine::Session::reload_spec`]) with no new
    /// DuckDB connection, so a copy already made stays made.
    ///
    /// The diagnostics become the new spec's, and an automatic sample is
    /// decided again, since it depends on the marks.
    ///
    /// # Errors
    ///
    /// The parse or analysis error, in which case nothing changed.
    pub fn reload_str(&mut self, source: &str) -> Result<(), String> {
        let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("Parse error: {e}"))?;
        let spec = parsed.spec;
        let analysis = analyse_spec(&spec).map_err(|e| format!("analysis error: {e}"))?;
        self.diagnostics =
            LoadDiagnostics::collect(None, &spec, &parsed.warnings, &analysis.warnings);
        self.coordinator
            .session_mut()
            .reload_spec(spec.clone(), analysis);
        self.spec = spec;
        self.forget_legend_bounds();
        self.pan_zoom_base.clear();
        self.pan_zoom_local.clear();
        self.plot_placements = None;
        self.unmatched.clear();
        self.tell_session_of_rows();
        self.seed_initial_menu_selections();
        if self.sample_is_automatic {
            let rate = automatic_sample(self.coordinator.session());
            self.coordinator.session_mut().set_sample(rate);
        }
        self.invalidate_mark_cache();
        Ok(())
    }

    /// [`LiveDashboard::present`], with DuckDB asked to explain each statement
    /// the composition issues and the leaves of those plans counted.
    ///
    /// The composition is the same composition, performed by the same code —
    /// this brackets that call rather than reimplementing it, so a statement
    /// added to the composition path is counted without anybody remembering to
    /// count it. That is the same shape, and the same reason, as
    /// [`Session::profile_sources_counting_scans`](brightfield_engine::Session::profile_sources_counting_scans).
    ///
    /// **What is counted is leaves of the physical plan, not statements.** A
    /// query per tile and a `UNION ALL` branch per tile both read the table
    /// once per tile, and only a leaf count tells them apart from the one
    /// statement that reads it once.
    ///
    /// The explaining roughly doubles the statements issued, which is why this
    /// is a separate entry point: a benchmark and a test pay for it and a file
    /// open does not.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::present`].
    pub fn present_counting_scans(&mut self) -> Result<(Composed, ScanTally), String> {
        self.coordinator.session().begin_scan_tally();
        let composed = self.present();
        let tally = self.coordinator.session().take_scan_tally();
        composed.map(|c| (c, tally))
    }

    /// Apply one interaction — push its predicate/param into DuckDB, re-query,
    /// and re-composite. This is the seam: an interaction resolves to a query.
    ///
    /// A [`Interaction::SetParam`] also lands in this handle's spec copy, so
    /// the [`ParamControl`](super::ParamControl)s the next composition surfaces carry the value the
    /// slider was just dragged to — otherwise every re-present would snap the
    /// control back to the spec's boot value while the query ran at the new
    /// one, a lie in whichever direction the reader trusted.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::present`].
    pub fn apply(&mut self, interaction: Interaction) -> Result<Composed, String> {
        if let Interaction::SetParam { name, value } = &interaction {
            if let Some(node @ ParamNode::Value(_)) = self.spec.params.get_mut(name) {
                *node = ParamNode::Value(value.clone());
            }
        }
        // A settled navigation writes BOTH stores from the one value it
        // carries. Leaving the render side to the caller is how a settled zoom
        // ends up querying one range and drawing another.
        //
        // The QUERY store is written speculatively and rolled back below if the
        // extent turns out to draw nothing: see the note on that arm.
        let mut navigated = matches!(interaction, Interaction::Navigate { .. });
        let touched_selection = match &interaction {
            Interaction::Select {
                name, contributor, ..
            } => Some((name.clone(), Some(contributor.clone()))),
            Interaction::ClearSelect { name, .. } => Some((name.clone(), None)),
            _ => None,
        };
        let rollback = match &interaction {
            Interaction::Navigate { plot, extent } => {
                let key = plot.0.clone();
                let previous = self
                    .coordinator
                    .session()
                    .navigation_extent(&key)
                    .cloned()
                    .unwrap_or_default();
                // The automatic rate is a function of the row count inside
                // THIS extent, so it is speculative in exactly the same way
                // the query store's write below is, and for the same reason:
                // an extent that turns out to draw nothing must not leave a
                // rate chosen for it in force.
                let previous_sample = self.coordinator.session().sample();
                self.set_view_extent(&key, view_extent_of(extent));
                Some((key, previous, previous_sample))
            }
            _ => None,
        };
        // If a pan/zoom contributor publishes to a selection, retract any
        // sibling pan/zoom contributor on that same selection so linked plots
        // replace the shared viewport instead of intersecting stale ones.
        if let Some((ref sel_name, Some(ref contrib))) = touched_selection {
            self.clear_other_pan_zoom_contributors(sel_name, contrib);
        }
        let pre_query_started = std::time::Instant::now();
        self.coordinator.session_mut().clear_mark_query_timings();
        if let Some(placements) = &self.plot_placements {
            let active = active_marks_for_placements(&self.spec, placements);
            self.coordinator.apply_state_for(interaction, &active);
        } else {
            self.coordinator.apply(interaction);
        }
        if let Some((ref sel_name, _)) = touched_selection {
            if self.pan_zoom_binds_selection(sel_name) {
                self.sync_pan_zoom_from_selections();
                navigated = true;
            }
        }
        // The ceiling policy is asked again HERE, after the extent has landed
        // on the session but before the re-query it governs: a settled
        // navigation is the gesture that changes what is inside the frame,
        // and that count is what `sample_policy::sample_exponent` — the
        // smallest modulus that brings the plot back under the ceiling — is a
        // function of. `Select`, `ClearSelect` and `SetParam` change which
        // rows pass, not how many are in the frame to begin with, so those
        // are deliberately left off this path.
        //
        // Skipped once `sample_is_automatic` is false: an explicit rate
        // (`--force-sample`, or a caller's own `set_sample`) outranks the
        // policy in both directions, so a zoom must not quietly refine OR
        // coarsen a rate someone named.
        //
        // Writing through the session directly (not `Self::set_sample`) is
        // deliberate: that setter is the caller's declaration that they are
        // choosing the rate, and going through it here would flip
        // `sample_is_automatic` to false on the very re-derivation meant to
        // keep it true — the next zoom would then find the flag off and stop
        // re-asking, which is the one-way ratchet this line rules out.
        if navigated && self.sample_is_automatic {
            let rate = automatic_sample(self.coordinator.session());
            self.coordinator.session_mut().set_sample(rate);
        }
        let pre_query_ms = pre_query_started.elapsed().as_secs_f64() * 1000.0;
        let composed = self.present_inner(pre_query_ms);

        // A gesture onto empty space composes nothing ("No marks rendered
        // successfully"), and the caller keeps the picture it already had. The
        // query store must go back with it: left holding the new extent it
        // would claim the drawn rows are scoped to a range that returned none
        // of them, and every later re-query — a brush, a slider, a full
        // `execute_all` — would re-emit at a range the reader never saw a
        // picture of. The sample rate follows it for the same reason: it was
        // derived from the same rejected extent.
        //
        // The RENDER store is deliberately NOT rolled back. The axes did move,
        // on this step and on every step of the gesture before it; the frame on
        // screen is the moved one, `navigated()` is true because it is, and the
        // reset affordance is offered because pressing it does something. So
        // after a failed settle the two stores disagree ON PURPOSE, and each is
        // true of the half it governs: the render store says where the axes
        // are, the query store says what the rows are. They re-converge on the
        // next settle that draws, or on a reset.
        if let (Err(_), Some((key, previous, previous_sample))) = (&composed, rollback) {
            self.coordinator
                .session_mut()
                .set_navigation_extent(&key, previous);
            self.coordinator.session_mut().set_sample(previous_sample);
            self.invalidate_mark_cache();
        }
        composed
    }

    /// Draw `plot`'s axes at `extent` from the next composite on, WITHOUT
    /// re-querying — what a pan or zoom in progress writes on every step.
    ///
    /// A full extent removes the override, so a reset leaves the map exactly as
    /// a never-navigated dashboard's.
    pub fn set_view_extent(&mut self, plot: &str, extent: ViewExtent) {
        if extent.x.is_none() && extent.y.is_none() {
            self.view_extents.remove(plot);
        } else {
            self.view_extents.insert(plot.to_string(), extent);
        }
    }

    /// Merge `delta` into `plot`'s displayed extent, updating only the axes
    /// `delta` names and keeping the other axis as it stands.
    pub fn merge_view_extent(&mut self, plot: &str, delta: &ViewExtent) {
        let mut merged = self.view_extents.get(plot).cloned().unwrap_or_default();
        if delta.x.is_some() {
            merged.x = delta.x;
        }
        if delta.y.is_some() {
            merged.y = delta.y;
        }
        self.set_view_extent(plot, merged);
    }

    /// Whether any pan/zoom interactor in this spec currently holds a clause in
    /// the session's selection store.
    #[must_use]
    pub fn has_pan_zoom_selection(&self) -> bool {
        let pz_contribs: std::collections::HashSet<ComponentPath> =
            build_pan_zoom_bindings(&self.spec)
                .into_iter()
                .map(|b| b.contributor)
                .collect();
        if pz_contribs.is_empty() {
            return false;
        }
        self.coordinator
            .session()
            .current_selections()
            .values()
            .any(|entries| entries.iter().any(|(c, _)| pz_contribs.contains(c)))
    }

    /// Whether any pan/zoom interactor in this spec binds `selection` on its
    /// `x:` or `y:` axis.
    fn pan_zoom_binds_selection(&self, selection: &str) -> bool {
        build_pan_zoom_bindings(&self.spec).iter().any(|b| {
            b.x_selection.as_deref() == Some(selection)
                || b.y_selection.as_deref() == Some(selection)
        })
    }

    /// Retract clauses held on `selection` by any pan/zoom contributor other
    /// than `keeping` when `keeping` is itself a pan/zoom contributor.
    fn clear_other_pan_zoom_contributors(&mut self, selection: &str, keeping: &ComponentPath) {
        let pz_contribs: std::collections::HashSet<ComponentPath> =
            build_pan_zoom_bindings(&self.spec)
                .into_iter()
                .map(|b| b.contributor)
                .collect();
        if !pz_contribs.contains(keeping) {
            return;
        }
        let stale: Vec<ComponentPath> = self
            .coordinator
            .session()
            .current_selections()
            .get(selection)
            .map(|entries| {
                entries
                    .iter()
                    .filter(|(c, _)| c != keeping && pz_contribs.contains(c))
                    .map(|(c, _)| c.clone())
                    .collect()
            })
            .unwrap_or_default();
        for old in stale {
            self.coordinator
                .session_mut()
                .clear_selection_state(selection, old);
        }
    }

    /// Synchronise plots that declare a pan/zoom interactor so each axis bound
    /// to a selection follows that selection's current interval in
    /// `view_extents` and the session's `navigation_extents`.
    fn sync_pan_zoom_from_selections(&mut self) {
        let bindings = self.coordinator.session().pan_zoom_bindings();
        if bindings.is_empty() {
            return;
        }
        let marks_with_paths = collect_marks_with_paths(&self.spec);
        let mark_plot_paths: Vec<String> = marks_with_paths
            .iter()
            .map(|(_, path)| plot_node_path(path).to_string())
            .collect();
        let is_temporal = |session: &Session, plot_path: &str, col: &str| -> bool {
            mark_plot_paths.iter().enumerate().any(|(mi, mp)| {
                mp == plot_path
                    && session.mark_schema(mi).ok().is_some_and(|schema| {
                        schema.field_with_name(col).ok().is_some_and(|f| {
                            matches!(
                                f.data_type(),
                                arrow::datatypes::DataType::Timestamp(_, _)
                                    | arrow::datatypes::DataType::Date32
                                    | arrow::datatypes::DataType::Date64
                            )
                        })
                    })
            })
        };

        #[derive(Default)]
        struct PlotPanZoomAxes {
            x_bind: Option<(String, Option<ChannelField>)>,
            y_bind: Option<(String, Option<ChannelField>)>,
            x_col: Option<String>,
            y_col: Option<String>,
        }

        // Group bindings by plot path in declaration order.
        let mut plots: indexmap::IndexMap<String, PlotPanZoomAxes> = indexmap::IndexMap::new();
        for b in &bindings {
            let entry = plots.entry(b.parent_plot.0.clone()).or_default();
            if b.axes.moves_x() {
                if entry.x_bind.is_none() {
                    if let Some(sel) = &b.x_selection {
                        entry.x_bind = Some((sel.clone(), b.x_field.clone()));
                    }
                }
                if entry.x_col.is_none() {
                    entry.x_col = b.plot_x_column.clone();
                }
            }
            if b.axes.moves_y() {
                if entry.y_bind.is_none() {
                    if let Some(sel) = &b.y_selection {
                        entry.y_bind = Some((sel.clone(), b.y_field.clone()));
                    }
                }
                if entry.y_col.is_none() {
                    entry.y_col = b.plot_y_column.clone();
                }
            }
        }

        for (plot_path, axes) in plots {
            let local = self.pan_zoom_local.get(&plot_path);
            let x_ext = if let Some((sel, field)) = axes.x_bind {
                selection_interval_for(self.coordinator.session(), &self.spec, &sel, field.as_ref())
                    .or_else(|| local.and_then(|v| v.x))
            } else {
                local.and_then(|v| v.x)
            };
            let y_ext = if let Some((sel, field)) = axes.y_bind {
                selection_interval_for(self.coordinator.session(), &self.spec, &sel, field.as_ref())
                    .or_else(|| local.and_then(|v| v.y))
            } else {
                local.and_then(|v| v.y)
            };
            let nav = NavigationExtent {
                x: x_ext.zip(axes.x_col.as_ref()).and_then(|((lo, hi), col)| {
                    (!is_temporal(self.coordinator.session(), &plot_path, col))
                        .then(|| AxisExtent::new(col.clone(), lo, hi))
                }),
                y: y_ext.zip(axes.y_col.as_ref()).and_then(|((lo, hi), col)| {
                    (!is_temporal(self.coordinator.session(), &plot_path, col))
                        .then(|| AxisExtent::new(col.clone(), lo, hi))
                }),
            };
            let (x_pinned, y_pinned) = plot_at_path(&self.spec, &plot_path)
                .map(|node| {
                    let domains =
                        brightfield_spec::layout::read_domains_in(node, &self.spec.params);
                    let fixed = resolve_fixed_domains(node);
                    (
                        matches!(
                            domains.x,
                            brightfield_spec::layout::DomainReading::Ends { .. }
                        ) || fixed.x,
                        matches!(
                            domains.y,
                            brightfield_spec::layout::DomainReading::Ends { .. }
                        ) || fixed.y,
                    )
                })
                .unwrap_or((false, false));
            let view = if x_ext.is_none() && y_ext.is_none() {
                ViewExtent::default()
            } else {
                let base = self.pan_zoom_base.get(&plot_path);
                ViewExtent {
                    x: x_ext.or_else(|| (!x_pinned).then(|| base.and_then(|b| b.x)).flatten()),
                    y: y_ext.or_else(|| (!y_pinned).then(|| base.and_then(|b| b.y)).flatten()),
                }
            };
            self.set_view_extent(&plot_path, view);
            self.coordinator
                .session_mut()
                .set_navigation_extent(&plot_path, nav);
        }
    }

    /// Settle a declared pan/zoom gesture atomically: publish its interval
    /// clauses (retracting stale pan/zoom clauses on the same selections),
    /// apply any unnamed local axis extents on `plot`, synchronise every linked
    /// plot, and present once.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::present`]. On failure, rolls back the speculative
    /// selection and query-extent changes while leaving `view_extents` on
    /// `plot` at the moved frame.
    pub fn apply_pan_zoom(
        &mut self,
        plot: &str,
        local_view: ViewExtent,
        clauses: Vec<(String, ComponentPath, Predicate)>,
    ) -> Result<Composed, String> {
        let prev_nav: HashMap<String, NavigationExtent> =
            self.coordinator.session().navigation_extents().clone();
        let prev_view = self.view_extents.clone();
        let prev_selections: HashMap<String, Vec<(ComponentPath, Predicate)>> =
            self.coordinator.session().current_selections().clone();
        let prev_local = self.pan_zoom_local.clone();
        let prev_sample = self.coordinator.session().sample();

        let pre_query_started = std::time::Instant::now();
        self.coordinator.session_mut().clear_mark_query_timings();
        let active: std::collections::HashSet<usize> = match &self.plot_placements {
            Some(placements) => active_marks_for_placements(&self.spec, placements),
            None => (0..collect_marks(&self.spec).len()).collect(),
        };

        if local_view.x.is_some() || local_view.y.is_some() {
            let entry = self.pan_zoom_local.entry(plot.to_string()).or_default();
            if local_view.x.is_some() {
                entry.x = local_view.x;
            }
            if local_view.y.is_some() {
                entry.y = local_view.y;
            }
        }
        if clauses.is_empty() {
            // Bump generation even when no selection clause is published.
            let nav = self
                .coordinator
                .session()
                .navigation_extent(plot)
                .cloned()
                .unwrap_or_default();
            self.coordinator.apply_state_for(
                Interaction::Navigate {
                    plot: ComponentPath(plot.to_string()),
                    extent: nav,
                },
                &active,
            );
        } else {
            for (sel, contrib, pred) in clauses {
                self.clear_other_pan_zoom_contributors(&sel, &contrib);
                self.coordinator.apply_state_for(
                    Interaction::Select {
                        name: sel,
                        contributor: contrib,
                        predicate: pred,
                    },
                    &active,
                );
            }
        }
        self.sync_pan_zoom_from_selections();

        if self.sample_is_automatic {
            let rate = automatic_sample(self.coordinator.session());
            self.coordinator.session_mut().set_sample(rate);
        }
        let pre_query_ms = pre_query_started.elapsed().as_secs_f64() * 1000.0;
        let composed = self.present_inner(pre_query_ms);
        if composed.is_err() {
            let current_nav_keys: Vec<String> = self
                .coordinator
                .session()
                .navigation_extents()
                .keys()
                .cloned()
                .collect();
            for k in current_nav_keys {
                self.coordinator
                    .session_mut()
                    .set_navigation_extent(&k, NavigationExtent::default());
            }
            for (k, v) in prev_nav {
                self.coordinator.session_mut().set_navigation_extent(&k, v);
            }
            let current_sel_pairs: Vec<(String, ComponentPath)> = self
                .coordinator
                .session()
                .current_selections()
                .iter()
                .flat_map(|(n, entries)| entries.iter().map(move |(c, _)| (n.clone(), c.clone())))
                .collect();
            for (n, c) in current_sel_pairs {
                self.coordinator.session_mut().clear_selection_state(&n, c);
            }
            for (n, entries) in prev_selections {
                for (c, p) in entries {
                    self.coordinator.session_mut().set_selection_state(&n, c, p);
                }
            }
            self.pan_zoom_local = prev_local;
            self.view_extents = prev_view;
            self.coordinator.session_mut().set_sample(prev_sample);
            self.invalidate_mark_cache();
        }
        composed
    }

    /// Clear every plot's navigation extent and every pan/zoom selection clause
    /// in one atomic re-present, leaving brush and click selections untouched.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::present`].
    pub fn reset_navigation_all(&mut self) -> Result<Composed, String> {
        let pz_contribs: std::collections::HashSet<ComponentPath> =
            build_pan_zoom_bindings(&self.spec)
                .into_iter()
                .map(|b| b.contributor)
                .collect();
        let pz_clauses: Vec<(String, ComponentPath)> = self
            .coordinator
            .session()
            .current_selections()
            .iter()
            .flat_map(|(name, entries)| {
                entries
                    .iter()
                    .filter(|(c, _)| pz_contribs.contains(c))
                    .map(move |(c, _)| (name.clone(), c.clone()))
            })
            .collect();
        let nav_paths: Vec<String> = self
            .view_extents
            .keys()
            .chain(self.coordinator.session().navigation_extents().keys())
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        self.pan_zoom_local.clear();

        let pre_query_started = std::time::Instant::now();
        self.coordinator.session_mut().clear_mark_query_timings();
        let active: std::collections::HashSet<usize> = match &self.plot_placements {
            Some(placements) => active_marks_for_placements(&self.spec, placements),
            None => (0..collect_marks(&self.spec).len()).collect(),
        };

        for (name, contrib) in pz_clauses {
            self.coordinator.apply_state_for(
                Interaction::ClearSelect {
                    name,
                    contributor: contrib,
                },
                &active,
            );
        }
        for path in nav_paths {
            self.set_view_extent(&path, ViewExtent::default());
            self.coordinator.apply_state_for(
                Interaction::Navigate {
                    plot: ComponentPath(path),
                    extent: NavigationExtent::default(),
                },
                &active,
            );
        }
        self.sync_pan_zoom_from_selections();
        if self.sample_is_automatic {
            let rate = automatic_sample(self.coordinator.session());
            self.coordinator.session_mut().set_sample(rate);
        }
        let pre_query_ms = pre_query_started.elapsed().as_secs_f64() * 1000.0;
        self.present_inner(pre_query_ms)
    }

    /// What each plot's axes are currently drawn at.
    #[must_use]
    pub fn view_extents(&self) -> &ViewExtents {
        &self.view_extents
    }

    /// What each `Domain: Fixed` plot is pinned to, as captured so far.
    #[must_use]
    pub fn pins(&self) -> &PlotPins {
        &self.pins
    }

    /// What each plot's QUERIES are currently filtered to — the session's own
    /// store, the durable half. Read by the gate that holds the two in step.
    #[must_use]
    pub fn query_extents(&self) -> &std::collections::HashMap<String, NavigationExtent> {
        self.coordinator.session().navigation_extents()
    }

    /// The marks of `plot` that did NOT rescope under the extent it is held
    /// at — see [`brightfield_engine::Session::declined_navigation`].
    ///
    /// Empty for a plot at full extent. Read live rather than remembered: it is
    /// a property of the extent currently in force, and a cached copy would go
    /// on claiming a mark is unscoped after a reset widened the frame back out.
    #[must_use]
    pub fn declined_navigation(&self, plot: &str) -> Vec<DeclinedMark> {
        self.coordinator.session().declined_navigation(plot)
    }

    /// Set the pushed-down sample rate every later query carries — including
    /// every re-query a brush, a click or a slider triggers, which is the
    /// point of holding it on the session rather than on the call.
    ///
    /// A settled navigation is the one exception: it re-asks the policy for
    /// the row count inside its (possibly narrower, possibly wider) extent
    /// rather than carrying this rate forward unchanged — see [`Self::apply`].
    /// Calling this method is what turns that re-asking OFF: from here on the
    /// rate is the caller's, in both directions, until this is called again.
    pub fn set_sample(&mut self, sample: Option<SampleRate>) {
        self.sample_is_automatic = false;
        self.coordinator.session_mut().set_sample(sample);
        self.invalidate_mark_cache();
    }

    /// The live coordinator, for surfaces that read the session directly (a grid
    /// at a step, distinct-value option lists) or hold the interrupt handle.
    pub fn coordinator(&mut self) -> &mut Coordinator {
        &mut self.coordinator
    }

    /// This dashboard's region runs and their answers.
    #[must_use]
    pub fn regions(&self) -> &RegionsWorker {
        &self.regions
    }

    /// The region drawn on `plot` that the plot's own selection holds, which
    /// the page outlines heavier: `None` when it holds no region's cells, or
    /// holds cells selected over an extent other than the one drawn.
    #[must_use]
    pub fn held_region(&self, plot: &PlotHandle) -> Option<usize> {
        crate::regions::held_region(&self.regions, self.coordinator.session(), plot)
    }

    /// Whether `plot` offers the switch that turns its regions off and on:
    /// [`crate::regions::offers_regions_switch`] over this dashboard's session.
    #[must_use]
    pub fn offers_regions_switch(&self, plot: &PlotHandle) -> bool {
        crate::regions::offers_regions_switch(self.coordinator.session(), &self.spec, plot)
    }

    /// The selection a click at `local` (pixels inside `plot`'s own rect)
    /// makes on a drawn region: [`crate::regions::region_clause_at`].
    #[must_use]
    pub fn region_clause_at(&self, plot: &PlotHandle, local: (f64, f64)) -> Option<Predicate> {
        crate::regions::region_clause_at(&self.regions, plot, local)
    }

    /// [`Self::regions`], to set its wake or take its answers.
    pub fn regions_mut(&mut self) -> &mut RegionsWorker {
        &mut self.regions
    }

    /// Start a region run for each of `plots` that qualifies and is not
    /// already answered at the extent it is drawn at.
    pub fn request_regions(&mut self, plots: &[PlotHandle]) {
        self.regions.request_for(
            self.coordinator.session(),
            &self.spec,
            plots,
            &self.region_columns,
        );
    }

    /// The pictures the `image` marks draw.
    #[must_use]
    pub fn pictures(&self) -> &PictureStore {
        &self.pictures
    }

    /// Draw from `pictures` in place of this dashboard's own: what a page
    /// rebuilt from another does before its first [`Self::present`].
    pub fn set_pictures(&mut self, pictures: PictureStore) {
        self.pictures = pictures;
    }

    /// Whether pictures have landed that the page drawn last does not show.
    #[must_use]
    pub fn owes_pictures(&self) -> bool {
        let (revision, since) = self.pictures_drawn;
        self.pictures.owes_a_redraw(revision, since)
    }

    /// The table's columns as the open profiled them, for the region names.
    pub fn set_region_columns(&mut self, columns: Vec<KnownColumn>) {
        self.region_columns = columns;
    }

    /// Record the component paths of the `chart:` entries resolved when this
    /// dashboard was loaded. Plots at or inside these paths come from saved
    /// chart files and take no edits here.
    pub fn set_named_chart_paths(&mut self, paths: Vec<String>) {
        self.named_chart_paths = paths;
    }

    /// Component paths of the `chart:` entries this dashboard resolved.
    #[must_use]
    pub fn named_chart_paths(&self) -> &[String] {
        &self.named_chart_paths
    }

    /// Whether `plot_path` comes from a named chart entry (at or inside one of
    /// [`Self::named_chart_paths`]).
    #[must_use]
    pub fn is_named_chart_path(&self, plot_path: &str) -> bool {
        crate::dashboard_file::path_is_named_chart(&self.named_chart_paths, plot_path)
    }

    /// Whether the dashboard names any saved charts.
    #[must_use]
    pub fn names_charts(&self) -> bool {
        !self.named_chart_paths.is_empty()
    }

    /// What [`Self::set_region_columns`] was last given.
    #[must_use]
    pub fn region_columns(&self) -> &[KnownColumn] {
        &self.region_columns
    }

    /// The region job for `plot` at the extent it is drawn at, for a caller
    /// that runs it itself.
    #[must_use]
    pub fn region_job(&self, plot: &PlotHandle) -> Option<RegionJob> {
        RegionJob::for_plot(
            self.coordinator.session(),
            &self.spec,
            plot,
            &self.region_columns,
        )
    }

    /// **The nearest drawn row to a point on one of this dashboard's marks.**
    ///
    /// Straight to the session, deliberately not through
    /// [`Coordinator::apply`]: a hover is a question, not an interaction. It
    /// pushes no predicate, it produces no [`Interaction`], and it leaves
    /// [`Coordinator::generation`] where it found it, so no downstream reader
    /// re-composites and none treats the answer as a new state of the picture —
    /// `a_hover_is_not_an_interaction` holds the three of them.
    ///
    /// # Errors
    ///
    /// As [`brightfield_engine::Session::nearest_row`].
    // The Err variant is the engine's own error type, at the engine's own size,
    // on the same terms as `data_grid::fetch_page`: boxing it at this one seam
    // would leave the hover as its single boxed consumer, and its one caller
    // unwraps it into an `Option` on the next line.
    #[allow(clippy::result_large_err)]
    pub fn nearest_row(
        &mut self,
        mark: usize,
        probe: &NearestProbe,
    ) -> Result<NearestRead, brightfield_engine::error::EngineError> {
        self.coordinator.session_mut().nearest_row(mark, probe)
    }

    /// As [`brightfield_engine::Session::bin_at`].
    ///
    /// Straight to the session, not through [`Coordinator::apply`], for the
    /// same reason [`Self::nearest_row`] is: a hover is a question, not an
    /// interaction.
    ///
    /// # Errors
    ///
    /// As [`brightfield_engine::Session::bin_at`].
    #[allow(clippy::result_large_err)]
    pub fn bin_at(
        &mut self,
        mark: usize,
        probe: &BinProbe,
    ) -> Result<Option<BinRead>, brightfield_engine::error::EngineError> {
        self.coordinator.session_mut().bin_at(mark, probe)
    }

    /// Put on each keyed map in `plots` the rows of its table that matched no
    /// shape ([`ShapeLayer::unmatched`]), read once per table and kept. A
    /// count that cannot be read is said on stderr and leaves the map with
    /// none, so it draws no note.
    fn count_unmatched(&mut self, plots: &mut [PlotHandle]) {
        for shapes in plots.iter_mut().filter_map(|p| p.shapes.as_mut()) {
            let (Some(table), Some(key)) = (&shapes.table, &shapes.key) else {
                continue;
            };
            let Some(column) = self.source_columns.get(table) else {
                continue;
            };
            let session = self.coordinator.session();
            let counted = self.unmatched.entry(table.clone()).or_insert_with(|| {
                session
                    .unmatched(table, &key.key, column)
                    .map_err(|e| eprintln!("warning: {e}"))
                    .ok()
            });
            shapes.unmatched.clone_from(counted);
        }
    }

    /// **The clause a click on row `row` of `shapes` selects**: every row of
    /// the layer's table matched to that shape, named by the analyst's own
    /// column, so the other plots, which read that column, narrow to them.
    ///
    /// A country written two ways ("UK" and "United Kingdom") is one shape,
    /// and the clause holds both spellings, read from the table as they are
    /// written (`a_click_selects_every_spelling_of_the_country`). `None` when
    /// the layer is not keyed, the model names no column it was matched from,
    /// the shape has no key, or no row matched it.
    pub fn shape_clause(
        &mut self,
        shapes: &ShapeLayer,
        row: usize,
    ) -> Option<brightfield_engine::SqlPredicate> {
        use brightfield_sql::ir::ScalarValue;
        let table = shapes.table.as_ref()?;
        let key = shapes.key.as_ref()?;
        let column = self.source_columns.get(table)?;
        let value = shapes.keys.get(row)?.as_ref()?;
        let quote = crate::sql_ident::quote;
        let sql = format!(
            "SELECT DISTINCT CAST({col} AS VARCHAR) FROM {table} WHERE {key} = '{value}' AND {col} IS NOT NULL ORDER BY 1",
            col = quote(column),
            table = quote(table),
            key = quote(&key.key),
            value = value.replace('\'', "''"),
        );
        let batches = match self.coordinator.session_mut().execute_uncached(&sql) {
            Ok(batches) => batches,
            Err(e) => {
                eprintln!("warning: the rows of the shape clicked could not be read: {e}");
                return None;
            }
        };
        let values: Vec<ScalarValue> = batches
            .iter()
            .filter_map(|batch| text_column(batch, batch.schema().field(0).name()))
            .flatten()
            .flatten()
            .map(ScalarValue::Text)
            .collect();
        (!values.is_empty()).then(|| brightfield_engine::SqlPredicate::Point {
            column: quote(column),
            values,
            meta: None,
        })
    }

    /// How many DuckDB executes this dashboard's session has performed.
    ///
    /// Surfaced here because the counter is how a test asks "did that frame
    /// issue a query", and the question is asked of the *dashboard* by the
    /// pair that hold the pointer-stillness gate —
    /// `a_sweep_across_a_plot_issues_no_query` and
    /// `a_rest_issues_exactly_one_query_however_long_it_lasts`. Reading it
    /// needs no `&mut`, which is what lets a test take it around a frame it is
    /// also drawing.
    #[must_use]
    pub fn executes(&self) -> usize {
        self.coordinator.session().duckdb_execute_count()
    }

    /// How many pages [`Self::present`] has composed. A frame that changes
    /// only an overlay ([`Self::reink`]) composes none, and a test reads this
    /// around such a frame to hold it to that: [`Self::executes`] cannot tell,
    /// since a whole compose is served from the session's cache.
    #[must_use]
    pub const fn composes(&self) -> usize {
        self.composes
    }

    /// How many distinct SQL strings the session's renderer-side cache holds.
    ///
    /// The other half of the pair above. A hover read that went through the
    /// caching path would move this, and a stream of one-shot pointer
    /// positions would evict the chart's own results out of the LRU —
    /// `a_hover_read_raises_the_execute_count_without_touching_the_cache`.
    #[must_use]
    pub fn sql_cache_len(&self) -> usize {
        self.coordinator.session().sql_cache_len()
    }

    /// **The mark index this dashboard's rows are read at** by a surface that
    /// is not a plot — [`presenting_rows_mark`] over the spec this dashboard
    /// was composed from.
    ///
    /// It lives here because the spec does: the grid pane holds a `ChartDoc`,
    /// the `ChartDoc` holds this, and the alternative — the pane reaching for
    /// the spec itself — is how a second copy of the rule gets written. There
    /// is one rule and this is the only way to it from a pane.
    #[must_use]
    pub fn rows_mark(&self) -> usize {
        presenting_rows_mark(&self.spec)
    }

    /// Contributor path strings for the declared pan/zoom interactors in this
    /// spec, so brush/click-only surfaces (`rows_narrowed`,
    /// `chart_gesture_clauses`) can exclude pan/zoom viewport clauses.
    fn pan_zoom_contributor_paths(&self) -> Vec<String> {
        build_pan_zoom_bindings(&self.spec)
            .into_iter()
            .map(|b| b.contributor.0)
            .collect()
    }

    /// **Whether the rows read at [`Self::rows_mark`] are narrowed by a
    /// selection now**: that mark's `filterBy:` names a selection holding a
    /// clause ([`Self::selection_clauses`]). One written `empty: true` that
    /// holds no clause keeps the rows out as well, but there is no selection to
    /// clear, so it is not a narrowing. Neither is a selection that only
    /// highlights, or one the rows mark is not filtered by, which leaves those
    /// rows as they are.
    #[must_use]
    pub fn rows_narrowed(&self) -> bool {
        let Some((_, Some(by))) = self.rows_read() else {
            return false;
        };
        // The grid's own clause is a filter the grid already shows, and a
        // pan/zoom viewport clause is cleared by Reset view rather than Clear
        // selection.
        let pz = self.pan_zoom_contributor_paths();
        let mut skip: Vec<&str> = Vec::with_capacity(1 + pz.len());
        skip.push(crate::app::GRID_CONTRIBUTOR);
        skip.extend(pz.iter().map(String::as_str));
        self.clauses_apart_from(&skip)
            .iter()
            .any(|(name, _)| name == by)
    }

    /// **What each live selection currently HOLDS**, as `(name, clause)` pairs
    /// ordered by name — the store's own values, resolved through the very
    /// [`compile_selection`] every emitted query resolves them through, so a
    /// surface that shows one of these clauses is showing the string DuckDB
    /// was handed rather than a second rendering of it.
    ///
    /// Sorted because the store is a `HashMap`: iteration order is arbitrary
    /// and a readout that reordered itself between frames would read as
    /// flicker.
    ///
    /// **Held, not applied** — the distinction the wording of any readout over
    /// this has to keep:
    ///
    /// - Under `select: crossfilter` each consumer drops a *different* clause
    ///   (its own), so no single consumer's WHERE can stand for the value.
    ///   [`NO_SELF_EXCLUDE`] drops none, which is the value itself.
    /// - A static `data.filter`, a navigation extent pushed into a plot's
    ///   query, and a pushed-down sample rate all add to the executed WHERE
    ///   and appear in no selection store, so this is a floor on what ran, not
    ///   the whole of it.
    /// - Under `highlight, by: $sel` the clause is projected as a per-row
    ///   boolean and DIMS rather than filtering. The clause is the same string;
    ///   what it does to the rows is not.
    ///
    /// A selection with no live contributor, or one whose contributors compile
    /// to `TRUE` (nothing constrained), is absent — the empty state is an empty
    /// list, never a `WHERE TRUE` nobody drew.
    ///
    /// **`TRUE` is the only value dropped, and `FALSE` is deliberately not.**
    /// A region dragged over no mark holds a clause that keeps no row, and
    /// `$name = FALSE` is the honest line for it: the selection admits no rows,
    /// which is a fact to show rather than a rest state to hide. A click never
    /// holds one, since the click that takes the last value away clears the
    /// clause. `TRUE` is filtered because `compile_selection` returns it for a
    /// selection with no live contributor.
    ///
    /// A selection created only by an `as:` binding and never declared in
    /// `params:` — `highlight.yaml`'s `$range` — resolves through
    /// [`selection_node`], as the emit path does. Skipping those names would
    /// go silent on exactly the specs whose selection is born from the gesture rather than declared ahead of
    /// it. A declared VALUE param of the same name is not a selection and is
    /// skipped, as it is at emit.
    #[must_use]
    pub fn selection_clauses(&self) -> Vec<(String, Predicate)> {
        self.clauses_apart_from(&[])
    }

    /// The selection clauses held by chart gestures alone — excluding the
    /// grid's own `where` clause ([`crate::app::GRID_CONTRIBUTOR`]).
    #[must_use]
    pub fn gesture_selection_clauses(&self) -> Vec<(String, Predicate)> {
        self.clauses_apart_from(&[crate::app::GRID_CONTRIBUTOR])
    }

    /// The selection clauses held by gestures on charts alone: without the
    /// grid's `where`, without the column explorer's condition
    /// ([`crate::explorer_filter::EXPLORER_CONTRIBUTOR`]), and without pan/zoom
    /// viewport clauses (which are navigation state cleared by Reset view).
    #[must_use]
    pub fn chart_gesture_clauses(&self) -> Vec<(String, Predicate)> {
        let pz = self.pan_zoom_contributor_paths();
        let mut skip: Vec<&str> = Vec::with_capacity(2 + pz.len());
        skip.push(crate::app::GRID_CONTRIBUTOR);
        skip.push(crate::explorer_filter::EXPLORER_CONTRIBUTOR);
        skip.extend(pz.iter().map(String::as_str));
        self.clauses_apart_from(&skip)
    }

    /// Whether a gesture on a chart holds a clause in the selection the rows
    /// read at [`Self::rows_mark`] are filtered by: what a control that clears
    /// or keeps the chart's selection acts on.
    #[must_use]
    pub fn rows_selected_on_a_chart(&self) -> bool {
        self.rows_selection().is_some_and(|by| {
            self.chart_gesture_clauses()
                .iter()
                .any(|(name, _)| *name == by)
        })
    }

    /// Whether the reader has used a control of the page since it loaded.
    #[must_use]
    pub const fn controls_used(&self) -> bool {
        self.controls_used
    }

    /// Record that the reader used a control of the page.
    pub(crate) const fn note_control_used(&mut self) {
        self.controls_used = true;
        self.controls_told = false;
    }

    /// Record that a banner told the reader a run kept the page for a control.
    pub(crate) const fn note_control_told(&mut self) {
        self.controls_told = true;
    }

    /// Let go of a control the reader has been told of, as the next run lands.
    pub(crate) const fn let_told_control_go(&mut self) {
        if self.controls_told {
            self.controls_used = false;
            self.controls_told = false;
        }
    }

    /// Whether a gesture on a chart narrows what any plot of the page draws:
    /// the rows of [`Self::rows_selected_on_a_chart`], or those of another
    /// mark. A selection that only highlights narrows none. The clauses of the
    /// page's inputs are left out: what the reader chose there is
    /// [`Self::controls_used`], and a page sets a menu's own default, and a
    /// table's row under a resting pointer, by itself.
    #[must_use]
    pub fn gesture_narrows_a_plot(&self) -> bool {
        let inputs: Vec<String> = brightfield_spec::layout::collect_input_nodes(&self.spec)
            .iter()
            .flat_map(|(path, _)| {
                ["menu", "search", "slider", "table"].map(|kind| format!("{path}/input[{kind}]"))
            })
            .collect();
        let mut skip: Vec<&str> = inputs.iter().map(String::as_str).collect();
        skip.push(crate::app::GRID_CONTRIBUTOR);
        skip.push(crate::explorer_filter::EXPLORER_CONTRIBUTOR);
        let pz = self.pan_zoom_contributor_paths();
        skip.extend(pz.iter().map(String::as_str));
        let of_the_rows = self.rows_selection();
        let marks = collect_marks(&self.spec);
        let filters = |name: &str| {
            of_the_rows.as_deref() == Some(name)
                || marks.iter().any(|mark| {
                    matches!(&mark.data, Some(MarkData::From { filter_by: Some(by), .. })
                        if by.0 == name)
                })
        };
        self.clauses_apart_from(&skip)
            .iter()
            .any(|(name, _)| filters(name))
    }

    /// The selection the rows read at [`Self::rows_mark`] are filtered by,
    /// when that mark names one.
    #[must_use]
    pub fn rows_selection(&self) -> Option<String> {
        self.rows_read()?.1.map(str::to_string)
    }

    /// **What narrows the rows read at [`Self::rows_mark`], as DuckDB SQL**:
    /// the clause the selection that mark is filtered by holds, without the
    /// contributors named in `skip`. `None` when the mark is filtered by no
    /// selection, or the selection holds no clause apart from theirs. One
    /// written `empty: true` is `FALSE` until something is selected.
    #[must_use]
    pub fn rows_selection_sql(&self, skip: &[&str]) -> Option<String> {
        let by = self.rows_selection()?;
        self.clause_apart_from(&by, skip)
            .map(|clause| self.clause_sql(&clause))
    }

    /// `clause` as SQL to run away from the page. A brush over an expression holds
    /// the expression with its params still named, so that the charts it
    /// filters follow them; text that leaves the page holds their present
    /// values instead. The table it was read over is not called `source` there,
    /// so that name is left out too. A clause with a query anywhere in it keeps
    /// the name throughout, in the brushes joined to it as well, and needs a table
    /// of that name to run over ([`without_source`]).
    #[must_use]
    pub fn clause_sql(&self, clause: &Predicate) -> String {
        without_source(&interpolate_params(
            &clause.to_string(),
            self.coordinator.session().current_params(),
        ))
    }

    /// [`Self::selection_clauses`] without the clauses of the contributors
    /// named in `skip`.
    fn clauses_apart_from(&self, skip: &[&str]) -> Vec<(String, Predicate)> {
        let live = self.coordinator.session().current_selections();
        let mut held: Vec<(String, Predicate)> = live
            .iter()
            .filter(|(_, contributors)| !contributors.is_empty())
            .filter_map(|(name, _)| Some((name.clone(), self.clause_apart_from(name, skip)?)))
            .collect();
        held.sort_by(|(a, _), (b, _)| a.cmp(b));
        held
    }

    /// What the selection `name` lets through, without the clauses of the
    /// contributors named in `skip`. `None` when it narrows no rows, and when
    /// the clauses it holds are the skipped ones.
    ///
    /// One nobody has touched holds no clause and still lets no row through
    /// when it is written `empty: true`, so it is answered here and is absent
    /// from [`Self::selection_clauses`].
    fn clause_apart_from(&self, name: &str, skip: &[&str]) -> Option<Predicate> {
        let node = selection_node(&self.spec, name)?;
        let live = self.coordinator.session().current_selections();
        let contributors = live.get(name).map_or(&[][..], |held| held.as_slice());
        let by_source: Vec<(String, Predicate)> = contributors
            .iter()
            .filter(|(path, _)| !skip.contains(&path.0.as_str()))
            .map(|(path, predicate)| (path.0.clone(), predicate.clone()))
            .collect();
        if by_source.is_empty() && !contributors.is_empty() {
            return None;
        }
        let clause = compile_selection(&node, NO_SELF_EXCLUDE, &by_source);
        (clause != Predicate::True).then_some(clause)
    }

    /// The clause `contributor` is currently holding in the selection `name`,
    /// if any.
    ///
    /// The live per-contributor slot, read through
    /// [`Session::contributor_predicate`](brightfield_engine::Session::contributor_predicate)
    /// rather than through a copy this crate keeps: an interactor writing the
    /// same `(selection, contributor)` identity writes this slot, so a gesture
    /// that replaces or retracts the clause is observed here instead of
    /// desynchronising a mirror. The legend toggle already decides
    /// dispatch-versus-clear from it; this is the same read for a plot's own
    /// point gesture.
    #[must_use]
    pub fn held_clause(&self, name: &str, contributor: &ComponentPath) -> Option<&Predicate> {
        self.coordinator
            .session()
            .contributor_predicate(name, &contributor.0)
    }

    /// Keep the rectangle a region was drawn as, in place of its last one.
    pub(crate) fn keep_region(&mut self, region: RegionDrawn) {
        self.regions_drawn.retain(|r| !r.replaced_by(&region));
        self.regions_drawn.push(region);
    }

    /// The rectangles [`Self::keep_region`] kept.
    pub(crate) fn regions_drawn(&self) -> &[RegionDrawn] {
        &self.regions_drawn
    }

    /// Each legend of the file that names a selection, with what that
    /// selection holds of the legend's column now: the clause a click on the
    /// legend adds to or takes from ([`Self::standing_clause`]).
    #[must_use]
    pub fn legend_acts(&self) -> Vec<crate::legend::LegendAct> {
        brightfield_spec::analysis::build_legend_bindings(&self.spec, &mut Vec::new())
            .into_iter()
            .map(|binding| {
                let standing = self.standing_clause(&binding.selection, &binding.contributor);
                let bound = self.legend_bound(&binding);
                crate::legend::LegendAct::new(binding, standing, bound)
            })
            .collect()
    }

    /// How the column `binding`'s legend filters by writes a value, read from
    /// the type the first mark of the legend's plot that returns the column
    /// gives it. A number where no mark returns it, as in a plot with no
    /// marks. Asked of the engine once for each legend, plot and column and
    /// kept until the spec is loaded again
    /// ([`Self::forget_legend_bounds`]), since a loaded spec's tables keep
    /// their types.
    fn legend_bound(&self, binding: &brightfield_spec::analysis::LegendBinding) -> AxisBound {
        let key = (
            binding.legend_path.0.clone(),
            binding.plot_path.0.clone(),
            binding.column.clone(),
        );
        if let Some(bound) = self
            .legend_bounds
            .lock()
            .ok()
            .and_then(|b| b.get(&key).copied())
        {
            return bound;
        }
        let session = self.coordinator.session();
        let bound = brightfield_sql::collect_plot_groups(&self.spec)
            .into_iter()
            .filter(|group| group.plot_path == binding.plot_path.0)
            .flat_map(|group| group.mark_indices)
            .find_map(|mark| {
                let schema = session.mark_schema(mark).ok()?;
                let field = schema.field_with_name(&binding.column).ok()?;
                Some(super::compose::axis_bound_from_type(field.data_type()))
            });
        if let (Some(bound), Ok(mut kept)) = (bound, self.legend_bounds.lock()) {
            kept.insert(key, bound);
        }
        bound.unwrap_or_default()
    }

    /// Drop what [`Self::legend_bound`] kept, so each legend's column is asked
    /// for its type again. Called wherever the spec is loaded again: a legend
    /// at the same place in the new spec can read another column, or a column
    /// of the same name from another table, where it is another type.
    fn forget_legend_bounds(&mut self) {
        match self.legend_bounds.get_mut() {
            Ok(kept) => kept.clear(),
            Err(poisoned) => poisoned.into_inner().clear(),
        }
    }

    /// The clause a click adds to or takes from: `contributor`'s own, or under
    /// a `single` selection whichever stands, since a clause there replaces
    /// every other.
    #[must_use]
    pub fn standing_clause(&self, name: &str, contributor: &ComponentPath) -> Option<&Predicate> {
        let single = selection_node(&self.spec, name).is_some_and(|node| {
            node.select == brightfield_spec::vocab::SelectionResolution::Single
        });
        if !single {
            return self.held_clause(name, contributor);
        }
        let held = self.coordinator.session().current_selections().get(name)?;
        held.last().map(|(_, predicate)| predicate)
    }

    /// What the plain value `name` is set to now.
    #[must_use]
    pub fn param_value(&self, name: &str) -> Option<&SpecValue> {
        self.coordinator.session().current_params().get(name)
    }

    /// The local files this dashboard's spec reads through `file:` data
    /// sources — see [`spec_data_files`], which this delegates to over the
    /// held spec.
    #[must_use]
    pub fn data_files(&self, spec_dir: Option<&Path>) -> Vec<PathBuf> {
        spec_data_files(&self.spec, spec_dir)
    }
}

/// **Draw each plot's own committed selection onto the dashboard scene** — the
/// half of a cross-filter that had no picture.
///
/// The receiving plot narrows and says so by narrowing. The plot the gesture
/// happened on says nothing once the pointer is up: the brush rectangle is an
/// egui quad painted from the drag state, and a committed selection lived only
/// as a predicate in the engine. This is where it acquires ink.
///
/// Applied to the composed dashboard rather than threaded through
/// [`compose_from_results`] because a [`PlotHandle`] already carries the
/// inputs the band needs — the placed rect, the layout, and the *displayed*
/// scales the gesture inverted through.
fn ink_committed_selections(composed: &mut Composed, session: &Session) {
    let legends = legend_contributors(composed);
    for plot in &mut composed.plots {
        // A split plot's scales place its first panel, so no band is placed by
        // them.
        if plot.rect.width <= 0.0 || plot.rect.height <= 0.0 || plot.scales.is_split() {
            continue;
        }
        let held = plot_selection(session, plot, None, &legends);
        // The rectangle a press can move is the brush's own, whatever a click
        // on the same plot has chosen beside it.
        let brushed = crate::chart_item::brush_of(plot)
            .map(|brush| plot_selection(session, plot, Some(&brush.contributor), &legends))
            .unwrap_or_default();
        // Raster-local, so the shell's press-inside-the-committed-rectangle
        // test — `chart_item::drive_gestures` — can compare it directly
        // against a raw pointer point without knowing this plot's own
        // margin offset.
        plot.committed_rect =
            committed_selection_rect(&plot.layout, &plot.scales, &brushed).map(|r| {
                SurfaceRect::new(
                    r.x0 + plot.rect.x,
                    r.y0 + plot.rect.y,
                    r.width(),
                    r.height(),
                )
            });
        if held.is_empty() {
            continue;
        }
        let mut band = Scene::new();
        render_committed_selection(&mut band, &plot.layout, &plot.scales, &held);
        composed.scene.append(
            &band,
            Some(kurbo::Affine::translate((plot.rect.x, plot.rect.y))),
        );
    }
}

/// The names the legends of `composed` hold their clauses under.
fn legend_contributors(composed: &Composed) -> Vec<ComponentPath> {
    composed
        .legend_acts
        .iter()
        .map(|act| act.binding.contributor.clone())
        .collect()
}

/// What `plot`'s own gestures are holding right now, read from the live
/// per-contributor selection store.
///
/// Keyed on the contributor's name, which says the plot it came from, so a
/// plot draws the clauses IT contributed and never a sibling's, whatever the
/// selection's resolution mode does with the two downstream. That is what
/// makes the band true under `crossfilter`, where the brushed plot's own query
/// omits its own clause and the rows under the band are therefore unfiltered.
///
/// `only` reads one interaction's clause and leaves out the rest of the plot's.
///
/// `legends` are the names legends hold their clauses under
/// ([`legend_contributors`]). A legend in a plot's own list is named by a path
/// inside that plot, as a gesture is, and what it holds is drawn on the legend:
/// its dimmed rows, or the span over its ramp. So its clause is left out here,
/// and neither draws a band on an axis that shows the legend's column nor
/// takes that axis from the plot's own brush.
fn plot_selection(
    session: &Session,
    plot: &PlotHandle,
    only: Option<&ComponentPath>,
    legends: &[ComponentPath],
) -> CommittedSelection {
    let mut held = CommittedSelection::default();
    // In name order, so of two selections holding one axis the same is drawn
    // on every frame.
    let mut selections: Vec<_> = session.current_selections().iter().collect();
    selections.sort_by_key(|(name, _)| *name);
    for (_, contributors) in selections {
        for (contributor, predicate) in contributors {
            // A resting pointer's row, a region's rows and a pan/zoom viewport
            // are not a brush band.
            let gesture = plot.gestures.iter().find(|g| g.contributor == *contributor);
            let pan_zoom = plot.pan_zoom.iter().any(|p| p.contributor == *contributor);
            let banded = !pan_zoom
                && !gesture
                    .is_some_and(|g| matches!(g.kind, BrushKind::Nearest(_) | BrushKind::Region));
            let asked = only.is_none_or(|only| only == contributor);
            let of_legend = legends.contains(contributor);
            if banded && asked && !of_legend && from_plot(&contributor.0, &plot.path) {
                gather_selected(predicate, plot, gesture, &mut held);
            }
        }
    }
    held
}

/// Fold one contributor's clause into the channels it constrains.
///
/// `And` is walked because an `intervalXY` sweep dispatches one clause per
/// swept axis, `And`-ed. `Or` is deliberately NOT walked: a disjunction of
/// intervals is several disjoint regions, and drawing one of them as though it
/// were the selection is a picture that reads as a narrower filter than the one
/// in force. Nothing is drawn for a shape this cannot represent.
///
/// The first clause naming a channel is the one drawn.
fn gather_selected(
    predicate: &Predicate,
    plot: &PlotHandle,
    gesture: Option<&GestureBinding>,
    held: &mut CommittedSelection,
) {
    match predicate {
        Predicate::And(parts) => {
            for part in parts {
                gather_selected(part, plot, gesture, held);
            }
        }
        Predicate::Interval { column, lo, hi, .. } => {
            let (Some(lo), Some(hi)) = (bound_position(lo), bound_position(hi)) else {
                return;
            };
            if let Some(slot) = channel_slot(plot, gesture, column, held) {
                *slot = Some(Selected::Interval(lo, hi));
            }
        }
        Predicate::Point { column, values, .. } => {
            // A band is named by its label, which for a number or a date is not
            // the value the clause holds.
            let label = |value: &ScalarValue| {
                [Channel::X, Channel::Y]
                    .iter()
                    .filter_map(|channel| plot.scales.get(*channel))
                    .find_map(|scale| {
                        plot.gestures
                            .iter()
                            .filter_map(|g| g.pick.as_ref())
                            .find_map(|pick| pick.band_of(column, value, scale))
                    })
            };
            let categories: Vec<String> = values
                .iter()
                .filter_map(|v| {
                    label(v).or_else(|| match v {
                        ScalarValue::Text(s) => Some(s.clone()),
                        _ => None,
                    })
                })
                .collect();
            if categories.is_empty() || categories.len() != values.len() {
                return;
            }
            if let Some(slot) = channel_slot(plot, gesture, column, held) {
                *slot = Some(Selected::Categories(categories));
            }
        }
        Predicate::Expr(_)
        | Predicate::Param { .. }
        | Predicate::Or(_)
        | Predicate::True
        | Predicate::False => {}
        // A region's cells are not a band on either axis. Their picture is
        // the region's heavier outline, which `crate::regions::ink_regions`
        // draws; leaving them out here also leaves the plot no committed
        // rectangle, so a second click on the region is a click and toggles
        // it off rather than starting a move.
        Predicate::Cells { .. } => {}
        // Drawn by whatever published them, not as a band on an axis.
        Predicate::PointSet { .. } | Predicate::Match { .. } | Predicate::ListContains { .. } => {}
    }
}

/// The channel slot `column` occupies on this plot, when the plot draws that
/// column on a positional channel and has not already taken the slot.
///
/// Matched against the columns the plot itself draws on each axis, so a
/// clause a plot did not draw an axis for gets no band. A binned expression is
/// matched there through the field the plot's own gesture sweeps, on the
/// spelling that gesture writes ([`clause_names_axis`]).
///
/// Any other column is matched on its NAME rather than on its spelling. A clause carries the
/// column as a SQL identifier (`"observed by hour"`) because that is what a
/// WHERE has to say; a plot handle carries the name the mark was bound to
/// (`observed by hour`). Comparing the two strings directly matched neither the
/// gesture's own clause nor a hand-written one — [`crate::sql_ident`] is the
/// one place that knows they are the same column.
fn channel_slot<'a>(
    plot: &PlotHandle,
    gesture: Option<&GestureBinding>,
    column: &str,
    held: &'a mut CommittedSelection,
) -> Option<&'a mut Option<Selected>> {
    if let Some(gesture) = gesture {
        let allows_x = !matches!(gesture.kind, BrushKind::IntervalY | BrushKind::PointY);
        let allows_y = !matches!(gesture.kind, BrushKind::IntervalX | BrushKind::PointX);
        // Match the gesture's own swept field before falling back to the plot's
        // first drawn axis column, so a y brush whose layer reuses the first
        // layer's x column lands on y rather than stealing x.
        if allows_x
            && held.x.is_none()
            && gesture
                .x_field
                .as_ref()
                .is_some_and(|field| clause_names_axis(column, None, Some(field)))
        {
            return Some(&mut held.x);
        }
        if allows_y
            && held.y.is_none()
            && gesture
                .y_field
                .as_ref()
                .is_some_and(|field| clause_names_axis(column, None, Some(field)))
        {
            return Some(&mut held.y);
        }
        if allows_x
            && held.x.is_none()
            && clause_names_axis(column, plot.x_column.as_deref(), gesture.x_field.as_ref())
        {
            return Some(&mut held.x);
        }
        if allows_y
            && held.y.is_none()
            && clause_names_axis(column, plot.y_column.as_deref(), gesture.y_field.as_ref())
        {
            return Some(&mut held.y);
        }
        return None;
    }
    let named = |drawn: Option<&str>, field: fn(&GestureBinding) -> Option<&ChannelField>| {
        let mut swept = plot.gestures.iter().filter_map(field).peekable();
        match swept.peek() {
            None => clause_names_axis(column, drawn, None),
            Some(_) => swept.any(|field| clause_names_axis(column, drawn, Some(field))),
        }
    };
    if named(plot.x_column.as_deref(), |g| g.x_field.as_ref()) && held.x.is_none() {
        return Some(&mut held.x);
    }
    if named(plot.y_column.as_deref(), |g| g.y_field.as_ref()) && held.y.is_none() {
        return Some(&mut held.y);
    }
    None
}

/// Whether a clause's `column` lies on one of a plot's axes, given the name the
/// axis was bound to and the field the plot's own gesture sweeps there.
///
/// A swept column is matched on its name, beside the name the axis was bound
/// to. The two differ when the axis takes its name from an earlier mark: bars
/// of row counts under a dot plot name the axis by their count, and the brush
/// sweeps the dots' column (`a_sweep_over_a_later_marks_column_draws_its_band`).
///
/// A swept expression is matched on the spelling its gesture writes, such as
/// `("revenue" / 1e9)`
/// (`a_sweep_over_a_binned_expression_filters_and_draws_its_band`), and on
/// nothing else: the axis is in the expression's units, not a column's.
fn clause_names_axis(column: &str, drawn: Option<&str>, swept: Option<&ChannelField>) -> bool {
    if let Some(field @ ChannelField::Expression(_)) = swept {
        return field.clause(crate::sql_ident::quote) == column;
    }
    let name = crate::sql_ident::name_of(column);
    [drawn, swept.and_then(ChannelField::column)]
        .into_iter()
        .flatten()
        .any(|axis| name == axis)
}

/// A bound's position in the units its scale reads — microseconds for the two
/// timestamp forms, matching what `Scale::inverse_f64` returned to build them.
/// `None` for a text or true-or-false bound, which no continuous scale can place.
fn bound_position(value: &ScalarValue) -> Option<f64> {
    match value {
        ScalarValue::Float(n) => Some(*n),
        ScalarValue::Int(i) => Some(*i as f64),
        ScalarValue::RawNumber(s) => s.parse::<f64>().ok().filter(|n| n.is_finite()),
        ScalarValue::TimestampMicros(us) | ScalarValue::TimestampTzMicros(us) => Some(*us as f64),
        ScalarValue::Text(_) | ScalarValue::Bool(_) => None,
    }
}

/// Extract the continuous `[lo, hi]` interval held by selection `name` (from
/// `Predicate::Interval` clauses), in the plot scale's units. Returns `None`
/// when `name` holds no interval clause.
fn selection_interval_for(
    session: &Session,
    spec: &Spec,
    name: &str,
    field: Option<&ChannelField>,
) -> Option<(f64, f64)> {
    let entries = session.current_selections().get(name)?;
    let node = selection_node(spec, name)?;
    let by_source: Vec<(String, Predicate)> = entries
        .iter()
        .map(|(path, pred)| (path.0.clone(), pred.clone()))
        .collect();
    let compiled = compile_selection(&node, NO_SELF_EXCLUDE, &by_source);
    predicate_interval_for(&compiled, field)
}

fn predicate_interval_for(pred: &Predicate, field: Option<&ChannelField>) -> Option<(f64, f64)> {
    match pred {
        Predicate::Interval { lo, hi, .. } => {
            let (a, b) = (bound_position(lo)?, bound_position(hi)?);
            Some((a.min(b), a.max(b)))
        }
        Predicate::And(parts) => {
            let matching: Vec<(f64, f64)> = if let Some(f) = field {
                let target = f.clause(crate::sql_ident::quote);
                parts
                    .iter()
                    .filter(
                        |p| matches!(p, Predicate::Interval { column, .. } if *column == target),
                    )
                    .filter_map(|p| predicate_interval_for(p, None))
                    .collect()
            } else {
                Vec::new()
            };
            let intervals: Vec<(f64, f64)> = if !matching.is_empty() {
                matching
            } else {
                parts
                    .iter()
                    .filter_map(|p| predicate_interval_for(p, field))
                    .collect()
            };
            let (mut lo, mut hi) = *intervals.first()?;
            for &(a, b) in &intervals[1..] {
                lo = lo.max(a);
                hi = hi.min(b);
            }
            (lo <= hi).then_some((lo, hi))
        }
        Predicate::Or(parts) => {
            let intervals: Vec<(f64, f64)> = parts
                .iter()
                .filter_map(|p| predicate_interval_for(p, field))
                .collect();
            let (mut lo, mut hi) = *intervals.first()?;
            for &(a, b) in &intervals[1..] {
                lo = lo.min(a);
                hi = hi.max(b);
            }
            Some((lo, hi))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy of a run's table is known by the folder it is in, read whole or
    /// through casts; a data file, and a query that groups a copy's rows, are
    /// not one.
    #[test]
    fn rows_from_run_follows_the_file_the_rows_are_read_from() {
        use crate::data_file::{ROWS, SOURCE};
        let stored = |dash: &LiveDashboard| dash.coordinator.session().stored_row_order();
        let root = tempfile::tempdir().expect("a scratch folder");
        let from_run = |folder: &str, over: Option<&str>| {
            let dir = root.path().join(folder);
            std::fs::create_dir_all(&dir).expect("the copy's folder");
            let file = dir.join("t.csv");
            std::fs::write(&file, "a,b\n2,x\n1,y\n").expect("the rows");
            let data = match over {
                Some(sql) => format!(
                    "  {ROWS}: {{ file: \"{}\" }}\n  {SOURCE}: {sql}\n",
                    file.display()
                ),
                None => format!("  {SOURCE}: {{ file: \"{}\" }}\n", file.display()),
            };
            let spec = format!(
                "data:\n{data}plot:\n  - {{ mark: dot, data: {{ from: {SOURCE} }}, x: a, y: a }}\n"
            );
            stored(&LiveDashboard::load_str(&spec, None).expect("the spec loads"))
        };
        for folder in [
            ".grid",
            ".grid/chart-rows",
            "brightfield-run-table-1-0",
            "brightfield-table-sessions-1-1/00ff/gen-1",
            "brightfield-protocol-tables-ab12",
        ] {
            assert!(from_run(folder, None), "{folder}");
        }
        let cast = format!("SELECT * REPLACE (CAST(a AS DOUBLE) AS a) FROM {ROWS}");
        assert!(from_run(".grid", Some(&cast)), "a cast copy");
        assert!(!from_run("data", None), "a data file");
        assert!(!from_run("data", Some(&cast)), "a cast data file");

        let copy = root.path().join(".grid/t.csv");
        let grouped = format!(
            "data:\n  {ROWS}: {{ file: \"{}\" }}\n  \
             q: SELECT b, count(*) AS a FROM {ROWS} GROUP BY b\n\
             plot:\n  - {{ mark: dot, data: {{ from: q }}, x: a, y: a }}\n",
            copy.display()
        );
        let mut dash = LiveDashboard::load_str(&grouped, None).expect("the spec loads");
        assert!(!stored(&dash), "a query that groups the copy's rows");

        // A chart that derives a column over the copy, as Brightfield writes
        // one, and queries that only borrow its name.
        let named = |folder: &str, sql: &str| {
            let file = root.path().join(folder).join("t.csv");
            let spec = format!(
                "data:\n  t: {{ file: \"{}\" }}\n  t_derived: '{sql}'\n\
                 plot:\n  - {{ mark: dot, data: {{ from: t_derived }}, x: a, y: a }}\n",
                file.display()
            );
            stored(&LiveDashboard::load_str(&spec, None).expect("the spec loads"))
        };
        let derived = crate::data_file::source_spec_deriving(&copy, &["a + 1 AS more".to_string()]);
        let rebound = crate::chart_kinds::rebind_source(&derived, "t").expect("the rewrite");
        let rebound: serde_yaml::Value = serde_yaml::from_str(&rebound).expect("YAML");
        let sql = rebound["data"]["t_derived"].as_str().expect("a query");
        assert!(named(".grid", sql), "derived over a copy: {sql}");
        assert!(!named("data", sql), "derived over a data file");
        for sql in [
            r#"SELECT b, count(*) AS a FROM "t" GROUP BY b"#,
            r#"SELECT DISTINCT a, b FROM "t""#,
            r#"SELECT *, a + 1 AS more FROM "t" ORDER BY a"#,
        ] {
            assert!(!named(".grid", sql), "{sql}");
        }

        // A reload in place says it again for the new spec.
        let whole = format!(
            "data:\n  q: {{ file: \"{}\" }}\n\
             plot:\n  - {{ mark: dot, data: {{ from: q }}, x: a, y: a }}\n",
            copy.display()
        );
        dash.reload_str(&whole).expect("the spec reloads");
        assert!(stored(&dash), "reloaded over the copy");
        dash.reload_str(&grouped).expect("the spec reloads");
        assert!(!stored(&dash), "reloaded over the query");
    }

    const LEGEND_ROWS: &str = "data:\n  t:\n    query: >-\n      \
        SELECT i AS v, i * 2 AS n, DATE '2024-01-01' + CAST(i AS INTEGER) AS day,\n      \
        CASE WHEN i < 5 THEN 'a' ELSE 'b' END AS kind FROM range(10) r(i)\n";

    /// What plot `plot` of `composed` is drawn holding, as
    /// [`ink_committed_selections`] reads it.
    fn drawn_held(dash: &LiveDashboard, composed: &Composed, plot: usize) -> CommittedSelection {
        plot_selection(
            dash.coordinator.session(),
            &composed.plots[plot],
            None,
            &legend_contributors(composed),
        )
    }

    /// A legend in a plot's own list holds its clause under a path inside the
    /// plot. Its range or its names are drawn on the legend and not as a band
    /// on the axis that shows the same column, and the plot's own brush on that
    /// axis keeps its band whichever selection's name sorts first.
    #[test]
    fn a_legends_clause_draws_no_band_on_its_plots_axis() {
        let spec = |legend: &str, brush: &str| {
            format!(
                "{LEGEND_ROWS}plot:\n\
                 - {{ mark: dot, data: {{ from: t }}, x: v, y: n, opacity: v, fill: kind }}\n\
                 - {legend}\n{brush}width: 400\nheight: 300\n"
            )
        };
        let range = "{ legend: opacity, as: $aaa }";

        let mut dash = LiveDashboard::load_str(&spec(range, ""), None).expect("the spec loads");
        let composed = dash.present().expect("the page composes");
        let act = composed.legend_acts[0].clone();
        assert_eq!(act.binding.column, "v");
        assert!(from_plot(
            &act.binding.contributor.0,
            &composed.plots[0].path
        ));
        let composed = dash.apply(act.brush(2.0, 6.0)).expect("the range is held");
        assert!(dash.held_clause("aaa", &act.binding.contributor).is_some());
        assert_eq!(
            drawn_held(&dash, &composed, 0),
            CommittedSelection::default()
        );

        // A list of names over the column on y.
        let names = "{ legend: color, as: $aaa }";
        let by_kind = spec(names, "").replace("y: n", "y: kind");
        let mut dash = LiveDashboard::load_str(&by_kind, None).expect("the spec loads");
        let composed = dash.present().expect("the page composes");
        let act = composed.legend_acts[0].clone();
        assert_eq!(act.binding.column, "kind");
        let composed = dash
            .apply(act.choose(vec![ScalarValue::Text("a".to_string())]))
            .expect("the name is held");
        assert!(dash.held_clause("aaa", &act.binding.contributor).is_some());
        assert_eq!(
            drawn_held(&dash, &composed, 0),
            CommittedSelection::default()
        );

        // Beside a brush on the same axis, whose selection sorts after the
        // legend's.
        let brush = "- { select: intervalX, as: $zzz }\n";
        let mut dash = LiveDashboard::load_str(&spec(range, brush), None).expect("the spec loads");
        let composed = dash.present().expect("the page composes");
        let act = composed.legend_acts[0].clone();
        let brushed = composed.plots[0]
            .gestures
            .iter()
            .find(|g| matches!(g.kind, BrushKind::IntervalX))
            .expect("the plot's brush")
            .contributor
            .clone();
        dash.apply(act.brush(2.0, 6.0)).expect("the range is held");
        let composed = dash
            .apply(Interaction::Select {
                name: "zzz".to_string(),
                contributor: brushed,
                predicate: Predicate::Interval {
                    column: crate::sql_ident::quote("v"),
                    lo: ScalarValue::Float(7.0),
                    hi: ScalarValue::Float(8.0),
                    meta: None,
                },
            })
            .expect("the brush is held");
        assert_eq!(
            drawn_held(&dash, &composed, 0),
            CommittedSelection {
                x: Some(Selected::Interval(7.0, 8.0)),
                y: None,
            }
        );
    }

    /// A spec loaded again in place asks each legend's column for its type
    /// again: the legend at the same place can read another column, or a
    /// column of the same name from another table, where it is another type.
    #[test]
    fn a_reloaded_spec_reads_each_legends_column_type_again() {
        // `u` holds `v` as a date.
        let rows = format!(
            "{LEGEND_ROWS}  u: SELECT i AS n, DATE '2024-01-01' + CAST(i AS INTEGER) AS v \
             FROM range(10) r(i)\n"
        );
        let spec = |table: &str, column: &str| {
            format!(
                "{rows}plot:\n\
                 - {{ mark: dot, data: {{ from: {table} }}, x: n, y: n, opacity: {column} }}\n\
                 - {{ legend: opacity, as: $pick }}\nwidth: 400\nheight: 300\n"
            )
        };
        let bound = |dash: &LiveDashboard| dash.legend_acts()[0].bound;
        let time = AxisBound::Time { zoned: false };

        let mut dash = LiveDashboard::load_str(&spec("t", "v"), None).expect("it loads");
        assert_eq!(bound(&dash), AxisBound::Number);
        dash.reload_str(&spec("t", "day")).expect("reloads");
        assert_eq!(bound(&dash), time, "another column at the same place");
        dash.reload_str(&spec("t", "v")).expect("reloads");
        assert_eq!(bound(&dash), AxisBound::Number);
        dash.reload_str(&spec("u", "v")).expect("reloads");
        assert_eq!(bound(&dash), time, "the same name in another table");

        // The reload that keeps what is held.
        let mut dash = LiveDashboard::load_str(&spec("t", "v"), None).expect("it loads");
        assert_eq!(bound(&dash), AxisBound::Number);
        let next = parse_spec(&spec("u", "v"), Format::Yaml)
            .expect("the spec parses")
            .spec;
        let analysis = analyse_spec(&next).expect("the spec is analysed");
        dash.reload_preserving_state(next, analysis);
        assert_eq!(bound(&dash), time, "the same name in another table");
    }

    #[test]
    fn set_page_widths_leaves_authored_two_column_dashboards_unchanged() {
        let authored = r#"
data:
  t:
    - { x: 1, y: 2, g: a }
    - { x: 2, y: 4, g: b }
hconcat:
  - vconcat:
      - plot:
          - { mark: dot, data: { from: t }, x: x, y: y }
        width: 680
        height: 400
  - vconcat:
      - plot:
          - { mark: barX, data: { from: t }, x: { count: }, y: g }
        width: 380
        height: 200
      - plot:
          - { mark: barX, data: { from: t }, x: { count: }, y: g }
        width: 380
        height: 200
"#;
        let spec =
            brightfield_spec::parse::parse_spec(authored, brightfield_spec::parse::Format::Yaml)
                .expect("authored spec parses")
                .spec;
        let mut live = LiveDashboard::load(spec, None).expect("authored spec loads");
        assert!(
            !live.set_page_widths(500.0, 220.0),
            "authored two-column hconcat must not be rewritten as a generated hero-and-column page"
        );
        live.set_viewport(Rect::new(0.0, 0.0, 530.0, 400.0));
        let composed = live.present().expect("authored spec composes");
        assert_eq!(composed.plots.len(), 3);
        let left_w = composed.plots[0].rect.width;
        let right_w = composed.plots[1].rect.width;
        // 680:380 share of 530 is 340:190; rewriting to 500:220 would give 368:162.
        assert!(
            (left_w - 340.0).abs() < 1.0 && (right_w - 190.0).abs() < 1.0,
            "expected authored 680:380 split (340:190), got {left_w:.1}:{right_w:.1}"
        );
    }

    #[test]
    fn set_page_widths_updates_generated_hero_and_column_dashboards() {
        let generated = r#"
data:
  t:
    - { x: 1, y: 2, g: a }
    - { x: 2, y: 4, g: b }
hconcat:
  - vconcat:
      - plot:
          - { mark: dot, data: { from: t }, x: x, y: y }
        width: 620
        height: 400
      - vspace: 0
  - hspace: 42
  - vconcat:
      - plot:
          - { mark: barX, data: { from: t }, x: { count: }, y: g }
        width: 380
        height: 200
"#;
        let spec =
            brightfield_spec::parse::parse_spec(generated, brightfield_spec::parse::Format::Yaml)
                .expect("generated spec parses")
                .spec;
        let mut live = LiveDashboard::load(spec, None).expect("generated spec loads");
        assert!(
            live.set_page_widths(500.0, 380.0),
            "generated hero-and-column dashboard should accept page widths"
        );
        assert!(
            !live.set_page_widths(500.0, 380.0),
            "repeating the same widths should report no change"
        );
    }
}
