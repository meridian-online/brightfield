//! A Protocol renamed from the window, moved by the title band's Location field, or moved in the
//! Finder keeps running: its folder and its `name:` change together, arc's working database moves
//! to the new path's key, the source paths written relative to the folder that leave it are
//! rewritten, and the window, its Recents row and the chart's version history follow it. A rename
//! is kept at once, so it leaves no unsaved mark.
//!
//! Every window is headless, with the `brightfield-shell` binary cargo built as its runner, and the
//! config directory, the Protocols folder and arc's directories point at a scratch folder of this
//! file's, so nothing is written under the home directory.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::support::harness::{button as button_at, command, press};
use brightfield_protocol::chart_history::HistoryKind;
use brightfield_protocol::HistoryStore;
use brightfield_shell::design::Mode;
use brightfield_shell::open_queue::OpenRequest;
use brightfield_shell::overlays::{CloseAnswer, MOVE_QUESTION_TITLE, RENAME_QUESTION_TITLE};
use brightfield_shell::rename;
use brightfield_shell::run::Runner;
use brightfield_shell::window::{
    Boot, Leaving, MeridianApp, PlaceField, DOOR_RENAME_UNDER_A_RUN,
    FINDER_MOVE_NOT_FOLLOWED_TITLE, FOLDER_GONE_BANNER, MOVE_PROTOCOL_BANNER, NOT_FOLLOWED_BANNER,
    UNSAVED_MARK,
};

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input", "elsewhere"] {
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

/// A copy of the committed California Housing sample, named `<name>.csv`, in a folder of its own.
fn housing_copy(name: &str) -> PathBuf {
    let dir = scratch().join("input").join(name);
    std::fs::create_dir_all(&dir).expect("an input folder");
    let csv = dir.join(format!("{name}.csv"));
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv"),
        &csv,
    )
    .expect("the housing sample copies");
    csv
}

/// The `name:` an `arcform.yaml` gives its Protocol.
fn manifest_name(dir: &Path) -> String {
    let text = std::fs::read_to_string(dir.join("arcform.yaml")).expect("the manifest reads");
    brightfield_protocol::parse_manifest_str(&text)
        .expect("the manifest parses")
        .name
}

/// The version store every window here keeps its chart versions in.
fn history() -> HistoryStore {
    HistoryStore::At(scratch().join("history"))
}

/// The working database arc keeps for the Protocol in `dir`.
fn database(dir: &Path) -> PathBuf {
    arc::spec::protocol_db_path(dir).expect("arc reads the manifest")
}

/// One headless window, holding the one-source Protocol it was opened on.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
}

impl Window {
    fn new() -> Self {
        scratch();
        Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
                .keeping_history(Some(history())),
            ctx: egui::Context::default(),
            time: 0.0,
        }
    }

    /// The window, with the one-source Protocol of a fresh copy of the housing sample named
    /// `name` made and opened through the open queue.
    fn opened(name: &str) -> Self {
        let mut win = Self::new();
        win.open(OpenRequest::Path(housing_copy(name)));
        assert_eq!(
            win.dir(),
            Some(scratch().join("protocols").join(name)),
            "the window holds the Protocol it made: {}",
            win.said()
        );
        win
    }

    fn open(&mut self, request: OpenRequest) {
        self.app.open_queue().push(request);
        self.settle();
    }

    /// The folder of the Protocol the window holds.
    fn dir(&self) -> Option<PathBuf> {
        self.app.own_protocol().map(|p| p.dir.clone())
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0;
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
            time: Some(self.time),
            modifiers,
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn click(&mut self, at: egui::Pos2) {
        self.run(vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ]);
        self.settle();
    }

    /// Replace what the focused field holds with `text` and press Enter.
    fn type_over(&mut self, text: &str) {
        self.run(vec![press(egui::Key::A, command())]);
        self.run(vec![egui::Event::Text(text.to_owned())]);
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        self.settle();
    }

    fn said(&self) -> String {
        self.app
            .notifications()
            .iter()
            .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Run the whole Protocol with Cmd+Enter, wait for it to land, and assert its record says it
    /// succeeded.
    fn run_and_succeed(&mut self) {
        self.run(vec![press(egui::Key::Enter, command())]);
        assert!(
            self.app.run_in_progress(),
            "cmd-enter started a run: {}",
            self.said()
        );
        let deadline = Instant::now() + Duration::from_secs(120);
        while self.app.run_outstanding() {
            assert!(Instant::now() < deadline, "the run did not land");
            self.run(Vec::new());
            std::thread::sleep(Duration::from_millis(5));
        }
        self.settle();
        let run = self.app.protocol_model().run();
        assert!(
            run.is_some_and(|r| r.outcome == brightfield_protocol::contract::Outcome::Success),
            "the run succeeded: {:?}; {}",
            run.map(|r| r.outcome),
            self.said()
        );
    }

    /// Keep a filter on the grid, unsaved.
    fn keep_filter(&mut self) {
        self.app
            .chart_doc_mut()
            .apply_grid_view(brightfield_engine::RowsView {
                condition: Some("house_age > 28".to_owned()),
                order: None,
            });
        self.settle();
        assert!(self.app.title().contains(UNSAVED_MARK));
    }
}

#[test]
fn rename_renames_the_folder_and_the_protocol_still_runs() {
    let mut win = Window::opened("rename_runs");
    let old = win.dir().expect("a Protocol");
    let old_db = database(&old);
    assert!(old_db.is_file(), "the open ran the Protocol: {old_db:?}");

    win.app.rename_protocol(&win.ctx.clone(), "renamed_runs");
    win.settle();

    let new = scratch().join("protocols").join("renamed_runs");
    assert_eq!(win.dir(), Some(new.clone()), "{}", win.said());
    assert!(!old.exists(), "the old folder is gone");
    assert_eq!(manifest_name(&new), "renamed_runs");
    assert!(
        database(&new).is_file(),
        "arc's database is at the new path's key"
    );
    assert!(
        !old_db.exists(),
        "and not left at the old path's key: {old_db:?}"
    );
    assert_eq!(rename::moved_since(&new), None, "the new place is recorded");
    win.run_and_succeed();
}

/// Whether a banner with the id `id` stands in the window.
fn banner_up(app: &MeridianApp, id: &str) -> bool {
    app.notifications()
        .iter()
        .any(|n| n.id == meridian_egui::NotificationId::new(id))
}

impl Window {
    /// Draw frames until the open on a worker has landed.
    fn land_worker_open(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(120);
        while self.app.opening_protocol().is_some() {
            assert!(Instant::now() < deadline, "the reopen did not land");
            self.run(Vec::new());
            std::thread::sleep(Duration::from_millis(5));
        }
        self.settle();
    }
}

#[test]
fn a_rename_reopens_the_protocol_on_a_worker_and_draws_no_gone_folder_meanwhile() {
    let mut win = Window::opened("rename_on_worker");
    let old = win.dir().expect("a Protocol");
    win.app.set_opening_protocols_on_a_worker(true);
    win.app.hold_worker_opens(true);

    win.app
        .rename_protocol(&win.ctx.clone(), "renamed_on_worker");
    let new = scratch().join("protocols").join("renamed_on_worker");
    assert!(!old.exists(), "the folder is renamed before the reopen");
    assert_eq!(
        win.app.opening_protocol(),
        Some(new.to_string_lossy().as_ref()),
        "the reopen runs on a worker: {}",
        win.said()
    );
    let deadline = Instant::now() + Duration::from_secs(120);
    while !win.app.worker_open_read() {
        assert!(Instant::now() < deadline, "the reopen did not read");
        win.run(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
    // Frames drawn while the reopen waits to land hold no Protocol at the old path, so the
    // folder-gone guard has nothing to say.
    assert_eq!(win.app.held_protocol_dir(), None, "{}", win.said());
    assert!(win.app.front_door_is_live());
    assert!(
        !banner_up(&win.app, FOLDER_GONE_BANNER),
        "no folder-gone banner while it reopens: {}",
        win.said()
    );
    assert!(
        banner_up(&win.app, "open-protocol"),
        "the Opening banner stands: {}",
        win.said()
    );

    win.app.hold_worker_opens(false);
    win.land_worker_open();
    assert_eq!(win.dir(), Some(new.clone()), "{}", win.said());
    assert!(!banner_up(&win.app, FOLDER_GONE_BANNER), "{}", win.said());
    assert!(!banner_up(&win.app, "open-protocol"), "{}", win.said());
    assert!(
        win.app
            .layout()
            .recents
            .iter()
            .any(|r| Path::new(&r.id).starts_with(&new)),
        "the reopen is remembered at the new path: {:?}",
        win.app.layout().recents
    );
    win.run_and_succeed();
}

#[test]
fn a_move_reopens_the_protocol_on_a_worker() {
    let mut win = Window::opened("relocated_on_worker");
    let old = win.dir().expect("a Protocol");
    let to = scratch().join("elsewhere").join("worker_move");
    std::fs::create_dir_all(&to).expect("the new parent");
    win.app.set_opening_protocols_on_a_worker(true);

    win.app.relocate_protocol(&win.ctx.clone(), &to);
    let new = to.join("relocated_on_worker");
    assert_eq!(
        win.app.opening_protocol(),
        Some(new.to_string_lossy().as_ref()),
        "the reopen runs on a worker: {}",
        win.said()
    );
    win.land_worker_open();
    assert!(!old.exists(), "the old folder is gone");
    assert_eq!(win.dir(), Some(new), "{}", win.said());
    assert!(!banner_up(&win.app, FOLDER_GONE_BANNER), "{}", win.said());
}

#[test]
fn rename_keeps_recents_and_versions() {
    let mut win = Window::opened("rename_recents");
    let old = win.dir().expect("a Protocol");
    win.keep_filter();
    win.run(vec![press(egui::Key::S, command())]);
    win.settle();
    assert!(!win.app.title().contains(UNSAVED_MARK), "{}", win.said());
    let chart = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the saved chart has a file");
    let inside = chart
        .strip_prefix(&old)
        .expect("inside the Protocol")
        .to_path_buf();
    let before = history()
        .versions(&chart)
        .expect("the versions list")
        .versions
        .len();
    assert!(before > 0, "the save recorded a version");
    assert!(
        win.app
            .layout()
            .recents
            .iter()
            .any(|r| Path::new(&r.id).starts_with(&old)),
        "the save remembered the Protocol: {:?}",
        win.app.layout().recents
    );

    win.app.rename_protocol(&win.ctx.clone(), "renamed_recents");
    win.settle();

    let new = scratch().join("protocols").join("renamed_recents");
    assert_eq!(win.dir(), Some(new.clone()), "{}", win.said());
    let recents = &win.app.layout().recents;
    assert!(
        recents.iter().any(|r| Path::new(&r.id).starts_with(&new)),
        "the row is under the new path: {recents:?}"
    );
    assert!(
        !recents.iter().any(|r| Path::new(&r.id).starts_with(&old)),
        "and none is left under the old one: {recents:?}"
    );
    let listed = history()
        .versions(&new.join(&inside))
        .expect("the versions list under the new path")
        .versions;
    assert_eq!(listed.len(), before, "every version followed");
    assert!(
        listed.iter().all(|v| v.on_this_machine),
        "each with its text on this machine"
    );
}

#[test]
fn rename_to_a_taken_name_is_refused() {
    let mut win = Window::opened("rename_taken");
    let dir = win.dir().expect("a Protocol");
    let taken = scratch().join("protocols").join("rename_taken_other");
    std::fs::create_dir_all(&taken).expect("a folder in the way");
    let manifest = std::fs::read_to_string(dir.join("arcform.yaml")).expect("the manifest");

    let refused = rename::rename(&dir, "rename_taken_other");
    assert!(refused.is_err(), "a taken name is refused");
    for bad in ["", "a/b"] {
        assert!(rename::rename(&dir, bad).is_err(), "{bad:?} is refused");
    }

    // The window says why, and keeps the Protocol where it was.
    win.app
        .rename_protocol(&win.ctx.clone(), "rename_taken_other");
    win.settle();
    assert_eq!(win.dir(), Some(dir.clone()));
    assert!(
        win.said().contains("rename_taken_other"),
        "a banner names the taken name: {}",
        win.said()
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("arcform.yaml")).expect("the manifest"),
        manifest,
        "the manifest is as it was"
    );
    assert_eq!(
        std::fs::read_dir(&taken).expect("the other folder").count(),
        0,
        "nothing was moved into the other folder"
    );
}

#[test]
fn a_protocol_moved_in_finder_finds_its_sources() {
    let win = Window::opened("finder_moved");
    let dir = win.dir().expect("a Protocol");
    let csv = scratch()
        .join("input")
        .join("finder_moved")
        .join("finder_moved.csv")
        .canonicalize()
        .expect("the source");
    let package = dir.join("packages/finder_moved/datapackage.json");
    let path_in = |package: &Path| -> String {
        let text = std::fs::read_to_string(package).expect("the package reads");
        let value: serde_json::Value = serde_json::from_str(&text).expect("the package parses");
        value["resources"][0]["path"]
            .as_str()
            .expect("a resource path")
            .to_owned()
    };
    let relative = path_in(&package);
    assert!(
        relative.starts_with(".."),
        "the fixture's package names its source by a path leaving the folder: {relative}"
    );
    let canonical = dir.canonicalize().expect("the folder");
    drop(win);

    // Moved into a group, as the Finder would.
    let group = scratch().join("protocols").join("a_group");
    std::fs::create_dir_all(&group).expect("a group");
    let moved = group.join("finder_moved");
    std::fs::rename(&dir, &moved).expect("the folder moves");
    let was = rename::moved_since(&moved).expect("the open can tell it moved");
    assert_eq!(was, canonical, "where it was last recorded");

    let mut win = Window::new();
    win.open(OpenRequest::Path(moved.clone()));
    assert_eq!(win.dir(), Some(moved.clone()), "it opened: {}", win.said());
    let repaired = path_in(&moved.join("packages/finder_moved/datapackage.json"));
    assert_ne!(repaired, relative, "the package's path was rewritten");
    assert_eq!(
        moved
            .join("packages/finder_moved")
            .join(&repaired)
            .canonicalize()
            .expect("the repaired path names a file"),
        csv,
        "and it names the source again"
    );
    assert_eq!(
        rename::moved_since(&moved),
        None,
        "the new place is recorded"
    );
    win.run_and_succeed();
}

#[test]
fn a_finder_move_whose_repair_fails_says_so_on_open() {
    let win = Window::opened("finder_spoiled");
    let dir = win.dir().expect("a Protocol");
    drop(win);
    let group = scratch().join("protocols").join("a_spoiled_group");
    std::fs::create_dir_all(&group).expect("a group");
    let moved = group.join("finder_spoiled");
    std::fs::rename(&dir, &moved).expect("the folder moves");
    // A package that cannot be read, so the repair on open fails.
    std::fs::write(
        moved.join("packages/finder_spoiled/datapackage.json"),
        "{ not json",
    )
    .expect("the package is spoiled");

    let mut win = Window::new();
    win.open(OpenRequest::Path(moved.clone()));
    let said = win
        .app
        .notifications()
        .iter()
        .find(|n| n.id == meridian_egui::NotificationId::new(NOT_FOLLOWED_BANNER))
        .unwrap_or_else(|| panic!("a banner says what did not follow: {}", win.said()));
    assert_eq!(said.title, FINDER_MOVE_NOT_FOLLOWED_TITLE);
    assert!(
        said.body
            .as_deref()
            .is_some_and(|b| b.starts_with(rename::SOURCES_NOT_FOLLOWED)),
        "{:?}",
        said.body
    );
}

#[test]
fn a_protocol_that_did_not_move_raises_no_move_warning() {
    let dir = scratch().join("not_moved_unreadable");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    // A record that will not read: nothing says the folder moved, and its place cannot be
    // recorded either.
    std::fs::write(dir.join(".sources.json"), "{ not json").expect("the record");
    assert_eq!(rename::moved_since(&dir), None);
    assert_eq!(
        rename::follow_a_move(&dir),
        Vec::<String>::new(),
        "a folder that did not move is not said to have moved"
    );
}

#[test]
fn a_source_inside_the_protocol_follows_a_rename() {
    use brightfield_shell::own_files;
    let parent = scratch().join("inside_source");
    let _ = std::fs::remove_dir_all(&parent);
    std::fs::create_dir_all(&parent).expect("a parent");
    let mut p = own_files::create_empty(&parent).expect("an empty Protocol");
    // The source is kept in the Protocol's own folder.
    let csv = p.dir.join("kept_inside.csv");
    std::fs::write(&csv, "id,name\n1,Ada\n2,Bo\n").expect("the source");
    own_files::add_source_with(
        &mut p,
        &csv,
        &[],
        &Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")),
        &brightfield_shell::discovery::StandIn,
    )
    .expect("the source adds");
    let old = p.dir.canonicalize().expect("the folder");

    let moved = rename::rename_with(&p.dir, "inside_renamed", &rename::FolderOps::system())
        .expect("the rename");
    let new = moved.to.canonicalize().expect("the new folder");
    assert!(moved.warnings.is_empty(), "{:?}", moved.warnings);

    let loads: Vec<String> = std::fs::read_dir(new.join("models"))
        .expect("the models folder")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("_load_"))
        .map(|e| std::fs::read_to_string(e.path()).expect("the load step"))
        .collect();
    assert!(!loads.is_empty());
    for sql in &loads {
        assert!(
            sql.contains(&*new.join("kept_inside.csv").to_string_lossy()),
            "the load step reads the source in the new folder: {sql}"
        );
        assert!(!sql.contains(&*old.to_string_lossy()), "{sql}");
    }
    let sources = std::fs::read_to_string(new.join(".sources.json")).expect("the record");
    let value: serde_json::Value = serde_json::from_str(&sources).expect("it parses");
    let file = value["tables"][0]["file"]
        .as_str()
        .expect("a file")
        .to_owned();
    assert!(
        Path::new(&file).starts_with(&new) || Path::new(&file).starts_with(&moved.to),
        "the record names the new folder: {file}"
    );
}

#[test]
fn repair_rewrites_paths_that_the_move_broke_and_nothing_else() {
    let root = scratch().join("repair");
    let _ = std::fs::remove_dir_all(&root);
    let was = root.join("old").join("p");
    let now = root.join("new").join("deeper").join("p");
    std::fs::create_dir_all(now.join("packages/sales")).expect("the fixture");
    std::fs::create_dir_all(root.join("data")).expect("the data folder");
    // The data the paths name, still where it was: the Protocol moved without it.
    std::fs::write(root.join("data").join("sales.csv"), "a\n1\n").expect("the data");
    std::fs::write(
        now.join("packages/sales/datapackage.json"),
        r#"{"resources":[{"name":"sales","path":"../../../../data/sales.csv"},{"name":"inside","path":"../../local/x.csv"}]}"#,
    )
    .expect("a package");
    std::fs::write(
        now.join(".sources.json"),
        r#"{"tables":[{"name":"sales","file":"../../data/sales.csv","reader":"csv"},{"name":"abs","file":"/data/abs.csv","reader":"csv"}],"skipped":[]}"#,
    )
    .expect("a record");
    std::fs::create_dir_all(now.join("panels/tables")).expect("the panels folder");
    std::fs::write(
        now.join("panels/tables/sales.yaml"),
        format!(
            "data:\n  opened:\n    file: '{}'\n  other:\n    file: '/data/abs.parquet'\n",
            was.join(".grid/sales.parquet").display()
        ),
    )
    .expect("a table's chart");

    let count = rename::repair(&now, &was).expect("the repair runs");

    assert_eq!(
        count, 3,
        "the package's leaving path, the record's, and the chart's grid copy"
    );
    let chart = std::fs::read_to_string(now.join("panels/tables/sales.yaml")).unwrap();
    assert!(
        chart.contains(&format!(
            "file: '{}'",
            now.join(".grid/sales.parquet").display()
        )),
        "{chart}"
    );
    assert!(
        chart.contains("file: '/data/abs.parquet'"),
        "a path outside is left: {chart}"
    );
    let package = std::fs::read_to_string(now.join("packages/sales/datapackage.json")).unwrap();
    assert!(
        package.contains("\"../../../../../data/sales.csv\""),
        "{package}"
    );
    assert!(
        package.contains("\"../../local/x.csv\""),
        "an inside path is left: {package}"
    );
    let sources = std::fs::read_to_string(now.join(".sources.json")).unwrap();
    assert!(sources.contains("\"../../../data/sales.csv\""), "{sources}");
    assert!(
        sources.contains("\"/data/abs.csv\""),
        "an absolute path is left: {sources}"
    );
    assert_eq!(
        rename::repair(&now, &now).expect("again"),
        0,
        "nothing to do in place"
    );
}

#[test]
fn rename_repairs_file_paths_in_charts_and_dashboards() {
    let root = scratch().join("repair_dashboards");
    let _ = std::fs::remove_dir_all(&root);
    let was = root.join("old").join("p");
    let now = root.join("new").join("p");
    let grid = was.join(".grid/sales.parquet");
    let chart = |file: &Path| format!("data:\n  opened:\n    file: '{}'\n", file.display());
    let files = [
        "charts/c.yaml",
        "dashboards/d.yaml",
        "dashboards/tables/sales.yaml",
        "dashboards/joins/j.yaml",
    ];
    for file in files {
        let path = now.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).expect("the folder");
        std::fs::write(&path, chart(&grid)).expect("a chart");
    }

    let count = rename::repair(&now, &was).expect("the repair runs");

    assert_eq!(count, 4, "one path in each file");
    for file in files {
        let text = std::fs::read_to_string(now.join(file)).unwrap();
        assert!(
            text.contains(&format!(
                "file: '{}'",
                now.join(".grid/sales.parquet").display()
            )),
            "{file}: {text}"
        );
    }
}

#[test]
fn rename_is_kept_at_once() {
    let mut win = Window::opened("kept_at_once");
    assert!(!win.app.title().contains(UNSAVED_MARK));

    // F2 opens the name field in the title band, holding the Protocol's name.
    win.run(vec![press(egui::Key::F2, egui::Modifiers::NONE)]);
    win.settle();
    assert_eq!(
        win.app.place_field(),
        Some(PlaceField::Name),
        "F2 opened the name field"
    );
    win.type_over("kept_at_once_renamed");

    let new = scratch().join("protocols").join("kept_at_once_renamed");
    assert_eq!(win.dir(), Some(new.clone()), "{}", win.said());
    assert_eq!(win.app.place_field(), None, "the field closed");
    assert!(
        !win.app.title().contains(UNSAVED_MARK),
        "a rename leaves no unsaved mark: {}",
        win.app.title()
    );
    assert!(!win.app.has_unsaved_work());
}

#[test]
fn a_rename_over_a_draft_asks_the_close_question_first() {
    let mut win = Window::opened("rename_over_draft");
    win.keep_filter();

    win.app
        .rename_protocol(&win.ctx.clone(), "rename_over_draft_2");
    win.settle();

    assert!(
        matches!(win.app.leaving(), Some(Leaving::Move(_))),
        "the rename waits for the question: {:?}",
        win.app.leaving()
    );
    let question = win.app.close_question().expect("the question is up");
    assert_eq!(question.title(), RENAME_QUESTION_TITLE);
    assert_eq!(
        question.answer_label(CloseAnswer::CloseWithoutSaving),
        "Save version and rename"
    );
    assert!(
        scratch()
            .join("protocols")
            .join("rename_over_draft")
            .exists(),
        "nothing moved yet"
    );
    win.app
        .answer_close_question(&win.ctx.clone(), CloseAnswer::SaveAndClose);
    win.settle();
    let new = scratch().join("protocols").join("rename_over_draft_2");
    assert_eq!(win.dir(), Some(new.clone()), "{}", win.said());
    assert!(
        std::fs::read_to_string(new.join("arcform.yaml"))
            .expect("the manifest")
            .contains("_filtered_by_house_age"),
        "the draft was saved before the move"
    );
}

#[test]
fn relocate_moves_the_protocol_and_it_still_runs() {
    let mut win = Window::opened("relocated");
    let old = win.dir().expect("a Protocol");
    let elsewhere = scratch().join("elsewhere");
    // A folder of the same name is already there, so the move claims the next name.
    std::fs::create_dir_all(elsewhere.join("relocated")).expect("a folder in the way");

    assert!(
        rename::relocate(&old, &old.join("packages")).is_err(),
        "a move into the Protocol itself is refused"
    );
    win.app.relocate_protocol(&win.ctx.clone(), &elsewhere);
    win.settle();

    let new = elsewhere.join("relocated-2");
    assert_eq!(win.dir(), Some(new.clone()), "{}", win.said());
    assert!(!old.exists(), "the old folder is gone");
    assert_eq!(manifest_name(&new), "relocated_2");
    assert!(database(&new).is_file(), "arc's database moved with it");
    win.run_and_succeed();
}

#[test]
fn the_location_field_moves_it() {
    let mut win = Window::opened("location_field");
    let old = win.dir().expect("a Protocol");
    let to = scratch().join("elsewhere").join("by_location");
    std::fs::create_dir_all(&to).expect("the new parent");

    // The band's name opens the two fields, the name's first; the Location's link beside it
    // opens that one in its place.
    assert_eq!(
        win.app.title_place_rects(),
        None,
        "the fields are drawn at rest"
    );
    let name = win
        .app
        .title_name_rect()
        .expect("the title band drew the Protocol's name");
    win.click(name.center());
    win.settle();
    assert_eq!(win.app.place_field(), Some(PlaceField::Name));
    let field = win
        .app
        .title_place_rects()
        .expect("the title band drew the Location field")
        .location
        .expect("the Location field fits a wide window");
    win.click(field.center());
    win.settle();
    assert_eq!(win.app.place_field(), Some(PlaceField::Location));
    win.type_over(&to.to_string_lossy());

    let new = to.join("location_field");
    assert_eq!(win.dir(), Some(new.clone()), "{}", win.said());
    assert!(!old.exists());
    assert!(!win.app.title().contains(UNSAVED_MARK));
}

#[test]
fn relocate_across_volumes_copies_then_removes() {
    let win = Window::opened("across_volumes");
    let old = win.dir().expect("a Protocol");
    drop(win);
    let files_before: Vec<PathBuf> = walk(&old)
        .into_iter()
        .map(|p| p.strip_prefix(&old).unwrap().to_path_buf())
        .collect();
    let to = scratch().join("elsewhere").join("other_volume");
    std::fs::create_dir_all(&to).expect("the new parent");
    let tried = std::cell::Cell::new(0);

    let crosses = |_: &Path, _: &Path| {
        tried.set(tried.get() + 1);
        Err(std::io::Error::from(std::io::ErrorKind::CrossesDevices))
    };
    let moved = rename::relocate_with(
        &old,
        &to,
        &rename::FolderOps {
            rename: &crosses,
            remove: &|dir| std::fs::remove_dir_all(dir),
        },
    )
    .expect("the move copies instead");
    assert_eq!(moved.left_behind, None);
    let new = moved.to;

    assert!(tried.get() >= 1, "the rename was tried first");
    assert_eq!(new, to.join("across_volumes"));
    assert!(
        !old.exists(),
        "the original is removed once the copy checks"
    );
    let files_after: Vec<PathBuf> = walk(&new)
        .into_iter()
        .map(|p| p.strip_prefix(&new).unwrap().to_path_buf())
        .collect();
    assert_eq!(files_after, files_before, "every file was copied");
    assert!(database(&new).is_file(), "arc's database moved with it");
}

/// The files under `dir`, sorted.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at).expect("a folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a_front_door_row_renames_its_protocol() {
    let mut saved = Window::opened("door_row");
    let old = saved.dir().expect("a Protocol");
    saved.keep_filter();
    saved.run(vec![press(egui::Key::S, command())]);
    saved.settle();
    let layout = saved.app.layout().clone();
    drop(saved);

    // A window holding nothing, its door listing the Protocol.
    let mut win = Window {
        app: MeridianApp::headless_with_layout(Boot::empty(), layout, Mode::Light)
            .keeping_history(Some(history())),
        ctx: egui::Context::default(),
        time: 0.0,
    };
    win.settle();
    assert!(win.app.front_door_is_live(), "the door shows");
    let row = win
        .app
        .front_door_rows()
        .iter()
        .find(|r| Path::new(&r.id).starts_with(&old))
        .cloned()
        .expect("the door has a row for the Protocol");

    // F2 over the row opens its name for typing.
    win.run(vec![egui::Event::PointerMoved(row.rect.center())]);
    win.run(vec![press(egui::Key::F2, egui::Modifiers::NONE)]);
    win.settle();
    assert_eq!(win.app.door_rename_row(), Some(row.id.as_str()));
    win.type_over("door_row_renamed");

    let new = scratch().join("protocols").join("door_row_renamed");
    assert!(new.join("arcform.yaml").is_file(), "{}", win.said());
    assert!(!old.exists(), "the old folder is gone");
    assert_eq!(manifest_name(&new), "door_row_renamed");
    assert!(win.app.front_door_is_live(), "the door stays");
    assert!(
        win.app
            .front_door_rows()
            .iter()
            .any(|r| Path::new(&r.id).starts_with(&new)),
        "the row names the new folder: {:?}",
        win.app.front_door_rows()
    );
}

#[test]
fn a_door_row_of_the_protocol_left_for_home_renames_it_and_stays_on_the_door() {
    let mut win = Window::opened("door_held");
    let old = win.dir().expect("a Protocol");
    win.keep_filter();
    win.run(vec![press(egui::Key::S, command())]);
    win.settle();
    win.run(vec![press(
        egui::Key::H,
        command() | egui::Modifiers::SHIFT,
    )]);
    win.settle();
    let row = win
        .app
        .front_door_rows()
        .iter()
        .find(|r| Path::new(&r.id).starts_with(&old))
        .cloned()
        .expect("a row");
    win.run(vec![egui::Event::PointerMoved(row.rect.center())]);
    win.run(vec![press(egui::Key::F2, egui::Modifiers::NONE)]);
    win.settle();
    win.type_over("door_held_renamed");

    let new = scratch().join("protocols").join("door_held_renamed");
    assert!(new.join("arcform.yaml").is_file(), "{}", win.said());
    assert!(!old.exists());
    assert!(
        win.app.front_door_is_live(),
        "the door holds nothing behind it, so the rename opens nothing: {}",
        win.said()
    );
    assert_eq!(win.dir(), None);
}

/// Make files and folders under `dir` writable again, so the scratch folder can be cleaned up.
#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("permissions");
}

#[test]
fn keeping_the_draft_as_a_version_then_renames() {
    let mut win = Window::opened("keep_version");
    win.keep_filter();
    win.app.rename_protocol(&win.ctx.clone(), "keep_version_2");
    win.settle();
    let file = win
        .app
        .close_question()
        .expect("the question is up")
        .file
        .clone();

    win.app
        .answer_close_question(&win.ctx.clone(), CloseAnswer::CloseWithoutSaving);
    win.settle();

    let new = scratch().join("protocols").join("keep_version_2");
    assert_eq!(win.dir(), Some(new.clone()), "{}", win.said());
    assert!(
        !std::fs::read_to_string(new.join("arcform.yaml"))
            .expect("the manifest")
            .contains("_filtered_by_house_age"),
        "the draft was not written to the manifest"
    );
    let versions = history()
        .versions(&new.join(&file))
        .expect("the versions list")
        .versions;
    assert!(
        versions.iter().any(|v| v.kind == HistoryKind::Unsaved),
        "the draft was kept as a version under the new path: {versions:?}"
    );
    assert!(!win.app.title().contains(UNSAVED_MARK));
}

#[test]
fn keep_editing_leaves_the_protocol_where_it_is() {
    let mut win = Window::opened("keep_editing");
    let dir = win.dir().expect("a Protocol");
    win.keep_filter();
    win.app
        .relocate_protocol(&win.ctx.clone(), &scratch().join("elsewhere"));
    win.settle();
    assert_eq!(
        win.app.close_question().map(|q| q.title()),
        Some(MOVE_QUESTION_TITLE)
    );

    win.app
        .answer_close_question(&win.ctx.clone(), CloseAnswer::KeepEditing);
    win.settle();

    assert_eq!(win.dir(), Some(dir.clone()));
    assert!(dir.join("arcform.yaml").is_file());
    assert!(win.app.leaving().is_none());
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the draft is still there"
    );
}

#[test]
fn a_name_holding_a_quote_keeps_its_saved_charts_reading() {
    let mut win = Window::opened("quoted");
    win.keep_filter();
    win.run(vec![press(egui::Key::S, command())]);
    win.settle();
    assert!(!win.app.title().contains(UNSAVED_MARK), "{}", win.said());

    win.app.rename_protocol(&win.ctx.clone(), "hugh's sales");
    win.settle();

    let new = scratch().join("protocols").join("hugh's sales");
    assert_eq!(win.dir(), Some(new.clone()), "{}", win.said());
    assert_eq!(manifest_name(&new), "hugh_s_sales");
    let canonical = new.canonicalize().expect("the folder");
    for entry in std::fs::read_dir(new.join("dashboards"))
        .expect("the dashboards")
        .flatten()
    {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "yaml") {
            let text = std::fs::read_to_string(&path).expect("a chart");
            let value: serde_yaml::Value = serde_yaml::from_str(&text).expect("the chart parses");
            let file = value["data"]["opened"]["file"]
                .as_str()
                .expect("the chart reads a file");
            assert!(
                Path::new(file).starts_with(&canonical),
                "{} reads from the new folder: {file}",
                path.display()
            );
            assert!(Path::new(file).is_file(), "and it is there: {file}");
        }
    }
    // Opened again, it draws.
    let mut again = Window::new();
    again.open(OpenRequest::Path(new.clone()));
    assert_eq!(again.dir(), Some(new), "{}", again.said());
}

#[test]
fn a_cloned_parent_keeps_paths_that_still_resolve_and_runs() {
    // A parent holding a Protocol and its data, copied whole: the copy's packages still find the
    // copy's data, so their paths are left as they were.
    let bundle = scratch().join("bundle");
    let _ = std::fs::remove_dir_all(&bundle);
    std::fs::create_dir_all(bundle.join("data")).expect("the bundle");
    let csv = bundle.join("data").join("bundle_sales.csv");
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv"),
        &csv,
    )
    .expect("the sample copies");
    let win = {
        let mut win = Window::new();
        win.open(OpenRequest::Path(csv));
        win
    };
    let made = win.dir().expect("a Protocol");
    drop(win);
    // One level deeper than it was made, so its package's path no longer finds the data.
    std::fs::create_dir_all(bundle.join("deep")).expect("a group in the bundle");
    let inside = bundle.join("deep").join("protocol");
    std::fs::rename(&made, &inside).expect("moved into the bundle");
    let package = |dir: &Path| -> String {
        let text = std::fs::read_to_string(dir.join("packages/bundle_sales/datapackage.json"))
            .expect("the package");
        let value: serde_json::Value = serde_json::from_str(&text).expect("it parses");
        value["resources"][0]["path"]
            .as_str()
            .expect("a path")
            .to_owned()
    };
    // Opened in the bundle, the move is followed and the path points at the bundle's data.
    let mut win = Window::new();
    win.open(OpenRequest::Path(inside.clone()));
    assert_eq!(win.dir(), Some(inside.clone()), "{}", win.said());
    let in_bundle = package(&inside);
    assert_eq!(in_bundle, "../../../../data/bundle_sales.csv");
    drop(win);

    let clone = scratch().join("bundle_clone");
    let _ = std::fs::remove_dir_all(&clone);
    copy_dir(&bundle, &clone);
    let cloned = clone.join("deep").join("protocol");
    assert!(
        rename::moved_since(&cloned).is_some(),
        "the clone records the bundle's place"
    );

    // A copy is a folder Brightfield did not make, so it opens restricted until it is trusted.
    let mut win = Window::new();
    win.open(OpenRequest::Path(cloned.clone()));
    assert!(win.app.restricted().is_some(), "{}", win.said());
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .trust_restricted(&ctx, brightfield_shell::window::TrustScope::Protocol));
    win.settle();
    assert_eq!(win.dir(), Some(cloned.clone()), "{}", win.said());
    assert_eq!(
        package(&cloned),
        in_bundle,
        "the clone's path is left as it was"
    );
    assert_eq!(
        cloned
            .join("packages/bundle_sales")
            .join(&in_bundle)
            .canonicalize()
            .expect("it names a file"),
        clone
            .join("data/bundle_sales.csv")
            .canonicalize()
            .expect("the clone's data"),
        "and finds the clone's own data"
    );
    win.run_and_succeed();
}

/// Copy the folder `from` to `to`, as the Finder's duplicate does.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a folder");
    for entry in std::fs::read_dir(from).expect("a folder").flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("a file copies");
        }
    }
}

#[test]
fn a_checked_copy_whose_original_cannot_all_be_removed_is_still_a_move() {
    let win = Window::opened("left_behind");
    let old = win.dir().expect("a Protocol");
    drop(win);
    let to = scratch().join("elsewhere").join("left_behind_volume");
    std::fs::create_dir_all(&to).expect("the new parent");

    let moved = rename::relocate_with(
        &old,
        &to,
        &rename::FolderOps {
            rename: &|_, _| Err(std::io::Error::from(std::io::ErrorKind::CrossesDevices)),
            // Part of the original goes, then the removal fails.
            remove: &|dir| {
                std::fs::remove_dir_all(dir.join("packages"))?;
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            },
        },
    )
    .expect("the checked copy is the move");

    let new = to.join("left_behind");
    assert_eq!(moved.to, new);
    let left = moved.left_behind.expect("what was left is named");
    assert!(left.contains("left_behind"), "{left}");
    assert_eq!(manifest_name(&new), "left_behind");
    assert!(database(&new).is_file(), "arc's database moved to the copy");
    assert_eq!(
        rename::moved_since(&new),
        None,
        "the copy's place is recorded"
    );
    assert!(new.join("packages").is_dir(), "the copy is whole");
}

#[cfg(unix)]
#[test]
fn a_copy_that_fails_is_taken_away_and_the_original_is_untouched() {
    let win = Window::opened("copy_fails");
    let old = win.dir().expect("a Protocol");
    drop(win);
    let to = scratch().join("elsewhere").join("copy_fails_volume");
    std::fs::create_dir_all(&to).expect("the new parent");
    let before = walk(&old);
    let unreadable = old.join(arc::spec::VERSIONS_FILENAME);
    let unreadable = if unreadable.is_file() {
        unreadable
    } else {
        old.join(".sources.json")
    };
    set_mode(&unreadable, 0o000);

    let refused = rename::relocate_with(
        &old,
        &to,
        &rename::FolderOps {
            rename: &|_, _| Err(std::io::Error::from(std::io::ErrorKind::CrossesDevices)),
            remove: &|dir| std::fs::remove_dir_all(dir),
        },
    );
    set_mode(&unreadable, 0o644);

    assert!(refused.is_err(), "a copy that cannot be made is refused");
    assert!(
        !to.join("copy_fails").exists(),
        "the copy and its claim are taken away"
    );
    assert_eq!(walk(&old), before, "the original is as it was");
}

#[cfg(unix)]
#[test]
fn a_rename_that_cannot_read_its_manifest_leaves_no_folder_behind() {
    let win = Window::opened("unreadable");
    let dir = win.dir().expect("a Protocol");
    drop(win);
    let manifest = dir.join("arcform.yaml");
    set_mode(&manifest, 0o000);

    let refused = rename::rename(&dir, "unreadable_2");
    set_mode(&manifest, 0o644);

    assert!(refused.is_err(), "the rename is refused");
    assert!(
        !scratch().join("protocols").join("unreadable_2").exists(),
        "the claimed folder is given up"
    );
    assert!(dir.join("arcform.yaml").is_file());
}

#[test]
fn a_door_row_is_not_renamed_under_a_run() {
    let mut win = Window::opened("door_run");
    let old = win.dir().expect("a Protocol");
    win.keep_filter();
    win.run(vec![press(egui::Key::S, command())]);
    win.settle();
    win.run(vec![press(egui::Key::Enter, command())]);
    assert!(win.app.run_in_progress(), "a run started: {}", win.said());
    win.run(vec![press(
        egui::Key::H,
        command() | egui::Modifiers::SHIFT,
    )]);
    win.settle();
    assert!(win.app.front_door_is_live(), "Home showed the door");
    assert!(win.app.run_outstanding(), "the run is still going");
    let row = win
        .app
        .front_door_rows()
        .iter()
        .find(|r| Path::new(&r.id).starts_with(&old))
        .cloned()
        .expect("the door has a row for the Protocol");
    win.run(vec![egui::Event::PointerMoved(row.rect.center())]);
    win.run(vec![press(egui::Key::F2, egui::Modifiers::NONE)]);
    win.settle();
    assert_eq!(
        win.app.door_rename_row(),
        Some(row.id.as_str()),
        "F2 opened the row's name field"
    );
    win.type_over("door_run_renamed");
    assert_eq!(win.app.door_rename_row(), None, "Enter committed the field");
    let refused = win
        .app
        .notifications()
        .iter()
        .find(|n| n.id == meridian_egui::NotificationId::new(MOVE_PROTOCOL_BANNER))
        .expect("the rename was refused in a banner");
    assert_eq!(refused.title, "The Protocol was not renamed");
    assert_eq!(refused.body.as_deref(), Some(DOOR_RENAME_UNDER_A_RUN));
    assert!(
        old.join("arcform.yaml").is_file(),
        "the folder is where it was"
    );
    assert!(!scratch()
        .join("protocols")
        .join("door_run_renamed")
        .exists());
    let deadline = Instant::now() + Duration::from_secs(120);
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.run(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_door_row_of_a_protocol_the_window_would_not_rename_offers_no_rename() {
    // A Protocol folder an agent wrote: a manifest, and none of the own-files records.
    let dir = scratch().join("elsewhere").join("agent_written");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the folder");
    std::fs::write(
        dir.join("arcform.yaml"),
        "name: agent_written\nengine: duckdb\nsteps: []\n",
    )
    .expect("a manifest");
    let id = dir.join("arcform.yaml").to_string_lossy().into_owned();
    let mut layout = brightfield_shell::startup::default_layout();
    layout.remember(brightfield_workbench::Recent {
        id: id.clone(),
        name: "agent_written".to_string(),
        run: brightfield_workbench::RunState::NeverRun,
        grid_sort: Default::default(),
        opened_at: 1_000,
    });
    scratch();
    let mut win = Window {
        app: MeridianApp::headless_with_layout(Boot::empty(), layout, Mode::Light),
        ctx: egui::Context::default(),
        time: 0.0,
    };
    win.settle();
    let row = win
        .app
        .front_door_rows()
        .iter()
        .find(|r| r.id == id)
        .cloned()
        .expect("the door lists the row");

    win.run(vec![egui::Event::PointerMoved(row.rect.center())]);
    win.run(vec![press(egui::Key::F2, egui::Modifiers::NONE)]);
    win.settle();

    assert_eq!(win.app.door_rename_row(), None, "F2 opened no field");
}

#[test]
fn a_door_rename_field_does_not_outlive_the_door() {
    let mut win = Window::opened("door_leaves");
    let old = win.dir().expect("a Protocol");
    win.keep_filter();
    win.run(vec![press(egui::Key::S, command())]);
    win.settle();
    win.run(vec![press(
        egui::Key::H,
        command() | egui::Modifiers::SHIFT,
    )]);
    win.settle();
    let row = win
        .app
        .front_door_rows()
        .iter()
        .find(|r| Path::new(&r.id).starts_with(&old))
        .cloned()
        .expect("a row");
    win.run(vec![egui::Event::PointerMoved(row.rect.center())]);
    win.run(vec![press(egui::Key::F2, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.door_rename_row().is_some());

    // The door goes away with the field open, and comes back.
    win.open(OpenRequest::Path(old.clone()));
    assert!(!win.app.front_door_is_live(), "{}", win.said());
    win.run(vec![press(
        egui::Key::H,
        command() | egui::Modifiers::SHIFT,
    )]);
    win.settle();
    assert!(win.app.front_door_is_live());
    assert_eq!(
        win.app.door_rename_row(),
        None,
        "the row is not stuck mid-rename"
    );
}

#[test]
fn the_location_field_reads_a_relative_path_from_where_the_protocol_is_and_offers_choose() {
    let mut win = Window::opened("relative_location");
    let old = win.dir().expect("a Protocol");
    win.run(vec![press(egui::Key::F2, egui::Modifiers::NONE)]);
    win.settle();
    let field = win
        .app
        .title_place_rects()
        .expect("F2 opened the fields")
        .location
        .expect("the Location field fits a wide window");
    win.click(field.center());
    win.settle();
    assert_eq!(win.app.place_field(), Some(PlaceField::Location));
    assert!(
        win.app.title_place_rects().and_then(|p| p.choose).is_some(),
        "Choose… is beside the open field"
    );
    std::fs::create_dir_all(scratch().join("elsewhere").join("relative")).expect("a folder");

    win.type_over("../elsewhere/relative");

    let new = scratch()
        .join("elsewhere")
        .join("relative")
        .join("relative_location");
    assert!(new.join("arcform.yaml").is_file(), "{}", win.said());
    assert!(!old.exists());
}

#[test]
fn a_rename_says_what_did_not_follow_it() {
    let mut win = Window::opened("not_followed");
    let dir = win.dir().expect("a Protocol");
    // A package that cannot be read, so the repair after the rename fails.
    let package = dir.join("packages/not_followed/datapackage.json");
    std::fs::write(&package, "{ not json").expect("the package is spoiled");

    win.app
        .rename_protocol(&win.ctx.clone(), "not_followed_renamed");
    win.settle();

    let new = scratch().join("protocols").join("not_followed_renamed");
    assert!(
        new.join("arcform.yaml").is_file(),
        "the rename is done: {}",
        win.said()
    );
    assert!(!dir.exists());
    let said = win
        .app
        .notifications()
        .iter()
        .find(|n| n.id == meridian_egui::NotificationId::new(NOT_FOLLOWED_BANNER))
        .expect("a banner says what did not follow");
    assert_eq!(said.title, "Renamed, but not everything followed it");
    assert!(
        said.body
            .as_deref()
            .is_some_and(|b| b.starts_with(rename::SOURCES_NOT_FOLLOWED)),
        "{:?}",
        said.body
    );
}

#[test]
fn a_door_row_rename_says_what_did_not_follow_it() {
    let mut saved = Window::opened("door_not_followed");
    let old = saved.dir().expect("a Protocol");
    saved.keep_filter();
    saved.run(vec![press(egui::Key::S, command())]);
    saved.settle();
    let layout = saved.app.layout().clone();
    drop(saved);
    std::fs::write(
        old.join("packages/door_not_followed/datapackage.json"),
        "{ not json",
    )
    .expect("the package is spoiled");

    let mut win = Window {
        app: MeridianApp::headless_with_layout(Boot::empty(), layout, Mode::Light),
        ctx: egui::Context::default(),
        time: 0.0,
    };
    win.settle();
    let row = win
        .app
        .front_door_rows()
        .iter()
        .find(|r| Path::new(&r.id).starts_with(&old))
        .cloned()
        .expect("the door has a row for the Protocol");
    win.run(vec![egui::Event::PointerMoved(row.rect.center())]);
    win.run(vec![press(egui::Key::F2, egui::Modifiers::NONE)]);
    win.settle();
    assert_eq!(win.app.door_rename_row(), Some(row.id.as_str()));
    win.type_over("door_not_followed_renamed");

    let new = scratch()
        .join("protocols")
        .join("door_not_followed_renamed");
    assert!(
        new.join("arcform.yaml").is_file(),
        "the rename is done: {}",
        win.said()
    );
    let said = win
        .app
        .notifications()
        .iter()
        .find(|n| n.id == meridian_egui::NotificationId::new(NOT_FOLLOWED_BANNER))
        .expect("a banner says what did not follow");
    assert_eq!(said.title, "Renamed, but not everything followed it");
    assert!(
        said.body
            .as_deref()
            .is_some_and(|b| b.starts_with(rename::SOURCES_NOT_FOLLOWED)),
        "{:?}",
        said.body
    );
}
