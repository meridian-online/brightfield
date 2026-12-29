//! Per-`DataSourceKind` dispatch functions for DDL emission.

use std::path::Path;

use brightfield_spec::ast::{DataSource, SpecValue};
use brightfield_spec::source_options::{
    csv_delimiter_key, source_format, SourceFormat, CSV_READER_OPTIONS,
};
use indexmap::IndexMap;

use crate::emit::{self, SourceDdl, SourceKindTag};
use crate::error::EmitError;
use crate::lower::quoted_name;

/// Emit DDL for a source that names a file, with the reader
/// [`source_format`] picks for it.
pub(crate) fn emit_file(
    name: &str,
    file_value: &str,
    source: &DataSource,
    base_dir: Option<&Path>,
) -> Result<SourceDdl, EmitError> {
    let extras = &source.extras;
    let resolved = emit::resolve_path(file_value, base_dir);
    match source_format(source) {
        SourceFormat::Parquet => emit_parquet(name, &resolved, extras),
        SourceFormat::Csv => emit_csv(name, &resolved, source),
        SourceFormat::Json => emit_json(name, &resolved, extras),
        SourceFormat::Spatial => emit_spatial(name, &resolved, extras),
        // A database file or a DuckLake catalog attaches read-only.
        SourceFormat::DuckDb => Ok(emit_duckdb_attach(name, &resolved)),
        SourceFormat::DuckLake => Ok(emit_ducklake_attach(name, &resolved)),
        SourceFormat::Query | SourceFormat::Rows | SourceFormat::Unknown => {
            Err(EmitError::UnknownFormat {
                path: file_value.to_string(),
                extension: emit::file_extension(file_value).unwrap_or_default(),
            })
        }
    }
}

/// The view over one file reader call, with the source's `select:` and `where:`
/// applied: the statement every file type that reads as one table emits.
///
/// Both options are SQL the author wrote and are passed as written, as the
/// published format defines them.
fn file_view(
    name: &str,
    resolved_path: &str,
    read: &str,
    source_kind: SourceKindTag,
    extras: &IndexMap<String, SpecValue>,
) -> Result<SourceDdl, EmitError> {
    let select = select_list(name, extras)?;
    let filter = where_text(name, extras)?
        .map(|condition| format!(" WHERE {condition}"))
        .unwrap_or_default();
    Ok(SourceDdl {
        view_name: name.to_string(),
        sql: format!(
            "CREATE OR REPLACE VIEW {} AS SELECT {select} FROM {read}{filter}",
            quoted_name(name)
        ),
        source_kind,
        remote_location: emit::remote_location(resolved_path),
    })
}

/// The select list a source's `select:` gives, `*` when it has none. Each item
/// is a column name or a SQL expression.
fn select_list(name: &str, extras: &IndexMap<String, SpecValue>) -> Result<String, EmitError> {
    let items = match extras.get("select") {
        None => return Ok("*".to_string()),
        Some(SpecValue::Array(items)) if !items.is_empty() => {
            items.iter().map(sql_text).collect::<Option<Vec<_>>>()
        }
        Some(_) => None,
    };
    items
        .map(|items| items.join(", "))
        .ok_or_else(|| EmitError::InvalidSourceOption {
            source_name: name.to_string(),
            key: "select",
            expected: "a list of columns or SQL expressions",
        })
}

/// The condition a source's `where:` gives: one condition, or a list of them
/// that a row must all meet. An empty or null one is no filter.
fn where_text(
    name: &str,
    extras: &IndexMap<String, SpecValue>,
) -> Result<Option<String>, EmitError> {
    let conditions = match extras.get("where") {
        None | Some(SpecValue::Null) => return Ok(None),
        Some(SpecValue::Array(items)) => items.iter().map(sql_text).collect::<Option<Vec<_>>>(),
        Some(value) => sql_text(value).map(|text| vec![text]),
    };
    let mut conditions = conditions.ok_or_else(|| EmitError::InvalidSourceOption {
        source_name: name.to_string(),
        key: "where",
        expected: "a SQL condition or a list of them",
    })?;
    conditions.retain(|text| !text.trim().is_empty());
    Ok(match conditions.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        many => Some(
            many.iter()
                .map(|text| format!("({text})"))
                .collect::<Vec<_>>()
                .join(" AND "),
        ),
    })
}

/// The SQL a spec wrote as text, exactly as written, a `$name` in it included.
fn sql_text(value: &SpecValue) -> Option<String> {
    match value {
        SpecValue::String(text) => Some(text.clone()),
        SpecValue::Param(_) | SpecValue::Expression(_) => {
            Some(emit::spec_value_to_sql_literal(value))
        }
        _ => None,
    }
}

fn emit_parquet(
    name: &str,
    resolved_path: &str,
    extras: &IndexMap<String, SpecValue>,
) -> Result<SourceDdl, EmitError> {
    let read = format!("read_parquet('{}')", emit::sql_path_literal(resolved_path));
    file_view(name, resolved_path, &read, SourceKindTag::Parquet, extras)
}

fn emit_csv(name: &str, resolved_path: &str, source: &DataSource) -> Result<SourceDdl, EmitError> {
    let mut options: Vec<(&str, &SpecValue)> = CSV_READER_OPTIONS
        .iter()
        .filter_map(|key| source.extras.get(*key).map(|value| (*key, value)))
        .collect();
    if let Some(value) = csv_delimiter_key(source).and_then(|key| source.extras.get(key)) {
        options.push(("delim", value));
    }
    options.sort_by_key(|(key, _)| *key);
    let mut kwargs = vec!["auto_detect=true".to_string()];
    kwargs.extend(
        options
            .into_iter()
            .map(|(key, value)| format!("{key}={}", emit::spec_value_to_sql_literal(value))),
    );
    let read = format!(
        "read_csv('{}', {})",
        emit::sql_path_literal(resolved_path),
        kwargs.join(", ")
    );
    file_view(
        name,
        resolved_path,
        &read,
        SourceKindTag::Csv,
        &source.extras,
    )
}

fn emit_json(
    name: &str,
    resolved_path: &str,
    extras: &IndexMap<String, SpecValue>,
) -> Result<SourceDdl, EmitError> {
    let read = format!(
        "read_json_auto('{}', format='auto')",
        emit::sql_path_literal(resolved_path)
    );
    file_view(name, resolved_path, &read, SourceKindTag::Json, extras)
}

fn emit_spatial(
    name: &str,
    resolved_path: &str,
    extras: &IndexMap<String, SpecValue>,
) -> Result<SourceDdl, EmitError> {
    let layer_kwarg = if let Some(SpecValue::String(layer)) = extras.get("layer") {
        format!(", layer='{}'", emit::sql_path_literal(layer))
    } else {
        String::new()
    };
    let read = format!(
        "ST_Read('{}'{layer_kwarg})",
        emit::sql_path_literal(resolved_path)
    );
    file_view(name, resolved_path, &read, SourceKindTag::Spatial, extras)
}

fn emit_duckdb_attach(name: &str, resolved_path: &str) -> SourceDdl {
    SourceDdl {
        view_name: name.to_string(),
        sql: format!(
            "ATTACH '{}' AS {} (READ_ONLY)",
            emit::sql_path_literal(resolved_path),
            quoted_name(name)
        ),
        source_kind: SourceKindTag::DuckDb,
        remote_location: emit::remote_location(resolved_path),
    }
}

/// `ATTACH 'ducklake:…' AS "name" (READ_ONLY)` — a DuckLake catalog. The
/// `ducklake:` prefix is added when the source was a bare `.ducklake`
/// metadata file. Read-only is not optional here: brightfield is a
/// consumer of published catalogs, never a writer.
fn emit_ducklake_attach(name: &str, resolved_path: &str) -> SourceDdl {
    let uri = if resolved_path.starts_with("ducklake:") {
        resolved_path.to_string()
    } else {
        format!("ducklake:{resolved_path}")
    };
    SourceDdl {
        view_name: name.to_string(),
        sql: format!(
            "ATTACH '{}' AS {} (READ_ONLY)",
            emit::sql_path_literal(&uri),
            quoted_name(name)
        ),
        source_kind: SourceKindTag::DuckLake,
        remote_location: emit::remote_location(&uri),
    }
}

/// Convert inline row data (`[{ ... }]` or `[[...]]`) into column names and
/// per-row SQL literal lists for a DuckDB `VALUES` clause.
///
/// Enforces the 1,000-row inline limit and requires non-empty, non-scalar,
/// shape-consistent rows with at least one column.
pub(crate) fn inline_rows_table(
    owner: &str,
    rows: &[SpecValue],
) -> Result<(Vec<String>, Vec<Vec<String>>), EmitError> {
    if rows.len() > 1000 {
        return Err(EmitError::InlineRowLimit { count: rows.len() });
    }

    if rows.is_empty() {
        return Err(EmitError::InvariantViolation {
            detail: format!("{owner} has zero inline rows"),
        });
    }

    match &rows[0] {
        SpecValue::Object(_) => {
            // Object-per-row: union of column names in first-seen insertion order.
            let mut names: Vec<String> = Vec::new();
            for row in rows {
                let SpecValue::Object(obj) = row else {
                    return Err(EmitError::InvariantViolation {
                        detail: format!("{owner}: mixed row shapes (expected object, got other)"),
                    });
                };
                for k in obj.keys() {
                    if !names.iter().any(|existing| existing == k) {
                        names.push(k.clone());
                    }
                }
            }
            if names.is_empty() {
                return Err(EmitError::InvariantViolation {
                    detail: format!("{owner}: inline row objects have no columns"),
                });
            }
            let mut value_rows = Vec::with_capacity(rows.len());
            for row in rows {
                let SpecValue::Object(obj) = row else {
                    unreachable!("checked above");
                };
                let vals: Vec<String> = names
                    .iter()
                    .map(|k| {
                        obj.get(k)
                            .map(emit::spec_value_to_sql_literal)
                            .unwrap_or_else(|| "NULL".to_string())
                    })
                    .collect();
                value_rows.push(vals);
            }
            Ok((names, value_rows))
        }
        SpecValue::Array(first_arr) => {
            if first_arr.is_empty() {
                return Err(EmitError::InvariantViolation {
                    detail: format!("{owner}: inline row arrays have no columns"),
                });
            }
            let width = first_arr.len();
            let names: Vec<String> = (0..width).map(|i| format!("c{i}")).collect();
            let mut value_rows = Vec::with_capacity(rows.len());
            for row in rows {
                let SpecValue::Array(arr) = row else {
                    return Err(EmitError::InvariantViolation {
                        detail: format!("{owner}: mixed row shapes (expected array, got other)"),
                    });
                };
                if arr.len() != width {
                    return Err(EmitError::InvariantViolation {
                        detail: format!(
                            "{owner}: inline row array width mismatch (expected {width}, got {})",
                            arr.len()
                        ),
                    });
                }
                let vals: Vec<String> = arr.iter().map(emit::spec_value_to_sql_literal).collect();
                value_rows.push(vals);
            }
            Ok((names, value_rows))
        }
        _ => Err(EmitError::InvariantViolation {
            detail: format!("{owner}: inline rows must be objects or arrays, got scalar"),
        }),
    }
}

/// Emit DDL for inline row data via a VALUES clause, with the source's
/// `select:` applied. Mosaic reads no `where:` here, and nor does this: the
/// analysis reports one.
pub(crate) fn emit_inline_rows(
    name: &str,
    rows: &[SpecValue],
    extras: &IndexMap<String, SpecValue>,
) -> Result<SourceDdl, EmitError> {
    let select = select_list(name, extras)?;
    let (col_names, rows_literals) = inline_rows_table(&format!("data source '{name}'"), rows)?;
    let quoted_cols: Vec<String> = col_names.iter().map(|c| quoted_name(c)).collect();
    let value_rows: Vec<String> = rows_literals
        .iter()
        .map(|vals| format!("({})", vals.join(", ")))
        .collect();
    let values_clause = value_rows.join(", ");

    Ok(SourceDdl {
        view_name: name.to_string(),
        sql: format!(
            "CREATE OR REPLACE VIEW {} AS SELECT {select} FROM (VALUES {}) AS t({})",
            quoted_name(name),
            values_clause,
            quoted_cols.join(", ")
        ),
        source_kind: SourceKindTag::InlineRows,
        remote_location: None,
    })
}
