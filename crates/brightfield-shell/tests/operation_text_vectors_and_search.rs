//! End-to-end window tests for the four text vector, classification, and
//! full-text search operations: `embed-text`, `train-text-classifier`,
//! `classify-text` (both typed categories and trained model table), and
//! `search-text`.
//!
//! Each form is found from the palette by arc's words, previewed live, kept on
//! Enter, saved through arc, reopened cleanly, and run through `arc` to verify
//! its output table in the Protocol's DuckDB database.

use std::time::{Duration, Instant};

use brightfield_shell::operation_ui::classify_text::CATEGORIES_FIELD;
use brightfield_shell::operation_ui::embed_text::MODEL_COLUMN_FIELD;
use brightfield_shell::operation_ui::search_text::QUERY_FIELD;

use crate::support::operations::OpWindow;

const FIXTURE: &str = "articles.csv";

const ARTICLES: &str = "id,topic,body\n\
     1,sport,\"Football stadium goals and championship tournament victory\"\n\
     2,sport,\"Basketball league playoffs and tennis court match\"\n\
     3,finance,\"Central bank interest rates inflation and bond markets\"\n\
     4,finance,\"Quarterly earnings revenue growth and stock dividend\"\n\
     5,climate,\"Renewable solar energy reduces carbon emissions and climate warming\"\n";

fn articles() -> OpWindow {
    OpWindow::on_inline_csv_prepared(FIXTURE, ARTICLES, |_| {}).with_height(1200.0)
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

fn run_protocol_until_step(win: &mut OpWindow, step_name: &str) {
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "Run is taken");
    let start = Instant::now();
    while win.app.run_in_progress() || !win.step_ran(step_name) {
        assert!(
            start.elapsed() < Duration::from_secs(180),
            "the run did not finish for {step_name}: {:?}",
            win.banners()
        );
        std::thread::sleep(Duration::from_millis(25));
        win.run(Vec::new());
    }
}

fn open_db(win: &OpWindow) -> duckdb::Connection {
    let manifest = arc::spec::Manifest::load(win.dir()).expect("the manifest loads");
    let db = manifest
        .db_path(win.dir())
        .expect("the manifest names a database");
    duckdb::Connection::open(&db).expect("the Protocol's database opens")
}

fn focus_and_type(win: &mut OpWindow, field_id: &str, text: &str) {
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new(field_id)));
    win.settle();
    win.type_text(text);
    win.settle_reads();
}

#[test]
fn embed_text_is_found_previewed_kept_saved_reopened_and_run() {
    let mut win = articles();
    win.cursor_on("body");
    until_making(&mut win, |win| win.palette("Semantic embeddings"));
    win.settle_reads();

    let draft = win.making().expect("embed-text draft");
    assert_eq!(draft.long_name, "embed-text");
    assert_eq!(draft.value("column"), Some("body"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["id", "topic", "body", "embedding"]);

    // Optional model_column records the embedding model id beside the vector.
    focus_and_type(&mut win, MODEL_COLUMN_FIELD, "embed_model");
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["id", "topic", "body", "embedding", "embed_model"]
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "articles_embedded_body");
    assert_eq!(win.snapshot(), before, "keeping writes no file");

    win.save().expect("save records embed-text");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s == "articles_embedded_body"),
        "{:?}",
        win.manifest_steps()
    );
    let model = win.model_of("articles_embedded_body");
    assert!(model.contains("subtoken_embed("), "{model}");

    let mut reopened = win.reopen();
    reopened.show_grid_of("articles_embedded_body");
    reopened.wait_for_preview();
    assert_eq!(
        reopened.preview_columns(),
        vec!["id", "topic", "body", "embedding", "embed_model"]
    );

    run_protocol_until_step(&mut reopened, "articles_embedded_body");
    let conn = open_db(&reopened);
    let (count, dims, model_id): (i64, i64, String) = conn
        .query_row(
            "SELECT count(*), min(len(embedding)), min(embed_model) FROM articles_embedded_body",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .expect("query embedded table");
    assert_eq!(count, 5);
    assert_eq!(dims, 256);
    assert!(!model_id.is_empty());
}

#[test]
fn classify_text_with_categories_is_found_previewed_kept_saved_reopened_and_run() {
    let mut win = articles();
    win.cursor_on("body");
    until_making(&mut win, |win| win.palette("Zero-shot classification"));
    win.settle_reads();

    let draft = win.making().expect("classify-text draft");
    assert_eq!(draft.long_name, "classify-text");
    assert_eq!(draft.value("column"), Some("body"));

    // Type two descriptive category names and verify live classification preview.
    focus_and_type(
        &mut win,
        CATEGORIES_FIELD,
        "sport and games, finance and markets",
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["id", "topic", "body", "category", "score"]
    );
    assert_eq!(
        win.grid_cell(0, "category").as_deref(),
        Some("sport and games")
    );
    assert_eq!(
        win.grid_cell(2, "category").as_deref(),
        Some("finance and markets")
    );

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "articles_classified_body");

    win.save().expect("save records classify-text");
    let mut reopened = win.reopen();
    reopened.show_grid_of("articles_classified_body");
    reopened.wait_for_preview();
    assert_eq!(
        reopened.preview_columns(),
        vec!["id", "topic", "body", "category", "score"]
    );

    run_protocol_until_step(&mut reopened, "articles_classified_body");
    let conn = open_db(&reopened);
    let rows: Vec<(i64, String)> = conn
        .prepare("SELECT id, category FROM articles_classified_body WHERE id IN (1, 3) ORDER BY id")
        .expect("prepare")
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .expect("query")
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        rows,
        vec![
            (1, "sport and games".to_string()),
            (3, "finance and markets".to_string()),
        ]
    );
}

#[test]
fn train_text_classifier_and_classify_with_model_end_to_end() {
    let mut win = articles();
    win.cursor_on("body");
    until_making(&mut win, |win| win.palette("Train a text classifier"));
    win.settle_reads();

    let draft = win.making().expect("train-text-classifier draft");
    assert_eq!(draft.long_name, "train-text-classifier");
    assert_eq!(draft.value("column"), Some("body"));
    assert_eq!(draft.value("label_column"), Some("topic"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["label", "examples", "centroid", "model_id"]
    );

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "articles_classifier_topic");

    win.save().expect("save records train-text-classifier");
    run_protocol_until_step(&mut win, "articles_classifier_topic");

    let conn = open_db(&win);
    let labels: Vec<String> = conn
        .prepare("SELECT label FROM articles_classifier_topic ORDER BY label")
        .expect("prepare")
        .query_map([], |r| r.get(0))
        .expect("query")
        .map(Result::unwrap)
        .collect();
    assert_eq!(labels, vec!["climate", "finance", "sport"]);
    drop(conn);

    // Reopen on the articles table, start Classify text, switch to Trained model,
    // keep, save, reopen, and run through arc.
    let mut reopened = win.reopen().with_height(1200.0);
    reopened.show_grid_of("articles");
    reopened.settle();
    reopened.cursor_on("body");
    until_making(&mut reopened, |win| win.palette("Classify text"));
    reopened.settle_reads();

    reopened.click_text("Trained model");
    reopened.settle_reads();
    let draft = reopened.making().expect("classify-text model draft");
    assert_eq!(
        draft.reads,
        vec![("model".to_string(), "articles_classifier_topic".to_string())]
    );
    assert!(
        draft
            .value("categories")
            .is_none_or(|v| v.trim().is_empty()),
        "switching to Trained model clears categories"
    );
    assert!(!reopened.grid_faded(), "{:?}", reopened.said());
    assert_eq!(
        reopened.grid_columns(),
        vec!["id", "topic", "body", "category", "score"]
    );
    assert_eq!(reopened.grid_cell(0, "category").as_deref(), Some("sport"));
    assert_eq!(
        reopened.grid_cell(2, "category").as_deref(),
        Some("finance")
    );
    assert_eq!(
        reopened.grid_cell(4, "category").as_deref(),
        Some("climate")
    );

    reopened.key(egui::Key::Enter);
    reopened.save().expect("save records model classify-text");
    run_protocol_until_step(&mut reopened, "articles_classified_body");

    let conn = open_db(&reopened);
    let accuracy_matches: i64 = conn
        .query_row(
            "SELECT count(*) FROM articles_classified_body WHERE category = topic",
            [],
            |r| r.get(0),
        )
        .expect("query classified table");
    assert_eq!(accuracy_matches, 5);
}

#[test]
fn search_text_is_found_previewed_kept_saved_reopened_and_run() {
    let mut win = articles();
    win.cursor_on("body");
    until_making(&mut win, |win| win.palette("BM25"));
    win.settle_reads();

    let draft = win.making().expect("search-text draft");
    assert_eq!(draft.long_name, "search-text");
    assert_eq!(draft.value("columns"), Some("body"));
    assert_eq!(draft.value("query"), None);

    // Type a search query and verify BM25 ranked preview.
    focus_and_type(&mut win, QUERY_FIELD, "carbon emissions climate");
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["id", "topic", "body", "score"]);
    assert_eq!(win.grid_cell(0, "topic").as_deref(), Some("climate"));

    // Toggle Require every word and verify the matching row stays.
    win.click_text("Require every word (match all)");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.making()
            .and_then(|d| d.value("match_all").map(str::to_string))
            .as_deref(),
        Some("true")
    );
    assert_eq!(win.grid_cell(0, "topic").as_deref(), Some("climate"));

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "articles_searched");
    assert_eq!(win.snapshot(), before, "keeping writes no file");

    win.save().expect("save records search-text");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s == "articles_searched"),
        "{:?}",
        win.manifest_steps()
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("articles_searched");
    reopened.wait_for_preview();
    assert_eq!(
        reopened.preview_columns(),
        vec!["id", "topic", "body", "score"]
    );

    run_protocol_until_step(&mut reopened, "articles_searched");
    let conn = open_db(&reopened);
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM articles_searched ORDER BY score DESC")
        .expect("prepare")
        .query_map([], |r| r.get(0))
        .expect("query")
        .map(Result::unwrap)
        .collect();
    assert_eq!(ids, vec![5]);
}

#[test]
fn classify_text_reopens_in_category_mode_after_cancelling_model_mode() {
    let mut win = articles();
    win.cursor_on("body");
    until_making(&mut win, |win| win.palette("Classify text"));
    win.settle_reads();

    // Switch to Trained model mode (with no other table yet), then cancel with Esc.
    win.click_text("Trained model");
    win.settle();
    assert!(
        win.ctx
            .read_response(egui::Id::new(CATEGORIES_FIELD))
            .is_none(),
        "categories field is hidden in Trained model mode"
    );
    win.key(egui::Key::Escape);
    win.settle();
    assert!(win.making().is_none(), "Esc closes the draft");

    // Reopen Classify text: it must start fresh in Category names mode with the
    // categories field visible, not stuck in Trained model mode.
    win.cursor_on("body");
    until_making(&mut win, |win| win.palette("Classify text"));
    win.settle_reads();
    assert!(
        win.ctx
            .read_response(egui::Id::new(CATEGORIES_FIELD))
            .is_some(),
        "a fresh Classify text form must open in Category names mode"
    );
}

#[test]
fn classify_text_ranks_classifier_step_ahead_of_earlier_non_model_step() {
    let mut win = articles();

    // First keep and save a non-model step (`articles_embedded_body`) ahead of
    // the classifier step so the classifier is not the first other table.
    win.cursor_on("body");
    until_making(&mut win, |win| win.palette("Turn text into vectors"));
    win.settle_reads();
    win.key(egui::Key::Enter);

    // Return to `articles` and keep a `train-text-classifier` step after it.
    win.show_grid_of("articles");
    win.settle();
    win.cursor_on("body");
    until_making(&mut win, |win| win.palette("Train a text classifier"));
    win.settle_reads();
    win.key(egui::Key::Enter);
    win.save().expect("save both steps");

    // Reopen on `articles`, start Classify text, and click Trained model: it
    // must rank and preselect `articles_classifier_topic` ahead of
    // `articles_embedded_body` and preview cleanly.
    let mut reopened = win.reopen().with_height(1200.0);
    reopened.show_grid_of("articles");
    reopened.settle();
    reopened.cursor_on("body");
    until_making(&mut reopened, |win| win.palette("Classify text"));
    reopened.settle_reads();

    reopened.click_text("Trained model");
    reopened.settle_reads();
    let draft = reopened.making().expect("classify-text model draft");
    assert_eq!(
        draft.reads,
        vec![("model".to_string(), "articles_classifier_topic".to_string())],
        "classifier step must rank ahead of earlier non-model steps"
    );
    assert!(!reopened.grid_faded(), "{:?}", reopened.said());
    assert_eq!(reopened.grid_cell(0, "category").as_deref(), Some("sport"));
}
