//! Mark SQL emission, DuckDB execution, unsampled fact measurement, and primitive count estimates.

use std::sync::Arc;

use brightfield_spec::ast::Spec;
use brightfield_spec::transform::is_computed_column;
use brightfield_sql::bar_sums::BarSumPass;
use brightfield_sql::binding::{EmittedQuery, ParamValues};
use brightfield_sql::emit::{emit_query_keyed, without_filter_by};
use brightfield_sql::ir::{SampleRate, SelectionPredicate};
use brightfield_sql::passes::Pass;
use duckdb::arrow::compute::cast;
use duckdb::arrow::datatypes::SchemaRef;
use duckdb::arrow::datatypes::{DataType, Schema, TimeUnit};
use duckdb::arrow::record_batch::RecordBatch;

use crate::error::EngineError;
use crate::facts::{
    band_columns, categorical_columns, facet_columns, number_extent_sql, positional_columns,
    read_categories, read_facet_values, read_mark_facts, read_number_extent, MarkFacts,
};

use super::load::error_is_network_shaped;
use super::{CachedStatement, Session};

/// The rows past which a stacked bar is added up in SQL even when the session
/// samples nothing, and the most marks a bar added up may draw. Ten times
/// fewer than a page can draw, so a bar never spends the page's budget.
const SUMMED_BAR_ROWS: u64 = 10_000;

/// What [`Session::bar_sum_marks`] measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BarSumCounts {
    /// The rows the bar stacks.
    rows: u64,
    /// The marks it draws once they are added up.
    marks: u64,
}

/// Whether `cause` says the statement was cancelled, as a newer interaction
/// does to the query in flight.
fn error_is_interrupt(cause: &duckdb::Error) -> bool {
    cause.to_string().to_lowercase().contains("interrupt")
}

impl Session {
    /// Emit the SQL query that [`Self::execute_mark`] would run for `index`
    /// under the session's current param, selection, and navigation state,
    /// without executing it. A stacked bar's rows are counted first, once per
    /// statement, because the count decides which query it gets.
    ///
    /// # Errors
    ///
    /// Propagates query-emission failures as [`EngineError::EmitFailed`], and
    /// a count that was cancelled or lost its connection.
    pub fn emitted_sql_for_mark(&self, index: usize) -> Result<String, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        self.emit_for_mark(index, params, selections_ref)
            .map(|eq| eq.sql)
    }

    /// Execute a single mark's query by its depth-first index.
    ///
    /// Uses the current param_state and selection_state for query emission,
    /// so marks see the latest param values (set via propagate_param) and
    /// the latest selection predicates (set via propagate_selection).
    pub fn execute_mark(&mut self, index: usize) -> Result<Vec<RecordBatch>, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let emitted = self.emit_for_mark(index, params, selections_ref)?;

        let mark_kind = self.mark_kind_at(index);
        self.execute_emitted(index, &mark_kind, &emitted)
    }

    /// The rows the mark at `index` would draw if its `filterBy` were not
    /// written, under the parameters and the zoom in force. `None` when the
    /// mark names no selection, or the selection leaves its query as it is.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_mark`].
    pub fn execute_mark_unselected(
        &mut self,
        index: usize,
    ) -> Option<Result<Vec<RecordBatch>, EngineError>> {
        let spec = without_filter_by(&self.spec, index)?;
        let params = (!self.param_state.is_empty()).then_some(&self.param_state);
        let emitted = match self.emit_for_mark_in(&spec, index, params, None) {
            Ok(emitted) => emitted,
            Err(e) => return Some(Err(e)),
        };
        if self
            .emitted_sql_for_mark(index)
            .is_ok_and(|sql| sql == emitted.sql)
        {
            return None;
        }
        let mark_kind = self.mark_kind_at(index);
        Some(self.execute_emitted_unrecorded(index, &mark_kind, &emitted))
    }

    /// The Arrow schema this mark's own draw query reports, without needing a
    /// single matching row: DuckDB's `Arrow::get_schema` reads the prepared
    /// statement's own result columns, so this is exact even when [`Self::execute_mark`]
    /// on the same query just returned zero batches for it.
    ///
    /// The one caller is the shell's empty-under-navigation fallback: a plot
    /// whose navigated extent has no rows beneath it still needs its marks'
    /// real column types to build a genuinely empty [`RecordBatch`] the
    /// render path can lay axes out from — guessing a type would risk a
    /// renderer's own downcast on a column the query did not supply.
    ///
    /// Goes through `emit_for_mark`, so it carries the SAME
    /// navigation passes, params and selections `execute_mark` would — the
    /// schema asked for here is the schema THAT query would have returned,
    /// not a second guess at it.
    ///
    /// `&self`, deliberately, as [`Self::step_rows_count`] and
    /// [`Self::distinct_values`]: it bypasses the plan cache and the
    /// SQL→batches cache, so asking for a schema does not touch either one.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_mark`]: emit failure for an inline/data-less mark,
    /// or a classified [`EngineError`] if DuckDB rejects the query.
    pub fn mark_schema(&self, index: usize) -> Result<SchemaRef, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let emitted = self.emit_for_mark(index, params, selections_ref)?;
        let mark_kind = self.mark_kind_at(index);
        crate::query_arrow_schema(&self.conn, &emitted.sql)
            .map_err(|e| self.classify_query_failure(index, &mark_kind, emitted.sql.clone(), e))
    }

    /// The one emit site every chart execution path goes through, so a re-query
    /// cannot silently drop the sample the first paint applied — nor the extent
    /// the last navigation gesture settled on.
    ///
    /// # Errors
    ///
    /// [`EngineError::EmitFailed`], or the failure of the count that decides
    /// whether a stacked bar is added up ([`Self::bar_sum_marks`]).
    pub(super) fn emit_for_mark(
        &self,
        index: usize,
        params: Option<&ParamValues>,
        selections: Option<&[SelectionPredicate]>,
    ) -> Result<EmittedQuery, EngineError> {
        self.emit_for_mark_in(&self.spec, index, params, selections)
    }

    /// [`Self::emit_for_mark`] over `spec`, which is the session's own but for
    /// what a mark is filtered by.
    fn emit_for_mark_in(
        &self,
        spec: &Spec,
        index: usize,
        params: Option<&ParamValues>,
        selections: Option<&[SelectionPredicate]>,
    ) -> Result<EmittedQuery, EngineError> {
        self.require_extensions(index)?;
        let mut passes = self.navigation_passes(index);
        let mut sample = self.sample;
        if self.sums_bar_rows(index, params)? {
            if let Some(pass) = self.bar_sum_pass(index, params) {
                passes.push(Box::new(pass));
                sample = None;
            }
        }
        emit_query_keyed(
            spec,
            index,
            params,
            selections,
            &passes,
            sample,
            &self.source_facts,
        )
        .map_err(|cause| EngineError::EmitFailed { cause })
    }

    /// The pass that adds up the rows of the bar or area at `index`, or `None`
    /// when the mark does not stack its rows.
    fn bar_sum_pass(&self, index: usize, params: Option<&ParamValues>) -> Option<BarSumPass> {
        let marks = brightfield_sql::emit::collect_marks(&self.spec);
        let facets = brightfield_sql::emit::enclosing_plot_facets(&self.spec, index);
        let plot_offset = brightfield_sql::emit::enclosing_plot_stack_offset(&self.spec, index);
        BarSumPass::for_mark(marks.get(index)?, params, &facets, plot_offset)
    }

    /// Whether the bar or area at `index` has its rows added up in SQL, rather
    /// than drawn one by one or sampled. What holds for a bar here holds for the
    /// places along an area whose series stack.
    ///
    /// A stacked bar ends at the total of its rows, so a bar over one row in
    /// sixteen ends at about a sixteenth of it, and nothing on the chart says
    /// so. Adding the rows up in SQL draws the whole total from as many rows
    /// as there are categories and colours.
    ///
    /// See [`Self::bar_sum_marks`] for which bars qualify. One that does is
    /// added up when the session has a rate, and when it holds more than
    /// [`SUMMED_BAR_ROWS`] rows even without one, so that a large bar takes no
    /// part in choosing the rate for the marks beside it.
    ///
    /// # Errors
    ///
    /// As [`Self::bar_sum_marks`].
    fn sums_bar_rows(
        &self,
        index: usize,
        params: Option<&ParamValues>,
    ) -> Result<bool, EngineError> {
        Ok(self
            .bar_sum_marks(index, params)?
            .is_some_and(|counts| self.sample.is_some() || counts.rows > SUMMED_BAR_ROWS))
    }

    /// The rows of the bar at `index` and the marks it draws once they are
    /// added up, or `None` when adding them up is no use: the mark is not a
    /// stacked bar, it would still draw more than [`SUMMED_BAR_ROWS`] marks,
    /// or it has nearly a category a row. A statement DuckDB refuses (a value
    /// that is not a number) answers `None` as well.
    ///
    /// Measured once per statement, over the mark's rows before any brush or
    /// zoom, so a gesture asks nothing. Kept by mark, so that dragging a
    /// parameter the statement names replaces the answer.
    ///
    /// # Errors
    ///
    /// A count that was cancelled or lost its connection. The bar's size is
    /// then unknown: drawn row by row it could be more marks than the renderer
    /// takes, and sampled or summed it could disagree with the plot's notice.
    /// So the mark's query has failed, as it would have had the bar's own rows
    /// not been read. The error is not kept, and the next draw counts again.
    fn bar_sum_marks(
        &self,
        index: usize,
        params: Option<&ParamValues>,
    ) -> Result<Option<BarSumCounts>, EngineError> {
        let Some(pass) = self.bar_sum_pass(index, params) else {
            return Ok(None);
        };
        let emit = |passes: &[Box<dyn Pass>]| {
            emit_query_keyed(
                &self.spec,
                index,
                params,
                None,
                passes,
                None,
                &self.source_facts,
            )
        };
        let (Ok(rows), Ok(sums)) = (emit(&[]), emit(&[Box::new(pass)])) else {
            return Ok(None);
        };
        let (rows, sums) = (rows.sql, sums.sql);
        let known = match self.bar_sums.borrow().get(&index) {
            Some((statement, counts)) if *statement == sums => Some(*counts),
            _ => None,
        };
        let counts = if let Some(counts) = known {
            counts
        } else {
            let sql = format!(
                "SELECT (SELECT count(*) FROM ({rows}) AS __bf_bar_rows), \
                 (SELECT count(*) FROM ({sums}) AS __bf_sums)"
            );
            self.record_scan(&sql);
            let counts = self.conn.query_row(&sql, [], |row| {
                Ok(BarSumCounts {
                    rows: row.get(0)?,
                    marks: row.get(1)?,
                })
            });
            let counts = match counts {
                Ok(counts) => Some(counts),
                Err(e) if error_is_interrupt(&e) || error_is_network_shaped(&e) => {
                    let mark_kind = self.mark_kind_at(index);
                    return Err(self.classify_query_failure(index, &mark_kind, sql, e));
                }
                Err(e) => {
                    eprintln!("warning: cannot add up the rows of mark {index}: {e}");
                    None
                }
            };
            self.bar_sums.borrow_mut().insert(index, (sums, counts));
            counts
        };
        Ok(counts.filter(|c| c.marks <= SUMMED_BAR_ROWS && c.marks.saturating_mul(2) <= c.rows))
    }

    /// What a sampled mark's plot needs to stay honest: the row count the
    /// query would have returned unsampled, and the positional domains it
    /// would have spanned.
    ///
    /// **Why the domains, and not just the count.** A continuous domain is
    /// inferred client-side by walking the drawn batch. Draw one row in
    /// sixteen and the inferred extent shrinks toward the interior, so the
    /// axis ticks move — and the brush inverts through those same scales, so a
    /// drag on a sampled plot would dispatch a different interval to every
    /// other plot than the same drag on the complete one. That would also make
    /// a sampled chart distinguishable from a complete one for entirely the
    /// wrong reason: the sign-off is about whether the treatment reads, not
    /// about whether the axes moved.
    ///
    /// Returns `None` when the session is not sampling, so an unsampled
    /// chart's emitted SQL **and its query count** are byte-unchanged — the
    /// extra query exists only where a sample does.
    ///
    /// **And `None` for a mark the rate did not actually reach.** A session
    /// rate is set on the session, but the emitter applies the clause only to
    /// non-aggregating plans: an aggregating mark's rows are bins, and sampling
    /// bins is not sampling data. Facts returned for such a mark come back with
    /// `rows` equal to the drawn count, and the caller draws
    /// `SAMPLED — 100 of 100 rows drawn` across a plot that was never sampled —
    /// a notice that is false in the direction this whole device exists to make
    /// impossible. So the question is asked of the EMITTER rather than
    /// re-derived here: thread the rate, thread nothing, and compare. Equal SQL
    /// means the clause did not apply, and there is no sample to be honest
    /// about. A guard that re-implemented `plan_aggregates` would be one
    /// refactor away from disagreeing with it silently.
    ///
    /// **Measured once per statement, not once per call.** A pan or a zoom
    /// re-composites the picture at the new frame long before the gesture
    /// settles, and each of those repaints asks this. The measurement is over
    /// the unsampled rows by construction — that is what makes it the answer
    /// a sample cannot give — so repeating it per frame is the
    /// difference between a gesture that reads as navigation and one that
    /// reads as a stall. The statement emitted below IS the fingerprint —
    /// the mark's source, its static filter, the live selection predicate,
    /// the interpolated params and the session's navigation extent all reach
    /// the measurement through that text, so a fact set is served back for
    /// exactly as long as the text is unchanged. What the text does not carry
    /// is which channels the facts are measured on;
    /// `Session::invalidate_derived_state` holds that half, and says why.
    ///
    /// # Errors
    /// Returns the DuckDB error if the facts query fails.
    pub fn unsampled_mark_facts(&mut self, index: usize) -> Option<Result<MarkFacts, EngineError>> {
        self.measure_mark_facts(index, None)
    }

    /// [`Self::unsampled_mark_facts`] for the rows
    /// [`Self::execute_mark_unselected`] draws a sample of. `None` when the
    /// mark names no selection, and where that one answers `None`.
    ///
    /// # Errors
    ///
    /// As [`Self::unsampled_mark_facts`].
    pub fn unselected_mark_facts(
        &mut self,
        index: usize,
    ) -> Option<Result<MarkFacts, EngineError>> {
        self.sample?;
        let spec = without_filter_by(&self.spec, index)?;
        self.measure_mark_facts(index, Some(&spec))
    }

    /// The facts of the mark at `index`: under its selection, or over
    /// `unselected`, the session's spec with that mark's `filterBy` taken off.
    /// The two answers are kept apart, so a chart its selection has emptied
    /// asks for neither again as it is redrawn.
    fn measure_mark_facts(
        &mut self,
        index: usize,
        unselected: Option<&Spec>,
    ) -> Option<Result<MarkFacts, EngineError>> {
        self.sample?;
        let kept_as = (index, unselected.is_some());
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        // A bar whose rows are added up is drawn from all of them. A bar that
        // was drawn has its count kept, so this is the answer the draw had.
        match self.sums_bar_rows(index, params) {
            Ok(true) => return None,
            Ok(false) => {}
            Err(e) => return Some(Err(e)),
        }
        // A mark without its selection is asked for as
        // [`Self::execute_mark_unselected`] asks, passing no selection. A
        // `highlight` would otherwise write the live one into the statement,
        // and each move of a brush would measure the same rows again
        // (`a_moving_brush_does_not_re_measure_the_facts_without_it`).
        let selections = match unselected {
            Some(_) => Vec::new(),
            None => self.selection_predicates_for_emit(),
        };
        let selections_ref = (!selections.is_empty()).then_some(selections.as_slice());
        // Emitted with NO rate: this is the picture the sample is a sample OF.
        // The navigation passes are carried on BOTH sides of the comparison
        // below — the question is whether the RATE reached this mark, and a
        // navigated plot whose extent appeared on only one side would answer it
        // by accident.
        let nav = self.navigation_passes(index);
        let spec = unselected.unwrap_or(&self.spec);
        let unsampled = match emit_query_keyed(
            spec,
            index,
            params,
            selections_ref,
            &nav,
            None,
            &self.source_facts,
        ) {
            Ok(eq) => eq,
            Err(e) => return Some(Err(EngineError::EmitFailed { cause: e })),
        };
        // Did the rate reach this mark at all? Same emitter, same passes, one
        // with the rate and one without.
        match self.emit_for_mark_in(spec, index, params, selections_ref) {
            Ok(sampled) if sampled.sql == unsampled.sql => return None,
            Ok(_) => {}
            Err(e) => return Some(Err(e)),
        }
        let (x_col, y_col) = positional_columns(&self.spec, index);
        // An area or unbinned rect whose series stack reaches their totals,
        // not its rows' values. Rows with no place are not drawn, so they are
        // no part of a total.
        let stacked_marks = brightfield_sql::emit::collect_marks(&self.spec);
        let plot_offset = brightfield_sql::emit::enclosing_plot_stack_offset(&self.spec, index);
        let stacked = stacked_marks.get(index).and_then(|mark| {
            let rect = brightfield_spec::analysis::stacked_rect(mark, params, plot_offset);
            let stack = brightfield_spec::analysis::stacked_area(mark, params).or(rect.clone())?;
            let places = if rect.is_some() {
                let (lo_key, hi_key) = if stack.value_key == "y" {
                    ("x1", "x2")
                } else {
                    ("y1", "y2")
                };
                if mark.options.contains_key(lo_key) || mark.options.contains_key(hi_key) {
                    let cols: Vec<String> = [lo_key, hi_key]
                        .into_iter()
                        .filter(|k| {
                            !matches!(
                                mark.options.get(*k),
                                Some(brightfield_spec::ast::ValueOrParamRef::Value(
                                    brightfield_spec::ast::SpecValue::Transform(t)
                                )) if t.expr.aggregates()
                            )
                        })
                        .filter_map(|k| brightfield_spec::transform::channel_output(mark, k))
                        .map(|o| format!("\"{}\"", o.column.replace('"', "\"\"")))
                        .collect();
                    (!cols.is_empty()).then_some(cols)
                } else {
                    None
                }
            } else {
                None
            };
            let explicit_offset = match mark.options.get("offset") {
                Some(brightfield_spec::ast::ValueOrParamRef::Value(v)) => Some(v),
                Some(brightfield_spec::ast::ValueOrParamRef::Param(p)) => {
                    params.and_then(|held| held.get(&p.0))
                }
                None => None,
            }
            .and_then(brightfield_spec::layout::read_stack_offset);
            let effective_offset = explicit_offset.or_else(|| {
                if matches!(
                    mark.kind,
                    brightfield_spec::vocab::MarkKind::Rect
                        | brightfield_spec::vocab::MarkKind::RectX
                        | brightfield_spec::vocab::MarkKind::RectY
                ) {
                    (plot_offset == brightfield_spec::layout::StackOffset::Normalize)
                        .then_some(brightfield_spec::layout::MarkStackOffset::Normalize)
                } else {
                    None
                }
            });
            let shifted_offset = matches!(
                effective_offset,
                Some(
                    brightfield_spec::layout::MarkStackOffset::Normalize
                        | brightfield_spec::layout::MarkStackOffset::Center
                        | brightfield_spec::layout::MarkStackOffset::Wiggle
                )
            );
            Some((usize::from(stack.value_key == "y"), places, shifted_offset))
        });
        let mut projections = vec!["count(*) AS \"__bf_rows\"".to_string()];
        for (i, col) in [&x_col, &y_col].into_iter().enumerate() {
            let fallback_place = if i == 0 { &y_col } else { &x_col };
            let stack_for_axis = stacked.as_ref().filter(|(si, _, _)| *si == i);
            let places: Vec<String> = match stack_for_axis {
                Some((_, Some(cols), _)) => cols.clone(),
                Some((_, None, _)) => fallback_place.clone().into_iter().collect(),
                None => Vec::new(),
            };
            if stack_for_axis.is_some_and(|(_, _, shifted)| *shifted) {
                // Shifted or normalised stack offsets (`normalize`, `center`,
                // `wiggle`) do not span raw summed totals; omit raw extent
                // projections so `apply_unsampled_domains` leaves the drawn
                // offset scale intact.
                continue;
            }
            if let (Some(value), false) = (col, places.is_empty()) {
                let keys: String = facet_columns(&self.spec, index)
                    .into_iter()
                    .map(|(_, facet)| format!(", {facet}"))
                    .collect();
                let not_null = places
                    .iter()
                    .map(|p| format!("{p} IS NOT NULL"))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                let group = places.join(", ");
                let totals = format!(
                    "(SELECT sum(__bf_v) FILTER (WHERE isfinite(__bf_v)) AS total FROM \
                     (SELECT *, TRY_CAST({value} AS DOUBLE) AS __bf_v FROM ({}) AS __bf_stack \
                      WHERE {not_null}) \
                     GROUP BY {group}{keys}, __bf_v < 0)",
                    unsampled.sql
                );
                projections.push(format!(
                    "(SELECT min(total) FROM {totals}) AS \"__bf_lo{i}\", \
                     (SELECT max(total) FROM {totals}) AS \"__bf_hi{i}\""
                ));
            } else if let Some(col) = col {
                // TRY_CAST, not CAST: a categorical positional column is a
                // perfectly ordinary thing to plot, and its min/max are not
                // numbers. Nulls here mean "no continuous domain to restore",
                // which is the truth, rather than a failed query.
                projections.push(format!(
                    "min(TRY_CAST({col} AS DOUBLE)) AS \"__bf_lo{i}\", \
                     max(TRY_CAST({col} AS DOUBLE)) AS \"__bf_hi{i}\""
                ));
            }
        }
        let sql = format!(
            "SELECT {} FROM ({}) AS __bf_facts",
            projections.join(", "),
            unsampled.sql
        );
        // Already measured by this exact statement, which holds the mark's own and
        // says whether its values are measured as totals. The lookup sits AFTER the
        // rate comparison above rather than before it, so a mark the rate stops
        // reaching still returns `None` from the one place that decides it —
        // an entry left over from when the mark was sampled cannot answer for a
        // mark that no longer is.
        if let Some((_, facts)) = self
            .facts_cache
            .get(&kept_as)
            .filter(|(statement, _)| *statement == sql)
        {
            return Some(Ok(facts.clone()));
        }
        self.preagg.log_sql(&sql);
        self.record_scan(&sql);
        let mut out =
            match read_mark_facts(&self.conn, &sql, index, x_col.is_some(), y_col.is_some()) {
                Ok(f) => f,
                Err(e) => return Some(Err(e)),
            };

        // The colour channels' unsampled value sets, one statement each and
        // each one's failure confined to its own channel.
        //
        // Separate statements, not extra projections on the query above, for a
        // reason the shape of the failure makes plain: a mark whose `fill` is
        // the literal `steelblue` would make THAT query unbindable, the caller
        // treats a facts error as "no facts", and a plot that really is sampled
        // would then draw with no notice at all. A per-channel statement fails
        // the channel and nothing else, so the worst case is the refusal that
        // stands today.
        //
        // `typeof(...) = 'VARCHAR'` is a filter rather than a guard around the
        // query: a non-string column yields no rows, which is exactly "no
        // categorical domain to restore" and needs no separate probe. A numeric
        // colour column is not built from a list of categories but runs between
        // the ends of its rows, so the empty answer is what asks for those
        // ends. Asked second, the extent costs a string column no scan and a
        // literal colour no second warning.
        for (channel, col) in categorical_columns(&self.spec, index) {
            let sql = format!(
                "SELECT DISTINCT {col} AS \"__bf_cat\" FROM ({}) AS __bf_cats \
                 WHERE {col} IS NOT NULL AND typeof({col}) = 'VARCHAR'",
                unsampled.sql
            );
            self.preagg.log_sql(&sql);
            self.record_scan(&sql);
            match read_categories(&self.conn, &sql, index) {
                Ok(cats) if !cats.is_empty() => out.categories.push((channel, cats)),
                Ok(_) => {
                    let sql = number_extent_sql(&col, &unsampled.sql);
                    self.preagg.log_sql(&sql);
                    self.record_scan(&sql);
                    match read_number_extent(&self.conn, &sql, index) {
                        Ok(Some(extent)) => out.ramp_extents.push((channel, extent)),
                        Ok(None) => {}
                        Err(e) => {
                            eprintln!("warning: unsampled colour extent for mark {index}: {e}");
                        }
                    }
                }
                Err(e) => eprintln!("warning: unsampled categories for mark {index}: {e}"),
            }
        }

        // The unsampled category ORDER of each channel a band scale can be
        // inferred for. A band scale's category order is where the marks are —
        // its index in the list is the slot the category occupies along the
        // axis — so the set the colour query returns puts nothing back.
        //
        // The order is taken in SQL rather than by de-duplicating the column
        // client-side, and that is the only reason this is not the query above
        // with the DISTINCT removed: reading the order client-side means
        // reading every row of a table the sample exists to avoid materialising.
        // `row_number() OVER ()` numbers the unsampled rows as they arrive, the
        // group-by keeps each category's first number, and the outer sort turns
        // those into the order the complete render's own first-appearance walk
        // over the drawn batch would have produced. An `ORDER BY` inside the
        // aggregate would express the same thing in one clause and is
        // deliberately not used: an aggregate-level ORDER BY reads out of bounds
        // through DuckDB's C API (duckdb#21537).
        //
        // Per-channel statements and the `typeof(...) = 'VARCHAR'` filter for
        // the reasons above, and the filter buys more here: a channel's type is
        // fixed by the plan, so on a numeric column the optimiser folds the
        // predicate away and the whole subtree becomes EMPTY_RESULT. A
        // continuous scatter therefore pays for no scan at all.
        for (channel, col) in band_columns(&self.spec, index) {
            let sql = format!(
                "SELECT \"__bf_cat\" FROM (\
                   SELECT \"__bf_cat\", min(\"__bf_rn\") AS \"__bf_first\" FROM (\
                     SELECT \"__bf_cat\", row_number() OVER () AS \"__bf_rn\" FROM (\
                       SELECT {col} AS \"__bf_cat\" FROM ({}) AS __bf_band \
                       WHERE {col} IS NOT NULL AND typeof({col}) = 'VARCHAR'\
                     ) AS __bf_seq\
                   ) AS __bf_win GROUP BY \"__bf_cat\"\
                 ) AS __bf_ord ORDER BY \"__bf_first\"",
                unsampled.sql
            );
            self.preagg.log_sql(&sql);
            self.record_scan(&sql);
            match read_categories(&self.conn, &sql, index) {
                Ok(cats) if !cats.is_empty() => out.band_categories.push((channel, cats)),
                Ok(_) => {}
                Err(e) => eprintln!("warning: unsampled band order for mark {index}: {e}"),
            }
        }

        // The values a split plot has a panel for, in the column's own type: a
        // year or a time splits a chart as well as a name does. Rows with no value
        // have a panel too, so that is one of the values.
        for (side, col) in facet_columns(&self.spec, index) {
            let sql = format!(
                "SELECT DISTINCT {col} AS \"__bf_cat\" FROM ({}) AS __bf_facets",
                unsampled.sql
            );
            self.preagg.log_sql(&sql);
            self.record_scan(&sql);
            match read_facet_values(&self.conn, &sql, index) {
                Ok(batches) => out
                    .facet_values
                    .extend(batches.into_iter().map(|batch| (side.clone(), batch))),
                Err(e) => eprintln!("warning: unsampled split of mark {index}: {e}"),
            }
        }

        // A per-channel statement that failed left a warning and no entry, and
        // the fact set is cached with that gap in it. That is the same answer
        // the next call would compute, and re-running a statement DuckDB has
        // just refused would spend the whole measurement to arrive back here.
        self.facts_cache.insert(kept_as, (sql, out.clone()));
        Some(Ok(out))
    }

    /// How many row-level primitives this spec would draw **before anything is
    /// executed** — the input a sampling policy decides on.
    ///
    /// # What is counted
    ///
    /// One primitive per materialised row of each ROW-LEVEL mark, summed. An
    /// aggregating mark contributes none — its rows are bins, its picture is
    /// O(bins), and the emitter refuses to sample it anyway. A dot mark across
    /// two views is two marks and therefore two primitives per row. A stacked
    /// bar whose rows are added up in SQL adds one primitive a sum.
    ///
    /// Which marks are row-level is asked of the EMITTER rather than
    /// re-derived: the plan is emitted with a rate and without, and the mark is
    /// row-level exactly when the two differ. That is the same question
    /// [`Self::unsampled_mark_facts`] asks, and asking it the same way is what
    /// keeps the count that drives the policy in step with the marks the policy
    /// will actually sample.
    ///
    /// # What it costs
    ///
    /// One `count(*)` per row-level mark, over that mark's own unsampled query.
    /// An aggregate, not a materialisation: DuckDB streams it, so no result set
    /// is built and thrown away. These go straight to the connection and are
    /// not recorded in [`Self::duckdb_execute_count`], which counts the queries
    /// marks are DRAWN from.
    ///
    /// # Errors
    ///
    /// The emit or DuckDB error of the first mark whose rows cannot be counted.
    /// A failed count of a stacked bar's summed rows is not one: the bar's own
    /// rows are counted in its place. A caller that cannot get a count has no
    /// basis to sample and should draw complete.
    pub fn drawn_primitive_estimate(&self) -> Result<u64, EngineError> {
        // Any rate at all: the comparison asks whether the clause REACHED the
        // mark, and the emitter's guard on that is `plan_aggregates`, which does
        // not consult the rate.
        let probe = SampleRate::from_exponent(1).expect("1 is inside SampleRate::MAX_EXPONENT");
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };

        let mut total = 0_u64;
        for index in 0..self.mark_index_map.len() {
            // A bar added up whatever the rate draws its sums, not its rows. When
            // the count that says so fails, its rows are counted below instead.
            // Returning the error would have the caller draw the page complete,
            // with nothing to bound this bar or the marks beside it. Counting
            // rows can only ask for a sample that was not needed, and a sampled
            // plot says it is one.
            if let Ok(Some(counts)) = self.bar_sum_marks(index, params) {
                if counts.rows > SUMMED_BAR_ROWS {
                    total = total.saturating_add(counts.marks);
                    continue;
                }
            }
            // The navigation passes ride on both sides for the reason
            // `unsampled_mark_facts` gives: the question is whether the RATE
            // reached this mark, and an extent present on only one side would
            // answer it by accident.
            let nav = self.navigation_passes(index);
            let emit = |rate| {
                emit_query_keyed(
                    &self.spec,
                    index,
                    params,
                    selections_ref,
                    &nav,
                    rate,
                    &self.source_facts,
                )
                .map_err(|cause| EngineError::EmitFailed { cause })
            };
            // A mark this emitter cannot emit at all draws nothing, so it adds
            // nothing to the count — it will fail again at execution, where it
            // is reported.
            let Ok(unsampled) = emit(None) else { continue };
            if emit(Some(probe))?.sql == unsampled.sql {
                continue;
            }
            let sql = format!(
                "SELECT count(*) AS \"__bf_rows\" FROM ({}) AS __bf_estimate",
                unsampled.sql
            );
            total = total.saturating_add(
                crate::facts::read_mark_facts(&self.conn, &sql, index, false, false)?.rows,
            );
        }
        Ok(total)
    }

    /// Execute all marks. Returns one result per mark in depth-first order.
    /// Partial failure is possible.
    pub fn execute_all(&mut self) -> Vec<Result<Vec<RecordBatch>, EngineError>> {
        let mark_count = self.mark_index_map.len();
        (0..mark_count).map(|i| self.execute_mark(i)).collect()
    }

    /// Execute an emitted query, using the SQL-string cache when plan_hash matches.
    ///
    /// On cache hit (same plan_hash), the cached SQL string is reused, confirming
    /// the SQL structure hasn't changed (scalar rebind case). DuckDB internally
    /// caches prepared statements by SQL text, so `conn.prepare()` with a
    /// previously-seen string is effectively a rebind — no re-parse or re-plan
    /// at the database level. On cache miss, the new SQL is cached for future use.
    pub(super) fn execute_emitted(
        &mut self,
        mark_index: usize,
        mark_kind: &str,
        emitted: &EmittedQuery,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        self.execute_emitted_with_timing(mark_index, mark_kind, emitted, true)
    }

    /// Execute an emitted query without attributing its duration to chart-mark
    /// per-tile timings (used by row-table grid reads in `execute_step_rows`).
    pub(super) fn execute_emitted_unrecorded(
        &mut self,
        mark_index: usize,
        mark_kind: &str,
        emitted: &EmittedQuery,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        self.execute_emitted_with_timing(mark_index, mark_kind, emitted, false)
    }

    fn execute_emitted_with_timing(
        &mut self,
        mark_index: usize,
        mark_kind: &str,
        emitted: &EmittedQuery,
        record_timing: bool,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        // Execute the freshly-emitted SQL directly — it is already
        // param-interpolated, so it is always the correct query for
        // the current param_state; never serve a cached string that might predate
        // a param change. Still record the plan for stability tracking, but BOUND
        // the map: with interpolation each distinct inlined param value yields a
        // distinct plan_hash, so a dragged param would otherwise grow this cache
        // without bound. The recorded SQL is redundant with `emitted.sql`, so a
        // cap is safe — beyond it we simply stop recording; execution is
        // unaffected. (Renderer-side dedup is the LRU-capped `sql_cache` below.)
        const PLAN_CACHE_CAP: usize = 64;
        if self.cache.len() < PLAN_CACHE_CAP {
            self.cache
                .entry(emitted.plan_hash)
                .or_insert_with(|| CachedStatement {
                    sql: emitted.sql.clone(),
                    bindings: emitted.bindings.clone(),
                });
        }
        let sql = emitted.sql.clone();

        // Renderer-side SQL cache: hit → skip DuckDB execute entirely.
        if let Some(batches) = self.sql_cache.get(&sql) {
            return Ok(batches);
        }

        let started = std::time::Instant::now();
        // Automatic pre-aggregation: when a serve is registered for this mark
        // whose direct SQL matches the emitted SQL byte-for-byte, run the cube
        // re-query instead and cache its (identical) result under the DIRECT
        // SQL key — every downstream read of this query is then cube-backed.
        // A serve failure falls through to the direct query (transparent
        // fallback: nothing breaks, it only slows).
        if let Some(cube_sql) = self.preagg.serve_for(mark_index, &sql) {
            self.sql_cache.duckdb_execute_count += 1;
            self.preagg.log_sql(&cube_sql);
            self.record_scan(&cube_sql);
            let served = crate::query_arrow_batches(&self.conn, &cube_sql)
                .map(|(_, batches)| batches.into_iter().map(drawable).collect::<Vec<_>>());
            match served {
                Ok(batches) => {
                    self.preagg.stats.cube_hits += 1;
                    self.sql_cache.insert(sql, batches.clone());
                    if record_timing {
                        self.record_mark_query_ms(
                            mark_index,
                            started.elapsed().as_secs_f64() * 1000.0,
                        );
                    }
                    return Ok(batches);
                }
                Err(_) => {
                    self.preagg.stats.serve_failures += 1;
                    self.preagg.drop_serve(mark_index);
                }
            }
        }

        // Cache miss — execute the query and record one DuckDB execute.
        self.sql_cache.duckdb_execute_count += 1;
        self.preagg.log_sql(&sql);
        self.record_scan(&sql);
        let batches = crate::query_arrow_batches(&self.conn, &sql)
            .map(|(_, batches)| batches.into_iter().map(drawable).collect::<Vec<_>>())
            .map_err(|e| self.classify_query_failure(mark_index, mark_kind, sql.clone(), e))?;

        self.sql_cache.insert(sql, batches.clone());
        if record_timing {
            self.record_mark_query_ms(mark_index, started.elapsed().as_secs_f64() * 1000.0);
        }
        Ok(batches)
    }
}

/// `batch` with each calculated column in a type the renderer draws. A column
/// of the source keeps its own; an expression may give any type DuckDB has, and
/// the ones that differ only in width are cast to the widest here. One that
/// does not cast is left as it is.
fn drawable(batch: RecordBatch) -> RecordBatch {
    let schema = batch.schema();
    let mut changed = false;
    let mut fields = Vec::with_capacity(schema.fields().len());
    let mut columns = Vec::with_capacity(schema.fields().len());
    for (field, column) in schema.fields().iter().zip(batch.columns()) {
        let wider = if is_calculated(field.name()) {
            drawn_type(field.data_type())
        } else {
            None
        };
        match wider.and_then(|to| cast(column, &to).ok().map(|cast| (to, cast))) {
            Some((to, cast)) => {
                changed = true;
                fields.push(Arc::new(field.as_ref().clone().with_data_type(to)));
                columns.push(cast);
            }
            None => {
                fields.push(field.clone());
                columns.push(column.clone());
            }
        }
    }
    if !changed {
        return batch;
    }
    RecordBatch::try_new(Arc::new(Schema::new(fields)), columns).unwrap_or(batch)
}

fn is_calculated(column: &str) -> bool {
    is_computed_column(column) || column.starts_with("__bf_bin_")
}

/// The type a calculated column of type `kind` is drawn from, when it is not
/// `kind` itself.
fn drawn_type(kind: &DataType) -> Option<DataType> {
    match kind {
        DataType::Float16 | DataType::Float32 | DataType::UInt64 => Some(DataType::Float64),
        DataType::Int8 | DataType::UInt8 | DataType::UInt16 | DataType::UInt32 => {
            Some(DataType::Int64)
        }
        DataType::Timestamp(unit, zone) if *unit != TimeUnit::Microsecond => {
            Some(DataType::Timestamp(TimeUnit::Microsecond, zone.clone()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{column_as_f64_vec, parse_and_analyse};
    use crate::{AxisExtent, Engine, NavigationExtent};
    use brightfield_spec::analysis::ComponentPath;
    use brightfield_sql::error::EmitError;
    use brightfield_sql::ir::Predicate;

    // --- execute_mark ---
    #[test]
    fn execute_mark_unsupported() {
        // Use a mark kind that SimpleLowerer is NOT registered for
        let yaml = r#"
data:
  t:
    - { x: 1 }
plot:
  - mark: rule
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let result = session.execute_mark(0);
        assert!(result.is_err());
        match result.unwrap_err() {
            EngineError::EmitFailed { cause } => {
                assert!(matches!(cause, EmitError::UnsupportedMark { .. }));
            }
            other => panic!("expected EmitFailed, got: {other:?}"),
        }
    }

    // --- execute_all with partial failure ---
    #[test]
    fn execute_all_partial_failure() {
        // Mix a supported mark (dot with data.from) and an unsupported mark (rule)
        let yaml = r#"
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t }
  - mark: rule
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.execute_all();
        assert_eq!(results.len(), 2);
        // dot with data.from succeeds via SimpleLowerer
        assert!(results[0].is_ok(), "dot with data.from should succeed");
        // rule is unsupported
        assert!(results[1].is_err(), "rule should be unsupported");
    }

    // --- SimpleLowerer end-to-end via Session ---
    #[test]
    fn execute_mark_dot_with_data_from() {
        let yaml = r#"
data:
  flights:
    - { origin: "SEA", delay: 14 }
    - { origin: "LAX", delay: -3 }
    - { origin: "SEA", delay: 22 }
plot:
  - mark: dot
    data: { from: flights }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let result = session.execute_mark(0);
        assert!(result.is_ok(), "execute_mark failed: {:?}", result.err());
        let batches = result.unwrap();
        assert!(!batches.is_empty(), "expected at least one RecordBatch");
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(total_rows, 3, "expected 3 rows from inline data");
    }

    // --- Prepared statement cache ---
    #[test]
    fn cache_populated_on_execute() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        assert_eq!(session.cache_len(), 0, "cache should start empty");

        // Execute a hand-crafted query (bypassing emit_query which fails for unimplemented marks).
        let emitted = EmittedQuery {
            sql: "SELECT * FROM t".to_string(),
            bindings: vec![],
            plan_hash: 42,
        };
        let result = session.test_execute_emitted(0, "dot", &emitted);
        assert!(result.is_ok());
        assert_eq!(
            session.cache_len(),
            1,
            "cache should have 1 entry after first execute"
        );

        // Same plan_hash — cache hit (no new entry).
        let emitted2 = EmittedQuery {
            sql: "SELECT * FROM t".to_string(),
            bindings: vec![],
            plan_hash: 42,
        };
        let result2 = session.test_execute_emitted(0, "dot", &emitted2);
        assert!(result2.is_ok());
        assert_eq!(
            session.cache_len(),
            1,
            "cache should still have 1 entry (reused)"
        );

        // Different plan_hash — cache miss (new entry).
        let emitted3 = EmittedQuery {
            sql: "SELECT x FROM t".to_string(),
            bindings: vec![],
            plan_hash: 99,
        };
        let result3 = session.test_execute_emitted(0, "dot", &emitted3);
        assert!(result3.is_ok());
        assert_eq!(
            session.cache_len(),
            2,
            "cache should have 2 entries (new plan_hash)"
        );
    }

    // --- renderer-side SQL cache + duckdb_execute_count ---

    #[test]
    fn sql_cache_skips_duckdb_execute_on_repeat() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        assert_eq!(session.duckdb_execute_count(), 0);
        assert_eq!(session.sql_cache_len(), 0);

        let emitted = EmittedQuery {
            sql: "SELECT * FROM t".to_string(),
            bindings: vec![],
            plan_hash: 1,
        };
        // First call → cache miss → 1 DuckDB execute.
        session.test_execute_emitted(0, "dot", &emitted).unwrap();
        assert_eq!(session.duckdb_execute_count(), 1);
        assert_eq!(session.sql_cache_len(), 1);

        // Second call with same SQL → cache hit → no new execute.
        session.test_execute_emitted(0, "dot", &emitted).unwrap();
        assert_eq!(
            session.duckdb_execute_count(),
            1,
            "duckdb_execute_count must not increment on cache hit"
        );
        assert_eq!(session.sql_cache_len(), 1);
    }

    #[test]
    fn sql_cache_lru_eviction() {
        // Property: cache eviction is LRU, not FIFO/random/MRU.
        // Strategy:
        //   1. Insert k0..k31 (cache full at 32, oldest = k0).
        //   2. Touch k0 again — cache hit, no execute, k0 moves to MRU.
        //   3. Insert k32 — cache miss, evicts oldest. Under LRU this is k1
        //      (not k0, which we just touched). Under FIFO it would be k0.
        //   4. Re-execute k0 → must be a cache hit (no execute increment).
        //   5. Re-execute k1 → must be a cache miss (execute increment).
        // Counters at the end:
        //   - 32 inserts (k0..k31) → 32 executes
        //   - touching k0 → 0 executes (cache hit)
        //   - inserting k32 → 1 execute → 33
        //   - re-executing k0 → 0 executes (still cached) → 33
        //   - re-executing k1 → 1 execute (was evicted) → 34
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let make = |i: usize| EmittedQuery {
            sql: format!("SELECT * FROM t WHERE x < {i} OR x >= {i}"),
            bindings: vec![],
            plan_hash: 100 + i as u64,
        };

        // Step 1: fill the cache to capacity.
        for i in 0..32 {
            session.test_execute_emitted(0, "dot", &make(i)).unwrap();
        }
        assert_eq!(session.sql_cache_len(), 32);
        assert_eq!(session.duckdb_execute_count(), 32);

        // Step 2: touch k0 — cache hit, must NOT increment execute count.
        session.test_execute_emitted(0, "dot", &make(0)).unwrap();
        assert_eq!(
            session.duckdb_execute_count(),
            32,
            "touching k0 must be a cache hit"
        );

        // Step 3: insert k32 — under LRU this evicts k1 (now the oldest),
        // not k0 (which we just touched).
        session.test_execute_emitted(0, "dot", &make(32)).unwrap();
        assert_eq!(session.sql_cache_len(), 32, "cache stays at cap");
        assert_eq!(session.duckdb_execute_count(), 33);

        // Step 4: re-execute k0 — under LRU it must still be cached.
        // A FIFO/random/MRU policy would have evicted k0 here and this
        // assertion would fail.
        session.test_execute_emitted(0, "dot", &make(0)).unwrap();
        assert_eq!(
            session.duckdb_execute_count(),
            33,
            "k0 was MRU after step 2 — must still be in cache (LRU semantics)"
        );

        // Step 5: re-execute k1 — must be evicted (it was the oldest after
        // k0 was touched in step 2). This locks in the LRU choice: k1 is
        // gone, not k0.
        session.test_execute_emitted(0, "dot", &make(1)).unwrap();
        assert_eq!(
            session.duckdb_execute_count(),
            34,
            "k1 must have been evicted under LRU when k32 was inserted"
        );
    }

    /// THE FIXTURE: the HexbinLowerer's pixel-space cube-round SQL
    /// executed against DuckDB, proven against a HAND-COMPUTED fixture.
    ///
    /// Plot 160×150 ⇒ area 100×100 (margins 60×50); data extents [0,100]² ⇒
    /// data units == pixels. binWidth 20 ⇒ hex size = 20/√3, horizontal centre
    /// spacing = 20. By hand (pointy-top, size = 20/√3):
    ///   (0,0)→hex(0,0) centre (0,0);  (100,0)→hex(5,0) centre (100,0);
    ///   (0,100)→hex(-3,6) centre (0, 9·size≈103.923);
    ///   (100,100)→hex(2,6) centre (100, 103.923);
    ///   (20,0)×2 → hex(1,0) centre (20,0), count 2.
    /// The BOUNDARY point (10,0) sits EXACTLY between hex(0,0) and hex(1,0)
    /// (qf = 0.5). DuckDB's `round()` is round-HALF-TO-EVEN (banker's), so
    /// 0.5→0 and it deterministically joins hex(0,0) — the tie-break is
    /// well-defined either way (the two centres are equidistant), pinned here.
    /// So hex(0,0) has count 2.
    /// dx = binWidth/2 = 10 (data units); dy = size ≈ 11.547. Row order is
    /// x-centre then y-centre (determinism).
    #[test]
    fn hexbin_cube_round_fixture_executes() {
        let yaml = r#"
data:
  pts:
    - { x: 0, y: 0 }
    - { x: 100, y: 0 }
    - { x: 0, y: 100 }
    - { x: 100, y: 100 }
    - { x: 20, y: 0 }
    - { x: 20, y: 0 }
    - { x: 10, y: 0 }
plot:
  - mark: hexbin
    data: { from: pts }
    x: x
    y: y
    fill: { count: }
    binWidth: 20
width: 160
height: 150
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session.execute_mark(0).expect("hexbin executes");

        let xs = column_as_f64_vec(&batches, "x");
        let ys = column_as_f64_vec(&batches, "y");
        let counts = column_as_f64_vec(&batches, "__bf_count");
        let dxs = column_as_f64_vec(&batches, "__bf_hex_dx");
        let dys = column_as_f64_vec(&batches, "__bf_hex_dy");

        let size = 20.0 / 1.732_050_807_568_877_2_f64;
        let cy_edge = size * 9.0; // ≈ 103.923
        let expected: Vec<(f64, f64, f64)> = vec![
            (0.0, 0.0, 2.0), // (0,0) + boundary (10,0) via banker's rounding
            (0.0, cy_edge, 1.0),
            (20.0, 0.0, 2.0),
            (100.0, 0.0, 1.0),
            (100.0, cy_edge, 1.0),
        ];
        assert_eq!(xs.len(), expected.len(), "5 distinct hex bins");
        for (i, (ex, ey, ec)) in expected.iter().enumerate() {
            assert!((xs[i] - ex).abs() < 1e-6, "row {i} x: {} != {ex}", xs[i]);
            assert!((ys[i] - ey).abs() < 1e-6, "row {i} y: {} != {ey}", ys[i]);
            assert!(
                (counts[i] - ec).abs() < 1e-9,
                "row {i} count: {} != {ec}",
                counts[i]
            );
        }
        // Total occupancy == input rows.
        assert!((counts.iter().sum::<f64>() - 7.0).abs() < 1e-9);
        // Constant in-band hex half-extents (data units).
        for d in &dxs {
            assert!((d - 10.0).abs() < 1e-6, "dx == binWidth/2 == 10, got {d}");
        }
        for d in &dys {
            assert!((d - size).abs() < 1e-6, "dy == size, got {d}");
        }
    }

    /// double-render byte-equality (the #42 determinism class) — the
    /// hexbin SQL orders its emitted centres, so two executions match exactly.
    #[test]
    fn hexbin_double_render_deterministic() {
        let yaml = r#"
data:
  pts:
    - { x: 1, y: 2 }
    - { x: 3, y: 5 }
    - { x: 4, y: 1 }
    - { x: 2, y: 4 }
    - { x: 5, y: 3 }
plot:
  - mark: hexbin
    data: { from: pts }
    x: x
    y: y
    fill: { count: }
    binWidth: 15
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let a = session.execute_mark(0).expect("first");
        let b = session.execute_mark(0).expect("second");
        assert_eq!(column_as_f64_vec(&a, "x"), column_as_f64_vec(&b, "x"));
        assert_eq!(column_as_f64_vec(&a, "y"), column_as_f64_vec(&b, "y"));
        assert_eq!(
            column_as_f64_vec(&a, "__bf_count"),
            column_as_f64_vec(&b, "__bf_count")
        );
    }

    /// a `fill: {avg: col}` hexbin aggregates the column per hex,
    /// aliased to the source column so the renderer's numeric-fill path reads it.
    #[test]
    fn hexbin_avg_executes() {
        // Two points in the same hex (near origin) with values 10 and 20 ⇒ avg
        // 15; one far point (its own hex) with value 100.
        let yaml = r#"
data:
  pts:
    - { x: 0, y: 0, v: 10 }
    - { x: 1, y: 0, v: 20 }
    - { x: 100, y: 100, v: 100 }
plot:
  - mark: hexbin
    data: { from: pts }
    x: x
    y: y
    fill: { avg: v }
    binWidth: 20
width: 160
height: 150
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session.execute_mark(0).expect("hexbin avg executes");
        let avgs = column_as_f64_vec(&batches, "v");
        assert!(
            avgs.iter().any(|a| (a - 15.0).abs() < 1e-9),
            "avg 15 hex: {avgs:?}"
        );
        assert!(
            avgs.iter().any(|a| (a - 100.0).abs() < 1e-9),
            "avg 100 hex: {avgs:?}"
        );
        // No count column when the fill is an avg aggregate.
        assert!(batches[0].schema().index_of("__bf_count").is_err());
    }

    /// a self-aggregating `cell` with `fill: {count:}` GROUP BYs the
    /// two categorical axes and counts per (x, y) pair, executed against DuckDB.
    #[test]
    fn self_aggregating_count_cell_executes() {
        let yaml = r#"
data:
  events:
    - { xg: a, yg: p }
    - { xg: a, yg: p }
    - { xg: a, yg: q }
    - { xg: b, yg: p }
plot:
  - mark: cell
    data: { from: events }
    x: xg
    y: yg
    fill: { count: }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session
            .execute_mark(0)
            .expect("self-aggregating cell executes");
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(total_rows, 3, "three distinct (x, y) cells");
        let mut counts = column_as_f64_vec(&batches, "__bf_count");
        counts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(counts, vec![1.0, 1.0, 2.0], "(a,p)=2, others 1");
        assert!((counts.iter().sum::<f64>() - 4.0).abs() < 1e-9);
    }

    /// A DEGENERATE x axis (every point shares an x value) bins to
    /// real centres at the constant x — a vertical line of hexes — instead of a
    /// NULL centre that the renderer skips (blank mark). Before the fix,
    /// `nullif(span,0)` made px NULL and cube-round coupled q/r so BOTH centres
    /// went NULL even though y varied.
    #[test]
    fn f3_hexbin_constant_x_axis_still_bins() {
        let yaml = r#"
data:
  pts:
    - { x: 5, y: 0 }
    - { x: 5, y: 20 }
    - { x: 5, y: 40 }
    - { x: 5, y: 60 }
plot:
  - mark: hexbin
    data: { from: pts }
    x: x
    y: y
    fill: { count: }
    binWidth: 20
width: 160
height: 150
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session
            .execute_mark(0)
            .expect("degenerate-x hexbin executes");
        let xs = column_as_f64_vec(&batches, "x");
        let ys = column_as_f64_vec(&batches, "y");
        let counts = column_as_f64_vec(&batches, "__bf_count");
        assert!(
            !xs.is_empty(),
            "degenerate x must still emit hexes, not a blank mark"
        );
        // Every centre collapses to the constant x (non-NULL); y still varies.
        assert!(
            xs.iter().all(|x| (x - 5.0).abs() < 1e-9),
            "x centres == constant 5: {xs:?}"
        );
        assert!(
            ys.iter().all(|y| y.is_finite()),
            "y centres are real, not NULL: {ys:?}"
        );
        assert!(
            (counts.iter().sum::<f64>() - 4.0).abs() < 1e-9,
            "all 4 rows binned"
        );
    }

    /// A SINGLE-ROW source (both axes degenerate) bins to one hex at
    /// the plot midpoint mapping — one real centre, not NULL.
    #[test]
    fn f3_hexbin_single_row_still_bins() {
        let yaml = r#"
data:
  pts:
    - { x: 5, y: 7 }
plot:
  - mark: hexbin
    data: { from: pts }
    x: x
    y: y
    fill: { count: }
    binWidth: 20
width: 160
height: 150
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session.execute_mark(0).expect("single-row hexbin executes");
        let xs = column_as_f64_vec(&batches, "x");
        let ys = column_as_f64_vec(&batches, "y");
        let counts = column_as_f64_vec(&batches, "__bf_count");
        assert_eq!(xs.len(), 1, "one hex for one row");
        assert!(
            (xs[0] - 5.0).abs() < 1e-9 && (ys[0] - 7.0).abs() < 1e-9,
            "centre at the point"
        );
        assert!((counts[0] - 1.0).abs() < 1e-9, "count 1");
    }

    /// A hexbin honours `data: { filter }` — filtered-out rows are
    /// excluded from BOTH the aggregated counts and the binning extent. Two of
    /// five points fail `y > 10`; they must not appear as a hex near their (0, *)
    /// location, and the total count is 3, not 5.
    #[test]
    fn f4_hexbin_data_filter_excludes_rows() {
        let yaml = r#"
data:
  pts:
    - { x: 0, y: 0 }
    - { x: 0, y: 5 }
    - { x: 50, y: 50 }
    - { x: 50, y: 50 }
    - { x: 100, y: 100 }
plot:
  - mark: hexbin
    data: { from: pts, filter: "y > 10" }
    x: x
    y: y
    fill: { count: }
    binWidth: 20
width: 160
height: 150
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session.execute_mark(0).expect("filtered hexbin executes");
        let xs = column_as_f64_vec(&batches, "x");
        let counts = column_as_f64_vec(&batches, "__bf_count");
        assert!(
            (counts.iter().sum::<f64>() - 3.0).abs() < 1e-9,
            "only the 3 rows passing y > 10 are counted, got {:?}",
            counts.iter().sum::<f64>()
        );
        // The filtered-out (0, *) rows leave no hex behind: the extent is [50,100],
        // so every centre sits well away from x = 0.
        assert!(
            xs.iter().all(|x| *x >= 40.0),
            "no hex from the filtered (0,*) rows: {xs:?}"
        );
    }

    /// A self-aggregating cell honours `data: { filter }` — filtered
    /// rows are excluded from the grouped counts.
    #[test]
    fn f4_self_aggregating_cell_data_filter_excludes_rows() {
        let yaml = r#"
data:
  events:
    - { xg: a, yg: p, v: 1 }
    - { xg: a, yg: p, v: 5 }
    - { xg: a, yg: p, v: 8 }
    - { xg: b, yg: q, v: 1 }
plot:
  - mark: cell
    data: { from: events, filter: "v > 2" }
    x: xg
    y: yg
    fill: { count: }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session.execute_mark(0).expect("filtered cell executes");
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        let counts = column_as_f64_vec(&batches, "__bf_count");
        assert_eq!(
            total_rows, 1,
            "only (a,p) survives v > 2 — (b,q) is fully filtered"
        );
        assert_eq!(counts, vec![2.0], "(a,p) counts the two rows with v > 2");
    }

    /// **A `DECIMAL` column reaches the renderer as Arrow `Decimal128`** — a
    /// SQL step that multiplies by a literal, and `examples/geo.yaml`'s fill,
    /// an inline column of decimal literals.
    ///
    /// brightfield-render's f64 readers each carry a `Decimal128` arm, pinned
    /// there against the column's `DOUBLE` twin. This is the other half: a cast
    /// to `DOUBLE` added on the engine side would leave those arms unreached,
    /// and every picture test built on a `DECIMAL` column green over readers
    /// that no longer read one. It fails here first.
    #[test]
    fn a_decimal_column_reaches_the_renderer_as_decimal128() {
        use duckdb::arrow::datatypes::DataType;
        let step = "data:\n  steps:\n    query: |\n      SELECT i * 10.0 AS y FROM range(4) AS t(i)\nplot:\n  - mark: dot\n    data: { from: steps }\n    x: y\n    y: y\n";
        let geo = include_str!("../../../examples/geo.yaml");
        for (name, yaml, col) in [
            ("a SQL step", step, "y"),
            ("examples/geo.yaml", geo, "rate"),
        ] {
            let (spec, analysis) = parse_and_analyse(yaml);
            let engine = Engine::new();
            let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
            let results = session.execute_all();
            let batches = results[0].as_ref().expect("the mark executes");
            let ty = batches[0]
                .column_by_name(col)
                .expect("the column is projected")
                .data_type();
            assert!(
                matches!(ty, DataType::Decimal128(..)),
                "{name}'s `{col}` must reach the renderer as Decimal128, got {ty:?}"
            );
        }
    }

    // --- QueryFailed with mark_index and mark_kind ---
    #[test]
    fn query_failed_with_mark_context() {
        let yaml = r#"
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Hand-craft an EmittedQuery with invalid SQL.
        let emitted = EmittedQuery {
            sql: "SELECT * FROM nonexistent_table_xyz".to_string(),
            bindings: vec![],
            plan_hash: 999,
        };
        let result = session.test_execute_emitted(0, "dot", &emitted);
        assert!(result.is_err());
        match result.unwrap_err() {
            EngineError::QueryFailed {
                mark_index,
                mark_kind,
                sql,
                cause: _,
            } => {
                assert_eq!(mark_index, 0);
                assert_eq!(mark_kind, "dot");
                assert!(sql.contains("nonexistent_table_xyz"));
            }
            other => panic!("expected QueryFailed, got: {other:?}"),
        }
    }

    // --- mixed partial failure via test helper ---
    #[test]
    fn execute_all_mixed_results() {
        // Two marks: one succeeds via SimpleLowerer, one fails (unsupported).
        // This demonstrates Session can produce mixed Ok+Err in the same session.
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
  - mark: rule
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Mark 0 succeeds via SimpleLowerer (dot with data.from).
        let ok_result = session.execute_mark(0);
        assert!(ok_result.is_ok(), "mark 0 should succeed via SimpleLowerer");
        assert!(!ok_result.unwrap().is_empty());

        // Mark 1 fails via execute_mark (rule is unsupported).
        let err_result = session.execute_mark(1);
        assert!(err_result.is_err(), "mark 1 should fail (unsupported)");
        assert!(matches!(
            err_result.unwrap_err(),
            EngineError::EmitFailed { .. }
        ));
    }

    #[test]
    fn cache_returns_arrow_batches() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let emitted = EmittedQuery {
            sql: "SELECT x, y FROM t".to_string(),
            bindings: vec![],
            plan_hash: 100,
        };
        let batches = session.test_execute_emitted(0, "dot", &emitted).unwrap();
        assert!(!batches.is_empty(), "expected record batches");
        // Verify we got actual data.
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(total_rows, 2, "expected 2 rows from inline data");
    }

    // --- a stacked area under a rate and under a zoom ---

    /// `times` rows for each of 512 places and two series, one unit each.
    fn area_session(times: usize) -> Session {
        bar_session(&format!(
            "data:
  t:
    query: |
      SELECT (i % 512)::INTEGER AS k, 's' || ((i // 512) % 2)::VARCHAR AS c, 1.0 AS v, i AS id
      FROM range({}) AS t(i)
plot:
  - mark: areaY
    data: {{ from: t }}
    x: k
    y: v
    fill: c
",
            times * 1024
        ))
    }

    /// The total at each place mark 0 is drawn at.
    fn place_totals(session: &mut Session) -> std::collections::BTreeMap<i64, f64> {
        use duckdb::arrow::array::{AsArray, Float64Array};
        use duckdb::arrow::compute::cast;
        use duckdb::arrow::datatypes::{DataType, Float64Type};
        let mut out = std::collections::BTreeMap::new();
        for batch in session.execute_mark(0).expect("the area's rows") {
            let numbers = |name: &str| -> Float64Array {
                let column = batch.column_by_name(name).expect("the column");
                cast(column, &DataType::Float64)
                    .expect("numbers")
                    .as_primitive::<Float64Type>()
                    .clone()
            };
            let (k, v) = (numbers("k"), numbers("v"));
            for i in 0..batch.num_rows() {
                *out.entry(k.value(i) as i64).or_insert(0.0) += v.value(i);
            }
        }
        out
    }

    /// Where many rows share a place and a series, the area is drawn from their
    /// sums and claims no sample.
    #[test]
    fn a_stacked_area_over_repeated_places_is_summed_under_a_rate() {
        let mut session = area_session(4);
        session.set_sample(SampleRate::from_exponent(4));
        let totals = place_totals(&mut session);
        assert_eq!(totals.len(), 512);
        assert!(totals.values().all(|total| *total == 8.0), "{totals:?}");
        assert!(session.unsampled_mark_facts(0).is_none());
    }

    /// With one row for each place and series there is nothing to add up. The
    /// places are sampled, each kept with both its series, and the axis reaches
    /// the stack's total.
    #[test]
    fn a_sampled_stacked_area_keeps_each_place_whole() {
        let mut session = area_session(1);
        session.set_sample(SampleRate::from_exponent(2));
        let totals = place_totals(&mut session);
        assert!(
            (32..=300).contains(&totals.len()),
            "{} places",
            totals.len()
        );
        assert!(totals.values().all(|total| *total == 2.0), "{totals:?}");
        let facts = session
            .unsampled_mark_facts(0)
            .expect("it is sampled")
            .expect("measured");
        assert_eq!((facts.rows, facts.y_domain), (1024, Some((2.0, 2.0))));
    }

    #[test]
    fn bare_area_and_unbinned_stacked_rect_keep_buckets_whole_under_sampling() {
        for (label, yaml) in [
            (
                "bare area",
                "data:
  t:
    query: |
      SELECT (i % 512)::INTEGER AS k, 's' || ((i // 512) % 2)::VARCHAR AS c, 1.0 AS v, i AS id
      FROM range(1024) AS t(i)
plot:
  - mark: area
    data: { from: t }
    x: k
    y: v
    fill: c
",
            ),
            (
                "unbinned rectY x",
                "data:
  t:
    query: |
      SELECT (i % 512)::INTEGER AS k, 's' || ((i // 512) % 2)::VARCHAR AS c, 1.0 AS v, i AS id
      FROM range(1024) AS t(i)
plot:
  - mark: rectY
    data: { from: t }
    x: k
    y: v
    fill: c
",
            ),
            (
                "unbinned rectY x1/x2",
                "data:
  t:
    query: |
      SELECT (i % 512)::INTEGER AS k, (i % 512 + 1)::INTEGER AS k2,
        's' || ((i // 512) % 2)::VARCHAR AS c, 1.0 AS v, i AS id
      FROM range(1024) AS t(i)
plot:
  - mark: rectY
    data: { from: t }
    x1: k
    x2: k2
    y: v
    fill: c
",
            ),
        ] {
            let mut session = bar_session(yaml);
            session.set_sample(SampleRate::from_exponent(2));
            let totals = place_totals(&mut session);
            assert!(
                (32..=300).contains(&totals.len()),
                "{label}: {} places",
                totals.len()
            );
            assert!(
                totals.values().all(|total| *total == 2.0),
                "{label}: {totals:?}"
            );
            let facts = session
                .unsampled_mark_facts(0)
                .expect("sampled")
                .expect("measured");
            assert_eq!(
                (facts.rows, facts.y_domain),
                (1024, Some((2.0, 2.0))),
                "{label}"
            );
        }
    }

    #[test]
    fn row_picking_select_stays_unsampled_in_session() {
        let mut session = bar_session(
            "params: { pick: last }
data:
  t:
    query: SELECT i AS x, i * 2 AS y FROM range(200) AS t(i)
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
    select: $pick
",
        );
        session.set_sample(SampleRate::from_exponent(4));
        assert!(
            session.unsampled_mark_facts(0).is_none(),
            "unsampled row-picking mark must report no unsampled facts"
        );
        let rows: usize = session
            .execute_mark(0)
            .expect("executes")
            .iter()
            .map(|b| b.num_rows())
            .sum();
        assert_eq!(rows, 200);
        assert_eq!(session.drawn_primitive_estimate().expect("estimate"), 0);
    }

    /// Rows with no place along the area are not drawn, so their values are no
    /// part of what the axis reaches.
    #[test]
    fn rows_with_no_place_do_not_stretch_a_sampled_areas_axis() {
        let mut session = bar_session(
            "data:
  t:
    query: |
      SELECT CASE WHEN i < 1024 THEN i % 512 END AS k,
        's' || ((i // 512) % 2)::VARCHAR AS c, 1.0 AS v, i AS id
      FROM range(1500) AS t(i)
plot:
  - mark: areaY
    data: { from: t }
    x: k
    y: v
    fill: c
",
        );
        session.set_sample(SampleRate::from_exponent(2));
        let facts = session
            .unsampled_mark_facts(0)
            .expect("it is sampled")
            .expect("measured");
        assert_eq!((facts.rows, facts.y_domain), (1500, Some((2.0, 2.0))));
    }

    /// An area split by the column a param names is sampled and measured as one
    /// split by that column, and as one plain area once the param holds `null`.
    #[test]
    fn an_area_split_through_a_param_stacks_while_the_param_names_a_column() {
        let mut session = bar_session(
            "params: { series: c }
data:
  t:
    query: |
      SELECT (i % 512)::INTEGER AS k, 's' || ((i // 512) % 2)::VARCHAR AS c, 1.0 AS v, i AS id
      FROM range(1024) AS t(i)
plot:
  - mark: areaY
    data: { from: t }
    x: k
    y: v
    z: $series
",
        );
        session.set_sample(SampleRate::from_exponent(2));
        let y_domain = |session: &mut Session| {
            session
                .unsampled_mark_facts(0)
                .expect("it is sampled")
                .expect("measured")
                .y_domain
        };
        let totals = place_totals(&mut session);
        assert!(totals.values().all(|total| *total == 2.0), "{totals:?}");
        assert_eq!(y_domain(&mut session), Some((2.0, 2.0)));

        session.set_param_state("series", brightfield_spec::ast::SpecValue::Null);
        let totals = place_totals(&mut session);
        assert!(totals.values().any(|total| *total == 1.0), "{totals:?}");
        assert_eq!(y_domain(&mut session), Some((1.0, 1.0)));
    }

    /// A zoom along the totals of an area split through a param takes no row out
    /// of its stack, and filters the rows of the one area a `null` param leaves.
    #[test]
    fn a_zoom_on_the_value_axis_keeps_a_stack_split_through_a_param() {
        let mut session = bar_session(
            "params: { series: c }
data:
  t:
    query: |
      SELECT (i % 512)::INTEGER AS k, 's' || ((i // 512) % 2)::VARCHAR AS c, 1.0 AS v, i AS id
      FROM range(1024) AS t(i)
plot:
  - mark: areaY
    data: { from: t }
    x: k
    y: v
    z: $series
",
        );
        let plot = session.mark_plot_path(0).expect("the area is in a plot");
        let totals_only = NavigationExtent {
            x: None,
            y: Some(AxisExtent {
                column: "v".to_string(),
                min: 1.5,
                max: 2.5,
            }),
        };
        session.navigate(&plot, totals_only);
        let totals = place_totals(&mut session);
        assert_eq!(totals.len(), 512);
        assert!(totals.values().all(|total| *total == 2.0), "{totals:?}");

        session.set_param_state("series", brightfield_spec::ast::SpecValue::Null);
        assert!(place_totals(&mut session).is_empty());
    }

    // --- a stacked bar under a rate and under a zoom ---

    /// 4,096 rows of one unit over four categories and two colours.
    const BARS: &str = "data:
  t:
    query: |
      SELECT
        'k' || (3 - i % 4)::VARCHAR AS k,
        'c' || ((i // 4) % 2)::VARCHAR AS c,
        CASE WHEN i % 4 = 0 THEN -1.0 ELSE 1.0 END AS v,
        i AS id
      FROM range(4096) AS t(i)
plot:
  - mark: barY
    data: { from: t }
    x: k
    y: v
    fill: c
";

    fn bar_session(yaml: &str) -> Session {
        let (spec, analysis) = parse_and_analyse(yaml);
        Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session
    }

    /// The categories and values mark 0 is drawn from, in row order.
    fn bar_rows(session: &mut Session) -> Vec<(String, f64)> {
        use duckdb::arrow::array::{Array, Float64Array, StringArray};
        let mut out = Vec::new();
        for batch in session.execute_mark(0).expect("the bar's rows") {
            let k = batch.column_by_name("k").expect("k");
            let v = duckdb::arrow::compute::cast(
                batch.column_by_name("v").expect("v"),
                &duckdb::arrow::datatypes::DataType::Float64,
            )
            .expect("numbers");
            let k = k.as_any().downcast_ref::<StringArray>().expect("text");
            let v = v.as_any().downcast_ref::<Float64Array>().expect("doubles");
            out.extend((0..k.len()).map(|i| (k.value(i).to_string(), v.value(i))));
        }
        out
    }

    /// Under a rate, a bar is drawn from sums over all its rows, in the order
    /// the rows first named each category, and claims no sample.
    #[test]
    fn a_stacked_bar_is_summed_where_another_mark_is_sampled() {
        let mut session = bar_session(BARS);
        assert_eq!(bar_rows(&mut session).len(), 4_096, "no rate, every row");
        session.set_sample(SampleRate::from_exponent(4));
        let expected: Vec<(String, f64)> = ["c0", "c1"]
            .iter()
            .flat_map(|_| [("k3", -512.0), ("k2", 512.0), ("k1", 512.0), ("k0", 512.0)])
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        assert_eq!(bar_rows(&mut session), expected);
        assert!(session.unsampled_mark_facts(0).is_none());
        // One that reads out its rows has the same totals to end at.
        let mut session = bar_session(&BARS.replace("fill: c", "fill: c\n    tip: true"));
        assert_eq!(bar_rows(&mut session).len(), 4_096, "no rate, every row");
        session.set_sample(SampleRate::from_exponent(4));
        assert_eq!(bar_rows(&mut session), expected);
    }

    /// A bar over many rows takes no part in choosing the page's rate: beside
    /// it, a scatter small enough to draw whole is drawn whole.
    #[test]
    fn a_large_bar_adds_its_sums_to_the_estimate() {
        let yaml = BARS.replace("range(4096)", "range(200000)").replace(
            "  t:\n",
            "  few:\n    query: SELECT i AS a FROM range(1000) AS s(i)\n  t:\n",
        ) + "  - mark: dot\n    data: { from: few }\n    x: a\n    y: a\n";
        let mut session = bar_session(&yaml);
        assert_eq!(session.drawn_primitive_estimate().unwrap(), 1_008);
        let total: f64 = bar_rows(&mut session)
            .iter()
            .filter(|(k, _)| k == "k0")
            .map(|(_, v)| v)
            .sum();
        assert_eq!(total, 50_000.0);
        assert_eq!(bar_rows(&mut session).len(), 8);
        // Few enough rows to draw one by one are counted one by one.
        let small = bar_session(BARS);
        assert_eq!(small.drawn_primitive_estimate().unwrap(), 4_096);
    }

    /// A ranked bar that is added up keeps the categories with the largest
    /// totals, each whole.
    #[test]
    fn a_ranked_bar_is_summed_over_the_categories_it_keeps() {
        let ranked = BARS.replace("barY", "barX").replace(
            "x: k\n    y: v",
            "x: v\n    y: k\n    sort: { y: -x, limit: 1 }",
        );
        let mut session = bar_session(&ranked);
        assert_eq!(bar_rows(&mut session).len(), 1_024);
        session.set_sample(SampleRate::from_exponent(4));
        assert_eq!(
            bar_rows(&mut session),
            [("k0".to_string(), 512.0), ("k0".to_string(), 512.0)]
        );
    }

    /// A param that names the opacity column keeps that column in the sums, and
    /// one that holds a number adds nothing to them.
    #[test]
    fn a_summed_bar_keeps_the_opacity_column_a_param_names() {
        for (value, parts) in [("c", 8), ("0.5", 4)] {
            let bars = BARS.replace("fill: c", "opacity: $p");
            let mut session = bar_session(&format!("params:\n  p: {value}\n{bars}"));
            session.set_sample(SampleRate::from_exponent(4));
            assert_eq!(bar_rows(&mut session).len(), parts, "opacity {value}");
            let batches = session.execute_mark(0).expect("the bar's rows");
            assert_eq!(batches[0].column_by_name("c").is_some(), value == "c");
        }
    }

    /// Rows with no category draw no bar, so they are not summed into a row
    /// that the value axis would reach for.
    #[test]
    fn a_summed_bar_leaves_out_rows_with_no_category() {
        let bars = BARS.replace(
            "'k' || (3 - i % 4)::VARCHAR AS k",
            "nullif('k' || (3 - i % 4)::VARCHAR, 'k0') AS k",
        );
        assert_ne!(bars, BARS);
        let mut session = bar_session(&bars);
        session.set_sample(SampleRate::from_exponent(4));
        let expected: Vec<(String, f64)> = ["c0", "c1"]
            .iter()
            .flat_map(|_| [("k3", -512.0), ("k2", 512.0), ("k1", 512.0)])
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        assert_eq!(bar_rows(&mut session), expected);
    }

    /// A bar whose count is cancelled is not drawn, whether or not the session
    /// has a rate: its size is unknown. The next draw counts again and sums it.
    #[test]
    fn a_bar_whose_count_is_cancelled_fails_that_draw_and_is_summed_on_the_next() {
        let mut session = bar_session(BARS);
        // Ten billion pairs, which no count gets through before it is cancelled.
        session
            .conn
            .execute_batch(
                "CREATE OR REPLACE VIEW t AS \
                 SELECT 'k0' AS k, 'c0' AS c, 1.0 AS v, a.range AS id \
                 FROM range(100000) a, range(100000) b \
                 WHERE (a.range + b.range) % 2 = 0",
            )
            .expect("a slow table");
        let handle = session.interrupt_handle();
        let (done, over) = std::sync::mpsc::channel::<()>();
        let cancel = std::thread::spawn(move || {
            let wait = std::time::Duration::from_millis(20);
            while over.recv_timeout(wait) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                handle.interrupt();
            }
        });
        let whole = session.execute_mark(0);
        session.set_sample(SampleRate::from_exponent(4));
        let sampled = session.execute_mark(0);
        drop(done);
        cancel.join().expect("the cancelling thread");
        for drawn in [whole, sampled] {
            assert!(
                matches!(&drawn, Err(EngineError::QueryFailed { sql, .. }) if sql.contains("__bf_bar_rows")),
                "{drawn:?}"
            );
        }
        session
            .conn
            .execute_batch(
                "CREATE OR REPLACE VIEW t AS \
                 SELECT 'k' || (i % 4)::VARCHAR AS k, 'c0' AS c, 1.0 AS v, i AS id \
                 FROM range(4096) AS t(i)",
            )
            .expect("a quick table");
        assert_eq!(bar_rows(&mut session).len(), 4, "a sum for each category");
        assert!(session.unsampled_mark_facts(0).is_none());
    }

    /// A bar split into small multiples is summed panel by panel, and keeps
    /// the column its panels are told apart by.
    #[test]
    fn a_split_bar_is_summed_in_each_panel() {
        let mut session = bar_session(&BARS.replace("fill: c", "fx: c"));
        session.set_sample(SampleRate::from_exponent(4));
        let rows = bar_rows(&mut session);
        assert_eq!(rows.len(), 8, "four categories in two panels: {rows:?}");
        assert!(rows.iter().all(|(_, v)| v.abs() == 512.0), "{rows:?}");
        let drawn = session.execute_mark(0).expect("the bar's rows");
        assert!(drawn[0].column_by_name("c").is_some());
    }

    /// The highlighted part of a bar is summed apart from the rest of it.
    #[test]
    fn a_highlighted_bar_is_summed_in_two_parts() {
        let yaml = BARS.replace("    fill: c\n", "") + "  - select: highlight\n    by: $brush\n";
        let yaml = format!("params:\n  brush: {{ select: intersect }}\n{yaml}");
        let mut session = bar_session(&yaml);
        session.set_sample(SampleRate::from_exponent(4));
        assert_eq!(bar_rows(&mut session).len(), 4, "nothing highlighted");
        session.set_selection_state(
            "brush",
            ComponentPath("elsewhere".to_string()),
            brightfield_sql::ir::Predicate::Expr("id < 1024".to_string()),
        );
        let batches = session.execute_mark(0).expect("the bar's rows");
        assert!(batches[0].column_by_name("__bf_selected").is_some());
        let mut k0: Vec<f64> = bar_rows(&mut session)
            .into_iter()
            .filter(|(k, _)| k == "k0")
            .map(|(_, v)| v)
            .collect();
        k0.sort_by(f64::total_cmp);
        assert_eq!(k0, [256.0, 768.0]);
    }

    /// A bar with a category a row has nothing to add up, so it is sampled.
    #[test]
    fn a_bar_with_a_category_a_row_is_sampled() {
        let mut session = bar_session(&BARS.replace("x: k\n", "x: id\n"));
        session.set_sample(SampleRate::from_exponent(4));
        let rows = bar_rows(&mut session).len();
        assert!((1..2_048).contains(&rows), "{rows} rows of 4,096");
        assert!(session.unsampled_mark_facts(0).is_some());
    }

    /// A zoom along the totals takes no row out of a stack: the range is one
    /// no single row's value is in.
    #[test]
    fn a_zoom_on_the_value_axis_keeps_every_row_of_a_stack() {
        for rate in [None, SampleRate::from_exponent(4)] {
            let mut session = bar_session(BARS);
            session.set_sample(rate);
            let whole = bar_rows(&mut session);
            let plot = session.mark_plot_path(0).expect("the bar is in a plot");
            session.navigate(
                &plot,
                crate::NavigationExtent {
                    x: None,
                    y: Some(crate::AxisExtent {
                        column: "v".to_string(),
                        min: 100.0,
                        max: 900.0,
                    }),
                },
            );
            assert_eq!(bar_rows(&mut session), whole);
        }
    }

    // --- unsampled facts: measured once per statement ---
    //
    // The facts a sampled plot draws its notice and its axes from are an
    // aggregate over the unsampled rows — the rows a sample exists to leave
    // unread. A pan or a zoom re-composites the picture many times before the
    // gesture settles, and each of those repaints asks for them again. These
    // pin what the cached answer is keyed to — the emitted statement — and
    // what the key cannot see, which `invalidate_derived_state` carries.

    /// One row-level dot whose x is continuous, whose y is a band and whose
    /// fill is a third string column, so a fact set over it populates the
    /// domain, the band order AND the colour set rather than one of the three.
    fn facts_fixture(fill_column: &str, filter_by: &str) -> String {
        format!(
            "data:
  t:
    query: |
      SELECT
        i::DOUBLE                             AS spread,
        'band-' || (7 - i % 8)::VARCHAR       AS band,
        'warm-' || (i % 3)::VARCHAR           AS warm,
        'cool-' || (i % 5)::VARCHAR           AS cool
      FROM range(1024) AS t(i)
params:
  sel:
    select: intersect
plot:
  - mark: dot
    data: {{ from: t{filter_by} }}
    x: spread
    y: band
    fill: {fill_column}
"
        )
    }

    /// The fixture session, already sampling hard enough that the drawn rows
    /// span less than the table does.
    fn facts_session(yaml: &str) -> Session {
        let (spec, analysis) = parse_and_analyse(yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        session.set_sample(SampleRate::from_exponent(7));
        session
    }

    fn facts_of(session: &mut Session) -> MarkFacts {
        session
            .unsampled_mark_facts(0)
            .expect("the fixture samples, so there are facts to restore")
            .expect("the facts query runs")
    }

    /// The one row of `rare` is dropped by most samples. A time comes back as a
    /// time, so it is named the way the drawn rows' times are.
    #[test]
    fn a_split_marks_facts_hold_every_value_it_is_split_by() {
        use duckdb::arrow::array::StringArray;
        use duckdb::arrow::datatypes::DataType;
        let yaml = "
data:
  t:
    type: table
    query: SELECT i AS a, i AS b, CASE WHEN i = 7 THEN 'rare' WHEN i > 8 THEN 'usual' END AS g,
      TIMESTAMP '2024-01-01' + to_days((i % 3)::INTEGER) AS y FROM range(1024) AS t(i)
plot:
  - { mark: dot, data: { from: t }, x: a, y: b, fx: g, fy: y }
";
        let held = facts_of(&mut facts_session(yaml)).facet_values;
        let of = |side: &str| {
            held.iter()
                .filter(|(key, _)| key == side)
                .map(|(_, batch)| batch.column(0))
                .collect::<Vec<_>>()
        };
        let mut names: Vec<Option<&str>> = of("fx")
            .into_iter()
            .flat_map(|col| {
                let col = col.as_any().downcast_ref::<StringArray>().expect("text");
                col.iter()
            })
            .collect();
        names.sort_unstable();
        assert_eq!(names, [None, Some("rare"), Some("usual")]);
        let times = of("fy");
        assert_eq!(times.iter().map(|col| col.len()).sum::<usize>(), 3);
        assert!(times
            .iter()
            .all(|col| matches!(col.data_type(), DataType::Timestamp(..))));
    }

    /// The ends a colour ramp runs between are the whole table's, without the
    /// NaN row DuckDB sorts above every number, and a text column has none.
    #[test]
    fn a_number_colour_columns_extent_is_measured_over_the_unsampled_rows() {
        let yaml = |fill: &str| {
            format!(
                "
data:
  t:
    type: table
    query: SELECT i AS a, i AS b, 'g' || (i % 3) AS name, i % 2 = 0 AS even,
      CASE WHEN i = 500 THEN 'nan'::DOUBLE ELSE i - 2.5 END AS v FROM range(1024) AS t(i)
plot:
  - {{ mark: dot, data: {{ from: t }}, x: a, y: b, fill: {fill} }}
"
            )
        };
        let mut session = facts_session(&yaml("v"));
        assert_eq!(
            facts_of(&mut session).ramp_extents,
            [(
                "fill".to_string(),
                crate::facts::NumberExtent {
                    min: -2.5,
                    max: 1020.5,
                    least_positive: Some(0.5),
                }
            )]
        );
        let text = facts_of(&mut facts_session(&yaml("name")));
        assert!(text.ramp_extents.is_empty() && !text.categories.is_empty());
        let flag = facts_of(&mut facts_session(&yaml("even")));
        assert!(flag.ramp_extents.is_empty(), "{:?}", flag.ramp_extents);
    }

    /// A mark that names a column and is drawn whole all the same would
    /// otherwise add that column's values as panels with nothing in them.
    #[test]
    fn a_mark_drawn_whole_has_no_values_to_split_by() {
        let held = |mark: &str, plot: &str| {
            let yaml = format!(
                "
data:
  t:
    type: table
    query: SELECT i AS a, i AS b, i % 3 AS g FROM range(1024) AS t(i)
plot:
  - {{ mark: dot, data: {{ from: t }}, x: a, y: b, fx: g{mark} }}
{plot}"
            );
            facts_of(&mut facts_session(&yaml)).facet_values.is_empty()
        };
        assert!(!held("", ""));
        assert!(held(", facet: null", ""));
        assert!(held("", "projectionType: mercator\n"));
    }

    /// The statement the facts are measured over, as the cache keys on it.
    fn facts_statement(session: &Session) -> String {
        let selections = session.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let nav = session.navigation_passes(0);
        brightfield_sql::emit::emit_query_sampled(
            &session.spec,
            0,
            None,
            selections_ref,
            &nav,
            None,
        )
        .expect("the fixture emits")
        .sql
    }

    /// **The cached answer is the measured answer, bit for bit.**
    ///
    /// The domains are compared as raw f64 bits rather than with `==`, because
    /// the axis a reader sees is drawn from those two numbers and a domain
    /// that differs in the last place is a domain that moved. The fixture is
    /// checked to be one a sample WOULD move: the drawn rows span strictly
    /// less than the table, so serving a domain inferred from them instead
    /// would be visible.
    ///
    /// **`categories` is compared as a SET, and that is not a weakening.** It
    /// is the value set behind a colour scale, and the statement that produces
    /// it is a bare `SELECT DISTINCT` — no `ORDER BY`, on purpose, because
    /// `restored_colour_categories` in `brightfield-render` orders it and
    /// splitting that rule across a SQL collation and a Rust comparator is
    /// what the engine declines to do. So DuckDB is free to hand back a
    /// different permutation on each scan, and it does: comparing the field
    /// as a list made this test fail once in a full serialised run and pass
    /// on its own. `band_categories` IS compared in order, because there the
    /// order is the whole payload — a band scale gives each category a slot
    /// by its index in that list.
    #[test]
    fn a_cached_fact_set_is_bit_identical_to_a_re_measured_one() {
        let mut session = facts_session(&facts_fixture("warm", ""));

        let measured = facts_of(&mut session);
        let served = facts_of(&mut session);

        // Re-measuring is reached through the data-changed seam, so this arm
        // runs the statements again rather than reading them back from the
        // map it is being compared against.
        assert!(
            session.observe_data_fingerprint("the same rows, reported anew"),
            "the fixture must retire the derived state for this arm to re-measure"
        );
        let again = facts_of(&mut session);

        let bits = |f: &MarkFacts| {
            let mut sets: Vec<(String, Vec<String>)> = f.categories.clone();
            for (_, cats) in &mut sets {
                cats.sort();
            }
            sets.sort();
            (
                f.rows,
                f.x_domain.map(|(lo, hi)| (lo.to_bits(), hi.to_bits())),
                f.y_domain.map(|(lo, hi)| (lo.to_bits(), hi.to_bits())),
                sets,
                f.band_categories.clone(),
            )
        };
        assert_eq!(
            bits(&served),
            bits(&measured),
            "the served fact set differs from the one that was measured"
        );
        assert_eq!(
            bits(&served),
            bits(&again),
            "the served fact set differs from a freshly measured one"
        );

        // Fixture check: a sample would otherwise move this axis. The drawn
        // batch spans strictly inside the restored domain, so a cache serving
        // the wrong thing has somewhere wrong to land.
        let drawn = session.execute_mark(0).expect("the sampled mark draws");
        let spread = column_as_f64_vec(&drawn, "spread");
        let drawn_lo = spread.iter().copied().fold(f64::INFINITY, f64::min);
        let drawn_hi = spread.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let (lo, hi) = measured.x_domain.expect("a continuous x domain");
        assert!(
            drawn_lo > lo && drawn_hi < hi,
            "fixture check: the drawn rows span {drawn_lo}..{drawn_hi}, the table \
             {lo}..{hi} — a sample does not move this axis, so the test proves nothing"
        );
        assert!(
            !measured.band_categories.is_empty() && !measured.categories.is_empty(),
            "fixture check: the band order and the colour set must both be \
             populated, or the comparison above covers neither: {measured:?}"
        );
    }

    /// **A selection re-measures the facts, because it moves the statement.**
    ///
    /// The live predicate and the mark's own SQL are not two terms the key has
    /// to carry separately: the emitter folds the predicate INTO the
    /// statement, so there is one string to key on. This test therefore reads
    /// the statement before and after and asserts it moved — without that
    /// read, a cache keyed to nothing at all would pass.
    #[test]
    fn a_selection_moves_the_statement_and_the_facts_follow() {
        let mut session = facts_session(&facts_fixture("warm", ", filterBy: $sel"));

        let before = facts_of(&mut session);
        let statement_before = facts_statement(&session);

        session.propagate_selection(
            "sel",
            ComponentPath("plot0".to_string()),
            Predicate::Expr("\"spread\" < 100".to_string()),
        );

        let statement_after = facts_statement(&session);
        assert_ne!(
            statement_before, statement_after,
            "the fixture's selection never reached the statement, so this test \
             would pass on a cache keyed to nothing at all"
        );
        let after = facts_of(&mut session);
        assert!(
            after.rows < before.rows,
            "the facts were served from before the selection: {} rows then, {} now",
            before.rows,
            after.rows
        );
    }

    /// The facts without a selection hold still as a brush moves, on a plot
    /// that also highlights by it: the second brush measures nothing.
    #[test]
    fn a_moving_brush_does_not_re_measure_the_facts_without_it() {
        let yaml = format!(
            "{}  - select: highlight\n    by: $sel\n",
            facts_fixture("warm", ", filterBy: $sel")
        );
        let mut session = facts_session(&yaml);
        let mut measure = |brush: &str| {
            session.propagate_selection(
                "sel",
                ComponentPath("plot0".to_string()),
                Predicate::Expr(brush.to_string()),
            );
            let drawn = session.emitted_sql_for_mark(0).expect("the mark emits");
            assert!(
                drawn.contains("__bf_selected"),
                "the fixture does not highlight, so this test proves nothing: {drawn}"
            );
            session.clear_executed_sql();
            let facts = session
                .unselected_mark_facts(0)
                .expect("the mark is sampled and names a selection")
                .expect("the facts query runs");
            (facts.rows, session.executed_sql().len())
        };

        let (rows, statements) = measure("\"spread\" < -1");
        assert_eq!(rows, 1024);
        assert!(statements > 0, "the first brush measures the facts");
        assert_eq!(measure("\"spread\" < -2"), (1024, 0));
    }

    /// **A navigation extent re-measures the facts, for the same reason.**
    ///
    /// This is the other half of what a pan does. Mid-gesture the session's
    /// extent has not moved, so the statement holds still and the measurement
    /// is served back; on settle the extent lands here, the statement moves,
    /// and the domains are measured over the new frame.
    #[test]
    fn a_settled_navigation_extent_moves_the_statement_and_the_facts_follow() {
        let mut session = facts_session(&facts_fixture("warm", ""));

        let before = facts_of(&mut session);
        let statement_before = facts_statement(&session);

        let plot = session
            .mark_plot_path(0)
            .expect("the fixture's mark sits in a plot");
        session.set_navigation_extent(
            &plot,
            NavigationExtent {
                x: Some(AxisExtent::new("spread", 0.0, 99.0)),
                y: None,
            },
        );

        let statement_after = facts_statement(&session);
        assert_ne!(
            statement_before, statement_after,
            "the fixture's extent never reached the statement"
        );
        let after = facts_of(&mut session);
        assert!(
            after.rows < before.rows,
            "the facts were served from the full extent: {} rows then, {} now",
            before.rows,
            after.rows
        );
        let (_, hi) = after.x_domain.expect("a continuous x domain");
        assert!(
            hi <= 99.0,
            "the restored domain still spans the pre-navigation frame: {hi}"
        );
    }

    /// **A channel edit re-measures the facts, and the statement cannot see it.**
    ///
    /// The statement a row-level dot emits names its source and its filters,
    /// not its channels. So moving `fill` to another column changes WHICH
    /// column the colour set is read from while leaving the key byte-identical
    /// — asserted here, so the test is about the retirement seam rather than
    /// about the key. Drop `facts_cache` from `invalidate_derived_state` and
    /// the plot goes on drawing the old column's categories.
    #[test]
    fn a_channel_edit_re_measures_the_facts_under_an_unchanged_statement() {
        let mut session = facts_session(&facts_fixture("warm", ""));

        let before = facts_of(&mut session);
        let statement_before = facts_statement(&session);
        let warm: Vec<String> = before
            .categories
            .iter()
            .flat_map(|(_, cats)| cats.clone())
            .collect();
        assert!(
            warm.iter().all(|c| c.starts_with("warm-")),
            "fixture check: the colour set should come from `warm`: {warm:?}"
        );

        let (spec, analysis) = parse_and_analyse(&facts_fixture("cool", ""));
        session.reload_spec(spec, analysis);

        let statement_after = facts_statement(&session);
        assert_eq!(
            statement_before, statement_after,
            "the fixture's channel edit DID move the statement, so the key \
             would have caught it and this test says nothing about the seam"
        );
        let after = facts_of(&mut session);
        let cool: Vec<String> = after
            .categories
            .iter()
            .flat_map(|(_, cats)| cats.clone())
            .collect();
        assert!(
            !cool.is_empty() && cool.iter().all(|c| c.starts_with("cool-")),
            "the colour set was served from before the edit: {cool:?}"
        );
    }

    /// **The executed-SQL record can see a domain-restoration statement.**
    ///
    /// The gate for a navigation move is that the record stays empty across
    /// it. An empty record is worth nothing unless this class of statement
    /// reaches the record in the first place, which is what this pins.
    #[test]
    fn a_measured_fact_set_reaches_the_executed_sql_record() {
        let mut session = facts_session(&facts_fixture("warm", ""));
        session.clear_executed_sql();

        let _ = facts_of(&mut session);
        let measured = session.executed_sql();
        assert!(
            measured.iter().any(|sql| sql.contains("__bf_facts")),
            "the domain-restoration statement did not reach the record: {measured:#?}"
        );

        session.clear_executed_sql();
        let _ = facts_of(&mut session);
        assert!(
            session.executed_sql().is_empty(),
            "the second call re-ran statements: {:#?}",
            session.executed_sql()
        );
    }

    #[test]
    fn interval_stacked_rect_stays_unsampled_and_normalized_area_omits_raw_sum_extent() {
        // 1. An unbinned stacked rect whose band comes from `interval` must stay
        // unsampled so bucket totals are not cut by sampling individual raw keys.
        let rect_yaml = "
data:
  t:
    query: \"SELECT range AS ts, (range % 2)::VARCHAR AS s, 10.0 AS v FROM range(200)\"
plot:
  - mark: rectY
    data: { from: t }
    x: ts
    interval: 10
    y: v
    fill: s
";
        let (rect_spec, rect_analysis) = parse_and_analyse(rect_yaml);
        let mut rect_session = Engine::new()
            .load_spec(rect_spec, rect_analysis, None)
            .expect("loads")
            .session;
        rect_session.set_sample(Some(SampleRate::from_modulus(4).expect("rate")));
        assert!(
            rect_session.unsampled_mark_facts(0).is_none(),
            "interval-stacked rect should remain unsampled"
        );
        let batches = rect_session.execute_mark(0).expect("executes");
        let row_count: usize = batches.iter().map(RecordBatch::num_rows).sum();
        assert_eq!(row_count, 200);

        // 2. A sampled stacked area with `offset: normalize` must not report raw
        // summed totals as `y_domain`, which would squash drawn [0, 1] shares.
        let area_yaml = "
data:
  t:
    query: \"SELECT (range // 2) AS k, (range % 2)::VARCHAR AS s, 500.0 AS v FROM range(200)\"
plot:
  - mark: areaY
    data: { from: t }
    x: k
    y: v
    fill: s
    offset: normalize
";
        let (area_spec, area_analysis) = parse_and_analyse(area_yaml);
        let mut area_session = Engine::new()
            .load_spec(area_spec, area_analysis, None)
            .expect("loads")
            .session;
        area_session.set_sample(Some(SampleRate::from_modulus(4).expect("rate")));
        let facts = area_session
            .unsampled_mark_facts(0)
            .expect("sampled area has facts")
            .expect("facts succeed");
        assert_eq!(
            facts.y_domain, None,
            "offset: normalize must not report raw summed y_domain"
        );

        // 3. A sampled unbinned `rectY` under plot-level `stackOffset: normalize`
        // inherits normalization (so `y_domain` is None), while explicit
        // mark-level `offset: null` overrides the plot and restores raw sums.
        let rect_norm_yaml = "
data:
  t:
    query: \"SELECT (range // 2) AS k, (range // 2) + 1 AS k2, (range % 2)::VARCHAR AS s, 500.0 AS v FROM range(200)\"
plot:
  - mark: rectY
    data: { from: t }
    x1: k
    x2: k2
    y: v
    fill: s
stackOffset: normalize
";
        let (rn_spec, rn_analysis) = parse_and_analyse(rect_norm_yaml);
        let mut rn_session = Engine::new()
            .load_spec(rn_spec, rn_analysis, None)
            .expect("loads")
            .session;
        rn_session.set_sample(Some(SampleRate::from_modulus(4).expect("rate")));
        let rn_facts = rn_session
            .unsampled_mark_facts(0)
            .expect("sampled rectY has facts")
            .expect("facts succeed");
        assert_eq!(
            rn_facts.y_domain, None,
            "rectY inheriting plot stackOffset: normalize must not report raw summed y_domain"
        );

        let rect_null_yaml = "
data:
  t:
    query: \"SELECT (range // 2) AS k, (range // 2) + 1 AS k2, (range % 2)::VARCHAR AS s, 500.0 AS v FROM range(200)\"
plot:
  - mark: rectY
    data: { from: t }
    x1: k
    x2: k2
    y: v
    fill: s
    offset: null
stackOffset: normalize
";
        let (r0_spec, r0_analysis) = parse_and_analyse(rect_null_yaml);
        let mut r0_session = Engine::new()
            .load_spec(r0_spec, r0_analysis, None)
            .expect("loads")
            .session;
        r0_session.set_sample(Some(SampleRate::from_modulus(4).expect("rate")));
        let r0_facts = r0_session
            .unsampled_mark_facts(0)
            .expect("sampled rectY with offset: null has facts")
            .expect("facts succeed");
        assert_eq!(
            r0_facts.y_domain,
            Some((1000.0, 1000.0)),
            "explicit mark-level offset: null must override plot stackOffset and restore summed y_domain"
        );

        // 4. Bare `rect` with `x1`/`x2` + `y` + `fill` stacks under sampling:
        // each sampled span keeps both series whole and reports the 1000.0 sum.
        let bare_rect_yaml = "
data:
  t:
    query: \"SELECT (range // 2) AS lo, (range // 2) + 1 AS hi, (range % 2)::VARCHAR AS s, 500.0 AS v FROM range(200)\"
plot:
  - mark: rect
    data: { from: t }
    x1: lo
    x2: hi
    y: v
    fill: s
";
        let (bare_spec, bare_analysis) = parse_and_analyse(bare_rect_yaml);
        let mut bare_session = Engine::new()
            .load_spec(bare_spec, bare_analysis, None)
            .expect("loads")
            .session;
        bare_session.set_sample(Some(SampleRate::from_modulus(4).expect("rate")));
        let bare_facts = bare_session
            .unsampled_mark_facts(0)
            .expect("sampled bare rect has facts")
            .expect("facts succeed");
        assert_eq!(
            bare_facts.y_domain,
            Some((1000.0, 1000.0)),
            "bare rect should report summed stack totals"
        );

        // 5. An unbinned `rectY` with NO series column that inherits plot-level
        // `stackOffset: normalize` is recognised as stacking everywhere:
        // (a) repeated spans compress via `BarSumPass` (no sampling needed);
        // (b) unique spans fall through to sampling and report `y_domain: None`
        //     rather than raw 500.0 values.
        let unsplit_summed_yaml = "
data:
  t:
    query: \"SELECT (range // 2) AS lo, (range // 2) + 1 AS hi, 500.0 AS v FROM range(200)\"
plot:
  - mark: rectY
    data: { from: t }
    x1: lo
    x2: hi
    y: v
stackOffset: normalize
";
        let (us_spec, us_analysis) = parse_and_analyse(unsplit_summed_yaml);
        let mut us_session = Engine::new()
            .load_spec(us_spec, us_analysis, None)
            .expect("loads")
            .session;
        us_session.set_sample(Some(SampleRate::from_modulus(4).expect("rate")));
        assert!(
            us_session.unsampled_mark_facts(0).is_none(),
            "unsplit rectY with repeated spans under stackOffset: normalize should sum via BarSumPass"
        );

        let unsplit_sampled_yaml = "
data:
  t:
    query: \"SELECT range AS lo, range + 1 AS hi, 500.0 AS v FROM range(200)\"
plot:
  - mark: rectY
    data: { from: t }
    x1: lo
    x2: hi
    y: v
stackOffset: normalize
";
        let (un_spec, un_analysis) = parse_and_analyse(unsplit_sampled_yaml);
        let mut un_session = Engine::new()
            .load_spec(un_spec, un_analysis, None)
            .expect("loads")
            .session;
        un_session.set_sample(Some(SampleRate::from_modulus(4).expect("rate")));
        let un_facts = un_session
            .unsampled_mark_facts(0)
            .expect("sampled unsplit normalized rectY has facts")
            .expect("facts succeed");
        assert_eq!(
            un_facts.y_domain, None,
            "unsplit rectY inheriting plot stackOffset: normalize must report y_domain: None"
        );

        // 6. A sampled, unsplit `areaY` with unique x values and
        // `offset: normalize` (with or without `z: null`) stacks in the
        // renderer, so `y_domain` must be `None` rather than raw 500.0 values.
        for z_clause in ["", "\n    z: null"] {
            let unsplit_area_yaml = format!(
                "
data:
  t:
    query: \"SELECT range AS k, 500.0 AS v FROM range(200)\"
plot:
  - mark: areaY
    data: {{ from: t }}
    x: k
    y: v
    offset: normalize{z_clause}
"
            );
            let (ua_spec, ua_analysis) = parse_and_analyse(&unsplit_area_yaml);
            let mut ua_session = Engine::new()
                .load_spec(ua_spec, ua_analysis, None)
                .expect("loads")
                .session;
            ua_session.set_sample(Some(SampleRate::from_modulus(4).expect("rate")));
            let ua_facts = ua_session
                .unsampled_mark_facts(0)
                .expect("sampled unsplit normalized areaY has facts")
                .expect("facts succeed");
            assert_eq!(
                ua_facts.y_domain, None,
                "unsplit areaY with offset: normalize ({z_clause}) must report y_domain: None"
            );
        }
    }
}
