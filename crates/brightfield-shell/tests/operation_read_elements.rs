//! `read-elements` in the window: start from the command palette, preview rows
//! extracted by XPath from local HTML and namespaced XML files with the
//! `webbed` extension loaded pre-lock, edit columns, confirm HTML clears
//! XML namespaces, keep on Enter, Save, reopen, and Run.

use brightfield_shell::operation_ui::read_elements::{set_format, PATH_FIELD, ROWS_FIELD};

use crate::support::operations::OpWindow;

const WITH_NULLS: &str = "with_nulls.csv";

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

fn start_from_palette(win: &mut OpWindow) {
    win.cursor_on("city");
    until_making(win, |win| win.palette("read-elements"));
    win.settle_reads();
}

fn focus(win: &mut OpWindow, id: &str) {
    win.ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
    win.settle();
}

fn leave(win: &mut OpWindow, id: &str) {
    win.ctx.memory_mut(|m| m.surrender_focus(egui::Id::new(id)));
    win.settle();
}

#[test]
fn read_elements_html_previews_keeps_saves_reopens_and_runs() {
    let html = r#"<!doctype html>
<html>
  <body>
    <table id="prices">
      <tr><td>Apple</td><td>3.50</td></tr>
      <tr><td>Pear</td><td>4.25</td></tr>
    </table>
  </body>
</html>
"#;
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join("prices.html"), html).expect("prices.html writes");
    });

    start_from_palette(&mut win);
    let draft = win.making().expect("read-elements draft");
    assert_eq!(draft.long_name, "read-elements");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("format"), Some("html"));

    // With no path the step is not kept, and Enter says what arc needs.
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty());
    assert_eq!(win.said().as_deref(), Some("read-elements needs path"));

    // Fill path, rows XPath, and two typed fields; verify live preview.
    focus(&mut win, PATH_FIELD);
    win.type_text("prices.html");
    {
        let making = win.app.chart_doc_mut().making_mut().expect("making");
        making
            .draft
            .set("rows", "//table[@id='prices']//tr".to_string());
        making.draft.set(
            "fields",
            r#"[{"name":"item","path":"td[1]"},{"name":"price","path":"td[2]","type":"DOUBLE"}]"#
                .to_string(),
        );
    }
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    let columns = win.grid_columns();
    assert_eq!(columns, vec!["item".to_string(), "price".to_string()]);
    assert_eq!(win.grid_cell(0, "item"), Some("Apple".to_string()));
    assert_eq!(win.grid_cell(1, "item"), Some("Pear".to_string()));
    assert_eq!(win.grid_cell(2, "item"), None);

    leave(&mut win, PATH_FIELD);
    leave(&mut win, ROWS_FIELD);
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_elements");

    win.save().expect("save records read-elements");
    assert!(
        win.manifest_steps().iter().any(|s| s == "table_elements"),
        "{:?}",
        win.manifest_steps()
    );
    let model = win.model_of("table_elements");
    assert!(model.starts_with("-- generated: read-elements"), "{model}");
    assert!(model.contains("LOAD webbed;"), "{model}");
    assert!(model.contains("read_text('prices.html')"), "{model}");

    let mut reopened = win.reopen();
    reopened.show_grid_of("table_elements");
    reopened.wait_for_preview();
    assert_eq!(reopened.preview_columns(), columns);

    reopened.run_to_end();
    assert_eq!(
        reopened.db_text("SELECT item || ':' || price::VARCHAR FROM table_elements ORDER BY item"),
        ["Apple:3.5", "Pear:4.25"],
        "{}",
        reopened.banners()
    );
}

#[test]
fn read_elements_xml_with_namespaces_clears_on_html_and_runs() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<catalog xmlns="https://example.org/cat">
  <item sku="A1"><title>Compass</title></item>
  <item sku="B2"><title>Lantern</title></item>
</catalog>
"#;
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join("catalog.xml"), xml).expect("catalog.xml writes");
    });

    start_from_palette(&mut win);
    {
        let making = win.app.chart_doc_mut().making_mut().expect("making");
        making.draft.set("path", "catalog.xml".to_string());
        set_format(&mut making.draft, "xml");
        making.draft.set("rows", "//ns:item".to_string());
        making.draft.set(
            "fields",
            r#"[{"name":"sku","path":"@sku"},{"name":"title","path":"ns:title"}]"#.to_string(),
        );
        making.draft.set(
            "namespaces",
            r#"[{"prefix":"ns","uri":"https://example.org/cat"}]"#.to_string(),
        );
    }
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["sku".to_string(), "title".to_string()]
    );
    assert_eq!(win.grid_cell(0, "sku"), Some("A1".to_string()));
    assert_eq!(win.grid_cell(0, "title"), Some("Compass".to_string()));
    assert_eq!(win.grid_cell(1, "sku"), Some("B2".to_string()));
    assert_eq!(win.grid_cell(1, "title"), Some("Lantern".to_string()));

    // Switching to HTML clears XML namespaces; switching back and restoring keeps XML valid.
    let html_chip = win
        .text_rects
        .iter()
        .find(|(t, _)| t == "HTML")
        .expect("HTML format chip rendered")
        .1
        .center();
    win.click(html_chip);
    assert_eq!(
        win.making()
            .and_then(|d| d.value("namespaces").map(str::to_owned)),
        Some(String::new())
    );
    let xml_chip = win
        .text_rects
        .iter()
        .find(|(t, _)| t == "XML")
        .expect("XML format chip rendered")
        .1
        .center();
    win.click(xml_chip);
    {
        let making = win.app.chart_doc_mut().making_mut().expect("making");
        making.draft.set(
            "namespaces",
            r#"[{"prefix":"ns","uri":"https://example.org/cat"}]"#.to_string(),
        );
    }
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    leave(&mut win, PATH_FIELD);
    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());

    win.save().expect("save records xml read-elements");
    let mut reopened = win.reopen();
    reopened.run_to_end();
    assert_eq!(
        reopened.db_text("SELECT sku || ':' || title FROM table_elements ORDER BY sku"),
        ["A1:Compass", "B2:Lantern"],
        "{}",
        reopened.banners()
    );
}
