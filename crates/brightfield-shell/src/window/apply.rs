//! Performing the requests a frame's panes raised: the dispatch of each verb
//! to what performs it, the SQL of the step the canvas shows, and removing a
//! recorded step or putting it back, with the sentences a refusal says.

use brightfield_keys::activity::SPLIT_CANVAS;
use brightfield_workbench::{PaneKey, Request};
use meridian_egui::{Notification, NotificationId, Severity, Toast};

use crate::app::CHART;
use crate::protocol::NodeView;

use super::keys::{navigation_verb, registered_longname};
use super::{
    chart_rename_sheet, console_tab_of, dashboard_add_sheet, declared_sentence, place_move_verb,
    CanvasHolds, Leaving, MeridianApp, PlaceField, CLEAR_SELECTION, COPY_CHART_PICTURE,
    CYCLE_SPINE_WIDTH, EXPORT_CHART_PICTURE, EXPORT_REPORT_PDF, INSPECTOR_TOGGLE,
    KEEP_SELECTION_AS_FILTER, NAVIGATOR_TOGGLE, NEW_PROTOCOL, OPEN_CREDENTIALS,
    OPEN_DOWNLOADED_ASSETS, OPEN_PREFERENCES, OPEN_VERB, QUICK_OPEN, QUIT, RELOAD_DATA,
    RENAME_PROTOCOL, RUN_PROTOCOL, RUN_PROTOCOL_TESTS, SAVE_PROTOCOL, SAVE_ROWS_CSV,
    SAVE_ROWS_EXCEL, SAVE_SPEC, SHARE_PROTOCOL, SHOW_STORED_VALUES, TOGGLE_CONSOLE,
    UNTRUST_PROTOCOL,
};

/// The banner's title when a step later steps read is asked to be removed.
pub const REMOVE_STEP_REFUSED: &str = "This step cannot be removed";

/// The notice's title when a removed step's SQL file could not be deleted after arc took the step
/// out of `arcform.yaml`.
pub const SQL_FILE_LEFT_BEHIND: &str = "The removed step's SQL file was left behind";

/// The banner's title when the Protocol changed while a step was being removed, and the manifest
/// could not be put back as it was before arc's delete.
pub const REMOVAL_NOT_PUT_BACK: &str = "The Protocol changed during the removal";

/// What that banner says, and only what is known: the Protocol changed while `step` was being
/// removed and could not be put back, the steps `missing` now compared with the read before the
/// delete (left out when the manifest read after it does not load), and where the copy from
/// before is kept.
pub(super) fn not_put_back_sentence(step: &str, missing: Option<&[String]>) -> String {
    let missing = match missing {
        None => String::new(),
        Some([]) => " No step that was in it before is missing now.".to_string(),
        Some(names) => format!(" Missing now: {}.", named_list(names)),
    };
    format!(
        "The Protocol changed while {step} was being removed, and it could not be put back automatically.{missing} The copy from before is in Versions."
    )
}

/// The banner's title when a removed step that reads one removed after it is asked to be put back.
pub const PUT_BACK_REFUSED: &str = "This step cannot be put back";

/// `a`, `a and b`, `a, b and c`.
pub(super) fn named_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// The sentence a refused removal says: the steps that read what `step` makes, each named.
pub(super) fn readers_sentence(step: &str, readers: &[String]) -> String {
    let verb = if readers.len() == 1 { "reads" } else { "read" };
    let them = if readers.len() == 1 { "it" } else { "them" };
    format!(
        "{} {verb} what {step} makes. Remove {them} first, then {step}.",
        named_list(readers)
    )
}

/// The sentence a refused put-back says: `step` reads what the removed steps `read` make.
fn put_back_sentence(step: &str, read: &[String]) -> String {
    let (makes, is, them) = if read.len() == 1 {
        ("makes", "is", "it")
    } else {
        ("make", "are", "them")
    };
    format!(
        "{step} reads what {} {makes}, which {is} removed too. Put {them} back first.",
        named_list(read)
    )
}

impl MeridianApp {
    /// The verbs the window applied from a request on the last frame drawn.
    #[must_use]
    pub fn verbs_applied(&self) -> &[&'static str] {
        &self.verbs_applied
    }

    /// Perform the requests the frame's panes raised, now that the tile tree's
    /// borrow is over.
    ///
    /// A verb goes to the model of the document the canvas holds. Both
    /// documents' panes draw in the same frame, so this is a routing choice
    /// rather than a deduction: the canvas is the region a verb typed with no
    /// pane focused is most plausibly aimed at, and `ProtocolModel::dispatch`
    /// silently no-ops a verb it does not know, so a verb sent to the wrong
    /// one would vanish rather than misfire. The chart side has no model; its
    /// verbs act on the document directly, and the branch is spelled out so
    /// that a chart control declaring a verb it does not handle is a change to
    /// *this* line rather than a button that silently does nothing.
    ///
    /// Two verbs are the **window's** rather than either document's and are
    /// intercepted above the branch — see the comments on each.
    pub(super) fn apply(
        &mut self,
        ctx: &egui::Context,
        graph_on_canvas: bool,
        mut requests: Vec<Request>,
    ) {
        // The spine head's New chart chip asks for the verb the pane
        // header's New chart button does, by pointer.
        if self.protocol.doc.take_new_chart_pick() {
            requests.push(Request::VerbByPointer(brightfield_workbench::Verb::new(
                brightfield_keys::activity::NEW_CHART,
            )));
        }
        for request in requests {
            let (request, by_pointer) = match request {
                Request::VerbByPointer(verb) => (Request::Verb(verb), true),
                other => (other, false),
            };
            let dispatch = by_pointer.then(|| self.dispatch_context());
            // The verb's registered name, noted as applied once an arm below
            // has taken it. An arm that finds the verb is not one it performs
            // says so.
            let asked = match &request {
                Request::Verb(verb) => registered_longname(verb.as_str()),
                _ => None,
            };
            let mut taken = true;
            let mut teach = true;
            match request {
                // The palette, the help sheet and the Graph filter search,
                // chosen from a menu: what their keys open or focus.
                Request::Verb(verb) if verb.as_str() == "open-palette" => {
                    self.open_palette_for_canvas(ctx, graph_on_canvas);
                }
                Request::Verb(verb) if verb.as_str() == "open-help" => {
                    self.open_help(ctx);
                }
                Request::Verb(verb) if verb.as_str() == "focus-jump" => {
                    taken = self.graph_filter_header_visible();
                    if taken {
                        self.protocol.doc.model.drop_chord();
                        self.protocol.doc.model.filter_search_focused = true;
                        ctx.request_repaint();
                    }
                }
                Request::Verb(verb) if verb.as_str() == QUICK_OPEN => {
                    taken = matches!(
                        self.availability_of(QUICK_OPEN),
                        Some(brightfield_keys::Availability::Available)
                    );
                    if taken {
                        self.open_quick_open(ctx);
                    }
                }
                // set-channel hands the hero pane's keys to the shelf band, as
                // `e` does with the pane focused.
                Request::Verb(verb) if verb.as_str() == "set-channel" => {
                    // Read as `ShelfDrawn` is, not off the band, which stays
                    // made after the shelf is switched off
                    // (`e_on_a_chart_that_draws_no_shelf_says_its_sentence`).
                    taken = !graph_on_canvas
                        && matches!(
                            self.availability_of("set-channel"),
                            Some(brightfield_keys::Availability::Available)
                        );
                    if taken {
                        self.ws_mut().set_focus(PaneKey::new(CHART));
                        self.charts.shelf.holds = true;
                        ctx.request_repaint();
                    }
                }
                // The Change section opens on the marks, as its key opens it.
                Request::Verb(verb) if verb.as_str() == super::change_host::CHANGE_CHART => {
                    taken = !graph_on_canvas && self.change_chart();
                    if taken {
                        ctx.request_repaint();
                    }
                }
                // A step removed, a step picked, and an address copied are the
                // Protocol model's whatever the canvas holds, as a column put
                // on a channel is.
                Request::Verb(verb)
                    if matches!(
                        verb.as_str(),
                        crate::protocol::REMOVE_STEP | crate::protocol::PICK_STEP | "yank-address"
                    ) =>
                {
                    let canvas_node = self.protocol.doc.canvas_holds.node().cloned();
                    let before_pick = self.protocol.doc.model.held_pick();
                    taken = self
                        .protocol
                        .doc
                        .model
                        .dispatch(verb.as_str(), canvas_node.as_ref());
                    if verb.as_str() == crate::protocol::PICK_STEP && !graph_on_canvas && taken {
                        if let Some(step) = self.protocol.doc.model.picked_step().cloned() {
                            if self.deselect_panel_tile_cleanly() {
                                self.graph_reached_from = None;
                                self.canvas_holds = CanvasHolds::Step { step };
                            } else {
                                self.protocol.doc.model.restore_pick(before_pick);
                            }
                        }
                    }
                    if verb.as_str() == "yank-address" {
                        self.take_graph_yank(ctx, graph_on_canvas);
                    }
                    if taken {
                        ctx.request_repaint();
                    }
                }
                // open-home is the window's verb, not either document's, so
                // it is handled before the branch rather than inside it. The
                // chart arm string-matches only clear-selection, and the graph
                // arm forwards to `model.dispatch`, which would silently no-op
                // an unknown verb — so without this intercept the verb would
                // reach neither handler.
                Request::Verb(verb) if verb.as_str() == "open-home" => {
                    self.leave(ctx, Leaving::Home);
                }
                // quit is the window's for the same reason: the close question is the window's
                // to ask, over whichever document holds the draft.
                Request::Verb(verb) if verb.as_str() == QUIT => {
                    self.leave(ctx, Leaving::Quit);
                }
                // The open picker is the window's too, for the same reason: chosen from a
                // palette, it asks for the picker as Cmd+O does, and the dialog runs after this.
                Request::Verb(verb) if verb.as_str() == OPEN_VERB => {
                    self.pick_requested = true;
                }
                // Opening the check form in the inspector's Operation section.
                Request::Verb(verb) if verb.as_str() == crate::check_form::ADD_CHECK_VERB => {
                    taken = self.start_check_form(ctx);
                }
                // Opening the command form in the inspector's Operation section.
                Request::Verb(verb) if verb.as_str() == crate::command_form::ADD_COMMAND_VERB => {
                    taken = self.start_command_form(ctx);
                }
                // Opening the derive-by-example form in the inspector's Operation section.
                Request::Verb(verb)
                    if verb.as_str() == crate::by_example::DERIVE_BY_EXAMPLE_VERB =>
                {
                    taken = self.start_by_example_form(ctx);
                }
                // An operation's verb is the window's: chosen from a palette or a menu, it starts
                // the operation as its key does, or says what it needs. `open-sources-browser` is
                // `read-file`'s, so it comes here too and opens the browser over the Protocol the
                // window holds, whichever document is on the canvas.
                Request::Verb(verb) if crate::operation_ui::by_verb(verb.as_str()).is_some() => {
                    taken = self.start_operation_verb(ctx, verb.as_str());
                }
                // A built operator slot starts its schema-driven form in the
                // Inspector's Operation section (or SpinePick for Spine-scoped
                // operators), or reports why it cannot start.
                Request::Verb(verb) if crate::operator_ui::by_verb(verb.as_str()).is_some() => {
                    taken = self.start_operator(verb.as_str(), ctx);
                }
                // Retype, from the inspector's Column section over the rows the model pane
                // opened: the pane is behind the grid, so the inspector asks for the type.
                Request::Verb(verb)
                    if verb.as_str() == crate::inspector::RETYPE_COLUMN
                        && self.model_behind_grid() =>
                {
                    taken = self.retype_selected_column(ctx);
                }
                // The model pane's verbs are its own, chosen from the palette it opens.
                Request::Verb(verb) if crate::model_pane::is_model_verb(verb.as_str()) => {
                    self.perform_model_verb(ctx, verb.as_str());
                }
                // The navigator rail's toggle spans both documents for the
                // same reason open-home does — it is the window's verb, not
                // one document's — so it is intercepted here rather than
                // inside the branch, which would send it to a model that
                // silently no-ops an unknown verb.
                Request::Verb(verb) if verb.as_str() == NAVIGATOR_TOGGLE => {
                    self.toggle_navigator_focus(ctx);
                }
                Request::Verb(verb) if verb.as_str() == CYCLE_SPINE_WIDTH => {
                    self.cycle_spine_width(ctx);
                }
                // The inspector rail is the window's, as the navigator's is.
                Request::Verb(verb) if verb.as_str() == INSPECTOR_TOGGLE => {
                    taken = self.toggle_inspector_rail(ctx);
                }
                // The console is the window's too, and so is each of its tabs:
                // the panes are both documents', and the rail is the window's.
                Request::Verb(verb) if verb.as_str() == TOGGLE_CONSOLE => {
                    taken = self.toggle_console(ctx);
                }
                // The grid's stored values are the window's: one view for
                // every grid, as the Columns tab's example values are.
                Request::Verb(verb) if verb.as_str() == SHOW_STORED_VALUES => {
                    taken = self.toggle_stored_values(ctx);
                }
                // The grid's cells on the clipboard, over a table or a step's preview.
                Request::Verb(verb) if crate::grid_copy::COPY_VERBS.contains(&verb.as_str()) => {
                    taken = self.copy_from_grid(ctx, verb.as_str());
                }
                // The marks on the grid's rows.
                Request::Verb(verb) if crate::row_marks::MARK_VERBS.contains(&verb.as_str()) => {
                    taken = self.mark_verb(ctx, verb.as_str());
                }
                Request::Verb(verb) if verb.as_str() == crate::versions::OPEN_PROTOCOL_VERSIONS => {
                    taken = self.open_protocol_versions(ctx);
                }
                Request::Verb(verb) if console_tab_of(verb.as_str()).is_some() => {
                    taken = self.open_console_tab(ctx, verb.as_str());
                }
                Request::Verb(verb) if verb.as_str() == SPLIT_CANVAS => {
                    taken = self.split_canvas(ctx);
                }
                // reload-data is the window's verb for the same reason
                // open-home is: the notice that raises it lives on the chart
                // document, but reloading is a fresh open of a file, not a
                // dispatch either document's model would recognise. Without
                // this intercept the graph-on-canvas arm below would forward
                // it to `model.dispatch`, which silently no-ops an unknown
                // verb.
                Request::Verb(verb) if verb.as_str() == RELOAD_DATA => {
                    self.reload_data_file(ctx);
                }
                // run-protocol is the window's: it writes the spec, starts a
                // worker and later replaces the Protocol document, none of
                // which either document's model can do to itself.
                Request::Verb(verb) if verb.as_str() == RUN_PROTOCOL => {
                    taken = self.run_protocol(ctx);
                }
                Request::Verb(verb) if verb.as_str() == RUN_PROTOCOL_TESTS => {
                    taken = self.run_protocol_tests(None, ctx);
                }
                // The ribbon's verbs are the window's: the ribbon is chrome, which
                // neither document's model draws.
                Request::Verb(verb)
                    if brightfield_keys::ribbon::RIBBON_VERBS.contains(&verb.as_str()) =>
                {
                    taken = self.perform_ribbon_verb(ctx, verb.as_str());
                }
                // The node's activities are the window's for the same reason:
                // what the canvas holds is the window's latch.
                Request::Verb(verb)
                    if brightfield_keys::activity::ACTIVITY_VERBS.contains(&verb.as_str()) =>
                {
                    taken = self.perform_activity(ctx, verb.as_str());
                }
                // New chart is the window's for the same reason.
                Request::Verb(verb) if verb.as_str() == brightfield_keys::activity::NEW_CHART => {
                    taken = self.new_chart(ctx);
                }
                // Step back peels off the last uncommitted exploratory move.
                Request::Verb(verb) if verb.as_str() == brightfield_keys::activity::STEP_BACK => {
                    taken = self.step_back(ctx);
                }
                // Rename chart is the window's for the same reason.
                Request::Verb(verb) if verb.as_str() == chart_rename_sheet::RENAME_CHART => {
                    taken = matches!(
                        self.availability_of(chart_rename_sheet::RENAME_CHART),
                        Some(brightfield_keys::Availability::Available)
                    );
                    if taken {
                        self.open_rename_chart();
                    }
                }
                // Add to dashboard is the window's for the same reason.
                Request::Verb(verb) if verb.as_str() == dashboard_add_sheet::ADD_TO_DASHBOARD => {
                    taken = matches!(
                        self.availability_of(dashboard_add_sheet::ADD_TO_DASHBOARD),
                        Some(brightfield_keys::Availability::Available)
                    );
                    if taken {
                        self.open_add_to_dashboard();
                    }
                }
                // A paste is the window's: the clipboard's text comes back on a later frame.
                Request::Verb(verb) if verb.as_str() == crate::paste_table::PASTE_TABLE => {
                    taken = matches!(
                        self.availability_of(crate::paste_table::PASTE_TABLE),
                        Some(brightfield_keys::Availability::Available)
                    );
                    if taken {
                        self.ask_for_paste(ctx);
                    }
                }
                // The open places are the window's for the same reason.
                Request::Verb(verb)
                    if brightfield_keys::places::PLACE_VERBS.contains(&verb.as_str()) =>
                {
                    let before = self.place_count();
                    taken = self.perform_place_verb(ctx, verb.as_str());
                    // A list of one cannot move or close, so teach nothing when
                    // the menu item left the canvas as it was (matching PlaceAsk).
                    teach = before > 1 && self.leaving.is_none();
                }
                // save-protocol is the window's for the same reason: the editor raises it after
                // saving its buffer, and what it writes is the Protocol's, not either document's.
                Request::Verb(verb) if verb.as_str() == SAVE_PROTOCOL => {
                    self.save_everything(ctx);
                }
                // save-spec is the YAML editor's save, reached here when it is chosen away from
                // the editor's text: a palette, or the Inspector's button. It writes the
                // editor's file and nothing of the Protocol.
                Request::Verb(verb) if verb.as_str() == SAVE_SPEC => {
                    taken = self.editor_unsaved() && self.save_editor_buffer();
                    ctx.request_repaint();
                }
                // rename-protocol is the window's as F2 is: chosen from a palette, it opens the
                // title band's name field over the Protocol the window holds.
                // new-protocol is the window's as Cmd+N is: chosen from a palette, it asks where.
                Request::Verb(verb) if verb.as_str() == NEW_PROTOCOL => {
                    self.ask_new_protocol();
                }
                // open-preferences is the window's as Cmd+, is.
                Request::Verb(verb) if verb.as_str() == OPEN_PREFERENCES => {
                    self.open_preferences();
                }
                // open-downloaded-assets opens the Downloaded assets sheet from either palette.
                Request::Verb(verb) if verb.as_str() == OPEN_DOWNLOADED_ASSETS => {
                    self.open_downloaded_assets(ctx);
                }
                // open-credentials opens the Credentials sheet from either palette.
                Request::Verb(verb) if verb.as_str() == OPEN_CREDENTIALS => {
                    self.open_credentials(ctx);
                }
                Request::Verb(verb) if verb.as_str() == RENAME_PROTOCOL => {
                    self.open_place_field(PlaceField::Name);
                    taken = self.place_edit.is_some();
                    ctx.request_repaint();
                }
                // untrust-protocol is the window's as Trust on the restricted band is: the trust
                // store and the reopen are the window's, not either document's.
                Request::Verb(verb) if verb.as_str() == UNTRUST_PROTOCOL => {
                    self.untrust_open_protocol(ctx);
                }
                // organise-joins is the window's too: the sheet is over the model it holds.
                Request::Verb(verb) if verb.as_str() == crate::protocol::ORGANISE_JOINS => {
                    self.open_organise_joins(ctx);
                }
                // The picture verbs are the window's: what they draw is the
                // chart document's, and where a file goes is the window's to
                // say. Over the graph there is no chart, and they say so.
                Request::Verb(verb)
                    if matches!(verb.as_str(), COPY_CHART_PICTURE | EXPORT_CHART_PICTURE) =>
                {
                    if graph_on_canvas {
                        self.toasts.push(Toast::new(
                            Severity::Info,
                            declared_sentence(
                                verb.as_str(),
                                brightfield_keys::Need::Selected(brightfield_keys::Selected::Chart),
                            ),
                        ));
                    } else {
                        self.chart_picture(ctx, verb.as_str());
                    }
                }
                // The row-save verbs are the window's: they copy the focused
                // table's whole output out of the last run's database as Excel
                // or CSV, and where the file goes is the window's to say.
                Request::Verb(verb) if matches!(verb.as_str(), SAVE_ROWS_EXCEL | SAVE_ROWS_CSV) => {
                    let format = if verb.as_str() == SAVE_ROWS_EXCEL {
                        crate::export::DataFormat::Xlsx
                    } else {
                        crate::export::DataFormat::Csv
                    };
                    self.save_node_rows(ctx, verb.as_str(), format);
                }
                // Save a copy to share: opens the dialog listing what travels in
                // the Protocol archive and gating Save on a fresh run.
                Request::Verb(verb) if verb.as_str() == SHARE_PROTOCOL => {
                    self.open_share_dialog(ctx);
                }
                // Export bound report as PDF: checks run freshness, confirms when any
                // narrative premise check failed or did not run, and saves the PDF.
                Request::Verb(verb) if verb.as_str() == EXPORT_REPORT_PDF => {
                    taken = self.export_report_pdf(ctx);
                }
                // The Share menu is the window's: it lists what the selected node
                // and the Protocol hand over, anchored below the title band's
                // Share button.
                Request::Verb(verb) if verb.as_str() == crate::share_menu::SHARE => {
                    taken = self.open_share_menu(ctx);
                }
                // Early-access door commands open meridian.online's early-access
                // page in the default browser tagged with what the analyst asked
                // for. Brightfield sends nothing itself.
                Request::Verb(verb)
                    if crate::share_door::Want::from_verb(verb.as_str()).is_some() =>
                {
                    let want =
                        crate::share_door::Want::from_verb(verb.as_str()).expect("matched above");
                    match self.availability_of(verb.as_str()) {
                        Some(brightfield_keys::Availability::Missing(sentence)) => {
                            self.toasts.push(Toast::new(Severity::Info, sentence));
                            taken = false;
                        }
                        _ => {
                            ctx.open_url(egui::OpenUrl::new_tab(crate::share_door::door_url(want)));
                        }
                    }
                }
                // undo is the window's: the kept columns it takes back are the
                // chart document's, and the band and an open list that follow
                // the page are the window's. The graph has none, so there the
                // verb goes where every other graph verb goes.
                Request::Verb(verb) if verb.as_str() == crate::shelf::UNDO && !graph_on_canvas => {
                    if self.shelf_undo() {
                        ctx.request_repaint();
                    }
                }
                // A column put on a channel is the Outline's verb whatever the
                // canvas holds: the model records the column under the
                // Outline's cursor, and `outline_put` below keeps it on the
                // hero where the hero is drawn.
                Request::Verb(verb)
                    if crate::protocol::put_column_channel(verb.as_str()).is_some() =>
                {
                    self.protocol.doc.model.dispatch(verb.as_str(), None);
                }
                // Keep as filter acts on the held table's chart selection even
                // when chosen from the Edit menu while the graph is on the
                // canvas, so an enabled menu item still acts.
                Request::Verb(verb) if verb.as_str() == KEEP_SELECTION_AS_FILTER => {
                    self.keep_selection_as_filter(ctx);
                }
                Request::Verb(verb) if graph_on_canvas => {
                    let canvas_node = self.protocol.doc.canvas_holds.node().cloned();
                    let performed = self
                        .protocol
                        .doc
                        .model
                        .perform(verb.as_str(), canvas_node.as_ref());
                    taken = performed.is_some();
                    if performed == Some(true) {
                        ctx.request_repaint();
                    }
                }
                Request::Verb(verb) => {
                    taken = verb.as_str() == CLEAR_SELECTION
                        || self.nav_bindings.iter().any(|(_, v)| *v == verb.as_str());
                    if verb.as_str() == CLEAR_SELECTION {
                        self.charts.doc.clear_selection();
                        ctx.request_repaint();
                    } else if navigation_verb(&mut self.charts.doc, verb.as_str()) {
                        ctx.request_repaint();
                    }
                }
                Request::VerbByPointer(_) => unreachable!("unwrapped above"),
                Request::Open(id) => self.open_start(ctx, id),
                Request::Focus(key) => {
                    self.ws_mut().set_focus(key);
                }
                Request::Repaint => ctx.request_repaint(),
            }
            if let (true, Some(verb)) = (taken, asked) {
                self.verbs_applied.push(verb);
                if teach {
                    if let Some(dispatch) = dispatch {
                        self.teach_for_verb(ctx, verb, dispatch);
                    }
                }
            }
        }
        // The one place the two documents' idea of "which column" is
        // reconciled, and it is here because both borrows are over by this
        // point: an `Item` is handed its own document and no other, so the
        // Columns tab records a pick and this carries it. The mirror back is
        // unconditional — a tile click writes the chart document directly and
        // the rail's highlight has to follow it too.
        if let Some(column) = self.protocol.doc.model.take_column_pick() {
            self.charts.doc.select_column(&column);
            ctx.request_repaint();
        }
        // …and a column the Outline put on a channel, by its keys or the
        // palette.
        self.outline_put(graph_on_canvas);
        // …and the same shape for a view row: the rail reports the gesture, the
        // window decides what the canvas holds. It is applied unconditionally
        // rather than while a chart is on the canvas, because the next frame's
        // `reconcile_canvas_holds` is what refuses a view of a node the
        // documents no longer have — one rule for that, not two.
        let canvas_pick = self.protocol.doc.take_canvas_pick();
        let open_ask = self.protocol.doc.model.take_open_ask();
        if let Some(pick) = canvas_pick.or(open_ask) {
            let allow = match &pick {
                CanvasHolds::Report { .. } => {
                    if self.deselect_panel_tile_cleanly() {
                        self.graph_reached_from = None;
                        true
                    } else {
                        false
                    }
                }
                CanvasHolds::View { .. } if self.tiles.is_some() => {
                    if self.prepare_leave_panel_for_grid() {
                        self.graph_reached_from = None;
                        true
                    } else {
                        false
                    }
                }
                CanvasHolds::Dashboard { node, table } => {
                    self.tiles.is_none()
                        && (self.can_move()
                            || self.takes_run_tables()
                            || (self.protocol.doc.model.held_chart() == Some(node)
                                && self.protocol.doc.model.table() == Some(table)))
                }
                _ => true,
            };
            if allow {
                if !matches!(pick, CanvasHolds::Chart) {
                    self.drop_panel_tile_open();
                }
                self.canvas_holds = pick;
                ctx.request_repaint();
            }
        }
        // …and a step clicked in the spine (`List` step row or step-only
        // `Thin` mark): deselect any open panel tile cleanly and open the step
        // canvas.
        if let Some(step) = self.protocol.doc.take_step_pick() {
            if self.deselect_panel_tile_cleanly() {
                self.protocol.doc.model.select_step(step.clone());
                self.graph_reached_from = None;
                self.canvas_holds = CanvasHolds::Step { step };
                ctx.request_repaint();
            }
        }
        // …and what was asked of the Step section's account of what a step lost.
        self.take_loss_ask(ctx);
        self.take_reads_ask(ctx);
        // …and a Reads/Writes pill clicked in the Step Inspector: open Grid for
        // viewable tabular assets, select non-tabular assets or folded family
        // tiles, and skip assets absent from the collapsed graph.
        if let Some(node) = self.protocol.doc.take_asset_jump_ask() {
            if let Some(target) = self.protocol.doc.model.collapsed_target_for_asset(&node) {
                if self.deselect_panel_tile_cleanly() {
                    if self.protocol.doc.model.is_tabular_node(&target)
                        && self.protocol.doc.model.has_views()
                    {
                        self.graph_reached_from = None;
                        self.canvas_holds = CanvasHolds::View {
                            node: target.clone(),
                            view: NodeView::Grid,
                        };
                    }
                    self.protocol.doc.model.select_id(target);
                    ctx.request_repaint();
                }
            }
        }
        // …and a click on an open place, or on its close control: the rail
        // reports which, and the window moves the canvas.
        if let Some(ask) = self.protocol.doc.take_place_ask() {
            let dispatch = self.dispatch_context();
            let (current, len) = match self.model.as_ref() {
                Some(model) => (model.places.current(), model.places.places().len()),
                None => (self.places.current(), self.places.places().len()),
            };
            match ask {
                crate::protocol::PlaceAsk::Go(index) => {
                    self.go_to_place(ctx, index);
                    if let Some(verb) = place_move_verb(current, index, len) {
                        self.teach_for_verb(ctx, verb, dispatch);
                    }
                }
                crate::protocol::PlaceAsk::Close(index) => {
                    self.close_place(ctx, index);
                    if len > 1 && self.leaving.is_none() {
                        self.teach_for_verb(ctx, brightfield_keys::places::CLOSE_PLACE, dispatch);
                    }
                }
            }
            ctx.request_repaint();
        }
        // …and the graph chip, which is the same shape again: the rail reports
        // that it was clicked, and the window decides what that means.
        //
        // It is a toggle over one fact rather than two controls, because the
        // way to the graph and the way back are the same gesture on the same
        // chip. Off a view it records where the canvas was and takes the graph;
        // off the graph it puts back exactly what it recorded — which is what
        // makes a reader's trip to the map a round trip rather than a
        // one-way door onto the table's dashboard. The `Chart` arm is
        // unreachable through the UI — a bare chart has no Protocol behind it
        // and the rail draws no spine to click — and is spelled out rather than
        // swept into a catch-all.
        if self.protocol.doc.take_graph_pick() {
            match &self.canvas_holds {
                CanvasHolds::View { .. }
                | CanvasHolds::Dashboard { .. }
                | CanvasHolds::Draft { .. }
                | CanvasHolds::Report { .. }
                | CanvasHolds::Step { .. } => {
                    self.graph_reached_from = Some(self.canvas_holds.clone());
                    self.canvas_holds = CanvasHolds::Graph;
                }
                CanvasHolds::Chart if self.tiles.is_some() => {
                    self.drop_panel_tile_open();
                    self.graph_reached_from = Some(CanvasHolds::Chart);
                    self.canvas_holds = CanvasHolds::Graph;
                }
                CanvasHolds::Graph => {
                    if let Some(left) = self.graph_reached_from.take() {
                        self.canvas_holds = left;
                    } else if self.tiles.is_some() {
                        self.canvas_holds = CanvasHolds::Chart;
                    }
                }
                CanvasHolds::Chart => {}
            }
            ctx.request_repaint();
        }
        let shown = self.charts.doc.selected_column_name().map(str::to_owned);
        self.protocol
            .doc
            .model
            .set_selected_column(shown.as_deref());
        // …and a step `d d` or the palette asked to remove: the model reports which, and the
        // window decides whether it may go and keeps the draft on the chart document, which a
        // Protocol read again (after an agent's write, say) does not replace. The spine is told
        // what is removed each frame, so it strikes the rows through.
        if let Some(step) = self.protocol.doc.model.take_remove_ask() {
            self.ask_remove_step(&step);
            ctx.request_repaint();
        }
        // …and `A`, from the spine or the graph: the browser over the Protocol the window holds.
        if self.protocol.doc.model.take_browser_ask() {
            self.open_sources_browser(ctx);
        }
        // …and `o`: the organise sheet over the model's joins, unless a sheet or a text field
        // already holds the keys.
        if self.protocol.doc.model.take_organise_ask()
            && self.overlay.is_none()
            && !ctx.egui_wants_keyboard_input()
        {
            self.open_organise_joins(ctx);
        }
        self.protocol
            .doc
            .model
            .set_removing(self.charts.doc.removing_steps());
        // The Editor is told the SQL of the step in front, which it shows read-only.
        let sql = self.step_sql_in_front();
        let sql_changed = self.charts.doc.set_step_sql(sql);
        // …and whether there is a Protocol to save, which it offers beside its own save.
        let save = self.has_protocol_to_save().then(|| {
            matches!(
                self.availability_of(SAVE_PROTOCOL),
                Some(brightfield_keys::Availability::Available)
            )
        });
        if self.charts.doc.set_protocol_save(save) || sql_changed {
            ctx.request_repaint();
        }
    }

    /// **The SQL of the step whose grid the canvas holds**, as the step's name and its text, for
    /// the Editor: arc's model for the operation being made, as its last edit read; else arc's
    /// model for a step an operation made, kept or recorded, as the Protocol was laid out with
    /// it; else the model file of a recorded filter or sort; else, for a step of a hand-written
    /// Protocol, the file its `sql:` names. `None` when the canvas holds another view, the loaded
    /// table's grid, or the grid of a statement Brightfield made, which is read on its form.
    ///
    /// A filter's or a sort's file is read when the step comes to the front and kept until
    /// another step does or the Protocol is laid out again, so a frame reads no file.
    fn step_sql_in_front(&mut self) -> Option<(String, String)> {
        use crate::generated::StepEffect;
        if matches!(self.canvas_holds(), CanvasHolds::Step { .. }) {
            return None;
        }
        if let Some(making) = self.making_sql() {
            return Some(making);
        }
        let found = (|| {
            let CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } = self.canvas_holds()
            else {
                return None;
            };
            let model = &self.protocol.doc.model;
            let label = model.label_of(node)?.to_lowercase();
            let step = model.generated().and_then(|generated| {
                crate::generated::find_step_for_label(&generated.steps, &label, |s| {
                    model.is_typed(&s.name)
                })
                .map(|step| (step, &generated.dir))
            });
            // A step no generated step stands for, such as a hand-written one, keeps its
            // statement in the file its `sql:` names, read as a filter's is. A hand-written
            // Protocol's generated record lists only the steps arc recorded from a grid, so
            // its own steps land here. The one node left out is the table a data file
            // Brightfield made a Protocol of opened as: its load's grid shows no SQL.
            let Some((step, dir)) = step else {
                if model
                    .source()
                    .is_some_and(|s| !s.through_arc && s.name.to_lowercase() == label)
                {
                    return None;
                }
                let name = model.node_step(node)?.to_string();
                let dir = model
                    .manifest_dir()
                    .map(std::path::Path::to_path_buf)
                    .or_else(|| model.source().map(|s| s.dir.clone()))?;
                return Some(Err((name, dir)));
            };
            match &step.effect {
                // The model as arc wrote it is what the grid runs, kept or recorded, so the
                // Editor shows that text and no file is read.
                StepEffect::Generated(_) => Some(Ok((step.name.clone(), step.argument.clone()))),
                // A filter's or a sort's step keeps its clause alone, so its file is read.
                StepEffect::Operation(_) => Some(Err((step.name.clone(), dir.clone()))),
                StepEffect::Sql
                | StepEffect::Check { .. }
                | StepEffect::Operator { .. }
                | StepEffect::Command => None,
            }
        })();
        let (name, dir) = match found {
            Some(Ok(sql)) => {
                self.step_sql_read = None;
                return Some(sql);
            }
            Some(Err(read)) => read,
            None => {
                self.step_sql_read = None;
                return None;
            }
        };
        // Keyed by the folder as well as the step, so a step of the same name in another
        // Protocol is read again.
        if self
            .step_sql_read
            .as_ref()
            .map(|(step, folder, _)| (step, folder))
            != Some((&name, &dir))
        {
            let text = std::fs::read_to_string(dir.join("arcform.yaml"))
                .ok()
                .and_then(|text| brightfield_protocol::parse_manifest_str(&text).ok())
                .and_then(|manifest| {
                    let step = manifest.leaves().into_iter().find(|s| s.name == name)?;
                    std::fs::read_to_string(dir.join(step.sql.as_ref()?)).ok()
                });
            self.step_sql_read = Some((name.clone(), dir.clone(), text));
        }
        let (_, _, text) = self.step_sql_read.as_ref()?;
        text.clone().map(|text| (name, text))
    }

    /// **Remove the recorded step `step` from the spine as a draft, or put it back**: what `d d`
    /// and the palette's `remove-step` come to once the model has said which step.
    ///
    /// A step later steps read is refused, with a banner naming each of them, since taking it out
    /// would leave them reading a table nothing makes. A reader already removed does not count, so
    /// the analyst removes the readers first and then the step, and a Save applies the removals in
    /// the order they were made. For the same reason a removed step that reads one removed after it
    /// is not put back until that one is. The step stays in `arcform.yaml` until a Save takes it
    /// out ([`Self::record_pending`]).
    ///
    /// A step kept and not yet saved is in no file, so it is taken back at once and is no draft
    /// of a removal: it leaves the spine, and a step kept after it that reads its table refuses
    /// that, named in the banner (`remove_step_takes_a_kept_draft_back`).
    fn ask_remove_step(&mut self, step: &str) {
        if self.protocol.doc.model.source().is_none() && self.editable_protocol_dir().is_none() {
            return;
        }
        let banner = NotificationId::new("remove-step");
        if self.protocol.doc.model.is_typed(step) {
            match self.charts.doc.discard_kept(step) {
                Ok(()) => {
                    self.notifications.dismiss(banner);
                    self.typed_in_grid = None;
                    self.lay_out_typed_steps();
                }
                Err(readers) => {
                    self.notifications.raise(
                        Notification::new(banner, Severity::Warning, REMOVE_STEP_REFUSED)
                            .body(readers_sentence(step, &readers)),
                    );
                }
            }
            return;
        }
        let model = &self.protocol.doc.model;
        if self.charts.doc.is_removing(step) {
            let remaining: Vec<String> = self
                .charts
                .doc
                .removing_steps()
                .into_iter()
                .filter(|other| other.as_str() != step)
                .collect();
            let remaining_set = model.expanded_removing(&remaining);
            let step_scope = model.removal_scope_of(step, &remaining_set);
            let read: Vec<String> = remaining
                .iter()
                .filter(|other| {
                    let without_other: Vec<String> =
                        remaining.iter().filter(|s| *s != *other).cloned().collect();
                    let already = model.expanded_removing(&without_other);
                    let other_scope = model.removal_scope_of(other, &already);
                    model
                        .readers_of_set(&other_scope)
                        .iter()
                        .any(|r| step_scope.contains(r))
                })
                .cloned()
                .collect();
            if read.is_empty() {
                self.notifications.dismiss(banner);
                self.charts.doc.toggle_removal(step);
            } else {
                self.notifications.raise(
                    Notification::new(banner, Severity::Warning, PUT_BACK_REFUSED)
                        .body(put_back_sentence(step, &read)),
                );
            }
            return;
        }
        let removing: Vec<String> = self.charts.doc.removing_steps();
        let already_removing = model.expanded_removing(&removing);
        let scope = model.removal_scope_of(step, &already_removing);
        let readers: Vec<String> = model
            .readers_of_set(&scope)
            .into_iter()
            .filter(|r| !already_removing.contains(r))
            .collect();
        if readers.is_empty() {
            self.notifications.dismiss(banner);
            self.charts.doc.toggle_removal(step);
        } else {
            self.notifications.raise(
                Notification::new(banner, Severity::Warning, REMOVE_STEP_REFUSED)
                    .body(readers_sentence(step, &readers)),
            );
        }
    }

    /// Whether the window currently holds at least one uncommitted exploratory
    /// move (filter, sort, kept summary/step, chart tweak, or picked draft)
    /// that [`Self::step_back`] can peel off without modifying the saved
    /// Protocol.
    pub(super) fn can_step_back(&self) -> bool {
        !self.front_door_is_live()
            && (self.charts.doc.top_exploratory_move().is_some()
                || self.charts.doc.has_shelf_keep_in_flight())
    }

    /// **Step back**: peel off the most recent uncommitted exploratory move
    /// (popping the top dashed pending draft mark on the thin spine for
    /// filters, sorts, summaries/kept steps, or chart tweaks) without
    /// modifying the saved Protocol.
    pub fn step_back(&mut self, ctx: &egui::Context) -> bool {
        if self.front_door_is_live() {
            return false;
        }
        self.charts.doc.settle_shelf_keep();
        let Some(mv) = self.charts.doc.pop_exploratory_move() else {
            return false;
        };
        match mv {
            crate::app::ExploratoryMove::GridFilter { previous, summary } => {
                self.charts.doc.restore_grid_filter(previous);
                self.toasts.push(Toast::new(
                    Severity::Info,
                    format!("Stepped back: {summary}"),
                ));
                ctx.request_repaint();
                true
            }
            crate::app::ExploratoryMove::GridSort { previous, summary } => {
                self.charts.doc.restore_grid_order(previous);
                self.toasts.push(Toast::new(
                    Severity::Info,
                    format!("Stepped back: {summary}"),
                ));
                ctx.request_repaint();
                true
            }
            crate::app::ExploratoryMove::KeptStep { name, summary } => {
                let banner = NotificationId::new("remove-step");
                match self.charts.doc.discard_kept(&name) {
                    Ok(()) => {
                        self.notifications.dismiss(banner);
                        self.typed_in_grid = None;
                        let viewing_discarded = match &self.canvas_holds {
                            super::CanvasHolds::View { node, .. } => self
                                .protocol
                                .doc
                                .model
                                .node_step(node)
                                .is_some_and(|s| s == name),
                            _ => false,
                        };
                        self.lay_out_typed_steps();
                        if viewing_discarded {
                            if let Some(table) = self.protocol.doc.model.table().cloned() {
                                self.canvas_holds = super::CanvasHolds::View {
                                    node: table,
                                    view: crate::protocol::NodeView::Grid,
                                };
                                self.settled_canvas = self.canvas_holds.clone();
                            }
                        }
                        self.toasts.push(Toast::new(
                            Severity::Info,
                            format!("Stepped back: {summary}"),
                        ));
                        ctx.request_repaint();
                        true
                    }
                    Err(readers) => {
                        self.charts.doc.push_exploratory_move(
                            crate::app::ExploratoryMove::KeptStep {
                                name: name.clone(),
                                summary,
                            },
                        );
                        self.notifications.raise(
                            Notification::new(banner, Severity::Warning, REMOVE_STEP_REFUSED)
                                .body(readers_sentence(&name, &readers)),
                        );
                        ctx.request_repaint();
                        false
                    }
                }
            }
            crate::app::ExploratoryMove::ChartTweak { summary } => {
                if let Some(words) = self.charts.doc.undo_shelf_edit_from_step_back() {
                    self.rebind_shelf();
                    if self.stepped_back_to_the_start() {
                        return self.step_back(ctx);
                    }
                    self.toasts
                        .push(Toast::new(Severity::Info, format!("Stepped back: {words}")));
                    ctx.request_repaint();
                    true
                } else {
                    self.charts
                        .doc
                        .push_exploratory_move(crate::app::ExploratoryMove::ChartTweak { summary });
                    ctx.request_repaint();
                    false
                }
            }
            crate::app::ExploratoryMove::ChartWithStep {
                step_name,
                summary,
                parent_table,
            } => {
                if let Some(words) = self.charts.doc.undo_shelf_edit_from_step_back() {
                    self.rebind_shelf();
                    if self.stepped_back_to_the_start() {
                        return self.step_back(ctx);
                    }
                    self.toasts
                        .push(Toast::new(Severity::Info, format!("Stepped back: {words}")));
                    ctx.request_repaint();
                    true
                } else {
                    self.charts.doc.push_exploratory_move(
                        crate::app::ExploratoryMove::ChartWithStep {
                            step_name,
                            summary,
                            parent_table,
                        },
                    );
                    ctx.request_repaint();
                    false
                }
            }
            crate::app::ExploratoryMove::PlotEdit { summary } => {
                if let Some(words) = self.charts.doc.undo_plot_edit_from_step_back() {
                    self.rebind_shelf();
                    self.toasts
                        .push(Toast::new(Severity::Info, format!("Stepped back: {words}")));
                    ctx.request_repaint();
                    true
                } else {
                    self.charts
                        .doc
                        .push_exploratory_move(crate::app::ExploratoryMove::PlotEdit { summary });
                    ctx.request_repaint();
                    false
                }
            }
            crate::app::ExploratoryMove::DraftPicked { summary } => {
                if self.charts.draft.is_some() {
                    self.drop_the_draft();
                    self.restore_settled_canvas();
                    // A notice up now is about the new chart, not the edits of
                    // the chart put back in its place.
                    self.take_down_unsaved_notices();
                    self.toasts.push(Toast::new(
                        Severity::Info,
                        format!("Stepped back: {summary}"),
                    ));
                    ctx.request_repaint();
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Perform `step-back` if the registry's `step-back` keystroke (`⌥⌘Z`) is
    /// down this frame. Gated like `new_chart_key`; refuses with its sentence
    /// when no pending exploratory move exists.
    pub(super) fn step_back_key(&mut self, ctx: &egui::Context) {
        use brightfield_keys::activity::STEP_BACK;
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self
            .step_back_binding
            .is_some_and(|t| super::consume_token(ctx, t))
            && !self.refuse_key(ctx, STEP_BACK)
        {
            self.answered(STEP_BACK);
            self.step_back(ctx);
        }
    }
}
