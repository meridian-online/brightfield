//! The Protocol spine and outline: uniform left stage headers, merged 1:1
//! `(Step, Asset)` rows, multi-output step groups, plumbing drawers, lane
//! geometry, and the [`ProtocolModel`] methods that build spine and outline
//! rows.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use brightfield_protocol::checks::CheckOutcome;
use brightfield_protocol::collapse::{
    fold_graph, FoldState, FoldedGraph, GroupBand, StageBand, AUTO_FOLD_STEP_THRESHOLD,
};
use brightfield_protocol::contract::StepKind;
use brightfield_protocol::contract_graph::{SeamStatus, StepView};
use brightfield_protocol::filter::{evaluate_filter, FilterMatches, FilterSignals};
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind, AssetNode, SeamKind, StepId};
use brightfield_protocol::marks::StepMark;
use brightfield_protocol::panel::{kind_label, outline_rows, OutlineRow};
use brightfield_protocol::stage::{ClassificationInput, KindBadge, PlumbingDrawer, ResolvedStage};
use brightfield_protocol::{StepRow, StepsSheet};
use brightfield_workbench::subject::RunState;

use crate::spine::{Lanes, SpineFold, SpineFoldKind, SpineState, StepTimes, Timing};

use super::load::{column_row_id, NOT_RECORDED};
use super::run_state::{run_state_recorded, status_word, step_status_word};
use super::ProtocolModel;

// ---------------------------------------------------------------------------
// The spine: the Protocol as an ordered list of what it reads, does and makes
// ---------------------------------------------------------------------------

/// One column of a previewed step listed in the Outline before a run has made
/// the step's table: its name and the type note drawn beside it (from the
/// step's kept profile when read, or from the preview batch's schema before
/// then).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewedColumn {
    /// The column's name in the previewed step's table.
    pub name: String,
    /// The type note drawn on the trailing edge of its Outline row.
    pub leaf: String,
}

/// One way of looking at a tabular node.
///
/// **One today: the grid**, the node listed as rows, which any tabular node
/// has. The dashboard is not one: it carries a mosaic spec of its own, so it is
/// a node of the graph — [`AssetKind::Dashboard`] — listed in the spine as an
/// asset and put on the canvas as [`crate::window::CanvasHolds::Dashboard`].
/// A view is a way of looking at a node; a dashboard is a thing read from one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeView {
    /// The node listed as rows.
    Grid,
}

impl NodeView {
    /// Every view a node has, in the order the spine lists them.
    pub const ALL: [Self; 1] = [Self::Grid];

    /// The word the spine draws for this view.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Grid => "grid",
        }
    }

    /// The view `label` names, or `None` for a word that is not one.
    ///
    /// [`Self::label`]'s inverse, and it exists because the graph's chips are
    /// laid out by `brightfield_protocol::layout` from **words** — that crate
    /// has no view type and should not grow one for two strings — so a click
    /// resolved against a chip rectangle comes back holding the word and has to
    /// be read back into a view here.
    /// `every_view_reads_back_from_the_word_the_chip_carries` walks
    /// [`Self::ALL`] through both directions.
    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.label() == label)
    }

    /// The words a node's chips carry, in the order they are drawn.
    ///
    /// The one place the graph's chips are declared from, so a new view added
    /// to [`Self::ALL`] flows through to card feet (`every_view_reads_back_from_the_word_the_chip_carries`).
    #[must_use]
    pub fn chip_labels() -> Vec<String> {
        Self::ALL
            .into_iter()
            .map(|view| view.label().to_string())
            .collect()
    }
}

/// What a spine row's marker says about the thing that row names.
///
/// **Existence, not run status.** A step's run state is carried in words at the
/// trailing end of its own row (`sql · not run`), so a marker that repeated it
/// would be a second spelling of one fact. What the marker answers instead is
/// the question a reader asks of a list like this — *is this thing there yet* —
/// and its answers are the ways a Protocol can be part-built: not made yet,
/// or not in any file yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpineMarker {
    /// The thing exists: an asset the Protocol reads off disk, an asset a run
    /// materialised or left in place by skipping its step as current, a
    /// dashboard Brightfield composed, or a step that ran to success.
    Filled,
    /// The thing does not exist yet: a step that has not run to success, or an
    /// asset nothing has materialised.
    Hollow,
    /// The thing is in no file yet: a step made from typed SQL and not saved,
    /// and the table it makes. Drawn as the grid foot's own dot for a view no
    /// file records, `crate::grid_foot::paint_unrecorded_dot`, so one mark
    /// means one thing in both places.
    Unrecorded,
    /// No marker — a caption, header, drawer, or column of a table.
    None,
}

/// Which band or element of the navigator rail's Protocol pane a row represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpineRole {
    /// A caption naming the band under it.
    Caption,
    /// A uniform left stage header (`Acquire`, `Shape`, `Join`, `Model`, `Publish`, or custom).
    StageHeader,
    /// An authored group header inside an expanded stage band.
    GroupHeader,
    /// A collapsible dashed inset plumbing drawer beneath an outcome node.
    PlumbingDrawer,
    /// A constituent step listed inside an expanded plumbing drawer.
    DrawerStep,
    /// An asset the Protocol reads or makes (including merged 1:1 `(Step, Asset)` rows).
    Asset,
    /// A parent step row for a multi-output step or a nodeless step (check, measure, gate).
    Step,
    /// The model step: the joins a Protocol's model makes between its tables,
    /// placed inside the `Model` stage band.
    Model,
    /// A pending draft step for an unrecorded grid-footer `where` or `order by`
    /// transformation waiting to be saved with `⌘S`.
    Pending,
}

/// **The joins a Protocol's model makes between its tables**: read from the
/// model file a Protocol of several sources keeps beside its manifest
/// ([`ModelJoins::read`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelJoins {
    /// The model's tables, each a table one of the Protocol's steps makes, in
    /// the model's order.
    pub tables: Vec<String>,
    /// Each join, as the table it reads from and the table it finds a row in:
    /// one entry per join, so two joins between the same pair of tables are
    /// two entries.
    pub joins: Vec<(String, String)>,
}

impl ModelJoins {
    /// The joins `model` makes: each relationship but a possible join dovetail
    /// proposed and nobody has decided, which the model pane offers for review
    /// rather than counting as made.
    #[must_use]
    pub fn of(model: &brightfield_ossie::Model) -> Self {
        Self {
            tables: model.datasets.iter().map(|d| d.name.clone()).collect(),
            joins: model
                .relationships
                .iter()
                .filter(|r| !brightfield_ossie::is_proposal(r))
                .map(|r| (r.from.clone(), r.to.clone()))
                .collect(),
        }
    }

    /// The joins of the model file in the Protocol folder `dir`, when it holds
    /// one Brightfield reads.
    #[must_use]
    pub fn read(dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(dir.join(crate::discovery::MODEL_FILE)).ok()?;
        brightfield_ossie::read(&text).ok().map(|m| Self::of(&m))
    }
}

/// The Protocol spine as a list of rows derived from [`FoldedGraph`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spine {
    /// The rows, in the order the pane lists them.
    pub rows: Vec<SpineRow>,
    /// Whether this is the list of a short Protocol, which carries no stage or
    /// group headings and joins its rows across stages
    /// ([`ProtocolModel::lists_plainly`]).
    pub plain: bool,
}

/// One row of the Protocol pane's spine, before anything has drawn it.
///
/// Derived by [`ProtocolModel::spine_with_joins`] walking `self.folded.bands`
/// in topological stage-band order with uniform left stage headers, merged 1:1
/// `(Step, Asset)` rows, multi-output step sub-lists, and collapsible plumbing
/// drawers.
#[derive(Clone, Debug, PartialEq)]
pub struct SpineRow {
    /// What the row is called — a stage label, group name, drawer summary,
    /// asset's label, or step's name.
    pub label: String,
    /// What the row is, in words: `file`, `table`, `dashboard`,
    /// `sql · not run`, `stage`, `group`, `drawer`.
    pub kind: String,
    /// Nesting level: `0` for a stage header, `1` for top-level members or
    /// group headers inside a stage, `2+` for group members, multi-output child
    /// assets (which share their section's gutter origin with their parent
    /// step), drawers, and expanded drawer steps (which inset from `depth`).
    pub depth: u8,
    /// The marker at the row's leading end.
    pub marker: SpineMarker,
    /// Which band or element the row represents.
    pub role: SpineRole,
    /// Whether this row is the current selection — the cursor fill and its
    /// bar, and never the on-canvas bar.
    pub selected: bool,
    /// The asset or tile id this row addresses: the asset id on an asset row,
    /// the band/group tile id on a stage/group header, or the anchor asset id
    /// on a plumbing drawer; `None` on a standalone step or model row.
    pub id: Option<AssetId>,
    /// Producing step id on a merged 1:1 `(Step, Asset)` row, or `None` on
    /// standalone asset, header, drawer, or step rows.
    pub step: Option<StepId>,
    /// Resolved analytical stage for this row.
    pub stage: Option<ResolvedStage>,
    /// Trailing amber warning or quarantine badge (for example
    /// `"12 values not converted"` or `"1 warn"`).
    pub badge_text: Option<String>,
    /// Short kind badge label (for example `"Parquet"`, `"CSV"`, `"Splink"`, `"SQL"`).
    pub kind_badge: Option<String>,
    /// Number of hidden filter matches inside this collapsed header, tile, or drawer.
    pub hidden_matches: usize,
    /// Whether active non-destructive filtering dims this row (~22% ink alpha).
    pub dimmed: bool,
    /// Rolled-up member/step count badge (`×N`) on a stage header, group header,
    /// or collapsed family tile.
    pub count_badge: Option<usize>,
    /// Whether the row is drawn struck through: the step is removed and the
    /// removal not yet saved, on the step's row and the rows of what it makes.
    pub struck: bool,
    /// The step's (or rolled-up header/drawer's) state drawn by the spine's
    /// mark. `None` on rows with no run state of their own.
    pub state: Option<SpineState>,
    /// What the row's thing produced (or a collapsed stage header's quiet
    /// summary): a table's row count, or how many tables a multi-output step
    /// made. `None` when unmeasured.
    pub output: Option<String>,
    /// What the step lost, in the words that follow its row count
    /// ([`crate::step_loss::Loss::row_words`]), or what the steps of a closed
    /// drawer lost. `None` when there is no loss to say.
    pub lost: Option<String>,
    /// Measured row count on an asset or quarantine row when known.
    pub row_count: Option<u64>,
    /// On a collapsed [`SpineRole::PlumbingDrawer`] or an expanded
    /// [`SpineRole::DrawerStep`] producing a non-empty `__failed` quarantine
    /// table, carries `(step_id, asset_id, table_label, failed_rows,
    /// step_state)` so [`crate::spine::SpineWidth::Thin`] keeps its quarantine
    /// diamond mark and click-to-grid target.
    pub quarantine_step: Option<(StepId, AssetId, String, u64, SpineState)>,
    /// When the step ran within the run and how long it took, on a step row
    /// whose record measured it.
    pub timing: Option<Timing>,
    /// The fold control on a stage header, group header, plumbing drawer,
    /// collapsed family tile, or the first row of an unfolded family.
    pub fold: Option<SpineFold>,
    /// Where the row sits in the gutter that draws the graph's edges.
    pub lanes: Lanes,
    /// On a step or merged row, what the step lacks against the open standard
    /// and how to fix it, one sentence per mark ([`StepMark::words`]).
    pub marks: Vec<String>,
    /// The words the list draws for the row's name, when they are not
    /// [`Self::label`] (for example dropping leading `./` on manifest file paths).
    pub shown: Option<String>,
}

/// Core identity and display fields for constructing a [`SpineRow`] before
/// run state, badges, output, timing, fold, and lane geometry are attached.
struct PlainSpineRow {
    label: String,
    kind: String,
    depth: u8,
    marker: SpineMarker,
    role: SpineRole,
    selected: bool,
    id: Option<AssetId>,
    struck: bool,
}

impl SpineRow {
    /// The words the list draws for the row's name.
    #[must_use]
    pub fn shown(&self) -> &str {
        self.shown.as_deref().unwrap_or(&self.label)
    }

    /// The step id this row represents: `label` on [`SpineRole::Step`] and
    /// [`SpineRole::DrawerStep`] rows, or [`Self::step`] on a merged 1:1
    /// `(Step, Asset)` row.
    #[must_use]
    pub fn step_id(&self) -> Option<&str> {
        match self.role {
            SpineRole::Step | SpineRole::DrawerStep => Some(&self.label),
            SpineRole::Asset => self.step.as_deref(),
            _ => None,
        }
    }

    /// Whether this row renders a step mark in [`crate::spine::SpineWidth::Thin`]:
    /// standalone steps, expanded drawer steps, merged 1:1 `(Step, Asset)` rows,
    /// and the model row.
    #[must_use]
    pub fn is_thin_step(&self) -> bool {
        matches!(
            self.role,
            SpineRole::Step | SpineRole::DrawerStep | SpineRole::Model
        ) || (self.role == SpineRole::Asset && self.step.is_some())
    }

    /// Whether this row carries a non-empty quarantine step mark for
    /// [`crate::spine::SpineWidth::Thin`]: on a [`SpineRole::DrawerStep`] whose
    /// step produces a non-empty `__failed` table, or on a collapsed
    /// [`SpineRole::PlumbingDrawer`] when drawers are folded
    /// (`thin_spine_keeps_quarantine_diamond_when_drawer_is_open`).
    #[must_use]
    pub fn has_thin_quarantine(&self) -> bool {
        self.quarantine_step.is_some()
            && match self.role {
                SpineRole::DrawerStep => true,
                SpineRole::PlumbingDrawer => self.fold.as_ref().is_none_or(|f| f.folded),
                _ => false,
            }
    }

    /// A row with no state, badges, output, timing, fold or lanes, which the
    /// spine fills in afterwards where they apply.
    fn plain(row: PlainSpineRow) -> Self {
        Self {
            label: row.label,
            kind: row.kind,
            depth: row.depth,
            marker: row.marker,
            role: row.role,
            selected: row.selected,
            id: row.id,
            step: None,
            stage: None,
            badge_text: None,
            kind_badge: None,
            hidden_matches: 0,
            dimmed: false,
            count_badge: None,
            struck: row.struck,
            state: None,
            output: None,
            row_count: None,
            quarantine_step: None,
            lost: None,
            timing: None,
            fold: None,
            lanes: Lanes::default(),
            marks: Vec::new(),
            shown: None,
        }
    }
}

/// Display text for a file row, short enough for the navigator rail, or `None`
/// to show `label` as it is.
///
/// A label starting with `./` drops that prefix
/// (`file_rows_drop_leading_dot_slash_for_display_only`). An absolute path reads
/// from `~` where it is under `home`, and out of an App Sandbox container's
/// links to the analyst's own folders. arc records a file's path in lower case,
/// so it is shown as `written`, the Protocol's sources by their lower-case
/// path, spells it, where one does
/// (`a_file_row_reads_from_home_and_out_of_a_sandbox_container`).
fn file_row_shown(label: &str, written: &BTreeMap<String, PathBuf>, home: &Path) -> Option<String> {
    if label.starts_with('/') {
        let path = written
            .get(&label.to_lowercase())
            .map_or(Path::new(label), PathBuf::as_path);
        let shown = crate::protocols_dir::shown_from_home(path, home);
        return (shown != label).then_some(shown);
    }
    let plain = label.trim_start_matches("./");
    (!plain.is_empty() && plain.len() < label.len()).then(|| plain.to_string())
}

/// A step's row count with what it lost beside it: `507 rows, 105 left out`.
fn with_loss(rows: u64, lost: Option<&str>) -> String {
    match lost {
        Some(lost) => format!("{}, {lost}", rows_output(rows)),
        None => rows_output(rows),
    }
}

/// `n` rows, written as a spine row's output: `1 row`, `19,028 rows`.
pub(super) fn rows_output(n: u64) -> String {
    if n == 1 {
        "1 row".to_string()
    } else {
        format!("{} rows", crate::column_header::thousands(n))
    }
}

/// Fill in the gutter's lanes for `rows`, mapping `full`'s edges through
/// `folded.full_to_visible` so gutter lines connect only visible rows within
/// the same stage or group section and close cleanly above every
/// [`SpineRole::StageHeader`] and [`SpineRole::GroupHeader`] row
/// (`stage_header_leaves_no_dangling_vertical_lane`).
fn fill_lanes(full: &AssetGraph, folded: &FoldedGraph, rows: &mut [SpineRow]) {
    // Identify hidden tables revealed inside an open plumbing drawer (during
    // `SpinePick`) so they pass enclosing section lanes straight through in
    // `lanes.through` rather than opening cross-indent edges.
    let mut in_open_drawer: Vec<bool> = Vec::with_capacity(rows.len());
    let mut open_drawer_depth: Option<u8> = None;
    for row in rows.iter() {
        let nested = match row.role {
            SpineRole::PlumbingDrawer => {
                open_drawer_depth = row
                    .fold
                    .as_ref()
                    .is_some_and(|f| !f.folded)
                    .then_some(row.depth);
                false
            }
            SpineRole::DrawerStep => false,
            SpineRole::Asset | SpineRole::Step | SpineRole::Model => {
                let inside = open_drawer_depth.is_some_and(|d| row.depth > d);
                if !inside {
                    open_drawer_depth = None;
                }
                inside
            }
            _ => {
                open_drawer_depth = None;
                false
            }
        };
        in_open_drawer.push(nested);
    }

    let mut visible_row: BTreeMap<&AssetId, usize> = BTreeMap::new();
    for (at, row) in rows.iter().enumerate() {
        if row.role == SpineRole::Asset && !in_open_drawer[at] {
            if let Some(id) = &row.id {
                if folded.graph.nodes.contains_key(id) {
                    visible_row.entry(id).or_insert(at);
                }
            }
        }
    }
    // Map each multi-output child asset row back to its parent `SpineRole::Step` row.
    let mut parent_step_of: BTreeMap<usize, usize> = BTreeMap::new();
    let mut current_parent: Option<(usize, u8)> = None;
    for (at, row) in rows.iter().enumerate() {
        match row.role {
            SpineRole::Step => {
                current_parent = Some((at, row.depth));
            }
            SpineRole::Asset if in_open_drawer[at] => {}
            SpineRole::Asset => {
                if let Some((step_idx, step_depth)) = current_parent {
                    if row.depth == step_depth.saturating_add(1) && row.step.is_none() {
                        parent_step_of.insert(at, step_idx);
                    } else {
                        current_parent = None;
                    }
                }
            }
            SpineRole::PlumbingDrawer | SpineRole::DrawerStep => {}
            _ => {
                current_parent = None;
            }
        }
    }

    // Partition rows into contiguous lane sections broken by section headers
    // (`StageHeader`, `GroupHeader`, `Caption`) and by exiting a group back to
    // stage depth (`depth <= 1`) so gutter edges stay inside one section
    // without crossing headers or indentation boundaries
    // (`stage_header_leaves_no_dangling_vertical_lane`).
    let mut section_of: Vec<usize> = Vec::with_capacity(rows.len());
    let mut section = 0usize;
    let mut in_group = false;
    for row in rows.iter() {
        match row.role {
            SpineRole::StageHeader | SpineRole::Caption => {
                section += 1;
                in_group = false;
                section_of.push(section);
                section += 1;
            }
            SpineRole::GroupHeader => {
                section += 1;
                in_group = true;
                section_of.push(section);
                section += 1;
            }
            SpineRole::Asset | SpineRole::Step | SpineRole::Model => {
                if in_group && row.depth <= 1 {
                    section += 1;
                    in_group = false;
                }
                section_of.push(section);
            }
            SpineRole::PlumbingDrawer | SpineRole::DrawerStep | SpineRole::Pending => {
                section_of.push(section);
            }
        }
    }

    let mut edges: Vec<(usize, usize)> = Vec::new();
    for (&child_at, &step_at) in &parent_step_of {
        if child_at > step_at && section_of[step_at] == section_of[child_at] {
            edges.push((step_at, child_at));
        }
    }
    for edge in &full.edges {
        let from_vis = folded.full_to_visible.get(&edge.from).unwrap_or(&edge.from);
        let to_vis = folded.full_to_visible.get(&edge.to).unwrap_or(&edge.to);
        if from_vis == to_vis {
            continue;
        }
        let (Some(&from_at), Some(&to_at)) = (visible_row.get(from_vis), visible_row.get(to_vis))
        else {
            continue;
        };
        let target = parent_step_of.get(&to_at).copied().unwrap_or(to_at);
        if target > from_at && section_of[from_at] == section_of[target] {
            edges.push((from_at, target));
        }
    }

    let nodes: Vec<Option<usize>> = rows
        .iter()
        .enumerate()
        .map(|(at, row)| {
            (!in_open_drawer[at]
                && matches!(
                    row.role,
                    SpineRole::Asset | SpineRole::Step | SpineRole::Model
                ))
            .then_some(at)
        })
        .collect();
    for (row, lanes) in rows
        .iter_mut()
        .zip(crate::spine::lanes(nodes.len(), &nodes, &edges))
    {
        row.lanes = lanes;
    }
}

/// The separator a caption row puts between its clauses.
const CAPTION_SEPARATOR: &str = "   \u{b7}   ";

/// The nodes of `graph` a grid can list — each tabular node, in id order.
pub(super) fn viewable_nodes(graph: &AssetGraph) -> impl Iterator<Item = &AssetId> {
    graph
        .nodes
        .iter()
        .filter(|(_, node)| node.kind.is_tabular())
        .map(|(id, _)| id)
}

/// A caption row's text: its clauses, separated.
pub(crate) fn caption(clauses: &[&str]) -> String {
    clauses.join(CAPTION_SEPARATOR)
}

/// The model step row's label.
pub const MODEL_STEP: &str = "model";

/// Build a pending draft [`SpineRow`] for an unrecorded grid-footer filter or
/// sort, carrying its tooltip in `marks` and `unsaved` as its trailing output.
pub(crate) fn pending_step_row(pending: &crate::spine::PendingSpineStep) -> SpineRow {
    let mut row = SpineRow::plain(PlainSpineRow {
        label: pending.label().to_string(),
        kind: format!("pending \u{b7} {}", pending.summary),
        depth: 1,
        marker: SpineMarker::Unrecorded,
        role: SpineRole::Pending,
        selected: false,
        id: None,
        struck: false,
    });
    row.shown = Some(pending.summary.clone());
    row.output = Some("unsaved".to_string());
    row.marks = vec![pending.tooltip()];
    row
}

/// Splice a [`SpineRole::Pending`] draft row into `spine` immediately beneath
/// `pending.parent_table`'s asset row (after any plumbing drawer and earlier
/// pending rows belonging to it), inheriting that table's gutter lane so a
/// dashed connector leads into it.
pub(crate) fn with_pending_step(
    mut spine: Spine,
    pending: &crate::spine::PendingSpineStep,
) -> Spine {
    let mut row = pending_step_row(pending);
    let parent_idx = spine.rows.iter().position(|r| {
        r.role == SpineRole::Asset && r.label.eq_ignore_ascii_case(&pending.parent_table)
    });
    let insert_at = if let Some(idx) = parent_idx {
        let parent_lane = spine.rows[idx].lanes.node.unwrap_or(0);
        row.depth = spine.rows[idx].depth;
        row.lanes.node = Some(parent_lane);
        row.lanes.from_above.push(parent_lane);
        let mut after = idx + 1;
        while after < spine.rows.len()
            && matches!(
                spine.rows[after].role,
                SpineRole::PlumbingDrawer | SpineRole::DrawerStep | SpineRole::Pending
            )
        {
            if !spine.rows[after].lanes.through.contains(&parent_lane) {
                spine.rows[after].lanes.through.push(parent_lane);
            }
            after += 1;
        }
        if after > idx + 1 && !spine.rows[idx].lanes.to_below.contains(&parent_lane) {
            spine.rows[idx].lanes.to_below.push(parent_lane);
        }
        after
    } else {
        row.lanes.node = Some(0);
        row.lanes.from_above.push(0);
        spine.rows.len()
    };
    if let Some(next_row) = spine.rows.get(insert_at) {
        let through: BTreeSet<u8> = next_row
            .lanes
            .through
            .iter()
            .chain(&next_row.lanes.from_above)
            .copied()
            .collect();
        row.lanes.through = through.into_iter().collect();
    }
    spine.rows.insert(insert_at, row);
    spine
}

/// Splice the listed pending exploratory draft steps into `spine` in
/// chronological order.
pub(crate) fn with_pending_steps(
    mut spine: Spine,
    pending: &[crate::spine::PendingSpineStep],
) -> Spine {
    for step in pending {
        spine = with_pending_step(spine, step);
    }
    spine
}

/// Mark spine rows whose in-memory SQL buffer holds unsaved edits.
pub(crate) fn with_dirty_steps(mut spine: Spine, dirty: &BTreeSet<StepId>) -> Spine {
    if dirty.is_empty() {
        return spine;
    }
    for row in &mut spine.rows {
        if row.step_id().is_some_and(|s| dirty.contains(s)) {
            row.output = Some(match row.output.take() {
                Some(prev) if !prev.contains("unsaved") => format!("{prev} \u{b7} unsaved"),
                Some(prev) => prev,
                None => "unsaved".to_string(),
            });
        }
    }
    spine
}

/// The model step's row: the joins the model makes, counted.
pub(crate) fn model_step_row(joins: usize) -> SpineRow {
    let mut row = SpineRow::plain(PlainSpineRow {
        label: MODEL_STEP.to_string(),
        kind: format!("model \u{b7} {}", counted(joins, "join")),
        depth: 1,
        marker: SpineMarker::Filled,
        role: SpineRole::Model,
        selected: false,
        id: None,
        struck: false,
    });
    row.stage = Some(ResolvedStage::Model);
    row.state = Some(SpineState::Ok);
    row.output = Some(counted(joins, "join"));
    row
}

/// `n` and its noun, pluralised — `1 step`, `9 columns`.
pub(super) fn counted(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("{n} {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// [`counted`] for a title: a count up to ten in words.
fn said_count(n: usize, noun: &str) -> String {
    const WORDS: [&str; 10] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    let figure = counted(n, noun);
    match n.checked_sub(1).and_then(|at| WORDS.get(at)) {
        Some(word) => figure.replacen(&n.to_string(), word, 1),
        None => figure,
    }
}

/// The word a seam's kind is drawn as — the steps sheet's own vocabulary, so
/// one step named in two places is named the same way twice.
pub(super) fn seam_kind_word(graph: &AssetGraph, step: &StepId) -> &'static str {
    match graph.seams.get(step).map(|seam| &seam.kind) {
        Some(SeamKind::Op { .. }) => "op",
        Some(SeamKind::Sql { .. }) => "sql",
        Some(SeamKind::Check { .. }) => "check",
        Some(SeamKind::Measure { .. }) => "measure",
        Some(SeamKind::Command) => "command",
        Some(SeamKind::Opaque) | None => "?",
    }
}

/// The Steps sheet's rows for the record `view` of a run of the steps of
/// `graph`: the record's, and for each step a preview left out
/// ([`crate::preview_writes`]) the row of a step not run, in the order of
/// `graph`.
pub(super) fn sheet_rows_of_run(
    view: &brightfield_protocol::ContractView,
    graph: &AssetGraph,
    typed: impl Fn(&str) -> bool,
) -> Vec<StepRow> {
    let recorded = StepsSheet::from_view(view).rows().to_vec();
    let left_out: Vec<StepRow> = synth_sheet_rows(graph)
        .into_iter()
        .filter(|row| !view.steps.contains_key(&row.name) && !typed(&row.name))
        .collect();
    if left_out.is_empty() {
        return recorded;
    }
    let mut rows = recorded;
    for row in &mut rows {
        if let Some(seam) = graph.seams.get(&row.name) {
            row.order = seam.index;
        }
    }
    rows.extend(left_out);
    StepsSheet::from_rows(rows).rows().to_vec()
}

/// Synthesise the flat run-ordered step rows from the graph's seams — the S
/// sheet's content on the offline path (no `ContractView`; status is unrun).
pub(super) fn synth_sheet_rows(graph: &AssetGraph) -> Vec<StepRow> {
    graph
        .seams
        .values()
        .map(|seam| {
            let (kind, detail) = match &seam.kind {
                SeamKind::Op { name, .. } => ("op", name.clone()),
                SeamKind::Sql { model } => ("sql", model.clone()),
                SeamKind::Check { model } => ("check", model.clone()),
                SeamKind::Measure { model } => ("measure", model.clone()),
                SeamKind::Command => ("command", String::new()),
                SeamKind::Opaque => ("?", String::new()),
            };
            StepRow {
                order: seam.index,
                name: seam.step.clone(),
                label: seam.step.clone(),
                kind,
                detail,
                status: "not run",
                live_state: None,
                skip_reason: None,
                gate: seam.gate,
            }
        })
        .collect()
}

/// Worst-wins priority for rolling up multiple step states onto a header or
/// drawer's single canonical [`SpineState`].
fn state_priority(state: SpineState) -> u8 {
    match state {
        SpineState::Failed => 4,
        SpineState::Running => 3,
        SpineState::Stale => 2,
        SpineState::NotRun => 1,
        SpineState::Ok => 0,
    }
}

fn rollup_states(states: impl IntoIterator<Item = SpineState>) -> Option<SpineState> {
    let mut best: Option<SpineState> = None;
    for s in states {
        best = match best {
            None => Some(s),
            Some(prev) => {
                if state_priority(s) > state_priority(prev) {
                    Some(s)
                } else {
                    Some(prev)
                }
            }
        };
    }
    best
}

fn format_kinds_summary(kinds: &[KindBadge], limit: usize) -> Option<String> {
    if kinds.is_empty() {
        return None;
    }
    let parts: Vec<&'static str> = kinds.iter().take(limit).map(|k| k.label()).collect();
    Some(parts.join(" \u{b7} "))
}

/// Mutable emission cursor threaded through band/group/node builders inside
/// [`ProtocolModel::spine_with_joins`].
struct SpineEmitCtx<'a> {
    fold_state: &'a FoldState,
    folded: &'a FoldedGraph,
    open_drawer_hidden: &'a BTreeSet<AssetId>,
    reveal_targets: &'a [&'a str],
    timings: &'a BTreeMap<String, Timing>,
    filter_signals: FilterSignals<'a>,
    /// What the filter keeps, counted on `folded`.
    matches: &'a FilterMatches,
    /// How deep a row inside a group stands: one level under its group's
    /// heading, or level with the rest on a plain list, which has none.
    grouped_depth: u8,
    emitted_nodes: BTreeSet<AssetId>,
    emitted_steps: BTreeSet<StepId>,
    rows: Vec<SpineRow>,
}

/// The assets among `visible_nodes` each step makes, looked up in `folded` as
/// it draws them, then in the full graph.
fn visible_outputs_by_step(
    folded: &FoldedGraph,
    graph_full: &AssetGraph,
    visible_nodes: &[AssetId],
) -> BTreeMap<StepId, Vec<AssetId>> {
    let mut by_step: BTreeMap<StepId, Vec<AssetId>> = BTreeMap::new();
    for nid in visible_nodes {
        let node = folded.graph.nodes.get(nid);
        let Some(node) = node.or_else(|| graph_full.nodes.get(nid)) else {
            continue;
        };
        if node.kind == AssetKind::Source {
            continue;
        }
        if let Some(step) = &node.step {
            by_step.entry(step.clone()).or_default().push(nid.clone());
        }
    }
    by_step
}

/// The owned maps behind a [`FilterSignals`].
#[derive(Debug, Default)]
pub(super) struct FilterSignalMaps {
    pub(super) quarantine_rows: BTreeMap<AssetId, u64>,
    pub(super) warning_steps: BTreeSet<StepId>,
    pub(super) one_item_warnings: BTreeMap<StepId, BTreeSet<AssetId>>,
}

impl FilterSignalMaps {
    pub(super) fn signals<'a>(
        &'a self,
        statuses: &'a BTreeMap<StepId, SeamStatus>,
    ) -> FilterSignals<'a> {
        FilterSignals {
            statuses,
            quarantine_rows: &self.quarantine_rows,
            warning_steps: &self.warning_steps,
            one_item_warnings: &self.one_item_warnings,
        }
    }
}

/// What a [`Warning`] is about. The same words about two steps are two
/// warnings; about one asset they are one, however many steps carry them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum WarningAbout<'a> {
    /// An asset, which the words name.
    Asset,
    /// A step as a whole.
    Step(&'a str),
    /// One node, whose issue no step mark explains.
    Node(&'a str),
    /// A step's flagged check, which its row's outcome line words.
    Check(&'a str),
}

/// One distinct warning, as a badge counts it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Warning<'a> {
    about: WarningAbout<'a>,
    words: String,
}

impl<'a> Warning<'a> {
    fn of_mark(step: &'a str, mark: &StepMark) -> Self {
        Self {
            about: match mark.asset() {
                Some(_) => WarningAbout::Asset,
                None => WarningAbout::Step(step),
            },
            words: mark.words(),
        }
    }
}

/// A trailing badge's words: the values that did not convert, or else how many
/// warnings.
fn warning_badge(failed_rows: u64, warnings: &BTreeSet<Warning<'_>>) -> Option<String> {
    if failed_rows > 0 {
        return Some(crate::step_loss::values_not_converted(failed_rows));
    }
    (!warnings.is_empty()).then(|| format!("{} warn", warnings.len()))
}

/// Whether `mark` is about one table or statement and not the whole step.
pub(super) fn is_about_one_item(mark: &StepMark) -> bool {
    mark.asset().is_some() || matches!(mark, StepMark::UnreadStatement { .. })
}

/// Whether `step`'s `mark` is about `node`: the asset it names, the chip of
/// the statement arc could not read, or else anything the step makes. These
/// are the nodes the graph writes the mark's words on, and that chip.
pub(super) fn is_about(mark: &StepMark, step: &str, id: &str, node: &AssetNode) -> bool {
    let own_step = node.step.as_deref() == Some(step);
    if let StepMark::UnreadStatement { statement, .. } = mark {
        return own_step
            && node.kind == AssetKind::Opaque
            && id.ends_with(&format!("#{}", statement.saturating_sub(1)));
    }
    match mark.asset() {
        Some(asset) => {
            node.kind != AssetKind::Opaque && node.label.to_lowercase() == asset.to_lowercase()
        }
        None => own_step && node.kind != AssetKind::Source,
    }
}

impl ProtocolModel {
    /// The outline rows in topological order (over the collapsed graph), with
    /// the table's own columns listed under it.
    #[must_use]
    pub fn outline(&self) -> Vec<OutlineRow> {
        let rows = outline_rows(&self.folded.graph, &self.statuses, self.selected());
        let Some(table) = self.table.as_ref() else {
            return rows;
        };
        let mut out = Vec::with_capacity(rows.len() + self.columns.len());
        for row in rows {
            let under = row.id == *table;
            let row_id = row.id.clone();
            out.push(row);
            if let Some((_, previewed)) = self
                .previewed_columns
                .as_ref()
                .filter(|(node, _)| row_id == *node)
            {
                out.extend(previewed.iter().map(|column| {
                    OutlineRow::column(
                        column_row_id(&row_id, &column.name),
                        column.name.clone(),
                        column.leaf.clone(),
                        self.selected_column.as_deref() == Some(column.name.as_str()),
                    )
                }));
            }
            if under {
                out.extend(self.columns.iter().map(|c| {
                    OutlineRow::column(
                        column_row_id(table, &c.column),
                        c.column.clone(),
                        c.leaf.clone(),
                        self.selected_column.as_deref() == Some(c.column.as_str()),
                    )
                }));
            }
        }
        out
    }

    /// **The spine**: a plain list of rows for a short Protocol
    /// ([`Self::lists_plainly`]), and otherwise left stage headers in band order,
    /// authored group headers, merged 1:1 `(Step, Asset)` rows, multi-output
    /// parent step + child assets, and collapsible plumbing drawers.
    #[must_use]
    pub fn spine(&self) -> Vec<SpineRow> {
        self.spine_with_joins().rows
    }

    /// The rows with their stage and group headings, as a longer Protocol lists
    /// them, for tests of the headings over a few steps.
    #[cfg(test)]
    fn headed_spine(&self) -> Vec<SpineRow> {
        self.spine_listing(&self.fold_state, &self.folded, &[], false)
            .rows
    }

    /// Build the folded spine from [`Self::folded`] with gutter lanes mapped
    /// through `folded.full_to_visible`.
    #[must_use]
    pub fn spine_with_joins(&self) -> Spine {
        self.spine_with_joins_for(&self.fold_state, &self.folded, &[])
    }

    /// Build a fold-independent spine for [`crate::spine::SpineWidth::Thin`]
    /// with every stage, group, parameterised family, and plumbing drawer
    /// expanded, without changing [`Self::fold_state`] or [`Self::folded`]
    /// (`thin_shows_one_mark_per_step_with_the_focused_one_marked`).
    ///
    /// Deduplicates `DrawerStep` rows whose step already has a mark on a
    /// visible `Step` or merged `Asset` row (such as `silver_<table>` on an
    /// ingest anchor, or `load_<table>` when `raw_<table>` stays visible) while
    /// preserving quarantine diamond marks
    /// (`thin_spine_quarantine_diamond_opens_orders_never_sibling_customers`).
    #[must_use]
    pub fn spine_for_thin(&self) -> Spine {
        let expand = FoldState::expand_all(&self.folded);
        let mut spine = if expand == self.fold_state {
            self.spine_listing(&self.fold_state, &self.folded, &[], false)
        } else {
            let input = ClassificationInput {
                sql_sources: &self.sql_sources,
                source_steps: &self.source_steps,
            };
            let expanded = fold_graph(&self.graph_full, &input, &expand);
            self.spine_listing(&expand, &expanded, &[], false)
        };
        let top_level_steps: BTreeSet<String> = spine
            .rows
            .iter()
            .filter_map(|r| match r.role {
                SpineRole::Step => Some(r.label.clone()),
                SpineRole::Asset => r.step.clone(),
                _ => None,
            })
            .collect();
        spine.rows.retain(|r| {
            r.role != SpineRole::DrawerStep
                || r.has_thin_quarantine()
                || !top_level_steps.contains(&r.label)
        });
        spine
    }

    /// Build a Spine using a temporary derived [`FoldState`] that opens
    /// plumbing drawers, parameterised families, stage bands, and group bands
    /// enclosing any of `target_labels` (case-insensitively), leaving
    /// `self.fold_state` and `self.folded` untouched so resting folds return
    /// automatically when the pick closes
    /// (`candidate_tables_inside_collapsed_bands_are_reachable_during_spine_pick`).
    #[must_use]
    pub(crate) fn spine_revealing_tables(&self, target_labels: &[&str]) -> Spine {
        if target_labels.is_empty() {
            return self.spine_with_joins();
        }
        let mut temp_fold = self.fold_state.clone();
        let label_matches = |label: &str| {
            target_labels
                .iter()
                .any(|target| label.eq_ignore_ascii_case(target))
        };
        let node_matches_in = |graph: &AssetGraph, nid: &AssetId| {
            self.graph_full
                .nodes
                .get(nid)
                .or_else(|| graph.nodes.get(nid))
                .is_some_and(|node| label_matches(&node.label))
        };

        // Layer 1 & 2 first: open any plumbing drawer whose hidden nodes
        // contain a target table, and any parameterised family whose member
        // steps produce a target table.
        let mut opened_drawer_anchors: BTreeSet<AssetId> = BTreeSet::new();
        for (anchor, drawer) in &self.folded.classification.drawers {
            if drawer
                .hidden_nodes
                .iter()
                .any(|nid| node_matches_in(&self.folded.graph, nid))
            {
                temp_fold.open_drawers.insert(anchor.clone());
                opened_drawer_anchors.insert(anchor.clone());
            }
        }
        for family in brightfield_protocol::families(&self.graph_full) {
            let member_matches = self.graph_full.nodes.values().any(|node| {
                node.step
                    .as_deref()
                    .is_some_and(|step| family.members.iter().any(|m| m == step))
                    && label_matches(&node.label)
            });
            if member_matches {
                temp_fold.open_families.insert(family.id);
            }
        }

        let input = ClassificationInput {
            sql_sources: &self.sql_sources,
            source_steps: &self.source_steps,
        };
        let after_l1_l2 = (temp_fold != self.fold_state)
            .then(|| fold_graph(&self.graph_full, &input, &temp_fold));
        let band_source = after_l1_l2.as_ref().unwrap_or(&self.folded);

        // Layer 3: open any stage band and group band enclosing a target table
        // or the anchor of a drawer opened above.
        let fold_before_l3 = temp_fold.clone();
        let band_node_relevant = |nid: &AssetId| {
            node_matches_in(&band_source.graph, nid) || opened_drawer_anchors.contains(nid)
        };
        for band in &band_source.bands {
            if band.node_ids.iter().any(band_node_relevant) {
                temp_fold.open_stages.insert(band.id.clone());
            }
            for group in &band.groups {
                if group.node_ids.iter().any(band_node_relevant) {
                    temp_fold.open_stages.insert(band.id.clone());
                    temp_fold.open_groups.insert(group.id.clone());
                }
            }
        }

        if temp_fold != fold_before_l3 {
            let temp_folded = fold_graph(&self.graph_full, &input, &temp_fold);
            self.spine_with_joins_for(&temp_fold, &temp_folded, target_labels)
        } else if let Some(temp_folded) = after_l1_l2 {
            self.spine_with_joins_for(&temp_fold, &temp_folded, target_labels)
        } else {
            self.spine_with_joins_for(&temp_fold, &self.folded, target_labels)
        }
    }

    /// Whether the open list draws this Protocol as a plain list: its steps
    /// joined by a line, without stage or group headings, where the steps that
    /// are not plumbing number at most [`AUTO_FOLD_STEP_THRESHOLD`]. It is the count
    /// past which a Protocol opens folded.
    #[must_use]
    pub fn lists_plainly(&self) -> bool {
        self.folded.non_plumbing_step_count <= AUTO_FOLD_STEP_THRESHOLD
    }

    /// [`Self::spine_listing`] as the open list draws it. A plain list has no
    /// heading to unfold a stage from, so it is built with its stages and
    /// groups open, whatever the graph has folded.
    fn spine_with_joins_for(
        &self,
        fold_state: &FoldState,
        folded: &FoldedGraph,
        reveal_targets: &[&str],
    ) -> Spine {
        if !self.lists_plainly() {
            return self.spine_listing(fold_state, folded, reveal_targets, false);
        }
        let mut open = fold_state.clone();
        for band in &folded.bands {
            open.open_stages.insert(band.id.clone());
            for group in &band.groups {
                open.open_groups.insert(group.id.clone());
            }
        }
        if open == *fold_state {
            return self.spine_listing(fold_state, folded, reveal_targets, true);
        }
        let input = ClassificationInput {
            sql_sources: &self.sql_sources,
            source_steps: &self.source_steps,
        };
        let opened = fold_graph(&self.graph_full, &input, &open);
        self.spine_listing(&open, &opened, reveal_targets, true)
    }

    /// The spine's rows under `fold_state`, with the stage and group headings
    /// left out where `plain`.
    fn spine_listing(
        &self,
        fold_state: &FoldState,
        folded: &FoldedGraph,
        reveal_targets: &[&str],
        plain: bool,
    ) -> Spine {
        let timings = self.spine_timings();

        // Nodes hidden inside currently-open drawers belong under their
        // `PlumbingDrawer` row rather than at top level of a stage band.
        let mut open_drawer_hidden: BTreeSet<AssetId> = BTreeSet::new();
        for anchor in &fold_state.open_drawers {
            if let Some(drawer) = folded.classification.drawers.get(anchor) {
                for nid in &drawer.hidden_nodes {
                    open_drawer_hidden.insert(nid.clone());
                }
            }
        }

        let signal_maps = if self.filter_matches.active {
            self.filter_signal_maps()
        } else {
            FilterSignalMaps::default()
        };
        let filter_signals = signal_maps.signals(&self.statuses);
        // The matches held are counted on the graph's own tiles. A plain list
        // opened past the graph's folds has other rows, so it counts its own.
        let reopened = plain && self.filter_matches.active && !std::ptr::eq(folded, &self.folded);
        let own_matches = reopened
            .then(|| evaluate_filter(&self.graph_full, folded, &filter_signals, &self.filter));

        let mut ctx = SpineEmitCtx {
            fold_state,
            folded,
            open_drawer_hidden: &open_drawer_hidden,
            reveal_targets,
            timings: &timings,
            filter_signals,
            matches: own_matches.as_ref().unwrap_or(&self.filter_matches),
            grouped_depth: if plain { 1 } else { 2 },
            emitted_nodes: BTreeSet::new(),
            emitted_steps: BTreeSet::new(),
            rows: Vec::new(),
        };

        let has_model_band = folded.bands.iter().any(|b| b.stage == ResolvedStage::Model);
        let mut model_emitted = false;

        for band in &folded.bands {
            // When a model file exists and there is no dedicated Model stage
            // band in the graph, insert a synthetic Model stage band in
            // canonical stage order (after Join, before Publish).
            if !has_model_band
                && !model_emitted
                && self.model_joins.is_some()
                && band.stage.canonical_rank() > ResolvedStage::Model.canonical_rank()
            {
                self.push_synthetic_model_band(&mut ctx.rows);
                model_emitted = true;
            }
            let attach_model =
                band.stage == ResolvedStage::Model && !model_emitted && self.model_joins.is_some();
            if attach_model {
                model_emitted = true;
            }
            self.emit_stage_band(band, attach_model, &mut ctx);
        }

        if !model_emitted && self.model_joins.is_some() {
            self.push_synthetic_model_band(&mut ctx.rows);
        }

        // Emit any nodeless non-drawer steps whose resolved stage had no asset
        // band in `folded.bands` (for example a standalone SQL `check:` or
        // `measure:` whose target stage is `Publish` on a table-only Protocol).
        let mut band_steps: BTreeSet<&str> = BTreeSet::new();
        for band in &folded.bands {
            for s in &band.step_ids {
                band_steps.insert(s.as_str());
            }
        }
        let mut unattached: Vec<(usize, StepId, ResolvedStage)> = self
            .graph_full
            .seams
            .values()
            .filter(|seam| {
                !ctx.emitted_steps.contains(&seam.step)
                    && !band_steps.contains(seam.step.as_str())
                    && !folded
                        .classification
                        .step_to_drawer_anchor
                        .contains_key(&seam.step)
                    && !self.graph_full.nodes.contains_key(&seam.step)
            })
            .map(|seam| {
                let stage = folded
                    .classification
                    .step_stages
                    .get(&seam.step)
                    .cloned()
                    .unwrap_or(ResolvedStage::Publish);
                (seam.index, seam.step.clone(), stage)
            })
            .collect();
        unattached.sort_by(|a, b| {
            (a.2.canonical_rank(), a.0, &a.1).cmp(&(b.2.canonical_rank(), b.0, &b.1))
        });
        let mut by_stage: Vec<(ResolvedStage, Vec<StepId>)> = Vec::new();
        for (_, step_id, stage) in unattached {
            if let Some((_, list)) = by_stage.last_mut().filter(|(s, _)| s == &stage) {
                list.push(step_id);
            } else {
                by_stage.push((stage, vec![step_id]));
            }
        }
        for (stage, step_ids) in by_stage {
            let state = self.rolled_up_state(&step_ids, &[]);
            let mut header = SpineRow::plain(PlainSpineRow {
                label: stage.display_label().into_owned(),
                kind: "stage".to_string(),
                depth: 0,
                marker: SpineMarker::None,
                role: SpineRole::StageHeader,
                selected: false,
                id: None,
                struck: false,
            });
            header.stage = Some(stage.clone());
            header.state = Some(state);
            header.count_badge = Some(step_ids.len());
            header.dimmed =
                ctx.matches.active && !step_ids.iter().any(|s| self.step_matches_filter(s, &ctx));
            ctx.rows.push(header);
            for step_id in step_ids {
                ctx.emitted_steps.insert(step_id.clone());
                let row = self.build_standalone_step_row(&step_id, &stage, 1, &ctx);
                ctx.rows.push(row);
            }
        }

        // An unfolded parameterised family carries its fold control on the
        // first row of its members (whether standalone Step or merged 1:1 Asset).
        if !fold_state.open_families.is_empty() {
            for family in brightfield_protocol::families(&self.graph_full) {
                if !fold_state.open_families.contains(&family.id) {
                    continue;
                }
                if let Some(row) = ctx.rows.iter_mut().find(|row| {
                    row.step_id()
                        .is_some_and(|step| family.members.iter().any(|m| m == step))
                }) {
                    row.fold = Some(SpineFold {
                        family: family.id,
                        kind: SpineFoldKind::Family,
                        folded: false,
                        members: family.count,
                    });
                }
            }
        }

        if plain {
            ctx.rows
                .retain(|row| !matches!(row.role, SpineRole::StageHeader | SpineRole::GroupHeader));
            // The count stands alone at the row's end; its hover says of what.
            for row in &mut ctx.rows {
                if let Some(n) = row.row_count {
                    if row.output.as_deref() == Some(rows_output(n).as_str()) {
                        row.output = Some(crate::column_header::thousands(n));
                    }
                }
            }
        }
        fill_lanes(&self.graph_full, folded, &mut ctx.rows);
        Spine {
            rows: ctx.rows,
            plain,
        }
    }

    fn model_matches_filter(&self) -> bool {
        if !self.filter_matches.active {
            return true;
        }
        if self.filter.warnings_only || self.filter.lineage_anchor.is_some() {
            return false;
        }
        if let Some(stage) = &self.filter.stage {
            if *stage != ResolvedStage::Model {
                return false;
            }
        }
        if self.filter.kind.is_some() {
            return false;
        }
        let stage_label = ResolvedStage::Model.display_label();
        brightfield_protocol::selector::matches_synthetic_step(
            &self.filter.query,
            MODEL_STEP,
            &stage_label,
        )
    }

    fn push_synthetic_model_band(&self, rows: &mut Vec<SpineRow>) {
        let Some(model_joins) = &self.model_joins else {
            return;
        };
        let dimmed = self.filter_matches.active && !self.model_matches_filter();
        let mut header = SpineRow::plain(PlainSpineRow {
            label: ResolvedStage::Model.display_label().into_owned(),
            kind: "stage".to_string(),
            depth: 0,
            marker: SpineMarker::None,
            role: SpineRole::StageHeader,
            selected: false,
            id: None,
            struck: false,
        });
        header.stage = Some(ResolvedStage::Model);
        header.state = Some(SpineState::Ok);
        header.count_badge = Some(1);
        header.dimmed = dimmed;
        rows.push(header);
        let mut model_row = model_step_row(model_joins.joins.len());
        model_row.dimmed = dimmed;
        rows.push(model_row);
    }

    fn emit_stage_band(&self, band: &StageBand, attach_model: bool, ctx: &mut SpineEmitCtx<'_>) {
        let band_open = ctx.fold_state.open_stages.contains(&band.id);
        let band_state = self.rolled_up_state(&band.step_ids, &band.node_ids);
        let band_badge = self.rolled_up_badge(&band.step_ids, &band.node_ids);
        let extra_model = usize::from(attach_model);
        let count = band.step_ids.len().max(band.node_ids.len()) + extra_model;

        let hidden_matches = if band_open {
            0
        } else {
            ctx.matches
                .hidden_match_counts
                .get(&band.id)
                .copied()
                .unwrap_or(0)
        };
        // An open header is set below, from the rows under it.
        let dimmed = ctx.matches.active
            && !ctx.matches.visible_matches.contains(&band.id)
            && hidden_matches == 0
            && !(attach_model && self.model_matches_filter());

        let quiet_summary = (!band_open).then(|| {
            if !band.groups.is_empty() {
                counted(band.groups.len(), "group")
            } else {
                let kinds = self.rollup_band_kinds(&band.node_ids, &band.step_ids);
                format_kinds_summary(&kinds, 2).unwrap_or_default()
            }
        });
        let quiet_summary = quiet_summary.filter(|s| !s.is_empty());

        let mut header = SpineRow::plain(PlainSpineRow {
            label: band.stage.display_label().into_owned(),
            kind: "stage".to_string(),
            depth: 0,
            marker: SpineMarker::None,
            role: SpineRole::StageHeader,
            selected: self.selected() == Some(&band.id),
            id: Some(band.id.clone()),
            struck: false,
        });
        header.stage = Some(band.stage.clone());
        header.state = Some(band_state);
        header.output = quiet_summary;
        header.badge_text = (!band_open).then_some(band_badge).flatten();
        header.hidden_matches = hidden_matches;
        header.dimmed = dimmed;
        header.count_badge = Some(count);
        header.fold = Some(SpineFold {
            family: band.id.clone(),
            kind: SpineFoldKind::Stage,
            folded: !band_open,
            members: count,
        });
        let header_at = ctx.rows.len();
        ctx.rows.push(header);

        if !band_open {
            return;
        }

        let mut node_to_group: BTreeMap<&AssetId, usize> = BTreeMap::new();
        let mut group_step_set: BTreeSet<&StepId> = BTreeSet::new();
        for (g_idx, group) in band.groups.iter().enumerate() {
            for nid in &group.node_ids {
                node_to_group.insert(nid, g_idx);
            }
            for sid in &group.step_ids {
                group_step_set.insert(sid);
            }
        }

        let visible_band_nodes: Vec<AssetId> = band
            .node_ids
            .iter()
            .filter(|nid| !ctx.open_drawer_hidden.contains(*nid))
            .cloned()
            .collect();

        // Count visible non-source outputs per producing step within this band
        // so multi-output steps (>= 2 assets, e.g. `load.sql`) render as parent
        // step + child assets, while 1:1 pairs merge into one row.
        let step_outputs =
            visible_outputs_by_step(ctx.folded, &self.graph_full, &visible_band_nodes);

        let mut emitted_groups: BTreeSet<usize> = BTreeSet::new();

        for node_id in &visible_band_nodes {
            if ctx.emitted_nodes.contains(node_id) {
                continue;
            }
            if let Some(&g_idx) = node_to_group.get(node_id) {
                if emitted_groups.insert(g_idx) {
                    let group = &band.groups[g_idx];
                    self.emit_group_band(band, group, &step_outputs, ctx);
                }
                continue;
            }
            self.emit_node_unit(node_id, &band.stage, 1, &step_outputs, ctx);
        }

        // Nodeless non-drawer steps belonging directly to this stage band
        // (for example SQL checks, measures, or write-nothing operators not
        // folded into a publish-gates drawer).
        for step_id in &band.step_ids {
            if ctx.emitted_steps.contains(step_id)
                || group_step_set.contains(step_id)
                || self
                    .folded
                    .classification
                    .step_to_drawer_anchor
                    .contains_key(step_id)
                || self.graph_full.nodes.contains_key(step_id)
                || !self.graph_full.seams.contains_key(step_id)
            {
                continue;
            }
            ctx.emitted_steps.insert(step_id.clone());
            let row = self.build_standalone_step_row(step_id, &band.stage, 1, ctx);
            ctx.rows.push(row);
        }

        if attach_model {
            if let Some(model_joins) = &self.model_joins {
                let mut model_row = model_step_row(model_joins.joins.len());
                model_row.dimmed = ctx.matches.active && !self.model_matches_filter();
                ctx.rows.push(model_row);
            }
        }
        self.dim_open_header(header_at, ctx);
    }

    fn emit_group_band(
        &self,
        band: &StageBand,
        group: &GroupBand,
        step_outputs: &BTreeMap<StepId, Vec<AssetId>>,
        ctx: &mut SpineEmitCtx<'_>,
    ) {
        let group_open = ctx.fold_state.open_groups.contains(&group.id);
        let group_state = self.rolled_up_state(&group.step_ids, &group.node_ids);
        let group_badge = self.rolled_up_badge(&group.step_ids, &group.node_ids);
        let kinds = self.rollup_band_kinds(&group.node_ids, &group.step_ids);
        let count = group.step_ids.len().max(group.node_ids.len());

        let hidden_matches = if group_open {
            0
        } else {
            ctx.matches
                .hidden_match_counts
                .get(&group.id)
                .copied()
                .unwrap_or(0)
        };
        // An open header is set below, from the rows under it.
        let dimmed = ctx.matches.active
            && !ctx.matches.visible_matches.contains(&group.id)
            && hidden_matches == 0;

        let mut header = SpineRow::plain(PlainSpineRow {
            label: group.name.clone(),
            kind: "group".to_string(),
            depth: 1,
            marker: SpineMarker::None,
            role: SpineRole::GroupHeader,
            selected: self.selected() == Some(&group.id),
            id: Some(group.id.clone()),
            struck: false,
        });
        header.stage = Some(band.stage.clone());
        header.state = Some(group_state);
        header.kind_badge = kinds.first().map(|k| k.label().to_string());
        header.badge_text = (!group_open).then_some(group_badge).flatten();
        header.hidden_matches = hidden_matches;
        header.dimmed = dimmed;
        header.count_badge = Some(count);
        header.fold = Some(SpineFold {
            family: group.id.clone(),
            kind: SpineFoldKind::Group,
            folded: !group_open,
            members: count,
        });
        let header_at = ctx.rows.len();
        ctx.rows.push(header);

        if !group_open {
            for nid in &group.node_ids {
                ctx.emitted_nodes.insert(nid.clone());
            }
            for sid in &group.step_ids {
                ctx.emitted_steps.insert(sid.clone());
            }
            return;
        }

        for nid in &group.node_ids {
            if ctx.open_drawer_hidden.contains(nid) || ctx.emitted_nodes.contains(nid) {
                continue;
            }
            self.emit_node_unit(nid, &band.stage, ctx.grouped_depth, step_outputs, ctx);
        }

        for step_id in &group.step_ids {
            if ctx.emitted_steps.contains(step_id)
                || self
                    .folded
                    .classification
                    .step_to_drawer_anchor
                    .contains_key(step_id)
                || self.graph_full.nodes.contains_key(step_id)
                || !self.graph_full.seams.contains_key(step_id)
            {
                continue;
            }
            ctx.emitted_steps.insert(step_id.clone());
            let row = self.build_standalone_step_row(step_id, &band.stage, ctx.grouped_depth, ctx);
            ctx.rows.push(row);
        }
        self.dim_open_header(header_at, ctx);
    }

    /// Dim the open stage or group header at `header_at` when the filter leaves
    /// no lit row under it.
    fn dim_open_header(&self, header_at: usize, ctx: &mut SpineEmitCtx<'_>) {
        let all_dimmed = ctx.rows[header_at + 1..].iter().all(|row| row.dimmed);
        ctx.rows[header_at].dimmed = ctx.matches.active && all_dimmed;
    }

    fn emit_node_unit(
        &self,
        node_id: &AssetId,
        stage: &ResolvedStage,
        base_depth: u8,
        step_outputs: &BTreeMap<StepId, Vec<AssetId>>,
        ctx: &mut SpineEmitCtx<'_>,
    ) {
        let Some(node) = ctx
            .folded
            .graph
            .nodes
            .get(node_id)
            .or_else(|| self.graph_full.nodes.get(node_id))
        else {
            return;
        };

        // `step` means "produced by" except on a `Source` node (where it names
        // the step that fetches from that host).
        let producer = node
            .step
            .as_ref()
            .filter(|_| node.kind != AssetKind::Source);

        // Hide an unrun/empty companion failed-rows table when it is not folded
        // inside a plumbing drawer (single-file drop cleanliness).
        if let Some(step) = producer {
            let status = self
                .statuses
                .get(step)
                .copied()
                .unwrap_or(SeamStatus::NotRun);
            let known_empty = match self.assets.get(node_id) {
                None => true,
                Some(meta) => meta.row_count == Some(0),
            };
            if crate::own_files::is_failed_rows(step, &node.label)
                && !matches!(status, SeamStatus::Failed | SeamStatus::Running)
                && known_empty
            {
                ctx.emitted_nodes.insert(node_id.clone());
                ctx.emitted_steps.insert(step.clone());
                return;
            }
        }

        // Multi-output step (`>= 2` non-plumbing produced assets): render as a
        // parent `SpineRole::Step` row followed by child `Asset` rows sharing
        // the section's gutter origin.
        if let Some(step) = producer {
            if let Some(outputs) = step_outputs.get(step) {
                if outputs.len() >= 2 && !ctx.emitted_steps.contains(step) {
                    ctx.emitted_steps.insert(step.clone());
                    let mut parent = self.build_standalone_step_row(step, stage, base_depth, ctx);
                    let any_child_match = outputs
                        .iter()
                        .any(|oid| ctx.matches.visible_matches.contains(oid));
                    // The step's own warning may be about a table another
                    // step makes, which no child row here shows.
                    parent.dimmed &= !any_child_match;
                    ctx.rows.push(parent);

                    for child_id in outputs {
                        if !ctx.emitted_nodes.insert(child_id.clone()) {
                            continue;
                        }
                        if let Some(child_row) =
                            self.build_asset_row(child_id, stage, base_depth + 1, None, ctx)
                        {
                            ctx.rows.push(child_row);
                            self.emit_drawer_if_any(child_id, stage, base_depth + 2, ctx);
                        }
                    }
                    return;
                }
            }
        }

        // Single-output 1:1 `(Step, Asset)` merge or unproduced asset/family tile.
        ctx.emitted_nodes.insert(node_id.clone());
        if node.kind == AssetKind::Family {
            for member in &node.tile_steps {
                ctx.emitted_steps.insert(member.clone());
            }
        }
        let merged_step = producer.filter(|step| {
            ctx.emitted_steps.insert((*step).clone());
            true
        });
        if let Some(asset_row) = self.build_asset_row(node_id, stage, base_depth, merged_step, ctx)
        {
            ctx.rows.push(asset_row);
            self.emit_drawer_if_any(node_id, stage, base_depth + 1, ctx);
        }
    }

    fn emit_drawer_if_any(
        &self,
        anchor: &AssetId,
        stage: &ResolvedStage,
        depth: u8,
        ctx: &mut SpineEmitCtx<'_>,
    ) {
        let Some(drawer) = ctx.folded.classification.drawers.get(anchor) else {
            return;
        };
        let drawer_open = ctx.fold_state.open_drawers.contains(anchor);
        let drawer_state = self.rolled_up_state(&drawer.steps, &drawer.hidden_nodes);
        let drawer_badge = self.rolled_up_badge(&drawer.steps, &drawer.hidden_nodes);
        let kinds_str = format_kinds_summary(&drawer.kinds, 3);
        let hidden_matches = if drawer_open {
            0
        } else {
            ctx.matches
                .hidden_match_counts
                .get(anchor)
                .copied()
                .unwrap_or(0)
        };
        let dimmed = if ctx.matches.active {
            if drawer_open {
                !self.drawer_has_match(drawer, ctx)
            } else {
                !ctx.matches.visible_matches.contains(anchor) && hidden_matches == 0
            }
        } else {
            false
        };

        let mut drawer_row = SpineRow::plain(PlainSpineRow {
            label: drawer.label.clone(),
            kind: "drawer".to_string(),
            depth,
            marker: SpineMarker::None,
            role: SpineRole::PlumbingDrawer,
            selected: false,
            id: Some(anchor.clone()),
            struck: false,
        });
        drawer_row.stage = Some(stage.clone());
        drawer_row.state = Some(drawer_state);
        drawer_row.kind_badge = kinds_str;
        drawer_row.badge_text = drawer_badge;
        // Open, each step says its own on its row
        // (`a_closed_drawer_says_what_the_steps_in_it_lost`).
        drawer_row.lost = (!drawer_open)
            .then(|| self.losses_together(&drawer.steps))
            .flatten();
        drawer_row.hidden_matches = hidden_matches;
        drawer_row.dimmed = dimmed;
        drawer_row.fold = Some(SpineFold {
            family: anchor.clone(),
            kind: SpineFoldKind::Drawer,
            folded: !drawer_open,
            members: drawer.steps.len(),
        });
        // Populate `quarantine_step` whether the drawer is open or collapsed so
        // Thin width keeps its quarantine diamond clickable after expanding a
        // drawer in List width (`thin_spine_keeps_quarantine_diamond_when_drawer_is_open`).
        for nid in &drawer.hidden_nodes {
            let Some(node) = self.graph_full.nodes.get(nid) else {
                continue;
            };
            if !node.label.ends_with("__failed") {
                continue;
            }
            let Some(rows_n) = self
                .assets
                .get(nid)
                .and_then(|m| m.row_count)
                .filter(|&n| n > 0)
            else {
                continue;
            };
            if let Some(q_step) = &node.step {
                let status = self
                    .statuses
                    .get(q_step)
                    .copied()
                    .unwrap_or(SeamStatus::NotRun);
                let q_state = self.step_spine_state(q_step, status, self.typed.get(q_step));
                drawer_row.quarantine_step = Some((
                    q_step.clone(),
                    nid.clone(),
                    node.label.clone(),
                    rows_n,
                    q_state,
                ));
                break;
            }
        }
        ctx.rows.push(drawer_row);

        if !drawer_open {
            return;
        }

        let mut revealed_hidden: BTreeSet<AssetId> = BTreeSet::new();
        for step_id in &drawer.steps {
            let matching_tables: Vec<AssetId> = if ctx.reveal_targets.is_empty() {
                Vec::new()
            } else {
                drawer
                    .hidden_nodes
                    .iter()
                    .filter(|nid| {
                        self.graph_full.nodes.get(*nid).is_some_and(|node| {
                            node.kind.is_tabular()
                                && node.step.as_deref() == Some(step_id.as_str())
                                && ctx
                                    .reveal_targets
                                    .iter()
                                    .any(|target| node.label.eq_ignore_ascii_case(target))
                        })
                    })
                    .cloned()
                    .collect()
            };
            if matching_tables.len() == 1 {
                let nid = &matching_tables[0];
                revealed_hidden.insert(nid.clone());
                ctx.emitted_nodes.insert(nid.clone());
                ctx.emitted_steps.insert(step_id.clone());
                if let Some(asset_row) =
                    self.build_asset_row(nid, stage, depth + 1, Some(step_id), ctx)
                {
                    ctx.rows.push(asset_row);
                    continue;
                }
            }
            let mut step_row =
                self.build_drawer_step_row(step_id, drawer, stage, depth + 1, ctx.timings);
            if ctx.matches.active {
                let matched = self.step_matches_filter(step_id, ctx);
                step_row.dimmed = !matched;
            }
            ctx.rows.push(step_row);
            for nid in &matching_tables {
                revealed_hidden.insert(nid.clone());
                ctx.emitted_nodes.insert(nid.clone());
                if let Some(asset_row) = self.build_asset_row(nid, stage, depth + 2, None, ctx) {
                    ctx.rows.push(asset_row);
                }
            }
        }
        if !ctx.reveal_targets.is_empty() {
            for nid in &drawer.hidden_nodes {
                if revealed_hidden.contains(nid) {
                    continue;
                }
                let is_target = self.graph_full.nodes.get(nid).is_some_and(|node| {
                    node.kind.is_tabular()
                        && ctx
                            .reveal_targets
                            .iter()
                            .any(|target| node.label.eq_ignore_ascii_case(target))
                });
                if is_target {
                    ctx.emitted_nodes.insert(nid.clone());
                    if let Some(asset_row) = self.build_asset_row(nid, stage, depth + 1, None, ctx)
                    {
                        ctx.rows.push(asset_row);
                    }
                }
            }
        }
    }

    fn build_drawer_step_row(
        &self,
        step_id: &StepId,
        drawer: &PlumbingDrawer,
        stage: &ResolvedStage,
        depth: u8,
        timings: &BTreeMap<String, Timing>,
    ) -> SpineRow {
        let status = self
            .statuses
            .get(step_id)
            .copied()
            .unwrap_or(SeamStatus::NotRun);
        let typed = self.typed.get(step_id);
        let struck = self.removing.contains(step_id);
        let mut row = self.make_step_row(&self.graph_full, timings, step_id, status, typed, struck);
        row.role = SpineRole::DrawerStep;
        row.depth = depth;
        // Always show the step's actual name inside an expanded plumbing drawer.
        row.shown = None;
        row.stage = Some(stage.clone());
        row.kind_badge = self
            .folded
            .classification
            .step_kinds
            .get(step_id)
            .and_then(|ks| ks.first())
            .map(|k| k.label().to_string());

        // Surface quarantine count when this drawer step produces a `__failed`
        // table holding quarantined rows, and attach `quarantine_step` so
        // fold-independent Thin width renders the quarantine diamond mark.
        let mut quarantine_rows = 0u64;
        let mut quarantine_asset: Option<(AssetId, String)> = None;
        for nid in &drawer.hidden_nodes {
            let Some(node) = self.graph_full.nodes.get(nid) else {
                continue;
            };
            if node.step.as_deref() == Some(step_id.as_str()) && node.label.ends_with("__failed") {
                if let Some(n) = self.assets.get(nid).and_then(|m| m.row_count) {
                    quarantine_rows = quarantine_rows.saturating_add(n);
                    if n > 0 && quarantine_asset.is_none() {
                        quarantine_asset = Some((nid.clone(), node.label.clone()));
                    }
                }
            }
        }
        if quarantine_rows > 0 {
            if let Some((q_nid, q_label)) = quarantine_asset {
                let q_state = row.state.unwrap_or(SpineState::NotRun);
                row.quarantine_step =
                    Some((step_id.clone(), q_nid, q_label, quarantine_rows, q_state));
            }
            row.row_count = Some(quarantine_rows);
            row.output = Some(rows_output(quarantine_rows));
            row.badge_text = Some(crate::step_loss::values_not_converted(quarantine_rows));
        } else {
            row.badge_text = self.rolled_up_badge(std::slice::from_ref(step_id), &[]);
        }
        row
    }

    fn build_standalone_step_row(
        &self,
        step_id: &StepId,
        stage: &ResolvedStage,
        depth: u8,
        ctx: &SpineEmitCtx<'_>,
    ) -> SpineRow {
        let status = self
            .statuses
            .get(step_id)
            .copied()
            .unwrap_or(SeamStatus::NotRun);
        let typed = self.typed.get(step_id);
        let struck = self.removing.contains(step_id);
        let mut row = self.make_step_row(
            &self.graph_full,
            ctx.timings,
            step_id,
            status,
            typed,
            struck,
        );
        row.depth = depth;
        row.stage = Some(stage.clone());
        row.kind_badge = self
            .folded
            .classification
            .step_kinds
            .get(step_id)
            .and_then(|ks| ks.first())
            .map(|k| k.label().to_string());
        row.badge_text = self.rolled_up_badge(std::slice::from_ref(step_id), &[]);
        if ctx.matches.active {
            row.dimmed = !self.step_matches_filter(step_id, ctx);
        }
        row
    }

    fn build_asset_row(
        &self,
        node_id: &AssetId,
        stage: &ResolvedStage,
        depth: u8,
        merged_step: Option<&StepId>,
        ctx: &SpineEmitCtx<'_>,
    ) -> Option<SpineRow> {
        let node = ctx
            .folded
            .graph
            .nodes
            .get(node_id)
            .or_else(|| self.graph_full.nodes.get(node_id))?;

        let producer = node
            .step
            .as_ref()
            .filter(|_| node.kind != AssetKind::Source);
        let typed = producer.and_then(|s| self.typed.get(s));
        let struck = producer.is_some_and(|s| self.removing.contains(s));

        let exists = match node.kind {
            AssetKind::Family | AssetKind::StageTile | AssetKind::GroupTile => false,
            AssetKind::Source => true,
            AssetKind::Report => node.issue.is_none(),
            _ => {
                producer.is_none()
                    || self
                        .assets
                        .get(node_id)
                        .is_some_and(|meta| meta.materialized || meta.in_place)
                    || producer.is_some_and(|step| {
                        self.step_produced_output_exists(step) && self.is_sink_step(step)
                    })
            }
        };
        let (kind, marker) = match typed {
            Some(Some(rows)) => (
                format!(
                    "{} \u{b7} {} rows",
                    kind_label(node.kind),
                    crate::column_header::thousands(*rows)
                ),
                SpineMarker::Unrecorded,
            ),
            Some(None) => (kind_label(node.kind).to_string(), SpineMarker::Unrecorded),
            None if exists => (kind_label(node.kind).to_string(), SpineMarker::Filled),
            None => (kind_label(node.kind).to_string(), SpineMarker::Hollow),
        };

        let in_drawer = merged_step.is_some_and(|s| {
            ctx.folded
                .classification
                .step_to_drawer_anchor
                .contains_key(s)
        });
        let selected = self.selected() == Some(node_id)
            || (!in_drawer && merged_step.is_some_and(|s| self.picked_step() == Some(s)));

        let mut row = SpineRow::plain(PlainSpineRow {
            label: node.label.clone(),
            kind,
            depth,
            marker,
            role: SpineRole::Asset,
            selected,
            id: Some(node_id.clone()),
            struck,
        });
        row.stage = Some(stage.clone());
        if node.kind == AssetKind::File {
            row.shown = file_row_shown(&node.label, &self.written_paths, &self.home);
        }

        // Primary kind badge: keep file and plain table rows uncluttered before
        // a run so long filenames (which already carry their extension) and
        // table names read in full at the 248 pt default rail width.
        let primary_kind = ctx
            .folded
            .classification
            .node_kinds
            .get(node_id)
            .and_then(|ks| ks.first())
            .or_else(|| node.kinds.first())
            .or_else(|| {
                merged_step
                    .and_then(|s| ctx.folded.classification.step_kinds.get(s))
                    .and_then(|ks| ks.first())
            })
            .copied()
            .filter(|badge| match node.kind {
                AssetKind::File => false,
                AssetKind::Table | AssetKind::Internal => !matches!(
                    badge,
                    KindBadge::Csv
                        | KindBadge::Parquet
                        | KindBadge::Json
                        | KindBadge::Excel
                        | KindBadge::Sql
                        | KindBadge::DuckDb
                ),
                _ => true,
            })
            .map(|k| k.label().to_string());
        row.kind_badge = primary_kind;

        // Attach merged 1:1 step metadata (state, timing, marks).
        if let Some(step) = merged_step {
            row.step = Some(step.clone());
            let status = self
                .statuses
                .get(step)
                .copied()
                .unwrap_or(SeamStatus::NotRun);
            let mut step_state = self.step_spine_state(step, status, typed);
            if step_state == SpineState::NotRun && exists && typed.is_none() {
                step_state = SpineState::Ok;
            }
            row.state = Some(step_state);
            row.timing = ctx.timings.get(step).cloned();
        }

        if node.kind == AssetKind::Report {
            row.output = Some(kind_label(AssetKind::Report).to_string());
        } else {
            let rows_measured = match typed {
                Some(typed_rows) => *typed_rows,
                None => self.assets.get(node_id).and_then(|meta| meta.row_count),
            };
            row.row_count = rows_measured;
            // The row of a step no file records, merged with its table's, says
            // so in place of its count: its mark alone reads as any step not
            // run. The count stays in `row_count` and the row's kind.
            row.output = if typed.is_some() && (merged_step.is_some() || rows_measured.is_none()) {
                Some(NOT_RECORDED.to_string())
            } else {
                row.lost = producer.and_then(|step| self.loss_words(step));
                rows_measured.map(|rows| with_loss(rows, row.lost.as_deref()))
            };
        }

        let warnings = if node.kind == AssetKind::Family {
            BTreeSet::new()
        } else {
            self.asset_warnings(node_id, node)
        };
        row.marks.extend(
            warnings
                .iter()
                .filter(|w| !w.words.is_empty())
                .map(|w| w.words.clone()),
        );

        if node.kind == AssetKind::Family {
            let count = node.family_count.unwrap_or(0);
            row.fold = Some(SpineFold {
                family: node_id.clone(),
                kind: SpineFoldKind::Family,
                folded: true,
                members: count,
            });
            row.count_badge = Some(count);
            row.state = Some(self.rolled_up_state(&node.tile_steps, &[]));
            row.badge_text = self.rolled_up_badge(&node.tile_steps, &[]);
            row.hidden_matches = ctx
                .matches
                .hidden_match_counts
                .get(node_id)
                .copied()
                .unwrap_or(0);
        }

        // Trailing amber quarantine / warning badge on the row (preserve a
        // collapsed Family tile's rolled-up badge set above).
        if row.badge_text.is_none() {
            let failed = row
                .row_count
                .filter(|_| node.label.ends_with("__failed"))
                .unwrap_or(0);
            row.badge_text = warning_badge(failed, &warnings);
        }

        if ctx.matches.active {
            row.dimmed = !ctx.matches.visible_matches.contains(node_id)
                && !ctx.matches.matched_full_nodes.contains(node_id)
                && row.hidden_matches == 0;
        }

        Some(row)
    }

    fn step_spine_state(
        &self,
        step: &StepId,
        status: SeamStatus,
        typed: Option<&Option<u64>>,
    ) -> SpineState {
        let recorded = self.steps.get(step).map_or(RunState::NeverRun, |s| {
            run_state_recorded(Some(s.state), s.skip_reason_kind())
        });
        let effective = self.edits.apply(step, recorded);
        if typed.is_some() {
            SpineState::NotRun
        } else {
            crate::spine::spine_state(status, effective)
        }
    }

    fn rolled_up_state(&self, step_ids: &[StepId], node_ids: &[AssetId]) -> SpineState {
        let mut step_set: BTreeSet<&str> = BTreeSet::new();
        for s in step_ids {
            step_set.insert(s.as_str());
        }
        for nid in node_ids {
            if let Some(drawer) = self.folded.classification.drawers.get(nid) {
                for s in &drawer.steps {
                    step_set.insert(s.as_str());
                }
            }
            if let Some(node) = self.graph_full.nodes.get(nid) {
                if node.kind != AssetKind::Source {
                    if let Some(s) = &node.step {
                        step_set.insert(s.as_str());
                    }
                }
            }
        }
        let mut states = Vec::new();
        for s in step_set {
            let step_id = s.to_string();
            let status = self
                .statuses
                .get(&step_id)
                .copied()
                .unwrap_or(SeamStatus::NotRun);
            let typed = self.typed.get(&step_id);
            states.push(self.step_spine_state(&step_id, status, typed));
        }
        if let Some(state) = rollup_states(states) {
            return state;
        }
        // Pure input/source band with no steps: filled if all nodes exist.
        let all_exist = !node_ids.is_empty()
            && node_ids.iter().all(|nid| {
                self.graph_full.nodes.get(nid).is_some_and(|n| {
                    matches!(n.kind, AssetKind::Source | AssetKind::File)
                        || (n.kind == AssetKind::Report && n.issue.is_none())
                        || self
                            .assets
                            .get(nid)
                            .is_some_and(|m| m.materialized || m.in_place)
                })
            });
        if all_exist {
            SpineState::Ok
        } else {
            SpineState::NotRun
        }
    }

    /// Row counts keyed by visible asset id for Graph card metadata rows.
    pub(crate) fn graph_row_counts(&self) -> BTreeMap<AssetId, u64> {
        let mut counts = BTreeMap::new();
        for (id, node) in &self.folded.graph.nodes {
            if matches!(
                node.kind,
                AssetKind::StageTile | AssetKind::GroupTile | AssetKind::Family | AssetKind::Report
            ) {
                continue;
            }
            let typed_rows = node
                .step
                .as_ref()
                .and_then(|step| self.typed.get(step))
                .and_then(|rows| *rows);
            let rows = typed_rows.or_else(|| self.assets.get(id).and_then(|meta| meta.row_count));
            if let Some(n) = rows {
                counts.insert(id.clone(), n);
            }
        }
        counts
    }

    /// Trailing amber warning or quarantine badges keyed by visible asset id
    /// for open Graph cards and folded tiles.
    pub(crate) fn graph_warning_badges(&self) -> BTreeMap<AssetId, String> {
        let mut badges = BTreeMap::new();
        let failed_step_label = |count: usize| -> Option<String> {
            match count {
                0 => None,
                1 => Some("1 step failed".to_string()),
                n => Some(format!("{n} steps failed")),
            }
        };
        let count_failed_steps = |steps: &BTreeSet<&str>| -> usize {
            steps
                .iter()
                .filter(|s| self.statuses.get(**s) == Some(&SeamStatus::Failed))
                .count()
        };

        for (id, node) in &self.folded.graph.nodes {
            let badge = match node.kind {
                AssetKind::StageTile => self
                    .folded
                    .bands
                    .iter()
                    .find(|band| band.id == *id)
                    .and_then(|band| {
                        let mut failed_candidates: BTreeSet<&str> =
                            band.step_ids.iter().map(String::as_str).collect();
                        for nid in &band.node_ids {
                            if let Some(drawer) = self.folded.classification.drawers.get(nid) {
                                failed_candidates.extend(drawer.steps.iter().map(String::as_str));
                            }
                        }
                        failed_step_label(count_failed_steps(&failed_candidates))
                            .or_else(|| self.rolled_up_badge(&band.step_ids, &band.node_ids))
                    }),
                AssetKind::GroupTile => self
                    .folded
                    .bands
                    .iter()
                    .flat_map(|band| band.groups.iter())
                    .find(|group| group.id == *id)
                    .and_then(|group| {
                        let mut failed_candidates: BTreeSet<&str> =
                            group.step_ids.iter().map(String::as_str).collect();
                        for nid in &group.node_ids {
                            if let Some(drawer) = self.folded.classification.drawers.get(nid) {
                                failed_candidates.extend(drawer.steps.iter().map(String::as_str));
                            }
                        }
                        failed_step_label(count_failed_steps(&failed_candidates))
                            .or_else(|| self.rolled_up_badge(&group.step_ids, &group.node_ids))
                    }),
                AssetKind::Family => {
                    let failed_candidates: BTreeSet<&str> =
                        node.tile_steps.iter().map(String::as_str).collect();
                    failed_step_label(count_failed_steps(&failed_candidates))
                        .or_else(|| self.rolled_up_badge(&node.tile_steps, &[]))
                }
                _ => {
                    // On an open card, do not add a redundant failure badge for
                    // the card's own producing step (its own `StepMark::Failed`
                    // already shows it), but DO surface failed steps inside an
                    // attached plumbing drawer that have no visible Graph card
                    // of their own (closed drawer steps and nodeless publish
                    // gates:
                    // `graph_warning_badges_surface_failed_steps_on_folded_tiles_and_nodeless_drawer_gates`).
                    let drawer_failed =
                        self.folded
                            .classification
                            .drawers
                            .get(id)
                            .and_then(|drawer| {
                                let drawer_open = self.fold_state.open_drawers.contains(id);
                                let failed_candidates: BTreeSet<&str> = drawer
                                    .steps
                                    .iter()
                                    .filter(|s| node.step.as_deref() != Some(s.as_str()))
                                    .filter(|s| {
                                        !drawer_open
                                            || !self
                                                .folded
                                                .graph
                                                .nodes
                                                .values()
                                                .any(|n| n.step.as_deref() == Some(s.as_str()))
                                    })
                                    .map(String::as_str)
                                    .collect();
                                failed_step_label(count_failed_steps(&failed_candidates))
                            });
                    drawer_failed.or_else(|| {
                        let mut failed = self.failed_rows(id, node);
                        let mut warnings = self.asset_warnings(id, node);
                        if let Some(drawer) = self.folded.classification.drawers.get(id) {
                            let (hidden_failed, hidden) =
                                self.rolled_up_warnings(&drawer.steps, &drawer.hidden_nodes);
                            failed = failed.saturating_add(hidden_failed);
                            warnings.extend(hidden);
                        }
                        warning_badge(failed, &warnings)
                    })
                }
            };
            if let Some(label) = badge {
                badges.insert(id.clone(), label);
            }
        }
        badges
    }

    /// The warnings `node` carries, one each: the step marks about it, and
    /// whatever its issue says that none of them explains.
    fn node_warnings<'a>(&'a self, id: &'a str, node: &AssetNode) -> BTreeSet<Warning<'a>> {
        let mut rest: Vec<&str> = node.issue.iter().flat_map(|issue| issue.lines()).collect();
        let mut found = BTreeSet::new();
        for (step, marks) in &self.marks {
            for mark in marks.iter().filter(|mark| is_about(mark, step, id, node)) {
                let warning = Warning::of_mark(step, mark);
                if matches!(mark, StepMark::UnreadStatement { .. }) {
                    // The chip's issue is arc's reason, without the mark's words.
                    rest.clear();
                } else {
                    rest.retain(|line| *line != warning.words);
                }
                found.insert(warning);
            }
        }
        let rest = rest.join("\n");
        if !rest.trim().is_empty() {
            found.insert(Warning {
                about: WarningAbout::Node(id),
                words: rest.trim().to_string(),
            });
        }
        found
    }

    /// The warnings on an open asset, for its Graph card and its Spine row
    /// alike: its own, and its step's join warning and flagged check. A mark
    /// about something else the step makes is on that asset instead.
    fn asset_warnings<'a>(&'a self, id: &'a str, node: &'a AssetNode) -> BTreeSet<Warning<'a>> {
        let mut warnings = self.node_warnings(id, node);
        if let Some(step) = node
            .step
            .as_ref()
            .filter(|_| node.kind != AssetKind::Source)
        {
            warnings.extend(self.join_and_check_warnings(step));
        }
        warnings
    }

    fn join_and_check_warnings<'a>(&'a self, step: &'a str) -> Vec<Warning<'a>> {
        let join = self.join_warnings.get(step).map(|words| Warning {
            about: WarningAbout::Step(step),
            words: words.clone(),
        });
        let check = self
            .steps
            .get(step)
            .and_then(|v| v.check.as_ref())
            .filter(|c| CheckOutcome::of(c).flagged())
            .map(|_| Warning {
                about: WarningAbout::Check(step),
                words: String::new(),
            });
        join.into_iter().chain(check).collect()
    }

    /// The rows `node` holds, when it is a `__failed` table.
    fn failed_rows(&self, id: &str, node: &AssetNode) -> u64 {
        self.assets
            .get(id)
            .filter(|_| node.label.ends_with("__failed"))
            .and_then(|meta| meta.row_count)
            .unwrap_or(0)
    }

    /// The failed rows and distinct warnings of these steps and nodes
    /// together, with those of any plumbing drawer on the nodes.
    fn rolled_up_warnings<'a>(
        &'a self,
        step_ids: &'a [StepId],
        node_ids: &'a [AssetId],
    ) -> (u64, BTreeSet<Warning<'a>>) {
        let mut checked_nodes: BTreeSet<&str> = BTreeSet::new();
        let mut checked_steps: BTreeSet<&str> = step_ids.iter().map(String::as_str).collect();
        for nid in node_ids {
            checked_nodes.insert(nid);
            if let Some(drawer) = self.folded.classification.drawers.get(nid) {
                checked_nodes.extend(drawer.hidden_nodes.iter().map(String::as_str));
                checked_steps.extend(drawer.steps.iter().map(String::as_str));
            }
        }
        let mut failed_rows = 0u64;
        let mut warnings = BTreeSet::new();
        for nid in checked_nodes {
            if let Some(node) = self.graph_full.nodes.get(nid) {
                failed_rows = failed_rows.saturating_add(self.failed_rows(nid, node));
                warnings.extend(self.node_warnings(nid, node));
            }
        }
        for step in checked_steps {
            if let Some(marks) = self.marks.get(step) {
                warnings.extend(marks.iter().map(|mark| Warning::of_mark(step, mark)));
            }
            warnings.extend(self.join_and_check_warnings(step));
        }
        (failed_rows, warnings)
    }

    fn rolled_up_badge(&self, step_ids: &[StepId], node_ids: &[AssetId]) -> Option<String> {
        let (failed_rows, warnings) = self.rolled_up_warnings(step_ids, node_ids);
        warning_badge(failed_rows, &warnings)
    }

    fn rollup_band_kinds(&self, node_ids: &[AssetId], step_ids: &[StepId]) -> Vec<KindBadge> {
        let mut kinds: BTreeSet<KindBadge> = BTreeSet::new();
        for nid in node_ids {
            if let Some(ks) = self.folded.classification.node_kinds.get(nid) {
                kinds.extend(ks.iter().copied());
            }
            if let Some(drawer) = self.folded.classification.drawers.get(nid) {
                kinds.extend(drawer.kinds.iter().copied());
            }
        }
        for sid in step_ids {
            if let Some(ks) = self.folded.classification.step_kinds.get(sid) {
                kinds.extend(ks.iter().copied());
            }
        }
        kinds.into_iter().collect()
    }

    fn drawer_has_match(&self, drawer: &PlumbingDrawer, ctx: &SpineEmitCtx<'_>) -> bool {
        ctx.matches.visible_matches.contains(&drawer.anchor)
            || drawer
                .hidden_nodes
                .iter()
                .any(|nid| ctx.matches.matched_full_nodes.contains(nid))
            || drawer
                .steps
                .iter()
                .any(|s| self.step_matches_filter(s, ctx))
    }

    fn step_matches_filter(&self, step_id: &str, ctx: &SpineEmitCtx<'_>) -> bool {
        brightfield_protocol::filter::step_matches_filter(
            &self.graph_full,
            ctx.folded,
            &ctx.filter_signals,
            &self.filter,
            ctx.matches,
            step_id,
        )
    }

    /// The uncollapsed full asset graph of this Protocol.
    #[must_use]
    pub fn full_graph(&self) -> &AssetGraph {
        &self.graph_full
    }

    /// Replace the cached join quality warning marks shown on committed join
    /// Spine rows.
    pub fn set_join_warnings(&mut self, warnings: BTreeMap<StepId, String>) {
        self.join_warnings = warnings;
        self.recompute_filter_matches();
    }

    /// Each step's timing, read from the run record's measurements.
    fn spine_timings(&self) -> BTreeMap<String, Timing> {
        let times: BTreeMap<String, StepTimes> = self
            .steps
            .iter()
            .map(|(name, step)| {
                (
                    name.clone(),
                    StepTimes {
                        start_ms: step.start_ms,
                        duration_ms: step.duration_ms,
                    },
                )
            })
            .collect();
        crate::spine::timings(&times)
    }

    /// Arc's own reading of this Protocol, when opened through
    /// [`super::load_protocol_through_arc`].
    #[must_use]
    pub fn reading(&self) -> Option<&arc::spec::ProtocolReading> {
        self.reading.as_ref()
    }

    fn make_step_row(
        &self,
        graph: &AssetGraph,
        timings: &BTreeMap<String, Timing>,
        step: &StepId,
        status: SeamStatus,
        typed: Option<&Option<u64>>,
        struck: bool,
    ) -> SpineRow {
        let recorded = self.steps.get(step).map_or(RunState::NeverRun, |s| {
            run_state_recorded(Some(s.state), s.skip_reason_kind())
        });
        let effective = self.edits.apply(step, recorded);
        let state = if typed.is_some() {
            SpineState::NotRun
        } else {
            crate::spine::spine_state(status, effective)
        };
        let unreadable = brightfield_protocol::graph::degrades(graph)
            .iter()
            .any(|d| {
                d.class == brightfield_protocol::graph::Degradation::ModelUnreadable
                    && d.step.as_ref() == Some(step)
            });
        let (word, marker) = match typed {
            Some(_) => (NOT_RECORDED, SpineMarker::Unrecorded),
            None if unreadable => (
                brightfield_protocol::graph::Degradation::ModelUnreadable.tag(),
                SpineMarker::Hollow,
            ),
            None if state == SpineState::Stale => (effective.label(), SpineMarker::Hollow),
            None if status == SeamStatus::Ok => (status_word(status), SpineMarker::Filled),
            None => (
                step_status_word(
                    status,
                    self.steps.get(step).and_then(StepView::skip_reason_kind),
                    false,
                ),
                SpineMarker::Hollow,
            ),
        };
        let made = graph
            .nodes
            .values()
            .filter(|n| n.step.as_ref() == Some(step) && n.kind.is_tabular())
            .count();
        let kind_word = match self.steps.get(step).map(|s| s.kind) {
            Some(StepKind::Check) => "check",
            Some(StepKind::Measure) => "measure",
            _ => seam_kind_word(graph, step),
        };
        let mut step_row = SpineRow::plain(PlainSpineRow {
            label: step.clone(),
            kind: format!("{kind_word} \u{b7} {word}"),
            depth: 1,
            marker,
            role: SpineRole::Step,
            selected: self.picked_step().is_some_and(|p| p == step),
            id: None,
            struck,
        });
        step_row.state = Some(state);
        step_row.marks = self
            .marks
            .get(step)
            .map(|marks| marks.iter().map(StepMark::words).collect())
            .unwrap_or_default();
        if let Some(warning) = self.join_warnings.get(step) {
            if !step_row.marks.contains(warning) {
                step_row.marks.push(warning.clone());
            }
        }
        let recorded = self.steps.get(step);
        step_row.output = if typed.is_some() {
            Some(NOT_RECORDED.to_string())
        } else if let Some(check) = recorded.and_then(|s| s.check.as_ref()) {
            Some(brightfield_protocol::checks::outcome_line(check))
        } else if let Some(measure) = recorded
            .filter(|s| s.kind == StepKind::Measure)
            .and_then(|s| s.measure.as_ref())
        {
            Some(counted(measure.values.len(), "measure"))
        } else {
            let rows = self
                .table_made_by(step)
                .and_then(|table| self.node_row_count(table));
            step_row.lost = self.loss_words(step).filter(|_| rows.is_some());
            match (rows, &step_row.lost) {
                (Some(rows), Some(lost)) => Some(with_loss(rows, Some(lost))),
                _ => (state == SpineState::Ok && made > 0).then(|| counted(made, "table")),
            }
        };
        step_row.timing = timings.get(step).cloned();
        step_row
    }

    /// How many distinct steps the Protocol declares — shared by
    /// [`ProtocolModel::spine_caption`] and [`ProtocolModel::graph_counts`].
    #[must_use]
    pub fn step_count(&self) -> usize {
        self.graph_full.seams.len()
    }

    /// How many nodes the folded graph draws — the graph canvas head's other
    /// count.
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.folded.graph.nodes.len()
    }

    /// The graph's title: the path it draws, from what the Protocol reads to
    /// what it is for (`From two files to one dashboard`).
    ///
    /// Counted over the whole graph, so folding a stage never changes it. What
    /// it reads is each source, and each file no step makes. What it is for is
    /// its dashboards; with none, its charts; then its reports; and with none of
    /// those, the tables and files nothing else reads.
    #[must_use]
    pub fn graph_title(&self) -> String {
        let nodes = || self.graph_full.nodes.values();
        let is_input = |n: &&AssetNode| {
            n.kind == AssetKind::Source || (n.kind == AssetKind::File && n.step.is_none())
        };
        let inputs: Vec<AssetKind> = nodes().filter(is_input).map(|n| n.kind).collect();
        let reads = if inputs.iter().all(|k| *k == AssetKind::File) {
            "file"
        } else {
            "source"
        };
        let of = |kind| nodes().filter(|n| n.kind == kind).count();
        let made = [
            (AssetKind::Dashboard, "dashboard"),
            (AssetKind::Chart, "chart"),
            (AssetKind::Report, "report"),
        ]
        .into_iter()
        .map(|(kind, noun)| (of(kind), noun))
        .find(|(n, _)| *n > 0)
        .unwrap_or_else(|| {
            let read_on: BTreeSet<&AssetId> =
                self.graph_full.edges.iter().map(|e| &e.from).collect();
            let ends: Vec<AssetKind> = nodes()
                .filter(|n| !is_input(n) && !read_on.contains(&n.id))
                .map(|n| n.kind)
                .collect();
            let noun = if ends.iter().all(|k| *k == AssetKind::Table) {
                "table"
            } else {
                "result"
            };
            (ends.len(), noun)
        });
        let from = (!inputs.is_empty()).then(|| said_count(inputs.len(), reads));
        let to = (made.0 > 0).then(|| said_count(made.0, made.1));
        match (from, to) {
            (Some(from), Some(to)) => format!("From {from} to {to}"),
            (Some(only), None) | (None, Some(only)) => {
                let mut letters = only.chars();
                letters.next().map_or_else(String::new, |first| {
                    first.to_uppercase().chain(letters).collect()
                })
            }
            (None, None) => "Protocol".to_string(),
        }
    }

    /// The graph's own counts, beside its title: its steps, then its charts,
    /// dashboards and reports, or its tables where it has none of those.
    #[must_use]
    pub fn graph_counts(&self) -> String {
        let of = |kind| {
            let nodes = self.graph_full.nodes.values();
            nodes.filter(|n| n.kind == kind).count()
        };
        let mut said = vec![counted(self.step_count(), "step")];
        for (kind, noun) in [
            (AssetKind::Chart, "chart"),
            (AssetKind::Dashboard, "dashboard"),
            (AssetKind::Report, "report"),
        ] {
            if of(kind) > 0 {
                said.push(counted(of(kind), noun));
            }
        }
        if said.len() == 1 {
            said.push(counted(of(AssetKind::Table), "table"));
        }
        said.join(", ")
    }

    /// The spine's caption: how many **steps** the Protocol declares.
    #[must_use]
    pub fn spine_caption(&self) -> String {
        caption(&["SPINE", &counted(self.step_count(), "step")])
    }
}

#[cfg(test)]
mod file_row_label_tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use brightfield_protocol::layout::Flow;

    use super::super::load::load_protocol_str;
    use super::super::ProtocolModel;
    use super::{file_row_shown, SpineRole};

    #[test]
    fn file_rows_drop_leading_dot_slash_for_display_only() {
        let yaml = "\
name: files
engine: duckdb
steps:
  - name: load_local
    sql: models/load_local.sql
    depends_on: [./california_housing_sample.csv]
    produces: [local_tbl]
  - name: load_nested
    sql: models/load_nested.sql
    depends_on: [./data/sales.csv]
    produces: [nested_tbl]
  - name: load_parent
    sql: models/load_parent.sql
    depends_on: [../outside.csv]
    produces: [parent_tbl]
  - name: load_rel
    sql: models/load_rel.sql
    depends_on: [raw/items.csv]
    produces: [rel_tbl]
";
        let models = [
            (
                "models/load_local.sql",
                "CREATE TABLE local_tbl AS SELECT 1;",
            ),
            (
                "models/load_nested.sql",
                "CREATE TABLE nested_tbl AS SELECT 1;",
            ),
            (
                "models/load_parent.sql",
                "CREATE TABLE parent_tbl AS SELECT 1;",
            ),
            ("models/load_rel.sql", "CREATE TABLE rel_tbl AS SELECT 1;"),
        ];
        let inputs = load_protocol_str(yaml, &models).expect("parse manifest");
        let model = ProtocolModel::new(inputs, Flow::Vertical);
        let spine = model.spine();
        let by_label = |label: &str| {
            spine
                .iter()
                .find(|r| r.role == SpineRole::Asset && r.label == label)
                .unwrap_or_else(|| panic!("no asset row for {label:?}: {spine:?}"))
        };

        assert_eq!(
            by_label("./california_housing_sample.csv").shown(),
            "california_housing_sample.csv"
        );
        assert_eq!(by_label("./data/sales.csv").shown(), "data/sales.csv");
        assert_eq!(by_label("../outside.csv").shown(), "../outside.csv");
        assert_eq!(by_label("raw/items.csv").shown(), "raw/items.csv");
        let shown = |label: &str| file_row_shown(label, &BTreeMap::new(), Path::new("/Users/ana"));
        assert_eq!(shown("./"), None);
        assert_eq!(shown("././a.csv").as_deref(), Some("a.csv"));
    }

    #[test]
    fn a_file_row_reads_from_home_and_out_of_a_sandbox_container() {
        let home = Path::new("/Users/ana");
        let container =
            "/Users/ana/Library/Containers/online.meridian.brightfield/Data/Downloads/Runways.csv";
        let written = BTreeMap::from([(container.to_lowercase(), PathBuf::from(container))]);
        let shown = |label: &str| file_row_shown(label, &written, home);
        assert_eq!(
            shown(&container.to_lowercase()).as_deref(),
            Some("~/Downloads/Runways.csv"),
            "as the Protocol's sources spell it"
        );
        assert_eq!(
            shown("/users/ana/data/x.csv").as_deref(),
            Some("~/data/x.csv")
        );
        assert_eq!(shown("/volumes/disk/x.csv"), None, "outside home, as it is");
        assert_eq!(
            shown("/users/anabel/x.csv"),
            None,
            "a longer name is not home"
        );
        assert_eq!(
            shown("/users/ana/library/containers/other/data/tmp/x.csv").as_deref(),
            Some("~/library/containers/other/data/tmp/x.csv"),
            "a container's own folder is no link"
        );
    }

    #[test]
    fn with_pending_step_inserts_beneath_parent_table_and_carries_lane() {
        use super::{with_pending_step, PlainSpineRow, Spine, SpineMarker, SpineRow};
        use crate::spine::{PendingSpineStep, PendingStepKind};

        let mut table_a = SpineRow::plain(PlainSpineRow {
            label: "orders".to_string(),
            kind: "table".to_string(),
            depth: 1,
            marker: SpineMarker::Filled,
            role: SpineRole::Asset,
            selected: false,
            id: Some("asset.orders".to_string()),
            struck: false,
        });
        table_a.lanes.node = Some(0);
        let mut table_b = SpineRow::plain(PlainSpineRow {
            label: "customers".to_string(),
            kind: "table".to_string(),
            depth: 1,
            marker: SpineMarker::Filled,
            role: SpineRole::Asset,
            selected: false,
            id: Some("asset.customers".to_string()),
            struck: false,
        });
        table_b.lanes.from_above = vec![0];
        let spine = Spine {
            rows: vec![table_a, table_b],
            plain: false,
        };
        let pending = PendingSpineStep {
            kind: PendingStepKind::Filter,
            summary: "filter total > 0".to_string(),
            parent_table: "orders".to_string(),
        };
        let next = with_pending_step(spine, &pending);
        assert_eq!(next.rows.len(), 3);
        assert_eq!(next.rows[0].label, "orders");
        assert_eq!(next.rows[1].role, SpineRole::Pending);
        assert_eq!(next.rows[1].lanes.through, vec![0]);
        assert_eq!(next.rows[2].label, "customers");
    }

    #[test]
    fn nodeless_gate_and_check_filter_dimming_stays_in_sync_with_protocol_filter() {
        use brightfield_protocol::contract_graph::SeamStatus;
        use brightfield_protocol::filter::{FilterState, LineageDirection};
        use brightfield_protocol::layout::Flow;
        use brightfield_protocol::stage::KindBadge;

        let yaml = r#"
name: spine_nodeless_filter
steps:
  - name: load_orders
    sql: models/load_orders.sql
  - name: load_other
    sql: models/load_other.sql
  - name: check_amount
    check: checks/check_amount.sql
    risk: negative amounts fail review
    depends_on: [load_orders]
  - name: export_orders
    op: parquet_export@1
    depends_on: [load_orders]
    with:
      input: orders
      dest: build/orders.parquet
  - name: validate_orders
    op: finetype_validate@1
    with:
      parquet: build/orders.parquet
      schema: schemas/orders.finetype.json
"#;
        let models = [
            (
                "models/load_orders.sql",
                "CREATE TABLE orders AS SELECT 1 AS id, 10 AS amount;",
            ),
            (
                "models/load_other.sql",
                "CREATE TABLE other_tbl AS SELECT 2 AS id;",
            ),
            (
                "checks/check_amount.sql",
                "SELECT * FROM orders WHERE amount < 0;",
            ),
        ];
        let mut inputs = load_protocol_str(yaml, &models).expect("parse manifest");
        inputs
            .statuses
            .insert("validate_orders".to_string(), SeamStatus::Failed);
        inputs
            .statuses
            .insert("check_amount".to_string(), SeamStatus::NotRun);
        let mut model = ProtocolModel::new(inputs, Flow::Vertical);
        let orders_id = "asset.spine_nodeless_filter.orders".to_string();
        let parquet_anchor = model
            .folded
            .classification
            .step_to_drawer_anchor
            .get("validate_orders")
            .cloned()
            .expect("validate_orders drawer anchor");
        assert!(
            model.fold_state.open_drawers.contains(&parquet_anchor),
            "ProtocolModel::new must auto-expand the publish drawer enclosing failed validate_orders"
        );

        // Combined lineage focus on `orders` + query matching the nodeless
        // standalone check: `check_amount` and its stage header stay undimmed
        // while `validate_orders` and `orders` dim.
        model.filter = FilterState {
            query: "check_amount".to_string(),
            lineage_anchor: Some(orders_id.clone()),
            lineage_dir: Some(LineageDirection::Both),
            ..FilterState::default()
        };
        model.recompute_filter_matches();
        let rows = model.headed_spine();
        let check_row = rows
            .iter()
            .find(|r| r.role == SpineRole::Step && r.label == "check_amount")
            .expect("standalone check_amount row");
        assert!(
            !check_row.dimmed,
            "nodeless check_amount must stay undimmed under lineage(orders) + query('check_amount')"
        );
        let check_stage = check_row.stage.clone().expect("check_amount stage");
        let check_header = rows
            .iter()
            .find(|r| r.role == SpineRole::StageHeader && r.stage.as_ref() == Some(&check_stage))
            .expect("Stage header for check_amount");
        assert!(!check_header.dimmed);
        let gate_row = rows
            .iter()
            .find(|r| r.role == SpineRole::DrawerStep && r.label == "validate_orders")
            .expect("validate_orders drawer step");
        assert!(gate_row.dimmed);

        // Warnings-only + FineType kind: failed `validate_orders` stays
        // undimmed while unrun `check_amount` dims.
        model.filter = FilterState {
            warnings_only: true,
            kind: Some(KindBadge::FineType),
            ..FilterState::default()
        };
        model.recompute_filter_matches();
        let warn_rows = model.spine();
        let warn_gate = warn_rows
            .iter()
            .find(|r| r.role == SpineRole::DrawerStep && r.label == "validate_orders")
            .expect("validate_orders drawer step");
        let unrun_check = warn_rows
            .iter()
            .find(|r| r.role == SpineRole::Step && r.label == "check_amount")
            .expect("check_amount step");
        assert!(!warn_gate.dimmed);
        assert!(unrun_check.dimmed);
    }

    #[test]
    fn collapsed_family_row_rolls_up_member_warning_badge_and_hidden_matches() {
        use brightfield_protocol::marks::StepMark;

        use crate::protocol::load_protocol_offline;
        use crate::spine::SpineFoldKind;

        let edgar_yaml = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/protocol/edgar_gleif/arcform.yaml"
        );
        let mut inputs = load_protocol_offline(edgar_yaml).expect("load edgar_gleif");
        inputs.marks.insert(
            "fetch_ncen_2026q2".to_string(),
            vec![StepMark::UnknownOperator {
                name: "custom_fetch".to_string(),
                version: "1".to_string(),
            }],
        );
        let mut model = ProtocolModel::new(inputs, Flow::Vertical);
        // Open Acquire stage and its `sec_ncen` group while keeping the
        // parameterised `fetch_ncen` family itself collapsed.
        let (acquire_id, ncen_group_id) = model
            .folded
            .bands
            .iter()
            .find_map(|band| {
                band.groups
                    .iter()
                    .find(|g| g.name == "sec_ncen")
                    .map(|g| (band.id.clone(), g.id.clone()))
            })
            .expect("edgar_gleif Acquire band with sec_ncen group");
        model.toggle_stage_fold(&acquire_id);
        model.toggle_group_fold(&ncen_group_id);

        let fam_row = model
            .spine()
            .into_iter()
            .find(|r| {
                r.fold
                    .as_ref()
                    .is_some_and(|f| f.kind == SpineFoldKind::Family && f.folded)
            })
            .expect("collapsed parameterised Family row inside open sec_ncen group");
        assert_eq!(
            fam_row.badge_text.as_deref(),
            Some("1 warn"),
            "collapsed Family row must roll up member warning badge: {fam_row:?}"
        );

        model.set_filter_query("2026q2".to_string());
        let filtered_fam = model
            .spine()
            .into_iter()
            .find(|r| {
                r.fold
                    .as_ref()
                    .is_some_and(|f| f.kind == SpineFoldKind::Family && f.folded)
            })
            .expect("collapsed Family row under filter");
        assert!(
            filtered_fam.hidden_matches >= 1,
            "collapsed Family row must report hidden matches for matching member: {filtered_fam:?}"
        );
        assert!(
            !filtered_fam.dimmed,
            "collapsed Family row with hidden match stays undimmed"
        );
    }

    #[test]
    fn synthetic_model_row_matches_structured_selectors() {
        let yaml = r"
name: multi_src
steps:
  - name: load_orders
    stage: shape
    sql: models/orders.sql
  - name: load_customers
    stage: shape
    sql: models/customers.sql
";
        let sql = [
            (
                "models/orders.sql",
                "CREATE TABLE orders AS SELECT 1 AS id;",
            ),
            (
                "models/customers.sql",
                "CREATE TABLE customers AS SELECT 1 AS id;",
            ),
        ];
        let mut inputs =
            crate::protocol::load_protocol_str(yaml, &sql).expect("load multi_src protocol");
        inputs.model_joins = Some(super::ModelJoins {
            tables: vec!["orders".to_string(), "customers".to_string()],
            joins: vec![("orders".to_string(), "customers".to_string())],
        });
        let mut model = ProtocolModel::new(inputs, Flow::Vertical);

        let model_row_dimmed = |m: &ProtocolModel| {
            m.spine()
                .into_iter()
                .find(|r| r.role == SpineRole::Model)
                .expect("synthetic model row")
                .dimmed
        };
        let model_header_dimmed = |m: &ProtocolModel| {
            m.headed_spine()
                .into_iter()
                .find(|r| r.role == SpineRole::StageHeader && r.label == "Model")
                .expect("synthetic Model stage header")
                .dimmed
        };

        for matching in [
            "model",
            "stage:model",
            "step:model",
            "model*",
            "model orders",
        ] {
            model.set_filter_query(matching.to_string());
            assert!(
                !model_row_dimmed(&model),
                "synthetic model row must stay undimmed under {matching:?}"
            );
            assert!(
                !model_header_dimmed(&model),
                "synthetic Model stage header must stay undimmed under {matching:?}"
            );
            assert_eq!(
                model.filter_matches.selector_issue, None,
                "matching synthetic model query {matching:?} must not emit an unresolved warning"
            );
        }

        for non_matching in [
            "stage:shape",
            "op:splink",
            "+model",
            "stage:model,stage:shape",
            "unknown:foo",
        ] {
            model.set_filter_query(non_matching.to_string());
            assert!(
                model_row_dimmed(&model),
                "synthetic model row must dim under {non_matching:?}"
            );
            assert!(
                model_header_dimmed(&model),
                "synthetic Model stage header must dim under {non_matching:?}"
            );
        }

        model.set_filter_query("model +no_such_table+".to_string());
        assert!(!model_row_dimmed(&model));
        assert!(
            matches!(
                model.filter_matches.selector_issue,
                Some(brightfield_protocol::SelectorIssue::Unresolved { .. })
            ),
            "partial union with missing term must still report unresolved"
        );
        model.set_filter_query("stage:model,stage:shape".to_string());
        assert!(
            matches!(
                model.filter_matches.selector_issue,
                Some(brightfield_protocol::SelectorIssue::Unresolved { .. })
            ),
            "empty intersection with synthetic model must still report unresolved"
        );
        model.set_filter_query("unknown:foo".to_string());
        assert!(
            matches!(
                model.filter_matches.selector_issue,
                Some(brightfield_protocol::SelectorIssue::Invalid { .. })
            ),
            "syntax error must remain SelectorIssue::Invalid"
        );
    }

    #[test]
    fn open_asset_row_surfaces_node_issue_as_warn_badge_and_hover_mark() {
        use std::collections::BTreeMap;

        use brightfield_protocol::graph::build_graph;
        use brightfield_protocol::manifest::parse_manifest_str;

        use crate::protocol::ProtocolInputs;

        let yaml = r"
name: issue_row
steps:
  - name: build_orders
    stage: shape
    sql: models/build_orders.sql
";
        let manifest = parse_manifest_str(yaml).expect("parse manifest");
        let mut sql_sources = BTreeMap::new();
        sql_sources.insert(
            "build_orders".to_string(),
            Ok("CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;".to_string()),
        );
        let mut graph_full = build_graph(&manifest, &sql_sources);
        let orders_id = "asset.issue_row.orders".to_string();
        graph_full
            .nodes
            .get_mut(&orders_id)
            .expect("orders node")
            .issue = Some("not materialised: step build_orders failed".to_string());
        let inputs = ProtocolInputs {
            protocol: "issue_row".to_string(),
            graph_full,
            ..ProtocolInputs::empty()
        };
        let model = ProtocolModel::new(inputs, Flow::Vertical);
        let row = model
            .spine()
            .into_iter()
            .find(|r| r.id.as_deref() == Some(orders_id.as_str()))
            .expect("orders row in Spine");
        assert_eq!(row.badge_text.as_deref(), Some("1 warn"));
        assert!(
            row.marks
                .iter()
                .any(|m| m == "not materialised: step build_orders failed"),
            "open asset row must expose node.issue in marks for hover text: {:?}",
            row.marks
        );
    }

    /// A Protocol of `(step, SQL)` pairs in one collapsed Shape stage, read
    /// through arc's reading with `edit` applied to it first.
    fn model_read_through_arc(
        steps: &[(&str, &str)],
        edit: impl FnOnce(&mut arc::spec::ProtocolReading),
    ) -> ProtocolModel {
        let placed: Vec<(&str, &str, &str)> = steps
            .iter()
            .map(|(name, sql)| (*name, "stage: shape", *sql))
            .collect();
        placed_model_read_through_arc(&placed, edit)
    }

    /// [`model_read_through_arc`] over `(step, stage and group, SQL)`, the
    /// middle one a line of the step's YAML.
    fn placed_model_read_through_arc(
        steps: &[(&str, &str, &str)],
        edit: impl FnOnce(&mut arc::spec::ProtocolReading),
    ) -> ProtocolModel {
        let dir = tempfile::TempDir::new().expect("a folder for the Protocol");
        std::fs::create_dir(dir.path().join("models")).expect("models folder");
        let mut yaml = String::from("name: marked\nengine: duckdb\nsteps:\n");
        for (name, place, sql) in steps {
            yaml.push_str(&format!(
                "  - name: {name}\n    {place}\n    sql: models/{name}.sql\n"
            ));
            std::fs::write(dir.path().join(format!("models/{name}.sql")), sql).expect("model");
        }
        std::fs::write(dir.path().join("arcform.yaml"), yaml).expect("manifest");
        let manifest = arc::spec::Manifest::load(dir.path()).expect("manifest loads");
        let mut reading = arc::spec::read_protocol(dir.path(), &arc::spec::ReadOptions::default())
            .expect("arc reads the Protocol");
        edit(&mut reading);
        let graph = brightfield_protocol::build_graph_from_reading(&manifest, &reading);
        let inputs = super::super::load::inputs_from_graph(
            manifest.name.clone(),
            graph,
            &std::collections::BTreeMap::new(),
            Some(reading),
            Some(&manifest),
        );
        ProtocolModel::new(inputs, Flow::Vertical)
    }

    /// Give `step` an operator this arc does not know.
    fn unknown_operator(reading: &mut arc::spec::ProtocolReading, step: &str) {
        reading
            .steps
            .iter_mut()
            .find(|s| s.name == step)
            .expect("the step")
            .operator = Some(arc::spec::OperatorRef {
            name: "http_fetch".to_string(),
            version: "9.0.0".to_string(),
            known: false,
        });
    }

    /// The badge on the one band's collapsed Graph tile and Spine header, which
    /// must agree, then every badge once the band is open: the Graph's by node
    /// label, and the Spine's by row label.
    #[allow(clippy::type_complexity)]
    fn badges(
        model: &mut ProtocolModel,
    ) -> (
        Option<String>,
        std::collections::BTreeMap<String, String>,
        std::collections::BTreeMap<String, String>,
    ) {
        assert_eq!(model.folded.bands.len(), 1, "one stage");
        let band = model.folded.bands[0].id.clone();
        if model.fold_state.open_stages.contains(&band) {
            model.toggle_stage_fold(&band);
        }
        let tile = model.graph_warning_badges().get(&band).cloned();
        let header = model
            .headed_spine()
            .into_iter()
            .find(|r| r.role == SpineRole::StageHeader)
            .expect("stage header");
        assert_eq!(header.badge_text, tile, "header and tile agree");
        model.toggle_stage_fold(&band);
        let graph = model
            .graph_warning_badges()
            .into_iter()
            .map(|(id, badge)| (model.folded.graph.nodes[&id].label.clone(), badge))
            .collect();
        let spine = model
            .headed_spine()
            .into_iter()
            .filter(|r| r.role != SpineRole::StageHeader)
            .filter_map(|r| r.badge_text.map(|badge| (r.label, badge)))
            .collect();
        (tile, graph, spine)
    }

    #[test]
    fn a_step_mark_counts_once_on_the_graph_card_the_spine_row_and_the_collapsed_stage() {
        let mut model = model_read_through_arc(
            &[("fetch", "CREATE TABLE orders AS SELECT 1 AS id;")],
            |r| unknown_operator(r, "fetch"),
        );
        let (tile, graph, spine) = badges(&mut model);
        assert_eq!(graph["orders"], "1 warn");
        assert_eq!(spine["orders"], "1 warn");
        assert_eq!(tile.as_deref(), Some("1 warn"));
    }

    #[test]
    fn the_same_words_on_two_steps_are_two_warnings() {
        let mut model = model_read_through_arc(
            &[
                ("fetch_a", "CREATE TABLE a AS SELECT 1 AS id;"),
                ("fetch_b", "CREATE TABLE b AS SELECT 1 AS id;"),
            ],
            |r| {
                unknown_operator(r, "fetch_a");
                unknown_operator(r, "fetch_b");
            },
        );
        let (tile, graph, spine) = badges(&mut model);
        assert_eq!((&*graph["a"], &*graph["b"]), ("1 warn", "1 warn"));
        assert_eq!((&*spine["a"], &*spine["b"]), ("1 warn", "1 warn"));
        assert_eq!(tile.as_deref(), Some("2 warn"));
    }

    #[test]
    fn two_marks_on_one_table_count_two_and_a_shared_asset_mark_counts_once() {
        let mut model = model_read_through_arc(
            &[
                ("load", "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;"),
                ("again", "CREATE OR REPLACE TABLE orders AS SELECT 2 AS id;"),
            ],
            |r| {
                unknown_operator(r, "load");
                unknown_operator(r, "again");
            },
        );
        let (tile, graph, spine) = badges(&mut model);
        assert_eq!(graph["orders"], "2 warn");
        assert_eq!(spine["orders"], "2 warn");
        // Each step's operator, and the one table two steps create.
        assert_eq!(tile.as_deref(), Some("3 warn"));
    }

    #[test]
    fn a_warning_stays_on_its_own_table_when_another_tables_name_ends_in_it() {
        let both = "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;\n\
                    CREATE OR REPLACE TABLE raw_orders AS SELECT 1 AS id;";
        let mut model = model_read_through_arc(&[("a", both), ("b", both)], |_| {});
        let (tile, graph, spine) = badges(&mut model);
        for table in ["orders", "raw_orders"] {
            assert_eq!(graph[table], "1 warn", "{table}");
            assert_eq!(spine[table], "1 warn", "{table}");
            let row = model
                .spine()
                .into_iter()
                .find(|r| r.label == table)
                .expect("the table's row");
            assert_eq!(row.marks.len(), 1, "{:?}", row.marks);
            assert!(
                row.marks[0].starts_with(&format!("{table} is created")),
                "{:?}",
                row.marks
            );
        }
        assert_eq!(tile.as_deref(), Some("2 warn"));
    }

    #[test]
    fn an_unread_statement_counts_once_with_its_chip() {
        let mut model = model_read_through_arc(
            &[(
                "weird",
                "CREATE TABLE lost AS SELECT 1 AS id;\nCREATE TABLE orders AS SELECT 1 AS id;",
            )],
            |r| {
                let statement = &mut r.steps[0].statements[0];
                statement.read_by = "nothing".to_string();
                statement.unread = Some("arc could not read it".to_string());
                statement.creates.clear();
            },
        );
        let (tile, graph, spine) = badges(&mut model);
        assert_eq!(graph["statement 1"], "1 warn");
        // The step's row and its chip's row each carry the one warning.
        assert_eq!(spine["weird"], "1 warn");
        assert_eq!(spine["statement 1"], "1 warn");
        // The statement arc did read made `orders`, which has no warning.
        assert_eq!((graph.get("orders"), spine.get("orders")), (None, None));
        assert_eq!(tile.as_deref(), Some("1 warn"));
    }

    /// Turn the `Warnings` filter on, open the stages and groups not in
    /// `closed`, and list the labels of the lit rows, sorted. A lit stage or group
    /// header is listed too, and a table row merged with its step by the
    /// table's name.
    fn lit_rows(model: &mut ProtocolModel, closed: &[&str]) -> Vec<String> {
        model.filter.warnings_only = true;
        model.fold_state.open_stages.clear();
        model.fold_state.open_groups.clear();
        for band in model.folded.bands.clone() {
            if !closed.contains(&&*band.stage.display_label()) {
                model.fold_state.open_stages.insert(band.id.clone());
            }
            for group in band.groups {
                if !closed.contains(&&*group.name) {
                    model.fold_state.open_groups.insert(group.id);
                }
            }
        }
        model.rebuild_folded();
        let mut lit: Vec<String> = model
            .headed_spine()
            .into_iter()
            .filter(|r| !r.dimmed)
            .map(|r| r.label)
            .collect();
        lit.sort();
        lit
    }

    /// The labels of the Graph's lit nodes and tiles, sorted.
    fn lit_cards(model: &ProtocolModel) -> Vec<String> {
        let mut lit: Vec<String> = model
            .filter_matches
            .visible_matches
            .iter()
            .map(|id| model.folded.graph.nodes[id].label.clone())
            .collect();
        lit.sort();
        lit
    }

    const CUSTOMERS_AND_REGIONS_INTO_ORDERS: &str = "CREATE TABLE customers AS SELECT 1 AS id;\n\
         CREATE TABLE regions AS SELECT 1 AS id;\n\
         INSERT INTO orders VALUES (1);";

    #[test]
    fn the_warnings_filter_keeps_an_unread_statement_and_not_the_table_beside_it() {
        let mut model = model_read_through_arc(
            &[(
                "weird",
                "CREATE TABLE lost AS SELECT 1 AS id;\nCREATE TABLE orders AS SELECT 1 AS id;",
            )],
            |r| {
                let statement = &mut r.steps[0].statements[0];
                statement.read_by = "nothing".to_string();
                statement.unread = Some("arc could not read it".to_string());
                statement.creates.clear();
            },
        );
        assert_eq!(lit_rows(&mut model, &[]), ["Shape", "statement 1", "weird"]);
        assert_eq!(lit_cards(&model), ["statement 1"]);
    }

    #[test]
    fn the_warnings_filter_keeps_a_step_whose_warning_is_about_a_table_it_does_not_make() {
        // `load` makes two tables and changes `orders`, which nothing creates.
        let mut model =
            model_read_through_arc(&[("load", CUSTOMERS_AND_REGIONS_INTO_ORDERS)], |_| {});
        let lit = lit_rows(&mut model, &[]);
        assert!(lit.contains(&"load".to_string()), "{lit:?}");
        assert!(lit.contains(&"orders".to_string()), "{lit:?}");
        assert!(!lit.contains(&"customers".to_string()), "{lit:?}");
        assert!(!lit.contains(&"regions".to_string()), "{lit:?}");
        assert_eq!(lit_cards(&model), ["orders"]);

        // A search for the warned table keeps the step's row with it.
        model.filter.query = "orders".to_string();
        assert!(lit_rows(&mut model, &[]).contains(&"load".to_string()));
        model.filter.query = "customers".to_string();
        assert!(!lit_rows(&mut model, &[]).contains(&"load".to_string()));
    }

    #[test]
    fn the_warnings_filter_keeps_one_table_three_steps_create_and_not_their_others() {
        let again = "CREATE OR REPLACE TABLE orders AS SELECT 2 AS id;";
        let two = "CREATE OR REPLACE TABLE customers AS SELECT 1 AS id;\n\
                   CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;";
        let mut model = model_read_through_arc(&[("a", again), ("b", two), ("c", again)], |_| {});
        // The graph records `orders` as the last step's, so `a` has a row of
        // its own with the badge. `b` shares the row of `customers`, which has
        // no warning.
        assert_eq!(lit_rows(&mut model, &[]), ["Shape", "a", "orders"]);
        assert_eq!(lit_cards(&model), ["orders"]);
    }

    #[test]
    fn a_collapsed_stage_or_group_holding_a_warned_step_stays_lit() {
        for (place, holder) in [
            ("stage: shape", "Shape"),
            ("stage: shape\n    group: tidy", "tidy"),
        ] {
            // `load` writes into `orders` before `make` creates it, in Publish.
            let mut model = placed_model_read_through_arc(
                &[
                    ("load", place, CUSTOMERS_AND_REGIONS_INTO_ORDERS),
                    (
                        "make",
                        "stage: publish",
                        "CREATE TABLE orders AS SELECT 1 AS id;",
                    ),
                ],
                |_| {},
            );
            let lit = lit_rows(&mut model, &[holder]);
            assert!(lit.contains(&holder.to_string()), "{holder}: {lit:?}");
            let mut cards = [holder, "orders"];
            cards.sort_unstable();
            assert_eq!(lit_cards(&model), cards);
            let tile = model
                .headed_spine()
                .into_iter()
                .find(|r| r.label == holder)
                .expect("the collapsed header");
            assert_eq!(tile.badge_text.as_deref(), Some("1 warn"), "{holder}");
        }
    }

    #[test]
    fn an_open_stage_dims_with_every_row_under_it() {
        // `load` makes only `customers`, so they share a row, which shows no
        // badge: the warning is about `orders`, in Publish.
        let mut model = placed_model_read_through_arc(
            &[
                (
                    "load",
                    "stage: shape",
                    "CREATE TABLE customers AS SELECT 1 AS id;\nINSERT INTO orders VALUES (1);",
                ),
                (
                    "make",
                    "stage: publish",
                    "CREATE TABLE orders AS SELECT 1 AS id;",
                ),
            ],
            |_| {},
        );
        assert_eq!(lit_rows(&mut model, &[]), ["Publish", "orders"]);
        assert_eq!(
            lit_rows(&mut model, &["Shape"]),
            ["Publish", "Shape", "orders"]
        );
    }

    #[test]
    fn a_closed_drawer_holding_a_warned_step_stays_lit() {
        let mut model = placed_model_read_through_arc(
            &[
                (
                    "load_raw",
                    "stage: acquire\n    group: ingest/customers\n    tags: [plumbing]",
                    "CREATE TABLE raw_customers AS SELECT 1 AS id;\n\
                     INSERT INTO orders VALUES (1);",
                ),
                (
                    "customers",
                    "stage: acquire\n    group: ingest/customers\n    tags: [plumbing]",
                    "CREATE TABLE customers AS SELECT * FROM raw_customers;",
                ),
                (
                    "make",
                    "stage: publish",
                    "CREATE TABLE orders AS SELECT 1 AS id;",
                ),
            ],
            |_| {},
        );
        assert!(
            model
                .folded
                .classification
                .step_to_drawer_anchor
                .contains_key("load_raw"),
            "load_raw is in a drawer"
        );
        lit_rows(&mut model, &[]);
        let drawer = model
            .spine()
            .into_iter()
            .find(|r| r.role == SpineRole::PlumbingDrawer)
            .expect("the drawer's row");
        assert_eq!(drawer.badge_text.as_deref(), Some("1 warn"));
        assert!(!drawer.dimmed);
        assert_eq!(lit_cards(&model), ["customers", "orders"]);
    }

    #[test]
    fn an_open_drawer_lights_its_warned_step_and_not_the_table_it_hangs_from() {
        // The drawer hangs from `customers`, whose own step also changes
        // `orders`, in Publish.
        let place = "stage: acquire\n    group: ingest/customers\n    tags: [plumbing]";
        let mut model = placed_model_read_through_arc(
            &[
                (
                    "load_raw",
                    place,
                    "CREATE TABLE raw_customers AS SELECT 1 AS id;",
                ),
                (
                    "clean",
                    place,
                    "CREATE TABLE customers AS SELECT * FROM raw_customers;\n\
                     INSERT INTO orders VALUES (1);",
                ),
                (
                    "make",
                    "stage: publish",
                    "CREATE TABLE orders AS SELECT 1 AS id;",
                ),
            ],
            |_| {},
        );
        lit_rows(&mut model, &[]);
        assert_eq!(lit_cards(&model), ["customers", "orders"], "closed");

        let anchor = model.folded.classification.step_to_drawer_anchor["clean"].clone();
        model.toggle_drawer_fold(&anchor);
        assert!(model.fold_state.open_drawers.contains(&anchor));
        assert_eq!(lit_cards(&model), ["orders"], "open");
        let spine = model.spine();
        let dimmed = |role: SpineRole, name: &str| {
            spine
                .iter()
                .find(|r| r.role == role && (r.label == name || r.step.as_deref() == Some(name)))
                .unwrap_or_else(|| panic!("{name} has a row"))
                .dimmed
        };
        assert!(dimmed(SpineRole::Asset, "customers"));
        assert!(!dimmed(SpineRole::DrawerStep, "clean"));
        assert!(dimmed(SpineRole::DrawerStep, "load_raw"));
    }

    #[test]
    fn a_warned_step_that_only_reads_the_focused_table_is_outside_its_upstream_lineage() {
        let mut model = placed_model_read_through_arc(
            &[
                (
                    "make",
                    "stage: shape",
                    "CREATE TABLE customers AS SELECT 1 AS id;",
                ),
                (
                    "send",
                    "stage: publish",
                    "CREATE TABLE sent AS SELECT * FROM customers;",
                ),
            ],
            |r| unknown_operator(r, "send"),
        );
        assert_lit_from_customers(&mut model, &["Publish"], &["Publish"]);
    }

    #[test]
    fn a_warned_step_that_only_changes_a_table_is_outside_the_lineage_of_one_it_reads() {
        let mut model = model_read_through_arc(
            &[
                ("make", "CREATE TABLE customers AS SELECT 1 AS id;"),
                ("add", "INSERT INTO orders SELECT * FROM customers;"),
            ],
            |_| {},
        );
        // `add` makes no table, so it is listed beside the one it reads.
        // Nothing creates `orders`, so it is in Acquire.
        assert_lit_from_customers(&mut model, &[], &["Acquire", "Shape", "add", "orders"]);
        assert_lit_from_customers(&mut model, &["Shape"], &["Acquire", "Shape", "orders"]);
    }

    /// Turn `Warnings` on, collapse the stages in `closed` and focus the lineage
    /// on `customers`. Upstream, expect no lit row or card; downstream, expect
    /// the lit rows to be `downstream`.
    fn assert_lit_from_customers(model: &mut ProtocolModel, closed: &[&str], downstream: &[&str]) {
        use brightfield_protocol::filter::LineageDirection;

        let customers = model
            .graph_full
            .nodes
            .iter()
            .find(|(_, node)| node.label == "customers")
            .map(|(id, _)| id.clone())
            .expect("customers");
        model.filter.lineage_anchor = Some(customers);
        model.filter.lineage_dir = Some(LineageDirection::Upstream);
        assert!(lit_rows(model, closed).is_empty(), "upstream rows");
        assert!(lit_cards(model).is_empty(), "upstream cards");
        model.filter.lineage_dir = Some(LineageDirection::Downstream);
        assert_eq!(lit_rows(model, closed), downstream);
    }

    #[test]
    fn a_step_that_only_changes_a_table_does_not_light_the_table_it_reads() {
        let mut model = model_read_through_arc(
            &[
                ("make", "CREATE TABLE customers AS SELECT 1 AS id;"),
                ("add", "INSERT INTO orders SELECT * FROM customers;"),
            ],
            |_| {},
        );
        let lit = lit_rows(&mut model, &[]);
        assert!(!lit.contains(&"customers".to_string()), "{lit:?}");
        assert_eq!(lit_cards(&model), ["orders"]);
    }

    #[test]
    fn a_warning_about_a_whole_step_keeps_everything_it_makes() {
        let two = "CREATE TABLE customers AS SELECT 1 AS id;\n\
                   CREATE TABLE orders AS SELECT 1 AS id;";
        let mut model = model_read_through_arc(&[("a", two)], |r| unknown_operator(r, "a"));
        assert_eq!(
            lit_rows(&mut model, &[]),
            ["Shape", "a", "customers", "orders"]
        );
        assert_eq!(lit_cards(&model), ["customers", "orders"]);
    }

    #[test]
    fn the_warnings_chip_counts_each_warned_item_once() {
        let count = |steps: &[(&str, &str)]| {
            crate::protocol::filter_bar::warning_count(&model_read_through_arc(steps, |_| {}))
        };
        assert_eq!(count(&[("load", CUSTOMERS_AND_REGIONS_INTO_ORDERS)]), 1);
        // `add` makes nothing, so it is not counted beside `orders`.
        assert_eq!(
            count(&[
                ("make", "CREATE TABLE customers AS SELECT 1 AS id;"),
                ("add", "INSERT INTO orders SELECT * FROM customers;"),
            ]),
            1
        );
        let twice = "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;";
        assert_eq!(count(&[("a", twice), ("b", twice)]), 1);
    }

    #[test]
    fn an_issue_no_mark_explains_and_a_join_warning_still_count_and_failed_rows_lead() {
        let mut model = model_read_through_arc(
            &[("fetch", "CREATE TABLE orders__failed AS SELECT 1 AS id;")],
            |r| unknown_operator(r, "fetch"),
        );
        let id = "asset.marked.orders__failed".to_string();
        model
            .graph_full
            .nodes
            .get_mut(&id)
            .and_then(|node| node.issue.as_mut())
            .expect("the mark on the table")
            .push_str("\nnot materialised");
        model
            .join_warnings
            .insert("fetch".to_string(), "3 keys match nothing".to_string());
        let failed = |rows| brightfield_protocol::contract_graph::AssetMeta {
            row_count: Some(rows),
            materialized: true,
            in_place: false,
            bytes: None,
            content_hash: None,
            contract_kind: brightfield_protocol::contract::ContractAssetKind::Table,
            path: None,
            produced_by: None,
        };
        // The operator, the issue beside it and the join; then, once the
        // table holds rows, those.
        for (rows, badge) in [
            (None, "3 warn"),
            (Some(0), "3 warn"),
            (Some(7), "7 values not converted"),
        ] {
            if let Some(rows) = rows {
                model.assets.insert(id.clone(), failed(rows));
            }
            let (tile, graph, spine) = badges(&mut model);
            assert_eq!(graph["orders__failed"], badge, "{rows:?}");
            assert_eq!(spine["orders__failed"], badge, "{rows:?}");
            assert_eq!(tile.as_deref(), Some(badge), "{rows:?}");
        }
    }

    #[test]
    fn graph_warning_badges_surface_failed_steps_on_folded_tiles_and_nodeless_drawer_gates() {
        use brightfield_protocol::contract_graph::SeamStatus;
        use brightfield_protocol::stage::ResolvedStage;

        use crate::protocol::load_protocol_offline;

        let edgar_yaml = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/protocol/edgar_gleif/arcform.yaml"
        );

        // 1. Failed Acquire step folded back into its Acquire StageTile shows
        //    `"1 step failed"` on the tile, while an open card whose own step
        //    failed gets no redundant step-failed badge.
        let mut inputs = load_protocol_offline(edgar_yaml).expect("load edgar_gleif");
        inputs
            .statuses
            .insert("fetch_ncen_2026q2".to_string(), SeamStatus::Failed);
        inputs
            .statuses
            .insert("build_sec_entities".to_string(), SeamStatus::Failed);
        let mut model = ProtocolModel::new(inputs, Flow::Vertical);
        // `build_sec_entities` auto-expanded Shape + sec_entities on open: its
        // own open card already paints `StepMark::Failed`, so no redundant
        // `"1 step failed"` badge is added on that card.
        let open_badges = model.graph_warning_badges();
        let sec_entities_id = "asset.edgar_gleif.sec_entities";
        assert_eq!(
            model
                .folded
                .graph
                .nodes
                .get(sec_entities_id)
                .and_then(|n| n.step.as_deref()),
            Some("build_sec_entities"),
            "the failed step's own card must be open on the graph"
        );
        assert!(
            open_badges
                .get(sec_entities_id)
                .is_none_or(|b| !b.contains("step failed")),
            "open card whose own step failed must not get redundant step-failed badge: {:?}",
            open_badges.get(sec_entities_id)
        );
        // Re-folding back to compact puts Acquire back into a StageTile, which
        // must carry `"1 step failed"`.
        model.reset_compact();
        let acquire_tile = model
            .folded
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Acquire)
            .expect("Acquire band")
            .id
            .clone();
        let compact_badges = model.graph_warning_badges();
        assert_eq!(
            compact_badges.get(&acquire_tile).map(String::as_str),
            Some("1 step failed"),
            "re-folded Acquire StageTile with failed step must show '1 step failed': {compact_badges:?}"
        );

        // 2. Failed nodeless publish gate (`validate` / `finetype_validate`)
        //    surfaces `"1 step failed"` on the terminal Dataset anchor card
        //    both when its publish drawer is auto-opened and when closed.
        let mut gate_inputs = load_protocol_offline(edgar_yaml).expect("load edgar_gleif");
        gate_inputs
            .statuses
            .insert("validate".to_string(), SeamStatus::Failed);
        let mut gate_model = ProtocolModel::new(gate_inputs, Flow::Vertical);
        let sink_id = "file.edgar_gleif.build/edgar_gleif.parquet".to_string();
        assert_eq!(
            gate_model
                .graph_warning_badges()
                .get(&sink_id)
                .map(String::as_str),
            Some("1 step failed"),
            "failed nodeless publish gate must show '1 step failed' on Dataset anchor while drawer is open"
        );
        gate_model.reset_compact();
        assert_eq!(
            gate_model
                .graph_warning_badges()
                .get(&sink_id)
                .map(String::as_str),
            Some("1 step failed"),
            "failed nodeless publish gate must show '1 step failed' on Dataset anchor while drawer is closed"
        );
    }
}

#[cfg(test)]
mod tests {
    use brightfield_protocol::layout::Flow;

    use super::{ProtocolModel, Spine, SpineRole, SpineRow, AUTO_FOLD_STEP_THRESHOLD};
    use crate::protocol::load_protocol_str;

    /// A Protocol of `steps` steps, each reading the table before it.
    fn chain(steps: usize) -> ProtocolModel {
        let mut yaml = String::from("name: chain\nsteps:\n");
        let mut models = Vec::new();
        for n in 0..steps {
            yaml.push_str(&format!("  - name: make_t{n}\n    sql: models/t{n}.sql\n"));
            let from = match n {
                0 => "read_csv('./items.csv')".to_owned(),
                n => format!("t{}", n - 1),
            };
            models.push((
                format!("models/t{n}.sql"),
                format!("CREATE TABLE t{n} AS SELECT * FROM {from};"),
            ));
        }
        let models: Vec<(&str, &str)> = models
            .iter()
            .map(|(path, sql)| (path.as_str(), sql.as_str()))
            .collect();
        let inputs = load_protocol_str(&yaml, &models).expect("parse the chain");
        ProtocolModel::new(inputs, Flow::Vertical)
    }

    fn headings(spine: &Spine) -> usize {
        spine
            .rows
            .iter()
            .filter(|r| matches!(r.role, SpineRole::StageHeader | SpineRole::GroupHeader))
            .count()
    }

    #[test]
    fn stage_headings_start_one_step_past_the_threshold() {
        let short = chain(AUTO_FOLD_STEP_THRESHOLD).spine_with_joins();
        assert!(short.plain);
        assert_eq!(headings(&short), 0);

        let long = chain(AUTO_FOLD_STEP_THRESHOLD + 1).spine_with_joins();
        assert!(!long.plain);
        assert!(headings(&long) > 0, "a longer list has no stage headings");
    }

    #[test]
    fn a_plain_list_joins_every_row_and_keeps_the_graphs_folds_out_of_it() {
        let mut model = chain(4);
        // Every stage folded, as the graph can leave them.
        model.fold_state.open_stages.clear();
        let spine = model.spine_with_joins();
        let tables: Vec<&SpineRow> = spine
            .rows
            .iter()
            .filter(|r| r.role == SpineRole::Asset)
            .collect();
        for n in 0..4 {
            assert!(
                tables.iter().any(|r| r.label == format!("t{n}")),
                "t{n} is folded out of the plain list"
            );
        }
        for pair in tables.windows(2) {
            assert!(
                !pair[0].lanes.to_below.is_empty() && !pair[1].lanes.from_above.is_empty(),
                "no line from {:?} to {:?}",
                pair[0].label,
                pair[1].label
            );
        }
    }

    /// A short Protocol whose `Join` stage the graph has folded: a plumbing step
    /// in a drawer, and a table made through the CTE `cleaned`.
    fn folded_join() -> ProtocolModel {
        let yaml = "name: short\nsteps:\n  - name: orders_clean_keys\n    stage: join\n    group: join/join_orders\n    tags: [plumbing, pre-join]\n    sql: models/keys.sql\n  - name: join_orders\n    stage: join\n    group: join/join_orders\n    sql: models/join.sql\n";
        let models = [
            (
                "models/keys.sql",
                "CREATE TABLE orders_clean_keys AS SELECT 1 AS id;",
            ),
            (
                "models/join.sql",
                "CREATE TABLE joined_orders AS WITH cleaned AS (SELECT id FROM orders_clean_keys) SELECT id FROM cleaned;",
            ),
        ];
        let inputs = load_protocol_str(yaml, &models).expect("parse the short Protocol");
        let mut model = ProtocolModel::new(inputs, Flow::Vertical);
        model.fold_state.open_drawers.clear();
        model.fold_state.open_stages.clear();
        model.rebuild_folded();
        model
    }

    #[test]
    fn a_plain_list_counts_a_filters_matches_in_a_drawer_the_graph_has_folded_away() {
        let mut model = folded_join();
        model.filter.query = "orders_clean_keys".to_owned();
        model.rebuild_folded();
        let spine = model.spine_with_joins();
        assert!(spine.plain);
        let drawer = spine
            .rows
            .iter()
            .find(|r| r.role == SpineRole::PlumbingDrawer)
            .expect("the drawer's row");
        assert!(!drawer.dimmed, "the drawer holding the match is dimmed");
        assert!(drawer.hidden_matches > 0, "the drawer counts no match");
    }

    #[test]
    fn a_cte_on_a_plain_list_can_be_inspected_while_the_graph_folds_its_stage() {
        let mut model = folded_join();
        model
            .fold_state
            .cte_expanded
            .insert("join_orders".to_owned());
        model.rebuild_folded();
        let spine = model.spine_with_joins();
        let cte = spine
            .rows
            .iter()
            .find(|r| r.label.contains("cleaned"))
            .and_then(|r| r.id.clone())
            .expect("the CTE's row");
        assert!(
            !model.displayed_graph().nodes.contains_key(&cte),
            "the graph draws the CTE, so its stage is not folded"
        );
        model.select_id(cte.clone());
        assert!(model.has_selection(None));
        assert_eq!(
            model.selected_step().map(String::as_str),
            Some("join_orders")
        );
        assert_eq!(model.node_step(&cte), Some("join_orders"));
        assert!(model.label_of(&cte).is_some());
        assert_eq!(model.inspected_step(None), Some("join_orders"));
        assert!(model.inspector(None).present);
    }

    #[test]
    fn a_grouped_row_on_a_plain_list_stands_level_with_the_rest() {
        let yaml = "name: grouped\nsteps:\n  - name: load\n    sql: models/load.sql\n    stage: shape\n  - name: tidy\n    sql: models/tidy.sql\n    stage: shape\n    group: prep\n";
        let models = [
            (
                "models/load.sql",
                "CREATE TABLE a AS SELECT 1 AS n; CREATE TABLE b AS SELECT 2 AS n;",
            ),
            ("models/tidy.sql", "CREATE TABLE c AS SELECT * FROM a;"),
        ];
        let depth = |spine: &Spine, name: &str| {
            spine
                .rows
                .iter()
                .find(|r| r.label == name)
                .unwrap_or_else(|| panic!("no row {name:?}"))
                .depth
        };
        let inputs = load_protocol_str(yaml, &models).expect("parse the grouped Protocol");
        let model = ProtocolModel::new(inputs, Flow::Vertical);
        let plain = model.spine_with_joins();
        assert!(plain.plain);
        assert_eq!(depth(&plain, "c"), depth(&plain, "load"));
        assert_eq!(depth(&plain, "a"), depth(&plain, "load") + 1);
    }

    #[test]
    fn stage_header_leaves_no_dangling_vertical_lane() {
        use crate::protocol::load_protocol_offline;

        let edgar_yaml = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/protocol/edgar_gleif/arcform.yaml"
        );
        let inputs = load_protocol_offline(edgar_yaml).expect("load edgar_gleif");
        let mut model = ProtocolModel::new(inputs, Flow::Vertical);

        let assert_clean_headers = |label: &str, rows: &[SpineRow]| {
            for (idx, row) in rows.iter().enumerate() {
                if !matches!(row.role, SpineRole::StageHeader | SpineRole::GroupHeader) {
                    continue;
                }
                assert!(
                    row.lanes.node.is_none()
                        && row.lanes.through.is_empty()
                        && row.lanes.from_above.is_empty()
                        && row.lanes.to_below.is_empty(),
                    "{label}: header {:?} at row {idx} must carry no vertical lanes: {:?}",
                    row.label,
                    row.lanes
                );
                if let Some(prev) = idx.checked_sub(1).and_then(|i| rows.get(i)) {
                    assert!(
                        prev.lanes.through.is_empty() && prev.lanes.to_below.is_empty(),
                        "{label}: row {:?} above header {:?} leaves dangling vertical lane: {:?}",
                        prev.label,
                        row.label,
                        prev.lanes
                    );
                }
                if let Some(next) = rows.get(idx + 1) {
                    assert!(
                        next.lanes.through.is_empty() && next.lanes.from_above.is_empty(),
                        "{label}: row {:?} below header {:?} opens orphan vertical lane: {:?}",
                        next.label,
                        row.label,
                        next.lanes
                    );
                }
            }
        };

        // 1. Resting compact fold on `edgar_gleif`: no dangling stub above `Model`,
        //    `Join`, or `Publish`, while intra-stage connectors stay intact.
        let compact = model.spine();
        assert_clean_headers("compact", &compact);

        fn find<'a>(rows: &'a [SpineRow], label: &str) -> &'a SpineRow {
            rows.iter()
                .find(|r| {
                    !matches!(r.role, SpineRole::StageHeader | SpineRole::GroupHeader)
                        && r.label == label
                })
                .unwrap_or_else(|| panic!("expected spine row {label:?}"))
        }
        assert_eq!(find(&compact, "tier").lanes.to_below, [0, 1]);
        assert_eq!(find(&compact, "authoritative").lanes.from_above, [0]);
        assert_eq!(find(&compact, "authoritative").lanes.through, [1]);
        assert_eq!(find(&compact, "authoritative_d").lanes.from_above, [1]);
        assert!(find(&compact, "authoritative_d").lanes.through.is_empty());
        assert!(find(&compact, "authoritative_d").lanes.to_below.is_empty());
        let resolved = find(&compact, "build/resolved.parquet");
        assert_eq!(resolved.lanes.node, Some(0));
        assert!(resolved.lanes.through.is_empty());
        assert!(resolved.lanes.from_above.is_empty());
        assert!(resolved.lanes.to_below.is_empty());
        assert_eq!(find(&compact, "probabilistic").lanes.to_below, [0]);
        assert_eq!(find(&compact, "crosswalk_edges").lanes.from_above, [0]);
        assert_eq!(find(&compact, "edgar_gleif_out").lanes.to_below, [0]);
        assert_eq!(
            find(&compact, "build/edgar_gleif.parquet").lanes.from_above,
            [0]
        );

        // 2. Expanded fold: `GroupHeader` boundaries (`sec_entities`, etc.) also
        //    close cleanly while intra-stage (`load`) and intra-group
        //    (`sec_entities -> build/sec_entities.parquet`) connectors stay intact.
        model.expand_all_folds();
        let expanded = model.spine();
        assert_clean_headers("expanded", &expanded);
        assert!(
            !find(&expanded, "load").lanes.to_below.is_empty(),
            "multi-output step inside Shape still connects to its outputs"
        );
        assert_eq!(
            find(&expanded, "sec_entities").lanes.to_below,
            [0],
            "intra-group dataflow edge still leaves sec_entities"
        );
        assert_eq!(
            find(&expanded, "build/sec_entities.parquet")
                .lanes
                .from_above,
            [0],
            "intra-group dataflow edge still connects to build/sec_entities.parquet"
        );

        // 3. Group-exit indentation boundary inside one stage: when a grouped
        //    step feeds an ungrouped step in the same stage (with no header
        //    between them), lanes close cleanly at the group exit so no edge
        //    crosses from the indented group gutter into the unindented stage
        //    gutter.
        let mut group_exit_sql = std::collections::BTreeMap::new();
        group_exit_sql.insert(
            "prep_step".to_string(),
            Ok("CREATE TABLE grouped_out AS SELECT 1 AS id;".to_string()),
        );
        group_exit_sql.insert(
            "stage_step".to_string(),
            Ok("CREATE TABLE ungrouped_out AS SELECT * FROM grouped_out;".to_string()),
        );
        let group_exit_manifest = brightfield_protocol::manifest::parse_manifest_str(
            r"
name: group_exit_demo
steps:
  - name: prep_step
    stage: shape
    group: prep
    sql: models/prep_step.sql
  - name: stage_step
    stage: shape
    sql: models/stage_step.sql
",
        )
        .expect("parse group-exit manifest");
        let group_exit_graph =
            brightfield_protocol::graph::build_graph(&group_exit_manifest, &group_exit_sql);
        let group_exit_inputs = crate::protocol::ProtocolInputs {
            protocol: "group_exit_demo".to_string(),
            graph_full: group_exit_graph,
            sql_sources: group_exit_sql
                .into_iter()
                .filter_map(|(k, v)| v.ok().map(|sql| (k, sql)))
                .collect(),
            ..crate::protocol::ProtocolInputs::empty()
        };
        let mut group_exit_model = ProtocolModel::new(group_exit_inputs, Flow::Vertical);
        group_exit_model.expand_all_folds();
        let exit_rows = group_exit_model.headed_spine();
        assert_clean_headers("group_exit", &exit_rows);
        let grouped_idx = exit_rows
            .iter()
            .position(|r| r.role == SpineRole::Asset && r.label == "grouped_out")
            .expect("grouped_out row");
        let ungrouped_idx = exit_rows
            .iter()
            .position(|r| r.role == SpineRole::Asset && r.label == "ungrouped_out")
            .expect("ungrouped_out row");
        assert_eq!(
            ungrouped_idx,
            grouped_idx + 1,
            "ungrouped_out must directly follow grouped_out with no header between them: {exit_rows:#?}"
        );
        assert_eq!(exit_rows[grouped_idx].depth, 2);
        assert_eq!(exit_rows[ungrouped_idx].depth, 1);
        assert!(
            exit_rows[grouped_idx].lanes.through.is_empty()
                && exit_rows[grouped_idx].lanes.to_below.is_empty(),
            "grouped_out must close lanes cleanly at the group exit: {:?}",
            exit_rows[grouped_idx].lanes
        );
        assert!(
            exit_rows[ungrouped_idx].lanes.through.is_empty()
                && exit_rows[ungrouped_idx].lanes.from_above.is_empty(),
            "ungrouped_out must not receive a cross-indentation lane from grouped_out: {:?}",
            exit_rows[ungrouped_idx].lanes
        );
    }

    #[test]
    fn with_pending_step_connects_parent_through_intervening_plumbing_drawer() {
        use super::{with_pending_step, PlainSpineRow, SpineMarker};
        use crate::spine::{PendingSpineStep, PendingStepKind};

        let mut parent = SpineRow::plain(PlainSpineRow {
            label: "orders".to_string(),
            kind: "table".to_string(),
            depth: 1,
            marker: SpineMarker::Filled,
            role: SpineRole::Asset,
            selected: false,
            id: Some("asset.demo.orders".to_string()),
            struck: false,
        });
        parent.lanes.node = Some(0);
        let drawer = SpineRow::plain(PlainSpineRow {
            label: "2 ingest steps".to_string(),
            kind: "drawer".to_string(),
            depth: 2,
            marker: SpineMarker::None,
            role: SpineRole::PlumbingDrawer,
            selected: false,
            id: Some("asset.demo.orders".to_string()),
            struck: false,
        });
        let spine = Spine {
            rows: vec![parent, drawer],
            plain: false,
        };
        let pending = PendingSpineStep {
            kind: PendingStepKind::Filter,
            summary: "filter total > 0".to_string(),
            parent_table: "orders".to_string(),
        };
        let next = with_pending_step(spine, &pending);
        assert_eq!(next.rows.len(), 3);
        assert_eq!(
            next.rows[0].lanes.to_below,
            vec![0],
            "parent table must extend lane 0 downward to meet its drawer's through lane"
        );
        assert_eq!(next.rows[1].lanes.through, vec![0]);
        assert_eq!(next.rows[2].role, SpineRole::Pending);
        assert_eq!(next.rows[2].lanes.from_above, vec![0]);
    }

    #[test]
    fn spine_revealing_tables_passes_section_lane_through_revealed_drawer_table() {
        let mut sql = std::collections::BTreeMap::new();
        sql.insert(
            "load_orders".to_string(),
            Ok("CREATE TABLE raw_orders AS SELECT 1 AS id;".to_string()),
        );
        sql.insert(
            "silver_orders".to_string(),
            Ok("CREATE TABLE orders AS SELECT * FROM raw_orders;".to_string()),
        );
        sql.insert(
            "orders_summary".to_string(),
            Ok("CREATE TABLE orders_summary AS SELECT * FROM orders;".to_string()),
        );
        let manifest = brightfield_protocol::manifest::parse_manifest_str(
            r"
name: drawer_reveal_lanes
steps:
  - name: load_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: models/load_orders.sql
  - name: silver_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: models/silver_orders.sql
  - name: orders_summary
    stage: acquire
    sql: models/orders_summary.sql
",
        )
        .expect("parse drawer_reveal_lanes manifest");
        let graph = brightfield_protocol::graph::build_graph(&manifest, &sql);
        let inputs = crate::protocol::ProtocolInputs {
            protocol: "drawer_reveal_lanes".to_string(),
            graph_full: graph,
            sql_sources: sql
                .into_iter()
                .filter_map(|(k, v)| v.ok().map(|s| (k, s)))
                .collect(),
            ..crate::protocol::ProtocolInputs::empty()
        };
        let model = ProtocolModel::new(inputs, Flow::Vertical);
        let revealed = model.spine_revealing_tables(&["raw_orders"]);
        let rows = &revealed.rows;
        let find = |role: SpineRole, label: &str| {
            rows.iter()
                .find(|r| r.role == role && r.label == label)
                .unwrap_or_else(|| panic!("expected {role:?} {label:?} in {rows:#?}"))
        };
        let orders = find(SpineRole::Asset, "orders");
        let drawer = rows
            .iter()
            .find(|r| r.role == SpineRole::PlumbingDrawer)
            .expect("open plumbing drawer");
        let raw_orders = find(SpineRole::Asset, "raw_orders");
        let summary = find(SpineRole::Asset, "orders_summary");

        assert_eq!(orders.lanes.node, Some(0));
        assert_eq!(orders.lanes.to_below, vec![0]);
        assert_eq!(drawer.lanes.through, vec![0]);
        assert_eq!(raw_orders.lanes.node, None);
        assert_eq!(raw_orders.lanes.through, vec![0]);
        assert!(raw_orders.lanes.from_above.is_empty());
        assert!(raw_orders.lanes.to_below.is_empty());
        assert_eq!(summary.lanes.node, Some(0));
        assert_eq!(summary.lanes.from_above, vec![0]);
    }
}
