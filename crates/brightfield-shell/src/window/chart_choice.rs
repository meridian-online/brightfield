//! **Chart works over any table or view.** Chart over a node asks the graph
//! which charts read it ([`crate::protocol::ProtocolModel::charts_reading`]).
//! With no reader it opens a draft on the suggestion four-square, with one it
//! opens that chart, and with several it raises the Which chart sheet, each
//! chart by name and kind in the graph's order, then *New chart* last
//! (`several_readers_ask_which_with_new_chart_last`). New chart opens the
//! four-square whatever reads the node.
//!
//! **A saved chart opens from its file.** A chart in the Protocol's `charts/`
//! folder, or a dashboard in its `dashboards/`, is read from its file, its
//! `chart:` entries replaced by the charts they name, and drawn over the rows
//! of each table it reads: the held table's from the rows the window holds,
//! and any other's from the Protocol's last run. It draws full-width by
//! default with its node's rows one Split (`⌘\`) away. The window moves to the
//! table first when it holds another node.

use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR};
use brightfield_protocol::graph::AssetKind;
use meridian_egui::{ModalChrome, ModalLayer};

use crate::design::Mode;
use crate::node_activity::{FocusedNode, NodeActivity};

use super::{chrome, AssetId, CanvasHolds, Leaving, MeridianApp, Severity, Toast};

/// The Which chart sheet's last row, which opens a draft over the table on the
/// suggestion four-square.
pub const WHICH_CHART_NEW: &str = "New chart";

/// The sheet that asks which chart to open over a table several charts read:
/// each chart that reads it, then New chart last.
#[derive(Debug)]
pub(super) struct WhichChartSheet {
    /// The table the charts read.
    pub(super) table: AssetId,
    /// The charts that read it, in the order the graph lists them.
    pub(super) choices: Vec<AssetId>,
    /// The row chosen: one of `choices`, or New chart at `choices.len()`.
    pub(super) selected: usize,
    /// Where each row was drawn on the last frame.
    pub(super) rows: Vec<egui::Rect>,
}

/// What the Which chart sheet was answered with: the table, and the chart
/// chosen, or `None` for New chart.
pub(super) type WhichChartAnswer = (AssetId, Option<AssetId>);

/// The composed chart document built from a saved chart or dashboard YAML file
/// under `charts/` or `dashboards/`, ready for [`MeridianApp::open_chart_file`]
/// or [`super::Boot`] auto-open.
pub(super) struct ComposedChartFile {
    pub(super) composed: crate::pipeline::Composed,
    pub(super) live: crate::pipeline::LiveDashboard,
    pub(super) spec_path: std::path::PathBuf,
    pub(super) drawn_over: crate::dashboard_file::DrawnOver,
}

/// Held table context handed to [`compose_chart_file`] so its parameter list
/// stays short and named.
pub(super) struct HeldTableContext<'a> {
    pub(super) label: &'a str,
    pub(super) rows: &'a std::path::Path,
    pub(super) profiles: &'a [brightfield_engine::ColumnProfile],
    pub(super) known_tables: &'a [String],
}

/// Read, resolve, bind, and compose a saved chart or dashboard YAML at `file`
/// over the held table (`held`) and any other known Protocol tables
/// (`fetch_others`), inked directly in `mode`.
pub(super) fn compose_chart_file(
    dir: &std::path::Path,
    file: std::path::PathBuf,
    held: &HeldTableContext<'_>,
    mode: Mode,
    fetch_others: impl FnOnce(&[String]) -> Result<Vec<(String, std::path::PathBuf)>, String>,
) -> Result<ComposedChartFile, String> {
    let held_label = held.label;
    let rows = held.rows;
    let profiles = held.profiles;
    let known_tables = held.known_tables;
    let text = std::fs::read_to_string(&file)
        .map_err(|e| format!("{} could not be read: {e}", file.display()))?;
    let charts_dir = dir.join(CHARTS_DIR);
    let resolved = crate::dashboard_file::resolve(&text, &charts_dir)?;
    let reads = crate::protocol_panels::protocol_tables(&resolved.text);
    let lower_spec = resolved.text.to_ascii_lowercase();
    let needs_lineage = brightfield_ossie::LINEAGE
        .iter()
        .any(|col| lower_spec.contains(col));
    let (mut mine, mut others): (Vec<String>, Vec<String>) = reads
        .into_iter()
        .partition(|name| name.eq_ignore_ascii_case(held_label));
    // A saved chart or dashboard that names an internal lineage column
    // (`__source_file`, `__source_part`, `__source_row`) needs a verbatim
    // snapshot of the held table too, because the grid's snapshot omits those
    // columns.
    if needs_lineage {
        let mut remaining_mine = Vec::new();
        for name in mine {
            if known_tables
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&name))
            {
                others.push(name);
            } else {
                remaining_mine.push(name);
            }
        }
        mine = remaining_mine;
    }
    // A name a query reads that no table or view of the graph has is the
    // query's own business, not a table to copy rows of. The one exception is
    // an automatic countries backdrop layer in a Protocol whose manifest
    // already holds the bundled `countries` step (`has_bundled_countries`),
    // before the first Run has materialised `countries` into DuckDB.
    let uses_countries_only_as_backdrop =
        brightfield_spec::parse_spec(&resolved.text, brightfield_spec::Format::Yaml)
            .ok()
            .is_some_and(|parsed| {
                let marks = brightfield_sql::emit::collect_marks(&parsed.spec);
                let mut saw_backdrop = false;
                for mark in marks {
                    let reads_countries = matches!(
                        &mark.data,
                        Some(brightfield_spec::ast::MarkData::From { source, .. })
                            if source.eq_ignore_ascii_case(crate::boundaries::COUNTRIES)
                    );
                    if reads_countries {
                        if crate::pipeline::is_countries_backdrop(mark) {
                            saw_backdrop = true;
                        } else {
                            return false;
                        }
                    }
                }
                saw_backdrop
            });
    let wants_bundled_countries = (uses_countries_only_as_backdrop
        && crate::boundaries::has_bundled_countries(dir))
    .then(|| {
        others
            .iter()
            .find(|name| name.eq_ignore_ascii_case(crate::boundaries::COUNTRIES))
            .filter(|name| {
                !known_tables
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(name))
            })
            .cloned()
    })
    .flatten();
    others.retain(|name| {
        known_tables
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name))
    });
    let mut bound_rows: Vec<(String, std::path::PathBuf)> = mine
        .into_iter()
        .map(|name| (name, rows.to_path_buf()))
        .chain(fetch_others(&others)?)
        .collect();
    if let Some(countries_name) = wants_bundled_countries {
        if let Some(backdrop) = crate::boundaries::bundled_backdrop_copy() {
            bound_rows.push((countries_name, backdrop));
        }
    }
    let drawn = crate::dashboard_file::DrawnOver {
        charts_dir,
        rows: bound_rows,
    };
    let resolved = drawn.bind(&text)?;
    let spec = resolved.text.clone();
    let mut parsed = brightfield_spec::parse_spec(&spec, brightfield_spec::Format::Yaml)
        .map_err(|e| format!("Parse error: {e}"))?;
    parsed.base_dir = file.parent().map(std::path::Path::to_path_buf);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
    let mut live = crate::pipeline::LiveDashboard::load_parsed(parsed, name, Some(dir))?;
    live.set_named_chart_paths(resolved.named_chart_paths);
    let dashboard = crate::dashboard::Dashboard::of(rows, profiles);
    live.set_region_columns(
        profiles
            .iter()
            .map(|profile| crate::regions::KnownColumn {
                profile: profile.clone(),
                representation: dashboard.representation(&profile.name),
            })
            .collect(),
    );
    let _ = live.set_mode(mode);
    let composed = live.present()?;
    Ok(ComposedChartFile {
        composed,
        live,
        spec_path: file,
        drawn_over: drawn,
    })
}

impl MeridianApp {
    /// Whether the rows of the node in focus can be read: it is the table
    /// the window holds, or the Protocol has a folder whose run holds them or
    /// a preview can make them. A data file opened and not saved has none.
    pub(super) fn rows_reachable(&self, focus: Option<&FocusedNode>) -> bool {
        let Some(table) = focus.and_then(FocusedNode::table) else {
            return true;
        };
        let model = &self.protocol.doc.model;
        if model.table() == Some(table) {
            return true;
        }
        model
            .source()
            .is_none_or(|source| source.dir.join(arc::spec::MANIFEST_FILENAME).is_file())
    }

    /// Whether the one chart that reads `table` is the one the chart document
    /// holds, so Chart in a split's grid pane is the chart beside it.
    pub(super) fn only_the_held_chart_reads(&self, table: &AssetId) -> bool {
        let model = &self.protocol.doc.model;
        model.held_chart().is_some_and(|held| {
            model.table() == Some(table) && model.charts_reading(table) == [held.clone()]
        })
    }

    /// The chart Chart over `focus` shows with nothing to open: the chart the
    /// document holds, over the table the window holds, when that is the
    /// chart in focus or the one chart that reads the table in focus.
    pub(super) fn chart_held_over(&self, focus: &FocusedNode) -> Option<(AssetId, AssetId)> {
        let model = &self.protocol.doc.model;
        let held = model.held_chart()?;
        let table = model.table()?;
        let readers;
        let chart = match focus {
            FocusedNode::Chart { node, table: over } if over == table => node,
            FocusedNode::Table(over) if over == table => {
                readers = model.charts_reading(over);
                match readers.as_slice() {
                    [chart] => chart,
                    _ => return None,
                }
            }
            _ => return None,
        };
        (chart == held).then(|| (held.clone(), table.clone()))
    }

    /// **Chart over `focus`**: a chart in focus opens; a table opens the one
    /// chart that reads it, a draft when none does, and the Which chart sheet
    /// when several do. Answers whether it was taken.
    ///
    /// While a Protocol's panel tiles are open on a standalone table Grid or
    /// on the workflow Graph with a table selected, Chart returns to the panel
    /// that was open (or the All Panels gallery); on the panel gallery or an
    /// open panel itself, `ChartOpens` greys Chart with its sentence (and on a
    /// Report or an unselected Graph, Chart is greyed for lacking a table in
    /// focus; use Back or Esc from a Report). While the model holds the window,
    /// the one chart Chart shows is the one held over the held table, put back
    /// on the canvas as it is
    /// (`chart_over_a_models_table_in_the_grid_shows_its_generated_chart`);
    /// Chart is greyed there with a sentence otherwise
    /// (`chart_over_the_model_is_greyed_and_its_key_says_why`).
    pub(super) fn show_chart_over(&mut self, ctx: &egui::Context, focus: &FocusedNode) -> bool {
        if self.refuse_if_join_subgrid_readonly(ctx, "create a chart") {
            return false;
        }
        if self.has_active_join_ephemeral_slice() {
            self.clear_join_ephemeral_slice(
                ctx,
                "Diagnostic filter cleared so the chart uses the full joined table.",
            );
        }
        self.auto_collapse_committed_join_for_chart_or_split();
        if !self.holds_protocol_tables() {
            if !matches!(self.canvas_holds, CanvasHolds::Chart)
                && self
                    .tiles
                    .as_ref()
                    .and_then(crate::panel_tiles::PanelTiles::panels)
                    .is_some()
            {
                return self.return_to_panel_from_grid(Some(ctx));
            }
            let Some((node, table)) = self.chart_held_over(focus) else {
                return false;
            };
            self.graph_reached_from = None;
            self.canvas_holds = CanvasHolds::Dashboard { node, table };
            self.settled_canvas = self.canvas_holds.clone();
            ctx.request_repaint();
            return true;
        }
        match focus {
            FocusedNode::Chart { node, table } => self.open_chart_node(ctx, node, table),
            FocusedNode::Table(table) => {
                let readers = self.protocol.doc.model.charts_reading(table);
                match readers.as_slice() {
                    [] => self.open_draft(ctx, table),
                    [chart] => self.open_chart_node(ctx, chart, table),
                    _ => {
                        self.overlay = Some(super::Overlay::WhichChart(WhichChartSheet {
                            table: table.clone(),
                            choices: readers,
                            selected: 0,
                            rows: Vec::new(),
                        }));
                        ctx.request_repaint();
                        true
                    }
                }
            }
            FocusedNode::Model => false,
        }
    }

    /// **New chart**: a draft over the table or view in focus, on the
    /// suggestion four-square, whatever charts already read it. Answers
    /// whether the canvas holds it.
    pub(super) fn new_chart(&mut self, ctx: &egui::Context) -> bool {
        if self.refuse_if_join_subgrid_readonly(ctx, "create a chart") {
            return false;
        }
        if self.has_active_join_ephemeral_slice() {
            self.clear_join_ephemeral_slice(
                ctx,
                "Diagnostic filter cleared so the chart uses the full joined table.",
            );
        }
        self.auto_collapse_committed_join_for_chart_or_split();
        use brightfield_keys::activity::NEW_CHART;
        if !matches!(
            self.availability_of(NEW_CHART),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        let Some(table) = self
            .node_in_focus()
            .as_ref()
            .and_then(FocusedNode::table)
            .cloned()
        else {
            return false;
        };
        self.open_draft(ctx, &table)
    }

    /// New chart, if the registry's `new-chart` keystroke is down this frame.
    /// Gated as the activity keys are; a key that cannot act says why.
    pub(super) fn new_chart_key(&mut self, ctx: &egui::Context) {
        use brightfield_keys::activity::NEW_CHART;
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self
            .new_chart_binding
            .is_some_and(|t| super::consume_token(ctx, t))
            && !self.refuse_key(ctx, NEW_CHART)
        {
            self.answered(NEW_CHART);
            self.new_chart(ctx);
        }
    }

    /// Carry out the Which chart sheet's answer: the chart chosen opens, and
    /// New chart opens a draft over the table.
    pub(super) fn answer_which_chart(&mut self, ctx: &egui::Context, answer: WhichChartAnswer) {
        let (table, chosen) = answer;
        match chosen {
            Some(chart) => {
                self.open_chart_node(ctx, &chart, &table);
            }
            None => {
                self.open_draft(ctx, &table);
            }
        }
    }

    /// **Put `chart`, over `table`, on the canvas**: the window moves to the
    /// table first when it holds another node, then shows the chart the
    /// document holds, brings the table's own page back, or reads the chart's
    /// file. Answers whether the canvas holds it.
    ///
    /// An open that replaces work no file holds, a draft's included, goes
    /// through [`Self::leave`] as [`Leaving::OpenChart`], which preserves
    /// unsaved edits in Versions history and opens the chart at once without a
    /// blocking Save modal (refusing with a warning banner if Versions cannot
    /// record them).
    pub(super) fn open_chart_node(
        &mut self,
        ctx: &egui::Context,
        chart: &AssetId,
        table: &AssetId,
    ) -> bool {
        if self.closing || self.front_door_is_live() || self.model.is_some() || self.tiles.is_some()
        {
            return false;
        }
        // A draft on the canvas is replaced by any chart opened, the one it
        // took the place of included.
        let model = &self.protocol.doc.model;
        let replaces = model.table() != Some(table)
            || model.held_chart() != Some(chart)
            || self.charts.draft.is_some();
        if replaces && (self.has_unsaved_work() || self.close_after_runs) {
            self.leave(
                ctx,
                Leaving::OpenChart {
                    chart: chart.clone(),
                    table: table.clone(),
                },
            );
            ctx.request_repaint();
            return self.charts.draft.is_none()
                && self.protocol.doc.model.held_chart() == Some(chart)
                && self.protocol.doc.model.table() == Some(table);
        }
        self.open_chart_now(ctx, chart, table)
    }

    /// [`Self::open_chart_node`] once the close question is answered, or
    /// when it is not needed: an untouched draft is left, the window moves to
    /// `table` when it holds another node, and the chart document's work,
    /// which the question settled, is replaced.
    pub(super) fn open_chart_now(
        &mut self,
        ctx: &egui::Context,
        chart: &AssetId,
        table: &AssetId,
    ) -> bool {
        if !self.close_draft() {
            ctx.request_repaint();
            return false;
        }
        if self.protocol.doc.model.table() != Some(table) {
            if !self.can_move() && !self.takes_run_tables() {
                return false;
            }
            self.focus_now(ctx, table, NodeActivity::Chart);
            if self.protocol.doc.model.table() != Some(table) {
                if self.node_preview.pane_of(table).is_some() {
                    self.graph_reached_from = None;
                    self.canvas_holds = CanvasHolds::Dashboard {
                        node: chart.clone(),
                        table: table.clone(),
                    };
                    ctx.request_repaint();
                } else if self.unreached.as_ref() == Some(table) && self.rows_unread.is_none() {
                    let table_label = self
                        .protocol
                        .doc
                        .model
                        .label_of(table)
                        .unwrap_or(table)
                        .to_string();
                    self.toasts.push(Toast::new(
                        Severity::Info,
                        format!("Run the Protocol first to create {table_label}."),
                    ));
                    ctx.request_repaint();
                }
                return false;
            }
        }
        let model = &self.protocol.doc.model;
        if model.held_chart() != Some(chart) {
            let label = model.label_of(chart).unwrap_or(chart).to_string();
            let generated = brightfield_protocol::graph::generated_dashboard_id(table);
            let through_arc = model.source().is_some_and(|s| s.through_arc);
            let has_authored_file = self.chart_file_of(chart).is_some_and(|p| p.is_file());
            let page = model.dashboard().filter(|id| {
                !self.holds_a_moved_node()
                    && **id == generated
                    && !(through_arc && has_authored_file)
            });
            let opened = if page == Some(chart) {
                let opened = self
                    .open_the_page_again()
                    .map(|()| self.wire_chart_columns());
                if opened.is_ok() && self.split_user_choice.is_none() {
                    self.split_open = self.default_split_open();
                }
                opened
            } else {
                let opened = self.open_chart_file(chart, table);
                if opened.is_ok() && self.split_user_choice != Some(true) {
                    self.split_open = false;
                }
                opened
            };
            if let Err(e) = opened {
                self.toasts.push(Toast::new(
                    Severity::Error,
                    format!("Could not display {label}: {e}"),
                ));
                ctx.request_repaint();
                return false;
            }
            self.protocol.doc.model.set_held_chart(Some(chart.clone()));
        }
        self.graph_reached_from = None;
        self.canvas_holds = CanvasHolds::Dashboard {
            node: chart.clone(),
            table: table.clone(),
        };
        self.settled_canvas = self.canvas_holds.clone();
        ctx.request_repaint();
        true
    }

    /// **Hold the saved chart the chart document shows again** after the
    /// Protocol was laid out afresh, which holds the page of its table: the
    /// chart read from a file of the Protocol's `charts/` or `dashboards/`
    /// folder is still the one the canvas shows while its node is in the
    /// graph and reads the held table.
    pub(super) fn hold_the_saved_chart_shown(&mut self) {
        let Some(file) = self.charts.doc.spec_path.as_deref() else {
            return;
        };
        let (Some(stem), Some(folder)) = (
            file.file_stem().and_then(|s| s.to_str()),
            file.parent()
                .and_then(std::path::Path::file_name)
                .and_then(|f| f.to_str()),
        ) else {
            return;
        };
        let model = &self.protocol.doc.model;
        let proto = &model.protocol;
        let node = match folder {
            CHARTS_DIR => brightfield_protocol::chart_file::chart_node_id(proto, stem),
            DASHBOARDS_DIR => brightfield_protocol::chart_file::saved_dashboard_id(proto, stem),
            _ => return,
        };
        let reads_held = model.table().is_some_and(|table| {
            let read = model.tables_read_by(&node);
            if read.contains(&table) {
                return true;
            }
            // Also keep holding the chart when a table it reads descends from
            // `table` through recorded steps (such as after Save recorded a
            // waiting chart step and a subsequent Run reloads the Protocol).
            let graph = model.full_graph();
            let mut seen = std::collections::BTreeSet::new();
            let mut frontier: Vec<AssetId> = read.into_iter().cloned().collect();
            while let Some(at) = frontier.pop() {
                if !seen.insert(at.clone()) {
                    continue;
                }
                for edge in graph.edges.iter().filter(|e| e.to == at) {
                    if edge.from == *table {
                        return true;
                    }
                    frontier.push(edge.from.clone());
                }
            }
            false
        });
        if model.held_chart() != Some(&node) && reads_held {
            self.protocol.doc.model.set_held_chart(Some(node));
        }
    }

    /// **Read the saved chart the canvas shows again** after its file was
    /// edited outside Brightfield, over the rows it was drawn over, as it was
    /// opened. A document holding edits of its own is left as it is, with the
    /// watcher's notice standing; so is any other chart document, which the
    /// notice alone describes.
    pub(super) fn reread_the_saved_chart(&mut self, ctx: &egui::Context) {
        use crate::watch::WatchRole;
        let doc = &self.charts.doc;
        if doc.drawn_over.is_none()
            || doc.has_unsaved_work()
            || !doc
                .watch
                .changes()
                .iter()
                .any(|c| c.role == WatchRole::Spec)
        {
            return;
        }
        let model = &self.protocol.doc.model;
        let (Some(chart), Some(table)) = (model.held_chart().cloned(), model.table().cloned())
        else {
            return;
        };
        let label = model.label_of(&chart).unwrap_or(&chart).to_string();
        if let Err(e) = self.open_chart_file(&chart, &table) {
            // Said once: the file is read again at its next change.
            self.charts.doc.wire_watch();
            self.toasts.push(Toast::new(
                Severity::Error,
                format!("Could not display {label}: {e}"),
            ));
        }
        ctx.request_repaint();
    }

    /// The file a saved chart or dashboard node is read from in the
    /// Protocol's folder: `charts/<name>.yaml` or `dashboards/<name>.yaml`.
    fn chart_file_of(&self, chart: &AssetId) -> Option<std::path::PathBuf> {
        let model = &self.protocol.doc.model;
        let folder = match model.kind_of(chart)? {
            AssetKind::Chart => CHARTS_DIR,
            AssetKind::Dashboard => DASHBOARDS_DIR,
            _ => return None,
        };
        let dir = model
            .source()
            .map(|s| s.dir.as_path())
            .or_else(|| model.manifest_dir())?;
        let label = model.label_of(chart)?;
        let file = dir.join(folder).join(format!("{label}.yaml"));
        Some(std::path::absolute(&file).unwrap_or(file))
    }

    /// **Read `chart`'s file into the chart document**, over the rows of each
    /// table it reads, drawn in the chart pane beside `table`'s rows.
    pub(super) fn open_chart_file(
        &mut self,
        chart: &AssetId,
        table: &AssetId,
    ) -> Result<(), String> {
        let file = self
            .chart_file_of(chart)
            .ok_or_else(|| "it has no file in the Protocol's folder".to_string())?;
        let model = &self.protocol.doc.model;
        let dir = model
            .source()
            .map(|s| s.dir.clone())
            .or_else(|| model.manifest_dir().map(std::path::Path::to_path_buf))
            .ok_or_else(|| "the Protocol has no folder".to_string())?;
        let held = model.label_of(table).unwrap_or(table).to_string();
        let (rows, profiles) = self
            .held_rows()
            .ok_or_else(|| format!("the rows of {held} are not held"))?;
        let known_tables: Vec<String> = model
            .tables()
            .into_iter()
            .map(|(_, label, _)| label)
            .collect();
        let built = compose_chart_file(
            &dir,
            file,
            &HeldTableContext {
                label: &held,
                rows: &rows,
                profiles: &profiles,
                known_tables: &known_tables,
            },
            self.mode,
            |others| self.rows_of_other_tables(&dir, others),
        )?;
        self.park_moved_session();
        self.open_chart(built.composed);
        self.charts.doc.attach_live(built.live);
        for entry in &self.recorded_step_parquets {
            if super::node_move::same_protocol_dir(&entry.dir, &dir) {
                self.charts
                    .doc
                    .layer_profiles
                    .insert(entry.step_name.to_lowercase(), Some(entry.profiles.clone()));
                if built
                    .drawn_over
                    .rows
                    .iter()
                    .any(|(_, p)| p == &entry.parquet)
                {
                    if let Some(temp_dir) = entry._temp_dir.clone() {
                        self.charts.doc.kept_step_dirs.push(temp_dir);
                    }
                }
            }
        }
        self.charts.doc.spec_path = Some(built.spec_path);
        self.charts.doc.drawn_over = Some(built.drawn_over);
        self.charts.doc.wire_watch();
        // A saved chart or authored dashboard uses the chart pane group with
        // no stacked tile column (full-width by default, with Split (`⌘\`)
        // opening its table's rows beside it on demand).
        self.charts.doc.set_stacked_tiles(Some(0));
        self.wire_chart_columns();
        self.charts.doc.set_tile_columns(Vec::new());
        Ok(())
    }

    /// The rows of each of `tables` from the Protocol's last run, copied into
    /// the temporary run-table folder (for a `through_arc` Protocol) or into
    /// the Protocol's `.grid/` folder: what a chart reads of the tables other
    /// than the held one.
    pub(super) fn rows_of_other_tables(
        &self,
        dir: &std::path::Path,
        tables: &[String],
    ) -> Result<Vec<(String, std::path::PathBuf)>, String> {
        if tables.is_empty() {
            return Ok(Vec::new());
        }
        // Write verbatim snapshots for saved charts in a subfolder so they never
        // overwrite the lineage-stripped grid snapshot in `.grid/`.
        let into = match &self.run_table_copy {
            Some(copy) => copy.path().join("chart-rows"),
            None => dir
                .join(crate::model_inspector::GRID_DIR)
                .join("chart-rows"),
        };
        std::fs::create_dir_all(&into)
            .map_err(|e| format!("could not create {}: {e}", into.display()))?;
        // A copy an earlier read left would read as this run's.
        for table in tables {
            let _ = std::fs::remove_file(
                into.join(crate::protocol_panels::parquet_name(&table.to_lowercase())),
            );
        }
        let confined = self.restricted.is_some() || self.held_untrusted().is_some();
        match crate::node_rows::rows_from_run_verbatim(dir, tables, &into, confined)? {
            crate::node_rows::NodeRows::Ready { tables, .. } => Ok(tables),
            crate::node_rows::NodeRows::NotReached {
                tables: missing,
                reasons,
            } => {
                // Freshly saved waiting chart steps have not run in `build/db.duckdb`
                // yet; reuse their in-memory preview Parquet snapshots when available.
                let mut resolved = Vec::with_capacity(tables.len());
                let mut still_missing = Vec::new();
                for name in tables {
                    if !missing.iter().any(|m| m.eq_ignore_ascii_case(name)) {
                        let path =
                            into.join(crate::protocol_panels::parquet_name(&name.to_lowercase()));
                        if path.is_file() {
                            resolved.push((name.clone(), path));
                            continue;
                        }
                    }
                    if let Some(cached) = self.recorded_step_parquets.iter().find(|entry| {
                        super::node_move::same_protocol_dir(&entry.dir, dir)
                            && entry.step_name.eq_ignore_ascii_case(name)
                            && entry.parquet.is_file()
                    }) {
                        resolved.push((name.clone(), cached.parquet.clone()));
                    } else {
                        still_missing.push(name.clone());
                    }
                }
                if still_missing.is_empty() {
                    Ok(resolved)
                } else {
                    Err(reasons.into_values().next().unwrap_or_else(|| {
                        format!(
                            "run the Protocol first to create {}",
                            still_missing.join(" or ")
                        )
                    }))
                }
            }
        }
    }

    /// The row each chart of the Which chart sheet reads as: its name and
    /// kind, `<label> · chart` or `<label> · dashboard`. The dashboard
    /// Brightfield generates for a table is labelled `dashboard`, so its row
    /// names the table instead.
    pub(super) fn which_chart_rows(&self, sheet: &WhichChartSheet) -> Vec<String> {
        let model = &self.protocol.doc.model;
        let generated = brightfield_protocol::graph::generated_dashboard_id(&sheet.table);
        sheet
            .choices
            .iter()
            .map(|chart| {
                let kind = match model.kind_of(chart) {
                    Some(AssetKind::Chart) => "chart",
                    _ => "dashboard",
                };
                let label = if *chart == generated {
                    model.label_of(&sheet.table).unwrap_or(&sheet.table)
                } else {
                    model.label_of(chart).unwrap_or(chart)
                };
                format!("{label} \u{b7} {kind}")
            })
            .collect()
    }

    /// The rows the Which chart sheet offers, while it is open, New chart
    /// last: a test hook.
    #[must_use]
    pub fn which_chart_choices(&self) -> Option<Vec<String>> {
        match &self.overlay {
            Some(super::Overlay::WhichChart(sheet)) => Some(
                self.which_chart_rows(sheet)
                    .into_iter()
                    .chain(std::iter::once(WHICH_CHART_NEW.to_string()))
                    .collect(),
            ),
            _ => None,
        }
    }

    /// **Draw the Which chart sheet** and answer what it was answered with:
    /// Enter or Open takes the row chosen, the arrows move the choice, and Esc
    /// or a click on the backdrop opens nothing. Answers whether it closes,
    /// with the answer when one was given.
    pub(super) fn which_chart_ui(
        &self,
        ctx: &egui::Context,
        sheet: &mut WhichChartSheet,
    ) -> (bool, Option<WhichChartAnswer>) {
        let enter = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let (down, up) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
            )
        });
        let last = sheet.choices.len();
        if down {
            sheet.selected = (sheet.selected + 1).min(last);
        }
        if up {
            sheet.selected = sheet.selected.saturating_sub(1);
        }
        let rows = self.which_chart_rows(sheet);
        let model = &self.protocol.doc.model;
        let table = model
            .label_of(&sheet.table)
            .unwrap_or(&sheet.table)
            .to_string();
        let chrome = ModalChrome::new()
            .title("Which chart?")
            .enter_hint("open")
            .esc_hint("cancel");
        let shown = ModalLayer::show(ctx, "bf-overlay-which-chart", &chrome, |ui| {
            which_chart_body(ui, sheet, &table, &rows)
        });
        if enter || shown.inner {
            let chosen = sheet.choices.get(sheet.selected).cloned();
            (true, Some((sheet.table.clone(), chosen)))
        } else {
            (shown.dismissed, None)
        }
    }
}

/// Draw the Which chart sheet's body: how many charts read the table, each by
/// name and kind, New chart, and Open. A click on a row chooses it; answers
/// whether Open was clicked.
fn which_chart_body(
    ui: &mut egui::Ui,
    sheet: &mut WhichChartSheet,
    table: &str,
    rows: &[String],
) -> bool {
    use meridian_egui::MeridianUi as _;
    let gap = ui.tokens().section_gap;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    ui.label(
        egui::RichText::new(format!(
            "{} charts read {table}. Open one, or start a new chart over it.",
            rows.len()
        ))
        .color(chrome::colour(sem.text.secondary)),
    );
    ui.add_space(gap);
    sheet.rows.clear();
    for at in 0..=rows.len() {
        let label = rows.get(at).map_or(WHICH_CHART_NEW, String::as_str);
        let row = chrome::selectable_row(ui, sheet.selected == at, label);
        sheet.rows.push(row.rect);
        if row.clicked() {
            sheet.selected = at;
        }
    }
    ui.add_space(gap);
    ui.button("Open").clicked()
}

#[cfg(test)]
mod tests {
    use crate::design::Mode;

    use super::{compose_chart_file, HeldTableContext};

    #[test]
    fn compose_chart_file_binds_bundled_backdrop_only_for_backdrop_layers_in_bundled_protocol() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("models")).expect("models dir");
        std::fs::create_dir_all(dir.path().join("charts")).expect("charts dir");
        std::fs::write(
            dir.path().join("arcform.yaml"),
            "name: demo\nsteps:\n  - name: countries\n    sql: models/countries.sql\n  - name: airports\n    sql: models/airports.sql\n",
        )
        .expect("manifest");
        std::fs::write(
            dir.path().join("models/countries.sql"),
            "CREATE OR REPLACE TABLE \"countries\" AS\nSELECT * REPLACE (geom::VARCHAR AS geom) FROM read_parquet('data/boundaries/countries_110m.parquet')\n",
        )
        .expect("bundled countries model");
        let csv = dir.path().join("airports.csv");
        std::fs::write(
            &csv,
            "name,longitude,latitude\nSydney,151.18,-33.95\nLondon,-0.45,51.47\n",
        )
        .expect("csv");
        let map_chart = dir.path().join("charts/map.yaml");
        std::fs::write(
            &map_chart,
            "plot:\n  - mark: geo\n    data: { from: countries, filter: \"iso_a3 <> 'ATA'\" }\n    fill: \"#7f7a7530\"\n    stroke: \"var(--plot-background)\"\n    strokeWidth: 0.5\n  - mark: dot\n    data: { from: airports }\n    x: longitude\n    y: latitude\nprojectionType: equirectangular\nwidth: 480\nheight: 300\n",
        )
        .expect("map chart");

        // Case 1: Protocol manifest holds bundled `countries`, but `countries`
        // is not yet in `known_tables` (before the first Run). The backdrop
        // binds the offline bundled copy and composes with MarkKind::Geo.
        let known = vec!["airports".to_string()];
        let held = HeldTableContext {
            label: "airports",
            rows: &csv,
            profiles: &[],
            known_tables: &known,
        };
        let composed =
            compose_chart_file(
                dir.path(),
                map_chart,
                &held,
                Mode::Light,
                |_| Ok(Vec::new()),
            )
            .expect("backdrop map composes before first Run");
        assert!(
            composed.composed.plots[0]
                .marks
                .contains(&brightfield_spec::MarkKind::Geo),
            "expected Geo backdrop mark, got {:?}",
            composed.composed.plots[0].marks
        );

        // Case 2: A non-backdrop mark reading `countries` (data-filled geo)
        // must NOT silently bind the bundled copy when `countries` is absent
        // from `known_tables`.
        let data_geo_chart = dir.path().join("charts/data_geo.yaml");
        std::fs::write(
            &data_geo_chart,
            "plot:\n  - mark: geo\n    data: { from: countries }\n    fill: name\nprojectionType: equirectangular\nwidth: 480\nheight: 300\n",
        )
        .expect("data geo chart");
        let err = compose_chart_file(dir.path(), data_geo_chart, &held, Mode::Light, |_| {
            Ok(Vec::new())
        });
        assert!(
            err.is_err(),
            "non-backdrop geo reading missing countries must not bind bundled fallback"
        );
    }
}
