//! The emitted Protocol+Run contract (`contract_version` `"b4/1"`)
//! deserializes and builds the crate's typed `AssetGraph` — mapped ids,
//! edge-ordered (topological) lineage, re-derived view kinds, and a sql step
//! exposing its `sql_text`. Also the skipped-producer / live-stream-fold /
//! version-gate reconciliations.

use std::path::PathBuf;

use brightfield_protocol::contract::{Outcome, StepState};
use brightfield_protocol::graph::AssetKind;
use brightfield_protocol::{
    apply_stream, build_contract_view, collapse_families, fold_stream, layout, load_contract,
    load_contract_with_stream, parse_contract, view_from_contract_bytes, Error, LayoutConfig,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name)
}

const CONTRACT: &str = "sample_run.contract.json";
const STREAM: &str = "sample_run.jsonl";

#[test]
fn real_sample_deserializes_and_maps_to_asset_graph() {
    let bytes = std::fs::read(fixture(CONTRACT)).expect("read fixture");
    let contract = parse_contract(&bytes).expect("parse contract");
    assert_eq!(contract.contract_version, "b4/1");
    assert!(contract.is_supported_version());

    let view = build_contract_view(&contract);

    // (1) Node ids are namespaced by protocol + kind + name (flat contract ids
    //     `table:widgets` → `asset.widgets_demo.widgets`).
    assert!(view.graph.nodes.contains_key("asset.widgets_demo.widgets"));
    assert!(view
        .graph
        .nodes
        .contains_key("asset.widgets_demo.widget_tally"));
    let widgets = &view.graph.nodes["asset.widgets_demo.widgets"];
    assert_eq!(widgets.kind, AssetKind::Table);
    assert_eq!(widgets.label, "widgets");
    assert_eq!(widgets.step.as_deref(), Some("load"));

    // (2) produced_by / consumed_by + statement reads become an asset->asset
    //     edge through the producing step's seam.
    assert!(
        view.graph
            .edges
            .iter()
            .any(|e| e.from == "asset.widgets_demo.widgets"
                && e.to == "asset.widgets_demo.widget_tally"
                && e.via.as_deref() == Some("tally")),
        "widgets -> widget_tally via tally: {:?}",
        view.graph.edges
    );

    // (3) The order is topological — a producer precedes its consumer even
    //     though the contract lists assets alphabetically (tally before widgets).
    let pos = |id: &str| {
        view.order
            .iter()
            .position(|x| x == id)
            .expect("id in order")
    };
    assert!(
        pos("asset.widgets_demo.widgets") < pos("asset.widgets_demo.widget_tally"),
        "topological: {:?}",
        view.order
    );

    // (4) A sql step exposes its sql_text.
    let load = &view.steps["load"];
    assert_eq!(load.kind, brightfield_protocol::contract::StepKind::Sql);
    assert_eq!(load.state, StepState::Success);
    let sql = load.sql_text.as_deref().expect("sql step carries sql_text");
    assert!(
        sql.contains("CREATE OR REPLACE TABLE widgets"),
        "sql_text is the real body: {sql}"
    );

    // (5) Measured row_count rides the sidecar; a successful producer is
    //     materialised.
    assert_eq!(view.assets["asset.widgets_demo.widgets"].row_count, Some(5));
    assert!(view.assets["asset.widgets_demo.widgets"].materialized);

    // The built graph feeds the existing layout/collapse pipeline unchanged.
    let g = collapse_families(&view.graph);
    let l = layout(&g, &LayoutConfig::default());
    assert_eq!(l.positions.len(), g.nodes.len(), "every node is placed");

    // Deterministic: two builds yield identical graphs.
    let view2 = build_contract_view(&contract);
    assert_eq!(view.graph, view2.graph);
}

/// A relation produced then read only inside its own model file — and never
/// consumed by another step — is INTERNAL; a `parquet_export` terminal is the
/// Dataset sink; the intermediate stays a TABLE.
#[test]
fn view_kinds_internal_table_and_dataset_are_rederived() {
    let json = r#"{
      "contract_version": "b4/1",
      "run": { "run_id": "r", "protocol": { "name": "p" }, "outcome": "success",
               "finished_at": "2026-07-18T00:00:00Z" },
      "assets": [
        { "id": "table:staged", "kind": "table", "name": "staged",
          "produced_by": "transform", "consumed_by": [] },
        { "id": "table:cleaned", "kind": "table", "name": "cleaned",
          "produced_by": "transform", "consumed_by": ["export"] },
        { "id": "file:build/out.parquet", "kind": "file", "name": "out.parquet",
          "produced_by": "export", "consumed_by": [] }
      ],
      "steps": [
        { "name": "transform", "kind": "sql",
          "sql": { "sql_text": "…", "statements": [
              { "produces": ["staged"], "reads": [] },
              { "produces": ["cleaned"], "reads": ["staged"] } ] },
          "status": { "state": "success" } },
        { "name": "export", "kind": "op",
          "op_ref": { "name": "parquet_export", "version_resolved": "1" },
          "status": { "state": "success" } }
      ]
    }"#;
    let view = view_from_contract_bytes(json.as_bytes()).expect("build");

    assert_eq!(view.graph.nodes["asset.p.staged"].kind, AssetKind::Internal);
    assert_eq!(view.graph.nodes["asset.p.cleaned"].kind, AssetKind::Table);
    assert_eq!(
        view.graph.nodes["file.p.build/out.parquet"].kind,
        AssetKind::Dataset
    );

    let has = |from: &str, to: &str, via: &str| {
        view.graph
            .edges
            .iter()
            .any(|e| e.from == from && e.to == to && e.via.as_deref() == Some(via))
    };
    assert!(
        has("asset.p.staged", "asset.p.cleaned", "transform"),
        "intra-step internal chain"
    );
    assert!(
        has("asset.p.cleaned", "file.p.build/out.parquet", "export"),
        "export consumes cleaned"
    );
}

/// A `finetype_validate` step is a shield on the edge into the asset it
/// guards, never a node of its own.
#[test]
fn finetype_validate_is_a_shield_not_a_node() {
    let json = r#"{
      "contract_version": "b4/1",
      "run": { "run_id": "r", "protocol": { "name": "p" }, "outcome": "success" },
      "assets": [
        { "id": "file:build/out.parquet", "kind": "file", "name": "out.parquet",
          "produced_by": "export", "consumed_by": ["validate"] }
      ],
      "steps": [
        { "name": "export", "kind": "op",
          "op_ref": { "name": "parquet_export" }, "status": { "state": "success" } },
        { "name": "validate", "kind": "op",
          "op_ref": { "name": "finetype_validate" }, "status": { "state": "success" } }
      ]
    }"#;
    let view = view_from_contract_bytes(json.as_bytes()).expect("build");
    // The gate seam exists and is marked; no node belongs to it.
    assert!(view.graph.seams["validate"].gate);
    assert!(view.steps["validate"].gate);
    assert!(view
        .graph
        .nodes
        .values()
        .all(|n| n.step.as_deref() != Some("validate")));
    // The parquet, read only by the gate + validate sidecar, is still the sink.
    assert_eq!(
        view.graph.nodes["file.p.build/out.parquet"].kind,
        AssetKind::Dataset
    );
}

/// An asset whose `produced_by` step was skipped for a reason that proves
/// nothing (`upstream failed`) is not treated as materialised (its `row_count`
/// is null): flagged with an issue, and never the Dataset sink.
#[test]
fn skipped_producer_asset_is_not_materialised() {
    let json = r#"{
      "contract_version": "b4/1",
      "run": { "run_id": "r", "protocol": { "name": "p" }, "outcome": "partial" },
      "assets": [
        { "id": "file:build/out.parquet", "kind": "file", "name": "out.parquet",
          "path": null, "bytes": null, "row_count": null, "content_hash": null,
          "produced_by": "export", "consumed_by": [] }
      ],
      "steps": [
        { "name": "export", "kind": "op",
          "op_ref": { "name": "parquet_export" },
          "status": { "state": "skipped", "skip_reason": "upstream failed" } }
      ]
    }"#;
    let view = view_from_contract_bytes(json.as_bytes()).expect("build");

    let meta = &view.assets["file.p.build/out.parquet"];
    assert!(
        !meta.materialized,
        "a skipped producer leaves the asset unmaterialised"
    );
    assert_eq!(meta.row_count, None);

    let node = &view.graph.nodes["file.p.build/out.parquet"];
    assert!(
        node.issue.is_some(),
        "the unmaterialised asset carries an issue"
    );
    assert_ne!(
        node.kind,
        AssetKind::Dataset,
        "a skipped export is never the materialised sink"
    );
}

/// A table a step skipped as current left in place is there, though this run
/// did not write it: it is marked in place and carries no issue. A step that
/// failed, and a skip whose reason proves nothing, leave their tables as not
/// made.
#[test]
fn a_table_a_step_skipped_as_current_left_in_place_is_there() {
    let json = r#"{
      "contract_version": "b5/1",
      "run": { "run_id": "r", "protocol": { "name": "p" }, "outcome": "success" },
      "assets": [
        { "id": "table:kept", "kind": "table", "name": "kept", "row_count": 891,
          "produced_by": "load", "consumed_by": [] },
        { "id": "table:broken", "kind": "table", "name": "broken", "row_count": null,
          "produced_by": "break", "consumed_by": [] },
        { "id": "table:after", "kind": "table", "name": "after", "row_count": null,
          "produced_by": "later", "consumed_by": [] }
      ],
      "steps": [
        { "name": "load", "kind": "sql",
          "status": { "state": "skipped", "skip_reason": "hash_clean" } },
        { "name": "break", "kind": "sql", "status": { "state": "failed" } },
        { "name": "later", "kind": "sql",
          "status": { "state": "skipped", "skip_reason": "upstream failed" } }
      ]
    }"#;
    let view = view_from_contract_bytes(json.as_bytes()).expect("build");

    let kept = &view.assets["asset.p.kept"];
    assert!(kept.in_place, "a step skipped as current left its table");
    assert!(!kept.materialized, "this run did not write it");
    assert_eq!(kept.row_count, Some(891));
    assert_eq!(
        view.graph.nodes["asset.p.kept"].issue, None,
        "a table that is there has nothing to report"
    );

    for (id, step) in [("asset.p.broken", "break"), ("asset.p.after", "later")] {
        let meta = &view.assets[id];
        assert!(!meta.in_place && !meta.materialized, "{id} was not made");
        assert!(
            view.graph.nodes[id]
                .issue
                .as_deref()
                .is_some_and(|issue| issue.starts_with("not materialised") && issue.contains(step)),
            "{id} says it was not made"
        );
    }
}

/// A `parquet_export` destination skipped for a reason that proves the data
/// current (`hash_clean`, `precondition_fresh`, `precondition_modified_after`)
/// keeps its `Dataset` kind and carries no issue. A failed export, an export
/// skipped for an unproven reason, and an export whose state is unknown do not.
#[test]
fn an_export_skipped_as_current_keeps_its_dataset_kind() {
    let json = r#"{
      "contract_version": "b5/1",
      "run": { "run_id": "r", "protocol": { "name": "p" }, "outcome": "partial" },
      "assets": [
        { "id": "file:build/clean.parquet", "kind": "file", "name": "clean.parquet",
          "produced_by": "export_clean", "consumed_by": [] },
        { "id": "file:build/fresh.parquet", "kind": "file", "name": "fresh.parquet",
          "produced_by": "export_fresh", "consumed_by": [] },
        { "id": "file:build/modified.parquet", "kind": "file", "name": "modified.parquet",
          "produced_by": "export_modified", "consumed_by": [] },
        { "id": "file:build/failed.parquet", "kind": "file", "name": "failed.parquet",
          "produced_by": "export_failed", "consumed_by": [] },
        { "id": "file:build/unproven.parquet", "kind": "file", "name": "unproven.parquet",
          "produced_by": "export_unproven", "consumed_by": [] },
        { "id": "file:build/no_reason.parquet", "kind": "file", "name": "no_reason.parquet",
          "produced_by": "export_no_reason", "consumed_by": [] },
        { "id": "file:build/unknown.parquet", "kind": "file", "name": "unknown.parquet",
          "produced_by": "export_unknown", "consumed_by": [] }
      ],
      "steps": [
        { "name": "export_clean", "kind": "op",
          "op_ref": { "name": "parquet_export", "version_resolved": "1" },
          "status": { "state": "skipped", "skip_reason": "hash_clean" } },
        { "name": "export_fresh", "kind": "op",
          "op_ref": { "name": "parquet_export", "version_resolved": "1" },
          "status": { "state": "skipped", "skip_reason": "precondition_fresh" } },
        { "name": "export_modified", "kind": "op",
          "op_ref": { "name": "parquet_export", "version_resolved": "1" },
          "status": { "state": "skipped", "skip_reason": "precondition_modified_after" } },
        { "name": "export_failed", "kind": "op",
          "op_ref": { "name": "parquet_export", "version_resolved": "1" },
          "status": { "state": "failed" } },
        { "name": "export_unproven", "kind": "op",
          "op_ref": { "name": "parquet_export", "version_resolved": "1" },
          "status": { "state": "skipped", "skip_reason": "upstream failed" } },
        { "name": "export_no_reason", "kind": "op",
          "op_ref": { "name": "parquet_export", "version_resolved": "1" },
          "status": { "state": "skipped" } },
        { "name": "export_unknown", "kind": "op",
          "op_ref": { "name": "parquet_export", "version_resolved": "1" },
          "status": { "state": "not_run" } }
      ]
    }"#;
    let view = view_from_contract_bytes(json.as_bytes()).expect("build");

    for id in [
        "file.p.build/clean.parquet",
        "file.p.build/fresh.parquet",
        "file.p.build/modified.parquet",
    ] {
        let meta = &view.assets[id];
        assert!(meta.in_place, "{id} was left in place");
        assert!(!meta.materialized, "this run did not rewrite {id}");
        let node = &view.graph.nodes[id];
        assert_eq!(
            node.kind,
            AssetKind::Dataset,
            "{id} skipped as current must keep Dataset kind"
        );
        assert_eq!(node.issue, None, "{id} is in place and has no issue");
    }

    for id in [
        "file.p.build/failed.parquet",
        "file.p.build/unproven.parquet",
        "file.p.build/no_reason.parquet",
        "file.p.build/unknown.parquet",
    ] {
        let meta = &view.assets[id];
        assert!(!meta.in_place, "{id} was not proved current");
        assert_eq!(
            view.graph.nodes[id].kind,
            AssetKind::File,
            "{id} must not be re-kinded to Dataset"
        );
    }
}

#[test]
fn live_stream_folds_onto_step_state_authoritative_json_wins() {
    // The `.json` is the authoritative complete step set; the thinner `.jsonl`
    // only overlays live per-step state (last-line-wins) + the run outcome.
    let mut view = load_contract(&fixture(CONTRACT)).expect("load contract");
    assert!(
        view.steps.values().all(|s| s.live_state.is_none()),
        "no live state before fold"
    );

    let content = std::fs::read_to_string(fixture(STREAM)).expect("read stream");
    let stream = fold_stream(&content);
    apply_stream(&mut view, &stream);

    assert_eq!(view.steps["load"].live_state.as_deref(), Some("success"));
    assert_eq!(view.steps["tally"].live_state.as_deref(), Some("success"));
    assert!(view.run.complete, "run_complete is the reconcile signal");
    assert_eq!(view.run.outcome, Outcome::Success);

    // The one-shot loader wires the same fold.
    let loaded =
        load_contract_with_stream(&fixture(CONTRACT), Some(&fixture(STREAM))).expect("load");
    assert_eq!(loaded.steps["load"].live_state.as_deref(), Some("success"));
}

/// **A `b5/1` record reads**: arc's run record moved to `b5/1` when it began recording checks and
/// measures, and every field it added has a default, so the reader takes it as it takes `b4/1` and
/// passes over the new sections. The record is the real sample with those sections added.
#[test]
fn a_b5_record_with_checks_and_measures_reads() {
    let bytes = std::fs::read(fixture(CONTRACT)).expect("read fixture");
    let mut record: serde_json::Value = serde_json::from_slice(&bytes).expect("the sample is JSON");
    record["contract_version"] = "b5/1".into();
    record["run"]["checks"] = serde_json::json!({ "passed": 1, "warned": 0, "failed": 0 });
    let step = &mut record["steps"][0];
    step["check"] = serde_json::json!({
        "name": "no_dupes", "risk": "a key repeats", "severity": "error", "success": true,
        "rows_returned": 0, "sample": [], "sample_columns": [],
    });
    step["measure"] = serde_json::json!({ "values": { "table:widgets.row_count": 3 } });
    let b5 = serde_json::to_vec(&record).expect("it serialises");

    let view = view_from_contract_bytes(&b5).expect("a b5/1 record reads");
    let b4 = view_from_contract_bytes(&bytes).expect("the b4/1 sample reads");
    assert_eq!(view.run.outcome, b4.run.outcome);
    assert_eq!(
        view.graph.nodes.keys().collect::<Vec<_>>(),
        b4.graph.nodes.keys().collect::<Vec<_>>(),
        "the same graph as the b4/1 record it extends"
    );
}

#[test]
fn unsupported_contract_version_is_rejected() {
    let json = r#"{"contract_version":"z9/0","run":{"run_id":"r","protocol":{"name":"p"},"outcome":"success"},"assets":[],"steps":[]}"#;
    let err = view_from_contract_bytes(json.as_bytes()).expect_err("bad version rejected");
    assert!(
        matches!(err, Error::UnsupportedVersion { .. }),
        "got {err:?}"
    );
}

/// **A run contract's dashboard reaches the graph as a dashboard node**, fed by
/// the table the step that published it read — not as the produced file every
/// out-of-domain viz artefact is folded into.
///
/// And the table keeps it: a dashboard a contract named is the one
/// `add_generated_dashboard` returns for that table, and the node count stays
/// where it was, so a Protocol whose run authored a dashboard does not grow a second,
/// generated one.
#[test]
fn a_contract_dashboard_reaches_the_graph_as_a_dashboard_node() {
    let bytes = std::fs::read(fixture("dashboard_run.contract.json")).expect("read fixture");
    let contract = parse_contract(&bytes).expect("parse contract");
    let view = build_contract_view(&contract);

    let id = "asset.widgets_demo.widgets_overview";
    let node = view.graph.nodes.get(id).unwrap_or_else(|| {
        panic!(
            "the contract's dashboard is not a node of the graph: {:?}",
            view.graph.nodes.keys().collect::<Vec<_>>()
        )
    });
    assert_eq!(
        node.kind,
        AssetKind::Dashboard,
        "the contract's dashboard reached the graph as {:?}",
        node.kind
    );
    assert_eq!(node.label, "widgets_overview");
    assert_eq!(node.step.as_deref(), Some("publish"));
    let tally = "asset.widgets_demo.widget_tally";
    assert!(
        view.graph
            .edges
            .iter()
            .any(|e| e.from == tally && e.to == id && e.via.as_deref() == Some("publish")),
        "no edge from the table the publish step read into the dashboard: {:?}",
        view.graph.edges
    );

    let mut graph = view.graph.clone();
    let kept = brightfield_protocol::graph::add_generated_dashboard(&mut graph, &tally.to_string());
    assert_eq!(
        kept.as_deref(),
        Some(id),
        "the table's authored dashboard was not the one kept"
    );
    assert_eq!(
        graph.nodes.len(),
        view.graph.nodes.len(),
        "a generated dashboard was added beside the authored one"
    );
}

/// **A table with no authored dashboard is given the generated one's node**:
/// labelled `dashboard`, made by no step, and fed by one edge from the table
/// through no seam — so the outline sorts it after the table it reads.
///
/// A table the graph does not have is left alone, which is what a fold that
/// absorbed the table hands over.
#[test]
fn a_table_with_no_dashboard_is_given_the_generated_ones_node() {
    let bytes = std::fs::read(fixture(CONTRACT)).expect("read fixture");
    let view = build_contract_view(&parse_contract(&bytes).expect("parse contract"));
    let table = "asset.widgets_demo.widgets".to_string();

    let mut graph = view.graph.clone();
    let id = brightfield_protocol::graph::add_generated_dashboard(&mut graph, &table)
        .expect("a table of the graph is given a dashboard");
    assert_eq!(id, "dashboard.widgets_demo.widgets");
    let node = &graph.nodes[&id];
    assert_eq!(node.kind, AssetKind::Dashboard);
    assert_eq!(node.label, "dashboard");
    assert_eq!(node.step, None, "no step of the Protocol makes the page");
    let into: Vec<_> = graph.edges.iter().filter(|e| e.to == id).collect();
    assert_eq!(into.len(), 1, "one edge feeds the dashboard: {into:?}");
    assert_eq!(into[0].from, table);
    assert_eq!(into[0].via, None);

    let order = brightfield_protocol::panel::outline_rows(&graph, &Default::default(), None);
    let at = |want: &str| order.iter().position(|row| row.id == want);
    assert!(
        at(&table) < at(&id),
        "the dashboard does not sort after the table it reads"
    );

    let mut untouched = view.graph.clone();
    assert_eq!(
        brightfield_protocol::graph::add_generated_dashboard(
            &mut untouched,
            &"asset.widgets_demo.absent".to_string()
        ),
        None
    );
    assert_eq!(untouched.nodes.len(), view.graph.nodes.len());
}

/// The committed `hashed_run.contract.json` fixture carries one asset with a
/// recorded SHA-256 content hash alongside row count and byte size, and one
/// asset from the same run whose hash is null.
#[test]
fn hashed_run_fixture_carries_recorded_content_hash() {
    let view = load_contract(&fixture("hashed_run.contract.json")).expect("hashed contract loads");

    let orders = &view.assets["asset.orders_hashed.orders"];
    assert_eq!(orders.row_count, Some(120));
    assert_eq!(orders.bytes, Some(8192));
    assert_eq!(
        orders.content_hash.as_deref(),
        Some("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
    );
    assert!(orders.materialized);

    let summary = &view.assets["asset.orders_hashed.order_summary"];
    assert_eq!(summary.row_count, Some(4));
    assert_eq!(summary.bytes, None);
    assert_eq!(summary.content_hash, None);
    assert!(summary.materialized);
}
