//! `write-delimited` in the window: custom delimited dialect options,
//! `fixed_width` mode switching with padded `line` preview, and `partition_by`
//! local folder exports.

use std::time::Duration;

use brightfield_shell::protocol::SinkOutputTarget;

use crate::support::operations::OpWindow;

const ORDERS_CSV: &str = "id,region,note\n1,north,ok\n2,south,\n3,north,hi\n";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn start_from_palette(win: &mut OpWindow) {
    for _ in 0..600 {
        win.palette("write-delimited");
        if win.app.open_overlay() == Some("destination") {
            win.key(egui::Key::Enter);
            win.settle_reads();
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("destination modal never opened for write-delimited");
}

#[test]
fn write_delimited_custom_dialect_keeps_saves_and_runs() {
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    win.cursor_on("region");
    start_from_palette(&mut win);

    {
        let making = win.app.chart_doc_mut().making_mut().expect("draft open");
        making.draft.set("delimiter", ";".to_string());
        making.draft.set("header", "false".to_string());
        making.draft.set("quote_all", "true".to_string());
        making.draft.set("null_text", "NA".to_string());
    }
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(!win.dir().join("exports").exists());

    win.key(egui::Key::Enter);
    win.settle();
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "orders_delimited");

    win.save().expect("save records write-delimited");
    let model = win.model_of("orders_delimited");
    assert!(model.contains("HEADER false"), "{model}");
    assert!(model.contains("DELIMITER ';'"), "{model}");
    assert!(model.contains("NULLSTR 'NA'"), "{model}");
    assert!(model.contains("FORCE_QUOTE *"), "{model}");

    win.run_to_end();
    let written = std::fs::read_to_string(win.dir().join("exports/orders.csv"))
        .expect("Run wrote exports/orders.csv");
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines.len(), 3, "{written}");
    assert_eq!(lines[0], "\"1\";\"north\";\"ok\"");
    assert_eq!(lines[1], "\"2\";\"south\";NA");
    assert_eq!(lines[2], "\"3\";\"north\";\"hi\"");
}

#[test]
fn write_delimited_fixed_width_mode_clears_delimited_args_previews_lines_and_runs() {
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    win.cursor_on("region");
    start_from_palette(&mut win);

    {
        let making = win.app.chart_doc_mut().making_mut().expect("draft open");
        making.draft.set("delimiter", ";".to_string());
        making.draft.set("header", "false".to_string());
    }
    win.settle_reads();

    win.click_text("fixed width");
    win.settle_reads();

    let draft = win.making().expect("draft stays open");
    assert_eq!(draft.value("mode"), Some("fixed_width"));
    assert_eq!(draft.value("delimiter"), Some(""));
    assert_eq!(draft.value("header"), Some(""));
    assert!(
        draft
            .value("fields")
            .is_some_and(|f| f.contains("\"column\":\"id\"")),
        "{:?}",
        draft.value("fields")
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["line"]);

    // Narrow to explicit widths for deterministic fixed-width output check.
    {
        let making = win.app.chart_doc_mut().making_mut().expect("draft open");
        making.draft.set("path", "exports/orders.fwf".to_string());
        making.draft.set(
            "fields",
            r#"[{"column":"id","width":4,"align":"right"},{"column":"region","width":8}]"#
                .to_string(),
        );
    }
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.key(egui::Key::Enter);
    win.settle();
    win.save()
        .expect("save records fixed-width write-delimited");
    win.run_to_end();

    let written = std::fs::read_to_string(win.dir().join("exports/orders.fwf"))
        .expect("Run wrote exports/orders.fwf");
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines, vec!["   1north   ", "   2south   ", "   3north   "]);
}

#[test]
fn write_delimited_partition_by_writes_local_folder() {
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    win.cursor_on("region");
    start_from_palette(&mut win);

    {
        let making = win.app.chart_doc_mut().making_mut().expect("draft open");
        making.draft.set("path", "exports/by_region/".to_string());
        making.draft.set("partition_by", "region".to_string());
    }
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.key(egui::Key::Enter);
    win.settle();
    win.save()
        .expect("save records partitioned write-delimited");
    win.run_to_end();

    let out_dir = win.dir().join("exports/by_region");
    assert!(
        out_dir.join("region=north").is_dir(),
        "missing north partition"
    );
    assert!(
        out_dir.join("region=south").is_dir(),
        "missing south partition"
    );

    win.show_grid_of("orders_delimited");
    if !win.texts.iter().any(|t| t == "Columns") && !win.texts.iter().any(|t| t == "STEP") {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    if win.texts.iter().any(|t| t == "Columns") && win.texts.iter().any(|t| t == "Inspector") {
        win.click_text("Inspector");
        win.settle();
    }
    let summary = win
        .app
        .inspected_sink_output()
        .expect("post-Run directory summary");
    assert!(
        matches!(
            summary.target,
            SinkOutputTarget::Directory {
                file_count: Some(2),
                ..
            }
        ),
        "{:?}",
        summary.target
    );
}

#[test]
fn editing_fixed_width_sink_on_derived_table_keeps_column_text_editable() {
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    win.cursor_on("region");

    // Save a derived step (`limit-rows`), then save a `fixed_width`
    // `write-delimited` step over it so `Edit step` opens with empty
    // `cx.begin.columns` and receives the synthetic `["line"]` preview.
    for _ in 0..600 {
        win.palette("limit-rows");
        if win.making().is_some() {
            break;
        }
        assert!(reading_description(&win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    assert!(win.making().is_some(), "limit-rows draft never opened");
    win.settle_reads();
    win.key(egui::Key::Enter);
    win.settle();
    let derived_name = win.kept()[0].name.clone();
    win.save().expect("save derived step");

    // Leave the derived step unrun so no run database exists yet and
    // `making.with.columns` stays empty when editing the saved sink.
    win.show_grid_of(&derived_name);
    win.settle();
    start_from_palette(&mut win);
    win.click_text("fixed width");
    {
        let making = win.app.chart_doc_mut().making_mut().expect("draft open");
        making.draft.set("path", "exports/fixed.txt".to_string());
        making.draft.set(
            "fields",
            r#"[{"column":"id","width":4,"align":"right"},{"column":"region","width":8}]"#
                .to_string(),
        );
    }
    win.settle_reads();
    win.key(egui::Key::Enter);
    win.settle();
    let sink_name = win.kept()[0].name.clone();
    win.save().expect("save fixed-width sink on derived table");

    // Reopen without running so neither `column_profiles` nor a run database
    // holds the derived table yet: Edit step opens with empty `begin.columns`,
    // and the preview returns synthetic column `line`, which must not turn
    // column editors into a `line`-only ComboBox or cause `+ Add column` to
    // insert `"line"`.
    let mut reopened = win.reopen();
    let ctx = reopened.ctx.clone();
    for _ in 0..600 {
        if reopened.app.start_edit_step(&sink_name, &ctx) {
            break;
        }
        assert!(reading_description(&reopened), "{:?}", reopened.said());
        std::thread::sleep(Duration::from_millis(20));
        reopened.run(Vec::new());
    }
    assert!(
        reopened
            .app
            .making()
            .expect("edit making")
            .with
            .columns
            .is_empty(),
        "unrun reopened derived step must exercise the empty-columns text-editor fallback"
    );
    reopened.settle_reads();
    assert_eq!(reopened.grid_columns(), vec!["line".to_string()]);

    reopened.click_text("+ Add column");
    reopened.settle();
    let fields_json = reopened
        .making()
        .and_then(|d| d.value("fields").map(str::to_owned))
        .expect("fields value after + Add column");
    let parsed: Vec<serde_json::Value> =
        serde_json::from_str(&fields_json).expect("valid fields JSON");
    assert_eq!(parsed.len(), 3, "{fields_json}");
    assert_eq!(
        parsed[2].get("column").and_then(serde_json::Value::as_str),
        Some("col_3"),
        "+ Add column must not insert synthetic preview column 'line': {fields_json}"
    );
}
