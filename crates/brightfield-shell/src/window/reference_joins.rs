//! Window-side state, Preferences refresh controller, 100 MB confirmation
//! modal, safe background preview execution, and Undo for reference-data joins.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::SystemTime;

use brightfield_workbench::chrome;
use meridian_design::spacing;
use meridian_egui::{ModalChrome, ModalLayer, Severity, Toast};

use crate::preferences::ReferenceIndexPreference;
use crate::reference_joins::accept::{
    accept_reference_join, collect_joined_keys, needs_download_confirmation, undo_reference_join,
    ReferenceJoinRequest, ReferenceJoinWritten,
};
use crate::reference_joins::index::{
    load_bundled_index, IndexRefreshOutcome, IndexSource, IndexStore, PendingIndexRefresh,
    ReferenceIndex,
};
use crate::reference_joins::match_engine::ReferenceColumnInput;
use crate::reference_joins::prefs::{load as load_online_pref, save as save_online_pref};
use crate::reference_joins::ui::{ReferenceSuggestionItem, TableReferenceSuggestions};
use crate::reference_joins::worker::{
    ReferenceMatchCacheKey, ReferenceMatchRequest, ReferenceMatchWorker, ReferenceSampleSource,
};

use super::{MeridianApp, Overlay};

/// Title of the calm confirmation sheet raised for remote reference datasets
/// of 100 MB or larger that are not already in the shared local cache.
pub const CONFIRM_TITLE: &str = "Download reference dataset";

/// State carried by [`Overlay::ReferenceJoinConfirm`].
#[derive(Debug, Clone)]
pub(super) struct ReferenceJoinConfirmSheet {
    pub(super) dir: PathBuf,
    pub(super) request: ReferenceJoinRequest,
}

/// Answer returned by [`draw_reference_join_confirm_overlay`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReferenceJoinConfirmAction {
    Confirm,
    Cancel,
}

/// Draw the calm 100 MB reference-dataset download confirmation modal.
#[inline(never)]
pub(super) fn draw_reference_join_confirm_overlay(
    ctx: &egui::Context,
    sheet: &ReferenceJoinConfirmSheet,
) -> Option<ReferenceJoinConfirmAction> {
    let chrome_cfg = ModalChrome::new().title(CONFIRM_TITLE).esc_hint("cancel");
    let shown = ModalLayer::show(
        ctx,
        "bf-overlay-reference-join-confirm",
        &chrome_cfg,
        |ui| {
            let sem = meridian_design::semantic(ui.visuals().dark_mode);
            let s = &sheet.request.suggestion;
            let mut answer = None;

            ui.label(egui::RichText::new(&s.dataset_title).strong());
            ui.label(
                egui::RichText::new(&s.dataset_id)
                    .monospace()
                    .color(chrome::colour(sem.text.secondary)),
            );
            ui.add_space(spacing::SPACE_3);

            ui.label(format!(
                "Joins {}.{} to {}.{} ({}).",
                s.source_table,
                s.source_column,
                s.dataset_id,
                s.target_key_column,
                s.match_share_line()
            ));
            ui.label(
                egui::RichText::new(s.columns_gained_line(6))
                    .color(chrome::colour(sem.text.secondary)),
            );
            ui.add_space(spacing::SPACE_3);

            ui.label(format!(
            "Download size: {} (saved once in Brightfield's shared cache and verified by SHA-256).",
            crate::protocol::human_bytes(s.download_bytes)
        ));
            ui.label(
                egui::RichText::new(format!("Licence: {}", s.licence_label()))
                    .color(chrome::colour(sem.text.secondary)),
            );
            if !s.attribution.is_empty() {
                ui.add_space(spacing::SPACE_1);
                ui.label(
                    egui::RichText::new(&s.attribution)
                        .small()
                        .color(chrome::colour(sem.text.secondary)),
                );
            }
            ui.add_space(spacing::SPACE_4);

            ui.horizontal(|ui| {
                if ui.button("Download & join").clicked() {
                    answer = Some(ReferenceJoinConfirmAction::Confirm);
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(ReferenceJoinConfirmAction::Cancel);
                }
            });
            answer
        },
    );
    shown.inner.or(shown
        .dismissed
        .then_some(ReferenceJoinConfirmAction::Cancel))
}

/// Kind of preview-run operation executing on a background worker after
/// recording or undoing a reference join.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewKind {
    Accept,
    Undo,
}

struct PendingReferencePreview {
    dir: PathBuf,
    label: String,
    kind: PreviewKind,
    rx: Receiver<Result<(), String>>,
}

type JoinedCacheKey = (PathBuf, u64, Option<SystemTime>);
type JoinedKeySet = BTreeSet<(String, String, String, String)>;

/// Window-owned state for reference-dataset discovery, matching, acceptance,
/// and Undo.
pub(super) struct ReferenceJoinsHost {
    index: Arc<ReferenceIndex>,
    index_source: IndexSource,
    index_generation: u64,
    cache_generation: u64,
    online_enabled: bool,
    auto_refresh: bool,
    persist_pref: bool,
    index_store: Option<IndexStore>,
    explicit_store: bool,
    pending_refresh: Option<PendingIndexRefresh>,
    first_refresh_started: bool,
    matcher: ReferenceMatchWorker,
    joined_cache: Option<(JoinedCacheKey, JoinedKeySet)>,
    last_written: Option<ReferenceJoinWritten>,
    pending_preview: Option<PendingReferencePreview>,
}

impl Default for ReferenceJoinsHost {
    fn default() -> Self {
        let store = IndexStore::from_env();
        let (index, index_source) = store.as_ref().map_or_else(
            || (Arc::new(load_bundled_index()), IndexSource::Bundled),
            IndexStore::load_initial,
        );
        Self {
            index,
            index_source,
            index_generation: 0,
            cache_generation: 0,
            online_enabled: load_online_pref(),
            auto_refresh: false,
            persist_pref: false,
            index_store: store,
            explicit_store: false,
            pending_refresh: None,
            first_refresh_started: false,
            matcher: ReferenceMatchWorker::default(),
            joined_cache: None,
            last_written: None,
            pending_preview: None,
        }
    }
}

fn same_protocol_dir(a: &Path, b: &Path) -> bool {
    a == b
        || match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(ca), Ok(cb)) => ca == cb,
            _ => false,
        }
}

impl ReferenceJoinsHost {
    /// Cancel active matching and clear per-Protocol caches on document swaps.
    /// Keeps `last_written` when the newly adopted document belongs to the
    /// same Protocol directory (such as a post-accept single-source reload),
    /// and clears it when switching to another Protocol or closing to Home.
    pub(super) fn on_document_changed(&mut self, active_dir: Option<&Path>) {
        self.matcher.clear();
        self.joined_cache = None;
        let keep_undo = active_dir.is_some_and(|dir| {
            self.last_written
                .as_ref()
                .is_some_and(|w| same_protocol_dir(&w.dir, dir))
        });
        if !keep_undo {
            self.last_written = None;
        }
    }

    /// Stop background matching (joining active scan threads) and cancel index
    /// refreshes on window teardown.
    pub(super) fn stop_all(&mut self) {
        self.matcher.stop_all();
        self.joined_cache = None;
        if let Some(refresh) = self.pending_refresh.take() {
            refresh.cancel();
        }
    }

    /// Extract `last_written` if it belongs to `dir`, so [`MeridianApp::back_to_model`]
    /// can restore single-action Undo after transiently adopting an empty boot.
    pub(super) fn take_undo_for(&mut self, dir: &Path) -> Option<ReferenceJoinWritten> {
        if self
            .last_written
            .as_ref()
            .is_some_and(|w| same_protocol_dir(&w.dir, dir))
        {
            self.last_written.take()
        } else {
            None
        }
    }

    /// Restore a saved `last_written` after a same-Protocol transition.
    pub(super) fn restore_undo(&mut self, written: Option<ReferenceJoinWritten>) {
        if let Some(w) = written {
            self.last_written = Some(w);
        }
    }

    /// Synchronously cancel and wait for any background reference scan holding
    /// `dir`'s DuckDB file open before a writer starts.
    pub(super) fn drain_dir(&mut self, dir: &Path) {
        self.matcher.drain_dir(dir);
    }

    /// Cloneable drain handle for [`crate::model_pane::ModelPane`].
    pub(super) fn drain_handle(&self) -> crate::reference_joins::ReferenceMatchDrainHandle {
        self.matcher.drain_handle()
    }

    /// Whether a post-accept or post-undo reference preview run is active in
    /// `dir`.
    pub(super) fn preview_runs_in(&self, dir: &Path) -> bool {
        self.pending_preview
            .as_ref()
            .is_some_and(|p| same_protocol_dir(&p.dir, dir))
    }

    pub(super) fn bump_cache_generation(&mut self) {
        self.cache_generation = self.cache_generation.wrapping_add(1);
        self.matcher.clear();
        self.joined_cache = None;
    }

    /// Cached set of recorded reference joins in `dir`, refreshed when
    /// `dir`, `step_values_revision`, or `arcform.yaml`'s mtime changes.
    fn joined_keys_for(&mut self, dir: &Path, revision: u64) -> &JoinedKeySet {
        let mtime = std::fs::metadata(dir.join(arc::spec::MANIFEST_FILENAME))
            .ok()
            .and_then(|m| m.modified().ok());
        let key = (dir.to_path_buf(), revision, mtime);
        let hit = self
            .joined_cache
            .as_ref()
            .is_some_and(|(cached_key, _)| *cached_key == key);
        if !hit {
            let keys = collect_joined_keys(dir);
            self.joined_cache = Some((key, keys));
        }
        &self
            .joined_cache
            .as_ref()
            .expect("joined_cache populated above")
            .1
    }
}

impl MeridianApp {
    /// Configure an explicit [`IndexStore`] (for example pointing at a local
    /// `127.0.0.1` HTTP server in tests) and reload the initial index from it.
    #[must_use]
    pub fn with_reference_index_store(mut self, store: IndexStore) -> Self {
        let (index, source) = store.load_initial();
        self.reference_joins.index = index;
        self.reference_joins.index_source = source;
        self.reference_joins.index_store = Some(store);
        self.reference_joins.explicit_store = true;
        self.reference_joins.index_generation =
            self.reference_joins.index_generation.wrapping_add(1);
        self.reference_joins.matcher.clear();
        self
    }

    /// Opt in to automatic background reference-index refreshes after the
    /// first frame (enabled for interactive launches in `main.rs`, disabled by
    /// default for headless, `--shot-after`, and `--exit-after-first-frame`).
    #[must_use]
    pub fn with_reference_index_auto_refresh(mut self, enabled: bool) -> Self {
        self.reference_joins.auto_refresh = enabled;
        self
    }

    /// Configure whether changing the reference-index online toggle in
    /// Preferences persists to `preferences.json`.
    #[must_use]
    pub fn persisting_reference_pref(mut self, persist: bool) -> Self {
        self.reference_joins.persist_pref = persist;
        self
    }

    /// Active [`ReferenceIndex`] currently used for local matching.
    #[must_use]
    pub fn reference_index(&self) -> Arc<ReferenceIndex> {
        Arc::clone(&self.reference_joins.index)
    }

    /// Whether automatic online reference-index downloads are enabled.
    #[must_use]
    pub fn reference_index_online(&self) -> bool {
        self.reference_joins.online_enabled
    }

    /// Where the currently active reference index was loaded from.
    #[must_use]
    pub fn reference_index_source(&self) -> IndexSource {
        self.reference_joins.index_source
    }

    /// Preferences sheet snapshot for the **Reference datasets** section.
    pub(super) fn reference_index_preference(&self) -> ReferenceIndexPreference {
        ReferenceIndexPreference {
            online: self.reference_joins.online_enabled,
            dataset_count: self.reference_joins.index.datasets.len(),
            source_label: self.reference_joins.index_source.label(),
            refreshing: self.reference_joins.pending_refresh.is_some(),
        }
    }

    /// Toggle automatic online reference-index downloads from Preferences.
    pub(super) fn set_reference_index_online(&mut self, ctx: &egui::Context, online: bool) {
        self.reference_joins.online_enabled = online;
        if self.reference_joins.persist_pref || self.persist_appearance {
            if let Err(why) = save_online_pref(online) {
                self.toasts.push(Toast::new(
                    Severity::Warning,
                    format!("Could not save reference datasets setting: {why}"),
                ));
            }
        }
        if !online {
            if let Some(refresh) = self.reference_joins.pending_refresh.take() {
                refresh.cancel();
            }
        } else {
            self.start_reference_index_refresh(ctx);
        }
        ctx.request_repaint();
    }

    /// Trigger an immediate background conditional `GET` refresh of the
    /// reference index when online downloads are enabled.
    pub(super) fn start_reference_index_refresh(&mut self, ctx: &egui::Context) {
        if !self.reference_joins.online_enabled {
            return;
        }
        if self.reference_joins.pending_refresh.is_some() {
            return;
        }
        let Some(store) = self.reference_joins.index_store.clone() else {
            return;
        };
        let wake = ctx.clone();
        self.reference_joins.pending_refresh = Some(PendingIndexRefresh::start(store, move || {
            wake.request_repaint();
        }));
    }

    /// Start the initial automatic background index refresh once after the
    /// first interactive frame (never in headless, `--shot-after`, or
    /// `--exit-after-first-frame` runs unless a test attached an explicit
    /// [`IndexStore`]).
    pub(super) fn maybe_start_reference_index_refresh(&mut self, ctx: &egui::Context) {
        if self.reference_joins.first_refresh_started {
            return;
        }
        self.reference_joins.first_refresh_started = true;
        if self.reference_joins.online_enabled
            && (self.reference_joins.auto_refresh || self.reference_joins.explicit_store)
        {
            self.start_reference_index_refresh(ctx);
        }
    }

    /// Invalidate cached match verification and `Cached locally` badges (for
    /// example after clearing Cached datasets in Downloaded assets).
    pub fn bump_reference_cache_generation(&mut self) {
        self.reference_joins.bump_cache_generation();
    }

    /// Whether the 100 MB reference-dataset download confirmation sheet is open.
    #[must_use]
    pub fn reference_join_confirm_open(&self) -> bool {
        matches!(self.overlay, Some(Overlay::ReferenceJoinConfirm(_)))
    }

    /// Whether a post-accept or post-undo reference preview run is executing on
    /// its background worker.
    #[must_use]
    pub fn reference_preview_under_way(&self) -> bool {
        self.reference_joins.pending_preview.is_some()
    }

    /// Whether Undo is currently available for the last accepted reference join.
    #[must_use]
    pub fn reference_undo_available(&self) -> bool {
        self.reference_joins.last_written.is_some()
    }

    /// Poll background reference-index refresh, local column matcher, and
    /// post-accept preview execution once per frame.
    pub(super) fn poll_reference_joins(&mut self, ctx: &egui::Context) {
        if let Some(refresh) = &self.reference_joins.pending_refresh {
            if let Some(outcome) = refresh.try_take() {
                self.reference_joins.pending_refresh = None;
                match outcome {
                    IndexRefreshOutcome::Updated(new_index) => {
                        self.reference_joins.index = new_index;
                        self.reference_joins.index_source = IndexSource::Cached;
                        self.reference_joins.index_generation =
                            self.reference_joins.index_generation.wrapping_add(1);
                        self.reference_joins.matcher.clear();
                    }
                    IndexRefreshOutcome::Unchanged | IndexRefreshOutcome::Unavailable(_) => {}
                }
                ctx.request_repaint();
            }
        }

        if self.reference_joins.matcher.poll() {
            ctx.request_repaint();
        }

        let preview_done =
            self.reference_joins
                .pending_preview
                .as_ref()
                .and_then(|p| match p.rx.try_recv() {
                    Ok(res) => Some((p.dir.clone(), p.label.clone(), p.kind, res)),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some((
                        p.dir.clone(),
                        p.label.clone(),
                        p.kind,
                        Err("preview worker stopped unexpectedly".to_string()),
                    )),
                });
        if let Some((dir, label, kind, outcome)) = preview_done {
            self.reference_joins.pending_preview = None;
            self.reference_joins.bump_cache_generation();
            match (kind, outcome) {
                (PreviewKind::Accept, Ok(())) => {
                    self.reload_after_reference_change(ctx, &dir);
                    self.toasts.push(Toast::new(
                        Severity::Success,
                        format!("Joined {label} (Undo available in inspector)"),
                    ));
                }
                (PreviewKind::Accept, Err(why)) => {
                    // Keep `last_written` so the explorer can Undo cleanly even
                    // if fetching/running failed (for example offline).
                    self.reload_after_reference_change(ctx, &dir);
                    self.toasts.push(Toast::new(
                        Severity::Warning,
                        format!("Added steps for {label}, but preview run failed: {why}"),
                    ));
                }
                (PreviewKind::Undo, Ok(())) => {
                    self.reload_after_reference_change(ctx, &dir);
                    self.toasts
                        .push(Toast::new(Severity::Info, format!("Undid join {label}")));
                }
                (PreviewKind::Undo, Err(why)) => {
                    self.reload_after_reference_change(ctx, &dir);
                    self.toasts.push(Toast::new(
                        Severity::Warning,
                        format!("Removed steps for {label}, but refresh failed: {why}"),
                    ));
                }
            }
            ctx.request_repaint();
        }
    }

    fn reload_after_reference_change(&mut self, _ctx: &egui::Context, dir: &Path) {
        self.step_values_revision = self.step_values_revision.wrapping_add(1);
        self.reference_joins.joined_cache = None;
        let has_open_model = self
            .model
            .as_ref()
            .is_some_and(|m| same_protocol_dir(&m.doc.protocol.dir, dir));
        let behind_grid = self.model_behind_grid();
        if has_open_model {
            self.reload_open_model_from_disk(dir);
        }
        // Refresh the open Protocol Spine/Graph/Versions in-place via
        // `adopt_saved_protocol` (no synchronous `arc` re-run on the UI thread,
        // and preserves `last_written` for single-action Undo) both for
        // non-Model Protocols and when a Model Protocol is currently viewed in
        // Grid (`model_behind_grid`).
        if (!has_open_model || behind_grid)
            && self
                .step_values_dir()
                .as_deref()
                .is_some_and(|open| same_protocol_dir(open, dir))
        {
            self.adopt_saved_protocol();
        }
    }

    /// Whether accepting or undoing a reference join on `dir` is currently
    /// refused, returning the exact user-facing sentence when refused.
    ///
    /// Mirrors [`Self::run_is_refused`]: refuses on edition-restricted folders,
    /// restricted/untrusted Protocols opened from external folders or archives,
    /// revoked-trust Protocols, missing engine, or active runs.
    pub(super) fn reference_join_refusal_for_dir(&self, dir: &Path) -> Option<String> {
        if self.runner.is_none() {
            return Some("Brightfield's engine is not available in this window.".to_string());
        }
        if self.reference_joins.pending_preview.is_some()
            || self.run_outstanding()
            || self.runs_folder(dir)
            || self.node_preview.runs_in(dir)
            || self.open_writing()
        {
            return Some("Wait for the current run to finish, then try again.".to_string());
        }
        if let Some(beyond) = crate::beyond_edition::of_folder(dir, crate::edition::current()) {
            return Some(format!(
                "{} {}",
                crate::beyond_edition::sentence(&beyond),
                beyond.runs_it()
            ));
        }
        if let Some(restricted) = &self.restricted {
            if same_protocol_dir(&restricted.dir, dir) {
                return Some(
                    restricted
                        .run_refused()
                        .replace("{command}", "Adding a reference join"),
                );
            }
        }
        if self
            .held_untrusted()
            .as_deref()
            .is_some_and(|u| same_protocol_dir(u, dir))
            || crate::trust::refuses_run(dir)
        {
            return Some(
                "Trust this Protocol from the banner before adding a reference join.".to_string(),
            );
        }
        if !dir.join(arc::spec::MANIFEST_FILENAME).is_file() {
            return Some(
                "Save this file as a Protocol before adding a reference join.".to_string(),
            );
        }
        if !super::situation::is_writable_protocol_dir(dir) {
            return Some(super::situation::FOLDER_NOT_WRITABLE.to_string());
        }
        None
    }

    /// Label of the last accepted reference join when Undo is currently
    /// available for `dir`.
    pub(super) fn reference_undo_label_for(&self, dir: &Path) -> Option<String> {
        self.reference_joins
            .last_written
            .as_ref()
            .filter(|w| same_protocol_dir(&w.dir, dir))
            .map(|w| w.label.clone())
    }

    /// Open the 100 MB reference-dataset download confirmation modal without
    /// starting a download or checking the fetch cache: a test hook, for a
    /// harness that draws the sheet.
    #[doc(hidden)]
    pub fn show_reference_join_confirm_sheet(
        &mut self,
        dir: PathBuf,
        request: ReferenceJoinRequest,
    ) {
        self.overlay = Some(Overlay::ReferenceJoinConfirm(ReferenceJoinConfirmSheet {
            dir,
            request,
        }));
    }

    /// Entry point invoked when the explorer clicks **Join** from the Model
    /// inspector, Column inspector, or Column Explorer card.
    pub fn request_reference_join(
        &mut self,
        ctx: &egui::Context,
        dir: PathBuf,
        request: ReferenceJoinRequest,
    ) {
        if let Some(why) = self.reference_join_refusal_for_dir(&dir) {
            self.toasts.push(Toast::new(Severity::Info, why));
            ctx.request_repaint();
            return;
        }
        if needs_download_confirmation(&request.suggestion) {
            self.overlay = Some(Overlay::ReferenceJoinConfirm(ReferenceJoinConfirmSheet {
                dir,
                request,
            }));
            ctx.request_repaint();
            return;
        }
        self.commit_reference_join(ctx, dir, request);
    }

    /// Handle Confirm or Cancel from [`Overlay::ReferenceJoinConfirm`].
    pub(super) fn answer_reference_join_confirm(
        &mut self,
        ctx: &egui::Context,
        action: ReferenceJoinConfirmAction,
    ) {
        let Some(Overlay::ReferenceJoinConfirm(sheet)) = self.overlay.take() else {
            return;
        };
        if action == ReferenceJoinConfirmAction::Confirm {
            if let Some(why) = self.reference_join_refusal_for_dir(&sheet.dir) {
                self.toasts.push(Toast::new(Severity::Info, why));
            } else {
                self.commit_reference_join(ctx, sheet.dir, sheet.request);
            }
        }
        ctx.request_repaint();
    }

    /// Record ordinary Protocol steps for `request` and launch a safe
    /// background preview run (`own_files::run_preview`, preserving export and
    /// publishing exclusions).
    fn commit_reference_join(
        &mut self,
        ctx: &egui::Context,
        dir: PathBuf,
        request: ReferenceJoinRequest,
    ) {
        let Some(runner) = self.runner.clone() else {
            self.toasts.push(Toast::new(
                Severity::Warning,
                "Brightfield's engine is not available in this window.",
            ));
            return;
        };
        // Drain read-only DuckDB workers for `dir` before recording and running
        // so no background scan races DuckDB's single-writer lock.
        self.reference_joins.drain_dir(&dir);
        self.join_workbench.worker.drain_dir(&dir);
        match accept_reference_join(&runner, &dir, &request) {
            Ok(written) => {
                let label = written.label.clone();
                self.reference_joins.last_written = Some(written);
                self.reference_joins.joined_cache = None;
                // Sync the open Model pane immediately so an edit made during a
                // large download cannot clobber the newly recorded relationship.
                if self
                    .model
                    .as_ref()
                    .is_some_and(|m| same_protocol_dir(&m.doc.protocol.dir, &dir))
                {
                    self.reload_open_model_from_disk(&dir);
                }
                self.start_reference_preview_run(ctx, dir, label, PreviewKind::Accept, runner);
            }
            Err(why) => {
                self.toasts.push(Toast::new(
                    Severity::Warning,
                    format!("Could not add reference join: {why}"),
                ));
            }
        }
        ctx.request_repaint();
    }

    /// Undo the last reference join accepted into the active Protocol.
    pub fn undo_last_reference_join(&mut self, ctx: &egui::Context) {
        let Some(written) = self.reference_joins.last_written.clone() else {
            return;
        };
        if let Some(why) = self.reference_join_refusal_for_dir(&written.dir) {
            self.toasts.push(Toast::new(Severity::Info, why));
            ctx.request_repaint();
            return;
        }
        let Some(runner) = self.runner.clone() else {
            return;
        };
        self.reference_joins.drain_dir(&written.dir);
        self.join_workbench.worker.drain_dir(&written.dir);
        match undo_reference_join(&runner, &written.dir, &written) {
            Ok(()) => {
                self.reference_joins.last_written = None;
                self.reference_joins.joined_cache = None;
                if self
                    .model
                    .as_ref()
                    .is_some_and(|m| same_protocol_dir(&m.doc.protocol.dir, &written.dir))
                {
                    self.reload_open_model_from_disk(&written.dir);
                }
                self.start_reference_preview_run(
                    ctx,
                    written.dir,
                    written.label,
                    PreviewKind::Undo,
                    runner,
                );
            }
            Err(why) => {
                self.toasts.push(Toast::new(
                    Severity::Warning,
                    format!("Could not undo reference join: {why}"),
                ));
            }
        }
        ctx.request_repaint();
    }

    fn start_reference_preview_run(
        &mut self,
        ctx: &egui::Context,
        dir: PathBuf,
        label: String,
        kind: PreviewKind,
        runner: crate::run::Runner,
    ) {
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let worker_dir = dir.clone();
        std::thread::spawn(move || {
            // `own_files::run_preview` acquires `own_files::database_lock`
            // internally and delegates to `preview_writes::run`, which runs
            // `http_fetch@1` and SQL steps while leaving out exports and
            // publishing steps.
            let res = crate::own_files::run_preview(&worker_dir, &runner);
            let _ = tx.send(res);
            wake.request_repaint();
        });
        self.reference_joins.pending_preview = Some(PendingReferencePreview {
            dir,
            label,
            kind,
            rx,
        });
    }

    /// Protocol folder currently owning the Model pane or open Protocol view.
    pub(super) fn active_reference_protocol_dir(&self) -> Option<PathBuf> {
        if let Some(model_doc) = &self.model {
            return Some(model_doc.doc.protocol.dir.clone());
        }
        self.step_values_dir()
    }

    /// Ensure background matching for `source` and return cached suggestions
    /// keyed by column name, plus whether matching is still running.
    fn ensure_reference_matches(
        &mut self,
        ctx: &egui::Context,
        source: ReferenceSampleSource,
        columns: Vec<ReferenceColumnInput>,
    ) -> (
        bool,
        BTreeMap<String, Vec<crate::reference_joins::ReferenceSuggestion>>,
    ) {
        let stat_path = match &source {
            ReferenceSampleSource::DuckDb { db_path, .. } => db_path,
            ReferenceSampleSource::Parquet { parquet_path, .. } => parquet_path,
        };
        let meta = std::fs::metadata(stat_path).ok();
        let key = ReferenceMatchCacheKey {
            source,
            columns_sig: columns
                .iter()
                .map(|c| {
                    (
                        c.column_name.clone(),
                        c.finetype_label.clone(),
                        c.storage_type.clone(),
                    )
                })
                .collect(),
            file_mtime: meta.as_ref().and_then(|m| m.modified().ok()),
            file_len: meta.as_ref().map(std::fs::Metadata::len),
            index_generation: self.reference_joins.index_generation,
            cache_generation: self.reference_joins.cache_generation,
        };
        if let Some(cached) = self.reference_joins.matcher.cached_for(&key) {
            return (false, cached.clone());
        }
        // Do not open a read-only DuckDB attach while a run, add, or preview
        // is writing to the same Protocol folder.
        if let ReferenceSampleSource::DuckDb { dir, .. } = &key.source {
            if self.runs_folder(dir) || self.node_preview.runs_in(dir) {
                return (false, BTreeMap::new());
            }
        }
        let wake = ctx.clone();
        self.reference_joins.matcher.ensure(
            ReferenceMatchRequest {
                key: key.clone(),
                columns,
                index: Arc::clone(&self.reference_joins.index),
            },
            move || wake.request_repaint(),
        );
        let running = self.reference_joins.matcher.is_running_for(&key);
        (running, BTreeMap::new())
    }

    /// Compute [`TableReferenceSuggestions`] for the currently selected table
    /// in the Model pane.
    pub(super) fn reference_suggestions_for_model_table(
        &mut self,
        ctx: &egui::Context,
        dir: &Path,
        dataset: &brightfield_ossie::Dataset,
    ) -> TableReferenceSuggestions {
        let db_path = match arc::spec::protocol_db_path(dir) {
            Ok(p) => p,
            Err(_) => return TableReferenceSuggestions::default(),
        };
        let columns: Vec<ReferenceColumnInput> = dataset
            .fields
            .iter()
            .filter(|f| !brightfield_ossie::LINEAGE.contains(&f.name.as_str()))
            .map(|f| ReferenceColumnInput {
                column_name: f.name.clone(),
                finetype_label: f.meta.finetype.clone(),
                storage_type: f
                    .datatype
                    .map_or_else(|| "VARCHAR".to_string(), |d| format!("{d:?}")),
            })
            .collect();
        let source_columns: Vec<String> = columns.iter().map(|c| c.column_name.clone()).collect();
        let (checking, by_col) = self.ensure_reference_matches(
            ctx,
            ReferenceSampleSource::DuckDb {
                dir: dir.to_path_buf(),
                db_path,
                table_name: dataset.name.clone(),
            },
            columns,
        );
        let unavailable = self.reference_join_refusal_for_dir(dir);
        let revision = self.step_values_revision;
        let joined_keys = self.reference_joins.joined_keys_for(dir, revision).clone();
        let mut items = Vec::new();
        for suggestions in by_col.into_values() {
            for s in suggestions {
                let joined = joined_keys.contains(&(
                    s.source_table.to_ascii_lowercase(),
                    s.source_column.to_ascii_lowercase(),
                    s.dataset_id.clone(),
                    s.target_key_column.to_ascii_lowercase(),
                ));
                items.push(ReferenceSuggestionItem {
                    suggestion: s,
                    already_joined: joined,
                    unavailable: unavailable.clone(),
                    source_columns: source_columns.clone(),
                });
            }
        }
        TableReferenceSuggestions {
            checking,
            items,
            undo_label: self.reference_undo_label_for(dir),
        }
    }

    /// Compute per-column [`ReferenceSuggestionItem`] lists for the table
    /// currently held in Grid / Column inspector / Columns tab.
    pub(super) fn reference_suggestions_for_held_table(
        &mut self,
        ctx: &egui::Context,
        table_name: &str,
        columns: Vec<ReferenceColumnInput>,
        parquet_fallback: Option<&Path>,
    ) -> BTreeMap<String, Vec<ReferenceSuggestionItem>> {
        let dir = self.active_reference_protocol_dir();
        let sample_source = if let Some(d) = dir.as_deref() {
            if let Ok(db_path) = arc::spec::protocol_db_path(d) {
                if db_path.is_file() {
                    Some(ReferenceSampleSource::DuckDb {
                        dir: d.to_path_buf(),
                        db_path,
                        table_name: table_name.to_string(),
                    })
                } else {
                    parquet_fallback.map(|p| ReferenceSampleSource::Parquet {
                        parquet_path: p.to_path_buf(),
                        table_name: table_name.to_string(),
                    })
                }
            } else {
                parquet_fallback.map(|p| ReferenceSampleSource::Parquet {
                    parquet_path: p.to_path_buf(),
                    table_name: table_name.to_string(),
                })
            }
        } else {
            parquet_fallback.map(|p| ReferenceSampleSource::Parquet {
                parquet_path: p.to_path_buf(),
                table_name: table_name.to_string(),
            })
        };
        let Some(source) = sample_source else {
            return BTreeMap::new();
        };
        let source_columns: Vec<String> = columns.iter().map(|c| c.column_name.clone()).collect();
        let (_, by_col) = self.ensure_reference_matches(ctx, source, columns);
        let unavailable = match dir.as_deref() {
            Some(d) => self.reference_join_refusal_for_dir(d),
            None => {
                Some("Save this file as a Protocol before adding a reference join.".to_string())
            }
        };
        let revision = self.step_values_revision;
        let joined_keys = dir
            .as_deref()
            .map(|d| self.reference_joins.joined_keys_for(d, revision).clone());
        let mut out = BTreeMap::new();
        for (col_name, suggestions) in by_col {
            let items: Vec<ReferenceSuggestionItem> = suggestions
                .into_iter()
                .map(|s| {
                    let joined = joined_keys.as_ref().is_some_and(|keys| {
                        keys.contains(&(
                            s.source_table.to_ascii_lowercase(),
                            s.source_column.to_ascii_lowercase(),
                            s.dataset_id.clone(),
                            s.target_key_column.to_ascii_lowercase(),
                        ))
                    });
                    ReferenceSuggestionItem {
                        suggestion: s,
                        already_joined: joined,
                        unavailable: unavailable.clone(),
                        source_columns: source_columns.clone(),
                    }
                })
                .collect();
            if !items.is_empty() {
                out.insert(col_name, items);
            }
        }
        out
    }

    /// Populate `self.charts.inspector_reference_joins` for the selected column
    /// and return the per-column suggestion map for the Columns tab open cards.
    ///
    /// Pairs `table_name` and `cols` from the same table surface so an
    /// inspected secondary step does not mix its table name with the held
    /// table's columns.
    pub(super) fn declare_column_reference_joins(
        &mut self,
        ctx: &egui::Context,
    ) -> BTreeMap<String, Vec<ReferenceSuggestionItem>> {
        let model_cols: Vec<ReferenceColumnInput> = self
            .protocol
            .doc
            .model
            .columns()
            .iter()
            .map(|c| ReferenceColumnInput {
                column_name: c.column.clone(),
                finetype_label: c.label.clone(),
                storage_type: c.storage.clone(),
            })
            .collect();

        let (table_name, cols) = if !model_cols.is_empty() {
            let name = self
                .charts
                .inspector_table
                .get()
                .map(|t| t.table)
                .or_else(|| self.protocol.doc.model.table_label().map(str::to_owned));
            (name, model_cols)
        } else if let Some(insp) = self.charts.inspector_inspected.get() {
            if let crate::column_profiles::ProfileRead::Read(profiles) = &insp.columns {
                let insp_cols = profiles
                    .iter()
                    .map(|c| ReferenceColumnInput {
                        column_name: c.column.clone(),
                        finetype_label: c.label.clone(),
                        storage_type: c.storage.clone(),
                    })
                    .collect();
                (Some(insp.table.table), insp_cols)
            } else {
                (None, Vec::new())
            }
        } else if let Some(selected) = self.charts.doc.selected_column() {
            let name = self
                .charts
                .inspector_table
                .get()
                .map(|t| t.table)
                .or_else(|| self.protocol.doc.model.table_label().map(str::to_owned))
                .or_else(|| {
                    self.protocol
                        .doc
                        .canvas_holds
                        .node()
                        .and_then(|node| self.protocol.doc.model.label_of(node))
                        .map(str::to_owned)
                });
            (
                name,
                vec![ReferenceColumnInput {
                    column_name: selected.column.clone(),
                    finetype_label: selected.label.clone(),
                    storage_type: selected.storage.clone(),
                }],
            )
        } else {
            (None, Vec::new())
        };

        let Some(table_name) = table_name else {
            self.charts.inspector_reference_joins.set(Vec::new(), None);
            return BTreeMap::new();
        };
        if cols.is_empty() {
            self.charts.inspector_reference_joins.set(Vec::new(), None);
            return BTreeMap::new();
        }

        let parquet_fallback = self.data_file_to_reload().filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("parquet"))
        });
        let by_col = self.reference_suggestions_for_held_table(
            ctx,
            &table_name,
            cols,
            parquet_fallback.as_deref(),
        );

        let selected_items = self
            .charts
            .doc
            .selected_column()
            .and_then(|col| by_col.get(&col.column).cloned())
            .unwrap_or_default();
        let undo_label = self
            .active_reference_protocol_dir()
            .and_then(|d| self.reference_undo_label_for(&d));
        self.charts
            .inspector_reference_joins
            .set(selected_items, undo_label);
        by_col
    }

    /// Consume any Join or Undo click emitted by the Column section of
    /// [`crate::inspector::InspectorPane`] on the last frame.
    pub(super) fn take_inspector_reference_join(&mut self, ctx: &egui::Context) {
        let Some(action) = self.charts.inspector_reference_joins.take_chosen() else {
            return;
        };
        match action {
            crate::reference_joins::ReferenceJoinAction::Accept(req) => {
                if let Some(dir) = self.active_reference_protocol_dir() {
                    self.request_reference_join(ctx, dir, *req);
                }
            }
            crate::reference_joins::ReferenceJoinAction::Undo => {
                self.undo_last_reference_join(ctx);
            }
        }
    }

    /// Lines drawn by the Column inspector's Reference joins block on the last
    /// frame (test hook).
    #[must_use]
    pub fn column_inspector_reference_lines(&self) -> Vec<String> {
        self.charts.inspector_reference_joins.drawn_lines()
    }
}
