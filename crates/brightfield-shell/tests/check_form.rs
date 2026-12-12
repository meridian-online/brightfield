//! End-to-end tests for recording `check:` steps from Brightfield's window:
//! opening the form from `shift-c`, the palette and the Shape ribbon tab;
//! live SQL preview of passing, failing, warning and refused queries; keeping
//! with required risk validation; saving to `checks/<name>.sql` and
//! `arcform.yaml` through arc; running the recorded check with `arc run`;
//! reopening the saved Protocol cleanly; and removing a recorded check step.

use std::time::Duration;

use brightfield_shell::check_form::ADD_CHECK_VERB;
use brightfield_shell::design::Mode;
use brightfield_shell::generated::CheckSeverity;
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::run::arc_with_args;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

use crate::support::operations::{runner, OpWindow};

const SAMPLE: &str = "california_housing_sample.csv";

fn settle_check(win: &mut OpWindow) {
    assert!(
        win.app.finish_check_reads(Duration::from_secs(10)),
        "check preview reads timed out"
    );
    win.settle();
}

#[test]
fn check_form_opens_from_shift_c_previews_failing_and_passing_rows_and_cancels_on_esc() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    win.cursor_on("house_age");
    win.press("shift-c");
    settle_check(&mut win);

    let making = win
        .app
        .making_check()
        .expect("shift-c opened the check form");
    assert_eq!(
        making.draft.name,
        format!("check_{}_house_age", win.table())
    );
    assert!(making.draft.sql.contains("house_age IS NULL"));
    assert_eq!(making.draft.severity, CheckSeverity::Error);
    let answer = making.answer.as_ref().expect("initial query previewed");
    assert_eq!(
        answer.failing_rows, 0,
        "housing sample has no NULL house_age"
    );
    assert!(
        win.texts.iter().any(|t| t.contains("Passes now")),
        "expected passing verdict in form, got {:?}",
        win.texts
    );

    // Edit SQL to a query that matches real rows: live preview shows failing rows.
    let table = win.table();
    win.app.making_check_mut().unwrap().draft.sql =
        format!("SELECT * FROM {table} WHERE house_age > 40");
    win.settle();
    settle_check(&mut win);
    let failing = win
        .app
        .making_check()
        .unwrap()
        .answer
        .as_ref()
        .expect("failing query previewed")
        .failing_rows;
    assert!(failing > 0, "expected rows with house_age > 40");
    assert!(
        win.texts.iter().any(|t| t.contains("Would fail")),
        "expected failure verdict in form"
    );

    // Switching severity to Warn updates the verdict wording to Would warn.
    win.click_text("Warn");
    win.settle();
    assert_eq!(
        win.app.making_check().unwrap().draft.severity,
        CheckSeverity::Warn
    );
    assert!(
        win.texts.iter().any(|t| t.contains("Would warn")),
        "expected warning verdict in form"
    );

    // Invalid SQL keeps last good rows faded and shows a refusal.
    win.app.making_check_mut().unwrap().draft.sql =
        format!("SELECT * FROM {table} WHERE no_such_column > 0");
    win.settle();
    settle_check(&mut win);
    assert!(
        win.app.making_check().unwrap().refusal.is_some(),
        "invalid SQL must be refused"
    );
    assert!(
        win.app
            .chart_doc()
            .grid_preview()
            .is_some_and(|p| p.is_faded()),
        "last good preview rows should fade on invalid SQL"
    );

    // Esc cancels without keeping any step or writing files.
    let before = win.snapshot();
    win.key(egui::Key::Escape);
    assert!(win.app.making_check().is_none());
    assert!(win.kept().is_empty());
    assert_eq!(win.snapshot(), before);
}

#[test]
fn check_form_requires_risk_keeps_saves_runs_reopens_and_removes() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    let table = win.table();
    win.cursor_on("house_age");
    win.press("shift-c");
    settle_check(&mut win);

    // Trying to keep with an empty risk line fails and leaves the form open.
    win.click_text("Keep check");
    win.settle();
    assert!(
        win.app.making_check().is_some(),
        "missing risk must keep form open"
    );
    assert!(
        win.said().is_some_and(|s| s.contains("risk")),
        "expected risk refusal, got {:?}",
        win.said()
    );

    // Fill in custom name, passing query, single-line risk and Warn severity.
    {
        let draft = &mut win.app.making_check_mut().unwrap().draft;
        draft.name = "check_positive_age".to_string();
        draft.sql = format!("SELECT * FROM {table} WHERE house_age < 0");
        draft.risk = "negative house age corrupts cohort analysis".to_string();
        draft.severity = CheckSeverity::Warn;
    }
    win.settle();
    settle_check(&mut win);

    // Keep check with Cmd+Enter: stays unsaved until Save, listed on the spine as check.
    let before_keep = win.snapshot();
    win.key_with(egui::Key::Enter, egui::Modifiers::COMMAND);
    win.settle();
    assert!(
        win.app.making_check().is_none(),
        "keep closed the check form; said: {:?}",
        win.said()
    );
    assert_eq!(win.snapshot(), before_keep, "keeping writes no files");
    let kept = win.kept();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "check_positive_age");
    assert!(kept[0].check.is_some());
    assert!(
        win.app
            .spine_rows()
            .iter()
            .any(|row| row.role == SpineRole::Step
                && row.label == "check_positive_age"
                && row.kind == "not recorded"),
        "kept check step should appear on the spine as not recorded: {:?}",
        win.app.spine_rows()
    );
    assert!(
        win.app
            .protocol_doc()
            .model
            .spine()
            .iter()
            .any(|row| row.role == SpineRole::Step
                && row.label == "check_positive_age"
                && row.kind.starts_with("check")),
        "kept check step model row should have check kind"
    );

    // Save writes checks/check_positive_age.sql and appends the check: step to arcform.yaml.
    win.save().expect("save records check step");
    let check_file = win.dir().join("checks/check_positive_age.sql");
    assert!(check_file.is_file(), "check SQL file was written");
    let sql_text = std::fs::read_to_string(&check_file).expect("check SQL reads");
    assert!(sql_text.contains("house_age < 0"), "{sql_text}");

    let manifest_text =
        std::fs::read_to_string(win.dir().join("arcform.yaml")).expect("manifest reads");
    assert!(
        manifest_text.contains("name: check_positive_age"),
        "{manifest_text}"
    );
    assert!(
        manifest_text.contains("check: checks/check_positive_age.sql"),
        "{manifest_text}"
    );
    assert!(
        manifest_text.contains("negative house age corrupts cohort analysis"),
        "{manifest_text}"
    );
    assert!(manifest_text.contains("severity: warn"), "{manifest_text}");

    // Running the saved Protocol through real arc executes the check step and succeeds.
    let run_out = arc_with_args(&runner(), win.dir(), &["run"]);
    assert!(
        run_out.succeeded,
        "arc run failed on recorded check:\nstdout: {}\nstderr: {}",
        run_out.stdout, run_out.stderr
    );

    // Reopening the saved Protocol loads cleanly with no folder refusal and lists the check step.
    let reopened_path = win.dir().join(SAMPLE);
    let boot = Boot::data_file(reopened_path.to_str().expect("utf-8"))
        .expect("saved Protocol with check step reopens");
    let mut reopened = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
        .running_with(Some(runner()));
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0));
    for _ in 0..2 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| reopened.draw(ui));
    }
    assert!(
        reopened.protocol_doc().model.folder_refused().is_none(),
        "reopened Protocol should not refuse the check step: {:?}",
        reopened.protocol_doc().model.folder_refused()
    );
    assert!(
        reopened
            .spine_rows()
            .iter()
            .any(|row| row.role == SpineRole::Step && row.label == "check_positive_age"),
        "reopened Protocol should list the recorded check step on the spine"
    );

    // Removing the recorded check step removes it from arcform.yaml and deletes its SQL file.
    let removal =
        brightfield_shell::operation::remove_step(&runner(), win.dir(), "check_positive_age")
            .expect("remove_step succeeds");
    assert_eq!(
        removal,
        brightfield_shell::operation::StepRemoval::Removed { left_behind: None }
    );
    assert!(
        !check_file.exists(),
        "removing the check step should delete its checks/ SQL file"
    );
    let after_manifest =
        std::fs::read_to_string(win.dir().join("arcform.yaml")).expect("manifest reads");
    assert!(
        !after_manifest.contains("check_positive_age"),
        "{after_manifest}"
    );
}

#[test]
fn check_form_records_error_severity_that_fails_arc_run_when_rows_break_rule() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    let table = win.table();
    win.cursor_on("house_age");
    // Start via command palette to verify palette dispatch end-to-end.
    win.palette(ADD_CHECK_VERB);
    settle_check(&mut win);
    assert!(win.app.making_check().is_some());

    {
        let draft = &mut win.app.making_check_mut().unwrap().draft;
        draft.name = "check_age_cap".to_string();
        draft.sql = format!("SELECT * FROM {table} WHERE house_age > 40");
        draft.risk = "housing age exceeds expected 40-year cap".to_string();
        draft.severity = CheckSeverity::Error;
    }
    win.settle();
    settle_check(&mut win);

    win.click_text("Keep check");
    win.settle();
    win.save().expect("save records error check step");

    // Error severity is arc's default and stops the run when failing rows exist.
    let run_out = arc_with_args(&runner(), win.dir(), &["run"]);
    assert!(
        !run_out.succeeded,
        "error check with failing rows should fail arc run"
    );
    let combined = format!("{}\n{}", run_out.stdout, run_out.stderr);
    assert!(
        combined.contains("housing age exceeds expected 40-year cap"),
        "expected risk line in arc run failure output: {combined}"
    );
}

#[test]
fn check_form_rejects_non_query_sql() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    win.cursor_on("house_age");
    win.press("shift-c");
    settle_check(&mut win);

    {
        let draft = &mut win.app.making_check_mut().unwrap().draft;
        draft.sql = "CREATE TABLE bad AS SELECT 1".to_string();
        draft.risk = "must not execute DDL in a check".to_string();
    }
    win.settle();
    settle_check(&mut win);

    assert!(
        win.app.making_check().unwrap().refusal.is_some(),
        "DDL in check query must be refused"
    );
    win.click_text("Keep check");
    win.settle();
    assert!(
        win.app.making_check().is_some(),
        "non-query SQL must not be kept"
    );
    assert!(win.kept().is_empty());
}

#[test]
fn failed_keep_with_empty_risk_does_not_swallow_arriving_preview_answer() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    let table = win.table();
    win.cursor_on("house_age");
    win.press("shift-c");
    settle_check(&mut win);
    assert_eq!(
        win.app
            .making_check()
            .unwrap()
            .answer
            .as_ref()
            .unwrap()
            .failing_rows,
        0
    );

    // Edit SQL without running `check_frame`, then call `keep_check_form` with
    // an empty risk line: the first call submits the new SQL, and a later call
    // drains the worker's answer inside `keep_check_form` while validation
    // still fails on the empty risk line.
    let new_sql = format!("SELECT * FROM {table} WHERE house_age > 40");
    win.app.making_check_mut().unwrap().draft.sql = new_sql.clone();

    let ctx = win.ctx.clone();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        assert!(!win.app.keep_check_form(&ctx));
        if win
            .app
            .making_check()
            .and_then(|m| m.answer.as_ref())
            .is_some_and(|a| a.sql == new_sql)
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "arriving preview answer was swallowed by failed keep_check_form"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // After the next frame, both the form verdict and the grid preview reflect
    // the newly arrived failing rows.
    win.settle();
    let failing = win
        .app
        .making_check()
        .unwrap()
        .answer
        .as_ref()
        .expect("new preview answer retained")
        .failing_rows;
    assert!(failing > 0);
    assert!(
        win.texts.iter().any(|t| t.contains("Would fail")),
        "form verdict should update after failed keep"
    );
    let preview_rows = win
        .app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.page())
        .map_or(0, |p| p.rows.len());
    assert!(
        preview_rows > 0,
        "grid preview should update with the new failing rows after failed keep"
    );
}
