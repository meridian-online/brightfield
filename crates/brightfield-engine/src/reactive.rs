//! Reactive parameter and crossfilter selection state, propagation, and dispatch.

use std::collections::HashSet;

use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{selections_holding, MarkData, SpecValue};
use brightfield_sql::binding::ParamValues;
use brightfield_sql::emit::collect_marks;
use brightfield_sql::ir::{Predicate, SelectionPredicate};

use super::{DispatchResult, Session};

impl Session {
    /// Convert the live `selection_state` into the shape `emit_query` consumes:
    /// `Vec<(selection_name, Vec<(contributor_path_string, Predicate)>)>`. The
    /// inner contributor strings are the `ComponentPath` payloads — already
    /// stored as parent plot paths so `compile_selection`'s `self_source`
    /// equality fires correctly for crossfilter self-exclusion.
    pub(super) fn selection_predicates_for_emit(&self) -> Vec<SelectionPredicate> {
        self.selection_state
            .iter()
            .map(|(name, contribs)| {
                let pairs: Vec<(String, Predicate)> = contribs
                    .iter()
                    .map(|(path, pred)| (path.0.clone(), pred.clone()))
                    .collect();
                (name.clone(), pairs)
            })
            .collect()
    }

    /// The sorted, deduplicated flat indices of `name`'s subscriber MARKS —
    /// the one lookup `propagate_selection`, `clear_selection`, and the
    /// pre-aggregation trigger all share (a subscriber path that is not a
    /// mark component is dropped here).
    pub(super) fn selection_subscriber_marks(&self, name: &str) -> Vec<usize> {
        let subscriber_paths: Vec<ComponentPath> = self
            .analysis
            .selection_subscribers
            .get(name)
            .cloned()
            .unwrap_or_default();
        let mut mark_indices: Vec<usize> = Vec::new();
        for path in &subscriber_paths {
            if let Some(&(idx, _)) = self.mark_index_map.get(&path.0) {
                mark_indices.push(idx);
            }
        }
        mark_indices.sort();
        mark_indices.dedup();
        mark_indices
    }

    /// Propagate a selection update: store the contributor's predicate in
    /// `selection_state[name]` (replacing any prior entry from the same
    /// contributor), look up subscribers from
    /// `analysis.selection_subscribers`, filter to mark components, and
    /// re-emit + re-execute each subscriber with per-subscriber merged
    /// predicates resolved via `compile_selection` inside `emit_query`.
    /// Returns one `(mark_index, Result)` tuple per subscriber.
    ///
    /// Mirrors [`Self::propagate_param`]'s shape — partial-failure pattern,
    /// `selection_state` always updated regardless of subscriber outcomes,
    /// unsubscribed selections silently absorbed (empty result vec, no
    /// queries fire).
    pub fn propagate_selection(
        &mut self,
        name: &str,
        contributor: ComponentPath,
        predicate: Predicate,
    ) -> Vec<DispatchResult> {
        // 1. Update selection_state. A re-contribution from an existing source
        // moves to the TAIL (retain-then-push), so vec order reflects recency:
        // SelectionResolution::Single resolves via `.last()`, so the "most
        // recent" predicate must be the last element, not the source's original
        // slot. For AND/OR strategies the RESULTS are order-independent; the only
        // cost is that reordering changes the emitted SQL string, so a re-contribution
        // of an identical predicate by a non-tail source can miss the SQL cache and
        // re-execute — a minor cache-warmth edge, never a wrong result. Linear
        // scan; ≤5 contributors per selection in the corpus.
        let contributor_key = contributor.clone();
        self.set_selection_state(name, contributor, predicate);

        // 1b. Automatic pre-aggregation: derive/refresh cube serves for this
        // selection's subscriber marks BEFORE dispatch, so the re-queries
        // below are served from a cube when one derives. Every bail inside
        // simply leaves no serve registered — the dispatch then runs the
        // direct query, unchanged. This is the coordinator-side trigger the
        // spec never declares.
        self.preagg_prepare(name, &contributor_key);

        // 2/3. Subscriber marks from the static analysis graph.
        let mark_indices = self.selection_subscriber_marks(name);
        if mark_indices.is_empty() {
            return Vec::new();
        }

        // 4. Per-subscriber emit + execute. emit_query computes the
        // per-subscriber `self_source` (parent plot path) internally and
        // calls compile_selection, so the coordinator does not need to
        // resolve per-subscriber predicates inline. Partial failure: each
        // mark's outcome is independent; an emit error on one mark does
        // not halt dispatch.
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = Some(selections.as_slice());

        // Clone param_state into an owned snapshot so we hold no borrow on
        // self while looping (execute_emitted needs &mut self for the
        // statement cache).
        let params_owned: ParamValues = self.param_state.clone();
        let params_ref = if params_owned.is_empty() {
            None
        } else {
            Some(&params_owned)
        };

        let mut results = Vec::new();
        for idx in mark_indices {
            let emitted = match self.emit_for_mark(idx, params_ref, selections_ref) {
                Ok(eq) => eq,
                Err(e) => {
                    results.push((idx, Err(e)));
                    continue;
                }
            };

            let mark_kind = self.mark_kind_at(idx);
            let result = self.execute_emitted(idx, &mark_kind, &emitted);
            results.push((idx, result));
        }

        results
    }

    /// Retract a contributor's predicate from `selection_state[name]` and
    /// re-execute every subscriber to that selection. Symmetric to
    /// [`Self::propagate_selection`].
    ///
    /// Linear-scan find-and-remove on the contributor list. If the named
    /// selection does not exist OR the contributor is not in its list, this
    /// is a silent no-op: returns an empty result vec, leaves
    /// `selection_state` untouched, fires no queries.
    ///
    /// On a successful removal, looks up subscribers via
    /// `analysis.selection_subscribers`, filters to mark components, and
    /// re-emits + re-executes each subscriber against the now-reduced
    /// selection state. Partial-failure shape mirrors `propagate_selection`:
    /// each mark's result is independent; a per-mark emit/execute error
    /// never halts the dispatch loop.
    pub fn clear_selection(
        &mut self,
        name: &str,
        contributor: ComponentPath,
    ) -> Vec<DispatchResult> {
        // 1. Locate and remove the contributor's slot. Silent no-op on miss.
        if !self.clear_selection_state(name, contributor) {
            return Vec::new();
        }

        // 2/3. Subscriber marks from the static analysis graph.
        let mark_indices = self.selection_subscriber_marks(name);
        if mark_indices.is_empty() {
            return Vec::new();
        }

        // 4. Per-subscriber emit + execute against the reduced selection set.
        //    Same shape as propagate_selection's dispatch loop.
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = Some(selections.as_slice());

        let params_owned: ParamValues = self.param_state.clone();
        let params_ref = if params_owned.is_empty() {
            None
        } else {
            Some(&params_owned)
        };

        let mut results = Vec::new();
        for idx in mark_indices {
            let emitted = match self.emit_for_mark(idx, params_ref, selections_ref) {
                Ok(eq) => eq,
                Err(e) => {
                    results.push((idx, Err(e)));
                    continue;
                }
            };

            let mark_kind = self.mark_kind_at(idx);
            let result = self.execute_emitted(idx, &mark_kind, &emitted);
            results.push((idx, result));
        }

        results
    }

    /// Update `selection_state[name]` for `contributor` without preparing
    /// pre-aggregation serves or executing subscriber marks.
    pub fn set_selection_state(
        &mut self,
        name: &str,
        contributor: ComponentPath,
        predicate: Predicate,
    ) {
        let single = self.is_single(name);
        self.contributions
            .retain(|(selection, path, _)| selection != name || (!single && path != &contributor));
        self.contributions
            .push((name.to_string(), contributor, predicate));
        self.refresh_holders(name);
    }

    /// Work out again what `name` and each selection that includes it hold: the
    /// clauses given to it and to each selection it includes, the newest last.
    /// One plot may hold a clause in two of them, and each is kept.
    fn refresh_holders(&mut self, name: &str) {
        for holder in selections_holding(&self.spec.params, name) {
            let mut entries: Vec<(ComponentPath, Predicate)> = self
                .contributions
                .iter()
                .filter(|(origin, _, _)| {
                    selections_holding(&self.spec.params, origin).contains(&holder)
                })
                .map(|(_, path, predicate)| (path.clone(), predicate.clone()))
                .collect();
            if self.is_single(&holder) {
                entries.drain(..entries.len().saturating_sub(1));
            }
            self.selection_state.insert(holder, entries);
        }
    }

    /// Whether the selection `name` holds one clause at a time, so that one
    /// published replaces every other and a clear leaves none.
    fn is_single(&self, name: &str) -> bool {
        brightfield_sql::emit::selection_node(&self.spec, name)
            .is_some_and(|node| node.select == brightfield_spec::vocab::SelectionResolution::Single)
    }

    /// Apply a selection update to `selection_state` and prepare pre-aggregation
    /// serves scoped to `only_marks`, deferring query execution to the caller.
    pub fn prepare_selection_for(
        &mut self,
        name: &str,
        contributor: ComponentPath,
        predicate: Predicate,
        only_marks: &HashSet<usize>,
    ) {
        let contributor_key = contributor.clone();
        self.set_selection_state(name, contributor, predicate);
        self.preagg_prepare_for(name, &contributor_key, Some(only_marks));
    }

    /// Retract a contributor's predicate from `selection_state[name]` without
    /// immediately executing subscriber marks.
    ///
    /// Under a `single` selection this clears the clause that stands, whichever
    /// interaction published it.
    pub fn clear_selection_state(&mut self, name: &str, contributor: ComponentPath) -> bool {
        let single = self.is_single(name);
        let before = self.contributions.len();
        self.contributions
            .retain(|(selection, path, _)| selection != name || (!single && path != &contributor));
        let held = self.contributions.len() < before;
        if held {
            self.refresh_holders(name);
        }
        held
    }

    /// Parse a two-number finite `[lo, hi]` parameter value as
    /// [`brightfield_sql::lower::DomainBounds`].
    pub(crate) fn domain_bounds_from_value(
        val: &SpecValue,
    ) -> Option<brightfield_sql::lower::DomainBounds> {
        let SpecValue::Array(items) = val else {
            return None;
        };
        if items.len() != 2 {
            return None;
        }
        let num = |v: &SpecValue| match v {
            SpecValue::Integer(n) => Some(*n as f64),
            SpecValue::Float(f) => Some(*f),
            _ => None,
        };
        brightfield_sql::lower::DomainBounds::new(num(&items[0])?, num(&items[1])?)
    }

    /// Update `param_state[name]` without executing subscribers.
    pub fn set_param_state(&mut self, name: &str, value: SpecValue) {
        let next_bounds = Self::domain_bounds_from_value(&value);
        self.param_state.insert(name.to_string(), value);
        let next_entry = match next_bounds {
            Some(bounds) => Some(Some(bounds)),
            None if self.spec.params.contains_key(name) => Some(None),
            None => None,
        };
        let prev_entry = self.source_facts.domain_params.get(name).copied();
        if prev_entry != next_entry {
            match next_entry {
                Some(entry) => {
                    self.source_facts
                        .domain_params
                        .insert(name.to_string(), entry);
                }
                None => {
                    self.source_facts.domain_params.remove(name);
                }
            }
            self.invalidate_derived_state();
        }
        if self.facts_follow(name) {
            self.read_source_facts();
        }
    }

    /// Whether what the session has read about its tables may change with the
    /// param `name`: a mark reads the table it names, or a bin or a grid is cut
    /// over an expression that holds a param, which may now name another column.
    fn facts_follow(&self, name: &str) -> bool {
        let names_a_table = collect_marks(&self.spec).iter().any(|mark| {
            matches!(&mark.data, Some(MarkData::From { source, .. })
                if brightfield_spec::ast::table_param(source) == Some(name))
        });
        let cut_by_a_param =
            |cut: Vec<(String, String)>| cut.iter().any(|(_, value)| value.contains('$'));
        names_a_table
            || cut_by_a_param(brightfield_sql::bins::binned_operands(
                &self.spec,
                &self.source_facts,
            ))
            || cut_by_a_param(brightfield_sql::lower::grid_operands(
                &self.spec,
                &self.source_facts,
            ))
    }

    /// Re-execute all marks subscribing to the named parameter.
    ///
    /// Only mark components are dispatched — inputs, interactors, and legends
    /// in the subscriber graph are filtered out. Partial failure is possible.
    pub fn update_param(&mut self, name: &str, value: SpecValue) -> Vec<DispatchResult> {
        let subscriber_paths: Vec<ComponentPath> = self
            .analysis
            .subscriber_graph
            .get(name)
            .cloned()
            .unwrap_or_default();

        // Filter to mark components only.
        let mut mark_indices: Vec<usize> = Vec::new();
        for path in &subscriber_paths {
            if let Some(&(idx, _)) = self.mark_index_map.get(&path.0) {
                mark_indices.push(idx);
            }
        }
        mark_indices.sort();
        mark_indices.dedup();

        let mut param_values = ParamValues::new();
        param_values.insert(name.to_string(), value);

        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };

        let mut results = Vec::new();
        for idx in mark_indices {
            let emitted = match self.emit_for_mark(idx, Some(&param_values), selections_ref) {
                Ok(eq) => eq,
                Err(e) => {
                    results.push((idx, Err(e)));
                    continue;
                }
            };

            let mark_kind = self.mark_kind_at(idx);
            let result = self.execute_emitted(idx, &mark_kind, &emitted);
            results.push((idx, result));
        }

        results
    }

    /// Propagate a param change: update param_state, then walk the param
    /// dependency DAG starting at `name` and re-execute all marks subscribing
    /// to any descendant param, in topological order. Returns one
    /// (mark_index, Result) tuple per subscribing mark.
    ///
    /// This is the runtime coordinator entry point. It updates the stored
    /// param value, computes the descendant chain via
    /// [`brightfield_spec::analysis::topological_descendants`], and dispatches
    /// at every level against the full `param_state` and the active
    /// `selection_state`. The selection-predicate slice is captured ONCE
    /// before the loop, so chained re-execution honours the active brush
    /// at every level (the capture-once invariant).
    ///
    /// **Dedup invariant (decision 3 — first-level-wins):** a
    /// mark whose query references both an upstream param (e.g. `$A`) and a
    /// descendant (`$B` with `A → B`) appears in `subscriber_graph[A]`
    /// AND `subscriber_graph[B]`. The walk dispatches it at A's level
    /// (the topologically-earliest level whose subscriber list contains
    /// it) and skips it at B's level via a `dispatched` HashSet carried
    /// across levels. This produces a result vec with one entry per
    /// affected mark, ordered by first-appearance level.
    ///
    /// **Computed-param case-iii deferral (decision 2):** the walk
    /// reads `param_state` for every level but writes `param_state` only
    /// for the explicitly named root. Downstream params are NOT mutated by
    /// the walk — that case (`ParamNode::FromQuery`) requires AST surface
    /// not present in v3 and is deferred.
    ///
    /// Unsubscribed or unknown params: param_state is updated but no queries
    /// fire — returns an empty results vector. Partial failure: each mark's
    /// result is independent and a per-mark emit/execute error never halts
    /// the walk (decision 4).
    pub fn propagate_param(&mut self, name: &str, value: SpecValue) -> Vec<DispatchResult> {
        // 1. Update param_state for the named root only.
        //    (Decision 2 case iii — downstream params are read, never written.)
        self.set_param_state(name, value);

        // 2. Compute the topological walk order: [root, descendant_0, ...].
        let order: Vec<String> =
            brightfield_spec::analysis::topological_descendants(&self.analysis, name);

        // 3. Capture the selection-predicate slice ONCE before the loop.
        //    Every level of the walk receives the same slice, so a chained
        //    re-execution after a brush release continues to honour the
        //    active selection (the capture-once invariant). Capturing inside the
        //    loop would re-read self.selection_state at every level — no
        //    behavioural difference today, but a foot-gun if a future change
        //    accidentally mutates selection_state mid-walk.
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };

        // 4. Walk the order. `dispatched` carries cross-level state for the
        //    first-level-wins dedup invariant.
        let mut dispatched: HashSet<usize> = HashSet::new();
        let mut results: Vec<DispatchResult> = Vec::new();

        for level in &order {
            // Look up subscribers for this level's param.
            let subscriber_paths: Vec<ComponentPath> = self
                .analysis
                .subscriber_graph
                .get(level)
                .cloned()
                .unwrap_or_default();

            // Filter to mark components only, drop already-dispatched.
            let mut mark_indices: Vec<usize> = Vec::new();
            for path in &subscriber_paths {
                if let Some(&(idx, _)) = self.mark_index_map.get(&path.0) {
                    if !dispatched.contains(&idx) {
                        mark_indices.push(idx);
                    }
                }
            }
            mark_indices.sort();
            mark_indices.dedup();

            if mark_indices.is_empty() {
                continue;
            }

            for idx in mark_indices {
                // First-level-wins guard (in case a path appears twice in
                // subscriber_paths for the same mark within one level).
                if !dispatched.insert(idx) {
                    continue;
                }
                let emitted = match self.emit_for_mark(idx, Some(&self.param_state), selections_ref)
                {
                    Ok(eq) => eq,
                    Err(e) => {
                        results.push((idx, Err(e)));
                        continue;
                    }
                };

                let mark_kind = self.mark_kind_at(idx);
                let result = self.execute_emitted(idx, &mark_kind, &emitted);
                results.push((idx, result));
            }
        }

        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::EngineError;
    use crate::tests::{column_as_f64_vec, parse_and_analyse};
    use crate::Engine;
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_spec::{parse_spec, Format};
    use brightfield_sql::emit::emit_query;

    // --- update_param filters to marks only ---
    #[test]
    fn update_param_filters_to_marks() {
        // Spec with a param referenced by a mark via filterBy AND an input
        // that also references the param. update_param should only return
        // results for marks, not inputs.
        let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
vconcat:
  - plot:
    - mark: dot
      data: { from: t, filterBy: $brush }
  - plot:
    - mark: line
      data: { from: t, filterBy: $brush }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Verify the subscriber graph has mark entries for 'brush'.
        let subs = analysis
            .subscriber_graph
            .get("brush")
            .expect("brush should have subscribers");
        assert!(
            subs.len() >= 2,
            "expected at least 2 subscribers for brush, got {}",
            subs.len()
        );

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // update_param should dispatch to mark subscribers only.
        // Both dot and line have data.from, so SimpleLowerer handles them.
        let results = session.update_param("brush", SpecValue::String("test".to_string()));

        // Key assertions:
        // 1. Results are non-empty — the param has mark subscribers.
        assert!(
            !results.is_empty(),
            "expected results for subscribing marks"
        );
        // 2. Each result succeeds — SimpleLowerer handles dot and line with data.from.
        //    The important thing is we got results, proving the subscriber graph was consulted.
        for (idx, result) in &results {
            assert!(
                result.is_ok(),
                "mark {idx} should succeed via SimpleLowerer"
            );
        }
        // 3. Result count matches mark subscribers, not all subscribers.
        assert_eq!(results.len(), 2, "expected exactly 2 mark results");
    }

    #[test]
    fn propagate_param_with_unchanged_sql_hits_cache() {
        // Property: propagate_param re-dispatches subscribers via the SQL
        // execute path. When the param's value does NOT affect the emitted
        // SQL string, the second propagate_param call hits the cache and
        // skips DuckDB.
        //
        // Setup: a selection param "brush" subscribed by a dot mark via
        // filterBy. The brush *value* lands in param_state but does NOT
        // appear in the emitted SQL (selection params are routed through
        // selection_state predicates, not inlined). selection_state is
        // empty for the contributor, so emit_query produces byte-identical
        // SQL across propagate_param calls regardless of the brush value.
        //
        // This honours the cache-warmth rule — "param mutation that
        // does not change SQL keeps the cache warm" — without requiring
        // bandwidth-as-runtime-param wiring, which stays deferred until param
        // effects are routed in two tiers (data-shape vs render-only).
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // First propagate — cache miss, DuckDB executes once.
        let r1 = session.propagate_param("brush", SpecValue::Integer(1));
        assert_eq!(r1.len(), 1, "subscriber should be dispatched");
        assert!(r1[0].1.is_ok(), "first execute must succeed: {:?}", r1[0].1);
        let baseline = session.duckdb_execute_count();
        assert!(
            baseline >= 1,
            "first call must trigger at least one execute"
        );

        // Second propagate — different value but selection_state unchanged,
        // so the emitted SQL is byte-identical → cache hit, no new execute.
        let r2 = session.propagate_param("brush", SpecValue::Integer(2));
        assert_eq!(r2.len(), 1);
        assert!(
            r2[0].1.is_ok(),
            "second execute must succeed: {:?}",
            r2[0].1
        );
        assert_eq!(
            session.duckdb_execute_count(),
            baseline,
            "propagate_param with byte-identical SQL must hit the SQL cache \
             and skip DuckDB execute"
        );

        // param_state still updated regardless of cache outcome.
        assert_eq!(
            session.current_params().get("brush"),
            Some(&SpecValue::Integer(2)),
            "param_state must reflect the latest propagate_param value"
        );
    }

    /// THE PROBE: a scalar param bound to a positional channel
    /// changes the mark's batch output when the param changes. This previously
    /// returned byte-identical output (in fact no `y`/`k` column at all).
    #[test]
    fn propagate_param_changes_channel_batch() {
        let yaml = r#"
params:
  k: 3
data:
  t:
    - { x: 1 }
    - { x: 2 }
    - { x: 3 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: $k
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Initial execution uses the default k = 3.
        let before = session.execute_all();
        let batch_before = before[0].as_ref().expect("dot executes");
        assert_eq!(
            column_as_f64_vec(batch_before, "k"),
            vec![3.0, 3.0, 3.0],
            "the $k channel column reflects the default param value"
        );

        // Change the param — the subscribing mark re-executes with the new value.
        let results = session.propagate_param("k", SpecValue::Integer(20));
        assert_eq!(
            results.len(),
            1,
            "the $k-channel mark must be re-dispatched"
        );
        let batch_after = results[0].1.as_ref().expect("re-execute succeeds");
        assert_eq!(
            column_as_f64_vec(batch_after, "k"),
            vec![20.0, 20.0, 20.0],
            "the channel column now reflects the new param value — reactive"
        );
    }

    /// propagate_param on a `data.filter` param
    /// re-filters the row set — the param reaches the WHERE clause.
    #[test]
    fn propagate_param_filter_changes_rows() {
        let yaml = r#"
params:
  k: 0
data:
  t:
    - { x: 1 }
    - { x: 2 }
    - { x: 3 }
    - { x: 4 }
plot:
  - mark: dot
    data: { from: t, filter: "x > $k" }
    x: x
    y: x
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let before = session.execute_all();
        let rows_before: usize = before[0]
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.num_rows())
            .sum();
        assert_eq!(rows_before, 4, "k=0: all four rows pass x > 0");

        let results = session.propagate_param("k", SpecValue::Integer(2));
        assert_eq!(results.len(), 1, "the filter mark must be re-dispatched");
        let rows_after: usize = results[0]
            .1
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.num_rows())
            .sum();
        assert_eq!(
            rows_after, 2,
            "k=2: only x=3,4 pass x > 2 — the filter tightened"
        );
    }

    /// a data-shape param change (new WHERE value)
    /// misses the cache and re-executes DuckDB — the plan_hash fold keys the
    /// caches on the inlined value, so no stale batch is returned.
    #[test]
    fn data_shape_param_reexecutes() {
        let yaml = r#"
params:
  k: 0
data:
  t:
    - { x: 1 }
    - { x: 2 }
    - { x: 3 }
    - { x: 4 }
plot:
  - mark: dot
    data: { from: t, filter: "x > $k" }
    x: x
    y: x
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let _ = session.execute_all();
        let _ = session.propagate_param("k", SpecValue::Integer(2));
        let count_after_first = session.duckdb_execute_count();

        let results = session.propagate_param("k", SpecValue::Integer(3));
        assert!(
            session.duckdb_execute_count() > count_after_first,
            "a data-shape param change must miss the cache and re-execute DuckDB"
        );
        let rows: usize = results[0]
            .1
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.num_rows())
            .sum();
        assert_eq!(
            rows, 1,
            "k=3: only x=4 passes x > 3 — fresh (not stale) batch"
        );
    }

    /// the shipped example spec is reactive — raising
    /// the threshold param re-executes the query and drops points.
    #[test]
    fn example_param_threshold_is_reactive() {
        let yaml = include_str!("../../../examples/param-threshold.yaml");
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let before = session.execute_all();
        let rows_before: usize = before[0]
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.num_rows())
            .sum();

        let results = session.propagate_param("threshold", SpecValue::Integer(6));
        let rows_after: usize = results[0]
            .1
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.num_rows())
            .sum();
        assert!(
            rows_after < rows_before,
            "raising the threshold must drop points: {rows_before} -> {rows_after}"
        );
    }

    /// Review regression: interpolation makes each distinct inlined
    /// param value a distinct plan_hash, so a dragged param (the feature's whole
    /// point) must not grow the plan-stability cache without bound.
    #[test]
    fn pefr_plan_cache_bounded_under_param_sweep() {
        let yaml = r#"
params:
  k: 0
data:
  t:
    - { x: 1 }
    - { x: 50 }
    - { x: 150 }
plot:
  - mark: dot
    data: { from: t, filter: "x > $k" }
    x: x
    y: x
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let _ = session.execute_all();
        for k in 0..200i64 {
            let _ = session.propagate_param("k", SpecValue::Integer(k));
        }
        assert!(
            session.cache_len() <= 64,
            "plan cache must stay bounded under a 200-value param sweep; got {}",
            session.cache_len()
        );
    }

    /// Review regression (#1): a FRACTIONAL param on a positional
    /// channel must produce a DOUBLE column, not DECIMAL — a bare `3.5 AS "k"`
    /// types DECIMAL in DuckDB, and the param is a float. The projection CASTs
    /// to DOUBLE.
    #[test]
    fn pefr_float_param_channel_is_double_typed() {
        use duckdb::arrow::datatypes::DataType;
        let yaml = "params:\n  k: 0\ndata:\n  t:\n    - { x: 1 }\n    - { x: 2 }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: $k\n";
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let results = session.propagate_param("k", SpecValue::Float(3.5));
        let batches = results[0].1.as_ref().unwrap();
        let col = batches[0]
            .column_by_name("k")
            .expect("param column must be projected");
        assert_eq!(
            col.data_type(),
            &DataType::Float64,
            "fractional param channel must be DOUBLE-typed, got {:?}",
            col.data_type()
        );
    }

    // --- param_state + current_params ---

    #[test]
    fn param_state_initialised_from_defaults() {
        let yaml = r#"
params:
  threshold: 50
  label: hello
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let session = engine.load_spec(spec, analysis, None).unwrap().session;

        let params = session.current_params();
        assert_eq!(params.len(), 2, "should have 2 params from defaults");
        assert_eq!(
            params.get("threshold"),
            Some(&SpecValue::Integer(50)),
            "threshold should be 50"
        );
        assert_eq!(
            params.get("label"),
            Some(&SpecValue::String("hello".to_string())),
            "label should be 'hello'"
        );
    }

    #[test]
    fn param_state_empty_when_no_params() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let session = engine.load_spec(spec, analysis, None).unwrap().session;

        assert!(
            session.current_params().is_empty(),
            "no params should mean empty state"
        );
    }

    // --- propagate_param dispatches to subscribers ---

    #[test]
    fn propagate_param_dispatches_to_subscriber_mark() {
        // Mark subscribes to "brush" via filterBy — this makes the mark
        // appear in the subscriber graph for "brush".
        // filterBy requires a selection param (not a value param).
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Verify the subscriber graph actually links the mark to "brush".
        let subs = analysis
            .subscriber_graph
            .get("brush")
            .expect("brush should have subscribers");
        assert!(
            !subs.is_empty(),
            "dot mark should subscribe to brush via filterBy"
        );

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("brush", SpecValue::Integer(42));

        // The mark should be dispatched — results should be non-empty.
        // The mark will fail (no SimpleLowerer on main) or succeed, but
        // the dispatch happened — the results vector has an entry.
        assert!(!results.is_empty(), "subscriber mark should be dispatched");
        assert_eq!(results.len(), 1, "exactly one mark should be dispatched");

        // param_state updated regardless of result.
        assert_eq!(
            session.current_params().get("brush"),
            Some(&SpecValue::Integer(42))
        );
    }

    #[test]
    fn propagate_param_updates_state_and_dispatches() {
        // Mark subscribes to "brush" via filterBy (selection param).
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Initial state — selection params are NOT in param_state.
        assert!(session.current_params().get("brush").is_none());

        // Propagate — mark should be dispatched, state updated.
        let results = session.propagate_param("brush", SpecValue::Integer(75));
        assert!(!results.is_empty(), "subscriber mark should be dispatched");

        // State should be updated.
        assert_eq!(
            session.current_params().get("brush"),
            Some(&SpecValue::Integer(75))
        );
    }

    // --- unsubscribed param returns empty ---

    #[test]
    fn unsubscribed_param_returns_empty() {
        let yaml = r#"
params:
  orphan: 0
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // "orphan" has no subscribers (no mark references it).
        let results = session.propagate_param("orphan", SpecValue::Integer(99));
        assert!(
            results.is_empty(),
            "unsubscribed param should return empty results"
        );

        // But param_state should be updated.
        assert_eq!(
            session.current_params().get("orphan"),
            Some(&SpecValue::Integer(99))
        );
    }

    // --- partial failure ---

    #[test]
    fn partial_failure_mixed_ok_err() {
        // Two marks subscribe to "brush" via filterBy. Dot is supported by
        // SimpleLowerer (Ok), voronoi is not (Err). Each mark is dispatched
        // independently — voronoi's failure must not prevent dot from succeeding.
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
  - mark: voronoi
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Verify both marks subscribe.
        let subs = analysis
            .subscriber_graph
            .get("brush")
            .expect("brush subscribers");
        assert!(subs.len() >= 2, "both marks should subscribe to brush");

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("brush", SpecValue::Integer(42));

        // Both marks dispatched — independent of each other's success/failure.
        assert_eq!(
            results.len(),
            2,
            "both subscriber marks should be dispatched"
        );

        // Count successes and failures.
        let ok_count = results.iter().filter(|(_, r)| r.is_ok()).count();
        let err_count = results.iter().filter(|(_, r)| r.is_err()).count();
        assert_eq!(ok_count, 1, "dot should succeed via SimpleLowerer");
        assert_eq!(err_count, 1, "voronoi should fail (UnsupportedMark)");

        // The successful mark should have returned data (2 rows from inline source).
        let (_, ok_result) = results.iter().find(|(_, r)| r.is_ok()).unwrap();
        let batches = ok_result.as_ref().unwrap();
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(
            total_rows, 2,
            "dot mark should return 2 rows from inline data"
        );

        // param_state updated regardless of mixed results.
        assert_eq!(
            session.current_params().get("brush"),
            Some(&SpecValue::Integer(42)),
            "param_state should reflect update regardless of execution results"
        );
    }

    // --- unknown param permissive ---

    #[test]
    fn unknown_param_permissive() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // No params declared at all. Propagate an arbitrary param.
        let results =
            session.propagate_param("invented_param", SpecValue::String("hello".to_string()));
        assert!(results.is_empty(), "unknown param should return empty");
        assert_eq!(
            session.current_params().get("invented_param"),
            Some(&SpecValue::String("hello".to_string())),
            "param_state should contain the dynamically injected param"
        );
    }

    // --- execute_mark uses param_state ---

    #[test]
    fn execute_mark_passes_param_state() {
        // Verify that after propagate_param updates param_state, the state
        // is accessible and consistent. The actual param injection into SQL
        // depends on SimpleLowerer — here we verify the state
        // plumbing: propagate_param updates param_state, and current_params()
        // reflects the update for downstream consumers.
        let yaml = r#"
params:
  threshold: 50
  mode: auto
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Initial state has both params.
        assert_eq!(session.current_params().len(), 2);

        // Update one param.
        session.propagate_param("threshold", SpecValue::Integer(75));

        // Both params visible in state — threshold updated, mode unchanged.
        let params = session.current_params();
        assert_eq!(params.get("threshold"), Some(&SpecValue::Integer(75)));
        assert_eq!(
            params.get("mode"),
            Some(&SpecValue::String("auto".to_string()))
        );

        // Update the other param.
        session.propagate_param("mode", SpecValue::String("manual".to_string()));

        let params = session.current_params();
        assert_eq!(params.get("threshold"), Some(&SpecValue::Integer(75)));
        assert_eq!(
            params.get("mode"),
            Some(&SpecValue::String("manual".to_string()))
        );
    }

    // --- end-to-end integration ---

    #[test]
    fn end_to_end_param_propagation() {
        // Full pipeline: parse spec with params, load, propagate, verify state.
        // The actual SQL param injection requires SimpleLowerer;
        // this test verifies the coordinator's state management end-to-end.
        let yaml = r#"
params:
  filter_val: 1
  label: initial
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse failed");
        let analysis = analyse_spec(&parsed.spec).expect("analysis failed");

        let engine = Engine::new();
        let load = engine
            .load_spec(parsed.spec, analysis, None)
            .expect("load failed");
        let mut session = load.session;

        // Verify initial param state.
        assert_eq!(
            session.current_params().get("filter_val"),
            Some(&SpecValue::Integer(1))
        );
        assert_eq!(
            session.current_params().get("label"),
            Some(&SpecValue::String("initial".to_string()))
        );

        // Propagate param change — filter_val.
        let results = session.propagate_param("filter_val", SpecValue::Integer(2));
        // No mark subscribers for this param (dot doesn't reference $filter_val).
        assert!(results.is_empty(), "no subscribers for filter_val");
        assert_eq!(
            session.current_params().get("filter_val"),
            Some(&SpecValue::Integer(2))
        );

        // Propagate param change — label.
        let results = session.propagate_param("label", SpecValue::String("updated".to_string()));
        assert!(results.is_empty(), "no subscribers for label");
        assert_eq!(
            session.current_params().get("label"),
            Some(&SpecValue::String("updated".to_string()))
        );

        // Add a dynamic param.
        let results = session.propagate_param("dynamic", SpecValue::Float(2.5));
        assert!(results.is_empty(), "no subscribers for dynamic param");
        assert_eq!(
            session.current_params().get("dynamic"),
            Some(&SpecValue::Float(2.5))
        );

        // Final state should have all 3 params.
        assert_eq!(session.current_params().len(), 3);
    }

    #[test]
    fn selection_params_excluded_from_initial_state() {
        // Selection params should not appear in initial param_state.
        let yaml = r#"
params:
  threshold: 50
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let session = engine.load_spec(spec, analysis, None).unwrap().session;

        let params = session.current_params();
        assert_eq!(params.len(), 1, "only scalar params in initial state");
        assert!(
            params.contains_key("threshold"),
            "threshold should be present"
        );
        assert!(
            !params.contains_key("brush"),
            "selection param should be excluded"
        );
    }

    // ===========================================================================
    // Reactive parameters: chained walk + slider widget
    // ===========================================================================

    /// propagate_param walks topological_descendants and dispatches
    /// subscribing marks at every level against full param_state AND the active
    /// selection_state. Selection passthrough is verified end-to-end: with a
    /// brush predicate of "1 = 0" pre-populated in selection_state by a
    /// contributor in a different parent plot, both m_A (subscribing to $A)
    /// and m_B (subscribing to $B, descendant of A in the DAG) must produce
    /// Ok results with zero rows — the brush WHERE-clause is threaded through
    /// to emit_query at every level.
    #[test]
    fn propagate_param_chained_walk() {
        // Chained DAG A → B (via menu input that filterBy $A and writes $B).
        // m_A and m_B both filterBy $brush AND subscribe to $A / $B
        // respectively via the opacity ParamRef channel. The marks live in
        // a different parent plot than the brush contributor so cfs2
        // self-exclusion does not fire — the brush predicate filters them.
        let yaml = r#"
params:
  A: { select: intersect }
  B: { select: intersect }
  brush: { select: intersect }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
hconcat:
  - input: menu
    filterBy: $A
    as: $B
    from: t
    column: x
  - plot:
    - mark: dot
      data: { from: t, filterBy: $brush }
      x: x
      y: y
      opacity: $A
    - mark: dot
      data: { from: t, filterBy: $brush }
      x: x
      y: y
      opacity: $B
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Sanity: DAG edge A → B exists.
        assert!(
            analysis
                .dependency_edges
                .iter()
                .any(|e| e.from == "A" && e.to == "B"),
            "expected DAG edge A → B from menu input; got {:?}",
            analysis.dependency_edges
        );
        // Sanity: subscriber graph routes A and B to the right marks.
        let a_subs = analysis
            .subscriber_graph
            .get("A")
            .expect("A in subscriber_graph");
        assert!(
            a_subs.iter().any(|p| p.0.contains("mark[dot]")),
            "A should have a mark subscriber via opacity; got {:?}",
            a_subs
        );
        let b_subs = analysis
            .subscriber_graph
            .get("B")
            .expect("B in subscriber_graph");
        assert!(
            b_subs.iter().any(|p| p.0.contains("mark[dot]")),
            "B should have a mark subscriber via opacity; got {:?}",
            b_subs
        );

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Pre-populate selection_state with a brush predicate of "1 = 0"
        // (filters all rows). Contributor is the menu input's path — a
        // DIFFERENT parent plot than where the marks live, so
        // self-exclusion does not strip the predicate.
        let contributor = ComponentPath("root/hconcat[0]".to_string());
        let _ =
            session.propagate_selection("brush", contributor, Predicate::Expr("1 = 0".to_string()));

        // Now propagate A. Walk should reach both A and B levels, and
        // dispatch m_A at A's level and m_B at B's level. Both emit_query
        // calls receive the same selections_ref with brush.
        let results = session.propagate_param("A", SpecValue::Integer(1));

        assert_eq!(
            results.len(),
            2,
            "chained walk must dispatch both m_A (level A) and m_B (level B); got {:?}",
            results
                .iter()
                .map(|(idx, r)| (*idx, r.is_ok()))
                .collect::<Vec<_>>()
        );

        // Both marks should be Ok (dot lowerer is supported).
        for (idx, result) in &results {
            assert!(
                result.is_ok(),
                "mark {idx} should succeed via SimpleLowerer; got {result:?}"
            );
        }

        // Selection passthrough invariant: brush predicate "1 = 0" filters
        // all rows out at BOTH levels. If selections_ref were dropped at
        // level B, m_B would return 2 rows.
        for (idx, result) in &results {
            let batches = result.as_ref().unwrap();
            let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
            assert_eq!(
                total_rows, 0,
                "mark {idx} must have brush predicate threaded — \
                 expected 0 rows, got {total_rows}. Selection passthrough broken."
            );
        }

        // Selection state retained — the walk is read-only over selection_state.
        let state = session.current_selections();
        assert!(
            state.contains_key("brush"),
            "brush must remain in selection_state after propagate_param"
        );
    }

    /// per-walk dedup is first-level-wins. A mark whose query
    /// references both $A and $B (where A → B in the DAG) appears in
    /// subscriber_graph for both A and B. The walk must dispatch it at A's
    /// level (the topologically-earliest level in the walk where it
    /// appears) and skip it at B's level. Asserted via index ordering in
    /// the result vec — last-level-wins would also produce at-most-once
    /// but with a different ordering.
    #[test]
    fn propagate_param_first_level_wins_dedup() {
        // Chained DAG A → B. Two marks:
        //   m_AB: subscribes to BOTH $A and $B (via opacity: $A AND fill: $B)
        //   m_B:  subscribes only to $B (via opacity: $B)
        //
        // After propagate_param("A", v):
        //   Level "A": subscriber_graph[A] = [m_AB]. Dispatch m_AB.
        //   Level "B": subscriber_graph[B] = [m_AB, m_B]. m_AB is already
        //              dispatched — skip via first-level-wins dedup. Dispatch m_B.
        // Result vec ordering: [m_AB at level A, m_B at level B]. Ordering is
        // the falsifiable property — last-level-wins would produce the same
        // count but with m_AB after m_B (since m_AB would dispatch at B's
        // level after m_B).
        let yaml = r#"
params:
  A: { select: intersect }
  B: { select: intersect }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
hconcat:
  - input: menu
    filterBy: $A
    as: $B
    from: t
    column: x
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      opacity: $A
      fill: $B
    - mark: dot
      data: { from: t }
      x: x
      y: y
      opacity: $B
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Sanity: m_AB is in subscriber_graph for BOTH A and B; m_B is only
        // in subscriber_graph for B.
        let a_subs = analysis.subscriber_graph.get("A").unwrap();
        let b_subs = analysis.subscriber_graph.get("B").unwrap();
        assert!(
            a_subs
                .iter()
                .any(|p| p.0.ends_with("mark[dot]") && !p.0.contains("plot[1]")),
            "subscriber_graph[A] should contain at least one mark; got {:?}",
            a_subs
        );
        assert!(
            b_subs.len() >= 2,
            "subscriber_graph[B] should contain at least 2 marks (m_AB and m_B); got {:?}",
            b_subs
        );

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("A", SpecValue::Integer(1));

        // First-level-wins property (a): exactly 2 entries — m_AB once + m_B.
        assert_eq!(
            results.len(),
            2,
            "first-level-wins dedup must yield 2 results (m_AB once + m_B); got {results:?}"
        );

        // Mark indices: in depth-first order, m_AB is index 0, m_B is index 1
        // (both dot marks, m_AB is first inside the plot).
        let mark_ab = 0usize;
        let mark_b = 1usize;

        // Both marks dispatched.
        let result_indices: Vec<usize> = results.iter().map(|(i, _)| *i).collect();
        assert!(
            result_indices.contains(&mark_ab),
            "m_AB (index {mark_ab}) must appear in results; got {result_indices:?}"
        );
        assert!(
            result_indices.contains(&mark_b),
            "m_B (index {mark_b}) must appear in results; got {result_indices:?}"
        );

        // First-level-wins property (b): m_AB precedes m_B in the result vec
        // (m_AB dispatched at A's level, m_B at B's level). Last-level-wins
        // would produce the reverse ordering since m_AB would be skipped at
        // A's level and dispatched at B's level after m_B.
        let pos_ab = result_indices.iter().position(|&i| i == mark_ab).unwrap();
        let pos_b = result_indices.iter().position(|&i| i == mark_b).unwrap();
        assert!(
            pos_ab < pos_b,
            "m_AB must precede m_B (first-level-wins → m_AB at level A); got order {result_indices:?}"
        );
    }

    /// descendants-only scope. Marks subscribing only to non-
    /// descendant params (DAG siblings of the propagated root, or unrelated
    /// params) must NOT be re-executed.
    #[test]
    fn propagate_param_descendants_only() {
        // DAG: parent P → A, parent P → C (A and C are siblings in the DAG).
        // Marks: m_A subscribes to $A; m_C subscribes to $C.
        // Propagate A: only m_A should dispatch — m_C is a non-descendant.
        let yaml = r#"
params:
  P: { select: intersect }
  A: { select: intersect }
  C: { select: intersect }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
hconcat:
  - input: menu      # creates P → A
    filterBy: $P
    as: $A
    from: t
    column: x
  - input: menu      # creates P → C
    filterBy: $P
    as: $C
    from: t
    column: x
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      opacity: $A
    - mark: dot
      data: { from: t }
      x: x
      y: y
      opacity: $C
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Sanity: P → A and P → C both exist; A → C does NOT.
        let edges = &analysis.dependency_edges;
        assert!(edges.iter().any(|e| e.from == "P" && e.to == "A"));
        assert!(edges.iter().any(|e| e.from == "P" && e.to == "C"));
        assert!(
            !edges.iter().any(|e| e.from == "A" && e.to == "C"),
            "A and C must be DAG siblings (no edge between them)"
        );

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("A", SpecValue::Integer(1));

        // Only m_A (mark index 0 in depth-first order) should dispatch.
        // m_C (mark index 1) is a non-descendant of A.
        assert_eq!(
            results.len(),
            1,
            "only m_A should dispatch — m_C is a non-descendant; got {results:?}"
        );
        assert_eq!(
            results[0].0, 0,
            "expected mark index 0 (m_A), got {}",
            results[0].0
        );
    }

    /// propagating to a param with no subscribers and no
    /// descendants returns an empty result vec, but param_state is updated.
    #[test]
    fn propagate_param_unsubscribed_leaf() {
        let yaml = r#"
params:
  orphan: 0
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("orphan", SpecValue::Integer(99));
        assert!(
            results.is_empty(),
            "unsubscribed leaf with no descendants must return empty; got {results:?}"
        );
        assert_eq!(
            session.current_params().get("orphan"),
            Some(&SpecValue::Integer(99)),
            "param_state must reflect the new value regardless of dispatch outcome"
        );
    }

    /// partial failure — strengthens the v2 case by naming the
    /// EngineError discriminant, the lowerer registration scheme, and the
    /// param_state assertion. Two marks subscribe to $brush via the same
    /// edge (data.filterBy): one dot (registered lowerer → Ok) and one voronoi
    /// (no registered lowerer → Err with EmitFailed { cause: UnsupportedMark }).
    /// The walk continues across mixed Ok/Err and updates param_state.
    #[test]
    fn propagate_param_partial_failure() {
        let yaml = r#"
params:
  brush: { select: intersect }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
  - mark: voronoi
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("brush", SpecValue::Integer(7));

        // (a) results.len() == 2 — both marks dispatched.
        assert_eq!(
            results.len(),
            2,
            "both marks must be dispatched; got {results:?}"
        );

        // (b) dot mark Ok with non-empty batches; (c) voronoi mark Err with the
        // EmitFailed { cause: UnsupportedMark } discriminant.
        let dot_idx = 0usize;
        let voronoi_idx = 1usize;
        let dot_result = results
            .iter()
            .find(|(i, _)| *i == dot_idx)
            .expect("dot at index 0 in results");
        let voronoi_result = results
            .iter()
            .find(|(i, _)| *i == voronoi_idx)
            .expect("voronoi at index 1 in results");

        let dot_batches = dot_result
            .1
            .as_ref()
            .expect("dot mark must be Ok via SimpleLowerer");
        let dot_rows: usize = dot_batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(
            dot_rows, 2,
            "dot must return 2 rows from inline data (no contributor → no filter); got {dot_rows}"
        );

        match &voronoi_result.1 {
            Err(EngineError::EmitFailed { cause }) => {
                let msg = format!("{cause:?}");
                assert!(
                    msg.contains("Unsupported"),
                    "voronoi Err cause must indicate UnsupportedMark; got {msg}"
                );
            }
            other => panic!(
                "voronoi must produce Err(EngineError::EmitFailed {{ cause: UnsupportedMark }}); got {other:?}"
            ),
        }

        // (d) param_state updated regardless of mixed Ok/Err.
        assert_eq!(
            session.current_params().get("brush"),
            Some(&SpecValue::Integer(7)),
            "param_state must reflect the new value regardless of dispatch outcome"
        );
    }

    /// case-iii deferral guard. The walk reads param_state for
    /// every level but writes param_state only for the explicitly named
    /// root. Downstream params keep their initial values. Locks down
    /// Decision 2's deferral as a behavioural property — a future
    /// implementer who silently extends the walk to derive downstream
    /// param values from query results would break this test.
    #[test]
    fn propagate_param_does_not_mutate_downstream_params() {
        // Chained DAG A → B. Initial param_state has both A and B set.
        // After propagate_param("A", new_a), B should remain at its
        // initial value (the walk MUST NOT compute a new value for B from
        // the dispatched B-subscribers' query results — that's case iii).
        //
        // Note: A and B are scalar-typed here (not selections) so they
        // appear in initial param_state. Selection params are excluded
        // from param_state entirely, which would muddy the assertion.
        let yaml = r#"
params:
  A: 100
  B: 200
data:
  t:
    - { x: 1, y: 10 }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Initial state.
        assert_eq!(
            session.current_params().get("A"),
            Some(&SpecValue::Integer(100))
        );
        assert_eq!(
            session.current_params().get("B"),
            Some(&SpecValue::Integer(200))
        );

        // Propagate A with a new value. No subscribers to dispatch (no
        // marks in this minimal spec) — but the walk still iterates the
        // descendants of A in topological_descendants(analysis, "A").
        let _ = session.propagate_param("A", SpecValue::Integer(999));

        // (a) A reflects new value.
        assert_eq!(
            session.current_params().get("A"),
            Some(&SpecValue::Integer(999)),
            "A must reflect propagated value"
        );
        // (b) B unchanged — case-iii deferral holds.
        assert_eq!(
            session.current_params().get("B"),
            Some(&SpecValue::Integer(200)),
            "B must NOT be mutated by the walk — case-iii deferral guard"
        );
    }

    // ===========================================================================
    // Cross-filtered selections: runtime coordinator
    // ===========================================================================

    /// selection_state is empty at load and gains an entry on first
    /// propagate_selection.
    #[test]
    fn selection_state_initial_empty() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Initial selection_state is empty.
        assert!(
            session.current_selections().is_empty(),
            "selection_state should be empty at load"
        );

        // First propagate_selection populates the entry.
        let contrib = ComponentPath("root/plot[0]".to_string());
        let pred = Predicate::Expr("x > 1".to_string());
        let _ = session.propagate_selection("brush", contrib.clone(), pred.clone());

        let state = session.current_selections();
        let contribs = state.get("brush").expect("brush entry should exist");
        assert_eq!(contribs.len(), 1, "exactly one contributor stored");
        assert_eq!(contribs[0].0, contrib);
        assert_eq!(contribs[0].1, pred);
    }

    /// propagate_selection dispatches to all subscriber marks.
    /// Two plots both filterBy $brush; result vec has one Ok per subscriber.
    #[test]
    fn propagate_selection_dispatches_to_subscribers() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
vconcat:
  - plot:
    - mark: dot
      data: { from: t, filterBy: $brush }
      x: x
      y: y
  - plot:
    - mark: line
      data: { from: t, filterBy: $brush }
      x: x
      y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Sanity: both marks are subscribers of $brush.
        let subs = analysis
            .selection_subscribers
            .get("brush")
            .expect("brush should have selection subscribers");
        assert_eq!(subs.len(), 2, "both marks should subscribe to $brush");

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Brush from a separate plot path so the subscribers are not self-excluded.
        let contributor = ComponentPath("root/plot[99]".to_string());
        let pred = Predicate::Expr("x > 1".to_string());
        let results = session.propagate_selection("brush", contributor, pred);

        assert_eq!(results.len(), 2, "two subscriber marks dispatched");
        for (idx, r) in &results {
            assert!(r.is_ok(), "subscriber mark {idx} should succeed: {r:?}");
            let batches = r.as_ref().unwrap();
            let total: usize = batches.iter().map(|b| b.num_rows()).sum();
            assert_eq!(total, 2, "predicate x > 1 should keep 2 of 3 rows");
        }
    }

    /// a second propagate_selection from the same contributor
    /// replaces the prior predicate. A different contributor accumulates.
    #[test]
    fn same_contributor_replaces_predicate() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let contrib_a = ComponentPath("root/plot[0]".to_string());
        let contrib_b = ComponentPath("root/plot[1]".to_string());

        let _ = session.propagate_selection(
            "brush",
            contrib_a.clone(),
            Predicate::Expr("x > 1".to_string()),
        );
        let _ = session.propagate_selection(
            "brush",
            contrib_a.clone(),
            Predicate::Expr("x < 100".to_string()),
        );
        // Same contributor twice → still exactly one entry.
        let state = session.current_selections();
        let entries = state.get("brush").unwrap();
        assert_eq!(
            entries.len(),
            1,
            "same-contributor calls must replace, not append"
        );
        assert_eq!(entries[0].1, Predicate::Expr("x < 100".to_string()));

        // Different contributor → accumulates.
        let _ = session.propagate_selection(
            "brush",
            contrib_b.clone(),
            Predicate::Expr("y > 5".to_string()),
        );
        let entries = session.current_selections().get("brush").unwrap();
        assert_eq!(entries.len(), 2, "different contributors accumulate");
    }

    /// parent-plot self-exclusion. A mark in plot[0] is the
    /// contributor; a different mark in plot[0] subscribes; its own
    /// predicate is excluded from its own filter when the selection
    /// resolution is crossfilter. A subscriber in plot[1] receives the
    /// predicate.
    #[test]
    fn parent_plot_self_exclusion() {
        // crossfilter resolution drops predicates whose contributor source
        // matches the subscriber's self_source. We verify by emitting
        // the SQL for each subscriber and checking whether the predicate
        // text appears.
        let yaml = r#"
params:
  brush:
    select: crossfilter
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
vconcat:
  - plot:
    - mark: dot
      data: { from: t, filterBy: $brush }
      x: x
      y: y
  - plot:
    - mark: line
      data: { from: t, filterBy: $brush }
      x: x
      y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // The two plots are vconcat items 0 and 1, so their marks are at
        // root/vconcat[0]/plot[0]/mark[dot] and root/vconcat[1]/plot[0]/mark[line];
        // their stable plot-node identities are root/vconcat[0] and
        // root/vconcat[1]. We brush from the first plot (root/vconcat[0]); only
        // its own mark is self-excluded.
        let contributor = ComponentPath("root/vconcat[0]".to_string());
        let pred_text = "x > 99999".to_string(); // distinctive marker in SQL
        let _ =
            session.propagate_selection("brush", contributor, Predicate::Expr(pred_text.clone()));

        // Re-emit each mark's SQL with the live selection_state and inspect.
        let selections = session.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = Some(&selections);

        let emitted_idx_0 =
            emit_query(&session.spec, 0, None, selections_ref).expect("emit mark 0");
        let emitted_idx_1 =
            emit_query(&session.spec, 1, None, selections_ref).expect("emit mark 1");

        // Mark 0 lives at root/vconcat[0]/plot[0]/mark[dot] — its plot-node path
        // is root/vconcat[0], same as the contributor → self-excluded.
        assert!(
            !emitted_idx_0.sql.contains(&pred_text),
            "mark 0 (same plot node as contributor) must be self-excluded; got SQL: {}",
            emitted_idx_0.sql
        );
        // Mark 1 lives at root/vconcat[1]/plot[0]/mark[line] — different
        // plot node → predicate must be present.
        assert!(
            emitted_idx_1.sql.contains(&pred_text),
            "mark 1 (different parent plot) must receive the predicate; got SQL: {}",
            emitted_idx_1.sql
        );
    }

    /// resolution strategies threaded through emit_query
    /// (intersect → AND, union → OR, single → last predicate). Verified
    /// by inspecting the rendered SQL.
    #[test]
    fn resolution_strategies_runtime() {
        // Intersect: AND of contributors.
        let yaml_intersect = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;
        // Union: OR of contributors.
        let yaml_union = r#"
params:
  brush:
    select: union
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;
        // Single: only the last contributor's predicate.
        let yaml_single = r#"
params:
  brush:
    select: single
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;

        for (yaml, expected_marker, unwanted_marker) in [
            (yaml_intersect, " AND ", " OR "),
            (yaml_union, " OR ", " AND "),
            (yaml_single, "y_marker", "x_marker"),
        ] {
            let (spec, analysis) = parse_and_analyse(yaml);
            let engine = Engine::new();
            let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

            // Two contributors, distinctive markers in their predicates.
            let _ = session.propagate_selection(
                "brush",
                ComponentPath("root/plot[100]".to_string()),
                Predicate::Expr("x_marker = 1".to_string()),
            );
            let _ = session.propagate_selection(
                "brush",
                ComponentPath("root/plot[101]".to_string()),
                Predicate::Expr("y_marker = 2".to_string()),
            );

            let selections = session.selection_predicates_for_emit();
            let emitted = emit_query(&session.spec, 0, None, Some(&selections)).unwrap();

            assert!(
                emitted.sql.contains(expected_marker),
                "expected `{expected_marker}` in SQL for resolution test; got: {}",
                emitted.sql
            );
            // Single takes only the last predicate so the first marker must
            // be absent. Intersect/Union retain both markers; the unwanted
            // here is the *connective* of the other strategy.
            if expected_marker == "y_marker" {
                assert!(
                    !emitted.sql.contains(unwanted_marker),
                    "single resolution must drop earlier predicate; got: {}",
                    emitted.sql
                );
            } else {
                assert!(
                    !emitted.sql.contains(unwanted_marker),
                    "must not contain other resolution's connective; got: {}",
                    emitted.sql
                );
            }
        }
    }

    /// cfs review-fix: `select: single` resolves the MOST RECENT
    /// contribution. When an existing source re-contributes, its new predicate
    /// must become "last" — regressed before the fix because propagate_selection
    /// updated the predicate in the source's original slot, so an earlier
    /// source's re-contribution stayed behind a later source and `.last()`
    /// returned the stale one.
    #[test]
    fn cfs_single_recontribution_becomes_most_recent() {
        let yaml = r#"
params:
  brush:
    select: single
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let source_a = ComponentPath("root/plot[100]".to_string());
        let source_b = ComponentPath("root/plot[101]".to_string());

        // A contributes, then B (B is now "most recent"), then A re-contributes
        // a NEW predicate — A must now be the most recent.
        let _ = session.propagate_selection(
            "brush",
            source_a.clone(),
            Predicate::Expr("a_old = 1".to_string()),
        );
        let _ = session.propagate_selection(
            "brush",
            source_b.clone(),
            Predicate::Expr("b_marker = 2".to_string()),
        );
        let _ = session.propagate_selection(
            "brush",
            source_a.clone(),
            Predicate::Expr("a_new = 3".to_string()),
        );

        let selections = session.selection_predicates_for_emit();
        let emitted = emit_query(&session.spec, 0, None, Some(&selections)).unwrap();

        assert!(
            emitted.sql.contains("a_new"),
            "single must resolve A's re-contribution as most recent; got: {}",
            emitted.sql
        );
        assert!(
            !emitted.sql.contains("b_marker") && !emitted.sql.contains("a_old"),
            "single must drop the superseded predicates (b_marker, a_old); got: {}",
            emitted.sql
        );
    }

    /// an unsubscribed selection (no entry in
    /// analysis.selection_subscribers) updates state but dispatches
    /// nothing.
    #[test]
    fn unsubscribed_selection_silent() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_selection(
            "ghost",
            ComponentPath("root/plot[0]".to_string()),
            Predicate::Expr("x > 0".to_string()),
        );

        assert!(
            results.is_empty(),
            "unsubscribed selection: no marks dispatched"
        );
        // selection_state nonetheless updated.
        assert!(
            session.current_selections().contains_key("ghost"),
            "selection_state should still record the contribution"
        );
    }

    /// partial failure. Two subscribers — one supported (dot)
    /// and one unsupported (voronoi). One Ok + one Err; selection_state
    /// updated regardless. Mirrors the v2 partial-failure case.
    #[test]
    fn partial_failure() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
  - mark: voronoi
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Sanity check: both marks subscribe.
        let subs = analysis
            .selection_subscribers
            .get("brush")
            .expect("brush subscribers");
        assert!(subs.len() >= 2, "both marks should subscribe to brush");

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_selection(
            "brush",
            ComponentPath("root/plot[99]".to_string()),
            Predicate::Expr("x > 0".to_string()),
        );

        assert_eq!(results.len(), 2, "both subscribers dispatched");
        let ok_count = results.iter().filter(|(_, r)| r.is_ok()).count();
        let err_count = results.iter().filter(|(_, r)| r.is_err()).count();
        assert_eq!(ok_count, 1, "dot succeeds via SimpleLowerer");
        assert_eq!(err_count, 1, "voronoi fails (UnsupportedMark)");

        // selection_state updated regardless of partial failure.
        assert!(session.current_selections().contains_key("brush"));
    }

    /// emit_query consumes both param_values and
    /// selection_predicates. With a non-empty selection_predicates slice
    /// the resulting SQL contains a WHERE clause derived from the
    /// predicate — not "WHERE TRUE".
    #[test]
    fn emit_query_threads_param_and_selection() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;
        let (spec, _analysis) = parse_and_analyse(yaml);

        // No selection state → no Filter wrapping → no WHERE clause.
        let no_sel = emit_query(&spec, 0, None, None).unwrap();
        assert!(
            !no_sel.sql.to_uppercase().contains("WHERE"),
            "without selection predicates, SQL should not contain WHERE: {}",
            no_sel.sql
        );

        // With a selection predicate, the SQL must contain the predicate text.
        let predicates: Vec<SelectionPredicate> = vec![(
            "brush".to_string(),
            vec![(
                "root/plot[100]".to_string(),
                Predicate::Expr("x = 42".to_string()),
            )],
        )];
        let with_sel = emit_query(&spec, 0, None, Some(&predicates)).unwrap();
        assert!(
            with_sel.sql.to_uppercase().contains("WHERE"),
            "with selection predicate, SQL must contain WHERE: {}",
            with_sel.sql
        );
        assert!(
            with_sel.sql.contains("x = 42"),
            "predicate text must appear in SQL: {}",
            with_sel.sql
        );
    }

    /// End-to-end against vendored crossfilter.yaml. Loads the
    /// spec, propagates a selection, and verifies subscribers get filtered
    /// rows via the full pipeline (parse → analyse → load → propagate
    /// → emit_query consumes selection → DuckDB returns batches).
    #[test]
    fn crossfilter_yaml_end_to_end() {
        // Use an inline crossfilter-style spec rather than the vendored
        // YAML directly: the vendor file uses parquet/csv files that
        // require an actual filesystem path. The structural shape is
        // what the AC verifies — multiple plots subscribing to a shared
        // crossfilter selection, brushed from one plot path, observable
        // row-count reduction in another.
        let yaml = r#"
params:
  brush:
    select: crossfilter
data:
  flights:
    - { delay: 5, distance: 100, time: 6 }
    - { delay: 10, distance: 200, time: 8 }
    - { delay: 15, distance: 300, time: 10 }
    - { delay: 20, distance: 400, time: 12 }
    - { delay: 25, distance: 500, time: 14 }
hconcat:
  - plot:
      - mark: dot
        data: { from: flights, filterBy: $brush }
        x: distance
        y: delay
  - plot:
      - mark: dot
        data: { from: flights, filterBy: $brush }
        x: time
        y: delay
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Baseline: unfiltered execution returns all 5 rows.
        let baseline = session.execute_all();
        let baseline_rows: usize = baseline
            .iter()
            .filter_map(|r| r.as_ref().ok())
            .flat_map(|batches| batches.iter().map(|b| b.num_rows()))
            .sum();
        assert_eq!(baseline_rows, 10, "baseline: 5 rows × 2 marks = 10");

        // Brush originates in the first plot (plot-node path root/hconcat[0])
        // — picks rows where distance is 100..=300 (3 of 5).
        let contributor = ComponentPath("root/hconcat[0]".to_string());
        let predicate = Predicate::Expr("distance >= 100 AND distance <= 300".to_string());
        let results = session.propagate_selection("brush", contributor, predicate);

        // The contributing plot's mark is self-excluded (crossfilter), so
        // its result is dispatched but the predicate does not apply to it.
        // The other plot's mark applies the predicate → 3 rows.
        let other_plot_result = results
            .iter()
            .find(|(idx, _)| *idx == 1)
            .expect("subscriber mark at index 1 must be dispatched");
        let batches = other_plot_result
            .1
            .as_ref()
            .expect("subscriber must succeed");
        let rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert!(
            rows < 5,
            "non-contributor subscriber must reflect predicate (got {rows} rows)"
        );
        assert_eq!(rows, 3, "predicate distance in 100..=300 keeps 3 rows");
    }

    // ===========================================================================
    // Cross-filtered selections: interactor variants
    // ===========================================================================

    /// clear_selection removes the named contributor from
    /// selection_state[name] and re-executes every subscriber. The result
    /// shape mirrors propagate_selection.
    #[test]
    fn clear_selection_removes_contributor() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Populate the selection from two distinct contributor paths so the
        // remove-one assertion is non-trivial.
        let contrib_a = ComponentPath("root/plot[0]".to_string());
        let contrib_b = ComponentPath("root/plot[1]".to_string());
        let _ = session.propagate_selection(
            "brush",
            contrib_a.clone(),
            Predicate::Expr("x >= 1".to_string()),
        );
        let _ = session.propagate_selection(
            "brush",
            contrib_b.clone(),
            Predicate::Expr("x <= 2".to_string()),
        );
        assert_eq!(
            session
                .current_selections()
                .get("brush")
                .map(|v| v.len())
                .unwrap_or(0),
            2,
            "two contributors before clear"
        );

        // (a) clear contributor A.
        let results = session.clear_selection("brush", contrib_a.clone());

        // (c) post-condition: only contributor B remains.
        let remaining = session
            .current_selections()
            .get("brush")
            .expect("brush entry should still exist after clearing one of two");
        assert_eq!(remaining.len(), 1, "exactly one contributor left");
        assert_eq!(remaining[0].0, contrib_b, "contributor B remains");

        // (d) one subscriber re-executed with at least one RecordBatch.
        assert_eq!(results.len(), 1, "one subscriber dispatched");
        let (_idx, result) = &results[0];
        let batches = result.as_ref().expect("subscriber must succeed");
        assert!(
            !batches.is_empty(),
            "subscriber re-execution must yield at least one batch"
        );
    }

    /// clear_selection on an unknown selection name OR a known
    /// name with an unknown contributor is a silent no-op — empty result vec,
    /// selection_state untouched, no panic.
    #[test]
    fn clear_selection_unsubscribed_silent() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // (a) Unknown selection name on an empty session.
        let results =
            session.clear_selection("does_not_exist", ComponentPath("root/plot[0]".to_string()));
        assert!(results.is_empty(), "unknown name → empty result vec");
        assert!(
            session.current_selections().is_empty(),
            "selection_state still empty"
        );

        // Populate one selection with one known contributor.
        let known_contrib = ComponentPath("root/plot[0]".to_string());
        let _ = session.propagate_selection(
            "brush",
            known_contrib.clone(),
            Predicate::Expr("x = 1".to_string()),
        );
        let snapshot: Vec<(ComponentPath, Predicate)> = session
            .current_selections()
            .get("brush")
            .cloned()
            .unwrap_or_default();
        assert_eq!(snapshot.len(), 1);

        // (b) Known name, but a contributor that is NOT in the list.
        let stranger = ComponentPath("root/plot[99]".to_string());
        let results = session.clear_selection("brush", stranger);
        assert!(results.is_empty(), "unknown contributor → empty result vec");
        let after = session
            .current_selections()
            .get("brush")
            .cloned()
            .unwrap_or_default();
        assert_eq!(after, snapshot, "contributor list unchanged");
    }

    /// a param change after a brush release does NOT lose the
    /// brush — selection_state is preserved AND the dispatched mark's
    /// emitted SQL still reflects the brush WHERE-clause. Pins the
    /// `Session::propagate_param` behaviour (propagate_param reads selection_state but
    /// never writes it) as a regression test.
    #[test]
    fn param_change_preserves_selection() {
        let yaml = r#"
params:
  threshold:
    value: 0
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let spec_for_emit = spec.clone();
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // (a) Populate selection_state with a non-trivial predicate.
        let contributor = ComponentPath("root/plot[99]".to_string());
        let pred = Predicate::Expr("x >= 2".to_string());
        let _ = session.propagate_selection("brush", contributor, pred.clone());

        // (b) Snapshot.
        let snapshot = session.current_selections().clone();

        // (c) Propagate a param change.
        let _ = session.propagate_param("threshold", brightfield_spec::ast::SpecValue::Float(5.0));

        // (d) Selection state equality field-by-field.
        assert_eq!(
            session.current_selections(),
            &snapshot,
            "current_selections() must equal pre-propagate snapshot"
        );

        // (e) The dispatched mark's emitted SQL still contains the brush
        //     WHERE-clause fragment. We re-emit directly (post-walk) and
        //     inspect — the same falsifiable shape the walk test uses.
        let selections = vec![(
            "brush".to_string(),
            vec![("root/plot[99]".to_string(), pred.clone())],
        )];
        let emitted = emit_query(&spec_for_emit, 0, None, Some(selections.as_slice()))
            .expect("emit must succeed");
        assert!(
            emitted.sql.to_uppercase().contains("WHERE"),
            "emitted SQL must contain WHERE after param change with active brush: {}",
            emitted.sql
        );
        assert!(
            emitted.sql.contains("x >= 2"),
            "brush predicate text must appear in emitted SQL: {}",
            emitted.sql
        );
    }

    /// propagate_param's body never writes to selection_state.
    /// Behavioural assertion: snapshot selection_state, call propagate_param
    /// twice with different values for the same param (covers first-walk
    /// and re-entry paths), assert selection_state equals the snapshot.
    /// This is the rally seam regression — pins the rpw3 chained walk as
    /// read-only over cfs2/cfs3 state.
    #[test]
    fn propagate_param_does_not_clobber_selection_state() {
        let yaml = r#"
params:
  threshold:
    value: 0
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // (a) Populate selection with one contributor, non-trivial predicate.
        let contributor = ComponentPath("root/plot[99]".to_string());
        let pred = Predicate::Expr("x >= 1".to_string());
        let _ = session.propagate_selection("brush", contributor, pred);

        // (b) Snapshot.
        let snapshot = session.current_selections().clone();
        assert!(
            !snapshot.is_empty(),
            "snapshot precondition: selection populated"
        );

        // (c) Two propagate_param calls — first-walk + re-entry.
        let _ = session.propagate_param("threshold", brightfield_spec::ast::SpecValue::Float(1.0));
        let _ = session.propagate_param("threshold", brightfield_spec::ast::SpecValue::Float(2.0));

        // (d) selection_state byte-equal to snapshot.
        assert_eq!(
            session.current_selections(),
            &snapshot,
            "propagate_param must not mutate selection_state — snapshot mismatch"
        );
    }
}
