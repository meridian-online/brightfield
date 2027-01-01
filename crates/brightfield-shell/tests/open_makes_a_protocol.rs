//! Every open goes through the window's one queue, and opening data makes a Protocol of it in the
//! Protocols folder: a lone CSV becomes a Protocol of one source, read where it is, and a folder of
//! tables becomes a Protocol of several. A Protocol directory, including one an earlier Brightfield
//! saved beside its CSV, opens where it is and makes nothing.
//!
//! Every window here is headless, with the `brightfield-shell` binary cargo built as its runner.
//! The config directory, the Protocols folder and arc's directories point at a scratch folder of
//! this file's before anything reads them, so nothing is written under the home directory.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::support::harness::{housing, runner};
use brightfield_shell::data_file;
use brightfield_shell::design::Mode;
use brightfield_shell::open_queue::{route, OpenRequest, Route};
use brightfield_shell::overlays::CloseAnswer;
use brightfield_shell::protocol::{SpineRole, SpineRow};
use brightfield_shell::run::Runner;
use brightfield_shell::spine::SpineState;
use brightfield_shell::window::{Boot, Leaving, MeridianApp};

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-open-protocol-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        // Set once, before any test in this file reads them, and never changed.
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

fn protocols() -> PathBuf {
    scratch().join("protocols")
}

/// A folder of this test's own under the scratch input folder.
fn input(name: &str) -> PathBuf {
    let dir = scratch().join("input").join(name);
    std::fs::create_dir_all(&dir).expect("an input folder");
    dir
}

/// What a folder holds, by name, with each entry's size and modification time, so a file
/// rewritten in place shows as a change too.
fn listing(dir: &Path) -> BTreeSet<(String, u64, std::time::SystemTime)> {
    std::fs::read_dir(dir)
        .expect("the folder reads")
        .flatten()
        .map(|e| {
            let meta = e.metadata().expect("an entry's metadata");
            (
                e.file_name().to_string_lossy().into_owned(),
                meta.len(),
                meta.modified().expect("a modification time"),
            )
        })
        .collect()
}

/// The Protocols folder's entries whose name starts with `stem`.
fn protocols_named(stem: &str) -> Vec<String> {
    std::fs::read_dir(protocols())
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with(stem))
                .collect()
        })
        .unwrap_or_default()
}

/// The load steps' SQL in the Protocol at `dir`, one string per step.
fn load_steps(dir: &Path) -> Vec<String> {
    let manifest = std::fs::read_to_string(dir.join("arcform.yaml")).expect("a manifest");
    manifest
        .lines()
        .filter_map(|l| l.trim().strip_prefix("sql: "))
        .filter(|file| file.contains("_load_"))
        .map(|file| std::fs::read_to_string(dir.join(file)).expect("the load step's SQL"))
        .collect()
}

/// One headless window, its frames run through one context.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    /// Every title the window sent the OS, oldest first.
    titles: Vec<String>,
}

impl Window {
    fn new() -> Self {
        scratch();
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            titles: Vec::new(),
        };
        win.frame();
        win
    }

    fn frame(&mut self) {
        self.frame_with(Vec::new());
    }

    /// Press and release `key`, then let the window settle.
    fn key(&mut self, key: egui::Key) {
        let press = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame_with(vec![press(true), press(false)]);
        self.frame();
        self.frame();
    }

    fn frame_with(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        for viewport in out.viewport_output.values() {
            for command in &viewport.commands {
                if let egui::ViewportCommand::Title(title) = command {
                    self.titles.push(title.clone());
                }
            }
        }
    }

    /// Ask the window's queue to open `path`, and run the frames that take it.
    /// When opening a folder of two or more data files raises the Add sources
    /// sheet, confirms the pre-ticked files with Enter.
    fn open(&mut self, path: &Path) {
        self.app
            .open_queue()
            .push(OpenRequest::Path(path.to_path_buf()));
        self.frame();
        if self.app.sources_browser().is_some() {
            self.key(egui::Key::Enter);
        }
        self.frame();
    }

    /// Say what the window raised, so a failed open's own words reach the assertion.
    fn said(&self) -> String {
        self.app
            .notifications()
            .iter()
            .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

#[test]
fn a_csv_opens_as_a_protocol_in_the_protocols_folder() {
    let folder = input("housing");
    let csv = folder.join("california_housing.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let before = listing(&folder);

    let mut win = Window::new();
    win.open(&csv);

    let dir = protocols().join("california_housing");
    assert!(
        dir.join("arcform.yaml").is_file(),
        "the Protocol is made in the Protocols folder, named after its source: {}",
        win.said()
    );
    let loads = load_steps(&dir);
    assert_eq!(loads.len(), 1, "one source, one load step: {loads:?}");
    let absolute = std::path::absolute(&csv).expect("an absolute path");
    assert!(
        loads[0].contains(&*absolute.to_string_lossy()),
        "the load reads the CSV where it is: {}",
        loads[0]
    );
    assert_eq!(
        win.app.own_protocol().map(|p| p.dir.clone()),
        Some(dir.clone()),
        "the window holds the Protocol it made"
    );
    assert!(!win.app.front_door_is_live(), "the open replaced the door");
    assert!(win.app.model_pane().is_none(), "one table has no model");
    assert!(win.app.chart_doc().is_live(), "the dashboard is drawn");
    assert!(
        win.app.title().contains("california_housing"),
        "{}",
        win.app.title()
    );
    assert_eq!(
        listing(&folder),
        before,
        "nothing is written in the CSV's folder"
    );
}

#[cfg(unix)]
#[test]
fn a_csv_with_spaces_and_accents_in_a_read_only_folder_opens() {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = input("accents").join("Données brutes");
    std::fs::create_dir_all(&folder).expect("the folder");
    let csv = folder.join("houses 2024.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555))
        .expect("the folder made read-only");
    let before = listing(&folder);

    let mut win = Window::new();
    win.open(&csv);
    let after = listing(&folder);
    // Writable again, so the scratch folder can be removed by the next run.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755))
        .expect("the folder made writable");

    let dir = protocols().join("houses_2024");
    assert!(dir.join("arcform.yaml").is_file(), "{}", win.said());
    let loads = load_steps(&dir);
    assert_eq!(loads.len(), 1, "{loads:?}");
    assert!(
        loads[0].contains("Données brutes/houses 2024.csv"),
        "{}",
        loads[0]
    );
    assert!(win.app.chart_doc().is_live(), "{}", win.said());
    assert_eq!(after, before, "the read-only folder is unchanged");
}

#[test]
fn a_folder_of_two_tables_opens_the_model() {
    let folder = input("shop");
    std::fs::write(folder.join("customers.csv"), "id,name\n1,Ada\n2,Bo\n3,Cy\n").unwrap();
    std::fs::write(folder.join("orders.csv"), "id,customer_id\n10,1\n11,2\n").unwrap();

    let mut win = Window::new();
    win.open(&folder);

    let pane = win
        .app
        .model_pane()
        .unwrap_or_else(|| panic!("two tables open the model: {}", win.said()));
    assert_eq!(pane.protocol.sources.tables.len(), 2);
    assert_eq!(
        pane.protocol.dir,
        protocols().join("shop"),
        "the Protocol is made in the Protocols folder"
    );
    assert!(win.app.own_protocol().is_none(), "the model pane holds it");
}

/// The window and its header name the open Protocol as the title band's Name field does, not the
/// data file the grid reads, and a folder opened after a file re-titles the OS window rather than
/// leaving the file's Protocol named there.
#[test]
fn the_window_title_names_the_open_protocol() {
    let folder = input("titled");
    let csv = folder.join("titled_readings.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");

    let mut win = Window::new();
    win.open(&csv);
    win.frame();
    let name = win
        .app
        .own_protocol()
        .and_then(|p| p.dir.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| panic!("the CSV made a Protocol: {}", win.said()));
    assert_eq!(win.app.title(), name, "the header names the Protocol");
    assert_eq!(
        win.titles.last(),
        Some(&name),
        "the OS title names the Protocol"
    );
    assert!(
        !win.titles.iter().any(|t| t.ends_with(".parquet")),
        "the OS title never flashes the internal .parquet grid copy: {:?}",
        win.titles
    );

    let two = input("titled-two");
    std::fs::write(two.join("left.csv"), "id,name\n1,Ada\n2,Bo\n").unwrap();
    std::fs::write(two.join("right.csv"), "id,left_id\n10,1\n11,2\n").unwrap();
    win.open(&two);
    win.frame();
    let folder_name = win
        .app
        .model_pane()
        .and_then(|pane| pane.protocol.dir.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| panic!("two tables open the model: {}", win.said()));
    assert_eq!(win.app.title(), folder_name);
    assert_eq!(
        win.titles.last(),
        Some(&folder_name),
        "the OS title still names the Protocol opened before the folder"
    );
}

/// The run behind a Protocol a CSV just made is the preview its open started, the one the door
/// reads as previewed and not run, and the run log and its strip call it a preview too.
#[test]
fn the_run_an_open_previews_with_is_called_a_preview() {
    let folder = input("previewed");
    let csv = folder.join("previewed_readings.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");

    let mut win = Window::new();
    win.open(&csv);
    let dir = win
        .app
        .own_protocol()
        .map(|p| p.dir.clone())
        .unwrap_or_else(|| panic!("the CSV made a Protocol: {}", win.said()));
    let model = win.app.protocol_model();
    let run = model
        .run()
        .unwrap_or_else(|| panic!("the open's run is behind the Protocol: {}", win.said()));
    assert!(
        brightfield_shell::run::preview_ids(&dir).contains(&run.run_id),
        "the run behind it is the one the open marked as a preview"
    );
    assert!(model.run_is_preview());
    assert_eq!(model.last_run_label(), "last preview");
}

/// A link the window refuses says why in a banner titled for a link, not for a data file.
#[test]
fn a_link_is_refused_as_a_link() {
    let mut win = Window::new();
    win.app
        .open_queue()
        .push(OpenRequest::Link("brightfield://anything".to_string()));
    win.frame();
    win.frame();
    let titles: Vec<&str> = win
        .app
        .notifications()
        .iter()
        .map(|n| n.title.as_str())
        .collect();
    assert_eq!(
        titles,
        vec![brightfield_shell::window::LINK_NOTICE_TITLE],
        "{}",
        win.said()
    );
    assert!(
        win.said().contains("brightfield://anything"),
        "{}",
        win.said()
    );
}

/// The labels of the spine's rows as the Protocol opened, in the order it lists them.
fn spine_labels(win: &Window) -> Vec<String> {
    win.app
        .protocol_model()
        .spine()
        .into_iter()
        .map(|row| row.label)
        .collect()
}

/// The closed drawer under a table, where the spine keeps the steps that load its file, cast its
/// values and keep the ones that did not cast.
fn ingest_drawer(win: &Window) -> SpineRow {
    win.app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|row| row.role == SpineRole::PlumbingDrawer)
        .unwrap_or_else(|| panic!("no drawer in {:?}", spine_labels(win)))
}

/// A file whose values cast opens with neither the step that keeps values that did not cast nor
/// its `__failed` table on the spine, and with no count on the drawer that holds them. The same
/// Protocol run with a row in that table says so on the closed drawer, and on the step inside it.
#[test]
fn the_failed_rows_step_shows_only_when_rows_failed() {
    let clean = input("all-cast").join("all_cast.csv");
    let mut text = String::from("day,reading\n");
    for d in 1..=28u32 {
        text.push_str(&format!("2026-02-{d:02},{d}\n"));
    }
    std::fs::write(&clean, &text).unwrap();
    let mut win = Window::new();
    win.open(&clean);
    let labels = spine_labels(&win);
    assert!(
        labels.iter().any(|l| l == "all_cast") && !labels.iter().any(|l| l.contains("failed")),
        "{labels:?} {}",
        win.said()
    );
    assert_eq!(ingest_drawer(&win).badge_text, None);

    // A value that did not cast, as the failed-rows step keeps one: its statement is made to
    // keep a row, and the Protocol opened again from its folder runs it.
    let dir = win
        .app
        .own_protocol()
        .map(|p| p.dir.clone())
        .expect("the CSV made a Protocol");
    let failed = dir.join("models").join("02_failed_all_cast.sql");
    assert!(
        failed.is_file(),
        "the failed-rows step's statement is where it was written"
    );
    std::fs::write(
        &failed,
        "CREATE OR REPLACE TABLE \"all_cast__failed\" AS SELECT 'all_cast.csv' AS \"__source_file\", \
         NULL::VARCHAR AS \"__source_part\", 29::BIGINT AS \"__source_row\", 'day' AS \"column\", \
         '2026-02-30' AS \"value\";\n",
    )
    .unwrap();
    let mut win = Window::new();
    win.open(&dir);
    assert_eq!(
        ingest_drawer(&win).badge_text.as_deref(),
        Some("1 value not converted")
    );
    win.app.protocol_model_mut().expand_all_folds();
    let rows = win.app.protocol_model().spine();
    let step = rows
        .iter()
        .find(|row| row.step_id() == Some("failed_all_cast"))
        .unwrap_or_else(|| panic!("the failed-rows step is listed: {}", win.said()));
    assert_eq!(step.badge_text.as_deref(), Some("1 value not converted"));
    assert_eq!(
        step.quarantine_step
            .as_ref()
            .map(|(_, _, table, rows, _)| (table.as_str(), *rows)),
        Some(("all_cast__failed", 1))
    );
}

/// The open Protocol's folder, when it holds one.
fn open_dir(win: &Window) -> Option<PathBuf> {
    win.app.open_protocol_dir()
}

/// A Protocol made from a file whose values cast, run a second time so its failed-rows step is
/// skipped as current, still leaves that step and its empty table off the spine.
#[test]
fn a_failed_rows_step_skipped_as_current_stays_off_the_spine() {
    let csv = input("twice-run").join("twice_run.csv");
    std::fs::write(&csv, "day,reading\n2026-02-01,1\n2026-02-02,2\n").unwrap();
    let mut win = Window::new();
    win.open(&csv);
    let dir = open_dir(&win).unwrap_or_else(|| panic!("the CSV made a Protocol: {}", win.said()));

    let mut again = Window::new();
    again.open(&dir);
    // The second run found the steps current and skipped them, the failed-rows step among them.
    let row = again
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|row| row.label == "twice_run")
        .expect("the table is listed");
    // The table is current, so its row is marked as made rather than as a step that did not
    // happen.
    assert_eq!(row.state, Some(SpineState::Ok));
    for step in ["silver_twice_run", "failed_twice_run"] {
        let status = again
            .app
            .protocol_model()
            .sheet()
            .rows()
            .iter()
            .find(|row| row.name == step)
            .map(|row| row.status);
        assert_eq!(
            status,
            Some(brightfield_protocol::UP_TO_DATE),
            "{step} is skipped as current, not run again"
        );
    }
    assert!(
        again.app.protocol_model().step_ran("silver_twice_run"),
        "a step skipped as current has made its table: {}",
        again.said()
    );
    assert_eq!(ingest_drawer(&again).badge_text, None);
    let labels = spine_labels(&again);
    assert!(
        labels.iter().any(|l| l == "twice_run") && !labels.iter().any(|l| l.contains("failed")),
        "{labels:?} {}",
        again.said()
    );
}

/// A failed-rows step whose statement fails is listed on the spine with its failure, not left
/// off as an empty table would be.
#[test]
fn a_failed_rows_step_that_fails_is_listed_with_its_failure() {
    let csv = input("failing-step").join("failing_step.csv");
    std::fs::write(&csv, "day,reading\n2026-02-01,1\n2026-02-02,2\n").unwrap();
    let mut win = Window::new();
    win.open(&csv);
    let dir = open_dir(&win).unwrap_or_else(|| panic!("the CSV made a Protocol: {}", win.said()));
    assert!(!spine_labels(&win)
        .iter()
        .any(|l| l == "failed_failing_step"));
    std::fs::write(
        dir.join("models").join("02_failed_failing_step.sql"),
        "CREATE OR REPLACE TABLE \"failing_step__failed\" AS SELECT * FROM no_such_table;\n",
    )
    .unwrap();
    assert!(win.app.run_protocol(&win.ctx.clone()), "{}", win.said());
    let started = std::time::Instant::now();
    while win.app.run_in_progress() && started.elapsed() < std::time::Duration::from_secs(120) {
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.frame();
    }
    win.frame();
    win.frame();
    let step = win
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|row| row.label == "failed_failing_step")
        .unwrap_or_else(|| panic!("the failing step is listed: {:?}", spine_labels(&win)));
    assert!(step.kind.contains("failed"), "{}", step.kind);
}

/// Leave an edit the Protocol does not hold yet: a grid filter, which marks the title unsaved.
fn leave_a_draft(win: &mut Window) {
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age = 28".to_string()),
            order: None,
        });
    win.frame();
    assert!(win.app.carries_unsaved_mark(), "the filter is a draft");
}

/// Opening the file of the Protocol already open leaves it in front with its draft and asks
/// nothing, and opening a file whose one Protocol is another asks the close question about the
/// draft before it reopens that one.
#[test]
fn reopening_over_a_draft_asks_first_unless_it_is_the_open_protocol() {
    let folder = input("over-draft");
    let first = folder.join("over_draft_first.csv");
    let second = folder.join("over_draft_second.csv");
    std::fs::copy(housing(), &first).expect("the housing sample copies");
    std::fs::copy(housing(), &second).expect("the housing sample copies");
    let mut other = Window::new();
    other.open(&second);
    let second_dir = open_dir(&other).unwrap_or_else(|| panic!("{}", other.said()));

    let mut win = Window::new();
    win.open(&first);
    let first_dir = open_dir(&win).unwrap_or_else(|| panic!("{}", win.said()));
    leave_a_draft(&mut win);

    win.open(&first);
    assert_eq!(win.app.open_overlay(), None, "nothing is asked");
    assert_eq!(open_dir(&win), Some(first_dir.clone()));
    assert!(win.app.carries_unsaved_mark(), "the draft is kept");

    win.open(&second);
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "{}",
        win.said()
    );
    assert_eq!(
        open_dir(&win),
        Some(first_dir),
        "nothing opened before the answer"
    );
    win.key(egui::Key::Enter);
    assert_eq!(
        open_dir(&win),
        Some(second_dir),
        "{:?} {}",
        win.app.open_overlay(),
        win.said()
    );
}

/// A file that would ask which Protocol to open, opened while the close question asks about a
/// quit, does not replace the question: Keep editing then shows the sheet for it, and a quit asked
/// again and answered still quits.
#[test]
fn a_quit_being_asked_about_is_not_dropped_by_a_file_that_asks_which() {
    let pair = input("quit_pair");
    let left = pair.join("quit_left.csv");
    std::fs::write(&left, "id,name\n1,Ada\n2,Bo\n").unwrap();
    std::fs::write(pair.join("quit_right.csv"), "id,left_id\n10,1\n11,2\n").unwrap();
    Window::new().open(&pair);
    let lone = input("quit_draft").join("quit_draft.csv");
    std::fs::copy(housing(), &lone).expect("the housing sample copies");

    let mut win = Window::new();
    win.open(&lone);
    // Reopen from its saved Protocol folder so Quit prompts over unsaved edits
    // rather than closing silently as a casual raw file drop.
    let lone_dir = open_dir(&win).expect("lone Protocol folder");
    let ctx = win.ctx.clone();
    win.app.leave(&ctx, Leaving::Home);
    win.frame();
    win.open(&lone_dir);
    leave_a_draft(&mut win);
    win.app.open_queue().ask_quit();
    win.frame();
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "{}",
        win.said()
    );

    win.open(&left);
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "the question about the quit stays up"
    );
    win.key(egui::Key::Escape);
    assert_eq!(
        win.app.open_overlay(),
        Some("which-protocol"),
        "the file is asked about once the question is answered"
    );
    win.key(egui::Key::Escape);

    win.app.open_queue().ask_quit();
    win.frame();
    win.open(&left);
    assert_eq!(win.app.open_overlay(), Some("close-question"));
    win.key(egui::Key::Enter);
    assert!(win.app.is_closing(), "the quit went ahead: {}", win.said());
}

/// A request pushed while the Which Protocol sheet is up waits for the sheet's answer rather than
/// opening under it, and is taken once the sheet is gone.
#[test]
fn an_open_waits_while_the_which_protocol_sheet_is_up() {
    let pair = input("held_pair");
    let left = pair.join("held_left.csv");
    std::fs::write(&left, "id,name\n1,Ada\n2,Bo\n").unwrap();
    std::fs::write(pair.join("held_right.csv"), "id,left_id\n10,1\n11,2\n").unwrap();
    Window::new().open(&pair);
    let later = input("held_later").join("held_later.csv");
    std::fs::copy(housing(), &later).expect("the housing sample copies");

    let mut win = Window::new();
    win.open(&left);
    assert_eq!(
        win.app.open_overlay(),
        Some("which-protocol"),
        "{}",
        win.said()
    );
    win.app.open_queue().push(OpenRequest::Path(later.clone()));
    win.frame();
    win.frame();
    assert_eq!(
        win.app.open_overlay(),
        Some("which-protocol"),
        "the sheet stays"
    );
    assert!(
        protocols_named("held_later").is_empty(),
        "the later open waits"
    );

    win.key(egui::Key::Escape);
    win.frame();
    assert_eq!(
        open_dir(&win),
        Some(protocols().join("held_later")),
        "{}",
        win.said()
    );
}

/// A file opened again reopens the one Protocol of it rather than making another. A file that
/// is one source of a Protocol of several, or a source of more than one Protocol, asks which in a
/// sheet listing each by name, with New Protocol last: Esc opens nothing, New Protocol makes one as
/// an open with no Protocol of it does, and a Protocol chosen opens.
#[test]
fn a_file_reopens_the_protocol_it_has_or_asks_which() {
    let folder = input("again");
    let csv = folder.join("opened_again.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut win = Window::new();
    win.open(&csv);
    let made = protocols().join("opened_again");
    assert_eq!(open_dir(&win), Some(made.clone()), "{}", win.said());

    let mut win = Window::new();
    win.open(&csv);
    assert_eq!(open_dir(&win), Some(made.clone()), "{}", win.said());
    assert_eq!(
        protocols_named("opened_again"),
        vec!["opened_again".to_string()]
    );

    // A Protocol of a folder that holds the file as one of two sources.
    let pair = input("pair_of_two");
    let left = pair.join("left_of_two.csv");
    std::fs::write(&left, "id,name\n1,Ada\n2,Bo\n").unwrap();
    std::fs::write(pair.join("right_of_two.csv"), "id,left_id\n10,1\n11,2\n").unwrap();
    let mut win = Window::new();
    win.open(&pair);
    let both = win
        .app
        .model_pane()
        .map(|pane| pane.protocol.dir.clone())
        .unwrap_or_else(|| panic!("two tables open the model: {}", win.said()));
    let both_name = both.file_name().unwrap().to_string_lossy().into_owned();

    let mut win = Window::new();
    win.open(&left);
    assert_eq!(
        win.app.open_overlay(),
        Some("which-protocol"),
        "{}",
        win.said()
    );
    assert_eq!(
        win.app.which_protocol_choices(),
        Some(vec![both_name.clone(), "New Protocol".to_string()])
    );
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.front_door_is_live(), "Esc opened nothing");
    assert!(
        protocols_named("left_of_two").is_empty(),
        "and made nothing"
    );

    // New Protocol makes one of the file.
    win.open(&left);
    win.key(egui::Key::ArrowDown);
    win.key(egui::Key::Enter);
    let lone = protocols().join("left_of_two");
    assert_eq!(open_dir(&win), Some(lone.clone()), "{}", win.said());

    // Now two Protocols read it, and the one chosen opens.
    let mut win = Window::new();
    win.open(&left);
    let choices = win.app.which_protocol_choices().expect("the sheet asks");
    assert_eq!(choices.len(), 3, "{choices:?}");
    let at = choices.iter().position(|c| *c == both_name).unwrap();
    for _ in 0..at {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    assert_eq!(open_dir(&win), Some(both.clone()), "{}", win.said());
}

/// A file that asks which Protocol when opened alone: one of the two sources of a folder's
/// Protocol, made here as `<name>_left.csv` beside `<name>_right.csv`. Answers the file and the
/// Protocol's name.
fn a_file_that_asks(name: &str) -> (PathBuf, String) {
    let pair = input(&format!("{name}_pair"));
    let left = pair.join(format!("{name}_left.csv"));
    std::fs::write(&left, "id,name\n1,Ada\n2,Bo\n").unwrap();
    std::fs::write(
        pair.join(format!("{name}_right.csv")),
        "id,left_id\n10,1\n11,2\n",
    )
    .unwrap();
    let mut win = Window::new();
    win.open(&pair);
    let both = win
        .app
        .model_pane()
        .map(|pane| pane.protocol.dir.clone())
        .unwrap_or_else(|| panic!("two tables open the model: {}", win.said()));
    (
        left,
        both.file_name().unwrap().to_string_lossy().into_owned(),
    )
}

/// A window holding an already-saved one-source Protocol named `name`, with a
/// grid view not yet saved.
fn a_window_with_a_draft(name: &str) -> Window {
    let csv = input(name).join(format!("{name}.csv"));
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut win = Window::new();
    win.open(&csv);
    let dir = open_dir(&win).expect("Protocol folder");
    let ctx = win.ctx.clone();
    win.app.leave(&ctx, Leaving::Home);
    win.frame();
    win.open(&dir);
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 28".to_string()),
            order: None,
        });
    win.frame();
    assert!(win.app.carries_unsaved_mark(), "{}", win.said());
    win
}

#[test]
fn two_files_that_ask_during_the_close_question_are_each_asked_about() {
    let (first, first_protocol) = a_file_that_asks("held_one");
    let (second, second_protocol) = a_file_that_asks("held_two");
    let mut win = a_window_with_a_draft("held_both");
    let ctx = win.ctx.clone();
    win.app.leave(&ctx, Leaving::Home);
    win.frame();
    assert_eq!(win.app.open_overlay(), Some("close-question"));
    win.open(&first);
    win.open(&second);
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "the question stands"
    );

    win.app
        .answer_close_question(&ctx, CloseAnswer::KeepEditing);
    win.frame();
    assert_eq!(
        win.app.which_protocol_choices(),
        Some(vec![first_protocol, "New Protocol".to_string()]),
        "the first file is asked about: {}",
        win.said()
    );
    win.key(egui::Key::Escape);
    assert_eq!(
        win.app.which_protocol_choices(),
        Some(vec![second_protocol, "New Protocol".to_string()]),
        "and then the second, not dropped: {}",
        win.said()
    );
}

#[test]
fn a_file_held_behind_a_quit_that_closes_is_said_not_opened() {
    let (file, _) = a_file_that_asks("held_quit");
    let mut win = a_window_with_a_draft("held_quitting");
    let ctx = win.ctx.clone();
    win.app.leave(&ctx, Leaving::Quit);
    win.frame();
    win.open(&file);
    assert_eq!(win.app.open_overlay(), Some("close-question"));

    win.app
        .answer_close_question(&ctx, CloseAnswer::SaveAndClose);
    win.frame();
    assert!(win.app.is_closing(), "the quit closes: {}", win.said());
    assert_eq!(
        win.app.open_overlay(),
        None,
        "no sheet asks on a closing window"
    );
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "held_quit_left.csv was not opened"),
        "a banner says the file was not opened: {}",
        win.said()
    );
}

#[test]
fn an_existing_protocol_opens_where_it_is() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/shipped-protocol");
    let dir = input("existing").join("shipped_sample");
    for file in [
        "arcform.yaml",
        "models/measures.sql",
        "data/measures.csv",
        "panels/overview.yaml",
    ] {
        let to = dir.join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(fixture.join(file), &to).expect("the fixture copies");
    }
    assert_eq!(route(&dir), Route::Existing(dir.clone()));

    let mut win = Window::new();
    win.open(&dir);

    assert_eq!(
        win.app.panel_tiles().map(|t| t.dir().to_path_buf()),
        Some(dir.clone()),
        "the Protocol opens where it is, as its panels: {}",
        win.said()
    );
    assert!(protocols_named("shipped").is_empty(), "no Protocol is made");
    assert!(win.app.own_protocol().is_none());
}

#[test]
fn a_protocol_saved_beside_its_csv_by_an_earlier_brightfield_still_opens() {
    // What an earlier Brightfield left on Save: the manifest and its model beside the CSV, and the
    // chart under `panels/`, here with a line in it the generator never writes.
    let folder = input("saved");
    let csv = folder.join("housing_saved.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let opened = data_file::open(&csv.to_string_lossy()).expect("the CSV opens");
    opened
        .protocol
        .save_to(&folder)
        .expect("the Protocol saves");
    let chart = std::fs::read_to_string(opened.spec_file.as_ref().expect("a generated spec"))
        .expect("the spec reads");
    let panel = folder.join("panels").join("housing_saved.yaml");
    std::fs::create_dir_all(panel.parent().unwrap()).unwrap();
    std::fs::write(&panel, format!("# kept by an earlier build\n{chart}")).unwrap();
    assert_eq!(route(&csv), Route::Existing(folder.clone()));

    let mut win = Window::new();
    win.open(&csv);

    assert_eq!(
        win.app.chart_doc().spec_path.as_deref(),
        Some(std::path::absolute(&panel).unwrap().as_path()),
        "the chart its panels hold is drawn: {}",
        win.said()
    );
    assert!(
        win.app.title().contains("housing_saved"),
        "{}",
        win.app.title()
    );
    assert!(
        protocols_named("housing_saved").is_empty(),
        "no Protocol is made"
    );
}

/// The rows of the table the grid holds, as the profile counted them.
fn rows_shown(win: &Window) -> u64 {
    win.app
        .protocol_model()
        .source()
        .and_then(|s| s.columns.first())
        .map_or(0, |c| c.rows)
}

/// The housing sample cut to its header and first `rows` rows.
fn housing_rows(rows: usize) -> String {
    let text = std::fs::read_to_string(housing()).expect("the sample reads");
    text.lines()
        .take(rows + 1)
        .map(|l| format!("{l}\n"))
        .collect()
}

#[test]
fn a_one_source_protocol_opens_again_from_its_folder_and_its_manifest() {
    let folder = input("reopened");
    let csv = folder.join("reopened.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    Window::new().open(&csv);
    let dir = protocols().join("reopened");
    assert!(dir.join("arcform.yaml").is_file());

    for path in [dir.clone(), dir.join("arcform.yaml")] {
        let mut win = Window::new();
        win.open(&path);
        assert_eq!(
            win.app.own_protocol().map(|p| p.dir.clone()),
            Some(dir.clone()),
            "{}: the Protocol opens again on its table: {}",
            path.display(),
            win.said()
        );
        assert!(win.app.chart_doc().is_live(), "{}", win.said());
        assert_eq!(rows_shown(&win), 240);
        assert!(
            win.app.notifications().iter().next().is_none(),
            "{}",
            win.said()
        );
    }
    assert_eq!(
        protocols_named("reopened"),
        ["reopened"],
        "opening it again makes no other Protocol"
    );
}

/// Open `file` in a fresh window twice, and assert the second open reopened the Protocol the first
/// made, named `stem`, rather than make another: one file is one source, whatever tables it holds.
fn assert_reopened_twice(file: &Path, stem: &str) {
    let mut first = Window::new();
    first.open(file);
    let made = protocols().join(stem);
    assert_eq!(
        first.app.held_protocol_dir(),
        Some(made.clone()),
        "the first open makes its Protocol: {}",
        first.said()
    );
    drop(first);

    let mut again = Window::new();
    again.open(file);
    assert_eq!(
        again.app.held_protocol_dir(),
        Some(made),
        "the second open reopens it: {}",
        again.said()
    );
    assert_eq!(protocols_named(stem), [stem], "and makes no other");
}

#[test]
fn a_database_of_two_tables_opened_twice_reopens_its_protocol() {
    let db = input("twice-db").join("twice_db.duckdb");
    let conn = duckdb::Connection::open(&db).expect("a database");
    conn.execute_batch(
        "CREATE TABLE customers AS SELECT * FROM (VALUES (1, 'a'), (2, 'b')) t(id, name); \
         CREATE TABLE orders AS SELECT * FROM (VALUES (1, 1, 9.5), (2, 2, 3.0)) t(id, customer_id, total);",
    )
    .expect("the tables are written");
    drop(conn);
    assert_reopened_twice(&db, "twice_db");
}

#[test]
fn a_workbook_opened_twice_reopens_its_protocol() {
    let book = input("twice-book").join("twice_book.xlsx");
    let conn = duckdb::Connection::open_in_memory().expect("a connection");
    let made = conn
        .execute_batch("INSTALL excel; LOAD excel;")
        .and_then(|()| {
            conn.execute_batch(&format!(
                "COPY (SELECT * FROM (VALUES (1, 'a'), (2, 'b')) t(id, name)) TO '{}' \
             (FORMAT xlsx, HEADER true, SHEET 'People')",
                book.display()
            ))
        });
    if let Err(e) = made {
        eprintln!("skipped: the excel extension is not available here: {e}");
        return;
    }
    assert_reopened_twice(&book, "twice_book");
}

#[test]
fn a_failed_open_leaves_no_protocol_behind() {
    let folder = input("failed-open");
    let csv = folder.join("failed_open.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    // A runner that is not there, so the open fails at its first run, after the folder is made.
    let missing = Runner::at(scratch().join("no-such-runner"));
    let failed = data_file::open_any(&csv, &missing);
    assert!(failed.is_err(), "the open fails without a runner");
    assert_eq!(
        protocols_named("failed_open"),
        Vec::<String>::new(),
        "the half-made Protocol is taken away"
    );

    let mut win = Window::new();
    win.open(&csv);
    assert_eq!(
        protocols_named("failed_open"),
        ["failed_open"],
        "a second open makes a fresh Protocol under the bare name: {}",
        win.said()
    );
    assert_eq!(
        win.app.own_protocol().map(|p| p.dir.clone()),
        Some(protocols().join("failed_open")),
        "{}",
        win.said()
    );
}

#[test]
fn reloading_the_data_rereads_the_analysts_file() {
    let folder = input("reloaded");
    let csv = folder.join("reloaded.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut win = Window::new();
    win.open(&csv);
    assert_eq!(rows_shown(&win), 240, "{}", win.said());

    std::fs::write(&csv, housing_rows(5)).expect("the CSV rewritten");
    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.frame();

    assert_eq!(
        rows_shown(&win),
        5,
        "the reload reads the file as it now is: {}",
        win.said()
    );
    assert!(win.app.own_protocol().is_some());
}

/// A reload whose load step's SQL file the system refuses says the one refusal sentence, not the
/// OS's `Permission denied (os error 13)` text.
#[cfg(unix)]
#[test]
fn reloading_with_a_refused_load_step_file_says_the_refusal_sentence() {
    use std::os::unix::fs::PermissionsExt;
    let folder = input("reload-refused");
    let csv = folder.join("reload_refused.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut win = Window::new();
    win.open(&csv);
    assert_eq!(rows_shown(&win), 240, "{}", win.said());

    let protocol = win.app.own_protocol().expect("a Protocol").dir.clone();
    let load = std::fs::read_dir(protocol.join("models"))
        .expect("the models folder")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("01_load") && n.ends_with(".sql"))
        })
        .expect("a load step's SQL file");
    let original = std::fs::metadata(&load).expect("metadata").permissions();
    std::fs::set_permissions(&load, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    if std::fs::read(&load).is_ok() {
        std::fs::set_permissions(&load, original).expect("restore");
        eprintln!("this process ignores file permissions; the read cannot be refused");
        return;
    }

    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.frame();
    std::fs::set_permissions(&load, original).expect("restore");

    let said = win.said();
    assert!(
        said.contains(&format!(
            "{} blocked access to ",
            brightfield_shell::refusal::SYSTEM_AT_START
        )) && said.contains("01_load_reload_refused.sql"),
        "the refusal is one sentence naming the file: {said}"
    );
    assert!(!said.contains("os error"), "no raw OS text: {said}");
}

#[test]
fn reloading_over_a_draft_asks_the_close_question_first() {
    use brightfield_shell::overlays::RELOAD_QUESTION_TITLE;
    let folder = input("reload-draft");
    let csv = folder.join("reload_draft.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut win = Window::new();
    win.open(&csv);
    assert_eq!(rows_shown(&win), 240, "{}", win.said());
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 28".to_string()),
            order: None,
        });
    win.frame();
    assert!(win.app.carries_unsaved_mark(), "the grid view is a draft");

    std::fs::write(&csv, housing_rows(5)).expect("the CSV rewritten");
    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.frame();

    let question = win
        .app
        .close_question()
        .expect("a reload over a draft asks first");
    assert_eq!(question.title(), RELOAD_QUESTION_TITLE);
    assert!(
        win.app.carries_unsaved_mark(),
        "the draft is still held while the question is up"
    );

    win.app
        .answer_close_question(&ctx, CloseAnswer::SaveAndClose);
    win.frame();
    assert!(win.app.close_question().is_none(), "{}", win.said());
    assert_eq!(
        rows_shown(&win),
        5,
        "the reload goes once the draft is saved: {}",
        win.said()
    );
}

#[test]
fn saving_after_a_new_open_writes_into_the_protocol_and_not_its_grid_copy() {
    let folder = input("kept");
    let csv = folder.join("kept.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut win = Window::new();
    win.open(&csv);
    let dir = protocols().join("kept");

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 28".to_string()),
            order: None,
        });
    win.frame();
    let ctx = win.ctx.clone();
    let saved = win
        .app
        .save_protocol(&ctx)
        .expect("the window has a Protocol to save");
    win.frame();
    let saved = saved.unwrap_or_else(|e| panic!("the Save failed: {e}; {}", win.said()));

    assert_eq!(saved, dir.join("arcform.yaml"));
    let manifest = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();
    assert!(
        manifest.contains("filtered_by_house_age"),
        "the Protocol's manifest carries the filter: {manifest}"
    );
    assert!(
        manifest.contains("load_kept"),
        "its own load is kept: {manifest}"
    );
    let grid: Vec<String> = std::fs::read_dir(dir.join(".grid"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        grid.iter().all(|n| n.ends_with(".parquet")),
        "nothing but the copy is under .grid/: {grid:?}"
    );
    let recent = win
        .app
        .layout()
        .recents
        .iter()
        .find(|r| r.id.contains("kept"))
        .map(|r| PathBuf::from(&r.id))
        .expect("the Save is remembered");
    assert_eq!(
        recent.parent(),
        Some(dir.as_path()),
        "Recents names the Protocol folder: {}",
        recent.display()
    );
}

#[test]
fn a_queued_open_that_fetches_an_extension_draws_the_notice_first_and_loses_no_request() {
    scratch();
    let mut win = Window {
        app: MeridianApp::headless(Boot::empty(), Mode::Light)
            .running_with(Some(runner()))
            .knowing_extensions(Vec::new()),
        ctx: egui::Context::default(),
        titles: Vec::new(),
    };
    win.frame();
    let first = "/tmp/bf-no-such-first-book.xlsx";
    let second = "/tmp/bf-no-such-second-book.xlsx";
    let queue = win.app.open_queue();
    queue.push(OpenRequest::Path(first.into()));
    queue.push(OpenRequest::Path(second.into()));

    win.frame();
    assert_eq!(
        win.app.pending_open(),
        Some(first),
        "the first open waits, and the frame that took it draws the notice: {}",
        win.said()
    );
    assert!(
        win.said().contains("Fetching an extension"),
        "{}",
        win.said()
    );
    assert!(!win.said().contains("Could not open"), "{}", win.said());

    win.frame();
    assert!(
        win.said().contains("bf-no-such-first-book"),
        "the next frame ran the first open: {}",
        win.said()
    );
    assert_eq!(
        win.app.pending_open(),
        Some(second),
        "the second request waited in the queue"
    );

    win.frame();
    assert_eq!(win.app.pending_open(), None);
    assert!(
        win.said().contains("bf-no-such-second-book"),
        "{}",
        win.said()
    );
}

/// The names of the columns the grid's table holds.
fn columns_shown(win: &Window) -> Vec<String> {
    win.app
        .protocol_model()
        .source()
        .map(|s| s.columns.iter().map(|c| c.column.clone()).collect())
        .unwrap_or_default()
}

/// The housing sample with each line passed through `edit`, the header as line 0.
fn housing_edited(edit: impl Fn(usize, &str) -> String) -> String {
    let text = std::fs::read_to_string(housing()).expect("the sample reads");
    text.lines()
        .enumerate()
        .map(|(i, l)| format!("{}\n", edit(i, l)))
        .collect()
}

#[test]
fn reloading_after_the_file_gains_a_column_shows_it() {
    let folder = input("gains");
    let csv = folder.join("gains.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut win = Window::new();
    win.open(&csv);
    assert!(!columns_shown(&win).contains(&"rating".to_string()));

    std::fs::write(
        &csv,
        housing_edited(|i, l| {
            if i == 0 {
                format!("{l},rating")
            } else {
                format!("{l},{}", i % 5)
            }
        }),
    )
    .expect("the CSV rewritten");
    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.frame();

    assert!(
        columns_shown(&win).contains(&"rating".to_string()),
        "the new column is listed: {:?}; {}",
        columns_shown(&win),
        win.said()
    );
    assert_eq!(rows_shown(&win), 240);
}

#[test]
fn reloading_after_a_column_is_renamed_shows_the_new_name() {
    let folder = input("renames");
    let csv = folder.join("renames.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut win = Window::new();
    win.open(&csv);
    assert!(columns_shown(&win).contains(&"house_age".to_string()));

    std::fs::write(
        &csv,
        housing_edited(|i, l| {
            if i == 0 {
                l.replace("house_age", "building_age")
            } else {
                l.to_string()
            }
        }),
    )
    .expect("the CSV rewritten");
    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.frame();

    let columns = columns_shown(&win);
    assert!(
        columns.contains(&"building_age".to_string())
            && !columns.contains(&"house_age".to_string()),
        "the grid shows the new name: {columns:?}; {}",
        win.said()
    );
    assert!(
        win.app.notifications().iter().next().is_none(),
        "{}",
        win.said()
    );
}

#[test]
fn opening_a_one_source_protocol_again_does_not_rewrite_it() {
    let folder = input("untouched");
    let csv = folder.join("untouched.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    Window::new().open(&csv);
    let dir = protocols().join("untouched");
    let manifest = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();
    let models = listing(&dir.join("models"));

    let mut win = Window::new();
    win.open(&dir);
    assert!(win.app.own_protocol().is_some(), "{}", win.said());
    assert_eq!(
        std::fs::read_to_string(dir.join("arcform.yaml")).unwrap(),
        manifest
    );
    assert_eq!(listing(&dir.join("models")), models);
}

#[test]
fn reloading_keeps_a_recorded_view_step() {
    let folder = input("keeps");
    let csv = folder.join("keeps.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut win = Window::new();
    win.open(&csv);
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 28".to_string()),
            order: None,
        });
    win.frame();
    let ctx = win.ctx.clone();
    win.app
        .save_protocol(&ctx)
        .expect("a Protocol to save")
        .unwrap_or_else(|e| panic!("the Save failed: {e}"));
    win.frame();

    std::fs::write(
        &csv,
        housing_edited(|i, l| {
            if i == 0 {
                format!("{l},rating")
            } else {
                format!("{l},{}", i % 5)
            }
        }),
    )
    .expect("the CSV rewritten");
    win.app.reload_data_file(&ctx);
    win.frame();

    let dir = protocols().join("keeps");
    let manifest = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();
    let order: Vec<&str> = manifest
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- name: "))
        .collect();
    let at = |prefix: &str| {
        order
            .iter()
            .position(|n| n.trim_matches('\'').trim_matches('"').starts_with(prefix))
            .unwrap_or_else(|| panic!("{prefix} in {order:?}"))
    };
    assert!(
        at("silver_") < at("keeps_filtered_by_house_age"),
        "the silver step stays ahead of the view that reads it: {order:?}"
    );
    assert!(
        columns_shown(&win).contains(&"rating".to_string()),
        "{}",
        win.said()
    );
}

/// Save a grid filter on `house_age` in `win`'s Protocol.
fn save_a_filter(win: &mut Window) {
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 28".to_string()),
            order: None,
        });
    win.frame();
    let ctx = win.ctx.clone();
    win.app
        .save_protocol(&ctx)
        .expect("a Protocol to save")
        .unwrap_or_else(|e| panic!("the Save failed: {e}"));
    win.frame();
}

/// The step names of the manifest at `dir`, in order.
fn step_order(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("arcform.yaml"))
        .expect("a manifest")
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- name: "))
        .map(|n| n.trim_matches('\'').trim_matches('"').to_string())
        .collect()
}

/// The housing sample with a `rating` column added.
fn housing_with_rating() -> String {
    housing_edited(|i, l| {
        if i == 0 {
            format!("{l},rating")
        } else {
            format!("{l},{}", i % 5)
        }
    })
}

#[test]
fn reloading_a_table_whose_name_starts_like_a_load_keeps_its_view_after_the_silver_step() {
    let folder = input("load-named");
    let csv = folder.join("load_something.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut win = Window::new();
    win.open(&csv);
    save_a_filter(&mut win);
    let dir = protocols().join("load_something");
    let view = "load_something_filtered_by_house_age";
    assert!(
        step_order(&dir).iter().any(|n| n == view),
        "{:?}",
        step_order(&dir)
    );

    std::fs::write(&csv, housing_with_rating()).expect("the CSV rewritten");
    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.frame();

    let order = step_order(&dir);
    let at = |name: &str| order.iter().position(|n| n == name);
    assert!(
        at("silver_load_something") < at(view) && at(view).is_some(),
        "the view runs after the new silver step: {order:?}"
    );
    assert!(
        columns_shown(&win).contains(&"rating".to_string()),
        "the reload succeeded: {}",
        win.said()
    );
    assert!(
        win.app.notifications().iter().next().is_none(),
        "{}",
        win.said()
    );
}

#[cfg(unix)]
#[test]
fn reloading_never_rewrites_the_protocols_manifest_while_its_loads_run() {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = input("held");
    let csv = folder.join("held.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let dir = protocols().join("held");
    // A runner that notes the Protocol's manifest each time arc is started, then runs arc.
    let log = folder.join("runs.log");
    let script = folder.join("runner.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nshasum -a 256 '{}' >> '{}' 2>/dev/null\nexec '{}' \"$@\"\n",
            dir.join("arcform.yaml").display(),
            log.display(),
            env!("CARGO_BIN_EXE_brightfield-shell")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    scratch();
    let mut win = Window {
        app: MeridianApp::headless(Boot::empty(), Mode::Light)
            .running_with(Some(Runner::at(&script))),
        ctx: egui::Context::default(),
        titles: Vec::new(),
    };
    win.frame();
    win.open(&csv);
    save_a_filter(&mut win);
    let before = std::fs::read(dir.join("arcform.yaml")).unwrap();
    let _ = std::fs::remove_file(&log);

    std::fs::write(&csv, housing_with_rating()).expect("the CSV rewritten");
    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.frame();

    let noted = std::fs::read_to_string(&log).expect("arc was started");
    let first = noted.lines().next().expect("a run").to_string();
    assert!(
        noted.lines().count() >= 2,
        "the loads-only run and the Protocol's run: {noted}"
    );
    let manifest_before = {
        use sha2::Digest as _;
        format!("{:x}", sha2::Sha256::digest(&before))
    };
    assert!(
        first.starts_with(&manifest_before),
        "the manifest is the analyst's own while the loads run: {first}"
    );
    assert!(
        columns_shown(&win).contains(&"rating".to_string()),
        "{}",
        win.said()
    );

    // A load that fails leaves the manifest as it was.
    let kept = std::fs::read(dir.join("arcform.yaml")).unwrap();
    std::fs::remove_file(&csv).unwrap();
    win.app.reload_data_file(&ctx);
    win.frame();
    assert!(win.said().contains("Could not open"), "{}", win.said());
    assert_eq!(std::fs::read(dir.join("arcform.yaml")).unwrap(), kept);
}

/// **A Protocol given a model file by a country join keeps its shape**: a CSV of countries opens
/// as a Protocol of one source, a choropleth over its table joins it to the bundled countries and
/// writes the join into a model file, and the folder still opens again on its table's grid and
/// dashboard, not in the model pane a Protocol of several tables opens in. What it is, is the
/// record of the sources its open found, which the model file does not change.
#[test]
fn a_protocol_given_a_model_file_by_a_country_join_keeps_its_shape() {
    use brightfield_engine::{ColumnProfile, SemanticType};
    use brightfield_shell::own_files;
    let folder = input("countries-join");
    let csv = folder.join("sales_by_country.csv");
    std::fs::write(&csv, "country,amount\nFrance,3\nUK,5\nEIRE,2\nSpain,1\n").unwrap();

    let mut win = Window::new();
    win.open(&csv);
    let protocol = win
        .app
        .own_protocol()
        .cloned()
        .unwrap_or_else(|| panic!("the CSV opened as a Protocol: {}", win.said()));
    let dir = protocol.dir.clone();
    assert_eq!(own_files::one_source_protocol_dir(&dir), Some(dir.clone()));
    drop(win);

    let column = |name: &str, type_name: &str| ColumnProfile {
        name: name.to_string(),
        type_name: type_name.to_string(),
        non_null: 4,
        nulls: 0,
        distinct: 4,
        min: None,
        max: None,
        semantic: SemanticType::NotAsked,
        temporal: None,
        top: None,
        example: None,
        moments: None,
        distinct_approximate: false,
        top_values: Vec::new(),
        struct_path: Vec::new(),
        struct_fields: Vec::new(),
    };
    let table = format!("raw_{}", protocol.sources.tables[0].name);
    brightfield_shell::chart_kinds::choose_choropleth(
        &runner(),
        Some(&dir),
        &table,
        &[column("country", "VARCHAR"), column("amount", "BIGINT")],
        None,
    )
    .expect("the choropleth is chosen");
    assert!(
        dir.join("model.ossie.yaml").is_file(),
        "the join is in a model file"
    );
    assert_eq!(own_files::one_source_protocol_dir(&dir), Some(dir.clone()));
    assert_eq!(own_files::own_protocol_dir(&dir), None);

    let mut win = Window::new();
    let ctx = win.ctx.clone();
    win.app.open_protocol_path(&ctx, &dir.to_string_lossy());
    win.frame();
    win.frame();
    assert!(
        win.app.model_pane().is_none(),
        "the Protocol of one source opened in the model pane"
    );
    assert_eq!(
        win.app.own_protocol().map(|p| p.dir.clone()),
        Some(dir.clone()),
        "it reopens as the Protocol of one source it is: {}",
        win.said()
    );
    assert!(win.app.chart_doc().is_live(), "its dashboard is drawn");
}

/// A Protocol made from a file opens again when one of its step files cannot be read: the window
/// holds the Protocol over the tables its last run made, and the refused-access banner names the
/// step file in one sentence rather than a banner headed for a data file carrying arc's output,
/// whether the open runs on the window's thread or on a worker.
#[cfg(unix)]
#[test]
fn a_protocol_with_an_unreadable_step_file_opens_and_names_the_file() {
    use std::os::unix::fs::PermissionsExt;

    let csv = input("unreadable-step").join("unreadable_step.csv");
    std::fs::write(&csv, "day,reading\n2026-02-01,1\n2026-02-02,2\n").unwrap();
    let mut win = Window::new();
    win.open(&csv);
    let dir = open_dir(&win).unwrap_or_else(|| panic!("the CSV made a Protocol: {}", win.said()));
    let step = dir.join("models").join("02_silver_unreadable_step.sql");
    assert!(step.is_file(), "the silver step is where it was written");

    /// Puts the file's mode back when the test ends, panic or not.
    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o644));
        }
    }
    std::fs::set_permissions(&step, std::fs::Permissions::from_mode(0o000)).unwrap();
    let _restore = Restore(step.clone());
    if std::fs::read(&step).is_ok() {
        // Root reads a file at mode 000, so there is no refusal to stage.
        return;
    }

    // On the window's thread, and on a worker as the app's own window opens it.
    for on_a_worker in [false, true] {
        let again = if on_a_worker {
            let mut win = Window::on_a_worker();
            let (under_way, _) = win.begin(&dir);
            assert!(under_way, "the reopen ran in the frame: {}", win.said());
            win.until_opened();
            win
        } else {
            let mut win = Window::new();
            win.open(&dir);
            win
        };
        assert_eq!(
            open_dir(&again).as_deref(),
            Some(dir.as_path()),
            "the Protocol opened: {}",
            again.said()
        );
        let titles: Vec<String> = again
            .app
            .notifications()
            .iter()
            .map(|n| n.title.clone())
            .collect();
        assert!(
            !titles.iter().any(|t| t.contains("data file")),
            "no banner is headed for a data file: {}",
            again.said()
        );
        let refused = again
            .app
            .notifications()
            .iter()
            .find(|n| n.title == brightfield_shell::window::REFUSED_TITLE)
            .and_then(|n| n.body.clone())
            .unwrap_or_else(|| panic!("the refused-access banner is up: {}", again.said()));
        let expected = format!(
            "Brightfield cannot read models/02_silver_unreadable_step.sql: {} blocked access.",
            brightfield_shell::refusal::SYSTEM
        );
        assert!(refused.starts_with(&expected), "{refused}");
        assert!(
            !refused.contains("treating as opaque") && !refused.contains("os error"),
            "the banner carries no engine output: {refused}"
        );
        // The step's row stands for the table nothing can name, and carries the flag that says why.
        let silver = again
            .app
            .protocol_model()
            .spine()
            .into_iter()
            .find(|row| row.step_id() == Some("silver_unreadable_step"))
            .unwrap_or_else(|| panic!("the silver step is listed: {:?}", spine_labels(&again)));
        assert!(
            silver
                .marks
                .iter()
                .any(|mark| mark.starts_with("unreadable")),
            "the step whose file was refused is marked as unreadable: {:?}",
            silver.marks
        );
        assert!(silver.badge_text.is_some(), "its row shows no warning");
    }
}

/// A Protocol of several tables opens into the model pane again when one of its load steps' files
/// cannot be read, with the refused-access banner naming that file.
#[cfg(unix)]
#[test]
fn a_model_protocol_with_an_unreadable_load_step_file_opens_and_names_the_file() {
    use std::os::unix::fs::PermissionsExt;

    let folder = input("unreadable-shop");
    std::fs::write(folder.join("customers.csv"), "id,name\n1,Ada\n2,Bo\n3,Cy\n").unwrap();
    std::fs::write(folder.join("orders.csv"), "id,customer_id\n10,1\n11,2\n").unwrap();
    let mut win = Window::new();
    win.open(&folder);
    let dir = win
        .app
        .model_pane()
        .map(|pane| pane.protocol.dir.clone())
        .unwrap_or_else(|| panic!("two tables open the model: {}", win.said()));
    let load = std::fs::read_dir(dir.join("models"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("_load_"))
        .min()
        .expect("a load step's file");
    let step = dir.join("models").join(&load);

    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o644));
        }
    }
    std::fs::set_permissions(&step, std::fs::Permissions::from_mode(0o000)).unwrap();
    let _restore = Restore(step.clone());
    if std::fs::read(&step).is_ok() {
        return;
    }

    for on_a_worker in [false, true] {
        let again = if on_a_worker {
            let mut win = Window::on_a_worker();
            let (under_way, _) = win.begin(&dir);
            assert!(under_way, "the reopen ran in the frame: {}", win.said());
            win.until_opened();
            win
        } else {
            let mut win = Window::new();
            win.open(&dir);
            win
        };
        assert_eq!(
            again.app.model_pane().map(|pane| pane.protocol.dir.clone()),
            Some(dir.clone()),
            "the Protocol opened into the model pane: {}",
            again.said()
        );
        let refused = again
            .app
            .notifications()
            .iter()
            .find(|n| n.title == brightfield_shell::window::REFUSED_TITLE)
            .and_then(|n| n.body.clone())
            .unwrap_or_else(|| panic!("the refused-access banner is up: {}", again.said()));
        let expected = format!(
            "Brightfield cannot read models/{load}: {} blocked access.",
            brightfield_shell::refusal::SYSTEM
        );
        assert!(refused.starts_with(&expected), "{refused}");
    }
}

/// Reopening a multi-table Protocol that is already in the model pane, when the preview run names
/// a refused step file and the pane's own open then fails, raises only the Protocol open error
/// banner: the old pane stays in place without a contradicting refused-access banner beside it.
#[cfg(unix)]
#[test]
fn a_failed_model_reopen_over_the_same_protocol_does_not_raise_a_refused_banner() {
    use std::os::unix::fs::PermissionsExt;

    let folder = input("unreadable-shop-reopen-fail");
    std::fs::write(folder.join("customers.csv"), "id,name\n1,Ada\n2,Bo\n3,Cy\n").unwrap();
    std::fs::write(folder.join("orders.csv"), "id,customer_id\n10,1\n11,2\n").unwrap();
    let mut win = Window::on_a_worker();
    let (under_way, _) = win.begin(&folder);
    assert!(under_way, "the first open ran on a worker: {}", win.said());
    win.until_opened();
    let dir = win
        .app
        .model_pane()
        .map(|pane| pane.protocol.dir.clone())
        .unwrap_or_else(|| panic!("two tables open the model: {}", win.said()));
    let load = std::fs::read_dir(dir.join("models"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("_load_"))
        .min()
        .expect("a load step's file");
    let step = dir.join("models").join(&load);

    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o644));
        }
    }
    std::fs::set_permissions(&step, std::fs::Permissions::from_mode(0o000)).unwrap();
    let _restore = Restore(step.clone());
    if std::fs::read(&step).is_ok() {
        return;
    }

    // Hold the reopen after the worker finishes `own_files::reopen` (which names the refused load
    // step) and remove `model.ossie.yaml` before landing so `ModelPane::open` fails while the old
    // pane for `dir` is still open.
    win.app.hold_worker_opens(true);
    let (under_way, _) = win.begin(&dir);
    assert!(under_way, "the reopen ran on a worker: {}", win.said());
    win.until_read();
    std::fs::remove_file(dir.join("model.ossie.yaml")).expect("remove model.ossie.yaml");
    win.app.hold_worker_opens(false);
    win.until_opened();

    assert_eq!(
        win.app.model_pane().map(|pane| pane.protocol.dir.clone()),
        Some(dir),
        "the existing model pane stays open after the failed reopen: {}",
        win.said()
    );
    let open_error_body = win
        .app
        .notifications()
        .iter()
        .find(|n| n.title == "Could not open that Protocol")
        .and_then(|n| n.body.as_deref())
        .unwrap_or_else(|| {
            panic!(
                "the failed reopen raises the Protocol open error banner: {}",
                win.said()
            )
        });
    assert!(
        open_error_body.contains("model.ossie.yaml"),
        "the open error came from ModelPane::open reading model.ossie.yaml, not an earlier \
         own_files::reopen failure: {open_error_body}"
    );
    assert!(
        win.app.refused().is_empty(),
        "a failed reopen must not record a refused step file: {:?}",
        win.app.refused()
    );
    assert!(
        !win.app
            .notifications()
            .iter()
            .any(|n| n.title == brightfield_shell::window::REFUSED_TITLE),
        "a failed reopen must not raise the refused-access banner beside the open error: {}",
        win.said()
    );
}

/// A Protocol made from a file whose source the system refuses still fails to open, but under a
/// heading for a Protocol, with the refusal said in one sentence rather than the engine's output.
#[cfg(unix)]
#[test]
fn a_protocol_whose_source_is_refused_fails_under_a_protocol_heading() {
    use std::os::unix::fs::PermissionsExt;

    let csv = input("refused-source").join("refused_source.csv");
    std::fs::write(&csv, "day,reading\n2026-02-01,1\n2026-02-02,2\n").unwrap();
    let mut win = Window::new();
    win.open(&csv);
    let dir = open_dir(&win).unwrap_or_else(|| panic!("the CSV made a Protocol: {}", win.said()));

    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o644));
        }
    }
    std::fs::set_permissions(&csv, std::fs::Permissions::from_mode(0o000)).unwrap();
    let _restore = Restore(csv.clone());
    if std::fs::read(&csv).is_ok() {
        return;
    }

    let mut again = Window::new();
    again.open(&dir);
    assert_eq!(
        open_dir(&again),
        None,
        "the Protocol did not open: {}",
        again.said()
    );
    let failed = again
        .app
        .notifications()
        .iter()
        .find(|n| n.title == "Could not open that Protocol")
        .and_then(|n| n.body.clone())
        .unwrap_or_else(|| panic!("the open failed under a Protocol heading: {}", again.said()));
    assert!(
        failed.starts_with(&format!(
            "{} blocked access to ",
            brightfield_shell::refusal::SYSTEM_AT_START
        )) && failed.contains("so the Protocol could not open"),
        "{failed}"
    );
    assert!(!failed.contains("os error"), "no engine output: {failed}");
}

impl Window {
    /// A window that opens on a worker, as the app's own does.
    fn on_a_worker() -> Self {
        let mut win = Self::new();
        win.app.set_opening_protocols_on_a_worker(true);
        win
    }

    /// Ask the queue to open `path`, run the one frame that takes it, and say what the window
    /// shows while the open runs: whether it began on a worker, and the banners it raised.
    /// Confirms the Add sources sheet when opening a folder of two or more data files.
    fn begin(&mut self, path: &Path) -> (bool, Vec<String>) {
        self.app
            .open_queue()
            .push(OpenRequest::Path(path.to_path_buf()));
        self.frame();
        if self.app.sources_browser().is_some() {
            self.frame_with(vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            self.frame();
        }
        let titles = self
            .app
            .notifications()
            .iter()
            .map(|n| n.title.to_string())
            .collect();
        (self.app.opening_protocol().is_some(), titles)
    }

    /// Draw frames until no open runs on a worker.
    fn until_opened(&mut self) {
        let began = std::time::Instant::now();
        while self.app.opening_protocol().is_some() {
            assert!(
                began.elapsed() < std::time::Duration::from_secs(120),
                "the open on a worker did not land in two minutes"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.frame();
        }
        self.frame();
    }
}

/// Opening a CSV makes its Protocol on a worker: the frame that takes the request leaves the door
/// up under a banner naming the file, and the Protocol's table opens once the worker lands.
#[test]
fn a_csv_makes_its_protocol_on_a_worker_while_the_window_draws() {
    let folder = input("worker-csv");
    let csv = folder.join("worker_readings.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");

    let mut win = Window::on_a_worker();
    let (under_way, banners) = win.begin(&csv);
    assert!(under_way, "the open ran in the frame: {}", win.said());
    assert!(
        win.app.front_door_is_live(),
        "the frame opened the CSV itself"
    );
    assert!(
        banners.iter().any(|t| t == "Opening worker_readings.csv"),
        "{banners:?}"
    );

    win.until_opened();
    assert_eq!(
        win.app.own_protocol().map(|p| p.dir.clone()),
        Some(protocols().join("worker_readings")),
        "{}",
        win.said()
    );
    assert!(win.app.chart_doc().is_live(), "the dashboard is drawn");
    assert!(
        !win.said().contains("Opening"),
        "the opening banner outlived the open: {}",
        win.said()
    );
}

/// A folder of two tables makes its Protocol on a worker and opens the model pane once it lands.
#[test]
fn a_folder_makes_its_protocol_on_a_worker_and_opens_the_model() {
    let folder = input("worker-shop");
    std::fs::write(folder.join("customers.csv"), "id,name\n1,Ada\n2,Bo\n3,Cy\n").unwrap();
    std::fs::write(folder.join("orders.csv"), "id,customer_id\n10,1\n11,2\n").unwrap();

    let mut win = Window::on_a_worker();
    let (under_way, _) = win.begin(&folder);
    assert!(under_way, "the open ran in the frame: {}", win.said());
    assert!(win.app.model_pane().is_none());

    win.until_opened();
    let pane = win
        .app
        .model_pane()
        .unwrap_or_else(|| panic!("two tables open the model: {}", win.said()));
    assert_eq!(pane.protocol.dir, protocols().join("worker_shop"));
}

/// A Protocol of the analyst's own files opened again runs through arc on a worker, of one source
/// and of several tables alike, and lands on its table or its model.
#[test]
fn an_own_files_protocol_reopens_on_a_worker() {
    let folder = input("worker-again");
    let csv = folder.join("worker_again.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let shop = input("worker-again-shop");
    std::fs::write(shop.join("customers.csv"), "id,name\n1,Ada\n2,Bo\n").unwrap();
    std::fs::write(shop.join("orders.csv"), "id,customer_id\n10,1\n11,2\n").unwrap();
    // Made on the window's thread, so only the reopen below runs on a worker.
    let mut made = Window::new();
    made.open(&csv);
    made.open(&shop);
    let one = protocols().join("worker_again");
    let several = protocols().join("worker_again_shop");
    assert!(one.join("arcform.yaml").is_file(), "{}", made.said());
    assert!(several.join("arcform.yaml").is_file(), "{}", made.said());

    let mut win = Window::on_a_worker();
    let (under_way, banners) = win.begin(&one);
    assert!(under_way, "the reopen ran in the frame: {}", win.said());
    assert!(
        banners.iter().any(|t| t == "Opening worker_again"),
        "{banners:?}"
    );
    assert!(win.app.own_protocol().is_none());
    win.until_opened();
    assert_eq!(
        win.app.own_protocol().map(|p| p.dir.clone()),
        Some(one),
        "{}",
        win.said()
    );
    assert!(win.app.chart_doc().is_live(), "the dashboard is drawn");

    let mut win = Window::on_a_worker();
    let (under_way, _) = win.begin(&several);
    assert!(under_way, "the reopen ran in the frame: {}", win.said());
    win.until_opened();
    assert_eq!(
        win.app.model_pane().map(|pane| pane.protocol.dir.clone()),
        Some(several),
        "{}",
        win.said()
    );
}

/// A close on the door while a worker makes a Protocol waits for it, as a close waits for a run,
/// so the process does not end under a Protocol half made: the close is cancelled, and the window
/// closes once the make has finished.
#[test]
fn a_close_while_a_protocol_is_made_on_a_worker_waits_for_it() {
    let folder = input("worker-close");
    let csv = folder.join("worker_close.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");

    let mut win = Window::on_a_worker();
    let (under_way, _) = win.begin(&csv);
    assert!(under_way, "the open ran in the frame: {}", win.said());
    assert!(win.app.work_outstanding(), "the make is not waited for");

    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        ..Default::default()
    };
    raw.viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    let out = win.ctx.run_ui(raw, |ui| win.app.draw(ui));
    let cancelled = out
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .is_some_and(|root| {
            root.commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::CancelClose))
        });
    assert!(cancelled, "the close went through under the make");
    assert!(!win.app.is_closing(), "the window closed under the make");

    let began = std::time::Instant::now();
    while !win.app.is_closing() {
        assert!(
            began.elapsed() < std::time::Duration::from_secs(120),
            "the window did not close once the make finished: {}",
            win.said()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
        win.frame();
    }
    assert!(!win.app.work_outstanding());
    assert!(
        protocols()
            .join("worker_close")
            .join("arcform.yaml")
            .is_file(),
        "the make finished before the window closed"
    );
}

impl Window {
    /// Draw frames until the open on a worker has read and waits, held, to land.
    fn until_read(&mut self) {
        let began = std::time::Instant::now();
        while !self.app.worker_open_read() {
            assert!(
                began.elapsed() < std::time::Duration::from_secs(120),
                "the open on a worker did not read in two minutes: {}",
                self.said()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.frame();
        }
    }

    /// Two Protocols made of copies of the housing sample in `name`, the first open in this
    /// window on a worker with a draft over it, and the second's open read on a worker and held:
    /// the moment its landing meets unsaved work made while it read. Answers both folders.
    fn draft_under_a_held_open(name: &str) -> (Self, PathBuf, PathBuf) {
        let folder = input(name);
        let first = folder.join(format!("{name}_first.csv"));
        let second = folder.join(format!("{name}_second.csv"));
        std::fs::copy(housing(), &first).expect("the housing sample copies");
        std::fs::copy(housing(), &second).expect("the housing sample copies");
        let mut other = Window::new();
        other.open(&second);
        let second_dir = open_dir(&other).unwrap_or_else(|| panic!("{}", other.said()));

        let mut win = Window::on_a_worker();
        win.begin(&first);
        win.until_opened();
        let first_dir = open_dir(&win).unwrap_or_else(|| panic!("{}", win.said()));
        win.app.hold_worker_opens(true);
        let (under_way, _) = win.begin(&second_dir);
        assert!(under_way, "the open ran on a worker: {}", win.said());
        win.until_read();
        leave_a_draft(&mut win);
        win.app.hold_worker_opens(false);
        win.frame();
        (win, first_dir, second_dir)
    }
}

/// A Protocol a worker finished opening over a draft made while it read asks the close question,
/// and agreeing takes the document the worker read in that frame: it is not read again.
#[test]
fn a_worker_open_landing_over_a_draft_asks_then_lands_what_it_read() {
    let (mut win, first_dir, second_dir) = Window::draft_under_a_held_open("landed_agree");
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "the draft is asked about: {}",
        win.said()
    );
    assert_eq!(win.app.leaving(), Some(&Leaving::Landed));
    assert_eq!(
        open_dir(&win),
        Some(first_dir),
        "nothing replaced the draft before the answer"
    );
    let ctx = win.ctx.clone();
    // This window keeps no versions, so the first answer says the draft cannot be kept, and the
    // same answer again goes with nothing kept.
    win.app
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    win.app
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    assert_eq!(
        win.app.opening_protocol(),
        None,
        "no second read is under way: {}",
        win.said()
    );
    assert_eq!(
        open_dir(&win),
        Some(second_dir),
        "the read the worker made lands at the answer: {}",
        win.said()
    );
    assert!(!win.app.carries_unsaved_mark());
}

/// Keep editing over a worker's open that landed over a draft leaves the draft, and drops the
/// document the worker read.
#[test]
fn keep_editing_over_a_worker_open_that_landed_drops_it() {
    let (mut win, first_dir, _) = Window::draft_under_a_held_open("landed_keep");
    assert_eq!(win.app.leaving(), Some(&Leaving::Landed), "{}", win.said());
    let ctx = win.ctx.clone();
    win.app
        .answer_close_question(&ctx, CloseAnswer::KeepEditing);
    win.frame();
    assert_eq!(win.app.landed_open(), None, "the read is dropped");
    assert_eq!(open_dir(&win), Some(first_dir));
    assert!(win.app.carries_unsaved_mark(), "the draft is kept");
}

/// An open on the window's thread asked for after a worker's open is the last asked for: when it
/// fails, its banner stands, and the worker's open does not land over it.
#[test]
fn a_failed_open_on_the_windows_thread_drops_an_earlier_worker_open() {
    let folder = input("failed_after_worker");
    let csv = folder.join("failed_after_worker.csv");
    std::fs::copy(housing(), &csv).expect("the housing sample copies");
    let mut other = Window::new();
    other.open(&csv);
    let dir = open_dir(&other).unwrap_or_else(|| panic!("{}", other.said()));

    let mut win = Window::on_a_worker();
    win.app.hold_worker_opens(true);
    let (under_way, _) = win.begin(&dir);
    assert!(under_way, "the open ran on a worker: {}", win.said());
    let missing = folder.join("not_a_protocol").join("arcform.yaml");
    let ctx = win.ctx.clone();
    win.app.open_protocol_path(&ctx, &missing.to_string_lossy());
    assert_eq!(
        win.app.opening_protocol(),
        None,
        "the worker's open is dropped"
    );
    win.app.hold_worker_opens(false);
    for _ in 0..5 {
        win.frame();
    }
    assert!(
        win.app.front_door_is_live(),
        "the dropped open does not land: {}",
        win.said()
    );
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not open that Protocol"),
        "the failure is said: {}",
        win.said()
    );
}

/// Dropping a window while a dropped `open-protocol` worker is still running
/// cancels its `arc` preview child and joins the worker promptly, rather than
/// timing out after `PREVIEW_WORKERS_AWAITED` and leaving the worker inside
/// DuckDB as the process exits.
#[cfg(unix)]
#[test]
fn dropping_a_window_cancels_and_joins_a_slow_open_protocol_worker() {
    use std::os::unix::fs::PermissionsExt as _;

    let folder = input("drop_cancels_slow_open");
    let csv = folder.join("small.csv");
    std::fs::write(&csv, "a,b\n1,2\n3,4\n").expect("the small CSV writes");
    let mut other = Window::new();
    other.open(&csv);
    let dir = open_dir(&other).unwrap_or_else(|| panic!("{}", other.said()));
    drop(other);

    let gate = tempfile::tempdir().expect("tempdir for fake runner");
    let pid_file = gate.path().join("pid");
    let started = gate.path().join("started");
    let script = gate.path().join("slow-arc");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ > '{}'\ntouch '{}'\nexec sleep 60\n",
            pid_file.display(),
            started.display()
        ),
    )
    .expect("slow-arc script writes");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("slow-arc script chmod");

    let mut win = Window::on_a_worker();
    win.app.set_runner(Some(Runner::at(&script)));
    let (under_way, _) = win.begin(&dir);
    assert!(under_way, "the reopen ran on a worker: {}", win.said());

    let wait_start = std::time::Instant::now();
    while !started.is_file() {
        assert!(
            wait_start.elapsed() < std::time::Duration::from_secs(10),
            "slow-arc never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    // Drop the worker's open with a failing sync open, as in
    // `a_failed_open_on_the_windows_thread_drops_an_earlier_worker_open`.
    let missing = folder.join("not_a_protocol").join("arcform.yaml");
    let ctx = win.ctx.clone();
    win.app.open_protocol_path(&ctx, &missing.to_string_lossy());
    assert_eq!(win.app.opening_protocol(), None);
    assert!(
        win.app.open_writing(),
        "dropped worker is still running while the window lives"
    );

    let drop_start = std::time::Instant::now();
    drop(win);
    let drop_elapsed = drop_start.elapsed();
    assert!(
        drop_elapsed < std::time::Duration::from_secs(5),
        "dropping the window should cancel and join open-protocol promptly, took {drop_elapsed:?}"
    );

    let pid: i32 = std::fs::read_to_string(&pid_file)
        .expect("pid file written")
        .trim()
        .parse()
        .expect("numeric pid");
    let still_alive = std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(
        !still_alive,
        "slow-arc child process {pid} survived window drop"
    );
}

/// Opening a CSV file from the welcome screen confirms the opened source filename (`Opened
/// <file>.csv`) rather than exposing the internal `.grid/<table_name>.parquet` staging file, and
/// subsequent reloads and reopens of that Protocol never name `.parquet` either.
#[test]
fn opening_a_csv_from_the_welcome_screen_toasts_the_csv_filename() {
    use egui_kittest::kittest::Queryable as _;
    use egui_kittest::Harness;

    scratch();
    let folder = input("welcome-csv-toast");
    let csv = folder.join("airports.csv");
    std::fs::write(
        &csv,
        "code,name,elevation\nSYD,Sydney,21\nMEL,Melbourne,434\nBNE,Brisbane,13\n",
    )
    .expect("the airports CSV writes");

    let app = MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner()));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);
    harness.step();
    assert!(
        harness.state().front_door_is_live(),
        "starts on the welcome screen"
    );

    harness
        .state()
        .open_queue()
        .push(OpenRequest::Path(csv.clone()));
    harness.step();
    harness.step();

    assert!(
        !harness.state().front_door_is_live(),
        "opening the CSV leaves the welcome screen"
    );
    let dir = harness
        .state()
        .own_protocol()
        .map(|p| p.dir.clone())
        .expect("opening the CSV made a single-source Protocol");
    assert!(
        harness.query_by_label("Opened airports.csv").is_some(),
        "confirmation toast should name the opened source CSV file; toasts: {}",
        harness.state().toasts().len()
    );
    assert!(
        harness.query_by_label("Opened airports.parquet").is_none(),
        "confirmation toast must not expose the internal .parquet staging filename"
    );

    // Reloading the open Protocol must not expose the internal .parquet staging copy either.
    let ctx = harness.ctx.clone();
    harness.state_mut().reload_data_file(&ctx);
    harness.step();
    assert!(
        harness.query_by_label("Opened airports").is_some(),
        "reload toast should name the open Protocol"
    );
    assert!(
        harness.query_by_label("Opened airports.parquet").is_none(),
        "reload toast must not expose the internal .parquet staging filename"
    );

    // Returning Home and reopening the Protocol folder must also name the Protocol, not `.parquet`.
    let ctx = harness.ctx.clone();
    harness.state_mut().leave(&ctx, Leaving::Home);
    harness.step();
    harness.state().open_queue().push(OpenRequest::Path(dir));
    harness.step();
    harness.step();
    assert_eq!(
        harness.query_all_by_label("Opened airports").count(),
        2,
        "reopen toast should also name the reopened Protocol (alongside the reload toast)"
    );
    assert_eq!(
        harness
            .query_all_by_label("Opened airports.parquet")
            .count(),
        0,
        "reopen toast must not expose the internal .parquet staging filename"
    );
}
