//! End-to-end window tests for the six SQL modelling, clustering, and
//! statistical-test forms (`train-linear-model`, `apply-model`,
//! `cluster-rows`, `test-means`, `test-groups`, `test-counts`), plus the
//! trained-model Inspector readout that shows what a model holds after
//! training.

use std::time::{Duration, Instant};

use brightfield_shell::operation_ui::cluster_rows::RADIUS_FIELD;

use crate::support::operations::OpWindow;

const PATIENCE: Duration = Duration::from_secs(180);

/// Dataset supporting regression, binary/multi-class classification, clustering,
/// two-sample/paired/one-sample t-tests, one-way ANOVA, and chi-square tests.
const STUDY_CSV: &str = "\
id,x1,x2,y,group2,group3,cat_b\n\
1,1.0,1.2,5.4,a,low,yes\n\
2,1.2,1.0,5.8,a,low,yes\n\
3,1.5,1.4,6.9,a,low,yes\n\
4,2.0,1.8,8.6,a,mid,yes\n\
5,2.2,2.1,9.5,a,mid,no\n\
6,2.5,2.3,10.4,a,mid,no\n\
7,8.0,8.2,32.4,b,mid,no\n\
8,8.4,8.1,33.5,b,high,no\n\
9,8.8,8.6,35.4,b,high,no\n\
10,9.1,9.0,36.7,b,high,no\n\
11,9.5,9.4,38.3,b,high,yes\n\
12,10.0,9.8,40.0,b,high,no\n";

fn study_window() -> OpWindow {
    OpWindow::on_inline_csv_prepared("study.csv", STUDY_CSV, |_| {}).with_height(1600.0)
}

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn until_making(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.making().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

fn until_picking(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.app.spine_pick().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("spine pick never opened");
}

fn wait_for_pick_columns(win: &mut OpWindow) {
    for _ in 0..200 {
        win.run(Vec::new());
        if win
            .app
            .spine_pick()
            .and_then(|pick| pick.under_cursor())
            .is_some_and(|c| c.columns.is_some())
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("candidate columns never loaded");
}

fn run_and_wait(win: &mut OpWindow, step: &str) {
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "Run is taken");
    let start = Instant::now();
    while win.app.run_in_progress() || !win.step_ran(step) {
        assert!(
            start.elapsed() < PATIENCE,
            "the run did not finish for {step}: {:?}",
            win.banners()
        );
        std::thread::sleep(Duration::from_millis(25));
        win.run(Vec::new());
    }
    win.settle();
}

fn open_db(win: &OpWindow) -> duckdb::Connection {
    let manifest = arc::spec::Manifest::load(win.dir()).expect("the manifest loads");
    let db = manifest
        .db_path(win.dir())
        .expect("the manifest names a database");
    duckdb::Connection::open(&db).expect("the Protocol's database opens")
}

fn show_step_section(win: &mut OpWindow) {
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.settle();
    if !win.texts.iter().any(|t| t == "Step") {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    if !win.texts.iter().any(|t| t == "Address") && win.texts.iter().any(|t| t == "Step") {
        win.click_heading("Step");
        win.settle();
    }
}

fn wait_for_model_summary(win: &mut OpWindow) -> brightfield_shell::model_summary::ModelSummary {
    show_step_section(win);
    let started = Instant::now();
    loop {
        win.settle();
        if let Some(summary) = win.app.inspected_model_summary() {
            return summary.clone();
        }
        assert!(
            started.elapsed().as_secs() < 15,
            "Inspector did not load model summary within 15s (texts: {:?})",
            win.texts
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn train_linear_model_and_apply_model_show_model_and_run_end_to_end() {
    let mut win = study_window();
    win.cursor_on("group2");

    // 1. Train a naive Bayes classifier via palette alias (`GaussianNB`).
    until_making(&mut win, |win| win.palette("GaussianNB"));
    win.settle_reads();
    let draft = win.making().expect("train-linear-model draft");
    assert_eq!(draft.long_name, "train-linear-model");
    assert_eq!(draft.value("target_column"), Some("group2"));
    assert_eq!(draft.value("algorithm"), Some("naive_bayes"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "parameter"),
        "model preview columns: {:?}",
        win.grid_columns()
    );
    // An open unsaved draft preview must not attach its model summary to the
    // underlying plain source table's Step section.
    assert!(
        win.app.inspected_model_summary().is_none(),
        "unsaved draft preview must not show as the source table's Model summary"
    );

    // Keep the model step: once its preview lands and the Inspector's Step
    // section is open, it shows what the model holds directly from the kept
    // step's preview page.
    win.key(egui::Key::Enter);
    win.wait_for_preview();
    win.settle();
    let model_step = format!("{}_model_group2", win.table());
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
    assert_eq!(win.kept()[0].name, model_step);
    let summary = wait_for_model_summary(&mut win);
    assert_eq!(summary.algorithm, "naive_bayes");
    assert_eq!(summary.target, "group2");
    assert_eq!(summary.library, "duckdb");
    assert_eq!(summary.classes, vec!["a", "b"]);
    assert!(!summary.parameters.is_empty());

    // Reopening the kept model step for correction must populate its column
    // selectors from the original `study` input table, not the 9 model-output
    // columns currently shown in front.
    until_making(&mut win, |win| win.palette("GaussianNB"));
    win.settle_reads();
    {
        let making = win.app.making().expect("reopened train-linear-model");
        assert!(
            making.with.columns.iter().any(|c| c == "group2")
                && making.with.columns.iter().any(|c| c == "x1")
                && !making.with.columns.iter().any(|c| c == "parameter"),
            "correcting a kept model step must offer input columns, got {:?}",
            making.with.columns
        );
    }
    win.key(egui::Key::Escape);
    win.settle();

    // 2. Apply the trained model to `study` via palette alias (`predict_proba`).
    let base = win.table();
    win.show_grid_of(&base);
    win.focus_grid();
    win.cursor_on("x1");
    until_picking(&mut win, |win| win.palette("predict_proba"));
    wait_for_pick_columns(&mut win);
    win.key(egui::Key::Enter);
    win.settle_reads();

    let apply_draft = win.making().expect("apply-model draft");
    assert_eq!(apply_draft.long_name, "apply-model");
    assert_eq!(
        apply_draft.reads,
        vec![("model".to_string(), model_step.clone())]
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "prediction"),
        "apply-model preview columns: {:?}",
        win.grid_columns()
    );

    win.key(egui::Key::Enter);
    win.settle_reads();
    let apply_step = format!("{base}_scored_{model_step}");
    assert_eq!(win.kept().len(), 2, "{:?}", win.said());
    assert_eq!(win.kept()[1].name, apply_step);

    // Save, reopen (verifying `generated.rs` parses `apply-model`'s
    // `SET VARIABLE` + `BEGIN TRANSACTION` template), and run through arc.
    win.save()
        .expect("save records train-linear-model and apply-model");
    let mut reopened = win.reopen();
    assert!(reopened.manifest_steps().contains(&model_step));
    assert!(reopened.manifest_steps().contains(&apply_step));
    run_and_wait(&mut reopened, &apply_step);

    let conn = open_db(&reopened);
    let exact_matches: i64 = conn
        .query_row(
            &format!("SELECT count(*) FROM {apply_step} WHERE prediction = group2"),
            [],
            |r| r.get(0),
        )
        .expect("scored rows query");
    assert_eq!(
        exact_matches, 12,
        "naive Bayes separates both clusters cleanly"
    );

    // Selecting the trained model table after Run shows its Model summary from DuckDB.
    reopened.show_grid_of(&model_step);
    let after_run = wait_for_model_summary(&mut reopened);
    assert_eq!(after_run.algorithm_label(), "Naive Bayes");
    assert_eq!(after_run.target, "group2");
    assert_eq!(after_run.classes, vec!["a", "b"]);
}

#[test]
fn train_linear_model_linear_regression_previews_saves_and_runs() {
    let mut win = study_window();
    win.cursor_on("y");
    until_making(&mut win, |win| win.palette("Train a linear model"));
    win.settle_reads();

    let draft = win.making().expect("train-linear-model draft");
    assert_eq!(draft.value("target_column"), Some("y"));
    assert_eq!(
        draft.value("algorithm"),
        None,
        "linear_regression is arc's default"
    );
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.key(egui::Key::Enter);
    win.settle_reads();
    let step = format!("{}_model_y", win.table());
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
    assert_eq!(win.kept()[0].name, step);

    win.save().expect("save records linear regression");
    let mut reopened = win.reopen();
    run_and_wait(&mut reopened, &step);

    let conn = open_db(&reopened);
    let alg: String = conn
        .query_row(&format!("SELECT DISTINCT algorithm FROM {step}"), [], |r| {
            r.get(0)
        })
        .expect("model table holds algorithm");
    assert_eq!(alg, "linear_regression");

    reopened.show_grid_of(&step);
    let summary = wait_for_model_summary(&mut reopened);
    assert_eq!(summary.algorithm_label(), "Linear regression");
    assert_eq!(summary.target, "y");
    assert_eq!(summary.library, "stats_duck");
}

#[test]
fn cluster_rows_switches_methods_keeps_saves_reopens_and_runs() {
    let mut win = study_window();
    win.cursor_on("x1");
    until_making(&mut win, |win| win.palette("k-means"));
    win.settle_reads();

    let draft = win.making().expect("cluster-rows draft");
    assert_eq!(draft.long_name, "cluster-rows");
    assert_eq!(draft.value("clusters"), Some("3"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "cluster"),
        "cluster-rows preview columns: {:?}",
        win.grid_columns()
    );

    // Switch to hierarchical and DBSCAN, checking live preview on each.
    win.click_text("hierarchical");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("method"), Some("hierarchical"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("DBSCAN");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("method"), Some("dbscan"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Focus radius and verify switching back to k-means stays clean.
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new(RADIUS_FIELD)));
    win.settle();
    win.click_text("k-means");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("method"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.key(egui::Key::Enter);
    win.settle_reads();
    let step = format!("{}_clustered", win.table());
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
    assert_eq!(win.kept()[0].name, step);

    win.save().expect("save records cluster-rows");
    let mut reopened = win.reopen();
    assert!(reopened.manifest_steps().contains(&step));
    run_and_wait(&mut reopened, &step);

    let conn = open_db(&reopened);
    let distinct_clusters: i64 = conn
        .query_row(
            &format!("SELECT count(DISTINCT cluster) FROM {step}"),
            [],
            |r| r.get(0),
        )
        .expect("cluster counts");
    assert_eq!(distinct_clusters, 3);
}

#[test]
fn statistical_tests_means_groups_and_counts_preview_keep_save_and_run() {
    let mut win = study_window();
    let base = win.table();

    // 1. `test-means` via palette alias (`t-test`).
    win.cursor_on("x1");
    until_making(&mut win, |win| win.palette("t-test"));
    win.settle_reads();
    let draft = win.making().expect("test-means draft");
    assert_eq!(draft.long_name, "test-means");
    assert_eq!(draft.value("value_column"), Some("x1"));
    assert_eq!(draft.value("group_column"), Some("group2"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "p_value"),
        "test-means preview columns: {:?}",
        win.grid_columns()
    );
    win.click_text("paired");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("kind"), Some("paired"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    win.click_text("two sample");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    win.key(egui::Key::Enter);
    win.wait_for_preview();
    win.settle();
    let means_step = format!("{base}_ttest_x1");
    assert_eq!(
        win.kept().last().map(|s| s.name.as_str()),
        Some(means_step.as_str())
    );
    // Reopening the kept `test-means` step for correction must offer the
    // original input table's columns, not the t-test result columns (`p_value`).
    until_making(&mut win, |win| win.palette("t-test"));
    win.settle_reads();
    {
        let making = win.app.making().expect("reopened test-means");
        assert!(
            making.with.columns.iter().any(|c| c == "x1")
                && making.with.columns.iter().any(|c| c == "group2")
                && !making.with.columns.iter().any(|c| c == "p_value"),
            "correcting a kept test-means step must offer input columns, got {:?}",
            making.with.columns
        );
    }
    win.key(egui::Key::Escape);
    win.settle();

    // 2. `test-groups` via palette alias (`ANOVA`).
    win.show_grid_of(&base);
    win.focus_grid();
    win.cursor_on("x1");
    until_making(&mut win, |win| win.palette("ANOVA"));
    win.settle_reads();
    let draft = win.making().expect("test-groups draft");
    assert_eq!(draft.long_name, "test-groups");
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "p_value"),
        "test-groups preview columns: {:?}",
        win.grid_columns()
    );
    win.key(egui::Key::Enter);
    win.settle_reads();
    let groups_step = format!("{base}_anova_x1");
    assert_eq!(
        win.kept().last().map(|s| s.name.as_str()),
        Some(groups_step.as_str())
    );

    // 3. `test-counts` via palette alias (`Chi-square test`).
    win.show_grid_of(&base);
    win.focus_grid();
    win.cursor_on("group2");
    until_making(&mut win, |win| win.palette("Chi-square test"));
    win.settle_reads();
    let draft = win.making().expect("test-counts draft");
    assert_eq!(draft.long_name, "test-counts");
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "p_value"),
        "test-counts preview columns: {:?}",
        win.grid_columns()
    );
    win.click_text("goodness of fit");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("kind"), Some("goodness_of_fit"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    win.click_text("independence");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    win.key(egui::Key::Enter);
    win.settle_reads();
    let counts_step = format!("{base}_chisq_group2");
    assert_eq!(
        win.kept().last().map(|s| s.name.as_str()),
        Some(counts_step.as_str())
    );

    win.save()
        .expect("save records all three statistical tests");
    let mut reopened = win.reopen();
    run_and_wait(&mut reopened, &counts_step);

    let conn = open_db(&reopened);
    for step in [&means_step, &groups_step, &counts_step] {
        let p_value: f64 = conn
            .query_row(&format!("SELECT p_value FROM {step}"), [], |r| r.get(0))
            .unwrap_or_else(|e| panic!("{step} p_value: {e}"));
        assert!(
            (0.0..=1.0).contains(&p_value),
            "{step} p_value out of range: {p_value}"
        );
    }
}

#[test]
fn correcting_kept_step_on_intermediate_step_keeps_intermediate_columns() {
    let mut win = study_window();
    win.cursor_on("x1");

    // 1. Keep an intermediate `derive-column` step that adds a new column `x_plus`
    //    so its schema differs from both the root table and `test-means` output.
    until_making(&mut win, |win| win.key(egui::Key::Equals));
    win.settle();
    win.type_text("x1 + 1");
    win.key(egui::Key::Tab);
    win.type_text("x_plus");
    win.settle_reads();
    win.key(egui::Key::Enter);
    win.wait_for_preview();
    win.settle();
    assert!(
        win.grid_columns().iter().any(|c| c == "x_plus"),
        "intermediate derive step must add x_plus, got {:?}",
        win.grid_columns()
    );

    // 2. Keep `test-means` on that intermediate step (already in front).
    let x_plus_col = win
        .grid_columns()
        .iter()
        .position(|c| c == "x_plus")
        .expect("x_plus column index");
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor = Some(brightfield_shell::data_grid::GridCursor {
        row: 0,
        col: x_plus_col,
    });
    win.settle();
    until_making(&mut win, |win| win.palette("t-test"));
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    win.key(egui::Key::Enter);
    win.wait_for_preview();
    win.settle();
    assert!(
        win.grid_columns().iter().any(|c| c == "p_value"),
        "kept test-means preview must show p_value, got {:?}",
        win.grid_columns()
    );

    // 3. Reopen the kept `test-means` step for correction and verify its
    //    `with.columns` holds the intermediate step's columns (including
    //    `x_plus` and `group2`) rather than empty or `p_value`.
    until_making(&mut win, |win| win.palette("t-test"));
    win.settle_reads();
    let making = win
        .app
        .making()
        .expect("reopened test-means on intermediate step");
    assert!(
        making.with.columns.iter().any(|c| c == "x_plus")
            && making.with.columns.iter().any(|c| c == "group2")
            && !making.with.columns.iter().any(|c| c == "p_value"),
        "correcting a kept step on an intermediate table must preserve intermediate columns, got {:?}",
        making.with.columns
    );
    assert!(
        !making.with.facts.is_empty(),
        "correcting a kept step on an intermediate table must preserve input storage facts"
    );
}
