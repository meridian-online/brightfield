//! **A Protocol saved before dashboards had a folder of their own reopens as it did.**
//!
//! An earlier Brightfield wrote the chart a Save kept to `panels/<name>.yaml`. Save now writes
//! `dashboards/<name>.yaml`, and a reopen reads that first and the older file when the new one is
//! not there. The older file is never moved and never rewritten: a Save over it writes the new
//! path and leaves the old bytes as they were. The panel-tile window, which belongs to panels an
//! agent wrote, does not take Brightfield's own file for one.

use std::path::{Path, PathBuf};

use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};

const NAME: &str = "california_housing_sample";

/// What the earlier build's chart held beyond what the generator writes.
const NOTE: &str = "# kept by an earlier build";

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-older-panels-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A Protocol folder as the earlier build left it: the manifest and its model beside the data
/// file, and the chart under `panels/`, with a comment in it the generator never writes.
struct Older {
    folder: PathBuf,
    panel: PathBuf,
    _root: TempDir,
}

impl Older {
    fn new(name: &str) -> Self {
        let root = TempDir::new(name);
        let folder = root.0.join("data");
        std::fs::create_dir_all(&folder).expect("the data file's folder");
        let csv = folder.join(format!("{NAME}.csv"));
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data/california_housing_sample.csv"),
            &csv,
        )
        .expect("the housing sample copies");
        let opened = brightfield_shell::data_file::open(csv.to_str().expect("utf-8"))
            .expect("the CSV opens");
        opened
            .protocol
            .save_to(&folder)
            .expect("the Protocol saves");
        let generated = std::fs::read_to_string(opened.spec_file.as_ref().expect("a spec"))
            .expect("the generated spec reads");
        let panel = folder.join("panels").join(format!("{NAME}.yaml"));
        std::fs::create_dir_all(panel.parent().expect("a parent")).expect("panels/");
        std::fs::write(&panel, format!("{NOTE}\n{generated}")).expect("the older chart writes");
        Self {
            folder,
            panel,
            _root: root,
        }
    }

    fn dashboard(&self) -> PathBuf {
        brightfield_model::panel_capture::dashboard_file(&self.folder, NAME)
    }

    fn open(&self) -> (MeridianApp, egui::Context) {
        let manifest = self.folder.join("arcform.yaml");
        let boot = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
            .unwrap_or_else(|e| panic!("reopen {}: {e}", manifest.display()));
        let mut app = MeridianApp::headless(boot, Mode::Light);
        let ctx = egui::Context::default();
        settle(&mut app, &ctx);
        (app, ctx)
    }
}

/// Runs one frame. The clock only moves forward, as egui requires of a window's frames.
fn frame(app: &mut MeridianApp, ctx: &egui::Context, _time: f64, events: Vec<egui::Event>) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static TICK: AtomicU32 = AtomicU32::new(0);
    let time = f64::from(TICK.fetch_add(1, Ordering::Relaxed));
    let modifiers = events
        .iter()
        .find_map(|e| match e {
            egui::Event::Key { modifiers, .. } => Some(*modifiers),
            _ => None,
        })
        .unwrap_or_default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        time: Some(time),
        modifiers,
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
}

fn settle(app: &mut MeridianApp, ctx: &egui::Context) {
    for i in 0..4 {
        frame(app, ctx, f64::from(i), Vec::new());
    }
}

/// Edit the document, so a Save has something to keep, then press Cmd+S.
fn edit_and_save(app: &mut MeridianApp, ctx: &egui::Context) {
    app.chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 28".to_owned()),
            order: None,
        });
    settle(app, ctx);
    let command = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    frame(
        app,
        ctx,
        10.0,
        vec![egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: command,
        }],
    );
    settle(app, ctx);
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

#[test]
fn a_protocol_saved_into_panels_reopens_on_its_saved_dashboard() {
    let older = Older::new("reopens");
    assert!(!older.dashboard().exists(), "no dashboards/ file is there");

    let (app, _ctx) = older.open();

    assert_eq!(
        app.chart_doc().spec_path.as_deref(),
        Some(absolute(&older.panel).as_path()),
        "the document reads the chart the earlier build saved"
    );
}

#[test]
fn a_protocol_saved_into_panels_is_not_opened_as_tiles() {
    let older = Older::new("tiles");

    assert!(
        !brightfield_shell::protocol_panels::agent_panels_in(&older.folder),
        "Brightfield's own panel is not a panel an agent wrote"
    );
    // The tables and joins folders an earlier build wrote beside it are Brightfield's too.
    for sub in ["tables", "joins"] {
        let nested = older.folder.join("panels").join(sub);
        std::fs::create_dir_all(&nested).expect("a nested folder");
        std::fs::write(nested.join("orders.yaml"), "plot: []\n").expect("a nested chart");
    }
    assert!(!brightfield_shell::protocol_panels::agent_panels_in(
        &older.folder
    ));
}

#[test]
fn a_panel_an_agent_wrote_beside_brightfields_own_still_opens_as_tiles() {
    let older = Older::new("agent");
    std::fs::write(
        older.folder.join("panels").join("by_agent.yaml"),
        "plot: []\n",
    )
    .expect("an agent's panel");

    assert!(brightfield_shell::protocol_panels::agent_panels_in(
        &older.folder
    ));
}

#[test]
fn saving_a_protocol_that_has_an_older_panel_writes_dashboards_and_leaves_the_panel() {
    let older = Older::new("saves");
    let before = std::fs::read(&older.panel).expect("the older chart reads");
    let (mut app, ctx) = older.open();

    edit_and_save(&mut app, &ctx);

    assert!(
        older.dashboard().is_file(),
        "Save wrote {}",
        older.dashboard().display()
    );
    assert_eq!(
        std::fs::read(&older.panel).expect("the older chart is still there"),
        before,
        "the older chart is byte-identical"
    );
    let (reopened, _ctx) = older.open();
    assert_eq!(
        reopened.chart_doc().spec_path.as_deref(),
        Some(absolute(&older.dashboard()).as_path()),
        "the reopen prefers dashboards/ over panels/"
    );
}

/// Open the Protocol with a version store at `root`, and the Versions panel shown.
fn open_showing_versions(older: &Older, root: &Path) -> MeridianApp {
    open_with_history(older, root).0
}

/// The same, with the window's context for the frames that follow.
fn open_with_history(older: &Older, root: &Path) -> (MeridianApp, egui::Context) {
    use brightfield_workbench::arrangement::LEDGER_RAIL;
    let manifest = older.folder.join("arcform.yaml");
    let boot = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("reopen {}: {e}", manifest.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light).keeping_history(Some(
        brightfield_protocol::HistoryStore::At(root.join("history")),
    ));
    app.set_versions_env(
        brightfield_shell::versions::Clock::System,
        Some(root.to_path_buf()),
    );
    let ctx = egui::Context::default();
    settle(&mut app, &ctx);
    let click = |app: &mut MeridianApp, at: egui::Pos2| {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        frame(app, &ctx, 0.0, vec![egui::Event::PointerMoved(at)]);
        frame(app, &ctx, 0.0, vec![button(true), button(false)]);
        settle(app, &ctx);
    };
    // A saved Protocol opens with the ledger rail shut.
    if app.rail_is_collapsed(LEDGER_RAIL) {
        let at = app
            .rail_collapse_rect(LEDGER_RAIL)
            .expect("the shut rail drew its control")
            .center();
        click(&mut app, at);
    }
    // The ledger's names are not at fixed places for a saved Protocol, so each is tried.
    for index in 0..8 {
        if app.rail_pane_title(LEDGER_RAIL).as_deref() == Some("Versions") {
            break;
        }
        if let Some(rect) = app.rail_name_rect(LEDGER_RAIL, index) {
            click(&mut app, rect.center());
        }
    }
    assert_eq!(
        app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("Versions"),
        "the click opened the Versions panel"
    );
    (app, ctx)
}

/// The rows the Versions panel lists, newest first: each row's kind and the file it was
/// recorded under, relative to the Protocol's folder.
fn listed(
    app: &MeridianApp,
    folder: &Path,
) -> Vec<(brightfield_protocol::chart_history::HistoryKind, String)> {
    match app.chart_doc().versions().listing() {
        brightfield_shell::versions::Listing::Listed { rows, .. } => rows
            .iter()
            .map(|row| {
                let file = row.file.strip_prefix(folder).unwrap_or(&row.file);
                (row.recorded, file.display().to_string())
            })
            .collect(),
        other => panic!("the panel lists versions, not {other:?}"),
    }
}

fn seed_panels_history(older: &Older, root: &Path) {
    let history = brightfield_protocol::chart_history::LocalHistory::at_root(root.join("history"));
    history
        .record_checkpoint_for_file(&older.panel, "# an earlier text\n")
        .expect("a version records");
    history
        .record_save_for_file(&older.panel, "# the text saved last\n")
        .expect("a version records");
}

#[test]
fn after_the_first_save_the_panel_lists_the_panels_versions_and_the_new_one() {
    let older = Older::new("older_after_save");
    let root = older.folder.parent().unwrap().to_path_buf();
    seed_panels_history(&older, &root);
    let (mut app, ctx) = open_with_history(&older, &root);

    edit_and_save(&mut app, &ctx);
    settle(&mut app, &ctx);

    assert!(older.dashboard().is_file(), "Save wrote dashboards/");
    let rows = listed(&app, &older.folder);
    let under = |folder: &str| rows.iter().filter(|(_, f)| f.starts_with(folder)).count();
    assert_eq!(
        under("panels"),
        2,
        "the panels/ versions stay listed: {rows:?}"
    );
    assert_eq!(under("dashboards"), 1, "the new Save is listed: {rows:?}");
}

#[test]
fn a_version_kept_by_closing_without_saving_is_listed_after_a_reopen() {
    use brightfield_protocol::chart_history::HistoryKind;
    let older = Older::new("older_close");
    let root = older.folder.parent().unwrap().to_path_buf();
    seed_panels_history(&older, &root);
    let (mut app, ctx) = open_with_history(&older, &root);
    app.chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 28".to_owned()),
            order: None,
        });
    settle(&mut app, &ctx);
    // Close, then answer "Close without saving".
    let close = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        viewports: std::iter::once((
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                events: vec![egui::ViewportEvent::Close],
                ..Default::default()
            },
        ))
        .collect(),
        ..Default::default()
    };
    let _ = ctx.run_ui(close, |ui| app.draw(ui));
    settle(&mut app, &ctx);
    frame(
        &mut app,
        &ctx,
        0.0,
        vec![egui::Event::Key {
            key: egui::Key::D,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }],
    );
    settle(&mut app, &ctx);
    drop(app);

    let app = open_showing_versions(&older, &root);

    let rows = listed(&app, &older.folder);
    assert!(
        rows.iter().any(|(kind, _)| *kind == HistoryKind::Unsaved),
        "the version kept by the close is listed: {rows:?}"
    );
    assert_eq!(
        rows.iter().filter(|(_, f)| f.starts_with("panels")).count(),
        2,
        "and so are the panels/ versions: {rows:?}"
    );
}

#[test]
fn the_versions_an_earlier_build_kept_for_the_panels_file_are_listed_after_a_reopen() {
    let older = Older::new("older_versions");
    let history = brightfield_protocol::chart_history::LocalHistory::at_root(
        older.folder.parent().unwrap().join("history"),
    );
    history
        .record_checkpoint_for_file(&older.panel, "# an earlier text\n")
        .expect("a version records");
    history
        .record_save_for_file(&older.panel, "# the text saved last\n")
        .expect("a version records");

    let app = open_showing_versions(&older, older.folder.parent().unwrap());

    match app.chart_doc().versions().listing() {
        brightfield_shell::versions::Listing::Listed { rows, .. } => {
            assert_eq!(
                rows.len(),
                2,
                "both versions of the panels/ file are listed"
            );
        }
        other => panic!("the panel lists the older file's versions, not {other:?}"),
    }
}

#[test]
fn a_protocol_with_no_older_file_lists_nothing_for_a_chart_never_saved() {
    let older = Older::new("no_older_versions");
    std::fs::remove_dir_all(older.folder.join("panels")).expect("no older file");

    let app = open_showing_versions(&older, older.folder.parent().unwrap());

    assert_eq!(
        app.chart_doc().versions().listing(),
        &brightfield_shell::versions::Listing::Empty
    );
}
