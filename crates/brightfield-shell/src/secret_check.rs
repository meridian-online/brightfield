//! **Which secrets a Protocol needs, asked without reading any.** The window asks in two ways:
//!
//! - [`open_status`] reads the manifest in-process when a Protocol opens: each required secret it
//!   declares, and whether the process environment, an explicit binding in `credentials.json`,
//!   or a key of one of its `.env` files supplies it, reading no Keychain value and starting no
//!   subprocess (`calm_open_shows_banner_without_reading_keychain_or_popping_modal`).
//! - [`RunnableCheck`] asks `arc secrets check --runnable --json` on a worker, for a Run and for
//!   a preview: the secrets of the steps a run would execute, leaving out the fresh steps `arc`
//!   would skip. A Protocol that declares no secret does not start it ([`declares_secrets`]).
//!
//! A preview defers a step that reads a secret ([`preview_needs_secrets`],
//! `background_previews_and_model_edits_defer_on_secret_bearing_steps`): the window shows
//! [`NEEDS_SECRETS_PREVIEW`] instead, until the analyst presses Run, which asks for them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use serde::Deserialize;

use crate::databases::SavedDatabases;
use crate::run::Runner;
use crate::secrets::{dotenv_defined_keys, withheld, CredentialsVault};

/// What a preview of a node, or a run the window would start on its own, says in place of
/// running a step that reads a secret.
pub const NEEDS_SECRETS_PREVIEW: &str = "Needs secrets - click Run";

/// The longer sentence under [`NEEDS_SECRETS_PREVIEW`], where a pane has room for one.
pub const NEEDS_SECRETS_PREVIEW_BODY: &str = "A step this node stands on reads a secret, so \
     Brightfield does not run it as a preview. Click Run to run the Protocol: it asks for any \
     secret it is missing first.";

/// One consumer of a secret, as `arc secrets check --json` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CheckConsumer {
    /// `step:<name>`, `hook:<name>`, `connection:<name>`, `secret:<name>` or `notify`.
    #[serde(rename = "where")]
    pub where_used: String,
    /// The logical slot the variable fills, such as `api_key` or `secret`.
    pub slot: String,
    /// A grouping hint for credential sets, such as `s3_r2`.
    #[serde(default)]
    pub group_hint: Option<String>,
}

/// One secret, as `arc secrets check --json` reports it. Never carries a value.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CheckEntry {
    pub env_var: String,
    pub required: bool,
    #[serde(default)]
    pub sensitive: bool,
    /// Whether the process environment or a `.env` file supplies it.
    pub present: bool,
    #[serde(default)]
    pub consumers: Vec<CheckConsumer>,
}

/// What `arc secrets check --runnable --json` answers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CheckReport {
    #[serde(default)]
    pub secrets: Vec<CheckEntry>,
    #[serde(default)]
    pub missing_required: Vec<String>,
}

impl CheckReport {
    /// The required secrets of this report that nothing supplies: neither the environment nor a
    /// `.env` file (`present`), nor an unwithheld explicit binding of the Protocol in `dir` to a
    /// saved credential that still exists.
    #[must_use]
    pub fn unsupplied<'a>(
        &'a self,
        vault: &CredentialsVault,
        databases: &SavedDatabases,
        dir: &Path,
    ) -> Vec<&'a CheckEntry> {
        let manifest = arc::spec::Manifest::load(dir).ok();
        self.secrets
            .iter()
            .filter(|entry| {
                entry.required
                    && !entry.present
                    && !is_bound_with_manifest(
                        vault,
                        databases,
                        manifest.as_ref(),
                        dir,
                        &entry.env_var,
                    )
            })
            .collect()
    }
}

/// Whether `env_var` of the Protocol in `dir` is explicitly bound to a saved credential whose
/// slot still exists and is not withheld by [`crate::secrets::withheld`]. Reads
/// `credentials.json` and `databases.json` only, never a Keychain value.
#[must_use]
pub fn is_bound(
    vault: &CredentialsVault,
    databases: &SavedDatabases,
    dir: &Path,
    env_var: &str,
) -> bool {
    let manifest = arc::spec::Manifest::load(dir).ok();
    is_bound_with_manifest(vault, databases, manifest.as_ref(), dir, env_var)
}

fn is_bound_with_manifest(
    vault: &CredentialsVault,
    databases: &SavedDatabases,
    manifest: Option<&arc::spec::Manifest>,
    dir: &Path,
    env_var: &str,
) -> bool {
    let Some(binding) = vault
        .bindings_for_protocol(dir)
        .and_then(|map| map.get(env_var))
    else {
        return false;
    };
    let slot_exists = vault
        .entry(&binding.entry_id)
        .and_then(|entry| entry.item_id_for_slot(binding.slot.as_deref()))
        .is_some();
    if !slot_exists {
        return false;
    }
    match manifest {
        Some(m) => withheld(binding, m, env_var, databases).is_none(),
        // Fail closed on granted or saved-database bindings if the manifest cannot be read.
        None => binding.grant.is_none() && !databases.owns_credential(&binding.entry_id),
    }
}

/// Whether the Protocol in `dir` declares any secret. A manifest that does not load declares
/// none here: `arc` says what is wrong with it when it runs.
#[must_use]
pub fn declares_secrets(dir: &Path) -> bool {
    arc::spec::Manifest::load(dir)
        .ok()
        .and_then(|manifest| arc::spec::required_secrets(&manifest).ok())
        .is_some_and(|declared| !declared.is_empty())
}

/// The required secrets the Protocol in `dir` declares that nothing supplies yet, by name, in
/// the manifest's order: what the canvas banner names on open. Reads the manifest, the process
/// environment, `credentials.json`'s index, `databases.json`, and the keys of the manifest's
/// `.env` files; never a Keychain value, and never starts a subprocess.
#[must_use]
pub fn open_status(
    dir: &Path,
    vault: &CredentialsVault,
    databases: &SavedDatabases,
) -> Vec<String> {
    let Ok(manifest) = arc::spec::Manifest::load(dir) else {
        return Vec::new();
    };
    let Ok(declared) = arc::spec::required_secrets(&manifest) else {
        return Vec::new();
    };
    if declared.is_empty() {
        return Vec::new();
    }
    let dotenv = dotenv_defined_keys(dir, &manifest.dotenv);
    declared
        .into_iter()
        .filter(|secret| secret.required)
        .filter(|secret| {
            let in_env = std::env::var_os(&secret.env_var)
                .is_some_and(|v| !v.to_string_lossy().trim().is_empty());
            !in_env
                && !dotenv.contains(&secret.env_var)
                && !is_bound_with_manifest(vault, databases, Some(&manifest), dir, &secret.env_var)
        })
        .map(|secret| secret.env_var)
        .collect()
}

/// The `.env` files the manifest of the Protocol in `dir` names, by path; none when it does not
/// load.
#[must_use]
pub fn dotenv_files(dir: &Path) -> Vec<std::path::PathBuf> {
    arc::spec::Manifest::load(dir)
        .map(|manifest| manifest.dotenv.iter().map(|rel| dir.join(rel)).collect())
        .unwrap_or_default()
}

/// What a cached runnable-secrets check over a Protocol watches for disk changes, read once per
/// manifest revision.
pub(crate) struct ManifestSecretWatch {
    /// Whether the manifest declares any secret at all.
    pub(crate) declares_secrets: bool,
    /// The Protocol's DuckDB path (whose `_arcform_state` records step freshness), when resolved.
    pub(crate) db: Option<PathBuf>,
    /// Files referenced by the manifest (step and hook `sql`/`check`/`measure` files, declared
    /// inputs, `.env` files, step `produces`/`depends_on` paths, and `modified_after`/`fresh`
    /// precondition paths) whose changes can alter step freshness or parameters.
    pub(crate) watched_files: Vec<PathBuf>,
}

/// Read [`ManifestSecretWatch`] from the Protocol in `dir` in a single manifest load. A manifest
/// that does not load declares no secrets here, leaving `arc` to report what is wrong on Run.
#[must_use]
pub(crate) fn manifest_secret_watch(dir: &Path) -> ManifestSecretWatch {
    let Ok(manifest) = arc::spec::Manifest::load(dir) else {
        return ManifestSecretWatch {
            declares_secrets: false,
            db: None,
            watched_files: Vec::new(),
        };
    };
    let declares_secrets = arc::spec::required_secrets(&manifest)
        .ok()
        .is_some_and(|declared| !declared.is_empty());
    if !declares_secrets {
        return ManifestSecretWatch {
            declares_secrets: false,
            db: None,
            watched_files: Vec::new(),
        };
    }
    let db = arc::spec::protocol_db_path(dir).ok();
    let mut files = BTreeSet::new();
    for rel in &manifest.dotenv {
        files.insert(dir.join(rel));
    }
    for input in manifest.inputs.values() {
        files.insert(dir.join(&input.path));
    }
    for step in manifest.in_run_order() {
        for rel in step
            .sql
            .iter()
            .chain(&step.check)
            .chain(&step.measure)
            .chain(&step.produces)
            .chain(&step.depends_on)
            .chain(step.for_each.as_ref().and_then(|f| f.file.as_ref()))
            .chain(step.wait.as_ref().and_then(|w| w.r#for.file.as_ref()))
        {
            files.insert(dir.join(rel));
        }
        for precondition in &step.preconditions {
            match precondition {
                arc::spec::Precondition::ModifiedAfter { modified_after } => {
                    files.insert(dir.join(&modified_after.path));
                }
                arc::spec::Precondition::Fresh { fresh } => {
                    files.insert(dir.join(&fresh.path));
                }
                arc::spec::Precondition::Command { .. } | arc::spec::Precondition::Tool { .. } => {}
            }
        }
    }
    for hook in [
        &manifest.hooks.on_init,
        &manifest.hooks.on_success,
        &manifest.hooks.on_failure,
        &manifest.hooks.on_exit,
    ]
    .into_iter()
    .flatten()
    {
        for rel in hook.sql.iter().chain(&hook.check).chain(&hook.measure) {
            files.insert(dir.join(rel));
        }
    }
    ManifestSecretWatch {
        declares_secrets: true,
        db,
        watched_files: files.into_iter().collect(),
    }
}

/// Ask `arc secrets check --runnable --json` about the Protocol in `dir` and wait for it.
///
/// # Errors
///
/// What `arc` said, when it answered with no report.
pub fn check_runnable(runner: &Runner, dir: &Path) -> Result<CheckReport, String> {
    let params = crate::run_params::args(dir);
    let mut args = vec!["secrets", "check", "--runnable", "--json"];
    args.extend(params.iter().map(String::as_str));
    let out = crate::run::arc_with_args(runner, dir, &args);
    parse_check_runnable(&out)
}

/// [`check_runnable`], returning `None` if `cancelled` is raised before or
/// while `arc secrets check` runs (killing and reaping the child when
/// cancelled mid-run).
pub(crate) fn check_runnable_unless_cancelled(
    runner: &Runner,
    dir: &Path,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Option<Result<CheckReport, String>> {
    let params = crate::run_params::args(dir);
    let mut args = vec!["secrets", "check", "--runnable", "--json"];
    args.extend(params.iter().map(String::as_str));
    let out = crate::run::arc_with_args_unless_cancelled(runner, dir, &args, cancelled)?;
    Some(parse_check_runnable(&out))
}

fn parse_check_runnable(out: &crate::run::ArcOutput) -> Result<CheckReport, String> {
    // `arc secrets check` exits 1 when a required secret is missing, with its report on stdout
    // all the same.
    match serde_json::from_str::<CheckReport>(&out.stdout) {
        Ok(report) => Ok(report),
        Err(parse) if out.succeeded => Err(format!(
            "arc secrets check output did not read as JSON: {parse}"
        )),
        Err(_) => Err(out
            .stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("arc secrets check exited without a report")
            .to_string()),
    }
}

/// **Whether a full run of the Protocol in `dir` as it stands would run a step that reads a
/// secret.** Used by callers that run `dir` directly without preview stripping (such as the model
/// pane's [`crate::model_pane::ModelPane::run_whole`]).
#[must_use]
pub(crate) fn whole_run_needs_secrets(runner: &Runner, dir: &Path) -> bool {
    if !declares_secrets(dir) {
        return false;
    }
    check_runnable(runner, dir).map_or(true, |report| !report.secrets.is_empty())
}

/// **Whether a preview run of the Protocol in `dir` would run a step that reads a secret**, asked
/// of the manifest that is left after leaving out server connections, server-reaching steps,
/// database writes, and file writes.
///
/// A Protocol that declares no secret answers `false` without starting anything. When the
/// remaining preview manifest declares no secrets (for example when the only secrets belonged to a
/// server connection the preview leaves out), answers `false` without starting `arc`. Otherwise
/// `arc secrets check --runnable --json` runs on what is left; any secret at all, supplied or not,
/// defers the preview to the analyst's Run. A check that cannot answer answers `true` unless the
/// preview itself would not run.
#[must_use]
pub fn preview_needs_secrets(runner: &Runner, dir: &Path) -> bool {
    if !declares_secrets(dir) {
        return false;
    }
    match crate::preview_writes::preview_manifest_needs_secrets(runner, dir) {
        Some(needs) => needs,
        None => check_runnable(runner, dir).map_or(true, |report| !report.secrets.is_empty()),
    }
}

/// [`preview_needs_secrets`], returning `None` if `cancelled` is raised while
/// waiting on the folder's run lock or running `arc secrets check`.
pub(crate) fn preview_needs_secrets_unless_cancelled(
    runner: &Runner,
    dir: &Path,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Option<bool> {
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    if !declares_secrets(dir) {
        return Some(false);
    }
    match crate::preview_writes::preview_manifest_needs_secrets_unless_cancelled(
        runner, dir, cancelled,
    )? {
        Some(needs) => Some(needs),
        None => Some(
            check_runnable_unless_cancelled(runner, dir, cancelled)?
                .map_or(true, |report| !report.secrets.is_empty()),
        ),
    }
}

/// **Whether a sample of a node standing on `needs` would run a step that reads a secret**, read
/// off the manifest left after leaving out server connections, server-reaching steps, database
/// writes, and remote file writes: a step the node needs, by its name or a file it writes (every
/// step when nothing is known of the node), that consumes a declared secret, or a hook, connection
/// or notification, which every run reads. A sample runs in a fresh copy, so none of its steps is
/// skipped as fresh.
#[must_use]
pub fn sample_needs_secrets(dir: &Path, needs: &crate::node_preview::Upstream) -> bool {
    let Ok(original) = arc::spec::Manifest::load(dir) else {
        return false;
    };
    let block_reading = (original.blocks().next().is_some()).then(|| {
        arc::spec::read_protocol(
            dir,
            &arc::spec::ReadOptions {
                duckdb: crate::run::reading_duckdb(),
            },
        )
        .ok()
    });
    let widened = needs.with_enclosing_blocks(
        dir,
        &original,
        block_reading.as_ref().and_then(Option::as_ref),
    );
    let needs = &widened;
    let Ok(manifest) = crate::preview_writes::strip_for_sample_secret_check(dir, &original, needs)
    else {
        return true;
    };
    let Ok(declared) = arc::spec::required_secrets(&manifest) else {
        return true;
    };
    let needed: BTreeSet<&str> = manifest
        .in_run_order()
        .into_iter()
        .filter(|step| {
            needs.needs(
                &step.name,
                crate::node_preview::file_written(dir, step).as_deref(),
            ) || manifest
                .block_of(&step.name)
                .is_some_and(|block| needs.needs(&block.name, None))
        })
        .map(|step| step.name.as_str())
        .collect();
    declared
        .iter()
        .flat_map(|s| &s.consumers)
        .any(|consumer| match consumer.kind.as_str() {
            "step" | "operator" => needed.contains(consumer.step_name.as_str()),
            // A top-level secret no step or hook names is read by no run
            // (`sample_needs_secrets_skips_an_unread_service_secret_but_not_notify`). The
            // `notify` webhook still defers: a sample's copy keeps it, and would send it.
            "service_secret" => false,
            _ => true,
        })
}

/// A [`check_runnable`] under way on a worker. Dropping it cancels any in-flight `arc` child.
pub struct RunnableCheck {
    outcome: Receiver<Result<CheckReport, String>>,
    cancelled: Arc<AtomicBool>,
    done: bool,
}

impl Drop for RunnableCheck {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl RunnableCheck {
    /// Start checking the Protocol in `dir`, waking the window with `wake` when it answers.
    #[must_use]
    pub fn begin(runner: &Runner, dir: &Path, wake: impl Fn() + Send + 'static) -> Self {
        Self::spawn("secrets-check", false, runner, dir, wake)
    }

    /// Start checking the Protocol in `dir` after acquiring its in-process database lock, waking
    /// the window with `wake` when it answers. Used by background availability checks over the
    /// model pane so `arc secrets check --runnable` never collides with a concurrent discovery or
    /// preview run on the same DuckDB file.
    #[must_use]
    pub(crate) fn begin_with_db_lock(
        runner: &Runner,
        dir: &Path,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        Self::spawn("model-secrets-check", true, runner, dir, wake)
    }

    fn spawn(
        thread_name: &str,
        hold_db_lock: bool,
        runner: &Runner,
        dir: &Path,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, outcome) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let runner = runner.clone();
        let dir = dir.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name(thread_name.to_string())
            .stack_size(crate::window::WORKER_STACK_BYTES)
            .spawn(move || {
                let _lock = if hold_db_lock {
                    loop {
                        if worker_cancelled.load(Ordering::Acquire) {
                            return;
                        }
                        if let Some(guard) = crate::own_files::try_protocol_database_lock(&dir) {
                            break Some(guard);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                } else {
                    None
                };
                if let Some(answer) =
                    check_runnable_unless_cancelled(&runner, &dir, &worker_cancelled)
                {
                    tx.send(answer).ok();
                    wake();
                }
            });
        if let Err(e) = spawned {
            let (tx, outcome) = mpsc::channel();
            let _ = tx.send(Err(format!("could not start the secrets check: {e}")));
            return Self {
                outcome,
                cancelled,
                done: false,
            };
        }
        Self {
            outcome,
            cancelled,
            done: false,
        }
    }

    /// The answer, once, when it has come.
    pub fn take(&mut self) -> Option<Result<CheckReport, String>> {
        if self.done {
            return None;
        }
        match self.outcome.try_recv() {
            Ok(answer) => {
                self.done = true;
                Some(answer)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.done = true;
                Some(Err(
                    "the secrets check stopped without an answer".to_string()
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::secrets::MemorySecretStore;

    fn protocol(yaml: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("arcform.yaml"), yaml).unwrap();
        dir
    }

    const TWO_STEPS: &str = "name: secrets\nengine: duckdb\nsteps:\n  - name: fetch\n    command: echo hi\n    secrets: [BF_CHECK_UNSET_TOKEN]\n  - name: tally\n    command: echo ok\n";

    #[test]
    fn open_status_names_an_unsupplied_secret_and_drops_it_once_bound() {
        let dir = protocol(TWO_STEPS);
        let store = Arc::new(MemorySecretStore::new());
        let mut vault = CredentialsVault::in_memory(store.clone());
        let databases = SavedDatabases::in_memory();
        assert_eq!(
            open_status(dir.path(), &vault, &databases),
            vec!["BF_CHECK_UNSET_TOKEN".to_string()]
        );
        let entry = vault.add_single("Token", None, "t0ps3cret-value").unwrap();
        vault
            .bind_protocol_var(dir.path(), "BF_CHECK_UNSET_TOKEN", &entry.id, None)
            .unwrap();
        store.reset_get_count();
        assert!(open_status(dir.path(), &vault, &databases).is_empty());
        assert_eq!(
            store.get_count(),
            0,
            "the open check reads no Keychain value"
        );
    }

    #[test]
    fn open_status_counts_a_dotenv_key_as_supplied() {
        let dir = protocol(&format!("{TWO_STEPS}dotenv: [.env]\n"));
        std::fs::write(dir.path().join(".env"), "BF_CHECK_UNSET_TOKEN=abc\n").unwrap();
        let vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
        let databases = SavedDatabases::in_memory();
        assert!(open_status(dir.path(), &vault, &databases).is_empty());
    }

    #[test]
    fn sample_needs_secrets_only_for_a_step_the_node_stands_on() {
        use crate::node_preview::Upstream;
        let dir = protocol(TWO_STEPS);
        let tally = Upstream::new(["tally".to_string()], Vec::<String>::new());
        let fetch = Upstream::new(
            ["fetch".to_string(), "tally".to_string()],
            Vec::<String>::new(),
        );
        assert!(!sample_needs_secrets(dir.path(), &tally));
        assert!(sample_needs_secrets(dir.path(), &fetch));
        assert!(sample_needs_secrets(dir.path(), &Upstream::default()));
    }

    #[test]
    fn sample_needs_secrets_skips_an_unread_service_secret_but_not_notify() {
        use crate::node_preview::Upstream;
        let dir = protocol(
            "name: unread\nengine: duckdb\nsecrets:\n  spare:\n    type: http\n    scope: \"http://127.0.0.1:9/\"\n    env:\n      bearer_token: BF_CHECK_SPARE\nnotify:\n  webhook: BF_CHECK_HOOK\nsteps:\n  - name: clean\n    command: echo ok\n",
        );
        let manifest = arc::spec::Manifest::load(dir.path()).unwrap();
        let kinds: BTreeSet<String> = arc::spec::required_secrets(&manifest)
            .unwrap()
            .iter()
            .flat_map(|s| s.consumers.iter().map(|c| c.kind.clone()))
            .collect();
        assert_eq!(
            kinds,
            BTreeSet::from(["service_secret".to_string(), "notify".to_string()])
        );
        assert!(
            sample_needs_secrets(dir.path(), &Upstream::default()),
            "a sample would send the notify webhook"
        );
        let quiet = protocol(
            "name: unread\nengine: duckdb\nsecrets:\n  spare:\n    type: http\n    scope: \"http://127.0.0.1:9/\"\n    env:\n      bearer_token: BF_CHECK_SPARE\nsteps:\n  - name: clean\n    command: echo ok\n",
        );
        assert!(!sample_needs_secrets(quiet.path(), &Upstream::default()));
    }

    #[test]
    fn sample_needs_secrets_follows_a_file_the_node_stands_on_to_the_step_writing_it() {
        use crate::node_preview::Upstream;
        let dir = protocol(
            "name: files\nengine: duckdb\nsteps:\n  - name: fetch\n    op: http_fetch@1\n    with:\n      url: http://127.0.0.1:9/data.csv\n      out: raw/data.csv\n      headers_env:\n        X-Api-Key: BF_CHECK_FILE_KEY\n  - name: clean\n    command: echo ok\n",
        );
        let by_file = Upstream::new(["clean".to_string()], ["./raw/data.csv".to_string()]);
        let clean_only = Upstream::new(["clean".to_string()], Vec::<String>::new());
        assert!(sample_needs_secrets(dir.path(), &by_file));
        assert!(!sample_needs_secrets(dir.path(), &clean_only));
    }

    #[test]
    fn an_export_a_sample_runs_for_its_file_is_checked_for_secrets() {
        use crate::node_preview::Upstream;
        let dir = protocol(
            "name: files\nengine: duckdb\nsecrets:\n  store:\n    type: http\n    scope: \"http://127.0.0.1:9/\"\n    env:\n      bearer_token: BF_CHECK_EXPORT_KEY\nsteps:\n  - name: export\n    sql: models/export.sql\n    secrets: [store]\n  - name: clean\n    command: echo ok\n",
        );
        std::fs::create_dir_all(dir.path().join("models")).unwrap();
        std::fs::write(
            dir.path().join("models/export.sql"),
            "-- generated: write-delimited on t\nCOPY t TO 'exports/t.csv' (HEADER);\n",
        )
        .unwrap();
        let by_file = Upstream::new(["clean".to_string()], ["./exports/t.csv".to_string()]);
        let clean_only = Upstream::new(["clean".to_string()], Vec::<String>::new());
        assert!(sample_needs_secrets(dir.path(), &by_file));
        assert!(!sample_needs_secrets(dir.path(), &clean_only));
    }

    #[test]
    fn unsupplied_leaves_out_present_optional_and_bound_secrets() {
        let dir = protocol(TWO_STEPS);
        let store = Arc::new(MemorySecretStore::new());
        let mut vault = CredentialsVault::in_memory(store);
        let entry = vault.add_single("Bound", None, "b0und-value-xx").unwrap();
        vault
            .bind_protocol_var(dir.path(), "BOUND", &entry.id, None)
            .unwrap();
        let report: CheckReport = serde_json::from_str(
            r#"{"protocol":"p","target":null,"runnable_only":true,"secrets":[
                {"env_var":"MISSING","required":true,"sensitive":true,"present":false,"source":null,"consumers":[]},
                {"env_var":"ENVSET","required":true,"sensitive":true,"present":true,"source":"process_env","consumers":[]},
                {"env_var":"OPTIONAL","required":false,"sensitive":true,"present":false,"source":null,"consumers":[]},
                {"env_var":"BOUND","required":true,"sensitive":true,"present":false,"source":null,"consumers":[]}
            ],"missing_required":["MISSING","BOUND"]}"#,
        )
        .unwrap();
        let databases = SavedDatabases::in_memory();
        let names: Vec<&str> = report
            .unsupplied(&vault, &databases, dir.path())
            .iter()
            .map(|e| e.env_var.as_str())
            .collect();
        assert_eq!(names, vec!["MISSING"]);
    }

    #[test]
    fn sample_needs_secrets_ignores_stripped_server_connection_even_with_inputs_or_unrelated_parent_path(
    ) {
        use crate::node_preview::Upstream;
        let with_inputs = protocol(
            "name: s\nengine: duckdb\ninputs:\n  given:\n    path: given.csv\nconnections:\n  shop_db:\n    type: postgres\n    host: 127.0.0.1\n    database: shop\n    credentials:\n      password: BF_SAMPLE_SERVER_PW\nsteps:\n  - name: pull\n    connection: shop_db\n    sql: models/pull.sql\n  - name: fetch\n    op: http_fetch@1\n    with:\n      url: http://127.0.0.1:9/x.csv\n      out: raw/x.csv\n  - name: clean\n    sql: models/clean.sql\n",
        );
        std::fs::create_dir_all(with_inputs.path().join("models")).unwrap();
        std::fs::write(with_inputs.path().join("models/pull.sql"), "SELECT 1;\n").unwrap();
        std::fs::write(
            with_inputs.path().join("models/clean.sql"),
            "CREATE TABLE clean AS FROM read_csv('raw/x.csv');\n",
        )
        .unwrap();
        let branch = Upstream::new(["clean".to_string()], ["./raw/x.csv".to_string()]);
        assert!(!sample_needs_secrets(with_inputs.path(), &branch));

        let with_parent = protocol(
            "name: s\nengine: duckdb\nconnections:\n  shop_db:\n    type: postgres\n    host: 127.0.0.1\n    database: shop\n    credentials:\n      password: BF_SAMPLE_SERVER_PW\nsteps:\n  - name: pull\n    connection: shop_db\n    sql: models/pull.sql\n  - name: outside\n    sql: models/outside.sql\n  - name: fetch\n    op: http_fetch@1\n    with:\n      url: http://127.0.0.1:9/x.csv\n      out: raw/x.csv\n  - name: clean\n    sql: models/clean.sql\n",
        );
        std::fs::create_dir_all(with_parent.path().join("models")).unwrap();
        std::fs::write(with_parent.path().join("models/pull.sql"), "SELECT 1;\n").unwrap();
        std::fs::write(
            with_parent.path().join("models/outside.sql"),
            "CREATE TABLE outside AS FROM read_csv('../other.csv');\n",
        )
        .unwrap();
        std::fs::write(
            with_parent.path().join("models/clean.sql"),
            "CREATE TABLE clean AS FROM read_csv('raw/x.csv');\n",
        )
        .unwrap();
        assert!(!sample_needs_secrets(with_parent.path(), &branch));
    }

    #[test]
    fn manifest_secret_watch_tracks_sql_check_and_measure_paths_on_steps_and_hooks() {
        let dir = protocol(
            "name: watched\nengine: duckdb\ndotenv: [.env]\ninputs:\n  raw:\n    path: data/raw.csv\nsecrets:\n  api:\n    type: http\n    scope: \"http://127.0.0.1:9/\"\n    env:\n      bearer_token: BF_WATCH_TOKEN\nhooks:\n  on_init:\n    name: init_hook\n    sql: hooks/init.sql\n  on_exit:\n    name: exit_hook\n    sql: hooks/exit.sql\nsteps:\n  - name: fetch\n    command: echo hi\n    secrets: [api]\n    preconditions:\n      - modified_after:\n          path: raw/modified.csv\n          period: 24h\n      - fresh:\n          path: raw/fresh.csv\n      - command: \"true\"\n  - name: build\n    sql: models/build.sql\n    secrets: [api]\n  - name: verify\n    check: checks/verify.sql\n    risk: Bad rows\n    secrets: [api]\n  - name: metric\n    measure: measures/metric.sql\n    secrets: [api]\n",
        );
        arc::spec::Manifest::load(dir.path()).expect("fixture manifest loads");
        let watch = manifest_secret_watch(dir.path());
        assert!(watch.declares_secrets);
        for rel in [
            ".env",
            "data/raw.csv",
            "hooks/init.sql",
            "hooks/exit.sql",
            "raw/modified.csv",
            "raw/fresh.csv",
            "models/build.sql",
            "checks/verify.sql",
            "measures/metric.sql",
        ] {
            assert!(
                watch.watched_files.contains(&dir.path().join(rel)),
                "expected watched_files to contain {rel}; got {:?}",
                watch.watched_files
            );
        }

        let no_secrets = protocol(
            "name: plain\nengine: duckdb\nsteps:\n  - name: build\n    sql: models/build.sql\n",
        );
        arc::spec::Manifest::load(no_secrets.path()).expect("plain manifest loads");
        let plain_watch = manifest_secret_watch(no_secrets.path());
        assert!(!plain_watch.declares_secrets);
        assert!(plain_watch.watched_files.is_empty());
    }
}
