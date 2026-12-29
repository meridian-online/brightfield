//! **A saved filter's condition, edited in the Inspector's Step section.**
//!
//! The field and `StepPane`'s SQL editor write one buffer
//! ([`super::step_pane::StepSqlBuffer`]): the field shows the text between
//! arc's `WHERE` and the closing `;` of the step's model, and an edit puts the
//! typed text back between them. So the unsaved mark, Save, a Run's save
//! first, the check for a change on disk and the close question are the
//! buffer's own, and `arc sql rewrite` writes the step in place.

use super::{CanvasHolds, MeridianApp};
use crate::generated::{parse_generated, GeneratedStep, KnownOperation, StepEffect};
use crate::protocol::{ConditionEdit, FilterCondition};

/// The condition of the filter the Step section describes, read once for each
/// text its buffer holds.
#[derive(Clone, Debug)]
pub(super) struct ConditionRead {
    step: String,
    /// The buffer's saved and current text this was read from, or `None`
    /// where the step's SQL could not be read.
    from: Option<(String, String)>,
    /// How many bytes of the saved text stand before and after its condition,
    /// kept so typing does not parse the saved text again.
    around: Option<(usize, usize)>,
    /// `StepPane`'s revision when it was read, so a step whose file could not
    /// be read is tried again after a reload and not frame by frame.
    revision: u64,
    /// The condition as it stands, or `None` where the step is not a filter
    /// arc wrote, or its SQL has been edited outside the condition.
    text: Option<String>,
    /// Whether the text as it stands is one filter condition.
    reads: bool,
}

/// `model` read as the filter arc generated for `step`.
fn filter_of(step: &str, model: &str) -> Option<GeneratedStep> {
    parse_generated(step, model)
        .ok()
        .filter(|read| read.effect == StepEffect::Operation(KnownOperation::FilterRows))
}

/// How many bytes stand before and after the condition in `saved`, the model
/// arc wrote for the filter `step`.
fn around_condition(step: &str, saved: &str) -> Option<(usize, usize)> {
    let condition = filter_of(step, saved)?.argument;
    let statement = saved.trim_end().strip_suffix(';')?;
    let before = statement.strip_suffix(condition.as_str())?;
    Some((before.len(), saved.len() - statement.len()))
}

/// The condition `current` holds, when it differs from `saved` in nothing but
/// what stands between the two lengths of `around`.
fn condition_in<'a>(around: (usize, usize), saved: &str, current: &'a str) -> Option<&'a str> {
    let (before, after) = around;
    current
        .strip_prefix(&saved[..before])?
        .strip_suffix(&saved[saved.len() - after..])
}

impl MeridianApp {
    /// Read the condition of the saved filter the Step section describes, when
    /// the step or its buffer changed since it was last read. Runs before the
    /// grid's preview is asked for, which follows the edited condition.
    pub(super) fn sync_filter_condition(&mut self) {
        let model = &self.protocol.doc.model;
        let step = model
            .inspected_sql_step(self.canvas_holds.node())
            .filter(|step| !model.is_typed(step))
            .map(str::to_owned);
        let Some(step) = step else {
            self.step_pane.condition = None;
            return;
        };
        let revision = self.step_pane.snap_revision;
        if self
            .step_pane
            .condition
            .as_ref()
            .is_some_and(|c| c.step != step)
        {
            self.step_pane.condition = None;
        }
        let held = self.step_pane.condition.as_ref();
        if held.is_some_and(|c| c.from.is_none() && c.revision == revision) {
            return;
        }
        let from = self
            .ensure_step_buffer(&step)
            .map(|b| (b.saved.clone(), b.current.clone()));
        let held = self.step_pane.condition.as_ref();
        if from.is_some() && held.is_some_and(|c| c.from == from) {
            return;
        }
        // The lengths worked out for this saved text still hold.
        let known = held.and_then(|c| {
            let was = &c.from.as_ref()?.0;
            (*was == from.as_ref()?.0).then_some(c.around)
        });
        self.step_pane.condition = Some(match &from {
            None => ConditionRead {
                step,
                from,
                around: None,
                revision,
                text: None,
                reads: false,
            },
            Some((saved, current)) => {
                let around = known.unwrap_or_else(|| around_condition(&step, saved));
                let text = around
                    .and_then(|around| condition_in(around, saved, current))
                    .map(str::to_owned);
                let reads = text.is_some() && filter_of(&step, current).is_some();
                let edited = &mut self.step_pane.edited_conditions;
                match &text {
                    Some(text) if reads => {
                        edited.insert(step.clone(), text.clone());
                    }
                    // Half-typed: the last condition that read stands.
                    Some(_) => {}
                    None => {
                        edited.remove(&step);
                    }
                }
                ConditionRead {
                    step,
                    from,
                    around,
                    revision,
                    text,
                    reads,
                }
            }
        });
    }

    /// The condition field the Step section draws this frame: `None` where the
    /// step it describes is not a saved filter arc wrote, or its SQL has been
    /// edited outside the condition.
    pub(super) fn filter_condition(&self) -> Option<FilterCondition> {
        let read = self.step_pane.condition.as_ref()?;
        let (saved, current) = read.from.as_ref()?;
        Some(FilterCondition {
            step: read.step.clone(),
            text: read.text.clone()?,
            edited: saved != current,
            reads: read.reads,
            refusal: self.step_sql_refusal(&read.step),
        })
    }

    /// The condition the grid previews `step` with while an edit of it is
    /// unsaved: the last one that read as a condition, so rows stay on screen
    /// while the next is typed. It is the step's own, whatever the Step section
    /// describes.
    pub(super) fn edited_condition(&self, step: &str) -> Option<&str> {
        self.step_sql_buffer(step)
            .filter(|b| b.saved != b.current)?;
        let condition = self.step_pane.edited_conditions.get(step)?;
        Some(condition.as_str())
    }

    /// `steps` with `step`'s unsaved condition in place of the one its file
    /// holds, for a read of the rows the grid previews.
    pub(super) fn put_edited_condition(&self, step: &str, steps: &mut [GeneratedStep]) {
        if let Some(condition) = self.edited_condition(step) {
            for s in steps.iter_mut().filter(|s| s.name == step) {
                condition.clone_into(&mut s.argument);
            }
        }
    }

    /// Put what the condition field asked for into the step's SQL buffer. The
    /// grid in front previews the change where it previews this step; anywhere
    /// else the step opens in `StepPane`, which does.
    pub(super) fn apply_condition_edit(&mut self, ctx: &egui::Context, edit: &ConditionEdit) {
        let step = edit.step.as_str();
        if !self.step_writable(step) {
            return;
        }
        let Some(saved) = self
            .step_sql_buffer(step)
            .filter(|b| b.writable)
            .map(|b| b.saved.clone())
        else {
            return;
        };
        let text = match &edit.text {
            Some(condition) => {
                let read = self.step_pane.condition.as_ref();
                let around = read
                    .filter(|c| c.step == step)
                    .filter(|c| c.from.as_ref().is_some_and(|(was, _)| *was == saved))
                    .and_then(|c| c.around);
                let Some((before, after)) = around else {
                    return;
                };
                let (before, after) = (&saved[..before], &saved[saved.len() - after..]);
                format!("{before}{condition}{after}")
            }
            None => saved,
        };
        self.set_step_sql_text(ctx, step, &text);
        ctx.request_repaint();
        if matches!(self.canvas_holds(), CanvasHolds::Step { step: s } if s == step) {
            return;
        }
        let in_grid = self.preview_request().is_some_and(|p| p.step == step);
        if edit.text.is_none() || in_grid || !self.deselect_panel_tile_cleanly() {
            // `StepPane` is not drawn, so its preview waits until it opens.
            self.step_pane.hold_preview_until_drawn();
            return;
        }
        self.protocol.doc.model.select_step(step.to_owned());
        self.graph_reached_from = None;
        self.canvas_holds = CanvasHolds::Step {
            step: step.to_owned(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: &str = "-- generated: filter-rows on orders\n\
        -- operation: {\"arguments\":{\"where\":\"amount > 5\"},\"on\":\"orders\",\"operation\":\"filter-rows\"}\n\
        CREATE OR REPLACE TABLE \"big\" AS\nSELECT *\nFROM orders\nWHERE amount > 5;\n";

    fn read_in<'a>(saved: &str, current: &'a str) -> Option<&'a str> {
        condition_in(around_condition("big", saved)?, saved, current)
    }

    #[test]
    fn the_condition_is_the_text_between_where_and_the_semicolon() {
        assert_eq!(read_in(SAVED, SAVED), Some("amount > 5"));
        let edited = SAVED.replace("WHERE amount > 5;", "WHERE amount > ;");
        assert_eq!(read_in(SAVED, &edited), Some("amount > "));
    }

    #[test]
    fn sql_edited_outside_the_condition_has_no_condition_to_draw() {
        let edited = SAVED.replace("SELECT *", "SELECT id");
        assert_eq!(read_in(SAVED, &edited), None);
    }

    #[test]
    fn a_step_that_is_not_arcs_filter_has_no_condition() {
        let own = "CREATE OR REPLACE TABLE big AS\nSELECT *\nFROM orders\nWHERE amount > 5;\n";
        assert_eq!(read_in(own, own), None);
        let sort = SAVED
            .replace("filter-rows", "sort-rows")
            .replace("WHERE amount > 5;", "ORDER BY amount;");
        assert!(parse_generated("big", &sort).is_ok(), "the sort reads");
        assert_eq!(read_in(&sort, &sort), None);
    }
}
