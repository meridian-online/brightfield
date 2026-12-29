//! The window's overlay slot: the one overlay that stands over the workspace,
//! the sheets it holds with the words each says, the command palettes of the
//! model, the Protocol and the chart, quick open, and the drawing of the open
//! overlay with what follows from its answer.

use std::path::PathBuf;

use brightfield_keys::Altitude;
use brightfield_protocol::graph::AssetId;
use brightfield_workbench::{chrome, Request, Verb};
use meridian_egui::{ModalChrome, ModalLayer, Picker, PickerEvent};

use crate::overlays::{
    close_question_body, close_question_keys, CloseQuestion, CommandPalette, HelpSheet, JumpTarget,
    QuickOpen,
};
use crate::protocol::NodeView;
use crate::typed_card::{CardEvent, StatementCard};
use crate::typed_sql::{TypedAnswer, TypedReads};

use super::closing::Leaving;
use super::{
    archive_file_name, chart_choice, chart_rename_sheet, credentials_state, dashboard_add_sheet,
    display_name, downloaded_assets_state, marks_sheet, paste_sheet, protocols_dir_override,
    ArchiveToSave, CanvasHolds, ExportReportConfirmSheet, GrantAsk, GrantThen, MeridianApp,
    ModelDoc,
};

/// Which grammar overlay is open over the workspace, holding the live
/// [`Picker`] over its delegate. In immediate mode "a modal is open" is the
/// host's state — the layer itself is stateless — so this enum *is* the
/// modal slot: `None` means no overlay, and at most one is ever open.
///
/// While one is open, no bare key reaches the protocol grammar (the
/// no-bare-under-overlay invariant): [`MeridianApp::draw`] gates the model's
/// event feed on this slot being empty.
///
/// The argument prompt ([`crate::overlays::ArgPrompt`]) and column jump are
/// deliberately absent: their opening verbs (`add-mark` / `set-channel`)
/// need a focused plot and an applied `ChartEdit`, which is the chart view's
/// editing bridge — not landed in this shell yet. The delegates are built
/// and tested; the slot grows their arms when the bridge does.
pub(super) enum Overlay {
    /// The command palette (`space`): query + ranked corpus at the active
    /// altitude.
    Palette(Picker<CommandPalette>),
    /// The Keys sheet (`?`): grouped, read-only.
    Help(Picker<HelpSheet>),
    /// Quick open (`⌘P`): every table and view of the Protocol by its DuckDB
    /// name, from whatever holds the canvas.
    QuickOpen(Picker<QuickOpen>),
    /// The question a close request raises over a window that carries the
    /// unsaved mark: save and close, close without saving, or keep editing. It
    /// holds what it says — the chart file, the unsaved edits in the shelf's
    /// words, and why a close without saving could not keep the chart — and it
    /// is drawn from [`crate::overlays::close_question_body`].
    CloseQuestion(CloseQuestion),
    /// The chart palette once the text on its query line reads as SQL
    /// ([`crate::overlays::is_statement`]): the statement form, drawn with no
    /// scrim so the grid beside it can be read while it previews the
    /// statement. [`MeridianApp::open_overlay`] names it the palette, which is
    /// what it is to the person typing.
    Statement(StatementCard),
    /// The question New Protocol asks: where to make the Protocol, the Protocols folder
    /// preselected, its groups and any other folder on offer.
    NewProtocol(NewProtocolSheet),
    /// Preferences: the Protocols folder, and the offer to move the old one's Protocols once it
    /// changes.
    Preferences(crate::preferences::PreferencesSheet),
    /// The question opening a data file asks when known Protocols already read it and none of
    /// them is plainly the one: which to open, or a new Protocol.
    WhichProtocol(WhichProtocolSheet),
    /// The question Chart asks over a table several charts read: which to
    /// open, or a new chart.
    WhichChart(chart_choice::WhichChartSheet),
    /// The sheet the shelf's `+ Add layer` button opens: pick a table from the
    /// Protocol to layer marks onto the chart.
    AddLayer(super::shelf_host::AddLayerSheet),
    /// The name field Rename chart opens over the chart on the canvas.
    RenameChart(chart_rename_sheet::RenameChartSheet),
    /// Add to dashboard's list of dashboards over the saved chart on the canvas.
    AddToDashboard(dashboard_add_sheet::AddToDashboardSheet),
    /// The list that marks the rows the grid shows, or shows the marked rows alone.
    Marks(marks_sheet::MarksSheet),
    /// The table read from the clipboard, shown before it is added to the Protocol.
    PasteTable(Box<paste_sheet::PasteTableSheet>),
    /// The sources browser, adding files, folders and databases to the open Protocol.
    SourcesBrowser(Box<BrowserOverlay>),
    /// Sources being added to the open Protocol on a worker, by name. It has no answer and stands
    /// until the add lands, so nothing edits the Protocol's files while the add rewrites them.
    Adding(String),
    /// The organise sheet over the Protocol's joins, opened by `o`: tick the ones to keep,
    /// untick the ones to drop.
    OrganiseJoins(Box<crate::organise_joins::Organise>),
    /// The question the first launch from the app asks once: make Brightfield the default app
    /// for CSV, Parquet and DuckDB files, or not now ([`crate::default_app`]).
    DefaultApp,
    /// Save a copy to share: lists what travels in the Protocol archive, offers
    /// bringing small outside files in, refuses blockers, and gates Save on a
    /// current run ([`crate::share_dialog`]).
    ShareProtocol(Box<crate::share_dialog::ShareDialogState>),
    /// The Share menu, anchored below the title band's Share button: the
    /// selected node's section and the Protocol's ([`crate::share_menu`]).
    /// A menu rather than a modal, so it draws no scrim, but it holds the
    /// modal slot so no bare key reaches the grammar under it.
    ShareMenu(crate::share_menu::ShareMenu),
    /// Where a step writes, asked before the form of an operation that writes a file and
    /// from its destination field ([`crate::destination_picker`]).
    Destination(Box<super::destination::DestinationSheet>),
    /// The Download confirmation sheet a Run raises when its Protocol needs a large downloaded
    /// pack this machine lacks: the packs the run would download, and Download & run or Cancel
    /// ([`crate::asset_confirm`]).
    AssetConfirm(crate::asset_confirm::AssetConfirmSheet),
    /// Calm confirmation sheet raised when accepting a reference join for an
    /// uncached hosted dataset of 100 MB or larger.
    ReferenceJoinConfirm(super::reference_joins::ReferenceJoinConfirmSheet),
    /// The Downloaded assets sheet: Operator packs, Cached datasets, and Runtime
    /// artefacts ([`crate::downloaded_assets`]).
    DownloadedAssets(Box<crate::downloaded_assets::DownloadedAssetsSheet>),
    /// The Credentials sheet: **This Protocol** explicit bindings and machine-wide saved
    /// Keychain credentials ([`crate::credentials_sheet`]).
    Credentials(Box<crate::credentials_sheet::CredentialsSheet>),
    /// Secrets for this run: the sheet a Run raises when a step it would execute reads an
    /// unsupplied secret ([`crate::secrets_run_sheet`]).
    SecretsForRun(Box<crate::secrets_run_sheet::SecretsRunSheet>),
    /// Add or edit a saved database connection ([`crate::database_form`]).
    AddDatabase(Box<crate::database_form::DatabaseForm>),
    /// Confirmation modal before exporting a bound report PDF when narrative premise checks
    /// failed or did not run.
    ExportReportConfirm(Box<ExportReportConfirmSheet>),
}

/// What the sheet over an add says.
const ADDING_BODY: &str = "Reading the data and checking its columns.";

const EXPORT_REPORT_CONFIRM_TITLE: &str = "Export report with failed premise checks?";
const EXPORT_REPORT_CONFIRM_ACTION: &str = "Export flagged PDF";

fn export_report_confirm_body(ui: &mut egui::Ui, sheet: &ExportReportConfirmSheet) -> Option<bool> {
    use meridian_egui::MeridianUi as _;
    let gap = ui.tokens().section_gap;
    let space_sm = ui.tokens().space[1];
    let space_md = ui.tokens().space[2];
    let list_max_height = ui.tokens().rows[2] * 6.0;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    let primary_ink = chrome::colour(sem.text.primary);
    let secondary_ink = chrome::colour(sem.text.secondary);

    let count = sheet.failed_guards.len();
    let intro = if count == 1 {
        "1 premise check failed or did not run in this report. Exporting now adds a warning \
         notice on page 1 and marks each guarded section."
    } else {
        "Some premise checks failed or did not run in this report. Exporting now adds a \
         warning notice on page 1 and marks each guarded section."
    };
    ui.add(egui::Label::new(egui::RichText::new(intro).color(secondary_ink)).wrap());
    ui.add_space(gap);

    egui::ScrollArea::vertical()
        .id_salt("export-report-confirm-guards")
        .max_height(list_max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (idx, guard) in sheet.failed_guards.iter().enumerate() {
                if idx > 0 {
                    ui.add_space(space_md);
                }
                let status = crate::export::guard_status_text(guard);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("{} ({status})", guard.name))
                            .strong()
                            .color(primary_ink),
                    )
                    .wrap(),
                );
                let risk = guard.risk.trim();
                if !risk.is_empty() {
                    ui.add_space(space_sm);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("risk: {risk}"))
                                .small()
                                .color(secondary_ink),
                        )
                        .wrap(),
                    );
                }
            }
        });

    ui.add_space(gap);
    let mut decision = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = ui.tokens().control_gap;
        if meridian_egui::button(
            ui,
            meridian_egui::Button::new(EXPORT_REPORT_CONFIRM_ACTION)
                .weight(meridian_egui::Weight::Primary),
        )
        .clicked
        {
            decision = Some(true);
        }
        if meridian_egui::button(ui, meridian_egui::Button::new("Cancel")).clicked {
            decision = Some(false);
        }
    });
    decision
}

/// Where the default-app question stands in this launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DefaultAppQuestion {
    /// Not this launch's to ask: it is not from the app, or the question has been answered.
    Settled,
    /// Eligible this launch, waiting until the explorer opens their first file so cold launch
    /// stays modal-free.
    AfterFirstFile,
    /// First file has opened; ready to ask once the window's modal slot is free, no folder-grant
    /// sheet is pending or active, and no open is waiting.
    Due,
    /// Up in the modal slot.
    Shown,
}

/// The first launch's default-app question: what it does and its two answers. Answers
/// `Some(true)` for Make Brightfield the default and `Some(false)` for Not now.
fn default_app_body(ui: &mut egui::Ui) -> Option<bool> {
    use meridian_egui::MeridianUi as _;
    let gap = ui.tokens().section_gap;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    ui.label(
        "CSV, Parquet and DuckDB files will open in Brightfield when you double-click them. \
         macOS asks about each kind of file: choose Use, not Keep.",
    );
    ui.label(
        egui::RichText::new("You can do this later in Preferences.")
            .color(chrome::colour(sem.text.secondary)),
    );
    ui.add_space(gap);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = ui.tokens().control_gap;
        let make = meridian_egui::button(
            ui,
            meridian_egui::Button::new(crate::preferences::MAKE_DEFAULT)
                .weight(meridian_egui::Weight::Primary),
        );
        let make_clicked = make.clicked;
        make.response
            .on_hover_text("macOS asks about each kind. Choose Use, not Keep.");
        let not_now_clicked =
            meridian_egui::button(ui, meridian_egui::Button::new(DEFAULT_APP_NOT_NOW)).clicked;
        if make_clicked {
            Some(true)
        } else if not_now_clicked {
            Some(false)
        } else {
            None
        }
    })
    .inner
}

/// The default-app question's second answer, which asks macOS nothing.
pub const DEFAULT_APP_NOT_NOW: &str = "Not now";

/// What confirming an add in the sources browser does with the chosen paths and
/// accepted joins.
#[derive(Debug, Clone)]
pub(super) enum BrowserTarget {
    /// Add the chosen sources to the currently open Protocol. When opened for a
    /// dropped or opened folder, `folder` names an untitled Protocol when every
    /// chosen file comes from it.
    AddToProtocol {
        folder: Option<PathBuf>,
        how: crate::telemetry::events::OpenHow,
    },
    /// Make a new Protocol from the ticked files of a dropped or opened folder.
    NewProtocol {
        folder: PathBuf,
        how: crate::telemetry::events::OpenHow,
    },
}

/// The sources browser as the window holds it: the sheet, and where the chosen
/// sources go when confirmed.
pub(super) struct BrowserOverlay {
    pub(super) sheet: crate::sources_browser_view::Sheet,
    pub(super) target: BrowserTarget,
}

/// The sheet that asks which Protocol a data file opens: each known Protocol that reads it, by
/// name and location, then New Protocol last.
#[derive(Debug)]
pub(super) struct WhichProtocolSheet {
    /// The data file being opened.
    pub(super) file: PathBuf,
    /// The Protocols that read it.
    pub(super) choices: Vec<crate::file_protocols::FileProtocol>,
    /// The row chosen: one of `choices`, or New Protocol at `choices.len()`.
    pub(super) selected: usize,
    /// Where each row was drawn on the last frame.
    pub(super) rows: Vec<egui::Rect>,
    /// Arrival method of the open request that raised this sheet.
    pub(super) how: crate::telemetry::events::OpenHow,
}

/// The Which Protocol sheet's last row, which makes a new Protocol of the file as an open with no
/// Protocol of it does.
pub const WHICH_PROTOCOL_NEW: &str = "New Protocol";

/// Draw the Which Protocol sheet's body: what the file is a source of, each Protocol by name and
/// location, New Protocol, and Open. A click on a row chooses it; answers whether Open was clicked.
fn which_protocol_body(ui: &mut egui::Ui, sheet: &mut WhichProtocolSheet) -> bool {
    use meridian_egui::MeridianUi as _;
    let gap = ui.tokens().section_gap;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    ui.label(
        egui::RichText::new(format!(
            "{} is already a source of {}. Open one, or make a new Protocol of it.",
            display_name(&sheet.file),
            if sheet.choices.len() == 1 {
                "a Protocol"
            } else {
                "these Protocols"
            }
        ))
        .color(chrome::colour(sem.text.secondary)),
    );
    ui.add_space(gap);
    sheet.rows.clear();
    for at in 0..=sheet.choices.len() {
        let row = match sheet.choices.get(at) {
            Some(choice) => {
                let place = choice.dir.parent().unwrap_or(&choice.dir);
                ui.horizontal(|ui| {
                    let row = chrome::selectable_row(ui, sheet.selected == at, &choice.name);
                    // A long location gives up its middle rather than widening the card past
                    // its rung, as the Preferences sheet's folder does.
                    let font = egui::TextStyle::Small.resolve(ui.style());
                    let room = ui.available_width();
                    ui.label(
                        egui::RichText::new(crate::preferences::elide_path(ui, place, &font, room))
                            .small()
                            .color(chrome::colour(sem.text.muted)),
                    )
                    .on_hover_text(place.display().to_string());
                    row
                })
                .inner
            }
            None => chrome::selectable_row(ui, sheet.selected == at, WHICH_PROTOCOL_NEW),
        };
        sheet.rows.push(row.rect);
        if row.clicked() {
            sheet.selected = at;
        }
    }
    ui.add_space(gap);
    ui.button("Open").clicked()
}

/// One place the New Protocol sheet offers to make the Protocol in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum NewProtocolPlace {
    /// A folder named as the sheet lists it.
    Folder { name: String, dir: PathBuf },
    /// Any other folder, chosen with the system's folder picker.
    Other,
}

impl NewProtocolPlace {
    pub(super) fn label(&self) -> &str {
        match self {
            Self::Folder { name, .. } => name,
            Self::Other => NEW_PROTOCOL_OTHER,
        }
    }
}

/// The New Protocol sheet: the places on offer, the one chosen, and where each row was drawn on
/// the last frame.
#[derive(Debug)]
pub(super) struct NewProtocolSheet {
    pub(super) places: Vec<NewProtocolPlace>,
    pub(super) selected: usize,
    pub(super) rows: Vec<egui::Rect>,
}

/// The New Protocol sheet's last row, which raises the folder picker.
const NEW_PROTOCOL_OTHER: &str = "Other\u{2026}";

/// The name the New Protocol sheet gives the Protocols folder, whatever the folder is called on
/// disk: it is the folder every new Protocol goes to unless another is chosen.
pub(super) const NEW_PROTOCOL_ROOT: &str = "Protocols";

/// Draw the New Protocol sheet's body: the places, the chosen one marked, and Make. A click on a
/// row chooses it; answers whether Make was clicked.
fn new_protocol_body(ui: &mut egui::Ui, sheet: &mut NewProtocolSheet) -> bool {
    use meridian_egui::MeridianUi as _;
    let gap = ui.tokens().section_gap;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    ui.label(
        egui::RichText::new("Where should the new Protocol go?")
            .color(chrome::colour(sem.text.secondary)),
    );
    ui.add_space(gap);
    sheet.rows.clear();
    for (at, place) in sheet.places.iter().enumerate() {
        let row = chrome::selectable_row(ui, sheet.selected == at, place.label());
        sheet.rows.push(row.rect);
        if row.clicked() {
            sheet.selected = at;
        }
    }
    ui.add_space(gap);
    ui.button("Make").clicked()
}

/// The title of the sheet `?` opens, which lists each command's keys.
pub const KEYS_SHEET_TITLE: &str = "Keys";

/// The id the chart and Protocol palettes' modal layer is drawn under, which
/// is also the name of the area egui keeps its rect in.
const PALETTE_ID: &str = "bf-overlay-palette";

/// Remove this frame's [`egui::Event::Text`] events when opening a picker (or
/// statement card) in the same frame it will be drawn, so the keystroke that
/// opened it (such as Space, `?`, or Space activating a focused button) does
/// not land in its query line.
fn drop_frame_text(ctx: &egui::Context) {
    ctx.input_mut(|i| {
        i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
    });
}

impl MeridianApp {
    // -----------------------------------------------------------------------
    // The overlay slot
    // -----------------------------------------------------------------------

    /// Open the palette of what the canvas holds: the model's over the model
    /// pane, the Protocol's over the graph, the chart's otherwise. The key and
    /// the menu both open it here.
    pub(super) fn open_palette_for_canvas(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        drop_frame_text(ctx);
        if self.model.as_deref().is_some_and(ModelDoc::shown) {
            self.open_model_palette();
        } else if graph_on_canvas {
            self.open_protocol_palette();
        } else {
            self.open_chart_palette();
        }
    }

    /// Open the Keys reference sheet, dropping any text events the opening
    /// keystroke generated in this frame.
    pub(super) fn open_help(&mut self, ctx: &egui::Context) {
        drop_frame_text(ctx);
        self.overlay = Some(Overlay::Help(Picker::new(HelpSheet::new())));
    }

    /// **What stands over the window, as the menus read it**: a sheet that
    /// waits on an answer is an overlay that is not one of the three pickers
    /// (the palette, the help sheet, quick open). While one is up the
    /// menus are greyed and a command chosen from one is dropped, but for the
    /// commands [`crate::menu_bar::Sheet::stops`] leaves live.
    pub(super) fn sheet(&self) -> crate::menu_bar::Sheet {
        use crate::menu_bar::Sheet;
        if self.folder_panel_active() {
            return Sheet::Up;
        }
        match self.overlay {
            None | Some(Overlay::Palette(_) | Overlay::Help(_) | Overlay::QuickOpen(_)) => {
                Sheet::None
            }
            Some(Overlay::CloseQuestion(_)) => Sheet::CloseQuestion,
            Some(_) => Sheet::Up,
        }
    }

    /// Open the command palette at the model altitude, over the model pane's verbs
    /// ([`crate::model_pane::model_palette_verbs`]): one row for each way the model is shown, and
    /// the key that steps through them.
    fn open_model_palette(&mut self) {
        let allow = crate::model_pane::model_palette_verbs();
        self.overlay = Some(Overlay::Palette(Picker::new(
            CommandPalette::new_restricted(Altitude::Model, self.frecency.clone(), &allow)
                .with_situation(self.situation()),
        )));
    }

    /// Open the command palette at the Protocol altitude, over a snapshot of
    /// the session's frecency, over the Protocol altitude's verbs —
    /// [`crate::overlays::protocol_palette_verbs`] — each read against what
    /// the window holds ([`Self::situation`]).
    ///
    /// It opens over the graph, and over the graph a column put on a channel is
    /// dropped ([`Self::outline_put`]), so the three `put-column-on-*` rows are
    /// greyed there, each with the sentence it declares —
    /// `the_protocol_palette_greys_the_put_rows_over_the_graph_with_their_sentence`.
    fn open_protocol_palette(&mut self) {
        let allow = crate::overlays::protocol_palette_verbs();
        self.overlay = Some(Overlay::Palette(Picker::new(
            CommandPalette::new_restricted(Altitude::Protocol, self.frecency.clone(), &allow)
                .with_situation(self.situation()),
        )));
    }

    /// **Open the chart palette**: over the grid of a statement kept from the
    /// palette and not yet saved, the statement form holding that statement,
    /// selected whole, to correct it or read it; otherwise the palette's
    /// search ([`Self::open_chart_search`]).
    ///
    /// Over the grid of a step an operation made the palette opens on its search: that step's
    /// text is arc's model, which is corrected from the operation and not typed over
    /// (`the_statement_form_over_a_drafts_grid_starts_empty`).
    fn open_chart_palette(&mut self) {
        match self.statement_in_front() {
            Some(step) => {
                let (statement, name) = (step.statement.clone(), step.name.clone());
                self.overlay = Some(Overlay::Statement(StatementCard::held(statement, name)));
            }
            None => self.open_chart_search(),
        }
    }

    /// Open the command palette's search at the chart altitude, restricted
    /// to the verbs this shell dispatches there — see [`Self::overlay_open_keys`] for
    /// why the chart view cannot simply reuse [`Self::open_protocol_palette`] with
    /// [`Altitude::View`].
    ///
    /// The list is [`crate::overlays::chart_palette_verbs`], read against what
    /// the window holds ([`Self::situation`]): a verb whose handler has no work
    /// on this window is greyed with the sentence it declares, where a live row
    /// would confirm and then sit there.
    /// `overlay_wiring.rs`'s `a_chart_start_greys_save_and_run_with_their_sentences`
    /// reads that off a shipped start's own palette.
    fn open_chart_search(&mut self) {
        let allow = crate::overlays::chart_palette_verbs();
        self.overlay = Some(Overlay::Palette(Picker::new(
            CommandPalette::new_restricted(Altitude::View, self.frecency.clone(), &allow)
                .with_situation(self.situation()),
        )));
    }

    /// Open quick open over every table and view of the Protocol, in the
    /// outline's order: each by its DuckDB name, with the step that makes it.
    pub(super) fn open_quick_open(&mut self, ctx: &egui::Context) {
        drop_frame_text(ctx);
        let model = &self.protocol.doc.model;
        let mut targets: Vec<JumpTarget> = model
            .tables()
            .into_iter()
            .map(|(id, label, step)| JumpTarget {
                id,
                label,
                detail: step,
            })
            .collect();
        if self.model.is_none() {
            for (id, label) in model.report_nodes() {
                targets.push(JumpTarget {
                    id,
                    label,
                    detail: Some("report".to_string()),
                });
            }
        }
        self.overlay = Some(Overlay::QuickOpen(Picker::new(QuickOpen::new(targets))));
    }

    /// **Put `node`, chosen in quick open, in focus in the activity the canvas
    /// is showing.** The selection moves to it whatever holds the canvas, so
    /// the spine and the graph follow. A grid stays a grid, of the chosen
    /// table. A chart stays a chart when one the window can draw reads the
    /// table, and gives way to the table's grid when none does, since the
    /// window draws one chart. The graph stays the graph, and the model pane
    /// stays up, each with the table selected behind it.
    fn quick_open_to(&mut self, node: AssetId) {
        self.protocol.doc.model.select_id(node.clone());
        if self.model.as_deref().is_some_and(ModelDoc::shown) {
            return;
        }
        if self.model.is_none() && self.protocol.doc.model.is_report_node(&node) {
            if !self.deselect_panel_tile_cleanly() {
                return;
            }
            self.graph_reached_from = None;
            self.canvas_holds = CanvasHolds::Report { node };
            return;
        }
        if self.model.is_some() && self.protocol.doc.model.is_report_node(&node) {
            return;
        }
        let viewable = self.protocol.doc.model.is_viewable(&node);
        let holds = match &self.canvas_holds {
            CanvasHolds::View { view, .. } if viewable => Some(CanvasHolds::View {
                node: node.clone(),
                view: *view,
            }),
            // Over a draft as over a chart: the chart that reads the node, or
            // its grid, which leave the draft as any other chart does.
            CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. } => {
                match self.chart_reading(&node) {
                    Some(chart) => Some(CanvasHolds::Dashboard {
                        node: chart,
                        table: node.clone(),
                    }),
                    None if viewable => Some(CanvasHolds::View {
                        node: node.clone(),
                        view: NodeView::Grid,
                    }),
                    None => None,
                }
            }
            CanvasHolds::Chart if self.tiles.is_some() && viewable => {
                if !self.prepare_leave_panel_for_grid() {
                    return;
                }
                Some(CanvasHolds::View {
                    node: node.clone(),
                    view: NodeView::Grid,
                })
            }
            _ => None,
        };
        if let Some(holds) = holds {
            self.graph_reached_from = None;
            self.canvas_holds = holds;
        }
    }

    /// The rows the open quick open lists, in the order it draws them: each
    /// table's name with the step that makes it. Empty when quick open is not
    /// open. A test hook, like [`Self::open_overlay`].
    #[must_use]
    pub fn quick_open_rows(&self) -> Vec<(String, Option<String>)> {
        match self.overlay.as_ref() {
            Some(Overlay::QuickOpen(picker)) => picker.delegate.listed(),
            _ => Vec::new(),
        }
    }

    /// Draw the open overlay, if any, and act on what it reports.
    ///
    /// Dismissal arrives two ways and both mean close: a [`Picker`] inside a
    /// [`ModalLayer`] consumes escape first and reports it as its own
    /// [`PickerEvent::Dismissed`], while a backdrop click surfaces as the
    /// layer's `dismissed` flag.
    pub(super) fn overlay_ui(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        let Some(mut overlay) = self.overlay.take() else {
            self.share_dialog_drawn = None;
            self.share_menu_drawn.clear();
            return;
        };
        let mut close;
        let mut answered = None;
        let mut becomes = None;
        let mut kept: Option<(TypedAnswer, Option<String>)> = None;
        let mut where_kept: Option<String> = None;
        let mut make_in: Option<NewProtocolPlace> = None;
        let mut which_open: Option<(PathBuf, crate::telemetry::events::OpenHow)> = None;
        let mut which_chart = None;
        let mut add_layer_table = None;
        let mut preferences_action = None;
        // The folders the Preferences sheet listed as trusted this frame, which its Remove names
        // by place in the list.
        let mut trusted_folders: Vec<PathBuf> = Vec::new();
        let mut question_dismissed = false;
        let mut browser_effect = None;
        let mut organise_apply = None;
        let mut organise_add_join = None;
        let mut organise_inspect = None;
        let mut default_app_answer = None;
        let mut asset_answer = None;
        let mut reference_join_confirm_answer = None;
        let mut downloaded_assets_action = None;
        let mut downloaded_assets_inspect = None;
        let mut credentials_action = None;
        let mut secrets_run_answer = None;
        let mut database_form_answer = None;
        let mut destination_effect = crate::destination_picker::DestinationEffect::None;
        let mut preferences_needs_assets = false;
        let mut share_save: Option<(PathBuf, String)> = None;
        let mut share_bring_in: Option<(PathBuf, Vec<PathBuf>)> = None;
        let mut share_managed_datasets = false;
        let mut export_report_confirmed = false;
        if !matches!(overlay, Overlay::ShareProtocol(_)) {
            self.share_dialog_drawn = None;
        }
        if !matches!(overlay, Overlay::ShareMenu(_)) {
            self.share_menu_drawn.clear();
        }
        match &mut overlay {
            Overlay::Palette(picker) => {
                let chrome = ModalChrome::new().title("Commands").enter_hint("run");
                let shown = ModalLayer::show(ctx, PALETTE_ID, &chrome, |ui| picker.show(ui));
                // Worked out from the card's size this frame rather than read
                // from where egui put it: the modal layer centres its card from
                // the size the frame before measured, so the place egui keeps
                // lags a frame behind a card whose rows changed.
                if picker.query().is_empty() || self.palette_place.is_none() {
                    if let Some(drawn) = ctx.memory(|m| m.area_rect(egui::Id::new(PALETTE_ID))) {
                        self.palette_place = Some(egui::Rect::from_center_size(
                            ctx.content_rect().center(),
                            drawn.size(),
                        ));
                    }
                }
                match shown.inner.event {
                    Some(PickerEvent::Confirmed) => {
                        if let Some(name) = picker.delegate.take_picked() {
                            self.frecency
                                .record(name, brightfield_keys::unix_now_secs());
                            crate::palette_history::save(&self.frecency);
                            self.apply(ctx, graph_on_canvas, vec![Request::Verb(Verb::new(name))]);
                        }
                        close = true;
                    }
                    Some(PickerEvent::Dismissed) => close = true,
                    None => close = shown.dismissed,
                }
                // **SQL on the chart palette's query line** turns the palette
                // into the statement form, over a window with a data file to
                // read the statement against. Over a kept statement's grid
                // the form corrects that statement, as the form the palette
                // opened as did: retyping it passes through text that is not
                // a statement, which turned that form into this search
                // (`retyping_a_held_statement_a_key_at_a_time_corrects_it_in_place`
                // in `tests/typed_sql_keep.rs`).
                if !close
                    && picker.delegate.altitude() == Altitude::View
                    && self.protocol.doc.model.source().is_some()
                    && crate::overlays::is_statement(picker.query())
                {
                    becomes = Some(Overlay::Statement(StatementCard::new(
                        picker.query().to_owned(),
                        self.statement_in_front().map(|step| step.name.clone()),
                    )));
                }
            }
            Overlay::Statement(card) => {
                let place = self.typed_card_place(ctx);
                let said = self.typed_said_now(card.replacing());
                let loaded_facts = self.charts.doc.column_facts();
                let col_marks = if let Some(typed) = self.typed.as_mut() {
                    typed.column_marks_for(card.text(), loaded_facts.as_ref())
                } else {
                    crate::column_mark::ColumnMarkIndex::from_band_facts(loaded_facts.as_ref())
                };
                card.set_column_marks(col_marks);
                let before = card.text().to_owned();
                let event = card.show(ctx, place, said.as_ref(), &mut self.typed);
                if let Some(typed) = self.typed.as_mut() {
                    let now = std::time::Instant::now();
                    if card.text() != before {
                        typed.edit(card.text(), now);
                        // The grid drew before the edit, which may have
                        // brought back the statement its rows are of.
                        ctx.request_repaint();
                    }
                    // The grid previews the part of the statement the caret
                    // is in, when it is in one.
                    if let Some(caret) = card.caret() {
                        typed.caret_at(card.text(), caret);
                    }
                    typed.tick(now);
                    if typed.poll() {
                        ctx.request_repaint();
                    }
                    // The grid has drawn this frame, so it fades on the next.
                    if typed.fade_once_said(now) {
                        ctx.request_repaint();
                    }
                    // Asked again each frame, because a frame drawn for any
                    // other reason replaces the wake-up an earlier one asked
                    // for.
                    if let Some(left) = typed.pause_left(now) {
                        ctx.request_repaint_after(left);
                    }
                    // Asked while the row this frame drew does not say the
                    // refusal, though its wait may have ended since the row
                    // was decided.
                    if said.is_none() {
                        if let Some(left) = typed.refusal_left(now) {
                            ctx.request_repaint_after(left);
                        }
                    }
                }
                close = false;
                match event {
                    Some(CardEvent::Close) => close = true,
                    Some(CardEvent::Searching) => {
                        let text = card.text().to_owned();
                        self.open_chart_search();
                        if let Some(Overlay::Palette(mut picker)) = self.overlay.take() {
                            picker.set_query(text);
                            becomes = Some(Overlay::Palette(picker));
                        }
                    }
                    // Kept only once a read has answered the text as it
                    // stands; until then the read is started without waiting
                    // out the pause, and the form stays.
                    Some(CardEvent::Keep) => {
                        match self.typed.as_deref().and_then(TypedReads::current) {
                            Some(answer) => {
                                match self.typed_where(answer) {
                                    Some(condition) => where_kept = Some(condition.to_owned()),
                                    None => {
                                        kept = Some((
                                            answer.clone(),
                                            card.replacing().map(str::to_owned),
                                        ));
                                    }
                                }
                                close = true;
                            }
                            None => {
                                if let Some(typed) = self.typed.as_mut() {
                                    typed.ask();
                                    ctx.request_repaint();
                                }
                            }
                        }
                    }
                    None => {}
                }
            }
            Overlay::Help(picker) => {
                let chrome = ModalChrome::new().title(KEYS_SHEET_TITLE);
                let shown = ModalLayer::show(ctx, "bf-overlay-help", &chrome, |ui| picker.show(ui));
                // Read-only: enter is another way out (the delegate is not
                // confirmable), so every event is a close.
                close = shown.inner.event.is_some() || shown.dismissed;
            }
            Overlay::QuickOpen(picker) => {
                let chrome = ModalChrome::new().title("Quick open").enter_hint("open");
                let shown =
                    ModalLayer::show(ctx, "bf-overlay-quick-open", &chrome, |ui| picker.show(ui));
                match shown.inner.event {
                    Some(PickerEvent::Confirmed) => {
                        if let Some(id) = picker.delegate.take_picked() {
                            self.quick_open_to(id);
                            ctx.request_repaint();
                        }
                        close = true;
                    }
                    Some(PickerEvent::Dismissed) => close = true,
                    None => close = shown.dismissed,
                }
            }
            Overlay::CloseQuestion(question) => {
                // The card's own exits are its answers, each with its key
                // beside it, so it has no footer: escape and a click on the
                // backdrop are the third of them, keep editing. The keys are
                // read before the card draws, so a D is not also typed into
                // whatever the card holds.
                let typed = close_question_keys(ctx, question);
                let chrome = ModalChrome::new()
                    .title(question.title())
                    .without_esc_hint();
                let shown = ModalLayer::show(ctx, "bf-overlay-close-question", &chrome, |ui| {
                    close_question_body(ui, question)
                });
                answered = typed.or(shown.inner);
                // Esc and a click outside are Keep editing, except where the question words them
                // otherwise ([`Self::dismiss_close_question`]).
                question_dismissed = answered.is_none() && shown.dismissed;
                // The answer decides whether the question stays: a close
                // without saving that could not keep the chart leaves it up.
                close = false;
            }
            Overlay::NewProtocol(sheet) => {
                // Enter makes the Protocol in the place chosen, as Make does; Esc and a click on
                // the backdrop make nothing. Enter is read before the card draws, so no control
                // inside it takes the press as well.
                let enter =
                    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                // The arrows move the choice, as they move a picker's.
                let (down, up) = ctx.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                    )
                });
                let last = sheet.places.len().saturating_sub(1);
                if down {
                    sheet.selected = (sheet.selected + 1).min(last);
                }
                if up {
                    sheet.selected = sheet.selected.saturating_sub(1);
                }
                let chrome = ModalChrome::new()
                    .title("New Protocol")
                    .enter_hint("make")
                    .esc_hint("cancel")
                    .narrow();
                let shown = ModalLayer::show(ctx, "bf-overlay-new-protocol", &chrome, |ui| {
                    new_protocol_body(ui, sheet)
                });
                if enter || shown.inner {
                    make_in = sheet.places.get(sheet.selected).cloned();
                    close = true;
                } else {
                    close = shown.dismissed;
                }
            }
            Overlay::WhichProtocol(sheet) => {
                // As the New Protocol sheet reads them: Enter opens the row chosen, as Open does,
                // the arrows move the choice, and Esc and a click on the backdrop open nothing.
                let enter =
                    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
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
                let chrome = ModalChrome::new()
                    .title("Which Protocol?")
                    .enter_hint("open")
                    .esc_hint("cancel");
                let shown = ModalLayer::show(ctx, "bf-overlay-which-protocol", &chrome, |ui| {
                    which_protocol_body(ui, sheet)
                });
                if enter || shown.inner {
                    let target = match sheet.choices.get(sheet.selected) {
                        Some(choice) => choice.dir.clone(),
                        None => sheet.file.clone(),
                    };
                    which_open = Some((target, sheet.how));
                    close = true;
                } else {
                    close = shown.dismissed;
                }
            }
            Overlay::WhichChart(sheet) => {
                let (closes, answer) = self.which_chart_ui(ctx, sheet);
                close = closes;
                which_chart = answer;
            }
            Overlay::AddLayer(sheet) => {
                let (closes, answer) = self.add_layer_ui(ctx, sheet);
                close = closes;
                add_layer_table = answer;
            }
            Overlay::RenameChart(sheet) => {
                close = self.rename_chart_ui(ctx, sheet);
            }
            Overlay::Marks(sheet) => {
                close = self.marks_ui(ctx, sheet);
            }
            Overlay::PasteTable(sheet) => {
                close = self.paste_table_ui(ctx, sheet);
            }
            Overlay::AddToDashboard(sheet) => {
                close = self.add_to_dashboard_ui(ctx, sheet);
            }
            Overlay::SourcesBrowser(open) => {
                // A viewport-sized sheet for its three columns, through ModalLayer's sheet rung
                // (scrim, card frame, and click-outside dismissal); its keys, Esc among them, are
                // read by the browser itself.
                let chrome = ModalChrome::new().sheet().without_esc_hint();
                let mode = self.mode;
                let shown = ModalLayer::show(ctx, "bf-overlay-sources-browser", &chrome, |ui| {
                    crate::sources_browser_view::show_body(ui, &mut open.sheet, mode)
                });
                close = shown.dismissed
                    || matches!(
                        shown.inner,
                        crate::sources_browser::Effect::Add(..)
                            | crate::sources_browser::Effect::Close
                    );
                self.keys_answered
                    .append(&mut open.sheet.browser.take_keys_answered());
                browser_effect = Some((shown.inner, open.target.clone()));
                if open.sheet.reading() {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
            }
            Overlay::Adding(what) => {
                let title = format!("Adding {what}");
                let chrome = ModalChrome::new().title(&title).without_esc_hint().narrow();
                ModalLayer::show(ctx, "bf-overlay-adding", &chrome, |ui| {
                    let sem = meridian_design::semantic(ui.visuals().dark_mode);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            egui::RichText::new(ADDING_BODY)
                                .color(chrome::colour(sem.text.secondary)),
                        );
                    });
                });
                close = false;
            }
            Overlay::OrganiseJoins(sheet) => {
                // A modal card of the default width: its keys, Esc among them, are the sheet's,
                // and a click on the backdrop closes it, changing nothing.
                let chrome = ModalChrome::new()
                    .title("Organise joins")
                    .enter_hint("apply")
                    .esc_hint("close");
                let mode = self.mode;
                let shown = ModalLayer::show(ctx, "bf-overlay-organise-joins", &chrome, |ui| {
                    crate::organise_joins_view::show(ui, sheet, mode)
                });
                close =
                    shown.dismissed || !matches!(shown.inner, crate::organise_joins::Effect::None);
                match shown.inner {
                    crate::organise_joins::Effect::Apply(actions) => {
                        organise_apply = Some(actions);
                    }
                    crate::organise_joins::Effect::AddJoin {
                        from,
                        from_col,
                        to,
                        to_col,
                    } => {
                        let pending = sheet.changes();
                        if !pending.is_empty() {
                            organise_apply = Some(pending);
                        }
                        organise_add_join = Some((from, from_col, to, to_col));
                    }
                    crate::organise_joins::Effect::InspectProfile(rel) => {
                        // Preserve any other row ticks/unticks while keeping `rel` alive so
                        // inspecting an unticked join selects it instead of dropping it first.
                        let pending: Vec<_> = sheet
                            .changes()
                            .into_iter()
                            .filter(|action| {
                                !matches!(
                                    action,
                                    crate::model_inspector::ModelAction::Drop(r) if r == &rel
                                )
                            })
                            .collect();
                        if !pending.is_empty() {
                            organise_apply = Some(pending);
                        }
                        organise_inspect = Some(rel);
                    }
                    crate::organise_joins::Effect::None | crate::organise_joins::Effect::Close => {}
                }
            }
            Overlay::Preferences(sheet) => {
                if !sheet.assets_requested {
                    sheet.assets_requested = true;
                    preferences_needs_assets = true;
                }
                let folder = crate::protocols_dir::shown_now();
                let overridden = protocols_dir_override();
                trusted_folders = crate::trust::Store::current().folders();
                // The default-app button is the Mac's, and says why where this launch cannot
                // press it.
                let default_app = cfg!(target_os = "macos").then(crate::default_app::available);
                let telemetry_pref = self.telemetry.is_configured().then(|| {
                    crate::preferences::TelemetryPreference {
                        consent: self.telemetry.cached_consent_state(),
                        has_log: self.telemetry.cached_has_log(),
                    }
                });
                sheet.assets_total_bytes = self.assets_summary_total_bytes();
                let chrome = ModalChrome::new().title("Preferences").esc_hint("close");
                let inputs = crate::preferences::PreferencesInputs {
                    sheet,
                    appearance: self.appearance,
                    ambient_field: self.ambient_field,
                    folder: folder.as_deref(),
                    overridden,
                    default_app: default_app.as_ref(),
                    trusted: &trusted_folders,
                    telemetry: telemetry_pref,
                    credentials_count: self.credentials_vault.entries().len(),
                    reference_index: Some(self.reference_index_preference()),
                };
                let shown = ModalLayer::show(ctx, "bf-overlay-preferences", &chrome, |ui| {
                    crate::preferences::body(ui, &inputs)
                });
                preferences_action = shown.inner;
                // Closing the sheet with an offer waiting leaves the Protocols where they are:
                // the offer is made once.
                close = shown.dismissed;
            }
            Overlay::AssetConfirm(sheet) => {
                let chrome = ModalChrome::new()
                    .title(crate::asset_confirm::CONFIRM_TITLE)
                    .esc_hint("cancel");
                let shown = ModalLayer::show(ctx, "bf-overlay-asset-confirm", &chrome, |ui| {
                    crate::asset_confirm::body(ui, sheet)
                });
                // Esc and a click on the backdrop are Cancel: nothing downloads unasked.
                asset_answer = shown.inner.or(shown
                    .dismissed
                    .then_some(crate::asset_confirm::AssetConfirmAction::Cancel));
                close = false;
            }
            Overlay::ReferenceJoinConfirm(sheet) => {
                reference_join_confirm_answer =
                    super::reference_joins::draw_reference_join_confirm_overlay(ctx, sheet);
                close = false;
            }
            Overlay::DownloadedAssets(sheet) => {
                let active_transfers = self.all_active_asset_downloads();
                let run_in_progress = self.run_outstanding()
                    || self.asset_run_outstanding()
                    || self.reference_preview_under_way();
                let (out, dismissed) = downloaded_assets_state::draw_downloaded_assets_overlay(
                    ctx,
                    sheet,
                    &active_transfers,
                    run_in_progress,
                );
                downloaded_assets_action = out.action;
                downloaded_assets_inspect = out.inspect_opened;
                close = dismissed;
            }
            Overlay::SecretsForRun(sheet) => {
                let chrome = ModalChrome::new()
                    .title(crate::secrets_run_sheet::TITLE)
                    .esc_hint("cancel");
                let vault = &self.credentials_vault;
                let databases = &self.saved_databases;
                let shown = ModalLayer::show(ctx, "bf-overlay-secrets-for-run", &chrome, |ui| {
                    crate::secrets_run_sheet::body_with_databases(ui, sheet, vault, databases)
                });
                // Esc and a click on the backdrop are Cancel: the run is let go unrun.
                secrets_run_answer = shown.inner.or(shown
                    .dismissed
                    .then_some(crate::secrets_run_sheet::SecretsRunAction::Cancel));
                close = false;
            }
            Overlay::AddDatabase(form) => {
                if form.poll_test() || form.is_testing() {
                    ctx.request_repaint();
                }
                let title = if form.editing_id.is_some() {
                    crate::database_form::TITLE_EDIT
                } else {
                    crate::database_form::TITLE_ADD
                };
                let chrome = ModalChrome::new().title(title).esc_hint("cancel");
                let shown = ModalLayer::show(ctx, "bf-overlay-add-database", &chrome, |ui| {
                    crate::database_form::body(ui, form)
                });
                database_form_answer = shown.inner.or(shown
                    .dismissed
                    .then_some(crate::database_form::DatabaseFormAction::Cancel));
                close = false;
            }
            Overlay::Credentials(sheet) => {
                let (act, dismissed) = credentials_state::draw_credentials_overlay(
                    ctx,
                    sheet,
                    &self.credentials_vault,
                    &self.saved_databases,
                    self.saved_databases_load_error.as_deref(),
                );
                credentials_action = act;
                close = dismissed;
            }
            Overlay::Destination(sheet) => {
                (destination_effect, close) = super::destination::draw_destination_overlay(
                    ctx,
                    sheet,
                    &self.credentials_vault,
                );
            }
            Overlay::DefaultApp => {
                // Enter is Make Brightfield the default and Esc is Not now, both read before the
                // card draws so no button takes Enter and Esc dismisses immediately even on the
                // modal's opening frame or while a hover popup is open; a click on the backdrop is
                // also Not now.
                let (enter, esc) = ctx.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                    )
                });
                let chrome = ModalChrome::new()
                    .title("Make Brightfield the default app?")
                    .enter_hint("make it the default")
                    .esc_hint("not now")
                    .narrow();
                let shown =
                    ModalLayer::show(ctx, "bf-overlay-default-app", &chrome, default_app_body);
                default_app_answer = if enter || shown.inner == Some(true) {
                    Some(crate::default_app::Answer::Accepted)
                } else if esc || shown.inner == Some(false) || shown.dismissed {
                    Some(crate::default_app::Answer::Declined)
                } else {
                    None
                };
                close = default_app_answer.is_some();
            }
            Overlay::ShareMenu(menu) => {
                let picked = self.share_menu_ui(ctx, menu);
                close = picked.dismissed;
                if let Some(longname) = picked.inner {
                    close = true;
                    self.share_menu_drawn.clear();
                    let dispatch = self.dispatch_context();
                    self.apply(
                        ctx,
                        graph_on_canvas,
                        vec![Request::Verb(Verb::new(longname))],
                    );
                    self.teach_for_verb(ctx, longname, dispatch);
                }
                if close {
                    self.share_menu_drawn.clear();
                }
            }
            Overlay::ShareProtocol(state) => {
                let title = format!("Share {}", state.plan.name);
                let running = self.run_in_progress()
                    || self.runs_folder(&state.dir)
                    || self.node_preview.runs_in(&state.dir);
                let chrome = ModalChrome::new().title(&title).esc_hint("close");
                let shown = ModalLayer::show(ctx, "bf-overlay-share-protocol", &chrome, |ui| {
                    crate::share_dialog::show(ui, state, running)
                });
                self.share_dialog_drawn = Some(shown.inner.drawn);
                match shown.inner.action {
                    crate::share_dialog::ShareDialogAction::Save => {
                        share_save = Some((state.dir.clone(), state.plan.name.clone()));
                        close = true;
                    }
                    crate::share_dialog::ShareDialogAction::BringIn => {
                        let files: Vec<PathBuf> = state
                            .plan
                            .to_bring_in()
                            .into_iter()
                            .filter_map(|entry| entry.path.clone())
                            .collect();
                        share_bring_in = Some((state.dir.clone(), files));
                        close = false;
                    }
                    crate::share_dialog::ShareDialogAction::ManagedDatasets => {
                        share_managed_datasets = true;
                        close = false;
                    }
                    crate::share_dialog::ShareDialogAction::Cancel => {
                        close = true;
                    }
                    crate::share_dialog::ShareDialogAction::None => {
                        close = shown.dismissed;
                    }
                }
                if close {
                    self.share_dialog_drawn = None;
                }
            }
            Overlay::ExportReportConfirm(sheet) => {
                let chrome = ModalChrome::new()
                    .title(EXPORT_REPORT_CONFIRM_TITLE)
                    .esc_hint("cancel");
                let shown =
                    ModalLayer::show(ctx, "bf-overlay-export-report-confirm", &chrome, |ui| {
                        export_report_confirm_body(ui, sheet)
                    });
                if shown.inner == Some(true) {
                    export_report_confirmed = true;
                    close = true;
                } else {
                    close = shown.inner == Some(false) || shown.dismissed;
                }
            }
        }
        let mut confirmed_export_sheet = None;
        if let Some(next) = becomes {
            overlay = next;
            close = false;
            ctx.request_repaint();
        }
        if close {
            if export_report_confirmed {
                if let Overlay::ExportReportConfirm(sheet) = overlay {
                    confirmed_export_sheet = Some(sheet);
                }
            }
            ctx.request_repaint();
        } else {
            self.overlay = Some(overlay);
        }
        self.typed_follows_the_overlay(ctx);
        if let Some((answer, replacing)) = kept {
            self.keep_statement(ctx, &answer, replacing.as_deref());
        }
        if let Some(condition) = where_kept {
            self.charts.doc.apply_typed_where(&condition);
            ctx.request_repaint();
        }
        if let Some(answer) = answered {
            self.answer_close_question(ctx, answer);
        }
        match browser_effect {
            Some((crate::sources_browser::Effect::Add(paths, joins), target)) => {
                self.browser_adds(ctx, paths, joins, target);
            }
            Some((crate::sources_browser::Effect::GrantFolder, _)) => {
                let home = crate::protocols_dir::home();
                // An ask already standing is answered first, and this one says it waits. With
                // none standing, the panel is asked for as the analyst asked, with no banner,
                // since nothing was held back.
                let why: fn(&std::path::Path) -> String =
                    |_| crate::ask_grant::WHY_BROWSE.to_string();
                if self.grant_ask.is_some() {
                    self.hold_for_grants(ctx, vec![home], why, GrantThen::Browse);
                } else {
                    self.grant_ask = Some(GrantAsk {
                        folders: vec![home],
                        why,
                        then: GrantThen::Browse,
                        granted: Vec::new(),
                        waiting: None,
                    });
                    ctx.request_repaint();
                }
            }
            _ => {}
        }
        if let Some(actions) = organise_apply {
            self.apply_organised_joins(ctx, &actions);
        }
        if let Some((from, from_col, to, to_col)) = organise_add_join {
            self.perform_model_action(
                ctx,
                crate::model_inspector::ModelAction::Edit(brightfield_ossie::Edit::AddJoin {
                    from,
                    from_columns: vec![from_col],
                    to,
                    to_columns: vec![to_col],
                }),
            );
        }
        if let Some(rel) = organise_inspect {
            if self.model_behind_grid() {
                self.back_to_model();
            }
            self.perform_model_action(ctx, crate::model_inspector::ModelAction::InspectJoin(rel));
        }
        if question_dismissed {
            self.dismiss_close_question(ctx);
        }
        // A Protocol chosen opens as any open does, asking first over a draft; New Protocol opens
        // the file itself, which makes a Protocol of it, since only a request taken off the queue
        // looks for the Protocols a file already has.
        if let Some(answer) = which_chart {
            self.answer_which_chart(ctx, answer);
        }
        if let Some(table) = add_layer_table {
            if self.add_layer_from_table(ctx, &table) {
                self.shelf_take_keys();
            }
        }
        if let Some((path, how)) = which_open {
            if path.is_dir() {
                self.open_known(ctx, path, how);
            } else {
                self.leave_to_make_a_protocol(ctx, crate::open_queue::OpenRequest::Path(path), how);
            }
        }
        match make_in {
            Some(NewProtocolPlace::Folder { dir, .. }) => self.leave(ctx, Leaving::Make(dir)),
            Some(NewProtocolPlace::Other) => self.new_protocol_pick_requested = true,
            None => {}
        }
        if preferences_needs_assets {
            self.maybe_refresh_assets_for_preferences(ctx);
        }
        if let Some(action) = preferences_action {
            self.apply_preferences_action(ctx, action, &trusted_folders);
        }
        if let Some(pack_id) = downloaded_assets_inspect {
            self.start_inspect_pack(ctx, &pack_id);
        }
        if let Some(action) = downloaded_assets_action {
            self.perform_downloaded_assets_action(ctx, action);
        }
        if let Some(action) = credentials_action {
            self.perform_credentials_action(ctx, action);
        }
        self.perform_destination_effect(ctx, destination_effect);
        if let Some(answer) = default_app_answer {
            self.answer_default_app(ctx, answer);
        }
        if let Some(answer) = asset_answer {
            self.answer_asset_confirm(ctx, answer);
        }
        if let Some(answer) = reference_join_confirm_answer {
            self.answer_reference_join_confirm(ctx, answer);
        }
        if let Some(answer) = secrets_run_answer {
            self.answer_secrets_for_run(ctx, answer);
        }
        if let Some(answer) = database_form_answer {
            self.answer_database_form(ctx, answer);
        }
        if share_managed_datasets {
            self.apply(
                ctx,
                graph_on_canvas,
                vec![Request::Verb(Verb::new(
                    crate::share_door::Want::Dataset.verb(),
                ))],
            );
        }
        if let Some((dir, files)) = share_bring_in {
            self.bring_in_for_share(ctx, &dir, &files);
        }
        if let Some((dir, name)) = share_save {
            let file_name = archive_file_name(&name);
            if let Some(into) = self.exports_dir.clone() {
                self.save_protocol_archive(ctx, &dir, &into.join(&file_name));
            } else {
                self.archive_to_save = Some(ArchiveToSave {
                    exports_dir: crate::chart_picture::exports_dir(&dir),
                    dir,
                    file_name,
                });
            }
            ctx.request_repaint();
        }
        if let Some(sheet) = confirmed_export_sheet {
            self.start_report_pdf_write_job(
                ctx,
                sheet.dir,
                sheet.prepared,
                sheet.target_path,
                true,
            );
        }
    }

    /// Which overlay is open, named — a test hook, like
    /// [`MeridianApp::region_rect`].
    #[must_use]
    pub fn open_overlay(&self) -> Option<&'static str> {
        self.overlay.as_ref().map(|o| match o {
            Overlay::Palette(_) => "palette",
            Overlay::Help(_) => "help",
            Overlay::QuickOpen(_) => "quick-open",
            Overlay::CloseQuestion(_) => "close-question",
            Overlay::Statement(_) => "palette",
            Overlay::NewProtocol(_) => "new-protocol",
            Overlay::Preferences(_) => "preferences",
            Overlay::WhichProtocol(_) => "which-protocol",
            Overlay::WhichChart(_) => "which-chart",
            Overlay::AddLayer(_) => "add-layer",
            Overlay::RenameChart(_) => "rename-chart",
            Overlay::AddToDashboard(_) => "add-to-dashboard",
            Overlay::PasteTable(_) => "paste-table",
            Overlay::Marks(_) => "marks",
            Overlay::SourcesBrowser(_) => "sources-browser",
            Overlay::Adding(_) => "adding-sources",
            Overlay::OrganiseJoins(_) => "organise-joins",
            Overlay::DefaultApp => "default-app",
            Overlay::ShareProtocol(_) => "share-protocol",
            Overlay::ShareMenu(_) => "share-menu",
            Overlay::AssetConfirm(_) => "asset-confirm",
            Overlay::ReferenceJoinConfirm(_) => "reference-join-confirm",
            Overlay::DownloadedAssets(_) => "downloaded-assets",
            Overlay::Credentials(_) => "credentials",
            Overlay::Destination(_) => "destination",
            Overlay::SecretsForRun(_) => "secrets-for-run",
            Overlay::AddDatabase(_) => "add-database",
            Overlay::ExportReportConfirm(_) => "export-report-confirm",
        })
    }

    /// The query line of the open picker (palette, help sheet or quick open),
    /// or `None` when no picker is open: a test hook.
    #[must_use]
    pub fn open_picker_query(&self) -> Option<&str> {
        match self.overlay.as_ref() {
            Some(Overlay::Palette(picker)) => Some(picker.query()),
            Some(Overlay::Help(picker)) => Some(picker.query()),
            Some(Overlay::QuickOpen(picker)) => Some(picker.query()),
            _ => None,
        }
    }

    /// The longnames the **open palette** is listing, in the order it lists
    /// them — empty when no palette is open.
    ///
    /// Read off the delegate this window is holding rather than rebuilt from
    /// an allow table, because the allow table is the thing a test of this
    /// needs to be independent of: what a window offers is a property of that
    /// window's state (`Self::availability_of`), and a test that
    /// re-derived the list from the same table could not see the two coming
    /// apart.
    #[must_use]
    pub fn open_palette_rows(&self) -> Vec<String> {
        let Some(Overlay::Palette(picker)) = self.overlay.as_ref() else {
            return Vec::new();
        };
        use meridian_egui::PickerDelegate as _;
        let delegate = &picker.delegate;
        (0..delegate.match_count())
            .filter_map(|i| delegate.candidate(i))
            .map(|c| c.longname.to_string())
            .collect()
    }

    /// The **open palette's rendered rows**: each row's leading label and its
    /// muted detail, in display order, or empty when no palette is open.
    #[must_use]
    pub fn open_palette_display(&self) -> Vec<(String, Option<String>)> {
        let Some(Overlay::Palette(picker)) = self.overlay.as_ref() else {
            return Vec::new();
        };
        use meridian_egui::PickerDelegate as _;
        let delegate = &picker.delegate;
        (0..delegate.match_count())
            .map(|i| {
                let row = delegate.row(i);
                (row.label, row.detail)
            })
            .collect()
    }

    /// The **open palette's greyed rows**: each command listed with an input
    /// missing, and the sentence its row says — empty when no palette is open.
    /// Read off the delegate, as [`Self::open_palette_rows`] is.
    #[must_use]
    pub fn open_palette_missing(&self) -> Vec<(&'static str, String)> {
        let Some(Overlay::Palette(picker)) = self.overlay.as_ref() else {
            return Vec::new();
        };
        use meridian_egui::PickerDelegate as _;
        let delegate = &picker.delegate;
        (0..delegate.match_count())
            .filter_map(|i| delegate.candidate(i))
            .filter_map(|c| c.missing.clone().map(|sentence| (c.longname, sentence)))
            .collect()
    }

    /// What the **open palette** says under its query line after refusing a
    /// row, if it has refused one: a test hook.
    #[must_use]
    pub fn open_palette_hint(&self) -> Option<String> {
        let Some(Overlay::Palette(picker)) = self.overlay.as_ref() else {
            return None;
        };
        use meridian_egui::PickerDelegate as _;
        match picker.delegate.hint() {
            Some(meridian_egui::PickerHint::Error(said)) => Some(said),
            _ => None,
        }
    }

    /// The Protocols the Which Protocol sheet offers, by name, while it is open, New Protocol
    /// last: a test hook.
    #[must_use]
    pub fn which_protocol_choices(&self) -> Option<Vec<String>> {
        match &self.overlay {
            Some(Overlay::WhichProtocol(sheet)) => Some(
                sheet
                    .choices
                    .iter()
                    .map(|c| c.name.clone())
                    .chain(std::iter::once(WHICH_PROTOCOL_NEW.to_string()))
                    .collect(),
            ),
            _ => None,
        }
    }
}
