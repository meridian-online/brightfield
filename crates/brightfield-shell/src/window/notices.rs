//! The window's standing notices: the banners over what a chart document's
//! load had to say and over a chart the engine would not fully draw, the
//! banners over a Protocol folder's steps or manifest that could not be read,
//! and the refused-access banner over the paths the system refused the
//! window, with the question that asks for a refused folder.

use std::path::PathBuf;

use brightfield_conformance::AdvisoryKind;
use meridian_egui::{Notification, NotificationId, Severity};

use super::{plural, Ask, GrantAsk, GrantThen, MeridianApp, ProtocolOpenTelemetry};

/// What the banner over a Protocol file arc will not read says after arc's reason.
const READING_REFUSED_REMEDY: &str = "Fix arcform.yaml, then open the Protocol again.";

/// The banner saying the system refused a read or a write, naming the paths
/// (raised as the window opens a Protocol, and after its runs).
pub const REFUSED_BANNER: &str = "refused-access";

/// The banner over a chart some of whose pictures were not drawn.
const PICTURES_BANNER: &str = "chart-pictures";

/// The title of [`REFUSED_BANNER`].
pub const REFUSED_TITLE: &str = "Brightfield cannot access a file";

/// The standing warning banner naming files beside `arcform.yaml` that a run
/// record flagged under `run.protocol.possible_copies`.
pub const POSSIBLE_COPIES_BANNER: &str = "protocol-possible-copies";

/// Distinct non-empty file names from `copies`, preserving the order the run
/// record listed them in.
fn possible_copy_files(copies: &[brightfield_protocol::PossibleCopy]) -> Vec<String> {
    let mut files = Vec::new();
    for copy in copies {
        let name = copy.file.trim();
        if !name.is_empty() && !files.iter().any(|existing| existing == name) {
            files.push(name.to_string());
        }
    }
    files
}

/// Title and body for the possible-copies warning banner over one or more
/// distinct file names.
fn possible_copies_notice(files: &[String]) -> (String, String) {
    if let [file] = files {
        (
            "Possible copy beside this Protocol file".to_string(),
            format!(
                "Brightfield ran arcform.yaml and did not read {file}. A synced drive may have \
                 set it aside after a conflict; check it for steps to keep, then move or remove \
                 it."
            ),
        )
    } else {
        (
            format!("{} possible copies beside this Protocol file", files.len()),
            format!(
                "Brightfield ran arcform.yaml and did not read these files: {}. A synced drive \
                 may have set them aside after a conflict; check them for steps to keep, then \
                 move or remove them.",
                files.join(", ")
            ),
        )
    }
}

impl MeridianApp {
    /// Raise a banner for everything the chart document's load had to say,
    /// and take down whatever the previous document's load had said.
    ///
    /// One banner per distinct feature this build does not draw, titled with
    /// its plain name where it has one and its Mosaic **wire name**, the
    /// string the reader wrote in their own file and can search for. Its body
    /// says what that costs, and how often the file uses it when that is more
    /// than once. Nine `rule` marks are one problem, so nine occurrences
    /// make one banner; two different features are two problems and make two.
    ///
    /// Then one banner carrying every advisory: the parse and analysis
    /// warnings. Grouped, because a wall of separate banners would bury the
    /// blockers above them, with every distinct line in the body, because a
    /// warning summarised into a count has not been told. Its title says the
    /// settings "were not used" only when every advisory is an unused
    /// setting, by its typed kind; with any note that something was not
    /// drawn, was drawn differently or does not work, it says "notes about"
    /// (`mixed_unused_setting_and_repeated_colours_uses_notes_heading`).
    pub(super) fn say_load_diagnostics(&mut self) {
        for id in std::mem::take(&mut self.diagnostic_banners) {
            self.notifications.dismiss(id);
        }
        for id in std::mem::take(&mut self.check_banners) {
            self.notifications.dismiss(id);
        }
        self.last_check_state.clear();
        // The dismissed-fault memory belongs to the document that raised it.
        // Two documents can produce a byte-identical fault, and without this a
        // fault dismissed on the first would open the second already silenced —
        // narrow, since any fault-free frame resets it, but free to close here
        // beside the banners it travels with.
        self.last_chart_fault = None;
        self.last_pictures_note = None;
        self.notifications
            .dismiss(NotificationId::new(PICTURES_BANNER));
        let diagnostics = self.charts.doc.composed.diagnostics.clone();
        let document = diagnostics
            .source
            .clone()
            .unwrap_or_else(|| "this chart".to_string());

        for name in diagnostics.blocking_names() {
            let occurrences: Vec<&brightfield_conformance::Diagnostic> = diagnostics
                .blocking()
                .into_iter()
                .filter(|d| d.wire_name == name)
                .collect();
            let title = match brightfield_conformance::plain_feature_name(&name) {
                Some(plain) => format!("Cannot show {plain} (`{name}`)"),
                None => format!("Cannot show `{name}`"),
            };
            let mut body = "Brightfield does not support this feature yet, so that part of the \
                            chart is not shown."
                .to_string();
            if occurrences.len() > 1 {
                body.push_str(&format!(
                    " It is used {} times in {document}.",
                    occurrences.len()
                ));
            }
            let id = NotificationId::composite("spec-diagnostics", &name);
            self.notifications
                .raise(Notification::new(id, Severity::Error, title).body(body));
            self.diagnostic_banners.push(id);
        }

        let mut lines: Vec<String> = Vec::new();
        for d in diagnostics.advisory() {
            // Said by a banner of its own (`say_pictures_left_out`).
            if d.advisory_kind == Some(AdvisoryKind::Pictures) {
                continue;
            }
            let line = d.to_string();
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        if !lines.is_empty() {
            let id = NotificationId::new("spec-advisories");
            let title = if diagnostics.has_drawing_notes() {
                format!("{} about {document}", plural(lines.len(), "note", "notes"))
            } else if lines.len() == 1 {
                format!("1 setting in {document} was not used")
            } else {
                format!("{} settings in {document} were not used", lines.len())
            };
            self.notifications
                .raise(Notification::new(id, Severity::Warning, title).body(lines.join("\n")));
            self.diagnostic_banners.push(id);
        }

        self.sync_check_banners();
    }

    /// Synchronise the neutral-blue (`Info`) chart-quality check banners with
    /// the current composition's check diagnostics.
    ///
    /// Called at document load (below the blocking and advisory banners) and on
    /// each frame beside [`Self::say_interaction_fault`] so shelf edits, undo,
    /// and worker-loaded pages raise new check rules, update changed lines, and
    /// dismiss cleared rules immediately without re-raising a dismissed
    /// advisory banner or an unchanged dismissed check banner.
    pub(super) fn sync_check_banners(&mut self) {
        let diagnostics = &self.charts.doc.composed.diagnostics;
        let mut current: Vec<(brightfield_conformance::CheckRule, Vec<String>)> = Vec::new();
        for rule in diagnostics.check_rules() {
            let mut lines: Vec<String> = Vec::new();
            for d in diagnostics.checks_for(rule) {
                let line = d.to_string();
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
            if !lines.is_empty() {
                current.push((rule, lines));
            }
        }
        if current == self.last_check_state {
            return;
        }
        for (old_rule, _) in &self.last_check_state {
            if !current.iter().any(|(rule, _)| rule == old_rule) {
                self.notifications.dismiss(NotificationId::composite(
                    "spec-check",
                    old_rule.id_suffix(),
                ));
            }
        }
        let mut active_ids = Vec::with_capacity(current.len());
        for (rule, lines) in &current {
            let id = NotificationId::composite("spec-check", rule.id_suffix());
            active_ids.push(id);
            let unchanged = self
                .last_check_state
                .iter()
                .find(|(old_rule, _)| old_rule == rule)
                .is_some_and(|(_, old_lines)| old_lines == lines);
            if !unchanged {
                self.notifications.raise(
                    Notification::new(id, Severity::Info, rule.heading()).body(lines.join("\n")),
                );
            }
        }
        self.check_banners = active_ids;
        self.last_check_state = current;
    }

    /// Raise a banner for pictures an `image` mark could not draw, and take it
    /// down once there are none. A picture is read after its chart is drawn, so
    /// this is read each frame and not at the load. A note already said and
    /// dismissed is not said again until it says something else.
    pub(super) fn say_pictures_left_out(&mut self) {
        let id = NotificationId::new(PICTURES_BANNER);
        let note = self
            .charts
            .doc
            .composed
            .diagnostics
            .diagnostics
            .iter()
            .find(|d| d.advisory_kind == Some(AdvisoryKind::Pictures))
            .map(ToString::to_string);
        if note == self.last_pictures_note {
            return;
        }
        match &note {
            Some(said) => self.notifications.raise(
                Notification::new(id, Severity::Warning, "Some pictures were not drawn")
                    .body(said.clone()),
            ),
            None => {
                self.notifications.dismiss(id);
            }
        }
        self.last_pictures_note = note;
    }

    /// Raise a banner for a chart the engine would not fully draw, and take it
    /// down again the moment it would.
    ///
    /// A load diagnostic is what a spec had to say before anyone touched it;
    /// this is what a spec had to say only once someone did. The two cannot be
    /// merged, because the failure this reports is **not decidable at load**:
    /// a cross-filter column that a `query:` source does not expose has no
    /// schema to check against until DuckDB has one, so the binder's rejection
    /// is the first moment the fact exists. It used to go to stderr, which for
    /// a windowed application means the chart quietly emptied itself under a
    /// control that claimed to be filtering it and nothing on screen said so.
    ///
    /// One banner, replaced in place while the fault persists — a drag emits a
    /// value per frame and a stack of identical banners would bury the picture
    /// it is about.
    ///
    /// The headline comes from the fault rather than from here. A mark the
    /// binder rejected and a pan onto empty space are both "the gesture did not
    /// change the picture" and are not the same news, and the document is where
    /// the difference is known — see [`crate::app::ChartFault`].
    pub(super) fn say_interaction_fault(&mut self) {
        let id = NotificationId::new("chart-interaction-fault");
        match self.charts.doc.chart_fault() {
            // Raise on the frame the fault appears, and on any frame it says
            // something different. NOT on every frame it persists: `raise`
            // replaces in place, so that would put the banner back one frame
            // after the user dismissed it, and a mistyped column does not clear
            // until the spec is edited.
            Some(fault) if self.last_chart_fault.as_ref() != Some(&fault) => {
                self.last_chart_fault = Some(fault.clone());
                // The engine's whole words go to the log once, as the banner
                // that says their first line is raised.
                if let Some(log) = &fault.log {
                    eprintln!("warning: {}: {log}", fault.title);
                }
                self.notifications
                    .raise(Notification::new(id, Severity::Error, fault.title).body(fault.said));
            }
            Some(_) => {}
            None => {
                self.last_chart_fault = None;
                self.notifications.dismiss(id);
            }
        }
    }

    /// What the current chart document's load had to say — the read-only hook
    /// a headless test asks "did the window receive it?" through.
    #[must_use]
    pub fn load_diagnostics(&self) -> &brightfield_conformance::LoadDiagnostics {
        &self.charts.doc.composed.diagnostics
    }

    /// Raise the banner saying why the steps the folder's manifest holds after
    /// the load were not laid out, or take it down when they were — see
    /// [`crate::protocol::ProtocolInputs::folder_refused`]. Called wherever a Protocol document
    /// is taken on.
    pub(super) fn say_folder_refused(&mut self) {
        let banner = NotificationId::new("folder-steps");
        match self.protocol.doc.model.folder_refused() {
            Some(why) => {
                let why = why.to_string();
                eprintln!("the folder's steps were not laid out: {why}");
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not read saved steps")
                        .body(format!("{why}. Showing only the raw file for now.")),
                );
            }
            None => {
                self.notifications.dismiss(banner);
            }
        }
    }

    /// Raise a warning banner carrying arc's refusal when reading the
    /// manifest was refused on the agent-panels route, or dismiss it when the
    /// manifest read cleanly (see [`crate::protocol::ProtocolInputs::reading_refused`]). Called
    /// wherever a Protocol document is taken on or refreshed.
    pub(super) fn say_reading_refused(&mut self) {
        let banner = NotificationId::new("protocol-reading-refused");
        match self.protocol.doc.model.reading_refused() {
            Some(why) => {
                self.notifications.raise(
                    Notification::new(
                        banner,
                        Severity::Warning,
                        "Could not read this Protocol file",
                    )
                    .body(format!("{why}\n{READING_REFUSED_REMEDY}")),
                );
            }
            None => {
                self.notifications.dismiss(banner);
            }
        }
    }

    /// The `(run_id, files)` for the open Protocol's newest observed run record
    /// when it lists at least one possible synced-drive copy.
    pub(super) fn current_possible_copies(&self) -> Option<(String, Vec<String>)> {
        self.protocol
            .doc
            .model
            .observed_run_copies()
            .map(|(run_id, copies)| (run_id.to_string(), possible_copy_files(copies)))
            .or_else(|| {
                self.model
                    .as_ref()
                    .and_then(|model| model.observed_run_copies.as_ref())
                    .map(|(run_id, copies)| (run_id.clone(), possible_copy_files(copies)))
            })
            .filter(|(_, files)| !files.is_empty())
    }

    /// Raise a warning banner naming every file beside `arcform.yaml` that the
    /// held run record lists under `run.protocol.possible_copies`, or take it
    /// down when the run record names none (or no run stands behind the window).
    ///
    /// Keyed by `(run_id, files)` in [`Self::last_possible_copies`], so an
    /// in-place reload or layout refresh over the same run leaves a dismissed
    /// banner dismissed, while a newer run or a newly opened Protocol raises it
    /// again.
    pub(super) fn say_possible_copies(&mut self) {
        let banner = NotificationId::new(POSSIBLE_COPIES_BANNER);
        let Some(next) = self.current_possible_copies() else {
            self.last_possible_copies = None;
            self.notifications.dismiss(banner);
            return;
        };
        if self.last_possible_copies.as_ref() == Some(&next) {
            return;
        }
        let (title, body) = possible_copies_notice(&next.1);
        self.notifications
            .raise(Notification::new(banner, Severity::Warning, title).body(body));
        self.last_possible_copies = Some(next);
    }

    /// **Raise the refused-access banner over the open Protocol's refused model reads**, or take
    /// it down when there are none. Called beside [`Self::say_folder_refused`], so it follows the
    /// document swaps that one does. In the managed edition each refused folder is also asked for
    /// once, after the frame, and the Protocol opened again when it is granted. `ask` says whether
    /// this call may ask: an open or a run landing may, a lay-out again after a typed statement or
    /// a Save may not. A launch's restore, and a window holding unsaved work, report the folder in
    /// the banner and leave it to the next open or run to ask. In the full edition the banner names System Settings, since a grant there is not
    /// Brightfield's to make.
    ///
    /// A lay-out again (`Ask::Not`) reads the models again but no run, so the refusals the last
    /// run reported stay in the banner until the next run lands; an open or a run landing
    /// (`Ask::Now`) drops them, and a run landing notes its own after this call.
    pub(super) fn say_refused(&mut self, ask: Ask) {
        let mut now = self.protocol.doc.model.refusals();
        if ask == Ask::Not {
            for run in self.refused.iter().filter(|r| r.during.from_a_run()) {
                match now.iter_mut().find(|r| r.path == run.path) {
                    // The open's run said which step's file it was: that sentence stands.
                    Some(same) if run.during == crate::refusal::RefusedDuring::StepFile => {
                        same.during = run.during;
                    }
                    Some(_) => {}
                    None => now.push(run.clone()),
                }
            }
        }
        let was = std::mem::replace(&mut self.refused, now);
        // Printed once per path: a lay-out again after a run reads the same refusals.
        for refusal in self.refused.iter().filter(|r| !was.contains(r)) {
            eprintln!("refused access: {}", refusal.path.display());
        }
        self.raise_refused();
        if crate::edition::current().allows(crate::edition::Capability::UngrantedPaths) {
            return;
        }
        let folders: Vec<PathBuf> = self
            .refused
            .iter()
            .map(crate::refusal::Refusal::folder)
            .filter(|f| !self.refusal_asked.contains(f))
            // A folder a grant already covers was refused for another reason (its permissions),
            // which granting it again cannot lift.
            .filter(|f| {
                !crate::grants::store()
                    .needs(std::slice::from_ref(f))
                    .is_empty()
            })
            .fold(Vec::new(), |mut all, f| {
                if !all.contains(&f) {
                    all.push(f);
                }
                all
            });
        let Some(manifest) = self
            .refused
            .first()
            .and_then(|r| crate::refusal::manifest_above(&r.path))
        else {
            return;
        };
        if folders.is_empty() {
            return;
        }
        // Granting the folder opens the Protocol again, so the ask waits for an open or a run
        // over no unsaved work; a held-back ask is not counted as asked, and the next open or run
        // asks it.
        if ask == Ask::Not
            || self.grant_report_only
            || self.grant_ask.is_some()
            || self.has_unsaved_work()
        {
            return;
        }
        self.refusal_asked.extend(folders.iter().cloned());
        self.grant_ask = Some(GrantAsk {
            folders,
            why: crate::refusal::why_refused,
            then: GrantThen::Protocol(
                manifest.to_string_lossy().into_owned(),
                ProtocolOpenTelemetry::Internal,
            ),
            granted: Vec::new(),
            waiting: None,
        });
    }

    /// Note a refusal the failed run `finished` reports in its log, and raise the banner over it.
    /// Called on each way a run of the open Protocol lands: a graph, panel tiles, a shipped start
    /// or the model pane's Run.
    ///
    /// The refusals the previous run reported are dropped first, so a run that no longer meets
    /// one takes the banner down; the model reads' refusals stay until the models are read again.
    pub(super) fn note_run_refusal(&mut self, finished: &crate::run::Finished) {
        self.refused.retain(|r| !r.during.from_a_run());
        let Some(refusal) = crate::refusal::refusal_in_run(finished) else {
            self.raise_refused();
            return;
        };
        if self.refused.iter().all(|r| r.path != refusal.path) {
            eprintln!("refused access: {}", refusal.path.display());
            self.refused.push(refusal);
        }
        self.raise_refused();
    }

    /// Note the step file `path` that the preview run of an open was refused, and raise the
    /// refused-access banner over it. It stands until the next run lands, as a run's refusal does.
    /// The model read may have named the same file as unreadable already; the step file's
    /// sentence replaces its, since it says what to do about this one file.
    pub(super) fn note_refused_step_file(&mut self, path: PathBuf) {
        let during = crate::refusal::RefusedDuring::StepFile;
        match self.refused.iter_mut().find(|r| r.path == path) {
            Some(same) => same.during = during,
            None => {
                eprintln!("refused access: {}", path.display());
                self.refused.push(crate::refusal::Refusal { path, during });
            }
        }
        self.raise_refused();
    }

    /// The refused-access banner over [`Self::refused`], dismissed when it is empty.
    fn raise_refused(&mut self) {
        let banner = NotificationId::new(REFUSED_BANNER);
        if self.refused.is_empty() {
            self.notifications.dismiss(banner);
            return;
        }
        let body: Vec<String> = self
            .refused
            .iter()
            .map(crate::refusal::Refusal::sentence)
            .collect();
        self.notifications
            .raise(Notification::new(banner, Severity::Error, REFUSED_TITLE).body(body.join(" ")));
    }

    /// The paths the system refused this window, as the refused-access banner names them.
    #[must_use]
    pub fn refused(&self) -> &[crate::refusal::Refusal] {
        &self.refused
    }
}
