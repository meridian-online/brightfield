//! Run state, live step logs, run problems, edit-staleness overlay, and
//! status/gloss wording for the Protocol view.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use brightfield_protocol::checks::CheckOutcome;
use brightfield_protocol::contract::{CheckSection, SkipReason, StepState};
use brightfield_protocol::contract_graph::{RunView, SeamStatus, StepView};
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind, StepId};
use brightfield_protocol::{StepRow, StepsSheet};
use brightfield_workbench::subject::RunState;
use brightfield_workbench::{chrome, Tone};
use meridian_design::semantic;

use crate::design::Mode;
use crate::spine::SpineState;

use super::load::{outcome_word, NOT_RUN};
use super::outline_pane::spine_state_mark;
use super::{ui_font, ProtocolModel};

/// One failed step of the last run, as the console's Problems pane lists it:
/// see [`ProtocolModel::problems`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The step's label, as the spine names it.
    pub step: String,
    /// What the run record says of the failure. For a check, how it fared and
    /// the risk it guards against ([`check_message`]).
    pub message: String,
    /// What a check step found, when the problem is a check that failed or
    /// warned: its failing rows are drawn under the message.
    pub check: Option<CheckSection>,
}

/// What Problems and the Step section say of a check: how it fared, then the
/// risk it guards against, so a failure reads as what it would have let
/// through. A check whose query did not run gives DuckDB's message instead.
#[must_use]
pub fn check_message(check: &CheckSection) -> String {
    let line = brightfield_protocol::checks::outcome_line(check);
    match (&check.error, check.risk.trim()) {
        (Some(error), _) => format!("{line}: {error}"),
        (None, "") => line,
        (None, risk) => format!("{line}: {risk}"),
    }
}

/// A failed step's message where the run record says nothing of it.
pub const NO_MESSAGE: &str = "The run record gives no reason.";

/// What the run panes head with when the last run wrote no record.
pub const NO_RECORD_HEADING: &str = "last run \u{b7} no record";

/// What Problems says when the last run wrote no record.
pub const NO_RECORD: &str = "The last run wrote no record. The run log says why.";

/// What Problems says over a run that had none.
pub const NO_PROBLEMS: &str = "The last run had no problems.";

/// [`NOT_RUN`] as a headline: sentence case, which the item-registry audit
/// requires of an empty state's headline and which `NOT_RUN` itself is not,
/// because the strip says it mid-line.
pub(super) fn not_run_headline() -> String {
    let mut chars = NOT_RUN.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

/// The line the run panes draw when a run stands behind the document: which
/// run, and what it came to.
///
/// The body the two panes share until each has its own content to draw. It
/// reads the same [`ProtocolModel::last_run_word`] the ledger strip reads, so
/// the rail open and the rail closed report one state.
pub(super) fn run_header(ui: &mut egui::Ui, model: &ProtocolModel, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let line = model.run_heading();
    ui.label(
        egui::RichText::new(line)
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// A parameter's recorded value, JSON text, as a reader would write it.
fn param_text(json: &str) -> String {
    serde_json::from_str::<String>(json).unwrap_or_else(|_| json.to_string())
}

/// A seam status as ink.
///
/// The three real statuses take the reserved Meridian status inks through the
/// [`Tone`] vocabulary, so the panel cannot reach past them for an accent.
/// Skipped and not-run are not statuses so much as their absence, and they take
/// quiet ink from the semantic layer: two raw gray rungs used to stand here,
/// which meant a dark-mode panel drew light-mode grays.
pub(super) fn status_colour(s: SeamStatus, mode: Mode) -> egui::Color32 {
    let sem = semantic(mode.is_dark());
    match s {
        SeamStatus::Ok => chrome::tone_colour(Tone::Good, mode),
        SeamStatus::Running => chrome::tone_colour(Tone::Warning, mode),
        SeamStatus::Failed => chrome::tone_colour(Tone::Critical, mode),
        SeamStatus::Skipped => chrome::colour(sem.text.disabled),
        SeamStatus::NotRun => chrome::colour(sem.text.placeholder),
    }
}

pub(super) fn status_word(s: SeamStatus) -> &'static str {
    match s {
        SeamStatus::Ok => "ok",
        SeamStatus::Running => "running",
        SeamStatus::Skipped => "skipped",
        SeamStatus::Failed => "failed",
        SeamStatus::NotRun => NOT_RUN,
    }
}

/// Format one step's console line from a live stream entry:
/// `"{step} · {word}"`, with `" · {duration}"` appended when the stream
/// carried a duration (`duration_sec` or a `running` timestamp before the
/// terminal event; today's `arc` writes only `{step, state, ts}` on
/// completion, so real runs produce `"{step} · {word}"` until `arc` emits
/// timing on the stream).
///
/// Uses `status_word` for the state word and [`crate::spine::duration_text`]
/// for the duration. Returns `None` while the step is still `"running"`.
#[must_use]
pub fn format_step_line(
    step: &str,
    entry: &brightfield_protocol::stream::StepStreamEntry,
) -> Option<String> {
    if entry.state == "running" {
        return None;
    }
    let word = match entry.state.as_str() {
        "success" => status_word(SeamStatus::Ok),
        "failed" | "error" => status_word(SeamStatus::Failed),
        "skipped" => status_word(SeamStatus::Skipped),
        other => other,
    };
    Some(match entry.duration_ms {
        Some(ms) => format!(
            "{step} \u{b7} {word} \u{b7} {}",
            crate::spine::duration_text(ms)
        ),
        None => format!("{step} \u{b7} {word}"),
    })
}

/// The word for a step's run status, given the skip reason its record carries
/// and whether an edit since that record has made the step stale.
///
/// A skip the runner proved current reads [`brightfield_protocol::UP_TO_DATE`]
/// rather than `skipped`: reopening a Protocol previews its steps, which makes
/// their tables, and the next run skips them as current. `skipped` beside a
/// grid showing the table's rows read as "this step did not happen". The Steps
/// sheet spells the same state the same way. An edit to the step, or to one
/// above it, since the run overtakes the proof, so a `stale` step keeps
/// `skipped`.
pub(super) fn step_status_word(
    s: SeamStatus,
    skip: Option<SkipReason>,
    stale: bool,
) -> &'static str {
    if !stale && proven_current(s, skip) {
        brightfield_protocol::UP_TO_DATE
    } else {
        status_word(s)
    }
}

/// Put `skipped` back on each Steps sheet row that reads up to date while
/// `edits` have made its step stale since the run, as the Inspector and the
/// spine do: the run's proof that the table is current no longer holds.
pub(super) fn overtake_up_to_date(rows: &mut [StepRow], edits: &EditOverlay) {
    for row in rows {
        if row.status == brightfield_protocol::UP_TO_DATE
            && edits.apply(&row.name, RunState::Fresh).is_stale()
        {
            row.status = status_word(SeamStatus::Skipped);
        }
    }
}

/// Whether a step's status is a skip whose reason proves its table current.
fn proven_current(s: SeamStatus, skip: Option<SkipReason>) -> bool {
    s == SeamStatus::Skipped && skip.is_some_and(SkipReason::proves_fresh)
}

/// The inspector's one-line explanation of a step's run status.
pub(super) fn step_status_gloss(
    s: SeamStatus,
    skip: Option<SkipReason>,
    stale: bool,
) -> &'static str {
    if !stale && proven_current(s, skip) {
        "Not run again: nothing it reads or does changed, so its table is current."
    } else {
        status_gloss(s)
    }
}

/// A one-line explanation of a run status for the inspector.
fn status_gloss(s: SeamStatus) -> &'static str {
    match s {
        SeamStatus::Ok => "Ran successfully on the last run.",
        SeamStatus::Running => "Currently running.",
        SeamStatus::Skipped => "Skipped: already up to date, or excluded from this run.",
        SeamStatus::Failed => "Failed on the last run. Open the Run log for details.",
        SeamStatus::NotRun => {
            "No recorded state: an external input, or a Protocol that has not been run yet."
        }
    }
}

// ---------------------------------------------------------------------------
// Run-state: the data-honesty channel of the status/inspector region.
//
// The inspector's "Status" field is the *execution* channel — what the run
// did (ok / skipped / failed). Run-state is the other channel: what the
// previewed DATA is worth against the pipeline as it currently stands. The
// two deliberately disagree in one famous case — a hash-clean skip is
// "skipped" as execution and "fresh" as data — which is why they are two
// fields and not one.
//
// Everything here INGESTS. The run contract already records each step's
// terminal state and a typed skip reason computed by the engine's own
// staleness pass; nothing in this shell re-derives freshness from hashes.
// What the shell adds is the one thing only it can know: the edits the user
// has made since that record was written, and which previews those edits
// invalidate — a walk over the lineage the contract recorded, not a second
// staleness computation.
// ---------------------------------------------------------------------------

/// The run contract's own verdict on a step's data, ingested — never
/// recomputed — from its recorded terminal state and typed skip reason.
///
/// - a recorded success is [`RunState::Fresh`];
/// - a skip is [`RunState::Fresh`] only when its typed reason is the engine's
///   freshness proof (`hash_clean` / the precondition pair) — an unproven
///   skip refuses the claim and reads [`RunState::NeverRun`], the safe
///   direction;
/// - a recorded failure is [`RunState::Failed`];
/// - no record at all (an unrun step, the offline manifest, an external
///   input's absent producer) is [`RunState::NeverRun`] — never silently
///   dressed as fresh.
#[must_use]
pub fn run_state_recorded(state: Option<StepState>, skip: Option<SkipReason>) -> RunState {
    match state {
        None | Some(StepState::Unknown) => RunState::NeverRun,
        Some(StepState::Failed) => RunState::Failed,
        Some(StepState::Success) => RunState::Fresh,
        Some(StepState::Skipped) => match skip {
            Some(reason) if reason.proves_fresh() => RunState::Fresh,
            _ => RunState::NeverRun,
        },
    }
}

/// The view-local edit overlay: which steps have been edited since the run
/// contract was emitted, and which other steps those edits drag stale.
///
/// This is the propagation-in-the-representation piece: marking step 2 edited
/// labels steps 3..7 stale **without running anything** — the contract on
/// disk still says fresh, and stays authoritative for everything the edits do
/// not reach. The drag itself is
/// [`brightfield_protocol::downstream_steps`], a walk over the lineage the
/// contract recorded (the engine's own staleness pass drags dependents the
/// same way at run time; this is its representation-side mirror, not a rival
/// computation).
///
/// No editor surface feeds this yet — the protocol view is read-only today,
/// so the live panes compose against an empty overlay and the recorded
/// verdict is the whole truth. The type exists now so the editing bridge has
/// one honest place to report into, and so the honesty property is pinned by
/// tests before any editor ships.
#[derive(Debug, Clone, Default)]
pub struct EditOverlay {
    /// Steps edited since the contract was emitted.
    edited: BTreeSet<StepId>,
    /// Steps the edits drag stale, through the recorded lineage.
    dragged: BTreeSet<StepId>,
}

impl EditOverlay {
    /// Record an edit to `step` and re-derive the drag through `graph` — in
    /// the representation only; nothing runs.
    pub fn mark_edited(&mut self, step: impl Into<String>, graph: &AssetGraph) {
        self.edited.insert(step.into());
        self.dragged = brightfield_protocol::downstream_steps(graph, &self.edited);
    }

    /// Whether nothing has been edited (the read-only view's standing state).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.edited.is_empty()
    }

    /// Names of steps currently recorded as edited since the adopted run.
    pub fn edited_steps(&self) -> impl Iterator<Item = &str> {
        self.edited.iter().map(String::as_str)
    }

    /// The overlay's verdict for `step`, given the contract's `recorded` one.
    ///
    /// Precedence, most-recent-fact first: the user's own edit to this step
    /// beats everything (whatever the data was, the definition has left it
    /// behind); a recorded failure stays visible under an upstream edit (both
    /// are non-current, and the failure is the more actionable signal); an
    /// upstream edit drags an otherwise fresh or unrun step; everything else
    /// keeps the contract's word.
    #[must_use]
    pub fn apply(&self, step: &str, recorded: RunState) -> RunState {
        if self.edited.contains(step) {
            return RunState::StaleOwnEdit;
        }
        if recorded != RunState::Failed && self.dragged.contains(step) {
            return RunState::StaleUpstream;
        }
        recorded
    }
}

/// Human-readable byte size (1 KiB steps), for the inspector's measured Size.
///
/// Crate-visible so [`crate::remote`]'s fetch readout counts in the same
/// units and the same words the inspector's Size does — a card saying
/// `4.1 MB` and an inspector saying `4.2 MB` about one file is a difference a
/// reader has to explain to themselves.
pub(crate) fn human_bytes(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

impl ProtocolModel {
    /// The one run state this whole Protocol is in, folded from the statuses
    /// the run contract recorded — what the front door draws beside its name.
    ///
    /// **Ingested rather than computed.** The values folded here come off the
    /// emitted contract, through `self.statuses`; the fold reads that map and
    /// takes no other input, which is what [`RunState`]'s own doc asks of a
    /// surface. A manifest loaded with no run behind it has an empty
    /// `statuses` map, so it folds to [`RunState::NeverRun`] — that enum's
    /// safe direction, and the state the crosswalk's own button already
    /// discloses as `(no run)`.
    ///
    /// A failure anywhere wins over a success anywhere: one step that did not
    /// produce its data is the fact worth carrying to a surface that has room
    /// for one word.
    #[must_use]
    pub fn recorded_run_state(&self) -> RunState {
        if self.statuses.values().any(|s| *s == SeamStatus::Failed) {
            return RunState::Failed;
        }
        if self
            .statuses
            .values()
            .any(|s| matches!(s, SeamStatus::Ok | SeamStatus::Skipped))
        {
            return RunState::Fresh;
        }
        RunState::NeverRun
    }

    /// Each step this Protocol declares, and the run state recorded for it.
    ///
    /// Over the **seams of the full graph**, not over the recorded map, and
    /// defaulting an unrecorded step to [`SeamStatus::NotRun`] — the same
    /// defaulting `brightfield_protocol::panel::outline_rows` applies when it
    /// tints a row. Reading the map alone would answer *no steps* for a
    /// declaration, where the truth is *every step, and none of them has run*,
    /// and a test asking "does any step report never-run" would then pass over
    /// the very document that made the question worth asking.
    #[must_use]
    pub fn step_states(&self) -> BTreeMap<StepId, SeamStatus> {
        self.graph_full
            .seams
            .keys()
            .map(|step| {
                (
                    step.clone(),
                    self.statuses
                        .get(step)
                        .copied()
                        .unwrap_or(SeamStatus::NotRun),
                )
            })
            .collect()
    }

    /// The run behind this Protocol, when a run emitted it.
    ///
    /// `None` for a declaration — see [`super::ProtocolInputs::run`]. Read by the
    /// window to decide what the ledger's strip says, which is the one place a
    /// reader is told the whole Protocol's answer rather than one step's.
    #[must_use]
    pub fn run(&self) -> Option<&RunView> {
        self.run.as_ref()
    }

    /// The newest observed `(run_id, possible_copies)` for this Protocol,
    /// falling back to [`Self::run`] when populated directly.
    #[must_use]
    pub fn observed_run_copies(&self) -> Option<(&str, &[brightfield_protocol::PossibleCopy])> {
        self.observed_run_copies
            .as_ref()
            .map(|(run_id, copies)| (run_id.as_str(), copies.as_slice()))
            .or_else(|| {
                self.run
                    .as_ref()
                    .map(|run| (run.run_id.as_str(), run.possible_copies.as_slice()))
            })
    }

    /// Update [`Self::observed_run_copies`] after an out-of-band run (such as a
    /// silver run driven by the waiting model pane) wrote a newer run record
    /// into this Protocol's folder.
    pub fn set_observed_run_copies(
        &mut self,
        observed: Option<(String, Vec<brightfield_protocol::PossibleCopy>)>,
    ) {
        self.observed_run_copies = observed;
    }

    /// Whether the run behind this Protocol is a preview Brightfield started itself, not a run the
    /// analyst asked for — see [`super::ProtocolInputs::run_is_preview`].
    #[must_use]
    pub fn run_is_preview(&self) -> bool {
        self.run.is_some() && self.run_is_preview
    }

    /// What the run behind this Protocol is called where its state is shown: `last preview` when
    /// Brightfield ran it to preview the Protocol's sources, and `last run` otherwise. The front
    /// door reads the same preview mark and calls such a Protocol previewed, not run, so the two
    /// agree.
    #[must_use]
    pub fn last_run_label(&self) -> &'static str {
        if self.run_is_preview() {
            "last preview"
        } else {
            "last run"
        }
    }

    /// **What `node` stands on** in the Protocol's graph: the step that makes it and each step
    /// upstream of it, by the edges into it and its ancestors, and the files among those
    /// ancestors, by their labels. A node the graph lacks stands on nothing it knows of.
    #[must_use]
    pub fn upstream_of(&self, node: &AssetId) -> crate::node_preview::Upstream {
        let graph = &self.graph_full;
        let mut seen: BTreeSet<AssetId> = BTreeSet::new();
        let mut steps = BTreeSet::new();
        let mut frontier = vec![node.clone()];
        if !graph.nodes.contains_key(node) {
            return crate::node_preview::Upstream::default();
        }
        seen.insert(node.clone());
        while let Some(at) = frontier.pop() {
            if let Some(step) = graph.nodes.get(&at).and_then(|n| n.step.clone()) {
                steps.insert(step);
            }
            for edge in graph.edges.iter().filter(|edge| edge.to == at) {
                if let Some(via) = &edge.via {
                    steps.insert(via.clone());
                }
                if seen.insert(edge.from.clone()) {
                    frontier.push(edge.from.clone());
                }
            }
        }
        let files = seen
            .iter()
            .filter_map(|id| graph.nodes.get(id))
            .filter(|n| n.kind == AssetKind::File)
            .map(|n| n.label.clone());
        crate::node_preview::Upstream::new(steps, files)
    }

    /// Take on the newest record in the Protocol folder `dir` of a run of these steps, as
    /// [`super::ProtocolInputs::adopt_newest_run`] does for a declaration, keeping the graph as it is:
    /// how a preview the window ran to show a node lands, with no lay-out afresh. Answers whether
    /// a record was taken on.
    pub fn adopt_newest_run(&mut self, dir: &Path) -> bool {
        let declared: BTreeSet<&StepId> = self
            .graph_full
            .seams
            .keys()
            .filter(|step| !self.typed.contains_key(*step))
            .collect();
        let mut records = crate::run::records_newest_first(dir, &self.protocol);
        let mut newest_copies: Option<(String, Vec<brightfield_protocol::PossibleCopy>)> = None;
        let matched = records.by_ref().find(|view| {
            if newest_copies.is_none() {
                newest_copies = Some((view.run.run_id.clone(), view.run.possible_copies.clone()));
            }
            view.run.protocol == self.protocol
                && crate::run::records_these_steps(
                    dir,
                    &view.run.run_id,
                    &declared,
                    &view.steps.keys().collect(),
                )
        });
        if newest_copies.is_some() {
            self.observed_run_copies = newest_copies;
        }
        let Some(view) = matched else {
            return false;
        };
        // The records after this one are the older runs, read once.
        let previous_measures = brightfield_protocol::checks::previous_measures(&view, records);
        let held = self.run.as_ref().map(|run| run.run_id.clone());
        self.statuses = view.seam_statuses();
        self.assets.clone_from(&view.assets);
        self.steps.clone_from(&view.steps);
        self.edits = EditOverlay::default();
        self.run_is_preview = crate::run::preview_ids(dir).contains(&view.run.run_id);
        self.previous_measures = previous_measures;
        self.run = Some(view.run.clone());
        let waiting: Vec<StepRow> = self
            .sheet
            .rows()
            .iter()
            .filter(|row| self.typed.contains_key(&row.name))
            .cloned()
            .collect();
        let mut rows = super::spine::sheet_rows_of_run(&view, &self.graph_full, |step| {
            self.typed.contains_key(step)
        });
        rows.extend(waiting);
        self.sheet = StepsSheet::from_rows(rows);
        // A record of another run than the one held is newer than the log of
        // a run that wrote none, so it is the last run's now. The same record
        // taken on again (for example when a node preview lands) keeps the
        // user's fold state and layout untouched.
        if held.as_deref() != Some(view.run.run_id.as_str()) {
            self.run_log_unrecorded = false;
            if !self.apply_run_failure_auto_expand() {
                self.recompute_filter_matches();
            }
        } else {
            self.recompute_filter_matches();
        }
        true
    }

    /// The per-step lines recorded as steps finished during the current or
    /// last run; see [`Self::push_step_line`].
    #[must_use]
    pub fn step_lines(&self) -> &[String] {
        &self.step_lines
    }

    /// Append one step's completion line to the console's run log.
    ///
    /// Called during a run as each step turns terminal on the live stream, and
    /// again to restore those lines onto the reloaded model when the run lands.
    /// Clears any earlier run's captured log so [`Self::latest_log_entry`]
    /// reports the live step line until the finished run's log arrives.
    pub fn push_step_line(&mut self, line: String) {
        self.run_log = None;
        self.run_log_unrecorded = false;
        self.step_lines.push(line);
    }

    /// Clear any previous run's step lines and captured log when a new run
    /// begins.
    pub fn begin_run_log(&mut self) {
        self.step_lines.clear();
        self.run_log = None;
        self.run_log_unrecorded = false;
    }

    /// Clear accumulated step lines before replacing them from a landed run.
    pub fn clear_step_lines(&mut self) {
        self.step_lines.clear();
    }

    /// Whether the console is showing live step lines from a run whose
    /// captured log has not landed yet.
    #[must_use]
    pub fn has_live_step_lines(&self) -> bool {
        !self.step_lines.is_empty() && self.run_log.is_none()
    }

    /// What the last run started from this window printed, when this window
    /// started one.
    ///
    /// **Session-scoped**, and deliberately not a field of
    /// [`super::ProtocolInputs`]: the inputs are what is on disk, and `arc` writes a
    /// contract and a status stream and no log. So a document opened from a
    /// record has a run and no log, and the Log pane draws the run's header
    /// alone; a document whose run was taken in this window draws the header,
    /// any live step lines, and what the run printed, which is where a failed
    /// step's error text is.
    #[must_use]
    pub fn run_log(&self) -> Option<&str> {
        self.run_log.as_deref()
    }

    /// Keep `log` as what the last run printed — see [`Self::run_log`].
    /// Step lines pushed during the run stay ahead of it in the Run log pane.
    pub fn set_run_log(&mut self, log: String) {
        self.run_log = Some(log);
        self.run_log_unrecorded = false;
    }

    /// Keep `log` as what the last run printed, for a run that ended before
    /// `arc` wrote a record: any record the model holds is an earlier run's,
    /// so [`Self::latest_log_entry`] and [`Self::problems`] stop reading it.
    pub fn set_unrecorded_run_log(&mut self, log: String) {
        self.run_log = Some(log);
        self.run_log_unrecorded = true;
    }

    /// **The line the console's run panes head with**: which run, and what it
    /// came to.
    ///
    /// The record's run id and outcome, with a preview named ahead of its id,
    /// as the strip names it, so the panes never present a preview as the
    /// Protocol's run. Where the last run taken in this window wrote no
    /// record, [`NO_RECORD_HEADING`] instead, since any record held is an
    /// earlier run's. With neither, the not-run word.
    #[must_use]
    pub fn run_heading(&self) -> String {
        if self.last_run_unrecorded() {
            return NO_RECORD_HEADING.to_owned();
        }
        self.run().map_or_else(
            || self.last_run_word().to_string(),
            |run| {
                if self.run_is_preview() {
                    format!(
                        "{} \u{b7} {} \u{b7} {}",
                        self.last_run_label(),
                        run.run_id,
                        self.last_run_word()
                    )
                } else {
                    format!("{} \u{b7} {}", run.run_id, self.last_run_word())
                }
            },
        )
    }

    /// The value the last recorded run used for the parameter `name`.
    #[must_use]
    pub fn last_run_param(&self, name: &str) -> Option<String> {
        let (_, value) = self.run()?.params.iter().find(|(key, _)| key == name)?;
        Some(param_text(value))
    }

    /// The values the last recorded run used, by each parameter's name in
    /// capitals, as a step's SQL reads them. One the record does not hold is
    /// left out, so SQL that needs it is refused and not read with a stand-in
    /// (`a_value_the_record_does_not_hold_is_not_given`).
    pub(crate) fn last_run_params(&self) -> std::collections::BTreeMap<String, String> {
        let params = self.run().map(|run| run.params.as_slice());
        let params = params.unwrap_or_default().iter();
        params
            .filter(|(_, value)| {
                value != "null" && !brightfield_protocol::checks::is_redacted(value)
            })
            .map(|(name, value)| (name.to_uppercase(), param_text(value)))
            .collect()
    }

    /// **The parameters the last run used**, each with its value and where the
    /// value came from, for the line under the Run log's heading. It is read
    /// from the run's record, so it is what arc ran with, and a value arc keeps
    /// out of the record is not shown. `None` when the record names no parameter.
    #[must_use]
    pub fn run_params_line(&self) -> Option<String> {
        if self.last_run_unrecorded() {
            return None;
        }
        let run = self.run().filter(|run| !run.params.is_empty())?;
        let said: Vec<String> = run
            .params
            .iter()
            .map(|(key, value)| {
                let from = match run.param_sources.get(key).map(String::as_str) {
                    Some("cli") => " (set for this run)",
                    Some("target") => " (from the target)",
                    Some("env") => " (from the environment)",
                    Some("default") => " (default)",
                    _ => "",
                };
                format!("{key} = {}{from}", param_text(value))
            })
            .collect();
        Some(said.join(" \u{b7} "))
    }

    /// Whether the last run taken in this window ended without a record — see
    /// [`Self::set_unrecorded_run_log`].
    #[must_use]
    pub fn last_run_unrecorded(&self) -> bool {
        self.run_log.is_some() && self.run_log_unrecorded
    }

    /// **The console's latest entry**: the one line its strip carries while
    /// it is open.
    ///
    /// While a run is streaming step lines, the newest step line (`load · ok`,
    /// or `load · ok · 1.2s` when the stream supplies a duration).
    /// Otherwise the run's state, `last run · <word>`, read off the run record,
    /// which is the one typed source for it. Where the last run taken in this
    /// window ended before `arc` wrote a record, the log's last line instead,
    /// even over an earlier run's record: that record is not this run's, and
    /// the log says why this one stopped.
    ///
    /// `None` for a Protocol with **no steps**, which is what a composed
    /// dashboard's window holds: a run of no steps has no state worth a line,
    /// and the strip draws its names alone.
    #[must_use]
    pub fn latest_log_entry(&self) -> Option<String> {
        if self.sheet.is_empty() {
            return None;
        }
        if self.has_live_step_lines() {
            return self.step_lines.last().cloned();
        }
        let logged = self
            .run_log()
            .filter(|_| self.run.is_none() || self.run_log_unrecorded)
            .and_then(|log| log.lines().map(str::trim).rfind(|line| !line.is_empty()))
            .or_else(|| {
                (self.run.is_none() || self.run_log_unrecorded)
                    .then(|| self.step_lines.last().map(String::as_str))
                    .flatten()
            });
        Some(logged.map_or_else(
            || format!("{} \u{b7} {}", self.last_run_label(), self.last_run_word()),
            str::to_owned,
        ))
    }

    /// **The last run's problems**: each step the run record marks failed, in
    /// run order, with what the record says of it.
    ///
    /// Empty where no run stands behind the document, where the last run in
    /// this window wrote no record (the record held is an earlier run's), and
    /// where the run had no failed step. What a step's message is: the issue the graph carries
    /// on each asset the step makes, which says what the failure left
    /// unmade, or [`NO_MESSAGE`] where the graph carries no issue for it,
    /// since the run record carries no error text of its own.
    #[must_use]
    pub fn problems(&self) -> Vec<Problem> {
        if self.run.is_none() || self.last_run_unrecorded() {
            return Vec::new();
        }
        // A warn check leaves its step succeeded, and is still something the
        // analyst should read.
        let mut failed: Vec<&StepView> = self
            .steps
            .values()
            .filter(|step| {
                step.state == StepState::Failed
                    || step
                        .check
                        .as_ref()
                        .is_some_and(|c| CheckOutcome::of(c).flagged())
            })
            .collect();
        failed.sort_by_key(|step| {
            self.graph_full
                .seams
                .get(&step.name)
                .map_or(usize::MAX, |seam| seam.index)
        });
        failed
            .into_iter()
            .map(|step| {
                let issues: Vec<&str> = self
                    .graph_full
                    .nodes
                    .values()
                    .filter(|node| node.step.as_ref() == Some(&step.name))
                    .filter_map(|node| node.issue.as_deref())
                    .collect();
                if let Some(check) = &step.check {
                    return Problem {
                        step: step.label.clone(),
                        message: check_message(check),
                        check: Some(check.clone()),
                    };
                }
                Problem {
                    step: step.label.clone(),
                    message: if issues.is_empty() {
                        NO_MESSAGE.to_owned()
                    } else {
                        issues.join("; ")
                    },
                    check: None,
                }
            })
            .collect()
    }

    /// The word the ledger strip's summary reads after *last run*.
    ///
    /// The run record is the one typed source for the run's state. Where
    /// [`ProtocolModel::run`] answers `Some`, that run's own outcome is the
    /// word, through [`outcome_word`]. Where it answers `None`, the absence of
    /// a run IS the not-run state: [`brightfield_protocol::contract::Outcome`] carries no variant for a run
    /// that did not happen, so reading `None` as [`NOT_RUN`] is what saves the
    /// strip from a second carrier invented to say it.
    ///
    /// The per-step `statuses` map is the step-level carrier and words the
    /// spine's step rows through `status_word`; it does not reach here. A
    /// document can therefore hold a run whose outcome differs from any one
    /// step's status without the two contradicting each other on the screen,
    /// which is what `the_status_band_reads_the_run_and_the_spine_reads_the_step`
    /// holds apart for a Protocol that has not run.
    #[must_use]
    pub fn last_run_word(&self) -> &'static str {
        self.run
            .as_ref()
            .map_or(NOT_RUN, |run| outcome_word(run.outcome))
    }

    /// The seam statuses keyed by step id.
    #[must_use]
    pub fn statuses(&self) -> &BTreeMap<StepId, SeamStatus> {
        &self.statuses
    }

    /// Each step's [`meridian_egui::StepMark`], combining its seam status,
    /// recorded run state, pending edits and typed-SQL status — the same rules
    /// `Self::make_step_row` applies to list rows, so the list, the thin
    /// column and the DAG share one state per step.
    ///
    /// Every step of the Protocol has a mark, whether or not the graph draws
    /// it, so the number on Run does not move as the graph is folded
    /// (`every_step_that_has_not_run_is_marked_however_the_graph_is_folded`).
    #[must_use]
    pub fn step_marks(&self) -> BTreeMap<StepId, meridian_egui::StepMark> {
        let mut out = BTreeMap::new();
        let mut steps: BTreeSet<&StepId> = self.statuses.keys().collect();
        steps.extend(self.graph_full.seams.keys());
        for step in steps {
            let status = self
                .statuses
                .get(step)
                .copied()
                .unwrap_or(SeamStatus::NotRun);
            let recorded = self.steps.get(step).map_or(RunState::NeverRun, |s| {
                run_state_recorded(Some(s.state), s.skip_reason_kind())
            });
            let effective = self.edits.apply(step, recorded);
            let state = if self.typed.contains_key(step) {
                SpineState::NotRun
            } else {
                crate::spine::spine_state(status, effective)
            };
            out.insert(step.clone(), spine_state_mark(state));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use brightfield_protocol::collapse_families;
    use brightfield_protocol::contract::{SkipReason, StepState};
    use brightfield_protocol::contract_graph::SeamStatus;
    use brightfield_protocol::layout::Flow;
    use brightfield_workbench::subject::RunState;

    use super::super::load::load_contract_str;
    use super::super::ProtocolModel;
    use super::{run_state_recorded, step_status_word, EditOverlay};

    #[test]
    fn a_value_the_record_does_not_hold_is_not_given() {
        let mut inputs = load_contract_str(chain_json().as_bytes()).expect("the contract loads");
        let run = inputs.run.as_mut().expect("a run");
        run.params = [
            ("region", "\"north\""),
            ("top", "5"),
            ("api_token", "\"***REDACTED***\""),
            ("from_env", "\"[redacted]\""),
            ("unset", "null"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .to_vec();
        let model = ProtocolModel::new(inputs, Flow::Vertical);
        let given: Vec<(String, String)> = model.last_run_params().into_iter().collect();
        assert_eq!(
            given,
            [("REGION", "north"), ("TOP", "5")].map(|(n, v)| (n.to_string(), v.to_string()))
        );
    }

    // -- Run-state: the data-honesty channel --------------------------------

    /// A seven-step chain contract, every step a recorded success except s4
    /// (a hash-clean skip — the engine's own freshness proof).
    fn chain_view() -> brightfield_protocol::ContractView {
        brightfield_protocol::view_from_contract_bytes(chain_json().as_bytes()).expect("chain view")
    }

    /// The run record [`chain_view`] reads: s1 to s7 in a line, s4 skipped as
    /// `hash_clean` and the rest succeeded.
    fn chain_json() -> String {
        let mut assets = String::new();
        let mut steps = String::new();
        for i in 1..=7 {
            let consumed_by = if i < 7 {
                format!(r#"["s{}"]"#, i + 1)
            } else {
                "[]".to_string()
            };
            assets.push_str(&format!(
                r#"{}{{ "id": "table:a{i}", "name": "a{i}", "kind": "table",
                     "produced_by": "s{i}", "consumed_by": {consumed_by} }}"#,
                if i > 1 { "," } else { "" },
            ));
            let reads = if i > 1 {
                format!(r#"["a{}"]"#, i - 1)
            } else {
                "[]".to_string()
            };
            let status = if i == 4 {
                r#"{ "state": "skipped", "skip_reason": "hash_clean" }"#
            } else {
                r#"{ "state": "success" }"#
            };
            steps.push_str(&format!(
                r#"{}{{ "name": "s{i}", "kind": "sql",
                     "sql": {{ "model_path": "models/s{i}.sql",
                               "sql_hash": "h{i}",
                               "statements": [ {{ "produces": ["a{i}"], "reads": {reads} }} ] }},
                     "status": {status} }}"#,
                if i > 1 { "," } else { "" },
            ));
        }
        format!(
            r#"{{ "contract_version": "b4/1",
                  "run": {{ "run_id": "r1", "protocol": {{ "name": "chain" }},
                            "outcome": "success" }},
                  "assets": [{assets}], "steps": [{steps}] }}"#
        )
    }

    /// The recorded run-state for a step of the chain view, composed the way
    /// the inspector composes it: state + typed skip reason, ingested.
    fn recorded(view: &brightfield_protocol::ContractView, step: &str) -> RunState {
        let s = &view.steps[step];
        run_state_recorded(Some(s.state), s.skip_reason_kind())
    }

    /// THE honesty test: editing an upstream step labels every downstream
    /// preview stale — not merely re-rendered — while the contract on disk
    /// still records success, because nothing ran. The un-edited upstream
    /// step keeps its recorded verdict.
    #[test]
    fn editing_an_upstream_step_labels_downstream_previews_stale_without_running() {
        let view = chain_view();
        let mut edits = EditOverlay::default();
        assert!(edits.is_empty(), "the read-only view starts un-edited");
        edits.mark_edited("s2", &view.graph);

        // The edited step itself: stale by its own edit.
        assert_eq!(
            edits.apply("s2", recorded(&view, "s2")),
            RunState::StaleOwnEdit
        );

        // Every dependent: the CONTRACT still says fresh (nothing ran — that
        // is the point), and the REPRESENTATION refuses to present it as
        // current anyway. This includes s4, whose hash-clean skip was proof
        // of freshness against the pipeline the run saw, not this one.
        for step in ["s3", "s4", "s5", "s6", "s7"] {
            let contract_says = recorded(&view, step);
            assert_eq!(
                contract_says,
                RunState::Fresh,
                "{step}: the recorded verdict is still fresh — nothing ran"
            );
            let labelled = edits.apply(step, contract_says);
            assert_eq!(
                labelled,
                RunState::StaleUpstream,
                "{step}: downstream of the edit, so labelled stale"
            );
            assert!(
                !labelled.is_current(),
                "{step}: a stale preview may never claim current"
            );
            assert_ne!(
                labelled.label(),
                RunState::Fresh.label(),
                "{step}: the stale label is visibly different words, not a re-render"
            );
        }

        // Upstream of the edit: untouched, and honestly still fresh.
        assert_eq!(edits.apply("s1", recorded(&view, "s1")), RunState::Fresh);
    }

    /// The ingestion rules: success reads fresh; a skip reads fresh only on
    /// the engine's typed freshness proof; an unproven skip, an unknown
    /// state and a missing record all refuse the claim; failure reads failed.
    #[test]
    fn run_state_is_ingested_from_recorded_state_and_typed_skip_reason() {
        use StepState::{Failed, Skipped, Success, Unknown};
        assert_eq!(run_state_recorded(Some(Success), None), RunState::Fresh);
        assert_eq!(
            run_state_recorded(Some(Skipped), Some(SkipReason::HashClean)),
            RunState::Fresh,
            "a hash-clean skip is the engine's own proof of freshness"
        );
        assert_eq!(
            run_state_recorded(Some(Skipped), Some(SkipReason::PreconditionFresh)),
            RunState::Fresh
        );
        assert_eq!(
            run_state_recorded(Some(Skipped), None),
            RunState::NeverRun,
            "a skip without a typed reason proves nothing — never green"
        );
        assert_eq!(
            run_state_recorded(Some(Skipped), Some(SkipReason::Other)),
            RunState::NeverRun
        );
        assert_eq!(run_state_recorded(Some(Failed), None), RunState::Failed);
        assert_eq!(run_state_recorded(Some(Unknown), None), RunState::NeverRun);
        assert_eq!(run_state_recorded(None, None), RunState::NeverRun);
    }

    /// Overlay precedence: an own edit beats everything (including a prior
    /// failure — the definition has moved on); a recorded failure stays
    /// visible under an upstream edit; an empty overlay changes nothing.
    #[test]
    fn edit_overlay_precedence_keeps_the_most_recent_fact_first() {
        let view = chain_view();
        let mut edits = EditOverlay::default();
        edits.mark_edited("s2", &view.graph);

        assert_eq!(
            edits.apply("s2", RunState::Failed),
            RunState::StaleOwnEdit,
            "the user's own edit is the newest fact about s2"
        );
        assert_eq!(
            edits.apply("s3", RunState::Failed),
            RunState::Failed,
            "a failure downstream of the edit stays visible — it is the more actionable signal"
        );
        assert_eq!(
            edits.apply("s3", RunState::NeverRun),
            RunState::StaleUpstream
        );

        let empty = EditOverlay::default();
        for state in RunState::ALL {
            assert_eq!(
                empty.apply("s3", state),
                state,
                "an empty overlay keeps the contract's word"
            );
        }
    }

    /// The inspector's facts carry the ingested pair, and composing them
    /// yields the two-channel disagreement that motivates the second field:
    /// s4 is "skipped" as execution and fresh as data.
    #[test]
    fn inspector_facts_compose_to_the_data_channel() {
        let view = chain_view();
        let graph = collapse_families(&view.graph);
        let statuses = view.seam_statuses();
        let a4 = graph
            .nodes
            .keys()
            .find(|k| k.ends_with(".a4"))
            .expect("a4 node")
            .clone();
        let facts = brightfield_protocol::inspector_for(
            &graph,
            &view.assets,
            &view.steps,
            &statuses,
            Some(&a4),
        );
        assert_eq!(
            facts.status,
            SeamStatus::Skipped,
            "execution channel: skipped"
        );
        assert_eq!(
            run_state_recorded(facts.step_state, facts.skip_reason),
            RunState::Fresh,
            "data channel: the typed hash-clean skip is proof of freshness"
        );
        assert_eq!(
            step_status_word(facts.status, facts.skip_reason, false),
            brightfield_protocol::UP_TO_DATE,
            "the inspector words a proven skip as current, not as a step that did not happen"
        );
    }

    /// A table whose step the run skipped as current reads up to date, until an
    /// edit to its step or one above it overtakes the run's proof.
    #[test]
    fn an_edit_since_the_run_takes_back_up_to_date() {
        let model_with = |edited: Option<&str>| {
            let mut inputs = load_contract_str(chain_json().as_bytes()).expect("chain inputs");
            if let Some(step) = edited {
                let graph = inputs.graph_full.clone();
                inputs.edits.mark_edited(step, &graph);
            }
            ProtocolModel::new(inputs, Flow::Vertical)
        };
        let state_of_a4 = |model: &ProtocolModel| {
            let node = model.node_of_step_table("a4").expect("a4 node").clone();
            model.column_table(&node).expect("a4 table").state
        };
        let sheet_of_s4 = |model: &ProtocolModel| {
            let row = model.sheet().rows().iter().find(|row| row.name == "s4");
            row.expect("s4 row").status
        };
        let fresh = model_with(None);
        assert_eq!(state_of_a4(&fresh), brightfield_protocol::UP_TO_DATE);
        assert_eq!(sheet_of_s4(&fresh), brightfield_protocol::UP_TO_DATE);
        assert!(
            fresh.step_ran("s4"),
            "a step skipped as current has its table"
        );
        for edited in ["s4", "s2"] {
            let model = model_with(Some(edited));
            assert_eq!(state_of_a4(&model), "skipped", "edit on {edited}");
            assert_eq!(sheet_of_s4(&model), "skipped", "edit on {edited}");
            assert!(model.step_ran("s4"), "an edit does not take the table away");
        }
    }

    /// Only a skip whose reason proves the table current reads up to date; a
    /// skip the reader cannot vouch for, and every other status, keep their
    /// own words.
    #[test]
    fn only_a_proven_skip_reads_up_to_date() {
        assert_eq!(
            step_status_word(
                SeamStatus::Skipped,
                Some(SkipReason::PreconditionFresh),
                false
            ),
            brightfield_protocol::UP_TO_DATE
        );
        assert_eq!(
            step_status_word(SeamStatus::Skipped, Some(SkipReason::Other), false),
            "skipped"
        );
        assert_eq!(
            step_status_word(SeamStatus::Skipped, None, false),
            "skipped"
        );
        assert_eq!(
            step_status_word(SeamStatus::Skipped, Some(SkipReason::HashClean), true),
            "skipped",
            "an edit since the run takes back the proof"
        );
        assert_eq!(
            step_status_word(SeamStatus::Ok, Some(SkipReason::HashClean), false),
            "ok"
        );
    }

    /// A step inside a folded stage, or a check, which makes no table, is owed
    /// a run as much as one the graph draws.
    #[test]
    fn every_step_that_has_not_run_is_marked_however_the_graph_is_folded() {
        let yaml = "\
name: quakes
steps:
  - name: load
    sql: models/load.sql
  - name: strong
    sql: models/strong.sql
  - name: strong_has_rows
    check: models/strong_has_rows.sql
    risk: an empty table reads as no strong quakes
";
        let models = [
            (
                "models/load.sql",
                "CREATE TABLE quakes AS SELECT * FROM read_csv('quakes.csv')",
            ),
            (
                "models/strong.sql",
                "CREATE TABLE strong AS SELECT * FROM quakes WHERE mag > 6",
            ),
            (
                "models/strong_has_rows.sql",
                "SELECT 1 WHERE (SELECT count(*) FROM strong) = 0",
            ),
        ];
        let inputs = super::super::load::load_protocol_str(yaml, &models).expect("inputs");
        let mut model = ProtocolModel::new(inputs, Flow::Vertical);
        let every_step: std::collections::BTreeMap<_, _> = ["load", "strong", "strong_has_rows"]
            .map(|step| (step.to_string(), meridian_egui::StepMark::NotRun))
            .into();
        let drawn = |model: &ProtocolModel, step: &str| {
            let mut nodes = model.displayed_graph().nodes.values();
            nodes.any(|n| n.step.as_deref() == Some(step))
        };

        model.expand_all_folds();
        assert!(drawn(&model, "strong") && !drawn(&model, "strong_has_rows"));
        assert_eq!(model.step_marks(), every_step, "expanded");

        let stages: Vec<_> = model.folded.bands.iter().map(|b| b.id.clone()).collect();
        for stage in stages {
            model.toggle_stage_fold(&stage);
        }
        assert!(!drawn(&model, "load") && !drawn(&model, "strong"));
        assert_eq!(model.step_marks(), every_step, "every stage folded");

        model.reset_compact();
        assert_eq!(model.step_marks(), every_step, "compact");
    }

    /// Re-adopting the same run record (for example when a node preview lands)
    /// must not re-expand a stage the user deliberately folded back, nor bump
    /// `layout_gen` (`same_run_adoption_preserves_folded_failed_stage`).
    #[test]
    fn same_run_adoption_preserves_folded_failed_stage() {
        let dir = tempfile::tempdir().expect("tempdir");
        let failed_json = |run_id: &str| {
            format!(
                r#"{{ "contract_version": "b4/1",
                      "run": {{ "run_id": "{run_id}", "protocol": {{ "name": "chain" }},
                                "outcome": "failed" }},
                      "assets": [
                        {{ "id": "table:a1", "name": "a1", "kind": "table",
                           "produced_by": "s1", "consumed_by": ["s2"] }},
                        {{ "id": "table:a2", "name": "a2", "kind": "table",
                           "produced_by": "s2", "consumed_by": [] }}
                      ],
                      "steps": [
                        {{ "name": "s1", "kind": "sql",
                           "sql": {{ "model_path": "models/s1.sql", "sql_hash": "h1",
                                     "statements": [ {{ "produces": ["a1"], "reads": [] }} ] }},
                           "status": {{ "state": "failed" }} }},
                        {{ "name": "s2", "kind": "sql",
                           "sql": {{ "model_path": "models/s2.sql", "sql_hash": "h2",
                                     "statements": [ {{ "produces": ["a2"], "reads": ["a1"] }} ] }},
                           "status": {{ "state": "skipped" }} }}
                      ] }}"#
            )
        };

        let runs_dir = crate::run::runs_dir(dir.path());
        std::fs::create_dir_all(&runs_dir).expect("runs dir");
        std::fs::write(runs_dir.join("r1.json"), failed_json("r1")).expect("write r1");

        let inputs = load_contract_str(failed_json("r1").as_bytes()).expect("inputs");
        let mut model = ProtocolModel::new(inputs, Flow::Vertical);
        let stage_id = model
            .folded
            .bands
            .iter()
            .find(|b| b.step_ids.iter().any(|s| s == "s1"))
            .expect("stage holding failed step s1")
            .id
            .clone();

        // User explicitly folds the stage containing failed step s1.
        if model.fold_state.open_stages.contains(&stage_id) {
            model.toggle_stage_fold(&stage_id);
        }
        assert!(!model.fold_state.open_stages.contains(&stage_id));
        let before_gen = model.layout_gen();

        // Re-adopting the same run_id ("r1") keeps the stage folded and does
        // not re-layout.
        assert!(model.adopt_newest_run(dir.path()));
        assert!(
            !model.fold_state.open_stages.contains(&stage_id),
            "same-run adoption must preserve user's folded stage"
        );
        assert_eq!(
            model.layout_gen(),
            before_gen,
            "same-run adoption must not bump layout_gen"
        );

        // Adopting a genuinely newer run_id ("r2") auto-expands the failed stage.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(runs_dir.join("r2.json"), failed_json("r2")).expect("write r2");
        assert!(model.adopt_newest_run(dir.path()));
        assert!(
            model.fold_state.open_stages.contains(&stage_id),
            "new run failure must auto-expand stage holding failed step s1"
        );
    }
}
