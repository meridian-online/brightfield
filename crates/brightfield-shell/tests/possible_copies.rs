//! Standing warning banner when a Protocol run record names possible
//! synced-drive copies beside `arcform.yaml` (`run.protocol.possible_copies`).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::load_contract_str;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp, POSSIBLE_COPIES_BANNER};
use meridian_egui::{NotificationId, Severity};

use crate::support::harness::{click_at, collect_text, runner, screen};

const PATIENCE: Duration = Duration::from_secs(180);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-possible-copies-{name}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tempdir creates");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn draw_frame(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(egui::Pos2, String)> {
    let raw = egui::RawInput {
        screen_rect: Some(screen()),
        events,
        ..Default::default()
    };
    let output = ctx.run_ui(raw, |ui| app.draw(ui));
    let mut text = Vec::new();
    for clipped in &output.shapes {
        collect_text(&clipped.shape, &mut text);
    }
    text
}

fn draw_text(app: &mut MeridianApp, ctx: &egui::Context) -> Vec<String> {
    draw_frame(app, ctx, Vec::new())
        .into_iter()
        .map(|(_, s)| s)
        .collect()
}

fn possible_copies_banner(app: &MeridianApp) -> Option<&meridian_egui::Notification> {
    app.notifications()
        .iter()
        .find(|n| n.id == NotificationId::new(POSSIBLE_COPIES_BANNER))
}

fn contract_json(run_id: &str, copies: &[&str]) -> String {
    let entries: Vec<String> = copies
        .iter()
        .map(|file| {
            format!(
                r#"{{ "file": "{file}", "warning": "`{file}` sits beside arcform.yaml and arc did not read it" }}"#
            )
        })
        .collect();
    format!(
        r#"{{
  "contract_version": "b5/1",
  "run": {{
    "run_id": "{run_id}",
    "protocol": {{
      "name": "synced_sales",
      "possible_copies": [{}]
    }},
    "outcome": "success"
  }},
  "assets": [
    {{ "id": "table:sales", "kind": "table", "name": "sales", "produced_by": "load", "row_count": 3 }}
  ],
  "steps": [
    {{ "name": "load", "kind": "sql", "status": {{ "state": "success" }} }}
  ]
}}"#,
        entries.join(", ")
    )
}

fn boot_from_record(run_id: &str, copies: &[&str]) -> Boot {
    let json = contract_json(run_id, copies);
    let inputs = load_contract_str(json.as_bytes()).expect("contract record parses");
    Boot::protocol(inputs, Flow::Vertical, None)
}

fn wait_for_run(app: &mut MeridianApp, ctx: &egui::Context) {
    let start = Instant::now();
    while app.run_in_progress() {
        assert!(
            start.elapsed() < PATIENCE,
            "run did not finish within {PATIENCE:?}"
        );
        std::thread::sleep(Duration::from_millis(25));
        let _ = draw_text(app, ctx);
    }
    let _ = draw_text(app, ctx);
}

#[test]
fn a_record_with_possible_copies_raises_a_warning_banner_naming_each_copy() {
    // Single possible copy.
    let boot = boot_from_record("r1", &["arcform (conflicted copy).yaml"]);
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    let drawn = draw_text(&mut app, &ctx);

    let banner = possible_copies_banner(&app).expect("possible-copies banner raised");
    assert_eq!(banner.severity, Severity::Warning);
    assert!(
        banner.title.chars().count() <= 52,
        "banner title must fit one line: {:?}",
        banner.title
    );
    let body = banner.body.as_deref().expect("banner has body");
    assert!(
        body.contains("arcform (conflicted copy).yaml"),
        "body must name the copy: {body}"
    );
    assert!(
        drawn
            .iter()
            .any(|t| t.contains("arcform (conflicted copy).yaml")),
        "painted frame must draw the copy's filename: {drawn:?}"
    );

    // Multiple possible copies: every copy named in the record appears.
    let boot = boot_from_record(
        "r2",
        &["arcform (conflicted copy).yaml", "arcform-LAPTOP.yaml"],
    );
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    let drawn = draw_text(&mut app, &ctx);

    let banner = possible_copies_banner(&app).expect("possible-copies banner raised");
    assert_eq!(banner.severity, Severity::Warning);
    assert!(
        banner.title.contains('2'),
        "plural title should state the count: {:?}",
        banner.title
    );
    assert!(
        banner.title.chars().count() <= 52,
        "plural title must fit one line: {:?}",
        banner.title
    );
    let body = banner.body.as_deref().expect("banner has body");
    assert!(
        body.contains("arcform (conflicted copy).yaml") && body.contains("arcform-LAPTOP.yaml"),
        "body must name every copy: {body}"
    );
    assert!(
        drawn
            .iter()
            .any(|t| t.contains("arcform (conflicted copy).yaml")
                && t.contains("arcform-LAPTOP.yaml")),
        "painted frame must draw every copy's filename: {drawn:?}"
    );
}

#[test]
fn a_record_without_possible_copies_raises_no_banner_and_going_home_dismisses_it() {
    let clean = MeridianApp::headless_with_layout(
        boot_from_record("r0", &[]),
        default_layout(),
        Mode::Light,
    );
    assert!(
        possible_copies_banner(&clean).is_none(),
        "a clean run record must not raise the possible-copies banner"
    );

    let mut app = MeridianApp::headless_with_layout(
        boot_from_record("r1", &["arcform-backup.yaml"]),
        default_layout(),
        Mode::Light,
    );
    let ctx = egui::Context::default();
    let _ = draw_text(&mut app, &ctx);
    assert!(possible_copies_banner(&app).is_some());

    let mark = app.mark_rect().expect("title band draws the home mark");
    let _ = draw_frame(&mut app, &ctx, click_at(mark.center()));
    let _ = draw_text(&mut app, &ctx);
    assert!(app.front_door_is_live(), "clicking the mark opens Home");
    assert!(
        possible_copies_banner(&app).is_none(),
        "returning to the front door must dismiss the previous Protocol's possible-copies banner"
    );
}

#[test]
fn opening_a_protocol_folder_with_a_saved_record_shows_its_possible_copies() {
    let tmp = TempDir::new("saved-record-on-disk");
    std::fs::create_dir_all(tmp.path().join("models")).expect("models dir");
    std::fs::create_dir_all(tmp.path().join("build/.arcform/runs")).expect("runs dir");
    std::fs::write(
        tmp.path().join("arcform.yaml"),
        "name: synced_sales\nsteps:\n  - name: load\n    sql: models/load.sql\n",
    )
    .expect("manifest");
    std::fs::write(
        tmp.path().join("models/load.sql"),
        "CREATE OR REPLACE TABLE sales AS SELECT 1 AS id;\n",
    )
    .expect("sql");
    std::fs::write(
        tmp.path()
            .join("build/.arcform/runs/2026-12-27T00-00-00Z.json"),
        contract_json(
            "2026-12-27T00-00-00Z",
            &["arcform (conflicted copy).yaml", "arcform-LAPTOP.yaml"],
        ),
    )
    .expect("run record");

    let boot = Boot::open(
        &tmp.path().join("arcform.yaml").to_string_lossy(),
        Flow::Vertical,
        None,
    )
    .expect("open Protocol folder");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    let drawn = draw_text(&mut app, &ctx);

    let banner = possible_copies_banner(&app)
        .expect("opening a Protocol whose saved run record names copies must raise the banner");
    assert_eq!(banner.severity, Severity::Warning);
    let body = banner.body.as_deref().expect("banner has body");
    assert!(
        body.contains("arcform (conflicted copy).yaml") && body.contains("arcform-LAPTOP.yaml"),
        "body must name every copy from the saved record: {body}"
    );
    assert!(
        drawn
            .iter()
            .any(|t| t.contains("arcform (conflicted copy).yaml")
                && t.contains("arcform-LAPTOP.yaml")),
        "painted frame must draw every copy from the saved record: {drawn:?}"
    );
}

#[test]
fn running_a_protocol_beside_a_conflicted_copy_shows_it_and_rerunning_after_removal_clears_it() {
    let tmp = TempDir::new("live-run");
    let csv = tmp.path().join("sales.csv");
    std::fs::write(&csv, "item,amount\napple,10\npear,20\n").expect("write csv");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open csv");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
        .running_with(Some(runner()));
    let ctx = egui::Context::default();
    let _ = draw_text(&mut app, &ctx);

    // Place two conflicted-copy files beside arcform.yaml before running.
    let copy_a = tmp.path().join("arcform (conflicted copy).yaml");
    let copy_b = tmp.path().join("arcform-WORKSTATION.yaml");
    std::fs::write(&copy_a, "name: stale\nsteps: []\n").expect("write copy a");
    std::fs::write(&copy_b, "name: stale2\nsteps: []\n").expect("write copy b");

    assert!(app.run_protocol(&ctx), "first run starts");
    wait_for_run(&mut app, &ctx);

    let banner = possible_copies_banner(&app)
        .expect("running beside conflicted copies must raise the warning banner");
    assert_eq!(banner.severity, Severity::Warning);
    let body = banner.body.as_deref().expect("banner has body");
    assert!(
        body.contains("arcform (conflicted copy).yaml")
            && body.contains("arcform-WORKSTATION.yaml"),
        "body must name both files arc recorded: {body}"
    );

    // Removing the conflicted copies and running again clears the banner.
    std::fs::remove_file(&copy_a).expect("remove copy a");
    std::fs::remove_file(&copy_b).expect("remove copy b");
    // Ensure the next run id differs even inside the same second.
    std::thread::sleep(Duration::from_millis(1100));

    assert!(app.run_protocol(&ctx), "second run starts");
    wait_for_run(&mut app, &ctx);

    assert!(
        possible_copies_banner(&app).is_none(),
        "a clean run after removing the copies must dismiss the banner"
    );
}
