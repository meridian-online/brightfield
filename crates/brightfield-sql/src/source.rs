//! Per-`DataSourceKind` dispatch functions for DDL emission.

use std::path::Path;

use brightfield_spec::ast::SpecValue;
use indexmap::IndexMap;

use crate::emit::{self, SourceDdl, SourceKindTag};
use crate::error::EmitError;
use crate::lower::quoted_name;

/// Emit DDL for a `DataSourceKind::File` source, dispatching by extension.
pub(crate) fn emit_file(
    name: &str,
    file_value: &str,
    extras: &IndexMap<String, SpecValue>,
    base_dir: Option<&Path>,
) -> Result<SourceDdl, EmitError> {
    // Check if extras has type: spatial — that takes precedence
    if let Some(SpecValue::String(type_name)) = extras.get("type") {
        if type_name == "spatial" {
            return emit_spatial(name, file_value, extras, base_dir);
        }
    }

    let ext = emit::file_extension(file_value).unwrap_or_default();
    let resolved = emit::resolve_path(file_value, base_dir);

    // A DuckLake catalog — the `ducklake:` URI form (per the DuckDB docs)
    // or a bare `.ducklake` metadata file — attaches read-only. Checked
    // before extension dispatch: a `ducklake:…` URI's "extension" is
    // whatever follows the last dot of its inner location.
    if file_value.starts_with("ducklake:") || ext == "ducklake" {
        return Ok(emit_ducklake_attach(name, &resolved));
    }

    match ext.as_str() {
        "parquet" => emit_parquet(name, &resolved, extras),
        "csv" | "tsv" => emit_csv(name, &resolved, extras),
        "json" | "ndjson" => emit_json(name, &resolved, extras),
        "geojson" => Err(EmitError::UnknownFormat {
            path: file_value.to_string(),
            extension: ext,
        }),
        "duckdb" | "db" => Ok(emit_duckdb_attach(name, &resolved)),
        _ => Err(EmitError::UnknownFormat {
            path: file_value.to_string(),
            extension: ext,
        }),
    }
}

/// Emit DDL for a `DataSourceKind::Typed` source that also has a file: key.
pub(crate) fn emit_file_typed(
    name: &str,
    file_value: &str,
    type_name: &str,
    extras: &IndexMap<String, SpecValue>,
    base_dir: Option<&Path>,
) -> Result<SourceDdl, EmitError> {
    if type_name == "spatial" {
        return emit_spatial(name, file_value, extras, base_dir);
    }

    // For non-spatial typed sources, fall through to extension dispatch
    emit_file(name, file_value, extras, base_dir)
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

fn emit_csv(
    name: &str,
    resolved_path: &str,
    extras: &IndexMap<String, SpecValue>,
) -> Result<SourceDdl, EmitError> {
    let mut kwargs = vec!["auto_detect=true".to_string()];
    kwargs.extend(emit::format_kwargs(extras, emit::CSV_ALLOW_LIST));
    let read = format!(
        "read_csv('{}', {})",
        emit::sql_path_literal(resolved_path),
        kwargs.join(", ")
    );
    file_view(name, resolved_path, &read, SourceKindTag::Csv, extras)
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
    file_value: &str,
    extras: &IndexMap<String, SpecValue>,
    base_dir: Option<&Path>,
) -> Result<SourceDdl, EmitError> {
    let resolved = emit::resolve_path(file_value, base_dir);

    let layer_kwarg = if let Some(SpecValue::String(layer)) = extras.get("layer") {
        format!(", layer='{}'", emit::sql_path_literal(layer))
    } else {
        String::new()
    };
    let read = format!(
        "ST_Read('{}'{layer_kwarg})",
        emit::sql_path_literal(&resolved)
    );
    file_view(name, &resolved, &read, SourceKindTag::Spatial, extras)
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

/// Emit DDL for inline row data via a VALUES clause.
pub(crate) fn emit_inline_rows(
    name: &str,
    rows: &[SpecValue],
    _extras: &IndexMap<String, SpecValue>,
) -> Result<SourceDdl, EmitError> {
    if rows.len() > 1000 {
        return Err(EmitError::InlineRowLimit { count: rows.len() });
    }

    if rows.is_empty() {
        return Err(EmitError::InvariantViolation {
            detail: format!("data source '{name}' has zero inline rows"),
        });
    }

    // Determine column names from the first row
    let (col_names, value_rows) = match &rows[0] {
        SpecValue::Object(first_row) => {
            // Object-per-row: column names from first row's keys (insertion order)
            let names: Vec<String> = first_row.keys().cloned().collect();
            let mut value_rows = Vec::with_capacity(rows.len());

            for row in rows {
                if let SpecValue::Object(obj) = row {
                    let vals: Vec<String> = names
                        .iter()
                        .map(|k| {
                            obj.get(k)
                                .map(emit::spec_value_to_sql_literal)
                                .unwrap_or_else(|| "NULL".to_string())
                        })
                        .collect();
                    value_rows.push(format!("({})", vals.join(", ")));
                } else {
                    return Err(EmitError::InvariantViolation {
                        detail: format!(
                            "data source '{name}': mixed row shapes (expected object, got other)"
                        ),
                    });
                }
            }

            (names, value_rows)
        }
        SpecValue::Array(first_arr) => {
            // Array-per-row: synthesise column names c0, c1, …
            let names: Vec<String> = (0..first_arr.len()).map(|i| format!("c{i}")).collect();
            let mut value_rows = Vec::with_capacity(rows.len());

            for row in rows {
                if let SpecValue::Array(arr) = row {
                    let vals: Vec<String> =
                        arr.iter().map(emit::spec_value_to_sql_literal).collect();
                    value_rows.push(format!("({})", vals.join(", ")));
                } else {
                    return Err(EmitError::InvariantViolation {
                        detail: format!(
                            "data source '{name}': mixed row shapes (expected array, got other)"
                        ),
                    });
                }
            }

            (names, value_rows)
        }
        _ => {
            return Err(EmitError::InvariantViolation {
                detail: format!(
                    "data source '{name}': inline rows must be objects or arrays, got scalar"
                ),
            });
        }
    };

    let quoted_cols: Vec<String> = col_names.iter().map(|c| quoted_name(c)).collect();
    let values_clause = value_rows.join(", ");

    Ok(SourceDdl {
        view_name: name.to_string(),
        sql: format!(
            "CREATE OR REPLACE VIEW {} AS SELECT * FROM (VALUES {}) AS t({})",
            quoted_name(name),
            values_clause,
            quoted_cols.join(", ")
        ),
        source_kind: SourceKindTag::InlineRows,
        remote_location: None,
    })
}
