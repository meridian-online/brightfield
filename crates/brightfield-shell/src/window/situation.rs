//! What the window tells the command registry: the situation a command's
//! declared needs are read against and whether a command can act on it, and
//! the commands the inspector's Column section lists for a selected column,
//! retyping it and choosing its format among them.

use std::path::PathBuf;

use meridian_egui::{Notification, NotificationId, Severity, Toast};

use crate::inspector::RetypeHandle;
use crate::protocol::BareChart;

use super::{hero_shelf_channels, CanvasHolds, MeridianApp};

/// The notice raised when a column is retyped under unsaved edits.
pub(super) const RETYPED_UNSAVED: &str = "model-grid-retyped-unsaved";

/// The notice that the grid shows `dataset`'s rows from before `field` was
/// retyped: with Save and Discard while edits hold the grid there (`held`),
/// and with how to see the new values alone once they are settled.
pub(super) fn retyped_notice(dataset: &str, field: &str, held: bool) -> Notification {
    let settle = if held {
        "Save the dashboard, or undo its edits, then open"
    } else {
        "Open"
    };
    let notice = Notification::new(
        NotificationId::new(RETYPED_UNSAVED),
        Severity::Warning,
        "The grid shows values from before the type change",
    )
    .body(format!(
        "The type of {dataset}.{field} changed in the model. {settle} {dataset} in the grid \
         again to see its new values."
    ));
    if held {
        notice.actions(super::closing::unsaved_actions())
    } else {
        notice
    }
}

/// What retype says when it is chosen over rows the model pane opened with no
/// column selected.
pub const RETYPE_NEEDS_A_COLUMN: &str = "Select a column in the grid to retype it";

/// What a toast says when a format is chosen while the window holds edits no file holds (the
/// dashboard's, the YAML editor's or the model pane's): the file is opened again to show the
/// format, which would ask to drop them.
const FORMAT_NEEDS_SAVED_EDITS: &str =
    "Save or undo the window's unsaved edits, then choose the column's format.";

/// What a toast says when a format is chosen while an open is fetching, reading on a worker or
/// waiting on the close question, or while the window is closing.
const FORMAT_NEEDS_A_SETTLED_WINDOW: &str =
    "The column's format can be chosen once the window has finished what it is doing.";

/// What the inspector's retype row says over a join's rows in the grid, which
/// are no one table of the model's.
pub const RETYPE_NEEDS_A_TABLE: &str =
    "Retype needs one table's rows in the grid: these are a join's. Open a table from the model";

/// What an operation needs over a Protocol held back for a step no edition runs as it is written:
/// one that runs a Protocol from the registry, or one in a folder Brightfield could not read. The
/// full edition would not run it either, so the sentence does not name it
/// (`a_protocol_held_back_for_a_registry_step_does_not_name_studio`).
const NEEDS_A_PROTOCOL_IT_CAN_RUN: &str =
    "{command} needs a Protocol Brightfield can run. The banner above says why it cannot run this \
     one.";

/// What an operation over a Protocol held for an operator this Brightfield does not know needs.
const NEEDS_NEWER_BRIGHTFIELD: &str =
    "{command} needs a newer version of Brightfield, one that knows every operator this Protocol \
     uses.";

/// Said where a chart's edits have no Protocol to be saved into: by the greyed
/// Save, and by the close question's Save.
pub(super) const NO_PROTOCOL_TO_SAVE_INTO: &str =
    "Open or create a Protocol before saving this chart.";

/// Said over a Protocol whose folder or file is read-only: by the greyed Save,
/// and by the close question's Save.
pub(super) const FOLDER_NOT_WRITABLE: &str =
    "Brightfield cannot save changes to this Protocol's folder.";

/// Whether `dir` is an existing writable Protocol folder on disk: verifies
/// `dir` is a directory whose permissions are not read-only (since arc writes
/// `arcform.yaml` via an atomic temporary file and rename inside `dir`) and,
/// when `arcform.yaml` exists, verifies OS write access by opening it with
/// `.write(true)` without creating or truncating (leaving bytes and `mtime`
/// untouched and avoiding directory-`mtime` churn from probe files).
pub(super) fn is_writable_protocol_dir(dir: &std::path::Path) -> bool {
    if dir.as_os_str().is_empty() || !dir.is_dir() {
        return false;
    }
    if std::fs::metadata(dir).is_ok_and(|m| m.permissions().readonly()) {
        return false;
    }
    let manifest = dir.join("arcform.yaml");
    if manifest.is_file() {
        return std::fs::OpenOptions::new()
            .write(true)
            .open(&manifest)
            .is_ok();
    }
    true
}

impl MeridianApp {
    /// The chart or dashboard this window holds with no Protocol behind it,
    /// as a Mosaic spec opened by name and a shipped chart start are. `None`
    /// on the front door, over the model or a Protocol's panel tiles, and
    /// over any Protocol, one with no steps or tables yet included.
    pub(super) fn bare_chart(&self) -> Option<BareChart> {
        let model = &self.protocol.doc.model;
        let protocol_open = model.has_assets()
            || !model.sheet().is_empty()
            || model.manifest_dir().is_some()
            || model.source().is_some()
            || self.tiles.is_some()
            || self.model.is_some()
            || self.empty_protocol.is_some()
            || self.restricted.is_some();
        let chart = &self.charts.doc;
        if protocol_open || chart.is_empty() {
            return None;
        }
        Some(BareChart {
            file: chart
                .spec_path
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned()),
            dashboard: chart.composed.plots.len() > 1,
            sources: chart
                .live_spec()
                .map(|spec| spec.data.keys().cloned().collect())
                .unwrap_or_default(),
        })
    }

    /// **Whether this window has a Protocol for Save to write**: the same
    /// question [`Self::save_protocol`] answers by returning `None`, and what
    /// decides whether the YAML editor offers the Protocol's save beside its
    /// own ([`crate::app::ChartDoc::protocol_save`]).
    ///
    /// True for a data-file / folder Protocol, a container-staged Protocol
    /// awaiting its first Save into the Protocols folder, or a trusted writable
    /// manifest-opened Protocol folder; false for a chart spec, a shipped start,
    /// an untrusted or read-only manifest-opened Protocol, or the front door.
    /// Asked of the live document rather than cached, so going Home greys the
    /// palette's row with the document gone.
    #[must_use]
    pub fn has_protocol_to_save(&self) -> bool {
        self.protocol.doc.model.source().is_some()
            || self.staged_protocol_dir().is_some()
            || self.editable_protocol_dir().is_some()
    }

    /// Why the work this window holds has nowhere to be saved: it is over a chart
    /// with no Protocol, or a Protocol whose folder cannot be written to, where
    /// [`Self::save_protocol`] returns early without saying why. `None` where a
    /// Save writes a file, the YAML editor's changes included, or raises a
    /// banner of its own, as over a deleted folder. A Protocol not yet trusted
    /// has its own sentence, so it is not answered for here.
    fn nowhere_to_save(&self) -> Option<&'static str> {
        if self.has_protocol_to_save()
            || self.open_tile_path().is_some()
            || self.editor_unsaved()
            || self.model_draft_unsaved()
            || self.has_dirty_step_sql()
            || self.restricted.is_some()
            || self.held_untrusted().is_some()
            || self.gone_protocol_dir().is_some()
        {
            return None;
        }
        Some(if self.held_protocol_dir().is_some() {
            FOLDER_NOT_WRITABLE
        } else {
            NO_PROTOCOL_TO_SAVE_INTO
        })
    }

    /// The writable directory of the trusted Protocol this window holds, when
    /// Brightfield may record steps into it: either the data-file / folder
    /// Protocol's `source().dir`, or a trusted writable manifest-opened
    /// Protocol folder (`model.manifest_dir()` opened through arc's reading).
    /// Returns `None` on the front door, on a restricted or untrusted
    /// Protocol, on an offline fixture, or on a read-only folder.
    #[must_use]
    pub fn editable_protocol_dir(&self) -> Option<PathBuf> {
        if self.front_door_is_live() || self.restricted.is_some() || self.held_untrusted().is_some()
        {
            return None;
        }
        let model = &self.protocol.doc.model;
        if let Some(source) = model.source() {
            return (!source.dir.as_os_str().is_empty()).then(|| source.dir.clone());
        }
        model.reading()?;
        model
            .manifest_dir()
            .filter(|dir| is_writable_protocol_dir(dir))
            .map(PathBuf::from)
    }

    /// Whether the window holds a trusted, writable Protocol (either a
    /// data-file / folder Protocol Brightfield made, or a trusted
    /// manifest-opened Protocol folder).
    #[must_use]
    pub fn has_editable_protocol(&self) -> bool {
        self.editable_protocol_dir().is_some()
    }

    /// The folder and manifest name of a trusted Protocol opened through arc's
    /// reading ([`crate::protocol::load_protocol_through_arc`]) when the window
    /// holds no table, panel tiles or model pane for it.
    pub(super) fn reading_protocol(&self) -> Option<(PathBuf, String)> {
        if self.front_door_is_live()
            || self.tiles.is_some()
            || self.model.is_some()
            || self.restricted.is_some()
        {
            return None;
        }
        let model = &self.protocol.doc.model;
        if model.source().is_some() || model.reading().is_none() {
            return None;
        }
        let dir = model
            .manifest_dir()
            .filter(|dir| !dir.as_os_str().is_empty())?
            .to_path_buf();
        Some((dir, model.protocol.clone()))
    }

    /// Whether the window holds a Protocol of the kind Run acts on: one a data file or a folder
    /// made, one whose panels it holds as tiles, the one the model pane is over, or a trusted one
    /// opened through arc's reading with no table held yet.
    pub(super) fn holds_protocol_to_run(&self) -> bool {
        self.has_protocol_to_save()
            || self.tiles.is_some()
            || self.model.as_ref().is_some_and(|m| m.shown())
            || self.reading_protocol().is_some()
    }

    /// **What the window holds**, as far as a command's declared needs can ask:
    /// how many sources, what is selected or on the canvas, the column under
    /// the Outline's cursor, the edition's grants and the conditions that hold.
    /// The palettes, and the menus after them, read each command's
    /// availability from this one value ([`Self::availability_of`]).
    ///
    /// It holds what an operation asks after too, on the grid cursor's column
    /// ([`crate::operation_ui::open::hold`]).
    #[must_use]
    pub fn situation(&self) -> brightfield_keys::Situation {
        self.operation_situation(None)
    }

    /// [`Self::situation`] for an operation started on `column`, as from that
    /// column's header, or on the grid cursor's column when `column` is
    /// `None`.
    #[must_use]
    pub(crate) fn operation_situation(&self, column: Option<&str>) -> brightfield_keys::Situation {
        let mut situation = self.window_situation();
        crate::operation_ui::open::hold(&mut situation, &self.operation_context(), column);
        // A restricted Protocol holds no table to make a step from. What an
        // operation lacks there is trust, or, for a Protocol holding a step
        // this edition cannot run, the full edition where that edition runs
        // the step and a Protocol Brightfield can run where it does not: each
        // need a held table would meet says so.
        if let Some(restricted) = &self.restricted {
            use brightfield_keys::{Condition, Grant, Need, Selected};
            let trust = if restricted
                .beyond
                .as_ref()
                .is_some_and(crate::beyond_edition::BeyondEdition::wants_newer)
            {
                NEEDS_NEWER_BRIGHTFIELD
            } else if restricted
                .beyond
                .as_ref()
                .is_some_and(|beyond| !beyond.full_edition_runs_it())
            {
                NEEDS_A_PROTOCOL_IT_CAN_RUN
            } else if restricted.beyond.is_some() {
                Need::Grant(Grant::FullEdition).default_sentence()
            } else {
                Need::Condition(Condition::Trusted).default_sentence()
            };
            for need in [
                Need::Condition(Condition::ProtocolSource),
                Need::Condition(Condition::EditableProtocol),
                Need::Condition(Condition::LoadedTable),
                Need::Condition(Condition::UnsavedWork),
                Need::Selected(Selected::GridCell),
                Need::Selected(Selected::GridRows),
                Need::Selected(Selected::GridColumn),
            ] {
                situation.instead.push((need, trust.to_string()));
            }
        }
        situation
    }

    /// What the window holds, as [`Self::situation`] says, short of the facts
    /// [`crate::operation_ui::open::hold`] adds for an operation: a header's
    /// menu adds those for each column.
    #[must_use]
    pub(crate) fn window_situation(&self) -> brightfield_keys::Situation {
        use brightfield_keys::{ColumnKind, Condition, Grant, Selected};
        let door = self.front_door_is_live();
        let model_pane = self.model.as_ref().filter(|m| m.shown());
        let protocol = &self.protocol.doc.model;

        let mut selected = Vec::new();
        let mut hold = |holds: bool, what: Selected| {
            if holds {
                selected.push(what);
            }
        };
        hold(!door, Selected::Protocol);
        hold(!door && self.graph_on_canvas(), Selected::Graph);
        // A draft is a chart once a cell is picked or a column put on it; the
        // four-square is no picture to copy or export.
        let a_chart = match &self.canvas_holds {
            CanvasHolds::Dashboard { .. } | CanvasHolds::Chart => true,
            CanvasHolds::Draft { .. } => self.charts.draft.as_ref().is_some_and(|d| d.picked),
            CanvasHolds::Graph
            | CanvasHolds::View { .. }
            | CanvasHolds::Report { .. }
            | CanvasHolds::Step { .. } => false,
        };
        hold(
            !door
                && a_chart
                && model_pane.is_none()
                && !self.charts.doc.is_empty()
                && !self.charts.doc.has_no_charts(),
            Selected::Chart,
        );
        // The grid draws a Protocol's table, and a live chart's rows where no
        // Protocol is behind it; Move grid moves either.
        hold(
            protocol.table().is_some() || (!door && self.charts.doc.is_live()),
            Selected::Rows,
        );
        hold(self.charts.doc.grid_cursor_on_cell(), Selected::GridCell);
        hold(
            protocol.picked_step().is_none()
                && (protocol.selected().is_some() || self.canvas_holds.node().is_some()),
            Selected::Asset,
        );
        hold(
            (self.protocol.doc.model.source().is_some() || self.editable_protocol_dir().is_some())
                && protocol.removable_step().is_some(),
            Selected::Step,
        );
        let focus = self.node_in_focus();
        hold(
            focus.as_ref().and_then(|f| f.table()).is_some(),
            Selected::NodeRows,
        );
        if let Some(pane) = model_pane {
            use brightfield_render::model_scene::Selection;
            selected.push(Selected::Model);
            match pane.doc.focus.selected {
                Some(Selection::Dataset(_)) => selected.push(Selected::ModelTable),
                Some(Selection::Relationship(_)) => selected.push(Selected::ModelJoin),
                None => {}
            }
        }

        let mut conditions = Vec::new();
        let mut when = |holds: bool, condition: Condition| {
            if holds {
                conditions.push(condition);
            }
        };
        when(self.charts.doc.selection_active(), Condition::SelectionHeld);
        when(
            self.charts.doc.last_shelf_edit().is_some(),
            Condition::EditToTakeBack,
        );
        when(self.can_step_back(), Condition::ExploratoryMove);
        let two_model_tables = model_pane.is_some_and(|pane| {
            pane.doc
                .model
                .datasets
                .iter()
                .filter(|d| crate::model_inspector::materialised(&pane.doc.model, &d.name))
                .count()
                >= 2
        });
        when(two_model_tables, Condition::TwoModelTables);
        // Work with nowhere to be saved greys Save, which would write nothing
        // (`save_is_greyed_over_a_chart_edit_with_no_protocol`).
        let unsaved = self.anything_to_save();
        let nowhere = unsaved.then(|| self.nowhere_to_save()).flatten();
        when(unsaved && nowhere.is_none(), Condition::UnsavedWork);
        // What Run acts on: a Protocol a data file or a folder made, one whose
        // panels the window holds as tiles, the model pane's, or a trusted one
        // opened through arc's reading with no table held yet. A Protocol held
        // back by a step this edition or this Brightfield cannot run is none,
        // panels or not: trust would not let it run, so Run says why in the
        // restriction's words below rather than asking for trust.
        when(
            self.holds_protocol_to_run()
                && self
                    .restricted
                    .as_ref()
                    .is_none_or(|restricted| restricted.beyond.is_none()),
            Condition::ProtocolToRun,
        );
        when(self.editor_unsaved(), Condition::EditorChanges);
        when(
            !door && self.restricted.is_none() && self.held_untrusted().is_none(),
            Condition::Trusted,
        );
        when(self.has_editable_protocol(), Condition::EditableProtocol);
        when(
            self.protocol_taking_sources().is_some(),
            Condition::TakesSources,
        );
        when(
            self.fetching.is_none() && self.has_data_to_reload(),
            Condition::FileToReload,
        );
        when(
            self.graph_filter_header_visible(),
            Condition::GraphFilterDrawn,
        );
        // The band is drawn where `carve_shelf_band` draws it: in the hero's
        // pane group, with the shelf on and the hero's channels to read. A
        // chart drawn as one picture in one pane draws none, and the band
        // itself outlives a chart that draws none, so it is not asked.
        when(
            self.charts.shelf.enabled
                && self.charts.doc.stacked_tiles().is_some()
                && hero_shelf_channels(&self.charts.doc).is_some(),
            Condition::ShelfDrawn,
        );
        // A run of the document open now, which Run would start a second of.
        when(!self.run_in_progress(), Condition::NotRunning);
        when(
            self.rows_reachable(focus.as_ref()),
            Condition::RowsReachable,
        );
        when(
            self.held_protocol_dir().is_some(),
            Condition::ProtocolFolder,
        );
        when(self.places_shown(), Condition::PlacesShown);
        let own_table = self.holds_protocol_tables();
        let focused_table = focus.as_ref().and_then(|f| f.table());
        // A step that writes a file has rows to preview and no table: moving to
        // one for a chart would run the Protocol, and write the file.
        let exporting = focused_table.and_then(|node| protocol.exporting_step(node));
        when(own_table && exporting.is_none(), Condition::DraftOpens);
        when(
            exporting.is_none()
                && (own_table
                    || (!matches!(self.canvas_holds, CanvasHolds::Chart)
                        && self
                            .tiles
                            .as_ref()
                            .and_then(crate::panel_tiles::PanelTiles::panels)
                            .is_some())
                    || focus
                        .as_ref()
                        .is_some_and(|f| self.chart_held_over(f).is_some())),
            Condition::ChartOpens,
        );
        when(self.has_chart_to_rename(), Condition::ChartToRename);
        when(self.has_chart_to_place(), Condition::ChartToPlace);
        when(
            !self.charts.doc.row_marks().here().is_empty()
                || self.charts.doc.row_marks().showing().is_some(),
            Condition::RowsMarked,
        );
        when(self.canvas_splits(), Condition::CanvasSplits);
        let node_run = exporting.is_none()
            && focused_table.is_some_and(|node| {
                self.held_protocol_dir().is_some() && protocol.node_has_run(node)
            });
        let table_rows = focused_table.and_then(|node| protocol.node_row_count(node));
        let fits_sheet = table_rows.is_none_or(crate::export::fits_a_sheet);
        when(node_run, Condition::NodeRun);
        when(fits_sheet, Condition::RowsFitASheet);
        let mut instead = Vec::new();
        if let Some(why) = nowhere {
            instead.push((
                brightfield_keys::Need::Condition(Condition::UnsavedWork),
                why.to_string(),
            ));
        }
        if let Some(step) = exporting {
            for (need, to) in [
                (Condition::ChartOpens, "chart"),
                (Condition::DraftOpens, "chart"),
                (Condition::NodeRun, "save"),
            ] {
                instead.push((
                    brightfield_keys::Need::Condition(need),
                    crate::generated::no_table_to(step, to),
                ));
            }
        }
        match self.report_export_readiness() {
            crate::window::ReportExportReadiness::Ready { .. } => {
                when(true, Condition::ReportToExport);
            }
            crate::window::ReportExportReadiness::Unavailable(sentence) => {
                instead.push((
                    brightfield_keys::Need::Condition(Condition::ReportToExport),
                    sentence,
                ));
            }
        }
        match self.protocol_tests_availability() {
            Ok(_) => {
                when(true, Condition::ProtocolTests);
            }
            Err(sentence) => {
                instead.push((
                    brightfield_keys::Need::Condition(Condition::ProtocolTests),
                    sentence,
                ));
            }
        }
        if let (Some(node), Some(rows)) = (
            focused_table,
            table_rows.filter(|&rows| !crate::export::fits_a_sheet(rows)),
        ) {
            let table = protocol.node_label(node);
            instead.push((
                brightfield_keys::Need::Condition(Condition::RowsFitASheet),
                format!(
                    "{table} has {} rows, more than an Excel sheet holds; save it as CSV.",
                    crate::column_header::thousands(rows)
                ),
            ));
        }

        // The model pane's run hands `arc` no secret, so whenever a step that
        // would run reads a secret (supplied or not), Run greys wherever it is
        // offered, saying where to run the Protocol.
        if !self.model_run_needs_secrets() {
            conditions.push(Condition::SecretsSupplied);
        } else {
            instead.push((
                brightfield_keys::Need::Condition(Condition::SecretsSupplied),
                crate::model_pane::MODEL_RUN_NEEDS_SECRETS.to_string(),
            ));
        }

        // A restricted Protocol is one Run has nothing it may act on, so Run
        // greys for the restriction's reason: the step this edition or this
        // Brightfield cannot run, or the trust it lacks. The sentence for a
        // window holding no Protocol would send the analyst to open one.
        if let Some(restricted) = &self.restricted {
            instead.push((
                brightfield_keys::Need::Condition(Condition::ProtocolToRun),
                restricted.run_refused(),
            ));
        }

        // A field of the grid's foot row being edited narrows or sorts the
        // rows as a preview, which is not a change: with nothing else to
        // save, Save says so and how the preview is kept.
        if let Some((field, _)) = self.charts.doc.foot_asking() {
            instead.push((
                brightfield_keys::Need::Condition(Condition::UnsavedWork),
                format!(
                    "Nothing to save: the {} under the grid is a preview. Press Enter to keep \
                     it, then Save to record it as a step.",
                    field.noun()
                ),
            ));
        }

        // Counted from the model the window holds, on the canvas or waiting
        // behind a table's grid, as `open_organise_joins` reads it.
        let sources = self.model.as_ref().map_or_else(
            || usize::from(self.protocol.doc.model.source().is_some()),
            |pane| pane.doc.model.datasets.len(),
        );
        brightfield_keys::Situation {
            sources,
            selected,
            // The shell reports a column of any kind until a command declares
            // a need for a typed one.
            column: protocol.outline_column().map(|_| ColumnKind::Any),
            grants: if crate::edition::current() == crate::edition::Edition::Full {
                vec![Grant::FullEdition]
            } else {
                Vec::new()
            },
            conditions,
            instead,
            cursor_column: None,
        }
    }

    /// The verb rows the inspector's Column section lists under a selected
    /// column, each greyed with what the window holds said of it. Empty while
    /// no column is selected, so a frame without one asks nothing.
    pub(super) fn column_verb_commands(&self) -> Vec<crate::inspector::ColumnCommand> {
        if self.charts.doc.selected_column().is_none() {
            return Vec::new();
        }
        let situation = self.situation();
        let registry = brightfield_keys::registry();
        let mut rows = crate::inspector::verb_commands(|longname| {
            registry
                .iter()
                .find(|v| v.longname == longname)
                .map(|verb| brightfield_keys::availability(verb, &situation))
        });
        rows.extend(self.retype_command());
        rows
    }

    /// The Column section's retype row, while the grid shows rows the model
    /// pane opened: greyed with what it needs when they are a join's, or the
    /// selected column is not one the model types. `None` with no model behind
    /// the grid, where there is no model to retype the column in.
    ///
    /// It shows no key: `⇧T` is the model pane's, and acts on the table the
    /// pane has selected.
    fn retype_command(&self) -> Option<crate::inspector::ColumnCommand> {
        let model = self.model.as_ref().filter(|m| m.in_grid.is_some())?;
        let column = self.charts.doc.selected_column()?.column.clone();
        let label = brightfield_keys::registry()
            .iter()
            .find(|v| v.longname == crate::inspector::RETYPE_COLUMN)?
            .label
            .to_string();
        let unavailable = match &model.grid_table {
            None => Some(RETYPE_NEEDS_A_TABLE.to_string()),
            Some(_) if self.holds_a_moved_node() => Some(RETYPE_NEEDS_A_TABLE.to_string()),
            Some(dataset) if !model.doc.model.datasets.iter().any(|d| d.name == *dataset) => {
                Some(RETYPE_NEEDS_A_TABLE.to_string())
            }
            Some(dataset)
                if !crate::model_inspector::is_field(&model.doc.model, dataset, &column) =>
            {
                Some(crate::model_inspector::not_a_field(dataset, &column))
            }
            Some(_) => None,
        };
        Some(crate::inspector::ColumnCommand {
            verb: crate::inspector::RETYPE_COLUMN,
            label,
            key: None,
            unavailable,
            operation: false,
        })
    }

    /// **Open the inspector's retype picker on the selected column** of the
    /// model's table in the grid, on the type the model gives it. Answers
    /// whether it opened; when it cannot, a toast says why, in the sentence
    /// its row is greyed with.
    pub fn retype_selected_column(&mut self, ctx: &egui::Context) -> bool {
        ctx.request_repaint();
        let Some(row) = self.retype_command() else {
            // Chosen from the menu or the palette with no column selected.
            self.toasts
                .push(Toast::new(Severity::Error, RETYPE_NEEDS_A_COLUMN));
            return false;
        };
        if let Some(why) = row.unavailable {
            self.toasts.push(Toast::new(Severity::Error, why));
            return false;
        }
        let (Some(model), Some(column)) = (self.model.as_ref(), self.charts.doc.selected_column())
        else {
            return false;
        };
        let Some(dataset) = model.grid_table.as_deref() else {
            return false;
        };
        match crate::model_inspector::retype_picker_on(&model.doc.model, dataset, &column.column) {
            Ok(picker) => {
                let column = column.column.clone();
                self.charts.inspector_retype.open(picker, &column);
                // Chosen from the menu or the palette with the rail shut, on
                // its Columns tab, or with its Column section closed, the
                // picker would open where nothing draws it.
                // Closing it, with or without a choice, puts the rail back.
                self.open_rail_for_ask(crate::inspector::Section::Column);
                true
            }
            Err(why) => {
                self.toasts.push(Toast::new(Severity::Error, why));
                false
            }
        }
    }

    /// The inspector's retype picker, while it is open. A test hook.
    #[must_use]
    pub fn inspector_retype(&self) -> &RetypeHandle {
        &self.charts.inspector_retype
    }

    /// Close the inspector's retype picker once what it was opened on has
    /// gone: the model from behind the grid, the table from the grid, or the
    /// column from the selection, as when another column is selected.
    pub(super) fn close_stale_retype(&self) {
        let Some(crate::model_inspector::ModelPicker::Retype { dataset, .. }) =
            self.charts.inspector_retype.picker()
        else {
            return;
        };
        let holds = self
            .model
            .as_ref()
            .filter(|m| m.in_grid.is_some())
            .and_then(|m| m.grid_table.as_deref())
            == Some(dataset.as_str())
            && self.charts.doc.selected_column().map(|c| c.column.clone())
                == self.charts.inspector_retype.opened_on();
        if !holds {
            self.charts.inspector_retype.close();
        }
    }

    /// The file whose column record (`datapackage.json`) holds the held table's columns, where a
    /// lasting record is kept: the file the dashboard or chart reads, excluding the model pane's
    /// own grid, a temporary run-table copy, a table held from a Protocol Brightfield did not
    /// make, or a table a later step makes.
    pub(super) fn column_record_file(&self) -> Option<PathBuf> {
        let model = &self.protocol.doc.model;
        // The canvas on a table a later step makes, as the inspector reads it
        // (`Self::inspected_table`): its rows are not the file's.
        let on_a_later_table = self
            .protocol
            .doc
            .canvas_holds
            .node()
            .is_some_and(|node| model.table() != Some(node));
        if self.model_behind_grid()
            || self.run_table_copy.is_some()
            || self.holds_a_moved_node()
            || on_a_later_table
        {
            return None;
        }
        model
            .source()
            .map(|source| source.data.clone())
            .or_else(|| self.data_file_to_reload())
    }

    /// Cached column preferences for `file`, validated against the backing `datapackage.json`'s
    /// `(modified, len)` metadata stamp so hand edits on disk or recovery from a previously
    /// unreadable package take effect without reloading the document, while unchanged frames
    /// share an `Rc` handle with no map clone. Returns `None` when `file` has no lasting column
    /// record or its package cannot be read.
    fn cached_preferences_for(
        &mut self,
        file: &std::path::Path,
    ) -> Option<std::rc::Rc<std::collections::BTreeMap<String, crate::column_record::Prefer>>> {
        let fresh = self.charts.format_record.as_ref().is_some_and(|cached| {
            if cached.file != file {
                return false;
            }
            match &cached.package {
                Some((pkg, stamp)) => crate::data_file::package_stamp(pkg) == *stamp,
                None => false,
            }
        });
        if !fresh {
            let entry = match crate::data_file::preferences_snapshot(file) {
                Some(snap) => super::CachedPreferences {
                    file: file.to_path_buf(),
                    package: Some((snap.package, snap.stamp)),
                    prefs: snap.preferences.map(std::rc::Rc::new),
                },
                None => super::CachedPreferences {
                    file: file.to_path_buf(),
                    package: None,
                    prefs: None,
                },
            };
            self.charts.format_record = Some(entry);
        }
        self.charts
            .format_record
            .as_ref()
            .and_then(|cached| cached.prefs.as_ref().map(std::rc::Rc::clone))
    }

    /// Cached column preferences for [`Self::column_record_file`], or `None` when no lasting
    /// column record stands behind the held table.
    pub(super) fn cached_column_preferences(
        &mut self,
    ) -> Option<std::rc::Rc<std::collections::BTreeMap<String, crate::column_record::Prefer>>> {
        let file = self.column_record_file()?;
        self.cached_preferences_for(&file)
    }

    /// The file whose record a column's format is kept in for the inspector drop-down:
    /// [`Self::column_record_file`], additionally excluding a saved chart that opening the file
    /// again would not read back (any but an own-files Protocol's page of its table). Both the
    /// drop-down and the choice it makes ask this, so a choice is never taken where no drop-down
    /// is offered.
    fn format_file(&self) -> Option<PathBuf> {
        let model = &self.protocol.doc.model;
        // A saved chart the reopen would not read back: showing a format opens the file again,
        // which reads only an own-files Protocol's page of its table (its `dashboards/` chart, or
        // the older `panels/` one), so any other saved chart would give way to another.
        let spec = self.charts.doc.spec_path.as_deref();
        let on_a_saved_chart = spec
            .and_then(|spec| spec.parent()?.file_name()?.to_str())
            .is_some_and(|folder| {
                use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR, PANELS_DIR};
                [CHARTS_DIR, DASHBOARDS_DIR, PANELS_DIR].contains(&folder)
            });
        let read_back = self.own_protocol.is_some()
            && model.source().is_some_and(|source| {
                let absolute = |p: &std::path::Path| std::path::absolute(p).ok();
                let spec = spec.and_then(absolute);
                spec.is_some()
                    && [source.chart_file(), source.older_chart_file()]
                        .iter()
                        .any(|page| absolute(page) == spec)
            });
        if on_a_saved_chart && !read_back {
            return None;
        }
        self.column_record_file()
    }

    /// Declare the format drop-down the inspector's Column section draws for the selected
    /// column, when a column is selected and [`Self::format_file`] gives a file
    /// (`a_held_table_offers_no_column_format` in `tests/open_hand_written.rs`).
    pub(super) fn declare_format_offer(&mut self) {
        let offer = (|| {
            let file = self.format_file()?;
            let column = self.charts.doc.selected_column()?.clone();
            let prefs = self.cached_preferences_for(&file)?;
            let prefer = prefs.get(&column.column).cloned().unwrap_or_default();
            crate::column_format::offer_for(&column, &prefer)
        })();
        self.charts.inspector_format.set(offer);
    }

    /// **Keep an axis's format specifier as its column's preference** when the explorer accepts
    /// the offer beneath the chart shelf's `format` row.
    ///
    /// Writes `prefer` into the source record and refreshes the column's in-memory representation
    /// across the grid, the Columns tab, the tooltip, the inspector drop-down and the shelf's
    /// `format` row without reopening the file, so any unsaved chart edits stay intact.
    pub(super) fn keep_axis_format_preference(
        &mut self,
        ctx: &egui::Context,
        offer: crate::shelf::FormatPreferenceOffer,
    ) {
        ctx.request_repaint();
        if self.fetching.is_some()
            || self.opening.is_some()
            || self.landed.is_some()
            || self.closing
            || self.close_after_runs
        {
            self.toasts
                .push(Toast::new(Severity::Warning, FORMAT_NEEDS_A_SETTLED_WINDOW));
            return;
        }
        let Some(file) = self.column_record_file() else {
            return;
        };
        if !offer.kind.accepts(&offer.specifier) {
            return;
        }
        if !self.active_layer_reads_held_table() {
            return;
        }
        let held = super::node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
        let Some(profile) = crate::shelf_edit::find_column(held, &offer.column).cloned() else {
            return;
        };
        let now = crate::data_file::preference_of(&file, &offer.column);
        let prefer = offer.kind.put(&now, Some(offer.specifier.clone()));
        self.charts.format_record = None;
        let record = match crate::data_file::set_preference_record(&file, &offer.column, prefer) {
            Ok(record) => record,
            Err(e) => {
                self.toasts.push(Toast::new(
                    Severity::Error,
                    format!("Could not save the format of {}: {e}", offer.column),
                ));
                return;
            }
        };
        // For Protocol `.grid/` files, merge folded dataset `written` metadata
        // (such as `currency_symbol` and `negatives`) with the newly saved
        // preference before rebuilding the live representation.
        let record = crate::data_file::settled(&file)
            .fields
            .remove(&offer.column)
            .unwrap_or(record);
        let existing_facts = self.charts.doc.column_facts().get(&offer.column).cloned();
        let label = existing_facts.as_ref().and_then(|f| f.label.as_deref());
        let rep = crate::dashboard::representation_with_record(&profile, label, &record, false);
        self.protocol
            .doc
            .model
            .set_column_representation(&offer.column, rep.clone());
        let columns = self.protocol.doc.model.columns();
        self.charts
            .doc
            .update_column_representation(columns, &offer.column, rep);
        self.rebind_shelf();
        self.toasts.push(Toast::new(
            Severity::Success,
            format!("Kept {} as {}'s format", offer.specifier, offer.column),
        ));
    }

    /// The format drop-down the inspector's Column section draws. A test hook.
    #[must_use]
    pub fn inspector_format(&self) -> &crate::column_format::FormatHandle {
        &self.charts.inspector_format
    }

    /// **Keep the format the inspector's format drop-down chose** as the selected column's
    /// preference, in the record of the file the dashboard reads, then open that file again so
    /// its tiles, the grid and the tooltip are drawn from the record as it now stands, with the
    /// column still selected.
    ///
    /// Nothing is written when the file cannot be opened again at once: while an open is fetching,
    /// reading on a worker or waiting on the close question, while the window is closing, or while
    /// the window holds edits no file holds, the dashboard's, the YAML editor's or the model
    /// pane's (opening the file again would ask to drop them). A toast says why, so the record
    /// never prefers a format the window is not drawing.
    pub(super) fn take_inspector_format(&mut self, ctx: &egui::Context) {
        let Some((column, kind, format)) = self.charts.inspector_format.take_chosen() else {
            return;
        };
        let Some(file) = self.format_file() else {
            return;
        };
        ctx.request_repaint();
        let refusal = if self.fetching.is_some()
            || self.opening.is_some()
            || self.landed.is_some()
            || self.closing
            || self.close_after_runs
        {
            Some(FORMAT_NEEDS_A_SETTLED_WINDOW)
        } else if self.has_unsaved_work() {
            Some(FORMAT_NEEDS_SAVED_EDITS)
        } else {
            None
        };
        if let Some(why) = refusal {
            self.toasts.push(Toast::new(Severity::Warning, why));
            return;
        }
        let now = crate::data_file::preference_of(&file, &column);
        let prefer = kind.put(&now, format);
        // Read again from the file on the next frame, whatever the write did.
        self.charts.format_record = None;
        if let Err(e) = crate::data_file::set_preference(&file, &column, prefer) {
            self.toasts.push(Toast::new(
                Severity::Error,
                format!("Could not save the format of {column}: {e}"),
            ));
            return;
        }
        self.open_for_format(ctx, &file);
        // The new dashboard selects nothing; the analyst was looking at this column.
        self.charts.doc.select_column(&column);
    }

    /// Open `file`, the file the dashboard reads, again after its record changed, as little as
    /// that needs, keeping the grid's sort: an own-files Protocol's grid copy is
    /// opened as it is, with no run of the Protocol (its steps, packages and copy are not what
    /// changed); any other file is opened as Reload opens it.
    fn open_for_format(&mut self, ctx: &egui::Context, file: &std::path::Path) {
        // The rails and the inspector's sections stay as the analyst has them: the format was
        // chosen in the inspector, which a new document's defaults could shut.
        let rails = (self.collapsed.clone(), self.inspector_open.clone());
        match self.own_protocol.clone() {
            None => self.open_keeping_grid(ctx, file),
            Some(protocol) => {
                match crate::data_file::open_grid_copy_in_mode(file, &protocol, self.mode) {
                    Ok(opened) => self.keeping_grid(|app| {
                        app.adopt_one_source_reloading(ctx, opened, protocol);
                    }),
                    Err(e) => {
                        self.say_protocol_open_failed(ctx, &file.to_string_lossy(), e);
                        return;
                    }
                }
            }
        }
        (self.collapsed, self.inspector_open) = rails;
    }

    /// **Make the edits the inspector's retype picker chose**, through the
    /// model pane behind the grid, as the pane's own picker makes them: the
    /// model is written and its silver steps run again. The grid then opens
    /// the table's rows again, cast to the new type, with the column still
    /// selected; while the dashboard holds edits no file holds, the grid
    /// stays as it is and a banner says how to see the new values.
    pub(super) fn take_inspector_retype(&mut self, ctx: &egui::Context) {
        for action in self.charts.inspector_retype.take_chosen() {
            let crate::model_inspector::ModelAction::Edit(brightfield_ossie::Edit::Retype {
                dataset,
                field,
                ..
            }) = &action
            else {
                continue;
            };
            let (dataset, field) = (dataset.clone(), field.clone());
            if self.refuse_if_the_folder_is_gone(ctx) {
                return;
            }
            if let Some(dir) = self.model.as_ref().map(|m| m.doc.protocol.dir.clone()) {
                if self.reference_joins.preview_runs_in(&dir) {
                    self.toasts.push(Toast::new(
                        Severity::Info,
                        "Wait for the reference-join preview to finish, then try again.",
                    ));
                    ctx.request_repaint();
                    return;
                }
                self.join_workbench.worker.drain_dir(&dir);
                self.reference_joins.drain_dir(&dir);
            }
            let Some(model) = self.model.as_mut() else {
                return;
            };
            match model.doc.dispatch(action) {
                crate::model_pane::Dispatched::Done(said) => {
                    self.toasts.push(Toast::new(Severity::Success, said));
                    self.show_retyped(ctx, &dataset, &field);
                }
                other => {
                    self.report_model_dispatch(ctx, other);
                    self.refresh_model_possible_copies();
                }
            }
        }
    }

    /// Open `dataset`'s rows in the grid again after `field` was retyped, and
    /// select `field` there, unless the dashboard holds unsaved edits.
    fn show_retyped(&mut self, ctx: &egui::Context, dataset: &str, field: &str) {
        let banner = NotificationId::new(RETYPED_UNSAVED);
        if self.charts.doc.has_unsaved_work() {
            self.retyped_unsaved = Some((dataset.to_string(), field.to_string()));
            self.notifications
                .raise(retyped_notice(dataset, field, true));
            self.refresh_model_possible_copies();
            return;
        }
        self.retyped_unsaved = None;
        self.notifications.dismiss(banner);
        let target = brightfield_render::model_scene::Selection::Dataset(dataset.to_string());
        if self.open_model_in_grid(ctx, &target) {
            self.charts.doc.select_column(field);
        } else {
            self.refresh_model_possible_copies();
        }
    }

    /// Once the edits the retype notice waited on are saved or discarded, open
    /// the retyped rows the notice was about. Nothing for any other `notice`.
    pub(super) fn show_retyped_once_settled(
        &mut self,
        ctx: &egui::Context,
        notice: NotificationId,
    ) {
        if notice != NotificationId::new(RETYPED_UNSAVED) {
            return;
        }
        if let Some((dataset, field)) = self.retyped_unsaved.take() {
            self.show_retyped(ctx, &dataset, &field);
        }
    }

    /// What the inspector's Column section lists for the selected column: the
    /// operations started on it from the grid, then the verbs. Empty while no
    /// column is selected.
    #[must_use]
    pub fn inspector_column_commands(&self) -> Vec<crate::inspector::ColumnCommand> {
        let Some(column) = self.charts.doc.selected_column() else {
            return Vec::new();
        };
        crate::inspector::column_commands(
            &self.charts.doc,
            &column.column,
            self.column_verb_commands(),
        )
    }

    /// Whether the command named `longname` can act on what the window holds,
    /// and the sentence it says when it cannot. `None` for a longname the
    /// registry lacks.
    #[must_use]
    pub fn availability_of(&self, longname: &str) -> Option<brightfield_keys::Availability> {
        let situation = self.situation();
        brightfield_keys::registry()
            .iter()
            .find(|v| v.longname == longname)
            .map(|verb| crate::operation_ui::verb_availability(verb, &situation))
    }
}

#[cfg(test)]
mod tests {
    use super::is_writable_protocol_dir;

    #[test]
    fn writable_protocol_dir_checks_real_manifest_write_access_without_touching_mtime() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir =
            std::env::temp_dir().join(format!("bf-writable-dir-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let manifest = dir.join("arcform.yaml");
        std::fs::write(&manifest, "name: probe\nsteps: []\n").expect("manifest");
        let before_mtime = std::fs::metadata(&manifest)
            .expect("meta")
            .modified()
            .expect("mtime");

        assert!(is_writable_protocol_dir(&dir));
        let after_mtime = std::fs::metadata(&manifest)
            .expect("meta")
            .modified()
            .expect("mtime");
        assert_eq!(before_mtime, after_mtime);

        let mut perms = std::fs::metadata(&manifest).expect("meta").permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&manifest, perms).expect("set readonly");
        assert!(!is_writable_protocol_dir(&dir));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o644))
                .expect("restore manifest perms");
            // Read-only folder (0555) with writable manifest (0644): arc's
            // atomic rename cannot create a temp file in `dir`, so it must be
            // treated as non-writable.
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555))
                .expect("set dir readonly");
            assert!(!is_writable_protocol_dir(&dir));
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))
                .expect("restore dir perms");
            assert!(is_writable_protocol_dir(&dir));
        }
        assert!(!is_writable_protocol_dir(&dir.join("missing")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
