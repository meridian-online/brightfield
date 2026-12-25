//! What a `data:` entry is read as, and which of its loading options that
//! reading uses.
//!
//! The SQL layer picks a source's reader and the reader's arguments from here,
//! and the analysis reports every other option the file sets, so an option is
//! either in the statement or in the diagnostics.

use std::path::Path;

use crate::ast::{DataSource, DataSourceKind, Spec, SpecValue};
use crate::parse::ParseWarning;

/// The CSV reader options passed on under the name DuckDB gives them. The
/// published format's own `delimiter` is passed as `delim`
/// ([`csv_delimiter_key`]).
pub const CSV_READER_OPTIONS: &[&str] = &[
    "columns",
    "header",
    "nullstr",
    "sample_size",
    "skip",
    "types",
];

/// What a `data:` entry is read as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFormat {
    /// A SQL query, written alone or under `query:`.
    Query,
    /// Rows written in the file, alone or under `data:`.
    Rows,
    /// A Parquet file.
    Parquet,
    /// A delimited text file.
    Csv,
    /// A JSON or newline-delimited JSON file.
    Json,
    /// A map file, read by DuckDB's spatial extension.
    Spatial,
    /// A DuckDB database file, attached.
    DuckDb,
    /// A DuckLake catalog, attached.
    DuckLake,
    /// Nothing Brightfield can load. Loading it is an error that says so.
    Unknown,
}

/// What `source` is read as. A `type:` naming a file format decides over the
/// file's suffix, as in the published format.
#[must_use]
pub fn source_format(source: &DataSource) -> SourceFormat {
    let type_name = match source.extras.get("type") {
        Some(SpecValue::String(name)) => Some(name.as_str()),
        _ => None,
    };
    let file = match &source.kind {
        DataSourceKind::Shorthand(_) | DataSourceKind::Query(_) => return SourceFormat::Query,
        DataSourceKind::InlineRows(_) => return SourceFormat::Rows,
        DataSourceKind::File(file) => file,
        DataSourceKind::Typed(_) => match source.extras.get("file") {
            Some(SpecValue::String(file)) => file,
            _ => return SourceFormat::Unknown,
        },
        DataSourceKind::Opaque => return SourceFormat::Unknown,
    };
    match type_name {
        Some("spatial") => return SourceFormat::Spatial,
        Some("parquet") => return SourceFormat::Parquet,
        Some("csv") => return SourceFormat::Csv,
        Some("json") => return SourceFormat::Json,
        _ => {}
    }
    let suffix = Path::new(file)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    // Before the suffix: what follows the last dot of a `ducklake:` address
    // belongs to the catalog's own location.
    if file.starts_with("ducklake:") {
        return SourceFormat::DuckLake;
    }
    match suffix.as_str() {
        "ducklake" => SourceFormat::DuckLake,
        "parquet" => SourceFormat::Parquet,
        "csv" | "tsv" => SourceFormat::Csv,
        "json" | "ndjson" => SourceFormat::Json,
        "duckdb" | "db" => SourceFormat::DuckDb,
        _ => SourceFormat::Unknown,
    }
}

/// The key a CSV source's delimiter is under: the published `delimiter`, or
/// DuckDB's `delim` when only that is given.
#[must_use]
pub fn csv_delimiter_key(source: &DataSource) -> Option<&'static str> {
    ["delimiter", "delim"]
        .into_iter()
        .find(|key| source.extras.contains_key(*key))
}

/// Whether `format` uses the option `key` that `source` sets.
fn is_used(source: &DataSource, format: SourceFormat, key: &str, value: &SpecValue) -> bool {
    match key {
        // Read by [`source_format`], where it names something that decides.
        "type" => match value {
            SpecValue::String(name) => match format {
                SourceFormat::Query => name == "table",
                SourceFormat::Rows => name == "json",
                _ => ["parquet", "csv", "json", "spatial"].contains(&name.as_str()),
            },
            _ => false,
        },
        "file" => matches!(source.kind, DataSourceKind::Typed(_)),
        // Each document has a DuckDB session of its own, in which every source
        // is a view that replaces any earlier one and goes when the document
        // closes. A file asking for that has what it asked for.
        "view" | "temp" | "replace" => *value == SpecValue::Bool(true),
        "select" => matches!(
            format,
            SourceFormat::Rows
                | SourceFormat::Parquet
                | SourceFormat::Csv
                | SourceFormat::Json
                | SourceFormat::Spatial
        ),
        // Mosaic reads no `where` on a query or on rows written in the file.
        "where" => matches!(
            format,
            SourceFormat::Parquet | SourceFormat::Csv | SourceFormat::Json | SourceFormat::Spatial
        ),
        // A layer is named in text; `layer: 2020` without quotes is a number.
        "layer" => format == SourceFormat::Spatial && matches!(value, SpecValue::String(_)),
        "delimiter" | "delim" => {
            format == SourceFormat::Csv && csv_delimiter_key(source) == Some(key)
        }
        _ => format == SourceFormat::Csv && CSV_READER_OPTIONS.contains(&key),
    }
}

/// One warning for each loading option under `data:` that Brightfield does not
/// use, in document order. A source that cannot be loaded at all is left to
/// the error that says so.
#[must_use]
pub fn unused_source_options(spec: &Spec) -> Vec<ParseWarning> {
    let mut out = Vec::new();
    for (name, source) in &spec.data {
        let format = source_format(source);
        if format == SourceFormat::Unknown {
            continue;
        }
        for (key, value) in &source.extras {
            if !is_used(source, format, key, value) {
                out.push(ParseWarning::UnusedDataOption {
                    source: name.clone(),
                    key: key.clone(),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{parse_spec, serialise_spec, Format};

    fn spec(entry: &str) -> Spec {
        parse_spec(&format!("data:\n  d: {entry}\nplot: []\n"), Format::Yaml)
            .expect("the spec parses")
            .spec
    }

    /// The options of the one source `entry` that the analysis reports.
    fn reported(entry: &str) -> Vec<String> {
        crate::analysis::analyse_spec(&spec(entry))
            .expect("the spec analyses")
            .warnings
            .into_iter()
            .map(|w| match w {
                ParseWarning::UnusedDataOption { source, key } => {
                    assert_eq!(source, "d");
                    key
                }
                other => panic!("{entry}: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_type_decides_over_the_files_suffix() {
        for (entry, format) in [
            ("{ file: d.txt, type: csv }", SourceFormat::Csv),
            ("{ type: csv, file: d.json }", SourceFormat::Csv),
            ("{ file: d.data, type: parquet }", SourceFormat::Parquet),
            ("{ file: d.csv, type: json }", SourceFormat::Json),
            ("{ file: d.json, type: spatial }", SourceFormat::Spatial),
            ("{ file: d.tsv }", SourceFormat::Csv),
            ("{ file: 'ducklake:a.csv' }", SourceFormat::DuckLake),
            ("{ file: d.txt }", SourceFormat::Unknown),
            ("{ type: table, query: SELECT 1 }", SourceFormat::Query),
            ("{ type: json, data: [{ a: 1 }] }", SourceFormat::Rows),
            ("{ data: [{ a: 1 }] }", SourceFormat::Rows),
        ] {
            assert_eq!(source_format(&spec(entry).data["d"]), format, "{entry}");
        }
    }

    #[test]
    fn an_option_that_is_used_is_not_reported() {
        for entry in [
            "{ file: d.parquet, type: parquet, select: [a], where: a > 1 }",
            "{ file: d.csv, delimiter: ';', sample_size: -1, header: true, skip: 1 }",
            "{ file: d.csv, delim: ';' }",
            "{ file: d.json, type: spatial, layer: l, select: [a], where: a > 1 }",
            "{ type: table, query: SELECT 1 }",
            "{ type: json, data: [{ a: 1, b: 2 }], select: [a] }",
            "{ file: d.parquet, view: true, temp: true, replace: true }",
        ] {
            assert_eq!(reported(entry), Vec::<String>::new(), "{entry}");
        }
    }

    #[test]
    fn an_option_that_is_not_used_is_reported() {
        for (entry, keys) in [
            (
                "{ type: table, query: SELECT 1, select: [a], where: a > 1 }",
                vec!["select", "where"],
            ),
            ("{ data: [{ a: 1 }], where: a > 1 }", vec!["where"]),
            ("{ file: d.duckdb, select: [a] }", vec!["select"]),
            (
                "{ file: d.parquet, view: false, temp: false, replace: false }",
                vec!["view", "temp", "replace"],
            ),
            (
                "{ file: d.parquet, delimiter: ';', sample_size: 5 }",
                vec!["delimiter", "sample_size"],
            ),
            ("{ file: d.json, layer: l }", vec!["layer"]),
            (
                "{ file: d.gpkg, type: spatial, layer: 2020 }",
                vec!["layer"],
            ),
            ("{ file: d.csv, encoding: utf8 }", vec!["encoding"]),
            ("{ file: d.csv, delim: ',', delimiter: ';' }", vec!["delim"]),
            ("{ file: d.csv, type: arrow }", vec!["type"]),
            ("{ file: d.csv, type: 5 }", vec!["type"]),
        ] {
            assert_eq!(reported(entry), keys, "{entry}");
        }
    }

    /// A colour name that is also a column of the rows is noticed in both
    /// forms.
    #[test]
    fn a_column_of_rows_under_data_is_known_to_the_parser() {
        for (rows, known) in [
            ("[{ red: 1 }]", true),
            ("{ type: json, data: [{ red: 1 }] }", true),
            // What a `select` leaves is for DuckDB to say.
            ("{ data: [{ red: 1, a: 2 }], select: [a] }", false),
        ] {
            let text = format!(
                "data:\n  d: {rows}\nplot:\n  - {{ mark: rectY, data: {{ from: d }}, \
                 x: {{ bin: red }}, y: {{ count: }}, fill: red }}\n"
            );
            let warnings = parse_spec(&text, Format::Yaml).expect("parses").warnings;
            assert_eq!(
                warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::ColourNameShadowsColumn { .. })),
                known,
                "{rows}: {warnings:?}"
            );
        }
    }

    /// Rows under `data:` keep their options through a save.
    #[test]
    fn rows_under_data_survive_a_save() {
        for entry in [
            "{ type: json, data: [{ a: 1, b: 2 }], select: [a] }",
            "{ select: [a], data: [{ a: 1, b: 2 }], type: json }",
            "{ data: [{ a: 1, b: 2 }] }",
        ] {
            let read = spec(entry);
            let saved = serialise_spec(&read).expect("saves");
            let again = parse_spec(&saved, Format::Yaml).expect("parses again").spec;
            assert_eq!(read.data, again.data, "{entry}\n{saved}");
            assert_eq!(source_format(&again.data["d"]), SourceFormat::Rows);
        }
    }
}
