//! Join quality profiling, in-process fuzzy key suggestions, and diagnostic
//! sub-grid SQL over DuckDB connections.
//!
//! Computes exact match/unmatched/NULL counts, matched-row fan-out ratios,
//! observed cardinality, unmatched key distributions with fuzzy target
//! suggestions, and normalisation recovery counts without mutating any table on
//! the connection.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use duckdb::{AccessMode, Config, Connection};

use crate::preview::JoinStorageFamily;

/// Default maximum entries returned per key list in [`JoinProfile`].
pub const DEFAULT_TOP_KEY_LIMIT: usize = 50;

/// Maximum right-side keys scored for a near spelling, unmatched ones first. The
/// word rule behind [`KeySuggestion::one_click`] reads past this cap
/// (`one_click_reads_right_keys_past_the_near_spelling_cap`).
pub const FUZZY_RIGHT_CANDIDATE_CAP: usize = 500;

/// Minimum similarity score required for a fuzzy target suggestion.
pub const FUZZY_SUGGESTION_THRESHOLD: f64 = 0.72;

/// Maximum fuzzy target suggestions attached to one unmatched left key.
pub const MAX_FUZZY_SUGGESTIONS: usize = 3;

/// DuckDB join kinds supported by Brightfield's Join Profile workbench.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JoinKind {
    Left,
    Inner,
    Right,
    Full,
    Semi,
    Anti,
    Cross,
}

impl JoinKind {
    /// All seven join kinds in UI order.
    pub const ALL: [Self; 7] = [
        Self::Left,
        Self::Inner,
        Self::Right,
        Self::Full,
        Self::Semi,
        Self::Anti,
        Self::Cross,
    ];

    /// Parse a join kind keyword (case-insensitive).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "left" | "left outer" => Some(Self::Left),
            "inner" => Some(Self::Inner),
            "right" | "right outer" => Some(Self::Right),
            "full" | "full outer" => Some(Self::Full),
            "semi" | "left semi" => Some(Self::Semi),
            "anti" | "left anti" => Some(Self::Anti),
            "cross" => Some(Self::Cross),
            _ => None,
        }
    }

    /// Canonical lowercase identifier used in headers and metadata.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Inner => "inner",
            Self::Right => "right",
            Self::Full => "full",
            Self::Semi => "semi",
            Self::Anti => "anti",
            Self::Cross => "cross",
        }
    }

    /// SQL join keyword phrase.
    #[must_use]
    pub const fn sql_keyword(self) -> &'static str {
        match self {
            Self::Left => "LEFT JOIN",
            Self::Inner => "INNER JOIN",
            Self::Right => "RIGHT JOIN",
            Self::Full => "FULL OUTER JOIN",
            Self::Semi => "SEMI JOIN",
            Self::Anti => "ANTI JOIN",
            Self::Cross => "CROSS JOIN",
        }
    }

    /// Short title-case label for UI controls.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Inner => "Inner",
            Self::Right => "Right",
            Self::Full => "Full",
            Self::Semi => "Semi",
            Self::Anti => "Anti",
            Self::Cross => "Cross",
        }
    }

    /// Whether the join output carries columns from the right table.
    #[must_use]
    pub const fn includes_right_columns(self) -> bool {
        !matches!(self, Self::Semi | Self::Anti)
    }

    /// Whether the join requires equality clauses or a custom `ON` condition.
    #[must_use]
    pub const fn needs_keys(self) -> bool {
        !matches!(self, Self::Cross)
    }
}

/// One equality join clause pairing a left column with a right column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinClause {
    pub left_column: String,
    pub right_column: String,
}

impl JoinClause {
    /// Construct a new equality clause.
    #[must_use]
    pub fn new(left_column: impl Into<String>, right_column: impl Into<String>) -> Self {
        Self {
            left_column: left_column.into(),
            right_column: right_column.into(),
        }
    }
}

/// Symmetric key-normalisation flags evaluated on both sides of a join.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct JoinNormaliseFlags {
    pub trim_spaces: bool,
    pub ignore_case: bool,
    pub strip_accents: bool,
    pub ignore_whitespace: bool,
}

impl JoinNormaliseFlags {
    /// Whether any symmetric normalisation flag is active.
    #[must_use]
    pub const fn any(&self) -> bool {
        self.trim_spaces || self.ignore_case || self.strip_accents || self.ignore_whitespace
    }

    /// Whether no symmetric normalisation flag is active.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        !self.any()
    }
}

/// One pre-join value mapping on a single column (`from` -> `to`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinKeyMapping {
    pub column: String,
    pub from: String,
    pub to: String,
}

/// Pre-join key cleaning rules applied in fixed SQL evaluation order:
/// NULL-safe row exclusions filter raw (pre-map) source values first, then
/// per-side value maps rewrite display values, then symmetric normalisation
/// transforms the match keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JoinCleaningSpec {
    pub normalise: JoinNormaliseFlags,
    pub left_mappings: Vec<JoinKeyMapping>,
    pub right_mappings: Vec<JoinKeyMapping>,
    pub left_exclude_values: BTreeMap<String, Vec<String>>,
    pub right_exclude_values: BTreeMap<String, Vec<String>>,
    pub left_exclude_nulls: bool,
    pub right_exclude_nulls: bool,
}

impl JoinCleaningSpec {
    /// Whether no cleaning rules are configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.needs_left_clean() && !self.needs_right_clean()
    }

    /// Whether the left table requires pre-join cleaning.
    #[must_use]
    pub fn needs_left_clean(&self) -> bool {
        self.normalise.any()
            || !self.left_mappings.is_empty()
            || self.left_exclude_values.values().any(|v| !v.is_empty())
            || self.left_exclude_nulls
    }

    /// Whether the right table requires pre-join cleaning.
    #[must_use]
    pub fn needs_right_clean(&self) -> bool {
        self.normalise.any()
            || !self.right_mappings.is_empty()
            || self.right_exclude_values.values().any(|v| !v.is_empty())
            || self.right_exclude_nulls
    }

    /// Count of individual active fixes (normalise flags, mappings, exclusions).
    #[must_use]
    pub fn fix_count(&self) -> usize {
        let chips = usize::from(self.normalise.trim_spaces)
            + usize::from(self.normalise.ignore_case)
            + usize::from(self.normalise.strip_accents)
            + usize::from(self.normalise.ignore_whitespace);
        let maps = self.left_mappings.len() + self.right_mappings.len();
        let left_ex: usize = self.left_exclude_values.values().map(Vec::len).sum();
        let right_ex: usize = self.right_exclude_values.values().map(Vec::len).sum();
        let nulls = usize::from(self.left_exclude_nulls) + usize::from(self.right_exclude_nulls);
        chips + maps + left_ex + right_ex + nulls
    }
}

/// Inputs to [`compute_join_profile_on_conn`], [`compute_join_profile_in_db`],
/// and [`diagnostic_subgrid_query`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinProfileRequest {
    pub left_table: String,
    pub right_table: String,
    pub kind: JoinKind,
    pub clauses: Vec<JoinClause>,
    pub custom_condition: Option<String>,
    pub cleaning: JoinCleaningSpec,
    /// Maximum entries per key list (`0` uses [`DEFAULT_TOP_KEY_LIMIT`]).
    pub top_limit: usize,
}

impl JoinProfileRequest {
    /// Construct a standard equality-join profile request with default cleaning
    /// and [`DEFAULT_TOP_KEY_LIMIT`].
    #[must_use]
    pub fn new(
        left_table: impl Into<String>,
        right_table: impl Into<String>,
        kind: JoinKind,
        clauses: Vec<JoinClause>,
    ) -> Self {
        Self {
            left_table: left_table.into(),
            right_table: right_table.into(),
            kind,
            clauses,
            custom_condition: None,
            cleaning: JoinCleaningSpec::default(),
            top_limit: DEFAULT_TOP_KEY_LIMIT,
        }
    }

    fn effective_top_limit(&self) -> usize {
        if self.top_limit == 0 {
            DEFAULT_TOP_KEY_LIMIT
        } else {
            self.top_limit
        }
    }

    fn active_custom_condition(&self) -> Option<&str> {
        if self.kind == JoinKind::Cross {
            return None;
        }
        self.custom_condition
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

/// Observed key cardinality across the two sides of a join.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservedCardinality {
    OneToOne,
    ManyToOne,
    OneToMany,
    ManyToMany,
    Cross,
}

impl ObservedCardinality {
    /// Short display label (`1:1`, `N:1`, `1:N`, `N:M`, `Cross`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::OneToOne => "1:1",
            Self::ManyToOne => "N:1",
            Self::OneToMany => "1:N",
            Self::ManyToMany => "N:M",
            Self::Cross => "Cross",
        }
    }

    const fn from_sides(left_many: bool, right_many: bool) -> Self {
        match (left_many, right_many) {
            (false, false) => Self::OneToOne,
            (true, false) => Self::ManyToOne,
            (false, true) => Self::OneToMany,
            (true, true) => Self::ManyToMany,
        }
    }
}

/// Provenance of a computed [`JoinProfile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileScope {
    DraftPreview,
    VerifiedFullData,
}

impl ProfileScope {
    /// Short display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::DraftPreview => "Draft preview",
            Self::VerifiedFullData => "Verified on full data",
        }
    }
}

/// One ranked fuzzy target suggestion for an unmatched left key value.
#[derive(Debug, Clone, PartialEq)]
pub struct KeySuggestion {
    pub target: String,
    pub score: f64,
    /// Whether the workbench may offer the target in one click. That takes the
    /// best word match for the unmatched key: the target's words begin it, in
    /// order, with a word that has a letter in it the same in full. A near
    /// spelling is `false` whatever its score, and so is a word match that
    /// ties with a different one
    /// (`keys_that_fit_an_abbreviation_equally_well_wait_behind_choose`).
    pub one_click: bool,
}

/// One distinct non-NULL unmatched key value and its row count.
#[derive(Debug, Clone, PartialEq)]
pub struct UnmatchedKeyEntry {
    pub display_value: String,
    pub key_values: Vec<String>,
    pub row_count: u64,
    pub suggestions: Vec<KeySuggestion>,
}

/// One distinct non-NULL matched key value with per-side and output counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedKeyEntry {
    pub display_value: String,
    pub key_values: Vec<String>,
    pub left_rows: u64,
    pub right_rows: u64,
    pub output_rows: u64,
}

/// One duplicated key value causing row multiplication on the join.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateKeyEntry {
    pub display_value: String,
    pub key_values: Vec<String>,
    pub multiplicity: u64,
    pub other_side_rows: u64,
    pub extra_rows: u64,
}

/// Complete quality profile of a join over two tables.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinProfile {
    pub kind: JoinKind,
    pub scope: ProfileScope,
    pub cardinality: ObservedCardinality,
    pub left_total_rows: u64,
    pub left_matched_rows: u64,
    pub left_unmatched_rows: u64,
    pub left_null_key_rows: u64,
    pub right_total_rows: u64,
    pub right_matched_rows: u64,
    pub right_unmatched_rows: u64,
    pub right_null_key_rows: u64,
    pub matched_output_rows: u64,
    pub output_rows: u64,
    pub left_extra_rows: u64,
    pub right_extra_rows: u64,
    pub matched_fanout_ratio: f64,
    pub left_duplicate_keys: u64,
    pub right_duplicate_keys: u64,
    pub left_unmatched_distinct: u64,
    pub right_unmatched_distinct: u64,
    pub left_unmatched: Vec<UnmatchedKeyEntry>,
    pub right_unmatched: Vec<UnmatchedKeyEntry>,
    pub matched_keys: Vec<MatchedKeyEntry>,
    pub top_duplicate_keys: Vec<DuplicateKeyEntry>,
    pub normalise_recovery_rows: u64,
    pub is_custom_condition: bool,
}

impl JoinProfile {
    /// Whether this join exhibits row multiplication on the active side for `kind`.
    #[must_use]
    pub const fn has_fanout_warning(&self, kind: JoinKind) -> bool {
        match kind {
            JoinKind::Left | JoinKind::Inner | JoinKind::Full => self.left_extra_rows > 0,
            JoinKind::Right => self.right_extra_rows > 0,
            JoinKind::Semi | JoinKind::Anti | JoinKind::Cross => false,
        }
    }

    /// Extra output rows introduced by key duplication on `kind`.
    #[must_use]
    pub const fn extra_rows_for(&self, kind: JoinKind) -> u64 {
        match kind {
            JoinKind::Left | JoinKind::Inner | JoinKind::Full => self.left_extra_rows,
            JoinKind::Right => self.right_extra_rows,
            JoinKind::Semi | JoinKind::Anti | JoinKind::Cross => 0,
        }
    }

    /// Percentage of left rows that matched (`0.0..=100.0`).
    #[must_use]
    pub fn left_match_pct(&self) -> f64 {
        if self.left_total_rows == 0 {
            0.0
        } else {
            (self.left_matched_rows as f64 / self.left_total_rows as f64) * 100.0
        }
    }

    /// Percentage of right rows that matched (`0.0..=100.0`).
    #[must_use]
    pub fn right_match_pct(&self) -> f64 {
        if self.right_total_rows == 0 {
            0.0
        } else {
            (self.right_matched_rows as f64 / self.right_total_rows as f64) * 100.0
        }
    }

    /// Whether the profile has an unresolved fan-out or unmatched-row warning.
    #[must_use]
    pub const fn has_warnings(&self) -> bool {
        if self.has_fanout_warning(self.kind) {
            return true;
        }
        match self.kind {
            JoinKind::Left | JoinKind::Inner | JoinKind::Semi => self.left_unmatched_rows > 0,
            JoinKind::Right => self.right_unmatched_rows > 0,
            JoinKind::Full => self.left_unmatched_rows > 0 || self.right_unmatched_rows > 0,
            JoinKind::Anti | JoinKind::Cross => false,
        }
    }
}

/// Grid tabs offered above a joined table's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JoinGridTab {
    All,
    Matched,
    LeftUnmatched,
    RightUnmatched,
    DuplicateKeys,
}

/// How a [`JoinGridTab`] behaves for a given [`JoinKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TabMode {
    SurvivingSlice,
    ReadOnlySubGrid,
    Hidden,
}

/// Return the display/execution mode of `tab` under `kind`.
#[must_use]
pub const fn tab_mode(kind: JoinKind, tab: JoinGridTab) -> TabMode {
    match (kind, tab) {
        (_, JoinGridTab::All) => TabMode::SurvivingSlice,
        (JoinKind::Cross, _) => TabMode::Hidden,
        (
            JoinKind::Left | JoinKind::Inner | JoinKind::Right | JoinKind::Full | JoinKind::Semi,
            JoinGridTab::Matched,
        ) => TabMode::SurvivingSlice,
        (JoinKind::Anti, JoinGridTab::Matched) => TabMode::ReadOnlySubGrid,
        (JoinKind::Left | JoinKind::Full | JoinKind::Anti, JoinGridTab::LeftUnmatched) => {
            TabMode::SurvivingSlice
        }
        (JoinKind::Inner | JoinKind::Right | JoinKind::Semi, JoinGridTab::LeftUnmatched) => {
            TabMode::ReadOnlySubGrid
        }
        (JoinKind::Right | JoinKind::Full, JoinGridTab::RightUnmatched) => TabMode::SurvivingSlice,
        (
            JoinKind::Left | JoinKind::Inner | JoinKind::Semi | JoinKind::Anti,
            JoinGridTab::RightUnmatched,
        ) => TabMode::ReadOnlySubGrid,
        (
            JoinKind::Left | JoinKind::Inner | JoinKind::Right | JoinKind::Full,
            JoinGridTab::DuplicateKeys,
        ) => TabMode::ReadOnlySubGrid,
        (JoinKind::Semi | JoinKind::Anti, JoinGridTab::DuplicateKeys) => TabMode::Hidden,
    }
}

/// Source table read by a [`TabMode::ReadOnlySubGrid`] tab, or `None` when
/// `tab` is not a read-only sub-grid for `req.kind`.
#[must_use]
pub fn diagnostic_subgrid_source_table(req: &JoinProfileRequest, tab: JoinGridTab) -> Option<&str> {
    if tab_mode(req.kind, tab) != TabMode::ReadOnlySubGrid {
        return None;
    }
    match tab {
        JoinGridTab::Matched | JoinGridTab::LeftUnmatched => Some(req.left_table.as_str()),
        JoinGridTab::RightUnmatched => Some(req.right_table.as_str()),
        JoinGridTab::DuplicateKeys => match req.kind {
            JoinKind::Right => Some(req.left_table.as_str()),
            JoinKind::Left | JoinKind::Inner | JoinKind::Full => Some(req.right_table.as_str()),
            JoinKind::Semi | JoinKind::Anti | JoinKind::Cross => None,
        },
        JoinGridTab::All => None,
    }
}

/// Quote a DuckDB SQL identifier (`"` -> `""`).
fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Quote a DuckDB SQL string literal (`'` -> `''`).
fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Wrap `base_expr` in enabled symmetric normalisation functions in fixed order:
/// `CAST(... AS VARCHAR)` -> `trim` -> `lower` -> `strip_accents` ->
/// `regexp_replace(..., '\s+', '', 'g')`.
#[must_use]
pub fn normalised_key_expr(base_expr: &str, flags: JoinNormaliseFlags) -> String {
    if !flags.any() {
        return base_expr.to_string();
    }
    let mut expr = format!("CAST({base_expr} AS VARCHAR)");
    if flags.trim_spaces {
        expr = format!("trim({expr})");
    }
    if flags.ignore_case {
        expr = format!("lower({expr})");
    }
    if flags.strip_accents {
        expr = format!("strip_accents({expr})");
    }
    if flags.ignore_whitespace {
        expr = format!("regexp_replace({expr}, '\\s+', '', 'g')");
    }
    expr
}

/// Build `CASE "<col>" WHEN '<from>' THEN '<to>' ... ELSE "<col>" END` for
/// mappings targeting `column` (case-insensitive) when `mappings` contains at
/// least one matching entry.
fn value_map_case_expr(column: &str, mappings: &[JoinKeyMapping]) -> Option<String> {
    let matched: Vec<&JoinKeyMapping> = mappings
        .iter()
        .filter(|m| m.column.eq_ignore_ascii_case(column))
        .collect();
    if matched.is_empty() {
        return None;
    }
    let qcol = quote_ident(column);
    let mut sql = format!("CASE {qcol}");
    for m in matched {
        sql.push_str(&format!(
            " WHEN {} THEN {}",
            quote_literal(&m.from),
            quote_literal(&m.to)
        ));
    }
    sql.push_str(&format!(" ELSE {qcol} END"));
    Some(sql)
}

/// Deduplicate column names case-insensitively while preserving first-seen order.
fn unique_columns<'a>(cols: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for col in cols {
        if seen.insert(col.to_ascii_lowercase()) {
            out.push(col.to_string());
        }
    }
    out
}

/// Build the optional `WHERE ...` clause for one side's row exclusions.
/// Non-NULL value exclusions preserve NULL-key rows unless `exclude_nulls` is
/// enabled (`cleaning_evaluation_order_maps_before_normalise_and_preserves_nulls`).
fn build_exclusion_where(
    key_columns: &[String],
    exclude_values: &BTreeMap<String, Vec<String>>,
    exclude_nulls: bool,
) -> String {
    let mut predicates: Vec<(String, bool)> = Vec::new();
    if exclude_nulls {
        for col in unique_columns(key_columns.iter().map(String::as_str)) {
            predicates.push((format!("{} IS NOT NULL", quote_ident(&col)), false));
        }
    }
    for (col, values) in exclude_values {
        if values.is_empty() {
            continue;
        }
        let qcol = quote_ident(col);
        let literals = values
            .iter()
            .map(|v| quote_literal(v))
            .collect::<Vec<_>>()
            .join(", ");
        if exclude_nulls {
            predicates.push((format!("{qcol} NOT IN ({literals})"), false));
        } else {
            predicates.push((
                format!("{qcol} IS NULL OR {qcol} NOT IN ({literals})"),
                true,
            ));
        }
    }
    if predicates.is_empty() {
        String::new()
    } else if predicates.len() == 1 {
        format!(" WHERE {}", predicates[0].0)
    } else {
        let joined = predicates
            .into_iter()
            .map(|(expr, wrap)| if wrap { format!("({expr})") } else { expr })
            .collect::<Vec<_>>()
            .join(" AND ");
        format!(" WHERE {joined}")
    }
}

/// Build a full-column cleaned CTE body (`SELECT * [REPLACE (...)] [, helper cols] FROM ... [WHERE ...]`)
/// used by custom-condition profiles, cross profiles, and diagnostic sub-grids.
struct FullSideCte<'a> {
    table: &'a str,
    key_columns: &'a [String],
    mappings: &'a [JoinKeyMapping],
    exclude_values: &'a BTreeMap<String, Vec<String>>,
    exclude_nulls: bool,
    normalise: JoinNormaliseFlags,
    emit_helper_keys: bool,
}

fn build_full_side_cte(spec: &FullSideCte<'_>) -> String {
    let mut mapped_order: Vec<String> = Vec::new();
    for col in spec.key_columns {
        if spec
            .mappings
            .iter()
            .any(|m| m.column.eq_ignore_ascii_case(col))
            && !mapped_order.iter().any(|c| c.eq_ignore_ascii_case(col))
        {
            mapped_order.push(col.clone());
        }
    }
    for m in spec.mappings {
        if !mapped_order
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&m.column))
        {
            mapped_order.push(m.column.clone());
        }
    }

    let mut replace_items = Vec::new();
    let mut mapped_exprs: BTreeMap<String, String> = BTreeMap::new();
    for col in &mapped_order {
        if let Some(case_expr) = value_map_case_expr(col, spec.mappings) {
            replace_items.push(format!("{case_expr} AS {}", quote_ident(col)));
            mapped_exprs.insert(col.to_ascii_lowercase(), case_expr);
        }
    }

    let mut select = if replace_items.is_empty() {
        "SELECT *".to_string()
    } else {
        format!("SELECT * REPLACE ({})", replace_items.join(", "))
    };

    if spec.emit_helper_keys && spec.normalise.any() {
        for (idx, col) in spec.key_columns.iter().enumerate() {
            let base = mapped_exprs
                .get(&col.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| quote_ident(col));
            let norm = normalised_key_expr(&base, spec.normalise);
            select.push_str(&format!(", {norm} AS \"__bf_jk_{idx}\""));
        }
    }

    let where_clause =
        build_exclusion_where(spec.key_columns, spec.exclude_values, spec.exclude_nulls);
    format!("{select} FROM {}{where_clause}", quote_ident(spec.table))
}

/// Build the cleaned CTE body for equality-join profiling, projecting the
/// clause join keys (`__bf_jk_i`) and display values (`__bf_disp_i`).
fn build_key_side_cte(
    table: &str,
    key_columns: &[String],
    mappings: &[JoinKeyMapping],
    exclude_values: &BTreeMap<String, Vec<String>>,
    exclude_nulls: bool,
    normalise: JoinNormaliseFlags,
) -> String {
    let mut projections = Vec::with_capacity(key_columns.len() * 2);
    for (idx, col) in key_columns.iter().enumerate() {
        let base = value_map_case_expr(col, mappings).unwrap_or_else(|| quote_ident(col));
        let key_expr = normalised_key_expr(&base, normalise);
        projections.push(format!("{key_expr} AS \"__bf_jk_{idx}\""));
        projections.push(format!("CAST({base} AS VARCHAR) AS \"__bf_disp_{idx}\""));
    }
    let where_clause = build_exclusion_where(key_columns, exclude_values, exclude_nulls);
    format!(
        "SELECT {} FROM {}{where_clause}",
        projections.join(", "),
        quote_ident(table)
    )
}

fn non_null_predicate(prefix: &str, arity: usize) -> String {
    (0..arity)
        .map(|i| format!("{prefix}\"__bf_jk_{i}\" IS NOT NULL"))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn any_null_predicate(prefix: &str, arity: usize) -> String {
    (0..arity)
        .map(|i| format!("{prefix}\"__bf_jk_{i}\" IS NULL"))
        .collect::<Vec<_>>()
        .join(" OR ")
}

fn jk_cols(prefix: &str, arity: usize) -> String {
    (0..arity)
        .map(|i| format!("{prefix}\"__bf_jk_{i}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

fn disp_cols(prefix: &str, arity: usize) -> String {
    (0..arity)
        .map(|i| format!("{prefix}\"__bf_disp_{i}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

fn min_disp_cols(arity: usize) -> String {
    (0..arity)
        .map(|i| format!("MIN(\"__bf_disp_{i}\") AS \"__bf_d_{i}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

fn d_cols(prefix: &str, arity: usize) -> String {
    (0..arity)
        .map(|i| format!("{prefix}\"__bf_d_{i}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

fn join_on_jk(left_alias: &str, right_alias: &str, arity: usize) -> String {
    (0..arity)
        .map(|i| format!("{left_alias}.\"__bf_jk_{i}\" = {right_alias}.\"__bf_jk_{i}\""))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn i64_to_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn i128_to_u64(v: i128) -> u64 {
    if v <= 0 {
        0
    } else {
        u64::try_from(v).unwrap_or(u64::MAX)
    }
}

fn compute_output_rows(
    kind: JoinKind,
    matched_output: u64,
    left_matched: u64,
    left_unmatched: u64,
    right_unmatched: u64,
    left_total: u64,
    right_total: u64,
) -> u64 {
    match kind {
        JoinKind::Left => matched_output.saturating_add(left_unmatched),
        JoinKind::Inner => matched_output,
        JoinKind::Right => matched_output.saturating_add(right_unmatched),
        JoinKind::Full => matched_output
            .saturating_add(left_unmatched)
            .saturating_add(right_unmatched),
        JoinKind::Semi => left_matched,
        JoinKind::Anti => left_unmatched,
        JoinKind::Cross => left_total.saturating_mul(right_total),
    }
}

fn compute_fanout_ratio(
    kind: JoinKind,
    matched_output: u64,
    left_matched: u64,
    right_matched: u64,
) -> f64 {
    match kind {
        JoinKind::Left | JoinKind::Inner | JoinKind::Full => {
            if left_matched > 0 {
                matched_output as f64 / left_matched as f64
            } else {
                1.0
            }
        }
        JoinKind::Right => {
            if right_matched > 0 {
                matched_output as f64 / right_matched as f64
            } else {
                1.0
            }
        }
        JoinKind::Semi | JoinKind::Anti | JoinKind::Cross => 1.0,
    }
}

/// Compute a [`JoinProfile`] on an already-open DuckDB connection without
/// mutating any table.
///
/// # Errors
///
/// Returns an error string when no join clauses or custom condition are
/// provided for a non-`Cross` join, or when DuckDB fails to execute the
/// profiling queries.
pub fn compute_join_profile_on_conn(
    conn: &Connection,
    req: &JoinProfileRequest,
    scope: ProfileScope,
) -> Result<JoinProfile, String> {
    compute_join_profile_on_conn_stoppable(conn, req, scope, &crate::PreviewStop::default())
}

/// Like [`compute_join_profile_on_conn`], aborting promptly between queries when
/// `stop` has been tripped.
///
/// # Errors
///
/// Returns an error string when `stop` is tripped, when no join clauses or
/// custom condition are provided for a non-`Cross` join, or when DuckDB fails
/// to execute the profiling queries.
pub fn compute_join_profile_on_conn_stoppable(
    conn: &Connection,
    req: &JoinProfileRequest,
    scope: ProfileScope,
    stop: &crate::PreviewStop,
) -> Result<JoinProfile, String> {
    if stop.is_stopped() {
        return Err("join profile cancelled".to_owned());
    }
    let result = if req.kind == JoinKind::Cross {
        compute_cross_profile(conn, req, scope)
    } else if let Some(cond) = req.active_custom_condition() {
        compute_custom_condition_profile(conn, req, cond, scope)
    } else if req.clauses.is_empty() {
        Err("join profile requires at least one equality clause or a custom condition".to_owned())
    } else {
        compute_equality_profile(conn, req, scope, stop)
    };
    result.map_err(|raw| {
        if stop.is_stopped() {
            raw
        } else {
            explain_join_error(conn, req, &raw)
        }
    })
}

/// Reword a DuckDB error from a join profile or diagnostic sub-grid query for
/// the person who drew the join.
///
/// When the two sides of an equality clause hold values that cannot be
/// compared, the message names both columns, what each contains and one value
/// that does not fit
/// (`incompatible_join_keys_are_explained_without_internal_names`). Any other
/// error keeps DuckDB's own reason, with the `__bf_*` names this module makes
/// up replaced by the tables and columns they stand for.
#[must_use]
pub fn explain_join_error(conn: &Connection, req: &JoinProfileRequest, raw: &str) -> String {
    let may_be_types = raw.contains("Conversion Error") || raw.contains("Binder Error");
    if may_be_types && req.kind != JoinKind::Cross && req.active_custom_condition().is_none() {
        if let Some(message) = explain_key_type_mismatch(conn, req) {
            return message;
        }
    }
    replace_internal_names(req, raw)
}

/// The message for the first equality clause whose two sides cannot be
/// compared, or `None` when it finds no such clause.
fn explain_key_type_mismatch(conn: &Connection, req: &JoinProfileRequest) -> Option<String> {
    let left_cols: Vec<String> = req.clauses.iter().map(|c| c.left_column.clone()).collect();
    let right_cols: Vec<String> = req.clauses.iter().map(|c| c.right_column.clone()).collect();
    let cleaning = &req.cleaning;
    let left_cte = build_key_side_cte(
        &req.left_table,
        &left_cols,
        &cleaning.left_mappings,
        &cleaning.left_exclude_values,
        cleaning.left_exclude_nulls,
        cleaning.normalise,
    );
    let right_cte = build_key_side_cte(
        &req.right_table,
        &right_cols,
        &cleaning.right_mappings,
        &cleaning.right_exclude_values,
        cleaning.right_exclude_nulls,
        cleaning.normalise,
    );
    let left_types = describe_query_columns(conn, &left_cte).ok()?;
    let right_types = describe_query_columns(conn, &right_cte).ok()?;

    for (idx, clause) in req.clauses.iter().enumerate() {
        // Each key is projected beside its display value, so clause `idx`'s
        // key is column `2 * idx`.
        let left_ty = left_types.get(idx * 2)?.1.as_str();
        let right_ty = right_types.get(idx * 2)?.1.as_str();
        let left_text = JoinStorageFamily::from_duckdb_type(left_ty) == JoinStorageFamily::Text;
        let right_text = JoinStorageFamily::from_duckdb_type(right_ty) == JoinStorageFamily::Text;

        let mut left_holds = key_contents(left_ty);
        let mut right_holds = key_contents(right_ty);
        let remedy = match (left_text, right_text) {
            (true, true) => continue,
            (true, false) | (false, true) => {
                // DuckDB casts the text side to the other side's type.
                let (text_cte, other_ty, holds) = if left_text {
                    (&left_cte, right_ty, &mut left_holds)
                } else {
                    (&right_cte, left_ty, &mut right_holds)
                };
                let Some(sample) = value_that_does_not_cast(conn, text_cte, idx, other_ty) else {
                    continue;
                };
                holds.push_str(&format!(" such as '{}'", short_sample(&sample)));
                "Choose two columns that hold the same kind of value, or turn on Trim spaces to \
                 compare them as text."
            }
            (false, false) => {
                if keys_compare(conn, &left_cte, &right_cte, idx) {
                    continue;
                }
                "Choose two columns that hold the same kind of value."
            }
        };
        return Some(format!(
            "Cannot join these columns: `{}.{}` contains {left_holds}, but `{}.{}` contains \
             {right_holds}. {remedy}",
            req.left_table, clause.left_column, req.right_table, clause.right_column,
        ));
    }
    None
}

/// Whether DuckDB can compare one value of clause `idx`'s key from each side.
/// It accepts some pairs of types when it plans the query and refuses them
/// only once it has a value to convert, so this reads one from each side.
fn keys_compare(conn: &Connection, left_cte: &str, right_cte: &str, idx: usize) -> bool {
    let one = |cte: &str| {
        format!(
            "(SELECT \"__bf_jk_{idx}\" FROM ({cte}) WHERE \"__bf_jk_{idx}\" IS NOT NULL LIMIT 1)"
        )
    };
    let (left, right) = (one(left_cte), one(right_cte));
    // A side that fails alone, such as on a value mapping its column cannot
    // hold, has another fault than the pair of types.
    let readable = |side: &str| {
        conn.query_row(&format!("SELECT {side} IS NULL"), [], |r| {
            r.get::<_, bool>(0)
        })
        .is_ok()
    };
    if !readable(&left) || !readable(&right) {
        return true;
    }
    let sql = format!("SELECT {left} = {right}");
    match conn.query_row(&sql, [], |r| r.get::<_, Option<bool>>(0)) {
        Ok(_) => true,
        Err(e) => {
            let e = e.to_string();
            !(e.contains("Conversion Error") || e.contains("Binder Error"))
        }
    }
}

/// The first value, in text order, of clause `idx`'s key in `side_cte` that
/// does not convert to `target_ty`.
fn value_that_does_not_cast(
    conn: &Connection,
    side_cte: &str,
    idx: usize,
    target_ty: &str,
) -> Option<String> {
    let sql = format!(
        "SELECT MIN(\"__bf_disp_{idx}\") FROM ({side_cte}) \
         WHERE \"__bf_jk_{idx}\" IS NOT NULL \
           AND TRY_CAST(\"__bf_jk_{idx}\" AS {target_ty}) IS NULL"
    );
    conn.query_row(&sql, [], |r| r.get::<_, Option<String>>(0))
        .ok()
        .flatten()
}

/// What a column of DuckDB type `ty` contains, in plain words.
fn key_contents(ty: &str) -> String {
    match JoinStorageFamily::from_duckdb_type(ty) {
        JoinStorageFamily::Text => "text".to_owned(),
        JoinStorageFamily::Integer => "whole numbers".to_owned(),
        JoinStorageFamily::Numeric => "numbers".to_owned(),
        JoinStorageFamily::Date => "dates".to_owned(),
        JoinStorageFamily::Timestamp | JoinStorageFamily::TimestampTz => {
            "dates with times".to_owned()
        }
        JoinStorageFamily::Time | JoinStorageFamily::TimeTz => "times of day".to_owned(),
        JoinStorageFamily::Uuid => "unique identifiers (UUID)".to_owned(),
        JoinStorageFamily::Unsupported if ty.eq_ignore_ascii_case("BOOLEAN") => {
            "true or false values".to_owned()
        }
        JoinStorageFamily::Unsupported => format!("{ty} values"),
    }
}

/// `value` on one line and cut to a length a notice can hold.
fn short_sample(value: &str) -> String {
    const MAX_CHARS: usize = 40;
    let one_line = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= MAX_CHARS {
        return one_line;
    }
    let mut cut: String = one_line.chars().take(MAX_CHARS).collect();
    cut.push('\u{2026}');
    cut
}

/// Replace every `__bf_*` name in `raw` with the table or column it stands
/// for, and drop DuckDB's excerpt of the generated SQL. An error naming none
/// of them is returned as it is.
fn replace_internal_names(req: &JoinProfileRequest, raw: &str) -> String {
    const MARK: &str = "__bf_";
    if !raw.contains(MARK) {
        return raw.to_owned();
    }
    let reason = raw.split("\nLINE ").next().unwrap_or(raw).trim_end();
    // The read-only attachment's name qualifies a table and says nothing more.
    let reason = reason.replace("__bf_ro.", "");
    let mut out = String::with_capacity(reason.len());
    let mut rest = reason.as_str();
    while let Some(at) = rest.find(MARK) {
        out.push_str(&rest[..at]);
        let tail = &rest[at + MARK.len()..];
        let end = tail
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(tail.len());
        out.push_str(&visible_name(req, &tail[..end]));
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// What the generated name `__bf_<suffix>` stands for on screen.
fn visible_name(req: &JoinProfileRequest, suffix: &str) -> String {
    let clause = ["jk_", "disp_", "d_", "n_"]
        .iter()
        .find_map(|prefix| suffix.strip_prefix(prefix))
        .and_then(|idx| idx.parse::<usize>().ok())
        .and_then(|idx| req.clauses.get(idx));
    if let Some(c) = clause {
        return format!(
            "{}.{} = {}.{}",
            req.left_table, c.left_column, req.right_table, c.right_column
        );
    }
    match suffix {
        "l" | "l_nn" | "lg" => req.left_table.clone(),
        "r" | "r_nn" | "rg" | "rn" => req.right_table.clone(),
        _ => "this join".to_owned(),
    }
}

fn compute_cross_profile(
    conn: &Connection,
    req: &JoinProfileRequest,
    scope: ProfileScope,
) -> Result<JoinProfile, String> {
    // Committed `CROSS JOIN` steps ignore key mappings and exclusions, so
    // profile the raw tables directly to match materialised row counts.
    let lt = quote_ident(&req.left_table);
    let rt = quote_ident(&req.right_table);
    let sql =
        format!("SELECT (SELECT COUNT(*)::BIGINT FROM {lt}), (SELECT COUNT(*)::BIGINT FROM {rt})");
    let (left_total, right_total) = conn
        .query_row(&sql, [], |r| {
            Ok((i64_to_u64(r.get(0)?), i64_to_u64(r.get(1)?)))
        })
        .map_err(|e| e.to_string())?;
    let output_rows = left_total.saturating_mul(right_total);
    let left_matched = if right_total > 0 { left_total } else { 0 };
    let right_matched = if left_total > 0 { right_total } else { 0 };
    Ok(JoinProfile {
        kind: JoinKind::Cross,
        scope,
        cardinality: ObservedCardinality::Cross,
        left_total_rows: left_total,
        left_matched_rows: left_matched,
        left_unmatched_rows: left_total.saturating_sub(left_matched),
        left_null_key_rows: 0,
        right_total_rows: right_total,
        right_matched_rows: right_matched,
        right_unmatched_rows: right_total.saturating_sub(right_matched),
        right_null_key_rows: 0,
        matched_output_rows: output_rows,
        output_rows,
        left_extra_rows: 0,
        right_extra_rows: 0,
        matched_fanout_ratio: 1.0,
        left_duplicate_keys: 0,
        right_duplicate_keys: 0,
        left_unmatched_distinct: 0,
        right_unmatched_distinct: 0,
        left_unmatched: Vec::new(),
        right_unmatched: Vec::new(),
        matched_keys: Vec::new(),
        top_duplicate_keys: Vec::new(),
        normalise_recovery_rows: 0,
        is_custom_condition: false,
    })
}

fn custom_condition_aliases(req: &JoinProfileRequest) -> (String, String) {
    if req.left_table.eq_ignore_ascii_case(&req.right_table) {
        ("t".to_string(), "o".to_string())
    } else {
        (quote_ident(&req.left_table), quote_ident(&req.right_table))
    }
}

fn compute_custom_condition_profile(
    conn: &Connection,
    req: &JoinProfileRequest,
    cond: &str,
    scope: ProfileScope,
) -> Result<JoinProfile, String> {
    let left_cols: Vec<String> = req.clauses.iter().map(|c| c.left_column.clone()).collect();
    let right_cols: Vec<String> = req.clauses.iter().map(|c| c.right_column.clone()).collect();
    let left_cte = build_full_side_cte(&FullSideCte {
        table: &req.left_table,
        key_columns: &left_cols,
        mappings: &req.cleaning.left_mappings,
        exclude_values: &req.cleaning.left_exclude_values,
        exclude_nulls: req.cleaning.left_exclude_nulls,
        normalise: JoinNormaliseFlags::default(),
        emit_helper_keys: false,
    });
    let right_cte = build_full_side_cte(&FullSideCte {
        table: &req.right_table,
        key_columns: &right_cols,
        mappings: &req.cleaning.right_mappings,
        exclude_values: &req.cleaning.right_exclude_values,
        exclude_nulls: req.cleaning.right_exclude_nulls,
        normalise: JoinNormaliseFlags::default(),
        emit_helper_keys: false,
    });
    let (lt, rt) = custom_condition_aliases(req);
    let sql = format!(
        "WITH __bf_l AS ({left_cte}), __bf_r AS ({right_cte}) \
         SELECT \
           (SELECT COUNT(*)::BIGINT FROM __bf_l), \
           (SELECT COUNT(*)::BIGINT FROM __bf_l AS {lt} WHERE EXISTS (SELECT 1 FROM __bf_r AS {rt} WHERE ({cond}))), \
           (SELECT COUNT(*)::BIGINT FROM __bf_r), \
           (SELECT COUNT(*)::BIGINT FROM __bf_r AS {rt} WHERE EXISTS (SELECT 1 FROM __bf_l AS {lt} WHERE ({cond}))), \
           (SELECT COUNT(*)::HUGEINT FROM __bf_l AS {lt} INNER JOIN __bf_r AS {rt} ON ({cond}))"
    );
    let (left_total, left_matched, right_total, right_matched, matched_output) = conn
        .query_row(&sql, [], |r| {
            Ok((
                i64_to_u64(r.get(0)?),
                i64_to_u64(r.get(1)?),
                i64_to_u64(r.get(2)?),
                i64_to_u64(r.get(3)?),
                i128_to_u64(r.get(4)?),
            ))
        })
        .map_err(|e| e.to_string())?;

    let left_unmatched = left_total.saturating_sub(left_matched);
    let right_unmatched = right_total.saturating_sub(right_matched);
    let left_extra = matched_output.saturating_sub(left_matched);
    let right_extra = matched_output.saturating_sub(right_matched);
    let output_rows = compute_output_rows(
        req.kind,
        matched_output,
        left_matched,
        left_unmatched,
        right_unmatched,
        left_total,
        right_total,
    );
    let matched_fanout_ratio =
        compute_fanout_ratio(req.kind, matched_output, left_matched, right_matched);
    let cardinality = ObservedCardinality::from_sides(right_extra > 0, left_extra > 0);

    Ok(JoinProfile {
        kind: req.kind,
        scope,
        cardinality,
        left_total_rows: left_total,
        left_matched_rows: left_matched,
        left_unmatched_rows: left_unmatched,
        left_null_key_rows: 0,
        right_total_rows: right_total,
        right_matched_rows: right_matched,
        right_unmatched_rows: right_unmatched,
        right_null_key_rows: 0,
        matched_output_rows: matched_output,
        output_rows,
        left_extra_rows: left_extra,
        right_extra_rows: right_extra,
        matched_fanout_ratio,
        left_duplicate_keys: 0,
        right_duplicate_keys: 0,
        left_unmatched_distinct: 0,
        right_unmatched_distinct: 0,
        left_unmatched: Vec::new(),
        right_unmatched: Vec::new(),
        matched_keys: Vec::new(),
        top_duplicate_keys: Vec::new(),
        normalise_recovery_rows: 0,
        is_custom_condition: true,
    })
}

fn compute_equality_profile(
    conn: &Connection,
    req: &JoinProfileRequest,
    scope: ProfileScope,
    stop: &crate::PreviewStop,
) -> Result<JoinProfile, String> {
    let arity = req.clauses.len();
    let top_limit = req.effective_top_limit();
    let left_cols: Vec<String> = req.clauses.iter().map(|c| c.left_column.clone()).collect();
    let right_cols: Vec<String> = req.clauses.iter().map(|c| c.right_column.clone()).collect();

    let left_cte = build_key_side_cte(
        &req.left_table,
        &left_cols,
        &req.cleaning.left_mappings,
        &req.cleaning.left_exclude_values,
        req.cleaning.left_exclude_nulls,
        req.cleaning.normalise,
    );
    let right_cte = build_key_side_cte(
        &req.right_table,
        &right_cols,
        &req.cleaning.right_mappings,
        &req.cleaning.right_exclude_values,
        req.cleaning.right_exclude_nulls,
        req.cleaning.normalise,
    );

    let nn = non_null_predicate("", arity);
    let any_null = any_null_predicate("", arity);
    let jk = jk_cols("", arity);
    let disp = disp_cols("", arity);
    let min_disp = min_disp_cols(arity);
    let join_on = join_on_jk("l", "r", arity);

    let base_ctes = format!(
        "WITH \
         __bf_l AS ({left_cte}), \
         __bf_r AS ({right_cte}), \
         __bf_l_nn AS (SELECT * FROM __bf_l WHERE {nn}), \
         __bf_r_nn AS (SELECT * FROM __bf_r WHERE {nn}), \
         __bf_lg AS (SELECT {jk}, {min_disp}, COUNT(*)::BIGINT AS cnt FROM __bf_l_nn GROUP BY {jk}), \
         __bf_rg AS (SELECT {jk}, {min_disp}, COUNT(*)::BIGINT AS cnt FROM __bf_r_nn GROUP BY {jk})"
    );

    // 1. Batched summary counts query (O(distinct keys), never materialises N*M rows).
    let summary_sql = format!(
        "{base_ctes}, \
         __bf_m AS ( \
           SELECT \
             COALESCE(SUM(CAST(l.cnt AS HUGEINT)), 0)::HUGEINT AS lm, \
             COALESCE(SUM(CAST(r.cnt AS HUGEINT)), 0)::HUGEINT AS rm, \
             COALESCE(SUM(CAST(l.cnt AS HUGEINT) * CAST(r.cnt AS HUGEINT)), 0)::HUGEINT AS mo \
           FROM __bf_lg l INNER JOIN __bf_rg r ON {join_on} \
         ) \
         SELECT \
           (SELECT COUNT(*)::BIGINT FROM __bf_l), \
           (SELECT COUNT(*)::BIGINT FROM __bf_l WHERE {any_null}), \
           (SELECT COUNT(*)::BIGINT FROM __bf_r), \
           (SELECT COUNT(*)::BIGINT FROM __bf_r WHERE {any_null}), \
           (SELECT COUNT(*)::BIGINT FROM __bf_lg WHERE cnt > 1), \
           (SELECT COUNT(*)::BIGINT FROM __bf_rg WHERE cnt > 1), \
           (SELECT lm FROM __bf_m), \
           (SELECT rm FROM __bf_m), \
           (SELECT mo FROM __bf_m), \
           (SELECT COUNT(*)::BIGINT FROM (SELECT DISTINCT {disp} FROM __bf_l_nn l ANTI JOIN __bf_rg r ON {join_on})), \
           (SELECT COUNT(*)::BIGINT FROM (SELECT DISTINCT {disp} FROM __bf_r_nn r ANTI JOIN __bf_lg l ON {join_on}))"
    );

    let (
        left_total,
        left_nulls,
        right_total,
        right_nulls,
        left_dups,
        right_dups,
        left_matched,
        right_matched,
        matched_output,
        left_unmatched_distinct,
        right_unmatched_distinct,
    ) = conn
        .query_row(&summary_sql, [], |r| {
            Ok((
                i64_to_u64(r.get(0)?),
                i64_to_u64(r.get(1)?),
                i64_to_u64(r.get(2)?),
                i64_to_u64(r.get(3)?),
                i64_to_u64(r.get(4)?),
                i64_to_u64(r.get(5)?),
                i128_to_u64(r.get(6)?),
                i128_to_u64(r.get(7)?),
                i128_to_u64(r.get(8)?),
                i64_to_u64(r.get(9)?),
                i64_to_u64(r.get(10)?),
            ))
        })
        .map_err(|e| e.to_string())?;

    let left_unmatched_rows = left_total.saturating_sub(left_matched);
    let right_unmatched_rows = right_total.saturating_sub(right_matched);
    let left_extra = matched_output.saturating_sub(left_matched);
    let right_extra = matched_output.saturating_sub(right_matched);
    let output_rows = compute_output_rows(
        req.kind,
        matched_output,
        left_matched,
        left_unmatched_rows,
        right_unmatched_rows,
        left_total,
        right_total,
    );
    let matched_fanout_ratio =
        compute_fanout_ratio(req.kind, matched_output, left_matched, right_matched);
    let cardinality = ObservedCardinality::from_sides(
        left_dups > 0 || right_extra > 0,
        right_dups > 0 || left_extra > 0,
    );

    // 2. Right unmatched keys.
    if stop.is_stopped() {
        return Err("join profile cancelled".to_owned());
    }
    let right_unmatched = if right_unmatched_distinct > 0 {
        let right_disp_l = disp_cols("r.", arity);
        let right_unmatched_sql = format!(
            "{base_ctes} \
             SELECT {right_disp_l}, COUNT(*)::BIGINT AS cnt \
             FROM __bf_r_nn r \
             ANTI JOIN __bf_lg l ON {join_on} \
             GROUP BY {right_disp_l} \
             ORDER BY cnt DESC, {right_disp_l} ASC \
             LIMIT {top_limit}"
        );
        query_unmatched_entries(conn, &right_unmatched_sql, arity)?
    } else {
        Vec::new()
    };

    // 3. Left unmatched keys (attach in-process suggestions for single-column keys).
    if stop.is_stopped() {
        return Err("join profile cancelled".to_owned());
    }
    let left_disp_l = disp_cols("l.", arity);
    let left_unmatched = if left_unmatched_distinct > 0 {
        let left_unmatched_sql = format!(
            "{base_ctes} \
             SELECT {left_disp_l}, COUNT(*)::BIGINT AS cnt \
             FROM __bf_l_nn l \
             ANTI JOIN __bf_rg r ON {join_on} \
             GROUP BY {left_disp_l} \
             ORDER BY cnt DESC, {left_disp_l} ASC \
             LIMIT {top_limit}"
        );
        let mut entries = query_unmatched_entries(conn, &left_unmatched_sql, arity)?;
        if arity == 1 {
            // Every right key, matched or not: "Fiji region" wants the "Fiji"
            // that "Fiji" has already matched. `__bf_lg` holds one row per key,
            // so the left join adds no rows.
            let right_keys_sql = format!(
                "{base_ctes} \
                 SELECT r.\"__bf_disp_0\" \
                 FROM __bf_r_nn r LEFT JOIN __bf_lg l ON {join_on} \
                 GROUP BY r.\"__bf_disp_0\" \
                 ORDER BY bool_or(l.\"__bf_jk_0\" IS NULL) DESC, COUNT(*) DESC, \
                          r.\"__bf_disp_0\" ASC"
            );
            attach_suggestions(conn, &right_keys_sql, &mut entries, stop)?;
        }
        entries
    } else {
        Vec::new()
    };

    // 4. Top matched keys.
    if stop.is_stopped() {
        return Err("join profile cancelled".to_owned());
    }
    let left_d = d_cols("l.", arity);
    let matched_keys = if matched_output > 0 {
        let matched_sql = format!(
            "{base_ctes} \
             SELECT {left_d}, l.cnt, r.cnt, (CAST(l.cnt AS HUGEINT) * CAST(r.cnt AS HUGEINT)) AS out_rows \
             FROM __bf_lg l INNER JOIN __bf_rg r ON {join_on} \
             ORDER BY out_rows DESC, {left_d} ASC \
             LIMIT {top_limit}"
        );
        query_matched_entries(conn, &matched_sql, arity)?
    } else {
        Vec::new()
    };

    // 5. Top duplicating keys causing fan-out (empty on Semi/Anti/Cross).
    if stop.is_stopped() {
        return Err("join profile cancelled".to_owned());
    }
    let top_duplicate_keys = match req.kind {
        JoinKind::Left | JoinKind::Inner | JoinKind::Full if left_extra > 0 && right_dups > 0 => {
            let right_d = d_cols("r.", arity);
            let dup_sql = format!(
                "{base_ctes} \
                 SELECT {right_d}, r.cnt AS mult, l.cnt AS other_rows, \
                        (CAST(l.cnt AS HUGEINT) * CAST(r.cnt - 1 AS HUGEINT)) AS extra_rows \
                 FROM __bf_lg l INNER JOIN __bf_rg r ON {join_on} \
                 WHERE r.cnt > 1 \
                 ORDER BY extra_rows DESC, mult DESC, {right_d} ASC \
                 LIMIT {top_limit}"
            );
            query_duplicate_entries(conn, &dup_sql, arity)?
        }
        JoinKind::Right if right_extra > 0 && left_dups > 0 => {
            let dup_sql = format!(
                "{base_ctes} \
                 SELECT {left_d}, l.cnt AS mult, r.cnt AS other_rows, \
                        (CAST(r.cnt AS HUGEINT) * CAST(l.cnt - 1 AS HUGEINT)) AS extra_rows \
                 FROM __bf_lg l INNER JOIN __bf_rg r ON {join_on} \
                 WHERE l.cnt > 1 \
                 ORDER BY extra_rows DESC, mult DESC, {left_d} ASC \
                 LIMIT {top_limit}"
            );
            query_duplicate_entries(conn, &dup_sql, arity)?
        }
        _ => Vec::new(),
    };

    // 6. Normalisation recovery probe: only when symmetric chips are all off
    //    and non-NULL unmatched left rows exist.
    if stop.is_stopped() {
        return Err("join profile cancelled".to_owned());
    }
    let non_null_left_unmatched = left_unmatched_rows.saturating_sub(left_nulls);
    let normalise_recovery_rows = if req.cleaning.normalise.is_empty()
        && non_null_left_unmatched > 0
        && right_total > right_nulls
    {
        let norm_r_cols = (0..arity)
            .map(|i| format!("lower(trim(\"__bf_disp_{i}\")) AS \"__bf_n_{i}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let norm_on = (0..arity)
            .map(|i| format!("lower(trim(u.\"__bf_disp_{i}\")) = rn.\"__bf_n_{i}\""))
            .collect::<Vec<_>>()
            .join(" AND ");
        let probe_sql = format!(
            "{base_ctes}, \
             __bf_u AS (SELECT {left_disp_l} FROM __bf_l_nn l ANTI JOIN __bf_rg r ON {join_on}), \
             __bf_rn AS (SELECT DISTINCT {norm_r_cols} FROM __bf_r_nn) \
             SELECT COUNT(*)::BIGINT FROM __bf_u u SEMI JOIN __bf_rn rn ON {norm_on}"
        );
        let recovered: i64 = conn
            .query_row(&probe_sql, [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        i64_to_u64(recovered)
    } else {
        0
    };

    Ok(JoinProfile {
        kind: req.kind,
        scope,
        cardinality,
        left_total_rows: left_total,
        left_matched_rows: left_matched,
        left_unmatched_rows,
        left_null_key_rows: left_nulls,
        right_total_rows: right_total,
        right_matched_rows: right_matched,
        right_unmatched_rows,
        right_null_key_rows: right_nulls,
        matched_output_rows: matched_output,
        output_rows,
        left_extra_rows: left_extra,
        right_extra_rows: right_extra,
        matched_fanout_ratio,
        left_duplicate_keys: left_dups,
        right_duplicate_keys: right_dups,
        left_unmatched_distinct,
        right_unmatched_distinct,
        left_unmatched,
        right_unmatched,
        matched_keys,
        top_duplicate_keys,
        normalise_recovery_rows,
        is_custom_condition: false,
    })
}

fn read_key_values(row: &duckdb::Row<'_>, arity: usize) -> duckdb::Result<Vec<String>> {
    let mut vals = Vec::with_capacity(arity);
    for i in 0..arity {
        let v: Option<String> = row.get(i)?;
        vals.push(v.unwrap_or_default());
    }
    Ok(vals)
}

fn query_unmatched_entries(
    conn: &Connection,
    sql: &str,
    arity: usize,
) -> Result<Vec<UnmatchedKeyEntry>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let key_values = read_key_values(row, arity).map_err(|e| e.to_string())?;
        let count: i64 = row.get(arity).map_err(|e| e.to_string())?;
        out.push(UnmatchedKeyEntry {
            display_value: key_values.join(" · "),
            key_values,
            row_count: i64_to_u64(count),
            suggestions: Vec::new(),
        });
    }
    Ok(out)
}

/// Read the right-side keys `right_keys_sql` returns and give each unmatched
/// left entry its suggestions: the best key whose words begin it, then near
/// spellings among the first [`FUZZY_RIGHT_CANDIDATE_CAP`].
fn attach_suggestions(
    conn: &Connection,
    right_keys_sql: &str,
    entries: &mut [UnmatchedKeyEntry],
    stop: &crate::PreviewStop,
) -> Result<(), String> {
    let left_words: Vec<Vec<KeyWord>> = entries
        .iter()
        .map(|e| key_words(&e.display_value))
        .collect();
    let mut best: Vec<Option<BestStart>> = vec![None; entries.len()];
    let mut pool: Vec<String> = Vec::new();

    let mut stmt = conn.prepare(right_keys_sql).map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut read = 0usize;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        if read.is_multiple_of(4096) && stop.is_stopped() {
            return Err("join profile cancelled".to_owned());
        }
        read += 1;
        let Some(key) = row.get::<_, Option<String>>(0).map_err(|e| e.to_string())? else {
            continue;
        };
        let words = key_words(&key);
        for (left, best) in left_words.iter().zip(&mut best) {
            let Some(start) = word_start(left, &words) else {
                continue;
            };
            match best {
                Some(held) if start < held.start => {}
                Some(held) if start == held.start => held.tie(&key, &words),
                _ => {
                    *best = Some(BestStart {
                        start,
                        words: words.clone(),
                        targets: vec![key.clone()],
                        ambiguous: false,
                    });
                }
            }
        }
        if pool.len() < FUZZY_RIGHT_CANDIDATE_CAP {
            pool.push(key);
        }
    }

    for (entry, best) in entries.iter_mut().zip(best) {
        let mut suggestions = rank_fuzzy_suggestions(&entry.display_value, &pool);
        if let Some(best) = best {
            suggestions.retain(|s| !best.targets.contains(&s.target));
            let starts = best
                .targets
                .into_iter()
                .enumerate()
                .map(|(i, target)| KeySuggestion {
                    score: fuzzy_similarity(&entry.display_value, &target),
                    target,
                    one_click: i == 0 && !best.ambiguous,
                });
            suggestions.splice(0..0, starts);
            suggestions.truncate(MAX_FUZZY_SUGGESTIONS);
        }
        entry.suggestions = suggestions;
    }
    Ok(())
}

fn query_matched_entries(
    conn: &Connection,
    sql: &str,
    arity: usize,
) -> Result<Vec<MatchedKeyEntry>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let key_values = read_key_values(row, arity).map_err(|e| e.to_string())?;
        let left_rows: i64 = row.get(arity).map_err(|e| e.to_string())?;
        let right_rows: i64 = row.get(arity + 1).map_err(|e| e.to_string())?;
        let output_rows: i128 = row.get(arity + 2).map_err(|e| e.to_string())?;
        out.push(MatchedKeyEntry {
            display_value: key_values.join(" · "),
            key_values,
            left_rows: i64_to_u64(left_rows),
            right_rows: i64_to_u64(right_rows),
            output_rows: i128_to_u64(output_rows),
        });
    }
    Ok(out)
}

fn query_duplicate_entries(
    conn: &Connection,
    sql: &str,
    arity: usize,
) -> Result<Vec<DuplicateKeyEntry>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let key_values = read_key_values(row, arity).map_err(|e| e.to_string())?;
        let multiplicity: i64 = row.get(arity).map_err(|e| e.to_string())?;
        let other_side_rows: i64 = row.get(arity + 1).map_err(|e| e.to_string())?;
        let extra_rows: i128 = row.get(arity + 2).map_err(|e| e.to_string())?;
        out.push(DuplicateKeyEntry {
            display_value: key_values.join(" · "),
            key_values,
            multiplicity: i64_to_u64(multiplicity),
            other_side_rows: i64_to_u64(other_side_rows),
            extra_rows: i128_to_u64(extra_rows),
        });
    }
    Ok(out)
}

/// Open `db_path` read-only and compute a [`ProfileScope::VerifiedFullData`]
/// join profile.
///
/// # Errors
///
/// Returns an error string when DuckDB cannot open `db_path` read-only or when
/// profiling fails.
pub fn compute_join_profile_in_db(
    db_path: &Path,
    req: &JoinProfileRequest,
) -> Result<JoinProfile, String> {
    let config = Config::default()
        .access_mode(AccessMode::ReadOnly)
        .map_err(|e| e.to_string())?;
    let conn = Connection::open_with_flags(db_path, config).map_err(|e| e.to_string())?;
    compute_join_profile_on_conn(&conn, req, ProfileScope::VerifiedFullData)
}

/// Fold common Latin diacritics to their ASCII base letter for fuzzy
/// comparison, leaving all other Unicode characters untouched.
fn fold_latin_diacritic(ch: char) -> char {
    match ch {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' | 'ŧ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

/// Normalise a string into lowercase diacritic-folded space-collapsed text and
/// its alphanumeric tokens (operating strictly on Unicode `char`s).
fn normalise_for_fuzzy(text: &str) -> (String, Vec<char>, Vec<String>) {
    let mut norm = String::new();
    let mut prev_space = true;
    for ch in text.to_lowercase().chars() {
        let folded = fold_latin_diacritic(ch);
        if folded.is_alphanumeric() {
            norm.push(folded);
            prev_space = false;
        } else if !prev_space {
            norm.push(' ');
            prev_space = true;
        }
    }
    if norm.ends_with(' ') {
        norm.pop();
    }
    let chars: Vec<char> = norm.chars().collect();
    let tokens: Vec<String> = norm
        .split(' ')
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    (norm, chars, tokens)
}

/// One word of a key, lowercased with its accents folded.
#[derive(Debug, Clone, PartialEq, Eq)]
struct KeyWord {
    text: String,
    /// Written with a dot after it, as "Is." is for "Islands".
    abbreviated: bool,
}

/// Split a key into its words. Hyphens and other punctuation separate words as
/// a space does, and a dot after letters marks the word as an abbreviation. A
/// mark that changes what the word means stays in it: a number's sign and
/// decimal point, and symbols such as those of "A-", "A+" and "C#"
/// (`a_symbol_that_changes_a_key_stays_in_its_word`).
fn key_words(text: &str) -> Vec<KeyWord> {
    // An accent stored as its own character belongs to the letter before it.
    let chars: Vec<char> = text
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|ch| !('\u{300}'..='\u{36f}').contains(ch))
        .map(fold_latin_diacritic)
        .collect();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut end_word = |word: &mut String, dot: bool| {
        if !word.is_empty() {
            let abbreviated = dot && word.chars().all(char::is_alphabetic);
            words.push(KeyWord {
                text: std::mem::take(word),
                abbreviated,
            });
        }
    };
    for (i, &ch) in chars.iter().enumerate() {
        let next = chars.get(i + 1).copied().unwrap_or(' ');
        match ch {
            '-' | '\u{2010}'..='\u{2015}' | '\u{2212}' => {
                let sign = word.is_empty() && (next.is_numeric() || next == '.');
                let after_word = !word.is_empty() && !next.is_alphanumeric();
                if sign || after_word {
                    word.push('-');
                } else {
                    end_word(&mut word, false);
                }
            }
            '.' if next.is_numeric() && !word.ends_with(char::is_alphabetic) => word.push(ch),
            _ if separates_words(ch) => end_word(&mut word, ch == '.'),
            _ => word.push(ch),
        }
    }
    end_word(&mut word, false);
    words
}

/// Whether a character other than a dash ends the word before it.
fn separates_words(ch: char) -> bool {
    ch.is_whitespace()
        || ".,;:!?/\\()[]{}'\"_|&\u{b7}".contains(ch)
        || ('\u{2000}'..='\u{206f}').contains(&ch)
}

/// The right keys that begin one left key best.
#[derive(Debug, Clone)]
struct BestStart {
    start: WordStart,
    /// The words of the first such key read.
    words: Vec<KeyWord>,
    /// Up to [`MAX_FUZZY_SUGGESTIONS`] of the keys, in order.
    targets: Vec<String>,
    /// Whether two of the keys differ in their words, as "Jane Smith" and "John
    /// Smith" do for "J. Smith". Neither is then the one to offer.
    ambiguous: bool,
}

impl BestStart {
    /// Add a key that begins the left key exactly as well.
    fn tie(&mut self, key: &str, words: &[KeyWord]) {
        self.ambiguous |= !self
            .words
            .iter()
            .map(|w| &w.text)
            .eq(words.iter().map(|w| &w.text));
        let at = self.targets.partition_point(|t| t.as_str() < key);
        self.targets.insert(at, key.to_string());
        self.targets.truncate(MAX_FUZZY_SUGGESTIONS);
    }
}

/// How well a right key's words begin a left key: more words first, then more
/// of them spelt in full.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct WordStart {
    words: usize,
    in_full: usize,
}

/// Whether `right`'s words begin `left`, in order. An abbreviated word on either
/// side stands for a word it begins. At least one word with a letter in it must
/// be the same in full, or the left key "S. Korea" would be offered "Sudan", and
/// "2024-01-02" would be offered "2024".
fn word_start(left: &[KeyWord], right: &[KeyWord]) -> Option<WordStart> {
    if right.is_empty() || right.len() > left.len() {
        return None;
    }
    let mut in_full = 0;
    for (l, r) in left.iter().zip(right) {
        if l.text == r.text {
            in_full += usize::from(l.text.chars().any(char::is_alphabetic));
        } else if !(r.abbreviated && l.text.starts_with(&r.text)
            || l.abbreviated && r.text.starts_with(&l.text))
        {
            return None;
        }
    }
    (in_full > 0).then_some(WordStart {
        words: right.len(),
        in_full,
    })
}

/// Classic Jaro-Winkler similarity over `&[char]` (UTF-8 safe, in `[0.0, 1.0]`).
fn jaro_winkler(a: &[char], b: &[char]) -> f64 {
    let len_a = a.len();
    let len_b = b.len();
    if len_a == 0 || len_b == 0 {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }

    let match_dist = (len_a.max(len_b) / 2).saturating_sub(1);
    let mut a_matched = vec![false; len_a];
    let mut b_matched = vec![false; len_b];
    let mut matches = 0usize;

    for (i, &ca) in a.iter().enumerate() {
        let start = i.saturating_sub(match_dist);
        let end = (i + match_dist + 1).min(len_b);
        for j in start..end {
            if !b_matched[j] && ca == b[j] {
                a_matched[i] = true;
                b_matched[j] = true;
                matches += 1;
                break;
            }
        }
    }
    if matches == 0 {
        return 0.0;
    }

    let mut transpositions = 0usize;
    let mut k = 0usize;
    for i in 0..len_a {
        if !a_matched[i] {
            continue;
        }
        while !b_matched[k] {
            k += 1;
        }
        if a[i] != b[k] {
            transpositions += 1;
        }
        k += 1;
    }

    let m = matches as f64;
    let jaro =
        (m / len_a as f64 + m / len_b as f64 + (m - (transpositions as f64) / 2.0) / m) / 3.0;

    let prefix = a
        .iter()
        .zip(b.iter())
        .take(4)
        .take_while(|(ca, cb)| ca == cb)
        .count();
    (jaro + (prefix as f64) * 0.1 * (1.0 - jaro)).clamp(0.0, 1.0)
}

/// Combined Jaro-Winkler and normalised token/prefix containment similarity in
/// `[0.0, 1.0]`.
fn fuzzy_similarity(source: &str, candidate: &str) -> f64 {
    let (norm_a, chars_a, tokens_a) = normalise_for_fuzzy(source);
    let (norm_b, chars_b, tokens_b) = normalise_for_fuzzy(candidate);
    if chars_a.is_empty() || chars_b.is_empty() {
        return 0.0;
    }
    if norm_a == norm_b {
        return if source.eq_ignore_ascii_case(candidate) {
            1.0
        } else {
            0.99
        };
    }

    let jw = jaro_winkler(&chars_a, &chars_b);

    // No-space exact match (e.g. "Vietnam" vs "Viet Nam").
    let compact_a: String = chars_a.iter().filter(|c| !c.is_whitespace()).collect();
    let compact_b: String = chars_b.iter().filter(|c| !c.is_whitespace()).collect();
    let nospace_score = if compact_a == compact_b && compact_a.chars().count() >= 3 {
        0.96
    } else {
        0.0
    };

    // Word-boundary prefix containment (e.g. "United States" -> "United States of America").
    let (shorter, longer) = if chars_a.len() <= chars_b.len() {
        (&norm_a, &norm_b)
    } else {
        (&norm_b, &norm_a)
    };
    let shorter_chars = shorter.chars().count();
    let longer_chars = longer.chars().count();
    let prefix_score = if shorter_chars >= 3
        && longer.starts_with(shorter.as_str())
        && longer[shorter.len()..].starts_with(' ')
    {
        0.85 + 0.13 * (shorter_chars as f64 / longer_chars as f64)
    } else {
        0.0
    };

    // Token containment over deterministic BTreeSets.
    let set_a: BTreeSet<&str> = tokens_a.iter().map(String::as_str).collect();
    let set_b: BTreeSet<&str> = tokens_b.iter().map(String::as_str).collect();
    let sum_a: usize = set_a.iter().map(|t| t.chars().count()).sum();
    let sum_b: usize = set_b.iter().map(|t| t.chars().count()).sum();
    let min_sum = sum_a.min(sum_b);
    let max_sum = sum_a.max(sum_b);
    let shared_chars: usize = set_a.intersection(&set_b).map(|t| t.chars().count()).sum();
    let token_score = if shared_chars > 0 && min_sum >= 3 && max_sum > 0 {
        let cover = shared_chars as f64 / min_sum as f64;
        let len_ratio = min_sum as f64 / max_sum as f64;
        if cover >= 0.999 {
            0.78 + 0.18 * len_ratio
        } else {
            cover * (0.55 + 0.45 * len_ratio)
        }
    } else {
        0.0
    };

    jw.max(nospace_score)
        .max(prefix_score)
        .max(token_score)
        .clamp(0.0, 1.0)
}

/// Rank up to [`MAX_FUZZY_SUGGESTIONS`] fuzzy target suggestions from the first
/// [`FUZZY_RIGHT_CANDIDATE_CAP`] candidates with
/// `score >= FUZZY_SUGGESTION_THRESHOLD`, sorted deterministically by score
/// descending then target ascending. These are near spellings to choose from, so
/// [`KeySuggestion::one_click`] is `false`.
#[must_use]
pub fn rank_fuzzy_suggestions(unmatched_key: &str, candidates: &[String]) -> Vec<KeySuggestion> {
    if unmatched_key.trim().is_empty() || candidates.is_empty() {
        return Vec::new();
    }
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut scored: Vec<KeySuggestion> = Vec::new();
    for candidate in candidates.iter().take(FUZZY_RIGHT_CANDIDATE_CAP) {
        if candidate.trim().is_empty() || !seen.insert(candidate.as_str()) {
            continue;
        }
        let score = fuzzy_similarity(unmatched_key, candidate);
        if score >= FUZZY_SUGGESTION_THRESHOLD {
            scored.push(KeySuggestion {
                target: candidate.clone(),
                score,
                one_click: false,
            });
        }
    }
    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.target.cmp(&b.target))
    });
    scored.truncate(MAX_FUZZY_SUGGESTIONS);
    scored
}

fn any_not_null_expr(cols: &[String]) -> Option<String> {
    if cols.is_empty() {
        return None;
    }
    Some(
        cols.iter()
            .map(|c| format!("{} IS NOT NULL", quote_ident(c)))
            .collect::<Vec<_>>()
            .join(" OR "),
    )
}

fn all_null_expr(cols: &[String]) -> Option<String> {
    if cols.is_empty() {
        return None;
    }
    Some(
        cols.iter()
            .map(|c| format!("{} IS NULL", quote_ident(c)))
            .collect::<Vec<_>>()
            .join(" AND "),
    )
}

fn combine_and(
    lhs: Option<String>,
    rhs: Option<String>,
    l_len: usize,
    r_len: usize,
) -> Option<String> {
    match (lhs, rhs) {
        (Some(l), Some(r)) => {
            let l_part = if l_len > 1 { format!("({l})") } else { l };
            let r_part = if r_len > 1 { format!("({r})") } else { r };
            Some(format!("{l_part} AND {r_part}"))
        }
        (Some(l), None) => Some(l),
        (None, Some(r)) => Some(r),
        (None, None) => None,
    }
}

/// Build an optional SQL `WHERE` predicate (without leading `WHERE`) for an
/// ephemeral [`TabMode::SurvivingSlice`] tab over the materialised join output.
///
/// Returns `None` when `tab` displays the unfiltered surviving output (such as
/// `All`, `Matched` on `Inner`/`Semi`, `LeftUnmatched` on `Anti`), when
/// `tab_mode(kind, tab) != TabMode::SurvivingSlice`, or when no probe columns
/// are supplied for the side needed to separate matched from unmatched rows.
#[must_use]
pub fn surviving_slice_predicate(
    kind: JoinKind,
    tab: JoinGridTab,
    left_probe_columns: &[String],
    right_probe_columns: &[String],
) -> Option<String> {
    if tab_mode(kind, tab) != TabMode::SurvivingSlice {
        return None;
    }
    match (kind, tab) {
        (_, JoinGridTab::All)
        | (JoinKind::Inner | JoinKind::Semi, JoinGridTab::Matched)
        | (JoinKind::Anti, JoinGridTab::LeftUnmatched) => None,
        (JoinKind::Left, JoinGridTab::Matched) => any_not_null_expr(right_probe_columns),
        (JoinKind::Left, JoinGridTab::LeftUnmatched) => all_null_expr(right_probe_columns),
        (JoinKind::Right, JoinGridTab::Matched) => any_not_null_expr(left_probe_columns),
        (JoinKind::Right, JoinGridTab::RightUnmatched) => all_null_expr(left_probe_columns),
        (JoinKind::Full, JoinGridTab::Matched) => {
            let left_nn = any_not_null_expr(left_probe_columns)?;
            let right_nn = any_not_null_expr(right_probe_columns)?;
            combine_and(
                Some(left_nn),
                Some(right_nn),
                left_probe_columns.len(),
                right_probe_columns.len(),
            )
        }
        (JoinKind::Full, JoinGridTab::LeftUnmatched) => {
            let right_null = all_null_expr(right_probe_columns)?;
            combine_and(
                any_not_null_expr(left_probe_columns),
                Some(right_null),
                left_probe_columns.len(),
                right_probe_columns.len(),
            )
        }
        (JoinKind::Full, JoinGridTab::RightUnmatched) => {
            let left_null = all_null_expr(left_probe_columns)?;
            combine_and(
                Some(left_null),
                any_not_null_expr(right_probe_columns),
                left_probe_columns.len(),
                right_probe_columns.len(),
            )
        }
        _ => None,
    }
}

/// Build a read-only diagnostic `SELECT` query for a [`TabMode::ReadOnlySubGrid`]
/// tab returning rows in the relevant source table's schema (with active
/// `req.cleaning` applied as CTEs and no internal helper columns exposed).
///
/// Returns `None` when `tab_mode(req.kind, tab) != TabMode::ReadOnlySubGrid`,
/// when neither equality clauses nor a custom condition are configured, or for
/// `JoinGridTab::DuplicateKeys` under a custom condition.
#[must_use]
pub fn diagnostic_subgrid_query(
    req: &JoinProfileRequest,
    tab: JoinGridTab,
    limit: u64,
) -> Option<String> {
    if tab_mode(req.kind, tab) != TabMode::ReadOnlySubGrid {
        return None;
    }
    diagnostic_subgrid_query_for_tab(req, tab, limit)
}

/// Build the read-only diagnostic sub-grid SQL over the source tables for any
/// visible non-`All` diagnostic tab (`Matched`, `LeftUnmatched`,
/// `RightUnmatched`, or `DuplicateKeys`).
///
/// Used both by [`diagnostic_subgrid_query`] (for rows dropped by the join
/// kind) and by `USING`-layout joins whose merged output schema has no
/// separate right-key probe column.
#[must_use]
pub fn diagnostic_subgrid_query_for_tab(
    req: &JoinProfileRequest,
    tab: JoinGridTab,
    limit: u64,
) -> Option<String> {
    if tab == JoinGridTab::All || tab_mode(req.kind, tab) == TabMode::Hidden {
        return None;
    }

    let limit_clause = if limit > 0 {
        format!(" LIMIT {limit}")
    } else {
        String::new()
    };

    if let Some(cond) = req.active_custom_condition() {
        if tab == JoinGridTab::DuplicateKeys {
            return None;
        }
        let left_cols: Vec<String> = req.clauses.iter().map(|c| c.left_column.clone()).collect();
        let right_cols: Vec<String> = req.clauses.iter().map(|c| c.right_column.clone()).collect();
        let left_cte = build_full_side_cte(&FullSideCte {
            table: &req.left_table,
            key_columns: &left_cols,
            mappings: &req.cleaning.left_mappings,
            exclude_values: &req.cleaning.left_exclude_values,
            exclude_nulls: req.cleaning.left_exclude_nulls,
            normalise: JoinNormaliseFlags::default(),
            emit_helper_keys: false,
        });
        let right_cte = build_full_side_cte(&FullSideCte {
            table: &req.right_table,
            key_columns: &right_cols,
            mappings: &req.cleaning.right_mappings,
            exclude_values: &req.cleaning.right_exclude_values,
            exclude_nulls: req.cleaning.right_exclude_nulls,
            normalise: JoinNormaliseFlags::default(),
            emit_helper_keys: false,
        });
        let (lt, rt) = custom_condition_aliases(req);
        let query = match tab {
            JoinGridTab::Matched => format!(
                "WITH __bf_l AS ({left_cte}), __bf_r AS ({right_cte}) \
                 SELECT {lt}.* FROM __bf_l AS {lt} \
                 WHERE EXISTS (SELECT 1 FROM __bf_r AS {rt} WHERE ({cond})){limit_clause}"
            ),
            JoinGridTab::LeftUnmatched => format!(
                "WITH __bf_l AS ({left_cte}), __bf_r AS ({right_cte}) \
                 SELECT {lt}.* FROM __bf_l AS {lt} \
                 WHERE NOT EXISTS (SELECT 1 FROM __bf_r AS {rt} WHERE ({cond})){limit_clause}"
            ),
            JoinGridTab::RightUnmatched => format!(
                "WITH __bf_l AS ({left_cte}), __bf_r AS ({right_cte}) \
                 SELECT {rt}.* FROM __bf_r AS {rt} \
                 WHERE NOT EXISTS (SELECT 1 FROM __bf_l AS {lt} WHERE ({cond})){limit_clause}"
            ),
            JoinGridTab::All | JoinGridTab::DuplicateKeys => return None,
        };
        return Some(query);
    }

    if req.clauses.is_empty() {
        return None;
    }

    let arity = req.clauses.len();
    let has_norm = req.cleaning.normalise.any();
    let left_cols: Vec<String> = req.clauses.iter().map(|c| c.left_column.clone()).collect();
    let right_cols: Vec<String> = req.clauses.iter().map(|c| c.right_column.clone()).collect();

    let left_cte = build_full_side_cte(&FullSideCte {
        table: &req.left_table,
        key_columns: &left_cols,
        mappings: &req.cleaning.left_mappings,
        exclude_values: &req.cleaning.left_exclude_values,
        exclude_nulls: req.cleaning.left_exclude_nulls,
        normalise: req.cleaning.normalise,
        emit_helper_keys: has_norm,
    });
    let right_cte = build_full_side_cte(&FullSideCte {
        table: &req.right_table,
        key_columns: &right_cols,
        mappings: &req.cleaning.right_mappings,
        exclude_values: &req.cleaning.right_exclude_values,
        exclude_nulls: req.cleaning.right_exclude_nulls,
        normalise: req.cleaning.normalise,
        emit_helper_keys: has_norm,
    });

    let helper_exclude = if has_norm {
        let cols = (0..arity)
            .map(|i| format!("\"__bf_jk_{i}\""))
            .collect::<Vec<_>>()
            .join(", ");
        format!(" EXCLUDE ({cols})")
    } else {
        String::new()
    };

    let join_on = if has_norm {
        join_on_jk("l", "r", arity)
    } else {
        req.clauses
            .iter()
            .map(|c| {
                format!(
                    "l.{} = r.{}",
                    quote_ident(&c.left_column),
                    quote_ident(&c.right_column)
                )
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };

    let query = match tab {
        JoinGridTab::Matched => format!(
            "WITH __bf_l AS ({left_cte}), __bf_r AS ({right_cte}) \
             SELECT l.*{helper_exclude} FROM __bf_l l SEMI JOIN __bf_r r ON {join_on}{limit_clause}"
        ),
        JoinGridTab::LeftUnmatched => format!(
            "WITH __bf_l AS ({left_cte}), __bf_r AS ({right_cte}) \
             SELECT l.*{helper_exclude} FROM __bf_l l ANTI JOIN __bf_r r ON {join_on}{limit_clause}"
        ),
        JoinGridTab::RightUnmatched => format!(
            "WITH __bf_l AS ({left_cte}), __bf_r AS ({right_cte}) \
             SELECT r.*{helper_exclude} FROM __bf_r r ANTI JOIN __bf_l l ON {join_on}{limit_clause}"
        ),
        JoinGridTab::DuplicateKeys => {
            let (dup_side_is_right, key_cols, dup_alias, other_alias) = match req.kind {
                JoinKind::Right => (false, &left_cols, "l", "r"),
                JoinKind::Left | JoinKind::Inner | JoinKind::Full => (true, &right_cols, "r", "l"),
                JoinKind::Semi | JoinKind::Anti | JoinKind::Cross => return None,
            };
            let (dup_cte, other_cte) = if dup_side_is_right {
                ("__bf_r", "__bf_l")
            } else {
                ("__bf_l", "__bf_r")
            };
            let unique_keys = unique_columns(key_cols.iter().map(String::as_str));
            let group_key_list = if has_norm {
                jk_cols("", arity)
            } else {
                unique_keys
                    .iter()
                    .map(|c| quote_ident(c))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let dup_nn = if has_norm {
                non_null_predicate("", arity)
            } else {
                unique_keys
                    .iter()
                    .map(|c| format!("{} IS NOT NULL", quote_ident(c)))
                    .collect::<Vec<_>>()
                    .join(" AND ")
            };
            let dup_on = if has_norm {
                (0..arity)
                    .map(|i| format!("{dup_alias}.\"__bf_jk_{i}\" = d.\"__bf_jk_{i}\""))
                    .collect::<Vec<_>>()
                    .join(" AND ")
            } else {
                unique_keys
                    .iter()
                    .map(|c| {
                        let q = quote_ident(c);
                        format!("{dup_alias}.{q} = d.{q}")
                    })
                    .collect::<Vec<_>>()
                    .join(" AND ")
            };
            let order_by = unique_keys
                .iter()
                .map(|c| format!("{dup_alias}.{} ASC", quote_ident(c)))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "WITH __bf_l AS ({left_cte}), __bf_r AS ({right_cte}), \
                 __bf_dup_keys AS ( \
                   SELECT {group_key_list} FROM {dup_cte} \
                   WHERE {dup_nn} \
                   GROUP BY {group_key_list} \
                   HAVING COUNT(*) > 1 \
                 ) \
                 SELECT {dup_alias}.*{helper_exclude} \
                 FROM {dup_cte} {dup_alias} \
                 SEMI JOIN __bf_dup_keys d ON {dup_on} \
                 SEMI JOIN {other_cte} {other_alias} ON {join_on} \
                 ORDER BY {order_by}{limit_clause}"
            )
        }
        JoinGridTab::All => return None,
    };

    Some(query)
}

/// Execute DuckDB `DESCRIBE` on `sql` and return `(column_name, duckdb_type)`
/// pairs in output column order.
///
/// # Errors
///
/// Returns an error string when `sql` is empty or DuckDB refuses to describe it.
pub fn describe_query_columns(
    conn: &Connection,
    sql: &str,
) -> Result<Vec<(String, String)>, String> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Err("cannot describe an empty SQL query".to_owned());
    }
    let describe_sql = format!("DESCRIBE {trimmed}");
    let mut stmt = conn.prepare(&describe_sql).map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut cols = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let name: String = row.get(0).map_err(|e| e.to_string())?;
        let ty: String = row.get(1).map_err(|e| e.to_string())?;
        cols.push((name, ty));
    }
    Ok(cols)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{FileReader, PreviewOp, PreviewRefusal, PreviewStop, WarmPreview};

    fn mem_conn() -> Connection {
        Connection::open_in_memory().expect("in-memory duckdb")
    }

    /// Airports keyed by number beside runways keyed by text, drawn as a join
    /// on `airports.id = runways.airport_ident`.
    fn airports_and_runways(conn: &Connection) -> JoinProfileRequest {
        conn.execute_batch(
            "CREATE TABLE airports (id BIGINT, opened DATE, open BOOLEAN);
             INSERT INTO airports VALUES (1, DATE '2020-01-01', true), (2, NULL, false);
             CREATE TABLE runways (airport_ident VARCHAR, length INTEGER);
             INSERT INTO runways VALUES ('1', 900), ('1NJ9', 800), ('KJFK', 700), (NULL, 600);",
        )
        .expect("seed tables");
        JoinProfileRequest::new(
            "airports",
            "runways",
            JoinKind::Left,
            vec![JoinClause::new("id", "airport_ident")],
        )
    }

    fn profile_error(conn: &Connection, req: &JoinProfileRequest) -> String {
        compute_join_profile_on_conn(conn, req, ProfileScope::VerifiedFullData)
            .expect_err("the keys cannot be compared")
    }

    #[test]
    fn incompatible_join_keys_are_explained_without_internal_names() {
        let conn = mem_conn();
        let req = airports_and_runways(&conn);
        assert_eq!(
            profile_error(&conn, &req),
            "Cannot join these columns: `airports.id` contains whole numbers, but \
             `runways.airport_ident` contains text such as '1NJ9'. Choose two columns that hold \
             the same kind of value, or turn on Trim spaces to compare them as text."
        );

        // The text key on the left reads the other way round.
        let flipped = JoinProfileRequest::new(
            "runways",
            "airports",
            JoinKind::Inner,
            vec![JoinClause::new("airport_ident", "id")],
        );
        assert!(profile_error(&conn, &flipped).starts_with(
            "Cannot join these columns: `runways.airport_ident` contains text such as '1NJ9', \
             but `airports.id` contains whole numbers."
        ));

        // The remedy the message gives works.
        let mut as_text = req;
        as_text.cleaning.normalise.trim_spaces = true;
        let profile = compute_join_profile_on_conn(&conn, &as_text, ProfileScope::VerifiedFullData)
            .expect("text comparison");
        assert_eq!(profile.left_matched_rows, 1);
    }

    #[test]
    fn mismatched_key_message_names_the_clause_at_fault() {
        let conn = mem_conn();
        let mut req = airports_and_runways(&conn);
        // A runway whose length matches an id, so DuckDB reaches the second key.
        conn.execute_batch("INSERT INTO runways VALUES ('ZZZZ', 1)")
            .expect("add runway");
        req.clauses = vec![
            JoinClause::new("id", "length"),
            JoinClause::new("id", "airport_ident"),
        ];
        let err = profile_error(&conn, &req);
        assert!(
            err.contains("`runways.airport_ident` contains text"),
            "{err}"
        );
        assert!(!err.contains("length"), "{err}");
    }

    #[test]
    fn keys_duckdb_refuses_to_compare_are_explained() {
        let conn = mem_conn();
        let mut req = airports_and_runways(&conn);
        req.clauses = vec![JoinClause::new("opened", "length")];
        assert_eq!(
            profile_error(&conn, &req),
            "Cannot join these columns: `airports.opened` contains dates, but `runways.length` \
             contains whole numbers. Choose two columns that hold the same kind of value."
        );
    }

    #[test]
    fn numeric_text_keys_still_join_a_number_column() {
        let conn = mem_conn();
        let mut req = airports_and_runways(&conn);
        conn.execute_batch("DELETE FROM runways WHERE airport_ident IN ('1NJ9', 'KJFK')")
            .expect("keep numeric text");
        req.kind = JoinKind::Inner;
        let profile = compute_join_profile_on_conn(&conn, &req, ProfileScope::VerifiedFullData)
            .expect("numeric text casts");
        assert_eq!(profile.output_rows, 1);
    }

    #[test]
    fn other_join_errors_keep_their_reason_without_internal_names() {
        let conn = mem_conn();
        let req = airports_and_runways(&conn);
        let shown = explain_join_error(
            &conn,
            &JoinProfileRequest {
                clauses: vec![JoinClause::new("id", "length")],
                ..req.clone()
            },
            "Conversion Error: bad value in source column \"__bf_jk_0\" of __bf_r_nn\n\
             LINE 1: ... FROM __bf_r_nn r",
        );
        assert_eq!(
            shown,
            "Conversion Error: bad value in source column \"airports.id = runways.length\" of \
             runways"
        );

        // A mapping target that is no number fails before any key is compared.
        let mut mapped = req;
        mapped.clauses = vec![JoinClause::new("id", "length")];
        mapped.cleaning.left_mappings = vec![JoinKeyMapping {
            column: "id".to_owned(),
            from: "one".to_owned(),
            to: "1".to_owned(),
        }];
        let err = profile_error(&conn, &mapped);
        assert!(err.contains("one"), "{err}");
        assert!(!err.contains("__bf_"), "{err}");
    }

    #[test]
    fn long_or_multi_line_samples_are_shortened() {
        assert_eq!(short_sample("a\n b"), "a b");
        assert_eq!(short_sample(&"x".repeat(50)).chars().count(), 41);
    }

    #[test]
    fn profile_reports_unmatched_both_sides_and_fuzzy_suggestions() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE world_cities (city VARCHAR, country VARCHAR);
            INSERT INTO world_cities VALUES
                ('Paris', 'France'),
                ('Lyon', 'France'),
                ('New York', 'United States'),
                ('Chicago', 'United States'),
                ('Boston', 'United States'),
                ('London', 'United Kingdom'),
                ('Manchester', 'United Kingdom'),
                ('Amsterdam', 'Netherlands'),
                ('Pristina', 'No country found for alpha-2 code: XK'),
                ('Prizren', 'No country found for alpha-2 code: XK'),
                ('Unknownville', NULL);

            CREATE TABLE countries (name VARCHAR, region VARCHAR);
            INSERT INTO countries VALUES
                ('France', 'Europe'),
                ('United States of America', 'Americas'),
                ('United Kingdom of Great Britain and Northern Ireland', 'Europe'),
                ('Netherlands (Kingdom of the)', 'Europe'),
                ('Antarctica', 'Antarctica');
            "#,
        )
        .expect("seed tables");

        let req = JoinProfileRequest::new(
            "world_cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        let profile =
            compute_join_profile_on_conn(&conn, &req, ProfileScope::VerifiedFullData).unwrap();

        assert_eq!(profile.left_total_rows, 11);
        assert_eq!(profile.left_matched_rows, 2);
        assert_eq!(profile.left_unmatched_rows, 9);
        assert_eq!(profile.left_null_key_rows, 1);
        assert_eq!(profile.right_total_rows, 5);
        assert_eq!(profile.right_matched_rows, 1);
        assert_eq!(profile.right_unmatched_rows, 4);
        assert_eq!(profile.right_null_key_rows, 0);
        assert_eq!(profile.matched_output_rows, 2);
        assert_eq!(profile.output_rows, 11);
        assert_eq!(profile.left_extra_rows, 0);
        assert!(!profile.has_fanout_warning(JoinKind::Left));
        assert_eq!(profile.cardinality, ObservedCardinality::ManyToOne);
        assert_eq!(profile.left_unmatched_distinct, 4);
        assert_eq!(profile.right_unmatched_distinct, 4);

        assert!(
            profile
                .right_unmatched
                .iter()
                .any(|e| e.display_value == "Antarctica"),
            "right_unmatched should include Antarctica: {:?}",
            profile.right_unmatched
        );

        let us = profile
            .left_unmatched
            .iter()
            .find(|e| e.display_value == "United States")
            .expect("United States in left_unmatched");
        assert_eq!(us.row_count, 3);
        let top_us = us.suggestions.first().expect("United States suggestion");
        assert_eq!(top_us.target, "United States of America");
        assert!(
            top_us.score >= FUZZY_SUGGESTION_THRESHOLD,
            "score = {}",
            top_us.score
        );

        let uk = profile
            .left_unmatched
            .iter()
            .find(|e| e.display_value == "United Kingdom")
            .expect("United Kingdom in left_unmatched");
        assert_eq!(
            uk.suggestions.first().map(|s| s.target.as_str()),
            Some("United Kingdom of Great Britain and Northern Ireland")
        );

        let nl = profile
            .left_unmatched
            .iter()
            .find(|e| e.display_value == "Netherlands")
            .expect("Netherlands in left_unmatched");
        assert_eq!(
            nl.suggestions.first().map(|s| s.target.as_str()),
            Some("Netherlands (Kingdom of the)")
        );

        let xk = profile
            .left_unmatched
            .iter()
            .find(|e| e.display_value == "No country found for alpha-2 code: XK")
            .expect("XK sentinel in left_unmatched");
        assert!(
            xk.suggestions.is_empty(),
            "sentinel string should not spuriously match: {:?}",
            xk.suggestions
        );
    }

    /// Profile `quakes.region` joined to `countries.name`, and return each
    /// unmatched region's suggestions.
    fn region_suggestions(
        regions: &[&str],
        countries: &[String],
    ) -> BTreeMap<String, Vec<KeySuggestion>> {
        let conn = mem_conn();
        conn.execute_batch(
            "CREATE TABLE quakes (region VARCHAR); CREATE TABLE countries (name VARCHAR);",
        )
        .expect("create tables");
        for region in regions {
            conn.execute("INSERT INTO quakes VALUES (?)", [region])
                .expect("insert region");
        }
        for name in countries {
            conn.execute("INSERT INTO countries VALUES (?)", [name])
                .expect("insert country");
        }
        let req = JoinProfileRequest::new(
            "quakes",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("region", "name")],
        );
        compute_join_profile_on_conn(&conn, &req, ProfileScope::VerifiedFullData)
            .expect("profile")
            .left_unmatched
            .into_iter()
            .map(|e| (e.display_value, e.suggestions))
            .collect()
    }

    fn one_click(suggestions: &[KeySuggestion]) -> Option<&str> {
        assert!(
            suggestions.iter().skip(1).all(|s| !s.one_click),
            "only the first suggestion may be one click: {suggestions:?}"
        );
        suggestions
            .first()
            .filter(|s| s.one_click)
            .map(|s| s.target.as_str())
    }

    #[test]
    fn a_country_that_has_matched_is_still_suggested() {
        let countries = ["Fiji", "Japan", "Togo"].map(String::from);
        let found = region_suggestions(&["Fiji", "Fiji region", "Japan"], &countries);
        assert_eq!(found.len(), 1, "only Fiji region is unmatched: {found:?}");
        assert_eq!(one_click(&found["Fiji region"]), Some("Fiji"));

        // Every right key has matched, so nothing on that side is unmatched.
        let found = region_suggestions(&["Fiji", "Fiji region"], &["Fiji".to_string()]);
        assert_eq!(one_click(&found["Fiji region"]), Some("Fiji"));
    }

    #[test]
    fn a_near_spelling_is_suggested_but_never_in_one_click() {
        let countries = ["Togo", "Malaysia", "Greenland"].map(String::from);
        let found = region_suggestions(&["Tonga", "Alaska", "Greenland Sea"], &countries);
        for (region, near) in [("Tonga", "Togo"), ("Alaska", "Malaysia")] {
            let suggestions = &found[region];
            assert!(
                suggestions.iter().any(|s| s.target == near),
                "{near} stays behind Choose for {region}: {suggestions:?}"
            );
            assert_eq!(one_click(suggestions), None, "{region}: {suggestions:?}");
        }
        // The rule's known limit: a sea named after a country reads as the country.
        assert_eq!(one_click(&found["Greenland Sea"]), Some("Greenland"));
    }

    #[test]
    fn one_click_reads_words_in_order_past_case_accents_hyphens_and_dots() {
        let countries = [
            "Solomon Is.",
            "Timor-Leste",
            "C\u{f4}te d'Ivoire",
            "Guinea",
            "Guinea-Bissau",
            "Niger",
            "Fiji",
            "Sudan",
            "United States of America",
        ]
        .map(String::from);
        let cases = [
            ("Solomon Islands", Some("Solomon Is.")),
            ("Timor Leste", Some("Timor-Leste")),
            ("COTE D'IVOIRE coast", Some("C\u{f4}te d'Ivoire")),
            ("Co\u{302}te d'Ivoire coast", Some("C\u{f4}te d'Ivoire")),
            // The longest start wins over a shorter one.
            ("Guinea Bissau region", Some("Guinea-Bissau")),
            // Whole words, from the start, and all of the right key's words.
            ("Nigeria region", None),
            ("south of the Fiji Islands", None),
            ("United States", None),
            // Initials alone are not enough.
            ("S. Korea", None),
        ];
        let regions: Vec<&str> = cases.iter().map(|(region, _)| *region).collect();
        let found = region_suggestions(&regions, &countries);
        for (region, want) in cases {
            assert_eq!(
                one_click(&found[region]),
                want,
                "{region}: {:?}",
                found[region]
            );
        }
    }

    #[test]
    fn a_number_is_never_offered_another_number_in_one_click() {
        let ids = ["1", "2024", "7 Eleven"].map(String::from);
        let found = region_suggestions(&["-1", "1.5", "2024-01-02", "7-Eleven store"], &ids);
        for number in ["-1", "1.5", "2024-01-02"] {
            assert_eq!(one_click(&found[number]), None, "{:?}", found[number]);
        }
        assert_eq!(one_click(&found["7-Eleven store"]), Some("7 Eleven"));
    }

    #[test]
    fn a_symbol_that_changes_a_key_stays_in_its_word() {
        let keys = ["A", "A+", "A-", "C", "C#", "C++", "5 kg", "1e+20"].map(String::from);
        let left = [
            "a-",
            "A- group",
            "C++ developer",
            "-5 kg",
            "-1e+20",
            "B- group",
        ];
        let found = region_suggestions(&left, &keys);
        assert_eq!(one_click(&found["a-"]), Some("A-"));
        assert_eq!(one_click(&found["A- group"]), Some("A-"));
        assert_eq!(one_click(&found["C++ developer"]), Some("C++"));
        for key in ["-5 kg", "-1e+20", "B- group"] {
            assert_eq!(one_click(&found[key]), None, "{:?}", found[key]);
        }
    }

    #[test]
    fn keys_that_fit_an_abbreviation_equally_well_wait_behind_choose() {
        let names = ["John Smith", "Jane Smith", "FIJI", "Fiji"].map(String::from);
        let found = region_suggestions(&["J. Smith", "Fiji region"], &names);
        let smith = &found["J. Smith"];
        assert_eq!(one_click(smith), None, "{smith:?}");
        for name in ["Jane Smith", "John Smith"] {
            assert!(smith.iter().any(|s| s.target == name), "{smith:?}");
        }
        // Two spellings of the same words are not a choice between two things.
        assert_eq!(one_click(&found["Fiji region"]), Some("FIJI"));
    }

    #[test]
    fn one_click_reads_right_keys_past_the_near_spelling_cap() {
        let mut countries: Vec<String> = (0..FUZZY_RIGHT_CANDIDATE_CAP + 100)
            .map(|i| format!("Place {i:04}"))
            .collect();
        countries.push("Zambia".to_string());
        // "Zambia" has matched, so it sorts after every unmatched key.
        let found = region_suggestions(&["Zambia", "Zambia region"], &countries);
        assert_eq!(one_click(&found["Zambia region"]), Some("Zambia"));
    }

    #[test]
    fn inner_join_fanout_warning_fires_even_when_output_rows_less_than_left_total() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE orders (id INT, code VARCHAR);
            INSERT INTO orders VALUES
                (1, 'DUP'), (2, 'DUP'), (3, 'DUP'), (4, 'DUP'),
                (5, 'U1'), (6, 'U2'), (7, 'U3'), (8, 'U4'), (9, 'U5'), (10, 'U6');

            CREATE TABLE lookup (code VARCHAR, label VARCHAR);
            INSERT INTO lookup VALUES
                ('DUP', 'First'),
                ('DUP', 'Second');
            "#,
        )
        .expect("seed tables");

        let req = JoinProfileRequest::new(
            "orders",
            "lookup",
            JoinKind::Inner,
            vec![JoinClause::new("code", "code")],
        );
        let profile =
            compute_join_profile_on_conn(&conn, &req, ProfileScope::VerifiedFullData).unwrap();

        assert_eq!(profile.left_total_rows, 10);
        assert_eq!(profile.left_matched_rows, 4);
        assert_eq!(profile.left_unmatched_rows, 6);
        assert_eq!(profile.matched_output_rows, 8);
        assert_eq!(profile.output_rows, 8);
        assert!(profile.output_rows < profile.left_total_rows);
        assert_eq!(profile.left_extra_rows, 4);
        assert!((profile.matched_fanout_ratio - 2.0).abs() < 1e-9);
        assert!(profile.has_fanout_warning(JoinKind::Inner));
        assert_eq!(profile.right_duplicate_keys, 1);
        assert_eq!(profile.top_duplicate_keys.len(), 1);
        assert_eq!(profile.top_duplicate_keys[0].display_value, "DUP");
        assert_eq!(profile.top_duplicate_keys[0].multiplicity, 2);
        assert_eq!(profile.top_duplicate_keys[0].other_side_rows, 4);
        assert_eq!(profile.top_duplicate_keys[0].extra_rows, 4);
    }

    #[test]
    fn semi_anti_and_cross_cardinality_and_tab_modes() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE l (k VARCHAR);
            INSERT INTO l VALUES ('DUP'), ('DUP'), ('ONLY_L'), (NULL);
            CREATE TABLE r (k VARCHAR);
            INSERT INTO r VALUES ('DUP'), ('DUP'), ('ONLY_R');
            "#,
        )
        .expect("seed tables");

        let semi_req =
            JoinProfileRequest::new("l", "r", JoinKind::Semi, vec![JoinClause::new("k", "k")]);
        let semi =
            compute_join_profile_on_conn(&conn, &semi_req, ProfileScope::DraftPreview).unwrap();
        assert_eq!(semi.output_rows, 2);
        assert!(!semi.has_fanout_warning(JoinKind::Semi));
        assert!((semi.matched_fanout_ratio - 1.0).abs() < 1e-9);
        assert!(semi.top_duplicate_keys.is_empty());

        let anti_req =
            JoinProfileRequest::new("l", "r", JoinKind::Anti, vec![JoinClause::new("k", "k")]);
        let anti =
            compute_join_profile_on_conn(&conn, &anti_req, ProfileScope::DraftPreview).unwrap();
        assert_eq!(anti.output_rows, 2);
        assert!(!anti.has_fanout_warning(JoinKind::Anti));
        assert!((anti.matched_fanout_ratio - 1.0).abs() < 1e-9);
        assert!(anti.top_duplicate_keys.is_empty());

        let mut cross_req = JoinProfileRequest::new("l", "r", JoinKind::Cross, vec![]);
        cross_req
            .cleaning
            .left_exclude_values
            .insert("k".to_string(), vec!["a".to_string()]);
        cross_req.cleaning.left_exclude_nulls = true;
        let cross =
            compute_join_profile_on_conn(&conn, &cross_req, ProfileScope::DraftPreview).unwrap();
        assert_eq!(cross.left_total_rows, 4);
        assert_eq!(cross.right_total_rows, 3);
        assert_eq!(cross.output_rows, 12);
        assert_eq!(cross.cardinality, ObservedCardinality::Cross);
        assert!(!cross.has_fanout_warning(JoinKind::Cross));

        // Exhaustive 7 x 5 tab_mode matrix check.
        use JoinGridTab::{All, DuplicateKeys, LeftUnmatched, Matched, RightUnmatched};
        use TabMode::{Hidden, ReadOnlySubGrid, SurvivingSlice};

        let expected: [(JoinKind, [TabMode; 5]); 7] = [
            (
                JoinKind::Left,
                [
                    SurvivingSlice,
                    SurvivingSlice,
                    SurvivingSlice,
                    ReadOnlySubGrid,
                    ReadOnlySubGrid,
                ],
            ),
            (
                JoinKind::Inner,
                [
                    SurvivingSlice,
                    SurvivingSlice,
                    ReadOnlySubGrid,
                    ReadOnlySubGrid,
                    ReadOnlySubGrid,
                ],
            ),
            (
                JoinKind::Right,
                [
                    SurvivingSlice,
                    SurvivingSlice,
                    ReadOnlySubGrid,
                    SurvivingSlice,
                    ReadOnlySubGrid,
                ],
            ),
            (
                JoinKind::Full,
                [
                    SurvivingSlice,
                    SurvivingSlice,
                    SurvivingSlice,
                    SurvivingSlice,
                    ReadOnlySubGrid,
                ],
            ),
            (
                JoinKind::Semi,
                [
                    SurvivingSlice,
                    SurvivingSlice,
                    ReadOnlySubGrid,
                    ReadOnlySubGrid,
                    Hidden,
                ],
            ),
            (
                JoinKind::Anti,
                [
                    SurvivingSlice,
                    ReadOnlySubGrid,
                    SurvivingSlice,
                    ReadOnlySubGrid,
                    Hidden,
                ],
            ),
            (
                JoinKind::Cross,
                [SurvivingSlice, Hidden, Hidden, Hidden, Hidden],
            ),
        ];
        let tabs = [All, Matched, LeftUnmatched, RightUnmatched, DuplicateKeys];
        for (kind, modes) in expected {
            for (tab, want) in tabs.into_iter().zip(modes) {
                assert_eq!(
                    tab_mode(kind, tab),
                    want,
                    "tab_mode({kind:?}, {tab:?}) mismatch"
                );
            }
        }
    }

    #[test]
    fn normalise_recovery_rows_detects_case_and_whitespace_fixes() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE cities (country VARCHAR);
            INSERT INTO cities VALUES (' France '), ('Germany');
            CREATE TABLE nations (name VARCHAR);
            INSERT INTO nations VALUES ('france'), ('Germany');
            "#,
        )
        .expect("seed tables");

        let mut req = JoinProfileRequest::new(
            "cities",
            "nations",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        let raw =
            compute_join_profile_on_conn(&conn, &req, ProfileScope::VerifiedFullData).unwrap();
        assert_eq!(raw.left_matched_rows, 1);
        assert_eq!(raw.left_unmatched_rows, 1);
        assert_eq!(raw.normalise_recovery_rows, 1);

        req.cleaning.normalise.trim_spaces = true;
        req.cleaning.normalise.ignore_case = true;
        let norm =
            compute_join_profile_on_conn(&conn, &req, ProfileScope::VerifiedFullData).unwrap();
        assert_eq!(norm.left_matched_rows, 2);
        assert_eq!(norm.left_unmatched_rows, 0);
        assert_eq!(norm.normalise_recovery_rows, 0);
    }

    #[test]
    fn cleaning_evaluation_order_maps_before_normalise_and_preserves_nulls() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE cities (city VARCHAR, country VARCHAR);
            INSERT INTO cities VALUES
                ('NYC', 'United States'),
                ('LA', 'United States'),
                ('London', '  united kingdom  '),
                ('Pristina', 'XK'),
                ('Nowhere', NULL);
            CREATE TABLE countries (name VARCHAR);
            INSERT INTO countries VALUES
                ('UNITED STATES OF AMERICA'),
                ('United Kingdom');
            "#,
        )
        .expect("seed tables");

        let mut req = JoinProfileRequest::new(
            "cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        req.cleaning.left_mappings.push(JoinKeyMapping {
            column: "country".to_string(),
            from: "United States".to_string(),
            to: "United States of America".to_string(),
        });
        req.cleaning
            .left_exclude_values
            .insert("country".to_string(), vec!["XK".to_string()]);
        req.cleaning.normalise.trim_spaces = true;
        req.cleaning.normalise.ignore_case = true;

        let p1 = compute_join_profile_on_conn(&conn, &req, ProfileScope::DraftPreview).unwrap();
        assert_eq!(p1.left_total_rows, 4);
        assert_eq!(p1.left_null_key_rows, 1);
        assert_eq!(p1.left_matched_rows, 3);
        assert_eq!(p1.left_unmatched_rows, 1);

        req.cleaning.left_exclude_nulls = true;
        let p2 = compute_join_profile_on_conn(&conn, &req, ProfileScope::DraftPreview).unwrap();
        assert_eq!(p2.left_total_rows, 3);
        assert_eq!(p2.left_null_key_rows, 0);
        assert_eq!(p2.left_matched_rows, 3);
        assert_eq!(p2.left_unmatched_rows, 0);
    }

    #[test]
    fn custom_condition_computes_counts_without_key_lists() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE events (id INT, ts INT);
            INSERT INTO events VALUES (1, 10), (2, 25), (3, 50);
            CREATE TABLE windows (start_ts INT, end_ts INT, label VARCHAR);
            INSERT INTO windows VALUES (0, 20, 'w1'), (10, 30, 'w2'), (15, 30, 'w3');
            "#,
        )
        .expect("seed tables");

        let mut req = JoinProfileRequest::new("events", "windows", JoinKind::Left, vec![]);
        req.custom_condition =
            Some("events.ts >= windows.start_ts AND events.ts < windows.end_ts".to_string());

        let profile =
            compute_join_profile_on_conn(&conn, &req, ProfileScope::VerifiedFullData).unwrap();
        assert!(profile.is_custom_condition);
        assert_eq!(profile.left_total_rows, 3);
        assert_eq!(profile.left_matched_rows, 2);
        assert_eq!(profile.left_unmatched_rows, 1);
        assert_eq!(profile.right_total_rows, 3);
        assert_eq!(profile.right_matched_rows, 3);
        assert_eq!(profile.right_unmatched_rows, 0);
        assert_eq!(profile.matched_output_rows, 4);
        assert_eq!(profile.output_rows, 5);
        assert_eq!(profile.left_extra_rows, 2);
        assert!(profile.has_fanout_warning(JoinKind::Left));
        assert!(profile.left_unmatched.is_empty());
        assert!(profile.right_unmatched.is_empty());
        assert!(profile.matched_keys.is_empty());
        assert!(profile.top_duplicate_keys.is_empty());
        assert_eq!(profile.normalise_recovery_rows, 0);
    }

    #[test]
    fn diagnostic_subgrid_query_returns_expected_dropped_and_duplicate_rows() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE cities (city VARCHAR, country VARCHAR);
            INSERT INTO cities VALUES
                ('Paris', 'France'),
                ('NYC', 'United States'),
                ('Berlin', 'Germany');
            CREATE TABLE countries (name VARCHAR, code VARCHAR);
            INSERT INTO countries VALUES
                ('France', 'FR1'),
                ('France', 'FR2'),
                ('Germany', 'DE'),
                ('Antarctica', 'AQ');
            "#,
        )
        .expect("seed tables");

        let req = JoinProfileRequest::new(
            "cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );

        let right_unmatched_sql =
            diagnostic_subgrid_query(&req, JoinGridTab::RightUnmatched, 100).expect("sql");
        let cols = describe_query_columns(&conn, &right_unmatched_sql).unwrap();
        assert_eq!(
            cols.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            vec!["name", "code"]
        );
        let mut stmt = conn.prepare(&right_unmatched_sql).unwrap();
        let names: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(names, vec!["Antarctica"]);

        let dup_sql = diagnostic_subgrid_query(&req, JoinGridTab::DuplicateKeys, 100).expect("sql");
        let dup_cols = describe_query_columns(&conn, &dup_sql).unwrap();
        assert_eq!(
            dup_cols.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            vec!["name", "code"]
        );
        let mut dup_stmt = conn.prepare(&dup_sql).unwrap();
        let dup_rows: Vec<(String, String)> = dup_stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            dup_rows,
            vec![
                ("France".to_string(), "FR1".to_string()),
                ("France".to_string(), "FR2".to_string()),
            ]
        );

        // Surviving slice predicates
        assert_eq!(
            surviving_slice_predicate(
                JoinKind::Left,
                JoinGridTab::LeftUnmatched,
                &["country".to_string()],
                &["countries_name".to_string()],
            ),
            Some("\"countries_name\" IS NULL".to_string())
        );
        assert_eq!(
            surviving_slice_predicate(
                JoinKind::Inner,
                JoinGridTab::Matched,
                &["country".to_string()],
                &["countries_name".to_string()],
            ),
            None
        );
    }

    #[test]
    fn describe_query_columns_detects_column_set_and_types() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE a (id BIGINT, name VARCHAR);
            CREATE TABLE b (id BIGINT, score DOUBLE);
            "#,
        )
        .expect("seed tables");

        let cols = describe_query_columns(
            &conn,
            r#"SELECT a.id, a.name, b.score AS b_score FROM a LEFT JOIN b ON a.id = b.id;"#,
        )
        .unwrap();
        assert_eq!(
            cols,
            vec![
                ("id".to_string(), "BIGINT".to_string()),
                ("name".to_string(), "VARCHAR".to_string()),
                ("b_score".to_string(), "DOUBLE".to_string()),
            ]
        );
    }

    #[test]
    fn composite_keys_and_right_join_fanout() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE l (region VARCHAR, code INT);
            INSERT INTO l VALUES ('EU', 1), ('EU', 1), ('US', NULL);
            CREATE TABLE r (region VARCHAR, code INT);
            INSERT INTO r VALUES ('EU', 1), ('APAC', 2);
            "#,
        )
        .expect("seed tables");

        let req = JoinProfileRequest::new(
            "l",
            "r",
            JoinKind::Right,
            vec![
                JoinClause::new("region", "region"),
                JoinClause::new("code", "code"),
            ],
        );
        let profile =
            compute_join_profile_on_conn(&conn, &req, ProfileScope::VerifiedFullData).unwrap();
        assert_eq!(profile.left_null_key_rows, 1);
        assert_eq!(profile.right_matched_rows, 1);
        assert_eq!(profile.right_unmatched_rows, 1);
        assert_eq!(profile.matched_output_rows, 2);
        assert_eq!(profile.output_rows, 3);
        assert_eq!(profile.right_extra_rows, 1);
        assert!(profile.has_fanout_warning(JoinKind::Right));
        assert_eq!(profile.top_duplicate_keys.len(), 1);
        assert_eq!(profile.top_duplicate_keys[0].display_value, "EU · 1");
        assert_eq!(profile.top_duplicate_keys[0].multiplicity, 2);
    }

    #[test]
    fn compute_join_profile_in_db_and_warm_preview_hooks() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db_path = tmp.path().join("protocol.duckdb");
        {
            let conn = Connection::open(&db_path).expect("open db");
            conn.execute_batch(
                r#"
                CREATE TABLE cities (country VARCHAR);
                INSERT INTO cities VALUES ('France'), ('United States');
                CREATE TABLE countries (name VARCHAR);
                INSERT INTO countries VALUES ('France'), ('United States of America');
                "#,
            )
            .expect("seed db");
        }

        let req = JoinProfileRequest::new(
            "cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        let verified = compute_join_profile_in_db(&db_path, &req).unwrap();
        assert_eq!(verified.scope, ProfileScope::VerifiedFullData);
        assert_eq!(verified.left_matched_rows, 1);
        assert_eq!(verified.left_unmatched_rows, 1);

        let sampled = crate::preview::sample_join_candidates_in_db(
            &db_path,
            &crate::preview::JoinSampleRequest {
                left_table: "cities",
                right_table: "countries",
                ..Default::default()
            },
        )
        .expect("sample_join_candidates_in_db");
        assert_eq!(sampled.pairs.len(), 1);
        assert_eq!(sampled.pairs[0].left_in_right, 1);

        let left_csv = tmp.path().join("cities.csv");
        let right_csv = tmp.path().join("countries.csv");
        std::fs::write(&left_csv, "country\nFrance\nUnited States\n").unwrap();
        std::fs::write(&right_csv, "name\nFrance\nUnited States of America\n").unwrap();

        let warm = WarmPreview::open(
            &left_csv,
            FileReader::Csv,
            "cities",
            &[(
                "countries".to_string(),
                PreviewOp::ReadFile {
                    path: right_csv,
                    reader: FileReader::Csv,
                },
            )],
            10 * 1024 * 1024,
        )
        .expect("open warm preview");

        let draft = warm
            .compute_join_profile(&req, &PreviewStop::default())
            .expect("warm profile");
        assert_eq!(draft.scope, ProfileScope::DraftPreview);
        assert_eq!(draft.left_matched_rows, 1);

        let stopped = PreviewStop::default();
        stopped.stop();
        assert_eq!(
            warm.compute_join_profile(&req, &stopped),
            Err(PreviewRefusal::Superseded)
        );

        let cols = warm
            .describe_sql_columns(
                r#"SELECT cities.country, countries.name FROM cities LEFT JOIN countries ON cities.country = countries.name"#,
            )
            .expect("describe on warm");
        assert_eq!(cols.len(), 2);
        assert_eq!(cols[0].0, "country");
        assert_eq!(cols[1].0, "name");
    }

    #[test]
    fn fuzzy_matcher_handles_multibyte_utf8_and_caps_at_500_deterministically() {
        let mut candidates: Vec<String> = (0..520)
            .map(|i| format!("Candidate {i:03} — 東京"))
            .collect();
        candidates[0] = "Côte d'Ivoire".to_string();
        candidates[1] = "München (Bayern)".to_string();
        candidates[510] = "Côte d'Ivoire Exact".to_string();

        let hits = rank_fuzzy_suggestions("Cote d'Ivoire", &candidates);
        assert!(
            hits.iter().any(|h| h.target == "Côte d'Ivoire"),
            "expected Côte d'Ivoire in hits: {hits:?}"
        );
        // Entry at index 510 must be excluded by the 500-candidate cap.
        assert!(
            !hits.iter().any(|h| h.target == "Côte d'Ivoire Exact"),
            "candidate beyond cap 500 must not be considered: {hits:?}"
        );
        assert!(hits.len() <= MAX_FUZZY_SUGGESTIONS);
        assert!(hits.iter().all(|h| h.score >= FUZZY_SUGGESTION_THRESHOLD));

        let munich = rank_fuzzy_suggestions("München", &candidates);
        assert_eq!(
            munich.first().map(|h| h.target.as_str()),
            Some("München (Bayern)")
        );
    }

    #[test]
    fn all_normalise_flags_quoted_identifiers_empty_tables_and_cte_describe() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE "order items" ("country name" VARCHAR, amount INT);
            INSERT INTO "order items" VALUES
                ('  Côte  d''Ivoire  ', 10),
                ('Drop''Me', 5);
            CREATE TABLE "select" ("name" VARCHAR, code VARCHAR);
            INSERT INTO "select" VALUES
                ('cote d''ivoire', 'CI1'),
                ('COTE D''IVOIRE', 'CI2'),
                ('Antarctica', 'AQ');
            CREATE TABLE empty_l (k VARCHAR);
            CREATE TABLE empty_r (k VARCHAR);
            "#,
        )
        .expect("seed tables");

        let mut req = JoinProfileRequest::new(
            "order items",
            "select",
            JoinKind::Left,
            vec![JoinClause::new("country name", "name")],
        );
        req.cleaning
            .left_exclude_values
            .insert("country name".to_string(), vec!["Drop'Me".to_string()]);
        req.cleaning.normalise = JoinNormaliseFlags {
            trim_spaces: true,
            ignore_case: true,
            strip_accents: true,
            ignore_whitespace: true,
        };

        let profile =
            compute_join_profile_on_conn(&conn, &req, ProfileScope::VerifiedFullData).unwrap();
        assert_eq!(profile.left_total_rows, 1);
        assert_eq!(profile.left_matched_rows, 1);
        assert_eq!(profile.matched_output_rows, 2);
        assert_eq!(profile.left_extra_rows, 1);
        assert!(profile.has_fanout_warning(JoinKind::Left));

        // Diagnostic sub-grids under active symmetric normalisation must strip helper cols.
        let dup_sql = diagnostic_subgrid_query(&req, JoinGridTab::DuplicateKeys, 50).unwrap();
        let dup_cols = describe_query_columns(&conn, &dup_sql).unwrap();
        assert_eq!(
            dup_cols.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            vec!["name", "code"]
        );
        let mut stmt = conn.prepare(&dup_sql).unwrap();
        let dup_codes: Vec<String> = stmt
            .query_map([], |r| r.get(1))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(dup_codes.len(), 2);

        let ru_sql = diagnostic_subgrid_query(&req, JoinGridTab::RightUnmatched, 50).unwrap();
        let ru_cols = describe_query_columns(&conn, &ru_sql).unwrap();
        assert_eq!(
            ru_cols.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            vec!["name", "code"]
        );
        let mut ru_stmt = conn.prepare(&ru_sql).unwrap();
        let ru_names: Vec<String> = ru_stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(ru_names, vec!["Antarctica"]);

        // Empty tables must not divide by zero or produce NaN.
        let empty_req = JoinProfileRequest::new(
            "empty_l",
            "empty_r",
            JoinKind::Left,
            vec![JoinClause::new("k", "k")],
        );
        let empty =
            compute_join_profile_on_conn(&conn, &empty_req, ProfileScope::DraftPreview).unwrap();
        assert_eq!(empty.left_total_rows, 0);
        assert_eq!(empty.output_rows, 0);
        assert!((empty.matched_fanout_ratio - 1.0).abs() < 1e-9);
        assert!(!empty.left_match_pct().is_nan());

        // DESCRIBE on a WITH ... SELECT CTE query.
        let cte_cols = describe_query_columns(
            &conn,
            r#"WITH c AS (SELECT "name", code FROM "select") SELECT * FROM c;"#,
        )
        .unwrap();
        assert_eq!(
            cte_cols,
            vec![
                ("name".to_string(), "VARCHAR".to_string()),
                ("code".to_string(), "VARCHAR".to_string()),
            ]
        );
    }

    #[test]
    fn full_join_matched_slice_requires_both_probe_sides() {
        let empty: Vec<String> = Vec::new();
        let left_one = vec!["l_id".to_string()];
        let right_one = vec!["r_id".to_string()];
        let left_two = vec!["l_a".to_string(), "l_b".to_string()];
        let right_two = vec!["r_a".to_string(), "r_b".to_string()];

        assert_eq!(
            surviving_slice_predicate(JoinKind::Full, JoinGridTab::Matched, &empty, &right_one),
            None
        );
        assert_eq!(
            surviving_slice_predicate(JoinKind::Full, JoinGridTab::Matched, &left_one, &empty),
            None
        );
        assert_eq!(
            surviving_slice_predicate(JoinKind::Full, JoinGridTab::Matched, &left_one, &right_one),
            Some("\"l_id\" IS NOT NULL AND \"r_id\" IS NOT NULL".to_string())
        );
        assert_eq!(
            surviving_slice_predicate(JoinKind::Full, JoinGridTab::Matched, &left_two, &right_two),
            Some(
                "(\"l_a\" IS NOT NULL OR \"l_b\" IS NOT NULL) AND (\"r_a\" IS NOT NULL OR \"r_b\" IS NOT NULL)"
                    .to_string()
            )
        );
    }

    #[test]
    fn custom_condition_and_right_join_duplicate_subgrid_queries_execute() {
        let conn = mem_conn();
        conn.execute_batch(
            r#"
            CREATE TABLE events (id INT, ts INT);
            INSERT INTO events VALUES (1, 10), (2, 25), (3, 50);
            CREATE TABLE windows (start_ts INT, end_ts INT, label VARCHAR);
            INSERT INTO windows VALUES (0, 20, 'w1'), (15, 30, 'w2'), (100, 120, 'w_unmatched');

            CREATE TABLE left_items (k VARCHAR, tag VARCHAR);
            INSERT INTO left_items VALUES ('DUP', 'L1'), ('DUP', 'L2'), ('UNIQUE', 'L3');
            CREATE TABLE right_items (k VARCHAR, val INT);
            INSERT INTO right_items VALUES ('DUP', 10), ('UNIQUE', 20), ('ONLY_R', 30);
            "#,
        )
        .expect("seed tables");

        // Custom condition: Matched (Anti join), LeftUnmatched (Inner join), RightUnmatched (Left join).
        let cond = Some("events.ts >= windows.start_ts AND events.ts < windows.end_ts".to_string());

        let mut anti_req = JoinProfileRequest::new("events", "windows", JoinKind::Anti, vec![]);
        anti_req.custom_condition.clone_from(&cond);
        let matched_sql =
            diagnostic_subgrid_query(&anti_req, JoinGridTab::Matched, 50).expect("matched sql");
        assert_eq!(
            describe_query_columns(&conn, &matched_sql)
                .unwrap()
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            vec!["id", "ts"]
        );
        let mut stmt = conn.prepare(&matched_sql).unwrap();
        let mut matched_ids: Vec<i32> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        matched_ids.sort_unstable();
        assert_eq!(matched_ids, vec![1, 2]);

        let mut inner_req = JoinProfileRequest::new("events", "windows", JoinKind::Inner, vec![]);
        inner_req.custom_condition.clone_from(&cond);
        let left_unmatched_sql =
            diagnostic_subgrid_query(&inner_req, JoinGridTab::LeftUnmatched, 50)
                .expect("left unmatched sql");
        let mut lu_stmt = conn.prepare(&left_unmatched_sql).unwrap();
        let lu_ids: Vec<i32> = lu_stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(lu_ids, vec![3]);

        let mut left_req = JoinProfileRequest::new("events", "windows", JoinKind::Left, vec![]);
        left_req.custom_condition = cond;
        let right_unmatched_sql =
            diagnostic_subgrid_query(&left_req, JoinGridTab::RightUnmatched, 50)
                .expect("right unmatched sql");
        assert_eq!(
            describe_query_columns(&conn, &right_unmatched_sql)
                .unwrap()
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            vec!["start_ts", "end_ts", "label"]
        );
        let mut ru_stmt = conn.prepare(&right_unmatched_sql).unwrap();
        let ru_labels: Vec<String> = ru_stmt
            .query_map([], |r| r.get(2))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(ru_labels, vec!["w_unmatched"]);
        assert_eq!(
            diagnostic_subgrid_query(&left_req, JoinGridTab::DuplicateKeys, 50),
            None
        );

        // Right join DuplicateKeys inspects duplicating rows on the left table.
        let right_dup_req = JoinProfileRequest::new(
            "left_items",
            "right_items",
            JoinKind::Right,
            vec![JoinClause::new("k", "k")],
        );
        assert_eq!(
            diagnostic_subgrid_source_table(&right_dup_req, JoinGridTab::DuplicateKeys),
            Some("left_items")
        );
        let right_dup_sql =
            diagnostic_subgrid_query(&right_dup_req, JoinGridTab::DuplicateKeys, 50)
                .expect("right dup sql");
        assert_eq!(
            describe_query_columns(&conn, &right_dup_sql)
                .unwrap()
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            vec!["k", "tag"]
        );
        let mut rd_stmt = conn.prepare(&right_dup_sql).unwrap();
        let mut rd_tags: Vec<String> = rd_stmt
            .query_map([], |r| r.get(1))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        rd_tags.sort();
        assert_eq!(rd_tags, vec!["L1", "L2"]);
    }

    #[test]
    fn diagnostic_subgrid_query_for_tab_handles_using_key_only_and_null_payload_rows() {
        let conn = Connection::open_in_memory().unwrap();
        // Right table has a single key column (code list) and another table
        // has NULL payload on a matched row: SEMI/ANTI sub-grid queries stay
        // exact without needing a non-key probe column.
        conn.execute_batch(
            "CREATE TABLE orders (code VARCHAR, amount INT); \
             INSERT INTO orders VALUES ('US', 10), ('GB', 20), ('XX', 30); \
             CREATE TABLE codes (code VARCHAR); \
             INSERT INTO codes VALUES ('US'), ('GB'); \
             CREATE TABLE labels (code VARCHAR, label VARCHAR); \
             INSERT INTO labels VALUES ('US', NULL), ('GB', 'United Kingdom');",
        )
        .unwrap();

        let code_req = JoinProfileRequest::new(
            "orders",
            "codes",
            JoinKind::Left,
            vec![JoinClause::new("code", "code")],
        );
        let matched_sql =
            diagnostic_subgrid_query_for_tab(&code_req, JoinGridTab::Matched, 100).unwrap();
        let mut stmt = conn.prepare(&matched_sql).unwrap();
        let matched: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(matched, vec!["US", "GB"]);

        let unmatched_sql =
            diagnostic_subgrid_query_for_tab(&code_req, JoinGridTab::LeftUnmatched, 100).unwrap();
        let mut stmt = conn.prepare(&unmatched_sql).unwrap();
        let unmatched: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(unmatched, vec!["XX"]);

        // Even when the matched right row carries NULL in its non-key column,
        // `Matched` still includes it and `LeftUnmatched` excludes it.
        let label_req = JoinProfileRequest::new(
            "orders",
            "labels",
            JoinKind::Left,
            vec![JoinClause::new("code", "code")],
        );
        let matched_null_sql =
            diagnostic_subgrid_query_for_tab(&label_req, JoinGridTab::Matched, 100).unwrap();
        let mut stmt = conn.prepare(&matched_null_sql).unwrap();
        let matched_null: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(matched_null, vec!["US", "GB"]);
    }
}
