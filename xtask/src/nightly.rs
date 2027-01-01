//! The nightly gate: `cargo xtask nightly --sha <sha>` runs the tree's own
//! `cargo xtask ci --nightly` on main's head, under the pull-request gate's
//! lock and isolated environment, and posts its verdict on that commit as the
//! `nightly-gate` and `nightly-network` commit statuses, its drift report as
//! the `nightly-drift` status, and its report on open-analytics as the
//! `nightly-open-analytics` status.
//!
//! The order of a run: wait for a free gate lane until 05:30 local time, ahead
//! of every gate queued in the cargo wrapper; find the
//! pinned DuckDB CLI and the open-analytics checkout, going on without the
//! checkout when it is missing; run the tree's `cargo xtask ci --nightly` with
//! its output teed to a log; post the statuses; keep the `main-red`,
//! `nightly-network`, `nightly-drift` and `nightly-missing` issues in step. The run is started from the tree it gates, a worktree the
//! launcher made at main's head, so it makes no worktree of its own.
//!
//! Nothing is posted before the verdict: GitHub keeps one status per context
//! on a commit, so a `pending` at the start, or an `error` after an early
//! stop, would overwrite an earlier night's verdict on the same head. A run
//! that stops before its steps posts nothing and raises `nightly-missing`
//! instead; a run whose steps left no summary posts a `nightly-gate` failure.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime};

use crate::flags::{self, MAIN_RED, NIGHTLY_DRIFT, NIGHTLY_MISSING, NIGHTLY_NETWORK};
use crate::gate::{output_of, read_summary, Verdict};
use crate::isolate::{isolated_ci, run_teed, Lock, Scratch, Unready};
use crate::nightly_status;
use crate::runner::wall;

/// The commit status context for the gate's verdict, which says whether main
/// is red.
const GATE_CONTEXT: &str = "nightly-gate";
/// The commit status context for the network tests' verdict, which does not
/// make main red.
const NETWORK_CONTEXT: &str = "nightly-network";
/// The `cargo xtask ci` step whose verdict is posted as `NETWORK_CONTEXT`
/// rather than as part of the gate's.
const NETWORK_STEP: &str = "nightly-network";
/// The commit status context for the drift report: whether what this repo
/// holds still matches the published data. A finding is fixed in a batch, so
/// it never fails the gate's verdict or the run's exit code, and its flag asks
/// for no one.
const DRIFT_CONTEXT: &str = "nightly-drift";
/// The `cargo xtask ci` step whose verdict is posted as `DRIFT_CONTEXT`.
const DRIFT_STEP: &str = "nightly-drift";
/// The commit status context for the report on open-analytics: whether the
/// arc Brightfield pins opens the Protocols on open-analytics' main. Its
/// operators may run ahead of the pin, so the report says how far and never
/// fails the gate's verdict.
const REPORT_CONTEXT: &str = "nightly-open-analytics";
/// The `cargo xtask ci` step whose result is posted as `REPORT_CONTEXT` rather
/// than as part of the gate's.
const REPORT_STEP: &str = "sibling-manifests";
/// The start of the line the report's step ends its output with, which says
/// in a sentence what the report found.
const REPORT_LINE: &str = "open-analytics report: ";
/// GitHub caps a commit status description at 140 characters.
const DESCRIPTION_LIMIT: usize = 140;
/// The minute of the day the lock wait ends, 05:30 local. A full run that
/// starts then ends late in the morning.
const WAIT_ENDS: u32 = 5 * 60 + 30;
/// From noon on, a nightly started by hand waits until the next 05:30.
const NOON: u32 = 12 * 60;
/// The wait when the local time cannot be read: a 02:30 run's usual wait.
const USUAL_WAIT: Duration = Duration::from_secs(3 * 60 * 60);
/// The status a run gets whose summary shows no failed step though the run
/// exited non-zero.
const EXITED_NON_ZERO: &str = "the nightly's run failed though no step did";

/// A commit status to post: its state and description.
pub type Status = (&'static str, String);

fn say(message: &str) {
    eprintln!("cargo xtask nightly: {message}");
}

/// Where a nightly stopped before its steps gave a verdict.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NightStage {
    Lock,
    ScreenLocked,
    DuckDb,
    Start,
    NoSummary,
    Tree,
}

impl NightStage {
    /// The text for the stage. It is fixed, since the status it can become is
    /// public and the error behind it can carry the machine's paths.
    pub fn phrase(self) -> &'static str {
        match self {
            NightStage::Lock => "every gate lane was still held at 05:30",
            NightStage::ScreenLocked => {
                "the Mac's screen was locked; window tests hang until unlock"
            }
            NightStage::DuckDb => "the pinned DuckDB CLI is missing",
            NightStage::Start => "could not start the nightly's run",
            NightStage::NoSummary => "the nightly's run left no summary",
            NightStage::Tree => "the nightly's tree did not match the commit it was asked to gate",
        }
    }
}

/// How long to wait for a gate lane when the local time is `now_local`
/// (hour, minute): until 05:30, no wait from then until noon, and from noon
/// until the next day's 05:30, as `the_wait_ends_at_half_past_five` checks.
pub fn deadline_after(now_local: (u32, u32)) -> Duration {
    let (hour, minute) = now_local;
    let now = (hour * 60 + minute).min(24 * 60 - 1);
    let minutes = if now <= WAIT_ENDS {
        WAIT_ENDS - now
    } else if now < NOON {
        0
    } else {
        24 * 60 - now + WAIT_ENDS
    };
    Duration::from_secs(u64::from(minutes) * 60)
}

/// The local time as (hour, minute), from `date +%H%M`.
fn local_time() -> Result<(u32, u32), String> {
    let text = output_of("date", &["+%H%M"])?;
    let text = text.trim();
    let parsed = (text.len() == 4)
        .then(|| Some((text.get(..2)?.parse().ok()?, text.get(2..)?.parse().ok()?)))
        .flatten();
    parsed.ok_or_else(|| format!("`date +%H%M` printed {text:?}, not a time"))
}

/// Today's local date as `YYYYMMDD`, from `date +%Y%m%d`.
fn today() -> String {
    match output_of("date", &["+%Y%m%d"]) {
        Ok(day) => day.trim().to_owned(),
        Err(e) => {
            say(&format!("could not read today's date: {e}"));
            "undated".to_owned()
        }
    }
}

/// The failed steps that make main red: every one but those that post a
/// status of their own.
fn gate_failures(verdict: &Verdict) -> Vec<&String> {
    verdict
        .failed_all
        .iter()
        .filter(|name| ![NETWORK_STEP, DRIFT_STEP, REPORT_STEP].contains(&name.as_str()))
        .collect()
}

/// How many of a step's failing tests the `main-red` comment names. The log's
/// summary has them all.
const TESTS_NAMED: usize = 100;

/// Each step that makes main red by name, with its failing tests under it, for
/// the `main-red` comment. A commit status holds 140 characters, so it names
/// only the first. Empty when no step failed or the run left no summary, as
/// `the_main_red_comment_names_every_failed_step_and_test` checks.
fn failures_listed(summary: Option<&Verdict>) -> String {
    let Some(verdict) = summary else {
        return String::new();
    };
    let failed = gate_failures(verdict);
    if failed.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n\nFailed steps:\n");
    for step in failed {
        out.push_str(&format!("- {step}\n"));
        let tests: Vec<&String> = verdict
            .failing_tests
            .iter()
            .filter(|(of, _)| of == step)
            .map(|(_, test)| test)
            .collect();
        for test in tests.iter().take(TESTS_NAMED) {
            out.push_str(&format!("  - `{test}`\n"));
        }
        if tests.len() > TESTS_NAMED {
            out.push_str(&format!(
                "  - and {} more, named in the log's summary\n",
                tests.len() - TESTS_NAMED
            ));
        }
    }
    out.trim_end().to_owned()
}

/// The `nightly-gate` and `nightly-network` statuses a run's summary gives.
/// A failed `NETWORK_STEP` fails its own status and leaves the gate's, as
/// `network_failures_post_their_own_status_and_leave_the_gate_green` checks;
/// `REPORT_STEP` is left out of the gate's in the same way, and
/// [`report_status`] gives its status,
/// and a run without a readable summary is a gate failure. The network status is
/// `None` when the summary shows `NETWORK_STEP` neither passing nor failing,
/// as `a_run_without_a_summary_is_a_failure` checks for a run with no summary.
pub fn statuses_of(summary: Option<&Verdict>, took: Duration) -> (Status, Option<Status>) {
    let Some(verdict) = summary else {
        return (("failure", NightStage::NoSummary.phrase().to_owned()), None);
    };
    let time = wall(took);
    let failed = gate_failures(verdict);
    let gate = match failed.split_first() {
        None => (
            "success",
            format!("passed {} steps in {time}", verdict.passed),
        ),
        Some((first, rest)) => {
            let head = "failed at ";
            let more = if rest.is_empty() {
                String::new()
            } else {
                format!(" and {} more", rest.len())
            };
            let tail = format!("{more} after {} steps, {time}", verdict.passed);
            let room = DESCRIPTION_LIMIT.saturating_sub(head.len() + tail.chars().count());
            let shown = if first.chars().count() > room {
                let cut: String = first.chars().take(room.saturating_sub(1)).collect();
                format!("{cut}…")
            } else {
                (*first).clone()
            };
            ("failure", format!("{head}{shown}{tail}"))
        }
    };
    let network = if verdict.failed_all.iter().any(|name| name == NETWORK_STEP) {
        Some((
            "failure",
            "the network tests failed; they read published data and remote hosts".to_owned(),
        ))
    } else if verdict.passed_all.iter().any(|name| name == NETWORK_STEP) {
        Some(("success", "the network tests passed".to_owned()))
    } else {
        None
    };
    (gate, network)
}

/// True when the nightly's gate-relevant failures were caused solely by the
/// Mac's screen being locked (`screen_locked_nightly_stops_without_raising_main_red`),
/// so the nightly should raise `nightly-missing` instead of posting a false
/// `nightly-gate` failure and `main-red`.
pub fn gate_failed_only_by_screen_lock(summary: Option<&Verdict>) -> bool {
    let Some(verdict) = summary else {
        return false;
    };
    let gate_failed = gate_failures(verdict);
    !gate_failed.is_empty()
        && gate_failed
            .iter()
            .all(|name| verdict.screen_locked_steps.contains(name))
}

/// Wait for the Mac's screen to unlock before `deadline`, polling at `poll`
/// intervals without holding a gate lane or build slot, as
/// `nightly_waits_for_screen_unlock_before_deadline` and
/// `nightly_stops_when_screen_stays_locked_past_deadline` check.
fn wait_until_unlocked(
    deadline: SystemTime,
    poll: Duration,
    mut check: impl FnMut() -> Result<(), String>,
    say: impl Fn(&str),
) -> Result<(), String> {
    let mut announced = false;
    loop {
        match check() {
            Ok(()) => return Ok(()),
            Err(detail) => {
                if SystemTime::now() >= deadline {
                    return Err(detail);
                }
                if !announced {
                    say("the Mac's screen is locked; waiting for unlock until 05:30 without holding a gate lane");
                    announced = true;
                }
                let remaining = deadline
                    .duration_since(SystemTime::now())
                    .unwrap_or(Duration::ZERO);
                std::thread::sleep(poll.min(remaining));
            }
        }
    }
}

/// The `nightly-drift` status a run's summary gives: a failure when the drift
/// step found the published data moved, a success when it passed, and `None`
/// when the step neither passed nor failed. [`statuses_of`] leaves the step
/// out of the gate's verdict, as `drift_posts_its_own_status_and_leaves_the_gate_green`
/// checks.
pub fn drift_status(summary: Option<&Verdict>) -> Option<Status> {
    let verdict = summary?;
    if verdict.failed_all.iter().any(|name| name == DRIFT_STEP) {
        Some((
            "failure",
            "the drift report found the published data moved; fix it in a batch".to_owned(),
        ))
    } else if verdict.passed_all.iter().any(|name| name == DRIFT_STEP) {
        Some(("success", "the drift report found nothing".to_owned()))
    } else {
        None
    }
}

/// The `nightly-open-analytics` status a run's summary and log give: the
/// report's own sentence when its step passed, a failure when the step could
/// not report, which is when it had no open-analytics Protocols to read, and
/// `None` when the step neither passed nor failed. A Protocol the pinned arc
/// refuses leaves the step passing, as
/// `the_report_on_open_analytics_posts_on_its_own_status` checks.
pub fn report_status(summary: Option<&Verdict>, log: &str) -> Option<Status> {
    let verdict = summary?;
    if verdict.failed_all.iter().any(|name| name == REPORT_STEP) {
        return Some((
            "failure",
            "the report on open-analytics had no Protocols to read, or could not run; the nightly log says which"
                .to_owned(),
        ));
    }
    if !verdict.passed_all.iter().any(|name| name == REPORT_STEP) {
        return None;
    }
    let found = log
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(REPORT_LINE))
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or("the report on open-analytics ran; the nightly log has it");
    let text = if found.chars().count() > DESCRIPTION_LIMIT {
        let cut: String = found.chars().take(DESCRIPTION_LIMIT - 1).collect();
        format!("{cut}…")
    } else {
        found.to_owned()
    };
    Some(("success", text))
}

/// The variable that tells `scripts/nightly-network.sh` where libpostal's model is kept
/// between nights: the folder it sets as arc's asset store for the model's fetch and the one
/// test that runs with it.
pub const LIBPOSTAL_ASSETS_DIR: &str = "BRIGHTFIELD_LIBPOSTAL_ASSETS_DIR";

/// The folders under the gate's own (`gate_dir`) that the nightly's steps keep between
/// nights, each with the variable its step reads it from. The run's `HOME` is a scratch
/// folder deleted when it ends, so whatever must outlive a night is named here: the managed
/// DuckDB build, the parity check's two arc builds (one compiling DuckDB), and the 1.9 GB
/// address model, which would otherwise be a 763 MB download each night.
fn kept_folders(gate_dir: &Path) -> [(&'static str, PathBuf); 3] {
    [
        (
            "BRIGHTFIELD_DUCKDB_MANAGED_DIR",
            gate_dir.join("duckdb-managed"),
        ),
        ("BRIGHTFIELD_PARITY_DIR", gate_dir.join("duckdb-parity")),
        (LIBPOSTAL_ASSETS_DIR, gate_dir.join("assets")),
    ]
}

/// Run the nightly gate on `sha`, the head of the tree this command was built
/// from, and post its verdict. A `trial` run posts both statuses but raises
/// and clears no flag, since its commit is not main's.
pub fn run(sha: &str, trial: bool) -> ExitCode {
    let kata = OsStr::new("kata");
    let root = crate::repo_root();
    let day = today();
    let stopped = |stage: NightStage, detail: &str| {
        let _backstop = backstop();
        stop(kata, trial, &day, stage, detail)
    };
    // A tree that is not the commit gives no verdict on it: refused before
    // anything is posted, as a stop before the steps.
    if let Err(code) = read_tree(&root, sha, |e| stopped(NightStage::Tree, e)) {
        return code;
    }
    let Some(home) = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
    else {
        return stopped(
            NightStage::Start,
            "HOME is not set, and the nightly keeps its lock, target and logs under it",
        );
    };
    let gate_dir = crate::lanes::gate_dir(&home);
    let logs = gate_dir.join("logs");
    if let Err(e) = fs::create_dir_all(&logs) {
        return stopped(
            NightStage::Start,
            &format!("cannot create {}: {e}", logs.display()),
        );
    }
    let wait = local_time().map(deadline_after).unwrap_or_else(|e| {
        say(&format!(
            "could not read the local time, so the lock wait is the usual {}: {e}",
            wall(USUAL_WAIT)
        ));
        USUAL_WAIT
    });
    let sha7: String = sha.chars().take(7).collect();
    let deadline = SystemTime::now() + wait;
    // Wait for the Mac's screen to unlock up to the same 05:30 deadline
    // without holding a gate lane or build slot; if it is still locked past
    // the deadline, stop with `nightly-missing` instead of posting `main-red`.
    if let Err(e) = wait_until_unlocked(
        deadline,
        Duration::from_secs(30),
        || crate::screen_lock::check_unlocked("nightly"),
        say,
    ) {
        return stopped(NightStage::ScreenLocked, &e);
    }
    let tickets = crate::share::slots_dir().map(|slots| crate::lanes::tickets_dir(&slots));
    let lane = match crate::lanes::take_ahead_of_gates(
        &crate::lanes::lanes_dir(&home),
        crate::lanes::lane_count(),
        tickets.as_deref(),
        Some(deadline),
        &format!("the nightly on {sha7}"),
        say,
    ) {
        Ok(lane) => lane,
        Err(e) => return stopped(NightStage::Lock, &e),
    };
    say(&format!("running in gate lane {}", lane.number));
    crate::lanes::adopt_old_target(&gate_dir, &lane, &root, Some(deadline), say);

    let log = logs.join(format!("nightly-{sha7}-{day}.log"));
    let scratch = Scratch {
        root: root.clone(),
        dir: std::env::temp_dir().join(format!("brightfield-nightly-{}", std::process::id())),
        tree: None,
    };
    // A missing open-analytics checkout costs only the report on it: the run
    // goes ahead without one, and the report's step fails for want of it,
    // which posts on the report's own status and leaves the gate's alone.
    let target = lane.target();
    let isolated =
        |open_analytics| isolated_ci(&root, &root, &home, &lane.dir, &scratch.dir, open_analytics);
    let unready = |unready| match unready {
        Unready::Scratch(e) | Unready::OpenAnalytics(e) => stopped(NightStage::Start, &e),
        Unready::DuckDb(e) => stopped(NightStage::DuckDb, &e),
    };
    let mut command = match isolated(true) {
        Ok(command) => command,
        Err(Unready::OpenAnalytics(e)) => {
            say(&format!("running without the open-analytics checkout: {e}"));
            match isolated(false) {
                Ok(command) => command,
                Err(e) => return unready(e),
            }
        }
        Err(e) => return unready(e),
    };
    let summary = scratch.dir.join("summary.json");
    let share = crate::share::at_start();
    let threads = share.threads.to_string();
    let chose = format!(
        "running at {threads} cargo jobs and test threads: {}",
        share.why
    );
    say(&chose);
    command
        .arg("--nightly")
        .arg("--summary-json")
        .arg(&summary)
        .env("CARGO_BUILD_JOBS", &threads)
        .env("RUST_TEST_THREADS", &threads)
        .envs(kept_folders(&gate_dir));
    say(&format!(
        "running the nightly on {sha7}; the log is {}",
        log.display()
    ));
    let started = Instant::now();
    let status = match run_teed(command, &log, &format!("cargo xtask nightly: {chose}")) {
        Ok(status) => status,
        Err(e) => return stopped(NightStage::Start, &e),
    };
    let took = started.elapsed();
    let verdict = match fs::read_to_string(&summary)
        .map_err(|e| format!("cannot read {}: {e}", summary.display()))
        .and_then(|text| read_summary(&text))
    {
        Ok(verdict) => Some(verdict),
        Err(e) => {
            say(&e);
            None
        }
    };
    drop(scratch);
    if let Err(e) = crate::duckdb_times::finish(&lane.dir) {
        say(&format!("the next run will compile DuckDB again: {e}"));
    }
    crate::prune::after_run(&target, crate::prune::workspace_of(&root), say);
    if gate_failed_only_by_screen_lock(verdict.as_ref()) {
        return stopped(
            NightStage::ScreenLocked,
            "the Mac's screen locked during the nightly; re-run once unlocked",
        );
    }
    let (mut gate, network) = statuses_of(verdict.as_ref(), took);
    let report_text = fs::read_to_string(&log).unwrap_or_else(|e| {
        say(&format!("cannot read {}: {e}", log.display()));
        String::new()
    });
    let open_analytics = report_status(verdict.as_ref(), &report_text);
    let drift = drift_status(verdict.as_ref());
    if verdict.as_ref().is_some_and(|v| v.failed_all.is_empty()) && !status.success() {
        say(&format!(
            "the nightly's run exited with {status} though no step failed"
        ));
        gate = ("failure", EXITED_NON_ZERO.to_owned());
    }
    let _backstop = backstop();
    report(
        OsStr::new("gh"),
        kata,
        sha,
        &day,
        trial,
        &gate,
        &failures_listed(verdict.as_ref()),
        network.as_ref(),
        drift.as_ref(),
        open_analytics.as_ref(),
        &log,
    )
}

/// Refuse a tree that is not the commit the nightly is to post on: `head` is
/// the tree's `git rev-parse HEAD` and `changes` its `git status
/// --porcelain`. A status then names the commit whose code ran, as
/// `a_tree_that_is_not_the_commit_is_refused` checks.
pub fn check_tree(sha: &str, head: &str, changes: &str) -> Result<(), String> {
    let head = head.trim();
    if !head.eq_ignore_ascii_case(sha) {
        return Err(format!(
            "the tree's head is {head}, not {sha}: run the nightly from a tree at the commit it posts on"
        ));
    }
    if !changes.trim().is_empty() {
        return Err(format!(
            "the tree at {sha} has uncommitted changes, so its run would not be that commit's:\n{}",
            changes.trim_end()
        ));
    }
    Ok(())
}

/// Read the tree at `root` and hand `refuse` the reason unless it is `sha`,
/// unchanged.
fn read_tree(
    root: &Path,
    sha: &str,
    refuse: impl FnOnce(&str) -> ExitCode,
) -> Result<(), ExitCode> {
    let root = root.display().to_string();
    let checked = output_of("git", &["-C", &root, "rev-parse", "HEAD"]).and_then(|head| {
        let changes = output_of("git", &["-C", &root, "status", "--porcelain"])?;
        check_tree(sha, &head, &changes)
    });
    checked.map_err(|e| refuse(&e))
}

/// The backstop lock, which the nightly's flag writes and status posts run
/// under so that a gate reading the backstop meanwhile never races them; a
/// lock that cannot be taken is said and gone without.
fn backstop() -> Option<Lock> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
    crate::lanes::backstop_lock(
        &crate::lanes::gate_dir(Path::new(&home)),
        "the nightly, posting its verdict",
        say,
    )
    .map_err(|e| say(&format!("posting without the backstop lock: {e}")))
    .ok()
}

/// Say why the nightly stopped before its steps, and raise `nightly-missing`
/// with the stage's fixed phrase, unless this is a trial. No status is
/// posted, so the commit keeps its last real verdict.
fn stop(kata: &OsStr, trial: bool, day: &str, stage: NightStage, detail: &str) -> ExitCode {
    say(detail);
    let phrase = stage.phrase();
    println!("the nightly stopped before its steps: {phrase}");
    if !trial {
        let key = format!("the nightly stopped on {day}");
        flags::raise_with(kata, &NIGHTLY_MISSING, &key, &format!("{key}: {phrase}"));
    }
    ExitCode::FAILURE
}

/// Post the run's statuses on `sha` and, unless this is a trial, keep the
/// flags in step with the statuses that were posted. A flag follows only a
/// posted status, so it never says what no reader of the commit can see; a
/// `nightly-gate` that could not be posted raises `nightly-missing` instead,
/// as `a_verdict_that_could_not_be_posted_moves_no_flag_but_missing` checks.
/// The drift report is posted when the run gave one and keeps its own flag,
/// which asks for no one; the report on open-analytics is posted when the run
/// gave one and moves no flag. Exits 0 only on the gate's and the network's
/// successes, both posted, whatever either report says.
#[allow(clippy::too_many_arguments)]
fn report(
    gh: &OsStr,
    kata: &OsStr,
    sha: &str,
    day: &str,
    trial: bool,
    gate: &Status,
    failures: &str,
    network: Option<&Status>,
    drift: Option<&Status>,
    open_analytics: Option<&Status>,
    log: &Path,
) -> ExitCode {
    let sha7: String = sha.chars().take(7).collect();
    let post = |context: &str, (state, text): &Status| match nightly_status::post_status(
        gh, sha, context, state, text,
    ) {
        Ok(()) => {
            println!("{context} {state} on {sha7}: {text}");
            true
        }
        Err(e) => {
            say(&e);
            false
        }
    };
    let gate_posted = post(GATE_CONTEXT, gate);
    let network_posted = network.map(|status| post(NETWORK_CONTEXT, status));
    let drift_posted = drift.map(|status| post(DRIFT_CONTEXT, status));
    if let Some(status) = open_analytics {
        post(REPORT_CONTEXT, status);
    }
    println!("the full log is {}", log.display());
    if !trial {
        let log = log.display();
        if gate_posted {
            // This commit was pushed with a copy of the verdict before this
            // one, which would leave it red after it passed.
            let copy = format!("Nightly on {sha7}: {}", gate.1);
            let copy = copy.chars().take(DESCRIPTION_LIMIT).collect();
            post(nightly_status::COPY_CONTEXT, &(gate.0, copy));
            if gate.0 == "success" {
                flags::clear_with(kata, &MAIN_RED, sha, &format!("main is green at {sha7}"));
            } else {
                let key = flags::main_red_key(&sha7);
                let nights = nightly_status::ask_red_nights(
                    gh,
                    GATE_CONTEXT,
                    flags::RED_NIGHTS_BEFORE_ASKING,
                )
                .unwrap_or_else(|e| {
                    say(&format!("main's red nights could not be counted: {e}"));
                    1
                });
                flags::raise_with(
                    kata,
                    flags::main_red(nights),
                    &key,
                    &format!("the {key}: {}; log {log}{failures}", gate.1),
                );
            }
            flags::clear_with(
                kata,
                &NIGHTLY_MISSING,
                sha,
                &format!("the nightly gave a verdict on main at {sha7}"),
            );
        } else {
            let key = format!("the nightly could not post its verdict on main at {sha7} on {day}");
            flags::raise_with(kata, &NIGHTLY_MISSING, &key, &format!("{key}; log {log}"));
        }
        match (network, network_posted) {
            (Some(("success", _)), Some(true)) => flags::clear_with(
                kata,
                &NIGHTLY_NETWORK,
                sha,
                &format!("the network tests passed on main at {sha7}"),
            ),
            (Some(_), Some(true)) => {
                let key = format!("the network tests failed on main at {sha7}");
                flags::raise_with(kata, &NIGHTLY_NETWORK, &key, &format!("{key}; log {log}"));
            }
            _ => {}
        }
        match (drift, drift_posted) {
            (Some(("success", _)), Some(true)) => flags::clear_with(
                kata,
                &NIGHTLY_DRIFT,
                sha,
                &format!("the drift report found nothing on main at {sha7}"),
            ),
            (Some(_), Some(true)) => {
                let key = format!("the drift report had findings on main at {sha7}");
                flags::raise_with(kata, &NIGHTLY_DRIFT, &key, &format!("{key}; log {log}"));
            }
            _ => {}
        }
    }
    let green = gate.0 == "success" && network.is_some_and(|(state, _)| *state == "success");
    if gate_posted && network_posted == Some(true) && green {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::read_summary;
    use std::fs;
    use std::time::Duration;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nightly-{tag}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn rows(pairs: &[(&str, &str)]) -> String {
        let steps: Vec<String> = pairs
            .iter()
            .map(|(n, o)| format!(r#"{{"name":"{n}","outcome":"{o}"}}"#))
            .collect();
        format!(r#"{{"steps":[{}]}}"#, steps.join(","))
    }

    #[test]
    fn the_address_model_is_kept_under_the_gates_folder_and_reaches_the_run() {
        let gate_dir = Path::new("/Users/someone/.cache/meridian/gate");
        let kept = kept_folders(gate_dir);
        let model = kept
            .iter()
            .find(|(name, _)| *name == LIBPOSTAL_ASSETS_DIR)
            .expect("the nightly hands over the model's folder");
        assert_eq!(model.1, gate_dir.join("assets"));
        for (name, folder) in &kept {
            assert!(
                folder.starts_with(gate_dir) && folder != gate_dir,
                "{name} is a folder of its own under the gate's: {}",
                folder.display()
            );
            assert!(
                !crate::isolate::removed_from_child(name),
                "{name} would be stripped from the isolated run"
            );
        }
        let folders: std::collections::BTreeSet<&PathBuf> =
            kept.iter().map(|(_, folder)| folder).collect();
        assert_eq!(folders.len(), kept.len(), "no two steps share a folder");
    }

    #[test]
    fn the_main_red_comment_names_every_failed_step_and_test() {
        let many: Vec<String> = (0..TESTS_NAMED + 2).map(|n| format!("t{n}")).collect();
        let steps = serde_json::json!({"steps": [
            {"name": "fmt", "outcome": "passed"},
            {"name": "test-one-thread", "outcome": "failed",
             "reason": crate::runner::with_failing_tests("x".to_owned(), &["app::gpu a::b".to_owned()])},
            {"name": "test-default", "outcome": "failed",
             "reason": crate::runner::with_failing_tests("x".to_owned(), &many)},
            {"name": NETWORK_STEP, "outcome": "failed", "reason": "x"},
            {"name": "duckdb-parity", "outcome": "failed", "reason": "x"},
        ]});
        let verdict = read_summary(&steps.to_string()).unwrap();
        let listed = failures_listed(Some(&verdict));
        assert!(
            listed.starts_with(
                "\n\nFailed steps:\n- test-one-thread\n  - `app::gpu a::b`\n- test-default\n  - `t0`\n"
            ),
            "{listed}"
        );
        assert!(
            listed.ends_with("  - and 2 more, named in the log's summary\n- duckdb-parity"),
            "{listed}"
        );
        assert!(!listed.contains(NETWORK_STEP), "{listed}");
        assert_eq!(failures_listed(None), "");
    }

    #[test]
    fn the_wait_ends_at_half_past_five() {
        assert_eq!(deadline_after((2, 30)), Duration::from_secs(3 * 60 * 60));
        assert_eq!(deadline_after((5, 0)), Duration::from_secs(30 * 60));
        assert_eq!(deadline_after((6, 0)), Duration::ZERO);
        assert_eq!(
            deadline_after((13, 0)),
            Duration::from_secs((16 * 60 + 30) * 60)
        );
        assert_eq!(
            deadline_after((23, 59)),
            Duration::from_secs((5 * 60 + 31) * 60)
        );
    }

    #[test]
    fn network_failures_post_their_own_status_and_leave_the_gate_green() {
        let verdict = read_summary(&rows(&[
            ("fmt", "passed"),
            ("clippy", "passed"),
            ("nightly-network", "failed"),
            ("duckdb-managed", "passed"),
        ]))
        .unwrap();
        let (gate, network) = statuses_of(Some(&verdict), Duration::from_secs(60));
        assert_eq!(gate.0, "success", "{gate:?}");
        assert_eq!(network.map(|(state, _)| state), Some("failure"));
    }

    #[test]
    fn drift_posts_its_own_status_and_leaves_the_gate_green() {
        let found = read_summary(&rows(&[
            ("fmt", "passed"),
            ("nightly-network", "passed"),
            ("nightly-drift", "failed"),
        ]))
        .unwrap();
        let (gate, network) = statuses_of(Some(&found), Duration::from_secs(60));
        assert_eq!(gate.0, "success", "{gate:?}");
        assert_eq!(network.map(|(state, _)| state), Some("success"));
        assert_eq!(drift_status(Some(&found)).map(|(s, _)| s), Some("failure"));
        let clean = read_summary(&rows(&[("fmt", "passed"), ("nightly-drift", "passed")])).unwrap();
        assert_eq!(drift_status(Some(&clean)).map(|(s, _)| s), Some("success"));
        let without = read_summary(&rows(&[("fmt", "passed")])).unwrap();
        assert_eq!(drift_status(Some(&without)), None);
        assert_eq!(drift_status(None), None);
    }

    #[test]
    fn a_drift_finding_alone_leaves_the_run_green_and_opens_its_own_issue() {
        let dir = scratch("drift");
        let (gh, kata) = (shim(&dir, "gh"), shim(&dir, "kata"));
        let code = report(
            gh.as_os_str(),
            kata.as_os_str(),
            "0123456789abcdef0123456789abcdef01234567",
            "20261118",
            false,
            &("success", "passed 30 steps in 50m 00s".to_owned()),
            "",
            Some(&("success", "the network tests passed".to_owned())),
            Some(&(
                "failure",
                "the drift report found the data moved".to_owned(),
            )),
            None,
            Path::new("nightly.log"),
        );
        assert_eq!(code, ExitCode::SUCCESS, "drift does not fail the run");
        let posted = calls(&dir, "gh");
        assert!(posted.contains("context=nightly-drift"), "{posted}");
        assert!(posted.contains("state=failure"), "{posted}");
        let asked = calls(&dir, "kata");
        assert!(asked.contains("--label nightly-drift"), "{asked}");
        assert!(
            asked.contains("create main's nightly drift report has findings"),
            "{asked}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_gate_step_names_the_first_and_counts_the_rest() {
        let verdict = read_summary(&rows(&[
            ("fmt", "passed"),
            ("clippy", "failed"),
            ("warm-cache", "passed"),
            ("test-default", "failed"),
            ("nightly-network", "passed"),
        ]))
        .unwrap();
        let (gate, network) = statuses_of(Some(&verdict), Duration::from_secs(52 * 60 + 10));
        assert_eq!(gate.0, "failure");
        assert!(gate.1.starts_with("failed at clippy"), "{}", gate.1);
        assert!(gate.1.contains("and 1 more"), "{}", gate.1);
        assert!(gate.1.chars().count() <= 140, "{}", gate.1);
        assert_eq!(network.map(|(state, _)| state), Some("success"));
    }

    #[test]
    fn the_report_on_open_analytics_posts_on_its_own_status() {
        let line = "open-analytics report: the pinned arc f5f3f07 refuses 1 of 25 open-analytics Protocols at e111a9a";
        let log = format!("earlier output\n{line}\nthe summary\n");
        let passed = read_summary(&rows(&[
            ("fmt", "passed"),
            ("sibling-manifests", "passed"),
            ("nightly-network", "passed"),
        ]))
        .unwrap();
        let (gate, _) = statuses_of(Some(&passed), Duration::from_secs(60));
        assert_eq!(gate.0, "success", "{gate:?}");
        let report = report_status(Some(&passed), &log).unwrap();
        assert_eq!(report.0, "success", "a lag is reported, not failed");
        assert_eq!(report.1, line.strip_prefix(REPORT_LINE).unwrap());

        // A report with no coverage fails its own status and still leaves
        // the gate's verdict green.
        let failed =
            read_summary(&rows(&[("fmt", "passed"), ("sibling-manifests", "failed")])).unwrap();
        let (gate, _) = statuses_of(Some(&failed), Duration::from_secs(60));
        assert_eq!(gate.0, "success", "{gate:?}");
        assert_eq!(report_status(Some(&failed), &log).unwrap().0, "failure");

        // A run that did not reach the report posts none, and a long line is
        // cut to GitHub's limit.
        let without = read_summary(&rows(&[("fmt", "passed")])).unwrap();
        assert_eq!(report_status(Some(&without), &log), None);
        assert_eq!(report_status(None, &log), None);
        let long = format!("{REPORT_LINE}{}", "x".repeat(300));
        let cut = report_status(Some(&passed), &long).unwrap().1;
        assert_eq!(cut.chars().count(), DESCRIPTION_LIMIT, "{cut}");
    }

    /// A shim at `dir/name` that appends its arguments, one call per line,
    /// to `dir/name.calls`, and prints an empty issue list.
    fn shim(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        fs::write(
            &path,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\necho '{{\"issues\":[]}}'\n",
                dir.join(format!("{name}.calls")).display()
            ),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn calls(dir: &Path, name: &str) -> String {
        fs::read_to_string(dir.join(format!("{name}.calls"))).unwrap_or_default()
    }

    #[test]
    fn a_trial_posts_both_statuses_and_touches_no_flag() {
        let dir = scratch("trial");
        let (gh, kata) = (shim(&dir, "gh"), shim(&dir, "kata"));
        let gate = (
            "failure",
            "failed at clippy after 3 steps, 1m 00s".to_owned(),
        );
        let network = ("success", "the network tests passed".to_owned());
        let code = report(
            gh.as_os_str(),
            kata.as_os_str(),
            "0123456789abcdef0123456789abcdef01234567",
            "20261118",
            true,
            &gate,
            "",
            Some(&network),
            Some(&("success", "the drift report found nothing".to_owned())),
            Some(&("success", "the pinned arc refuses 1 of 25".to_owned())),
            Path::new("nightly.log"),
        );
        assert_eq!(code, ExitCode::FAILURE);
        let posted = calls(&dir, "gh");
        assert!(posted.contains("context=nightly-gate"), "{posted}");
        assert!(posted.contains("context=nightly-network"), "{posted}");
        assert!(posted.contains("context=nightly-drift"), "{posted}");
        assert!(
            posted.contains("context=nightly-open-analytics"),
            "{posted}"
        );
        assert!(!posted.contains("state=pending"), "{posted}");
        assert_eq!(calls(&dir, "kata"), "", "a trial touches no flag");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_verdict_keeps_each_flag_in_step() {
        let dir = scratch("flags");
        let (gh, kata) = (shim(&dir, "gh"), shim(&dir, "kata"));
        let gate = ("success", "passed 30 steps in 50m 00s".to_owned());
        let network = ("failure", "the network tests failed".to_owned());
        let code = report(
            gh.as_os_str(),
            kata.as_os_str(),
            "0123456789abcdef0123456789abcdef01234567",
            "20261118",
            false,
            &gate,
            "",
            Some(&network),
            Some(&(
                "failure",
                "the drift report found the data moved".to_owned(),
            )),
            None,
            Path::new("nightly.log"),
        );
        assert_eq!(
            code,
            ExitCode::FAILURE,
            "a red network run is not two successes"
        );
        let asked = calls(&dir, "kata");
        for label in [
            "main-red",
            "nightly-network",
            "nightly-drift",
            "nightly-missing",
        ] {
            assert!(
                asked.contains(&format!("--label {label}")),
                "{label}: {asked}"
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Report a red nightly on the newest of `nights`, given newest first as
    /// the commit gated and the state posted, and say whether the `main-red`
    /// issue was raised and whether it asked for a person.
    fn raised_after(tag: &str, nights: &[(&str, &str)]) -> (bool, bool) {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch(tag);
        let mut commits: Vec<&str> = nights.iter().map(|(sha, _)| *sha).collect();
        commits.dedup();
        let mut nodes = Vec::new();
        for sha in &commits {
            let mut shown = None;
            let mut posts = Vec::new();
            for (night, (on, state)) in nights.iter().enumerate() {
                if on == sha {
                    shown.get_or_insert(state.to_uppercase());
                    posts.push(format!(
                        r#"{{"context":"nightly-gate","state":"{state}","created_at":"2026-11-{:02}T18:00:00Z"}}"#,
                        28 - night
                    ));
                }
            }
            fs::write(dir.join(sha), format!("[{}]", posts.join(","))).unwrap();
            nodes.push(format!(
                r#"{{"oid":"{sha}","status":{{"contexts":[{{"context":"nightly-gate","state":"{}"}}]}}}}"#,
                shown.unwrap()
            ));
        }
        fs::write(
            dir.join("graphql"),
            format!(
                r#"{{"data":{{"repository":{{"ref":{{"target":{{"history":{{"nodes":[{}]}}}}}}}}}}}}"#,
                nodes.join(",")
            ),
        )
        .unwrap();
        let gh = dir.join("gh");
        fs::write(
            &gh,
            format!(
                "#!/bin/sh\ncd '{}' || exit 1\ncase \"$2\" in\n\
                 graphql) cat graphql ;;\n\
                 */commits/*) sha=${{2#*/commits/}}; cat \"${{sha%%/*}}\" ;;\nesac\n",
                dir.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        // A kata that lists an open issue, so a raise reaches its metadata.
        let kata = dir.join("kata");
        fs::write(
            &kata,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\necho '{{\"issues\":[{{\"short_id\":\"flag1\"}}]}}'\n",
                dir.join("kata.calls").display()
            ),
        )
        .unwrap();
        fs::set_permissions(&kata, fs::Permissions::from_mode(0o755)).unwrap();
        report(
            gh.as_os_str(),
            kata.as_os_str(),
            nights[0].0,
            "20261128",
            false,
            &("failure", "failed at clippy after 3 steps".to_owned()),
            "",
            None,
            None,
            None,
            Path::new("nightly.log"),
        );
        let asked = calls(&dir, "kata");
        fs::remove_dir_all(&dir).unwrap();
        (
            asked.contains("comment flag1 "),
            asked.contains("work.attention needs-human"),
        )
    }

    #[test]
    fn a_red_main_asks_for_a_person_on_the_third_red_night_in_a_row() {
        let (red, green) = ("failure", "success");
        let after = |tag, nights: &[(&str, &str)]| raised_after(tag, nights);
        assert_eq!(after("one", &[("c1", red)]), (true, false));
        assert_eq!(after("two", &[("c2", red), ("c1", red)]), (true, false));
        assert_eq!(
            after("three", &[("c3", red), ("c2", red), ("c1", red)]),
            (true, true)
        );
        assert_eq!(
            after(
                "green-between",
                &[("c4", red), ("c3", red), ("c2", green), ("c1", red)]
            ),
            (true, false)
        );
        // Nothing merged for three nights, so each one ran on the same commit.
        assert_eq!(
            after("quiet", &[("c1", red), ("c1", red), ("c1", red)]),
            (true, true)
        );
        assert_eq!(
            after("quiet-green", &[("c1", red), ("c1", green), ("c1", red)]),
            (true, false)
        );
    }

    #[test]
    fn the_nightlys_own_commit_drops_the_older_verdict_it_was_pushed_with() {
        let dir = scratch("own-copy");
        let (gh, kata) = (shim(&dir, "gh"), shim(&dir, "kata"));
        report(
            gh.as_os_str(),
            kata.as_os_str(),
            "0123456789abcdef0123456789abcdef01234567",
            "20261118",
            false,
            &("success", "passed 30 steps in 50m 00s".to_owned()),
            "",
            None,
            None,
            None,
            Path::new("nightly.log"),
        );
        let posted = calls(&dir, "gh");
        assert!(
            posted.lines().any(|call| call.contains("state=success")
                && call.contains("context=newest-nightly")
                && call.contains("Nightly on 0123456: passed 30 steps")),
            "{posted}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_red_night_carries_its_failed_steps_to_the_main_red_issue() {
        let dir = scratch("red");
        let gh = shim(&dir, "gh");
        // A tracker holding one open issue with no comments.
        let kata = shim(&dir, "kata");
        let text = fs::read_to_string(&kata).unwrap();
        fs::write(
            &kata,
            text.replace(
                r#"{"issues":[]}"#,
                r#"{"issues":[{"short_id":"abcd"}],"comments":[]}"#,
            ),
        )
        .unwrap();
        let code = report(
            gh.as_os_str(),
            kata.as_os_str(),
            "0123456789abcdef0123456789abcdef01234567",
            "20261118",
            false,
            &("failure", "failed at test-one-thread and 1 more".to_owned()),
            "\n\nFailed steps:\n- test-one-thread\n- duckdb-parity",
            Some(&("success", "the network tests passed".to_owned())),
            None,
            None,
            Path::new("nightly.log"),
        );
        assert_eq!(code, ExitCode::FAILURE);
        let asked = calls(&dir, "kata");
        assert!(asked.contains("comment abcd --body"), "{asked}");
        assert!(asked.contains("- duckdb-parity"), "{asked}");
        let posted = calls(&dir, "gh");
        assert!(!posted.contains("Failed steps"), "{posted}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_verdict_that_could_not_be_posted_moves_no_flag_but_missing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("unposted");
        let kata = shim(&dir, "kata");
        let gh = dir.join("gh");
        // A refusal, which the post does not try again, so the test does not
        // sit through the pauses between tries.
        fs::write(&gh, "#!/bin/sh\necho 'HTTP 403: Forbidden' >&2\nexit 1\n").unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        let code = report(
            gh.as_os_str(),
            kata.as_os_str(),
            "0123456789abcdef0123456789abcdef01234567",
            "20261118",
            false,
            &("success", "passed 30 steps in 50m 00s".to_owned()),
            "",
            Some(&("failure", "the network tests failed".to_owned())),
            Some(&(
                "failure",
                "the drift report found the data moved".to_owned(),
            )),
            None,
            Path::new("nightly.log"),
        );
        assert_eq!(code, ExitCode::FAILURE);
        let asked = calls(&dir, "kata");
        assert!(asked.contains("--label nightly-missing"), "{asked}");
        assert!(!asked.contains("--label nightly-drift"), "{asked}");
        assert!(!asked.contains("--label main-red"), "{asked}");
        assert!(!asked.contains("--label nightly-network"), "{asked}");
        assert!(!asked.lines().any(|c| c.starts_with("close ")), "{asked}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tree_that_is_not_the_commit_is_refused() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(check_tree(sha, &format!("{sha}\n"), ""), Ok(()));
        let other = "fedcba9876543210fedcba9876543210fedcba98";
        assert!(check_tree(sha, other, "").unwrap_err().contains(other));
        let dirty = check_tree(sha, sha, " M xtask/src/main.rs\n").unwrap_err();
        assert!(dirty.contains("uncommitted"), "{dirty}");
        assert!(check_tree(sha, sha, "?? new.rs\n").is_err());
    }

    #[test]
    fn a_tree_that_is_not_the_commit_raises_the_missing_flag_unless_a_trial() {
        let dir = scratch("tree-stop");
        let kata = shim(&dir, "kata");
        let tree = dir.join("tree");
        fs::create_dir_all(&tree).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=test", "-c", "user.email=test@localhost"])
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&tree)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "--quiet"]);
        git(&["commit", "--quiet", "--allow-empty", "-m", "base"]);
        let other = "fedcba9876543210fedcba9876543210fedcba98";
        let refuse = |trial: bool| {
            read_tree(&tree, other, |e| {
                stop(kata.as_os_str(), trial, "20261118", NightStage::Tree, e)
            })
        };
        assert_eq!(refuse(true), Err(ExitCode::FAILURE));
        assert_eq!(calls(&dir, "kata"), "", "a trial touches no flag");
        assert_eq!(refuse(false), Err(ExitCode::FAILURE));
        let asked = calls(&dir, "kata");
        assert!(asked.contains("--label nightly-missing"), "{asked}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stop_before_the_steps_raises_the_missing_flag_unless_a_trial() {
        let dir = scratch("stop");
        let kata = shim(&dir, "kata");
        let code = stop(kata.as_os_str(), true, "20261118", NightStage::Lock, "held");
        assert_eq!(code, ExitCode::FAILURE);
        assert_eq!(calls(&dir, "kata"), "", "a trial touches no flag");
        stop(
            kata.as_os_str(),
            false,
            "20261118",
            NightStage::Lock,
            "held",
        );
        let asked = calls(&dir, "kata");
        assert!(asked.contains("--label nightly-missing"), "{asked}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_run_without_a_summary_is_a_failure() {
        let (gate, network) = statuses_of(None, Duration::from_secs(60));
        assert_eq!(gate.0, "failure");
        assert_eq!(gate.1, NightStage::NoSummary.phrase());
        assert_eq!(network, None, "no network verdict is known");
    }

    #[test]
    fn screen_locked_nightly_stops_without_raising_main_red() {
        let locked_only = Verdict {
            passed: 30,
            failed: Some("test-one-thread".into()),
            passed_all: vec!["fmt".into()],
            failed_all: vec!["test-one-thread".into(), "test-default".into()],
            screen_locked_steps: vec!["test-one-thread".into(), "test-default".into()],
            failing_tests: vec![],
        };
        assert!(gate_failed_only_by_screen_lock(Some(&locked_only)));

        let with_code_failure = Verdict {
            passed: 30,
            failed: Some("clippy".into()),
            passed_all: vec!["fmt".into()],
            failed_all: vec!["clippy".into(), "test-one-thread".into()],
            screen_locked_steps: vec!["test-one-thread".into()],
            failing_tests: vec![],
        };
        assert!(!gate_failed_only_by_screen_lock(Some(&with_code_failure)));

        let dir = scratch("screen-locked");
        let kata = shim(&dir, "kata");
        let code = stop(
            kata.as_os_str(),
            false,
            "20261210",
            NightStage::ScreenLocked,
            "screen locked",
        );
        assert_eq!(code, ExitCode::FAILURE);
        let asked = calls(&dir, "kata");
        assert!(asked.contains("--label nightly-missing"), "{asked}");
        assert!(!asked.contains("--label main-red"), "{asked}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nightly_waits_for_screen_unlock_before_deadline() {
        let mut calls = 0usize;
        let mut notes = std::cell::RefCell::new(Vec::new());
        let res = wait_until_unlocked(
            SystemTime::now() + Duration::from_secs(5),
            Duration::from_millis(20),
            || {
                calls += 1;
                if calls < 3 {
                    Err("nightly: locked (CGSSessionScreenIsLocked = Yes)".to_owned())
                } else {
                    Ok(())
                }
            },
            |msg| notes.borrow_mut().push(msg.to_owned()),
        );
        assert_eq!(res, Ok(()));
        assert_eq!(calls, 3);
        assert_eq!(notes.get_mut().len(), 1);
    }

    #[test]
    fn nightly_stops_when_screen_stays_locked_past_deadline() {
        let res = wait_until_unlocked(
            SystemTime::now() + Duration::from_millis(60),
            Duration::from_millis(20),
            || Err("nightly: locked (CGSSessionScreenIsLocked = Yes)".to_owned()),
            |_| {},
        );
        let err = res.unwrap_err();
        assert!(err.contains("CGSSessionScreenIsLocked = Yes"), "{err}");
    }
}
