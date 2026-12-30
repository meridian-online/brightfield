//! The status band, the window's foot: the count it leads with, its line
//! naming where the window is, the entries it carries for the grid, the shelf,
//! a shown version and a held selection, the command it teaches after a
//! pointer use, and at its right end the run's status and where the keys are
//! listed.

use brightfield_workbench::{
    arrangement, chrome, Activity, ActivityIndicator, HideAffordance, Request, RunState,
    StatusControl, StatusEntry, StatusSide, Subject, Tone, Verb,
};

use crate::app::ChartDoc;
use crate::chart_item::PREDICATE_READOUT;
use crate::pipeline::Composed;
use crate::protocol::{graph_grammar_line, NodeView};

use super::{display_name, plural, CanvasHolds, MeridianApp, ModelDoc, KEEP_SELECTION_AS_FILTER};

/// The status band's line naming where the grid's cursor is: its row among the
/// rows the grid shows, its column's name and the cell's value —
/// `row 4 of 240 · house_age · 28`.
///
/// Read off this frame's grid record, so the line names the cell the frame
/// drew the ring on, and a frame whose grid drew nowhere says nothing. A value
/// the grid holds no row for is left out rather than guessed.
fn grid_cursor_status_entry(doc: &ChartDoc) -> Option<StatusEntry> {
    use brightfield_model::profile_model::thousands;
    let table = doc.grid_drawn()?;
    let cursor = table.cursor.as_ref()?;
    // A preview claims no count, so its row is placed on the first page and
    // not among the step's rows.
    let mut text = if doc.grid_preview().is_some() {
        format!(
            "row {} of the first page \u{b7} preview",
            thousands(cursor.at.row + 1)
        )
    } else {
        format!(
            "row {} of {}",
            thousands(cursor.at.row + 1),
            thousands(table.rows)
        )
    };
    for part in [&cursor.column, &cursor.value].into_iter().flatten() {
        text.push_str(" · ");
        text.push_str(part);
    }
    Some(StatusEntry {
        id: GRID_CURSOR_STATUS_ID,
        side: StatusSide::Leading,
        text,
        tone: Tone::Neutral,
        hide: HideAffordance::WithRail,
    })
}

/// The status band's line for the field of the grid's foot row being edited:
/// the comparison a condition filled in from a cell makes, in words —
/// `house_age over 28` — or DuckDB's words for a text it refused, which leaves
/// the rows as they were.
fn grid_foot_status_entry(doc: &ChartDoc) -> Option<StatusEntry> {
    let text = doc.foot_said()?;
    let refused = doc.grid_foot().refused();
    Some(StatusEntry {
        id: GRID_FOOT_STATUS_ID,
        side: StatusSide::Leading,
        text,
        tone: if refused {
            Tone::Warning
        } else {
            Tone::Neutral
        },
        hide: HideAffordance::WithRail,
    })
}

/// The stable id `grid_foot_status_entry` writes — the handle a test reads the
/// line by.
pub const GRID_FOOT_STATUS_ID: &str = "grid-foot";

/// The status band's line naming the last column kept from the shelf, in the
/// shelf's words, with the key that takes it back —
/// `x axis: longitude → median_income · u undo`. Clicking it sends the verb the
/// key is bound to ([`HideAffordance::Verb`]), the band's one way of taking a
/// click. The key is read off the registry, so a rebinding cannot leave the
/// band naming a key that does nothing.
fn last_shelf_edit_status_entry(doc: &ChartDoc) -> Option<StatusEntry> {
    let words = doc.last_shelf_edit()?;
    let verb = Verb::new(crate::shelf::UNDO);
    let text = match verb.keys() {
        Some(key) => format!("{words} \u{b7} {key} undo"),
        None => words.to_string(),
    };
    Some(StatusEntry {
        id: SHELF_EDIT_STATUS_ID,
        side: StatusSide::Leading,
        text,
        tone: Tone::Neutral,
        hide: HideAffordance::Verb(verb),
    })
}

/// The stable id of the status band's line naming a value an open settings field refused.
pub const SHELF_REFUSAL_STATUS_ID: &str = "shelf-range-refused";

/// The stable id `last_shelf_edit_status_entry` writes — the handle a test
/// reads the line by.
pub const SHELF_EDIT_STATUS_ID: &str = "shelf-last-edit";

/// **The status band's line while the Versions panel's cursor draws a saved
/// version**: which version is shown, and the keys that step back to it and
/// return to now — `showing the version saved at 14:02 · Enter steps back to it
/// as an unsaved edit · Esc returns to now`. The keys are read off the
/// registry, so a rebinding cannot leave the band naming a key that does
/// nothing.
fn version_shown_status_entry(doc: &ChartDoc) -> Option<StatusEntry> {
    let (_, at, kind) = doc.shown_version()?;
    let key = |verb: &'static str| Verb::new(verb).keys().map(crate::versions::key_word);
    let mut text = format!(
        "showing the version {} at {}",
        crate::versions::as_words(kind),
        doc.versions().time_words(at)
    );
    if let Some(enter) = key(crate::versions::STEP_BACK_VERB) {
        text.push_str(&format!(
            " \u{b7} {enter} steps back to it as an unsaved edit"
        ));
    }
    if let Some(esc) = key("return-to-now") {
        text.push_str(&format!(" \u{b7} {esc} returns to now"));
    }
    Some(StatusEntry {
        id: VERSION_SHOWN_STATUS_ID,
        side: StatusSide::Leading,
        text,
        tone: Tone::Neutral,
        hide: HideAffordance::WithRail,
    })
}

/// The stable id `version_shown_status_entry` writes — the handle a test reads
/// the line by.
pub const VERSION_SHOWN_STATUS_ID: &str = "version-shown";

/// The stable id `grid_cursor_status_entry` writes — the handle a test reads
/// the cursor's address by.
pub const GRID_CURSOR_STATUS_ID: &str = "grid-cursor";

/// The stable id for the status band's leading node/activity/selection line.
pub const STATUS_LEAD_ID: &str = "status-lead";

/// How long a taught command's key stays in the status band after a pointer
/// use: matches the design system's default toast lifetime
/// (`meridian_egui::notify::DEFAULT_TOAST_SECONDS`).
pub const TEACH_FOR: std::time::Duration = std::time::Duration::from_millis(
    (meridian_egui::notify::DEFAULT_TOAST_SECONDS * 1000.0) as u64,
);

/// A command's label and keystroke shown in the status band's centre after a
/// pointer use, with the monotonic instant it expires.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TeachingShown {
    command: String,
    keystroke: String,
    until: std::time::Instant,
}

/// The stable id for a transient graph yank confirmation in the status band.
const GRAPH_YANK_STATUS_ID: &str = "graph-yank";

/// The stable id for the count the status band leads with while the engine is at rest. While it
/// works the count is the merged activity entry's ([`ActivityIndicator::ID`]).
pub const COUNT_STATUS_ID: &str = "status-count";

/// The stable id of the status band's run status, its control for the console: the id the
/// arrangement names as what brings the console back while it is away
/// ([`arrangement::LEDGER_REOPENER`]). `the_collapsed_ledger_draws_nothing_and_reopens_from_the_foot`
/// finds the control by the arrangement's name, which holds the two to one word.
pub const RUN_STATUS_ID: &str = "run-status";

/// The stable id of the status band's line saying where the keys are listed.
pub const KEYS_HINT_STATUS_ID: &str = "keys-hint";

/// What the status band's last entry says: the key that lists every key.
pub const KEYS_HINT: &str = "Press ? for keys";

/// The command a click on the run status runs over a Protocol.
const OPEN_RUN_LOG: &str = "open-run-log";

/// The run status's words while a run is under way. How far it has got is the title band's to
/// say.
pub const RUN_STATUS_RUNNING: &str = "Running";

/// The run status's words over a document with no Protocol to run, where it is the console's
/// control and nothing more.
pub const RUN_STATUS_CONSOLE: &str = "Console";

/// What the run status offers on hover over such a document while the console is away.
pub const OPEN_CONSOLE_CONTROL_NAME: &str = "Open the console";

/// What it offers there while the console is open.
pub const CLOSE_CONSOLE_CONTROL_NAME: &str = "Close the console";

/// The word on the open console's strip that puts it away.
pub const CLOSE_CONSOLE_LABEL: &str = "Close";

/// The run status's words for the Protocol's last run: "Ran just now, 1.9 s" inside its first
/// minute and "Ran 23 Oct, 1.9 s" after it, with the duration left out where no record holds
/// one, and "Failed 23 Oct" for a run that failed, whose steps' times are not a run's length.
/// "Not run yet" for a record that says the Protocol has not run.
#[must_use]
pub fn run_status_words(last: &crate::run::LastRun) -> String {
    // `describe_ran` writes the day as "ran 23 Oct" and the first minute as "just now".
    let day = last.when.strip_prefix("ran ").unwrap_or(&last.when);
    let when = if last.age == "just now" {
        "just now"
    } else {
        day
    };
    match last.state {
        RunState::NeverRun => super::NOT_RUN_YET.to_string(),
        RunState::Failed => format!("Failed {when}"),
        RunState::Fresh
        | RunState::Previewed
        | RunState::StaleOwnEdit
        | RunState::StaleUpstream => match last.duration_ms {
            Some(ms) => format!("Ran {when}, {}", crate::run::run_duration_words(ms)),
            None => format!("Ran {when}"),
        },
    }
}

/// The mark the run status draws before its words: a failed run's and a stale one's, the two
/// states the words alone do not tell from a good run.
fn run_status_mark(state: RunState) -> Option<meridian_egui::StepMark> {
    match state {
        RunState::Failed => Some(meridian_egui::StepMark::Failed),
        RunState::StaleOwnEdit | RunState::StaleUpstream => Some(meridian_egui::StepMark::Stale),
        RunState::Fresh | RunState::Previewed | RunState::NeverRun => None,
    }
}

/// The stable id for the status band's active report PDF export indicator.
const REPORT_EXPORT_STATUS_ID: &str = "report-pdf-export";

/// Format a row count with thousands grouping, singular for 1.
fn rows_count_words(n: u64) -> String {
    if n == 1 {
        "1 row".to_string()
    } else {
        format!("{} rows", brightfield_model::profile_model::thousands(n))
    }
}

/// Compute the displayed selected row count for the status band.
///
/// With motion enabled, eases selected-count changes over `DURATION_COUNT_S`
/// (`320 ms`) using `ease_out_cubic` and snaps to the exact `u64` count once
/// settled (`t >= 1.0`) with zero further repaints. Under reduced motion,
/// returns `rows.selected` immediately with no transition state or repaint
/// request.
fn animated_selected_rows(ctx: &egui::Context, epoch: u64, rows: crate::pipeline::RowCount) -> u64 {
    if meridian_egui::motion_settings(ctx).reduced_motion {
        return rows.selected;
    }
    #[allow(clippy::cast_precision_loss)]
    let target = rows.selected as f32;
    let id = egui::Id::new(("status_selected_row_count", epoch, rows.total));
    let (value, animating) = meridian_egui::animate_eased(
        ctx,
        id,
        target,
        meridian_egui::motion::DURATION_COUNT_S,
        false,
    );
    if animating {
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let rounded = (value.round().clamp(0.0, rows.total as f32) as u64).min(rows.total);
        rounded
    } else {
        rows.selected
    }
}

/// The count clause read off a composed chart alone: its row count when the
/// composition carries one, else its sample or the marks of the plots it drew.
/// A tile the composition skipped keeps its marks in its stub and is drawn
/// nowhere, so it is not counted.
#[cfg(test)]
fn composed_count_words(composed: &Composed) -> Option<String> {
    composed_count_words_with_selected(composed, None)
}

/// The count clause read off a composed chart alone, using `displayed_selected`
/// when a rolling selected-count transition is active.
fn composed_count_words_with_selected(
    composed: &Composed,
    displayed_selected: Option<u64>,
) -> Option<String> {
    if let Some(rows) = composed.rows {
        let selected = displayed_selected.unwrap_or(rows.selected);
        return Some(if selected == rows.total {
            rows_count_words(rows.total)
        } else {
            format!(
                "{} of {} rows",
                brightfield_model::profile_model::thousands(selected),
                brightfield_model::profile_model::thousands(rows.total),
            )
        });
    }
    let mut drawn = composed.plots.iter().filter(|p| p.is_drawn()).peekable();
    drawn.peek()?;
    let marks: usize = drawn.map(|plot| plot.marks.len()).sum();
    Some(
        match composed.plots.iter().find_map(|plot| plot.sample.as_ref()) {
            Some(sample) if sample.of > sample.drawn => {
                format!(
                    "{} of {} rows sampled",
                    brightfield_model::profile_model::thousands(sample.drawn),
                    brightfield_model::profile_model::thousands(sample.of),
                )
            }
            _ => plural(marks, "mark", "marks"),
        },
    )
}

/// The stable id `selected_rows_status_entry` writes — the handle a test
/// reads the selected count by while a selection is held.
pub const SELECTED_ROWS_STATUS_ID: &str = "chart-selected-rows";

/// How many rows a held selection admits, said beside the predicate readout:
/// `1,204 of 16,640 rows selected`. The same two figures from
/// [`crate::pipeline::Composed::rows`], so the band says the count beside the
/// predicate. `None` when the composition carries no row count.
fn selected_rows_status_entry(
    composed: &Composed,
    displayed_selected: Option<u64>,
) -> Option<StatusEntry> {
    let rows = composed.rows?;
    let selected = displayed_selected.unwrap_or(rows.selected);
    Some(StatusEntry {
        id: SELECTED_ROWS_STATUS_ID,
        side: StatusSide::Leading,
        text: format!(
            "{} of {} rows selected",
            brightfield_model::profile_model::thousands(selected),
            brightfield_model::profile_model::thousands(rows.total),
        ),
        tone: Tone::Neutral,
        hide: HideAffordance::WithRail,
    })
}

/// The stable id `keep_brush_status_entry` writes — the handle a test reads
/// the status-band action by while a brushed selection can be kept as `where`.
pub const KEEP_BRUSH_STATUS_ID: &str = "grid-keep-brush";

/// Actionable status-band entry shown right beside the brushed SQL and row
/// count while a chart gesture can be promoted into the grid's footer `where`.
fn keep_brush_status_entry(doc: &ChartDoc) -> Option<StatusEntry> {
    if !doc.can_keep_selection_as_filter() {
        return None;
    }
    Some(StatusEntry {
        id: KEEP_BRUSH_STATUS_ID,
        side: StatusSide::Leading,
        text: "Keep as a step".to_owned(),
        tone: Tone::Accent,
        hide: HideAffordance::Verb(Verb::new(KEEP_SELECTION_AS_FILTER)),
    })
}

impl MeridianApp {
    /// The command label and keystroke currently taught in the status band,
    /// when a pointer use set one and [`TEACH_FOR`] has not yet elapsed.
    #[must_use]
    pub fn teaching(&self) -> Option<(String, String)> {
        let shown = self.teaching.as_ref()?;
        (self.now() < shown.until).then(|| (shown.command.clone(), shown.keystroke.clone()))
    }

    /// Record a teaching message for `longname` when it has a key that fires in
    /// `dispatch` (via [`Self::keycap_of_in`], so contextual overrides such as
    /// Add sources on a one-table grid or canvas match the ribbon), replacing
    /// any earlier message and holding it for [`TEACH_FOR`]. No-op on the front
    /// door, where no status band draws.
    pub(super) fn teach_for_verb(
        &mut self,
        ctx: &egui::Context,
        longname: &str,
        dispatch: brightfield_keys::DispatchContext,
    ) {
        if self.front_door_is_live() {
            return;
        }
        let reg = brightfield_keys::registry();
        let Some(verb) = reg.iter().find(|v| v.longname == longname) else {
            return;
        };
        let Some(keystroke) = self.keycap_of_in(longname, dispatch) else {
            return;
        };
        let now = self.now();
        self.teaching = Some(TeachingShown {
            command: crate::operation_ui::verb_label(verb),
            keystroke,
            until: now + TEACH_FOR,
        });
        ctx.request_repaint();
        ctx.request_repaint_after(TEACH_FOR);
    }

    /// What the grid over the waiting model pane is showing, while its rows are what the canvas
    /// holds: `None` while a step is on the canvas in front of them.
    fn model_rows_on_canvas(&self) -> Option<&str> {
        if matches!(self.canvas_holds, CanvasHolds::Step { .. }) {
            return None;
        }
        self.model.as_ref()?.in_grid.as_deref()
    }

    /// The leading summary the status band always opens with:
    /// `"{node} · {activity} · {selection}"` (omitting the selection clause
    /// when nothing is selected), for example `"ranking · Grid · column installs_30d"`.
    /// Empty on the front door.
    #[must_use]
    pub fn status_lead(&self) -> String {
        if self.front_door_is_live() {
            return String::new();
        }
        let graph_on_canvas = self.graph_on_canvas();
        let (node, activity): (String, &'static str) =
            if self.model.as_deref().is_some_and(ModelDoc::shown) {
                (self.subject_title(), "Model")
            } else if let Some(showing) = self.model_rows_on_canvas() {
                (showing.to_string(), "Grid")
            } else if let CanvasHolds::Report { node } = &self.canvas_holds {
                (
                    self.protocol.doc.model.node_label(node).to_string(),
                    "Report",
                )
            } else if let Some(tiles) = self
                .tiles
                .as_ref()
                .filter(|_| matches!(self.canvas_holds, CanvasHolds::Chart))
            {
                let open = tiles.panels().and_then(|panels| {
                    let tile = panels.tiles.get(tiles.selected()?)?;
                    Some(crate::panel_tiles::panel_name(&tile.file))
                });
                match open {
                    Some(panel) => (panel, "Chart"),
                    None => (tiles.name().to_string(), "Panels"),
                }
            } else if let Some(empty) = &self.empty_protocol {
                (display_name(&empty.dir), "Protocol")
            } else {
                let model = &self.protocol.doc.model;
                match &self.canvas_holds {
                    CanvasHolds::View { node, view } => {
                        let act = match view {
                            NodeView::Grid => "Grid",
                        };
                        (model.node_label(node).to_string(), act)
                    }
                    CanvasHolds::Dashboard { node, .. } => {
                        (model.node_label(node).to_string(), "Chart")
                    }
                    CanvasHolds::Draft { table } => (model.node_label(table).to_string(), "Chart"),
                    CanvasHolds::Graph => {
                        let node = model
                            .selected()
                            .map(|id| model.node_label(id).to_string())
                            .unwrap_or_else(|| self.subject_title());
                        let act = if model.show_sheet() { "Steps" } else { "Graph" };
                        (node, act)
                    }
                    CanvasHolds::Report { node } => (model.node_label(node).to_string(), "Report"),
                    CanvasHolds::Step { step } => (step.clone(), "Step"),
                    CanvasHolds::Chart => (self.subject_title(), "Chart"),
                }
            };

        let selection = if graph_on_canvas {
            let model = &self.protocol.doc.model;
            (model.selected() == model.table())
                .then(|| model.selected_column())
                .flatten()
                .map(|col| format!("column {col}"))
                .or_else(|| {
                    model
                        .filter
                        .lineage_anchor
                        .is_some()
                        .then(|| "lineage focused - Esc to clear".to_string())
                        .or_else(|| {
                            model
                                .has_active_filter()
                                .then(|| "filtered - Esc to clear".to_string())
                        })
                })
        } else if self.model.as_deref().is_some_and(ModelDoc::shown) {
            None
        } else if self.model_rows_on_canvas().is_some() {
            self.charts
                .doc
                .grid_drawn()
                .and_then(|t| t.cursor.as_ref())
                .and_then(|c| c.column.as_deref())
                .map(|col| format!("column {col}"))
        } else {
            match &self.canvas_holds {
                CanvasHolds::View { node, .. } => self
                    .charts
                    .doc
                    .grid_drawn()
                    .and_then(|t| t.cursor.as_ref())
                    .and_then(|c| c.column.as_deref())
                    .or_else(|| {
                        (self.protocol.doc.model.table() == Some(node))
                            .then(|| {
                                self.charts
                                    .doc
                                    .selected_column_name()
                                    .or_else(|| self.protocol.doc.model.selected_column())
                            })
                            .flatten()
                    })
                    .map(|col| format!("column {col}")),
                CanvasHolds::Step { .. } => None,
                _ => self
                    .charts
                    .doc
                    .grid_drawn()
                    .and_then(|t| t.cursor.as_ref())
                    .and_then(|c| c.column.as_deref())
                    .or_else(|| self.charts.doc.selected_column_name())
                    .or_else(|| self.protocol.doc.model.selected_column())
                    .map(|col| format!("column {col}")),
            }
        };

        match selection {
            Some(sel) => format!("{node} \u{b7} {activity} \u{b7} {sel}"),
            None => format!("{node} \u{b7} {activity}"),
        }
    }

    /// The count the status band leads with this frame, such as
    /// `8,831 of 16,640 rows`: a test hook, since the band's text is painted
    /// rather than kept.
    #[doc(hidden)]
    #[must_use]
    pub fn status_count_words(&self) -> Option<String> {
        self.status_count(self.graph_on_canvas(), None)
    }

    /// The count text last rendered in the status band (reflecting any active
    /// rolling count transition).
    #[doc(hidden)]
    #[must_use]
    pub fn displayed_status_count_words(&self) -> Option<&str> {
        self.last_status_count_displayed.as_deref()
    }

    /// The count the status band leads with, such as `"19,028 rows"` or
    /// `"5 nodes · 3 steps"`.
    ///
    /// Chosen from what the canvas holds so a grid view of one table does not
    /// inherit a stale row count from a chart composed over another table.
    fn status_count(
        &self,
        graph_on_canvas: bool,
        displayed_selected: Option<u64>,
    ) -> Option<String> {
        if graph_on_canvas {
            return Some(self.protocol.doc.model.graph_counts());
        }
        if self.model.as_deref().is_some_and(ModelDoc::shown) {
            return None;
        }
        if self.model_rows_on_canvas().is_some() {
            return self
                .charts
                .doc
                .grid_drawn()
                .map(|table| rows_count_words(table.rows));
        }
        match &self.canvas_holds {
            CanvasHolds::View { node, .. } => self
                .charts
                .doc
                .grid_drawn()
                .map(|table| rows_count_words(table.rows))
                .or_else(|| {
                    self.protocol
                        .doc
                        .model
                        .node_row_count(node)
                        .map(rows_count_words)
                }),
            CanvasHolds::Dashboard { node, .. } | CanvasHolds::Draft { table: node } => {
                composed_count_words_with_selected(&self.charts.doc.composed, displayed_selected)
                    .or_else(|| {
                        self.charts
                            .doc
                            .grid_drawn()
                            .map(|table| rows_count_words(table.rows))
                    })
                    .or_else(|| {
                        self.protocol
                            .doc
                            .model
                            .node_row_count(node)
                            .map(rows_count_words)
                    })
            }
            CanvasHolds::Chart => {
                composed_count_words_with_selected(&self.charts.doc.composed, displayed_selected)
                    .or_else(|| {
                        self.charts
                            .doc
                            .grid_drawn()
                            .map(|table| rows_count_words(table.rows))
                    })
            }
            CanvasHolds::Graph => Some(self.protocol.doc.model.graph_counts()),
            CanvasHolds::Report { .. } => {
                let n = self.report_page_count();
                (n > 0).then(|| super::plural(n, "page", "pages"))
            }
            CanvasHolds::Step { .. } => None,
        }
    }

    /// Whether this frame draws the rails round the canvas, the console among them. The front
    /// door, the model pane and a Protocol with no sources each draw the canvas alone, in the
    /// order the frame asks after them.
    pub(super) fn draws_the_rails(&self) -> bool {
        !self.front_door_is_live()
            && !self.model.as_deref().is_some_and(ModelDoc::shown)
            && self.empty_protocol.is_none()
    }

    /// The status band's run status: how the Protocol's last run went, and the control that
    /// opens the console on the run log. Over a document with no Protocol to run it reads
    /// "Console" and opens the console on the tab it last showed. `None` where the window
    /// draws no console ([`Self::draws_the_rails`]), or where the command the click runs
    /// cannot act now, since a control the band shows must act.
    fn run_status_entry(&self) -> Option<StatusEntry> {
        if !self.draws_the_rails() {
            return None;
        }
        let can = |longname: &str| {
            matches!(
                self.availability_of(longname),
                Some(brightfield_keys::Availability::Available)
            )
        };
        let (text, verb, hover, mark) = if self.run_progress().is_some() {
            (
                RUN_STATUS_RUNNING.to_string(),
                OPEN_RUN_LOG,
                super::ACTIVITY_CONTROL_NAME,
                None,
            )
        } else if let Some(last) = self.last_run() {
            (
                run_status_words(&last),
                OPEN_RUN_LOG,
                super::ACTIVITY_CONTROL_NAME,
                run_status_mark(last.state),
            )
        } else if self.holds_protocol_to_run() {
            (
                super::NOT_RUN_YET.to_string(),
                OPEN_RUN_LOG,
                super::ACTIVITY_CONTROL_NAME,
                None,
            )
        } else {
            let hover = if self.collapsed.contains(&arrangement::LEDGER_RAIL) {
                OPEN_CONSOLE_CONTROL_NAME
            } else {
                CLOSE_CONSOLE_CONTROL_NAME
            };
            (
                RUN_STATUS_CONSOLE.to_string(),
                super::TOGGLE_CONSOLE,
                hover,
                None,
            )
        };
        can(verb).then(|| StatusEntry {
            id: RUN_STATUS_ID,
            side: StatusSide::Trailing,
            text,
            tone: Tone::Neutral,
            hide: HideAffordance::Control(StatusControl {
                verb: Verb::new(verb),
                hover,
                mark,
            }),
        })
    }

    /// Whether `?` would open the Keys sheet on this frame: the key is bound, no overlay is
    /// open, and no owner listed here takes the typing. An egui text field takes it, and so do three
    /// owners that are not egui fields and that the frame hands the keys to before
    /// `overlay_open_keys` reads them: an operation's field in place on a header, the
    /// shelf's column list, and the mark's open menus. A folder panel standing over the
    /// window has the frame's keys cleared.
    pub(super) fn question_mark_opens_the_keys_sheet(&self, ctx: &egui::Context) -> bool {
        self.overlay_keys.help.is_some()
            && self.overlay.is_none()
            && !ctx.egui_wants_keyboard_input()
            && !self.field_in_place_takes_typing()
            && !self.shelf_takes_typing()
            && self.mark_menu_drawn.is_empty()
            && !self.folder_panel_active()
    }

    /// The status band, the window's foot: at the left the count, then where
    /// the window is and what it holds; an optional key grammar or teaching
    /// message in the centre; at the right the run's status, then where the
    /// keys are listed.
    ///
    /// Drawn into the bottom `Panel` reserved ahead of `LEDGER_RAIL` via
    /// [`chrome::status_band`]. Dismissal verbs the band's entries declare are
    /// routed into the same request queue as pane requests.
    pub(super) fn status_rail_ui(
        &mut self,
        ui: &mut egui::Ui,
        slot: Option<(egui::Rect, egui::Rect)>,
        graph_on_canvas: bool,
        requests: &mut Vec<Request>,
    ) {
        // Derive the status band's refusal line each frame from the open
        // settings field's own refusal, so unrelated event batches (such as a
        // pointer move) do not clear it while the field is still open and
        // refused, and closing the list clears it at once.
        let shelf_refusal = (!graph_on_canvas)
            .then(|| {
                self.protocol
                    .doc
                    .model
                    .column_list()
                    .and_then(crate::shelf::ColumnList::field)
                    .and_then(|field| field.refusal.clone())
            })
            .flatten();
        self.charts.doc.set_shelf_refusal(shelf_refusal);
        let Some((outer_rect, inner_rect)) = slot else {
            self.rail = chrome::StatusDrawn::default();
            return;
        };
        let mode = self.mode;
        let chart_subjects: Vec<Subject> = self
            .charts
            .items
            .values()
            .map(|item| item.subject(&self.charts.doc))
            .collect();
        let protocol_subjects: Vec<Subject> = self
            .protocol
            .items
            .values()
            .map(|item| item.subject(&self.protocol.doc))
            .collect();

        let mut entries: Vec<StatusEntry> = Vec::new();
        for key in self.ws().panes() {
            let subject = if graph_on_canvas {
                self.protocol
                    .items
                    .get(&key)
                    .map(|item| item.subject(&self.protocol.doc))
            } else {
                self.charts
                    .items
                    .get(&key)
                    .map(|item| item.subject(&self.charts.doc))
            };
            if let Some(subject) = subject {
                // Every placed pane's own lines, focused or not. Typed
                // activity entries are filtered out here because the
                // indicator below says them — once, merged with everyone
                // else's, never per-pane and never twice.
                entries.extend(
                    subject
                        .status
                        .into_iter()
                        .filter(|entry| Activity::of_entry(entry).is_none()),
                );
            }
        }
        // The count leads the band. While the engine works it says so after the count, and at
        // rest it says the count alone: an engine at rest is not a thing to be told.
        let displayed_selected = (!graph_on_canvas)
            .then(|| {
                self.charts
                    .doc
                    .composed
                    .rows
                    .map(|rows| animated_selected_rows(ui.ctx(), self.status_count_epoch, rows))
            })
            .flatten();
        let count = self.status_count(graph_on_canvas, displayed_selected);
        self.last_status_count_displayed = count.clone();
        let working = |count: Option<String>| match count {
            Some(c) => format!("{c} \u{b7} working"),
            None => "working".to_string(),
        };
        let count_entry = if let Some(mut indicator) =
            ActivityIndicator::compose(chart_subjects.iter().chain(protocol_subjects.iter()))
        {
            indicator.text = working(count);
            indicator.side = StatusSide::Leading;
            Some(indicator)
        } else {
            if !graph_on_canvas {
                // While a selection is held and no activity is in flight, keep
                // the selected count right beside the predicate readout, then
                // offer the action that promotes an active brush into `where`.
                if let Some(at) = entries.iter().position(|e| e.id == PREDICATE_READOUT) {
                    let mut insert_at = at + 1;
                    if let Some(selected) =
                        selected_rows_status_entry(&self.charts.doc.composed, displayed_selected)
                    {
                        entries.insert(insert_at, selected);
                        insert_at += 1;
                    }
                    if let Some(keep) = keep_brush_status_entry(&self.charts.doc) {
                        entries.insert(insert_at, keep);
                    }
                }
            }
            let text = if self.report_export_in_progress() {
                Some(working(count))
            } else {
                count
            };
            text.map(|text| StatusEntry {
                id: COUNT_STATUS_ID,
                side: StatusSide::Leading,
                text,
                tone: Tone::Neutral,
                hide: HideAffordance::WithRail,
            })
        };
        if self.report_export_in_progress() {
            entries.insert(
                0,
                StatusEntry {
                    id: REPORT_EXPORT_STATUS_ID,
                    side: StatusSide::Leading,
                    text: "Exporting report as PDF...".to_string(),
                    tone: Tone::Accent,
                    hide: HideAffordance::WithRail,
                },
            );
        }
        if graph_on_canvas {
            if let Some(addr) = &self.graph_yank {
                entries.push(StatusEntry {
                    id: GRAPH_YANK_STATUS_ID,
                    side: StatusSide::Leading,
                    text: format!("yanked {addr}"),
                    tone: Tone::Accent,
                    hide: HideAffordance::Transient { ms: 2000 },
                });
            }
        }
        // The last kept column is named after the pane entries, and a click on
        // it takes the column back.
        if !graph_on_canvas {
            if let Some(edit) = last_shelf_edit_status_entry(&self.charts.doc) {
                entries.push(edit);
            }
            if let Some(sentence) = self.charts.doc.shelf_refusal() {
                entries.push(StatusEntry {
                    id: SHELF_REFUSAL_STATUS_ID,
                    side: StatusSide::Leading,
                    text: sentence.to_string(),
                    tone: Tone::Warning,
                    hide: HideAffordance::WithRail,
                });
            }
        }
        // Existing leading entries follow `status_lead`: insert them in order
        // ahead of pane entries, then put `status_lead` at index 0.
        if !graph_on_canvas {
            if let Some(address) = grid_cursor_status_entry(&self.charts.doc) {
                entries.insert(0, address);
            }
        }
        if !graph_on_canvas {
            if let Some(foot) = grid_foot_status_entry(&self.charts.doc) {
                entries.insert(0, foot);
            }
        }
        if let Some(operation) = self.operation_status_entry() {
            entries.insert(0, operation);
        }
        if !graph_on_canvas {
            if let Some(shown) = version_shown_status_entry(&self.charts.doc) {
                entries.insert(0, shown);
            }
        }
        let lead = self.status_lead();
        if !lead.is_empty() {
            entries.insert(
                0,
                StatusEntry {
                    id: STATUS_LEAD_ID,
                    side: StatusSide::Leading,
                    text: lead,
                    tone: Tone::Neutral,
                    hide: HideAffordance::WithRail,
                },
            );
        }
        if let Some(count) = count_entry {
            entries.insert(0, count);
        }
        // The right end: the run's status, then where the keys are listed, against the
        // window's edge.
        if let Some(run) = self.run_status_entry() {
            entries.push(run);
        }
        // The band names the key where `question_mark_opens_the_keys_sheet` says it acts.
        if self.question_mark_opens_the_keys_sheet(ui.ctx()) {
            entries.push(StatusEntry {
                id: KEYS_HINT_STATUS_ID,
                side: StatusSide::Trailing,
                text: KEYS_HINT.to_string(),
                tone: Tone::Neutral,
                hide: HideAffordance::WithRail,
            });
        }

        let now = self.now();
        if self.teaching.as_ref().is_some_and(|t| now >= t.until) {
            self.teaching = None;
        }
        let teaching = self.teaching.as_ref().map(|t| {
            ui.ctx()
                .request_repaint_after(t.until.saturating_duration_since(now));
            (t.command.as_str(), t.keystroke.as_str())
        });
        let centre = if let Some((command, keystroke)) = teaching {
            chrome::StatusCentre::Teaching { command, keystroke }
        } else if graph_on_canvas {
            chrome::StatusCentre::Grammar(graph_grammar_line(&self.protocol.doc.model))
        } else {
            chrome::StatusCentre::None
        };

        if self.charts.doc.take_editor_saved() {
            chrome::reset_status_transient(ui.ctx(), "editor-saved");
            self.protocol.doc.tests.reload_file();
        }

        let mut band_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        band_ui.shrink_clip_rect(inner_rect);
        self.rail = chrome::status_band(&mut band_ui, &entries, centre, mode);
        self.rail.rect = Some(outer_rect);
        for verb in self.rail.dismissed.clone() {
            requests.push(Request::VerbByPointer(verb));
        }
    }

    /// Copy any pending graph yank request to the clipboard and, when the graph
    /// holds the canvas, show it as a fresh transient notice in the status band.
    pub(super) fn take_graph_yank(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if let Some(addr) = self.protocol.doc.model.take_yank_request() {
            ctx.copy_text(addr.clone());
            if graph_on_canvas {
                self.graph_yank = Some(addr);
                chrome::reset_status_transient(ctx, GRAPH_YANK_STATUS_ID);
            }
        }
    }

    /// What the status rail drew last frame, read-only — the test hook.
    #[must_use]
    pub fn rail(&self) -> &chrome::StatusDrawn {
        &self.rail
    }
}

#[cfg(test)]
mod tests {
    use brightfield_protocol::layout::Flow;

    use crate::design::Mode;
    use crate::protocol::{load_protocol_offline, NodeView};

    use super::super::{Boot, CanvasHolds, MeridianApp};
    use super::composed_count_words;

    /// The idle line leads with the row count, comma-grouped, when the
    /// composed document carries one — a document opened over a ghost/subset
    /// device (every generated dashboard is one; see
    /// `crate::pipeline::ghost_subset_marks`) with nobody having brushed yet,
    /// so selected and total read the same.
    ///
    /// `1,234` rather than the card's own `16,640` because this is a fixture,
    /// not California Housing — the grouping is the property under test, and
    /// four digits already needs one comma.
    #[test]
    fn the_idle_line_leads_with_the_row_count_when_the_document_has_one() {
        let spec = r#"
params:
  sel:
    select: intersect
data:
  t:
    query: "SELECT i AS x FROM range(1234) t(i)"
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: x }
    y: { count: }
  - mark: rectY
    data: { from: t, filterBy: $sel }
    x: { bin: x }
    y: { count: }
"#;
        let composed = crate::pipeline::compose_spec_str(spec, None).expect("compose");
        let text = composed_count_words(&composed).expect("a loaded chart always says a count");
        assert_eq!(
            text, "1,234 rows",
            "the row count leads, comma-grouped, when the document carries one"
        );
    }

    /// The row count is absent, not zero and not guessed, for a document
    /// whose marks carry no `filterBy:` at all — the count falls back to the
    /// mark count, so a hand-authored single-layer plot still reports a figure.
    #[test]
    fn the_idle_line_keeps_its_old_wording_with_no_ghost_subset_device() {
        let spec = r#"
data:
  t:
    - { x: 1, y: 1 }
    - { x: 2, y: 2 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let composed = crate::pipeline::compose_spec_str(spec, None).expect("compose");
        assert!(
            composed.rows.is_none(),
            "no filterBy: mark anywhere in this spec"
        );
        let text = composed_count_words(&composed).expect("a loaded chart always says a count");
        assert_eq!(text, "1 mark");
    }

    #[test]
    fn a_grid_view_of_another_table_does_not_repeat_a_charts_selected_column() {
        let spec = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/protocol/edgar_gleif/arcform.yaml");
        let inputs = load_protocol_offline(spec.to_str().expect("utf-8 path"))
            .expect("load offline protocol");
        let composed = crate::pipeline::compose_spec(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/dashboard.yaml")
                .to_str()
                .expect("utf-8 path"),
        )
        .expect("compose");
        let mut boot = Boot::protocol(inputs, Flow::Vertical, None);
        boot.composed = composed;
        let mut app = MeridianApp::headless(boot, Mode::Light);

        // Mirror a chart column selection into the protocol outline, then point
        // the canvas at a Grid view of a different table node with no grid cursor.
        app.charts.doc.select_column("x");
        app.protocol.doc.model.set_selected_column(Some("x"));
        let other = app
            .protocol
            .doc
            .model
            .selected()
            .expect("protocol selects a node")
            .clone();
        assert_ne!(app.protocol.doc.model.table(), Some(&other));
        app.canvas_holds = CanvasHolds::View {
            node: other,
            view: NodeView::Grid,
        };

        let lead = app.status_lead();
        assert!(
            !lead.contains("column x"),
            "a Grid view of a table other than the chart's must not carry the chart's selected column; got {lead:?}"
        );
    }

    #[test]
    fn the_graph_lead_does_not_repeat_a_charts_selected_column_on_another_node() {
        let spec = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/protocol/edgar_gleif/arcform.yaml");
        let inputs = load_protocol_offline(spec.to_str().expect("utf-8 path"))
            .expect("load offline protocol");
        let composed = crate::pipeline::compose_spec(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/dashboard.yaml")
                .to_str()
                .expect("utf-8 path"),
        )
        .expect("compose");
        let mut boot = Boot::protocol(inputs, Flow::Vertical, None);
        boot.composed = composed;
        let mut app = MeridianApp::headless(boot, Mode::Light);

        app.charts.doc.select_column("x");
        app.protocol.doc.model.set_selected_column(Some("x"));
        app.canvas_holds = CanvasHolds::Graph;
        assert_ne!(
            app.protocol.doc.model.selected(),
            app.protocol.doc.model.table()
        );

        let lead = app.status_lead();
        assert!(
            !lead.contains("column x"),
            "on the graph, a non-table node must not carry the chart's selected column; got {lead:?}"
        );
    }

    #[test]
    fn animated_selected_rows_never_exceeds_total_above_f32_exact_integer_range() {
        // 16_777_219u64 rounds upward to 16_777_220.0 in f32; clamping in u64
        // space guarantees displayed selected rows never exceed total.
        let total: u64 = 16_777_219;
        let ctx = egui::Context::default();
        meridian_egui::set_motion_settings(
            &ctx,
            meridian_egui::MotionSettings {
                reduced_motion: false,
            },
        );
        let step = |time: f64, selected: u64| -> u64 {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut out = 0;
            let _ = ctx.run_ui(input, |ui| {
                out = super::animated_selected_rows(
                    ui.ctx(),
                    1,
                    crate::pipeline::RowCount { selected, total },
                );
            });
            out
        };
        assert_eq!(step(0.0, 10_000_000), 10_000_000);
        for t in [0.05, 0.10, 0.20, 0.30, 0.319, 0.40] {
            let displayed = step(t, total);
            assert!(
                displayed <= total,
                "at t={t}, displayed count {displayed} exceeded total {total}"
            );
        }
        assert_eq!(step(0.50, total), total);
    }
}
