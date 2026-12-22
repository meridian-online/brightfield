//! The Protocol spine and outline: data types, lane geometry, model-first
//! join ordering, and the [`ProtocolModel`] methods that build spine and
//! outline rows.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use brightfield_protocol::contract::StepKind;
use brightfield_protocol::contract_graph::{SeamStatus, StepView};
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind, SeamKind, StepId};
use brightfield_protocol::marks::StepMark;
use brightfield_protocol::panel::{kind_label, outline_rows, OutlineRow};
use brightfield_protocol::{collapse_families_except, StepRow};
use brightfield_workbench::subject::RunState;

use crate::spine::{Lanes, SpineFold, SpineState, StepTimes, Timing};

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

    /// The words a node's chips carry, in the order they are drawn — the same
    /// order the spine lists the view rows in.
    ///
    /// The one place the graph's chips and the rail's rows are declared from,
    /// so a third view added to [`Self::ALL`] reaches both.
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
    /// No marker — a caption, a view of a node, a column of a table.
    None,
}

/// Which band of the navigator rail's Protocol pane a row belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpineRole {
    /// A caption naming the band under it.
    Caption,
    /// An asset the Protocol reads or makes.
    Asset,
    /// The step that stands between one asset and the next.
    Step,
    /// One view of the node above it.
    View,
    /// The model step: the joins a Protocol's model makes between its tables,
    /// listed under the tables it joins.
    Model,
    /// The heading the sources with no join are listed under, after the model
    /// step.
    Unjoined,
    /// A pending draft step for an unrecorded grid-footer `where` or `order by`
    /// transformation waiting to be saved with `⌘S`.
    Pending,
}

/// **The joins a Protocol's model makes between its tables**: what the spine
/// leads with ([`ProtocolModel::spine_with_joins`]).
///
/// Read from the model file a Protocol of several sources keeps beside its
/// manifest ([`ModelJoins::read`]). A Protocol with no model file has none,
/// and its spine keeps the outline's order, as one whose model makes no join
/// does.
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

/// The spine with the curves its gutter draws: [`ProtocolModel::spine_with_joins`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spine {
    /// The rows, in the order the pane lists them.
    pub rows: Vec<SpineRow>,
    /// One curve per join between two tables the spine lists: the index in
    /// [`Self::rows`] of the row of the table the join reads from, then of the
    /// table it finds a row in. Empty when the spine keeps the outline's order.
    pub join_curves: Vec<(usize, usize)>,
}

/// One row of the Protocol pane's spine, before anything has drawn it.
///
/// Derived by [`ProtocolModel::spine`], which is where the ordering rule lives:
/// the assets in outline order, each preceded by the step that produces it, and
/// a node's views listed under it — and, on a Protocol whose model joins its
/// tables, each table's rows moved so the joined tables lead
/// ([`ProtocolModel::spine_with_joins`]).
#[derive(Clone, Debug, PartialEq)]
pub struct SpineRow {
    /// What the row is called — an asset's label, a step's name, a view's word.
    pub label: String,
    /// What the row is, in words: `file`, `table`, `dashboard`,
    /// `sql · not run`, `view`. The list draws [`Self::output`] at the row's
    /// trailing end and the state as a mark, so this is the model's account
    /// of the row rather than text the list draws.
    pub kind: String,
    /// How far the row is indented: `0` for an asset or a step, `1` for a view
    /// of the asset above it.
    pub depth: u8,
    /// The marker at the row's leading end.
    pub marker: SpineMarker,
    /// Which band the row belongs to.
    pub role: SpineRole,
    /// Whether this row is the current selection — the cursor fill and its
    /// bar, and never the on-canvas bar.
    pub selected: bool,
    /// The asset a click addresses: the asset itself on an asset row — a
    /// dashboard's own node on a dashboard's row — the node a view belongs to
    /// on a view row, `None` on a step row.
    pub id: Option<AssetId>,
    /// The view a click puts on the canvas, on a view row.
    pub view: Option<NodeView>,
    /// Whether the row is drawn struck through: the step is removed and the
    /// removal not yet saved, on the step's row and the rows of what it makes.
    pub struck: bool,
    /// The step's state, on a step row: the fact [`Self::kind`] spells in
    /// words, as the state the spine's mark draws. `None` on the other rows.
    pub state: Option<SpineState>,
    /// What the row's thing produced: a table's row count, or how many tables
    /// a step that ran made. `None` on a row whose thing a run has not measured.
    pub output: Option<String>,
    /// Measured row count on an asset row when known (used to surface failed-rows
    /// quarantine cues without parsing [`Self::output`]).
    pub row_count: Option<u64>,
    /// When the step ran within the run and how long it took, on a step row
    /// whose record measured it.
    pub timing: Option<Timing>,
    /// The fold control, on a parameterised family's row while it is folded
    /// and on the first row of its members while it is unfolded.
    pub fold: Option<SpineFold>,
    /// Where the row sits in the gutter that draws the graph's edges.
    pub lanes: Lanes,
    /// On a step row, what the step lacks against the open standard and how
    /// to fix it, one sentence per mark ([`StepMark::words`]). The row draws a
    /// warning flag after its name and says these on hover. Empty on a row
    /// that is not a step and on a step that meets the standard.
    pub marks: Vec<String>,
    /// The words the list draws for the row's name, when they are not
    /// [`Self::label`].
    ///
    /// Used in two cases:
    /// - A step row whose name is the name of the table it makes, as a typed
    ///   SQL step's is, draws the step's kind (`sql`), the way the load step
    ///   reads `load` above its table, so the step and its table do not read
    ///   as one name listed twice.
    /// - A file row whose label starts with `./` (the prefix a manifest adds
    ///   to mark a path-like `depends_on` entry) drops that leading `./` for
    ///   display so long file names fit the navigator rail without spending
    ///   two characters on syntax.
    ///
    /// [`Self::label`] stays the step's or asset's own name, which is what
    /// identifies it.
    pub shown: Option<String>,
}

/// Core identity and display fields for constructing a [`SpineRow`] before
/// run state, output, timing, fold, and lane geometry are attached.
struct PlainSpineRow {
    label: String,
    kind: String,
    depth: u8,
    marker: SpineMarker,
    role: SpineRole,
    selected: bool,
    id: Option<AssetId>,
    view: Option<NodeView>,
    struck: bool,
}

impl SpineRow {
    /// The words the list draws for the row's name.
    #[must_use]
    pub fn shown(&self) -> &str {
        self.shown.as_deref().unwrap_or(&self.label)
    }

    /// A row with no state, output, timing, fold or lanes, which the spine
    /// fills in afterwards where they apply.
    fn plain(row: PlainSpineRow) -> Self {
        Self {
            label: row.label,
            kind: row.kind,
            depth: row.depth,
            marker: row.marker,
            role: row.role,
            selected: row.selected,
            id: row.id,
            view: row.view,
            struck: row.struck,
            state: None,
            output: None,
            row_count: None,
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

/// `n` rows, written as a spine row's output: `1 row`, `19,028 rows`.
pub(super) fn rows_output(n: u64) -> String {
    if n == 1 {
        "1 row".to_string()
    } else {
        format!("{} rows", crate::column_header::thousands(n))
    }
}

/// Fill in the gutter's lanes for `rows`, the spine of `graph`.
///
/// Each asset row, step row and the model step's row is a node. A step row stands above the
/// asset it makes, so an edge runs from each asset to the step row of an asset
/// made from it, and from each step row down to its asset; an asset with no
/// step row of its own is reached directly.
fn fill_lanes(graph: &AssetGraph, rows: &mut [SpineRow]) {
    let mut asset_row: BTreeMap<&AssetId, usize> = BTreeMap::new();
    for (at, row) in rows.iter().enumerate() {
        if row.role == SpineRole::Asset {
            if let Some(id) = &row.id {
                asset_row.entry(id).or_insert(at);
            }
        }
    }
    let step_row = |at: usize| {
        if at == 0 || rows[at - 1].role != SpineRole::Step {
            return None;
        }
        let produces_asset = rows[at]
            .id
            .as_ref()
            .and_then(|id| graph.nodes.get(id))
            .is_some_and(|node| node.step.as_deref() == Some(rows[at - 1].label.as_str()));
        produces_asset.then_some(at - 1)
    };
    let mut edges: Vec<(usize, usize)> = Vec::new();
    for &at in asset_row.values() {
        if let Some(step) = step_row(at) {
            edges.push((step, at));
        }
    }
    for edge in &graph.edges {
        let (Some(&from), Some(&to)) = (asset_row.get(&edge.from), asset_row.get(&edge.to)) else {
            continue;
        };
        edges.push((from, step_row(to).unwrap_or(to)));
    }
    let nodes: Vec<Option<usize>> = rows
        .iter()
        .enumerate()
        .map(|(at, row)| {
            matches!(
                row.role,
                SpineRole::Asset | SpineRole::Step | SpineRole::Model
            )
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
///
/// Wider than the separator a step row's kind uses, because a caption is read
/// as a set of fields rather than as a phrase — the space is what makes the
/// band's name and its count read as two things rather than as one run-on line.
const CAPTION_SEPARATOR: &str = "   \u{b7}   ";

/// The nodes of `graph` a grid can list — each tabular node, in id order.
///
/// Where the spine's view rows and the graph's view chips are both declared
/// from, so a node that has a `grid` row has a `grid` chip and the other way
/// round.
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

/// The first clause of the heading the sources with no join are listed under.
pub const UNJOINED_HEADING: &str = "NO JOIN";

/// One asset's rows on the spine, before [`model_first`] orders them: the step
/// that produced it, the asset's own row, and its views.
struct SpineUnit {
    /// The asset.
    node: AssetId,
    /// What the asset's own row is called.
    label: String,
    /// Whether the asset is a table, as each of a model's tables is.
    tabular: bool,
    /// Where the asset's own row is in [`Self::rows`].
    at: usize,
    /// The rows, in the order the spine lists them.
    rows: Vec<SpineRow>,
}

/// Build a pending draft [`SpineRow`] for an unrecorded grid-footer filter or
/// sort, carrying its tooltip in `marks` and `unsaved` as its trailing output.
pub(crate) fn pending_step_row(pending: &crate::spine::PendingSpineStep) -> SpineRow {
    let mut row = SpineRow::plain(PlainSpineRow {
        label: pending.label().to_string(),
        kind: format!("pending \u{b7} {}", pending.summary),
        depth: 0,
        marker: SpineMarker::Unrecorded,
        role: SpineRole::Pending,
        selected: false,
        id: None,
        view: None,
        struck: false,
    });
    row.shown = Some(pending.summary.clone());
    row.output = Some("unsaved".to_string());
    row.marks = vec![pending.tooltip()];
    row
}

/// Splice a [`SpineRole::Pending`] draft row into `spine` immediately beneath
/// `pending.parent_table`'s unit (after its asset row, any view rows, and any
/// earlier pending rows), inheriting that table's gutter lane so a dashed
/// connector leads into it, and shifting any downstream `join_curves` row
/// indices to stay aligned.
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
        row.lanes.node = Some(parent_lane);
        row.lanes.from_above.push(parent_lane);
        let mut after = idx + 1;
        while after < spine.rows.len()
            && matches!(spine.rows[after].role, SpineRole::View | SpineRole::Pending)
        {
            if !spine.rows[after].lanes.through.contains(&parent_lane) {
                spine.rows[after].lanes.through.push(parent_lane);
            }
            after += 1;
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
    for (from, to) in &mut spine.join_curves {
        if *from >= insert_at {
            *from += 1;
        }
        if *to >= insert_at {
            *to += 1;
        }
    }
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

/// Mark spine step rows whose in-memory SQL buffer holds unsaved edits.
pub(crate) fn with_dirty_steps(mut spine: Spine, dirty: &BTreeSet<StepId>) -> Spine {
    if dirty.is_empty() {
        return spine;
    }
    for row in &mut spine.rows {
        if row.role == SpineRole::Step && dirty.contains(&row.label) {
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
        depth: 0,
        // The model is in its file from the moment a join is made, so it is
        // drawn as a thing that is there.
        marker: SpineMarker::Filled,
        role: SpineRole::Model,
        selected: false,
        id: None,
        view: None,
        struck: false,
    });
    row.output = Some(counted(joins, "join"));
    row
}

/// The heading over the sources with no join: how many there are.
fn unjoined_row(sources: usize) -> SpineRow {
    SpineRow::plain(PlainSpineRow {
        label: caption(&[UNJOINED_HEADING, &counted(sources, "source")]),
        kind: String::new(),
        depth: 0,
        marker: SpineMarker::None,
        role: SpineRole::Unjoined,
        selected: false,
        id: None,
        view: None,
        struck: false,
    })
}

/// The tables `joins` joins, in the order the spine leads with them: breadth
/// first from the table with the most joins, ties broken by name, each table's
/// neighbours in name order, and again from the next such table for a group
/// joined to none of the tables already listed.
fn join_order<'a>(joins: &[(&'a str, &'a str)]) -> Vec<&'a str> {
    let mut degree: BTreeMap<&'a str, usize> = BTreeMap::new();
    let mut next: BTreeMap<&'a str, BTreeSet<&'a str>> = BTreeMap::new();
    for &(from, to) in joins {
        *degree.entry(from).or_default() += 1;
        *degree.entry(to).or_default() += 1;
        next.entry(from).or_default().insert(to);
        next.entry(to).or_default().insert(from);
    }
    let mut order = Vec::with_capacity(degree.len());
    let mut seen: BTreeSet<&'a str> = BTreeSet::new();
    while let Some(start) = degree
        .iter()
        .filter(|(table, _)| !seen.contains(*table))
        .max_by(|(a, da), (b, db)| da.cmp(db).then(b.cmp(a)))
        .map(|(table, _)| *table)
    {
        seen.insert(start);
        let mut queue = std::collections::VecDeque::from([start]);
        while let Some(table) = queue.pop_front() {
            order.push(table);
            for &neighbour in next.get(table).into_iter().flatten() {
                if seen.insert(neighbour) {
                    queue.push_back(neighbour);
                }
            }
        }
    }
    order
}

/// `node` and every asset of `parents` it is made from.
fn lineage<'a>(
    parents: &BTreeMap<&'a AssetId, Vec<&'a AssetId>>,
    node: &'a AssetId,
) -> BTreeSet<&'a AssetId> {
    let mut seen = BTreeSet::from([node]);
    let mut stack = vec![node];
    while let Some(at) = stack.pop() {
        for &parent in parents.get(at).into_iter().flatten() {
            if seen.insert(parent) {
                stack.push(parent);
            }
        }
    }
    seen
}

/// The spine of `units`, led by the tables `model` joins: the order
/// [`ProtocolModel::spine_with_joins`] gives, and the reasons for it.
fn model_first(graph: &AssetGraph, units: Vec<SpineUnit>, model: &ModelJoins) -> Spine {
    // The unit of each of the model's tables the spine lists.
    let table_unit: BTreeMap<&str, usize> = model
        .tables
        .iter()
        .filter_map(|table| {
            units
                .iter()
                .position(|u| u.tabular && u.label == *table)
                .map(|at| (table.as_str(), at))
        })
        .collect();
    let joins: Vec<(&str, &str)> = model
        .joins
        .iter()
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .filter(|(from, to)| {
            from != to && table_unit.contains_key(from) && table_unit.contains_key(to)
        })
        .collect();
    if joins.is_empty() {
        return Spine {
            rows: units.into_iter().flat_map(|u| u.rows).collect(),
            join_curves: Vec::new(),
        };
    }
    let joined = join_order(&joins);
    let mut loose: Vec<(usize, &str)> = table_unit
        .iter()
        .filter(|(table, _)| !joined.contains(*table))
        .map(|(table, &at)| (at, *table))
        .collect();
    loose.sort_unstable();
    let blocks: Vec<&str> = joined
        .iter()
        .copied()
        .chain(loose.iter().map(|&(_, table)| table))
        .collect();

    // Where each unit goes, as a rank in the order the spine lists them: each
    // joined table's own rows first, then the rows after the model step, then
    // each source with no join, then the rows that read one of those.
    let after_model = joined.len();
    let rank_of_block = |block: usize| {
        if block < after_model {
            block
        } else {
            block + 1
        }
    };
    let last = blocks.len() + 1;
    let ranks: Vec<usize> = {
        let mut parents: BTreeMap<&AssetId, Vec<&AssetId>> = BTreeMap::new();
        for edge in &graph.edges {
            parents.entry(&edge.to).or_default().push(&edge.from);
        }
        let unit_of: BTreeMap<&AssetId, usize> = units
            .iter()
            .enumerate()
            .map(|(at, u)| (&u.node, at))
            .collect();
        let mut ranks: Vec<Option<usize>> = vec![None; units.len()];
        // A table's own rows: what it is made from, the first table listed
        // taking an asset two are made from.
        for (block, table) in blocks.iter().enumerate() {
            for node in lineage(&parents, &units[table_unit[table]].node) {
                if let Some(&at) = unit_of.get(node) {
                    ranks[at].get_or_insert(rank_of_block(block));
                }
            }
        }
        let tables: BTreeSet<&AssetId> = table_unit.values().map(|&at| &units[at].node).collect();
        // The rest, in the outline's order, which lists what an asset is made
        // from before it, so each one's ancestors are placed already.
        for at in 0..units.len() {
            if ranks[at].is_some() {
                continue;
            }
            let node = &units[at].node;
            let ancestors: Vec<&AssetId> = lineage(&parents, node)
                .into_iter()
                .filter(|a| *a != node)
                .collect();
            let highest = ancestors
                .iter()
                .filter_map(|a| unit_of.get(a).and_then(|&u| ranks[u]))
                .max();
            let rank = if ancestors.iter().any(|a| tables.contains(a)) {
                // Made from a table of the model: after the model step, or
                // after every source with no join when it reads one of those.
                match highest.map_or(after_model, |h| h.max(after_model)) {
                    rank if rank > after_model && rank < last => last,
                    rank => rank,
                }
            } else {
                // Made beside a table from what that table is made from, such
                // as the failed-rows table: with those rows.
                highest.unwrap_or(after_model)
            };
            ranks[at] = Some(rank);
        }
        ranks
            .into_iter()
            .map(|r| r.unwrap_or(after_model))
            .collect()
    };

    let table_of: BTreeMap<usize, &str> = table_unit.iter().map(|(t, &at)| (at, *t)).collect();
    let mut placed: Vec<Vec<(usize, SpineUnit)>> = (0..=last).map(|_| Vec::new()).collect();
    for (at, unit) in units.into_iter().enumerate() {
        placed[ranks[at]].push((at, unit));
    }
    let mut rows: Vec<SpineRow> = Vec::new();
    let mut table_row: BTreeMap<&str, usize> = BTreeMap::new();
    for (rank, group) in placed.into_iter().enumerate() {
        if rank == after_model {
            rows.push(model_step_row(joins.len()));
        }
        if rank == after_model + 1 && !loose.is_empty() {
            rows.push(unjoined_row(loose.len()));
        }
        for (at, unit) in group {
            if let Some(table) = table_of.get(&at) {
                table_row.insert(*table, rows.len() + unit.at);
            }
            rows.extend(unit.rows);
        }
    }
    let join_curves = joins
        .iter()
        .map(|(from, to)| (table_row[from], table_row[to]))
        .collect();
    Spine { rows, join_curves }
}

/// `n` and its noun, pluralised — `1 step`, `9 columns`.
pub(super) fn counted(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("{n} {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// What a step is, as a spine row names a step whose own name says nothing the
/// table under it does not: the operation it runs, or `sql`. `None` for a
/// command or a step the graph cannot read, which keep their names.
fn step_kind_name(graph: &AssetGraph, step: &StepId) -> Option<String> {
    match graph.seams.get(step).map(|seam| &seam.kind) {
        Some(SeamKind::Op { name, .. }) => Some(name.clone()),
        Some(SeamKind::Sql { .. }) => Some("sql".to_string()),
        Some(SeamKind::Check { .. }) => Some("check".to_string()),
        Some(SeamKind::Measure { .. }) => Some("measure".to_string()),
        Some(SeamKind::Command | SeamKind::Opaque) | None => None,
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
                // The offline path has no run behind it, so a step here is
                // unrun — and it says the words. An em dash said the same
                // thing in a spelling the status rail, the inspector and
                // `status_word` do not use, so the sheet a reader checks the
                // others against was the one surface spelling it differently.
                status: "not run",
                live_state: None,
                skip_reason: None,
                gate: seam.gate,
            }
        })
        .collect()
}

impl ProtocolModel {
    /// The outline rows in topological order (over the collapsed graph), with
    /// the table's own columns listed under it.
    ///
    /// The columns are spliced here rather than derived by
    /// [`brightfield_protocol::outline_rows`] because they are not in the
    /// graph and must not be: an asset graph is what the *lineage* says, and a
    /// column list is what the *engine measured*. Keeping the second out of
    /// the first is what stops a manifest read off disk growing a column list
    /// no profile stands behind — see [`super::ProtocolInputs::columns`].
    #[must_use]
    pub fn outline(&self) -> Vec<OutlineRow> {
        let rows = outline_rows(&self.graph_collapsed, &self.statuses, self.selected());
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

    /// **The spine**: the Protocol as an ordered list of what it reads, what it
    /// does to it, and what that makes.
    ///
    /// The assets in [`outline_rows`]' order, each preceded by the step that
    /// produces it, and — under each tabular node of a Protocol that holds a
    /// table — that node's views. A step with two produced assets is drawn once
    /// before each of them: the row says *this asset came through this step*,
    /// which is a fact about the pair rather than about the step alone.
    ///
    /// **A dashboard is an asset row, not a view row**: it is a node of the
    /// graph, so it comes out of [`outline_rows`] like the file and the table,
    /// after the table it reads, at the asset depth, with the kind and the
    /// marker any asset carries. A generated dashboard has no producing step,
    /// so no step row stands above it and it reads as existing — Brightfield
    /// composed it when the file opened.
    ///
    /// **Views are listed where the Protocol holds a table**, because a
    /// view is something the canvas can hold, and a Protocol read from a
    /// manifest gives its canvas to its graph: `graph_takes_the_canvas` answers
    /// the graph while no chart is open. A `grid` row there would be a row
    /// whose click the next frame's reconciliation takes back.
    ///
    /// For Protocols not opened through arc's reading, the order is the
    /// outline's topological order and is not re-derived here: the rail, the
    /// canvas and the render proof read one topological order. A Protocol opened through
    /// [`super::load_protocol_through_arc`] instead orders units by manifest step
    /// index so steps with no data declaration, in-place changes, and shared
    /// targets stay in the Protocol's run order. A Protocol whose model joins
    /// its tables moves each table's rows as a whole, and keeps that order
    /// inside each: see [`ProtocolModel::spine_with_joins`].
    #[must_use]
    pub fn spine(&self) -> Vec<SpineRow> {
        self.spine_with_joins().rows
    }

    /// **The spine, led by the model**: on a Protocol whose model joins its
    /// tables ([`ModelJoins`]), the joined tables come first, each followed by
    /// the tables it joins, then the model step, then the sources with no join
    /// under a heading; with one curve in the gutter per join.
    ///
    /// The joined tables are read breadth first from the table with the most
    /// joins, ties broken by name, and each table's neighbours in name order;
    /// a second group of joined tables, joined to none of the first, follows
    /// from its own table with the most joins. The sources with no join keep
    /// the outline's order among themselves.
    ///
    /// **A table moves with every row that is its own**: the asset rows it is
    /// made from, each with the step above it, and the rows made beside it from
    /// those, such as the failed-rows table, so the file, its load and the
    /// table read down together as they do on a Protocol of one source. An
    /// asset two tables are made from, such as a workbook two sheets are read
    /// out of, goes with the first of them the spine lists, so it still stands
    /// above both. An asset made from a table of the model stands after the
    /// model step, or after the sources with no join when it reads one of those,
    /// so no row stands above an asset it is made from.
    ///
    /// A Protocol with no model, or a model that joins no two tables the spine
    /// lists, keeps the outline's order (or manifest run order when opened
    /// through [`super::load_protocol_through_arc`]), with no model step, heading or
    /// curve.
    #[must_use]
    pub fn spine_with_joins(&self) -> Spine {
        let graph = self.spine_graph();
        let units = self.spine_units(&graph);
        let mut spine = match self.model_joins.as_ref() {
            Some(model) => model_first(&graph, units, model),
            None => Spine {
                rows: units.into_iter().flat_map(|unit| unit.rows).collect(),
                join_curves: Vec::new(),
            },
        };
        fill_lanes(&graph, &mut spine.rows);
        // An unfolded family carries its control on the first row of its
        // members, so the family folds again from where it opened.
        if !self.spine_expanded.is_empty() {
            for family in brightfield_protocol::families(&self.graph_full) {
                if !self.spine_expanded.contains(&family.id) {
                    continue;
                }
                if let Some(row) = spine
                    .rows
                    .iter_mut()
                    .find(|row| row.role == SpineRole::Step && family.members.contains(&row.label))
                {
                    row.fold = Some(SpineFold {
                        family: family.id,
                        folded: false,
                        members: family.count,
                    });
                }
            }
        }
        spine
    }

    /// The graph the spine lists: the collapsed graph, with each family the
    /// spine has unfolded ([`Self::toggle_spine_fold`]) listed by its members.
    ///
    /// A family the collapsed graph keeps open, as a model built with its
    /// collapsed graph set to the full one keeps every family, stays open.
    pub(super) fn spine_graph(&self) -> std::borrow::Cow<'_, AssetGraph> {
        if self.spine_expanded.is_empty() {
            return std::borrow::Cow::Borrowed(&self.graph_collapsed);
        }
        let mut open = self.spine_expanded.clone();
        open.extend(
            brightfield_protocol::families(&self.graph_full)
                .into_iter()
                .map(|family| family.id)
                .filter(|id| !self.graph_collapsed.nodes.contains_key(id)),
        );
        std::borrow::Cow::Owned(collapse_families_except(&self.graph_full, &open))
    }

    /// Replace the cached join quality warning marks shown on committed join
    /// Spine rows.
    pub fn set_join_warnings(&mut self, warnings: BTreeMap<StepId, String>) {
        self.join_warnings = warnings;
    }

    /// The families the spine lists unfolded, by their tiles' ids.
    #[must_use]
    pub fn spine_expanded(&self) -> &BTreeSet<AssetId> {
        &self.spine_expanded
    }

    /// Fold the family whose tile is `family` on the spine if it is unfolded,
    /// and unfold it if it is folded. The canvas keeps its own fold.
    pub fn toggle_spine_fold(&mut self, family: &str) {
        if !self.spine_expanded.remove(family) {
            self.spine_expanded.insert(family.to_string());
        }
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
        // A step made from typed SQL is in no run's record yet.
        let state = if typed.is_some() {
            SpineState::NotRun
        } else {
            crate::spine::spine_state(status, effective)
        };
        // A step whose file the system refused says so, over whatever its last run recorded:
        // that run read a file this one cannot.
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
                // A stale step took the arm above, so this one is not.
                step_status_word(
                    status,
                    self.steps.get(step).and_then(StepView::skip_reason_kind),
                    false,
                ),
                SpineMarker::Hollow,
            ),
        };
        // What a step that ran made: how many tables.
        let made = graph
            .nodes
            .values()
            .filter(|n| n.step.as_ref() == Some(step) && n.kind.is_tabular())
            .count();
        // A check or measure is read from its manifest as SQL; the record
        // says which it is.
        let kind_word = match self.steps.get(step).map(|s| s.kind) {
            Some(StepKind::Check) => "check",
            Some(StepKind::Measure) => "measure",
            _ => seam_kind_word(graph, step),
        };
        let mut step_row = SpineRow::plain(PlainSpineRow {
            label: step.clone(),
            kind: format!("{kind_word} \u{b7} {word}"),
            depth: 0,
            marker,
            role: SpineRole::Step,
            selected: self.picked_step().is_some_and(|p| p == step),
            id: None,
            view: None,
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
        // A step named as the table it makes is drawn by its kind, so the two
        // rows do not read as one name listed twice.
        let names_its_table = graph
            .nodes
            .values()
            .any(|n| n.step.as_ref() == Some(step) && n.kind.is_tabular() && n.label == *step);
        if names_its_table {
            step_row.shown = step_kind_name(graph, step);
        }
        // A step made from typed SQL says so where a step that ran says
        // what it made, since its mark alone reads as any step not run.
        // A check makes no table, so it says how it fared, and a measure how
        // many numbers it took.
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
            (state == SpineState::Ok && made > 0).then(|| counted(made, "table"))
        };
        step_row.timing = timings.get(step).cloned();
        step_row
    }

    /// The spine's rows of `graph` in the outline's order, one [`SpineUnit`]
    /// per asset, or in manifest run order with step-only units for steps that
    /// own no asset node when opened through [`super::load_protocol_through_arc`].
    fn spine_units(&self, graph: &AssetGraph) -> Vec<SpineUnit> {
        let timings = self.spine_timings();
        let assets = outline_rows(graph, &self.statuses, self.selected());
        let mut units = Vec::with_capacity(assets.len());
        let mut listed_steps: BTreeSet<StepId> = BTreeSet::new();
        for row in assets {
            let mut rows = Vec::with_capacity(2 + NodeView::ALL.len());
            let node = graph.nodes.get(&row.id);
            // **`step` means "produced by" except on a `Source` node**, which
            // `a_manifest_of_many_steps_puts_each_step_above_the_asset_it_produced`
            // holds by walking the crosswalk's own rows. On a source node it
            // names the step that FETCHES FROM that host —
            // `build_graph` hangs the fetch's own name on the URL it reads — so
            // a step row above a source would draw the lineage backwards: the
            // step is downstream of the host, not upstream of it.
            let step = node
                .and_then(|n| n.step.as_ref())
                .filter(|_| row.kind != AssetKind::Source);
            // The step that keeps the values that did not cast, and the table it makes, are
            // listed only once that table holds rows: until a value fails they are a pair of rows
            // on every Protocol made from a file that say nothing. The Protocol and its run are
            // unchanged; this is only what the spine lists.
            //
            // Left off only while the table is known to hold no rows: the step has not run, or
            // its run recorded the table empty. A step that failed is listed with its failure,
            // and one skipped as current is judged by the row count its record carries, which
            // arc measures for a skipped step's table too.
            let known_empty = match self.assets.get(&row.id) {
                None => true,
                Some(meta) => meta.row_count == Some(0),
            };
            if step.is_some_and(|step| crate::own_files::is_failed_rows(step, &row.label))
                && !matches!(row.status, SeamStatus::Failed | SeamStatus::Running)
                && known_empty
            {
                continue;
            }
            let typed = step.and_then(|step| self.typed.get(step));
            let struck = step.is_some_and(|step| self.removing.contains(step));
            if let Some(step) = step {
                listed_steps.insert(step.clone());
                rows.push(self.make_step_row(graph, &timings, step, row.status, typed, struck));
            }
            let exists = match row.kind {
                // A family tile stands for the assets a collapse absorbed. It
                // is not one of them and nothing materialises it, so it is
                // never a thing that is there.
                AssetKind::Family => false,
                // A host the run reads from: an external input, and the
                // Protocol has it before the first step runs.
                AssetKind::Source => true,
                // A bound report exists whenever its Markdown file parsed
                // cleanly; a parse/read issue renders it hollow with a flag.
                AssetKind::Report => node.is_some_and(|n| n.issue.is_none()),
                // Everything else exists when nothing in this Protocol
                // produces it — an input off disk — or when a run recorded it
                // materialised, or left it in place by skipping its step as
                // current.
                _ => {
                    step.is_none()
                        || self
                            .assets
                            .get(&row.id)
                            .is_some_and(|meta| meta.materialized || meta.in_place)
                }
            };
            let (kind, marker) = match typed {
                Some(Some(rows)) => (
                    format!(
                        "{} \u{b7} {} rows",
                        kind_label(row.kind),
                        crate::column_header::thousands(*rows)
                    ),
                    SpineMarker::Unrecorded,
                ),
                Some(None) => (kind_label(row.kind).to_string(), SpineMarker::Unrecorded),
                None if exists => (kind_label(row.kind).to_string(), SpineMarker::Filled),
                None => (kind_label(row.kind).to_string(), SpineMarker::Hollow),
            };
            let at = rows.len();
            let mut asset_row = SpineRow::plain(PlainSpineRow {
                label: row.label.clone(),
                kind,
                depth: 0,
                marker,
                role: SpineRole::Asset,
                selected: row.selected,
                id: Some(row.id.clone()),
                view: None,
                struck,
            });
            if row.kind == AssetKind::File {
                asset_row.shown = file_row_shown(&row.label, &self.written_paths, &self.home);
            }
            if row.kind == AssetKind::Report {
                asset_row.output = Some(kind_label(AssetKind::Report).to_string());
                if let Some(issue) = node.and_then(|n| n.issue.as_ref()) {
                    asset_row.marks.push(issue.clone());
                }
            } else {
                let rows_measured = match typed {
                    Some(typed_rows) => *typed_rows,
                    None => self.assets.get(&row.id).and_then(|meta| meta.row_count),
                };
                asset_row.row_count = rows_measured;
                asset_row.output = rows_measured.map(rows_output);
            }
            if row.kind == AssetKind::Family {
                asset_row.fold = Some(SpineFold {
                    family: row.id.clone(),
                    folded: true,
                    members: node.and_then(|n| n.family_count).unwrap_or(0),
                });
            }
            rows.push(asset_row);
            units.push(SpineUnit {
                node: row.id,
                label: row.label,
                tabular: row.kind.is_tabular(),
                at,
                rows,
            });
        }
        // On a Protocol opened through arc's reading, manifest steps (including
        // write-nothing and gate steps such as `finetype_validate`, steps that
        // change an existing asset via upsert/update, and earlier creators of a
        // shared asset that own no asset node of their own) appear in the spine
        // in manifest run order
        // (`write_nothing_operator_step_overlays_step_only_row_without_bogus_table_node`).
        if self.reading.is_some() {
            let family_nodes: BTreeSet<&AssetId> = graph
                .nodes
                .iter()
                .filter(|(_, n)| n.kind == AssetKind::Family)
                .map(|(id, _)| id)
                .collect();
            for seam in graph.seams.values() {
                if listed_steps.contains(&seam.step) || family_nodes.contains(&seam.step) {
                    continue;
                }
                let status = self
                    .statuses
                    .get(&seam.step)
                    .copied()
                    .unwrap_or(SeamStatus::NotRun);
                let typed = self.typed.get(&seam.step);
                let struck = self.removing.contains(&seam.step);
                let step_row =
                    self.make_step_row(graph, &timings, &seam.step, status, typed, struck);
                units.push(SpineUnit {
                    node: format!("step-only.{}", seam.step),
                    label: seam.step.clone(),
                    tabular: false,
                    at: 0,
                    rows: vec![step_row],
                });
            }
            let unit_key = |unit: &SpineUnit, pos: usize| -> (usize, u8, usize) {
                if let Some(step_name) = unit
                    .rows
                    .iter()
                    .find(|r| r.role == SpineRole::Step)
                    .map(|r| &r.label)
                {
                    let idx = graph.seams.get(step_name).map_or(usize::MAX, |s| s.index);
                    return (idx, 1, pos);
                }
                if let Some(node) = graph.nodes.get(&unit.node) {
                    if node.kind == AssetKind::Family {
                        let idx = graph.seams.get(&node.id).map_or(usize::MAX, |s| s.index);
                        return (idx, 1, pos);
                    }
                    // External input asset: place just before the earliest step that reads it.
                    let first_consumer = graph
                        .edges
                        .iter()
                        .filter(|e| e.from == unit.node && e.to != unit.node)
                        .filter_map(|e| e.via.as_ref().and_then(|v| graph.seams.get(v)))
                        .map(|s| s.index)
                        .min();
                    if let Some(idx) = first_consumer {
                        return (idx, 0, pos);
                    }
                    // Uncreated asset modified in place (e.g. change before create): place after
                    // the earliest step that writes to it.
                    let first_writer = graph
                        .edges
                        .iter()
                        .filter(|e| e.to == unit.node)
                        .filter_map(|e| e.via.as_ref().and_then(|v| graph.seams.get(v)))
                        .map(|s| s.index)
                        .min();
                    if let Some(idx) = first_writer {
                        return (idx, 2, pos);
                    }
                }
                (usize::MAX, 0, pos)
            };
            let mut indexed: Vec<(usize, SpineUnit)> = units.into_iter().enumerate().collect();
            indexed.sort_by_key(|(pos, unit)| unit_key(unit, *pos));
            units = indexed.into_iter().map(|(_, unit)| unit).collect();
        } else {
            // A `check:` step or a write-nothing `op:` step (such as
            // `finetype_validate`) makes no asset node, so it is not among the
            // outline's asset rows; list it as a step-only row in manifest
            // order so the spine shows kept and recorded checks and operator
            // steps on a data-file Protocol too (without altering offline
            // manifest baselines where `self.source` is absent and nothing is
            // typed).
            let mut step_only: Vec<_> = graph
                .seams
                .values()
                .filter(|seam| {
                    !listed_steps.contains(&seam.step)
                        && (matches!(seam.kind, SeamKind::Check { .. } | SeamKind::Measure { .. })
                            || (matches!(seam.kind, SeamKind::Op { .. })
                                && (self.typed.contains_key(&seam.step) || self.source.is_some())))
                })
                .collect();
            step_only.sort_by_key(|seam| seam.index);
            for seam in step_only {
                let status = self
                    .statuses
                    .get(&seam.step)
                    .copied()
                    .unwrap_or(SeamStatus::NotRun);
                let typed = self.typed.get(&seam.step);
                let struck = self.removing.contains(&seam.step);
                let step_row =
                    self.make_step_row(graph, &timings, &seam.step, status, typed, struck);
                units.push(SpineUnit {
                    node: format!("step-only.{}", seam.step),
                    label: seam.step.clone(),
                    tabular: false,
                    at: 0,
                    rows: vec![step_row],
                });
            }
        }
        units
    }

    /// How many distinct steps the spine lists — the count
    /// [`ProtocolModel::spine_caption`] and the graph canvas head's
    /// [`ProtocolModel::graph_counts`] both draw from, so a step named once in
    /// two places is counted the same way twice.
    ///
    /// Counted over the spine's own step rows, deduplicated by step name, so
    /// the count answers for the list under it rather than for a step map the
    /// collapsed graph may not draw every member of.
    #[must_use]
    pub fn step_count(&self) -> usize {
        let steps: BTreeSet<String> = self
            .spine()
            .into_iter()
            .filter(|row| row.role == SpineRole::Step)
            .map(|row| row.label)
            .collect();
        steps.len()
    }

    /// How many nodes the collapsed graph draws — the graph canvas head's
    /// other count.
    ///
    /// `graph_collapsed`, not [`ProtocolModel::displayed_graph`]:
    /// [`ProtocolModel::spine`] reads `graph_collapsed` too, so this agrees
    /// with the `SPINE` caption beneath it on a fresh boot, and the two part
    /// ways after a drill or a family unfold this band does not follow.
    /// Counts the tiles the canvas draws, not the assets the manifest
    /// declares — a `Family` tile stands for however many instances it
    /// collapsed and counts once.
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.graph_collapsed.nodes.len()
    }

    /// The graph canvas head's trailing counts when the graph holds the canvas:
    /// `<n> nodes \u{b7} <m> step(s)`, singular or plural read off the graph
    /// rather than typed at the call site.
    #[must_use]
    pub fn graph_counts(&self) -> String {
        format!(
            "{} \u{b7} {}",
            counted(self.node_count(), "node"),
            counted(self.step_count(), "step")
        )
    }

    /// The spine's caption: how many **steps** the spine lists.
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
    fn with_pending_step_shifts_downstream_join_curves() {
        use super::{with_pending_step, PlainSpineRow, Spine, SpineMarker, SpineRow};
        use crate::spine::{PendingSpineStep, PendingStepKind};

        let mut table_a = SpineRow::plain(PlainSpineRow {
            label: "orders".to_string(),
            kind: "table".to_string(),
            depth: 0,
            marker: SpineMarker::Filled,
            role: SpineRole::Asset,
            selected: false,
            id: Some("asset.orders".to_string()),
            view: None,
            struck: false,
        });
        table_a.lanes.node = Some(0);
        let mut table_b = SpineRow::plain(PlainSpineRow {
            label: "customers".to_string(),
            kind: "table".to_string(),
            depth: 0,
            marker: SpineMarker::Filled,
            role: SpineRole::Asset,
            selected: false,
            id: Some("asset.customers".to_string()),
            view: None,
            struck: false,
        });
        table_b.lanes.from_above = vec![0];
        let spine = Spine {
            rows: vec![table_a, table_b],
            join_curves: vec![(0, 1)],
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
        assert_eq!(next.join_curves, vec![(0, 2)]);
    }
}
