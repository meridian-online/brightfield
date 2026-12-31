//! Protocol run -> typed asset graph -> deterministic layout.
//!
//! The asset-first protocol view's headless spine: derive the typed asset-
//! lineage graph (data states are nodes, steps shrink to seams), collapse
//! parameterised step families, and lay the graph out with a hand-ported
//! deterministic Sugiyama pass.
//!
//! **Two inputs, one model.** The **default** input is the arcform Protocol+Run
//! JSON contract emitted by `arc run` ([`contract`] structs, [`contract_graph`]
//! builder): the run already lists its assets and steps, so the view renders a
//! real run — with per-asset row counts, per-step status, and a live `.jsonl`
//! stream ([`stream`]) folded on top. The [`manifest`] path (an arcform
//! `arcform.yaml` + its `models/*.sql`, loaded and validated by the `arc`
//! crate itself — see the module docs) is the **gated offline/fixture
//! fallback** — it infers the same graph without a run, for demos and tests.
//! Both produce the crate's one [`AssetGraph`]/[`Seam`]/[`Edge`] model, so the
//! same layout, family collapse, and renderer draw either.
//!
//! **Framework-free by contract:** no UI framework, no vello — pure data + geometry,
//! so `brightfield-render` can draw the result and the whole pipeline is
//! unit-testable without pixels. (The graph/layout path does not open a
//! database; [`cte_measure`] is the opt-in read-only DuckDB probe for CTE
//! `DESCRIBE` schemas and `EXPLAIN` row estimates.) The graph/layout path uses
//! `BTreeMap`/`BTreeSet`/`Vec` (no `HashMap`) so coordinates stay deterministic.
//!
//! **Dependency chain:** `brightfield-sql` (statement parse) -> this crate ->
//! `brightfield-render` (asset_scene) -> `brightfield-shell` (the Protocol
//! panel and the headless shot).

pub mod chart_file;
pub mod chart_history;
pub mod chart_text;
pub mod checks;
pub mod collapse;
pub mod contract;
pub mod contract_graph;
pub mod cte;
pub mod cte_measure;
pub mod display;
pub mod error;
pub mod filter;
pub mod graph;
pub mod layout;
pub mod manifest;
pub mod marks;
pub mod nav;
pub mod panel;
pub mod path;
pub mod preview;
pub mod protocol_history;
pub mod report_file;
pub mod selector;
pub mod sheet;
pub mod silver;
pub mod sql_assets;
pub mod stage;
pub mod stream;

use std::fs;
use std::path::Path;

pub use chart_history::{
    move_file_versions, pending_steps_in, record_unsaved, without_pending_steps, ChartChange,
    ChartVersion, ChartVersions, HistoryStore, NotListed, NotRecorded, PendingStep, VersionChange,
    VersionList, Who, PENDING_STEPS_HEADING,
};
pub use chart_text::{write_chart_edit, ChartTextRefusal};
pub use collapse::{
    collapse_families, collapse_families_except, families, fold_graph, topological_stage_bands,
    FamilyTile, FoldState, FoldedGraph, GroupBand, StageBand, AUTO_FOLD_STEP_THRESHOLD,
};
pub use contract::{
    parse_contract, Contract, PossibleCopy, SkipReason, SUPPORTED_CONTRACT_FAMILIES,
    SUPPORTED_CONTRACT_VERSION,
};
pub use contract_graph::{
    apply_stream, build_contract_view, downstream_steps, AssetMeta, ContractView, RunView,
    SeamStatus, StepView,
};
pub use cte::{contract_sql, cte_id, explode_ctes, manifest_sql};
pub use cte_measure::{
    cte_probes, format_estimated_rows, measure_ctes_in_db, measure_ctes_in_db_cancellable,
    measure_ctes_on_connection, CteColumn, CteMeasureOutcome, CteMeasurement, CteProbe,
    DEFAULT_CTE_MEASURE_DEADLINE,
};
pub use error::Error;
pub use filter::{
    evaluate_filter, step_matches_filter, FilterMatches, FilterSignals, FilterState,
    LineageDirection,
};
pub use graph::{
    build_graph_from_reading, build_graph_from_reading_unmarked, degrades, AssetGraph, AssetKind,
    AssetNode, Degradation, Degrade, Edge, Seam, SeamKind,
};
pub use layout::{layout, Flow, Layout, LayoutConfig};
pub use manifest::{
    is_protocol_manifest, parse_manifest_str, Manifest, Step, StepExt, MANIFEST_FILENAME,
};
pub use nav::{Dir, FoldOutcome, ProtocolNav};
pub use panel::{
    inspector_for, inspector_for_with_cte, kind_label, outline_order, outline_rows, step_facts_for,
    InspectorFacts, OutlineRow, StepFacts,
};
pub use selector::{
    parse_query, HopBound, QueryExpr, SelectorAtom, SelectorClause, SelectorIssue, StatusFilter,
};
pub use sheet::{StepRow, StepsSheet, UP_TO_DATE};
pub use stage::{
    classify_graph, rollup_kinds, ClassificationInput, GraphClassification, KindBadge,
    PlumbingDrawer, PlumbingKind, ResolvedStage,
};
pub use stream::{fold_stream, StreamReader, StreamState};

/// Build a [`ContractView`] from raw Protocol+Run contract bytes — the default
/// entry point. Enforces the supported `contract_version` family.
///
/// # Errors
/// - [`Error::Parse`] if the bytes are not a structurally valid contract.
/// - [`Error::UnsupportedVersion`] if `contract_version` is outside the
///   [`SUPPORTED_CONTRACT_FAMILIES`].
pub fn view_from_contract_bytes(bytes: &[u8]) -> Result<ContractView, Error> {
    let contract = parse_contract(bytes)?;
    if !contract.is_supported_version() {
        return Err(Error::UnsupportedVersion {
            found: contract.contract_version,
        });
    }
    Ok(build_contract_view(&contract))
}

/// Load a contract file into a [`ContractView`].
///
/// # Errors
/// [`Error::Io`] if the file cannot be read, else the errors of
/// [`view_from_contract_bytes`].
pub fn load_contract(path: &Path) -> Result<ContractView, Error> {
    let bytes = fs::read(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    view_from_contract_bytes(&bytes)
}

/// Load a contract file and, when a live `.jsonl` stream path is given, fold it
/// onto the view's step states (last-line-wins per step; the `.json` is the
/// authoritative complete step set).
///
/// # Errors
/// The errors of [`load_contract`]; a stream that cannot be read surfaces as
/// [`Error::Io`], while a missing stream file is not an error (no live state).
pub fn load_contract_with_stream(
    contract_path: &Path,
    stream_path: Option<&Path>,
) -> Result<ContractView, Error> {
    let mut view = load_contract(contract_path)?;
    if let Some(stream_path) = stream_path {
        let mut reader = StreamReader::open(stream_path);
        let state = reader.poll().map_err(|source| Error::Io {
            path: stream_path.to_path_buf(),
            source,
        })?;
        apply_stream(&mut view, state);
    }
    Ok(view)
}
