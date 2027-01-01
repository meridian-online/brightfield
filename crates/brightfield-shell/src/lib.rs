//! brightfield-shell — the egui/eframe host for the Vello mosaic canvas.
//!
//! The second stage of the gpui → egui/Vello migration: a framework-clean shell that
//! renders the real chart through the framework-free render seam on eframe's
//! shared wgpu device, with the Metal↔wgpu readback deleted. Its reason
//! to exist first is the loop — every later UI change is verifiable because the
//! real window can be captured headlessly:
//!
//! - [`window::MeridianApp`] — the one window, and the single frame logic all
//!   tiers share.
//! - [`canvas`] — [`canvas::EguiCanvasHost`] / [`canvas::EguiChartFrame`], the
//!   egui realisation of the `CanvasHost`/`ChartSurface`/`OverlayPainter` seam.
//! - [`design`] — the Meridian Design System → egui `Visuals`/`Style`/fonts.
//! - [`pipeline`] — spec → composited Vello scene (framework-free).
//! - [`capture`] — headless egui_wgpu → PNG (the `brightfield-shot` binary).
//! - [`app`] / [`protocol`] — the two views, each declared as `Item`s on the
//!   `brightfield-workbench` shell contract.
//! - [`chart_item`] — the chart pane: one `Item`, parameterised by mark kind,
//!   binding brush/click gestures to the engine's coordinator seam.
//! - [`chart_kinds`] — the shell's chart vocabulary as data: the one
//!   `ChartKindRegistry` this process reads, which is what a table opened with
//!   no spec is drawn out of.
//! - [`ranked_bars`] — the ranked category bars module and the dashboard that
//!   gives one to every categorical column: a chart kind as data, and the
//!   spec its builder emits.
//! - [`resample`] — the calendar step a timestamp column is counted at, and the
//!   bucket column that gives a column of instants a band to draw on.
//! - [`legend`] — the chart legend as a native egui margin panel, outside the
//!   plot rect, derived from the scales each chart was drawn against.
//! - [`model_pane`] — an own-files open's model: its tables and joins as a
//!   diagram, a list or the Ossie file, cycled with `v`.
//! - [`navigation`] — pan/zoom: the gesture arithmetic read off the displayed
//!   scales, the axis lock, and the settle rule that makes a continuously
//!   moving frame issue exactly one re-query per gesture.
//! - [`interval_drag`] — where an interval slider's handle is *while* it is
//!   dragged, and the UI-thread coalescing that keeps a sustained drag from
//!   executing values it has already superseded.
//! - [`data_file`] — opening a CSV or a Parquet the user chose: the refusal of
//!   anything that is not a local file, the schema read that precedes the spec,
//!   and the synthesised spec that hands the file to the engine.
//! - [`dashboard`] — the dashboard a table with no spec opens as: one tile per
//!   column, each chosen from what that column *means* rather than from what
//!   DuckDB stored it as, laid out, and emitted as a spec the reader can open.
//! - [`data_grid`] — the Data pane: the chart's peer, a DuckDB-backed grid
//!   reading the SAME step materialisation through the engine's windowed
//!   rows seam — and the one Meridian table chrome the Steps sheet renders
//!   through as well.
//! - [`database_session`] — client for `arc database serve`, sending settings
//!   and secrets over stdin and owning a per-session sample folder.
//! - [`editor`] — the YAML spec editor: the highlighted code surface, its
//!   read-only treatment, and the `EditorPane` item over the
//!   `brightfield-model` save intelligence.
//! - [`gallery`] — the dev-flagged in-app design gallery: the `Component`
//!   catalog of shared primitives, rendered as a pane under the live theme,
//!   with the per-primitive conformance gate declared as data.
//! - [`inspector`] — the chart view's right-hand rail: what pane is selected
//!   and what can be done with it, plus the live document controls (param
//!   sliders, interval sliders) the pane it replaces used to be the whole of.
//! - [`one_step`] — the Protocol a data file opens as: one SQL step reading
//!   the file, the table it produces, and the columns the rails list under it.
//!   The spec brightfield writes, and never a run record.
//! - [`operation_ui`] — Brightfield's side of each of arc's operations: where it
//!   starts in the window, the draft it starts as, and how it asks, one slot
//!   per operation, empty until that operation is built.
//! - [`protocol_panels`] — an arc Protocol's `panels/*.yaml`, each composed
//!   against a Parquet snapshot of the tables it reads, one outcome per tile,
//!   without holding the Protocol's database open.
//! - [`panel_tiles`] — those panels in the window, as tiles laid out across
//!   the canvas: each tile its chart or its problems, and a Protocol that has
//!   not run saying so with a Run.
//! - [`destination_picker`]: where a step writes, on this computer or in an
//!   object store, as a modal and as a form's field.
//! - [`storage_browser`]: listing a folder of an object store on a worker that
//!   can be stopped, through `arc storage ls`.
//! - [`assets`] — the `BRIGHTFIELD_RUN_AS_ARC` bridge for local downloaded
//!   asset packs (`arc run --preflight-assets`, `arc assets` list/pull/update/
//!   remove/inspect/clear) and the managed edition's sandbox asset directory.
//! - [`asset_confirm`]: what the window says and asks when a run needs a
//!   downloaded asset pack: the canvas banner, the Download confirmation
//!   sheet, and the title band's download progress.
//! - [`downloaded_assets`]: the Downloaded assets sheet across
//!   Operator packs, Cached datasets, and Runtime artefacts.
//! - [`rosetta`]: refuses the Intel macOS build at launch when it runs under
//!   Rosetta on Apple Silicon and points the user to the Apple Silicon image.
//! - [`run`] — the ledger strip's Run control underneath: `arc` running that
//!   Protocol in a child process of this binary, on a worker, and the run
//!   records it leaves beside the spec, read back newest first.
//! - [`secrets`] — the local credential vault, macOS Keychain [`secrets::SecretStore`]
//!   backend, non-secret `credentials.json` index, and explicit per-Protocol bindings.
//! - [`credentials_sheet`] — the Credentials sheet UI for **This Protocol** bindings and
//!   machine-wide saved credentials.
//! - [`open_queue`] — the window's ways in as one queue of requests, and where each path goes:
//!   a Protocol opened where it is, or a new one made of the data.
//! - [`beyond_edition`] — the first step of a Protocol this edition cannot run, and why: what
//!   opens a Protocol restricted in the managed edition, whatever its trust.
//! - [`grants`] — the folders the analyst granted the managed edition, kept as security-scoped
//!   bookmarks across launches, with `mac_grants` (built on macOS) making and resolving them.
//! - `mac_open` (built on macOS) — the Mac's open events, a file from Finder or the Dock and a
//!   `brightfield://` link, pushed onto that queue.
//! - [`own_files`] — the Protocol folder an analyst's own files are written as: a load step
//!   per table, the raw tables' FineType profile, and a Frictionless data package per source.
//! - [`sources_browser`] — the sources browser's state and keys, with no drawing: the places, a
//!   folder's list, the marked files, a glob, and a folder's canvas of proposed joins, answering
//!   the registry's Browser-context keys.
//! - [`shelf_edit`] — a column put on a chart's x or y, as the list of chart
//!   edits that make it: the layers that bind the channel move together, and
//!   a map taken off its coordinate pair loses its projection.
//! - [`shelf`] — the shelf band: a cell for the mark and one for each channel
//!   it takes, naming the column on it and the key that reaches it, drawn into
//!   a `Ui` and answering the registry's Shelf-context keys and a click.
//! - [`overlays`] — the picker delegates: the domain halves of the command
//!   palette, help sheet, jump lists and argument prompt, over the
//!   framework-free corpora in `brightfield-keys` / `brightfield-model`.
//!   The chrome they render through is `meridian-egui`'s one `Picker` inside
//!   its one `ModalLayer`.
//! - [`text_ink`] — what text a frame put on the screen and whether any two
//!   of it landed in the same pixels, plus the measured fitter a row uses
//!   to stay out of its neighbour's way.
//! - [`startup`] — where the layout file lives, and the one order it can be
//!   read in.
//! - [`starts`] — the starting points that ship inside the binary, which are
//!   what a launch with nothing on the command line offers.
//! - [`report_view`] — the read-only bound Report preview canvas, with a
//!   single-slot background worker, chart PNG caching, failed-guard banner,
//!   status panel for unrun/failed Protocols, and scrollable A4 pages.
//! - [`watch`] — the document's file watcher: external spec/data changes
//!   noticed by mtime poll and surfaced through `Subject::status`.

pub mod app;
pub mod appearance;
pub mod ask_grant;
pub mod asset_confirm;
pub mod assets;
pub mod beyond_edition;
pub mod boundaries;
pub mod brand;
pub mod by_example;
pub mod canvas;
pub mod capture;
pub mod change_pane;
pub mod chart_files;
pub mod chart_item;
pub mod chart_kinds;
pub mod chart_picture;
pub mod chart_rename;
pub mod check_form;
pub mod clip;
pub mod column_explorer;
pub mod column_format;
pub mod column_header;
pub mod column_mark;
pub mod column_order;
pub mod column_profiles;
pub mod column_record;
pub mod command_form;
pub mod connection_string;
pub mod credentials_sheet;
pub mod dashboard;
pub mod dashboard_file;
pub mod dashboard_place;
pub mod data_file;
pub mod data_grid;
pub mod database_form;
pub mod database_session;
pub mod databases;
pub mod default_app;
pub mod destination_picker;
pub mod devtools;
pub mod discovery;
pub mod door_map;
pub mod door_tree;
pub mod downloaded_assets;
pub mod draft;
pub mod earlier_examples;
pub mod edition;
pub mod editor;
pub mod explorer_filter;
pub mod explorer_rebin;
pub mod export;
pub mod extensions_ensure;
pub mod file_protocols;
pub mod filter_profiles;
pub(crate) mod flat_cast;
pub mod four_square;
pub mod gallery;
pub mod generated;
pub mod grants;
pub mod grid_copy;
pub mod grid_foot;
pub mod grid_scale;
pub mod grid_shading;
pub mod housing;
pub mod inputs;
pub mod inspector;
pub mod interval_drag;
pub mod join_profile_ui;
pub mod join_profile_worker;
pub mod join_sql;
pub mod join_sync;
pub mod legend;
// One of the crate's three modules that write `unsafe`, beside `mac_open` and `mac_menu`:
// Foundation's security-scoped bookmark calls behind the grant store.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub mod mac_grants;
// The third module that writes `unsafe`: Objective-C messages to AppKit's menus, for the menu bar
// built from the command list.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub mod mac_menu;
// Another module that writes `unsafe`: Objective-C messages to the Apple Event manager, the app
// menu, the open panel and the workspace's default-app call.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub mod mac_open;
pub mod mac_prefs;
pub mod manifest_edit;
pub mod menu_bar;
pub mod mini_map_card;
pub mod model_file;
pub mod model_inspector;
pub mod model_pane;
pub mod model_summary;
pub mod navigation;
pub mod node_activity;
pub mod node_preview;
pub mod node_rows;
pub mod one_step;
pub mod open_files;
pub mod open_queue;
pub mod operation;
pub mod operation_panel;
pub mod operation_ui;
pub mod operator_form;
pub mod operator_ui;
pub mod organise_joins;
pub mod organise_joins_view;
pub mod outcomes;
pub mod overlays;
pub mod own_files;
pub mod palette_history;
pub mod panel_tiles;
pub mod paste_table;
pub mod pick;
pub mod pictures;
pub mod pipeline;
pub mod preferences;
pub mod preview_connections;
pub mod preview_writes;
pub mod protocol;
pub mod protocol_archive;
pub mod protocol_panels;
pub mod protocol_tests;
pub mod protocols_dir;
mod rail_section;
pub mod ranked_bars;
pub mod receipt;
pub mod reference_joins;
pub mod refusal;
pub mod region_names;
pub mod regions;
pub mod remote;
pub mod rename;
pub mod report_view;
pub mod representation;
pub mod resample;
pub mod ribbon;
pub mod rosetta;
pub mod row_marks;
pub mod run;
pub mod run_changes;
pub mod run_lock;
pub mod run_params;
pub mod secret_check;
pub mod secrets;
pub mod secrets_picker;
pub mod secrets_probe;
pub mod secrets_run_sheet;
pub mod share_dialog;
pub mod share_door;
pub mod share_menu;
pub mod share_protocol;
pub mod shelf;
pub mod shelf_edit;
pub mod sink_secret;
pub mod sources_browser;
pub mod sources_browser_view;
pub mod spine;
pub mod spine_pick;
mod sql_ident;
pub mod sql_reading;
pub mod start_charts;
pub mod starts;
pub mod startup;
pub mod startup_trace;
pub mod step_editor;
pub mod step_loss;
pub mod step_settings;
pub mod step_values;
pub mod storage_browser;
pub mod table_session;
pub mod telemetry;
pub mod text_ink;
pub mod title_band;
pub mod trust;
pub mod type_glyph;
pub mod typed_card;
pub mod typed_sql;
pub mod unknown_operator;
pub mod user_agent;
pub mod versions;
pub mod watch;
pub mod window;

/// The Meridian Design System → egui bridge.
///
/// It lives in the `meridian-egui` crate now — the design repo's egui emitter,
/// beside the tokens it translates (ADR 0003/0011), rather than in this
/// consumer. Re-exported under this crate's `design` path because
/// `brightfield_shell::design::…` is the spelling this crate, its snapshot tier
/// and the headless shot binary all already use, and renaming them would bury
/// the change worth reading.
pub mod design {
    pub use meridian_egui::theme::{
        apply, install_fonts, meridian_style, meridian_visuals, to_color32,
    };
    pub use meridian_egui::Mode;
}

/// Apply the Meridian Design System styles for `mode` and turn off egui's
/// unaligned-widget debug marker without re-installing fonts.
///
/// **The marker's own switch does not exist in a release build.** egui declares
/// `Style::debug` under `#[cfg(debug_assertions)]`, and its own doc restricts
/// it to debug builds. Naming the field is therefore a compile error where
/// that cfg is off — which is a `--release` build, including the one the
/// packaged application is cut from. The suppression is therefore a
/// debug-build concern end to end, and the guard below is what makes the
/// release profile compile rather than a tidiness.
pub fn apply_mode_without_unaligned_marker(ctx: &egui::Context, mode: design::Mode) {
    let style = design::meridian_style(mode);
    // Set the mode-specific style on both theme slots and select the mode so
    // the active style matches `mode` regardless of egui's own theme guess.
    ctx.set_style_of(egui::Theme::Light, style.clone());
    ctx.set_style_of(egui::Theme::Dark, style);
    ctx.set_theme(match mode {
        design::Mode::Light => egui::ThemePreference::Light,
        design::Mode::Dark => egui::ThemePreference::Dark,
    });
    // Both theme slots, so a dev build draws no debug artefact behind the
    // canvas whichever mode it installs.
    #[cfg(debug_assertions)]
    {
        ctx.style_mut_of(egui::Theme::Light, |style| {
            style.debug.show_unaligned = false;
        });
        ctx.style_mut_of(egui::Theme::Dark, |style| {
            style.debug.show_unaligned = false;
        });
    }
}

/// Set how long egui's own animations run (a scroll bar growing in, an area fading in): no time
/// under reduced motion, and the design system's usual time otherwise. Returns whether that
/// changed the styles.
///
/// Applying a mode's styles puts the usual time back, so the window asks this on every frame.
pub(crate) fn apply_animation_time(ctx: &egui::Context, reduced_motion: bool) -> bool {
    let seconds = if reduced_motion {
        0.0
    } else {
        meridian_design::motion::ANIMATION_TIME
    };
    if ctx.global_style().animation_time == seconds {
        return false;
    }
    ctx.all_styles_mut(|style| style.animation_time = seconds);
    true
}

/// Install the bundled Meridian fonts and apply `mode`'s styles via
/// [`apply_mode_without_unaligned_marker`].
pub fn apply_theme_without_unaligned_marker(ctx: &egui::Context, mode: design::Mode) {
    design::install_fonts(ctx);
    apply_mode_without_unaligned_marker(ctx, mode);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_theme_without_unaligned_marker_disables_debug_marker() {
        let ctx = egui::Context::default();
        apply_theme_without_unaligned_marker(&ctx, design::Mode::Light);
        assert!(
            !ctx.style_of(egui::Theme::Light).debug.show_unaligned,
            "Light theme should have unaligned marker disabled"
        );
        assert!(
            !ctx.style_of(egui::Theme::Dark).debug.show_unaligned,
            "Dark theme should have unaligned marker disabled"
        );
    }
}
