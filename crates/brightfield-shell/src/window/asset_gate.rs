//! **A run waits for the downloaded packs its steps read.** Brightfield hands a run to `arc` with
//! `--no-download-assets` ([`crate::run::Run::begin`],
//! `run_begin_always_passes_no_download_assets_and_never_downloads_silently`), so a pack the machine lacks is
//! downloaded here, ahead of the run, where the window can show it and ask about it:
//!
//! 1. A Run of a Protocol with an operator step first asks `arc run --preflight-assets`
//!    ([`crate::assets::PreflightJob`]) which packs it needs. Only an operator step can need one,
//!    so a Protocol of SQL, command and check steps goes straight to its run.
//! 2. Every pack installed: the run starts. Only packs under the auto-download threshold missing:
//!    they download at once, the title band saying so with a Cancel, and the run starts when they
//!    are in. Any pack at or over it: the Download confirmation sheet lists every pack the run
//!    would download, once, and Download & run downloads them and runs.
//! 3. A Cancel, on the sheet or in the title band, leaves the Protocol unrun and downloads
//!    nothing more; a pack half downloaded is left to `arc`'s staging clean-up.
//!
//! **Opening never downloads.** Opening a Protocol with an operator step checks its packs the
//! same way, on a worker, and draws nothing unless a large pack is missing: then a calm band over
//! the canvas names it and offers Download & run, which asks with the sheet. The check is made
//! again whenever the window holds another folder or the manifest changes on disk.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::asset_confirm::{
    needed, AssetConfirmAction, AssetConfirmSheet, DownloadProgress, Needed,
};
use crate::assets::{
    AssetTransfer, AssetTransferUpdate, PreflightJob, PreflightPack, PreflightReport,
};

use super::{MeridianApp, Notification, NotificationId, Overlay, Severity};

/// The banner a download that failed raises.
pub(super) const DOWNLOAD_FAILED_BANNER: &str = "asset-download";

/// Which of the window's run paths a held run goes on to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunKind {
    /// A Protocol the window holds as its document ([`MeridianApp::run_protocol`]).
    Document,
    /// A Protocol the window holds as panel tiles.
    Panel,
    /// A shipped start's Protocol, held as panel tiles and not run yet
    /// ([`crate::run::Run::begin_first`]).
    FirstPanel,
}

/// A run held back for its packs.
pub(super) struct GatedRun {
    /// The Protocol's folder.
    pub(super) dir: PathBuf,
    /// The Protocol's name, which [`super::PendingRun`] is found by.
    pub(super) protocol: String,
    pub(super) kind: RunKind,
    pub(super) stage: Stage,
    /// The URLs its `http_fetch` steps fetch, read when it was asked for: what the panel tiles
    /// name while it is held, as they do for a run under way.
    pub(super) fetching: Vec<String>,
    /// Pack ids whose sheet-initiated downloads were cancelled while this run's
    /// preflight was in flight: if the preflight turns out to need one of them,
    /// the run is dropped unrun rather than restarting the cancelled download
    /// (`cancelling_sheet_download_drops_waiting_run_without_restarting_pull`).
    pub(super) cancelled_sheet_packs: Vec<String>,
    /// Values the Secrets for this run sheet was given for this run only, handed to the run
    /// when it starts and wiped when it is let go.
    pub(super) once: super::secret_gate::OnceSecrets,
}

/// Where a held run stands.
pub(super) enum Stage {
    /// Waiting for an active Downloaded assets sheet transfer of `pack_id` to
    /// settle before preflighting again, so a Run never spawns a concurrent
    /// `arc assets pull` for the same pack while unrelated runs go straight
    /// ahead (`run_waits_for_active_sheet_download_without_duplicating_pull`,
    /// `unrelated_protocol_runs_immediately_during_sheet_download_and_survives_cancel`).
    WaitingForSheetTransfer { pack_id: String },
    /// `arc run --preflight-assets` is answering which packs it needs.
    Preflight(PreflightJob),
    /// The Download confirmation sheet asks, or will once the modal slot is free.
    Asking {
        report: PreflightReport,
        shown: bool,
    },
    /// Its packs are downloading.
    Downloading {
        transfer: AssetTransfer,
        progress: DownloadProgress,
        /// The large packs among them, which the canvas banner names again if the download
        /// stops before they are in.
        large: Vec<PreflightPack>,
    },
}

/// What identifies one check of a Protocol's packs: its folder and its manifest's modification
/// time and length, so an edit on disk asks again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CheckKey {
    dir: PathBuf,
    manifest: Option<(SystemTime, u64)>,
}

impl CheckKey {
    fn of(dir: &Path) -> Self {
        let manifest = std::fs::metadata(dir.join(arc::spec::MANIFEST_FILENAME))
            .ok()
            .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
        Self {
            dir: dir.to_path_buf(),
            manifest,
        }
    }
}

/// The open's check of the packs the Protocol the window holds needs.
#[derive(Default)]
pub(super) struct OpenCheck {
    /// The check under way, with what it checks.
    job: Option<(CheckKey, PreflightJob)>,
    /// What the last check that landed checked.
    done: Option<CheckKey>,
}

/// Whether a run of the Protocol in `dir` could need a downloaded pack: whether its manifest
/// has an operator step, the only kind that declares one. A manifest that does not load is left
/// to `arc`, which says what is wrong with it.
fn may_need_packs(dir: &Path) -> bool {
    crate::unknown_operator::load_manifest(dir).is_ok_and(|manifest| {
        manifest
            .top_level_steps()
            .iter()
            .any(|step| step.op.is_some())
    })
}

impl MeridianApp {
    /// Hold the run of the Protocol `protocol` in `dir` for its packs, or start it now when it
    /// can need none, carrying `once`, the values given for this run only. Answers `true`: a run
    /// is under way or held, as a second press finds it. [`Self::gate_run`] comes here once the
    /// run's secrets are supplied.
    pub(super) fn gate_run_for_packs(
        &mut self,
        ctx: &egui::Context,
        dir: PathBuf,
        protocol: String,
        kind: RunKind,
        once: super::secret_gate::OnceSecrets,
    ) -> bool {
        if self.asset_runs.iter().any(|gated| gated.dir == dir) {
            return true;
        }
        let Some(runner) = self.runner.clone() else {
            return false;
        };
        if !may_need_packs(&dir) {
            self.launch_run(ctx, dir, protocol, kind, once);
            return true;
        }
        let fetching = super::fetch_urls_in(&dir);
        let wake = ctx.clone();
        let job = PreflightJob::begin(&runner, &dir, move || wake.request_repaint());
        self.asset_runs.push(GatedRun {
            dir,
            protocol,
            kind,
            stage: Stage::Preflight(job),
            fetching,
            cancelled_sheet_packs: Vec::new(),
            once,
        });
        ctx.request_repaint();
        true
    }

    /// Move each held run on: start it once its preflight finds nothing to download, start its
    /// download or ask, follow its download, and start it when the download lands.
    pub(super) fn poll_asset_runs(&mut self, ctx: &egui::Context) {
        let mut at = 0;
        while at < self.asset_runs.len() {
            if self.step_asset_run(ctx, at) {
                at += 1;
            }
        }
        // A held run waiting on the sheet's answer waits on the analyst, not a worker.
        if self.asset_run_outstanding() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Move the held run at `at` on. Answers whether it is still held at `at`.
    fn step_asset_run(&mut self, ctx: &egui::Context, at: usize) -> bool {
        let held = self.step_values_dir();
        let sheet_pack_id = self.sheet_transfer_pack_id().map(str::to_string);
        let runner = self.runner.clone();
        let gated = &mut self.asset_runs[at];
        match &mut gated.stage {
            Stage::WaitingForSheetTransfer { pack_id } => {
                if sheet_pack_id.as_deref() == Some(pack_id.as_str()) {
                    return true;
                }
                let Some(runner) = runner else {
                    self.asset_runs.remove(at);
                    return false;
                };
                let wake = ctx.clone();
                let job = PreflightJob::begin(&runner, &gated.dir, move || wake.request_repaint());
                gated.stage = Stage::Preflight(job);
                ctx.request_repaint();
                true
            }
            Stage::Preflight(job) => {
                let Some(answer) = job.take() else {
                    return true;
                };
                let report = match answer {
                    Ok(report) => report,
                    // `arc` says what stopped the preflight, in its own words, when it runs.
                    Err(why) => {
                        eprintln!("the pack check of {} failed: {why}", gated.dir.display());
                        let gated = self.asset_runs.remove(at);
                        self.launch_run(ctx, gated.dir, gated.protocol, gated.kind, gated.once);
                        return false;
                    }
                };
                // If a sheet download of a pack this run needs was cancelled
                // while preflight was in flight, honour Cancel and leave the
                // Protocol unrun rather than immediately pulling it again.
                if !gated.cancelled_sheet_packs.is_empty() {
                    let needed_cancelled = report
                        .confirm_required
                        .iter()
                        .chain(&report.auto_download)
                        .chain(&report.corrupt)
                        .any(|p| gated.cancelled_sheet_packs.contains(&p.pack_id));
                    if needed_cancelled {
                        let gated = self.asset_runs.remove(at);
                        self.release_waiting_preview();
                        self.restore_missing_packs(gated.dir, report.confirm_required);
                        ctx.request_repaint();
                        return false;
                    }
                }
                // If the Downloaded assets sheet is already downloading one of
                // the missing packs this run needs, wait for that transfer
                // rather than prompting or pulling the same pack concurrently.
                if let Some(active_pack) = sheet_pack_id.as_deref() {
                    let needs_active = report
                        .confirm_required
                        .iter()
                        .chain(&report.auto_download)
                        .chain(&report.corrupt)
                        .any(|p| p.pack_id == active_pack);
                    if needs_active {
                        gated.stage = Stage::WaitingForSheetTransfer {
                            pack_id: active_pack.to_string(),
                        };
                        ctx.request_repaint();
                        return true;
                    }
                }
                match needed(&report) {
                    Needed::Nothing => {
                        let gated = self.asset_runs.remove(at);
                        self.forget_missing_packs(&gated.dir);
                        self.launch_run(ctx, gated.dir, gated.protocol, gated.kind, gated.once);
                        return false;
                    }
                    Needed::Download { packs, force } => {
                        let large = report.confirm_required.clone();
                        self.start_download(ctx, at, &packs, force, large);
                    }
                    Needed::Confirm => {
                        // The large packs are what the banner names, should the analyst cancel.
                        let named = (gated.dir.clone(), report.confirm_required.clone());
                        gated.stage = Stage::Asking {
                            report,
                            shown: false,
                        };
                        self.name_missing_packs(named.0, named.1);
                        self.release_waiting_preview();
                    }
                }
                ctx.request_repaint();
                true
            }
            Stage::Asking { report, shown } => {
                // Asked over the Protocol it is of; a held run of a Protocol the window no
                // longer holds is let go unrun.
                if held.as_deref() != Some(gated.dir.as_path()) {
                    let gated = self.asset_runs.remove(at);
                    self.close_sheet_of(&gated.dir);
                    return false;
                }
                if *shown {
                    // A sheet something else replaced, such as the close question, was not
                    // answered: the run is let go unrun as by Cancel, and the next Run asks again.
                    let still_asking = matches!(
                        &self.overlay,
                        Some(Overlay::AssetConfirm(sheet)) if sheet.protocol_dir == gated.dir
                    );
                    if !still_asking {
                        self.asset_runs.remove(at);
                        return false;
                    }
                    return true;
                }
                // Asked once the modal slot is free.
                if self.overlay.is_none() {
                    let sheet = AssetConfirmSheet::from_report(gated.dir.clone(), report);
                    *shown = true;
                    self.overlay = Some(Overlay::AssetConfirm(sheet));
                    ctx.request_repaint();
                }
                true
            }
            Stage::Downloading {
                transfer, progress, ..
            } => {
                let mut ended = None;
                for update in transfer.poll() {
                    match update {
                        AssetTransferUpdate::Event(event) => progress.apply(&event),
                        other => ended = Some(other),
                    }
                }
                let Some(ended) = ended else {
                    return true;
                };
                let gated = self.asset_runs.remove(at);
                let Stage::Downloading {
                    progress, large, ..
                } = gated.stage
                else {
                    unreachable!("matched above");
                };
                match ended {
                    AssetTransferUpdate::Finished => {
                        self.forget_missing_packs(&gated.dir);
                        if matches!(self.overlay, Some(Overlay::DownloadedAssets(_))) {
                            self.refresh_downloaded_assets(ctx);
                        }
                        self.launch_run(ctx, gated.dir, gated.protocol, gated.kind, gated.once);
                    }
                    AssetTransferUpdate::Cancelled => {
                        self.release_waiting_preview();
                        self.restore_missing_packs(gated.dir, large);
                    }
                    AssetTransferUpdate::Failed(why) => {
                        eprintln!("could not download {}: {why}", progress.name);
                        self.notifications.raise(
                            Notification::new(
                                NotificationId::new(DOWNLOAD_FAILED_BANNER),
                                Severity::Error,
                                format!("Could not download {}", progress.name),
                            )
                            .body(format!("{why}. The Protocol was not run.")),
                        );
                        if held.as_deref() == Some(gated.dir.as_path()) {
                            self.note_run_not_started();
                        }
                        self.release_waiting_preview();
                        self.restore_missing_packs(gated.dir, large);
                    }
                    AssetTransferUpdate::Event(_) => {}
                }
                ctx.request_repaint();
                false
            }
        }
    }

    /// Start downloading `packs` for the held run at `at`.
    fn start_download(
        &mut self,
        ctx: &egui::Context,
        at: usize,
        packs: &[PreflightPack],
        force: bool,
        large: Vec<PreflightPack>,
    ) {
        if let Some(active_pack) = self
            .sheet_transfer_pack_id()
            .filter(|id| packs.iter().any(|p| p.pack_id == *id))
            .map(str::to_string)
        {
            self.asset_runs[at].stage = Stage::WaitingForSheetTransfer {
                pack_id: active_pack,
            };
            ctx.request_repaint();
            return;
        }
        let Some(runner) = self.runner.clone() else {
            self.asset_runs.remove(at);
            return;
        };
        self.notifications
            .dismiss(NotificationId::new(DOWNLOAD_FAILED_BANNER));
        let wake = ctx.clone();
        let transfer = AssetTransfer::pull_many(
            &runner,
            packs.iter().map(|p| p.pull.clone()).collect(),
            force,
            move || wake.request_repaint(),
        );
        self.asset_runs[at].stage = Stage::Downloading {
            transfer,
            progress: DownloadProgress::starting(packs),
            large,
        };
        ctx.request_repaint();
    }

    /// Answer the Download confirmation sheet: download its packs and run, or leave the
    /// Protocol unrun with the canvas banner naming what it needs. The sheet closes either way.
    pub fn answer_asset_confirm(&mut self, ctx: &egui::Context, action: AssetConfirmAction) {
        let Some(Overlay::AssetConfirm(sheet)) = self.overlay.take() else {
            return;
        };
        ctx.request_repaint();
        let Some(at) = self.asset_runs.iter().position(|gated| {
            gated.dir == sheet.protocol_dir && matches!(gated.stage, Stage::Asking { .. })
        }) else {
            return;
        };
        match action {
            AssetConfirmAction::DownloadAndRun => {
                let Stage::Asking { report, .. } = &self.asset_runs[at].stage else {
                    return;
                };
                let force = !report.corrupt.is_empty();
                let large = report.confirm_required.clone();
                self.start_download(ctx, at, &sheet.packs, force, large);
            }
            AssetConfirmAction::Cancel => {
                self.asset_runs.remove(at);
            }
            AssetConfirmAction::ManageAssets => {
                self.asset_runs.remove(at);
                self.open_downloaded_assets(ctx);
            }
        }
    }

    /// The canvas banner's **Download & run**: a Run, which checks the packs again and asks
    /// with the Download confirmation sheet before downloading the large ones. Answers as
    /// [`Self::run_protocol`] does.
    pub fn download_and_run(&mut self, ctx: &egui::Context) -> bool {
        self.run_protocol(ctx)
    }

    /// Stop the download under way for the Protocol the window holds, or a
    /// sheet-initiated download shown in the title band, leaving any held
    /// Protocol unrun. The transfer's worker reports the cancel on a later frame.
    pub fn cancel_asset_download(&mut self, ctx: &egui::Context) {
        let held = self.step_values_dir();
        let mut cancelled_run = false;
        for gated in &mut self.asset_runs {
            if Some(&gated.dir) != held.as_ref() {
                continue;
            }
            if let Stage::Downloading { transfer, .. } = &mut gated.stage {
                transfer.cancel();
                cancelled_run = true;
                ctx.request_repaint();
            }
        }
        if !cancelled_run && self.cancel_sheet_transfer() {
            ctx.request_repaint();
        }
    }

    /// The download under way for the Protocol the window holds (without
    /// falling back to a sheet-initiated transfer).
    #[must_use]
    pub(super) fn held_protocol_asset_download(&self) -> Option<&DownloadProgress> {
        let held = self.step_values_dir()?;
        self.asset_runs
            .iter()
            .filter(|gated| gated.dir == held)
            .find_map(|gated| match &gated.stage {
                Stage::Downloading { progress, .. } => Some(progress),
                _ => None,
            })
    }

    /// Whether a run of the Protocol the window holds waits on a transfer started from the
    /// Downloaded assets sheet: that transfer then holds the run back as its own download would
    /// (`run_waits_for_active_sheet_download_without_duplicating_pull`).
    #[must_use]
    pub fn run_waits_on_sheet_download(&self) -> bool {
        let Some(held) = self.step_values_dir() else {
            return false;
        };
        self.asset_runs.iter().any(|gated| {
            gated.dir == held && matches!(gated.stage, Stage::WaitingForSheetTransfer { .. })
        })
    }

    /// The download under way for the Protocol the window holds (or a
    /// sheet-initiated pack transfer), as the title band says it; `None` while
    /// no download is.
    #[must_use]
    pub fn asset_download(&self) -> Option<&DownloadProgress> {
        self.held_protocol_asset_download()
            .or_else(|| self.sheet_transfer_progress())
    }

    /// Pack downloads currently in flight across the window: held runs in
    /// `Stage::Downloading` (for the current or another Protocol) plus any
    /// transfer started from the Downloaded assets sheet
    /// (`sheet_sees_in_flight_run_download_after_switching_protocols`).
    #[must_use]
    pub(super) fn all_active_asset_downloads(&self) -> Vec<DownloadProgress> {
        let mut active: Vec<DownloadProgress> = self
            .asset_runs
            .iter()
            .filter_map(|gated| match &gated.stage {
                Stage::Downloading { progress, .. } => Some(progress.clone()),
                _ => None,
            })
            .collect();
        if let Some(sheet) = self.sheet_transfer_progress() {
            active.push(sheet.clone());
        }
        active
    }

    /// Drop any held runs waiting on a sheet download of `pack_id` that was
    /// cancelled or failed, leaving those Protocols unrun and releasing
    /// waiting previews while leaving unrelated Protocols untouched
    /// (`cancelling_sheet_download_drops_waiting_run_without_restarting_pull`,
    /// `unrelated_protocol_runs_immediately_during_sheet_download_and_survives_cancel`).
    pub(super) fn drop_runs_waiting_for_sheet_transfer(&mut self, pack_id: &str) {
        let before = self.asset_runs.len();
        self.asset_runs.retain(|gated| {
            !matches!(
                &gated.stage,
                Stage::WaitingForSheetTransfer { pack_id: waiting } if waiting == pack_id
            )
        });
        for gated in &mut self.asset_runs {
            if matches!(gated.stage, Stage::Preflight(_))
                && !gated.cancelled_sheet_packs.iter().any(|p| p == pack_id)
            {
                gated.cancelled_sheet_packs.push(pack_id.to_string());
            }
        }
        if self.asset_runs.len() != before {
            self.release_waiting_preview();
            self.invalidate_open_asset_check();
        }
    }

    /// Forget the cached open-Protocol pack check so the next frame re-checks
    /// whether the canvas missing-pack banner should show or hide.
    pub(super) fn invalidate_open_asset_check(&mut self) {
        self.asset_check.done = None;
    }

    /// The Download confirmation sheet, while it is open — a test hook, like
    /// [`Self::open_overlay`].
    #[must_use]
    pub fn asset_confirm_sheet(&self) -> Option<&AssetConfirmSheet> {
        match self.overlay.as_ref() {
            Some(Overlay::AssetConfirm(sheet)) => Some(sheet),
            _ => None,
        }
    }

    /// The canvas banner's headline over the Protocol the window holds, while it is drawn:
    /// `Needs <pack> (<size>)`.
    #[must_use]
    pub fn missing_packs_banner(&self) -> Option<String> {
        self.missing_packs_shown()
            .map(crate::asset_confirm::banner_headline)
    }

    /// The large packs the canvas banner names now: those the Protocol the window holds needs
    /// and lacks, while no download for it is under way.
    pub(super) fn missing_packs_shown(&self) -> Option<&[PreflightPack]> {
        let (dir, packs) = self.missing_packs.as_ref()?;
        if packs.is_empty()
            || self.restricted.is_some()
            || self.step_values_dir().as_ref() != Some(dir)
        {
            return None;
        }
        let downloading = self
            .asset_runs
            .iter()
            .any(|gated| gated.dir == *dir && matches!(gated.stage, Stage::Downloading { .. }));
        (!downloading).then_some(packs.as_slice())
    }

    /// Whether a pack check or download this window started has yet to land, or a held run
    /// waits on one — what a test settles on.
    #[must_use]
    pub fn asset_work_pending(&self) -> bool {
        self.asset_check.job.is_some()
            || self
                .asset_runs
                .iter()
                .any(|gated| !matches!(gated.stage, Stage::Asking { .. }))
    }

    /// Whether a held run of the Protocol the window holds is checking or downloading its
    /// packs: a run under way, as far as Run and the close question are concerned. One waiting
    /// on the sheet's answer is not.
    pub(super) fn asset_run_here(&self) -> bool {
        let Some(held) = self.step_values_dir() else {
            return false;
        };
        self.asset_runs
            .iter()
            .any(|gated| gated.dir == held && !matches!(gated.stage, Stage::Asking { .. }))
    }

    /// The URLs the `http_fetch` steps of a held run of the Protocol the window holds will
    /// fetch, while it checks or downloads its packs: what the panel tiles name, as they do for
    /// a run under way.
    pub(super) fn asset_run_fetching(&self) -> Option<Vec<String>> {
        let held = self.step_values_dir()?;
        self.asset_runs
            .iter()
            .find(|gated| gated.dir == held && !matches!(gated.stage, Stage::Asking { .. }))
            .map(|gated| gated.fetching.clone())
    }

    /// Whether any held run is checking or downloading its packs, whichever Protocol it is of.
    pub(super) fn asset_run_outstanding(&self) -> bool {
        self.asset_runs
            .iter()
            .any(|gated| !matches!(gated.stage, Stage::Asking { .. }))
    }

    /// Whether a held run is checking its packs, the part of a held run a close waits for: a
    /// download is stopped by the close, and asked for again by the next Run.
    pub(super) fn asset_preflight_outstanding(&self) -> bool {
        self.asset_runs
            .iter()
            .any(|gated| matches!(gated.stage, Stage::Preflight(_)))
    }

    /// Check the packs of the Protocol the window holds when it is a different folder, or its
    /// manifest changed, since the last check: on a worker, for the canvas banner. Nothing is
    /// downloaded and nothing is asked.
    pub(super) fn check_assets_on_open(&mut self, ctx: &egui::Context) {
        if let Some((key, job)) = &mut self.asset_check.job {
            if let Some(answer) = job.take() {
                let key = key.clone();
                self.asset_check.job = None;
                if let Ok(report) = answer {
                    if report.confirm_required.is_empty() {
                        self.forget_missing_packs(&key.dir);
                    } else {
                        self.name_missing_packs(key.dir.clone(), report.confirm_required);
                    }
                }
                self.asset_check.done = Some(key);
                ctx.request_repaint();
            }
        }
        let Some(runner) = self.runner.clone() else {
            return;
        };
        // Off any Protocol (the front door, a chart of its own) the last check is let go, so a
        // Protocol opened again is checked again and a check under way lands on nothing.
        let Some(dir) = self.step_values_dir() else {
            self.asset_check = OpenCheck::default();
            return;
        };
        if self.restricted.is_some() || self.asset_runs.iter().any(|gated| gated.dir == dir) {
            return;
        }
        let key = CheckKey::of(&dir);
        if self.asset_check.done.as_ref() == Some(&key)
            || self
                .asset_check
                .job
                .as_ref()
                .is_some_and(|(checking, _)| *checking == key)
        {
            return;
        }
        if !may_need_packs(&dir) {
            self.forget_missing_packs(&dir);
            self.asset_check = OpenCheck {
                job: None,
                done: Some(key),
            };
            return;
        }
        let wake = ctx.clone();
        let job = PreflightJob::begin(&runner, &dir, move || wake.request_repaint());
        self.asset_check.job = Some((key, job));
    }

    /// Stop naming missing packs over the Protocol in `dir`.
    fn forget_missing_packs(&mut self, dir: &Path) {
        if self.missing_packs.as_ref().is_some_and(|(d, _)| d == dir) {
            self.missing_packs = None;
        }
    }

    /// Name `large` over the Protocol in `dir` again after a download for it stopped short; a
    /// download of small packs alone leaves no banner.
    fn restore_missing_packs(&mut self, dir: PathBuf, large: Vec<PreflightPack>) {
        if large.is_empty() {
            self.forget_missing_packs(&dir);
        } else {
            self.name_missing_packs(dir, large);
        }
    }

    /// Name `packs` in the canvas banner over the Protocol in `dir`, while the window shows it:
    /// an answer about a Protocol the window has left replaces nothing of the one it shows.
    fn name_missing_packs(&mut self, dir: PathBuf, packs: Vec<PreflightPack>) {
        if self.step_values_dir().as_deref() == Some(dir.as_path()) {
            self.missing_packs = Some((dir, packs));
        }
    }

    /// Let go of a node preview that waits for a held run which stopped without running: no run
    /// will land to ask for it again.
    fn release_waiting_preview(&mut self) {
        self.node_preview.stop_waiting();
    }

    /// Close the Download confirmation sheet when it asks about the Protocol in `dir`: its held
    /// run has been let go, and an answer to it would do nothing.
    fn close_sheet_of(&mut self, dir: &Path) {
        if matches!(&self.overlay, Some(Overlay::AssetConfirm(sheet)) if sheet.protocol_dir == dir)
        {
            self.overlay = None;
        }
    }

    /// Whether a held run of the Protocol in `dir` is checking or downloading its packs: a run
    /// of that folder under way, which a preview of one of its nodes waits for as it waits for
    /// a run.
    pub(super) fn asset_runs_folder(&self, dir: &Path) -> bool {
        self.asset_runs
            .iter()
            .any(|gated| gated.dir == dir && !matches!(gated.stage, Stage::Asking { .. }))
    }
}
