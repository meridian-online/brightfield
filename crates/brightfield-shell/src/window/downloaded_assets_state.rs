//! Window-side state and background jobs for the Downloaded assets
//! sheet ([`crate::downloaded_assets`]).
//!
//! Mutating operations (`Download`, `Update`, `RemovePack`, `RemoveRevision`,
//! `ClearCategory`) drive `arc assets` via [`crate::assets`] on background
//! workers and leave open `arcform.yaml` files untouched
//! (`downloaded_assets_never_edits_open_protocol_yaml`). `ClearCategory` for the
//! earlier versions of examples is the exception: [`crate::earlier_examples`]
//! removes them on a worker without arc. A transfer started from the
//! sheet lives on [`MeridianApp`] rather than inside [`Overlay::DownloadedAssets`]
//! so closing the sheet with Esc lets the download finish in the background with
//! title-band progress and Cancel.

use std::path::Path;
use std::time::Duration;

use meridian_egui::{ModalChrome, ModalLayer};

use crate::asset_confirm::DownloadProgress;
use crate::assets::{
    run_asset_action, AssetActionJob, AssetTransfer, AssetTransferUpdate, AssetsListJob,
    OperatorPackStatus, PackInspectReport, PreflightPack, StorageSummary,
};
use crate::downloaded_assets::{DownloadedAssetsAction, DownloadedAssetsSheet, SheetFrameOutput};

use super::asset_gate::DOWNLOAD_FAILED_BANNER;
use super::{MeridianApp, Notification, NotificationId, Overlay, Severity, Toast};

/// A pack download or update started from the Downloaded assets sheet.
pub(super) struct SheetTransfer {
    pub(super) pack_id: String,
    pub(super) transfer: AssetTransfer,
    pub(super) progress: DownloadProgress,
}

/// Heap-allocated Downloaded assets state held behind `Option<Box<...>>` on
/// [`MeridianApp`] so unused windows pay no stack or heap cost.
#[derive(Default)]
pub(super) struct AssetsManager {
    /// Latest three-category storage summary loaded from `arc assets list --json`.
    pub(super) summary: Option<StorageSummary>,
    /// In-flight `arc assets list --json` worker.
    pub(super) list_job: Option<AssetsListJob>,
    /// In-flight `arc assets inspect <pack_id> --json` worker.
    pub(super) inspect_job: Option<(String, AssetActionJob)>,
    /// In-flight single-shot `arc assets remove|clear --json` worker.
    pub(super) action_job: Option<(String, AssetActionJob)>,
    /// Active pack download or update initiated from the Downloaded assets sheet.
    pub(super) sheet_transfer: Option<SheetTransfer>,
}

/// Draw the Downloaded assets modal out-of-line so `MeridianApp::overlay_ui`'s
/// stack frame stays compact in debug builds.
#[inline(never)]
pub(super) fn draw_downloaded_assets_overlay(
    ctx: &egui::Context,
    sheet: &mut DownloadedAssetsSheet,
    active_transfers: &[DownloadProgress],
    run_in_progress: bool,
) -> (SheetFrameOutput, bool) {
    let chrome = ModalChrome::new()
        .title(crate::downloaded_assets::TITLE)
        .esc_hint("close");
    let shown = ModalLayer::show(ctx, "bf-overlay-downloaded-assets", &chrome, |ui| {
        crate::downloaded_assets::body(
            ui,
            sheet,
            crate::edition::current(),
            active_transfers,
            run_in_progress,
        )
    });
    (shown.inner, shown.dismissed)
}

impl MeridianApp {
    fn assets_manager_mut(&mut self) -> &mut AssetsManager {
        self.assets_manager
            .get_or_insert_with(|| Box::new(AssetsManager::default()))
    }

    pub(super) fn assets_summary_total_bytes(&self) -> Option<u64> {
        self.assets_manager
            .as_deref()
            .and_then(|m| m.summary.as_ref())
            .map(|s| crate::downloaded_assets::visible_total_bytes(s, crate::edition::current()))
    }

    pub(super) fn sheet_transfer_progress(&self) -> Option<&DownloadProgress> {
        self.assets_manager
            .as_deref()
            .and_then(|m| m.sheet_transfer.as_ref())
            .map(|t| &t.progress)
    }

    /// The pack id of the active Downloaded assets sheet transfer, if any.
    pub(super) fn sheet_transfer_pack_id(&self) -> Option<&str> {
        self.assets_manager
            .as_deref()
            .and_then(|m| m.sheet_transfer.as_ref())
            .map(|t| t.pack_id.as_str())
    }

    pub(super) fn cancel_sheet_transfer(&mut self) -> bool {
        if let Some(active) = self
            .assets_manager
            .as_deref_mut()
            .and_then(|m| m.sheet_transfer.as_mut())
        {
            active.transfer.cancel();
            true
        } else {
            false
        }
    }

    /// Open the Downloaded assets sheet and refresh its three-category
    /// storage summary on a background worker.
    pub fn open_downloaded_assets(&mut self, ctx: &egui::Context) {
        if !matches!(self.overlay, Some(Overlay::DownloadedAssets(_))) {
            let cached = self
                .assets_manager
                .as_deref()
                .and_then(|m| m.summary.clone());
            let mut sheet = DownloadedAssetsSheet::opening(cached);
            sheet.busy_action = self
                .assets_manager
                .as_deref()
                .and_then(|m| m.action_job.as_ref())
                .map(|(label, _)| label.clone());
            self.overlay = Some(Overlay::DownloadedAssets(Box::new(sheet)));
        }
        self.refresh_downloaded_assets(ctx);
        ctx.request_repaint();
    }

    /// Start a background `arc assets list [--protocol <dir>] --json` refresh.
    pub(super) fn refresh_downloaded_assets(&mut self, ctx: &egui::Context) {
        let Some(runner) = self.runner.clone() else {
            if let Some(Overlay::DownloadedAssets(sheet)) = self.overlay.as_mut() {
                sheet.loading = false;
                if sheet.summary.is_none() {
                    sheet.error =
                        Some("Brightfield's engine is not available in this window.".to_string());
                }
            }
            return;
        };
        if let Some(Overlay::DownloadedAssets(sheet)) = self.overlay.as_mut() {
            sheet.loading = true;
            sheet.error = None;
        }
        let protocol_dir = self.step_values_dir();
        let wake = ctx.clone();
        self.assets_manager_mut().list_job = Some(AssetsListJob::begin(
            &runner,
            protocol_dir.as_deref(),
            move || wake.request_repaint(),
        ));
        ctx.request_repaint();
    }

    /// Kick off one background `arc assets list` read while Preferences is open
    /// so its Downloaded assets section shows combined disk usage.
    pub(super) fn maybe_refresh_assets_for_preferences(&mut self, ctx: &egui::Context) {
        if self
            .assets_manager
            .as_deref()
            .is_some_and(|m| m.list_job.is_some())
        {
            return;
        }
        let Some(runner) = self.runner.clone() else {
            return;
        };
        let protocol_dir = self.step_values_dir();
        let wake = ctx.clone();
        self.assets_manager_mut().list_job = Some(AssetsListJob::begin(
            &runner,
            protocol_dir.as_deref(),
            move || wake.request_repaint(),
        ));
    }

    /// Start a background `arc assets inspect <pack_id> --json` fetch for the
    /// currently inspected pack row.
    pub(super) fn start_inspect_pack(&mut self, ctx: &egui::Context, pack_id: &str) {
        let Some(runner) = self.runner.clone() else {
            return;
        };
        let wake = ctx.clone();
        let job = run_asset_action(&runner, &["inspect", pack_id, "--json"], move || {
            wake.request_repaint();
        });
        self.assets_manager_mut().inspect_job = Some((pack_id.to_string(), job));
        ctx.request_repaint();
    }

    /// Toggle the inline Inspect detail block for `pack_id` while the Downloaded
    /// assets sheet is open, kicking off `arc assets inspect` when expanded.
    pub fn toggle_inspect_pack(&mut self, ctx: &egui::Context, pack_id: &str) {
        let expanded = match self.overlay.as_mut() {
            Some(Overlay::DownloadedAssets(sheet)) => sheet.toggle_inspect(pack_id),
            _ => false,
        };
        if expanded {
            self.start_inspect_pack(ctx, pack_id);
        } else if let Some(mgr) = self.assets_manager.as_deref_mut() {
            mgr.inspect_job = None;
        }
        ctx.request_repaint();
    }

    /// Request row-level Remove for `pack_id` on the open Downloaded assets
    /// sheet: removes immediately if one revision is installed, or arms inline
    /// confirmation when multiple revisions are installed.
    pub fn request_remove_pack(&mut self, ctx: &egui::Context, pack_id: &str) {
        let immediate = match self.overlay.as_mut() {
            Some(Overlay::DownloadedAssets(sheet)) => sheet.request_remove_pack(pack_id),
            _ => None,
        };
        if let Some(action) = immediate {
            self.perform_downloaded_assets_action(ctx, action);
        }
        ctx.request_repaint();
    }

    /// Execute one [`DownloadedAssetsAction`] on a background worker, leaving
    /// open `arcform.yaml` files untouched
    /// (`downloaded_assets_never_edits_open_protocol_yaml`).
    pub fn perform_downloaded_assets_action(
        &mut self,
        ctx: &egui::Context,
        action: DownloadedAssetsAction,
    ) {
        match action {
            DownloadedAssetsAction::Refresh => {
                self.refresh_downloaded_assets(ctx);
            }
            DownloadedAssetsAction::RevealInFinder(path) => {
                self.reveal_asset_path(&path);
            }
            DownloadedAssetsAction::CancelTransfer(pack_id) => {
                if let Some(tr) = self
                    .assets_manager
                    .as_deref_mut()
                    .and_then(|m| m.sheet_transfer.as_mut())
                {
                    if tr.pack_id == pack_id {
                        tr.transfer.cancel();
                    }
                }
                for gated in &mut self.asset_runs {
                    if let super::asset_gate::Stage::Downloading {
                        transfer, progress, ..
                    } = &mut gated.stage
                    {
                        if progress.pack_id == pack_id
                            || progress.packs.iter().any(|(id, _)| id == &pack_id)
                        {
                            transfer.cancel();
                        }
                    }
                }
                ctx.request_repaint();
            }
            DownloadedAssetsAction::Download(pack_id) => {
                self.start_sheet_transfer(ctx, &pack_id, false);
            }
            DownloadedAssetsAction::Update(pack_id) => {
                self.start_sheet_transfer(ctx, &pack_id, true);
            }
            DownloadedAssetsAction::RemovePack(pack_id) => {
                if self.is_pack_downloading(&pack_id)
                    || self.run_outstanding()
                    || self.asset_run_outstanding()
                {
                    return;
                }
                self.start_asset_action_job(
                    ctx,
                    format!("Removing {pack_id}\u{2026}"),
                    &["remove", &pack_id, "--json"],
                );
            }
            DownloadedAssetsAction::RemoveRevision { pack_id, rev } => {
                if self.is_pack_downloading(&pack_id)
                    || self.run_outstanding()
                    || self.asset_run_outstanding()
                {
                    return;
                }
                let target = format!("{pack_id}@{rev}");
                self.start_asset_action_job(
                    ctx,
                    format!("Removing {target}\u{2026}"),
                    &["remove", &target, "--json"],
                );
            }
            DownloadedAssetsAction::ClearCategory(category) => {
                if self.run_outstanding() || self.asset_run_outstanding() {
                    return;
                }
                if category == crate::earlier_examples::CLEAR_CATEGORY {
                    let open = self.step_values_dir();
                    let wake = ctx.clone();
                    self.hold_asset_action_job(
                        ctx,
                        "Clearing earlier versions of examples\u{2026}".to_string(),
                        move |_| {
                            crate::assets::clear_earlier_examples(open, move || {
                                wake.request_repaint();
                            })
                        },
                    );
                    return;
                }
                self.start_asset_action_job(
                    ctx,
                    format!("Clearing {category}\u{2026}"),
                    &["clear", "--category", &category, "--json"],
                );
            }
        }
    }

    fn is_pack_downloading(&self, pack_id: &str) -> bool {
        self.all_active_asset_downloads()
            .iter()
            .any(|p| p.pack_id == pack_id || p.packs.iter().any(|(id, _)| id == pack_id))
    }

    fn start_sheet_transfer(&mut self, ctx: &egui::Context, pack_id: &str, update: bool) {
        if !self.all_active_asset_downloads().is_empty() {
            return;
        }
        let Some(runner) = self.runner.clone() else {
            return;
        };
        let pack_meta = self.pack_summary(pack_id).cloned();
        let name = pack_meta
            .as_ref()
            .map_or_else(|| pack_id.to_string(), |p| p.name.clone());
        let download_bytes = pack_meta.as_ref().map_or(0, |p| p.download_bytes);
        let force = pack_meta
            .as_ref()
            .is_some_and(|p| p.status == OperatorPackStatus::Corrupt);

        if let Some(Overlay::DownloadedAssets(sheet)) = self.overlay.as_mut() {
            sheet.error = None;
        }
        self.notifications
            .dismiss(NotificationId::new(DOWNLOAD_FAILED_BANNER));

        let wake = ctx.clone();
        let transfer = if update {
            AssetTransfer::update(&runner, Some(pack_id), move || wake.request_repaint())
        } else {
            AssetTransfer::pull(&runner, pack_id, force, move || wake.request_repaint())
        };
        let placeholder = PreflightPack {
            pack_id: pack_id.to_string(),
            name,
            policy: String::new(),
            rev: String::new(),
            pack_sha256: String::new(),
            download_bytes,
            unpacked_bytes: download_bytes,
            steps: Vec::new(),
            reasons: Vec::new(),
            pull: pack_id.to_string(),
        };
        self.assets_manager_mut().sheet_transfer = Some(SheetTransfer {
            pack_id: pack_id.to_string(),
            transfer,
            progress: DownloadProgress::starting(&[placeholder]),
        });
        ctx.request_repaint();
    }

    fn start_asset_action_job(&mut self, ctx: &egui::Context, label: String, args: &[&str]) {
        let wake = ctx.clone();
        self.hold_asset_action_job(ctx, label, move |runner| {
            run_asset_action(runner, args, move || wake.request_repaint())
        });
    }

    /// Start a job that changes what is on disk and show `label` while it
    /// runs, unless one is already under way.
    fn hold_asset_action_job(
        &mut self,
        ctx: &egui::Context,
        label: String,
        begin: impl FnOnce(&crate::run::Runner) -> AssetActionJob,
    ) {
        if self
            .assets_manager
            .as_deref()
            .is_some_and(|m| m.action_job.is_some())
        {
            return;
        }
        let Some(runner) = self.runner.clone() else {
            return;
        };
        if let Some(Overlay::DownloadedAssets(sheet)) = self.overlay.as_mut() {
            sheet.busy_action = Some(label.clone());
            sheet.error = None;
            sheet.confirm_remove_pack = None;
        }
        let job = begin(&runner);
        self.assets_manager_mut().action_job = Some((label, job));
        ctx.request_repaint();
    }

    fn pack_summary(&self, pack_id: &str) -> Option<&crate::assets::OperatorPackSummary> {
        let from_sheet = match &self.overlay {
            Some(Overlay::DownloadedAssets(sheet)) => sheet.summary.as_ref(),
            _ => None,
        };
        from_sheet
            .or_else(|| {
                self.assets_manager
                    .as_deref()
                    .and_then(|m| m.summary.as_ref())
            })
            .and_then(|s| s.operator_packs.iter().find(|p| p.id == pack_id))
    }

    /// Poll every background Downloaded assets worker (list, inspect, remove/clear,
    /// and sheet-initiated transfers) once per frame.
    #[inline(never)]
    pub(super) fn poll_downloaded_assets(&mut self, ctx: &egui::Context) {
        if self.assets_manager.is_none() {
            return;
        }

        let list_done = self
            .assets_manager
            .as_deref_mut()
            .and_then(|m| m.list_job.as_mut())
            .and_then(AssetsListJob::take);
        if let Some(answer) = list_done {
            if let Some(mgr) = self.assets_manager.as_deref_mut() {
                mgr.list_job = None;
            }
            match answer {
                Ok(summary) => {
                    self.assets_manager_mut().summary = Some(summary.clone());
                    if let Some(Overlay::DownloadedAssets(sheet)) = self.overlay.as_mut() {
                        if let Some(confirm_id) = sheet.confirm_remove_pack.clone() {
                            let still_multi = summary
                                .operator_packs
                                .iter()
                                .find(|p| p.id == confirm_id)
                                .is_some_and(|p| p.installed_revisions.len() > 1);
                            if !still_multi {
                                sheet.confirm_remove_pack = None;
                            }
                        }
                        sheet.summary = Some(summary);
                        sheet.loading = false;
                        sheet.error = None;
                    }
                }
                Err(err) => {
                    if let Some(Overlay::DownloadedAssets(sheet)) = self.overlay.as_mut() {
                        sheet.loading = false;
                        sheet.error = Some(err);
                    }
                }
            }
            ctx.request_repaint();
        }

        let inspect_done = self
            .assets_manager
            .as_deref_mut()
            .and_then(|m| m.inspect_job.as_mut())
            .and_then(|(pack_id, job)| job.take().map(|res| (pack_id.clone(), res)));
        if let Some((pack_id, answer)) = inspect_done {
            if let Some(mgr) = self.assets_manager.as_deref_mut() {
                mgr.inspect_job = None;
            }
            if let Some(Overlay::DownloadedAssets(sheet)) = self.overlay.as_mut() {
                if sheet.inspected_pack.as_deref() == Some(pack_id.as_str()) {
                    match answer {
                        Ok(stdout) => match serde_json::from_str::<PackInspectReport>(&stdout) {
                            Ok(report) => {
                                sheet.inspect_report = Some(report);
                                sheet.inspect_error = None;
                            }
                            Err(e) => {
                                sheet.inspect_error =
                                    Some(format!("inspect output did not read as JSON: {e}"));
                            }
                        },
                        Err(err) => {
                            sheet.inspect_error = Some(err);
                        }
                    }
                }
            }
            ctx.request_repaint();
        }

        let action_done = self
            .assets_manager
            .as_deref_mut()
            .and_then(|m| m.action_job.as_mut())
            .and_then(|(_label, job)| job.take());
        if let Some(answer) = action_done {
            if let Some(mgr) = self.assets_manager.as_deref_mut() {
                mgr.action_job = None;
            }
            if let Some(Overlay::DownloadedAssets(sheet)) = self.overlay.as_mut() {
                sheet.busy_action = None;
            }
            match answer {
                Ok(_stdout) => {
                    self.invalidate_open_asset_check();
                    self.bump_reference_cache_generation();
                    let inspected = match &self.overlay {
                        Some(Overlay::DownloadedAssets(sheet)) => sheet.inspected_pack.clone(),
                        _ => None,
                    };
                    self.refresh_downloaded_assets(ctx);
                    if let Some(pack_id) = inspected {
                        self.start_inspect_pack(ctx, &pack_id);
                    }
                }
                Err(err) => {
                    if let Some(Overlay::DownloadedAssets(sheet)) = self.overlay.as_mut() {
                        sheet.error = Some(err);
                    } else {
                        self.toasts.push(Toast::new(
                            Severity::Warning,
                            format!("Could not update downloaded assets: {err}"),
                        ));
                    }
                }
            }
            ctx.request_repaint();
        }

        let mut transfer_ended = None;
        if let Some(active) = self
            .assets_manager
            .as_deref_mut()
            .and_then(|m| m.sheet_transfer.as_mut())
        {
            for update in active.transfer.poll() {
                match update {
                    AssetTransferUpdate::Event(event) => active.progress.apply(&event),
                    other => transfer_ended = Some(other),
                }
            }
        }
        if let Some(ended) = transfer_ended {
            let finished = self
                .assets_manager
                .as_deref_mut()
                .and_then(|m| m.sheet_transfer.take());
            let name = finished
                .as_ref()
                .map_or_else(|| "pack".to_string(), |t| t.progress.name.clone());
            match ended {
                AssetTransferUpdate::Finished => {
                    self.invalidate_open_asset_check();
                    let inspected = match &self.overlay {
                        Some(Overlay::DownloadedAssets(sheet)) => sheet.inspected_pack.clone(),
                        _ => None,
                    };
                    self.refresh_downloaded_assets(ctx);
                    if let Some(pack_id) = inspected {
                        self.start_inspect_pack(ctx, &pack_id);
                    }
                }
                AssetTransferUpdate::Cancelled => {
                    if let Some(cancelled_pack) = finished.as_ref().map(|t| t.pack_id.as_str()) {
                        self.drop_runs_waiting_for_sheet_transfer(cancelled_pack);
                    }
                    self.refresh_downloaded_assets(ctx);
                }
                AssetTransferUpdate::Failed(why) => {
                    if let Some(failed_pack) = finished.as_ref().map(|t| t.pack_id.as_str()) {
                        self.drop_runs_waiting_for_sheet_transfer(failed_pack);
                    }
                    if let Some(Overlay::DownloadedAssets(sheet)) = self.overlay.as_mut() {
                        sheet.error = Some(format!("Could not download {name}: {why}"));
                    } else {
                        self.notifications.raise(
                            Notification::new(
                                NotificationId::new(DOWNLOAD_FAILED_BANNER),
                                Severity::Error,
                                format!("Could not download {name}"),
                            )
                            .body(why),
                        );
                    }
                    self.refresh_downloaded_assets(ctx);
                }
                AssetTransferUpdate::Event(_) => {}
            }
            ctx.request_repaint();
        }

        if self.downloaded_assets_work_pending() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// The Downloaded assets sheet while it is open — a test hook, like
    /// [`Self::asset_confirm_sheet`].
    #[must_use]
    pub fn downloaded_assets_sheet(&self) -> Option<&DownloadedAssetsSheet> {
        match self.overlay.as_ref() {
            Some(Overlay::DownloadedAssets(sheet)) => Some(sheet),
            _ => None,
        }
    }

    /// Whether any Downloaded assets background job (list, inspect, remove/clear,
    /// or sheet-initiated transfer) is currently in flight.
    #[must_use]
    pub fn downloaded_assets_work_pending(&self) -> bool {
        self.assets_manager.as_deref().is_some_and(|m| {
            m.list_job.is_some()
                || m.inspect_job.is_some()
                || m.action_job.is_some()
                || m.sheet_transfer.is_some()
        })
    }

    pub(super) fn reveal_asset_path(&self, path: &Path) {
        if !self.dialogs_allowed || !path.exists() {
            return;
        }
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn();
        #[cfg(target_os = "linux")]
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
        #[cfg(target_os = "windows")]
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }
}
