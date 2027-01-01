//! **The Versions panel lists the Protocol's own versions** and steps back to
//! one, by key and by click. Each version carries its own recorded step SQL and
//! `model.ossie.yaml`, versions without recorded SQL are refused, concurrent
//! writers block a step back, and a failed preview run rolls the folder back
//! with no success toast.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::support::{hand_written, scenes};
use brightfield_engine::join_profile::JoinKind;
use brightfield_engine::RowsView;
use brightfield_ossie::{KeyCleaning, KeyNormalise};
use brightfield_protocol::protocol_history::{step_names, MODEL_FILENAME, NO_RECORDED_SQL_REASON};
use brightfield_protocol::HistoryStore;
use brightfield_shell::join_sync::{
    drop_model_join_plan, materialise_model_join, remove_materialised_join_steps,
    rewrite_committed_join, JoinCommitConfig,
};
use brightfield_shell::operation;
use brightfield_shell::versions::{Listing, Row};
use brightfield_shell::window::Boot;

/// A Protocol of one source with a step saved into it, listing the versions arc
/// records.
fn with_a_step() -> (scenes::Window, String) {
    let mut win = scenes::data_file();
    // arc's own store, which the scenes point into their scratch folder.
    win.app.set_history(Some(HistoryStore::Arcform));
    let table = win.table.clone().expect("the scene's table");
    win.key(egui::Key::Space);
    win.type_text(&format!(
        "select house_age, count(*) as n from {table} group by house_age"
    ));
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.chord(egui::Modifiers::COMMAND, egui::Key::Enter);
    let step = win
        .app
        .chart_doc()
        .typed_steps()
        .last()
        .expect("a statement is kept")
        .name
        .clone();
    win.press("cmd-s");
    assert!(steps(&win).contains(&step), "not saved: {}", win.said());
    (win, step)
}

fn folder(win: &scenes::Window) -> PathBuf {
    win.app.held_protocol_dir().expect("a Protocol's folder")
}

fn steps(win: &scenes::Window) -> Vec<String> {
    let text = std::fs::read_to_string(folder(win).join("arcform.yaml")).expect("the manifest");
    step_names(&text).expect("the manifest reads")
}

fn listed(win: &scenes::Window) -> Vec<Row> {
    match win.app.chart_doc().versions().listing() {
        Listing::Listed { rows, .. } => rows.clone(),
        other => panic!("no versions are listed: {other:?}; {}", win.said()),
    }
}

fn cursor_on(win: &mut scenes::Window, at: usize) {
    let current = win.app.chart_doc().versions().cursor_row().map(|(i, _)| i);
    if current.is_some() {
        win.press("escape");
    }
    for _ in 0..=at {
        win.press("j");
    }
    let on = win.app.chart_doc().versions().cursor_row().map(|(i, _)| i);
    assert_eq!(on, Some(at));
}

/// Move the cursor onto the newest version that does not hold `step`.
fn cursor_before(win: &mut scenes::Window, step: &str) {
    let store = HistoryStore::Arcform;
    let file = folder(win).join("arcform.yaml");
    let at = listed(win)
        .iter()
        .position(|row| {
            let text = store.read_version(&file, &row.id).expect("its text");
            !text.contains(step)
        })
        .expect("a version from before the step");
    cursor_on(win, at);
}

fn cursor_on_id(win: &mut scenes::Window, id: &str) {
    let at = listed(win)
        .iter()
        .position(|row| row.id == id)
        .unwrap_or_else(|| panic!("version {id} not listed: {:?}", listed(win)));
    cursor_on(win, at);
}

fn sql_file_for(dir: &Path, step: &str) -> PathBuf {
    let found: Vec<PathBuf> = std::fs::read_dir(dir.join("models"))
        .expect("the models folder")
        .map(|f| f.unwrap().path())
        .filter(|p| p.to_string_lossy().contains(step))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "expected one SQL file for {step}: {found:?}"
    );
    found[0].clone()
}

fn wait_until(
    win: &mut scenes::Window,
    label: &str,
    mut pred: impl FnMut(&scenes::Window) -> bool,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !pred(win) {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {label}; said: {}",
            win.said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.settle();
    }
}

fn drew_text(win: &scenes::Window, needle: &str) -> bool {
    win.drawn.iter().any(|(_, text)| text.contains(needle))
}

#[test]
fn the_protocols_versions_are_listed_and_enter_steps_back_and_forward() {
    let (mut win, step) = with_a_step();
    let sql = sql_file_for(&folder(&win), &step);

    win.choose("open-protocol-versions");
    assert_eq!(win.applied, ["open-protocol-versions"]);
    win.settle();
    assert!(win.app.chart_doc().versions().lists_protocol());
    let rows = listed(&win);
    assert_eq!(rows[0].changed, format!("{step} added"), "{rows:?}");

    cursor_before(&mut win, &step);
    win.press("enter");
    win.settle();
    assert!(!steps(&win).contains(&step), "{}", win.said());
    assert!(!sql.exists(), "the step's SQL was left behind");
    assert!(
        !win.app.has_unsaved_work(),
        "a step back leaves nothing to save"
    );

    // The version replaced is listed, so the same gesture brings the step back.
    let rows = listed(&win);
    let file = folder(&win).join("arcform.yaml");
    let at = rows
        .iter()
        .position(|row| {
            HistoryStore::Arcform
                .read_version(&file, &row.id)
                .is_ok_and(|text| text.contains(&step))
        })
        .expect("the version with the step");
    cursor_on(&mut win, at);
    win.press("enter");
    win.settle();
    assert!(steps(&win).contains(&step), "{}", win.said());
    assert!(sql.is_file(), "the step came back without its SQL");
}

#[test]
fn the_switch_and_step_back_are_clicks_too() {
    let (mut win, step) = with_a_step();
    win.choose("open-chart-versions");
    win.settle();
    // With no chart version recorded the panel is empty and offers the switch
    // as its button; the key and the command are the same verb.
    match win.app.chart_doc().versions().switch_drawn() {
        Some(at) => win.click(at.center()),
        None => {
            let label = brightfield_shell::versions::SHOW_PROTOCOLS_VERSIONS;
            let at = win
                .drawn
                .iter()
                .find(|(_, text)| text == label)
                .map(|(rect, _)| rect.center())
                .expect("the empty panel offers the Protocol's versions");
            win.click(at);
        }
    }
    win.settle();
    assert!(win.app.chart_doc().versions().lists_protocol());
    cursor_before(&mut win, &step);
    // The panel scrolls the cursor's row into view over several frames, and the
    // control is drawn once the row stands whole. The Save's confirmation toast
    // stands over the foot of the window until it expires. Both are over after
    // this.
    win.wait(10.0);
    let button = win
        .app
        .chart_doc()
        .versions()
        .step_back_drawn()
        .expect("the Step back control");
    win.click(button.center());
    win.settle();
    assert!(!steps(&win).contains(&step), "{}", win.said());
}

#[test]
fn step_back_and_forward_across_more_than_fifty_rewrites_gives_same_sql() {
    let (mut win, step_a) = with_a_step();
    let dir = folder(&win);
    let table = win.table.clone().expect("the scene's table");
    let runner = scenes::runner();
    let sql_a = sql_file_for(&dir, &step_a);
    let initial_a = std::fs::read_to_string(&sql_a).expect("initial SQL of step_a");

    // Capture the version id with `step_a` alone.
    win.choose("open-protocol-versions");
    win.settle();
    let v_with_a = listed(&win)[0].id.clone();

    // Add a second step through Brightfield's operation path, then rewrite
    // `step_a` 55 times (> HISTORY_MAX_ENTRIES = 50).
    let step_b = "second_summary";
    operation::record_sql(
        &runner,
        &dir,
        &format!("SELECT count(*) AS total FROM {table}"),
        step_b,
    )
    .expect("record second step");
    for n in 1..=55 {
        let rewritten = format!(
            "CREATE OR REPLACE TABLE \"{step_a}\" AS SELECT house_age, count(*) + {n} AS n FROM \
             {table} GROUP BY house_age"
        );
        operation::rewrite_sql(&runner, &dir, &step_a, &rewritten).expect("rewrite step_a");
    }
    let final_a = std::fs::read_to_string(&sql_a).expect("rewritten SQL of step_a");
    assert_ne!(final_a, initial_a);

    win.app.chart_doc_mut().versions_mut().invalidate();
    win.settle();
    let v_with_both = listed(&win)[0].id.clone();

    // Step back by key, then forward by click, twice over: identical SQL each time.
    for round in 0..2 {
        cursor_on_id(&mut win, &v_with_a);
        win.press("enter");
        win.settle();
        assert_eq!(
            std::fs::read_to_string(&sql_a).expect("restored initial SQL"),
            initial_a,
            "round {round} step back"
        );
        assert!(!steps(&win).contains(&step_b.to_owned()));

        cursor_on_id(&mut win, &v_with_both);
        win.wait(10.0);
        let button = win
            .app
            .chart_doc()
            .versions()
            .step_back_drawn()
            .expect("the Step back control");
        win.click(button.center());
        win.settle();
        assert_eq!(
            std::fs::read_to_string(&sql_a).expect("restored rewritten SQL"),
            final_a,
            "round {round} step forward; said: {}",
            win.said()
        );
        assert!(steps(&win).contains(&step_b.to_owned()));
    }
}

#[test]
fn external_arc_version_without_recorded_sql_is_refused_and_says_why() {
    let (mut win, step) = with_a_step();
    let dir = folder(&win);
    let table = win.table.clone().expect("the scene's table");
    let runner = scenes::runner();

    // Record a version using `arc` directly outside Brightfield's recording
    // path so it has NO recorded step SQL bundle.
    let out = brightfield_shell::run::arc_with_args(
        &runner,
        &dir,
        &[
            "sql",
            "record",
            "--name",
            "external_step",
            "--",
            &format!("SELECT count(*) AS c FROM {table}"),
        ],
    );
    assert!(out.succeeded, "{}", out.stderr);
    let external_id = HistoryStore::Arcform
        .open()
        .unwrap()
        .entries(&dir)
        .unwrap()
        .last()
        .unwrap()
        .id
        .clone();
    assert!(!HistoryStore::Arcform.has_protocol_state(&dir, &external_id));

    // Add another step inside Brightfield so `external_id` is an earlier row.
    operation::record_sql(
        &runner,
        &dir,
        &format!("SELECT max(house_age) AS m FROM {table}"),
        "later_step",
    )
    .expect("later step");
    let manifest_before = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();

    win.choose("open-protocol-versions");
    win.settle();
    cursor_on_id(&mut win, &external_id);
    win.wait(10.0);
    let toasts_before = win.app.toasts().len();
    win.press("enter");
    win.settle();

    assert_eq!(
        std::fs::read_to_string(dir.join("arcform.yaml")).unwrap(),
        manifest_before,
        "external version without SQL record must leave folder untouched"
    );
    assert!(steps(&win).contains(&step));
    assert!(steps(&win).contains(&"later_step".to_owned()));
    assert!(
        win.app.toasts().len() > toasts_before && drew_text(&win, NO_RECORDED_SQL_REASON),
        "expected refusal toast explaining missing recorded SQL; drawn: {:?}",
        win.drawn
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn failed_preview_run_rolls_back_folder_and_shows_no_success_toast() {
    let (mut win, step) = with_a_step();
    let dir = folder(&win);
    let runner = scenes::runner();

    // Record a version whose SQL step is syntactically valid for `arc sql
    // record` but fails DuckDB's preview run (references a non-existent column).
    operation::record_sql(
        &runner,
        &dir,
        "SELECT nonexistent_col_xyz FROM nonexistent_table_xyz",
        "broken_step",
    )
    .expect("arc records SQL without running it");
    let broken_id = HistoryStore::Arcform
        .open()
        .unwrap()
        .entries(&dir)
        .unwrap()
        .last()
        .unwrap()
        .id
        .clone();
    assert!(HistoryStore::Arcform.has_protocol_state(&dir, &broken_id));

    // Remove the broken step so the current Protocol is healthy again.
    operation::remove_step(&runner, &dir, "broken_step").expect("remove broken step");
    let healthy_manifest = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();

    win.choose("open-protocol-versions");
    win.settle();
    win.wait(10.0); // expire prior Save toast
    let toasts_before = win.app.toasts().len();
    cursor_on_id(&mut win, &broken_id);
    win.press("enter");
    win.settle();

    // The folder was put back to the healthy manifest, broken_step's SQL file
    // was cleaned back up, an error banner explains why, and NO success toast
    // was pushed.
    assert_eq!(
        std::fs::read_to_string(dir.join("arcform.yaml")).unwrap(),
        healthy_manifest,
        "folder should be put back after failed preview run"
    );
    assert!(steps(&win).contains(&step));
    assert!(!steps(&win).contains(&"broken_step".to_owned()));
    assert!(
        !dir.join("models").join("broken_step.sql").exists(),
        "rolled-back step's SQL file should not be left behind"
    );
    assert!(
        win.said().contains("Could not step the Protocol back")
            && win.said().contains("put back as it was"),
        "expected rollback error banner, got: {}",
        win.said()
    );
    assert_eq!(
        win.app.toasts().len(),
        toasts_before,
        "must not show a success toast when reopen fails"
    );
    assert!(
        !drew_text(&win, "Stepped back to"),
        "must not draw a step-back success toast on failure"
    );
}

#[cfg(unix)]
#[test]
fn step_back_is_refused_while_worker_open_is_writing() {
    use std::os::unix::fs::PermissionsExt;

    let (mut win, step) = with_a_step();
    let dir = folder(&win);
    let manifest_before = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();

    // Gate the worker open's `arc` invocation so the worker thread remains
    // actively writing in the Protocols folder (`open_writing() == true`) under
    // the non-modal "Opening" banner (`overlay == None`), letting `Enter` reach
    // `try_step_protocol_back`.
    let gate = tempfile::tempdir().unwrap();
    let started = gate.path().join("started");
    let release = gate.path().join("release");
    let script = gate.path().join("slow-arc");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ntouch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.05; done\nexit 1\n",
            started.display(),
            release.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let other_csv = dir.parent().unwrap().join("other.csv");
    std::fs::write(&other_csv, "k,v\n1,a\n2,b\n").unwrap();
    win.choose("open-protocol-versions");
    win.settle();
    win.wait(10.0);
    cursor_before(&mut win, &step);

    win.app
        .set_runner(Some(brightfield_shell::run::Runner::at(&script)));
    win.app.set_opening_protocols_on_a_worker(true);
    win.app
        .open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(other_csv));
    wait_until(&mut win, "worker open starts writing", |w| {
        started.is_file() && w.app.open_writing()
    });
    assert_eq!(win.app.open_overlay(), None, "no modal overlay blocks keys");

    let toasts_before = win.app.toasts().len();
    win.press("enter");
    win.settle();
    assert_eq!(
        std::fs::read_to_string(dir.join("arcform.yaml")).unwrap(),
        manifest_before,
        "stepped back while worker open was writing"
    );
    assert!(
        win.app.toasts().len() > toasts_before
            && drew_text(&win, "still being opened or made in the Protocols folder"),
        "expected open-writing refusal toast; drawn: {:?}",
        win.drawn
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
    );

    std::fs::write(&release, "go").unwrap();
    wait_until(&mut win, "the worker open finishes", |w| {
        !w.app.open_writing()
    });
}

#[cfg(unix)]
#[test]
fn step_back_is_refused_while_a_run_is_writing() {
    use std::os::unix::fs::PermissionsExt;

    let (mut win, step) = with_a_step();
    let dir = folder(&win);
    let manifest_before = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();

    // Install a gated stub runner that blocks until the test touches `release`.
    let gate = tempfile::tempdir().unwrap();
    let started = gate.path().join("started");
    let release = gate.path().join("release");
    let script = gate.path().join("slow-arc");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ntouch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.05; done\nexit 1\n",
            started.display(),
            release.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    win.choose("open-protocol-versions");
    win.settle();
    win.wait(10.0);
    cursor_before(&mut win, &step);

    win.app
        .set_runner(Some(brightfield_shell::run::Runner::at(&script)));
    win.choose("run-protocol");
    wait_until(&mut win, "stub runner starts", |w| {
        started.is_file() && w.app.run_outstanding()
    });
    assert_eq!(win.app.open_overlay(), None, "run uses no modal overlay");

    let toasts_before = win.app.toasts().len();
    win.press("enter");
    win.settle();
    assert_eq!(
        std::fs::read_to_string(dir.join("arcform.yaml")).unwrap(),
        manifest_before,
        "stepped back while a run was writing"
    );
    assert!(
        win.app.toasts().len() > toasts_before
            && drew_text(&win, "A run is writing into the Protocol's folder"),
        "expected active-run refusal toast; drawn: {:?}",
        win.drawn
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
    );

    std::fs::write(&release, "go").unwrap();
    wait_until(&mut win, "stub runner exits", |w| !w.app.run_outstanding());
}

#[test]
fn step_back_and_forward_across_join_and_dropped_join_restores_model_ossie_yaml() {
    scenes::scratch();
    let dir_tmp = tempfile::tempdir().unwrap();
    let orders_csv = dir_tmp.path().join("orders.csv");
    let customers_csv = dir_tmp.path().join("customers.csv");
    std::fs::write(&orders_csv, "order_id,cust_id,amount\n1, C1 ,10\n2,c2,20\n").unwrap();
    std::fs::write(&customers_csv, "cust_id,name\nc1,Ada\nc2,Bob\n").unwrap();

    let runner = scenes::runner();
    let mut win = scenes::Window::open(Boot::empty());
    win.app.set_history(Some(HistoryStore::Arcform));
    win.app.set_runner(Some(runner.clone()));
    let ctx = win.ctx.clone();
    win.app.open_path(&ctx, &dir_tmp.path().to_string_lossy());
    win.settle();

    let dir = folder(&win);
    let model_path = dir.join(MODEL_FILENAME);
    let model_initial_text = std::fs::read_to_string(&model_path).expect("model.ossie.yaml");
    let mut model = brightfield_ossie::read(&model_initial_text).expect("parse model");
    if model.relationships.is_empty() {
        model = brightfield_ossie::apply(
            &model,
            &brightfield_ossie::Edit::AddJoin {
                from: "orders".to_owned(),
                to: "customers".to_owned(),
                from_columns: vec!["cust_id".to_owned()],
                to_columns: vec!["cust_id".to_owned()],
            },
        )
        .expect("add join");
        brightfield_shell::discovery::write_model_file(&dir, &brightfield_ossie::write(&model))
            .unwrap();
    }
    let rel_name = model.relationships[0].name.clone();
    let model_before_mat = std::fs::read_to_string(&model_path).unwrap();

    // 1. Materialise the join with key cleaning (trim + ignore_case).
    let cfg_clean = JoinCommitConfig {
        left_table: "orders".to_owned(),
        right_table: "customers".to_owned(),
        kind: JoinKind::Left,
        left_columns: vec!["cust_id".to_owned()],
        right_columns: vec!["cust_id".to_owned()],
        condition: None,
        prefix: None,
        step_name: Some("orders_customers".to_owned()),
        key_cleaning: KeyCleaning {
            normalise: KeyNormalise {
                trim_spaces: true,
                ignore_case: true,
                strip_accents: false,
                ignore_whitespace: false,
            },
            ..Default::default()
        },
    };
    let (model_with_clean, mat_res) =
        materialise_model_join(&runner, &dir, &model, &rel_name, &cfg_clean)
            .expect("materialise join with cleaning");
    let left_clean = mat_res.left_clean_step.clone().expect("left clean step");
    let join_sql_path = sql_file_for(&dir, "orders_customers");
    let clean_sql_path = sql_file_for(&dir, &left_clean);
    let join_sql_with_clean = std::fs::read_to_string(&join_sql_path).unwrap();
    let clean_sql_text = std::fs::read_to_string(&clean_sql_path).unwrap();
    let model_with_clean_text = std::fs::read_to_string(&model_path).unwrap();

    let entries = HistoryStore::Arcform.open().unwrap().entries(&dir).unwrap();
    let v_before_join = entries[0].id.clone();
    let v_with_clean = entries.last().unwrap().id.clone();

    // 2. Rewrite the committed join to drop its clean step.
    let cfg_plain = JoinCommitConfig {
        key_cleaning: KeyCleaning::default(),
        ..cfg_clean.clone()
    };
    let (model_plain_opt, _) = rewrite_committed_join(
        &runner,
        &dir,
        Some(&model_with_clean),
        "orders_customers",
        &cfg_plain,
    )
    .expect("rewrite join without cleaning");
    let model_plain = model_plain_opt.expect("updated model");
    let join_sql_plain = std::fs::read_to_string(&join_sql_path).unwrap();
    let model_plain_text = std::fs::read_to_string(&model_path).unwrap();
    assert!(!clean_sql_path.exists());
    let v_without_clean = HistoryStore::Arcform
        .open()
        .unwrap()
        .entries(&dir)
        .unwrap()
        .last()
        .unwrap()
        .id
        .clone();

    // 3. Drop the materialised join completely (and update model.ossie.yaml).
    let plan = drop_model_join_plan(&dir, &model_plain, &rel_name);
    remove_materialised_join_steps(&runner, &dir, &plan).expect("drop join steps");
    let model_dropped = brightfield_ossie::apply(
        &model_plain,
        &brightfield_ossie::Edit::DropJoin {
            relationship: rel_name.clone(),
        },
    )
    .expect("drop relationship");
    brightfield_shell::discovery::write_model_file(&dir, &brightfield_ossie::write(&model_dropped))
        .unwrap();
    HistoryStore::Arcform.refresh_latest_model(&dir);
    let model_dropped_text = std::fs::read_to_string(&model_path).unwrap();
    let v_dropped = HistoryStore::Arcform
        .open()
        .unwrap()
        .entries(&dir)
        .unwrap()
        .last()
        .unwrap()
        .id
        .clone();

    // Open a table in Grid view (where the console draws), open Protocol
    // versions, and step across all four states!
    // Compare relationship join metadata (reopening re-measures `evidence`
    // floats against DuckDB, while authored join metadata must match exactly).
    let join_meta_of = |text: &str| {
        let m = brightfield_ossie::read(text).expect("parse model.ossie.yaml");
        m.relationships
            .into_iter()
            .map(|r| {
                (
                    r.name,
                    r.from,
                    r.to,
                    r.from_columns,
                    r.to_columns,
                    r.meta.materialised_step,
                    r.meta.join_kind,
                    r.meta.left_clean_step,
                    r.meta.right_clean_step,
                    r.meta.key_cleaning,
                )
            })
            .collect::<Vec<_>>()
    };
    assert!(
        win.app.open_model_in_grid(
            &ctx,
            &brightfield_render::model_scene::Selection::Dataset("orders".to_owned()),
        ),
        "open orders in grid: {}",
        win.said()
    );
    win.settle();
    win.choose("open-protocol-versions");
    win.settle();

    // Step back to `v_with_clean`: join, clean step, SQL, and model.ossie.yaml come back.
    cursor_on_id(&mut win, &v_with_clean);
    win.press("enter");
    win.settle();
    assert_eq!(
        std::fs::read_to_string(&join_sql_path).unwrap(),
        join_sql_with_clean
    );
    assert_eq!(
        std::fs::read_to_string(&clean_sql_path).unwrap(),
        clean_sql_text
    );
    assert_eq!(
        join_meta_of(&std::fs::read_to_string(&model_path).unwrap()),
        join_meta_of(&model_with_clean_text)
    );

    // Step forward to `v_without_clean`: clean step gone, join SQL & model.ossie.yaml updated!
    cursor_on_id(&mut win, &v_without_clean);
    win.press("enter");
    win.settle();
    assert!(!clean_sql_path.exists());
    assert_eq!(
        std::fs::read_to_string(&join_sql_path).unwrap(),
        join_sql_plain
    );
    assert_eq!(
        join_meta_of(&std::fs::read_to_string(&model_path).unwrap()),
        join_meta_of(&model_plain_text)
    );

    // Open the materialised join table in Grid, then step back to
    // `v_before_join`: the Grid must fall back to a surviving table rather than
    // keeping the stale DuckDB table for the removed join step.
    assert!(win.app.open_model_in_grid(
        &ctx,
        &brightfield_render::model_scene::Selection::Dataset("orders_customers".to_owned()),
    ));
    win.settle();
    assert_eq!(win.app.model_grid_table(), Some("orders_customers"));
    win.choose("open-protocol-versions");
    win.settle();

    // Step back to `v_before_join`: join gone, model.ossie.yaml restored to before materialisation!
    cursor_on_id(&mut win, &v_before_join);
    win.press("enter");
    win.settle();
    assert_ne!(
        win.app.model_grid_table(),
        Some("orders_customers"),
        "Grid must not stay on the removed join step's stale DuckDB table"
    );
    assert!(
        matches!(win.app.model_grid_table(), Some("orders" | "customers")),
        "Grid should fall back to a surviving dataset, got: {:?}",
        win.app.model_grid_table()
    );
    assert!(!join_sql_path.exists());
    assert!(!clean_sql_path.exists());
    assert_eq!(
        join_meta_of(&std::fs::read_to_string(&model_path).unwrap()),
        join_meta_of(&model_before_mat)
    );

    // `v_before_join` and `v_dropped` share the same `arcform.yaml` while
    // `model.ossie.yaml` differs, so stepping straight between them is refused
    // because the replaced model could not be recorded separately.
    cursor_on_id(&mut win, &v_dropped);
    win.press("enter");
    win.settle();
    assert_eq!(
        join_meta_of(&std::fs::read_to_string(&model_path).unwrap()),
        join_meta_of(&model_before_mat)
    );

    // Step via `v_with_clean` back to `v_dropped`: relationship is dropped in model.ossie.yaml!
    cursor_on_id(&mut win, &v_with_clean);
    win.press("enter");
    win.settle();
    assert_eq!(
        std::fs::read_to_string(&join_sql_path).unwrap(),
        join_sql_with_clean
    );
    cursor_on_id(&mut win, &v_dropped);
    win.press("enter");
    win.settle();
    assert!(!join_sql_path.exists());
    assert_eq!(
        join_meta_of(&std::fs::read_to_string(&model_path).unwrap()),
        join_meta_of(&model_dropped_text)
    );
}

#[test]
fn unsaved_work_is_kept_and_the_step_back_refused() {
    let (mut win, step) = with_a_step();
    win.choose("open-protocol-versions");
    win.settle();
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("house_age > 40".to_owned()),
        order: None,
    });
    win.settle();
    assert!(win.app.has_unsaved_work());
    cursor_before(&mut win, &step);
    win.press("enter");
    assert!(
        steps(&win).contains(&step),
        "stepped back over unsaved work"
    );
    assert!(win.app.has_unsaved_work(), "the unsaved work was lost");
}

#[test]
fn p_goes_between_the_charts_versions_and_the_protocols() {
    let (mut win, _) = with_a_step();
    win.choose("open-protocol-versions");
    win.settle();
    assert!(win.app.chart_doc().versions().lists_protocol());
    win.press("p");
    assert_eq!(win.answered, ["open-protocol-versions"]);
    assert!(!win.app.chart_doc().versions().lists_protocol());

    // A press on a cell gives the grid its keys back, with the panel still open.
    assert!(
        scenes::click_a_grid_cell(&mut win),
        "no cell took the click"
    );
    win.press("j");
    assert_eq!(win.answered, ["move-cursor-down"]);
}

/// A hand-written Protocol's graph holds no chart, so there is nothing to switch
/// to and the panel stays on the Protocol's versions.
#[test]
fn with_no_chart_to_list_there_is_no_switch() {
    scenes::scratch();
    let folder = hand_written::fixture("several_statements");
    let mut win = scenes::Window::open(Boot::empty());
    let ctx = win.ctx.clone();
    win.app
        .open_protocol_path(&ctx, &folder.path().to_string_lossy());
    win.settle();
    win.app.set_history(Some(HistoryStore::Arcform));
    win.choose("open-protocol-versions");
    win.settle();
    let versions = win.app.chart_doc().versions();
    assert!(
        versions.lists_protocol(),
        "{:?}; {:?}; {}",
        versions.listing(),
        win.app.menu_said(),
        win.said()
    );
    assert!(!versions.has_both());
    assert_eq!(versions.switch_drawn(), None);
    win.press("p");
    win.settle();
    assert!(win.app.chart_doc().versions().lists_protocol());

    // While Protocol versions holds focus over the Graph, bare Graph keys
    // (including Enter before moving the cursor, h/l, S, and d d) do not leak
    // into the Graph underneath.
    assert_eq!(
        win.app.dispatch_context(),
        brightfield_keys::DispatchContext::VersionsFocused,
        "versions should hold focus over Graph; graph_on_canvas={}, model_shown={}",
        win.app.graph_on_canvas(),
        win.app.model_pane().is_some(),
    );
    let selected_before = win.app.protocol_model().selected().cloned();
    assert!(!win.app.protocol_model().show_sheet());
    for key in ["enter", "h", "l", "shift-s", "d", "d"] {
        win.press(key);
        assert_eq!(
            win.app.protocol_model().selected().cloned(),
            selected_before,
            "key {key:?} moved Graph selection; dispatch_context={:?}",
            win.app.dispatch_context(),
        );
    }
    assert!(
        !win.app.protocol_model().show_sheet(),
        "shift-s leaked through focused Versions panel to open Steps sheet"
    );
    assert!(
        !win.app.has_unsaved_work(),
        "d d leaked through focused Versions panel to draft a step removal"
    );
}

#[test]
fn returning_to_model_view_releases_versions_focus_for_model_shortcuts() {
    scenes::scratch();
    let dir_tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        dir_tmp.path().join("orders.csv"),
        "order_id,cust_id,amount\n1,c1,10\n2,c2,20\n",
    )
    .unwrap();
    std::fs::write(
        dir_tmp.path().join("customers.csv"),
        "cust_id,name\nc1,Ada\nc2,Bob\n",
    )
    .unwrap();

    let runner = scenes::runner();
    let mut win = scenes::Window::open(Boot::empty());
    win.app.set_history(Some(HistoryStore::Arcform));
    win.app.set_runner(Some(runner));
    let ctx = win.ctx.clone();
    win.app.open_path(&ctx, &dir_tmp.path().to_string_lossy());
    win.settle();

    assert!(win.app.open_model_in_grid(
        &ctx,
        &brightfield_render::model_scene::Selection::Dataset("orders".to_owned()),
    ));
    win.settle();
    win.choose("open-protocol-versions");
    win.settle();
    assert_eq!(
        win.app.dispatch_context(),
        brightfield_keys::DispatchContext::VersionsFocused
    );

    // Return to Model view (which draws no console): Versions focus releases
    // and Model view shortcuts such as `v` work immediately.
    win.choose("relate");
    win.settle();
    assert_ne!(
        win.app.dispatch_context(),
        brightfield_keys::DispatchContext::VersionsFocused
    );
    win.press("v");
    assert_eq!(
        win.answered,
        ["cycle-model-view"],
        "Model view shortcuts must remain active after returning from Protocol versions"
    );
}

#[test]
fn saving_a_step_on_a_hand_written_protocol_refreshes_open_versions_panel() {
    scenes::scratch();
    let folder = hand_written::fixture("several_statements");
    brightfield_shell::trust::Store::current()
        .trust(folder.path())
        .expect("trust several_statements");
    let mut win = scenes::Window::open(Boot::empty());
    let ctx = win.ctx.clone();
    win.app.set_history(Some(HistoryStore::Arcform));
    win.app.set_runner(Some(scenes::runner()));
    win.app
        .open_protocol_path(&ctx, &folder.path().to_string_lossy());
    win.settle();

    // Open Protocol versions and keep it open across a real Step settings save
    // on a hand-written Protocol (which saves no chart beside it).
    win.choose("open-protocol-versions");
    win.settle();
    assert!(
        matches!(win.app.chart_doc().versions().listing(), Listing::Empty),
        "fresh fixture starts with no recorded versions: {:?}",
        win.app.chart_doc().versions().listing()
    );

    assert!(win.app.start_step_settings("load_customers", &ctx));
    win.app.making_settings_mut().expect("settings open").limit = "8".to_owned();
    assert!(win.app.save_step_settings(&ctx));
    win.settle();

    let rows_after = listed(&win).len();
    assert!(
        rows_after >= 1,
        "open Versions panel should refresh after hand-written Protocol save (got {rows_after}); said: {}",
        win.said()
    );
}

#[test]
fn graph_versions_p_toggles_symmetrically_and_click_does_not_steal_grid_focus() {
    let (mut win, _) = with_a_step();
    // Switch the single-source Protocol to Graph view (`has_both() == true`).
    win.expand_spine();
    let graph_chip = win
        .drawn
        .iter()
        .find(|(_, text)| text == "Graph")
        .expect("graph chip drawn in expanded spine")
        .0
        .center();
    win.click(graph_chip);
    win.settle();
    assert!(win.app.graph_on_canvas());

    // Open Protocol versions over Graph, then press `p` twice: must toggle to
    // chart versions and right back to Protocol versions.
    win.choose("open-protocol-versions");
    win.settle();
    assert!(win.app.chart_doc().versions().lists_protocol());
    assert!(win.app.chart_doc().versions().has_both());

    win.press("p");
    assert!(
        !win.app.chart_doc().versions().lists_protocol(),
        "first p over Graph should switch to chart versions"
    );
    win.press("p");
    assert!(
        win.app.chart_doc().versions().lists_protocol(),
        "second p over Graph should switch back to Protocol versions"
    );

    // Switch back to chart versions over Graph, click inside the Versions
    // panel, then open Grid with `g`: the drained click must not steal focus
    // from Grid (`j` moves the Grid cursor).
    win.press("p");
    assert!(!win.app.chart_doc().versions().lists_protocol());
    let click_at = win
        .app
        .chart_doc()
        .versions()
        .switch_drawn()
        .map(|r| egui::pos2(r.left() + 2.0, r.bottom() + 20.0))
        .expect("Versions panel drawn over Graph");
    win.click(click_at);
    win.settle();

    win.press("cmd-alt-g");
    win.settle();
    assert!(
        !win.app.graph_on_canvas(),
        "cmd-alt-g (show-grid) should open Grid from Graph"
    );
    assert_ne!(
        win.app.dispatch_context(),
        brightfield_keys::DispatchContext::VersionsFocused,
        "opening Grid after clicking Versions over Graph must not keep Versions focused"
    );
    win.press("j");
    assert_eq!(
        win.app.chart_doc().versions().cursor(),
        None,
        "j after opening Grid must not move the Versions cursor"
    );
    assert!(
        !win.answered.contains(&"move-version-cursor-down"),
        "Versions must not steal j after switching to Grid: {:?}",
        win.answered
    );
}

#[test]
fn beyond_edition_step_back_rolls_back_on_read_error_and_omits_duplicate_open_toast() {
    let (mut win, _) = with_a_step();
    let dir = folder(&win);
    let manifest_path = dir.join("arcform.yaml");
    let manifest_before = std::fs::read_to_string(&manifest_path).unwrap();

    // Capture the existing SQL files so seeded versions keep the source step
    // and reach `reopen_stepped_back_inner`'s beyond-edition branch.
    let base_state =
        brightfield_protocol::protocol_history::capture_protocol_state(&dir, &manifest_before);
    let base_sql = base_state.sql;

    // Seed two earlier versions with an unknown operator (beyond both full and
    // managed editions): one with a `check:` step holding two statements (which
    // passes `of_folder`'s manifest load so it enters `try_open_restricted`,
    // where `read_protocol` fails), and one valid so restricted load succeeds.
    let history = HistoryStore::Arcform.open().unwrap();
    let append_steps = |base: &str, extra: &[serde_yaml::Value]| -> String {
        let mut doc: serde_yaml::Value = serde_yaml::from_str(base).unwrap();
        let steps = doc
            .as_mapping_mut()
            .unwrap()
            .get_mut(serde_yaml::Value::String("steps".to_owned()))
            .unwrap()
            .as_sequence_mut()
            .unwrap();
        steps.extend(extra.iter().cloned());
        serde_yaml::to_string(&doc).unwrap()
    };
    let broken_manifest = append_steps(
        &manifest_before,
        &[
            serde_yaml::from_str(
                "name: broken_check\ncheck: models/broken_check.sql\nseverity: error\n",
            )
            .unwrap(),
            serde_yaml::from_str("name: future_step\nop: future_unknown_op@99\n").unwrap(),
        ],
    );
    let valid_beyond_manifest = append_steps(
        &manifest_before,
        &[
            serde_yaml::from_str("name: ok_sql\nsql: models/ok_sql.sql\n").unwrap(),
            serde_yaml::from_str("name: future_step\nop: future_unknown_op@99\n").unwrap(),
        ],
    );

    let v_broken = history
        .record_save_unmerged(&dir, &broken_manifest)
        .unwrap()
        .unwrap()
        .id;
    let mut broken_sql = base_sql.clone();
    broken_sql.insert(
        "models/broken_check.sql".to_owned(),
        "SELECT 1; SELECT 2;".to_owned(),
    );
    HistoryStore::Arcform
        .record_protocol_state_for(
            &dir,
            &v_broken,
            &brightfield_protocol::protocol_history::ProtocolState {
                sql: broken_sql,
                model: None,
            },
        )
        .unwrap();

    let v_valid = history
        .record_save_unmerged(&dir, &valid_beyond_manifest)
        .unwrap()
        .unwrap()
        .id;
    let mut valid_sql = base_sql.clone();
    valid_sql.insert(
        "models/ok_sql.sql".to_owned(),
        "CREATE TABLE ok_sql AS SELECT 1 AS n;".to_owned(),
    );
    HistoryStore::Arcform
        .record_protocol_state_for(
            &dir,
            &v_valid,
            &brightfield_protocol::protocol_history::ProtocolState {
                sql: valid_sql,
                model: None,
            },
        )
        .unwrap();

    // Re-save the current working manifest as newest with its current SQL.
    let v_head = history
        .record_save_unmerged(&dir, &manifest_before)
        .unwrap()
        .unwrap()
        .id;
    HistoryStore::Arcform
        .record_protocol_state_for(
            &dir,
            &v_head,
            &brightfield_protocol::protocol_history::ProtocolState {
                sql: base_sql,
                model: None,
            },
        )
        .unwrap();

    win.choose("open-protocol-versions");
    win.settle();
    win.wait(10.0);

    // 1. Step back to the broken beyond-edition version:
    //    restricted load fails, so the folder must roll back with no success toast.
    let broken_row = listed(&win)
        .iter()
        .position(|r| r.id == v_broken)
        .expect("broken beyond-edition row listed");
    cursor_on(&mut win, broken_row);
    let toasts_before = win.app.toasts().len();
    win.press("enter");
    win.settle();
    assert_eq!(
        std::fs::read_to_string(&manifest_path).unwrap(),
        manifest_before,
        "broken beyond-edition version must roll back arcform.yaml"
    );
    assert!(
        !dir.join("models/broken_check.sql").exists(),
        "broken check SQL file must be removed on rollback"
    );
    assert!(
        win.said().contains("put back as it was"),
        "expected rollback banner, got: {}",
        win.said()
    );
    assert_eq!(
        win.app.toasts().len(),
        toasts_before,
        "must not emit a success toast when beyond-edition reopen fails"
    );

    // 2. Step back to the valid beyond-edition version (the Versions panel is
    //    still open on Protocol versions): reopens restricted and emits only
    //    the step-back toast (not "Opened ...").
    win.wait(10.0);
    let valid_row = listed(&win)
        .iter()
        .position(|r| r.id == v_valid)
        .expect("valid beyond-edition row listed");
    cursor_on(&mut win, valid_row);
    let toasts_before_ok = win.app.toasts().len();
    win.press("enter");
    win.settle();
    assert_eq!(
        std::fs::read_to_string(&manifest_path).unwrap(),
        valid_beyond_manifest,
        "valid beyond-edition version should stay written after restricted reopen"
    );
    assert_eq!(
        win.app.toasts().len(),
        toasts_before_ok + 1,
        "restricted step-back must emit only the step-back toast, not an extra Opened toast"
    );
    assert!(
        drew_text(&win, "Stepped back to the version of"),
        "expected step-back success toast"
    );
    let dir_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    assert!(
        !drew_text(&win, &format!("Opened {dir_name}, restricted")),
        "must not emit duplicate Opened restricted toast during step back"
    );
}

#[test]
fn rewrite_committed_join_without_model_keeps_clean_step_and_join_sql_in_lockstep() {
    scenes::scratch();
    let dir_tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        dir_tmp.path().join("orders.csv"),
        "order_id,cust_id,amount\n1,c1,10\n2,c2,20\n",
    )
    .unwrap();
    std::fs::write(
        dir_tmp.path().join("customers.csv"),
        "cust_id,name\nc1,Ada\nc2,Bob\n",
    )
    .unwrap();

    let runner = scenes::runner();
    let mut win = scenes::Window::open(Boot::empty());
    win.app.set_history(Some(HistoryStore::Arcform));
    win.app.set_runner(Some(runner.clone()));
    let ctx = win.ctx.clone();
    win.app.open_path(&ctx, &dir_tmp.path().to_string_lossy());
    win.settle();

    let dir = folder(&win);
    let mut model = win
        .app
        .model_pane()
        .expect("multi-table model")
        .model
        .clone();
    if model.relationships.is_empty() {
        model = brightfield_ossie::apply(
            &model,
            &brightfield_ossie::Edit::AddJoin {
                from: "orders".to_owned(),
                to: "customers".to_owned(),
                from_columns: vec!["cust_id".to_owned()],
                to_columns: vec!["cust_id".to_owned()],
            },
        )
        .expect("add join");
        brightfield_shell::discovery::write_model_file(&dir, &brightfield_ossie::write(&model))
            .unwrap();
    }
    let rel_name = model.relationships[0].name.clone();

    // 1. Materialise a plain join first.
    let cfg_plain = JoinCommitConfig {
        left_table: "orders".to_owned(),
        right_table: "customers".to_owned(),
        kind: JoinKind::Left,
        left_columns: vec!["cust_id".to_owned()],
        right_columns: vec!["cust_id".to_owned()],
        condition: None,
        prefix: None,
        step_name: Some("orders_customers".to_owned()),
        key_cleaning: KeyCleaning::default(),
    };
    materialise_model_join(&runner, &dir, &model, &rel_name, &cfg_plain)
        .expect("materialise plain join");

    // 2. Rewrite with `model_opt = None` (as single-source/hand-written Grid
    //    rewrites do, skipping `write_updated_model`) to add key cleaning.
    let cfg_clean = JoinCommitConfig {
        key_cleaning: KeyCleaning {
            normalise: KeyNormalise {
                trim_spaces: true,
                ignore_case: true,
                strip_accents: false,
                ignore_whitespace: false,
            },
            ..Default::default()
        },
        ..cfg_plain
    };
    let (updated_opt, res) =
        rewrite_committed_join(&runner, &dir, None, "orders_customers", &cfg_clean)
            .expect("rewrite join without model");
    assert!(updated_opt.is_none());
    let clean_step = res.left_clean_step.expect("left clean step created");
    let join_sql_path = sql_file_for(&dir, "orders_customers");
    let cleaned_join_sql = std::fs::read_to_string(&join_sql_path).unwrap();
    assert!(
        cleaned_join_sql.contains(&clean_step),
        "rewritten join SQL should reference {clean_step}: {cleaned_join_sql}"
    );
    let v_cleaned = HistoryStore::Arcform
        .open()
        .unwrap()
        .entries(&dir)
        .unwrap()
        .last()
        .unwrap()
        .id
        .clone();

    // 3. Make a subsequent manifest edit so stepping back to `v_cleaned` is a
    //    real step back, then verify the restored join SQL still references the
    //    clean step.
    operation::record_sql(
        &runner,
        &dir,
        "CREATE TABLE after_clean AS SELECT * FROM orders_customers;",
        "after_clean",
    )
    .expect("record later step");

    HistoryStore::Arcform
        .step_protocol_back(&dir, &v_cleaned)
        .expect("step back to model-less cleaned join");
    assert_eq!(
        std::fs::read_to_string(&join_sql_path).unwrap(),
        cleaned_join_sql,
        "restored join SQL must stay in lockstep with the clean step even when model_opt was None"
    );
}
