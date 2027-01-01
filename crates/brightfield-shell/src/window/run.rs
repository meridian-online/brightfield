//! Running a Protocol: what Run writes and starts, the runs the window is waiting on and their
//! progress, when the Protocol last ran and its run state, and landing a finished run.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use brightfield_workbench::RunState;
use meridian_egui::{Notification, NotificationId, Severity, Toast};

use crate::panel_tiles::PanelTiles;

use super::model_pane::ModelDoc;
use super::{
    asset_gate, display_name, preview_run, secret_gate, Ask, MeridianApp, PendingLanding,
    RESTRICTED_BANNER, RUN_IN_FULL_REFUSED,
};

/// A run of a Protocol, started from this window and not yet finished.
///
/// **Which Protocol it is for is part of the latch**, and it is read every time
/// the latch is: the ledger strip's control reads *running* only over the
/// document the run is of, and a run that finishes after the window has moved
/// to another document lands on nothing. That is identity rather than a list
/// of call sites that clear the latch, for the reason `documents_changed`
/// gives about the fetch latch — and unlike a fetch, a run that is not landed
/// is not lost: `arc` wrote its record beside the spec, and the next open of
/// that file reads it.
///
/// The window keeps one per folder it is running, not one in all: a reader
/// who takes a second shipped start while the first runs leaves the first's
/// run going, and coming back to the first finds it rather than starting a
/// second `arc` over the folder it is writing.
pub(super) struct PendingRun {
    /// The worker waiting on the runner.
    pub(super) run: crate::run::Run,
    /// The name of the Protocol being run. With [`crate::run::Run::dir`], the
    /// identity a document is compared against.
    protocol: String,
    /// The URLs the Protocol's `http_fetch` steps fetch, read when the run
    /// began: what the panel tiles name while it runs.
    pub(super) fetching: Vec<String>,
    /// Whether this is a shipped Protocol start's run, the only kind whose
    /// failure removes the database it left: a shipped folder is the
    /// binary's own and runs again from nothing, where a reader's Protocol
    /// keeps the tables its earlier runs made.
    pub(super) shipped: bool,
    /// The live stream `arc` writes beside the record as each step finishes, once
    /// [`crate::run::live_stream`] has found it: what [`MeridianApp::run_progress`] reads.
    stream: Option<brightfield_protocol::stream::StreamReader>,
    /// Steps from [`Self::stream`] already turned into console lines.
    reported: BTreeSet<String>,
    /// Each step's console line, in the order the steps finished on the stream.
    step_lines: Vec<String>,
    /// Per-database run guard held from `launch_run` until this run retires,
    /// keeping `StepPane` warm preview attaches out while `arc` holds the DB.
    _db_guard: brightfield_engine::ProtocolRunGuard,
}

/// Read what `arc` has added to `pending`'s live stream since the last frame:
/// find the stream once it is there, read only what was appended, and turn any
/// step that reached a terminal state since the last poll into a console line.
/// Returns `true` when at least one new step line was recorded.
fn follow_stream(pending: &mut PendingRun) -> bool {
    if pending.stream.is_none() {
        pending.stream = pending
            .run
            .earlier_streams()
            .and_then(|earlier| crate::run::live_stream(pending.run.dir(), earlier))
            .map(brightfield_protocol::stream::StreamReader::open);
    }
    let Some(stream) = pending.stream.as_mut() else {
        return false;
    };
    if let Err(e) = stream.poll() {
        eprintln!(
            "could not read the run's stream {}: {e}",
            stream.path().display()
        );
        return false;
    }
    let state = stream.state();
    let mut added = false;
    for step in &state.finished {
        if pending.reported.contains(step) {
            continue;
        }
        let Some(entry) = state.steps.get(step) else {
            continue;
        };
        if let Some(line) = crate::protocol::format_step_line(step, entry) {
            pending.reported.insert(step.clone());
            pending.step_lines.push(line);
            added = true;
        }
    }
    added
}

/// The URLs the `http_fetch` steps of the Protocol in `dir` fetch, read off
/// its manifest, or an empty list for a folder whose manifest will not read.
pub(super) fn fetch_urls_in(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)).map_or_else(
        |_| Vec::new(),
        |manifest| crate::starts::fetch_urls(&manifest),
    )
}

/// The line of a run's `log` that says what went wrong: the last line that carries `error:` as
/// a word of its own (arc's closing `error:` verdict, or the `Binder Error:` that DuckDB gave
/// and arc repeats under it as the cause), without arc's `cause:` label. A line where "error" is
/// only part of a name, such as a step called `error_rates`, is passed over
/// (`the_error_line_is_the_last_that_says_error_as_a_word`). A log with no such line gives its
/// first line with anything on it, and an empty one gives words saying the run printed nothing.
///
/// The banner [`summarise_run_failure`] writes reads this rule too, so one run is not quoted as
/// two different errors.
pub(crate) fn first_error_line(log: &str) -> &str {
    let mut lines = log.lines().map(str::trim).filter(|l| !l.is_empty());
    error_line_index(log)
        .and_then(|at| log.lines().nth(at))
        .map(without_cause_label)
        .or_else(|| lines.next())
        .unwrap_or("it printed nothing")
}

/// [`first_error_line`] as a toast says it after words of its own ("The run of sales failed:"):
/// without an `error:` label at its front, which after those words says the same thing twice
/// (`a_toast_quotes_the_error_line_without_its_label`).
pub(crate) fn error_words(log: &str) -> &str {
    let line = first_error_line(log);
    let unlabelled = line
        .get(.."error:".len())
        .filter(|label| label.eq_ignore_ascii_case("error:"))
        .map(|label| line[label.len()..].trim_start())
        .filter(|rest| !rest.is_empty());
    unlabelled.unwrap_or(line)
}

/// The index, among `log`'s lines, of the line [`first_error_line`] quotes, when one carries
/// `error:` as a word.
fn error_line_index(log: &str) -> Option<usize> {
    log.lines()
        .enumerate()
        .filter(|(_, line)| carries_word(line, "error", true))
        .map(|(at, _)| at)
        .last()
}

/// `line` trimmed, and without the `cause:` label arc puts before the reason under its verdict.
fn without_cause_label(line: &str) -> &str {
    let line = line.trim();
    line.strip_prefix("cause:").map_or(line, str::trim)
}

/// Whether `line` carries `word`, in either case, as a word of its own: no letter, digit or
/// underscore beside it, and with `then_colon` a colon straight after it.
fn carries_word(line: &str, word: &str, then_colon: bool) -> bool {
    let lower = line.to_ascii_lowercase();
    let part_of_a_name = |c: char| c.is_alphanumeric() || c == '_';
    lower.match_indices(word).any(|(at, found)| {
        let before = lower[..at].chars().next_back();
        let after = lower[at + found.len()..].chars().next();
        !before.is_some_and(part_of_a_name)
            && if then_colon {
                after == Some(':')
            } else {
                !after.is_some_and(part_of_a_name)
            }
    })
}

/// The most characters of one quoted log line a run-failure banner shows.
const FAILURE_LINE_CHARS: usize = 120;

/// What a failed run's banner says of its `log`, in two lines at most, each cut to
/// [`FAILURE_LINE_CHARS`] characters, so a long log makes no banner taller than the window: the
/// line [`first_error_line`] picks, under the line that names the failed step when one is above
/// it. When that line is arc's verdict with a `cause:` line straight under it, the cause is the
/// second line and the step line is left out, since the verdict names the step
/// (`a_cause_that_does_not_say_error_is_still_quoted`). With `run_log_key`, the keystroke that
/// opens the console, a last line points to the Run log; a view that cannot open the Run log
/// passes `None`, and is given no such line.
pub(crate) fn summarise_run_failure(log: &str, run_log_key: Option<&str>) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let mut quoted: Vec<&str> = Vec::new();
    match error_line_index(log) {
        Some(at) => {
            let step = lines[..at]
                .iter()
                .rev()
                .find(|line| carries_word(line, "failed", false));
            let cause = lines
                .get(at + 1)
                .map(|line| line.trim())
                .filter(|line| line.starts_with("cause:"));
            // arc's verdict names the failed step, so with a cause under it the step line is
            // the one left out.
            if cause.is_none() {
                quoted.extend(step.map(|line| line.trim()));
            }
            quoted.push(without_cause_label(lines[at]));
            quoted.extend(cause);
        }
        None => quoted.push(first_error_line(log)),
    }
    let mut said: Vec<String> = quoted.into_iter().map(as_banner_line).collect();
    if let Some(key) = run_log_key {
        said.push(format!("Open the Run log ({key}) for full details."));
    }
    said.join("\n")
}

/// A quoted log `line` as a banner prints it: opening with a capital, and cut to
/// [`FAILURE_LINE_CHARS`] characters with an ellipsis where it ran longer.
fn as_banner_line(line: &str) -> String {
    let mut chars = line.chars();
    let mut said: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    };
    if said.chars().count() > FAILURE_LINE_CHARS {
        said = said.chars().take(FAILURE_LINE_CHARS - 1).collect();
        said.push('\u{2026}');
    }
    said
}

/// Classify a finished Protocol Run into its telemetry outcome, optional
/// allowlisted failing operator, and optional structured failure kind without
/// scanning free-text logs (`protocol_run_classification_uses_structured_signals`).
pub(super) fn classify_protocol_run_outcome(
    dir: &std::path::Path,
    finished: &crate::run::Finished,
    contract: Option<&brightfield_protocol::Contract>,
) -> (
    crate::telemetry::events::ProtocolRunOutcome,
    Option<&'static str>,
    Option<crate::telemetry::events::ProtocolRunFailureKind>,
) {
    use crate::telemetry::events::{
        classify_operator_kind, ProtocolRunFailureKind, ProtocolRunOutcome,
    };
    use brightfield_protocol::contract::{StepKind, StepState};

    if finished.succeeded && finished.record.is_some() {
        return (ProtocolRunOutcome::Succeeded, None, None);
    }

    let failed_step =
        contract.and_then(|c| c.steps.iter().find(|s| s.status.state == StepState::Failed));
    let failing_operator = failed_step.map(|step| {
        let raw = step.op_name().unwrap_or(match step.kind {
            StepKind::Sql => "sql",
            StepKind::Op => "other",
            StepKind::Command => "command",
            StepKind::Hook => "hook",
            StepKind::Check
            | StepKind::Measure
            | StepKind::Block
            | StepKind::Wait
            | StepKind::Unknown => "other",
        });
        classify_operator_kind(raw)
    });

    let failure_kind = if crate::refusal::refusal_in_run(finished).is_some() {
        ProtocolRunFailureKind::SandboxRefused
    } else if failed_step.is_some() {
        ProtocolRunFailureKind::StepFailed
    } else if finished.record.is_none() {
        if dir.join("arcform.yaml").is_file() {
            // Asked first, as it reads past a step whose operator arc does not know, which arc's
            // own load refuses: a Protocol held back for that is refused, not malformed.
            if crate::beyond_edition::of_folder(dir, crate::edition::current()).is_some() {
                ProtocolRunFailureKind::EditionRefused
            } else if brightfield_protocol::Manifest::load(dir).is_err() {
                ProtocolRunFailureKind::ManifestInvalid
            } else if crate::trust::revoked_and_untrusted(dir) {
                ProtocolRunFailureKind::Untrusted
            } else {
                ProtocolRunFailureKind::RunnerError
            }
        } else {
            ProtocolRunFailureKind::RunnerError
        }
    } else {
        ProtocolRunFailureKind::Other
    };

    (
        ProtocolRunOutcome::Failed,
        failing_operator,
        Some(failure_kind),
    )
}

/// What the status band says when Run is pressed with a step's edit open
/// while a run of the Protocol is under way: the edit stays open and unsaved.
#[must_use]
pub fn edit_waits_for_run() -> String {
    format!(
        "A run is under way with this step as it was saved. {} to keep the edit, or press Run \
         again once it finishes.",
        crate::inspector::save_words()
    )
}

impl MeridianApp {
    /// The `open-run-log` keystroke as a keycap draws it on this host, which a run-failure
    /// banner gives as the way to the Run log; `None` when the registry binds no key to it. It
    /// is that command's key and not the console's own, which puts an open console away and
    /// opens a closed one on whichever tab it last showed
    /// (`the_key_a_failed_run_names_opens_the_run_log_over_another_tab`).
    fn run_log_key(&self) -> Option<String> {
        self.console_tab_bindings
            .iter()
            .find(|(_, verb)| *verb == "open-run-log")
            .map(|(keys, _)| crate::inspector::key_label(keys))
    }

    /// The run state **this window** was last seen in — what a Protocols row
    /// draws beside the name.
    ///
    /// The window's, not the opened start's, and that is the difference that
    /// stops the front door's Protocols heading lying. A window is one
    /// Protocol whose panes may be a chart, a grid or the asset graph, so the
    /// run state of the row it leaves behind is the run state of that
    /// Protocol: whatever the run contract behind this window recorded, folded
    /// by [`crate::protocol::ProtocolModel::recorded_run_state`]. Reading it off the start
    /// instead answered [`RunState::NeverRun`] whenever a chart start opened
    /// it — including a chart opened into a window whose protocol *had*
    /// run, where the row then contradicted the window it came from.
    ///
    /// A window with no protocol behind it folds to
    /// [`RunState::NeverRun`] anyway, which is the honest answer for a
    /// Protocol that has not been run: a chart's tables are materialised by the
    /// engine as it composes and no run contract is written, so there is no
    /// run to report, and reporting one would be the shell computing what the
    /// engine is the thing that computes.
    ///
    /// While a refusal stands it is not [`RunState::Fresh`]: the Protocol is drawn without what
    /// was refused, so it is not shown as complete, and a record that says fresh is shown as
    /// [`RunState::Failed`] until the refusal is lifted.
    pub(super) fn recorded_run_state(&self) -> RunState {
        match self.protocol.doc.model.recorded_run_state() {
            RunState::Fresh if !self.refused.is_empty() => RunState::Failed,
            state => state,
        }
    }

    /// The run state this window records for its Protocol's Recents row, which is where a
    /// Protocol is shown as fresh: not fresh while [`Self::refused`] holds a refusal.
    #[must_use]
    pub fn shown_run_state(&self) -> RunState {
        self.recorded_run_state()
    }

    /// [`Self::run_protocol`] over a trusted Protocol opened through arc's
    /// reading with no table held: records any pending unsaved steps first (as
    /// Save does), then runs `arc run` on its folder. The landed run reloads
    /// the Protocol through arc's reading.
    fn run_reading_protocol(&mut self, ctx: &egui::Context, dir: PathBuf, name: String) -> bool {
        if self.run_in_progress() || self.runs_folder(&dir) {
            return true;
        }
        if self.node_preview.runs_in(&dir) {
            self.node_preview
                .run_after_it(&dir, preview_run::DeferredRun::Run);
            return true;
        }
        let banner = NotificationId::new("run-protocol");
        if self.runner.is_none() {
            let body = "Brightfield cannot run Protocols in this window.";
            eprintln!("could not run the Protocol: {body}");
            self.note_run_not_started();
            self.notifications.raise(
                Notification::new(banner, Severity::Error, "Could not run this Protocol")
                    .body(body),
            );
            ctx.request_repaint();
            return false;
        }
        let recorded = self.record_pending();
        self.refusal_title = None;
        if self.charts.doc.take_pending_settled() {
            self.casual_file_drop = false;
            self.adopt_saved_protocol();
        }
        if let Err(e) = recorded {
            eprintln!("could not run the Protocol: {e}");
            self.note_run_not_started();
            self.notifications.raise(
                Notification::new(banner, Severity::Error, "Could not run this Protocol").body(e),
            );
            ctx.request_repaint();
            return false;
        }
        self.notifications.dismiss(banner);
        self.gate_run(ctx, dir, name, asset_gate::RunKind::Document)
    }

    /// [`Self::run_protocol`] over a Protocol whose panels the window holds
    /// as tiles: `arc run` on its folder as written, since the agent wrote
    /// the folder and the window does not write its spec first, as it does
    /// for one of its own. The tiles reload when the run lands.
    pub(super) fn run_panel_protocol(&mut self, ctx: &egui::Context) -> bool {
        self.run_panels_as(ctx, asset_gate::RunKind::Panel)
    }

    /// [`Self::run_panel_protocol`] as `kind`: the reader's own Run, or a shipped start's first.
    pub(super) fn run_panels_as(&mut self, ctx: &egui::Context, kind: asset_gate::RunKind) -> bool {
        let banner = NotificationId::new("run-protocol");
        let Some((dir, name)) = self
            .tiles
            .as_ref()
            .map(|t| (t.dir().to_path_buf(), t.name().to_string()))
        else {
            eprintln!("could not run the Protocol: none is open");
            self.notifications.raise(
                Notification::new(banner, Severity::Warning, "Could not run this Protocol")
                    .body("No Protocol is open in this window. Open one, then run it."),
            );
            ctx.request_repaint();
            return false;
        };
        if self.run_in_progress() || self.runs_folder(&dir) {
            return true;
        }
        if self.runner.is_none() {
            eprintln!("could not run the Protocol: no runner");
            self.note_run_not_started();
            self.notifications.raise(
                Notification::new(banner, Severity::Error, "Could not run this Protocol")
                    .body("Brightfield cannot run Protocols in this window."),
            );
            return false;
        }
        self.notifications.dismiss(banner);
        self.gate_run(ctx, dir, name, kind)
    }

    /// Connections in `manifest` that Brightfield must attach read-only on Run.
    ///
    /// Fails closed when `databases.json` could not be loaded at startup:
    /// `manifest`'s connections are attached read-only so a saved database
    /// whose `allow_writing` is off is not attached writable silently
    /// (`corrupt_databases_json_fails_closed_and_model_pane_enforces_read_only`
    /// in `tests/databases.rs`).
    pub(super) fn read_only_connections_for(
        &self,
        dir: &Path,
        manifest: &arc::spec::Manifest,
    ) -> Vec<String> {
        if self.saved_databases_load_error.is_some() {
            return manifest.connections.keys().cloned().collect();
        }
        self.saved_databases
            .read_only_connections_for_run(dir, manifest)
    }

    /// Hand the Protocol `protocol` in `dir` to the runner on a worker the private `poll_run`
    /// lands, once [`asset_gate`] has the downloaded packs its steps read: the end of
    /// [`Self::run_protocol`], [`Self::run_as_it_stands`] and a panel Protocol's Run. A window
    /// with no runner starts nothing; the caller checked for one.
    pub(super) fn launch_run(
        &mut self,
        ctx: &egui::Context,
        dir: PathBuf,
        protocol: String,
        kind: asset_gate::RunKind,
        once: secret_gate::OnceSecrets,
    ) {
        if self.runner.is_none() {
            return;
        }
        // Ensure no background JoinProfileWorker or ReferenceMatchWorker query
        // holds a read-only lock on this Protocol's DuckDB file before `arc run`
        // opens it for writing.
        self.join_workbench.worker.drain_dir(&dir);
        self.reference_joins.drain_dir(&dir);
        // Refresh saved databases from disk under lock so another Brightfield
        // process turning off `allow_writing` takes effect immediately; fail
        // closed if the refreshed index cannot be read, and clear a transient
        // load error once the file reads cleanly again.
        self.refresh_saved_databases();
        // Snapshot `arcform.yaml` bytes once, parse the manifest from those exact
        // bytes, and pass them to `Run` so the worker rejects the run if the file
        // changes while waiting on the cross-process run lock or DuckDB reads.
        let manifest_bytes = std::fs::read(dir.join(arc::spec::MANIFEST_FILENAME)).ok();
        let loaded_manifest = manifest_bytes
            .as_deref()
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|s| arc::spec::Manifest::from_yaml_str(s).ok());
        let read_only_connections = loaded_manifest
            .as_ref()
            .map(|manifest| self.read_only_connections_for(&dir, manifest))
            .unwrap_or_default();
        if let (Some(err), Some(manifest)) = (
            self.saved_databases_load_error.as_deref(),
            loaded_manifest.as_ref(),
        ) {
            if !manifest.connections.is_empty() {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new("saved-databases-load"),
                        Severity::Warning,
                        "Saved databases could not be loaded",
                    )
                    .body(format!(
                        "{err} All database connections were attached read-only for this run."
                    )),
                );
            }
        }

        // Resolve any explicit Keychain bindings recorded for this Protocol before touching run
        // log or tile reload state, skipping Keychain when no bindings exist. Fail closed if
        // resolving bound secrets errors so the previous log survives, `last_run` reports a
        // failed attempt, and the run does not start without bound credentials.
        let mut bound_secrets = if self.credentials_load_error.is_none()
            && self.credentials_vault.bindings_for_protocol(&dir).is_some()
        {
            match loaded_manifest.as_ref() {
                Some(manifest) => match self.credentials_vault.resolve_bound_secrets_for_run(
                    &dir,
                    manifest,
                    &self.saved_databases,
                ) {
                    Ok(secrets) => secrets,
                    Err(err) => {
                        self.unrecorded_failures
                            .insert(dir.clone(), chrono::Local::now());
                        self.notifications.raise(
                            Notification::new(
                                NotificationId::new("run-protocol"),
                                Severity::Error,
                                "Could not read bound credentials for this run",
                            )
                            .body(err.to_string()),
                        );
                        ctx.request_repaint();
                        return;
                    }
                },
                None => std::collections::BTreeMap::new(),
            }
        } else {
            std::collections::BTreeMap::new()
        };
        // Values the Secrets for this run sheet was given for this run only fill what no binding
        // does; the run's stdin carries them and `Run::begin_with_secrets` wipes them once written.
        for (env_var, value) in &once {
            bound_secrets.insert(env_var.clone(), value.as_str().to_string());
        }
        drop(once);
        // A run held for its packs may start after the window moved to another document, whose
        // log and reload it leaves alone
        // (`a_held_run_that_starts_after_another_protocol_opens_leaves_that_protocol_alone`);
        // `land_run` lands a run of a Protocol the window no longer holds on nothing.
        if self.holds_protocol(&dir, &protocol) {
            self.notifications
                .dismiss(NotificationId::new("run-protocol"));
            if kind != asset_gate::RunKind::Document {
                self.drop_panel_tile_open();
                if let Some(tiles) = self.tiles.as_mut() {
                    tiles.cancel_reload();
                }
                self.landing_reload = None;
            }
            self.protocol.doc.model.begin_run_log();
        }
        if self.heads_with_changes_of(&dir, &protocol) {
            self.run_changes = None;
        }
        let Some(runner) = self.runner.as_ref() else {
            return;
        };
        let wake = ctx.clone();
        let fetching = fetch_urls_in(&dir);
        // Acquire the run guard right as `arc` spawns (past Download and
        // Secrets preflight sheets) so waiting on sheets never reports a run.
        let db_path = arc::spec::protocol_db_path(&dir).unwrap_or_else(|_| dir.clone());
        self.model_summary_cache.clear();
        let db_guard = brightfield_engine::ProtocolDbGate::for_db(&db_path).begin_run_guard();
        let run = match kind {
            asset_gate::RunKind::FirstPanel => {
                crate::run::Run::begin_first_with_read_only_for_manifest(
                    runner,
                    &dir,
                    bound_secrets,
                    read_only_connections,
                    manifest_bytes,
                    move || wake.request_repaint(),
                )
            }
            asset_gate::RunKind::Document | asset_gate::RunKind::Panel => {
                crate::run::Run::begin_with_secrets_and_read_only_for_manifest(
                    runner,
                    &dir,
                    bound_secrets,
                    read_only_connections,
                    manifest_bytes,
                    move || wake.request_repaint(),
                )
            }
        };
        self.running.push(PendingRun {
            run,
            protocol,
            fetching,
            shipped: false,
            stream: None,
            reported: BTreeSet::new(),
            step_lines: Vec::new(),
            _db_guard: db_guard,
        });
        ctx.request_repaint();
    }

    /// Whether Run in this window routes through [`crate::model_pane::ModelPane::run_whole`]
    /// rather than [`Self::gate_run`]: the model pane is on the canvas and no table's Protocol
    /// source is held in the grid.
    pub(super) fn runs_through_model_pane(&self) -> bool {
        self.protocol.doc.model.source().is_none()
            && self.model.as_deref().is_some_and(ModelDoc::shown)
    }

    /// **Run the Protocol this window holds** — the `run-protocol` verb, and
    /// what the ledger strip's Run control takes.
    ///
    /// The entry point a test drives and the one the control, the key and the
    /// palette reach through, the arrangement [`Self::save_protocol`] has.
    ///
    /// What it does before it returns is cheap and its failures are the
    /// reader's to see at once: the spec is written where Save writes it,
    /// because `arc run` reads `arcform.yaml` off disk, the applied grid view
    /// and the kept statements are recorded as Save records them (a refusal
    /// is a banner and no run),
    /// and a run is started on
    /// a worker ([`crate::run::Run::begin`]). What it does not do is wait. The
    /// private `poll_run`, at the head of [`Self::draw`], lands the run on the
    /// frame after it finishes, by reloading the document through
    /// [`OneStepProtocol::inputs_with_last_run`](crate::one_step::OneStepProtocol::inputs_with_last_run)
    /// — the function a relaunch opens the file through.
    ///
    /// Answers whether a run of this document is under way when it returns:
    /// `false` for a window with no Protocol source to run (a chart spec, a
    /// shipped start, the front door), for a spec that would not write, and for
    /// a window given no runner, each with a banner; `true` when it
    /// started one, and when one was already running for this document — a
    /// second press while it runs is the same press.
    pub fn run_protocol(&mut self, ctx: &egui::Context) -> bool {
        if self.run_is_refused(ctx) {
            return false;
        }
        if let Some(answer) = self.save_edit_before_run(ctx, true) {
            return answer;
        }
        if let Some(answer) = self.save_dirty_step_sql_before_run(ctx, true) {
            return answer;
        }
        self.run_protocol_as_it_is(ctx)
    }

    /// [`Self::run_protocol`] past its refusals and the save of an open step
    /// edit: what a run deferred behind a preview starts once the preview
    /// lands, so an edit the reader opened after pressing Run is left open.
    pub(super) fn run_protocol_as_it_is(&mut self, ctx: &egui::Context) -> bool {
        if self.run_is_refused(ctx) {
            return false;
        }
        if self.runs_through_model_pane() {
            return self.run_model_protocol(ctx);
        }
        let Some(source) = self.protocol.doc.model.source().cloned() else {
            if let Some((dir, name)) = self.reading_protocol() {
                return self.run_reading_protocol(ctx, dir, name);
            }
            return self.run_panel_protocol(ctx);
        };
        if self.run_in_progress() || self.runs_folder(&source.dir) {
            return true;
        }
        // A preview running in the folder writes the database this run would:
        // the run starts when the preview lands.
        if self.node_preview.runs_in(&source.dir) {
            self.node_preview
                .run_after_it(&source.dir, preview_run::DeferredRun::Run);
            return true;
        }
        let banner = NotificationId::new("run-protocol");
        let refused = |this: &mut Self, body: String| {
            eprintln!("could not run the Protocol: {body}");
            this.note_run_not_started();
            this.notifications.raise(
                Notification::new(banner, Severity::Error, "Could not run this Protocol")
                    .body(body),
            );
            ctx.request_repaint();
            false
        };
        if let Err(e) = self.write_source(&source) {
            return refused(self, e);
        }
        let recorded = self.record_pending();
        // A Run says a refusal under its own title.
        self.refusal_title = None;
        // A part recorded before a refusal is in the folder all the same.
        if self.charts.doc.take_pending_settled() {
            self.casual_file_drop = false;
            self.adopt_saved_protocol();
        }
        if let Err(e) = recorded {
            return refused(self, e);
        }
        self.start_run(ctx, source)
    }

    /// **Run in full**, as the reader asked for it over a sampled node: an
    /// open edit of a saved operator step is saved first, as Run saves it, so
    /// the folder [`Self::run_as_it_stands`] runs holds what the form shows;
    /// one that cannot be saved holds the run, its first fault on the status
    /// band. A run the window starts for its own reasons, such as a preview's
    /// filter box over an unrun step, calls `run_as_it_stands` and leaves an
    /// open edit unsaved. Answers whether a run is under way.
    pub fn run_in_full(&mut self, ctx: &egui::Context) -> bool {
        if self.run_is_refused(ctx) {
            return false;
        }
        // Work no file holds yet refuses Run in full; the edit is left open
        // rather than written by a press that then runs nothing.
        if self.protocol.doc.model.source().is_some() && self.charts.doc.has_pending_protocol_work()
        {
            return self.run_as_it_stands(ctx);
        }
        if let Some(answer) = self.save_edit_before_run(ctx, true) {
            return answer;
        }
        if let Some(answer) = self.save_dirty_step_sql_before_run(ctx, true) {
            return answer;
        }
        self.run_as_it_stands(ctx)
    }

    /// Before a run the reader asked for, with an edit of a saved operator
    /// step or a step's settings open: save it, so the run runs what the form shows. `None` lets
    /// the run go on (saved, or no edit open). `Some(false)` holds it, the
    /// edit's first fault or arc's refusal on the status band and the form
    /// open. `Some(true)` is a press while a run of this Protocol is under
    /// way, which is the same press: the edit stays open and unsaved rather
    /// than rewriting the manifest under that run, and the status band says so
    /// (`run_saves_a_valid_edit_first_and_refuses_an_invalid_one`).
    fn save_edit_before_run(
        &mut self,
        ctx: &egui::Context,
        record_run_failure: bool,
    ) -> Option<bool> {
        let doc = &self.charts.doc;
        let editing = doc
            .making_operator()
            .is_some_and(|m| m.mode == crate::operator_form::OperatorFormMode::Edit);
        let editing_sink = doc.making().is_some_and(|m| m.edits.is_some());
        if !editing && !editing_sink && doc.making_settings().is_none() {
            return None;
        }
        let busy = self.run_in_progress()
            || self
                .editable_protocol_dir()
                .is_some_and(|dir| self.runs_folder(&dir));
        if busy {
            self.say_operation(ctx, edit_waits_for_run());
            return Some(true);
        }
        if (!editing_sink || self.save_sink_edit(ctx))
            && self.save_operator_edit(ctx)
            && self.save_step_settings(ctx)
        {
            None
        } else {
            if record_run_failure {
                self.note_run_not_started();
            }
            Some(false)
        }
    }

    /// **Run the Protocol as its folder holds it**: what *Run in full* takes
    /// over a node whose rows are a sample, or that a sample could not show.
    ///
    /// [`Self::run_protocol`] writes the data file's declaration first, which a
    /// hand-written manifest refuses, and a Protocol that fetches its sources
    /// is one. This leaves the folder's files as they are: with no work
    /// pending to record, its manifest is already what a run should run, so
    /// the run starts on it as `run_protocol`'s does. Work no file holds yet would be left out
    /// of that run, so it is refused, as a move is, until it is saved or
    /// discarded. Answers whether a run of this document is under way.
    pub fn run_as_it_stands(&mut self, ctx: &egui::Context) -> bool {
        if self.run_is_refused(ctx) {
            return false;
        }
        let Some(source) = self.protocol.doc.model.source().cloned() else {
            return self.run_protocol(ctx);
        };
        if self.run_in_progress() || self.runs_folder(&source.dir) {
            return true;
        }
        if self.node_preview.runs_in(&source.dir) {
            self.node_preview
                .run_after_it(&source.dir, preview_run::DeferredRun::AsItStands);
            return true;
        }
        if self.charts.doc.has_pending_protocol_work() {
            self.toasts
                .push(Toast::new(Severity::Warning, RUN_IN_FULL_REFUSED));
            self.note_run_not_started();
            ctx.request_repaint();
            return false;
        }
        self.start_run(ctx, source)
    }

    /// Whether a run of the Protocol this window holds is refused before it
    /// starts, whatever asked for it: its folder is gone, it has a step this
    /// edition cannot run, or it is not trusted. Each says why in a banner.
    pub(super) fn run_is_refused(&mut self, ctx: &egui::Context) -> bool {
        if self.refuse_if_the_folder_is_gone(ctx) {
            return true;
        }
        // A Protocol with a step this edition cannot run runs nothing in it, trusted or not: one
        // held restricted for it, and one a Save just gave such a step.
        let beyond = self
            .held_protocol_dir()
            .and_then(|dir| crate::beyond_edition::of_folder(&dir, crate::edition::current()));
        if let Some(beyond) = beyond {
            let body = format!(
                "{} {}",
                crate::beyond_edition::sentence(&beyond),
                beyond.runs_it()
            );
            eprintln!("could not run the Protocol: {body}");
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Warning,
                    beyond.title(),
                )
                .body(body),
            );
            self.note_run_not_started();
            ctx.request_repaint();
            return true;
        }
        // A Protocol whose trust was taken away while it was open runs nothing either, though a
        // draft kept it on the canvas rather than opening it again restricted.
        if let Some(dir) = self.held_untrusted() {
            let body = format!(
                "You stopped trusting {}, and its steps run once it is trusted again. Open it \
                 again and trust it in the banner over the canvas.",
                display_name(&dir)
            );
            eprintln!("could not run the Protocol: {body}");
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Warning,
                    "Trust this Protocol before running it",
                )
                .body(body),
            );
            self.note_run_not_started();
            ctx.request_repaint();
            return true;
        }
        // A restricted Protocol runs nothing until it is trusted.
        if let Some(restricted) = &self.restricted {
            let body = format!(
                "{} came from {}, and its steps run once it is trusted. Trust this Protocol in \
                 the banner over the canvas.",
                display_name(&restricted.dir),
                restricted.origin
            );
            eprintln!("could not run the Protocol: {body}");
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Warning,
                    "This Protocol cannot run yet",
                )
                .body(body),
            );
            self.note_run_not_started();
            ctx.request_repaint();
            return true;
        }
        false
    }

    /// Start `runner` on `source`'s folder as it is on disk, on a worker the
    /// private `poll_run` lands, once the downloaded packs its steps read are in
    /// ([`asset_gate`]): the end of [`Self::run_protocol`] and of
    /// [`Self::run_as_it_stands`]. Answers whether it started or is held for its packs.
    fn start_run(&mut self, ctx: &egui::Context, source: crate::one_step::OneStepProtocol) -> bool {
        let banner = NotificationId::new("run-protocol");
        if self.runner.is_none() {
            let body = "Brightfield cannot run Protocols in this window.";
            eprintln!("could not run the Protocol: {body}");
            self.note_run_not_started();
            self.notifications.raise(
                Notification::new(banner, Severity::Error, "Could not run this Protocol")
                    .body(body),
            );
            ctx.request_repaint();
            return false;
        }
        self.notifications.dismiss(banner);
        self.gate_run(ctx, source.dir, source.name, asset_gate::RunKind::Document)
    }

    /// Whether a run this window started is under way **for the document it
    /// holds now** — what the ledger strip's control reads.
    ///
    /// `false` while a run of some other Protocol is outstanding: that run is
    /// not this document's, and the control over this document can be taken.
    /// A run held while its downloaded packs are checked or downloaded, or while
    /// its secrets are checked, is under way; one waiting on the Download
    /// confirmation sheet's or Secrets for this run's answer is not.
    #[must_use]
    pub fn run_in_progress(&self) -> bool {
        self.running_here().is_some()
            || self.asset_run_here()
            || self.secret_run_here()
            || self
                .active_reference_protocol_dir()
                .is_some_and(|dir| self.reference_joins.preview_runs_in(&dir))
    }

    /// The run under way for the document this window holds now, if one is.
    pub(super) fn running_here(&self) -> Option<&PendingRun> {
        self.running
            .iter()
            .find(|pending| self.holds_protocol(pending.run.dir(), &pending.protocol))
    }

    /// Whether a run this window started of the Protocol folder `dir` is
    /// still going, whichever document is open: a second run of a folder
    /// would write the database the first is writing. A run held while its
    /// packs are checked or downloaded counts, so a preview waits for it too.
    /// So does an add of sources, which runs the Protocol on its worker: a read
    /// of the database then holds the lock its `arc` needs and fails the add
    /// (`the_window_leaves_the_database_alone_while_sources_are_added`).
    pub(super) fn runs_folder(&self, dir: &std::path::Path) -> bool {
        self.running.iter().any(|pending| pending.run.dir() == dir)
            || self.adding_to(dir)
            || self.asset_runs_folder(dir)
            || self.secret_runs_folder(dir)
            || self.reference_joins.preview_runs_in(dir)
    }

    /// Whether any run this window started has yet to land, whichever
    /// document it was started over. [`Self::run_in_progress`] answers for the
    /// document open now; this one stays `true` after the reader opens
    /// something else, until the private `poll_run` has taken the runs that
    /// finished (`coming_back_to_a_start_whose_run_another_start_interrupted_keeps_its_run`).
    /// A run held while its packs are checked or downloaded, or its secrets checked, counts.
    #[must_use]
    pub fn run_outstanding(&self) -> bool {
        !self.running.is_empty() || self.asset_run_outstanding() || self.secret_work_pending()
    }

    /// Whether a close waits: a run or test run this window started has yet to land, or a held
    /// run's check of its downloaded packs has yet to answer, or a worker is still making a
    /// Protocol or running one through arc for an open, or a node preview run is still in flight,
    /// whether or not the window still wants what it runs. Ending the process under such a worker
    /// would leave a Protocol half made in the Protocols folder, a run or preview record half
    /// written, or a test or sample scratch folder uncleaned. A download of packs does not hold a
    /// close: the close stops it, and `arc` clears what it left half downloaded.
    #[must_use]
    pub fn work_outstanding(&self) -> bool {
        !self.running.is_empty()
            || !self.running_tests.is_empty()
            || self.asset_preflight_outstanding()
            || self.open_writing()
            || self.node_preview_running()
            || self.reference_preview_under_way()
    }

    /// How far the run under way for the document open now has got, read from the live stream
    /// `arc` writes beside its record; `None` while no run of it is under way.
    ///
    /// Before `arc` has written the stream, which it opens as its step loop begins, the run reads
    /// as none done. The total is the Protocol's step count, the number the spine's caption
    /// gives.
    #[must_use]
    pub fn run_progress(&self) -> Option<crate::run::RunProgress> {
        let pending = self.running_here()?;
        let total = self.protocol.doc.model.step_count();
        Some(match &pending.stream {
            Some(stream) => crate::run::progress(stream.state(), total),
            None => crate::run::RunProgress {
                running: None,
                done: 0,
                total,
            },
        })
    }

    fn describe_run_at(&self, at_rfc3339: &str) -> Option<(String, String)> {
        match self.run_clock {
            // Under a fixed clock, a run recorded after it finished at it.
            Some(clock) => {
                let at = chrono::DateTime::parse_from_rfc3339(at_rfc3339).ok()?;
                crate::run::describe_ran(&at.min(clock).to_rfc3339(), clock)
            }
            None => crate::run::describe_ran(at_rfc3339, chrono::Local::now()),
        }
    }

    /// When the last recorded run finished (falling back to when it started),
    /// formatted as `(when, age)` for a ran step's header. Reads the run record
    /// alone, so an unrecorded failed attempt since then does not replace the
    /// time of the run whose table is in the working database.
    pub(super) fn recorded_run_time(&self) -> Option<(String, String)> {
        let run = self.protocol.doc.model.run()?;
        let at = run.finished_at.as_deref().or(run.started_at.as_deref())?;
        self.describe_run_at(at)
    }

    /// What the last run of this Protocol changed in the data, while the canvas is headed by it:
    /// from a run this window took landing well until its sheet is closed, the Protocol runs
    /// again, a preview makes its tables again, or another document opens. `None` over the front
    /// door and the model pane, which draw no such sheet.
    #[must_use]
    pub fn run_changes(&self) -> Option<&crate::run_changes::RunChanges> {
        self.run_changes
            .as_ref()
            .filter(|_| self.draws_the_rails())
            .filter(|changes| self.held_protocol_dir().as_ref() == Some(&changes.dir))
            .filter(|_| {
                let (dir, previews) = &self.run_changes_as_of;
                crate::preview_writes::started_in(dir) == *previews
            })
    }

    /// Where the last frame drew the sheet that says it.
    #[must_use]
    pub const fn run_changes_drawn(&self) -> Option<&crate::run_changes::RunChangesDrawn> {
        self.run_changes_drawn.as_ref()
    }

    /// The quiet line beside that sheet's title, worded from the window's clock.
    pub(super) fn run_changes_note(&self, changes: &crate::run_changes::RunChanges) -> String {
        match &self.run_clock {
            Some(clock) => changes.note(clock),
            None => changes.note(&chrono::Local::now()),
        }
    }

    /// When the Protocol this window holds last ran, and how that run went; `None` when it has
    /// no run to report.
    ///
    /// A run this window took that ended without a record, refused or never started, is the
    /// last run, and it failed: no record says so, so the window does, until a run of the same
    /// folder records one. Otherwise it is the record the window read, its finish time described
    /// by [`crate::run::describe_ran`] and its state the one the window draws.
    #[must_use]
    pub fn last_run(&self) -> Option<crate::run::LastRun> {
        if let Some(at) = self
            .held_protocol_dir()
            .and_then(|dir| self.unrecorded_failures.get(&dir))
        {
            let (when, age) = self.describe_run_at(&at.to_rfc3339())?;
            return Some(crate::run::LastRun {
                when,
                age,
                state: RunState::Failed,
                duration_ms: None,
            });
        }
        let finished_at = self.protocol.doc.model.run()?.finished_at.as_deref()?;
        let (when, age) = self.describe_run_at(finished_at)?;
        Some(crate::run::LastRun {
            when,
            age,
            state: self.recorded_run_state(),
            duration_ms: self.protocol.doc.model.run_duration_ms(),
        })
    }

    /// Note how a run of the Protocol folder `dir` ended, whichever document the window holds:
    /// with a record, which clears the folder's unrecorded failure, or without one, which is it.
    pub(super) fn note_run_landed(&mut self, dir: &Path, recorded: bool) {
        self.invalidate_model_run_secrets();
        if recorded {
            self.unrecorded_failures.remove(dir);
        } else {
            self.unrecorded_failures
                .insert(dir.to_path_buf(), chrono::Local::now());
        }
    }

    /// Note that a run of the Protocol this window holds was asked for and refused before it
    /// started, for [`Self::last_run`] to say it failed.
    pub(super) fn note_run_not_started(&mut self) {
        if let Some(dir) = self.held_protocol_dir() {
            self.unrecorded_failures.insert(dir, chrono::Local::now());
        }
    }

    /// Whether the document open now is the Protocol named `protocol` whose
    /// spec lives in `dir`. A table opened from a model carries its own name,
    /// so there the folder alone says so: moving from one of its tables to
    /// another during a run leaves the run the window's.
    fn holds_protocol(&self, dir: &std::path::Path, protocol: &str) -> bool {
        self.protocol.doc.model.source().is_some_and(|source| {
            source.dir == dir && (source.name == protocol || self.model_behind_grid())
        }) || self
            .tiles
            .as_ref()
            .is_some_and(|tiles| tiles.dir() == dir && tiles.name() == protocol)
            || (!self.front_door_is_live()
                && self.tiles.is_none()
                && self.model.is_none()
                && self.restricted.is_none()
                && self.protocol.doc.model.reading().is_some()
                && self.protocol.doc.model.manifest_dir() == Some(dir)
                && self.protocol.doc.model.protocol == protocol)
    }

    /// Whether what a run of the Protocol `protocol` in `dir` changed is this
    /// window's to say: it holds that Protocol, or its Model screen, which
    /// draws no sheet and whose tables do once opened.
    fn heads_with_changes_of(&self, dir: &std::path::Path, protocol: &str) -> bool {
        self.holds_protocol(dir, protocol)
            || self
                .model
                .as_ref()
                .is_some_and(|model| model.doc.protocol.dir == dir)
    }

    /// Land each run that has finished.
    ///
    /// Called at the head of [`Self::draw`], once a frame — the shape
    /// `poll_fetch` has. A run of a Protocol the window no longer holds lands
    /// on nothing: its record is on disk, and opening that file reads it.
    ///
    /// **The document is reloaded, not patched.** The reload goes through
    /// [`OneStepProtocol::inputs_with_last_run`](crate::one_step::OneStepProtocol::inputs_with_last_run)
    /// when the window holds a data-file source, or through
    /// [`crate::protocol::load_protocol_through_arc`] for a Protocol opened
    /// through arc's reading with no table held,
    /// so the strip, the spine's step row and the Log and Quality panes read
    /// the record exactly as they will on the next launch. Only the protocol
    /// document is replaced — the chart half, the rails' collapsed state and
    /// whether the split is open are the reader's and stay where they were — and the
    /// run's log is kept on the new model for the session.
    pub(super) fn poll_run(&mut self, ctx: &egui::Context) {
        let mut stream_updated = false;
        for idx in 0..self.running.len() {
            if follow_stream(&mut self.running[idx]) {
                stream_updated = true;
            }
            if self.holds_protocol(self.running[idx].run.dir(), &self.running[idx].protocol) {
                let have = self.protocol.doc.model.step_lines().len();
                let total = self.running[idx].step_lines.len();
                if have < total {
                    let fresh: Vec<String> = self.running[idx].step_lines[have..].to_vec();
                    for line in fresh {
                        self.protocol.doc.model.push_step_line(line);
                    }
                    stream_updated = true;
                }
            }
        }
        if stream_updated {
            ctx.request_repaint();
        }
        let mut at = 0;
        while at < self.running.len() {
            match self.running[at].run.take() {
                Some(finished) => {
                    let mut pending = self.running.remove(at);
                    follow_stream(&mut pending);
                    let run_dir = pending.run.dir().to_path_buf();
                    let run_succeeded = finished.succeeded && finished.record.is_some();
                    // A shipped start's own run opens its first panel, and was not asked for.
                    let asked_for =
                        !pending.shipped && self.landing.as_ref().is_none_or(|l| l.dir != run_dir);
                    let changes = finished
                        .record
                        .as_deref()
                        .filter(|_| run_succeeded && asked_for)
                        .and_then(|record| crate::run_changes::RunChanges::read(&run_dir, record));
                    let ran = pending.protocol.clone();
                    let earlier_rows_stand = self.land_run(ctx, pending, finished);
                    if self.heads_with_changes_of(&run_dir, &ran) {
                        if changes.is_some() && self.holds_protocol(&run_dir, &ran) {
                            self.put_the_log_away();
                        }
                        self.run_changes = changes;
                        let dir = run_dir.canonicalize().unwrap_or_else(|_| run_dir.clone());
                        let previews = crate::preview_writes::started_in(&dir);
                        self.run_changes_as_of = (dir, previews);
                    }
                    if run_succeeded {
                        let mut pruned_steps = Vec::new();
                        self.recorded_step_parquets.retain(|e| {
                            if super::node_move::same_protocol_dir(&e.dir, &run_dir)
                                && self.table_sessions.has_run_table(
                                    &run_dir,
                                    &e.step_name,
                                    false,
                                    false,
                                    None,
                                )
                            {
                                pruned_steps.push(e.step_name.clone());
                                false
                            } else {
                                true
                            }
                        });
                        // Refresh an unedited open saved chart whose rows came
                        // from a freshly materialised step so it reads the
                        // run's database rows and drops its temporary snapshot
                        // handle. An edited chart keeps its edits on screen and
                        // keeps its `kept_step_dirs` handle alive, and so does
                        // one whose page was kept as the run landed.
                        if !pruned_steps.is_empty()
                            && !earlier_rows_stand
                            && !self.has_unsaved_work()
                            && self.kept_over_old_rows().is_none()
                            && self.charts.doc.drawn_over.as_ref().is_some_and(|d| {
                                d.rows.iter().any(|(name, _)| {
                                    pruned_steps.iter().any(|p| p.eq_ignore_ascii_case(name))
                                })
                            })
                        {
                            if let (Some(chart), Some(table)) = (
                                self.protocol.doc.model.held_chart().cloned(),
                                self.protocol.doc.model.table().cloned(),
                            ) {
                                let filter = self.charts.doc.explorer_filter().clone();
                                if self.open_chart_file(&chart, &table).is_ok() {
                                    self.charts.doc.carry_explorer_filter(filter);
                                }
                            }
                        }
                    }
                }
                None => at += 1,
            }
        }
        self.cleanup_abandoned_staged_dirs();
        if !self.running.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Land one finished run, of whichever Protocol it was: on the document
    /// open now when it is that Protocol, and otherwise on nothing, settled
    /// when it was a shipped start's. Returns what [`Self::read_own_rows_again`]
    /// does.
    fn land_run(
        &mut self,
        ctx: &egui::Context,
        pending: PendingRun,
        finished: crate::run::Finished,
    ) -> bool {
        let mut earlier_rows_stand = false;
        // A run wrote a record, so the door reads its rows' run states again.
        self.door_runs.clear();
        // A run may have written or updated inputs that operator bounds count.
        self.bump_step_values_revision();
        self.sink_output_dir_cache = None;
        self.model_summary_cache.clear();
        self.step_pane.snap_revision = self.step_pane.snap_revision.wrapping_add(1);
        // A run may have updated tables, checks, measures, or run outcome backing a bound report.
        self.report_view_revision = self.report_view_revision.wrapping_add(1);
        // A step's SQL file is read again for the Editor after a run.
        self.step_sql_read = None;
        let dir = pending.run.dir().to_path_buf();
        self.join_workbench.invalidate_dir(&dir);
        self.record_telemetry_protocol_run(&dir, &finished);
        let protocol = pending.protocol;
        let shipped = pending.shipped;
        let landing = self.landing.take_if(|landing| landing.dir == dir);
        // Whichever document is open: the failure is the folder's.
        self.note_run_landed(&dir, finished.record.is_some());
        // A run that failed has no new rows to tell of over a page that is kept.
        let reread = finished.succeeded || self.kept_over_old_rows().is_none();
        // Whichever of the model's tables the run was started from, the one in the grid was read
        // before it landed, as were any moved-to rows whose reread does not replace them below.
        if let Some(model) = self.model.as_mut().filter(|m| m.doc.protocol.dir == dir) {
            if reread {
                model.grid_before_run = model.in_grid.is_some();
            }
            model.invalidate_spine();
        }
        if self
            .protocol
            .doc
            .model
            .source()
            .is_some_and(|source| source.dir == dir)
        {
            if let Some(moved) = self.moved.as_mut().filter(|_| reread) {
                moved.before_run = true;
            }
        }
        if !self.holds_protocol(&dir, &protocol) {
            // Gone to another document: a start that was waiting on this run
            // has nothing to land on. A shipped start's failed run still
            // leaves no database, so its folder's next open runs it again; a
            // reader's own Protocol keeps its database whatever this run did.
            if shipped && !(finished.succeeded && finished.record.is_some()) {
                let _ = crate::starts::settle_run(&dir, &finished);
            }
            return false;
        }
        if let Some(landing) = landing {
            self.land_shipped_run(ctx, landing, &finished);
            if self.holds_protocol(&dir, &protocol) {
                self.settle_console_log(pending.step_lines, &finished);
            }
            // After the landing, which may have gone back to the door and so taken down the
            // banners of the document it left, or read the start's models again.
            self.say_refused(Ask::Now);
            self.note_run_refusal(&finished);
            if let super::CanvasHolds::Step { step } = self.canvas_holds.clone() {
                self.schedule_preview_ask(ctx, &step, std::time::Duration::ZERO, None);
            }
            ctx.request_repaint();
            return false;
        }
        let mode = self.mode;
        let on_panel_chart = matches!(self.canvas_holds, super::CanvasHolds::Chart);
        let holding_run_table = self
            .protocol
            .doc
            .model
            .source()
            .is_some_and(|source| source.through_arc);
        if !holding_run_table {
            if let Some(tiles) = self.tiles.as_mut() {
                // A Protocol drawn as panel tiles: the run's tables are what they
                // draw, so they reload on a worker from it. The rails are refreshed
                // and the run log settled right below, so the worker landing does
                // not overwrite them.
                if on_panel_chart && tiles.selected().is_none() {
                    let wake = ctx.clone();
                    tiles.begin_reload_for(mode, false, move || wake.request_repaint());
                }
                // An open panel keeps its rows until the way back, which reloads them all.
                let open = (tiles.selected()).and_then(|at| tiles.panels()?.tiles.get(at));
                let open = open.map(|tile| crate::panel_tiles::panel_name(&tile.file));
                if let Some(panel) = open.filter(|_| finished.succeeded) {
                    self.say_panel_before_run(&panel);
                }
                // A run landed, so the run records the rails read have moved.
                self.refresh_agent_protocol();
                self.settle_console_log(pending.step_lines, &finished);
                // The refresh read the models again, so their refusals are read again too.
                self.say_refused(Ask::Now);
                self.note_run_refusal(&finished);
                let banner = NotificationId::new("run-protocol");
                if finished.succeeded && finished.record.is_some() {
                    self.notifications.dismiss(banner);
                    self.toasts
                        .push(Toast::new(Severity::Success, format!("Ran {protocol}")));
                } else {
                    eprintln!("the run of {protocol} did not finish:\n{}", finished.log);
                    self.notifications.raise(
                        Notification::new(banner, Severity::Error, "The run did not finish").body(
                            summarise_run_failure(&finished.log, self.run_log_key().as_deref()),
                        ),
                    );
                }
                self.refresh_share_dialog(&dir);
                if let super::CanvasHolds::Step { step } = self.canvas_holds.clone() {
                    self.schedule_preview_ask(ctx, &step, std::time::Duration::ZERO, None);
                }
                ctx.request_repaint();
                return false;
            }
        }
        let reloaded = if let Some(source) = self.protocol.doc.model.source().cloned() {
            // The statements kept and not yet saved stay laid out after the run.
            source.inputs_with_typed(self.charts.doc.typed_steps())
        } else if self.reading_protocol().is_some() {
            let duckdb = crate::run::reading_duckdb();
            crate::protocol::load_protocol_through_arc_with_typed(
                &dir,
                duckdb.as_deref(),
                self.charts.doc.typed_steps(),
            )
        } else {
            return false;
        };
        match reloaded {
            Ok(inputs) => {
                self.protocol.doc.open_for_reload(inputs, true);
                self.restore_step_pick_after_open();
                self.refresh_clean_step_buffers();
                // What the folder holds has changed, so a node whose preview
                // failed or made no rows is asked for again, any stale model
                // grid copy can refresh immediately, and the model spine
                // rebuilds with the new run record.
                self.node_preview.run_landed();
                self.clear_model_copy_cooldown();
                if let Some(model) = self.model.as_mut().filter(|m| m.doc.protocol.dir == dir) {
                    model.invalidate_spine();
                }
                let keep = self.moved_rows().map(|(path, _)| path.to_path_buf());
                self.table_sessions.drop_except(keep.as_deref());
                self.sync_table_sessions_type_source();
                self.rows_unread = None;
                // If `Cmd+S` parked the canvas on a newly saved unrun step and
                // the user has since made new unsaved edits while the run was
                // in flight, hold off so the landing run does not spontaneously
                // jump away and evict those edits. Explicit user clicks on an
                // unrun node are not stored in `save_parked_node`, so they
                // proceed and preserve edits in Versions via
                // `follow_the_canvas`.
                let parked = self.save_parked_node.take();
                let hold_for_unsaved = self
                    .charts
                    .doc
                    .has_unsaved_work()
                    .then(|| {
                        let wanted = self.unreached.clone().or_else(|| {
                            self.node_the_canvas_wants()
                                .map(|target| target.table().clone())
                        })?;
                        (parked.as_ref() == Some(&wanted)).then_some(wanted)
                    })
                    .flatten();
                if finished.succeeded {
                    self.opened_before_run = true;
                    earlier_rows_stand = self.read_own_rows_again(&dir);
                }
                self.hold_moved_node(reread);
                if let Some(node) = hold_for_unsaved {
                    self.put_the_canvas_back(&node);
                }
                if reread {
                    self.read_run_table_again();
                }
                self.say_folder_refused();
                self.say_reading_refused();
                self.say_refused(Ask::Now);
                self.say_possible_copies();
                self.wire_chart_columns();
            }
            Err(e) => eprintln!("the Protocol could not be rebuilt after its run: {e}"),
        }
        if let Some(ask) = self.pending_foot_ask.as_mut().filter(|ask| ask.dir == dir) {
            if finished.succeeded && finished.record.is_some() {
                ask.ready = true;
            } else {
                self.pending_foot_ask = None;
            }
        }
        let banner = NotificationId::new("run-protocol");
        if finished.record.is_none() {
            // No record: the run ended before `arc` reached its steps, so the
            // strip has no new outcome to read and the log is the whole of
            // the answer. The banner carries it as well as the Log pane, since
            // the ledger is put away on a file of one step.
            eprintln!("the run of {protocol} wrote no record:\n{}", finished.log);
            self.notifications.raise(
                Notification::new(banner, Severity::Error, "The run did not start").body(
                    summarise_run_failure(&finished.log, self.run_log_key().as_deref()),
                ),
            );
        } else {
            self.notifications.dismiss(banner);
            let word = self.protocol.doc.model.last_run_word();
            let severity = if finished.succeeded {
                Severity::Success
            } else {
                Severity::Error
            };
            let toast_name = if self.protocol.doc.model.protocol.is_empty() {
                protocol.as_str()
            } else {
                self.protocol.doc.model.protocol.as_str()
            };
            self.toasts.push(Toast::new(
                severity,
                format!("Ran {toast_name} \u{b7} {word}"),
            ));
        }
        // The Protocol was laid out again above, which read its refused models afresh, so the
        // run's own refusal is noted again on top of them.
        self.note_run_refusal(&finished);
        self.settle_console_log(pending.step_lines, &finished);
        self.refresh_share_dialog(&dir);
        if let super::CanvasHolds::Step { step } = self.canvas_holds.clone() {
            self.schedule_preview_ask(ctx, &step, std::time::Duration::ZERO, None);
        }
        ctx.request_repaint();
        earlier_rows_stand
    }

    /// Put a finished run's live step lines ahead of its captured output on
    /// the currently held Protocol model, ending the live streaming state.
    fn settle_console_log(&mut self, step_lines: Vec<String>, finished: &crate::run::Finished) {
        self.protocol.doc.model.clear_step_lines();
        for line in step_lines {
            self.protocol.doc.model.push_step_line(line);
        }
        if finished.record.is_none() {
            self.protocol
                .doc
                .model
                .set_unrecorded_run_log(finished.log.clone());
        } else {
            self.protocol.doc.model.set_run_log(finished.log.clone());
        }
    }

    /// Land a shipped Protocol start whose run has finished: on a success, its
    /// tiles drawn again from the run and its first panel opened beside its
    /// grid; on a failure, its database removed and its banner raised over
    /// the door.
    ///
    /// **Unsaved work is kept.** Opening the panel replaces the chart
    /// document, so when the chart open now has edits no file holds, the panel
    /// is not opened: the tiles stay, with the banner
    /// [`Self::back_to_panel_tiles`] raises for the same reason, and the
    /// reader opens the panel from its tile once the edits are saved or
    /// undone. A failure leaves such a window as it is, with the banner.
    fn land_shipped_run(
        &mut self,
        ctx: &egui::Context,
        landing: PendingLanding,
        finished: &crate::run::Finished,
    ) {
        // Settled first, so a failure's database is gone before anything
        // reads the folder, and the tiles are drawn again only from a run
        // that succeeded.
        if let Err(why) = crate::starts::settle_run(&landing.dir, finished) {
            eprintln!(
                "the run of {} did not finish:\n{}",
                landing.dir.display(),
                finished.log
            );
            if !self.charts.doc.has_unsaved_work() {
                self.back_to_the_door();
            }
            self.refuse_start(ctx, landing.id, &why);
            return;
        }
        self.dismiss_start_banner(landing.id);
        self.refresh_agent_protocol();
        let mode = self.mode;
        if let Some(tiles) = self.tiles.as_mut().filter(|t| t.selected().is_none()) {
            let wake = ctx.clone();
            tiles.begin_reload_for(mode, false, move || wake.request_repaint());
            self.landing_reload = Some(landing);
            return;
        }
        self.finish_shipped_landing(ctx, landing);
    }

    /// Open a shipped start's first panel and record it as landed once its
    /// post-run panel reload finishes.
    pub(super) fn finish_shipped_landing(&mut self, ctx: &egui::Context, landing: PendingLanding) {
        // Not recorded as landed: the start did not open what it opens, and
        // the next launch restoring it would claim it had.
        if self.charts.doc.has_unsaved_work() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(super::panel_tiles::PANEL_UNSAVED),
                    Severity::Warning,
                    "Save or undo your chart edits first",
                )
                .body("Then open the chart you want from the gallery.")
                .actions(super::closing::unsaved_actions()),
            );
            return;
        }
        // Recorded when the panel opened, and not otherwise
        // (`a_start_whose_panel_does_not_open_is_not_recorded_as_landed`).
        if self.tiles.as_ref().and_then(PanelTiles::panels).is_some()
            && self.open_panel_with_grid_sync(0)
        {
            self.apply_rail_defaults();
            self.record_landed(ctx, landing.id);
        }
    }

    /// Single shared availability predicate for running `arc test` on the open
    /// Protocol, read identically by `Condition::ProtocolTests` (palette) and
    /// the Tests pane's **Run tests** controls.
    pub(super) fn protocol_tests_availability(&self) -> Result<PathBuf, String> {
        if self.runner.is_none() {
            return Err("Brightfield cannot run tests in this window.".to_string());
        }
        let Some(dir) = self.held_protocol_dir() else {
            return Err(
                "Run tests needs a Protocol kept in a folder. Open a Protocol folder first."
                    .to_string(),
            );
        };
        if let Some(restricted) = &self.restricted {
            if let Some(beyond) = &restricted.beyond {
                return Err(format!(
                    "This Protocol cannot run in this edition. {}",
                    beyond.runs_it()
                ));
            }
            return Err(
                "Run tests needs a trusted Protocol. Trust this Protocol in the banner over the \
                 canvas."
                    .to_string(),
            );
        }
        if self.held_untrusted().is_some() {
            return Err(
                "Run tests needs a trusted Protocol. Trust this Protocol in the banner over the \
                 canvas."
                    .to_string(),
            );
        }
        if self.tests_in_progress() {
            return Err("Tests are running. Wait for them to finish.".to_string());
        }
        if !dir.join(crate::protocol_tests::TESTS_FILENAME).is_file() {
            return Err("This Protocol has no tests.yaml file.".to_string());
        }
        if let Some(reason) = crate::protocol_tests::parent_grant_refusal_for(
            crate::edition::current(),
            &dir,
            |parent| {
                !crate::grants::store()
                    .needs(&[parent.to_path_buf()])
                    .is_empty()
            },
        ) {
            return Err(reason);
        }
        Ok(dir)
    }

    /// Whether a background `arc test` run is currently active for the open
    /// Protocol folder.
    #[must_use]
    pub fn tests_in_progress(&self) -> bool {
        let Some(dir) = self.held_protocol_dir() else {
            return false;
        };
        self.running_tests.iter().any(|run| run.dir() == dir)
    }

    /// Current Tests pane state (declared tests, run status, outcomes, and
    /// availability), for inspection and tests.
    #[must_use]
    pub fn protocol_tests(&self) -> &crate::protocol_tests::ProtocolTestsState {
        &self.protocol.doc.tests
    }

    /// Keep the Tests pane's folder, `tests.yaml` file list, running flag, and
    /// shared Run-tests availability predicate in sync with the open Protocol.
    pub(super) fn sync_protocol_tests(&mut self) {
        let dir = self.held_protocol_dir();
        let running = self.tests_in_progress();
        let availability = self.protocol_tests_availability().map(|_| ());
        self.protocol.doc.tests.sync_dir(dir.as_deref());
        self.protocol.doc.tests.running = running;
        self.protocol.doc.tests.run_availability = availability;
    }

    /// Poll finished `arc test` workers and land results on the open Protocol
    /// when they match its folder.
    pub(super) fn poll_tests(&mut self, ctx: &egui::Context) {
        let current_dir = self.held_protocol_dir();
        let mut finished = Vec::new();
        let mut keep = Vec::with_capacity(self.running_tests.len());
        for mut run in std::mem::take(&mut self.running_tests) {
            if let Some(done) = run.try_take() {
                finished.push(done);
            } else {
                keep.push(run);
            }
        }
        self.running_tests = keep;
        for done in finished {
            if current_dir.as_deref() == Some(done.dir.as_path()) {
                let total = done.results.len();
                let failed = done
                    .results
                    .iter()
                    .filter(|r| {
                        matches!(r.outcome, crate::protocol_tests::TestOutcome::Failed { .. })
                    })
                    .count();
                let error = done.error.clone();
                self.protocol.doc.tests.apply_finished(done);
                if let Some(err) = error {
                    self.toasts.push(Toast::new(
                        Severity::Error,
                        format!("Tests could not run: {}", error_words(&err)),
                    ));
                } else if failed == 0 && total > 0 {
                    let word = if total == 1 { "test" } else { "tests" };
                    self.toasts.push(Toast::new(
                        Severity::Success,
                        format!("All {total} {word} passed"),
                    ));
                } else if failed > 0 {
                    self.toasts.push(Toast::new(
                        Severity::Error,
                        format!("{failed} of {total} tests failed"),
                    ));
                }
                ctx.request_repaint();
            }
        }
    }

    /// Start `arc test` for the open Protocol (`only: None` runs all tests;
    /// `only: Some(name)` runs one test), opening the console on the Tests tab.
    pub fn run_protocol_tests(&mut self, only: Option<String>, ctx: &egui::Context) -> bool {
        let dir = match self.protocol_tests_availability() {
            Ok(dir) => dir,
            Err(reason) => {
                self.toasts.push(Toast::new(Severity::Info, reason));
                return false;
            }
        };
        let Some(runner) = self.runner.clone() else {
            return false;
        };
        // Settle open step forms and dirty step SQL buffers before running `arc test`,
        // without marking a refused save as a failed Protocol run.
        if self.save_edit_before_run(ctx, false).is_some() {
            return false;
        }
        if self.save_dirty_step_sql_before_run(ctx, false).is_some() {
            return false;
        }
        if !self.charts.doc.pending_in_order().is_empty() {
            self.toasts.push(Toast::new(
                Severity::Warning,
                "Save your unsaved steps before running tests.",
            ));
            ctx.request_repaint();
            return false;
        }
        // Save any unsaved edits to `tests.yaml` in the Editor tab before running `arc test`,
        // keyed off the dirty buffer's actual path rather than the file override alone.
        let tests_path = dir.join(crate::protocol_tests::TESTS_FILENAME);
        let dirty_is_tests = self.charts.doc.editor_buffer().is_some_and(|(path, _)| {
            path == &tests_path
                || (path.canonicalize().ok().is_some()
                    && path.canonicalize().ok() == tests_path.canonicalize().ok())
        });
        if dirty_is_tests && !self.save_editor_buffer() {
            return false;
        }
        self.protocol.doc.tests.reload_file();
        let wake = ctx.clone();
        let job = crate::protocol_tests::TestsRun::begin(&runner, &dir, only, move || {
            wake.request_repaint();
        });
        self.running_tests.push(job);
        self.protocol.doc.tests.running = true;
        self.protocol.doc.tests.last_error = None;
        self.open_ledger_on(crate::protocol::TESTS);
        ctx.request_repaint();
        true
    }

    /// Open the open Protocol's `tests.yaml` file in the console's Editor tab.
    ///
    /// When the Editor holds unsaved edits to another file (such as a chart spec),
    /// those edits are preserved in Versions first; if Versions cannot record them,
    /// the switch is refused with the existing banner and the Editor stays untouched.
    pub fn open_tests_in_editor(&mut self, ctx: &egui::Context) -> bool {
        let Some(dir) = self.held_protocol_dir() else {
            return false;
        };
        let path = dir.join(crate::protocol_tests::TESTS_FILENAME);
        if !path.is_file() {
            return false;
        }
        if self.editor_unsaved() {
            let already_tests = self.charts.doc.editor_buffer().is_some_and(|(open, _)| {
                open == &path
                    || (open.canonicalize().ok().is_some()
                        && open.canonicalize().ok() == path.canonicalize().ok())
            });
            if !already_tests {
                if let Err(why) = self.keep_editor_buffer() {
                    self.say_unsaved_not_kept(&why);
                    ctx.request_repaint();
                    return false;
                }
                self.unsaved_kept();
                self.drop_editor_buffer();
            }
        }
        self.charts.doc.set_editor_file_override(Some(path));
        self.open_ledger_on(crate::editor::EDITOR);
        ctx.request_repaint();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::classify_protocol_run_outcome;
    use super::{error_words, first_error_line, summarise_run_failure};

    /// What arc 0.3 printed for a run whose second step read a column its table lacks: the step
    /// that passed is named `error_rates`, DuckDB's error is printed as the step fails, and arc
    /// closes with its `error:` verdict and the same error as its `cause:`.
    const SQL_STEP_FAILED: &str = "database: /tmp/failrun.duckdb\n        \
        Ran error_rates -> error_rates (1 row) in 41ms\n\
        Binder Error: Referenced column \"rev\" not found in FROM clause!\n\
        Candidate bindings: \"rate\"\n\n\
        LINE 1: create or replace table build_sales as select rev from error_rates;\n     \
        Failed build_sales in 18ms\n\n\
        Asset graph (2 nodes):\n  build_sales [table]\n      produced by  build_sales\n  \
        error_rates [table, 1 row]\n      produced by  error_rates\n      \
        feeds        build_sales\n\
        error: step 'build_sales' failed (exit code 1)\n  \
        cause: Binder Error: Referenced column \"rev\" not found in FROM clause!\n         \
        Candidate bindings: \"rate\"\n\n         \
        LINE 1: create or replace table build_sales as select rev from error_rates;\n";

    #[test]
    fn summarise_run_failure_quotes_the_shared_error_line_and_adds_the_run_log_hint_only_with_a_key(
    ) {
        let mut log = String::new();
        for i in 1..=35 {
            log.push_str(&format!("step load_{i}: ok\n"));
        }
        // An earlier line where "error" is only part of a step's name. The banner must never
        // quote it: whatever the rule, it picks the line that says what went wrong.
        log.insert_str(0, "step error_rates: ok\n");
        log.push_str("step build_sales: failed\nError: Binder Error: column \"rev\" not found\n");

        let with_hint = summarise_run_failure(&log, Some("\u{2318}J"));
        assert!(with_hint.contains("column \"rev\" not found"));
        assert!(with_hint.contains("Open the Run log (\u{2318}J) for full details."));
        assert!(with_hint.lines().count() <= 3);
        assert!(!with_hint.contains("error_rates"), "{with_hint}");

        let without_hint = summarise_run_failure(&log, None);
        assert!(without_hint.contains("column \"rev\" not found"));
        assert!(!without_hint.contains("Run log"));
        assert!(without_hint.lines().count() <= 2);
        assert_eq!(
            without_hint,
            "Step build_sales: failed\nError: Binder Error: column \"rev\" not found"
        );
    }

    #[test]
    fn a_forty_line_log_gives_two_lines_and_the_hint() {
        let mut log = String::new();
        for i in 1..=37 {
            log.push_str(&format!(
                "        Ran load_{i} -> load_{i} (1 row) in 2ms\n"
            ));
        }
        log.push_str("     Failed build_sales in 18ms\n");
        log.push_str("error: step 'build_sales' failed (exit code 1)\n");
        log.push_str(&format!(
            "  cause: IO Error: {}\n",
            "no such file ".repeat(40)
        ));
        assert_eq!(log.lines().count(), 40);

        let said = summarise_run_failure(&log, Some("Ctrl+J"));
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(lines.len(), 3, "{said}");
        assert_eq!(lines[0], "Error: step 'build_sales' failed (exit code 1)");
        assert!(lines[1].starts_with("IO Error: no such file"), "{said}");
        assert!(lines[1].ends_with('\u{2026}'), "{said}");
        assert_eq!(lines[1].chars().count(), super::FAILURE_LINE_CHARS);
        assert_eq!(lines[2], "Open the Run log (Ctrl+J) for full details.");
        assert_eq!(summarise_run_failure(&log, None).lines().count(), 2);
    }

    #[test]
    fn the_error_line_is_the_last_that_says_error_as_a_word() {
        // The log arc wrote, where the step named `error_rates` is on four lines.
        assert_eq!(
            first_error_line(SQL_STEP_FAILED),
            "Binder Error: Referenced column \"rev\" not found in FROM clause!"
        );
        assert_eq!(
            summarise_run_failure(SQL_STEP_FAILED, None),
            "Error: step 'build_sales' failed (exit code 1)\n\
             Binder Error: Referenced column \"rev\" not found in FROM clause!"
        );
        // A name that ends in "error", before a colon, is a name still.
        assert_eq!(
            first_error_line("step parse_error: ok\nstep load: failed\n"),
            "step parse_error: ok",
            "with no error line, the first line is quoted"
        );
        assert_eq!(first_error_line("\n\n"), "it printed nothing");
    }

    #[test]
    fn a_protocol_file_arc_will_not_read_is_quoted_with_its_cause() {
        let log = "error: failed to parse arcform.yaml\n  \
                   cause: steps[0]: missing field `name` at line 4 column 5\n";
        assert_eq!(first_error_line(log), "error: failed to parse arcform.yaml");
        assert_eq!(
            summarise_run_failure(log, None),
            "Error: failed to parse arcform.yaml\n\
             Cause: steps[0]: missing field `name` at line 4 column 5"
        );
        // A step whose file is missing: the verdict names the step and the cause names the file.
        let log = "     Failed error_rates\n\nAsset graph (0 nodes):\n\
                   error: step 'error_rates': sql file not found\n  cause: /p/models/missing.sql\n";
        assert_eq!(
            summarise_run_failure(log, None),
            "Error: step 'error_rates': sql file not found\nCause: /p/models/missing.sql"
        );
    }

    #[test]
    fn a_toast_quotes_the_error_line_without_its_label() {
        assert_eq!(
            error_words("error: step 'build_sales' failed (exit code 1)\n"),
            "step 'build_sales' failed (exit code 1)"
        );
        assert_eq!(
            error_words("Error: Binder Error: column \"rev\" not found\n"),
            "Binder Error: column \"rev\" not found"
        );
        assert_eq!(
            error_words(SQL_STEP_FAILED),
            "Binder Error: Referenced column \"rev\" not found in FROM clause!"
        );
        assert_eq!(error_words("error:\n"), "error:");
        assert_eq!(error_words(""), "it printed nothing");
    }

    #[test]
    fn a_cause_that_does_not_say_error_is_still_quoted() {
        let log = "     Failed fetch_rates in 310ms\n\nAsset graph (1 node):\n\
                   error: step 'fetch_rates' failed (exit code 1)\n  \
                   cause: HTTP 404 Not Found for https://example.org/rates.csv\n";
        assert_eq!(
            summarise_run_failure(log, None),
            "Error: step 'fetch_rates' failed (exit code 1)\n\
             Cause: HTTP 404 Not Found for https://example.org/rates.csv"
        );
        // A toast has one line, and takes the verdict, which names the step.
        assert_eq!(
            first_error_line(log),
            "error: step 'fetch_rates' failed (exit code 1)"
        );
    }

    #[test]
    fn protocol_run_classification_uses_structured_signals() {
        use crate::telemetry::events::{ProtocolRunFailureKind, ProtocolRunOutcome};

        let tmp = tempfile::tempdir().expect("tempdir");
        let disconnected = crate::run::Finished {
            record: None,
            log: "the run of /x/trust-edition-yaml stopped without an answer".into(),
            succeeded: false,
        };
        assert_eq!(
            classify_protocol_run_outcome(tmp.path(), &disconnected, None),
            (
                ProtocolRunOutcome::Failed,
                None,
                Some(ProtocolRunFailureKind::RunnerError),
            )
        );

        let broken_manifest_dir = tmp.path().join("broken");
        std::fs::create_dir_all(&broken_manifest_dir).expect("mkdir");
        std::fs::write(broken_manifest_dir.join("arcform.yaml"), ":\n  - [\n").expect("write");
        assert_eq!(
            classify_protocol_run_outcome(&broken_manifest_dir, &disconnected, None),
            (
                ProtocolRunOutcome::Failed,
                None,
                Some(ProtocolRunFailureKind::ManifestInvalid),
            )
        );

        // A Protocol held back for an operator this Brightfield does not know is refused, not
        // malformed, though arc's own load refuses its manifest.
        let unknown_operator_dir = tmp.path().join("unknown-operator");
        std::fs::create_dir_all(&unknown_operator_dir).expect("mkdir");
        std::fs::write(
            unknown_operator_dir.join("arcform.yaml"),
            "name: newer\nengine: duckdb\nsteps:\n  - name: geocode_places\n    op: geocode@1\n",
        )
        .expect("write");
        assert_eq!(
            classify_protocol_run_outcome(&unknown_operator_dir, &disconnected, None),
            (
                ProtocolRunOutcome::Failed,
                None,
                Some(ProtocolRunFailureKind::EditionRefused),
            )
        );
    }
}
