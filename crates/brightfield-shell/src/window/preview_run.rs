//! **A node no run has reached runs on its own, as a preview.** When the
//! window moves to a node the Protocol's last run did not make, it runs the
//! Protocol on a worker as a preview ([`crate::node_preview::preview_plan`]
//! says how), and the move completes when the run lands: the node's rows are
//! read from the run's folder, the Protocol's own for a plain preview and a
//! scratch copy for a sample.
//!
//! **One at a time.** A window runs one preview. A move to another node while
//! it runs waits for it, and so does a move while the analyst's own run of the
//! folder is going: when either lands, the node is asked for again, and may
//! simply be reached. The canvas leaving the node stops the wait, never the
//! run. A preview that failed, or a node a preview ran for and still did not
//! make, is not run again until the canvas leaves the node or a run lands.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::node_preview::{preview_plan, sample_run, PreviewPlan, Upstream};
use crate::run::Runner;

use super::{AssetId, MeridianApp};

/// What the pane of a node no run reached says while the window previews it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PreviewPane {
    /// A preview runs, or the move waits for a run that is going.
    Running,
    /// The preview did not finish, and says why.
    Failed(String),
    /// A fetched source is not rows a sample can read; its URL.
    CannotSample(String),
    /// A step the node stands on reads a secret, so no preview runs it: the analyst's Run does,
    /// asking for the secrets first ([`crate::secret_check::NEEDS_SECRETS_PREVIEW`]).
    NeedsSecrets,
    /// A step the node stands on reaches a server database, so no preview runs it: the
    /// explorer's Run does.
    ReadsServer(String),
}

/// Why a preview landed without a run to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Stopped {
    /// The run failed, or could not start, and says why.
    Failed(String),
    /// A step it would run reads a secret, so it did not run.
    NeedsSecrets,
}

impl From<String> for Stopped {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

/// A finished preview's folder: the one whose database holds its run.
pub(super) struct Landed {
    folder: PathBuf,
    /// The scratch folder a sample's copy is under, removed with this.
    scratch: Option<tempfile::TempDir>,
}

impl Landed {
    /// The folder whose database holds the run.
    pub(super) fn folder(&self) -> &Path {
        &self.folder
    }
}

impl Drop for Landed {
    /// A sample's copy whose manifest names no database ran into one arc
    /// keeps for the copy's folder, outside it; it goes with the copy.
    fn drop(&mut self) {
        if self.scratch.is_none() {
            return;
        }
        let Ok(manifest) = arc::spec::Manifest::load(&self.folder) else {
            return;
        };
        if manifest.db.is_some() {
            return;
        }
        if let Ok(db) = manifest.db_path(&self.folder) {
            let mut wal = db.clone().into_os_string();
            wal.push(".wal");
            let _ = std::fs::remove_file(&db);
            let _ = std::fs::remove_file(PathBuf::from(wal));
        }
    }
}

/// A preview under way on a worker.
struct PreviewJob {
    node: AssetId,
    dir: PathBuf,
    /// The URLs a sample reads, or `None` for a run in the Protocol's folder.
    sample: Option<Vec<String>>,
    outcome: Receiver<Result<Landed, Stopped>>,
}

/// The window's previews of nodes no run reached.
#[derive(Default)]
pub(super) struct NodePreview {
    job: Option<PreviewJob>,
    /// What the pane of a node no run reached says, and of which node.
    shown: Option<(AssetId, PreviewPane)>,
    /// A sample that landed for the node the canvas is on, read by the move
    /// it completes, with the URLs it sampled.
    landed: Option<(AssetId, Landed, Vec<String>)>,
    /// The node a preview landed for, so a move that still finds no rows for
    /// it does not run another.
    ran_for: Option<AssetId>,
    /// The analyst's Run, asked for while a preview ran in the Protocol's
    /// folder: started when the preview lands, so two runs do not write one
    /// database, and only while the window still holds that folder.
    run_after: Option<(PathBuf, DeferredRun)>,
}

/// Which Run waits for a preview to land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeferredRun {
    /// The Run control's: [`MeridianApp::run_protocol`].
    Run,
    /// *Run in full*'s: [`MeridianApp::run_as_it_stands`].
    AsItStands,
}

impl NodePreview {
    /// Stop a pane that waits for a run of its folder from reading as running, when that run
    /// will not land: a run held for downloaded packs that stopped short. A preview of its own
    /// under way keeps its pane. The node stays latched, so no preview starts a run that would
    /// fail on the same missing pack, and its pane says it has no rows.
    pub(super) fn stop_waiting(&mut self) {
        if self.job.is_none() && matches!(&self.shown, Some((_, PreviewPane::Running))) {
            self.shown = None;
        }
    }

    /// What the pane of `node` says, while the window previews it.
    pub(super) fn pane_of(&self, node: &AssetId) -> Option<&PreviewPane> {
        self.shown
            .as_ref()
            .filter(|(shown, _)| shown == node)
            .map(|(_, pane)| pane)
    }

    /// Whether a preview run has already finished for `node` while the canvas
    /// stayed on it, meaning any close question for leaving the previous view
    /// was already settled before the preview started.
    pub(super) fn has_ran_for(&self, node: &AssetId) -> bool {
        self.ran_for.as_ref() == Some(node)
    }

    /// The sample that landed for `node`, taken to read its rows.
    pub(super) fn take_landed(&mut self, node: &AssetId) -> Option<(Landed, Vec<String>)> {
        match self.landed.take() {
            Some((at, landed, urls)) if &at == node => Some((landed, urls)),
            _ => None,
        }
    }

    /// Forget what was latched for nodes other than `node`, or for any node
    /// with `None`: the canvas left them.
    pub(super) fn left_for(&mut self, node: Option<&AssetId>) {
        let other = |at: &AssetId| node != Some(at);
        if self.shown.as_ref().is_some_and(|(at, _)| other(at)) {
            self.shown = None;
        }
        if self.ran_for.as_ref().is_some_and(other) {
            self.ran_for = None;
        }
        if self.landed.as_ref().is_some_and(|(at, ..)| other(at)) {
            self.landed = None;
        }
    }

    /// Forget each latched failure and finished preview, as a run landing
    /// does: what the folder holds has changed.
    pub(super) fn run_landed(&mut self) {
        self.ran_for = None;
        if !matches!(self.shown, Some((_, PreviewPane::Running))) {
            self.shown = None;
        }
    }

    /// The move to `node` went ahead, or its rows said why they could not be
    /// read: its pane says nothing of a preview.
    pub(super) fn settled(&mut self, node: &AssetId) {
        if self.shown.as_ref().is_some_and(|(at, _)| at == node) {
            self.shown = None;
        }
    }

    /// Whether a preview runs in the Protocol folder `dir` itself.
    pub(super) fn runs_in(&self, dir: &Path) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| job.sample.is_none() && job.dir == dir)
    }

    /// Hold the analyst's Run of the folder `dir` until the preview in it
    /// lands.
    pub(super) fn run_after_it(&mut self, dir: &Path, run: DeferredRun) {
        self.run_after = Some((dir.to_path_buf(), run));
    }

    /// Drop any landed sample copy immediately: called as the window closes so
    /// its scratch folder and any external database arc made for it go at once.
    pub(super) fn clear_landed(&mut self) {
        self.landed = None;
    }

    /// A document arrived: a Run asked for over the one before it is not this
    /// one's to start.
    pub(super) fn document_changed(&mut self) {
        self.left_for(None);
        self.run_after = None;
    }
}

/// Run `runner` on the Protocol in `dir` on a worker, as a sample of the
/// sources it fetches when `sample`, and wake `ctx` when it lands.
fn spawn(
    ctx: &egui::Context,
    runner: Runner,
    dir: PathBuf,
    sample: Option<Upstream>,
) -> Receiver<Result<Landed, Stopped>> {
    let (tx, outcome) = mpsc::channel();
    let wake = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("node-preview".to_string())
        .stack_size(super::WORKER_STACK_BYTES)
        .spawn(move || {
            // Wake the window however the worker exits, including on a panic,
            // so a close waiting on this preview never hangs on an unpolled frame.
            struct Wake(egui::Context);
            impl Drop for Wake {
                fn drop(&mut self) {
                    self.0.request_repaint();
                }
            }
            let _wake = Wake(wake);
            // Declared after `_wake` so `tx` drops before `_wake` requests a
            // repaint, ensuring the woken frame sees the sent answer or a
            // disconnected channel rather than an empty one.
            let tx = tx;
            // A preview never runs a step that reads a secret: no Keychain value is read and no
            // authenticated call is made until the analyst presses Run.
            let reads_secrets = match &sample {
                Some(needs) => crate::secret_check::sample_needs_secrets(&dir, needs),
                None => crate::secret_check::preview_needs_secrets(&runner, &dir),
            };
            if reads_secrets {
                tx.send(Err(Stopped::NeedsSecrets)).ok();
                return;
            }
            let landed = if let Some(needs) = sample {
                tempfile::Builder::new()
                    .prefix("brightfield-sample-")
                    .tempdir()
                    .map_err(|e| format!("Could not create a folder to sample in: {e}"))
                    .and_then(|scratch| {
                        let folder = sample_run(&dir, &runner, scratch.path(), &needs)?;
                        Ok(Landed {
                            folder,
                            scratch: Some(scratch),
                        })
                    })
            } else {
                // One writer of the folder's database at a time, as the preview an
                // open runs takes it. Acquire the run gate first while holding no
                // locks so StepPane previews stop and yield without deadlocking.
                let db = arc::spec::protocol_db_path(&dir).unwrap_or_else(|_| dir.clone());
                let _run_guard = brightfield_engine::ProtocolDbGate::for_db(&db).begin_run_guard();
                let _writing = crate::own_files::protocol_database_lock(&dir);
                // Brightfield runs it to show a node, so it is marked as a preview:
                // the door and the ledger do not read it as the analyst's run, and
                // no file is written for them.
                let finished = crate::preview_writes::run(&dir, &runner);
                if finished.succeeded {
                    Ok(Landed {
                        folder: dir.clone(),
                        scratch: None,
                    })
                } else {
                    Err(format!(
                        "The preview run did not finish: {}",
                        super::error_words(&finished.log)
                    ))
                }
            };
            // A failed send is a window that closed or went to another document.
            tx.send(landed.map_err(Stopped::Failed)).ok();
        });
    if let Err(e) = spawned {
        // Send failure is impossible here: `err_outcome` is still held locally.
        let (err_tx, err_outcome) = mpsc::channel();
        let _ = err_tx.send(Err(Stopped::Failed(format!(
            "Could not start the preview: {e}"
        ))));
        ctx.request_repaint();
        return err_outcome;
    }
    outcome
}

impl MeridianApp {
    /// Whether a preview of a node no run reached is under way. A test hook.
    #[must_use]
    pub fn node_preview_running(&self) -> bool {
        self.node_preview.job.is_some()
    }

    /// **Preview `node`, which no run has reached**, in the Protocol folder
    /// `dir`: start its run, or wait for the one going, or say why the window
    /// does neither. Nothing starts for a node already latched.
    pub(super) fn preview_unreached(&mut self, ctx: &egui::Context, dir: &Path, node: &AssetId) {
        // A window closing or waiting for runs to land starts no new preview.
        if self.closing || self.close_after_runs {
            return;
        }
        // A step that writes a file makes no table a run could show, and only
        // the analyst's Run writes the file
        // (`a_chart_over_an_export_is_refused_and_writes_nothing`).
        if self.protocol.doc.model.exporting_step(node).is_some() {
            return;
        }
        let preview = &mut self.node_preview;
        // A preview ran for it and did not make it: its grid has no rows.
        if preview.ran_for.as_ref() == Some(node) {
            preview.shown = None;
            return;
        }
        // A failure, or a source no sample reads, stands until the canvas
        // leaves the node or a run lands.
        if preview
            .pane_of(node)
            .is_some_and(|pane| *pane != PreviewPane::Running)
        {
            return;
        }
        // One preview at a time, and none beside the analyst's own run or an add
        // of sources to the folder, which runs the Protocol too: the move waits, and is asked
        // for again when the run lands.
        if preview.job.is_some() || self.runs_folder(dir) {
            self.node_preview.shown = Some((node.clone(), PreviewPane::Running));
            return;
        }
        // A Protocol that may not run, or a window with nothing to run it,
        // previews nothing: the grid says the node has no rows.
        let refused = self.restricted.is_some()
            || self.held_untrusted().is_some()
            || crate::beyond_edition::of_folder(dir, crate::edition::current()).is_some();
        let Some(runner) = self.runner.clone().filter(|_| !refused) else {
            return;
        };
        let Ok(manifest) = arc::spec::Manifest::load(dir) else {
            return;
        };
        let needs = self.protocol.doc.model.upstream_of(node);
        let sample = match preview_plan(dir, &manifest, &needs) {
            PreviewPlan::CannotSample { source } => {
                self.node_preview.shown = Some((node.clone(), PreviewPane::CannotSample(source)));
                return;
            }
            PreviewPlan::ReadsServer { connection } => {
                self.node_preview.shown =
                    Some((node.clone(), PreviewPane::ReadsServer(connection)));
                return;
            }
            PreviewPlan::Run => None,
            PreviewPlan::Sample { fetches } => Some(fetches),
            // A copy with no source sampled: its rows are whole.
            PreviewPlan::Isolated => Some(Vec::new()),
        };
        let outcome = spawn(
            ctx,
            runner,
            dir.to_path_buf(),
            sample.is_some().then_some(needs),
        );
        self.node_preview.job = Some(PreviewJob {
            node: node.clone(),
            dir: dir.to_path_buf(),
            sample,
            outcome,
        });
        self.node_preview.shown = Some((node.clone(), PreviewPane::Running));
        ctx.request_repaint();
    }

    /// **Land the preview that has finished**, at the head of a frame. A
    /// plain preview's record is taken on by the Protocol, which then reads
    /// *last preview*. When the canvas is still on the node it ran for, the
    /// node is asked for again, and the move reads its rows from the run's
    /// folder; a failure is said in its pane instead. A node that waited for
    /// the preview is asked for again too.
    pub(super) fn poll_node_preview(&mut self, ctx: &egui::Context) {
        let Some(job) = self.node_preview.job.as_ref() else {
            return;
        };
        let result = match job.outcome.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Stopped::Failed(
                "The preview stopped without an answer".to_string(),
            )),
        };
        let Some(job) = self.node_preview.job.take() else {
            return;
        };
        // A run wrote a record, so the door reads its rows' run states again.
        self.door_runs.clear();
        self.bump_step_values_revision();
        self.step_pane.snap_revision = self.step_pane.snap_revision.wrapping_add(1);
        let holds_folder = self
            .protocol
            .doc
            .model
            .source()
            .is_some_and(|source| source.dir == job.dir);
        if job.sample.is_none() && holds_folder {
            self.protocol.doc.model.adopt_newest_run(&job.dir);
            self.say_possible_copies();
        }
        if holds_folder {
            if let super::CanvasHolds::Step { step } = self.canvas_holds.clone() {
                self.schedule_preview_ask(ctx, &step, std::time::Duration::ZERO, None);
            }
        }
        let wanted = self
            .node_the_canvas_wants()
            .is_some_and(|target| target.table() == &job.node);
        match result {
            Ok(landed) if wanted => {
                if self.charts.doc.has_unsaved_work()
                    && self.save_parked_node.as_ref() == Some(&job.node)
                {
                    self.save_parked_node = None;
                    self.put_the_canvas_back(&job.node);
                } else {
                    if let Some(urls) = job.sample {
                        self.node_preview.landed = Some((job.node.clone(), landed, urls));
                    }
                    self.node_preview.ran_for = Some(job.node);
                    self.unreached = None;
                }
            }
            Err(Stopped::Failed(reason)) if wanted => {
                eprintln!("the preview of {} did not finish: {reason}", job.node);
                self.node_preview.shown = Some((job.node, PreviewPane::Failed(reason)));
            }
            Err(Stopped::NeedsSecrets) if wanted => {
                self.node_preview.shown = Some((job.node, PreviewPane::NeedsSecrets));
            }
            // The canvas left the node: its wait is over, and a node that
            // waited for this run is asked for again.
            _ => self.unreached = None,
        }
        if let Some((dir, run)) = self.node_preview.run_after.take() {
            // A window already closing or waiting to close does not start a
            // brand-new deferred run once the preview lands.
            if !self.closing && !self.close_after_runs {
                let holds = self
                    .protocol
                    .doc
                    .model
                    .source()
                    .is_some_and(|source| source.dir == dir);
                match run {
                    DeferredRun::Run if holds => {
                        self.run_protocol_as_it_is(ctx);
                    }
                    DeferredRun::AsItStands if holds => {
                        self.run_as_it_stands(ctx);
                    }
                    _ => {}
                }
            }
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::{NodePreview, PreviewPane};

    #[test]
    fn a_pane_waiting_on_a_run_that_will_not_land_stops_reading_as_running() {
        let mut preview = NodePreview {
            shown: Some(("tally".into(), PreviewPane::Running)),
            ..NodePreview::default()
        };
        preview.stop_waiting();
        assert_eq!(preview.pane_of(&"tally".to_string()), None);
    }

    #[test]
    fn a_pane_that_says_why_a_preview_failed_keeps_saying_it() {
        let mut preview = NodePreview {
            shown: Some(("tally".into(), PreviewPane::Failed("no pack".into()))),
            ..NodePreview::default()
        };
        preview.stop_waiting();
        assert_eq!(
            preview.pane_of(&"tally".to_string()),
            Some(&PreviewPane::Failed("no pack".into()))
        );
    }
}
