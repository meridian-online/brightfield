//! `parse-xml` in the window: extract scalar text, multiple typed fields,
//! JSON, and well-formedness booleans from an XML column using pre-lock
//! `webbed` extension loading, keep on Enter, Save, and reopen.

use brightfield_shell::operation_ui::header::Gesture;
use brightfield_shell::operation_ui::parse_xml::XPATH_FIELD;
use brightfield_shell::operation_ui::HeaderPart;

use crate::support::operations::OpWindow;

const FIXTURE: &str = "with_nulls.csv";

fn write_xml_fixture(dir: &std::path::Path) {
    std::fs::write(
        dir.join(FIXTURE),
        "id,payload\n\
         1,\"<item><name>Alice</name><score>42</score></item>\"\n\
         2,\"<item><name>Bob</name><score>17</score></item>\"\n",
    )
    .expect("write XML fixture");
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
    win.cursor_on("payload");
    until_making(win, |win| win.press("ctrl-m"));
    win.settle_reads();
}

#[test]
fn parse_xml_extract_validate_and_to_json_preview_keep_save_and_reopen() {
    let mut win = OpWindow::on_copy_prepared(FIXTURE, write_xml_fixture);
    start_with_key(&mut win);
    let draft = win.making().expect("parse-xml draft");
    assert_eq!(draft.long_name, "parse-xml");
    assert_eq!(draft.value("column"), Some("payload"));
    assert_eq!(draft.value("xpath"), Some("/*"));
    assert_eq!(draft.value("into"), Some("payload_text"));

    // Default `/*` extracts live with pre-lock `webbed` loading.
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["id", "payload", "payload_text"]);

    // Narrow XPath to `//name` and check extracted values.
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new(XPATH_FIELD)));
    win.settle();
    win.key(egui::Key::Backspace);
    win.key(egui::Key::Backspace);
    win.type_text("//name");
    win.settle_reads();

    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "payload_text").as_deref(), Some("Alice"));
    assert_eq!(win.grid_cell(1, "payload_text").as_deref(), Some("Bob"));

    // Switch to multi-field mode and add a second field.
    win.click_text("multiple fields");
    win.click_text("+ Add field");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["id", "payload", "payload_text", "field"]
    );

    // Switch to `validate` mode: clears XPath/fields and previews booleans.
    win.click_text("validate");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["id", "payload", "payload_valid"]);
    assert_eq!(win.grid_cell(0, "payload_valid").as_deref(), Some("true"));

    // Switch to `to JSON` mode, keep on Enter, Save, and reopen.
    win.click_text("to JSON");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["id", "payload", "payload_json"]);
    assert!(
        win.grid_cell(0, "payload_json")
            .is_some_and(|v| v.contains("Alice")),
        "expected JSON containing Alice, got {:?}",
        win.grid_cell(0, "payload_json")
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "with_nulls_xml_payload");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records parse-xml");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s == "with_nulls_xml_payload"),
        "{:?}",
        win.manifest_steps()
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("with_nulls_xml_payload");
    reopened.wait_for_preview();
    assert_eq!(
        reopened.preview_columns(),
        vec!["id", "payload", "payload_json"]
    );
}

#[test]
fn parse_xml_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_prepared(FIXTURE, write_xml_fixture);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");
    win.key(egui::Key::Escape);
    win.settle();

    win.cursor_on("payload");
    until_making(&mut win, |win| win.palette("parse-xml"));
    let from_palette = win.making().expect("draft from palette");
    assert_eq!(from_palette, from_key);
    win.key(egui::Key::Escape);
    win.settle();

    win.cursor_on("payload");
    until_making(&mut win, |win| {
        win.header("payload", HeaderPart::Menu, Gesture::Secondary);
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
            .find(|(text, _)| text.contains("Parse XML values"))
            .map(|(_, rect)| *rect)
            .expect("scrolled menu shows Parse XML values");
        assert!(
            bottom_rect.bottom() <= 900.0,
            "scrolled bottom header-menu item must sit within the 900pt viewport: {bottom_rect:?}"
        );
        win.click_text("Parse XML values");
    });
    let from_menu = win.making().expect("draft from header menu");
    assert_eq!(from_menu, from_key);
}
