//! The Save a copy to share dialog: drawing only, called from the window.
//!
//! Lists what will travel in the Protocol archive (sources with their fate
//! and size, any credentials that stay behind, and the last run's results),
//! surfaces any refusal in a Warning [`Callout`] pointing to shared storage
//! and Managed datasets, offers bringing small outside files into the Protocol
//! folder first, and gates the primary Save button behind one explicit reason
//! when the Protocol is not yet shareable.

use std::path::PathBuf;

use brightfield_workbench::chrome;
use brightfield_workbench::subject::RunState;
use meridian_design::{semantic, Role};
use meridian_egui::{button, Button, Callout, CalloutTone, MeridianUi as _, Popover, Weight};

use crate::protocol::human_bytes;
use crate::share_protocol::{Credential, Fate, SharePlan};

/// The reason Save gives when the Protocol has not been run since its steps
/// last changed.
pub const RUN_TO_SHARE_REASON: &str = "Run the Protocol to share it.";

/// The reason Save gives while small outside files still need bringing in.
pub const BRING_IN_FIRST_REASON: &str = "Bring the files in first.";

/// Label on the Managed datasets door link shown beside a blocker callout.
pub const MANAGED_DATASETS_LABEL: &str = "Managed datasets \u{2197}";

/// Detail copy shown beside each declared secret env var in the Share dialog.
pub const KEYCHAIN_SECRET_DETAIL: &str =
    "stays here: stored in your Keychain (only its name travels, in the Protocol file)";

/// Live state held by the window while the Save a copy to share dialog is open.
#[derive(Debug, Clone)]
pub struct ShareDialogState {
    /// The Protocol folder being shared.
    pub dir: PathBuf,
    /// The share plan computed for [`Self::dir`].
    pub plan: SharePlan,
    /// The Protocol's current run state when the dialog opened or last refreshed.
    pub run_state: RunState,
    /// Error from the last bring-in attempt, if any.
    pub bring_in_error: Option<String>,
}

/// Geometry and button state drawn on the last frame the Share dialog was open,
/// for tests to locate buttons and read the Save button's unavailable reason.
#[derive(Debug, Clone, Default)]
pub struct ShareDialogDrawn {
    /// Bounding rect of the primary Save button.
    pub save_rect: Option<egui::Rect>,
    /// Why Save is unavailable on this frame, if any.
    pub save_unavailable: Option<String>,
    /// Bounding rect of the "Bring ... into ..." button, when shown.
    pub bring_in_rect: Option<egui::Rect>,
    /// Bounding rect of the "Managed datasets ↗" button, when shown.
    pub managed_datasets_rect: Option<egui::Rect>,
    /// Bounding rect of the Cancel button.
    pub cancel_rect: Option<egui::Rect>,
}

/// The action the user chose inside the Share dialog on this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShareDialogAction {
    /// Nothing was clicked this frame.
    #[default]
    None,
    /// Save the Protocol archive.
    Save,
    /// Bring the small outside files into the Protocol folder and re-run.
    BringIn,
    /// Open the early-access page for Managed datasets (`early-access-dataset`).
    ManagedDatasets,
    /// Close the dialog without writing anything.
    Cancel,
}

/// What [`show`] returned for one frame.
#[derive(Debug, Clone, Default)]
pub struct ShareDialogOutput {
    /// The action clicked on this frame, if any.
    pub action: ShareDialogAction,
    /// Where the dialog's controls landed on this frame.
    pub drawn: ShareDialogDrawn,
}

/// Why the dialog's primary Save button is unavailable, or `None` when Save is
/// ready.
///
/// Precedence: a blocker (too-large file, outside dotenv or other refused
/// path) comes first because running would not unblock it; files to bring in
/// come next because bringing them in runs the Protocol; a non-current or
/// in-progress run comes last.
#[must_use]
pub fn save_unavailable_reason(
    plan: &SharePlan,
    run_state: RunState,
    running: bool,
) -> Option<String> {
    if let Some(blocker) = plan.blocker() {
        return Some(blocker);
    }
    if !plan.to_bring_in().is_empty() {
        return Some(BRING_IN_FIRST_REASON.to_string());
    }
    if running || !run_state.is_current() {
        return Some(RUN_TO_SHARE_REASON.to_string());
    }
    None
}

/// Build the warning callout body explaining why a blocked Protocol cannot
/// travel and what the analyst can do instead.
fn blocker_body(plan: &SharePlan) -> String {
    let too_large: Vec<String> = plan
        .sources
        .iter()
        .filter(|s| s.fate == Fate::TooLarge)
        .map(|s| match s.bytes {
            Some(bytes) => format!("{} ({})", s.label, human_bytes(bytes)),
            None => s.label.clone(),
        })
        .collect();
    if too_large.is_empty() {
        "The recipient's copy could not read this data from where it is now. Move it inside the \
         Protocol's folder, put the data in storage both of you can read (https, S3), or use \
         Managed datasets."
            .to_string()
    } else {
        let joined = too_large.join(", ");
        let verb = if too_large.len() == 1 { "is" } else { "are" };
        format!(
            "{joined} {verb} over the 10 MB limit and stored only on this computer, so the \
             recipient's copy could not read it. Put the data in storage both of you can read \
             (https, S3), or use Managed datasets."
        )
    }
}

/// Draw the body of the Save a copy to share modal card.
#[must_use]
pub fn show(ui: &mut egui::Ui, state: &ShareDialogState, running: bool) -> ShareDialogOutput {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let mut output = ShareDialogOutput::default();

    let primary_ink = chrome::colour(sem.text.primary);
    let secondary_ink = chrome::colour(sem.text.secondary);
    let warning_ink = chrome::colour(sem.role(Role::Warning).foreground.base);

    // Sources, credentials and results list: everything that travels or stays behind.
    if !state.plan.sources.is_empty() || !state.plan.credentials.is_empty() {
        for source in &state.plan.sources {
            let (detail, detail_ink) = match source.fate {
                Fate::Reference => ("travels as a reference".to_string(), secondary_ink),
                Fate::Travels => {
                    let size = source.bytes.map(human_bytes);
                    let line = size.map_or_else(
                        || "travels in the folder".to_string(),
                        |s| format!("{s} \u{00b7} travels in the folder"),
                    );
                    (line, secondary_ink)
                }
                Fate::BringIn => {
                    let size = source.bytes.map(human_bytes);
                    let line = size.map_or_else(
                        || "outside the folder \u{00b7} bring in to travel".to_string(),
                        |s| format!("{s} \u{00b7} outside the folder"),
                    );
                    (line, secondary_ink)
                }
                Fate::TooLarge => {
                    let size = source.bytes.map(human_bytes);
                    let line = size.map_or_else(
                        || "over 10 MB \u{00b7} cannot travel".to_string(),
                        |s| format!("{s} \u{00b7} over 10 MB, cannot travel"),
                    );
                    (line, warning_ink)
                }
            };
            list_entry_row(ui, &source.label, &detail, primary_ink, detail_ink);
        }

        for cred in &state.plan.credentials {
            match cred {
                Credential::Stays(path) => {
                    list_entry_row(
                        ui,
                        path,
                        "stays here: credentials",
                        primary_ink,
                        secondary_ink,
                    );
                }
                Credential::Refused(path) => {
                    list_entry_row(
                        ui,
                        path,
                        "outside the folder, cannot travel",
                        primary_ink,
                        warning_ink,
                    );
                }
                Credential::KeychainDeclared { env_var } => {
                    list_entry_row(
                        ui,
                        env_var,
                        KEYCHAIN_SECRET_DETAIL,
                        primary_ink,
                        secondary_ink,
                    );
                }
            }
        }
    }

    // Last run's results row.
    let results_label = format!("Results \u{00b7} {}", human_bytes(state.plan.results_bytes));
    list_entry_row(
        ui,
        &results_label,
        "last run's results travel, so charts show before the recipient trusts the Protocol",
        primary_ink,
        secondary_ink,
    );

    // Blocker Warning Callout and Managed datasets link.
    let blocker = state.plan.blocker();
    if let Some(title) = blocker.as_deref() {
        ui.add_space(t.section_gap);
        let body = blocker_body(&state.plan);
        Callout::new(CalloutTone::Warning, title)
            .body(&body)
            .show(ui);
        ui.add_space(t.space[2]);
        let link = button(
            ui,
            Button::new(MANAGED_DATASETS_LABEL).weight(Weight::Quiet),
        );
        output.drawn.managed_datasets_rect = Some(link.response.rect);
        if link.clicked {
            output.action = ShareDialogAction::ManagedDatasets;
        }
    }

    // Bring small outside files into the Protocol folder first.
    let to_bring_in = state.plan.to_bring_in();
    if blocker.is_none() && !to_bring_in.is_empty() {
        ui.add_space(t.section_gap);
        let count = to_bring_in.len();
        let noun = if count == 1 { "file" } else { "files" };
        let bring_label = format!(
            "Bring {count} {noun} into {} ({})",
            state.plan.name,
            human_bytes(state.plan.bring_in_bytes())
        );
        let mut bring_btn = Button::new(&bring_label);
        if running {
            bring_btn = bring_btn.unavailable("Wait for the run to finish.");
        }
        let bring = button(ui, bring_btn);
        output.drawn.bring_in_rect = Some(bring.response.rect);
        if bring.clicked {
            output.action = ShareDialogAction::BringIn;
        }
        if let Some(anchor) = bring.pointed_unavailable {
            let _ = Popover::show_reason(
                ui.ctx(),
                "share-dialog-bring-in-reason",
                anchor,
                "Wait for the run to finish.",
                None,
            );
        }
        ui.add_space(t.space[1]);
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "The original files stay where they are, and the Protocol reads its own \
                     copies from then on.",
                )
                .small()
                .color(secondary_ink),
            )
            .wrap(),
        );
    }

    if let Some(err) = state.bring_in_error.as_deref() {
        ui.add_space(t.section_gap);
        Callout::new(CalloutTone::Warning, "Could not bring files in")
            .body(err)
            .show(ui);
    }

    // Footer: Save (primary) and Cancel, plus the Save unavailable reason when not already in a callout.
    let save_reason = save_unavailable_reason(&state.plan, state.run_state, running);
    output.drawn.save_unavailable = save_reason.clone();

    ui.add_space(t.section_gap);
    if blocker.is_none() {
        if let Some(reason) = save_reason.as_deref() {
            ui.add(
                egui::Label::new(egui::RichText::new(reason).small().color(secondary_ink)).wrap(),
            );
            ui.add_space(t.space[2]);
        }
    }

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.control_gap;
        let mut save_btn = Button::new("Save").weight(Weight::Primary);
        if let Some(reason) = save_reason.as_deref() {
            save_btn = save_btn.unavailable(reason);
        }
        let save = button(ui, save_btn);
        output.drawn.save_rect = Some(save.response.rect);
        if save.clicked {
            output.action = ShareDialogAction::Save;
        }
        if let (Some(anchor), Some(reason)) = (save.pointed_unavailable, save_reason.as_deref()) {
            let _ =
                Popover::show_reason(ui.ctx(), "share-dialog-save-reason", anchor, reason, None);
        }

        let cancel = button(ui, Button::new("Cancel"));
        output.drawn.cancel_rect = Some(cancel.response.rect);
        if cancel.clicked {
            output.action = ShareDialogAction::Cancel;
        }
    });

    output
}

/// One row in the dialog's travel list: label on the first line, fate/size/reason
/// beside or beneath it in muted ink.
fn list_entry_row(
    ui: &mut egui::Ui,
    label: &str,
    detail: &str,
    primary_ink: egui::Color32,
    detail_ink: egui::Color32,
) {
    let t = ui.tokens();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = t.control_gap;
        ui.label(egui::RichText::new(label).color(primary_ink));
        ui.label(egui::RichText::new(detail).small().color(detail_ink));
    });
    ui.add_space(t.space[1]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share_protocol::{plan, SEED_LIMIT};

    fn make_temp_protocol(manifest: &str, files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join(arc::spec::MANIFEST_FILENAME), manifest).expect("manifest");
        for (rel, bytes) in files {
            let path = dir.path().join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parent");
            }
            std::fs::write(path, bytes).expect("file");
        }
        dir
    }

    #[test]
    fn save_unavailable_reason_checks_blocker_then_bring_in_then_run_state() {
        let dir = make_temp_protocol(
            "name: fresh\nengine: duckdb\nsteps:\n  - name: s\n    sql: models/s.sql\n",
            &[
                ("data/a.csv", b"x\n1\n"),
                (
                    "models/s.sql",
                    b"CREATE TABLE s AS SELECT * FROM read_csv('data/a.csv');",
                ),
            ],
        );
        let p = plan(dir.path()).expect("plan");
        assert_eq!(save_unavailable_reason(&p, RunState::Fresh, false), None);
        assert_eq!(
            save_unavailable_reason(&p, RunState::StaleOwnEdit, false).as_deref(),
            Some(RUN_TO_SHARE_REASON)
        );
        assert_eq!(
            save_unavailable_reason(&p, RunState::NeverRun, false).as_deref(),
            Some(RUN_TO_SHARE_REASON)
        );
        assert_eq!(
            save_unavailable_reason(&p, RunState::Fresh, true).as_deref(),
            Some(RUN_TO_SHARE_REASON)
        );

        // Outside small file: Bring in first even if stale.
        let outside = tempfile::tempdir().expect("outside");
        let small = outside.path().join("small.csv");
        std::fs::write(&small, b"x\n1\n").expect("small");
        let bring_dir = make_temp_protocol(
            "name: bring\nengine: duckdb\nsteps:\n  - name: s\n    sql: models/s.sql\n",
            &[(
                "models/s.sql",
                format!(
                    "CREATE TABLE s AS SELECT * FROM read_csv('{}');",
                    small.display()
                )
                .as_bytes(),
            )],
        );
        let bring_plan = plan(bring_dir.path()).expect("bring plan");
        assert_eq!(
            save_unavailable_reason(&bring_plan, RunState::NeverRun, false).as_deref(),
            Some(BRING_IN_FIRST_REASON)
        );

        // Too-large file: blocker wins over bring-in and run state.
        let big = outside.path().join("huge.csv");
        let f = std::fs::File::create(&big).expect("big");
        f.set_len(SEED_LIMIT + 1).expect("set_len");
        let blocked_dir = make_temp_protocol(
            "name: blocked\nengine: duckdb\nsteps:\n  - name: s\n    sql: models/s.sql\n",
            &[(
                "models/s.sql",
                format!(
                    "CREATE TABLE s AS SELECT * FROM read_csv('{}');",
                    big.display()
                )
                .as_bytes(),
            )],
        );
        let blocked_plan = plan(blocked_dir.path()).expect("blocked plan");
        assert_eq!(
            save_unavailable_reason(&blocked_plan, RunState::NeverRun, false).as_deref(),
            Some("huge.csv cannot travel.")
        );
    }
}
