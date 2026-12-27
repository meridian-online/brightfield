//! The window's side of what the inspector reads from the Protocol's manifest
//! beside its steps' work: the settings form of a saved step
//! ([`crate::step_settings`]) and the parameters its runs take
//! ([`crate::run_params`]).

use super::rails::ManifestMark;
use super::MeridianApp;
use crate::run_params::{ParamEdit, ParamField};
use crate::step_settings::{MakingSettings, SettingsEvent, SettingsView, StepSettings};

/// What the inspector reads from one state of a manifest on disk.
pub(super) struct ManifestFacts {
    mark: ManifestMark,
    text: String,
    /// Each declared parameter and its default, in the manifest's order.
    params: Vec<(String, Option<String>)>,
    /// The settings of the step last asked for, by its name.
    settings: Option<(String, Option<StepSettings>)>,
}

impl ManifestFacts {
    fn read(path: &std::path::Path, mark: ManifestMark) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        // A manifest that does not load declares nothing here; the window says
        // why it does not where it opens and runs it.
        let params = brightfield_protocol::parse_manifest_str(&text)
            .map(|manifest| {
                manifest
                    .params
                    .into_iter()
                    .map(|(name, param)| (name, param.default))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            mark,
            text,
            params,
            settings: None,
        }
    }

    fn settings_of(&mut self, step: &str) -> Option<&StepSettings> {
        if self.settings.as_ref().is_none_or(|(held, _)| held != step) {
            let read = StepSettings::read(&self.text, step).ok().flatten();
            self.settings = Some((step.to_string(), read));
        }
        self.settings.as_ref().and_then(|(_, read)| read.as_ref())
    }
}

impl MeridianApp {
    /// Hand the inspector the described step's settings and the Protocol's
    /// parameters, from the manifest as it is on disk. `visible` is whether the
    /// Inspector tab is drawn, and nothing is read while it is not.
    pub(super) fn sync_manifest_facts(&mut self, visible: bool) {
        let doc = &mut self.protocol.doc;
        doc.step_settings = None;
        doc.run_params.clear();
        if !visible {
            return;
        }
        let Some(dir) = self.step_values_dir() else {
            self.manifest_facts = None;
            return;
        };
        let path = dir.join(arc::spec::MANIFEST_FILENAME);
        let mark = ManifestMark::of(&path);
        if self.manifest_facts.as_ref().is_none_or(|f| f.mark != mark) {
            self.manifest_facts = Some(ManifestFacts::read(&path, mark));
        }
        let may_run = self.restricted.is_none() && self.held_untrusted().is_none();
        let Some(facts) = self.manifest_facts.as_mut() else {
            return;
        };
        let doc = &mut self.protocol.doc;
        if may_run && !facts.params.is_empty() {
            let mut given = crate::run_params::given(&dir);
            doc.run_params = facts
                .params
                .iter()
                .map(|(name, default)| ParamField {
                    name: name.clone(),
                    default: default.clone(),
                    value: given.remove(name).unwrap_or_default(),
                    last: doc.model.last_run_param(name),
                })
                .collect();
        }
        let step = doc
            .model
            .inspected_step(doc.canvas_holds.node())
            .filter(|step| doc.model.is_saved_step(step));
        doc.step_settings = step.and_then(|step| {
            let mut lines = facts.settings_of(step)?.lines();
            if let Some(recorded) = doc.model.recorded_step(step) {
                lines.extend(crate::step_settings::last_run_lines(recorded));
            }
            Some(SettingsView {
                step: step.to_string(),
                lines,
            })
        });
    }

    /// Take what was typed in a Run parameters field, for the Protocol's next
    /// runs, and ask `StepPane` to refresh its preview with the new values.
    pub(super) fn apply_param_edit(&mut self, ctx: &egui::Context, (name, value): &ParamEdit) {
        if let Some(dir) = self.step_values_dir() {
            crate::run_params::give(&dir, name, value);
            self.refresh_step_preview_for_params(ctx);
        }
    }

    /// The step settings form in the inspector's Operation section, if open.
    #[must_use]
    pub fn making_settings(&self) -> Option<&MakingSettings> {
        self.charts.doc.making_settings()
    }

    /// Mutable access to the open step settings form, if any.
    pub fn making_settings_mut(&mut self) -> Option<&mut MakingSettings> {
        self.charts.doc.making_settings_mut()
    }

    /// **Step settings**: open the settings of the saved step `step` in the
    /// inspector's Operation section. Settings already open on the same step
    /// are kept as they are, and a refusal leaves any open form alone. Returns
    /// whether the form is open; otherwise [`Self::operation_said`] holds why not.
    pub fn start_step_settings(&mut self, step: &str, ctx: &egui::Context) -> bool {
        if self
            .charts
            .doc
            .making_settings()
            .is_some_and(|making| making.opened.step == step)
        {
            self.open_rail_on_form();
            ctx.request_repaint();
            return true;
        }
        if let Some(refusal) = self.edit_step_refusal() {
            self.say_operation(ctx, refusal);
            return false;
        }
        let Some(dir) = self.editable_protocol_dir() else {
            return false;
        };
        let read = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
            .map_err(|e| e.to_string())
            .and_then(|text| StepSettings::read(&text, step));
        let opened = match read {
            Ok(Some(opened)) => opened,
            Ok(None) => {
                self.say_operation(ctx, format!("{step} is not in the Protocol file yet."));
                return false;
            }
            Err(why) => {
                self.say_operation(ctx, format!("Could not read the Protocol file: {why}"));
                return false;
            }
        };
        self.close_open_forms(ctx);
        self.operation.clear_said();
        let making = MakingSettings::open(opened, crate::edition::current());
        self.charts.doc.set_making_settings(making);
        self.open_rail_on_form();
        ctx.request_repaint();
        true
    }

    /// Close the open settings form, writing nothing, and put the rail back.
    pub fn drop_settings_form(&mut self, ctx: &egui::Context) {
        if self.charts.doc.take_making_settings().is_none() {
            return;
        }
        self.restore_rail_after_ask();
        ctx.request_repaint();
    }

    /// Write what the open settings form changed into its step through arc, as
    /// one version, then lay the Protocol out again. A form nothing was changed
    /// in closes and writes nothing. Returns `true` when saved (or when no form
    /// is open); otherwise the form stays open, its fault or arc's refusal on
    /// the status band.
    pub fn save_step_settings(&mut self, ctx: &egui::Context) -> bool {
        let Some(making) = self.charts.doc.making_settings().cloned() else {
            return true;
        };
        if let Some(fault) = making.fault() {
            self.say_operation(ctx, fault);
            return false;
        }
        let Some(dir) = self.editable_protocol_dir() else {
            let refusal = self.edit_step_refusal().unwrap_or_default();
            self.say_operation(ctx, refusal);
            return false;
        };
        let step = &making.opened.step;
        let written = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
            .map_err(|e| e.to_string())
            .and_then(|text| making.edits(&text))
            .and_then(|edits| {
                crate::manifest_edit::write(&dir, &edits, self.history.as_ref())?;
                Ok(!edits.is_empty())
            });
        let changed = match written {
            Ok(changed) => changed,
            Err(why) => {
                self.say_operation(ctx, format!("Could not save {step}: {why}"));
                return false;
            }
        };
        self.drop_settings_form(ctx);
        if changed {
            self.adopt_edited_step();
            self.say_operation(ctx, format!("Saved the settings of {step}"));
        }
        true
    }

    /// Answer the open settings form's buttons, and close it when a field at
    /// the grid's foot asks instead.
    pub(super) fn settings_form_frame(&mut self, ctx: &egui::Context) {
        let Some(making) = self.charts.doc.making_settings_mut() else {
            return;
        };
        match std::mem::take(&mut making.event) {
            SettingsEvent::Save => {
                self.save_step_settings(ctx);
            }
            SettingsEvent::Cancel => self.drop_settings_form(ctx),
            SettingsEvent::None | SettingsEvent::Changed => {
                if self.charts.doc.foot_asking().is_some() {
                    self.drop_settings_form(ctx);
                }
            }
        }
    }
}
