//! The inspector rail's Step section: node facts, run state, operator step
//! values, and table checks and measures.

use std::path::{Path, PathBuf};

use brightfield_engine::{plain_condition, Comparison, PlainCondition, PlainOrder};
use brightfield_keys::BindingContext;
use brightfield_protocol::checks::CheckOutcome;
use brightfield_protocol::contract::{CheckSection, SkipReason};
use brightfield_protocol::contract_graph::SeamStatus;
use brightfield_protocol::graph::{AssetId, AssetKind};
use brightfield_protocol::panel::{InspectorFacts, StepFacts};
use brightfield_workbench::subject::RunState;
use brightfield_workbench::{chrome, EmptyState, Item, ItemCtx, ItemId, Subject, Tone};
use meridian_design::semantic::ColumnKind;
use meridian_design::{semantic, spacing, typography};

use crate::column_mark::{ColumnMark, MarkPaint, MarkShape};
use crate::design::Mode;
use crate::generated::KnownOperation;

use super::run_state::{
    check_message, human_bytes, run_state_recorded, step_status_gloss, step_status_word,
};
use super::spine::counted;
use super::{mono_font, ui_font, ProtocolDoc, StepValuesView, ICON_INSPECTOR, INSPECTOR};

/// Button label revealing a written local file or folder in the system file browser.
#[cfg(target_os = "macos")]
pub const REVEAL_IN_FINDER: &str = "Reveal in Finder";

/// Button label revealing a written local file or folder in the system file browser.
#[cfg(not(target_os = "macos"))]
pub const REVEAL_IN_FINDER: &str = "Reveal folder";

/// Button label copying a remote sink's written URI to the clipboard.
pub const COPY_URI: &str = "Copy URI";

/// What a file-writing sink step wrote on its last fresh or up-to-date run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SinkOutputTarget {
    /// A single local file on disk.
    File {
        /// Destination as declared in the step (relative to the Protocol folder, or absolute).
        destination: String,
        /// Resolved path on disk used by **Reveal in Finder**.
        full_path: PathBuf,
        /// Exact byte size written, from the run record or filesystem metadata.
        bytes: Option<u64>,
    },
    /// A local directory tree on disk (for example a partitioned `COPY ... TO` export).
    Directory {
        /// Destination as declared in the step.
        destination: String,
        /// Resolved directory path on disk used by **Reveal in Finder**.
        full_path: PathBuf,
        /// Number of regular files written inside the directory tree, or `None`
        /// if the directory (or a subdirectory) could not be read on disk.
        file_count: Option<usize>,
        /// Total bytes across the directory tree, when measured.
        bytes: Option<u64>,
    },
    /// A remote object-store or web URI (`s3://`, `r2://`, `gcs://`, `az://`, ...).
    Remote {
        /// Full URI written on Run, copied by **Copy URI**.
        uri: String,
    },
}

/// Post-Run output summary shown in the Inspector's Step section for a fresh or
/// up-to-date file-writing sink step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SinkOutputSummary {
    /// Name of the step that wrote the output.
    pub step: String,
    /// Written destination, measurements, and platform action target.
    pub target: SinkOutputTarget,
}

/// Count regular files inside `dir` recursively without following symlinks,
/// also summing their byte lengths. Returns `None` if `dir` or any traversed
/// subdirectory cannot be read on disk so missing or unreadable folders fail
/// closed instead of reporting zero files.
pub(crate) fn measure_directory_tree(dir: &Path) -> Option<(usize, Option<u64>)> {
    let mut stack = vec![dir.to_path_buf()];
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut saw_any = false;
    while let Some(current) = stack.pop() {
        let entries = std::fs::read_dir(&current).ok()?;
        for entry in entries {
            let entry = entry.ok()?;
            let ft = entry.file_type().ok()?;
            if ft.is_dir() {
                stack.push(entry.path());
            } else if ft.is_file() {
                files += 1;
                saw_any = true;
                if let Ok(meta) = entry.metadata() {
                    bytes = bytes.saturating_add(meta.len());
                }
            }
        }
    }
    Some((files, saw_any.then_some(bytes)))
}

/// The inspector rail: the selected asset's detail, each field with a
/// plain-language explainer.
pub(super) struct InspectorPane;

impl Item<ProtocolDoc> for InspectorPane {
    fn item_id(&self) -> ItemId {
        INSPECTOR
    }

    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        (!doc.model.has_selection(doc.canvas_holds.node())).then(|| {
            EmptyState::new(
                ICON_INSPECTOR,
                "Nothing selected",
                // True whichever the canvas holds. A manifest Protocol's
                // canvas holds the graph, where a node is a real click
                // target; a data-file Protocol's canvas holds a view of the
                // one table (dashboard or grid), which has no node on it at
                // all — an "or" rather than a "click both" leaves the second
                // reader with one fewer option rather than a false one.
                // Neither names "the outline", since this rail's own strip
                // reads "Protocol".
                "Click a node in the canvas, or an asset or step row in the rail, to \
                 see its facts here.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        // "Operator", not "Inspector": this pane is the body of the one
        // inspector's Step section, and the rail itself is "Inspector". What
        // this one shows is the selected operator — its address, what
        // produced it, its status.
        Subject::new("Operator", ICON_INSPECTOR, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        let mode = cx.mode;
        // Drawn straight into the inspector's Step section, whose own scroll
        // area scrolls it and keeps its bar clear of the rows' ends.
        let mut asset_facts_present = false;
        let mut jump_to: Option<AssetId> = None;
        let mut sink_action: Option<SinkOutputAction> = None;
        let mut condition_edit: Option<ConditionEdit> = None;
        let mut clause_drawn = false;
        let sink_output = doc.sink_output.clone();
        let model_summary = doc.model_summary.clone();
        if let Some(super::Pick::Step(step)) = doc.model.pick() {
            if let Some(step_facts) = doc.model.step_facts(step) {
                let extras = StepExtras {
                    values: doc.step_values.as_ref(),
                    sink_output: sink_output.as_ref(),
                    stale_state: doc.model.step_stale_state(step),
                    took_ms: doc.model.step_duration_ms(step),
                    clause: doc.filter_condition.as_ref(),
                };
                let answer = step_inspector_body(ui, &step_facts, extras, mode);
                model_summary_ui(ui, model_summary.as_ref(), mode);
                clause_drawn = doc
                    .filter_condition
                    .as_ref()
                    .is_some_and(|clause| clause.step == step_facts.step);
                jump_to = answer.jump;
                sink_action = answer.sink;
                condition_edit = answer.edit;
            } else {
                let sem = semantic(mode.is_dark());
                ui.label(
                    egui::RichText::new(step)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.primary)),
                );
            }
        } else {
            let facts = doc.model.inspector(doc.canvas_holds.node());
            asset_facts_present = facts.present;
            // The graph's keys are fed while the graph is on the canvas and no
            // overlay is open. With an overlay open this clause is still drawn
            // while the key goes to the overlay, so the hint does not come and
            // go with a sheet. `CanvasHolds::Graph` is the latched form of the
            // graph-on-canvas condition. `MeridianApp::draw` reconciles the latch
            // at the head of a frame and then mirrors it onto this document, and
            // the mirror is the assignment beside that call rather than something
            // `reconcile_canvas_holds` does — that method writes the window's own
            // field. `a_windows_latched_canvas_agrees_with_the_derived_answer`
            // pins the latch against the derived answer on a manifest window and on
            // a data-file window.
            let key_grammar_fed = matches!(doc.canvas_holds, crate::window::CanvasHolds::Graph);
            if facts.present {
                let step_values = doc.step_values.as_ref();
                let stale_state = doc.model.node_stale_state(&facts.address);
                sink_action = inspector_body(
                    ui,
                    &facts,
                    step_values,
                    sink_output.as_ref(),
                    mode,
                    key_grammar_fed,
                    stale_state,
                );
                model_summary_ui(ui, model_summary.as_ref(), mode);
            }
        }
        if let Some(id) = jump_to {
            doc.ask_asset_jump(&id);
            cx.request_repaint();
        }
        match sink_action {
            Some(SinkOutputAction::Reveal(path)) => {
                doc.ask_reveal_output(&path);
                cx.request_repaint();
            }
            Some(SinkOutputAction::CopyUri(uri)) => {
                doc.ask_copy_uri(&uri);
                cx.request_repaint();
            }
            None => {}
        }
        if let Some(step) = doc
            .model
            .inspected_step(doc.canvas_holds.node())
            .map(str::to_owned)
        {
            doc.draw_loss(ui, &step, mode);
        }
        // A saved operator step is edited in place from under its values, the
        // same schema form that made it opening over what the manifest holds.
        let editable = doc
            .model
            .inspected_operator_step(doc.canvas_holds.node())
            .filter(|step| doc.model.is_saved_operator_step(step))
            .or_else(|| {
                // So is a saved step that writes a file, in its operation's form.
                doc.model
                    .inspected_step(doc.canvas_holds.node())
                    .filter(|step| doc.editable_sinks.contains(*step))
            })
            .map(str::to_owned);
        if let Some(step) = editable {
            if edit_step_ui(ui, doc.edit_step_refusal.as_deref(), mode) {
                doc.ask_edit_step(&step);
                cx.request_repaint();
            }
        }
        // A table's section shows the condition of the step that makes it
        // under the table's own facts.
        if !clause_drawn {
            if let Some(condition) = &doc.filter_condition {
                condition_edit = condition_ui(ui, condition, mode);
            }
        }
        if let Some(edit) = condition_edit {
            doc.condition_edit = Some(edit);
            cx.request_repaint();
        }
        if let Some(view) = &doc.step_settings {
            let refusal = doc.edit_step_refusal.as_deref();
            if crate::step_settings::draw_view(ui, view, refusal, mode) {
                let step = view.step.clone();
                doc.ask_step_settings(&step);
                cx.request_repaint();
            }
        }
        if asset_facts_present {
            let facts = doc.model.inspector(doc.canvas_holds.node());
            let checks = doc.model.checks_on(&facts.address);
            let measures = doc.model.measures_on(&facts.address);
            checks_and_measures_ui(ui, &checks, &measures, mode);
        }
    }
}

/// The heading over the checks that read the picked table.
pub const CHECKS_LABEL: &str = "Checks";

/// The heading over the picked table's measures.
pub const MEASURES_LABEL: &str = "Measures";

/// Under the Step section's facts: each check that reads the table with how
/// it fared, its risk line and any failing rows, then each measure of the
/// table with its value and how it moved since the comparison run. Draws
/// nothing for a table the last run neither checked nor measured.
fn checks_and_measures_ui(
    ui: &mut egui::Ui,
    checks: &[CheckSection],
    measures: &[brightfield_protocol::checks::MeasureMove],
    mode: Mode,
) {
    let sem = semantic(mode.is_dark());
    if !checks.is_empty() {
        section_label(ui, mode, CHECKS_LABEL);
        for check in checks {
            check_ui(ui, check, mode);
        }
    }
    if !measures.is_empty() {
        section_label(ui, mode, MEASURES_LABEL);
        for m in measures {
            ui.label(
                egui::RichText::new(&m.name)
                    .font(mono_font())
                    .color(chrome::colour(sem.text.secondary)),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(m.value_text())
                        .font(ui_font())
                        .color(chrome::colour(sem.text.primary)),
                );
                ui.label(
                    egui::RichText::new(m.change_text())
                        .font(ui_font())
                        .color(chrome::colour(sem.text.secondary)),
                );
            });
        }
    }
}

/// A muted heading over a part of the Step section that takes its full width.
fn section_label(ui: &mut egui::Ui, mode: Mode, label: &str) {
    let sem = semantic(mode.is_dark());
    ui.add_space(spacing::SPACE_4);
    ui.label(
        egui::RichText::new(label)
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// One check: its name in the ink of how it fared, [`check_message`] under
/// it, and the rows the run recorded it returning in the grid's table.
fn check_ui(ui: &mut egui::Ui, check: &CheckSection, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let ink = match CheckOutcome::of(check) {
        CheckOutcome::Passed => chrome::tone_colour(Tone::Good, mode),
        CheckOutcome::Warned => chrome::tone_colour(Tone::Warning, mode),
        CheckOutcome::Failed | CheckOutcome::DidNotRun => chrome::tone_colour(Tone::Critical, mode),
    };
    ui.label(egui::RichText::new(&check.name).font(ui_font()).color(ink));
    ui.label(
        egui::RichText::new(check_message(check))
            .font(ui_font())
            .color(chrome::colour(sem.text.secondary)),
    );
    check_rows_ui(ui, check, mode);
    ui.add_space(spacing::SPACE_4);
}

/// The rows a flagged check's query returned, as the run recorded them, with
/// a line saying how many more it returned than the record keeps.
pub(super) fn check_rows_ui(ui: &mut egui::Ui, check: &CheckSection, mode: Mode) {
    if check.sample.is_empty() || check.sample_columns.is_empty() {
        return;
    }
    let sem = semantic(mode.is_dark());
    let mut source = crate::data_grid::SampleRows::new(&check.sample_columns, &check.sample);
    let _ =
        crate::data_grid::show_sample(ui, &format!("check-rows-{}", check.name), mode, &mut source);
    let kept = check.sample.len() as u64;
    if check.rows_returned > kept {
        ui.label(
            egui::RichText::new(format!(
                "First {} of {} rows, as the run recorded them.",
                crate::column_header::thousands(kept),
                crate::column_header::thousands(check.rows_returned)
            ))
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
        );
    }
}

/// The heading the Step section draws over a picked step's reason.
pub const REASON_LABEL: &str = "Why";

/// The heading the Step section draws over an asset's recorded content hash.
pub const CONTENT_HASH_LABEL: &str = "Content hash";

/// Why the last run's step failed.
pub(super) fn failure_ui(ui: &mut egui::Ui, message: &str, mode: Mode) {
    field(
        ui,
        mode,
        "Failed",
        message,
        "What stopped this step in the last run.",
        false,
    );
}

/// The Step section's button that opens a saved operator step's form to
/// change its `with:` and description in place.
pub const EDIT_STEP: &str = "Edit step";

/// **Edit step**, under a saved operator step's values: enabled where the
/// Protocol may be written, and otherwise drawn disabled with `refusal`, the
/// reason, under it. Answers whether it was clicked.
fn edit_step_ui(ui: &mut egui::Ui, refusal: Option<&str>, mode: Mode) -> bool {
    let sem = semantic(mode.is_dark());
    ui.add_space(spacing::SPACE_4);
    let clicked = ui
        .add_enabled(refusal.is_none(), egui::Button::new(EDIT_STEP))
        .on_hover_text("Change this step's settings and save them to the Protocol in place.")
        .clicked();
    if let Some(refusal) = refusal {
        ui.label(
            egui::RichText::new(refusal)
                .font(ui_font())
                .color(chrome::colour(sem.text.muted)),
        );
    }
    clicked
}

/// The heading over a saved filter's condition.
pub const CONDITION_LABEL: &str = "Condition";

/// The caption over the field holding a saved sort's order as SQL.
pub const ORDER_LABEL: &str = "Order";

/// The caption beside a saved filter's condition in plain words.
pub const KEEPS_LABEL: &str = "Keeps";

/// The caption beside a saved sort's order in plain words.
pub const SORTS_LABEL: &str = "Sorts by";

/// The condition field's button that puts the saved condition back.
pub const REVERT_CONDITION: &str = "Revert";

/// A filter's condition or a sort's order, as the parts plain words can say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlainClause {
    /// The rows a filter keeps.
    Keeps(PlainCondition),
    /// The way a sort puts them.
    Sorts(PlainOrder),
}

/// A column a condition or order can name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClauseColumn {
    /// Its name, kind and glyph.
    pub mark: ColumnMark,
    /// Its DuckDB type.
    pub storage: String,
}

/// A saved filter's condition or a saved sort's order, as the Step section
/// shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterCondition {
    /// The filter or sort step.
    pub step: String,
    /// Which of the two it is.
    pub operation: KnownOperation,
    /// Its condition or order as it stands, saved or not.
    pub text: String,
    /// [`Self::text`] in the parts plain words can say, or `None` where it holds
    /// more than they can.
    pub plain: Option<PlainClause>,
    /// The columns the step's rows have, empty until they have been read.
    pub columns: Vec<ClauseColumn>,
    /// Whether the step's SQL differs from its file.
    pub edited: bool,
    /// Whether the text reads as one condition, or one order.
    pub reads: bool,
    /// Why the step's SQL buffer is read-only (restricted, untrusted or
    /// read-only Protocol, model-written step, or step inside a block), or
    /// `None` when the condition may be edited here.
    pub refusal: Option<String>,
}

/// What the condition's words or field asked for on a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConditionEdit {
    /// The filter or sort step.
    pub step: String,
    /// The condition or order as SQL, or `None` to put the saved one back.
    pub text: Option<String>,
}

/// The condition field of the filter `step`, the same whichever way the step
/// came to be inspected, so typing goes on when the canvas moves to it.
#[must_use]
pub fn condition_field_id(step: &str) -> egui::Id {
    egui::Id::new(("filter-condition", step))
}

/// The field holding the value a filter `step`'s column is compared with.
#[must_use]
pub fn condition_value_id(step: &str) -> egui::Id {
    egui::Id::new(("filter-condition-value", step))
}

/// `comparison` in plain words.
#[must_use]
pub fn comparison_words(comparison: Comparison) -> &'static str {
    match comparison {
        Comparison::Is => "is",
        Comparison::IsNot => "is not",
        Comparison::AtLeast => "at least",
        Comparison::MoreThan => "more than",
        Comparison::AtMost => "at most",
        Comparison::LessThan => "less than",
    }
}

/// The two ways a column of `storage` sorts, in plain words: the way that is
/// not `descending`, then the way that is.
pub(crate) fn order_words(storage: Option<&str>) -> [&'static str; 2] {
    [(false, "lowest first"), (true, "highest first")].map(|(descending, plain)| {
        storage
            .and_then(|storage| crate::grid_foot::sort_direction_words(descending, storage))
            .unwrap_or(plain)
    })
}

/// **A saved filter's condition or a saved sort's order**, in words where
/// words can say all of it, and as SQL in a field where the step's SQL may be
/// written. An unsaved edit says how to save it and offers
/// [`REVERT_CONDITION`].
fn condition_ui(
    ui: &mut egui::Ui,
    condition: &FilterCondition,
    mode: Mode,
) -> Option<ConditionEdit> {
    let FilterCondition {
        step,
        operation,
        text,
        plain,
        columns,
        edited,
        reads,
        refusal,
    } = condition;
    let sorts = *operation == KnownOperation::SortRows;
    let label = if sorts { ORDER_LABEL } else { CONDITION_LABEL };
    let sem = semantic(mode.is_dark());
    let mut typed = None;
    if let Some(plain) = plain {
        let (label, explain) = if sorts {
            (SORTS_LABEL, "The column this step sorts by, and which way.")
        } else {
            (KEEPS_LABEL, "The step keeps the rows this is true for.")
        };
        typed = control_row(ui, mode, label, explain, |ui| {
            words_ui(ui, step, plain, columns, refusal.as_deref(), mode)
        });
    }
    if let Some(refusal) = refusal.as_deref() {
        field(ui, mode, label, text, refusal, true);
        ui.label(
            egui::RichText::new(refusal)
                .font(ui_font())
                .color(chrome::colour(sem.text.muted)),
        );
        return None;
    }
    let explain = if plain.is_some() {
        "The same thing as SQL. Change the words, this field or the step's SQL and the others follow."
    } else {
        "This is more than the words here can say, so it is shown as SQL."
    };
    let reverted = control_row(ui, mode, label, explain, |ui| {
        let mut as_sql = text.clone();
        let changed = egui::TextEdit::multiline(&mut as_sql)
            .id(condition_field_id(step))
            .font(mono_font())
            .text_color(chrome::colour(sem.text.primary))
            .desired_width(f32::INFINITY)
            .desired_rows(1)
            .show(ui)
            .response
            .changed();
        if changed {
            typed = Some(as_sql);
        }
        let said = if !reads {
            let what = if sorts { "order" } else { "filter condition" };
            Some((
                format!(
                    "This does not read as one {what}. Save makes the step a SQL step, or refuses text that is not finished."
                ),
                chrome::tone_colour(Tone::Warning, mode),
            ))
        } else if *edited {
            Some((
                format!(
                    "Not saved yet. {} saves it.",
                    crate::inspector::save_words()
                ),
                chrome::colour(sem.text.muted),
            ))
        } else {
            None
        };
        if let Some((said, ink)) = said {
            ui.label(egui::RichText::new(said).font(ui_font()).color(ink));
        }
        *edited && ui.button(REVERT_CONDITION).clicked()
    });
    (typed.is_some() || reverted).then(|| ConditionEdit {
        step: step.clone(),
        text: typed.filter(|_| !reverted),
    })
}

/// The words of `plain` as controls, or as text where `refusal` says the step
/// may not be changed. Answers the SQL an edit of them makes.
fn words_ui(
    ui: &mut egui::Ui,
    step: &str,
    plain: &PlainClause,
    columns: &[ClauseColumn],
    refusal: Option<&str>,
    mode: Mode,
) -> Option<String> {
    let name = match plain {
        PlainClause::Keeps(condition) => &condition.column,
        PlainClause::Sorts(order) => &order.column,
    };
    let held = columns
        .iter()
        .find(|column| column.mark.column.eq_ignore_ascii_case(name));
    let ways = order_words(held.map(|column| column.storage.as_str()));
    let second = match plain {
        PlainClause::Keeps(condition) => comparison_words(condition.comparison),
        PlainClause::Sorts(order) => ways[usize::from(order.descending)],
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(spacing::SPACE_1, spacing::SPACE_1);
        if let Some(refusal) = refusal {
            column_word(ui, name, held, mode, false).on_hover_text(refusal);
            let value = match plain {
                PlainClause::Keeps(condition) => format!("{second} {}", condition.value),
                PlainClause::Sorts(_) => second.to_owned(),
            };
            ui.label(egui::RichText::new(value).font(ui_font()))
                .on_hover_text(refusal);
            return None;
        }
        let mut next = None;
        // Until the step's columns are known there is nothing to choose from.
        let offers = !columns.is_empty();
        let word = column_word(ui, name, held, mode, offers);
        if offers {
            egui::Popup::menu(&word).show(|ui| {
                ui.set_width(WORD_MENU_WIDTH);
                egui::ScrollArea::vertical()
                    .max_height(COLUMN_MENU_HEIGHT)
                    .show(ui, |ui| {
                        for column in columns {
                            let picked = column.mark.column.eq_ignore_ascii_case(name);
                            if menu_row(ui, &column.mark.column, picked) {
                                next = Some(with_column(plain, column));
                            }
                        }
                    });
            });
        }
        let choice = meridian_egui::button(ui, meridian_egui::Button::new(second).dense());
        egui::Popup::menu(&choice.response).show(|ui| {
            ui.set_width(WORD_MENU_WIDTH);
            match plain {
                PlainClause::Keeps(condition) => {
                    for comparison in Comparison::ALL {
                        let picked = comparison == condition.comparison;
                        if menu_row(ui, comparison_words(comparison), picked) {
                            next = Some(PlainClause::Keeps(PlainCondition {
                                comparison,
                                ..condition.clone()
                            }));
                        }
                    }
                }
                PlainClause::Sorts(order) => {
                    for (descending, words) in [false, true].into_iter().zip(ways) {
                        if menu_row(ui, words, descending == order.descending) {
                            next = Some(PlainClause::Sorts(PlainOrder {
                                descending,
                                ..order.clone()
                            }));
                        }
                    }
                }
            }
        });
        if let PlainClause::Keeps(condition) = plain {
            if let Some(value) = value_field(ui, step, condition) {
                next = Some(PlainClause::Keeps(PlainCondition {
                    value,
                    ..condition.clone()
                }));
            }
        }
        next.map(|next| match next {
            PlainClause::Keeps(condition) => condition.sql(),
            PlainClause::Sorts(order) => order.sql(),
        })
    })
    .inner
}

/// How wide a menu of a condition's or order's words is.
const WORD_MENU_WIDTH: f32 = 180.0;

/// The tallest the menu of a condition's columns grows before it scrolls.
const COLUMN_MENU_HEIGHT: f32 = 280.0;

/// A row of a menu of words, closing it when picked.
fn menu_row(ui: &mut egui::Ui, words: &str, picked: bool) -> bool {
    let clicked = meridian_egui::menu_item(ui, meridian_egui::MenuItem::new(words).checked(picked))
        .response
        .clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// `plain` over `column` instead. A value moves between number and text with
/// the column it is compared with.
fn with_column(plain: &PlainClause, column: &ClauseColumn) -> PlainClause {
    let name = column.mark.column.clone();
    match plain {
        PlainClause::Keeps(condition) => {
            let number = condition.value.parse::<f64>().is_ok_and(f64::is_finite);
            PlainClause::Keeps(PlainCondition {
                column: name,
                text: !(number
                    && matches!(
                        crate::column_mark::kind_for_storage(Some(&column.storage)),
                        Some(ColumnKind::Number)
                    )),
                ..condition.clone()
            })
        }
        PlainClause::Sorts(order) => PlainClause::Sorts(PlainOrder {
            column: name,
            ..order.clone()
        }),
    }
}

/// The column's name in its kind's colour, with its glyph where it is known.
fn column_word(
    ui: &mut egui::Ui,
    name: &str,
    held: Option<&ClauseColumn>,
    mode: Mode,
    clickable: bool,
) -> egui::Response {
    let sense = if clickable {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let unread;
    let mark = match held {
        Some(column) => &column.mark,
        None => {
            unread = ColumnMark::from_storage(name, "");
            &unread
        }
    };
    let height = meridian_design::control::CHROME_SM;
    let icon = meridian_design::control::ICON_SM;
    let width = mark
        .natural_width(ui.painter(), &ui_font(), icon, MarkShape::Chip)
        .min(ui.available_width());
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), sense);
    let kind = if clickable {
        egui::WidgetType::Button
    } else {
        egui::WidgetType::Label
    };
    response.widget_info(|| egui::WidgetInfo::labeled(kind, true, name));
    mark.paint(
        ui.painter(),
        rect,
        &MarkPaint::new(ui_font(), icon, MarkShape::Chip, mode),
    );
    if response.has_focus() {
        meridian_egui::widgets::focus_ring_for(ui, &response);
    }
    if clickable {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Choose another column.")
    } else {
        response
    }
}

/// The field holding the value of `condition`, answering a new value once it
/// reads as one: a number half typed stays in the field and changes nothing.
fn value_field(ui: &mut egui::Ui, step: &str, condition: &PlainCondition) -> Option<String> {
    let id = condition_value_id(step);
    let draft = id.with("draft");
    let mut value = ui
        .data(|d| d.get_temp::<String>(draft))
        .filter(|_| ui.memory(|m| m.has_focus(id)))
        .unwrap_or_else(|| condition.value.clone());
    let room = ui.available_width();
    let width = if condition.text { 140.0 } else { 64.0 };
    let field = ui.add(
        egui::TextEdit::singleline(&mut value)
            .id(id)
            .font(ui_font())
            .desired_width(if room < width { f32::INFINITY } else { width }),
    );
    if !field.has_focus() {
        ui.data_mut(|d| d.remove_temp::<String>(draft));
    }
    if !field.changed() {
        return None;
    }
    ui.data_mut(|d| d.insert_temp(draft, value.clone()));
    let next = PlainCondition {
        value: value.trim().to_owned(),
        ..condition.clone()
    };
    let next = if condition.text {
        PlainCondition { value, ..next }
    } else {
        next
    };
    (plain_condition(&next.sql()).as_ref() == Some(&next)).then_some(next.value)
}

/// Muted line drawn in the Step section while `arc step describe` is in flight.
pub const ASKING_STEP_VALUES: &str = "Loading step details\u{2026}";

/// Action requested by clicking the post-Run button in [`sink_output_ui`].
enum SinkOutputAction {
    Reveal(PathBuf),
    CopyUri(String),
}

/// Render the compact post-Run output summary in the Step section header for
/// a fresh or up-to-date file-writing sink step: destination path or URI,
/// measured byte size (for files) or file count (for directories), and
/// **Reveal in Finder** (local) or **Copy URI** (remote).
fn sink_output_ui(
    ui: &mut egui::Ui,
    summary: &SinkOutputSummary,
    mode: Mode,
) -> Option<SinkOutputAction> {
    row(ui, mode, "Output", "", |ui| {
        sink_target_ui(ui, &summary.target, mode)
    })
}

/// Where a sink's output went, and its **Reveal in Finder** or **Copy URI**.
fn sink_target_ui(
    ui: &mut egui::Ui,
    target: &SinkOutputTarget,
    mode: Mode,
) -> Option<SinkOutputAction> {
    let sem = semantic(mode.is_dark());
    match target {
        SinkOutputTarget::File {
            destination,
            full_path,
            bytes,
        } => {
            ui.label(
                egui::RichText::new(destination)
                    .font(mono_font())
                    .color(chrome::colour(sem.text.primary)),
            );
            if let Some(b) = bytes {
                ui.label(
                    egui::RichText::new(human_bytes(*b))
                        .font(ui_font())
                        .color(chrome::colour(sem.text.secondary)),
                );
            }
            ui.add_space(spacing::SPACE_1);
            let clicked = ui
                .button(REVEAL_IN_FINDER)
                .on_hover_text(full_path.display().to_string())
                .clicked();
            clicked.then(|| SinkOutputAction::Reveal(full_path.clone()))
        }
        SinkOutputTarget::Directory {
            destination,
            full_path,
            file_count,
            bytes,
        } => {
            ui.label(
                egui::RichText::new(destination)
                    .font(mono_font())
                    .color(chrome::colour(sem.text.primary)),
            );
            let detail = match (*file_count, *bytes) {
                (Some(n), Some(b)) => format!("{} \u{b7} {}", counted(n, "file"), human_bytes(b)),
                (Some(n), None) => counted(n, "file"),
                (None, Some(b)) => format!("{} \u{b7} folder unavailable on disk", human_bytes(b)),
                (None, None) => "Folder unavailable on disk.".to_string(),
            };
            ui.label(
                egui::RichText::new(detail)
                    .font(ui_font())
                    .color(chrome::colour(sem.text.secondary)),
            );
            ui.add_space(spacing::SPACE_1);
            let clicked = ui
                .button(REVEAL_IN_FINDER)
                .on_hover_text(full_path.display().to_string())
                .clicked();
            clicked.then(|| SinkOutputAction::Reveal(full_path.clone()))
        }
        SinkOutputTarget::Remote { uri } => {
            ui.label(
                egui::RichText::new(uri)
                    .font(mono_font())
                    .color(chrome::colour(sem.text.primary)),
            );
            ui.add_space(spacing::SPACE_1);
            let clicked = ui
                .button(COPY_URI)
                .on_hover_text("Copy this remote address to the clipboard.")
                .clicked();
            clicked.then(|| SinkOutputAction::CopyUri(uri.clone()))
        }
    }
}

/// Render the selected asset's fields with explainers.
///
/// The asset's label used to be a `heading()` here — a second type size inside
/// a pane whose header band is already its name. It is the pane's content now,
/// at the one UI size, in primary ink.
///
/// `key_grammar_fed` is whether this window feeds the Protocol key grammar
/// this frame — see [`InspectorPane::ui`]. The Address field's explainer
/// names `y` when it is fed, and drops the clause when it is not: this pane
/// draws on a data-file window too, where no keystroke reaches the model,
/// and a hint for a key that does nothing is worse than no hint.
///
/// `stale_state` is the stale run-state verdict from
/// [`super::ProtocolModel::node_stale_state`] when an edit since the run has
/// made the producing step stale, which overrides the Status field's claim
/// that a skipped step is up to date and updates the `DATA` field from fresh
/// to stale.
fn inspector_body(
    ui: &mut egui::Ui,
    facts: &InspectorFacts,
    step_values: Option<&StepValuesView>,
    sink_output: Option<&SinkOutputSummary>,
    mode: Mode,
    key_grammar_fed: bool,
    stale_state: Option<RunState>,
) -> Option<SinkOutputAction> {
    let stale = stale_state.is_some();
    let sem = semantic(mode.is_dark());
    ui.label(
        egui::RichText::new(&facts.label)
            .font(ui_font())
            .color(chrome::colour(sem.text.primary)),
    );
    let (kind, meaning) = kind_gloss(facts.kind);
    ui.label(
        egui::RichText::new(kind)
            .font(ui_font())
            .color(chrome::colour(sem.text.secondary)),
    )
    .on_hover_text(meaning);
    // A file the Protocol only reads has no run to tell of.
    if facts.producing_step.is_some() {
        state_fields(
            ui,
            mode,
            (facts.status, facts.skip_reason, stale),
            stale_state.unwrap_or_else(|| run_state_recorded(facts.step_state, facts.skip_reason)),
            // A record that measured it can still leave its step's state out.
            if facts.row_count.is_some() || facts.bytes.is_some() || facts.content_hash.is_some() {
                None
            } else if facts.estimated_rows.is_some() || !facts.schema.is_empty() {
                Some(ESTIMATED_GLOSS)
            } else {
                Some(NOT_RUN_GLOSS)
            },
        );
    }

    let sink_action = sink_output.and_then(|summary| sink_output_ui(ui, summary, mode));

    field(
        ui,
        mode,
        "Address",
        &facts.address,
        if key_grammar_fed {
            "Unique address for this item. Press y to copy it."
        } else {
            "Unique address for this item."
        },
        true,
    );

    match &facts.producing_step {
        Some(step) => field(
            ui,
            mode,
            "Produced by",
            step,
            "The step that makes this.",
            false,
        ),
        None if facts.kind == AssetKind::Report => field(
            ui,
            mode,
            "Produced by",
            "bound report file",
            "Rendered from this Protocol's tables, measures, checks, and charts.",
            false,
        ),
        None => field(
            ui,
            mode,
            "Produced by",
            "external input",
            "Loaded from outside this Protocol. No step in the Protocol creates it.",
            false,
        ),
    }

    // Why the step is in the Protocol, in its author's words, beside the step
    // it is the reason for: what it does follows in the Transform below.
    if let Some(reason) = &facts.reason {
        field(
            ui,
            mode,
            REASON_LABEL,
            reason,
            "What this step is for in the Protocol, as its author wrote it.",
            false,
        );
    }

    if let Some(t) = &facts.transform {
        field(
            ui,
            mode,
            "Transform",
            t,
            "How that step makes it: its SQL file, or the operator it runs.",
            false,
        );
    }

    if let Some(command) = &facts.command {
        field(ui, mode, COMMAND_LABEL, command, COMMAND_GLOSS, true);
    }

    // Measured values exist after a real run (or from read-only DuckDB
    // DESCRIBE/EXPLAIN for an expanded CTE). Before one there are none to
    // draw, and the state at the head of this section has already said so.
    let cte_measured = facts.estimated_rows.is_some() || !facts.schema.is_empty();
    let measured = facts.row_count.is_some()
        || facts.bytes.is_some()
        || facts.content_hash.is_some()
        || facts.materialized.is_some()
        || cte_measured;
    if measured {
        if let Some(rc) = facts.row_count {
            field(
                ui,
                mode,
                "Rows",
                &rc.to_string(),
                "Row count measured on the last run.",
                false,
            );
        } else if let Some(est) = facts.estimated_rows {
            field(
                ui,
                mode,
                "Estimated rows",
                &brightfield_protocol::format_estimated_rows(est),
                "Estimated row count from EXPLAIN without running this CTE.",
                false,
            );
        }
        if !facts.schema.is_empty() {
            let count_label = if facts.schema.len() == 1 {
                "1 column".to_string()
            } else {
                format!("{} columns", facts.schema.len())
            };
            field(
                ui,
                mode,
                "Schema",
                &count_label,
                "Columns reported by DESCRIBE without running this CTE.",
                false,
            );
            ui.add_space(spacing::SPACE_1);
            for col in &facts.schema {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(&col.name)
                            .font(mono_font())
                            .color(chrome::colour(sem.text.primary)),
                    );
                    ui.label(
                        egui::RichText::new(&col.data_type)
                            .font(mono_font())
                            .color(chrome::colour(sem.text.muted)),
                    );
                });
            }
        }
        if let Some(b) = facts.bytes {
            field(
                ui,
                mode,
                "Size",
                &human_bytes(b),
                "Bytes written on the last run.",
                false,
            );
        }
        if let Some(hash) = &facts.content_hash {
            field(
                ui,
                mode,
                CONTENT_HASH_LABEL,
                hash,
                "Content hash recorded on the last run.",
                true,
            );
        }
        if let Some(m) = facts.materialized {
            field(
                ui,
                mode,
                "Materialized",
                if m { "yes" } else { "no" },
                "Whether the last run wrote it.",
                false,
            );
        }
    }

    if let Some(issue) = &facts.issue {
        field(
            ui,
            mode,
            "Issue",
            issue,
            "Why this step is degraded or opaque, or what it lacks against the open standard and \
             how to fix it.",
            false,
        );
    }

    step_values_ui(ui, step_values, mode);
    sink_action
}

/// Heading over a trained linear model's readout in the Step section.
pub const MODEL_SUMMARY_LABEL: &str = "Model";

/// Maximum height of the scrollable parameter list in [`model_summary_ui`] so
/// wide models stay bounded inside narrow inspector rails.
const MODEL_PARAMS_MAX_HEIGHT: f32 = 160.0;

/// Format a bounded label list (`Classes` or `Features`) with an exact
/// overflow suffix when the model carries more labels than were loaded, or a
/// preview-page qualifier when read from a capped grid preview.
fn format_bounded_labels(
    heading: &str,
    labels: &[String],
    total: Option<usize>,
    partial_preview: bool,
) -> String {
    let joined = labels.join(", ");
    if partial_preview {
        format!("{heading} (preview page): {joined}")
    } else if let Some(total) = total.filter(|&t| t > labels.len()) {
        let extra = total - labels.len();
        format!("{heading}: {joined}, and {extra} more")
    } else {
        format!("{heading}: {joined}")
    }
}

/// Draw a read-only summary of what a trained linear model table holds:
/// algorithm, target column and storage type, training library and version,
/// bounded class and feature lists, and fitted parameters.
fn model_summary_ui(
    ui: &mut egui::Ui,
    summary: Option<&crate::model_summary::ModelSummary>,
    mode: Mode,
) {
    let Some(summary) = summary else {
        return;
    };
    let sem = semantic(mode.is_dark());
    section_label(ui, mode, MODEL_SUMMARY_LABEL);
    ui.label(
        egui::RichText::new(summary.algorithm_label())
            .font(ui_font())
            .color(chrome::colour(sem.text.primary)),
    );
    let target_line = if summary.target_type.is_empty() {
        format!("Target: {}", summary.target)
    } else {
        format!("Target: {} ({})", summary.target, summary.target_type)
    };
    ui.label(
        egui::RichText::new(target_line)
            .font(ui_font())
            .color(chrome::colour(sem.text.secondary)),
    );
    ui.label(
        egui::RichText::new(format!("{} {}", summary.library, summary.library_version))
            .font(mono_font())
            .color(chrome::colour(sem.text.muted)),
    );
    if !summary.classes.is_empty() {
        let classes_label = format_bounded_labels(
            "Classes",
            &summary.classes,
            summary.total_classes,
            summary.partial_preview,
        );
        ui.label(
            egui::RichText::new(classes_label)
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
        );
    }
    if !summary.features.is_empty() {
        let features_label = format_bounded_labels(
            "Features",
            &summary.features,
            summary.total_features,
            summary.partial_preview,
        );
        ui.label(
            egui::RichText::new(features_label)
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
        );
    }
    if !summary.parameters.is_empty() {
        ui.add_space(spacing::SPACE_2);
        let multi_class =
            summary.classes.len() > 1 || summary.parameters.iter().any(|p| p.class.is_some());
        egui::ScrollArea::vertical()
            .id_salt("inspector-model-parameters")
            .max_height(MODEL_PARAMS_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for param in &summary.parameters {
                    let term = match (&param.feature, param.parameter.as_str()) {
                        (None, p) => format!("({p})"),
                        (Some(f), "coefficient") => f.clone(),
                        (Some(f), p) => format!("{f} ({p})"),
                    };
                    let label = match (&param.class, multi_class) {
                        (Some(c), true) => format!("{c} \u{00b7} {term}"),
                        _ => term,
                    };
                    let value = crate::model_summary::ModelSummary::format_value(param.value);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(label)
                                .font(ui_font())
                                .color(chrome::colour(sem.text.secondary)),
                        );
                        ui.label(
                            egui::RichText::new(value)
                                .font(mono_font())
                                .color(chrome::colour(sem.text.primary)),
                        );
                    });
                }
            });
        if summary.partial_preview {
            ui.label(
                egui::RichText::new(
                    "Showing the first preview page; run the Protocol for the full model.",
                )
                .font(ui_font())
                .color(chrome::colour(sem.text.muted)),
            );
        } else if let Some(total) = summary.total_parameters {
            if total > summary.parameters.len() {
                let extra = total - summary.parameters.len();
                ui.label(
                    egui::RichText::new(format!("and {extra} more parameters"))
                        .font(ui_font())
                        .color(chrome::colour(sem.text.muted)),
                );
            }
        }
    }
}

/// The caption over a `command:` step's line of shell in the Step section.
pub const COMMAND_LABEL: &str = "Command";

/// What the Step section says under a `command:` step's line of shell.
pub const COMMAND_GLOSS: &str = "The line of shell this step runs when the Protocol runs.";

/// What the Step section says of a table with no run behind it.
pub const NOT_RUN_GLOSS: &str = "Run the Protocol to see its rows and size here.";

/// The same of a step, which has no rows or size of its own to show.
const STEP_NOT_RUN_GLOSS: &str = "Run the Protocol to see how this step went.";

/// The same, where the database has estimated its rows ahead of a run.
const ESTIMATED_GLOSS: &str = "Its rows are an estimate until the Protocol runs.";

/// The chosen thing's state, straight under its name: what the last run did
/// (`status`, why it was skipped, and whether an edit has overtaken that), and
/// what its data is worth now. Before a first run both are one line, since
/// there is one thing to say, and `unrun` is the line under it.
fn state_fields(
    ui: &mut egui::Ui,
    mode: Mode,
    (status, skip, stale): (SeamStatus, Option<SkipReason>, bool),
    data: RunState,
    unrun: Option<&str>,
) {
    let unrun = unrun.filter(|_| status == SeamStatus::NotRun && data == RunState::NeverRun);
    if let Some(gloss) = unrun {
        field(ui, mode, "Status", crate::window::NOT_RUN_YET, "", false);
        ui.label(
            egui::RichText::new(gloss)
                .font(ui_font())
                .color(chrome::colour(semantic(mode.is_dark()).text.muted)),
        );
        return;
    }
    field(
        ui,
        mode,
        "Status",
        step_status_word(status, skip, stale),
        step_status_gloss(status, skip, stale),
        false,
    );
    run_state_field(ui, mode, data);
}

/// What a step of this kind is, as a title: the operation's own words for one
/// brightfield reads back, and the kind otherwise.
fn step_title(facts: &StepFacts, clause: Option<&FilterCondition>) -> String {
    if let Some(clause) = clause.filter(|clause| clause.step == facts.step) {
        return clause.operation.title().to_owned();
    }
    match (facts.kind, &facts.transform) {
        ("sql", _) => "SQL step".to_owned(),
        ("op", Some(operator)) => operator.clone(),
        ("op", None) => "Operator step".to_owned(),
        ("check", _) => "Check".to_owned(),
        ("measure", _) => "Measure".to_owned(),
        ("command", _) => "Command".to_owned(),
        _ => "Step arc cannot read".to_owned(),
    }
}

/// What a picked step's section asked for on a frame.
#[derive(Default)]
struct StepAnswer {
    /// An asset it reads or writes was clicked.
    jump: Option<AssetId>,
    sink: Option<SinkOutputAction>,
    /// Its condition or order was edited, in words or as SQL.
    edit: Option<ConditionEdit>,
}

/// What a picked step is drawn from beside its [`StepFacts`].
#[derive(Clone, Copy, Default)]
struct StepExtras<'a> {
    values: Option<&'a StepValuesView>,
    sink_output: Option<&'a SinkOutputSummary>,
    stale_state: Option<RunState>,
    /// How long the last run took over it, in milliseconds.
    took_ms: Option<u64>,
    /// The step's condition or order, for a filter or sort arc wrote.
    clause: Option<&'a FilterCondition>,
}

/// Render a picked step: what it does, reads, keeps and writes, then its facts.
/// Omits `Address` and any yank hint because steps have no asset address.
fn step_inspector_body(
    ui: &mut egui::Ui,
    facts: &StepFacts,
    extras: StepExtras<'_>,
    mode: Mode,
) -> StepAnswer {
    let StepExtras {
        values,
        sink_output,
        stale_state,
        took_ms,
        clause,
    } = extras;
    let sem = semantic(mode.is_dark());
    let clause = clause.filter(|clause| clause.step == facts.step);
    let mut answer = StepAnswer::default();
    ui.label(
        egui::RichText::new(step_title(facts, clause))
            .font(egui::FontId::proportional(typography::CARD_TITLE_SIZE))
            .color(chrome::colour(sem.text.primary)),
    );
    ui.label(
        egui::RichText::new(&facts.step)
            .font(ui_font())
            .color(chrome::colour(sem.text.secondary)),
    )
    .on_hover_text("The step's name in the Protocol.");
    ui.add_space(spacing::SPACE_2);

    answer.sink = sink_output.and_then(|summary| sink_output_ui(ui, summary, mode));

    if !facts.reads.is_empty() {
        let explain = "The tables and files this step starts from.";
        answer.jump = asset_pills_field(ui, mode, "Reads", explain, &facts.reads);
    }
    if let Some(clause) = clause {
        answer.edit = condition_ui(ui, clause, mode);
    }
    if !facts.writes.is_empty() {
        let explain = "The tables and files this step makes.";
        answer.jump = asset_pills_field(ui, mode, "Writes", explain, &facts.writes).or(answer.jump);
    }

    if let Some(reason) = &facts.reason {
        field(
            ui,
            mode,
            REASON_LABEL,
            reason,
            "What this step is for in the Protocol, as its author wrote it.",
            false,
        );
    }
    if let Some(transform) = &facts.transform {
        let (label, explain) = if facts.kind == "op" {
            ("Operator", "The operator this step runs, and its version.")
        } else {
            (
                "SQL file",
                "The file in the Protocol that holds this step's SQL.",
            )
        };
        field(ui, mode, label, transform, explain, true);
    }
    if let Some(command) = &facts.command {
        field(ui, mode, COMMAND_LABEL, command, COMMAND_GLOSS, true);
    }

    state_fields(
        ui,
        mode,
        (facts.status, facts.skip_reason, facts.stale),
        stale_state.unwrap_or_else(|| run_state_recorded(facts.step_state, facts.skip_reason)),
        Some(STEP_NOT_RUN_GLOSS),
    );
    if let Some(took) = took_ms {
        let took = crate::spine::duration_text(took);
        field(
            ui,
            mode,
            "Took",
            &took,
            "How long this step took in the last run.",
            false,
        );
    }

    step_values_ui(ui, values, mode);
    answer
}

/// Draw a labelled row of clickable asset names and return the clicked id.
fn asset_pills_field(
    ui: &mut egui::Ui,
    mode: Mode,
    label: &str,
    explain: &str,
    assets: &[(AssetId, String)],
) -> Option<AssetId> {
    let sem = semantic(mode.is_dark());
    row(ui, mode, label, explain, |ui| {
        let mut clicked = None;
        // The names stand on the label's line, not centred in a control's.
        ui.spacing_mut().interact_size.y = 0.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = spacing::SPACE_3;
            for (id, name) in assets {
                let link = egui::Label::new(
                    egui::RichText::new(name)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.primary)),
                )
                .sense(egui::Sense::click());
                let resp = ui
                    .push_id((label, id), |ui| ui.add(link))
                    .inner
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("Show {name} here"));
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Link, true, name.as_str())
                });
                if resp.hovered() || resp.has_focus() {
                    ui.painter().hline(
                        resp.rect.x_range(),
                        resp.rect.bottom(),
                        egui::Stroke::new(1.0, chrome::colour(sem.text.secondary)),
                    );
                }
                if resp.clicked() {
                    clicked = Some(id.clone());
                }
            }
        });
        clicked
    })
}

fn step_values_ui(ui: &mut egui::Ui, step_values: Option<&StepValuesView>, mode: Mode) {
    let sem = semantic(mode.is_dark());
    if let Some(step_values) = step_values {
        match step_values {
            StepValuesView::Pending => {
                ui.add_space(spacing::SPACE_4);
                ui.label(
                    egui::RichText::new(ASKING_STEP_VALUES)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.muted)),
                );
            }
            StepValuesView::Ready(values) => {
                crate::step_values::draw_step_values(ui, values, mode);
            }
            StepValuesView::Failed(sentence) => {
                ui.add_space(spacing::SPACE_4);
                ui.label(
                    egui::RichText::new(sentence)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.secondary)),
                );
            }
        }
    }
}

/// The width of the label column [`row`] draws, which the longest label
/// (`Estimated rows`) fits.
const LABEL_WIDTH: f32 = 92.0;

/// One row of the Step section: a muted label with what it means on hover,
/// and beside it whatever `add` draws.
fn row<R>(
    ui: &mut egui::Ui,
    mode: Mode,
    label: &str,
    explain: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    dropped_row(ui, mode, (label, explain), 0.0, add)
}

/// A [`row`] whose value is a control, its label on the line of the control's
/// own text.
fn control_row<R>(
    ui: &mut egui::Ui,
    mode: Mode,
    label: &str,
    explain: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    dropped_row(ui, mode, (label, explain), spacing::SPACE_1, add)
}

/// A [`row`] whose label stands `drop` below the top of its value.
fn dropped_row<R>(
    ui: &mut egui::Ui,
    mode: Mode,
    (label, explain): (&str, &str),
    drop: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let sem = semantic(mode.is_dark());
    ui.add_space(spacing::SPACE_1);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
        ui.allocate_ui_with_layout(
            egui::vec2(LABEL_WIDTH, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(LABEL_WIDTH);
                ui.add_space(drop);
                let said = ui.label(
                    egui::RichText::new(label)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.muted)),
                );
                if !explain.is_empty() {
                    said.on_hover_text(explain);
                }
            },
        );
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
    })
    .inner
}

/// One [`row`] whose value is text, with what it means on hover.
///
/// `mono` picks the face the *value* is set in. It is true for a value the
/// reader compares character by character — the address — and false for prose.
/// See [`mono_font`] for why it selects a `FontId` rather than chaining
/// `RichText::monospace`.
fn field(ui: &mut egui::Ui, mode: Mode, label: &str, value: &str, explain: &str, mono: bool) {
    let ink = chrome::colour(semantic(mode.is_dark()).text.primary);
    row(ui, mode, label, explain, |ui| {
        let said = ui.add(
            egui::Label::new(
                egui::RichText::new(value)
                    .font(if mono { mono_font() } else { ui_font() })
                    .color(ink),
            )
            .wrap(),
        );
        if !explain.is_empty() {
            said.on_hover_text(explain);
        }
    });
}

/// An [`AssetKind`]'s name, the Step section's subtitle, and what it means, its
/// tooltip.
fn kind_gloss(kind: AssetKind) -> (&'static str, &'static str) {
    match kind {
        AssetKind::Source => ("Source", "An external origin fetched into the build."),
        AssetKind::File => ("File", "A file on disk a step writes or reads."),
        AssetKind::Table => ("Table", "A durable relation other steps read."),
        AssetKind::Internal => ("Internal", "A statement intermediate inside one model."),
        AssetKind::Dataset => ("Dataset", "The published output artefact (the sink)."),
        AssetKind::Family => ("Family", "A collapsed group of parameterised steps."),
        AssetKind::StageTile => ("Stage", "A collapsed analytical stage."),
        AssetKind::GroupTile => ("Group", "A collapsed step group inside a stage."),
        AssetKind::Opaque => ("Opaque", "A degraded or unreadable step."),
        AssetKind::Dashboard => (
            "Dashboard",
            "A composed page with a mosaic spec of its own.",
        ),
        AssetKind::Chart => ("Chart", "One plot with a mosaic spec of its own."),
        AssetKind::Report => (
            "Report",
            "A bound markdown report rendered from this Protocol.",
        ),
    }
}

/// One inspector row for the data-honesty channel: caption, the run-state's
/// own label in its own tone ink, and its gloss. Not [`field`], deliberately —
/// a run-state is the one inspector value whose *ink* carries meaning (fresh
/// green, stale warning, never-run neutral), and the label + tone pair is
/// what keeps never-run visually distinct from fresh.
fn run_state_field(ui: &mut egui::Ui, mode: Mode, state: RunState) {
    row(ui, mode, "Data", state.gloss(), |ui| {
        ui.label(
            egui::RichText::new(state.label())
                .font(ui_font())
                .color(chrome::tone_colour(state.tone(), mode)),
        )
        .on_hover_text(state.gloss());
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use brightfield_protocol::contract::CheckSection;
    use brightfield_protocol::graph::AssetKind;
    use brightfield_protocol::layout::Flow;
    use brightfield_protocol::panel::InspectorFacts;

    use crate::design::Mode;

    use super::super::load::{load_contract_str, load_protocol_str, ProtocolInputs};
    use super::super::tests::EDGAR;
    use super::super::{ProtocolModel, StepValuesView};
    use super::{
        checks_and_measures_ui, inspector_body, step_inspector_body, StepExtras,
        ASKING_STEP_VALUES, CHECKS_LABEL, COMMAND_LABEL, CONTENT_HASH_LABEL, MEASURES_LABEL,
        REASON_LABEL,
    };

    /// The text each shape painted, nested shapes included.
    fn painted_text(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    /// **The Step section draws a table's checks and measures**: each check's
    /// name, how it fared with its risk line, the failing rows in the grid's
    /// table, and each measure with its value and its move. Two frames, since
    /// the table measures its columns on the first.
    #[test]
    fn the_step_section_draws_a_tables_checks_and_measures() {
        let check = CheckSection {
            name: "unique".into(),
            risk: "a duplicated code publishes two meanings for one key".into(),
            severity: "error".into(),
            success: false,
            rows_returned: 12345,
            sample: vec![vec![Some("C".into()), None]],
            sample_columns: vec!["code".into(), "label".into()],
            error: None,
        };
        let measure = brightfield_protocol::checks::MeasureMove {
            name: "size.codes".into(),
            value: Some(1012.0),
            previous: Some(Some(1000.0)),
        };
        let ctx = egui::Context::default();
        let mut painted = Vec::new();
        for _ in 0..2 {
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                checks_and_measures_ui(
                    ui,
                    std::slice::from_ref(&check),
                    std::slice::from_ref(&measure),
                    Mode::Light,
                );
            });
            painted = painted_text(&output.shapes);
        }
        for want in [
            CHECKS_LABEL,
            "unique",
            "failed, 12,345 rows: a duplicated code publishes two meanings for one key",
            "code",
            "C",
            "NULL",
            "First 1 of 12,345 rows, as the run recorded them.",
            MEASURES_LABEL,
            "size.codes",
            "1,012",
            "+12 (+1.2%)",
        ] {
            assert!(
                painted.iter().any(|t| t == want),
                "no {want:?} in {painted:?}"
            );
        }

        // A table no check reads and no step measured draws nothing.
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            checks_and_measures_ui(ui, &[], &[], Mode::Light);
        });
        assert!(painted_text(&output.shapes).is_empty());
    }

    /// **Every step of every Protocol the front door opens says why it is in
    /// the Protocol, and picking it draws that reason in the Step section.**
    ///
    /// The getting-started Protocols are there to show a newcomer how an
    /// analysis is built, so a step that loses its reason, or a Step section
    /// that stops drawing it, fails here. That holds for the run card too: a
    /// shipped Protocol's reasons are its manifest's step descriptions, and
    /// the run's are its record's `narrative.doc`, which is all a record read
    /// alone has. Each step's table is picked the way a click on its row picks
    /// it, and the section is drawn in a headless frame and read back as
    /// painted text.
    #[test]
    fn every_step_of_a_door_protocol_shows_its_reason_when_picked() {
        let ctx = egui::Context::default();
        let mut checked = 0;
        let mut runs = 0;
        for start in crate::starts::on_door() {
            // The model the start opens, and each step's reason read straight
            // from the file it ships, not from the graph the model built.
            let (inputs, reasons): (ProtocolInputs, Vec<(String, Option<String>)>) = match &start
                .protocol
            {
                Some(shipped) => {
                    let text = shipped
                        .manifest()
                        .expect("a shipped Protocol ships its manifest");
                    let models: Vec<(&str, &str)> = shipped
                        .files
                        .iter()
                        .filter(|(path, _)| path.ends_with(".sql"))
                        .filter_map(|(path, bytes)| Some((*path, std::str::from_utf8(bytes).ok()?)))
                        .collect();
                    let manifest = brightfield_protocol::parse_manifest_str(text).expect("parses");
                    let inputs = load_protocol_str(text, &models)
                        .unwrap_or_else(|e| panic!("{}: {e}", start.id));
                    let reasons = manifest
                        .top_level_steps()
                        .iter()
                        .map(|step| (step.name.clone(), step.description.clone()))
                        .collect();
                    (inputs, reasons)
                }
                None if start.id == crate::starts::CROSSWALK_RUN => {
                    let record =
                        brightfield_protocol::parse_contract(crate::starts::CROSSWALK_RUN_CONTRACT)
                            .expect("the run record parses");
                    let inputs = load_contract_str(crate::starts::CROSSWALK_RUN_CONTRACT)
                        .expect("the run record loads");
                    let reasons = record
                        .steps
                        .iter()
                        .map(|step| {
                            let doc = step.narrative.as_ref().and_then(|n| n.doc.clone());
                            (step.name.clone(), doc)
                        })
                        .collect();
                    runs += 1;
                    (inputs, reasons)
                }
                None => continue,
            };
            let mut model = ProtocolModel::new(inputs, Flow::Vertical);
            model.expand_all_folds();
            for (step, reason) in &reasons {
                let reason = reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .unwrap_or_else(|| panic!("{}: step {step} gives no reason", start.id));
                let node = model
                    .displayed_graph()
                    .nodes
                    .values()
                    .find(|node| node.step.as_deref() == Some(step.as_str()))
                    .map(|node| node.id.clone())
                    .unwrap_or_else(|| panic!("{}: step {step} has no node", start.id));
                model.select_id(node);
                let facts = model.inspector(None);
                assert_eq!(
                    facts.reason.as_deref(),
                    Some(reason),
                    "{}: picking {step} carries its reason",
                    start.id,
                );
                let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    let _ = inspector_body(ui, &facts, None, None, Mode::Light, true, None);
                });
                let painted = painted_text(&output.shapes);
                assert!(
                    painted.iter().any(|t| *t == REASON_LABEL),
                    "{}: {step} draws no {REASON_LABEL} heading in {painted:?}",
                    start.id,
                );
                assert!(
                    painted.iter().any(|t| t == reason),
                    "{}: {step} draws no reason in {painted:?}",
                    start.id,
                );
                checked += 1;
            }
        }
        assert_eq!(runs, 1, "the door's run card is checked");
        assert!(
            checked >= 14,
            "the door's Protocols have their steps: {checked}"
        );
    }

    /// **The crosswalk's run gives each step the reason its manifest gives.**
    ///
    /// arc does not copy a step's description into a run record, so the run
    /// card's reasons are written into the record's `narrative.doc` by hand,
    /// from the vendored manifest. This keeps the two the same text, and keeps
    /// every step of the manifest giving one, since the protocol view's empty
    /// pane still opens that manifest on its own.
    #[test]
    fn the_crosswalk_run_gives_each_step_its_manifests_reason() {
        let manifest = brightfield_protocol::parse_manifest_str(
            &std::fs::read_to_string(EDGAR).expect("the vendored manifest reads"),
        )
        .expect("parses");
        let described: BTreeMap<&str, &str> = manifest
            .top_level_steps()
            .iter()
            .map(|step| {
                let reason = step
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .unwrap_or_else(|| panic!("crosswalk step {} gives no reason", step.name));
                (step.name.as_str(), reason)
            })
            .collect();
        let record = brightfield_protocol::parse_contract(crate::starts::CROSSWALK_RUN_CONTRACT)
            .expect("the run record parses");
        assert!(!record.steps.is_empty(), "the run record has steps");
        for step in &record.steps {
            let doc = step.narrative.as_ref().and_then(|n| n.doc.as_deref());
            assert_eq!(
                doc,
                described.get(step.name.as_str()).copied(),
                "the run's {} gives its manifest's reason",
                step.name
            );
        }
    }

    /// A command step's line is drawn under its caption, both when the step
    /// is picked and when the file it produces is, and a SQL step draws no
    /// such caption.
    #[test]
    fn a_command_steps_line_is_drawn_for_the_step_and_for_what_it_produces() {
        let inputs = load_protocol_str(
            "name: p\nsteps:\n  - name: base\n    sql: models/base.sql\n  - name: copy_out\n    \
             command: cp in.csv build/out.csv\n    depends_on: [in.csv]\n    produces: \
             [build/out.csv]\n",
            &[("models/base.sql", "CREATE TABLE base AS SELECT 1 AS id;")],
        )
        .expect("the Protocol loads");
        let mut model = ProtocolModel::new(inputs, Flow::Vertical);
        model.expand_all_folds();
        let ctx = egui::Context::default();
        let caption = COMMAND_LABEL;
        let line = "cp in.csv build/out.csv";

        let step = model
            .step_facts(&"copy_out".to_string())
            .expect("the command step has facts");
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            step_inspector_body(ui, &step, StepExtras::default(), Mode::Light);
        });
        let painted = painted_text(&output.shapes);
        for want in [caption, line] {
            assert!(
                painted.iter().any(|t| t == want),
                "the step draws no {want:?}: {painted:?}"
            );
        }

        let node = model
            .displayed_graph()
            .nodes
            .values()
            .find(|node| node.step.as_deref() == Some("copy_out"))
            .map(|node| node.id.clone())
            .expect("the command step produces a node");
        model.select_id(node);
        let facts = model.inspector(None);
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            inspector_body(ui, &facts, None, None, Mode::Light, true, None);
        });
        let painted = painted_text(&output.shapes);
        for want in [caption, line] {
            assert!(
                painted.iter().any(|t| t == want),
                "the file draws no {want:?}: {painted:?}"
            );
        }

        let sql = model
            .step_facts(&"base".to_string())
            .expect("the SQL step has facts");
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            step_inspector_body(ui, &sql, StepExtras::default(), Mode::Light);
        });
        assert!(
            !painted_text(&output.shapes).iter().any(|t| t == caption),
            "a SQL step draws no command"
        );
    }

    #[test]
    fn inspector_body_draws_pending_and_failed_step_values() {
        let facts = InspectorFacts {
            present: true,
            label: "build/out.parquet".to_string(),
            address: "file.umap-step.build/out.parquet".to_string(),
            kind: AssetKind::Dataset,
            producing_step: Some("project".to_string()),
            ..InspectorFacts::empty()
        };
        let ctx = egui::Context::default();
        let pending = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = inspector_body(
                ui,
                &facts,
                Some(&StepValuesView::Pending),
                None,
                Mode::Light,
                true,
                None,
            );
        });
        let pending_texts = painted_text(&pending.shapes);
        assert!(
            pending_texts.iter().any(|t| t == ASKING_STEP_VALUES),
            "pending state draws asking line: {pending_texts:?}"
        );

        let sentence = "step 'project' uses unknown operator 'not_an_operator'";
        let failed = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = inspector_body(
                ui,
                &facts,
                Some(&StepValuesView::Failed(sentence.to_string())),
                None,
                Mode::Light,
                true,
                None,
            );
        });
        let failed_texts = painted_text(&failed.shapes);
        assert!(
            failed_texts.iter().any(|t| t == sentence),
            "failed state draws arc's refusal sentence: {failed_texts:?}"
        );
    }

    /// **An asset whose run recorded a content hash shows it beside its row
    /// count and size; one whose run recorded none shows no hash row or
    /// placeholder; before a run the notice names only values then shown.**
    #[test]
    fn inspector_body_shows_recorded_content_hash_and_omits_unrecorded() {
        const HASHED_CONTRACT: &[u8] =
            include_bytes!("../../../brightfield-protocol/fixtures/hashed_run.contract.json");
        const EXPECTED_HASH: &str =
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

        let inputs = load_contract_str(HASHED_CONTRACT).expect("hashed contract loads");
        let mut model = ProtocolModel::new(inputs, Flow::Vertical);
        model.expand_all_folds();
        let ctx = egui::Context::default();

        // 1. Asset with recorded row count, size, and content hash.
        model.select_id("asset.orders_hashed.orders".to_string());
        let orders_facts = model.inspector(None);
        assert_eq!(orders_facts.content_hash.as_deref(), Some(EXPECTED_HASH));

        // Render inside a narrow inspector rail (200 pt) to verify the 64-char
        // hash wraps cleanly within the available width without overflowing.
        let rail_width = 200.0;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.allocate_ui(egui::vec2(rail_width, 800.0), |ui| {
                ui.set_max_width(rail_width);
                let _ = inspector_body(ui, &orders_facts, None, None, Mode::Light, true, None);
            });
        });
        let painted = painted_text(&output.shapes);
        let pos = |want: &str| {
            painted
                .iter()
                .position(|t| t == want)
                .unwrap_or_else(|| panic!("expected {want:?} in {painted:?}"))
        };
        let rows_at = pos("Rows");
        let size_at = pos("Size");
        let hash_at = pos(CONTENT_HASH_LABEL);
        let mat_at = pos("Materialized");
        assert!(
            rows_at < size_at && size_at < hash_at && hash_at < mat_at,
            "content hash appears beside row count and size: {painted:?}"
        );
        assert!(painted.iter().any(|t| t == "120"), "row count: {painted:?}");
        assert!(painted.iter().any(|t| t == "8.0 KB"), "size: {painted:?}");
        assert!(
            painted.iter().any(|t| t == EXPECTED_HASH),
            "full content hash: {painted:?}"
        );
        assert!(
            !painted.iter().any(|t| t == crate::window::NOT_RUN_YET),
            "measured asset must not draw pre-run notice: {painted:?}"
        );
        // Check that the painted hash galley wraps inside the narrow rail width.
        let mut max_hash_width = 0.0_f32;
        fn walk_hash_width(shape: &egui::Shape, target: &str, max_w: &mut f32) {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == target => {
                    *max_w = max_w.max(text.galley.size().x);
                }
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk_hash_width(s, target, max_w);
                    }
                }
                _ => {}
            }
        }
        for clipped in &output.shapes {
            walk_hash_width(&clipped.shape, EXPECTED_HASH, &mut max_hash_width);
        }
        assert!(
            max_hash_width > 0.0 && max_hash_width <= rail_width + 1.0,
            "content hash galley width {max_hash_width} exceeds narrow rail {rail_width}"
        );

        // 2. Asset from the same run with no recorded content hash: no heading
        //    and no placeholder.
        model.select_id("asset.orders_hashed.order_summary".to_string());
        let summary_facts = model.inspector(None);
        assert_eq!(summary_facts.content_hash, None);
        let summary_out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = inspector_body(ui, &summary_facts, None, None, Mode::Light, true, None);
        });
        let summary_painted = painted_text(&summary_out.shapes);
        assert!(
            summary_painted.iter().any(|t| t == "Rows") && summary_painted.iter().any(|t| t == "4"),
            "row count still renders: {summary_painted:?}"
        );
        assert!(
            !summary_painted.iter().any(|t| t == CONTENT_HASH_LABEL),
            "unhashed asset must not draw a content hash heading: {summary_painted:?}"
        );
        for placeholder in ["—", "-", "none", "not measured", "N/A"] {
            assert!(
                !summary_painted.iter().any(|t| t == placeholder),
                "unhashed asset must not draw placeholder {placeholder:?}: {summary_painted:?}"
            );
        }

        // 3. Asset whose only recorded measurement is a content hash still
        //    enters the measured branch instead of showing the pre-run notice.
        let hash_only = InspectorFacts {
            present: true,
            label: "out.parquet".to_string(),
            address: "file.p.out.parquet".to_string(),
            kind: AssetKind::Dataset,
            producing_step: Some("export".to_string()),
            content_hash: Some(EXPECTED_HASH.to_string()),
            ..InspectorFacts::empty()
        };
        let hash_only_out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = inspector_body(ui, &hash_only, None, None, Mode::Light, true, None);
        });
        let hash_only_painted = painted_text(&hash_only_out.shapes);
        assert!(
            hash_only_painted.iter().any(|t| t == CONTENT_HASH_LABEL)
                && hash_only_painted.iter().any(|t| t == EXPECTED_HASH),
            "hash-only asset draws content hash: {hash_only_painted:?}"
        );
        assert!(
            !hash_only_painted
                .iter()
                .any(|t| t == crate::window::NOT_RUN_YET),
            "hash-only asset must not draw pre-run notice: {hash_only_painted:?}"
        );

        // 4. A table with no run record: one note, and no row for a value
        //    nothing has measured.
        let offline = InspectorFacts {
            present: true,
            label: "orders".to_string(),
            address: "asset.p.orders".to_string(),
            kind: AssetKind::Table,
            producing_step: Some("load".to_string()),
            ..InspectorFacts::empty()
        };
        let offline_out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = inspector_body(ui, &offline, None, None, Mode::Light, true, None);
        });
        let offline_painted = painted_text(&offline_out.shapes);
        assert_eq!(
            offline_painted
                .iter()
                .filter(|t| t.contains("run yet"))
                .count(),
            1,
            "one note says it has not run: {offline_painted:?}"
        );
        for heading in ["Rows", "Size", "Content hash", "Materialized", "Data"] {
            assert!(
                !offline_painted.iter().any(|t| t == heading),
                "offline asset must not draw measured heading {heading:?}: {offline_painted:?}"
            );
        }
    }

    #[test]
    fn model_summary_wraps_values_inside_narrow_rail_and_bounds_high_cardinality_classes() {
        let ctx = egui::Context::default();
        let summary = crate::model_summary::ModelSummary {
            algorithm: "naive_bayes".to_string(),
            target: "species".to_string(),
            target_type: "VARCHAR".to_string(),
            library: "duckdb".to_string(),
            library_version: "v2.0.1".to_string(),
            classes: vec!["versicolor".to_string(), "virginica".to_string()],
            total_classes: None,
            features: vec!["very_long_petal_length_measurement_mm".to_string()],
            total_features: None,
            parameters: vec![crate::model_summary::ModelParameter {
                class: Some("versicolor".to_string()),
                feature: Some("very_long_petal_length_measurement_mm".to_string()),
                parameter: "variance".to_string(),
                value: 0.2208,
            }],
            total_parameters: None,
            partial_preview: true,
        };
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(240.0, 400.0),
            )),
            ..Default::default()
        };
        let out = ctx.run_ui(input.clone(), |ui| {
            ui.set_max_width(240.0);
            super::model_summary_ui(ui, Some(&summary), Mode::Light);
        });
        let painted = painted_text(&out.shapes);
        assert!(
            painted
                .iter()
                .any(|t| t.contains("Classes (preview page):")),
            "partial preview labels class list as preview page: {painted:?}"
        );
        assert!(
            painted
                .iter()
                .any(|t| t.contains("Features (preview page):")),
            "partial preview labels feature list as preview page: {painted:?}"
        );
        assert!(
            painted
                .iter()
                .any(|t| t.contains("Showing the first preview page")),
            "partial preview notes run for full model: {painted:?}"
        );
        let value_rect = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) if t.galley.text() == "0.2208" => {
                    Some(egui::Rect::from_min_size(t.pos, t.galley.size()))
                }
                _ => None,
            })
            .next()
            .expect("fitted value 0.2208 is painted");
        assert!(
            value_rect.right() <= 240.0,
            "wrapped value must stay inside 240 pt rail: {value_rect:?}"
        );

        // High-cardinality classifier (5,000 classes, 50 features): only the
        // bounded prefix is drawn with an exact overflow count, keeping the
        // parameter list within a fixed vertical budget at 240 pt width.
        let wide = crate::model_summary::ModelSummary {
            algorithm: "naive_bayes".to_string(),
            target: "customer_id".to_string(),
            target_type: "VARCHAR".to_string(),
            library: "duckdb".to_string(),
            library_version: "v2.0.1".to_string(),
            classes: (0..crate::model_summary::MAX_DISPLAY_LABELS)
                .map(|i| format!("c{i:04}"))
                .collect(),
            total_classes: Some(5000),
            features: (0..crate::model_summary::MAX_DISPLAY_LABELS)
                .map(|i| format!("f{i:02}"))
                .collect(),
            total_features: Some(50),
            parameters: vec![crate::model_summary::ModelParameter {
                class: Some("c0000".to_string()),
                feature: Some("f00".to_string()),
                parameter: "mean".to_string(),
                value: 2.75,
            }],
            total_parameters: Some(505000),
            partial_preview: false,
        };
        let wide_out = ctx.run_ui(input, |ui| {
            ui.set_max_width(240.0);
            super::model_summary_ui(ui, Some(&wide), Mode::Light);
        });
        let wide_painted = painted_text(&wide_out.shapes);
        assert!(
            wide_painted.iter().any(|t| t.contains("and 4980 more")),
            "bounded classes report overflow count: {wide_painted:?}"
        );
        assert!(
            wide_painted.iter().any(|t| t.contains("and 30 more")),
            "bounded features report overflow count: {wide_painted:?}"
        );
        let param_top = wide_out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) if t.galley.text() == "2.75" => Some(t.pos.y),
                _ => None,
            })
            .next()
            .expect("parameter row value 2.75 is painted");
        assert!(
            param_top < 360.0,
            "bounded class and feature lines must keep parameter list above 360 pt (got {param_top})"
        );
    }
}
