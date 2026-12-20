//! A model the system refuses is reported as refused access, in the window and by the headless
//! capture's exit status, in both editions; a model that is absent is not.
//!
//! The window tier opens the Protocol into a headless window and reads its banners. The shipped
//! tier runs the real `brightfield-shot` binary and reads its exit status, which is the only
//! tier that catches the exit being dropped.
//!
//! Unix only: a refused read is staged with `chmod`. Skipped as root, where `chmod 000` refuses
//! nobody.
#![cfg(unix)]

use crate::support::operations;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::edition::{self, Edition};
use brightfield_shell::protocol::load_protocol_offline;
use brightfield_shell::refusal::{refusal_in_engine_text, RefusedDuring};
use brightfield_shell::run::Runner;
use brightfield_shell::window::{Boot, MeridianApp, REFUSED_TITLE};
use brightfield_workbench::RunState;

/// Three steps, one of them a `sql:` model: the smallest Protocol a model read can degrade.
const MANIFEST: &str = r"
name: acc
steps:
  - name: fetch
    op: http_fetch@1
    with:
      url: https://example.com/a.csv
      out: build/a.csv
  - name: tier
    sql: models/entity_tiering_rules.sql
    depends_on: [build/a.csv]
  - name: export
    op: parquet_export@1
    with:
      input: tiered
      dest: build/tiered.parquet
";

const MODEL: &str = "CREATE TABLE staged AS SELECT * FROM read_csv('build/a.csv');\n\
                     CREATE TABLE tiered AS SELECT * FROM staged;\n";

/// Puts a folder's mode back when the scope ends, including on a panic, so a `000` folder is
/// never left behind for the next run's cleanup to trip on.
struct RestoreMode(PathBuf);

impl Drop for RestoreMode {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

/// A Protocol folder named `name`, its model written, and `models/` at mode `000` when
/// `refused`; with `absent`, the model is never written.
fn protocol(name: &str, refused: bool, absent: bool) -> (PathBuf, Option<RestoreMode>) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("refused_access_{name}"));
    let _ = fs::set_permissions(dir.join("models"), fs::Permissions::from_mode(0o755));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("models")).expect("create the Protocol folder");
    fs::write(dir.join("arcform.yaml"), MANIFEST).expect("write the manifest");
    if !absent {
        fs::write(dir.join("models/entity_tiering_rules.sql"), MODEL).expect("write the model");
    }
    let guard = refused.then(|| {
        let models = dir.join("models");
        fs::set_permissions(&models, fs::Permissions::from_mode(0o000)).expect("chmod 000");
        RestoreMode(models)
    });
    (dir, guard)
}

/// True when this process reads a `000` folder anyway, running as root.
fn refusal_is_impossible(dir: &Path) -> bool {
    fs::read_dir(dir.join("models")).is_ok()
}

/// Points the process's config folder at a scratch folder of this file's, before any window or
/// grant store is made, so a managed-edition run reads and writes its own grant store rather
/// than the developer's.
fn scratch_config() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        let config = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("refused_access_config_{}", std::process::id()));
        let _ = fs::remove_dir_all(&config);
        fs::create_dir_all(&config).expect("a scratch config folder");
        std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &config);
    });
}

fn window_over(dir: &Path) -> MeridianApp {
    scratch_config();
    let spec = dir.join("arcform.yaml");
    let inputs = load_protocol_offline(spec.to_str().expect("utf-8 path")).expect("loads");
    MeridianApp::headless(Boot::protocol(inputs, Flow::Vertical, None), Mode::Light)
}

fn shot(dir: &Path, name: &str) -> (Option<i32>, String) {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("refused_shot_{name}.png"));
    let _ = fs::remove_file(&out);
    let result = Command::new(env!("CARGO_BIN_EXE_brightfield-shot"))
        .arg("--spec")
        .arg(dir.join("arcform.yaml"))
        .arg("--out")
        .arg(&out)
        .env("BRIGHTFIELD_PROTOCOL_OFFLINE", "1")
        .output()
        .expect("the brightfield-shot binary runs");
    assert!(
        fs::metadata(&out).is_ok_and(|m| m.len() > 0),
        "the PNG is written whatever the exit"
    );
    let _ = fs::remove_file(&out);
    (
        result.status.code(),
        String::from_utf8_lossy(&result.stderr).to_string(),
    )
}

#[test]
fn a_refused_model_raises_the_banner_naming_its_path() {
    let (dir, guard) = protocol("window", true, false);
    if refusal_is_impossible(&dir) {
        eprintln!("SKIPPED: this process reads a 000 folder (running as root)");
        return;
    }
    let app = window_over(&dir);
    drop(guard);

    let banners: Vec<_> = app
        .notifications()
        .iter()
        .filter(|n| n.title == REFUSED_TITLE)
        .collect();
    assert_eq!(banners.len(), 1, "one refused-access banner");
    let body = banners[0].body.clone().unwrap_or_default();
    let models = dir.join("models");
    assert!(
        body.contains(&format!("{}/", models.display())),
        "the banner names the refused path under models/: {body}"
    );
    assert_eq!(app.refused().len(), 1);
    assert_ne!(
        app.shown_run_state(),
        RunState::Fresh,
        "the Protocol is not shown as complete while the banner stands"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_absent_model_raises_no_refused_banner() {
    let (dir, _) = protocol("window_absent", false, true);
    let app = window_over(&dir);
    assert!(
        app.notifications().iter().all(|n| n.title != REFUSED_TITLE),
        "an absent model is the author's to fix, not a refusal"
    );
    assert!(app.refused().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_headless_path_exits_3_on_a_refused_model() {
    let (dir, guard) = protocol("shot_refused", true, false);
    if refusal_is_impossible(&dir) {
        eprintln!("SKIPPED: this process reads a 000 folder (running as root)");
        return;
    }
    let (code, err) = shot(&dir, "refused");
    drop(guard);
    assert_eq!(
        code,
        Some(3),
        "a refused model read exits 3. stderr:\n{err}"
    );
    assert!(
        err.contains("degraded step tier: unreadable: "),
        "the stderr detector line is unchanged: {err}"
    );
    assert_eq!(
        err.matches("refused access: ").count(),
        1,
        "and the refused path is named once: {err}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_absent_model_still_exits_0() {
    let (dir, _) = protocol("shot_absent", false, true);
    let (code, err) = shot(&dir, "absent");
    assert_eq!(
        code,
        Some(0),
        "an absent model is still a render. stderr:\n{err}"
    );
    assert!(err.contains("degraded step tier: absent: "), "{err}");
    assert!(!err.contains("refused access"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn engine_text_with_operation_not_permitted_names_the_path() {
    assert_eq!(
        refusal_in_engine_text("IO Error: Cannot open file \"/a/b.csv\": Operation not permitted"),
        Some(PathBuf::from("/a/b.csv"))
    );
}

/// A run whose child says it was refused raises the same banner, worded as a run that could not
/// finish. Driven down the panel-tiles route, a Protocol with agent panels, with a runner that
/// prints DuckDB's refusal and exits 1 in place of arc.
#[test]
fn a_run_refused_a_path_raises_the_banner_saying_the_run_could_not_finish() {
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("refused_access_run");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("a scratch folder");
    let dir = tmp.join("co2-per-capita");
    let copied = Command::new("cp")
        .arg("-R")
        .arg(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/agent-protocols/co2-per-capita"),
        )
        .arg(&dir)
        .status()
        .expect("cp runs");
    assert!(copied.success(), "the fixture copies");
    let runner = tmp.join("refused-runner.sh");
    fs::write(
        &runner,
        "#!/bin/sh\necho 'IO Error: Cannot open file \"/refused/owid.csv\": Operation not permitted' >&2\nexit 1\n",
    )
    .expect("write the runner");
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).expect("chmod the runner");

    let boot = Boot::open(
        dir.join("arcform.yaml").to_str().expect("utf-8 path"),
        Flow::Vertical,
        None,
    )
    .expect("the Protocol opens");
    let mut app = MeridianApp::headless(boot, Mode::Light).running_with(Some(Runner::at(&runner)));
    let ctx = egui::Context::default();
    let frame = |app: &mut MeridianApp| {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };
    frame(&mut app);
    assert!(app.run_protocol(&ctx), "the run started");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while app.refused().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the refused run never raised the banner"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        frame(&mut app);
    }
    assert_eq!(app.refused()[0].path, PathBuf::from("/refused/owid.csv"));
    assert_eq!(app.refused()[0].during, RefusedDuring::Run);
    let body = app
        .notifications()
        .iter()
        .find(|n| n.title == REFUSED_TITLE)
        .and_then(|n| n.body.clone())
        .expect("the refused-access banner stands");
    assert!(
        body.contains("/refused/owid.csv") && body.contains("the run could not finish"),
        "{body}"
    );

    // The next run no longer meets the refusal: the banner comes down.
    let plain = tmp.join("plain-runner.sh");
    fs::write(
        &plain,
        "#!/bin/sh\necho 'Binder Error: no such column' >&2\nexit 1\n",
    )
    .expect("write the second runner");
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o755)).expect("chmod the runner");
    let mut app = app.running_with(Some(Runner::at(&plain)));
    frame(&mut app);
    assert!(app.run_protocol(&ctx), "the second run started");
    let landed = |app: &MeridianApp| {
        app.notifications().iter().any(|n| {
            n.body
                .as_deref()
                .is_some_and(|b| b.contains("no such column"))
        })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !landed(&app) {
        assert!(
            std::time::Instant::now() < deadline,
            "the second run never landed"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        frame(&mut app);
    }
    assert!(app.refused().is_empty(), "{:?}", app.refused());
    assert!(
        app.notifications().iter().all(|n| n.title != REFUSED_TITLE),
        "the refused-access banner came down"
    );
    let _ = fs::remove_dir_all(&tmp);
}

/// A refused run's path stays in the banner when the Protocol is laid out again without a run,
/// as keeping a step does: only the next run takes it down. Driven on
/// a data file's Protocol, whose run lands on its graph, with a runner that prints DuckDB's
/// refusal and exits 1 in place of arc.
#[test]
fn a_refused_runs_banner_stands_after_a_step_is_kept() {
    let mut win = operations::OpWindow::on_copy_of("california_housing_sample.csv");
    let tmp = tempfile::Builder::new()
        .prefix("bf-refused-keep-")
        .tempdir()
        .expect("a scratch folder");
    let runner = tmp.path().join("refused-runner.sh");
    fs::write(
        &runner,
        "#!/bin/sh\necho 'IO Error: Cannot open file \"/refused/housing.csv\": Operation not permitted' >&2\nexit 1\n",
    )
    .expect("write the runner");
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).expect("chmod the runner");
    win.app.set_runner(Some(Runner::at(&runner)));
    win.settle();
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "the run started");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.refused().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the refused run never raised the banner"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.settle();
    }
    win.app.set_runner(Some(operations::runner()));

    let table = win.table();
    let request = brightfield_shell::operation::StepRequest {
        long_name: "limit-rows".to_string(),
        on: Some(table.clone()),
        reads: Vec::new(),
        args: vec![("count".to_string(), "10".to_string())],
    };
    assert!(
        win.app.keep_draft(
            &ctx,
            "first_10".to_string(),
            request,
            format!("SELECT * FROM {table} LIMIT 10"),
        ),
        "the step was kept"
    );
    win.settle();

    assert_eq!(win.app.refused().len(), 1, "{:?}", win.app.refused());
    assert_eq!(
        win.app.refused()[0].path,
        PathBuf::from("/refused/housing.csv")
    );
    assert_eq!(win.app.refused()[0].during, RefusedDuring::Run);
    let body = win
        .app
        .notifications()
        .iter()
        .find(|n| n.title == REFUSED_TITLE)
        .and_then(|n| n.body.clone())
        .expect("the refused-access banner still stands");
    assert!(body.contains("/refused/housing.csv"), "{body}");
}

/// A Protocol an agent drew panels for is captured as its panels, not its graph, and still reads
/// its models: a refused one exits 3 there too.
#[test]
fn a_panels_capture_exits_3_on_a_refused_model() {
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("refused_access_panels");
    let _ = fs::set_permissions(
        tmp.join("co2-per-capita/models"),
        fs::Permissions::from_mode(0o755),
    );
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("a scratch folder");
    let dir = tmp.join("co2-per-capita");
    let copied = Command::new("cp")
        .arg("-R")
        .arg(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/agent-protocols/co2-per-capita"),
        )
        .arg(&dir)
        .status()
        .expect("cp runs");
    assert!(copied.success(), "the fixture copies");
    let models = dir.join("models");
    fs::set_permissions(&models, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    let guard = RestoreMode(models);
    if refusal_is_impossible(&dir) {
        eprintln!("SKIPPED: this process reads a 000 folder (running as root)");
        return;
    }
    let (code, err) = shot(&dir, "panels");
    drop(guard);
    assert_eq!(code, Some(3), "stderr:\n{err}");
    assert!(err.contains("refused access: "), "{err}");
    let _ = fs::remove_dir_all(&tmp);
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

/// The managed edition asks for a refused folder as the Protocol opens, once however many frames
/// follow, and the full edition does not ask, since its grant is System Settings'. The stand-in
/// panel cancels, so the Protocol is not opened again.
#[test]
fn an_open_asks_once_for_the_refused_folder_in_the_managed_edition() {
    let (dir, guard) = protocol("ask", true, false);
    if refusal_is_impossible(&dir) {
        eprintln!("SKIPPED: this process reads a 000 folder (running as root)");
        return;
    }
    let asked: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let record = Arc::clone(&asked);
    let mut app =
        window_over(&dir).asking_grants_with(Box::new(move |folder: &Path, _why: &str| {
            record
                .lock()
                .expect("the record")
                .push(folder.to_path_buf());
            None
        }));
    let ctx = egui::Context::default();
    for _ in 0..3 {
        frame(&mut app, &ctx);
    }
    drop(guard);

    let asked = asked.lock().expect("the record").clone();
    if edition::current() == Edition::Managed {
        assert_eq!(
            asked,
            vec![dir.join("models")],
            "the refused folder, asked once"
        );
    } else {
        assert!(asked.is_empty(), "the full edition asks nothing: {asked:?}");
    }
    assert_eq!(app.refused().len(), 1, "the banner still names the refusal");
    let _ = fs::remove_dir_all(&dir);
}

/// A folder the managed edition already holds a grant for, refused by its permissions, is not
/// asked for: granting it again cannot lift the refusal. The banner says to change its
/// permissions instead of to grant it.
#[test]
fn a_refused_folder_a_grant_already_covers_is_not_asked_for() {
    let (dir, guard) = protocol("covered", true, false);
    if refusal_is_impossible(&dir) {
        eprintln!("SKIPPED: this process reads a 000 folder (running as root)");
        return;
    }
    scratch_config();
    if edition::current() == Edition::Managed {
        brightfield_shell::grants::store()
            .grant(&dir)
            .expect("the Protocol's folder is granted");
    }
    let asked: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let record = Arc::clone(&asked);
    let mut app =
        window_over(&dir).asking_grants_with(Box::new(move |folder: &Path, _why: &str| {
            record
                .lock()
                .expect("the record")
                .push(folder.to_path_buf());
            None
        }));
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    drop(guard);

    assert!(
        asked.lock().expect("the record").is_empty(),
        "a covered folder is not asked for"
    );
    let body = app
        .notifications()
        .iter()
        .find(|n| n.title == REFUSED_TITLE)
        .and_then(|n| n.body.clone())
        .unwrap_or_default();
    assert_eq!(REFUSED_TITLE, "Brightfield cannot access a file");
    if edition::current() == Edition::Managed {
        assert!(body.contains("Check the file's permissions"), "{body}");
        assert!(body.contains("Brightfield has folder access to"), "{body}");
        assert!(!body.contains("Allow access"), "{body}");
        assert!(!body.contains("Grant access"), "{body}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// The launch's restore reports a refused folder rather than asking for it, when its open lands
/// from a worker as well as when it opens on the window's thread: the ask is decided as the
/// document is adopted, which for a worker's open is a later frame than the restore's own call,
/// so the landing puts the restore's rule back around itself.
///
/// The Protocol's folder is granted and trusted, so the restore opens it, and its `models` is a
/// link to a folder elsewhere that the system refuses and no grant reaches, so the Protocol's
/// adoption has a folder to ask for. The landing is held for a frame between the restore and
/// its landing. An open the analyst asks for afterwards does ask for that folder, which shows
/// the staging reaches the ask the restore must hold back.
#[test]
fn a_launch_restore_landing_from_a_worker_reports_a_refused_folder_without_asking() {
    scratch_config();
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("refused_access_launch_worker");
    let elsewhere = root.join("elsewhere");
    let _ = fs::set_permissions(elsewhere.join("models"), fs::Permissions::from_mode(0o755));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(elsewhere.join("models")).expect("the folder the models sit in");
    fs::write(elsewhere.join("models/entity_tiering_rules.sql"), MODEL).expect("the model");
    let dir = root.join("restored");
    fs::create_dir_all(&dir).expect("the Protocol folder");
    fs::write(dir.join("arcform.yaml"), MANIFEST).expect("the manifest");
    std::os::unix::fs::symlink(elsewhere.join("models"), dir.join("models"))
        .expect("models links elsewhere");
    let dir = fs::canonicalize(&dir).expect("the Protocol folder resolves");
    let refused = fs::canonicalize(elsewhere.join("models")).expect("the linked folder resolves");
    fs::set_permissions(&refused, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    let guard = RestoreMode(refused.clone());
    if refusal_is_impossible(&dir) {
        eprintln!("SKIPPED: this process reads a 000 folder (running as root)");
        return;
    }
    brightfield_shell::trust::Store::current()
        .trust(&dir)
        .expect("the Protocol is trusted");
    if edition::current() == Edition::Managed {
        brightfield_shell::grants::store()
            .grant(&dir)
            .expect("the Protocol's folder is granted");
        assert!(
            !brightfield_shell::grants::store()
                .needs(std::slice::from_ref(&refused))
                .is_empty(),
            "the linked folder is outside the Protocol's grant"
        );
    }

    let (mut layout, _) = brightfield_shell::startup::boot_layout(Some(&root.join("layout.json")));
    layout.reopen_protocol_at(&dir);
    let asked: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let record = Arc::clone(&asked);
    let mut app = MeridianApp::headless_with_layout(Boot::empty(), layout, Mode::Light)
        .restoring_at_launch(None)
        .opening_protocols_on_a_worker()
        .asking_grants_with(Box::new(move |folder: &Path, _why: &str| {
            record
                .lock()
                .expect("the record")
                .push(folder.to_path_buf());
            None
        }));
    app.hold_worker_opens(true);
    let ctx = egui::Context::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    frame(&mut app, &ctx);
    while !app.worker_open_read() {
        assert!(
            std::time::Instant::now() < deadline,
            "the restore's open read on its worker"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        frame(&mut app, &ctx);
    }
    // A frame between the restore's call and the landing, as a slow read gives.
    frame(&mut app, &ctx);
    app.hold_worker_opens(false);
    for _ in 0..3 {
        frame(&mut app, &ctx);
    }

    assert!(
        !app.front_door_is_live(),
        "the restore opened the Protocol: {:?}",
        app.notifications()
            .iter()
            .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
    );
    assert!(
        asked.lock().expect("the record").is_empty(),
        "the restore asks for nothing: {:?}",
        asked.lock().expect("the record")
    );
    assert_eq!(app.refused().len(), 1, "the banner names the refusal");

    // The same Protocol opened by the analyst asks for the folder in the managed edition.
    // It opens on the window's thread, so it has landed when the call returns.
    app.open_protocol_path(&ctx, &dir.join("arcform.yaml").to_string_lossy());
    for _ in 0..3 {
        frame(&mut app, &ctx);
    }
    drop(guard);

    let asked = asked.lock().expect("the record").clone();
    if edition::current() == Edition::Managed {
        assert_eq!(
            asked,
            vec![dir.join("models")],
            "an open the analyst asks for asks for the folder"
        );
    } else {
        assert!(asked.is_empty(), "the full edition asks nothing: {asked:?}");
    }
    let _ = fs::remove_dir_all(&root);
}
