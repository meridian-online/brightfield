//! **The spine's facts**: what each row of the navigator's spine knows before
//! anything draws it.
//!
//! Each step row carries one of five states, what it produced, when it ran
//! within the run and for how long, and where it sits in the graph's gutter.
//! [`crate::protocol::ProtocolModel::spine`] fills them in; this module holds
//! the rules that compute them, so each rule is tested on its own.

use std::collections::BTreeMap;

use brightfield_protocol::contract_graph::SeamStatus;
use brightfield_protocol::graph::{AssetId, StepId};
use brightfield_workbench::subject::RunState;

use crate::protocol::NodeView;
use crate::window::CanvasHolds;

/// The three widths the navigator's spine cycles through.
///
/// - [`SpineWidth::Thin`] is the collapsed extent (and the opening width for
///   raw single-file drops): a column of state marks, one per step, with the
///   focused step marked.
/// - [`SpineWidth::List`] is the default expanded width (and the opening width
///   for multi-step and authored Protocols): open places above the list of
///   steps, tables and views.
/// - [`SpineWidth::Graph`] is the wide extent: open places above the asset
///   DAG drawn inside the rail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpineWidth {
    /// A column of step state marks in the collapsed extent.
    Thin,
    /// The step and table list (the default expanded width).
    #[default]
    List,
    /// The asset DAG in the rail.
    Graph,
}

impl SpineWidth {
    /// The next width in the cycle: `Thin -> List -> Graph -> Thin`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Thin => Self::List,
            Self::List => Self::Graph,
            Self::Graph => Self::Thin,
        }
    }

    /// The state suffix that gives each width its own panel id, so egui keeps
    /// each width's dragged extent apart from the others.
    #[must_use]
    pub const fn panel_state(self) -> &'static str {
        match self {
            Self::Thin => "thin",
            Self::List => "list",
            Self::Graph => "graph",
        }
    }
}

/// The state a step row shows.
///
/// Five, as the spine's marks have five. A skip is not a state of its own: a
/// skip the record proves current reads as [`SpineState::Ok`], and one it does
/// not prove reads as [`SpineState::NotRun`], because the data behind it is not
/// known to be there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpineState {
    /// No run has made this step's data, or none that can be vouched for.
    NotRun,
    /// The step is running now.
    Running,
    /// The step's data is current: it ran to success, or it was skipped as
    /// current.
    Ok,
    /// The step's last run failed.
    Failed,
    /// The step's data was made before a change to it or to a step above it.
    Stale,
}

/// Which unrecorded exploratory move a [`PendingSpineStep`] stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingStepKind {
    /// An unrecorded `where` filter in the grid footer.
    Filter,
    /// An unrecorded `order by` sort in the grid footer.
    Sort,
    /// Both an unrecorded `where` filter and an unrecorded `order by` sort.
    FilterAndSort,
    /// An uncommitted kept step (such as `Summarise rows` or typed SQL).
    Step,
    /// An uncommitted chart tweak or picked draft chart.
    ChartTweak,
}

/// An unrecorded grid-footer transformation (`where` and/or `order by`)
/// rendered as a dashed pending draft step on the Protocol spine until Save
/// records it or the explorer clears it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingSpineStep {
    /// Whether the pending draft is a filter, a sort, or both.
    pub kind: PendingStepKind,
    /// Short human-readable summary of the pending transformation
    /// (for example `filter iata = '\N'` or `sort house_age DESC`).
    pub summary: String,
    /// Name of the table the pending transformation reads from.
    pub parent_table: String,
}

impl PendingSpineStep {
    /// Derive a pending draft step from unrecorded grid-footer `where` and
    /// `order by` clauses. Returns `None` when both clauses are absent or blank.
    #[must_use]
    pub fn from_grid_view(
        condition: Option<&str>,
        order: Option<&str>,
        parent_table: impl Into<String>,
    ) -> Option<Self> {
        let cond = condition.map(str::trim).filter(|s| !s.is_empty());
        let ord = order.map(str::trim).filter(|s| !s.is_empty());
        let (kind, summary) = match (cond, ord) {
            (Some(c), Some(o)) => (
                PendingStepKind::FilterAndSort,
                format!("filter {c} \u{b7} sort {o}"),
            ),
            (Some(c), None) => (PendingStepKind::Filter, format!("filter {c}")),
            (None, Some(o)) => (PendingStepKind::Sort, format!("sort {o}")),
            (None, None) => return None,
        };
        Some(Self {
            kind,
            summary,
            parent_table: parent_table.into(),
        })
    }

    /// Short row label for the pending draft step in List width.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self.kind {
            PendingStepKind::Filter => "filter",
            PendingStepKind::Sort => "sort",
            PendingStepKind::FilterAndSort => "filter \u{b7} sort",
            PendingStepKind::Step => "step",
            PendingStepKind::ChartTweak => "chart",
        }
    }

    /// Hover tooltip naming the pending move and the Save shortcut.
    #[must_use]
    pub fn tooltip(&self) -> String {
        pending_tooltip(
            &self.summary,
            !matches!(self.kind, PendingStepKind::ChartTweak),
        )
    }
}

/// What a pending row says on hover: `summary`, and the key the registry binds to Save as this
/// host draws it, which saves the step when `step` and the chart's change otherwise. With no key
/// bound to Save it names the command alone.
#[must_use]
pub fn pending_tooltip(summary: &str, step: bool) -> String {
    let what = if step { " step" } else { "" };
    match crate::inspector::command_key("save-protocol") {
        Some(key) => format!("Pending: {summary} \u{b7} Press {key} to save{what}"),
        None => format!("Pending: {summary} \u{b7} Choose Save to save{what}"),
    }
}

/// Companion FineType failed-rows quarantine table for the active table when
/// at least one row failed casting (`failed_rows > 0`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuarantineBadgeInfo {
    /// Name of the companion quarantine table (for example `airports__failed`).
    pub table_name: String,
    /// Number of quarantined rows (`> 0`).
    pub failed_rows: u64,
}

impl QuarantineBadgeInfo {
    /// Label rendered inside the clickable Grid pane header badge.
    #[must_use]
    pub fn label(&self) -> String {
        if self.failed_rows == 1 {
            "1 failed row".to_string()
        } else {
            format!(
                "{} failed rows",
                crate::column_header::thousands(self.failed_rows)
            )
        }
    }

    /// Hover tooltip for the quarantine diamond mark on the thin spine.
    #[must_use]
    pub fn thin_tooltip(&self) -> String {
        let rows = if self.failed_rows == 1 {
            "1 row".to_string()
        } else {
            format!("{} rows", crate::column_header::thousands(self.failed_rows))
        };
        format!("{} \u{b7} {rows}", self.table_name)
    }
}

/// The state a step row shows, from the step's status in the run and the run
/// state its record proves.
///
/// Running and failed are read off the status first, since a step in flight or
/// one that failed is that whatever came before. A stale record wins over a
/// success, because the success was of a step that has changed since.
#[must_use]
pub fn spine_state(seam: SeamStatus, recorded: RunState) -> SpineState {
    match (seam, recorded) {
        (SeamStatus::Running, _) => SpineState::Running,
        (SeamStatus::Failed, _) | (_, RunState::Failed) => SpineState::Failed,
        (_, RunState::StaleOwnEdit | RunState::StaleUpstream) => SpineState::Stale,
        (SeamStatus::Ok, _) => SpineState::Ok,
        (SeamStatus::Skipped, RunState::Fresh) => SpineState::Ok,
        (SeamStatus::Skipped | SeamStatus::NotRun, _) => SpineState::NotRun,
    }
}

/// Where a row sits in the spine's gutter, which draws the graph's edges down
/// the list's leading edge, one vertical lane per edge in flight.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lanes {
    /// The lane this row's node sits on; `None` on a row with no node, such as
    /// a caption or a view.
    pub node: Option<u8>,
    /// The lanes passing this row without stopping, in lane order.
    pub through: Vec<u8>,
    /// The lanes ending at this row's node, from the rows above it that it is
    /// made from, in lane order.
    pub from_above: Vec<u8>,
    /// The lanes leaving this row's node for the rows below that are made from
    /// it, in the order of the rows they reach.
    pub to_below: Vec<u8>,
}

/// A lane's index as the gutter keeps it. A spine wider than 255 lanes draws
/// its outermost lanes on the last one, which no Protocol a person reads comes
/// near.
fn lane(at: usize) -> u8 {
    u8::try_from(at).unwrap_or(u8::MAX)
}

/// The gutter's lanes for a list of `rows` rows.
///
/// `nodes[r]` is the node row `r` stands for, or `None` for a caption or view row;
/// `edges` are `(from, to)` pairs of nodes. An edge is drawn down the list
/// from its producer's row to its consumer's, so one whose consumer is not
/// listed below its producer is left out.
///
/// The lanes are assigned in one pass down the list. Each lane is held by one
/// edge from the row it leaves until the row it reaches. A row's node sits on
/// the lowest of the lanes reaching it, or on the lowest free lane when none
/// does. The first edge leaving it, to the nearest row it reaches, keeps the
/// node's own lane; each further edge takes the lowest lane free at that row,
/// in the order of the rows it reaches. So a chain stays on one lane, a fork
/// opens a lane beside it, and a join closes it again.
#[must_use]
pub fn lanes(rows: usize, nodes: &[Option<usize>], edges: &[(usize, usize)]) -> Vec<Lanes> {
    let mut row_of: BTreeMap<usize, usize> = BTreeMap::new();
    for (row, node) in nodes.iter().enumerate().take(rows) {
        if let Some(node) = node {
            row_of.entry(*node).or_insert(row);
        }
    }
    // Each row's consumers, as rows below it, in row order and once each.
    let mut below: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &(from, to) in edges {
        let (Some(&from), Some(&to)) = (row_of.get(&from), row_of.get(&to)) else {
            continue;
        };
        if to > from {
            below.entry(from).or_default().push(to);
        }
    }
    for consumers in below.values_mut() {
        consumers.sort_unstable();
        consumers.dedup();
    }

    // The row each lane is held for, or `None` for a free lane.
    let mut pending: Vec<Option<usize>> = Vec::new();
    let mut out = Vec::with_capacity(rows);
    for row in 0..rows {
        // The lanes reaching this row, as indices into `pending`.
        let mut reaching = Vec::new();
        for (at, target) in pending.iter_mut().enumerate() {
            if *target == Some(row) {
                *target = None;
                reaching.push(at);
            }
        }
        let lowest_free = |pending: &[Option<usize>]| {
            pending
                .iter()
                .position(Option::is_none)
                .unwrap_or(pending.len())
        };
        // The node's own lane is free here: it is a lane just freed, or the
        // lowest free one.
        let own = nodes.get(row).copied().flatten().map(|_| {
            reaching
                .first()
                .copied()
                .unwrap_or_else(|| lowest_free(&pending))
        });
        let through = pending
            .iter()
            .enumerate()
            .filter(|(_, target)| target.is_some())
            .map(|(at, _)| lane(at))
            .collect();
        let mut to_below = Vec::new();
        if let Some(own) = own {
            for (nth, &consumer) in below.get(&row).into_iter().flatten().enumerate() {
                let at = if nth == 0 { own } else { lowest_free(&pending) };
                if at == pending.len() {
                    pending.push(Some(consumer));
                } else {
                    pending[at] = Some(consumer);
                }
                to_below.push(lane(at));
            }
        }
        let node = own.map(lane);
        let from_above = reaching.into_iter().map(lane).collect();
        out.push(Lanes {
            node,
            through,
            from_above,
            to_below,
        });
    }
    out
}

/// One step's times, as its run record measured them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepTimes {
    /// When the step started, in milliseconds from the run's start.
    pub start_ms: Option<u64>,
    /// How long it took, in milliseconds.
    pub duration_ms: Option<u64>,
}

/// What a step row shows of when the step ran: its bar on the run's timeline,
/// and how long it took.
#[derive(Clone, Debug, PartialEq)]
pub struct Timing {
    /// Where the step's bar starts and ends, each a fraction from `0.0` to
    /// `1.0` of the run's span. `None` when the record gives the step no start,
    /// as it does not in a record written before arc measured one, or when the
    /// run took no measurable time.
    pub span: Option<(f32, f32)>,
    /// How long the step took, as [`duration_text`] writes it.
    pub duration: String,
}

/// Each step's [`Timing`], for the steps the record gives a duration.
///
/// The run's span runs from its start to the latest end of a step, a step's
/// end being its start plus its duration. The record's own start and finish
/// are whole seconds, so they are not used for the span.
#[must_use]
pub fn timings(times: &BTreeMap<String, StepTimes>) -> BTreeMap<String, Timing> {
    let span_ms = times
        .values()
        .filter_map(|t| Some(t.start_ms?.saturating_add(t.duration_ms?)))
        .max()
        .unwrap_or(0);
    times
        .iter()
        .filter_map(|(step, t)| {
            let duration = t.duration_ms?;
            let span = t.start_ms.filter(|_| span_ms > 0).map(|start| {
                // Milliseconds within a run are drawn as fractions, where an
                // f32's precision is far finer than a pixel.
                #[allow(clippy::cast_precision_loss)]
                let fraction = |ms: u64| (ms as f64 / span_ms as f64) as f32;
                (fraction(start), fraction(start.saturating_add(duration)))
            });
            Some((
                step.clone(),
                Timing {
                    span,
                    duration: duration_text(duration),
                },
            ))
        })
        .collect()
}

/// A duration as a step row writes it: seconds to one place under a minute
/// (`2.3s`), then minutes and whole seconds (`1m 04s`), then hours and
/// minutes (`1h 02m`).
#[must_use]
pub fn duration_text(ms: u64) -> String {
    if ms < 59_950 {
        let tenths = (ms + 50) / 100;
        return format!("{}.{}s", tenths / 10, tenths % 10);
    }
    let seconds = ms.saturating_add(500) / 1000;
    if seconds < 3600 {
        return format!("{}m {:02}s", seconds / 60, seconds % 60);
    }
    let minutes = (seconds + 30) / 60;
    format!("{}h {:02}m", minutes / 60, minutes % 60)
}

/// Which fold layer a [`SpineFold`] control toggles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpineFoldKind {
    /// A topological stage band header (`ProtocolModel::toggle_stage_fold`).
    Stage,
    /// An authored group header inside an expanded stage (`ProtocolModel::toggle_group_fold`).
    Group,
    /// A parameterised family tile or its first expanded member (`ProtocolModel::toggle_family_fold`).
    Family,
    /// A plumbing drawer beneath an outcome node (`ProtocolModel::toggle_drawer_fold`).
    Drawer,
}

/// The fold control a collapsible row carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpineFold {
    /// The fold target id (`StageBand::id`, `GroupBand::id`, `FamilyTile::id`,
    /// or drawer anchor `AssetId`), which a click on the control toggles.
    pub family: String,
    /// Which fold layer clicking this control toggles.
    pub kind: SpineFoldKind,
    /// Whether this target is currently collapsed.
    pub folded: bool,
    /// How many steps or instances this fold encloses.
    pub members: usize,
}

/// **One open place**: something the canvas has shown that the reader can come
/// back to from the list above the spine.
///
/// Read off what the canvas holds, so a place is exactly what a click on it
/// puts back: the graph, a node's grid, or the chart a dashboard draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The asset graph, the whole Protocol.
    Graph,
    /// A table or view, listed as rows.
    Grid(AssetId),
    /// A dashboard, drawn as its chart, and the table it reads.
    Chart {
        /// The dashboard's own node.
        node: AssetId,
        /// The table it reads.
        table: AssetId,
    },
    /// A draft chart, no file holds yet, over the table it reads.
    Draft {
        /// The node whose table the draft reads.
        table: AssetId,
    },
    /// A bound Markdown report preview.
    Report(AssetId),
    /// A single Protocol step.
    Step(StepId),
}

impl Place {
    /// The place the canvas is showing, when it is one the list can hold.
    ///
    /// A bare chart and the Protocol's panel tiles are no place: neither is
    /// a node of the Protocol a click could put back on the canvas.
    #[must_use]
    pub fn of(holds: &CanvasHolds) -> Option<Self> {
        match holds {
            CanvasHolds::Graph => Some(Self::Graph),
            CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } => Some(Self::Grid(node.clone())),
            CanvasHolds::Dashboard { node, table } => Some(Self::Chart {
                node: node.clone(),
                table: table.clone(),
            }),
            CanvasHolds::Draft { table } => Some(Self::Draft {
                table: table.clone(),
            }),
            CanvasHolds::Report { node } => Some(Self::Report(node.clone())),
            CanvasHolds::Step { step } => Some(Self::Step(step.clone())),
            CanvasHolds::Chart => None,
        }
    }

    /// What the canvas holds while this place is shown.
    #[must_use]
    pub fn holds(&self) -> CanvasHolds {
        match self {
            Self::Graph => CanvasHolds::Graph,
            Self::Grid(node) => CanvasHolds::View {
                node: node.clone(),
                view: NodeView::Grid,
            },
            Self::Chart { node, table } => CanvasHolds::Dashboard {
                node: node.clone(),
                table: table.clone(),
            },
            Self::Draft { table } => CanvasHolds::Draft {
                table: table.clone(),
            },
            Self::Report(node) => CanvasHolds::Report { node: node.clone() },
            Self::Step(step) => CanvasHolds::Step { step: step.clone() },
        }
    }

    /// The node the place shows, when it shows one: the graph shows them all,
    /// a step names no asset, and a draft shows the table it reads.
    #[must_use]
    pub const fn node(&self) -> Option<&AssetId> {
        match self {
            Self::Graph | Self::Step(_) => None,
            Self::Grid(node)
            | Self::Chart { node, .. }
            | Self::Draft { table: node }
            | Self::Report(node) => Some(node),
        }
    }

    /// The activity the place shows its node in, as its tab names it.
    #[must_use]
    pub const fn activity(&self) -> &'static str {
        match self {
            Self::Graph => "Graph",
            Self::Grid(_) => "Grid",
            Self::Chart { .. } | Self::Draft { .. } => "Chart",
            Self::Report(_) => "Report",
            Self::Step(_) => "Step",
        }
    }
}

/// **One open place while the window holds the model**: the model pane
/// itself, the rows it opened in the grid, or a step of its Protocol.
///
/// A place of its own rather than a [`Place`], because the model swaps the
/// window's documents to open a table's rows: the grid it opens is another
/// document's, so what the canvas held over it cannot be put back through the
/// latch. A click on one of these goes the model's own ways instead, back to
/// the pane or on to the rows it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelPlace {
    /// The model pane on the canvas.
    Model,
    /// A model table's rows, opened in the grid.
    Table(String),
    /// A join's joined rows, opened in the grid.
    Join(String),
    /// A step of the model's Protocol, opened with its SQL beside its output.
    Step(String),
}

impl ModelPlace {
    /// The name its tab gives it: the table, join or step, or "Protocol" for the
    /// model, which is the whole Protocol's.
    #[must_use]
    pub fn node(&self) -> &str {
        match self {
            Self::Model => "Protocol",
            Self::Table(name) | Self::Join(name) | Self::Step(name) => name,
        }
    }

    /// The activity its tab names: the model, the grid its rows are in, or
    /// the step.
    #[must_use]
    pub const fn activity(&self) -> &'static str {
        match self {
            Self::Model => "Model",
            Self::Table(_) | Self::Join(_) => "Grid",
            Self::Step(_) => "Step",
        }
    }
}

/// **The open places**, in the order they were opened, and which is current.
///
/// The window opens the place its canvas shows on each frame, so a place is
/// added the first time the canvas shows it and made current each time after.
/// It is not kept between sessions. A Protocol's places are [`Place`]s; the
/// model's are [`ModelPlace`]s, kept in a list of their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenPlaces<P = Place> {
    places: Vec<P>,
    current: usize,
}

impl<P> Default for OpenPlaces<P> {
    fn default() -> Self {
        Self {
            places: Vec::new(),
            current: 0,
        }
    }
}

impl<P: PartialEq> OpenPlaces<P> {
    /// The places, top to bottom.
    #[must_use]
    pub fn places(&self) -> &[P] {
        &self.places
    }

    /// Where the current place is in [`Self::places`]: `None` while the
    /// list is empty.
    #[must_use]
    pub fn current(&self) -> Option<usize> {
        (!self.places.is_empty()).then_some(self.current)
    }

    /// The current place.
    #[must_use]
    pub fn current_place(&self) -> Option<&P> {
        self.places.get(self.current)
    }

    /// Make `place` current, adding it at the bottom if it is not open.
    pub fn open(&mut self, place: P) {
        match self.places.iter().position(|p| *p == place) {
            Some(at) => self.current = at,
            None => {
                self.places.push(place);
                self.current = self.places.len() - 1;
            }
        }
    }

    /// Make the place at `index` current, and answer it. An index past the
    /// list answers `None` and leaves the current place as it was.
    pub fn go(&mut self, index: usize) -> Option<&P> {
        if index < self.places.len() {
            self.current = index;
        }
        self.places.get(index)
    }

    /// Close the place at `index`, and answer it.
    ///
    /// Closing the current place makes the one above it current, or the one
    /// that moves up into its slot when it was the top. Closing the last place
    /// answers `None` and leaves the list as it was, since the canvas always
    /// shows something (`the_last_place_is_never_closed`).
    pub fn close(&mut self, index: usize) -> Option<P> {
        if self.places.len() <= 1 || index >= self.places.len() {
            return None;
        }
        let closed = self.places.remove(index);
        if index < self.current || (index == self.current && index > 0) {
            self.current -= 1;
        }
        Some(closed)
    }

    /// Make the place below the current one current, the top after the
    /// bottom, and answer it.
    pub fn go_next(&mut self) -> Option<&P> {
        if self.places.is_empty() {
            return None;
        }
        self.current = (self.current + 1) % self.places.len();
        self.places.get(self.current)
    }

    /// Make the place above the current one current, the bottom before the
    /// top, and answer it.
    pub fn go_prev(&mut self) -> Option<&P> {
        if self.places.is_empty() {
            return None;
        }
        self.current = (self.current + self.places.len() - 1) % self.places.len();
        self.places.get(self.current)
    }

    /// Keep only the places `keep` answers true for: those the documents
    /// still have. The current place stays current while it is kept, and
    /// otherwise the nearest kept place above it is.
    pub fn retain(&mut self, mut keep: impl FnMut(&P) -> bool) {
        let mut current = 0;
        let mut kept = Vec::with_capacity(self.places.len());
        for (i, place) in self.places.drain(..).enumerate() {
            if keep(&place) {
                if i <= self.current {
                    current = kept.len();
                }
                kept.push(place);
            }
        }
        self.places = kept;
        self.current = current;
    }

    /// Close every place, as leaving the Protocol does.
    pub fn clear(&mut self) {
        self.places.clear();
        self.current = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chain_sits_on_one_lane() {
        let got = lanes(3, &[Some(0), Some(1), Some(2)], &[(0, 1), (1, 2)]);
        for row in &got {
            assert_eq!(row.node, Some(0));
            assert!(row.through.is_empty(), "{row:?}");
        }
        assert_eq!(got[0].to_below, [0]);
        assert_eq!(got[1].from_above, [0]);
        assert_eq!(got[2].to_below, Vec::<u8>::new());
    }

    #[test]
    fn a_fork_opens_a_second_lane_and_the_join_closes_it() {
        // a → {b, c} → d
        let got = lanes(
            4,
            &[Some(0), Some(1), Some(2), Some(3)],
            &[(0, 1), (0, 2), (1, 3), (2, 3)],
        );
        assert_eq!(got[0].to_below, [0, 1]);
        assert_eq!(got[1].node, Some(0));
        assert_eq!(got[1].through, [1]);
        assert_eq!(got[2].node, Some(1));
        assert_eq!(got[2].through, [0]);
        assert_eq!(got[3].from_above, [0, 1]);
        assert_eq!(got[3].node, Some(0));
        assert!(got[3].through.is_empty());
    }

    #[test]
    fn a_chain_below_a_fork_keeps_its_lane() {
        // a → {b, c}, then c → d: c sits on lane 1 and its edge to d stays
        // there, though lane 0 is free again at c.
        let got = lanes(
            4,
            &[Some(0), Some(1), Some(2), Some(3)],
            &[(0, 1), (0, 2), (2, 3)],
        );
        assert_eq!(got[2].node, Some(1));
        assert_eq!(got[2].to_below, [1]);
        assert_eq!(got[3].from_above, [1]);
        assert_eq!(got[3].node, Some(1));
    }

    #[test]
    fn a_row_with_no_node_carries_the_lanes_through_it() {
        // a, a caption-like row, then b made from a.
        let got = lanes(3, &[Some(0), None, Some(1)], &[(0, 1)]);
        assert_eq!(got[1].node, None);
        assert_eq!(got[1].through, [0]);
        assert_eq!(got[2].from_above, [0]);
    }

    #[test]
    fn an_edge_up_the_list_is_left_out() {
        let got = lanes(2, &[Some(0), Some(1)], &[(1, 0)]);
        assert!(got
            .iter()
            .all(|row| row.to_below.is_empty() && row.from_above.is_empty()));
    }

    #[test]
    fn durations_read_in_seconds_to_one_place() {
        assert_eq!(duration_text(2300), "2.3s");
        assert_eq!(duration_text(40), "0.0s");
        assert_eq!(duration_text(59_949), "59.9s");
        assert_eq!(duration_text(64_000), "1m 04s");
        assert_eq!(duration_text(59_950), "1m 00s");
        assert_eq!(duration_text(3_725_000), "1h 02m");
    }

    #[test]
    fn a_steps_bar_is_its_start_and_end_over_the_runs_span() {
        let times = BTreeMap::from([
            (
                "load".to_string(),
                StepTimes {
                    start_ms: Some(0),
                    duration_ms: Some(1000),
                },
            ),
            (
                "tally".to_string(),
                StepTimes {
                    start_ms: Some(1000),
                    duration_ms: Some(3000),
                },
            ),
            (
                "older".to_string(),
                StepTimes {
                    start_ms: None,
                    duration_ms: Some(500),
                },
            ),
            ("skipped".to_string(), StepTimes::default()),
        ]);
        let got = timings(&times);
        assert_eq!(got["load"].span, Some((0.0, 0.25)));
        assert_eq!(got["tally"].span, Some((0.25, 1.0)));
        assert_eq!(got["tally"].duration, "3.0s");
        assert_eq!(got["older"].span, None, "no start, so no bar");
        assert_eq!(got["older"].duration, "0.5s");
        assert!(!got.contains_key("skipped"), "no duration, so no timing");
    }

    #[test]
    fn a_record_with_absurd_times_draws_without_overflowing() {
        let times = BTreeMap::from([(
            "load".to_string(),
            StepTimes {
                start_ms: Some(u64::MAX),
                duration_ms: Some(u64::MAX),
            },
        )]);
        assert!(timings(&times).contains_key("load"));
    }

    #[test]
    fn a_skip_that_proves_fresh_reads_ok_and_one_that_does_not_reads_not_run() {
        assert_eq!(
            spine_state(SeamStatus::Skipped, RunState::Fresh),
            SpineState::Ok
        );
        assert_eq!(
            spine_state(SeamStatus::Skipped, RunState::NeverRun),
            SpineState::NotRun
        );
        assert_eq!(spine_state(SeamStatus::Ok, RunState::Fresh), SpineState::Ok);
        assert_eq!(
            spine_state(SeamStatus::Ok, RunState::StaleUpstream),
            SpineState::Stale
        );
        assert_eq!(
            spine_state(SeamStatus::Running, RunState::Fresh),
            SpineState::Running
        );
        assert_eq!(
            spine_state(SeamStatus::Failed, RunState::Fresh),
            SpineState::Failed
        );
        assert_eq!(
            spine_state(SeamStatus::NotRun, RunState::NeverRun),
            SpineState::NotRun
        );
    }

    fn grid(node: &str) -> Place {
        Place::Grid(node.to_owned())
    }

    fn opened(places: &[Place]) -> OpenPlaces {
        let mut open = OpenPlaces::default();
        for place in places {
            open.open(place.clone());
        }
        open
    }

    #[test]
    fn opening_a_place_twice_lists_it_once_and_makes_it_current() {
        let mut open = opened(&[grid("a"), grid("b")]);
        open.open(grid("a"));
        assert_eq!(open.places(), [grid("a"), grid("b")]);
        assert_eq!(open.current(), Some(0));
    }

    #[test]
    fn closing_a_place_above_the_current_one_keeps_the_current_one() {
        let mut open = opened(&[grid("a"), grid("b"), grid("c")]);
        assert_eq!(open.close(0), Some(grid("a")));
        assert_eq!(open.current_place(), Some(&grid("c")));
        assert_eq!(open.close(1), Some(grid("c")));
        assert_eq!(open.current_place(), Some(&grid("b")), "the one above");
    }

    #[test]
    fn closing_the_top_place_while_it_is_current_moves_to_the_one_below() {
        let mut open = opened(&[grid("a"), grid("b")]);
        open.go(0);
        open.close(0);
        assert_eq!(open.current_place(), Some(&grid("b")));
    }

    #[test]
    fn the_last_place_is_never_closed() {
        let mut open = opened(&[grid("a")]);
        assert_eq!(open.close(0), None);
        assert_eq!(open.places(), [grid("a")]);
    }

    #[test]
    fn next_and_prev_wrap_at_the_ends() {
        let mut open = opened(&[grid("a"), grid("b"), grid("c")]);
        assert_eq!(open.go_next(), Some(&grid("a")));
        assert_eq!(open.go_prev(), Some(&grid("c")));
        assert_eq!(open.go_prev(), Some(&grid("b")));
    }

    #[test]
    fn a_place_the_documents_lost_goes_and_the_current_one_moves_up() {
        let mut open = opened(&[grid("a"), grid("b"), grid("c")]);
        open.go(1);
        open.retain(|p| *p != grid("b"));
        assert_eq!(open.places(), [grid("a"), grid("c")]);
        assert_eq!(open.current_place(), Some(&grid("a")));
        open.retain(|_| false);
        assert_eq!(open.current(), None);
    }

    #[test]
    fn a_place_puts_back_what_the_canvas_held() {
        for holds in [
            CanvasHolds::Graph,
            CanvasHolds::View {
                node: "t".into(),
                view: NodeView::Grid,
            },
            CanvasHolds::Dashboard {
                node: "d".into(),
                table: "t".into(),
            },
            CanvasHolds::Report { node: "r".into() },
            CanvasHolds::Step {
                step: "load".into(),
            },
        ] {
            let place = Place::of(&holds).expect("a place");
            assert_eq!(place.holds(), holds);
        }
        assert_eq!(Place::of(&CanvasHolds::Chart), None);
    }

    #[test]
    fn pending_spine_step_derives_filter_sort_and_combined_summaries() {
        assert_eq!(
            PendingSpineStep::from_grid_view(None, None, "airports"),
            None
        );
        assert_eq!(
            PendingSpineStep::from_grid_view(Some("  "), Some(""), "airports"),
            None
        );

        let filter = PendingSpineStep::from_grid_view(Some("iata = '\\N'"), None, "airports")
            .expect("filter pending step");
        assert_eq!(filter.kind, PendingStepKind::Filter);
        assert_eq!(filter.summary, "filter iata = '\\N'");
        assert_eq!(
            filter.tooltip(),
            format!(
                "Pending: filter iata = '\\N' \u{b7} Press {} to save step",
                crate::inspector::key_label("cmd-s")
            )
        );

        let sort = PendingSpineStep::from_grid_view(None, Some("altitude DESC"), "airports")
            .expect("sort pending step");
        assert_eq!(sort.kind, PendingStepKind::Sort);
        assert_eq!(sort.summary, "sort altitude DESC");

        let both = PendingSpineStep::from_grid_view(
            Some("altitude > 0"),
            Some("altitude DESC"),
            "airports",
        )
        .expect("combined pending step");
        assert_eq!(both.kind, PendingStepKind::FilterAndSort);
        assert_eq!(
            both.summary,
            "filter altitude > 0 \u{b7} sort altitude DESC"
        );
    }

    #[test]
    fn quarantine_badge_info_formats_singular_and_plural_counts() {
        let one = QuarantineBadgeInfo {
            table_name: "airports__failed".to_string(),
            failed_rows: 1,
        };
        assert_eq!(one.label(), "1 failed row");
        assert_eq!(one.thin_tooltip(), "airports__failed \u{b7} 1 row");

        let many = QuarantineBadgeInfo {
            table_name: "airports__failed".to_string(),
            failed_rows: 1_353,
        };
        assert_eq!(many.label(), "1,353 failed rows");
        assert_eq!(many.thin_tooltip(), "airports__failed \u{b7} 1,353 rows");
    }
}
