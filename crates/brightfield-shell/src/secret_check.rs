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
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use serde::Deserialize;

use crate::run::Runner;
use crate::secrets::{dotenv_defined_keys, CredentialsVault};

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
    /// `.env` file (`present`), nor an explicit binding of the Protocol in `dir` to a saved
    /// credential that still exists.
    #[must_use]
    pub fn unsupplied<'a>(&'a self, vault: &CredentialsVault, dir: &Path) -> Vec<&'a CheckEntry> {
        self.secrets
            .iter()
            .filter(|entry| {
                entry.required && !entry.present && !is_bound(vault, dir, &entry.env_var)
            })
            .collect()
    }
}

/// Whether `env_var` of the Protocol in `dir` is explicitly bound to a saved credential whose
/// slot still exists. Reads `credentials.json`'s index only, never a value.
#[must_use]
pub fn is_bound(vault: &CredentialsVault, dir: &Path, env_var: &str) -> bool {
    vault
        .bindings_for_protocol(dir)
        .and_then(|map| map.get(env_var))
        .and_then(|binding| {
            vault
                .entry(&binding.entry_id)?
                .item_id_for_slot(binding.slot.as_deref())
        })
        .is_some()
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
/// environment, `credentials.json`'s index and the keys of the manifest's `.env` files; never a
/// Keychain value, and never starts a subprocess.
#[must_use]
pub fn open_status(dir: &Path, vault: &CredentialsVault) -> Vec<String> {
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
            !in_env && !dotenv.contains(&secret.env_var) && !is_bound(vault, dir, &secret.env_var)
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
    let Ok(manifest) = crate::preview_writes::strip_for_sample_secret_check(dir, &original, needs)
    else {
        return true;
    };
    let Ok(declared) = arc::spec::required_secrets(&manifest) else {
        return true;
    };
    let needed: BTreeSet<&str> = manifest
        .steps
        .iter()
        .filter(|step| {
            needs.needs(
                &step.name,
                crate::node_preview::file_written(dir, step).as_deref(),
            )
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

/// A [`check_runnable`] under way on a worker.
pub struct RunnableCheck {
    outcome: Receiver<Result<CheckReport, String>>,
    done: bool,
}

impl RunnableCheck {
    /// Start checking the Protocol in `dir`, waking the window with `wake` when it answers.
    #[must_use]
    pub fn begin(runner: &Runner, dir: &Path, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, outcome) = mpsc::channel();
        let runner = runner.clone();
        let dir = dir.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("secrets-check".to_string())
            .stack_size(crate::window::WORKER_STACK_BYTES)
            .spawn(move || {
                tx.send(check_runnable(&runner, &dir)).ok();
                wake();
            });
        if let Err(e) = spawned {
            let (tx, outcome) = mpsc::channel();
            let _ = tx.send(Err(format!("could not start the secrets check: {e}")));
            return Self {
                outcome,
                done: false,
            };
        }
        Self {
            outcome,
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
        assert_eq!(
            open_status(dir.path(), &vault),
            vec!["BF_CHECK_UNSET_TOKEN".to_string()]
        );
        let entry = vault.add_single("Token", None, "t0ps3cret-value").unwrap();
        vault
            .bind_protocol_var(dir.path(), "BF_CHECK_UNSET_TOKEN", &entry.id, None)
            .unwrap();
        store.reset_get_count();
        assert!(open_status(dir.path(), &vault).is_empty());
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
        assert!(open_status(dir.path(), &vault).is_empty());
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
        let names: Vec<&str> = report
            .unsupplied(&vault, dir.path())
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
}
