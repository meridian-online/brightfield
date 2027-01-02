//! End-to-end window test for the production `parquet_export@1` operator slot:
//! palette discovery without test slots, `exports/<table>.parquet` default,
//! folder-bounded Browse… modal (`operator_field`), ordering and codec options,
//! Keep, Save, Run with DuckDB verification, and Edit step in place.

use std::time::{Duration, Instant};

use brightfield_shell::destination_picker;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::operator_ui;

use crate::support::operations::OpWindow;

const ORDERS_CSV: &str = "id,region,amount\n1,north,10\n2,south,25\n3,north,15\n";

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);

fn wait_for_operator_form(win: &mut OpWindow) {
    let started = Instant::now();
    while win.app.making_operator().is_none() {
        assert!(
            started.elapsed() < DESCRIBE_PATIENCE,
            "parquet_export operator form did not open within {DESCRIBE_PATIENCE:?}; said={:?}",
            win.said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    win.settle();
}

#[test]
fn parquet_export_production_slot_browses_saves_runs_and_edits_in_place() {
    assert_eq!(
        operator_ui::by_op_name("parquet_export").map(|u| u.verb),
        Some("op-parquet-export")
    );

    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    win.cursor_on("amount");

    // Start directly from the command palette (no with_test_slots).
    win.palette("parquet_export");
    wait_for_operator_form(&mut win);

    {
        let making = win.app.making_operator().expect("operator form open");
        assert_eq!(making.mode, OperatorFormMode::Create);
        assert_eq!(making.draft.op_ref, "parquet_export@1");
        assert_eq!(making.draft.step_name, "export_orders");
        assert_eq!(
            making.draft.with.get("input"),
            Some(&serde_json::json!("orders"))
        );
        assert_eq!(
            making.draft.with.get("dest"),
            Some(&serde_json::json!("exports/orders.parquet"))
        );
        assert!(
            making.can_keep(),
            "seeded parquet_export must validate: {:?}",
            making.first_fault()
        );
    }

    // Browse… opens the Destination modal constrained to the Protocol folder.
    // Scroll the Inspector form down if leading schema fields push WRITES near
    // the fold.
    if !win.texts.iter().any(|t| t == destination_picker::BROWSE) {
        let anchor = win
            .text_rects
            .iter()
            .find(|(t, _)| t == "WRITES")
            .or_else(|| win.text_rects.iter().find(|(t, _)| t == "Step name"))
            .map(|(_, r)| r.center())
            .expect("operator form drew its scrollable body");
        win.run(vec![egui::Event::PointerMoved(anchor)]);
        for _ in 0..16 {
            win.run(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -48.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            }]);
            win.settle();
            if win.texts.iter().any(|t| t == destination_picker::BROWSE) {
                break;
            }
        }
    }
    assert!(
        !win.texts
            .iter()
            .any(|t| t == destination_picker::BROWSE_REMOTE),
        "parquet_export must not offer Browse remote…"
    );
    win.click_text(destination_picker::BROWSE);
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("destination"));
    let held = win.app.held_protocol_dir().expect("Protocol dir");
    {
        let modal = win.app.destination_modal_mut().expect("modal open");
        assert_eq!(modal.local_path(), "exports/orders.parquet");
        modal.take_local_pick(&held.join("../outside.parquet"), Some(&held));
        assert_eq!(
            modal.destination(Some(&held)),
            Err(destination_picker::INSIDE_ONLY)
        );
        modal.take_local_pick(&held.join("exports/orders_sorted.parquet"), Some(&held));
    }
    win.settle();
    win.click_text(destination_picker::CONTINUE);
    win.settle();
    assert_eq!(win.app.open_overlay(), None);

    // Configure order_by and compression, then Keep and Save.
    {
        let making = win.app.making_operator_mut().expect("form stays open");
        assert_eq!(
            making.draft.with.get("dest"),
            Some(&serde_json::json!("exports/orders_sorted.parquet"))
        );
        making
            .draft
            .with
            .insert("order_by".to_string(), serde_json::json!("amount DESC"));
        making
            .draft
            .with
            .insert("compression".to_string(), serde_json::json!("zstd"));
        making.revalidate();
        assert!(making.can_keep(), "{:?}", making.first_fault());
    }
    win.key(egui::Key::Enter);
    win.settle();
    assert!(win.app.making_operator().is_none());
    assert_eq!(win.kept().len(), 1);

    win.save().expect("save records parquet_export");
    let manifest_text =
        std::fs::read_to_string(win.dir().join(arc::spec::MANIFEST_FILENAME)).expect("manifest");
    assert!(
        manifest_text.contains("op: parquet_export@1"),
        "{manifest_text}"
    );
    assert!(
        manifest_text.contains("exports/orders_sorted.parquet"),
        "{manifest_text}"
    );
    assert!(manifest_text.contains("amount DESC"), "{manifest_text}");

    // Run executes parquet_export and writes the ordered Parquet file.
    win.run_to_end();
    let parquet_path = win.dir().join("exports/orders_sorted.parquet");
    assert!(
        parquet_path.is_file(),
        "Run did not write exports/orders_sorted.parquet: {}",
        win.banners()
    );
    assert_eq!(
        win.db_text(&format!(
            "SELECT amount::VARCHAR FROM read_parquet('{}')",
            parquet_path.display()
        )),
        ["25", "15", "10"]
    );

    // Edit step rewrites the saved parquet_export step in place via arc operator update.
    let ctx = win.ctx.clone();
    assert!(
        win.app.start_edit_step("export_orders", &ctx),
        "{:?}",
        win.said()
    );
    wait_for_operator_form(&mut win);
    {
        let making = win.app.making_operator_mut().expect("edit form open");
        assert_eq!(making.mode, OperatorFormMode::Edit);
        making.take_destination("dest", "exports/orders_v2.parquet");
        assert!(making.can_keep(), "{:?}", making.first_fault());
    }
    win.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    let deadline = Instant::now() + Duration::from_secs(60);
    while win.app.making_operator().is_some() {
        assert!(Instant::now() < deadline, "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(10));
        win.settle();
    }

    win.run_to_end();
    assert!(
        win.dir().join("exports/orders_v2.parquet").is_file(),
        "Run after Edit step did not write exports/orders_v2.parquet: {}",
        win.banners()
    );
}
