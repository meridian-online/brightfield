//! Read-only summary of a trained linear model table (`train-linear-model`,
//! `sklearn_linear`, or loaded via `model_store`) for the Inspector's Step
//! section.
//!
//! Trained linear model tables in arc carry nine columns (`algorithm`,
//! `target`, `target_type`, `class`, `feature`, `parameter`, `value`,
//! `library`, `library_version`). When the inspected table holds those columns,
//! this module reads the model's header facts and parameters (bounded to
//! [`MAX_DISPLAY_PARAMETERS`]) either directly from an active preview
//! [`crate::data_grid::GridPage`] or read-only from the Protocol's DuckDB
//! database behind a one-entry metadata-stamped cache.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use duckdb::{AccessMode, Config, Connection};

use crate::data_grid::{CellInk, GridPage};
use crate::operator_ui::model_store::is_model_table_columns;

/// Maximum number of parameter rows kept in memory and drawn in the Inspector
/// so a wide multi-class model stays fast and bounded.
pub const MAX_DISPLAY_PARAMETERS: usize = 200;

/// One row of a trained linear model's parameter table.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelParameter {
    /// Target class for classifiers, or `None` for regression.
    pub class: Option<String>,
    /// Feature column name, or `None` for class/model-level terms (`intercept`, `log_prior`).
    pub feature: Option<String>,
    /// Parameter name (`intercept`, `coefficient`, `log_prior`, `mean`, `variance`, …).
    pub parameter: String,
    /// Fitted numeric value.
    pub value: f64,
}

/// Summary of what a trained linear model table holds.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelSummary {
    /// Raw algorithm identifier (`linear_regression`, `logistic_regression`,
    /// `naive_bayes`, `softmax_regression`, `linear_svm`, …).
    pub algorithm: String,
    /// Predicted target column name.
    pub target: String,
    /// DuckDB storage type of the target column.
    pub target_type: String,
    /// Training library name (`stats_duck`, `duckdb`, `scikit-learn`, …).
    pub library: String,
    /// Exact library version recorded on the model table.
    pub library_version: String,
    /// Distinct non-null class labels, in display order.
    pub classes: Vec<String>,
    /// Distinct non-null feature names, in order of appearance.
    pub features: Vec<String>,
    /// Up to [`MAX_DISPLAY_PARAMETERS`] fitted parameter rows.
    pub parameters: Vec<ModelParameter>,
    /// Total parameter rows in the model table (may exceed `parameters.len()`).
    pub total_parameters: usize,
}

impl ModelSummary {
    /// Human-readable name for [`Self::algorithm`].
    #[must_use]
    pub fn algorithm_label(&self) -> &str {
        match self.algorithm.as_str() {
            "linear_regression" => "Linear regression",
            "logistic_regression" => "Logistic regression",
            "naive_bayes" => "Naive Bayes",
            "softmax_regression" => "Softmax regression",
            "linear_svm" => "Linear SVM",
            other => other,
        }
    }

    /// Format a parameter's numeric value for compact read-only display.
    #[must_use]
    pub fn format_value(value: f64) -> String {
        if !value.is_finite() {
            return value.to_string();
        }
        let abs = value.abs();
        if abs == 0.0 {
            "0".to_string()
        } else if !(1e-3..1e6).contains(&abs) {
            format!("{value:.3e}")
        } else {
            let formatted = format!("{value:.4}");
            let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
            if trimmed == "-0" {
                "0".to_string()
            } else {
                trimmed.to_string()
            }
        }
    }

    /// Parse a [`ModelSummary`] from an in-memory [`GridPage`] when its columns
    /// match the 9-column trained-model layout and its rows name one algorithm,
    /// target, library, and library version.
    #[must_use]
    pub fn from_grid_page(page: &GridPage) -> Option<Self> {
        let names: Vec<String> = page.columns.iter().map(|c| c.name.clone()).collect();
        if !is_model_table_columns(&names) || page.rows.is_empty() {
            return None;
        }
        let col_idx = |wanted: &str| {
            names
                .iter()
                .position(|name| name.eq_ignore_ascii_case(wanted))
        };
        let i_alg = col_idx("algorithm")?;
        let i_target = col_idx("target")?;
        let i_target_type = col_idx("target_type")?;
        let i_class = col_idx("class")?;
        let i_feature = col_idx("feature")?;
        let i_param = col_idx("parameter")?;
        let i_value = col_idx("value")?;
        let i_lib = col_idx("library")?;
        let i_lib_ver = col_idx("library_version")?;

        let cell_opt = |row: &[crate::data_grid::CellText], idx: usize| -> Option<String> {
            let cell = row.get(idx)?;
            if cell.ink == CellInk::Muted && cell.text == "NULL" {
                None
            } else {
                Some(cell.exact.clone().unwrap_or_else(|| cell.text.clone()))
            }
        };

        let mut rows = Vec::with_capacity(page.rows.len().min(MAX_DISPLAY_PARAMETERS));
        let mut header: Option<(String, String, String, String, String)> = None;
        for row in page.rows.iter().take(MAX_DISPLAY_PARAMETERS) {
            let alg = cell_opt(row, i_alg)?;
            let target = cell_opt(row, i_target)?;
            let target_type = cell_opt(row, i_target_type).unwrap_or_default();
            let lib = cell_opt(row, i_lib)?;
            let lib_ver = cell_opt(row, i_lib_ver)?;
            match &header {
                None => header = Some((alg, target, target_type, lib, lib_ver)),
                Some((a, t, _, l, lv))
                    if a == &alg && t == &target && l == &lib && lv == &lib_ver => {}
                Some(_) => return None,
            }
            let param = cell_opt(row, i_param)?;
            let value_text = cell_opt(row, i_value)?;
            let value: f64 = value_text.trim().parse().ok()?;
            rows.push(ModelParameter {
                class: cell_opt(row, i_class),
                feature: cell_opt(row, i_feature),
                parameter: param,
                value,
            });
        }
        let (algorithm, target, target_type, library, library_version) = header?;
        Some(build_summary(
            algorithm,
            target,
            target_type,
            library,
            library_version,
            rows,
            page.rows.len(),
        ))
    }

    /// Read a [`ModelSummary`] read-only from `table` in the DuckDB database at
    /// `db_path`. Returns `None` if the file cannot be opened, the table does
    /// not exist, its columns do not match the trained-model layout, or its
    /// rows do not describe a single model.
    #[must_use]
    pub fn read_from_duckdb(db_path: &Path, table: &str) -> Option<Self> {
        if !db_path.is_file() || table.trim().is_empty() {
            return None;
        }
        let config = Config::default().access_mode(AccessMode::ReadOnly).ok()?;
        let conn = Connection::open_with_flags(db_path, config).ok()?;
        let quoted = quote_table_ref(table);

        let mut describe = conn
            .prepare(&format!("DESCRIBE SELECT * FROM {quoted}"))
            .ok()?;
        let col_names: Vec<String> = describe
            .query_map([], |row| row.get::<_, String>(0))
            .ok()?
            .filter_map(Result::ok)
            .collect();
        if !is_model_table_columns(&col_names) {
            return None;
        }

        let total: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {quoted}"), [], |r| r.get(0))
            .ok()?;
        if total <= 0 {
            return None;
        }
        let mut stmt = conn
            .prepare(&format!(
                "SELECT CAST(algorithm AS VARCHAR), CAST(target AS VARCHAR), \
                        CAST(target_type AS VARCHAR), CAST(class AS VARCHAR), \
                        CAST(feature AS VARCHAR), CAST(parameter AS VARCHAR), \
                        CAST(value AS DOUBLE), CAST(library AS VARCHAR), \
                        CAST(library_version AS VARCHAR) \
                 FROM {quoted} \
                 LIMIT {MAX_DISPLAY_PARAMETERS}"
            ))
            .ok()?;
        let mut header: Option<(String, String, String, String, String)> = None;
        let mut parameters = Vec::new();
        let iter = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<f64>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                ))
            })
            .ok()?;
        for item in iter {
            let (alg, target, target_type, class, feature, param, value, lib, lib_ver) =
                item.ok()?;
            let alg = alg?;
            let target = target?;
            let target_type = target_type.unwrap_or_default();
            let param = param?;
            let value = value?;
            let lib = lib?;
            let lib_ver = lib_ver?;
            match &header {
                None => header = Some((alg, target, target_type, lib, lib_ver)),
                Some((a, t, _, l, lv))
                    if a == &alg && t == &target && l == &lib && lv == &lib_ver => {}
                Some(_) => return None,
            }
            parameters.push(ModelParameter {
                class,
                feature,
                parameter: param,
                value,
            });
        }
        let (algorithm, target, target_type, library, library_version) = header?;
        let total_parameters = usize::try_from(total).unwrap_or(parameters.len());
        Some(build_summary(
            algorithm,
            target,
            target_type,
            library,
            library_version,
            parameters,
            total_parameters,
        ))
    }
}

fn build_summary(
    algorithm: String,
    target: String,
    target_type: String,
    library: String,
    library_version: String,
    parameters: Vec<ModelParameter>,
    total_parameters: usize,
) -> ModelSummary {
    let mut classes_seen = BTreeSet::new();
    let mut classes = Vec::new();
    let mut features_seen = BTreeSet::new();
    let mut features = Vec::new();
    for p in &parameters {
        if let Some(c) = &p.class {
            if classes_seen.insert(c.clone()) {
                classes.push(c.clone());
            }
        }
        if let Some(f) = &p.feature {
            if features_seen.insert(f.clone()) {
                features.push(f.clone());
            }
        }
    }
    ModelSummary {
        algorithm,
        target,
        target_type,
        library,
        library_version,
        classes,
        features,
        parameters,
        total_parameters,
    }
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn quote_table_ref(table: &str) -> String {
    table
        .split('.')
        .map(quote_ident)
        .collect::<Vec<_>>()
        .join(".")
}

/// Cache key for [`ModelSummaryCache`]: database path, main + WAL file
/// metadata stamps, and table name, avoiding repeated DuckDB reads on steady frames.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CacheKey {
    db_path: PathBuf,
    stamp: Option<(SystemTime, u64)>,
    wal_stamp: Option<(SystemTime, u64)>,
    table: String,
}

fn wal_path_for(db_path: &Path) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(".wal");
    PathBuf::from(os)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DbPathCache {
    protocol_dir: PathBuf,
    manifest_stamp: Option<(SystemTime, u64)>,
    db_path: Option<PathBuf>,
}

/// One-entry cache mapping `(protocol_dir, manifest_stamp) -> db_path` and
/// `(db_path, mtime, len, table) -> Option<ModelSummary>` to avoid repeated
/// YAML parsing or DuckDB reads on steady frames.
#[derive(Clone, Debug, Default)]
pub struct ModelSummaryCache {
    db_cache: Option<DbPathCache>,
    entry: Option<(CacheKey, Option<ModelSummary>)>,
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl ModelSummaryCache {
    /// Drop any cached entry (on document swap, Save, or Run completion).
    pub fn clear(&mut self) {
        self.db_cache = None;
        self.entry = None;
    }

    fn resolve_db_path(&mut self, dir: &Path) -> Option<PathBuf> {
        let manifest_stamp = file_stamp(&dir.join(arc::spec::MANIFEST_FILENAME));
        if let Some(cached) = &self.db_cache {
            if cached.protocol_dir == dir && cached.manifest_stamp == manifest_stamp {
                return cached.db_path.clone();
            }
        }
        let db_path = arc::spec::protocol_db_path(dir).ok();
        self.db_cache = Some(DbPathCache {
            protocol_dir: dir.to_path_buf(),
            manifest_stamp,
            db_path: db_path.clone(),
        });
        db_path
    }

    /// Look up or read [`ModelSummary`] for `table` in the Protocol folder
    /// `dir`, acquiring the in-process Protocol database lock on a cache miss
    /// to avoid repeated YAML parsing or DuckDB I/O on steady frames.
    pub fn get_or_read_in(&mut self, dir: &Path, table: &str) -> Option<ModelSummary> {
        let db_path = self.resolve_db_path(dir)?;
        if !db_path.is_file() {
            return None;
        }
        let stamp = file_stamp(&db_path);
        let wal_stamp = file_stamp(&wal_path_for(&db_path));
        let key = CacheKey {
            db_path: db_path.clone(),
            stamp,
            wal_stamp,
            table: table.to_string(),
        };
        if let Some((cached_key, cached_val)) = &self.entry {
            if cached_key == &key {
                return cached_val.clone();
            }
        }
        let _guard = crate::own_files::try_protocol_database_lock(dir)?;
        let value = ModelSummary::read_from_duckdb(&db_path, table);
        self.entry = Some((key, value.clone()));
        value
    }

    /// Look up or read [`ModelSummary`] directly from `db_path` for `table`.
    #[cfg(test)]
    pub fn get_or_read(&mut self, db_path: &Path, table: &str) -> Option<ModelSummary> {
        let stamp = file_stamp(db_path);
        let wal_stamp = file_stamp(&wal_path_for(db_path));
        let key = CacheKey {
            db_path: db_path.to_path_buf(),
            stamp,
            wal_stamp,
            table: table.to_string(),
        };
        if let Some((cached_key, cached_val)) = &self.entry {
            if cached_key == &key {
                return cached_val.clone();
            }
        }
        let value = ModelSummary::read_from_duckdb(db_path, table);
        self.entry = Some((key, value.clone()));
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_grid::{CellText, GridColumn};

    #[test]
    fn parses_linear_regression_and_classifier_summaries_from_grid_page() {
        let col = |name: &str| GridColumn {
            name: name.to_string(),
            numeric: name == "value",
            unit: None,
            storage: None,
        };
        let null_cell = CellText {
            text: "NULL".to_string(),
            ink: CellInk::Muted,
            exact: None,
            invalid: false,
        };
        let page = GridPage {
            window: 0..2,
            columns: vec![
                col("algorithm"),
                col("target"),
                col("target_type"),
                col("class"),
                col("feature"),
                col("parameter"),
                col("value"),
                col("library"),
                col("library_version"),
            ],
            rows: vec![
                vec![
                    CellText::primary("linear_regression"),
                    CellText::primary("price"),
                    CellText::primary("DOUBLE"),
                    null_cell.clone(),
                    null_cell.clone(),
                    CellText::primary("intercept"),
                    CellText::primary("1.5"),
                    CellText::primary("stats_duck"),
                    CellText::primary("v0.9.1"),
                ],
                vec![
                    CellText::primary("linear_regression"),
                    CellText::primary("price"),
                    CellText::primary("DOUBLE"),
                    null_cell,
                    CellText::primary("rooms"),
                    CellText::primary("coefficient"),
                    CellText::primary("2.25"),
                    CellText::primary("stats_duck"),
                    CellText::primary("v0.9.1"),
                ],
            ],
        };
        let summary = ModelSummary::from_grid_page(&page).expect("parses model page");
        assert_eq!(summary.algorithm_label(), "Linear regression");
        assert_eq!(summary.target, "price");
        assert_eq!(summary.target_type, "DOUBLE");
        assert_eq!(summary.library, "stats_duck");
        assert_eq!(summary.library_version, "v0.9.1");
        assert!(summary.classes.is_empty());
        assert_eq!(summary.features, vec!["rooms"]);
        assert_eq!(summary.parameters.len(), 2);
        assert_eq!(summary.total_parameters, 2);
    }

    #[test]
    fn reads_trained_model_from_duckdb_and_ignores_plain_tables() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("work.duckdb");
        {
            let conn = Connection::open(&db).expect("open db");
            conn.execute_batch(
                "CREATE TABLE plain AS SELECT 1 AS id, 'a' AS label;
                 CREATE TABLE iris_model AS SELECT * FROM (VALUES
                   ('naive_bayes', 'species', 'VARCHAR', 'setosa', NULL, 'log_prior', -0.6931, 'duckdb', 'v2.0.1'),
                   ('naive_bayes', 'species', 'VARCHAR', 'setosa', 'petal_len', 'mean', 1.46, 'duckdb', 'v2.0.1'),
                   ('naive_bayes', 'species', 'VARCHAR', 'versicolor', NULL, 'log_prior', -0.6931, 'duckdb', 'v2.0.1'),
                   ('naive_bayes', 'species', 'VARCHAR', 'versicolor', 'petal_len', 'mean', 4.26, 'duckdb', 'v2.0.1')
                 ) t(algorithm, target, target_type, class, feature, parameter, value, library, library_version);",
            )
            .expect("seed db");
        }
        let mut cache = ModelSummaryCache::default();
        assert!(cache.get_or_read(&db, "plain").is_none());
        let summary = cache.get_or_read(&db, "iris_model").expect("reads model");
        assert_eq!(summary.algorithm_label(), "Naive Bayes");
        assert_eq!(summary.classes, vec!["setosa", "versicolor"]);
        assert_eq!(summary.features, vec!["petal_len"]);
        assert_eq!(summary.parameters.len(), 4);
    }
}
