//! The column explorer's filter on a chart document: holding it, publishing
//! it to the charts and the grid, and the condition the grid's rows are read
//! under once it, the grid's `where` and a chart's brush are joined.

use brightfield_engine::coordinator::Interaction;
use brightfield_spec::analysis::ComponentPath;

use super::interact::conjunctive_selection_names;
use super::{ChartDoc, GRID_CONTRIBUTOR};
use crate::explorer_filter::{
    ExplorerFilterState, RangeFilter, EXPLORER_CONTRIBUTOR, ROWS_NOT_FILTERED, RUN_TO_BRUSH,
    SELECTION_NOT_KEPT, WHERE_ALREADY_RECORDED,
};

impl ChartDoc {
    /// What the reader has filtered by in the column explorer.
    #[must_use]
    pub const fn explorer_filter(&self) -> &ExplorerFilterState {
        &self.explorer_filter
    }

    /// **Why the column explorer's values and histograms take no click over
    /// this document's rows**, or `None` when they do.
    ///
    /// A filter is a clause the explorer publishes into the selection the
    /// grid's rows are filtered by, so it needs a live session whose rows mark
    /// names a conjunctive selection. An unrun step's preview keeps no rows
    /// to narrow.
    #[must_use]
    pub fn explorer_filter_refusal(&self) -> Option<&'static str> {
        if self.grid_preview.is_some() {
            return Some(RUN_TO_BRUSH);
        }
        let Some(live) = self.live.as_ref() else {
            return Some(ROWS_NOT_FILTERED);
        };
        let conjunctive = conjunctive_selection_names(live.spec());
        match live.rows_selection() {
            Some(by) if conjunctive.contains(&by) => None,
            _ => Some(ROWS_NOT_FILTERED),
        }
    }

    /// **Choose `value` of `column` in the explorer's filter, or let it go
    /// when it is already chosen** (`None` for SQL NULL), and publish the
    /// result. A condition the engine refuses is taken back, and the document
    /// keeps the fault for the window's banner. Returns whether the filter
    /// changed.
    pub fn toggle_explorer_value(&mut self, column: &str, value: Option<String>) -> bool {
        self.toggle_explorer_value_with_path(column, &[], value)
    }

    /// [`Self::toggle_explorer_value`] for a top-level column or struct leaf
    /// field path.
    pub fn toggle_explorer_value_with_path(
        &mut self,
        column: &str,
        struct_path: &[String],
        value: Option<String>,
    ) -> bool {
        self.change_explorer_filter(|filter| {
            filter.toggle_value_with_path(column, struct_path, value);
        })
    }

    /// Keep `range` as `column`'s brush in the explorer's filter, in place of
    /// any it held, and publish the result. Returns whether the filter
    /// changed.
    pub fn set_explorer_range(&mut self, column: &str, range: RangeFilter) -> bool {
        self.set_explorer_range_with_path(column, &[], range)
    }

    /// [`Self::set_explorer_range`] for a top-level column or struct leaf
    /// field path.
    pub fn set_explorer_range_with_path(
        &mut self,
        column: &str,
        struct_path: &[String],
        range: RangeFilter,
    ) -> bool {
        self.change_explorer_filter(|filter| {
            filter.set_range_with_path(column, struct_path, range);
        })
    }

    /// Let go of `column`'s filter in the explorer, and publish the result.
    pub fn clear_explorer_column(&mut self, column: &str) -> bool {
        self.change_explorer_filter(|filter| {
            filter.clear_column(column);
        })
    }

    /// Let go of every filter the explorer holds, leaving a chart's brush and
    /// the grid's `where` as they are.
    pub fn clear_explorer_filter(&mut self) -> bool {
        self.change_explorer_filter(ExplorerFilterState::clear)
    }

    /// Put `filter`, held over this table's earlier rows, over the ones this document holds now.
    /// One the rows no longer take is let go, and the document keeps the fault for the window's
    /// banner. Returns whether the filter changed.
    pub(crate) fn carry_explorer_filter(&mut self, filter: ExplorerFilterState) -> bool {
        self.change_explorer_filter(|held| *held = filter)
    }

    fn change_explorer_filter(&mut self, change: impl FnOnce(&mut ExplorerFilterState)) -> bool {
        if self.explorer_filter_refusal().is_some() {
            return false;
        }
        let before = self.explorer_filter.clone();
        change(&mut self.explorer_filter);
        if self.explorer_filter == before {
            return false;
        }
        if !self.publish_explorer_filter() {
            // Taking the refused condition back out is a publish that lands,
            // and one that lands clears the fault: keep it for the banner.
            let fault = self.interaction_fault.take();
            self.explorer_filter = before;
            self.publish_explorer_filter();
            self.interaction_fault = fault;
            return false;
        }
        true
    }

    /// **Hand the explorer's condition to the charts and the grid**: for each
    /// conjunctive selection the document has, declared or not, publish it as a clause
    /// under [`EXPLORER_CONTRIBUTOR`], or retract it when the explorer holds
    /// no filter. What the session holds is the record of what was published,
    /// so an unchanged condition costs nothing, a session put back with a
    /// clause the explorer no longer holds has it retracted, and a rebuilt
    /// one is brought up to date. Returns whether every publish was taken.
    pub(crate) fn publish_explorer_filter(&mut self) -> bool {
        let Some(live) = self.live.as_ref() else {
            return true;
        };
        let names = conjunctive_selection_names(live.spec());
        let wanted = self
            .explorer_filter
            .combined_sql(None, None)
            .map(brightfield_engine::SqlPredicate::Expr);
        let mut taken = true;
        // The first refusal, kept past a later selection's publish landing.
        let mut fault = None;
        for name in names {
            let contributor = ComponentPath(EXPLORER_CONTRIBUTOR.to_string());
            let held = self
                .live
                .as_ref()
                .and_then(|l| l.held_clause(&name, &contributor));
            if held == wanted.as_ref() {
                continue;
            }
            let interaction = match &wanted {
                Some(predicate) => Interaction::Select {
                    name,
                    contributor,
                    predicate: predicate.clone(),
                },
                None => Interaction::ClearSelect { name, contributor },
            };
            if !self.apply_interaction(interaction) {
                taken = false;
                if fault.is_none() {
                    fault = self.interaction_fault.take();
                }
            }
        }
        if fault.is_some() {
            self.interaction_fault = fault;
        }
        taken
    }

    /// The clause a brush or a click on a chart holds in the selection the
    /// grid's rows are filtered by, apart from the grid's own and the
    /// explorer's.
    pub(crate) fn chart_brush_sql(&self) -> Option<String> {
        self.live
            .as_ref()?
            .rows_selection_sql(&[GRID_CONTRIBUTOR, EXPLORER_CONTRIBUTOR])
    }

    /// Why `Keep as filter` cannot take what the explorer's filter bar shows,
    /// when it cannot: the predicate the chart toolbar and the status band
    /// offer it by ([`Self::can_keep_selection_as_filter`]), in words.
    #[must_use]
    pub fn explorer_keep_refusal(&self) -> Option<&'static str> {
        if self.can_keep_selection_as_filter() {
            None
        } else if self.grid_condition_held().is_some() {
            Some(WHERE_ALREADY_RECORDED)
        } else {
            Some(SELECTION_NOT_KEPT)
        }
    }

    /// The explorer's condition as far as it narrows the grid's rows: none
    /// over rows it cannot filter.
    fn explorer_narrowing(&self) -> Option<&ExplorerFilterState> {
        (!self.explorer_filter.is_empty() && self.explorer_filter_refusal().is_none())
            .then_some(&self.explorer_filter)
    }

    /// The grid's `where`, with the marks' condition while marked rows are
    /// shown alone.
    fn grid_and_marks_condition(&self) -> Option<String> {
        ExplorerFilterState::default().combined_sql(
            self.grid_condition().as_deref(),
            self.row_marks().condition(),
        )
    }

    /// **The condition the grid's rows are read under**: the grid's `where`,
    /// the marked rows shown alone, a chart's brush and the explorer's filter,
    /// joined by `AND`. `None`
    /// while the grid shows the whole table. The header band and the Columns
    /// tab describe the rows this keeps.
    #[must_use]
    pub fn rows_condition(&self) -> Option<String> {
        let grid = self.grid_and_marks_condition();
        let brush = self.chart_brush_sql();
        match self.explorer_narrowing() {
            Some(filter) => filter.combined_sql(grid.as_deref(), brush.as_deref()),
            None => ExplorerFilterState::default().combined_sql(grid.as_deref(), brush.as_deref()),
        }
    }

    /// **Each column the explorer filters, with the condition its own row and
    /// card are drawn under**: the conditions apart from its own, or `None` where
    /// no other condition holds and the whole table's figures stand.
    #[must_use]
    pub fn rows_conditions_excluding(&self) -> Vec<(String, Option<String>)> {
        let Some(filter) = self.explorer_narrowing() else {
            return Vec::new();
        };
        let grid = self.grid_and_marks_condition();
        let brush = self.chart_brush_sql();
        filter
            .columns()
            .into_iter()
            .map(|column| {
                (
                    column.to_owned(),
                    filter.sql_excluding_column(column, grid.as_deref(), brush.as_deref()),
                )
            })
            .collect()
    }
}
