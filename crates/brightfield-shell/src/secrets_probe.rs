//! Isolated App Store Sandbox probe for macOS Keychain storage and `--secrets-stdin` handoff.
//!
//! Invoked exclusively by `scripts/sandbox-measure.sh secrets` via [`PROBE_ENV`] so a signed
//! throwaway `.app` bundle (`online.meridian.sandlab.secrets`) carrying verbatim
//! `packaging/store/Brightfield.entitlements` and an inherit-signed
//! `Contents/Helpers/brightfield-helper` (`packaging/store/Helper.entitlements`, zero
//! `keychain-access-groups`) can measure:
//!
//! - App Sandbox enforcement against an ungranted file outside the container;
//! - `MacKeychainStore` set, get, and delete against an isolated probe Keychain service
//!   ([`PROBE_KEYCHAIN_SERVICE`], distinct from [`crate::secrets::KEYCHAIN_SERVICE`] as asserted
//!   by `probe_keychain_service_is_distinct_from_production_service`);
//! - explicit-wins refusal before per-Protocol binding;
//! - `Run::begin_with_secrets` piping the bound secret over `--secrets-stdin` to
//!   `Contents/Helpers/brightfield-helper`;
//! - zero temp secret files and zero raw secret bytes on disk;
//! - active `SecretScrubber` redaction in run logs and `build/.arcform/runs/*.json`.

use std::collections::BTreeSet;
use std::io::{self, BufRead as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arc::spec::Manifest;
use zeroize::Zeroizing;

use crate::run::{runs_dir, Run, Runner, HELPER_NAME};
use crate::secrets::{CredentialKind, CredentialsVault, MacKeychainStore, SecretStore};

/// Environment variable that enters the isolated App Sandbox secrets probe when set.
///
/// Checked in `main` after `serve_as_dovetail_if_asked` and `serve_as_runner_if_asked`, and
/// removed from the probe process environment immediately on entry so spawned children do not
/// inherit it.
pub const PROBE_ENV: &str = "BRIGHTFIELD_SECRETS_SANDBOX_PROBE";

/// Hardcoded throwaway Keychain service name used exclusively by the sandbox probe.
///
/// Distinct from [`crate::secrets::KEYCHAIN_SERVICE`]
/// (`probe_keychain_service_is_distinct_from_production_service`), keeping the probe isolated
/// from Brightfield's user credentials.
pub const PROBE_KEYCHAIN_SERVICE: &str = "online.meridian.sandlab.secrets.probe";

/// Environment variable declared by the probe Protocols' `http_fetch@1` steps.
const PROBE_ENV_VAR: &str = "PROBE_API_TOKEN";

/// Redaction marker emitted by `arc`'s `SecretScrubber`.
const ARC_REDACTED_MARKER: &str = "***REDACTED***";

/// Minimum length of the ephemeral probe token (above `arc`'s 8-byte scrubbing threshold).
const MIN_PROBE_TOKEN_LEN: usize = 16;

/// RAII cleanup guard ensuring every Keychain item written during a probe is deleted on exit,
/// even if a later row fails or panics.
struct KeychainCleanupGuard {
    store: Arc<dyn SecretStore>,
    item_ids: Vec<String>,
}

impl KeychainCleanupGuard {
    fn new(store: Arc<dyn SecretStore>) -> Self {
        Self {
            store,
            item_ids: Vec::new(),
        }
    }

    fn track(&mut self, item_id: String) {
        self.item_ids.push(item_id);
    }
}

impl Drop for KeychainCleanupGuard {
    fn drop(&mut self) {
        for item_id in &self.item_ids {
            let _ = self.store.delete(item_id);
        }
    }
}

/// Arguments parsed for one sandbox secrets probe invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProbeArgs {
    proto_dir: PathBuf,
    scrub_proto_dir: PathBuf,
    credentials_path: PathBuf,
    outside_control_path: PathBuf,
}

fn parse_probe_args(args: impl IntoIterator<Item = String>) -> Result<ProbeArgs, String> {
    let items: Vec<String> = args.into_iter().collect();
    if items.len() != 4 {
        return Err(format!(
            "secrets sandbox probe expects 4 arguments \
             (PROTO_DIR SCRUB_PROTO_DIR CREDENTIALS_JSON OUTSIDE_CONTROL), got {}",
            items.len()
        ));
    }
    Ok(ProbeArgs {
        proto_dir: PathBuf::from(&items[0]),
        scrub_proto_dir: PathBuf::from(&items[1]),
        credentials_path: PathBuf::from(&items[2]),
        outside_control_path: PathBuf::from(&items[3]),
    })
}

/// One measured row emitted by the probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRow {
    pub case: &'static str,
    pub ok: bool,
    pub detail: String,
}

impl ProbeRow {
    fn pass(case: &'static str, detail: impl Into<String>) -> Self {
        Self {
            case,
            ok: true,
            detail: detail.into(),
        }
    }

    fn fail(case: &'static str, detail: impl Into<String>) -> Self {
        Self {
            case,
            ok: false,
            detail: detail.into(),
        }
    }

    fn format_tsv(&self) -> String {
        let status = if self.ok { "0" } else { "1" };
        // Keep TSV columns single-line and tab-free so scripts/sandbox-measure.sh parses cleanly.
        let clean = self.detail.replace(['\t', '\r', '\n'], " ");
        format!("{}\t{status}\t{clean}", self.case)
    }
}

/// If [`PROBE_ENV`] is set, run the isolated sandbox secrets probe and exit the process.
///
/// Called in `main` immediately after `serve_as_dovetail_if_asked` and `serve_as_runner_if_asked`
/// so helper children spawned with `BRIGHTFIELD_RUN_AS_ARC=1` take the runner path instead.
pub fn serve_if_asked() {
    if std::env::var_os(PROBE_ENV).is_none() {
        return;
    }
    // Clear immediately so no spawned child process inherits the probe trigger.
    std::env::remove_var(PROBE_ENV);

    let args = match parse_probe_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("secrets-probe: {err}");
            std::process::exit(2);
        }
    };

    let token = match read_probe_token_from_stdin() {
        Ok(token) => token,
        Err(err) => {
            eprintln!("secrets-probe: {err}");
            std::process::exit(2);
        }
    };

    let store: Arc<dyn SecretStore> =
        Arc::new(MacKeychainStore::with_service(PROBE_KEYCHAIN_SERVICE));
    let runner = Runner::this_binary();
    let rows = run_probe(&args, &token, store, runner.as_ref());

    let mut failed = 0usize;
    for row in &rows {
        println!("{}", row.format_tsv());
        if !row.ok {
            failed += 1;
        }
    }
    if failed == 0 {
        std::process::exit(0);
    } else {
        std::process::exit(1);
    }
}

fn read_probe_token_from_stdin() -> Result<Zeroizing<String>, String> {
    let stdin = io::stdin();
    let mut line = String::new();
    stdin
        .lock()
        .read_line(&mut line)
        .map_err(|e| format!("could not read probe token from stdin: {e}"))?;
    let trimmed = line.trim().to_string();
    drop(line);
    let token = Zeroizing::new(trimmed);
    if token.len() < MIN_PROBE_TOKEN_LEN {
        return Err(format!(
            "probe token on stdin must be at least {MIN_PROBE_TOKEN_LEN} characters"
        ));
    }
    Ok(token)
}

fn collect_all_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Core sandbox probe sequence executed inside the Store-entitled throwaway bundle.
fn run_probe(
    args: &ProbeArgs,
    token: &Zeroizing<String>,
    store: Arc<dyn SecretStore>,
    runner: Option<&Runner>,
) -> Vec<ProbeRow> {
    let mut rows = Vec::new();
    let mut cleanup = KeychainCleanupGuard::new(store.clone());

    // 1. Sandbox control: reading an ungranted file outside the container must be refused.
    match std::fs::read_to_string(&args.outside_control_path) {
        Ok(_) => rows.push(ProbeRow::fail(
            "sandbox-control",
            format!(
                "read {} succeeded: App Sandbox did not block ungranted outside path",
                args.outside_control_path.display()
            ),
        )),
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            rows.push(ProbeRow::pass("sandbox-control", format!("refused: {err}")));
        }
        Err(err) => rows.push(ProbeRow::fail(
            "sandbox-control",
            format!(
                "unexpected error reading {} (expected PermissionDenied): {err}",
                args.outside_control_path.display()
            ),
        )),
    }

    // 2. Keychain set + mode-0600 credentials.json with zero secret bytes.
    let mut vault = match CredentialsVault::load(args.credentials_path.clone(), store.clone()) {
        Ok(vault) => vault,
        Err(err) => {
            rows.push(ProbeRow::fail(
                "keychain-set",
                format!("failed to load credentials index: {err}"),
            ));
            return rows;
        }
    };

    let entry = match vault.add_single(
        "Sandbox probe token",
        Some(PROBE_ENV_VAR.to_string()),
        token.as_str(),
    ) {
        Ok(entry) => entry,
        Err(err) => {
            rows.push(ProbeRow::fail(
                "keychain-set",
                format!("Keychain set failed: {err}"),
            ));
            return rows;
        }
    };
    let item_id = match &entry.kind {
        CredentialKind::Single { item_id, .. } => item_id.clone(),
        CredentialKind::Group { .. } => {
            rows.push(ProbeRow::fail(
                "keychain-set",
                "add_single returned unexpected Group entry",
            ));
            return rows;
        }
    };
    cleanup.track(item_id.clone());

    match verify_credentials_json_hygiene(&args.credentials_path, token.as_str()) {
        Ok(detail) => rows.push(ProbeRow::pass("keychain-set", detail)),
        Err(err) => rows.push(ProbeRow::fail("keychain-set", err)),
    }

    // 3. Keychain get: read back exact value through SecretStore::get.
    match store.get(&item_id) {
        Ok(Some(raw)) => {
            let got = Zeroizing::new(raw);
            if got.as_str() == token.as_str() {
                rows.push(ProbeRow::pass(
                    "keychain-get",
                    "read exact value back from Keychain",
                ));
            } else {
                rows.push(ProbeRow::fail(
                    "keychain-get",
                    "value read back from Keychain did not match",
                ));
            }
        }
        Ok(None) => rows.push(ProbeRow::fail(
            "keychain-get",
            "Keychain get returned None immediately after set",
        )),
        Err(err) => rows.push(ProbeRow::fail(
            "keychain-get",
            format!("Keychain get failed: {err}"),
        )),
    }

    // 4. Explicit-wins: unbound Protocol resolves zero secrets despite matching suggested_env.
    let manifest = match Manifest::load(&args.proto_dir) {
        Ok(manifest) => manifest,
        Err(err) => {
            rows.push(ProbeRow::fail(
                "explicit-unbound",
                format!("failed to load probe manifest: {err}"),
            ));
            return rows;
        }
    };
    match vault.resolve_bound_secrets_for_run(
        &args.proto_dir,
        &manifest,
        &crate::databases::SavedDatabases::in_memory(),
    ) {
        Ok(map) if map.is_empty() => rows.push(ProbeRow::pass(
            "explicit-unbound",
            "0 secrets resolved without explicit per-Protocol binding",
        )),
        Ok(map) => rows.push(ProbeRow::fail(
            "explicit-unbound",
            format!("unbound Protocol received {} secret(s)", map.len()),
        )),
        Err(err) => rows.push(ProbeRow::fail(
            "explicit-unbound",
            format!("resolve_bound_secrets_for_run failed: {err}"),
        )),
    }

    // 5. Helper runner check: verify Runner::this_binary resolves to Contents/Helpers/brightfield-helper.
    let Some(runner) = runner else {
        rows.push(ProbeRow::fail(
            "helper-runner",
            "Runner::this_binary returned None",
        ));
        return rows;
    };
    let canonical_runner =
        std::fs::canonicalize(runner.program()).unwrap_or_else(|_| runner.program().to_path_buf());
    let helper_suffix = Path::new("Contents").join("Helpers").join(HELPER_NAME);
    if is_bundle_helper_path(&canonical_runner) {
        rows.push(ProbeRow::pass(
            "helper-runner",
            format!("resolved {}", helper_suffix.display()),
        ));
    } else {
        rows.push(ProbeRow::fail(
            "helper-runner",
            format!(
                "expected runner ending in {}, got {}",
                helper_suffix.display(),
                canonical_runner.display()
            ),
        ));
    }

    // 6. Bind and run via --secrets-stdin to brightfield-helper.
    if let Err(err) = vault.bind_protocol_var(&args.proto_dir, PROBE_ENV_VAR, &entry.id, None) {
        rows.push(ProbeRow::fail(
            "stdin-handoff",
            format!("bind_protocol_var failed: {err}"),
        ));
        return rows;
    }
    let resolved = match vault.resolve_bound_secrets_for_run(
        &args.proto_dir,
        &manifest,
        &crate::databases::SavedDatabases::in_memory(),
    ) {
        Ok(resolved) if resolved.len() == 1 && resolved.contains_key(PROBE_ENV_VAR) => resolved,
        Ok(resolved) => {
            rows.push(ProbeRow::fail(
                "stdin-handoff",
                format!("expected 1 bound secret, got {}", resolved.len()),
            ));
            return rows;
        }
        Err(err) => {
            rows.push(ProbeRow::fail(
                "stdin-handoff",
                format!("resolve_bound_secrets_for_run failed: {err}"),
            ));
            return rows;
        }
    };

    let finished = Run::begin_with_secrets(runner, &args.proto_dir, resolved, || {}).wait();
    let fetched_path = args.proto_dir.join("build/fetched.txt");
    let fetched_ok = std::fs::read_to_string(&fetched_path)
        .map(|s| s.trim() == "authenticated")
        .unwrap_or(false);
    let log_clean = !finished.log.contains(token.as_str());
    if finished.succeeded && finished.record.is_some() && fetched_ok && log_clean {
        rows.push(ProbeRow::pass(
            "stdin-handoff",
            "exit 0; helper authenticated via --secrets-stdin and wrote build/fetched.txt",
        ));
    } else {
        let safe_log = finished.log.replace(token.as_str(), "<secret-leaked>");
        rows.push(ProbeRow::fail(
            "stdin-handoff",
            format!(
                "succeeded={} record={} fetched_ok={} log_clean={} log={}",
                finished.succeeded,
                finished.record.is_some(),
                fetched_ok,
                log_clean,
                safe_log.chars().take(180).collect::<String>()
            ),
        ));
    }

    // 7. Zero temp secret files and zero raw secret bytes anywhere in the Protocol directory,
    // credentials.json, TMPDIR, or arc's DB/cache/history directories.
    let mut scan_dirs = vec![std::env::temp_dir()];
    for env_key in [
        "ARCFORM_DB_DIR",
        "ARCFORM_FETCH_CACHE",
        "ARCFORM_HISTORY_DIR",
    ] {
        if let Some(dir) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
            scan_dirs.push(PathBuf::from(dir));
        }
    }
    match verify_no_temp_secret_files(
        &args.proto_dir,
        &args.credentials_path,
        &scan_dirs,
        token.as_str(),
    ) {
        Ok(detail) => rows.push(ProbeRow::pass("no-temp-files", detail)),
        Err(err) => rows.push(ProbeRow::fail("no-temp-files", err)),
    }

    // 8. Active log & run.json scrubbing: run a Protocol whose redirect-error echoes the token,
    // verifying `arc` replaces it with `***REDACTED***` in both Finished::log and run.json.
    rows.push(run_scrub_check(
        &mut vault,
        &entry.id,
        &args.scrub_proto_dir,
        runner,
        token.as_str(),
    ));

    // 9. Keychain delete: deleting the credential prunes bindings and removes the Keychain item.
    match vault.delete(&entry.id) {
        Ok(true) => match store.get(&item_id) {
            Ok(None)
                if vault.index().entries.is_empty()
                    && vault.index().protocol_bindings.is_empty() =>
            {
                rows.push(ProbeRow::pass(
                    "keychain-delete",
                    "deleted Keychain item and pruned bindings; follow-up get returned None",
                ));
            }
            Ok(None) => rows.push(ProbeRow::fail(
                "keychain-delete",
                "Keychain item deleted, but credentials index still holds entries or bindings",
            )),
            Ok(Some(_)) => rows.push(ProbeRow::fail(
                "keychain-delete",
                "Keychain item still readable after delete",
            )),
            Err(err) => rows.push(ProbeRow::fail(
                "keychain-delete",
                format!("follow-up Keychain get failed: {err}"),
            )),
        },
        Ok(false) => rows.push(ProbeRow::fail(
            "keychain-delete",
            "vault.delete returned false for existing entry",
        )),
        Err(err) => rows.push(ProbeRow::fail(
            "keychain-delete",
            format!("vault.delete failed: {err}"),
        )),
    }

    rows
}

fn is_bundle_helper_path(path: &Path) -> bool {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            std::path::Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized.ends_with(Path::new("Contents").join("Helpers").join(HELPER_NAME))
}

fn verify_credentials_json_hygiene(
    credentials_path: &Path,
    secret: &str,
) -> Result<String, String> {
    let raw = std::fs::read_to_string(credentials_path)
        .map_err(|e| format!("could not read {}: {e}", credentials_path.display()))?;
    if raw.contains(secret) {
        return Err("credentials.json contained raw secret bytes".to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(credentials_path)
            .map_err(|e| format!("could not stat {}: {e}", credentials_path.display()))?
            .permissions()
            .mode()
            & 0o777;
        if mode != 0o600 {
            return Err(format!(
                "credentials.json mode was {mode:#o}, expected 0600"
            ));
        }
    }
    Ok("stored opaque Keychain item; credentials.json mode 0600 with 0 secret bytes".to_string())
}

fn verify_no_temp_secret_files(
    proto_dir: &Path,
    credentials_path: &Path,
    extra_dirs: &[PathBuf],
    secret: &str,
) -> Result<String, String> {
    let files: BTreeSet<PathBuf> = collect_all_files(proto_dir)
        .into_iter()
        .filter_map(|p| p.strip_prefix(proto_dir).ok().map(Path::to_path_buf))
        .collect();
    if files.is_empty() {
        return Err("Protocol folder was empty after run".to_string());
    }
    for rel in &files {
        let rel_str = rel.to_string_lossy();
        let allowed = rel_str == "arcform.yaml"
            || rel_str == "build/fetched.txt"
            || rel_str == "build/fetched.txt.arcmeta"
            || rel_str == "build/.arcform/brightfield-run.lock"
            || rel_str.starts_with("build/.arcform/runs/");
        if !allowed {
            return Err(format!("unexpected file in Protocol folder: {rel_str}"));
        }
        let bytes = std::fs::read(proto_dir.join(rel))
            .map_err(|e| format!("could not read {rel_str}: {e}"))?;
        if bytes.windows(secret.len()).any(|w| w == secret.as_bytes()) {
            return Err(format!("raw secret bytes found in {rel_str}"));
        }
    }
    let creds_bytes = std::fs::read(credentials_path)
        .map_err(|e| format!("could not read credentials.json: {e}"))?;
    if creds_bytes
        .windows(secret.len())
        .any(|w| w == secret.as_bytes())
    {
        return Err("raw secret bytes found in credentials.json".to_string());
    }
    let mut extra_files_checked = 0usize;
    for dir in extra_dirs {
        if !dir.exists() {
            continue;
        }
        for file in collect_all_files(dir) {
            let bytes = std::fs::read(&file)
                .map_err(|e| format!("could not read {}: {e}", file.display()))?;
            if bytes.windows(secret.len()).any(|w| w == secret.as_bytes()) {
                return Err(format!("raw secret bytes found in {}", file.display()));
            }
            extra_files_checked += 1;
        }
    }
    Ok(format!(
        "0 temp secret files ({} Protocol files + {} TMPDIR/db/cache/history files checked); 0 raw secret bytes on disk",
        files.len(),
        extra_files_checked
    ))
}

fn run_scrub_check(
    vault: &mut CredentialsVault,
    entry_id: &str,
    scrub_proto_dir: &Path,
    runner: &Runner,
    secret: &str,
) -> ProbeRow {
    let scrub_manifest = match Manifest::load(scrub_proto_dir) {
        Ok(m) => m,
        Err(err) => {
            return ProbeRow::fail(
                "scrub-logs",
                format!("failed to load scrub manifest: {err}"),
            );
        }
    };
    if let Err(err) = vault.bind_protocol_var(scrub_proto_dir, PROBE_ENV_VAR, entry_id, None) {
        return ProbeRow::fail("scrub-logs", format!("bind_protocol_var failed: {err}"));
    }
    let resolved = match vault.resolve_bound_secrets_for_run(
        scrub_proto_dir,
        &scrub_manifest,
        &crate::databases::SavedDatabases::in_memory(),
    ) {
        Ok(map) => map,
        Err(err) => {
            return ProbeRow::fail(
                "scrub-logs",
                format!("resolve_bound_secrets_for_run failed: {err}"),
            );
        }
    };
    let finished = Run::begin_with_secrets(runner, scrub_proto_dir, resolved, || {}).wait();
    if finished.succeeded {
        return ProbeRow::fail(
            "scrub-logs",
            "scrub probe run unexpectedly succeeded (expected HTTP 400 error echoing secret)",
        );
    }
    if finished.log.contains(secret) {
        return ProbeRow::fail("scrub-logs", "raw secret bytes survived in Finished::log");
    }
    if !finished.log.contains(ARC_REDACTED_MARKER) {
        return ProbeRow::fail(
            "scrub-logs",
            format!(
                "expected {ARC_REDACTED_MARKER} in Finished::log, got: {}",
                finished.log.chars().take(180).collect::<String>()
            ),
        );
    }
    let run_files = collect_all_files(&runs_dir(scrub_proto_dir));
    if run_files.is_empty() {
        return ProbeRow::fail(
            "scrub-logs",
            "no run artefacts written under build/.arcform/runs/",
        );
    }
    let mut record_has_redaction = false;
    for file in &run_files {
        let content = match std::fs::read_to_string(file) {
            Ok(c) => c,
            Err(err) => {
                return ProbeRow::fail(
                    "scrub-logs",
                    format!("could not read {}: {err}", file.display()),
                );
            }
        };
        if content.contains(secret) {
            return ProbeRow::fail(
                "scrub-logs",
                format!("raw secret bytes survived in {}", file.display()),
            );
        }
        if file.extension().is_some_and(|e| e == "json") && content.contains(ARC_REDACTED_MARKER) {
            record_has_redaction = true;
        }
    }
    if !record_has_redaction {
        return ProbeRow::fail(
            "scrub-logs",
            format!("expected {ARC_REDACTED_MARKER} inside build/.arcform/runs/*.json"),
        );
    }
    for file in collect_all_files(scrub_proto_dir) {
        let bytes = match std::fs::read(&file) {
            Ok(b) => b,
            Err(err) => {
                return ProbeRow::fail(
                    "scrub-logs",
                    format!("could not read {}: {err}", file.display()),
                );
            }
        };
        if bytes.windows(secret.len()).any(|w| w == secret.as_bytes()) {
            return ProbeRow::fail(
                "scrub-logs",
                format!("raw secret bytes survived in {}", file.display()),
            );
        }
    }
    ProbeRow::pass(
        "scrub-logs",
        format!(
            "scrubbed to {ARC_REDACTED_MARKER} in run log and run.json (0 raw bytes across {} artefact(s))",
            run_files.len()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecretStore;

    #[test]
    fn probe_keychain_service_is_distinct_from_production_service() {
        assert_ne!(
            PROBE_KEYCHAIN_SERVICE,
            crate::secrets::KEYCHAIN_SERVICE,
            "the sandbox probe must never target Brightfield's production Keychain service"
        );
    }

    #[test]
    fn parse_probe_args_requires_exactly_four_paths() {
        assert!(parse_probe_args(Vec::<String>::new()).is_err());
        assert!(parse_probe_args(["a", "b", "c"].into_iter().map(str::to_string)).is_err());
        let parsed = parse_probe_args(["p", "s", "c", "o"].into_iter().map(str::to_string))
            .expect("4 args parse");
        assert_eq!(parsed.proto_dir, PathBuf::from("p"));
        assert_eq!(parsed.scrub_proto_dir, PathBuf::from("s"));
        assert_eq!(parsed.credentials_path, PathBuf::from("c"));
        assert_eq!(parsed.outside_control_path, PathBuf::from("o"));
    }

    #[test]
    fn cleanup_guard_deletes_tracked_items_on_drop() {
        let store = Arc::new(MemorySecretStore::new());
        store.set("probe-item-1", "secret-val").expect("set");
        {
            let mut guard = KeychainCleanupGuard::new(store.clone());
            guard.track("probe-item-1".to_string());
        }
        assert_eq!(store.get("probe-item-1").expect("get"), None);
    }

    #[test]
    fn bundle_helper_path_accepts_parent_relative_and_canonical_paths() {
        assert!(is_bundle_helper_path(Path::new(
            "/tmp/secrets.app/Contents/MacOS/../Helpers/brightfield-helper"
        )));
        assert!(is_bundle_helper_path(Path::new(
            "/Applications/Brightfield.app/Contents/Helpers/brightfield-helper"
        )));
        assert!(!is_bundle_helper_path(Path::new(
            "/Applications/Brightfield.app/Contents/MacOS/brightfield"
        )));
    }

    #[test]
    fn no_temp_secret_files_detects_secret_bytes_written_to_tmpdir_or_cache() {
        let root = tempfile::tempdir().expect("tempdir");
        let proto_dir = root.path().join("proto");
        let creds_path = root.path().join("credentials.json");
        let tmp_dir = root.path().join("tmp");
        let cache_dir = root.path().join("cache");
        std::fs::create_dir_all(&proto_dir).expect("proto dir");
        std::fs::create_dir_all(&tmp_dir).expect("tmp dir");
        std::fs::create_dir_all(&cache_dir).expect("cache dir");
        std::fs::write(proto_dir.join("arcform.yaml"), "name: p\nengine: duckdb\n")
            .expect("manifest");
        // The file every run locks, which a clean folder holds after one.
        drop(crate::run_lock::try_take(&proto_dir));
        std::fs::write(&creds_path, "{}").expect("credentials");

        let secret = "bf-test-probe-secret-value-998877";
        assert!(
            verify_no_temp_secret_files(
                &proto_dir,
                &creds_path,
                &[tmp_dir.clone(), cache_dir.clone()],
                secret,
            )
            .is_ok(),
            "a clean proto with its run lock, credentials, tmp, and cache directories must pass"
        );

        let leaked_tmp = tmp_dir.join("secret.txt");
        std::fs::write(&leaked_tmp, format!("token={secret}\n")).expect("write leaked tmp");
        let err = verify_no_temp_secret_files(
            &proto_dir,
            &creds_path,
            &[tmp_dir.clone(), cache_dir.clone()],
            secret,
        )
        .expect_err("secret written into TMPDIR must fail no-temp-files");
        assert!(
            err.contains("raw secret bytes found"),
            "unexpected error message: {err}"
        );

        std::fs::remove_file(&leaked_tmp).expect("remove leaked tmp");
        let leaked_cache = cache_dir.join("entry.json");
        std::fs::write(&leaked_cache, format!("{{\"t\":\"{secret}\"}}"))
            .expect("write leaked cache");
        let err =
            verify_no_temp_secret_files(&proto_dir, &creds_path, &[tmp_dir, cache_dir], secret)
                .expect_err("secret written into cache dir must fail no-temp-files");
        assert!(
            err.contains("raw secret bytes found"),
            "unexpected error message: {err}"
        );
    }
}
