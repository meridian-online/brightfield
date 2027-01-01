//! **A step's own settings**: what a step holds beside its SQL, command or
//! operator. Its description, how often it is tried again, its time limit and
//! when it is skipped.
//!
//! [`StepSettings`] reads them from the manifest's text, [`MakingSettings`] is
//! the form that edits them in the inspector's Operation section, and
//! [`MakingSettings::edits`] turns what the form holds into arc's own edits,
//! which [`crate::manifest_edit::write`] applies. Only what the reader changed
//! is edited, so a comment inside a step, and a key the form does not draw
//! (`retry.jitter`, `retry.on`), stay as they are.

use arc::spec::{PathPart, Precondition, SpecEdit};
use brightfield_protocol::contract_graph::StepView;
use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use serde_yaml::Value;

use crate::design::Mode;
use crate::edition::{Capability, Edition};
use crate::manifest_edit::step_path_in;
use crate::operation::{steps_sequence_indent, yaml_scalar};
use crate::protocol::ui_font;

/// The keys this module reads and writes on a step.
pub(crate) const SETTING_KEYS: [&str; 4] = ["description", "retry", "timeout_sec", "preconditions"];

/// The Step section's button that opens [`MakingSettings`].
pub const STEP_SETTINGS: &str = "Step settings";

/// The heading over a step's settings in the Step section.
pub const SETTINGS_LABEL: &str = "Settings";

/// Seconds arc waits before the second attempt when a retry names none.
const DEFAULT_WAIT: f64 = 2.0;

/// How many times `retry.backoff_sec` arc waits before the second attempt. It
/// doubles the wait at each attempt and counts the first, which waits for
/// nothing. The form asks for the wait itself and writes the half.
const WAIT_PER_BACKOFF: f64 = 2.0;

/// A step's settings as its manifest holds them.
#[derive(Clone, Debug, PartialEq)]
pub struct StepSettings {
    /// The step.
    pub step: String,
    /// The block holding this step, when it is inside one.
    block: Option<String>,
    /// What each of [`SETTING_KEYS`] holds as written, a key with no value as null.
    raw: serde_yaml::Mapping,
    /// The attempts the Protocol's `defaults.retry` gives a step with no retry of its own.
    inherited: Option<u32>,
    /// The longest arc waits between attempts, when the retry caps it.
    longest_wait: Option<f64>,
    /// What [`runs_every_time`] answers for the step
    /// (`an_operator_arc_always_runs_is_not_said_to_be_skipped`).
    always_runs: bool,
    /// What the settings say, as the form starts from.
    pub(crate) says: Says,
}

/// What a step's settings say, however the file spells them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Says {
    description: String,
    attempts: Option<u32>,
    /// Seconds before the second attempt; `None` exactly when `attempts` is.
    wait: Option<f64>,
    limit: Option<f64>,
    skip: Vec<SkipWhen>,
}

/// One of a step's preconditions. arc skips the step when all of them hold.
#[derive(Clone, Debug, PartialEq)]
pub enum SkipWhen {
    /// The file at `path` was modified within `period`.
    Recent {
        /// The file, relative to the Protocol's folder.
        path: String,
        /// How long ago at most, such as `24h`.
        period: String,
    },
    /// The downloaded file at `path` still matches its source.
    Unchanged {
        /// The file, relative to the Protocol's folder.
        path: String,
    },
    /// `command` exits 0.
    Command {
        /// The shell command.
        command: String,
    },
    /// A tool is the one the step last ran with. The form shows it and can
    /// remove it, but does not edit it.
    Tool {
        /// The precondition as written.
        written: Value,
        /// The tool's name, path or variable.
        tool: String,
    },
}

impl SkipWhen {
    fn read(precondition: &Precondition) -> Self {
        match precondition {
            Precondition::ModifiedAfter { modified_after } => Self::Recent {
                path: modified_after.path.clone(),
                period: modified_after.period.clone(),
            },
            Precondition::Fresh { fresh } => Self::Unchanged {
                path: fresh.path.clone(),
            },
            Precondition::Command { command } => Self::Command {
                command: command.clone(),
            },
            Precondition::Tool { tool } => Self::Tool {
                written: serde_yaml::to_value(precondition).unwrap_or(Value::Null),
                tool: [&tool.name, &tool.path, &tool.env]
                    .into_iter()
                    .flatten()
                    .next()
                    .cloned()
                    .unwrap_or_default(),
            },
        }
    }

    /// The precondition on one line of YAML, or `None` for one the form cannot write.
    fn yaml(&self) -> Option<String> {
        Some(match self {
            Self::Recent { path, period } => format!(
                "{{modified_after: {{path: {}, period: {}}}}}",
                yaml_scalar(path),
                yaml_scalar(period)
            ),
            Self::Unchanged { path } => format!("{{fresh: {{path: {}}}}}", yaml_scalar(path)),
            Self::Command { command } => format!("{{command: {}}}", yaml_scalar(command)),
            Self::Tool { .. } => return None,
        })
    }

    /// The condition in words, as the Step section lists it.
    fn words(&self) -> String {
        match self {
            Self::Recent { path, period } => format!("{path} changed in the last {period}"),
            Self::Unchanged { path } => format!("{path} still matches its source"),
            Self::Command { command } => format!("this command succeeds: {command}"),
            Self::Tool { tool, .. } => format!("{tool} is the version it last ran with"),
        }
    }

    /// What the form still needs for the condition, if anything.
    fn fault(&self) -> Option<&'static str> {
        match self {
            Self::Recent { path, .. } | Self::Unchanged { path } if path.trim().is_empty() => {
                Some("Name the file to look at, or remove the condition.")
            }
            Self::Recent { period, .. } if period.trim().is_empty() => {
                Some("Say how recent the file must be, such as 24h, or remove the condition.")
            }
            Self::Command { command } if command.trim().is_empty() => {
                Some("Write the command to try, or remove the condition.")
            }
            _ => None,
        }
    }

    fn trimmed(&self) -> Self {
        match self {
            Self::Recent { path, period } => Self::Recent {
                path: path.trim().to_string(),
                period: period.trim().to_string(),
            },
            Self::Unchanged { path } => Self::Unchanged {
                path: path.trim().to_string(),
            },
            Self::Command { command } => Self::Command {
                command: command.trim().to_string(),
            },
            Self::Tool { .. } => self.clone(),
        }
    }
}

/// `text` as one line, its line breaks and the space round them one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A number of seconds as the form and the file write it: `90`, `0.5`.
fn seconds(value: f64) -> String {
    format!("{value}")
}

/// Whether arc runs `step` every time, whatever conditions it holds: a check, a
/// measure, an operator whose effect lies outside the Protocol, or one that
/// reads what may have changed outside it, as a store's listing does. arc keeps
/// the operators' rule to itself, so this repeats it for the pinned arc.
///
/// The step alone does not tell of a child Protocol in a folder that arc finds
/// out of date each time for what the child's own steps do, such as a command.
fn runs_every_time(step: &arc::spec::Step) -> bool {
    if step.check.is_some() || step.measure.is_some() {
        return true;
    }
    // A step may name its operator with a version: `ducklake_write@1`.
    let op = step.op.as_deref().and_then(|op| op.split('@').next());
    match op {
        Some("ducklake_write" | "lake_descriptor" | "opendal_list" | "opendal_put") => true,
        Some("run_protocol") => {
            let with = |key: &str| step.with.as_ref().and_then(|with| with.get(key));
            let gives = with("outputs")
                .and_then(Value::as_mapping)
                .is_some_and(|outputs| !outputs.is_empty());
            // A child from a registry, `namespace/name`, is one arc cannot tell
            // has changed, so it runs it.
            let in_a_folder = with("protocol")
                .and_then(Value::as_str)
                .is_some_and(|from| from.starts_with("./") || from.starts_with("../"));
            let publishes = with("allow_publish").and_then(Value::as_bool) == Some(true);
            !gives || !in_a_folder || publishes
        }
        _ => false,
    }
}

impl StepSettings {
    /// The settings of `step` in the manifest `text`; `None` when it has no such step.
    ///
    /// # Errors
    ///
    /// Why the text does not load as a manifest.
    pub fn read(text: &str, step: &str) -> Result<Option<Self>, String> {
        let manifest = brightfield_protocol::parse_manifest_str(text).map_err(|e| e.to_string())?;
        let all_steps = manifest.in_run_order();
        let Some(held) = all_steps.into_iter().find(|s| s.name == step) else {
            return Ok(None);
        };
        let block = manifest.block_of(step).map(|b| b.name.clone());
        let written: Value = serde_yaml::from_str(text).map_err(|e| e.to_string())?;
        let top_steps = written.get("steps").and_then(Value::as_sequence);
        let written = if let Some(block_name) = block.as_deref() {
            top_steps
                .and_then(|seq| {
                    seq.iter()
                        .find(|s| s.get("name").and_then(Value::as_str) == Some(block_name))
                })
                .and_then(|b| b.get("steps"))
                .and_then(Value::as_sequence)
                .and_then(|seq| {
                    seq.iter()
                        .find(|s| s.get("name").and_then(Value::as_str) == Some(step))
                })
                .and_then(Value::as_mapping)
        } else {
            top_steps
                .and_then(|seq| {
                    seq.iter()
                        .find(|s| s.get("name").and_then(Value::as_str) == Some(step))
                })
                .and_then(Value::as_mapping)
        };
        let raw = SETTING_KEYS
            .iter()
            .filter_map(|key| Some((Value::from(*key), written?.get(*key)?.clone())))
            .collect();
        let retry = held.retry.as_ref();
        Ok(Some(Self {
            step: step.to_string(),
            block,
            raw,
            inherited: manifest
                .defaults
                .as_ref()
                .and_then(|defaults| defaults.retry.as_ref())
                .map(|retry| retry.max_attempts),
            longest_wait: retry.and_then(|r| r.max_backoff_sec),
            always_runs: runs_every_time(held),
            says: Says {
                description: one_line(held.description.as_deref().unwrap_or_default()),
                attempts: retry.map(|r| r.max_attempts),
                wait: retry.map(|r| r.backoff_sec * WAIT_PER_BACKOFF),
                limit: held.timeout_sec,
                skip: held.preconditions.iter().map(SkipWhen::read).collect(),
            },
        }))
    }

    /// Each setting the step has, as a line of words.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        match (self.says.attempts, self.inherited) {
            (Some(1), _) => lines.push("Tried once".to_string()),
            (Some(most), _) => lines.push(format!(
                "Tried up to {most} times, waiting {} s before the second",
                seconds(
                    self.says
                        .wait
                        .unwrap_or(DEFAULT_WAIT)
                        .min(self.longest_wait.unwrap_or(f64::INFINITY))
                )
            )),
            (None, Some(most)) if most > 1 => lines.push(format!(
                "Tried up to {most} times, as this Protocol's steps are"
            )),
            (None, _) => {}
        }
        if let Some(limit) = self.says.limit {
            lines.push(format!("Stopped after {} s", seconds(limit)));
        }
        if self.always_runs {
            if !self.says.skip.is_empty() {
                lines.push("Runs every time, whatever its conditions".to_string());
            }
            return lines;
        }
        for (at, skip) in self.says.skip.iter().enumerate() {
            let when = if at == 0 { "Skipped when" } else { "and when" };
            lines.push(format!("{when} {}", skip.words()));
        }
        lines
    }

    /// Whether the step holds `key`, and with a value.
    fn holds(&self, key: &str) -> Held {
        Held::of(self.raw.get(key))
    }

    /// Whether the step's retry holds `key`, and with a value.
    fn retry_holds(&self, key: &str) -> Held {
        Held::of(self.raw.get("retry").and_then(|retry| retry.get(key)))
    }
}

/// How a key stands in the file, which decides the edit that sets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    /// The key is not there.
    Absent,
    /// The key is there with nothing after it.
    Bare,
    /// The key has a value.
    Set,
}

impl Held {
    fn of(value: Option<&Value>) -> Self {
        match value {
            None => Self::Absent,
            Some(Value::Null) => Self::Bare,
            Some(_) => Self::Set,
        }
    }
}

/// The edits that give `key` of the mapping at `at` the value `value`, or take the key out.
fn set(at: &[PathPart], key: &str, held: Held, value: Option<String>) -> Vec<SpecEdit> {
    let mut path = at.to_vec();
    path.push(key.into());
    let add = |value: String| SpecEdit::Add {
        path: at.to_vec(),
        key: key.to_string(),
        value,
    };
    match (held, value) {
        (Held::Absent, None) => Vec::new(),
        (Held::Absent, Some(value)) => vec![add(value)],
        (Held::Set, Some(value)) => vec![SpecEdit::Replace { path, value }],
        // Filled where it stands, so the comments around it stay. arc puts the
        // value right after the colon, so it brings its own space.
        (Held::Bare, Some(value)) => vec![SpecEdit::Replace {
            path,
            value: format!(" {value}"),
        }],
        (_, None) => vec![SpecEdit::Delete { path }],
    }
}

/// What the last run recorded of a step, as lines of words: the attempts it
/// took, and why it was skipped.
#[must_use]
pub fn last_run_lines(step: &StepView) -> Vec<String> {
    use brightfield_protocol::contract::{SkipReason, StepState};
    let mut lines = Vec::new();
    match step.state {
        StepState::Failed if step.attempts == Some(0) => {
            lines.push("Last run: failed before it was tried".to_string());
        }
        StepState::Success | StepState::Failed => {
            let took = step.attempts.unwrap_or(1);
            let most = step.max_attempts.unwrap_or(1);
            if most > 1 || took > 1 {
                lines.push(format!(
                    "Last run: attempt {took} of {}, {}",
                    most.max(took),
                    if step.state == StepState::Failed {
                        "which failed"
                    } else {
                        "which succeeded"
                    }
                ));
            }
        }
        StepState::Skipped => {
            let why = match step.skip_reason_kind() {
                Some(SkipReason::HashClean) => "nothing it reads or does had changed".to_string(),
                Some(SkipReason::PreconditionFresh | SkipReason::PreconditionModifiedAfter) => {
                    "its conditions for skipping held".to_string()
                }
                Some(SkipReason::ConditionNo) => "its block's condition said no".to_string(),
                Some(SkipReason::UpstreamSkipped) => "a step it reads was skipped".to_string(),
                Some(SkipReason::Other) | None => match step.skip_reason.as_deref() {
                    // Not a reason the contract reader takes as proof of fresh
                    // data, but the step's own conditions all the same.
                    Some("precondition_tool") => "its conditions for skipping held".to_string(),
                    Some(reason) => format!("the run recorded {reason}"),
                    None => return lines,
                },
            };
            lines.push(format!("Last run: skipped, because {why}"));
        }
        StepState::Unknown => {}
    }
    lines
}

/// What the Step section draws of a step's settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsView {
    /// The step.
    pub step: String,
    /// [`StepSettings::lines`], then [`last_run_lines`].
    pub lines: Vec<String>,
}

/// Draw a step's settings and **Step settings**, which is disabled with
/// `refusal`, the reason, under it where the Protocol may not be written.
/// Answers whether it was clicked.
pub fn draw_view(
    ui: &mut egui::Ui,
    view: &SettingsView,
    refusal: Option<&str>,
    mode: Mode,
) -> bool {
    let sem = semantic(mode.is_dark());
    let muted = chrome::colour(sem.text.muted);
    let line = |ui: &mut egui::Ui, text: &str, ink| {
        ui.label(egui::RichText::new(text).font(ui_font()).color(ink));
    };
    ui.add_space(spacing::SPACE_4);
    line(ui, &SETTINGS_LABEL.to_uppercase(), muted);
    if view.lines.is_empty() {
        line(ui, "Tried once, with no time limit.", muted);
    }
    for text in &view.lines {
        line(ui, text, chrome::colour(sem.text.primary));
    }
    let clicked = ui
        .add_enabled(refusal.is_none(), egui::Button::new(STEP_SETTINGS))
        .on_hover_text("Set how often this step is tried, its time limit and when it is skipped.")
        .clicked();
    if let Some(refusal) = refusal {
        line(ui, refusal, muted);
    }
    clicked
}

/// A condition in the form.
#[derive(Clone, Debug, PartialEq)]
pub struct SkipRow {
    /// Where it stood in the manifest, or `None` for one added in the form.
    was: Option<usize>,
    /// Tells its fields from another row's while rows come and go.
    id: usize,
    /// The condition as it stands.
    pub when: SkipWhen,
}

/// What the settings form asked for on a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsEvent {
    /// Nothing.
    #[default]
    None,
    /// A field changed.
    Changed,
    /// Save the settings.
    Save,
    /// Close the form and write nothing.
    Cancel,
}

/// The settings form of one step.
#[derive(Clone, Debug, PartialEq)]
pub struct MakingSettings {
    /// The settings as the manifest held them when the form opened.
    pub opened: StepSettings,
    /// The description's text.
    pub description: String,
    /// The most attempts, as typed; empty for no retry of its own.
    pub attempts: String,
    /// Seconds before the second attempt, as typed.
    pub wait: String,
    /// The time limit in seconds, as typed; empty for none.
    pub limit: String,
    /// The conditions the step is skipped under.
    pub skip: Vec<SkipRow>,
    /// The next row's id.
    next_row: usize,
    /// Whether this edition runs a shell command.
    commands: bool,
    /// What the form asked for, taken by the window.
    pub event: SettingsEvent,
}

impl MakingSettings {
    /// The form over `opened`, in `edition`.
    #[must_use]
    pub fn open(opened: StepSettings, edition: Edition) -> Self {
        let says = &opened.says;
        let skip: Vec<SkipRow> = says
            .skip
            .iter()
            .enumerate()
            .map(|(at, when)| SkipRow {
                was: Some(at),
                id: at,
                when: when.clone(),
            })
            .collect();
        Self {
            description: says.description.clone(),
            attempts: says.attempts.map(|n| n.to_string()).unwrap_or_default(),
            wait: says.wait.map(seconds).unwrap_or_default(),
            limit: says.limit.map(seconds).unwrap_or_default(),
            next_row: skip.len(),
            skip,
            commands: edition.allows(Capability::CommandSteps),
            event: SettingsEvent::None,
            opened,
        }
    }

    /// Add a condition to skip the step under.
    pub fn add_skip(&mut self, when: SkipWhen) {
        self.skip.push(SkipRow {
            was: None,
            id: self.next_row,
            when,
        });
        self.next_row += 1;
    }

    /// What the form says, or its first fault.
    fn says(&self) -> Result<Says, String> {
        let number = |text: &str, what: &str, least: f64| -> Result<Option<f64>, String> {
            let text = text.trim();
            if text.is_empty() {
                return Ok(None);
            }
            text.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && *n >= least)
                .map(Some)
                .ok_or_else(|| format!("{what} needs a number of seconds, such as 30."))
        };
        let attempts = match self.attempts.trim() {
            "" => None,
            text => Some(
                text.parse::<u32>()
                    .ok()
                    .filter(|n| *n >= 1)
                    .ok_or("Attempts needs a whole number, 1 or more.")?,
            ),
        };
        let wait = number(&self.wait, "The wait", 0.0)?;
        if attempts.is_none() && wait.is_some() {
            return Err("Set how many attempts to make, or clear the wait.".to_string());
        }
        let limit = number(&self.limit, "The time limit", 0.0)?;
        if limit == Some(0.0) {
            return Err("The time limit needs to be more than 0 seconds.".to_string());
        }
        if let Some(fault) = self.skip.iter().find_map(|row| row.when.fault()) {
            return Err(fault.to_string());
        }
        let skip = self
            .skip
            .iter()
            .map(|row| {
                if row
                    .was
                    .is_some_and(|at| self.opened.says.skip.get(at) == Some(&row.when))
                {
                    row.when.clone()
                } else {
                    row.when.trimmed()
                }
            })
            .collect();
        Ok(Says {
            description: one_line(&self.description),
            attempts,
            wait: attempts.map(|_| wait.unwrap_or(DEFAULT_WAIT)),
            limit,
            skip,
        })
    }

    /// The form's first fault, if it has one.
    #[must_use]
    pub fn fault(&self) -> Option<String> {
        self.says().err()
    }

    /// **The edits that make the manifest `text` say what the form says**, only
    /// for what was changed; none when nothing was.
    ///
    /// Where a new condition's line starts depends on how the file is indented,
    /// so the edits are tried on the text, and the ones answered are those
    /// after which the step reads as the form does.
    ///
    /// # Errors
    ///
    /// The form's first fault, that the step's settings are not those the form
    /// opened on, or arc's refusal of the edits.
    pub fn edits(&self, text: &str) -> Result<Vec<SpecEdit>, String> {
        let wanted = self.says()?;
        let step = &self.opened.step;
        if StepSettings::read(text, step)?.as_ref() != Some(&self.opened) {
            return Err(
                "its settings changed in the Protocol file since you opened them. Cancel and \
                 open them again."
                    .to_string(),
            );
        }
        let was = &self.opened.says;
        if wanted == *was {
            return Ok(Vec::new());
        }
        let at = step_path_in(self.opened.block.as_deref(), step, &[]);
        let mut edits = Vec::new();
        if wanted.description != was.description {
            let value = (!wanted.description.is_empty()).then(|| yaml_scalar(&wanted.description));
            edits.extend(set(
                &at,
                "description",
                self.opened.holds("description"),
                value,
            ));
        }
        edits.extend(self.retry_edits(&wanted));
        if wanted.limit != was.limit {
            let held = self.opened.holds("timeout_sec");
            edits.extend(set(&at, "timeout_sec", held, wanted.limit.map(seconds)));
        }
        if wanted.skip == was.skip {
            arc::spec::apply_edits(text, &edits).map_err(|e| e.to_string())?;
            return Ok(edits);
        }
        // Most files put a step's keys two past its dash and a list's dash two
        // past its key, so that is tried first.
        let dash = steps_sequence_indent(text).len();
        let indents = [dash + 4, dash + 2, dash + 6, dash + 8];
        let mut refusal = None;
        for indent in indents {
            let mut tried = edits.clone();
            tried.extend(self.skip_edits(&wanted, indent));
            match arc::spec::apply_edits(text, &tried) {
                Ok(spec) => {
                    let reads = StepSettings::read(spec.text(), step)?;
                    if reads.is_some_and(|reads| reads.says == wanted) {
                        return Ok(tried);
                    }
                }
                Err(e) => {
                    refusal.get_or_insert(e.to_string());
                }
            }
        }
        Err(refusal.unwrap_or_else(|| {
            "its conditions could not be written into the Protocol file as it is laid out."
                .to_string()
        }))
    }

    fn retry_edits(&self, wanted: &Says) -> Vec<SpecEdit> {
        let was = &self.opened.says;
        if (wanted.attempts, wanted.wait) == (was.attempts, was.wait) {
            return Vec::new();
        }
        let step = step_path_in(self.opened.block.as_deref(), &self.opened.step, &[]);
        let retry = step_path_in(self.opened.block.as_deref(), &self.opened.step, &["retry"]);
        let Some(attempts) = wanted.attempts else {
            return set(&step, "retry", self.opened.holds("retry"), None);
        };
        let backoff = wanted.wait.map(|wait| seconds(wait / WAIT_PER_BACKOFF));
        let waits = wanted.wait != was.wait.or(Some(DEFAULT_WAIT));
        let mut edits = Vec::new();
        match self.opened.holds("retry") {
            Held::Set => {}
            // A bare key, which the attempts then give its first child.
            Held::Absent => {
                edits.extend(set(&step, "retry", Held::Absent, Some(String::new())));
            }
            // `retry:` and `retry: null` read alike, and arc adds a child only
            // to the first, so both are given the whole mapping.
            Held::Bare => {
                let backoff = backoff.filter(|_| waits);
                let backoff = backoff.map(|sec| format!(", backoff_sec: {sec}"));
                let value = format!(
                    "{{max_attempts: {attempts}{}}}",
                    backoff.unwrap_or_default()
                );
                return set(&step, "retry", Held::Bare, Some(value));
            }
        }
        if wanted.attempts != was.attempts {
            let held = self.opened.retry_holds("max_attempts");
            edits.extend(set(
                &retry,
                "max_attempts",
                held,
                Some(attempts.to_string()),
            ));
        }
        if waits {
            let held = self.opened.retry_holds("backoff_sec");
            edits.extend(set(&retry, "backoff_sec", held, backoff));
        }
        edits
    }

    /// The edits to the step's conditions, a new one's dash `indent` spaces in.
    fn skip_edits(&self, wanted: &Says, indent: usize) -> Vec<SpecEdit> {
        let step = step_path_in(self.opened.block.as_deref(), &self.opened.step, &[]);
        let list = step_path_in(
            self.opened.block.as_deref(),
            &self.opened.step,
            &["preconditions"],
        );
        let item = |at: usize| {
            let mut path = list.clone();
            path.push(at.into());
            path
        };
        let dash = " ".repeat(indent);
        let rows = || self.skip.iter().zip(&wanted.skip);
        let added: Vec<String> = rows()
            .filter(|(row, _)| row.was.is_none())
            .filter_map(|(_, when)| Some(format!("{dash}- {}", when.yaml()?)))
            .collect();
        let was = &self.opened.says.skip;
        let kept: Vec<usize> = self.skip.iter().filter_map(|row| row.was).collect();
        let mut edits = Vec::new();
        if kept.is_empty() {
            // Nothing of the list stands, so the key goes, and comes back for
            // what was added.
            edits.extend(set(
                &step,
                "preconditions",
                self.opened.holds("preconditions"),
                None,
            ));
            if !added.is_empty() {
                edits.extend(set(
                    &step,
                    "preconditions",
                    Held::Absent,
                    Some(String::new()),
                ));
                edits.push(SpecEdit::Replace {
                    path: list,
                    value: format!("\n{}", added.join("\n")),
                });
            }
            return edits;
        }
        for (row, when) in rows() {
            let Some(at) = row.was.filter(|at| was[*at] != *when) else {
                continue;
            };
            if let Some(value) = when.yaml() {
                edits.push(SpecEdit::Replace {
                    path: item(at),
                    value,
                });
            }
        }
        // Last first, so each index still names its condition.
        for at in (0..was.len()).rev().filter(|at| !kept.contains(at)) {
            edits.push(SpecEdit::Delete { path: item(at) });
        }
        for line in added {
            edits.push(SpecEdit::Append {
                path: list.clone(),
                item: format!("{line}\n"),
            });
        }
        edits
    }
}

/// The id of the form's field for `what`: `description`, `attempts`, `wait` or `limit`.
#[must_use]
pub fn field_id(what: &str) -> egui::Id {
    egui::Id::new(("step-settings", what))
}

/// A line of the form's words in `ink`.
fn words(ui: &mut egui::Ui, text: &str, ink: egui::Color32) {
    ui.label(egui::RichText::new(text).font(ui_font()).color(ink));
}

/// A one-line field over `text`. Answers whether it was typed in.
fn entry(
    ui: &mut egui::Ui,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    ink: egui::Color32,
) -> bool {
    egui::TextEdit::singleline(text)
        .id(id)
        .font(ui_font())
        .text_color(ink)
        .hint_text(hint.to_owned())
        .desired_width(f32::INFINITY)
        .show(ui)
        .response
        .changed()
}

/// Draw the conditions the step is skipped under. Answers whether one changed.
fn draw_skip(making: &mut MakingSettings, ui: &mut egui::Ui, mode: Mode) -> bool {
    let sem = semantic(mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let entry = |ui: &mut egui::Ui, id: egui::Id, text: &mut String, hint: &str| {
        entry(ui, id, text, hint, primary)
    };
    let mut changed = false;
    let always = making.opened.always_runs;
    if always {
        words(ui, "This step runs every time.", muted);
        if !making.skip.is_empty() {
            words(ui, "These conditions have no effect.", muted);
        }
    } else {
        let secondary = chrome::colour(sem.text.secondary);
        words(ui, "Skip this step when", secondary);
    }
    let mut removed = None;
    for (at, row) in making.skip.iter_mut().enumerate() {
        let id = |part: &str| egui::Id::new(("step-settings-skip", row.id, part));
        match &mut row.when {
            SkipWhen::Recent { path, period } => {
                words(ui, "A file changed recently", primary);
                changed |= entry(ui, id("path"), path, "File, such as data/orders.csv");
                changed |= entry(ui, id("period"), period, "Within, such as 24h");
            }
            SkipWhen::Unchanged { path } => {
                words(ui, "A download still matches its source", primary);
                changed |= entry(ui, id("path"), path, "File, such as build/orders.csv");
            }
            SkipWhen::Command { command } => {
                words(ui, "A command succeeds", primary);
                changed |= entry(ui, id("command"), command, "Command");
            }
            SkipWhen::Tool { .. } => {
                words(ui, &row.when.words(), primary);
            }
        }
        if ui.push_id(row.id, |ui| ui.button("Remove")).inner.clicked() {
            removed = Some(at);
        }
        ui.add_space(spacing::SPACE_1);
    }
    if let Some(at) = removed {
        making.skip.remove(at);
        changed = true;
    }
    if always {
        return changed;
    }
    if making.skip.len() > 1 {
        words(ui, "It is skipped only when all of these hold.", muted);
    }
    let mut add = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button("Add recent file").clicked() {
            add = Some(SkipWhen::Recent {
                path: String::new(),
                period: "24h".to_string(),
            });
        }
        if ui.button("Add unchanged download").clicked() {
            add = Some(SkipWhen::Unchanged {
                path: String::new(),
            });
        }
        // A step with a shell command is one the managed edition cannot run.
        if making.commands && ui.button("Add command").clicked() {
            add = Some(SkipWhen::Command {
                command: String::new(),
            });
        }
    });
    if let Some(when) = add {
        making.add_skip(when);
        changed = true;
    }
    changed
}

/// Draw the settings form in the inspector's Operation section.
pub fn draw_form(making: &mut MakingSettings, ui: &mut egui::Ui, mode: Mode) -> SettingsEvent {
    let sem = semantic(mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let muted = chrome::colour(sem.text.muted);
    let entry = |ui: &mut egui::Ui, id: egui::Id, text: &mut String, hint: &str| {
        entry(ui, id, text, hint, primary)
    };
    let mut changed = false;
    let mut event = SettingsEvent::None;

    words(ui, &format!("Settings of {}", making.opened.step), primary);

    ui.add_space(spacing::SPACE_2);
    words(ui, "Description", secondary);
    let id = field_id("description");
    changed |= entry(ui, id, &mut making.description, "What this step is for");

    ui.add_space(spacing::SPACE_2);
    words(ui, "Attempts", secondary);
    let usual = making.opened.inherited.unwrap_or(1).to_string();
    changed |= entry(ui, field_id("attempts"), &mut making.attempts, &usual);
    words(ui, "How many times to try before the step fails.", muted);

    ui.add_space(spacing::SPACE_2);
    words(ui, "Wait before trying again, in seconds", secondary);
    let usual = seconds(DEFAULT_WAIT);
    changed |= entry(ui, field_id("wait"), &mut making.wait, &usual);
    let note = match making.opened.longest_wait {
        Some(most) => format!(
            "Doubles after each attempt that fails, up to the {} s the Protocol file sets.",
            seconds(most)
        ),
        None => "Doubles after each attempt that fails.".to_string(),
    };
    words(ui, &note, muted);

    ui.add_space(spacing::SPACE_2);
    words(ui, "Time limit, in seconds", secondary);
    changed |= entry(ui, field_id("limit"), &mut making.limit, "No limit");

    ui.add_space(spacing::SPACE_2);
    changed |= draw_skip(making, ui, mode);

    ui.add_space(spacing::SPACE_3);
    let fault = making.fault();
    if let Some(fault) = &fault {
        let ink = chrome::tone_colour(brightfield_workbench::Tone::Critical, mode);
        words(ui, fault, ink);
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(fault.is_none(), egui::Button::new("Save changes"))
            .clicked()
        {
            event = SettingsEvent::Save;
        }
        if ui.button("Cancel").clicked() {
            event = SettingsEvent::Cancel;
        }
    });
    let keys = match crate::inspector::command_key("save-protocol") {
        Some(key) => format!("{key} save \u{b7} Esc cancel"),
        None => "Esc cancel".to_string(),
    };
    words(ui, &keys, muted);

    if event == SettingsEvent::None && changed {
        SettingsEvent::Changed
    } else {
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "\
# hand-written
name: m
engine: duckdb
steps:
  # the load
  - name: load
    sql: models/load.sql
  - name: tidy
    # why it is here
    description: Tidy the rows
    sql: models/tidy.sql
    retry:
      max_attempts: 3 # flaky source
      jitter: 0.2
    preconditions:
      # the source is slow
      - modified_after:
          path: data/a.csv
          period: 24h
      - tool:
          name: finetype
          contents: true
";

    fn form(text: &str, step: &str) -> MakingSettings {
        let settings = StepSettings::read(text, step)
            .expect("loads")
            .expect("has the step");
        MakingSettings::open(settings, Edition::Full)
    }

    /// `text` after the form's edits.
    fn saved(making: &MakingSettings, text: &str) -> String {
        let edits = making.edits(text).expect("the form can be saved");
        arc::spec::apply_edits(text, &edits)
            .expect("arc takes the edits")
            .text()
            .to_string()
    }

    fn recent(path: &str) -> SkipWhen {
        SkipWhen::Recent {
            path: path.to_string(),
            period: "7d".to_string(),
        }
    }

    #[test]
    fn a_form_left_as_it_opened_edits_nothing() {
        for step in ["load", "tidy"] {
            assert_eq!(form(MANIFEST, step).edits(MANIFEST), Ok(Vec::new()));
        }
    }

    #[test]
    fn settings_are_added_to_a_step_with_none() {
        let mut making = form(MANIFEST, "load");
        making.description = "Read: the orders".to_string();
        making.attempts = "2".to_string();
        making.wait = "0.5".to_string();
        making.limit = "90".to_string();
        making.add_skip(recent("data/b.csv"));
        making.add_skip(SkipWhen::Command {
            command: "test -f 'x'".to_string(),
        });
        let after = saved(&making, MANIFEST);
        let read = StepSettings::read(&after, "load").unwrap().unwrap();
        assert_eq!(read.says, making.says().unwrap(), "{after}");
        assert!(
            after.contains("    retry:\n      max_attempts: 2\n      backoff_sec: 0.25\n"),
            "{after}"
        );
        let tidy = |text: &str| text[text.find("  - name: tidy").unwrap()..].to_string();
        assert_eq!(tidy(&after), tidy(MANIFEST), "the other step is untouched");
    }

    #[test]
    fn a_change_keeps_the_comments_and_keys_round_it() {
        let mut making = form(MANIFEST, "tidy");
        making.attempts = "5".to_string();
        making.skip.remove(1);
        making.add_skip(recent("data/b.csv"));
        let after = saved(&making, MANIFEST);
        for kept in [
            "    # why it is here\n",
            "max_attempts: 5 # flaky source\n",
            "      jitter: 0.2\n",
            "      # the source is slow\n",
        ] {
            assert!(after.contains(kept), "{kept:?} is kept: {after}");
        }
        assert!(!after.contains("finetype"), "{after}");
        let read = StepSettings::read(&after, "tidy").unwrap().unwrap();
        assert_eq!(read.says, making.says().unwrap(), "{after}");
    }

    #[test]
    fn clearing_every_field_takes_the_keys_out() {
        let mut making = form(MANIFEST, "tidy");
        making.description.clear();
        making.attempts.clear();
        making.wait.clear();
        making.skip.clear();
        let after = saved(&making, MANIFEST);
        let read = StepSettings::read(&after, "tidy").unwrap().unwrap();
        assert!(read.raw.is_empty(), "{after}");
    }

    #[test]
    fn a_condition_is_added_to_a_list_level_with_its_key() {
        let text = "name: m\nengine: duckdb\nsteps:\n- name: a\n  sql: a.sql\n  preconditions:\n  - fresh:\n      path: build/a.csv\n";
        let mut making = form(text, "a");
        making.add_skip(recent("data/b.csv"));
        let after = saved(&making, text);
        let read = StepSettings::read(&after, "a").unwrap().unwrap();
        assert_eq!(read.says.skip.len(), 2, "{after}");
    }

    #[test]
    fn the_wait_is_the_one_arc_makes_before_the_second_attempt() {
        let text = MANIFEST.replace("      jitter: 0.2\n", "      backoff_sec: 2\n");
        let making = form(&text, "tidy");
        assert_eq!(making.wait, "4");
        assert_eq!(
            making.opened.lines()[0],
            "Tried up to 3 times, waiting 4 s before the second"
        );
        let capped = text.replace(
            "backoff_sec: 2\n",
            "backoff_sec: 2\n      max_backoff_sec: 3\n",
        );
        assert!(form(&capped, "tidy").opened.lines()[0].contains("waiting 3 s"));
    }

    #[test]
    fn a_check_has_no_conditions_and_its_other_settings_save() {
        let text = format!(
            "{MANIFEST}  - name: no_gaps\n    check: checks/no_gaps.sql\n    risk: Rows go missing\n"
        );
        let mut making = form(&text, "no_gaps");
        assert!(making.opened.always_runs);
        making.attempts = "2".to_string();
        let read = StepSettings::read(&saved(&making, &text), "no_gaps")
            .unwrap()
            .unwrap();
        assert_eq!(read.says.attempts, Some(2));
        assert!(!form(&text, "tidy").opened.always_runs);
    }

    #[test]
    fn an_operator_arc_always_runs_is_not_said_to_be_skipped() {
        let text = |op: &str, with: &str| {
            format!(
                "name: m\nengine: duckdb\nsteps:\n  - name: a\n    op: {op}\n    with: {with}\n    preconditions:\n      - fresh:\n          path: build/a.csv\n"
            )
        };
        let lines = |op: &str, with: &str| form(&text(op, with), "a").opened.lines();
        let every = ["Runs every time, whatever its conditions"];
        let write = "{public_base: 'https://lake.example/', catalog: catalog/t.ducklake, data_path: lake/, local_catalog: build/t.ducklake, tables: [{table: demo.t, from: build/t.parquet, descriptor: t.datapackage.json}], credential: {type: r2, bucket: b, env: {key_id: KID, secret: SEC, account_id: ACC}}}";
        assert_eq!(lines("ducklake_write@1", write), every);
        let describe =
            "{catalog: 'https://lake.example/t.ducklake', table: demo.t, out: build/t.json}";
        assert_eq!(lines("lake_descriptor@1", describe), every);
        assert_eq!(lines("run_protocol", "{protocol: ../b}"), every);
        let publishes =
            "{protocol: ../b, outputs: {build/x.csv: build/x.csv}, allow_publish: true}";
        assert_eq!(lines("run_protocol@1", publishes), every);
        let registry = "{protocol: acme/child@v1.0.0, outputs: {build/x.csv: build/x.csv}}";
        assert_eq!(lines("run_protocol@1", registry), every);
        // A listing of a store may have changed, and a file sent to one is sent again.
        let listing = "{from: 's3://bucket/raw/', to: raw/listing.parquet}";
        assert_eq!(lines("opendal_list@1", listing), every);
        let sending = "{from: build/a.csv, to: 's3://bucket/a.csv'}";
        assert_eq!(lines("opendal_put@1", sending), every);
        for (op, with) in [
            (
                "run_protocol@1",
                "{protocol: ../b, outputs: {build/x.csv: build/x.csv}}",
            ),
            (
                "http_fetch@1",
                "{url: 'https://data.example/a.csv', out: raw/a.csv}",
            ),
            (
                "opendal_fetch@1",
                "{from: 's3://bucket/a.csv', to: raw/a.csv}",
            ),
            ("stata_write@1", "{input: a, dest: build/a.dta}"),
        ] {
            let said = lines(op, with);
            assert!(said[0].starts_with("Skipped when"), "{op}: {said:?}");
        }
    }

    #[test]
    fn the_last_run_says_why_it_was_skipped_and_when_it_was_never_tried() {
        let step = |state, skip_reason: Option<&str>, attempts| StepView {
            name: "a".to_string(),
            label: "a".to_string(),
            kind: brightfield_protocol::contract::StepKind::Sql,
            state,
            live_state: None,
            skip_reason: skip_reason.map(str::to_string),
            attempts,
            max_attempts: Some(3),
            sql_text: None,
            op: None,
            gate: false,
            start_ms: None,
            duration_ms: None,
            reads: std::collections::BTreeSet::new(),
            place: 0,
            writes: Default::default(),
            check: None,
            measure: None,
            stage: None,
            stage_authored: false,
            group: None,
            tags: Vec::new(),
        };
        use brightfield_protocol::contract::StepState::{Failed, Skipped};
        for (view, said) in [
            (
                step(Failed, None, Some(0)),
                "Last run: failed before it was tried",
            ),
            (
                step(Failed, None, Some(3)),
                "Last run: attempt 3 of 3, which failed",
            ),
            (
                step(Skipped, Some("precondition_tool"), None),
                "Last run: skipped, because its conditions for skipping held",
            ),
            (
                step(Skipped, Some("child_publish_disabled"), None),
                "Last run: skipped, because the run recorded child_publish_disabled",
            ),
        ] {
            assert_eq!(last_run_lines(&view), [said]);
        }
    }

    #[test]
    fn a_retry_written_as_nothing_takes_attempts() {
        for nothing in ["", " null", " ~"] {
            let text = MANIFEST.replace(
                "    sql: models/load.sql\n",
                &format!("    sql: models/load.sql\n    retry:{nothing}\n"),
            );
            let mut making = form(&text, "load");
            making.attempts = "2".to_string();
            let after = saved(&making, &text);
            let read = StepSettings::read(&after, "load").unwrap().unwrap();
            assert_eq!(read.says.attempts, Some(2), "{after}");
        }
    }

    #[test]
    fn a_key_with_nothing_in_it_is_filled_and_keeps_the_comments_around_it() {
        for nothing in ["", " null", " ~"] {
            let mut keys = String::new();
            for key in ["description", "retry", "timeout_sec"] {
                keys.push_str(&format!(
                    "    # above {key}\n    {key}:{nothing} # beside {key}\n      # below {key}\n"
                ));
            }
            let sql = "    sql: models/load.sql\n";
            let text = MANIFEST.replace(sql, &format!("{sql}{keys}"));
            let mut making = form(&text, "load");
            making.description = "Loads the orders".to_string();
            making.attempts = "2".to_string();
            making.wait = "6".to_string();
            making.limit = "30".to_string();
            let after = saved(&making, &text);
            let says = StepSettings::read(&after, "load").unwrap().unwrap().says;
            assert_eq!(says.description, "Loads the orders", "{after}");
            assert_eq!((says.attempts, says.wait), (Some(2), Some(6.0)), "{after}");
            assert_eq!(says.limit, Some(30.0), "{after}");
            for key in ["description", "retry", "timeout_sec"] {
                for place in ["above", "beside", "below"] {
                    let comment = format!("# {place} {key}\n");
                    assert!(after.contains(&comment), "{comment} is lost: {after}");
                }
            }
        }
    }

    #[test]
    fn a_step_changed_since_the_form_opened_is_not_written_over() {
        let mut making = form(MANIFEST, "tidy");
        making.limit = "5".to_string();
        let meanwhile = MANIFEST.replace("max_attempts: 3", "max_attempts: 9");
        let why = making.edits(&meanwhile).expect_err("changed meanwhile");
        assert!(why.contains("changed in the Protocol file"), "{why}");
        // A change to another step is no conflict.
        let other = MANIFEST.replace("models/load.sql", "models/load2.sql");
        assert!(making.edits(&other).is_ok());
    }

    #[test]
    fn a_fault_is_said_and_holds_the_save() {
        let mut making = form(MANIFEST, "load");
        for (attempts, wait, limit, said) in [
            ("0", "", "", "Attempts needs a whole number"),
            ("", "3", "", "Set how many attempts"),
            ("2", "-1", "", "The wait needs a number"),
            ("", "", "soon", "The time limit needs a number"),
            ("", "", "0", "more than 0 seconds"),
        ] {
            making.attempts = attempts.to_string();
            making.wait = wait.to_string();
            making.limit = limit.to_string();
            let fault = making.fault().expect("a fault");
            assert!(fault.contains(said), "{fault}");
            assert!(making.edits(MANIFEST).is_err());
        }
    }

    #[test]
    fn a_default_retry_is_said_and_one_attempt_of_its_own_turns_it_off() {
        let text = MANIFEST.replace(
            "steps:\n",
            "defaults:\n  retry:\n    max_attempts: 4\nsteps:\n",
        );
        let mut making = form(&text, "load");
        assert_eq!(
            making.opened.lines(),
            ["Tried up to 4 times, as this Protocol's steps are"]
        );
        making.attempts = "1".to_string();
        let after = saved(&making, &text);
        let read = StepSettings::read(&after, "load").unwrap().unwrap();
        assert_eq!(read.lines(), ["Tried once"]);
    }

    #[test]
    fn an_untouched_block_scalar_command_precondition_is_left_byte_for_byte() {
        let two_line_block = concat!(
            "    preconditions:\n",
            "      - command: |\n",
            "          test -f a\n",
            "          test -f b\n",
        );
        let text = MANIFEST.replace(
            "    sql: models/load.sql\n",
            &format!("    sql: models/load.sql\n{two_line_block}"),
        );
        // Untouched form produces no edits.
        assert_eq!(form(&text, "load").edits(&text), Ok(Vec::new()));

        // Changing only attempts saves and leaves the two-line block scalar byte for byte.
        let mut making = form(&text, "load");
        making.attempts = "3".to_string();
        let after = saved(&making, &text);
        assert!(after.contains(two_line_block), "{after}");
        let read = StepSettings::read(&after, "load").unwrap().unwrap();
        assert_eq!(read.says.attempts, Some(3), "{after}");
        assert_eq!(read.says, making.says().unwrap(), "{after}");

        // Adding another condition trims the new row and leaves the block scalar byte for byte.
        let mut making = form(&text, "load");
        making.add_skip(SkipWhen::Recent {
            path: "  data/b.csv  ".to_string(),
            period: " 7d ".to_string(),
        });
        let after_add = saved(&making, &text);
        assert!(after_add.contains(two_line_block), "{after_add}");
        let read = StepSettings::read(&after_add, "load").unwrap().unwrap();
        assert_eq!(read.says.skip.len(), 2, "{after_add}");
        assert_eq!(read.says.skip[1], recent("data/b.csv"), "{after_add}");

        // Removing the sibling condition leaves the block scalar byte for byte.
        let mut making = form(&after_add, "load");
        making.skip.remove(1);
        let after_rm = saved(&making, &after_add);
        assert!(after_rm.contains(two_line_block), "{after_rm}");
        assert_eq!(
            StepSettings::read(&after_rm, "load")
                .unwrap()
                .unwrap()
                .says
                .skip
                .len(),
            1,
            "{after_rm}"
        );

        // One-line `command: |` also keeps its trailing newline untouched.
        let one_line_block = concat!(
            "    preconditions:\n",
            "      - command: |\n",
            "          test -f a\n",
        );
        let one_line_text = MANIFEST.replace(
            "    sql: models/load.sql\n",
            &format!("    sql: models/load.sql\n{one_line_block}"),
        );
        assert_eq!(
            form(&one_line_text, "load").edits(&one_line_text),
            Ok(Vec::new())
        );
        let mut making = form(&one_line_text, "load");
        making.attempts = "2".to_string();
        let after_one = saved(&making, &one_line_text);
        assert!(after_one.contains(one_line_block), "{after_one}");
    }

    #[test]
    fn an_edited_multiline_command_precondition_trims_and_round_trips() {
        let block = concat!(
            "    preconditions:\n",
            "      - command: |\n",
            "          test -f a\n",
            "          test -f b\n",
        );
        let text = MANIFEST.replace(
            "    sql: models/load.sql\n",
            &format!("    sql: models/load.sql\n{block}"),
        );
        let mut making = form(&text, "load");
        making.skip[0].when = SkipWhen::Command {
            command: "  test -f a\ntest -f c  \n".to_string(),
        };
        let after = saved(&making, &text);
        let read = StepSettings::read(&after, "load").unwrap().unwrap();
        assert_eq!(
            read.says.skip,
            [SkipWhen::Command {
                command: "test -f a\ntest -f c".to_string()
            }],
            "{after}"
        );
    }
}
