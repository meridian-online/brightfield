//! The Protocol view's bottom-dock console panes: the Steps sheet, the run
//! log, the Problems list, and the Tests view.

use brightfield_keys::BindingContext;
use brightfield_protocol::checks::CheckOutcome;
use brightfield_protocol::contract_graph::SeamStatus;
use brightfield_workbench::{chrome, EmptyState, Item, ItemCtx, ItemId, Subject, Tone};
use meridian_design::{semantic, spacing};
use meridian_egui::{button, Button};

use super::inspector_pane::check_rows_ui;
use super::run_state::{
    not_run_headline, run_header, status_colour, status_word, NO_PROBLEMS, NO_RECORD,
};
use super::{
    mono_font, ui_font, ProtocolDoc, ICON_LOG, ICON_QUALITY, ICON_STEPS, ICON_TESTS, LOG, QUALITY,
    STEPS, TESTS,
};
use crate::protocol_tests::{DeclaredTests, TestOutcome, TESTS_FILENAME};

/// The S steps sheet: the flat run-ordered step list as a grid.
pub(super) struct StepsPane;

impl Item<ProtocolDoc> for StepsPane {
    fn item_id(&self) -> ItemId {
        STEPS
    }

    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        doc.model.sheet().is_empty().then(|| {
            EmptyState::new(
                ICON_STEPS,
                "No steps yet",
                "This protocol runs nothing. A manifest with op: or sql: steps \
                 fills this list in run order.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Steps", ICON_STEPS, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        // The one Meridian table chrome (`crate::data_grid`): sticky header,
        // the dense row rung, the cursor row under the one selection wash,
        // and the order column right-aligned in the tabular-numeral scope.
        // This retires the bespoke `egui::Grid` render that stood here — and
        // with it the mono-font order column, which was alignment-by-font,
        // the thing the density guideline forbids. The sheet CORE — rows,
        // cursor, ordering — stays in `brightfield_protocol::sheet`,
        // untouched; this pane is only its projection.
        let sheet = doc.model.sheet();
        let mut source = crate::data_grid::StepSheetRows::new(sheet.rows(), sheet.cursor());
        let drawn = crate::data_grid::show_table(
            ui,
            "proto-steps-grid",
            cx.mode,
            &mut source,
            crate::data_grid::ColumnWidths::Declared,
            // The plain header: this sheet's columns are a fixed vocabulary of
            // step metadata rather than a table's own, and no profile stands
            // behind them for a band to draw.
            crate::data_grid::HeaderStyle::Plain,
        );
        // A click on a row puts the cursor on it and picks that step, matching
        // `j`/`k` navigation on the Steps sheet and a click on a step row in the
        // List spine. Each row is sensed over the part of its own rect that its
        // clip leaves in view, so a row scrolled under the header takes no click
        // (`a_click_on_a_row_of_the_steps_sheet_moves_its_cursor_and_opens_the_steps_sql`).
        let clicked = drawn.row_cells.iter().find_map(|&(row, rect, clip)| {
            let shown = rect.intersect(clip);
            if !shown.is_positive() {
                return None;
            }
            let sense = ui.interact(
                shown,
                ui.id().with(("proto-steps-row", row)),
                egui::Sense::click(),
            );
            sense.clicked().then_some(row)
        });
        if let Some(at) = clicked.and_then(|row| usize::try_from(row).ok()) {
            if let Some(step) = doc.model.select_sheet_row(at) {
                doc.step_pick = Some(step);
            }
            cx.request_repaint();
        }
    }
}

/// The console's Run log pane: the log of the last run.
///
/// A unit struct for [`StepsPane`]'s reason — it holds no view-local state.
///
/// **Three states, from two sources.** With no run and no log it draws its
/// empty state — see [`Self::empty_state`]. With a run it heads with that
/// run's id and outcome, the line [`QualityPane`] heads with too. And under
/// the header it draws what the run printed, when the run was taken in this
/// window: `arc` writes no log file, so [`super::ProtocolModel::run_log`] is carried
/// back from the child the ledger strip's Run control started (see
/// [`crate::run`]), and a document opened from a record draws the header
/// alone. A failed step's error text reaches the reader here.
pub(super) struct LogPane;

impl Item<ProtocolDoc> for LogPane {
    fn item_id(&self) -> ItemId {
        LOG
    }

    /// The not-run empty state, shown while [`super::ProtocolModel::run`] is `None`
    /// and no run taken in this window left a log.
    ///
    /// The second half is for a run that ended before `arc` wrote a record —
    /// a manifest it refused, a runner that would not start. There is still no
    /// run to head the pane with, but there is text saying why, and an empty
    /// state over it would hide the one answer the reader has.
    ///
    /// The headline is [`super::NOT_RUN`] with its first letter raised, so the word
    /// the strip reads and the word this pane heads with cannot drift apart
    /// — `clicking_log_on_the_strip_opens_the_rail_on_the_not_run_empty_state`
    /// reads both off one frame.
    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        (doc.model.run().is_none()
            && doc.model.run_log().is_none()
            && doc.model.step_lines().is_empty())
        .then(|| {
            if let Some(chart) = &doc.bare_chart {
                return chart.console(ICON_LOG, "the log of its last run appears here");
            }
            EmptyState::new(
                ICON_LOG,
                not_run_headline(),
                "The last run's log appears here once the Protocol runs.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Run log", ICON_LOG, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        let sem = semantic(cx.mode.is_dark());
        if doc.model.has_live_step_lines() {
            ui.label(
                egui::RichText::new(status_word(SeamStatus::Running))
                    .font(ui_font())
                    .color(chrome::colour(sem.text.muted)),
            );
        } else {
            run_header(ui, &doc.model, cx.mode);
            if let Some(params) = doc.model.run_params_line() {
                ui.label(
                    egui::RichText::new(params)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.secondary)),
                );
            }
        }
        let lines = doc.model.step_lines();
        let log = doc
            .model
            .run_log()
            .map(str::trim_end)
            .filter(|text| !text.is_empty());
        if !lines.is_empty() || log.is_some() {
            egui::ScrollArea::vertical()
                .id_salt("run-log")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for line in lines {
                        ui.label(
                            egui::RichText::new(line)
                                .font(mono_font())
                                .color(chrome::colour(sem.text.secondary)),
                        );
                    }
                    if let Some(log) = log {
                        ui.label(
                            egui::RichText::new(log)
                                .font(mono_font())
                                .color(chrome::colour(sem.text.secondary)),
                        );
                    }
                });
        }
    }
}

/// The console's Problems pane: each step the last run failed, with what the
/// run record says of it.
///
/// [`LogPane`]'s twin, and separate from it: a log is the run's narration and
/// its problems are what went wrong, and a reader looking for one is not
/// looking for the other. Its id is the Quality pane's it was, so a layout
/// that names that pane still loads.
pub(super) struct QualityPane;

impl Item<ProtocolDoc> for QualityPane {
    fn item_id(&self) -> ItemId {
        QUALITY
    }

    /// [`LogPane::empty_state`]'s twin, over the same predicate: with no run
    /// and no log it shows the not-run state, and a run that left a log and
    /// no record is one the body says so of.
    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        (doc.model.run().is_none() && doc.model.run_log().is_none()).then(|| {
            if let Some(chart) = &doc.bare_chart {
                return chart.console(
                    ICON_QUALITY,
                    "each step its last run failed appears here, with why",
                );
            }
            EmptyState::new(
                ICON_QUALITY,
                not_run_headline(),
                "Each step the last run failed appears here, with why, once the \
                 Protocol runs.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Problems", ICON_QUALITY, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        run_header(ui, &doc.model, cx.mode);
        let sem = semantic(cx.mode.is_dark());
        let problems = doc.model.problems();
        if problems.is_empty() {
            let said = if doc.model.last_run_unrecorded() {
                NO_RECORD
            } else {
                NO_PROBLEMS
            };
            ui.label(
                egui::RichText::new(said)
                    .font(ui_font())
                    .color(chrome::colour(sem.text.secondary)),
            );
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("run-problems")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for problem in &problems {
                    let warned = problem
                        .check
                        .as_ref()
                        .is_some_and(|c| CheckOutcome::of(c) == CheckOutcome::Warned);
                    ui.label(
                        egui::RichText::new(&problem.step)
                            .font(ui_font())
                            .color(if warned {
                                chrome::tone_colour(Tone::Warning, cx.mode)
                            } else {
                                status_colour(SeamStatus::Failed, cx.mode)
                            }),
                    );
                    ui.label(
                        egui::RichText::new(&problem.message)
                            .font(mono_font())
                            .color(chrome::colour(sem.text.secondary)),
                    );
                    if let Some(check) = &problem.check {
                        check_rows_ui(ui, check, cx.mode);
                    }
                    ui.add_space(spacing::SPACE_4);
                }
            });
    }
}

/// Format a test's elapsed duration concisely (`120 ms` under 1 s, `1.2 s` at or above).
fn format_test_duration(seconds: f64) -> String {
    let clamped = seconds.max(0.0);
    if clamped < 1.0 {
        format!("{} ms", (clamped * 1000.0).round() as u64)
    } else {
        format!("{clamped:.1} s")
    }
}

/// The console's Tests pane: runs `arc test` for the open Protocol, lists each
/// test as passed or failed with the risk it guards and what happened, and
/// opens `tests.yaml` in the Editor tab for editing.
pub(super) struct TestsPane;

impl Item<ProtocolDoc> for TestsPane {
    fn item_id(&self) -> ItemId {
        TESTS
    }

    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        if let Some(chart) = &doc.bare_chart {
            return Some(chart.console(ICON_TESTS, "the Protocol's tests appear here"));
        }
        if doc.tests.dir.is_none()
            && doc.model.protocol_dir().is_none()
            && doc.model.sheet().is_empty()
            && !doc.tests.has_run
            && !doc.tests.running
        {
            return Some(EmptyState::new(
                ICON_TESTS,
                "No tests yet",
                "Save this Protocol to a folder and add a tests.yaml file beside arcform.yaml \
                 to run tests here.",
            ));
        }
        None
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Tests", ICON_TESTS, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        let sem = semantic(cx.mode.is_dark());
        let rows = doc.tests.rows();
        let (passed, failed, not_run) = doc.tests.counts();
        let can_run = doc.tests.run_availability.is_ok();
        let run_reason = doc.tests.run_availability.as_ref().err().cloned();
        let has_file = doc.tests.declared.file_exists();
        let running = doc.tests.running;

        ui.spacing_mut().item_spacing.y = 2.0;

        // Top action strip: Run tests, Edit tests.yaml, and concise status summary.
        let mut ask_run: Option<Option<String>> = None;
        let mut ask_edit = false;
        ui.horizontal_wrapped(|ui| {
            let run_label = if running {
                "Running tests\u{2026}"
            } else {
                "Run tests"
            };
            let mut run_btn = Button::new(run_label).dense();
            if let Some(reason) = &run_reason {
                run_btn = run_btn.unavailable(reason);
            }
            let run_resp = button(ui, run_btn);
            if run_resp.clicked && can_run {
                ask_run = Some(None);
            }

            if has_file {
                let edit_resp = button(ui, Button::new("Edit tests.yaml").dense());
                if edit_resp.clicked {
                    ask_edit = true;
                }
            }

            ui.add_space(spacing::SPACE_4);
            if running {
                ui.label(
                    egui::RichText::new("Running tests\u{2026}")
                        .font(ui_font())
                        .color(chrome::colour(sem.text.muted)),
                );
            } else if doc.tests.has_run && (passed > 0 || failed > 0) {
                let summary = if failed == 0 {
                    format!(
                        "{passed} {} passed",
                        if passed == 1 { "test" } else { "tests" }
                    )
                } else {
                    format!("{passed} passed, {failed} failed")
                };
                let colour = if failed == 0 {
                    status_colour(SeamStatus::Ok, cx.mode)
                } else {
                    status_colour(SeamStatus::Failed, cx.mode)
                };
                ui.label(egui::RichText::new(summary).font(ui_font()).color(colour));
            } else if not_run > 0 {
                let summary = format!(
                    "{not_run} {} \u{00b7} not run",
                    if not_run == 1 { "test" } else { "tests" }
                );
                ui.label(
                    egui::RichText::new(summary)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.muted)),
                );
            }
        });

        ui.add_space(spacing::SPACE_2);

        let has_error_text = matches!(doc.tests.declared, DeclaredTests::Invalid(_))
            || doc.tests.last_error.is_some();
        if !has_file && rows.is_empty() && !has_error_text {
            ui.label(
                egui::RichText::new(format!(
                    "No {TESTS_FILENAME} in this Protocol folder yet. Add {TESTS_FILENAME} \
                     beside arcform.yaml to define tests and edit them in the Editor tab."
                ))
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
            );
        } else if rows.is_empty() && !has_error_text {
            ui.label(
                egui::RichText::new(format!(
                    "{TESTS_FILENAME} has no tests yet. Open it in the Editor tab to add one."
                ))
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
            );
        } else {
            egui::ScrollArea::vertical()
                .id_salt("protocol-tests-list")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let DeclaredTests::Invalid(err) = &doc.tests.declared {
                        ui.label(
                            egui::RichText::new(err)
                                .font(mono_font())
                                .color(status_colour(SeamStatus::Failed, cx.mode)),
                        );
                        ui.add_space(spacing::SPACE_4);
                    }

                    if let Some(err) = &doc.tests.last_error {
                        ui.label(
                            egui::RichText::new(err)
                                .font(mono_font())
                                .color(status_colour(SeamStatus::Failed, cx.mode)),
                        );
                        ui.add_space(spacing::SPACE_4);
                    }

                    for row in &rows {
                        let (badge, colour) = match &row.outcome {
                            TestOutcome::Passed => {
                                ("Passed", status_colour(SeamStatus::Ok, cx.mode))
                            }
                            TestOutcome::Failed { .. } => {
                                ("Failed", status_colour(SeamStatus::Failed, cx.mode))
                            }
                            TestOutcome::NotRun => ("Not run", chrome::colour(sem.text.muted)),
                        };

                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(badge).font(ui_font()).color(colour));
                            ui.label(
                                egui::RichText::new(&row.name)
                                    .font(ui_font())
                                    .color(chrome::colour(sem.text.primary)),
                            );
                            if let Some(secs) = row.seconds {
                                ui.label(
                                    egui::RichText::new(format_test_duration(secs))
                                        .font(ui_font())
                                        .color(chrome::colour(sem.text.muted)),
                                );
                            }
                            let mut one_btn = Button::new("Run").dense();
                            if let Some(reason) = &run_reason {
                                one_btn = one_btn.unavailable(reason);
                            }
                            let one = button(ui, one_btn);
                            if one.clicked && can_run {
                                ask_run = Some(Some(row.name.clone()));
                            }
                        });

                        if !row.risk.is_empty() {
                            ui.label(
                                egui::RichText::new(format!("Risk: {}", row.risk))
                                    .font(ui_font())
                                    .color(chrome::colour(sem.text.secondary)),
                            );
                        }

                        if let TestOutcome::Failed { what } = &row.outcome {
                            if !what.trim().is_empty() {
                                ui.label(
                                    egui::RichText::new(what)
                                        .font(mono_font())
                                        .color(chrome::colour(sem.text.secondary)),
                                );
                            }
                        }

                        ui.add_space(spacing::SPACE_2);
                    }
                });
        }

        if let Some(only) = ask_run {
            doc.ask_run_tests(only);
            cx.request_repaint();
        }
        if ask_edit {
            doc.ask_edit_tests();
            cx.request_repaint();
        }
    }
}
