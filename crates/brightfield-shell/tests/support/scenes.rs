//! The windows a sweep chooses from: one headless window type and a
//! constructor for each arrangement a command's needs tell apart — the front
//! door, a Protocol made from a data file, a shipped Protocol with its graph on
//! the canvas, a Protocol of two tables with the model open, and a chart with
//! a live session behind it.
//!
//! The windows are headless, with the `brightfield-shell` binary cargo built
//! as their runner. The config directory, the Protocols folder and arc's
//! directories point at a scratch folder of the test binary's before anything
//! reads them, so nothing is written under the home directory.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use brightfield_keys::{Availability, BindingContext, Condition, Need, Selected};
use brightfield_protocol::layout::Flow;
use brightfield_render::model_scene::Selection;
use brightfield_shell::app::CHART;
use brightfield_shell::design::Mode;
use brightfield_shell::open_queue::OpenRequest;
use brightfield_shell::pipeline::live_spec;
use brightfield_shell::protocol::{SpineRole, OUTLINE};
use brightfield_shell::run::Runner;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement::LEDGER_RAIL;
use brightfield_workbench::PaneKey;

/// The test binary's scratch folder, with the directories a window reads
/// pointed into it.
pub fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-scenes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input", "templates"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        // Set once, before any window in this binary reads them, and not
        // changed after.
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    })
}

/// A name no other scene of this binary has used, so two scenes' Protocols do
/// not share a folder.
fn unique(stem: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!("{stem}_{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// Whether [`Window::open`] pre-populates arc's operation descriptions from
/// [`cached_descriptions`]. Turned on by [`scene_for`] so a sweep that opens
/// many windows fetches built operations' descriptions once per process instead
/// of spawning `arc describe` children on each window's first frame, while
/// single-window tests that do not invoke an operation do not wait on it.
static SEED_DESCRIPTIONS: AtomicBool = AtomicBool::new(false);

pub fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

/// How many `arc describe` children [`cached_descriptions`] runs at once.
const DESCRIBE_WORKERS: usize = 16;

/// arc's operation descriptions for built operations, fetched once per test
/// process from the pinned runner so opening many windows does not spawn
/// `arc describe` children per operation on each window's first frame.
///
/// A few at a time: each child holds pipes open in this process, and one for
/// every operation at once passes the 256 open files macOS allows a process
/// by default.
fn cached_descriptions() -> brightfield_shell::operation::Descriptions {
    static CACHE: OnceLock<BTreeMap<String, brightfield_shell::operation::OperationDescription>> =
        OnceLock::new();
    let ready = CACHE.get_or_init(|| {
        scratch();
        let runner = runner();
        let names: Vec<&'static str> = brightfield_shell::operation_ui::built()
            .map(|spec| spec.long_name)
            .collect();
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            let workers: Vec<_> = (0..DESCRIBE_WORKERS)
                .map(|_| {
                    s.spawn(|| {
                        let mut described = Vec::new();
                        while let Some(name) = names.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let desc = brightfield_shell::operation::describe(&runner, name)
                                .unwrap_or_else(|e| panic!("describing {name}: {e}"));
                            described.push((name.to_string(), desc));
                        }
                        described
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|worker| worker.join().expect("describe worker joined"))
                .collect()
        })
    });
    brightfield_shell::operation::Descriptions::from_ready(ready.clone())
}

/// A key press with no modifier held.
pub fn press(key: egui::Key) -> egui::Event {
    chord(egui::Modifiers::NONE, key)
}

/// A key press with `modifiers` held.
pub fn chord(modifiers: egui::Modifiers, key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// A window under test. The context lives as long as the window, as it does in
/// the app.
pub struct Window {
    pub app: MeridianApp,
    pub ctx: egui::Context,
    pub screen: egui::Rect,
    /// The commands the frames asked the platform to carry out, oldest first:
    /// where a clipboard write shows.
    pub commands: Vec<egui::OutputCommand>,
    /// The commands the frames sent the window itself, oldest first: where a
    /// drag that moves it or a double-click that zooms it shows.
    pub viewport_commands: Vec<egui::ViewportCommand>,
    /// The verbs a key performed since the last [`Window::press`] began, in
    /// the order their handlers took them.
    pub answered: Vec<&'static str>,
    /// The verbs the window applied since a test last cleared this, oldest
    /// first.
    pub applied: Vec<&'static str>,
    /// The table of the data file the scene opened, when it opened one.
    pub table: Option<String>,
    /// Every text the last frame drew, with the rect it landed in.
    pub drawn: Vec<(egui::Rect, String)>,
    /// Whether the last frame asked for the next to be drawn at once.
    pub repaint_asked: bool,
    /// The frame clock, at sixty frames a second, so a toast a test reads does
    /// not age out within it.
    time: f64,
}

impl Window {
    /// A window over `boot`, settled.
    pub fn open(boot: Boot) -> Self {
        let mut win = Self::open_unsettled(
            boot,
            Some(runner()),
            SEED_DESCRIPTIONS.load(Ordering::Relaxed),
        );
        win.settle();
        win
    }

    /// A window over `boot` given `runner`, settled.
    pub fn open_with_runner(boot: Boot, runner: Option<Runner>) -> Self {
        let mut win = Self::open_unsettled(boot, runner, false);
        win.settle();
        win
    }

    fn open_unsettled(boot: Boot, runner: Option<Runner>, seed_descriptions: bool) -> Self {
        scratch();
        let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .running_with(runner)
            .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                scratch().join("versions"),
            )));
        if seed_descriptions {
            app = app.with_descriptions(cached_descriptions());
        }
        Self {
            app,
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
            commands: Vec::new(),
            viewport_commands: Vec::new(),
            answered: Vec::new(),
            applied: Vec::new(),
            table: None,
            drawn: Vec::new(),
            repaint_asked: false,
            time: 0.0,
        }
    }

    /// Run one frame for each list of events.
    pub fn run(&mut self, frames: Vec<Vec<egui::Event>>) {
        for events in frames {
            self.frame(egui::Modifiers::NONE, events);
        }
    }

    /// Run one frame over `events` with `modifiers` held as the frame begins.
    pub fn frame(&mut self, modifiers: egui::Modifiers, events: Vec<egui::Event>) {
        self.time += 1.0 / 60.0;
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            time: Some(self.time),
            modifiers,
            events,
            ..Default::default()
        };
        // egui runs a frame again when a pass asks to discard its layout, and hands the second
        // pass no events; the window clears what it answered and applied as each pass begins, so
        // each pass's is read before the next runs. Read only after the frame, a key the first
        // pass answered was lost whenever a layout change landed on its frame.
        let (app, answered, applied) = (&mut self.app, &mut self.answered, &mut self.applied);
        let out = self.ctx.run_ui(raw, |ui| {
            app.draw(ui);
            answered.extend_from_slice(app.keys_answered());
            applied.extend_from_slice(app.verbs_applied());
        });
        self.drawn.clear();
        for clipped in &out.shapes {
            collect_placed_text(&clipped.shape, &mut self.drawn);
        }
        self.commands.extend(out.platform_output.commands);
        self.repaint_asked = out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|root| root.repaint_delay.is_zero());
        if let Some(root) = out.viewport_output.get(&egui::ViewportId::ROOT) {
            self.viewport_commands.extend(root.commands.iter().cloned());
        }
    }

    /// Run one frame carrying a root `ViewportEvent::Close` request, returning
    /// the viewport commands emitted on that frame.
    pub fn request_close(&mut self) -> Vec<egui::ViewportCommand> {
        self.time += 1.0 / 60.0;
        let mut raw = egui::RawInput {
            screen_rect: Some(self.screen),
            time: Some(self.time),
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        let (app, answered, applied) = (&mut self.app, &mut self.answered, &mut self.applied);
        let out = self.ctx.run_ui(raw, |ui| {
            app.draw(ui);
            answered.extend_from_slice(app.keys_answered());
            applied.extend_from_slice(app.verbs_applied());
        });
        self.drawn.clear();
        for clipped in &out.shapes {
            collect_placed_text(&clipped.shape, &mut self.drawn);
        }
        self.commands.extend(out.platform_output.commands);
        let root_cmds = out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|root| root.commands.clone())
            .unwrap_or_default();
        self.viewport_commands.extend(root_cmds.iter().cloned());
        root_cmds
    }

    /// Press a binding's keystrokes as a keyboard brings them, a frame a
    /// stroke, then settle. [`Window::answered`] holds what they performed.
    pub fn press(&mut self, keystrokes: &'static str) {
        self.answered.clear();
        for (modifiers, events) in events_for(keystrokes) {
            self.frame(modifiers, events);
        }
        self.settle();
    }

    /// Open the console where it is put away, by its key.
    pub fn open_console(&mut self) {
        super::harness::open_console(self, |w| &w.app, |w, e| w.run(vec![e]));
    }

    /// Put the console on `tab`, opened first where it is put away.
    pub fn console_tab(&mut self, tab: super::harness::ConsoleTab) {
        super::harness::open_console_tab(self, tab, |w| &w.app, |w, e| w.run(vec![e]));
    }

    /// Two frames with no input.
    pub fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new()]);
    }

    /// Let `secs` pass, as for a toast to expire, and settle.
    pub fn wait(&mut self, secs: f64) {
        self.time += secs;
        self.settle();
    }

    /// Press `key`, then a frame for what it did.
    pub fn key(&mut self, key: egui::Key) {
        self.run(vec![vec![press(key)], Vec::new()]);
    }

    /// Press `key` with `modifiers` held, then a frame for what it did.
    pub fn chord(&mut self, modifiers: egui::Modifiers, key: egui::Key) {
        self.run(vec![vec![chord(modifiers, key)], Vec::new()]);
    }

    /// Type `text`, then a frame for what it did.
    pub fn type_text(&mut self, text: &str) {
        self.run(vec![vec![egui::Event::Text(text.to_owned())], Vec::new()]);
    }

    /// Choose `longname` as a menu item does, through the window's queue, and
    /// settle. [`Window::applied`] holds what the window then performed.
    pub fn choose(&mut self, longname: &'static str) {
        self.applied.clear();
        self.app.open_queue().ask_verb(longname);
        self.settle();
    }

    /// A click at `at`: the pointer moved there, pressed and released, and the
    /// frames after it settled.
    pub fn click(&mut self, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![vec![egui::Event::PointerMoved(at)]]);
        self.run(vec![vec![button(true)], vec![button(false)]]);
        self.settle();
    }

    /// Open a short list's menu and click the item reading `words`.
    pub fn choose_from_list_menu(&mut self, words: &str) {
        let menu = self.app.list_menu().expect("a short list has a menu");
        self.click(menu.center());
        self.settle();
        let at = self
            .drawn
            .iter()
            .rev()
            .find(|(_, said)| said == words)
            .unwrap_or_else(|| panic!("the menu offers no {words:?}"))
            .0;
        self.click(at.center());
        self.settle();
    }

    /// Expand the navigator spine from Thin to List so its full rows and graph
    /// chip are drawn.
    pub fn expand_spine(&mut self) {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            self.press("cmd-shift-b");
        }
    }

    /// Put the graph on the canvas by the chip in the spine's head, if it is
    /// not there. Answers whether the graph holds the canvas.
    pub fn graph_to_canvas(&mut self) -> bool {
        if self.app.graph_on_canvas() {
            return true;
        }
        self.expand_spine();
        let Some(chip) = self.app.spine_rows().iter().find_map(|r| r.chip) else {
            return false;
        };
        self.click(chip.rect.center());
        self.app.graph_on_canvas()
    }

    /// Ask the window's queue to open `path`, run the frames that take it, and
    /// confirm the Add sources sheet if opening a multi-file folder raised it.
    pub fn open_path(&mut self, path: &Path) {
        self.app
            .open_queue()
            .push(OpenRequest::Path(path.to_path_buf()));
        self.settle();
        if self.app.sources_browser().is_some() {
            self.key(egui::Key::Enter);
        }
        self.settle();
    }

    /// What the window raised and toasted, for a failed assertion to quote.
    pub fn said(&self) -> String {
        self.app
            .notifications()
            .iter()
            .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Every text in `shape`, with where it was drawn.
fn collect_placed_text(shape: &egui::epaint::Shape, into: &mut Vec<(egui::Rect, String)>) {
    match shape {
        egui::epaint::Shape::Text(t) => into.push((
            t.galley.rect.translate(t.pos.to_vec2()),
            t.galley.text().to_string(),
        )),
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_placed_text(s, into);
            }
        }
        _ => {}
    }
}

/// The egui key a registry key token names, when egui has one: a sign such as
/// `&` has none, and is typed as text alone.
fn egui_key(token: &str) -> Option<egui::Key> {
    let named = match token {
        "space" => Some(egui::Key::Space),
        "escape" => Some(egui::Key::Escape),
        "enter" => Some(egui::Key::Enter),
        "tab" => Some(egui::Key::Tab),
        "backspace" => Some(egui::Key::Backspace),
        "delete" => Some(egui::Key::Delete),
        "left" => Some(egui::Key::ArrowLeft),
        "right" => Some(egui::Key::ArrowRight),
        "up" => Some(egui::Key::ArrowUp),
        "down" => Some(egui::Key::ArrowDown),
        "home" => Some(egui::Key::Home),
        "end" => Some(egui::Key::End),
        "pageup" => Some(egui::Key::PageUp),
        "pagedown" => Some(egui::Key::PageDown),
        "[" => Some(egui::Key::OpenBracket),
        "]" => Some(egui::Key::CloseBracket),
        _ => egui::Key::from_name(token).or_else(|| egui::Key::from_name(&token.to_uppercase())),
    };
    assert!(
        named.is_some() || token.chars().count() == 1,
        "no egui key for the registry's `{token}`"
    );
    named
}

/// The frames a keyboard brings for a binding's keystrokes: one a stroke, each
/// with its key event and, for a printable stroke with no command, control or
/// alt held, the text it types. The modifiers are the frame's as well as the
/// event's, which the copy chord's handler reads.
pub fn events_for(keystrokes: &'static str) -> Vec<(egui::Modifiers, Vec<egui::Event>)> {
    brightfield_keys::parse_keystrokes(keystrokes)
        .into_iter()
        .map(|stroke| {
            let mut modifiers = egui::Modifiers::NONE;
            if stroke.command {
                modifiers |= egui::Modifiers::COMMAND;
                if cfg!(target_os = "macos") {
                    modifiers |= egui::Modifiers::MAC_CMD;
                }
            }
            if stroke.control {
                modifiers |= egui::Modifiers::CTRL;
            }
            if stroke.alt {
                modifiers |= egui::Modifiers::ALT;
            }
            if stroke.shift {
                modifiers |= egui::Modifiers::SHIFT;
            }
            let mut events: Vec<egui::Event> = egui_key(stroke.key)
                .map(|key| chord(modifiers, key))
                .into_iter()
                .collect();
            let typed = !(stroke.command || stroke.control || stroke.alt);
            let text = match stroke.key {
                "space" => Some(" ".to_owned()),
                key if key.chars().count() == 1 => Some(if stroke.shift {
                    key.to_uppercase()
                } else {
                    key.to_owned()
                }),
                _ => None,
            };
            if let (true, Some(text)) = (typed, text) {
                events.push(egui::Event::Text(text));
            }
            (modifiers, events)
        })
        .collect()
}

/// **Put the window where `need` is met**, where a key or a call can: a
/// selection applied, a column kept, a table or a join selected in the model.
/// A need the scene itself meets or does not is left as it stands. Answers
/// whether the window now meets the need, as far as this arranged it.
pub fn arrange(win: &mut Window, need: Need) -> bool {
    match need {
        Need::Sources(_) | Need::Grant(_) => true,
        Need::Column(_) => select_a_column(win),
        Need::Selected(selected) => match selected {
            Selected::ModelTable => {
                let Some(pane) = win.app.model_pane_mut() else {
                    return false;
                };
                let Some(card) = pane.layout().cards.first() else {
                    return false;
                };
                let dataset = card.dataset.clone();
                pane.focus.selected = Some(Selection::Dataset(dataset));
                true
            }
            Selected::ModelJoin => {
                let Some(pane) = win.app.model_pane_mut() else {
                    return false;
                };
                let Some(edge) = pane.layout().edges.first() else {
                    return false;
                };
                let relationship = edge.relationship.clone();
                pane.focus.selected = Some(Selection::Relationship(relationship));
                true
            }
            Selected::GridCell | Selected::GridColumn => click_a_grid_cell(win),
            Selected::Asset => select_an_asset(win),
            Selected::Step => select_a_removable_step(win),
            Selected::Chart => show_chart(win),
            Selected::Protocol
            | Selected::Graph
            | Selected::Rows
            | Selected::NodeRows
            | Selected::Model
            | Selected::GridRows => true,
        },
        Need::Condition(condition) => match condition {
            Condition::SelectionHeld => hold_a_selection(win),
            Condition::EditToTakeBack | Condition::UnsavedWork | Condition::ExploratoryMove => {
                keep_a_column(win)
            }
            Condition::ShelfDrawn => show_chart(win),
            Condition::EditorChanges => type_in_the_editor(win),
            Condition::ProtocolToRun
            | Condition::ProtocolFolder
            | Condition::Trusted
            | Condition::TakesSources
            | Condition::FileToReload
            | Condition::NotRunning
            | Condition::SecretsSupplied
            | Condition::RowsReachable
            | Condition::ProtocolSource
            | Condition::EditableProtocol
            | Condition::ViewRecorded
            | Condition::LoadedTable
            | Condition::PlacesShown
            | Condition::ChartOpens
            | Condition::DraftOpens
            | Condition::NodeRun
            | Condition::CanvasSplits
            | Condition::RowsFitASheet
            | Condition::ReportToExport
            | Condition::ProtocolTests
            | Condition::WhereEditable
            | Condition::TwoModelTables
            | Condition::GraphFilterDrawn => true,
            Condition::ChartToRename => open_a_draft(win),
            Condition::ChartToPlace => save_a_chart(win),
            Condition::RowsMarked => mark_a_row(win),
            Condition::ColumnHasNulls => click_a_cell_with_nulls(win),
            Condition::AnotherTable | Condition::AnotherTableSharingAColumn => {
                keep_a_second_table(win)
            }
        },
    }
}

/// Mark the row under the grid's cursor, so the table holds a mark.
fn mark_a_row(win: &mut Window) -> bool {
    if win.app.chart_doc().row_marks().here().is_empty() {
        click_a_grid_cell(win);
        win.app.open_queue().ask_verb("mark-row-flagged");
        win.settle();
    }
    !win.app.chart_doc().row_marks().here().is_empty()
}

/// Open a new chart over the table or view in focus, as New chart does, so
/// the canvas holds a chart a rename can name.
fn open_a_draft(win: &mut Window) -> bool {
    if win.app.draft().is_some() {
        return true;
    }
    win.app.open_queue().ask_verb("new-chart");
    win.settle();
    win.app.draft().is_some()
}

/// Save a new chart over the table or view in focus, picked from the
/// suggestion four-square, so a saved chart of the Protocol's `charts/` folder
/// holds the canvas.
fn save_a_chart(win: &mut Window) -> bool {
    if !open_a_draft(win) {
        return false;
    }
    let ctx = win.ctx.clone();
    if !win.app.pick_suggestion(&ctx, 0) {
        return false;
    }
    win.settle();
    win.press("cmd-s");
    win.settle();
    matches!(
        win.app.availability_of("add-chart-to-dashboard"),
        Some(brightfield_keys::Availability::Available)
    )
}

/// Switch from the calm Grid opening to the table's generated Chart when a
/// live chart is available behind it.
fn show_chart(win: &mut Window) -> bool {
    if win.app.front_door_is_live() || !win.app.chart_doc().is_live() {
        return false;
    }
    if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        win.press("cmd-alt-c");
    }
    win.app.shelf_band().is_some()
        || !matches!(
            win.app.canvas_holds().view(),
            Some(brightfield_shell::protocol::NodeView::Grid)
        )
}

/// Select a column as a person does, which puts the Outline's cursor on it: a
/// click on the first row of the Columns tab when the grid holds the canvas
/// and the tab is drawn, or the first tile's column chosen on the dashboard,
/// as a press on its plot chooses it, when the dashboard does.
fn select_a_column(win: &mut Window) -> bool {
    if win.app.protocol_model().outline_column().is_some() {
        return true;
    }
    let row = win
        .app
        .column_explorer_drawn()
        .and_then(|drawn| drawn.rows.first())
        .map(|row| row.rect);
    if let Some(row) = row {
        win.click(row.center());
    } else {
        let Some(column) = win
            .app
            .chart_doc()
            .tile_columns()
            .first()
            .map(|c| c.column.clone())
        else {
            return false;
        };
        win.app.chart_doc_mut().select_column(&column);
        win.settle();
    }
    win.app.protocol_model().outline_column().is_some()
}

/// Click a cell of the grid's first drawn row, which puts the cursor on it and
/// gives the grid the keys.
pub fn click_a_grid_cell(win: &mut Window) -> bool {
    if win.app.front_door_is_live() {
        return false;
    }
    let Some(drawn) = win.app.chart_doc().grid_drawn().cloned() else {
        return false;
    };
    let Some((_, line, line_clip)) = drawn.row_cells.first() else {
        return false;
    };
    let y = line.intersect(*line_clip).center().y;
    // Try column 1 first when present (numeric columns right-align their label
    // off the cell's centre, avoiding a left-aligned string label intercepting
    // the click), then fall back across every drawn column.
    let order = drawn
        .header_cells
        .get(1)
        .into_iter()
        .chain(drawn.header_cells.iter());
    for (_, head, head_clip) in order {
        let x = head.intersect(*head_clip).center().x;
        win.click(egui::pos2(x, y));
        if win.app.chart_doc().grid_cursor_on_cell() {
            return true;
        }
    }
    false
}

/// Click a cell of the first column with missing values, in a scene whose
/// loaded table has one, which puts the grid's cursor on that column.
fn click_a_cell_with_nulls(win: &mut Window) -> bool {
    let Some(col) = win
        .app
        .protocol_model()
        .columns()
        .iter()
        .position(|c| c.nulls > 0)
    else {
        return false;
    };
    let Some(drawn) = win.app.chart_doc().grid_drawn().cloned() else {
        return false;
    };
    let (Some((_, head, head_clip)), Some((_, line, line_clip))) = (
        drawn.header_cells.iter().find(|(at, _, _)| *at == col),
        drawn.row_cells.first(),
    ) else {
        return false;
    };
    let at = egui::pos2(
        head.intersect(*head_clip).center().x,
        line.intersect(*line_clip).center().y,
    );
    win.click(at);
    win.app.chart_doc().grid_cursor_on_cell()
}

/// Keep a step of the data file's table, its first ten rows, as an operation
/// keeps its draft, so the Protocol holds a second table, then put the loaded
/// table's grid back in front, with a column selected in it again when one was
/// before: opening another grid lets go of the column.
fn keep_a_second_table(win: &mut Window) -> bool {
    let Some(table) = win.table.clone() else {
        return false;
    };
    let had_a_column = win.app.chart_doc().grid_cursor_on_cell()
        || win.app.protocol_model().outline_column().is_some();
    let request = brightfield_shell::operation::StepRequest {
        long_name: "limit-rows".to_string(),
        on: Some(table.clone()),
        reads: Vec::new(),
        args: vec![("count".to_string(), "10".to_string())],
    };
    let ctx = win.ctx.clone();
    let model = format!("SELECT * FROM {table} LIMIT 10");
    if !win
        .app
        .keep_draft(&ctx, format!("{table}_first_10"), request, model)
    {
        return false;
    }
    // The kept step's grid is in front; the loaded table's grid goes back in
    // front of it, its rows held, with the step as the second table.
    win.settle();
    win.expand_spine();
    let rows = win.app.spine_rows().to_vec();
    let Some(asset) = rows
        .iter()
        .find(|row| row.role == SpineRole::Asset && row.label == table)
    else {
        return false;
    };
    win.click(asset.rect.center());
    win.settle();
    wait_for_the_grid(win) && (!had_a_column || click_a_grid_cell(win))
}

/// Draw frames until a grid is drawn, for up to a minute: a table's rows are read on a worker,
/// and its grid is drawn once they land.
fn wait_for_the_grid(win: &mut Window) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.chart_doc().grid_drawn().is_none() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.settle();
    }
    true
}

/// The commands that act on a column of map shapes, which a table read from a CSV has none of:
/// over one, each is available and answers with a sentence saying what it needs. Four need one
/// column of shapes, and `test-geometry-relation` needs two. The operations that ask the spine for
/// a second table first are left out, as they ask before they look for shapes.
const ACTS_ON_SHAPES: [&str; 5] = [
    "measure-geometry",
    "buffer-geometry",
    "transform-geometry",
    "test-geometry-relation",
    "grid-cell",
];

/// Keep a typed statement that adds two columns of map shapes to the data file's table, and put
/// the grid's cursor in the rows it gives.
fn keep_a_table_of_shapes(win: &mut Window) -> bool {
    let Some(table) = win.table.clone() else {
        return false;
    };
    win.press("space");
    win.type_text(&format!(
        "select 'POINT (1 2)'::GEOMETRY as here, 'POINT (3 4)'::GEOMETRY as there, * from {table}"
    ));
    if !win
        .app
        .finish_typed_reads(std::time::Duration::from_secs(60))
    {
        return false;
    }
    win.press("cmd-enter");
    !win.app.chart_doc().typed_steps().is_empty()
        && wait_for_the_grid(win)
        && click_a_grid_cell(win)
}

/// Select an asset on the spine by a click on its row.
fn select_an_asset(win: &mut Window) -> bool {
    win.expand_spine();
    let row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset)
        .cloned();
    let Some(row) = row else {
        return false;
    };
    win.click(row.rect.center());
    true
}

/// Keep a statement as a step, save it, and select what it makes on the spine
/// with the graph on the canvas: a step `d d` can remove.
fn select_a_removable_step(win: &mut Window) -> bool {
    if win.app.protocol_model().removable_step().is_some() {
        return true;
    }
    let Some(table) = win.table.clone() else {
        return false;
    };
    win.press("space");
    win.type_text(&format!(
        "select house_age, count(*) as n from {table} group by house_age"
    ));
    if !win
        .app
        .finish_typed_reads(std::time::Duration::from_secs(60))
    {
        return false;
    }
    win.press("cmd-enter");
    let Some(step) = win
        .app
        .chart_doc()
        .typed_steps()
        .last()
        .map(|s| s.name.clone())
    else {
        return false;
    };
    win.press("cmd-s");
    if !win.graph_to_canvas() {
        return false;
    }
    let rows = win.app.spine_rows().to_vec();
    let made = rows
        .iter()
        .position(|r| r.role == SpineRole::Step && r.label == step)
        .and_then(|at| rows[at + 1..].iter().find(|r| r.role == SpineRole::Asset));
    let Some(made) = made else {
        return false;
    };
    win.click(made.rect.center());
    win.graph_to_canvas();
    win.app.protocol_model().removable_step().is_some()
}

/// Apply a selection to the first plot of a chart with a live session.
fn hold_a_selection(win: &mut Window) -> bool {
    use brightfield_engine::coordinator::Interaction;
    use brightfield_engine::SqlPredicate;
    use brightfield_spec::analysis::ComponentPath;

    if win.app.chart_doc().selection_active() {
        return true;
    }
    if win.app.front_door_is_live() || !win.app.chart_doc().is_live() {
        return false;
    }
    win.app
        .chart_doc_mut()
        .apply_interaction(Interaction::Select {
            name: "brush".to_string(),
            contributor: ComponentPath("root/hconcat[0]".to_string()),
            predicate: SqlPredicate::Expr("1 = 1".to_string()),
        })
        && win.app.chart_doc().selection_active()
}

/// Keep another column on x from the shelf, by its keys, and hand the keys
/// back to the pane: `e`, `x`, a step of the list's cursor, `Enter`, then
/// `Esc` until the band lets go.
pub fn keep_a_column(win: &mut Window) -> bool {
    if win.app.chart_doc().last_shelf_edit().is_some() {
        return true;
    }
    if win.app.front_door_is_live() {
        return false;
    }
    if win.app.shelf_band().is_none() && win.app.chart_doc().is_live() {
        win.press("cmd-alt-c");
    }
    if win.app.shelf_band().is_none() || !win.app.focus_pane(PaneKey::new(CHART)) {
        return false;
    }
    win.settle();
    let cursor = |win: &Window| {
        win.app
            .protocol_model()
            .column_list()
            .and_then(|list| list.cursor().map(str::to_owned))
    };
    win.press("e");
    win.press("x");
    let opened_on = cursor(win);
    for step in ["j", "k"] {
        if cursor(win) != opened_on {
            break;
        }
        win.press(step);
    }
    if cursor(win).is_none() || cursor(win) == opened_on {
        return false;
    }
    win.press("enter");
    for _ in 0..4 {
        if !win.app.shelf_holds_keys() {
            break;
        }
        win.press("escape");
    }
    win.app.chart_doc().last_shelf_edit().is_some()
}

/// Which scene constructor [`scene_for`] tries first for a command.
///
/// Sweeps can partition their commands by this kind so nextest runs the
/// scene groups side by side without building the same template twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneKind {
    Door,
    DataFile,
    Crosswalk,
    OwnFiles,
    LiveChart,
}

impl SceneKind {
    const fn index(self) -> usize {
        match self {
            Self::Door => 0,
            Self::DataFile => 1,
            Self::Crosswalk => 2,
            Self::OwnFiles => 3,
            Self::LiveChart => 4,
        }
    }
}

/// The scene kind [`scene_for`] tries first for `longname` in `context`, read
/// from the command's declared needs and context.
pub fn preferred_scene(longname: &'static str, context: BindingContext) -> SceneKind {
    let reg = brightfield_keys::registry();
    let verb = reg
        .iter()
        .find(|v| v.longname == longname)
        .unwrap_or_else(|| panic!("{longname} is not in the registry"));
    preferred_scene_for_verb(verb, context)
}

fn preferred_scene_for_verb(
    verb: &brightfield_keys::VerbEntry,
    context: BindingContext,
) -> SceneKind {
    verb.needs
        .iter()
        .find_map(|r| match r.need {
            Need::Selected(Selected::Model | Selected::ModelTable | Selected::ModelJoin)
            | Need::Condition(Condition::TwoModelTables)
            | Need::Sources(2..) => Some(SceneKind::OwnFiles),
            Need::Selected(Selected::Graph) => Some(SceneKind::Crosswalk),
            Need::Condition(Condition::SelectionHeld) => Some(SceneKind::LiveChart),
            Need::Selected(Selected::Step)
            | Need::Condition(Condition::ColumnHasNulls | Condition::TakesSources)
            | Need::Column(_) => Some(SceneKind::DataFile),
            _ => None,
        })
        .unwrap_or_else(|| match context {
            BindingContext::Protocol => SceneKind::Crosswalk,
            BindingContext::Shelf
            | BindingContext::Grid
            | BindingContext::Versions
            | BindingContext::Browser
            | BindingContext::Editor
            | BindingContext::SpinePick => SceneKind::DataFile,
            BindingContext::Global | BindingContext::Workspace => {
                if verb.needs.iter().any(|r| {
                    matches!(
                        r.need,
                        Need::Selected(_) | Need::Condition(_) | Need::Sources(_) | Need::Column(_)
                    )
                }) {
                    SceneKind::DataFile
                } else {
                    SceneKind::Door
                }
            }
        })
}

/// **A window in which `longname` can act**: the first of the scenes in which,
/// once each of the command's needs is arranged, the window reads it available.
/// Panics naming the command when no scene does.
pub fn scene_for(longname: &'static str, context: BindingContext) -> Window {
    SEED_DESCRIPTIONS.store(true, Ordering::Relaxed);
    let reg = brightfield_keys::registry();
    let verb = reg
        .iter()
        .find(|v| v.longname == longname)
        .unwrap_or_else(|| panic!("{longname} is not in the registry"));
    // `data_file_with_nulls` stands in for the single-table own-files scene:
    // its 3-row table without coordinates builds and clones without bundled
    // country boundaries and already carries missing values for `fill-nulls`.
    // `data_file` (California Housing) stays last as a fallback.
    let all_scenes: [fn() -> Window; 6] = [
        door,
        data_file_with_nulls,
        crosswalk,
        own_files,
        || live_chart("crossfilter.yaml"),
        data_file,
    ];
    let mut order: Vec<usize> = (0..all_scenes.len()).collect();
    // Remember per process which scene made `(context, longname)` available so
    // a command with several bindings tries its winning scene first.
    static WINNER: OnceLock<Mutex<HashMap<(u8, &'static str), usize>>> = OnceLock::new();
    let ctx_id = match context {
        BindingContext::Workspace => 0,
        BindingContext::Editor => 1,
        BindingContext::Protocol => 2,
        BindingContext::Shelf => 3,
        BindingContext::Grid => 4,
        BindingContext::Versions => 5,
        BindingContext::Browser => 6,
        BindingContext::SpinePick => 7,
        BindingContext::Global => 8,
    };
    let winners = WINNER.get_or_init(|| Mutex::new(HashMap::new()));
    let first = winners
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(ctx_id, longname))
        .copied()
        .unwrap_or_else(|| preferred_scene_for_verb(verb, context).index());
    order.swap(0, first);
    let mut said = Vec::new();
    for idx in order {
        let mut win = all_scenes[idx]();
        for requirement in verb.needs {
            arrange(&mut win, requirement.need);
        }
        if ACTS_ON_SHAPES.contains(&longname) && !keep_a_table_of_shapes(&mut win) {
            said.push("no table of shapes could be kept".to_owned());
            continue;
        }
        win.settle();
        match win.app.availability_of(longname) {
            Some(Availability::Available) => {
                winners
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert((ctx_id, longname), idx);
                return win;
            }
            other => said.push(format!("{other:?}")),
        }
    }
    panic!("no scene makes {longname} available: {}", said.join("; "));
}

/// **Give the keys to where `context`'s bindings are read**, in a window
/// [`scene_for`] chose for `longname`. Answers nothing: a window that could
/// not be brought there fails the sweep's own assertion, which names the key.
pub fn hold_keys(win: &mut Window, context: BindingContext, longname: &'static str) {
    let chart = !win.app.front_door_is_live()
        && !win.app.graph_on_canvas()
        && win.app.model_pane().is_none();
    match context {
        // Global keys are read wherever the keys are.
        BindingContext::Global => {}
        // The Workspace's are the canvas's: the hero's pane takes focus when a
        // chart holds the canvas.
        BindingContext::Workspace => {
            if chart {
                win.app.focus_pane(PaneKey::new(CHART));
                win.settle();
            }
        }
        // The Protocol's are the graph's while it holds the canvas, and the
        // Outline's otherwise. The three that put a column on a channel act
        // from the Outline, over a chart.
        BindingContext::Protocol => {
            let from_outline = longname.starts_with("put-column-on-");
            if from_outline {
                win.expand_spine();
                show_chart(win);
            } else {
                win.graph_to_canvas();
            }
            if !win.app.graph_on_canvas() {
                win.app.focus_pane(PaneKey::new(OUTLINE));
                win.settle();
            }
        }
        // The Shelf's: the hero focused, `e` for the band, `x` for the list of
        // x's columns, and the list turned to its settings for the verb that
        // acts on a settings row. A label's cell is drawn for a text mark and
        // a size's for a dot, so their keys are pressed over that mark.
        BindingContext::Shelf => {
            show_chart(win);
            win.app.focus_pane(PaneKey::new(CHART));
            win.settle();
            match longname {
                "go-to-label-cell" => chart_a_column_by_city(win, "text"),
                "go-to-size-cell" => chart_a_column_by_city(win, "dot"),
                _ => {}
            }
            win.press("e");
            win.press("x");
            if longname == "set-shelf-setting-to-auto" {
                win.press("tab");
            }
        }
        // The Grid's: a cell clicked.
        BindingContext::Grid => {
            click_a_grid_cell(win);
        }
        // The Versions panel's: a version saved, the console opened on the
        // panel, a press inside it, and its cursor on a row.
        BindingContext::Versions => {
            keep_a_column(win);
            win.press("cmd-s");
            win.console_tab(super::harness::ConsoleTab::Versions);
            if let Some(rail) = win.app.region_rect(LEDGER_RAIL) {
                win.click(rail.center());
            }
            win.press("j");
        }
        // The Browser's: the sources browser open, from the Outline's `A`.
        BindingContext::Browser => {
            win.expand_spine();
            win.app.focus_pane(PaneKey::new(OUTLINE));
            win.settle();
            win.press("shift-a");
        }
        // The spine's pick is open while an operation asks for a second table,
        // which the scenes here start none of: its keys are swept beside the
        // pick's own tests (`tests/spine_pick.rs`,
        // `every_spine_pick_key_is_answered`).
        BindingContext::SpinePick => {}
        // The Editor's: the console opened on the editor and a click in its text.
        BindingContext::Editor => {
            win.console_tab(super::harness::ConsoleTab::Editor);
            win.app
                .focus_pane(PaneKey::new(brightfield_shell::editor::EDITOR));
            win.settle();
            if let Some(rail) = win.app.region_rect(LEDGER_RAIL) {
                let body_top = rail.top() + brightfield_workbench::chrome::rail_selector_height();
                // Past the gutter's line numbers, which pass no click to a widget.
                win.click(egui::pos2(rail.left() + 150.0, body_top + 32.0));
            }
        }
    }
}

/// Put [`data_file_with_nulls`]'s city on x and its house age on y, from the
/// shelf, and make the chart's mark `mark`.
fn chart_a_column_by_city(win: &mut Window, mark: &str) {
    for (key, word) in [("x", "city"), ("y", "house_age"), ("m", mark)] {
        win.press("e");
        win.press(key);
        win.press("/");
        win.type_text(word);
        win.settle();
        win.press("enter");
        win.settle();
        while win.app.shelf_holds_keys() {
            win.press("escape");
        }
    }
}

/// Type a comment into the YAML editor and leave its text, so the editor holds
/// changes its file does not and no text field holds the keys. Answers whether
/// the window then holds them.
fn type_in_the_editor(win: &mut Window) -> bool {
    show_chart(win);
    hold_keys(win, BindingContext::Editor, "save-spec");
    win.type_text("# typed in the editor\n");
    win.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    win.settle();
    win.app.chart_doc().editor_buffer().is_some()
}

/// The front door: nothing open.
pub fn door() -> Window {
    let win = Window::open(Boot::empty());
    assert!(win.app.front_door_is_live(), "an empty boot is the door");
    win
}

/// A Protocol Brightfield made from one CSV, with its dashboard on the canvas.
pub fn data_file() -> Window {
    data_file_of("housing", "california_housing_sample.csv")
}

/// A data file whose columns have missing values, opened as `data_file` is.
pub fn data_file_with_nulls() -> Window {
    data_file_of("nulls", "with_nulls.csv")
}

/// A built own-files Protocol parked under `scratch()/templates/` so a process
/// that opens the same fixture more than once copies the Protocol folder and
/// its DuckDB file into a fresh unique folder instead of running `arc` and
/// FineType again for each window.
#[derive(Clone)]
struct BuiltTemplate {
    dir: PathBuf,
    db: PathBuf,
    protocol: brightfield_shell::own_files::OwnProtocol,
    table: Option<String>,
}

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

fn wal_path(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_os_string();
    name.push(".wal");
    PathBuf::from(name)
}

/// Build an own-files Protocol once from `source` and move it and its working
/// DuckDB file under `scratch()/templates/` so `scratch()/protocols/` holds
/// only the folders live windows open.
fn build_template(stem: &str, source: &Path) -> BuiltTemplate {
    let opened = brightfield_shell::data_file::open_all(&[source.to_path_buf()], &runner())
        .unwrap_or_else(|e| panic!("building scene template {stem}: {e}"));
    let (protocol, table) = match opened {
        brightfield_shell::data_file::Opened::OneTable(_, protocol) => {
            let table = protocol.sources.tables.first().map(|t| t.name.clone());
            (protocol, table)
        }
        brightfield_shell::data_file::Opened::Model(protocol) => (protocol, None),
    };
    let orig_dir = protocol.dir.clone();
    let orig_db =
        arc::spec::protocol_db_path(&orig_dir).expect("the built template has a working database");
    assert!(
        !orig_db.starts_with(&orig_dir),
        "expected an out-of-folder arc database for {}",
        orig_dir.display()
    );
    let _ = brightfield_shell::trust::Store::current().revoke(&orig_dir);

    let tag = unique(&format!("tpl_{stem}"));
    let tpl_dir = scratch().join("templates").join(&tag);
    std::fs::rename(&orig_dir, &tpl_dir).expect("move template Protocol into templates/");
    let tpl_db = scratch().join("templates").join(format!("{tag}.duckdb"));
    std::fs::rename(&orig_db, &tpl_db).expect("move template database into templates/");
    let orig_wal = wal_path(&orig_db);
    if orig_wal.is_file() {
        let _ = std::fs::rename(&orig_wal, wal_path(&tpl_db));
    }
    if let Some(key_dir) = orig_db.parent() {
        let _ = std::fs::remove_dir_all(key_dir);
    }

    let mut stored = protocol;
    stored.dir = tpl_dir.clone();
    BuiltTemplate {
        dir: tpl_dir,
        db: tpl_db,
        protocol: stored,
        table,
    }
}

/// Clone `tpl` into a fresh unique Protocol folder and DuckDB database, trust
/// it, and open a fresh headless window over it.
fn open_from_template(stem: &str, tpl: &BuiltTemplate) -> Window {
    let dest_dir = scratch().join("protocols").join(unique(stem));
    copy_dir_all(&tpl.dir, &dest_dir).expect("copy template Protocol folder");

    // Record the fresh folder's canonical path in `.sources.json` as rename does.
    let sources_path = dest_dir.join(".sources.json");
    if let Ok(text) = std::fs::read_to_string(&sources_path) {
        if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text) {
            if let (Ok(canon), Some(map)) = (dest_dir.canonicalize(), value.as_object_mut()) {
                map.insert(
                    "dir".to_string(),
                    serde_json::Value::String(canon.to_string_lossy().into_owned()),
                );
                let out = serde_json::to_string_pretty(&value).expect("format .sources.json");
                std::fs::write(&sources_path, format!("{out}\n")).expect("write .sources.json");
            }
        }
    }

    let dest_db =
        arc::spec::protocol_db_path(&dest_dir).expect("the cloned Protocol has a working database");
    assert_ne!(dest_db, tpl.db, "cloned database must not alias template");
    if let Some(parent) = dest_db.parent() {
        std::fs::create_dir_all(parent).expect("create arc database key dir");
        std::fs::write(
            parent.join("protocol-path"),
            format!("{}\n", dest_dir.display()),
        )
        .expect("write protocol-path");
    }
    std::fs::copy(&tpl.db, &dest_db).expect("copy template DuckDB database");
    let tpl_wal = wal_path(&tpl.db);
    if tpl_wal.is_file() {
        std::fs::copy(&tpl_wal, wal_path(&dest_db)).expect("copy template DuckDB wal");
    }

    brightfield_shell::trust::Store::current()
        .trust(&dest_dir)
        .expect("trust cloned Protocol");

    let mut protocol = tpl.protocol.clone();
    protocol.dir = dest_dir;

    let mut win = Window::open_unsettled(
        Boot::empty(),
        Some(runner()),
        SEED_DESCRIPTIONS.load(Ordering::Relaxed),
    );
    let ctx = win.ctx.clone();
    win.app
        .adopt_own_protocol(&ctx, protocol)
        .unwrap_or_else(|e| panic!("adopting cloned {stem} Protocol failed: {e}"));
    win.settle();
    win.table = tpl.table.clone();
    win
}

fn cached_template(key: String, build: impl FnOnce() -> BuiltTemplate) -> BuiltTemplate {
    static TEMPLATES: OnceLock<Mutex<HashMap<String, BuiltTemplate>>> = OnceLock::new();
    let map = TEMPLATES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(existing) = map
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
        .cloned()
    {
        return existing;
    }
    let built = build();
    let mut guard = map
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.entry(key).or_insert(built).clone()
}

/// A copy of the fixture `file` under `tests/data/`, named from `stem`, opened
/// on its dashboard.
pub fn data_file_of(stem: &str, file: &str) -> Window {
    scratch();
    let tpl = cached_template(format!("file:{stem}:{file}"), || {
        let name = unique(stem);
        let folder = scratch().join("input").join(&name);
        std::fs::create_dir_all(&folder).expect("an input folder");
        let csv = folder.join(format!("{name}.csv"));
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data")
                .join(file),
            &csv,
        )
        .expect("the fixture copies");
        build_template(stem, &csv)
    });
    let win = open_from_template(stem, &tpl);
    assert!(
        win.app.chart_doc().is_live(),
        "the data file's dashboard is drawn: {}",
        win.said()
    );
    win
}

/// The table [`two_tables`] opens as, and the second table its last run made,
/// each as the graph spells it.
pub const TWO_TABLES_OPENED: &str = "asset.prices.prices";
pub const TWO_TABLES_BANDS: &str = "asset.prices.price_bands";

/// **A Protocol of two tables that has been run**: a folder holding the data
/// file `prices.csv`, a manifest naming the database a run left, and that
/// database with both `prices` and `price_bands` in it. The file opens as
/// `prices`, with the chart and dashboard files of the folder hung on the
/// graph after its own dashboard. Each of `files` is written into the folder
/// first, with `{dir}` in its text spelling the folder.
pub fn two_tables(stem: &str, files: &[(&str, &str)]) -> Window {
    two_tables_in(stem, files, true)
}

/// The Protocol of [`two_tables`] as a data file opened and not yet saved:
/// its folder holds the data file alone, with no manifest and no run, so no
/// node but the table it opened as has rows to read.
pub fn two_tables_unsaved(stem: &str) -> Window {
    two_tables_in(stem, &[], false)
}

fn two_tables_in(stem: &str, files: &[(&str, &str)], saved: bool) -> Window {
    let dir = scratch()
        .join("input")
        .join(format!("{}-{}", unique(stem), std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    std::fs::write(dir.join("prices.csv"), "price,beds\n10,1\n20,2\n30,3\n").expect("the table");
    if saved {
        std::fs::write(dir.join("arcform.yaml"), "name: prices\ndb: local.duckdb\n")
            .expect("the manifest");
        let conn = duckdb::Connection::open(dir.join("local.duckdb")).expect("the database");
        conn.execute_batch(
            "CREATE TABLE prices AS SELECT * FROM (VALUES (10, 1), (20, 2), (30, 3)) t(price, beds);
             CREATE TABLE price_bands AS SELECT * FROM (VALUES ('low', 7001), ('high', 7002)) t(band, total);",
        )
        .expect("the run's tables");
        drop(conn);
    }
    for (rel, text) in files {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        let text = text.replace("{dir}", &dir.to_string_lossy());
        std::fs::write(path, text).expect("the file writes");
    }
    let data = dir.join("prices.csv");
    let mut boot = Boot::data_file(&data.to_string_lossy()).expect("the file opens");
    let manifest = "name: prices\n\
                    engine: duckdb\n\
                    steps:\n  \
                    - name: load\n    \
                    sql: models/load.sql\n    \
                    depends_on:\n      \
                    - './prices.csv'\n    \
                    produces:\n      \
                    - prices\n  \
                    - name: bands\n    \
                    sql: models/bands.sql\n    \
                    produces:\n      \
                    - price_bands\n";
    let models = [
        (
            "models/load.sql",
            "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
        ),
        (
            "models/bands.sql",
            "CREATE OR REPLACE TABLE price_bands AS SELECT 'low' AS band, 7001 AS total;\n",
        ),
    ];
    let mut inputs = brightfield_shell::protocol::load_protocol_str(manifest, &models)
        .unwrap_or_else(|e| panic!("the two-table manifest loads: {e}"));
    let table = boot.protocol.table.clone().expect("the file holds a table");
    assert_eq!(table, TWO_TABLES_OPENED);
    inputs.hold_table(table);
    inputs.add_chart_files(&brightfield_shell::chart_files::chart_files_in(
        &dir,
        Some("prices"),
    ));
    inputs.columns = std::mem::take(&mut boot.protocol.columns);
    inputs.tiles = std::mem::take(&mut boot.protocol.tiles);
    inputs.source = boot.protocol.source.take();
    boot.protocol = inputs;
    Window::open(boot)
}

/// Click the spine's asset row labelled `node` to open its grid.
pub fn click_grid_under(win: &mut Window, node: &str) {
    win.expand_spine();
    let rows = win.app.spine_rows().to_vec();
    let asset = rows
        .iter()
        .find(|row| row.role == SpineRole::Asset && row.label == node)
        .unwrap_or_else(|| {
            panic!(
                "the rail drew no asset row labelled {node:?}: {:?}",
                rows.iter().map(|r| (r.role, &r.label)).collect::<Vec<_>>()
            )
        });
    win.click(asset.rect.center());
}

/// The shipped crosswalk, with its graph on the canvas.
pub fn crosswalk() -> Window {
    let boot = Boot::start(starts::CROSSWALK, Flow::Vertical).expect("the crosswalk ships");
    let win = Window::open(boot);
    assert!(
        win.app.graph_on_canvas(),
        "the crosswalk did not put its graph on the canvas"
    );
    win
}

/// A Protocol Brightfield made from a folder of two tables, with the model
/// pane on the canvas.
pub fn own_files() -> Window {
    folder_of_tables(
        "shop",
        &[
            ("customers.csv", "id,name\n1,Ada\n2,Bo\n3,Cy\n"),
            ("orders.csv", "id,customer_id\n10,1\n11,2\n"),
        ],
    )
}

/// A folder of the tables in `files`, each a file name and its text, open on
/// its model. `stem` names the folder, and each caller passes one of its own.
pub fn folder_of_tables(stem: &str, files: &[(&str, &str)]) -> Window {
    scratch();
    let tpl = cached_template(format!("model:{stem}"), || {
        let folder = scratch().join("input").join(unique(stem));
        std::fs::create_dir_all(&folder).expect("an input folder");
        for (name, text) in files {
            std::fs::write(folder.join(name), text).expect("a table's file");
        }
        build_template(stem, &folder)
    });
    let win = open_from_template(stem, &tpl);
    assert!(
        win.app.model_pane().is_some(),
        "two tables open the model: {}",
        win.said()
    );
    win
}

/// A chart over `fixture` (a name under `examples/`), with a live session
/// behind it.
pub fn live_chart(fixture: &str) -> Window {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(fixture);
    let (live, composed) = live_spec(path.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("{fixture} loads live: {e}"));
    let mut boot = Boot::charts(composed);
    boot.live = Some(live);
    boot.spec_path = Some(path);
    let win = Window::open(boot);
    assert!(
        !win.app.graph_on_canvas(),
        "the fixture did not put its chart on the canvas"
    );
    win
}
