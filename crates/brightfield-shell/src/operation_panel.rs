//! **The operation panel**: a pane of the Inspector rail that explains the
//! operation in hand while the grid's foot row asks one.
//!
//! While `where` is asked the operation in hand is `filter-rows`, and while
//! `order by` is asked it is `sort-rows`. The panel draws what arc says the
//! operation reads and takes, each with arc's own sentence, beside the value
//! brightfield holds for it and where that value came from. arc's words are
//! the panel's words; the values, the keys and where each value came from are
//! brightfield's.
//!
//! **The description is the window's to fetch.** It is asked through the
//! window's runner and kept for the session in [`crate::operation::Descriptions`],
//! which outlives any one document, so the window reads the state of the one in
//! hand each frame and hands it to the document ([`ChartDoc::set_described`])
//! before the panes draw. The pane only reads it.
//!
//! **What it draws**: under *target*, each role arc says the operation reads
//! (the table and the column), with arc's sentence and where the value came
//! from, the node in view or the cursor; under *values*, each parameter, with
//! the value from the field or *asked* while the field is still being asked,
//! and the comparisons or directions arc offers for it, by word and sign.
//!
//! **The key that asks opens the rail on this pane**, and Esc from the field
//! shuts the rail again when the key was what opened it, or puts it back on the
//! pane it was showing. A grid with no table in view has no operation in hand,
//! and the rail is left as it was.
//!
//! **The panel changes no value.** Editing a value here is later work.

use brightfield_keys::BindingContext;
use brightfield_workbench::{
    chrome, EmptyState, Icon, Item, ItemCtx, ItemId, ItemSpec, Slot, Subject, Verb,
};
use meridian_design::{semantic, spacing};

use crate::app::ChartDoc;
use crate::design::Mode;
use crate::grid_foot::FootField;
use crate::operation::{OperationDescription, Parameter};
use crate::protocol::{mono_font, ui_font};

/// The panel's stable id.
pub const OPERATION: ItemId = ItemId::new("operation-inspector");

/// The icon is a name, resolved to paint when the icon set lands.
const ICON_OPERATION: Icon = Icon("filter");

/// Where a value the panel shows came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueFrom {
    /// The node whose rows the grid shows.
    NodeInView,
    /// The grid's cursor.
    Cursor,
    /// The field at the grid's foot, while it is being asked.
    Asked,
}

impl ValueFrom {
    /// The words the panel draws for it.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::NodeInView => "the node in view",
            Self::Cursor => "the cursor",
            Self::Asked => "asked",
        }
    }
}

/// The operation the grid's foot row is asking, and the values brightfield
/// holds for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationInHand {
    /// arc's long name for it: `filter-rows` or `sort-rows`.
    pub long_name: &'static str,
    /// The table the node in view makes.
    pub table: String,
    /// Where [`Self::table`] came from.
    pub table_from: ValueFrom,
    /// The column the cursor was on when its key opened the field, or `None`
    /// when the field was opened another way.
    pub column: Option<String>,
    /// Where [`Self::column`] came from.
    pub column_from: ValueFrom,
    /// The field's text, or `None` while it is empty.
    pub value: Option<String>,
}

/// The operation a field of the foot row asks, by arc's long name.
#[must_use]
pub const fn operation_of(field: FootField) -> &'static str {
    match field {
        FootField::Where => "filter-rows",
        FootField::OrderBy => "sort-rows",
    }
}

/// The key of the operation's parameter a field of the foot row holds.
#[must_use]
pub const fn parameter_of(field: FootField) -> &'static str {
    match field {
        FootField::Where => "where",
        FootField::OrderBy => "order_by",
    }
}

/// Where the description of the operation in hand stands, as the window last
/// handed it to the document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Described {
    /// No operation is in hand.
    #[default]
    Nothing,
    /// arc has been asked and has not answered.
    Reading,
    /// arc's description.
    Ready(OperationDescription),
    /// Why there is none: arc's refusal, or why it could not be asked.
    Missing(String),
}

/// What the panel reads off the document: the table the node in view makes,
/// and the description the window last handed it.
#[derive(Clone, Debug, Default)]
pub struct OperationState {
    /// The table the node in view makes, set when the documents are joined.
    pub(crate) table: Option<String>,
    /// The description of the operation in hand.
    pub(crate) described: Described,
}

impl ChartDoc {
    /// **The operation the foot row is asking**, or `None` while neither field
    /// is being edited or no table is in view.
    #[must_use]
    pub fn operation_in_hand(&self) -> Option<OperationInHand> {
        let (field, text) = self.foot_asking()?;
        let table = self.operation.table.clone()?;
        let column = self.grid_foot().asked_column().map(str::to_owned);
        Some(OperationInHand {
            long_name: operation_of(field),
            table,
            table_from: ValueFrom::NodeInView,
            column_from: if column.is_some() {
                ValueFrom::Cursor
            } else {
                ValueFrom::Asked
            },
            column,
            value: (!text.is_empty()).then(|| text.to_owned()),
        })
    }

    /// The table the node in view makes, as the documents were last joined.
    #[must_use]
    pub fn operation_table(&self) -> Option<&str> {
        self.operation.table.as_deref()
    }

    /// Say which table the node in view makes: what the panel names as the
    /// table in hand.
    pub fn set_operation_table(&mut self, table: Option<String>) {
        self.operation.table = table;
    }

    /// Hand the panel the state of the description of the operation in hand.
    pub fn set_described(&mut self, described: Described) {
        self.operation.described = described;
    }

    /// The state of the description the panel draws from.
    #[must_use]
    pub const fn described(&self) -> &Described {
        &self.operation.described
    }
}

/// The panel's registry entry, appended to the chart view's registry
/// ([`crate::app::chart_registry`]).
///
/// It is shown by the key that asks, not by a verb of its own; the toggle it
/// names is the Inspector rail's, the rail it is a pane of, because a pane
/// outside the centre must name the verb that shows and hides it.
#[must_use]
pub fn operation_spec() -> ItemSpec<ChartDoc> {
    ItemSpec {
        id: OPERATION,
        slot: Slot::CentreTab,
        toggle: Some(Verb::new("toggle-inspector-rail")),
        make: || Box::new(OperationPane),
    }
}

/// The pane. A unit struct: what it draws is the document's.
pub struct OperationPane;

impl Item<ChartDoc> for OperationPane {
    fn item_id(&self) -> ItemId {
        OPERATION
    }

    /// Empty while no operation is in hand: it names the keys that put one
    /// there.
    fn empty_state(&self, doc: &ChartDoc) -> Option<EmptyState> {
        // An operation, check, command, derive-by-example, or operator form is in hand too.
        if doc.making().is_some_and(|making| making.form().is_some())
            || doc.making_check().is_some()
            || doc.making_command().is_some()
            || doc.making_by_example().is_some()
            || doc.making_operator().is_some()
            || doc.making_settings().is_some()
        {
            return None;
        }
        doc.operation_in_hand().is_none().then(|| {
            EmptyState::new(
                ICON_OPERATION,
                "No operation in hand",
                "Press w on a cell of the grid to filter its rows, or o to sort \
                 them, and the operation is explained here.",
            )
        })
    }

    fn describe(&self, _doc: &ChartDoc) -> Subject {
        Subject::new("Operation", ICON_OPERATION, BindingContext::Workspace)
    }

    fn ui(&mut self, doc: &mut ChartDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        if let Some(making) = doc.making_check_mut() {
            let event = crate::check_form::draw_check_form(making, ui, cx.mode);
            if event != crate::check_form::CheckFormEvent::None {
                making.event = event;
            }
            return;
        }
        if let Some(making) = doc.making_command_mut() {
            let event = crate::command_form::draw_command_form(making, ui, cx.mode);
            if event != crate::command_form::CommandFormEvent::None {
                making.event = event;
                cx.request_repaint();
            }
            return;
        }
        if let Some(making) = doc.making_by_example_mut() {
            let event = crate::by_example::draw_by_example_form(making, ui, cx.mode);
            if event != crate::by_example::ByExampleEvent::None {
                making.event = event;
                cx.request_repaint();
            }
            return;
        }
        if let Some(making) = doc.making_settings_mut() {
            let event = crate::step_settings::draw_form(making, ui, cx.mode);
            if event != crate::step_settings::SettingsEvent::None {
                making.event = event;
                cx.request_repaint();
            }
            return;
        }
        if let Some(making) = doc.making_operator_mut() {
            let event = crate::operator_form::draw_operator_form(making, ui, cx.mode);
            if event != crate::operator_form::OperatorFormEvent::None {
                making.event = event;
                cx.request_repaint();
            }
            return;
        }
        // **The form of the operation being made**, when it has one: the
        // operation draws it, over its own draft, and says what it asked for.
        // The section adds the operation's name above it and draws no control
        // of its own, so how an operation asks stays that operation's.
        if let Some(making) = doc.making_mut() {
            if let Some(form) = making.form() {
                let sem = semantic(cx.mode.is_dark());
                ui.label(
                    egui::RichText::new(crate::operation_ui::title(making.spec.long_name))
                        .font(ui_font())
                        .color(chrome::colour(sem.text.primary)),
                );
                let (with, answer) = (making.with.clone(), making.answer.clone());
                let protocol_dir = making.protocol_dir.clone();
                let event = with.with_begin(|begin| {
                    let form_cx = crate::operation_ui::FormCx {
                        begin,
                        answer: answer.as_ref(),
                        other_tables: &with.other_tables,
                        protocol_dir: protocol_dir.as_deref(),
                        mode: cx.mode,
                    };
                    if let Some(patch) = making.patch.as_mut() {
                        crate::operation_ui::patch_rows::draw_form(
                            &mut making.draft,
                            patch,
                            ui,
                            &form_cx,
                        )
                    } else {
                        form(&mut making.draft, ui, &form_cx)
                    }
                });
                if event != crate::operation_ui::FormEvent::None {
                    making.form_event = event;
                    cx.request_repaint();
                }
                return;
            }
        }
        let Some(hand) = doc.operation_in_hand() else {
            return;
        };
        let field = doc.foot_asking().map(|(field, _)| field);
        let mode = cx.mode;
        let sem = semantic(mode.is_dark());
        let primary = chrome::colour(sem.text.primary);
        let secondary = chrome::colour(sem.text.secondary);

        // Draw straight into the Inspector section's own scroll area rather
        // than nesting a second ScrollArea here (matching `Step` in
        // `docs/inspector.md`), avoiding inner-viewport clipping and
        // overlapping scroll bars.
        ui.label(
            egui::RichText::new(crate::operation_ui::title(hand.long_name))
                .font(ui_font())
                .color(primary),
        );
        let description = match doc.described() {
            Described::Ready(d) => d,
            Described::Reading | Described::Nothing => {
                ui.label(
                    egui::RichText::new(format!(
                        "Reading arc's description of {}\u{2026}",
                        hand.long_name
                    ))
                    .font(ui_font())
                    .color(secondary),
                );
                return;
            }
            Described::Missing(why) => {
                ui.label(
                    egui::RichText::new(format!("No description of {}: {why}", hand.long_name))
                        .font(ui_font())
                        .color(secondary),
                );
                return;
            }
        };
        prose_label(ui, mode, &description.summary);

        ui.add_space(spacing::SPACE_4);
        caption(ui, mode, "TARGET");
        for role in &description.reads {
            let (value, from) = match role.kind.as_str() {
                "table" => (Some(hand.table.as_str()), hand.table_from),
                "column" => (hand.column.as_deref(), hand.column_from),
                _ => (None, ValueFrom::Asked),
            };
            row(
                ui,
                mode,
                &role.name,
                value,
                value.map(|_| from),
                &role.description,
            );
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, mode, "VALUES");
        for parameter in &description.parameters {
            // The field's own parameter reads as asked even while the
            // field holds nothing.
            let held = field.is_some_and(|f| parameter_of(f) == parameter.key);
            row(
                ui,
                mode,
                &parameter.key,
                hand.value.as_deref().filter(|_| held),
                held.then_some(ValueFrom::Asked),
                &parameter.description,
            );
            offered(ui, mode, parameter);
        }
    }
}

/// One span parsed from arc's markdown help prose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InlineSpan<'a> {
    Prose(&'a str),
    Code(&'a str),
}

/// Split `text` into plain prose and inline-code spans delimited by single
/// backticks (such as `` `ORDER BY` ``). Empty pairs and unmatched backticks
/// remain literal prose so nothing is dropped.
fn parse_inline_code(text: &str) -> Vec<InlineSpan<'_>> {
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('`') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('`') else {
            break;
        };
        if close == 0 {
            let split_at = open + 2;
            spans.push(InlineSpan::Prose(&rest[..split_at]));
            rest = &rest[split_at..];
            continue;
        }
        if open > 0 {
            spans.push(InlineSpan::Prose(&rest[..open]));
        }
        spans.push(InlineSpan::Code(&after_open[..close]));
        rest = &after_open[close + 1..];
    }
    if !rest.is_empty() {
        spans.push(InlineSpan::Prose(rest));
    }
    spans
}

/// `text` as the operation panel renders it, with inline markdown code
/// backticks stripped so rendered text reads naturally as prose and monospace
/// SQL spans.
#[must_use]
pub fn plain_prose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for span in parse_inline_code(text) {
        match span {
            InlineSpan::Prose(s) | InlineSpan::Code(s) => out.push_str(s),
        }
    }
    out
}

/// Render arc's help prose with inline `` `code` `` spans styled in monospace
/// and primary ink rather than showing raw markdown backticks.
fn prose_label(ui: &mut egui::Ui, mode: Mode, text: &str) {
    let sem = semantic(mode.is_dark());
    let prose_format = egui::TextFormat::simple(ui_font(), chrome::colour(sem.text.secondary));
    let code_format = egui::TextFormat::simple(mono_font(), chrome::colour(sem.text.primary));
    let mut job = egui::text::LayoutJob::default();
    for span in parse_inline_code(text) {
        match span {
            InlineSpan::Prose(s) => job.append(s, 0.0, prose_format.clone()),
            InlineSpan::Code(s) => job.append(s, 0.0, code_format.clone()),
        }
    }
    ui.label(job);
}

/// A small heading over a block of rows.
fn caption(ui: &mut egui::Ui, mode: Mode, text: &str) {
    let sem = semantic(mode.is_dark());
    ui.label(
        egui::RichText::new(text)
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// One thing the operation reads or takes: its name, the value brightfield
/// holds for it and where that came from, and arc's sentence for it.
fn row(
    ui: &mut egui::Ui,
    mode: Mode,
    name: &str,
    value: Option<&str>,
    from: Option<ValueFrom>,
    said: &str,
) {
    let sem = semantic(mode.is_dark());
    let muted = chrome::colour(sem.text.muted);
    ui.add_space(spacing::SPACE_2);
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 0.0;
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(name).font(ui_font()).color(muted));
            if let Some(value) = value {
                ui.label(
                    egui::RichText::new(value)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.primary)),
                );
            }
            if let Some(from) = from {
                ui.label(
                    egui::RichText::new(from.words())
                        .font(ui_font())
                        .color(muted),
                );
            }
        });
    });
    prose_label(ui, mode, said);
}

/// The words arc offers for a value, each with the sign it is written as.
fn offered(ui: &mut egui::Ui, mode: Mode, parameter: &Parameter) {
    if parameter.offered.is_empty() {
        return;
    }
    let sem = semantic(mode.is_dark());
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 0.0;
        ui.horizontal_wrapped(|ui| {
            for offer in &parameter.offered {
                ui.label(
                    egui::RichText::new(&offer.word)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.primary)),
                );
                ui.label(
                    egui::RichText::new(&offer.sign)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.muted)),
                );
                ui.add_space(spacing::SPACE_2);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_code_strips_paired_backticks_and_preserves_unmatched() {
        assert_eq!(
            parse_inline_code("Orders the rows of a table by a SQL `ORDER BY` clause."),
            vec![
                InlineSpan::Prose("Orders the rows of a table by a SQL "),
                InlineSpan::Code("ORDER BY"),
                InlineSpan::Prose(" clause."),
            ]
        );
        assert_eq!(
            plain_prose("Orders the rows of a table by a SQL `ORDER BY` clause."),
            "Orders the rows of a table by a SQL ORDER BY clause."
        );
        assert_eq!(
            plain_prose("Keeps `a` and `b` intact."),
            "Keeps a and b intact."
        );
        assert_eq!(
            plain_prose("Unmatched `backtick stays."),
            "Unmatched `backtick stays."
        );
    }
}
