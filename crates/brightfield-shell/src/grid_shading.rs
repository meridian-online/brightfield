//! Layered grid column shading: storage-type cell ink, sentinel pill
//! detection, resting vertical type washes, active Source/Filtered/Preview
//! role wash overrides, and per-cell FineType invalid checks.
//!
//! Every colour comes from `meridian_design::semantic(dark).column_shading`
//! (verified >= 4.5:1 text contrast in both Light and Dark modes by the design
//! crate's chrome gate). This module carries no raw colour literals.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use arrow::datatypes::DataType;
use brightfield_engine::semantic::SchemaCatalogue;
use brightfield_workbench::chrome;
use meridian_design::colour::Rgba;
use meridian_design::semantic;

use crate::column_header::ColumnBandFacts;
use crate::data_grid::CellInk;
use crate::design::Mode;

/// Blend weight of `rows.hover_background` flattened over a column's wash on
/// odd (striped) rows so zebra striping stays visible while preserving the
/// column's hue family and clearing >= 4.5:1 contrast for every cell ink.
pub const STRIPE_TINT_ALPHA: f32 = 0.25;

/// Broad storage-type family that decides a column's resting cell ink,
/// resting vertical column wash, and 2 pt header top accent rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnTypeFamily {
    /// Integer, floating-point, and fixed-point decimal columns.
    Numeric,
    /// Character string, categorical, UUID, enum, and boolean columns.
    Text,
    /// Date, time, timestamp, and interval columns.
    Temporal,
    /// Binary, nested (`LIST`, `STRUCT`, `MAP`, arrays), or untyped columns.
    Other,
}

impl ColumnTypeFamily {
    /// Classify a DuckDB-spelled storage type name (`BIGINT`, `DOUBLE`,
    /// `VARCHAR`, `DATE`, `TIMESTAMP WITH TIME ZONE`, `DECIMAL(10,2)`, ...).
    /// Returns [`Self::Other`] when `storage` is `None`, nested, or unknown.
    #[must_use]
    pub fn from_storage(storage: Option<&str>) -> Self {
        let Some(raw) = storage else {
            return Self::Other;
        };
        let upper = raw.trim().to_ascii_uppercase();
        if upper.is_empty() || upper.ends_with(']') {
            return Self::Other;
        }
        let base = upper.split('(').next().unwrap_or(&upper).trim();
        match base {
            "TINYINT" | "SMALLINT" | "INTEGER" | "INT" | "INT1" | "INT2" | "INT4" | "INT8"
            | "BIGINT" | "HUGEINT" | "UTINYINT" | "USMALLINT" | "UINTEGER" | "UBIGINT"
            | "UHUGEINT" | "FLOAT" | "FLOAT4" | "FLOAT8" | "REAL" | "DOUBLE" | "DECIMAL"
            | "NUMERIC" => Self::Numeric,
            "DATE"
            | "TIME"
            | "TIME WITH TIME ZONE"
            | "TIMETZ"
            | "TIMESTAMP"
            | "TIMESTAMP WITH TIME ZONE"
            | "TIMESTAMPTZ"
            | "TIMESTAMP_S"
            | "TIMESTAMP_MS"
            | "TIMESTAMP_NS"
            | "INTERVAL" => Self::Temporal,
            "VARCHAR" | "TEXT" | "STRING" | "CHAR" | "BPCHAR" | "UUID" | "ENUM" | "BOOLEAN"
            | "BOOL" => Self::Text,
            _ => Self::Other,
        }
    }

    /// Classify an Arrow [`DataType`] into the same storage-type family.
    #[must_use]
    pub fn from_data_type(dt: &DataType) -> Self {
        match dt {
            DataType::Int8
            | DataType::Int16
            | DataType::Int32
            | DataType::Int64
            | DataType::UInt8
            | DataType::UInt16
            | DataType::UInt32
            | DataType::UInt64
            | DataType::Float16
            | DataType::Float32
            | DataType::Float64
            | DataType::Decimal32(..)
            | DataType::Decimal64(..)
            | DataType::Decimal128(..)
            | DataType::Decimal256(..) => Self::Numeric,
            DataType::Date32
            | DataType::Date64
            | DataType::Time32(_)
            | DataType::Time64(_)
            | DataType::Timestamp(_, _)
            | DataType::Interval(_)
            | DataType::Duration(_) => Self::Temporal,
            DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View | DataType::Boolean => {
                Self::Text
            }
            DataType::Dictionary(_, value) => Self::from_data_type(value),
            _ => Self::Other,
        }
    }

    /// The foreground [`CellInk`] a non-null, non-sentinel cell of this family takes.
    #[must_use]
    pub const fn cell_ink(self) -> CellInk {
        match self {
            Self::Numeric => CellInk::Numeric,
            Self::Text => CellInk::Text,
            Self::Temporal => CellInk::Temporal,
            Self::Other => CellInk::Primary,
        }
    }

    /// The resting vertical column background wash token in `mode`, or `None`
    /// for [`Self::Other`].
    #[must_use]
    pub const fn resting_wash_rgba(self, mode: Mode) -> Option<Rgba> {
        let shade = semantic(mode.is_dark()).column_shading;
        match self {
            Self::Numeric => Some(shade.numeric_wash),
            Self::Text => Some(shade.text_wash),
            Self::Temporal => Some(shade.temporal_wash),
            Self::Other => None,
        }
    }

    /// The subtle resting vertical column background wash in `mode`, or `None`
    /// for [`Self::Other`].
    #[must_use]
    pub fn resting_wash(self, mode: Mode) -> Option<egui::Color32> {
        self.resting_wash_rgba(mode).map(chrome::colour)
    }

    /// The resting 2 pt header top accent rule colour in `mode`, or `None` for
    /// [`Self::Other`].
    #[must_use]
    pub fn header_accent(self, mode: Mode) -> Option<egui::Color32> {
        let shade = semantic(mode.is_dark()).column_shading;
        match self {
            Self::Numeric => Some(chrome::colour(shade.numeric_accent)),
            Self::Text => Some(chrome::colour(shade.text_accent)),
            Self::Temporal => Some(chrome::colour(shade.temporal_accent)),
            Self::Other => None,
        }
    }
}

/// Active role highlight painted over a column, overriding its resting
/// storage-type wash and header accent rule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnRoleWash {
    /// No active role; the column wears its resting storage-type shading.
    #[default]
    None,
    /// Column currently targeted as an input by an open operation form.
    Source,
    /// Column carrying an active filter (grid `where`).
    Filtered,
    /// Newly derived, extracted, or transformed column being previewed before save.
    Preview,
}

impl ColumnRoleWash {
    /// The active vertical column wash token in `mode`, or `None` for [`Self::None`].
    #[must_use]
    pub const fn cell_wash_rgba(self, mode: Mode) -> Option<Rgba> {
        let shade = semantic(mode.is_dark()).column_shading;
        match self {
            Self::None => None,
            Self::Source | Self::Filtered => Some(shade.source_wash),
            Self::Preview => Some(shade.preview_wash),
        }
    }

    /// The active vertical column wash in `mode`, or `None` for [`Self::None`].
    #[must_use]
    pub fn cell_wash(self, mode: Mode) -> Option<egui::Color32> {
        self.cell_wash_rgba(mode).map(chrome::colour)
    }

    /// The active top header bar colour in `mode`, or `None` for [`Self::None`].
    #[must_use]
    pub fn header_bar(self, mode: Mode) -> Option<egui::Color32> {
        let shade = semantic(mode.is_dark()).column_shading;
        match self {
            Self::None => None,
            Self::Source | Self::Filtered => Some(chrome::colour(shade.source_bar)),
            Self::Preview => Some(chrome::colour(shade.preview_bar)),
        }
    }

    /// Short role word for active columns (`"Source"`, `"Filtered"`, `"Preview"`).
    #[must_use]
    pub const fn label(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Source => Some("Source"),
            Self::Filtered => Some("Filtered"),
            Self::Preview => Some("Preview"),
        }
    }
}

/// Per-column role wash overrides keyed by column name.
pub type ColumnRoles = BTreeMap<String, ColumnRoleWash>;

/// Whether `s` is a literal missing-value token styled as an amber pill in
/// grid cells (`\N`, `NA`, `N/A`, `NULL`, `null`, `None`, `NaN`).
///
/// Built on the canonical sentinel list in
/// [`crate::column_explorer::is_known_sentinel`], deliberately excluding the
/// empty string `""` (which carries no glyph inside a pill box) and bare `"-"`
/// (common as ordinary table punctuation) so grid cells do not draw empty or
/// noisy amber pills. Header band top-value bars use
/// [`crate::column_explorer::is_known_sentinel`] directly so they match the
/// Column Explorer rail.
#[must_use]
pub fn is_known_sentinel(s: &str) -> bool {
    !s.is_empty() && s != "-" && crate::column_explorer::is_known_sentinel(s)
}

/// Resolve a [`CellInk`] against `mode`'s semantic tokens.
#[must_use]
pub fn resolve_cell_ink(ink: CellInk, mode: Mode) -> egui::Color32 {
    let sem = semantic(mode.is_dark());
    let shade = sem.column_shading;
    let token = match ink {
        CellInk::Primary => sem.text.primary,
        CellInk::Secondary => sem.text.secondary,
        CellInk::Muted => sem.text.muted,
        CellInk::Numeric => shade.numeric_ink,
        CellInk::Text => shade.text_ink,
        CellInk::Temporal => shade.temporal_ink,
        CellInk::Sentinel => shade.sentinel_ink,
    };
    chrome::colour(token)
}

/// Effective vertical column wash for `(family, role)` in `mode` on an even
/// (plain) row or header cell: an active role wash overrides the resting
/// storage-type wash.
#[must_use]
pub fn resolve_column_wash(
    family: ColumnTypeFamily,
    role: ColumnRoleWash,
    mode: Mode,
) -> Option<egui::Color32> {
    resolve_column_wash_for_row(family, role, false, mode)
}

/// Effective vertical column wash for `(family, role)` in `mode`, flattening a
/// quiet [`STRIPE_TINT_ALPHA`] layer of `rows.hover_background` onto odd
/// (`striped = true`) rows so zebra striping remains visible under opaque
/// column washes (`striped_column_wash_differs_from_plain_wash_in_both_modes`).
#[must_use]
pub fn resolve_column_wash_for_row(
    family: ColumnTypeFamily,
    role: ColumnRoleWash,
    striped: bool,
    mode: Mode,
) -> Option<egui::Color32> {
    let base = role
        .cell_wash_rgba(mode)
        .or_else(|| family.resting_wash_rgba(mode))?;
    let colour = if striped {
        let sem = semantic(mode.is_dark());
        sem.rows
            .hover_background
            .flattened_over(STRIPE_TINT_ALPHA, base)
    } else {
        base
    };
    Some(chrome::colour(colour))
}

/// Effective top header accent or role bar colour for `(family, role)` in
/// `mode`: an active role bar overrides the resting storage-type accent rule.
#[must_use]
pub fn resolve_header_bar(
    family: ColumnTypeFamily,
    role: ColumnRoleWash,
    mode: Mode,
) -> Option<egui::Color32> {
    role.header_bar(mode).or_else(|| family.header_accent(mode))
}

/// Cell background wash for a value failing its FineType constraint in `mode`.
#[must_use]
pub fn invalid_cell_wash(mode: Mode) -> egui::Color32 {
    chrome::colour(semantic(mode.is_dark()).column_shading.invalid_wash)
}

/// Pill background fill behind a literal sentinel token in `mode`.
#[must_use]
pub fn sentinel_pill_fill(mode: Mode) -> egui::Color32 {
    chrome::colour(semantic(mode.is_dark()).column_shading.sentinel_fill)
}

/// What shading a single column drew on the last frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnShadingDrawn {
    /// Column index in the rendered table.
    pub column: usize,
    /// Column name.
    pub name: String,
    /// Resolved storage-type family.
    pub family: ColumnTypeFamily,
    /// Active role wash applied to this column.
    pub role: ColumnRoleWash,
    /// Effective vertical wash colour painted behind plain cells.
    pub wash: Option<egui::Color32>,
    /// Effective header top accent or role bar colour painted on this column's header.
    pub header_bar: Option<egui::Color32>,
}

/// What shading a single visible data cell drew on the last frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellShadingDrawn {
    /// Row index in the table.
    pub row: u64,
    /// Column index in the table.
    pub col: usize,
    /// Semantic ink kind resolved for the cell text.
    pub ink: CellInk,
    /// Concrete text colour painted.
    pub ink_colour: egui::Color32,
    /// Whether the cell text was drawn in italics (SQL `NULL`).
    pub italic: bool,
    /// Column wash colour painted behind this cell, if any.
    pub wash: Option<egui::Color32>,
    /// Sentinel pill rect and fill painted behind a literal sentinel token, if any.
    pub sentinel_pill: Option<(egui::Rect, egui::Color32)>,
    /// Invalid-value wash colour painted behind this cell, if any.
    pub invalid_wash: Option<egui::Color32>,
}

/// Extract column names from `columns` referenced as SQL identifiers in `sql`,
/// ignoring text inside single-quoted string literals and SQL comments.
#[must_use]
pub fn referenced_columns_in_sql(sql: &str, columns: &[String]) -> Vec<String> {
    if sql.trim().is_empty() || columns.is_empty() {
        return Vec::new();
    }
    let bytes = sql.as_bytes();
    let mut i = 0usize;
    let mut tokens: Vec<String> = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'\'' => {
                // Single-quoted string literal (skip, handling `''`).
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\'' {
                        i += 1;
                        if i < bytes.len() && bytes[i] == b'\'' {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'-' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b'"' => {
                // Double-quoted identifier (unescape `""`).
                i += 1;
                let mut ident = String::new();
                while i < bytes.len() {
                    if bytes[i] == b'"' {
                        i += 1;
                        if i < bytes.len() && bytes[i] == b'"' {
                            ident.push('"');
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        let rest = &sql[i..];
                        let ch = rest.chars().next().unwrap_or('"');
                        ident.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if !ident.is_empty() {
                    tokens.push(ident);
                }
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                tokens.push(sql[start..i].to_owned());
            }
            _ => {
                i += 1;
            }
        }
    }
    let mut matched = Vec::new();
    for col in columns {
        if tokens.iter().any(|t| t.eq_ignore_ascii_case(col)) {
            matched.push(col.clone());
        }
    }
    matched
}

/// Real `OperationUi` operations whose draft preview transforms an existing
/// column in place rather than introducing a new column name.
const IN_PLACE_PREVIEW_OPS: [&str; 5] = [
    "cast-column",
    "scale-column",
    "encode-column",
    "fill-nulls",
    "patch-rows",
];

/// Compute effective per-column [`ColumnRoleWash`] assignments from the active
/// grid `where` condition, an open operation form (`making`), and an optional
/// draft preview column list.
#[must_use]
pub fn derive_column_roles(
    table_columns: &[String],
    condition: Option<&str>,
    making: Option<&crate::app::Making>,
    preview_columns: Option<&[String]>,
) -> ColumnRoles {
    let mut roles = ColumnRoles::new();

    if let Some(sql) = condition.map(str::trim).filter(|s| !s.is_empty()) {
        for col in referenced_columns_in_sql(sql, table_columns) {
            roles.insert(col, ColumnRoleWash::Filtered);
        }
    }

    if let Some(making) = making {
        let orig = &making.with.columns;
        let has_orig = |name: &str| orig.iter().any(|c| c == name);
        let mark_source = |roles: &mut ColumnRoles, name: &str| {
            let trimmed = name.trim();
            if !trimmed.is_empty() && has_orig(trimmed) {
                roles.insert(trimmed.to_owned(), ColumnRoleWash::Source);
            }
        };

        if let Some(col) = making.column.as_deref() {
            mark_source(&mut roles, col);
        }
        for key in ["source_column", "target_column", "column"] {
            if let Some(val) = making.draft.value(key) {
                mark_source(&mut roles, val);
            }
        }
        if let Some(list) = making.draft.value("columns") {
            for part in list.split(',') {
                mark_source(&mut roles, part);
            }
        }

        if let Some(preview_cols) = preview_columns {
            for col in preview_cols {
                if !has_orig(col) {
                    roles.insert(col.clone(), ColumnRoleWash::Preview);
                }
            }
            for key in ["into", "to", "new_name"] {
                if let Some(val) = making.draft.value(key).map(str::trim) {
                    if !val.is_empty() && preview_cols.iter().any(|c| c == val) {
                        roles.insert(val.to_owned(), ColumnRoleWash::Preview);
                    }
                }
            }
            if IN_PLACE_PREVIEW_OPS.contains(&making.draft.long_name) {
                if let Some(val) = making.draft.value("column").map(str::trim) {
                    if !val.is_empty() && preview_cols.iter().any(|c| c == val) {
                        roles.insert(val.to_owned(), ColumnRoleWash::Preview);
                    }
                }
            }
        }
    }

    roles
}

/// Normalise an Arrow `cast(.., Utf8)` cell string into the text spelling
/// DuckDB's `CAST(col AS VARCHAR)` hands to `finetype_validate_text`: Arrow
/// formats timestamps with an ISO `'T'` separator (`2024-01-15T10:00:00`),
/// while DuckDB uses a space (`2024-01-15 10:00:00`).
#[must_use]
pub fn normalize_duckdb_text<'a>(storage: Option<&str>, raw_value: &'a str) -> Cow<'a, str> {
    let is_timestamp = storage.is_some_and(|s| {
        let upper = s.trim().to_ascii_uppercase();
        upper.starts_with("TIMESTAMP")
    });
    if is_timestamp {
        let bytes = raw_value.as_bytes();
        if bytes.len() >= 19
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes[10] == b'T'
            && bytes[13] == b':'
        {
            let mut owned = raw_value.to_owned();
            // Safe: index 10 is ASCII `b'T'`, replaced with ASCII `b' '`.
            owned.replace_range(10..11, " ");
            return Cow::Owned(owned);
        }
    }
    Cow::Borrowed(raw_value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SchemaValueKind {
    Integer,
    Number,
    String,
}

struct CompiledSchema {
    schema_text: String,
    validator: jsonschema::Validator,
    /// Case-folded string `enum` members stripped from `validator` so enum
    /// membership matches FineType's case-insensitive `finetype_validate_text`.
    enum_folded: Option<BTreeSet<String>>,
    value_kind: SchemaValueKind,
}

/// Cache of compiled FineType JSON Schema validators keyed by column name,
/// built only for columns whose profile reports `invalid > 0`.
#[derive(Default)]
pub struct CellValidatorCache {
    entries: BTreeMap<String, CompiledSchema>,
}

impl CellValidatorCache {
    /// Synchronise cached validators with `facts` and `catalogue`. Columns with
    /// `invalid == 0` or no checkable schema are evicted; matching schemas are
    /// reused without recompilation.
    pub fn sync(&mut self, facts: &ColumnBandFacts, catalogue: Option<&SchemaCatalogue>) {
        let Some(catalogue) = catalogue else {
            self.entries.clear();
            return;
        };
        let mut needed: BTreeMap<String, &str> = BTreeMap::new();
        for col in facts.columns() {
            if col.invalid == 0 {
                continue;
            }
            let Some(label) = col.label.as_deref() else {
                continue;
            };
            if let Some(schema) = catalogue.schema_for(label) {
                needed.insert(col.column.clone(), schema);
            }
        }
        self.entries
            .retain(|col, entry| needed.get(col).is_some_and(|s| *s == entry.schema_text));
        for (col, schema_str) in needed {
            if self.entries.contains_key(&col) {
                continue;
            }
            let Ok(mut schema_val) = serde_json::from_str::<serde_json::Value>(schema_str) else {
                continue;
            };
            // Mirror FineType's `table_validator`: strip string `enum` before
            // compiling `jsonschema::Validator` and match enum membership
            // case-insensitively while keeping patterns exact.
            let enum_folded = if let Some(map) = schema_val.as_object_mut() {
                match map.remove("enum") {
                    Some(serde_json::Value::Array(members))
                        if !members.is_empty() && members.iter().all(|m| m.is_string()) =>
                    {
                        Some(
                            members
                                .iter()
                                .filter_map(|m| m.as_str())
                                .map(str::to_lowercase)
                                .collect(),
                        )
                    }
                    Some(other) => {
                        map.insert("enum".to_owned(), other);
                        None
                    }
                    None => None,
                }
            } else {
                None
            };
            let Ok(validator) = jsonschema::validator_for(&schema_val) else {
                continue;
            };
            let value_kind = match schema_val.get("type").and_then(|v| v.as_str()) {
                Some("integer") => SchemaValueKind::Integer,
                Some("number") => SchemaValueKind::Number,
                _ => SchemaValueKind::String,
            };
            self.entries.insert(
                col,
                CompiledSchema {
                    schema_text: schema_str.to_owned(),
                    validator,
                    enum_folded,
                    value_kind,
                },
            );
        }
    }

    /// Clear all cached validators (for example on document swap).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Whether `raw_value` fails the cached FineType schema for `column`,
    /// normalised to DuckDB's `CAST(col AS VARCHAR)` spelling for `storage`.
    /// Returns `false` when `column` has no active validator.
    #[must_use]
    pub fn is_invalid(&self, column: &str, storage: Option<&str>, raw_value: &str) -> bool {
        let Some(compiled) = self.entries.get(column) else {
            return false;
        };
        let text = normalize_duckdb_text(storage, raw_value);
        if let Some(folded) = &compiled.enum_folded {
            if !folded.contains(&text.to_lowercase()) {
                return true;
            }
        }
        let instance = match compiled.value_kind {
            SchemaValueKind::Integer => text
                .trim()
                .parse::<i64>()
                .map_or_else(|_| serde_json::Value::String(text.into_owned()), Into::into),
            SchemaValueKind::Number => text
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map_or_else(
                    || serde_json::Value::String(text.into_owned()),
                    serde_json::Value::Number,
                ),
            SchemaValueKind::String => serde_json::Value::String(text.into_owned()),
        };
        !compiled.validator.is_valid(&instance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_types_classify_into_expected_families() {
        for s in ["BIGINT", "INTEGER", "DOUBLE", "DECIMAL(18,4)", "FLOAT"] {
            assert_eq!(
                ColumnTypeFamily::from_storage(Some(s)),
                ColumnTypeFamily::Numeric,
                "{s}"
            );
        }
        for s in ["VARCHAR", "TEXT", "UUID", "BOOLEAN"] {
            assert_eq!(
                ColumnTypeFamily::from_storage(Some(s)),
                ColumnTypeFamily::Text,
                "{s}"
            );
        }
        for s in ["DATE", "TIME", "TIMESTAMP", "TIMESTAMP WITH TIME ZONE"] {
            assert_eq!(
                ColumnTypeFamily::from_storage(Some(s)),
                ColumnTypeFamily::Temporal,
                "{s}"
            );
        }
        for s in ["BLOB", "LIST", "STRUCT(a INT)", "VARCHAR[]"] {
            assert_eq!(
                ColumnTypeFamily::from_storage(Some(s)),
                ColumnTypeFamily::Other,
                "{s}"
            );
        }
        assert_eq!(
            ColumnTypeFamily::from_storage(None),
            ColumnTypeFamily::Other
        );
    }

    #[test]
    fn sentinel_detection_matches_exact_missing_tokens_only() {
        for s in ["\\N", "NA", "N/A", "NULL", "null", "None", "NaN"] {
            assert!(is_known_sentinel(s), "{s:?} should be a sentinel");
        }
        for s in ["", "-", "none", "n/a", "Null", "USA", "42", " "] {
            assert!(!is_known_sentinel(s), "{s:?} should not be a sentinel");
        }
    }

    #[test]
    fn striped_column_wash_differs_from_plain_wash_in_both_modes() {
        for mode in [Mode::Light, Mode::Dark] {
            for family in [
                ColumnTypeFamily::Numeric,
                ColumnTypeFamily::Text,
                ColumnTypeFamily::Temporal,
            ] {
                for role in [
                    ColumnRoleWash::None,
                    ColumnRoleWash::Source,
                    ColumnRoleWash::Preview,
                ] {
                    let plain =
                        resolve_column_wash_for_row(family, role, false, mode).expect("plain wash");
                    let striped = resolve_column_wash_for_row(family, role, true, mode)
                        .expect("striped wash");
                    assert_ne!(
                        plain, striped,
                        "{mode:?} {family:?} {role:?}: striped row must remain distinct from plain row"
                    );
                }
            }
        }
    }

    #[test]
    fn sql_column_reference_scanner_ignores_string_literals_and_comments() {
        let cols = vec![
            "iata".to_owned(),
            "country".to_owned(),
            "altitude".to_owned(),
        ];
        assert_eq!(
            referenced_columns_in_sql(r#""iata" = '\N' AND country != 'altitude'"#, &cols),
            vec!["iata".to_owned(), "country".to_owned()]
        );
        assert_eq!(
            referenced_columns_in_sql("-- altitude > 0\n\"country\" = 'NZ'", &cols),
            vec!["country".to_owned()]
        );
    }

    #[test]
    fn validator_cache_matches_duckdb_timestamp_text_and_case_insensitive_enums() {
        let cat = brightfield_engine::semantic::parse_schema_catalogue(
            r#"[
              {"x-finetype-label": "identity.person.email", "type": "string", "pattern": "^.+@.+$"},
              {"x-finetype-label": "datetime.timestamp.iso", "type": "string", "pattern": "^\\d{4}-\\d{2}-\\d{2} \\d{2}:\\d{2}:\\d{2}$"},
              {"x-finetype-label": "technology.internet.http_method", "type": "string", "enum": ["GET", "POST"]}
            ]"#,
        )
        .expect("valid catalogue");
        let make_col = |name: &str, label: &str, storage: &str| crate::one_step::ColumnFacts {
            column: name.to_owned(),
            label: Some(label.to_owned()),
            leaf: label.rsplit('.').next().unwrap_or(label).to_owned(),
            storage: storage.to_owned(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows: 10,
            nulls: 0,
            invalid: 1,
            min: None,
            max: None,
            moments: None,
            distinct: 10,
            distinct_approximate: false,
            top_values: Vec::new(),
            temporal: None,
            title: None,
            icon: None,
            representation: crate::representation::Representation::default(),
        };
        let facts = ColumnBandFacts::new(&[
            make_col("email", "identity.person.email", "VARCHAR"),
            make_col("ts", "datetime.timestamp.iso", "TIMESTAMP"),
            make_col("method", "technology.internet.http_method", "VARCHAR"),
        ]);
        let mut cache = CellValidatorCache::default();
        cache.sync(&facts, Some(&cat));

        assert!(!cache.is_invalid("email", Some("VARCHAR"), "ada@example.com"));
        assert!(cache.is_invalid("email", Some("VARCHAR"), "not-an-email"));

        // Arrow casts TIMESTAMP with 'T'; DuckDB casts with ' '. Only genuinely bad rows fail.
        assert!(!cache.is_invalid("ts", Some("TIMESTAMP"), "2024-01-15T10:00:00"));
        assert!(!cache.is_invalid("ts", Some("TIMESTAMP"), "2024-01-15 10:00:00"));
        assert!(cache.is_invalid("ts", Some("TIMESTAMP"), "not-a-timestamp"));

        // Enum membership is case-insensitive, matching FineType's validator.
        assert!(!cache.is_invalid("method", Some("VARCHAR"), "get"));
        assert!(!cache.is_invalid("method", Some("VARCHAR"), "POST"));
        assert!(cache.is_invalid("method", Some("VARCHAR"), "DELETE"));
    }
}
