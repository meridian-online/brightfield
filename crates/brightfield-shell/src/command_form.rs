//! **The command form**: recording a `command:` step from Brightfield's window.
//!
//! A `command:` step in arcform is a line of shell arc runs in the Protocol's
//! folder. It is in no catalogue, so arc describes no schema for it and has no
//! command that records one. This form asks for what such a step holds (its
//! name, the line, what it reads and produces, the programs the line starts
//! and whether what it prints is kept), turns the draft into the YAML list
//! item Save appends to the Protocol file through
//! [`crate::manifest_edit::write`], and checks that same text on each edit by
//! loading a Protocol of that one step through arc's loader.
//!
//! arc checks the line's shell syntax, and the programs it starts against the
//! ones the step names, when a run starts, and its library does not offer that
//! check. So a line the shell cannot read, or one that starts a program the
//! step does not name, is kept here and refused at Run in arc's words, and the
//! form's hint under the programs says so.
//!
//! Starting `add-command-step` (the Shape ribbon tab or the command palette)
//! opens the form in the inspector's Operation section. Nothing is previewed:
//! a command runs when the Protocol does.

use std::collections::BTreeSet;

use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};

use crate::design::Mode;
use crate::protocol::{mono_font, ui_font};

/// The registry verb that opens the command form.
pub const ADD_COMMAND_VERB: &str = "add-command-step";

/// The heading drawn over the command form in the inspector's Operation section.
pub const COMMAND_TITLE: &str = "Run a command";

/// The line under the heading: what a command is, and what to reach for first.
pub const NOTICE: &str = "A command runs on your Mac outside Brightfield's checks. Use a SQL step or an operation where one does the work.";

/// The hint under the programs the command uses: which programs to name, what
/// a run refuses, and what naming a program changes about later runs.
pub const PROGRAMS_HINT: &str = "Name each program the command starts, apart from the shell's own commands and the basic file commands such as cp, mv and mkdir. Run refuses a step that starts a program it does not name, and a line the shell cannot read. A step that names its programs is skipped on a later run until its command, what it reads, what it produces or one of its programs changes.";

/// The step name a new command step is offered, made free of the Protocol's
/// own before the form opens.
const DEFAULT_NAME: &str = "run_command";

/// Rows a list shows before it scrolls, so the fields under it stay in reach.
const ROWS_BEFORE_SCROLL: usize = 4;

/// The most height a scrolling list takes.
const LIST_MAX_HEIGHT: f32 = 160.0;

/// The editable state of a `command:` step being made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandDraft {
    /// The step's name in the Protocol file.
    pub name: String,
    /// What the step is for, in one line. Blank writes none.
    pub description: String,
    /// The command line. It may span lines.
    pub command: String,
    /// What the command reads: tables and files, as the step declares them.
    pub reads: Vec<String>,
    /// What the command produces: files, as the step declares them.
    pub produces: Vec<String>,
    /// The programs the command starts, each by the name it is called by.
    pub programs: Vec<String>,
    /// Whether what the command prints is kept for the steps after it.
    pub keep_output: bool,
    /// The name what it prints is kept under, read while
    /// [`Self::keep_output`] is set.
    pub output: String,
}

/// The entries of `list` that say something: each trimmed, a blank one left
/// out, and one given twice read once, in the order first given.
fn listed(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in list {
        let entry = entry.trim();
        if !entry.is_empty() && !out.iter().any(|held| held == entry) {
            out.push(entry.to_string());
        }
    }
    out
}

impl CommandDraft {
    /// A new draft, its step name free of `taken`.
    #[must_use]
    pub fn begin(taken: &BTreeSet<String>) -> Self {
        let taken: Vec<String> = taken.iter().cloned().collect();
        Self {
            name: crate::operator_ui::unique_step_name(DEFAULT_NAME, &taken),
            ..Self::default()
        }
    }

    /// What the step declares it reads.
    #[must_use]
    pub fn declared_reads(&self) -> Vec<String> {
        listed(&self.reads)
    }

    /// What the step declares it produces.
    #[must_use]
    pub fn declared_produces(&self) -> Vec<String> {
        listed(&self.produces)
    }

    /// The programs the step names.
    #[must_use]
    pub fn declared_programs(&self) -> Vec<String> {
        listed(&self.programs)
    }

    /// The name what the command prints is kept under, when it is kept.
    #[must_use]
    pub fn declared_output(&self) -> Option<&str> {
        self.keep_output.then(|| self.output.trim())
    }

    /// The step as a YAML mapping, its keys in the order a reader of the
    /// Protocol file meets them: the name, the description, the command, what
    /// it reads and produces, a `tool:` precondition for each program, known
    /// by the contents of the file its name finds, and the name its output is
    /// kept under. A key with no value to write is left out.
    fn mapping(&self) -> serde_yaml::Mapping {
        use serde_yaml::{Mapping, Value};
        let names =
            |list: Vec<String>| Value::Sequence(list.into_iter().map(Value::String).collect());
        let mut step = Mapping::new();
        step.insert("name".into(), self.name.trim().into());
        let description = self.description.trim();
        if !description.is_empty() {
            step.insert("description".into(), description.into());
        }
        step.insert("command".into(), self.command.trim().into());
        let reads = self.declared_reads();
        if !reads.is_empty() {
            step.insert("depends_on".into(), names(reads));
        }
        let produces = self.declared_produces();
        if !produces.is_empty() {
            step.insert("produces".into(), names(produces));
        }
        let programs = self.declared_programs();
        if !programs.is_empty() {
            let tools = programs
                .into_iter()
                .map(|program| {
                    let mut tool = Mapping::new();
                    tool.insert("name".into(), program.into());
                    // The program is known by the bytes of the file its name
                    // finds, since a version question is one some programs do
                    // not answer (`wc --version` fails on a Mac), and arc
                    // refuses the run when it gets no answer.
                    tool.insert("contents".into(), true.into());
                    let mut precondition = Mapping::new();
                    precondition.insert("tool".into(), Value::Mapping(tool));
                    Value::Mapping(precondition)
                })
                .collect();
            step.insert("preconditions".into(), Value::Sequence(tools));
        }
        if let Some(output) = self.declared_output() {
            step.insert("output".into(), output.into());
        }
        step
    }

    /// **The step as the YAML list item Save appends to the Protocol file's
    /// steps**, each line `indent` in, which is how far the file's own steps
    /// sit. The text is `serde_yaml`'s, so a value that needs quotes, or a
    /// command of several lines, is written as YAML writes it.
    ///
    /// # Errors
    ///
    /// Why the draft would not serialise.
    pub fn step_item(&self, indent: &str) -> Result<String, String> {
        let list = serde_yaml::Value::Sequence(vec![serde_yaml::Value::Mapping(self.mapping())]);
        let text = serde_yaml::to_string(&list)
            .map_err(|e| format!("the step {:?} will not be written as YAML: {e}", self.name))?;
        let mut item = String::with_capacity(text.len() + indent.len() * 8);
        for line in text.lines() {
            if !line.is_empty() {
                item.push_str(indent);
                item.push_str(line);
            }
            item.push('\n');
        }
        Ok(item)
    }

    /// The draft as the manifest step the graph is built from while the step
    /// is kept and in no file.
    ///
    /// # Errors
    ///
    /// Why the draft does not make a step.
    pub fn manifest_step(&self) -> Result<brightfield_protocol::Step, String> {
        serde_yaml::from_value(serde_yaml::Value::Mapping(self.mapping())).map_err(|e| {
            format!(
                "the command step {:?} will not make a manifest step: {e}",
                self.name
            )
        })
    }

    /// **What stops the draft being kept**, each fault under the field it is
    /// about. `taken` is each step and table name the Protocol holds, less the
    /// name of a kept step this form is correcting.
    ///
    /// The fields are asked first, in the form's own words. When they are in
    /// order, a Protocol of this one step is loaded through arc's loader, the
    /// one `arc run` reads a Protocol file with, and its refusal is given in
    /// arc's words
    /// (`the_loader_is_asked_and_its_refusal_is_in_arcs_words`).
    #[must_use]
    pub fn faults(&self, taken: &BTreeSet<String>) -> Vec<CommandFault> {
        let mut faults = Vec::new();
        let mut fault = |field, sentence: String| faults.push(CommandFault { field, sentence });
        let name = self.name.trim();
        if name.is_empty() {
            fault(CommandField::Name, "Step name is required.".to_string());
        } else if name.contains(':') || name.chars().any(char::is_whitespace) {
            fault(
                CommandField::Name,
                "Step name cannot contain spaces or ':'.".to_string(),
            );
        } else if taken.iter().any(|held| held.eq_ignore_ascii_case(name)) {
            fault(
                CommandField::Name,
                format!("The Protocol already has a step named {name}."),
            );
        }
        if self.description.contains(['\n', '\r']) {
            fault(
                CommandField::Description,
                "Description must be one single line.".to_string(),
            );
        }
        if self.command.trim().is_empty() {
            fault(CommandField::Command, NEEDS_A_COMMAND.to_string());
        }
        if self
            .declared_programs()
            .iter()
            .any(|program| program.contains('/') || program.chars().any(char::is_whitespace))
        {
            fault(CommandField::Programs, PROGRAM_BY_NAME.to_string());
        }
        if self.declared_output().is_some_and(|output| {
            output.is_empty()
                || !output
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
        }) {
            fault(CommandField::Output, OUTPUT_NAME.to_string());
        }
        if faults.is_empty() {
            if let Err(why) = self.loads() {
                faults.push(CommandFault {
                    field: CommandField::Step,
                    sentence: why,
                });
            }
        }
        faults
    }

    /// Load a Protocol holding this step alone through arc's loader.
    fn loads(&self) -> Result<(), String> {
        let item = self.step_item("  ")?;
        let text = format!("name: command_step\nengine: duckdb\nsteps:\n{item}");
        brightfield_protocol::parse_manifest_str(&text)
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

/// What the form says of a draft with no command line.
pub const NEEDS_A_COMMAND: &str = "Run a command needs a command line.";

/// What the form says of a program given as a path, or as several words.
pub const PROGRAM_BY_NAME: &str = "Name a program as the command calls it, such as python3. A program at a path is added in the Protocol's file.";

/// What the form says of kept output with no name, or a name later steps
/// could not read it under.
pub const OUTPUT_NAME: &str =
    "Give what the command prints a name of letters, digits and underscores.";

/// The part of the form a fault is drawn under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandField {
    /// The step's name.
    Name,
    /// The one-line description.
    Description,
    /// The command line.
    Command,
    /// The programs the command uses.
    Programs,
    /// The name its output is kept under.
    Output,
    /// The step as a whole, as arc's loader refused it.
    Step,
}

/// One thing that stops a draft being kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandFault {
    /// Where it is drawn.
    pub field: CommandField,
    /// What it says: the form's own sentence, or arc's.
    pub sentence: String,
}

/// What the command form asked the host window to do on this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommandFormEvent {
    /// Nothing.
    #[default]
    None,
    /// One or more fields changed.
    Changed,
    /// Keep the step as one not yet saved.
    Keep,
    /// Drop the form without keeping.
    Cancel,
}

/// The command form held on [`crate::app::ChartDoc`] while open.
#[derive(Clone, Debug)]
pub struct MakingCommand {
    /// The editable draft.
    pub draft: CommandDraft,
    /// The kept step this form corrects in place, by its name, which the form
    /// then holds fixed.
    pub corrects: Option<String>,
    /// Each step and table name the Protocol held when the form opened, less
    /// [`Self::corrects`].
    taken: BTreeSet<String>,
    /// The draft the faults below were found in.
    checked: Option<CommandDraft>,
    /// What stops [`Self::checked`] being kept.
    faults: Vec<CommandFault>,
    /// Event raised on the last frame the form drew.
    pub event: CommandFormEvent,
    /// Whether the form has handed the keyboard to its command field yet.
    initial_focus_done: bool,
}

impl MakingCommand {
    /// Open the form on `draft`, over a Protocol holding the names `taken`.
    /// `corrects` names the kept step the draft was read back from, when it
    /// was.
    #[must_use]
    pub fn open(
        draft: CommandDraft,
        mut taken: BTreeSet<String>,
        corrects: Option<String>,
    ) -> Self {
        if let Some(own) = &corrects {
            taken.retain(|held| !held.eq_ignore_ascii_case(own));
        }
        let mut making = Self {
            draft,
            corrects,
            taken,
            checked: None,
            faults: Vec::new(),
            event: CommandFormEvent::None,
            initial_focus_done: false,
        };
        making.revalidate();
        making
    }

    /// Check the draft again if it has changed since it was last checked, so
    /// the faults are those of the draft as it stands however it was edited.
    pub fn revalidate(&mut self) {
        if self.checked.as_ref() == Some(&self.draft) {
            return;
        }
        self.faults = self.draft.faults(&self.taken);
        self.checked = Some(self.draft.clone());
    }

    /// What stops the draft, as last checked, being kept.
    #[must_use]
    pub fn faults(&self) -> &[CommandFault] {
        &self.faults
    }

    /// The first fault, for the status band.
    #[must_use]
    pub fn first_fault(&self) -> Option<&str> {
        self.faults.first().map(|fault| fault.sentence.as_str())
    }

    /// Whether the draft, as last checked, may be kept.
    #[must_use]
    pub fn can_keep(&self) -> bool {
        self.checked.as_ref() == Some(&self.draft) && self.faults.is_empty()
    }

    fn faults_under(&self, field: CommandField) -> impl Iterator<Item = &str> {
        self.faults
            .iter()
            .filter(move |fault| fault.field == field)
            .map(|fault| fault.sentence.as_str())
    }
}

/// Stable widget id of the step name field.
#[must_use]
pub fn name_id() -> egui::Id {
    egui::Id::new("command-form-name")
}

/// Stable widget id of the description field.
#[must_use]
pub fn description_id() -> egui::Id {
    egui::Id::new("command-form-description")
}

/// Stable widget id of the command line's editor.
#[must_use]
pub fn command_id() -> egui::Id {
    egui::Id::new("command-form-command")
}

/// Stable widget id of the field for the name the output is kept under.
#[must_use]
pub fn output_id() -> egui::Id {
    egui::Id::new("command-form-output")
}

/// What the form says under the name its output is kept under: how a later
/// step reads it, which is by a variable named after it.
#[must_use]
pub fn output_hint(output: &str) -> String {
    format!(
        "The steps after this one read it as $ARC_PARAM_{}.",
        output.trim().to_uppercase()
    )
}

/// The inks and fonts the form draws with.
struct Style {
    font: egui::FontId,
    code: egui::FontId,
    primary: egui::Color32,
    secondary: egui::Color32,
    muted: egui::Color32,
    critical: egui::Color32,
}

impl Style {
    fn new(mode: Mode) -> Self {
        let sem = semantic(mode.is_dark());
        Self {
            font: ui_font(),
            code: mono_font(),
            primary: chrome::colour(sem.text.primary),
            secondary: chrome::colour(sem.text.secondary),
            muted: chrome::colour(sem.text.muted),
            critical: chrome::tone_colour(Tone::Critical, mode),
        }
    }

    fn label(&self, ui: &mut egui::Ui, text: &str) {
        ui.label(
            egui::RichText::new(text)
                .font(self.font.clone())
                .color(self.secondary),
        );
    }

    fn hint(&self, ui: &mut egui::Ui, text: &str) {
        ui.label(
            egui::RichText::new(text)
                .font(self.font.clone())
                .color(self.muted),
        );
    }

    fn fault(&self, ui: &mut egui::Ui, text: &str) {
        ui.label(
            egui::RichText::new(text)
                .font(self.font.clone())
                .color(self.critical),
        );
    }
}

/// One of the form's three lists.
struct List<'a> {
    /// Its heading.
    label: &'static str,
    /// What an empty row says it takes.
    row_hint: &'static str,
    /// The salt of its rows' ids.
    salt: &'static str,
    entries: &'a mut Vec<String>,
}

/// Draw `list`: a row for each entry with a button that takes it out, and a
/// button that adds a row. Answers whether it changed.
fn draw_list(ui: &mut egui::Ui, style: &Style, list: List<'_>) -> bool {
    let List {
        label,
        row_hint,
        salt,
        entries,
    } = list;
    let mut changed = false;
    let mut remove = None;
    ui.add_space(spacing::SPACE_2);
    style.label(ui, label);
    let scrolls = entries.len() > ROWS_BEFORE_SCROLL;
    let mut rows = |ui: &mut egui::Ui| {
        for (at, entry) in entries.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let before = entry.clone();
                egui::TextEdit::singleline(entry)
                    .id(egui::Id::new((salt, at)))
                    .font(style.code.clone())
                    .text_color(style.primary)
                    .hint_text(row_hint)
                    .desired_width(ui.available_width() - spacing::SPACE_6)
                    .show(ui);
                changed |= *entry != before;
                if ui
                    .button(egui::RichText::new("\u{d7}").font(style.font.clone()))
                    .clicked()
                {
                    remove = Some(at);
                }
            });
        }
    };
    if scrolls {
        egui::ScrollArea::vertical()
            .id_salt((salt, "rows"))
            .max_height(LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, rows);
    } else {
        rows(ui);
    }
    if let Some(at) = remove {
        entries.remove(at);
        changed = true;
    }
    if ui
        .push_id((salt, "add"), |ui| {
            ui.button(egui::RichText::new("+ Add entry").font(style.font.clone()))
        })
        .inner
        .clicked()
    {
        entries.push(String::new());
        changed = true;
    }
    changed
}

/// Draw the command form inside the inspector's Operation section.
pub fn draw_command_form(
    making: &mut MakingCommand,
    ui: &mut egui::Ui,
    mode: Mode,
) -> CommandFormEvent {
    let style = Style::new(mode);
    // The draft may have been set from outside a frame, as a test sets it.
    making.revalidate();
    let mut changed = false;
    let mut event = CommandFormEvent::None;

    ui.label(
        egui::RichText::new(COMMAND_TITLE)
            .font(style.font.clone())
            .color(style.primary),
    );
    style.hint(ui, NOTICE);

    if !making.initial_focus_done {
        making.initial_focus_done = true;
        ui.memory_mut(|m| m.request_focus(command_id()));
    }

    ui.add_space(spacing::SPACE_2);
    style.label(ui, "Step name");
    if making.corrects.is_some() {
        ui.label(
            egui::RichText::new(&making.draft.name)
                .font(style.code.clone())
                .color(style.muted),
        );
    } else {
        let before = making.draft.name.clone();
        egui::TextEdit::singleline(&mut making.draft.name)
            .id(name_id())
            .font(style.code.clone())
            .text_color(style.primary)
            .desired_width(f32::INFINITY)
            .show(ui);
        changed |= making.draft.name != before;
    }
    for fault in making.faults_under(CommandField::Name) {
        style.fault(ui, fault);
    }

    ui.add_space(spacing::SPACE_2);
    style.label(ui, "Description");
    let before = making.draft.description.clone();
    egui::TextEdit::singleline(&mut making.draft.description)
        .id(description_id())
        .font(style.font.clone())
        .text_color(style.primary)
        .hint_text("Optional one-line note")
        .desired_width(f32::INFINITY)
        .show(ui);
    changed |= making.draft.description != before;
    for fault in making.faults_under(CommandField::Description) {
        style.fault(ui, fault);
    }

    ui.add_space(spacing::SPACE_2);
    style.label(ui, "Command");
    let before = making.draft.command.clone();
    egui::TextEdit::multiline(&mut making.draft.command)
        .id(command_id())
        .font(style.code.clone())
        .text_color(style.primary)
        .desired_width(f32::INFINITY)
        .desired_rows(3)
        .lock_focus(false)
        .show(ui);
    changed |= making.draft.command != before;
    for fault in making.faults_under(CommandField::Command) {
        style.fault(ui, fault);
    }

    changed |= draw_list(
        ui,
        &style,
        List {
            label: "What it reads",
            row_hint: "A table or a file, such as data/in.csv",
            salt: "command-form-reads",
            entries: &mut making.draft.reads,
        },
    );
    changed |= draw_list(
        ui,
        &style,
        List {
            label: "What it produces",
            row_hint: "A file, such as build/out.csv",
            salt: "command-form-produces",
            entries: &mut making.draft.produces,
        },
    );
    changed |= draw_list(
        ui,
        &style,
        List {
            label: "Programs it uses",
            row_hint: "A program's name, such as python3",
            salt: "command-form-programs",
            entries: &mut making.draft.programs,
        },
    );
    for fault in making.faults_under(CommandField::Programs) {
        style.fault(ui, fault);
    }
    style.hint(ui, PROGRAMS_HINT);

    ui.add_space(spacing::SPACE_2);
    let before = making.draft.keep_output;
    ui.checkbox(
        &mut making.draft.keep_output,
        egui::RichText::new("Keep what the command prints")
            .font(style.font.clone())
            .color(style.secondary),
    );
    changed |= making.draft.keep_output != before;
    if making.draft.keep_output {
        style.label(ui, "Name it is kept under");
        let before = making.draft.output.clone();
        egui::TextEdit::singleline(&mut making.draft.output)
            .id(output_id())
            .font(style.code.clone())
            .text_color(style.primary)
            .desired_width(f32::INFINITY)
            .show(ui);
        changed |= making.draft.output != before;
        let mut faulted = false;
        for fault in making.faults_under(CommandField::Output) {
            style.fault(ui, fault);
            faulted = true;
        }
        if !faulted && !making.draft.output.trim().is_empty() {
            style.hint(ui, &output_hint(&making.draft.output));
        }
    }

    // arc's refusal of the step as a whole, in its words.
    for fault in making.faults_under(CommandField::Step) {
        ui.add_space(spacing::SPACE_2);
        style.fault(ui, fault);
    }

    ui.add_space(spacing::SPACE_3);
    ui.horizontal(|ui| {
        if ui
            .button(egui::RichText::new("Keep step").font(style.font.clone()))
            .clicked()
        {
            event = CommandFormEvent::Keep;
        }
        if ui
            .button(egui::RichText::new("Cancel").font(style.font.clone()))
            .clicked()
        {
            event = CommandFormEvent::Cancel;
        }
    });
    style.hint(ui, "\u{2318}\u{21b5} keep \u{b7} Esc cancel");

    if changed {
        making.revalidate();
    }
    if event != CommandFormEvent::None {
        event
    } else if changed {
        CommandFormEvent::Changed
    } else {
        CommandFormEvent::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(command: &str) -> CommandDraft {
        CommandDraft {
            name: "copy_rows".to_string(),
            command: command.to_string(),
            ..CommandDraft::default()
        }
    }

    fn none_taken() -> BTreeSet<String> {
        BTreeSet::new()
    }

    /// The step a draft's list item reads back as, through arc's loader.
    fn read_back(draft: &CommandDraft, indent: &str) -> brightfield_protocol::Step {
        let item = draft.step_item(indent).expect("a list item");
        let text = format!("name: p\nengine: duckdb\nsteps:\n{item}");
        let manifest = brightfield_protocol::parse_manifest_str(&text)
            .unwrap_or_else(|e| panic!("arc loads the item: {e}\n{text}"));
        manifest
            .top_level_steps()
            .first()
            .cloned()
            .expect("one step")
    }

    #[test]
    fn a_new_draft_takes_a_name_the_protocol_does_not_hold() {
        let taken = BTreeSet::from(["run_command".to_string(), "base".to_string()]);
        assert_eq!(CommandDraft::begin(&taken).name, "run_command_2");
        assert_eq!(CommandDraft::begin(&none_taken()).name, "run_command");
    }

    #[test]
    fn the_list_item_reads_back_as_the_step_the_draft_describes() {
        let draft = CommandDraft {
            name: "stage_rows".to_string(),
            description: "  Copy the rows: a note with a colon  ".to_string(),
            command: "cp data/in.csv build/out.csv".to_string(),
            reads: vec![
                " data/in.csv ".to_string(),
                String::new(),
                "data/in.csv".to_string(),
            ],
            produces: vec!["build/out.csv".to_string()],
            programs: Vec::new(),
            keep_output: false,
            // Left out while what it prints is not kept.
            output: "rows".to_string(),
        };
        for indent in ["", "  ", "    "] {
            let step = read_back(&draft, indent);
            assert_eq!(step.name, "stage_rows");
            assert_eq!(
                step.description.as_deref(),
                Some("Copy the rows: a note with a colon")
            );
            assert_eq!(
                step.command.as_deref(),
                Some("cp data/in.csv build/out.csv")
            );
            assert_eq!(step.depends_on, ["data/in.csv"]);
            assert_eq!(step.produces, ["build/out.csv"]);
            assert!(step.preconditions.is_empty());
            assert_eq!(step.output, None);
        }
        assert!(draft.faults(&none_taken()).is_empty());
    }

    #[test]
    fn a_command_of_several_lines_and_quotes_reads_back_as_typed() {
        let command = "mkdir -p build\ncp \"data/in file.csv\" build/out.csv # staged: yes";
        let step = read_back(&draft(command), "  ");
        assert_eq!(step.command.as_deref(), Some(command));
    }

    #[test]
    fn each_program_named_is_a_tool_the_step_declares() {
        let mut draft = draft("python3 scripts/tidy.py && jq . out.json");
        draft.programs = vec!["python3".to_string(), " jq ".to_string()];
        let step = read_back(&draft, "  ");
        let tools: Vec<(Option<String>, Option<String>, bool)> = step
            .preconditions
            .iter()
            .map(|precondition| match precondition {
                arc::spec::Precondition::Tool { tool } => {
                    (tool.name.clone(), tool.version.clone(), tool.contents)
                }
                other => panic!("a tool precondition, not {other:?}"),
            })
            .collect();
        assert_eq!(
            tools,
            [
                (Some("python3".to_string()), None, true),
                (Some("jq".to_string()), None, true)
            ]
        );
        assert!(draft.faults(&none_taken()).is_empty());
    }

    /// A step written by hand, or saved by an earlier Brightfield, that asks a
    /// program its version still loads and reads as a command step, its
    /// version line as written.
    #[test]
    fn a_saved_step_that_asks_a_programs_version_still_reads() {
        let text = "name: p\nengine: duckdb\nsteps:\n  - name: count_lines\n    \
                    command: wc -l in.csv\n    preconditions:\n      - tool:\n          \
                    name: python3\n          version: $ARC_TOOL --version\n";
        let manifest = brightfield_protocol::parse_manifest_str(text).expect("arc loads it");
        let step = &manifest.top_level_steps()[0];
        match &step.preconditions[0] {
            arc::spec::Precondition::Tool { tool } => {
                assert_eq!(tool.version.as_deref(), Some("$ARC_TOOL --version"));
                assert!(!tool.contents);
            }
            other => panic!("a tool precondition, not {other:?}"),
        }
        let read = crate::generated::parse_command_step(step).expect("a command step");
        assert_eq!(read.argument, "wc -l in.csv");
    }

    #[test]
    fn kept_output_is_written_under_its_name() {
        let mut draft = draft("echo 3");
        draft.keep_output = true;
        draft.output = "row_count".to_string();
        assert_eq!(read_back(&draft, "  ").output.as_deref(), Some("row_count"));
        assert_eq!(
            output_hint(&draft.output),
            "The steps after this one read it as $ARC_PARAM_ROW_COUNT."
        );
        assert!(draft.faults(&none_taken()).is_empty());

        for bad in ["", "  ", "row count", "rows-kept"] {
            draft.output = bad.to_string();
            let faults = draft.faults(&none_taken());
            assert_eq!(
                faults,
                [CommandFault {
                    field: CommandField::Output,
                    sentence: OUTPUT_NAME.to_string()
                }],
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_blank_command_a_taken_name_and_a_program_at_a_path_are_faults() {
        let under =
            |draft: &CommandDraft, taken: &BTreeSet<String>| -> Vec<(CommandField, String)> {
                draft
                    .faults(taken)
                    .into_iter()
                    .map(|fault| (fault.field, fault.sentence))
                    .collect()
            };
        assert_eq!(
            under(&draft("  \n "), &none_taken()),
            [(CommandField::Command, NEEDS_A_COMMAND.to_string())]
        );

        let taken = BTreeSet::from(["Copy_Rows".to_string()]);
        assert_eq!(
            under(&draft("cp a b"), &taken),
            [(
                CommandField::Name,
                "The Protocol already has a step named copy_rows.".to_string()
            )]
        );

        let mut named = draft("cp a b");
        named.name = "copy rows".to_string();
        assert_eq!(
            under(&named, &none_taken()),
            [(
                CommandField::Name,
                "Step name cannot contain spaces or ':'.".to_string()
            )]
        );
        named.name = String::new();
        assert_eq!(
            under(&named, &none_taken()),
            [(CommandField::Name, "Step name is required.".to_string())]
        );

        let mut at_a_path = draft("./bin/tidy data.csv");
        at_a_path.programs = vec!["./bin/tidy".to_string()];
        assert_eq!(
            under(&at_a_path, &none_taken()),
            [(CommandField::Programs, PROGRAM_BY_NAME.to_string())]
        );

        let mut two_lines = draft("cp a b");
        two_lines.description = "one\ntwo".to_string();
        assert_eq!(
            under(&two_lines, &none_taken()),
            [(
                CommandField::Description,
                "Description must be one single line.".to_string()
            )]
        );
    }

    #[test]
    fn the_loader_is_asked_and_its_refusal_is_in_arcs_words() {
        // The form's own check of the name comes first, so the loader is asked
        // directly here about a name it refuses.
        let mut named = draft("cp a b");
        named.name = "copy:rows".to_string();
        let why = named.loads().expect_err("arc refuses a colon in a name");
        assert!(why.contains("a step name cannot contain ':'"), "{why}");
        assert!(draft("cp a b").loads().is_ok());
    }

    #[test]
    fn the_form_checks_a_draft_changed_outside_a_frame_before_it_may_be_kept() {
        let mut making = MakingCommand::open(draft("cp a b"), none_taken(), None);
        assert!(making.can_keep());
        making.draft.command.clear();
        assert!(!making.can_keep(), "not checked since it changed");
        making.revalidate();
        assert_eq!(making.first_fault(), Some(NEEDS_A_COMMAND));
        making.draft.command = "cp a b".to_string();
        making.revalidate();
        assert!(making.can_keep());
    }

    #[test]
    fn a_form_correcting_a_kept_step_may_keep_its_own_name() {
        let taken = BTreeSet::from(["copy_rows".to_string(), "base".to_string()]);
        let fresh = MakingCommand::open(draft("cp a b"), taken.clone(), None);
        assert!(!fresh.can_keep());
        let correcting = MakingCommand::open(draft("cp a b"), taken, Some("copy_rows".to_string()));
        assert!(correcting.can_keep(), "{:?}", correcting.first_fault());
    }

    #[test]
    fn the_manifest_step_holds_what_the_list_item_does() {
        let mut draft = draft("cp a b");
        draft.reads = vec!["a".to_string()];
        draft.produces = vec!["b".to_string()];
        let step = draft.manifest_step().expect("a step");
        assert_eq!(step.command.as_deref(), Some("cp a b"));
        assert_eq!(step.depends_on, ["a"]);
        assert_eq!(step.produces, ["b"]);
    }

    /// A kept command step and the same step read back from a Protocol file
    /// are one step among the generated steps: a command, its line the
    /// argument, reading and making no table a preview could load.
    #[test]
    fn a_kept_command_step_and_a_saved_one_read_as_the_same_generated_step() {
        use crate::generated::{parse_command_step, step_produced_table, StepEffect};
        let mut draft = draft("  cp a b  ");
        draft.reads = vec!["a".to_string()];
        draft.produces = vec!["b".to_string()];
        let saved = parse_command_step(&read_back(&draft, "  ")).expect("a command step");
        assert_eq!(saved.name, "copy_rows");
        assert_eq!(saved.effect, StepEffect::Command);
        assert_eq!(saved.argument, "cp a b");
        assert!(saved.reads.is_empty());
        assert_eq!(step_produced_table(&saved), None);

        let kept = crate::typed_sql::TypedStep {
            name: "copy_rows".to_string(),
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
        };
        assert_eq!(kept.as_generated(), saved);

        let sql: brightfield_protocol::Step =
            serde_yaml::from_str("name: base\nsql: models/base.sql\n").expect("a SQL step");
        assert!(
            parse_command_step(&sql).is_err(),
            "a SQL step is no command"
        );
    }
}
