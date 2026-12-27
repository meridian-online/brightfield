//! Preferences persistence for automatic reference-dataset discovery index
//! downloads (`reference_index_online` in `preferences.json`).
//!
//! Defaults to `true` (online by default), matching Hugh's 2026-12-22 ruling,
//! and preserves every other key in `preferences.json` when updated.

use std::path::Path;

use serde_json::{Map, Value};

use crate::protocols_dir::{preferences_path, read_preferences, write_preferences};

/// JSON key in `preferences.json` controlling whether Brightfield refreshes the
/// compact reference-dataset index automatically when online.
pub const REFERENCE_INDEX_ONLINE_FIELD: &str = "reference_index_online";

/// Read the persisted `reference_index_online` preference from `path`,
/// defaulting to `true` when the file or field is missing or malformed.
#[must_use]
pub fn load_from(path: &Path) -> bool {
    let Ok(fields) = read_preferences(path) else {
        return true;
    };
    fields
        .get(REFERENCE_INDEX_ONLINE_FIELD)
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// Read the persisted `reference_index_online` preference from this machine's
/// `preferences.json`.
#[must_use]
pub fn load() -> bool {
    preferences_path().is_none_or(|path| load_from(&path))
}

/// Persist `online` to `path`, keeping every other key in the file.
///
/// # Errors
///
/// Returns a message if an existing preferences file cannot be read/parsed or
/// if writing the updated file fails.
pub fn save_to(path: &Path, online: bool) -> Result<(), String> {
    let mut fields: Map<String, Value> = read_preferences(path)?;
    fields.insert(
        REFERENCE_INDEX_ONLINE_FIELD.to_string(),
        Value::Bool(online),
    );
    write_preferences(path, fields)
}

/// Persist `online` to this machine's `preferences.json`.
///
/// # Errors
///
/// Returns a message when no config directory can be resolved or when writing
/// `preferences.json` fails.
pub fn save(online: bool) -> Result<(), String> {
    let path = preferences_path()
        .ok_or_else(|| "could not resolve Brightfield's preferences directory".to_string())?;
    save_to(&path, online)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_online_when_absent_and_preserves_other_keys() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("preferences.json");
        assert!(load_from(&path), "missing file defaults to online");

        std::fs::write(&path, r#"{"appearance":"dark"}"#).expect("write");
        assert!(load_from(&path), "missing key defaults to online");

        save_to(&path, false).expect("save false");
        assert!(!load_from(&path));
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw.get("appearance").and_then(Value::as_str), Some("dark"));
        assert_eq!(
            raw.get(REFERENCE_INDEX_ONLINE_FIELD)
                .and_then(Value::as_bool),
            Some(false)
        );

        save_to(&path, true).expect("save true");
        assert!(load_from(&path));
    }
}
