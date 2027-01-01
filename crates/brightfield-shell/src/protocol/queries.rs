//! Graph, table, chart, column, step-removal, inspector-fact, and header/title
//! crumb queries on [`ProtocolModel`], plus outline column chords and the shelf
//! column list.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use brightfield_protocol::contract::CheckSection;
use brightfield_protocol::contract_graph::{SeamStatus, StepView};
use brightfield_protocol::cte_measure::CteMeasurement;
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind, SeamKind, StepId};
use brightfield_protocol::panel::{inspector_for, inspector_for_with_cte, InspectorFacts};
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::subject::RunState;

use crate::design::Mode;
use crate::one_step::{ColumnFacts, OneStepProtocol};
use crate::shelf::{
    CardDrawn, ChannelSettings, ColumnList, ColumnListRequest, ListColumn, ListMark, ListReport,
    ShelfChannels,
};

use super::nav::{chord_letter, put_column_channel, REMOVE_STEP_KEYS};
use super::run_state::{run_state_recorded, step_status_word};
use super::spine::{rows_output, seam_kind_word, viewable_nodes, NodeView, PreviewedColumn};
use super::ProtocolModel;

/// **The later steps outside `steps` that read what any step in `steps` makes in `graph`**,
/// in the order the Protocol runs them: each step through which an asset made by a step in
/// `steps` flows on.
#[must_use]
pub fn readers_of_set_in(graph: &AssetGraph, steps: &BTreeSet<String>) -> Vec<String> {
    let made: BTreeSet<&AssetId> = graph
        .nodes
        .iter()
        .filter(|(_, node)| node.step.as_deref().is_some_and(|s| steps.contains(s)))
        .map(|(id, _)| id)
        .collect();
    let mut readers: BTreeSet<&StepId> = BTreeSet::new();
    for edge in graph.edges.iter().filter(|e| made.contains(&e.from)) {
        let reader = edge
            .via
            .as_ref()
            .or_else(|| graph.nodes.get(&edge.to).and_then(|n| n.step.as_ref()));
        if let Some(reader) = reader.filter(|r| !steps.contains(r.as_str())) {
            readers.insert(reader);
        }
    }
    let mut readers: Vec<&StepId> = readers.into_iter().collect();
    readers.sort_by_key(|r| graph.seams.get(*r).map_or(usize::MAX, |s| s.index));
    readers.into_iter().cloned().collect()
}

/// **The later steps that read what the step `step` makes in `graph`**, in the
/// order the Protocol runs them: each step through which an asset `step` makes
/// flows on. What [`ProtocolModel::readers_of`] answers over the graph it
/// draws, and what a Save asks again over the Protocol as it stands then.
#[must_use]
pub fn readers_in(graph: &AssetGraph, step: &str) -> Vec<String> {
    let set = BTreeSet::from([step.to_string()]);
    readers_of_set_in(graph, &set)
}

/// Which manifest entry deleting `step` removes and the full set of step names that removal
/// deletes (`removing_a_block_or_its_sole_step_refuses_when_later_steps_read_it`):
/// - Picking a block deletes the block and its inner steps.
/// - Picking the sole remaining inner step of a block (ignoring steps in `already_removing`)
///   deletes the enclosing block and its inner steps, since arc refuses an empty block.
/// - Picking any other step deletes that step alone.
#[must_use]
pub fn removal_target_and_scope(
    blocks: &[(&str, Vec<&str>)],
    step: &str,
    already_removing: &BTreeSet<String>,
) -> (String, BTreeSet<String>) {
    let target = blocks
        .iter()
        .find(|(_, inner)| inner.contains(&step))
        .filter(|(_, inner)| {
            !inner
                .iter()
                .any(|other| *other != step && !already_removing.contains(*other))
        })
        .map_or_else(|| step.to_string(), |(block, _)| (*block).to_string());
    let mut scope = BTreeSet::new();
    scope.insert(target.clone());
    if let Some((_, inner)) = blocks.iter().find(|(block, _)| *block == target) {
        for name in inner {
            scope.insert((*name).to_string());
        }
    }
    (target, scope)
}

/// [`removal_target_and_scope`] derived from a parsed [`arc::spec::Manifest`].
#[must_use]
pub fn removal_scope_from_manifest(
    manifest: &arc::spec::Manifest,
    step: &str,
    already_removing: &BTreeSet<String>,
) -> (String, BTreeSet<String>) {
    let blocks: Vec<(&str, Vec<&str>)> = manifest
        .blocks()
        .map(|block| {
            let inner = block
                .steps
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|child| child.name.as_str())
                .collect();
            (block.name.as_str(), inner)
        })
        .collect();
    removal_target_and_scope(&blocks, step, already_removing)
}

/// [`removal_target_and_scope`] derived from an in-memory [`arc::spec::ProtocolReading`].
#[must_use]
pub fn removal_scope_from_reading(
    reading: &arc::spec::ProtocolReading,
    step: &str,
    already_removing: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut by_block: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for s in &reading.steps {
        if s.kind == arc::spec::StepKind::Hook {
            continue;
        }
        if let Some(block) = s.block.as_deref() {
            by_block.entry(block).or_default().push(s.name.as_str());
        }
    }
    let blocks: Vec<(&str, Vec<&str>)> = by_block.into_iter().collect();
    removal_target_and_scope(&blocks, step, already_removing).1
}

/// The tables the chart or dashboard `chart` reads in `graph`: the tabular
/// nodes an edge into it comes from, then those that feed the charts it
/// arranges, without repeats. Empty for a node that is neither, or one no
/// table feeds.
#[must_use]
pub(crate) fn tables_read_by_in<'g>(graph: &'g AssetGraph, chart: &AssetId) -> Vec<&'g AssetId> {
    let is_chart = |id: &AssetId| {
        graph
            .nodes
            .get(id)
            .is_some_and(|n| matches!(n.kind, AssetKind::Chart | AssetKind::Dashboard))
    };
    if !is_chart(chart) {
        return Vec::new();
    }
    fn tables_into<'g>(graph: &'g AssetGraph, target: &AssetId) -> Vec<&'g AssetId> {
        graph
            .edges
            .iter()
            .filter(|edge| {
                edge.to == *target
                    && graph
                        .nodes
                        .get(&edge.from)
                        .is_some_and(|n| n.kind.is_tabular())
            })
            .map(|edge| &edge.from)
            .collect()
    }
    let mut tables = tables_into(graph, chart);
    let arranged: Vec<&AssetId> = graph
        .edges
        .iter()
        .filter(|e| {
            e.to == *chart
                && graph
                    .nodes
                    .get(&e.from)
                    .is_some_and(|n| n.kind == AssetKind::Chart)
        })
        .map(|e| &e.from)
        .collect();
    for feeder in arranged {
        for table in tables_into(graph, feeder) {
            if !tables.contains(&table) {
                tables.push(table);
            }
        }
    }
    let mut seen = Vec::new();
    tables.retain(|t| {
        let fresh = !seen.contains(t);
        seen.push(*t);
        fresh
    });
    tables
}

/// Whether any chart or dashboard node in `graph` reads `table` directly.
#[must_use]
pub(crate) fn has_chart_reading_in(graph: &AssetGraph, table: &AssetId) -> bool {
    graph.edges.iter().any(|edge| {
        edge.from == *table
            && graph
                .nodes
                .get(&edge.to)
                .is_some_and(|n| matches!(n.kind, AssetKind::Chart | AssetKind::Dashboard))
    })
}

impl ProtocolModel {
    /// **Give the outline's rows the columns of the preview of `node` in place
    /// of the held table's**, or the held table's again with `None`. The grid
    /// of a step that is kept or recorded and not yet run shows the step's
    /// preview while the window still holds the table it reads, so the node
    /// jump, which lists the outline's rows, would otherwise offer the table
    /// before it under a column the step renamed, hid or added. The columns
    /// are rows under the node's own row, where a run's profile puts them once
    /// the step has run.
    pub fn set_previewed_columns(&mut self, columns: Option<(AssetId, Vec<PreviewedColumn>)>) {
        self.previewed_columns = columns;
    }

    /// Whether the held table has a column named `name`: what a click on an
    /// Outline row can select, since a preview's own column has no profile.
    pub(crate) fn holds_column(&self, name: &str) -> bool {
        self.columns.iter().any(|c| c.column == name)
    }

    /// The label of the table this Protocol produces — what a view of it is
    /// named after. `None` for a Protocol with no profiled table behind it.
    #[must_use]
    pub fn table_label(&self) -> Option<&str> {
        let table = self.table.as_ref()?;
        self.folded
            .graph
            .nodes
            .get(table)
            .or_else(|| self.graph_full.nodes.get(table))
            .map(|node| node.label.as_str())
    }

    /// The asset id of the table this Protocol produces.
    #[must_use]
    pub fn table(&self) -> Option<&AssetId> {
        self.table.as_ref()
    }

    /// The dashboard node that reads [`Self::table`] — the page the canvas
    /// opens on — or `None` on a Protocol that holds no table.
    ///
    /// Found in the graph by the edge out of the table, not rebuilt from the
    /// table's id: [`super::ProtocolInputs::hold_table`] is what put it there, and an
    /// authored dashboard a run contract named is the one it kept instead of
    /// adding its own.
    #[must_use]
    pub fn dashboard(&self) -> Option<&AssetId> {
        let table = self.table.as_ref()?;
        self.graph_full.edges.iter().find_map(|edge| {
            (edge.from == *table
                && self
                    .graph_full
                    .nodes
                    .get(&edge.to)
                    .is_some_and(|n| n.kind == AssetKind::Dashboard))
            .then_some(&edge.to)
        })
    }

    /// **The chart or dashboard node whose file the chart document holds**:
    /// the one chart the window can draw. It is [`Self::dashboard`] when a
    /// document opens, and `None` after the window moves to a node no chart
    /// it holds reads, where [`Self::dashboard`] keeps answering for the held
    /// table.
    #[must_use]
    pub const fn held_chart(&self) -> Option<&AssetId> {
        self.held_chart.as_ref()
    }

    /// Name `chart` as the node whose file the chart document holds.
    pub fn set_held_chart(&mut self, chart: Option<AssetId>) {
        self.held_chart = chart;
    }

    /// The chart node the chart document holds by default for [`Self::table`]:
    /// [`Self::dashboard`] when the document holds no source (such as an
    /// emitted run contract) or when that dashboard is the table's generated
    /// page rather than an unread authored file in a `through_arc` Protocol.
    #[must_use]
    pub(crate) fn default_held_chart(&self) -> Option<AssetId> {
        let dash = self.dashboard()?;
        let table = self.table()?;
        let Some(source) = self.source() else {
            return Some(dash.clone());
        };
        let is_generated = *dash == brightfield_protocol::graph::generated_dashboard_id(table);
        let has_authored_file = source.through_arc
            && self.label_of(dash).is_some_and(|label| {
                source
                    .dir
                    .join(brightfield_model::panel_capture::DASHBOARDS_DIR)
                    .join(format!("{label}.yaml"))
                    .is_file()
            });
        (is_generated && !has_authored_file).then(|| dash.clone())
    }

    /// **The charts and dashboards whose spine row puts a page on the canvas**,
    /// each with the table it reads: the chart the document holds over the
    /// held table, then, when the Protocol has a source folder whose saved
    /// chart files can be opened (or is a trusted hand-written Protocol whose
    /// charts can open from its last run), the full graph's chart and
    /// dashboard nodes that read a table or view (directly or through a chart
    /// they arrange), paired with the held table when they read it and
    /// otherwise the first table they read ([`Self::tables_read_by`]). Without
    /// a source folder or openable run tables, or while the window shows panel
    /// tiles ([`Self::set_panel_tiles`]), unheld chart rows select their node
    /// instead.
    #[must_use]
    pub fn row_pages(&self) -> Vec<(AssetId, AssetId)> {
        if self.panel_tiles {
            return Vec::new();
        }
        let mut pages: Vec<(AssetId, AssetId)> = self
            .held_chart
            .clone()
            .zip(self.table.clone())
            .into_iter()
            .collect();
        let can_open_files = (self.table.is_some() && self.source.is_some())
            || (self.offers_charts && self.manifest_dir.is_some());
        if !can_open_files {
            return pages;
        }
        let held_table = self.table.as_ref();
        for (id, node) in &self.graph_full.nodes {
            if !matches!(node.kind, AssetKind::Chart | AssetKind::Dashboard)
                || pages.iter().any(|(page, _)| page == id)
            {
                continue;
            }
            let tables = self.tables_read_by(id);
            let table = held_table
                .filter(|t| tables.contains(t))
                .or_else(|| self.table_read_by(id));
            if let Some(table) = table {
                pages.push((id.clone(), table.clone()));
            }
        }
        pages
    }

    /// The kind the graph gives `node`, when it has it.
    #[must_use]
    pub fn kind_of(&self, node: &AssetId) -> Option<AssetKind> {
        self.folded
            .graph
            .nodes
            .get(node)
            .or_else(|| self.graph_full.nodes.get(node))
            .map(|n| n.kind)
    }

    /// Whether `node` is a chart or dashboard node of the graph.
    #[must_use]
    pub fn is_chart_node(&self, node: &AssetId) -> bool {
        self.kind_of(node)
            .is_some_and(|k| matches!(k, AssetKind::Chart | AssetKind::Dashboard))
    }

    /// Whether `node` is a bound Report node in the graph.
    #[must_use]
    pub fn is_report_node(&self, node: &AssetId) -> bool {
        self.kind_of(node) == Some(AssetKind::Report)
    }

    /// Bound Report nodes in the full graph as `(id, label)` pairs.
    #[must_use]
    pub fn report_nodes(&self) -> Vec<(AssetId, String)> {
        brightfield_protocol::panel::outline_order(&self.graph_full)
            .into_iter()
            .filter_map(|id| {
                let node = self.graph_full.nodes.get(&id)?;
                (node.kind == AssetKind::Report).then(|| (id, node.label.clone()))
            })
            .collect()
    }

    /// **Hold `table` in place of the table held now**, with its `columns` and
    /// `tiles`, and `chart` as the node the chart document holds: what a move
    /// to another node of the graph changes. The graph, the spine's folds,
    /// the selection and the run are kept, and the graph gains no dashboard
    /// for it, as with [`super::ProtocolInputs::hold_node`]
    /// (`moving_to_another_node_adds_no_dashboard_to_it`).
    pub fn hold_node(
        &mut self,
        table: AssetId,
        columns: Vec<ColumnFacts>,
        tiles: Vec<ColumnFacts>,
        chart: Option<AssetId>,
    ) {
        self.table = Some(table);
        self.columns = columns;
        self.tiles = tiles;
        self.held_chart = chart;
        // A column of the table the window left names nothing in this one.
        self.selected_column = None;
        self.on_column_row = false;
        self.column_list = None;
    }

    /// The charts that read `table`: the chart and dashboard nodes an edge out
    /// of it reaches in the full graph, then the dashboards reached from
    /// those charts, each in the order the graph lists its edges, without repeats.
    ///
    /// [`Self::dashboard`] answers the first dashboard of these for the held
    /// table, which is the page the canvas opens on. This answers all of them
    /// for any node, which is what the Chart activity asks: none, one, or
    /// several.
    #[must_use]
    pub fn charts_reading(&self, table: &AssetId) -> Vec<AssetId> {
        let graph = &self.graph_full;
        let kind_of = |id: &AssetId| graph.nodes.get(id).map(|n| n.kind);
        let mut charts: Vec<AssetId> = Vec::new();
        for edge in &graph.edges {
            if edge.from == *table
                && matches!(
                    kind_of(&edge.to),
                    Some(AssetKind::Chart | AssetKind::Dashboard)
                )
                && !charts.contains(&edge.to)
            {
                charts.push(edge.to.clone());
            }
        }
        let direct = charts.clone();
        for edge in &graph.edges {
            if direct.contains(&edge.from)
                && kind_of(&edge.from) == Some(AssetKind::Chart)
                && kind_of(&edge.to) == Some(AssetKind::Dashboard)
                && !charts.contains(&edge.to)
            {
                charts.push(edge.to.clone());
            }
        }
        charts
    }

    /// The tables the chart or dashboard `chart` reads: the tabular nodes an
    /// edge into it comes from, then those that feed the charts it arranges, in
    /// the full graph and without repeats. Empty for a node that is
    /// neither, or one no table feeds.
    #[must_use]
    pub fn tables_read_by(&self, chart: &AssetId) -> Vec<&AssetId> {
        tables_read_by_in(&self.graph_full, chart)
    }

    /// The primary table `chart` reads: the first of [`Self::tables_read_by`]
    /// whose label is not `countries`, falling back to the first table when no
    /// other table is present. `None` for a node that is not a chart, or a
    /// chart no table feeds.
    #[must_use]
    pub fn table_read_by(&self, chart: &AssetId) -> Option<&AssetId> {
        let tables = self.tables_read_by(chart);
        tables
            .iter()
            .copied()
            .find(|t| self.label_of(t) != Some(crate::boundaries::COUNTRIES))
            .or_else(|| tables.into_iter().next())
    }

    /// Whether `node` is a tabular node of the full graph whose rows a Grid
    /// view can open.
    #[must_use]
    pub fn is_viewable(&self, node: &AssetId) -> bool {
        self.has_views() && viewable_nodes(&self.graph_full).any(|id| id == node)
    }

    /// Whether the Protocol's tables have views to open: the window holds
    /// one of them, or they are offered before it does
    /// ([`Self::set_offers_views`]).
    #[must_use]
    pub const fn has_views(&self) -> bool {
        self.table.is_some() || self.offers_views
    }

    /// Say whether the tables of this Protocol have a grid to open though the
    /// window holds none of them yet: a Protocol Brightfield did not make,
    /// whose tables are opened from its last run once it is trusted. The
    /// window says so each frame, since it knows what stands over the Protocol.
    pub fn set_offers_views(&mut self, offers: bool) {
        self.offers_views = offers;
    }

    /// Say whether saved chart and dashboard rows in the spine can open from
    /// this Protocol's last run before any table is held: true for a trusted
    /// hand-written Protocol with a manifest folder on disk.
    pub fn set_offers_charts(&mut self, offers: bool) {
        self.offers_charts = offers;
    }

    /// Say whether the window shows panel tiles over this Protocol, so spine
    /// rows for saved chart or dashboard nodes select their asset rather than
    /// asking for a standalone chart page.
    pub fn set_panel_tiles(&mut self, panel_tiles: bool) {
        self.panel_tiles = panel_tiles;
    }

    /// Every step name present in the Protocol's full graph.
    #[must_use]
    pub fn step_names(&self) -> Vec<String> {
        self.graph_full.seams.keys().cloned().collect()
    }

    /// **Every table and view of the Protocol**, for quick open: each node
    /// whose content is rows, in the outline's order, with its DuckDB name
    /// (the node's label) and the step that produces it.
    ///
    /// Read off the full graph so tables currently inside a collapsed stage,
    /// group, family, or plumbing drawer stay reachable from Quick open; on
    /// the canvas, [`Self::selection_site`] lands the selection ring on the
    /// enclosing tile or drawer anchor when the node itself is folded.
    #[must_use]
    pub fn tables(&self) -> Vec<(AssetId, String, Option<StepId>)> {
        let graph = &self.graph_full;
        brightfield_protocol::panel::outline_order(graph)
            .into_iter()
            .filter_map(|id| {
                let node = graph.nodes.get(&id)?;
                node.kind
                    .is_tabular()
                    .then(|| (id.clone(), node.label.clone(), node.step.clone()))
            })
            .collect()
    }

    /// Every non-tabular file, directory, or pattern asset label in the
    /// Protocol, in outline order, for file-role quick-pick completions.
    #[must_use]
    pub fn file_assets(&self) -> Vec<String> {
        let graph = &self.graph_full;
        brightfield_protocol::panel::outline_order(graph)
            .into_iter()
            .filter_map(|id| {
                let node = graph.nodes.get(&id)?;
                (!node.kind.is_tabular()).then(|| node.label.clone())
            })
            .collect()
    }

    /// The label the graph gives `node`, when it has one.
    #[must_use]
    pub fn label_of(&self, node: &AssetId) -> Option<&str> {
        self.folded
            .graph
            .nodes
            .get(node)
            .or_else(|| self.graph_full.nodes.get(node))
            .map(|n| n.label.as_str())
    }

    /// The label `node` carries in the full graph when it is a tabular node:
    /// `None` if the Protocol no longer produces or reads it as a table or
    /// view.
    #[must_use]
    pub fn tabular_label_of(&self, node: &AssetId) -> Option<&str> {
        self.graph_full
            .nodes
            .get(node)
            .filter(|n| n.kind.is_tabular())
            .map(|n| n.label.as_str())
    }

    /// The columns of the table this Protocol produces, in the table's own
    /// order — empty for a Protocol with no profiled table behind it.
    #[must_use]
    pub fn columns(&self) -> &[ColumnFacts] {
        &self.columns
    }

    /// The columns the composition's plots draw, in plot order — one per tile.
    #[must_use]
    pub fn tiles(&self) -> &[ColumnFacts] {
        &self.tiles
    }

    /// Take the figures of the table the file opened as, read again, for the held columns and
    /// tiles and for the source a later layout of this Protocol takes them from. Returns the ones
    /// they replace.
    pub(crate) fn take_figures(&mut self, figures: super::HeldFigures) -> super::HeldFigures {
        use std::mem::replace;
        let mut before = super::HeldFigures {
            columns: replace(&mut self.columns, figures.columns.clone()),
            tiles: replace(&mut self.tiles, figures.tiles.clone()),
            profiles: Vec::new(),
            casts: Vec::new(),
        };
        if let Some(source) = self.source.as_mut() {
            source.columns = figures.columns;
            source.tiles = figures.tiles;
            before.profiles = replace(&mut source.profiles, figures.profiles);
            before.casts = replace(&mut source.casts, figures.casts);
        }
        before
    }

    /// Update the display representation of `column` across the held table's columns, tiles, and
    /// underlying `OneStepProtocol` source after its preference changed in the source record, so
    /// subsequent in-place Protocol reloads (`adopt_saved_protocol`, `land_run`) keep it.
    pub fn set_column_representation(
        &mut self,
        column: &str,
        representation: crate::representation::Representation,
    ) {
        for facts in self.columns.iter_mut().chain(self.tiles.iter_mut()) {
            if facts.column == column {
                facts.representation = representation.clone();
            }
        }
        if let Some(source) = self.source.as_mut() {
            for facts in source.columns.iter_mut().chain(source.tiles.iter_mut()) {
                if facts.column == column {
                    facts.representation = representation.clone();
                }
            }
        }
    }

    /// The spec Save would write, when this Protocol came from a data file.
    ///
    /// It survives the write: saving does not clear it, so saving twice writes
    /// the same bytes to the same place rather than the second Save finding
    /// nothing to do. `MeridianApp::has_protocol_to_save` is this question
    /// asked of the window, and it is what decides whether the YAML editor
    /// offers Save Protocol beside its own Save file, in its toolbar and so in
    /// the Inspector.
    #[must_use]
    pub const fn source(&self) -> Option<&OneStepProtocol> {
        self.source.as_ref()
    }

    /// The steps arc generated after the load, when this Protocol has any.
    #[must_use]
    pub const fn generated(&self) -> Option<&crate::generated::GeneratedProtocol> {
        self.generated.as_ref()
    }

    /// The name of the step that `node` stands for, when that step writes a
    /// file and makes no table ([`crate::generated::writes_file`]): there are
    /// no rows of its own to chart or save.
    #[must_use]
    pub fn exporting_step(&self, node: &AssetId) -> Option<&str> {
        let label = self.label_of(node)?;
        if self
            .source()
            .is_some_and(|source| source.name.eq_ignore_ascii_case(label))
        {
            return None;
        }
        let steps = &self.generated()?.steps;
        crate::generated::find_step_for_label(steps, &label.to_lowercase(), |s| {
            self.is_typed(&s.name)
        })
        .filter(|step| crate::generated::writes_file(step))
        .map(|step| step.name.as_str())
    }

    /// Why the folder's steps after the load were not laid out, when they
    /// were not. See [`super::ProtocolInputs::folder_refused`].
    #[must_use]
    pub fn folder_refused(&self) -> Option<&str> {
        self.folder_refused.as_deref()
    }

    /// Why arc refused to read this Protocol's manifest on the agent-panels
    /// route, when it did. See [`super::ProtocolInputs::reading_refused`].
    #[must_use]
    pub fn reading_refused(&self) -> Option<&str> {
        self.reading_refused.as_deref()
    }

    /// The model reads the system refused, off the full graph, so a refusal inside a folded
    /// family is still found. See [`crate::refusal::refusals_in_graph`].
    #[must_use]
    pub fn refusals(&self) -> Vec<crate::refusal::Refusal> {
        crate::refusal::refusals_in_graph(&self.graph_full, self.manifest_dir.as_deref())
    }

    /// What the table `node` is belongs to: its name, the step that makes it,
    /// that step's kind and the state the run record gives it, in the words
    /// the steps sheet uses. `None` for a node the graph does not hold, or one
    /// no step makes, such as a file.
    #[must_use]
    pub fn column_table(&self, node: &AssetId) -> Option<crate::inspector::ColumnTable> {
        // Of `node` itself: `inspector` answers for the spine's selection
        // first, which may be another table.
        let facts = inspector_for(
            &self.graph_full,
            &self.assets,
            &self.steps,
            &self.statuses,
            Some(node),
        );
        let step = facts.producing_step?;
        Some(crate::inspector::ColumnTable {
            table: facts.label,
            kind: seam_kind_word(&self.graph_full, &step),
            state: step_status_word(
                facts.status,
                facts.skip_reason,
                self.node_stale_state(node).is_some(),
            ),
            step,
        })
    }

    /// The content hash the run record gives the table `node`, when it gives
    /// one.
    #[must_use]
    pub fn content_hash_of(&self, node: &AssetId) -> Option<&str> {
        self.assets.get(node)?.content_hash.as_deref()
    }

    /// Whether any step in the Protocol has an edit recorded since the last run.
    #[must_use]
    pub fn has_stale_edits(&self) -> bool {
        !self.edits.is_empty()
    }

    /// The effective [`RunState`] for `step`, combining the adopted run
    /// contract's recorded outcome with [`super::EditOverlay`] staleness.
    /// Unsaved typed steps report [`RunState::NeverRun`].
    #[must_use]
    pub fn step_run_state(&self, step: &str) -> RunState {
        if self.typed.contains_key(step) {
            return RunState::NeverRun;
        }
        let recorded = self.steps.get(step).map_or(RunState::NeverRun, |s| {
            run_state_recorded(Some(s.state), s.skip_reason_kind())
        });
        self.edits.apply(step, recorded)
    }

    /// Whether `step` is a file-writing or publishing sink step (a generated
    /// `COPY ... TO` step, a SQL step whose model writes a file or whose run
    /// contract produced a file, directory, or remote output, or a publishing
    /// operator in `crate::preview_writes::is_publisher_op`).
    #[must_use]
    pub fn is_sink_step(&self, step: &str) -> bool {
        if self.generated.as_ref().is_some_and(|g| {
            g.steps
                .iter()
                .any(|s| s.name == step && crate::generated::writes_file(s))
        }) {
            return true;
        }
        if matches!(
            self.step_seam_kind(step),
            Some(SeamKind::Op { name, .. }) if crate::preview_writes::is_publisher_op(&name)
        ) {
            return true;
        }
        if !matches!(self.step_seam_kind(step), Some(SeamKind::Sql { .. })) {
            return false;
        }
        self.assets.values().any(|meta| {
            meta.produced_by.as_deref() == Some(step)
                && matches!(
                    meta.contract_kind,
                    brightfield_protocol::contract::ContractAssetKind::File
                        | brightfield_protocol::contract::ContractAssetKind::Directory
                        | brightfield_protocol::contract::ContractAssetKind::Remote
                )
        }) || self.sql_sources.get(step).is_some_and(|sql| {
            crate::sql_reading::may_write_a_file(sql)
                && crate::sql_reading::file_writes(sql).is_some_and(|fw| !fw.writes.is_empty())
        })
    }

    /// Whether any file/directory/remote output recorded by a real (non-preview)
    /// run for `step` was materialised or left in place as current.
    pub(super) fn step_produced_output_exists(&self, step: &str) -> bool {
        if self.run_is_preview {
            return false;
        }
        use brightfield_protocol::contract::ContractAssetKind;
        let is_file_output = |meta: &brightfield_protocol::contract_graph::AssetMeta| {
            meta.produced_by.as_deref() == Some(step)
                && matches!(
                    meta.contract_kind,
                    ContractAssetKind::File
                        | ContractAssetKind::Directory
                        | ContractAssetKind::Remote
                )
        };
        if self.assets.values().any(is_file_output) {
            return self
                .assets
                .values()
                .any(|meta| is_file_output(meta) && (meta.materialized || meta.in_place));
        }
        self.generated.as_ref().is_some_and(|g| {
            g.steps
                .iter()
                .any(|s| s.name == step && crate::generated::writes_file(s))
        }) && self.steps.get(step).is_some_and(|detail| {
            run_state_recorded(Some(detail.state), detail.skip_reason_kind()) == RunState::Fresh
        })
    }

    /// Post-Run output summary for a fresh or up-to-date file-writing sink
    /// `step`, or `None` when the step is not a sink, has not run, ran in a
    /// preview (which strips file writes;
    /// `preview_run_never_reports_sink_output_or_filled_file_marker`), failed,
    /// or is stale from a subsequent edit.
    ///
    /// Pass `cache` from [`crate::window::MeridianApp`] so recursive directory
    /// file counts are computed once per `(full_path, run_id)` rather than
    /// re-walked across UI frames.
    #[must_use]
    pub fn sink_output_summary(
        &self,
        step: &str,
        protocol_dir: Option<&std::path::Path>,
        cache: Option<&mut Option<SinkDirCache>>,
    ) -> Option<super::SinkOutputSummary> {
        use super::{SinkOutputSummary, SinkOutputTarget};
        use brightfield_protocol::contract::ContractAssetKind;

        if self.run_is_preview
            || self.step_run_state(step) != RunState::Fresh
            || !self.is_sink_step(step)
        {
            return None;
        }
        let run_id = self.run.as_ref().map(|r| r.run_id.clone());
        let dir = protocol_dir.or_else(|| self.protocol_dir());

        // Prefer the run contract's recorded output asset when present. For
        // multi-file publishers such as `parquet_export` (which may emit both
        // `dest` and a sidecar `.json` `descriptor_out`), prefer the primary
        // export file over the JSON descriptor rather than whichever asset id
        // sorts first.
        let is_parquet_export = matches!(
            self.step_seam_kind(step),
            Some(SeamKind::Op { name, .. }) if name == "parquet_export"
        );
        let matching_assets: Vec<&brightfield_protocol::contract_graph::AssetMeta> = self
            .assets
            .values()
            .filter(|meta| {
                meta.produced_by.as_deref() == Some(step)
                    && matches!(
                        meta.contract_kind,
                        ContractAssetKind::File
                            | ContractAssetKind::Directory
                            | ContractAssetKind::Remote
                    )
            })
            .collect();
        let recorded = if is_parquet_export && matching_assets.len() > 1 {
            let ext_is = |meta: &&brightfield_protocol::contract_graph::AssetMeta,
                          exts: &[&str]| {
                meta.path.as_deref().is_some_and(|p| {
                    let lower = p.to_ascii_lowercase();
                    exts.iter().any(|ext| lower.ends_with(ext))
                })
            };
            matching_assets
                .iter()
                .find(|m| ext_is(m, &[".parquet", ".pq"]))
                .or_else(|| matching_assets.iter().find(|m| !ext_is(m, &[".json"])))
                .or_else(|| matching_assets.first())
                .copied()
        } else {
            matching_assets.first().copied()
        };
        if let Some(meta) = recorded {
            if let Some(dest) = meta.path.as_deref().filter(|p| !p.is_empty()) {
                if meta.contract_kind == ContractAssetKind::Remote || is_remote_destination(dest) {
                    return Some(SinkOutputSummary {
                        step: step.to_string(),
                        target: SinkOutputTarget::Remote {
                            uri: dest.to_string(),
                        },
                    });
                }
                let full_path = resolve_local_output_path(dir, dest);
                let is_dir =
                    meta.contract_kind == ContractAssetKind::Directory || full_path.is_dir();
                if is_dir {
                    let (file_count, walked_bytes) =
                        cached_directory_measure(&full_path, run_id, cache);
                    return Some(SinkOutputSummary {
                        step: step.to_string(),
                        target: SinkOutputTarget::Directory {
                            destination: dest.to_string(),
                            full_path,
                            file_count,
                            bytes: meta.bytes.or(walked_bytes),
                        },
                    });
                }
                let bytes = meta
                    .bytes
                    .or_else(|| std::fs::metadata(&full_path).ok().map(|m| m.len()));
                return Some(SinkOutputSummary {
                    step: step.to_string(),
                    target: SinkOutputTarget::File {
                        destination: dest.to_string(),
                        full_path,
                        bytes,
                    },
                });
            }
        }

        // Fall back to the generated sink step's cached declared output or SQL
        // `COPY ... TO` target (for example when a run record recorded step
        // success without an asset entry for a remote URI).
        let (dest, kind) = self.sink_declared_output(step)?;
        if kind == brightfield_engine::SinkOutputKind::Url || is_remote_destination(&dest) {
            return Some(SinkOutputSummary {
                step: step.to_string(),
                target: SinkOutputTarget::Remote { uri: dest },
            });
        }
        let full_path = resolve_local_output_path(dir, &dest);
        if kind == brightfield_engine::SinkOutputKind::Directory || full_path.is_dir() {
            let (file_count, walked_bytes) = cached_directory_measure(&full_path, run_id, cache);
            return Some(SinkOutputSummary {
                step: step.to_string(),
                target: SinkOutputTarget::Directory {
                    destination: dest,
                    full_path,
                    file_count,
                    bytes: walked_bytes,
                },
            });
        }
        let bytes = std::fs::metadata(&full_path).ok().map(|m| m.len());
        Some(SinkOutputSummary {
            step: step.to_string(),
            target: SinkOutputTarget::File {
                destination: dest,
                full_path,
                bytes,
            },
        })
    }

    /// Declared `(path, kind)` for a generated or SQL sink `step`, reusing
    /// [`crate::generated::sink_destination`]'s `(step_name, model)` cache
    /// before falling back to the SQL `COPY ... TO` literal.
    fn sink_declared_output(
        &self,
        step: &str,
    ) -> Option<(String, brightfield_engine::SinkOutputKind)> {
        if let Some(gen_step) = self.generated.as_ref().and_then(|g| {
            g.steps
                .iter()
                .find(|s| s.name == step && crate::generated::writes_file(s))
        }) {
            if let Some(cached) =
                crate::generated::sink_destination(&gen_step.name, &gen_step.argument)
            {
                return Some(cached);
            }
            if let Some(to) = crate::sql_reading::file_writes(&gen_step.argument)
                .and_then(|fw| fw.writes.into_iter().find_map(|w| w.to))
            {
                let kind = if is_remote_destination(&to) {
                    brightfield_engine::SinkOutputKind::Url
                } else {
                    brightfield_engine::SinkOutputKind::File
                };
                return Some((to, kind));
            }
        }
        let sql = self
            .sql_sources
            .get(step)
            .filter(|sql| crate::sql_reading::may_write_a_file(sql))?;
        let to = crate::sql_reading::file_writes(sql)
            .and_then(|fw| fw.writes.into_iter().find_map(|w| w.to))?;
        let kind = if is_remote_destination(&to) {
            brightfield_engine::SinkOutputKind::Url
        } else {
            brightfield_engine::SinkOutputKind::File
        };
        Some((to, kind))
    }

    /// The stale run state for `step`, if any.
    #[must_use]
    pub fn step_stale_state(&self, step: &str) -> Option<RunState> {
        if self.typed.contains_key(step) {
            return None;
        }
        let status = self
            .statuses
            .get(step)
            .copied()
            .unwrap_or(SeamStatus::NotRun);
        if matches!(status, SeamStatus::Running | SeamStatus::Failed) {
            return None;
        }
        let recorded = self.steps.get(step).map_or(RunState::NeverRun, |s| {
            run_state_recorded(Some(s.state), s.skip_reason_kind())
        });
        let effective = self.edits.apply(step, recorded);
        effective.is_stale().then_some(effective)
    }

    /// The stale run state for the step producing `node`, if any.
    #[must_use]
    pub fn node_stale_state(&self, node: &AssetId) -> Option<RunState> {
        let graph = self
            .folded
            .graph
            .nodes
            .get(node)
            .or_else(|| self.graph_full.nodes.get(node))?;
        let step = graph.step.as_ref()?;
        self.step_stale_state(step)
    }

    /// Inspector facts for a picked step, drawn from the unfolded graph so
    /// steps inside folded families keep their full metadata and lineage.
    #[must_use]
    pub fn step_facts(&self, step: &StepId) -> Option<brightfield_protocol::StepFacts> {
        let stale = self.step_stale_state(step).is_some();
        brightfield_protocol::step_facts_for(
            &self.graph_full,
            &self.statuses,
            &self.steps,
            stale,
            step,
        )
    }

    /// All tabular outputs written by `step` on the full graph, in
    /// deterministic id order.
    #[must_use]
    pub fn step_tabular_outputs(&self, step: &str) -> Vec<AssetId> {
        self.graph_full
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.kind != AssetKind::Source
                    && node.kind.is_tabular()
                    && node.step.as_deref() == Some(step)
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Restore an earlier exclusive pick, and whether the reader chose it
    /// ([`Self::held_pick`]), when a canvas switch is declined.
    pub(crate) fn restore_pick(&mut self, (pick, chosen): (Option<super::Pick>, bool)) {
        self.pick = pick;
        self.keep_choice(chosen);
    }

    /// The node of the table the step `name` makes, found by its label in the
    /// graph.
    #[must_use]
    pub fn node_of_step_table(&self, name: &str) -> Option<&AssetId> {
        // The graph spells a table case folded, as DuckDB resolves it.
        let name = name.to_lowercase();
        viewable_nodes(&self.folded.graph)
            .find(|id| self.label_of(id).map(str::to_lowercase).as_deref() == Some(&*name))
            .or_else(|| {
                viewable_nodes(&self.graph_full)
                    .find(|id| self.label_of(id).map(str::to_lowercase).as_deref() == Some(&*name))
            })
    }

    /// Whether the run record says the step `name` has made its table: it ran
    /// and succeeded, or the run skipped it because its table was already
    /// current. A step whose last run failed has no table to work from, so it
    /// does not count. An edit since the run does not take the table away, so
    /// it is the record alone that answers.
    #[must_use]
    pub fn step_ran(&self, name: &str) -> bool {
        self.steps.get(name).is_some_and(|s| {
            run_state_recorded(Some(s.state), s.skip_reason_kind()) == RunState::Fresh
        })
    }

    /// Whether `step` is made from typed SQL and recorded in no file yet.
    #[must_use]
    pub fn is_typed(&self, step: &str) -> bool {
        self.typed.contains_key(step)
    }

    /// Note that the table the typed step `step` makes holds `rows` rows, for
    /// its row in the spine to say. A step that is not typed is left alone.
    pub fn set_typed_rows(&mut self, step: &str, rows: u64) {
        if let Some(count) = self.typed.get_mut(step) {
            *count = Some(rows);
        }
    }

    /// Select the table the step `name` makes, for the window to show what it
    /// has just made or opened. The reader did not pick it, so it is no choice
    /// (`a_selection_the_window_makes_is_no_choice`).
    pub fn select_step_table(&mut self, name: &str) {
        if let Some(id) = self.node_of_step_table(name).cloned() {
            self.select_id(id);
            self.keep_choice(false);
        }
    }

    /// Select the first non-source asset node produced by `step` (table, file,
    /// or dataset), falling back to the visible tile or drawer anchor if folded.
    /// The window's own selection, as in [`Self::select_step_table`].
    pub fn select_step_output(&mut self, step: &str) {
        if let Some(id) = self
            .folded
            .graph
            .nodes
            .iter()
            .find(|(_, node)| node.kind != AssetKind::Source && node.step.as_deref() == Some(step))
            .map(|(id, _)| id.clone())
            .or_else(|| self.folded.step_to_visible.get(step).cloned())
        {
            self.select_id(id);
            self.keep_choice(false);
        }
    }

    /// The step that produces `id` (excluding external `Source` nodes), if any.
    #[must_use]
    pub fn node_step(&self, id: &AssetId) -> Option<&str> {
        let node = self
            .folded
            .graph
            .nodes
            .get(id)
            .or_else(|| self.graph_full.nodes.get(id))?;
        (node.kind != AssetKind::Source)
            .then_some(node.step.as_deref())
            .flatten()
    }

    /// Whether the unfolded Protocol graph already contains a step named `name`
    /// (compared ASCII case-insensitively).
    #[must_use]
    pub fn has_step(&self, name: &str) -> bool {
        self.graph_full
            .seams
            .keys()
            .any(|s| s.eq_ignore_ascii_case(name))
    }

    /// **The step that makes the selected asset**: the step whose row stands
    /// above the selected row on the spine, and the one `remove-step` acts on.
    /// `None` with no asset selected, and on an input the Protocol reads off
    /// disk. A source host names the step that fetches from it rather than one
    /// that makes it, so it answers `None` too.
    #[must_use]
    pub fn selected_step(&self) -> Option<&StepId> {
        match self.pick.as_ref()? {
            super::Pick::Step(step) => Some(step),
            super::Pick::Asset(id) => {
                let node = self
                    .folded
                    .graph
                    .nodes
                    .get(id)
                    .or_else(|| self.graph_full.nodes.get(id))?;
                if node.kind == AssetKind::Source {
                    return None;
                }
                node.step.as_ref()
            }
        }
    }

    /// **The step `remove-step` would remove**: the selected asset's step
    /// ([`Self::selected_step`]), when this Protocol is one Brightfield saves
    /// ([`Self::source`]) and the step is recorded in its folder and is neither
    /// a load nor one of the model's (`fixed_steps`). A step kept and not yet
    /// saved is one too: no file holds it, so the window takes it back in
    /// place of drafting a removal.
    ///
    /// Whether later steps read it is not asked here: that refusal is said in
    /// a sentence naming them, so the verb is offered and refuses
    /// ([`Self::readers_of`]).
    #[must_use]
    pub fn removable_step(&self) -> Option<&StepId> {
        let step = self.selected_step()?;
        if self.fixed_steps.contains(step) {
            return None;
        }
        if self.typed.contains_key(step) {
            return Some(step);
        }
        self.source.as_ref()?;
        self.graph_full.seams.contains_key(step).then_some(step)
    }

    /// **The later steps that read what the step `step` makes**, in the order
    /// the Protocol runs them: each step through which an asset `step` makes
    /// flows on, by the lineage the graph draws from each step's SQL, its
    /// `depends_on` and its operator's input. Read off the unfolded graph, so a
    /// reader a family tile or a fold hides is still named.
    #[must_use]
    pub fn readers_of(&self, step: &str) -> Vec<String> {
        readers_in(&self.graph_full, step)
    }

    /// Later steps outside `steps` that read an asset made by a step in `steps`.
    #[must_use]
    pub fn readers_of_set(&self, steps: &BTreeSet<String>) -> Vec<String> {
        readers_of_set_in(&self.graph_full, steps)
    }

    /// The full set of step names deleting `step` removes (expanding a block to
    /// its inner steps and a block's sole remaining inner step to its enclosing
    /// block).
    #[must_use]
    pub fn removal_scope_of(
        &self,
        step: &str,
        already_removing: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        if let Some(reading) = self.reading() {
            return removal_scope_from_reading(reading, step, already_removing);
        }
        let dir = self
            .source()
            .map(|s| s.dir.as_path())
            .or_else(|| self.manifest_dir());
        if let Some(manifest) = dir.and_then(|dir| arc::spec::Manifest::load(dir).ok()) {
            return removal_scope_from_manifest(&manifest, step, already_removing).1;
        }
        BTreeSet::from([step.to_string()])
    }

    /// Expand a list of drafted step removals into the full set of step names
    /// they delete (including inner steps of removed blocks).
    #[must_use]
    pub fn expanded_removing(&self, removing: &[String]) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for step in removing {
            let scope = self.removal_scope_of(step, &out);
            out.extend(scope);
        }
        out
    }

    /// The tables the step `step` makes, by the labels the unfolded graph gives
    /// them, case folded as DuckDB resolves a name.
    #[must_use]
    pub fn tables_of_step(&self, step: &str) -> Vec<String> {
        self.graph_full
            .nodes
            .values()
            .filter(|node| node.kind.is_tabular() && node.step.as_deref() == Some(step))
            .map(|node| node.label.to_lowercase())
            .collect()
    }

    /// Mirror in the steps the chart document holds removed and not yet saved,
    /// so the spine strikes their rows through.
    pub fn set_removing(&mut self, steps: impl IntoIterator<Item = String>) {
        self.removing = steps.into_iter().collect();
    }

    /// Whether the step `step` is drawn removed, as [`Self::set_removing`]
    /// last mirrored it in.
    #[must_use]
    pub fn is_removing(&self, step: &str) -> bool {
        self.removing.contains(step)
    }

    /// Take the step `remove-step` was asked for this frame, if it was.
    pub fn take_remove_ask(&mut self) -> Option<StepId> {
        self.remove_ask.take()
    }

    /// Take whether `open-sources-browser` was asked for since the last call:
    /// `A`, from the spine or the graph, or the palette.
    pub fn take_browser_ask(&mut self) -> bool {
        std::mem::take(&mut self.browser_ask)
    }

    /// Take whether `organise-joins` was asked for since the last call: `o`,
    /// from the spine or the graph, or the palette.
    pub fn take_organise_ask(&mut self) -> bool {
        std::mem::take(&mut self.organise_ask)
    }

    /// `d d`: ask the window to remove the selected asset's step, or to put
    /// back one already removed. Nothing is asked on a step that cannot be
    /// removed.
    pub(super) fn ask_remove(&mut self) -> bool {
        let Some(step) = self.removable_step().cloned() else {
            return false;
        };
        self.remove_ask = Some(step);
        true
    }

    /// Mirror in which column the chart document has selected, a column with
    /// a tile and one without.
    ///
    /// A column selected anew on the dashboard moves the Outline's cursor to
    /// it: the mirror runs every frame, so only a
    /// change of column is a move.
    pub fn set_selected_column(&mut self, column: Option<&str>) {
        let next = column.map(str::to_string);
        if next.is_some() && next != self.selected_column {
            self.on_column_row = true;
        }
        self.selected_column = next;
    }

    /// Take the column a reader picked in the Columns tab, if one was picked
    /// this frame.
    pub fn take_column_pick(&mut self) -> Option<String> {
        self.column_pick.take()
    }

    /// The column the chart document has selected, whether or not the
    /// Outline's cursor is on it.
    #[must_use]
    pub fn selected_column(&self) -> Option<&str> {
        self.selected_column.as_deref()
    }

    /// **The column the Outline's cursor is on**, or `None` with the cursor
    /// on a spine row or on no row. What `z` and a channel put on the
    /// channel, and what the palette's `put-column-on-*` rows are offered for.
    #[must_use]
    pub fn outline_column(&self) -> Option<&str> {
        self.selected_column
            .as_deref()
            .filter(|_| self.on_column_row)
    }

    /// Take the column put on a channel from the Outline this frame, if one
    /// was: `z` and the channel, or the palette.
    pub fn take_column_put(&mut self) -> Option<(ShelfChannel, String)> {
        self.column_put.take()
    }

    /// Put the Outline's column on `channel`: recorded for the window, which
    /// keeps it on the hero's shelf. Nothing is recorded with the cursor on a
    /// spine row. Returns whether a column was put.
    pub(super) fn put_outline_column(&mut self, channel: ShelfChannel) -> bool {
        let Some(column) = self.outline_column().map(str::to_string) else {
            return false;
        };
        self.column_put = Some((channel, column));
        true
    }

    /// **The Outline's `z` and a channel, its `d d`, its `s`, its `A`, and its
    /// `o`**: what the window feeds the model while a dashboard holds the
    /// canvas and the Outline holds the keys. The rest of the Protocol grammar
    /// drives the graph, and is fed while the graph is on the canvas
    /// ([`Self::feed_events`]).
    ///
    /// Returns whether the key was taken: a `z`, or the channel's letter after
    /// one, a `d` while the selected asset's or step's step can be removed,
    /// `s`, which picks the selected asset's step, `A`, which opens the sources
    /// browser, or `o`, which organises the joins. Any other key after a `z` or
    /// a `d` lets the chord go and is not taken.
    pub fn feed_column_chord(&mut self, key: egui::Key, mods: egui::Modifiers) -> bool {
        self.feed_column_chord_on(key, mods, None)
    }

    /// [`Self::feed_column_chord`] with the canvas node fallback used when no
    /// spine asset is explicitly selected (for example on a fresh open).
    pub fn feed_column_chord_on(
        &mut self,
        key: egui::Key,
        mods: egui::Modifiers,
        canvas_node: Option<&AssetId>,
    ) -> bool {
        // `Escape` unwinds search focus, active filters, or steps sheet when
        // the Outline holds focus.
        if key == egui::Key::Escape && mods.is_none() && self.has_escape_target() {
            self.pending_z = false;
            self.pending_d = false;
            return self.key_dispatch("protocol-drill-out", canvas_node);
        }
        // While search is focused, other bare letters belong to the input field.
        if self.filter_search_focused {
            return false;
        }
        // `s` picks the selected asset's step from the spine as from the graph.
        if !self.pending_z && key == egui::Key::S && mods.is_none() {
            self.pending_d = false;
            if let Some(verb) = self.key_table.get("s").copied() {
                return self.key_dispatch(verb, canvas_node);
            }
            return false;
        }
        // `A` opens the sources browser from the spine as it does from the
        // graph: it is a key of the Protocol, not of the graph.
        if !self.pending_z && key == egui::Key::A && mods.shift_only() {
            self.pending_d = false;
            if let Some(verb) = self.key_table.get("shift-a").copied() {
                return self.key_dispatch(verb, canvas_node);
            }
            return false;
        }
        // `o` organises the Protocol's joins from the spine as from the graph.
        if !self.pending_z && key == egui::Key::O && mods.is_none() {
            self.pending_d = false;
            if let Some(verb) = self.key_table.get("o").copied() {
                return self.key_dispatch(verb, canvas_node);
            }
            return false;
        }
        // `d d` on a spine row whose step can be removed, as with the graph on
        // the canvas: the Outline holds the keys, so the chart's own `d` is not
        // pressed by it.
        if key == egui::Key::D && mods.is_none() && self.removable_step().is_some() {
            self.pending_z = false;
            if std::mem::take(&mut self.pending_d) {
                if let Some(verb) = self.key_table.get(REMOVE_STEP_KEYS).copied() {
                    self.key_dispatch(verb, canvas_node);
                }
            } else {
                self.pending_d = true;
            }
            return true;
        }
        self.pending_d = false;
        if self.pending_z {
            self.pending_z = false;
            let verb = self.chord_verb(key).filter(|v| {
                mods.is_none() && (*v == "toggle-fold" || put_column_channel(v).is_some())
            });
            return match verb {
                Some(verb) => {
                    self.key_dispatch(verb, None);
                    true
                }
                None => false,
            };
        }
        if key == egui::Key::Z && mods.is_none() {
            self.pending_z = true;
            return true;
        }
        false
    }

    /// Let a pending `z` go: the keys it was waiting for went elsewhere.
    pub fn drop_chord(&mut self) {
        self.pending_z = false;
        self.pending_d = false;
    }

    /// The verb the registry binds to `z` then `key` in the Protocol context.
    pub(super) fn chord_verb(&self, key: egui::Key) -> Option<&'static str> {
        let letter = chord_letter(key)?;
        self.key_table.get(&format!("z {letter}")).copied()
    }

    /// Open the list of `channel`'s columns, headed with `tile`, the
    /// cursor on the column `channels` binds to the channel.
    pub fn open_column_list(&mut self, tile: &str, channel: ShelfChannel, channels: ShelfChannels) {
        // Omit parent `STRUCT(...)` entries when their profiled leaf fields
        // (`<parent>.<field>`) are listed beside them, matching
        // `active_layer_profiles` and `list_columns_from_profiles`.
        let is_expanded_parent = |c: &ColumnFacts| {
            brightfield_engine::parse_struct_fields(&c.storage).is_some()
                && self.columns.iter().any(|other| {
                    other
                        .column
                        .strip_prefix(c.column.as_str())
                        .is_some_and(|rest| rest.starts_with('.'))
                })
        };
        let chartable: Vec<ColumnFacts> = self
            .columns
            .iter()
            .filter(|c| !is_expanded_parent(c))
            .cloned()
            .collect();
        let columns = chartable
            .iter()
            .map(|c| ListColumn {
                name: c.column.clone(),
                kind: c.leaf.clone(),
                moments: c.moments.clone(),
            })
            .collect();
        let marks = crate::column_mark::ColumnMarkIndex::from_facts(&chartable);
        self.open_column_list_with_columns(tile, channel, channels, columns);
        self.set_column_list_column_marks(marks);
    }

    /// Hand the open shelf column list the table's [`crate::column_mark::ColumnMarkIndex`].
    pub fn set_column_list_column_marks(&mut self, marks: crate::column_mark::ColumnMarkIndex) {
        if let Some(list) = self.column_list.as_mut() {
            list.set_column_marks(marks);
        }
    }

    /// As [`Self::open_column_list`], offering an explicit column list (used
    /// when the shelf's active layer reads a table other than the held one).
    pub fn open_column_list_with_columns(
        &mut self,
        tile: &str,
        channel: ShelfChannel,
        channels: ShelfChannels,
        columns: Vec<ListColumn>,
    ) {
        self.column_list = Some(ColumnList::new(ColumnListRequest {
            tile: tile.to_string(),
            channel,
            channels,
            columns,
        }));
        self.list_reports.clear();
    }

    /// Tell the open list what the plot binds now, after a kept column was taken
    /// back: its cursor goes to the column its channel holds again
    /// ([`ColumnList::rebind`]). Nothing when no list is open.
    pub fn rebind_column_list(&mut self, channels: ShelfChannels) {
        if let Some(list) = self.column_list.as_mut() {
            list.rebind(channels);
        }
    }

    /// Hand the open list the channels the plot binds after a keep landed
    /// late, and the settings and marks read from them, moving its cursor to
    /// the row held when it rested on the row held before
    /// ([`ColumnList::rehold`]). Nothing when no list is open.
    pub fn rehold_column_list(
        &mut self,
        channels: ShelfChannels,
        settings: Option<ChannelSettings>,
        marks: Option<Vec<ListMark>>,
    ) {
        if let Some(list) = self.column_list.as_mut() {
            list.rehold(channels, settings, marks);
        }
    }

    /// Hand the open list what the settings of the mark, x, y and colour read, which
    /// the window reads from the plot the list belongs to ([`ColumnList::set_settings`]). Nothing
    /// when no list is open.
    pub fn set_column_list_settings(&mut self, settings: ChannelSettings) {
        if let Some(list) = self.column_list.as_mut() {
            list.set_settings(settings);
        }
    }

    /// Update the open list's out-of-range row counts without disturbing its
    /// cursor or open field ([`ColumnList::set_rows_past`]). Nothing when no
    /// list is open.
    pub fn set_column_list_rows_past(&mut self, past: brightfield_render::past_ends::PastEnds) {
        if let Some(list) = self.column_list.as_mut() {
            list.set_rows_past(past);
        }
    }

    /// Hand the open list the Mosaic marks judged against the plot the list
    /// belongs to ([`ColumnList::set_marks`]). Nothing when no list is open.
    pub fn set_column_list_marks(&mut self, marks: Vec<ListMark>) {
        if let Some(list) = self.column_list.as_mut() {
            list.set_marks(marks);
        }
    }

    /// Turn the open list to its settings with the cursor on `row`
    /// ([`ColumnList::open_on_row`]). Says whether it did; false when no list is
    /// open or its channel has no such row.
    pub fn open_column_list_on_row(&mut self, row: &str) -> bool {
        self.column_list
            .as_mut()
            .is_some_and(|list| list.open_on_row(row))
    }

    /// Close the shelf cell's list of columns.
    pub fn close_column_list(&mut self) {
        self.column_list = None;
        self.list_reports.clear();
    }

    /// The open list, if a shelf cell is active.
    #[must_use]
    pub fn column_list(&self) -> Option<&ColumnList> {
        self.column_list.as_ref()
    }

    /// Draw the open list as a card hung from the band's cell for its channel,
    /// inside `bounds`. `cells` are the band's, as it drew them. Nothing when
    /// no list is open.
    ///
    /// What the card decides (the pointer over a row, a click on one, a click
    /// outside it) is held for the next [`Self::feed_column_list`], where it
    /// joins what the list's keys decide. `allow_outside_close` is passed
    /// through to [`ColumnList::show_card_with_dismiss`].
    pub fn show_column_list_card(
        &mut self,
        ctx: &egui::Context,
        cells: &[egui::Rect],
        bounds: egui::Rect,
        mode: Mode,
        allow_outside_close: bool,
    ) -> Option<CardDrawn> {
        let list = self.column_list.as_mut()?;
        let cell = *cells.get(list.channel().index())?;
        let mut card = list.show_card_with_dismiss(ctx, cell, bounds, mode, allow_outside_close);
        if !card.list.reports.is_empty() {
            ctx.request_repaint();
        }
        self.list_reports.append(&mut card.list.reports);
        Some(card)
    }

    /// Hand the open list `events`, and take what it reports, with what a click
    /// on one of its rows reported since the last call. Empty when no list is
    /// open.
    pub fn feed_column_list(&mut self, events: &[egui::Event]) -> Vec<ListReport> {
        let mut out = std::mem::take(&mut self.list_reports);
        if let Some(list) = self.column_list.as_mut() {
            out.extend(list.feed_events(events));
            self.keys_answered.append(&mut list.take_keys_answered());
        }
        out
    }

    /// Record that `column` was picked in the Columns tab.
    pub(crate) fn pick_column(&mut self, column: &str) {
        self.column_pick = Some(column.to_string());
        self.selected_column = Some(column.to_string());
        self.on_column_row = true;
    }

    /// Select `id` on the spine, the cursor with it: the click, the jump,
    /// `h j k l`, a drill and a fold each end here, so the Outline's cursor
    /// leaves a column for a spine row ([`Self::on_column_row`]).
    pub(super) fn select_on_spine(&mut self, id: Option<AssetId>) {
        self.chosen = id.is_some();
        self.pick = id.map(super::Pick::Asset);
        self.on_column_row = false;
    }

    /// The inspector facts for the current selection, or for `canvas_node`
    /// when no asset is explicitly selected — see
    /// [`ProtocolModel::has_selection`], which this agrees with: the two are
    /// read together in `InspectorPane::empty_state` and its `ui`, off the
    /// same subject, so the pane cannot promise a field it then has no
    /// content for —
    /// `switching_to_operator_on_a_fresh_open_describes_the_canvas_held_table`
    /// reads both off one frame.
    #[must_use]
    pub fn inspector(&self, canvas_node: Option<&AssetId>) -> InspectorFacts {
        if self.picked_step().is_some() {
            return InspectorFacts::empty();
        }
        let target = self.selected().or(canvas_node);
        let graph = if target.is_some_and(|id| self.folded.graph.nodes.contains_key(id)) {
            &self.folded.graph
        } else {
            &self.graph_full
        };
        inspector_for_with_cte(
            graph,
            &self.assets,
            &self.steps,
            &self.statuses,
            Some(&self.cte_measurements),
            target,
        )
    }

    /// Measured CTE schemas (`DESCRIBE`) and estimated row counts (`EXPLAIN`)
    /// for currently expanded CTE nodes.
    #[must_use]
    pub fn cte_measurements(&self) -> &BTreeMap<AssetId, CteMeasurement> {
        &self.cte_measurements
    }

    /// Replace the cached CTE measurements (called when a read-only DuckDB
    /// measurement finishes or when expanded CTEs are cleared).
    pub fn set_cte_measurements(&mut self, measurements: BTreeMap<AssetId, CteMeasurement>) {
        self.cte_measurements = measurements;
    }

    /// SQL source text for each step whose CTEs are currently expanded in
    /// [`Self::fold_state`]. Empty when no CTEs are expanded.
    #[must_use]
    pub fn expanded_cte_sql(&self) -> BTreeMap<StepId, String> {
        self.fold_state
            .cte_expanded
            .iter()
            .filter_map(|step| {
                self.sql_sources
                    .get(step)
                    .map(|sql| (step.clone(), sql.clone()))
            })
            .collect()
    }

    /// The checks the last run made of the asset `id`, in run order, each
    /// with what the record says it found
    /// ([`brightfield_protocol::checks::checks_reading`]).
    #[must_use]
    pub fn checks_on(&self, id: &AssetId) -> Vec<CheckSection> {
        brightfield_protocol::checks::checks_reading(&self.graph_full, &self.steps, id)
            .into_iter()
            .cloned()
            .collect()
    }

    /// The measures the last run took of the asset `id`, each with the value
    /// the comparison run recorded
    /// ([`brightfield_protocol::checks::measures_of`]).
    #[must_use]
    pub fn measures_on(&self, id: &AssetId) -> Vec<brightfield_protocol::checks::MeasureMove> {
        brightfield_protocol::checks::measures_of(
            &self.graph_full,
            &self.steps,
            &self.previous_measures,
            id,
        )
    }

    /// The folder holding the manifest this model was loaded from on disk, when
    /// loaded offline (`None` for in-memory starts and empty documents).
    #[must_use]
    pub fn manifest_dir(&self) -> Option<&Path> {
        self.manifest_dir.as_deref()
    }

    /// The step the Step section describes: the picked step, or the one that
    /// makes the selected node, or the canvas's where nothing is selected.
    #[must_use]
    pub fn inspected_step(&self, canvas_node: Option<&AssetId>) -> Option<&str> {
        let node = match self.pick.as_ref() {
            Some(super::Pick::Step(step)) => return Some(step.as_str()),
            Some(super::Pick::Asset(id)) => id,
            None => canvas_node?,
        };
        self.folded
            .graph
            .nodes
            .get(node)
            .or_else(|| self.graph_full.nodes.get(node))?
            .step
            .as_deref()
    }

    /// The step the Step section describes when it is an operator step
    /// (`SeamKind::Op`), or `None` for non-operator steps and unselected
    /// states.
    #[must_use]
    pub fn inspected_operator_step(&self, canvas_node: Option<&AssetId>) -> Option<&str> {
        self.inspected_step(canvas_node)
            .filter(|step| matches!(self.step_seam_kind(step), Some(SeamKind::Op { .. })))
    }

    /// The step the Step section describes when it is a SQL step.
    #[must_use]
    pub fn inspected_sql_step(&self, canvas_node: Option<&AssetId>) -> Option<&str> {
        self.inspected_step(canvas_node)
            .filter(|step| matches!(self.step_seam_kind(step), Some(SeamKind::Sql { .. })))
    }

    /// What the last run recorded of `step`, or `None` where no run reached it.
    #[must_use]
    pub fn recorded_step(&self, step: &str) -> Option<&StepView> {
        self.steps.get(step)
    }

    /// Whether `step` is a step the Protocol's manifest holds, as against one
    /// kept in the window and saved to no file yet.
    #[must_use]
    pub fn is_saved_step(&self, step: &str) -> bool {
        !self.is_typed(step) && self.graph_full.seams.contains_key(step)
    }

    /// Whether `step` is an operator step (`op:`) the Protocol's manifest
    /// holds, as against one kept in the window and saved to no file yet: the
    /// steps **Edit step** rewrites in place.
    #[must_use]
    pub fn is_saved_operator_step(&self, step: &str) -> bool {
        if self.is_typed(step) {
            return false;
        }
        self.graph_full
            .seams
            .get(step)
            .is_some_and(|seam| matches!(seam.kind, SeamKind::Op { .. }))
    }

    /// The four crumbs that place a view of `node`, which the window's title
    /// reads: the file `node`'s
    /// step read, the step's own name, `node`'s name and `view`.
    ///
    /// `None` where `lineage_crumbs` is — a caller with the window's
    /// title to fall back to should use that instead rather than draw a
    /// partial line.
    #[must_use]
    pub fn view_crumbs(&self, node: &AssetId, view: NodeView) -> Option<Vec<String>> {
        let mut crumbs = self.lineage_crumbs(node)?;
        crumbs.push(view.label().to_string());
        Some(crumbs)
    }

    /// The crumbs that place a dashboard node on the canvas: the
    /// lineage of the table it reads, then **the dashboard's own label as the
    /// node** — where a view of the table would have put a view's word.
    #[must_use]
    pub fn dashboard_crumbs(&self, dashboard: &AssetId) -> Option<Vec<String>> {
        let node = self.graph_full.nodes.get(dashboard)?;
        let reads = self
            .graph_full
            .edges
            .iter()
            .find(|edge| &edge.to == dashboard)?;
        let mut crumbs = self.lineage_crumbs(&reads.from)?;
        crumbs.push(node.label.clone());
        Some(crumbs)
    }

    /// Where `node` sits, most general first: the file `node`'s step read, the
    /// step's own name and `node`'s name.
    fn lineage_crumbs(&self, node: &AssetId) -> Option<Vec<String>> {
        let asset = self.graph_full.nodes.get(node)?;
        let step = asset.step.clone()?;
        let file = self
            .graph_full
            .edges
            .iter()
            .find(|edge| &edge.to == node)
            .and_then(|edge| self.graph_full.nodes.get(&edge.from))
            .map(|from| {
                Path::new(&from.label)
                    .file_name()
                    .map_or_else(|| from.label.clone(), |f| f.to_string_lossy().into_owned())
            })?;
        Some(vec![file, step, asset.label.clone()])
    }

    /// The pane header's title for `node`: the node's own label without a
    /// preceding step breadcrumb (the spine and Esc carry navigation).
    #[must_use]
    pub fn header_crumbs(&self, node: &AssetId) -> Option<Vec<String>> {
        let asset = self.graph_full.nodes.get(node)?;
        Some(vec![asset.label.clone()])
    }

    /// The display label of `node`, falling back to its raw id when absent.
    #[must_use]
    pub fn node_label<'a>(&'a self, node: &'a AssetId) -> &'a str {
        self.folded
            .graph
            .nodes
            .get(node)
            .or_else(|| self.graph_full.nodes.get(node))
            .map_or(node.as_str(), |n| n.label.as_str())
    }

    /// The measured row count of `node`, when a run recorded one.
    #[must_use]
    pub fn node_row_count(&self, node: &AssetId) -> Option<u64> {
        self.assets.get(node).and_then(|meta| meta.row_count)
    }

    /// Resolve an asset id from the full graph to the node representing it in
    /// the currently folded graph: the asset itself when visible, its folded
    /// tile or drawer anchor when collapsed, or `None` when absent.
    #[must_use]
    pub fn collapsed_target_for_asset(&self, id: &AssetId) -> Option<AssetId> {
        if self.folded.graph.nodes.contains_key(id) {
            return Some(id.clone());
        }
        self.folded
            .full_to_visible
            .get(id)
            .filter(|vis| self.folded.graph.nodes.contains_key(*vis))
            .cloned()
    }

    /// Whether `node` is a tabular asset (table or view).
    #[must_use]
    pub fn is_tabular_node(&self, node: &AssetId) -> bool {
        self.folded
            .graph
            .nodes
            .get(node)
            .or_else(|| self.graph_full.nodes.get(node))
            .is_some_and(|n| n.kind.is_tabular())
    }

    /// The companion failed-rows quarantine table (`<table>__failed`) for
    /// `table_node` when it exists in the Protocol graph and holds at least
    /// one failed row (`row_count > 0`).
    #[must_use]
    pub fn quarantine_for_table(
        &self,
        table_node: &AssetId,
    ) -> Option<(AssetId, crate::spine::QuarantineBadgeInfo)> {
        let table = self.graph_full.nodes.get(table_node)?;
        if !table.kind.is_tabular() || table.label.ends_with("__failed") {
            return None;
        }
        let wanted = format!("{}__failed", table.label);
        self.graph_full.nodes.iter().find_map(|(id, node)| {
            if !node.kind.is_tabular() || !node.label.eq_ignore_ascii_case(&wanted) {
                return None;
            }
            let failed_rows = self.node_row_count(id).filter(|&n| n > 0)?;
            Some((
                id.clone(),
                crate::spine::QuarantineBadgeInfo {
                    table_name: node.label.clone(),
                    failed_rows,
                },
            ))
        })
    }

    /// The parent table `<table>` for a failed-rows quarantine node
    /// (`<table>__failed`), returning `(parent_asset_id, parent_label)`.
    #[must_use]
    pub fn parent_of_quarantine(&self, quarantine_node: &AssetId) -> Option<(AssetId, String)> {
        let node = self.graph_full.nodes.get(quarantine_node)?;
        if !node.kind.is_tabular() {
            return None;
        }
        let base = node.label.strip_suffix("__failed")?;
        if base.is_empty() {
            return None;
        }
        self.graph_full.nodes.iter().find_map(|(id, parent)| {
            (parent.kind.is_tabular() && parent.label.eq_ignore_ascii_case(base))
                .then(|| (id.clone(), parent.label.clone()))
        })
    }

    /// Whether `node` is a tabular asset whose rows a non-preview run produced:
    /// its asset was materialised (or measured when skipped as current) by a
    /// recorded run, and its producing step is not a typed draft waiting to be
    /// saved.
    #[must_use]
    pub fn node_has_run(&self, node: &AssetId) -> bool {
        if self.run_is_preview() {
            return false;
        }
        let Some(asset) = self
            .folded
            .graph
            .nodes
            .get(node)
            .or_else(|| self.graph_full.nodes.get(node))
        else {
            return false;
        };
        if !asset.kind.is_tabular() {
            return false;
        }
        if asset
            .step
            .as_deref()
            .is_some_and(|step| self.typed.contains_key(step))
        {
            return false;
        }
        if self
            .assets
            .get(node)
            .is_some_and(|meta| meta.materialized || meta.row_count.is_some())
        {
            return true;
        }
        asset.step.as_deref().is_some_and(|step| {
            self.steps.get(step).is_some_and(|detail| {
                run_state_recorded(Some(detail.state), detail.skip_reason_kind()) == RunState::Fresh
            })
        })
    }

    /// The pane header's size note beside the title for `node`: its measured or
    /// held row count (`"19,028 rows"`), falling back to its kind label when no
    /// row count is known.
    #[must_use]
    pub fn size_note(&self, node: &AssetId, held_rows: Option<u64>) -> Option<String> {
        let asset = self
            .folded
            .graph
            .nodes
            .get(node)
            .or_else(|| self.graph_full.nodes.get(node))?;
        let kind = brightfield_protocol::panel::kind_label(asset.kind);
        let rows = self
            .assets
            .get(node)
            .and_then(|meta| meta.row_count)
            .or_else(|| {
                (self.table.as_ref() == Some(node))
                    .then_some(held_rows)
                    .flatten()
            });
        Some(match rows {
            Some(rows) => rows_output(rows),
            None => kind.to_string(),
        })
    }

    /// Seam transform class for `step` on the full graph.
    #[must_use]
    pub fn step_seam_kind(&self, step: &str) -> Option<SeamKind> {
        self.graph_full
            .seams
            .get(step)
            .or_else(|| self.folded.graph.seams.get(step))
            .map(|s| s.kind.clone())
    }

    /// How long the recorded run's steps took together, in milliseconds: the sum of the
    /// durations its record holds. `None` without a recorded duration, or without a record.
    #[must_use]
    pub fn run_duration_ms(&self) -> Option<u64> {
        self.steps
            .values()
            .filter_map(|step| step.duration_ms)
            .reduce(u64::saturating_add)
    }

    /// Last recorded duration of `step` in milliseconds, when measured.
    #[must_use]
    pub fn step_duration_ms(&self, step: &str) -> Option<u64> {
        self.steps.get(step).and_then(|s| s.duration_ms)
    }

    /// Previous comparison run's scalar measure value for `step`, if recorded.
    #[must_use]
    pub fn step_previous_measure(&self, step: &str) -> Option<f64> {
        self.previous_measures.get(step).copied().flatten()
    }

    /// Mark saved `steps` and their downstream lineage stale in `EditOverlay`,
    /// keeping the Steps sheet's `status` column aligned with the Spine and
    /// Inspector (`mark_steps_edited_and_open_for_reload_keep_steps_sheet_and_through_arc_edits_in_sync`).
    pub fn mark_steps_edited(&mut self, steps: &[String]) {
        for step in steps {
            self.edits.mark_edited(step.clone(), &self.graph_full);
        }
        super::run_state::overtake_up_to_date(self.sheet.rows_mut(), &self.edits);
    }

    /// The adopted run's id, when a run record is loaded on this Protocol.
    #[must_use]
    pub fn adopted_run_id(&self) -> Option<&str> {
        self.run.as_ref().map(|r| r.run_id.as_str())
    }

    /// Steps currently marked edited in `EditOverlay`.
    #[must_use]
    pub fn edited_steps(&self) -> Vec<String> {
        self.edits.edited_steps().map(str::to_owned).collect()
    }

    /// Whether `step` has a recorded outcome in the adopted run (succeeded,
    /// skipped as current, or failed rather than `NeverRun`).
    #[must_use]
    pub fn step_in_adopted_run(&self, step: &str) -> bool {
        self.steps.get(step).is_some_and(|s| {
            run_state_recorded(Some(s.state), s.skip_reason_kind()) != RunState::NeverRun
        })
    }

    /// Labels of assets read and written by `step` on the full graph.
    #[must_use]
    pub fn step_reads_and_writes(&self, step: &str) -> (Vec<String>, Vec<String>) {
        let mut reads = BTreeSet::new();
        let mut writes = BTreeSet::new();
        for (id, node) in &self.graph_full.nodes {
            if node.step.as_deref() == Some(step)
                || self.graph_full.first_producers.get(id).map(String::as_str) == Some(step)
            {
                writes.insert(node.label.clone());
            } else if self.steps.get(step).is_some_and(|s| s.reads.contains(id)) {
                reads.insert(node.label.clone());
            }
        }
        for edge in &self.graph_full.edges {
            if edge.from == edge.to && edge.via.as_deref() == Some(step) {
                if let Some(node) = self.graph_full.nodes.get(&edge.from) {
                    reads.insert(node.label.clone());
                    writes.insert(node.label.clone());
                }
                continue;
            }
            let goes_through = edge.via.as_deref() == Some(step)
                || self
                    .graph_full
                    .nodes
                    .get(&edge.to)
                    .is_some_and(|n| n.step.as_deref() == Some(step));
            if goes_through {
                if let Some(node) = self.graph_full.nodes.get(&edge.from) {
                    if self.graph_full.earliest_producer(&edge.from) != Some(step) {
                        reads.insert(node.label.clone());
                    }
                }
            }
        }
        (reads.into_iter().collect(), writes.into_iter().collect())
    }

    /// Upstream `(table_label, producer_step)` pairs read by `step` on the full graph.
    #[must_use]
    pub fn step_upstream_tables(&self, step: &str) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        let mut seen = BTreeSet::new();
        for edge in &self.graph_full.edges {
            let goes_through = edge.via.as_deref() == Some(step)
                || self
                    .graph_full
                    .nodes
                    .get(&edge.to)
                    .is_some_and(|n| n.step.as_deref() == Some(step));
            if !goes_through {
                continue;
            }
            if let Some(node) = self.graph_full.nodes.get(&edge.from) {
                if !node.kind.is_tabular() {
                    continue;
                }
                if let Some(producer) = self
                    .graph_full
                    .earliest_producer(&edge.from)
                    .filter(|p| *p != step)
                {
                    let key = (node.label.clone(), producer.to_owned());
                    if seen.insert(key.clone()) {
                        pairs.push(key);
                    }
                }
            }
        }
        pairs
    }

    /// Tabular assets mutated in place by steps ordered after `step` in the
    /// Protocol graph.
    #[must_use]
    pub fn step_later_in_place_tables(&self, step: &str) -> BTreeSet<String> {
        let Some(step_idx) = self.graph_full.seams.get(step).map(|s| s.index) else {
            return BTreeSet::new();
        };
        let mut existing: BTreeSet<String> = BTreeSet::new();
        for (id, node) in &self.graph_full.nodes {
            if !node.kind.is_tabular() {
                continue;
            }
            if let Some(producer) = self.graph_full.earliest_producer(id) {
                if self
                    .graph_full
                    .seams
                    .get(producer)
                    .is_some_and(|s| s.index <= step_idx)
                {
                    existing.insert(node.label.to_lowercase());
                }
            }
        }
        let mut mutated = BTreeSet::new();
        for (later_step, seam) in &self.graph_full.seams {
            if seam.index <= step_idx {
                continue;
            }
            let (reads, writes) = self.step_reads_and_writes(later_step);
            let reads_lower: BTreeSet<String> = reads.iter().map(|r| r.to_lowercase()).collect();
            for write in writes {
                let lower = write.to_lowercase();
                if reads_lower.contains(&lower) || existing.contains(&lower) {
                    mutated.insert(lower);
                }
            }
        }
        mutated
    }
}

/// Whether `destination` carries a URI scheme (`s3://`, `r2://`, `gcs://`,
/// `az://`, `https://`, ...), as opposed to a local filesystem path.
fn is_remote_destination(destination: &str) -> bool {
    let Some((scheme, _)) = destination.split_once("://") else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Resolve a local destination string against `protocol_dir`, expanding a
/// leading `~/` against the person's home folder.
fn resolve_local_output_path(
    protocol_dir: Option<&std::path::Path>,
    dest: &str,
) -> std::path::PathBuf {
    if let Some(rest) = dest.strip_prefix("~/") {
        let home = crate::protocols_dir::home();
        if !home.as_os_str().is_empty() {
            return home.join(rest);
        }
    }
    let path = std::path::Path::new(dest);
    if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(dir) = protocol_dir {
        dir.join(path)
    } else {
        path.to_path_buf()
    }
}

/// One-entry cache of a written directory sink's `(file_count, total_bytes)`
/// keyed by `(full_path, run_id)` so `draw` never walks a directory tree on
/// every frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SinkDirCache {
    full_path: std::path::PathBuf,
    run_id: Option<String>,
    file_count: Option<usize>,
    bytes: Option<u64>,
}

/// Measure a written directory tree at most once per `(full_path, run_id)`
/// when a window cache is provided. Returns `(None, None)` when the directory
/// or any subdirectory cannot be read on disk (failing closed).
fn cached_directory_measure(
    full_path: &std::path::Path,
    run_id: Option<String>,
    cache: Option<&mut Option<SinkDirCache>>,
) -> (Option<usize>, Option<u64>) {
    if let Some(slot) = cache {
        if let Some(cached) = slot.as_ref() {
            if cached.full_path == full_path && cached.run_id == run_id {
                return (cached.file_count, cached.bytes);
            }
        }
        let (file_count, bytes) = match super::inspector_pane::measure_directory_tree(full_path) {
            Some((count, walked_bytes)) => (Some(count), walked_bytes),
            None => (None, None),
        };
        *slot = Some(SinkDirCache {
            full_path: full_path.to_path_buf(),
            run_id,
            file_count,
            bytes,
        });
        (file_count, bytes)
    } else {
        match super::inspector_pane::measure_directory_tree(full_path) {
            Some((count, walked_bytes)) => (Some(count), walked_bytes),
            None => (None, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use brightfield_protocol::graph::build_graph;
    use brightfield_protocol::manifest::parse_manifest_str;
    use brightfield_protocol::Flow;

    use crate::protocol::{ProtocolInputs, ProtocolModel};

    #[test]
    fn later_create_or_replace_rewrite_preserves_earliest_producer_and_in_place_guard() {
        let yaml = "\
name: rewrite_demo
steps:
  - name: seed
    sql: models/seed.sql
  - name: summarise
    sql: models/summarise.sql
  - name: rewrite
    sql: models/rewrite.sql
";
        let manifest = parse_manifest_str(yaml).expect("manifest parses");
        let sources = BTreeMap::from([
            (
                "seed".to_owned(),
                Ok("CREATE TABLE orders AS SELECT 1 AS id;".to_owned()),
            ),
            (
                "summarise".to_owned(),
                Ok("CREATE TABLE summary AS SELECT * FROM orders;".to_owned()),
            ),
            (
                "rewrite".to_owned(),
                Ok(
                    "CREATE OR REPLACE TABLE orders AS SELECT * FROM orders WHERE id > 0;"
                        .to_owned(),
                ),
            ),
        ]);
        let graph = build_graph(&manifest, &sources);
        let mut inputs = ProtocolInputs::empty();
        inputs.graph_full = graph;
        let model = ProtocolModel::new(inputs, Flow::Horizontal);

        assert_eq!(
            model.step_later_in_place_tables("summarise"),
            BTreeSet::from(["orders".to_owned()])
        );
        assert_eq!(
            model.step_upstream_tables("summarise"),
            vec![("orders".to_owned(), "seed".to_owned())]
        );
        assert_eq!(
            model.step_upstream_tables("rewrite"),
            vec![("orders".to_owned(), "seed".to_owned())]
        );
    }

    #[test]
    fn collapsed_target_for_asset_resolves_visible_family_and_absent_nodes() {
        let yaml = "\
name: fam
steps:
  - name: fetch_x_q1
    op: http_fetch@1
    with: { url: 'https://h.example/q1.zip', out: build/z/q1.zip }
  - name: extract_x_q1
    op: archive_extract@1
    with: { archive: build/z/q1.zip, dest: build/x/q1, members: [p.tsv] }
  - name: fetch_x_q2
    op: http_fetch@1
    with: { url: 'https://h.example/q2.zip', out: build/z/q2.zip }
  - name: extract_x_q2
    op: archive_extract@1
    with: { archive: build/z/q2.zip, dest: build/x/q2, members: [p.tsv] }
  - name: load
    sql: models/load.sql
    depends_on: [build/x/q1/p.tsv, build/x/q2/p.tsv]
";
        let manifest = parse_manifest_str(yaml).expect("manifest parses");
        let sources = BTreeMap::from([(
            "load".to_owned(),
            Ok("CREATE TABLE loaded AS SELECT * FROM read_csv('build/x/*/p.tsv');".to_owned()),
        )]);
        let full = build_graph(&manifest, &sources);
        let collapsed = brightfield_protocol::collapse_families(&full);
        let family_tile_id = collapsed
            .nodes
            .iter()
            .find_map(|(id, n)| {
                (n.kind == brightfield_protocol::graph::AssetKind::Family).then(|| id.clone())
            })
            .expect("collapsed graph has family tile");
        let member_asset = full
            .nodes
            .iter()
            .find_map(|(id, n)| {
                (n.step.as_deref() == Some("extract_x_q1") && !collapsed.nodes.contains_key(id))
                    .then(|| id.clone())
            })
            .expect("member asset is hidden in collapsed graph");
        let visible_asset = collapsed
            .nodes
            .iter()
            .find_map(|(id, n)| (n.step.as_deref() == Some("load")).then(|| id.clone()))
            .expect("load asset is visible in collapsed graph");

        let mut inputs = ProtocolInputs::empty();
        inputs.graph_full = full;
        let model = ProtocolModel::new(inputs, Flow::Horizontal);

        assert_eq!(
            model.collapsed_target_for_asset(&visible_asset),
            Some(visible_asset)
        );
        assert_eq!(
            model.collapsed_target_for_asset(&member_asset),
            Some(family_tile_id)
        );
        assert_eq!(
            model.collapsed_target_for_asset(&"does-not-exist".to_owned()),
            None
        );
    }

    #[test]
    fn preview_run_never_reports_sink_output_or_filled_file_marker() {
        use brightfield_protocol::contract::{ContractAssetKind, StepKind, StepState};
        use brightfield_protocol::contract_graph::{AssetMeta, SeamStatus, StepView};

        let yaml = "\
name: mixed_preview
steps:
  - name: build_and_export
    sql: models/build_and_export.sql
";
        let sql = "\
CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;
COPY orders TO 'exports/orders.csv' (HEADER);
";
        let manifest = parse_manifest_str(yaml).expect("manifest parses");
        let sources = BTreeMap::from([("build_and_export".to_owned(), Ok(sql.to_owned()))]);
        let build = |run_is_preview: bool, with_file_asset: bool| {
            let mut inputs = crate::protocol::load_manifest(&manifest, &sources)
                .expect("load manifest through arc");
            inputs
                .statuses
                .insert("build_and_export".to_owned(), SeamStatus::Ok);
            inputs.steps.insert(
                "build_and_export".to_owned(),
                StepView {
                    name: "build_and_export".to_owned(),
                    label: "build_and_export".to_owned(),
                    kind: StepKind::Sql,
                    state: StepState::Success,
                    live_state: None,
                    skip_reason: None,
                    attempts: Some(1),
                    max_attempts: None,
                    sql_text: Some("CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;".to_owned()),
                    op: None,
                    gate: false,
                    start_ms: None,
                    duration_ms: None,
                    reads: BTreeSet::new(),
                    place: 0,
                    writes: Default::default(),
                    check: None,
                    measure: None,
                    stage: None,
                    stage_authored: false,
                    group: None,
                    tags: Vec::new(),
                },
            );
            // The preview run materialised only the table (stripping COPY ... TO).
            inputs.assets.insert(
                "asset.mixed_preview.orders".to_owned(),
                AssetMeta {
                    row_count: Some(1),
                    materialized: true,
                    in_place: false,
                    bytes: Some(16),
                    content_hash: None,
                    contract_kind: ContractAssetKind::Table,
                    path: None,
                    produced_by: Some("build_and_export".to_owned()),
                },
            );
            if with_file_asset {
                inputs.assets.insert(
                    "file.mixed_preview.exports/orders.csv".to_owned(),
                    AssetMeta {
                        row_count: None,
                        materialized: true,
                        in_place: false,
                        bytes: Some(42),
                        content_hash: None,
                        contract_kind: ContractAssetKind::File,
                        path: Some("exports/orders.csv".to_owned()),
                        produced_by: Some("build_and_export".to_owned()),
                    },
                );
            }
            inputs.run_is_preview = run_is_preview;
            ProtocolModel::new(inputs, Flow::Vertical)
        };

        let preview = build(true, false);
        assert!(preview.is_sink_step("build_and_export"));
        assert!(!preview.step_produced_output_exists("build_and_export"));
        assert_eq!(
            preview.sink_output_summary("build_and_export", None, None),
            None
        );

        // Even on a non-preview run, a materialised table from a mixed step
        // must not make `step_produced_output_exists` return true before the
        // file asset itself is recorded as materialised.
        let table_only = build(false, false);
        assert!(!table_only.step_produced_output_exists("build_and_export"));

        // Once the real run records the written file asset, both flip true.
        let ran = build(false, true);
        assert!(ran.step_produced_output_exists("build_and_export"));
        assert!(ran
            .sink_output_summary("build_and_export", None, None)
            .is_some());
    }

    #[test]
    fn publisher_operators_report_post_run_sink_output_and_fetchers_do_not() {
        use crate::protocol::SinkOutputTarget;

        let contract_json = r#"{
  "contract_version": "b5/1",
  "run": {
    "run_id": "run-pub-1",
    "attempt_id": "run-pub-1",
    "protocol": { "name": "pub_ops" },
    "started_at": "2026-12-26T00:00:00Z",
    "finished_at": "2026-12-26T00:00:01Z",
    "outcome": "success"
  },
  "steps": [
    {
      "name": "fetch_raw",
      "kind": "op",
      "op_ref": { "name": "http_fetch", "version_resolved": "1.0.0" },
      "status": { "state": "success" }
    },
    {
      "name": "export_stata",
      "kind": "op",
      "op_ref": { "name": "stata_write", "version_resolved": "1.0.0" },
      "status": { "state": "success" }
    },
    {
      "name": "pack_bundle",
      "kind": "op",
      "op_ref": { "name": "archive_create", "version_resolved": "1.0.0" },
      "status": { "state": "success" }
    },
    {
      "name": "publish_sheet",
      "kind": "op",
      "op_ref": { "name": "google_sheets_write", "version_resolved": "1.0.0" },
      "status": { "state": "success" }
    },
    {
      "name": "export_parquet",
      "kind": "op",
      "op_ref": { "name": "parquet_export", "version_resolved": "1.0.0" },
      "status": { "state": "success" }
    }
  ],
  "assets": [
    {
      "id": "file:raw/data.csv",
      "kind": "file",
      "name": "raw/data.csv",
      "path": "raw/data.csv",
      "bytes": 120,
      "row_count": null,
      "content_hash": null,
      "produced_by": "fetch_raw",
      "consumed_by": []
    },
    {
      "id": "file:exports/orders.dta",
      "kind": "file",
      "name": "exports/orders.dta",
      "path": "exports/orders.dta",
      "bytes": 512,
      "row_count": null,
      "content_hash": null,
      "produced_by": "export_stata",
      "consumed_by": []
    },
    {
      "id": "file:exports/bundle.zip",
      "kind": "file",
      "name": "exports/bundle.zip",
      "path": "exports/bundle.zip",
      "bytes": 256,
      "row_count": null,
      "content_hash": null,
      "produced_by": "pack_bundle",
      "consumed_by": []
    },
    {
      "id": "remote:https://docs.google.com/spreadsheets/d/abc123/edit#Summary",
      "kind": "remote",
      "name": "https://docs.google.com/spreadsheets/d/abc123/edit#Summary",
      "path": null,
      "bytes": null,
      "row_count": null,
      "content_hash": null,
      "produced_by": "publish_sheet",
      "consumed_by": []
    },
    {
      "id": "file:exports/orders.json",
      "kind": "file",
      "name": "exports/orders.json",
      "path": "exports/orders.json",
      "bytes": 64,
      "row_count": null,
      "content_hash": null,
      "produced_by": "export_parquet",
      "consumed_by": []
    },
    {
      "id": "file:exports/orders.parquet",
      "kind": "file",
      "name": "exports/orders.parquet",
      "path": "exports/orders.parquet",
      "bytes": 4096,
      "row_count": null,
      "content_hash": null,
      "produced_by": "export_parquet",
      "consumed_by": []
    }
  ]
}"#;
        let inputs =
            crate::protocol::load_contract_str(contract_json.as_bytes()).expect("contract loads");
        let dir = std::path::Path::new("/tmp/pub_ops");
        let model = ProtocolModel::new(inputs, Flow::Vertical);

        // Fetch operators are not publishing sinks.
        assert!(!model.is_sink_step("fetch_raw"));
        assert_eq!(
            model.sink_output_summary("fetch_raw", Some(dir), None),
            None
        );

        // Publishing operators report their file or remote output summary after Run.
        assert!(model.is_sink_step("export_stata"));
        assert_eq!(
            model
                .sink_output_summary("export_stata", Some(dir), None)
                .map(|s| s.target),
            Some(SinkOutputTarget::File {
                destination: "exports/orders.dta".to_string(),
                full_path: dir.join("exports/orders.dta"),
                bytes: Some(512),
            })
        );

        assert!(model.is_sink_step("pack_bundle"));
        assert_eq!(
            model
                .sink_output_summary("pack_bundle", Some(dir), None)
                .map(|s| s.target),
            Some(SinkOutputTarget::File {
                destination: "exports/bundle.zip".to_string(),
                full_path: dir.join("exports/bundle.zip"),
                bytes: Some(256),
            })
        );

        assert!(model.is_sink_step("publish_sheet"));
        assert_eq!(
            model
                .sink_output_summary("publish_sheet", Some(dir), None)
                .map(|s| s.target),
            Some(SinkOutputTarget::Remote {
                uri: "https://docs.google.com/spreadsheets/d/abc123/edit#Summary".to_string(),
            })
        );

        // Multi-output `parquet_export` prefers its primary `.parquet` file
        // over its `.json` descriptor even though `.json` sorts earlier.
        assert!(model.is_sink_step("export_parquet"));
        assert_eq!(
            model
                .sink_output_summary("export_parquet", Some(dir), None)
                .map(|s| s.target),
            Some(SinkOutputTarget::File {
                destination: "exports/orders.parquet".to_string(),
                full_path: dir.join("exports/orders.parquet"),
                bytes: Some(4096),
            })
        );

        // Preview runs never report post-Run output summaries.
        let mut preview_inputs =
            crate::protocol::load_contract_str(contract_json.as_bytes()).expect("contract loads");
        preview_inputs.run_is_preview = true;
        let preview = ProtocolModel::new(preview_inputs, Flow::Vertical);
        assert_eq!(
            preview.sink_output_summary("export_stata", Some(dir), None),
            None
        );
        assert_eq!(
            preview.sink_output_summary("publish_sheet", Some(dir), None),
            None
        );
    }
}
