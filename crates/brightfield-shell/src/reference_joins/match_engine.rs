//! Local, zero-network column-to-reference-dataset matching engine.
//!
//! Samples distinct non-null values from a local table through a strictly
//! confined DuckDB connection (`enable_external_access=false`, extension
//! autoload/autoinstall disabled) so remote-backed views never touch the
//! network. Applies [`NormalisationRule`] tidying locally in Rust, verifies
//! membership against local bundled/cached Parquet files when available or
//! against the compact Bloom filters in [`ReferenceIndex`], and grades
//! suggestions using complete, non-overlapping bands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use regex::Regex;

use super::index::{
    BloomFilter, KeyFilter, PrefixRule, ReferenceDataset, ReferenceIndex, ReferenceKey,
};
use super::normalise::NormalisationRule;

/// Maximum number of distinct non-null values sampled per source column.
pub const SAMPLE_LIMIT: usize = 500;

/// Confidence grade for a suggested external reference join.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchGrade {
    /// High overlap clearing the strict threshold for this matching path.
    Likely,
    /// Moderate overlap (or small distinct sample under Bloom verification).
    Possible,
}

impl MatchGrade {
    /// Human-readable label shown on inspector pills.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Likely => "Likely",
            Self::Possible => "Possible",
        }
    }
}

/// How value overlap was verified locally on the explorer's machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchVerification {
    /// Exact membership against a local bundled or cached Parquet file.
    ExactLocal,
    /// Local membership estimate via full-key Bloom filter in [`ReferenceIndex`].
    IndexBloom,
    /// Local coverage estimate via prefix/sector Bloom filter in [`ReferenceIndex`].
    IndexPrefixSketch(PrefixRule),
}

impl MatchVerification {
    /// Whether this verification is exact (`ExactLocal`) rather than an
    /// approximate Bloom estimate.
    #[must_use]
    pub const fn is_exact(self) -> bool {
        matches!(self, Self::ExactLocal)
    }

    /// Concise phrase explaining how the match share was measured.
    #[must_use]
    pub const fn tooltip(self) -> &'static str {
        match self {
            Self::ExactLocal => "Verified locally against the dataset on this computer.",
            Self::IndexBloom => {
                "Estimated locally using the index key filter (your values stay on this computer)."
            }
            Self::IndexPrefixSketch(PrefixRule::GbSector) => {
                "Estimated locally using Great Britain postcode sectors (excludes NI, Channel Islands and Isle of Man; your values stay on this computer)."
            }
            Self::IndexPrefixSketch(PrefixRule::LeiLouMod97) => {
                "Estimated locally using ISO 17442 checksums and issuer prefixes (your values stay on this computer)."
            }
            Self::IndexPrefixSketch(PrefixRule::NdcLabeler) => {
                "Estimated locally using NDC labeler prefixes (your values stay on this computer)."
            }
        }
    }
}

/// Metadata describing one source column to evaluate against [`ReferenceIndex`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceColumnInput {
    pub column_name: String,
    pub finetype_label: Option<String>,
    pub storage_type: String,
}

/// One suggested reference-dataset join for a specific source table column.
#[derive(Debug, Clone, PartialEq)]
pub struct ReferenceSuggestion {
    pub source_table: String,
    pub source_column: String,
    pub dataset_id: String,
    pub dataset_title: String,
    pub dataset_url: String,
    pub dataset_sha256: String,
    pub target_table_name: String,
    pub target_key_column: String,
    pub normalisation: NormalisationRule,
    pub coarsened: bool,
    pub tidying_note: Option<String>,
    pub sample_distinct: usize,
    pub matched_distinct: usize,
    pub overlap: f64,
    pub grade: MatchGrade,
    pub verification: MatchVerification,
    pub enrichment_columns: Vec<String>,
    pub licence_spdx: String,
    pub licence_title: String,
    pub attribution: String,
    pub download_bytes: u64,
    pub bundled: bool,
    pub cached_locally: bool,
    pub has_geometry: bool,
}

// `overlap` is a finite fraction in `[0.0, 1.0]` computed from integer counts
// (`matched_distinct / sample_distinct` with `sample_distinct > 0`), so `Eq`
// holds on constructed `ReferenceSuggestion` values.
impl Eq for ReferenceSuggestion {}

impl ReferenceSuggestion {
    /// Formatted share-of-values line shown in Model and Column inspectors.
    ///
    /// Reserves unqualified percentages for [`MatchVerification::ExactLocal`]
    /// and prefixes Bloom/prefix filter estimates with `~` plus their filter
    /// kind (`model_inspector_column_inspector_and_open_card_render_all_five_facts_within_220pt_rail`).
    #[must_use]
    pub fn match_share_line(&self) -> String {
        let pct = (self.overlap * 100.0).round();
        let plural = if self.sample_distinct == 1 {
            "value"
        } else {
            "values"
        };
        match self.verification {
            MatchVerification::ExactLocal => {
                format!("{pct:.0}% of {} {plural} match", self.sample_distinct)
            }
            MatchVerification::IndexBloom => {
                format!(
                    "~{pct:.0}% of {} {plural} match (key filter)",
                    self.sample_distinct
                )
            }
            MatchVerification::IndexPrefixSketch(rule) => {
                format!(
                    "~{pct:.0}% of {} {plural} match ({})",
                    self.sample_distinct,
                    rule.description()
                )
            }
        }
    }

    /// Formatted download size / availability badge text.
    #[must_use]
    pub fn size_label(&self) -> String {
        if self.bundled {
            "Bundled (offline)".to_string()
        } else if self.cached_locally {
            "Cached locally".to_string()
        } else {
            crate::protocol::human_bytes(self.download_bytes)
        }
    }

    /// Concise summary of gained columns (up to `max_names`, followed by `+N more`).
    #[must_use]
    pub fn columns_gained_line(&self, max_names: usize) -> String {
        let total = self.enrichment_columns.len();
        if total == 0 {
            return "No extra columns".to_string();
        }
        let shown: Vec<&str> = self
            .enrichment_columns
            .iter()
            .take(max_names)
            .map(String::as_str)
            .collect();
        let rest = total.saturating_sub(shown.len());
        let noun = if total == 1 { "column" } else { "columns" };
        if rest == 0 {
            format!("+{total} {noun}: {}", shown.join(", "))
        } else {
            format!("+{total} {noun}: {}, +{rest} more", shown.join(", "))
        }
    }

    /// Display-friendly licence label (`Public domain` for `other-pd`, else SPDX).
    #[must_use]
    pub fn licence_label(&self) -> &str {
        if self.licence_spdx.eq_ignore_ascii_case("other-pd") {
            "Public domain"
        } else {
            &self.licence_spdx
        }
    }
}

/// Check whether `arc`'s shared HTTP fetch cache currently holds a verified
/// object for `sha256`.
///
/// Resolves `$ARCFORM_FETCH_CACHE` (with `off` disabling the cache) or
/// `~/.arcform/fetch-cache`, matching `arcform/src/fetch_cache.rs`.
#[must_use]
pub fn fetch_cache_holds_sha256(sha256: &str) -> bool {
    verified_fetch_cache_object(sha256).is_some()
}

/// Return the local path of the verified cached Parquet object for `sha256`
/// inside `arc`'s shared fetch cache, if present and non-empty.
#[must_use]
pub(crate) fn verified_fetch_cache_object(sha256: &str) -> Option<PathBuf> {
    let trimmed = sha256.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let root = resolve_fetch_cache_root()?;
    let object = root.join("objects").join(trimmed.to_ascii_lowercase());
    let meta = std::fs::metadata(&object).ok()?;
    meta.is_file().then_some(object)
}

fn resolve_fetch_cache_root() -> Option<PathBuf> {
    if let Some(env_val) = std::env::var_os("ARCFORM_FETCH_CACHE") {
        let s = env_val.to_string_lossy();
        let t = s.trim();
        if !t.is_empty() {
            if t.eq_ignore_ascii_case("off") {
                return None;
            }
            return Some(PathBuf::from(t));
        }
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(std::env::home_dir)?;
    Some(home.join(".arcform").join("fetch-cache"))
}

/// Matching path that admitted a candidate key, determining its grading band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidatePath {
    ExactSpecific,
    CoarsenedSpecific,
    GuardedGeneric,
}

/// Generic FineType label prefixes that require guarded recall (pattern >= 90%
/// plus column-name hint or jurisdiction-specific pattern).
const GENERIC_PREFIXES: &[&str] = &[
    "representation.identifier.",
    "representation.numeric.",
    "representation.text.",
];

/// Jurisdiction-specific patterns that are unambiguous even without a matching
/// column-name hint (UK LSOA codes and US BLS SOC `NN-NNNN`).
const DISTINCTIVE_GENERIC_PATTERNS: &[&str] =
    &["^E01[0-9]{6}$", "^W01[0-9]{6}$", "^[0-9]{2}-[0-9]{4}$"];

fn is_generic_label(label: Option<&str>) -> bool {
    match label {
        None => true,
        Some("") => true,
        Some(l) => GENERIC_PREFIXES.iter().any(|p| l.starts_with(p)),
    }
}

fn column_matches_hints(column_name: &str, hints: &[String]) -> bool {
    let lower = column_name.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    for hint in hints {
        let h = hint.to_ascii_lowercase();
        if lower == h || tokens.iter().any(|t| *t == h) {
            return true;
        }
        // Also match compound hint tokens like `postal_code` or `zip_code`.
        if h.contains('_') && lower.contains(&h) {
            return true;
        }
    }
    false
}

/// Grade a candidate from its matching path, verification mode, distinct sample
/// count (counted *after* canonical normalisation), and matched distinct count.
fn grade_candidate(
    path: CandidatePath,
    verification: MatchVerification,
    sample_distinct: usize,
    matched_distinct: usize,
) -> Option<MatchGrade> {
    if sample_distinct == 0 || matched_distinct == 0 {
        return None;
    }
    let overlap = matched_distinct as f64 / sample_distinct as f64;
    let exact_local = verification.is_exact();
    match path {
        CandidatePath::ExactSpecific => {
            if overlap < 0.30 {
                return None;
            }
            let likely = if exact_local {
                (overlap >= 0.80 && matched_distinct >= 3) || matched_distinct == sample_distinct
            } else {
                overlap >= 0.80 && matched_distinct >= 3
            };
            Some(if likely {
                MatchGrade::Likely
            } else {
                MatchGrade::Possible
            })
        }
        CandidatePath::CoarsenedSpecific => {
            if overlap < 0.50 {
                return None;
            }
            let likely = if exact_local {
                (overlap >= 0.80 && matched_distinct >= 3) || matched_distinct == sample_distinct
            } else {
                overlap >= 0.80 && matched_distinct >= 3
            };
            Some(if likely {
                MatchGrade::Likely
            } else {
                MatchGrade::Possible
            })
        }
        CandidatePath::GuardedGeneric => {
            if overlap < 0.80 {
                return None;
            }
            let likely = overlap >= 0.90 && matched_distinct >= 3;
            Some(if likely {
                MatchGrade::Likely
            } else {
                MatchGrade::Possible
            })
        }
    }
}

/// Evaluate one column's sampled distinct non-null string values against the
/// dataset keys in `index`, returning sorted [`ReferenceSuggestion`]s.
///
/// Runs strictly in memory (plus optional local-only DuckDB verification when
/// a dataset is bundled or already verified in `arc`'s shared fetch cache).
#[must_use]
pub fn match_column_values(
    index: &ReferenceIndex,
    source_table: &str,
    col: &ReferenceColumnInput,
    raw_sample: &[String],
) -> Vec<ReferenceSuggestion> {
    let cancel = MatchCancelToken::default();
    match_column_values_stoppable(index, source_table, col, raw_sample, &cancel)
}

fn match_column_values_stoppable(
    index: &ReferenceIndex,
    source_table: &str,
    col: &ReferenceColumnInput,
    raw_sample: &[String],
    cancel: &MatchCancelToken,
) -> Vec<ReferenceSuggestion> {
    if raw_sample.is_empty() || cancel.is_cancelled() {
        return Vec::new();
    }
    let source_ft = col.finetype_label.as_deref().filter(|s| !s.is_empty());
    let mut decoded_filters: BTreeMap<&str, (BloomFilter, Option<PrefixRule>)> = BTreeMap::new();
    let mut suggestions = Vec::new();

    for dataset in &index.datasets {
        if cancel.is_cancelled() {
            return Vec::new();
        }
        for key in &dataset.keys {
            if cancel.is_cancelled() {
                return Vec::new();
            }
            let Some(suggestion) = evaluate_dataset_key(
                index,
                dataset,
                key,
                source_table,
                col,
                source_ft,
                raw_sample,
                &mut decoded_filters,
                cancel,
            ) else {
                continue;
            };
            suggestions.push(suggestion);
        }
    }

    sort_suggestions(&mut suggestions);
    suggestions
}

#[allow(clippy::too_many_arguments)]
fn evaluate_dataset_key<'a>(
    index: &'a ReferenceIndex,
    dataset: &'a ReferenceDataset,
    key: &'a ReferenceKey,
    source_table: &str,
    col: &ReferenceColumnInput,
    source_ft: Option<&str>,
    raw_sample: &[String],
    decoded_filters: &mut BTreeMap<&'a str, (BloomFilter, Option<PrefixRule>)>,
    cancel: &MatchCancelToken,
) -> Option<ReferenceSuggestion> {
    // Stage 1: classify whether this key is admitted via specific FineType leaf
    // match or guarded generic recall.
    let key_has_specific_label = key
        .finetype_labels
        .iter()
        .any(|l| !is_generic_label(Some(l.as_str())));
    let specific_label_match = source_ft.is_some_and(|ft| {
        !is_generic_label(Some(ft)) && key.finetype_labels.iter().any(|k| k == ft)
    });

    let guarded_generic_candidate = if specific_label_match {
        false
    } else if !key_has_specific_label || is_generic_label(source_ft) {
        // Generic target key (such as FIPS, UK SOC, LSOA) OR generically typed
        // source column (such as integer US ZIP / AU POA with dropped zeros).
        let has_hint = column_matches_hints(&col.column_name, &key.name_hints);
        let distinctive = key
            .pattern
            .as_deref()
            .is_some_and(|p| DISTINCTIVE_GENERIC_PATTERNS.contains(&p));
        has_hint || distinctive
    } else {
        false
    };

    if !specific_label_match && !guarded_generic_candidate {
        return None;
    }

    // Apply canonical normalisation and deduplicate post-normalisation values.
    let mut normalised_set: BTreeSet<String> = BTreeSet::new();
    let mut any_coarsened = false;
    let mut any_changed = false;
    for raw in raw_sample {
        let norm = key.normalisation.apply(raw);
        if norm.value.is_empty() {
            continue;
        }
        any_coarsened |= norm.coarsened;
        any_changed |= norm.changed;
        normalised_set.insert(norm.value);
    }
    if normalised_set.is_empty() {
        return None;
    }

    // Stage 1 pattern check over tidied values.
    if let Some(pat) = key.pattern.as_deref().filter(|p| !p.is_empty()) {
        let re = Regex::new(pat).ok()?;
        let pat_matched = normalised_set.iter().filter(|v| re.is_match(v)).count();
        let pat_share = pat_matched as f64 / normalised_set.len() as f64;
        let required_pat_share = if specific_label_match { 0.30 } else { 0.90 };
        if pat_share < required_pat_share {
            return None;
        }
    } else if guarded_generic_candidate && !column_matches_hints(&col.column_name, &key.name_hints)
    {
        return None;
    }

    // Stage 2: local membership verification (prefer exact local Parquet when
    // bundled or cached in arc's fetch cache; otherwise evaluate index filter).
    let cached_path = if dataset.bundled {
        bundled_parquet_for(&dataset.id, &key.column)
    } else {
        verified_fetch_cache_object(&dataset.sha256)
    };
    let cached_locally = !dataset.bundled && cached_path.is_some();

    let (matched_distinct, verification) = if let Some(local_path) = cached_path.as_deref() {
        if cancel.is_cancelled() {
            return None;
        }
        match exact_local_parquet_overlap(
            local_path,
            &key.column,
            key.normalisation,
            &normalised_set,
            cancel,
        ) {
            Some(matched) => (matched, MatchVerification::ExactLocal),
            None if cancel.is_cancelled() => return None,
            None => evaluate_filter_membership(index, key, &normalised_set, decoded_filters)?,
        }
    } else {
        evaluate_filter_membership(index, key, &normalised_set, decoded_filters)?
    };

    let path = if guarded_generic_candidate {
        CandidatePath::GuardedGeneric
    } else if any_coarsened {
        CandidatePath::CoarsenedSpecific
    } else {
        CandidatePath::ExactSpecific
    };

    let sample_distinct = normalised_set.len();
    let grade = grade_candidate(path, verification, sample_distinct, matched_distinct)?;
    let overlap = matched_distinct as f64 / sample_distinct as f64;
    let tidying_note = (any_changed || any_coarsened)
        .then(|| key.normalisation.tidying_note(any_coarsened))
        .flatten()
        .map(str::to_string);

    let enrichment_columns: Vec<String> = dataset
        .enrichment_columns
        .iter()
        .map(|c| c.name.clone())
        .collect();

    Some(ReferenceSuggestion {
        source_table: source_table.to_string(),
        source_column: col.column_name.clone(),
        dataset_id: dataset.id.clone(),
        dataset_title: dataset.title.clone(),
        dataset_url: dataset.url.clone(),
        dataset_sha256: dataset.sha256.clone(),
        target_table_name: dataset.table_name.clone(),
        target_key_column: key.column.clone(),
        normalisation: key.normalisation,
        coarsened: any_coarsened,
        tidying_note,
        sample_distinct,
        matched_distinct,
        overlap,
        grade,
        verification,
        enrichment_columns,
        licence_spdx: dataset.licence_spdx.clone(),
        licence_title: dataset.licence_title.clone(),
        attribution: dataset.attribution.clone(),
        download_bytes: dataset.download_bytes,
        bundled: dataset.bundled,
        cached_locally,
        has_geometry: dataset.has_geometry,
    })
}

fn evaluate_filter_membership<'a>(
    index: &'a ReferenceIndex,
    key: &'a ReferenceKey,
    normalised_set: &BTreeSet<String>,
    decoded_filters: &mut BTreeMap<&'a str, (BloomFilter, Option<PrefixRule>)>,
) -> Option<(usize, MatchVerification)> {
    let filter_id = key.filter_id.as_str();
    if !decoded_filters.contains_key(filter_id) {
        let kf: &KeyFilter = index.filters.get(filter_id)?;
        let decoded = kf.decode().ok()?;
        decoded_filters.insert(filter_id, decoded);
    }
    let (bloom, prefix_rule) = decoded_filters.get(filter_id)?;
    let (matched, verification) = match prefix_rule {
        None => {
            let count = normalised_set.iter().filter(|v| bloom.contains(v)).count();
            (count, MatchVerification::IndexBloom)
        }
        Some(rule) => {
            let count = normalised_set
                .iter()
                .filter(|v| rule.extract(v).is_some_and(|p| bloom.contains(&p)))
                .count();
            (count, MatchVerification::IndexPrefixSketch(*rule))
        }
    };
    Some((matched, verification))
}

/// Materialised path for bundled Natural Earth countries if available in cache.
///
/// The bundled backdrop Parquet exports `(iso_a3, name, geom)`; `iso_a2` keys
/// stay on the bundled Bloom filter for discovery until a full countries table
/// is cached.
fn bundled_parquet_for(dataset_id: &str, key_column: &str) -> Option<PathBuf> {
    if dataset_id == "naturalearth/countries_110m" && key_column == "iso_a3" {
        crate::boundaries::bundled_backdrop_copy()
    } else {
        None
    }
}

/// Measure exact membership of `normalised_set` (at most `SAMPLE_LIMIT` keys)
/// against a local Parquet file using a strictly confined DuckDB connection.
///
/// Pushes the candidate filter into DuckDB so multi-million-row cached Parquet
/// files return a single count row instead of materialising their keys into
/// Rust memory, and wires `conn.interrupt_handle()` to `cancel` for prompt
/// interruption on table switches.
fn exact_local_parquet_overlap(
    parquet_path: &Path,
    key_column: &str,
    normalisation: NormalisationRule,
    normalised_set: &BTreeSet<String>,
    cancel: &MatchCancelToken,
) -> Option<usize> {
    if normalised_set.is_empty() || cancel.is_cancelled() {
        return None;
    }
    let spill = tempfile::tempdir().ok()?;
    let conn = open_confined_duckdb(spill.path(), &[parquet_path], &[spill.path()]).ok()?;
    cancel.set_interrupt(conn.interrupt_handle());
    let quoted_col = quote_ident(key_column);
    let norm_expr = normalisation.duckdb_sql(&quoted_col);
    let escaped_path = sql_string(&parquet_path.to_string_lossy());
    let in_list = normalised_set
        .iter()
        .map(|v| sql_string(v))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT CAST(COUNT(DISTINCT {norm_expr}) AS BIGINT) \
         FROM read_parquet({escaped_path}) \
         WHERE {quoted_col} IS NOT NULL AND ({norm_expr}) IN ({in_list})"
    );
    let result = conn
        .query_row(&sql, [], |row| row.get::<_, i64>(0))
        .ok()
        .and_then(|n| usize::try_from(n).ok());
    cancel.clear_interrupt();
    if cancel.is_cancelled() {
        return None;
    }
    result
}

/// Sort suggestions deterministically: `Likely` before `Possible`, then higher
/// overlap, then smaller download size (with bundled first), then dataset ID
/// and target key column ascending.
fn sort_suggestions(suggestions: &mut [ReferenceSuggestion]) {
    suggestions.sort_by(|a, b| {
        a.grade
            .cmp(&b.grade)
            .then_with(|| b.overlap.total_cmp(&a.overlap))
            .then_with(|| b.bundled.cmp(&a.bundled))
            .then_with(|| a.download_bytes.cmp(&b.download_bytes))
            .then_with(|| a.dataset_id.cmp(&b.dataset_id))
            .then_with(|| a.target_key_column.cmp(&b.target_key_column))
    });
}

/// Cancellation and DuckDB query-interrupt token shared between the UI thread
/// and [`super::worker::ReferenceMatchWorker`].
#[derive(Default)]
pub struct MatchCancelToken {
    cancelled: AtomicBool,
    interrupt: Mutex<Option<Arc<duckdb::InterruptHandle>>>,
}

impl MatchCancelToken {
    /// Mark cancelled and interrupt any active DuckDB query immediately.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let handle = self
            .interrupt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(h) = handle {
            h.interrupt();
        }
    }

    /// Whether cancellation was requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn set_interrupt(&self, handle: Arc<duckdb::InterruptHandle>) {
        {
            let mut guard = self
                .interrupt
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = Some(Arc::clone(&handle));
        }
        if self.is_cancelled() {
            handle.interrupt();
        }
    }

    fn clear_interrupt(&self) {
        let mut guard = self
            .interrupt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = None;
    }
}

/// Sample distinct non-null values for candidate columns of `table_name`
/// from a local DuckDB database file using a strictly confined connection, then
/// match each column against `index`.
///
/// Remote-backed views fail cleanly under `enable_external_access=false` and
/// are skipped without issuing any network requests.
pub fn match_table_in_db(
    db_path: &Path,
    table_name: &str,
    columns: &[ReferenceColumnInput],
    index: &ReferenceIndex,
    cancel: &AtomicBool,
) -> BTreeMap<String, Vec<ReferenceSuggestion>> {
    let token = MatchCancelToken::default();
    if cancel.load(Ordering::SeqCst) {
        token.cancel();
    }
    match_table_in_db_stoppable(None, db_path, table_name, columns, index, &token)
        .unwrap_or_default()
}

/// [`match_table_in_db`] with Protocol `DbReadGuard` registration and live
/// DuckDB query interruption via [`MatchCancelToken`].
///
/// Returns `None` if `ATTACH` fails (for example due to a transient writer
/// lock) or cancellation triggers, so callers avoid caching a transient read
/// failure as zero suggestions.
pub fn match_table_in_db_stoppable(
    protocol_dir: Option<&Path>,
    db_path: &Path,
    table_name: &str,
    columns: &[ReferenceColumnInput],
    index: &ReferenceIndex,
    cancel: &MatchCancelToken,
) -> Option<BTreeMap<String, Vec<ReferenceSuggestion>>> {
    let mut out = BTreeMap::new();
    if cancel.is_cancelled() {
        return None;
    }
    if columns.is_empty() || !db_path.is_file() {
        return Some(out);
    }

    // Pre-filter to columns that could plausibly match at least one key in `index`
    // before opening DuckDB, keeping unrelated tables fast.
    let candidates: Vec<&ReferenceColumnInput> = columns
        .iter()
        .filter(|c| column_has_plausible_key(index, c))
        .collect();
    if candidates.is_empty() {
        return Some(out);
    }

    let spill = tempfile::tempdir().ok()?;
    let wal = {
        let mut s = db_path.as_os_str().to_os_string();
        s.push(".wal");
        PathBuf::from(s)
    };

    // Hold `DbReadGuard` across the DuckDB attach/query lifetime so
    // `protocol_panels::wait_for_db_reads` and writer drains wait for this
    // read-only `.duckdb` handle to close. Drop `conn` before `_db_guard`.
    let _db_guard = protocol_dir.map(crate::protocol_panels::DbReadGuard::enter);
    let sampled: Option<Vec<(&ReferenceColumnInput, Vec<String>)>> = {
        let Ok(conn) = open_confined_duckdb(spill.path(), &[db_path, &wal], &[spill.path()]) else {
            return None;
        };
        cancel.set_interrupt(conn.interrupt_handle());
        let attach_sql = format!(
            "ATTACH {} AS src (READ_ONLY)",
            sql_string(&db_path.to_string_lossy())
        );
        let result = if conn.execute_batch(&attach_sql).is_ok() {
            let mut rows_by_col = Vec::new();
            let quoted_table = quote_ident(table_name);
            for col in &candidates {
                if cancel.is_cancelled() {
                    rows_by_col.clear();
                    break;
                }
                let quoted_col = quote_ident(&col.column_name);
                let sql = format!(
                    "SELECT DISTINCT CAST({quoted_col} AS VARCHAR) AS v \
                     FROM src.{quoted_table} \
                     WHERE {quoted_col} IS NOT NULL \
                       AND trim(CAST({quoted_col} AS VARCHAR)) <> '' \
                     ORDER BY 1 \
                     LIMIT {SAMPLE_LIMIT}"
                );
                let Ok(mut stmt) = conn.prepare(&sql) else {
                    continue;
                };
                let Ok(mut rows) = stmt.query([]) else {
                    continue;
                };
                let mut sample = Vec::new();
                while let Ok(Some(row)) = rows.next() {
                    if cancel.is_cancelled() {
                        rows_by_col.clear();
                        break;
                    }
                    if let Ok(Some(v)) = row.get::<_, Option<String>>(0) {
                        sample.push(v);
                    }
                }
                if cancel.is_cancelled() {
                    break;
                }
                if !sample.is_empty() {
                    rows_by_col.push((*col, sample));
                }
            }
            let _ = conn.execute_batch("DETACH src");
            (!cancel.is_cancelled()).then_some(rows_by_col)
        } else {
            None
        };
        cancel.clear_interrupt();
        drop(conn);
        result
    };
    drop(_db_guard);

    let sampled = sampled?;
    for (col, sample) in sampled {
        if cancel.is_cancelled() {
            return None;
        }
        let matched = match_column_values_stoppable(index, table_name, col, &sample, cancel);
        if !matched.is_empty() {
            out.insert(col.column_name.clone(), matched);
        }
    }
    Some(out)
}

/// Sample and match directly from a single local Parquet file (such as an
/// opened table snapshot) through a strictly confined DuckDB connection.
pub fn match_table_in_parquet(
    parquet_path: &Path,
    table_name: &str,
    columns: &[ReferenceColumnInput],
    index: &ReferenceIndex,
    cancel: &MatchCancelToken,
) -> BTreeMap<String, Vec<ReferenceSuggestion>> {
    let mut out = BTreeMap::new();
    if columns.is_empty() || cancel.is_cancelled() || !parquet_path.is_file() {
        return out;
    }
    let candidates: Vec<&ReferenceColumnInput> = columns
        .iter()
        .filter(|c| column_has_plausible_key(index, c))
        .collect();
    if candidates.is_empty() {
        return out;
    }
    let Ok(spill) = tempfile::tempdir() else {
        return out;
    };
    // Sample candidate columns from `conn` first, then release `conn` and clear
    // its interrupt handle before `match_column_values_stoppable` (which may
    // open a second connection for `exact_local_parquet_overlap`).
    let sampled: Vec<(&ReferenceColumnInput, Vec<String>)> = {
        let Ok(conn) = open_confined_duckdb(spill.path(), &[parquet_path], &[spill.path()]) else {
            return out;
        };
        cancel.set_interrupt(conn.interrupt_handle());
        let escaped = sql_string(&parquet_path.to_string_lossy());
        let mut rows_by_col = Vec::new();
        for col in &candidates {
            if cancel.is_cancelled() {
                rows_by_col.clear();
                break;
            }
            let quoted_col = quote_ident(&col.column_name);
            let sql = format!(
                "SELECT DISTINCT CAST({quoted_col} AS VARCHAR) AS v \
                 FROM read_parquet({escaped}) \
                 WHERE {quoted_col} IS NOT NULL \
                   AND trim(CAST({quoted_col} AS VARCHAR)) <> '' \
                 ORDER BY 1 \
                 LIMIT {SAMPLE_LIMIT}"
            );
            let Ok(mut stmt) = conn.prepare(&sql) else {
                continue;
            };
            let Ok(mut rows) = stmt.query([]) else {
                continue;
            };
            let mut sample = Vec::new();
            while let Ok(Some(row)) = rows.next() {
                if cancel.is_cancelled() {
                    rows_by_col.clear();
                    break;
                }
                if let Ok(Some(v)) = row.get::<_, Option<String>>(0) {
                    sample.push(v);
                }
            }
            if cancel.is_cancelled() {
                break;
            }
            if !sample.is_empty() {
                rows_by_col.push((*col, sample));
            }
        }
        cancel.clear_interrupt();
        drop(conn);
        rows_by_col
    };
    for (col, sample) in sampled {
        if cancel.is_cancelled() {
            return BTreeMap::new();
        }
        let matched = match_column_values_stoppable(index, table_name, col, &sample, cancel);
        if !matched.is_empty() {
            out.insert(col.column_name.clone(), matched);
        }
    }
    out
}

/// Fast Stage 1 pre-check: whether `col` could plausibly match any key in
/// `index` (avoids scanning unrelated columns such as timestamps or amounts).
fn column_has_plausible_key(index: &ReferenceIndex, col: &ReferenceColumnInput) -> bool {
    let source_ft = col.finetype_label.as_deref().filter(|s| !s.is_empty());
    let storage = col.storage_type.to_ascii_uppercase();
    if storage.contains("FLOAT")
        || storage.contains("DOUBLE")
        || storage.contains("DECIMAL")
        || storage.contains("DATE")
        || storage.contains("TIME")
        || storage.contains("BOOL")
        || storage.contains("BLOB")
        || storage.contains("STRUCT")
        || storage.contains("LIST")
    {
        return false;
    }
    for ds in &index.datasets {
        for key in &ds.keys {
            if let Some(ft) = source_ft {
                if !is_generic_label(Some(ft)) && key.finetype_labels.iter().any(|k| k == ft) {
                    return true;
                }
            }
            if column_matches_hints(&col.column_name, &key.name_hints) {
                return true;
            }
            if is_generic_label(source_ft)
                && key
                    .pattern
                    .as_deref()
                    .is_some_and(|p| DISTINCTIVE_GENERIC_PATTERNS.contains(&p))
            {
                return true;
            }
        }
    }
    false
}

/// Open an in-memory DuckDB connection confined strictly to `allowed_paths` and
/// `allowed_dirs` with extension autoload/autoinstall and external access
/// disabled, matching `protocol_panels::snapshot_tables_cancellable`.
fn open_confined_duckdb(
    spill_dir: &Path,
    allowed_paths: &[&Path],
    allowed_dirs: &[&Path],
) -> Result<duckdb::Connection, duckdb::Error> {
    let conn = duckdb::Connection::open_in_memory()?;
    let paths_list: String = allowed_paths
        .iter()
        .map(|p| sql_string(&p.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(", ");
    let dirs_list: String = allowed_dirs
        .iter()
        .map(|d| {
            let mut s = d.to_string_lossy().into_owned();
            if !s.ends_with(std::path::MAIN_SEPARATOR) {
                s.push(std::path::MAIN_SEPARATOR);
            }
            sql_string(&s)
        })
        .collect::<Vec<_>>()
        .join(", ");
    conn.execute_batch(&format!(
        "SET temp_directory={}; \
         SET autoinstall_known_extensions=false; \
         SET autoload_known_extensions=false; \
         SET custom_extension_repository='/dev/null/brightfield-no-network'; \
         SET allowed_paths=[{paths_list}]; \
         SET allowed_directories=[{dirs_list}]; \
         SET enable_external_access=false;",
        sql_string(&spill_dir.to_string_lossy()),
    ))?;
    Ok(conn)
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn sql_string(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reference_joins::index::load_bundled_index;

    #[test]
    fn gb_postcodes_tidy_unspaced_and_reject_northern_ireland() {
        let index = load_bundled_index();
        let col = ReferenceColumnInput {
            column_name: "postcode".to_string(),
            finetype_label: Some("geography.address.postal_code".to_string()),
            storage_type: "VARCHAR".to_string(),
        };
        let sample: Vec<String> = ["sw1a1aa", "EC1A 1BB", "m1-1ae", "eh11yz"]
            .into_iter()
            .map(String::from)
            .collect();
        let suggestions = match_column_values(&index, "customers", &col, &sample);
        let gb = suggestions
            .iter()
            .find(|s| s.dataset_id == "ons/postcodes_gb")
            .expect("ons/postcodes_gb suggested");
        assert_eq!(gb.grade, MatchGrade::Likely);
        assert_eq!(gb.matched_distinct, 4);
        assert_eq!(
            gb.tidying_note.as_deref(),
            Some("tidies postcode spacing and case")
        );
        assert!(
            gb.match_share_line().starts_with('~'),
            "prefix sketch must be labelled as an estimate: {}",
            gb.match_share_line()
        );
        // Should not suggest US ZCTA or AU POA for GB postcodes.
        assert!(!suggestions
            .iter()
            .any(|s| s.dataset_id == "census/zcta_2020"));
        assert!(!suggestions.iter().any(|s| s.dataset_id == "abs/poa_2021"));

        // Northern Ireland BT* postcodes must NOT match ons/postcodes_gb.
        let ni_sample: Vec<String> = ["BT1 1AA", "BT2 8HQ", "BT7 1NN"]
            .into_iter()
            .map(String::from)
            .collect();
        let ni_suggestions = match_column_values(&index, "ni_customers", &col, &ni_sample);
        assert!(
            !ni_suggestions
                .iter()
                .any(|s| s.dataset_id == "ons/postcodes_gb"),
            "NI BT* postcodes must not match GB dataset"
        );
    }

    #[test]
    fn us_zips_handle_integers_and_zip_plus_4() {
        let index = load_bundled_index();
        let col = ReferenceColumnInput {
            column_name: "zip_code".to_string(),
            finetype_label: Some("geography.address.postal_code".to_string()),
            storage_type: "VARCHAR".to_string(),
        };
        let sample: Vec<String> = ["2139-1234", "10001-0001", "94107-9999", "02139-5555"]
            .into_iter()
            .map(String::from)
            .collect();
        let suggestions = match_column_values(&index, "orders", &col, &sample);
        let zcta = suggestions
            .iter()
            .find(|s| s.dataset_id == "census/zcta_2020")
            .expect("census/zcta_2020 suggested");
        assert!(zcta.coarsened);
        // Distinctness is counted AFTER coarsening: 2139-1234 and 02139-5555 collapse to 02139 -> 3 distinct!
        assert_eq!(zcta.sample_distinct, 3);
        assert_eq!(zcta.matched_distinct, 3);
        assert_eq!(zcta.grade, MatchGrade::Likely);
        assert_eq!(
            zcta.tidying_note.as_deref(),
            Some("tidies ZIP+4 to 5-digit ZCTA")
        );
    }

    #[test]
    fn guarded_generic_grades_one_two_and_three_distinct_matches_without_gap() {
        // 1 and 2 distinct matching values at 100% overlap grade Possible (not dropped).
        assert_eq!(
            grade_candidate(
                CandidatePath::GuardedGeneric,
                MatchVerification::IndexBloom,
                1,
                1
            ),
            Some(MatchGrade::Possible)
        );
        assert_eq!(
            grade_candidate(
                CandidatePath::GuardedGeneric,
                MatchVerification::IndexBloom,
                2,
                2
            ),
            Some(MatchGrade::Possible)
        );
        assert_eq!(
            grade_candidate(
                CandidatePath::GuardedGeneric,
                MatchVerification::IndexBloom,
                3,
                3
            ),
            Some(MatchGrade::Likely)
        );
        // Below 80% suppressed.
        assert_eq!(
            grade_candidate(
                CandidatePath::GuardedGeneric,
                MatchVerification::IndexBloom,
                10,
                7
            ),
            None
        );
        // Bloom single-value match never promotes to Likely even on exact specific leaf.
        assert_eq!(
            grade_candidate(
                CandidatePath::ExactSpecific,
                MatchVerification::IndexBloom,
                1,
                1
            ),
            Some(MatchGrade::Possible)
        );
        assert_eq!(
            grade_candidate(
                CandidatePath::ExactSpecific,
                MatchVerification::ExactLocal,
                1,
                1
            ),
            Some(MatchGrade::Likely)
        );
    }

    #[test]
    fn countries_match_both_alpha2_and_alpha3() {
        let index = load_bundled_index();
        let col_a2 = ReferenceColumnInput {
            column_name: "country_code".to_string(),
            finetype_label: Some("geography.location.country_code".to_string()),
            storage_type: "VARCHAR".to_string(),
        };
        let a2_sample: Vec<String> = ["US", "GB", "AU", "FR"]
            .into_iter()
            .map(String::from)
            .collect();
        let a2_suggestions = match_column_values(&index, "sales", &col_a2, &a2_sample);
        let a2_hit = a2_suggestions
            .iter()
            .find(|s| s.dataset_id == "naturalearth/countries_110m")
            .expect("countries_110m suggested for alpha-2");
        assert_eq!(a2_hit.target_key_column, "iso_a2");
        assert_eq!(a2_hit.grade, MatchGrade::Likely);

        let col_a3 = ReferenceColumnInput {
            column_name: "iso3".to_string(),
            finetype_label: Some("geography.location.country_code_alpha3".to_string()),
            storage_type: "VARCHAR".to_string(),
        };
        let a3_sample: Vec<String> = ["USA", "GBR", "AUS", "FRA"]
            .into_iter()
            .map(String::from)
            .collect();
        let a3_suggestions = match_column_values(&index, "sales", &col_a3, &a3_sample);
        let a3_hit = a3_suggestions
            .iter()
            .find(|s| s.dataset_id == "naturalearth/countries_110m")
            .expect("countries_110m suggested for alpha-3");
        assert_eq!(a3_hit.target_key_column, "iso_a3");
        assert_eq!(a3_hit.grade, MatchGrade::Likely);
    }
}
