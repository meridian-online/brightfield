//! `write-columnar` in the window: Avro, ORC, Iceberg, and Delta format
//! switching, partition cleanup off Delta, ORC column-name notice and local-only
//! refusal, and end-to-end Save and Run writing Avro output.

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
        win.palette("write-columnar");
        if win.app.open_overlay() == Some("destination") {
            win.key(egui::Key::Enter);
            win.settle_reads();
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("destination modal never opened for write-columnar");
}

#[test]
fn write_columnar_switches_formats_clears_partition_and_runs_avro() {
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    win.cursor_on("region");
    start_from_palette(&mut win);

    let draft = win.making().expect("write-columnar form opens");
    assert_eq!(draft.long_name, "write-columnar");
    assert_eq!(draft.value("format"), Some("avro"));
    assert_eq!(draft.value("path"), Some("exports/orders.avro"));

    // Switch to Delta: auto-default path updates to folder, partition_by is allowed.
    win.click_text("Delta");
    win.settle();
    {
        let making = win.app.chart_doc_mut().making_mut().expect("draft open");
        assert_eq!(making.draft.value("format"), Some("delta"));
        assert_eq!(making.draft.value("path"), Some("exports/orders/"));
        making.draft.set("partition_by", "region".to_string());
    }
    win.settle();

    // Switch to ORC: clears partition_by, updates path to .orc, draws ORC column-name warning.
    win.click_text("ORC");
    win.settle();
    let draft = win.making().expect("draft open");
    assert_eq!(draft.value("format"), Some("orc"));
    assert_eq!(draft.value("partition_by"), Some(""));
    assert_eq!(draft.value("path"), Some("exports/orders.orc"));
    assert!(
        win.texts.iter().any(|t| t.contains("column_0")),
        "ORC column-naming note must be shown: {:?}",
        win.texts
    );

    // ORC refuses remote URLs through arc.
    {
        let making = win.app.chart_doc_mut().making_mut().expect("draft open");
        making
            .draft
            .set("path", "s3://bucket/orders.orc".to_string());
    }
    win.settle_reads();
    assert!(
        win.said().is_some_and(|s| s.contains("local file")),
        "ORC remote URL should be refused by arc: {:?}",
        win.said()
    );

    // Switch back to Avro with a local path, keep, save, and Run.
    {
        let making = win.app.chart_doc_mut().making_mut().expect("draft open");
        making.draft.set("path", "exports/orders.avro".to_string());
    }
    win.click_text("Avro");
    win.settle_reads();
    assert_eq!(
        win.making()
            .and_then(|d| d.value("format").map(str::to_owned)),
        Some("avro".to_string())
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(!win.dir().join("exports").exists());

    win.key(egui::Key::Enter);
    win.settle();
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "orders_columnar_avro");

    win.save().expect("save records write-columnar");
    let model = win.model_of("orders_columnar_avro");
    assert!(model.contains("LOAD avro;"), "{model}");
    assert!(
        model.contains("COPY orders TO 'exports/orders.avro' (FORMAT avro);"),
        "{model}"
    );
    let manifest = arc::spec::Manifest::load(win.dir()).expect("manifest loads");
    let step = manifest
        .top_level_steps()
        .iter()
        .find(|s| s.name == "orders_columnar_avro")
        .expect("saved step");
    assert_eq!(step.extensions, vec!["avro"]);

    win.run_to_end();
    let avro_path = win.dir().join("exports/orders.avro");
    assert!(
        avro_path.is_file() && std::fs::metadata(&avro_path).expect("meta").len() > 0,
        "Run did not write exports/orders.avro: {}",
        win.banners()
    );
}
