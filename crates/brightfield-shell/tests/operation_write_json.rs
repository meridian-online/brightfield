//! `write-json` in the window: start from the command palette, preview without
//! writing, write a JSON array on Run, and edit in place to JSON Lines (NDJSON).

use std::time::Duration;

use crate::support::operations::OpWindow;

const ORDERS_CSV: &str = "id,region,amount\n1,north,10\n2,south,25\n3,north,15\n";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn start_from_palette(win: &mut OpWindow) {
    for _ in 0..600 {
        win.palette("write-json");
        if win.app.open_overlay() == Some("destination") {
            win.key(egui::Key::Enter);
            win.settle_reads();
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("destination modal never opened for write-json");
}

fn cmd_s(win: &mut OpWindow) {
    win.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    for _ in 0..200 {
        win.settle();
        if win.making().is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    win.settle();
}

fn click_exact(win: &mut OpWindow, label: &str) {
    let at = win
        .text_rects
        .iter()
        .find(|(drawn, _)| drawn == label)
        .unwrap_or_else(|| panic!("no exact text {label:?} was drawn: {:?}", win.texts))
        .1
        .center();
    win.click(at);
}

#[test]
fn write_json_array_and_edit_to_lines_end_to_end() {
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    win.cursor_on("region");
    start_from_palette(&mut win);

    let draft = win.making().expect("write-json form opens");
    assert_eq!(draft.long_name, "write-json");
    assert_eq!(draft.value("path"), Some("exports/orders.json"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(!win.dir().join("exports").exists());

    click_exact(&mut win, "JSON array");
    win.settle_reads();
    assert_eq!(
        win.making()
            .and_then(|d| d.value("layout").map(str::to_owned)),
        Some("array".to_string())
    );

    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(win.kept()[0].name, "orders_json");
    win.save().expect("save records write-json");
    assert!(!win.dir().join("exports").exists());

    win.run_to_end();
    let json_text = std::fs::read_to_string(win.dir().join("exports/orders.json"))
        .expect("Run wrote exports/orders.json");
    let parsed: serde_json::Value = serde_json::from_str(&json_text).expect("valid JSON array");
    assert_eq!(parsed.as_array().map(Vec::len), Some(3), "{json_text}");

    // Edit in place to JSON Lines (NDJSON).
    let ctx = win.ctx.clone();
    assert!(
        win.app.start_edit_step("orders_json", &ctx),
        "{:?}",
        win.said()
    );
    win.settle_reads();
    click_exact(&mut win, "JSON Lines (NDJSON)");
    {
        let making = win
            .app
            .chart_doc_mut()
            .making_mut()
            .expect("edit form open");
        making
            .draft
            .set("path", "exports/orders.ndjson".to_string());
    }
    win.settle_reads();
    cmd_s(&mut win);
    assert!(win.making().is_none(), "{:?}", win.said());
    assert!(win.model_of("orders_json").contains("ARRAY false"));

    win.run_to_end();
    let ndjson = std::fs::read_to_string(win.dir().join("exports/orders.ndjson"))
        .expect("Run wrote exports/orders.ndjson");
    let lines: Vec<&str> = ndjson.lines().collect();
    assert_eq!(lines.len(), 3, "{ndjson}");
    for line in lines {
        let obj: serde_json::Value = serde_json::from_str(line).expect("valid JSON object line");
        assert!(obj.is_object(), "{line}");
    }
}

#[test]
fn editing_partitioned_sink_on_derived_table_exposes_partition_by() {
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    win.cursor_on("amount");

    // Create and save a derived step (`limit-rows`), then open `write-json` on
    // that derived step so `cx.tables` has `None` for its columns on Edit step.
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
    // `cx.begin.columns` is empty when editing the saved sink, exercising the
    // live-preview `cx.answer` fallback in `available_columns` / `partition_by_picker`.
    win.show_grid_of(&derived_name);
    win.settle();
    start_from_palette(&mut win);
    {
        let making = win
            .app
            .chart_doc_mut()
            .making_mut()
            .expect("write-json form open");
        assert_eq!(making.draft.on.as_deref(), Some(derived_name.as_str()));
        making.draft.set("path", "exports/by_region".to_string());
        making.draft.set("partition_by", "region".to_string());
    }
    win.settle_reads();
    win.key(egui::Key::Enter);
    win.settle();
    let sink_name = win.kept()[0].name.clone();
    win.save().expect("save partitioned sink on derived table");

    // Reopen without running so neither `column_profiles` nor a run database
    // holds the derived table yet: Edit step opens with empty `begin.columns`,
    // exercising the live-preview `cx.answer` fallback in `available_columns`
    // and `partition_by_picker`.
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
        "unrun reopened derived step must exercise the live-preview fallback in available_columns"
    );
    reopened.settle_reads();
    assert!(
        reopened
            .texts
            .iter()
            .any(|t| t == "PARTITION BY (OPTIONAL)"),
        "expected PARTITION BY (OPTIONAL) while editing derived-table sink; drawn: {:?}",
        reopened.texts
    );
    let initial_partition = reopened
        .making()
        .and_then(|d| d.value("partition_by").map(str::to_owned));
    assert!(
        initial_partition
            .as_deref()
            .is_some_and(|v| v.contains("region")),
        "expected saved partition_by to contain region: {initial_partition:?}"
    );

    // Click the `region` checklist row (sourced from the live preview page) to
    // clear `partition_by`. Scroll the Inspector down if taller chrome controls
    // place the checklist below the current scroll fold.
    let find_region = |win: &OpWindow| -> Option<egui::Pos2> {
        let partition_y = win
            .text_rects
            .iter()
            .find(|(drawn, _)| drawn == "PARTITION BY (OPTIONAL)")?
            .1
            .bottom();
        win.text_rects
            .iter()
            .find(|(drawn, rect)| drawn == "region" && rect.top() >= partition_y)
            .map(|(_, rect)| rect.center())
    };
    let mut region_row = find_region(&reopened);
    if region_row.is_none() {
        let anchor = reopened
            .text_rects
            .iter()
            .find(|(drawn, _)| drawn == "PARTITION BY (OPTIONAL)")
            .expect("PARTITION BY caption rect")
            .1
            .center();
        reopened.run(vec![egui::Event::PointerMoved(anchor)]);
        for _ in 0..16 {
            reopened.run(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -48.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            }]);
            reopened.settle();
            region_row = find_region(&reopened);
            if region_row.is_some() {
                break;
            }
        }
    }
    let region_row = region_row.unwrap_or_else(|| {
        panic!(
            "expected 'region' row beneath PARTITION BY (OPTIONAL); drawn: {:?}",
            reopened.texts
        )
    });
    reopened.click(region_row);
    reopened.settle_reads();
    let remaining = reopened
        .making()
        .and_then(|d| d.value("partition_by").map(str::to_owned));
    assert!(
        remaining.as_deref().is_none_or(|v| v.trim().is_empty()),
        "clicking region must clear partition_by: {remaining:?}"
    );
}
