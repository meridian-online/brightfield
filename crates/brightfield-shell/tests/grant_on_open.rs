//! Every way a path arrives asks for its folder: in the managed edition an open whose folders are
//! not all granted asks for them, through the panel, before anything is read, and opens nothing
//! half-read meanwhile.
//!
//! The panel is replaced by a stand-in that records the folder it was opened on and answers as
//! the test says. Every test runs in either edition's build and checks the half that applies: in
//! the full edition nothing is asked and every open goes ahead as before.
//!
//! ```text
//! cargo nextest run -p brightfield-shell --features managed-edition --test managed grant_on_open::
//! cargo nextest run -p brightfield-shell --test managed grant_on_open::
//! ```
//!
//! `cargo nextest` gives each test a process of its own, which the test that sets `HOME` needs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use brightfield_shell::ask_grant::PanelAnswer;
use brightfield_shell::design::Mode;
use brightfield_shell::edition::{self, Edition};
use brightfield_shell::grants::{self, Grants};
use brightfield_shell::open_queue::{admit, OpenOutcome, OpenRequest};
use brightfield_shell::run::Runner;
use brightfield_shell::sources_browser::{granted_places, places, Browser, Pane, GRANT_A_FOLDER};
use brightfield_shell::window::{Boot, MeridianApp, NEEDS_GRANT_BANNER};

fn managed() -> bool {
    edition::current() == Edition::Managed
}

/// This file's scratch folder, with the config folder, the Protocols folder and arc's folders in
/// it, so the process's grant store is `config/grants.json` here and nothing is written under the
/// home directory. The Protocols folder is granted, as the first launch will have granted it.
fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-grant-on-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        let root = std::fs::canonicalize(&root).expect("the scratch folder resolves");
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
        grants::store()
            .grant(&root.join("protocols"))
            .expect("the Protocols folder is granted");
        root
    })
}

/// A new empty folder of this test's, under `input`.
fn folder(name: &str) -> PathBuf {
    let dir = scratch().join("input").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    dir
}

/// A Protocol folder `dir`, holding a manifest and, when `source` is given, a record of its
/// sources naming that CSV.
fn protocol_in(dir: &Path, source: Option<&Path>) {
    std::fs::create_dir_all(dir).expect("the Protocol folder");
    std::fs::write(dir.join("arcform.yaml"), "name: granted\n").expect("its manifest");
    if let Some(csv) = source {
        let record = serde_json::json!({
            "dir": dir.to_string_lossy(),
            "tables": [{ "name": "x", "file": csv.to_string_lossy(), "reader": "csv" }],
            "skipped": [],
        });
        std::fs::write(dir.join(".sources.json"), record.to_string()).expect("its sources");
    }
}

/// A copy of the committed California Housing sample, named `name`, in `dir`.
fn housing_in(dir: &Path, name: &str) -> PathBuf {
    let csv = dir.join(name);
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv"),
        &csv,
    )
    .expect("the housing sample copies");
    csv
}

/// The folders the panel's stand-in was opened on, and whether it chooses the folder it was
/// opened on or cancels.
#[derive(Clone, Default)]
struct Panel {
    asked: Arc<Mutex<Vec<PathBuf>>>,
    choose: Arc<Mutex<bool>>,
}

impl Panel {
    fn asked(&self) -> Vec<PathBuf> {
        self.asked.lock().expect("the record").clone()
    }

    fn choose(&self, choose: bool) {
        *self.choose.lock().expect("the answer") = choose;
    }

    fn asker(&self) -> Box<brightfield_shell::ask_grant::Asker> {
        let panel = self.clone();
        Box::new(move |folder: &Path, _why: &str| {
            panel
                .asked
                .lock()
                .expect("the record")
                .push(folder.to_path_buf());
            (*panel.choose.lock().expect("the answer")).then(|| folder.to_path_buf())
        })
    }
}

/// A headless window whose grant asks `panel` answers.
fn app(panel: &Panel) -> MeridianApp {
    scratch();
    MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
        .asking_grants_with(panel.asker())
}

fn frame(app: &mut MeridianApp, ctx: &egui::Context) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
}

/// What the window raised, so a failed open's own words reach the assertion.
fn said(app: &MeridianApp) -> String {
    app.notifications()
        .iter()
        .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("; ")
}

fn needs_grant_raised(app: &MeridianApp) -> bool {
    app.notifications()
        .iter()
        .any(|n| n.id == meridian_egui::NotificationId::new(NEEDS_GRANT_BANNER))
}

/// What [`admit`] answers in the managed edition, and `Opened` in the full one.
fn expected(managed_outcome: OpenOutcome) -> OpenOutcome {
    if managed() {
        managed_outcome
    } else {
        OpenOutcome::Opened
    }
}

#[test]
fn a_lone_manifest_asks_for_its_folder() {
    let dir = folder("lone-manifest").join("quakes");
    protocol_in(&dir, None);
    let manifest = dir.join("arcform.yaml");
    let store = Grants::in_memory();
    store
        .grant(&manifest)
        .expect("the manifest alone is granted");

    assert_eq!(
        admit(std::slice::from_ref(&manifest), &store),
        expected(OpenOutcome::NeedsGrant(vec![dir.clone()])),
        "a grant on arcform.yaml alone does not reach its models"
    );
    store.grant(&dir).expect("its folder is granted");
    assert_eq!(admit(&[manifest], &store), OpenOutcome::Opened);
}

#[test]
fn a_protocol_with_an_ungranted_source_folder_asks_for_it() {
    let root = folder("two-folders");
    let other = root.join("other");
    std::fs::create_dir_all(&other).expect("the other folder");
    let csv = housing_in(&other, "x.csv");
    let dir = root.join("protocol");
    protocol_in(&dir, Some(&csv));

    let store = Grants::in_memory();
    store.grant(&dir).expect("the Protocol's folder is granted");
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        expected(OpenOutcome::NeedsGrant(vec![other.clone()])),
    );
    store.grant(&other).expect("the source's folder is granted");
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        OpenOutcome::Opened
    );

    // In the window: the Protocol's folder is granted, its source's is not, and the analyst
    // cancels the panel. Nothing is drawn.
    grants::store()
        .grant(&dir)
        .expect("the Protocol's folder is granted");
    let panel = Panel::default();
    let mut app = app(&panel);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_protocol_path(&ctx, &dir.join("arcform.yaml").to_string_lossy());
    frame(&mut app, &ctx);
    if managed() {
        assert_eq!(
            panel.asked(),
            vec![other],
            "the panel opens on the ungranted folder"
        );
        assert!(app.front_door_is_live(), "nothing is drawn: {}", said(&app));
        assert!(
            needs_grant_raised(&app),
            "the banner says why: {}",
            said(&app)
        );
    } else {
        assert!(
            panel.asked().is_empty(),
            "the full edition asks for nothing"
        );
        assert!(!needs_grant_raised(&app));
    }
}

/// Whether the window says the Protocol `name` opened in place of `file`.
fn said_opened_in_place(app: &MeridianApp, file: &str, name: &str) -> bool {
    let words = format!("{file} sits in the folder of the Protocol {name}");
    app.notifications()
        .iter()
        .any(|n| n.body.as_deref().is_some_and(|b| b.contains(&words)))
}

/// A file inside a Protocol's folder opens that Protocol, and when the open waits on a grant for
/// a folder its source reads, the banner saying why waits with it: said once the grant lets the
/// Protocol open, and never said when the grant is turned down.
#[test]
fn a_file_inside_a_protocol_says_why_once_its_grant_lets_it_open() {
    for choose in [true, false] {
        let root = folder(if choose {
            "inside-granted"
        } else {
            "inside-refused"
        });
        let other = root.join("other");
        std::fs::create_dir_all(&other).expect("the other folder");
        let csv = housing_in(&other, "x.csv");
        let dir = root.join("held");
        protocol_in(&dir, Some(&csv));
        let inside = housing_in(&dir, "airports.csv");
        grants::store()
            .grant(&dir)
            .expect("the Protocol's folder is granted");

        let panel = Panel::default();
        panel.choose(choose);
        let mut app = app(&panel);
        let ctx = egui::Context::default();
        frame(&mut app, &ctx);
        app.open_queue().push(OpenRequest::Path(inside));
        for _ in 0..4 {
            frame(&mut app, &ctx);
        }
        if managed() {
            assert_eq!(
                panel.asked(),
                vec![other.clone()],
                "the source's folder is asked for"
            );
        }
        if choose || !managed() {
            assert_eq!(app.held_protocol_dir(), Some(dir.clone()), "{}", said(&app));
            assert!(
                said_opened_in_place(&app, "airports.csv", "held"),
                "the banner says why the Protocol opened: {}",
                said(&app)
            );
        } else {
            assert!(app.front_door_is_live(), "nothing opens: {}", said(&app));
            assert!(
                !said_opened_in_place(&app, "airports.csv", "held"),
                "a Protocol held for a refused grant is not said to have opened: {}",
                said(&app)
            );
            // Opened later by its own folder, it says nothing of the file handed over before.
            panel.choose(true);
            app.open_queue().push(OpenRequest::Path(dir.clone()));
            for _ in 0..4 {
                frame(&mut app, &ctx);
            }
            assert_eq!(app.held_protocol_dir(), Some(dir.clone()), "{}", said(&app));
            assert!(
                !said_opened_in_place(&app, "airports.csv", "held"),
                "the refused open's banner is forgotten: {}",
                said(&app)
            );
        }
    }
}

/// A step that runs the Protocol in a folder beside this one's: the open reads that Protocol's
/// steps, so its folder is asked for with the Protocol's own. A folder inside the Protocol's is
/// covered by the Protocol's grant, and one that is not there is not asked for.
#[test]
fn a_protocol_whose_step_runs_one_in_an_ungranted_folder_asks_for_it() {
    let root = folder("runs-a-protocol");
    let shared = root.join("shared");
    protocol_in(&shared, None);
    let dir = root.join("protocol");
    protocol_in(&dir, None);
    protocol_in(&dir.join("inside"), None);
    std::fs::write(
        dir.join("arcform.yaml"),
        "name: granted\nengine: duckdb\nsteps:\n  - name: run_shared\n    \
         op: run_protocol@1\n    with:\n      protocol: ../shared\n  - name: run_inside\n    \
         op: run_protocol@1\n    with:\n      protocol: ./inside\n  - name: run_gone\n    \
         op: run_protocol@1\n    with:\n      protocol: ../not-there\n",
    )
    .expect("its manifest");

    let store = Grants::in_memory();
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        expected(OpenOutcome::NeedsGrant(vec![dir.clone()])),
        "its own folder first, since nothing in it is read before that"
    );
    store.grant(&dir).expect("the Protocol's folder is granted");
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        expected(OpenOutcome::NeedsGrant(vec![shared.clone()])),
    );
    store
        .grant(&shared)
        .expect("the other Protocol's folder is granted");
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        OpenOutcome::Opened
    );
}

/// A Protocol reached through another: this one runs `../shared`, which runs `../other`. The
/// open reads each one's steps, so once `shared` is granted `other` is asked for, which is what
/// the banner over a refused folder tells the analyst to expect on opening the Protocol again.
/// `other` runs this Protocol back, and the walk ends there.
#[test]
fn a_protocol_run_through_another_asks_for_its_folder_too() {
    let root = folder("runs-through-another");
    let running = |name: &str, reference: &str| {
        format!(
            "name: {name}\nengine: duckdb\nsteps:\n  - name: run_next\n    \
             op: run_protocol@1\n    with:\n      protocol: {reference}\n"
        )
    };
    let dir = root.join("protocol");
    let shared = root.join("shared");
    let other = root.join("other");
    for (at, name, reference) in [
        (&dir, "first", "../shared"),
        (&shared, "shared", "../other"),
        (&other, "other", "../protocol"),
    ] {
        protocol_in(at, None);
        std::fs::write(at.join("arcform.yaml"), running(name, reference)).expect("its manifest");
    }

    let store = Grants::in_memory();
    store.grant(&dir).expect("the Protocol's folder is granted");
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        expected(OpenOutcome::NeedsGrant(vec![shared.clone()])),
        "the folder between is asked for first, since what it runs is not read before that"
    );
    store.grant(&shared).expect("the folder between is granted");
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        expected(OpenOutcome::NeedsGrant(vec![other.clone()])),
        "the folder reached through it is asked for on the next open"
    );
    store.grant(&other).expect("the last folder is granted");
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        OpenOutcome::Opened
    );
}

/// A hook is a step too: a Protocol whose `on_success` hook runs `../shared`, and which has no
/// `steps:` of its own, is asked for `shared` as one whose step runs it is.
#[test]
fn a_protocol_a_hook_runs_is_asked_for_too() {
    let root = folder("hook-runs-another");
    let dir = root.join("protocol");
    let shared = root.join("shared");
    protocol_in(&dir, None);
    protocol_in(&shared, None);
    std::fs::write(
        dir.join("arcform.yaml"),
        "name: first\nengine: duckdb\nhooks:\n  on_success:\n    name: run_shared\n    \
         op: run_protocol@1\n    with:\n      protocol: ../shared\n",
    )
    .expect("its manifest");

    let store = Grants::in_memory();
    store.grant(&dir).expect("the Protocol's folder is granted");
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        expected(OpenOutcome::NeedsGrant(vec![shared.clone()])),
    );
    store
        .grant(&shared)
        .expect("the folder the hook runs is granted");
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        OpenOutcome::Opened
    );
}

#[test]
fn a_source_whose_folder_is_gone_is_reported_missing_not_asked_for() {
    let root = folder("gone-source");
    let gone = root.join("deleted-worktree").join("drive-samples");
    std::fs::create_dir_all(&gone).expect("the source's folder");
    let csv = housing_in(&gone, "california_housing.csv");
    let dir = brightfield_shell::own_files::create_in(&root, &csv)
        .expect("a Protocol of the one source")
        .dir;
    // The source's folder is then deleted with the worktree it lived in: no grant can reach it.
    std::fs::remove_dir_all(root.join("deleted-worktree")).expect("the folder is deleted");

    let store = Grants::in_memory();
    store.grant(&dir).expect("the Protocol's folder is granted");
    assert_eq!(
        admit(std::slice::from_ref(&dir), &store),
        OpenOutcome::Opened,
        "a folder that does not exist is not asked for: the open goes ahead and says what is missing"
    );

    grants::store()
        .grant(&dir)
        .expect("the Protocol's folder is granted");
    let panel = Panel::default();
    let mut app = app(&panel);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_protocol_path(&ctx, &dir.join("arcform.yaml").to_string_lossy());
    frame(&mut app, &ctx);
    frame(&mut app, &ctx);

    assert!(panel.asked().is_empty(), "nothing is asked: {}", said(&app));
    assert!(!needs_grant_raised(&app), "no grant banner: {}", said(&app));
    let said = said(&app);
    assert!(
        said.contains(&csv.display().to_string()) && said.contains("missing"),
        "the window names the missing source file: {said}"
    );
    assert!(
        !said.contains("No files found"),
        "DuckDB's own words are not what the analyst reads: {said}"
    );
}

#[test]
fn a_lone_data_file_opens_with_its_own_grant() {
    let dir = folder("lone-file");
    let csv = housing_in(&dir, "granted_housing.csv");
    // What the Finder's double-click hands over: a grant on the file alone.
    grants::store().grant(&csv).expect("the file is granted");
    let before: Vec<_> = std::fs::read_dir(&dir)
        .expect("its folder")
        .flatten()
        .map(|e| e.path())
        .collect();

    let panel = Panel::default();
    let mut app = app(&panel);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(csv));
    frame(&mut app, &ctx);
    frame(&mut app, &ctx);

    assert!(panel.asked().is_empty(), "nothing is asked: {}", said(&app));
    let made = scratch().join("protocols").join("granted_housing");
    assert_eq!(
        app.own_protocol().map(|p| p.dir.clone()),
        Some(made.clone()),
        "its Protocol is made in the Protocols folder: {}",
        said(&app)
    );
    assert!(made.join("arcform.yaml").is_file());
    let after: Vec<_> = std::fs::read_dir(&dir)
        .expect("its folder")
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(after, before, "nothing is written beside the file");
}

#[test]
fn recents_without_a_grant_ask_rather_than_open_half_read() {
    // A Protocol made as the app makes one, from a file granted on its own, then moved in the
    // Finder out of the Protocols folder into a folder no grant covers.
    let data = folder("recent-data");
    let csv = housing_in(&data, "recent_housing.csv");
    grants::store().grant(&csv).expect("the file is granted");
    let panel = Panel::default();
    let ctx = egui::Context::default();
    let mut maker = app(&panel);
    frame(&mut maker, &ctx);
    maker.open_queue().push(OpenRequest::Path(csv));
    frame(&mut maker, &ctx);
    let made = scratch().join("protocols").join("recent_housing");
    assert_eq!(
        maker.own_protocol().map(|p| p.dir.clone()),
        Some(made.clone()),
        "{}",
        said(&maker)
    );
    drop(maker);
    let dir = folder("recent").join("recent_housing");
    std::fs::rename(&made, &dir).expect("the Protocol is moved");
    let manifest = dir.join("arcform.yaml").to_string_lossy().into_owned();

    let mut app = app(&panel);
    frame(&mut app, &ctx);
    // A Recents row opens by this route.
    app.open_protocol_path(&ctx, &manifest);
    frame(&mut app, &ctx);
    if !managed() {
        assert!(
            panel.asked().is_empty(),
            "the full edition asks for nothing"
        );
        assert!(!app.front_door_is_live(), "and opens it: {}", said(&app));
        return;
    }
    assert_eq!(
        panel.asked(),
        vec![dir.clone()],
        "the panel opens on its folder"
    );
    assert!(
        app.front_door_is_live(),
        "nothing is opened half-read: {}",
        said(&app)
    );
    assert!(
        needs_grant_raised(&app),
        "the banner says why: {}",
        said(&app)
    );

    // Asked again, the analyst grants it, and the Protocol opens once, with no second ask.
    panel.choose(true);
    app.open_protocol_path(&ctx, &manifest);
    frame(&mut app, &ctx);
    assert_eq!(panel.asked(), vec![dir.clone(), dir.clone()]);
    assert_eq!(
        grants::store().covering(&dir),
        Some(dir.clone()),
        "the grant is kept"
    );
    assert!(!app.front_door_is_live(), "it opens: {}", said(&app));
    assert!(
        !needs_grant_raised(&app),
        "and the banner goes: {}",
        said(&app)
    );
}

#[test]
fn the_location_field_accepts_only_a_granted_folder() {
    let input = folder("location");
    let csv = housing_in(&input, "moving_housing.csv");
    grants::store().grant(&csv).expect("the file is granted");
    let elsewhere = folder("location-elsewhere");

    let panel = Panel::default();
    let mut app = app(&panel);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(csv));
    frame(&mut app, &ctx);
    let made = scratch().join("protocols").join("moving_housing");
    assert_eq!(
        app.open_protocol_dir(),
        Some(made.clone()),
        "{}",
        said(&app)
    );

    // Typed into the Location field: a folder no grant covers.
    app.relocate_protocol(&ctx, &elsewhere);
    frame(&mut app, &ctx);
    if !managed() {
        assert!(
            panel.asked().is_empty(),
            "the full edition asks for nothing"
        );
        assert!(
            elsewhere.join("moving_housing").is_dir(),
            "and moves it: {}",
            said(&app)
        );
        return;
    }
    assert_eq!(
        panel.asked(),
        vec![elsewhere.clone()],
        "the panel opens on what was typed"
    );
    assert!(made.is_dir(), "cancelled, the Protocol stays where it was");
    assert!(!elsewhere.join("moving_housing").exists());

    panel.choose(true);
    app.relocate_protocol(&ctx, &elsewhere);
    frame(&mut app, &ctx);
    frame(&mut app, &ctx);
    assert!(
        elsewhere.join("moving_housing").is_dir(),
        "granted, the move goes ahead: {}",
        said(&app)
    );
}

#[test]
fn the_sources_browser_lists_granted_places_and_downloads() {
    let a = folder("place-a");
    let b = folder("place-b");
    let downloads = folder("Downloads");
    let listed = granted_places(&[a.clone(), b.clone(), a.clone()], &downloads);
    let labels: Vec<&str> = listed.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["place-a", "place-b", "Downloads", GRANT_A_FOLDER]);
    assert!(listed.last().is_some_and(|p| p.is_grant_entry()));

    grants::store().grant(&a).expect("a folder is granted");
    let offered = places();
    let has_grant_entry = offered.iter().any(|p| p.is_grant_entry());
    let has_a = offered.iter().any(|p| p.path == a);
    if managed() {
        assert!(
            has_grant_entry && has_a,
            "the granted folder and Allow access to a folder… are offered"
        );
        assert!(
            !offered.iter().any(|p| p.label == "Home"),
            "the home folder, not granted, is not a place"
        );
    } else {
        assert!(!has_grant_entry, "the full edition offers its usual places");
        assert!(offered.iter().any(|p| p.label == "Home"));
    }
}

/// In the App Sandbox `HOME` is the app's container: the Downloads folder read without a grant and
/// the folder the browser's "Allow access to a folder…" panel opens on are the analyst's own.
#[test]
fn the_home_folder_is_the_analysts_own_from_inside_the_apps_container() {
    struct PutBack(Option<std::ffi::OsString>);
    impl Drop for PutBack {
        fn drop(&mut self) {
            match &self.0 {
                Some(home) => std::env::set_var("HOME", home),
                None => std::env::remove_var("HOME"),
            }
        }
    }
    if !managed() {
        return;
    }
    let own = folder("own-home");
    std::fs::create_dir_all(own.join("Downloads")).expect("a Downloads folder");
    let parent = folder("own-home-protocols");
    let panel = Panel::default();
    let mut app = app(&panel);
    let _put_back = PutBack(std::env::var_os("HOME"));
    std::env::set_var(
        "HOME",
        own.join("Library/Containers/online.example.app/Data"),
    );

    let store = Grants::in_memory();
    assert_eq!(
        store.needs(&[own.join("Downloads/a.csv"), own.join("Work/b.csv")]),
        [own.join("Work")],
        "Downloads is read without a grant, and another folder is not"
    );

    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.make_new_protocol_in(&ctx, &parent);
    frame(&mut app, &ctx);
    for _ in 0..3 {
        if browser(&app).focus == Pane::Places {
            break;
        }
        press(&mut app, &ctx, egui::Key::Tab);
    }
    assert_eq!(browser(&app).focus, Pane::Places, "Tab reaches the places");
    for _ in 0..browser(&app).places.len() {
        press(&mut app, &ctx, egui::Key::ArrowDown);
    }
    let at = browser(&app);
    assert!(at.places[at.place].is_grant_entry(), "the last place");
    press(&mut app, &ctx, egui::Key::Enter);
    frame(&mut app, &ctx);
    assert_eq!(panel.asked(), [own], "the panel opens on the home folder");
}

fn browser(app: &MeridianApp) -> &Browser {
    &app.sources_browser()
        .unwrap_or_else(|| panic!("the browser is not open: {}", said(app)))
        .browser
}

fn press(app: &mut MeridianApp, ctx: &egui::Context, key: egui::Key) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        events: vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    frame(app, ctx);
}

#[test]
fn a_database_that_needs_its_folder_asks_for_it() {
    let dir = folder("database");
    let db = dir.join("shop.duckdb");
    std::fs::write(&db, b"").expect("a database file");
    let refused = format!(
        "IO Error: Cannot open file \"{}.wal\": Operation not permitted",
        db.display()
    );
    let asked = brightfield_shell::ask_grant::database_needs_folder(&db, &refused);
    assert_eq!(asked, managed().then(|| dir.clone()));
    assert_eq!(
        brightfield_shell::ask_grant::database_needs_folder(&db, "Catalog Error: no such table"),
        None,
        "a failure of another kind asks for nothing"
    );
}

#[test]
fn a_protocol_and_its_source_in_two_ungranted_folders_are_asked_for_in_turn() {
    // A Protocol made as the app makes one, then moved in the Finder into a folder no grant
    // covers, with the record of its sources pointed at a copy of its source in a second folder
    // no grant covers.
    let data = folder("two-asks-data");
    let csv = housing_in(&data, "two_asks_housing.csv");
    grants::store().grant(&csv).expect("the file is granted");
    let panel = Panel::default();
    let ctx = egui::Context::default();
    let mut maker = app(&panel);
    frame(&mut maker, &ctx);
    maker.open_queue().push(OpenRequest::Path(csv.clone()));
    frame(&mut maker, &ctx);
    let made = scratch().join("protocols").join("two_asks_housing");
    assert_eq!(
        maker.own_protocol().map(|p| p.dir.clone()),
        Some(made.clone()),
        "{}",
        said(&maker)
    );
    drop(maker);
    let dir = folder("two-asks").join("two_asks_housing");
    std::fs::rename(&made, &dir).expect("the Protocol is moved");
    let sources = folder("two-asks-sources");
    let copy = housing_in(&sources, "two_asks_housing.csv");
    let record = dir.join(".sources.json");
    let text = std::fs::read_to_string(&record).expect("its record of sources");
    std::fs::write(
        &record,
        text.replace(&*csv.to_string_lossy(), &copy.to_string_lossy()),
    )
    .expect("the record names the copy");

    panel.choose(true);
    let mut app = app(&panel);
    frame(&mut app, &ctx);
    app.open_protocol_path(&ctx, &dir.join("arcform.yaml").to_string_lossy());
    frame(&mut app, &ctx);
    frame(&mut app, &ctx);
    if !managed() {
        assert!(
            panel.asked().is_empty(),
            "the full edition asks for nothing"
        );
        return;
    }
    assert_eq!(
        panel.asked(),
        vec![dir, sources],
        "the Protocol's folder, then the source's folder found once the first was granted"
    );
    assert!(
        !app.front_door_is_live(),
        "one gesture opens it: {}",
        said(&app)
    );
    assert!(
        !needs_grant_raised(&app),
        "and the banner goes: {}",
        said(&app)
    );
}

#[test]
fn two_opens_waiting_on_grants_are_asked_for_and_opened_in_order() {
    let first = folder("in-order-first");
    let second = folder("in-order-second");
    let a = housing_in(&first, "first_housing.csv");
    let b = housing_in(&second, "second_housing.csv");

    let panel = Panel::default();
    panel.choose(true);
    let mut app = app(&panel);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    // Two Finder opens delivered before one frame, neither file granted.
    app.open_queue().push(OpenRequest::Path(a));
    app.open_queue().push(OpenRequest::Path(b));
    for _ in 0..4 {
        frame(&mut app, &ctx);
    }
    let protocols = scratch().join("protocols");
    if managed() {
        assert_eq!(panel.asked(), vec![first, second], "each folder, in order");
    } else {
        assert!(
            panel.asked().is_empty(),
            "the full edition asks for nothing"
        );
    }
    assert!(
        protocols
            .join("first_housing")
            .join("arcform.yaml")
            .is_file(),
        "the first opens: {}",
        said(&app)
    );
    assert_eq!(
        app.own_protocol().map(|p| p.dir.clone()),
        Some(protocols.join("second_housing")),
        "then the second: {}",
        said(&app)
    );
}

#[test]
fn a_source_beside_another_protocols_manifest_is_added_with_its_own_grant() {
    // The Protocol open in the window, made from a file granted on its own.
    let own = folder("beside-own");
    let csv = housing_in(&own, "beside_housing.csv");
    grants::store().grant(&csv).expect("the file is granted");
    // A data file sitting in another Protocol's folder, dropped and so granted on its own.
    let other = folder("beside-other").join("other");
    protocol_in(&other, None);
    let added = housing_in(&other, "added.csv");
    grants::store()
        .grant(&added)
        .expect("the dropped file is granted");

    let panel = Panel::default();
    let mut app = app(&panel);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(csv));
    frame(&mut app, &ctx);
    assert!(app.own_protocol().is_some(), "{}", said(&app));

    app.open_queue().push(OpenRequest::AddSource(added));
    frame(&mut app, &ctx);
    frame(&mut app, &ctx);
    assert!(
        panel.asked().is_empty(),
        "its own grant is enough: {}",
        said(&app)
    );
    assert!(!needs_grant_raised(&app), "{}", said(&app));
    let dir = scratch().join("protocols").join("beside_housing");
    assert_eq!(
        brightfield_shell::own_files::source_files(&dir).map(|f| f.len()),
        Some(2),
        "it is added: {}",
        said(&app)
    );
}

#[test]
fn a_recents_open_while_another_ask_stands_waits_behind_it() {
    let first = folder("behind-first").join("quakes");
    let second = folder("behind-second").join("storms");
    protocol_in(&first, None);
    protocol_in(&second, None);

    let panel = Panel::default();
    panel.choose(true);
    let mut app = app(&panel);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    // Two Recents rows chosen before a frame: the first raises an ask, and the second arrives
    // while it stands.
    app.open_protocol_path(&ctx, &first.join("arcform.yaml").to_string_lossy());
    app.open_protocol_path(&ctx, &second.join("arcform.yaml").to_string_lossy());
    if managed() {
        assert!(
            said(&app).contains(&*first.to_string_lossy())
                && !said(&app).contains(&*second.to_string_lossy()),
            "the banner names the folder the panel will ask for: {}",
            said(&app)
        );
    }
    for _ in 0..4 {
        frame(&mut app, &ctx);
    }
    if !managed() {
        assert!(
            panel.asked().is_empty(),
            "the full edition asks for nothing"
        );
        return;
    }
    assert_eq!(
        panel.asked(),
        vec![first, second],
        "the second is asked for in its turn, not lost"
    );
}

/// A stand-in for the Mac's panel, which answers frames after it was raised: the folder each was
/// raised on, and where each one's answer lands.
#[derive(Clone, Default)]
struct LatePanel {
    raised: Arc<Mutex<Vec<(PathBuf, PanelAnswer)>>>,
}

impl LatePanel {
    fn raiser(&self) -> Box<brightfield_shell::ask_grant::PanelAsker> {
        let panel = self.clone();
        Box::new(move |folder: &Path, _why: &str| {
            let answer = PanelAnswer::default();
            panel
                .raised
                .lock()
                .expect("the record")
                .push((folder.to_path_buf(), answer.clone()));
            answer
        })
    }

    fn raised(&self) -> Vec<PathBuf> {
        let raised = self.raised.lock().expect("the record");
        raised.iter().map(|(folder, _)| folder.clone()).collect()
    }

    /// Answer the panel raised last by choosing the folder it was raised on.
    fn choose_last(&self) {
        let raised = self.raised.lock().expect("the record");
        let (folder, answer) = raised.last().expect("a panel was raised");
        answer.give(Some(folder.clone()));
    }
}

/// A frame whose input drops `paths` on the window.
fn drop_frame(app: &mut MeridianApp, ctx: &egui::Context, paths: &[PathBuf]) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        dropped_files: paths
            .iter()
            .map(|p| egui::DroppedFile {
                path: Some(p.clone()),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
}

/// A file dropped from a folder holding a Protocol's manifest opens that Protocol, which needs its
/// folder granted. The panel asking for it answers frames later, as the Mac's does now that it
/// runs no modal loop inside the frame of the drop, and the ask stands until it does: nothing
/// opens meanwhile, and an open made meanwhile waits behind it and is asked for in turn.
#[test]
fn a_drop_waits_for_the_grant_panel_to_answer_on_a_later_frame() {
    let dir = folder("late-panel");
    protocol_in(&dir, None);
    let csv = housing_in(&dir, "late_housing.csv");
    let second = folder("late-panel-second");
    let b = housing_in(&second, "late_second_housing.csv");

    scratch();
    let panel = LatePanel::default();
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
        .asking_grants_by_panel_with(panel.raiser());
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    drop_frame(&mut app, &ctx, std::slice::from_ref(&csv));
    app.open_queue().push(OpenRequest::Path(b));
    for _ in 0..3 {
        frame(&mut app, &ctx);
    }
    if !managed() {
        assert!(
            panel.raised().is_empty(),
            "the full edition asks for nothing"
        );
        return;
    }
    assert_eq!(
        panel.raised(),
        vec![dir.clone()],
        "one panel, for the Protocol's folder, standing over three frames"
    );
    assert!(
        app.front_door_is_live(),
        "nothing opens while it is up: {}",
        said(&app)
    );
    assert!(needs_grant_raised(&app), "the banner names the folder");

    panel.choose_last();
    for _ in 0..3 {
        frame(&mut app, &ctx);
    }
    assert_eq!(
        panel.raised(),
        vec![dir, second],
        "once it is answered, the open that waited behind it asks for its own folder"
    );
    panel.choose_last();
    for _ in 0..3 {
        frame(&mut app, &ctx);
    }
    assert_eq!(
        app.own_protocol().map(|p| p.dir.clone()),
        Some(scratch().join("protocols").join("late_second_housing")),
        "and opens: {}",
        said(&app)
    );
}

/// Opening a folder with two or more data files asks for access to that folder
/// itself in the managed edition (never its parent), then opens the Add sources
/// sheet directly on the folder's own files in both editions.
#[test]
fn a_multi_file_folder_opens_the_add_sources_list_after_grant() {
    let dir = folder("multi-folder");
    std::fs::write(dir.join("alpha.csv"), "id,val\n1,10\n2,20\n").expect("alpha csv");
    std::fs::write(dir.join("beta.csv"), "id,name\n1,a\n2,b\n").expect("beta csv");
    std::fs::write(dir.join("meta.json"), "{\"v\":1}\n").expect("meta json");

    let panel = Panel::default();
    panel.choose(true);
    let mut app = app(&panel);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(dir.clone()));
    for _ in 0..4 {
        frame(&mut app, &ctx);
    }
    if managed() {
        assert_eq!(
            panel.asked(),
            vec![dir.clone()],
            "access is asked for the folder itself, not its parent"
        );
    }
    assert_eq!(
        app.open_overlay(),
        Some("sources-browser"),
        "Add sources list opens in both editions: {}",
        said(&app)
    );
    assert_eq!(browser(&app).dir(), dir.as_path());
    assert_eq!(
        browser(&app).marks.len(),
        2,
        "alpha.csv and beta.csv start ticked; meta.json starts unticked"
    );
    assert!(!browser(&app).marks.contains(&dir.join("meta.json")));

    // Confirm with Enter: creates the Protocol and lands on the Model diagram.
    press(&mut app, &ctx, egui::Key::Enter);
    for _ in 0..3 {
        frame(&mut app, &ctx);
    }
    assert_eq!(app.open_overlay(), None, "{}", said(&app));
    let pane = app.model_pane().expect("two ticked files open the model");
    assert_eq!(pane.protocol.sources.tables.len(), 2);
}
