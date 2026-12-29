//! DuckDB source and column profiling, histogram distributions, and exact distinct-count passes.

use std::collections::BTreeMap;

use brightfield_sql::emit::{emit_sources, SourceKindTag};
use duckdb::arrow::record_batch::RecordBatch;
use duckdb::Connection;

use crate::profile::{
    self, ColumnMoments, ColumnProfile, Distribution, NumericRebin, ProfileOutcome, RebinScale,
    ScanTally, SourceProfile, TemporalDistribution, TopValue,
};
use crate::semantic::{SemanticType, TypeSource, TypingContext, ValueCheck};

use super::{escape_ident, Session};

impl Session {
    /// Profile every `data:` source for the Data sidebar — the real
    /// DuckDB-computed upgrade over the launch-frozen column-name
    /// approximation.
    ///
    /// Returns one [`SourceProfile`] per source in spec declaration order.
    /// For each queryable view: the columns from DESCRIBE with DuckDB type
    /// names (internal `__bf_*` columns filtered), plus per-column stats from
    /// ONE aggregate pass over the view - non-null count, null count,
    /// distinct count (exact `count(DISTINCT)` for numeric columns; clamped
    /// `approx_count_distinct` for non-numeric columns, re-checked exactly in
    /// the follow-up pass at or below [`profile::EXACT_DISTINCT_CEILING`]),
    /// min/max for numeric and temporal types, plus the source row count once -
    /// followed by one streaming follow-up pass per 64-column chunk for numeric
    /// distributions, 24-bin temporal histograms, exact Pass-3 counts of Pass-2
    /// top-10 categorical candidates, and exact low-cardinality distinct
    /// counts. Attached-database sources (`.duckdb`/`.db` ATTACH, and
    /// `ducklake:` catalog attaches) return [`ProfileOutcome::Unsupported`]
    /// without querying; a source whose DESCRIBE or aggregate fails returns
    /// [`ProfileOutcome::Failed`] carrying the reason, isolated from its
    /// siblings (the sidebar never blanks).
    ///
    /// Read-only and non-`&mut`: it neither disturbs the mark caches nor the
    /// param/selection state, so it is safe to run on the launch session
    /// before the window opens and on the watcher's throwaway session. It is
    /// NEVER run on the coordinator's live session (UI-thread-pinned).
    #[must_use]
    pub fn profile_sources(&self) -> Vec<SourceProfile> {
        // Classify each source by re-running the pure DDL emitter: its output
        // is one statement per `spec.data` entry, in the SAME order, tagged by
        // dispatch arm — a `DuckDb` tag is the `.duckdb`/`.db` ATTACH kind. We
        // only need the tag (base_dir irrelevant: profiling queries views the
        // live connection already created by name), so pass `None`. If
        // emission somehow errs (it can't — load already succeeded), fall back
        // to querying every source (an attach source then Fails, never
        // panics).
        let kinds: Vec<Option<SourceKindTag>> = emit_sources(&self.spec, None)
            .map(|out| out.statements.iter().map(|s| Some(s.source_kind)).collect())
            .unwrap_or_else(|_| self.spec.data.keys().map(|_| None).collect());

        self.spec
            .data
            .keys()
            .enumerate()
            .map(|(i, name)| {
                let outcome = if matches!(
                    kinds.get(i),
                    Some(Some(SourceKindTag::DuckDb | SourceKindTag::DuckLake))
                ) {
                    ProfileOutcome::Unsupported
                } else {
                    self.profile_one_source(name)
                };
                SourceProfile {
                    name: name.clone(),
                    outcome,
                }
            })
            .collect()
    }

    /// [`Session::profile_sources`], with a count of how many times DuckDB
    /// reads a table doing it.
    ///
    /// The profiles are the same profiles, computed by the same code — this
    /// wraps that call rather than reimplementing it, so a statement added to
    /// the pass is counted without anybody remembering to count it.
    ///
    /// **What is counted is leaves of the physical plan, not statements.**
    /// Before each statement runs, DuckDB is asked to explain it, and the
    /// leaves of that plan are the places rows enter the query. A statement
    /// per column and a `UNION ALL` branch per column both read the table
    /// once per column, and only a leaf count tells them apart from the one
    /// statement that reads it once. See [`profile::SCANS_PER_SOURCE`] for the
    /// number a source is held to.
    ///
    /// The explaining is why this is a separate entry point and not something
    /// [`Session::profile_sources`] does anyway: it roughly doubles the
    /// statements the pass issues, which a benchmark will pay for and a file
    /// open should not.
    #[must_use]
    pub fn profile_sources_counting_scans(&self) -> (Vec<SourceProfile>, ScanTally) {
        self.begin_scan_tally();
        let profiles = self.profile_sources();
        let tally = self.take_scan_tally();
        (profiles, tally)
    }

    /// Profile a single queryable `data:` source by name without scanning the
    /// session's other sources. Read-only and non-`&mut`, as
    /// [`Self::profile_sources`] is.
    #[must_use]
    pub fn profile_source(&self, name: &str) -> ProfileOutcome {
        self.profile_one_source(name)
    }

    /// DESCRIBE + one aggregate pass for a single queryable view. Any DuckDB
    /// error (e.g. a source whose backing file vanished) becomes a
    /// [`ProfileOutcome::Failed`] so one bad source never takes the sidebar
    /// down with it.
    fn profile_one_source(&self, name: &str) -> ProfileOutcome {
        self.profiler().profile_table(name)
    }

    /// The profile pass over this session's connection, labelled by its type
    /// source and given labels and counted by its scan tally.
    fn profiler(&self) -> Profiler<'_> {
        Profiler {
            conn: &self.conn,
            session: Some(self),
            type_source: self.type_source.as_deref(),
            given_labels: Some(&self.given_labels),
        }
    }

    /// The profiles of `columns` in the source `name`, with each of `extra`, a SQL aggregate
    /// over the source, answered as text by the same aggregate: the profile pass of
    /// [`Session::profile_sources`] for some of a source's columns, with questions of the
    /// caller's riding the one read.
    ///
    /// The columns come back in the source's order, whatever order they are asked in, and a name
    /// the source does not have is left out. Each profile's [`ColumnProfile::semantic`] is what
    /// this session's type source and given labels say, which for a session loaded with neither
    /// is [`SemanticType::NotAsked`].
    ///
    /// # Errors
    ///
    /// DuckDB's words, when the source cannot be described or an aggregate does not bind.
    pub fn profile_columns_with(
        &self,
        name: &str,
        columns: &[String],
        extra: &[String],
    ) -> Result<(Vec<ColumnProfile>, Vec<Option<String>>), String> {
        let profiler = self.profiler();
        let all_columns = profiler.describe_columns(name)?;
        let has_user_rowid = all_columns
            .iter()
            .any(|(column, _)| column.eq_ignore_ascii_case("rowid"));
        let described: Vec<(String, String)> = all_columns
            .iter()
            .filter(|(column, _)| columns.contains(column))
            .cloned()
            .collect();
        match profiler.profile_described(name, &described, &all_columns, extra, has_user_rowid)? {
            (ProfileOutcome::Profiled { columns, .. }, extras) => Ok((columns, extras)),
            (ProfileOutcome::Failed(reason), _) => Err(reason),
            (ProfileOutcome::Unsupported, _) => Err("the source cannot be profiled".to_string()),
        }
    }

    /// Re-bin one numeric column of `table` into [`profile::DISPLAY_BINS`]
    /// equal-width buckets in transformed (`log` or `symlog`) space, optionally
    /// restricted by a read-only SQL `WHERE` condition.
    ///
    /// Invoked on demand when an explorer switches an expanded numeric card to
    /// `log` or `symlog` scale rather than during the initial profile pass.
    ///
    /// # Errors
    ///
    /// Returns an error if `where_sql` fails statement gating or if DuckDB
    /// cannot bind or execute the re-bin query against `table` and `column`.
    pub fn rebin_numeric_column(
        &self,
        table: &str,
        column: &str,
        where_sql: Option<&str>,
        scale: RebinScale,
    ) -> Result<NumericRebin, String> {
        self.profiler()
            .rebin_numeric_path(table, column, &[], where_sql, scale)
    }

    /// Re-bin one numeric column or struct leaf field (`struct_path`) of
    /// `table` into [`profile::DISPLAY_BINS`] equal-width buckets in
    /// transformed (`log` or `symlog`) space, optionally restricted by a
    /// read-only SQL `WHERE` condition.
    ///
    /// # Errors
    ///
    /// As [`Self::rebin_numeric_column`].
    pub fn rebin_numeric_path(
        &self,
        table: &str,
        column: &str,
        struct_path: &[String],
        where_sql: Option<&str>,
        scale: RebinScale,
    ) -> Result<NumericRebin, String> {
        self.profiler()
            .rebin_numeric_path(table, column, struct_path, where_sql, scale)
    }

    /// A column's `min` and `max`, spelled for the bucket expression so the
    /// statement binds on every pair of extremes a profile can report, and so
    /// the bucket edges stay **exact** on the pairs it bound on before.
    ///
    /// Written out because the obvious spelling fails on real data. A bare
    /// decimal in DuckDB is a DECIMAL literal whose precision and scale come
    /// from its own digits, and the binder types `max - min` from the two
    /// literals' shapes without room for both. California Housing's
    /// `avg_rooms` is the case: `min` 0.8461538461538461 is DECIMAL(16,16) and
    /// `max` 141.9090909090909 has three integer digits, so DuckDB refuses the
    /// whole statement with *Casting value "141.9090909090909" to type
    /// DECIMAL(18,16) failed: value is out of range*, the profile pass fails,
    /// and the file does not open.
    ///
    /// **One DECIMAL wide enough for both, rather than DOUBLE.** Both extremes
    /// are cast to `DECIMAL(p, s)` with `s` the larger of the two scales and
    /// `p` the larger integer width plus `s`, so `max - min` is computed
    /// exactly — as it was on every pair the bare literals bound on. Casting to
    /// DOUBLE instead was tried and moved a bar: a value lying exactly on a
    /// bucket edge, (0.87 − 0.4) / (1.81 − 0.4) × 480 = 160, lands in bucket
    /// 160 under exact arithmetic and 159 under DOUBLE, and
    /// `the_grid_view_light_baseline` and its dark twin reddened by sixteen
    /// pixels over it. The exact answer is the one those baselines hold.
    ///
    /// DOUBLE remains the fallback, for the pairs no DECIMAL can carry: a
    /// non-finite extreme, a value Rust spells with an exponent, or a pair
    /// wider than DuckDB's 38 digits. Each is quoted — `{:?}` renders a
    /// non-finite `f64` as `inf`, `-inf` or `NaN`, which are bare identifiers
    /// in SQL, and DuckDB casts `'inf'`, `'-inf'` and `'NaN'` from a string —
    /// `bucket_extremes_keep_exact_edges_and_fall_back_to_double` asserts the spelling. On those pairs the
    /// bare literals were already DOUBLE arithmetic or already a refusal, so
    /// no edge that was exact before stops being exact.
    ///
    /// `a_column_whose_extremes_are_two_decimal_shapes_still_bins` fails when
    /// the extremes go back to being interpolated bare, and
    /// `bucket_extremes_keep_exact_edges_and_fall_back_to_double` pins which
    /// pairs take which spelling.
    fn extent_literals(min: f64, max: f64) -> (String, String) {
        // Integer digits (leading zeros are not width) and decimal places of a
        // plain `{:?}` spelling, or `None` for an exponent or a non-finite word.
        fn shape(spelled: &str) -> Option<(usize, usize)> {
            let digits = spelled.strip_prefix('-').unwrap_or(spelled);
            let (int, frac) = digits.split_once('.')?;
            let plain = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            if !plain(int) || !plain(frac) {
                return None;
            }
            Some((int.trim_start_matches('0').len(), frac.len()))
        }
        let (lo, hi) = (format!("{min:?}"), format!("{max:?}"));
        if let (Some((lo_int, lo_frac)), Some((hi_int, hi_frac))) = (shape(&lo), shape(&hi)) {
            let scale = lo_frac.max(hi_frac);
            let precision = (lo_int.max(hi_int) + scale).max(1);
            if precision <= 38 {
                let cast = |v: &str| format!("CAST('{v}' AS DECIMAL({precision},{scale}))");
                return (cast(&lo), cast(&hi));
            }
        }
        let cast = |v: &str| format!("CAST('{v}' AS DOUBLE)");
        (cast(&lo), cast(&hi))
    }

    /// The one `GROUP BY` behind the numeric columns' distributions, however
    /// many of them there are — or `None` where no column asked for one.
    ///
    /// **One statement rather than one per column, and that is the whole
    /// point of its shape.** Each row of the source is expanded into one entry
    /// per counted column — `unnest` over a list of `{column, key}` structs —
    /// and the single `GROUP BY` beneath counts the pairs. DuckDB reads the
    /// table once for it, where a statement per column read it once per
    /// column and a `UNION ALL` branch per column would read it once per
    /// branch.
    ///
    /// Two shapes of key, chosen per column by its exact distinct count and
    /// carried in the same DOUBLE: the value itself where there are few enough
    /// to draw one bar each, and a [`profile::BIN_RESOLUTION`] equal-width
    /// bucket index otherwise. The bucket arithmetic is
    /// `floor((v - min) / (max - min) * n)` clamped to the last bucket — the
    /// same arithmetic `brightfield-sql`'s `equiwidth_bin_centre` writes for a
    /// histogram tile, because `width_bucket` is not in the bundled libduckdb.
    ///
    /// The bounds are written into the statement as literals — see
    /// [`Self::extent_literals`] for their spelling — rather than re-derived by
    /// a subquery, so the buckets are laid across exactly the
    /// range [`ColumnMoments::min`] and `max` report and a reader's bar cannot
    /// sit outside the range printed under it.
    ///
    /// A row where the column is NULL contributes no entry — the `CASE`
    /// yields a NULL struct and the `WHERE` drops it — which is what the
    /// per-column statement's `WHERE "col" IS NOT NULL` did.
    /// `profiles_mixed_types_nulls_and_gating` is what reads that back, and
    /// the case it puts up is the one a combined statement can get wrong: a
    /// numeric column carrying a NULL row beside a numeric column that does
    /// not, both counted by the one statement, with each column's exact
    /// distribution asserted.
    fn distribution_key(col_sql: &str, min: f64, max: f64, distinct: u64) -> String {
        if distinct <= profile::VALUE_BAR_LIMIT {
            format!("CAST({col_sql} AS DOUBLE)")
        } else {
            let bins = profile::BIN_RESOLUTION;
            let last = bins - 1;
            let (lo, hi) = Self::extent_literals(min, max);
            format!(
                "coalesce(least(floor((CAST({col_sql} AS DOUBLE) - {lo}) \
                 / nullif({hi} - {lo}, 0) * {bins}), {last}), 0)"
            )
        }
    }

    /// The one streaming follow-up pass over `source` for a chunk of at most 64
    /// columns, packing numeric distributions, 24-bin temporal histograms,
    /// Pass-3 exact counts for top-10 categorical candidates, and exact
    /// distinct re-checks into one `unnest([...]) ... GROUP BY` with at most
    /// one entry per column and no CTE materialisation.
    ///
    /// Returns `(sql, has_distinct)` where `has_distinct` is `true` when the
    /// query emits `(c, k, n, d)` with a two-level streaming `GROUP BY` to
    /// count distinct string keys, and `false` when it emits `(c, k, n)` in a
    /// single `GROUP BY`.
    fn follow_up_sql(source: &str, asks: &[FollowUpAsk]) -> Option<(String, bool)> {
        if asks.is_empty() {
            return None;
        }
        let src = escape_ident(source);
        let has_distinct = asks.iter().any(FollowUpAsk::needs_exact_distinct);
        let mut entries: Vec<String> = Vec::with_capacity(asks.len());

        for (slot, ask) in asks.iter().enumerate() {
            let col_sql = ask.sql_expr.as_str();
            let entry = match (&ask.kind, has_distinct) {
                (FollowUpKind::NumericDistribution { min, max, distinct }, false) => {
                    let key = Self::distribution_key(col_sql, *min, *max, *distinct);
                    format!(
                        "CASE WHEN {col_sql} IS NULL THEN NULL ELSE {{'c': {slot}::BIGINT, 'k': {key}}} END"
                    )
                }
                (FollowUpKind::NumericDistribution { min, max, distinct }, true) => {
                    let key = Self::distribution_key(col_sql, *min, *max, *distinct);
                    format!(
                        "CASE WHEN {col_sql} IS NULL THEN NULL ELSE {{'c': {slot}::BIGINT, 'k': {key}, 's': NULL::VARCHAR}} END"
                    )
                }
                (
                    FollowUpKind::TemporalBins {
                        min_us,
                        max_us,
                        exact_distinct: false,
                    },
                    false,
                ) => {
                    let us = temporal_us_expr(col_sql, &ask.type_name);
                    let key = temporal_bin_key(col_sql, &ask.type_name, *min_us, *max_us);
                    format!(
                        "CASE WHEN {us} IS NULL THEN NULL ELSE {{'c': {slot}::BIGINT, 'k': {key}}} END"
                    )
                }
                (
                    FollowUpKind::TemporalBins {
                        min_us,
                        max_us,
                        exact_distinct: false,
                    },
                    true,
                ) => {
                    let us = temporal_us_expr(col_sql, &ask.type_name);
                    let key = temporal_bin_key(col_sql, &ask.type_name, *min_us, *max_us);
                    format!(
                        "CASE WHEN {us} IS NULL THEN NULL ELSE {{'c': {slot}::BIGINT, 'k': {key}, 's': NULL::VARCHAR}} END"
                    )
                }
                (
                    FollowUpKind::TemporalBins {
                        min_us,
                        max_us,
                        exact_distinct: true,
                    },
                    _,
                ) => {
                    let key = temporal_bin_key(col_sql, &ask.type_name, *min_us, *max_us);
                    format!(
                        "CASE WHEN {col_sql} IS NULL THEN NULL ELSE \
                         {{'c': {slot}::BIGINT, 'k': coalesce({key}, -1.0::DOUBLE), 's': CAST({col_sql} AS VARCHAR)}} END"
                    )
                }
                (
                    FollowUpKind::TopValues {
                        candidates,
                        exact_distinct: false,
                    },
                    false,
                ) => {
                    let whens = candidate_when_clauses(candidates, |idx| {
                        format!("{{'c': {slot}::BIGINT, 'k': {idx}.0::DOUBLE}}")
                    });
                    format!(
                        "CASE WHEN {col_sql} IS NULL THEN NULL ELSE CASE CAST({col_sql} AS VARCHAR) {whens} ELSE NULL END END"
                    )
                }
                (
                    FollowUpKind::TopValues {
                        candidates,
                        exact_distinct: false,
                    },
                    true,
                ) => {
                    let whens = candidate_when_clauses(candidates, |idx| {
                        format!("{{'c': {slot}::BIGINT, 'k': {idx}.0::DOUBLE, 's': NULL::VARCHAR}}")
                    });
                    format!(
                        "CASE WHEN {col_sql} IS NULL THEN NULL ELSE CASE CAST({col_sql} AS VARCHAR) {whens} ELSE NULL END END"
                    )
                }
                (
                    FollowUpKind::TopValues {
                        candidates,
                        exact_distinct: true,
                    },
                    _,
                ) => {
                    let whens =
                        candidate_when_clauses(candidates, |idx| format!("{idx}.0::DOUBLE"));
                    format!(
                        "CASE WHEN {col_sql} IS NULL THEN NULL ELSE \
                         {{'c': {slot}::BIGINT, 'k': CASE CAST({col_sql} AS VARCHAR) {whens} ELSE -1.0::DOUBLE END, \
                         's': CAST({col_sql} AS VARCHAR)}} END"
                    )
                }
                (FollowUpKind::ExactDistinctOnly { is_blob }, _) => {
                    let text = if *is_blob {
                        format!("hex({col_sql})")
                    } else {
                        format!("CAST({col_sql} AS VARCHAR)")
                    };
                    format!(
                        "CASE WHEN {col_sql} IS NULL THEN NULL ELSE \
                         {{'c': {slot}::BIGINT, 'k': -1.0::DOUBLE, 's': {text}}} END"
                    )
                }
            };
            entries.push(entry);
        }

        let sql = if has_distinct {
            format!(
                "SELECT c, k, CAST(sum(n) AS BIGINT) AS n, CAST(count(*) AS BIGINT) AS d \
                 FROM (\
                     SELECT CAST(u.c AS BIGINT) AS c, CAST(u.k AS DOUBLE) AS k, u.s AS s, count(*) AS n \
                     FROM (SELECT unnest([{}]) AS u FROM \"{src}\") \
                     WHERE u IS NOT NULL GROUP BY 1, 2, 3\
                 ) \
                 GROUP BY 1, 2 ORDER BY 1, 2",
                entries.join(", ")
            )
        } else {
            format!(
                "SELECT CAST(u.c AS BIGINT) AS c, CAST(u.k AS DOUBLE) AS k, \
                 CAST(count(*) AS BIGINT) AS n \
                 FROM (SELECT unnest([{}]) AS u FROM \"{src}\") \
                 WHERE u IS NOT NULL GROUP BY 1, 2 ORDER BY 1, 2",
                entries.join(", ")
            )
        };
        Some((sql, has_distinct))
    }
}

/// **What the profile pass reads through**: a connection, and what labels its
/// columns.
///
/// A session profiles its own views through one, and a preview profiles the
/// last table of a chain on its own connection through another
/// ([`crate::preview::preview_profile_stoppable`]), so the two passes are one
/// pass and cannot drift apart in what they measure.
pub(crate) struct Profiler<'a> {
    conn: &'a Connection,
    /// The session whose scan tally counts each statement, when the pass is a
    /// session's.
    session: Option<&'a Session>,
    /// What asks each column what it means. `None` leaves a column at
    /// [`SemanticType::NotAsked`].
    type_source: Option<&'a dyn TypeSource>,
    /// Columns labelled without asking the type source.
    given_labels: Option<&'a BTreeMap<String, String>>,
}

impl<'a> Profiler<'a> {
    /// A pass over `conn` that labels nothing and counts nothing.
    pub(crate) fn plain(conn: &'a Connection) -> Self {
        Self {
            conn,
            session: None,
            type_source: None,
            given_labels: None,
        }
    }

    /// Run a read-only query, charged to the session's tally when the pass is
    /// a session's.
    fn query(&self, sql: &str) -> Result<Vec<RecordBatch>, duckdb::Error> {
        if let Some(session) = self.session {
            return session.query_arrow_raw(sql);
        }
        let mut stmt = self.conn.prepare(sql)?;
        let arrow = stmt.query_arrow(duckdb::params![])?;
        Ok(arrow.collect())
    }

    /// Re-bin one numeric column of `table` into [`profile::DISPLAY_BINS`]
    /// equal-width transformed-space buckets (`Log` or `Symlog`), optionally
    /// filtered by a read-only `where_sql` condition.
    pub(crate) fn rebin_numeric_column(
        &self,
        table: &str,
        column: &str,
        where_sql: Option<&str>,
        scale: RebinScale,
    ) -> Result<NumericRebin, String> {
        self.rebin_numeric_path(table, column, &[], where_sql, scale)
    }

    /// Re-bin one numeric column or struct leaf field (`struct_path`) of
    /// `table` into [`profile::DISPLAY_BINS`] equal-width transformed-space
    /// buckets (`Log` or `Symlog`), optionally filtered by a read-only
    /// `where_sql` condition.
    pub(crate) fn rebin_numeric_path(
        &self,
        table: &str,
        column: &str,
        struct_path: &[String],
        where_sql: Option<&str>,
        scale: RebinScale,
    ) -> Result<NumericRebin, String> {
        let where_clause = match where_sql.map(str::trim).filter(|s| !s.is_empty()) {
            Some(cond) => {
                crate::gate_condition(cond).map_err(|e| e.to_string())?;
                format!(" WHERE ({cond}\n)")
            }
            None => String::new(),
        };
        let src = escape_ident(table);
        let col_sql = profile::quote_column_path(column, struct_path);
        let bins_count = profile::DISPLAY_BINS;
        let last = bins_count - 1;
        let (transform_expr, positive_guard, excluded_sql) = match scale {
            RebinScale::Log => (
                "ln(v)",
                " AND v > 0",
                "SELECT CAST(count(*) FILTER (WHERE v IS NOT NULL AND isfinite(v) AND v <= 0) AS BIGINT) AS excluded FROM base",
            ),
            RebinScale::Symlog => (
                "CASE WHEN v = 0 THEN 0.0 ELSE sign(v) * ln(1.0 + abs(v)) END",
                "",
                "SELECT CAST(0 AS BIGINT) AS excluded",
            ),
        };
        let sql = format!(
            "WITH base AS (\
                 SELECT CAST({col_sql} AS DOUBLE) AS v FROM \"{src}\"{where_clause}\
             ), valid AS (\
                 SELECT CAST({transform_expr} AS DOUBLE) AS t FROM base \
                 WHERE v IS NOT NULL AND isfinite(v){positive_guard}\
             ), bounds AS (\
                 SELECT CAST(min(t) AS DOUBLE) AS t_min, \
                        CAST(max(t) AS DOUBLE) AS t_max, \
                        CAST(count(*) AS BIGINT) AS included \
                 FROM valid\
             ), excluded AS ({excluded_sql}), binned AS (\
                 SELECT CAST(coalesce(least(greatest(\
                     floor((valid.t - bounds.t_min) / nullif(bounds.t_max - bounds.t_min, 0.0) * {bins_count}), \
                     0), {last}), 0) AS BIGINT) AS b, \
                 CAST(count(*) AS BIGINT) AS n \
                 FROM valid, bounds GROUP BY 1\
             ) \
             SELECT bounds.t_min, bounds.t_max, bounds.included, excluded.excluded, binned.b, binned.n \
             FROM bounds CROSS JOIN excluded LEFT JOIN binned ON true ORDER BY binned.b"
        );
        let batches = self.query(&sql).map_err(|e| e.to_string())?;

        use duckdb::arrow::array::{Array, Float64Array, Int64Array};
        let mut t_min: Option<f64> = None;
        let mut t_max: Option<f64> = None;
        let mut included: u64 = 0;
        let mut excluded_non_positive: u64 = 0;
        let mut bins = [0u64; profile::DISPLAY_BINS];

        for batch in &batches {
            if batch.num_rows() == 0 {
                continue;
            }
            let min_col = batch.column(0).as_any().downcast_ref::<Float64Array>();
            let max_col = batch.column(1).as_any().downcast_ref::<Float64Array>();
            let inc_col = batch.column(2).as_any().downcast_ref::<Int64Array>();
            let exc_col = batch.column(3).as_any().downcast_ref::<Int64Array>();
            let bin_col = batch.column(4).as_any().downcast_ref::<Int64Array>();
            let cnt_col = batch.column(5).as_any().downcast_ref::<Int64Array>();
            if t_min.is_none() {
                if let Some(a) = min_col.filter(|a| !a.is_null(0)) {
                    t_min = Some(a.value(0));
                }
                if let Some(a) = max_col.filter(|a| !a.is_null(0)) {
                    t_max = Some(a.value(0));
                }
                if let Some(a) = inc_col.filter(|a| !a.is_null(0)) {
                    included = a.value(0).max(0) as u64;
                }
                if let Some(a) = exc_col.filter(|a| !a.is_null(0)) {
                    excluded_non_positive = a.value(0).max(0) as u64;
                }
            }
            if let (Some(bin_col), Some(cnt_col)) = (bin_col, cnt_col) {
                for row in 0..batch.num_rows() {
                    if bin_col.is_null(row) || cnt_col.is_null(row) {
                        continue;
                    }
                    let Ok(at) = usize::try_from(bin_col.value(row)) else {
                        continue;
                    };
                    if let Some(slot) = bins.get_mut(at) {
                        *slot = slot.saturating_add(cnt_col.value(row).max(0) as u64);
                    }
                }
            }
        }

        let (t_min, t_max, edges) = match (included > 0, t_min, t_max) {
            (true, Some(lo), Some(hi)) if lo.is_finite() && hi.is_finite() => {
                let mut edges = [0.0f64; profile::DISPLAY_BINS + 1];
                let span = hi - lo;
                for (i, edge) in edges.iter_mut().enumerate() {
                    let frac = i as f64 / profile::DISPLAY_BINS as f64;
                    *edge = scale.inverse(lo + span * frac);
                }
                (lo, hi, edges)
            }
            _ => (0.0, 0.0, [0.0f64; profile::DISPLAY_BINS + 1]),
        };

        Ok(NumericRebin {
            scale,
            edges,
            bins,
            included,
            excluded_non_positive,
            t_min,
            t_max,
        })
    }

    /// The profiles of the columns of `name`, in DESCRIBE order: the pass
    /// [`Session::profile_sources`] runs for one source.
    pub(crate) fn profile_table(&self, name: &str) -> ProfileOutcome {
        let columns = match self.describe_columns(name) {
            Ok(c) => c,
            Err(e) => return ProfileOutcome::Failed(e),
        };
        let has_user_rowid = columns
            .iter()
            .any(|(column, _)| column.eq_ignore_ascii_case("rowid"));
        match self.profile_described(name, &columns, &columns, &[], has_user_rowid) {
            Ok((outcome, _)) => outcome,
            Err(e) => ProfileOutcome::Failed(e),
        }
    }

    /// Split `items` into balanced chunks of at most `max_per_chunk` elements
    /// so wide tables avoid a narrow trailing chunk (for example 65 columns
    /// splits 33 + 32 rather than 64 + 1; covered by
    /// `wide_view_and_narrow_subset_avoid_spurious_reservoir_fallback`).
    fn balanced_chunks<T>(items: &[T], max_per_chunk: usize) -> Vec<&[T]> {
        if items.is_empty() {
            return Vec::new();
        }
        let chunk_count = items.len().div_ceil(max_per_chunk);
        let base = items.len() / chunk_count;
        let remainder = items.len() % chunk_count;
        let mut chunks = Vec::with_capacity(chunk_count);
        let mut start = 0;
        for idx in 0..chunk_count {
            let len = base + usize::from(idx < remainder);
            chunks.push(&items[start..start + len]);
            start += len;
        }
        chunks
    }

    /// The aggregate pass over `columns` of `name` with `extra` riding it, then
    /// the unified follow-up pass for numeric distributions, temporal 24-bin
    /// histograms, exact top-10 categorical counts, and exact distinct re-checks.
    ///
    /// Named `STRUCT(...)` columns also have their leaf fields profiled in the
    /// same aggregate and follow-up passes and attached under
    /// [`ColumnProfile::struct_fields`], keeping the scan count within
    /// [`profile::SCANS_PER_SOURCE`].
    fn profile_described(
        &self,
        name: &str,
        columns: &[(String, String)],
        all_columns: &[(String, String)],
        extra: &[String],
        has_user_rowid: bool,
    ) -> Result<(ProfileOutcome, Vec<Option<String>>), String> {
        let mut targets: Vec<ProfileTarget> = Vec::with_capacity(columns.len());
        let mut top_level_indices: Vec<usize> = Vec::with_capacity(columns.len());
        for (col, ty) in columns {
            let parent_pos = top_level_indices.len();
            top_level_indices.push(targets.len());
            targets.push(ProfileTarget {
                display_name: col.clone(),
                sql_path: Vec::new(),
                type_name: ty.clone(),
                parent_index: None,
            });
            for (leaf_name, leaf_path, leaf_ty) in profile::collect_struct_leaves(col, ty) {
                targets.push(ProfileTarget {
                    display_name: leaf_name,
                    sql_path: leaf_path,
                    type_name: leaf_ty,
                    parent_index: Some(parent_pos),
                });
            }
        }

        // Bound per-statement column count so very wide tables avoid recursive
        // SQL parser/binder stack pressure in DuckDB while small tables still
        // execute as one aggregate pass and one follow-up pass.
        const PROFILE_CHUNK_COLUMNS: usize = 64;
        let (mut outcome, extras, aux) = if targets.len() <= PROFILE_CHUNK_COLUMNS {
            let pass = self.aggregate_source(name, &targets, all_columns, extra, has_user_rowid)?;
            (pass.outcome, pass.extras, pass.aux)
        } else {
            let mut combined = Vec::with_capacity(targets.len());
            let mut combined_aux = Vec::with_capacity(targets.len());
            let mut row_count = 0;
            let mut extras_out = Vec::new();
            for (chunk_idx, chunk) in Self::balanced_chunks(&targets, PROFILE_CHUNK_COLUMNS)
                .into_iter()
                .enumerate()
            {
                let chunk_extra = if chunk_idx == 0 { extra } else { &[] };
                let pass =
                    self.aggregate_source(name, chunk, all_columns, chunk_extra, has_user_rowid)?;
                match pass.outcome {
                    ProfileOutcome::Profiled {
                        row_count: rc,
                        columns: cols,
                    } => {
                        if chunk_idx == 0 {
                            row_count = rc;
                            extras_out = pass.extras;
                        }
                        combined.extend(cols);
                        combined_aux.extend(pass.aux);
                    }
                    other => return Ok((other, pass.extras)),
                }
            }
            (
                ProfileOutcome::Profiled {
                    row_count,
                    columns: combined,
                },
                extras_out,
                combined_aux,
            )
        };
        // The follow-up pass: at most one entry per target covering numeric
        // distributions, temporal 24-bin histograms, Pass-3 exact counts for
        // Pass-2 top-10 categorical candidates, and exact distinct re-checks
        // for low-cardinality non-numeric columns. Packed into one streaming
        // statement per 64-column chunk so any <= 64-target table stays within
        // `SCANS_PER_SOURCE = 3`.
        if let ProfileOutcome::Profiled { row_count, columns } = &mut outcome {
            let follow_ups = follow_up_asks(columns, &aux);
            for chunk in follow_ups.chunks(PROFILE_CHUNK_COLUMNS) {
                let Some((sql, has_distinct)) = Session::follow_up_sql(name, chunk) else {
                    continue;
                };
                let batches = self.query(&sql).map_err(|e| e.to_string())?;
                let results = read_follow_up(&batches, chunk, has_distinct);
                for (ask, result) in chunk.iter().zip(results) {
                    let col = &mut columns[ask.at];
                    match result {
                        FollowUpResult::Numeric(dist) => {
                            if let Some(moments) = col.moments.as_mut() {
                                moments.distribution = dist;
                            }
                        }
                        FollowUpResult::Temporal {
                            distribution,
                            exact_distinct,
                        } => {
                            if let Some(temporal) = col.temporal.as_mut() {
                                temporal.distribution = Some(distribution);
                            }
                            if let Some(exact) = exact_distinct {
                                col.distinct = exact.min(col.non_null).min(*row_count);
                                col.distinct_approximate = false;
                            }
                        }
                        FollowUpResult::TopValues {
                            mut top_values,
                            exact_distinct,
                        } => {
                            top_values.retain(|tv| tv.count > 0);
                            top_values.sort_by(|a, b| {
                                b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value))
                            });
                            top_values.truncate(10);
                            col.top = top_values.first().map(|tv| tv.value.clone());
                            col.top_values = top_values;
                            if let Some(exact) = exact_distinct {
                                col.distinct = exact.min(col.non_null).min(*row_count);
                                col.distinct_approximate = false;
                            }
                        }
                        FollowUpResult::ExactDistinct(exact_distinct) => {
                            if let Some(exact) = exact_distinct {
                                col.distinct = exact.min(col.non_null).min(*row_count);
                                col.distinct_approximate = false;
                            }
                        }
                    }
                }
            }
            // Fold each struct leaf profile back into its parent `STRUCT`
            // column's `struct_fields`, keeping `columns` 1-to-1 with DESCRIBE.
            let flat = std::mem::take(columns);
            let mut top_level: Vec<ColumnProfile> = Vec::with_capacity(top_level_indices.len());
            for (profile, target) in flat.into_iter().zip(targets.iter()) {
                match target.parent_index {
                    None => top_level.push(profile),
                    Some(parent) => {
                        if let Some(owner) = top_level.get_mut(parent) {
                            owner.struct_fields.push(profile);
                        }
                    }
                }
            }
            *columns = top_level;
        }
        Ok((outcome, extras))
    }

    /// The view's `(column_name, column_type)` pairs from DESCRIBE, internal
    /// `__bf_*` columns filtered out.
    fn describe_columns(&self, name: &str) -> Result<Vec<(String, String)>, String> {
        let sql = format!("DESCRIBE \"{}\"", escape_ident(name));
        let batches = self.query(&sql).map_err(|e| e.to_string())?;
        let mut columns = Vec::new();
        for batch in &batches {
            // DESCRIBE's schema is fixed: column_name, column_type, null, ...
            let names = batch
                .column(0)
                .as_any()
                .downcast_ref::<duckdb::arrow::array::StringArray>();
            let types = batch
                .column(1)
                .as_any()
                .downcast_ref::<duckdb::arrow::array::StringArray>();
            if let (Some(names), Some(types)) = (names, types) {
                for row in 0..batch.num_rows() {
                    let col = names.value(row);
                    if profile::is_internal_column(col) {
                        continue;
                    }
                    columns.push((col.to_string(), types.value(row).to_string()));
                }
            }
        }
        Ok(columns)
    }

    /// One aggregate SELECT over the view: `count(*)` plus, per column,
    /// non-null count + distinct count (exact `count(DISTINCT)` inside moments
    /// for numeric columns; `approx_count_distinct` for non-numeric columns,
    /// refined in the follow-up pass when at or below
    /// [`profile::EXACT_DISTINCT_CEILING`]) (+ min/max for gated types).
    /// Every count is cast to BIGINT and every bound to VARCHAR so the result
    /// is uniformly `Int64`/`Utf8` to read.
    fn aggregate_source(
        &self,
        name: &str,
        targets: &[ProfileTarget],
        all_columns: &[(String, String)],
        extra: &[String],
        has_user_rowid: bool,
    ) -> Result<AggregatePass, String> {
        let mut selects: Vec<String> = vec!["CAST(count(*) AS BIGINT)".to_string()];
        // Per target: whether it contributed min/max cells, and what the type
        // source asked for. Both drive the read back below, which walks the
        // one result row by position.
        let mut gated: Vec<bool> = Vec::with_capacity(targets.len());
        // Per target: whether it contributed the moment cells below.
        let mut momented: Vec<bool> = Vec::with_capacity(targets.len());
        // Per target: whether it contributed the temporal quantile cell, and
        // whether it contributed the most-frequent-value cell.
        let mut dated: Vec<bool> = Vec::with_capacity(targets.len());
        let mut topped: Vec<bool> = Vec::with_capacity(targets.len());
        // Per target: whether it contributed the example value cell.
        let mut sampled: Vec<bool> = Vec::with_capacity(targets.len());
        // `Ok(())` — this target contributed a typing cell to the SELECT.
        // `Err(reason)` — the type source declined it, or there is none.
        let mut typed: Vec<Result<(), SemanticType>> = Vec::with_capacity(targets.len());
        for target in targets {
            let col_sql = target.sql_expr();
            let ty = target.type_name.as_str();
            let m = profile::is_moment_type(ty);
            selects.push(format!("CAST(count({col_sql}) AS BIGINT)"));
            if !m {
                selects.push(format!("CAST(approx_count_distinct({col_sql}) AS BIGINT)"));
            }
            let g = profile::is_min_max_type(ty);
            if g {
                selects.push(format!("CAST(min({col_sql}) AS VARCHAR)"));
                selects.push(format!("CAST(max({col_sql}) AS VARCHAR)"));
            }
            gated.push(g);
            // The moments ride the same pass for the reason the semantic term
            // does: a handful more accumulators over rows already being
            // scanned. The five quantiles are one term, so the column's values
            // are buffered once for all of them, and arrive as one text cell
            // joined by `|`. `count(DISTINCT ...)` here is the exact distinct
            // count carried into both `ColumnProfile::distinct` and
            // `ColumnMoments::distinct`. Skewness is only asked of the values
            // it can take: DuckDB raises an error, failing the whole profile,
            // for a NaN, an infinity, or a magnitude past about 1e102.
            if m {
                selects.push(format!("CAST(avg({col_sql}) AS DOUBLE)"));
                selects.push(format!(
                    "array_to_string(CAST(quantile_cont({col_sql}, [0.05, 0.25, 0.5, 0.75, 0.95]) AS DOUBLE[]), '|')"
                ));
                selects.push(format!("CAST(stddev_samp({col_sql}) AS DOUBLE)"));
                selects.push(format!("CAST(count(DISTINCT {col_sql}) AS BIGINT)"));
                selects.push(format!("CAST(min({col_sql}) AS DOUBLE)"));
                selects.push(format!("CAST(max({col_sql}) AS DOUBLE)"));
                selects.push(format!(
                    "CAST(skewness(CAST({col_sql} AS DOUBLE)) FILTER (WHERE isfinite(CAST({col_sql} AS DOUBLE)) AND abs(CAST({col_sql} AS DOUBLE)) < 1e100) AS DOUBLE)"
                ));
            }
            momented.push(m);
            // A date has bounds but no mean, so its receipt is the values the
            // quantiles land on, one VARCHAR cell holding all five, joined by
            // `|`, plus finite epoch-microsecond min/max for Pass-3 bucketing.
            let d = g && !m;
            if d {
                selects.push(format!(
                    "array_to_string(CAST(quantile_disc({col_sql}, [0.05, 0.25, 0.5, 0.75, 0.95]) AS VARCHAR[]), '|')"
                ));
                let us = temporal_us_expr(&col_sql, ty);
                selects.push(format!("CAST(min({us}) AS BIGINT)"));
                selects.push(format!("CAST(max({us}) AS BIGINT)"));
            }
            dated.push(d);
            // Candidate top-10 frequent values, by `approx_top_k` rather than
            // `mode` or a full per-value count: bounded memory however many
            // distinct values the column has. Returning the full `VARCHAR[]`
            // list (read directly as an Arrow `ListArray`) preserves special
            // characters losslessly; Pass 3 counts each candidate exactly.
            let t = profile::is_top_type(ty);
            if t {
                selects.push(format!("CAST(approx_top_k({col_sql}, 10) AS VARCHAR[])"));
            }
            topped.push(t);
            // One value from the column, for the Columns tab to show in place
            // of a row's picture. `any_value` keeps the first non-null value the
            // scan reaches, one value of state whatever the column holds. It
            // is asked of the types the bounds and the most frequent value
            // are, which are the ones whose text cast cannot fail: a BLOB
            // that is not UTF-8 would fail the whole pass.
            let e = g || t;
            if e {
                selects.push(format!("CAST(any_value({col_sql}) AS VARCHAR)"));
            }
            sampled.push(e);
            // The semantic pass rides HERE, in the aggregate that is already
            // being issued, rather than in a second scan beside it: the type
            // source's aggregate expression collects a deterministic sample or
            // verdict on the same single pass over the rows.
            // A label already settled is not asked again, so no typing term
            // is issued for its column.
            let given = self
                .given_labels
                .and_then(|labels| labels.get(&target.display_name))
                .map(|label| SemanticType::Labelled {
                    label: label.clone(),
                    confidence: 1.0,
                    check: ValueCheck::Given,
                });
            typed.push(match (given, self.type_source) {
                (Some(given), _) => Err(given),
                (None, None) => Err(SemanticType::NotAsked),
                (None, Some(src)) => {
                    let expr = if target.sql_path.is_empty() {
                        src.typing_expr(&target.display_name, ty)
                    } else {
                        src.typing_expr_for_path(target.header_hint(), &col_sql, ty)
                    };
                    match expr {
                        Ok(expr) => {
                            selects.push(expr);
                            Ok(())
                        }
                        Err(reason) => Err(SemanticType::Unanswered { reason }),
                    }
                }
            });
        }
        selects.extend(extra.iter().map(|e| format!("CAST(({e}) AS VARCHAR)")));
        let needs_sample_key = self.type_source.is_some_and(TypeSource::needs_sample_key)
            && typed.iter().any(Result::is_ok);
        let source_ident = escape_ident(name);
        let (from_clause, row_position_keyed) = if needs_sample_key {
            let chunk_hash_from = || {
                // Full-table chunks of wide sources are balanced to 32..=64
                // columns so each chunk hashes only its own columns and keeps
                // Parquet column pruning intact. Narrow subset requests
                // (`profile_columns_with` on fewer than 32 columns) pad with
                // leading columns from `all_columns` up to 64 columns in
                // DESCRIBE order so a single low-cardinality requested column
                // does not collapse keys across distinct rows.
                const HASH_COLUMN_CAP: usize = 64;
                const NARROW_SUBSET_THRESHOLD: usize = HASH_COLUMN_CAP / 2;
                let mut chunk_top: Vec<&str> = Vec::new();
                for target in targets {
                    let root = target
                        .sql_path
                        .first()
                        .map_or(target.display_name.as_str(), String::as_str);
                    if !chunk_top.contains(&root) {
                        chunk_top.push(root);
                    }
                }
                let hash_cols: Vec<&str> = if chunk_top.len() < NARROW_SUBSET_THRESHOLD
                    && all_columns.len() > chunk_top.len()
                {
                    let mut extra_budget = HASH_COLUMN_CAP.saturating_sub(chunk_top.len());
                    all_columns
                        .iter()
                        .filter_map(|(col, _)| {
                            if chunk_top.contains(&col.as_str()) {
                                Some(col.as_str())
                            } else if extra_budget > 0 {
                                extra_budget -= 1;
                                Some(col.as_str())
                            } else {
                                None
                            }
                        })
                        .collect()
                } else {
                    chunk_top
                };
                (
                    format!(
                        "(SELECT *, {} FROM \"{source_ident}\")",
                        crate::semantic::sample_row_hash_key_sql(&hash_cols)
                    ),
                    false,
                )
            };
            if !has_user_rowid {
                if let Some(backing) = self.session.and_then(|s| s.plain_materialised_table(name)) {
                    let backing_ident = escape_ident(&backing);
                    (
                        format!(
                            "(SELECT *, {} FROM \"{backing_ident}\")",
                            crate::semantic::sample_rowid_key_sql()
                        ),
                        true,
                    )
                } else if is_base_table(self.conn, name) {
                    (
                        format!(
                            "(SELECT *, {} FROM \"{source_ident}\")",
                            crate::semantic::sample_rowid_key_sql()
                        ),
                        true,
                    )
                } else {
                    chunk_hash_from()
                }
            } else {
                // A user column named `rowid` hides DuckDB's `rowid`
                // pseudocolumn, so fall back to hashing this chunk's columns.
                chunk_hash_from()
            }
        } else {
            (format!("\"{source_ident}\""), false)
        };
        let sql = format!("SELECT {} FROM {from_clause}", selects.join(", "));
        let batches = self.query(&sql).map_err(|e| e.to_string())?;
        let batch = batches
            .into_iter()
            .find(|b| b.num_rows() > 0)
            .ok_or_else(|| "aggregate returned no rows".to_string())?;

        let row_count = profile::read_count(&batch, 0);
        let mut out = Vec::with_capacity(targets.len());
        let mut aux = Vec::with_capacity(targets.len());
        let mut idx = 1usize;
        for (((((((target, &g), &m), &d), &t), &e), asked), ()) in targets
            .iter()
            .zip(gated.iter())
            .zip(momented.iter())
            .zip(dated.iter())
            .zip(topped.iter())
            .zip(sampled.iter())
            .zip(typed)
            .zip(std::iter::repeat(()))
        {
            let col = &target.display_name;
            let ty = &target.type_name;
            let non_null = profile::read_count(&batch, idx);
            idx += 1;
            let distinct_cap = non_null.min(row_count);
            let mut distinct_approximate = false;
            let mut distinct = if m {
                0
            } else {
                let est = profile::read_count(&batch, idx);
                idx += 1;
                if non_null <= 1 {
                    distinct_cap
                } else {
                    distinct_approximate = true;
                    est.min(distinct_cap)
                }
            };
            let (min, max) = if g {
                let min = profile::read_text(&batch, idx);
                idx += 1;
                let max = profile::read_text(&batch, idx);
                idx += 1;
                (min, max)
            } else {
                (None, None)
            };
            let moments = if m {
                let mean = profile::read_double(&batch, idx);
                let quantiles: Vec<Option<f64>> = profile::read_text(&batch, idx + 1)
                    .map(|cell| cell.split('|').map(|v| v.parse::<f64>().ok()).collect())
                    .unwrap_or_default();
                let at = |i: usize| quantiles.get(i).copied().flatten();
                let (p5, lower_quartile, median, upper_quartile, p95) =
                    (at(0), at(1), at(2), at(3), at(4));
                let sd = profile::read_double(&batch, idx + 2);
                let exact_distinct = profile::read_count(&batch, idx + 3).min(distinct_cap);
                distinct = exact_distinct;
                distinct_approximate = false;
                let lo = profile::read_double(&batch, idx + 4);
                let hi = profile::read_double(&batch, idx + 5);
                // Skewness over only the finite values, and never a
                // non-finite answer a band would have to print.
                let skew = profile::read_double(&batch, idx + 6).filter(|v| v.is_finite());
                idx += 7;
                // An all-null column answers NULL to every one of them, and a
                // band that printed `mean 0` over it would be inventing a
                // number. The absence is the honest answer.
                match (mean, median, lo, hi) {
                    (Some(mean), Some(median), Some(min), Some(max)) => Some(ColumnMoments {
                        mean,
                        median,
                        upper_quartile,
                        p5,
                        lower_quartile,
                        p95,
                        skew,
                        sd,
                        distinct: exact_distinct,
                        min,
                        max,
                        // Filled by the follow-up pass in `profile_described`,
                        // which needs the exact distinct count above to know
                        // which shape to ask for.
                        distribution: profile::Distribution::Bins(Vec::new()),
                    }),
                    _ => None,
                }
            } else {
                None
            };
            let mut temporal_us_bounds: Option<(i64, i64)> = None;
            let temporal = if d {
                let cell = profile::read_text(&batch, idx);
                let min_us = profile::read_i64(&batch, idx + 1);
                let max_us = profile::read_i64(&batch, idx + 2);
                idx += 3;
                let us_bounds = match (min_us, max_us) {
                    (Some(lo), Some(hi)) => Some((lo, hi)),
                    _ => None,
                };
                let parts: Vec<&str> = cell.as_deref().unwrap_or("").split('|').collect();
                match parts[..] {
                    [p5, p25, median, p75, p95] => {
                        // A constant finite temporal column (min_us == max_us and
                        // identical rendered min/max) already has its exact
                        // 24-bin distribution and exact distinct count of 1.
                        let constant_dist = match us_bounds {
                            Some((lo, hi))
                                if lo == hi && non_null > 0 && min.is_some() && min == max =>
                            {
                                distinct = 1;
                                distinct_approximate = false;
                                let mut bins = [0u64; profile::DISPLAY_BINS];
                                bins[0] = non_null;
                                Some(TemporalDistribution {
                                    min_us: lo,
                                    max_us: hi,
                                    bins,
                                })
                            }
                            other => {
                                temporal_us_bounds = other;
                                None
                            }
                        };
                        Some(profile::TemporalQuantiles {
                            p5: p5.to_string(),
                            p25: p25.to_string(),
                            median: median.to_string(),
                            p75: p75.to_string(),
                            p95: p95.to_string(),
                            distribution: constant_dist,
                        })
                    }
                    _ => None,
                }
            } else {
                None
            };
            let (top, top_values, top_candidates) = if t {
                let candidates = profile::read_text_list(&batch, idx);
                idx += 1;
                if non_null == 0 {
                    (None, Vec::new(), Vec::new())
                } else if non_null == 1 {
                    match candidates.into_iter().next() {
                        Some(value) => (
                            Some(value.clone()),
                            vec![TopValue { value, count: 1 }],
                            Vec::new(),
                        ),
                        None => (None, Vec::new(), Vec::new()),
                    }
                } else {
                    let top = candidates.first().cloned();
                    (top, Vec::new(), candidates)
                }
            } else {
                (None, Vec::new(), Vec::new())
            };
            let example = if e {
                let cell = profile::read_text(&batch, idx);
                idx += 1;
                cell
            } else {
                None
            };
            let semantic = match (asked, self.type_source) {
                (Err(answer), _) => answer,
                (Ok(()), None) => SemanticType::NotAsked,
                (Ok(()), Some(src)) => {
                    let cell = batch.column(idx).clone();
                    idx += 1;
                    let ctx = TypingContext {
                        row_position_keyed,
                        distinct_estimate: distinct,
                    };
                    if target.sql_path.is_empty() {
                        src.read_and_check_with_context(
                            self.conn,
                            name,
                            col,
                            ty,
                            cell.as_ref(),
                            0,
                            ctx,
                        )
                    } else {
                        src.read_and_check_for_path(
                            self.conn,
                            name,
                            target.header_hint(),
                            &target.sql_expr(),
                            ty,
                            cell.as_ref(),
                            0,
                            ctx,
                        )
                    }
                }
            };
            out.push(ColumnProfile {
                name: col.clone(),
                type_name: ty.clone(),
                non_null,
                nulls: row_count.saturating_sub(non_null),
                distinct,
                distinct_approximate,
                min,
                max,
                semantic,
                moments,
                temporal,
                top,
                top_values,
                example,
                struct_path: target.sql_path.clone(),
                struct_fields: Vec::new(),
            });
            aux.push(PassTwoAux {
                top_candidates,
                temporal_us_bounds,
            });
        }
        let extras = (idx..idx + extra.len())
            .map(|at| profile::read_text(&batch, at))
            .collect();
        Ok(AggregatePass {
            outcome: ProfileOutcome::Profiled {
                row_count,
                columns: out,
            },
            extras,
            aux,
        })
    }
}

/// One column or struct leaf field profiled inside Pass 2 and Pass 3.
struct ProfileTarget {
    display_name: String,
    sql_path: Vec<String>,
    type_name: String,
    /// Index of the owning top-level `STRUCT` column in `top_level_indices`,
    /// or `None` for a top-level column.
    parent_index: Option<usize>,
}

impl ProfileTarget {
    fn sql_expr(&self) -> String {
        profile::quote_column_path(&self.display_name, &self.sql_path)
    }

    /// Header name handed to semantic typing: the leaf field's own name
    /// (`"name"` for `"category"."name"`) so FineType's header hint sees the
    /// field rather than the dotted prefix.
    fn header_hint(&self) -> &str {
        self.sql_path
            .last()
            .map_or(self.display_name.as_str(), String::as_str)
    }
}

/// Whether `name` resolves unambiguously to a non-internal base table (which
/// exposes DuckDB's built-in `rowid` column) rather than a view.
fn is_base_table(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM duckdb_views() WHERE view_name = ? AND NOT internal) \
         AND EXISTS (SELECT 1 FROM duckdb_tables() WHERE table_name = ? AND NOT internal)",
        duckdb::params![name, name],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

/// Output of the Pass-2 aggregate scan over one chunk of columns.
struct AggregatePass {
    outcome: ProfileOutcome,
    extras: Vec<Option<String>>,
    aux: Vec<PassTwoAux>,
}

/// Per-column Pass-2 metadata consumed by Pass 3 and discarded once profiling
/// finishes.
struct PassTwoAux {
    /// Deduplicated Pass-2 `approx_top_k("col", 10)` candidates awaiting exact
    /// Pass-3 counts.
    top_candidates: Vec<String>,
    /// Finite epoch-microsecond `(min_us, max_us)` bounds for a temporal column
    /// needing Pass-3 24-bin bucketing.
    temporal_us_bounds: Option<(i64, i64)>,
}

/// Encode `s` as a DuckDB SQL string expression matching `s` byte-for-byte.
///
/// DuckDB uses standard conforming strings (backslashes stay literal inside
/// `'...'`), so doubling `'` handles every character except interior NUL
/// bytes, which are reconstructed with `chr(0)` so SQL preparation succeeds.
fn sql_string_literal(s: &str) -> String {
    if !s.contains('\0') {
        return format!("'{}'", s.replace('\'', "''"));
    }
    let parts: Vec<String> = s
        .split('\0')
        .map(|part| format!("'{}'", part.replace('\'', "''")))
        .collect();
    format!("concat({})", parts.join(", chr(0), "))
}

/// Build `WHEN <literal> THEN <then_expr(idx)>` clauses for a list of
/// deduplicated Pass-2 candidate strings.
fn candidate_when_clauses(candidates: &[String], then_expr: impl Fn(usize) -> String) -> String {
    candidates
        .iter()
        .enumerate()
        .map(|(idx, cand)| format!("WHEN {} THEN {}", sql_string_literal(cand), then_expr(idx)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// DuckDB SQL expression yielding signed BIGINT microseconds for a temporal
/// column or struct field expression, returning `NULL` for SQL `NULL`,
/// infinite dates/timestamps, or extreme dates outside `i64` microsecond range.
fn temporal_us_expr(col_sql: &str, duckdb_type: &str) -> String {
    let upper = duckdb_type.trim().to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or(&upper).trim();
    if base.starts_with("TIME") && !base.starts_with("TIMESTAMP") {
        format!("date_diff('microsecond', TIME '00:00:00', CAST({col_sql} AS TIME))")
    } else {
        format!("CASE WHEN isfinite({col_sql}) THEN try(epoch_us({col_sql})) END")
    }
}

/// DuckDB SQL expression mapping a temporal column's finite microsecond value
/// into `0.0..=23.0` (`DISPLAY_BINS` equal-width buckets) using exact 128-bit
/// `HUGEINT` integer division (`//`) so large epoch timestamps lose no
/// precision.
fn temporal_bin_key(col_sql: &str, duckdb_type: &str, min_us: i64, max_us: i64) -> String {
    let us = temporal_us_expr(col_sql, duckdb_type);
    let span = i128::from(max_us) - i128::from(min_us);
    if span <= 0 {
        format!("CASE WHEN {us} IS NULL THEN NULL ELSE 0.0::DOUBLE END")
    } else {
        let bins = profile::DISPLAY_BINS;
        let last = bins - 1;
        format!(
            "CASE WHEN {us} IS NULL THEN NULL ELSE CAST(least(greatest(\
             ((CAST({us} AS HUGEINT) - CAST({min_us} AS HUGEINT)) * {bins}) // CAST({span} AS HUGEINT), \
             0), {last}) AS DOUBLE) END"
        )
    }
}

/// One column's unified Pass-3 work item. Each profiled column emits at most
/// one `FollowUpAsk`, keeping Pass 3 within one statement per 64-column chunk
/// (`wide_empty_and_all_null_tables_profile_cleanly`).
struct FollowUpAsk {
    /// Where the column sits in [`ProfileOutcome::Profiled`]'s `columns`.
    at: usize,
    /// The SQL expression reading the column or struct field (`"col"` or `"cat"."name"`).
    sql_expr: String,
    /// The column's DuckDB type name.
    type_name: String,
    /// What Pass 3 computes for this column.
    kind: FollowUpKind,
}

impl FollowUpAsk {
    fn needs_exact_distinct(&self) -> bool {
        matches!(
            self.kind,
            FollowUpKind::TemporalBins {
                exact_distinct: true,
                ..
            } | FollowUpKind::TopValues {
                exact_distinct: true,
                ..
            } | FollowUpKind::ExactDistinctOnly { .. }
        )
    }
}

/// What Pass 3 computes for a single column inside the unified `unnest` scan.
enum FollowUpKind {
    /// Numeric distribution (per-value counts up to `VALUE_BAR_LIMIT`, else
    /// `BIN_RESOLUTION` equal-width buckets).
    NumericDistribution { min: f64, max: f64, distinct: u64 },
    /// Temporal 24-bin histogram across `[min_us, max_us]`, optionally paired
    /// with an exact distinct re-check on the same entry.
    TemporalBins {
        min_us: i64,
        max_us: i64,
        exact_distinct: bool,
    },
    /// Exact counts for up to 10 Pass-2 candidate strings, optionally paired
    /// with an exact distinct re-check on the same entry.
    TopValues {
        candidates: Vec<String>,
        exact_distinct: bool,
    },
    /// Exact distinct re-check alone (such as BLOB/nested types or an
    /// all-infinite temporal column at or below `EXACT_DISTINCT_CEILING`).
    ExactDistinctOnly { is_blob: bool },
}

/// Decoded Pass-3 result corresponding positionally to one [`FollowUpAsk`].
enum FollowUpResult {
    Numeric(Distribution),
    Temporal {
        distribution: TemporalDistribution,
        exact_distinct: Option<u64>,
    },
    TopValues {
        top_values: Vec<TopValue>,
        exact_distinct: Option<u64>,
    },
    ExactDistinct(Option<u64>),
}

/// Gather at most one [`FollowUpAsk`] per column in profile order.
fn follow_up_asks(columns: &[ColumnProfile], aux: &[PassTwoAux]) -> Vec<FollowUpAsk> {
    columns
        .iter()
        .zip(aux.iter())
        .enumerate()
        .filter_map(|(at, (column, extra))| {
            let kind = if let Some(moments) = column.moments.as_ref() {
                (moments.min.is_finite() && moments.max.is_finite()).then_some(
                    FollowUpKind::NumericDistribution {
                        min: moments.min,
                        max: moments.max,
                        distinct: moments.distinct,
                    },
                )?
            } else {
                let exact_distinct = column.distinct_approximate
                    && column.non_null > 1
                    && column.distinct <= profile::EXACT_DISTINCT_CEILING;
                if let Some((min_us, max_us)) = extra.temporal_us_bounds {
                    FollowUpKind::TemporalBins {
                        min_us,
                        max_us,
                        exact_distinct,
                    }
                } else if !extra.top_candidates.is_empty() {
                    FollowUpKind::TopValues {
                        candidates: extra.top_candidates.clone(),
                        exact_distinct,
                    }
                } else if exact_distinct {
                    let upper = column.type_name.trim().to_ascii_uppercase();
                    let base = upper.split('(').next().unwrap_or(&upper).trim();
                    FollowUpKind::ExactDistinctOnly {
                        is_blob: matches!(base, "BLOB" | "BYTEA"),
                    }
                } else {
                    return None;
                }
            };
            Some(FollowUpAsk {
                at,
                sql_expr: column.sql_expr(),
                type_name: column.type_name.clone(),
                kind,
            })
        })
        .collect()
}

/// Read the unified Pass-3 result batches back into one [`FollowUpResult`] per
/// [`FollowUpAsk`], in the order of `asks`.
fn read_follow_up(
    batches: &[RecordBatch],
    asks: &[FollowUpAsk],
    has_distinct: bool,
) -> Vec<FollowUpResult> {
    use duckdb::arrow::array::{Array, Float64Array, Int64Array};

    let mut out: Vec<FollowUpResult> = asks
        .iter()
        .map(|ask| match &ask.kind {
            FollowUpKind::NumericDistribution { distinct, .. } => {
                if *distinct <= profile::VALUE_BAR_LIMIT {
                    FollowUpResult::Numeric(Distribution::Values(Vec::new()))
                } else {
                    FollowUpResult::Numeric(Distribution::Bins(vec![0u64; profile::BIN_RESOLUTION]))
                }
            }
            FollowUpKind::TemporalBins { min_us, max_us, .. } => FollowUpResult::Temporal {
                distribution: TemporalDistribution {
                    min_us: *min_us,
                    max_us: *max_us,
                    bins: [0u64; profile::DISPLAY_BINS],
                },
                exact_distinct: None,
            },
            FollowUpKind::TopValues { candidates, .. } => FollowUpResult::TopValues {
                top_values: candidates
                    .iter()
                    .map(|value| TopValue {
                        value: value.clone(),
                        count: 0,
                    })
                    .collect(),
                exact_distinct: None,
            },
            FollowUpKind::ExactDistinctOnly { .. } => FollowUpResult::ExactDistinct(None),
        })
        .collect();

    for batch in batches {
        let Some(slots) = batch.column(0).as_any().downcast_ref::<Int64Array>() else {
            continue;
        };
        let Some(keys) = batch.column(1).as_any().downcast_ref::<Float64Array>() else {
            continue;
        };
        let Some(counts) = batch.column(2).as_any().downcast_ref::<Int64Array>() else {
            continue;
        };
        let distincts = if has_distinct {
            batch.column(3).as_any().downcast_ref::<Int64Array>()
        } else {
            None
        };
        for row in 0..batch.num_rows() {
            if slots.is_null(row) || keys.is_null(row) || counts.is_null(row) {
                continue;
            }
            let Ok(slot) = usize::try_from(slots.value(row)) else {
                continue;
            };
            let Some(ask) = asks.get(slot) else {
                continue;
            };
            let Some(entry) = out.get_mut(slot) else {
                continue;
            };
            let key = keys.value(row);
            let count = counts.value(row).max(0) as u64;
            let distinct_part = distincts
                .filter(|d| !d.is_null(row))
                .map(|d| d.value(row).max(0) as u64);

            match entry {
                FollowUpResult::Numeric(Distribution::Values(values)) => {
                    values.push((key, count));
                }
                FollowUpResult::Numeric(Distribution::Bins(bins)) => {
                    let at = key.max(0.0) as usize;
                    if let Some(bin) = bins.get_mut(at) {
                        *bin = bin.saturating_add(count);
                    }
                }
                FollowUpResult::Temporal {
                    distribution,
                    exact_distinct,
                } => {
                    if key >= 0.0 {
                        let at = key as usize;
                        if let Some(bin) = distribution.bins.get_mut(at) {
                            *bin = bin.saturating_add(count);
                        }
                    }
                    if ask.needs_exact_distinct() {
                        if let Some(d) = distinct_part {
                            *exact_distinct = Some(exact_distinct.unwrap_or(0).saturating_add(d));
                        }
                    }
                }
                FollowUpResult::TopValues {
                    top_values,
                    exact_distinct,
                } => {
                    if key >= 0.0 {
                        let at = key as usize;
                        if let Some(tv) = top_values.get_mut(at) {
                            tv.count = tv.count.saturating_add(count);
                        }
                    }
                    if ask.needs_exact_distinct() {
                        if let Some(d) = distinct_part {
                            *exact_distinct = Some(exact_distinct.unwrap_or(0).saturating_add(d));
                        }
                    }
                }
                FollowUpResult::ExactDistinct(exact_distinct) => {
                    if let Some(d) = distinct_part {
                        *exact_distinct = Some(exact_distinct.unwrap_or(0).saturating_add(d));
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{parse_and_analyse, temp_fixture_path};
    use crate::Engine;

    fn profiled_columns(outcome: &ProfileOutcome) -> &[ColumnProfile] {
        match outcome {
            ProfileOutcome::Profiled { columns, .. } => columns,
            other => panic!("expected Profiled, got {other:?}"),
        }
    }

    /// The upper quartile rides the aggregate pass and interpolates as the
    /// median does: of 1 to 100 it is at three quarters of the way from the
    /// first row to the last, 75 and a quarter.
    #[test]
    fn the_profile_carries_the_upper_quartile() {
        let yaml = r#"
data:
  t: "SELECT range + 1 AS v FROM range(100)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        let m = cols[0]
            .moments
            .as_ref()
            .expect("a numeric column has moments");
        assert_eq!(m.upper_quartile, Some(75.25));
        assert!((m.median - 50.5).abs() < 1e-12, "median of 1 to 100");
    }

    /// The tails and the lower quartile ride the aggregate pass and interpolate as the median does, and a symmetric column has no skew.
    #[test]
    fn the_profile_carries_p5_p25_p95_and_skew() {
        let yaml = r#"
data:
  t: "SELECT range + 1 AS v FROM range(100)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        let m = cols[0]
            .moments
            .as_ref()
            .expect("a numeric column has moments");
        assert_eq!(m.p5, Some(5.95));
        assert_eq!(m.lower_quartile, Some(25.75));
        assert_eq!(m.p95, Some(95.05));
        assert!(m.skew.expect("skew is defined").abs() < 1e-9);
    }

    /// A long right tail reads as positive skew.
    #[test]
    fn a_skewed_column_reports_positive_skew() {
        let yaml = r#"
data:
  t: "SELECT * FROM (VALUES (1), (1), (1), (1), (100)) AS x(v)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        let m = cols[0]
            .moments
            .as_ref()
            .expect("a numeric column has moments");
        assert!(m.skew.expect("skew is defined") > 1.0);
    }

    /// A date column has no moments, but its quartiles are dates DuckDB renders, picked from the values themselves.
    #[test]
    fn a_date_column_carries_its_quartiles_as_dates() {
        let yaml = r#"
data:
  t: "SELECT DATE '2024-01-01' + CAST(range AS INTEGER) AS v FROM range(366)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        assert!(cols[0].moments.is_none());
        let t = cols[0]
            .temporal
            .as_ref()
            .expect("a date column has quartiles");
        assert_eq!(t.median, "2024-07-01");
        assert_eq!(t.p5, "2024-01-19");
        assert_eq!(t.p25, "2024-04-01");
        assert_eq!(t.p75, "2024-10-01");
        assert_eq!(t.p95, "2024-12-13");
        assert!(cols[0].top.is_none());
    }

    /// A text column states its most frequent value, whole when it contains a
    /// colon, and an all-null one states none.
    #[test]
    fn a_text_column_carries_its_most_frequent_value() {
        let yaml = r#"
data:
  t: "SELECT * FROM (VALUES ('a', 'x:y', NULL::VARCHAR), ('b', 'x:y', NULL), ('b', 'z', NULL)) AS x(v, w, n)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        assert_eq!(cols[0].top, Some("b".to_string()));
        assert_eq!(cols[1].top, Some("x:y".to_string()));
        assert_eq!(cols[2].top, None);
        assert!(cols[0].temporal.is_none());
    }

    /// Every scalar column states one of its values as text, skipping nulls,
    /// whatever its type; an all-null column and a nested one state none.
    #[test]
    fn each_column_carries_an_example_value() {
        let yaml = r#"
data:
  t: "SELECT * FROM (VALUES (NULL::VARCHAR, 3.5, DATE '2024-02-03', NULL::INTEGER, [1, 2]), ('kelp', 4.5, DATE '2024-05-06', NULL, [3])) AS x(v, d, day, n, l)"
plot:
  - mark: dot
    data: { from: t }
    x: d
    y: d
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        assert_eq!(cols[0].example, Some("kelp".to_string()));
        assert_eq!(cols[1].example, Some("3.5".to_string()));
        assert_eq!(cols[2].example, Some("2024-02-03".to_string()));
        assert_eq!(cols[3].example, None);
        assert_eq!(cols[4].example, None);
    }

    /// Skewness is undefined for a NaN, an infinity or a magnitude past what
    /// DuckDB's accumulator holds, and asking it of one raises an error that
    /// would fail the whole source. The profile survives them, the ordinary
    /// column beside them keeps its moments, and a constant column has no skew.
    #[test]
    fn a_non_finite_column_does_not_fail_the_profile() {
        let yaml = r#"
data:
  t: "SELECT * FROM (VALUES (1.0, 'NaN'::DOUBLE, 'inf'::DOUBLE, 1e120, 7.0), (2.0, 1.0, 1.0, 1.0, 7.0), (3.0, 2.0, 2.0, 2.0, 7.0), (9.0, 3.0, 4.0, 5.0, 7.0)) AS x(v, nan, inf, big, flat)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        assert_eq!(cols.len(), 5);
        let v = cols[0].moments.as_ref().expect("v has moments");
        assert!((v.mean - 3.75).abs() < 1e-12);
        assert!((v.median - 2.5).abs() < 1e-12);
        assert!(v.skew.expect("v has skew") > 0.0);
        let flat = cols[4].moments.as_ref().expect("flat has moments");
        assert_eq!(flat.skew, None);
        for c in &cols[1..4] {
            if let Some(m) = &c.moments {
                assert!(m.skew.is_none_or(f64::is_finite), "{}", c.name);
            }
        }
    }

    /// Mixed types, nulls, gating, __bf_ filter: a source with an
    /// int, a float with a null, a varchar, a date, and an internal
    /// `__bf_*` column profiles to typed, gated stats — min/max only for the
    /// numeric/temporal columns, the internal column filtered out.
    #[test]
    fn profiles_mixed_types_nulls_and_gating() {
        let yaml = r#"
data:
  t: "SELECT * FROM (VALUES (1, 1.5, 'a', DATE '2020-01-01', 10), (2, NULL, 'b', DATE '2020-06-01', 20)) AS v(i, f, s, d, __bf_secret)"
plot:
  - mark: dot
    data: { from: t }
    x: i
    y: i
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();

        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].name, "t");
        let cols = profiled_columns(&profiles[0].outcome);
        // The internal __bf_secret is filtered; declaration order otherwise.
        assert_eq!(
            cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["i", "f", "s", "d"],
            "internal __bf_ column filtered, order preserved"
        );
        let ProfileOutcome::Profiled { row_count, .. } = &profiles[0].outcome else {
            unreachable!()
        };
        assert_eq!(*row_count, 2);

        // Integer column: gated, full range.
        let i = &cols[0];
        assert_eq!(i.non_null, 2);
        assert_eq!(i.nulls, 0);
        assert_eq!(i.distinct, 2);
        assert_eq!(i.min.as_deref(), Some("1"));
        assert_eq!(i.max.as_deref(), Some("2"));

        // Float column with one null: gated, one non-null value.
        let f = &cols[1];
        assert_eq!(f.non_null, 1);
        assert_eq!(f.nulls, 1);
        assert!(f.min.is_some() && f.max.is_some(), "numeric bounds present");

        // Varchar column: NOT gated — no min/max.
        let s = &cols[2];
        assert_eq!(s.type_name.to_ascii_uppercase(), "VARCHAR");
        assert_eq!(s.nulls, 0);
        assert_eq!(s.min, None, "varchar min/max gated off");
        assert_eq!(s.max, None);

        // Date column: gated (temporal), DuckDB-rendered bounds.
        let d = &cols[3];
        assert_eq!(d.min.as_deref(), Some("2020-01-01"));
        assert_eq!(d.max.as_deref(), Some("2020-06-01"));

        // The moments, on the same pass. The integer column's two rows are 1
        // and 2, so every figure here is arithmetic done by hand.
        let m = i
            .moments
            .as_ref()
            .expect("an integer column carries moments");
        assert!(
            (m.mean - 1.5).abs() < 1e-12,
            "mean of 1 and 2, got {}",
            m.mean
        );
        assert!(
            (m.median - 1.5).abs() < 1e-12,
            "DuckDB's median interpolates an even count, so 1 and 2 give 1.5 — got {}",
            m.median
        );
        let sd = m.sd.expect("two rows have a sample deviation");
        assert!(
            (sd - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12,
            "sample deviation of 1 and 2 is 1/sqrt(2), got {sd}"
        );
        assert_eq!(m.distinct, 2, "the EXACT distinct count");
        assert!((m.min - 1.0).abs() < 1e-12 && (m.max - 2.0).abs() < 1e-12);
        assert_eq!(
            m.distribution,
            crate::profile::Distribution::Values(vec![(1.0, 1), (2.0, 1)]),
            "two distinct values are under the per-value limit, so the shape is \
             the values themselves"
        );

        // The float column has one non-null row, so the sample deviation is
        // undefined and the band has nothing to print for it.
        let fm = f.moments.as_ref().expect("a double column carries moments");
        assert_eq!(fm.sd, None, "one row has no sample deviation");
        assert_eq!(fm.distinct, 1);
        // And its NULL row draws nothing. This is the cross-column case the
        // ONE distribution statement can get wrong: `i` and `f` are counted
        // together, and `f` alone carries a NULL. A NULL that reached the
        // count would show up here as a second entry — at whatever value the
        // statement had substituted for it — rather than as the one bar the
        // column's one value earns.
        assert_eq!(
            fm.distribution,
            crate::profile::Distribution::Values(vec![(1.5, 1)]),
            "the column's one non-null row is its one bar, and the NULL row              beside it contributes none"
        );

        // Neither a VARCHAR nor a temporal column carries a moment: an average
        // date is a number in a unit nobody asked about.
        assert_eq!(s.moments, None, "a varchar column carries no moments");
        assert_eq!(d.moments, None, "a temporal column carries no moments");
    }

    /// **A column whose two extremes are two DECIMAL shapes still bins.**
    ///
    /// The profile pass interpolates a wide column's `min` and `max` into the
    /// bucket expression. Written bare they are DECIMAL literals shaped by their
    /// own digits, and DuckDB types `max - min` from those two shapes — so a
    /// `min` with sixteen decimal places and a `max` with three integer digits
    /// is a statement DuckDB refuses outright. It is not a wrong answer; the
    /// whole profile pass fails and the file does not open.
    ///
    /// The figures here are California Housing's `avg_rooms` to the digit, the
    /// column that found this: `0.8461538461538461` and `141.9090909090909`.
    /// The generated rows put those two at the ends of a range wide enough to
    /// be over `VALUE_BAR_LIMIT`, which is the branch that interpolates them.
    ///
    /// Watched redden, one mutation: `extent_literals` returning
    /// `(format!("{min:?}"), format!("{max:?}"))` — the bare spelling it
    /// replaced — fails here at "profiling a column with two decimal shapes at
    /// its ends failed: … Casting value \"141.9090909090909\" to type
    /// DECIMAL(18,16) failed".
    #[test]
    fn a_column_whose_extremes_are_two_decimal_shapes_still_bins() {
        let yaml = r#"
data:
  t: "SELECT CASE i WHEN 0 THEN 0.8461538461538461 WHEN 99 THEN 141.9090909090909 \
      ELSE 1.0 + i * 1.4 END AS v FROM range(0, 100) AS r(i)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        assert!(
            matches!(&profiles[0].outcome, ProfileOutcome::Profiled { .. }),
            "profiling a column with two decimal shapes at its ends failed: \
             {:?}",
            profiles[0].outcome
        );
        let cols = profiled_columns(&profiles[0].outcome);
        let v = cols
            .iter()
            .find(|c| c.name == "v")
            .expect("the column")
            .moments
            .as_ref()
            .expect("a numeric column carries moments");
        let crate::profile::Distribution::Bins(bins) = &v.distribution else {
            panic!(
                "this column has more distinct values than the per-value \
                 limit, so it should have taken the binned branch — the one \
                 that interpolates the extremes: {:?}",
                v.distribution
            )
        };
        assert_eq!(
            bins.iter().sum::<u64>(),
            100,
            "every row lands in exactly one bucket"
        );
    }

    /// **Which pairs of extremes take an exact DECIMAL and which fall back to
    /// DOUBLE**, stated as the spellings rather than inferred from a picture.
    ///
    /// Three claims. A pair of plain decimals shares one DECIMAL wide enough
    /// for both, which is what keeps a bucket edge exact. A value lying on a
    /// bucket edge is binned into the bucket exact arithmetic puts it in — the
    /// row the grid baselines draw, (0.87 − 0.4) / (1.81 − 0.4) × 480 = 160,
    /// asked of DuckDB directly rather than through a capture. A non-finite
    /// extreme is quoted, because `inf`, `-inf` and `NaN` are identifiers
    /// unquoted.
    ///
    /// Watched redden, three mutations: `extent_literals` always taking the
    /// DOUBLE branch fails at "the edge row landed in bucket 159" (and
    /// `the_grid_view_light_baseline` and its dark twin by sixteen pixels);
    /// a precision one digit wider than needed fails at the shared-DECIMAL
    /// spelling; dropping the quotes from the DOUBLE branch fails at "a
    /// non-finite extreme is not spelled as a quoted DOUBLE".
    #[test]
    fn bucket_extremes_keep_exact_edges_and_fall_back_to_double() {
        // The edge row, asked of DuckDB with the spelling the profile uses.
        let (lo, hi) = Session::extent_literals(0.4, 1.81);
        let conn = duckdb::Connection::open_in_memory().expect("an in-memory DuckDB");
        let bucket: f64 = conn
            .query_row(
                &format!(
                    "SELECT floor((CAST(0.87 AS DOUBLE) - {lo}) / nullif({hi} - {lo}, 0) * 480)"
                ),
                [],
                |row| row.get(0),
            )
            .expect("the bucket expression binds");
        assert!(
            (bucket - 160.0).abs() < f64::EPSILON,
            "the edge row landed in bucket {bucket}, where exact arithmetic on \
             the edge puts it in 160"
        );

        assert_eq!(
            Session::extent_literals(0.8461538461538461, 141.9090909090909),
            (
                "CAST('0.8461538461538461' AS DECIMAL(19,16))".to_string(),
                "CAST('141.9090909090909' AS DECIMAL(19,16))".to_string(),
            ),
            "two plain decimals do not share one DECIMAL wide enough for both"
        );
        for (value, spelled) in [
            (f64::NAN, "NaN"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
        ] {
            let (lo, _) = Session::extent_literals(value, 1.0);
            assert_eq!(
                lo,
                format!("CAST('{spelled}' AS DOUBLE)"),
                "a non-finite extreme is not spelled as a quoted DOUBLE, so \
                 DuckDB reads it as a column name"
            );
        }
    }

    /// **The distribution takes the binned branch above the per-value limit,
    /// and the bars fold out of it exactly.**
    ///
    /// A hundred rows of a hundred distinct values: over
    /// [`profile::VALUE_BAR_LIMIT`], so the pass counts
    /// [`profile::BIN_RESOLUTION`] buckets, and the band's bars are that
    /// folded to [`profile::DISPLAY_BINS`]. Every count is checked against the
    /// row count the same source reports, so a bucket arithmetic that dropped
    /// or double-counted a row shows up as a sum.
    #[test]
    fn a_wide_column_counts_into_bins_and_the_bars_fold_out_of_them() {
        let yaml = r#"
data:
  t: "SELECT i AS v, i % 7 AS few FROM range(0, 100) AS r(i)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);

        let v = cols
            .iter()
            .find(|c| c.name == "v")
            .expect("the wide column")
            .moments
            .as_ref()
            .expect("a numeric column carries moments");
        assert_eq!(v.distinct, 100);
        let crate::profile::Distribution::Bins(bins) = &v.distribution else {
            panic!(
                "100 distinct values is over the per-value limit, so the \
                    shape should be buckets: {:?}",
                v.distribution
            )
        };
        assert_eq!(bins.len(), crate::profile::BIN_RESOLUTION);
        assert_eq!(
            bins.iter().sum::<u64>(),
            100,
            "every row lands in exactly one bucket"
        );
        let bars = v.bars();
        assert_eq!(bars.len(), crate::profile::DISPLAY_BINS, "24 bars");
        let crate::Bars::Binned(counts) = &bars else {
            panic!("the binned branch folds to binned bars")
        };
        assert_eq!(counts.iter().sum::<u64>(), 100, "the fold loses no row");
        // 0..99 laid across 24 equal bins: the first 23 hold four or five and
        // the last holds the maximum too. Stated as the extremes rather than
        // as a list, because the point is that the fold is even.
        assert!(
            counts.iter().all(|n| (4..=5).contains(n)),
            "100 consecutive integers in 24 bins should be four or five deep \
             each, got {counts:?}"
        );

        // …and the narrow column beside it, seven distinct values, takes the
        // other branch — the one a column with as many distinct values as rows
        // does not reach, which on the shell's fixture is `median_income`.
        let few = cols
            .iter()
            .find(|c| c.name == "few")
            .expect("the narrow column")
            .moments
            .as_ref()
            .expect("a numeric column carries moments");
        assert_eq!(few.distinct, 7);
        let crate::profile::Distribution::Values(values) = &few.distribution else {
            panic!(
                "seven distinct values is under the per-value limit: {:?}",
                few.distribution
            )
        };
        assert_eq!(values.len(), 7);
        assert_eq!(
            values.iter().map(|(_, n)| *n).sum::<u64>(),
            100,
            "every row is counted against the value it carries"
        );
        assert_eq!(few.bars().len(), 7, "one bar per distinct value");

        // The rug folds either shape into as many buckets as a cell has
        // pixels, and folds nothing away.
        assert_eq!(v.rug(96).len(), 96);
        assert_eq!(v.rug(96).iter().sum::<u64>(), 100);
        assert_eq!(few.rug(96).iter().sum::<u64>(), 100);
    }

    /// Low-cardinality non-numeric columns report exact distinct counts rather
    /// than HyperLogLog estimates, and stay within [`profile::SCANS_PER_SOURCE`]
    /// even when combined with numeric distributions.
    #[test]
    fn low_cardinality_non_numeric_columns_report_exact_distinct_within_scan_bound() {
        let dir = std::env::temp_dir().join(format!("bf-exact-distinct-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");

        // Mixed table: numeric column beside non-numeric columns at the 1/2
        // and 60/61 boundaries. `v288`/`v289`, `cat_0_0..59`, and
        // `cat_2_0..60` cross those boundaries under `approx_count_distinct`.
        let mixed_path = dir.join("mixed.csv");
        let mut mixed = String::from("reading,pair,constant,at_60,at_61\n");
        for i in 0..61 {
            let pair = if i % 2 == 0 { "v288" } else { "v289" };
            let at_60 = format!("cat_0_{}", i % 60);
            let at_61 = format!("cat_2_{i}");
            mixed.push_str(&format!("{i},{pair},same,{at_60},{at_61}\n"));
        }
        std::fs::write(&mixed_path, mixed).expect("write mixed.csv");

        let mixed_yaml = format!(
            "data:\n  t:\n    file: '{}'\n",
            mixed_path.to_string_lossy().replace('\'', "''")
        );
        let (spec, analysis) = parse_and_analyse(&mixed_yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let (profiles, tally) = session.profile_sources_counting_scans();
        let cols = profiled_columns(&profiles[0].outcome);
        let col = |name: &str| cols.iter().find(|c| c.name == name).expect(name);

        assert_eq!(
            col("pair").distinct,
            2,
            "two-valued VARCHAR must be exact 2"
        );
        assert_eq!(
            col("constant").distinct,
            1,
            "constant VARCHAR must be exact 1"
        );
        assert_eq!(
            col("at_60").distinct,
            60,
            "60-valued VARCHAR must be exact 60"
        );
        assert_eq!(
            col("at_61").distinct,
            61,
            "61-valued VARCHAR must be exact 61"
        );
        let reading = col("reading");
        let moments = reading
            .moments
            .as_ref()
            .expect("numeric column has moments");
        assert_eq!(
            reading.distinct, 61,
            "numeric column distinct must be exact"
        );
        assert_eq!(reading.distinct, moments.distinct);
        assert_eq!(
            tally.scans(),
            Some(crate::profile::SCANS_PER_SOURCE),
            "mixed table stays within SCANS_PER_SOURCE: {:#?}",
            tally.statements
        );
        assert_eq!(
            tally.file_reads(),
            Some(crate::profile::SCANS_PER_SOURCE),
            "mixed table file reads stay within SCANS_PER_SOURCE: {:#?}",
            tally.statements
        );
        assert!(
            tally
                .statements
                .iter()
                .all(|s| !s.sql.contains("MATERIALIZED")),
            "follow-up pass must stream without CTE materialisation: {:#?}",
            tally.statements
        );

        // Non-numeric-only five-row CSV: exercises the re-check branch with no
        // numeric distributions beside it.
        let small_path = dir.join("small.csv");
        std::fs::write(
            &small_path,
            "tier,only_one\nv288,a\nv289,a\nv288,a\nv289,a\nv288,a\n",
        )
        .expect("write small.csv");
        let small_yaml = format!(
            "data:\n  t:\n    file: '{}'\n",
            small_path.to_string_lossy().replace('\'', "''")
        );
        let (spec, analysis) = parse_and_analyse(&small_yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let (profiles, tally) = session.profile_sources_counting_scans();
        let cols = profiled_columns(&profiles[0].outcome);
        let col = |name: &str| cols.iter().find(|c| c.name == name).expect(name);

        assert_eq!(
            col("tier").distinct,
            2,
            "two-valued 5-row CSV must be exact 2"
        );
        assert_eq!(
            col("only_one").distinct,
            1,
            "constant 5-row CSV must be exact 1"
        );
        assert!(
            tally
                .scans()
                .is_some_and(|n| n <= crate::profile::SCANS_PER_SOURCE),
            "small non-numeric CSV scans stay within SCANS_PER_SOURCE: {:#?}",
            tally.statements
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Declaration order + unconsumed: profiles come back in
    /// `data:` order, and a source no mark consumes is profiled just like any
    /// other — the upgrade over the batch-derived approximation, which listed
    /// it empty.
    #[test]
    fn declaration_order_and_unconsumed_source() {
        let yaml = r#"
data:
  used:
    - { a: 1 }
    - { a: 2 }
  unused:
    - { b: 10 }
    - { b: 20 }
    - { b: 30 }
plot:
  - mark: dot
    data: { from: used }
    x: a
    y: a
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();

        assert_eq!(
            profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            vec!["used", "unused"],
            "declaration order"
        );
        // The unconsumed source profiles fully (row count + its column).
        let unused = profiled_columns(&profiles[1].outcome);
        assert_eq!(unused.len(), 1);
        assert_eq!(unused[0].name, "b");
        assert_eq!(unused[0].non_null, 3);
        let ProfileOutcome::Profiled { row_count, .. } = &profiles[1].outcome else {
            unreachable!()
        };
        assert_eq!(*row_count, 3);
    }

    /// Attached DB unsupported: a `.duckdb` ATTACH source returns
    /// the Unsupported variant WITHOUT being queried, while a sibling view
    /// profiles normally.
    #[test]
    fn attached_db_is_unsupported() {
        // A real on-disk DuckDB the spec can ATTACH read-only.
        let db_path = temp_fixture_path("attach.duckdb");
        {
            let c = Connection::open(&db_path).expect("create fixture db");
            c.execute_batch("CREATE TABLE tt(a INTEGER); INSERT INTO tt VALUES (1), (2);")
                .expect("seed fixture db");
        }
        let yaml = format!(
            r#"
data:
  base:
    - {{ x: 1 }}
  mydb: {{ file: "{}" }}
plot:
  - mark: dot
    data: {{ from: base }}
    x: x
    y: x
"#,
            db_path.display()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let _ = std::fs::remove_file(&db_path);

        let mydb = profiles
            .iter()
            .find(|p| p.name == "mydb")
            .expect("mydb profiled");
        assert_eq!(
            mydb.outcome,
            ProfileOutcome::Unsupported,
            "attached DB is not profiled"
        );
        let base = profiles
            .iter()
            .find(|p| p.name == "base")
            .expect("base profiled");
        assert!(
            matches!(base.outcome, ProfileOutcome::Profiled { .. }),
            "sibling view still profiles: {:?}",
            base.outcome
        );
    }

    /// Failure isolation: a source whose backing file vanishes
    /// after load returns a Failed variant carrying the reason, while a
    /// sibling inline source profiles normally — the sidebar never blanks.
    #[test]
    fn failing_source_is_isolated() {
        let csv_path = temp_fixture_path("gone.csv");
        std::fs::write(&csv_path, "x\n1\n2\n").expect("write fixture csv");
        let yaml = format!(
            r#"
data:
  gone: {{ file: "{}" }}
  ok:
    - {{ y: 1 }}
plot:
  - mark: dot
    data: {{ from: ok }}
    x: y
    y: y
"#,
            csv_path.display()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        // The view binds the CSV at load (auto_detect sniffs the header).
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        // Now the file vanishes: profiling the view must fail gracefully.
        std::fs::remove_file(&csv_path).expect("remove fixture csv");
        let profiles = session.profile_sources();

        let gone = profiles
            .iter()
            .find(|p| p.name == "gone")
            .expect("gone listed");
        match &gone.outcome {
            ProfileOutcome::Failed(reason) => {
                assert!(!reason.is_empty(), "failure carries a reason");
            }
            other => panic!("expected Failed for the vanished source, got {other:?}"),
        }
        let ok = profiles.iter().find(|p| p.name == "ok").expect("ok listed");
        assert!(
            matches!(ok.outcome, ProfileOutcome::Profiled { .. }),
            "the sibling profiles normally: {:?}",
            ok.outcome
        );
    }

    /// Categorical columns carry exact Pass-3 frequencies for their top-10
    /// candidates (including SQL-special strings, ties, and constant columns)
    /// while holding the physical leaf-scan count within
    /// [`profile::SCANS_PER_SOURCE`].
    #[test]
    fn top_values_counts_exact_frequencies_and_preserves_scan_budget() {
        let dir = std::env::temp_dir().join(format!("bf-top-values-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("cats.csv");
        let mut csv = String::from("code,special,tied,constant,amount\n");
        // 100 rows: 21 `\N`, 15 `US`, 10 `GB`, 54 unique codes (`C00`..`C53`).
        for i in 0..100 {
            let code = if i < 21 {
                "\\N".to_string()
            } else if i < 36 {
                "US".to_string()
            } else if i < 46 {
                "GB".to_string()
            } else {
                format!("C{:02}", i - 46)
            };
            let special = match i % 5 {
                0 => "O'Hare",
                1 => "a|b",
                2 => "NULL",
                3 => "",
                _ => "plain",
            };
            // `beta` and `alpha` tie at 50 each; deterministic tie-break orders
            // `alpha` before `beta`.
            let tied = if i % 2 == 0 { "beta" } else { "alpha" };
            csv.push_str(&format!("{code},{special},{tied},only_val,{i}\n"));
        }
        std::fs::write(&path, csv).expect("write cats.csv");

        let yaml = format!(
            "data:\n  t:\n    file: '{}'\n",
            path.to_string_lossy().replace('\'', "''")
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let (profiles, tally) = session.profile_sources_counting_scans();
        let _ = std::fs::remove_dir_all(&dir);

        let cols = profiled_columns(&profiles[0].outcome);
        let col = |name: &str| cols.iter().find(|c| c.name == name).expect(name);

        let code = col("code");
        assert_eq!(code.top.as_deref(), Some("\\N"));
        assert_eq!(
            code.top_values[0],
            crate::profile::TopValue {
                value: "\\N".to_string(),
                count: 21,
            }
        );
        assert_eq!(
            code.top_values[1],
            crate::profile::TopValue {
                value: "US".to_string(),
                count: 15,
            }
        );
        assert_eq!(
            code.top_values[2],
            crate::profile::TopValue {
                value: "GB".to_string(),
                count: 10,
            }
        );
        assert!(code.top_values.len() <= 10);

        let special = col("special");
        assert!(
            special
                .top_values
                .iter()
                .any(|tv| tv.value == "O'Hare" && tv.count == 20),
            "apostrophe value counted accurately: {:?}",
            special.top_values
        );
        assert!(
            special
                .top_values
                .iter()
                .any(|tv| tv.value == "a|b" && tv.count == 20),
            "pipe value counted accurately: {:?}",
            special.top_values
        );

        let tied = col("tied");
        assert_eq!(
            tied.top_values,
            vec![
                crate::profile::TopValue {
                    value: "alpha".to_string(),
                    count: 50,
                },
                crate::profile::TopValue {
                    value: "beta".to_string(),
                    count: 50,
                },
            ]
        );
        assert_eq!(tied.top.as_deref(), Some("alpha"));

        let constant = col("constant");
        assert_eq!(constant.top_values.len(), 1);
        assert_eq!(
            constant.top_values[0],
            crate::profile::TopValue {
                value: "only_val".to_string(),
                count: 100,
            }
        );
        assert_eq!(constant.top.as_deref(), Some("only_val"));

        assert!(col("amount").top_values.is_empty());

        assert!(
            tally
                .scans()
                .is_some_and(|n| n <= crate::profile::SCANS_PER_SOURCE),
            "scan count must stay within SCANS_PER_SOURCE: {:#?}",
            tally.statements
        );
        assert!(
            tally
                .statements
                .iter()
                .all(|s| !s.sql.contains("MATERIALIZED")),
            "Pass 3 must stream without CTE materialisation: {:#?}",
            tally.statements
        );

        // Verify empty string `""` and literal `"NULL"` stay distinct from SQL NULL.
        let sql_special_yaml = r#"
data:
  s: "SELECT * FROM (VALUES (''), (''), ('NULL'), ('NULL'), ('NULL'), (NULL::VARCHAR)) AS x(v)"
plot:
  - mark: dot
    data: { from: s }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(sql_special_yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        assert_eq!(cols[0].nulls, 1);
        assert_eq!(cols[0].non_null, 5);
        assert_eq!(cols[0].distinct, 2);
        assert_eq!(
            cols[0].top_values,
            vec![
                crate::profile::TopValue {
                    value: "NULL".to_string(),
                    count: 3,
                },
                crate::profile::TopValue {
                    value: String::new(),
                    count: 2,
                },
            ]
        );
    }

    /// High-cardinality string columns clamp `distinct` to `non_null.min(row_count)`
    /// and mark `distinct_approximate = true`, while exact numeric and
    /// low-cardinality columns mark `distinct_approximate = false`.
    #[test]
    fn distinct_count_is_clamped_to_non_null_rows() {
        let yaml = r#"
data:
  t: "SELECT CAST(i AS BIGINT) AS num, \
      'row_' || CAST(i AS VARCHAR) AS hi, \
      'grp_' || CAST(i % 5 AS VARCHAR) AS lo \
      FROM range(0, 5000) AS r(i)"
plot:
  - mark: dot
    data: { from: t }
    x: num
    y: num
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        // Vacuity guard: confirm DuckDB's raw `approx_count_distinct` genuinely
        // overshoots `non_null` (5000) on this column so clamping is exercised.
        let raw_est: i64 = session
            .conn
            .query_row(
                "SELECT CAST(approx_count_distinct(hi) AS BIGINT) FROM t",
                [],
                |r| r.get(0),
            )
            .expect("raw approx_count_distinct query");
        assert!(
            raw_est > 5000,
            "vacuity guard: expected raw approx_count_distinct to overshoot 5000, got {raw_est}"
        );

        let profiles = session.profile_sources();
        let ProfileOutcome::Profiled { row_count, columns } = &profiles[0].outcome else {
            panic!("expected Profiled");
        };
        let col = |name: &str| columns.iter().find(|c| c.name == name).expect(name);

        let hi = col("hi");
        assert_eq!(hi.non_null, 5000);
        assert_eq!(
            hi.distinct, 5000,
            "overshooting approx_count_distinct ({raw_est}) must clamp to non_null.min(row_count)"
        );
        assert!(hi.distinct <= hi.non_null.min(*row_count));
        assert!(
            hi.distinct_approximate,
            "high-cardinality string is approximate"
        );

        let lo = col("lo");
        assert_eq!(lo.distinct, 5);
        assert!(!lo.distinct_approximate, "low-cardinality string is exact");

        let num = col("num");
        assert_eq!(num.distinct, 5000);
        assert!(!num.distinct_approximate, "numeric column is exact");
    }

    /// Temporal columns (`DATE`, `TIMESTAMP`, `TIMESTAMPTZ`, `TIME`, constant
    /// `DATE`, and dates containing `infinity`) produce 24-bin distributions in
    /// Pass 3 summing to finite `non_null` rows while holding
    /// [`profile::SCANS_PER_SOURCE`].
    #[test]
    fn temporal_column_produces_24_bins_in_pass_three() {
        let yaml = r#"
data:
  t: "SELECT \
      CASE WHEN i % 10 = 0 THEN NULL ELSE DATE '1965-01-01' + CAST(i AS INTEGER) END AS d, \
      TIMESTAMP '2024-01-01 00:00:00' + to_hours(CAST(i AS BIGINT)) AS ts, \
      TIMESTAMPTZ '2024-01-01 00:00:00+00' AS tstz_const, \
      CAST(TIMESTAMP '2024-01-01 00:00:00' + to_hours(CAST(i AS BIGINT)) AS TIMESTAMPTZ) AS tstz, \
      TIME '00:00:00' + to_minutes(CAST(i AS BIGINT)) AS tm, \
      DATE '2024-06-15' AS flat_d, \
      CASE WHEN i = 0 THEN DATE 'infinity' ELSE DATE '2024-01-01' + CAST(i AS INTEGER) END AS inf_d \
      FROM range(0, 240) AS r(i)"
plot:
  - mark: dot
    data: { from: t }
    x: d
    y: d
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let (profiles, tally) = session.profile_sources_counting_scans();
        let cols = profiled_columns(&profiles[0].outcome);
        let col = |name: &str| cols.iter().find(|c| c.name == name).expect(name);

        let d = col("d");
        let d_dist = d
            .temporal
            .as_ref()
            .and_then(|t| t.distribution.as_ref())
            .expect("DATE column has 24-bin temporal distribution");
        assert!(
            d_dist.min_us < 0,
            "pre-1970 date preserves negative epoch_us"
        );
        assert!(d_dist.min_us < d_dist.max_us);
        assert_eq!(d_dist.bins.len(), crate::profile::DISPLAY_BINS);
        assert_eq!(d_dist.bins.iter().sum::<u64>(), d.non_null);

        let ts = col("ts");
        let ts_dist = ts
            .temporal
            .as_ref()
            .and_then(|t| t.distribution.as_ref())
            .expect("TIMESTAMP column has 24-bin temporal distribution");
        assert!(ts_dist.min_us < ts_dist.max_us);
        assert_eq!(ts_dist.bins.iter().sum::<u64>(), ts.non_null);
        assert!(
            ts_dist.bins.iter().all(|&n| n == 10),
            "240 uniform hours -> 10 per bin: {:?}",
            ts_dist.bins
        );

        let tstz = col("tstz");
        let tstz_dist = tstz
            .temporal
            .as_ref()
            .and_then(|t| t.distribution.as_ref())
            .expect("TIMESTAMPTZ column has 24-bin temporal distribution");
        assert!(tstz_dist.min_us < tstz_dist.max_us);
        assert_eq!(tstz_dist.bins.iter().sum::<u64>(), tstz.non_null);

        let tm = col("tm");
        let tm_dist = tm
            .temporal
            .as_ref()
            .and_then(|t| t.distribution.as_ref())
            .expect("TIME column has 24-bin temporal distribution");
        assert!(tm_dist.min_us < tm_dist.max_us);
        assert_eq!(tm_dist.bins.iter().sum::<u64>(), tm.non_null);

        let flat_d = col("flat_d");
        let flat_dist = flat_d
            .temporal
            .as_ref()
            .and_then(|t| t.distribution.as_ref())
            .expect("constant DATE column has temporal distribution");
        assert_eq!(flat_dist.min_us, flat_dist.max_us);
        assert_eq!(flat_dist.bins[0], flat_d.non_null);
        assert_eq!(flat_dist.bins.iter().sum::<u64>(), flat_d.non_null);

        let inf_d = col("inf_d");
        let inf_dist = inf_d
            .temporal
            .as_ref()
            .and_then(|t| t.distribution.as_ref())
            .expect("DATE column containing infinity still bins finite rows");
        assert_eq!(inf_dist.bins.iter().sum::<u64>(), 239);

        assert!(
            tally
                .scans()
                .is_some_and(|n| n <= crate::profile::SCANS_PER_SOURCE),
            "temporal table stays within SCANS_PER_SOURCE: {:#?}",
            tally.statements
        );
    }

    /// Wide (> 64 columns), 0-row, and all-null tables profile without errors,
    /// respect the 64-column chunk scan budget, and produce empty top values
    /// and `None` distributions on empty or all-null columns.
    #[test]
    fn wide_empty_and_all_null_tables_profile_cleanly() {
        // 70 mixed columns: numeric, categorical, and temporal across two 64-col chunks.
        let mut exprs = Vec::with_capacity(70);
        for i in 0..70 {
            match i % 3 {
                0 => exprs.push(format!("CAST(r.i + {i} AS BIGINT) AS c{i}")),
                1 => exprs.push(format!("'v_' || CAST((r.i + {i}) % 4 AS VARCHAR) AS c{i}")),
                _ => exprs.push(format!(
                    "DATE '2024-01-01' + CAST((r.i + {i}) % 30 AS INTEGER) AS c{i}"
                )),
            }
        }
        let wide_yaml = format!(
            "data:\n  wide: \"SELECT {} FROM range(0, 50) AS r(i)\"\nplot:\n  - mark: dot\n    data: {{ from: wide }}\n    x: c0\n    y: c0\n",
            exprs.join(", ")
        );
        let (spec, analysis) = parse_and_analyse(&wide_yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let (profiles, tally) = session.profile_sources_counting_scans();
        let cols = profiled_columns(&profiles[0].outcome);
        assert_eq!(cols.len(), 70);
        // 70 columns = 2 chunks of <= 64: 1 DESCRIBE + 2 Pass-2 + 2 Pass-3 = 5 scans.
        assert!(
            tally.scans().is_some_and(|n| n <= 5),
            "70-column table must use at most 5 scans across 2 chunks: {:#?}",
            tally.statements
        );
        // Column 67 (in chunk 2, categorical) and 68 (in chunk 2, temporal) both populated.
        assert!(
            !cols[67].top_values.is_empty(),
            "chunk-2 categorical has top_values"
        );
        assert!(
            cols[68]
                .temporal
                .as_ref()
                .and_then(|t| t.distribution.as_ref())
                .is_some(),
            "chunk-2 temporal has distribution"
        );

        // 0-row and all-null tables.
        let edge_yaml = r#"
data:
  empty: "SELECT CAST(1 AS BIGINT) AS n, 'a'::VARCHAR AS s, DATE '2024-01-01' AS d WHERE false"
  nulls: "SELECT NULL::BIGINT AS n, NULL::VARCHAR AS s, NULL::DATE AS d FROM range(0, 5)"
plot:
  - mark: dot
    data: { from: empty }
    x: n
    y: n
"#;
        let (spec, analysis) = parse_and_analyse(edge_yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        for profile in &profiles {
            let cols = profiled_columns(&profile.outcome);
            assert_eq!(cols.len(), 3);
            for c in cols {
                assert_eq!(c.non_null, 0);
                assert_eq!(c.distinct, 0);
                assert!(!c.distinct_approximate);
                assert!(c.top_values.is_empty());
                assert!(c.top.is_none());
                assert!(c.moments.is_none());
                assert!(c.temporal.is_none());
            }
        }
    }

    /// On-demand numeric re-binning computes 24 transformed bins and 25 edges
    /// for both `Log` (positive values, reporting non-positive exclusions) and
    /// `Symlog` (negative-to-positive spans), honours `where_sql`, and rejects
    /// multi-statement `where_sql`.
    #[test]
    fn rebin_numeric_column_handles_log_and_symlog() {
        let yaml = r#"
data:
  t: "SELECT \
      pow(10.0, CAST(i AS DOUBLE) / 20.0) AS skewed, \
      CASE WHEN i = 0 THEN -1266.0 WHEN i = 99 THEN 14472.0 \
           ELSE -1000.0 + CAST(i AS DOUBLE) * 150.0 END AS signed_val, \
      CASE WHEN i < 5 THEN -1.0 * CAST(i AS DOUBLE) ELSE pow(2.0, CAST(i % 10 AS DOUBLE)) END AS mixed \
      FROM range(0, 100) AS r(i)"
plot:
  - mark: dot
    data: { from: t }
    x: skewed
    y: signed_val
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;

        // Log on positive skewed data.
        let log_rebin = session
            .rebin_numeric_column("t", "skewed", None, crate::profile::RebinScale::Log)
            .expect("log rebin succeeds");
        assert_eq!(log_rebin.bins.len(), crate::profile::DISPLAY_BINS);
        assert_eq!(log_rebin.edges.len(), crate::profile::DISPLAY_BINS + 1);
        assert_eq!(log_rebin.included, 100);
        assert_eq!(log_rebin.excluded_non_positive, 0);
        assert_eq!(log_rebin.bins.iter().sum::<u64>(), 100);
        assert!(
            log_rebin.edges.windows(2).all(|w| w[0] < w[1]),
            "log edges are strictly increasing"
        );
        // Log-uniform inputs spread evenly across all 24 log bins.
        assert!(
            log_rebin.bins.iter().all(|&n| (3..=5).contains(&n)),
            "log-uniform data should spread across all 24 bins: {:?}",
            log_rebin.bins
        );

        // Log on data containing zero and negatives excludes them and reports the count.
        let mixed_log = session
            .rebin_numeric_column("t", "mixed", None, crate::profile::RebinScale::Log)
            .expect("mixed log rebin succeeds");
        assert_eq!(mixed_log.excluded_non_positive, 5);
        assert_eq!(mixed_log.included, 95);
        assert_eq!(mixed_log.bins.iter().sum::<u64>(), 95);

        // Symlog across negative-to-positive range (-1266 to 14472).
        let symlog = session
            .rebin_numeric_column("t", "signed_val", None, crate::profile::RebinScale::Symlog)
            .expect("symlog rebin succeeds");
        assert_eq!(symlog.included, 100);
        assert_eq!(symlog.excluded_non_positive, 0);
        assert_eq!(symlog.bins.iter().sum::<u64>(), 100);
        assert!((symlog.edges[0] - (-1266.0)).abs() < 1e-6);
        assert!((symlog.edges[crate::profile::DISPLAY_BINS] - 14472.0).abs() < 1e-6);
        assert!(
            symlog.edges.windows(2).all(|w| w[0] < w[1]),
            "symlog edges are strictly increasing"
        );

        // Filtered re-binning honours where_sql and refuses multi-statement SQL.
        let filtered = session
            .rebin_numeric_column(
                "t",
                "signed_val",
                Some("signed_val >= 0"),
                crate::profile::RebinScale::Symlog,
            )
            .expect("filtered symlog succeeds");
        assert!(filtered.included > 0 && filtered.included < 100);
        assert!(filtered.edges[0] >= 0.0);
        assert!(
            session
                .rebin_numeric_column(
                    "t",
                    "signed_val",
                    Some("1 = 1; CREATE TABLE evil(x INT)"),
                    crate::profile::RebinScale::Symlog,
                )
                .is_err(),
            "multi-statement where_sql must be refused"
        );

        // Empty filter result returns zero included rows cleanly.
        let empty_rebin = session
            .rebin_numeric_column(
                "t",
                "skewed",
                Some("false"),
                crate::profile::RebinScale::Log,
            )
            .expect("empty filtered rebin succeeds");
        assert!(empty_rebin.is_empty());
        assert_eq!(empty_rebin.included, 0);
        assert_eq!(empty_rebin.bins, [0u64; crate::profile::DISPLAY_BINS]);
    }

    #[test]
    fn struct_columns_profile_leaf_fields_within_scan_budget_and_rebin() {
        let dir = std::env::temp_dir().join(format!("bf-struct-profile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let parquet = dir.join("products.parquet");
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        conn.execute_batch(&format!(
            "COPY (SELECT * FROM (VALUES \
                ('A', 10.0, struct_pack(\"name\" := 'Beverages', \"margin\" := 1.0::DOUBLE, \"since\" := DATE '2024-01-01')), \
                ('B', 20.0, struct_pack(\"name\" := 'Beverages', \"margin\" := 10.0::DOUBLE, \"since\" := DATE '2024-06-01')), \
                ('C', 30.0, struct_pack(\"name\" := 'Snacks',    \"margin\" := 100.0::DOUBLE, \"since\" := DATE '2024-12-01')), \
                ('D', 40.0, NULL::STRUCT(\"name\" VARCHAR, \"margin\" DOUBLE, \"since\" DATE)) \
             ) t(sku, unit_price, category)) TO '{}' (FORMAT PARQUET)",
            parquet.to_string_lossy().replace('\'', "''")
        ))
        .expect("write struct parquet");
        let yaml = format!(
            "data:\n  products:\n    file: '{}'\nplot:\n  - mark: dot\n    data: {{ from: products }}\n    x: unit_price\n    y: unit_price\n",
            parquet.to_string_lossy().replace('\'', "''")
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let session = crate::Engine::new()
            .load_spec(spec, analysis, None)
            .expect("load_spec")
            .session;
        let (profiles, tally) = session.profile_sources_counting_scans();
        assert_eq!(
            tally.statements.len(),
            3,
            "DESCRIBE + Pass 2 + Pass 3: {tally:?}"
        );
        assert!(
            tally
                .file_reads()
                .is_some_and(|s| s <= profile::SCANS_PER_SOURCE),
            "struct profiling must stay within SCANS_PER_SOURCE file reads: {tally:?}"
        );
        let cols = profiled_columns(&profiles[0].outcome);
        assert_eq!(
            cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["sku", "unit_price", "category"]
        );
        let cat = &cols[2];
        assert_eq!(cat.non_null, 3);
        assert_eq!(cat.nulls, 1);
        assert_eq!(cat.struct_fields.len(), 3);

        let name = &cat.struct_fields[0];
        assert_eq!(name.name, "category.name");
        assert_eq!(name.struct_path, vec!["category", "name"]);
        assert_eq!(name.sql_expr(), "\"category\".\"name\"");
        assert_eq!(name.non_null, 3);
        assert_eq!(name.nulls, 1);
        assert_eq!(name.distinct, 2);
        assert!(!name.distinct_approximate);
        assert_eq!(name.top.as_deref(), Some("Beverages"));
        assert_eq!(
            name.top_values,
            vec![
                TopValue {
                    value: "Beverages".into(),
                    count: 2
                },
                TopValue {
                    value: "Snacks".into(),
                    count: 1
                },
            ]
        );

        let margin = &cat.struct_fields[1];
        assert_eq!(margin.name, "category.margin");
        assert_eq!(margin.struct_path, vec!["category", "margin"]);
        assert_eq!(margin.non_null, 3);
        let m = margin
            .moments
            .as_ref()
            .expect("numeric struct field moments");
        assert_eq!(m.min, 1.0);
        assert_eq!(m.max, 100.0);

        let since = &cat.struct_fields[2];
        assert_eq!(since.name, "category.since");
        assert_eq!(since.struct_path, vec!["category", "since"]);
        assert!(
            since
                .temporal
                .as_ref()
                .and_then(|t| t.distribution.as_ref())
                .is_some(),
            "temporal struct field has 24-bin distribution"
        );

        let expanded = ColumnProfile::expand_struct_fields(cols);
        assert_eq!(
            expanded.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec![
                "sku",
                "unit_price",
                "category.name",
                "category.margin",
                "category.since"
            ]
        );

        let rebin = session
            .rebin_numeric_path(
                "products",
                "category.margin",
                &margin.struct_path,
                Some("\"category\".\"name\" = 'Beverages'"),
                RebinScale::Log,
            )
            .expect("rebin_numeric_path over struct field");
        assert_eq!(rebin.included, 2);
        assert_eq!(rebin.bins.iter().sum::<u64>(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
