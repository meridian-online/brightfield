//! **Leaving an edited draft asks first.** A draft a cell was picked on, or a
//! column put on, is unsaved work, and every way out of it asks the close
//! question: moving to another node, opening another chart and closing the
//! window. Save writes the draft to its own file and then goes; not saving
//! keeps it as a version, drops it, and goes; Keep editing stays on it. A draft
//! nothing was done to is not unsaved work, and is left without asking.

#[path = "support/scenes.rs"]
mod scenes;

use brightfield_shell::overlays::{AskedBefore, CloseAnswer};
use brightfield_shell::window::{CanvasHolds, Leaving};

/// The overlay's name for the close question.
const QUESTION: &str = "close-question";

const PLOT_OVER_PRICES: &str =
    "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n";

fn opened() -> String {
    scenes::TWO_TABLES_OPENED.to_string()
}

fn bands() -> String {
    scenes::TWO_TABLES_BANDS.to_string()
}

/// A window over the two tables, with `files` in its folder, and a draft over
/// the opened table whose first cell was picked. Answers the draft's name.
fn edited_draft(stem: &str, files: &[(&str, &str)]) -> (scenes::Window, String) {
    let mut win = scenes::two_tables(stem, files);
    win.press("cmd-alt-n");
    let ctx = win.ctx.clone();
    assert!(
        win.app.pick_suggestion(&ctx, 0),
        "the first cell was not picked"
    );
    win.settle();
    let name = win.app.draft().expect("a draft").name.clone();
    assert!(win.app.has_unsaved_work(), "a picked draft is not unsaved");
    (win, name)
}

/// The folder of the Protocol the window holds.
fn folder(win: &scenes::Window) -> std::path::PathBuf {
    win.app
        .protocol_model()
        .source()
        .map(|s| s.dir.clone())
        .expect("a folder")
}

fn answer(win: &mut scenes::Window, with: CloseAnswer) {
    let ctx = win.ctx.clone();
    win.app.answer_close_question(&ctx, with);
    for _ in 0..3 {
        win.settle();
    }
}

/// Click the second table's grid, which moves the window to it.
fn move_to_bands(win: &mut scenes::Window) {
    scenes::click_grid_under(win, "price_bands");
    win.settle();
}

#[test]
fn moving_to_another_node_with_an_edited_draft_asks() {
    let (mut win, name) = edited_draft("moveasks", &[]);
    move_to_bands(&mut win);
    assert_eq!(win.app.open_overlay(), Some(QUESTION), "{}", win.said());
    let question = win.app.close_question().expect("the question");
    assert_eq!(question.before, AskedBefore::MovingNode);
    assert_eq!(question.chart_edits, 1, "{:?}", question.edits);
    assert!(question.file.contains(&name), "{}", question.file);
    assert_eq!(win.app.protocol_model().table(), Some(&opened()));
    assert!(win.app.draft().is_some_and(|d| d.picked));
}

/// The folder of the two tables as a Save leaves it once a SQL step was
/// recorded after the load: its manifest names both steps, so a Save's fresh
/// read of it keeps the second table a node of the Protocol.
const RECORDED: [(&str, &str); 3] = [
    (
        "arcform.yaml",
        "name: prices\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
         sql: models/load.sql\n    \
         depends_on:\n      \
         - './prices.csv'\n    \
         produces:\n      \
         - prices\n  \
         - name: price_bands\n    \
         sql: models/price_bands.sql\n    \
         produces:\n      \
         - price_bands\n",
    ),
    (
        "models/load.sql",
        "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
    ),
    (
        "models/price_bands.sql",
        "CREATE OR REPLACE TABLE \"price_bands\" AS\nSELECT 'low' AS band, 7001 AS total\n",
    ),
];

#[test]
fn save_and_move_writes_the_draft_then_moves() {
    let (mut win, name) = edited_draft("saveandmove", &RECORDED);
    let dir = folder(&win);
    move_to_bands(&mut win);
    answer(&mut win, CloseAnswer::SaveAndClose);
    assert!(
        dir.join("charts").join(format!("{name}.yaml")).is_file(),
        "the draft was not written: {}",
        win.said()
    );
    assert_eq!(
        win.app.protocol_model().table(),
        Some(&bands()),
        "{} | canvas {:?}",
        win.said(),
        win.app.canvas_holds()
    );
    assert!(win.app.draft().is_none(), "the draft stayed");
    assert!(!win.app.has_unsaved_work());
    assert_eq!(win.app.open_overlay(), None);
}

#[test]
fn move_without_saving_discards_the_draft_and_writes_nothing() {
    let (mut win, name) = edited_draft("movenosave", &[]);
    let dir = folder(&win);
    move_to_bands(&mut win);
    answer(&mut win, CloseAnswer::CloseWithoutSaving);
    assert!(
        !dir.join("charts").join(format!("{name}.yaml")).exists(),
        "the draft was written"
    );
    let written: Vec<_> = std::fs::read_dir(dir.join("charts"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert!(written.is_empty(), "written in charts/: {written:?}");
    assert_eq!(
        win.app.protocol_model().table(),
        Some(&bands()),
        "{}",
        win.said()
    );
    assert!(win.app.draft().is_none(), "the draft stayed");
    assert!(!win.app.has_unsaved_work(), "the draft's work stayed");
}

#[test]
fn keep_editing_stays_on_the_draft() {
    let (mut win, _) = edited_draft("keepediting", &[]);
    move_to_bands(&mut win);
    assert_eq!(win.app.open_overlay(), Some(QUESTION));
    answer(&mut win, CloseAnswer::KeepEditing);
    assert_eq!(win.app.open_overlay(), None, "the question asked again");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Draft { table: opened() }
    );
    assert_eq!(win.app.protocol_model().table(), Some(&opened()));
    assert!(win.app.draft().is_some_and(|d| d.picked));
}

#[test]
fn opening_another_chart_with_an_edited_draft_asks() {
    let (mut win, _) = edited_draft("openasks", &[("charts/a.yaml", PLOT_OVER_PRICES)]);
    let proto = win.app.protocol_model().protocol.clone();
    let chart = format!("chart.{proto}.a");
    // The draft's own table's grid keeps the draft, and Chart there asks which.
    win.press("cmd-alt-g");
    assert!(win.app.draft().is_some_and(|d| d.picked));
    win.press("cmd-alt-c");
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    let at = win
        .app
        .which_chart_choices()
        .and_then(|rows| rows.iter().position(|r| r == "a · chart"))
        .expect("the sheet offers a");
    for _ in 0..at {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(win.app.open_overlay(), Some(QUESTION), "{}", win.said());
    assert!(win.app.draft().is_some_and(|d| d.picked));

    answer(&mut win, CloseAnswer::CloseWithoutSaving);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart.clone(),
            table: opened(),
        },
        "{}",
        win.said()
    );
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart));
    assert!(win.app.draft().is_none());
}

#[test]
fn opening_the_tables_own_dashboard_over_an_edited_draft_asks() {
    let (mut win, _) = edited_draft("pageasks", &[("charts/a.yaml", PLOT_OVER_PRICES)]);
    win.press("cmd-alt-g");
    win.press("cmd-alt-c");
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    assert_eq!(
        win.app
            .which_chart_choices()
            .and_then(|rows| rows.first().cloned()),
        Some("prices · dashboard".to_string())
    );
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(win.app.open_overlay(), Some(QUESTION), "{}", win.said());
    assert!(win.app.draft().is_some_and(|d| d.picked));

    answer(&mut win, CloseAnswer::CloseWithoutSaving);
    let page = brightfield_protocol::graph::generated_dashboard_id(&opened());
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: page,
            table: opened(),
        },
        "{}",
        win.said()
    );
    assert!(win.app.draft().is_none());
}

#[test]
fn closing_the_window_with_an_edited_draft_asks() {
    let (mut win, _) = edited_draft("closeasks", &[]);
    let ctx = win.ctx.clone();
    win.app.leave(&ctx, Leaving::Close);
    win.settle();
    assert_eq!(win.app.open_overlay(), Some(QUESTION));
    let question = win.app.close_question().expect("the question");
    assert_eq!(question.before, AskedBefore::Leaving);
    assert_eq!(question.chart_edits, 1, "{:?}", question.edits);
}

#[test]
fn an_untouched_draft_moves_without_asking() {
    let mut win = scenes::two_tables("untouched", &[]);
    win.press("cmd-alt-n");
    assert!(win.app.draft().is_some_and(|d| !d.picked));
    assert!(!win.app.has_unsaved_work());
    move_to_bands(&mut win);
    assert_eq!(win.app.open_overlay(), None, "an untouched draft asked");
    assert_eq!(
        win.app.protocol_model().table(),
        Some(&bands()),
        "{}",
        win.said()
    );
    assert!(win.app.draft().is_none());
}

/// Closing an edited draft's place asks first, and Save writes the draft and
/// closes the place.
#[test]
fn saving_from_a_closed_drafts_place_writes_it_and_closes_the_place() {
    let (mut win, name) = edited_draft("closeplace", &[]);
    let dir = folder(&win);
    win.press("cmd-w");
    assert_eq!(win.app.open_overlay(), Some(QUESTION), "{}", win.said());
    answer(&mut win, CloseAnswer::SaveAndClose);
    assert!(
        dir.join("charts").join(format!("{name}.yaml")).is_file(),
        "the draft was not written: {}",
        win.said()
    );
    assert!(win.app.draft().is_none(), "the draft stayed");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: brightfield_protocol::graph::generated_dashboard_id(&opened()),
            table: opened(),
        },
        "the place before the draft's is not shown"
    );
    assert!(
        !win.app
            .places_drawn()
            .iter()
            .any(|p| p.label.contains("prices_binned")),
        "the draft's place stayed: {:?}",
        win.app
            .places_drawn()
            .iter()
            .map(|p| p.label.clone())
            .collect::<Vec<_>>()
    );
    assert!(!win.app.has_unsaved_work());
}
