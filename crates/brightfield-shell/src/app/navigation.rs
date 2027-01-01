//! Continuous plot pan/zoom navigation, axis lock, dense-region polling, and parameter updates.

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::{AxisExtent, NavigationExtent, SqlPredicate};
use brightfield_render::channel::Channel;
use brightfield_render::scale::{Scale, ViewExtent};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::SpecValue;
use brightfield_sql::ir::ScalarValue;
use brightfield_workbench::Activity;

use super::{ChartDoc, ChartFault, ENGINE_REFUSED};
use crate::navigation::NavOutcome;
use crate::pipeline::AxisBound;

/// The headline over a settled navigation whose re-query drew nothing.
///
/// A separate sentence from [`super::ENGINE_REFUSED`] because it is a separate event.
/// The engine did not refuse anything here: it ran the query the frame asked
/// for and the frame asked about empty space. Filed under the engine's own
/// wording it would read as a fault in the spec, which is the one thing it is
/// not.
const FRAME_OFF_THE_DATA: &str = "No data in this view";

impl ChartDoc {
    // -----------------------------------------------------------------------
    // Navigation — the frame moves continuously, the data re-queries once.
    // -----------------------------------------------------------------------

    /// Which plot the keyboard navigation verbs address.
    #[must_use]
    pub fn nav_plot(&self) -> usize {
        self.nav_plot
    }

    /// What the last navigation gesture refused to do, if it refused anything.
    #[must_use]
    pub fn nav_notice(&self) -> Option<&str> {
        self.nav_notice.as_deref()
    }

    /// Whether any plot is currently held at a navigation extent — what the
    /// reset affordance keys its enabled state on.
    ///
    /// Read off the RENDER store, which is where the axes are: a settled
    /// gesture whose re-query drew nothing rolls the query store back and
    /// leaves the axes moved (see [`LiveDashboard::apply`](crate::pipeline::LiveDashboard::apply)), and in that state
    /// there is still a frame to reset.
    #[must_use]
    pub fn navigated(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| !live.view_extents().is_empty() || live.has_pan_zoom_selection())
    }

    /// **What the frame does not scope.** The marks on navigated plots whose
    /// query the extent could not be pushed into, named by kind — the sentence
    /// the chart pane rails for as long as such a plot is held at an extent.
    ///
    /// This is the honesty channel for a bail that is otherwise invisible.
    /// `examples/regression.yaml` is the case: a `dot` scatter and a
    /// `regressionY` fit share one plot and one pair of columns, the scatter
    /// narrows to the frame, and the fit — a scalar aggregate with no grouping
    /// key to filter beneath — returns the byte-identical row it returned at
    /// full extent. The reader is then shown an ordinary-least-squares line
    /// computed from points that are not on screen, spanning an x range wider
    /// than the frame. Nothing about the drawing says so, so the pane does.
    ///
    /// Derived, never stored: it is a fact about the extent in force, and it
    /// has to stop being said the moment a reset widens the frame back out.
    /// `None` at full extent, on a still document, and when every mark
    /// rescoped.
    #[must_use]
    pub fn nav_scope_notice(&self) -> Option<String> {
        let live = self.live.as_ref()?;
        if live.view_extents().is_empty() {
            return None;
        }
        let mut kinds: Vec<String> = Vec::new();
        for plot in &self.composed.plots {
            for declined in live.declined_navigation(&plot.path) {
                let name = declined.kind.to_string();
                if !kinds.contains(&name) {
                    kinds.push(name);
                }
            }
        }
        if kinds.is_empty() {
            return None;
        }
        // Plural agreement done rather than dodged: this line is read by
        // someone deciding whether to trust a number on the screen, and
        // "the regressionY, heatmap mark still summarises" reads as a bug.
        let (subject, verb, them) = if kinds.len() == 1 {
            (format!("The {} mark", kinds[0]), "summarises", "it")
        } else {
            (
                format!("The {} marks", kinds.join(", ")),
                "summarise",
                "them",
            )
        };
        Some(format!(
            "{subject} still {verb} rows outside this view; pan and zoom cannot narrow {them}"
        ))
    }

    /// Cycle the axis lock and say so.
    pub fn cycle_axis_lock(&mut self) {
        self.axis_lock = self.axis_lock.cycle();
        self.nav_notice = Some(format!("Pan and zoom move {}", self.axis_lock.label()));
    }

    /// Record one step of a navigation gesture on `plot`: the axes move NOW,
    /// and nothing is queried.
    ///
    /// Returns whether the frame actually moved. A gesture every axis refused
    /// leaves the extent alone and files the reason, so the pane can say why
    /// rather than look broken.
    pub fn note_navigation(&mut self, plot: usize, outcome: &NavOutcome) -> bool {
        self.nav_plot = plot;
        self.nav_notice = outcome.refused.first().map(|(axis, why)| why.message(axis));
        if outcome.extent.x.is_none() && outcome.extent.y.is_none() {
            return false;
        }
        let Some(path) = self.composed.plots.get(plot).map(|p| p.path.clone()) else {
            return false;
        };
        self.nav.moved(plot, outcome.extent.clone());
        let Some(live) = self.live.as_mut() else {
            return true;
        };
        live.merge_view_extent(&path, &outcome.extent);
        // Re-composite at the new extent WITHOUT re-querying. Every mark's SQL
        // is unchanged — the session's extent moves only on settle — so this
        // is served from the batches already materialised, and a sampled
        // plot's unsampled facts from the measurement keyed to that same
        // unchanged SQL. The axes track the hand while the data waits for the
        // gesture to stop. A failed re-composite (a frame moved onto empty
        // space) keeps the previous picture, the same posture an interaction
        // takes.
        match live.present() {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
            }
            Err(e) => eprintln!("warning: navigation re-composite failed: {e}"),
        }
        true
    }

    /// The gesture on the plot has ended — the extent it stopped at is now owed
    /// exactly one query.
    pub fn settle_navigation(&mut self) {
        self.nav.settle();
    }

    /// Issue the settled gesture's re-query, if one is owed. Returns whether a
    /// query was issued — **at most one per settled gesture, ever**.
    ///
    /// The extent is translated to the engine's own form here, against the
    /// plot's channel columns: an axis whose plot names no column for it is
    /// dropped, because a bound with no column to bind to is not a filter.
    pub fn pump_navigation(&mut self) -> bool {
        let Some((plot, extent)) = self.nav.take_settled() else {
            return false;
        };
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let applied = if !handle.pan_zoom.is_empty() {
            self.settle_declared_pan_zoom(plot, extent)
        } else {
            let (path, x_col, y_col) = (
                handle.path.clone(),
                handle.x_column.clone(),
                handle.y_column.clone(),
            );
            let merged = self
                .live
                .as_ref()
                .and_then(|live| live.view_extents().get(&path))
                .cloned()
                .unwrap_or(extent);
            let engine_extent = NavigationExtent {
                x: merged
                    .x
                    .zip(x_col)
                    .map(|((lo, hi), col)| AxisExtent::new(col, lo, hi)),
                y: merged
                    .y
                    .zip(y_col)
                    .map(|((lo, hi), col)| AxisExtent::new(col, lo, hi)),
            };
            self.apply_interaction(Interaction::Navigate {
                plot: ComponentPath(path),
                extent: engine_extent,
            })
        };
        // The extent has settled, so the regions are found again over it.
        self.request_regions();
        if !applied {
            // The settled frame composed nothing — a gesture that landed off
            // the data. The dashboard has rolled its query store back, so the
            // rows on screen are honest; what would still be missing is anyone
            // saying why the picture stopped changing.
            //
            // It is said ONCE, on the banner, and deliberately not also on the
            // rail. The two surfaces are not two audiences, they are two
            // lifetimes: the rail carries what is true of the extent currently
            // in force — `nav_scope_notice`'s declining mark, which stands
            // until a reset — and the banner carries what one gesture just did,
            // which the reader can dismiss because it is over. A dead end is
            // the second kind. Saying it in both places would put a permanent
            // rail entry under a dismissable banner about the same instant, and
            // the reader would have to work out that they are one event.
            //
            // `apply_interaction` has already filed the engine's own account of
            // it — `No marks rendered successfully`, which names the mechanism
            // and leaves the reader to guess the cause. This replaces it,
            // because this is the frame that knows the gesture was a pan. The
            // engine's words still go to the log as this banner is raised.
            let engine = self.interaction_fault.take().and_then(|fault| fault.log);
            let mut fault = ChartFault::new(
                FRAME_OFF_THE_DATA,
                "Nothing falls inside this range. Reset the view to bring the \
                 chart back to your data.",
            );
            fault.log = engine;
            self.interaction_fault = Some(fault);
        }
        applied
    }

    /// Start a region run for each plot not yet answered at the extent it is
    /// drawn at, unless a gesture is still moving the frame or an input
    /// widget is being dragged: a run per pointer step would be work thrown
    /// away. The first frame after the gesture ends asks once, for where it
    /// left the plot.
    fn request_regions(&mut self) {
        if self.nav.is_moving() || self.is_input_dragging() {
            return;
        }
        if let Some(live) = self.live.as_mut() {
            live.request_regions(&self.composed.plots);
        }
    }

    /// The frame's turn for the regions: start the runs the page is owed and
    /// take the answers that have landed, redrawing the page when one has.
    /// True when the page changed. `wake`, when given, is asked for a frame
    /// whenever a run finishes.
    pub fn tend_regions(&mut self, wake: Option<&egui::Context>) -> bool {
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        if let Some(ctx) = wake.filter(|_| !live.regions().has_wake()) {
            let ctx = ctx.clone();
            live.regions_mut().set_wake(move || ctx.request_repaint());
        }
        // A drag ends with the pointer's button up, whether or not the pane
        // whose slider it was is still drawn to say so.
        if wake.is_some_and(|ctx| !ctx.input(|i| i.pointer.any_down())) {
            self.input_dragging = false;
            self.page_inputs.dragging = false;
        }
        self.request_regions();
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        if !live.regions_mut().poll() {
            return false;
        }
        // Only the overlay is new, so it is drawn over the page already held
        // rather than the page being composed again on this thread.
        if live.reink(&mut self.composed) {
            self.canvas.invalidate();
            return true;
        }
        match live.present() {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                eprintln!("warning: the regions' re-composite failed: {e}");
                false
            }
        }
    }

    /// Draw the page again when pictures it asked for have landed since it was
    /// drawn. True when it was. `wake` is asked for a frame as each one lands,
    /// and when one still being read is given up on.
    pub fn tend_pictures(&mut self, wake: Option<&egui::Context>) -> bool {
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        if let Some(ctx) = wake {
            if let Some(left) = live.pictures().pending_for() {
                if !live.pictures().has_wake() {
                    let ctx = ctx.clone();
                    live.pictures().set_wake(move || ctx.request_repaint());
                }
                ctx.request_repaint_after(left.min(crate::pictures::REDRAW));
            }
        }
        // A page mid-gesture is about to be drawn again by the gesture's end.
        if self.nav.is_moving() || self.input_dragging || !live.owes_pictures() {
            return false;
        }
        match live.present() {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                eprintln!("warning: the page was not drawn again with its pictures: {e}");
                false
            }
        }
    }

    /// Whether a picture the page asked for is still being read, or has landed
    /// and is not drawn yet.
    #[must_use]
    pub fn pictures_pending(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.pictures().pending_for().is_some() || live.owes_pictures())
    }

    /// Whether a region run is under way.
    #[must_use]
    pub fn regions_pending(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.regions().pending())
    }

    /// Signal every dense-region worker held by this document (live dashboard,
    /// shelf preview, and version preview) to stop without waiting for their
    /// threads.
    pub(crate) fn stop_regions(&mut self) {
        if let Some(live) = &mut self.live {
            live.regions_mut().stop_all();
        }
        if let Some(preview) = &mut self.shelf_preview {
            preview.kept.0.regions_mut().stop_all();
        }
        if let Some(version) = &mut self.version_shown {
            version.kept.0.regions_mut().stop_all();
        }
    }

    /// The region job for the plot at `plot` at the extent it is drawn at, for
    /// a caller that runs it itself.
    #[must_use]
    pub fn region_job(&self, plot: usize) -> Option<crate::regions::RegionJob> {
        let live = self.live.as_ref()?;
        live.region_job(self.composed.plots.get(plot)?)
    }

    /// Settle a declared pan/zoom gesture on `plot`: publish interval clauses
    /// for each moved axis that names a selection, apply local extents for any
    /// moved axis with no selection, and synchronise all linked plots in one
    /// re-present.
    fn settle_declared_pan_zoom(&mut self, plot: usize, moved: ViewExtent) -> bool {
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let path = handle.path.clone();
        let x_scale = handle.scales.get(Channel::X).cloned();
        let y_scale = handle.scales.get(Channel::Y).cloned();
        let pan_zoom = handle.pan_zoom.clone();

        let scalar = |scale: Option<&Scale>, kind: AxisBound, v: f64| match (kind, scale) {
            (AxisBound::Time { zoned: true }, _) => {
                ScalarValue::TimestampTzMicros(v.round() as i64)
            }
            (AxisBound::Time { zoned: false }, _) | (_, Some(Scale::Time { .. })) => {
                ScalarValue::TimestampMicros(v.round() as i64)
            }
            (AxisBound::Number, _) => ScalarValue::Float(v),
        };

        let mut clauses = Vec::new();
        let mut x_published = false;
        let mut y_published = false;

        for pz in &pan_zoom {
            if let Some((a, b)) = moved.x.filter(|_| pz.axes.moves_x()) {
                let (lo, hi) = (a.min(b), a.max(b));
                if let (Some(sel), Some(field)) = (&pz.x_selection, &pz.x_field) {
                    x_published = true;
                    let pred = SqlPredicate::Interval {
                        column: field.clause(crate::sql_ident::quote),
                        lo: scalar(x_scale.as_ref(), pz.x_bound, lo),
                        hi: scalar(x_scale.as_ref(), pz.x_bound, hi),
                        meta: None,
                    };
                    clauses.push((sel.clone(), pz.contributor.clone(), pred));
                }
            }
            if let Some((a, b)) = moved.y.filter(|_| pz.axes.moves_y()) {
                let (lo, hi) = (a.min(b), a.max(b));
                if let (Some(sel), Some(field)) = (&pz.y_selection, &pz.y_field) {
                    y_published = true;
                    let pred = SqlPredicate::Interval {
                        column: field.clause(crate::sql_ident::quote),
                        lo: scalar(y_scale.as_ref(), pz.y_bound, lo),
                        hi: scalar(y_scale.as_ref(), pz.y_bound, hi),
                        meta: None,
                    };
                    clauses.push((sel.clone(), pz.contributor.clone(), pred));
                }
            }
        }

        let local_view = ViewExtent {
            x: (!x_published).then_some(moved.x).flatten(),
            y: (!y_published).then_some(moved.y).flatten(),
        };

        let Some(live) = self.live.as_mut() else {
            return false;
        };
        self.activity.begin(Activity::EngineQuery);
        let applied = live.apply_pan_zoom(&path, local_view, clauses);
        self.activity.end(Activity::EngineQuery);
        match applied {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                // Under a `single` selection this pan/zoom clause may have
                // evicted a brush or click contributor from the same selection.
                if let Some(live) = &self.live {
                    self.active_selections.retain(|(name, contributor)| {
                        live.held_clause(name, contributor).is_some()
                    });
                }
                self.interaction_fault = None;
                true
            }
            Err(e) => {
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e));
                false
            }
        }
    }

    /// Return every plot to full extent — the **explicit reset**, and the only
    /// thing that clears a navigation extent.
    ///
    /// Deliberately not folded into `clear-selection`: a brush and a frame are
    /// different state, and one key that silently undid both would make a zoom
    /// impossible to keep while working a cross-filter.
    pub fn reset_navigation(&mut self) -> bool {
        let had_any = self.navigated();
        self.nav.clear();
        self.nav_notice = None;
        if !had_any {
            return false;
        }
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        self.activity.begin(Activity::EngineQuery);
        let applied = live.reset_navigation_all();
        self.activity.end(Activity::EngineQuery);
        match applied {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                // Resetting pan/zoom clauses may clear a shared `single`
                // selection; prune any retired contributors from tracking.
                if let Some(live) = &self.live {
                    self.active_selections.retain(|(name, contributor)| {
                        live.held_clause(name, contributor).is_some()
                    });
                }
                self.interaction_fault = None;
                true
            }
            Err(e) => {
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e));
                false
            }
        }
    }

    /// A keyboard pan of the addressed plot, by a fraction of the frame's
    /// width/height — one discrete gesture, so it settles the moment it happens.
    pub fn pan_view(&mut self, fx: f64, fy: f64) -> bool {
        let plot = self.nav_plot;
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let lock = if !handle.pan_zoom.is_empty() {
            let Some(lock) = handle.declared_pan_lock() else {
                return false;
            };
            lock
        } else {
            self.axis_lock
        };
        let (dx, dy) = (handle.rect.width * fx, handle.rect.height * fy);
        if !((lock.moves_x() && dx.abs() > f64::EPSILON)
            || (lock.moves_y() && dy.abs() > f64::EPSILON))
        {
            return false;
        }
        let outcome = crate::navigation::pan(&handle.scales, lock, dx, dy);
        self.discrete_navigation(plot, &outcome)
    }

    /// A keyboard zoom of the addressed plot about its centre — one discrete
    /// gesture. `factor` above 1 zooms in.
    pub fn zoom_view(&mut self, factor: f64) -> bool {
        let plot = self.nav_plot;
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let lock = if !handle.pan_zoom.is_empty() {
            let Some(lock) = handle.declared_zoom_lock() else {
                return false;
            };
            lock
        } else {
            self.axis_lock
        };
        let outcome = crate::navigation::zoom(&handle.scales, lock, None, factor);
        self.discrete_navigation(plot, &outcome)
    }

    /// A gesture that begins and ends in the same instant (a keystroke): step,
    /// settle, query — one of each.
    fn discrete_navigation(&mut self, plot: usize, outcome: &NavOutcome) -> bool {
        if !self.note_navigation(plot, outcome) {
            return false;
        }
        self.settle_navigation();
        self.pump_navigation()
    }

    /// Drive one spec-declared scalar parameter — the controls rail's slider,
    /// bound to the seam instead of to a field nothing reads.
    pub fn set_param(&mut self, name: &str, value: f64) -> bool {
        self.set_param_value(name, SpecValue::Float(value))
    }

    /// Drive one spec-declared scalar parameter with any [`SpecValue`] (string,
    /// number, boolean, null, or array), used by page menus and sliders.
    pub fn set_param_value(&mut self, name: &str, value: SpecValue) -> bool {
        self.note_control_used();
        self.apply_interaction(Interaction::SetParam {
            name: name.to_string(),
            value,
        })
    }
}
