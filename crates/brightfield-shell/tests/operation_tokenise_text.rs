//! `tokenise-text` in the window: split text into word tokens or n-grams,
//! compute TF-IDF weights, and stem words with Snowball via pre-lock `fts`
//! extension loading, keep on Enter, Save, and reopen.

use brightfield_shell::operation_ui::header::Gesture;
use brightfield_shell::operation_ui::HeaderPart;

use crate::support::operations::OpWindow;

const FIXTURE: &str = "with_nulls.csv";

fn write_text_fixture(dir: &std::path::Path) {
    std::fs::write(
        dir.join(FIXTURE),
        "doc_id,body\n\
         1,\"Running fast dogs\"\n\
         2,\"Fast cats jumped\"\n",
    )
    .expect("write text fixture");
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
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

fn start_with_key(win: &mut OpWindow) {
    win.cursor_on("body");
    until_making(win, |win| win.press("ctrl-l"));
    win.settle_reads();
}

#[test]
fn tokenise_text_whitespace_ngrams_and_tfidf_preview_keep_save_and_reopen() {
    let mut win = OpWindow::on_copy_prepared(FIXTURE, write_text_fixture);
    start_with_key(&mut win);
    let draft = win.making().expect("tokenise-text draft");
    assert_eq!(draft.long_name, "tokenise-text");
    assert_eq!(draft.value("column"), Some("body"));

    // Switch to built-in `whitespace` tokeniser (zero extensions required).
    win.click_text("whitespace");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["doc_id", "body", "position", "token"]
    );
    assert_eq!(win.grid_cell(0, "token").as_deref(), Some("running"));

    // Switch to `n-grams` (default n = 2) and verify bigrams preview.
    win.click_text("n-grams");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "token").as_deref(), Some("running fast"));

    // Switch to `TF-IDF` and verify document id + metric columns preview.
    win.click_text("TF-IDF");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["doc_id", "token", "term_count", "tf", "df", "idf", "tfidf"]
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "with_nulls_tokenised_body");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records tokenise-text");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s == "with_nulls_tokenised_body"),
        "{:?}",
        win.manifest_steps()
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("with_nulls_tokenised_body");
    reopened.wait_for_preview();
    assert_eq!(
        reopened.preview_columns(),
        vec!["doc_id", "token", "term_count", "tf", "df", "idf", "tfidf"]
    );
}

#[test]
fn tokenise_text_standard_and_stem_preview_with_fts_and_save() {
    let mut win = OpWindow::on_copy_prepared(FIXTURE, write_text_fixture);
    start_with_key(&mut win);

    // Default `standard` tokeniser loads `fts` pre-lock and previews tokens.
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["doc_id", "body", "position", "token"]
    );
    assert_eq!(win.grid_cell(0, "token").as_deref(), Some("running"));

    // Switch to `stem` mode: seeds `english` Snowball stemmer and `body_stem`.
    win.click_text("stem");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["doc_id", "body", "body_stem"]);
    assert_eq!(
        win.grid_cell(0, "body_stem").as_deref(),
        Some("running fast dog")
    );

    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
    win.save().expect("save records stem tokenise-text");

    let mut reopened = win.reopen();
    reopened.show_grid_of("with_nulls_tokenised_body");
    reopened.wait_for_preview();
    assert_eq!(
        reopened.preview_columns(),
        vec!["doc_id", "body", "body_stem"]
    );
}

#[test]
fn tokenise_text_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_prepared(FIXTURE, write_text_fixture);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");
    win.key(egui::Key::Escape);
    win.settle();

    win.cursor_on("body");
    until_making(&mut win, |win| win.palette("tokenise-text"));
    let from_palette = win.making().expect("draft from palette");
    assert_eq!(from_palette, from_key);
    win.key(egui::Key::Escape);
    win.settle();

    win.cursor_on("body");
    until_making(&mut win, |win| {
        win.header("body", HeaderPart::Menu, Gesture::Secondary);
        if let Some(menu_pos) = win
            .text_rects
            .iter()
            .find(|(text, _)| text.contains("Hide a column"))
            .map(|(_, rect)| rect.center())
        {
            win.run(vec![egui::Event::PointerMoved(menu_pos)]);
            win.run(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -2400.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            }]);
            win.settle();
        }
        let bottom_rect = win
            .text_rects
            .iter()
            .rev()
            .find(|(text, _)| text.contains("Tokenise text"))
            .map(|(_, rect)| *rect)
            .expect("scrolled menu shows Tokenise text");
        assert!(
            bottom_rect.bottom() <= 900.0,
            "scrolled bottom header-menu item must sit within the 900pt viewport: {bottom_rect:?}"
        );
        win.click_text("Tokenise text");
    });
    let from_menu = win.making().expect("draft from header menu");
    assert_eq!(from_menu, from_key);
}
