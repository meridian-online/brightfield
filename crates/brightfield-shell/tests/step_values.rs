//! The inspector's Step section draws an operator step's values, reads and
//! writes from arc's `arc step describe`, leaving non-operator steps unchanged.
//!
//! Every test runs against the real `brightfield-shell` binary as its pinned
//! arc runner on copies of the committed fixtures under `tests/data/`.

#[path = "support/operations.rs"]
mod operations;

use std::time::{Duration, Instant};

use brightfield_shell::design::Mode;
use brightfield_shell::open_queue::OpenRequest;
use brightfield_shell::operation;
use brightfield_shell::protocol::ASKING_STEP_VALUES;
use brightfield_shell::startup::default_layout;
use brightfield_shell::step_values::{known_once, DEFAULT, NOT_SET, SET};
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;
use operations::{runner, OpWindow};

/// Tall viewport height so egui's `ui.label` visibility culling does not clip
/// sections below the initial 900 pt fold when inspecting every row in order.
const TALL_VIEWPORT: f32 = 2400.0;

/// Every text drawn inside the inspector rail's horizontal span, in draw order.
fn inspector_texts(win: &OpWindow) -> Vec<String> {
    let rail = win
        .app
        .region_rect(INSPECTOR_RAIL)
        .expect("inspector rail is drawn");
    win.text_rects
        .iter()
        .filter(|(_, rect)| {
            let cx = rect.center().x;
            cx >= rail.min.x && cx <= rail.max.x && rect.min.y >= rail.min.y
        })
        .map(|(text, _)| text.clone())
        .collect()
}

/// Draw frames until the Step section is no longer waiting on arc and
/// `predicate` holds, returning the inspector rail's drawn texts.
fn wait_for_step_values(win: &mut OpWindow, predicate: impl Fn(&[String]) -> bool) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        win.run(Vec::new());
        let texts = inspector_texts(win);
        if !texts.iter().any(|t| t == ASKING_STEP_VALUES) && predicate(&texts) {
            return texts;
        }
        assert!(
            Instant::now() < deadline,
            "Step section did not reach expected state; last texts: {texts:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Index of the first occurrence of `needle` in `haystack`, panicking with the
/// full list if absent.
fn pos_of(haystack: &[String], needle: &str) -> usize {
    haystack
        .iter()
        .position(|t| t == needle)
        .unwrap_or_else(|| panic!("expected {needle:?} in inspector texts: {haystack:?}"))
}

#[test]
fn a_umap_steps_values_show_under_its_node() {
    let mut win = OpWindow::on_offline_protocol_folder("umap-step").with_height(TALL_VIEWPORT);
    win.select_made_by("project");

    let texts = wait_for_step_values(&mut win, |t| t.iter().any(|s| s == "VALUES"));

    // Arc's schema order is preserved: neighbors, min_dist, metric.
    let values_at = pos_of(&texts, "VALUES");
    let reads_at = pos_of(&texts, "READS");
    let values_slice = &texts[values_at..reads_at];

    let p_neighbors = pos_of(values_slice, "neighbors");
    let p_min_dist = pos_of(values_slice, "min_dist");
    let p_metric = pos_of(values_slice, "metric");
    assert!(
        p_neighbors < p_min_dist && p_min_dist < p_metric,
        "expected neighbors, min_dist, metric in order: {values_slice:?}"
    );

    let default_count = values_slice
        .iter()
        .filter(|t| t.as_str() == DEFAULT)
        .count();
    let set_count = values_slice.iter().filter(|t| t.as_str() == SET).count();
    assert_eq!(default_count, 2, "two defaulted values: {values_slice:?}");
    assert_eq!(set_count, 1, "one set value: {values_slice:?}");

    for expected in ["2", "47", "local", "global", "cosine", "euclidean"] {
        assert!(
            values_slice.iter().any(|t| t == expected),
            "missing {expected:?} in values section: {values_slice:?}"
        );
    }
}

#[test]
fn fit_is_not_set_under_reads_and_writes() {
    let mut win = OpWindow::on_offline_protocol_folder("umap-step").with_height(TALL_VIEWPORT);
    win.select_made_by("project");

    let texts = wait_for_step_values(&mut win, |t| t.iter().any(|s| s == "WRITES"));

    let reads_at = pos_of(&texts, "READS");
    let writes_at = pos_of(&texts, "WRITES");
    assert!(reads_at < writes_at, "READS precedes WRITES: {texts:?}");

    let reads_slice = &texts[reads_at..writes_at];
    let writes_slice = &texts[writes_at..];

    let read_fit = pos_of(reads_slice, "fit");
    assert_eq!(
        reads_slice.get(read_fit + 1).map(String::as_str),
        Some(NOT_SET),
        "fit under READS should say not set: {reads_slice:?}"
    );

    let write_fit = pos_of(writes_slice, "fit");
    assert_eq!(
        writes_slice.get(write_fit + 1).map(String::as_str),
        Some(NOT_SET),
        "fit under WRITES should say not set: {writes_slice:?}"
    );
}

#[test]
fn scrolling_the_step_section_reveals_reads_and_writes() {
    let mut win = OpWindow::on_offline_protocol_folder("umap-step");
    win.select_made_by("project");
    let _ = wait_for_step_values(&mut win, |t| t.iter().any(|s| s == "VALUES"));

    let rail = win
        .app
        .region_rect(INSPECTOR_RAIL)
        .expect("inspector rail is drawn");
    win.run(vec![egui::Event::PointerMoved(rail.center())]);
    let mut saw_writes = false;
    for _ in 0..40 {
        win.run(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -48.0),
            modifiers: egui::Modifiers::default(),
            phase: egui::TouchPhase::Move,
        }]);
        if inspector_texts(&win).iter().any(|t| t == "WRITES") {
            saw_writes = true;
            break;
        }
    }
    assert!(
        saw_writes,
        "scrolling down inside the Step section should reveal WRITES: {:?}",
        inspector_texts(&win)
    );
}

#[test]
fn only_described_values_show() {
    let mut win = OpWindow::on_offline_protocol_folder("umap-step").with_height(TALL_VIEWPORT);
    let described = operation::describe_step(&runner(), win.dir(), "project")
        .expect("arc describes the project step");
    win.select_made_by("project");

    let texts = wait_for_step_values(&mut win, |t| t.iter().any(|s| s == "VALUES"));
    let values_at = pos_of(&texts, "VALUES");
    let reads_at = pos_of(&texts, "READS");
    let values_slice = &texts[values_at..reads_at];

    let expected_keys: Vec<&str> = described.values.iter().map(|v| v.key.as_str()).collect();
    let mut last = 0;
    for key in &expected_keys {
        let idx = pos_of(values_slice, key);
        assert!(idx >= last, "key {key:?} out of order in {values_slice:?}");
        last = idx;
    }

    // Roles (`input`, `columns`, `out`, `fit`) belong under Reads/Writes, never Values.
    for role in ["input", "columns", "out", "fit"] {
        assert!(
            !values_slice.iter().any(|t| t == role),
            "role {role:?} leaked into Values: {values_slice:?}"
        );
    }

    // The rendered StepValues held by the document carry the exact parameter keys arc described.
    let rendered_keys = match win.app.protocol_doc().step_values.as_ref() {
        Some(brightfield_shell::protocol::StepValuesView::Ready(v)) => {
            v.values.iter().map(|p| p.key.as_str()).collect::<Vec<_>>()
        }
        other => panic!("expected Ready step values, got {other:?}"),
    };
    assert_eq!(rendered_keys, expected_keys);
}

#[test]
fn before_its_input_is_written_the_bound_names_its_writer() {
    let mut win =
        OpWindow::on_offline_protocol_folder("umap-step-unbuilt").with_height(TALL_VIEWPORT);
    win.select_made_by("project");

    let note = known_once("write_input");
    let texts = wait_for_step_values(&mut win, |t| t.iter().any(|s| s == &note));

    assert!(
        texts.iter().any(|t| t == &note),
        "expected {note:?} in inspector texts: {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t == "47"),
        "unbuilt input should not draw a counted bound: {texts:?}"
    );
}

#[test]
fn a_value_past_its_bound_says_the_run_will_refuse_it() {
    let mut win = OpWindow::on_offline_protocol_folder_prepared("umap-step", |dir| {
        let manifest_path = dir.join("arcform.yaml");
        let text = std::fs::read_to_string(&manifest_path).expect("manifest reads");
        std::fs::write(&manifest_path, format!("{text}\n      neighbors: 48\n"))
            .expect("manifest writes");
    })
    .with_height(TALL_VIEWPORT);
    let described = operation::describe_step(&runner(), win.dir(), "project")
        .expect("arc describes the out-of-bound step");
    let refusal = described
        .values
        .iter()
        .find(|v| v.key == "neighbors")
        .and_then(|v| v.past_bound.clone())
        .expect("arc answers with a past_bound sentence for neighbors: 48");

    win.select_made_by("project");
    let texts = wait_for_step_values(&mut win, |t| t.iter().any(|s| s == &refusal));

    assert!(
        texts.iter().any(|t| t == &refusal),
        "expected arc's past-bound sentence {refusal:?} in {texts:?}"
    );
}

#[test]
fn a_sql_steps_section_is_unchanged() {
    // Give `write_input` a CREATE TABLE statement so the offline graph gives
    // it its own table node and step row in the spine.
    let mut win = OpWindow::on_offline_protocol_folder_prepared("umap-step", |dir| {
        let sql_path = dir.join("models/write_input.sql");
        std::fs::write(
            &sql_path,
            "CREATE OR REPLACE TABLE points AS\n\
             SELECT range AS id, CAST(range AS DOUBLE) AS x, CAST(range * 2 AS DOUBLE) AS y\n\
             FROM range(48);\n\
             COPY points TO 'build/in.parquet' (FORMAT parquet);\n",
        )
        .expect("model sql writes");
    })
    .with_height(TALL_VIEWPORT);
    win.select_made_by("write_input");
    win.settle();

    assert!(
        win.app.protocol_doc().step_values.is_none(),
        "a SQL step must not ask for operator step values"
    );
    let texts = inspector_texts(&win);
    assert!(
        texts.iter().any(|t| t == "write_input"),
        "expected SQL step name in Step section: {texts:?}"
    );
    for forbidden in ["VALUES", "Values", ASKING_STEP_VALUES] {
        assert!(
            !texts.iter().any(|t| t == forbidden),
            "SQL step should not draw {forbidden:?}: {texts:?}"
        );
    }
}

#[test]
fn an_operator_this_arc_does_not_know_shows_arcs_sentence() {
    // 1. Opening a manifest naming an unknown operator opens restricted naming
    //    the step and operator (with no load error banner and no panic).
    let bad_dir = tempfile::Builder::new()
        .prefix("bf-unknown-op-")
        .tempdir()
        .expect("temp dir");
    let bad_manifest = bad_dir.path().join("arcform.yaml");
    std::fs::write(
        &bad_manifest,
        "name: unknown_op\nengine: duckdb\nsteps:\n  - name: x\n    op: not_an_operator@1\n",
    )
    .expect("bad manifest writes");

    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()));
    let ctx = egui::Context::default();
    let draw_once = |app: &mut MeridianApp| {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };
    draw_once(&mut app);
    app.open_queue().push(OpenRequest::Path(bad_manifest));
    draw_once(&mut app);
    draw_once(&mut app);
    assert!(
        app.notifications().is_empty(),
        "opening a manifest with an unknown operator should open restricted, not raise a load banner: {:?}",
        app.notifications()
            .iter()
            .map(|n| (n.title.as_str(), n.body.as_deref()))
            .collect::<Vec<_>>()
    );
    let restricted = app
        .restricted()
        .expect("opening a manifest with an unknown operator should open restricted");
    let beyond = restricted
        .beyond
        .as_ref()
        .expect("the restricted Protocol should name the unknown-operator step");
    assert_eq!(
        beyond,
        &brightfield_shell::beyond_edition::BeyondEdition {
            step: "x".into(),
            reason: brightfield_shell::beyond_edition::Reason::UnknownOperator(
                "not_an_operator@1".into()
            ),
        }
    );
    assert!(beyond.wants_newer());
    assert!(!restricted.offers_trust());
    let said = restricted.said();
    assert!(
        said.contains("Step x uses the operator not_an_operator@1")
            && said.contains("which this Brightfield does not know")
            && said.contains("A newer Brightfield may run it."),
        "restricted sentence should name the step, operator, and a newer Brightfield: {said:?}"
    );

    // 2. When arc refuses a step describe for an already-open operator node,
    //    the Step section shows arc's refusal sentence beside the node's facts
    //    and does not panic.
    let mut win = OpWindow::on_offline_protocol_folder("umap-step").with_height(TALL_VIEWPORT);
    win.select_made_by("project");
    let _ = wait_for_step_values(&mut win, |t| t.iter().any(|s| s == "VALUES"));

    let manifest_path = win.dir().join("arcform.yaml");
    let edited = std::fs::read_to_string(&manifest_path)
        .expect("manifest reads")
        .replace("umap_project@1", "not_an_operator@1");
    std::fs::write(&manifest_path, edited).expect("edited manifest writes");

    let expected_err = operation::describe_step(&runner(), win.dir(), "project")
        .expect_err("arc refuses unknown operator");
    assert!(
        expected_err.contains("not_an_operator"),
        "expected unknown-operator refusal from arc, got {expected_err:?}"
    );
    let texts = wait_for_step_values(&mut win, |t| t.iter().any(|s| s == &expected_err));
    assert!(
        texts.iter().any(|t| t == "project"),
        "node's existing facts remain drawn: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == &expected_err),
        "expected arc's refusal sentence {expected_err:?} in {texts:?}"
    );
}

#[test]
fn an_edit_redraws_from_the_new_manifest() {
    let mut win = OpWindow::on_offline_protocol_folder("umap-step").with_height(TALL_VIEWPORT);
    win.select_made_by("project");

    let before = wait_for_step_values(&mut win, |t| t.iter().any(|s| s == "VALUES"));
    let before_slice = &before[pos_of(&before, "VALUES")..pos_of(&before, "READS")];
    assert_eq!(
        before_slice
            .iter()
            .filter(|t| t.as_str() == DEFAULT)
            .count(),
        2,
        "initially two defaults: {before_slice:?}"
    );
    assert_eq!(
        before_slice.iter().filter(|t| t.as_str() == SET).count(),
        1,
        "initially metric is set: {before_slice:?}"
    );

    // Drop `metric: cosine` from the manifest on disk so `metric` falls back to
    // its default (`euclidean`), then let the window notice and re-ask arc.
    let manifest_path = win.dir().join("arcform.yaml");
    let edited = std::fs::read_to_string(&manifest_path)
        .expect("manifest reads")
        .replace("      metric: cosine", "");
    std::fs::write(&manifest_path, edited).expect("edited manifest writes");

    let after = wait_for_step_values(&mut win, |t| {
        if let (Some(v), Some(r)) = (
            t.iter().position(|s| s == "VALUES"),
            t.iter().position(|s| s == "READS"),
        ) {
            t[v..r].iter().filter(|s| s.as_str() == DEFAULT).count() == 3
        } else {
            false
        }
    });
    let after_slice = &after[pos_of(&after, "VALUES")..pos_of(&after, "READS")];
    assert_eq!(
        after_slice.iter().filter(|t| t.as_str() == DEFAULT).count(),
        3,
        "metric should now show default: {after_slice:?}"
    );
    assert_eq!(
        after_slice.iter().filter(|t| t.as_str() == SET).count(),
        0,
        "no value is set now: {after_slice:?}"
    );
}
