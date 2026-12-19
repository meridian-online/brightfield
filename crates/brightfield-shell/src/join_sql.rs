//! Brightfield join SQL builders, leading metadata comment parsers, and step
//! name disambiguators.
//!
//! `arc sql record` and `arc sql rewrite` strip `-- generated:` and
//! `-- operation:` comments when rewriting SQL steps, so Brightfield carries
//! its own metadata on line 1 using `-- brightfield-join: <json>` and
//! `-- brightfield-clean-keys: <json>` immediately ahead of
//! `CREATE OR REPLACE TABLE "<step>" AS`, which `arc` preserves verbatim.
//! Unedited `arc operation record join-tables` steps are also read back by
//! [`parse_join_step_metadata`] via their `-- operation:` JSON line.

use std::collections::{BTreeMap, BTreeSet};

use brightfield_ossie::{KeyCleaning, KeyMapping, KeyNormalise};
use serde::{Deserialize, Serialize};

/// Leading SQL comment prefix carrying Brightfield's join metadata JSON.
pub const BRIGHTFIELD_JOIN_HEADER: &str = "-- brightfield-join:";

/// Leading SQL comment prefix carrying Brightfield's pre-join key-cleaning metadata JSON.
pub const BRIGHTFIELD_CLEAN_KEYS_HEADER: &str = "-- brightfield-clean-keys:";

/// Prefix for synthetic normalised join-key helper columns added by clean steps
/// and stripped from the materialised join output.
const JOIN_KEY_HELPER_PREFIX: &str = "__join_key_";

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_false(b: &bool) -> bool {
    !*b
}

/// Which side of a join a pre-join key-cleaning step belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CleanSide {
    Left,
    Right,
}

/// Metadata carried on line 1 of a Brightfield-written join SQL step
/// (`-- brightfield-join: <json>`), and parsed back from unedited
/// `arc operation record join-tables` steps via [`parse_join_step_metadata`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrightfieldJoinHeader {
    pub left_table: String,
    pub right_table: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub right_columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_clean_step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_clean_step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_cleaning: Option<KeyCleaning>,
    /// Whether the join uses a `USING`-compatible single coalesced key column
    /// layout (when each key pair shares the same column name and no custom
    /// condition is set).
    #[serde(default, skip_serializing_if = "is_false")]
    pub using_layout: bool,
}

/// Metadata carried on line 1 of a Brightfield pre-join key-cleaning SQL step
/// (`-- brightfield-clean-keys: <json>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrightfieldCleanKeysHeader {
    pub source_table: String,
    pub side: CleanSide,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_columns: Vec<String>,
    #[serde(default, skip_serializing_if = "KeyNormalise::is_empty")]
    pub normalise: KeyNormalise,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mappings: Vec<KeyMapping>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exclude_values: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub exclude_nulls: bool,
}

/// Quote `name` as a DuckDB SQL identifier (`"` -> `""`).
fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Quote `value` as a DuckDB SQL string literal (`'` -> `''`).
fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Name of the temporary normalised key helper column for `column`.
fn join_key_helper_column(column: &str) -> String {
    format!("{JOIN_KEY_HELPER_PREFIX}{column}")
}

/// Escape `prefix` (or `<right_table>_` when absent) for DuckDB's
/// `COLUMNS(...) AS '<prefix>\0'` rename pattern.
fn escape_join_prefix(given: Option<&str>, right_table: &str) -> String {
    match given.filter(|p| !p.is_empty()) {
        Some(prefix) => prefix.replace('\\', "\\\\").replace('\'', "''"),
        None => format!("{right_table}_")
            .replace('\\', "\\\\")
            .replace('\'', "''"),
    }
}

/// Parse a leading `-- brightfield-join: <json>` comment on line 1 of `sql`.
#[must_use]
pub fn parse_brightfield_join_header(sql: &str) -> Option<BrightfieldJoinHeader> {
    let first = sql.lines().next()?.trim_end_matches('\r');
    let json = first.strip_prefix(BRIGHTFIELD_JOIN_HEADER)?.trim();
    serde_json::from_str(json).ok()
}

/// Parse a leading `-- brightfield-clean-keys: <json>` comment on line 1 of `sql`.
#[must_use]
pub fn parse_brightfield_clean_keys_header(sql: &str) -> Option<BrightfieldCleanKeysHeader> {
    let first = sql.lines().next()?.trim_end_matches('\r');
    let json = first.strip_prefix(BRIGHTFIELD_CLEAN_KEYS_HEADER)?.trim();
    serde_json::from_str(json).ok()
}

/// Parse join metadata from either a Brightfield join SQL step
/// (`-- brightfield-join: <json>`) or an unedited `arc operation record join-tables`
/// SQL file (`-- generated:` + `-- operation: <json>`).
#[must_use]
pub fn parse_join_step_metadata(sql: &str) -> Option<BrightfieldJoinHeader> {
    if let Some(header) = parse_brightfield_join_header(sql) {
        return Some(header);
    }
    let mut lines = sql.lines();
    let first = lines.next()?.trim_end_matches('\r').trim_start();
    if !first.starts_with("-- generated:") {
        return None;
    }
    let second = lines.next()?.trim_end_matches('\r').trim_start();
    let record = second.strip_prefix("-- operation:")?.trim();
    let parsed: serde_json::Value = serde_json::from_str(record).ok()?;
    if parsed.get("operation").and_then(serde_json::Value::as_str) != Some("join-tables") {
        return None;
    }
    let left_table = parsed
        .get("on")
        .and_then(serde_json::Value::as_str)?
        .to_string();
    let right_table = parsed
        .pointer("/reads/other")
        .and_then(serde_json::Value::as_str)?
        .to_string();
    let args = parsed
        .get("arguments")
        .and_then(serde_json::Value::as_object);
    let kind = args
        .and_then(|a| a.get("kind"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("left")
        .to_ascii_lowercase();
    let prefix = args
        .and_then(|a| a.get("prefix"))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let using_cols: Option<Vec<String>> = args.and_then(|a| a.get("using")).and_then(|v| {
        if let Some(arr) = v.as_array() {
            let cols: Vec<String> = arr
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            (!cols.is_empty()).then_some(cols)
        } else {
            v.as_str().and_then(|s| {
                let cols: Vec<String> = s
                    .split(',')
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                    .map(str::to_string)
                    .collect();
                (!cols.is_empty()).then_some(cols)
            })
        }
    });

    let (left_columns, right_columns, condition, using_layout) = if let Some(cols) = using_cols {
        (cols.clone(), cols, None, true)
    } else if let Some(cond) = args
        .and_then(|a| a.get("condition"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some((l_cols, r_cols)) = parse_equality_condition(cond, &left_table, &right_table) {
            (l_cols, r_cols, None, false)
        } else {
            (Vec::new(), Vec::new(), Some(cond.to_string()), false)
        }
    } else {
        (Vec::new(), Vec::new(), None, false)
    };

    Some(BrightfieldJoinHeader {
        left_table,
        right_table,
        kind,
        left_columns,
        right_columns,
        condition,
        prefix,
        left_clean_step: None,
        right_clean_step: None,
        key_cleaning: None,
        using_layout,
    })
}

/// Parse a simple `AND`-separated chain of `<table>.<col> = <other>.<col>`
/// equality clauses between `left_table` and `right_table`. Returns `None` if
/// any conjunct uses a different operator, function, parenthesised expression,
/// or unrelated table.
fn parse_equality_condition(
    condition: &str,
    left_table: &str,
    right_table: &str,
) -> Option<(Vec<String>, Vec<String>)> {
    let parts = split_top_level_and(condition)?;
    let mut left_cols = Vec::with_capacity(parts.len());
    let mut right_cols = Vec::with_capacity(parts.len());
    for part in parts {
        let (lhs, rhs) = split_single_equals(part)?;
        let (lt, lc) = parse_qualified_ident(lhs)?;
        let (rt, rc) = parse_qualified_ident(rhs)?;
        if lt.eq_ignore_ascii_case(left_table) && rt.eq_ignore_ascii_case(right_table) {
            left_cols.push(lc);
            right_cols.push(rc);
        } else if lt.eq_ignore_ascii_case(right_table) && rt.eq_ignore_ascii_case(left_table) {
            left_cols.push(rc);
            right_cols.push(lc);
        } else {
            return None;
        }
    }
    (!left_cols.is_empty()).then_some((left_cols, right_cols))
}

/// Split `sql` on top-level `AND` keywords outside double/single quotes and
/// parentheses. Rejects unbalanced quotes or parentheses.
pub(crate) fn split_top_level_and(sql: &str) -> Option<Vec<&str>> {
    let bytes = sql.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut in_double = false;
    let mut in_single = false;
    let mut depth = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if b == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => {
                in_double = true;
                i += 1;
            }
            b'\'' => {
                in_single = true;
                i += 1;
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.checked_sub(1)?;
                i += 1;
            }
            _ => {
                if depth == 0
                    && i + 3 <= bytes.len()
                    && bytes[i..i + 3].eq_ignore_ascii_case(b"AND")
                    && (i == 0 || bytes[i - 1].is_ascii_whitespace())
                    && (i + 3 == bytes.len() || bytes[i + 3].is_ascii_whitespace())
                {
                    let seg = sql[start..i].trim();
                    if seg.is_empty() {
                        return None;
                    }
                    parts.push(seg);
                    i += 3;
                    start = i;
                } else {
                    i += 1;
                }
            }
        }
    }
    if in_double || in_single || depth != 0 {
        return None;
    }
    let tail = sql[start..].trim();
    if tail.is_empty() {
        return None;
    }
    parts.push(tail);
    Some(parts)
}

/// Split a single equality conjunct `lhs = rhs`, rejecting `!=`, `<=`, `>=`, `<>`,
/// `==`, or multiple `=` signs outside double quotes.
fn split_single_equals(clause: &str) -> Option<(&str, &str)> {
    let bytes = clause.as_bytes();
    let mut in_double = false;
    let mut eq_pos = None;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                if in_double && bytes.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                in_double = !in_double;
            }
            b'\'' | b'(' | b')' if !in_double => return None,
            b'=' if !in_double => {
                let prev = i.checked_sub(1).and_then(|p| bytes.get(p)).copied();
                let next = bytes.get(i + 1).copied();
                if matches!(prev, Some(b'!' | b'<' | b'>' | b'=')) || next == Some(b'=') {
                    return None;
                }
                if eq_pos.is_some() {
                    return None;
                }
                eq_pos = Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    if in_double {
        return None;
    }
    let pos = eq_pos?;
    let lhs = clause[..pos].trim();
    let rhs = clause[pos + 1..].trim();
    (!lhs.is_empty() && !rhs.is_empty()).then_some((lhs, rhs))
}

/// Parse `<table_ident>.<col_ident>` where each identifier is bare or double-quoted.
fn parse_qualified_ident(text: &str) -> Option<(String, String)> {
    let (table, rest) = take_sql_ident(text.trim())?;
    let rest = rest.trim_start().strip_prefix('.')?.trim_start();
    let (col, tail) = take_sql_ident(rest)?;
    tail.trim().is_empty().then_some((table, col))
}

/// Read one bare or double-quoted SQL identifier from the front of `text`.
fn take_sql_ident(text: &str) -> Option<(String, &str)> {
    if let Some(after_open) = text.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = after_open.char_indices().peekable();
        while let Some((idx, ch)) = chars.next() {
            if ch == '"' {
                if let Some(&(_, '"')) = chars.peek() {
                    chars.next();
                    out.push('"');
                    continue;
                }
                return (!out.is_empty()).then_some((out, &after_open[idx + 1..]));
            }
            out.push(ch);
        }
        return None;
    }
    let bytes = text.as_bytes();
    let first = *bytes.first()?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let end = bytes
        .iter()
        .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .unwrap_or(bytes.len());
    Some((text[..end].to_string(), &text[end..]))
}

/// Wrap `base_expr` in the enabled symmetric normalisation functions in fixed
/// order: `CAST(<base_expr> AS VARCHAR)` -> `trim` -> `lower` ->
/// `strip_accents` -> `regexp_replace(..., '\s+', '', 'g')`.
///
/// Returns `base_expr` unchanged when no normalisation flag is set.
#[must_use]
pub fn normalised_key_expr(base_expr: &str, normalise: KeyNormalise) -> String {
    if !normalise.any() {
        return base_expr.to_string();
    }
    let mut expr = format!("CAST({base_expr} AS VARCHAR)");
    if normalise.trim_spaces {
        expr = format!("trim({expr})");
    }
    if normalise.ignore_case {
        expr = format!("lower({expr})");
    }
    if normalise.strip_accents {
        expr = format!("strip_accents({expr})");
    }
    if normalise.ignore_whitespace {
        expr = format!("regexp_replace({expr}, '\\s+', '', 'g')");
    }
    expr
}

/// Build the `CASE "<col>" WHEN ... ELSE "<col>" END` expression for one column's
/// value mappings when `mappings` is non-empty.
fn value_map_case_expr(column: &str, mappings: &[&KeyMapping]) -> Option<String> {
    if mappings.is_empty() {
        return None;
    }
    let qcol = quote_ident(column);
    let mut sql = format!("CASE {qcol}");
    for m in mappings {
        sql.push_str(&format!(
            " WHEN {} THEN {}",
            quote_literal(&m.from),
            quote_literal(&m.to)
        ));
    }
    sql.push_str(&format!(" ELSE {qcol} END"));
    Some(sql)
}

/// Deduplicate column names preserving first-seen order (case-insensitive).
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

/// Build the full SQL file for a pre-join key-cleaning step, opening with
/// `-- brightfield-clean-keys: <json>` ahead of
/// `CREATE OR REPLACE TABLE "<step_name>" AS`.
///
/// Value maps (`CASE "<col>" WHEN ... ELSE "<col>" END`) always run before
/// symmetric normalisation (`CAST(... AS VARCHAR)` -> `trim` -> `lower` ->
/// `strip_accents` -> `regexp_replace(..., '\s+', '', 'g')`). When no
/// symmetric normalisation chip is enabled, `SELECT * REPLACE (...)` updates
/// mapped columns in place with no `__join_key_*` columns. Non-NULL exclusions
/// preserve NULL-key rows (`"<col>" IS NULL OR "<col>" NOT IN (...)`) unless
/// `header.exclude_nulls` is enabled.
#[must_use]
pub fn clean_step_sql(step_name: &str, header: &BrightfieldCleanKeysHeader) -> String {
    let header_json =
        serde_json::to_string(header).expect("BrightfieldCleanKeysHeader serialises to JSON");

    // Group value mappings by column in deterministic order: key_columns first,
    // then any additional mapped columns in first-seen order.
    let mut mapped_order: Vec<String> = Vec::new();
    for col in &header.key_columns {
        if header
            .mappings
            .iter()
            .any(|m| m.column.eq_ignore_ascii_case(col))
            && !mapped_order.iter().any(|c| c.eq_ignore_ascii_case(col))
        {
            mapped_order.push(col.clone());
        }
    }
    for m in &header.mappings {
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
        let col_maps: Vec<&KeyMapping> = header
            .mappings
            .iter()
            .filter(|m| m.column.eq_ignore_ascii_case(col))
            .collect();
        if let Some(case_expr) = value_map_case_expr(col, &col_maps) {
            replace_items.push(format!("  {case_expr} AS {}", quote_ident(col)));
            mapped_exprs.insert(col.to_ascii_lowercase(), case_expr);
        }
    }

    let mut helper_items = Vec::new();
    if header.normalise.any() {
        for col in unique_columns(header.key_columns.iter().map(String::as_str)) {
            let base = mapped_exprs
                .get(&col.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| quote_ident(&col));
            let norm = normalised_key_expr(&base, header.normalise);
            helper_items.push(format!(
                "  {norm} AS {}",
                quote_ident(&join_key_helper_column(&col))
            ));
        }
    }

    let mut select_clause = if replace_items.is_empty() {
        "SELECT *".to_string()
    } else {
        format!("SELECT * REPLACE (\n{}\n)", replace_items.join(",\n"))
    };
    if !helper_items.is_empty() {
        select_clause.push_str(",\n");
        select_clause.push_str(&helper_items.join(",\n"));
    }

    let mut predicates: Vec<(String, bool)> = Vec::new();
    if header.exclude_nulls {
        for col in unique_columns(header.key_columns.iter().map(String::as_str)) {
            predicates.push((format!("{} IS NOT NULL", quote_ident(&col)), false));
        }
    }
    for (col, values) in &header.exclude_values {
        if values.is_empty() {
            continue;
        }
        let qcol = quote_ident(col);
        let literals = values
            .iter()
            .map(|v| quote_literal(v))
            .collect::<Vec<_>>()
            .join(", ");
        if header.exclude_nulls {
            predicates.push((format!("{qcol} NOT IN ({literals})"), false));
        } else {
            predicates.push((
                format!("{qcol} IS NULL OR {qcol} NOT IN ({literals})"),
                true,
            ));
        }
    }

    let where_clause = if predicates.is_empty() {
        String::new()
    } else if predicates.len() == 1 {
        format!("\nWHERE {}", predicates[0].0)
    } else {
        let joined = predicates
            .into_iter()
            .map(|(expr, needs_parens)| {
                if needs_parens {
                    format!("({expr})")
                } else {
                    expr
                }
            })
            .collect::<Vec<_>>()
            .join(" AND ");
        format!("\nWHERE {joined}")
    };

    format!(
        "{BRIGHTFIELD_CLEAN_KEYS_HEADER} {header_json}\nCREATE OR REPLACE TABLE {} AS\n{select_clause}\nFROM {}{where_clause};\n",
        quote_ident(step_name),
        quote_ident(&header.source_table),
    )
}

/// Build the full SQL file for a Brightfield-managed materialised join step,
/// opening with `-- brightfield-join: <json>` ahead of
/// `CREATE OR REPLACE TABLE "<step_name>" AS`.
///
/// `key_pair_types_differ` carries one `bool` per key pair indicating whether
/// the left and right columns have differing storage types (for `using` layouts
/// so `coalesce` casts both sides to `VARCHAR` and preserves the shared key
/// column name). Empty or shorter slices default to `false` (matching types).
#[must_use]
pub fn materialised_join_sql(
    step_name: &str,
    header: &BrightfieldJoinHeader,
    key_pair_types_differ: &[bool],
) -> String {
    let header_json =
        serde_json::to_string(header).expect("BrightfieldJoinHeader serialises to JSON");

    let kind_lower = match header.kind.trim().to_ascii_lowercase().as_str() {
        "" => "left".to_string(),
        other => other.to_string(),
    };
    let kind_upper = kind_lower.to_ascii_uppercase();
    let is_cross = kind_lower == "cross";

    let left_src = if is_cross {
        header.left_table.as_str()
    } else {
        header
            .left_clean_step
            .as_deref()
            .unwrap_or(&header.left_table)
    };
    let right_src = if is_cross {
        header.right_table.as_str()
    } else {
        header
            .right_clean_step
            .as_deref()
            .unwrap_or(&header.right_table)
    };
    let custom_cond = if is_cross {
        None
    } else {
        header
            .condition
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };

    let has_normalise = !is_cross
        && header
            .key_cleaning
            .as_ref()
            .is_some_and(|kc| kc.normalise.any());

    let left_helpers: Vec<String> = if has_normalise {
        unique_columns(header.left_columns.iter().map(String::as_str))
            .into_iter()
            .map(|c| join_key_helper_column(&c))
            .collect()
    } else {
        Vec::new()
    };
    let right_helpers: Vec<String> = if has_normalise {
        unique_columns(header.right_columns.iter().map(String::as_str))
            .into_iter()
            .map(|c| join_key_helper_column(&c))
            .collect()
    } else {
        Vec::new()
    };

    let format_exclude = |cols: &[String]| -> String {
        cols.iter()
            .map(|c| quote_ident(c))
            .collect::<Vec<_>>()
            .join(", ")
    };

    let prefix = escape_join_prefix(header.prefix.as_deref(), &header.right_table);

    // Custom SQL `ON` conditions reference the original table names; alias
    // clean steps back to those names when joining distinct tables (or `t`/`o`
    // for self-joins) and strip any `__join_key_*` helper columns.
    if let Some(cond) = custom_cond {
        let same_table = header.left_table.eq_ignore_ascii_case(&header.right_table);
        let (lt_ref, rt_ref, from_expr, join_expr) = if same_table {
            (
                "t".to_string(),
                "o".to_string(),
                format!("{} AS t", quote_ident(left_src)),
                format!("{} AS o", quote_ident(right_src)),
            )
        } else {
            let lt_ref = quote_ident(&header.left_table);
            let rt_ref = quote_ident(&header.right_table);
            let from_expr = if left_src.eq_ignore_ascii_case(&header.left_table) {
                quote_ident(left_src)
            } else {
                format!("{} AS {lt_ref}", quote_ident(left_src))
            };
            let join_expr = if right_src.eq_ignore_ascii_case(&header.right_table) {
                quote_ident(right_src)
            } else {
                format!("{} AS {rt_ref}", quote_ident(right_src))
            };
            (lt_ref, rt_ref, from_expr, join_expr)
        };
        let left_part = if left_helpers.is_empty() {
            format!("{lt_ref}.*")
        } else {
            format!("{lt_ref}.* EXCLUDE ({})", format_exclude(&left_helpers))
        };
        let right_part = if right_helpers.is_empty() {
            format!("COLUMNS({rt_ref}.*) AS '{prefix}\\0'")
        } else {
            format!(
                "COLUMNS({rt_ref}.* EXCLUDE ({})) AS '{prefix}\\0'",
                format_exclude(&right_helpers)
            )
        };
        let select = if matches!(kind_lower.as_str(), "semi" | "anti") {
            left_part
        } else {
            format!("{left_part}, {right_part}")
        };
        return format!(
            "{BRIGHTFIELD_JOIN_HEADER} {header_json}\nCREATE OR REPLACE TABLE {} AS\nSELECT {select}\nFROM {from_expr}\n{kind_upper} JOIN {join_expr} ON {cond};\n",
            quote_ident(step_name),
        );
    }

    let is_using_layout = !is_cross
        && header.using_layout
        && !header.left_columns.is_empty()
        && header.left_columns.len() == header.right_columns.len()
        && header
            .left_columns
            .iter()
            .zip(&header.right_columns)
            .all(|(l, r)| l.eq_ignore_ascii_case(r));

    let select = if matches!(kind_lower.as_str(), "semi" | "anti") {
        if left_helpers.is_empty() {
            "t.*".to_string()
        } else {
            format!("t.* EXCLUDE ({})", format_exclude(&left_helpers))
        }
    } else if is_using_layout {
        let coalesced: Vec<String> = header
            .left_columns
            .iter()
            .zip(&header.right_columns)
            .enumerate()
            .map(|(idx, (l_col, r_col))| {
                let ql = quote_ident(l_col);
                let qr = quote_ident(r_col);
                if key_pair_types_differ.get(idx).copied().unwrap_or(false) {
                    format!("coalesce(CAST(t.{ql} AS VARCHAR), CAST(o.{qr} AS VARCHAR)) AS {ql}")
                } else {
                    format!("coalesce(t.{ql}, o.{qr}) AS {ql}")
                }
            })
            .collect();
        let left_excl = unique_columns(
            header
                .left_columns
                .iter()
                .chain(&left_helpers)
                .map(String::as_str),
        );
        let right_excl = unique_columns(
            header
                .right_columns
                .iter()
                .chain(&right_helpers)
                .map(String::as_str),
        );
        format!(
            "{}, COLUMNS(t.* EXCLUDE ({})), COLUMNS(o.* EXCLUDE ({})) AS '{prefix}\\0'",
            coalesced.join(", "),
            format_exclude(&left_excl),
            format_exclude(&right_excl),
        )
    } else {
        let left_part = if left_helpers.is_empty() {
            "t.*".to_string()
        } else {
            format!("t.* EXCLUDE ({})", format_exclude(&left_helpers))
        };
        let right_part = if right_helpers.is_empty() {
            format!("COLUMNS(o.*) AS '{prefix}\\0'")
        } else {
            format!(
                "COLUMNS(o.* EXCLUDE ({})) AS '{prefix}\\0'",
                format_exclude(&right_helpers)
            )
        };
        format!("{left_part}, {right_part}")
    };

    let join_clause = if kind_lower == "cross" {
        format!("CROSS JOIN {} AS o", quote_ident(right_src))
    } else {
        let on_parts: Vec<String> = header
            .left_columns
            .iter()
            .zip(&header.right_columns)
            .map(|(l_col, r_col)| {
                if has_normalise {
                    format!(
                        "t.{} = o.{}",
                        quote_ident(&join_key_helper_column(l_col)),
                        quote_ident(&join_key_helper_column(r_col)),
                    )
                } else {
                    format!("t.{} = o.{}", quote_ident(l_col), quote_ident(r_col))
                }
            })
            .collect();
        format!(
            "{kind_upper} JOIN {} AS o ON {}",
            quote_ident(right_src),
            on_parts.join(" AND ")
        )
    };

    format!(
        "{BRIGHTFIELD_JOIN_HEADER} {header_json}\nCREATE OR REPLACE TABLE {} AS\nSELECT {select}\nFROM {} AS t\n{join_clause};\n",
        quote_ident(step_name),
        quote_ident(left_src),
    )
}

/// Pick `base` or `base_2`, `base_3`, ... free of `taken` (case-insensitively).
fn free_step_name(base: String, taken_lower: &BTreeSet<String>) -> String {
    if !taken_lower.contains(&base.to_ascii_lowercase()) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|cand| !taken_lower.contains(&cand.to_ascii_lowercase()))
        .unwrap_or(base)
}

/// Disambiguate a materialised join step name against existing steps in `taken`:
/// `<left>_joined_<right>`, then `<left>_joined_<right>_on_<left_key>` when a
/// key column is provided and the base collides, then `_2`, `_3`, ... on
/// further collisions.
#[must_use]
pub fn disambiguate_join_step_name(
    left: &str,
    right: &str,
    left_key: Option<&str>,
    taken: &BTreeSet<String>,
) -> String {
    let taken_lower: BTreeSet<String> = taken.iter().map(|s| s.to_ascii_lowercase()).collect();
    let l = match crate::generated::slug(left) {
        s if s.is_empty() => "table".to_string(),
        s => s,
    };
    let r = match crate::generated::slug(right) {
        s if s.is_empty() => "table".to_string(),
        s => s,
    };
    let base = format!("{l}_joined_{r}");
    if !taken_lower.contains(&base.to_ascii_lowercase()) {
        return base;
    }
    if let Some(key) = left_key
        .map(crate::generated::slug)
        .filter(|k| !k.is_empty())
    {
        return free_step_name(format!("{base}_on_{key}"), &taken_lower);
    }
    free_step_name(base, &taken_lower)
}

/// Disambiguate a pre-join key-cleaning step name against existing steps in
/// `taken`: `<table>_clean_keys`, then `<table>_<key>_clean_keys` when a key
/// column is provided and the base collides, then `_2`, `_3`, ... on further
/// collisions.
#[must_use]
pub fn disambiguate_clean_step_name(
    table: &str,
    key_column: Option<&str>,
    taken: &BTreeSet<String>,
) -> String {
    let taken_lower: BTreeSet<String> = taken.iter().map(|s| s.to_ascii_lowercase()).collect();
    let t = match crate::generated::slug(table) {
        s if s.is_empty() => "table".to_string(),
        s => s,
    };
    let base = format!("{t}_clean_keys");
    if !taken_lower.contains(&base.to_ascii_lowercase()) {
        return base;
    }
    if let Some(key) = key_column
        .map(crate::generated::slug)
        .filter(|k| !k.is_empty())
    {
        return free_step_name(format!("{t}_{key}_clean_keys"), &taken_lower);
    }
    free_step_name(base, &taken_lower)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use brightfield_ossie::{KeyCleaning, KeyMapping, KeyNormalise};

    use super::*;

    #[test]
    fn clean_step_sql_maps_before_normalise_and_handles_helper_columns() {
        // Without symmetric chips: SELECT * REPLACE (...) and zero __join_key_* columns.
        let map_only = BrightfieldCleanKeysHeader {
            source_table: "world_cities".to_string(),
            side: CleanSide::Left,
            key_columns: vec!["country".to_string()],
            normalise: KeyNormalise::default(),
            mappings: vec![KeyMapping {
                column: "country".to_string(),
                from: "Cote d'Ivoire".to_string(),
                to: "Ivory Coast".to_string(),
            }],
            exclude_values: BTreeMap::new(),
            exclude_nulls: false,
        };
        let sql_map_only = clean_step_sql("world_cities_clean_keys", &map_only);
        assert!(sql_map_only.starts_with(BRIGHTFIELD_CLEAN_KEYS_HEADER));
        assert!(sql_map_only.contains("CREATE OR REPLACE TABLE \"world_cities_clean_keys\" AS\n"));
        assert!(sql_map_only.contains("SELECT * REPLACE ("));
        assert!(sql_map_only.contains(
            "CASE \"country\" WHEN 'Cote d''Ivoire' THEN 'Ivory Coast' ELSE \"country\" END AS \"country\""
        ));
        assert!(!sql_map_only.contains("__join_key_"));
        assert_eq!(
            parse_brightfield_clean_keys_header(&sql_map_only),
            Some(map_only)
        );

        // With symmetric chips: CASE runs inside CAST(... AS VARCHAR) -> trim -> lower -> strip_accents -> regexp_replace.
        let with_chips = BrightfieldCleanKeysHeader {
            source_table: "world_cities".to_string(),
            side: CleanSide::Left,
            key_columns: vec!["country".to_string()],
            normalise: KeyNormalise {
                trim_spaces: true,
                ignore_case: true,
                strip_accents: true,
                ignore_whitespace: true,
            },
            mappings: vec![KeyMapping {
                column: "country".to_string(),
                from: "US".to_string(),
                to: "United States".to_string(),
            }],
            exclude_values: BTreeMap::new(),
            exclude_nulls: false,
        };
        let sql_chips = clean_step_sql("world_cities_clean_keys", &with_chips);
        let expected_helper = "regexp_replace(strip_accents(lower(trim(CAST(CASE \"country\" WHEN 'US' THEN 'United States' ELSE \"country\" END AS VARCHAR)))), '\\s+', '', 'g') AS \"__join_key_country\"";
        assert!(
            sql_chips.contains(expected_helper),
            "expected helper expr in:\n{sql_chips}"
        );
    }

    #[test]
    fn clean_step_sql_exclusions_preserve_nulls_unless_exclude_nulls_enabled() {
        let keep_nulls = BrightfieldCleanKeysHeader {
            source_table: "world_cities".to_string(),
            side: CleanSide::Left,
            key_columns: vec!["country".to_string()],
            normalise: KeyNormalise::default(),
            mappings: Vec::new(),
            exclude_values: BTreeMap::from([("country".to_string(), vec!["XK".to_string()])]),
            exclude_nulls: false,
        };
        let sql_keep = clean_step_sql("world_cities_clean_keys", &keep_nulls);
        assert!(
            sql_keep.contains("WHERE \"country\" IS NULL OR \"country\" NOT IN ('XK')"),
            "non-NULL exclusion must preserve NULL rows:\n{sql_keep}"
        );
        assert!(!sql_keep.contains("IS NOT NULL"));

        let drop_nulls = BrightfieldCleanKeysHeader {
            exclude_nulls: true,
            ..keep_nulls
        };
        let sql_drop = clean_step_sql("world_cities_clean_keys", &drop_nulls);
        assert!(
            sql_drop.contains("\"country\" IS NOT NULL"),
            "exclude_nulls must emit IS NOT NULL:\n{sql_drop}"
        );
        assert!(sql_drop.contains("NOT IN ('XK')"), "{sql_drop}");
    }

    #[test]
    fn materialised_join_sql_covers_using_mixed_types_condition_and_semi_anti() {
        let norm_clean = KeyCleaning {
            normalise: KeyNormalise {
                trim_spaces: true,
                ignore_case: true,
                ..KeyNormalise::default()
            },
            ..KeyCleaning::default()
        };

        // `using` layout with differing storage types (INTEGER vs VARCHAR).
        let using_header = BrightfieldJoinHeader {
            left_table: "orders".to_string(),
            right_table: "customers".to_string(),
            kind: "left".to_string(),
            left_columns: vec!["id".to_string()],
            right_columns: vec!["id".to_string()],
            condition: None,
            prefix: Some("cust_".to_string()),
            left_clean_step: Some("orders_clean_keys".to_string()),
            right_clean_step: Some("customers_clean_keys".to_string()),
            key_cleaning: Some(norm_clean.clone()),
            using_layout: true,
        };
        let sql_mixed_types =
            materialised_join_sql("orders_joined_customers", &using_header, &[true]);
        assert!(sql_mixed_types.starts_with(BRIGHTFIELD_JOIN_HEADER));
        assert!(
            sql_mixed_types.contains("\nCREATE OR REPLACE TABLE \"orders_joined_customers\" AS\n")
        );
        assert!(
            sql_mixed_types.contains(
                "coalesce(CAST(t.\"id\" AS VARCHAR), CAST(o.\"id\" AS VARCHAR)) AS \"id\""
            ),
            "{sql_mixed_types}"
        );
        assert!(
            sql_mixed_types.contains("EXCLUDE (\"id\", \"__join_key_id\")"),
            "{sql_mixed_types}"
        );
        assert!(
            sql_mixed_types.contains("AS 'cust_\\0'"),
            "{sql_mixed_types}"
        );
        assert_eq!(
            parse_brightfield_join_header(&sql_mixed_types),
            Some(using_header.clone())
        );

        // `using` layout with matching storage types.
        let sql_same_types =
            materialised_join_sql("orders_joined_customers", &using_header, &[false]);
        assert!(
            sql_same_types.contains("coalesce(t.\"id\", o.\"id\") AS \"id\""),
            "{sql_same_types}"
        );

        // `semi` / `anti` emit SELECT t.* EXCLUDE (...) with no prefix or right columns.
        let semi_header = BrightfieldJoinHeader {
            kind: "semi".to_string(),
            prefix: None,
            ..using_header.clone()
        };
        let sql_semi = materialised_join_sql("orders_joined_customers", &semi_header, &[]);
        assert!(
            sql_semi.contains("SELECT t.* EXCLUDE (\"__join_key_id\")"),
            "{sql_semi}"
        );
        assert!(!sql_semi.contains("COLUMNS(o."));

        // `condition` / mixed layout emits COLUMNS(o.* EXCLUDE (...)) AS '<prefix>\0'.
        let cond_header = BrightfieldJoinHeader {
            left_table: "world_cities".to_string(),
            right_table: "countries".to_string(),
            kind: "left".to_string(),
            left_columns: vec!["country".to_string()],
            right_columns: vec!["name".to_string()],
            condition: None,
            prefix: Some("ctry_".to_string()),
            left_clean_step: Some("world_cities_clean_keys".to_string()),
            right_clean_step: Some("countries_clean_keys".to_string()),
            key_cleaning: Some(norm_clean),
            using_layout: false,
        };
        let sql_cond = materialised_join_sql("world_cities_joined_countries", &cond_header, &[]);
        assert!(
            sql_cond.contains(
                "SELECT t.* EXCLUDE (\"__join_key_country\"), COLUMNS(o.* EXCLUDE (\"__join_key_name\")) AS 'ctry_\\0'"
            ),
            "{sql_cond}"
        );
    }

    #[test]
    fn parse_join_step_metadata_reads_brightfield_and_arc_generated_headers() {
        let arc_using = "-- generated: join-tables on orders, customers\n\
-- operation: {\"arguments\":{\"kind\":\"inner\",\"prefix\":\"cust_\",\"using\":[\"customer_id\"]},\"on\":\"orders\",\"operation\":\"join-tables\",\"reads\":{\"other\":\"customers\"}}\n\
CREATE OR REPLACE TABLE \"orders_joined_customers\" AS\n\
SELECT customer_id, COLUMNS(orders.* EXCLUDE (customer_id)), COLUMNS(customers.* EXCLUDE (customer_id)) AS 'cust_\\0'\n\
FROM orders\n\
INNER JOIN customers USING (customer_id);\n";
        let meta = parse_join_step_metadata(arc_using).expect("parses arc using join");
        assert_eq!(meta.left_table, "orders");
        assert_eq!(meta.right_table, "customers");
        assert_eq!(meta.kind, "inner");
        assert_eq!(meta.left_columns, vec!["customer_id"]);
        assert_eq!(meta.right_columns, vec!["customer_id"]);
        assert_eq!(meta.prefix.as_deref(), Some("cust_"));
        assert!(meta.using_layout);
        assert_eq!(meta.condition, None);

        let arc_cond = "-- generated: join-tables on flights, airports\n\
-- operation: {\"arguments\":{\"condition\":\"\\\"flights\\\".\\\"origin\\\" = \\\"airports\\\".\\\"code\\\"\"},\"on\":\"flights\",\"operation\":\"join-tables\",\"reads\":{\"other\":\"airports\"}}\n\
CREATE OR REPLACE TABLE \"flights_joined_airports\" AS\n\
SELECT flights.*, COLUMNS(airports.*) AS 'airports_\\0'\n\
FROM flights\n\
LEFT JOIN airports ON \"flights\".\"origin\" = \"airports\".\"code\";\n";
        let cond_meta = parse_join_step_metadata(arc_cond).expect("parses arc equality condition");
        assert_eq!(cond_meta.left_table, "flights");
        assert_eq!(cond_meta.right_table, "airports");
        assert_eq!(cond_meta.kind, "left");
        assert_eq!(cond_meta.left_columns, vec!["origin"]);
        assert_eq!(cond_meta.right_columns, vec!["code"]);
        assert!(!cond_meta.using_layout);
        assert_eq!(cond_meta.condition, None);

        let arc_range = "-- generated: join-tables on events, windows\n\
-- operation: {\"arguments\":{\"condition\":\"events.ts >= windows.start AND events.ts < windows.finish\"},\"on\":\"events\",\"operation\":\"join-tables\",\"reads\":{\"other\":\"windows\"}}\n\
CREATE OR REPLACE TABLE \"events_joined_windows\" AS\n\
SELECT events.*, COLUMNS(windows.*) AS 'windows_\\0'\n\
FROM events\n\
LEFT JOIN windows ON events.ts >= windows.start AND events.ts < windows.finish;\n";
        let range_meta = parse_join_step_metadata(arc_range).expect("parses range condition");
        assert!(range_meta.left_columns.is_empty());
        assert_eq!(
            range_meta.condition.as_deref(),
            Some("events.ts >= windows.start AND events.ts < windows.finish")
        );

        let bf_header = BrightfieldJoinHeader {
            left_table: "world_cities".to_string(),
            right_table: "countries".to_string(),
            kind: "left".to_string(),
            left_columns: vec!["country".to_string()],
            right_columns: vec!["name".to_string()],
            condition: None,
            prefix: None,
            left_clean_step: None,
            right_clean_step: None,
            key_cleaning: None,
            using_layout: false,
        };
        let bf_sql = materialised_join_sql("world_cities_joined_countries", &bf_header, &[]);
        assert_eq!(parse_join_step_metadata(&bf_sql), Some(bf_header));
    }

    #[test]
    fn disambiguators_avoid_collisions_on_repeated_table_pairs() {
        let mut taken = BTreeSet::new();
        let j1 = disambiguate_join_step_name("flights", "airports", Some("origin"), &taken);
        assert_eq!(j1, "flights_joined_airports");
        taken.insert(j1);

        let j2 = disambiguate_join_step_name("flights", "airports", Some("dest"), &taken);
        assert_eq!(j2, "flights_joined_airports_on_dest");
        taken.insert(j2);

        let j3 = disambiguate_join_step_name("flights", "airports", Some("dest"), &taken);
        assert_eq!(j3, "flights_joined_airports_on_dest_2");

        let mut clean_taken = BTreeSet::new();
        let c1 = disambiguate_clean_step_name("flights", Some("origin"), &clean_taken);
        assert_eq!(c1, "flights_clean_keys");
        clean_taken.insert(c1);

        let c2 = disambiguate_clean_step_name("flights", Some("dest"), &clean_taken);
        assert_eq!(c2, "flights_dest_clean_keys");
        clean_taken.insert(c2);

        let c3 = disambiguate_clean_step_name("flights", Some("dest"), &clean_taken);
        assert_eq!(c3, "flights_dest_clean_keys_2");
    }

    #[test]
    fn parse_sql_step_accepts_brightfield_join_and_clean_keys_headers() {
        let clean_hdr = BrightfieldCleanKeysHeader {
            source_table: "world_cities".to_string(),
            side: CleanSide::Left,
            key_columns: vec!["country".to_string()],
            normalise: KeyNormalise {
                trim_spaces: true,
                ..KeyNormalise::default()
            },
            mappings: Vec::new(),
            exclude_values: BTreeMap::new(),
            exclude_nulls: false,
        };
        let clean_sql = clean_step_sql("world_cities_clean_keys", &clean_hdr);
        let parsed_clean = crate::generated::parse_sql_step("world_cities_clean_keys", &clean_sql)
            .expect("clean step parses via parse_sql_step");
        assert_eq!(parsed_clean.reads, vec!["world_cities"]);

        let join_hdr = BrightfieldJoinHeader {
            left_table: "world_cities".to_string(),
            right_table: "countries".to_string(),
            kind: "left".to_string(),
            left_columns: vec!["country".to_string()],
            right_columns: vec!["name".to_string()],
            condition: None,
            prefix: None,
            left_clean_step: Some("world_cities_clean_keys".to_string()),
            right_clean_step: Some("countries_clean_keys".to_string()),
            key_cleaning: Some(KeyCleaning {
                normalise: KeyNormalise {
                    trim_spaces: true,
                    ..KeyNormalise::default()
                },
                ..KeyCleaning::default()
            }),
            using_layout: false,
        };
        let join_sql = materialised_join_sql("world_cities_joined_countries", &join_hdr, &[]);
        let parsed_join =
            crate::generated::parse_sql_step("world_cities_joined_countries", &join_sql)
                .expect("join step parses via parse_sql_step");
        assert_eq!(
            parsed_join.reads,
            vec!["world_cities_clean_keys", "countries_clean_keys"]
        );
    }

    #[test]
    fn generated_clean_and_join_sql_execute_cleanly_in_duckdb() {
        let conn = duckdb::Connection::open_in_memory().expect("open in-memory duckdb");
        // Test 1: mixed INTEGER / VARCHAR storage types on a `using` layout with symmetric normalise,
        // plus non-NULL exclusion keeping NULL rows, plus CASE value map before normalise.
        conn.execute_batch(
            "CREATE TABLE orders (id INTEGER, amount DOUBLE);
             INSERT INTO orders VALUES (1, 10.0), (2, 20.0), (NULL, 5.0);
             CREATE TABLE customers (id VARCHAR, region VARCHAR);
             INSERT INTO customers VALUES (' 1 ', 'North'), ('2', 'South');",
        )
        .expect("seed mixed-type tables");

        let norm = KeyNormalise {
            trim_spaces: true,
            ignore_case: true,
            strip_accents: false,
            ignore_whitespace: false,
        };
        let left_clean_hdr = BrightfieldCleanKeysHeader {
            source_table: "orders".to_string(),
            side: CleanSide::Left,
            key_columns: vec!["id".to_string()],
            normalise: norm,
            mappings: Vec::new(),
            exclude_values: BTreeMap::new(),
            exclude_nulls: false,
        };
        let right_clean_hdr = BrightfieldCleanKeysHeader {
            source_table: "customers".to_string(),
            side: CleanSide::Right,
            key_columns: vec!["id".to_string()],
            normalise: norm,
            mappings: Vec::new(),
            exclude_values: BTreeMap::new(),
            exclude_nulls: false,
        };
        conn.execute_batch(&clean_step_sql("orders_clean_keys", &left_clean_hdr))
            .expect("orders clean step executes");
        conn.execute_batch(&clean_step_sql("customers_clean_keys", &right_clean_hdr))
            .expect("customers clean step executes");

        let join_hdr = BrightfieldJoinHeader {
            left_table: "orders".to_string(),
            right_table: "customers".to_string(),
            kind: "left".to_string(),
            left_columns: vec!["id".to_string()],
            right_columns: vec!["id".to_string()],
            condition: None,
            prefix: Some("cust_".to_string()),
            left_clean_step: Some("orders_clean_keys".to_string()),
            right_clean_step: Some("customers_clean_keys".to_string()),
            key_cleaning: Some(KeyCleaning {
                normalise: norm,
                ..KeyCleaning::default()
            }),
            using_layout: true,
        };
        conn.execute_batch(&materialised_join_sql(
            "orders_joined_customers",
            &join_hdr,
            &[true],
        ))
        .expect("mixed-type using join executes");

        let mut stmt = conn
            .prepare("SELECT column_name FROM (DESCRIBE orders_joined_customers)")
            .expect("describe output");
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .expect("query cols")
            .map(|r| r.expect("col name"))
            .collect();
        assert_eq!(cols, vec!["id", "amount", "cust_region"]);
        assert!(!cols.iter().any(|c| c.starts_with("__join_key_")));

        let matched: i64 = conn
            .query_row(
                "SELECT count(*) FROM orders_joined_customers WHERE cust_region IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .expect("count matched");
        assert_eq!(matched, 2);

        // Test 2: non-NULL exclusion preserves NULL rows while dropping excluded value.
        conn.execute_batch(
            "CREATE TABLE cities (city VARCHAR, country VARCHAR);
             INSERT INTO cities VALUES ('Paris', 'fr'), ('Pristina', 'XK'), ('Unknown', NULL);
             CREATE TABLE countries (name VARCHAR, iso VARCHAR);
             INSERT INTO countries VALUES ('France', 'FR');",
        )
        .expect("seed cities/countries");

        let city_clean_hdr = BrightfieldCleanKeysHeader {
            source_table: "cities".to_string(),
            side: CleanSide::Left,
            key_columns: vec!["country".to_string()],
            normalise: KeyNormalise {
                trim_spaces: true,
                ignore_case: true,
                strip_accents: true,
                ignore_whitespace: true,
            },
            mappings: vec![KeyMapping {
                column: "country".to_string(),
                from: "fr".to_string(),
                to: "France".to_string(),
            }],
            exclude_values: BTreeMap::from([("country".to_string(), vec!["XK".to_string()])]),
            exclude_nulls: false,
        };
        conn.execute_batch(&clean_step_sql("cities_clean_keys", &city_clean_hdr))
            .expect("cities clean step executes");
        let remaining: i64 = conn
            .query_row("SELECT count(*) FROM cities_clean_keys", [], |r| r.get(0))
            .expect("count remaining");
        assert_eq!(remaining, 2, "XK excluded while NULL row is preserved");
        let mapped_display: String = conn
            .query_row(
                "SELECT country FROM cities_clean_keys WHERE city = 'Paris'",
                [],
                |r| r.get(0),
            )
            .expect("mapped display value");
        assert_eq!(mapped_display, "France");
    }

    #[test]
    fn parse_join_step_metadata_handles_unquoted_non_ascii_identifiers_without_panicking() {
        let single = "-- generated: join-tables on städte, länder\n\
-- operation: {\"arguments\":{\"condition\":\"städte.land = länder.name\"},\"on\":\"städte\",\"operation\":\"join-tables\",\"reads\":{\"other\":\"länder\"}}\n\
CREATE OR REPLACE TABLE \"städte_joined_länder\" AS\n\
SELECT * FROM \"städte\" LEFT JOIN \"länder\" ON städte.land = länder.name;\n";
        let meta = parse_join_step_metadata(single).expect("non-ASCII condition parses safely");
        assert_eq!(meta.left_table, "städte");
        assert_eq!(meta.right_table, "länder");
        assert_eq!(meta.condition.as_deref(), Some("städte.land = länder.name"));

        let compound = "-- generated: join-tables on städte, länder\n\
-- operation: {\"arguments\":{\"condition\":\"städte.land = länder.name AND städte.code = länder.code\"},\"on\":\"städte\",\"operation\":\"join-tables\",\"reads\":{\"other\":\"länder\"}}\n\
CREATE OR REPLACE TABLE \"städte_joined_länder\" AS\n\
SELECT * FROM \"städte\" LEFT JOIN \"länder\" ON städte.land = länder.name AND städte.code = länder.code;\n";
        let compound_meta =
            parse_join_step_metadata(compound).expect("compound non-ASCII condition parses safely");
        assert_eq!(
            compound_meta.condition.as_deref(),
            Some("städte.land = länder.name AND städte.code = länder.code")
        );
    }

    #[test]
    fn materialised_join_sql_cross_join_ignores_stale_keys_and_executes_in_duckdb() {
        let conn = duckdb::Connection::open_in_memory().expect("open in-memory duckdb");
        conn.execute_batch(
            "CREATE TABLE sizes (size VARCHAR);
             INSERT INTO sizes VALUES ('S'), ('M');
             CREATE TABLE colours (colour VARCHAR);
             INSERT INTO colours VALUES ('Red'), ('Blue'), ('Green');",
        )
        .expect("seed cross tables");

        let cross_hdr = BrightfieldJoinHeader {
            left_table: "sizes".to_string(),
            right_table: "colours".to_string(),
            kind: "cross".to_string(),
            left_columns: vec!["size".to_string()],
            right_columns: vec!["size".to_string()],
            condition: Some("sizes.size = colours.colour".to_string()),
            prefix: Some("col_".to_string()),
            left_clean_step: None,
            right_clean_step: None,
            key_cleaning: Some(KeyCleaning {
                normalise: KeyNormalise {
                    trim_spaces: true,
                    ..KeyNormalise::default()
                },
                ..KeyCleaning::default()
            }),
            using_layout: true,
        };
        let sql = materialised_join_sql("sizes_joined_colours", &cross_hdr, &[true]);
        assert!(sql.contains("CROSS JOIN \"colours\" AS o;"), "{sql}");
        assert!(!sql.contains(" ON "), "{sql}");
        assert!(!sql.contains("coalesce("), "{sql}");
        assert!(!sql.contains("EXCLUDE"), "{sql}");

        conn.execute_batch(&sql).expect("cross join executes");
        let count: i64 = conn
            .query_row("SELECT count(*) FROM sizes_joined_colours", [], |r| {
                r.get(0)
            })
            .expect("count cross rows");
        assert_eq!(count, 6);
    }

    #[test]
    fn materialised_join_sql_cross_join_ignores_stale_clean_steps_in_duckdb() {
        let conn = duckdb::Connection::open_in_memory().expect("open in-memory duckdb");
        conn.execute_batch(
            "CREATE TABLE sizes (size VARCHAR);
             INSERT INTO sizes VALUES ('S'), ('M'), ('L');
             CREATE TABLE colours (colour VARCHAR);
             INSERT INTO colours VALUES ('Red'), ('Blue');",
        )
        .expect("seed cross tables");

        // Create stale clean steps that carry __join_key_* helper columns and row exclusions.
        let norm = KeyNormalise {
            trim_spaces: true,
            ignore_case: true,
            ..KeyNormalise::default()
        };
        let left_clean_hdr = BrightfieldCleanKeysHeader {
            source_table: "sizes".to_string(),
            side: CleanSide::Left,
            key_columns: vec!["size".to_string()],
            normalise: norm,
            mappings: Vec::new(),
            exclude_values: BTreeMap::from([("size".to_string(), vec!["L".to_string()])]),
            exclude_nulls: false,
        };
        let right_clean_hdr = BrightfieldCleanKeysHeader {
            source_table: "colours".to_string(),
            side: CleanSide::Right,
            key_columns: vec!["colour".to_string()],
            normalise: norm,
            mappings: Vec::new(),
            exclude_values: BTreeMap::new(),
            exclude_nulls: false,
        };
        conn.execute_batch(&clean_step_sql("sizes_clean_keys", &left_clean_hdr))
            .expect("left clean step executes");
        conn.execute_batch(&clean_step_sql("colours_clean_keys", &right_clean_hdr))
            .expect("right clean step executes");

        let cross_hdr = BrightfieldJoinHeader {
            left_table: "sizes".to_string(),
            right_table: "colours".to_string(),
            kind: "cross".to_string(),
            left_columns: vec!["size".to_string()],
            right_columns: vec!["colour".to_string()],
            condition: None,
            prefix: Some("col_".to_string()),
            left_clean_step: Some("sizes_clean_keys".to_string()),
            right_clean_step: Some("colours_clean_keys".to_string()),
            key_cleaning: Some(KeyCleaning {
                normalise: norm,
                left_exclude_values: BTreeMap::from([("size".to_string(), vec!["L".to_string()])]),
                ..KeyCleaning::default()
            }),
            using_layout: false,
        };
        let sql = materialised_join_sql("sizes_joined_colours", &cross_hdr, &[]);
        assert!(sql.contains("FROM \"sizes\" AS t"), "{sql}");
        assert!(sql.contains("CROSS JOIN \"colours\" AS o;"), "{sql}");
        assert!(!sql.contains("sizes_clean_keys\" AS"), "{sql}");
        assert!(!sql.contains("colours_clean_keys\" AS"), "{sql}");

        conn.execute_batch(&sql).expect("cross join executes");
        let mut stmt = conn
            .prepare("SELECT column_name FROM (DESCRIBE sizes_joined_colours)")
            .expect("describe cross output");
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .expect("query cross cols")
            .map(|r| r.expect("col name"))
            .collect();
        assert_eq!(cols, vec!["size", "col_colour"]);
        assert!(!cols.iter().any(|c| c.starts_with("__join_key_")));

        let count: i64 = conn
            .query_row("SELECT count(*) FROM sizes_joined_colours", [], |r| {
                r.get(0)
            })
            .expect("count cross rows");
        assert_eq!(
            count, 6,
            "3 left rows * 2 right rows without stale exclusions"
        );
    }

    #[test]
    fn materialised_join_sql_custom_condition_with_clean_step_aliases_and_strips_helpers_in_duckdb()
    {
        let conn = duckdb::Connection::open_in_memory().expect("open in-memory duckdb");
        conn.execute_batch(
            "CREATE TABLE events (id VARCHAR, ts INTEGER);
             INSERT INTO events VALUES (' a ', 5), ('b', 15);
             CREATE TABLE windows (label VARCHAR, start_ts INTEGER, end_ts INTEGER);
             INSERT INTO windows VALUES ('early', 0, 10), ('late', 10, 20);",
        )
        .expect("seed range join tables");

        let norm = KeyNormalise {
            trim_spaces: true,
            ..KeyNormalise::default()
        };
        let clean_hdr = BrightfieldCleanKeysHeader {
            source_table: "events".to_string(),
            side: CleanSide::Left,
            key_columns: vec!["id".to_string()],
            normalise: norm,
            mappings: Vec::new(),
            exclude_values: BTreeMap::new(),
            exclude_nulls: false,
        };
        conn.execute_batch(&clean_step_sql("events_clean_keys", &clean_hdr))
            .expect("events clean step executes");

        let join_hdr = BrightfieldJoinHeader {
            left_table: "events".to_string(),
            right_table: "windows".to_string(),
            kind: "left".to_string(),
            left_columns: vec!["id".to_string()],
            right_columns: Vec::new(),
            condition: Some(
                "events.ts >= windows.start_ts AND events.ts < windows.end_ts".to_string(),
            ),
            prefix: Some("win_".to_string()),
            left_clean_step: Some("events_clean_keys".to_string()),
            right_clean_step: None,
            key_cleaning: Some(KeyCleaning {
                normalise: norm,
                ..KeyCleaning::default()
            }),
            using_layout: false,
        };
        let sql = materialised_join_sql("events_joined_windows", &join_hdr, &[]);
        assert!(
            sql.contains("FROM \"events_clean_keys\" AS \"events\""),
            "{sql}"
        );
        assert!(sql.contains("EXCLUDE (\"__join_key_id\")"), "{sql}");

        conn.execute_batch(&sql)
            .expect("custom condition over clean step executes");
        let mut stmt = conn
            .prepare("SELECT column_name FROM (DESCRIBE events_joined_windows)")
            .expect("describe output");
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .expect("query cols")
            .map(|r| r.expect("col name"))
            .collect();
        assert_eq!(
            cols,
            vec!["id", "ts", "win_label", "win_start_ts", "win_end_ts"]
        );
        assert!(!cols.iter().any(|c| c.starts_with("__join_key_")));

        let matched: i64 = conn
            .query_row(
                "SELECT count(*) FROM events_joined_windows WHERE win_label IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .expect("count matched");
        assert_eq!(matched, 2);
    }
}
