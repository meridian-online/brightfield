//! Stage resolution, automatic kind badges, and outcome-first plumbing detection.
//!
//! Pure, deterministic classification over an [`AssetGraph`] backed by
//! `BTreeMap`, `BTreeSet`, and `Vec`. Both manifest-derived graphs and
//! emitted-contract graphs flow through [`classify_graph`] with identical
//! rules:
//!
//! - Stage resolution follows four tiers: authored `stage`, operator default
//!   (refining mid-pipeline `parquet_export` to [`ResolvedStage::Shape`] and
//!   terminal [`AssetKind::Dataset`] exports to [`ResolvedStage::Publish`]),
//!   SQL and structural rules (ingest chains to [`ResolvedStage::Acquire`],
//!   join and pre-join key-clean headers to [`ResolvedStage::Join`], checks
//!   and measures to their target table's stage or [`ResolvedStage::Publish`],
//!   other SQL or commands to [`ResolvedStage::Shape`]), and synthetic nodes
//!   (charts, dashboards, reports, and terminal datasets to
//!   [`ResolvedStage::Publish`]).
//! - Plumbing detection folds explicit `"plumbing"` tags and legacy structural
//!   chains (ingest `load_* -> raw_* -> silver_*` with optional `failed_*`,
//!   pre-join key-clean steps feeding a join, and terminal publish gates
//!   keeping `finetype_validate` as an edge shield and leaving missing nodes
//!   unsynthesised, checked by
//!   `publish_gates_attach_to_terminal_dataset_on_both_manifest_and_contract_paths`)
//!   into [`PlumbingDrawer`] entries anchored on their outcome node.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::graph::{
    AssetGraph, AssetId, AssetKind, Edge, Seam, SeamKind, StepId, EXPORT_OP, GATE_OP,
};

const FRICTIONLESS_VALIDATE_OP: &str = "frictionless_validate";
const DATAPACKAGE_DESCRIBE_OP: &str = "datapackage_describe";
const DESCRIBE_WRITE_OP: &str = "describe_write";

/// Resolved analytical stage for a step or asset node.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResolvedStage {
    /// External fetches, file loads, and initial raw-to-clean ingest chains.
    Acquire,
    /// Transformation, extraction, and mid-pipeline shaping steps.
    Shape,
    /// Relational joins and pre-join key normalisation steps.
    Join,
    /// Record linkage, statistical, or machine-learning modelling steps.
    Model,
    /// Terminal exports, descriptors, validation gates, and output artefacts.
    Publish,
    /// Author-defined stage outside the canonical five, preserved as written.
    Custom(String),
}

impl ResolvedStage {
    /// Parse a raw stage string into a canonical variant (ignoring ASCII case
    /// and surrounding whitespace) or [`Self::Custom`] with trimmed text.
    #[must_use]
    pub fn from_raw(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("acquire") {
            Self::Acquire
        } else if trimmed.eq_ignore_ascii_case("shape") {
            Self::Shape
        } else if trimmed.eq_ignore_ascii_case("join") {
            Self::Join
        } else if trimmed.eq_ignore_ascii_case("model") {
            Self::Model
        } else if trimmed.eq_ignore_ascii_case("publish") {
            Self::Publish
        } else {
            Self::Custom(trimmed.to_string())
        }
    }

    /// Canonical ordering rank (`0..=4` for the five built-in stages, `5` for custom).
    #[must_use]
    pub const fn canonical_rank(&self) -> u8 {
        match self {
            Self::Acquire => 0,
            Self::Shape => 1,
            Self::Join => 2,
            Self::Model => 3,
            Self::Publish => 4,
            Self::Custom(_) => 5,
        }
    }

    /// Human-facing label for headers, pills, and chips.
    #[must_use]
    pub fn display_label(&self) -> Cow<'_, str> {
        match self {
            Self::Acquire => Cow::Borrowed("Acquire"),
            Self::Shape => Cow::Borrowed("Shape"),
            Self::Join => Cow::Borrowed("Join"),
            Self::Model => Cow::Borrowed("Model"),
            Self::Publish => Cow::Borrowed("Publish"),
            Self::Custom(name) => Cow::Borrowed(name.as_str()),
        }
    }

    /// Canonical lowercase stage identifier used for tile IDs and widget keys.
    #[must_use]
    pub fn palette_key(&self) -> &str {
        match self {
            Self::Acquire => "acquire",
            Self::Shape => "shape",
            Self::Join => "join",
            Self::Model => "model",
            Self::Publish => "publish",
            Self::Custom(name) => name.as_str(),
        }
    }
}

/// Automatically derived badge describing the format, operator, or artefact kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum KindBadge {
    /// CSV or TSV tabular text file.
    Csv,
    /// Parquet columnar file or exported dataset.
    Parquet,
    /// JSON, JSONL, or NDJSON file.
    Json,
    /// Spreadsheet file (`.xlsx`, `.xls`, `.ods`).
    Excel,
    /// Remote HTTP or link-discovery source or fetch operator.
    Http,
    /// Cursor-paginated API ingestion via `dlt`.
    Dlt,
    /// Compressed archive or extract operator.
    Zip,
    /// Probabilistic record linkage via `splink`.
    Splink,
    /// Machine-learning or embedding operator.
    Ml,
    /// Type validation or descriptor profiling via FineType.
    FineType,
    /// SQL data-quality check or package validator.
    Check,
    /// Python execution step via `uv`.
    Python,
    /// Relational join step.
    Join,
    /// SQL query or model step.
    Sql,
    /// Shell command or utility operator.
    Shell,
    /// DuckDB database file or lakehouse operator.
    DuckDb,
    /// Chart artefact node.
    Chart,
    /// Dashboard artefact node.
    Dashboard,
    /// Bound report artefact node.
    Report,
}

impl KindBadge {
    /// Short display label printed inside a badge pill or chip.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::Parquet => "Parquet",
            Self::Json => "JSON",
            Self::Excel => "Excel",
            Self::Http => "HTTP",
            Self::Dlt => "DLT",
            Self::Zip => "ZIP",
            Self::Splink => "Splink",
            Self::Ml => "ML",
            Self::FineType => "FineType",
            Self::Check => "Check",
            Self::Python => "Python",
            Self::Join => "Join",
            Self::Sql => "SQL",
            Self::Shell => "Shell",
            Self::DuckDb => "DuckDB",
            Self::Chart => "Chart",
            Self::Dashboard => "Dashboard",
            Self::Report => "Report",
        }
    }
}

/// Category of plumbing steps folded behind an outcome node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlumbingKind {
    /// Source file, raw load, silver cast, and quarantine steps for a clean table.
    Ingest,
    /// Pre-join key-cleaning steps feeding a join output node.
    PreJoin,
    /// Validation and descriptor gates attached to a terminal dataset.
    PublishGate,
}

/// A collapsible group of plumbing steps and intermediate nodes anchored on an outcome node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlumbingDrawer {
    /// Outcome asset id carrying the disclosure footer strip.
    pub anchor: AssetId,
    /// Plumbing category.
    pub kind: PlumbingKind,
    /// Concise pluralised summary label (for example `"3 ingest steps"`).
    pub label: String,
    /// Constituent step ids ordered by manifest position, then step id.
    pub steps: Vec<StepId>,
    /// Intermediate or sidecar node ids hidden while this drawer is collapsed.
    pub hidden_nodes: Vec<AssetId>,
    /// Distinct kind badges rolled up across the drawer's steps and hidden nodes.
    pub kinds: Vec<KindBadge>,
}

/// Supplemental inputs for [`classify_graph`] beyond the pure [`AssetGraph`].
#[derive(Debug, Clone, Copy)]
pub struct ClassificationInput<'a> {
    /// SQL source text keyed by step id, used to inspect metadata headers and reader calls.
    pub sql_sources: &'a BTreeMap<StepId, String>,
    /// Step ids known to belong to an imported source-file ingest setup even without tags.
    pub source_steps: &'a BTreeSet<StepId>,
}

/// Result of classifying a graph's stages, kind badges, and plumbing drawers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphClassification {
    /// Resolved stage for every node in the graph.
    pub node_stages: BTreeMap<AssetId, ResolvedStage>,
    /// Resolved stage for every step seam in the graph.
    pub step_stages: BTreeMap<StepId, ResolvedStage>,
    /// Derived kind badges for every node in the graph.
    pub node_kinds: BTreeMap<AssetId, Vec<KindBadge>>,
    /// Derived kind badges for every step seam in the graph.
    pub step_kinds: BTreeMap<StepId, Vec<KindBadge>>,
    /// Plumbing drawers keyed by their outcome anchor asset id.
    pub drawers: BTreeMap<AssetId, PlumbingDrawer>,
    /// Reverse lookup from any folded plumbing step id to its drawer anchor.
    pub step_to_drawer_anchor: BTreeMap<StepId, AssetId>,
}

struct DraftDrawer {
    kind: PlumbingKind,
    steps: BTreeSet<StepId>,
    hidden_nodes: BTreeSet<AssetId>,
}

fn has_tag(seam: &Seam, expected: &str) -> bool {
    seam.tags.iter().any(|t| t.eq_ignore_ascii_case(expected))
}

fn op_name_of(seam: &Seam) -> Option<&str> {
    match &seam.kind {
        SeamKind::Op { name, .. } => Some(name.as_str()),
        _ => None,
    }
}

fn is_publish_gate_op(name: &str) -> bool {
    matches!(
        name,
        GATE_OP | FRICTIONLESS_VALIDATE_OP | DATAPACKAGE_DESCRIBE_OP
    )
}

fn is_clean_keys_sql(sql: &str) -> bool {
    sql.lines().next().is_some_and(|line| {
        line.trim_end_matches('\r')
            .trim_start()
            .starts_with("-- brightfield-clean-keys:")
    })
}

fn is_join_sql(sql: &str) -> bool {
    let mut lines = sql.lines();
    let Some(first) = lines.next() else {
        return false;
    };
    let first = first.trim_end_matches('\r').trim_start();
    if first.starts_with("-- brightfield-join:") {
        return true;
    }
    if !first.starts_with("-- generated:") {
        return false;
    }
    let Some(second) = lines.next() else {
        return false;
    };
    let Some(json) = second
        .trim_end_matches('\r')
        .trim_start()
        .strip_prefix("-- operation:")
    else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(json.trim())
        .ok()
        .and_then(|v| {
            v.get("operation")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .as_deref()
        == Some("join-tables")
}

fn is_pre_join_step(seam: &Seam, input: &ClassificationInput<'_>) -> bool {
    has_tag(seam, "pre-join")
        || input
            .sql_sources
            .get(&seam.step)
            .is_some_and(|sql| is_clean_keys_sql(sql))
}

fn plural(count: usize, singular: &str, plural_word: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural_word}")
    }
}

fn kind_from_path(path: &str) -> Option<KindBadge> {
    let trimmed = path.split(['?', '#']).next().unwrap_or(path);
    let (_, ext) = trimmed.rsplit_once('.')?;
    match ext.to_ascii_lowercase().as_str() {
        "csv" | "tsv" => Some(KindBadge::Csv),
        "parquet" | "pq" => Some(KindBadge::Parquet),
        "json" | "jsonl" | "ndjson" => Some(KindBadge::Json),
        "xlsx" | "xls" | "ods" => Some(KindBadge::Excel),
        "zip" | "gz" | "tar" | "tgz" => Some(KindBadge::Zip),
        "py" => Some(KindBadge::Python),
        "sh" | "bash" | "zsh" => Some(KindBadge::Shell),
        "sql" => Some(KindBadge::Sql),
        "duckdb" | "db" => Some(KindBadge::DuckDb),
        _ => None,
    }
}

fn file_format_badge(path: &str) -> Option<KindBadge> {
    match kind_from_path(path) {
        Some(
            badge @ (KindBadge::Csv
            | KindBadge::Parquet
            | KindBadge::Json
            | KindBadge::Excel
            | KindBadge::Zip
            | KindBadge::DuckDb),
        ) => Some(badge),
        _ => None,
    }
}

fn source_url_of<'a>(protocol: &str, id: &'a str) -> &'a str {
    let prefix = format!("source.{protocol}.");
    id.strip_prefix(&prefix).unwrap_or(id)
}

fn add_sql_reader_badges(sql: &str, out: &mut BTreeSet<KindBadge>) {
    let lower = sql.to_ascii_lowercase();
    if lower.contains("read_csv(") || lower.contains("read_csv_auto(") {
        out.insert(KindBadge::Csv);
    }
    if lower.contains("read_parquet(") {
        out.insert(KindBadge::Parquet);
    }
    if lower.contains("read_json(")
        || lower.contains("read_json_auto(")
        || lower.contains("read_ndjson(")
        || lower.contains("read_ndjson_auto(")
    {
        out.insert(KindBadge::Json);
    }
    if lower.contains("read_xlsx(") || lower.contains("read_excel(") {
        out.insert(KindBadge::Excel);
    }
}

fn is_shared_outside(
    graph: &AssetGraph,
    node_id: &AssetId,
    anchor: Option<&str>,
    allowed_steps: &BTreeSet<StepId>,
    outgoing_by_node: &BTreeMap<AssetId, Vec<&Edge>>,
) -> bool {
    outgoing_by_node
        .get(node_id)
        .into_iter()
        .flatten()
        .any(|out_edge| match out_edge.via.as_ref() {
            Some(via) => !allowed_steps.contains(via),
            None => {
                let to_anchor = anchor.is_some_and(|a| out_edge.to == a);
                let to_allowed_producer = graph
                    .earliest_producer(&out_edge.to)
                    .is_some_and(|producer| allowed_steps.contains(producer));
                !to_anchor && !to_allowed_producer
            }
        })
}

fn detect_ingest_drawers(
    graph: &AssetGraph,
    input: &ClassificationInput<'_>,
    produced_by_step: &BTreeMap<StepId, BTreeSet<AssetId>>,
    incoming_by_step: &BTreeMap<StepId, Vec<&Edge>>,
    incoming_by_node: &BTreeMap<AssetId, Vec<&Edge>>,
    outgoing_by_node: &BTreeMap<AssetId, Vec<&Edge>>,
) -> (BTreeMap<AssetId, DraftDrawer>, BTreeSet<StepId>) {
    let mut chains: BTreeMap<String, BTreeSet<StepId>> = BTreeMap::new();
    let mut structural_tables: BTreeSet<String> = BTreeSet::new();

    for (step_id, seam) in &graph.seams {
        let is_gate = op_name_of(seam).is_some_and(is_publish_gate_op);
        if is_gate || is_pre_join_step(seam, input) {
            continue;
        }

        if has_tag(seam, "plumbing") {
            if let Some(table) = seam
                .group
                .as_deref()
                .and_then(|g| g.strip_prefix("ingest/"))
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                chains
                    .entry(table.to_ascii_lowercase())
                    .or_default()
                    .insert(step_id.clone());
                continue;
            }
        }

        if input.source_steps.contains(step_id) {
            let table = step_id
                .strip_prefix("load_")
                .or_else(|| step_id.strip_prefix("silver_"))
                .or_else(|| step_id.strip_prefix("failed_"))
                .unwrap_or(step_id.as_str())
                .trim();
            if !table.is_empty() {
                chains
                    .entry(table.to_ascii_lowercase())
                    .or_default()
                    .insert(step_id.clone());
            }
        }

        // Legacy structural match: only folds a complete `load_<table> -> raw_<table> ->
        // silver_<table> -> <table>` chain (plus optional `failed_<table>`), leaving authored
        // `raw_*` steps without a paired `load_*` / `silver_*` chain untouched.
        let Some(table) = step_id.strip_prefix("load_").filter(|t| !t.is_empty()) else {
            continue;
        };
        let table_key = table.to_ascii_lowercase();
        let raw_label = format!("raw_{table_key}");
        let silver_step = format!("silver_{table}");
        let failed_step = format!("failed_{table}");
        let failed_label = format!("{table_key}__failed");

        let raw_nodes: BTreeSet<&AssetId> = produced_by_step
            .get(step_id)
            .into_iter()
            .flatten()
            .filter(|id| {
                graph
                    .nodes
                    .get(*id)
                    .is_some_and(|n| n.label.eq_ignore_ascii_case(&raw_label))
            })
            .collect();
        if raw_nodes.is_empty() || !graph.seams.contains_key(&silver_step) {
            continue;
        }
        let silver_reads_raw = incoming_by_step
            .get(&silver_step)
            .into_iter()
            .flatten()
            .any(|e| raw_nodes.contains(&e.from));
        let silver_produces_clean = produced_by_step
            .get(&silver_step)
            .into_iter()
            .flatten()
            .any(|id| {
                graph
                    .nodes
                    .get(id)
                    .is_some_and(|n| n.label.eq_ignore_ascii_case(&table_key))
            });
        if !silver_reads_raw || !silver_produces_clean {
            continue;
        }

        let entry = chains.entry(table_key.clone()).or_default();
        entry.insert(step_id.clone());
        entry.insert(silver_step);
        if graph.seams.contains_key(&failed_step) {
            let failed_reads_raw = incoming_by_step
                .get(&failed_step)
                .into_iter()
                .flatten()
                .any(|e| raw_nodes.contains(&e.from));
            let failed_produces_companion = produced_by_step
                .get(&failed_step)
                .into_iter()
                .flatten()
                .any(|id| {
                    graph
                        .nodes
                        .get(id)
                        .is_some_and(|n| n.label.eq_ignore_ascii_case(&failed_label))
                });
            if failed_reads_raw || failed_produces_companion {
                entry.insert(failed_step);
            }
        }
        structural_tables.insert(table_key);
    }

    let mut drawers: BTreeMap<AssetId, DraftDrawer> = BTreeMap::new();
    let mut all_ingest_steps: BTreeSet<StepId> = BTreeSet::new();

    for (table_key, steps) in chains {
        let raw_label = format!("raw_{table_key}");
        let failed_label = format!("{table_key}__failed");
        let produced_nodes: BTreeSet<AssetId> = steps
            .iter()
            .flat_map(|s| produced_by_step.get(s).into_iter().flatten().cloned())
            .collect();

        let exact_anchor = produced_nodes.iter().find(|id| {
            graph.nodes.get(*id).is_some_and(|n| {
                matches!(n.kind, AssetKind::Table | AssetKind::Dataset)
                    && n.label.eq_ignore_ascii_case(&table_key)
            })
        });
        let fallback_anchor = (!structural_tables.contains(&table_key))
            .then(|| {
                produced_nodes.iter().find(|id| {
                    graph.nodes.get(*id).is_some_and(|n| {
                        matches!(n.kind, AssetKind::Table | AssetKind::Dataset)
                            && !n.label.eq_ignore_ascii_case(&raw_label)
                            && !n.label.eq_ignore_ascii_case(&failed_label)
                    })
                })
            })
            .flatten();

        let Some(anchor) = exact_anchor.or(fallback_anchor).cloned() else {
            continue;
        };

        let mut hidden_nodes: BTreeSet<AssetId> = produced_nodes
            .into_iter()
            .filter(|id| {
                *id != anchor
                    && !is_shared_outside(graph, id, Some(&anchor), &steps, outgoing_by_node)
            })
            .collect();

        // Prune produced intermediates to a fixed point so a node stays hidden
        // only when its outgoing edges land on `anchor` or another hidden node
        // in this drawer AND its incoming edges do not start at a visible node
        // strictly downstream of `anchor`
        // (`ingest_drawer_prunes_upstream_intermediates_when_downstream_is_shared_outside`,
        // `ingest_drawer_keeps_quarantine_visible_when_built_from_node_downstream_of_anchor`).
        let downstream = nodes_downstream_of(graph, &anchor);
        loop {
            let before = hidden_nodes.len();
            let snapshot = hidden_nodes.clone();
            hidden_nodes.retain(|id| {
                let outgoing_ok = outgoing_by_node
                    .get(id)
                    .into_iter()
                    .flatten()
                    .all(|out| out.to == anchor || snapshot.contains(&out.to));
                let incoming_ok = !incoming_by_node.get(id).into_iter().flatten().any(|edge| {
                    edge.from != anchor
                        && !snapshot.contains(&edge.from)
                        && downstream.contains(&edge.from)
                });
                outgoing_ok && incoming_ok
            });
            if hidden_nodes.len() == before {
                break;
            }
        }

        // Hide upstream source/file inputs only when nothing outside this
        // drawer reads them AND every outgoing edge lands on a node already
        // hidden or on the anchor itself (preventing a 2-node cycle when an
        // outside step reads `raw_<table>`:
        // `source_file_stays_visible_when_raw_intermediate_has_outside_reader`).
        loop {
            let mut added = false;
            for step in &steps {
                for edge in incoming_by_step.get(step).into_iter().flatten() {
                    if edge.from == anchor || hidden_nodes.contains(&edge.from) {
                        continue;
                    }
                    let Some(node) = graph.nodes.get(&edge.from) else {
                        continue;
                    };
                    if !matches!(node.kind, AssetKind::File | AssetKind::Source) {
                        continue;
                    }
                    let all_targets_folded = outgoing_by_node
                        .get(&edge.from)
                        .into_iter()
                        .flatten()
                        .all(|out| out.to == anchor || hidden_nodes.contains(&out.to));
                    if all_targets_folded
                        && !is_shared_outside(
                            graph,
                            &edge.from,
                            Some(&anchor),
                            &steps,
                            outgoing_by_node,
                        )
                        && hidden_nodes.insert(edge.from.clone())
                    {
                        added = true;
                    }
                }
            }
            if !added {
                break;
            }
        }

        all_ingest_steps.extend(steps.iter().cloned());
        drawers.insert(
            anchor,
            DraftDrawer {
                kind: PlumbingKind::Ingest,
                steps,
                hidden_nodes,
            },
        );
    }

    (drawers, all_ingest_steps)
}

fn primary_output_of(
    graph: &AssetGraph,
    produced_by_step: &BTreeMap<StepId, BTreeSet<AssetId>>,
    step: &StepId,
) -> Option<AssetId> {
    let nodes = produced_by_step.get(step)?;
    nodes
        .iter()
        .find(|id| {
            graph
                .nodes
                .get(*id)
                .is_some_and(|n| matches!(n.kind, AssetKind::Table | AssetKind::Dataset))
        })
        .or_else(|| {
            nodes.iter().find(|id| {
                graph
                    .nodes
                    .get(*id)
                    .is_some_and(|n| n.kind == AssetKind::File)
            })
        })
        .or_else(|| nodes.iter().next())
        .cloned()
}

fn resolve_step_stage_pass_one(
    graph: &AssetGraph,
    seam: &Seam,
    input: &ClassificationInput<'_>,
    ingest_steps: &BTreeSet<StepId>,
    produced_by_step: &BTreeMap<StepId, BTreeSet<AssetId>>,
    outgoing_by_node: &BTreeMap<AssetId, Vec<&Edge>>,
) -> Option<ResolvedStage> {
    // Tier 1: explicit authored stage.
    if seam.stage_authored {
        if let Some(raw) = seam
            .stage
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(ResolvedStage::from_raw(raw));
        }
    }

    // Tier 2: catalog operator defaults, refining mid-pipeline parquet_export to Shape.
    if let SeamKind::Op { name, .. } = &seam.kind {
        if name == EXPORT_OP {
            let outputs = produced_by_step.get(&seam.step);
            let has_dataset = outputs.into_iter().flatten().any(|id| {
                graph
                    .nodes
                    .get(id)
                    .is_some_and(|n| n.kind == AssetKind::Dataset)
            });
            if has_dataset {
                return Some(ResolvedStage::Publish);
            }
            let mid_pipeline_file = outputs.into_iter().flatten().any(|id| {
                graph
                    .nodes
                    .get(id)
                    .is_some_and(|n| n.kind == AssetKind::File)
                    && outgoing_by_node.get(id).into_iter().flatten().any(|e| {
                        e.via.as_deref().is_some_and(|via| {
                            !graph
                                .seams
                                .get(via)
                                .and_then(op_name_of)
                                .is_some_and(is_publish_gate_op)
                        })
                    })
            });
            return Some(if mid_pipeline_file {
                ResolvedStage::Shape
            } else {
                ResolvedStage::Publish
            });
        }
        if let Some(default) = arc::spec::default_stage_for_operator(name) {
            return Some(ResolvedStage::from_raw(default));
        }
        if let Some(raw) = seam
            .stage
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(ResolvedStage::from_raw(raw));
        }
        return Some(ResolvedStage::Shape);
    }

    // Tier 3: SQL and structural classification (checks and measures run in pass two).
    if matches!(seam.kind, SeamKind::Check { .. } | SeamKind::Measure { .. }) {
        return None;
    }
    if ingest_steps.contains(&seam.step) {
        return Some(ResolvedStage::Acquire);
    }
    if is_pre_join_step(seam, input)
        || input
            .sql_sources
            .get(&seam.step)
            .is_some_and(|sql| is_join_sql(sql))
    {
        return Some(ResolvedStage::Join);
    }
    Some(ResolvedStage::Shape)
}

fn resolve_node_stages(
    graph: &AssetGraph,
    step_stages: &BTreeMap<StepId, ResolvedStage>,
) -> BTreeMap<AssetId, ResolvedStage> {
    let mut out = BTreeMap::new();
    for (id, node) in &graph.nodes {
        let stage = match node.kind {
            AssetKind::Chart | AssetKind::Dashboard | AssetKind::Report => ResolvedStage::Publish,
            AssetKind::Dataset => match graph.earliest_producer(id) {
                Some(step)
                    if graph
                        .seams
                        .get(step)
                        .is_some_and(|seam| seam.stage_authored) =>
                {
                    step_stages
                        .get(step)
                        .cloned()
                        .unwrap_or(ResolvedStage::Publish)
                }
                _ => ResolvedStage::Publish,
            },
            _ => match graph.earliest_producer(id) {
                Some(step) => step_stages
                    .get(step)
                    .cloned()
                    .unwrap_or(ResolvedStage::Shape),
                None => match node.kind {
                    AssetKind::Source | AssetKind::File | AssetKind::Table => {
                        ResolvedStage::Acquire
                    }
                    _ => ResolvedStage::Shape,
                },
            },
        };
        out.insert(id.clone(), stage);
    }
    out
}

fn attach_pre_join_drawers(
    graph: &AssetGraph,
    input: &ClassificationInput<'_>,
    ingest_steps: &BTreeSet<StepId>,
    step_stages: &BTreeMap<StepId, ResolvedStage>,
    produced_by_step: &BTreeMap<StepId, BTreeSet<AssetId>>,
    outgoing_by_node: &BTreeMap<AssetId, Vec<&Edge>>,
    drawers: &mut BTreeMap<AssetId, DraftDrawer>,
) -> BTreeSet<StepId> {
    let pre_join_steps: BTreeSet<StepId> = graph
        .seams
        .iter()
        .filter(|(step_id, seam)| !ingest_steps.contains(*step_id) && is_pre_join_step(seam, input))
        .map(|(step_id, _)| step_id.clone())
        .collect();

    let mut attached = BTreeSet::new();
    let mut pre_join_candidates: BTreeMap<AssetId, (BTreeSet<StepId>, BTreeSet<AssetId>)> =
        BTreeMap::new();
    for step_id in &pre_join_steps {
        let Some(produced) = produced_by_step.get(step_id) else {
            continue;
        };
        let consumer = produced
            .iter()
            .flat_map(|id| outgoing_by_node.get(id).into_iter().flatten())
            .filter_map(|e| e.via.as_ref())
            .filter(|via| {
                *via != step_id
                    && !pre_join_steps.contains(*via)
                    && step_stages.get(*via) == Some(&ResolvedStage::Join)
            })
            .min_by_key(|via| (graph.seams.get(*via).map_or(usize::MAX, |s| s.index), *via));
        let Some(join_step) = consumer else {
            continue;
        };
        let Some(anchor) = primary_output_of(graph, produced_by_step, join_step) else {
            continue;
        };
        if drawers
            .get(&anchor)
            .is_some_and(|d| d.kind != PlumbingKind::PreJoin)
        {
            continue;
        }
        let drawer = drawers
            .entry(anchor.clone())
            .or_insert_with(|| DraftDrawer {
                kind: PlumbingKind::PreJoin,
                steps: BTreeSet::new(),
                hidden_nodes: BTreeSet::new(),
            });
        drawer.steps.insert(step_id.clone());
        let (join_steps, candidates) = pre_join_candidates.entry(anchor.clone()).or_default();
        join_steps.insert(join_step.clone());
        for node_id in produced {
            if *node_id != anchor {
                candidates.insert(node_id.clone());
            }
        }
        attached.insert(step_id.clone());
    }
    for (anchor, (join_steps, candidates)) in pre_join_candidates {
        let Some(drawer) = drawers.get_mut(&anchor) else {
            continue;
        };
        let mut allowed_steps = drawer.steps.clone();
        allowed_steps.extend(join_steps);
        // Hide a pre-join output only when nothing outside reads it AND every
        // outgoing edge lands on the anchor or another hidden node in this
        // drawer, iterated to a fixed point for chained pre-join outputs
        // (preventing a cycle when a multi-statement or CTE-expanded join
        // feeds an intermediate node before `anchor`:
        // `pre_join_drawer_on_multi_statement_and_cte_join_stays_acyclic`).
        loop {
            let mut added = false;
            for node_id in &candidates {
                if drawer.hidden_nodes.contains(node_id) {
                    continue;
                }
                let all_targets_folded = outgoing_by_node
                    .get(node_id)
                    .into_iter()
                    .flatten()
                    .all(|out| out.to == anchor || drawer.hidden_nodes.contains(&out.to));
                if all_targets_folded
                    && !is_shared_outside(
                        graph,
                        node_id,
                        Some(&anchor),
                        &allowed_steps,
                        outgoing_by_node,
                    )
                    && drawer.hidden_nodes.insert(node_id.clone())
                {
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
    }
    attached
}

fn find_upstream_dataset(
    graph: &AssetGraph,
    starts: &[AssetId],
    incoming_by_node: &BTreeMap<AssetId, Vec<&Edge>>,
) -> Option<AssetId> {
    let mut visited: BTreeSet<AssetId> = BTreeSet::new();
    let mut queue: VecDeque<AssetId> = VecDeque::new();
    for start in starts {
        if visited.insert(start.clone()) {
            queue.push_back(start.clone());
        }
    }
    while let Some(node_id) = queue.pop_front() {
        if graph
            .nodes
            .get(&node_id)
            .is_some_and(|n| n.kind == AssetKind::Dataset)
        {
            return Some(node_id);
        }
        // Only walk upstream through outputs of another publish-gate step
        // (such as `datapackage_describe` feeding `frictionless_validate`),
        // never across visible analytical steps downstream of a Dataset
        // (`publish_gate_after_intermediate_step_does_not_create_cycle`).
        let via_publish_gate = graph
            .earliest_producer(&node_id)
            .and_then(|s| graph.seams.get(s))
            .and_then(op_name_of)
            .is_some_and(is_publish_gate_op);
        if !via_publish_gate {
            continue;
        }
        let mut parents: Vec<&AssetId> = incoming_by_node
            .get(&node_id)
            .into_iter()
            .flatten()
            .map(|e| &e.from)
            .collect();
        parents.sort();
        for parent in parents {
            if visited.insert(parent.clone()) {
                queue.push_back(parent.clone());
            }
        }
    }
    None
}

fn nodes_downstream_of(graph: &AssetGraph, start: &AssetId) -> BTreeSet<AssetId> {
    let mut outgoing: BTreeMap<&AssetId, Vec<&AssetId>> = BTreeMap::new();
    for edge in &graph.edges {
        outgoing.entry(&edge.from).or_default().push(&edge.to);
    }
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    if let Some(nexts) = outgoing.get(start) {
        for next in nexts {
            if *next != start && visited.insert((*next).clone()) {
                queue.push_back((*next).clone());
            }
        }
    }
    while let Some(id) = queue.pop_front() {
        if let Some(nexts) = outgoing.get(&id) {
            for next in nexts {
                if *next != start && visited.insert((*next).clone()) {
                    queue.push_back((*next).clone());
                }
            }
        }
    }
    visited
}

fn attach_publish_gate_drawers(
    graph: &AssetGraph,
    occupied_steps: &BTreeSet<StepId>,
    produced_by_step: &BTreeMap<StepId, BTreeSet<AssetId>>,
    incoming_by_step: &BTreeMap<StepId, Vec<&Edge>>,
    incoming_by_node: &BTreeMap<AssetId, Vec<&Edge>>,
    drawers: &mut BTreeMap<AssetId, DraftDrawer>,
) {
    let datasets: BTreeSet<AssetId> = graph
        .nodes
        .iter()
        .filter(|(_, n)| n.kind == AssetKind::Dataset)
        .map(|(id, _)| id.clone())
        .collect();
    if datasets.is_empty() {
        return;
    }

    let mut shielded_datasets: BTreeSet<AssetId> = BTreeSet::new();
    for edge in &graph.edges {
        if edge.shield && datasets.contains(&edge.to) {
            shielded_datasets.insert(edge.to.clone());
        }
    }

    let mut ordered_steps: Vec<(&StepId, &Seam)> = graph.seams.iter().collect();
    ordered_steps.sort_by_key(|(id, s)| (s.index, *id));

    for (step_id, seam) in ordered_steps {
        if occupied_steps.contains(step_id) {
            continue;
        }
        let Some(op_name) = op_name_of(seam) else {
            continue;
        };
        if !is_publish_gate_op(op_name) {
            continue;
        }

        let target = if op_name == GATE_OP {
            if let Some(explicit) = &seam.gate_target {
                datasets.contains(explicit).then(|| explicit.clone())
            } else if shielded_datasets.len() == 1 {
                shielded_datasets.iter().next().cloned()
            } else {
                None
            }
        } else {
            let step_edges: Vec<&Edge> = incoming_by_step
                .get(step_id)
                .into_iter()
                .flatten()
                .copied()
                .collect();
            if step_edges.is_empty() {
                // On contract views without an emitted asset node for the validator,
                // attach to the sole terminal dataset without synthesising a node.
                (datasets.len() == 1)
                    .then(|| datasets.iter().next().cloned())
                    .flatten()
            } else {
                let mut starts: Vec<AssetId> = step_edges.iter().map(|e| e.from.clone()).collect();
                starts.sort();
                find_upstream_dataset(graph, &starts, incoming_by_node)
            }
        };

        let Some(anchor) = target else {
            continue;
        };
        if drawers
            .get(&anchor)
            .is_some_and(|d| d.kind != PlumbingKind::PublishGate)
        {
            continue;
        }
        // Guard against folding a gate output whose incoming edge starts at a
        // visible node strictly downstream of `anchor`, which would create a
        // cycle when Layer 2 rewrites incoming edges onto `anchor`
        // (`publish_gate_after_intermediate_step_does_not_create_cycle`).
        let produced: BTreeSet<AssetId> = produced_by_step
            .get(step_id)
            .into_iter()
            .flatten()
            .filter(|id| *id != &anchor)
            .cloned()
            .collect();
        if !produced.is_empty() {
            let downstream = nodes_downstream_of(graph, &anchor);
            let existing_hidden = drawers.get(&anchor).map(|d| &d.hidden_nodes);
            let introduces_cycle = produced.iter().any(|out_id| {
                incoming_by_node
                    .get(out_id)
                    .into_iter()
                    .flatten()
                    .any(|edge| {
                        edge.from != anchor
                            && !produced.contains(&edge.from)
                            && !existing_hidden.is_some_and(|h| h.contains(&edge.from))
                            && downstream.contains(&edge.from)
                    })
            });
            if introduces_cycle {
                continue;
            }
        }
        let drawer = drawers
            .entry(anchor.clone())
            .or_insert_with(|| DraftDrawer {
                kind: PlumbingKind::PublishGate,
                steps: BTreeSet::new(),
                hidden_nodes: BTreeSet::new(),
            });
        drawer.steps.insert(step_id.clone());
        drawer.hidden_nodes.extend(produced);
    }
}

fn derive_badges(
    graph: &AssetGraph,
    input: &ClassificationInput<'_>,
    step_stages: &BTreeMap<StepId, ResolvedStage>,
    incoming_by_step: &BTreeMap<StepId, Vec<&Edge>>,
    produced_by_step: &BTreeMap<StepId, BTreeSet<AssetId>>,
) -> (
    BTreeMap<StepId, Vec<KindBadge>>,
    BTreeMap<AssetId, Vec<KindBadge>>,
) {
    // Pass 1: intrinsic badges on nodes (file extensions, URL schemes, terminal/synthetic kinds).
    let mut raw_node_badges: BTreeMap<AssetId, BTreeSet<KindBadge>> = BTreeMap::new();
    for (id, node) in &graph.nodes {
        let badges = raw_node_badges.entry(id.clone()).or_default();
        match node.kind {
            AssetKind::Chart => {
                badges.insert(KindBadge::Chart);
            }
            AssetKind::Dashboard => {
                badges.insert(KindBadge::Dashboard);
            }
            AssetKind::Report => {
                badges.insert(KindBadge::Report);
            }
            AssetKind::Dataset => {
                badges.insert(
                    file_format_badge(&node.label)
                        .or_else(|| file_format_badge(id))
                        .unwrap_or(KindBadge::Parquet),
                );
            }
            AssetKind::Source => {
                let url = source_url_of(&graph.protocol, id);
                let lower = url.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    badges.insert(KindBadge::Http);
                }
                if let Some(fmt) = file_format_badge(url) {
                    badges.insert(fmt);
                }
            }
            AssetKind::File => {
                if let Some(badge) = kind_from_path(&node.label).or_else(|| kind_from_path(id)) {
                    badges.insert(badge);
                }
            }
            AssetKind::Table
            | AssetKind::Internal
            | AssetKind::Family
            | AssetKind::StageTile
            | AssetKind::GroupTile
            | AssetKind::Opaque => {}
        }
    }

    // Pass 2: step badges from SeamKind, SQL metadata/readers, and connected file/source nodes.
    let mut step_kinds: BTreeMap<StepId, Vec<KindBadge>> = BTreeMap::new();
    for (step_id, seam) in &graph.seams {
        let mut badges = BTreeSet::new();
        match &seam.kind {
            SeamKind::Op { name, .. } => match name.as_str() {
                "http_fetch" | "opendal_fetch" | "opendal_list" | "opendal_put"
                | "html_link_discover" => {
                    badges.insert(KindBadge::Http);
                }
                "dlt" => {
                    badges.insert(KindBadge::Dlt);
                }
                "archive_extract" | "archive_create" => {
                    badges.insert(KindBadge::Zip);
                }
                EXPORT_OP => {
                    badges.insert(KindBadge::Parquet);
                }
                "splink" => {
                    badges.insert(KindBadge::Splink);
                }
                // `text_embed` is no longer arc's, but a record an older arc made may name it.
                "ydf" | "ydf_apply" | "sklearn_linear" | "model_store" | "umap_project"
                | "reduce_columns" | "statsforecast" | "surprise" | "hmmlearn" | "highs"
                | "sklearn_mlp" | "rules" | "find_topics" | "analyse_text" | "image_embed"
                | "text_embed" => {
                    badges.insert(KindBadge::Ml);
                }
                GATE_OP | DATAPACKAGE_DESCRIBE_OP | DESCRIBE_WRITE_OP => {
                    badges.insert(KindBadge::FineType);
                }
                FRICTIONLESS_VALIDATE_OP => {
                    badges.insert(KindBadge::Check);
                }
                "uv" => {
                    badges.insert(KindBadge::Python);
                }
                // The file readers each load a table into the Protocol's
                // database inside arc.
                "ducklake_write" | "ducklake_publish" | "database_write" | "lake_descriptor"
                | "statistics_read" | "pdf_read" | "evtx_read" => {
                    badges.insert(KindBadge::DuckDb);
                }
                _ => {
                    badges.insert(KindBadge::Shell);
                }
            },
            SeamKind::Sql { .. } => {
                badges.insert(KindBadge::Sql);
                let sql = input.sql_sources.get(step_id).map(String::as_str);
                if let Some(sql) = sql {
                    add_sql_reader_badges(sql, &mut badges);
                }
                let is_clean_keys = sql.is_some_and(is_clean_keys_sql);
                if sql.is_some_and(is_join_sql)
                    || (step_stages.get(step_id) == Some(&ResolvedStage::Join)
                        && !has_tag(seam, "pre-join")
                        && !is_clean_keys)
                {
                    badges.insert(KindBadge::Join);
                }
            }
            SeamKind::Check { .. } => {
                badges.insert(KindBadge::Check);
            }
            SeamKind::Measure { .. } => {
                badges.insert(KindBadge::Sql);
            }
            SeamKind::Command => {
                badges.insert(KindBadge::Shell);
            }
            SeamKind::Opaque => {}
        }

        // Propagate format badges from directly connected File/Source/Dataset nodes.
        let connected = incoming_by_step
            .get(step_id)
            .into_iter()
            .flatten()
            .map(|e| &e.from)
            .chain(produced_by_step.get(step_id).into_iter().flatten());
        for node_id in connected {
            let Some(node) = graph.nodes.get(node_id) else {
                continue;
            };
            if !matches!(
                node.kind,
                AssetKind::File | AssetKind::Source | AssetKind::Dataset
            ) {
                continue;
            }
            if let Some(node_badges) = raw_node_badges.get(node_id) {
                for &badge in node_badges {
                    if matches!(
                        badge,
                        KindBadge::Csv
                            | KindBadge::Parquet
                            | KindBadge::Json
                            | KindBadge::Excel
                            | KindBadge::Zip
                            | KindBadge::DuckDb
                    ) {
                        badges.insert(badge);
                    }
                }
            }
        }

        step_kinds.insert(step_id.clone(), badges.into_iter().collect());
    }

    // Pass 3: relation/opaque/family nodes inherit their producing step's badges.
    let mut node_kinds = BTreeMap::new();
    for (id, node) in &graph.nodes {
        let mut badges = raw_node_badges.remove(id).unwrap_or_default();
        if matches!(
            node.kind,
            AssetKind::Table | AssetKind::Internal | AssetKind::Opaque | AssetKind::Family
        ) {
            if let Some(step) = graph.earliest_producer(id) {
                if let Some(sk) = step_kinds.get(step) {
                    badges.extend(sk.iter().copied());
                }
            }
        }
        node_kinds.insert(id.clone(), badges.into_iter().collect());
    }

    (step_kinds, node_kinds)
}

/// Deduplicate `kinds` (preserving first-seen order) and cap the returned list at
/// `max_shown`, returning `(shown, overflow_count)`.
#[must_use]
pub fn rollup_kinds(
    kinds: impl IntoIterator<Item = KindBadge>,
    max_shown: usize,
) -> (Vec<KindBadge>, usize) {
    let mut seen = BTreeSet::new();
    let mut unique = Vec::new();
    for kind in kinds {
        if seen.insert(kind) {
            unique.push(kind);
        }
    }
    let overflow = unique.len().saturating_sub(max_shown);
    unique.truncate(max_shown);
    (unique, overflow)
}

/// Classify every step and node in `graph` into stages, kind badges, and
/// outcome-first plumbing drawers.
#[must_use]
pub fn classify_graph(graph: &AssetGraph, input: &ClassificationInput<'_>) -> GraphClassification {
    let mut produced_by_step: BTreeMap<StepId, BTreeSet<AssetId>> = BTreeMap::new();
    for id in graph.nodes.keys() {
        if let Some(step) = graph.earliest_producer(id) {
            produced_by_step
                .entry(step.to_string())
                .or_default()
                .insert(id.clone());
        }
    }

    let mut incoming_by_step: BTreeMap<StepId, Vec<&Edge>> = BTreeMap::new();
    let mut incoming_by_node: BTreeMap<AssetId, Vec<&Edge>> = BTreeMap::new();
    let mut outgoing_by_node: BTreeMap<AssetId, Vec<&Edge>> = BTreeMap::new();
    for edge in &graph.edges {
        if let Some(via) = &edge.via {
            incoming_by_step.entry(via.clone()).or_default().push(edge);
        }
        incoming_by_node
            .entry(edge.to.clone())
            .or_default()
            .push(edge);
        outgoing_by_node
            .entry(edge.from.clone())
            .or_default()
            .push(edge);
    }

    let (mut draft_drawers, ingest_steps) = detect_ingest_drawers(
        graph,
        input,
        &produced_by_step,
        &incoming_by_step,
        &incoming_by_node,
        &outgoing_by_node,
    );

    let mut step_stages: BTreeMap<StepId, ResolvedStage> = BTreeMap::new();
    for (step_id, seam) in &graph.seams {
        if let Some(stage) = resolve_step_stage_pass_one(
            graph,
            seam,
            input,
            &ingest_steps,
            &produced_by_step,
            &outgoing_by_node,
        ) {
            step_stages.insert(step_id.clone(), stage);
        }
    }

    let prelim_node_stages = resolve_node_stages(graph, &step_stages);
    for (step_id, seam) in &graph.seams {
        if step_stages.contains_key(step_id) {
            continue;
        }
        let target_stage = seam.gate_target.as_ref().and_then(|id| {
            prelim_node_stages.get(id).cloned().or_else(|| {
                graph
                    .earliest_producer(id)
                    .and_then(|producer| step_stages.get(producer).cloned())
            })
        });
        let mut upstream: Vec<&AssetId> = incoming_by_step
            .get(step_id)
            .into_iter()
            .flatten()
            .map(|e| &e.from)
            .collect();
        upstream.sort();
        let stage = target_stage
            .or_else(|| {
                upstream
                    .into_iter()
                    .find_map(|id| prelim_node_stages.get(id).cloned())
            })
            .unwrap_or(ResolvedStage::Publish);
        debug_assert!(matches!(
            seam.kind,
            SeamKind::Check { .. } | SeamKind::Measure { .. }
        ));
        step_stages.insert(step_id.clone(), stage);
    }

    let node_stages = resolve_node_stages(graph, &step_stages);

    let pre_join_steps = attach_pre_join_drawers(
        graph,
        input,
        &ingest_steps,
        &step_stages,
        &produced_by_step,
        &outgoing_by_node,
        &mut draft_drawers,
    );
    let mut occupied_steps = ingest_steps;
    occupied_steps.extend(pre_join_steps);
    attach_publish_gate_drawers(
        graph,
        &occupied_steps,
        &produced_by_step,
        &incoming_by_step,
        &incoming_by_node,
        &mut draft_drawers,
    );

    let (step_kinds, node_kinds) = derive_badges(
        graph,
        input,
        &step_stages,
        &incoming_by_step,
        &produced_by_step,
    );

    let mut drawers = BTreeMap::new();
    let mut step_to_drawer_anchor = BTreeMap::new();
    for (anchor, draft) in draft_drawers {
        let mut steps: Vec<StepId> = draft.steps.into_iter().collect();
        steps.sort_by_key(|s| {
            (
                graph.seams.get(s).map_or(usize::MAX, |seam| seam.index),
                s.clone(),
            )
        });

        let mut drawer_kinds = BTreeSet::new();
        for step in &steps {
            step_to_drawer_anchor.insert(step.clone(), anchor.clone());
            if let Some(sk) = step_kinds.get(step) {
                drawer_kinds.extend(sk.iter().copied());
            }
        }
        let hidden_nodes: Vec<AssetId> = draft.hidden_nodes.into_iter().collect();
        for hidden in &hidden_nodes {
            if let Some(nk) = node_kinds.get(hidden) {
                drawer_kinds.extend(nk.iter().copied());
            }
        }

        let label = match draft.kind {
            PlumbingKind::Ingest => plural(steps.len(), "ingest step", "ingest steps"),
            PlumbingKind::PreJoin => {
                plural(steps.len(), "pre-join key clean", "pre-join key cleans")
            }
            PlumbingKind::PublishGate => plural(steps.len(), "publish gate", "publish gates"),
        };

        drawers.insert(
            anchor.clone(),
            PlumbingDrawer {
                anchor,
                kind: draft.kind,
                label,
                steps,
                hidden_nodes,
                kinds: drawer_kinds.into_iter().collect(),
            },
        );
    }

    GraphClassification {
        node_stages,
        step_stages,
        node_kinds,
        step_kinds,
        drawers,
        step_to_drawer_anchor,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    use crate::contract::parse_contract;
    use crate::contract_graph::build_contract_view;
    use crate::graph::{
        build_graph, load_model_sources, AssetGraph, AssetId, AssetKind, AssetNode, Edge, Seam,
        SeamKind, StepId,
    };
    use crate::manifest::parse_manifest_str;

    use super::{
        classify_graph, rollup_kinds, ClassificationInput, KindBadge, PlumbingKind, ResolvedStage,
    };

    fn empty_input<'a>(
        sql_sources: &'a BTreeMap<StepId, String>,
        source_steps: &'a BTreeSet<StepId>,
    ) -> ClassificationInput<'a> {
        ClassificationInput {
            sql_sources,
            source_steps,
        }
    }

    fn simple_seam(step: &str, index: usize, kind: SeamKind) -> Seam {
        Seam {
            step: step.to_string(),
            index,
            kind,
            gate: false,
            description: None,
            stage: None,
            stage_authored: false,
            group: None,
            tags: Vec::new(),
            command: None,
            gate_target: None,
        }
    }

    fn simple_node(id: &str, kind: AssetKind, label: &str, step: Option<&str>) -> AssetNode {
        AssetNode {
            id: id.to_string(),
            kind,
            label: label.to_string(),
            step: step.map(str::to_string),
            family_count: None,
            issue: None,
            stage: None,
            group: None,
            kinds: Vec::new(),
            plumbing_drawer: None,
            tile_steps: Vec::new(),
            tile_group_count: None,
        }
    }

    fn load_start_graph(rel_dir: &str) -> (AssetGraph, BTreeMap<StepId, String>) {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../")
            .join(rel_dir);
        let text = std::fs::read_to_string(dir.join("arcform.yaml")).expect("read arcform.yaml");
        let manifest = parse_manifest_str(&text).expect("parse manifest");
        let loaded = load_model_sources(&manifest, &dir);
        let graph = build_graph(&manifest, &loaded);
        let sql_sources = loaded
            .into_iter()
            .filter_map(|(k, v)| v.ok().map(|sql| (k, sql)))
            .collect();
        (graph, sql_sources)
    }

    #[test]
    fn operator_default_stages_match_arcform_catalog() {
        let sql_sources = BTreeMap::new();
        let source_steps = BTreeSet::new();
        let input = empty_input(&sql_sources, &source_steps);

        assert_eq!(ResolvedStage::from_raw("acquire"), ResolvedStage::Acquire);
        assert_eq!(ResolvedStage::from_raw(" Shape "), ResolvedStage::Shape);
        assert_eq!(ResolvedStage::from_raw("JOIN"), ResolvedStage::Join);
        assert_eq!(ResolvedStage::from_raw("model"), ResolvedStage::Model);
        assert_eq!(ResolvedStage::from_raw("Publish"), ResolvedStage::Publish);
        assert_eq!(
            ResolvedStage::from_raw(" audit "),
            ResolvedStage::Custom("audit".to_string())
        );

        assert_eq!(ResolvedStage::Acquire.canonical_rank(), 0);
        assert_eq!(ResolvedStage::Shape.canonical_rank(), 1);
        assert_eq!(ResolvedStage::Join.canonical_rank(), 2);
        assert_eq!(ResolvedStage::Model.canonical_rank(), 3);
        assert_eq!(ResolvedStage::Publish.canonical_rank(), 4);
        assert_eq!(
            ResolvedStage::Custom("audit".to_string()).canonical_rank(),
            5
        );
        assert_eq!(ResolvedStage::Acquire.display_label(), "Acquire");
        assert_eq!(
            ResolvedStage::Custom("audit".to_string()).display_label(),
            "audit"
        );
        assert_eq!(ResolvedStage::Join.palette_key(), "join");
        assert_eq!(
            ResolvedStage::Custom("audit".to_string()).palette_key(),
            "audit"
        );

        for op_name in arc::spec::operator_catalog_names() {
            let mut seams = BTreeMap::new();
            seams.insert(
                "op_step".to_string(),
                simple_seam(
                    "op_step",
                    0,
                    SeamKind::Op {
                        name: op_name.to_string(),
                        version: "1".to_string(),
                    },
                ),
            );
            let mut nodes = BTreeMap::new();
            if op_name == "parquet_export" {
                nodes.insert(
                    "file.p.out.parquet".to_string(),
                    simple_node(
                        "file.p.out.parquet",
                        AssetKind::Dataset,
                        "out.parquet",
                        Some("op_step"),
                    ),
                );
            }
            let graph = AssetGraph {
                protocol: "p".to_string(),
                nodes,
                seams,
                edges: Vec::new(),
                first_producers: BTreeMap::new(),
            };
            let class = classify_graph(&graph, &input);
            let expected = arc::spec::default_stage_for_operator(op_name)
                .map_or(ResolvedStage::Shape, ResolvedStage::from_raw);
            assert_eq!(
                class.step_stages.get("op_step"),
                Some(&expected),
                "operator {op_name}"
            );
        }

        // Mid-pipeline parquet_export (File consumed downstream) resolves to Shape;
        // terminal parquet_export (Dataset) resolves to Publish; authored stage wins.
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "asset.p.src".to_string(),
            simple_node("asset.p.src", AssetKind::Table, "src", None),
        );
        nodes.insert(
            "file.p.mid.parquet".to_string(),
            simple_node(
                "file.p.mid.parquet",
                AssetKind::File,
                "mid.parquet",
                Some("export_mid"),
            ),
        );
        nodes.insert(
            "asset.p.next".to_string(),
            simple_node(
                "asset.p.next",
                AssetKind::Table,
                "next",
                Some("consume_mid"),
            ),
        );
        nodes.insert(
            "file.p.final.parquet".to_string(),
            simple_node(
                "file.p.final.parquet",
                AssetKind::Dataset,
                "final.parquet",
                Some("export_final"),
            ),
        );
        let mut seams = BTreeMap::new();
        seams.insert(
            "export_mid".to_string(),
            simple_seam(
                "export_mid",
                0,
                SeamKind::Op {
                    name: "parquet_export".to_string(),
                    version: "1".to_string(),
                },
            ),
        );
        seams.insert(
            "consume_mid".to_string(),
            simple_seam(
                "consume_mid",
                1,
                SeamKind::Sql {
                    model: "models/next.sql".to_string(),
                },
            ),
        );
        seams.insert(
            "export_final".to_string(),
            simple_seam(
                "export_final",
                2,
                SeamKind::Op {
                    name: "parquet_export".to_string(),
                    version: "1".to_string(),
                },
            ),
        );
        let mut authored_fetch = simple_seam(
            "authored_fetch",
            3,
            SeamKind::Op {
                name: "http_fetch".to_string(),
                version: "1".to_string(),
            },
        );
        authored_fetch.stage = Some("audit".to_string());
        authored_fetch.stage_authored = true;
        seams.insert("authored_fetch".to_string(), authored_fetch);

        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: vec![
                Edge {
                    from: "asset.p.src".to_string(),
                    to: "file.p.mid.parquet".to_string(),
                    via: Some("export_mid".to_string()),
                    shield: false,
                },
                Edge {
                    from: "file.p.mid.parquet".to_string(),
                    to: "asset.p.next".to_string(),
                    via: Some("consume_mid".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.next".to_string(),
                    to: "file.p.final.parquet".to_string(),
                    via: Some("export_final".to_string()),
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };
        let class = classify_graph(&graph, &input);
        assert_eq!(class.step_stages["export_mid"], ResolvedStage::Shape);
        assert_eq!(
            class.node_stages["file.p.mid.parquet"],
            ResolvedStage::Shape
        );
        assert_eq!(class.step_stages["export_final"], ResolvedStage::Publish);
        assert_eq!(
            class.node_stages["file.p.final.parquet"],
            ResolvedStage::Publish
        );
        assert_eq!(
            class.step_stages["authored_fetch"],
            ResolvedStage::Custom("audit".to_string())
        );
        assert!(arc::spec::default_stage_for_operator("run_protocol").is_none());
    }

    #[test]
    fn sql_join_and_clean_keys_resolve_to_join_and_attach_pre_join_drawer() {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "asset.p.orders".to_string(),
            simple_node("asset.p.orders", AssetKind::Table, "orders", None),
        );
        nodes.insert(
            "asset.p.customers".to_string(),
            simple_node("asset.p.customers", AssetKind::Table, "customers", None),
        );
        nodes.insert(
            "asset.p.orders_clean_keys".to_string(),
            simple_node(
                "asset.p.orders_clean_keys",
                AssetKind::Table,
                "orders_clean_keys",
                Some("clean_orders_key"),
            ),
        );
        nodes.insert(
            "asset.p.customers_clean_keys".to_string(),
            simple_node(
                "asset.p.customers_clean_keys",
                AssetKind::Table,
                "customers_clean_keys",
                Some("clean_customers_key"),
            ),
        );
        nodes.insert(
            "asset.p.orders_joined".to_string(),
            simple_node(
                "asset.p.orders_joined",
                AssetKind::Table,
                "orders_joined",
                Some("join_orders"),
            ),
        );
        nodes.insert(
            "asset.p.recorded_join".to_string(),
            simple_node(
                "asset.p.recorded_join",
                AssetKind::Table,
                "recorded_join",
                Some("join_recorded"),
            ),
        );
        let mut seams = BTreeMap::new();
        seams.insert(
            "clean_orders_key".to_string(),
            simple_seam(
                "clean_orders_key",
                0,
                SeamKind::Sql {
                    model: "models/clean_orders.sql".to_string(),
                },
            ),
        );
        let mut tagged_clean = simple_seam(
            "clean_customers_key",
            1,
            SeamKind::Sql {
                model: "models/clean_customers.sql".to_string(),
            },
        );
        tagged_clean.tags = vec!["plumbing".to_string(), "pre-join".to_string()];
        seams.insert("clean_customers_key".to_string(), tagged_clean);
        seams.insert(
            "join_orders".to_string(),
            simple_seam(
                "join_orders",
                2,
                SeamKind::Sql {
                    model: "models/join.sql".to_string(),
                },
            ),
        );
        seams.insert(
            "join_recorded".to_string(),
            simple_seam(
                "join_recorded",
                3,
                SeamKind::Sql {
                    model: "models/recorded.sql".to_string(),
                },
            ),
        );
        let edges = vec![
            Edge {
                from: "asset.p.orders".to_string(),
                to: "asset.p.orders_clean_keys".to_string(),
                via: Some("clean_orders_key".to_string()),
                shield: false,
            },
            Edge {
                from: "asset.p.customers".to_string(),
                to: "asset.p.customers_clean_keys".to_string(),
                via: Some("clean_customers_key".to_string()),
                shield: false,
            },
            Edge {
                from: "asset.p.orders_clean_keys".to_string(),
                to: "asset.p.orders_joined".to_string(),
                via: Some("join_orders".to_string()),
                shield: false,
            },
            Edge {
                from: "asset.p.customers_clean_keys".to_string(),
                to: "asset.p.orders_joined".to_string(),
                via: Some("join_orders".to_string()),
                shield: false,
            },
            Edge {
                from: "asset.p.orders_joined".to_string(),
                to: "asset.p.recorded_join".to_string(),
                via: Some("join_recorded".to_string()),
                shield: false,
            },
        ];
        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges,
            first_producers: BTreeMap::new(),
        };
        let mut sql_sources = BTreeMap::new();
        sql_sources.insert(
            "clean_orders_key".to_string(),
            "-- brightfield-clean-keys: {\"source_table\":\"orders\",\"side\":\"left\",\"key_columns\":[\"id\"]}\nCREATE OR REPLACE TABLE orders_clean_keys AS SELECT * FROM orders;".to_string(),
        );
        sql_sources.insert(
            "join_orders".to_string(),
            "-- brightfield-join: {\"left_table\":\"orders\",\"right_table\":\"customers\",\"kind\":\"left\"}\nCREATE OR REPLACE TABLE orders_joined AS SELECT * FROM orders_clean_keys LEFT JOIN customers_clean_keys USING (id);".to_string(),
        );
        sql_sources.insert(
            "join_recorded".to_string(),
            "-- generated: arc\n-- operation: {\"operation\":\"join-tables\",\"on\":\"orders_joined\",\"reads\":{\"other\":\"customers\"}}\nCREATE OR REPLACE TABLE recorded_join AS SELECT * FROM orders_joined;".to_string(),
        );
        let source_steps = BTreeSet::new();
        let class = classify_graph(&graph, &empty_input(&sql_sources, &source_steps));

        assert_eq!(class.step_stages["clean_orders_key"], ResolvedStage::Join);
        assert_eq!(
            class.step_stages["clean_customers_key"],
            ResolvedStage::Join
        );
        assert_eq!(class.step_stages["join_orders"], ResolvedStage::Join);
        assert_eq!(class.step_stages["join_recorded"], ResolvedStage::Join);

        let anchor: AssetId = "asset.p.orders_joined".to_string();
        let drawer = class
            .drawers
            .get(&anchor)
            .expect("pre-join drawer attached to join output");
        assert_eq!(drawer.kind, PlumbingKind::PreJoin);
        assert_eq!(drawer.label, "2 pre-join key cleans");
        assert_eq!(
            drawer.steps,
            vec![
                "clean_orders_key".to_string(),
                "clean_customers_key".to_string(),
            ]
        );
        assert_eq!(
            drawer.hidden_nodes,
            vec![
                "asset.p.customers_clean_keys".to_string(),
                "asset.p.orders_clean_keys".to_string(),
            ]
        );
        assert_eq!(
            class.step_to_drawer_anchor.get("clean_orders_key"),
            Some(&anchor)
        );
        assert_eq!(
            class.step_to_drawer_anchor.get("clean_customers_key"),
            Some(&anchor)
        );

        // Single pre-join key clean uses singular wording.
        let mut single_graph = graph;
        single_graph.seams.remove("clean_customers_key");
        single_graph.nodes.remove("asset.p.customers_clean_keys");
        single_graph
            .edges
            .retain(|e| e.via.as_deref() != Some("clean_customers_key"));
        single_graph
            .edges
            .retain(|e| e.from != "asset.p.customers_clean_keys");
        let single_class = classify_graph(&single_graph, &empty_input(&sql_sources, &source_steps));
        assert_eq!(single_class.drawers[&anchor].label, "1 pre-join key clean");
    }

    #[test]
    fn legacy_own_files_ingest_chain_folds_while_getting_started_raw_steps_stay_unfolded() {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "file.p.data/countries.csv".to_string(),
            simple_node(
                "file.p.data/countries.csv",
                AssetKind::File,
                "data/countries.csv",
                None,
            ),
        );
        nodes.insert(
            "asset.p.raw_countries".to_string(),
            simple_node(
                "asset.p.raw_countries",
                AssetKind::Table,
                "raw_countries",
                Some("load_countries"),
            ),
        );
        nodes.insert(
            "asset.p.countries".to_string(),
            simple_node(
                "asset.p.countries",
                AssetKind::Table,
                "countries",
                Some("silver_countries"),
            ),
        );
        nodes.insert(
            "asset.p.countries__failed".to_string(),
            simple_node(
                "asset.p.countries__failed",
                AssetKind::Table,
                "countries__failed",
                Some("failed_countries"),
            ),
        );
        let mut seams = BTreeMap::new();
        seams.insert(
            "load_countries".to_string(),
            simple_seam(
                "load_countries",
                0,
                SeamKind::Sql {
                    model: "models/01_load_countries.sql".to_string(),
                },
            ),
        );
        seams.insert(
            "silver_countries".to_string(),
            simple_seam(
                "silver_countries",
                1,
                SeamKind::Sql {
                    model: "models/02_silver_countries.sql".to_string(),
                },
            ),
        );
        seams.insert(
            "failed_countries".to_string(),
            simple_seam(
                "failed_countries",
                2,
                SeamKind::Sql {
                    model: "models/03_failed_countries.sql".to_string(),
                },
            ),
        );
        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: vec![
                Edge {
                    from: "file.p.data/countries.csv".to_string(),
                    to: "asset.p.raw_countries".to_string(),
                    via: Some("load_countries".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_countries".to_string(),
                    to: "asset.p.countries".to_string(),
                    via: Some("silver_countries".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_countries".to_string(),
                    to: "asset.p.countries__failed".to_string(),
                    via: Some("failed_countries".to_string()),
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };
        let sql_sources = BTreeMap::new();
        let source_steps = BTreeSet::new();
        let class = classify_graph(&graph, &empty_input(&sql_sources, &source_steps));

        let anchor = "asset.p.countries".to_string();
        let drawer = class
            .drawers
            .get(&anchor)
            .expect("legacy ingest chain attaches to countries");
        assert_eq!(drawer.kind, PlumbingKind::Ingest);
        assert_eq!(drawer.label, "3 ingest steps");
        assert_eq!(
            drawer.steps,
            vec![
                "load_countries".to_string(),
                "silver_countries".to_string(),
                "failed_countries".to_string(),
            ]
        );
        for hidden in [
            "file.p.data/countries.csv",
            "asset.p.raw_countries",
            "asset.p.countries__failed",
        ] {
            assert!(
                drawer.hidden_nodes.contains(&hidden.to_string()),
                "expected {hidden} in hidden_nodes: {:?}",
                drawer.hidden_nodes
            );
        }
        assert!(!drawer.hidden_nodes.contains(&anchor));
        assert_eq!(class.node_stages[&anchor], ResolvedStage::Acquire);
        assert_eq!(class.step_stages["load_countries"], ResolvedStage::Acquire);
        assert_eq!(
            class.step_stages["silver_countries"],
            ResolvedStage::Acquire
        );
        assert_eq!(
            class.step_stages["failed_countries"],
            ResolvedStage::Acquire
        );

        // Shared source file read outside the ingest chain must remain visible.
        let mut shared = graph;
        shared.nodes.insert(
            "asset.p.side_read".to_string(),
            simple_node(
                "asset.p.side_read",
                AssetKind::Table,
                "side_read",
                Some("other_read"),
            ),
        );
        shared.seams.insert(
            "other_read".to_string(),
            simple_seam(
                "other_read",
                3,
                SeamKind::Sql {
                    model: "models/other.sql".to_string(),
                },
            ),
        );
        shared.edges.push(Edge {
            from: "file.p.data/countries.csv".to_string(),
            to: "asset.p.side_read".to_string(),
            via: Some("other_read".to_string()),
            shield: false,
        });
        let shared_class = classify_graph(&shared, &empty_input(&sql_sources, &source_steps));
        assert!(!shared_class.drawers[&anchor]
            .hidden_nodes
            .contains(&"file.p.data/countries.csv".to_string()));

        // Getting-started Protocols carrying raw_* steps without load_*/silver_* chains stay unfolded.
        for start in [
            "examples/starts/nyc-yellow-taxi",
            "examples/starts/palmer-penguins",
            "examples/starts/epoch-ai-models",
        ] {
            let (start_graph, start_sql) = load_start_graph(start);
            let start_class = classify_graph(&start_graph, &empty_input(&start_sql, &source_steps));
            assert!(
                start_class.drawers.is_empty(),
                "{start} must produce zero plumbing drawers, got {:?}",
                start_class.drawers
            );
            assert!(
                start_class.step_to_drawer_anchor.is_empty(),
                "{start} must map zero steps to drawers"
            );
        }
    }

    #[test]
    fn tagged_ingest_and_source_steps_fold_and_checks_inherit_target_stage() {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "file.p.data/orders.csv".to_string(),
            simple_node(
                "file.p.data/orders.csv",
                AssetKind::File,
                "data/orders.csv",
                None,
            ),
        );
        nodes.insert(
            "asset.p.raw_orders".to_string(),
            simple_node(
                "asset.p.raw_orders",
                AssetKind::Table,
                "raw_orders",
                Some("ingest_orders_raw"),
            ),
        );
        nodes.insert(
            "asset.p.orders".to_string(),
            simple_node(
                "asset.p.orders",
                AssetKind::Table,
                "orders",
                Some("clean_orders"),
            ),
        );
        let mut seams = BTreeMap::new();
        let mut s0 = simple_seam(
            "ingest_orders_raw",
            0,
            SeamKind::Sql {
                model: "models/01.sql".to_string(),
            },
        );
        s0.stage = Some("acquire".to_string());
        s0.stage_authored = true;
        s0.group = Some("ingest/orders".to_string());
        s0.tags = vec!["plumbing".to_string()];
        seams.insert("ingest_orders_raw".to_string(), s0);
        let mut s1 = simple_seam(
            "clean_orders",
            1,
            SeamKind::Sql {
                model: "models/02.sql".to_string(),
            },
        );
        s1.group = Some("ingest/orders".to_string());
        s1.tags = vec!["plumbing".to_string()];
        seams.insert("clean_orders".to_string(), s1);
        seams.insert(
            "check_orders".to_string(),
            simple_seam(
                "check_orders",
                2,
                SeamKind::Check {
                    model: "checks/orders.sql".to_string(),
                },
            ),
        );
        seams.insert(
            "check_unattached".to_string(),
            simple_seam(
                "check_unattached",
                3,
                SeamKind::Check {
                    model: "checks/none.sql".to_string(),
                },
            ),
        );
        nodes.insert(
            "stmt.p.check_orders#effect".to_string(),
            simple_node(
                "stmt.p.check_orders#effect",
                AssetKind::Opaque,
                "check_orders",
                Some("check_orders"),
            ),
        );
        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: vec![
                Edge {
                    from: "file.p.data/orders.csv".to_string(),
                    to: "asset.p.raw_orders".to_string(),
                    via: Some("ingest_orders_raw".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_orders".to_string(),
                    to: "asset.p.orders".to_string(),
                    via: Some("clean_orders".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.orders".to_string(),
                    to: "stmt.p.check_orders#effect".to_string(),
                    via: Some("check_orders".to_string()),
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };
        let sql_sources = BTreeMap::new();
        let source_steps = BTreeSet::new();
        let class = classify_graph(&graph, &empty_input(&sql_sources, &source_steps));
        let drawer = &class.drawers["asset.p.orders"];
        assert_eq!(drawer.kind, PlumbingKind::Ingest);
        assert_eq!(drawer.label, "2 ingest steps");
        assert_eq!(class.step_stages["check_orders"], ResolvedStage::Acquire);
        assert_eq!(
            class.step_stages["check_unattached"],
            ResolvedStage::Publish
        );
    }

    #[test]
    fn publish_gates_attach_to_terminal_dataset_on_both_manifest_and_contract_paths() {
        let yaml = r"
name: gated
engine: duckdb
steps:
  - name: build_out
    sql: models/out.sql
    produces: [out_rows]
  - name: export_out
    op: parquet_export@1
    with:
      input: out_rows
      dest: build/out.parquet
  - name: validate_types
    op: finetype_validate@1
    with:
      parquet: build/out.parquet
      schema: schema.finetype.json
  - name: describe_out
    op: datapackage_describe@1
    with:
      parquet: build/out.parquet
      overrides: descriptor.overrides.json
      out: build/datapackage.json
  - name: validate_pkg
    op: frictionless_validate@1
    with:
      descriptor: build/datapackage.json
";
        let manifest = parse_manifest_str(yaml).expect("parse manifest");
        let mut loaded = BTreeMap::new();
        loaded.insert(
            "build_out".to_string(),
            Ok("CREATE OR REPLACE TABLE out_rows AS SELECT 1 AS id;".to_string()),
        );
        let m_graph = build_graph(&manifest, &loaded);
        let dataset_id = "file.gated.build/out.parquet".to_string();
        assert_eq!(m_graph.nodes[&dataset_id].kind, AssetKind::Dataset);
        assert!(m_graph.edges.iter().any(|e| e.to == dataset_id && e.shield));
        assert!(m_graph
            .nodes
            .values()
            .all(|n| n.step.as_deref() != Some("validate_types")));

        let mut sql_sources = BTreeMap::new();
        sql_sources.insert(
            "build_out".to_string(),
            "CREATE OR REPLACE TABLE out_rows AS SELECT 1 AS id;".to_string(),
        );
        let source_steps = BTreeSet::new();
        let m_class = classify_graph(&m_graph, &empty_input(&sql_sources, &source_steps));
        let m_drawer = m_class
            .drawers
            .get(&dataset_id)
            .expect("manifest publish gates drawer");
        assert_eq!(m_drawer.kind, PlumbingKind::PublishGate);
        assert_eq!(m_drawer.label, "3 publish gates");
        assert_eq!(
            m_drawer.steps,
            vec![
                "validate_types".to_string(),
                "describe_out".to_string(),
                "validate_pkg".to_string(),
            ]
        );
        assert!(m_drawer
            .hidden_nodes
            .contains(&"file.gated.build/datapackage.json".to_string()));
        assert!(m_drawer
            .hidden_nodes
            .contains(&"stmt.gated.validate_pkg#effect".to_string()));

        // Contract path: frictionless_validate carries no AssetNode in contract.assets.
        let contract_json = r#"{
          "contract_version": "b5/1",
          "run": { "run_id": "r1", "protocol": { "name": "gated" }, "outcome": "success" },
          "assets": [
            { "id": "table:out_rows", "kind": "table", "name": "out_rows",
              "produced_by": "build_out", "consumed_by": ["export_out"] },
            { "id": "file:build/out.parquet", "kind": "file", "name": "out.parquet",
              "produced_by": "export_out", "consumed_by": ["validate_types", "describe_out"] },
            { "id": "file:build/datapackage.json", "kind": "file", "name": "datapackage.json",
              "produced_by": "describe_out", "consumed_by": ["validate_pkg"] }
          ],
          "steps": [
            { "name": "build_out", "kind": "sql", "status": { "state": "success" } },
            { "name": "export_out", "kind": "op",
              "op_ref": { "name": "parquet_export", "version_resolved": "1" },
              "status": { "state": "success" } },
            { "name": "validate_types", "kind": "op",
              "op_ref": { "name": "finetype_validate", "version_resolved": "1" },
              "status": { "state": "success" } },
            { "name": "describe_out", "kind": "op",
              "op_ref": { "name": "datapackage_describe", "version_resolved": "1" },
              "status": { "state": "success" } },
            { "name": "validate_pkg", "kind": "op",
              "op_ref": { "name": "frictionless_validate", "version_resolved": "1" },
              "status": { "state": "success" } }
          ]
        }"#;
        let view = build_contract_view(&parse_contract(contract_json.as_bytes()).expect("parse"));
        assert!(view
            .graph
            .edges
            .iter()
            .any(|e| e.to == dataset_id && e.shield));
        assert!(view
            .graph
            .nodes
            .values()
            .all(|n| n.step.as_deref() != Some("validate_types")));
        assert!(view
            .graph
            .nodes
            .values()
            .all(|n| n.step.as_deref() != Some("validate_pkg")));

        let c_class = classify_graph(&view.graph, &empty_input(&sql_sources, &source_steps));
        let c_drawer = c_class
            .drawers
            .get(&dataset_id)
            .expect("contract publish gates drawer");
        assert_eq!(c_drawer.kind, PlumbingKind::PublishGate);
        assert_eq!(c_drawer.label, "3 publish gates");
        assert_eq!(
            c_drawer.steps,
            vec![
                "validate_types".to_string(),
                "describe_out".to_string(),
                "validate_pkg".to_string(),
            ]
        );
        assert_eq!(
            c_drawer.hidden_nodes,
            vec!["file.gated.build/datapackage.json".to_string()]
        );

        // Two-gate fixture (edgar_gleif) reports "2 publish gates".
        let (edgar_graph, edgar_sql) = load_start_graph("examples/protocol/edgar_gleif");
        let edgar_class = classify_graph(&edgar_graph, &empty_input(&edgar_sql, &source_steps));
        let edgar_drawer = &edgar_class.drawers["file.edgar_gleif.build/edgar_gleif.parquet"];
        assert_eq!(edgar_drawer.kind, PlumbingKind::PublishGate);
        assert_eq!(edgar_drawer.label, "2 publish gates");
        assert_eq!(
            edgar_drawer.steps,
            vec!["validate".to_string(), "describe".to_string()]
        );
        assert_eq!(
            edgar_drawer.hidden_nodes,
            vec!["file.edgar_gleif.datapackage.json".to_string()]
        );

        // A gate shielding a non-Dataset file must not mis-attach to an unrelated Dataset.
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "file.p.mid.parquet".to_string(),
            simple_node(
                "file.p.mid.parquet",
                AssetKind::File,
                "mid.parquet",
                Some("exp_mid"),
            ),
        );
        nodes.insert(
            "file.p.out.parquet".to_string(),
            simple_node(
                "file.p.out.parquet",
                AssetKind::Dataset,
                "out.parquet",
                Some("exp_out"),
            ),
        );
        let mut seams = BTreeMap::new();
        let mut gate = simple_seam(
            "guard_mid",
            0,
            SeamKind::Op {
                name: "finetype_validate".to_string(),
                version: "1".to_string(),
            },
        );
        gate.gate = true;
        seams.insert("guard_mid".to_string(), gate);
        let unrelated = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: vec![Edge {
                from: "file.p.out.parquet".to_string(),
                to: "file.p.mid.parquet".to_string(),
                via: None,
                shield: true,
            }],
            first_producers: BTreeMap::new(),
        };
        let unrelated_class =
            classify_graph(&unrelated, &empty_input(&BTreeMap::new(), &source_steps));
        assert!(unrelated_class.drawers.is_empty());
    }

    #[test]
    fn automatic_kind_badges_and_rollup_cap() {
        let labels = [
            (KindBadge::Csv, "CSV"),
            (KindBadge::Parquet, "Parquet"),
            (KindBadge::Json, "JSON"),
            (KindBadge::Excel, "Excel"),
            (KindBadge::Http, "HTTP"),
            (KindBadge::Dlt, "DLT"),
            (KindBadge::Zip, "ZIP"),
            (KindBadge::Splink, "Splink"),
            (KindBadge::Ml, "ML"),
            (KindBadge::FineType, "FineType"),
            (KindBadge::Check, "Check"),
            (KindBadge::Python, "Python"),
            (KindBadge::Join, "Join"),
            (KindBadge::Sql, "SQL"),
            (KindBadge::Shell, "Shell"),
            (KindBadge::DuckDb, "DuckDB"),
            (KindBadge::Chart, "Chart"),
            (KindBadge::Dashboard, "Dashboard"),
            (KindBadge::Report, "Report"),
        ];
        for (badge, expected) in labels {
            assert_eq!(badge.label(), expected);
        }

        let (shown, overflow) = rollup_kinds(
            [
                KindBadge::Csv,
                KindBadge::Parquet,
                KindBadge::Csv,
                KindBadge::Http,
                KindBadge::Sql,
                KindBadge::Join,
            ],
            3,
        );
        assert_eq!(
            shown,
            vec![KindBadge::Csv, KindBadge::Parquet, KindBadge::Http]
        );
        assert_eq!(overflow, 2);

        let (empty, overflow_zero) = rollup_kinds([KindBadge::Csv, KindBadge::Sql], 0);
        assert!(empty.is_empty());
        assert_eq!(overflow_zero, 2);

        let mut nodes = BTreeMap::new();
        nodes.insert(
            "source.p.https://example.com/a.csv".to_string(),
            simple_node(
                "source.p.https://example.com/a.csv",
                AssetKind::Source,
                "example.com",
                None,
            ),
        );
        nodes.insert(
            "file.p.data/book.xlsx".to_string(),
            simple_node(
                "file.p.data/book.xlsx",
                AssetKind::File,
                "data/book.xlsx",
                None,
            ),
        );
        nodes.insert(
            "file.p.data/meta.json".to_string(),
            simple_node(
                "file.p.data/meta.json",
                AssetKind::File,
                "data/meta.json",
                None,
            ),
        );
        nodes.insert(
            "file.p.data/archive.zip".to_string(),
            simple_node(
                "file.p.data/archive.zip",
                AssetKind::File,
                "data/archive.zip",
                None,
            ),
        );
        nodes.insert(
            "file.p.data/store.duckdb".to_string(),
            simple_node(
                "file.p.data/store.duckdb",
                AssetKind::File,
                "data/store.duckdb",
                None,
            ),
        );
        nodes.insert(
            "file.p.out.parquet".to_string(),
            simple_node(
                "file.p.out.parquet",
                AssetKind::Dataset,
                "out.parquet",
                Some("s_export"),
            ),
        );
        nodes.insert(
            "chart.p.c1".to_string(),
            simple_node("chart.p.c1", AssetKind::Chart, "c1", None),
        );
        nodes.insert(
            "dashboard.p.d1".to_string(),
            simple_node("dashboard.p.d1", AssetKind::Dashboard, "d1", None),
        );
        nodes.insert(
            "report.p.r1".to_string(),
            simple_node("report.p.r1", AssetKind::Report, "r1", None),
        );

        let mut seams = BTreeMap::new();
        for (idx, (name, kind)) in [
            (
                "s_http",
                SeamKind::Op {
                    name: "http_fetch".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_dlt",
                SeamKind::Op {
                    name: "dlt".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_zip",
                SeamKind::Op {
                    name: "archive_extract".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_splink",
                SeamKind::Op {
                    name: "splink".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_ml",
                SeamKind::Op {
                    name: "ydf".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_forecast",
                SeamKind::Op {
                    name: "statsforecast".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_recommend",
                SeamKind::Op {
                    name: "surprise".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_ft",
                SeamKind::Op {
                    name: "finetype_validate".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_py",
                SeamKind::Op {
                    name: "uv".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_export",
                SeamKind::Op {
                    name: "parquet_export".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_duck",
                SeamKind::Op {
                    name: "ducklake_write".into(),
                    version: "1".into(),
                },
            ),
            (
                "s_check",
                SeamKind::Check {
                    model: "checks/c.sql".into(),
                },
            ),
            (
                "s_sql",
                SeamKind::Sql {
                    model: "models/m.sql".into(),
                },
            ),
            (
                "s_join",
                SeamKind::Sql {
                    model: "models/j.sql".into(),
                },
            ),
            ("s_cmd", SeamKind::Command),
        ]
        .into_iter()
        .enumerate()
        {
            seams.insert(name.to_string(), simple_seam(name, idx, kind));
        }

        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: Vec::new(),
            first_producers: BTreeMap::new(),
        };
        let mut sql_sources = BTreeMap::new();
        sql_sources.insert(
            "s_join".to_string(),
            "-- brightfield-join: {\"left_table\":\"a\",\"right_table\":\"b\",\"kind\":\"left\"}\nCREATE TABLE j AS SELECT 1;".to_string(),
        );
        let source_steps = BTreeSet::new();
        let class = classify_graph(&graph, &empty_input(&sql_sources, &source_steps));

        assert!(class.node_kinds["source.p.https://example.com/a.csv"].contains(&KindBadge::Http));
        assert!(class.node_kinds["source.p.https://example.com/a.csv"].contains(&KindBadge::Csv));
        assert!(class.node_kinds["file.p.data/book.xlsx"].contains(&KindBadge::Excel));
        assert!(class.node_kinds["file.p.data/meta.json"].contains(&KindBadge::Json));
        assert!(class.node_kinds["file.p.data/archive.zip"].contains(&KindBadge::Zip));
        assert!(class.node_kinds["file.p.data/store.duckdb"].contains(&KindBadge::DuckDb));
        assert!(class.node_kinds["file.p.out.parquet"].contains(&KindBadge::Parquet));
        assert!(class.node_kinds["chart.p.c1"].contains(&KindBadge::Chart));
        assert!(class.node_kinds["dashboard.p.d1"].contains(&KindBadge::Dashboard));
        assert!(class.node_kinds["report.p.r1"].contains(&KindBadge::Report));

        assert!(class.step_kinds["s_http"].contains(&KindBadge::Http));
        assert!(class.step_kinds["s_dlt"].contains(&KindBadge::Dlt));
        assert!(class.step_kinds["s_zip"].contains(&KindBadge::Zip));
        assert!(class.step_kinds["s_splink"].contains(&KindBadge::Splink));
        assert!(class.step_kinds["s_ml"].contains(&KindBadge::Ml));
        assert!(class.step_kinds["s_forecast"].contains(&KindBadge::Ml));
        assert!(class.step_kinds["s_recommend"].contains(&KindBadge::Ml));
        assert!(class.step_kinds["s_ft"].contains(&KindBadge::FineType));
        assert!(class.step_kinds["s_py"].contains(&KindBadge::Python));
        assert!(class.step_kinds["s_export"].contains(&KindBadge::Parquet));
        assert!(class.step_kinds["s_duck"].contains(&KindBadge::DuckDb));
        assert!(class.step_kinds["s_check"].contains(&KindBadge::Check));
        assert!(class.step_kinds["s_sql"].contains(&KindBadge::Sql));
        assert!(class.step_kinds["s_join"].contains(&KindBadge::Join));
        assert!(class.step_kinds["s_cmd"].contains(&KindBadge::Shell));
    }

    #[test]
    fn a_file_reader_step_carries_the_duckdb_badge_and_not_the_shells() {
        let ops = [
            ("statistics_read", KindBadge::DuckDb),
            ("pdf_read", KindBadge::DuckDb),
            ("evtx_read", KindBadge::DuckDb),
            ("opendal_list", KindBadge::Http),
            ("opendal_put", KindBadge::Http),
            ("archive_create", KindBadge::Zip),
            ("bun", KindBadge::Shell),
        ];
        let mut seams = BTreeMap::new();
        for (idx, (op, _)) in ops.iter().enumerate() {
            let kind = SeamKind::Op {
                name: (*op).into(),
                version: "1".into(),
            };
            seams.insert((*op).to_string(), simple_seam(op, idx, kind));
        }
        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes: BTreeMap::new(),
            seams,
            edges: Vec::new(),
            first_producers: BTreeMap::new(),
        };
        let sql_sources = BTreeMap::new();
        let source_steps = BTreeSet::new();
        let class = classify_graph(&graph, &empty_input(&sql_sources, &source_steps));
        for (op, badge) in ops {
            assert_eq!(class.step_kinds[op], vec![badge], "{op}");
        }
    }

    #[test]
    fn multiple_dataset_and_file_finetype_gates_attribute_exactly() {
        let yaml = r"
name: multi
engine: duckdb
steps:
  - name: build_a
    sql: models/a.sql
    produces: [tbl_a]
  - name: export_a
    op: parquet_export@1
    with:
      input: tbl_a
      dest: build/a.parquet
  - name: validate_a
    op: finetype_validate@1
    with:
      parquet: build/a.parquet
      schema: schema_a.finetype.json
  - name: build_mid
    sql: models/mid.sql
    produces: [tbl_mid]
  - name: export_mid
    op: parquet_export@1
    with:
      input: tbl_mid
      dest: build/mid.parquet
  - name: validate_mid
    op: finetype_validate@1
    with:
      parquet: build/mid.parquet
      schema: schema_mid.finetype.json
  - name: build_b
    sql: models/b.sql
    depends_on: [build/mid.parquet]
    produces: [tbl_b]
  - name: export_b
    op: parquet_export@1
    with:
      input: tbl_b
      dest: build/b.parquet
  - name: validate_b
    op: finetype_validate@1
    with:
      parquet: build/b.parquet
      schema: schema_b.finetype.json
";
        let manifest = parse_manifest_str(yaml).expect("parse manifest");
        let mut loaded = BTreeMap::new();
        loaded.insert(
            "build_a".to_string(),
            Ok("CREATE OR REPLACE TABLE tbl_a AS SELECT 1 AS id;".to_string()),
        );
        loaded.insert(
            "build_mid".to_string(),
            Ok("CREATE OR REPLACE TABLE tbl_mid AS SELECT 1 AS id;".to_string()),
        );
        loaded.insert(
            "build_b".to_string(),
            Ok("CREATE OR REPLACE TABLE tbl_b AS SELECT 1 AS id;".to_string()),
        );
        let m_graph = build_graph(&manifest, &loaded);
        let ds_a = "file.multi.build/a.parquet".to_string();
        let ds_b = "file.multi.build/b.parquet".to_string();
        let mid_file = "file.multi.build/mid.parquet".to_string();
        assert_eq!(m_graph.nodes[&ds_a].kind, AssetKind::Dataset);
        assert_eq!(m_graph.nodes[&ds_b].kind, AssetKind::Dataset);
        assert_eq!(m_graph.nodes[&mid_file].kind, AssetKind::File);
        assert_eq!(
            m_graph.seams["validate_a"].gate_target.as_ref(),
            Some(&ds_a)
        );
        assert_eq!(
            m_graph.seams["validate_b"].gate_target.as_ref(),
            Some(&ds_b)
        );
        assert_eq!(
            m_graph.seams["validate_mid"].gate_target.as_ref(),
            Some(&mid_file)
        );

        let sql_sources = BTreeMap::new();
        let source_steps = BTreeSet::new();
        let m_class = classify_graph(&m_graph, &empty_input(&sql_sources, &source_steps));
        assert_eq!(m_class.drawers.len(), 2);
        assert_eq!(m_class.drawers[&ds_a].label, "1 publish gate");
        assert_eq!(m_class.drawers[&ds_a].steps, vec!["validate_a".to_string()]);
        assert_eq!(m_class.drawers[&ds_b].label, "1 publish gate");
        assert_eq!(m_class.drawers[&ds_b].steps, vec!["validate_b".to_string()]);
        assert!(!m_class.step_to_drawer_anchor.contains_key("validate_mid"));

        let contract_json = r#"{
          "contract_version": "b5/1",
          "run": { "run_id": "r1", "protocol": { "name": "multi" }, "outcome": "success" },
          "assets": [
            { "id": "table:tbl_a", "kind": "table", "name": "tbl_a",
              "produced_by": "build_a", "consumed_by": ["export_a"] },
            { "id": "file:build/a.parquet", "kind": "file", "name": "a.parquet",
              "produced_by": "export_a", "consumed_by": ["validate_a"] },
            { "id": "table:tbl_mid", "kind": "table", "name": "tbl_mid",
              "produced_by": "build_mid", "consumed_by": ["export_mid"] },
            { "id": "file:build/mid.parquet", "kind": "file", "name": "mid.parquet",
              "produced_by": "export_mid", "consumed_by": ["validate_mid", "build_b"] },
            { "id": "table:tbl_b", "kind": "table", "name": "tbl_b",
              "produced_by": "build_b", "consumed_by": ["export_b"] },
            { "id": "file:build/b.parquet", "kind": "file", "name": "b.parquet",
              "produced_by": "export_b", "consumed_by": ["validate_b"] }
          ],
          "steps": [
            { "name": "build_a", "kind": "sql", "status": { "state": "success" } },
            { "name": "export_a", "kind": "op",
              "op_ref": { "name": "parquet_export", "version_resolved": "1" },
              "status": { "state": "success" } },
            { "name": "validate_a", "kind": "op",
              "op_ref": { "name": "finetype_validate", "version_resolved": "1" },
              "status": { "state": "success" } },
            { "name": "build_mid", "kind": "sql", "status": { "state": "success" } },
            { "name": "export_mid", "kind": "op",
              "op_ref": { "name": "parquet_export", "version_resolved": "1" },
              "status": { "state": "success" } },
            { "name": "validate_mid", "kind": "op",
              "op_ref": { "name": "finetype_validate", "version_resolved": "1" },
              "status": { "state": "success" } },
            { "name": "build_b", "kind": "sql", "status": { "state": "success" } },
            { "name": "export_b", "kind": "op",
              "op_ref": { "name": "parquet_export", "version_resolved": "1" },
              "status": { "state": "success" } },
            { "name": "validate_b", "kind": "op",
              "op_ref": { "name": "finetype_validate", "version_resolved": "1" },
              "status": { "state": "success" } }
          ]
        }"#;
        let view = build_contract_view(&parse_contract(contract_json.as_bytes()).expect("parse"));
        assert_eq!(
            view.graph.seams["validate_a"].gate_target.as_ref(),
            Some(&ds_a)
        );
        assert_eq!(
            view.graph.seams["validate_b"].gate_target.as_ref(),
            Some(&ds_b)
        );
        assert_eq!(
            view.graph.seams["validate_mid"].gate_target.as_ref(),
            Some(&mid_file)
        );
        let c_class = classify_graph(&view.graph, &empty_input(&sql_sources, &source_steps));
        assert_eq!(c_class.drawers.len(), 2);
        assert_eq!(c_class.drawers[&ds_a].steps, vec!["validate_a".to_string()]);
        assert_eq!(c_class.drawers[&ds_b].steps, vec!["validate_b".to_string()]);
        assert!(!c_class.step_to_drawer_anchor.contains_key("validate_mid"));
    }

    /// arc lists a gate's schema file as consumed beside its Parquet file, and
    /// `checks/` sorts before `out/`. The gate still guards the Parquet file,
    /// whether the record carries the step's `with:` values or not, and whether
    /// or not a step made the schema.
    #[test]
    fn a_gate_whose_schema_sorts_before_its_parquet_stays_in_the_publish_drawer() {
        let dataset = "file.p.out/x.parquet".to_string();
        let schema = "file.p.checks/x.finetype.json".to_string();
        for resolved_with in [
            r#"{ "parquet": "out/x.parquet", "schema": "checks/x.finetype.json" }"#,
            "null",
        ] {
            for schema_producer in ["null", r#""describe""#] {
                let json = format!(
                    r#"{{
          "contract_version": "b5/1",
          "run": {{ "run_id": "r1", "protocol": {{ "name": "p" }}, "outcome": "success" }},
          "assets": [
            {{ "id": "file:checks/x.finetype.json", "kind": "file",
              "name": "checks/x.finetype.json",
              "produced_by": {schema_producer}, "consumed_by": ["validate_x"] }},
            {{ "id": "file:out/x.parquet", "kind": "file", "name": "out/x.parquet",
              "produced_by": "export_x", "consumed_by": ["validate_x"] }},
            {{ "id": "table:tbl_x", "kind": "table", "name": "tbl_x",
              "produced_by": "build_x", "consumed_by": ["export_x", "describe"] }}
          ],
          "steps": [
            {{ "name": "build_x", "kind": "sql", "status": {{ "state": "success" }} }},
            {{ "name": "describe", "kind": "command", "status": {{ "state": "success" }} }},
            {{ "name": "export_x", "kind": "op", "op_ref": {{ "name": "parquet_export" }},
              "status": {{ "state": "success" }} }},
            {{ "name": "validate_x", "kind": "op", "op_ref": {{ "name": "finetype_validate" }},
              "resolved_with": {resolved_with}, "status": {{ "state": "success" }} }}
          ]
        }}"#
                );
                let case = format!("resolved_with {resolved_with}, schema by {schema_producer}");
                let view = build_contract_view(&parse_contract(json.as_bytes()).expect("parse"));
                assert_eq!(view.graph.nodes[&dataset].kind, AssetKind::Dataset);
                assert_eq!(
                    view.graph.seams["validate_x"].gate_target.as_ref(),
                    Some(&dataset),
                    "{case}"
                );
                assert_eq!(
                    view.graph.edges.iter().any(|e| e.to == schema),
                    schema_producer != "null",
                    "{case}"
                );
                for edge in &view.graph.edges {
                    assert_eq!(edge.shield, edge.to == dataset, "{case}: {edge:?}");
                }

                let sql_sources = BTreeMap::new();
                let source_steps = BTreeSet::new();
                let class = classify_graph(&view.graph, &empty_input(&sql_sources, &source_steps));
                let drawer = class.drawers.get(&dataset).expect("publish drawer");
                assert!(drawer.steps.contains(&"validate_x".to_string()), "{case}");
                assert_eq!(drawer.label, "1 publish gate", "{case}");
            }
        }
    }

    /// The step's own `parquet:` value names the guarded file even when neither
    /// file's extension says which one is the data.
    #[test]
    fn a_gate_guards_the_file_its_with_names() {
        let json = r#"{
          "contract_version": "b5/1",
          "run": { "run_id": "r1", "protocol": { "name": "p" }, "outcome": "success" },
          "assets": [
            { "id": "file:a.schema", "kind": "file", "name": "a.schema",
              "produced_by": "describe", "consumed_by": ["validate"] },
            { "id": "file:b.data", "kind": "file", "name": "b.data",
              "produced_by": "export", "consumed_by": ["validate"] }
          ],
          "steps": [
            { "name": "describe", "kind": "command", "status": { "state": "success" } },
            { "name": "export", "kind": "op", "op_ref": { "name": "parquet_export" },
              "status": { "state": "success" } },
            { "name": "validate", "kind": "op", "op_ref": { "name": "finetype_validate" },
              "resolved_with": { "parquet": "b.data", "schema": "a.schema" },
              "status": { "state": "success" } }
          ]
        }"#;
        let view = build_contract_view(&parse_contract(json.as_bytes()).expect("parse"));
        assert_eq!(
            view.graph.seams["validate"].gate_target.as_deref(),
            Some("file.p.b.data")
        );
    }

    #[test]
    fn source_steps_full_and_load_only_fold_untagged_legacy_chains() {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "file.p.data/countries.csv".to_string(),
            simple_node(
                "file.p.data/countries.csv",
                AssetKind::File,
                "data/countries.csv",
                None,
            ),
        );
        nodes.insert(
            "asset.p.raw_countries".to_string(),
            simple_node(
                "asset.p.raw_countries",
                AssetKind::Table,
                "raw_countries",
                Some("load_countries"),
            ),
        );
        nodes.insert(
            "asset.p.countries".to_string(),
            simple_node(
                "asset.p.countries",
                AssetKind::Table,
                "countries",
                Some("silver_countries"),
            ),
        );
        nodes.insert(
            "asset.p.countries__failed".to_string(),
            simple_node(
                "asset.p.countries__failed",
                AssetKind::Table,
                "countries__failed",
                Some("failed_countries"),
            ),
        );
        let mut seams = BTreeMap::new();
        seams.insert(
            "load_countries".to_string(),
            simple_seam(
                "load_countries",
                0,
                SeamKind::Sql {
                    model: "models/01_load_countries.sql".to_string(),
                },
            ),
        );
        seams.insert(
            "silver_countries".to_string(),
            simple_seam(
                "silver_countries",
                1,
                SeamKind::Sql {
                    model: "models/02_silver_countries.sql".to_string(),
                },
            ),
        );
        seams.insert(
            "failed_countries".to_string(),
            simple_seam(
                "failed_countries",
                2,
                SeamKind::Sql {
                    model: "models/03_failed_countries.sql".to_string(),
                },
            ),
        );
        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: vec![
                Edge {
                    from: "file.p.data/countries.csv".to_string(),
                    to: "asset.p.raw_countries".to_string(),
                    via: Some("load_countries".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_countries".to_string(),
                    to: "asset.p.countries".to_string(),
                    via: Some("silver_countries".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_countries".to_string(),
                    to: "asset.p.countries__failed".to_string(),
                    via: Some("failed_countries".to_string()),
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };
        let sql_sources = BTreeMap::new();
        let anchor = "asset.p.countries".to_string();

        // Load-only source_steps (like load_step_names) still pairs silver_* and failed_*.
        let load_only: BTreeSet<StepId> = ["load_countries".to_string()].into_iter().collect();
        let load_only_class = classify_graph(&graph, &empty_input(&sql_sources, &load_only));
        assert_eq!(load_only_class.drawers[&anchor].label, "3 ingest steps");
        assert_eq!(
            load_only_class.drawers[&anchor].steps,
            vec![
                "load_countries".to_string(),
                "silver_countries".to_string(),
                "failed_countries".to_string(),
            ]
        );

        // Full source_steps set (like folder_made_with_steps) folds all three cleanly.
        let full_set: BTreeSet<StepId> = [
            "load_countries".to_string(),
            "silver_countries".to_string(),
            "failed_countries".to_string(),
        ]
        .into_iter()
        .collect();
        let full_class = classify_graph(&graph, &empty_input(&sql_sources, &full_set));
        assert_eq!(full_class.drawers[&anchor].label, "3 ingest steps");
        assert_eq!(
            full_class.drawers[&anchor].steps,
            vec![
                "load_countries".to_string(),
                "silver_countries".to_string(),
                "failed_countries".to_string(),
            ]
        );
    }

    #[test]
    fn shared_produced_intermediates_stay_visible() {
        // Ingest chain where raw_countries is also read by an outside step.
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "asset.p.raw_countries".to_string(),
            simple_node(
                "asset.p.raw_countries",
                AssetKind::Table,
                "raw_countries",
                Some("load_countries"),
            ),
        );
        nodes.insert(
            "asset.p.countries".to_string(),
            simple_node(
                "asset.p.countries",
                AssetKind::Table,
                "countries",
                Some("silver_countries"),
            ),
        );
        nodes.insert(
            "asset.p.countries__failed".to_string(),
            simple_node(
                "asset.p.countries__failed",
                AssetKind::Table,
                "countries__failed",
                Some("failed_countries"),
            ),
        );
        nodes.insert(
            "asset.p.raw_audit".to_string(),
            simple_node(
                "asset.p.raw_audit",
                AssetKind::Table,
                "raw_audit",
                Some("audit_raw"),
            ),
        );
        let mut seams = BTreeMap::new();
        for (idx, name) in [
            "load_countries",
            "silver_countries",
            "failed_countries",
            "audit_raw",
        ]
        .into_iter()
        .enumerate()
        {
            seams.insert(
                name.to_string(),
                simple_seam(
                    name,
                    idx,
                    SeamKind::Sql {
                        model: format!("models/{name}.sql"),
                    },
                ),
            );
        }
        let ingest_graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: vec![
                Edge {
                    from: "asset.p.raw_countries".to_string(),
                    to: "asset.p.countries".to_string(),
                    via: Some("silver_countries".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_countries".to_string(),
                    to: "asset.p.countries__failed".to_string(),
                    via: Some("failed_countries".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_countries".to_string(),
                    to: "asset.p.raw_audit".to_string(),
                    via: Some("audit_raw".to_string()),
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };
        let empty_sql = BTreeMap::new();
        let empty_steps = BTreeSet::new();
        let ingest_class = classify_graph(&ingest_graph, &empty_input(&empty_sql, &empty_steps));
        let ingest_drawer = &ingest_class.drawers["asset.p.countries"];
        assert!(
            !ingest_drawer
                .hidden_nodes
                .contains(&"asset.p.raw_countries".to_string()),
            "raw_countries read outside the drawer must stay visible"
        );
        assert!(ingest_drawer
            .hidden_nodes
            .contains(&"asset.p.countries__failed".to_string()));

        // Pre-join clean step where orders_clean_keys is also read by an outside step.
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "asset.p.orders".to_string(),
            simple_node("asset.p.orders", AssetKind::Table, "orders", None),
        );
        nodes.insert(
            "asset.p.orders_clean_keys".to_string(),
            simple_node(
                "asset.p.orders_clean_keys",
                AssetKind::Table,
                "orders_clean_keys",
                Some("clean_orders_key"),
            ),
        );
        nodes.insert(
            "asset.p.orders_joined".to_string(),
            simple_node(
                "asset.p.orders_joined",
                AssetKind::Table,
                "orders_joined",
                Some("join_orders"),
            ),
        );
        nodes.insert(
            "asset.p.key_audit".to_string(),
            simple_node(
                "asset.p.key_audit",
                AssetKind::Table,
                "key_audit",
                Some("audit_keys"),
            ),
        );
        let mut seams = BTreeMap::new();
        for (idx, name) in ["clean_orders_key", "join_orders", "audit_keys"]
            .into_iter()
            .enumerate()
        {
            seams.insert(
                name.to_string(),
                simple_seam(
                    name,
                    idx,
                    SeamKind::Sql {
                        model: format!("models/{name}.sql"),
                    },
                ),
            );
        }
        let mut sql_sources = BTreeMap::new();
        sql_sources.insert(
            "clean_orders_key".to_string(),
            "-- brightfield-clean-keys: {\"source_table\":\"orders\",\"side\":\"left\",\"key_columns\":[\"id\"]}\nCREATE TABLE orders_clean_keys AS SELECT * FROM orders;".to_string(),
        );
        sql_sources.insert(
            "join_orders".to_string(),
            "-- brightfield-join: {\"left_table\":\"orders\",\"right_table\":\"customers\",\"kind\":\"left\"}\nCREATE TABLE orders_joined AS SELECT * FROM orders_clean_keys;".to_string(),
        );
        let pre_join_graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: vec![
                Edge {
                    from: "asset.p.orders".to_string(),
                    to: "asset.p.orders_clean_keys".to_string(),
                    via: Some("clean_orders_key".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.orders_clean_keys".to_string(),
                    to: "asset.p.orders_joined".to_string(),
                    via: Some("join_orders".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.orders_clean_keys".to_string(),
                    to: "asset.p.key_audit".to_string(),
                    via: Some("audit_keys".to_string()),
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };
        let pre_join_class =
            classify_graph(&pre_join_graph, &empty_input(&sql_sources, &empty_steps));
        let pre_join_drawer = &pre_join_class.drawers["asset.p.orders_joined"];
        assert_eq!(pre_join_drawer.steps, vec!["clean_orders_key".to_string()]);
        assert!(
            !pre_join_drawer
                .hidden_nodes
                .contains(&"asset.p.orders_clean_keys".to_string()),
            "orders_clean_keys read outside the drawer must stay visible"
        );
    }

    #[test]
    fn authored_join_sql_gets_join_badge_with_or_without_sql_sources() {
        let mut seams = BTreeMap::new();
        let mut tier = simple_seam(
            "tier",
            0,
            SeamKind::Sql {
                model: "models/tier.sql".to_string(),
            },
        );
        tier.stage = Some("join".to_string());
        tier.stage_authored = true;
        seams.insert("tier".to_string(), tier);
        seams.insert(
            "clean_keys".to_string(),
            simple_seam(
                "clean_keys",
                1,
                SeamKind::Sql {
                    model: "models/clean.sql".to_string(),
                },
            ),
        );
        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes: BTreeMap::new(),
            seams,
            edges: Vec::new(),
            first_producers: BTreeMap::new(),
        };
        let empty_steps = BTreeSet::new();

        // Without SQL loaded, authored stage: join still derives KindBadge::Join.
        let without_sql = classify_graph(&graph, &empty_input(&BTreeMap::new(), &empty_steps));
        assert!(without_sql.step_kinds["tier"].contains(&KindBadge::Join));
        assert!(without_sql.step_kinds["tier"].contains(&KindBadge::Sql));

        // With SQL loaded (no -- brightfield-join: header), tier still gets KindBadge::Join,
        // while -- brightfield-clean-keys: stays KindBadge::Sql only.
        let mut sql_sources = BTreeMap::new();
        sql_sources.insert(
            "tier".to_string(),
            "CREATE OR REPLACE TABLE crosswalk_edges AS SELECT 1;".to_string(),
        );
        sql_sources.insert(
            "clean_keys".to_string(),
            "-- brightfield-clean-keys: {\"source_table\":\"a\",\"side\":\"left\",\"key_columns\":[\"k\"]}\nCREATE TABLE c AS SELECT 1;".to_string(),
        );
        let with_sql = classify_graph(&graph, &empty_input(&sql_sources, &empty_steps));
        assert!(with_sql.step_kinds["tier"].contains(&KindBadge::Join));
        assert!(with_sql.step_kinds["tier"].contains(&KindBadge::Sql));
        assert!(!with_sql.step_kinds["clean_keys"].contains(&KindBadge::Join));
        assert!(with_sql.step_kinds["clean_keys"].contains(&KindBadge::Sql));

        // edgar_gleif's authored `stage: join` tier step gets KindBadge::Join with SQL loaded.
        let (edgar_graph, edgar_sql) = load_start_graph("examples/protocol/edgar_gleif");
        let edgar_class = classify_graph(&edgar_graph, &empty_input(&edgar_sql, &empty_steps));
        assert!(edgar_class.step_kinds["tier"].contains(&KindBadge::Join));
    }

    #[test]
    fn stepless_chart_edge_from_ingest_intermediate_keeps_node_visible() {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "asset.p.raw_countries".to_string(),
            simple_node(
                "asset.p.raw_countries",
                AssetKind::Table,
                "raw_countries",
                Some("load_countries"),
            ),
        );
        nodes.insert(
            "asset.p.countries".to_string(),
            simple_node(
                "asset.p.countries",
                AssetKind::Table,
                "countries",
                Some("silver_countries"),
            ),
        );
        nodes.insert(
            "asset.p.countries__failed".to_string(),
            simple_node(
                "asset.p.countries__failed",
                AssetKind::Table,
                "countries__failed",
                Some("failed_countries"),
            ),
        );
        nodes.insert(
            "chart.p.raw_distribution".to_string(),
            simple_node(
                "chart.p.raw_distribution",
                AssetKind::Chart,
                "raw_distribution",
                None,
            ),
        );
        let mut seams = BTreeMap::new();
        for (idx, name) in ["load_countries", "silver_countries", "failed_countries"]
            .into_iter()
            .enumerate()
        {
            seams.insert(
                name.to_string(),
                simple_seam(
                    name,
                    idx,
                    SeamKind::Sql {
                        model: format!("models/{name}.sql"),
                    },
                ),
            );
        }
        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: vec![
                Edge {
                    from: "asset.p.raw_countries".to_string(),
                    to: "asset.p.countries".to_string(),
                    via: Some("silver_countries".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_countries".to_string(),
                    to: "asset.p.countries__failed".to_string(),
                    via: Some("failed_countries".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_countries".to_string(),
                    to: "chart.p.raw_distribution".to_string(),
                    via: None,
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };
        let empty_sql = BTreeMap::new();
        let empty_steps = BTreeSet::new();
        let classified = classify_graph(&graph, &empty_input(&empty_sql, &empty_steps));
        let drawer = &classified.drawers["asset.p.countries"];
        assert!(
            !drawer
                .hidden_nodes
                .contains(&"asset.p.raw_countries".to_string()),
            "raw_countries feeding a stepless Chart edge must not hide inside the ingest drawer"
        );
        assert!(
            drawer
                .hidden_nodes
                .contains(&"asset.p.countries__failed".to_string()),
            "unshared quarantine table still hides inside the ingest drawer"
        );
    }

    #[test]
    fn authored_stage_on_terminal_parquet_export_preserved_on_dataset_and_band() {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "asset.p.items".to_string(),
            simple_node(
                "asset.p.items",
                AssetKind::Table,
                "items",
                Some("build_items"),
            ),
        );
        nodes.insert(
            "file.p.build/audit.parquet".to_string(),
            simple_node(
                "file.p.build/audit.parquet",
                AssetKind::Dataset,
                "build/audit.parquet",
                Some("export_audit"),
            ),
        );
        let mut seams = BTreeMap::new();
        seams.insert(
            "build_items".to_string(),
            simple_seam(
                "build_items",
                0,
                SeamKind::Sql {
                    model: "models/items.sql".to_string(),
                },
            ),
        );
        let mut export = simple_seam(
            "export_audit",
            1,
            SeamKind::Op {
                name: "parquet_export".to_string(),
                version: "1".to_string(),
            },
        );
        export.stage = Some("audit".to_string());
        export.stage_authored = true;
        seams.insert("export_audit".to_string(), export);
        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: vec![Edge {
                from: "asset.p.items".to_string(),
                to: "file.p.build/audit.parquet".to_string(),
                via: Some("export_audit".to_string()),
                shield: false,
            }],
            first_producers: BTreeMap::new(),
        };
        let empty_sql = BTreeMap::new();
        let empty_steps = BTreeSet::new();
        let input = empty_input(&empty_sql, &empty_steps);
        let classified = classify_graph(&graph, &input);
        assert_eq!(
            classified.step_stages.get("export_audit"),
            Some(&ResolvedStage::Custom("audit".to_string()))
        );
        assert_eq!(
            classified.node_stages.get("file.p.build/audit.parquet"),
            Some(&ResolvedStage::Custom("audit".to_string()))
        );

        let state = crate::collapse::FoldState::default_for(&graph, &input);
        let folded = crate::collapse::fold_graph(&graph, &input, &state);
        let audit_band = folded
            .bands
            .iter()
            .find(|b| {
                b.node_ids
                    .contains(&"file.p.build/audit.parquet".to_string())
            })
            .expect("Dataset node must belong to a StageBand");
        assert_eq!(audit_band.stage, ResolvedStage::Custom("audit".to_string()));
    }

    #[test]
    fn source_file_stays_visible_when_raw_intermediate_has_outside_reader() {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "file.p.orders.csv".to_string(),
            AssetNode {
                id: "file.p.orders.csv".to_string(),
                kind: AssetKind::File,
                label: "orders.csv".to_string(),
                step: None,
                family_count: None,
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );
        nodes.insert(
            "asset.p.raw_orders".to_string(),
            AssetNode {
                id: "asset.p.raw_orders".to_string(),
                kind: AssetKind::Table,
                label: "raw_orders".to_string(),
                step: Some("load_orders".to_string()),
                family_count: None,
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );
        nodes.insert(
            "asset.p.orders".to_string(),
            AssetNode {
                id: "asset.p.orders".to_string(),
                kind: AssetKind::Table,
                label: "orders".to_string(),
                step: Some("silver_orders".to_string()),
                family_count: None,
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );
        nodes.insert(
            "asset.p.audit_raw".to_string(),
            AssetNode {
                id: "asset.p.audit_raw".to_string(),
                kind: AssetKind::Table,
                label: "audit_raw".to_string(),
                step: Some("audit_raw_orders".to_string()),
                family_count: None,
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );

        let mut seams = BTreeMap::new();
        let mut load = simple_seam(
            "load_orders",
            0,
            SeamKind::Sql {
                model: "models/01_load_orders.sql".to_string(),
            },
        );
        load.stage = Some("acquire".to_string());
        load.group = Some("ingest/orders".to_string());
        load.tags = vec!["plumbing".to_string()];
        seams.insert("load_orders".to_string(), load);

        let mut silver = simple_seam(
            "silver_orders",
            1,
            SeamKind::Sql {
                model: "models/02_silver_orders.sql".to_string(),
            },
        );
        silver.stage = Some("acquire".to_string());
        silver.group = Some("ingest/orders".to_string());
        silver.tags = vec!["plumbing".to_string()];
        seams.insert("silver_orders".to_string(), silver);

        let mut audit = simple_seam(
            "audit_raw_orders",
            2,
            SeamKind::Sql {
                model: "models/03_audit.sql".to_string(),
            },
        );
        audit.stage = Some("shape".to_string());
        seams.insert("audit_raw_orders".to_string(), audit);

        let graph = AssetGraph {
            protocol: "p".to_string(),
            nodes,
            seams,
            edges: vec![
                Edge {
                    from: "file.p.orders.csv".to_string(),
                    to: "asset.p.raw_orders".to_string(),
                    via: Some("load_orders".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_orders".to_string(),
                    to: "asset.p.orders".to_string(),
                    via: Some("silver_orders".to_string()),
                    shield: false,
                },
                Edge {
                    from: "asset.p.raw_orders".to_string(),
                    to: "asset.p.audit_raw".to_string(),
                    via: Some("audit_raw_orders".to_string()),
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };

        let empty_sql = BTreeMap::new();
        let empty_steps = BTreeSet::new();
        let input = empty_input(&empty_sql, &empty_steps);
        let state = crate::collapse::FoldState::default_for(&graph, &input);
        let folded = crate::collapse::fold_graph(&graph, &input, &state);

        assert!(
            folded.graph.nodes.contains_key("file.p.orders.csv"),
            "source file feeding a still-visible raw_orders must remain visible"
        );
        assert!(
            folded.graph.nodes.contains_key("asset.p.raw_orders"),
            "raw_orders read outside the drawer must remain visible"
        );
        assert!(
            !folded
                .graph
                .edges
                .iter()
                .any(|e| e.from == "asset.p.orders" && e.to == "asset.p.raw_orders"),
            "closed drawer must not create a back-edge orders -> raw_orders: {:?}",
            folded.graph.edges
        );

        // Verify folded graph is strictly acyclic via Kahn's algorithm.
        let mut indeg: BTreeMap<&AssetId, usize> =
            folded.graph.nodes.keys().map(|id| (id, 0)).collect();
        let mut adj: BTreeMap<&AssetId, Vec<&AssetId>> = BTreeMap::new();
        for edge in &folded.graph.edges {
            if edge.from != edge.to
                && folded.graph.nodes.contains_key(&edge.from)
                && folded.graph.nodes.contains_key(&edge.to)
            {
                adj.entry(&edge.from).or_default().push(&edge.to);
                *indeg.entry(&edge.to).or_insert(0) += 1;
            }
        }
        let mut ready: Vec<&AssetId> = indeg
            .iter()
            .filter_map(|(&id, &d)| (d == 0).then_some(id))
            .collect();
        let mut visited = 0usize;
        while let Some(u) = ready.pop() {
            visited += 1;
            for &v in adj.get(u).into_iter().flatten() {
                let d = indeg.get_mut(v).expect("node");
                *d -= 1;
                if *d == 0 {
                    ready.push(v);
                }
            }
        }
        assert_eq!(
            visited,
            folded.graph.nodes.len(),
            "folded graph must stay strictly acyclic when raw_orders has an outside reader"
        );
    }
}
