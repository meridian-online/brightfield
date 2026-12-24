//! The in-memory model: Ossie's core plus Meridian's extension, as plain data.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Schema-valid Ossie content Brightfield does not model (`ai_context`,
/// `unique_keys`, a field's `label` and `dimension`, and so on), keyed by its
/// YAML key and carried through a read and write unchanged.
pub type Extras = BTreeMap<String, serde_yaml::Value>;

/// A metric, kept as written: its name, so each one can be listed, and the rest of it opaque.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metric {
    pub name: String,
    #[serde(flatten)]
    pub body: Extras,
}

/// One entry of an expression's `dialects` list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dialect {
    pub dialect: String,
    pub expression: String,
}

/// A vendor extension entry this crate does not interpret: carried and written back unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extension {
    pub vendor_name: String,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub name: String,
    pub description: Option<String>,
    pub metrics: Vec<Metric>,
    pub extras: Extras,
    pub datasets: Vec<Dataset>,
    pub relationships: Vec<Relationship>,
    pub meta: ModelMeta,
    pub other_extensions: Vec<Extension>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dataset {
    pub name: String,
    pub description: Option<String>,
    pub metrics: Vec<Metric>,
    pub extras: Extras,
    pub source: String,
    pub primary_key: Vec<String>,
    pub fields: Vec<Field>,
    pub meta: DatasetMeta,
    pub other_extensions: Vec<Extension>,
}

impl Dataset {
    /// Whether the dataset has tables of its own in the Protocol's database: it is not left out,
    /// folded into another dataset, or one part of a combination, whose silver table is the
    /// combined dataset's.
    #[must_use]
    pub fn has_own_table(&self) -> bool {
        !self.meta.excluded && self.meta.folded_into.is_none() && self.meta.combined_into.is_none()
    }

    /// Whether discovery called the dataset's role by little: one more [`ROLE_MARGIN`] of evidence
    /// against it would have left the role unclear. An unclear role says so itself, and a dataset
    /// the analyst decided is settled, so neither is marginal; nor is one with no scores, nor a part
    /// of a combined table, whose scores are copied from the combined table.
    #[must_use]
    pub fn role_is_marginal(&self) -> bool {
        if self.meta.decided_by == DecidedBy::Analyst
            || self.meta.role == Role::Unclear
            || self.meta.combined_into.is_some()
        {
            return false;
        }
        let Some(scores) = &self.meta.role_scores else {
            return false;
        };
        let ranked = scores.ranked();
        let [(top, first), (_, second), ..] = ranked.as_slice() else {
            return false;
        };
        // Scores that put another role first do not describe the role the dataset has.
        *top == self.meta.role
            && (first + EPS < ROLE_FLOOR + ROLE_MARGIN || first - second + EPS < 2.0 * ROLE_MARGIN)
    }
}

/// The score under which dovetail calls no role, leaving the table unclear.
const ROLE_FLOOR: f64 = 0.5;

/// The lead over the runner-up under which dovetail calls no role.
const ROLE_MARGIN: f64 = 0.15;

/// Absorbs float noise, so a lead of exactly the margin counts as clear, as dovetail counts it.
const EPS: f64 = 1e-9;

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    /// The expression Brightfield acts on: the written `sql`, else the
    /// `OSSIE_SQL_2026`, `ANSI_SQL` or `DUCKDB` dialect entry, else the first one.
    pub expression_sql: String,
    /// The written `expression.dialects`, kept as written.
    pub dialects: Vec<Dialect>,
    /// True when no `sql` was written and `expression_sql` was taken from
    /// `dialects`; `write` then emits the dialects alone. Clear it to write `expression_sql` as `sql`.
    pub dialects_only: bool,
    pub extras: Extras,
    pub datatype: Option<Datatype>,
    pub meta: FieldMeta,
    pub other_extensions: Vec<Extension>,
}

/// A join between two datasets: `from` is the many side, `to` the one side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Relationship {
    pub name: String,
    pub from: String,
    pub to: String,
    pub from_columns: Vec<String>,
    pub to_columns: Vec<String>,
    pub meta: RelationshipMeta,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extras: Extras,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_extensions: Vec<Extension>,
}

/// Ossie's logical data types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Datatype {
    String,
    Integer,
    Decimal,
    Float,
    Boolean,
    Date,
    Time,
    DateTime,
    DateTimeTz,
    Opaque,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Entity,
    Event,
    Reference,
    Bridge,
    Snapshot,
    Unclear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Grade {
    Likely,
    Possible,
}

/// Who settled an element. Discovery, verification and rerun leave an `Analyst` element as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecidedBy {
    Dovetail,
    Analyst,
}

/// How much of the data a relationship's evidence was measured on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verified {
    /// No discovery pass has verified the join: it was added by hand. Its evidence is what
    /// Brightfield measured over the silver tables since, or empty where nothing could be measured.
    Unmeasured,
    Sample,
    Full,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DatasetMeta {
    pub role: Role,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub role_evidence: Vec<String>,
    /// How well each role fitted the table, as dovetail scored it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_scores: Option<RoleScores>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folded_into: Option<String>,
    /// The column of the host that tells apart the rows folded in from this table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fold_column: Option<String>,
    /// The combined table this one is a part of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combined_into: Option<String>,
    /// For a combined table, the parts it was built from and how.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combination: Option<Combination>,
    #[serde(default)]
    pub excluded: bool,
    pub decided_by: DecidedBy,
    pub source_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_part: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    /// Keys Brightfield does not type, carried through a read and write unchanged.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

/// The score of each role for a table, in dovetail's order. A role dovetail did not score reads
/// as 0, and a role Brightfield does not know is kept in `other`, so scores from a newer dovetail
/// still read and are written back as they came.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleScores {
    #[serde(default)]
    pub entity: f64,
    #[serde(default)]
    pub event: f64,
    #[serde(default)]
    pub reference: f64,
    #[serde(default)]
    pub bridge: f64,
    #[serde(default)]
    pub snapshot: f64,
    #[serde(default)]
    pub unclear: f64,
    /// Roles Brightfield does not type, carried through a read and write unchanged.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

impl RoleScores {
    /// The five roles a table can be called, highest score first and in dovetail's order on a tie.
    /// Unclear is what a table is when none of them stands out, so it is not among them.
    #[must_use]
    pub fn ranked(&self) -> Vec<(Role, f64)> {
        let mut ranked = vec![
            (Role::Entity, self.entity),
            (Role::Event, self.event),
            (Role::Reference, self.reference),
            (Role::Bridge, self.bridge),
            (Role::Snapshot, self.snapshot),
        ];
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        ranked
    }
}

/// How the parts of a combined table relate. A kind Brightfield does not know reads as
/// [`Self::Other`] with its text, and is written back as it came.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum CombinationKind {
    Partition,
    Snapshot,
    Duplicate,
    Other(String),
}

impl From<String> for CombinationKind {
    fn from(text: String) -> Self {
        match text.as_str() {
            "partition" => Self::Partition,
            "snapshot" => Self::Snapshot,
            "duplicate" => Self::Duplicate,
            _ => Self::Other(text),
        }
    }
}

impl From<CombinationKind> for String {
    fn from(kind: CombinationKind) -> Self {
        match kind {
            CombinationKind::Partition => "partition".to_string(),
            CombinationKind::Snapshot => "snapshot".to_string(),
            CombinationKind::Duplicate => "duplicate".to_string(),
            CombinationKind::Other(text) => text,
        }
    }
}

/// A table dovetail built from several files that share one shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Combination {
    pub kind: CombinationKind,
    pub parts: Vec<String>,
    /// The column that holds what told the parts apart, such as a year taken from the file name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_column: Option<String>,
    /// Keys Brightfield does not type, carried through a read and write unchanged.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finetype: Option<String>,
    pub decided_by: DecidedBy,
    /// Keys Brightfield does not type, carried through a read and write unchanged.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub value_overlap: f64,
    pub orphans: u64,
    pub child_rows: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_type: Option<String>,
    pub types_agree: bool,
    pub name_similarity: f64,
    /// Parent key values held by more than one parent row: a join that should find one parent
    /// per child row finds several for these.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub parent_duplicates: u64,
    /// Keys Brightfield does not type, carried through a read and write unchanged.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_false(b: &bool) -> bool {
    !*b
}

/// Symmetric key-normalisation flags evaluated on both sides of a join.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyNormalise {
    #[serde(default, skip_serializing_if = "is_false")]
    pub trim_spaces: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ignore_case: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub strip_accents: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ignore_whitespace: bool,
}

impl KeyNormalise {
    /// Whether any symmetric normalisation flag is enabled.
    #[must_use]
    pub const fn any(&self) -> bool {
        self.trim_spaces || self.ignore_case || self.strip_accents || self.ignore_whitespace
    }

    /// Whether no symmetric normalisation flag is enabled.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        !self.any()
    }
}

/// One pre-join key value mapping on a specific column (`from` -> `to`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyMapping {
    pub column: String,
    pub from: String,
    pub to: String,
}

/// Pre-join key cleaning rules attached to a relationship: symmetric
/// normalisation, per-side value maps, per-side non-NULL value exclusions,
/// and per-side NULL-key exclusions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyCleaning {
    #[serde(default, skip_serializing_if = "KeyNormalise::is_empty")]
    pub normalise: KeyNormalise,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_mappings: Vec<KeyMapping>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub right_mappings: Vec<KeyMapping>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub left_exclude_values: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub right_exclude_values: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub left_exclude_nulls: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub right_exclude_nulls: bool,
}

impl KeyCleaning {
    /// Whether no cleaning rules (normalisation, value maps, or exclusions) are set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.needs_left_clean() && !self.needs_right_clean()
    }

    /// Whether the left (`from`) table needs a pre-join cleaning step.
    #[must_use]
    pub fn needs_left_clean(&self) -> bool {
        self.normalise.any()
            || !self.left_mappings.is_empty()
            || self.left_exclude_values.values().any(|v| !v.is_empty())
            || self.left_exclude_nulls
    }

    /// Whether the right (`to`) table needs a pre-join cleaning step.
    #[must_use]
    pub fn needs_right_clean(&self) -> bool {
        self.normalise.any()
            || !self.right_mappings.is_empty()
            || self.right_exclude_values.values().any(|v| !v.is_empty())
            || self.right_exclude_nulls
    }

    /// Count of active cleaning fixes (normalise chips, value maps, and exclusions).
    #[must_use]
    pub fn fix_count(&self) -> usize {
        let chips = usize::from(self.normalise.trim_spaces)
            + usize::from(self.normalise.ignore_case)
            + usize::from(self.normalise.strip_accents)
            + usize::from(self.normalise.ignore_whitespace);
        let left_excl: usize = self.left_exclude_values.values().map(Vec::len).sum();
        let right_excl: usize = self.right_exclude_values.values().map(Vec::len).sum();
        chips
            + self.left_mappings.len()
            + self.right_mappings.len()
            + left_excl
            + right_excl
            + usize::from(self.left_exclude_nulls)
            + usize::from(self.right_exclude_nulls)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelationshipMeta {
    pub grade: Grade,
    pub evidence: Evidence,
    /// For example `N:1`.
    pub cardinality: String,
    pub verified: Verified,
    pub decided_by: DecidedBy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Protocol step name materialising this join, when one has been recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialised_step: Option<String>,
    /// Join kind recorded for this relationship (`left`, `inner`, `right`, `full`, `semi`, `anti`, `cross`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_kind: Option<String>,
    /// Column prefix applied to right-hand columns in the materialised join step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// Upstream pre-join key-cleaning step name on the left (`from`) table, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_clean_step: Option<String>,
    /// Upstream pre-join key-cleaning step name on the right (`to`) table, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_clean_step: Option<String>,
    /// Pre-join key cleaning rules (symmetric normalisation, value maps, and exclusions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_cleaning: Option<KeyCleaning>,
    /// Keys Brightfield does not type, carried through a read and write unchanged.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

/// A source file the discovery pass left out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedSource {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelMeta {
    pub generator: String,
    /// The discovery pass that wrote the model, such as `sample` or `full`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<String>,
    /// How the columns were typed, kept as dovetail wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typing: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rows: Option<u64>,
    /// Dropped relationships live here, not in `relationships`, so the core
    /// document only asserts joins the model holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<Relationship>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_sources: Vec<SkippedSource>,
    /// Keys Brightfield does not type, carried through a read and write unchanged.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}
