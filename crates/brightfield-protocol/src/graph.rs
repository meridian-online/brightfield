//! The typed asset graph: data states are nodes, steps shrink to
//! seams.
//!
//! Derivation rules for [`build_graph`] (in-memory manifest + SQL sources) and
//! [`build_graph_from_reading`] (`arc::spec::read_protocol`):
//! - `op:` steps take their reads, writes, and remote web sources from arc's
//!   operator role descriptions ([`arc::spec::operator_roles`]) in
//!   [`build_graph`], and from arc's [`arc::spec::ProtocolReading`] (with
//!   `StepReading::sources` for remote web origins) in
//!   [`build_graph_from_reading`].
//! - `depends_on` entries => edges from the FILE/TABLE node they name
//!   (path-looking => FILE, bare ident => TABLE).
//! - A consumed path resolves to the DEEPEST produced file/directory covering
//!   it (`build/ncen/2026q2/registrant.tsv` resolves to the extract step's
//!   `build/ncen/2026q2` dest; the glob `build/ncen/*/REGISTRANT.tsv`
//!   resolves to every covering dest).
//! - `sql:` steps contribute per-statement produced/consumed sets; the last
//!   producing statement of a relation that is consumed later in the same
//!   file and never referenced by any other step is INTERNAL, otherwise
//!   TABLE (statement-level only — CTE parsing is a later card).
//! - A `parquet_export` dest re-kinds to **Dataset** (the sink) when no other
//!   step reads it via `depends_on`/SQL/`with.input` AND it does not feed —
//!   through any edge, including annotator-style `with:` op consumption —
//!   another export dest. That second clause is what keeps a mid-pipeline
//!   export consumed by a later op via a named `with:` key (splink's `edgar:`)
//!   from being mistaken for the terminal, while a describe/validate read of
//!   the terminal (a leaf sidecar) leaves it the sink.
//! - `finetype_validate` steps produce NO node: `gate: true` on the seam and
//!   `shield: true` on the edge into the asset named by `with.parquet`
//!   — a shield on the lineage, not a box in it.
//!
//! Node ids: `asset.<protocol>.<relation>` / `file.<protocol>.<path>` /
//! `source.<protocol>.<url>` / `stmt.<protocol>.<step>#<n>` (INTERNAL
//! statement intermediates and opaque chips) / `stmt.<protocol>.<step>#<n>!partial`
//! (the chip drawn BESIDE a statement recovered from its `WITH`-stripped form,
//! whose lineage is real but incomplete). Everything is
//! `BTreeMap`/`BTreeSet`/`Vec` — deterministic end-to-end.
//!
//! The dashboard Brightfield generates for a relation is
//! `dashboard.<protocol>.<relation>`, added by [`add_generated_dashboard`]
//! rather than by the manifest.
//!
//! **A degraded graph says so, and says which kind.** A step-level degrade's
//! chip is labelled `<class>: <model>` — the class first, because the renderer
//! fits a label to the chip's width and elides the tail. [`Degradation`] is
//! the class set and [`degrades`] enumerates them off a built graph. That
//! enumeration is what a run with nobody watching reads instead of diffing
//! pictures: `brightfield-shell`'s `degrade_report` turns it into stderr lines
//! and the boot summary's degrade count, on the path
//! `crates/brightfield-shell/src/bin/brightfield-shot.rs` takes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::manifest::{Manifest, Step, StepExt};
use crate::sql_assets::{extract_statement_assets, ScopedReads, StatementAssets};
use crate::stage::{KindBadge, PlumbingDrawer, ResolvedStage};

/// What a node IS — the visual class the renderer draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AssetKind {
    /// External origin (a fetched URL) — outside the build.
    Source,
    /// A file on disk produced or read by a step.
    File,
    /// A durable DuckDB relation other steps read.
    Table,
    /// A statement intermediate consumed only inside its own model file.
    Internal,
    /// The terminal exported artefact — the Protocol's sink.
    Dataset,
    /// A collapsed parameterised step family (one tile for xN instances).
    Family,
    /// A collapsed analytical stage band (one tile summarising a stage's steps and groups).
    StageTile,
    /// A collapsed authored group inside an open analytical stage band.
    GroupTile,
    /// A degraded statement (or unreadable model) — an issue-badged chip.
    Opaque,
    /// A composed page drawn from a relation, carrying a mosaic spec of its
    /// own — a node, not a way of looking at the relation it reads, because
    /// the spec is a thing the Protocol has in its own right.
    Dashboard,
    /// One plot with a mosaic spec of its own, read from the table or tables
    /// its marks draw — a node because the spec is a thing the Protocol has
    /// in its own right, and a dashboard can be made of it.
    Chart,
    /// A bound Markdown report rendered from the Protocol's tables, charts,
    /// measures, and checks — a node because the report carries lineage of its own.
    Report,
}

impl AssetKind {
    /// Whether this node's content is rows — the nodes a grid can list.
    ///
    /// A durable relation, a statement intermediate and the exported sink are
    /// each a table by another name. A file is not, whatever it holds: a step
    /// that writes one names a path, not a relation, and nothing in the graph
    /// says the bytes at that path are rows.
    #[must_use]
    pub const fn is_tabular(self) -> bool {
        matches!(self, Self::Table | Self::Internal | Self::Dataset)
    }
}

/// Why a node carries a degrade — either standing in for something the
/// derivation could not produce, or badged in place where the lineage it
/// recovered is real but incomplete.
///
/// The distinction the first three draw is the point of the type. *Absent* and
/// *unreadable* are one shape to this code — a `sql:` step with no source — and
/// two different problems for whoever is looking at the chart. One is a
/// protocol that was authored naming a model that is not there; the other is a
/// read the filesystem refused — a permission, an ACL or a sandbox grant. A
/// chip that cannot tell them apart sends someone to fix the wrong thing.
///
/// The split between those two is drawn on evidence of a *refusal*, never on
/// evidence of absence — `ModelUnreadable` wherever the filesystem said access
/// was refused, `ModelAbsent` for the rest of a lookup that found no file, and
/// `ModelUnavailable` for a read that failed some other way entirely.
/// `classify_read_failure` — private, in this module — is that rule, and
/// states there why it leans the way it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Degradation {
    /// A `sql:` step's model file was not found, and nothing about the failure
    /// says access was refused — which includes a `models/` directory that
    /// does not exist at all. The protocol's author's to fix.
    ModelAbsent,
    /// A `sql:` step's model file did not open and the filesystem said access
    /// was refused — a permission, an ACL, a parent directory with no search
    /// bit, or a sandbox grant that does not reach it. The reader's to fix.
    ///
    /// Claims nothing about the file existing, deliberately. A directory at
    /// mode `000` refuses the read whether or not anything is inside it, and
    /// the process that was refused is in no position to say which.
    ModelUnreadable,
    /// A `sql:` step's model source did not arrive and no filesystem verdict
    /// says why: a caller-built source map that omits it, or an I/O failure of
    /// neither class above.
    ModelUnavailable,
    /// A degrade of another kind — a statement that did not parse, a step that
    /// declares no output asset, a lineage recovered only in part.
    Other,
}

impl Degradation {
    /// The word a model-read class writes at the HEAD of a chip label and of
    /// the degrade text. [`Self::Other`]'s `"degraded"` reaches a label only
    /// through `tagged`, which yields `Other` for text opening `"degraded: "`;
    /// `load_model_sources` writes `absent:` / `unreadable:` / `unavailable:`,
    /// so an `Other` degrade arrives untagged and keeps its own message.
    ///
    /// At the head, not the tail, for a measured reason: the layout sizes a
    /// card from its label's char count and caps that count (`node_width` in
    /// `crates/brightfield-protocol/src/layout.rs`), and the render then fits
    /// the label to the width it was given, truncating with an ellipsis
    /// (`fit_label` in `crates/brightfield-render/src/asset_scene.rs`). So a
    /// marker after a model path longer than the cap is elided before it
    /// reaches a pixel.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::ModelAbsent => "absent",
            Self::ModelUnreadable => "unreadable",
            Self::ModelUnavailable => "unavailable",
            Self::Other => "degraded",
        }
    }

    /// What the class means for the reader, appended to the degrade text the
    /// inspector shows. The arms below are the whole of it; [`Self::Other`]
    /// returns the empty string, and its degrade text stands alone.
    #[must_use]
    pub const fn guidance(self) -> &'static str {
        match self {
            Self::ModelAbsent => {
                " — the protocol names a model file that is not there, so this step is drawn as \
                 one chip in place of the statements inside it."
            }
            Self::ModelUnreadable => {
                " — the read was refused. Access, not authorship: a permission, an ACL, a parent \
                 directory with no search bit, or a sandbox grant that does not reach it. The \
                 statements are drawn in place of this chip once the read succeeds."
            }
            Self::ModelUnavailable => {
                " — no source arrived for this model and no filesystem verdict says why, so this \
                 step is drawn as one chip in place of the statements inside it."
            }
            Self::Other => "",
        }
    }
}

/// Read back the class a tagged degrade text opens with, plus the rest of it.
/// `None` when the text carries no class tag, which is how a degrade raised
/// somewhere other than the model read reaches [`Degradation::Other`].
///
/// The class travels as a leading token because the source map's error type is
/// a plain `String` shared with callers that build the map themselves (a start
/// whose models are compiled in, a test with sources in memory), and widening
/// that type would reach across crates for a distinction only this file draws.
fn tagged(text: &str) -> Option<(Degradation, &str)> {
    let (head, rest) = text.split_once(": ")?;
    let class = match head {
        "absent" => Degradation::ModelAbsent,
        "unreadable" => Degradation::ModelUnreadable,
        "unavailable" => Degradation::ModelUnavailable,
        "degraded" => Degradation::Other,
        _ => return None,
    };
    Some((class, rest))
}

/// One node carrying a degrade — a stand-in chip, or a real node badged in
/// place because its lineage is incomplete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Degrade {
    /// The id of the issue-badged node.
    pub node: AssetId,
    /// The step it belongs to, where the derivation knows one.
    pub step: Option<StepId>,
    /// What class of problem produced it.
    pub class: Degradation,
    /// The full reason, exactly as the inspector shows it.
    pub detail: String,
}

/// Every degrade in `graph`, in node-id order.
///
/// **The channel for a run with nobody watching.** An empty return says the
/// graph is everything the protocol asked for; a non-empty one names each node
/// carrying a degrade — a chip standing in for what could not be derived, or a
/// real node badged in place whose recovered lineage is incomplete. What each
/// class means is [`Degradation`]'s own documentation. A degraded render is a
/// picture that looks finished, so the thing that distinguishes it from a
/// complete one must not itself be the picture.
///
/// That claim is only worth the call site behind it: `brightfield-shell`'s
/// `degrade_report` is the caller, reached on every `--spec` boot of a protocol
/// manifest, and `protocol_degrade_channel` in `brightfield-shell` holds the
/// shipped binary to it.
#[must_use]
pub fn degrades(graph: &AssetGraph) -> Vec<Degrade> {
    graph
        .nodes
        .values()
        .filter_map(|node| {
            let issue = node.issue.as_ref()?;
            Some(Degrade {
                node: node.id.clone(),
                step: node.step.clone(),
                class: tagged(issue).map_or(Degradation::Other, |(class, _)| class),
                detail: issue.clone(),
            })
        })
        .collect()
}

/// Stable node identity (dotted, namespaced by protocol name).
pub type AssetId = String;
/// Step identity — the manifest step name.
pub type StepId = String;

/// One asset node.
#[derive(Debug, Clone, PartialEq)]
pub struct AssetNode {
    /// Stable dotted id (see module docs).
    pub id: AssetId,
    /// Visual class.
    pub kind: AssetKind,
    /// Display label (host / path / relation name).
    pub label: String,
    /// The step that produces this asset (`None` for external inputs).
    pub step: Option<StepId>,
    /// `Some(n)` on a Family tile: the number of collapsed instances.
    pub family_count: Option<usize>,
    /// `Some(reason)` when this node carries a degrade or issue (partial SQL
    /// lineage, unmaterialised output, step mark, or opaque chip).
    pub issue: Option<String>,
    /// Resolved analytical stage, populated by folding/classification.
    pub stage: Option<ResolvedStage>,
    /// Authored group name inside the stage, when applicable.
    pub group: Option<String>,
    /// Derived kind badges for this node or rolled up across a collapsed tile.
    pub kinds: Vec<KindBadge>,
    /// Attached collapsed plumbing drawer anchored on this outcome node.
    pub plumbing_drawer: Option<PlumbingDrawer>,
    /// Constituent step ids collapsed inside a `Family`, `StageTile`, or `GroupTile`.
    pub tile_steps: Vec<StepId>,
    /// Number of authored groups inside a collapsed `StageTile`, when non-zero.
    pub tile_group_count: Option<usize>,
}

/// What a step's transform IS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeamKind {
    /// A typed catalog operator (`op: name@version`).
    Op {
        /// Operator name.
        name: String,
        /// Operator version (`"?"` when the manifest omits `@version`).
        version: String,
    },
    /// A SQL model step.
    Sql {
        /// Model path as written in the manifest.
        model: String,
    },
    /// A SQL check step returning failing rows.
    Check {
        /// Check query path as written in the manifest.
        model: String,
    },
    /// A SQL measure step computing scalar summary metrics.
    Measure {
        /// Measure query path as written in the manifest.
        model: String,
    },
    /// An opaque-by-design shell step.
    Command,
    /// A step with none of op/sql/command (renders like command).
    Opaque,
}

/// One step, shrunk to a seam between data states.
#[derive(Debug, Clone, PartialEq)]
pub struct Seam {
    /// The step name.
    pub step: StepId,
    /// Manifest position — collapse detection needs the original order.
    pub index: usize,
    /// Transform class.
    pub kind: SeamKind,
    /// `true` for `finetype_validate` — a gate renders as a shield on its
    /// guarded edge, never as a lineage node.
    pub gate: bool,
    /// What the step is for, in its author's words: the step's `description`
    /// in the manifest, or its `narrative.doc` in a run record. The inspector
    /// draws it when the step is picked. `None` for a step whose description
    /// is absent or blank, and for a family tile, which stands for several.
    pub description: Option<String>,
    /// Analytical stage for the step (canonical stages lower-cased, custom names
    /// kept as written), or the operator's default stage when unset.
    pub stage: Option<String>,
    /// `true` when `stage` was explicitly authored rather than defaulted from the operator.
    pub stage_authored: bool,
    /// Optional group name bundling related steps inside a stage.
    pub group: Option<String>,
    /// Deduplicated short tags attached to the step.
    pub tags: Vec<String>,
    /// The line of shell a `command:` step runs, as the Protocol file holds
    /// it, which the inspector draws when the step is picked. `None` for a
    /// step of another kind, and for a step read from a run record, which
    /// holds no command line.
    pub command: Option<String>,
    /// Canonical id of the asset guarded by a `finetype_validate` gate (where
    /// [`Self::gate`] is `true`), or the target table for `check:` and
    /// `measure:` steps, resolved when building the graph or contract view.
    pub gate_target: Option<AssetId>,
}

/// A lineage edge between two assets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    /// Upstream asset.
    pub from: AssetId,
    /// Downstream asset.
    pub to: AssetId,
    /// The seam (step) the data flows through.
    pub via: Option<StepId>,
    /// `true` when a validation gate guards this edge (shield badge).
    pub shield: bool,
}

/// The typed asset graph.
#[derive(Debug, Clone, PartialEq)]
pub struct AssetGraph {
    /// Protocol name (the id namespace).
    pub protocol: String,
    /// All nodes, keyed by id (BTreeMap: deterministic iteration).
    pub nodes: BTreeMap<AssetId, AssetNode>,
    /// All seams, keyed by step name.
    pub seams: BTreeMap<StepId, Seam>,
    /// All edges, in derivation order (deterministic from the manifest).
    pub edges: Vec<Edge>,
    /// Earliest step that produced each asset when a later step overwrites or
    /// rewrites the same relation (`nodes[id].step` keeps the last producer).
    pub first_producers: BTreeMap<AssetId, StepId>,
}

impl AssetGraph {
    /// Earliest step recorded as producing `id`, falling back to `nodes[id].step`.
    #[must_use]
    pub fn earliest_producer(&self, id: &AssetId) -> Option<&str> {
        self.first_producers
            .get(id)
            .map(String::as_str)
            .or_else(|| self.nodes.get(id).and_then(|n| n.step.as_deref()))
    }
}

/// Which class of failure a model read hit.
///
/// Drawn here, at the read, because this is the last place that still holds
/// both the `io::Error` and the path — and the path is what separates a
/// `NotFound` meaning the file is gone from one meaning this process cannot
/// look. The class is written into the error string as a leading tag rather
/// than re-established downstream, where the `io::Error` no longer exists.
///
/// **The rule is evidence of a refusal, not evidence of absence.**
/// `ModelUnreadable` is the verdict wherever the filesystem said access was
/// refused: the open failed with `PermissionDenied`, or the entry turns out to
/// be there after all — a `NotFound` can be a refusal wearing the wrong error,
/// when something between the process and the file hides its existence — or
/// listing the directory holding it was itself refused. `ModelAbsent` is what
/// remains of a `NotFound`. A read that failed some other way is neither: it
/// is `ModelUnavailable`, which claims no verdict on the file.
///
/// That leaves a `models/` directory which does not exist reported as *absent*
/// rather than *unreadable*, and it is the right way round for the reader:
/// there is no grant to widen on a directory that is not there, so the fix is
/// the protocol. Sending someone to check a permission instead would be the
/// same wrong-instruction failure this split exists to remove, pointed the
/// other way.
///
/// Measured through the shipped loader on macOS, and pinned by
/// `the_parent_directorys_state_decides_absent_from_unreadable` in
/// `crates/brightfield-shell/tests/protocol_degrade_channel.rs`: a missing
/// parent directory and a readable-but-empty one both report `absent`; a
/// parent at mode `000` reports `unreadable` whether or not the model file is
/// inside it.
fn classify_read_failure(path: &Path, error: &std::io::Error) -> Degradation {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => Degradation::ModelUnreadable,
        std::io::ErrorKind::NotFound => {
            // The entry is there after all: the read was refused, not missed.
            if path.symlink_metadata().is_ok() {
                return Degradation::ModelUnreadable;
            }
            // Listing the directory was refused, so nothing here establishes
            // that the file is missing — only that this process cannot look.
            // A directory that does not EXIST fails this test rather than
            // passing it: its error is `NotFound`, not `PermissionDenied`.
            let parent_refused = path.parent().is_some_and(|dir| {
                !dir.as_os_str().is_empty()
                    && std::fs::read_dir(dir)
                        .err()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
            });
            if parent_refused {
                Degradation::ModelUnreadable
            } else {
                Degradation::ModelAbsent
            }
        }
        _ => Degradation::ModelUnavailable,
    }
}

/// Read every `sql:` step's model file relative to the manifest's parent
/// directory. A missing/unreadable model is an `Err` entry — a step-level
/// degrade (opaque chip for that step's SQL), never a parse failure.
///
/// The `Err` string opens with the [`Degradation`] tag, so the class the read
/// established survives into [`build_graph`], which no longer has the path or
/// the `io::Error` to establish it from.
#[must_use]
pub fn load_model_sources(
    manifest: &Manifest,
    manifest_dir: &Path,
) -> BTreeMap<StepId, Result<String, String>> {
    manifest
        .leaves()
        .into_iter()
        .filter_map(|step| {
            let model = step
                .sql
                .as_ref()
                .or(step.check.as_ref())
                .or(step.measure.as_ref())?;
            let path = manifest_dir.join(model);
            let source = std::fs::read_to_string(&path).map_err(|e| {
                format!(
                    "{}: {}: {e}",
                    classify_read_failure(&path, &e).tag(),
                    path.display()
                )
            });
            Some((step.name.clone(), source))
        })
        .collect()
}

/// The finetype gate operator — renders as a shield, never a node. Shared with
/// the contract path so both inputs recognise the same gate vocabulary.
pub(crate) const GATE_OP: &str = "finetype_validate";
/// The export operator whose unread dest is the Dataset sink. Shared with the
/// contract path so both inputs derive the terminal sink identically.
pub(crate) const EXPORT_OP: &str = "parquet_export";

/// Host portion of a URL, for SOURCE labels.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split('/').next().unwrap_or(rest).to_string()
}

/// `depends_on` entries with a path separator name files; bare idents name
/// relations.
fn is_path_like(entry: &str) -> bool {
    entry.contains('/')
}

/// Known data-file extensions for bare filenames (`x.csv`, `orders.parquet`)
/// when no asset-kind map from arc's reading settles whether a name is a file
/// or a schema-qualified table (`main.orders`).
fn has_file_extension(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "csv"
            | "tsv"
            | "parquet"
            | "json"
            | "jsonl"
            | "ndjson"
            | "xlsx"
            | "xls"
            | "zip"
            | "gz"
            | "txt"
            | "sql"
            | "db"
            | "duckdb"
            | "arrow"
            | "ipc"
    )
}

fn is_glob_pattern(name: &str) -> bool {
    name.contains('*') || name.contains('?') || name.contains('[')
}

fn is_remote_url(path: &str) -> bool {
    let Some((scheme, _)) = path.split_once("://") else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn is_remote_asset(name: &str, asset_kinds: &BTreeMap<String, &str>) -> bool {
    asset_kinds.get(&name.to_lowercase()) == Some(&"remote") || is_remote_url(name)
}

fn is_file_asset(name: &str, asset_kinds: &BTreeMap<String, &str>) -> bool {
    if is_remote_asset(name, asset_kinds) {
        return false;
    }
    match asset_kinds.get(&name.to_lowercase()).copied() {
        Some("file" | "directory") => true,
        Some("remote") => false,
        // arc maps `AssetKind::Pattern` (e.g. `raw/*.csv`) to `"source"` or
        // `"table"`, so path-like, glob, or extension-bearing names stay files.
        _ => is_path_like(name) || is_glob_pattern(name) || has_file_extension(name),
    }
}

/// Does produced path `p` (a real file or directory, never a glob) cover
/// consumed path `c` (possibly a glob, possibly a deeper path)? Component-wise:
/// `*` in the consumed path matches one component; a consumed path deeper than
/// `p` is covered when its leading components match `p` as a directory.
fn path_covers(produced: &str, consumed: &str) -> bool {
    let p: Vec<&str> = produced.split('/').collect();
    let c: Vec<&str> = consumed.split('/').collect();
    if c.len() < p.len() {
        return false;
    }
    p.iter()
        .zip(c.iter())
        .all(|(pp, cc)| *cc == "*" || pp.eq_ignore_ascii_case(cc))
}

/// Per-step derivation input, decoded once from the manifest step.
struct StepIr {
    name: StepId,
    index: usize,
    op_name: Option<String>,
    urls: Vec<String>,
    out_files: Vec<String>,
    out_tables: Vec<String>,
    stmt_out_files: BTreeMap<usize, Vec<String>>,
    /// Step-level declared or overridden outputs on a SQL step (not produced by
    /// an individual statement reading).
    declared_out_files: Vec<String>,
    declared_out_tables: Vec<String>,
    declared_changes: Vec<String>,
    input_rels: Vec<String>,
    other_paths: Vec<String>,
    /// Reading-route typed operator file inputs (not in `depends_on` / `with.input`):
    /// create external File nodes when unproduced, without counting as strict
    /// consumers against terminal `Dataset` re-kinding.
    op_read_files: Vec<String>,
    /// Legacy manifest-route `depends_on` entries (classified syntactically).
    depends: Vec<String>,
    /// Reading-route file dependencies (classified directly by arc's asset kinds).
    depends_files: Vec<String>,
    stmts: Vec<StatementAssets>,
    sql_error: Option<String>,
    gate_target: Option<String>,
    legacy_no_output_issue: bool,
    seam: Seam,
}

/// Collect every string value reached by walking the dotted `path` through YAML
/// mappings and sequences (matching arc's role path notation, such as
/// `inputs.path`, `tables.from`, and `source.client.base_url`).
fn yaml_strings_at(value: &serde_yaml::Value, path: &[&str], out: &mut Vec<String>) {
    match (path.first(), value) {
        (None, serde_yaml::Value::String(s)) => out.push(s.clone()),
        (None, serde_yaml::Value::Sequence(items)) => {
            for item in items {
                if let serde_yaml::Value::String(s) = item {
                    out.push(s.clone());
                }
            }
        }
        (Some(part), serde_yaml::Value::Mapping(map)) => {
            if let Some(next) = map.get(serde_yaml::Value::String((*part).to_string())) {
                yaml_strings_at(next, &path[1..], out);
            }
        }
        (Some(_), serde_yaml::Value::Sequence(items)) => {
            for item in items {
                yaml_strings_at(item, path, out);
            }
        }
        _ => {}
    }
}

/// Extracted asset names for an operator step from arc's role description and
/// the step's `with:` block.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OperatorStepAssets {
    /// Remote web origins (URLs) declared at the operator's `sources` keys.
    pub sources: Vec<String>,
    /// File, directory, or pattern assets read by the step.
    pub read_files: Vec<String>,
    /// Table relations read by the step.
    pub read_tables: Vec<String>,
    /// File, directory, or pattern assets written by the step.
    pub write_files: Vec<String>,
    /// Table relations written by the step.
    pub write_tables: Vec<String>,
}

struct DecodedOperatorRoles {
    urls: Vec<String>,
    out_files: Vec<String>,
    out_tables: Vec<String>,
    input_rels: Vec<String>,
    depends_files: Vec<String>,
    other_paths: Vec<String>,
}

fn decode_operator_roles(
    op_ref: &str,
    with: Option<&serde_yaml::Value>,
) -> Option<DecodedOperatorRoles> {
    let roles = arc::spec::operator_roles(op_ref)?;
    let mut out = DecodedOperatorRoles {
        urls: Vec::new(),
        out_files: Vec::new(),
        out_tables: Vec::new(),
        input_rels: Vec::new(),
        depends_files: Vec::new(),
        other_paths: Vec::new(),
    };
    let Some(with) = with else {
        return Some(out);
    };

    let mut seen_urls = BTreeSet::new();
    for key in &roles.sources {
        let parts: Vec<&str> = key.split('.').collect();
        let mut values = Vec::new();
        yaml_strings_at(with, &parts, &mut values);
        for value in values {
            let trimmed = value.trim();
            let candidate = if roles.name == "lake_descriptor" {
                trimmed.strip_prefix("ducklake:").unwrap_or(trimmed)
            } else {
                trimmed
            };
            if is_remote_url(candidate) && seen_urls.insert(candidate.to_string()) {
                out.urls.push(candidate.to_string());
            }
        }
    }

    for role in &roles.writes {
        if role.kind == "column" {
            continue;
        }
        let parts: Vec<&str> = role.name.split('.').collect();
        let mut values = Vec::new();
        yaml_strings_at(with, &parts, &mut values);
        for value in values {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                continue;
            }
            match role.kind.as_str() {
                "table" => out.out_tables.push(trimmed.to_string()),
                "any" => {
                    if is_path_like(trimmed)
                        || is_glob_pattern(trimmed)
                        || has_file_extension(trimmed)
                    {
                        out.out_files.push(trimmed.to_string());
                    } else {
                        out.out_tables.push(trimmed.to_string());
                    }
                }
                _ => out.out_files.push(trimmed.to_string()),
            }
        }
    }

    for role in &roles.reads {
        if role.kind == "column" {
            continue;
        }
        let parts: Vec<&str> = role.name.split('.').collect();
        let mut values = Vec::new();
        yaml_strings_at(with, &parts, &mut values);
        for value in values {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                continue;
            }
            match role.kind.as_str() {
                "table" => out.input_rels.push(trimmed.to_string()),
                "any" => {
                    if is_remote_url(trimmed)
                        || is_path_like(trimmed)
                        || is_glob_pattern(trimmed)
                        || has_file_extension(trimmed)
                    {
                        out.depends_files.push(trimmed.to_string());
                    } else {
                        out.input_rels.push(trimmed.to_string());
                    }
                }
                _ => out.other_paths.push(trimmed.to_string()),
            }
        }
    }

    Some(out)
}

/// Extract an operator step's web sources, reads, and writes from `with` using
/// arc's role description for `op_ref`, or `None` when arc does not describe it.
#[must_use]
pub fn operator_step_assets(
    op_ref: &str,
    with: Option<&serde_yaml::Value>,
) -> Option<OperatorStepAssets> {
    let decoded = decode_operator_roles(op_ref, with)?;
    let mut read_files = decoded.depends_files;
    read_files.extend(decoded.other_paths);
    Some(OperatorStepAssets {
        sources: decoded.urls,
        read_files,
        read_tables: decoded.input_rels,
        write_files: decoded.out_files,
        write_tables: decoded.out_tables,
    })
}

fn resolve_step_stage(step: &Step) -> (Option<String>, bool) {
    if let Some(raw) = step.stage.as_deref() {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let canonical = ["acquire", "shape", "join", "model", "publish"]
                .into_iter()
                .find(|c| c.eq_ignore_ascii_case(trimmed));
            return (
                Some(canonical.map_or_else(|| trimmed.to_string(), str::to_string)),
                true,
            );
        }
    }
    let default = step
        .op
        .as_deref()
        .and_then(arc::spec::default_stage_for_operator)
        .map(str::to_string);
    (default, false)
}

fn decode_step(
    step: &Step,
    index: usize,
    sources: &BTreeMap<StepId, Result<String, String>>,
) -> StepIr {
    let op_parts = step.op_parts();
    let op_name = op_parts.as_ref().map(|(n, _)| n.clone());
    let seam_kind = if let Some((name, version)) = op_parts {
        SeamKind::Op { name, version }
    } else if let Some(model) = &step.sql {
        SeamKind::Sql {
            model: model.clone(),
        }
    } else if let Some(model) = &step.check {
        SeamKind::Check {
            model: model.clone(),
        }
    } else if let Some(model) = &step.measure {
        SeamKind::Measure {
            model: model.clone(),
        }
    } else if step.command.is_some() {
        SeamKind::Command
    } else {
        SeamKind::Opaque
    };
    let gate = op_name.as_deref() == Some(GATE_OP);

    let (urls, out_files, out_tables, input_rels, depends_files, other_paths) = step
        .op
        .as_deref()
        .and_then(|op_ref| decode_operator_roles(op_ref, step.with.as_ref()))
        .map_or_else(Default::default, |d| {
            (
                d.urls,
                d.out_files,
                d.out_tables,
                d.input_rels,
                d.depends_files,
                d.other_paths,
            )
        });

    let (mut stmts, mut sql_error) = (Vec::new(), None);
    if step.sql.is_some() || step.check.is_some() || step.measure.is_some() {
        match sources.get(&step.name) {
            Some(Ok(text)) => stmts = extract_statement_assets(text),
            Some(Err(e)) => sql_error = Some(e.clone()),
            None => sql_error = Some("model source not loaded".to_string()),
        }
    }

    let (stage, stage_authored) = resolve_step_stage(step);
    StepIr {
        name: step.name.clone(),
        index,
        op_name,
        urls,
        out_files,
        out_tables,
        stmt_out_files: BTreeMap::new(),
        declared_out_files: Vec::new(),
        declared_out_tables: Vec::new(),
        declared_changes: Vec::new(),
        input_rels,
        other_paths,
        op_read_files: Vec::new(),
        depends: step.depends_on.clone(),
        depends_files,
        stmts,
        sql_error,
        gate_target: step.with_str("parquet").map(str::to_string),
        legacy_no_output_issue: true,
        seam: Seam {
            step: step.name.clone(),
            index,
            kind: seam_kind,
            gate,
            description: step
                .description
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_string),
            stage,
            stage_authored,
            group: step.group.clone(),
            tags: step.tags.clone(),
            command: step.command.clone(),
            gate_target: None,
        },
    }
}

fn decode_step_from_reading(
    step: &Step,
    index: usize,
    step_reading: Option<&arc::spec::StepReading>,
    asset_kinds: &BTreeMap<String, &str>,
    warnings: &[String],
) -> StepIr {
    let op_parts = step_reading
        .and_then(|sr| sr.operator.as_ref())
        .map(|op| {
            let version = if op.version.is_empty() {
                "?".to_string()
            } else {
                op.version.clone()
            };
            (op.name.clone(), version)
        })
        .or_else(|| step.op_parts());
    let op_name = op_parts.as_ref().map(|(n, _)| n.clone());
    let sql_model = step
        .sql
        .as_ref()
        .or(step.check.as_ref())
        .or(step.measure.as_ref());
    let seam_kind = if let Some((name, version)) = op_parts {
        SeamKind::Op { name, version }
    } else if let Some(model) = &step.check {
        SeamKind::Check {
            model: model.clone(),
        }
    } else if let Some(model) = &step.measure {
        SeamKind::Measure {
            model: model.clone(),
        }
    } else if let Some(model) = sql_model {
        SeamKind::Sql {
            model: model.clone(),
        }
    } else if step.command.is_some() {
        SeamKind::Command
    } else {
        SeamKind::Opaque
    };
    let gate = op_name.as_deref() == Some(GATE_OP);

    let mut urls = Vec::new();
    let mut out_files = Vec::new();
    let mut out_tables = Vec::new();
    let mut stmt_out_files: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut declared_out_files = Vec::new();
    let mut declared_out_tables = Vec::new();
    let mut declared_changes = Vec::new();
    let mut input_rels = Vec::new();
    let other_paths = Vec::new();
    let mut op_read_files = Vec::new();
    let mut depends = Vec::new();
    let mut depends_files = Vec::new();
    let mut stmts = Vec::new();
    let mut sql_error = None;

    if let Some(sr) = step_reading {
        if !sr.statements.is_empty() {
            // Lowercased statement sets so step-level lowercased names match
            // statement-level file paths that kept their original case.
            let mut stmt_reads_lower: BTreeSet<String> = BTreeSet::new();
            let mut stmt_creates_lower: BTreeSet<String> = BTreeSet::new();
            let mut stmt_changes_lower: BTreeSet<String> = BTreeSet::new();
            for stmt in &sr.statements {
                let stmt_idx = stmt.index.saturating_sub(1);
                let range = stmt.byte_range.unwrap_or((0, 0));
                if stmt.read_by == "nothing" {
                    let error = stmt
                        .unread
                        .clone()
                        .unwrap_or_else(|| format!("statement {} could not be read", stmt.index));
                    stmts.push(StatementAssets::Opaque {
                        index: stmt_idx,
                        error,
                        range,
                    });
                    continue;
                }
                let mut consumed_relations = BTreeSet::new();
                let mut consumed_files = BTreeSet::new();
                for read in &stmt.reads {
                    let lower = read.to_lowercase();
                    stmt_reads_lower.insert(lower.clone());
                    if is_remote_asset(read, asset_kinds) {
                        // A remote URL read by a SQL statement stays an unowned
                        // Source input rather than being owned by this step.
                        consumed_files.insert(read.clone());
                    } else if is_file_asset(read, asset_kinds) {
                        consumed_files.insert(lower);
                    } else {
                        consumed_relations.insert(lower);
                    }
                }

                let mut produced = None;
                for created in &stmt.creates {
                    let lower = created.to_lowercase();
                    stmt_creates_lower.insert(lower.clone());
                    if is_file_asset(created, asset_kinds) {
                        out_files.push(lower.clone());
                        stmt_out_files.entry(stmt_idx).or_default().push(lower);
                    } else if produced.is_none() {
                        produced = Some(lower);
                    } else {
                        out_tables.push(lower.clone());
                        declared_out_tables.push(lower);
                    }
                }

                let mut changed = BTreeSet::new();
                for ch in &stmt.changes {
                    let lower = ch.to_lowercase();
                    stmt_changes_lower.insert(lower.clone());
                    if is_file_asset(ch, asset_kinds) {
                        out_files.push(lower.clone());
                        stmt_out_files.entry(stmt_idx).or_default().push(lower);
                    } else {
                        changed.insert(lower);
                    }
                }

                if let Some(p) = &produced {
                    if consumed_relations.remove(p) {
                        changed.insert(p.clone());
                    }
                }
                for ch in &changed {
                    consumed_relations.remove(ch);
                }

                stmts.push(StatementAssets::Parsed {
                    index: stmt_idx,
                    produced,
                    changed,
                    consumed_relations,
                    consumed_files,
                    ctes: Vec::new(),
                    main_reads: ScopedReads::default(),
                    degraded: None,
                    range,
                });
            }
            for read in &sr.reads {
                let lower = read.to_lowercase();
                if stmt_reads_lower.contains(&lower) {
                    continue;
                }
                if is_remote_asset(read, asset_kinds) {
                    depends_files.push(read.clone());
                } else if is_file_asset(read, asset_kinds) {
                    depends_files.push(lower);
                } else {
                    input_rels.push(lower);
                }
            }
            // Step-level `produces:` and top-level `assets:` overrides not
            // already accounted for by an individual statement reading.
            for created in &sr.creates {
                let lower = created.to_lowercase();
                if stmt_creates_lower.contains(&lower) {
                    continue;
                }
                if is_file_asset(created, asset_kinds) {
                    out_files.push(lower.clone());
                    declared_out_files.push(lower);
                } else {
                    out_tables.push(lower.clone());
                    declared_out_tables.push(lower);
                }
            }
            for ch in &sr.changes {
                let lower = ch.to_lowercase();
                if stmt_changes_lower.contains(&lower) {
                    continue;
                }
                if is_file_asset(ch, asset_kinds) {
                    out_files.push(lower.clone());
                    declared_out_files.push(lower);
                } else {
                    declared_changes.push(lower);
                }
            }
        } else {
            if let Some(model) = sql_model {
                let prefix = format!("could not read {model}: ");
                if let Some(warning) = warnings.iter().find(|w| w.starts_with(&prefix)) {
                    let rest = &warning[prefix.len()..];
                    let tagged = if tagged(rest).is_some() {
                        rest.to_string()
                    } else if rest.contains("Permission denied")
                        || rest.contains("Operation not permitted")
                    {
                        format!("unreadable: {warning}")
                    } else if rest.contains("No such file") {
                        format!("absent: {warning}")
                    } else {
                        warning.clone()
                    };
                    sql_error = Some(tagged);
                }
            }
            // A step whose SQL model could not be read degrades to one opaque
            // chip (`stmt.<proto>.<step>#0`), so declared `produces:` entries
            // must not emit an extra unbadged file or table node beside it
            // (`unreadable_sql_model_with_produces_degrades_to_single_chip`).
            if sql_error.is_none() {
                for created in &sr.creates {
                    let lower = created.to_lowercase();
                    if is_file_asset(created, asset_kinds) {
                        out_files.push(lower);
                    } else {
                        out_tables.push(lower);
                    }
                }
            }
            let explicit_dep_files: BTreeSet<String> = step
                .depends_on
                .iter()
                .map(|d| d.to_lowercase())
                .chain(step.with_str("input").map(str::to_lowercase))
                .collect();
            let is_publish_sidecar = step.op_parts().is_some_and(|(name, _)| {
                matches!(
                    name.as_str(),
                    "finetype_validate" | "frictionless_validate" | "datapackage_describe"
                )
            });
            for read in &sr.reads {
                let lower = read.to_lowercase();
                if is_remote_asset(read, asset_kinds) {
                    if step.op.is_some() {
                        urls.push(read.clone());
                    } else {
                        depends_files.push(read.clone());
                    }
                } else if is_file_asset(read, asset_kinds) {
                    if is_publish_sidecar && !explicit_dep_files.contains(&lower) {
                        op_read_files.push(lower);
                    } else {
                        depends_files.push(lower);
                    }
                } else {
                    input_rels.push(lower);
                }
            }
            for source in &sr.sources {
                if !urls.contains(source) {
                    urls.push(source.clone());
                }
            }
        }
    } else {
        depends.clone_from(&step.depends_on);
    }

    let (stage, stage_authored, group, tags) = if let Some(sr) = step_reading {
        (
            sr.stage.clone(),
            sr.stage_authored,
            sr.group.clone(),
            sr.tags.clone(),
        )
    } else {
        let (stage, stage_authored) = resolve_step_stage(step);
        (stage, stage_authored, step.group.clone(), step.tags.clone())
    };
    StepIr {
        name: step.name.clone(),
        index,
        op_name,
        urls,
        out_files,
        out_tables,
        stmt_out_files,
        declared_out_files,
        declared_out_tables,
        declared_changes,
        input_rels,
        other_paths,
        op_read_files,
        depends,
        depends_files,
        stmts,
        sql_error,
        gate_target: step.with_str("parquet").map(str::to_lowercase),
        legacy_no_output_issue: false,
        seam: Seam {
            step: step.name.clone(),
            index,
            kind: seam_kind,
            gate,
            description: step
                .description
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_string),
            stage,
            stage_authored,
            group,
            tags,
            command: step.command.clone(),
            gate_target: None,
        },
    }
}

/// Classified identity of a SQL-produced relation.
struct RelInfo {
    id: AssetId,
    kind: AssetKind,
    producer: StepId,
}

/// Classify every SQL-produced relation: INTERNAL when its last producing
/// statement's relation is consumed later within the same file and never
/// referenced by any other step; TABLE otherwise (spec §1.2).
fn classify_relations(proto: &str, irs: &[StepIr]) -> BTreeMap<String, RelInfo> {
    // Last producer wins: (step index, optional statement index) per relation.
    let mut producers: BTreeMap<String, (usize, Option<usize>)> = BTreeMap::new();
    for ir in irs {
        for table in &ir.out_tables {
            producers.insert(table.clone(), (ir.index, None));
        }
        for stmt in &ir.stmts {
            if let StatementAssets::Parsed {
                index,
                produced: Some(rel),
                ..
            } = stmt
            {
                producers.insert(rel.clone(), (ir.index, Some(*index)));
            }
        }
    }

    let mut out = BTreeMap::new();
    for (rel, (step_idx, stmt_idx)) in &producers {
        // Only a later statement reading `rel` into another target makes `rel`
        // an intra-step intermediate; an in-place change (`INSERT`/`UPDATE`)
        // mutates the output table rather than consuming an intermediate.
        let consumed_later_same_file = stmt_idx.is_some_and(|stmt_idx| {
            irs[*step_idx].stmts.iter().any(|s| {
                matches!(
                    s,
                    StatementAssets::Parsed {
                        index,
                        consumed_relations,
                        ..
                    } if *index > stmt_idx && consumed_relations.contains(rel)
                )
            })
        });
        let referenced_elsewhere = irs.iter().filter(|ir| ir.index != *step_idx).any(|ir| {
            ir.input_rels.iter().any(|r| r == rel)
                || ir.depends.iter().any(|d| !is_path_like(d) && d == rel)
                || ir.stmts.iter().any(|s| {
                    matches!(
                        s,
                        StatementAssets::Parsed {
                            consumed_relations,
                            changed,
                            ..
                        } if consumed_relations.contains(rel) || changed.contains(rel)
                    )
                })
        });
        let internal = consumed_later_same_file && !referenced_elsewhere;
        let step_name = &irs[*step_idx].name;
        let (id, kind) = if let (true, Some(stmt_idx)) = (internal, stmt_idx) {
            (
                format!("stmt.{proto}.{step_name}#{stmt_idx}"),
                AssetKind::Internal,
            )
        } else {
            (format!("asset.{proto}.{rel}"), AssetKind::Table)
        };
        out.insert(
            rel.clone(),
            RelInfo {
                id,
                kind,
                producer: step_name.clone(),
            },
        );
    }
    out
}

/// Mutable state threaded through the node/edge pass.
struct Builder {
    proto: String,
    nodes: BTreeMap<AssetId, AssetNode>,
    edges: Vec<Edge>,
    edge_seen: BTreeSet<(AssetId, AssetId, Option<StepId>)>,
    produced_file: BTreeMap<String, AssetId>,
    /// Asset -> steps that read it via depends_on / SQL / with.input (the
    /// consumption classes that count against Dataset re-kinding).
    strict_consumers: BTreeMap<AssetId, BTreeSet<StepId>>,
    /// Earliest producing step per asset id, kept when a later step overwrites it.
    first_producers: BTreeMap<AssetId, StepId>,
}

impl Builder {
    fn ensure_node(&mut self, node: AssetNode) -> AssetId {
        let id = node.id.clone();
        self.nodes.entry(id.clone()).or_insert(node);
        id
    }

    fn push_edge(&mut self, from: &AssetId, to: &AssetId, via: &StepId) {
        if from == to {
            return;
        }
        let key = (from.clone(), to.clone(), Some(via.clone()));
        if self.edge_seen.insert(key) {
            self.edges.push(Edge {
                from: from.clone(),
                to: to.clone(),
                via: Some(via.clone()),
                shield: false,
            });
        }
    }

    /// Record an in-place change to `asset` through step `via`: one edge leaving
    /// `asset` into `via` and returning to `asset`, without creating a second node.
    fn push_change_edge(&mut self, asset: &AssetId, via: &StepId) {
        let key = (asset.clone(), asset.clone(), Some(via.clone()));
        if self.edge_seen.insert(key) {
            self.edges.push(Edge {
                from: asset.clone(),
                to: asset.clone(),
                via: Some(via.clone()),
                shield: false,
            });
        }
    }

    /// Resolve a consumed path against produced files: exact match, else ALL
    /// deepest covering produced entries (ancestor dirs / glob matches).
    fn resolve_file_existing(&self, path: &str) -> Vec<AssetId> {
        if let Some(id) = self.produced_file.get(path) {
            return vec![id.clone()];
        }
        // (a) Produced entries that COVER the consumed path (a producer
        //     dir/glob of a deeper consumed path) — keep the deepest producer.
        let covering: Vec<(&String, &AssetId)> = self
            .produced_file
            .iter()
            .filter(|(p, _)| path_covers(p, path))
            .collect();
        if !covering.is_empty() {
            let deepest = covering.iter().map(|(p, _)| p.split('/').count()).max();
            return covering
                .into_iter()
                .filter(|(p, _)| Some(p.split('/').count()) == deepest)
                .map(|(_, id)| id.clone())
                .collect();
        }
        // (b) The consumed path is an ANCESTOR directory of produced dests: it
        //     names every producer beneath it (a `depends_on: [build/ncen]`
        //     over extract steps that each dest `build/ncen/<q>`). Wire EVERY
        //     producer beneath it that is not itself nested under a SHALLOWER
        //     producer already in the set (per-subtree "shallowest") — never
        //     fabricate a bare dir node. A single global min-depth filter would
        //     silently drop deeper INDEPENDENT producers (`build/ncen/2023/q2`
        //     alongside `build/ncen/q1`), erasing their lineage edge.
        let under: Vec<(&String, &AssetId)> = self
            .produced_file
            .iter()
            .filter(|(p, _)| path_covers(path, p))
            .collect();
        under
            .iter()
            .filter(|(p, _)| {
                !under
                    .iter()
                    .any(|(q, _)| q.as_str() != p.as_str() && path_covers(q, p))
            })
            .map(|&(_, id)| id.clone())
            .collect()
    }

    /// [`Self::resolve_file_existing`], falling back to an external FILE node
    /// (or SOURCE node for a URL) when no produced entry covers the path.
    fn resolve_file_or_create(&mut self, path: &str) -> Vec<AssetId> {
        if path.contains("://") {
            let id = self.ensure_node(AssetNode {
                id: format!("source.{}.{path}", self.proto),
                kind: AssetKind::Source,
                label: host_of(path),
                step: None,
                family_count: None,
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            });
            return vec![id];
        }
        let found = self.resolve_file_existing(path);
        if !found.is_empty() {
            return found;
        }
        let id = self.ensure_node(AssetNode {
            id: format!("file.{}.{path}", self.proto),
            kind: AssetKind::File,
            label: path.to_string(),
            step: None,
            family_count: None,
            issue: None,
            stage: None,
            group: None,
            kinds: Vec::new(),
            plumbing_drawer: None,
            tile_steps: Vec::new(),
            tile_group_count: None,
        });
        vec![id]
    }

    fn record_strict(&mut self, id: &AssetId, step: &StepId) {
        self.strict_consumers
            .entry(id.clone())
            .or_default()
            .insert(step.clone());
    }
}

/// The id [`add_generated_dashboard`] gives the dashboard it adds for
/// `table`: the relation's own id under the `dashboard.` namespace, so the pair
/// reads as one relation and its page, and neither can collide with the other.
#[must_use]
pub fn generated_dashboard_id(table: &AssetId) -> AssetId {
    let tail = table.strip_prefix("asset.").unwrap_or(table);
    format!("dashboard.{tail}")
}

/// Give `table` the node of the dashboard Brightfield generates for it, and say
/// which node that is.
///
/// **The generated dashboard is a node of the graph because it carries a spec
/// of its own**: a data file opens as a one-step Protocol whose table is drawn
/// as a composed page, and that page is not a view of the table but a thing
/// read from it. The node is labelled `dashboard`, has no producing step —
/// Brightfield composes it, no step of the Protocol does — and hangs off the
/// table by an edge through no seam, so it sorts after the table it draws.
///
/// An authored dashboard wins: when a [`AssetKind::Dashboard`] node already
/// reads `table` — one a run contract named — that node is returned and the
/// graph is left as it was. `None` when `table` is not a node of `graph`,
/// which is what a fold that absorbed the table leaves; the graph is left as
/// it was then too.
pub fn add_generated_dashboard(graph: &mut AssetGraph, table: &AssetId) -> Option<AssetId> {
    if !graph.nodes.contains_key(table) {
        return None;
    }
    let authored = graph.edges.iter().find_map(|edge| {
        (edge.from == *table
            && graph
                .nodes
                .get(&edge.to)
                .is_some_and(|n| n.kind == AssetKind::Dashboard))
        .then(|| edge.to.clone())
    });
    if authored.is_some() {
        return authored;
    }
    let id = generated_dashboard_id(table);
    graph.nodes.insert(
        id.clone(),
        AssetNode {
            id: id.clone(),
            kind: AssetKind::Dashboard,
            label: "dashboard".to_string(),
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
    graph.edges.push(Edge {
        from: table.clone(),
        to: id.clone(),
        via: None,
        shield: false,
    });
    Some(id)
}

/// Build the typed asset graph from a parsed manifest plus its model sources
/// (from [`load_model_sources`], or in-memory in tests).
#[must_use]
pub fn build_graph(
    manifest: &Manifest,
    sources: &BTreeMap<StepId, Result<String, String>>,
) -> AssetGraph {
    let proto = manifest.name.clone();
    let irs: Vec<StepIr> = manifest
        .in_run_order()
        .into_iter()
        .enumerate()
        .map(|(i, s)| decode_step(s, i, sources))
        .collect();
    build_graph_from_irs(proto, irs)
}

/// Build the typed asset graph from a parsed manifest and arc's own reading of
/// the Protocol ([`arc::spec::read_protocol`]), without applying hand-written
/// [`crate::marks::step_marks`] badges onto node issues.
///
/// Each SQL statement is wired from arc's per-statement reads, creates and
/// changes rather than re-parsed locally. A statement with `read_by == "nothing"`
/// becomes an opaque chip carrying arc's unread text. An in-place change
/// (`INSERT`, `MERGE`, `UPDATE`, `DELETE`) wires its inputs into the target
/// asset and records a change edge through the step on that same asset without
/// creating a second node.
#[must_use]
pub fn build_graph_from_reading_unmarked(
    manifest: &Manifest,
    reading: &arc::spec::ProtocolReading,
) -> AssetGraph {
    let proto = manifest.name.clone();
    let asset_kinds: BTreeMap<String, &str> = reading
        .assets
        .iter()
        .map(|a| (a.name.to_lowercase(), a.kind.as_str()))
        .collect();
    let step_readings: BTreeMap<&str, &arc::spec::StepReading> = reading
        .steps
        .iter()
        .filter(|s| s.kind != arc::spec::StepKind::Hook)
        .map(|s| (s.name.as_str(), s))
        .collect();
    let irs: Vec<StepIr> = manifest
        .in_run_order()
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            decode_step_from_reading(
                s,
                i,
                step_readings.get(s.name.as_str()).copied(),
                &asset_kinds,
                &reading.warnings,
            )
        })
        .collect();
    build_graph_from_irs(proto, irs)
}

/// Build the typed asset graph from a parsed manifest and arc's own reading of
/// the Protocol ([`arc::spec::read_protocol`]), badging each node with the
/// hand-written standard marks computed by [`crate::marks::step_marks`].
#[must_use]
pub fn build_graph_from_reading(
    manifest: &Manifest,
    reading: &arc::spec::ProtocolReading,
) -> AssetGraph {
    let mut graph = build_graph_from_reading_unmarked(manifest, reading);
    badge_marks(
        &mut graph,
        &crate::marks::step_marks_for(reading, Some(manifest)),
    );
    graph
}

/// Put each mark's words ([`crate::marks::StepMark::words`]) on the nodes it
/// is about, as their issue, so the graph draws the badge and the inspector
/// says what is missing.
///
/// A mark about one asset (two creators, a change nothing created) badges
/// that asset's node; a mark about the step as a whole badges the nodes the
/// step makes. An unread statement is already its own chip carrying arc's
/// words, so it adds nothing here.
fn badge_marks(graph: &mut AssetGraph, marks: &BTreeMap<String, Vec<crate::marks::StepMark>>) {
    use crate::marks::StepMark;
    for (step, list) in marks {
        for mark in list {
            if matches!(mark, StepMark::UnreadStatement { .. }) {
                continue;
            }
            let words = mark.words();
            let asset = mark.asset().map(str::to_lowercase);
            for node in graph.nodes.values_mut() {
                let about = match &asset {
                    Some(asset) => {
                        node.kind != AssetKind::Opaque && node.label.to_lowercase() == *asset
                    }
                    // A source node carries the name of the step that
                    // fetches it, but it is an input, not something the
                    // step makes.
                    None => {
                        node.kind != AssetKind::Source
                            && node.step.as_deref() == Some(step.as_str())
                    }
                };
                if !about {
                    continue;
                }
                match &mut node.issue {
                    Some(issue) if issue.contains(&words) => {}
                    Some(issue) => {
                        issue.push('\n');
                        issue.push_str(&words);
                    }
                    None => node.issue = Some(words.clone()),
                }
            }
        }
    }
}

fn build_graph_from_irs(proto: String, mut irs: Vec<StepIr>) -> AssetGraph {
    let rels = classify_relations(&proto, &irs);

    let mut b = Builder {
        proto: proto.clone(),
        nodes: BTreeMap::new(),
        edges: Vec::new(),
        edge_seen: BTreeSet::new(),
        produced_file: BTreeMap::new(),
        strict_consumers: BTreeMap::new(),
        first_producers: BTreeMap::new(),
    };

    // Pre-register every produced file + source so consumers can resolve them
    // regardless of manifest ordering.
    for ir in &irs {
        if ir.seam.gate || ir.sql_error.is_some() {
            continue;
        }
        for path in &ir.out_files {
            let id = b.ensure_node(AssetNode {
                id: format!("file.{proto}.{path}"),
                kind: AssetKind::File,
                label: path.clone(),
                step: Some(ir.name.clone()),
                family_count: None,
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            });
            b.produced_file.insert(path.clone(), id);
        }
        for url in &ir.urls {
            b.ensure_node(AssetNode {
                id: format!("source.{proto}.{url}"),
                kind: AssetKind::Source,
                label: host_of(url),
                step: Some(ir.name.clone()),
                family_count: None,
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            });
        }
    }

    // Helper: relation name -> node id (creating an external TABLE node for
    // relations nothing in this manifest produces).
    let resolve_rel = |b: &mut Builder, rel: &str| -> AssetId {
        match rels.get(rel) {
            Some(info) => b.ensure_node(AssetNode {
                id: info.id.clone(),
                kind: info.kind,
                label: rel.to_string(),
                step: Some(info.producer.clone()),
                family_count: None,
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            }),
            None => b.ensure_node(AssetNode {
                id: format!("asset.{proto}.{rel}"),
                kind: AssetKind::Table,
                label: rel.to_string(),
                step: None,
                family_count: None,
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            }),
        }
    };

    // Nodes + edges, step by step in manifest order.
    for ir in &irs {
        if ir.seam.gate {
            continue; // a gate is a shield on an edge, never a node (below)
        }
        if ir.stmts.is_empty() && ir.sql_error.is_none() {
            // op / command / opaque step: consumed set -> produced files and tables.
            let mut consumed: BTreeSet<AssetId> = BTreeSet::new();
            for url in &ir.urls {
                consumed.insert(format!("source.{proto}.{url}"));
            }
            for rel in &ir.input_rels {
                let id = resolve_rel(&mut b, rel);
                b.record_strict(&id, &ir.name);
                consumed.insert(id);
            }
            for path in &ir.depends_files {
                for id in b.resolve_file_or_create(path) {
                    b.record_strict(&id, &ir.name);
                    consumed.insert(id);
                }
            }
            for dep in &ir.depends {
                let ids = if is_path_like(dep) {
                    b.resolve_file_or_create(dep)
                } else {
                    vec![resolve_rel(&mut b, dep)]
                };
                for id in ids {
                    b.record_strict(&id, &ir.name);
                    consumed.insert(id);
                }
            }
            for path in &ir.op_read_files {
                // Typed operator file inputs reported by arc's reading: draw an
                // external File node when no step produced it, while not
                // counting as a strict consumer so publish sidecars never strip
                // Dataset re-kinding
                // (`reading_route_op_step_draws_external_unproduced_file_input`).
                for id in b.resolve_file_or_create(path) {
                    consumed.insert(id);
                }
            }
            for path in &ir.other_paths {
                // Annotator-style operator args: wire only when they resolve
                // to something produced (no node fabrication from config
                // strings) and do NOT count against Dataset re-kinding.
                for id in b.resolve_file_existing(path) {
                    consumed.insert(id);
                }
            }
            for path in &ir.out_files {
                let to = format!("file.{proto}.{path}");
                for from in &consumed {
                    b.push_edge(from, &to, &ir.name);
                }
            }
            for table in &ir.out_tables {
                let to = resolve_rel(&mut b, table);
                b.first_producers
                    .entry(to.clone())
                    .or_insert_with(|| ir.name.clone());
                for from in &consumed {
                    b.push_edge(from, &to, &ir.name);
                }
            }
            if ir.out_files.is_empty() && ir.out_tables.is_empty() {
                // An op/command/opaque step that declares no output asset has no
                // data-state node to hang its seam on. Surface it as an opaque
                // chip wired from its inputs, never a silent drop from the DAG.
                let chip = b.ensure_node(AssetNode {
                    id: format!("stmt.{proto}.{}#effect", ir.name),
                    kind: AssetKind::Opaque,
                    label: ir.name.clone(),
                    step: Some(ir.name.clone()),
                    family_count: None,
                    issue: ir
                        .legacy_no_output_issue
                        .then(|| "step declares no output asset".to_string()),
                    stage: None,
                    group: None,
                    kinds: Vec::new(),
                    plumbing_drawer: None,
                    tile_steps: Vec::new(),
                    tile_group_count: None,
                });
                for from in &consumed {
                    b.push_edge(from, &chip, &ir.name);
                }
            }
        } else if let Some(error) = &ir.sql_error {
            // Step-level degrade: the whole model is one opaque chip wired
            // from its depends_on (the file-read sibling).
            //
            // The chip LEADS with the fault class, so a reader learns from the
            // canvas alone whether the model was never there or was refused —
            // the second is theirs to fix and the first is not. An untagged
            // error is a source map a caller built without touching a
            // filesystem, so no verdict on the file is available to state.
            let (class, detail) =
                tagged(error).unwrap_or((Degradation::ModelUnavailable, error.as_str()));
            let model = match &ir.seam.kind {
                SeamKind::Sql { model }
                | SeamKind::Check { model }
                | SeamKind::Measure { model } => model.clone(),
                _ => String::new(),
            };
            let chip = b.ensure_node(AssetNode {
                id: format!("stmt.{proto}.{}#0", ir.name),
                kind: AssetKind::Opaque,
                label: format!("{}: {model}", class.tag()),
                step: Some(ir.name.clone()),
                family_count: None,
                issue: Some(format!("{}: {detail}{}", class.tag(), class.guidance())),
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            });
            for path in &ir.depends_files {
                for id in b.resolve_file_or_create(path) {
                    b.record_strict(&id, &ir.name);
                    b.push_edge(&id, &chip, &ir.name);
                }
            }
            for rel in &ir.input_rels {
                let id = resolve_rel(&mut b, rel);
                b.record_strict(&id, &ir.name);
                b.push_edge(&id, &chip, &ir.name);
            }
            for dep in &ir.depends {
                let ids = if is_path_like(dep) {
                    b.resolve_file_or_create(dep)
                } else {
                    vec![resolve_rel(&mut b, dep)]
                };
                for id in ids {
                    b.record_strict(&id, &ir.name);
                    b.push_edge(&id, &chip, &ir.name);
                }
            }
        } else {
            // SQL step: per-statement nodes + edges.
            let mut covered: BTreeSet<AssetId> = BTreeSet::new();
            let mut first_target: Option<AssetId> = None;
            for stmt in &ir.stmts {
                match stmt {
                    StatementAssets::Opaque { index, error, .. } => {
                        // Statement-level degrade: ONLY this statement becomes
                        // an issue-badged chip; siblings still explode.
                        let chip = b.ensure_node(AssetNode {
                            id: format!("stmt.{proto}.{}#{index}", ir.name),
                            kind: AssetKind::Opaque,
                            label: format!("statement {}", index + 1),
                            step: Some(ir.name.clone()),
                            family_count: None,
                            issue: Some(error.clone()),
                            stage: None,
                            group: None,
                            kinds: Vec::new(),
                            plumbing_drawer: None,
                            tile_steps: Vec::new(),
                            tile_group_count: None,
                        });
                        // Wire the chip from the step's depends_on (like the
                        // step-level degrade) so a failed MIDDLE statement sits
                        // inside its lineage, not adrift in the input column.
                        for path in &ir.depends_files {
                            for id in b.resolve_file_or_create(path) {
                                b.record_strict(&id, &ir.name);
                                b.push_edge(&id, &chip, &ir.name);
                            }
                        }
                        for rel in &ir.input_rels {
                            let id = resolve_rel(&mut b, rel);
                            b.record_strict(&id, &ir.name);
                            b.push_edge(&id, &chip, &ir.name);
                        }
                        for dep in &ir.depends {
                            let ids = if is_path_like(dep) {
                                b.resolve_file_or_create(dep)
                            } else {
                                vec![resolve_rel(&mut b, dep)]
                            };
                            for id in ids {
                                b.record_strict(&id, &ir.name);
                                b.push_edge(&id, &chip, &ir.name);
                            }
                        }
                    }
                    StatementAssets::Parsed {
                        index,
                        produced,
                        changed,
                        consumed_relations,
                        consumed_files,
                        degraded,
                        ..
                    } => {
                        let produced_target = produced.as_ref().map(|rel| resolve_rel(&mut b, rel));
                        let file_targets: Vec<AssetId> = ir
                            .stmt_out_files
                            .get(index)
                            .into_iter()
                            .flatten()
                            .map(|path| format!("file.{proto}.{path}"))
                            .collect();
                        let changed_targets: Vec<AssetId> =
                            changed.iter().map(|rel| resolve_rel(&mut b, rel)).collect();

                        // A statement that neither produces nor changes any asset
                        // (e.g. PRAGMA or SET) creates no orphan consumed nodes.
                        if produced_target.is_none()
                            && file_targets.is_empty()
                            && changed_targets.is_empty()
                        {
                            continue;
                        }

                        let drawn = produced_target.as_ref().or(changed_targets.first());
                        if let (Some(reason), Some(target)) = (degraded, drawn) {
                            let detail = format!(
                                "partial lineage: this statement did not parse in full, so \
                                 anything its malformed CTE body reads is missing from the \
                                 graph. {reason}"
                            );
                            if let Some(node) = b.nodes.get_mut(target) {
                                if node.issue.is_none() {
                                    node.issue = Some(detail.clone());
                                }
                            }
                            let chip = b.ensure_node(AssetNode {
                                id: format!("stmt.{proto}.{}#{index}!partial", ir.name),
                                kind: AssetKind::Opaque,
                                label: format!("statement {} (partial)", index + 1),
                                step: Some(ir.name.clone()),
                                family_count: None,
                                issue: Some(detail),
                                stage: None,
                                group: None,
                                kinds: Vec::new(),
                                plumbing_drawer: None,
                                tile_steps: Vec::new(),
                                tile_group_count: None,
                            });
                            b.push_edge(&chip, target, &ir.name);
                        }

                        let mut consumed: BTreeSet<AssetId> = BTreeSet::new();
                        for rel in consumed_relations {
                            let id = resolve_rel(&mut b, rel);
                            b.record_strict(&id, &ir.name);
                            consumed.insert(id);
                        }
                        for path in consumed_files {
                            for id in b.resolve_file_or_create(path) {
                                b.record_strict(&id, &ir.name);
                                consumed.insert(id);
                            }
                        }

                        if let Some(target) = &produced_target {
                            b.first_producers
                                .entry(target.clone())
                                .or_insert_with(|| ir.name.clone());
                        }
                        for target in produced_target.iter().chain(&file_targets) {
                            for from in &consumed {
                                b.push_edge(from, target, &ir.name);
                            }
                            if first_target.is_none() {
                                first_target = Some(target.clone());
                            }
                        }
                        for target in &changed_targets {
                            for from in &consumed {
                                b.push_edge(from, target, &ir.name);
                            }
                            b.push_change_edge(target, &ir.name);
                            if first_target.is_none() {
                                first_target = Some(target.clone());
                            }
                        }
                        covered.extend(consumed);
                    }
                }
            }
            // Step-level declared or overridden outputs (e.g. `produces:` or
            // top-level `assets:` overrides) not produced by a single statement.
            let mut declared_targets: Vec<AssetId> = Vec::new();
            for path in &ir.declared_out_files {
                let id = format!("file.{proto}.{path}");
                declared_targets.push(id.clone());
                if first_target.is_none() {
                    first_target = Some(id);
                }
            }
            for table in &ir.declared_out_tables {
                let id = resolve_rel(&mut b, table);
                b.first_producers
                    .entry(id.clone())
                    .or_insert_with(|| ir.name.clone());
                declared_targets.push(id.clone());
                if first_target.is_none() {
                    first_target = Some(id);
                }
            }
            let mut declared_change_targets: Vec<AssetId> = Vec::new();
            for table in &ir.declared_changes {
                let id = resolve_rel(&mut b, table);
                b.push_change_edge(&id, &ir.name);
                declared_change_targets.push(id.clone());
                if first_target.is_none() {
                    first_target = Some(id);
                }
            }

            // Wire declared outputs from the step's statement inputs (or from
            // step-level depends below).
            for target in declared_targets.iter().chain(&declared_change_targets) {
                for from in &covered {
                    b.push_edge(from, target, &ir.name);
                }
            }

            // depends_on entries the statements didn't already consume wire
            // into the step's first produced node and any step-level declared outputs.
            let mut extra_deps: Vec<AssetId> = Vec::new();
            for path in &ir.depends_files {
                for id in b.resolve_file_or_create(path) {
                    b.record_strict(&id, &ir.name);
                    if !covered.contains(&id) {
                        extra_deps.push(id);
                    }
                }
            }
            for rel in &ir.input_rels {
                let id = resolve_rel(&mut b, rel);
                b.record_strict(&id, &ir.name);
                if !covered.contains(&id) {
                    extra_deps.push(id);
                }
            }
            for dep in &ir.depends {
                let ids = if is_path_like(dep) {
                    b.resolve_file_or_create(dep)
                } else {
                    vec![resolve_rel(&mut b, dep)]
                };
                for id in ids {
                    b.record_strict(&id, &ir.name);
                    if !covered.contains(&id) {
                        extra_deps.push(id);
                    }
                }
            }
            for id in &extra_deps {
                if let Some(target) = &first_target {
                    b.push_edge(id, target, &ir.name);
                }
                for target in declared_targets.iter().chain(&declared_change_targets) {
                    b.push_edge(id, target, &ir.name);
                }
            }
        }
    }

    // Gates: shield the edge into the guarded asset and record its resolved id.
    for ir in &mut irs {
        if ir.seam.gate {
            let target = ir
                .gate_target
                .as_deref()
                .map(|p| b.resolve_file_existing(p))
                .into_iter()
                .flatten()
                .next();
            if let Some(target) = target {
                for edge in &mut b.edges {
                    if edge.to == target {
                        edge.shield = true;
                    }
                }
                ir.seam.gate_target = Some(target);
            }
        } else if matches!(
            ir.seam.kind,
            SeamKind::Check { .. } | SeamKind::Measure { .. }
        ) && ir.seam.gate_target.is_none()
        {
            let target = ir
                .stmts
                .iter()
                .flat_map(|stmt| match stmt {
                    StatementAssets::Parsed {
                        consumed_relations, ..
                    } => consumed_relations.iter().collect::<Vec<_>>(),
                    StatementAssets::Opaque { .. } => Vec::new(),
                })
                .find_map(|rel| {
                    b.nodes
                        .iter()
                        .find(|(_, node)| {
                            node.kind.is_tabular() && node.label.eq_ignore_ascii_case(rel)
                        })
                        .map(|(id, _)| id.clone())
                });
            ir.seam.gate_target = target;
        }
    }

    // Dataset sink: a parquet_export dest that (a) no OTHER step reads via
    // depends_on/SQL/with.input AND (b) does not feed — through any edge,
    // including annotator-style op consumption — another parquet_export dest.
    // (b) is what stops a mid-pipeline export consumed by a later op through a
    // `with:` input entry (such as `splink`'s `inputs`) from being mistaken for the
    // terminal even when nothing depends_on it; a describe/validate read of the
    // terminal produces only a leaf sidecar, so the terminal still qualifies.
    let export_dests: BTreeSet<AssetId> = irs
        .iter()
        .filter(|ir| ir.op_name.as_deref() == Some(EXPORT_OP))
        .flat_map(|ir| ir.out_files.iter().map(|p| format!("file.{proto}.{p}")))
        .collect();
    let mut forward: BTreeMap<AssetId, BTreeSet<AssetId>> = BTreeMap::new();
    for edge in &b.edges {
        forward
            .entry(edge.from.clone())
            .or_default()
            .insert(edge.to.clone());
    }
    let feeds_another_export = |start: &AssetId| -> bool {
        let mut stack = vec![start.clone()];
        let mut seen: BTreeSet<AssetId> = BTreeSet::new();
        while let Some(node) = stack.pop() {
            for succ in forward.get(&node).into_iter().flatten() {
                if succ != start && export_dests.contains(succ) {
                    return true;
                }
                if seen.insert(succ.clone()) {
                    stack.push(succ.clone());
                }
            }
        }
        false
    };
    for ir in &irs {
        if ir.op_name.as_deref() != Some(EXPORT_OP) {
            continue;
        }
        for path in &ir.out_files {
            let id = format!("file.{proto}.{path}");
            let read_strictly = b
                .strict_consumers
                .get(&id)
                .is_some_and(|steps| steps.iter().any(|s| *s != ir.name));
            if !read_strictly && !feeds_another_export(&id) {
                if let Some(node) = b.nodes.get_mut(&id) {
                    node.kind = AssetKind::Dataset;
                }
            }
        }
    }

    AssetGraph {
        protocol: proto,
        nodes: b.nodes,
        seams: irs
            .into_iter()
            .map(|ir| (ir.name.clone(), ir.seam))
            .collect(),
        edges: b.edges,
        first_producers: b.first_producers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::parse_manifest_str;

    /// A minimal fetch -> sql -> export -> gate manifest exercising every
    /// derivation rule without touching the filesystem.
    const MINI: &str = r"
name: mini
steps:
  - name: fetch
    op: http_fetch@1
    with:
      url: https://example.com/data/a.csv
      out: build/a.csv
  - name: transform
    sql: models/t.sql
    depends_on: [build/a.csv]
  - name: export
    op: parquet_export@1
    with:
      input: t_out
      dest: build/t.parquet
  - name: validate
    op: finetype_validate@1
    with:
      parquet: build/t.parquet
      schema: schema.json
";

    fn mini_graph() -> AssetGraph {
        let manifest = parse_manifest_str(MINI).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "transform".to_string(),
            Ok(
                "CREATE TABLE staging AS SELECT * FROM read_csv('build/a.csv', header=true);\n\
                CREATE TABLE t_out AS SELECT * FROM staging;"
                    .to_string(),
            ),
        );
        build_graph(&manifest, &sources)
    }

    #[test]
    fn derivation_covers_every_kind() {
        let g = mini_graph();
        let kind = |id: &str| g.nodes.get(id).map(|n| n.kind);
        assert_eq!(
            kind("source.mini.https://example.com/data/a.csv"),
            Some(AssetKind::Source)
        );
        assert_eq!(kind("file.mini.build/a.csv"), Some(AssetKind::File));
        // staging is consumed later in the same file and referenced by no
        // other step -> INTERNAL under a stmt id; t_out is exported -> TABLE.
        assert_eq!(kind("stmt.mini.transform#0"), Some(AssetKind::Internal));
        assert_eq!(kind("asset.mini.t_out"), Some(AssetKind::Table));
        // The export dest is read by nothing -> Dataset sink.
        assert_eq!(kind("file.mini.build/t.parquet"), Some(AssetKind::Dataset));
        // The SOURCE label is the host.
        assert_eq!(
            g.nodes["source.mini.https://example.com/data/a.csv"].label,
            "example.com"
        );
    }

    #[test]
    fn gate_is_a_shield_not_a_node() {
        let g = mini_graph();
        // The gate seam exists and is marked.
        assert!(g.seams["validate"].gate);
        // No node belongs to the validate step.
        assert!(g
            .nodes
            .values()
            .all(|n| n.step.as_deref() != Some("validate")));
        // The edge INTO the guarded parquet carries the shield.
        let shielded: Vec<&Edge> = g
            .edges
            .iter()
            .filter(|e| e.to == "file.mini.build/t.parquet")
            .collect();
        assert!(!shielded.is_empty());
        assert!(
            shielded.iter().all(|e| e.shield),
            "guarded edge carries shield: {shielded:?}"
        );
        // No other edge is shielded.
        assert!(g
            .edges
            .iter()
            .filter(|e| e.to != "file.mini.build/t.parquet")
            .all(|e| !e.shield));
    }

    #[test]
    fn pds_lineage_chain_source_to_dataset() {
        let g = mini_graph();
        let has_edge = |from: &str, to: &str| g.edges.iter().any(|e| e.from == from && e.to == to);
        assert!(has_edge(
            "source.mini.https://example.com/data/a.csv",
            "file.mini.build/a.csv"
        ));
        assert!(has_edge("file.mini.build/a.csv", "stmt.mini.transform#0"));
        assert!(has_edge("stmt.mini.transform#0", "asset.mini.t_out"));
        assert!(has_edge("asset.mini.t_out", "file.mini.build/t.parquet"));
    }

    #[test]
    fn pds_depends_ancestor_resolution_reuses_the_dest_dir_node() {
        let yaml = r"
name: anc
steps:
  - name: extract
    op: archive_extract@1
    with:
      archive: build/z.zip
      dest: build/out/q1
      members: [part.tsv]
  - name: load
    sql: models/load.sql
    depends_on: [build/out/q1/part.tsv]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "load".to_string(),
            Ok(
                "CREATE TABLE loaded AS SELECT * FROM read_csv('build/out/*/part.tsv');"
                    .to_string(),
            ),
        );
        let g = build_graph(&manifest, &sources);
        // Neither the deep depends_on path nor the glob fabricates a node —
        // both resolve to the extract step's dest directory.
        assert!(g.nodes.contains_key("file.anc.build/out/q1"));
        assert!(!g.nodes.keys().any(|k| k.contains("part.tsv")));
        assert!(g
            .edges
            .iter()
            .any(|e| e.from == "file.anc.build/out/q1" && e.to == "asset.anc.loaded"));
        // The archive is an annotator-style `with:` path with no producer —
        // no node is fabricated from an unresolvable config string.
        assert!(!g.nodes.contains_key("file.anc.build/z.zip"));
    }

    #[test]
    fn pds_depends_ancestor_wires_every_producer_at_mixed_depths() {
        // A `depends_on: [build/ncen]` names EVERY producer beneath the
        // ancestor dir. Two producers sit at depth 3 (build/ncen/q1, /q2) and
        // one INDEPENDENT producer sits deeper at depth 4 (build/ncen/2023/q3).
        // A single global min-depth filter keeps only the depth-3 producers and
        // silently drops the deeper one's lineage edge; per-subtree "shallowest"
        // wires all three (none is nested under another). This fails pre-fix:
        // the build/ncen/2023/q3 edge is never drawn.
        let yaml = r"
name: mixdepth
steps:
  - name: extract_q1
    op: archive_extract@1
    with:
      archive: build/q1.zip
      dest: build/ncen/q1
      members: [p.tsv]
  - name: extract_q2
    op: archive_extract@1
    with:
      archive: build/q2.zip
      dest: build/ncen/q2
      members: [p.tsv]
  - name: extract_q3
    op: archive_extract@1
    with:
      archive: build/q3.zip
      dest: build/ncen/2023/q3
      members: [p.tsv]
  - name: load
    op: parquet_export@1
    with:
      input: loaded
      dest: build/loaded.parquet
    depends_on: [build/ncen]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let g = build_graph(&manifest, &BTreeMap::new());
        let wired = |from: &str| {
            g.edges
                .iter()
                .any(|e| e.from == from && e.to == "file.mixdepth.build/loaded.parquet")
        };
        // Equal-depth siblings both wire (the invariant the fix must preserve).
        assert!(
            wired("file.mixdepth.build/ncen/q1"),
            "shallow sibling q1 wired"
        );
        assert!(
            wired("file.mixdepth.build/ncen/q2"),
            "shallow sibling q2 wired"
        );
        // The DEEPER independent producer wires too (the regression this guards).
        assert!(
            wired("file.mixdepth.build/ncen/2023/q3"),
            "deeper independent producer under the same ancestor must still wire"
        );
        // The consumed ancestor dir itself is never fabricated — branch (b)
        // wires existing producers, it does not invent a directory node.
        assert!(!g.nodes.contains_key("file.mixdepth.build/ncen"));
    }

    #[test]
    fn pds_step_level_degrade_is_an_opaque_chip() {
        let yaml = "name: deg\nsteps:\n  - name: broken\n    sql: models/missing.sql\n    depends_on: [in.csv]\n";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "broken".to_string(),
            Err("models/missing.sql: not found".to_string()),
        );
        let g = build_graph(&manifest, &sources);
        let chip = &g.nodes["stmt.deg.broken#0"];
        assert_eq!(chip.kind, AssetKind::Opaque);
        assert!(chip
            .issue
            .as_deref()
            .is_some_and(|e| e.contains("not found")));
        // An untagged error is a caller-built source map, which touched no
        // filesystem — so no verdict on the file is claimed.
        assert_eq!(chip.label, "unavailable: models/missing.sql");
        assert!(
            g.edges.iter().any(|e| e.to == "stmt.deg.broken#0"),
            "depends_on wires the chip"
        );
    }

    /// A `sql:` step whose model is one of `absent` / `unreadable`, plus its
    /// readable form. `models/` under a manifest directory, one `sql:` step.
    fn degraded_graph(model_source: Result<String, String>) -> AssetGraph {
        let yaml = "name: acc\nsteps:\n  - name: fetch\n    op: http_fetch@1\n    with: { url: 'https://h/a', out: build/a.csv }\n  - name: tier\n    sql: models/entity_tiering_rules.sql\n    depends_on: [build/a.csv]\n";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert("tier".to_string(), model_source);
        build_graph(&manifest, &sources)
    }

    /// At the derivation layer, a model that is not there and a model that
    /// is there and refused are two different chips, and the difference is in
    /// the part of the label a narrow chip still shows.
    #[test]
    fn pds_absent_and_unreadable_models_do_not_draw_the_same_chip() {
        let absent = degraded_graph(Err(
            "absent: models/entity_tiering_rules.sql: No such file or directory (os error 2)"
                .to_string(),
        ));
        let unreadable = degraded_graph(Err(
            "unreadable: models/entity_tiering_rules.sql: Permission denied (os error 13)"
                .to_string(),
        ));
        let chip = |g: &AssetGraph| g.nodes["stmt.acc.tier#0"].clone();
        let (a, u) = (chip(&absent), chip(&unreadable));
        assert_ne!(a.label, u.label, "the two causes are not one label");
        // The renderer fits a label to the card's width and elides the tail, so
        // a difference late in a long label never reaches a pixel — and the
        // width is capped, so a long enough model path elides any marker after
        // it. Asserting the divergence is EARLY is what stops the marker
        // migrating back to the end of the label.
        let diverges_at = a
            .label
            .chars()
            .zip(u.label.chars())
            .position(|(x, y)| x != y)
            .unwrap_or(usize::MAX);
        assert!(
            diverges_at < 4,
            "the cause is legible before any elision (diverges at char {diverges_at}): \
             {:?} vs {:?}",
            a.label,
            u.label
        );
        // And the badge text names whose problem each is.
        assert!(a.issue.as_deref().is_some_and(|i| i.contains("not there")));
        assert!(u
            .issue
            .as_deref()
            .is_some_and(|i| i.contains("Access, not authorship")));
    }

    /// At the derivation layer, the graph answers "did this draw
    /// everything it was asked for" without anyone looking at it.
    #[test]
    fn pds_degrades_reports_complete_and_classifies_each_degrade() {
        let complete = degraded_graph(Ok(
            "CREATE TABLE tiered AS SELECT * FROM read_csv('build/a.csv');".to_string(),
        ));
        assert_eq!(
            degrades(&complete),
            Vec::new(),
            "a graph with nothing missing reports nothing"
        );

        for (source, expected) in [
            (
                "absent: models/entity_tiering_rules.sql: No such file or directory (os error 2)",
                Degradation::ModelAbsent,
            ),
            (
                "unreadable: models/entity_tiering_rules.sql: Permission denied (os error 13)",
                Degradation::ModelUnreadable,
            ),
            (
                "models/entity_tiering_rules.sql: not embedded",
                Degradation::ModelUnavailable,
            ),
        ] {
            let g = degraded_graph(Err(source.to_string()));
            let found = degrades(&g);
            assert_eq!(found.len(), 1, "one degrade for {source}");
            assert_eq!(found[0].class, expected, "class of {source}");
            assert_eq!(found[0].node, "stmt.acc.tier#0");
            assert_eq!(found[0].step.as_deref(), Some("tier"));
            assert_eq!(
                Some(found[0].detail.as_str()),
                g.nodes["stmt.acc.tier#0"].issue.as_deref(),
                "the report carries exactly what the inspector shows"
            );
        }

        // A degrade raised somewhere other than the model read still counts as
        // "this is not a complete render" — it is only unclassed.
        let yaml = "name: c\nsteps:\n  - name: scrub\n    command: ./scrub.sh\n";
        let g = build_graph(&parse_manifest_str(yaml).unwrap(), &BTreeMap::new());
        let found = degrades(&g);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].class, Degradation::Other);
    }

    /// The read-site classifier is the only place that can tell the two apart,
    /// so it is held to the `io::ErrorKind` mapping directly. The filesystem
    /// half — a real refused read — is
    /// `crates/brightfield-protocol/tests/model_source_faults.rs`.
    #[test]
    fn pds_read_failures_classify_by_error_kind() {
        use std::io::{Error, ErrorKind};
        let nowhere = Path::new("/nonexistent-brightfield-fixture/models/t.sql");
        assert_eq!(
            classify_read_failure(nowhere, &Error::from(ErrorKind::PermissionDenied)),
            Degradation::ModelUnreadable
        );
        // Absence is what remains when nothing says access was refused. Here
        // the entry is not there and neither is the directory holding it — and
        // a directory that does not exist answers `NotFound`, so it is no
        // evidence of a refusal.
        assert_eq!(
            classify_read_failure(nowhere, &Error::from(ErrorKind::NotFound)),
            Degradation::ModelAbsent
        );
        // A path that DOES exist reported as NotFound is a refusal wearing the
        // wrong error: the entry is there, so absence is refused.
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert_eq!(
            classify_read_failure(&here, &Error::from(ErrorKind::NotFound)),
            Degradation::ModelUnreadable
        );
        assert_eq!(
            classify_read_failure(nowhere, &Error::from(ErrorKind::InvalidData)),
            Degradation::ModelUnavailable
        );
    }

    #[test]
    fn pds_build_graph_is_deterministic() {
        assert_eq!(mini_graph(), mini_graph());
    }

    #[test]
    fn pds_dataset_sink_ignores_annotator_but_not_pipeline_consumption() {
        // A mid-pipeline parquet_export dest consumed by a LATER op through a
        // `with:` input list (`splink@1`'s `inputs`) must NOT be re-kinded the
        // terminal sink — even when nothing depends_on it. This is the
        // fixture's own resolve shape MINUS load.sql's depends_on
        // backstop: the under-sampled input that hid the two-Dataset bug.
        let yaml = r"
name: f
steps:
  - name: build_sec
    sql: models/sec.sql
  - name: export_sec
    op: parquet_export@1
    with: { input: sec_entities, dest: build/sec_entities.parquet }
  - name: resolve
    op: splink@1
    with:
      inputs:
        - { role: edgar, path: build/sec_entities.parquet }
        - { role: gleif, path: gleif.parquet }
      model: models/model.json
      out: build/resolved.parquet
  - name: tier
    sql: models/tier.sql
    depends_on: [build/resolved.parquet]
  - name: export_final
    op: parquet_export@1
    with: { input: edges_out, dest: build/final.parquet }
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "build_sec".to_string(),
            Ok("CREATE TABLE sec_entities AS SELECT 1 AS cik;".to_string()),
        );
        sources.insert(
            "tier".to_string(),
            Ok(
                "CREATE TABLE edges_out AS SELECT * FROM read_parquet('build/resolved.parquet');"
                    .to_string(),
            ),
        );
        let g = build_graph(&manifest, &sources);
        let datasets: Vec<&str> = g
            .nodes
            .values()
            .filter(|n| n.kind == AssetKind::Dataset)
            .map(|n| n.label.as_str())
            .collect();
        assert_eq!(
            datasets,
            vec!["build/final.parquet"],
            "exactly the terminal export is the sink"
        );
        assert_eq!(
            g.nodes["file.f.build/sec_entities.parquet"].kind,
            AssetKind::File,
            "the mid-pipeline export stays FILE (it has an outgoing lineage edge)"
        );
        assert!(
            g.edges
                .iter()
                .any(|e| e.from == "file.f.build/sec_entities.parquet"
                    && e.to == "file.f.build/resolved.parquet"),
            "the named `with:` consumption still draws the lineage edge"
        );
    }

    #[test]
    fn pds_depends_on_ancestor_dir_wires_producers_not_a_fabricated_node() {
        // depends_on names the PARENT directory of produced dests; it must
        // resolve to every producer beneath it, never fabricate a disconnected
        // external `file.<proto>.build/ncen` node (path_covers only handled the
        // consumed-deeper direction before).
        let yaml = r"
name: x
steps:
  - name: extract_q1
    op: archive_extract@1
    with: { archive: a.zip, dest: build/ncen/q1, members: [p.tsv] }
  - name: extract_q2
    op: archive_extract@1
    with: { archive: b.zip, dest: build/ncen/q2, members: [p.tsv] }
  - name: load
    sql: models/load.sql
    depends_on: [build/ncen]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "load".to_string(),
            Ok("CREATE TABLE loaded AS SELECT 1;".to_string()),
        );
        let g = build_graph(&manifest, &sources);
        assert!(
            !g.nodes.contains_key("file.x.build/ncen"),
            "no fabricated ancestor node"
        );
        assert!(g
            .edges
            .iter()
            .any(|e| e.from == "file.x.build/ncen/q1" && e.to == "asset.x.loaded"));
        assert!(g
            .edges
            .iter()
            .any(|e| e.from == "file.x.build/ncen/q2" && e.to == "asset.x.loaded"));
    }

    /// The graph of a one-step Protocol `d` whose step `t` runs `sql`, read
    /// from its text, with `depends_on` as given.
    fn graph_of_step(sql: &str, depends_on: &str) -> AssetGraph {
        let yaml = format!(
            "name: d\nsteps:\n  - name: t\n    sql: models/t.sql\n    depends_on: [{depends_on}]\n"
        );
        let manifest = parse_manifest_str(&yaml).unwrap();
        let sources = BTreeMap::from([("t".to_string(), Ok(sql.to_string()))]);
        build_graph(&manifest, &sources)
    }

    /// Whether `g` holds the edge `from` -> `to` through step `t`.
    fn wired(g: &AssetGraph, from: &str, to: &str) -> bool {
        g.edges
            .iter()
            .any(|e| e.from == from && e.to == to && e.via.as_deref() == Some("t"))
    }

    #[test]
    fn pds_targetless_statement_fabricates_no_orphan_node() {
        // An UPDATE's target is not drawn on this route, so neither it nor
        // what it reads may become a floating node with no incident edges.
        let g = graph_of_step(
            "CREATE TABLE agg AS SELECT 1 AS n;\n\
             UPDATE other SET n = (SELECT max(n) FROM extra_src);",
            "",
        );
        assert!(
            !g.nodes
                .keys()
                .any(|k| k.contains("extra_src") || k.contains("other")),
            "the UPDATE's relations are not fabricated as orphan nodes: {:?}",
            g.nodes.keys()
        );
        assert!(
            g.nodes.contains_key("asset.d.agg"),
            "the CREATE target still exists"
        );
    }

    #[test]
    fn a_step_that_only_inserts_wires_its_reads_and_depends_on_into_its_table() {
        for sql in [
            "INSERT INTO sink SELECT * FROM src;",
            "INSERT INTO sink WITH a AS (SELECT * FROM src) SELECT * FROM a;",
            "WITH a AS (SELECT * FROM src) INSERT INTO sink SELECT * FROM a;",
        ] {
            let g = graph_of_step(sql, "build/raw.csv, other");
            assert_eq!(g.nodes["asset.d.sink"].kind, AssetKind::Table, "{sql}");
            for from in ["asset.d.src", "file.d.build/raw.csv", "asset.d.other"] {
                assert!(
                    wired(&g, from, "asset.d.sink"),
                    "{sql}: {from}: {:?}",
                    g.edges
                );
            }
            assert!(
                !g.nodes.contains_key("asset.d.a"),
                "{sql}: a CTE is not a table"
            );
        }
    }

    #[test]
    fn an_insert_changes_the_table_an_earlier_step_creates() {
        let yaml = "name: d\nsteps:\n  - name: make\n    sql: models/make.sql\n  - name: t\n    sql: models/t.sql\n";
        let manifest = parse_manifest_str(yaml).unwrap();
        let sources = BTreeMap::from([
            (
                "make".to_string(),
                Ok("CREATE TABLE sink (n INTEGER);".to_string()),
            ),
            (
                "t".to_string(),
                Ok("INSERT INTO sink SELECT * FROM src;".to_string()),
            ),
        ]);
        let g = build_graph(&manifest, &sources);
        assert_eq!(
            g.nodes["asset.d.sink"].step.as_deref(),
            Some("make"),
            "the step that creates the table still owns it"
        );
        assert!(wired(&g, "asset.d.src", "asset.d.sink"));
        assert!(
            wired(&g, "asset.d.sink", "asset.d.sink"),
            "the insert is an edge from the table into itself"
        );
    }

    #[test]
    fn pds_statement_level_chip_wires_from_depends_on() {
        // A failed MIDDLE statement chip must inherit the step's depends_on so
        // it isn't a layer-0 orphan detached from the flow it interrupts.
        let yaml = "name: d\nsteps:\n  - name: fetch\n    op: http_fetch@1\n    with: { url: 'https://h/x', out: build/raw.csv }\n  - name: t\n    sql: models/t.sql\n    depends_on: [build/raw.csv]\n";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "t".to_string(),
            Ok(
                "CREATE TABLE a AS SELECT * FROM read_csv('build/raw.csv');\n\
                SELEC broken here;\n\
                CREATE TABLE b AS SELECT * FROM a;"
                    .to_string(),
            ),
        );
        let g = build_graph(&manifest, &sources);
        assert_eq!(g.nodes["stmt.d.t#1"].kind, AssetKind::Opaque);
        assert!(
            g.edges
                .iter()
                .any(|e| e.to == "stmt.d.t#1" && e.from == "file.d.build/raw.csv"),
            "the chip is wired from the step's depends_on, not adrift in layer 0"
        );
    }

    #[test]
    fn pds_output_less_step_surfaces_a_chip_not_a_silent_drop() {
        // A command step that consumes inputs but declares no out/dest must
        // still appear in the DAG (an issue-badged chip wired from its inputs),
        // never vanish with zero signal.
        let yaml = "name: c\nsteps:\n  - name: fetch\n    op: http_fetch@1\n    with: { url: 'https://h/a', out: build/a.csv }\n  - name: scrub\n    command: ./scrub.sh\n    depends_on: [build/a.csv]\n";
        let manifest = parse_manifest_str(yaml).unwrap();
        let g = build_graph(&manifest, &BTreeMap::new());
        assert_eq!(
            g.nodes["stmt.c.scrub#effect"].kind,
            AssetKind::Opaque,
            "the output-less step is a visible chip"
        );
        assert!(
            g.edges
                .iter()
                .any(|e| e.to == "stmt.c.scrub#effect" && e.from == "file.c.build/a.csv"),
            "wired from its input, so it never vanishes"
        );
    }

    /// arc's reading of one of the hand-written test Protocols, with its
    /// manifest.
    fn read_fixture(shape: &str) -> (Manifest, arc::spec::ProtocolReading) {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../brightfield-shell/tests/data/hand-written")
            .join(shape);
        let reading = arc::spec::read_protocol(&dir, &arc::spec::ReadOptions::default())
            .unwrap_or_else(|e| panic!("{shape}: {e}"));
        let manifest = arc::spec::Manifest::load(&dir).unwrap();
        (manifest, reading)
    }

    #[test]
    fn a_second_creator_badges_the_asset_it_creates() {
        let (manifest, reading) = read_fixture("two_creators");
        let g = build_graph_from_reading(&manifest, &reading);
        let badged: Vec<&AssetNode> = g.nodes.values().filter(|n| n.label == "orders").collect();
        assert!(!badged.is_empty(), "{:?}", g.nodes);
        for node in badged {
            let issue = node.issue.as_deref().unwrap_or_default();
            assert!(
                issue.contains("orders is created by more than one step"),
                "{}: {issue:?}",
                node.id
            );
        }
    }

    #[test]
    fn an_undeclared_command_badges_its_own_chip_only() {
        let (manifest, reading) = read_fixture("command_undeclared_between");
        let g = build_graph_from_reading(&manifest, &reading);
        for node in g.nodes.values() {
            let marked = node
                .issue
                .as_deref()
                .is_some_and(|i| i.starts_with("Does work but declares no data"));
            assert_eq!(
                marked,
                node.step.as_deref() == Some("check_notes"),
                "{}: {:?}",
                node.id,
                node.issue
            );
        }
    }

    #[test]
    fn a_mark_on_a_whole_step_leaves_the_sources_it_reads_unbadged() {
        let node = |id: &str, kind: AssetKind| AssetNode {
            id: id.to_string(),
            kind,
            label: id.to_string(),
            step: Some("fetch".to_string()),
            family_count: None,
            issue: None,
            stage: None,
            group: None,
            kinds: Vec::new(),
            plumbing_drawer: None,
            tile_steps: Vec::new(),
            tile_group_count: None,
        };
        let mut g = AssetGraph {
            protocol: "p".to_string(),
            nodes: [
                ("source".to_string(), node("source", AssetKind::Source)),
                ("table".to_string(), node("table", AssetKind::Table)),
            ]
            .into_iter()
            .collect(),
            seams: BTreeMap::new(),
            edges: Vec::new(),
            first_producers: BTreeMap::new(),
        };
        let marks = BTreeMap::from([(
            "fetch".to_string(),
            vec![crate::marks::StepMark::UnknownOperator {
                name: "http_fetch".to_string(),
                version: "9.0.0".to_string(),
            }],
        )]);
        badge_marks(&mut g, &marks);
        assert_eq!(g.nodes["source"].issue, None);
        assert!(g.nodes["table"].issue.is_some());
    }

    #[test]
    fn an_unmarked_protocol_badges_nothing() {
        for shape in ["create_then_upsert", "several_statements", "explicit_empty"] {
            let (manifest, reading) = read_fixture(shape);
            let g = build_graph_from_reading(&manifest, &reading);
            let issues: Vec<_> = g.nodes.values().filter_map(|n| n.issue.as_ref()).collect();
            assert!(issues.is_empty(), "{shape}: {issues:?}");
        }
    }

    fn reading_stmt(
        index: usize,
        reads: &[&str],
        creates: &[&str],
        changes: &[&str],
    ) -> arc::spec::StatementReading {
        arc::spec::StatementReading {
            index,
            line: 1,
            byte_range: None,
            form: arc::spec::StatementForm::Other,
            reads: reads.iter().map(|s| (*s).to_string()).collect(),
            creates: creates.iter().map(|s| (*s).to_string()).collect(),
            changes: changes.iter().map(|s| (*s).to_string()).collect(),
            internal: Vec::new(),
            destroys: Vec::new(),
            file_destination: None,
            dynamic_table_calls: false,
            read_by: "duckdb".to_string(),
            unread: None,
        }
    }

    fn reading_step(
        name: &str,
        kind: arc::spec::StepKind,
        statements: Vec<arc::spec::StatementReading>,
        reads: &[&str],
        creates: &[&str],
        changes: &[&str],
    ) -> arc::spec::StepReading {
        arc::spec::StepReading {
            name: name.to_string(),
            kind,
            block: None,
            operator: None,
            statements,
            reads: reads.iter().map(|s| (*s).to_string()).collect(),
            creates: creates.iter().map(|s| (*s).to_string()).collect(),
            changes: changes.iter().map(|s| (*s).to_string()).collect(),
            sources: Vec::new(),
            depends_on: arc::spec::Declared::Absent,
            produces: arc::spec::Declared::Absent,
            connection: None,
            stage: None,
            stage_authored: false,
            group: None,
            tags: Vec::new(),
        }
    }

    fn reading_asset(
        name: &str,
        kind: &str,
        created_by: &[&str],
        changed_by: &[&str],
    ) -> arc::spec::AssetReading {
        arc::spec::AssetReading {
            name: name.to_string(),
            as_written: None,
            kind: kind.to_string(),
            created_by: created_by.iter().map(|s| (*s).to_string()).collect(),
            changed_by: changed_by.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    #[test]
    fn each_statement_is_its_own_node() {
        let yaml = "name: multi\nsteps:\n  - name: build\n    sql: models/build.sql\n";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "multi".to_string(),
            steps: vec![reading_step(
                "build",
                arc::spec::StepKind::Sql,
                vec![
                    reading_stmt(1, &[], &["a"], &[]),
                    reading_stmt(2, &["a"], &["b"], &[]),
                ],
                &[],
                &["a", "b"],
                &[],
            )],
            assets: vec![
                reading_asset("a", "table", &["build"], &[]),
                reading_asset("b", "table", &["build"], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        let a_id = "stmt.multi.build#0";
        let b_id = "asset.multi.b";
        assert_eq!(g.nodes[a_id].kind, AssetKind::Internal);
        assert_eq!(g.nodes[a_id].label, "a");
        assert_eq!(g.nodes[b_id].kind, AssetKind::Table);
        assert_eq!(g.nodes[b_id].label, "b");
        assert!(
            g.edges
                .iter()
                .any(|e| e.from == a_id && e.to == b_id && e.via.as_deref() == Some("build")),
            "expected edge from a to b: {:?}",
            g.edges
        );
    }

    #[test]
    fn a_change_draws_into_and_out_of_the_same_table() {
        let yaml = "\
name: upsert
steps:
  - name: create_orders
    sql: models/create_orders.sql
  - name: upsert_orders
    sql: models/upsert_orders.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "upsert".to_string(),
            steps: vec![
                reading_step(
                    "create_orders",
                    arc::spec::StepKind::Sql,
                    vec![reading_stmt(1, &[], &["orders"], &[])],
                    &[],
                    &["orders"],
                    &[],
                ),
                reading_step(
                    "upsert_orders",
                    arc::spec::StepKind::Sql,
                    vec![reading_stmt(1, &["data/orders.csv"], &[], &["orders"])],
                    &["data/orders.csv"],
                    &[],
                    &["orders"],
                ),
            ],
            assets: vec![
                reading_asset("data/orders.csv", "file", &[], &[]),
                reading_asset("orders", "table", &["create_orders"], &["upsert_orders"]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        let orders_nodes: Vec<&AssetNode> =
            g.nodes.values().filter(|n| n.label == "orders").collect();
        assert_eq!(
            orders_nodes.len(),
            1,
            "changing an asset must not create a second node: {orders_nodes:?}"
        );
        let orders_id = &orders_nodes[0].id;
        assert_eq!(orders_nodes[0].step.as_deref(), Some("create_orders"));
        assert!(
            g.edges.iter().any(|e| {
                e.from == *orders_id
                    && e.to == *orders_id
                    && e.via.as_deref() == Some("upsert_orders")
            }),
            "expected change edge leaving and returning to orders via upsert_orders: {:?}",
            g.edges
        );
        assert!(
            g.edges.iter().any(|e| {
                e.from == "file.upsert.data/orders.csv"
                    && e.to == *orders_id
                    && e.via.as_deref() == Some("upsert_orders")
            }),
            "expected input edge from orders.csv into orders via upsert_orders: {:?}",
            g.edges
        );
    }

    #[test]
    fn an_unread_statement_is_an_opaque_chip_with_arcs_words() {
        let yaml = "name: unread\nsteps:\n  - name: weird\n    sql: models/weird.sql\n";
        let manifest = parse_manifest_str(yaml).unwrap();
        let warning = "step 'weird' (models/weird.sql) statement 1 at line 3 could not be read";
        let reading = arc::spec::ProtocolReading {
            name: "unread".to_string(),
            steps: vec![reading_step(
                "weird",
                arc::spec::StepKind::Sql,
                vec![arc::spec::StatementReading {
                    index: 1,
                    line: 3,
                    byte_range: Some((10, 42)),
                    form: arc::spec::StatementForm::Other,
                    reads: Vec::new(),
                    creates: Vec::new(),
                    changes: Vec::new(),
                    internal: Vec::new(),
                    destroys: Vec::new(),
                    file_destination: None,
                    dynamic_table_calls: false,
                    read_by: "nothing".to_string(),
                    unread: Some(warning.to_string()),
                }],
                &[],
                &[],
                &[],
            )],
            assets: Vec::new(),
            warnings: vec![warning.to_string()],
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        let chip = &g.nodes["stmt.unread.weird#0"];
        assert_eq!(chip.kind, AssetKind::Opaque);
        assert_eq!(chip.issue.as_deref(), Some(warning));
    }

    #[test]
    fn a_join_is_drawn_as_a_join() {
        let yaml = "\
name: joined
steps:
  - name: load_a
    sql: models/load_a.sql
  - name: load_b
    sql: models/load_b.sql
  - name: combine
    sql: models/combine.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "joined".to_string(),
            steps: vec![
                reading_step(
                    "load_a",
                    arc::spec::StepKind::Sql,
                    vec![reading_stmt(1, &[], &["a"], &[])],
                    &[],
                    &["a"],
                    &[],
                ),
                reading_step(
                    "load_b",
                    arc::spec::StepKind::Sql,
                    vec![reading_stmt(1, &[], &["b"], &[])],
                    &[],
                    &["b"],
                    &[],
                ),
                reading_step(
                    "combine",
                    arc::spec::StepKind::Sql,
                    vec![reading_stmt(1, &["a", "b"], &["ab"], &[])],
                    &["a", "b"],
                    &["ab"],
                    &[],
                ),
            ],
            assets: vec![
                reading_asset("a", "table", &["load_a"], &[]),
                reading_asset("b", "table", &["load_b"], &[]),
                reading_asset("ab", "table", &["combine"], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        assert!(
            g.nodes.values().all(|n| n.kind != AssetKind::Opaque),
            "join must produce no opaque statement chip: {:?}",
            g.nodes
        );
        assert!(g.edges.iter().any(|e| {
            e.from == "asset.joined.a"
                && e.to == "asset.joined.ab"
                && e.via.as_deref() == Some("combine")
        }));
        assert!(g.edges.iter().any(|e| {
            e.from == "asset.joined.b"
                && e.to == "asset.joined.ab"
                && e.via.as_deref() == Some("combine")
        }));
    }

    #[test]
    fn a_lone_insert_draws_its_table() {
        let yaml = "name: lone\nsteps:\n  - name: append\n    sql: models/append.sql\n";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "lone".to_string(),
            steps: vec![reading_step(
                "append",
                arc::spec::StepKind::Sql,
                vec![reading_stmt(1, &["x.csv"], &[], &["t"])],
                &["x.csv"],
                &[],
                &["t"],
            )],
            assets: vec![
                reading_asset("t", "table", &[], &["append"]),
                reading_asset("x.csv", "file", &[], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        assert!(g.nodes.contains_key("file.lone.x.csv"));
        assert!(g.nodes.contains_key("asset.lone.t"));
        assert!(
            g.edges.iter().any(|e| {
                e.from == "file.lone.x.csv"
                    && e.to == "asset.lone.t"
                    && e.via.as_deref() == Some("append")
            }),
            "expected x.csv -> t edge: {:?}",
            g.edges
        );
    }

    #[test]
    fn copy_to_file_and_declared_command_wire_their_files() {
        let yaml = "\
name: files
steps:
  - name: stage
    command: cp data/in.csv build/staged.csv
    depends_on: [data/in.csv]
    produces: [build/staged.csv]
  - name: export
    sql: models/export.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "files".to_string(),
            steps: vec![
                reading_step(
                    "stage",
                    arc::spec::StepKind::Command,
                    Vec::new(),
                    &["data/in.csv"],
                    &["build/staged.csv"],
                    &[],
                ),
                reading_step(
                    "export",
                    arc::spec::StepKind::Sql,
                    vec![reading_stmt(
                        1,
                        &["build/staged.csv"],
                        &["build/out.csv"],
                        &[],
                    )],
                    &["build/staged.csv"],
                    &["build/out.csv"],
                    &[],
                ),
            ],
            assets: vec![
                reading_asset("build/out.csv", "file", &["export"], &[]),
                reading_asset("build/staged.csv", "file", &["stage"], &[]),
                reading_asset("data/in.csv", "file", &[], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        assert!(g.nodes.contains_key("file.files.build/staged.csv"));
        assert!(g.nodes.contains_key("file.files.build/out.csv"));
        assert!(g.edges.iter().any(|e| {
            e.from == "file.files.data/in.csv"
                && e.to == "file.files.build/staged.csv"
                && e.via.as_deref() == Some("stage")
        }));
        assert!(g.edges.iter().any(|e| {
            e.from == "file.files.build/staged.csv"
                && e.to == "file.files.build/out.csv"
                && e.via.as_deref() == Some("export")
        }));
    }

    #[test]
    fn create_then_insert_in_one_step_stays_a_table() {
        let yaml = "name: single\nsteps:\n  - name: build\n    sql: models/build.sql\n";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "single".to_string(),
            steps: vec![reading_step(
                "build",
                arc::spec::StepKind::Sql,
                vec![
                    reading_stmt(1, &[], &["t"], &[]),
                    reading_stmt(2, &["x.csv"], &[], &["t"]),
                ],
                &["x.csv"],
                &["t"],
                &["t"],
            )],
            assets: vec![
                reading_asset("t", "table", &["build"], &["build"]),
                reading_asset("x.csv", "file", &[], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        let t_id = "asset.single.t";
        assert_eq!(g.nodes[t_id].kind, AssetKind::Table);
        assert!(
            !g.nodes.contains_key("stmt.single.build#0"),
            "output table mutated in place must not become Internal: {:?}",
            g.nodes
        );
        assert!(g
            .edges
            .iter()
            .any(|e| { e.from == t_id && e.to == t_id && e.via.as_deref() == Some("build") }));
        assert!(g.edges.iter().any(|e| {
            e.from == "file.single.x.csv" && e.to == t_id && e.via.as_deref() == Some("build")
        }));
    }

    #[test]
    fn separator_free_declared_file_wires_producer_to_consumer() {
        let yaml = "\
name: barefile
steps:
  - name: make_raw
    command: echo ok
    produces: [raw_tables]
  - name: use_raw
    command: echo ok
    depends_on: [raw_tables]
    produces: [build/done.csv]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "barefile".to_string(),
            steps: vec![
                reading_step(
                    "make_raw",
                    arc::spec::StepKind::Command,
                    Vec::new(),
                    &[],
                    &["raw_tables"],
                    &[],
                ),
                reading_step(
                    "use_raw",
                    arc::spec::StepKind::Command,
                    Vec::new(),
                    &["raw_tables"],
                    &["build/done.csv"],
                    &[],
                ),
            ],
            assets: vec![
                reading_asset("build/done.csv", "file", &["use_raw"], &[]),
                reading_asset("raw_tables", "file", &["make_raw"], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        assert!(g.nodes.contains_key("file.barefile.raw_tables"));
        assert!(
            !g.nodes.contains_key("asset.barefile.raw_tables"),
            "must not invent a separate table node for an arc-classified file: {:?}",
            g.nodes
        );
        assert!(g.edges.iter().any(|e| {
            e.from == "file.barefile.raw_tables"
                && e.to == "file.barefile.build/done.csv"
                && e.via.as_deref() == Some("use_raw")
        }));
    }

    #[test]
    fn glob_read_resolves_against_produced_directory() {
        let yaml = "\
name: globs
steps:
  - name: extract
    command: echo ok
    produces: [raw]
  - name: load
    sql: models/load.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "globs".to_string(),
            steps: vec![
                reading_step(
                    "extract",
                    arc::spec::StepKind::Command,
                    Vec::new(),
                    &[],
                    &["raw"],
                    &[],
                ),
                reading_step(
                    "load",
                    arc::spec::StepKind::Sql,
                    vec![reading_stmt(1, &["raw/*.csv"], &["orders"], &[])],
                    &["raw/*.csv"],
                    &["orders"],
                    &[],
                ),
            ],
            assets: vec![
                reading_asset("orders", "table", &["load"], &[]),
                reading_asset("raw", "directory", &["extract"], &[]),
                // arc maps AssetKind::Pattern to "source" when uncreated.
                reading_asset("raw/*.csv", "source", &[], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        assert!(
            !g.nodes.contains_key("asset.globs.raw/*.csv"),
            "glob pattern must not become a table node: {:?}",
            g.nodes
        );
        assert!(g.edges.iter().any(|e| {
            e.from == "file.globs.raw"
                && e.to == "asset.globs.orders"
                && e.via.as_deref() == Some("load")
        }));
    }

    #[test]
    fn mixed_case_statement_file_path_does_not_duplicate_node() {
        let yaml = "\
name: cased
steps:
  - name: write_out
    sql: models/write_out.sql
  - name: read_out
    sql: models/read_out.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "cased".to_string(),
            steps: vec![
                reading_step(
                    "write_out",
                    arc::spec::StepKind::Sql,
                    vec![reading_stmt(1, &[], &["build/Out.parquet"], &[])],
                    &[],
                    &["build/out.parquet"],
                    &[],
                ),
                reading_step(
                    "read_out",
                    arc::spec::StepKind::Sql,
                    vec![reading_stmt(1, &["build/Out.parquet"], &["summary"], &[])],
                    &["build/out.parquet"],
                    &["summary"],
                    &[],
                ),
            ],
            assets: vec![
                reading_asset("build/out.parquet", "file", &["write_out"], &[]),
                reading_asset("summary", "table", &["read_out"], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        let file_nodes: Vec<&AssetNode> = g
            .nodes
            .values()
            .filter(|n| n.kind == AssetKind::File)
            .collect();
        assert_eq!(
            file_nodes.len(),
            1,
            "mixed-case file path must produce one node, not duplicates: {file_nodes:?}"
        );
        assert_eq!(file_nodes[0].id, "file.cased.build/out.parquet");
        assert!(g.edges.iter().any(|e| {
            e.from == "file.cased.build/out.parquet"
                && e.to == "asset.cased.summary"
                && e.via.as_deref() == Some("read_out")
        }));
    }

    #[test]
    fn sql_step_declared_produces_wires_to_downstream_consumer() {
        let yaml = "\
name: declout
steps:
  - name: export_sql
    sql: models/export.sql
    produces: [build/x.parquet]
  - name: package
    command: echo ok
    depends_on: [build/x.parquet]
    produces: [build/bundle.zip]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "declout".to_string(),
            steps: vec![
                reading_step(
                    "export_sql",
                    arc::spec::StepKind::Sql,
                    vec![reading_stmt(1, &["orders"], &["tmp_out"], &[])],
                    &["orders"],
                    &["tmp_out", "build/x.parquet"],
                    &[],
                ),
                reading_step(
                    "package",
                    arc::spec::StepKind::Command,
                    Vec::new(),
                    &["build/x.parquet"],
                    &["build/bundle.zip"],
                    &[],
                ),
            ],
            assets: vec![
                reading_asset("build/bundle.zip", "file", &["package"], &[]),
                reading_asset("build/x.parquet", "file", &["export_sql"], &[]),
                reading_asset("orders", "source", &[], &[]),
                reading_asset("tmp_out", "table", &["export_sql"], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        let x_node = &g.nodes["file.declout.build/x.parquet"];
        assert_eq!(x_node.kind, AssetKind::File);
        assert_eq!(x_node.step.as_deref(), Some("export_sql"));
        assert!(g.edges.iter().any(|e| {
            e.from == "asset.declout.orders"
                && e.to == "file.declout.build/x.parquet"
                && e.via.as_deref() == Some("export_sql")
        }));
        assert!(g.edges.iter().any(|e| {
            e.from == "file.declout.build/x.parquet"
                && e.to == "file.declout.build/bundle.zip"
                && e.via.as_deref() == Some("package")
        }));
    }

    #[test]
    fn missing_sql_model_degrades_to_issue_badged_chip() {
        let yaml = "\
name: missing
steps:
  - name: broken
    sql: models/missing.sql
    depends_on: [data/orders.csv]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let warning =
            "could not read models/missing.sql: No such file or directory (os error 2) - treating as opaque step";
        let reading = arc::spec::ProtocolReading {
            name: "missing".to_string(),
            steps: vec![reading_step(
                "broken",
                arc::spec::StepKind::Sql,
                Vec::new(),
                &["data/orders.csv"],
                &[],
                &[],
            )],
            assets: vec![reading_asset("data/orders.csv", "file", &[], &[])],
            warnings: vec![warning.to_string()],
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        let chip = &g.nodes["stmt.missing.broken#0"];
        assert_eq!(chip.kind, AssetKind::Opaque);
        assert_eq!(chip.label, "absent: models/missing.sql");
        assert!(chip
            .issue
            .as_deref()
            .is_some_and(|i| i.contains("models/missing.sql")));
        assert_eq!(degrades(&g).len(), 1);
        assert!(g.edges.iter().any(|e| {
            e.from == "file.missing.data/orders.csv"
                && e.to == "stmt.missing.broken#0"
                && e.via.as_deref() == Some("broken")
        }));
    }

    #[test]
    fn unreadable_sql_model_with_produces_degrades_to_single_chip() {
        let yaml = "\
name: blocked
steps:
  - name: silver_orders
    sql: models/02_silver_orders.sql
    produces: [orders]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let warning = "could not read models/02_silver_orders.sql: unreadable: \
                       models/02_silver_orders.sql: Permission denied (os error 13)";
        let reading = arc::spec::ProtocolReading {
            name: "blocked".to_string(),
            steps: vec![reading_step(
                "silver_orders",
                arc::spec::StepKind::Sql,
                Vec::new(),
                &[],
                &["orders"],
                &[],
            )],
            // Without SQL to inspect, arc defaults a bare declared `produces:`
            // entry to `file`.
            assets: vec![reading_asset("orders", "file", &["silver_orders"], &[])],
            warnings: vec![warning.to_string()],
            connections: Vec::new(),
        };

        let g = build_graph_from_reading_unmarked(&manifest, &reading);
        assert_eq!(
            g.nodes.keys().collect::<Vec<_>>(),
            vec!["stmt.blocked.silver_orders#0"],
            "degraded SQL step must not pre-register a stray node for declared produces: {:?}",
            g.nodes
        );
        let chip = &g.nodes["stmt.blocked.silver_orders#0"];
        assert_eq!(chip.kind, AssetKind::Opaque);
        assert_eq!(chip.label, "unreadable: models/02_silver_orders.sql");
        assert!(chip
            .issue
            .as_deref()
            .is_some_and(|i| i.starts_with("unreadable:")));
        assert_eq!(degrades(&g).len(), 1);
        assert_eq!(degrades(&g)[0].class, Degradation::ModelUnreadable);
    }

    #[test]
    fn gate_shields_mixed_case_produced_parquet_on_reading_route() {
        let yaml = "\
name: gated
steps:
  - name: export
    op: parquet_export@1
    with:
      input: orders
      dest: build/Out.parquet
  - name: check
    op: finetype_validate@1
    with:
      parquet: build/Out.parquet
      schema: schema.json
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "gated".to_string(),
            steps: vec![
                reading_step(
                    "export",
                    arc::spec::StepKind::Op,
                    Vec::new(),
                    &["orders"],
                    &["build/out.parquet"],
                    &[],
                ),
                reading_step(
                    "check",
                    arc::spec::StepKind::Op,
                    Vec::new(),
                    &["build/out.parquet"],
                    &[],
                    &[],
                ),
            ],
            assets: vec![
                reading_asset("build/out.parquet", "file", &["export"], &[]),
                reading_asset("orders", "source", &[], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        let shielded: Vec<&Edge> = g
            .edges
            .iter()
            .filter(|e| e.to == "file.gated.build/out.parquet")
            .collect();
        assert!(!shielded.is_empty());
        assert!(
            shielded.iter().all(|e| e.shield),
            "gate over mixed-case parquet path must shield the edge: {shielded:?}"
        );
    }

    #[test]
    fn sql_remote_read_is_an_unowned_source_node() {
        let yaml = "name: remote\nsteps:\n  - name: load\n    sql: models/load.sql\n";
        let manifest = parse_manifest_str(yaml).unwrap();
        let reading = arc::spec::ProtocolReading {
            name: "remote".to_string(),
            steps: vec![reading_step(
                "load",
                arc::spec::StepKind::Sql,
                vec![reading_stmt(
                    1,
                    &["https://example.com/data.parquet"],
                    &["items"],
                    &[],
                )],
                &["https://example.com/data.parquet"],
                &["items"],
                &[],
            )],
            assets: vec![
                reading_asset("https://example.com/data.parquet", "remote", &[], &[]),
                reading_asset("items", "table", &["load"], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        let src = &g.nodes["source.remote.https://example.com/data.parquet"];
        assert_eq!(src.kind, AssetKind::Source);
        assert_eq!(src.label, "example.com");
        assert_eq!(
            src.step, None,
            "SQL-read remote URL must stay an unowned external Source node"
        );
        assert!(g.edges.iter().any(|e| {
            e.from == "source.remote.https://example.com/data.parquet"
                && e.to == "asset.remote.items"
                && e.via.as_deref() == Some("load")
        }));
    }

    #[test]
    fn opendal_fetch_and_uv_draw_their_edges_and_no_chip() {
        // Parse a manifest containing `uv@1` through arc's loader, then insert an
        // `opendal_fetch@1` step (catalogued by arc even without its optional `opendal`
        // feature, which this crate does not ask for, with its edges described by
        // `arc::spec::operator_roles`).
        let yaml = r#"
name: fetch_and_uv
steps:
  - name: summarise
    op: uv@1
    with:
      script: scripts/summarise.py
      sha256: 9f2c4e8b1a7d3f6e0c5b8a2d4f1e7c9b3a6d0f8e2c5b7a1d4f9e3c6b0a8d2f5e
      reads: [raw/breweries.csv, extra_table]
      produces: [build/summary.parquet, summary_table]
"#;
        let mut manifest = parse_manifest_str(yaml).unwrap();
        let fetch_step: Step = serde_yaml::from_str(
            r#"
name: fetch_breweries
op: opendal_fetch@1
with:
  from: s3://example-bucket/raw/breweries.csv
  to: raw/breweries.csv
"#,
        )
        .unwrap();
        manifest.top_level_steps_mut().insert(0, fetch_step);

        let g = build_graph(&manifest, &BTreeMap::new());
        assert!(
            g.nodes.values().all(|n| n.kind != AssetKind::Opaque),
            "neither opendal_fetch nor uv may degrade to an opaque chip: {:?}",
            g.nodes
        );
        assert_eq!(
            g.nodes["source.fetch_and_uv.s3://example-bucket/raw/breweries.csv"].kind,
            AssetKind::Source
        );
        assert_eq!(
            g.nodes["source.fetch_and_uv.s3://example-bucket/raw/breweries.csv"].label,
            "example-bucket"
        );
        assert_eq!(
            g.nodes["file.fetch_and_uv.raw/breweries.csv"].kind,
            AssetKind::File
        );
        assert_eq!(
            g.nodes["file.fetch_and_uv.build/summary.parquet"].kind,
            AssetKind::File
        );
        assert_eq!(
            g.nodes["asset.fetch_and_uv.summary_table"].kind,
            AssetKind::Table
        );
        assert!(g.edges.iter().any(|e| {
            e.from == "source.fetch_and_uv.s3://example-bucket/raw/breweries.csv"
                && e.to == "file.fetch_and_uv.raw/breweries.csv"
                && e.via.as_deref() == Some("fetch_breweries")
        }));
        assert!(g.edges.iter().any(|e| {
            e.from == "file.fetch_and_uv.raw/breweries.csv"
                && e.to == "file.fetch_and_uv.build/summary.parquet"
                && e.via.as_deref() == Some("summarise")
        }));
        assert!(g.edges.iter().any(|e| {
            e.from == "file.fetch_and_uv.raw/breweries.csv"
                && e.to == "asset.fetch_and_uv.summary_table"
                && e.via.as_deref() == Some("summarise")
        }));
        assert!(g.edges.iter().any(|e| {
            e.from == "asset.fetch_and_uv.extra_table"
                && e.to == "file.fetch_and_uv.build/summary.parquet"
                && e.via.as_deref() == Some("summarise")
        }));
    }

    #[test]
    fn umap_project_reads_file_input_and_writes_out_and_fit() {
        let yaml = r#"
name: umap_flow
steps:
  - name: fetch
    op: http_fetch@1
    with:
      url: https://example.org/corpus.parquet
      out: build/corpus.parquet
  - name: project
    op: umap_project@1
    with:
      input: build/corpus.parquet
      columns: [embedding]
      out: build/mapped.parquet
      fit: build/corpus.umap
"#;
        let manifest = parse_manifest_str(yaml).unwrap();
        let g = build_graph(&manifest, &BTreeMap::new());
        assert!(
            !g.nodes.contains_key("asset.umap_flow.build/corpus.parquet"),
            "umap_project input is a file role, not a table relation: {:?}",
            g.nodes
        );
        assert!(g.nodes.contains_key("file.umap_flow.build/mapped.parquet"));
        assert!(g.nodes.contains_key("file.umap_flow.build/corpus.umap"));
        assert!(g.edges.iter().any(|e| {
            e.from == "file.umap_flow.build/corpus.parquet"
                && e.to == "file.umap_flow.build/mapped.parquet"
                && e.via.as_deref() == Some("project")
        }));
        assert!(g.edges.iter().any(|e| {
            e.from == "file.umap_flow.build/corpus.parquet"
                && e.to == "file.umap_flow.build/corpus.umap"
                && e.via.as_deref() == Some("project")
        }));
    }

    #[test]
    fn reading_route_draws_web_source_nodes_ahead_of_fetched_files() {
        let yaml = r#"
name: fetched
steps:
  - name: fetch_csv
    op: http_fetch@1
    with:
      url: https://example.org/data/items.csv
      out: raw/items.csv
  - name: fetch_api
    op: dlt@1
    with:
      source:
        client:
          base_url: https://api.example.org/v1/
        resources:
          - name: items
            endpoint:
              path: items
      out: build/items.jsonl
"#;
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut fetch_csv = reading_step(
            "fetch_csv",
            arc::spec::StepKind::Op,
            Vec::new(),
            &[],
            &["raw/items.csv"],
            &[],
        );
        fetch_csv.sources = vec!["https://example.org/data/items.csv".to_string()];
        let mut fetch_api = reading_step(
            "fetch_api",
            arc::spec::StepKind::Op,
            Vec::new(),
            &[],
            &["build/items.jsonl"],
            &[],
        );
        fetch_api.sources = vec!["https://api.example.org/v1/".to_string()];
        let reading = arc::spec::ProtocolReading {
            name: "fetched".to_string(),
            steps: vec![fetch_csv, fetch_api],
            assets: vec![
                reading_asset("build/items.jsonl", "file", &["fetch_api"], &[]),
                reading_asset("raw/items.csv", "file", &["fetch_csv"], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        let g = build_graph_from_reading(&manifest, &reading);
        assert_eq!(
            g.nodes["source.fetched.https://example.org/data/items.csv"].label,
            "example.org"
        );
        assert_eq!(
            g.nodes["source.fetched.https://api.example.org/v1/"].label,
            "api.example.org"
        );
        assert!(g.edges.iter().any(|e| {
            e.from == "source.fetched.https://example.org/data/items.csv"
                && e.to == "file.fetched.raw/items.csv"
                && e.via.as_deref() == Some("fetch_csv")
        }));
        assert!(g.edges.iter().any(|e| {
            e.from == "source.fetched.https://api.example.org/v1/"
                && e.to == "file.fetched.build/items.jsonl"
                && e.via.as_deref() == Some("fetch_api")
        }));
    }

    #[test]
    fn seam_carries_authored_stage_group_and_tags_from_reading() {
        let yaml = r#"
name: staged
steps:
  - name: fetch_raw
    op: http_fetch@1
    with:
      url: https://example.org/raw.csv
      out: build/raw.csv
  - name: prep_join
    sql: models/prep_join.sql
    stage: join
    group: sec_entities
    tags: [plumbing, pre-join]
  - name: audit_step
    sql: models/audit.sql
    stage: Audit
"#;
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut fetch_reading = reading_step(
            "fetch_raw",
            arc::spec::StepKind::Op,
            Vec::new(),
            &[],
            &["build/raw.csv"],
            &[],
        );
        fetch_reading.stage = Some("acquire".to_string());
        let mut prep_reading = reading_step(
            "prep_join",
            arc::spec::StepKind::Sql,
            Vec::new(),
            &[],
            &["prep_join"],
            &[],
        );
        prep_reading.stage = Some("join".to_string());
        prep_reading.stage_authored = true;
        prep_reading.group = Some("sec_entities".to_string());
        prep_reading.tags = vec!["plumbing".to_string(), "pre-join".to_string()];
        let mut audit_reading = reading_step(
            "audit_step",
            arc::spec::StepKind::Sql,
            Vec::new(),
            &[],
            &["audit_step"],
            &[],
        );
        audit_reading.stage = Some("Audit".to_string());
        audit_reading.stage_authored = true;
        let reading = arc::spec::ProtocolReading {
            name: "staged".to_string(),
            steps: vec![fetch_reading, prep_reading, audit_reading],
            assets: vec![
                reading_asset("build/raw.csv", "file", &["fetch_raw"], &[]),
                reading_asset("prep_join", "table", &["prep_join"], &[]),
                reading_asset("audit_step", "table", &["audit_step"], &[]),
            ],
            warnings: Vec::new(),
            connections: Vec::new(),
        };

        for (label, g) in [
            ("build_graph", build_graph(&manifest, &BTreeMap::new())),
            (
                "build_graph_from_reading",
                build_graph_from_reading(&manifest, &reading),
            ),
        ] {
            let fetch = &g.seams["fetch_raw"];
            assert_eq!(fetch.stage.as_deref(), Some("acquire"), "{label}");
            assert!(!fetch.stage_authored, "{label}");
            assert_eq!(fetch.group, None, "{label}");
            assert!(fetch.tags.is_empty(), "{label}");

            let prep = &g.seams["prep_join"];
            assert_eq!(prep.stage.as_deref(), Some("join"), "{label}");
            assert!(prep.stage_authored, "{label}");
            assert_eq!(prep.group.as_deref(), Some("sec_entities"), "{label}");
            assert_eq!(
                prep.tags,
                vec!["plumbing".to_string(), "pre-join".to_string()],
                "{label}"
            );

            let audit = &g.seams["audit_step"];
            assert_eq!(audit.stage.as_deref(), Some("Audit"), "{label}");
            assert!(audit.stage_authored, "{label}");
        }
    }

    #[test]
    fn reading_path_preserves_terminal_dataset_and_publish_drawer_on_edgar_gleif() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/protocol/edgar_gleif");
        let yaml = std::fs::read_to_string(dir.join("arcform.yaml")).expect("edgar_gleif yaml");
        let manifest = parse_manifest_str(&yaml).expect("parse edgar_gleif");
        let reading = arc::spec::read_protocol(&dir, &arc::spec::ReadOptions::default())
            .expect("read_protocol edgar_gleif");
        let graph = build_graph_from_reading(&manifest, &reading);

        let sink_id = "file.edgar_gleif.build/edgar_gleif.parquet".to_string();
        let mid_id = "file.edgar_gleif.build/sec_entities.parquet".to_string();
        assert_eq!(
            graph.nodes.get(&sink_id).map(|n| n.kind),
            Some(AssetKind::Dataset),
            "terminal parquet_export read only by publish sidecars must re-kind to Dataset"
        );
        assert_eq!(
            graph.nodes.get(&mid_id).map(|n| n.kind),
            Some(AssetKind::File),
            "mid-pipeline parquet_export feeding downstream splink must stay File"
        );

        let sources = load_model_sources(&manifest, &dir);
        let sql_sources = crate::cte::manifest_sql(&sources);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql_sources,
            source_steps: &source_steps,
        };
        let classification = crate::stage::classify_graph(&graph, &input);
        let drawer = classification
            .drawers
            .get(&sink_id)
            .expect("terminal Dataset must carry publish-gate drawer on reading path");
        assert_eq!(drawer.label, "2 publish gates");
        assert!(drawer.steps.contains(&"validate".to_string()));
        assert!(drawer.steps.contains(&"describe".to_string()));
        assert!(
            drawer
                .hidden_nodes
                .contains(&"file.edgar_gleif.datapackage.json".to_string()),
            "publish drawer hides datapackage.json sidecar"
        );
    }

    #[test]
    fn reading_route_op_step_draws_external_unproduced_file_input() {
        let dir = std::env::temp_dir().join(format!("bf-graph-ext-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tempdir");
        let yaml = r"
name: ext_zip
steps:
  - name: unpack
    op: archive_extract@1
    with:
      archive: raw/breweries.zip
      members: [breweries.csv]
      dest: build/breweries
";
        std::fs::write(dir.join("arcform.yaml"), yaml).expect("write manifest");
        let manifest = parse_manifest_str(yaml).expect("parse manifest");
        let reading = arc::spec::read_protocol(&dir, &arc::spec::ReadOptions::default())
            .expect("read_protocol ext_zip");
        let _ = std::fs::remove_dir_all(&dir);
        let graph = build_graph_from_reading(&manifest, &reading);

        let zip_id = "file.ext_zip.raw/breweries.zip".to_string();
        let dest_id = "file.ext_zip.build/breweries/breweries.csv".to_string();
        assert_eq!(
            graph.nodes.get(&zip_id).map(|n| n.kind),
            Some(AssetKind::File),
            "unproduced external file input read by archive_extract must be drawn as a File node: {:?}",
            graph.nodes.keys().collect::<Vec<_>>()
        );
        assert!(
            graph
                .edges
                .iter()
                .any(|e| e.from == zip_id && e.to == dest_id && e.via.as_deref() == Some("unpack")),
            "edge from external zip to extracted dest via unpack must exist: {:?}",
            graph.edges
        );
    }

    #[test]
    fn reading_route_uv_reading_exported_parquet_keeps_export_in_shape() {
        let dir =
            std::env::temp_dir().join(format!("bf-graph-uv-mid-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sql")).expect("tempdir");
        std::fs::write(
            dir.join("sql/prep.sql"),
            "CREATE TABLE prep AS SELECT 1 AS id;\n",
        )
        .expect("write sql");
        let yaml = r"
name: uv_mid_export
steps:
  - name: prep
    sql: sql/prep.sql
  - name: export_mid
    op: parquet_export@1
    with:
      input: prep
      dest: build/x.parquet
  - name: score
    op: uv@1
    with:
      script: score.py
      sha256: '0000000000000000000000000000000000000000000000000000000000000000'
      reads: [build/x.parquet]
      produces: [scores]
";
        std::fs::write(dir.join("arcform.yaml"), yaml).expect("write manifest");
        let manifest = parse_manifest_str(yaml).expect("parse manifest");
        let reading = arc::spec::read_protocol(&dir, &arc::spec::ReadOptions::default())
            .expect("read_protocol uv_mid_export");
        let _ = std::fs::remove_dir_all(&dir);
        let graph = build_graph_from_reading(&manifest, &reading);

        let mid_id = "file.uv_mid_export.build/x.parquet".to_string();
        assert_eq!(
            graph.nodes.get(&mid_id).map(|n| n.kind),
            Some(AssetKind::File),
            "mid-pipeline parquet_export read by uv@1 must remain File, not terminal Dataset"
        );
        let sql_sources = BTreeMap::new();
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql_sources,
            source_steps: &source_steps,
        };
        let classification = crate::stage::classify_graph(&graph, &input);
        assert_eq!(
            classification.step_stages.get("export_mid"),
            Some(&crate::ResolvedStage::Shape),
            "mid-pipeline parquet_export read by uv@1 must resolve to Shape, not Publish"
        );
    }

    #[test]
    fn reading_route_classifies_eperm_as_unreadable_and_ignores_path_substrings() {
        let yaml = r"
name: eperm_case
steps:
  - name: blocked
    sql: models/blocked.sql
  - name: missing
    sql: models/Permission denied.sql
";
        let manifest = parse_manifest_str(yaml).expect("parse manifest");
        let reading = arc::spec::ProtocolReading {
            name: "eperm_case".to_string(),
            steps: vec![
                reading_step(
                    "blocked",
                    arc::spec::StepKind::Sql,
                    Vec::new(),
                    &[],
                    &[],
                    &[],
                ),
                reading_step(
                    "missing",
                    arc::spec::StepKind::Sql,
                    Vec::new(),
                    &[],
                    &[],
                    &[],
                ),
            ],
            assets: Vec::new(),
            warnings: vec![
                "could not read models/blocked.sql: Operation not permitted (os error 1) — \
                 treating as opaque step"
                    .to_string(),
                "could not read models/Permission denied.sql: No such file or directory (os \
                 error 2) — treating as opaque step"
                    .to_string(),
            ],
            connections: Vec::new(),
        };

        let graph = build_graph_from_reading_unmarked(&manifest, &reading);
        let found = degrades(&graph);
        let blocked = found
            .iter()
            .find(|d| d.step.as_deref() == Some("blocked"))
            .expect("blocked step degraded");
        assert_eq!(
            blocked.class,
            Degradation::ModelUnreadable,
            "EPERM must classify as ModelUnreadable: {blocked:?}"
        );
        let missing = found
            .iter()
            .find(|d| d.step.as_deref() == Some("missing"))
            .expect("missing step degraded");
        assert_eq!(
            missing.class,
            Degradation::ModelAbsent,
            "path substring must not override No such file error: {missing:?}"
        );
    }
}
