//! Persisted telemetry consent, random install ID, and crash-detection sentinel.
//!
//! Consent and install ID live inside `<config_dir>/preferences.json` alongside
//! Brightfield's other preferences (`protocols_dir`, `default_app_asked`), using
//! the existing atomic read/write helpers so unrelated keys are preserved.
//!
//! Each telemetry-enabled process holds an OS file lock (`File::try_lock`) on
//! `<config_dir>/telemetry/sessions/<uuid>.json`. While the process runs, any
//! concurrent Brightfield window sees the lock held and leaves it alone. On
//! clean exit (or opt-out) the process deletes its own sentinel file. If the
//! process crashes, the OS releases the lock while leaving the file behind, so
//! the next telemetry-enabled launch acquires the lock, reads the previous
//! Brightfield version, removes the stale file, and emits `last_session_crashed`.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::protocols_dir::{read_preferences, write_preferences, PREFERENCES_FILE};

/// JSON key in `preferences.json` storing the explorer's telemetry choice.
pub const CONSENT_FIELD: &str = "telemetry_consent";

/// JSON key in `preferences.json` storing the random UUID v4 install ID.
pub const INSTALL_ID_FIELD: &str = "telemetry_install_id";

/// Directory name holding per-process crash sentinels inside `<config_dir>/telemetry/`.
pub const SESSIONS_DIR_NAME: &str = "sessions";

/// The explorer's persisted telemetry consent choice (before applying any
/// managed preference override).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentChoice {
    Undecided,
    Enabled,
    Disabled,
}

impl ConsentChoice {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Undecided => "undecided",
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "enabled" => Self::Enabled,
            "disabled" => Self::Disabled,
            _ => Self::Undecided,
        }
    }
}

/// Persisted telemetry preference and install ID read from `preferences.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedTelemetry {
    pub consent: ConsentChoice,
    pub install_id: Option<String>,
}

impl Default for PersistedTelemetry {
    fn default() -> Self {
        Self {
            consent: ConsentChoice::Undecided,
            install_id: None,
        }
    }
}

fn preferences_file(config_dir: &Path) -> PathBuf {
    config_dir.join(PREFERENCES_FILE)
}

/// Load persisted telemetry consent and install ID from `<config_dir>/preferences.json`.
///
/// Missing or corrupt files fall back to [`ConsentChoice::Undecided`] with no
/// install ID (`corrupt_preferences_defaults_safely_to_undecided`).
pub fn load_state(config_dir: &Path) -> PersistedTelemetry {
    let path = preferences_file(config_dir);
    let Ok(fields) = read_preferences(&path) else {
        return PersistedTelemetry::default();
    };
    let consent = fields
        .get(CONSENT_FIELD)
        .and_then(Value::as_str)
        .map(ConsentChoice::parse)
        .unwrap_or(ConsentChoice::Undecided);
    let install_id = if consent == ConsentChoice::Enabled {
        fields
            .get(INSTALL_ID_FIELD)
            .and_then(Value::as_str)
            .filter(|s| Uuid::parse_str(s).is_ok())
            .map(ToOwned::to_owned)
    } else {
        None
    };
    PersistedTelemetry {
        consent,
        install_id,
    }
}

/// Persist `state` into `<config_dir>/preferences.json`, preserving all other
/// preference keys. When `state.consent != Enabled`, `telemetry_install_id` is
/// removed. If an existing `preferences.json` cannot be read or parsed, returns
/// `Err` and leaves the file untouched (`corrupt_preferences_is_not_overwritten_by_save_state`).
pub fn save_state(config_dir: &Path, state: &PersistedTelemetry) -> Result<(), String> {
    let path = preferences_file(config_dir);
    let mut fields = if path.exists() {
        read_preferences(&path)?
    } else {
        Map::new()
    };
    fields.insert(
        CONSENT_FIELD.to_string(),
        Value::String(state.consent.as_str().to_string()),
    );
    match (&state.consent, &state.install_id) {
        (ConsentChoice::Enabled, Some(id)) => {
            fields.insert(INSTALL_ID_FIELD.to_string(), Value::String(id.clone()));
        }
        _ => {
            fields.remove(INSTALL_ID_FIELD);
        }
    }
    write_preferences(&path, fields)
}

/// Generate a fresh random UUID v4 install ID derived from nothing on the machine.
pub fn new_install_id() -> String {
    Uuid::new_v4().to_string()
}

/// Persist `Disabled` and remove `telemetry_install_id`.
pub fn clear_install_id_and_disable(config_dir: &Path) -> Result<(), String> {
    save_state(
        config_dir,
        &PersistedTelemetry {
            consent: ConsentChoice::Disabled,
            install_id: None,
        },
    )
}

#[derive(Debug, Serialize, Deserialize)]
struct SessionSentinel {
    version: String,
}

/// Live OS-locked crash sentinel held for one active telemetry-enabled session.
///
/// Dropping without calling [`Self::clean_exit`] releases the OS lock while
/// leaving the file on disk (which models an abnormal exit/crash).
#[derive(Debug)]
pub struct ActiveSessionSentinel {
    path: PathBuf,
    _lock: File,
}

impl ActiveSessionSentinel {
    /// Create and exclusively lock a fresh session sentinel file under
    /// `<telemetry_dir>/sessions/`. Created under a `.new` name, locked, and
    /// populated before renaming to `.json` so a concurrent reaper only sees
    /// fully locked `.json` files.
    pub fn acquire(telemetry_dir: &Path, version: &str) -> Option<Self> {
        let dir = telemetry_dir.join(SESSIONS_DIR_NAME);
        fs::create_dir_all(&dir).ok()?;
        let id = Uuid::now_v7();
        let staging = dir.join(format!("{id}.json.new"));
        let final_path = dir.join(format!("{id}.json"));
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&staging).ok()?;
        if file.try_lock().is_err() {
            let _ = fs::remove_file(&staging);
            return None;
        }
        let Ok(bytes) = serde_json::to_vec(&SessionSentinel {
            version: version.to_string(),
        }) else {
            let _ = fs::remove_file(&staging);
            return None;
        };
        if file.write_all(&bytes).is_err()
            || file.flush().is_err()
            || fs::rename(&staging, &final_path).is_err()
        {
            let _ = fs::remove_file(&staging);
            return None;
        }
        Some(Self {
            path: final_path,
            _lock: file,
        })
    }

    /// Mark this session as having exited cleanly by deleting its sentinel file.
    pub fn clean_exit(self) {
        let _ = fs::remove_file(&self.path);
        drop(self._lock);
    }
}

/// Scan `<telemetry_dir>/sessions/` for unlocked (crashed) session sentinels,
/// removing each unlocked file and returning the recorded Brightfield versions.
/// Files currently locked by another running Brightfield window are untouched.
pub fn reap_crashed_sessions(telemetry_dir: &Path) -> Vec<String> {
    let dir = telemetry_dir.join(SESSIONS_DIR_NAME);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut crashed = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
            continue;
        };
        if file.try_lock().is_err() {
            // Still held by a live sibling Brightfield window.
            continue;
        }
        let bytes = fs::read(&path).ok();
        let _ = fs::remove_file(&path);
        drop(file);
        if let Some(version) = bytes
            .and_then(|b| serde_json::from_slice::<SessionSentinel>(&b).ok())
            .map(|s| s.version)
            .filter(|v| !v.trim().is_empty())
        {
            crashed.push(version);
        }
    }
    crashed
}

/// Remove any unlocked session sentinels (used on opt-out).
pub fn remove_unlocked_sentinels(telemetry_dir: &Path) {
    let _ = reap_crashed_sessions(telemetry_dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_preferences_defaults_safely_to_undecided() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PREFERENCES_FILE), "{ not valid json").unwrap();
        let state = load_state(dir.path());
        assert_eq!(state.consent, ConsentChoice::Undecided);
        assert_eq!(state.install_id, None);
    }

    #[test]
    fn corrupt_preferences_is_not_overwritten_by_save_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PREFERENCES_FILE);
        std::fs::write(&path, "{ not valid json").unwrap();
        let res = save_state(
            dir.path(),
            &PersistedTelemetry {
                consent: ConsentChoice::Enabled,
                install_id: Some(new_install_id()),
            },
        );
        assert!(res.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not valid json");
    }

    #[test]
    fn save_and_reload_preserves_other_preferences_and_clears_id_on_disable() {
        let dir = tempfile::tempdir().unwrap();
        let pref_path = dir.path().join(PREFERENCES_FILE);
        let mut initial = Map::new();
        initial.insert(
            "protocols_dir".into(),
            Value::String("/tmp/protocols".into()),
        );
        write_preferences(&pref_path, initial).unwrap();

        let id = new_install_id();
        assert!(Uuid::parse_str(&id).is_ok());
        save_state(
            dir.path(),
            &PersistedTelemetry {
                consent: ConsentChoice::Enabled,
                install_id: Some(id.clone()),
            },
        )
        .unwrap();

        let loaded = load_state(dir.path());
        assert_eq!(loaded.consent, ConsentChoice::Enabled);
        assert_eq!(loaded.install_id.as_deref(), Some(id.as_str()));
        let raw = read_preferences(&pref_path).unwrap();
        assert_eq!(
            raw.get("protocols_dir").and_then(Value::as_str),
            Some("/tmp/protocols")
        );

        clear_install_id_and_disable(dir.path()).unwrap();
        let disabled = load_state(dir.path());
        assert_eq!(disabled.consent, ConsentChoice::Disabled);
        assert_eq!(disabled.install_id, None);
        let raw_after = read_preferences(&pref_path).unwrap();
        assert!(!raw_after.contains_key(INSTALL_ID_FIELD));
        assert_eq!(
            raw_after.get("protocols_dir").and_then(Value::as_str),
            Some("/tmp/protocols")
        );
    }

    #[test]
    fn crash_sentinel_ignores_live_sibling_and_reaps_crashed_session() {
        let dir = tempfile::tempdir().unwrap();
        assert!(reap_crashed_sessions(dir.path()).is_empty());

        let live = ActiveSessionSentinel::acquire(dir.path(), "0.1.9").unwrap();
        // While live is held, a concurrent window does not mistake it for a crash.
        assert!(reap_crashed_sessions(dir.path()).is_empty());

        // Simulate a crash by dropping without calling clean_exit().
        let crashed = ActiveSessionSentinel::acquire(dir.path(), "0.1.8").unwrap();
        drop(crashed);

        // Next launch reaps only the crashed session and leaves `live` intact.
        assert_eq!(reap_crashed_sessions(dir.path()), vec!["0.1.8".to_string()]);
        assert!(reap_crashed_sessions(dir.path()).is_empty());

        // Clean exit removes its file so nothing is reaped afterward.
        live.clean_exit();
        assert!(reap_crashed_sessions(dir.path()).is_empty());
    }
}
