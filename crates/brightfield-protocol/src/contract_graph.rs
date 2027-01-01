//! Build the crate's typed [`AssetGraph`] from the emitted Protocol+Run
//! contract — the default input, parallel to the manifest path in
//! [`graph::build_graph`](crate::graph::build_graph).
//!
//! The manifest path re-parses `arcform.yaml` + `models/*.sql` and infers
//! lineage from `with:`/`depends_on`/SQL. This path consumes the *emitted*
//! contract instead: the run already lists its assets (with `produced_by` /
//! `consumed_by`) and its steps (with per-statement `produces`/`reads`, op
//! refs, and status), so lineage is read, not inferred. What is re-derived here
//! is the crate's *finer view kind* from the contract's coarse `kind`, using
//! the same rules the manifest path applies — reusing
//! [`AssetKind`], [`Seam`], [`Edge`] and the [`GATE_OP`](crate::graph)/
//! [`EXPORT_OP`](crate::graph) vocabulary, so the same layout, family collapse,
//! and renderer draw both.
//!
//! ## Reconciliation (contract → crate model)
//! - **Ids.** Contract ids are flat (`table:widgets`, `file:build/x.parquet`).
//!   The crate namespaces by protocol: `asset.<proto>.<relation>` /
//!   `file.<proto>.<path>` / `source.<proto>.<url>`. Mapped from
//!   `run.protocol.name` + the asset kind + the flat id tail.
//! - **View kind.** The contract's coarse `table|model` becomes **Internal**
//!   when a relation is produced then read only within its own model file
//!   (from `sql.statements`) and no other step consumes it; a `parquet_export`
//!   dest that reaches no other export becomes the terminal **Dataset**;
//!   `finetype_validate` is a shield on its guarded edge, never a node.
//! - **Status.** An asset whose `produced_by` step failed, or was skipped
//!   without a freshness proof, is not materialised: flagged, and not
//!   re-kinded to the Dataset sink. One whose step was skipped as current is in
//!   place instead: an earlier run made it and it is still there, so it is not
//!   flagged and keeps the Dataset sink kind. Its
//!   `row_count` is whatever the record carries: arc measures the table a
//!   step skipped as current left in place, so a skipped step's table has a
//!   count, while one a failed step did not make is left uncounted. The `.json` is the authoritative complete step set; the
//!   `.jsonl` stream ([`apply_stream`]) only overlays live per-step state.
//! - **Order.** Contract assets arrive alphabetical; [`ContractView::order`]
//!   is a deterministic topological order over the edges.

use std::collections::{BTreeMap, BTreeSet};

use crate::contract::{
    Asset, CheckSection, ChecksSummary, Contract, ContractAssetKind, MeasureSection, Outcome,
    PossibleCopy, SkipReason, Step, StepKind, StepState,
};
use crate::graph::{
    AssetGraph, AssetId, AssetKind, AssetNode, Edge, Seam, SeamKind, StepId, EXPORT_OP, GATE_OP,
};
use crate::stream::StreamState;

/// Run-level header for the protocol view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunView {
    /// Stable run id (also the `.jsonl` basename).
    pub run_id: String,
    /// Protocol name — the id namespace.
    pub protocol: String,
    /// Overall outcome (refreshed from the live stream when folded).
    pub outcome: Outcome,
    /// RFC3339 start timestamp, when recorded.
    pub started_at: Option<String>,
    /// RFC3339 finish timestamp, when recorded.
    pub finished_at: Option<String>,
    /// `true` once the run is complete — the contract carries a `finished_at`,
    /// or the live stream folded a `run_complete` event.
    pub complete: bool,
    /// The run's parameters, each key with its value's JSON text, sorted by
    /// key: what [`crate::checks::previous_measures`] compares to find an
    /// earlier run of the same parameters.
    pub params: Vec<(String, String)>,
    /// Where each of [`Self::params`] got its value, by key, as the record names it
    /// (`cli`, `target`, `env` or `default`); a key whose record names none is absent.
    pub param_sources: BTreeMap<String, String>,
    /// How the run's checks fared, as the record counts them.
    pub checks: ChecksSummary,
    /// Files beside `arcform.yaml` that the run named as possible synced-drive
    /// copies and did not read, in record order.
    pub possible_copies: Vec<PossibleCopy>,
}

/// The execution-status channel a seam renders — the per-step run
/// status + live state, reduced to the handful of tints the
/// canvas draws. Kept beside the pure [`AssetGraph`] so the renderer can tint
/// seams without the graph carrying measurement. The honesty rule holds:
/// `Skipped` is its own tint, never `Ok`; an unrun step is never green.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeamStatus {
    /// No status recorded — unrun / unmeasured (never green).
    NotRun,
    /// Live stream says the step is in flight.
    Running,
    /// Terminal success.
    Ok,
    /// Skipped (fresh / hash-clean) — distinct from success.
    Skipped,
    /// Failed.
    Failed,
}

/// Per-step detail for the step panel — the fields the pure [`AssetGraph`]
/// deliberately does not carry (SQL text, status, live state, narrative label).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepView {
    /// Step name (the seam identity).
    pub name: StepId,
    /// Display label — `narrative.label` when present, else the name.
    pub label: String,
    /// Step kind.
    pub kind: StepKind,
    /// Terminal state from the authoritative `.json`.
    pub state: StepState,
    /// Latest raw state observed on the live `.jsonl` stream, once folded.
    pub live_state: Option<String>,
    /// Reason a step was skipped, when recorded.
    pub skip_reason: Option<String>,
    /// How many attempts the step took, when recorded.
    pub attempts: Option<u32>,
    /// The most attempts the run would have made, from the retry in force.
    pub max_attempts: Option<u32>,
    /// SQL text, for `sql` steps that carry it.
    pub sql_text: Option<String>,
    /// Operator name, for `op` steps.
    pub op: Option<String>,
    /// `true` for `finetype_validate` — a shield on its edge, not a node.
    pub gate: bool,
    /// When the step started, in milliseconds from the run's start, as the
    /// record measured it. `None` for a skipped step, and for a record written
    /// before arc measured it.
    pub start_ms: Option<u64>,
    /// How long the step took, in milliseconds, as the record measured it.
    /// `None` for a step that did not run.
    pub duration_ms: Option<u64>,
    /// The assets the step read, as the record's `consumed_by` lists them. A
    /// check or measure step makes nothing, so these are how the window
    /// finds the table it checks or measures.
    pub reads: BTreeSet<AssetId>,
    /// The step's place in the record, which lists steps in the order they ran.
    pub place: usize,
    /// The names of the tables the step made or changed, as the record lists
    /// each statement's. A `DELETE` has its table here and no edge in the graph.
    pub writes: BTreeSet<String>,
    /// What a check step found; `None` for other steps and for a check the
    /// run did not reach.
    pub check: Option<CheckSection>,
    /// What the step measured: a measure step's columns, and the built-in
    /// `table:<t>.row_count` and `table:<t>.bytes` of each table it made.
    pub measure: Option<MeasureSection>,
    /// Analytical stage for the step from `narrative.stage`, when present.
    pub stage: Option<String>,
    /// Whether `stage` was explicitly authored rather than defaulted from the operator.
    pub stage_authored: bool,
    /// Optional group name bundling related steps inside a stage.
    pub group: Option<String>,
    /// Short labels attached to the step.
    pub tags: Vec<String>,
}

/// A recorded number of seconds as whole milliseconds: `None` for a missing,
/// negative or non-finite value, which no timing can be drawn from.
pub(crate) fn millis(seconds: Option<f64>) -> Option<u64> {
    let seconds = seconds.filter(|s| s.is_finite() && *s >= 0.0)?;
    // A value past what a u64 of milliseconds holds saturates, and the
    // timings that add these saturate too.
    Some((seconds * 1000.0).round() as u64)
}

/// Measured / status fields for one asset — kept beside the pure
/// [`AssetGraph`] rather than on [`AssetNode`], which stays framework- and
/// measurement-free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetMeta {
    /// Row count when measured: `None` for a file, or a relation the record
    /// carries no count for, such as one a failed step did not make. A table a
    /// step skipped as current left in place is measured, so it has a count
    /// though `materialized` is `false`.
    pub row_count: Option<u64>,
    /// `true` when the run wrote the asset: its producing step succeeded (or
    /// it is an external input). A skipped/failed producer leaves this `false`
    /// even though the node still shows in the lineage.
    pub materialized: bool,
    /// `true` when the run left the asset as an earlier run made it: its
    /// producing step was skipped for a reason that proves the data current.
    /// Such an asset is there though `materialized` is `false`.
    pub in_place: bool,
    /// Size in bytes, when measured.
    pub bytes: Option<u64>,
    /// Content hash, when computed.
    pub content_hash: Option<String>,
    /// Coarse kind recorded by the run contract (`File`, `Directory`, `Remote`, `Table`, …).
    pub contract_kind: ContractAssetKind,
    /// Relative or absolute path (or remote URI for `Remote` assets) recorded by the run contract.
    pub path: Option<String>,
    /// Name of the step that produced this asset, when any.
    pub produced_by: Option<StepId>,
}

/// The built protocol view: the pure [`AssetGraph`] the layout/collapse/render
/// pipeline draws, plus the contract-derived detail the panels need.
#[derive(Debug, Clone)]
pub struct ContractView {
    /// The typed asset graph — feeds `collapse_families` → `layout` →
    /// `render_asset_graph`, exactly like the manifest path's graph.
    pub graph: AssetGraph,
    /// Run header.
    pub run: RunView,
    /// A deterministic topological order over the graph's nodes (assets arrive
    /// alphabetical; this orders the DAG by its edges).
    pub order: Vec<AssetId>,
    /// Per-step detail, keyed by step name.
    pub steps: BTreeMap<StepId, StepView>,
    /// Per-asset measured/status detail, keyed by crate asset id.
    pub assets: BTreeMap<AssetId, AssetMeta>,
}

impl StepView {
    /// The typed form of the recorded skip reason — see
    /// [`SkipReason`]. `None` when the step was
    /// not skipped (or the reason is deferred).
    #[must_use]
    pub fn skip_reason_kind(&self) -> Option<SkipReason> {
        self.skip_reason.as_deref().map(SkipReason::parse)
    }

    /// The seam's execution-status tint: the live stream state wins when the
    /// step is in flight, else the authoritative terminal `.json` state.
    #[must_use]
    pub fn seam_status(&self) -> SeamStatus {
        if let Some(live) = &self.live_state {
            match live.as_str() {
                "running" | "retrying" | "started" => return SeamStatus::Running,
                "succeeded" | "success" | "ok" => return SeamStatus::Ok,
                "failed" | "aborted" => return SeamStatus::Failed,
                "skipped" | "skipped_fresh" | "skipped_hash" => return SeamStatus::Skipped,
                _ => {}
            }
        }
        match self.state {
            StepState::Success => SeamStatus::Ok,
            StepState::Failed => SeamStatus::Failed,
            StepState::Skipped => SeamStatus::Skipped,
            StepState::Unknown => SeamStatus::NotRun,
        }
    }
}

impl ContractView {
    /// The per-step execution-status tint the canvas draws on each seam
    /// — surfacing the run status + live state in the
    /// interactive view. Keyed by step name, matching [`Edge::via`].
    #[must_use]
    pub fn seam_statuses(&self) -> BTreeMap<StepId, SeamStatus> {
        self.steps
            .iter()
            .map(|(name, s)| (name.clone(), s.seam_status()))
            .collect()
    }

    /// A deterministic fold of this run's per-asset content hashes — the
    /// value a data consumer (e.g. a live chart session) can compare across
    /// runs to learn that the content behind its sources changed. Two views
    /// whose assets carry the same hashes fold to the same string; any hash
    /// changing, appearing, or disappearing changes it. Assets are visited in
    /// their (already sorted) map order; an asset with no computed hash
    /// contributes a `-` placeholder so hash presence itself is part of the
    /// identity.
    #[must_use]
    pub fn content_fingerprint(&self) -> String {
        let mut out = String::new();
        for (id, meta) in &self.assets {
            out.push_str(id);
            out.push('=');
            out.push_str(meta.content_hash.as_deref().unwrap_or("-"));
            out.push('\n');
        }
        out
    }
}

/// The flat tail of a contract id (`table:widgets` → `widgets`).
fn flat_tail(id: &str) -> &str {
    id.split_once(':').map_or(id, |(_, rest)| rest)
}

/// Host portion of a URL, for SOURCE labels (mirrors the manifest path).
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split('/').next().unwrap_or(rest).to_string()
}

/// Map a contract asset to its namespaced crate id.
fn crate_asset_id(proto: &str, asset: &Asset) -> AssetId {
    let tail = flat_tail(&asset.id);
    match asset.kind {
        ContractAssetKind::Source => format!("source.{proto}.{tail}"),
        ContractAssetKind::File | ContractAssetKind::Directory | ContractAssetKind::Remote => {
            format!("file.{proto}.{tail}")
        }
        // Every relation-shaped asset lives under `asset.` (Table/Internal); the
        // node's kind carries the finer distinction.
        _ => format!("asset.{proto}.{tail}"),
    }
}

/// The node label per kind: SOURCE = host, FILE/DIRECTORY/REMOTE = its path or URI,
/// everything else the relation name.
fn node_label(asset: &Asset) -> String {
    match asset.kind {
        ContractAssetKind::Source => host_of(
            asset
                .path
                .as_deref()
                .unwrap_or_else(|| flat_tail(&asset.id)),
        ),
        ContractAssetKind::File | ContractAssetKind::Directory | ContractAssetKind::Remote => {
            flat_tail(&asset.id).to_string()
        }
        _ => asset.name.clone(),
    }
}

/// The seam kind for a contract step.
fn seam_kind(step: &Step) -> SeamKind {
    match step.kind {
        StepKind::Op => match &step.op_ref {
            Some(op) => SeamKind::Op {
                name: op.name.clone(),
                version: op.version(),
            },
            None => SeamKind::Opaque,
        },
        StepKind::Sql => SeamKind::Sql {
            model: step
                .sql
                .as_ref()
                .and_then(|b| b.model_path.clone())
                .unwrap_or_else(|| step.name.clone()),
        },
        StepKind::Check => SeamKind::Check {
            model: step
                .sql
                .as_ref()
                .and_then(|b| b.model_path.clone())
                .unwrap_or_else(|| step.name.clone()),
        },
        StepKind::Measure => SeamKind::Measure {
            model: step
                .sql
                .as_ref()
                .and_then(|b| b.model_path.clone())
                .unwrap_or_else(|| step.name.clone()),
        },
        StepKind::Command => SeamKind::Command,
        StepKind::Hook | StepKind::Block | StepKind::Wait | StepKind::Unknown => SeamKind::Opaque,
    }
}

/// A run's parameters as sorted `(key, JSON text of the value)` pairs. A
/// parameter with no key is left out, since nothing could match it.
fn run_params(params: &[crate::contract::Param]) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = params
        .iter()
        .filter_map(|p| {
            let key = p.key.clone()?;
            let value = p
                .value
                .as_ref()
                .map_or_else(|| "null".to_string(), ToString::to_string);
            Some((key, value))
        })
        .collect();
    pairs.sort();
    pairs
}

/// A relation is **Internal** when it is produced then read only inside its own
/// model file and no other step consumes it (mirrors the manifest path's
/// statement-level INTERNAL rule, read from the contract's `statements`).
fn is_internal(asset: &Asset, step_by_name: &BTreeMap<&str, &Step>) -> bool {
    if !matches!(
        asset.kind,
        ContractAssetKind::Table | ContractAssetKind::Model
    ) {
        return false;
    }
    let Some(producer) = asset.produced_by.as_deref() else {
        return false;
    };
    // A cross-step consumer disqualifies it — it is a durable TABLE.
    if asset.consumed_by.iter().any(|c| c != producer) {
        return false;
    }
    let Some(step) = step_by_name.get(producer) else {
        return false;
    };
    let Some(sql) = &step.sql else {
        return false;
    };
    let mut produced_at: Option<usize> = None;
    for (i, stmt) in sql.statements.iter().enumerate() {
        if produced_at.is_none() && stmt.produces.contains(&asset.name) {
            produced_at = Some(i);
            continue;
        }
        if let Some(pi) = produced_at {
            if i > pi && stmt.reads.contains(&asset.name) {
                return true;
            }
        }
    }
    false
}

/// Add a deduplicated `from -> to via` edge, dropping self-loops and edges
/// touching a node that does not exist.
fn add_edge(
    edges: &mut Vec<Edge>,
    seen: &mut BTreeSet<(AssetId, AssetId, Option<StepId>)>,
    nodes: &BTreeMap<AssetId, AssetNode>,
    from: &AssetId,
    to: &AssetId,
    via: &str,
) {
    if from == to || !nodes.contains_key(from) || !nodes.contains_key(to) {
        return;
    }
    let key = (from.clone(), to.clone(), Some(via.to_string()));
    if seen.insert(key) {
        edges.push(Edge {
            from: from.clone(),
            to: to.clone(),
            via: Some(via.to_string()),
            shield: false,
        });
    }
}

/// Resolve a SQL `reads` entry to a node id: a known relation name, else a
/// produced file path, else `None` (never fabricate a node from a config
/// string).
fn resolve_read(
    id_of_name: &BTreeMap<&str, AssetId>,
    nodes: &BTreeMap<AssetId, AssetNode>,
    proto: &str,
    read: &str,
) -> Option<AssetId> {
    if let Some(id) = id_of_name.get(read) {
        return Some(id.clone());
    }
    let file_id = format!("file.{proto}.{read}");
    nodes.contains_key(&file_id).then_some(file_id)
}

/// The asset a gate step guards. A gate consumes its schema file as well as the
/// Parquet file it checks, so the file its recorded `parquet:` value names is
/// taken first. A record without that value falls back to a consumed `.parquet`
/// file, then an asset some step produced, then the first id in order.
fn guarded_asset<'a>(contract: &'a Contract, step: &Step) -> Option<&'a Asset> {
    let named = step
        .resolved_with
        .as_ref()
        .and_then(|with| with.get("parquet"))
        .and_then(serde_json::Value::as_str);
    contract
        .assets
        .iter()
        .filter(|a| a.consumed_by.contains(&step.name))
        .min_by_key(|a| {
            let path = flat_tail(&a.id);
            let is_parquet = std::path::Path::new(path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("parquet"));
            (
                named != Some(path),
                !is_parquet,
                a.produced_by.is_none(),
                a.id.as_str(),
            )
        })
}

/// Build the [`ContractView`] from a parsed contract.
#[must_use]
pub fn build_contract_view(contract: &Contract) -> ContractView {
    let proto = contract.run.protocol.name.clone();

    let step_by_name: BTreeMap<&str, &Step> = contract
        .steps
        .iter()
        .map(|s| (s.name.as_str(), s))
        .collect();

    // Contract id -> crate id, and relation name -> crate id (statements speak
    // in relation names). First asset for a name wins (deterministic order).
    let mut id_of: BTreeMap<&str, AssetId> = BTreeMap::new();
    let mut id_of_name: BTreeMap<&str, AssetId> = BTreeMap::new();
    for asset in &contract.assets {
        let id = crate_asset_id(&proto, asset);
        id_of.insert(asset.id.as_str(), id.clone());
        id_of_name.entry(asset.name.as_str()).or_insert(id);
    }

    // Nodes + per-asset meta. Base kind from the coarse contract kind, refined
    // to INTERNAL here; the DATASET re-kind waits until edges exist (below).
    let mut nodes: BTreeMap<AssetId, AssetNode> = BTreeMap::new();
    let mut assets: BTreeMap<AssetId, AssetMeta> = BTreeMap::new();
    for asset in &contract.assets {
        let id = id_of[asset.id.as_str()].clone();
        let mut kind = match asset.kind {
            ContractAssetKind::Source => AssetKind::Source,
            ContractAssetKind::File | ContractAssetKind::Directory | ContractAssetKind::Remote => {
                AssetKind::File
            }
            ContractAssetKind::Table | ContractAssetKind::Model => AssetKind::Table,
            // A dashboard carries a spec of its own and is drawn as the node it
            // is — not folded into a produced file, which is what reached the
            // spine as `file` before the graph had a kind for it.
            ContractAssetKind::Dashboard => AssetKind::Dashboard,
            // The other out-of-domain viz artifacts — surface them as produced
            // files.
            ContractAssetKind::ChartSpec
            | ContractAssetKind::Metrics
            | ContractAssetKind::Unknown => AssetKind::File,
        };
        if is_internal(asset, &step_by_name) {
            kind = AssetKind::Internal;
        }
        // Producer status: materialised only when the producing step succeeded
        // (or there is no producer, an external input). A failed producer, or a
        // skip whose reason proves nothing, leaves the asset unmaterialised,
        // flagged, and out of the Dataset re-kind below; a skip as current
        // leaves it in place instead.
        let producer = asset
            .produced_by
            .as_deref()
            .and_then(|p| step_by_name.get(p));
        let producer_state = producer.map(|s| s.status.state);
        let materialized = !matches!(producer_state, Some(StepState::Skipped | StepState::Failed));
        // A step skipped as current left what an earlier run made, so its
        // asset is there and has nothing to report. A skip whose reason proves
        // nothing is not taken as that.
        let in_place = producer.is_some_and(|step| {
            step.status.state == StepState::Skipped
                && step
                    .status
                    .skip_reason_kind()
                    .is_some_and(SkipReason::proves_fresh)
        });
        let issue = match producer_state {
            _ if in_place => None,
            Some(StepState::Skipped) => Some(format!(
                "not materialised: step {} skipped",
                asset.produced_by.as_deref().unwrap_or("?")
            )),
            Some(StepState::Failed) => Some(format!(
                "not materialised: step {} failed",
                asset.produced_by.as_deref().unwrap_or("?")
            )),
            _ => None,
        };
        nodes.insert(
            id.clone(),
            AssetNode {
                id: id.clone(),
                kind,
                label: node_label(asset),
                step: asset.produced_by.clone(),
                family_count: None,
                issue,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );
        assets.insert(
            id,
            AssetMeta {
                row_count: asset.row_count,
                materialized,
                in_place,
                bytes: asset.bytes,
                content_hash: asset.content_hash.clone(),
                contract_kind: asset.kind,
                path: asset.path.clone().or_else(|| {
                    (asset.kind == ContractAssetKind::Remote).then(|| asset.name.clone())
                }),
                produced_by: asset.produced_by.clone(),
            },
        );
    }

    // Seams — one per step, in contract order (collapse needs the order).
    let mut seams: BTreeMap<StepId, Seam> = BTreeMap::new();
    for (index, step) in contract.steps.iter().enumerate() {
        let narrative = step.narrative.as_ref();
        seams.insert(
            step.name.clone(),
            Seam {
                step: step.name.clone(),
                index,
                kind: seam_kind(step),
                gate: step.op_name() == Some(GATE_OP),
                description: narrative
                    .and_then(|n| n.doc.as_deref())
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .map(str::to_string),
                stage: narrative.and_then(|n| n.stage.clone()),
                stage_authored: narrative.is_some_and(|n| n.stage_authored),
                group: narrative.and_then(|n| n.group.clone()),
                tags: narrative.map(|n| n.tags.clone()).unwrap_or_default(),
                command: None,
                gate_target: None,
            },
        );
    }

    // Edges: asset -> asset via the step between them. SQL steps use the
    // per-statement reads/produces for intra-step lineage (staged -> cleaned);
    // op/command steps wire every consumed asset to every produced asset.
    let mut edges: Vec<Edge> = Vec::new();
    let mut seen: BTreeSet<(AssetId, AssetId, Option<StepId>)> = BTreeSet::new();
    for step in &contract.steps {
        if seams[&step.name].gate {
            continue; // a gate is a shield on an edge, never a lineage seam
        }
        let produced: BTreeSet<AssetId> = contract
            .assets
            .iter()
            .filter(|a| a.produced_by.as_deref() == Some(step.name.as_str()))
            .map(|a| id_of[a.id.as_str()].clone())
            .collect();
        let consumed: BTreeSet<AssetId> = contract
            .assets
            .iter()
            .filter(|a| a.consumed_by.contains(&step.name))
            .map(|a| id_of[a.id.as_str()].clone())
            .collect();

        if let (StepKind::Sql, Some(sql)) = (step.kind, step.sql.as_ref()) {
            let mut covered: BTreeSet<AssetId> = BTreeSet::new();
            let mut first_target: Option<AssetId> = None;
            for stmt in &sql.statements {
                for produce in &stmt.produces {
                    let Some(target) = id_of_name.get(produce.as_str()).cloned() else {
                        continue;
                    };
                    for read in &stmt.reads {
                        if let Some(from) = resolve_read(&id_of_name, &nodes, &proto, read) {
                            add_edge(&mut edges, &mut seen, &nodes, &from, &target, &step.name);
                            covered.insert(from);
                        }
                    }
                    if first_target.is_none() {
                        first_target = Some(target.clone());
                    }
                }
            }
            // Cross-step inputs the statements didn't already read (depends_on-
            // style file/table inputs) wire into the step's first product.
            if let Some(target) = &first_target {
                for from in &consumed {
                    if !covered.contains(from) {
                        add_edge(&mut edges, &mut seen, &nodes, from, target, &step.name);
                    }
                }
            }
        } else {
            for from in &consumed {
                for to in &produced {
                    add_edge(&mut edges, &mut seen, &nodes, from, to, &step.name);
                }
            }
        }
    }

    // Gates: shield every edge into the guarded asset and record its id on the
    // gate seam. Also record the target tabular asset for nodeless
    // check/measure seams to match the manifest graph path.
    for step in &contract.steps {
        if seams[&step.name].gate {
            let target = guarded_asset(contract, step).map(|a| id_of[a.id.as_str()].clone());
            for edge in &mut edges {
                if target.as_ref() == Some(&edge.to) {
                    edge.shield = true;
                }
            }
            if let Some(seam) = seams.get_mut(&step.name) {
                seam.gate_target = target;
            }
        } else if matches!(step.kind, StepKind::Check | StepKind::Measure) {
            let target = step
                .sql
                .as_ref()
                .and_then(|sql| {
                    sql.statements
                        .iter()
                        .flat_map(|stmt| stmt.reads.iter())
                        .find_map(|read| {
                            resolve_read(&id_of_name, &nodes, &proto, read)
                                .filter(|id| nodes.get(id).is_some_and(|n| n.kind.is_tabular()))
                                .or_else(|| {
                                    nodes
                                        .iter()
                                        .find(|(_, node)| {
                                            node.kind.is_tabular()
                                                && node.label.eq_ignore_ascii_case(read)
                                        })
                                        .map(|(id, _)| id.clone())
                                })
                        })
                })
                .or_else(|| {
                    contract
                        .assets
                        .iter()
                        .filter(|a| a.consumed_by.contains(&step.name))
                        .map(|a| id_of[a.id.as_str()].clone())
                        .find(|id| nodes.get(id).is_some_and(|n| n.kind.is_tabular()))
                });
            if let Some(seam) = seams.get_mut(&step.name) {
                seam.gate_target = target;
            }
        }
    }

    // Dataset sink: a parquet_export dest that reaches no OTHER export dest
    // through the lineage (a describe/validate sidecar produces no export, so
    // it leaves the terminal the sink) and whose producer either succeeded or
    // skipped as current (leaving the dataset in place). This is the same
    // transitive rule the manifest path applies.
    let export_steps: BTreeSet<&str> = contract
        .steps
        .iter()
        .filter(|s| s.op_name() == Some(EXPORT_OP))
        .map(|s| s.name.as_str())
        .collect();
    let export_dests: BTreeSet<AssetId> = contract
        .assets
        .iter()
        .filter(|a| {
            a.produced_by
                .as_deref()
                .is_some_and(|p| export_steps.contains(p))
        })
        .map(|a| id_of[a.id.as_str()].clone())
        .collect();
    let mut forward: BTreeMap<AssetId, BTreeSet<AssetId>> = BTreeMap::new();
    for edge in &edges {
        forward
            .entry(edge.from.clone())
            .or_default()
            .insert(edge.to.clone());
    }
    let reaches_other_export = |start: &AssetId| -> bool {
        let mut stack = vec![start.clone()];
        let mut visited: BTreeSet<AssetId> = BTreeSet::new();
        while let Some(node) = stack.pop() {
            for succ in forward.get(&node).into_iter().flatten() {
                if succ != start && export_dests.contains(succ) {
                    return true;
                }
                if visited.insert(succ.clone()) {
                    stack.push(succ.clone());
                }
            }
        }
        false
    };
    for asset in &contract.assets {
        let Some(producer) = asset.produced_by.as_deref() else {
            continue;
        };
        if !export_steps.contains(producer) {
            continue;
        }
        let id = id_of[asset.id.as_str()].clone();
        // A failed export, or a skip whose reason proves nothing, is not a
        // materialised sink; an export skipped as current left the dataset in
        // place from an earlier run.
        let producer_succeeded =
            step_by_name.get(producer).map(|s| s.status.state) == Some(StepState::Success);
        let in_place = assets.get(&id).is_some_and(|meta| meta.in_place);
        if !producer_succeeded && !in_place {
            continue;
        }
        if !reaches_other_export(&id) {
            if let Some(node) = nodes.get_mut(&id) {
                node.kind = AssetKind::Dataset;
            }
        }
    }

    // Per-step detail.
    let steps: BTreeMap<StepId, StepView> = contract
        .steps
        .iter()
        .enumerate()
        .map(|(place, step)| {
            (
                step.name.clone(),
                StepView {
                    name: step.name.clone(),
                    label: step.label(),
                    kind: step.kind,
                    state: step.status.state,
                    live_state: None,
                    skip_reason: step.status.skip_reason.clone(),
                    attempts: step.attempts,
                    max_attempts: step.retry.as_ref().and_then(|r| r.max_attempts),
                    sql_text: step.sql.as_ref().and_then(|b| b.sql_text.clone()),
                    op: step.op_name().map(str::to_string),
                    gate: step.op_name() == Some(GATE_OP),
                    start_ms: millis(step.start_sec),
                    duration_ms: millis(step.duration_sec),
                    reads: contract
                        .assets
                        .iter()
                        .filter(|a| a.consumed_by.contains(&step.name))
                        .map(|a| id_of[a.id.as_str()].clone())
                        .collect(),
                    place,
                    writes: contract
                        .assets
                        .iter()
                        .filter(|a| a.produced_by.as_deref() == Some(step.name.as_str()))
                        .map(|a| a.name.clone())
                        .chain(
                            step.sql
                                .iter()
                                .flat_map(|sql| &sql.statements)
                                .flat_map(|statement| statement.produces.iter().cloned()),
                        )
                        .collect(),
                    check: step.check.clone(),
                    measure: step.measure.clone(),
                    stage: step.narrative.as_ref().and_then(|n| n.stage.clone()),
                    stage_authored: step.narrative.as_ref().is_some_and(|n| n.stage_authored),
                    group: step.narrative.as_ref().and_then(|n| n.group.clone()),
                    tags: step
                        .narrative
                        .as_ref()
                        .map(|n| n.tags.clone())
                        .unwrap_or_default(),
                },
            )
        })
        .collect();

    let order = topological_order(&nodes, &edges);

    let graph = AssetGraph {
        protocol: proto.clone(),
        nodes,
        seams,
        edges,
        first_producers: BTreeMap::new(),
    };

    let run = RunView {
        run_id: contract.run.run_id.clone(),
        protocol: proto,
        outcome: contract.run.outcome,
        started_at: contract.run.started_at.clone(),
        finished_at: contract.run.finished_at.clone(),
        complete: contract.run.finished_at.is_some(),
        params: run_params(&contract.run.params),
        param_sources: contract
            .run
            .params
            .iter()
            .filter_map(|p| Some((p.key.clone()?, p.source.clone()?)))
            .collect(),
        checks: contract.run.checks,
        possible_copies: contract.run.protocol.possible_copies.clone(),
    };

    ContractView {
        graph,
        run,
        order,
        steps,
        assets,
    }
}

/// A deterministic topological order over the graph's nodes (Kahn's algorithm,
/// ties by id). Assets arrive alphabetical in the contract; this orders them by
/// the edges so the renderer/consumer can walk the DAG upstream → downstream.
fn topological_order(nodes: &BTreeMap<AssetId, AssetNode>, edges: &[Edge]) -> Vec<AssetId> {
    let mut succ: BTreeMap<AssetId, BTreeSet<AssetId>> = BTreeMap::new();
    let mut indegree: BTreeMap<AssetId, usize> =
        nodes.keys().map(|k| (k.clone(), 0usize)).collect();
    let mut pair_seen: BTreeSet<(AssetId, AssetId)> = BTreeSet::new();
    for edge in edges {
        if edge.from == edge.to || !nodes.contains_key(&edge.from) || !nodes.contains_key(&edge.to)
        {
            continue;
        }
        if pair_seen.insert((edge.from.clone(), edge.to.clone())) {
            succ.entry(edge.from.clone())
                .or_default()
                .insert(edge.to.clone());
            *indegree.get_mut(&edge.to).expect("edge target is a node") += 1;
        }
    }
    let mut ready: BTreeSet<AssetId> = indegree
        .iter()
        .filter(|&(_k, d)| *d == 0)
        .map(|(k, _d)| k.clone())
        .collect();
    let mut out: Vec<AssetId> = Vec::with_capacity(nodes.len());
    while let Some(id) = ready.iter().next().cloned() {
        ready.remove(&id);
        out.push(id.clone());
        if let Some(succs) = succ.get(&id) {
            for s in succs {
                let d = indegree.get_mut(s).expect("successor counted");
                *d -= 1;
                if *d == 0 {
                    ready.insert(s.clone());
                }
            }
        }
    }
    // Nodes caught in a cycle (malformed input) fall in deterministically.
    for k in nodes.keys() {
        if !out.contains(k) {
            out.push(k.clone());
        }
    }
    out
}

/// The steps an edit to `seeds` drags stale, through the asset lineage: every
/// step other than a seed that reads — directly or transitively — an asset a
/// seed produces. Editing step 2 of a seven-step chain returns steps 3..7,
/// with nothing run and nothing recomputed.
///
/// This is the *representation-side* mirror of the runner's own downstream
/// propagation (its staleness pass drags dependents of a stale step stale the
/// same way). The runner remains the only thing that **computes** staleness —
/// from fingerprints, at run time; this walk only says which previews an edit
/// invalidates, so a surface can label them *before* any run happens.
///
/// Steps that produce nothing (a gate is a shield with no lineage seam; a
/// pure side-effect command has no products) have no previewed data to
/// mislabel, and do not extend the walk.
#[must_use]
pub fn downstream_steps(graph: &AssetGraph, seeds: &BTreeSet<StepId>) -> BTreeSet<StepId> {
    // Each step's products (the nodes recording it as producer)…
    let mut products: BTreeMap<StepId, Vec<AssetId>> = BTreeMap::new();
    for node in graph.nodes.values() {
        if let Some(step) = &node.step {
            products
                .entry(step.clone())
                .or_default()
                .push(node.id.clone());
        }
    }
    // …and each asset's readers (the `via` steps of its outgoing edges).
    let mut readers: BTreeMap<AssetId, BTreeSet<StepId>> = BTreeMap::new();
    for edge in &graph.edges {
        if let Some(via) = &edge.via {
            readers
                .entry(edge.from.clone())
                .or_default()
                .insert(via.clone());
        }
    }
    // Alternate step → products → readers. A step dragged stale re-runs
    // whole, so ALL of its products join the frontier — not only the ones an
    // edge happened to reach it through.
    let mut reached: BTreeSet<StepId> = seeds.clone();
    let mut queue: Vec<StepId> = seeds.iter().cloned().collect();
    while let Some(step) = queue.pop() {
        for asset in products.get(&step).into_iter().flatten() {
            for reader in readers.get(asset).into_iter().flatten() {
                if reached.insert(reader.clone()) {
                    queue.push(reader.clone());
                }
            }
        }
    }
    &reached - seeds
}

/// Fold a run's live `.jsonl` [`StreamState`] onto a built view: each step in
/// the stream gets its `live_state` set (last-line-wins), and the run outcome /
/// completion are refreshed. Steps absent from the thinner stream keep their
/// authoritative `.json` state.
pub fn apply_stream(view: &mut ContractView, stream: &StreamState) {
    for (name, step) in &mut view.steps {
        if let Some(entry) = stream.steps.get(name) {
            step.live_state = Some(entry.state.clone());
        }
    }
    if let Some(outcome) = stream.outcome {
        view.run.outcome = outcome;
    }
    if stream.complete {
        view.run.complete = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::parse_contract;

    /// A seven-step chain: s1 → a1 → s2 → a2 → … → s7 → a7, every step a
    /// clean success except s4, which the runner skipped hash-clean.
    fn chain_contract() -> Contract {
        let mut assets = String::new();
        let mut steps = String::new();
        for i in 1..=7 {
            let consumed_by = if i < 7 {
                format!(r#"["s{}"]"#, i + 1)
            } else {
                "[]".to_string()
            };
            assets.push_str(&format!(
                r#"{}{{ "id": "table:a{i}", "name": "a{i}", "kind": "table",
                     "produced_by": "s{i}", "consumed_by": {consumed_by} }}"#,
                if i > 1 { "," } else { "" },
            ));
            let reads = if i > 1 {
                format!(r#"["a{}"]"#, i - 1)
            } else {
                "[]".to_string()
            };
            let status = if i == 4 {
                r#"{ "state": "skipped", "skip_reason": "hash_clean" }"#
            } else {
                r#"{ "state": "success" }"#
            };
            steps.push_str(&format!(
                r#"{}{{ "name": "s{i}", "kind": "sql",
                     "sql": {{ "model_path": "models/s{i}.sql",
                               "sql_hash": "h{i}",
                               "statements": [ {{ "produces": ["a{i}"], "reads": {reads} }} ] }},
                     "status": {status} }}"#,
                if i > 1 { "," } else { "" },
            ));
        }
        let json = format!(
            r#"{{ "contract_version": "b4/1",
                  "run": {{ "run_id": "r1", "protocol": {{ "name": "chain" }},
                            "outcome": "success" }},
                  "assets": [{assets}], "steps": [{steps}] }}"#
        );
        parse_contract(json.as_bytes()).expect("chain contract parses")
    }

    /// A run record read alone gives each step's reason from its
    /// `narrative.doc`, trimmed; a blank doc, or none, is no reason.
    #[test]
    fn a_records_narrative_doc_is_the_steps_reason() {
        let mut contract = chain_contract();
        let doc = |text: &str| {
            Some(crate::contract::Narrative {
                label: None,
                stage: None,
                stage_authored: false,
                group: None,
                tags: Vec::new(),
                doc: Some(text.to_string()),
            })
        };
        contract.steps[0].narrative = doc("  So the chart reads typed numbers  ");
        contract.steps[1].narrative = doc("   ");
        let view = build_contract_view(&contract);
        let reason = |step: &str| view.graph.seams[step].description.clone();
        assert_eq!(
            reason("s1").as_deref(),
            Some("So the chart reads typed numbers")
        );
        assert_eq!(reason("s2"), None);
        assert_eq!(reason("s3"), None);
    }

    /// The content fingerprint is deterministic across identical views,
    /// changes when any asset's hash changes or a hash is first computed, and
    /// is insensitive to nothing else.
    #[test]
    fn content_fingerprint_tracks_asset_hashes() {
        let mut a = build_contract_view(&chain_contract());
        let b = build_contract_view(&chain_contract());
        assert_eq!(
            a.content_fingerprint(),
            b.content_fingerprint(),
            "identical views fold identically"
        );

        let before = a.content_fingerprint();
        let first = a.assets.keys().next().expect("assets present").clone();
        a.assets.get_mut(&first).expect("meta").content_hash = Some("abc123".to_string());
        let after = a.content_fingerprint();
        assert_ne!(before, after, "a newly computed hash changes the fold");

        a.assets.get_mut(&first).expect("meta").content_hash = Some("abc124".to_string());
        assert_ne!(
            after,
            a.content_fingerprint(),
            "a changed hash changes the fold"
        );
    }

    /// Editing step 2 drags steps 3..7 — and only them — in the
    /// representation: nothing runs, nothing is recomputed, the walk merely
    /// follows the lineage the contract already recorded. The runner's own
    /// staleness pass does the same drag at run time; this is its
    /// representation-side mirror.
    #[test]
    fn editing_a_step_drags_every_downstream_step_and_nothing_upstream() {
        let view = build_contract_view(&chain_contract());
        let seeds: BTreeSet<StepId> = ["s2".to_string()].into();
        let dragged = downstream_steps(&view.graph, &seeds);
        let expect: BTreeSet<StepId> = ["s3", "s4", "s5", "s6", "s7"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(
            dragged, expect,
            "s3..s7 dragged; s1 untouched; s2 is the seed"
        );

        // The sink drags nothing; the head drags everything.
        assert!(downstream_steps(&view.graph, &["s7".to_string()].into()).is_empty());
        assert_eq!(
            downstream_steps(&view.graph, &["s1".to_string()].into()).len(),
            6
        );
    }

    /// Two seeds union their drags, and a seed downstream of another seed
    /// stays a seed — never double-reported as dragged.
    #[test]
    fn multiple_edits_union_their_downstream_drags() {
        let view = build_contract_view(&chain_contract());
        let seeds: BTreeSet<StepId> = ["s2".to_string(), "s5".to_string()].into();
        let dragged = downstream_steps(&view.graph, &seeds);
        let expect: BTreeSet<StepId> = ["s3", "s4", "s6", "s7"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(dragged, expect, "seeds are excluded from their own drag");
    }

    /// The typed skip reason survives the view build: s4's hash-clean skip is
    /// readable off its `StepView`, typed, exactly as the contract recorded it.
    #[test]
    fn a_step_view_exposes_its_typed_skip_reason() {
        use crate::contract::SkipReason;
        let view = build_contract_view(&chain_contract());
        assert_eq!(
            view.steps["s4"].skip_reason_kind(),
            Some(SkipReason::HashClean)
        );
        assert!(view.steps["s4"]
            .skip_reason_kind()
            .is_some_and(SkipReason::proves_fresh));
        assert_eq!(view.steps["s3"].skip_reason_kind(), None);
    }

    /// The record's per-step timing reaches the step's view: when it started
    /// within the run and how long it took, and nothing for a step the record
    /// gives no time to.
    #[test]
    fn a_step_view_carries_its_recorded_start_and_duration() {
        let json = r#"{ "contract_version": "b5/1",
            "run": { "run_id": "r1", "protocol": { "name": "timed" }, "outcome": "success" },
            "assets": [],
            "steps": [
              { "name": "load", "kind": "sql", "status": { "state": "success" },
                "start_sec": 0.25, "duration_sec": 2.3 },
              { "name": "tally", "kind": "sql", "status": { "state": "skipped" },
                "start_sec": null, "duration_sec": null },
              { "name": "older", "kind": "sql", "status": { "state": "success" },
                "duration_sec": 1.0 }
            ] }"#;
        let view = build_contract_view(&parse_contract(json.as_bytes()).expect("parses"));
        assert_eq!(view.steps["load"].start_ms, Some(250));
        assert_eq!(view.steps["load"].duration_ms, Some(2300));
        assert_eq!(view.steps["tally"].start_ms, None);
        assert_eq!(view.steps["tally"].duration_ms, None);
        assert_eq!(
            view.steps["older"].start_ms, None,
            "a record from before start_sec"
        );
        assert_eq!(view.steps["older"].duration_ms, Some(1000));
    }

    #[test]
    fn contract_view_propagates_narrative_stage_group_and_tags() {
        let json = r#"{ "contract_version": "b5/1",
            "run": { "run_id": "r1", "protocol": { "name": "staged" }, "outcome": "success" },
            "assets": [],
            "steps": [
              { "name": "prep_join", "kind": "sql", "status": { "state": "success" },
                "narrative": {
                  "label": "Prep",
                  "stage": "join",
                  "stage_authored": true,
                  "group": "sec_entities",
                  "tags": ["plumbing", "pre-join"],
                  "doc": "Combines keys"
                } },
              { "name": "fetch_raw", "kind": "op", "status": { "state": "success" },
                "narrative": {
                  "label": "Fetch",
                  "stage": "acquire"
                } },
              { "name": "plain", "kind": "sql", "status": { "state": "success" } }
            ] }"#;
        let view = build_contract_view(&parse_contract(json.as_bytes()).expect("parses"));

        let prep_seam = &view.graph.seams["prep_join"];
        let prep_step = &view.steps["prep_join"];
        assert_eq!(prep_seam.stage.as_deref(), Some("join"));
        assert!(prep_seam.stage_authored);
        assert_eq!(prep_seam.group.as_deref(), Some("sec_entities"));
        assert_eq!(
            prep_seam.tags,
            vec!["plumbing".to_string(), "pre-join".to_string()]
        );
        assert_eq!(prep_step.stage.as_deref(), Some("join"));
        assert!(prep_step.stage_authored);
        assert_eq!(prep_step.group.as_deref(), Some("sec_entities"));
        assert_eq!(
            prep_step.tags,
            vec!["plumbing".to_string(), "pre-join".to_string()]
        );

        let fetch_seam = &view.graph.seams["fetch_raw"];
        let fetch_step = &view.steps["fetch_raw"];
        assert_eq!(fetch_seam.stage.as_deref(), Some("acquire"));
        assert!(!fetch_seam.stage_authored);
        assert_eq!(fetch_seam.group, None);
        assert!(fetch_seam.tags.is_empty());
        assert_eq!(fetch_step.stage.as_deref(), Some("acquire"));
        assert!(!fetch_step.stage_authored);
        assert_eq!(fetch_step.group, None);
        assert!(fetch_step.tags.is_empty());

        let plain_seam = &view.graph.seams["plain"];
        let plain_step = &view.steps["plain"];
        assert_eq!(plain_seam.stage, None);
        assert!(!plain_seam.stage_authored);
        assert_eq!(plain_seam.group, None);
        assert!(plain_seam.tags.is_empty());
        assert_eq!(plain_step.stage, None);
        assert!(!plain_step.stage_authored);
        assert_eq!(plain_step.group, None);
        assert!(plain_step.tags.is_empty());
    }

    #[test]
    fn check_gate_target_prefers_sql_reads_before_consumed_by_matching_manifest_path() {
        use crate::graph::build_graph;
        use crate::manifest::parse_manifest_str;
        use crate::stage::{classify_graph, ClassificationInput, ResolvedStage};

        let yaml = r#"
name: check_parity
steps:
  - name: load_customers
    sql: models/load_customers.sql
    stage: acquire
  - name: build_orders
    sql: models/build_orders.sql
  - name: check_orders_vs_raw
    check: checks/check_orders_vs_raw.sql
    risk: orders missing customer records
    depends_on: [load_customers, build_orders]
"#;
        let manifest = parse_manifest_str(yaml).expect("parse manifest");
        let mut raw = BTreeMap::new();
        raw.insert(
            "load_customers".to_string(),
            Ok("CREATE TABLE raw_customers AS SELECT 1 AS id;".to_string()),
        );
        raw.insert(
            "build_orders".to_string(),
            Ok("CREATE TABLE orders AS SELECT 1 AS id, 10 AS amount;".to_string()),
        );
        raw.insert(
            "check_orders_vs_raw".to_string(),
            Ok("SELECT * FROM orders LEFT JOIN raw_customers ON orders.id = raw_customers.id WHERE raw_customers.id IS NULL;".to_string()),
        );
        let m_graph = build_graph(&manifest, &raw);

        // Contract lists `raw_customers` before `orders` in `assets`, while
        // `check_orders_vs_raw`'s SQL reads `orders` first. `check_sql_only`
        // appears in no tabular asset's `consumed_by`, relying on
        // `sql.statements[].reads`. `check_consumed_fallback` has no SQL
        // statements and falls back to `consumed_by`.
        let contract_json = r#"{
          "contract_version": "b5/1",
          "run": { "run_id": "r1", "protocol": { "name": "check_parity" }, "outcome": "success" },
          "assets": [
            { "id": "table:raw_customers", "kind": "table", "name": "raw_customers",
              "produced_by": "load_customers",
              "consumed_by": ["check_orders_vs_raw", "check_consumed_fallback"] },
            { "id": "table:orders", "kind": "table", "name": "orders",
              "produced_by": "build_orders",
              "consumed_by": ["check_orders_vs_raw"] }
          ],
          "steps": [
            { "name": "load_customers", "kind": "sql", "status": { "state": "success" },
              "narrative": { "stage": "acquire", "stage_authored": true } },
            { "name": "build_orders", "kind": "sql", "status": { "state": "success" } },
            { "name": "check_orders_vs_raw", "kind": "check", "status": { "state": "success" },
              "sql": { "statements": [{ "reads": ["orders", "raw_customers"], "produces": [] }] } },
            { "name": "check_sql_only", "kind": "check", "status": { "state": "success" },
              "sql": { "statements": [{ "reads": ["orders"], "produces": [] }] } },
            { "name": "check_consumed_fallback", "kind": "check", "status": { "state": "success" } }
          ]
        }"#;
        let c_view = build_contract_view(&parse_contract(contract_json.as_bytes()).expect("parse"));

        let orders_id = "asset.check_parity.orders".to_string();
        let raw_customers_id = "asset.check_parity.raw_customers".to_string();

        assert_eq!(
            m_graph.seams["check_orders_vs_raw"].gate_target.as_ref(),
            Some(&orders_id)
        );
        assert_eq!(
            c_view.graph.seams["check_orders_vs_raw"]
                .gate_target
                .as_ref(),
            Some(&orders_id),
            "contract path must prefer SQL statement read order over consumed_by order"
        );
        assert_eq!(
            c_view.graph.seams["check_sql_only"].gate_target.as_ref(),
            Some(&orders_id),
            "SQL reads resolve gate_target when consumed_by lists no tabular asset"
        );
        assert_eq!(
            c_view.graph.seams["check_consumed_fallback"]
                .gate_target
                .as_ref(),
            Some(&raw_customers_id),
            "consumed_by remains fallback when a check has no SQL statement reads"
        );

        let sql_sources = BTreeMap::new();
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql_sources,
            source_steps: &source_steps,
        };
        let m_class = classify_graph(&m_graph, &input);
        let c_class = classify_graph(&c_view.graph, &input);

        assert_eq!(
            m_class.node_stages.get(&raw_customers_id),
            Some(&ResolvedStage::Acquire)
        );
        assert_eq!(
            m_class.node_stages.get(&orders_id),
            Some(&ResolvedStage::Shape)
        );
        assert_eq!(
            c_class.node_stages.get(&raw_customers_id),
            Some(&ResolvedStage::Acquire)
        );
        assert_eq!(
            c_class.node_stages.get(&orders_id),
            Some(&ResolvedStage::Shape)
        );

        assert_eq!(
            m_class.step_stages.get("check_orders_vs_raw"),
            Some(&ResolvedStage::Shape)
        );
        assert_eq!(
            c_class.step_stages.get("check_orders_vs_raw"),
            Some(&ResolvedStage::Shape)
        );
        assert_eq!(
            c_class.step_stages.get("check_sql_only"),
            Some(&ResolvedStage::Shape)
        );
        assert_eq!(
            c_class.step_stages.get("check_consumed_fallback"),
            Some(&ResolvedStage::Acquire)
        );
    }

    #[test]
    fn contract_view_preserves_possible_copies_from_run_record() {
        let json = r#"{
            "contract_version": "b5/1",
            "run": {
                "run_id": "r1",
                "protocol": {
                    "name": "synced",
                    "possible_copies": [
                        { "file": "arcform (conflicted copy).yaml", "warning": "copy 1" },
                        { "file": "arcform-DESKTOP.yaml", "warning": "copy 2" }
                    ]
                },
                "outcome": "success"
            },
            "assets": [],
            "steps": []
        }"#;
        let view = build_contract_view(&parse_contract(json.as_bytes()).expect("parses"));
        assert_eq!(
            view.run.possible_copies,
            vec![
                PossibleCopy {
                    file: "arcform (conflicted copy).yaml".to_string(),
                    warning: "copy 1".to_string(),
                },
                PossibleCopy {
                    file: "arcform-DESKTOP.yaml".to_string(),
                    warning: "copy 2".to_string(),
                },
            ]
        );
    }
}
