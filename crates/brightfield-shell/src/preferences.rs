//! The Preferences sheet: Appearance (`System` / `Light` / `Dark`), the Protocols folder, shown as
//! a path, with Choose… to pick another with the system's folder picker, and, once one is chosen,
//! the offer to move the old folder's Protocols into it. Below it, on a Mac, the button that asks
//! macOS to make Brightfield the default app for CSV, Parquet and DuckDB files
//! ([`crate::default_app`]). Below that, once a folder has been trusted with the Protocols beneath
//! it, the trusted folders, each with Remove.
//!
//! The sheet draws in the window's theme tokens inside the window's modal layer, as every sheet
//! does. What its controls ask for is answered by the window after the frame
//! ([`PreferencesAction`]), since the picker blocks the thread and a move reopens the Protocol.

use std::path::{Path, PathBuf};

use brightfield_workbench::chrome;
use serde_json::{Map, Value};

use crate::protocols_dir::{preferences_path, read_preferences, write_preferences};

/// JSON key in `preferences.json` storing whether the Protocol canvas draws the
/// optional ambient vector field behind the graph.
pub const AMBIENT_FIELD_KEY: &str = "protocol_canvas_ambient_field";

/// Read the ambient-field preference from `path`, defaulting to `false` when
/// the file is missing, unreadable, or omits the key.
#[must_use]
pub fn load_ambient_field_from(path: &Path) -> bool {
    let Ok(fields) = read_preferences(path) else {
        return false;
    };
    fields
        .get(AMBIENT_FIELD_KEY)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Read the ambient-field preference from this machine's `preferences.json`,
/// defaulting to `false`.
#[must_use]
pub fn load_ambient_field() -> bool {
    preferences_path().is_some_and(|path| load_ambient_field_from(&path))
}

/// Persist `enabled` under [`AMBIENT_FIELD_KEY`] in `path`, preserving existing
/// keys (`ambient_field_defaults_off_and_preserves_other_preference_keys`).
///
/// # Errors
/// Returns a message if an existing file cannot be read or parsed, or if
/// writing the updated file fails.
pub fn save_ambient_field_to(path: &Path, enabled: bool) -> Result<(), String> {
    let mut fields = if path.exists() {
        read_preferences(path)?
    } else {
        Map::new()
    };
    fields.insert(AMBIENT_FIELD_KEY.to_string(), Value::Bool(enabled));
    write_preferences(path, fields)
}

/// Persist `enabled` to this machine's `preferences.json`.
///
/// # Errors
/// Returns a message if no config directory exists or the file cannot be read
/// or written.
pub fn save_ambient_field(enabled: bool) -> Result<(), String> {
    let path = preferences_path()
        .ok_or_else(|| "This machine has no folder to keep Preferences in.".to_owned())?;
    save_ambient_field_to(&path, enabled)
}

/// The Preferences sheet's state: the offer to move, while one is waiting for an answer.
#[derive(Debug, Default)]
pub struct PreferencesSheet {
    /// The offer made when the Protocols folder was changed, until it is answered.
    pub offer: Option<MoveOffer>,
    /// Whether the window has already asked `arc assets list` for disk usage
    /// since this Preferences sheet opened.
    pub assets_requested: bool,
    /// Combined disk usage across Operator packs, Cached datasets, and visible
    /// Runtime artefacts, once loaded.
    pub assets_total_bytes: Option<u64>,
}

/// The offer, made once when the Protocols folder changes, to move what the old one holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveOffer {
    /// The Protocols folder before the change.
    pub from: PathBuf,
    /// The Protocols folder now.
    pub to: PathBuf,
    /// How many Protocols the old folder holds, as the door's tree reads it.
    pub count: usize,
}

/// Current usage-telemetry state rendered in the Preferences sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelemetryPreference {
    pub consent: crate::telemetry::ConsentState,
    pub has_log: bool,
}

/// Current reference-dataset index download setting rendered in Preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferenceIndexPreference {
    /// Whether Brightfield refreshes the compact reference index automatically
    /// when online.
    pub online: bool,
    /// Number of datasets in the active discovery index.
    pub dataset_count: usize,
    /// Source label (`"bundled offline copy"` or `"cached from open lake"`).
    pub source_label: &'static str,
    /// True while a conditional HTTP refresh is currently running.
    pub refreshing: bool,
}

/// What a control on the sheet asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreferencesAction {
    /// Switch the window's appearance preference (`System`, `Light`, or `Dark`).
    SetAppearance(crate::appearance::Appearance),
    /// Toggle the optional ambient background vector field behind the Protocol graph.
    SetAmbientField(bool),
    /// Choose another Protocols folder with the system's folder picker.
    Choose,
    /// Move the old folder's Protocols into the new one.
    Move,
    /// Leave them where they are.
    Leave,
    /// Stop trusting the folder at this place in the list of trusted folders.
    Untrust(usize),
    /// Ask macOS to make Brightfield the default app for CSV, Parquet and DuckDB files.
    MakeDefault,
    /// Turn opt-in usage sending on.
    EnableTelemetry,
    /// Turn opt-in usage sending off, deleting the install ID and any unsent events.
    DisableTelemetry,
    /// Open the public telemetry documentation (`docs/telemetry.md`).
    OpenTelemetryDocs,
    /// Open the local plain-text usage log (`telemetry.log`).
    OpenTelemetryLog,
    /// Open the Downloaded assets sheet.
    OpenDownloadedAssets,
    /// Open the Credentials sheet.
    OpenCredentials,
    /// Switch automatic online downloads of the reference-dataset discovery index on or off.
    SetReferenceIndexOnline(bool),
    /// Trigger an immediate refresh of the reference-dataset discovery index.
    RefreshReferenceIndex,
}

/// The button that asks macOS to make Brightfield the default app, on the first launch's question
/// and in Preferences.
pub const MAKE_DEFAULT: &str = "Make Brightfield the default";

/// Width kept beside the path for the Choose… button and the gap before it.
const CHOOSE_ROOM: f32 = 110.0;

/// `path` shortened in the middle to fit `room` points in `font`: the start and as many of the
/// last folders as fit, joined by an ellipsis, such as `/Users/…/Documents/Protocols`. The final
/// folder is always kept, even where it alone is wider than `room`.
pub(crate) fn elide_path(ui: &egui::Ui, path: &Path, font: &egui::FontId, room: f32) -> String {
    let full = path.display().to_string();
    let width = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE)
            .size()
            .x
    };
    if width(&full) <= room {
        return full;
    }
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    // The root and the first folder lead; the root's own text is the separator.
    let head = parts.len().min(2);
    let join = |part: &[String]| part.join("/").replacen("//", "/", 1);
    let mut best = String::new();
    for keep in (1..=parts.len().saturating_sub(head)).rev() {
        let tail = &parts[parts.len() - keep..];
        let candidate = format!("{}/\u{2026}/{}", join(&parts[..head]), tail.join("/"));
        best = candidate;
        if width(&best) <= room {
            break;
        }
    }
    if best.is_empty() {
        full
    } else {
        best
    }
}

/// What the sheet shows in the managed edition before a Protocols folder is chosen.
pub const NONE_CHOSEN: &str = "None chosen yet";

/// The inputs the Preferences sheet draws on one frame.
pub struct PreferencesInputs<'a> {
    pub sheet: &'a PreferencesSheet,
    pub appearance: crate::appearance::Appearance,
    pub ambient_field: bool,
    pub folder: Option<&'a Path>,
    pub overridden: Option<&'a str>,
    pub default_app: Option<&'a Result<(), String>>,
    pub trusted: &'a [PathBuf],
    pub telemetry: Option<TelemetryPreference>,
    pub credentials_count: usize,
    pub reference_index: Option<ReferenceIndexPreference>,
}

/// Draw the sheet's body: the Appearance selector, the Protocols folder
/// (`None` shown as [`NONE_CHOSEN`]), the move offer while one waits, the
/// default-app button where `default_app` says there is one (`Err` with why it
/// cannot be pressed in this launch), downloaded assets, usage telemetry, and
/// any trusted folders.
pub fn body(ui: &mut egui::Ui, inputs: &PreferencesInputs<'_>) -> Option<PreferencesAction> {
    use crate::appearance::Appearance;
    use meridian_egui::segmented::{segmented, Segmented, SegmentedOption};
    use meridian_egui::MeridianUi as _;
    let PreferencesInputs {
        sheet,
        appearance,
        ambient_field,
        folder,
        overridden,
        default_app,
        trusted,
        telemetry,
        credentials_count,
        reference_index,
    } = *inputs;
    let gap = ui.tokens().section_gap;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    let mut action = None;
    // Bounded scroll region so Preferences never overflows short viewports
    // (such as a 580 px chart window or the 640 px minimum height) or starves
    // ModalLayer's footer.
    let viewport_h = ui.ctx().content_rect().height();
    let max_h = (viewport_h - 160.0).clamp(220.0, 620.0);
    egui::ScrollArea::vertical()
        .id_salt("preferences-body")
        .max_height(max_h)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.label(egui::RichText::new("Appearance").strong());
            ui.label(
                egui::RichText::new(
                    "Follow your system appearance, or keep Brightfield in Light or Dark mode.",
                )
                .color(chrome::colour(sem.text.secondary)),
            );
            ui.add_space(meridian_design::spacing::SPACE_2);
            let appearance_options = [
                SegmentedOption::new(Appearance::System.label()),
                SegmentedOption::new(Appearance::Light.label()),
                SegmentedOption::new(Appearance::Dark.label()),
            ];
            let appearance_response = segmented(
                ui,
                Segmented::new(&appearance_options, appearance.index())
                    .accessible_name("Appearance"),
            );
            if let Some(chosen) = appearance_response.clicked.and_then(Appearance::from_index) {
                action = Some(PreferencesAction::SetAppearance(chosen));
            }
            ui.add_space(gap);
            ui.label(egui::RichText::new("Protocol canvas").strong());
            ui.label(
        egui::RichText::new(
            "Show a moving vector field behind the Protocol graph (holds still when unfocused or \
             under Reduce motion).",
        )
        .color(chrome::colour(sem.text.secondary)),
    );
            ui.add_space(meridian_design::spacing::SPACE_2);
            let ambient_options = [SegmentedOption::new("Off"), SegmentedOption::new("On")];
            let ambient_response = segmented(
                ui,
                Segmented::new(&ambient_options, usize::from(ambient_field))
                    .accessible_name("Ambient background field"),
            );
            if let Some(chosen) = ambient_response.clicked {
                action = Some(PreferencesAction::SetAmbientField(chosen == 1));
            }
            ui.add_space(gap);
            ui.label(egui::RichText::new("Protocols folder").strong());
            ui.label(
                egui::RichText::new(
                    "New Protocols are made here, and the front door lists what it holds.",
                )
                .color(chrome::colour(sem.text.secondary)),
            );
            ui.add_space(gap);
            ui.horizontal(|ui| {
                // Room for Choose… beside the path, so a long path gives up its middle rather than
                // widening the card past its rung.
                let room = if overridden.is_none() {
                    (ui.available_width() - CHOOSE_ROOM).max(0.0)
                } else {
                    ui.available_width()
                };
                match folder {
                    Some(folder) => {
                        let font = egui::TextStyle::Monospace.resolve(ui.style());
                        ui.label(
                            egui::RichText::new(elide_path(ui, folder, &font, room)).monospace(),
                        )
                        .on_hover_text(folder.display().to_string());
                    }
                    None => {
                        ui.label(
                            egui::RichText::new(NONE_CHOSEN)
                                .color(chrome::colour(sem.text.secondary)),
                        );
                    }
                }
                // The variable is for tests and portable installs, and wins over the setting, so the
                // sheet does not offer to change a setting that would not be used.
                if overridden.is_none()
                    && meridian_egui::button(ui, meridian_egui::Button::new("Choose\u{2026}"))
                        .clicked
                {
                    action = Some(PreferencesAction::Choose);
                }
            });
            if let Some(var) = overridden {
                ui.label(
                    egui::RichText::new(format!(
                "{var} sets the Protocols folder for this launch, so it cannot be changed here."
            ))
                    .color(chrome::colour(sem.text.secondary)),
                );
            }
            if let Some(offer) = &sheet.offer {
                ui.add_space(gap);
                let font = egui::TextStyle::Body.resolve(ui.style());
                let room = ui.available_width() * 0.4;
                ui.label(move_offer_question(
                    offer.count,
                    &elide_path(ui, &offer.from, &font, room),
                    &elide_path(ui, &offer.to, &font, room),
                ))
                .on_hover_text(format!(
                    "{} to {}",
                    offer.from.display(),
                    offer.to.display()
                ));
                ui.horizontal(|ui| {
                    if meridian_egui::button(ui, meridian_egui::Button::new("Move them")).clicked {
                        action = Some(PreferencesAction::Move);
                    }
                    if meridian_egui::button(ui, meridian_egui::Button::new("Leave them")).clicked {
                        action = Some(PreferencesAction::Leave);
                    }
                });
            }
            if let Some(can) = default_app {
                ui.add_space(gap);
                ui.label(egui::RichText::new("Default app").strong());
                ui.label(
            egui::RichText::new(
                "Make Brightfield the default app for CSV, Parquet and DuckDB files, so they open \
                 here when you double-click them. macOS asks you to confirm each kind of file.",
            )
            .color(chrome::colour(sem.text.secondary)),
        );
                let button = ui.add_enabled(can.is_ok(), egui::Button::new(MAKE_DEFAULT));
                let button = match can {
                    Ok(()) => {
                        button.on_hover_text("macOS asks about each kind. Choose Use, not Keep.")
                    }
                    Err(why) => button.on_disabled_hover_text(why.as_str()),
                };
                if button.clicked() {
                    action = Some(PreferencesAction::MakeDefault);
                }
            }
            ui.add_space(gap);
            ui.label(egui::RichText::new(crate::downloaded_assets::TITLE).strong());
            let assets_summary = match sheet.assets_total_bytes {
                Some(bytes) => format!(
                    "{} used across operator packs, cached datasets and runtime artefacts.",
                    crate::protocol::human_bytes(bytes)
                ),
                None => {
                    "Operator packs, cached datasets and runtime artefacts stored on this computer."
                        .to_string()
                }
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(assets_summary).color(chrome::colour(sem.text.secondary)),
                );
                if meridian_egui::button(
                    ui,
                    meridian_egui::Button::new(crate::downloaded_assets::PREFERENCES_MANAGE_LABEL),
                )
                .clicked
                {
                    action = Some(PreferencesAction::OpenDownloadedAssets);
                }
            });
            ui.add_space(gap);
            ui.label(egui::RichText::new(crate::credentials_sheet::TITLE).strong());
            let credentials_summary = match credentials_count {
                0 => "No saved credentials.".to_string(),
                1 => "1 saved credential.".to_string(),
                n => format!("{n} saved credentials."),
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(credentials_summary)
                        .color(chrome::colour(sem.text.secondary)),
                );
                if meridian_egui::button(
                    ui,
                    meridian_egui::Button::new(crate::credentials_sheet::PREFERENCES_MANAGE_LABEL),
                )
                .clicked
                {
                    action = Some(PreferencesAction::OpenCredentials);
                }
            });
            if let Some(ref_pref) = reference_index {
                ui.add_space(gap);
                ui.label(egui::RichText::new("Reference datasets").strong());
                ui.label(
                    egui::RichText::new(
                        "Download the small index of Meridian reference datasets automatically \
                         when online so Brightfield can suggest joins. Matching runs on your \
                         computer; your values are never sent anywhere. A dataset downloads only \
                         when you accept a join.",
                    )
                    .color(chrome::colour(sem.text.secondary)),
                );
                ui.add_space(meridian_design::spacing::SPACE_2);
                let ref_options = [
                    SegmentedOption::new("Online"),
                    SegmentedOption::new("Offline only"),
                ];
                let ref_selected = usize::from(!ref_pref.online);
                let ref_response = segmented(
                    ui,
                    Segmented::new(&ref_options, ref_selected)
                        .accessible_name("Reference datasets"),
                );
                if let Some(idx) = ref_response.clicked {
                    let want_online = idx == 0;
                    if want_online != ref_pref.online {
                        action = Some(PreferencesAction::SetReferenceIndexOnline(want_online));
                    }
                }
                ui.add_space(meridian_design::spacing::SPACE_1);
                let status_text = if ref_pref.refreshing {
                    "Refreshing reference dataset index\u{2026}".to_string()
                } else {
                    format!(
                        "{} datasets indexed \u{b7} {}.",
                        ref_pref.dataset_count, ref_pref.source_label
                    )
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(status_text).color(chrome::colour(sem.text.secondary)),
                    );
                    if ref_pref.online
                        && !ref_pref.refreshing
                        && meridian_egui::button(ui, meridian_egui::Button::new("Refresh now"))
                            .clicked
                    {
                        action = Some(PreferencesAction::RefreshReferenceIndex);
                    }
                });
            }
            if let Some(pref) = telemetry {
                use crate::telemetry::ui::{
                    equal_consent_button, CARD_BODY, DONT_SEND_LABEL, MANAGED_OFF_NOTE,
                    OPEN_LOG_LABEL, SEE_WHATS_SENT_LABEL, SEND_USAGE_LABEL,
                };
                use crate::telemetry::ConsentState;

                ui.add_space(gap);
                ui.label(egui::RichText::new("Usage").strong());
                ui.label(egui::RichText::new(CARD_BODY).color(chrome::colour(sem.text.secondary)));
                ui.add_space(meridian_design::spacing::SPACE_2);
                match pref.consent {
                    ConsentState::ManagedOff => {
                        ui.label(
                            egui::RichText::new(MANAGED_OFF_NOTE)
                                .color(chrome::colour(sem.text.secondary)),
                        );
                        ui.add_space(meridian_design::spacing::SPACE_2);
                        ui.horizontal(|ui| {
                            let _ = equal_consent_button(ui, SEND_USAGE_LABEL, false, false);
                            let _ = equal_consent_button(ui, DONT_SEND_LABEL, false, true);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                egui::RichText::new(SEE_WHATS_SENT_LABEL)
                                                    .color(chrome::colour(sem.text.secondary)),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        action = Some(PreferencesAction::OpenTelemetryDocs);
                                    }
                                },
                            );
                        });
                    }
                    ConsentState::Enabled | ConsentState::Disabled | ConsentState::Undecided => {
                        let is_on = pref.consent == ConsentState::Enabled;
                        let is_undecided = pref.consent == ConsentState::Undecided;
                        let status = if is_on {
                            "Currently sending usage under a random install ID."
                        } else {
                            "Not sending usage."
                        };
                        ui.label(
                            egui::RichText::new(status).color(chrome::colour(sem.text.secondary)),
                        );
                        ui.add_space(meridian_design::spacing::SPACE_2);
                        ui.horizontal(|ui| {
                            if equal_consent_button(ui, SEND_USAGE_LABEL, !is_on, is_on).clicked() {
                                action = Some(PreferencesAction::EnableTelemetry);
                            }
                            if equal_consent_button(
                                ui,
                                DONT_SEND_LABEL,
                                is_on || is_undecided,
                                !is_on && !is_undecided,
                            )
                            .clicked()
                            {
                                action = Some(PreferencesAction::DisableTelemetry);
                            }
                            if pref.has_log
                                && meridian_egui::button(
                                    ui,
                                    meridian_egui::Button::new(OPEN_LOG_LABEL),
                                )
                                .clicked
                            {
                                action = Some(PreferencesAction::OpenTelemetryLog);
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                egui::RichText::new(SEE_WHATS_SENT_LABEL)
                                                    .color(chrome::colour(sem.text.secondary)),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        action = Some(PreferencesAction::OpenTelemetryDocs);
                                    }
                                },
                            );
                        });
                    }
                }
            }
            if !trusted.is_empty() {
                ui.add_space(gap);
                ui.label(egui::RichText::new("Trusted folders").strong());
                ui.label(
            egui::RichText::new(
                "Protocols in these folders run when they open, including ones added later.",
            )
            .color(chrome::colour(sem.text.secondary)),
        );
                egui::ScrollArea::vertical()
                    .id_salt("preferences-trusted-folders")
                    .max_height(160.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (index, trusted) in trusted.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let font = egui::TextStyle::Monospace.resolve(ui.style());
                                let room = (ui.available_width() - CHOOSE_ROOM).max(0.0);
                                ui.label(
                                    egui::RichText::new(elide_path(ui, trusted, &font, room))
                                        .monospace(),
                                )
                                .on_hover_text(trusted.display().to_string());
                                if meridian_egui::button(ui, meridian_egui::Button::new("Remove"))
                                    .clicked
                                {
                                    action = Some(PreferencesAction::Untrust(index));
                                }
                            });
                        }
                    });
            }
        });
    action
}

/// What the sheet asks once a new Protocols folder is chosen and the old one holds `count`
/// Protocols: whether to move them from `from` to `to`, and for more than one, how the move goes.
#[must_use]
pub fn move_offer_question(count: usize, from: &str, to: &str) -> String {
    if count == 1 {
        format!("Move the Protocol in {from} to {to}?")
    } else {
        format!(
            "Move the {count} Protocols in {from} to {to}? Brightfield will move each Protocol \
             one by one and stop if a folder cannot be moved."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        load_ambient_field_from, move_offer_question, save_ambient_field_to, AMBIENT_FIELD_KEY,
    };

    /// One Protocol is asked about on its own, and several with how the move goes.
    #[test]
    fn the_move_offer_says_how_several_protocols_move() {
        assert_eq!(
            move_offer_question(1, "~/Old", "~/New"),
            "Move the Protocol in ~/Old to ~/New?"
        );
        assert_eq!(
            move_offer_question(3, "~/Old", "~/New"),
            "Move the 3 Protocols in ~/Old to ~/New? Brightfield will move each Protocol one by \
             one and stop if a folder cannot be moved."
        );
    }

    #[test]
    fn ambient_field_defaults_off_and_preserves_other_preference_keys() {
        let dir = std::env::temp_dir().join(format!("bf-ambient-pref-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("preferences.json");

        assert!(!load_ambient_field_from(&path));

        std::fs::write(&path, r#"{"appearance":"dark"}"#).expect("seed prefs");
        assert!(!load_ambient_field_from(&path));

        save_ambient_field_to(&path, true).expect("save on");
        assert!(load_ambient_field_from(&path));
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read"))
                .expect("valid json");
        assert_eq!(parsed["appearance"], "dark");
        assert_eq!(parsed[AMBIENT_FIELD_KEY], true);

        save_ambient_field_to(&path, false).expect("save off");
        assert!(!load_ambient_field_from(&path));

        std::fs::write(&path, "{corrupt").expect("corrupt prefs");
        assert!(!load_ambient_field_from(&path));
        assert!(save_ambient_field_to(&path, true).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).expect("corrupt preserved"),
            "{corrupt"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
