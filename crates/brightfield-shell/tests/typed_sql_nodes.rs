//! A statement typed in the palette and not yet saved is a step of the
//! Protocol: the graph draws its node and its table, the spine lists both at
//! the foot of what they read and marks them not recorded, and a grid over its
//! table previews the steps it reads and no others.
//!
//! The data file is the housing start's own, written into a folder of this
//! test's own and opened the way a window opens it.

use std::path::{Path, PathBuf};

use brightfield_engine::{
    preview_row_count_stoppable, FileReader, PreviewBounds, PreviewExtensions, PreviewOp,
    PreviewStop,
};
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::generated::{
    preview_chain, preview_chain_reading, GeneratedProtocol, GeneratedStep, KnownOperation,
    StepEffect,
};
use brightfield_shell::one_step::OneStepProtocol;
use brightfield_shell::protocol::{ProtocolModel, SpineMarker, SpineRole, SpineRow};
use brightfield_shell::starts;
use brightfield_shell::typed_sql::TypedStep;
use brightfield_shell::window::{Boot, MeridianApp};

const BY_AGE: &str = "select house_age, count(*) as n\nfrom california_housing\ngroup by house_age";

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-typed-sql-nodes-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The Protocol a window opened over the housing file holds, in a folder with
/// no manifest yet.
fn source() -> OneStepProtocol {
    let dir = TempDir::new();
    let data = dir.path().join(starts::HOUSING_FILE);
    std::fs::write(&data, include_bytes!("data/california_housing.parquet"))
        .expect("the housing file writes");
    let boot = Boot::data_file(&data.to_string_lossy()).expect("the housing file opens");
    let app = MeridianApp::headless(boot, Mode::Light);
    // The folder goes when this returns. A folder with no manifest is read as
    // the source's own one step, which is what a gone folder reads as too.
    app.protocol_model()
        .source()
        .cloned()
        .expect("a data file's Protocol has a source")
}

fn typed(name: &str, statement: &str, reads: &[&str]) -> TypedStep {
    TypedStep {
        name: name.to_string(),
        statement: statement.to_string(),
        reads: reads.iter().map(|r| (*r).to_string()).collect(),
        rows: None,
        operation: None,
        check: None,
        patch: None,
        operator: None,
        extensions: Vec::new(),
        join_config: None,
        command: None,
        destination: None,
    }
}

/// The rows the last step of `chain` makes, previewed from the housing file.
fn rows_of(chain: &[(String, PreviewOp)]) -> u64 {
    let data =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing.parquet");
    let stop = PreviewStop::default();
    preview_row_count_stoppable(
        &data,
        FileReader::Parquet,
        "california_housing",
        chain,
        PreviewBounds::new(&stop),
        PreviewExtensions::none(),
    )
    .expect("the chain previews")
}

fn filter_step(name: &str, condition: &str) -> GeneratedStep {
    GeneratedStep {
        name: name.to_string(),
        effect: StepEffect::Operation(KnownOperation::FilterRows),
        on: "california_housing".to_string(),
        reads: vec!["california_housing".to_string()],
        argument: condition.to_string(),
        extensions: Vec::new(),
    }
}

#[test]
fn a_typed_step_and_its_table_stand_at_the_spines_foot_marked_not_recorded() {
    let model = ProtocolModel::new(
        source()
            .inputs_with_typed(&[typed(
                "california_housing_sql_by_house_age",
                BY_AGE,
                &["california_housing"],
            )])
            .unwrap(),
        Flow::Vertical,
    );
    let spine = model.spine();
    let step = spine
        .iter()
        .position(|r| r.step_id() == Some("california_housing_sql_by_house_age"))
        .unwrap();
    assert_eq!(
        (
            spine[step].role,
            spine[step].marker,
            spine[step].kind.as_str()
        ),
        (SpineRole::Asset, SpineMarker::Unrecorded, "table")
    );
    // The list draws a row's state as its mark, and a typed step's mark reads
    // as any step not run, so the row says where a step that ran says what
    // it made.
    assert_eq!(spine[step].output.as_deref(), Some("not recorded"));
    assert!(
        spine
            .iter()
            .position(|r| r.label == "california_housing")
            .unwrap()
            < step
    );
    assert!(model.is_viewable(
        model
            .node_of_step_table("california_housing_sql_by_house_age")
            .unwrap()
    ));
}

/// **A typed step is listed by its kind, so it and its table do not read as one
/// name twice.** The step's table takes the step's name, and the spine lists a
/// step above the table it makes, so a row for each by name read as the same
/// entry listed twice. The step's row says `sql`, as the load step's says
/// `load` above its table, and keeps its name as the row's identity.
#[test]
fn a_typed_step_named_as_its_table_is_listed_by_its_kind() {
    let name = "california_housing_sql";
    let model = ProtocolModel::new(
        source()
            .inputs_with_typed(&[typed(
                name,
                "SELECT * FROM california_housing",
                &["california_housing"],
            )])
            .unwrap(),
        Flow::Vertical,
    );
    let spine = model.spine();
    let step = spine
        .iter()
        .position(|r| r.step_id() == Some(name))
        .expect("the typed step has a row");
    assert_eq!(
        (spine[step].role, spine[step].shown()),
        (SpineRole::Asset, name),
        "a 1:1 typed step merges with its table into one row under the name"
    );
    for pair in spine.windows(2) {
        assert_ne!(
            pair[0].shown(),
            pair[1].shown(),
            "two rows running down the spine read the same: {:?}",
            spine.iter().map(SpineRow::shown).collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_chain_of_typed_steps_reads_in_the_order_made() {
    let inputs = source()
        .inputs_with_typed(&[
            typed("a_sql", BY_AGE, &["california_housing"]),
            typed("b_sql", "from a_sql select house_age", &["a_sql"]),
        ])
        .unwrap();
    let g = inputs.generated.as_ref().unwrap();
    assert_eq!(
        g.steps.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["a_sql", "b_sql"]
    );
    assert_eq!(
        preview_chain(g, "b_sql")
            .unwrap()
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>(),
        ["a_sql", "b_sql"]
    );
}

#[test]
fn a_from_first_statement_still_makes_a_node() {
    let model = ProtocolModel::new(
        source()
            .inputs_with_typed(&[typed(
                "t_sql",
                "from california_housing select house_age order by house_age",
                &["california_housing"],
            )])
            .unwrap(),
        Flow::Vertical,
    );
    assert!(model
        .node_of_step_table("t_sql")
        .is_some_and(|n| model.is_viewable(n)));
}

#[test]
fn a_typed_steps_row_count_shows_once_it_is_known() {
    let mut model = ProtocolModel::new(
        source()
            .inputs_with_typed(&[typed("a_sql", BY_AGE, &["california_housing"])])
            .unwrap(),
        Flow::Vertical,
    );
    model.set_typed_rows("a_sql", 52);
    let spine = model.spine();
    let row = spine.iter().find(|r| r.label == "a_sql").unwrap();
    assert_eq!(row.kind, "table \u{b7} 52 rows");
    assert_eq!(row.row_count, Some(52));
    // The list draws `output`, which still says no file records the step.
    assert_eq!(row.output.as_deref(), Some("not recorded"));
}

#[test]
fn a_preview_chain_leaves_out_a_step_its_target_does_not_read() {
    // A generated filter on the load, and a typed step that reads only the load.
    let g = GeneratedProtocol {
        data: PathBuf::from(starts::HOUSING_FILE),
        dir: PathBuf::from("."),
        root_table: "california_housing".to_string(),
        steps: vec![
            filter_step("f", "house_age > 28"),
            typed("a_sql", BY_AGE, &["california_housing"]).as_generated(),
        ],
        load_extensions: Vec::new(),
        extension_pins: Default::default(),
    };
    assert_eq!(
        preview_chain(&g, "a_sql").unwrap(),
        vec![(
            "a_sql".to_string(),
            PreviewOp::Statement(BY_AGE.to_string())
        )]
    );
}

#[test]
fn a_statement_over_two_branches_previews_each_from_the_table_it_reads() {
    // Two filters of the load, which part its rows between them, and a
    // statement that puts them back together: each filter must read the load,
    // not the step listed before it in the chain.
    let g = GeneratedProtocol {
        data: PathBuf::from(starts::HOUSING_FILE),
        dir: PathBuf::from("."),
        root_table: "california_housing".to_string(),
        steps: vec![
            filter_step("old", "house_age > 28"),
            filter_step("young", "house_age <= 28"),
            typed(
                "both_sql",
                "select * from old union all select * from young",
                &["old", "young"],
            )
            .as_generated(),
        ],
        load_extensions: Vec::new(),
        extension_pins: Default::default(),
    };
    let chain = preview_chain(&g, "both_sql").unwrap();
    assert_eq!(rows_of(&chain), rows_of(&[]));
}

#[test]
fn a_statement_typed_over_a_folder_reads_each_branch_as_made() {
    // A filter that branches off the load still reads the load when it is
    // read after a step that does not: `young` follows `old` in the folder,
    // and both read the load.
    let g = GeneratedProtocol {
        data: PathBuf::from(starts::HOUSING_FILE),
        dir: PathBuf::from("."),
        root_table: "california_housing".to_string(),
        steps: vec![
            filter_step("old", "house_age > 28"),
            filter_step("young", "house_age <= 28"),
        ],
        load_extensions: Vec::new(),
        extension_pins: Default::default(),
    };
    let both = ["old".to_string(), "young".to_string()];
    let mut chain = preview_chain_reading(&g.root_table, &g.steps, &both);
    assert_eq!(
        chain.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        ["old", "young"]
    );
    chain.push((
        "typed".to_string(),
        PreviewOp::Statement("select * from young".to_string()),
    ));
    assert_eq!(
        rows_of(&chain),
        rows_of(&preview_chain(&g, "young").unwrap())
    );
    let young = preview_chain_reading(&g.root_table, &g.steps, &["YOUNG".to_string()]);
    assert_eq!(
        young.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        ["young"],
        "a step the statement does not read is left out"
    );
}

/// **A run's record of the recorded steps leaves a typed step in the Steps
/// sheet.** The record's own sheet lists only the steps it ran, so a sheet
/// taken from it whole drops the step typed since: the spine and the graph
/// still draw it, and the sheet would not.
#[test]
fn a_run_record_leaves_the_typed_step_in_the_sheet() {
    let dir = TempDir::new();
    let data = dir.path().join(starts::HOUSING_FILE);
    std::fs::write(&data, include_bytes!("data/california_housing.parquet"))
        .expect("the housing file writes");
    let boot = Boot::data_file(&data.to_string_lossy()).expect("the housing file opens");
    let source = MeridianApp::headless(boot, Mode::Light)
        .protocol_model()
        .source()
        .cloned()
        .expect("a data file's Protocol has a source");
    let runs = brightfield_shell::run::runs_dir(dir.path());
    std::fs::create_dir_all(&runs).expect("the runs directory");
    std::fs::write(
        runs.join("20261016-000000-load.json"),
        r#"{
  "contract_version": "b4/1",
  "run": {
    "run_id": "20261016-000000-load", "attempt_id": null,
    "protocol": { "name": "california_housing", "manifest_sha256": null, "dir": null },
    "engine": null, "params": [], "started_at": null,
    "finished_at": "2026-10-16T00:00:00Z", "outcome": "success"
  },
  "assets": [
    { "id": "table:california_housing", "kind": "table", "name": "california_housing",
      "path": null, "bytes": null, "row_count": 16640, "content_hash": null,
      "produced_by": "load", "consumed_by": [] }
  ],
  "steps": [
    { "name": "load", "kind": "sql", "op_ref": null, "resolved_with": null, "sql": null,
      "status": { "state": "success", "skip_reason": null },
      "attempts": 1, "duration_sec": null, "retry": null, "timeout_sec": null,
      "io": null, "ingress_meta": null, "narrative": null }
  ]
}"#,
    )
    .expect("the record writes");

    let model = ProtocolModel::new(
        source
            .inputs_with_typed(&[typed(
                "california_housing_sql_by_house_age",
                BY_AGE,
                &["california_housing"],
            )])
            .unwrap(),
        Flow::Vertical,
    );
    assert!(
        model.run().is_some(),
        "the record was not read as this Protocol's run"
    );
    let sheet: Vec<(String, String)> = model
        .sheet()
        .rows()
        .iter()
        .map(|r| (r.name.clone(), r.status.to_string()))
        .collect();
    assert_eq!(sheet[0], ("load".to_string(), "ok".to_string()));
    assert_eq!(
        sheet
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["load", "california_housing_sql_by_house_age"]
    );
}
