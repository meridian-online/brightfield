//! The window's side of the command form ([`crate::command_form`]): opening
//! it in the inspector's Operation section, keeping its draft as a step not
//! yet saved, and dropping it.

use meridian_egui::{Notification, NotificationId, Severity};

use crate::command_form::{CommandDraft, CommandFormEvent, MakingCommand, ADD_COMMAND_VERB};
use crate::typed_sql::TypedStep;

use super::MeridianApp;

impl MeridianApp {
    /// The open `command:` step form, if any.
    #[must_use]
    pub fn making_command(&self) -> Option<&MakingCommand> {
        self.charts.doc.making_command()
    }

    /// Mutable access to the open `command:` step form, if any.
    pub fn making_command_mut(&mut self) -> Option<&mut MakingCommand> {
        self.charts.doc.making_command_mut()
    }

    /// **Open the command form in the inspector's Operation section**, on a
    /// new draft, or on the kept command step selected in the sidebar, to
    /// correct it. Answers whether it opened; when it could not,
    /// [`Self::operation_said`] holds the sentence of the need the window does
    /// not meet, and a form already open is left as it was.
    pub fn start_command_form(&mut self, ctx: &egui::Context) -> bool {
        let unmet = self
            .availability_of(ADD_COMMAND_VERB)
            .as_ref()
            .and_then(brightfield_keys::Availability::missing)
            .map(str::to_owned);
        if let Some(why) = unmet {
            self.say_operation(ctx, why);
            return false;
        }
        if self.editable_protocol_dir().is_none() {
            self.say_operation(ctx, needs_a_protocol());
            return false;
        }
        self.close_open_forms(ctx);
        let taken = self.taken_step_names();
        let making = match self.kept_command_to_correct() {
            Some((name, draft)) => MakingCommand::open(draft, taken, Some(name)),
            None => MakingCommand::open(CommandDraft::begin(&taken), taken, None),
        };
        self.operation.clear_said();
        self.charts.doc.set_making_command(making);
        self.open_rail_on_form();
        ctx.request_repaint();
        true
    }

    /// The kept command step selected in the sidebar, as its name and the
    /// draft it was kept from.
    fn kept_command_to_correct(&self) -> Option<(String, CommandDraft)> {
        let selected = self.protocol.doc.model.removable_step()?;
        self.charts
            .doc
            .typed_steps()
            .iter()
            .find(|step| step.name == *selected)
            .and_then(|step| step.command.clone().map(|draft| (step.name.clone(), draft)))
    }

    /// Close the command form without keeping a step, and put the rail back.
    pub fn drop_command_form(&mut self, ctx: &egui::Context) {
        if self.charts.doc.take_making_command().is_none() {
            return;
        }
        self.restore_rail_after_ask();
        ctx.request_repaint();
    }

    /// Check the open command form and keep its draft as a `command:` step
    /// not yet saved, laid out from what it declares it reads and produces.
    /// Returns `true` if kept; otherwise the form stays open with the reason
    /// on the status band, or in a banner when a step it reads is being
    /// removed.
    pub fn keep_command_form(&mut self, ctx: &egui::Context) -> bool {
        let Some(making) = self.charts.doc.making_command_mut() else {
            return false;
        };
        making.revalidate();
        let making = making.clone();
        if let Some(fault) = making.first_fault() {
            self.say_operation(ctx, fault.to_string());
            return false;
        }
        if self.editable_protocol_dir().is_none() {
            self.say_operation(ctx, needs_a_protocol());
            return false;
        }
        let name = making
            .corrects
            .clone()
            .unwrap_or_else(|| making.draft.name.trim().to_string());
        // The names are asked again as the Protocol stands now, which may hold
        // a step it did not when the form opened.
        if making.corrects.is_none()
            && self
                .taken_step_names()
                .iter()
                .any(|held| held.eq_ignore_ascii_case(&name))
        {
            self.say_operation(
                ctx,
                format!("The Protocol already has a step named {name}."),
            );
            return false;
        }
        let mut draft = making.draft;
        draft.name.clone_from(&name);
        let reads: Vec<String> = draft
            .declared_reads()
            .iter()
            .map(|read| read.to_lowercase())
            .collect();
        let reads_removed: Vec<String> = {
            let model = &self.protocol.doc.model;
            self.charts
                .doc
                .removing_steps()
                .into_iter()
                .filter(|step| model.tables_of_step(step).iter().any(|t| reads.contains(t)))
                .collect()
        };
        if !reads_removed.is_empty() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("remove-step"),
                    Severity::Warning,
                    "This step was not kept",
                )
                .body(super::typed::reads_removed_sentence(&reads_removed)),
            );
            ctx.request_repaint();
            return false;
        }
        if making.corrects.is_some() {
            if !self.charts.doc.replace_command(&name, draft) {
                self.say_operation(ctx, format!("{name} is no longer a kept step."));
                return false;
            }
        } else {
            self.charts.doc.keep_typed(TypedStep {
                name: name.clone(),
                statement: String::new(),
                reads: draft.declared_reads(),
                rows: None,
                operation: None,
                check: None,
                patch: None,
                operator: None,
                join_config: None,
                command: Some(draft),
                destination: None,
                extensions: Vec::new(),
            });
        }
        self.drop_command_form(ctx);
        self.lay_out_typed_steps();
        self.protocol.doc.model.select_step_output(&name);
        self.say_operation(
            ctx,
            format!("Kept {name} \u{b7} {} to record", self.save_words()),
        );
        true
    }

    /// Answer the open command form's buttons, and close it when a field at
    /// the grid's foot asks instead.
    pub(super) fn command_form_frame(&mut self, ctx: &egui::Context) {
        let Some(making) = self.charts.doc.making_command_mut() else {
            return;
        };
        match std::mem::take(&mut making.event) {
            CommandFormEvent::Keep => {
                self.keep_command_form(ctx);
            }
            CommandFormEvent::Cancel => self.drop_command_form(ctx),
            CommandFormEvent::None | CommandFormEvent::Changed => {
                if self.charts.doc.foot_asking().is_some() {
                    self.drop_command_form(ctx);
                }
            }
        }
    }
}

/// What the form says where the window holds no Protocol it may write to.
fn needs_a_protocol() -> String {
    format!(
        "{} needs a Protocol you can edit. Open a data file or a trusted Protocol folder.",
        crate::command_form::COMMAND_TITLE
    )
}
