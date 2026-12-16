//! One frame of the window: `draw`, with the tab strip set before it renders and read back
//! after, and the panes it laid out swept.

use std::collections::BTreeSet;
use std::path::PathBuf;

use brightfield_workbench::arrangement::RegionId;
use brightfield_workbench::workspace::{tabs_holding, tile_of};
use brightfield_workbench::{arrangement, chrome, PaneKey, Request, Subject, Verb};
use egui::containers::{CentralPanel, Panel};
use egui_tiles::{Container, Tile};
use meridian_design::semantic;
use meridian_egui::{Notification, NotificationId, Severity};

use crate::app::{CHART, CONTROLS};
use crate::column_header::GridDensity;
use crate::data_grid::DATA;
use crate::editor::EDITOR;
use crate::panel_tiles::TilesAction;
use crate::protocol::{
    NodeView, CANVAS as PROTOCOL_CANVAS, INSPECTOR as PROTOCOL_INSPECTOR, LOG, OUTLINE, QUALITY,
    STEPS,
};

use super::canvas_panes::{
    advance_pane_scroll, canvas_head, drag_canvas_split, draw_canvas_chart_pane,
    draw_canvas_pane_group, draw_canvas_standalone_split, draw_chart_pane, draw_empty_canvas,
    draw_protocol_pane, empty_canvas_words, pane_header_of, with_canvas_banner, CanvasGroup,
    CanvasHeader, PaneChromeContext, PaneContext,
};
use super::columns_pane::{
    build_charts_placements, columns_pane_profiles, draw_charts_columns_pane,
    draw_list_columns_pane, draw_preview_columns_pane, draw_transposed_pane_group,
    list_rehomed_and_placements, transposed_row_count, wide_hero_placements_for, ColumnsPlace,
    PreparedList, PreviewColumnsInput, TransposedRows,
};
use super::grid_pane::{
    draw_grid_header_switches, draw_quarantine_header_control, draw_sample_band, draw_unheld_pane,
    grid_pane_body, grid_trailing_reserve, grid_trailing_room, quarantine_header_width,
    QuarantineBadgeDrawn, QuarantineHeaderControl, UnheldGrid, UnheldNode,
};
use super::{
    band_extent, canvas_occupants, canvas_pane_rects, display_name, door_empty_navigator,
    draw_canvas_grid_pane, draw_inspector_sections, draw_model_navigator_rail, draw_model_pane,
    explorer_rail, is_keyboard_event, navigator_panel, node_move, pane_labels, panel_id,
    preview_run, rail_collapse, rail_collapsed, rail_default, rail_min, region_panes,
    request_paths, ribbon_row_ui, AfterOpen, CanvasHolds, CanvasPane, CanvasPanes, GridChoices,
    GridContent, GridPaneFrame, GridViewState, InlineRestrictedResult, InspectorDocs, Leaving,
    MeridianApp, Move, Overlay, ProtocolOpenTelemetry, RibbonRowDrawn, RightRailTab, TitleActivity,
    TopBar, EXPORT_REPORT_PDF, HERO_PLOT, NAVIGATOR_DOOR_NAME, PREFERENCES_BANNER, RUN_PROTOCOL,
    TOGGLE_CONSOLE,
};

/// What one frame's region controls were asked for: the canvas toggle and the
/// two rails' selector strips, answered after their closures have returned.
#[derive(Default)]
struct RegionPicks {
    /// The projection the canvas toggle was clicked to.
    projection: Option<usize>,
    /// The pane the ledger rail's strip was clicked to.
    ledger: Option<usize>,
    /// The pane the inspector rail's strip was clicked to.
    inspector: Option<usize>,
    /// The rails whose collapse control was clicked this frame.
    collapse: Vec<RegionId>,
}

impl MeridianApp {
    /// Draw one frame into the root `ui` (egui 0.35's Ui-rooted model — the same
    /// `ui` eframe hands `App::ui` and `Context::run_ui` yields). Idempotent and
    /// tier-agnostic.
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.keys_answered.clear();
        self.verbs_applied.clear();
        self.open_queue.wake_with(&ctx);
        // Files dropped on the front door open as the picker's choice does, the files of one drop
        // together as one Protocol. Dropped on an open Protocol, they are added to it as sources,
        // or the Protocol among them opens (`Self::take_drop_on_protocol`).
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        // What a drop hands over the system grants, and in the managed edition it is kept.
        crate::ask_grant::keep(&dropped);
        if self.front_door_is_live() {
            if let Some(request) = crate::open_queue::OpenRequest::of_paths(dropped) {
                self.open_queue
                    .push_with_how(request, crate::telemetry::events::OpenHow::Drop);
            }
        } else if !dropped.is_empty() {
            self.take_drop_on_protocol(&ctx, dropped);
        }
        // A saved Protocol a worker finished opening since the last frame, before anything is laid
        // out, so the frame draws the document and not one more frame of what it replaces; and
        // before the queue is taken, so what was asked for behind it opens over it.
        self.poll_opening(&ctx);
        // A shelf page a worker finished loading since the last frame, drawn on this one. The
        // switch is put on the document each frame, since a document opened since is a new one.
        self.charts
            .doc
            .set_shelf_pages_on_a_worker(self.shelf_pages_on_a_worker);
        self.charts.doc.poll_shelf_load();
        // A keep that landed since the last frame, here or settled by a Save, a restack or a
        // preview asked for over it, changed the channels the page binds, and the band and a list
        // opened while it loaded read the page before it. A preview's page landing rebinds
        // nothing, since the list's cursor asked for it.
        if self.charts.doc.take_shelf_keep_landed() {
            self.rebind_shelf_after_keep();
        }
        if self.charts.doc.shelf_page_loading() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        if let Some(square) = self.charts.four_square.as_mut() {
            square.poll();
        }
        if self.four_square_pending() {
            // `begin` is idempotent and keeps the original timestamp, so
            // calling it each pending frame keeps the activity live even if
            // another EngineQuery finishes mid-batch.
            self.charts
                .doc
                .activity
                .begin(brightfield_workbench::activity::Activity::EngineQuery);
            self.charts.four_square_activity_live = true;
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else if self.charts.four_square_activity_live {
            self.charts.four_square_activity_live = false;
            if !self.charts.doc.shelf_page_loading() {
                self.charts
                    .doc
                    .activity
                    .end(brightfield_workbench::activity::Activity::EngineQuery);
            }
        }
        // An open that waited for the frame before this one to draw what it is fetching: that
        // frame has been presented, so the open runs now.
        if let Some((paths, how)) = self.pending_open.take() {
            self.telemetry_open_how = how;
            self.open_paths_now(&ctx, &paths);
        }
        // The Protocol the last launch ended on, held aside until the app has finished launching,
        // by which the files the system launched it with are on the queue. A request that arrives
        // before then is the analyst's, and the restore is dropped for it.
        if self.restore.is_some() {
            if !self.open_queue.is_empty() {
                self.restore = None;
            } else if self.open_queue.has_launched() {
                if let Some(dir) = self.restore.take() {
                    self.reopen_at_launch(&ctx, &dir);
                }
            }
        }
        // Whatever was asked to open since the last frame, from whichever way in, before anything
        // is laid out, so the frame draws what the open left. A request that has to wait a frame
        // stops the taking, and the rest wait in the queue behind it. Over a draft each one asks
        // the close question; one asked for while the question is up is held behind it, so the
        // way out the question was asked for stands.
        // The opens held while the close question was up are taken once the question has gone,
        // one Which Protocol sheet at a time. A window whose answer closed it, or that waits for
        // a run before it closes, opens none of them, and one banner names them all.
        if self.closing || self.close_after_runs {
            let held: Vec<PathBuf> = std::mem::take(&mut self.held_for_question)
                .into_iter()
                .flat_map(|(request, _)| request_paths(&request))
                .collect();
            if !held.is_empty() {
                let why = if self.closing {
                    "The window is closing. Open it again after."
                } else {
                    "The window is closing once the run finishes. Open it again after."
                };
                self.say_not_opened(&crate::open_queue::OpenRequest::Paths(held), why);
            }
        } else if !matches!(
            self.overlay,
            Some(Overlay::CloseQuestion(_) | Overlay::WhichProtocol(_))
        ) && self.grant_ask.is_none()
            && self.protocols_folder_ask.is_none()
            && self.opening.is_none()
            && !self.held_for_question.is_empty()
        {
            let (request, how) = self.held_for_question.remove(0);
            match (request, how) {
                (request, Some(how)) => self.take_or_ask_how(&ctx, request, how),
                // An internal open replayed over unsaved work left by the answer (Keep editing,
                // a Save that failed) asks as any open does, rather than replacing the work.
                (request @ crate::open_queue::OpenRequest::Path(_), None)
                    if self.carries_unsaved_mark() =>
                {
                    self.take_or_ask_how(&ctx, request, crate::telemetry::events::OpenHow::Finder);
                }
                (crate::open_queue::OpenRequest::Path(path), None) => {
                    self.open_protocol_path_then(
                        &ctx,
                        &path.to_string_lossy(),
                        ProtocolOpenTelemetry::Internal,
                        Some(AfterOpen::Nothing),
                    );
                }
                (request, None) => {
                    self.take_or_ask_how(&ctx, request, crate::telemetry::events::OpenHow::Finder);
                }
            }
        }
        // The Which Protocol sheet holds the queue as a pending open does: a request pushed
        // while it is up waits for its answer, rather than opening under it. So does an open
        // waiting on a grant ask or on the Protocols-folder ask, so the requests behind it are
        // taken in order once it is answered
        // (`two_opens_waiting_on_grants_are_asked_for_and_opened_in_order`).
        // A Protocol opening on a worker holds the queue too, so what is asked for behind it opens
        // over the document it brings and not under it.
        while self.pending_open.is_none()
            && self.opening.is_none()
            && self.grant_ask.is_none()
            && self.protocols_folder_ask.is_none()
            && !matches!(self.overlay, Some(Overlay::WhichProtocol(_)))
        {
            let Some((request, how)) = self.open_queue.pop_with_how() else {
                break;
            };
            self.take_or_ask_how(&ctx, request, how);
        }
        self.poll_download(&ctx);
        // The Mac's quit, from the app menu or the Dock, which reaches the window on the same
        // queue as its opens.
        if self.open_queue.take_quit() {
            self.leave(&ctx, Leaving::Quit);
        }
        // A Preferences file that is there but will not read sends new Protocols to the default
        // folder, which is not the one the analyst chose, so the first frame says so.
        if !std::mem::replace(&mut self.preferences_checked, true) {
            if let Some(said) = crate::protocols_dir::setting_problem() {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(PREFERENCES_BANNER),
                        Severity::Warning,
                        "The Protocols folder setting could not be read",
                    )
                    .body(said),
                );
            }
        }
        // The app menu's Preferences…, which takes Cmd+, before the window sees it.
        if self.open_queue.take_preferences() {
            self.open_preferences();
        }
        // The app menu's Downloaded Assets…, below Preferences….
        if self.open_queue.take_downloaded_assets() {
            self.open_downloaded_assets(&ctx);
        }
        // The app menu's Credentials…, below Downloaded Assets….
        if self.open_queue.take_credentials() {
            self.open_credentials(&ctx);
        }
        self.raise_default_app_question();
        self.poll_default_app();
        // Before anything is laid out: a fetch that finished since the last
        // frame replaces the documents, and a frame that drew the door first
        // and adopted the document after would draw one frame of a door for a
        // window that is no longer on it.
        self.poll_fetch(&ctx);
        // A run that finished since the last frame, for the same reason: it
        // reloads the Protocol document, and a frame should draw the state the
        // run left rather than one frame of the state before it.
        self.poll_run(&ctx);
        // A run held back for its packs, and the open's check of them, for the same reason: a
        // run they let go starts on this frame.
        self.poll_asset_runs(&ctx);
        self.poll_downloaded_assets(&ctx);
        self.check_assets_on_open(&ctx);
        // The secrets the Protocol it holds needs and nothing supplies, read in-process for the
        // canvas banner, and any held run waiting on its secrets check or sheet.
        self.check_secrets_on_open();
        self.poll_secret_runs(&ctx);
        // A preview of a node no run reached, for the same reason.
        self.poll_node_preview(&ctx);
        // A close that waited for those runs, now they have landed.
        self.take_back_once_runs_land(&ctx);
        self.close_when_runs_land(&ctx);
        // A Protocol's panel tiles, when its newest run is not the one they
        // were drawn from: for the reason a finished run lands here.
        self.poll_panel_tiles(&ctx);
        // The bound Report preview canvas, polling background renders and disk changes.
        self.poll_report_preview(&ctx);
        // Any background bound-report PDF export or confirmation compile in flight.
        self.poll_report_export(&ctx);
        // A count of a kept statement's rows that arrived since the last
        // frame, for the spine row that says it.
        self.poll_typed_counts();
        // A view the foot band left with nothing unrecorded since the last
        // frame: the window takes on the Protocol the folder holds now.
        if self.charts.doc.take_pending_settled() {
            self.adopt_saved_protocol();
        }
        // A close request that arrived with this frame, read ahead of the
        // draw: it is the operating system's, or the window's own close
        // coming back, and `Self::closing` tells them apart.
        self.observe_close_request(&ctx);
        // The mark, once per window: both the controls that draw it are below
        // this line and either can be the first to run, so neither owns the
        // load.
        if self.mark.is_none() {
            self.mark = crate::brand::load(&ctx);
        }
        self.sync_theme(ui);
        let mode = self.mode;

        // The OS window's title, whenever it differs from the last one sent.
        // The top bar reads `title` each frame, but the OS title is pushed, and
        // what it names moves mid-frame: a tile's switch thrown after the
        // openers have run, a panel opened from its tile, or a folder opened as
        // a model, which no opener re-titles. Comparing the whole title rather
        // than each cause keeps the OS title from going stale on one nobody
        // listed, as it did when a folder's model left the previous
        // Protocol's table named in the title bar.
        self.retitle_if_changed(&ctx);

        // **The grid's density is a fact about this frame's layout, so it is
        // cleared at the head of each frame.** The canvas branches below each
        // say which density they mean, and the two that draw no grid say
        // `None`;
        // this is the third guard, for a frame where the canvas draws nothing
        // at all and the grid pane is placed somewhere else. Without it the
        // pane would draw whatever band the last canvas frame asked for.
        self.charts.doc.grid_density = None;
        self.report_view.begin_frame();
        // **The hero's axes are targets on a frame that draws the band, so the
        // flag is cleared here, for every canvas branch.** The band is carved
        // by the two pane-group layouts. A frame that draws one picture, a
        // node's grid, the graph or the door does not reach `carve_shelf_band`,
        // and a flag left standing from a banded frame would have the axes of
        // a bandless picture take a press the canvas should hear.
        self.charts.doc.axis_targets_live = false;
        self.charts.doc.colour_list_open = false;
        self.charts.doc.axis_list_open = None;
        self.charts.doc.shelf_holds_keys = false;
        self.charts.doc.shelf_list_state = None;
        self.charts.doc.axis_row_values = Default::default();
        self.charts.doc.axis_chrome = Default::default();

        // The document's file watcher: poll on its own cadence, keep frames
        // coming while anything is watched (a poll nobody runs watches
        // nothing), and repaint immediately on news so the notice lands next
        // frame rather than at the next keystroke.
        if self.charts.doc.watch.has_watches() {
            if self.charts.doc.watch.poll() {
                ctx.request_repaint();
            }
            ctx.request_repaint_after(crate::watch::WATCH_POLL);
            self.reread_the_saved_chart(&ctx);
        }

        // Which document the canvas draws — content decides it, and content
        // alone. A chart on the canvas whenever there is a chart; the graph
        // only where there is no chart for the canvas to hold. See
        // `graph_takes_the_canvas` for why the tie goes that way.
        //
        // Derived rather than latched, and that is what closes a dead end.
        // The window used to carry a recorded active view that a boot or an
        // open could set, which made the canvas a function of the order the
        // two documents were opened in: open a chart start and then a protocol
        // start and the canvas went to the graph and stayed there. There is no
        // control that moves the canvas between the two — the graph at canvas
        // size is a different arrangement, reached by a toggle a build
        // supporting it would declare, and inventing one here would be the
        // peer switcher again under a new name — so a state reached by history
        // was a state with no way out of it. Every exit was Home, which
        // empties both documents.
        //
        // `a_protocol_opened_over_a_chart_leaves_the_chart_on_the_canvas` is
        // the pin. It reaches this state through two direct `open_start`
        // calls, not through the UI — `Boot::open` takes exactly one spec,
        // and no shipped control opens a second document into a window that
        // already holds one.
        // The latch, before anything reads it: the panes are handed a copy and
        // the canvas branches on it, so it has to be right for this frame's
        // documents rather than for the previous frame's.
        //
        // `graph_on_canvas` is read AFTER it and not before, which it used to
        // be. It is the latch now rather than a second derivation over the
        // documents — see `MeridianApp::graph_on_canvas` — so reading it first
        // would answer for the frame before this one, and on the frame a click
        // on the graph chip lands that is the frame that drew the other thing.
        // A node the canvas was put on that the window does not hold moves the
        // window to it, before the latch is reconciled against the documents.
        // A draft is left, or kept, before the canvas moves anywhere.
        self.follow_the_draft(&ctx);
        self.follow_the_canvas(&ctx);
        self.reconcile_canvas_holds();
        self.settle_pending_foot_ask(&ctx);
        self.protocol.doc.canvas_holds = self.canvas_holds.clone();
        self.protocol.doc.returns_to = self.graph_reached_from.clone();
        // The Outline lists the columns of a step's preview while the grid
        // shows one over a table the window does not hold.
        let previewed = self.previewed_step_columns();
        self.protocol.doc.model.set_previewed_columns(previewed);
        // Sync the hero's out-of-range row counts into an open settings list so
        // a brush, zoom, or reset on the canvas updates the range row's counts
        // in lockstep with the axis.
        if self.charts.doc.shelf_preview().is_none() {
            let past = self
                .charts
                .doc
                .composed
                .plots
                .get(HERO_PLOT)
                .map(|p| p.rows_past)
                .unwrap_or_default();
            self.protocol.doc.model.set_column_list_rows_past(past);
        }
        // …and the open places, from the latch just reconciled: the place the
        // canvas shows is added once and made current.
        self.sync_places();
        self.protocol.doc.places = self.place_tabs();
        self.protocol.doc.places_drawn.clear();
        let graph_on_canvas = self.graph_on_canvas();
        let canvas_holds = self.canvas_holds.clone();
        // …and the rail's record of what it drew, cleared here so the pane can
        // refill it. A frame that draws the front door, or a rail whose pane
        // draws its empty state, does not reach `OutlinePane::ui` — and a row
        // list left standing from the last frame would answer a test about a
        // rail that is not there, which is the defect `canvas_panes` is cleared
        // per frame for.
        self.protocol.doc.spine_drawn.clear();
        self.protocol.doc.spine_curves.clear();
        self.protocol.doc.spine_body = None;
        self.protocol.doc.shelf_list_viewport = None;
        self.protocol.doc.shelf_list_needs_card = false;
        self.charts.shelf.opened_this_frame = false;
        self.protocol.doc.thin_marks.clear();
        self.protocol.doc.rail_graph_nodes.clear();
        self.protocol.doc.rail_graph_rect = None;
        self.protocol.doc.graph_pending_strip = None;
        self.protocol.doc.spine_width = self.spine_width;
        self.protocol.doc.pending_step = self.pending_spine_step();
        // …and the canvas's record of the chips it drew, for the same reason.
        self.protocol.doc.canvas_chips.clear();
        // …and the Outline's column verbs, which a frame that draws its list,
        // or no Outline, does not draw.
        self.protocol.doc.outline_chips.clear();
        // …and the chart pane's record of its controls and the grid pane's two
        // switches, which a frame with the graph or the front door on the
        // canvas does not draw.
        self.charts.doc.begin_controls_frame();
        // …and the canvas's pane header, which a frame with the front door,
        // the graph or the tiles on the canvas does not draw.
        self.pane_header = None;
        self.crumb_link_rect = None;
        self.quarantine_badge = None;

        // The plot under the pointer, recorded before any key handler can open
        // an overlay over it: what a picture verb is about.
        //
        // The menus the mark opens stand over the window as an overlay does:
        // while they are open the plot recorded stays the one under the
        // pointer before they opened, and the frame's keys are theirs, held
        // back from the window's handlers until the title band draws them.
        let menus_open = !self.mark_menu_drawn.is_empty();
        if self.overlay.is_none() && !menus_open {
            // A pointer on a row dropped from a collapsed ribbon is on the row, not on a plot
            // under it, so a picture command chosen there addresses the plot the open row would.
            self.hovered_plot = ctx
                .pointer_hover_pos()
                .filter(|at| !self.ribbon_dropdown_rect.is_some_and(|r| r.contains(*at)))
                .and_then(|at| self.plot_under(at));
        }
        let mut menu_keys = Vec::new();
        if menus_open {
            ctx.input_mut(|i| {
                let (keys, rest) = std::mem::take(&mut i.events)
                    .into_iter()
                    .partition(is_keyboard_event);
                menu_keys = keys;
                i.events = rest;
            });
        }
        // A row dropped from a collapsed ribbon stands over the window as a menu does, so Esc
        // is its way out before it is any handler's beneath it: going back from a panel,
        // dropping an operation or letting go of a selection.
        if self.ribbon.dropdown
            && self.overlay.is_none()
            && !menus_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.ribbon.close_dropdown();
            ctx.request_repaint();
        }
        // The spine's pick, ahead of every other handler: while the spine picks a table for
        // an operation, its five keys are the pick's.
        self.spine_pick_keys(&ctx);
        // The grid's foot row's Enter and Esc, ahead of every other handler:
        // while one of its fields is edited, the two keys are the field's.
        // …after an operation being made, whose Enter keeps it and whose Esc drops it.
        self.operation_keys(&ctx);
        self.grid_foot_keys(&ctx);
        // The shelf's keys, ahead of every other bare key: while the band or
        // its list holds them, they are not the frame verbs' or an overlay
        // opener's.
        self.shelf_keys(&ctx, graph_on_canvas);
        self.take_pane_keys_answered();
        // The four-square's arrows and Enter, after the shelf's: while the band
        // holds the keys they are its own.
        self.four_square_keys(&ctx);
        // The Outline's `z` and a channel, on the shelf's side of every other
        // bare key: `x` and `c` after a `z` are the chord's, not the axis
        // lock's or the colour scheme's.
        self.outline_keys(&ctx, graph_on_canvas);
        self.take_pane_keys_answered();
        // The overlay-opening keys, before the grammar feed so the frame that
        // opens an overlay is already under it.
        self.overlay_open_keys(&ctx, graph_on_canvas);
        // Return-home, on the same gate: no overlay may own the keyboard, and
        // it is deliberately not an overlay-opener (so the registry cross-ref
        // that pins those three stays pinned).
        self.home_key(&ctx);
        // Cmd+O, from anywhere no overlay owns the keyboard.
        self.open_key(&ctx);
        // The navigator rail's round-trip focus toggle, on the same gate.
        // ⌘⌥B before ⌘B: egui matches a key with an extra ⌥ held as the key
        // without it, so the spine's ⌘B read first would take ⌘⌥B.
        self.inspector_key(&ctx);
        self.navigator_key(&ctx);
        self.stored_values_key(&ctx);
        // The run, on the same gate: a window verb, wherever focus is.
        self.run_key(&ctx);
        self.share_key(&ctx);
        // The ribbon's tabs and collapse, on the same gate.
        self.ribbon_keys(&ctx);
        // Their key tips, while ⌥ alone is held, on the same gate and off while an operation's
        // field in place or the shelf's column list takes the typing, or the mark's menus hold
        // the keys.
        self.key_tips = self.overlay.is_none()
            && !menus_open
            && !self.field_in_place_takes_typing()
            && !self.shelf_takes_typing()
            && crate::ribbon::key_tips_shown(&ctx);
        // The node's activities, on the same gate.
        self.activity_keys(&ctx);
        self.new_chart_key(&ctx);
        self.rename_chart_key(&ctx);
        // The canvas's split, on the same gate.
        self.split_key(&ctx);
        // The console, on the same gate.
        self.console_key(&ctx);
        // The open places' keys, on the same gate.
        self.place_keys(&ctx);
        // The picture verbs, on the same gate, where a chart holds the canvas.
        self.picture_keys(&ctx, graph_on_canvas);
        // The model pane's view keys, on the same gate, while it is open.
        self.model_keys(&ctx);
        // Keep a brushed selection as the grid's `where` filter, ahead of the
        // grid's cursor keys so Shift+W never falls through to bare `w`.
        self.keep_selection_as_filter_key(&ctx, graph_on_canvas);
        // The grid's cursor keys, ahead of the frame verbs: with the grid
        // focused its keys are the cursor's, and the frame verbs stand down.
        self.grid_cursor_keys(&ctx, graph_on_canvas);
        // An operation's frame: its reads taken, the grid handed the page, a direct action kept.
        self.operation_frame(&ctx);
        // The Versions panel's keys, on the same terms: with the panel focused
        // its keys are the cursor's, the step back's and the way back to now.
        self.versions_keys(&ctx, graph_on_canvas);
        // Esc lets go of a held selection, ahead of the way back to the tiles.
        self.clear_selection_key(&ctx, graph_on_canvas);
        // Esc back to every panel tile, from a panel opened from one.
        self.tile_back_key(&ctx);
        // The frame verbs, on the same gate and only where the chart holds the
        // canvas: they are bare keys, so an overlay or a text field must own
        // the keyboard first.
        self.navigation_keys(&ctx, graph_on_canvas);
        // Undo, on the same gate: a bare key the shelf has already taken while
        // the band or its list holds the keys.
        self.undo_key(&ctx, graph_on_canvas);

        // Whether this frame is the front door. Decided once, **after**
        // `home_key`, because three branches below have to agree which frame
        // this is — the grammar feed, the hint bar and the central panel — and
        // a cmd-shift-h this frame just emptied the documents: latched before
        // it, they would draw the dock over a door-that-should-be for one
        // frame. The door replaces the *dock* and nothing else — the top bar,
        // the overlays and the notification layers stay exactly where they are,
        // so the door is a state of the window's content plane rather than a
        // mode of the window.
        let door = self.front_door_is_live();
        // Shown again after being hidden: the tree and the rows' run states are read afresh, so
        // what was arranged in the Finder and what ran meanwhile is what the door draws.
        if door && !self.door_was_live {
            self.forget_door_listing();
            self.telemetry.refresh_cache();
        }
        self.door_was_live = door;
        // A Protocol open while its folder is deleted or moved in the Finder says so.
        if !door {
            self.say_if_the_folder_is_gone(&ctx);
        }
        // A door row's name field belongs to the door: once the door is gone, so is the field, so
        // a row drawn again later is not drawn mid-rename.
        if !door {
            self.door_rename = None;
            self.door_rename_id = None;
            self.door_hovered = None;
        }

        // The protocol grammar is bare-key — `h j k l y t Enter Esc ⌫ shift-S`
        // with no modifier to disambiguate it — so it is fed only while the
        // graph is the thing on the canvas. Gating on that rather than on the
        // focused pane's `Subject::key_context` is deliberate: the grammar
        // drives the *document's* model, not one pane's, and the panes
        // reading that document declare the same context anyway. A per-pane
        // gate would be a second answer to a question the canvas already
        // answers.
        //
        // And it is fed only while no overlay is open — the
        // no-bare-under-overlay invariant. An open picker owns the keyboard;
        // a `j` typed into its query line must never also walk the DAG
        // underneath it.
        //
        // Nor while the front door is drawn: the grammar drives the DAG, and
        // the door is standing where the DAG would be.
        if graph_on_canvas && !door {
            if self.overlay.is_none() {
                let events = ctx.input(|i| i.events.clone());
                let canvas_node = self.protocol.doc.canvas_holds.node().cloned();
                self.protocol
                    .doc
                    .model
                    .feed_events(&events, canvas_node.as_ref());
                self.take_pane_keys_answered();
            }
            self.take_graph_yank(&ctx, true);
            if self.protocol.doc.model.yank_flash().is_none() {
                self.graph_yank = None;
            }
            self.set_active_tab();
        } else {
            self.graph_yank = None;
        }

        // Only the document on the canvas rasters. The other one's texture is
        // not freed — see `sweep`.
        if graph_on_canvas {
            self.protocol.doc.present(ctx.pixels_per_point(), mode);
        } else {
            self.charts.doc.present(ctx.pixels_per_point(), mode);
        }
        // The model's diagram rasters into a slot of the chart document's host, as a Protocol's
        // panel tiles do: the chart document is empty while the model pane is open.
        if let Some(model) = self.model.as_mut().filter(|m| m.shown()) {
            model
                .doc
                .present(self.charts.doc.canvas_host(), ctx.pixels_per_point(), mode);
        }

        // The window's arrangement, read once and read from nowhere else.
        // Every extent below comes out of it rather than out of a literal in
        // this draw path — see `brightfield_workbench::arrangement`, and
        // `the_drawn_regions_match_the_declared_arrangement`, which lays a real
        // frame out and compares each region's drawn rect with what is
        // declared there.
        let plan = arrangement::default_arrangement();
        self.regions.clear();
        self.strips.clear();
        // The cards the last frame drew say which re-binned pictures are
        // wanted: start the next, and stop one no card drew.
        self.follow_explorer_rebins(&ctx);
        // The explorer's record is this frame's or nothing: a frame that
        // draws no rail, such as the front door's, names none of its controls.
        self.explorer.drawn = None;
        self.explorer.said = None;
        // Cleared once per frame rather than per `PaneChrome`: several regions
        // build one each, and clearing on construction meant the last one wiped
        // what the earlier ones recorded.
        self.affordances.clear();
        // …and the pane group, for the same reason: a frame that draws the
        // front door draws no canvas panes, and a rect left standing from the
        // last frame would answer a test about a pane that is not there.
        self.canvas_panes = CanvasPanes::default();

        let mut bar = TopBar::default();
        let title = plan.expect_region(arrangement::TITLE_BAND);
        // The keys held back for the mark's open menus, given to the frame
        // again as the band that draws them is drawn.
        if !menu_keys.is_empty() {
            ctx.input_mut(|i| i.events.append(&mut menu_keys));
        }
        let drawn = Panel::top(panel_id(title, "open"))
            .resizable(false)
            .exact_size(band_extent(title))
            .frame(chrome::region_frame(title.frame, ui, mode))
            .show(ui, |ui| bar = self.title_band(ui));
        // What the menus left of them is not the window's either.
        if menus_open {
            ctx.input_mut(|i| {
                i.events.retain(|e| !is_keyboard_event(e));
            });
        }
        let title_rect = drawn.response.rect;
        self.regions.push((title.id, title_rect));
        self.home_button = bar.home_rect;
        self.mark_rect = bar.mark_rect;
        self.mark_menu_drawn = std::mem::take(&mut bar.menu_drawn);
        // A command chosen from the mark's menus goes the way one chosen from
        // the native bar goes, so it is refused on the same terms.
        if let Some(choice) = bar.menu_choice.take() {
            self.open_queue.ask_verb(choice);
        }
        self.run_rect = bar.run_rect;
        self.share_rect = bar.share_rect;
        if let Some((said, width)) = bar.activity_said.take() {
            if bar.activity_rect.is_none() {
                // Measured unseen: run the pass again with the width known, so the frame shown
                // is the one that places it. egui refuses a discard once its passes are spent,
                // and the repaint then places it on the next frame.
                ctx.request_discard("the activity area was measured");
                ctx.request_repaint();
            }
            self.activity_measured = Some((said, width));
        }
        self.activity_rect = bar.activity_rect;
        self.ribbon_tab_rects = std::mem::take(&mut bar.tab_rects);
        if let Some((said, width)) = bar.tabs_measured.take() {
            if self.ribbon_tabs_width.as_ref().map(|(s, _)| s) != Some(&said) {
                // Measured at the band's room: run the pass again with the width known, so the
                // frame shown lays the band out against it.
                ctx.request_discard("the ribbon's tabs were measured");
                ctx.request_repaint();
            }
            self.ribbon_tabs_width = Some((said, width));
        }
        if let Some(pick) = bar.tab_clicked.take() {
            let verb = match pick {
                crate::ribbon::RibbonPick::Stage(stage) => stage.tab_verb(),
                crate::ribbon::RibbonPick::Context => brightfield_keys::ribbon::SHOW_CONTEXT_TAB,
            };
            // A tab clicked while the ribbon is collapsed drops its commands under the tabs.
            let dispatch = self.dispatch_context();
            if self.perform_ribbon_verb(&ctx, verb) {
                self.teach_for_verb(&ctx, verb, dispatch);
            }
        }
        // A double click on a tab collapses the ribbon, or opens it again. Its first click has
        // already selected the tab.
        if std::mem::take(&mut bar.tab_double_clicked) {
            let dispatch = self.dispatch_context();
            if self.perform_ribbon_verb(&ctx, brightfield_keys::ribbon::TOGGLE_RIBBON) {
                self.teach_for_verb(&ctx, brightfield_keys::ribbon::TOGGLE_RIBBON, dispatch);
            }
        }
        // The selected tab's commands, in a band of their own under the title band, on every
        // Protocol whose ribbon is not collapsed.
        self.ribbon_command_rects.clear();
        let mut ribbon_clicked: Option<&'static str> = None;
        // Where a row dropped from a collapsed ribbon lies over the canvas this frame: a press
        // there is the row's, and gives no canvas pane focus.
        let mut dropped_row: Option<egui::Rect> = None;
        let mut pointed_reason: Option<(egui::Rect, String, Option<String>)> = None;
        if door {
            // The front door draws no ribbon, so a row dropped before the window came here does
            // not wait to fall over the next Protocol.
            self.ribbon.close_dropdown();
        }
        if !door && !self.ribbon.collapsed {
            let ribbon_band = plan.expect_region(arrangement::RIBBON_BAND);
            let views = crate::ribbon::ribbon_views(
                &self.ribbon_groups(),
                &self.situation(),
                self.dispatch_context(),
                brightfield_keys::KeyPlatform::host(),
            );
            let mut row = RibbonRowDrawn::default();
            let drawn = Panel::top(panel_id(ribbon_band, "open"))
                .resizable(false)
                .exact_size(band_extent(ribbon_band))
                .frame(chrome::region_frame(ribbon_band.frame, ui, mode))
                .show(ui, |ui| row = ribbon_row_ui(ui, &views, self.key_tips));
            self.regions.push((ribbon_band.id, drawn.response.rect));
            for (longname, label, rect, live) in &row.commands {
                // A greyed command takes no click, so it is no control a click can name; it
                // says its sentence when the pointer is over it.
                if *live {
                    bar.controls
                        .push(chrome::NamedControl::labelled(*rect, label.clone()));
                }
                self.ribbon_command_rects.push((longname, *rect));
            }
            ribbon_clicked = row.clicked;
            pointed_reason = row.pointed;
        } else if !door && self.ribbon.dropdown {
            let row = self.ribbon_dropdown(&ctx, title_rect, &mut bar.controls);
            ribbon_clicked = row.clicked;
            pointed_reason = row.pointed;
            dropped_row = Some(row.band);
        }
        self.ribbon_dropdown_rect = dropped_row;
        self.show_ribbon_reason(&ctx, pointed_reason);
        let placed = bar.placed.take();
        self.place_rects = placed.as_ref().map(|p| p.rects);
        self.choose_rect = placed.as_ref().and_then(|p| p.choose_rect);
        if let Some(placed) = placed {
            if placed.choose {
                self.location_pick_requested = true;
            }
            if let Some(field) = placed.opened {
                self.open_place_field(field);
            }
            if placed.entered.is_some() {
                self.place_move = placed.entered;
            }
        }

        let canvas = plan.expect_region(arrangement::CANVAS);

        let mut requests: Vec<Request> = Vec::new();
        // *Run in full*, taken over a sampled node or one a sample could not
        // show: the window's own run of the folder as it stands.
        let mut run_in_full = false;
        // What the model inspector's buttons chose, dispatched once the canvas has drawn.
        let mut model_actions = Vec::new();
        // The table whose row on the navigator rail was clicked beside the model pane.
        let mut model_table_clicked: Option<String> = None;
        self.empty_canvas_said = None;
        self.unheld_grid_said = None;
        // While a table's rows are in the grid with the model waiting behind, the navigator rail
        // still lists the Protocol's spine, held by the model pane, with that table's row marked.
        self.protocol.doc.spine_override = if self.model_behind_grid() {
            self.model.as_mut().and_then(|model| {
                let selected_table = model.grid_table.clone()?;
                let held = model.spine();
                Some(Box::new(crate::protocol::SpineOverride {
                    spine: held.spine.clone(),
                    caption: held.caption.clone(),
                    selected_table,
                    tables: held.tables.clone(),
                    graph: held.graph.clone(),
                    statuses: held.statuses.clone(),
                    marks: held.marks.clone(),
                }))
            })
        } else {
            None
        };
        // The status band is a fixed bottom band, added before the ledger rail
        // so it spans full width along the window's foot on every workspace
        // frame. Its panel reserves the band and paints `band_frame`; its text
        // is drawn into `status_inner` after the panes finish so same-frame
        // updates (grid cursor, shelf edits, brush selection) appear without a
        // one-frame lag.
        let status_slot = if !door {
            let status = plan.expect_region(arrangement::STATUS_BAND);
            let drawn = Panel::bottom(panel_id(status, "open"))
                .resizable(false)
                .exact_size(band_extent(status))
                .frame(chrome::region_frame(status.frame, ui, mode))
                .show(ui, |ui| ui.max_rect());
            self.regions.push((status.id, drawn.response.rect));
            Some((drawn.response.rect, drawn.inner))
        } else {
            None
        };

        // Prepare inline canvas condition banner data before entering the panel branches so both
        // the model canvas and the main workspace canvas draw it inside `CentralPanel`, below the
        // title band and ribbon and clear of the navigator and inspector rails.
        let canvas_restricted = (!door).then(|| self.restricted.clone()).flatten();
        let canvas_missing_packs = if !door && canvas_restricted.is_none() {
            let packs = self.missing_packs_shown().map(<[_]>::to_vec);
            let secrets = self.missing_secrets_shown().map(<[_]>::to_vec);
            (packs.is_some() || secrets.is_some()).then(|| {
                let refused = match self.availability_of(RUN_PROTOCOL) {
                    Some(brightfield_keys::Availability::Missing(reason)) => {
                        Some(reason.to_string())
                    }
                    _ => None,
                };
                (
                    packs.unwrap_or_default(),
                    secrets.unwrap_or_default(),
                    refused,
                )
            })
        } else {
            None
        };
        let mut restricted_result = InlineRestrictedResult::default();
        let mut missing_packs_action: Option<crate::asset_confirm::BannerAction> = None;
        self.trust_folder_menu_anchor = None;

        if door {
            // ---- the navigator rail, on the door.
            //
            // The door replaces the canvas and the rails that read a document.
            // This one is drawn anyway, and the reason is that an analyst
            // arriving from an editor reads the left edge as the place a
            // workspace keeps its shape: Zed and VS Code both stand their left
            // dock up on a welcome screen, and a rail that appears only once a
            // file is open makes opening a file reflow the whole window.
            //
            // The rail's earlier absence was argued from research that warned
            // against "a window of empty instruments, each inviting the same
            // first action from a different corner". That argument holds for
            // the ledger and the inspector, which have nothing to say about a
            // window with no document, and it does not hold here: this rail is
            // the one region that can say what a Protocol *is* before there is
            // one, and it invites nothing — it carries no button. Hugh's look
            // of 2026-09-05, on the built app.
            let navigator = plan.expect_region(arrangement::NAVIGATOR_RAIL);
            let spine_width = self.spine_width;
            let navigator_collapsed = spine_width == crate::spine::SpineWidth::Thin;
            let navigator_widget = navigator_panel(navigator, spine_width);
            let mut door_strip = None;
            let drawn = navigator_widget
                .frame(chrome::region_frame(navigator.frame, ui, mode))
                .show(ui, |ui| {
                    let collapse = rail_collapse(navigator, navigator_collapsed);
                    if navigator_collapsed {
                        // The door draws no document, so its navigator stub
                        // has no step marks to show and keeps the rail name
                        // its open strip reads.
                        door_strip = Some(chrome::rail_stub(
                            ui,
                            ui.max_rect(),
                            collapse,
                            mode,
                            Some(chrome::StubLabel {
                                name: NAVIGATOR_DOOR_NAME.to_string(),
                                selection: None,
                            }),
                        ));
                        return;
                    }
                    ui.set_min_width(ui.available_width());
                    let (strip, body) = chrome::rail_split(ui.max_rect());
                    door_strip = Some(chrome::rail_selector(
                        ui,
                        strip,
                        &[NAVIGATOR_DOOR_NAME],
                        0,
                        Some(collapse),
                        chrome::Trailing::default(),
                        mode,
                    ));
                    door_empty_navigator(ui, body, semantic(mode.is_dark()));
                });
            let mut door_collapse = None;
            if let Some(strip) = door_strip {
                if strip.toggled {
                    door_collapse = Some(navigator.id);
                }
                self.strips.push((navigator.id, strip));
            }
            self.regions.push((navigator.id, drawn.response.rect));
            // Applied after the panel's closure has returned, exactly as the
            // other branch applies `picks.collapse` — the width is read to
            // decide which id and which size the panel draws under, so
            // toggling it inside the closure would leave the two disagreeing
            // for a frame.
            if let Some(id) = door_collapse {
                self.toggle_rail_collapsed(id);
            }

            // The front door, instead of every region below the title band: a
            // window of empty instruments is the surface the research warned
            // against, and each of its regions would be inviting the same
            // first action from a different corner. What a card click *does*
            // is the same `Request::Open` an empty pane's button raises — the
            // door is a different arrangement of the same way in, not a second
            // route.
            //
            // It is the *canvas* region, drawn and recorded as one. The door
            // stands exactly where the canvas would, takes the box the canvas
            // declares, and adds the padding a region leaves around an
            // occupant that brings none of its own — a pane brings
            // `chrome::pane_content_inset`, the door's cards are drawn
            // straight onto the region. Recording it is what puts this branch
            // inside the same cover every other window is held to: a band
            // added here takes its height out of the door exactly as it would
            // out of a chart, and
            // `the_declared_regions_account_for_the_whole_window` reads that
            // off this frame like any other.
            let door_frame =
                chrome::region_frame(canvas.frame, ui, mode).inner_margin(chrome::view_padding());
            self.inspector_drawn.clear();
            self.charts.inspector_sections.begin();
            let drawn = CentralPanel::default().frame(door_frame).show(ui, |ui| {
                self.front_door_ui(ui, &mut requests);
            });
            self.regions.push((canvas.id, drawn.response.rect));
        } else if let Some(model) = self.model.as_mut().filter(|m| m.shown()) {
            // The model pane takes the canvas region, with the navigator rail beside it listing
            // the Protocol's spine; the ledger and inspector rails are not drawn, since both
            // documents are empty and they would show only their empty states. No stale door
            // geometry, for the reason the dock's branch clears it.
            self.inspector_drawn.clear();
            self.charts.inspector_sections.begin();
            self.door_cards.clear();
            self.door_card_feet.clear();
            self.door_sections.clear();
            self.door_rows.clear();
            self.door_help = None;
            self.door_open_file = None;
            self.door_new_protocol = None;
            // ---- the navigator rail beside the pane: the Protocol's spine, with the model's
            // step marked as the one the canvas shows. It is drawn before the canvas, under the
            // ids and sizes the dock's navigator takes, so the rail keeps its width and its
            // collapsed state from one arrangement to the other.
            let navigator = plan.expect_region(arrangement::NAVIGATOR_RAIL);
            let spine_width = self.spine_width;
            let (rail_strip, rail_rect, rail_clicked) = draw_model_navigator_rail(
                ui,
                navigator,
                spine_width,
                model,
                &mut self.protocol.doc,
                mode,
            );
            let mut rail_collapse_toggled = None;
            if let Some(strip) = rail_strip {
                if strip.toggled {
                    rail_collapse_toggled = Some(navigator.id);
                }
                self.strips.push((navigator.id, strip));
            }
            self.regions.push((navigator.id, rail_rect));

            let drawn = CentralPanel::default()
                .frame(chrome::region_frame(canvas.frame, ui, mode))
                .show(ui, |ui| {
                    with_canvas_banner(
                        ui,
                        canvas_restricted.as_ref(),
                        canvas_missing_packs.as_ref(),
                        &mut restricted_result,
                        &mut missing_packs_action,
                        |ui| draw_model_pane(ui, model, mode, &mut requests),
                    );
                });
            self.regions.push((canvas.id, drawn.response.rect));
            model_actions = model.doc.take_actions();
            model_table_clicked = rail_clicked;
            if let Some(id) = rail_collapse_toggled {
                self.toggle_rail_collapsed(id);
            }
        } else if let Some(name) = self.empty_protocol.as_ref().map(|p| display_name(&p.dir)) {
            // A Protocol with no sources, across the canvas region in place of the dock, with no
            // rail beside it: both documents are empty, so every rail would draw its empty state.
            // The canvas says how to add a source and offers the file picker for one.
            self.door_cards.clear();
            self.door_card_feet.clear();
            self.door_sections.clear();
            self.door_rows.clear();
            self.door_help = None;
            self.door_open_file = None;
            self.door_new_protocol = None;
            let said = empty_canvas_words(&name);
            let mut add = false;
            let drawn = CentralPanel::default()
                .frame(chrome::region_frame(canvas.frame, ui, mode))
                .show(ui, |ui| {
                    add = draw_empty_canvas(ui, &said, mode);
                });
            self.regions.push((canvas.id, drawn.response.rect));
            self.empty_canvas_said = Some(said);
            if add {
                self.open_sources_browser(&ctx);
            }
        } else {
            // Content somewhere, so the regions — and no stale door geometry: a
            // test that asks where a card was after the door has gone must
            // hear "nowhere", exactly as `affordances` answers for panes.
            self.door_cards.clear();
            self.door_card_feet.clear();
            self.door_sections.clear();
            self.door_rows.clear();
            self.door_help = None;
            self.door_open_file = None;
            self.door_new_protocol = None;

            // The inspector's own read of "what is selected" — the same value
            // `status_rail_ui` reads for the rail's status lines, computed here
            // rather than there because the inspector needs it *before* its
            // rail draws, not after. Skipped when focus has landed on the
            // inspector's own pane (clicking its checkbox, say): that would
            // otherwise blank the panel it is itself part of the moment
            // someone touches it.
            match self.ws().focus() {
                Some(key) if key.item != CONTROLS && self.charts.items.contains_key(&key) => {
                    let subject = self
                        .charts
                        .items
                        .get(&key)
                        .map(|item| item.describe(&self.charts.doc));
                    self.charts.inspector_selection.set(subject);
                }
                Some(_) => {}
                None => self.charts.inspector_selection.set(None),
            }
            let asked = self.charts.inspector_inspected.take_asked();
            let inspected = self.inspected_table(asked);
            self.charts.inspector_inspected.set(inspected);
            self.follow_grid_condition(ui.ctx());
            let verbs = self.column_verb_commands();
            self.charts.inspector_commands.set(verbs);
            self.close_stale_retype();
            self.declare_format_offer();
            let crumbs = self.crumb_line();
            let mut crumb_back = false;
            let node_header = self.canvas_header();
            let graph_counts = self.header_counts();

            let ledger = plan.expect_region(arrangement::LEDGER_RAIL);
            let navigator = plan.expect_region(arrangement::NAVIGATOR_RAIL);
            let inspector = plan.expect_region(arrangement::INSPECTOR_RAIL);
            let ledger_panes = region_panes(ledger);
            let navigator_panes = region_panes(navigator);
            let inspector_panes = region_panes(inspector);
            let (projections, graph) = canvas_occupants(canvas);

            let projection = self.projection.min(projections.len() - 1);
            let ledger_panel = self.ledger_panel.min(ledger_panes.len() - 1);

            // An ask that has ended puts the rail back here, before the
            // collapse below is read, so this frame draws the rail as it is.
            self.sync_operation(ui.ctx());
            // Read before the borrows below take this app apart field by
            // field, so each rail's block has a plain `bool` rather than a
            // second borrow of `self`.
            let ledger_collapsed = self.collapsed.contains(&ledger.id);
            let navigator_collapsed = self.collapsed.contains(&navigator.id);
            let inspector_collapsed = self.collapsed.contains(&inspector.id);

            // The Versions panel reads the store when it is shown after not
            // being shown, and after a Save; the rest of the time this is a
            // comparison and no read.
            self.sync_versions(
                !ledger_collapsed && ledger_panes[ledger_panel] == crate::versions::VERSIONS,
            );

            // Each strip's words are the panes' own `Subject` titles, read
            // before the closures below take their borrows of the documents.
            let ledger_summary = self.latest_log_entry();
            // The console's key, beside the control it stands for, where the
            // key acts now. Run is the title band's, so the strip carries no
            // action.
            let console_keycap = matches!(
                self.availability_of(TOGGLE_CONSOLE),
                Some(brightfield_keys::Availability::Available)
            )
            .then(|| self.keycap_of(TOGGLE_CONSOLE))
            .flatten();
            let ledger_trailing = chrome::Trailing {
                summary: ledger_summary.as_deref(),
                keycap: console_keycap.as_deref(),
                action: None,
            };
            let ledger_labels = self.pane_titles(ledger_panes);
            let navigator_labels = self.pane_titles(navigator_panes);
            let navigator_stub_name = navigator_labels
                .first()
                .cloned()
                .unwrap_or_else(|| NAVIGATOR_DOOR_NAME.to_string());
            let inspector_labels = self.pane_titles(inspector_panes);
            // The right rail's tab, chosen against what the canvas holds now,
            // before anything below reads which tab is shown.
            let tab_seen = self.tab_seen_now();
            self.explorer
                .follow(tab_seen, self.rail_before_ask.is_some());
            let rail_tab = self.explorer.tab;
            // The inspector's sections, chosen from what the window holds and
            // read here, before the borrows below take the documents apart.
            let inspector_sections = {
                let doc = &self.charts.doc;
                let selection = crate::inspector::InspectorSelection {
                    operation: doc.operation_in_hand().is_some()
                        || doc.making().is_some_and(|making| making.form().is_some())
                        || doc.making_check().is_some()
                        || doc.making_by_example().is_some(),
                    column: doc.selected_column().is_some()
                        || self.charts.inspector_inspected.get().is_some(),
                    chart: !doc.is_empty(),
                };
                crate::inspector::sections_open(
                    &crate::inspector::sections_for(&selection),
                    &self.inspector_open,
                )
            };
            let step_section_open = !inspector_collapsed
                && rail_tab == RightRailTab::Inspector
                && inspector_sections
                    .iter()
                    .any(|(section, open)| *section == crate::inspector::Section::Step && *open);
            self.sync_step_values(ui.ctx(), step_section_open);
            let mut inspector_toggled = None;
            // What the inspector's own collapsed stub names itself with, read
            // here for the reason `grid_title` below is: before the borrows
            // that follow take the documents apart. The word is
            // `InspectorPane::describe`'s own, not a literal typed here, and
            // the selection is the chart document's — the same read
            // `InspectorPane::ui` takes, through `selected_column`, so the
            // stub and the open pane cannot disagree about what is selected.
            let inspector_stub_label = chrome::StubLabel {
                name: match rail_tab {
                    RightRailTab::Columns => explorer_rail::COLUMNS_TAB.to_string(),
                    RightRailTab::Inspector => self
                        .chart_pane_title(PaneKey::new(CONTROLS))
                        .unwrap_or_else(|| "Inspector".to_string()),
                },
                selection: self
                    .charts
                    .doc
                    .selected_column()
                    .map(|column| column.column.clone()),
            };
            // What the canvas is showing, which is the leaf of the crumb line
            // rather than the pane's own kind: each pane of the group below
            // already carries its own title in its own header band, so a head
            // band repeating one of them would name a part and not the whole.
            let canvas_name = if graph_on_canvas && self.protocol.doc.model.show_sheet() {
                self.pane_title_of(STEPS)
            } else {
                crumbs
                    .last()
                    .cloned()
                    .unwrap_or_else(|| self.pane_title_of(graph))
            };
            // What a view of a node is named after: the **table**, not the
            // crumb line's leaf. That names the document — the file that
            // was opened — and the grid on the canvas is a view of the relation
            // that file loaded into, which is the name the spine's own row
            // carries. Read here, before the borrows below take the documents
            // apart, for the reason `canvas_name` is.
            //
            // **A generated step's grid shows its preview**, read on a
            // connection of its own from the data file, so it is named after
            // the step rather than the table the session holds.
            //
            // **A statement on the statement form shows its rows instead**,
            // once a read of it has found some, under the name it would be
            // kept as.
            let typed = self.typed_grid_step();
            let preview = if typed.is_some() {
                None
            } else {
                self.preview_request()
            };
            let has_preview = preview.is_some();
            let preview_step = preview.as_ref().map(|request| request.step.clone());
            let preview_source = preview.as_ref().and_then(|req| {
                let source = self.typed_source(None)?;
                let model = &self.protocol.doc.model;
                let node = match self.canvas_holds() {
                    CanvasHolds::View { node, .. } => Some(node),
                    _ => model.node_of_step_table(&req.step),
                };
                let table_name = node.and_then(|n| model.label_of(n)).unwrap_or(&req.step);
                let hash = node.and_then(|n| model.content_hash_of(n));
                Some((self.profile_key_for(table_name, hash, &source), source))
            });
            let grid_title = match (&typed, &preview) {
                (Some(step), _) => format!("Grid \u{b7} {step}"),
                (None, Some(request)) => format!("Grid \u{b7} {}", request.step),
                (None, None) => self.protocol.doc.model.table_label().map_or_else(
                    || "Grid".to_string(),
                    |table| format!("Grid \u{b7} {table}"),
                ),
            };
            let previewed = preview.is_some() || typed.is_some();
            // A statement's rows on the statement form are of no node yet, so
            // the grid's header keeps its title, which names whose rows they
            // are, rather than the node's crumbs.
            let grid_typed = typed.is_some();
            if typed.is_none() {
                self.typed_in_grid = None;
                self.charts.doc.show_preview(preview, ui.ctx());
            }
            // **A grid of a node the engine does not hold**: the label of the
            // node whose grid the canvas holds, when that node is not the table
            // the session read. The one grid lists the session's rows, so drawn
            // here it would put the table's rows under another node's name;
            // what the canvas draws instead is an empty state naming the node.
            // A generated step's grid is not one: its preview is drawn instead.
            let grid_unheld: Option<String> = match self.canvas_holds() {
                CanvasHolds::View {
                    node,
                    view: NodeView::Grid,
                } if !previewed && self.protocol.doc.model.table() != Some(node) => Some(
                    self.protocol
                        .doc
                        .model
                        .label_of(node)
                        .unwrap_or(node)
                        .to_string(),
                ),
                _ => None,
            };
            // **A node the window is previewing**, whichever activity the
            // canvas shows it in: its grid, or a chart over it the window
            // keeps on the canvas while the preview runs. Its pane says what
            // the preview is doing, in place of rows or a picture of another
            // table's.
            let model = &self.protocol.doc.model;
            let unheld: Option<(String, crate::node_activity::NodeActivity, UnheldGrid)> =
                match self.canvas_holds() {
                    CanvasHolds::View {
                        node,
                        view: NodeView::Grid,
                    } if grid_unheld.is_some() => {
                        Some((node.clone(), crate::node_activity::NodeActivity::Grid))
                    }
                    CanvasHolds::Dashboard { table, .. }
                        if model.table() != Some(table)
                            && self.node_preview.pane_of(table).is_some() =>
                    {
                        Some((table.clone(), crate::node_activity::NodeActivity::Chart))
                    }
                    _ => None,
                }
                .map(|(node, activity)| {
                    let says = match self.node_preview.pane_of(&node) {
                        Some(preview_run::PreviewPane::Running) => UnheldGrid::Running,
                        Some(preview_run::PreviewPane::Failed(reason)) => {
                            UnheldGrid::Failed(reason.clone())
                        }
                        Some(preview_run::PreviewPane::CannotSample(source)) => {
                            UnheldGrid::Failed(crate::node_preview::not_sampleable(source))
                        }
                        Some(preview_run::PreviewPane::NeedsSecrets) => UnheldGrid::NeedsSecrets,
                        // A Protocol Brightfield did not make holds a table
                        // only from a run of it, and only once trusted.
                        None if self
                            .restricted
                            .as_ref()
                            .and_then(|r| r.beyond.as_ref())
                            .is_some_and(crate::beyond_edition::BeyondEdition::wants_newer) =>
                        {
                            UnheldGrid::NewerBrightfield
                        }
                        None if self.restricted.as_ref().is_some_and(|r| r.beyond.is_some()) => {
                            UnheldGrid::BeyondEdition
                        }
                        None if self.restricted.is_some() => UnheldGrid::Untrusted,
                        // A table whose rows the move could not read says
                        // why, where it would say no run had made it.
                        None if self.unreached.as_ref() == Some(&node)
                            && self.rows_unread.as_ref().is_some_and(|(n, _)| n == &node) =>
                        {
                            UnheldGrid::Unread(
                                self.rows_unread
                                    .as_ref()
                                    .map(|(_, why)| why.clone())
                                    .unwrap_or_default(),
                            )
                        }
                        None if model.source().is_none() && model.reading().is_some() => {
                            UnheldGrid::NotRun
                        }
                        None => UnheldGrid::NoRows,
                    };
                    let label = model.label_of(&node).unwrap_or(&node).to_string();
                    (label, activity, says)
                });
            self.unheld_grid_said = unheld.as_ref().map(|(_, _, says)| says.body().to_string());
            // The held node's column profiles, which the shelf's settings read.
            let held_table: std::sync::Arc<[brightfield_engine::ColumnProfile]> =
                node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model).into();
            // The band over the grid or chart of a node whose rows are a
            // sample.
            let sample_note = match &canvas_holds {
                CanvasHolds::View {
                    node,
                    view: NodeView::Grid,
                }
                | CanvasHolds::Dashboard { table: node, .. }
                | CanvasHolds::Draft { table: node }
                    if model.table() == Some(node) =>
                {
                    self.sample_note()
                }
                _ => None,
            };

            let mut regions = std::mem::take(&mut self.regions);
            let mut strips = std::mem::take(&mut self.strips);
            let mut dashboard_open_columns = std::mem::take(&mut self.dashboard_open_columns);
            let mut node_grid_open_columns = std::mem::take(&mut self.node_grid_open_columns);
            let mut canvas_panes = CanvasPanes::default();
            let mut head = CanvasHeader {
                header: &node_header,
                drawn: None,
            };
            // **The split's two panes, each under its own node header**: the
            // chart's half and the grid's, whichever of them has focus. The
            // pane with focus is the one the canvas's latch names, and its
            // header is the canvas's `pane_header`.
            let split_partner = self.split_partner();
            let split_headers = split_partner.as_ref().map(|grid| {
                let chart = &self.canvas_holds;
                let mut grid_header = self.canvas_header_for(grid);
                // The band beside the hero keeps its two switches and its
                // columns note at its trailing end. The size note, which the
                // spine states, gives way to them, and so does the step's
                // crumb, which the chart's header beside it already names: the
                // grid's header names its node alone.
                grid_header.size_note = None;
                let node = grid_header.breadcrumb.pop();
                grid_header.breadcrumb = node.into_iter().collect();
                (self.canvas_header_for(chart), grid_header)
            });
            let grid_focused = self.split_focus == crate::node_activity::NodeActivity::Grid;
            let mut pane_pressed: Option<crate::node_activity::NodeActivity> = None;
            let mut canvas_scroll = self.canvas_scroll;
            let mut side_list_scroll = self.side_list_scroll;
            let mut side_list_drawn = false;
            let mut grid_layout = self.grid_layout;
            let mut grid_sort = self.grid_sort;
            let mut grid_scale = self.grid_scale;
            // Any document with no tile column draws its grid as a table
            // whichever layout is chosen (see `drawn_grid_layout`).
            let drawn_layout = self.drawn_grid_layout();
            let mut canvas_split = self.canvas_split;
            let mut picks = RegionPicks::default();
            // **Whether the canvas draws the grid this frame**: as the node's
            // grid view, beside the hero while a Protocol chart or panel is
            // split, or beside a live standalone chart once Split is opened.
            let standalone_split = self.standalone_split_open();
            let canvas_draws_grid = !graph_on_canvas
                && unheld.is_none()
                && ((canvas_holds.view() == Some(NodeView::Grid) && grid_unheld.is_none())
                    || (self.split_open
                        && projections[projection].item == CHART
                        && (self.charts.doc.stacked_tiles().is_some() || standalone_split)));
            let had_grid = self.charts.doc.grid_drawn().is_some();
            self.charts.doc.begin_grid_frame();
            // The panel file of the tile open as the chart document, when one
            // is: the canvas draws the way back to every tile above it.
            let open_tile_file: Option<PathBuf> = self.tiles.as_ref().and_then(|tiles| {
                let panels = tiles.panels()?;
                Some(panels.tiles.get(tiles.selected()?)?.file.clone())
            });
            // What the grid holds while the model pane waits behind it: the
            // canvas draws the way back to the model above it.
            let model_in_grid: Option<String> = self.model.as_ref().and_then(|m| m.in_grid.clone());
            let mut model_back = false;
            let mut tile_action: Option<TilesAction> = None;
            let mut tile_back = false;
            // What the tiles say while this window runs their Protocol: the
            // URLs its run fetches, for a tiles view that has no panels yet.
            // A run held for its packs is under way to them too.
            let tiles_running: Option<Vec<String>> = self
                .running_here()
                .map(|pending| pending.fetching.clone())
                .or_else(|| self.asset_run_fetching());
            let report_can_run = self.restricted.is_none()
                && self.held_untrusted().is_none()
                && !self.run_in_progress();
            let report_run_unavailable_reason = if let Some(restricted) = &self.restricted {
                Some(restricted.run_refused())
            } else if self.held_untrusted().is_some() {
                Some("This Protocol is untrusted; trust it again to run.".to_string())
            } else if self.run_in_progress() {
                Some("The Protocol is running.".to_string())
            } else {
                None
            };
            let report_title = match &canvas_holds {
                CanvasHolds::Report { node } => {
                    self.protocol.doc.model.node_label(node).to_string()
                }
                _ => String::new(),
            };
            let report_export_unavailable_reason = self
                .availability_of(EXPORT_REPORT_PDF)
                .and_then(|avail| avail.missing().map(str::to_owned));
            let mut report_action = crate::report_view::ReportViewAction::None;
            let quarantine_control = self.quarantine_header_control(&canvas_holds, grid_typed);
            let mut quarantine_drawn: Option<QuarantineBadgeDrawn> = None;
            // What the rail's Columns tab describes, by the reads the grid's
            // header band is drawn from, worked out before the rail draws.
            let (explorer_table, explorer_feed) = self.explorer_feed(
                ui.ctx(),
                &explorer_rail::FeedInputs {
                    graph_on_canvas,
                    typed: typed.as_deref(),
                    preview: preview_step
                        .as_deref()
                        .map(|step| (step, preview_source.as_ref())),
                    unheld: unheld
                        .as_ref()
                        .map(|(label, _, says)| (says.headline(label), says.body())),
                    held: &held_table,
                    draws: !inspector_collapsed && rail_tab == RightRailTab::Columns,
                },
            );
            self.explorer.describe(explorer_table);
            let rail_labels = [
                explorer_rail::columns_label(explorer_feed.columns()),
                inspector_labels
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "Inspector".to_string()),
            ];
            let mut explorer_state = std::mem::take(&mut self.explorer.state);
            let explorer_rebins = std::mem::take(&mut self.explorer.rebins);
            explorer_state.sort = grid_sort;
            let mut columns_drawn: Option<explorer_rail::ColumnsTabDrawn> = None;
            let mut quarantine_clicked: Option<brightfield_protocol::graph::AssetId> = None;
            let (ws, charts, protocol, affordances, tiles, report_view) = (
                self.layout.workspace_mut(),
                &mut self.charts,
                &mut self.protocol,
                &mut self.affordances,
                &mut self.tiles,
                &mut self.report_view,
            );
            // A region draws its occupant under its own strip, so the pane's
            // header band is suppressed the same way a tab strip suppresses
            // it — `PaneChrome::pane_ui` takes that as its `tabbed` set.
            let mut headed: std::collections::HashSet<egui_tiles::TileId> =
                std::collections::HashSet::new();
            for item in [
                OUTLINE,
                PROTOCOL_INSPECTOR,
                STEPS,
                LOG,
                QUALITY,
                PROTOCOL_CANVAS,
                CONTROLS,
                EDITOR,
                CHART,
                DATA,
            ] {
                if let Some(tile) = ws.tile_of(PaneKey::new(item)) {
                    headed.insert(tile);
                }
            }
            let focused = ws.focus();

            // ---- the ledger rail, before the side rails so it spans the
            // window's width and they stop above it.
            //
            // Collapsed, it is a second `Panel` under a second id rather than
            // the same one at a smaller size, and the id is the mechanism:
            // egui stores a panel's size per id, so drawing the open rail's id
            // at the collapsed measure would overwrite the extent the user
            // dragged it to and reopening would come back at that measure.
            // Two ids keep the two sizes apart, which is what
            // `a_rail_reopens_at_the_extent_it_was_dragged_to` measures.
            // egui's own `Panel::show_switched` carries the same rule as a
            // `debug_assert`.
            let ledger_panel_widget = if ledger_collapsed {
                Panel::bottom(panel_id(ledger, "collapsed"))
                    .resizable(false)
                    .exact_size(rail_collapsed(ledger))
            } else {
                Panel::bottom(panel_id(ledger, "open"))
                    .default_size(rail_default(ledger))
                    .min_size(rail_min(ledger))
                    .resizable(true)
            };
            let mut ledger_strip = None;
            let drawn = ledger_panel_widget
                .frame(chrome::region_frame(ledger.frame, ui, mode))
                .show(ui, |ui| {
                    let collapse = rail_collapse(ledger, ledger_collapsed);
                    if ledger_collapsed {
                        // Collapsed, this rail is its own selector strip —
                        // names live, and no body under it to put a pane in —
                        // sitting above the fixed bottom status band.
                        ledger_strip = Some(chrome::collapsed_rail(
                            ui,
                            ui.max_rect(),
                            &pane_labels(&ledger_labels),
                            ledger_panel,
                            collapse,
                            ledger_trailing,
                            mode,
                        ));
                        return;
                    }
                    // `Panel::resizable`'s own doc: a resizable panel whose
                    // content does not claim the available space shrinks to
                    // content instead of holding its declared size, and egui
                    // *persists* the narrower number for next frame. This is
                    // the claim, on the axis this rail is resizable along.
                    ui.set_min_height(ui.available_height());
                    ui.set_min_width(ui.available_width());
                    let (strip, body) = chrome::rail_split(ui.max_rect());
                    ledger_strip = Some(chrome::rail_selector(
                        ui,
                        strip,
                        &pane_labels(&ledger_labels),
                        ledger_panel,
                        Some(collapse),
                        ledger_trailing,
                        mode,
                    ));
                    let item = ledger_panes[ledger_panel];
                    // **Which document owns this pane**, asked of the registries
                    // rather than of a list of ids written here. The rail draws
                    // panes of both documents — Log and Quality are the
                    // protocol's, the Editor and Versions the chart's — and a
                    // literal `item == …` here is a second declaration of which
                    // is which, one a new pane joins the arrangement without.
                    // `clicking_log_on_the_strip_opens_the_rail_on_the_not_run_empty_state`
                    // reddens when a pane reaches the wrong arm: the item is
                    // not in that document's map, so nothing draws and the
                    // empty state it reads is not there.
                    if protocol.items.contains_key(&PaneKey::new(item)) {
                        draw_protocol_pane(
                            ui,
                            body,
                            protocol,
                            PaneChromeContext {
                                pane: PaneContext {
                                    ws,
                                    mode,
                                    focused,
                                    requests: &mut requests,
                                    affordances,
                                },
                                headed: &headed,
                            },
                            item,
                        );
                    } else {
                        draw_chart_pane(
                            ui,
                            body,
                            charts,
                            PaneChromeContext {
                                pane: PaneContext {
                                    ws,
                                    mode,
                                    focused,
                                    requests: &mut requests,
                                    affordances,
                                },
                                headed: &headed,
                            },
                            item,
                        );
                    }
                });
            if let Some(strip) = ledger_strip {
                picks.ledger = strip.picked;
                if strip.toggled {
                    picks.collapse.push(ledger.id);
                }
                strips.push((ledger.id, strip));
            }
            regions.push((ledger.id, drawn.response.rect));

            // ---- the navigator rail: the protocol, as thin marks, a list, or the graph.
            //
            // One id per width, so each width keeps its own dragged extent.
            let spine_width = self.spine_width;
            let navigator_panel_widget = navigator_panel(navigator, spine_width);
            let mut navigator_strip = None;
            let drawn = navigator_panel_widget
                .frame(chrome::region_frame(navigator.frame, ui, mode))
                .show(ui, |ui| {
                    let collapse = rail_collapse(navigator, navigator_collapsed);
                    if navigator_collapsed {
                        if protocol.doc.has_thin_steps() {
                            let (strip, body) =
                                chrome::rail_thin_head(ui, ui.max_rect(), collapse, mode);
                            navigator_strip = Some(strip);
                            let mut child = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(body)
                                    .layout(egui::Layout::top_down(egui::Align::Min)),
                            );
                            child.shrink_clip_rect(body);
                            if protocol.doc.draw_thin_spine(&mut child, mode) {
                                ui.ctx().request_repaint();
                            }
                        } else {
                            // A bare chart or empty Protocol has no step marks
                            // to draw in the thin column, so keep the rail
                            // name its open strip reads.
                            navigator_strip = Some(chrome::rail_stub(
                                ui,
                                ui.max_rect(),
                                collapse,
                                mode,
                                Some(chrome::StubLabel {
                                    name: navigator_stub_name.clone(),
                                    selection: None,
                                }),
                            ));
                        }
                        return;
                    }
                    ui.set_min_width(ui.available_width());
                    let (strip, body) = chrome::rail_split(ui.max_rect());
                    navigator_strip = Some(chrome::rail_selector(
                        ui,
                        strip,
                        &pane_labels(&navigator_labels),
                        0,
                        Some(collapse),
                        chrome::Trailing::default(),
                        mode,
                    ));
                    draw_protocol_pane(
                        ui,
                        body,
                        protocol,
                        PaneChromeContext {
                            pane: PaneContext {
                                ws,
                                mode,
                                focused,
                                requests: &mut requests,
                                affordances,
                            },
                            headed: &headed,
                        },
                        navigator_panes[0],
                    );
                });
            if let Some(strip) = navigator_strip {
                if strip.toggled {
                    picks.collapse.push(navigator.id);
                }
                strips.push((navigator.id, strip));
            }
            regions.push((navigator.id, drawn.response.rect));

            // ---- the inspector rail: what the selection is, from whichever
            // document owns the selection.
            //
            // Two ids for the two states, as the ledger's block explains.
            let inspector_panel_widget = if inspector_collapsed {
                Panel::right(panel_id(inspector, "collapsed"))
                    .resizable(false)
                    .exact_size(rail_collapsed(inspector))
            } else {
                Panel::right(panel_id(inspector, "open"))
                    .default_size(rail_default(inspector))
                    .min_size(rail_min(inspector))
                    .resizable(true)
            };
            let mut inspector_strip = None;
            let drawn = inspector_panel_widget
                .frame(chrome::region_frame(inspector.frame, ui, mode))
                .show(ui, |ui| {
                    let collapse = rail_collapse(inspector, inspector_collapsed);
                    if inspector_collapsed {
                        inspector_strip = Some(chrome::rail_stub(
                            ui,
                            ui.max_rect(),
                            collapse,
                            mode,
                            Some(inspector_stub_label),
                        ));
                        return;
                    }
                    // Measured before this line existed: the rail's reported
                    // rect was 200pt wide — its declared floor — by the second
                    // frame rather than the declared 280, because a quiet
                    // inspector does not ask for more. Watched redden without
                    // it: `the_settled_inspector_rail_is_as_wide_as_it_declares`
                    // reads the drawn rect back off the frame and finds the
                    // floor.
                    ui.set_min_width(ui.available_width());
                    let (strip, body) = chrome::rail_split(ui.max_rect());
                    // Two tabs: the table's columns, and the inspector's
                    // sections.
                    let shown = match rail_tab {
                        RightRailTab::Columns => 0,
                        RightRailTab::Inspector => 1,
                    };
                    inspector_strip = Some(chrome::rail_selector(
                        ui,
                        strip,
                        &pane_labels(&rail_labels),
                        shown,
                        Some(collapse),
                        chrome::Trailing::default(),
                        mode,
                    ));
                    match rail_tab {
                        RightRailTab::Columns => {
                            columns_drawn = Some(explorer_rail::draw_columns_tab(
                                ui,
                                body,
                                &explorer_feed,
                                charts.doc.catalogue(),
                                &mut explorer_state,
                                &explorer_rebins,
                                mode,
                            ));
                        }
                        RightRailTab::Inspector => {
                            inspector_toggled = draw_inspector_sections(
                                ui,
                                body,
                                &inspector_sections,
                                InspectorDocs {
                                    protocol: &mut *protocol,
                                    charts: &mut *charts,
                                },
                                PaneChromeContext {
                                    pane: PaneContext {
                                        ws,
                                        mode,
                                        focused,
                                        requests: &mut requests,
                                        affordances,
                                    },
                                    headed: &headed,
                                },
                            );
                        }
                    }
                });
            // A sort chosen in the explorer is the grid's sort, saved with the
            // document, and the canvas below draws by it this frame.
            if columns_drawn
                .as_ref()
                .and_then(|tab| tab.explorer.as_ref())
                .is_some_and(|explorer| explorer.sort_changed)
            {
                grid_sort = explorer_state.sort;
                ctx.request_repaint();
            }
            if let Some(strip) = inspector_strip {
                picks.inspector = strip.picked;
                if strip.toggled {
                    picks.collapse.push(inspector.id);
                }
                strips.push((inspector.id, strip));
            }
            regions.push((inspector.id, drawn.response.rect));

            // ---- the canvas: the remainder, and it comes last because a
            // `CentralPanel` takes what the panels before it left.
            let drawn = CentralPanel::default()
                .frame(chrome::region_frame(canvas.frame, ui, mode))
                .show(ui, |ui| {
                    with_canvas_banner(
                        ui,
                        canvas_restricted.as_ref(),
                        canvas_missing_packs.as_ref(),
                        &mut restricted_result,
                        &mut missing_packs_action,
                        |ui| {
                            // **The chart canvas draws no band of its own.** Each pane
                            // of the group below carries its own header band, which
                            // names its node — so a head band here would say it a
                            // second time, over panes that have each already said what
                            // they are. It went with the
                            // projection toggle it used to hold: with one projection
                            // declared there is nothing to toggle, and a band whose
                            // only content repeats the pane headers is a rule and a fill.
                            //
                            // The graph canvas keeps it. Its occupant is one pane
                            // drawing a whole DAG, not a group of panes with headers,
                            // so the band is the only thing naming what is on it.
                            if matches!(canvas_holds, CanvasHolds::Report { .. }) {
                                charts.doc.grid_density = None;
                                charts.doc.set_column_tile_height(None);
                                canvas_scroll = 0.0;
                                report_action = crate::report_view::draw_report_canvas(
                                    ui,
                                    crate::report_view::ReportCanvasContext {
                                        state: report_view,
                                        fallback_title: &report_title,
                                        export_unavailable_reason: report_export_unavailable_reason,
                                        can_run: report_can_run,
                                        run_unavailable_reason: report_run_unavailable_reason,
                                        has_panels: tiles.is_some(),
                                        mode,
                                    },
                                );
                            } else if let Some(tiles) =
                                tiles.as_mut().filter(|t| t.selected().is_none())
                            {
                                // **An arc Protocol's own panels, as tiles**, across
                                // the whole canvas. Both documents are empty, so no
                                // grid and no page stands here.
                                charts.doc.grid_density = None;
                                charts.doc.set_column_tile_height(None);
                                canvas_scroll = 0.0;
                                let area = ui.max_rect();
                                tile_action = tiles.ui(
                                    ui,
                                    area,
                                    charts.doc.canvas_host(),
                                    tiles_running.as_deref(),
                                    mode,
                                );
                            } else if graph_on_canvas {
                                // No grid is drawn on this branch, and a density left
                                // standing from a previous frame is what a stale one
                                // looks like.
                                charts.doc.grid_density = None;
                                charts.doc.set_column_tile_height(None);
                                let (head, body) = chrome::rail_split(ui.max_rect());
                                canvas_head(ui, head, &canvas_name, graph_counts.as_deref(), mode);
                                let canvas_item = if protocol.doc.model.show_sheet() {
                                    STEPS
                                } else {
                                    graph
                                };
                                draw_protocol_pane(
                                    ui,
                                    body,
                                    protocol,
                                    PaneChromeContext {
                                        pane: PaneContext {
                                            ws,
                                            mode,
                                            focused,
                                            requests: &mut requests,
                                            affordances,
                                        },
                                        headed: &headed,
                                    },
                                    canvas_item,
                                );
                            } else if let Some((label, activity, says)) = &unheld {
                                charts.doc.grid_density = None;
                                charts.doc.set_column_tile_height(None);
                                canvas_scroll = 0.0;
                                let (panes, asked) = draw_unheld_pane(
                                    ui,
                                    ui.max_rect(),
                                    UnheldNode {
                                        label,
                                        activity: *activity,
                                        says,
                                    },
                                    &mut head,
                                    &mut requests,
                                    mode,
                                );
                                canvas_panes = panes;
                                run_in_full |= asked;
                            } else if canvas_holds.view() == Some(NodeView::Grid) {
                                // **The table's grid, as the canvas.** Either its rows
                                // or, when toggled to Columns over a table with tiles,
                                // the stacked column tiles and row summaries filling the
                                // grid pane cleanly without writing anything into the
                                // Protocol folder.
                                let mut body = ui.max_rect();
                                // Rows of a sampled run say so over the grid, with
                                // the run that reads the whole of them.
                                if let Some(note) = &sample_note {
                                    let band = egui::Rect::from_min_size(
                                        body.min,
                                        egui::vec2(
                                            body.width(),
                                            crate::panel_tiles::back_band_height(),
                                        ),
                                    );
                                    run_in_full |= draw_sample_band(ui, band, note, mode);
                                    body.min.y = band.max.y;
                                }
                                if !previewed
                                    && drawn_layout.is_columns()
                                    && !charts.doc.tile_columns().is_empty()
                                {
                                    let has_map_hero = charts
                                        .doc
                                        .tile_columns()
                                        .first()
                                        .is_some_and(|c| c.paired.is_some());
                                    let skip = usize::from(has_map_hero);
                                    let mut grid_head = (!grid_typed).then_some(&mut head);
                                    let switches_reserve = f32::from(grid_trailing_reserve(
                                        ui,
                                        grid_head.as_deref(),
                                        true,
                                    ));
                                    let badge_reserve =
                                        quarantine_header_width(ui, quarantine_control.as_ref());
                                    #[allow(
                                        clippy::cast_possible_truncation,
                                        clippy::cast_sign_loss
                                    )]
                                    let reserve_pts = (switches_reserve + badge_reserve)
                                        .clamp(0.0, f32::from(u16::MAX))
                                        .ceil()
                                        as u16;
                                    let grid_subject = Subject::new(
                                        grid_title.clone(),
                                        brightfield_workbench::subject::Icon("table"),
                                        brightfield_keys::BindingContext::Workspace,
                                    )
                                    .with_trailing_reserve(reserve_pts);
                                    let (grid_body, grid_right, grid_size_note) = grid_pane_body(
                                        ui,
                                        body,
                                        grid_subject,
                                        grid_head.take(),
                                        &mut requests,
                                        mode,
                                    );
                                    let hero_w = f32::from(
                                        u16::try_from(crate::dashboard::HERO_WIDTH)
                                            .unwrap_or(u16::MAX),
                                    );
                                    let gutter = f32::from(
                                        u16::try_from(crate::dashboard::HERO_GUTTER)
                                            .unwrap_or(u16::MAX),
                                    );
                                    let tile_width =
                                        crate::column_rows::tile_width_for_width(grid_body.width());
                                    let from_x = if has_map_hero { hero_w + gutter } else { 0.0 };
                                    let laid_width = from_x + tile_width;
                                    let toolbar_h = crate::chart_item::ChartItem::header_height(
                                        &charts.doc,
                                        ui,
                                        laid_width,
                                        mode,
                                    );
                                    let rows_body = egui::Rect::from_min_max(
                                        egui::pos2(
                                            grid_body.left(),
                                            (grid_body.top() + toolbar_h).min(grid_body.bottom()),
                                        ),
                                        grid_body.max,
                                    );
                                    charts.doc.grid_density = None;

                                    let picked_sort = if drawn_layout
                                        == crate::app::GridLayout::List
                                    {
                                        charts.doc.set_min_page_height(0.0);
                                        charts.doc.set_column_tile_height(None);
                                        let node_key = match &canvas_holds {
                                            CanvasHolds::View { node, .. } => node.clone(),
                                            _ => String::new(),
                                        };
                                        let open_columns =
                                            node_grid_open_columns.entry(node_key).or_default();
                                        let columns =
                                            columns_pane_profiles(&charts.doc, skip, &held_table);
                                        let order = crate::column_order::ordered(
                                            &columns.profiles,
                                            grid_sort,
                                        );
                                        let reach = crate::column_list::list_scroll_reach(
                                            rows_body.size(),
                                            &columns.profiles,
                                            &order,
                                            open_columns,
                                        );
                                        advance_pane_scroll(
                                            ui,
                                            rows_body,
                                            reach,
                                            &mut charts.doc,
                                            &mut canvas_scroll,
                                        );
                                        let mut plan = crate::column_list::plan_list_layout(
                                            rows_body,
                                            &columns.profiles,
                                            &order,
                                            open_columns,
                                            canvas_scroll,
                                        );
                                        plan.examples = crate::column_list::shows_examples_in(
                                            ui.ctx(),
                                            plan.heading_rect,
                                        );
                                        let (rehomed, placements) = list_rehomed_and_placements(
                                            &charts.doc,
                                            false,
                                            &columns.tile_indices,
                                            &plan,
                                        );
                                        charts.doc.set_plot_placements(placements);
                                        if charts.doc.set_column_stack(!has_map_hero) {
                                            ui.ctx().request_repaint();
                                        }
                                        if charts.doc.sync_grid_scales(Some((
                                            grid_scale,
                                            skip,
                                            &held_table,
                                        ))) {
                                            ui.ctx().request_repaint();
                                        }
                                        draw_list_columns_pane(
                                            ui,
                                            ColumnsPlace {
                                                first_body: egui::Rect::NOTHING,
                                                laid_min: grid_body.min,
                                                laid_clip: grid_body,
                                                pane_area: rows_body,
                                                from_x,
                                                hero_w,
                                                scroll: canvas_scroll,
                                            },
                                            charts,
                                            PaneContext {
                                                ws,
                                                mode,
                                                focused,
                                                requests: &mut requests,
                                                affordances,
                                            },
                                            CHART,
                                            GridChoices {
                                                layout: drawn_layout,
                                                scale: grid_scale,
                                                sort: grid_sort,
                                            },
                                            PreparedList {
                                                columns: &columns,
                                                plan: &plan,
                                                rehomed,
                                                open_columns,
                                                brush_enabled: true,
                                            },
                                        )
                                    } else {
                                        let tiled_count =
                                            charts.doc.tile_columns().len().saturating_sub(skip);
                                        let row_count = transposed_row_count(
                                            charts.doc.tile_columns(),
                                            &held_table,
                                            skip,
                                        );
                                        let tile_h = crate::column_rows::tile_height_for_width(
                                            rows_body.width(),
                                        );
                                        #[allow(clippy::cast_precision_loss)]
                                        let min_page = (tiled_count as f32 * tile_h).ceil();
                                        charts.doc.set_min_page_height(min_page);
                                        charts.doc.set_column_tile_height(Some(tile_h));
                                        let reach = crate::column_rows::scroll_reach(
                                            rows_body.width(),
                                            rows_body.height(),
                                            row_count,
                                        );
                                        advance_pane_scroll(
                                            ui,
                                            rows_body,
                                            reach,
                                            &mut charts.doc,
                                            &mut canvas_scroll,
                                        );
                                        let columns =
                                            columns_pane_profiles(&charts.doc, skip, &held_table);
                                        let order = crate::column_order::ordered(
                                            &columns.profiles,
                                            grid_sort,
                                        );
                                        let charts_placements = build_charts_placements(
                                            &charts.doc,
                                            false,
                                            &columns.tile_indices,
                                            &order,
                                            rows_body,
                                            canvas_scroll,
                                        );
                                        charts.doc.set_plot_placements(charts_placements);
                                        if charts.doc.set_column_stack(!has_map_hero) {
                                            ui.ctx().request_repaint();
                                        }
                                        if charts.doc.sync_grid_scales(Some((
                                            grid_scale,
                                            skip,
                                            &held_table,
                                        ))) {
                                            ui.ctx().request_repaint();
                                        }
                                        draw_charts_columns_pane(
                                            ui,
                                            ColumnsPlace {
                                                first_body: egui::Rect::NOTHING,
                                                laid_min: grid_body.min,
                                                laid_clip: grid_body,
                                                pane_area: rows_body,
                                                from_x,
                                                hero_w,
                                                scroll: canvas_scroll,
                                            },
                                            charts,
                                            PaneContext {
                                                ws,
                                                mode,
                                                focused,
                                                requests: &mut requests,
                                                affordances,
                                            },
                                            CHART,
                                            GridChoices {
                                                layout: drawn_layout,
                                                scale: grid_scale,
                                                sort: grid_sort,
                                            },
                                            &columns,
                                        )
                                    };
                                    if let Some(next) =
                                        picked_sort.filter(|next| *next != grid_sort)
                                    {
                                        grid_sort = next;
                                        ui.ctx().request_repaint();
                                    }
                                    let header = pane_header_of(body, grid_body);
                                    let room =
                                        grid_trailing_room(header, grid_right, grid_size_note);
                                    let (room, q_drawn, q_clicked) = draw_quarantine_header_control(
                                        ui,
                                        room,
                                        quarantine_control.as_ref(),
                                        mode,
                                    );
                                    quarantine_drawn = q_drawn;
                                    quarantine_clicked = q_clicked;
                                    let (picked, picked_scale) = draw_grid_header_switches(
                                        ui,
                                        charts,
                                        room,
                                        drawn_layout,
                                        Some(grid_scale),
                                        mode,
                                    );
                                    if let Some(next) = picked.filter(|next| *next != grid_layout) {
                                        grid_layout = next;
                                        canvas_scroll = 0.0;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_scale.filter(|next| *next != grid_scale)
                                    {
                                        grid_scale = next;
                                        ui.ctx().request_repaint();
                                    }
                                    canvas_panes = CanvasPanes {
                                        panes: vec![CanvasPane {
                                            name: "grid",
                                            activity: crate::node_activity::NodeActivity::Grid,
                                            rect: body,
                                            header,
                                            body: grid_body,
                                        }],
                                        page: charts.doc.raster_rect,
                                        ..CanvasPanes::default()
                                    };
                                } else if has_preview && drawn_layout.is_columns() {
                                    let node_key = match &canvas_holds {
                                        CanvasHolds::View { node, .. } => node.clone(),
                                        _ => String::new(),
                                    };
                                    let open_columns =
                                        node_grid_open_columns.entry(node_key).or_default();
                                    let outcome = draw_preview_columns_pane(
                                        ui,
                                        GridPaneFrame {
                                            rect: body,
                                            title: &grid_title,
                                            head: (!grid_typed).then_some(&mut head),
                                        },
                                        charts,
                                        mode,
                                        GridViewState {
                                            choices: GridChoices {
                                                layout: drawn_layout,
                                                scale: grid_scale,
                                                sort: grid_sort,
                                            },
                                            scroll: &mut canvas_scroll,
                                            open_columns,
                                        },
                                        PreviewColumnsInput {
                                            preview_source: preview_source.as_ref(),
                                            quarantine: quarantine_control.as_ref(),
                                        },
                                        &mut requests,
                                    );
                                    canvas_panes = outcome.panes;
                                    quarantine_drawn = outcome.quarantine_badge;
                                    quarantine_clicked = outcome.quarantine_clicked;
                                    let picked = outcome.picked_layout;
                                    let picked_scale = outcome.picked_scale;
                                    let picked_sort = outcome.picked_sort;
                                    if let Some(next) = picked.filter(|next| *next != grid_layout) {
                                        grid_layout = next;
                                        canvas_scroll = 0.0;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_scale.filter(|next| *next != grid_scale)
                                    {
                                        grid_scale = next;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_sort.filter(|next| *next != grid_sort)
                                    {
                                        grid_sort = next;
                                        ui.ctx().request_repaint();
                                    }
                                } else {
                                    charts.doc.set_column_tile_height(None);
                                    charts.doc.set_min_page_height(0.0);
                                    // Use compact distribution headers while the right rail is open
                                    // beside the Grid, and full headers when the Grid has the whole
                                    // canvas with the right rail collapsed.
                                    charts.doc.grid_density = Some(if inspector_collapsed {
                                        GridDensity::Full
                                    } else {
                                        GridDensity::Compact
                                    });
                                    canvas_scroll = 0.0;
                                    let offer_switches = has_preview
                                        || (!previewed && !charts.doc.tile_columns().is_empty());
                                    let node_key = match &canvas_holds {
                                        CanvasHolds::View { node, .. } => node.clone(),
                                        _ => String::new(),
                                    };
                                    let open_columns =
                                        node_grid_open_columns.entry(node_key).or_default();
                                    let outcome = draw_canvas_grid_pane(
                                        ui,
                                        GridPaneFrame {
                                            rect: body,
                                            title: &grid_title,
                                            head: (!grid_typed).then_some(&mut head),
                                        },
                                        charts,
                                        GridContent {
                                            table: &held_table,
                                            has_preview,
                                            preview_source: preview_source.as_ref(),
                                            offer_switches,
                                            quarantine: quarantine_control.as_ref(),
                                        },
                                        PaneContext {
                                            ws,
                                            mode,
                                            focused,
                                            requests: &mut requests,
                                            affordances,
                                        },
                                        GridViewState {
                                            choices: GridChoices {
                                                layout: drawn_layout,
                                                scale: grid_scale,
                                                sort: grid_sort,
                                            },
                                            scroll: &mut side_list_scroll,
                                            open_columns,
                                        },
                                        &mut side_list_drawn,
                                    );
                                    canvas_panes = outcome.panes;
                                    quarantine_drawn = outcome.quarantine_badge;
                                    quarantine_clicked = outcome.quarantine_clicked;
                                    let picked = outcome.picked_layout;
                                    let picked_sort = outcome.picked_sort;
                                    if let Some(next) = picked.filter(|next| *next != grid_layout) {
                                        grid_layout = next;
                                        canvas_scroll = 0.0;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_sort.filter(|next| *next != grid_sort)
                                    {
                                        grid_sort = next;
                                        ui.ctx().request_repaint();
                                    }
                                }
                            } else {
                                if charts.doc.set_column_stack(false) {
                                    ui.ctx().request_repaint();
                                }
                                let mut body = ui.max_rect();
                                // A tile open as the chart: the way back to every tile,
                                // in a band above it, and the chart in what is left.
                                if let Some(file) = &open_tile_file {
                                    let band = egui::Rect::from_min_size(
                                        body.min,
                                        egui::vec2(
                                            body.width(),
                                            crate::panel_tiles::back_band_height(),
                                        ),
                                    );
                                    tile_back = crate::panel_tiles::back_band(
                                        ui,
                                        band,
                                        "\u{2190} All panels",
                                        "Back to every panel (Esc)",
                                        &crate::panel_tiles::panel_name(file),
                                        Some(&crate::panel_tiles::panel_about(file)),
                                        mode,
                                    );
                                    body.min.y = band.max.y;
                                } else if let Some(note) = &sample_note {
                                    let band = egui::Rect::from_min_size(
                                        body.min,
                                        egui::vec2(
                                            body.width(),
                                            crate::panel_tiles::back_band_height(),
                                        ),
                                    );
                                    run_in_full |= draw_sample_band(ui, band, note, mode);
                                    body.min.y = band.max.y;
                                } else if let Some(showing) = &model_in_grid {
                                    let band = egui::Rect::from_min_size(
                                        body.min,
                                        egui::vec2(
                                            body.width(),
                                            crate::panel_tiles::back_band_height(),
                                        ),
                                    );
                                    model_back = crate::panel_tiles::back_band(
                                        ui,
                                        band,
                                        "\u{2190} Model",
                                        "Back to the model (Esc)",
                                        showing,
                                        None,
                                        mode,
                                    );
                                    body.min.y = band.max.y;
                                }
                                let item = projections[projection].item;
                                // A generated dashboard is a hero beside a column, and
                                // the canvas draws it as the pane group that is. Any
                                // other document is one picture in one pane, which is
                                // what every projection but the dashboard's is.
                                let stacked = if item == CHART {
                                    charts.doc.stacked_tiles()
                                } else {
                                    None
                                };
                                // Beneath the hero the grid is half the canvas, and
                                // the single-pane path draws no grid at all. Both are
                                // written every frame rather than once,
                                // so a document that moves from one to the other
                                // cannot draw the band the previous shape wanted.
                                //
                                // Transposed there is no table under the band at all:
                                // the pane draws the columns as rows, and a density
                                // left standing would have the grid item paint a band
                                // over them on the next frame it is asked for one.
                                //
                                // And with the split closed, the hero has the canvas
                                // to itself, whichever way the grid reads.
                                let grid_here = canvas_draws_grid;
                                let transposed = grid_here && drawn_layout.is_columns();
                                if grid_here {
                                    charts.doc.grid_density = (stacked.is_some() && !transposed)
                                        .then_some(GridDensity::Compact);
                                }
                                if !(transposed && stacked.is_some()) {
                                    // …and the rows the transposed layout drew are a
                                    // record of a pane this frame is not drawing. Left
                                    // standing they would report a layout the reader
                                    // has already switched away from.
                                    charts.doc.transposed_rows.clear();
                                    charts.doc.set_column_tile_height(None);
                                }
                                if let Some(tiles) = stacked {
                                    let split = canvas_split;
                                    let rects = canvas_pane_rects(body, split);
                                    let inset = chrome::header_band_height()
                                        + 2.0 * chrome::pane_content_inset();
                                    let ((floor, reach), prepared_list) = if transposed {
                                        let pane_w = (rects.grid.width()
                                            - 2.0 * chrome::pane_content_inset())
                                        .max(1.0);
                                        let rows_room = (rects.grid.height() - inset).max(0.0);
                                        if drawn_layout == crate::app::GridLayout::List {
                                            charts.doc.set_column_tile_height(None);
                                            let columns =
                                                columns_pane_profiles(&charts.doc, 1, &held_table);
                                            let order = crate::column_order::ordered(
                                                &columns.profiles,
                                                grid_sort,
                                            );
                                            let reach = crate::column_list::list_scroll_reach(
                                                egui::vec2(pane_w, rows_room),
                                                &columns.profiles,
                                                &order,
                                                &dashboard_open_columns,
                                            );
                                            ((0.0, reach), Some((columns, order)))
                                        } else {
                                            let row_count = transposed_row_count(
                                                charts.doc.tile_columns(),
                                                &held_table,
                                                1,
                                            );
                                            let tile_h =
                                                crate::column_rows::tile_height_for_width(pane_w);
                                            charts.doc.set_column_tile_height(Some(tile_h));
                                            #[allow(clippy::cast_precision_loss)]
                                            let min_page = (tiles as f32 * tile_h).ceil();
                                            let reach = crate::column_rows::scroll_reach(
                                                pane_w, rows_room, row_count,
                                            );
                                            ((min_page, reach), None)
                                        }
                                    } else {
                                        ((0.0, 0.0), None)
                                    };
                                    charts.doc.set_min_page_height(floor);
                                    // **The wheel belongs to the pane under the
                                    // pointer, and to one of them.** Over the rows it
                                    // scrolls them, and the chart's own wheel zoom
                                    // stands down for the frame; over the hero it is
                                    // the chart's, and the rows do not move.
                                    let over_grid =
                                        transposed && ui.rect_contains_pointer(rects.grid);
                                    charts.doc.wheel_taken = over_grid;
                                    // **A gesture holding a page origin pins the
                                    // rows.** A drag reads every frame's pointer
                                    // against the origin the page was drawn at when
                                    // the button went down, so a page that moves
                                    // under it keeps resolving to the tile the press
                                    // landed on while the reader watches the picture
                                    // slide — the ink and the clause part company and
                                    // the clause is the one that gets committed. The
                                    // clamp is skipped with it: a resize mid-gesture
                                    // re-clamps to a new reach, which moves the page
                                    // for exactly the same reason a wheel does.
                                    let latched = charts.doc.gesture_latched;
                                    let wheel = if reach > 0.0 && over_grid && !latched {
                                        ui.input(|i| i.smooth_scroll_delta.y)
                                    } else {
                                        0.0
                                    };
                                    if !latched {
                                        canvas_scroll = (canvas_scroll - wheel).clamp(0.0, reach);
                                    }
                                    let table: &[brightfield_engine::ColumnProfile] = &held_table;
                                    charts.shelf.list_state =
                                        protocol.doc.model.column_list().map(|l| {
                                            crate::app::ShelfListState {
                                                channel: l.channel(),
                                                tab: l.tab(),
                                                typing: l.typing(),
                                            }
                                        });
                                    // A statement's rows on the statement form are of no
                                    // node yet, so the grid keeps its title, as the lone
                                    // grid does.
                                    let mut split_heads = split_headers
                                        .as_ref()
                                        .filter(|_| grid_here && !grid_typed)
                                        .map(|(chart, grid)| {
                                            (
                                                CanvasHeader {
                                                    header: chart,
                                                    drawn: None,
                                                },
                                                CanvasHeader {
                                                    header: grid,
                                                    drawn: None,
                                                },
                                            )
                                        });
                                    let (hero_head, grid_head) = match split_heads.as_mut() {
                                        Some((chart, grid)) => (chart, Some(grid)),
                                        None => (&mut head, None),
                                    };
                                    let (mut drawn, picked, picked_scale, picked_sort) =
                                        if transposed {
                                            draw_transposed_pane_group(
                                                ui,
                                                CanvasGroup {
                                                    body,
                                                    table,
                                                    item,
                                                    split,
                                                    head: hero_head,
                                                    grid_head,
                                                },
                                                charts,
                                                PaneContext {
                                                    ws,
                                                    mode,
                                                    focused,
                                                    requests: &mut requests,
                                                    affordances,
                                                },
                                                GridChoices {
                                                    layout: drawn_layout,
                                                    scale: grid_scale,
                                                    sort: grid_sort,
                                                },
                                                TransposedRows {
                                                    scroll: canvas_scroll,
                                                    prepared_list,
                                                    open_columns: &mut dashboard_open_columns,
                                                },
                                            )
                                        } else {
                                            let (panes, picked, picked_sort) =
                                                draw_canvas_pane_group(
                                                    ui,
                                                    CanvasGroup {
                                                        body,
                                                        table,
                                                        item,
                                                        split,
                                                        head: hero_head,
                                                        grid_head,
                                                    },
                                                    charts,
                                                    PaneContext {
                                                        ws,
                                                        mode,
                                                        focused,
                                                        requests: &mut requests,
                                                        affordances,
                                                    },
                                                    GridViewState {
                                                        choices: GridChoices {
                                                            layout: drawn_layout,
                                                            scale: grid_scale,
                                                            sort: grid_sort,
                                                        },
                                                        scroll: &mut side_list_scroll,
                                                        open_columns: &mut dashboard_open_columns,
                                                    },
                                                    &mut side_list_drawn,
                                                    grid_here,
                                                );
                                            (panes, picked, None, picked_sort)
                                        };
                                    if let Some((chart, grid)) = split_heads {
                                        drawn.headers = [chart.drawn.clone(), grid.drawn.clone()]
                                            .into_iter()
                                            .flatten()
                                            .collect();
                                        head.drawn = if grid_focused {
                                            grid.drawn
                                        } else {
                                            chart.drawn
                                        };
                                        // A press in either pane gives it focus, read
                                        // without taking the press from what is under it.
                                        pane_pressed = ui.input(|i| {
                                            use crate::node_activity::NodeActivity;
                                            let at = i
                                                .pointer
                                                .press_origin()
                                                .filter(|_| i.pointer.primary_pressed())
                                                .filter(|at| {
                                                    !dropped_row.is_some_and(|r| r.contains(*at))
                                                })?;
                                            if rects.hero.contains(at) {
                                                Some(NodeActivity::Chart)
                                            } else if rects.grid.contains(at) {
                                                Some(NodeActivity::Grid)
                                            } else {
                                                None
                                            }
                                        });
                                    }
                                    canvas_panes = drawn;
                                    // The edge between the two panes, after both of
                                    // them have drawn — see `drag_canvas_split` for
                                    // why the interaction is registered last, and why
                                    // a frame nobody dragged hands back the number it
                                    // was given.
                                    //
                                    // With the grid off the canvas there is no edge
                                    // to drag, and the split keeps its value for the
                                    // grid's return.
                                    if grid_here {
                                        canvas_split = drag_canvas_split(ui, body, split);
                                    }
                                    // The throw takes effect on the next frame, and it
                                    // takes the scroll with it: the two arrangements
                                    // scroll different panes over different pages, so
                                    // a reach carried across would start the new one
                                    // part way down.
                                    if let Some(next) = picked.filter(|next| *next != grid_layout) {
                                        grid_layout = next;
                                        canvas_scroll = 0.0;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_scale.filter(|next| *next != grid_scale)
                                    {
                                        grid_scale = next;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_sort.filter(|next| *next != grid_sort)
                                    {
                                        grid_sort = next;
                                        ui.ctx().request_repaint();
                                    }
                                } else if standalone_split && item == CHART {
                                    charts.doc.set_min_page_height(0.0);
                                    charts.doc.pane_views = None;
                                    charts.doc.wheel_taken = false;
                                    charts.doc.grid_density = Some(GridDensity::Compact);
                                    canvas_scroll = 0.0;
                                    let split = canvas_split;
                                    canvas_panes = draw_canvas_standalone_split(
                                        ui,
                                        body,
                                        charts,
                                        PaneChromeContext {
                                            pane: PaneContext {
                                                ws,
                                                mode,
                                                focused,
                                                requests: &mut requests,
                                                affordances,
                                            },
                                            headed: &headed,
                                        },
                                        item,
                                        split,
                                        &mut head,
                                    );
                                    canvas_split = drag_canvas_split(ui, body, split);
                                } else {
                                    charts.doc.set_plot_placements(wide_hero_placements_for(
                                        &charts.doc,
                                        true,
                                    ));
                                    if charts.doc.sync_grid_scales(None) {
                                        ui.ctx().request_repaint();
                                    }
                                    charts.doc.set_column_tile_height(None);
                                    charts.doc.set_min_page_height(0.0);
                                    charts.doc.pane_views = None;
                                    charts.doc.wheel_taken = false;
                                    canvas_scroll = 0.0;
                                    draw_canvas_chart_pane(
                                        ui,
                                        body,
                                        charts,
                                        PaneChromeContext {
                                            pane: PaneContext {
                                                ws,
                                                mode,
                                                focused,
                                                requests: &mut requests,
                                                affordances,
                                            },
                                            headed: &headed,
                                        },
                                        item,
                                        &mut head,
                                    );
                                }
                            }
                        },
                    );
                });
            regions.push((canvas.id, drawn.response.rect));
            let header_drawn = head.drawn;
            self.crumb_link_rect = header_drawn
                .as_ref()
                .and_then(|drawn| drawn.crumb_link)
                .map(|(rect, _)| rect);
            if header_drawn
                .as_ref()
                .and_then(|drawn| drawn.crumb_link)
                .is_some_and(|(_, clicked)| clicked)
            {
                crumb_back = true;
            }
            self.pane_header = header_drawn;
            self.quarantine_badge = quarantine_drawn;
            if let Some(target_node) = quarantine_clicked {
                self.protocol.doc.model.select_id(target_node.clone());
                self.canvas_holds = CanvasHolds::View {
                    node: target_node,
                    view: NodeView::Grid,
                };
                ctx.request_repaint();
            }
            if self.charts.doc.grid_drawn().is_some() != had_grid {
                ctx.request_repaint();
            }
            if let Some(field) = self.charts.doc.grid_foot.preview_foot_click.take() {
                self.handle_preview_foot_click(&ctx, field);
            }
            // The pane of a split a press landed in takes focus, and a canvas
            // that has left the chart's page leaves it on the chart, which is
            // where the split opens unless `split-canvas` opened it from the
            // grid.
            //
            // A frame that began on the chart's page and drew no split (the
            // split closed, the model, a statement's preview) puts focus
            // back too. Read off the frame's own start rather than the latch
            // now, because a `split-canvas` from the grid moves the latch to
            // the chart's page before its first split frame is drawn.
            if canvas_panes.headers.len() == 2 {
                if let Some(pressed) = pane_pressed {
                    self.split_focus = pressed;
                }
            } else if matches!(
                canvas_holds,
                CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. }
            ) {
                self.split_focus = crate::node_activity::NodeActivity::Chart;
            }
            if !matches!(
                self.canvas_holds,
                CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. }
            ) {
                self.split_focus = crate::node_activity::NodeActivity::Chart;
            }

            self.regions = regions;
            self.strips = strips;
            self.dashboard_open_columns = dashboard_open_columns;
            self.node_grid_open_columns = node_grid_open_columns;
            self.canvas_panes = canvas_panes;
            self.canvas_scroll = canvas_scroll;
            self.side_list_scroll = if side_list_drawn {
                side_list_scroll
            } else {
                0.0
            };
            self.take_grid_layout(grid_layout, Some(ui.ctx()));
            self.set_grid_sort(grid_sort);
            self.set_grid_scale(grid_scale);
            self.canvas_split = canvas_split;
            // …and into the arrangement the shell saves, in the same
            // sentence. A drag that moved the edge and stopped there would be
            // an edge back in the middle on the next launch, which is the
            // half of "draggable" the card is actually about. Assigning the
            // unchanged value on a quiet frame leaves the tracker clean —
            // `DirtyTracker` compares live against saved, not against the
            // fact of a write.
            self.layout.live_mut().canvas_split = canvas_split;
            if let Some(next) = picks.projection {
                self.projection = next;
            }
            // A name picked in a collapsed rail's strip reopens it. Picking a
            // pane you cannot see is a gesture with no result, and the strip
            // stays live while the rail is down precisely so it is a way back
            // in — `the_collapsed_ledger_keeps_its_selector_strip_and_reopens_from_it`.
            if let Some(next) = picks.ledger {
                self.ledger_panel = next;
                self.collapsed.remove(&arrangement::LEDGER_RAIL);
            }
            if let Some(picked) = picks.inspector {
                self.collapsed.remove(&arrangement::INSPECTOR_RAIL);
                self.set_right_rail_tab(if picked == 0 {
                    RightRailTab::Columns
                } else {
                    RightRailTab::Inspector
                });
            }
            self.explorer.state = explorer_state;
            self.explorer.rebins = explorer_rebins;
            if !inspector_collapsed {
                self.explorer.labels = rail_labels.to_vec();
            }
            // A card that asked for a picture is answered from the next
            // frame's head, which starts the read; a card waiting behind the
            // read under way is woken by its answer, so no frame is asked
            // for it.
            if self.explorer.rebins.can_start() {
                ctx.request_repaint();
            }
            // A card refused while the session was away is tried again at a
            // frame's head, so the frame after the session is put back is
            // asked for here, once.
            if self.charts.doc.take_session_put_back() && self.explorer.rebins.refuses_any() {
                ctx.request_repaint();
            }
            let explorer_action = columns_drawn.and_then(|tab| {
                self.explorer.said = tab.said;
                let action = tab.explorer.as_ref().and_then(|d| d.action.clone());
                self.explorer.drawn = tab.explorer;
                action
            });
            if let Some(action) = explorer_action {
                self.take_explorer_action(action);
                ctx.request_repaint();
            }
            if inspector_collapsed || rail_tab == RightRailTab::Columns {
                self.inspector_drawn.clear();
                self.charts.inspector_sections.begin();
            } else {
                self.inspector_drawn = inspector_sections;
            }
            if let Some(section) = inspector_toggled {
                self.toggle_inspector_section(section);
            }
            match tile_action {
                Some(TilesAction::Open(index)) => {
                    self.open_panel_with_grid(index);
                }
                Some(TilesAction::Run) => {
                    self.run_protocol(&ctx);
                }
                None => {}
            }
            match report_action {
                crate::report_view::ReportViewAction::None => {}
                crate::report_view::ReportViewAction::ExportPdf => {
                    requests.push(Request::VerbByPointer(Verb::new(EXPORT_REPORT_PDF)));
                }
                crate::report_view::ReportViewAction::RevealFile(path) => {
                    self.reveal_asset_path(&path);
                }
                crate::report_view::ReportViewAction::RunProtocol => {
                    self.run_protocol(&ctx);
                }
                crate::report_view::ReportViewAction::BackToPanels => {
                    if self.tiles.is_some() {
                        self.graph_reached_from = None;
                        self.canvas_holds = CanvasHolds::Chart;
                        self.report_view.reset(&self.report_worker);
                        ctx.request_repaint();
                    }
                }
            }
            if self.model_behind_grid() {
                if model_back || crumb_back {
                    self.back_to_model();
                }
            } else if tile_back || crumb_back {
                self.back_to_panel_tiles_with(Some(&ctx));
            }
            for id in picks.collapse {
                self.toggle_rail_collapsed(id);
            }
        }

        for action in model_actions {
            self.perform_model_action(&ctx, action);
        }
        if let Some(table) = model_table_clicked {
            self.select_source(&ctx, &table);
        }
        // A click on the Protocol's spine while a table is in the grid: back to the model, and on
        // to another table's rows when that is what was clicked. Unsaved edits in the grid hold
        // the way back, and then the click does nothing else.
        match self.protocol.doc.take_spine_ask() {
            Some(crate::protocol::SpineAsk::Model) => {
                self.back_to_model();
            }
            Some(crate::protocol::SpineAsk::Table(table)) if self.back_to_model() => {
                self.select_source(&ctx, &table);
            }
            Some(crate::protocol::SpineAsk::Table(_)) => {}
            None => {}
        }
        self.status_rail_ui(ui, status_slot, graph_on_canvas, &mut requests);
        self.controls = self.name_controls(std::mem::take(&mut bar.controls));

        // The commands chosen from a menu since the last frame, applied with
        // the frame's own requests.
        self.take_menu_verbs(&mut requests);
        // A command clicked on the ribbon's row goes the way one chosen from a menu goes.
        // The row draws an unavailable command greyed and takes no click on it.
        if let Some(longname) = ribbon_clicked {
            requests.push(Request::VerbByPointer(Verb::new(longname)));
        }
        self.apply(&ctx, graph_on_canvas, requests);
        if run_in_full {
            self.run_as_it_stands(&ctx);
        }
        // A type chosen in the Column section's retype picker: the model behind the grid
        // takes it, after the panes have drawn, as the pane's own picker's choice is taken.
        self.take_inspector_retype(&ctx);
        // A format chosen in the Column section's format drop-down: kept in the column's record, and
        // the file read again so every surface is drawn from it.
        self.take_inspector_format(&ctx);
        // Cmd+S, after the panes have drawn: the YAML editor takes the chord while its text holds
        // the keyboard, saves its buffer and raises the window's Save, applied just above, so
        // what reaches here is a press from anywhere else.
        self.save_key(&ctx);
        // What the panes' own keys performed as they drew: the editor's Save.
        self.take_pane_keys_answered();
        self.quit_key(&ctx);
        // F2, and a place field entered this frame: a rename or move reopens the Protocol, so it
        // waits until every pane has drawn.
        self.rename_key(&ctx);
        // ⌘⇧U and ⌘⇧R, which reopen the Protocol as a rename does.
        self.untrust_key(&ctx);
        self.reload_key(&ctx);
        self.browser_key(&ctx);
        self.new_protocol_key(&ctx);
        self.preferences_key(&ctx);
        // What the menus read until the next frame.
        self.menu_state.publish(self.menu_rows());
        if std::mem::take(&mut self.location_pick_requested) && self.dialogs_allowed {
            if let Some(parent) = self
                .open_protocol_dir()
                .and_then(|d| d.parent().map(PathBuf::from))
            {
                if let Some(chosen) = rfd::FileDialog::new()
                    .set_title("Move the Protocol into")
                    .set_directory(&parent)
                    .pick_folder()
                {
                    crate::ask_grant::keep(std::slice::from_ref(&chosen));
                    self.place_move = Some(Move::Relocate(chosen));
                }
            }
        }
        if let Some(to) = self.place_move.take() {
            self.move_when_granted(&ctx, to);
        }
        // New Protocol's Other… raises a system picker, after the frame and only where dialogs are
        // allowed, as Choose… does.
        if std::mem::take(&mut self.new_protocol_pick_requested) && self.dialogs_allowed {
            if let Some(chosen) = rfd::FileDialog::new()
                .set_title("Make the Protocol in")
                .set_directory(crate::protocols_dir::root())
                .pick_folder()
            {
                crate::ask_grant::keep(std::slice::from_ref(&chosen));
                self.leave(&ctx, Leaving::Make(chosen));
            }
        }
        // Preferences' Choose…, on the same terms.
        if std::mem::take(&mut self.preferences_pick_requested) && self.dialogs_allowed {
            if let Some(chosen) = rfd::FileDialog::new()
                .set_title("Use as the Protocols folder")
                .set_directory(crate::protocols_dir::root())
                .pick_folder()
            {
                crate::ask_grant::keep(std::slice::from_ref(&chosen));
                self.choose_protocols_folder(&ctx, &chosen);
            }
        }
        if let Some((id, name)) = self.door_renamed.take() {
            self.rename_door_row(&ctx, &id, &name);
        }

        // The file dialog, after the frame and outside every borrow it took:
        // it raises a window this process did not lay out, so it may not run
        // inside the layout pass. On the Mac the open panel returns at once and
        // its choice comes back on the open queue; elsewhere the picker blocks
        // until answered. A cancelled dialog is not an error and says nothing —
        // the user changed their mind.
        //
        // `dialogs_allowed` is the gate, not an afterthought: the other tiers
        // that drive this method have no user in front of them, and a modal
        // raised there hangs until something kills it. Without a dialog the
        // ask is still taken and counted, so a headless test can assert that
        // Cmd+O, the palette or the door's Open asked.
        // The export's save dialog, on the same terms as the picker below it.
        if let Some(picture) = self.picture_to_save.take() {
            if self.dialogs_allowed {
                if let Some(path) = crate::chart_picture::ask_save_path(
                    picture.dir.as_deref(),
                    &format!("{}.png", picture.stem),
                ) {
                    self.save_picture(&ctx, &picture.image, &path);
                }
            }
        }
        if let Some(rows) = self.rows_to_save.take() {
            if self.dialogs_allowed {
                let (title, filter, ext) = match rows.format {
                    crate::export::DataFormat::Xlsx => {
                        ("Save table as Excel", "Excel workbook", ["xlsx"].as_slice())
                    }
                    crate::export::DataFormat::Csv => {
                        ("Save table as CSV", "CSV file", ["csv"].as_slice())
                    }
                    crate::export::DataFormat::Parquet => (
                        "Save table as Parquet",
                        "Parquet file",
                        ["parquet"].as_slice(),
                    ),
                };
                if let Some(path) = crate::chart_picture::ask_save_file(
                    rows.dir.as_deref(),
                    &rows.file_name,
                    title,
                    filter,
                    ext,
                ) {
                    self.save_rows(&ctx, &rows.db, &rows.table, rows.format, &path);
                }
            }
        }
        if let Some(archive) = self.archive_to_save.take() {
            if self.dialogs_allowed {
                if let Some(path) = crate::chart_picture::ask_save_file(
                    Some(archive.exports_dir.as_path()),
                    &archive.file_name,
                    "Save a copy to share",
                    "Protocol archive",
                    &["zip"],
                ) {
                    self.save_protocol_archive(&ctx, &archive.dir, &path);
                }
            }
        }
        if let Some(report) = self.report_pdf_to_save.take() {
            if self.dialogs_allowed {
                if let Some(path) = crate::chart_picture::ask_save_file(
                    report.save_dir.as_deref(),
                    &report.file_name,
                    "Export report as PDF",
                    "PDF document",
                    &["pdf"],
                ) {
                    self.start_report_pdf_prepare_job(
                        &ctx,
                        report.dir,
                        report.confined,
                        report.file_name,
                        path,
                    );
                }
            }
        }
        // Taken whether or not a dialog may be raised, so an ask a headless window cannot answer
        // does not carry over to the next frame. The frame's requests are applied above this, but
        // a palette choice is applied later, in `overlay_ui` below, so an ask chosen from the
        // palette is taken by the next frame's block.
        self.picker_asked = std::mem::take(&mut self.pick_requested);
        if self.picker_asked {
            self.picker_asks += 1;
        }
        if self.picker_asked && self.dialogs_allowed {
            crate::data_file::pick(&self.open_queue, crate::open_queue::OpenRequest::of_paths);
        }
        self.trust_folder_menu_anchor = restricted_result.folder_menu_anchor;
        if restricted_result.toggle_folder_menu {
            self.trust_folder_menu_open = !self.trust_folder_menu_open;
            ctx.request_repaint();
        }
        if restricted_result.open_edition_url {
            ctx.open_url(egui::OpenUrl::new_tab(crate::edition::full_edition_url()));
        }
        if let Some(scope) = restricted_result.trust {
            self.trust_folder_menu_open = false;
            self.trust_restricted(&ctx, scope);
        }
        match missing_packs_action {
            Some(crate::asset_confirm::BannerAction::DownloadAndRun) => {
                self.download_and_run(&ctx);
            }
            Some(crate::asset_confirm::BannerAction::ManageAssets) => {
                self.open_downloaded_assets(&ctx);
            }
            Some(crate::asset_confirm::BannerAction::ConfigureAndRun) => {
                self.run_protocol(&ctx);
            }
            Some(crate::asset_confirm::BannerAction::ManageCredentials) => {
                self.open_credentials(&ctx);
            }
            None => {}
        }
        // An open held back for folders to grant, asked for now the frame is drawn.
        self.answer_grant_ask(&ctx);
        // The Protocols folder, which the managed edition's first launch and New Protocol ask for.
        self.answer_protocols_folder_ask(&ctx);
        // A saved Protocol picked off the door. No dialog and no gate: the path
        // came off a row this build already decided it can reopen, so unlike
        // the picker above this runs on every tier.
        if let Some((path, how)) = self.door_open_protocol.take() {
            // A second click on the row of a Protocol already opening is the same click.
            if self.opening_protocol() != Some(path.as_str()) {
                self.open_protocol_path_then(
                    &ctx,
                    &path,
                    ProtocolOpenTelemetry::User(how),
                    Some(AfterOpen::Nothing),
                );
            }
        }
        if graph_on_canvas && bar.toggle_flow {
            self.protocol.doc.model.toggle_flow();
            self.protocol.doc.canvas.invalidate();
        }
        // Run and the activity area are answered here, after the regions have drawn, for the
        // reason the band returns what was asked of it rather than doing it.
        if bar.run {
            let dispatch = self.dispatch_context();
            if self.run_protocol(&ctx) {
                self.teach_for_verb(&ctx, RUN_PROTOCOL, dispatch);
            }
        }
        // The Share button opens the menu, and closes it when it is open: a press on the anchor
        // is the button's to answer, not the menu's to dismiss.
        if bar.share {
            if matches!(self.overlay, Some(Overlay::ShareMenu(_))) {
                self.overlay = None;
                self.share_menu_drawn.clear();
                ctx.request_repaint();
            } else {
                let dispatch = self.dispatch_context();
                self.open_share_menu(&ctx);
                self.teach_for_verb(&ctx, crate::share_menu::SHARE, dispatch);
            }
        }
        if bar.download_cancel {
            self.cancel_asset_download(&ctx);
        }
        if bar.activity {
            if matches!(self.activity(), Some(TitleActivity::Downloading { .. })) {
                self.open_downloaded_assets(&ctx);
            } else {
                let dispatch = self.dispatch_context();
                self.open_ledger_on(LOG);
                self.teach_for_verb(&ctx, "open-run-log", dispatch);
            }
        }
        if bar.home {
            self.leave(&ctx, Leaving::Home);
        }
        // After the panes have drawn, because the controls rail dispatches a
        // slider's queued value inside its own draw — so this frame's gesture
        // is answered in this frame's banner, not the next one's.
        self.say_interaction_fault();
        self.sync_check_banners();

        // The overlay plane, over everything the frame drew, then the two
        // notification layers over that. All three draw nothing when empty,
        // so a frame with no overlay, no banner and no toast is
        // pixel-identical to one drawn before they existed.
        self.shelf_card(&ctx, graph_on_canvas);
        self.overlay_ui(&ctx, graph_on_canvas);
        if graph_on_canvas && !door {
            self.set_active_tab();
        }
        self.trust_folder_menu_ui(&ctx, door);
        self.notifications.show(&ctx);
        self.toasts.show(&ctx);

        self.keyboard_held = ctx.memory(|m| m.focused().is_some());
        self.sweep();
        // A keep settled during this frame, by a Save or a restack, is rebound at the head of the
        // next, which is drawn whether or not another event comes.
        if self.charts.doc.shelf_keep_landed() {
            ctx.request_repaint();
        }
        if !self.telemetry_first_frame_done {
            self.telemetry_first_frame_done = true;
            self.telemetry.start_after_first_frame();
        }
    }

    /// Make the active Canvas/Steps tab in the persisted tile tree match the
    /// model's sheet flag (so `shift-S`, `Esc`, the ribbon, menus and the
    /// palette keep the restored tab in step with what the canvas draws).
    fn set_active_tab(&mut self) {
        let show_sheet = self.protocol.doc.model.show_sheet();
        let tree = self.ws_mut().tree_mut();
        let Some(canvas) = tile_of(tree, PaneKey::new(PROTOCOL_CANVAS)) else {
            return;
        };
        let Some(steps) = tile_of(tree, PaneKey::new(STEPS)) else {
            return;
        };
        let want = if show_sheet { steps } else { canvas };
        let Some(tabs_id) = tabs_holding(tree, canvas) else {
            return;
        };
        if let Some(Tile::Container(Container::Tabs(tabs))) = tree.tiles.get_mut(tabs_id) {
            tabs.set_active(want);
        }
    }

    /// Declare which panes this frame laid out, so each host can free the canvas
    /// slot of any pane that has gone.
    ///
    /// **Every pane in the window, every frame**, handed to both documents —
    /// including panes the other document owns, and including a canvas tabbed
    /// out of sight. `end_frame` frees any slot that neither presented this
    /// frame nor appears in the set it is handed, while `present` caches its
    /// texture id across frames and returns early on an unchanged key. Naming
    /// only the panes of the document on the canvas would therefore free the
    /// other's texture and leave a dangling id the instant the canvas changed
    /// hands. A superset frees nothing it should not: a document has no slot
    /// filed under another's pane key, so the extra names match nothing. The
    /// failure in the other direction is a leak, which is the safe one to be
    /// wrong in.
    fn sweep(&mut self) {
        let mut panes: BTreeSet<PaneKey> = self.ws().panes().into_iter().collect();
        // The panel tiles' rasters live in the chart document's host, each in
        // a slot of its own, and are presented only when a tile changes.
        if let Some(tiles) = &self.tiles {
            panes.extend(tiles.raster_keys());
        }
        // …and so does the model pane's diagram, and each of the four-square's
        // cells.
        if let Some(model) = &self.model {
            panes.insert(model.doc.raster_key());
        }
        if let Some(square) = &self.charts.four_square {
            panes.extend(square.raster_keys());
        }
        if self.spine_width == crate::spine::SpineWidth::Graph {
            panes.insert(crate::protocol::RAIL_GRAPH_PANE);
        }
        self.charts.doc.sweep(&panes);
        self.protocol.doc.sweep(&panes);
    }
}

impl MeridianApp {
    /// Derive the pending draft spine step from unrecorded grid-footer `where`
    /// and/or `order by` clauses, or `None` when the grid view is clean.
    fn pending_spine_step(&self) -> Option<crate::spine::PendingSpineStep> {
        if self.front_door_is_live() || !self.charts.doc.grid_view_unrecorded() {
            return None;
        }
        let condition = self.charts.doc.grid_condition_unrecorded();
        let order = self.charts.doc.grid_view().order.as_deref();
        let parent_table = self
            .charts
            .doc
            .grid_condition_held()
            .map(str::to_owned)
            .or_else(|| self.charts.doc.operation_table().map(str::to_owned))
            .or_else(|| self.protocol.doc.model.table_label().map(str::to_owned))
            .unwrap_or_default();
        crate::spine::PendingSpineStep::from_grid_view(condition, order, parent_table)
    }

    /// Derive the Grid pane header's quarantine pill (`<N> failed rows`) or
    /// back link (`← Back to <table>`) for the currently viewed table node.
    fn quarantine_header_control(
        &self,
        canvas_holds: &CanvasHolds,
        grid_typed: bool,
    ) -> Option<QuarantineHeaderControl> {
        if grid_typed {
            return None;
        }
        let CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } = canvas_holds
        else {
            return None;
        };
        let model = &self.protocol.doc.model;
        if let Some((target_node, info)) = model.quarantine_for_table(node) {
            return Some(QuarantineHeaderControl::FailedRows { target_node, info });
        }
        if let Some((target_node, parent_table)) = model.parent_of_quarantine(node) {
            return Some(QuarantineHeaderControl::BackToTable {
                target_node,
                parent_table,
            });
        }
        None
    }

    /// Poll the Report preview background worker and schedule a new render when
    /// `CanvasHolds::Report` is active and any watched file or run state changed.
    fn poll_report_preview(&mut self, ctx: &egui::Context) {
        self.report_view.poll(ctx);
        if self.front_door_is_live() || !matches!(self.canvas_holds, CanvasHolds::Report { .. }) {
            return;
        }
        let Some(dir) = self.held_protocol_dir() else {
            return;
        };
        let confined = self.restricted.is_some() || self.held_untrusted().is_some();
        let running = self.run_in_progress() || self.runs_folder(&dir);
        self.report_view.ensure_up_to_date(
            ctx,
            &self.report_worker,
            &dir,
            confined,
            self.report_view_revision,
            running,
        );
    }
}
