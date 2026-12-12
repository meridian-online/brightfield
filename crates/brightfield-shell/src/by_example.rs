//! **Derive column by example**: propose a DuckDB SQL expression from typed
//! examples of desired output values, preview it live through `derive-column`,
//! and keep/save it as a standard `derive-column` step through arc.
//!
//! Starting `derive-by-example` (`⇧B` in the grid, Data › Derive column by
//! example…, the Shape ribbon tab, or the command palette) samples up to
//! [`MAX_SAMPLE_ROWS`] rows from the table in front and opens this form in the
//! inspector's Operation section. As the analyst types desired outputs beside
//! sample rows, [`synthesize`] infers ranked DuckDB SQL expressions matching
//! the provided examples. The selected expression is previewed live on the
//! full table via `derive-column` (`DraftReads`) and kept as a normal
//! `derive-column` step.

use std::collections::{BTreeMap, BTreeSet};

use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};
use meridian_egui::{list_row, ListRow, RowHeight};

use crate::design::Mode;
use crate::operation_ui::Draft;
use crate::protocol::ui_font;

/// The registry verb that opens the derive-by-example form.
pub const DERIVE_BY_EXAMPLE_VERB: &str = "derive-by-example";

/// The heading drawn over the form in the inspector's Operation section.
pub const BY_EXAMPLE_TITLE: &str = "Derive column by example";

/// Maximum sample rows shown in the example table.
pub const MAX_SAMPLE_ROWS: usize = 6;

/// Maximum candidate expressions returned by [`synthesize`].
pub const MAX_CANDIDATES: usize = 5;

/// Common delimiters tried when splitting a column by example.
const DELIMITERS: [char; 10] = [' ', ',', '-', '_', '/', '.', '@', ':', '|', ';'];

/// Maximum height of the scrollable example list in the inspector rail.
const EXAMPLES_MAX_HEIGHT: f32 = 190.0;

/// Maximum height of the scrollable source-column picker.
const COLUMN_PICKER_MAX_HEIGHT: f32 = 108.0;

/// Sampled table columns, storage types, and rows for starting a
/// derive-by-example session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ByExampleSample {
    /// Column names in table order.
    pub columns: Vec<String>,
    /// DuckDB storage type name per column (`None` when unknown).
    pub column_types: Vec<Option<String>>,
    /// Sample rows of stored cell strings (`None` for SQL `NULL`).
    pub rows: Vec<Vec<Option<String>>>,
}

/// One sample row paired with the analyst's optional target output text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExampleRow {
    /// Sample values for each column in table order (`None` = SQL `NULL`).
    pub values: Vec<Option<String>>,
    /// Desired output typed by the analyst (`""` means not yet provided).
    pub target: String,
}

/// One proposed DuckDB SQL expression matching every provided example.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// DuckDB SQL expression passed to `derive-column`'s `expression` argument.
    pub sql: String,
    /// Short plain-English description of the inferred rule.
    pub summary: String,
    /// Lower cost ranks first (simpler expressions on the primary column win).
    pub cost: u32,
}

/// What the derive-by-example form asked the host window to do on this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByExampleEvent {
    /// Nothing.
    None,
    /// Examples, column name, or SQL expression changed.
    Changed,
    /// Keep the proposed `derive-column` step.
    Keep,
    /// Drop the form without keeping.
    Cancel,
}

/// The editable state of a derive-by-example session held on [`crate::app::ChartDoc`].
#[derive(Clone, Debug)]
pub struct MakingByExample {
    /// The table in front when the form opened.
    pub table: String,
    /// All column names of the table, in order.
    pub columns: Vec<String>,
    /// DuckDB storage type name per column (`None` when unknown).
    pub column_types: Vec<Option<String>>,
    /// SQL-spelled column names (`column` -> `column` or `"column name"`).
    pub quoted: BTreeMap<String, String>,
    /// Preferred primary column (initially the cursor's column).
    pub primary_column: Option<String>,
    /// Sample rows paired with typed target outputs.
    pub rows: Vec<ExampleRow>,
    /// Ranked SQL candidates matching all non-empty examples.
    pub candidates: Vec<Candidate>,
    /// Index into [`Self::candidates`] currently chosen.
    pub selected_candidate: usize,
    /// The SQL expression previewed and kept as `derive-column`.
    pub expression: String,
    /// Whether the analyst manually edited [`Self::expression`].
    pub expression_manual: bool,
    /// Name of the new derived column.
    pub column_name: String,
    /// Whether the analyst manually edited [`Self::column_name`].
    pub column_name_manual: bool,
    /// Last refusal from arc or DuckDB preview, if any.
    pub refusal: Option<String>,
    /// Whether the latest expression has a settled preview answer.
    pub preview_ready: bool,
    /// Whether sample rows for an unrun step are still loading on a worker.
    pub sample_loading: bool,
    /// Reason sampling an unrun step failed, if the background read errored.
    pub sample_error: Option<String>,
    /// Whether initial focus has been placed on the first example input.
    pub initial_focus_done: bool,
    /// Event raised on the last frame the form drew.
    pub event: ByExampleEvent,
}

impl MakingByExample {
    /// Begin a derive-by-example session over `table` with `columns`, their
    /// DuckDB storage types `column_types`, SQL spellings `quoted`, optional
    /// `primary_column`, and `sample_rows`.
    #[must_use]
    pub fn begin(
        table: String,
        columns: Vec<String>,
        column_types: Vec<Option<String>>,
        quoted: BTreeMap<String, String>,
        primary_column: Option<String>,
        sample_rows: Vec<Vec<Option<String>>>,
    ) -> Self {
        let primary = if columns.is_empty() {
            primary_column
        } else {
            primary_column
                .and_then(|cur| {
                    columns
                        .iter()
                        .find(|c| c.eq_ignore_ascii_case(&cur))
                        .cloned()
                })
                .or_else(|| columns.first().cloned())
        };
        let rows = sample_rows
            .into_iter()
            .take(MAX_SAMPLE_ROWS)
            .map(|values| ExampleRow {
                values,
                target: String::new(),
            })
            .collect();
        let column_name = free_name("derived", &columns);
        Self {
            table,
            columns,
            column_types,
            quoted,
            primary_column: primary,
            rows,
            candidates: Vec::new(),
            selected_candidate: 0,
            expression: String::new(),
            expression_manual: false,
            column_name,
            column_name_manual: false,
            refusal: None,
            preview_ready: false,
            sample_loading: false,
            sample_error: None,
            initial_focus_done: false,
            event: ByExampleEvent::None,
        }
    }

    /// Populate columns, types, and sample rows once a background sample read
    /// for an unrun step table completes.
    pub fn apply_sample(&mut self, sample: ByExampleSample, quoted: BTreeMap<String, String>) {
        self.sample_loading = false;
        self.sample_error = None;
        if sample.columns.is_empty() {
            return;
        }
        let primary = self
            .primary_column
            .as_deref()
            .and_then(|cur| {
                sample
                    .columns
                    .iter()
                    .find(|c| c.eq_ignore_ascii_case(cur))
                    .cloned()
            })
            .or_else(|| sample.columns.first().cloned());
        self.columns = sample.columns;
        self.column_types = sample.column_types;
        self.quoted = quoted;
        self.primary_column = primary;
        self.rows = sample
            .rows
            .into_iter()
            .take(MAX_SAMPLE_ROWS)
            .map(|values| ExampleRow {
                values,
                target: String::new(),
            })
            .collect();
        if !self.column_name_manual && self.expression.trim().is_empty() {
            self.column_name = free_name("derived", &self.columns);
        }
    }

    /// Number of sample rows that currently carry a non-empty typed example.
    #[must_use]
    pub fn example_count(&self) -> usize {
        self.rows.iter().filter(|r| !r.target.is_empty()).count()
    }

    /// Re-run synthesis over the current examples and update the candidate list.
    /// When the analyst has manually edited the expression, that text is kept
    /// until they click a candidate or clear the expression field.
    pub fn resynthesize(&mut self) {
        self.candidates = synthesize(
            &self.columns,
            &self.column_types,
            &self.quoted,
            self.primary_column.as_deref(),
            &self.rows,
        );
        self.selected_candidate = 0;
        if self.expression_manual && !self.expression.trim().is_empty() {
            return;
        }
        self.expression_manual = false;
        if let Some(best) = self.candidates.first() {
            self.expression = best.sql.clone();
            if !self.column_name_manual {
                self.column_name = suggest_column_name(&self.expression, &self.columns);
            }
        } else {
            self.expression.clear();
            if self.example_count() == 0 && !self.column_name_manual {
                self.column_name = free_name("derived", &self.columns);
            }
        }
    }

    /// Choose candidate `index` from [`Self::candidates`].
    pub fn select_candidate(&mut self, index: usize) {
        if let Some(cand) = self.candidates.get(index) {
            self.selected_candidate = index;
            self.expression = cand.sql.clone();
            self.expression_manual = false;
            if !self.column_name_manual {
                self.column_name = suggest_column_name(&self.expression, &self.columns);
            }
        }
    }

    /// Build a standard `derive-column` [`Draft`] when both column name and
    /// expression are non-empty.
    #[must_use]
    pub fn derive_draft(&self) -> Option<Draft> {
        let col = self.column_name.trim();
        let expr = self.expression.trim();
        if col.is_empty() || expr.is_empty() {
            return None;
        }
        let mut draft = Draft::empty("derive-column");
        draft.on = Some(self.table.clone());
        draft.set("column", col.to_string());
        draft.set("expression", expr.to_string());
        Some(draft)
    }
}

/// Stable widget id for the new column name field.
#[must_use]
pub fn column_name_id() -> egui::Id {
    egui::Id::new("by-example-column-name")
}

/// Stable widget id for the SQL expression field.
#[must_use]
pub fn expression_id() -> egui::Id {
    egui::Id::new("by-example-expression")
}

/// Stable widget id for example row `index`.
#[must_use]
pub fn example_row_id(index: usize) -> egui::Id {
    egui::Id::new(format!("by-example-row-{index}"))
}

/// Slug an expression into a free column name, following `derive-column`'s
/// naming convention.
fn suggest_column_name(expression: &str, existing: &[String]) -> String {
    let mut slug = String::new();
    for c in expression.chars() {
        if c.is_alphanumeric() || c == '_' {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('_') {
            slug.push('_');
        }
    }
    let cut: String = slug.trim_matches('_').chars().take(30).collect();
    let base = match cut.trim_end_matches('_') {
        "" => "derived",
        name => name,
    };
    free_name(base, existing)
}

fn free_name(base: &str, existing: &[String]) -> String {
    let taken = |name: &str| existing.iter().any(|c| c.eq_ignore_ascii_case(name));
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|cand| !taken(cand))
        .unwrap_or_else(|| format!("{base}_2"))
}

fn sql_str(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn quote_col(name: &str, quoted: &BTreeMap<String, String>) -> String {
    quoted
        .get(name)
        .cloned()
        .unwrap_or_else(|| format!("\"{}\"", name.replace('"', "\"\"")))
}

/// Whether a DuckDB storage type name is a string column that needs no
/// `CAST(... AS VARCHAR)` before string functions in DuckDB 1.2+.
fn is_varchar_storage(storage: &str) -> bool {
    matches!(
        storage.trim().to_ascii_uppercase().as_str(),
        "VARCHAR" | "TEXT" | "STRING" | "CHAR" | "BPCHAR"
    )
}

/// Whether a DuckDB storage type name is numeric and supports arithmetic.
fn is_numeric_storage(storage: &str) -> bool {
    let upper = storage.trim().to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or(&upper).trim();
    matches!(
        base,
        "TINYINT"
            | "SMALLINT"
            | "INTEGER"
            | "INT"
            | "INT4"
            | "BIGINT"
            | "INT8"
            | "HUGEINT"
            | "UTINYINT"
            | "USMALLINT"
            | "UINTEGER"
            | "UBIGINT"
            | "UHUGEINT"
            | "FLOAT"
            | "FLOAT4"
            | "REAL"
            | "DOUBLE"
            | "FLOAT8"
            | "DECIMAL"
            | "NUMERIC"
    )
}

fn col_as_varchar(col_sql: &str, needs_cast: bool) -> String {
    if needs_cast {
        format!("CAST({col_sql} AS VARCHAR)")
    } else {
        col_sql.to_string()
    }
}

fn title_case_single(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase()),
        None => String::new(),
    }
}

fn title_case_words(text: &str) -> String {
    text.trim_matches(' ')
        .split(' ')
        .map(title_case_single)
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Copy)]
enum UnaryOp {
    Identity,
    Trim,
    Lower,
    Upper,
    LowerTrim,
    UpperTrim,
    Capitalise,
    TitleCase,
}

impl UnaryOp {
    const ALL: [Self; 8] = [
        Self::Identity,
        Self::Trim,
        Self::Lower,
        Self::Upper,
        Self::LowerTrim,
        Self::UpperTrim,
        Self::Capitalise,
        Self::TitleCase,
    ];

    const BASE: [Self; 4] = [Self::Identity, Self::Trim, Self::Lower, Self::Upper];

    fn eval(self, input: &str) -> String {
        match self {
            Self::Identity => input.to_string(),
            Self::Trim => input.trim_matches(' ').to_string(),
            Self::Lower => input.to_lowercase(),
            Self::Upper => input.to_uppercase(),
            Self::LowerTrim => input.trim_matches(' ').to_lowercase(),
            Self::UpperTrim => input.trim_matches(' ').to_uppercase(),
            Self::Capitalise => title_case_single(input),
            Self::TitleCase => title_case_words(input),
        }
    }

    fn sql(self, text_expr: &str) -> String {
        match self {
            Self::Identity => text_expr.to_string(),
            Self::Trim => format!("trim({text_expr})"),
            Self::Lower => format!("lower({text_expr})"),
            Self::Upper => format!("upper({text_expr})"),
            Self::LowerTrim => format!("lower(trim({text_expr}))"),
            Self::UpperTrim => format!("upper(trim({text_expr}))"),
            Self::Capitalise => {
                format!("upper(left({text_expr}, 1)) || lower(substr({text_expr}, 2))")
            }
            Self::TitleCase => format!(
                "list_aggregate(list_transform(string_split(trim({text_expr}), ' '), w -> upper(left(w, 1)) || lower(substr(w, 2))), 'string_agg', ' ')"
            ),
        }
    }

    const fn cost(self) -> u32 {
        match self {
            Self::Identity => 10,
            Self::Trim | Self::Lower | Self::Upper => 12,
            Self::LowerTrim | Self::UpperTrim => 15,
            Self::Capitalise => 18,
            Self::TitleCase => 20,
        }
    }

    fn summary(self, col: &str) -> String {
        match self {
            Self::Identity => format!("Copy {col}"),
            Self::Trim => format!("Trim whitespace on {col}"),
            Self::Lower => format!("Lower-case {col}"),
            Self::Upper => format!("Upper-case {col}"),
            Self::LowerTrim => format!("Trim and lower-case {col}"),
            Self::UpperTrim => format!("Trim and upper-case {col}"),
            Self::Capitalise => format!("Capitalise {col}"),
            Self::TitleCase => format!("Title-case words in {col}"),
        }
    }
}

fn gcd(mut a: i64, mut b: i64) -> i64 {
    a = a.abs();
    b = b.abs();
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

/// Represent `v` as a reduced small-denominator fraction `(num, den)` when
/// exact within `1e-9` (denominators `1..=100` plus `1000`).
fn small_rational(v: f64) -> Option<(i64, i64)> {
    if !v.is_finite() {
        return None;
    }
    for den in (1i64..=100).chain(std::iter::once(1000)) {
        let scaled = v * (den as f64);
        let num = scaled.round();
        if num.abs() < 1e12 && (scaled - num).abs() < 1e-9 {
            #[allow(clippy::cast_possible_truncation)]
            let n = num as i64;
            let g = gcd(n, den);
            return Some((n / g, den / g));
        }
    }
    None
}

/// Format a floating-point constant with full round-trip precision (`100` not
/// `100.0`, without lossy decimal truncation).
fn format_sql_number(v: f64) -> String {
    let rounded = v.round();
    if (v - rounded).abs() < 1e-12 && rounded.abs() < 1e15 {
        #[allow(clippy::cast_possible_truncation)]
        let int = rounded as i64;
        return int.to_string();
    }
    if v == 0.0 {
        return "0".to_string();
    }
    v.to_string()
}

/// Whether `text` is a plain finite decimal literal without leading zeros
/// (`42`, `-3.14`, `0`, `0.5`) that can sit bare in SQL without changing its
/// value or turning into an identifier (`NaN`, `Inf`) or dropping leading zeros
/// (`007`).
fn is_plain_numeric_literal(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let unsigned = trimmed.strip_prefix('-').unwrap_or(trimmed);
    if unsigned.is_empty() {
        return false;
    }
    let (int_part, frac_part) = match unsigned.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (unsigned, None),
    };
    if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if int_part.len() > 1 && int_part.starts_with('0') {
        return false;
    }
    if let Some(frac) = frac_part {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    trimmed.parse::<f64>().is_ok_and(f64::is_finite)
}

fn format_linear_sql(col_sql: &str, a: f64, b: f64) -> String {
    if let (Some((an, ad)), Some((bn, bd))) = (small_rational(a), small_rational(b)) {
        if an == 0 {
            return if bd == 1 {
                bn.to_string()
            } else {
                format!("{bn} / {bd}")
            };
        }
        if ad > 1 && bd == ad && bn != 0 {
            if bn % an == 0 {
                let offset = bn / an;
                let inner = if offset > 0 {
                    format!("({col_sql} + {offset})")
                } else {
                    format!("({col_sql} - {})", -offset)
                };
                return if an == 1 {
                    format!("{inner} / {ad}")
                } else if an == -1 {
                    format!("-{inner} / {ad}")
                } else {
                    format!("{inner} * {an} / {ad}")
                };
            }
            let mul = if an == 1 {
                col_sql.to_string()
            } else if an == -1 {
                format!("-{col_sql}")
            } else {
                format!("{col_sql} * {an}")
            };
            let expr = if bn > 0 {
                format!("({mul} + {bn})")
            } else {
                format!("({mul} - {})", -bn)
            };
            return format!("{expr} / {ad}");
        }
        let scale = if ad == 1 {
            if an == 1 {
                col_sql.to_string()
            } else if an == -1 {
                format!("-{col_sql}")
            } else {
                format!("{col_sql} * {an}")
            }
        } else if an == 1 {
            format!("{col_sql} / {ad}")
        } else if an == -1 {
            format!("-{col_sql} / {ad}")
        } else {
            format!("{col_sql} * {an} / {ad}")
        };
        if bn == 0 {
            return scale;
        }
        let b_str = if bd == 1 {
            bn.abs().to_string()
        } else {
            format!("{} / {bd}", bn.abs())
        };
        return if bn > 0 {
            format!("{scale} + {b_str}")
        } else {
            format!("{scale} - {b_str}")
        };
    }
    let scale = if (a - 1.0).abs() < 1e-12 {
        col_sql.to_string()
    } else if (a + 1.0).abs() < 1e-12 {
        format!("-{col_sql}")
    } else if a != 0.0 {
        format!("{col_sql} * {}", format_sql_number(a))
    } else {
        "0".to_string()
    };
    if b.abs() < 1e-12 {
        scale
    } else if b > 0.0 {
        format!("{scale} + {}", format_sql_number(b))
    } else {
        format!("{scale} - {}", format_sql_number(-b))
    }
}

/// An atomic expression over one input row, used by token-program and
/// multi-column template synthesis.
#[derive(Clone)]
struct Atom {
    sql: String,
    values: Vec<String>,
    cost: u32,
    col_idx: usize,
}

#[derive(Clone)]
enum Segment {
    Literal(String),
    Atom(usize),
}

/// Immutable parameters for recursive template decomposition across example rows.
struct TemplateSearch<'a> {
    target0: &'a str,
    atoms: &'a [Atom],
    targets: &'a [&'a str],
    max_atoms: usize,
    require_distinct_cols: bool,
}

impl TemplateSearch<'_> {
    /// Recursively decompose `target0` into alternating literals and [`Atom`]
    /// references, verifying assembled templates against the active rows.
    fn run(
        &self,
        pos: usize,
        chosen: &mut Vec<Segment>,
        used_atoms: usize,
        out: &mut Vec<(String, u32)>,
    ) {
        if out.len() >= 12 {
            return;
        }
        // Try finishing with a trailing literal (or exact end).
        if used_atoms > 0 {
            let mut complete = chosen.clone();
            if pos < self.target0.len() {
                complete.push(Segment::Literal(self.target0[pos..].to_string()));
            }
            let distinct_cols: BTreeSet<usize> = complete
                .iter()
                .filter_map(|seg| match seg {
                    Segment::Atom(i) => Some(self.atoms[*i].col_idx),
                    Segment::Literal(_) => None,
                })
                .collect();
            if (!self.require_distinct_cols || distinct_cols.len() >= 2)
                && matches_all_rows(&complete, self.atoms, self.targets)
            {
                let (sql, cost) = render_template(&complete, self.atoms);
                out.push((sql, cost));
            }
        }
        if used_atoms >= self.max_atoms || pos >= self.target0.len() {
            return;
        }
        for (idx, atom) in self.atoms.iter().enumerate() {
            let needle = &atom.values[0];
            if needle.is_empty() {
                continue;
            }
            if let Some(rel) = self.target0[pos..].find(needle.as_str()) {
                let start = pos + rel;
                let end = start + needle.len();
                let before_len = chosen.len();
                if start > pos {
                    chosen.push(Segment::Literal(self.target0[pos..start].to_string()));
                }
                chosen.push(Segment::Atom(idx));
                self.run(end, chosen, used_atoms + 1, out);
                chosen.truncate(before_len);
            }
        }
    }
}

fn matches_all_rows(segments: &[Segment], atoms: &[Atom], targets: &[&str]) -> bool {
    for (row_idx, want) in targets.iter().enumerate() {
        let mut built = String::new();
        for seg in segments {
            match seg {
                Segment::Literal(lit) => built.push_str(lit),
                Segment::Atom(i) => built.push_str(&atoms[*i].values[row_idx]),
            }
        }
        if built != *want {
            return false;
        }
    }
    true
}

fn render_template(segments: &[Segment], atoms: &[Atom]) -> (String, u32) {
    let mut parts = Vec::new();
    let mut cost = 24u32;
    for seg in segments {
        match seg {
            Segment::Literal(lit) => {
                parts.push(sql_str(lit));
                cost += 3;
            }
            Segment::Atom(i) => {
                parts.push(atoms[*i].sql.clone());
                cost += atoms[*i].cost;
            }
        }
    }
    (parts.join(" || "), cost)
}

/// **Infer ranked DuckDB SQL expressions** matching every non-empty example in
/// `rows`. `column_types` carries each column's DuckDB storage type so text
/// families cast non-VARCHAR columns explicitly for DuckDB 1.2+ and numeric
/// families run on numeric storage types. Returns up to [`MAX_CANDIDATES`]
/// deduplicated candidates ordered from simplest to most complex.
#[must_use]
pub fn synthesize(
    columns: &[String],
    column_types: &[Option<String>],
    quoted: &BTreeMap<String, String>,
    primary_column: Option<&str>,
    rows: &[ExampleRow],
) -> Vec<Candidate> {
    let active: Vec<&ExampleRow> = rows.iter().filter(|r| !r.target.is_empty()).collect();
    if active.is_empty() || columns.is_empty() {
        return Vec::new();
    }
    let targets: Vec<&str> = active.iter().map(|r| r.target.as_str()).collect();
    let needs_varchar_cast: Vec<bool> = (0..columns.len())
        .map(|col_idx| {
            column_types
                .get(col_idx)
                .and_then(Option::as_deref)
                .is_none_or(|storage| !is_varchar_storage(storage))
        })
        .collect();
    let is_numeric_col: Vec<bool> = (0..columns.len())
        .map(|col_idx| {
            column_types
                .get(col_idx)
                .and_then(Option::as_deref)
                .is_some_and(is_numeric_storage)
        })
        .collect();

    let mut found: BTreeMap<String, Candidate> = BTreeMap::new();
    let mut record = |sql: String, summary: String, cost: u32| {
        found
            .entry(sql.clone())
            .and_modify(|existing| {
                if cost < existing.cost {
                    existing.cost = cost;
                    existing.summary = summary.clone();
                }
            })
            .or_insert(Candidate { sql, summary, cost });
    };

    // --- Single-column string & numeric families ---
    for (col_idx, col_name) in columns.iter().enumerate() {
        let Some(inputs) = active
            .iter()
            .map(|r| r.values.get(col_idx).and_then(Option::as_deref))
            .collect::<Option<Vec<&str>>>()
        else {
            continue;
        };
        let penalty: u32 = if primary_column.is_some_and(|p| p.eq_ignore_ascii_case(col_name)) {
            0
        } else {
            15
        };
        let col_sql = quote_col(col_name, quoted);
        let text_sql = col_as_varchar(&col_sql, needs_varchar_cast[col_idx]);

        // Family A: Unary string transforms.
        for op in UnaryOp::ALL {
            if inputs
                .iter()
                .zip(&targets)
                .all(|(inp, want)| op.eval(inp) == *want)
            {
                let sql = if matches!(op, UnaryOp::Identity) {
                    col_sql.clone()
                } else {
                    op.sql(&text_sql)
                };
                record(sql, op.summary(col_name), op.cost() + penalty);
            }
        }

        // Family B: Prefix / suffix wrapping around base transforms.
        for op in UnaryOp::BASE {
            let transformed: Vec<String> = inputs.iter().map(|s| op.eval(s)).collect();
            if let Some(pos) = targets[0].find(transformed[0].as_str()) {
                let pre = &targets[0][..pos];
                let suf = &targets[0][pos + transformed[0].len()..];
                if (!pre.is_empty() || !suf.is_empty())
                    && transformed
                        .iter()
                        .zip(&targets)
                        .all(|(val, want)| format!("{pre}{val}{suf}") == *want)
                {
                    let inner = op.sql(&text_sql);
                    let mut pieces = Vec::new();
                    if !pre.is_empty() {
                        pieces.push(sql_str(pre));
                    }
                    pieces.push(inner);
                    if !suf.is_empty() {
                        pieces.push(sql_str(suf));
                    }
                    record(
                        pieces.join(" || "),
                        format!("Wrap {col_name} with fixed text"),
                        op.cost() + 8 + penalty,
                    );
                }
            }
        }

        // Family C: Fixed prefix / suffix / slice / strip length.
        for op in UnaryOp::BASE {
            let transformed: Vec<String> = inputs.iter().map(|s| op.eval(s)).collect();
            let char_lens: Vec<usize> = targets.iter().map(|t| t.chars().count()).collect();
            let first_len = char_lens[0];
            if first_len > 0 && char_lens.iter().all(|&l| l == first_len) {
                if transformed
                    .iter()
                    .zip(&targets)
                    .all(|(val, want)| val.chars().take(first_len).collect::<String>() == *want)
                {
                    let sql = format!("left({}, {first_len})", op.sql(&text_sql));
                    record(
                        sql,
                        format!("First {first_len} characters of {col_name}"),
                        op.cost() + 10 + penalty,
                    );
                }
                if transformed.iter().zip(&targets).all(|(val, want)| {
                    let chars: Vec<char> = val.chars().collect();
                    chars.len() >= first_len
                        && chars[chars.len() - first_len..].iter().collect::<String>() == *want
                }) {
                    let sql = format!("right({}, {first_len})", op.sql(&text_sql));
                    record(
                        sql,
                        format!("Last {first_len} characters of {col_name}"),
                        op.cost() + 11 + penalty,
                    );
                }
                // Fixed middle slice (1-based start > 1).
                let chars0: Vec<char> = transformed[0].chars().collect();
                let want0: Vec<char> = targets[0].chars().collect();
                for start0 in 1..chars0.len() {
                    if start0 + first_len <= chars0.len()
                        && chars0[start0..start0 + first_len] == want0[..]
                        && transformed.iter().zip(&targets).all(|(val, want)| {
                            val.chars().skip(start0).take(first_len).collect::<String>() == *want
                        })
                    {
                        let sql =
                            format!("substr({}, {}, {first_len})", op.sql(&text_sql), start0 + 1);
                        record(
                            sql,
                            format!("Slice {first_len} characters from {col_name}"),
                            op.cost() + 14 + penalty,
                        );
                        break;
                    }
                }
            }
            // Strip fixed leading count `k`.
            let in0_len = transformed[0].chars().count();
            let out0_len = targets[0].chars().count();
            if in0_len > out0_len && out0_len > 0 {
                let k = in0_len - out0_len;
                if transformed
                    .iter()
                    .zip(&targets)
                    .all(|(val, want)| val.chars().skip(k).collect::<String>() == *want)
                {
                    let sql = format!("substr({}, {})", op.sql(&text_sql), k + 1);
                    record(
                        sql,
                        format!("Drop first {k} characters of {col_name}"),
                        op.cost() + 13 + penalty,
                    );
                }
                if transformed.iter().zip(&targets).all(|(val, want)| {
                    let c: Vec<char> = val.chars().collect();
                    c.len() >= k && c[..c.len() - k].iter().collect::<String>() == *want
                }) {
                    let inner = op.sql(&text_sql);
                    let sql = format!("left({inner}, length({inner}) - {k})");
                    record(
                        sql,
                        format!("Drop last {k} characters of {col_name}"),
                        op.cost() + 14 + penalty,
                    );
                }
            }
        }

        // Family D: Single character / delimiter replacement or removal.
        let replace_from: Vec<char> = ['-', '_', ' ', '/', '.', ',', '$', '%', '(', ')', ':']
            .into_iter()
            .filter(|ch| inputs.iter().any(|s| s.contains(*ch)))
            .collect();
        let replace_to: Vec<&str> = ["", " ", "-", "_", "/", ".", ","].to_vec();
        for from_ch in &replace_from {
            let from_s = from_ch.to_string();
            for to_s in &replace_to {
                if *to_s == from_s {
                    continue;
                }
                if inputs
                    .iter()
                    .zip(&targets)
                    .all(|(inp, want)| inp.replace(&from_s, to_s) == *want)
                {
                    let sql = format!(
                        "replace({text_sql}, {}, {})",
                        sql_str(&from_s),
                        sql_str(to_s)
                    );
                    record(
                        sql,
                        format!("Replace {:?} in {col_name}", from_s),
                        22 + penalty,
                    );
                }
            }
        }

        // Family E: Delimiter split & single-part extraction (plus nested split).
        for delim in DELIMITERS {
            let delim_s = delim.to_string();
            if !inputs.iter().all(|s| s.contains(delim)) {
                continue;
            }
            let splits: Vec<Vec<&str>> = inputs
                .iter()
                .map(|s| s.split(delim).collect::<Vec<_>>())
                .collect();
            let max_parts = splits.iter().map(Vec::len).min().unwrap_or(0).min(8);
            for part_idx in 1..=max_parts {
                let raw_expr = format!(
                    "string_split({text_sql}, {})[{part_idx}]",
                    sql_str(&delim_s)
                );
                for op in UnaryOp::BASE {
                    if splits
                        .iter()
                        .zip(&targets)
                        .all(|(parts, want)| op.eval(parts[part_idx - 1]) == *want)
                    {
                        record(
                            op.sql(&raw_expr),
                            format!("Part {part_idx} of {col_name} split on {:?}", delim_s),
                            14 + op.cost() + penalty,
                        );
                    }
                }
                // Nested second split (e.g. `alice@example.com` -> `example`).
                for delim2 in DELIMITERS {
                    if delim2 == delim {
                        continue;
                    }
                    if !splits.iter().all(|p| p[part_idx - 1].contains(delim2)) {
                        continue;
                    }
                    let d2_s = delim2.to_string();
                    let inner_splits: Vec<Vec<&str>> = splits
                        .iter()
                        .map(|p| p[part_idx - 1].split(delim2).collect())
                        .collect();
                    let max_inner = inner_splits.iter().map(Vec::len).min().unwrap_or(0).min(4);
                    for j in 1..=max_inner {
                        if inner_splits
                            .iter()
                            .zip(&targets)
                            .all(|(parts, want)| parts[j - 1].trim_matches(' ') == *want)
                        {
                            let raw_nested =
                                format!("string_split({raw_expr}, {})[{j}]", sql_str(&d2_s));
                            let needs_trim = !inner_splits
                                .iter()
                                .zip(&targets)
                                .all(|(parts, want)| parts[j - 1] == *want);
                            let sql = if needs_trim {
                                format!("trim({raw_nested})")
                            } else {
                                raw_nested
                            };
                            record(
                                sql,
                                format!("Split {col_name} on {:?} then {:?}", delim_s, d2_s),
                                30 + penalty,
                            );
                        }
                    }
                }
            }
            // Last part (`[-1]`) when split lengths vary across rows.
            let last_expr = format!("string_split({text_sql}, {})[-1]", sql_str(&delim_s));
            for op in UnaryOp::BASE {
                if splits
                    .iter()
                    .zip(&targets)
                    .all(|(parts, want)| parts.last().is_some_and(|p| op.eval(p) == *want))
                {
                    record(
                        op.sql(&last_expr),
                        format!("Last part of {col_name} split on {:?}", delim_s),
                        16 + op.cost() + penalty,
                    );
                }
            }

            // Family F: Recombine parts of one column (`"Smith, Alice"` -> `"Alice Smith"`).
            if max_parts >= 2 {
                let mut part_atoms = Vec::new();
                for part_idx in 1..=max_parts.min(5) {
                    let base_expr = format!(
                        "string_split({text_sql}, {})[{part_idx}]",
                        sql_str(&delim_s)
                    );
                    let raw_vals: Vec<String> =
                        splits.iter().map(|p| p[part_idx - 1].to_string()).collect();
                    let trimmed_vals: Vec<String> = splits
                        .iter()
                        .map(|p| p[part_idx - 1].trim_matches(' ').to_string())
                        .collect();
                    let needs_trim = raw_vals != trimmed_vals;
                    let part_sql = if needs_trim {
                        format!("trim({base_expr})")
                    } else {
                        base_expr
                    };
                    part_atoms.push(Atom {
                        sql: part_sql.clone(),
                        values: trimmed_vals.clone(),
                        cost: 6,
                        col_idx,
                    });
                    part_atoms.push(Atom {
                        sql: format!("upper({part_sql})"),
                        values: trimmed_vals.iter().map(|s| s.to_uppercase()).collect(),
                        cost: 8,
                        col_idx,
                    });
                    part_atoms.push(Atom {
                        sql: format!("lower({part_sql})"),
                        values: trimmed_vals.iter().map(|s| s.to_lowercase()).collect(),
                        cost: 8,
                        col_idx,
                    });
                    if trimmed_vals.iter().all(|s| !s.is_empty()) {
                        part_atoms.push(Atom {
                            sql: format!("left({part_sql}, 1)"),
                            values: trimmed_vals
                                .iter()
                                .map(|s| s.chars().take(1).collect())
                                .collect(),
                            cost: 9,
                            col_idx,
                        });
                        part_atoms.push(Atom {
                            sql: format!("upper(left({part_sql}, 1))"),
                            values: trimmed_vals
                                .iter()
                                .map(|s| s.chars().take(1).collect::<String>().to_uppercase())
                                .collect(),
                            cost: 10,
                            col_idx,
                        });
                    }
                }
                let mut matches = Vec::new();
                let mut buf = Vec::new();
                TemplateSearch {
                    target0: targets[0],
                    atoms: &part_atoms,
                    targets: &targets,
                    max_atoms: 3,
                    require_distinct_cols: false,
                }
                .run(0, &mut buf, 0, &mut matches);
                for (sql, cost) in matches {
                    record(
                        sql,
                        format!("Recombine parts of {col_name} split on {:?}", delim_s),
                        cost + penalty,
                    );
                }
            }
        }

        // Family H (single-column numeric): rounding and linear `a * col + b`.
        if is_numeric_col[col_idx] {
            if let (Some(xs), Some(ys)) = (
                inputs
                    .iter()
                    .map(|s| s.trim().parse::<f64>().ok())
                    .collect::<Option<Vec<f64>>>(),
                targets
                    .iter()
                    .map(|s| s.trim().parse::<f64>().ok())
                    .collect::<Option<Vec<f64>>>(),
            ) {
                for places in 0u32..=4 {
                    let factor = 10f64.powi(places as i32);
                    if xs
                        .iter()
                        .zip(&ys)
                        .all(|(x, y)| ((x * factor).round() / factor - y).abs() < 1e-6)
                    {
                        record(
                            format!("round({col_sql}, {places})"),
                            format!("Round {col_name} to {places} decimal places"),
                            14 + penalty,
                        );
                    }
                }
                if xs
                    .iter()
                    .zip(&ys)
                    .all(|(x, y)| (x.floor() - y).abs() < 1e-6)
                {
                    record(
                        format!("floor({col_sql})"),
                        format!("Floor of {col_name}"),
                        15 + penalty,
                    );
                }
                if xs.iter().zip(&ys).all(|(x, y)| (x.ceil() - y).abs() < 1e-6) {
                    record(
                        format!("ceil({col_sql})"),
                        format!("Ceiling of {col_name}"),
                        15 + penalty,
                    );
                }
                if xs.iter().zip(&ys).all(|(x, y)| (x.abs() - y).abs() < 1e-6) {
                    record(
                        format!("abs({col_sql})"),
                        format!("Absolute value of {col_name}"),
                        15 + penalty,
                    );
                }

                // Try exact linear solve when >= 2 distinct x values exist.
                let mut solved_linear = false;
                if let Some((&x0, &y0)) = xs.first().zip(ys.first()) {
                    if let Some((&x1, &y1)) = xs
                        .iter()
                        .zip(&ys)
                        .skip(1)
                        .find(|(x, _)| (**x - x0).abs() > 1e-9)
                    {
                        let a = (y1 - y0) / (x1 - x0);
                        let b = y0 - a * x0;
                        if a.is_finite()
                            && b.is_finite()
                            && a.abs() > 1e-9
                            && xs
                                .iter()
                                .zip(&ys)
                                .all(|(x, y)| ((a * x + b) - y).abs() < 1e-5)
                        {
                            let sql = format_linear_sql(&col_sql, a, b);
                            record(sql, format!("Linear transform of {col_name}"), 18 + penalty);
                            solved_linear = true;
                        }
                    }
                    // For a single example (or identical x), try common clean multipliers/offsets.
                    if !solved_linear && x0.abs() > 1e-9 {
                        let ratio = y0 / x0;
                        let clean_scales = [
                            -1.0, 0.001, 0.01, 0.1, 0.25, 0.5, 2.0, 5.0, 10.0, 12.0, 100.0, 1000.0,
                        ];
                        for scale in clean_scales {
                            if (ratio - scale).abs() < 1e-6
                                && xs
                                    .iter()
                                    .zip(&ys)
                                    .all(|(x, y)| (x * scale - y).abs() < 1e-5)
                            {
                                record(
                                    format_linear_sql(&col_sql, scale, 0.0),
                                    format!("Rescale {col_name}"),
                                    16 + penalty,
                                );
                            }
                        }
                        let diff = y0 - x0;
                        if diff.abs() > 1e-9
                            && (diff - diff.round()).abs() < 1e-6
                            && xs.iter().zip(&ys).all(|(x, y)| (x + diff - y).abs() < 1e-5)
                        {
                            record(
                                format_linear_sql(&col_sql, 1.0, diff),
                                format!("Offset {col_name}"),
                                17 + penalty,
                            );
                        }
                    }
                }
            }
        }
    }

    // --- Family G: Multi-column text templates ---
    if columns.len() >= 2 {
        let mut col_atoms = Vec::new();
        for (col_idx, col_name) in columns.iter().enumerate() {
            let Some(inputs) = active
                .iter()
                .map(|r| r.values.get(col_idx).and_then(Option::as_deref))
                .collect::<Option<Vec<&str>>>()
            else {
                continue;
            };
            let col_sql = quote_col(col_name, quoted);
            let text_sql = col_as_varchar(&col_sql, needs_varchar_cast[col_idx]);
            let vals: Vec<String> = inputs.iter().map(|s| (*s).to_string()).collect();
            col_atoms.push(Atom {
                sql: text_sql.clone(),
                values: vals.clone(),
                cost: 6,
                col_idx,
            });
            if !is_numeric_col[col_idx] {
                col_atoms.push(Atom {
                    sql: format!("lower({text_sql})"),
                    values: vals.iter().map(|s| s.to_lowercase()).collect(),
                    cost: 8,
                    col_idx,
                });
                col_atoms.push(Atom {
                    sql: format!("upper({text_sql})"),
                    values: vals.iter().map(|s| s.to_uppercase()).collect(),
                    cost: 8,
                    col_idx,
                });
                if vals.iter().all(|s| !s.is_empty()) {
                    col_atoms.push(Atom {
                        sql: format!("upper(left({text_sql}, 1))"),
                        values: vals
                            .iter()
                            .map(|s| s.chars().take(1).collect::<String>().to_uppercase())
                            .collect(),
                        cost: 10,
                        col_idx,
                    });
                }
            }
        }
        let mut matches = Vec::new();
        let mut buf = Vec::new();
        TemplateSearch {
            target0: targets[0],
            atoms: &col_atoms,
            targets: &targets,
            max_atoms: 3,
            require_distinct_cols: true,
        }
        .run(0, &mut buf, 0, &mut matches);
        for (sql, cost) in matches {
            record(sql, "Combine multiple columns".to_string(), cost + 4);
        }
    }

    // --- Family H (two-column numeric arithmetic) ---
    if let Some(ys) = targets
        .iter()
        .map(|s| s.trim().parse::<f64>().ok())
        .collect::<Option<Vec<f64>>>()
    {
        let numeric_cols: Vec<(usize, Vec<f64>)> = columns
            .iter()
            .enumerate()
            .filter(|(i, _)| is_numeric_col[*i])
            .filter_map(|(i, _)| {
                let vals = active
                    .iter()
                    .map(|r| {
                        r.values
                            .get(i)
                            .and_then(Option::as_deref)
                            .and_then(|s| s.trim().parse::<f64>().ok())
                    })
                    .collect::<Option<Vec<f64>>>()?;
                Some((i, vals))
            })
            .collect();
        for a in 0..numeric_cols.len() {
            for b in 0..numeric_cols.len() {
                if a == b {
                    continue;
                }
                let (ia, ref va) = numeric_cols[a];
                let (ib, ref vb) = numeric_cols[b];
                let sa = quote_col(&columns[ia], quoted);
                let sb = quote_col(&columns[ib], quoted);
                type BinaryFloatOp = (&'static str, fn(f64, f64) -> Option<f64>, bool);
                let ops: [BinaryFloatOp; 4] = [
                    ("+", |x, y| Some(x + y), true),
                    ("-", |x, y| Some(x - y), false),
                    ("*", |x, y| Some(x * y), true),
                    ("/", |x, y| (y.abs() > 1e-12).then_some(x / y), false),
                ];
                for (sym, f, commutative) in ops {
                    if commutative && ia > ib {
                        continue;
                    }
                    if va.iter().zip(vb).zip(&ys).all(|((x, y), want)| {
                        f(*x, *y).is_some_and(|got| (got - want).abs() < 1e-5)
                    }) {
                        record(
                            format!("{sa} {sym} {sb}"),
                            format!("{} {sym} {}", columns[ia], columns[ib]),
                            24,
                        );
                    }
                }
            }
        }
    }

    // --- Family I: Constant fallback (lowest priority) ---
    if targets.iter().all(|t| *t == targets[0]) {
        let sql = if is_plain_numeric_literal(targets[0]) {
            targets[0].trim().to_string()
        } else {
            sql_str(targets[0])
        };
        record(sql, "Constant value".to_string(), 90);
    }

    let mut ranked: Vec<Candidate> = found.into_values().collect();
    ranked.sort_by(|a, b| {
        a.cost
            .cmp(&b.cost)
            .then_with(|| a.sql.len().cmp(&b.sql.len()))
            .then_with(|| a.sql.cmp(&b.sql))
    });
    ranked.truncate(MAX_CANDIDATES);
    ranked
}

/// Draw the derive-by-example form inside the inspector's Operation section.
pub fn draw_by_example_form(
    making: &mut MakingByExample,
    ui: &mut egui::Ui,
    mode: Mode,
) -> ByExampleEvent {
    let sem = semantic(mode.is_dark());
    let font = ui_font();
    let code_font = egui::FontId::monospace(font.size);
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let muted = chrome::colour(sem.text.muted);
    let mut changed = false;
    let mut event = ByExampleEvent::None;

    egui::ScrollArea::vertical()
        .id_salt("by-example-form")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(BY_EXAMPLE_TITLE)
                    .font(font.clone())
                    .color(primary),
            );
            ui.label(
                egui::RichText::new(
                    "Type desired outputs for a few rows. Brightfield proposes a derive-column SQL expression.",
                )
                .font(font.clone())
                .color(muted),
            );

            if !making.initial_focus_done && !making.rows.is_empty() {
                making.initial_focus_done = true;
                ui.memory_mut(|m| m.request_focus(example_row_id(0)));
            }

            // New column name
            ui.add_space(spacing::SPACE_3);
            ui.label(
                egui::RichText::new("NEW COLUMN NAME")
                    .font(font.clone())
                    .color(muted),
            );
            let name_before = making.column_name.clone();
            egui::TextEdit::singleline(&mut making.column_name)
                .id(column_name_id())
                .font(font.clone())
                .text_color(primary)
                .hint_text("derived")
                .desired_width(f32::INFINITY)
                .show(ui);
            if making.column_name != name_before {
                making.column_name_manual = !making.column_name.trim().is_empty();
                changed = true;
            }

            // Primary source column selector
            if !making.columns.is_empty() {
                ui.add_space(spacing::SPACE_3);
                ui.label(
                    egui::RichText::new("SOURCE COLUMN")
                        .font(font.clone())
                        .color(muted),
                );
                let current_col = making.primary_column.clone();
                let mut picked_col = None;
                egui::ScrollArea::vertical()
                    .id_salt("by-example-source-col")
                    .max_height(COLUMN_PICKER_MAX_HEIGHT)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for col in &making.columns {
                            let selected = current_col
                                .as_deref()
                                .is_some_and(|c| c.eq_ignore_ascii_case(col));
                            let row = list_row(
                                ui,
                                ListRow::new(RowHeight::Dense).selected(selected),
                                |ui, _| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(col)
                                                .font(font.clone())
                                                .color(primary),
                                        )
                                        .selectable(false),
                                    );
                                },
                            );
                            if row.clicked() && !selected {
                                picked_col = Some(col.clone());
                            }
                        }
                    });
                if let Some(col) = picked_col {
                    making.primary_column = Some(col);
                    making.resynthesize();
                    changed = true;
                }
            }

            // Example rows
            ui.add_space(spacing::SPACE_3);
            ui.label(
                egui::RichText::new("EXAMPLES")
                    .font(font.clone())
                    .color(muted),
            );
            let primary_idx = making
                .primary_column
                .as_deref()
                .and_then(|name| {
                    making
                        .columns
                        .iter()
                        .position(|c| c.eq_ignore_ascii_case(name))
                })
                .unwrap_or(0);
            let mut examples_edited = false;
            if making.rows.is_empty() {
                if let Some(why) = &making.sample_error {
                    ui.label(
                        egui::RichText::new(format!(
                            "Could not load sample rows: {why}. You can still edit SQL below."
                        ))
                        .font(font.clone())
                        .color(chrome::tone_colour(Tone::Warning, mode)),
                    );
                } else {
                    let message = if making.sample_loading {
                        "Loading sample rows\u{2026}"
                    } else {
                        "No sample rows loaded yet."
                    };
                    ui.label(
                        egui::RichText::new(message)
                            .font(font.clone())
                            .color(secondary),
                    );
                }
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("by-example-rows")
                    .max_height(EXAMPLES_MAX_HEIGHT)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (idx, row) in making.rows.iter_mut().enumerate() {
                            let sample_text = row
                                .values
                                .get(primary_idx)
                                .and_then(Option::as_deref)
                                .unwrap_or("NULL");
                            ui.label(
                                egui::RichText::new(format!("{}. {sample_text}", idx + 1))
                                    .font(font.clone())
                                    .color(secondary),
                            );
                            let before = row.target.clone();
                            egui::TextEdit::singleline(&mut row.target)
                                .id(example_row_id(idx))
                                .font(font.clone())
                                .text_color(primary)
                                .hint_text("type desired output\u{2026}")
                                .desired_width(f32::INFINITY)
                                .show(ui);
                            if row.target != before {
                                examples_edited = true;
                            }
                            ui.add_space(spacing::SPACE_1);
                        }
                    });
            }
            if examples_edited {
                making.resynthesize();
                changed = true;
            }

            // Proposed candidates
            ui.add_space(spacing::SPACE_3);
            ui.label(
                egui::RichText::new("PROPOSED EXPRESSION")
                    .font(font.clone())
                    .color(muted),
            );
            let example_count = making.example_count();
            if making.expression_manual {
                ui.label(
                    egui::RichText::new("Custom SQL \u{b7} not checked against examples")
                        .font(font.clone())
                        .color(secondary),
                );
            }
            if example_count > 0 {
                if !making.candidates.is_empty() {
                    if !making.expression_manual {
                        let count_text = if example_count == 1 {
                            "Matched 1 example".to_string()
                        } else {
                            format!("Matched all {example_count} examples")
                        };
                        ui.label(
                            egui::RichText::new(count_text)
                                .font(font.clone())
                                .color(chrome::tone_colour(Tone::Good, mode)),
                        );
                    }
                    if making.candidates.len() > 1 || making.expression_manual {
                        let mut pick = None;
                        ui.horizontal_wrapped(|ui| {
                            for (idx, cand) in making.candidates.iter().enumerate() {
                                let active =
                                    !making.expression_manual && making.selected_candidate == idx;
                                let label =
                                    egui::RichText::new(&cand.summary).font(font.clone());
                                if chrome::selectable_row(ui, active, label).clicked() && !active {
                                    pick = Some(idx);
                                }
                            }
                        });
                        if let Some(idx) = pick {
                            making.select_candidate(idx);
                            changed = true;
                        }
                    }
                } else if !making.expression_manual {
                    ui.label(
                        egui::RichText::new(
                            "No rule matches every example yet. Refine an example or edit SQL below.",
                        )
                        .font(font.clone())
                        .color(chrome::tone_colour(Tone::Warning, mode)),
                    );
                }
            }

            let expr_before = making.expression.clone();
            egui::TextEdit::singleline(&mut making.expression)
                .id(expression_id())
                .font(code_font)
                .text_color(primary)
                .hint_text("SQL expression (auto-filled from examples)")
                .desired_width(f32::INFINITY)
                .show(ui);
            if making.expression != expr_before {
                making.expression_manual = !making.expression.trim().is_empty();
                if !making.column_name_manual && !making.expression.trim().is_empty() {
                    making.column_name = suggest_column_name(&making.expression, &making.columns);
                }
                changed = true;
            }

            if let Some(why) = &making.refusal {
                ui.add_space(spacing::SPACE_1);
                ui.label(
                    egui::RichText::new(why)
                        .font(font.clone())
                        .color(chrome::tone_colour(Tone::Critical, mode)),
                );
            }

            // Actions
            ui.add_space(spacing::SPACE_3);
            ui.horizontal(|ui| {
                if ui
                    .button(egui::RichText::new("Keep column").font(font.clone()))
                    .clicked()
                {
                    event = ByExampleEvent::Keep;
                }
                if ui
                    .button(egui::RichText::new("Cancel").font(font.clone()))
                    .clicked()
                {
                    event = ByExampleEvent::Cancel;
                }
            });
            ui.label(
                egui::RichText::new("\u{2318}\u{21b5} keep \u{b7} Esc cancel")
                    .font(font)
                    .color(muted),
            );
        });

    if event != ByExampleEvent::None {
        event
    } else if changed {
        ByExampleEvent::Changed
    } else {
        ByExampleEvent::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quoted_map(cols: &[&str]) -> BTreeMap<String, String> {
        cols.iter()
            .map(|c| {
                let q = if c.contains(' ') {
                    format!("\"{c}\"")
                } else {
                    (*c).to_string()
                };
                ((*c).to_string(), q)
            })
            .collect()
    }

    fn row(vals: &[Option<&str>], target: &str) -> ExampleRow {
        ExampleRow {
            values: vals.iter().map(|v| v.map(str::to_string)).collect(),
            target: target.to_string(),
        }
    }

    fn cols(names: &[&str]) -> Vec<String> {
        names.iter().map(|c| (*c).to_string()).collect()
    }

    fn types(names: &[&str]) -> Vec<Option<String>> {
        names.iter().map(|t| Some((*t).to_string())).collect()
    }

    #[test]
    fn synthesizes_case_prefix_and_slice_expressions() {
        let c = cols(&["city"]);
        let t = types(&["VARCHAR"]);
        let q = quoted_map(&["city"]);

        let lower = synthesize(
            &c,
            &t,
            &q,
            Some("city"),
            &[
                row(&[Some("Alameda")], "alameda"),
                row(&[Some("Fresno")], "fresno"),
            ],
        );
        assert_eq!(lower[0].sql, "lower(city)");

        let prefix3 = synthesize(
            &c,
            &t,
            &q,
            Some("city"),
            &[
                row(&[Some("Alameda")], "ALA"),
                row(&[Some("Fresno")], "FRE"),
            ],
        );
        assert_eq!(prefix3[0].sql, "left(upper(city), 3)");
    }

    #[test]
    fn synthesizes_delimiter_split_and_recombination() {
        let c = cols(&["full_name"]);
        let t = types(&["VARCHAR"]);
        let q = quoted_map(&["full_name"]);

        let swapped = synthesize(
            &c,
            &t,
            &q,
            Some("full_name"),
            &[
                row(&[Some("Smith, Alice")], "Alice Smith"),
                row(&[Some("Jones, Bob")], "Bob Jones"),
            ],
        );
        assert!(
            swapped.iter().any(|cand| cand.sql.contains("string_split")
                && cand.sql.contains("[2]")
                && cand.sql.contains("[1]")),
            "{swapped:?}"
        );

        let email_cols = cols(&["email"]);
        let email_q = quoted_map(&["email"]);
        let domain = synthesize(
            &email_cols,
            &t,
            &email_q,
            Some("email"),
            &[
                row(&[Some("alice@example.com")], "example.com"),
                row(&[Some("bob@meridian.online")], "meridian.online"),
            ],
        );
        assert_eq!(domain[0].sql, "string_split(email, '@')[2]");
    }

    #[test]
    fn synthesizes_multi_column_templates_and_numeric_transforms() {
        let c = cols(&["city", "house_age"]);
        let t = types(&["VARCHAR", "BIGINT"]);
        let q = quoted_map(&["city", "house_age"]);

        let combined = synthesize(
            &c,
            &t,
            &q,
            Some("city"),
            &[
                row(&[Some("Alameda"), Some("28")], "Alameda (28)"),
                row(&[Some("Fresno"), Some("41")], "Fresno (41)"),
            ],
        );
        assert_eq!(
            combined[0].sql,
            "city || ' (' || CAST(house_age AS VARCHAR) || ')'"
        );

        let linear = synthesize(
            &c,
            &t,
            &q,
            Some("house_age"),
            &[
                row(&[Some("Alameda"), Some("20")], "45"),
                row(&[Some("Fresno"), Some("30")], "65"),
            ],
        );
        assert_eq!(linear[0].sql, "house_age * 2 + 5");
    }

    #[test]
    fn non_varchar_columns_cast_to_varchar_and_varchar_skips_numeric_ops() {
        let c = cols(&["order_date", "code"]);
        let t = types(&["DATE", "VARCHAR"]);
        let q = quoted_map(&["order_date", "code"]);

        let year = synthesize(
            &c,
            &t,
            &q,
            Some("order_date"),
            &[
                row(&[Some("2024-01-05"), Some("007")], "2024"),
                row(&[Some("2025-11-30"), Some("042")], "2025"),
            ],
        );
        assert_eq!(year[0].sql, "left(CAST(order_date AS VARCHAR), 4)");

        // VARCHAR column holding numeric-looking text must not propose arithmetic.
        let doubled = synthesize(
            &c,
            &t,
            &q,
            Some("code"),
            &[
                row(&[Some("2024-01-05"), Some("10")], "20"),
                row(&[Some("2025-11-30"), Some("15")], "30"),
            ],
        );
        assert!(
            doubled.iter().all(|cand| !cand.sql.contains('*')),
            "VARCHAR column must not propose multiplication: {doubled:?}"
        );
    }

    #[test]
    fn resynthesize_updates_expression_and_preserves_manual_edits() {
        let c = cols(&["city", "house_age"]);
        let t = types(&["VARCHAR", "BIGINT"]);
        let q = quoted_map(&["city", "house_age"]);
        let mut making = MakingByExample::begin(
            "housing".to_string(),
            c,
            t,
            q,
            Some("city".to_string()),
            vec![
                vec![Some("Alameda".to_string()), Some("28".to_string())],
                vec![Some("Fresno".to_string()), Some("41".to_string())],
            ],
        );
        making.rows[0].target = "alameda".to_string();
        making.resynthesize();
        assert_eq!(making.expression, "lower(city)");
        assert_eq!(making.column_name, "lower_city");
        let draft = making.derive_draft().expect("valid derive-column draft");
        assert_eq!(draft.long_name, "derive-column");
        assert_eq!(draft.value("column"), Some("lower_city"));
        assert_eq!(draft.value("expression"), Some("lower(city)"));

        // Manual SQL edits stay intact when another example is added.
        making.expression = "upper(city) || '!'".to_string();
        making.expression_manual = true;
        making.rows[1].target = "fresno".to_string();
        making.resynthesize();
        assert_eq!(making.expression, "upper(city) || '!'");
        assert!(making.expression_manual);
        assert_eq!(making.candidates[0].sql, "lower(city)");
    }

    #[test]
    fn linear_rational_and_constant_literals_stay_exact() {
        let c = cols(&["temp_f"]);
        let t = types(&["DOUBLE"]);
        let q = quoted_map(&["temp_f"]);

        // Fahrenheit to Celsius: (temp_f - 32) * 5 / 9 (exact rational form).
        let celsius = synthesize(
            &c,
            &t,
            &q,
            Some("temp_f"),
            &[row(&[Some("32")], "0"), row(&[Some("212")], "100")],
        );
        assert_eq!(celsius[0].sql, "(temp_f - 32) * 5 / 9");

        // Division by 3 uses exact rational divisor.
        let thirds = synthesize(
            &c,
            &t,
            &q,
            Some("temp_f"),
            &[row(&[Some("9")], "3"), row(&[Some("15")], "5")],
        );
        assert_eq!(thirds[0].sql, "temp_f / 3");

        // Constant fallback quotes leading-zero codes and special floats.
        let code_c = cols(&["city"]);
        let code_t = types(&["VARCHAR"]);
        let code_q = quoted_map(&["city"]);
        for (raw, want) in [("007", "'007'"), ("NaN", "'NaN'"), ("Inf", "'Inf'")] {
            let constant = synthesize(
                &code_c,
                &code_t,
                &code_q,
                Some("city"),
                &[row(&[Some("Alameda")], raw), row(&[Some("Fresno")], raw)],
            );
            assert_eq!(constant[0].sql, want, "constant {raw}");
        }

        // DuckDB `trim(x)` removes ASCII spaces only, so tab-padded samples
        // must not propose `trim(city)`.
        let tab_padded = synthesize(
            &code_c,
            &code_t,
            &code_q,
            Some("city"),
            &[
                row(&[Some("\tAlameda\t")], "Alameda"),
                row(&[Some("Fresno\t")], "Fresno"),
            ],
        );
        assert!(
            tab_padded.iter().all(|cand| cand.sql != "trim(city)"),
            "tab-padded samples must not propose DuckDB trim(city): {tab_padded:?}"
        );
    }
}
