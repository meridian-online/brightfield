//! **A saved filter's condition, or a saved sort's order, edited in the Details
//! tab's Step section**, as SQL and in plain words.
//!
//! The words, the field and `StepPane`'s SQL editor write one buffer
//! ([`super::step_pane::StepSqlBuffer`]): the field shows the text between
//! arc's `WHERE` or `ORDER BY` and the closing `;` of the step's model, and an
//! edit puts the typed text back between them. The words are read from that
//! text and written back to it, so changing either changes the other. So the
//! unsaved mark, Save, a Run's save first, the check for a change on disk and
//! the close question are the buffer's own. arc writes the step in place: a
//! filter through `arc sql rewrite`, a sort through `arc operation update`.

use super::{CanvasHolds, MeridianApp};
use crate::column_header::ColumnBandFacts;
use crate::column_mark::ColumnMark;
use crate::generated::{parse_generated, GeneratedStep, KnownOperation, StepEffect};
use crate::operation::StepRequest;
use crate::protocol::{order_words, ClauseColumn, ConditionEdit, FilterCondition, PlainClause};
use brightfield_protocol::graph::SeamKind;

/// The condition of the filter, or the order of the sort, the Step section
/// describes, read once for each text its buffer holds.
#[derive(Clone, Debug)]
pub(super) struct ConditionRead {
    step: String,
    /// Which of the two the step is, or `None` where it is neither.
    operation: Option<KnownOperation>,
    /// Which of the two its saved text is, kept with `around`.
    saved_as: Option<KnownOperation>,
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
    /// Whether the text as it stands is one condition, or one order.
    reads: bool,
    /// The text as the parts plain words can say, where they can say it whole.
    plain: Option<PlainClause>,
}

/// `model` read as the filter or the sort arc generated for `step`.
fn clause_of(step: &str, model: &str) -> Option<(KnownOperation, GeneratedStep)> {
    let read = parse_generated(step, model).ok()?;
    match read.effect {
        StepEffect::Operation(operation) => Some((operation, read)),
        _ => None,
    }
}

/// `text`, a clause of `operation`, as the parts plain words can say.
fn plain_clause(operation: KnownOperation, text: &str) -> Option<PlainClause> {
    match operation {
        KnownOperation::FilterRows => {
            brightfield_engine::plain_condition(text).map(PlainClause::Keeps)
        }
        KnownOperation::SortRows => brightfield_engine::plain_order(text).map(PlainClause::Sorts),
    }
}

/// What `saved`, the model arc wrote for `step`, does, and how many bytes stand
/// before and after its condition or order.
fn around_condition(step: &str, saved: &str) -> Option<(KnownOperation, (usize, usize))> {
    let (operation, read) = clause_of(step, saved)?;
    let statement = saved.trim_end().strip_suffix(';')?;
    let before = statement.strip_suffix(read.argument.as_str())?;
    Some((operation, (before.len(), saved.len() - statement.len())))
}

/// Whether `sql` keeps every column the model `saved` does: it differs from it
/// in nothing but the clause between the two lengths of `around` and the
/// comments over the statement, where arc records that clause again.
fn keeps_columns(around: (usize, usize), saved: &str, sql: &str) -> bool {
    fn statement(text: &str) -> &str {
        let mut rest = text;
        while rest.starts_with("--") {
            rest = rest.split_once('\n').map_or("", |(_, after)| after);
        }
        rest
    }
    let (before, after) = around;
    let (before, after) = (&saved[..before], &saved[saved.len() - after..]);
    statement(sql)
        .strip_prefix(statement(before))
        .is_some_and(|rest| rest.trim_end().ends_with(after.trim_end()))
}

/// The condition `current` holds, when it differs from `saved` in nothing but
/// what stands between the two lengths of `around`.
fn condition_in<'a>(around: (usize, usize), saved: &str, current: &'a str) -> Option<&'a str> {
    let (before, after) = around;
    current
        .strip_prefix(&saved[..before])?
        .strip_suffix(&saved[saved.len() - after..])
}

/// `current` as the change to arc's sort of `step` it is, where it differs from
/// the model in the file `disk` holds in nothing but the order.
pub(super) fn edited_sort(step: &str, disk: &str, current: &str) -> Option<StepRequest> {
    let order = condition_in(around_condition(step, disk)?.1, disk, current)?;
    let (operation, read) = clause_of(step, current)?;
    if operation != KnownOperation::SortRows {
        return None;
    }
    let argument = (operation.argument_key().to_owned(), order.to_owned());
    Some(StepRequest {
        long_name: operation.long_name().to_owned(),
        on: Some(read.on),
        reads: Vec::new(),
        args: vec![argument],
    })
}

impl MeridianApp {
    /// Read the condition or order of the step the Step section describes, when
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
            (*was == from.as_ref()?.0).then_some(c.saved_as.zip(c.around))
        });
        self.step_pane.condition = Some(match &from {
            None => ConditionRead {
                step,
                operation: None,
                saved_as: None,
                from,
                around: None,
                revision,
                text: None,
                reads: false,
                plain: None,
            },
            Some((saved, current)) => {
                let (saved_as, around) = known
                    .unwrap_or_else(|| around_condition(&step, saved))
                    .unzip();
                let text = around
                    .and_then(|around| condition_in(around, saved, current))
                    .map(str::to_owned);
                let operation = saved_as.filter(|_| text.is_some());
                // One operation's clause does not read as the other's.
                let reads = operation.is_some()
                    && (saved == current
                        || clause_of(&step, current).map(|(operation, _)| operation) == operation);
                let plain = operation
                    .filter(|_| reads)
                    .zip(text.as_deref())
                    .and_then(|(operation, text)| plain_clause(operation, text));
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
                    operation,
                    saved_as,
                    from,
                    around,
                    revision,
                    text,
                    reads,
                    plain,
                }
            }
        });
    }

    /// The condition field the Step section draws this frame: `None` where the
    /// step it describes is not a saved filter or sort arc wrote, or its SQL has
    /// been edited outside the condition or order.
    pub(super) fn filter_condition(&self) -> Option<FilterCondition> {
        let read = self.step_pane.condition.as_ref()?;
        let (saved, current) = read.from.as_ref()?;
        Some(FilterCondition {
            step: read.step.clone(),
            operation: read.operation?,
            text: read.text.clone()?,
            plain: read.plain.clone(),
            columns: self.clause_columns(&read.step),
            edited: saved != current,
            reads: read.reads,
            refusal: self.step_sql_refusal(&read.step),
        })
    }

    /// The clause of `step` as its SQL stands, where the Step section describes
    /// it and it reads as the filter or sort arc wrote.
    pub(super) fn step_clause(&self, step: &str) -> Option<&ConditionRead> {
        self.step_pane
            .condition
            .as_ref()
            .filter(|read| read.step == step && read.reads)
    }

    /// How many rows the filter `step` read, where the run or the open data
    /// file says. Only a filter's rows are some of the rows it read.
    pub(super) fn step_source_rows(&self, step: &str) -> Option<u64> {
        let read = self.step_clause(step)?;
        if read.operation != Some(KnownOperation::FilterRows) {
            return None;
        }
        let model = &self.protocol.doc.model;
        let facts = model.step_facts(&step.to_owned())?;
        let [(asset, _)] = facts.reads.as_slice() else {
            return None;
        };
        model.row_count_of(asset, self.charts.doc.composed.rows.map(|rows| rows.total))
    }

    /// What `step` does in a few words, for beside its name: `filters
    /// earthquakes_2024`.
    pub(super) fn step_phrase(&self, step: &str) -> Option<String> {
        let model = &self.protocol.doc.model;
        let kind = model.step_seam_kind(step);
        let facts = model.step_facts(&step.to_owned());
        let reads = facts.as_ref().map_or_else(String::new, |facts| {
            let names: Vec<&str> = facts.reads.iter().map(|(_, name)| name.as_str()).collect();
            match names.as_slice() {
                [first, second, _, ..] => format!("{first}, {second} and {} more", names.len() - 2),
                names => names.join(" and "),
            }
        });
        if let Some(read) = self.step_clause(step) {
            let way = match &read.plain {
                Some(PlainClause::Sorts(order)) => {
                    let words = self
                        .clause_columns(step)
                        .iter()
                        .find(|c| c.mark.column.eq_ignore_ascii_case(&order.column))
                        .map(|c| order_words(Some(&c.storage))[usize::from(order.descending)]);
                    words.map_or_else(
                        || format!(" by {}", order.column),
                        |words| format!(" by {}, {words}", order.column),
                    )
                }
                _ => String::new(),
            };
            let verb = match read.operation {
                Some(KnownOperation::SortRows) => "sorts",
                _ => "filters",
            };
            return Some(format!("{verb} {reads}{way}"));
        }
        let from = |verb: &str| {
            if reads.is_empty() {
                None
            } else {
                Some(format!("{verb} {reads}"))
            }
        };
        match kind? {
            SeamKind::Sql { .. } => from("SQL over").or_else(|| Some("made with SQL".to_owned())),
            SeamKind::Check { .. } => from("checks"),
            SeamKind::Measure { .. } => from("measures"),
            SeamKind::Op { name, .. } => from(&format!("{name} on")).or(Some(name)),
            SeamKind::Command => Some("runs a command".to_owned()),
            SeamKind::Opaque => None,
        }
    }

    /// The columns a condition or order of `step` can name: those of the rows
    /// last previewed for it, in its pane or in the grid, or of its table where
    /// a run made that and the grid holds it, since a filter and a sort keep
    /// every column.
    fn clause_columns(&self, step: &str) -> Vec<ClauseColumn> {
        let known = |facts: &ColumnBandFacts| -> Vec<ClauseColumn> {
            facts
                .columns()
                .map(|facts| ClauseColumn {
                    mark: ColumnMark::from_facts_bare(facts),
                    storage: facts.storage.clone(),
                })
                .collect()
        };
        // Rows previewed from SQL that chose its columns are not what the
        // step's own clause can name.
        let shaped_alike = self.step_pane.condition.as_ref().is_some_and(|read| {
            let saved = read.from.as_ref().map(|(saved, _)| saved);
            let sql = self.step_pane.previewed_sql(step);
            matches!((read.around, saved, sql), (Some(around), Some(saved), Some(sql))
                if read.step == step && keeps_columns(around, saved, sql))
        });
        if let Some(facts) = self
            .step_pane
            .previewed_facts(step)
            .filter(|_| shaped_alike)
        {
            return known(facts);
        }
        let preview = self.charts.doc.grid_preview();
        let page = preview.filter(|p| p.step() == step).and_then(|p| p.page());
        if page.is_none() {
            let model = &self.protocol.doc.model;
            let made = model.step_tabular_outputs(step);
            if model.table().is_some_and(|held| made.contains(held)) {
                return known(&self.charts.doc.column_facts());
            }
        }
        page.map(|page| {
            let named = page.columns.iter().filter_map(|column| {
                let storage = column.storage.clone()?;
                Some(ClauseColumn {
                    mark: ColumnMark::from_storage(&column.name, &storage),
                    storage,
                })
            });
            named.collect()
        })
        .unwrap_or_default()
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
        condition_in(around_condition("big", saved)?.1, saved, current)
    }

    #[test]
    fn the_condition_is_the_text_between_where_and_the_semicolon() {
        assert_eq!(read_in(SAVED, SAVED), Some("amount > 5"));
        let edited = SAVED.replace("WHERE amount > 5;", "WHERE amount > ;");
        assert_eq!(read_in(SAVED, &edited), Some("amount > "));
    }

    #[test]
    fn only_sql_of_the_steps_own_shape_keeps_its_columns() {
        let around = around_condition("big", SAVED).expect("a filter").1;
        let keeps = |sql: &str| keeps_columns(around, SAVED, sql);
        assert!(keeps(SAVED));
        assert!(keeps(&SAVED.replace("amount > 5", "amount > 7")));
        assert!(!keeps(
            &SAVED.replace("SELECT *", "SELECT amount AS temporary_name")
        ));
        assert!(!keeps("SELECT 1;"));
    }

    #[test]
    fn sql_edited_outside_the_condition_has_no_condition_to_draw() {
        let edited = SAVED.replace("SELECT *", "SELECT id");
        assert_eq!(read_in(SAVED, &edited), None);
    }

    #[test]
    fn a_step_arc_did_not_write_has_no_condition_and_a_sort_has_its_order() {
        let own = "CREATE OR REPLACE TABLE big AS\nSELECT *\nFROM orders\nWHERE amount > 5;\n";
        assert_eq!(read_in(own, own), None);
        let sort = SAVED
            .replace("filter-rows", "sort-rows")
            .replace("WHERE amount > 5;", "ORDER BY amount;");
        assert!(parse_generated("big", &sort).is_ok(), "the sort reads");
        assert_eq!(read_in(&sort, &sort), Some("amount"));
    }

    #[test]
    fn a_sort_whose_order_alone_changed_is_saved_as_a_sort() {
        let sort = SAVED
            .replace("filter-rows", "sort-rows")
            .replace("WHERE amount > 5;", "ORDER BY amount;");
        let edited = sort.replace("ORDER BY amount;", "ORDER BY amount DESC;");
        let asked = edited_sort("big", &sort, &edited).expect("the order changed");
        assert_eq!(asked.long_name, "sort-rows");
        assert_eq!(asked.on.as_deref(), Some("orders"));
        let order = ("order_by".to_owned(), "amount DESC".to_owned());
        assert_eq!(asked.args, vec![order]);

        let columns = edited.replace("SELECT *", "SELECT id");
        assert_eq!(edited_sort("big", &sort, &columns), None);
        let filter = SAVED.replace("WHERE amount > 5;", "WHERE amount > 6;");
        assert_eq!(edited_sort("big", SAVED, &filter), None);
    }

    #[test]
    fn a_clause_in_plain_words_is_read_as_its_own_operation() {
        let keeps = plain_clause(KnownOperation::FilterRows, "amount > 5");
        assert!(matches!(keeps, Some(PlainClause::Keeps(c)) if c.value == "5"));
        let sorts = plain_clause(KnownOperation::SortRows, "amount DESC");
        assert!(matches!(sorts, Some(PlainClause::Sorts(o)) if o.descending));
        let two = plain_clause(KnownOperation::FilterRows, "amount > 5 OR id = 1");
        assert_eq!(two, None);
    }
}
