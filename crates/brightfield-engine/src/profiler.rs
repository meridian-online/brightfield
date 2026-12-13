//! DuckDB source and column profiling, histogram distributions, and exact distinct-count passes.

use std::collections::BTreeMap;

use brightfield_sql::emit::{emit_sources, SourceKindTag};
use duckdb::arrow::record_batch::RecordBatch;
use duckdb::Connection;

use crate::profile::{
    self, ColumnMoments, ColumnProfile, Distribution, ProfileOutcome, ScanTally, SourceProfile,
};
use crate::semantic::{SemanticType, TypeSource, ValueCheck};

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
    /// distinct count (exact `count(DISTINCT)` for numeric columns;
    /// `approx_count_distinct` for non-numeric columns, re-checked exactly in the
    /// follow-up pass at or below [`profile::EXACT_DISTINCT_CEILING`]), and
    /// min/max for numeric and temporal types - plus the source row count once. Attached-database sources
    /// (`.duckdb`/`.db` ATTACH, and `ducklake:` catalog attaches) return
    /// [`ProfileOutcome::Unsupported`] without
    /// querying; a source whose DESCRIBE or aggregate fails returns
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
        let described: Vec<(String, String)> = profiler
            .describe_columns(name)?
            .into_iter()
            .filter(|(column, _)| columns.contains(column))
            .collect();
        match profiler.profile_described(name, &described, extra)? {
            (ProfileOutcome::Profiled { columns, .. }, extras) => Ok((columns, extras)),
            (ProfileOutcome::Failed(reason), _) => Err(reason),
            (ProfileOutcome::Unsupported, _) => Err("the source cannot be profiled".to_string()),
        }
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
    fn distribution_key(ask: &DistributionAsk) -> String {
        let q = escape_ident(&ask.column);
        if ask.distinct <= profile::VALUE_BAR_LIMIT {
            format!("CAST(\"{q}\" AS DOUBLE)")
        } else {
            let bins = profile::BIN_RESOLUTION;
            let last = bins - 1;
            let (lo, hi) = Self::extent_literals(ask.min, ask.max);
            format!(
                "coalesce(least(floor((CAST(\"{q}\" AS DOUBLE) - {lo}) \
                 / nullif({hi} - {lo}, 0) * {bins}), {last}), 0)"
            )
        }
    }

    fn distributions_sql(source: &str, asks: &[DistributionAsk]) -> Option<String> {
        if asks.is_empty() {
            return None;
        }
        let src = escape_ident(source);
        let entries: Vec<String> = asks
            .iter()
            .enumerate()
            .map(|(slot, ask)| {
                let q = escape_ident(&ask.column);
                let key = Self::distribution_key(ask);
                format!("CASE WHEN \"{q}\" IS NULL THEN NULL ELSE {{'c': {slot}, 'k': {key}}} END")
            })
            .collect();
        Some(format!(
            "SELECT CAST(u.c AS BIGINT) AS c, CAST(u.k AS DOUBLE) AS k, \
             CAST(count(*) AS BIGINT) AS n \
             FROM (SELECT unnest([{}]) AS u FROM \"{src}\") \
             WHERE u IS NOT NULL GROUP BY 1, 2 ORDER BY 1, 2",
            entries.join(", ")
        ))
    }

    /// Streaming follow-up pass when exact distinct re-checks are needed,
    /// either alone or alongside numeric distributions.
    ///
    /// Folds both numeric distribution buckets (`c >= 0`, `s = NULL`) and
    /// low-cardinality non-numeric keys (`c < 0`, `k = 0.0`, `s = key text`)
    /// into one streaming `unnest([...]) ... GROUP BY 1, 2, 3` over the source
    /// with no CTE materialisation: grouped state stays bounded by
    /// `BIN_RESOLUTION` per numeric column and about `EXACT_DISTINCT_CEILING`
    /// per re-checked column. The outer `GROUP BY 1, 2` counts distinct groups
    /// for negative slots and sums bucket counts for non-negative slots.
    fn distributions_and_distinct_sql(
        source: &str,
        asks: &[DistributionAsk],
        rechecks: &[ExactDistinctAsk],
    ) -> Option<String> {
        if rechecks.is_empty() {
            return None;
        }
        let src = escape_ident(source);
        let mut entries: Vec<String> = Vec::with_capacity(asks.len() + rechecks.len());
        for (slot, ask) in asks.iter().enumerate() {
            let q = escape_ident(&ask.column);
            let key = Self::distribution_key(ask);
            entries.push(format!(
                "CASE WHEN \"{q}\" IS NULL THEN NULL ELSE {{'c': {slot}::BIGINT, 'k': {key}, 's': NULL::VARCHAR}} END"
            ));
        }
        for (idx, ask) in rechecks.iter().enumerate() {
            let q = escape_ident(&ask.column);
            let slot = -(idx as i64) - 1;
            let text = if ask.is_blob {
                format!("hex(\"{q}\")")
            } else {
                format!("CAST(\"{q}\" AS VARCHAR)")
            };
            entries.push(format!(
                "CASE WHEN \"{q}\" IS NULL THEN NULL ELSE {{'c': {slot}::BIGINT, 'k': 0.0::DOUBLE, 's': {text}}} END"
            ));
        }
        Some(format!(
            "SELECT c, k, CAST(CASE WHEN c < 0 THEN count(*) ELSE sum(n) END AS BIGINT) AS n \
             FROM (\
                 SELECT CAST(u.c AS BIGINT) AS c, CAST(u.k AS DOUBLE) AS k, u.s AS s, count(*) AS n \
                 FROM (SELECT unnest([{}]) AS u FROM \"{src}\") \
                 WHERE u IS NOT NULL GROUP BY 1, 2, 3\
             ) \
             GROUP BY 1, 2 ORDER BY 1, 2",
            entries.join(", "),
        ))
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

    /// The profiles of the columns of `name`, in DESCRIBE order: the pass
    /// [`Session::profile_sources`] runs for one source.
    pub(crate) fn profile_table(&self, name: &str) -> ProfileOutcome {
        let columns = match self.describe_columns(name) {
            Ok(c) => c,
            Err(e) => return ProfileOutcome::Failed(e),
        };
        match self.profile_described(name, &columns, &[]) {
            Ok((outcome, _)) => outcome,
            Err(e) => ProfileOutcome::Failed(e),
        }
    }

    /// The aggregate pass over `columns` of `name` with `extra` riding it, then the
    /// distributions.
    fn profile_described(
        &self,
        name: &str,
        columns: &[(String, String)],
        extra: &[String],
    ) -> Result<(ProfileOutcome, Vec<Option<String>>), String> {
        // Bound per-statement column count so very wide tables avoid recursive
        // SQL parser/binder stack pressure in DuckDB while small tables still
        // execute as one aggregate pass and one distribution pass.
        const PROFILE_CHUNK_COLUMNS: usize = 64;
        let (mut outcome, extras) = if columns.len() <= PROFILE_CHUNK_COLUMNS {
            self.aggregate_source(name, columns, extra)?
        } else {
            let mut combined = Vec::with_capacity(columns.len());
            let mut row_count = 0;
            let mut extras_out = Vec::new();
            for (chunk_idx, chunk) in columns.chunks(PROFILE_CHUNK_COLUMNS).enumerate() {
                let chunk_extra = if chunk_idx == 0 { extra } else { &[] };
                let (chunk_outcome, chunk_extras) =
                    self.aggregate_source(name, chunk, chunk_extra)?;
                match chunk_outcome {
                    ProfileOutcome::Profiled {
                        row_count: rc,
                        columns: cols,
                    } => {
                        if chunk_idx == 0 {
                            row_count = rc;
                            extras_out = chunk_extras;
                        }
                        combined.extend(cols);
                    }
                    other => return Ok((other, chunk_extras)),
                }
            }
            (
                ProfileOutcome::Profiled {
                    row_count,
                    columns: combined,
                },
                extras_out,
            )
        };
        // The follow-up pass: numeric distributions (whose shape depends on
        // the exact distinct count from the aggregate above) and exact
        // `count(DISTINCT)` re-checks for low-cardinality non-numeric columns
        // whose estimate sits at or below `EXACT_DISTINCT_CEILING`. Packed
        // together into one statement per chunk so a table of <= 64 columns
        // still reads the source once in this pass.
        if let ProfileOutcome::Profiled { columns, .. } = &mut outcome {
            let asks = distribution_asks(columns);
            let rechecks = exact_distinct_asks(columns);
            let mut ask_pos = 0usize;
            let mut recheck_pos = 0usize;
            while ask_pos < asks.len() || recheck_pos < rechecks.len() {
                let ask_end = (ask_pos + PROFILE_CHUNK_COLUMNS).min(asks.len());
                let ask_chunk = &asks[ask_pos..ask_end];
                let room = PROFILE_CHUNK_COLUMNS - ask_chunk.len();
                let recheck_end = (recheck_pos + room).min(rechecks.len());
                let recheck_chunk = &rechecks[recheck_pos..recheck_end];
                ask_pos = ask_end;
                recheck_pos = recheck_end;

                if recheck_chunk.is_empty() {
                    if let Some(sql) = Session::distributions_sql(name, ask_chunk) {
                        let batches = self.query(&sql).map_err(|e| e.to_string())?;
                        for (ask, counted) in ask_chunk
                            .iter()
                            .zip(read_distributions(&batches, ask_chunk))
                        {
                            if let Some(moments) = columns[ask.at].moments.as_mut() {
                                moments.distribution = counted;
                            }
                        }
                    }
                } else if let Some(sql) =
                    Session::distributions_and_distinct_sql(name, ask_chunk, recheck_chunk)
                {
                    let batches = self.query(&sql).map_err(|e| e.to_string())?;
                    let (distributions, exact_counts) =
                        read_distributions_and_distinct(&batches, ask_chunk, recheck_chunk);
                    for (ask, counted) in ask_chunk.iter().zip(distributions) {
                        if let Some(moments) = columns[ask.at].moments.as_mut() {
                            moments.distribution = counted;
                        }
                    }
                    for (ask, exact) in recheck_chunk.iter().zip(exact_counts) {
                        if let Some(count) = exact {
                            columns[ask.at].distinct = count;
                        }
                    }
                }
            }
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
        columns: &[(String, String)],
        extra: &[String],
    ) -> Result<(ProfileOutcome, Vec<Option<String>>), String> {
        let mut selects: Vec<String> = vec!["CAST(count(*) AS BIGINT)".to_string()];
        // Per column: whether it contributed min/max cells, and what the type
        // source asked for. Both drive the read back below, which walks the
        // one result row by position.
        let mut gated: Vec<bool> = Vec::with_capacity(columns.len());
        // Per column: whether it contributed the moment cells below.
        let mut momented: Vec<bool> = Vec::with_capacity(columns.len());
        // Per column: whether it contributed the temporal quantile cell, and
        // whether it contributed the most-frequent-value cell.
        let mut dated: Vec<bool> = Vec::with_capacity(columns.len());
        let mut topped: Vec<bool> = Vec::with_capacity(columns.len());
        // Per column: whether it contributed the example value cell.
        let mut sampled: Vec<bool> = Vec::with_capacity(columns.len());
        // `Ok(())` — this column contributed a typing cell to the SELECT.
        // `Err(reason)` — the type source declined it, or there is none.
        let mut typed: Vec<Result<(), SemanticType>> = Vec::with_capacity(columns.len());
        for (col, ty) in columns {
            let q = escape_ident(col);
            let m = profile::is_moment_type(ty);
            selects.push(format!("CAST(count(\"{q}\") AS BIGINT)"));
            if !m {
                selects.push(format!("CAST(approx_count_distinct(\"{q}\") AS BIGINT)"));
            }
            let g = profile::is_min_max_type(ty);
            if g {
                selects.push(format!("CAST(min(\"{q}\") AS VARCHAR)"));
                selects.push(format!("CAST(max(\"{q}\") AS VARCHAR)"));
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
                selects.push(format!("CAST(avg(\"{q}\") AS DOUBLE)"));
                selects.push(format!(
                    "array_to_string(CAST(quantile_cont(\"{q}\", [0.05, 0.25, 0.5, 0.75, 0.95]) AS DOUBLE[]), '|')"
                ));
                selects.push(format!("CAST(stddev_samp(\"{q}\") AS DOUBLE)"));
                selects.push(format!("CAST(count(DISTINCT \"{q}\") AS BIGINT)"));
                selects.push(format!("CAST(min(\"{q}\") AS DOUBLE)"));
                selects.push(format!("CAST(max(\"{q}\") AS DOUBLE)"));
                selects.push(format!(
                    "CAST(skewness(CAST(\"{q}\" AS DOUBLE)) FILTER (WHERE isfinite(CAST(\"{q}\" AS DOUBLE)) AND abs(CAST(\"{q}\" AS DOUBLE)) < 1e100) AS DOUBLE)"
                ));
            }
            momented.push(m);
            // A date has bounds but no mean, so its receipt is the values the
            // quantiles land on, one VARCHAR cell holding all five, joined by `|`.
            let d = g && !m;
            if d {
                selects.push(format!(
                    "array_to_string(CAST(quantile_disc(\"{q}\", [0.05, 0.25, 0.5, 0.75, 0.95]) AS VARCHAR[]), '|')"
                ));
            }
            dated.push(d);
            // The most frequent value, by `approx_top_k` rather than `mode` or a
            // count per value: both of those hold the column's distinct values
            // in memory, and this holds a bounded few. Asking for ten and
            // keeping the first makes DuckDB track thirty candidates, so a
            // value over about a thirtieth of the rows is kept; asking for one
            // tracks three, which only holds a value over a third of them.
            let t = profile::is_top_type(ty);
            if t {
                selects.push(format!("CAST(approx_top_k(\"{q}\", 10)[1] AS VARCHAR)"));
            }
            topped.push(t);
            // One value from the column, for the column list to show in place
            // of its sparkline. `any_value` keeps the first non-null value the
            // scan reaches, one value of state whatever the column holds. It
            // is asked of the types the bounds and the most frequent value
            // are, which are the ones whose text cast cannot fail: a BLOB
            // that is not UTF-8 would fail the whole pass.
            let e = g || t;
            if e {
                selects.push(format!("CAST(any_value(\"{q}\") AS VARCHAR)"));
            }
            sampled.push(e);
            // The semantic pass rides HERE, in the aggregate that is already
            // being issued, rather than in a second scan beside it: FineType's
            // `finetype_profile` is a true DuckDB aggregate, so one extra term per
            // column costs one extra accumulator on the same pass over the
            // same rows.
            // A label already settled is not asked again, so no typing term
            // is issued for its column.
            let given = self
                .given_labels
                .and_then(|labels| labels.get(col))
                .map(|label| SemanticType::Labelled {
                    label: label.clone(),
                    confidence: 1.0,
                    check: ValueCheck::Given,
                });
            typed.push(match (given, self.type_source) {
                (Some(given), _) => Err(given),
                (None, None) => Err(SemanticType::NotAsked),
                (None, Some(src)) => match src.typing_expr(col, ty) {
                    Ok(expr) => {
                        selects.push(expr);
                        Ok(())
                    }
                    Err(reason) => Err(SemanticType::Unanswered { reason }),
                },
            });
        }
        selects.extend(extra.iter().map(|e| format!("CAST(({e}) AS VARCHAR)")));
        let sql = format!(
            "SELECT {} FROM \"{}\"",
            selects.join(", "),
            escape_ident(name)
        );
        let batches = self.query(&sql).map_err(|e| e.to_string())?;
        let batch = batches
            .into_iter()
            .find(|b| b.num_rows() > 0)
            .ok_or_else(|| "aggregate returned no rows".to_string())?;

        let row_count = profile::read_count(&batch, 0);
        let mut out = Vec::with_capacity(columns.len());
        let mut idx = 1usize;
        for (((((((col, ty), &g), &m), &d), &t), &e), asked) in columns
            .iter()
            .zip(gated.iter())
            .zip(momented.iter())
            .zip(dated.iter())
            .zip(topped.iter())
            .zip(sampled.iter())
            .zip(typed)
        {
            let non_null = profile::read_count(&batch, idx);
            idx += 1;
            let mut distinct = if m {
                0
            } else {
                let est = profile::read_count(&batch, idx);
                idx += 1;
                if non_null <= 1 {
                    non_null
                } else {
                    est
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
                let exact_distinct = profile::read_count(&batch, idx + 3);
                distinct = exact_distinct;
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
            let temporal = if d {
                let cell = profile::read_text(&batch, idx);
                idx += 1;
                let parts: Vec<&str> = cell.as_deref().unwrap_or("").split('|').collect();
                match parts[..] {
                    [p5, p25, median, p75, p95] => Some(profile::TemporalQuantiles {
                        p5: p5.to_string(),
                        p25: p25.to_string(),
                        median: median.to_string(),
                        p75: p75.to_string(),
                        p95: p95.to_string(),
                    }),
                    _ => None,
                }
            } else {
                None
            };
            let top = if t {
                let cell = profile::read_text(&batch, idx);
                idx += 1;
                cell
            } else {
                None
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
                    src.read_and_check(self.conn, name, col, cell.as_ref(), 0)
                }
            };
            out.push(ColumnProfile {
                name: col.clone(),
                type_name: ty.clone(),
                non_null,
                nulls: row_count.saturating_sub(non_null),
                distinct,
                min,
                max,
                semantic,
                moments,
                temporal,
                top,
                example,
            });
        }
        let extras = (idx..idx + extra.len())
            .map(|at| profile::read_text(&batch, at))
            .collect();
        Ok((
            ProfileOutcome::Profiled {
                row_count,
                columns: out,
            },
            extras,
        ))
    }
}

/// One numeric column the distribution pass counts, and everything the
/// aggregate pass already learned that deciding its shape needs.
///
/// Gathered before the statement is written because the statement covers every
/// counted column at once: the pass has to know which columns it is asking
/// about, and in what order, before it can read the one answer back apart.
struct DistributionAsk {
    /// Where the column sits in [`ProfileOutcome::Profiled`]'s `columns`.
    at: usize,
    /// The column's name, unquoted.
    column: String,
    /// [`ColumnMoments::min`], the bottom of the range buckets span.
    min: f64,
    /// [`ColumnMoments::max`], the top of it.
    max: f64,
    /// [`ColumnMoments::distinct`] — the EXACT count, which is what chooses
    /// between one bar per value and [`profile::BIN_RESOLUTION`] buckets.
    distinct: u64,
}

/// The numeric columns of a profiled source that have a distribution to count,
/// in profile order.
///
/// A column with no moments has no distribution defined over it. A column
/// whose bounds are not finite has no range to lay buckets across, and keeps
/// the empty distribution the aggregate pass gave it — the same two exclusions
/// the per-column statement made, in one place instead of at the call site.
fn distribution_asks(columns: &[ColumnProfile]) -> Vec<DistributionAsk> {
    columns
        .iter()
        .enumerate()
        .filter_map(|(at, column)| {
            let moments = column.moments.as_ref()?;
            (moments.min.is_finite() && moments.max.is_finite()).then(|| DistributionAsk {
                at,
                column: column.name.clone(),
                min: moments.min,
                max: moments.max,
                distinct: moments.distinct,
            })
        })
        .collect()
}

/// One non-numeric column whose approximate distinct count fell at or below
/// [`profile::EXACT_DISTINCT_CEILING`] and is re-checked with an exact distinct
/// count in the follow-up pass.
struct ExactDistinctAsk {
    /// Where the column sits in [`ProfileOutcome::Profiled`]'s `columns`.
    at: usize,
    /// The column's name, unquoted.
    column: String,
    /// Binary columns encode via `hex(...)` so non-UTF-8 bytes stay lossless.
    is_blob: bool,
}

/// Non-numeric columns with more than one non-null row whose initial
/// `approx_count_distinct` estimate is at or below
/// [`profile::EXACT_DISTINCT_CEILING`], in profile order.
fn exact_distinct_asks(columns: &[ColumnProfile]) -> Vec<ExactDistinctAsk> {
    columns
        .iter()
        .enumerate()
        .filter(|(_, column)| {
            !profile::is_moment_type(&column.type_name)
                && column.non_null > 1
                && column.distinct <= profile::EXACT_DISTINCT_CEILING
        })
        .map(|(at, column)| {
            let upper = column.type_name.trim().to_ascii_uppercase();
            let base = upper.split('(').next().unwrap_or(&upper).trim();
            ExactDistinctAsk {
                at,
                column: column.name.clone(),
                is_blob: matches!(base, "BLOB" | "BYTEA"),
            }
        })
        .collect()
}

/// Read the one `GROUP BY` the distribution pass issued into one
/// [`Distribution`] per ask, in the order of `asks`.
///
/// The statement emits `(column slot, key, count)`, where the slot is the
/// ask's position in `asks` and the key is whichever of the two shapes that
/// ask chose — so this reads back the same branch that wrote it, column by
/// column.
///
/// A slot no ask claims is dropped rather than trusted: the statement is
/// written from this same list, so an out-of-range slot means the statement
/// and the read have come apart, and inventing a column for it would put
/// counts on a band that never asked for them.
fn read_distributions(batches: &[RecordBatch], asks: &[DistributionAsk]) -> Vec<Distribution> {
    read_distributions_and_distinct(batches, asks, &[]).0
}

/// Read a combined follow-up pass: non-negative `c` slots feed `asks` and
/// negative `c` slots (`-1`, `-2`, ...) feed `rechecks`.
fn read_distributions_and_distinct(
    batches: &[RecordBatch],
    asks: &[DistributionAsk],
    rechecks: &[ExactDistinctAsk],
) -> (Vec<Distribution>, Vec<Option<u64>>) {
    use duckdb::arrow::array::Array;

    let mut out: Vec<Distribution> = asks
        .iter()
        .map(|ask| {
            if ask.distinct <= profile::VALUE_BAR_LIMIT {
                Distribution::Values(Vec::new())
            } else {
                Distribution::Bins(vec![0u64; profile::BIN_RESOLUTION])
            }
        })
        .collect();
    let mut exact_counts: Vec<Option<u64>> = vec![None; rechecks.len()];

    for batch in batches {
        let Some(slots) = batch
            .column(0)
            .as_any()
            .downcast_ref::<duckdb::arrow::array::Int64Array>()
        else {
            continue;
        };
        let Some(keys) = batch
            .column(1)
            .as_any()
            .downcast_ref::<duckdb::arrow::array::Float64Array>()
        else {
            continue;
        };
        let Some(counts) = batch
            .column(2)
            .as_any()
            .downcast_ref::<duckdb::arrow::array::Int64Array>()
        else {
            continue;
        };
        for row in 0..batch.num_rows() {
            if slots.is_null(row) || keys.is_null(row) || counts.is_null(row) {
                continue;
            }
            let raw_slot = slots.value(row);
            let count = counts.value(row).max(0) as u64;
            if raw_slot < 0 {
                if let Some(idx) = raw_slot
                    .checked_add(1)
                    .and_then(i64::checked_neg)
                    .and_then(|v| usize::try_from(v).ok())
                {
                    if let Some(entry) = exact_counts.get_mut(idx) {
                        *entry = Some(count);
                    }
                }
                continue;
            }
            let Ok(slot) = usize::try_from(raw_slot) else {
                continue;
            };
            let Some(distribution) = out.get_mut(slot) else {
                continue;
            };
            match distribution {
                Distribution::Values(values) => values.push((keys.value(row), count)),
                Distribution::Bins(bins) => {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let at = keys.value(row).max(0.0) as usize;
                    if let Some(bin) = bins.get_mut(at) {
                        *bin = bin.saturating_add(count);
                    }
                }
            }
        }
    }
    (out, exact_counts)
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
}
