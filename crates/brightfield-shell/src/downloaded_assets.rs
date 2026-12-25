//! The Downloaded assets sheet: a calm, categorised view of the
//! data supporting `arc` on this computer.
//!
//! Three categories open in a fixed first-view shape so disk management never
//! turns into cleaning a filing cabinet:
//!
//! - **Operator packs** (expanded by default, low cardinality): one row per
//!   pack in the catalogue, showing its name, disk or download size, revision
//!   and freshness status, a primary Download/Update action (or live inline
//!   progress with Cancel), and a `...` menu for Update, Inspect and Remove.
//!   Expanding Inspect reveals SHA-256 digests, licence, operators using it,
//!   local path (with Reveal in Finder on macOS), and a per-revision Remove
//!   button for each installed revision. Row-level Remove removes a single
//!   installed revision at once and asks confirmation when several revisions
//!   would be deleted together.
//! - **Cached datasets** (collapsed by default): aggregate file count and size
//!   with Expand and Clear.
//! - **Runtime artefacts** (collapsed by default): aggregate size with Expand
//!   showing the 2 to 4 runtime-managed stores (omitting `uv` cache and DuckDB
//!   extensions in [`Edition::Managed`]), the earlier versions of examples when
//!   there are any, and Clear where safe.
//!
//! Downloaded assets is a pure machine-store manager: its actions drive `arc
//! assets` only and never edit an open Protocol's `arcform.yaml`. The one
//! exception is Clear on the earlier versions of Brightfield's own examples,
//! which [`crate::earlier_examples`] does without arc.

use std::path::PathBuf;

use brightfield_workbench::chrome;
use meridian_design::semantic;
use meridian_egui::{button, Button, Callout, CalloutTone, MeridianUi as _, Popover, Weight};

use crate::asset_confirm::{DownloadPhase, DownloadProgress};
use crate::assets::{
    InstalledVia, OperatorPackStatus, OperatorPackSummary, PackInspectReport, PackPolicy,
    ProtocolPinState, RuntimeArtefactItem, StorageSummary,
};
use crate::edition::Edition;
use crate::protocol::human_bytes;

/// The modal title for the Downloaded assets sheet.
pub const TITLE: &str = "Downloaded assets";

/// What the sheet says beside its loading cue while it reads what is on disk.
const READING_ASSETS: &str = "Reading downloaded assets\u{2026}";

/// The link label used on the missing-pack canvas banner and Download confirmation sheet.
pub const MANAGE_LABEL: &str = "Manage downloaded assets";

/// The button label inside Preferences' Downloaded assets section.
pub const PREFERENCES_MANAGE_LABEL: &str = "Manage\u{2026}";

/// What an interactive control on the Downloaded assets sheet asked the window to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadedAssetsAction {
    /// Download (or re-download if damaged) the named operator pack.
    Download(String),
    /// Update the named operator pack to the latest compiled-in revision.
    Update(String),
    /// Cancel the active download for the named operator pack.
    CancelTransfer(String),
    /// Remove all installed revisions of the named operator pack.
    RemovePack(String),
    /// Remove one installed revision of the named operator pack.
    RemoveRevision { pack_id: String, rev: String },
    /// Clear a disposable storage category (`cached-datasets`, `working-dbs` or
    /// [`crate::earlier_examples::CLEAR_CATEGORY`]).
    ClearCategory(String),
    /// Reveal the given local path in Finder (or system file manager).
    RevealInFinder(PathBuf),
    /// Refresh the storage summary from `arc assets list --json`.
    Refresh,
}

/// What [`body`] returns after one frame of drawing the Downloaded assets sheet.
#[derive(Debug, Default)]
pub struct SheetFrameOutput {
    /// An action requested by clicking a control this frame.
    pub action: Option<DownloadedAssetsAction>,
    /// Pack id whose inline Inspect section was opened this frame, so the
    /// window can fetch detailed metadata via `arc assets inspect <id> --json`.
    pub inspect_opened: Option<String>,
}

/// Live UI state for the Downloaded assets sheet.
#[derive(Debug, Default)]
pub struct DownloadedAssetsSheet {
    /// Most recent three-category storage summary from `arc assets list --json`.
    pub summary: Option<StorageSummary>,
    /// Whether a storage-summary refresh is currently in flight.
    pub loading: bool,
    /// Last load or action failure to display inline (never hidden as empty state).
    pub error: Option<String>,
    /// Whether **Cached datasets** is expanded to list individual URLs.
    pub cached_datasets_expanded: bool,
    /// Whether **Runtime artefacts** is expanded to list aggregate runtime stores.
    pub runtime_artefacts_expanded: bool,
    /// The pack whose inline `Inspect` detail block is currently expanded.
    pub inspected_pack: Option<String>,
    /// Detailed `arc assets inspect` report for [`Self::inspected_pack`], once loaded.
    pub inspect_report: Option<PackInspectReport>,
    /// Error from the last `arc assets inspect` call for [`Self::inspected_pack`].
    pub inspect_error: Option<String>,
    /// Pack id awaiting inline confirmation before removing multiple installed revisions.
    pub confirm_remove_pack: Option<String>,
    /// Description of an in-flight `remove` or `clear` action, if any.
    pub busy_action: Option<String>,
}

impl DownloadedAssetsSheet {
    /// Construct a sheet seeded with any previously cached `summary`, marked loading
    /// while a fresh `arc assets list --json` runs.
    #[must_use]
    pub fn opening(cached: Option<StorageSummary>) -> Self {
        Self {
            summary: cached,
            loading: true,
            ..Self::default()
        }
    }

    /// Request row-level Remove for `pack_id`: returns `Some(RemovePack)`
    /// immediately when one revision is installed, or arms inline confirmation
    /// (`confirm_remove_pack`) and returns `None` when multiple revisions are
    /// installed.
    pub fn request_remove_pack(&mut self, pack_id: &str) -> Option<DownloadedAssetsAction> {
        let rev_count = self
            .summary
            .as_ref()
            .and_then(|s| s.operator_packs.iter().find(|p| p.id == pack_id))
            .map_or(0, |p| p.installed_revisions.len());
        if rev_count > 1 {
            self.confirm_remove_pack = Some(pack_id.to_string());
            None
        } else if rev_count == 1 {
            self.confirm_remove_pack = None;
            Some(DownloadedAssetsAction::RemovePack(pack_id.to_string()))
        } else {
            None
        }
    }

    /// Toggle the inline Inspect detail block for `pack_id`. Returns `true`
    /// when `pack_id` became expanded (so the caller can start `arc assets inspect`).
    pub fn toggle_inspect(&mut self, pack_id: &str) -> bool {
        if self.inspected_pack.as_deref() == Some(pack_id) {
            self.inspected_pack = None;
            self.inspect_report = None;
            self.inspect_error = None;
            false
        } else {
            self.inspected_pack = Some(pack_id.to_string());
            self.inspect_report = None;
            self.inspect_error = None;
            true
        }
    }
}

/// Runtime artefact rows shown for `edition`: [`Edition::Managed`] omits
/// `uv_cache` and `duckdb_extensions`, which are not installed separately in
/// the managed edition.
#[must_use]
pub fn visible_runtime_items(
    summary: &StorageSummary,
    edition: Edition,
) -> Vec<&RuntimeArtefactItem> {
    summary
        .runtime_artefacts
        .items
        .iter()
        .filter(|item| match edition {
            Edition::Full => true,
            Edition::Managed => !matches!(item.id.as_str(), "uv_cache" | "duckdb_extensions"),
        })
        .collect()
}

/// Combined byte total of [`visible_runtime_items`].
#[must_use]
pub fn visible_runtime_bytes(summary: &StorageSummary, edition: Edition) -> u64 {
    visible_runtime_items(summary, edition)
        .into_iter()
        .map(|i| i.bytes)
        .fold(0u64, u64::saturating_add)
}

/// Combined byte total across Operator packs, Cached datasets, and visible
/// Runtime artefacts for `edition`.
#[must_use]
pub fn visible_total_bytes(summary: &StorageSummary, edition: Edition) -> u64 {
    let packs_bytes = summary
        .operator_packs
        .iter()
        .map(|p| p.total_installed_bytes)
        .fold(0u64, u64::saturating_add);
    packs_bytes
        .saturating_add(summary.cached_datasets.bytes)
        .saturating_add(visible_runtime_bytes(summary, edition))
}

/// One-line status summary for an operator pack row.
#[must_use]
pub fn pack_status_line(pack: &OperatorPackSummary) -> String {
    let multi = if pack.installed_revisions.len() > 1 {
        format!(" ({} revisions)", pack.installed_revisions.len())
    } else {
        String::new()
    };
    let rev = pack
        .active_rev
        .as_deref()
        .or_else(|| pack.installed_revisions.first().map(|r| r.rev.as_str()));
    match pack.status {
        OperatorPackStatus::NotDownloaded => "Not downloaded".to_string(),
        OperatorPackStatus::InstalledCurrent => match rev {
            Some(r) => format!("Installed \u{00b7} rev {r}{multi} \u{00b7} Current"),
            None => format!("Installed{multi} \u{00b7} Current"),
        },
        OperatorPackStatus::UpdateAvailable => match rev {
            Some(r) => format!("Installed \u{00b7} rev {r}{multi} \u{00b7} Update available"),
            None => format!("Installed{multi} \u{00b7} Update available"),
        },
        OperatorPackStatus::Corrupt => match rev {
            Some(r) => format!("Installed \u{00b7} rev {r}{multi} \u{00b7} Damaged"),
            None => "Damaged \u{00b7} re-download required".to_string(),
        },
    }
}

/// Summary headline for the Cached datasets row.
#[must_use]
pub fn cached_datasets_headline(file_count: usize, bytes: u64) -> String {
    let noun = if file_count == 1 { "file" } else { "files" };
    format!(
        "Cached datasets ({file_count} {noun}) \u{00b7} {}",
        human_bytes(bytes)
    )
}

/// Summary headline for the Runtime artefacts row.
#[must_use]
pub fn runtime_artefacts_headline(bytes: u64) -> String {
    format!("Runtime artefacts \u{00b7} {}", human_bytes(bytes))
}

/// Draw the Downloaded assets sheet body inside the window's modal layer.
#[must_use]
pub fn body(
    ui: &mut egui::Ui,
    sheet: &mut DownloadedAssetsSheet,
    edition: Edition,
    active_transfers: &[DownloadProgress],
    run_in_progress: bool,
) -> SheetFrameOutput {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let mut out = SheetFrameOutput::default();

    // Error banner (never silently collapsed into empty state).
    if let Some(err) = sheet.error.clone() {
        Callout::new(CalloutTone::Warning, "Could not update downloaded assets")
            .body(&err)
            .show(ui);
        ui.add_space(t.space[2]);
        if button(ui, Button::new("Retry")).clicked {
            out.action = Some(DownloadedAssetsAction::Refresh);
        }
        ui.add_space(t.section_gap);
    }

    let Some(summary) = sheet.summary.clone() else {
        if sheet.loading {
            let _ = meridian_egui::loading(
                ui,
                meridian_egui::Loading::new(READING_ASSETS)
                    .still(crate::appearance::reduce_motion()),
            );
        }
        return out;
    };

    // Header strip: combined disk size across all three categories, free space, and Refresh.
    let total = visible_total_bytes(&summary, edition);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "{} used \u{00b7} {} free on disk",
                human_bytes(total),
                human_bytes(summary.free_bytes)
            ))
            .color(secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut refresh = Button::new("Refresh").weight(Weight::Quiet).dense();
            if sheet.loading {
                refresh = refresh.unavailable("Refreshing downloaded assets");
            }
            if button(ui, refresh).clicked {
                out.action = Some(DownloadedAssetsAction::Refresh);
            }
            // What a busy action waits for is written under this strip, so the cue stands
            // alone beside Refresh; a refresh has no words there, so the cue carries its own.
            let still = crate::appearance::reduce_motion();
            if let Some(busy) = &sheet.busy_action {
                let _ = meridian_egui::loading(
                    ui,
                    meridian_egui::Loading::new(busy).mark_only().still(still),
                );
            } else if sheet.loading {
                let _ = meridian_egui::loading(
                    ui,
                    meridian_egui::Loading::new(READING_ASSETS).still(still),
                );
            }
        });
    });
    if let Some(busy) = &sheet.busy_action {
        ui.label(egui::RichText::new(busy).small().color(secondary));
    }

    ui.add_space(t.section_gap);

    // Bounded scroll region so long lists or expanded caches never overflow
    // narrow viewports or starve ModalLayer's footer.
    let viewport_h = ui.ctx().content_rect().height();
    let max_h = (viewport_h * 0.62).clamp(220.0, 520.0);
    egui::ScrollArea::vertical()
        .id_salt("downloaded-assets-body")
        .max_height(max_h)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            draw_operator_packs(
                ui,
                sheet,
                &summary,
                active_transfers,
                run_in_progress,
                &mut out,
            );
            ui.add_space(t.section_gap);
            ui.separator();
            ui.add_space(t.section_gap);
            draw_cached_datasets(ui, sheet, &summary, run_in_progress, &mut out);
            ui.add_space(t.section_gap);
            ui.separator();
            ui.add_space(t.section_gap);
            draw_runtime_artefacts(ui, sheet, &summary, edition, run_in_progress, &mut out);
        });

    out
}

fn draw_operator_packs(
    ui: &mut egui::Ui,
    sheet: &mut DownloadedAssetsSheet,
    summary: &StorageSummary,
    active_transfers: &[DownloadProgress],
    run_in_progress: bool,
    out: &mut SheetFrameOutput,
) {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let warn_ink = chrome::colour(meridian_design::viz::STATUS.warning);

    let packs_bytes: u64 = summary
        .operator_packs
        .iter()
        .map(|p| p.total_installed_bytes)
        .fold(0u64, u64::saturating_add);

    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Operator packs").strong());
        ui.label(egui::RichText::new(human_bytes(packs_bytes)).color(secondary));
    });
    ui.add_space(t.space[2]);

    if summary.operator_packs.is_empty() {
        ui.label(egui::RichText::new("No operator packs in this catalogue.").color(secondary));
        return;
    }

    let any_transfer = !active_transfers.is_empty();
    let busy = sheet.busy_action.is_some();

    for pack in &summary.operator_packs {
        let pack_transfer = active_transfers.iter().find(|tr| tr.pack_id == pack.id);
        let size_bytes = if pack.total_installed_bytes > 0 {
            pack.total_installed_bytes
        } else {
            pack.download_bytes
        };

        ui.push_id(&pack.id, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(&pack.name).strong());
                        ui.label(egui::RichText::new(human_bytes(size_bytes)).color(secondary));
                    });

                    if let Some(progress) = pack_transfer {
                        draw_inline_transfer_progress(ui, progress);
                    } else {
                        let status_text = pack_status_line(pack);
                        let ink = if pack.status == OperatorPackStatus::Corrupt {
                            warn_ink
                        } else {
                            secondary
                        };
                        ui.label(egui::RichText::new(status_text).small().color(ink));

                        if let Some(pin) = &pack.protocol_pin_status {
                            if let Some(note) = protocol_pin_note(pin) {
                                ui.label(egui::RichText::new(note).small().color(secondary));
                            }
                        }
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if pack_transfer.is_some() {
                        if button(ui, Button::new("Cancel").weight(Weight::Quiet).dense()).clicked {
                            out.action =
                                Some(DownloadedAssetsAction::CancelTransfer(pack.id.clone()));
                        }
                        return;
                    }

                    // Per-pack overflow `...` menu: Update, Inspect, Remove.
                    ui.menu_button("...", |ui| {
                        let can_update = pack.status == OperatorPackStatus::UpdateAvailable
                            && !any_transfer
                            && !busy;
                        if ui
                            .add_enabled(can_update, egui::Button::new("Update"))
                            .clicked()
                        {
                            out.action = Some(DownloadedAssetsAction::Update(pack.id.clone()));
                            ui.close();
                        }

                        let inspect_label = if sheet.inspected_pack.as_deref() == Some(&pack.id) {
                            "Hide details"
                        } else {
                            "Inspect"
                        };
                        if ui.button(inspect_label).clicked() {
                            if sheet.toggle_inspect(&pack.id) {
                                out.inspect_opened = Some(pack.id.clone());
                            }
                            ui.close();
                        }

                        let can_remove = !pack.installed_revisions.is_empty()
                            && !busy
                            && !any_transfer
                            && !run_in_progress;
                        if ui
                            .add_enabled(can_remove, egui::Button::new("Remove"))
                            .clicked()
                        {
                            if let Some(action) = sheet.request_remove_pack(&pack.id) {
                                out.action = Some(action);
                            }
                            ui.close();
                        }
                    });

                    // Primary row action: Download / Update / Re-download.
                    let primary = match pack.status {
                        OperatorPackStatus::NotDownloaded => Some((
                            "Download",
                            DownloadedAssetsAction::Download(pack.id.clone()),
                        )),
                        OperatorPackStatus::UpdateAvailable => {
                            Some(("Update", DownloadedAssetsAction::Update(pack.id.clone())))
                        }
                        OperatorPackStatus::Corrupt => Some((
                            "Re-download",
                            DownloadedAssetsAction::Download(pack.id.clone()),
                        )),
                        OperatorPackStatus::InstalledCurrent => None,
                    };
                    if let Some((label, action)) = primary {
                        let mut btn = Button::new(label).dense();
                        let unavailable_reason = if any_transfer {
                            Some("Wait for the current download to finish.")
                        } else if busy {
                            Some("Wait for the current download or update to finish.")
                        } else {
                            None
                        };
                        if let Some(reason) = unavailable_reason {
                            btn = btn.unavailable(reason);
                        }
                        let drawn = button(ui, btn);
                        if drawn.clicked {
                            out.action = Some(action);
                        }
                        if let (Some(anchor), Some(reason)) =
                            (drawn.pointed_unavailable, unavailable_reason)
                        {
                            let _ = Popover::show_reason(
                                ui.ctx(),
                                format!("pack-busy-reason-{}", pack.id),
                                anchor,
                                reason,
                                None,
                            );
                        }
                    }
                });
            });

            // Inline confirmation before removing multiple installed revisions at once.
            if sheet.confirm_remove_pack.as_deref() == Some(pack.id.as_str()) {
                ui.add_space(t.space[2]);
                ui.indent(("confirm-remove", &pack.id), |ui| {
                    ui.label(format!(
                        "Remove all {} installed revisions of {} ({})?",
                        pack.installed_revisions.len(),
                        pack.name,
                        human_bytes(pack.total_installed_bytes)
                    ));
                    ui.horizontal(|ui| {
                        let mut confirm_btn =
                            Button::new("Remove all").weight(Weight::Primary).dense();
                        let confirm_unavailable = if run_in_progress {
                            Some("Wait for the run to finish.")
                        } else if any_transfer {
                            Some("Wait for the current download to finish.")
                        } else if busy {
                            Some("Wait for the current action to finish.")
                        } else {
                            None
                        };
                        if let Some(reason) = confirm_unavailable {
                            confirm_btn = confirm_btn.unavailable(reason);
                        }
                        let drawn = button(ui, confirm_btn);
                        if drawn.clicked {
                            sheet.confirm_remove_pack = None;
                            out.action = Some(DownloadedAssetsAction::RemovePack(pack.id.clone()));
                        }
                        if let (Some(anchor), Some(reason)) =
                            (drawn.pointed_unavailable, confirm_unavailable)
                        {
                            let _ = Popover::show_reason(
                                ui.ctx(),
                                format!("confirm-remove-busy-{}", pack.id),
                                anchor,
                                reason,
                                None,
                            );
                        }
                        if button(ui, Button::new("Cancel").dense()).clicked {
                            sheet.confirm_remove_pack = None;
                        }
                    });
                });
            }

            // Inline Inspect detail block.
            if sheet.inspected_pack.as_deref() == Some(pack.id.as_str()) {
                ui.add_space(t.space[2]);
                draw_inspect_detail(
                    ui,
                    pack,
                    sheet,
                    pack_transfer.is_some(),
                    run_in_progress,
                    out,
                );
            }
        });

        ui.add_space(t.space[3]);
    }
}

fn draw_inline_transfer_progress(ui: &mut egui::Ui, progress: &DownloadProgress) {
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let status = match (progress.phase, progress.percent()) {
        (DownloadPhase::Downloading, Some(pct)) => format!(
            "Downloading \u{00b7} {pct}% ({} / {})",
            human_bytes(progress.downloaded),
            human_bytes(progress.total)
        ),
        (DownloadPhase::Downloading, None) => "Downloading\u{2026}".to_string(),
        (DownloadPhase::Verifying, _) => "Verifying SHA-256\u{2026}".to_string(),
        (DownloadPhase::Extracting, _) => "Unpacking\u{2026}".to_string(),
    };
    ui.label(egui::RichText::new(status).small().color(secondary));
    if let Some(pct) = progress.percent() {
        let fraction = (f32::from(pct) / 100.0).clamp(0.0, 1.0);
        ui.add(
            egui::ProgressBar::new(fraction)
                .desired_height(4.0)
                .desired_width(220.0),
        );
    }
}

fn protocol_pin_note(pin: &crate::assets::ProtocolPinStatus) -> Option<String> {
    if !pin.used {
        return None;
    }
    match pin.state {
        ProtocolPinState::Unused => None,
        ProtocolPinState::Floating => Some("Used by this Protocol (latest)".to_string()),
        ProtocolPinState::PinnedCurrent => pin
            .pinned_rev
            .as_deref()
            .map(|r| format!("Pinned to rev {r} in open Protocol")),
        ProtocolPinState::PinnedOlder => pin
            .pinned_rev
            .as_deref()
            .map(|r| format!("Open Protocol pins rev {r} (unchanged by updates here)")),
        ProtocolPinState::PinnedUnknown => pin
            .pinned_rev
            .as_deref()
            .map(|r| format!("Open Protocol pins rev {r} (not in this build's catalogue)")),
    }
}

fn draw_inspect_detail(
    ui: &mut egui::Ui,
    pack: &OperatorPackSummary,
    sheet: &DownloadedAssetsSheet,
    downloading_pack: bool,
    run_in_progress: bool,
    out: &mut SheetFrameOutput,
) {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let report = sheet.inspect_report.as_ref().filter(|r| r.id == pack.id);

    ui.indent(("inspect", &pack.id), |ui| {
        if !pack.description.is_empty() {
            ui.label(
                egui::RichText::new(&pack.description)
                    .small()
                    .color(secondary),
            );
        }
        if !pack.operators.is_empty() {
            ui.label(
                egui::RichText::new(format!("Operators: {}", pack.operators.join(", ")))
                    .small()
                    .color(secondary),
            );
        }
        let policy = match pack.policy {
            PackPolicy::Rolling => "Latest (uses the newest installed version)",
            PackPolicy::Pinned => "Pinned (set in the Protocol file)",
        };
        ui.label(
            egui::RichText::new(format!(
                "Licence: {} \u{00b7} Policy: {policy}",
                pack.licence
            ))
            .small()
            .color(secondary),
        );

        if let Some(err) = &sheet.inspect_error {
            ui.label(
                egui::RichText::new(format!("Could not load extra details: {err}"))
                    .small()
                    .color(chrome::colour(meridian_design::viz::STATUS.warning)),
            );
        }

        if pack.installed_revisions.is_empty() {
            ui.label(
                egui::RichText::new(format!(
                    "Download: {} \u{00b7} On disk: {}",
                    human_bytes(pack.download_bytes),
                    human_bytes(pack.unpacked_bytes)
                ))
                .small()
                .color(secondary),
            );
            if let Some(latest) = report.and_then(|r| r.available_revisions.first()) {
                ui.label(
                    egui::RichText::new(format!("SHA-256: {}", latest.pack_sha256))
                        .small()
                        .monospace()
                        .color(secondary),
                );
            }
            return;
        }

        ui.add_space(t.space[1]);
        let busy = sheet.busy_action.is_some();
        for rev in &pack.installed_revisions {
            let via = match rev.installed_via {
                InstalledVia::Rolling => "latest",
                InstalledVia::Pinned => "pinned",
            };
            let inspect_rev =
                report.and_then(|r| r.installed_revisions.iter().find(|ir| ir.rev == rev.rev));

            ui.horizontal(|ui| {
                let mut headline = format!(
                    "rev {} \u{00b7} {} \u{00b7} {via}",
                    rev.rev,
                    human_bytes(rev.installed_bytes)
                );
                if let Some(ir) = inspect_rev {
                    if !ir.healthy {
                        headline.push_str(" \u{00b7} damaged");
                    }
                }
                ui.label(egui::RichText::new(headline).small().strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut remove_btn = Button::new("Remove").weight(Weight::Quiet).dense();
                    let remove_unavailable = if downloading_pack {
                        Some("Wait for the current download to finish.")
                    } else if run_in_progress {
                        Some("Wait for the run to finish.")
                    } else if busy {
                        Some("Wait for the current action to finish.")
                    } else {
                        None
                    };
                    if let Some(reason) = remove_unavailable {
                        remove_btn = remove_btn.unavailable(reason);
                    }
                    let drawn = button(ui, remove_btn);
                    if drawn.clicked {
                        out.action = Some(DownloadedAssetsAction::RemoveRevision {
                            pack_id: pack.id.clone(),
                            rev: rev.rev.clone(),
                        });
                    }
                    if let (Some(anchor), Some(reason)) =
                        (drawn.pointed_unavailable, remove_unavailable)
                    {
                        let _ = Popover::show_reason(
                            ui.ctx(),
                            format!("rev-remove-busy-{}-{}", pack.id, rev.rev),
                            anchor,
                            reason,
                            None,
                        );
                    }
                    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
                    {
                        #[cfg(target_os = "macos")]
                        let reveal_label = "Reveal in Finder";
                        #[cfg(not(target_os = "macos"))]
                        let reveal_label = "Reveal folder";
                        if button(ui, Button::new(reveal_label).weight(Weight::Quiet).dense())
                            .clicked
                        {
                            out.action =
                                Some(DownloadedAssetsAction::RevealInFinder(rev.path.clone()));
                        }
                    }
                });
            });

            ui.label(
                egui::RichText::new(format!("SHA-256: {}", rev.pack_sha256))
                    .small()
                    .monospace()
                    .color(secondary),
            );
            let font = egui::TextStyle::Monospace.resolve(ui.style());
            let room = ui.available_width();
            ui.label(
                egui::RichText::new(crate::preferences::elide_path(ui, &rev.path, &font, room))
                    .small()
                    .monospace()
                    .color(secondary),
            )
            .on_hover_text(rev.path.display().to_string());
            ui.add_space(t.space[1]);
        }
    });
}

fn draw_cached_datasets(
    ui: &mut egui::Ui,
    sheet: &mut DownloadedAssetsSheet,
    summary: &StorageSummary,
    run_in_progress: bool,
    out: &mut SheetFrameOutput,
) {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let cached = &summary.cached_datasets;
    let busy = sheet.busy_action.is_some();

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(cached_datasets_headline(cached.file_count, cached.bytes)).strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut clear = Button::new("Clear").weight(Weight::Quiet).dense();
            let clear_unavailable = if cached.file_count == 0 && cached.bytes == 0 {
                Some("No cached datasets to clear.")
            } else if run_in_progress {
                Some("Wait for the run to finish.")
            } else if busy {
                Some("Wait for the current action to finish.")
            } else {
                None
            };
            if let Some(reason) = clear_unavailable {
                clear = clear.unavailable(reason);
            }
            let drawn = button(ui, clear);
            if drawn.clicked {
                out.action = Some(DownloadedAssetsAction::ClearCategory(
                    "cached-datasets".to_string(),
                ));
            }
            if let (Some(anchor), Some(reason)) = (drawn.pointed_unavailable, clear_unavailable) {
                let _ = Popover::show_reason(
                    ui.ctx(),
                    "clear-cached-datasets-reason",
                    anchor,
                    reason,
                    None,
                );
            }
            let toggle_label = if sheet.cached_datasets_expanded {
                "Collapse"
            } else {
                "Expand"
            };
            if button(ui, Button::new(toggle_label).weight(Weight::Quiet).dense()).clicked {
                sheet.cached_datasets_expanded = !sheet.cached_datasets_expanded;
            }
        });
    });

    if !sheet.cached_datasets_expanded {
        return;
    }

    ui.add_space(t.space[2]);
    ui.indent("cached-datasets-entries", |ui| {
        if cached.entries.is_empty() {
            ui.label(
                egui::RichText::new("No cached remote datasets.")
                    .small()
                    .color(secondary),
            );
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("cached-datasets-scroll")
            .max_height(160.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let font = egui::TextStyle::Small.resolve(ui.style());
                for entry in &cached.entries {
                    ui.horizontal(|ui| {
                        let size_text = human_bytes(entry.bytes);
                        let size_w = ui
                            .painter()
                            .layout_no_wrap(size_text.clone(), font.clone(), secondary)
                            .size()
                            .x;
                        let url_room = (ui.available_width() - size_w - t.control_gap).max(40.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(url_room, ui.spacing().interact_size.y * 0.8),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_max_width(url_room);
                                ui.add(
                                    egui::Label::new(egui::RichText::new(&entry.url).small())
                                        .truncate(),
                                )
                                .on_hover_text(&entry.url);
                            },
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(egui::RichText::new(size_text).small().color(secondary));
                        });
                    });
                }
            });
    });
}

fn draw_runtime_artefacts(
    ui: &mut egui::Ui,
    sheet: &mut DownloadedAssetsSheet,
    summary: &StorageSummary,
    edition: Edition,
    run_in_progress: bool,
    out: &mut SheetFrameOutput,
) {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let items = visible_runtime_items(summary, edition);
    let bytes = visible_runtime_bytes(summary, edition);
    let busy = sheet.busy_action.is_some();

    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(runtime_artefacts_headline(bytes)).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let toggle_label = if sheet.runtime_artefacts_expanded {
                "Collapse"
            } else {
                "Expand"
            };
            if button(ui, Button::new(toggle_label).weight(Weight::Quiet).dense()).clicked {
                sheet.runtime_artefacts_expanded = !sheet.runtime_artefacts_expanded;
            }
        });
    });

    if !sheet.runtime_artefacts_expanded {
        return;
    }

    ui.add_space(t.space[2]);
    ui.indent("runtime-artefacts-items", |ui| {
        if items.is_empty() {
            ui.label(
                egui::RichText::new("No runtime artefacts found.")
                    .small()
                    .color(secondary),
            );
            return;
        }
        for item in items {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(&item.name).small());
                        ui.label(
                            egui::RichText::new(human_bytes(item.bytes))
                                .small()
                                .color(secondary),
                        );
                    });
                    if let Some(note) = &item.note {
                        ui.label(egui::RichText::new(note).small().color(secondary));
                    }
                });
                if item.clearable {
                    if let Some(category) = &item.clear_category {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut clear = Button::new("Clear").weight(Weight::Quiet).dense();
                            let clear_unavailable = if item.bytes == 0 {
                                Some("Nothing to clear.")
                            } else if run_in_progress {
                                Some("Wait for the run to finish.")
                            } else if busy {
                                Some("Wait for the current action to finish.")
                            } else {
                                None
                            };
                            if let Some(reason) = clear_unavailable {
                                clear = clear.unavailable(reason);
                            }
                            let drawn = button(ui, clear);
                            if drawn.clicked {
                                out.action =
                                    Some(DownloadedAssetsAction::ClearCategory(category.clone()));
                            }
                            if let (Some(anchor), Some(reason)) =
                                (drawn.pointed_unavailable, clear_unavailable)
                            {
                                let _ = Popover::show_reason(
                                    ui.ctx(),
                                    format!("clear-runtime-{}-reason", item.id),
                                    anchor,
                                    reason,
                                    None,
                                );
                            }
                        });
                    }
                }
            });
            ui.add_space(t.space[1]);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{CachedDatasetsSummary, InstalledRevision, RuntimeArtefactsSummary};

    fn sample_summary() -> StorageSummary {
        StorageSummary {
            assets_root: PathBuf::from("/tmp/assets"),
            free_bytes: 50_000_000_000,
            total_bytes: 1_900_000_000,
            operator_packs: vec![OperatorPackSummary {
                id: "libpostal".into(),
                name: "International addresses".into(),
                description: "Address parsing data".into(),
                operators: vec!["shape.columns.standardise".into()],
                policy: PackPolicy::Rolling,
                status: OperatorPackStatus::UpdateAvailable,
                active_rev: Some("2026-01".into()),
                latest_rev: Some("2026-02".into()),
                installed_revisions: vec![InstalledRevision {
                    rev: "2026-01".into(),
                    pack_sha256: "a".repeat(64),
                    installed_bytes: 1_000,
                    installed_at: "2026-01-01T00:00:00Z".into(),
                    installed_via: InstalledVia::Rolling,
                    path: PathBuf::from("/tmp/assets/packs/libpostal/2026-01"),
                }],
                total_installed_bytes: 1_000,
                download_bytes: 500,
                unpacked_bytes: 1_000,
                licence: "MIT".into(),
                protocol_pin_status: None,
            }],
            cached_datasets: CachedDatasetsSummary {
                path: Some(PathBuf::from("/tmp/fetch-cache")),
                file_count: 14,
                bytes: 2_000,
                entries: Vec::new(),
            },
            runtime_artefacts: RuntimeArtefactsSummary {
                bytes: 10_000,
                items: vec![
                    RuntimeArtefactItem {
                        id: "finetype_weights".into(),
                        name: "FineType weights".into(),
                        bytes: 1_000,
                        path: None,
                        clearable: false,
                        clear_category: None,
                        note: None,
                    },
                    RuntimeArtefactItem {
                        id: "duckdb_extensions".into(),
                        name: "DuckDB extensions".into(),
                        bytes: 2_000,
                        path: None,
                        clearable: false,
                        clear_category: None,
                        note: None,
                    },
                    RuntimeArtefactItem {
                        id: "working_dbs".into(),
                        name: "Working databases".into(),
                        bytes: 3_000,
                        path: None,
                        clearable: true,
                        clear_category: Some("working-dbs".into()),
                        note: None,
                    },
                    RuntimeArtefactItem {
                        id: "uv_cache".into(),
                        name: "Python environments (uv)".into(),
                        bytes: 4_000,
                        path: None,
                        clearable: false,
                        clear_category: None,
                        note: None,
                    },
                ],
            },
        }
    }

    #[test]
    fn managed_edition_omits_uv_cache_and_duckdb_extensions_from_runtime_rows_and_totals() {
        let summary = sample_summary();
        let full_ids: Vec<&str> = visible_runtime_items(&summary, Edition::Full)
            .into_iter()
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(
            full_ids,
            [
                "finetype_weights",
                "duckdb_extensions",
                "working_dbs",
                "uv_cache"
            ]
        );
        assert_eq!(visible_runtime_bytes(&summary, Edition::Full), 10_000);
        assert_eq!(visible_total_bytes(&summary, Edition::Full), 13_000);

        let managed_ids: Vec<&str> = visible_runtime_items(&summary, Edition::Managed)
            .into_iter()
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(managed_ids, ["finetype_weights", "working_dbs"]);
        assert_eq!(visible_runtime_bytes(&summary, Edition::Managed), 4_000);
        assert_eq!(visible_total_bytes(&summary, Edition::Managed), 7_000);
    }

    #[test]
    fn pack_status_line_and_category_headlines_format_clearly() {
        let mut summary = sample_summary();
        assert_eq!(
            pack_status_line(&summary.operator_packs[0]),
            "Installed · rev 2026-01 · Update available"
        );
        summary.operator_packs[0].status = OperatorPackStatus::InstalledCurrent;
        assert_eq!(
            pack_status_line(&summary.operator_packs[0]),
            "Installed · rev 2026-01 · Current"
        );
        summary.operator_packs[0].status = OperatorPackStatus::NotDownloaded;
        assert_eq!(
            pack_status_line(&summary.operator_packs[0]),
            "Not downloaded"
        );
        assert_eq!(
            cached_datasets_headline(1, 1024),
            "Cached datasets (1 file) · 1.0 KB"
        );
        assert_eq!(
            cached_datasets_headline(14, 2048),
            "Cached datasets (14 files) · 2.0 KB"
        );
    }

    #[test]
    fn request_remove_pack_removes_immediately_for_one_revision_and_confirms_for_multiple() {
        let mut summary = sample_summary();
        let mut sheet = DownloadedAssetsSheet {
            summary: Some(summary.clone()),
            ..DownloadedAssetsSheet::default()
        };
        assert_eq!(
            sheet.request_remove_pack("libpostal"),
            Some(DownloadedAssetsAction::RemovePack("libpostal".into()))
        );
        assert_eq!(sheet.confirm_remove_pack, None);

        // Add a second installed revision.
        summary.operator_packs[0]
            .installed_revisions
            .push(InstalledRevision {
                rev: "2026-02".into(),
                pack_sha256: "b".repeat(64),
                installed_bytes: 1_200,
                installed_at: "2026-02-01T00:00:00Z".into(),
                installed_via: InstalledVia::Pinned,
                path: PathBuf::from("/tmp/assets/packs/libpostal/2026-02"),
            });
        sheet.summary = Some(summary);
        assert_eq!(sheet.request_remove_pack("libpostal"), None);
        assert_eq!(sheet.confirm_remove_pack.as_deref(), Some("libpostal"));
    }

    #[test]
    fn expanded_cached_datasets_bounds_long_urls_so_size_stays_inside_sheet() {
        let mut summary = sample_summary();
        let long_url = format!(
            "https://data.example.invalid/{}/very-long-dataset-name.parquet",
            "segment-".repeat(25)
        );
        assert!(long_url.len() > 150);
        summary.cached_datasets.file_count = 1;
        summary.cached_datasets.bytes = 4096;
        summary.cached_datasets.entries = vec![crate::assets::CachedFetchEntry {
            url: long_url,
            sha256: "c".repeat(64),
            bytes: 4096,
            fetched_at: None,
        }];
        let mut sheet = DownloadedAssetsSheet {
            summary: Some(summary),
            cached_datasets_expanded: true,
            ..DownloadedAssetsSheet::default()
        };

        let ctx = egui::Context::default();
        crate::design::apply(&ctx, crate::design::Mode::Light);
        let sheet_width = 500.0;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(sheet_width, 600.0),
            )),
            ..Default::default()
        };
        let out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.set_max_width(sheet_width - 24.0);
                let _ = body(ui, &mut sheet, Edition::Full, &[], false);
            });
        });

        let mut size_rect = None;
        fn find_text(shape: &egui::epaint::Shape, needle: &str, out: &mut Option<egui::Rect>) {
            match shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == needle => {
                    *out = Some(text.visual_bounding_rect());
                }
                egui::epaint::Shape::Vec(shapes) => {
                    for s in shapes {
                        find_text(s, needle, out);
                    }
                }
                _ => {}
            }
        }
        for clipped in &out.shapes {
            find_text(&clipped.shape, "4.0 KB", &mut size_rect);
        }
        let rect = size_rect.expect("expanded cached dataset row drew its size label");
        assert!(
            rect.right() <= sheet_width,
            "byte size label clipped past sheet width ({sheet_width}): {rect:?}"
        );
    }
}
