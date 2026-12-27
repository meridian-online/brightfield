//! A step that writes a file: read back from the model arc generates, kept out
//! of the tables other steps read, and previewed by the rows it would write.
//!
//! Where a test needs each kind of destination, what arc answers is written out
//! here ([`answered`]);
//! `a_saved_export_previews_from_the_model_arc_writes_for_it` asks arc itself.

use std::path::Path;

use arc::spec::{DeclaredOutput, OperationModel, OutputKind};
use brightfield_engine::{
    FileReader, PreviewOp, PreviewStop, SinkOutputKind, WarmPreview, PREVIEW_FILE_LIMIT_BYTES,
};
use brightfield_shell::extensions_ensure::{collect_preview_extensions, ExtensionPins};
use brightfield_shell::generated::{
    declared_extensions_for_chain, is_sink_model, parse_any_generated, parse_generated,
    preview_chain, preview_chain_reading, recorded_operation, sink_op_of, step_display_table,
    step_produced_table, writes_file, GeneratedProtocol, GeneratedStep, SINK_EDITED, SINK_UNREAD,
};
use brightfield_shell::operation_ui::draft::DraftModel;
use brightfield_shell::secrets::GroupTemplate;

use crate::support::operations::OpWindow;

/// The model of a step that writes `orders`, with `sql` under the two lines
/// arc opens a generated model with.
fn model(sql: &str) -> String {
    format!(
        "-- generated: write-delimited on orders\n-- operation: {{\"arguments\":{{\"path\":\
         \"exports/orders.csv\"}},\"on\":\"orders\",\"operation\":\"write-delimited\"}}\n{sql}"
    )
}

fn export(sql: &str) -> GeneratedStep {
    parse_generated("export", &model(sql)).expect("the export reads")
}

fn filter(name: &str, on: &str) -> GeneratedStep {
    let text = format!(
        "-- generated: filter-rows on {on}\nCREATE OR REPLACE TABLE \"{name}\" AS\nSELECT *\n\
         FROM {on}\nWHERE n > 1;\n"
    );
    parse_generated(name, &text).expect("the filter reads")
}

fn protocol(steps: Vec<GeneratedStep>) -> GeneratedProtocol {
    GeneratedProtocol {
        data: "orders.csv".into(),
        dir: "/nowhere".into(),
        root_table: "orders".to_string(),
        steps,
        load_extensions: Vec::new(),
        extension_pins: ExtensionPins::new(),
    }
}

/// What arc answers for a step that writes `path`.
fn answered(path: &str, kind: OutputKind) -> OperationModel {
    OperationModel {
        model: String::new(),
        notes: Vec::new(),
        extensions: Vec::new(),
        preview_sql: Some("SELECT n FROM orders ORDER BY n DESC".to_string()),
        outputs: vec![DeclaredOutput {
            path: path.to_string(),
            kind,
        }],
        connection: None,
    }
}

#[test]
fn parse_any_generated_accepts_copy_to_and_load_prefixed_sink_models() {
    for sql in [
        "COPY orders TO 'exports/orders.csv' (HEADER);\n",
        "COPY orders TO 'exports/by_kind' (FORMAT parquet, PARTITION_BY (kind));\n",
        "LOAD httpfs;\nCOPY orders TO 's3://bucket/orders.parquet' (FORMAT parquet);\n",
        "SET VARIABLE stem = 'a';\nCOPY (\n  SELECT *\n  FROM orders\n) TO 'a.csv';\n",
        "LOAD spatial;\nSET geometry_always_xy = true;\nCOPY (SELECT * FROM orders) TO 'exports/orders.geojson' (FORMAT gdal, DRIVER 'GeoJSON');\n",
    ] {
        let step = parse_any_generated(
            "export",
            "write-delimited",
            &["orders".to_string()],
            &model(sql),
        )
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
        assert_eq!((step.on.as_str(), step.reads.len()), ("orders", 1), "{sql}");
        assert!(writes_file(&step), "{sql}");
        assert_eq!(step_display_table(&step), None, "{sql}");
        assert_eq!(step_produced_table(&step), None, "{sql}");
    }
    // A model that does something else besides is not a step that writes a file.
    for sql in [
        "COPY orders FROM 'in.csv';\n",
        "DROP TABLE orders;\nCOPY orders TO 'out.csv';\n",
        "COPY orders TO 'out.csv';\nCREATE TABLE extra AS SELECT 1;\n",
    ] {
        assert!(!is_sink_model(&model(sql)), "{sql}");
        parse_generated("export", &model(sql)).expect_err(sql);
    }
}

#[test]
fn a_step_after_an_export_reads_the_table_and_not_the_export() {
    let copy = "COPY orders TO 'exports/orders.csv' (HEADER);\n";
    let steps = vec![export(copy), filter("kept", "orders")];
    let names = |chain: Vec<(String, PreviewOp)>| -> Vec<String> {
        chain.into_iter().map(|(name, _)| name).collect()
    };
    let made = protocol(steps.clone());
    assert_eq!(names(preview_chain(&made, "kept").unwrap()), ["kept"]);
    assert_eq!(names(preview_chain(&made, "export").unwrap()), ["export"]);
    // An export named as the loaded table is does not stand in for it.
    let mut named = steps[0].clone();
    named.name = "orders".to_string();
    let read = preview_chain_reading("orders", &[named], &["orders".to_string()]);
    assert_eq!(names(read), [""; 0]);
}

#[test]
fn hand_edited_sink_model_returns_not_previewed() {
    let edited = PreviewOp::NotPreviewed(SINK_EDITED.to_string());
    assert_eq!(sink_op_of(Ok(None)), edited);
    // A model arc holds the operation of, and one with no record, are both told
    // from what arc writes.
    let limit = "-- generated: limit-rows on orders\n-- operation: {\"arguments\":{\"count\":5},\
                 \"on\":\"orders\",\"operation\":\"limit-rows\"}\nCOPY orders TO 'out.csv';\n";
    assert_eq!(recorded_operation("export", limit), Ok(None));
    let bare = "-- generated: write-delimited on orders\nCOPY orders TO 'out.csv';\n";
    assert_eq!(recorded_operation("export", bare), Ok(None));
    let made = protocol(vec![parse_generated("export", bare).expect("it reads")]);
    let chain = preview_chain(&made, "export").expect("the export is a step");
    assert_eq!(chain, [("export".to_string(), edited)]);

    // An operation this arc does not hold, as a later arc may record, is not
    // called an edit.
    let later = model("COPY orders TO 'exports/orders.csv';\n")
        .replace("write-delimited", "write-in-a-later-arc");
    let made = protocol(vec![parse_generated("export", &later).expect("it reads")]);
    let chain = preview_chain(&made, "export").expect("the export is a step");
    let unread = PreviewOp::NotPreviewed(SINK_UNREAD.to_string());
    assert_eq!(chain, [("export".to_string(), unread)]);
}

/// A step saved by `arc operation record write-delimited` is read back from its
/// model alone: its rows are arc's preview query, and the same step with its
/// SQL changed says it was edited.
#[test]
fn a_saved_export_previews_from_the_model_arc_writes_for_it() {
    let arguments = serde_json::json!({ "path": "exports/orders.csv" });
    let written = arc::spec::operation_model(&arc::spec::OperationRequest {
        long_name: "write-delimited",
        on: Some("orders"),
        reads: &serde_json::Map::new(),
        name: "export",
        arguments: arguments.as_object().expect("an object"),
        description: None,
        stage: None,
        group: None,
        tags: &[],
        secrets: &[],
        connection: None,
    })
    .expect("arc writes the model")
    .model;
    let op = |text: &str| {
        let made = protocol(vec![parse_generated("export", text).expect("it reads")]);
        let mut chain = preview_chain(&made, "export").expect("the export is a step");
        assert_eq!(chain.len(), 1);
        chain.remove(0).1
    };
    let PreviewOp::Sink {
        preview_sql,
        destination,
        output_kind,
        ..
    } = op(&written)
    else {
        panic!("previews as {:?}", op(&written));
    };
    assert_eq!(preview_sql, "SELECT * FROM orders");
    assert_eq!(destination, "exports/orders.csv");
    assert_eq!(output_kind, SinkOutputKind::File);

    let changed = written.replace("COPY orders TO", "COPY (FROM orders LIMIT 1) TO");
    assert_ne!(changed, written);
    assert_eq!(
        op(&changed),
        PreviewOp::NotPreviewed(SINK_EDITED.to_string())
    );

    // `write-map` opens with `LOAD spatial;` and `SET geometry_always_xy = true;`
    // ahead of `COPY ... TO`; it must classify as a sink and preview through arc.
    let map_args = serde_json::json!({ "path": "exports/sites.geojson", "geometry": "geom" });
    let map_written = arc::spec::operation_model(&arc::spec::OperationRequest {
        long_name: "write-map",
        on: Some("sites"),
        reads: &serde_json::Map::new(),
        name: "export_map",
        arguments: map_args.as_object().expect("an object"),
        description: None,
        stage: None,
        group: None,
        tags: &[],
        secrets: &[],
        connection: None,
    })
    .expect("arc writes write-map model")
    .model;
    assert!(is_sink_model(&map_written), "{map_written}");
    let map_step = parse_generated("export_map", &map_written).expect("write-map reads back");
    assert!(writes_file(&map_step));
    let map_protocol = GeneratedProtocol {
        data: "sites.csv".into(),
        dir: "/nowhere".into(),
        root_table: "sites".to_string(),
        steps: vec![map_step],
        load_extensions: Vec::new(),
        extension_pins: ExtensionPins::new(),
    };
    let mut map_chain = preview_chain(&map_protocol, "export_map").expect("map step in chain");
    assert_eq!(map_chain.len(), 1);
    match map_chain.remove(0).1 {
        PreviewOp::Sink {
            destination,
            output_kind,
            ..
        } => {
            assert_eq!(destination, "exports/sites.geojson");
            assert_eq!(output_kind, SinkOutputKind::File);
        }
        other => panic!("write-map previewed as {other:?}"),
    }
}

#[test]
fn an_export_previews_the_rows_arc_says_it_writes() {
    let dir = tempfile::tempdir().expect("a temp folder");
    let data = dir.path().join("orders.csv");
    std::fs::write(&data, "n\n1\n2\n3\n").expect("the data writes");
    let mut warm = WarmPreview::open(
        &data,
        FileReader::Csv,
        "orders",
        &[],
        PREVIEW_FILE_LIMIT_BYTES,
    )
    .expect("the preview opens");
    for (path, kind, wrote) in [
        ("exports/a.csv", OutputKind::File, SinkOutputKind::File),
        (
            "exports/a",
            OutputKind::Directory,
            SinkOutputKind::Directory,
        ),
        ("s3://b/a.csv", OutputKind::Url, SinkOutputKind::Url),
    ] {
        let op = sink_op_of(Ok(Some(answered(path, kind))));
        let PreviewOp::Sink {
            destination,
            output_kind,
            summary,
            ..
        } = &op
        else {
            panic!("{path} previews as {op:?}");
        };
        assert_eq!((destination.as_str(), *output_kind), (path, wrote));
        assert!(summary.contains(path), "{summary}");
        // A draft previews as the step it is saved as does.
        let built = answered(path, kind);
        let draft = DraftModel {
            model: model(&format!("COPY orders TO '{path}';\n")),
            notes: Vec::new(),
            extensions: Vec::new(),
            preview_sql: built.preview_sql,
            outputs: built.outputs,
        };
        assert_eq!(draft.sink_op().as_ref(), Some(&op));
        let page = warm
            .read("export", Some("orders"), &op, 2, &PreviewStop::default())
            .expect("the rows read");
        assert_eq!(page.rows, 3);
    }
    assert!(!Path::new(&dir.path().join("exports")).exists());
}

#[test]
fn a_draft_with_no_answer_from_arc_never_runs_its_copy() {
    let mut draft = DraftModel {
        model: model("COPY orders TO 'out.csv';\n"),
        notes: Vec::new(),
        extensions: Vec::new(),
        preview_sql: None,
        outputs: Vec::new(),
    };
    let unread = PreviewOp::NotPreviewed(SINK_UNREAD.to_string());
    assert_eq!(draft.sink_op(), Some(unread));
    draft.model = "CREATE OR REPLACE TABLE \"t\" AS\nSELECT 1;\n".to_string();
    assert_eq!(draft.sink_op(), None);
}

#[test]
fn an_exports_preview_asks_for_the_extensions_its_model_loads() {
    let step = export("LOAD spatial;\nCOPY orders TO 'out.csv';\n");
    let sink = |sql: &str| PreviewOp::Sink {
        preview_sql: sql.to_string(),
        destination: "out.csv".to_string(),
        output_kind: SinkOutputKind::File,
        summary: String::new(),
    };
    let chain = [("export".to_string(), sink("SELECT 1"))];
    assert_eq!(
        declared_extensions_for_chain(&[], &[step], &chain),
        ["spatial"]
    );
    let chain = [("export".to_string(), sink("LOAD webbed; SELECT 1"))];
    let asked = collect_preview_extensions([], &chain, None, None, &ExtensionPins::new());
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].name, "webbed");
}

#[test]
fn group_templates_gcs_and_azure_match_duckdb_slots() {
    assert_eq!(GroupTemplate::Gcs.default_slots(), ["key_id", "secret"]);
    assert_eq!(
        GroupTemplate::AzureBlob.default_slots(),
        [
            "account_name",
            "account_key",
            "connection_string",
            "endpoint"
        ]
    );
    for (template, hint) in [
        (GroupTemplate::Gcs, "gcs"),
        (GroupTemplate::AzureBlob, "azure"),
    ] {
        assert!(GroupTemplate::ALL.contains(&template));
        assert!(template.matches_group_hint(hint));
        assert!(!template.matches_group_hint("s3_r2"));
    }
    // A set saved for Google Cloud Storage under the S3 template still binds.
    assert!(GroupTemplate::S3R2.matches_group_hint("gcs"));
}

#[test]
fn a_chart_over_an_export_is_refused_and_writes_nothing() {
    use brightfield_keys::activity::{NEW_CHART, SHOW_CHART};
    use brightfield_keys::Availability;

    const SAMPLE: &str = "california_housing_sample.csv";
    let mut win = OpWindow::on_copy_prepared(SAMPLE, |dir| {
        let data = dir.join(SAMPLE);
        let opened =
            brightfield_shell::data_file::open(&data.to_string_lossy()).expect("the sample opens");
        opened.protocol.save_to(dir).expect("the Protocol saves");
        let manifest = dir.join("arcform.yaml");
        let mut text = std::fs::read_to_string(&manifest).expect("the manifest reads");
        text.push_str("  - name: export\n    sql: models/export.sql\n");
        std::fs::write(&manifest, text).expect("the manifest writes");
        std::fs::write(
            dir.join("models/export.sql"),
            "-- generated: write-delimited on california_housing_sample\n\
             COPY california_housing_sample TO 'out.csv' (HEADER);\n",
        )
        .expect("the model writes");
    });
    let before = win.snapshot();
    win.show_grid_of("export");
    let node = win
        .app
        .node_in_focus()
        .and_then(|focus| focus.table().cloned())
        .expect("the export's grid is in front");
    assert_eq!(
        win.app.protocol_model().exporting_step(&node),
        Some("export")
    );

    let missing = |why: &str| Some(Availability::Missing(why.to_string()));
    for (verb, why) in [
        (
            NEW_CHART,
            "export writes a file and makes no table to chart.",
        ),
        (
            SHOW_CHART,
            "export writes a file and makes no table to chart.",
        ),
        (
            "save-rows-csv",
            "export writes a file and makes no table to save.",
        ),
        (
            "filter-rows-at-cursor",
            "export writes a file and makes no table to work on.",
        ),
    ] {
        assert_eq!(win.app.availability_of(verb), missing(why), "{verb}");
    }

    // Nor does asking past the greyed command start a run.
    let ctx = win.ctx.clone();
    assert!(!win.app.open_draft(&ctx, &node));
    win.settle();
    assert!(!win.app.node_preview_running());
    assert_eq!(win.snapshot(), before);

    // The table beside it is charted as before.
    win.show_grid_of("california_housing_sample");
    assert_eq!(
        win.app.availability_of(NEW_CHART),
        Some(Availability::Available)
    );
}
