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

#[test]
fn saving_a_new_step_without_rerunning_keeps_the_possible_copies_banner_up() {
    let tmp = TempDir::new("save-step-keeps-banner");
    let csv = tmp.path().join("sales.csv");
    std::fs::write(&csv, "item,amount\napple,10\npear,20\n").expect("write csv");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open csv");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
        .running_with(Some(runner()));
    let ctx = egui::Context::default();
    let _ = draw_text(&mut app, &ctx);

    let copy = tmp.path().join("arcform (conflicted copy).yaml");
    std::fs::write(&copy, "name: stale\nsteps: []\n").expect("write copy");

    assert!(app.run_protocol(&ctx), "initial run starts");
    wait_for_run(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_some(),
        "initial run must raise the possible-copies banner"
    );

    // Record a new SQL step and save without re-running so the manifest's step
    // set no longer matches the prior run record (`run()` becomes `None`).
    app.keep_typed_step_for_test(brightfield_shell::typed_sql::TypedStep {
        name: "big_sales".to_owned(),
        statement: "SELECT item, amount FROM sales WHERE amount > 10".to_owned(),
        reads: vec!["sales".to_owned()],
        rows: None,
        operation: None,
        check: None,
        patch: None,
        operator: None,
        command: None,
        join_config: None,
        destination: None,
        extensions: Vec::new(),
    });
    app.save_protocol(&ctx)
        .expect("save returns result")
        .expect("save succeeds");
    let _ = draw_text(&mut app, &ctx);

    assert!(
        app.protocol_model().run().is_none(),
        "saving a new step invalidates the adopted step-matching run"
    );
    let banner = possible_copies_banner(&app)
        .expect("saving a new step without re-running must not dismiss the possible-copies banner");
    assert!(
        banner
            .body
            .as_deref()
            .is_some_and(|b| b.contains("arcform (conflicted copy).yaml")),
        "banner must still name the copy: {:?}",
        banner.body
    );

    // Reopening the Protocol folder before re-running still shows the warning.
    let reopened = Boot::open(
        &tmp.path().join("arcform.yaml").to_string_lossy(),
        Flow::Vertical,
        None,
    )
    .expect("reopen saved Protocol");
    let reopened_app = MeridianApp::headless_with_layout(reopened, default_layout(), Mode::Light);
    assert!(
        possible_copies_banner(&reopened_app).is_some(),
        "reopening a Protocol with a step-mismatched run record still shows possible copies"
    );
}

#[test]
fn dismissing_the_banner_persists_across_in_place_reload_and_reraises_on_a_newer_run() {
    let tmp = TempDir::new("dismiss-and-reraise");
    let csv = tmp.path().join("sales.csv");
    std::fs::write(&csv, "item,amount\napple,10\npear,20\n").expect("write csv");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open csv");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
        .running_with(Some(runner()));
    let ctx = egui::Context::default();
    let _ = draw_text(&mut app, &ctx);

    let copy = tmp.path().join("arcform (conflicted copy).yaml");
    std::fs::write(&copy, "name: stale\nsteps: []\n").expect("write copy");

    assert!(app.run_protocol(&ctx), "first run starts");
    wait_for_run(&mut app, &ctx);
    assert!(possible_copies_banner(&app).is_some());

    // Dismiss the banner; saving/reloading over the same run keeps it dismissed.
    assert!(app.dismiss_notification(NotificationId::new(POSSIBLE_COPIES_BANNER)));
    assert!(possible_copies_banner(&app).is_none());

    app.keep_typed_step_for_test(brightfield_shell::typed_sql::TypedStep {
        name: "small_sales".to_owned(),
        statement: "SELECT item, amount FROM sales WHERE amount > 5".to_owned(),
        reads: vec!["sales".to_owned()],
        rows: None,
        operation: None,
        check: None,
        patch: None,
        operator: None,
        command: None,
        join_config: None,
        destination: None,
        extensions: Vec::new(),
    });
    app.save_protocol(&ctx)
        .expect("save returns result")
        .expect("save succeeds");
    let _ = draw_text(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_none(),
        "in-place reload over the same run id must not re-raise a dismissed banner"
    );

    // A newer run while the conflicted copy is still present raises it again.
    std::thread::sleep(Duration::from_millis(1100));
    assert!(app.run_protocol(&ctx), "second run starts");
    wait_for_run(&mut app, &ctx);
    let banner = possible_copies_banner(&app)
        .expect("a newer run that still finds the copy must raise the banner again");
    assert!(
        banner
            .body
            .as_deref()
            .is_some_and(|b| b.contains("arcform (conflicted copy).yaml")),
        "re-raised banner must name the copy: {:?}",
        banner.body
    );
}

#[test]
fn model_pane_shows_possible_copies_preserves_dismissal_across_grid_and_clears_after_run() {
    let tmp = TempDir::new("model-pane-copies");
    let root = tmp.path();
    for sub in ["config", "history", "db", "protocols", "sources"] {
        std::fs::create_dir_all(root.join(sub)).expect("scratch subdir");
    }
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

    std::fs::write(
        root.join("sources/customers.csv"),
        "customer_id,name\n1,Ada\n2,Grace\n",
    )
    .expect("customers csv");
    std::fs::write(
        root.join("sources/orders.csv"),
        "order_id,customer_id,total\n10,1,40\n11,2,75\n",
    )
    .expect("orders csv");

    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()));
    let ctx = egui::Context::default();
    let _ = draw_text(&mut app, &ctx);

    app.open_path_knowing(&ctx, &root.join("sources").to_string_lossy(), &[]);
    let pane = app
        .model_pane_mut()
        .expect("two-file folder opens into the model pane");
    pane.finish_discovery();
    let proto_dir = pane.protocol.dir.clone();
    let first_table = pane.model.datasets[0].name.clone();
    let _ = draw_text(&mut app, &ctx);

    // Place a conflicted copy beside arcform.yaml and run from the Model pane.
    let copy = proto_dir.join("arcform (conflicted copy).yaml");
    std::fs::write(&copy, "name: stale\nsteps: []\n").expect("write copy");
    std::thread::sleep(Duration::from_millis(1100));
    assert!(app.run_protocol(&ctx), "model pane run lands");
    let _ = draw_text(&mut app, &ctx);

    let banner = possible_copies_banner(&app)
        .expect("Model pane run beside a conflicted copy must raise the warning banner");
    assert!(
        banner
            .body
            .as_deref()
            .is_some_and(|b| b.contains("arcform (conflicted copy).yaml")),
        "Model pane banner must name the copy: {:?}",
        banner.body
    );

    // Switching Model -> Grid -> Model keeps an active banner up.
    let table_sel = brightfield_render::model_scene::Selection::Dataset(first_table.clone());
    assert!(
        app.open_model_in_grid(&ctx, &table_sel),
        "table opens in grid"
    );
    let _ = draw_text(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_some(),
        "active banner stays raised when opening a table in grid"
    );
    assert!(app.back_to_model(), "returns to model pane");
    let _ = draw_text(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_some(),
        "active banner stays raised when returning to the model pane"
    );

    // Dismissing on the Model pane stays dismissed across Model -> Grid -> Model.
    assert!(app.dismiss_notification(NotificationId::new(POSSIBLE_COPIES_BANNER)));
    assert!(possible_copies_banner(&app).is_none());

    assert!(
        app.open_model_in_grid(&ctx, &table_sel),
        "table opens in grid after dismiss"
    );
    let _ = draw_text(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_none(),
        "dismissed banner must not re-raise when opening a table in grid over the same run"
    );
    assert!(app.back_to_model(), "returns to model pane after dismiss");
    let _ = draw_text(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_none(),
        "dismissed banner must stay dismissed when returning to the model pane"
    );

    // Removing the copy and running again clears it; placing a new copy raises it again.
    std::fs::remove_file(&copy).expect("remove copy");
    std::thread::sleep(Duration::from_millis(1100));
    assert!(app.run_protocol(&ctx), "clean model pane run lands");
    let _ = draw_text(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_none(),
        "clean model pane run keeps banner absent"
    );

    let copy2 = proto_dir.join("arcform-SECOND.yaml");
    std::fs::write(&copy2, "name: stale2\nsteps: []\n").expect("write second copy");
    std::thread::sleep(Duration::from_millis(1100));
    assert!(app.run_protocol(&ctx), "third model pane run lands");
    let _ = draw_text(&mut app, &ctx);
    let banner =
        possible_copies_banner(&app).expect("new model pane run with a copy must raise the banner");
    assert!(
        banner
            .body
            .as_deref()
            .is_some_and(|b| b.contains("arcform-SECOND.yaml")),
        "banner must name the new copy: {:?}",
        banner.body
    );

    // Reopening the Protocol folder fresh into the Model pane also shows the banner.
    app.open_protocol_path(&ctx, &proto_dir.to_string_lossy());
    if let Some(pane) = app.model_pane_mut() {
        pane.finish_discovery();
    }
    let _ = draw_text(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_some(),
        "reopening a multi-table Protocol into the Model pane must show the banner from its newest run"
    );
}

#[test]
fn silver_run_behind_grid_updates_possible_copies_banner() {
    let tmp = TempDir::new("silver-run-behind-grid");
    let root = tmp.path();
    for sub in ["config", "history", "db", "protocols", "sources"] {
        std::fs::create_dir_all(root.join(sub)).expect("scratch subdir");
    }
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

    std::fs::write(
        root.join("sources/customers.csv"),
        "customer_id,name\n1,Ada\n2,Grace\n",
    )
    .expect("customers csv");
    std::fs::write(
        root.join("sources/orders.csv"),
        "order_id,customer_id,total\n10,1,40\n11,2,75\n",
    )
    .expect("orders csv");

    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()));
    let ctx = egui::Context::default();
    let _ = draw_text(&mut app, &ctx);

    app.open_path_knowing(&ctx, &root.join("sources").to_string_lossy(), &[]);
    let pane = app
        .model_pane_mut()
        .expect("two-file folder opens into the model pane");
    pane.finish_discovery();
    let proto_dir = pane.protocol.dir.clone();
    let first_table = pane.model.datasets[0].name.clone();
    let first_field = pane.model.datasets[0].fields[0].name.clone();
    let _ = draw_text(&mut app, &ctx);

    // Open a table into Grid so the Model pane waits behind it (`model_behind_grid() == true`).
    let table_sel = brightfield_render::model_scene::Selection::Dataset(first_table.clone());
    assert!(
        app.open_model_in_grid(&ctx, &table_sel),
        "table opens in grid"
    );
    let _ = draw_text(&mut app, &ctx);
    assert!(app.is_model_behind_grid());
    assert!(possible_copies_banner(&app).is_none());

    // Place a conflicted copy and trigger a silver run through `perform_model_action`
    // while the Model pane is waiting behind the Grid.
    let copy = proto_dir.join("arcform-BEHIND-GRID.yaml");
    std::fs::write(&copy, "name: stale\nsteps: []\n").expect("write copy");
    std::thread::sleep(Duration::from_millis(1100));
    app.perform_model_action(
        &ctx,
        brightfield_shell::model_inspector::ModelAction::Edit(brightfield_ossie::Edit::Retype {
            dataset: first_table.clone(),
            field: first_field.clone(),
            finetype: "representation.text.plain_text".to_string(),
        }),
    );
    let _ = draw_text(&mut app, &ctx);

    let banner = possible_copies_banner(&app).expect(
        "silver run triggered while Model pane is behind Grid must raise the banner immediately",
    );
    assert!(
        banner
            .body
            .as_deref()
            .is_some_and(|b| b.contains("arcform-BEHIND-GRID.yaml")),
        "banner must name the copy: {:?}",
        banner.body
    );

    // Returning to the Model pane preserves the updated banner.
    assert!(app.back_to_model(), "returns to model pane");
    let _ = draw_text(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_some(),
        "banner stays raised after back_to_model"
    );

    // Remove the copy and trigger another silver run while back behind Grid: banner clears.
    assert!(app.open_model_in_grid(&ctx, &table_sel));
    std::fs::remove_file(&copy).expect("remove copy");
    std::thread::sleep(Duration::from_millis(1100));
    app.perform_model_action(
        &ctx,
        brightfield_shell::model_inspector::ModelAction::Edit(brightfield_ossie::Edit::Retype {
            dataset: first_table,
            field: first_field,
            finetype: "representation.numeric.integer_number".to_string(),
        }),
    );
    let _ = draw_text(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_none(),
        "clean silver run behind Grid must dismiss the banner immediately"
    );
    assert!(app.back_to_model());
    let _ = draw_text(&mut app, &ctx);
    assert!(
        possible_copies_banner(&app).is_none(),
        "banner stays dismissed after back_to_model"
    );
}
