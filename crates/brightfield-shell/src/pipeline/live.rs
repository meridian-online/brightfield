//! Live session-holding dashboard, re-querying, overlay inking, and region/shape queries.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use arrow::record_batch::RecordBatch;
use brightfield_conformance::LoadDiagnostics;
use brightfield_engine::coordinator::{Coordinator, Interaction};
use brightfield_engine::error::EngineError;
use brightfield_engine::facts::MarkFacts;
use brightfield_engine::nearest::{BinProbe, BinRead, NearestProbe, NearestRead};
use brightfield_engine::{DeclinedMark, NavigationExtent, ScanTally, Session};
use brightfield_render::canvas_host::SurfaceRect;
use brightfield_render::scale::{PinnedDomains, ViewExtent};
use brightfield_render::selection::{
    committed_selection_rect, render_committed_selection, CommittedSelection, Selected,
};
use brightfield_render::PlotAppearance;
use brightfield_spec::analysis::{analyse_spec, ChannelField, ComponentPath, SpecAnalysis};
use brightfield_spec::ast::{Component, MarkData, ParamNode, SpecValue};
use brightfield_spec::edit::{plot_at_path, plot_at_path_mut};
use brightfield_spec::layout::{
    collect_plot_nodes, resolve_plot_stack_offset, Rect, ScaleType, StackOffset, STACK_OFFSET_KEY,
};
use brightfield_spec::{parse_spec, Format, ParseOutput, Spec};
use brightfield_sql::collect_marks;
use brightfield_sql::emit::as_bound_selection_default;
use brightfield_sql::ir::{Predicate, SampleRate, ScalarValue};
use brightfield_sql::lower::{compile_selection, NO_SELF_EXCLUDE};
use vello::Scene;

use super::compose::{
    active_marks_for_placements, automatic_sample, compose_from_results, marks_beyond_frame,
    unsampled_facts, ComposeInputs,
};
use super::handles::{dead_shape_toggles, text_column, PlotHandle, ShapeLayer};
use super::reshape::{
    desired_grid_attr, hero_bound_spacer, reshape_column_stack_root, restore_plot_attr,
    set_declared_width, spec_with_column_tile_height,
};
use super::{compute_row_count, presenting_rows_mark, spec_data_files, Composed};
use crate::design::Mode;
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
    /// What each `Domain: Fixed` plot's axes are pinned to — the frame of
    /// reference a spec asked to hold while filters move the rows.
    ///
    /// It lives here because it is the only thing in the composition that is
    /// deliberately NOT a function of the current query: a pin is captured
    /// from the first composition and re-applied to every later one, so it has
    /// to outlive the composition that produced it. The one-shot compose path
    /// holds no equivalent and needs none.
    pins: PlotPins,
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
    /// Whether the dashboard names saved charts, whose plots it does not edit.
    names_charts: bool,
    /// Whether this dashboard's live spec is currently stacked by [`Self::set_column_stack`].
    column_stacked: bool,
    /// Optional uniform pixel height for column tiles when the grid's columns
    /// view draws fixed chart rows.
    column_tile_height: Option<f64>,
    /// Ephemeral per-tile attributes (`xScale`, `yScale`, `xLabel`) before the
    /// grid's columns view overrode them, keyed by `(plot_path, attr_key)`.
    /// `None` records that no attribute stood there.
    pub(super) grid_scale_saved: BTreeMap<(String, String), Option<SpecValue>>,
    /// Per-plot placement override for scoped partial composition in list/wide
    /// grid modes (`None` uses the full spec layout).
    plot_placements: Option<Vec<PlotPlacement>>,
    /// Uncapped per-mark SQL-keyed result cache used during scoped composition
    /// so unchanged ghost/contributor marks and previously queried visible marks
    /// avoid redundant DuckDB execution.
    mark_cache: Vec<Option<(String, Vec<RecordBatch>)>>,
    /// Session sample rate last held when `mark_cache` was populated.
    mark_cache_sample: Option<SampleRate>,
}

/// Per-plot placement instruction for partial/re-homed compositions such as
/// column lists: draw the hero at its spec rect, draw an on-screen tile at an
/// explicit size and appearance, or skip composing and querying an off-screen
/// plot while keeping `Composed::plots` indices aligned with tile columns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlotPlacement {
    /// Compose at the spec's hero rect with full appearance.
    Hero,
    /// Re-home into the grid pane at exact logical `(width, height)` with the
    /// chosen appearance.
    Tile {
        width: f32,
        height: f32,
        appearance: PlotAppearance,
    },
    /// Off screen: skip query and composition, emitting a zero-sized stub
    /// [`PlotHandle`].
    Skip,
}

/// Maximum tile count above which wide tables switch to viewport-scoped
/// plot composition even in `Rows` and `Charts` modes.
pub const WIDE_GRID_TILE_LIMIT: usize = 24;

/// Build hero-only placements for wide generated dashboards when no tile list
/// or chart grid is on screen (`None` for ordinary tables up to
/// [`WIDE_GRID_TILE_LIMIT`]).
#[must_use]
pub(crate) fn wide_hero_placements(plot_len: usize, has_hero: bool) -> Option<Vec<PlotPlacement>> {
    if plot_len <= WIDE_GRID_TILE_LIMIT {
        return None;
    }
    let mut placements = vec![PlotPlacement::Skip; plot_len];
    if has_hero && plot_len > 0 {
        placements[0] = PlotPlacement::Hero;
    }
    Some(placements)
}

/// Target value for an ephemeral grid columns-view attribute override.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GridAttrTarget {
    /// Override `xScale`/`yScale` to `ScaleType`, preserving absent baseline
    /// when `Linear`.
    Scale(ScaleType),
    /// Override a plot attribute (such as `xLabel: null`) explicitly.
    Value(Option<SpecValue>),
}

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
                spec,
                diagnostics,
                base_dir: spec_dir.map(Path::to_path_buf),
                view_extents: ViewExtents::new(),
                pins: PlotPins::new(),
                right_legends: None,
                viewport: Rect::zero(),
                sample_is_automatic: false,
                mode: Mode::Light,
                composes: 0,
                regions: RegionsWorker::default(),
                region_columns: Vec::new(),
                source_columns: indexmap::IndexMap::new(),
                unmatched: HashMap::new(),
                names_charts: false,
                column_stacked: false,
                column_tile_height: None,
                grid_scale_saved: BTreeMap::new(),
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
        dash.hide_raw_columns();
        dash
    }

    /// Hide from the grid the raw columns this dashboard's spec declares.
    fn hide_raw_columns(&mut self) {
        let raw = crate::flat_cast::raw_columns_declared(&self.spec);
        self.coordinator.session_mut().set_hidden_columns(raw);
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
                spec,
                diagnostics,
                base_dir: spec_dir.map(Path::to_path_buf),
                view_extents: ViewExtents::new(),
                pins: PlotPins::new(),
                right_legends: None,
                viewport: Rect::zero(),
                sample_is_automatic: false,
                mode: Mode::Light,
                composes: 0,
                regions: RegionsWorker::default(),
                region_columns: Vec::new(),
                source_columns: indexmap::IndexMap::new(),
                unmatched: HashMap::new(),
                names_charts: false,
                column_stacked: false,
                column_tile_height: None,
                grid_scale_saved: BTreeMap::new(),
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
        let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("parse error: {e}"))?;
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
        let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("parse error: {e}"))?;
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

    /// Hold the hero `points` short of the composed page's height, and say
    /// whether that is news — the [`LiveDashboard::set_viewport`] shape, for
    /// the same reason and on the same frame.
    ///
    /// The page a generated dashboard composes onto is as tall as its **column**
    /// needs, and an `hconcat` offers every item that flexes its whole height,
    /// so the hero would be composed at the column's height and reach below the
    /// map pane it is drawn in. The generator emits it under a `vspace` for
    /// this: a spacer does not flex, so what is written here comes off the
    /// hero's share rather than the column's. See
    /// [`crate::dashboard::HERO_BOUND`], and
    /// `the_hero_is_composed_whole_inside_the_map_pane` for the frame that
    /// reads the result back.
    ///
    /// `false`, and no write, for a spec whose root is not the shape
    /// [`crate::dashboard::Dashboard::to_spec`] emits. An authored spec has no
    /// such spacer and must not acquire one.
    pub fn set_hero_bound(&mut self, points: f64) -> bool {
        let Some(space) = hero_bound_spacer(&mut self.spec) else {
            return false;
        };
        let next = SpecValue::Float(points);
        if space.value == next {
            return false;
        }
        space.value = next;
        true
    }

    /// Declare the hero `hero` points wide and each stacked tile `tile` points
    /// wide, and say whether that is news — the [`LiveDashboard::set_viewport`]
    /// shape, for the same reason and on the same frame:
    /// `the_transposed_canvas_drops_the_columns_pane_and_gives_the_map_its_width`
    /// reads the split back off the panes it produces.
    ///
    /// A constrained `hconcat` shares its residual out in proportion to its
    /// items' declared widths, so these two numbers are the split of the page
    /// between the hero and the column beside it. The emitted spec's own pair
    /// puts the hero at [`crate::dashboard::HERO_SHARE`] of the page; the
    /// transposed layout writes a different pair, because there the hero fills
    /// a pane the column has left and the column is as wide as a row's
    /// summaries leave it.
    ///
    /// **Numeric, not structural**: the value already there is read through
    /// the same two arms the layout reads it through, so a spec that declares
    /// `width: 620` as an integer is not rewritten as a float it agrees with,
    /// and a frame that asks for the width already declared reports no news. A
    /// re-present per frame is what a structural comparison would cost.
    ///
    /// `false`, and no write, for a spec whose root is not the shape
    /// [`crate::dashboard::Dashboard::to_spec`] emits — as
    /// [`Self::set_hero_bound`].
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

    /// Whether this dashboard's live spec is currently stacked in the uniform
    /// single-column `vconcat` layout created by [`Self::set_column_stack`].
    #[must_use]
    pub(crate) const fn is_column_stacked(&self) -> bool {
        self.column_stacked
    }

    /// Restore [`Self::is_column_stacked`] across an in-place reload of the
    /// live spec.
    pub(crate) fn set_column_stacked_flag(&mut self, stacked: bool) {
        self.column_stacked = stacked;
    }

    /// Hold each column tile at `height` in logical points during layout when
    /// `Some`, or restore proportional stretching when `None`.
    pub(crate) fn set_column_tile_height(&mut self, height: Option<f64>) -> bool {
        let normalized = height.filter(|h| h.is_finite() && *h > 0.0);
        if self.column_tile_height == normalized {
            return false;
        }
        self.column_tile_height = normalized;
        true
    }

    /// Clear cached per-mark query results when underlying session tables,
    /// sample rates, or specs change.
    pub(crate) fn invalidate_mark_cache(&mut self) {
        self.mark_cache.clear();
        self.mark_cache_sample = self.coordinator.session().sample();
    }

    /// Current partial/re-homed per-plot placement instructions, when active.
    #[must_use]
    pub(crate) fn plot_placements(&self) -> Option<&[PlotPlacement]> {
        self.plot_placements.as_deref()
    }

    /// Set partial/re-homed per-plot placement instructions, returning whether
    /// any active placement changed enough to require re-composing.
    pub(crate) fn set_plot_placements(&mut self, next: Option<Vec<PlotPlacement>>) -> bool {
        let same = match (&self.plot_placements, &next) {
            (None, None) => true,
            (Some(a), Some(b)) if a.len() == b.len() => {
                a.iter().zip(b).all(|(x, y)| match (x, y) {
                    (PlotPlacement::Hero, PlotPlacement::Hero)
                    | (PlotPlacement::Skip, PlotPlacement::Skip) => true,
                    (
                        PlotPlacement::Tile {
                            width: w1,
                            height: h1,
                            appearance: a1,
                        },
                        PlotPlacement::Tile {
                            width: w2,
                            height: h2,
                            appearance: a2,
                        },
                    ) => a1 == a2 && (*w1 - *w2).abs() < 0.25 && (*h1 - *h2).abs() < 0.25,
                    _ => false,
                })
            }
            _ => false,
        };
        if same {
            return false;
        }
        if next.is_none() {
            self.invalidate_mark_cache();
        }
        self.plot_placements = next;
        true
    }

    /// Whether [`Self::set_column_stack`] with `stack` would reshape the page:
    /// a stacking other than the page's, over a root of the generated shape.
    pub(crate) fn restacks_to(&self, stack: bool) -> bool {
        self.column_stacked != stack
            && self
                .spec
                .root
                .as_ref()
                .and_then(|root| reshape_column_stack_root(root, stack))
                .is_some()
    }

    /// Reshape a multi-plot generated dashboard between its hero-plus-column
    /// `hconcat` layout and a uniform single `vconcat` of the plots (including
    /// plot 0) so columns mode over tables without a separate hero pane shows
    /// tile 0 alongside the remaining tiles.
    ///
    /// Returns `Some(remap)` mapping old plot paths to new plot paths when the
    /// root tree changed, or `None` when the tree already matched `stack` or
    /// did not have the generated shape.
    pub(crate) fn set_column_stack(&mut self, stack: bool) -> Option<HashMap<String, String>> {
        if self.column_stacked == stack {
            return None;
        }
        let new_root = reshape_column_stack_root(self.spec.root.as_ref()?, stack)?;
        let mut new_spec = self.spec.clone();
        new_spec.root = Some(new_root);
        let old_paths: Vec<String> = collect_plot_nodes(&self.spec)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        let new_paths: Vec<String> = collect_plot_nodes(&new_spec)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        if old_paths.len() != new_paths.len() {
            return None;
        }
        let analysis = analyse_spec(&new_spec).ok()?;
        let remap: HashMap<String, String> = old_paths
            .iter()
            .cloned()
            .zip(new_paths.iter().cloned())
            .collect();

        self.view_extents = std::mem::take(&mut self.view_extents)
            .into_iter()
            .map(|(k, v)| (remap.get(&k).cloned().unwrap_or(k), v))
            .collect();
        self.pins = std::mem::take(&mut self.pins)
            .into_iter()
            .map(|(k, v)| (remap.get(&k).cloned().unwrap_or(k), v))
            .collect();
        if let Some(legends) = &mut self.right_legends {
            for band in legends {
                if let Some(next) = remap.get(&band.path) {
                    band.path = next.clone();
                }
            }
        }
        self.grid_scale_saved = std::mem::take(&mut self.grid_scale_saved)
            .into_iter()
            .map(|((path, key), prev)| ((remap.get(&path).cloned().unwrap_or(path), key), prev))
            .collect();
        self.regions.stop_all();
        for path in &old_paths {
            self.regions.forget(path);
        }

        self.reload_preserving_state(new_spec, analysis, Some(&remap));
        self.column_stacked = stack;
        Some(remap)
    }

    /// A clone of the live spec with transient columns-view scale overrides
    /// restored so persistent chart edits remain independent of ephemeral grid state.
    pub(crate) fn spec_without_grid_scales(&self) -> Spec {
        let mut spec = self.spec.clone();
        for ((path, key), prev) in &self.grid_scale_saved {
            if let Some(plot) = plot_at_path_mut(&mut spec, path) {
                restore_plot_attr(plot, key, prev.clone());
            }
        }
        spec
    }

    /// Apply or restore ephemeral scale and label overrides for column tiles in
    /// memory without recording document edits or writing any file.
    pub(crate) fn apply_grid_scales(
        &mut self,
        targets: &BTreeMap<(String, String), GridAttrTarget>,
    ) -> bool {
        if targets.is_empty() && self.grid_scale_saved.is_empty() {
            return false;
        }
        let stale_changes_spec = self.grid_scale_saved.iter().any(|(key, prev)| {
            !targets.contains_key(key)
                && plot_at_path(&self.spec, &key.0)
                    .is_some_and(|plot| plot.attributes.get(&key.1) != prev.as_ref())
        });
        let target_changes_spec = !stale_changes_spec
            && targets.iter().any(|((path, key), target)| {
                let Some(plot) = plot_at_path(&self.spec, path) else {
                    return false;
                };
                let current = plot.attributes.get(key);
                let baseline = if self.grid_scale_saved.is_empty() {
                    current
                } else {
                    self.grid_scale_saved
                        .get(&(path.clone(), key.clone()))
                        .map_or(current, Option::as_ref)
                };
                current != desired_grid_attr(target, baseline).as_ref()
            });
        if !stale_changes_spec && !target_changes_spec {
            if !self.grid_scale_saved.is_empty() {
                self.grid_scale_saved.retain(|key, prev| {
                    let Some(target) = targets.get(key) else {
                        return false;
                    };
                    let Some(plot) = plot_at_path(&self.spec, &key.0) else {
                        return true;
                    };
                    let desired = desired_grid_attr(target, prev.as_ref());
                    desired.as_ref() != prev.as_ref()
                        && plot.attributes.get(&key.1) == desired.as_ref()
                });
            }
            return false;
        }
        let mut new_spec = self.spec.clone();
        let mut next_saved = self.grid_scale_saved.clone();
        let mut changed = false;

        let stale: Vec<(String, String)> = next_saved
            .keys()
            .filter(|k| !targets.contains_key(*k))
            .cloned()
            .collect();
        for key in stale {
            if let Some(prev) = next_saved.remove(&key) {
                if let Some(plot) = plot_at_path_mut(&mut new_spec, &key.0) {
                    changed |= restore_plot_attr(plot, &key.1, prev);
                }
            }
        }

        for ((path, key), target) in targets {
            let Some(plot) = plot_at_path_mut(&mut new_spec, path) else {
                continue;
            };
            let current = plot.attributes.get(key).cloned();
            let baseline = next_saved
                .entry((path.clone(), key.clone()))
                .or_insert_with(|| current.clone())
                .clone();
            let desired = desired_grid_attr(target, baseline.as_ref());
            if current != desired {
                changed |= restore_plot_attr(plot, key, desired.clone());
            }
            if desired == baseline {
                next_saved.remove(&(path.clone(), key.clone()));
            }
        }

        if !changed {
            self.grid_scale_saved = next_saved;
            return false;
        }
        let Ok(analysis) = analyse_spec(&new_spec) else {
            return false;
        };
        self.grid_scale_saved = next_saved;
        self.reload_preserving_state(new_spec, analysis, None);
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
                if !pin.x_written {
                    pin.x = None;
                }
            } else if !pin.y_written {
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
        self.reload_preserving_state(new_spec, analysis, None);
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
                    self.reload_preserving_state(prev_spec, prev_analysis, None);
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

    fn reload_preserving_state(
        &mut self,
        new_spec: Spec,
        analysis: SpecAnalysis,
        remap: Option<&HashMap<String, String>>,
    ) {
        let saved_nav: Vec<(String, NavigationExtent)> = self
            .coordinator
            .session()
            .navigation_extents()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut saved_selections: Vec<(String, ComponentPath, Predicate)> = Vec::new();
        for (name, contribs) in self.coordinator.session().current_selections() {
            for (contrib, pred) in contribs {
                saved_selections.push((name.clone(), contrib.clone(), pred.clone()));
            }
        }
        for (old_k, _) in &saved_nav {
            self.coordinator
                .session_mut()
                .set_navigation_extent(old_k, NavigationExtent::default());
        }
        // Swap selection state without executing subscriber marks: the reload
        // immediately retires derived state and the caller re-presents, so
        // `present()` executes only the active marks on screen
        // (`a_wide_table_scale_and_layout_switch_with_brush_queries_only_visible_tiles`).
        for (name, contrib, _) in &saved_selections {
            self.coordinator
                .session_mut()
                .clear_selection_state(name, contrib.clone());
        }
        self.coordinator
            .session_mut()
            .reload_spec(new_spec.clone(), analysis);
        for (old_k, extent) in saved_nav {
            let next_k = remap
                .and_then(|map| map.get(&old_k).cloned())
                .unwrap_or(old_k);
            self.coordinator
                .session_mut()
                .set_navigation_extent(&next_k, extent);
        }
        for (name, contrib, pred) in saved_selections {
            let next_contrib = remap
                .and_then(|map| map.get(&contrib.0))
                .map_or(contrib, |next| ComponentPath(next.clone()));
            self.coordinator
                .session_mut()
                .set_selection_state(&name, next_contrib, pred);
        }

        self.spec = new_spec;
        self.hide_raw_columns();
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

    fn present_inner(&mut self, pre_query_ms: f64) -> Result<Composed, String> {
        self.composes += 1;
        let query_started = std::time::Instant::now();
        let (results, facts, mark_query_ms) = self.execute_for_present();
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
        let layout_spec = if self.plot_placements.is_none() {
            self.column_tile_height.and_then(|tile_h| {
                (self.viewport.height > 0.0).then(|| {
                    spec_with_column_tile_height(
                        &self.spec,
                        self.column_stacked,
                        tile_h,
                        self.viewport.height,
                    )
                })
            })
        } else {
            None
        };
        let mut composed = compose_from_results(
            &self.spec,
            results,
            &ComposeInputs {
                layout_spec: layout_spec.as_ref(),
                facts: &facts,
                extents: &self.view_extents,
                beyond_frame: &beyond,
                viewport: self.viewport,
                mode: self.mode,
                session: Some(self.coordinator.session()),
                plot_placements: self.plot_placements.as_deref(),
                mark_query_ms: &mark_query_ms,
            },
            &mut self.pins,
            &mut self.right_legends,
        )?
        .with_diagnostics(self.diagnostics.clone())
        .with_row_count(rows);
        self.count_unmatched(&mut composed.plots);
        let dead = dead_shape_toggles(&composed.plots, &self.source_columns);
        if !dead.is_empty() {
            composed = composed.with_diagnostics(LoadDiagnostics::from_composition(&dead));
        }
        // The rows each plot is drawn over now, so an answer found over other
        // rows (before a parameter moved) is not drawn over these.
        self.regions
            .note_shown(self.coordinator.session(), &self.spec, &composed.plots);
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
    /// selections over them.
    fn ink_overlays(&self, composed: &mut Composed) {
        ink_regions(composed, &self.regions, self.coordinator.session());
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
        let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("parse error: {e}"))?;
        let spec = parsed.spec;
        let analysis = analyse_spec(&spec).map_err(|e| format!("analysis error: {e}"))?;
        self.diagnostics =
            LoadDiagnostics::collect(None, &spec, &parsed.warnings, &analysis.warnings);
        self.coordinator
            .session_mut()
            .reload_spec(spec.clone(), analysis);
        self.spec = spec;
        self.column_stacked = false;
        self.column_tile_height = None;
        self.grid_scale_saved.clear();
        self.plot_placements = None;
        self.unmatched.clear();
        self.hide_raw_columns();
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
        let navigated = matches!(interaction, Interaction::Navigate { .. });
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
        let pre_query_started = std::time::Instant::now();
        self.coordinator.session_mut().clear_mark_query_timings();
        if let Some(placements) = &self.plot_placements {
            let active = active_marks_for_placements(&self.spec, placements);
            self.coordinator.apply_state_for(interaction, &active);
        } else {
            self.coordinator.apply(interaction);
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
        // re-asking, which is the one-way ratchet AC3 exists to rule out.
        if navigated && self.sample_is_automatic {
            let rate = automatic_sample(self.coordinator.session());
            self.coordinator.session_mut().set_sample(rate);
        }
        let pre_query_ms = pre_query_started.elapsed().as_secs_f64() * 1000.0;
        let composed = self.present_inner(pre_query_ms);

        // A gesture onto empty space composes nothing ("no marks rendered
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

    /// The table's columns as the open profiled them, for the region names.
    pub fn set_region_columns(&mut self, columns: Vec<KnownColumn>) {
        self.region_columns = columns;
    }

    /// Record whether the dashboard names saved charts. Such a dashboard takes
    /// no edits: its file holds an entry for a chart, not the plot's own text.
    pub fn set_names_charts(&mut self, named: bool) {
        self.names_charts = named;
    }

    /// Whether the dashboard names saved charts.
    #[must_use]
    pub fn names_charts(&self) -> bool {
        self.names_charts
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

    /// **Whether the rows read at [`Self::rows_mark`] are narrowed by a
    /// selection now**: that mark's `filterBy:` names a selection holding a
    /// clause ([`Self::selection_clauses`]). A selection that only highlights,
    /// or one the rows mark is not filtered by, leaves those rows as they are,
    /// so it is not a narrowing however much it holds.
    #[must_use]
    pub fn rows_narrowed(&self) -> bool {
        let marks = collect_marks(&self.spec);
        let Some(MarkData::From {
            filter_by: Some(by),
            ..
        }) = marks.get(self.rows_mark()).and_then(|m| m.data.as_ref())
        else {
            return false;
        };
        // The grid's own clause is a filter the grid already shows, not a
        // selection somebody made.
        self.clauses_apart_from(Some(crate::app::GRID_CONTRIBUTOR))
            .iter()
            .any(|(name, _)| *name == by.0)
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
    /// A `Predicate::Point` with no values and an empty `Predicate::Or` both
    /// render as `FALSE`, so the question is whether a gesture can make one:
    /// it cannot. Every structured point a click produces carries exactly one
    /// value — `chart_item`'s band-scale resolution builds a one-element
    /// `values` — nothing
    /// removes a value from a held clause, and `compile_selection` returns
    /// `TRUE` rather than an empty `Or`/`And` when a selection has no live
    /// contributor. If some future producer ever did hold one, `$name = FALSE`
    /// is the honest line for it: the selection genuinely admits no rows,
    /// which is a fact to show rather than a rest state to hide. `TRUE` is
    /// filtered because it is the one value that means "nothing is held".
    ///
    /// A selection created only by an `as:` binding and never declared in
    /// `params:` — `highlight.yaml`'s `$range` — resolves through
    /// [`as_bound_selection_default`], the same fallback the highlight emit
    /// path takes. Skipping those names would go silent on exactly the specs
    /// whose selection is born from the gesture rather than declared ahead of
    /// it. A declared VALUE param of the same name is not a selection and is
    /// skipped, as it is at emit.
    #[must_use]
    pub fn selection_clauses(&self) -> Vec<(String, Predicate)> {
        self.clauses_apart_from(None)
    }

    /// The selection clauses held by chart gestures alone — excluding the
    /// grid's own `where` clause ([`crate::app::GRID_CONTRIBUTOR`]).
    #[must_use]
    pub fn gesture_selection_clauses(&self) -> Vec<(String, Predicate)> {
        self.clauses_apart_from(Some(crate::app::GRID_CONTRIBUTOR))
    }

    /// [`Self::selection_clauses`] without the clause of the contributor at
    /// `skip`, when one is named.
    fn clauses_apart_from(&self, skip: Option<&str>) -> Vec<(String, Predicate)> {
        let as_bound = as_bound_selection_default();
        let mut held: Vec<(String, Predicate)> = self
            .coordinator
            .session()
            .current_selections()
            .iter()
            .filter_map(|(name, contributors)| {
                let node = match self.spec.params.get(name) {
                    Some(ParamNode::Selection(node)) => node,
                    Some(ParamNode::Value(_)) => return None,
                    None => &as_bound,
                };
                let by_source: Vec<(String, Predicate)> = contributors
                    .iter()
                    .filter(|(path, _)| skip != Some(path.0.as_str()))
                    .map(|(path, predicate)| (path.0.clone(), predicate.clone()))
                    .collect();
                let clause = compile_selection(node, NO_SELF_EXCLUDE, &by_source);
                (clause != Predicate::True).then(|| (name.clone(), clause))
            })
            .collect();
        held.sort_by(|(a, _), (b, _)| a.cmp(b));
        held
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
    for plot in &mut composed.plots {
        if plot.rect.width <= 0.0 || plot.rect.height <= 0.0 {
            continue;
        }
        let held = plot_selection(session, plot);
        // Raster-local, so the shell's press-inside-the-committed-rectangle
        // test — `chart_item::drive_gestures` — can compare it directly
        // against a raw pointer point without knowing this plot's own
        // margin offset.
        plot.committed_rect =
            committed_selection_rect(&plot.layout, &plot.scales, &held).map(|r| {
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

/// What `plot`'s own gesture is holding right now, read from the live
/// per-contributor selection store.
///
/// Keyed on the contributor path, which is the plot's own node path — so a
/// plot draws the clause IT contributed and never a sibling's, whatever the
/// selection's resolution mode does with the two downstream. That is what
/// makes the band true under `crossfilter`, where the brushed plot's own query
/// omits its own clause and the rows under the band are therefore unfiltered.
fn plot_selection(session: &Session, plot: &PlotHandle) -> CommittedSelection {
    let mut held = CommittedSelection::default();
    for contributors in session.current_selections().values() {
        for (contributor, predicate) in contributors {
            if contributor.0 == plot.path {
                gather_selected(predicate, plot, &mut held);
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
fn gather_selected(predicate: &Predicate, plot: &PlotHandle, held: &mut CommittedSelection) {
    match predicate {
        Predicate::And(parts) => {
            for part in parts {
                gather_selected(part, plot, held);
            }
        }
        Predicate::Interval { column, lo, hi, .. } => {
            let (Some(lo), Some(hi)) = (bound_position(lo), bound_position(hi)) else {
                return;
            };
            if let Some(slot) = channel_slot(plot, column, held) {
                *slot = Some(Selected::Interval(lo, hi));
            }
        }
        Predicate::Point { column, values, .. } => {
            let categories: Vec<String> = values
                .iter()
                .filter_map(|v| match v {
                    ScalarValue::Text(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            if categories.is_empty() || categories.len() != values.len() {
                return;
            }
            if let Some(slot) = channel_slot(plot, column, held) {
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
    column: &str,
    held: &'a mut CommittedSelection,
) -> Option<&'a mut Option<Selected>> {
    let gesture = plot.gesture.as_ref();
    let x_field = gesture.and_then(|g| g.x_field.as_ref());
    if clause_names_axis(column, plot.x_column.as_deref(), x_field) && held.x.is_none() {
        return Some(&mut held.x);
    }
    let y_field = gesture.and_then(|g| g.y_field.as_ref());
    if clause_names_axis(column, plot.y_column.as_deref(), y_field) && held.y.is_none() {
        return Some(&mut held.y);
    }
    None
}

/// Whether a clause's `column` is what a plot draws on one axis, given the
/// name the axis was bound to and the field the plot's own gesture sweeps there.
///
/// A binned expression is matched on the spelling its gesture writes,
/// `("revenue" / 1e9)`, against the plot whose axis carries that expression's
/// text — the name its bin is aliased to. A plot draws the clause it
/// contributed ([`plot_selection`]), so the gesture that wrote such a clause is
/// this plot's own; `a_sweep_over_a_binned_expression_filters_and_draws_its_band`
/// draws one. Every other axis is matched on the column's name, as above.
fn clause_names_axis(column: &str, drawn: Option<&str>, swept: Option<&ChannelField>) -> bool {
    let Some(drawn) = drawn else {
        return false;
    };
    match swept {
        Some(field @ ChannelField::Expression(expr)) => {
            expr == drawn && field.clause(crate::sql_ident::quote) == column
        }
        _ => crate::sql_ident::name_of(column) == drawn,
    }
}

/// A bound's position in the units its scale reads — microseconds for the two
/// timestamp forms, matching what `Scale::inverse_f64` returned to build them.
/// `None` for a text bound, which no continuous scale can place.
fn bound_position(value: &ScalarValue) -> Option<f64> {
    match value {
        ScalarValue::Float(n) => Some(*n),
        ScalarValue::Int(i) => Some(*i as f64),
        ScalarValue::TimestampMicros(us) | ScalarValue::TimestampTzMicros(us) => Some(*us as f64),
        ScalarValue::Text(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
