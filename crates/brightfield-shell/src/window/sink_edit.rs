//! **A saved step that writes a file, edited in place.**
//!
//! **Edit step** opens such a step in its operation's form, begun from what arc
//! recorded on the model's `-- operation:` line. The form previews as a draft does,
//! the rows the step would write, and writes nothing. Enter, the form's own button and
//! Save rewrite the step through `arc operation update`: it keeps its name, its place
//! in the Protocol file and its model's file, and its last run's file is then out of
//! date, which the step's state says. Esc leaves the step as it was.
//!
//! A step whose SQL is no longer what arc wrote for its record was edited by hand.
//! arc will not write over it, so no form opens and the status band says where the
//! step is changed instead ([`crate::generated::SINK_NOT_IN_A_FORM`]).
//!
//! **Its credentials follow its destination.** A step saved with a credential set
//! opens with that set picked, where this computer holds it. Saving with another set
//! names that one; saving to a path on this computer, or to another store with no set,
//! takes the step's `secrets:` off it and leaves the Protocol file's own, which
//! another step may read. A step whose entries stand for no set here, as in a Protocol
//! someone shared, keeps them while it stays in its store.

use super::operation_host::{correcting, destination_key};
use super::MeridianApp;
use crate::app::{Making, SavedEdit};
use crate::destination_picker::{ChosenDestination, RemoteService};
use crate::generated::SINK_NOT_IN_A_FORM as EDITED_BY_HAND;
use crate::operation::SecretsUpdate;
use crate::operation_ui::{self, BegunWith, OperationUi, Start};

/// A saved step as its files hold it.
struct Saved {
    /// Its model's text.
    model: String,
    /// The entries of the Protocol file's `secrets:` it names.
    secrets: Vec<String>,
}

/// Read the saved step `step` of the Protocol in `dir`, when it is one that writes a
/// file.
fn read_saved(dir: &std::path::Path, step: &str) -> Result<Saved, String> {
    let manifest = arc::spec::Manifest::load(dir)
        .map_err(|why| format!("Could not read the Protocol file: {why}"))?;
    if let Some(block) = manifest.block_of(step) {
        return Err(format!(
            "{step} sits inside block {} and is edited in arcform.yaml.",
            block.name
        ));
    }
    let not_a_writer = || format!("{step} is not a step that writes a file.");
    let held = manifest
        .leaves()
        .into_iter()
        .find(|held| held.name == step)
        .ok_or_else(|| format!("{step} is not a step in the Protocol file."))?;
    let file = held.sql.as_deref().ok_or_else(not_a_writer)?;
    let model = std::fs::read_to_string(dir.join(file))
        .map_err(|why| format!("Could not read the SQL of {step}: {why}"))?;
    if !crate::generated::is_sink_model(&model) {
        return Err(not_a_writer());
    }
    Ok(Saved {
        model,
        secrets: held.secrets.clone(),
    })
}

impl MeridianApp {
    /// Offer `spec` as the form of its operation, which the window has none for yet: a
    /// test's stand-in.
    #[doc(hidden)]
    #[must_use]
    pub fn with_operation_slot(mut self, spec: &'static OperationUi) -> Self {
        self.operation.extra_slots.push(spec);
        self
    }

    /// The form of the operation arc calls `long_name`, when the window has one.
    fn form_slot(&self, long_name: &str) -> Option<&'static OperationUi> {
        self.operation
            .extra_slots
            .iter()
            .copied()
            .find(|spec| spec.long_name == long_name)
            .or_else(|| operation_ui::spec(long_name))
            .filter(|spec| spec.form.is_some())
    }

    /// The saved steps of the Protocol in the grid that write a file through an
    /// operation the window has a form for: the ones **Edit step** is offered on.
    pub(super) fn editable_sink_steps(&self) -> std::collections::BTreeSet<String> {
        use crate::generated::StepEffect;
        let model = &self.protocol.doc.model;
        let manifest = model
            .manifest_dir()
            .and_then(|dir| arc::spec::Manifest::load(dir).ok());
        model
            .generated()
            .into_iter()
            .flat_map(|generated| &generated.steps)
            .filter(|step| !model.is_typed(&step.name) && crate::generated::writes_file(step))
            .filter(|step| {
                manifest
                    .as_ref()
                    .is_none_or(|m| m.block_of(&step.name).is_none())
            })
            .filter(|step| match &step.effect {
                StepEffect::Generated(long_name) => self.form_slot(long_name).is_some(),
                _ => false,
            })
            .map(|step| step.name.clone())
            .collect()
    }

    /// **Edit step**, on the saved step `step`: an operator's in the shared schema form
    /// ([`Self::start_edit_operator_step`]), and any other as a step that writes a file
    /// ([`Self::start_edit_sink_step`]). Whether a form opened, or waits to.
    pub fn start_edit_step(&mut self, step: &str, ctx: &egui::Context) -> bool {
        let sink = !self.protocol.doc.model.is_saved_operator_step(step)
            && self.editable_sink_steps().contains(step);
        if sink {
            self.start_edit_sink_step(step, ctx)
        } else {
            self.start_edit_operator_step(step, ctx)
        }
    }

    /// **Open the saved step `step`, which writes a file, in its operation's form**,
    /// begun from what arc recorded for it. Whether the form opened; when it did not,
    /// [`Self::operation_said`] holds why: the Protocol may not be edited, the step is
    /// not saved or writes no file, its SQL was edited by hand ([`crate::generated::SINK_NOT_IN_A_FORM`]), or
    /// the window has no form or no description for its operation.
    pub fn start_edit_sink_step(&mut self, step: &str, ctx: &egui::Context) -> bool {
        let editing = |making: &Making| making.edits.as_ref().is_some_and(|e| e.step == step);
        if self.charts.doc.making().is_some_and(editing) {
            self.open_rail_on_form();
            ctx.request_repaint();
            return true;
        }
        match self.sink_edit_of(step) {
            Ok(making) => {
                self.close_open_forms(ctx);
                self.begin_making(ctx, making)
            }
            Err(why) => {
                self.say_operation(ctx, why);
                false
            }
        }
    }

    /// The draft that edits the saved step `step` in place, or why there is none.
    fn sink_edit_of(&mut self, step: &str) -> Result<Making, String> {
        if let Some(refusal) = self.edit_step_refusal() {
            return Err(refusal);
        }
        let dir = self.editable_protocol_dir().ok_or_else(String::new)?;
        if self.protocol.doc.model.is_typed(step) {
            return Err(format!(
                "{step} is not saved yet: {} records it first.",
                self.save_words()
            ));
        }
        let saved = read_saved(&dir, step)?;
        match crate::generated::recorded_operation(step, &saved.model) {
            Ok(Some(_)) => {}
            Ok(None) => return Err(EDITED_BY_HAND.to_string()),
            Err(why) => return Err(format!("{step} cannot be edited in a form: {why}")),
        }
        let request = crate::generated::recorded_request(&saved.model)
            .ok_or_else(|| EDITED_BY_HAND.to_string())?;
        let spec = self.form_slot(&request.long_name).ok_or_else(|| {
            format!(
                "Brightfield has no form for {} yet, so {step} is changed in the SQL editor.",
                operation_ui::title(&request.long_name)
            )
        })?;
        let description = self.description_of(spec.long_name)?;

        // The form's columns and column facts are those of the table the step
        // writes out, whichever step or sink is in front.
        let cx = self.operation_context();
        let on = request.on.clone().unwrap_or_default();
        let mut facts = cx
            .in_front
            .filter(|front| front.table.eq_ignore_ascii_case(&on))
            .map(|front| front.facts)
            .filter(|facts| !facts.is_empty())
            .or_else(|| {
                (!on.is_empty())
                    .then(|| self.column_facts_for(&on).map(<[_]>::to_vec))
                    .flatten()
            })
            .unwrap_or_default();
        if facts.is_empty() && !on.is_empty() {
            facts = describe_protocol_table_facts(&dir, &on);
        }
        let mut columns = cx
            .tables
            .iter()
            .find(|(table, _)| table.eq_ignore_ascii_case(&on))
            .and_then(|(_, columns)| columns.clone())
            .filter(|cols| !cols.is_empty())
            .unwrap_or_default();
        if columns.is_empty() && !facts.is_empty() {
            columns = facts.iter().map(|fact| fact.column.clone()).collect();
        }
        let mut names = columns.clone();
        names.push(on.clone());
        let start = spec.starts.first().copied().unwrap_or(Start::Cell);
        let with = BegunWith {
            start,
            table: Some(on).filter(|table| !table.is_empty()),
            column: None,
            spelled: self.quoted_columns(&names),
            columns,
            facts,
            description,
            taken: Vec::new(),
            model: None,
            other_tables: Vec::new(),
        };
        let draft = correcting(spec, &request);
        let destination = draft
            .value(destination_key(&with.description))
            .unwrap_or_default()
            .to_string();
        let credential =
            crate::sink_secret::bound_credential(&dir, &self.credentials_vault, &saved.secrets);
        Ok(Making {
            spec,
            draft,
            start,
            column: None,
            corrects: None,
            with,
            suggestions: Vec::new(),
            suggestion: None,
            whole: false,
            answer: None,
            form_event: operation_ui::FormEvent::None,
            patch: None,
            protocol_dir: Some(dir),
            destination: credential.clone().map(|credential| ChosenDestination {
                path: destination.clone(),
                credential: Some(credential),
            }),
            edits: Some(SavedEdit {
                step: step.to_string(),
                secrets: saved.secrets,
                credential,
                destination,
            }),
        })
    }

    /// **Write the saved step open in its form back in place**, through `arc operation
    /// update`, with the credentials its destination now takes, then lay the Protocol
    /// out again from its folder. Whether it was saved; when it was not, the form stays
    /// open with what is missing or arc's refusal on the status band, and no file is
    /// changed.
    pub(super) fn save_sink_edit(&mut self, ctx: &egui::Context) -> bool {
        let Some(making) = self.charts.doc.making().cloned() else {
            return true;
        };
        let Some(edit) = making.edits.clone() else {
            return true;
        };
        let step = edit.step.clone();
        let Some(dir) = self.editable_protocol_dir() else {
            let refusal = self.edit_step_refusal().unwrap_or_default();
            self.say_operation(ctx, refusal);
            return false;
        };
        // arc reads the Protocol file as a run goes, so it is not rewritten under one.
        if self.run_in_progress() || self.runs_folder(&dir) {
            self.say_operation(ctx, super::run::edit_waits_for_run());
            return false;
        }
        let missing = match self.description_of(making.spec.long_name) {
            Ok(description) => making.draft.missing(&description),
            Err(why) => Some(why),
        };
        if let Some(what) = missing {
            self.say_operation(ctx, what);
            return false;
        }
        let Some(runner) = self.runner.clone() else {
            self.say_operation(
                ctx,
                format!(
                    "{} saves through arc, and this window was started without it.",
                    operation_ui::title(making.spec.long_name)
                ),
            );
            return false;
        };
        let path = making
            .draft
            .value(destination_key(&making.with.description))
            .unwrap_or_default()
            .to_string();
        let store = RemoteService::of_address(&path);
        let same_store = store == RemoteService::of_address(&edit.destination);
        let picked = making.credential_for(&path).map(str::to_string);
        let named;
        let mut declared = None;
        let secrets = match (picked, store) {
            // The set it was saved with, in the store it was saved to.
            (Some(id), Some(_)) if same_store && edit.credential.as_deref() == Some(&id) => {
                SecretsUpdate::Keep
            }
            (Some(id), Some(store)) => match self.declare_sink_secret(&dir, &id, store) {
                Ok(entry) => {
                    named = [entry.name.clone()];
                    declared = Some(entry);
                    SecretsUpdate::Set(&named)
                }
                Err(why) => {
                    self.say_operation(ctx, format!("Could not save {step}: {why}"));
                    return false;
                }
            },
            // Entries that stand for no set on this computer are kept while the step
            // stays in its store: they may be another computer's.
            _ if same_store && edit.credential.is_none() => SecretsUpdate::Keep,
            _ if edit.secrets.is_empty() => SecretsUpdate::Keep,
            _ => SecretsUpdate::Clear,
        };
        if let Err(why) =
            crate::operation::update_step(&runner, &dir, &step, &making.draft.request(), secrets)
        {
            // An entry written for this save is taken back, so a refused save changes
            // no file.
            if let Some(entry) = &declared {
                self.withdraw_sink_secret(&dir, entry);
            }
            self.say_operation(ctx, format!("Could not save {step}: {why}"));
            return false;
        }
        if let Some(entry) = &declared {
            self.say_unbound(entry);
        }
        // Saved with a set, or to where it needs none, the step's own warning that it
        // was saved without its credentials no longer holds.
        if declared.is_some() || store.is_none() {
            self.notifications
                .dismiss(meridian_egui::NotificationId::new(
                    crate::sink_secret::not_declared_banner(&step),
                ));
        }
        self.drop_making(ctx);
        self.adopt_edited_step();
        self.say_operation(ctx, format!("Saved {step} \u{b7} Run to write it again"));
        true
    }

    /// Reveal a written local sink file or folder in the system file browser,
    /// or raise a calm toast when it is no longer on disk.
    pub(super) fn reveal_sink_output(&mut self, path: &std::path::Path) {
        self.last_revealed_path = Some(path.to_path_buf());
        if !path.exists() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            self.toasts.push(meridian_egui::Toast::new(
                meridian_egui::Severity::Warning,
                format!("Could not find {name} on disk; Run writes it again."),
            ));
            return;
        }
        self.reveal_asset_path(path);
    }

    /// Post-Run sink output summary currently shown in the Step section, if any.
    #[must_use]
    pub fn inspected_sink_output(&self) -> Option<&crate::protocol::SinkOutputSummary> {
        self.protocol.doc.sink_output.as_ref()
    }

    /// Last local output path asked to reveal from the Step section.
    #[must_use]
    pub fn last_revealed_path(&self) -> Option<&std::path::Path> {
        self.last_revealed_path.as_deref()
    }

    /// Last remote URI copied from the Step section.
    #[must_use]
    pub fn last_copied_uri(&self) -> Option<&str> {
        self.last_copied_uri.as_deref()
    }
}

/// Read `(column, storage_type)` pairs for `table` directly from the Protocol's
/// run database when no cached profile is available yet (for example, opening
/// Edit step on a sink that targets a derived table).
fn describe_protocol_table_facts(
    dir: &std::path::Path,
    table: &str,
) -> Vec<crate::one_step::ColumnFacts> {
    let Some(db) = arc::spec::Manifest::load(dir)
        .ok()
        .and_then(|manifest| crate::node_rows::run_database(dir, &manifest))
    else {
        return Vec::new();
    };
    let Ok(conn) = duckdb::Connection::open_in_memory() else {
        return Vec::new();
    };
    let esc = db.to_string_lossy().replace('\'', "''");
    if conn
        .execute_batch(&format!(
            "ATTACH '{esc}' AS __sink_edit_cols (READ_ONLY); USE __sink_edit_cols;"
        ))
        .is_err()
    {
        return Vec::new();
    }
    let quoted = table
        .split('.')
        .map(|part| format!("\"{}\"", part.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(".");
    let sql = format!("SELECT * FROM {quoted}");
    let Ok(cols) = brightfield_engine::join_profile::describe_query_columns(&conn, &sql) else {
        return Vec::new();
    };
    cols.into_iter()
        .map(|(column, storage)| crate::one_step::ColumnFacts {
            column,
            label: None,
            leaf: storage.clone(),
            storage,
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows: 0,
            nulls: 0,
            invalid: 0,
            min: None,
            max: None,
            moments: None,
            distinct: 0,
            distinct_approximate: false,
            top_values: Vec::new(),
            temporal: None,
            title: None,
            icon: None,
            representation: crate::representation::Representation::default(),
        })
        .collect()
}
