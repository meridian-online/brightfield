//! One frame of the window: `draw`, with the tab strip set before it renders and read back
//! after, and the panes it laid out swept.

use std::collections::BTreeSet;
use std::path::PathBuf;

use brightfield_workbench::arrangement::RegionId;
use brightfield_workbench::workspace::{tabs_holding, tile_of};
use brightfield_workbench::{arrangement, chrome, PaneKey, Request, Verb};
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
    STEPS, TESTS,
};

use super::canvas_panes::{
    canvas_head, drag_canvas_split, draw_canvas_chart_pane, draw_canvas_pane_group,
    draw_canvas_standalone_split, draw_chart_pane, draw_empty_canvas, draw_protocol_pane,
    empty_canvas_words, with_canvas_banner, CanvasGroup, CanvasHeader, PaneChromeContext,
    PaneContext, StandaloneSplit,
};
use super::grid_pane::{
    draw_sample_band, draw_unheld_pane, hero_placements_for, HeaderButtons, HeaderButtonsDrawn,
    NewChartHeaderControl, QuarantineBadgeDrawn, QuarantineHeaderControl, StepBackHeaderControl,
    UnheldGrid, UnheldNode,
};
use super::{
    band_extent, canvas_occupants, canvas_pane_rects, display_name, door_empty_navigator,
    draw_canvas_grid_pane, draw_inspector_sections, draw_model_navigator_rail, draw_model_pane,
    explorer_rail, is_keyboard_event, navigator_panel, node_move, pane_labels, panel_id,
    preview_run, rail_collapse, rail_collapsed, rail_default, rail_frame_at, rail_min,
    region_panes, request_paths, ribbon_overflow_menu_ui, ribbon_row_ui, AfterOpen, CanvasHolds,
    CanvasPanes, GridContent, GridPaneFrame, InlineRestrictedResult, InspectorDocs, Leaving,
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
            if !self.charts.doc.shelf_page_loading() && !self.panel_tile_opening() {
                self.charts
                    .doc
                    .activity
                    .end(brightfield_workbench::activity::Activity::EngineQuery);
            }
        }
        // An open that waited for the frame before this one to draw what it is fetching: that
        // frame has been presented, so the open runs now.
        if let Some(pending) = self.pending_open.take() {
            match pending {
                super::open::PendingOpen::Paths { paths, how } => {
                    self.telemetry_open_how = how;
                    self.open_paths_now(&ctx, &paths);
                }
                super::open::PendingOpen::Selected {
                    paths,
                    joins,
                    name_as,
                    how,
                } => {
                    self.telemetry_open_how = how;
                    self.open_selected_now(&ctx, paths, joins, name_as);
                }
            }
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
        ) && !matches!(
            &self.overlay,
            Some(Overlay::SourcesBrowser(open)) if open.sheet.browser.picked_folder().is_some()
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
            && !matches!(
                &self.overlay,
                Some(Overlay::SourcesBrowser(open)) if open.sheet.browser.picked_folder().is_some()
            )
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
                        "Could not read the Protocols folder setting",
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
        // Any background `arc test` run that finished since the last frame.
        self.poll_tests(&ctx);
        // Keep the Tests pane's declared list and shared Run-tests availability in sync.
        self.sync_protocol_tests();
        // A run held back for its packs, and the open's check of them, for the same reason: a
        // run they let go starts on this frame.
        self.poll_asset_runs(&ctx);
        self.poll_downloaded_assets(&ctx);
        self.poll_reference_joins(&ctx);
        self.check_assets_on_open(&ctx);
        // The secrets the Protocol it holds needs and nothing supplies, read in-process for the
        // canvas banner, any held run waiting on its secrets check or sheet, and the cached
        // runnable-secrets check for the model pane's Run availability.
        self.check_secrets_on_open();
        self.poll_secret_runs(&ctx);
        self.check_model_run_secrets(&ctx);
        // A preview of a node no run reached, for the same reason.
        self.poll_node_preview(&ctx);
        // Live SQL editor preview replies for `StepPane`.
        self.poll_step_preview(&ctx);
        // Background read-only DuckDB DESCRIBE/EXPLAIN measurements for expanded CTEs.
        self.poll_cte_measurements(&ctx);
        // A close that waited for those runs, now they have landed.
        self.take_back_once_runs_land(&ctx);
        self.close_when_runs_land(&ctx);
        // A panel tile opened on a worker thread, before the gallery or chart
        // pane is laid out so the loaded tile draws on the frame it lands.
        self.poll_panel_tile_open(&ctx);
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
        self.recount_typed_step_in_front(&ctx);
        // Background Join Profile and diagnostic sub-grid reads, plus Spine
        // warning marks for committed join steps.
        self.poll_join_workbench(&ctx);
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
        self.join_workbench.begin_frame();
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
        self.settle_canvas_behind_step(&ctx);
        self.follow_the_canvas(&ctx);
        self.reconcile_canvas_holds();
        self.settle_pending_foot_ask(&ctx);
        self.protocol.doc.canvas_holds = self.canvas_holds.clone();
        self.protocol.doc.returns_to = self.graph_reached_from.clone();
        self.protocol.doc.bare_chart = self.bare_chart();
        // The outline's rows carry the columns of a step's preview while the
        // grid shows one over a table the window does not hold.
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
        // New chart's button and the spine's chip read one control a frame.
        let new_chart_control = self.new_chart_header_control();
        self.protocol.doc.new_chart_offer = new_chart_control
            .as_ref()
            .map(NewChartHeaderControl::tooltip);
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
        self.protocol.doc.compact_chip = None;
        self.protocol.doc.expand_all_chip = None;
        self.protocol.doc.new_chart_chip = None;
        self.protocol.doc.spine_body = None;
        self.protocol.doc.filter_bar_drawn = None;
        self.protocol.doc.spine_filter_drawn = None;
        self.charts.shelf.opened_this_frame = false;
        self.charts.shelf.can_add_layer = self.can_add_layer();
        self.charts.shelf.held_label = self.held_label().map(str::to_string);
        self.protocol.doc.thin_marks.clear();
        self.protocol.doc.rail_graph_nodes.clear();
        self.protocol.doc.rail_graph_drawers.clear();
        self.protocol.doc.rail_graph_rect = None;
        self.protocol.doc.graph_pending_strip = None;
        self.protocol.doc.spine_width = self.spine_width;
        self.protocol.doc.pending_steps = self.pending_spine_steps();
        self.protocol.doc.dirty_steps = self.dirty_step_sql_names();
        // …and the canvas's record of the chips and drawers it drew, for the same reason.
        self.protocol.doc.canvas_chips.clear();
        self.protocol.doc.canvas_drawers.clear();
        self.protocol.doc.last_flow_dots_drawn = 0;
        self.protocol.doc.last_ambient_segments_drawn = 0;
        self.protocol.doc.last_motion_requested_repaint = false;
        self.protocol.doc.ambient_field = self.ambient_field;
        self.protocol.doc.reduce_motion = self.effective_reduce_motion();
        self.protocol.doc.window_focused =
            ctx.input(|i| i.focused && i.viewport().focused.unwrap_or(true));
        // …and the chart pane's record of its controls and the grid pane's two
        // switches, which a frame with the graph or the front door on the
        // canvas does not draw.
        self.charts.doc.begin_controls_frame();
        // …and the canvas's pane header, which a frame with the front door,
        // the graph or the tiles on the canvas does not draw.
        self.pane_header = None;
        self.crumb_link_rect = None;
        self.quarantine_badge = None;
        self.header_buttons_drawn = HeaderButtonsDrawn::default();
        self.run_changes_drawn = None;

        // A native folder-grant or Protocols-folder sheet is strictly window-modal: while one is
        // active, suppress pointer and keyboard input before any hover read, shortcut handler, or
        // Welcome/workspace widget can act on it. On macOS AppKit also blocks the host window via
        // `beginSheetModalForWindow:completionHandler:`; gating input here prevents clicks queued
        // during transitions or synthetic pointer hits from passing through to the view behind it.
        if self.folder_panel_active() {
            ctx.input_mut(|i| {
                i.events.clear();
                i.pointer = Default::default();
                i.modifiers = Default::default();
            });
        }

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
                .filter(|at| {
                    !self.ribbon_dropdown_rect.is_some_and(|r| r.contains(*at))
                        && !self
                            .ribbon_overflow_menu_rect
                            .is_some_and(|r| r.contains(*at))
                })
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
        // An open ribbon overflow menu closes on Esc before the dropped row or
        // any lower handler sees it.
        if self.ribbon_overflow_tab.is_some()
            && self.overlay.is_none()
            && !menus_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.ribbon_overflow_tab = None;
            ctx.request_repaint();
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
            self.ribbon_overflow_tab = None;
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
        self.change_keys(&ctx, graph_on_canvas);
        self.shelf_keys(&ctx, graph_on_canvas);
        // Stepwise Escape unwind for the compact Spine filter strip when a
        // non-Graph view holds the canvas: first press clears and blurs the
        // Spine search field while keeping active chips; second press clears
        // active chips (`spine_filter_search_escape_unwinds_query_then_chips`).
        if !graph_on_canvas
            && !self.front_door_is_live()
            && self.overlay.is_none()
            && !menus_open
            && self.protocol.doc.model.spine_filter_open
            && (self.protocol.doc.model.filter_search_focused
                || (self
                    .focused_pane()
                    .is_some_and(|k| k.item == crate::protocol::OUTLINE)
                    && self.protocol.doc.model.has_active_filter()))
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            let _ = self.protocol.doc.model.escape_step();
            let search_id = crate::protocol::spine_filter_search_id();
            if ctx.memory(|m| m.has_focus(search_id)) {
                ctx.memory_mut(|m| m.surrender_focus(search_id));
            }
            ctx.request_repaint();
        }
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
        self.step_back_key(&ctx);
        self.rename_chart_key(&ctx);
        self.add_to_dashboard_key(&ctx);
        self.paste_table_key(&ctx);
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
        // The marks of the table in front, for the keys and the draw after them.
        self.sync_marks(&ctx);
        // `A` where it opens the sources browser, ahead of the grid's keys, whose Append rows
        // has the same key once there is a second table to append.
        self.browser_key(&ctx);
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
        //
        // Nor while a field beside the graph holds the keyboard, or held it as
        // the frame began: egui lets go of a field on Esc before this runs,
        // and that Esc is the field's
        // (`a_key_typed_in_the_condition_field_is_not_the_graphs` in
        // `tests/filter_condition_edit.rs`). The graph's own search field is
        // the exception: the grammar takes the Esc that leaves it
        // (`slash_focuses_protocol_filter_search_and_escape_blurs` in
        // `tests/overlay_wiring.rs`).
        if graph_on_canvas && !door {
            let typing = (self.keyboard_held || ctx.egui_wants_keyboard_input())
                && !self.protocol.doc.model.filter_search_focused;
            let versions_holding = self.versions_hold && self.versions_are_shown();
            if self.overlay.is_none() && !typing && !versions_holding {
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
        if !self.graph_filter_header_visible() {
            if !self.protocol.doc.model.spine_filter_open {
                self.protocol.doc.model.filter_search_focused = false;
            }
            let search_id = crate::protocol::graph_filter_search_id();
            if ctx.memory(|m| m.has_focus(search_id)) {
                ctx.memory_mut(|m| m.surrender_focus(search_id));
            }
        }

        // Only the document on the canvas rasters. The other one's texture is
        // not freed — see `sweep`. When the canvas shows Grid alone, the
        // Column Explorer's mini-map card (if expanded) composes and rasters
        // `HERO_PLOT` once at mini-card dimensions inside `INSPECTOR_RAIL`.
        if graph_on_canvas {
            self.protocol.doc.overlay_open = self.overlay.is_some();
            self.protocol.doc.present(ctx.pixels_per_point(), mode);
        } else if canvas_holds.view() != Some(NodeView::Grid) {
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
        self.explorer.mini_map_drawn = None;
        self.explorer.said = None;
        // Cleared once per frame rather than per `PaneChrome`: several regions
        // build one each, and clearing on construction meant the last one wiped
        // what the earlier ones recorded.
        self.affordances.clear();
        // …and the pane group, for the same reason: a frame that draws the
        // front door draws no canvas panes, and a rect left standing from the
        // last frame would answer a test about a pane that is not there.
        self.canvas_panes = CanvasPanes::default();

        // Refresh the model pane's spine before the title band draws so `filled_button()` reads
        // this frame's step marks rather than the previous frame's (for example after a key
        // handler invalidated the spine or a manifest edit landed on disk). On an unchanged
        // frame this is a cache hit against the build `sync_places` already checked.
        if !door {
            if let Some(model) = self.model.as_mut() {
                let _ = model.spine(&mut self.protocol.doc.model.fold_state, &[]);
            }
        }
        let filled_for_title = self.filled_button();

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
            .show_separator_line(false)
            .frame(chrome::region_frame(title.frame, mode))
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
        self.name_rect = bar.name_rect;
        // A press on the name is F2 by the pointer: it opens the fields with the name's to type in.
        if bar.name_clicked {
            self.open_place_field(super::PlaceField::Name);
            ctx.request_repaint();
        }
        self.activity_rect = bar.activity_rect;
        self.ribbon_tab_rects = std::mem::take(&mut bar.tab_rects);
        self.ribbon_tabs_cut = bar.tabs_cut;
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
        self.ribbon_overflow_rect = None;
        self.ribbon_overflow_menu_rect = None;
        self.ribbon_icon_only_count = 0;
        let mut ribbon_clicked: Option<&'static str> = None;
        // Where a row dropped from a collapsed ribbon lies over the canvas this frame: a press
        // there is the row's, and gives no canvas pane focus.
        let mut dropped_row: Option<egui::Rect> = None;
        let mut overflow_menu_rect: Option<egui::Rect> = None;
        let mut pointed_reason: Option<(egui::Rect, String, Option<String>)> = None;
        if door || self.overlay.is_some() {
            self.ribbon_overflow_tab = None;
        }
        if door {
            // The front door draws no ribbon, so a row dropped before the window came here does
            // not wait to fall over the next Protocol.
            self.ribbon.close_dropdown();
        }
        let mut overflow_anchor: Option<egui::Rect> = None;
        let mut overflow_views: Vec<Vec<crate::ribbon::CommandView>> = Vec::new();
        let mut overflow_toggled = false;
        if !door && !self.ribbon.collapsed {
            let ribbon_band = plan.expect_region(arrangement::RIBBON_BAND);
            let views = self.ribbon_views_here(&self.ribbon_groups());
            let mut row = RibbonRowDrawn::default();
            let drawn = Panel::top(panel_id(ribbon_band, "open"))
                .resizable(false)
                .exact_size(band_extent(ribbon_band))
                .show_separator_line(false)
                // The row fills the band's whole height and width with its own fill and
                // rule, so the region's frame gives it the frame tone and none of the margin
                // a rail leaves round its sheet, which would push the row past the band.
                .frame(
                    chrome::region_frame(ribbon_band.frame, mode).inner_margin(egui::Margin::ZERO),
                )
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
            self.ribbon_icon_only_count = row.icon_only_count;
            if let Some((label, rect, clicked)) = row.overflow_button {
                bar.controls
                    .push(chrome::NamedControl::labelled(rect, label));
                self.ribbon_overflow_rect = Some(rect);
                overflow_anchor = Some(rect);
                overflow_toggled = clicked;
            }
            overflow_views = row.overflow_views;
            ribbon_clicked = row.clicked;
            pointed_reason = row.pointed;
        } else if !door && self.ribbon.dropdown {
            let row = self.ribbon_dropdown(&ctx, title_rect, &mut bar.controls);
            self.ribbon_icon_only_count = row.icon_only_count;
            if let Some((label, rect, clicked)) = row.overflow_button {
                bar.controls
                    .push(chrome::NamedControl::labelled(rect, label));
                self.ribbon_overflow_rect = Some(rect);
                overflow_anchor = Some(rect);
                overflow_toggled = clicked;
            }
            overflow_views = row.overflow_views;
            ribbon_clicked = row.clicked;
            pointed_reason = row.pointed;
            dropped_row = Some(row.band);
        } else {
            self.ribbon_overflow_tab = None;
        }
        if overflow_views.is_empty() || overflow_anchor.is_none() {
            self.ribbon_overflow_tab = None;
        } else if overflow_toggled {
            if self.ribbon_overflow_tab == Some(self.ribbon.selected) {
                self.ribbon_overflow_tab = None;
            } else {
                self.ribbon_overflow_tab = Some(self.ribbon.selected);
            }
            ctx.request_repaint();
        }
        if self.ribbon_overflow_tab == Some(self.ribbon.selected) {
            if let Some(anchor) = overflow_anchor {
                let menu = ribbon_overflow_menu_ui(&ctx, anchor, &overflow_views);
                overflow_menu_rect = Some(menu.menu_rect);
                if menu.pointed.is_some() {
                    pointed_reason = menu.pointed;
                }
                if let Some(verb) = menu.clicked {
                    ribbon_clicked = Some(verb);
                    self.ribbon_overflow_tab = None;
                    self.ribbon.close_dropdown();
                    ctx.request_repaint();
                } else if menu.dismissed && !overflow_toggled {
                    self.ribbon_overflow_tab = None;
                    ctx.request_repaint();
                }
            }
        }
        self.ribbon_dropdown_rect = dropped_row;
        self.ribbon_overflow_menu_rect = overflow_menu_rect;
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
        // The table or step whose row on the navigator rail was clicked beside the model pane.
        let mut model_row_clicked: Option<crate::protocol::SpineAsk> = None;
        self.empty_canvas_said = None;
        self.unheld_grid_said = None;
        // While a table's rows are in the grid with the model waiting behind, the navigator rail
        // still lists the Protocol's spine, held by the model pane, with the table or step currently
        // shown on the canvas marked (including a derived step table moved to after Run).
        self.protocol.doc.spine_override = if self.model_behind_grid() {
            let canvas_table = match self.canvas_holds() {
                CanvasHolds::View {
                    node,
                    view: NodeView::Grid,
                } => self.protocol.doc.model.label_of(node).map(str::to_string),
                _ => None,
            };
            let selected_step = match self.canvas_holds() {
                CanvasHolds::Step { step } => Some(step.clone()),
                _ => None,
            };
            let reveal_tables: Vec<String> = self
                .protocol
                .doc
                .spine_pick
                .as_ref()
                .map(|pick| {
                    std::iter::once(pick.in_front.clone())
                        .chain(pick.candidates.iter().map(|(name, _)| name.clone()))
                        .collect()
                })
                .unwrap_or_default();
            let fold_state = &mut self.protocol.doc.model.fold_state;
            self.model.as_mut().and_then(|model| {
                let grid_table = model.grid_table.clone()?;
                let held = model.spine(fold_state, &reveal_tables);
                let selected_table = canvas_table
                    .as_deref()
                    .and_then(|label| {
                        held.all_tables
                            .iter()
                            .find(|t| t.eq_ignore_ascii_case(label))
                            .map(String::as_str)
                    })
                    .map_or(grid_table, str::to_string);
                Some(Box::new(crate::protocol::SpineOverride {
                    spine: held.spine.clone(),
                    caption: held.caption.clone(),
                    selected_table: selected_step.is_none().then_some(selected_table),
                    selected_step,
                    tables: held.tables.clone(),
                    graph: held.graph.clone(),
                    statuses: held.statuses.clone(),
                    marks: held.marks.clone(),
                    row_counts: held.row_counts.clone(),
                    warning_badges: held.warning_badges.clone(),
                    compact_fold: held.compact_fold.clone(),
                    expand_all_fold: held.expand_all_fold.clone(),
                    thin_spine: held.thin_spine.clone(),
                    thin_tables: held.thin_tables.clone(),
                }))
            })
        } else {
            None
        };
        if self.filled_button() != filled_for_title {
            ctx.request_repaint();
        }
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
                .show_separator_line(false)
                .frame(chrome::region_frame(status.frame, mode))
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
                // The banner's Run button reads what every other Run route reads.
                let refused = match self.availability_of(RUN_PROTOCOL) {
                    Some(brightfield_keys::Availability::Missing(reason)) => Some(reason),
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
        let run_changes = self
            .run_changes()
            .cloned()
            .map(|changes| (self.run_changes_note(&changes), changes));
        let mut run_changes_drawn = None;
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
            let navigator_widget = super::rails::door_navigator_panel(navigator, spine_width);
            let mut door_strip = None;
            let drawn = navigator_widget
                .frame(rail_frame_at(
                    navigator,
                    navigator_collapsed,
                    chrome::WindowSides::LEFT.at_the_foot(),
                    mode,
                ))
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
                    chrome::sheet(ui.painter(), ui.max_rect(), mode);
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
            // declares, stands on a sheet as any content does, and adds the
            // padding a region leaves around an occupant that brings no
            // padding itself: a pane brings `chrome::pane_content_inset`, the
            // door's cards are drawn straight onto the sheet. Its sides take
            // the door's own narrower padding, so that the row of cards
            // stands on one row of the default window. No rail stands
            // at the door's right and no status band below it, so its sheet
            // meets the window's edge on both sides. Recording it is what puts this branch
            // inside the same cover every other window is held to: a band
            // added here takes its height out of the door exactly as it would
            // out of a chart, and
            // `the_declared_regions_account_for_the_whole_window` reads that
            // off this frame like any other.
            let door_frame = chrome::region_frame(canvas.frame, mode).inner_margin(
                chrome::sheet_margin(chrome::WindowSides::RIGHT.at_the_foot()),
            );
            self.inspector_drawn.clear();
            self.charts.inspector_sections.begin();
            let drawn = CentralPanel::default().frame(door_frame).show(ui, |ui| {
                let sheet = ui.max_rect();
                chrome::sheet(ui.painter(), sheet, mode);
                let padded = sheet.shrink2(egui::vec2(
                    super::front_door::DOOR_SIDE_PADDING,
                    chrome::view_padding(),
                ));
                ui.scope_builder(egui::UiBuilder::new().max_rect(padded), |ui| {
                    self.front_door_ui(ui, &mut requests);
                });
            });
            self.regions.push((canvas.id, drawn.response.rect));
        } else if self.model.as_deref().is_some_and(super::ModelDoc::shown) {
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
            self.door_telemetry_rects = None;
            let show_model_join_wb = self.sync_model_join_workbench(&ctx);
            let (model_join_left_cols, model_join_right_cols) = if show_model_join_wb {
                self.join_workbench
                    .state
                    .as_ref()
                    .map(|s| {
                        (
                            s.left_table.clone(),
                            s.right_table.clone(),
                            s.clauses.clone(),
                        )
                    })
                    .map(|(l, r, c)| self.join_workbench_table_columns(&l, &r, &c))
                    .unwrap_or_default()
            } else {
                (Vec::new(), Vec::new())
            };
            // ---- the navigator rail beside the pane: the Protocol's spine, with the model's
            // step marked as the one the canvas shows. It is drawn before the canvas, under the
            // ids and sizes the dock's navigator takes, so the rail keeps its width and its
            // collapsed state from one arrangement to the other.
            let navigator = plan.expect_region(arrangement::NAVIGATOR_RAIL);
            let spine_width = self.spine_width;
            let adding = self.model.as_ref().is_some_and(|m| {
                self.adding_to(&m.doc.protocol.dir)
                    || self.reference_joins.preview_runs_in(&m.doc.protocol.dir)
            });
            let model_ref_suggestions = {
                let target = self.model.as_ref().and_then(|m| {
                    let brightfield_render::model_scene::Selection::Dataset(name) =
                        m.doc.focus.selected.as_ref()?
                    else {
                        return None;
                    };
                    let ds = m
                        .doc
                        .model
                        .datasets
                        .iter()
                        .find(|d| d.name == *name)?
                        .clone();
                    Some((m.doc.protocol.dir.clone(), ds))
                });
                match target {
                    Some((dir, ds)) => self.reference_suggestions_for_model_table(&ctx, &dir, &ds),
                    None => crate::reference_joins::TableReferenceSuggestions::default(),
                }
            };
            let model = self.model.as_mut().expect("checked shown above");
            model.doc.set_reference_joins(model_ref_suggestions);
            model.doc.suppress_join_inspector = true;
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

            let mut model_join_actions = Vec::new();
            let mut model_drop_choice = None;
            let mut model_silver_ran = false;
            let join_wb = &mut self.join_workbench;
            let drawn = CentralPanel::default()
                .frame(
                    chrome::region_frame(canvas.frame, mode)
                        .inner_margin(chrome::sheet_margin(chrome::WindowSides::RIGHT)),
                )
                .show(ui, |ui| {
                    with_canvas_banner(
                        ui,
                        canvas_restricted.as_ref(),
                        canvas_missing_packs.as_ref(),
                        &mut restricted_result,
                        &mut missing_packs_action,
                        |ui| {
                            // One sheet under the pane and the join workbench
                            // that can stand below it.
                            chrome::sheet(ui.painter(), ui.max_rect(), mode);
                            if show_model_join_wb {
                                let full = ui.max_rect();
                                let base_h = join_wb.state.as_ref().map_or(0.0, |s| {
                                    if s.expanded {
                                        s.expanded_height(full.height() * 0.55)
                                    } else {
                                        crate::join_profile_ui::COLLAPSED_STRIP_HEIGHT
                                    }
                                });
                                let extra_h = if join_wb.pending_drop_confirm.is_some() {
                                    40.0
                                } else {
                                    0.0
                                };
                                let wb_h = (base_h + extra_h).min(full.height());
                                let split_y = (full.max.y - wb_h).max(full.min.y + 80.0);
                                let top_rect = egui::Rect::from_min_max(
                                    full.min,
                                    egui::pos2(full.max.x, split_y),
                                );
                                let bottom_rect = egui::Rect::from_min_max(
                                    egui::pos2(full.min.x, split_y),
                                    full.max,
                                );
                                let mut top_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(top_rect)
                                        .layout(egui::Layout::top_down(egui::Align::Min)),
                                );
                                top_ui.shrink_clip_rect(top_rect);
                                model_silver_ran |= draw_model_pane(
                                    &mut top_ui,
                                    model,
                                    mode,
                                    adding,
                                    &mut requests,
                                );

                                let mut bottom_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(bottom_rect)
                                        .layout(egui::Layout::top_down(egui::Align::Min)),
                                );
                                bottom_ui.shrink_clip_rect(bottom_rect);
                                if let Some(confirm) = join_wb.pending_drop_confirm.as_ref() {
                                    model_drop_choice =
                                        super::join_workbench::draw_drop_confirm_bar(
                                            &mut bottom_ui,
                                            confirm,
                                            mode,
                                        );
                                }
                                if let (Some(state), Some(mode_ctx)) =
                                    (join_wb.state.as_mut(), join_wb.mode.as_ref())
                                {
                                    let (actions, wb_drawn) = if state.expanded {
                                        crate::join_profile_ui::draw_workbench(
                                            &mut bottom_ui,
                                            state,
                                            mode_ctx,
                                            &model_join_left_cols,
                                            &model_join_right_cols,
                                            mode,
                                        )
                                    } else {
                                        crate::join_profile_ui::draw_collapsed_strip(
                                            &mut bottom_ui,
                                            state,
                                            mode,
                                        )
                                    };
                                    model_join_actions = actions;
                                    join_wb.drawn = Some(wb_drawn);
                                }
                            } else {
                                model_silver_ran =
                                    draw_model_pane(ui, model, mode, adding, &mut requests);
                            }
                        },
                    );
                });
            self.regions.push((canvas.id, drawn.response.rect));
            model_actions = model.doc.take_actions();
            model_row_clicked = rail_clicked;
            if model_silver_ran {
                self.refresh_model_possible_copies();
            }
            if self.filled_button() != filled_for_title {
                ctx.request_repaint();
            }
            if let Some(id) = rail_collapse_toggled {
                self.toggle_rail_collapsed(id);
            }
            if !model_join_actions.is_empty() || model_drop_choice.is_some() {
                self.apply_model_join_actions(&ctx, model_join_actions, model_drop_choice);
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
            self.door_telemetry_rects = None;
            let said = empty_canvas_words(&name);
            let mut add = false;
            let drawn = CentralPanel::default()
                .frame(
                    chrome::region_frame(canvas.frame, mode)
                        .inner_margin(chrome::sheet_margin(chrome::WindowSides::BOTH)),
                )
                .show(ui, |ui| {
                    chrome::sheet(ui.painter(), ui.max_rect(), mode);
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
            self.door_telemetry_rects = None;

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
            let verbs = self.column_verb_commands();
            self.charts.inspector_commands.set(verbs);
            self.close_stale_retype();
            self.declare_format_offer();
            let held_ref_joins = self.declare_column_reference_joins(&ctx);
            let crumbs = self.crumb_line();
            let mut crumb_back = false;
            let node_header = self.canvas_header();
            let graph_counts = self.header_counts();

            let ledger = plan.expect_region(arrangement::LEDGER_RAIL);
            let navigator = plan.expect_region(arrangement::NAVIGATOR_RAIL);
            let inspector = plan.expect_region(arrangement::INSPECTOR_RAIL);
            let ledger_panes = region_panes(ledger);
            let navigator_panes = region_panes(navigator);
            let (projections, graph) = canvas_occupants(canvas);

            let projection = self.projection.min(projections.len() - 1);
            let ledger_panel = self.ledger_panel.min(ledger_panes.len() - 1);

            // An ask that has ended puts the rail back here, before the
            // collapse below is read, so this frame draws the rail as it is.
            self.sync_operation(ui.ctx());
            // Read before the borrows below take this app apart field by
            // field, so each rail's block has a plain `bool` rather than a
            // second borrow of `self`.
            // Before the rail's state is read, which this can put back.
            self.end_change_off_the_chart();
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
            // The console's key, named on the hover of the control that
            // closes it, where the key acts now. The strip draws no key. Run
            // is the title band's, so the strip carries no action.
            let console_keycap = matches!(
                self.availability_of(TOGGLE_CONSOLE),
                Some(brightfield_keys::Availability::Available)
            )
            .then(|| self.keycap_of(TOGGLE_CONSOLE))
            .flatten();
            let ledger_trailing = chrome::Trailing {
                summary: ledger_summary.as_deref(),
                keycap: None,
                action: None,
            };
            let ledger_labels = self.pane_titles(ledger_panes);
            let navigator_labels = self.pane_titles(navigator_panes);
            let navigator_stub_name = navigator_labels
                .first()
                .cloned()
                .unwrap_or_else(|| NAVIGATOR_DOOR_NAME.to_string());
            // The right rail's tab, chosen against what the canvas holds now,
            // before anything below reads which tab is shown.
            let tab_seen = self.tab_seen_now();
            let grid_drawn = tab_seen.grid;
            self.explorer
                .follow(tab_seen, self.rail_before_ask.is_some());
            let rail_tab = self.explorer.tab;
            // The rows a condition keeps are profiled for the grid's header
            // band and the Columns tab, so only while one of them is drawn,
            // by the tab this frame shows.
            let figures_drawn =
                grid_drawn || (!inspector_collapsed && rail_tab == RightRailTab::Columns);
            self.follow_grid_condition(ui.ctx(), figures_drawn);
            self.sync_manifest_facts(!inspector_collapsed && rail_tab == RightRailTab::Inspector);
            self.charts.doc.protocol_confined =
                self.restricted.is_some() || self.held_untrusted().is_some();
            self.sync_change(ui.ctx(), mode);
            // The inspector's sections, chosen from what the window holds and
            // read here, before the borrows below take the documents apart.
            let inspector_sections = {
                let doc = &self.charts.doc;
                let operation = doc.operation_in_hand().is_some()
                    || doc.making().is_some_and(|making| {
                        making.form().is_some() && making.spec.long_name != "join-tables"
                    })
                    || doc.making_check().is_some()
                    || doc.making_command().is_some()
                    || doc.making_by_example().is_some()
                    || doc.making_operator().is_some()
                    || doc.making_settings().is_some();
                let picked_step = self.protocol.doc.model.picked_step().cloned();
                if picked_step != self.last_picked_step {
                    if picked_step.is_some() && !operation {
                        self.inspector_open
                            .insert(crate::inspector::Section::Step, true);
                        for section in [
                            crate::inspector::Section::Change,
                            crate::inspector::Section::Column,
                            crate::inspector::Section::Reads,
                            crate::inspector::Section::Parameters,
                        ] {
                            self.inspector_open.insert(section, false);
                        }
                    }
                    self.last_picked_step = picked_step;
                }
                let on_sink = self
                    .canvas_holds
                    .node()
                    .and_then(|node| self.protocol.doc.model.exporting_step(node))
                    .is_some();
                let on_graph_or_step = matches!(
                    self.canvas_holds,
                    CanvasHolds::Graph | CanvasHolds::Step { .. }
                ) || on_sink;
                let selection = crate::inspector::InspectorSelection {
                    operation,
                    change: self.charts.change.is_some() && !on_graph_or_step,
                    column: (doc.selected_column().is_some()
                        || self.charts.inspector_inspected.get().is_some())
                        && !on_graph_or_step,
                    chart: !doc.is_empty() && !on_graph_or_step,
                    run_parameters: !self.protocol.doc.run_params.is_empty(),
                };
                crate::inspector::sections_open(
                    &crate::inspector::sections_for(&selection),
                    &self.inspector_open,
                )
            };
            let change_in_view = !inspector_collapsed
                && rail_tab == RightRailTab::Inspector
                && inspector_sections.contains(&(crate::inspector::Section::Change, true));
            self.change_in_view(ui.ctx(), change_in_view);
            let step_section_open = !inspector_collapsed
                && rail_tab == RightRailTab::Inspector
                && inspector_sections
                    .iter()
                    .any(|(section, open)| *section == crate::inspector::Section::Step && *open);
            self.sync_step_values(
                ui.ctx(),
                step_section_open || self.showing_op_step_in_step_pane(),
            );
            self.protocol.doc.edit_step_refusal = self.edit_step_refusal();
            self.protocol.doc.editable_sinks = self.editable_sink_steps();
            let sink_dir = self.step_values_dir();
            let inspected_is_source = self.protocol.doc.model.pick().is_none()
                && self
                    .canvas_holds
                    .node()
                    .and_then(|id| self.protocol.doc.model.kind_of(id))
                    == Some(brightfield_protocol::graph::AssetKind::Source)
                || matches!(
                    self.protocol.doc.model.pick(),
                    Some(crate::protocol::Pick::Asset(id))
                        if self.protocol.doc.model.kind_of(id)
                            == Some(brightfield_protocol::graph::AssetKind::Source)
                );
            self.protocol.doc.sink_output = if inspected_is_source {
                None
            } else {
                self.protocol
                    .doc
                    .model
                    .inspected_step(self.canvas_holds.node())
                    .and_then(|step| {
                        self.protocol.doc.model.sink_output_summary(
                            step,
                            sink_dir.as_deref(),
                            Some(&mut self.sink_output_dir_cache),
                        )
                    })
            };
            self.protocol.doc.holds_manifest = self
                .step_values_dir()
                .is_some_and(|dir| dir.join(arc::spec::MANIFEST_FILENAME).is_file());
            // Read once this frame's keys have moved the selection, and before
            // the grid asks for the preview that follows the condition.
            self.sync_filter_condition();
            self.protocol.doc.filter_condition = self.filter_condition();
            let mut inspector_answer = super::rails::SectionsAnswer::default();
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
                    RightRailTab::Inspector => explorer_rail::DETAILS_TAB.to_string(),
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
                let mut source = self.typed_source(None)?;
                // The columns described are those of the rows the grid shows.
                self.put_edited_condition(&req.step, &mut source.steps);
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
            self.protocol.doc.model_summary = if step_section_open {
                self.resolve_inspected_model_summary(
                    ui.ctx(),
                    inspected_is_source,
                    sink_dir.as_deref(),
                )
            } else {
                None
            };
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
                        Some(preview_run::PreviewPane::ReadsServer(connection)) => {
                            UnheldGrid::ReadsServer(connection.clone())
                        }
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
                        None if self
                            .restricted
                            .as_ref()
                            .and_then(|r| r.beyond.as_ref())
                            .is_some_and(|beyond| !beyond.full_edition_runs_it()) =>
                        {
                            UnheldGrid::HeldBack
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
                        None if model.node_step(&node).is_some_and(|step| {
                            model.is_typed(step)
                                && self
                                    .charts
                                    .doc
                                    .typed_steps()
                                    .iter()
                                    .any(|t| t.name == step && t.operator.is_some())
                        }) =>
                        {
                            UnheldGrid::UnsavedOperator
                        }
                        None if model.node_step(&node).is_some_and(|step| {
                            model.is_typed(step)
                                && self
                                    .charts
                                    .doc
                                    .typed_steps()
                                    .iter()
                                    .any(|t| t.name == step && t.command.is_some())
                        }) =>
                        {
                            UnheldGrid::UnsavedCommand
                        }
                        None if model.source().is_none() && model.reading().is_some() => {
                            UnheldGrid::NotRun
                        }
                        None => UnheldGrid::NoRows,
                    };
                    let label = model.label_of(&node).unwrap_or(&node).to_string();
                    (label, activity, says)
                });
            let unheld_body = unheld.as_ref().map(|(_, _, says)| says.body().into_owned());
            self.unheld_grid_said.clone_from(&unheld_body);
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
            let mut grid_sort = self.grid_sort;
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
            let report_screen_has_filled = self.filled_button() != super::Filled::None;
            let report_can_run = self.restricted.is_none()
                && self.held_untrusted().is_none()
                && !self.run_in_progress();
            let report_run_unavailable_reason = if let Some(restricted) = &self.restricted {
                Some(
                    restricted
                        .run_refused()
                        .replace("{command}", "Run Protocol"),
                )
            } else if self.held_untrusted().is_some() {
                Some("This Protocol is not trusted. Trust it again to run it.".to_string())
            } else if self.run_in_progress() {
                Some("The Protocol is running. Wait for the run to finish.".to_string())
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
            let step_pane_header = match &self.canvas_holds {
                CanvasHolds::Step { step } => Some(self.step_pane_header(step)),
                _ => None,
            };
            let mut step_pane_render: Option<(String, egui::Rect)> = None;
            let quarantine_control = self.quarantine_header_control(&canvas_holds, grid_typed);
            let mut quarantine_drawn: Option<QuarantineBadgeDrawn> = None;
            let header_buttons = HeaderButtons {
                new_chart: new_chart_control,
                step_back: self.step_back_header_control(),
            };
            let mut buttons_drawn = HeaderButtonsDrawn::default();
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
                        .zip(unheld_body.as_deref())
                        .map(|((label, _, says), body)| (says.headline(label), body)),
                    held: &held_table,
                    draws: !inspector_collapsed && rail_tab == RightRailTab::Columns,
                },
            );
            self.explorer.describe(explorer_table.clone());
            // Decide before drawing `INSPECTOR_RAIL` whether the canvas will
            // already draw `HERO_PLOT` (Split or Chart view) so the mini-map
            // card auto-hides whenever the full hero is visible and `HERO_PLOT`
            // is composed strictly once per frame.
            let canvas_shows_hero = !graph_on_canvas
                && unheld.is_none()
                && !matches!(
                    canvas_holds,
                    CanvasHolds::Report { .. } | CanvasHolds::Step { .. }
                )
                && !self.tiles.as_ref().is_some_and(|t| {
                    matches!(canvas_holds, CanvasHolds::Chart) && t.selected().is_none()
                })
                && canvas_holds.view() != Some(NodeView::Grid);
            let expand_opens_split = self.canvas_splits();
            let can_expand_mini_map = expand_opens_split
                || matches!(
                    self.availability_of(brightfield_keys::activity::SHOW_CHART),
                    Some(brightfield_keys::Availability::Available)
                );
            let show_mini_map = !canvas_shows_hero
                && self.tiles.is_none()
                && !self.model_behind_grid()
                && can_expand_mini_map
                && matches!(explorer_table, explorer_rail::ExplorerTable::Held(_))
                && matches!(explorer_feed, explorer_rail::ExplorerFeed::Columns { .. })
                && self.charts.doc.has_auto_hero();
            let show_held_ref_joins =
                matches!(explorer_table, explorer_rail::ExplorerTable::Held(_))
                    && !held_ref_joins.is_empty();
            let mini_map_state = self.explorer.mini_map;
            let mini_map_active = show_mini_map
                && !inspector_collapsed
                && rail_tab == RightRailTab::Columns
                && !mini_map_state.collapsed;
            let rail_labels = [
                explorer_rail::columns_label(explorer_feed.columns()),
                explorer_rail::DETAILS_TAB.to_string(),
            ];
            let mut explorer_state = std::mem::take(&mut self.explorer.state);
            let explorer_rebins = std::mem::take(&mut self.explorer.rebins);
            let explorer_takes_keys = self.overlay.is_none() && !menus_open;
            explorer_state.sort = grid_sort;
            let show_grid_join_wb = if !graph_on_canvas
                && unheld.is_none()
                && canvas_holds.view() == Some(NodeView::Grid)
                && grid_unheld.is_none()
            {
                self.sync_grid_join_workbench(&ctx)
            } else {
                self.reset_join_grid_filters_on_leave();
                if !graph_on_canvas && unheld.is_none() {
                    self.auto_collapse_committed_join_for_chart_or_split();
                }
                false
            };
            let (grid_join_left_cols, grid_join_right_cols) = if show_grid_join_wb {
                self.join_workbench
                    .state
                    .as_ref()
                    .map(|s| {
                        (
                            s.left_table.clone(),
                            s.right_table.clone(),
                            s.clauses.clone(),
                        )
                    })
                    .map(|(l, r, c)| self.join_workbench_table_columns(&l, &r, &c))
                    .unwrap_or_default()
            } else {
                (Vec::new(), Vec::new())
            };
            let mut grid_join_actions = Vec::new();
            let mut grid_join_wb_drawn = None;
            let mut grid_join_tabs_drawn = None;
            let mut columns_drawn: Option<explorer_rail::ColumnsTabDrawn> = None;
            let mut quarantine_clicked: Option<brightfield_protocol::graph::AssetId> = None;
            let (ws, charts, protocol, affordances, tiles, report_view, join_workbench) = (
                self.layout.workspace_mut(),
                &mut self.charts,
                &mut self.protocol,
                &mut self.affordances,
                &mut self.tiles,
                &mut self.report_view,
                &mut self.join_workbench,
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
                TESTS,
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
            // Collapsed, it is away whole: no panel is added, nothing is
            // drawn and no rectangle is recorded for it, so the canvas and the
            // side rails reach the status band. The status band's run status
            // is what brings it back, as the arrangement declares, with the
            // console's key and its tabs' verbs.
            let mut ledger_strip = None;
            if !ledger_collapsed {
                let drawn = Panel::bottom(panel_id(ledger, "open"))
                    .default_size(rail_default(ledger))
                    .min_size(rail_min(ledger))
                    .resizable(true)
                    .show_separator_line(false)
                    .frame(rail_frame_at(
                        ledger,
                        false,
                        chrome::WindowSides::BOTH,
                        mode,
                    ))
                    .show(ui, |ui| {
                        // The control that puts the rail away is the word, at the
                        // strip's trailing end, with the console's key on its hover.
                        let collapse = chrome::Collapse {
                            word: Some(super::CLOSE_CONSOLE_LABEL),
                            key: console_keycap.as_deref(),
                            ..rail_collapse(ledger, false)
                        };
                        // `Panel::resizable`'s own doc: a resizable panel whose
                        // content does not claim the available space shrinks to
                        // content instead of holding its declared size, and egui
                        // *persists* the narrower number for next frame. This is
                        // the claim, on the axis this rail is resizable along.
                        ui.set_min_height(ui.available_height());
                        ui.set_min_width(ui.available_width());
                        chrome::sheet(ui.painter(), ui.max_rect(), mode);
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
                        // panes of both documents (Log and Quality are the
                        // protocol's, the Editor and Versions the chart's), and a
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
                regions.push((ledger.id, drawn.response.rect));
            }
            if let Some(strip) = ledger_strip {
                picks.ledger = strip.picked;
                if strip.toggled {
                    picks.collapse.push(ledger.id);
                }
                strips.push((ledger.id, strip));
            }

            // ---- the navigator rail: the protocol, as thin marks, a list, or the graph.
            //
            // One id per width, so each width keeps its own dragged extent.
            let spine_width = self.spine_width;
            let navigator_panel_widget = navigator_panel(navigator, spine_width);
            let mut navigator_strip = None;
            let drawn = navigator_panel_widget
                .frame(rail_frame_at(
                    navigator,
                    navigator_collapsed,
                    chrome::WindowSides::LEFT,
                    mode,
                ))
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
                    chrome::sheet(ui.painter(), ui.max_rect(), mode);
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
            let inspector_panel_widget = inspector_panel_widget.show_separator_line(false);
            let mut inspector_strip = None;
            let drawn = inspector_panel_widget
                .frame(rail_frame_at(
                    inspector,
                    inspector_collapsed,
                    chrome::WindowSides::RIGHT,
                    mode,
                ))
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
                    let whole = ui.max_rect();
                    let (mut top_mini_drawn, mut top_mini_action) = (None, None);
                    let lower_sheet = if show_mini_map && rail_tab == RightRailTab::Columns {
                        let gap = chrome::region_gap();
                        let avail_for_split =
                            (whole.height() - gap - chrome::rail_selector_height()).max(0.0);
                        let card_h = crate::mini_map_card::budgeted_card_height(
                            mini_map_state.collapsed,
                            avail_for_split,
                        );
                        let top_sheet =
                            egui::Rect::from_min_size(whole.min, egui::vec2(whole.width(), card_h));
                        let (drawn_card, card_act) = explorer_rail::draw_mini_map_sheet(
                            ui,
                            top_sheet,
                            explorer_rail::MiniMapDraw {
                                doc: &mut charts.doc,
                                state: mini_map_state,
                                expand_opens_split,
                            },
                            mode,
                        );
                        top_mini_drawn = Some(drawn_card);
                        top_mini_action = card_act;
                        egui::Rect::from_min_max(
                            egui::pos2(
                                whole.left(),
                                (top_sheet.bottom() + gap).min(whole.bottom()),
                            ),
                            whole.max,
                        )
                    } else {
                        whole
                    };
                    chrome::sheet(ui.painter(), lower_sheet, mode);
                    let (strip, body) = chrome::rail_split(lower_sheet);
                    // Two tabs: the table's columns, and the details sections.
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
                            let catalogue = charts.doc.catalogue_arc();
                            let mut tab_drawn = explorer_rail::draw_columns_tab(
                                ui,
                                body,
                                explorer_rail::ColumnsTabInputs {
                                    feed: &explorer_feed,
                                    catalogue: catalogue.as_deref(),
                                    state: &mut explorer_state,
                                    rebins: &explorer_rebins,
                                    mode,
                                    takes_keys: explorer_takes_keys,
                                    reference_joins: show_held_ref_joins.then_some(&held_ref_joins),
                                },
                            );
                            if top_mini_drawn.is_some() {
                                tab_drawn.mini_map = top_mini_drawn.take();
                            }
                            if let Some(act) = top_mini_action.take() {
                                tab_drawn.action = Some(act);
                            }
                            columns_drawn = Some(tab_drawn);
                        }
                        RightRailTab::Inspector => {
                            inspector_answer = draw_inspector_sections(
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
                .frame(chrome::region_frame(canvas.frame, mode))
                .show(ui, |ui| {
                    with_canvas_banner(
                        ui,
                        canvas_restricted.as_ref(),
                        canvas_missing_packs.as_ref(),
                        &mut restricted_result,
                        &mut missing_packs_action,
                        |ui| {
                            // What the last run changed stands over whatever the
                            // canvas holds, which takes the room under it.
                            let mut under_changes;
                            let ui = match run_changes.as_ref().and_then(|(note, changes)| {
                                crate::run_changes::draw(ui, ui.max_rect(), changes, note, mode)
                            }) {
                                Some((drawn, rest)) => {
                                    run_changes_drawn = Some(drawn);
                                    under_changes = ui.new_child(
                                        egui::UiBuilder::new()
                                            .id_salt("under-run-changes")
                                            .max_rect(rest),
                                    );
                                    under_changes.shrink_clip_rect(rest);
                                    &mut under_changes
                                }
                                None => ui,
                            };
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
                                chrome::sheet(ui.painter(), ui.max_rect(), mode);
                                report_action = crate::report_view::draw_report_canvas(
                                    ui,
                                    crate::report_view::ReportCanvasContext {
                                        state: report_view,
                                        fallback_title: &report_title,
                                        export_unavailable_reason: report_export_unavailable_reason,
                                        can_run: report_can_run,
                                        run_unavailable_reason: report_run_unavailable_reason,
                                        screen_has_filled: report_screen_has_filled,
                                        has_panels: tiles.is_some(),
                                        mode,
                                    },
                                );
                            } else if let CanvasHolds::Step { step } = &canvas_holds {
                                charts.doc.grid_density = None;
                                if let Some(header) = step_pane_header.as_ref() {
                                    let (step_body, drawn) =
                                        super::canvas_panes::draw_step_pane_frame(
                                            ui,
                                            ui.max_rect(),
                                            step,
                                            header,
                                            mode,
                                            &mut requests,
                                        );
                                    head.drawn = Some(drawn);
                                    step_pane_render = Some((step.clone(), step_body));
                                }
                            } else if let Some(tiles) = tiles.as_mut().filter(|t| {
                                matches!(canvas_holds, CanvasHolds::Chart) && t.selected().is_none()
                            }) {
                                // **An arc Protocol's own panels, as tiles**, across
                                // the whole canvas. Both documents are empty, so no
                                // grid and no page stands here.
                                charts.doc.grid_density = None;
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
                                // One sheet under the head band, the filter
                                // header and the graph's pane.
                                chrome::sheet(ui.painter(), ui.max_rect(), mode);
                                let (head, body) = chrome::rail_split(ui.max_rect());
                                canvas_head(ui, head, &canvas_name, graph_counts.as_deref(), mode);
                                let body = if !protocol.doc.model.show_sheet() {
                                    let mut header_ui = ui.new_child(
                                        egui::UiBuilder::new()
                                            .max_rect(body)
                                            .layout(egui::Layout::top_down(egui::Align::Min)),
                                    );
                                    header_ui.shrink_clip_rect(body);
                                    let used_h = crate::protocol::draw_graph_filter_header(
                                        &mut header_ui,
                                        &mut protocol.doc,
                                        mode,
                                    );
                                    egui::Rect::from_min_max(
                                        egui::pos2(
                                            body.min.x,
                                            (body.min.y + used_h).min(body.max.y),
                                        ),
                                        body.max,
                                    )
                                } else {
                                    protocol.doc.model.filter_search_focused = false;
                                    protocol.doc.filter_bar_drawn = None;
                                    let search_id = crate::protocol::graph_filter_search_id();
                                    if ui.ctx().memory(|m| m.has_focus(search_id)) {
                                        ui.ctx().memory_mut(|m| m.surrender_focus(search_id));
                                    }
                                    body
                                };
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
                                // **The table's grid, as the canvas**: its rows under
                                // the column header band.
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
                                // Use compact distribution headers while the right rail is open
                                // beside the Grid, and full headers when the Grid has the whole
                                // canvas with the right rail collapsed.
                                charts.doc.grid_density = Some(if inspector_collapsed {
                                    GridDensity::Full
                                } else {
                                    GridDensity::Compact
                                });
                                let join_overlay = if show_grid_join_wb {
                                    join_workbench.state.as_mut().and_then(|state| {
                                        let mode_ctx = join_workbench.mode.as_ref()?;
                                        Some(super::join_workbench::GridJoinOverlay {
                                            state,
                                            mode_ctx,
                                            left_cols: &grid_join_left_cols,
                                            right_cols: &grid_join_right_cols,
                                            subgrid_page: join_workbench.subgrid_page.as_ref(),
                                            subgrid_loading: join_workbench.subgrid_loading,
                                            subgrid_error: join_workbench.subgrid_error.as_deref(),
                                            actions: Vec::new(),
                                            workbench_drawn: None,
                                            tabs_drawn: None,
                                        })
                                    })
                                } else {
                                    None
                                };
                                let outcome = draw_canvas_grid_pane(
                                    ui,
                                    GridPaneFrame {
                                        rect: body,
                                        title: &grid_title,
                                        head: (!grid_typed).then_some(&mut head),
                                    },
                                    charts,
                                    GridContent {
                                        has_preview,
                                        mini_map_active,
                                        quarantine: quarantine_control.as_ref(),
                                        buttons: &header_buttons,
                                        join_overlay,
                                    },
                                    PaneContext {
                                        ws,
                                        mode,
                                        focused,
                                        requests: &mut requests,
                                        affordances,
                                    },
                                );
                                canvas_panes = outcome.panes;
                                quarantine_drawn = outcome.quarantine_badge;
                                quarantine_clicked = outcome.quarantine_clicked;
                                buttons_drawn = outcome.buttons;
                                grid_join_actions = outcome.join_actions;
                                grid_join_wb_drawn = outcome.join_workbench_drawn;
                                grid_join_tabs_drawn = outcome.join_tabs_drawn;
                            } else {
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
                                        "\u{2190} Gallery",
                                        "Back to the gallery (Esc)",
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
                                // And with the split closed, the hero has the canvas
                                // to itself.
                                let grid_here = canvas_draws_grid;
                                if grid_here {
                                    charts.doc.grid_density =
                                        stacked.is_some().then_some(GridDensity::Compact);
                                }
                                if stacked.is_some() {
                                    let split = canvas_split;
                                    let rects = canvas_pane_rects(body, split);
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
                                    let (mut drawn, sb_drawn) = draw_canvas_pane_group(
                                        ui,
                                        CanvasGroup {
                                            body,
                                            table,
                                            item,
                                            split,
                                            head: hero_head,
                                            grid_head,
                                            buttons: &header_buttons,
                                        },
                                        charts,
                                        PaneContext {
                                            ws,
                                            mode,
                                            focused,
                                            requests: &mut requests,
                                            affordances,
                                        },
                                        grid_here,
                                    );
                                    buttons_drawn = sb_drawn;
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
                                        // A press on a layer drawn over the
                                        // panes, such as the shelf's card
                                        // where it hangs past the chart's pane,
                                        // is that layer's and moves no focus.
                                        // The layer is asked for once the input
                                        // has been read and let go, since egui
                                        // answers it from its memory.
                                        let own_layer = ui.layer_id().order;
                                        let pressed_at = ui.input(|i| {
                                            i.pointer
                                                .press_origin()
                                                .filter(|_| i.pointer.primary_pressed())
                                                .filter(|at| {
                                                    !dropped_row.is_some_and(|r| r.contains(*at))
                                                        && !overflow_menu_rect
                                                            .is_some_and(|r| r.contains(*at))
                                                })
                                        });
                                        pane_pressed = pressed_at
                                            .filter(|at| {
                                                ui.ctx()
                                                    .layer_id_at(*at)
                                                    .is_none_or(|layer| layer.order <= own_layer)
                                            })
                                            .and_then(|at| {
                                                use crate::node_activity::NodeActivity;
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
                                } else if standalone_split && item == CHART {
                                    charts.doc.hero_pane = None;
                                    charts.doc.grid_density = Some(GridDensity::Compact);
                                    let split = canvas_split;
                                    let (panes, sb_drawn) = draw_canvas_standalone_split(
                                        ui,
                                        StandaloneSplit {
                                            body,
                                            item,
                                            split,
                                            head: &mut head,
                                            buttons: &header_buttons,
                                        },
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
                                    );
                                    canvas_panes = panes;
                                    buttons_drawn = sb_drawn;
                                    canvas_split = drag_canvas_split(ui, body, split);
                                } else {
                                    charts.doc.set_plot_placements(hero_placements_for(
                                        &charts.doc,
                                        true,
                                    ));
                                    charts.doc.hero_pane = None;
                                    buttons_drawn = draw_canvas_chart_pane(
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
                                        &header_buttons,
                                    );
                                }
                            }
                        },
                    );
                });
            regions.push((canvas.id, drawn.response.rect));
            if run_changes_drawn.as_ref().is_some_and(|drawn| drawn.closed) {
                self.run_changes = None;
                ctx.request_repaint();
            }
            self.run_changes_drawn = run_changes_drawn.take();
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
            self.header_buttons_drawn = buttons_drawn;
            self.join_workbench.drawn = grid_join_wb_drawn;
            self.join_workbench.tabs_drawn = grid_join_tabs_drawn;
            if !grid_join_actions.is_empty() {
                self.apply_grid_join_actions(&ctx, grid_join_actions);
            }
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
            self.canvas_panes = canvas_panes;
            self.set_grid_sort(grid_sort);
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
            // A name picked on the console's strip shows that pane. The strip
            // is drawn only while the console is open, so the pick finds it
            // open and leaves it so.
            if let Some(next) = picks.ledger {
                self.ledger_panel = next;
                self.collapsed.remove(&arrangement::LEDGER_RAIL);
                self.ledger_closed_by_user = false;
                self.ledger_opened_by_user = true;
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
                self.explorer.mini_map_drawn = tab.mini_map;
                self.explorer.drawn = tab.explorer;
                tab.action
            });
            if let Some(action) = explorer_action {
                self.take_explorer_action(&ctx, action);
                ctx.request_repaint();
            }
            if inspector_collapsed || rail_tab == RightRailTab::Columns {
                self.inspector_drawn.clear();
                self.charts.inspector_sections.begin();
            } else {
                self.inspector_drawn = inspector_sections;
            }
            if let Some(edit) = &inspector_answer.param_edit {
                self.apply_param_edit(&ctx, edit);
            }
            if let Some(section) = inspector_answer.toggled {
                self.toggle_inspector_section(section);
            }
            if let Some((step, step_body)) = step_pane_render {
                let mut step_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(step_body)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                step_ui.shrink_clip_rect(step_body);
                self.draw_step_pane_body(&mut step_ui, step_body, &step, mode);
            }
            match tile_action {
                Some(TilesAction::Open(index)) => {
                    self.open_panel_with_grid_with(index, Some(&ctx));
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
                    if self.return_to_panel_from_grid(Some(&ctx)) {
                        self.report_view.reset(&self.report_worker);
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
        if self.explorer.drawn.is_none() {
            crate::column_explorer::clear_focus_memory(&ctx);
        }

        for action in model_actions {
            self.perform_model_action(&ctx, action);
        }
        match model_row_clicked {
            Some(crate::protocol::SpineAsk::Table(table)) => {
                self.select_source(&ctx, &table);
            }
            Some(crate::protocol::SpineAsk::Step(step)) => {
                self.open_model_step(&ctx, &step);
            }
            Some(crate::protocol::SpineAsk::Model) | None => {}
        }
        // A click on the Protocol's spine while a table is in the grid: back to the model, and on
        // to another table's rows when that is what was clicked. Unsaved edits in the grid hold
        // the way back, and then the click does nothing else. A step opens over the grid there,
        // and a click on the row of the table behind it goes back to its rows as they were left.
        match self.protocol.doc.take_spine_ask() {
            Some(crate::protocol::SpineAsk::Model) => {
                self.back_to_model();
            }
            Some(crate::protocol::SpineAsk::Table(table)) => {
                let rows = crate::spine::ModelPlace::Table(table.clone());
                if !self.back_to_rows_behind_step(&ctx, &rows) && self.back_to_model() {
                    self.select_source(&ctx, &table);
                }
            }
            Some(crate::protocol::SpineAsk::Step(step)) => {
                self.open_model_step(&ctx, &step);
            }
            None => {}
        }
        // **Edit step** from the Step section or a step row's menu.
        if let Some(step) = self.protocol.doc.take_edit_step_ask() {
            self.start_edit_step(&step, &ctx);
        }
        // **Step settings** from the same two places.
        if let Some(step) = self.protocol.doc.take_step_settings_ask() {
            self.start_step_settings(&step, &ctx);
        }
        // **Reveal in Finder** from a fresh sink step's Step section.
        if let Some(path) = self.protocol.doc.take_reveal_output_ask() {
            self.reveal_sink_output(&path);
        }
        // **Copy URI** from a fresh remote sink step's Step section.
        if let Some(uri) = self.protocol.doc.take_copy_uri_ask() {
            self.last_copied_uri = Some(uri.clone());
            ctx.copy_text(uri);
            self.toasts.push(meridian_egui::Toast::new(
                meridian_egui::Severity::Success,
                "Copied URI",
            ));
        }
        // An edit of the condition field in the Step section.
        if let Some(edit) = self.protocol.doc.take_condition_edit() {
            self.apply_condition_edit(&ctx, &edit);
        }
        // **Run tests** or single-test **Run** from the console's Tests pane.
        if let Some(only) = self.protocol.doc.take_run_tests_ask() {
            self.run_protocol_tests(only, &ctx);
        }
        // **Edit tests.yaml** from the console's Tests pane.
        if self.protocol.doc.take_edit_tests_ask() {
            self.open_tests_in_editor(&ctx);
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
            self.run_in_full(&ctx);
        }
        // A type chosen in the Column section's retype picker: the model behind the grid
        // takes it, after the panes have drawn, as the pane's own picker's choice is taken.
        self.take_inspector_retype(&ctx);
        // A format chosen in the Column section's format drop-down: kept in the column's record, and
        // the file read again so every surface is drawn from it.
        self.take_inspector_format(&ctx);
        // A reference join Join or Undo clicked in the Column section of Inspector.
        self.take_inspector_reference_join(&ctx);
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
        // The export's save dialog, on the same terms as the picker below it,
        // once the frames that clear the menu that asked for it are drawn
        // (`SAVE_DIALOG_WAIT_FRAMES`).
        if let Some(mut picture) = self.picture_to_save.take() {
            if picture.wait > 0 {
                picture.wait -= 1;
                self.picture_to_save = Some(picture);
                ctx.request_repaint();
            } else if self.dialogs_allowed {
                if let Some(path) = crate::chart_picture::ask_save_path(
                    picture.dir.as_deref(),
                    &format!("{}.png", picture.stem),
                ) {
                    self.save_picture(&ctx, &picture.image, &path);
                }
            }
        }
        if let Some(mut rows) = self.rows_to_save.take() {
            if rows.wait > 0 {
                rows.wait -= 1;
                self.rows_to_save = Some(rows);
                ctx.request_repaint();
            } else if self.dialogs_allowed {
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
        // The panel a step's destination is picked in, and the modal it was raised from.
        self.destination_frame(&ctx);
        // The Protocols folder, which the managed edition's first launch and New Protocol ask for.
        self.answer_protocols_folder_ask(&ctx);
        // Refresh the published menu rows when a native folder sheet just opened or closed this
        // frame so AppKit greys menu commands immediately on the opening frame.
        self.menu_state.publish(self.menu_rows());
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
        // Run and the progress readout are answered here, after the regions have drawn, for the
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
        self.say_pictures_left_out();

        // The overlay plane, over everything the frame drew, then the two
        // notification layers over that. All three draw nothing when empty,
        // so a frame with no overlay, no banner and no toast is
        // pixel-identical to one drawn before they existed.
        self.shelf_card(&ctx, graph_on_canvas);
        self.overlay_ui(&ctx, graph_on_canvas);
        self.draw_native_panel_modal_blocker(&ctx);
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
        if self.protocol.doc.last_motion_requested_repaint {
            // `egui::Context::request_repaint_after` subtracts `predicted_dt`
            // (~16.67 ms at 60 Hz) from the requested delay, so a 16 ms delay
            // saturates to `Duration::ZERO` and traps headless settle loops.
            // 34 ms (~30 fps) keeps a positive `repaint_delay` (~17 ms), runs
            // smoothly on live focused windows, and idles at 0 fps when
            // unfocused or under Reduce motion.
            ctx.request_repaint_after(std::time::Duration::from_millis(34));
        }
        if !self.telemetry_first_frame_done {
            self.telemetry_first_frame_done = true;
            self.telemetry.start_after_first_frame();
            self.maybe_start_reference_index_refresh(&ctx);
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
        if let Some(change) = &self.charts.change {
            panes.extend(change.raster_keys());
        }
        if self.spine_width == crate::spine::SpineWidth::Graph {
            panes.insert(crate::protocol::RAIL_GRAPH_PANE);
        }
        self.charts.doc.sweep(&panes);
        self.protocol.doc.sweep(&panes);
    }
}

impl MeridianApp {
    /// Derive the pending draft spine steps from uncommitted exploratory moves
    /// (grid-footer filters, sorts, and chart tweaks; kept steps already carry
    /// `SpineMarker::Unrecorded` rows on the spine and render as dashed pending
    /// marks in Thin width).
    fn pending_spine_steps(&self) -> Vec<crate::spine::PendingSpineStep> {
        if self.front_door_is_live() {
            return Vec::new();
        }
        let parent_table = self
            .charts
            .doc
            .grid_condition_held()
            .map(str::to_owned)
            .or_else(|| self.charts.doc.operation_table().map(str::to_owned))
            .or_else(|| self.protocol.doc.model.table_label().map(str::to_owned))
            .unwrap_or_default();
        let moves = self.charts.doc.exploratory_moves();
        let last_filter = moves
            .iter()
            .rposition(|mv| matches!(mv, crate::app::ExploratoryMove::GridFilter { .. }));
        let last_sort = moves
            .iter()
            .rposition(|mv| matches!(mv, crate::app::ExploratoryMove::GridSort { .. }));
        let mut pending: Vec<crate::spine::PendingSpineStep> = moves
            .iter()
            .enumerate()
            .filter_map(|(idx, mv)| match mv {
                crate::app::ExploratoryMove::GridFilter { summary, .. }
                    if last_filter == Some(idx) =>
                {
                    Some(crate::spine::PendingSpineStep {
                        kind: crate::spine::PendingStepKind::Filter,
                        summary: summary.clone(),
                        parent_table: parent_table.clone(),
                    })
                }
                crate::app::ExploratoryMove::GridSort { summary, .. } if last_sort == Some(idx) => {
                    Some(crate::spine::PendingSpineStep {
                        kind: crate::spine::PendingStepKind::Sort,
                        summary: summary.clone(),
                        parent_table: parent_table.clone(),
                    })
                }
                crate::app::ExploratoryMove::GridFilter { .. }
                | crate::app::ExploratoryMove::GridSort { .. } => None,
                crate::app::ExploratoryMove::ChartTweak { summary }
                | crate::app::ExploratoryMove::PlotEdit { summary }
                | crate::app::ExploratoryMove::DraftPicked { summary } => {
                    Some(crate::spine::PendingSpineStep {
                        kind: crate::spine::PendingStepKind::ChartTweak,
                        summary: summary.clone(),
                        parent_table: parent_table.clone(),
                    })
                }
                crate::app::ExploratoryMove::ChartWithStep {
                    step_name,
                    summary,
                    parent_table: step_parent,
                } => self.charts.doc.is_waiting_step_used(step_name).then(|| {
                    crate::spine::PendingSpineStep {
                        kind: crate::spine::PendingStepKind::Step,
                        summary: summary.clone(),
                        parent_table: self.charts.doc.waiting_step_root_table(step_parent),
                    }
                }),
                crate::app::ExploratoryMove::KeptStep { .. } => None,
            })
            .collect();
        // The country map's steps stay off the Protocol graph until Save, so
        // draw each unsaved step dashed on the spine beside its draft until
        // Save adopts it.
        if let Some((_, written_list)) = self.charts.draft.as_ref().and_then(|d| d.wrote.as_ref()) {
            let shown_tables = self.protocol.doc.model.tables();
            for written in written_list {
                for step in &written.steps {
                    let already_shown = shown_tables
                        .iter()
                        .any(|(_, label, _)| label.eq_ignore_ascii_case(step));
                    if !already_shown {
                        pending.push(crate::spine::PendingSpineStep {
                            kind: crate::spine::PendingStepKind::Step,
                            summary: step.clone(),
                            parent_table: parent_table.clone(),
                        });
                    }
                }
            }
        }
        pending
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

    /// Derive the visible `Step back` pane-header control whenever at least
    /// one uncommitted exploratory move can be peeled off.
    fn step_back_header_control(&self) -> Option<StepBackHeaderControl> {
        if self.front_door_is_live() {
            return None;
        }
        let top_summary = self
            .charts
            .doc
            .top_exploratory_move()
            .map(|mv| mv.summary().to_owned())
            .or_else(|| {
                self.charts
                    .doc
                    .has_shelf_keep_in_flight()
                    .then(|| "chart edit".to_string())
            })?;
        let key_label = self.step_back_binding.map(|token| {
            brightfield_keys::keys_label(token, brightfield_keys::KeyPlatform::host())
        });
        Some(StepBackHeaderControl {
            key_label,
            top_summary,
        })
    }

    /// Derive the visible `New chart` pane-header control whenever
    /// `new-chart` can act on the table or view in focus, by the same
    /// availability the palette, the ribbon and ⌥⌘N read, and the suggestion
    /// four-square is not already on the canvas.
    fn new_chart_header_control(&self) -> Option<NewChartHeaderControl> {
        if self.front_door_is_live() || self.four_square_shown().is_some() {
            return None;
        }
        if !matches!(
            self.availability_of(brightfield_keys::activity::NEW_CHART),
            Some(brightfield_keys::Availability::Available)
        ) {
            return None;
        }
        let table = self
            .node_in_focus()
            .as_ref()
            .and_then(crate::node_activity::FocusedNode::table)
            .map(|node| self.protocol.doc.model.node_label(node).to_owned())?;
        let key_label = self.new_chart_binding.map(|token| {
            brightfield_keys::keys_label(token, brightfield_keys::KeyPlatform::host())
        });
        Some(NewChartHeaderControl { key_label, table })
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

    /// Resolve the read-only [`crate::model_summary::ModelSummary`] for the
    /// currently inspected table (from its own step preview when viewing an
    /// unrun kept step, or read-only from the Protocol's DuckDB database via
    /// [`Self::model_summary_cache`] on a background worker when no run is
    /// writing it).
    fn resolve_inspected_model_summary(
        &mut self,
        ctx: &egui::Context,
        inspected_is_source: bool,
        dir: Option<&std::path::Path>,
    ) -> Option<crate::model_summary::ModelSummary> {
        if inspected_is_source {
            return None;
        }
        let table = match self.protocol.doc.model.pick() {
            Some(crate::protocol::Pick::Step(step)) => {
                let facts = self.protocol.doc.model.step_facts(step)?;
                facts
                    .writes
                    .into_iter()
                    .find(|(id, _)| {
                        self.protocol.doc.model.kind_of(id)
                            == Some(brightfield_protocol::graph::AssetKind::Table)
                    })
                    .map(|(_, label)| label)?
            }
            Some(crate::protocol::Pick::Asset(id)) => {
                let facts = self.protocol.doc.model.inspector(Some(id));
                if !facts.present || facts.kind != brightfield_protocol::graph::AssetKind::Table {
                    return None;
                }
                facts.label
            }
            None => {
                let facts = self.protocol.doc.model.inspector(self.canvas_holds.node());
                if !facts.present || facts.kind != brightfield_protocol::graph::AssetKind::Table {
                    return None;
                }
                facts.label
            }
        };
        if let Some(preview) = self.charts.doc.grid_preview.as_ref() {
            if !preview.is_typed() && preview.step().eq_ignore_ascii_case(&table) {
                return preview
                    .page()
                    .and_then(crate::model_summary::ModelSummary::from_grid_page);
            }
            if preview.is_typed()
                && self
                    .preview_request()
                    .is_some_and(|req| req.step.eq_ignore_ascii_case(&table))
            {
                return None;
            }
        }
        if self.protocol.doc.model.is_typed(&table)
            || self
                .protocol
                .doc
                .model
                .inspected_step(self.canvas_holds.node())
                .is_some_and(|step| self.protocol.doc.model.is_typed(step))
        {
            return None;
        }
        if self.restricted.is_some() || self.held_untrusted().is_some() {
            self.model_summary_cache.clear();
            return None;
        }
        let dir = dir?;
        if self.running.iter().any(|pending| pending.run.dir() == dir) || self.adding_to(dir) {
            return None;
        }
        self.model_summary_cache.poll_or_start_in(dir, &table, ctx)
    }

    /// The trained linear model summary currently drawn in the Inspector's Step
    /// section, when the inspected table holds one.
    #[must_use]
    pub fn inspected_model_summary(&self) -> Option<&crate::model_summary::ModelSummary> {
        self.protocol.doc.model_summary.as_ref()
    }
}
