//! Deserialize model for the arcform Protocol+Run JSON contract
//! (`contract_version` `"b5/1"`, and the `"b4/1"` it extends) — the stable, emitted shape brightfield
//! consumes instead of re-parsing a manifest and its `models/*.sql`.
//!
//! `arc run` writes `build/.arcform/runs/<run_id>.json` (this document) plus a
//! live `<run_id>.jsonl` stream ([`crate::stream`]). The emitter fills some
//! fields eagerly and leaves the *measured*/*resolved* ones (`bytes`,
//! `content_hash`, `path`, `start_sec`, `skip_reason`, `resolved_with`,
//! `ingress_meta`, `io.*`, `narrative.*`) `null`/absent in early phases, so
//! every such field is an `Option<T>` or a `#[serde(default)]` collection.
//! Deserialization must never fail merely because a not-yet-populated field is
//! absent — unknown keys are ignored (serde's default).
//!
//! The enum-typed tags (`outcome`, asset `kind`, step `kind`, step `state`)
//! each carry an `Unknown` catch-all so a forward-compatible emitter that adds a
//! variant does not break an older reader.
//!
//! The coarse asset `kind` here (`source|file|table|model|…`) is deliberately
//! NOT the crate's finer [`graph::AssetKind`](crate::graph::AssetKind); the
//! [`contract_graph`](crate::contract_graph) builder re-derives the finer view
//! kind from run signals. This module names its coarse enum
//! [`ContractAssetKind`] to keep the two apart.

use serde::Deserialize;

/// The `contract_version` this reader is written against. Treated as an opaque
/// scheme tag; the loader accepts any version under the families in
/// [`SUPPORTED_CONTRACT_FAMILIES`].
pub const SUPPORTED_CONTRACT_VERSION: &str = "b5/1";

/// Accepted `contract_version` family prefixes. `b5/` is `b4/` with the checks
/// and measures arc records added, and `b6/` adds blocks and waits, each with a
/// default, so earlier records still read.
pub const SUPPORTED_CONTRACT_FAMILIES: &[&str] = &["b4/", "b5/", "b6/"];

/// Top-level Protocol+Run contract document.
#[derive(Debug, Clone, Deserialize)]
pub struct Contract {
    /// Opaque scheme tag, e.g. `"b5/1"`.
    pub contract_version: String,
    /// Run-level metadata.
    pub run: Run,
    /// Assets produced or consumed by the run — the graph's data states.
    #[serde(default)]
    pub assets: Vec<Asset>,
    /// Steps executed by the run — the seams between data states.
    #[serde(default)]
    pub steps: Vec<Step>,
}

impl Contract {
    /// `true` when `contract_version` is under one of the supported families.
    #[must_use]
    pub fn is_supported_version(&self) -> bool {
        SUPPORTED_CONTRACT_FAMILIES
            .iter()
            .any(|family| self.contract_version.starts_with(family))
    }

    /// Look up an asset by its flat contract id (`"table:widgets"`).
    #[must_use]
    pub fn asset(&self, id: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.id == id)
    }

    /// Look up a step by name.
    #[must_use]
    pub fn step(&self, name: &str) -> Option<&Step> {
        self.steps.iter().find(|s| s.name == name)
    }
}

/// Outcome of the run as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Every step succeeded.
    Success,
    /// The run failed.
    Error,
    /// The run completed with a mix of succeeded/failed/skipped steps.
    Partial,
    /// A variant not known to this reader.
    #[serde(other)]
    Unknown,
}

/// Run-level metadata block.
#[derive(Debug, Clone, Deserialize)]
pub struct Run {
    /// Stable id for the run; also the basename of the live `.jsonl` stream.
    pub run_id: String,
    /// Id of this attempt within the run.
    #[serde(default)]
    pub attempt_id: Option<String>,
    /// The protocol (pipeline definition) that was run.
    pub protocol: Protocol,
    /// Engine versions the run executed against.
    #[serde(default)]
    pub engine: Option<Engine>,
    /// Effective run parameters.
    #[serde(default)]
    pub params: Vec<Param>,
    /// RFC3339 start timestamp, when recorded (second resolution).
    #[serde(default)]
    pub started_at: Option<String>,
    /// RFC3339 finish timestamp, when recorded (second resolution).
    #[serde(default)]
    pub finished_at: Option<String>,
    /// Overall outcome.
    pub outcome: Outcome,
    /// How the run's checks fared. A record written before arc ran checks
    /// reads with every count zero.
    #[serde(default)]
    pub checks: ChecksSummary,
}

/// How many of a run's checks passed, warned and failed, as arc counts them:
/// a check whose query did not run counts as failed whatever its severity.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ChecksSummary {
    /// Checks whose query returned no rows.
    #[serde(default)]
    pub passed: u32,
    /// `warn` checks whose query returned rows.
    #[serde(default)]
    pub warned: u32,
    /// `error` checks whose query returned rows, and checks that did not run.
    #[serde(default)]
    pub failed: u32,
}

impl ChecksSummary {
    /// The number of checks the run recorded.
    #[must_use]
    pub const fn total(self) -> u32 {
        self.passed + self.warned + self.failed
    }
}

/// Identity of the protocol (pipeline definition) that produced the run.
#[derive(Debug, Clone, Deserialize)]
pub struct Protocol {
    /// Human name of the protocol — the namespace for every derived asset id.
    pub name: String,
    /// Content hash of the protocol manifest, when computed.
    #[serde(default)]
    pub manifest_sha256: Option<String>,
    /// Source directory of the protocol, when recorded.
    #[serde(default)]
    pub dir: Option<String>,
    /// Each other file beside `arcform.yaml` whose name suggests a synced drive
    /// set it aside after a save conflict, which the run did not read.
    #[serde(default)]
    pub possible_copies: Vec<PossibleCopy>,
}

/// A file beside the Protocol's file whose name says it may be a copy a synced
/// drive set aside when two people saved the Protocol (one whose name starts
/// with `arcform` and ends with `.yaml`), which the run did not read.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PossibleCopy {
    /// The file's name, as it sits in the Protocol's directory.
    pub file: String,
    /// The warning the run printed for it on standard error.
    #[serde(default)]
    pub warning: String,
}

/// Engine version fingerprint.
#[derive(Debug, Clone, Deserialize)]
pub struct Engine {
    /// Runner/engine version.
    #[serde(default)]
    pub arc: Option<String>,
    /// Embedded DuckDB version.
    #[serde(default)]
    pub duckdb: Option<String>,
}

/// One effective run parameter.
#[derive(Debug, Clone, Deserialize)]
pub struct Param {
    /// Parameter name.
    #[serde(default)]
    pub key: Option<String>,
    /// Parameter value (any JSON scalar/structure).
    #[serde(default)]
    pub value: Option<serde_json::Value>,
    /// Where the value came from (default / cli / env / …).
    #[serde(default)]
    pub source: Option<String>,
}

/// Coarse kind of an asset as recorded in the contract. NOT the crate's finer
/// [`graph::AssetKind`](crate::graph::AssetKind) — see the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractAssetKind {
    /// External input the run reads but does not produce.
    Source,
    /// A file on disk.
    File,
    /// A directory tree on disk (for example a partitioned `COPY ... TO` output).
    Directory,
    /// A remote object-store or web URI written by a step (for example `s3://...`).
    Remote,
    /// A base table.
    Table,
    /// A derived (modelled) table.
    Model,
    /// A visualisation spec.
    ChartSpec,
    /// A metrics artifact.
    Metrics,
    /// A dashboard artifact — a composed page with a spec of its own, drawn
    /// as the graph's [`graph::AssetKind::Dashboard`](crate::graph::AssetKind::Dashboard).
    Dashboard,
    /// A variant not known to this reader.
    #[serde(other)]
    Unknown,
}

/// An asset produced or consumed by the run — a data state (graph node).
#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    /// Flat contract id, e.g. `"table:widgets"` / `"file:build/x.parquet"`.
    pub id: String,
    /// Coarse kind.
    pub kind: ContractAssetKind,
    /// Human name / short label (a relation name for tables).
    pub name: String,
    /// Path on disk, when materialised (deferred → `null`).
    #[serde(default)]
    pub path: Option<String>,
    /// Size in bytes, when measured (deferred → `null`).
    #[serde(default)]
    pub bytes: Option<u64>,
    /// Row count, when measured. `null` is overloaded (a file has none; a
    /// not-materialised relation has none) — disambiguated by kind + status.
    #[serde(default)]
    pub row_count: Option<u64>,
    /// Content hash, when computed (deferred → `null`).
    #[serde(default)]
    pub content_hash: Option<String>,
    /// Name of the step that produced this asset, if any (sources have none).
    /// May name a step whose `status.state` is `skipped`/`failed` — cross-
    /// reference the step before treating the asset as materialised.
    #[serde(default)]
    pub produced_by: Option<String>,
    /// Names of steps that consume this asset.
    #[serde(default)]
    pub consumed_by: Vec<String>,
}

/// Kind of a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepKind {
    /// A SQL model step.
    Sql,
    /// A named operator invocation.
    Op,
    /// A shell command.
    Command,
    /// A lifecycle hook.
    Hook,
    /// A check: one query that returns the rows that are wrong, and passes
    /// when it returns none. Its entry carries a [`CheckSection`].
    Check,
    /// A measure: one query that returns one row of named numbers. Its entry
    /// carries a [`MeasureSection`].
    Measure,
    /// A block holding inner steps (list, condition, or retry).
    Block,
    /// A wait step.
    Wait,
    /// A variant not known to this reader.
    #[serde(other)]
    Unknown,
}

/// Terminal state of a step as recorded in the contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    /// Step completed successfully.
    Success,
    /// Step failed.
    Failed,
    /// Step was skipped.
    Skipped,
    /// A variant not known to this reader.
    #[serde(other)]
    Unknown,
}

/// One executed step — the transform that shrinks to a seam.
#[derive(Debug, Clone, Deserialize)]
pub struct Step {
    /// Step name (unique within a run; matches the `.jsonl` `step` field).
    pub name: String,
    /// What kind of step this is.
    pub kind: StepKind,
    /// Operator reference, for `op` steps.
    #[serde(default)]
    pub op_ref: Option<OpRef>,
    /// Free-form resolution record (deferred → `null`).
    #[serde(default)]
    pub resolved_with: Option<serde_json::Value>,
    /// SQL detail, for `sql` steps.
    #[serde(default)]
    pub sql: Option<SqlBlock>,
    /// Execution status.
    pub status: StepStatus,
    /// Number of attempts made.
    #[serde(default)]
    pub attempts: Option<u32>,
    /// Seconds from the run's start to this step's start, on the same clock as
    /// [`Self::duration_sec`]. `null` for a skipped step, and absent from
    /// records written before arc measured it.
    #[serde(default)]
    pub start_sec: Option<f64>,
    /// Wall-clock seconds the step took to execute. Filled for each step that
    /// ran; `null` for a skipped one.
    #[serde(default)]
    pub duration_sec: Option<f64>,
    /// Retry policy that was in force.
    #[serde(default)]
    pub retry: Option<Retry>,
    /// Timeout in seconds, when configured.
    #[serde(default)]
    pub timeout_sec: Option<f64>,
    /// Captured stdout/stderr locations (deferred → `null`).
    #[serde(default)]
    pub io: Option<Io>,
    /// Free-form ingress metadata (deferred → `null`).
    #[serde(default)]
    pub ingress_meta: Option<serde_json::Value>,
    /// Narrative annotations for the step-detail panel (deferred → `null`).
    #[serde(default)]
    pub narrative: Option<Narrative>,
    /// What a check step found. Absent on every other step, and on a check
    /// the run never reached.
    #[serde(default)]
    pub check: Option<CheckSection>,
    /// What the step measured: a measure step's columns, and each table a
    /// step produced (`table:<t>.row_count`, `table:<t>.bytes`).
    #[serde(default)]
    pub measure: Option<MeasureSection>,
}

impl Step {
    /// The operator name, for `op` steps that carry an [`OpRef`].
    #[must_use]
    pub fn op_name(&self) -> Option<&str> {
        self.op_ref.as_ref().map(|o| o.name.as_str())
    }

    /// The preferred display label — `narrative.label` when present, else the
    /// step name.
    #[must_use]
    pub fn label(&self) -> String {
        self.narrative
            .as_ref()
            .and_then(|n| n.label.clone())
            .unwrap_or_else(|| self.name.clone())
    }
}

/// What a check step found, in the names OpenLineage's data-quality
/// assertions use (`name`, `success`, `severity`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CheckSection {
    /// The check's step name.
    pub name: String,
    /// One line on what would go wrong in published data without the check.
    #[serde(default)]
    pub risk: String,
    /// `"error"` (a failure stops the run) or `"warn"` (the run carries on).
    #[serde(default)]
    pub severity: String,
    /// `true` when the query returned no rows.
    pub success: bool,
    /// How many rows the query returned.
    #[serde(default)]
    pub rows_returned: u64,
    /// The first rows the query returned, at most 20, each cell as text
    /// (`None` for SQL `NULL`) cut to 200 characters.
    #[serde(default)]
    pub sample: Vec<Vec<Option<String>>>,
    /// The query's column names, in order.
    #[serde(default)]
    pub sample_columns: Vec<String>,
    /// DuckDB's message when the query did not run; absent when it ran.
    #[serde(default)]
    pub error: Option<String>,
}

/// What a step measured, each name with its number (`None` for SQL `NULL`),
/// in the order the record lists them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MeasureSection {
    /// `(name, value)` pairs: a measure step's `<step>.<column>` names in
    /// query order, then each produced table's built-in measures.
    pub values: Vec<(String, Option<f64>)>,
}

/// arc refuses an infinity or NaN before it records a measure, so every value
/// read here equals itself and the section's equality is total.
impl Eq for MeasureSection {}

impl<'de> Deserialize<'de> for MeasureSection {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        /// The record's `{"values": {...}}` shape; the map keeps its order.
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            values: OrderedValues,
        }
        Ok(Self {
            values: Raw::deserialize(de)?.values.0,
        })
    }
}

/// A JSON object of numbers read into a list in the order it was written:
/// serde_json's own map sorts its keys, and a measure step's columns read in
/// query order.
#[derive(Default)]
struct OrderedValues(Vec<(String, Option<f64>)>);

impl<'de> Deserialize<'de> for OrderedValues {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = OrderedValues;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a map of measure names to numbers or null")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<OrderedValues, A::Error> {
                let mut values = Vec::new();
                while let Some((name, value)) = map.next_entry::<String, Option<f64>>()? {
                    values.push((name, value));
                }
                Ok(OrderedValues(values))
            }
        }
        de.deserialize_map(Visit)
    }
}

/// Reference to a named operator plus how its version was pinned/resolved.
#[derive(Debug, Clone, Deserialize)]
pub struct OpRef {
    /// Operator name.
    pub name: String,
    /// The requested version constraint, when present.
    #[serde(default)]
    pub constraint: Option<String>,
    /// The concrete version that was resolved, when present.
    #[serde(default)]
    pub version_resolved: Option<String>,
}

impl OpRef {
    /// The best available version string: resolved, else the constraint, else
    /// `"?"` — mirroring the manifest path's `op@?` fallback.
    #[must_use]
    pub fn version(&self) -> String {
        self.version_resolved
            .clone()
            .or_else(|| self.constraint.clone())
            .unwrap_or_else(|| "?".to_string())
    }
}

/// SQL detail for a `sql` step.
#[derive(Debug, Clone, Deserialize)]
pub struct SqlBlock {
    /// Path to the model file, when known.
    #[serde(default)]
    pub model_path: Option<String>,
    /// The SQL text (shown in the step detail).
    #[serde(default)]
    pub sql_text: Option<String>,
    /// Content hash of the SQL text.
    #[serde(default)]
    pub sql_hash: Option<String>,
    /// Per-statement produces/reads — the finer intra-step lineage.
    #[serde(default)]
    pub statements: Vec<SqlStatement>,
}

/// A single SQL statement's produced/read relations.
#[derive(Debug, Clone, Deserialize)]
pub struct SqlStatement {
    /// Relations produced by this statement.
    #[serde(default)]
    pub produces: Vec<String>,
    /// Relations read by this statement.
    #[serde(default)]
    pub reads: Vec<String>,
}

/// Execution status of a step.
#[derive(Debug, Clone, Deserialize)]
pub struct StepStatus {
    /// The terminal state.
    pub state: StepState,
    /// Reason a step was skipped, when applicable (deferred → `null`).
    #[serde(default)]
    pub skip_reason: Option<String>,
}

impl StepStatus {
    /// The typed form of [`StepStatus::skip_reason`] — see [`SkipReason`].
    #[must_use]
    pub fn skip_reason_kind(&self) -> Option<SkipReason> {
        self.skip_reason.as_deref().map(SkipReason::parse)
    }
}

/// The typed skip reasons the runner records on a step it left un-executed
/// because the materialised data is already current: `hash_clean` (the step's
/// SQL/config fingerprint matches the prior run) and the precondition pair
/// (`precondition_fresh` / `precondition_modified_after` — the step's declared
/// precondition held). The runner computes these; this reader only names them,
/// so a surface can render a skip's meaning without re-deriving freshness.
///
/// A reason outside that set parses as [`SkipReason::Other`], which proves
/// nothing — the forward-compatibility stance the enum-tagged contract fields
/// already take, applied to this string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The step's SQL/config fingerprint matches the prior successful run.
    HashClean,
    /// The step's declared precondition reported fresh.
    PreconditionFresh,
    /// The step's modified-after precondition reported fresh.
    PreconditionModifiedAfter,
    /// The step's conditional block evaluated to no. Proves nothing about freshness.
    ConditionNo,
    /// An upstream step this step reads was skipped by a condition. Proves nothing about freshness.
    UpstreamSkipped,
    /// A reason this reader does not know. Proves nothing.
    Other,
}

impl SkipReason {
    /// Parse a recorded skip-reason string into its typed form.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "hash_clean" => SkipReason::HashClean,
            "precondition_fresh" => SkipReason::PreconditionFresh,
            "precondition_modified_after" => SkipReason::PreconditionModifiedAfter,
            "condition_no" => SkipReason::ConditionNo,
            "upstream_skipped" => SkipReason::UpstreamSkipped,
            _ => SkipReason::Other,
        }
    }

    /// Whether this reason is the runner's own proof that the materialised
    /// data is current — a skip recorded *because* the data is fresh, as
    /// opposed to a condition skip or a reason this reader cannot vouch for.
    /// The honesty rule rides on this: only a proven skip may be presented as fresh.
    #[must_use]
    pub const fn proves_fresh(self) -> bool {
        matches!(
            self,
            SkipReason::HashClean
                | SkipReason::PreconditionFresh
                | SkipReason::PreconditionModifiedAfter
        )
    }
}

/// Retry policy for a step.
#[derive(Debug, Clone, Deserialize)]
pub struct Retry {
    /// Maximum attempts allowed.
    #[serde(default)]
    pub max_attempts: Option<u32>,
    /// Backoff between attempts, in seconds.
    #[serde(default)]
    pub backoff_sec: Option<f64>,
}

/// Captured stdout/stderr paths for a step (deferred → `null`).
#[derive(Debug, Clone, Deserialize)]
pub struct Io {
    /// Path to captured stdout, when captured.
    #[serde(default)]
    pub stdout_path: Option<String>,
    /// Path to captured stderr, when captured.
    #[serde(default)]
    pub stderr_path: Option<String>,
}

/// Narrative annotations attached to a step for the detail panel.
#[derive(Debug, Clone, Deserialize)]
pub struct Narrative {
    /// Short human label overriding the raw step name.
    #[serde(default)]
    pub label: Option<String>,
    /// Pipeline stage grouping.
    #[serde(default)]
    pub stage: Option<String>,
    /// Whether `stage` was explicitly authored rather than defaulted from the operator.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stage_authored: bool,
    /// Optional group bundling related steps inside a stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Short labels attached to the step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Longer prose / documentation string.
    #[serde(default)]
    pub doc: Option<String>,
}

/// Parse a Protocol+Run contract from JSON bytes.
///
/// # Errors
/// Returns [`serde_json::Error`] if the bytes are not a structurally valid
/// contract document.
pub fn parse_contract(bytes: &[u8]) -> Result<Contract, serde_json::Error> {
    serde_json::from_slice(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three recorded reasons parse to their typed forms and all three
    /// prove freshness; anything else parses to `Other` and proves nothing.
    #[test]
    fn skip_reasons_parse_typed_and_only_the_known_three_prove_fresh() {
        assert_eq!(SkipReason::parse("hash_clean"), SkipReason::HashClean);
        assert_eq!(
            SkipReason::parse("precondition_fresh"),
            SkipReason::PreconditionFresh
        );
        assert_eq!(
            SkipReason::parse("precondition_modified_after"),
            SkipReason::PreconditionModifiedAfter
        );
        assert!(SkipReason::HashClean.proves_fresh());
        assert!(SkipReason::PreconditionFresh.proves_fresh());
        assert!(SkipReason::PreconditionModifiedAfter.proves_fresh());
        // Condition and upstream skips never prove freshness.
        assert_eq!(SkipReason::parse("condition_no"), SkipReason::ConditionNo);
        assert!(!SkipReason::ConditionNo.proves_fresh());
        assert_eq!(
            SkipReason::parse("upstream_skipped"),
            SkipReason::UpstreamSkipped
        );
        assert!(!SkipReason::UpstreamSkipped.proves_fresh());
        // A reason from a future emitter is named, not trusted.
        assert_eq!(SkipReason::parse("gated_off"), SkipReason::Other);
        assert!(!SkipReason::Other.proves_fresh());
    }

    /// The accessor reads the recorded string off a step's status verbatim.
    #[test]
    fn step_status_exposes_its_typed_skip_reason() {
        let skipped: StepStatus =
            serde_json::from_str(r#"{ "state": "skipped", "skip_reason": "hash_clean" }"#).unwrap();
        assert_eq!(skipped.skip_reason_kind(), Some(SkipReason::HashClean));
        let ran: StepStatus = serde_json::from_str(r#"{ "state": "success" }"#).unwrap();
        assert_eq!(ran.skip_reason_kind(), None);
    }

    /// `run.protocol.possible_copies` deserialises each entry in order, and a
    /// record written before the field existed reads with an empty list.
    #[test]
    fn possible_copies_deserialises_and_defaults_to_empty() {
        let with_copies = r#"{
            "contract_version": "b5/1",
            "run": {
                "run_id": "r1",
                "protocol": {
                    "name": "sales",
                    "possible_copies": [
                        {
                            "file": "arcform (conflicted copy).yaml",
                            "warning": "`arcform (conflicted copy).yaml` sits beside arcform.yaml"
                        },
                        {
                            "file": "arcform-LAPTOP.yaml",
                            "warning": "`arcform-LAPTOP.yaml` sits beside arcform.yaml"
                        }
                    ]
                },
                "outcome": "success"
            },
            "assets": [],
            "steps": []
        }"#;
        let parsed = parse_contract(with_copies.as_bytes()).expect("contract parses");
        assert_eq!(
            parsed.run.protocol.possible_copies,
            vec![
                PossibleCopy {
                    file: "arcform (conflicted copy).yaml".to_string(),
                    warning: "`arcform (conflicted copy).yaml` sits beside arcform.yaml"
                        .to_string(),
                },
                PossibleCopy {
                    file: "arcform-LAPTOP.yaml".to_string(),
                    warning: "`arcform-LAPTOP.yaml` sits beside arcform.yaml".to_string(),
                },
            ]
        );

        let without_field = r#"{
            "contract_version": "b4/1",
            "run": {
                "run_id": "r0",
                "protocol": { "name": "sales" },
                "outcome": "success"
            },
            "assets": [],
            "steps": []
        }"#;
        let legacy = parse_contract(without_field.as_bytes()).expect("legacy contract parses");
        assert!(legacy.run.protocol.possible_copies.is_empty());
    }
}
