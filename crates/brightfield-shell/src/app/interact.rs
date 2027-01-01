//! Live dashboard interaction dispatch, probing, crossfilter clauses, and interval drags.

use brightfield_engine::coordinator::{Coordinator, Interaction};
use brightfield_engine::nearest::{BinProbe, BinRead, NearestProbe, NearestRead};
use brightfield_spec::analysis::{undeclared_filter_selections, ComponentPath};
use brightfield_sql::emit::selection_node;
use brightfield_workbench::Activity;

use super::controls::readable_clause;
use super::{ChartDoc, ChartFault, ENGINE_REFUSED};
use crate::pipeline::{IntervalControl, LiveDashboard, MarkFault};

/// The component path the data grid contributes its condition under.
///
/// It names no plot, so a chart never takes the grid's clause for its own
/// brush: the clause filters every chart, and only the grid retracts it.
pub const GRID_CONTRIBUTOR: &str = "grid";

/// The names of `spec`'s conjunctive selections: those it declares `select:
/// crossfilter` or `select: intersect`, then the undeclared ones a chart
/// filters by, which are `intersect` ([`selection_node`]). Both combine
/// contributors with `AND`, so publishing [`GRID_CONTRIBUTOR`] into them
/// narrows charts reading them and conjoins cleanly with any subsequent brush.
pub(super) fn conjunctive_selection_names(spec: &brightfield_spec::ast::Spec) -> Vec<String> {
    use brightfield_spec::vocab::SelectionResolution;
    spec.params
        .keys()
        .cloned()
        .chain(undeclared_filter_selections(spec))
        .filter(|name| {
            selection_node(spec, name).is_some_and(|node| {
                matches!(
                    node.select,
                    SelectionResolution::Crossfilter | SelectionResolution::Intersect
                )
            })
        })
        .collect()
}

/// **What a banner says over marks the engine did not run**: one fault, and
/// how many more marks did not run. The one said is the first in
/// Brightfield's own words where there is one, since that sentence says what
/// to do and an engine's text behind it would hide it under the count; else
/// the first, as the first line of the engine's words.
fn mark_faults_said(faults: &[MarkFault]) -> String {
    let Some(first) = faults.iter().find(|f| f.own).or_else(|| faults.first()) else {
        return String::new();
    };
    let mut said = if first.own {
        format!("Mark {} did not run: {}", first.mark, first.message)
    } else {
        format!(
            "Mark {} did not run: {}",
            first.mark,
            super::banner_error(&first.message)
        )
    };
    match faults.len().saturating_sub(1) {
        0 => {}
        1 => said.push_str(" (1 more mark did not run)"),
        more => said.push_str(&format!(" ({more} more marks did not run)")),
    }
    said
}

impl ChartDoc {
    /// The live coordinator behind this document, when one is attached — the
    /// data-grid pane's read path: the windowed step-rows seam, plus the
    /// interaction generation those reads are cache-keyed to. `None` for a
    /// one-shot composition, whose stillness has nothing to read back.
    ///
    /// Public because "did the picture actually change" has exactly one
    /// honest answer — the rows the session now returns — and a gate that
    /// asserted it from a field the code under test writes would be asserting
    /// against itself. [`LiveDashboard::coordinator`] is public for the same
    /// reason one level down.
    pub fn live_coordinator(&mut self) -> Option<&mut Coordinator> {
        self.live.as_mut().map(LiveDashboard::coordinator)
    }

    /// The live dashboard behind this document, read-only — the extent stores
    /// and the spec it was composed from.
    ///
    /// Public for the reason [`Self::live_coordinator`] is: "do the axes and
    /// the rows describe the same range" has exactly one honest answer, and a
    /// gate that asserted it from a field the code under test writes would be
    /// asserting against itself.
    #[must_use]
    pub fn live_dashboard(&self) -> Option<&LiveDashboard> {
        self.live.as_ref()
    }

    /// **The nearest drawn row to a point on one of this document's marks** —
    /// one engine query returning at most one row.
    ///
    /// `None` for a document with no session behind it (a capture, the pixel
    /// tier, a shipped start), which is the same answer a still frame gives
    /// the other gesture entry points here.
    ///
    /// **A failed read is not a chart fault.** The engine calls on this
    /// document raise the banner when they fail, because each of them is a
    /// picture the reader asked for and did not get. A hover that cannot be
    /// answered has no picture behind it: the reader moved a pointer, and the
    /// honest response is to say so by drawing no readout rather than by
    /// putting a banner over the chart. The reason still goes to stderr, on the
    /// same terms as an unsampled-facts query that fails.
    ///
    /// This does not touch [`Self::apply_interaction`]: no [`Interaction`] is
    /// produced, no predicate is pushed, and [`Coordinator::generation`] does
    /// not move — `a_hover_is_not_an_interaction`, and see
    /// [`LiveDashboard::nearest_row`].
    pub fn nearest_row(&mut self, mark: usize, probe: &NearestProbe) -> Option<NearestRead> {
        match self.try_nearest_row(mark, probe)? {
            Ok(read) => Some(read),
            Err(e) => {
                eprintln!("warning: hover read on mark {mark}: {e}");
                None
            }
        }
    }

    /// As [`Self::nearest_row`], returning `Err` on a query failure so callers
    /// can retry with a narrower projection (for example when a hand-written
    /// `channels:` entry names a missing column).
    pub fn try_nearest_row(
        &mut self,
        mark: usize,
        probe: &NearestProbe,
    ) -> Option<Result<NearestRead, String>> {
        Some(
            self.live
                .as_mut()?
                .nearest_row(mark, probe)
                .map_err(|e| e.to_string()),
        )
    }

    /// **The histogram bin under the pointer**, through [`LiveDashboard::bin_at`].
    ///
    /// `None` on a document with no live session, when no bar covers the
    /// pointer, or when the engine refused the read (which is logged to stderr
    /// on the same terms as [`Self::nearest_row`]).
    pub fn bin_at(&mut self, mark: usize, probe: &BinProbe) -> Option<BinRead> {
        match self.live.as_mut()?.bin_at(mark, probe) {
            Ok(read) => read,
            Err(e) => {
                eprintln!("warning: hover bin read on mark {mark}: {e}");
                None
            }
        }
    }

    /// Whether any selection currently holds a committed gesture.
    #[must_use]
    pub fn selection_active(&self) -> bool {
        self.active_selections
            .iter()
            .any(|(_, c)| c.0 != GRID_CONTRIBUTOR)
    }

    /// The clause `contributor` is currently holding in the selection `name`,
    /// if any — [`LiveDashboard::held_clause`], through the live session this
    /// document was opened with. `None` on a document with no live
    /// session — a still frame, where a capture publishes no gesture, so there
    /// is no clause for one to be repeating.
    #[must_use]
    pub fn held_clause(
        &self,
        name: &str,
        contributor: &ComponentPath,
    ) -> Option<brightfield_engine::SqlPredicate> {
        self.live.as_ref()?.held_clause(name, contributor).cloned()
    }

    /// Keep the rectangle a region was drawn as with the session that holds its
    /// clause.
    pub(crate) fn keep_region(&mut self, region: crate::chart_item::RegionDrawn) {
        if let Some(live) = self.live.as_mut() {
            live.keep_region(region);
        }
    }

    /// The rectangles of the regions drawn on this document's session.
    pub(crate) fn regions_drawn(&self) -> &[crate::chart_item::RegionDrawn] {
        self.live.as_ref().map_or(&[], |live| live.regions_drawn())
    }

    /// The clause a click on `contributor`'s marks adds to or takes from, see
    /// [`LiveDashboard::standing_clause`].
    #[must_use]
    pub fn standing_clause(
        &self,
        name: &str,
        contributor: &ComponentPath,
    ) -> Option<brightfield_engine::SqlPredicate> {
        self.live
            .as_ref()?
            .standing_clause(name, contributor)
            .cloned()
    }

    /// What the plain value `name` is set to now, or `None` with no live
    /// session.
    #[must_use]
    pub fn param_value(&self, name: &str) -> Option<&brightfield_spec::ast::SpecValue> {
        self.live.as_ref()?.param_value(name)
    }

    /// The selection a click at raster-local `p` on plot `plot` makes on a
    /// region drawn there, or `None` off the regions — see
    /// [`crate::regions::region_clause_at`]. `None` on a document with no live
    /// session, which draws no regions.
    #[must_use]
    pub fn region_clause_at(
        &self,
        plot: usize,
        p: kurbo::Point,
    ) -> Option<brightfield_engine::SqlPredicate> {
        let handle = self.composed.plots.get(plot)?;
        let local = (p.x - handle.rect.x, p.y - handle.rect.y);
        self.live.as_ref()?.region_clause_at(handle, local)
    }

    /// The selection a click at page-local `p` on plot `plot` makes on the
    /// shape drawn there, or `None` where no shape is drawn — see
    /// [`LiveDashboard::shape_clause`]. `None` on a document with no live
    /// session.
    pub fn shape_clause_at(
        &mut self,
        plot: usize,
        p: kurbo::Point,
    ) -> Option<brightfield_engine::SqlPredicate> {
        let handle = self.composed.plots.get(plot)?;
        let shapes = handle.shapes.as_ref()?;
        let row = shapes.row_at(&handle.rect, p)?;
        self.live.as_mut()?.shape_clause(shapes, row)
    }

    /// **The SQL the gestures on this chart are currently holding**, as one
    /// line — `$brush = ("temp" >= 8.6 AND "temp" <= 15.2)`, several selections
    /// joined by ` · `. `None` when nothing is held, which is what makes a
    /// cleared selection clear the readout rather than leave `WHERE TRUE`
    /// standing.
    ///
    /// The clause text is [`LiveDashboard::selection_clauses`]'s, verbatim: the
    /// same `Display` of the same [`SqlPredicate`](brightfield_engine::SqlPredicate)
    /// value that goes into the
    /// emitted query. **Not rounded and not prettified here**: a readout that
    /// tidied the digits would be showing a string nothing executed. Shown *is*
    /// executed, or the readout is a second opinion about the filter rather
    /// than a view of it. A brush's bounds read short because the brush cuts
    /// them to a pixel's digits before the clause is stored (`axis_interval`
    /// in `chart_item`), so the clause that runs is the short one too.
    ///
    /// The one exception is a region's cells (`readable_clause`): the SQL
    /// lists the cells one by one, hundreds for a large region, so the readout names its
    /// two columns, how many cells it holds and the grid they are on.
    ///
    /// # Why `$name = clause` and not "Filter:"
    ///
    /// Four things make "the filter" ambiguous, and this phrasing is chosen to
    /// be true under all of them — it reports the VALUE a selection holds, and
    /// claims nothing about which rows any particular query dropped.
    ///
    /// 1. **Crossfilter self-exclusion.** Under `select: crossfilter` a plot's
    ///    own query omits its own clause, so "this is your filter" is false for
    ///    exactly the plot the reader is looking at. What every consumer *does*
    ///    agree on is what `$name` holds.
    /// 2. **The executed WHERE is wider than this.** A static `data.filter`, a
    ///    navigation extent pushed into a plot's query and a pushed-down sample
    ///    are all in the SQL and in no selection store. This line is a floor on
    ///    what ran; saying `$name =` rather than `WHERE` is what keeps it from
    ///    reading as the whole clause.
    /// 3. **Highlight does not filter.** Under `highlight, by: $sel` the same
    ///    clause is projected as a per-row boolean and DIMS rows instead of
    ///    removing them, so the word "filter" would be wrong there. "`$sel`
    ///    holds this" is right in both modes, because it is a statement about
    ///    the selection rather than about the rows.
    /// 4. **Nothing held.** No entry at all — not "no filter", which would be a
    ///    claim about the query, and not `TRUE`, which is a clause nobody drew.
    ///
    /// [`LiveDashboard::selection_clauses`]: crate::pipeline::LiveDashboard::selection_clauses
    #[must_use]
    pub fn selection_sql(&self) -> Option<String> {
        let held = self.live.as_ref()?.selection_clauses();
        if held.is_empty() {
            return None;
        }
        Some(
            held.iter()
                .map(|(name, clause)| format!("${name} = {}", readable_clause(clause)))
                .collect::<Vec<_>>()
                .join(" · "),
        )
    }

    /// **The executable SQL condition held by conjunctive chart gestures
    /// alone** (brushes, point clicks, regions on `select: crossfilter` or
    /// `select: intersect` selections), excluding the grid's own `where`
    /// clause.
    ///
    /// Restricting to conjunctive selections matches `publish_grid_condition`,
    /// so charts reading the kept selection remain narrowed under
    /// [`GRID_CONTRIBUTOR`] after the ephemeral brush is retired.
    ///
    /// Unlike [`Self::selection_sql`], this emits raw DuckDB SQL via
    /// [`SqlPredicate`](brightfield_engine::SqlPredicate)'s `Display` rather
    /// than human-prose cell summaries, so it can be placed directly into the
    /// grid's footer `where` and recorded through arc as a `filter-rows` step.
    /// Multiple active selections are conjoined with `AND`.
    #[must_use]
    pub fn brush_filter_sql(&self) -> Option<String> {
        fn unwrap_single(
            mut pred: &brightfield_engine::SqlPredicate,
        ) -> &brightfield_engine::SqlPredicate {
            while let brightfield_engine::SqlPredicate::And(parts) = pred {
                if let [only] = parts.as_slice() {
                    pred = only;
                } else {
                    break;
                }
            }
            pred
        }
        let live = self.live.as_ref()?;
        let allowed = conjunctive_selection_names(live.spec());
        // The column explorer publishes one condition into every conjunctive
        // selection, so it is read once from its own state rather than once
        // per selection holding it.
        let mut held: Vec<brightfield_engine::SqlPredicate> = live
            .chart_gesture_clauses()
            .into_iter()
            .filter(|(name, _)| allowed.iter().any(|a| a == name))
            .map(|(_, clause)| unwrap_single(&clause).clone())
            .collect();
        if !allowed.is_empty() {
            if let Some(own) = self.explorer_filter.combined_sql(None, None) {
                held.push(brightfield_engine::SqlPredicate::Expr(own));
            }
        }
        match held.as_slice() {
            [] => None,
            [clause] => Some(live.clause_sql(clause)),
            _ => Some(live.clause_sql(&brightfield_engine::SqlPredicate::And(held))),
        }
    }

    /// Retract committed chart gestures on conjunctive (`crossfilter` or
    /// `intersect`) selections alone, leaving [`GRID_CONTRIBUTOR`] and any
    /// non-conjunctive selections (such as `highlight` / `single`) intact.
    pub(crate) fn clear_conjunctive_gestures(&mut self) {
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let allowed = conjunctive_selection_names(live.spec());
        let (to_clear, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.active_selections)
            .into_iter()
            .partition(|(name, c)| c.0 != GRID_CONTRIBUTOR && allowed.iter().any(|a| a == name));
        self.active_selections = keep;
        // The explorer's condition is one of the gestures retired here.
        self.explorer_filter.clear();
        for (name, contributor) in to_clear {
            self.reconcile_retracted_slider(&contributor);
            self.apply_interaction(Interaction::ClearSelect { name, contributor });
        }
    }

    /// Reconcile a retracted selection slider's UI handle back to its resting
    /// default without arming a fresh dispatch.
    fn reconcile_retracted_slider(&mut self, contributor: &ComponentPath) {
        if let Some(model) = self
            .page_inputs
            .sliders
            .values_mut()
            .find(|m| &m.contributor == contributor)
        {
            let resting = model.resting_default();
            model.value = resting;
            self.interval_drags.seed_settled(model.key(), resting);
        } else if let Some(ctrl) = self
            .composed
            .intervals
            .iter()
            .find(|c| &c.contributor == contributor)
        {
            self.interval_drags
                .seed_settled(ctrl.key(), ctrl.resting_default());
        }
    }

    /// Dispatch a framework-free [`brightfield_model::inputs::InputAction`]
    /// the reader made on a page input through the coordinator seam.
    pub fn apply_input_action(&mut self, action: brightfield_model::inputs::InputAction) -> bool {
        self.note_control_used();
        self.apply_page_action(action)
    }

    /// Record on the session that the reader used a control of the page.
    pub(crate) fn note_control_used(&mut self) {
        if let Some(live) = self.live.as_mut() {
            live.note_control_used();
        }
    }

    /// Record that a banner told the reader a run kept the page for a control.
    pub(crate) fn note_control_told(&mut self) {
        if let Some(live) = self.live.as_mut() {
            live.note_control_told();
        }
    }

    /// Let go of a control the reader has been told of, as the next run lands.
    pub(crate) fn let_told_control_go(&mut self) {
        if let Some(live) = self.live.as_mut() {
            live.let_told_control_go();
        }
    }

    /// As [`Self::apply_input_action`], for an action the page takes itself,
    /// such as a slider brought back inside its data's range.
    pub(crate) fn apply_page_action(
        &mut self,
        action: brightfield_model::inputs::InputAction,
    ) -> bool {
        use brightfield_model::inputs::InputAction;
        let interaction = match action {
            InputAction::SetParam { name, value } => Interaction::SetParam { name, value },
            InputAction::Select {
                name,
                contributor,
                predicate,
            } => Interaction::Select {
                name,
                contributor,
                predicate,
            },
            InputAction::ClearSelect { name, contributor } => {
                Interaction::ClearSelect { name, contributor }
            }
        };
        self.apply_interaction(interaction)
    }

    /// Push one interaction through the coordinator seam and present the
    /// re-composite: the predicate goes into DuckDB, the affected marks
    /// re-query, and the identical layout/scene path repaints. Returns whether
    /// anything was applied (`false` on a document with no live session).
    ///
    /// A failed re-composite keeps the previous picture rather than blanking a
    /// window over one gesture, and records what went wrong for
    /// [`Self::chart_fault`] — which is where the window gets the banner it
    /// raises. It used to report to stderr and nowhere else, which for a
    /// windowed application is the same as not reporting: a control that
    /// quietly stops filtering, under a handle that says it does, is exactly
    /// the failure nobody sees.
    pub fn apply_interaction(&mut self, interaction: Interaction) -> bool {
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        match &interaction {
            Interaction::Select {
                name, contributor, ..
            } => {
                let entry = (name.clone(), contributor.clone());
                if !self.active_selections.contains(&entry) {
                    self.active_selections.push(entry);
                }
            }
            Interaction::ClearSelect { name, contributor } => {
                self.active_selections
                    .retain(|(n, c)| !(n == name && c == contributor));
            }
            Interaction::SetParam { .. } | Interaction::Navigate { .. } => {}
        }
        // The engine seam marks its work. Synchronous today, so begin/end
        // resolve inside one frame and no cue is drawn — see the activity
        // module for why that is the honest answer; the mark is what lights
        // the indicator up unchanged when this moves off the UI thread.
        self.activity.begin(Activity::EngineQuery);
        let applied = live.apply(interaction);
        self.activity.end(Activity::EngineQuery);
        match applied {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                // Under a `single` selection this clause replaced the others.
                if let Some(live) = &self.live {
                    self.active_selections.retain(|(name, contributor)| {
                        live.held_clause(name, contributor).is_some()
                    });
                }
                // A gesture that lands clears the last one that did not: the
                // fault describes the picture on screen, and this is a new one.
                self.interaction_fault = None;
                true
            }
            Err(e) => {
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e.to_string()));
                false
            }
        }
    }

    /// What is wrong with the picture on screen, if anything — the words the
    /// window puts in a banner.
    ///
    /// Two sources, folded here because a reader has one question. A whole
    /// re-composite that failed leaves the previous picture standing and is
    /// recorded by [`Self::apply_interaction`]; a composition that ran but had
    /// marks the engine refused carries them on
    /// [`Composed::mark_faults`](crate::pipeline::Composed::mark_faults), and
    /// that is the common case — one bad mark does not fail a composition, it
    /// silently leaves a hole in it.
    ///
    /// This is the runtime half of a defence whose other half is static. A
    /// cross-filter column a subscriber's INLINE source cannot bind is refused
    /// at load by
    /// [`validate_crossfilter_columns`](brightfield_spec::analysis::validate_crossfilter_columns),
    /// because there the schema is in the spec text. Against a `query:` source
    /// there is no schema until DuckDB has one, so the same typo is not
    /// decidable at load by anything — it can only be caught when the binder
    /// rejects it, and the only question left is whether anyone is told.
    #[must_use]
    pub fn chart_fault(&self) -> Option<ChartFault> {
        if let Some(fault) = &self.interaction_fault {
            return Some(fault.clone());
        }
        if self.composed.mark_faults.is_empty() {
            return None;
        }
        // Each fault was written to the log as the composition made it.
        let faults = &self.composed.mark_faults;
        Some(ChartFault {
            title: ENGINE_REFUSED.to_string(),
            detail: faults
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
            said: mark_faults_said(faults),
            log: None,
        })
    }

    /// Retract every committed gesture — the `clear-selection` verb's chart
    /// arm. A no-op on a document with nothing committed.
    pub fn clear_selection(&mut self) {
        // The grid's clause is the grid's to retract: it follows the
        // condition the grid shows, and a verb aimed at gestures leaves it.
        let (grid, gestures): (Vec<_>, Vec<_>) = std::mem::take(&mut self.active_selections)
            .into_iter()
            .partition(|(_, c)| c.0 == GRID_CONTRIBUTOR);
        self.active_selections = grid;
        self.explorer_filter.clear();
        // A menu cleared here is one the page would set again as it loads.
        let menus = &self.page_inputs.menus;
        if (gestures.iter()).any(|(_, by)| menus.values().any(|menu| menu.contributor == *by)) {
            self.note_control_used();
        }
        for (name, contributor) in gestures {
            self.reconcile_retracted_slider(&contributor);
            self.apply_interaction(Interaction::ClearSelect { name, contributor });
        }
    }

    /// Record that an interval slider's handle was dragged to `value`.
    ///
    /// Nothing is queried here. The value becomes what the handle renders at
    /// and the newest value owed a query; [`Self::pump_interval_drags`] is
    /// what turns at most one of them into an interaction. Splitting the two
    /// is the coalescing — see [`crate::interval_drag`].
    pub fn note_interval_drag(&mut self, control: &IntervalControl, value: f64) {
        self.note_control_used();
        self.interval_drags.note(control.key(), value);
    }

    /// Record whether an input widget, a param or interval slider, is being
    /// dragged on this frame. The controls rail writes it each frame it draws
    /// its sliders. While it is `true` no region run starts: each step of the
    /// drag changes the rows the plots draw, and a run per step would be
    /// stopped by the next. The first frame it is `false` again asks once.
    pub fn set_input_dragging(&mut self, dragging: bool) {
        self.input_dragging = dragging;
    }

    /// Whether an input widget (controls rail or on-page slider) is currently
    /// being dragged.
    #[must_use]
    pub fn is_input_dragging(&self) -> bool {
        self.input_dragging || self.page_inputs.dragging
    }

    /// Surface a chart-level interaction diagnostic banner.
    pub(crate) fn set_interaction_fault(&mut self, fault: crate::app::ChartFault) {
        self.interaction_fault = Some(fault);
    }

    /// Current chart-level interaction diagnostic, if any.
    #[must_use]
    pub fn interaction_fault(&self) -> Option<&crate::app::ChartFault> {
        self.interaction_fault.as_ref()
    }

    /// Dispatch at most one owed value per interval slider, newest only.
    ///
    /// Each dispatch is an `Interaction::Select` carrying the structured
    /// interval clause — the SELECTION path, the one a plot brush takes, so a
    /// drag gets the pre-aggregation cube. It is deliberately not
    /// `set_param`: a param change is a re-emit with a new literal and no cube
    /// behind it, which is what made a slider feel like a series of stalls.
    ///
    /// Returns the number of sliders that dispatched (0 or more), so the frame
    /// loop can tell a settled rail from a moving one.
    pub fn pump_interval_drags(&mut self, controls: &[IntervalControl]) -> usize {
        let mut dispatched = 0;
        for control in controls {
            let Some(value) = self.interval_drags.take_dispatch(control.key()) else {
                continue;
            };
            // Whether the re-query succeeded or failed, the dispatch is over:
            // a handle left permanently outstanding would take the slider out
            // of service for the rest of the session.
            self.apply_interaction(control.interaction(value));
            self.interval_drags.finish(control.key());
            dispatched += 1;
        }
        dispatched
    }
}

#[cfg(test)]
mod tests {
    use super::mark_faults_said;
    use crate::pipeline::MarkFault;

    fn fault(mark: usize, message: &str, own: bool) -> MarkFault {
        MarkFault {
            mark,
            message: message.to_string(),
            own,
        }
    }

    #[test]
    fn brightfields_own_sentence_is_said_before_an_engine_error() {
        let faults = [
            fault(
                0,
                "Binder Error: column \"z\" not found\nLINE 1: select z",
                false,
            ),
            fault(
                2,
                "Colour has no column to read. Pick one on the shelf.",
                true,
            ),
            fault(3, "IO Error: no file", false),
        ];
        assert_eq!(
            mark_faults_said(&faults),
            "Mark 2 did not run: Colour has no column to read. Pick one on the shelf. \
             (2 more marks did not run)"
        );
    }

    #[test]
    fn with_no_own_sentence_the_first_engine_line_is_said() {
        let faults = [
            fault(
                1,
                "Binder Error: column \"z\" not found\nLINE 1: select z",
                false,
            ),
            fault(4, "IO Error: no file", false),
        ];
        assert_eq!(
            mark_faults_said(&faults),
            "Mark 1 did not run: Binder Error: column \"z\" not found (1 more mark did not run)"
        );
    }
}
