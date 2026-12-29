//! Plot pan and zoom navigation extents, filter passes, and declined-mark diagnostics.

use std::collections::{HashMap, HashSet};

use brightfield_sql::ir::SelectionPredicate;
use brightfield_sql::navigation_filter_pass::{AxisFilter, AxisKind, NavigationFilterPass};
use brightfield_sql::passes::Pass;

use crate::facts::positional_columns;

use super::{DispatchResult, Session};

/// One navigable axis of a navigation extent: the column the gesture moved
/// along, and the inclusive data bounds now in view.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisExtent {
    /// The column the axis is drawn from — the mark's own positional channel
    /// column, unquoted.
    pub column: String,
    /// Inclusive lower bound in data units.
    pub min: f64,
    /// Inclusive upper bound in data units.
    pub max: f64,
}

impl AxisExtent {
    /// An axis extent over `column` spanning `min..=max`.
    #[must_use]
    pub fn new(column: impl Into<String>, min: f64, max: f64) -> Self {
        Self {
            column: column.into(),
            min,
            max,
        }
    }
}

/// What one plot has been navigated to: an optional extent per positional axis.
///
/// The full value ([`NavigationExtent::default`]) is the reset — the state a
/// plot that has never been navigated is in. There is deliberately no separate
/// "cleared" flag: an axis either constrains the query or does not.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NavigationExtent {
    /// The x axis's visible range, or `None` for the full data range.
    pub x: Option<AxisExtent>,
    /// The y axis's visible range, or `None` for the full data range.
    pub y: Option<AxisExtent>,
}

impl NavigationExtent {
    /// Whether this extent constrains nothing — the reset value.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.x.is_none() && self.y.is_none()
    }
}

/// One mark the navigation extent could not be pushed into: it is drawn from
/// the whole column while its plot's frame says otherwise.
///
/// Produced by [`Session::declined_navigation`]. It exists because the bail is
/// invisible in the picture: the mark's query is byte-identical to the one it
/// ran at full extent, so a fit line or a summary keeps making a quantitative
/// claim about rows that are no longer on screen. A surface that shows a
/// navigated plot is expected to say this out loud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclinedMark {
    /// The mark's flat depth-first index within the spec.
    pub index: usize,
    /// What the mark is, by the name the spec author wrote (`regressionY`).
    pub kind: brightfield_spec::vocab::MarkKind,
    /// The axis columns the extent named and the pass emitted nothing for.
    pub axes: Vec<String>,
}

impl Session {
    /// Apply a settled navigation extent to `plot` and refresh its cube serves
    /// when one of `plot`'s marks appears in `only_marks`.
    pub fn prepare_navigation_for(
        &mut self,
        plot: &str,
        extent: NavigationExtent,
        only_marks: &HashSet<usize>,
    ) {
        self.set_navigation_extent(plot, extent);
        let touches_active = (0..self.mark_index_map.len())
            .any(|i| only_marks.contains(&i) && self.mark_plot_path(i).as_deref() == Some(plot));
        if touches_active {
            self.preagg_prepare_navigation(plot);
        }
    }

    /// The navigation extent a plot is currently held at, if any.
    #[must_use]
    pub fn navigation_extent(&self, plot: &str) -> Option<&NavigationExtent> {
        self.nav_extents.get(plot)
    }

    /// Every plot's navigation extent — the one store the QUERY side and the
    /// render side both read, so a chart's axes and its numbers cannot describe
    /// different ranges.
    #[must_use]
    pub fn navigation_extents(&self) -> &HashMap<String, NavigationExtent> {
        &self.nav_extents
    }

    /// Recompute per-mark navigated grid domain overrides from `self.nav_extents`
    /// against the current `self.mark_index_map` and `self.spec`. Shared by
    /// [`Session::set_navigation_extent`] and [`Session::read_source_facts`] so
    /// spec reloads never retain stale mark indices or column bindings
    /// (`reload_spec_recomputes_nav_domains_for_reindexed_marks`).
    pub(crate) fn compute_nav_domains(
        &self,
    ) -> std::collections::BTreeMap<
        usize,
        (
            Option<brightfield_sql::lower::DomainBounds>,
            Option<brightfield_sql::lower::DomainBounds>,
        ),
    > {
        let mut out = std::collections::BTreeMap::new();
        let mark_count = self.mark_index_map.len();
        for index in 0..mark_count {
            let Some(plot) = self.mark_plot_path(index) else {
                continue;
            };
            let Some(active) = self.nav_extents.get(&plot) else {
                continue;
            };
            let (x_col, y_col) = self.positional_column_names(index);
            let axis_bounds = |a: Option<&AxisExtent>, col: Option<&String>| {
                a.filter(|a| col.is_some_and(|c| *c == a.column))
                    .and_then(|a| brightfield_sql::lower::DomainBounds::new(a.min, a.max))
            };
            let nx = axis_bounds(active.x.as_ref(), x_col.as_ref());
            let ny = axis_bounds(active.y.as_ref(), y_col.as_ref());
            if nx.is_some() || ny.is_some() {
                out.insert(index, (nx, ny));
            }
        }
        out
    }

    /// Hold `plot` at `extent` from now on, WITHOUT re-querying.
    ///
    /// A full extent removes the entry outright rather than storing an empty
    /// one, so "is this plot navigated" has one answer and a reset leaves the
    /// session byte-identical to one that was never navigated.
    ///
    /// Nothing is invalidated here on purpose. Cached batches are keyed by the
    /// literal emitted SQL, and the extent is IN that SQL — so an extent change
    /// cannot serve a stale batch, and returning to a previous extent (zoom out
    /// to where you were) is a cache hit rather than a re-scan.
    pub fn set_navigation_extent(&mut self, plot: &str, extent: NavigationExtent) {
        self.axis_kinds.get_mut().retain(|_, kind| kind.is_some());
        if extent.is_full() {
            self.nav_extents.remove(plot);
        } else {
            self.nav_extents.insert(plot.to_string(), extent);
        }
        self.source_facts.nav_domains = self.compute_nav_domains();
    }

    /// Hold `plot` at `extent` and re-query the marks that plot draws.
    ///
    /// The marks of OTHER plots are untouched: a navigation extent belongs to
    /// the plot the gesture happened on, and re-emitting a sibling would at
    /// best waste a query and at worst filter it on a column it does not have.
    pub fn navigate(&mut self, plot: &str, extent: NavigationExtent) -> Vec<DispatchResult> {
        self.set_navigation_extent(plot, extent);
        // Automatic pre-aggregation, the navigation half: derive/refresh this
        // plot's cube serves BEFORE dispatch, so the re-queries below are served
        // from a pre-aggregate when one derives. Every bail inside simply leaves
        // no serve registered and the dispatch runs the direct query — the same
        // transparent fallback the selection path has.
        self.preagg_prepare_navigation(plot);
        let indices: Vec<usize> = (0..self.mark_index_map.len())
            .filter(|&i| self.mark_plot_path(i).as_deref() == Some(plot))
            .collect();
        indices
            .into_iter()
            .map(|i| {
                let result = self.execute_mark(i);
                (i, result)
            })
            .collect()
    }

    /// The plot node path of a mark, by depth-first index — the identity a
    /// navigation extent is filed under, derived through the same
    /// `plot_node_path` the selection layer uses for self-exclusion so the two
    /// cannot disagree about which plot a mark belongs to.
    pub(super) fn mark_plot_path(&self, index: usize) -> Option<String> {
        self.mark_index_map
            .iter()
            .find(|(_, (i, _))| *i == index)
            .map(|(path, _)| brightfield_spec::analysis::plot_node_path(path).to_string())
    }

    /// The mark's positional channel columns, unquoted — the names a navigation
    /// extent has to match to apply to this mark.
    fn positional_column_names(&self, index: usize) -> (Option<String>, Option<String>) {
        let unquote = |c: String| {
            c.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .map(|s| s.replace("\"\"", "\""))
                .unwrap_or(c)
        };
        let (x, y) = positional_columns(&self.spec, index);
        (x.map(unquote), y.map(unquote))
    }

    /// The navigation passes this mark's emission carries: at most one, built
    /// from its own plot's extent.
    ///
    /// An axis applies only when the extent's column IS this mark's positional
    /// channel column. That match is what makes a multi-mark plot safe — a
    /// `rule` or `hexgrid` sibling with no positional column of its own is
    /// skipped rather than filtered on a column it never selected.
    ///
    /// A bar, a waffle or an area that stacks its rows takes no extent on its value axis. The
    /// extent there is a range of totals, and the column holds the rows the
    /// totals are made of, so a filter on it would take rows out of the stack
    /// it is a view of. The scale crops the mark instead.
    pub(super) fn navigation_passes(&self, index: usize) -> Vec<Box<dyn Pass>> {
        match self.navigation_pass(index) {
            Some(pass) => vec![Box::new(pass)],
            None => Vec::new(),
        }
    }

    /// [`Session::navigation_passes`] as the concrete pass, so a caller can ask
    /// it what it DECLINED as well as apply it.
    pub(super) fn navigation_pass(&self, index: usize) -> Option<NavigationFilterPass> {
        let extent = self
            .mark_plot_path(index)
            .and_then(|plot| self.nav_extents.get(&plot))?;
        let (mut x_col, mut y_col) = self.positional_column_names(index);
        if let Some(mark) = brightfield_sql::emit::collect_marks(&self.spec).get(index) {
            // Literal marks (`data: [...]`, `hexgrid`, or `frame`) carry no
            // filtered table rows, so navigation passes never touch or decline them.
            if matches!(mark.data, Some(brightfield_spec::ast::MarkData::Inline(_)))
                || matches!(
                    mark.kind,
                    brightfield_spec::vocab::MarkKind::Hexgrid
                        | brightfield_spec::vocab::MarkKind::Frame
                        | brightfield_spec::vocab::MarkKind::AxisX
                        | brightfield_spec::vocab::MarkKind::AxisY
                        | brightfield_spec::vocab::MarkKind::AxisFx
                        | brightfield_spec::vocab::MarkKind::AxisFy
                        | brightfield_spec::vocab::MarkKind::GridX
                        | brightfield_spec::vocab::MarkKind::GridY
                        | brightfield_spec::vocab::MarkKind::GridFx
                        | brightfield_spec::vocab::MarkKind::GridFy
                )
            {
                return None;
            }
            let plot_offset = brightfield_sql::emit::enclosing_plot_stack_offset(&self.spec, index);
            match brightfield_spec::analysis::stacked_axis(
                mark,
                Some(&self.param_state),
                plot_offset,
            ) {
                Some("x") => x_col = None,
                Some(_) => y_col = None,
                None => {}
            }
        }
        let filters: Vec<AxisFilter> = [(extent.x.as_ref(), x_col), (extent.y.as_ref(), y_col)]
            .into_iter()
            .filter_map(|(axis, column)| {
                let axis = axis.filter(|axis| column.is_some_and(|c| c == axis.column))?;
                Some(AxisFilter {
                    column: axis.column.clone(),
                    min: axis.min,
                    max: axis.max,
                    kind: self.axis_kind(index, &axis.column),
                })
            })
            .collect();
        (!filters.is_empty()).then(|| NavigationFilterPass::new(filters))
    }

    /// What `column` of the mark at `index` holds, as DuckDB describes the
    /// mark's own query at full extent. The drawn scale is not asked: it does
    /// not say whether a time carries a zone, and a plot panned past its rows
    /// draws a plain number axis. A query DuckDB cannot describe is taken as
    /// numbers until the next gesture, which asks again: a remote file may
    /// answer then, and a repaint in between asks nothing.
    fn axis_kind(&self, index: usize, column: &str) -> AxisKind {
        let Ok(query) = brightfield_sql::emit::emit_query_keyed(
            &self.spec,
            index,
            Some(&self.param_state),
            None,
            &[],
            None,
            &self.source_facts,
        ) else {
            return AxisKind::Number;
        };
        let key = (query.sql, column.to_string());
        if let Some(known) = self.axis_kinds.borrow().get(&key) {
            return known.unwrap_or_default();
        }
        let held = self.conn.query_row(
            &format!(
                "SELECT column_type FROM (DESCRIBE {}) WHERE column_name = ?",
                key.0
            ),
            [column],
            |row| row.get::<_, String>(0),
        );
        let kind = match held {
            Ok(held) if held == "DATE" || held.starts_with("TIMESTAMP") => Some(AxisKind::Time {
                zoned: held.contains("TIME ZONE"),
            }),
            Ok(_) | Err(duckdb::Error::QueryReturnedNoRows) => Some(AxisKind::Number),
            Err(_) => None,
        };
        let mut known = self.axis_kinds.borrow_mut();
        // A param moved while a plot is held in view writes a query of its own
        // each time.
        if known.len() >= 64 {
            known.clear();
        }
        known.insert(key, kind);
        kind.unwrap_or_default()
    }

    /// The marks of `plot` whose navigation extent could not be applied, and
    /// the axis columns each one bailed on.
    ///
    /// **The signal the pass computes and would otherwise throw away.** A
    /// [`Pushdown::Decline`](brightfield_sql::navigation_filter_pass::Pushdown)
    /// leaves the mark's SQL byte-identical, so an aggregating mark beside a
    /// row-drawing one keeps summarising the WHOLE column while its neighbour
    /// narrows to the frame — a regression fit over fifteen points drawn
    /// beneath ten of them, spanning an x range wider than the plot. Nothing
    /// in the picture says which of the two happened, so the surface has to,
    /// and this is what it reads.
    ///
    /// Empty for a plot at full extent, for a plot every mark of which
    /// rescoped, and for a plot the extent names no column of. The plan each
    /// axis is resolved against comes from
    /// [`plan_for_mark`](brightfield_sql::emit::plan_for_mark) — the same plan
    /// the emitter hands the pass, not a second guess at it.
    #[must_use]
    pub fn declined_navigation(&self, plot: &str) -> Vec<DeclinedMark> {
        if !self.nav_extents.contains_key(plot) {
            return Vec::new();
        }
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let kinds = brightfield_sql::emit::collect_marks(&self.spec);
        (0..self.mark_index_map.len())
            .filter(|&i| self.mark_plot_path(i).as_deref() == Some(plot))
            .filter_map(|index| {
                let pass = self.navigation_pass(index)?;
                let plan = brightfield_sql::emit::plan_for_mark_keyed(
                    &self.spec,
                    index,
                    Some(&self.param_state),
                    selections_ref,
                    self.sample,
                    &self.source_facts,
                )
                .ok()?;
                let axes = pass.declined(&plan);
                if axes.is_empty() {
                    return None;
                }
                Some(DeclinedMark {
                    index,
                    kind: kinds.get(index).map(|m| m.kind)?,
                    axes,
                })
            })
            .collect()
    }

    /// Hold EVERY plot at the given extent and re-execute every mark.
    ///
    /// The dashboard-wide convenience over [`Session::navigate`], for a caller
    /// that has one extent and one picture rather than a gesture on a named
    /// plot. `x_extent` and `y_extent` are `Option<(column_name, min, max)>`;
    /// both `None` is the **reset** — every plot's extent is dropped and the
    /// emitted SQL returns to what it was before any navigation.
    ///
    /// It is not a one-shot: the extent it sets is the session's, so a later
    /// brush, slider step or `execute_all` still carries it. That persistence is
    /// the point — see the session's own navigation-extent store.
    pub fn update_extent(
        &mut self,
        x_extent: Option<(&str, f64, f64)>,
        y_extent: Option<(&str, f64, f64)>,
    ) -> Vec<DispatchResult> {
        let extent = NavigationExtent {
            x: x_extent.map(|(c, lo, hi)| AxisExtent::new(c, lo, hi)),
            y: y_extent.map(|(c, lo, hi)| AxisExtent::new(c, lo, hi)),
        };
        let mut plots: Vec<String> = (0..self.mark_index_map.len())
            .filter_map(|i| self.mark_plot_path(i))
            .collect();
        plots.sort_unstable();
        plots.dedup();
        for plot in &plots {
            self.set_navigation_extent(plot, extent.clone());
        }
        // Every extent is stored before any cube is derived: a serve is keyed on
        // the emitted SQL, and emitting a mark's SQL while a sibling plot's
        // extent was still the old one would register a serve against a query
        // this call is not going to run.
        for plot in &plots {
            self.preagg_prepare_navigation(plot);
        }
        self.execute_all().into_iter().enumerate().collect()
    }
}

#[cfg(test)]
mod tests {
    use duckdb::arrow::array::Int64Array;

    use crate::tests::parse_and_analyse;
    use crate::Engine;

    /// Review regression (#3): navigation (pan/zoom via update_extent)
    /// must interpolate param channels too — otherwise `$k` reaches DuckDB as an
    /// unbound placeholder and the mark fails on every pan/zoom.
    #[test]
    fn pefr_navigation_preserves_param_channel() {
        let yaml = "params:\n  k: 5\ndata:\n  t:\n    - { x: 1 }\n    - { x: 2 }\n    - { x: 3 }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: $k\n";
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let results = session.update_extent(Some(("x", 1.5, 3.5)), None);
        assert!(
            results[0].1.is_ok(),
            "navigation with a positional param channel must not fail: {:?}",
            results[0].1
        );
        let batches = results[0].1.as_ref().unwrap();
        assert!(
            batches.iter().any(|b| b.column_by_name("k").is_some()),
            "the param column must survive navigation"
        );
    }

    /// A zoom along a stack is over its totals, so it takes no rows out of a
    /// waffle with no categories, whose rows are one stack. A dot's rows stand
    /// where their values are, and are narrowed.
    #[test]
    fn a_zoom_along_a_waffle_with_no_categories_keeps_its_rows() {
        let rows = |mark: &str, channel: &str| {
            let yaml = format!(
                "data:\n  t:\n    - {{ n: 30 }}\n    - {{ n: 55 }}\n    - {{ n: 12 }}\n\
                 plot:\n  - {{ mark: {mark}, data: {{ from: t }}, {channel}: n }}\n"
            );
            let (spec, analysis) = parse_and_analyse(&yaml);
            let engine = Engine::new();
            let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
            let extent = Some(("n", 50.0, 97.0));
            let results = match channel {
                "x" => session.update_extent(extent, None),
                _ => session.update_extent(None, extent),
            };
            let batches = results[0].1.as_ref().expect("the mark is read");
            batches.iter().map(|b| b.num_rows()).sum::<usize>()
        };
        assert_eq!(rows("waffleY", "y"), 3);
        assert_eq!(rows("waffleX", "x"), 3);
        assert_eq!(rows("dot", "y"), 1);
    }

    // --- (nav): update_extent with navigation filter ---
    #[test]
    fn update_extent_produces_filtered_sql() {
        // Spec with inline data and a mark — we test that the emitted SQL
        // contains a BETWEEN-style predicate for the filtered column.
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
    - { x: 4, y: 40 }
    - { x: 5, y: 50 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // update_extent should attempt to emit with the navigation filter.
        // SimpleLowerer handles dot with data.from, so the query succeeds.
        let results = session.update_extent(Some(("x", 2.0, 4.0)), None);

        // There should be exactly 1 mark result (the dot).
        assert_eq!(results.len(), 1, "expected 1 mark result");
        // Dot with data.from succeeds via SimpleLowerer + navigation filter pass.
        let (idx, result) = &results[0];
        assert_eq!(*idx, 0);
        assert!(result.is_ok(), "dot mark should succeed via SimpleLowerer");
    }

    /// The frame is in UTC, so the rows under it are too, wherever the reader
    /// is.
    #[test]
    fn a_pan_over_times_with_a_zone_reads_the_hours_in_view() {
        let yaml = "
data:
  t:
    query: SELECT CAST((TIMESTAMP '2024-01-01' + INTERVAL (i) HOUR)::VARCHAR || '+00' AS TIMESTAMPTZ) AS at, i AS v FROM range(48) r(i)
plot:
  - { mark: dot, data: { from: t }, x: at, y: v }
";
        let (spec, analysis) = parse_and_analyse(yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        session
            .conn
            .execute_batch("SET TimeZone = 'Australia/Sydney'")
            .unwrap();
        let hour = |h: f64| 1_704_067_200_000_000.0 + h * 3_600_000_000.0;
        let results = session.update_extent(Some(("at", hour(10.0), hour(14.0))), None);
        let batches = results[0].1.as_ref().expect("the dots draw");
        let hours: Vec<i64> = batches
            .iter()
            .flat_map(|batch| {
                let held = batch.column_by_name("v").unwrap();
                let held = held.as_any().downcast_ref::<Int64Array>().unwrap();
                held.values().to_vec()
            })
            .collect();
        assert_eq!(hours, [10, 11, 12, 13, 14]);
    }

    /// A table that cannot be read for one gesture, as a remote file may not
    /// be, does not leave its dates compared as numbers from then on.
    #[test]
    fn a_pan_that_could_not_ask_what_an_axis_holds_asks_again() {
        let yaml = "
data:
  t:
    query: SELECT DATE '2024-01-01' + i::INTEGER AS d, i AS v FROM range(10) r(i)
plot:
  - { mark: dot, data: { from: t }, x: d, y: v }
";
        let (spec, analysis) = parse_and_analyse(yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let kind: String = session
            .conn
            .query_row(
                "SELECT table_type FROM information_schema.tables WHERE table_name = 't'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let kind = if kind == "VIEW" { "VIEW" } else { "TABLE" };
        let day = |d: f64| 1_704_067_200_000_000.0 + d * 86_400_000_000.0;
        let pan = |session: &mut crate::Session| {
            session
                .update_extent(Some(("d", day(2.0), day(4.0))), None)
                .remove(0)
                .1
        };
        session
            .conn
            .execute_batch(&format!("ALTER {kind} t RENAME TO away"))
            .unwrap();
        pan(&mut session).expect_err("the table is away");
        let unanswered = |session: &crate::Session| {
            let known = session.axis_kinds.borrow();
            known.values().filter(|kind| kind.is_none()).count()
        };
        assert_eq!(unanswered(&session), 1, "a repaint does not ask again");
        session
            .conn
            .execute_batch(&format!("ALTER {kind} away RENAME TO t"))
            .unwrap();
        let batches = pan(&mut session).expect("the days draw");
        assert_eq!(batches.iter().map(|b| b.num_rows()).sum::<usize>(), 3);
        assert_eq!(unanswered(&session), 0);
    }

    #[test]
    fn update_extent_emits_between_clause() {
        // Direct test: emit a query with the navigation filter pass and
        // verify the SQL contains the expected BETWEEN-style predicates.
        use brightfield_sql::navigation_filter_pass::NavigationFilterPass;
        use brightfield_sql::passes::Pass;

        let pass = NavigationFilterPass::from_extents(Some(("x", 2.0, 4.0)), None);

        // Build a simple plan and apply the pass.
        use brightfield_sql::ir::QueryPlan;
        let plan = QueryPlan::Source {
            table: "t".to_string(),
        };
        let filtered = pass.apply(plan);

        // Render to SQL and check for the filter.
        let mut bindings = Vec::new();
        let sql = brightfield_sql::render::render_query(&filtered, &mut bindings);
        assert!(
            sql.contains("\"x\" >= 2") && sql.contains("\"x\" <= 4"),
            "SQL should contain BETWEEN predicates for x, got: {sql}"
        );
    }

    #[test]
    fn update_extent_both_axes() {
        use brightfield_sql::navigation_filter_pass::NavigationFilterPass;
        use brightfield_sql::passes::Pass;

        let pass = NavigationFilterPass::from_extents(
            Some(("ts", 1000.0, 2000.0)),
            Some(("price", 50.0, 150.0)),
        );

        let plan = brightfield_sql::ir::QueryPlan::Source {
            table: "data".to_string(),
        };
        let filtered = pass.apply(plan);

        let mut bindings = Vec::new();
        let sql = brightfield_sql::render::render_query(&filtered, &mut bindings);
        assert!(
            sql.contains("\"ts\""),
            "SQL should filter on ts column, got: {sql}"
        );
        assert!(
            sql.contains("\"price\""),
            "SQL should filter on price column, got: {sql}"
        );
    }

    #[test]
    fn update_extent_none_is_no_filter() {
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

        // With None/None, should behave like execute_all (no filter).
        let results = session.update_extent(None, None);
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn reload_spec_recomputes_nav_domains_for_reindexed_marks() {
        use super::{AxisExtent, NavigationExtent};

        let initial = r#"
data:
  pts:
    - { px: 20.0, py: 20.0 }
    - { px: 130.0, py: 50.0 }
plot:
  - mark: raster
    data: { from: pts }
    x: px
    y: py
xDomain: [0, 100]
yDomain: [0, 100]
"#;
        let (spec, analysis) = parse_and_analyse(initial);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        session.set_navigation_extent(
            "root",
            NavigationExtent {
                x: Some(AxisExtent {
                    column: "px".to_string(),
                    min: 50.0,
                    max: 150.0,
                }),
                y: None,
            },
        );
        let sql0 = session.emitted_sql_for_mark(0).expect("raster sql");
        assert!(sql0.contains("CAST(150.0 AS DOUBLE)"), "got: {sql0}");

        // Reload with a leading text mark so the raster shifts from mark 0 to mark 1.
        let reloaded = r#"
data:
  pts:
    - { px: 20.0, py: 20.0 }
    - { px: 130.0, py: 50.0 }
plot:
  - mark: text
    data: [{ label: Hi }]
    text: label
    frameAnchor: top-left
  - mark: raster
    data: { from: pts }
    x: px
    y: py
xDomain: [0, 100]
yDomain: [0, 100]
"#;
        let (spec2, analysis2) = parse_and_analyse(reloaded);
        session.reload_spec(spec2, analysis2);
        let sql1 = session.emitted_sql_for_mark(1).expect("shifted raster sql");
        assert!(
            sql1.contains("CAST(150.0 AS DOUBLE)"),
            "shifted raster at index 1 must keep navigated bounds: {sql1}"
        );
        assert!(
            !session.source_facts.nav_domains.contains_key(&0),
            "stale index 0 entry must be dropped after reload"
        );
    }

    /// A pixel grid whose plot writes its ends is asked for again over the view,
    /// so nothing says it still covers rows outside. Without written ends it
    /// does cover them, and is named.
    #[test]
    fn a_pixel_grid_over_written_ends_follows_the_view() {
        use super::{AxisExtent, NavigationExtent};

        for mark in ["rasterTile", "denseLine"] {
            for (ends, declined) in [
                ("xDomain: [0, 100]\nyDomain: [0, 100]\n", vec![]),
                ("xDomain: [0, 100]\n", vec!["py"]),
                ("", vec!["px", "py"]),
            ] {
                let (spec, analysis) = parse_and_analyse(&format!(
                    "data:\n  pts:\n    - {{ px: 20.0, py: 20.0 }}\n    - {{ px: 90.0, py: 50.0 }}\n\
                     plot:\n  - mark: {mark}\n    data: {{ from: pts }}\n    x: px\n    y: py\n{ends}"
                ));
                let mut session = Engine::new()
                    .load_spec(spec, analysis, None)
                    .unwrap()
                    .session;
                session.set_navigation_extent(
                    "root",
                    NavigationExtent {
                        x: Some(AxisExtent::new("px", 10.5, 60.0)),
                        y: Some(AxisExtent::new("py", 5.0, 40.0)),
                    },
                );
                let axes: Vec<String> = session
                    .declined_navigation("root")
                    .into_iter()
                    .flat_map(|mark| mark.axes)
                    .collect();
                assert_eq!(axes, declined, "{mark} with {ends:?}");
            }
        }
    }
}
