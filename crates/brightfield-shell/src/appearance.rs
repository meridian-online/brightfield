//! Appearance preference (`System`, `Light`, `Dark`), persistence in
//! `preferences.json`, and macOS system appearance detection.
//!
//! By default Brightfield follows the operating system's appearance
//! ([`Appearance::System`]). The user can override it in Preferences to stay in
//! [`Appearance::Light`] or [`Appearance::Dark`], or pass `--theme` on the
//! command line for a single launch.

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::design::Mode;
use crate::protocols_dir::{preferences_path, read_preferences, write_preferences};

/// JSON key in `preferences.json` storing the appearance preference.
pub const APPEARANCE_FIELD: &str = "appearance";

/// macOS user-defaults key set to `"Dark"` when Dark Mode is active.
pub const APPLE_INTERFACE_STYLE_KEY: &str = "AppleInterfaceStyle";

/// User-facing appearance choice shown in Preferences and accepted by `--theme`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Appearance {
    /// Follow the operating system's light or dark appearance.
    #[default]
    System,
    /// Stay in Light mode regardless of the operating system's appearance.
    Light,
    /// Stay in Dark mode regardless of the operating system's appearance.
    Dark,
}

impl Appearance {
    /// All options in the order shown in Preferences.
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    /// Canonical wire string stored in `preferences.json` and accepted by `--theme`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// Label shown in the Preferences segmented control.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    /// Index of this choice in [`Self::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::System => 0,
            Self::Light => 1,
            Self::Dark => 2,
        }
    }

    /// Choice at `index` in [`Self::ALL`], or `None` if out of range.
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::System),
            1 => Some(Self::Light),
            2 => Some(Self::Dark),
            _ => None,
        }
    }

    /// Parse a persisted or command-line appearance string (case-insensitive).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    /// Explicit appearance locking to `mode`.
    #[must_use]
    pub const fn from_mode(mode: Mode) -> Self {
        match mode {
            Mode::Light => Self::Light,
            Mode::Dark => Self::Dark,
        }
    }

    /// Resolve this preference against the host OS's reported `system` mode,
    /// defaulting to [`Mode::Light`] when no system theme is known.
    #[must_use]
    pub const fn resolve(self, system: Option<Mode>) -> Mode {
        match self {
            Self::Light => Mode::Light,
            Self::Dark => Mode::Dark,
            Self::System => match system {
                Some(mode) => mode,
                None => Mode::Light,
            },
        }
    }

    /// The native window theme sent via `ViewportCommand::SetTheme`.
    #[must_use]
    pub const fn viewport_theme(self) -> egui::SystemTheme {
        match self {
            Self::System => egui::SystemTheme::SystemDefault,
            Self::Light => egui::SystemTheme::Light,
            Self::Dark => egui::SystemTheme::Dark,
        }
    }
}

/// Convert an [`egui::Theme`] reported on frame input to a Meridian [`Mode`].
#[must_use]
pub const fn mode_from_egui_theme(theme: egui::Theme) -> Mode {
    match theme {
        egui::Theme::Light => Mode::Light,
        egui::Theme::Dark => Mode::Dark,
    }
}

/// Interpret macOS's `AppleInterfaceStyle` defaults value (`"Dark"` when Dark
/// Mode is active; absent or any other value when Light Mode is active).
#[must_use]
pub fn parse_apple_interface_style(value: Option<&str>) -> Mode {
    match value {
        Some(raw) if raw.trim().eq_ignore_ascii_case("dark") => Mode::Dark,
        _ => Mode::Light,
    }
}

/// Detect the host OS's current appearance before a window exists.
///
/// On macOS this reads `AppleInterfaceStyle` from `NSUserDefaults`, which
/// tracks Light, Dark, and Auto appearance (including per-app overrides).
/// Returns `None` on platforms without a pre-window system appearance reader,
/// where the window adopts the system theme once the event loop starts.
#[must_use]
pub fn system_mode() -> Option<Mode> {
    platform_system_mode()
}

#[cfg(target_os = "macos")]
fn platform_system_mode() -> Option<Mode> {
    use objc2_foundation::{ns_string, NSUserDefaults};

    let defaults = NSUserDefaults::standardUserDefaults();
    let value = defaults
        .stringForKey(ns_string!("AppleInterfaceStyle"))
        .map(|s| s.to_string());
    Some(parse_apple_interface_style(value.as_deref()))
}

#[cfg(not(target_os = "macos"))]
fn platform_system_mode() -> Option<Mode> {
    None
}

/// Read the persisted appearance preference from `path`, falling back to
/// [`Appearance::System`] if the file is missing, unreadable, or holds an
/// unknown value.
#[must_use]
pub fn load_from(path: &Path) -> Appearance {
    let Ok(fields) = read_preferences(path) else {
        return Appearance::System;
    };
    fields
        .get(APPEARANCE_FIELD)
        .and_then(Value::as_str)
        .and_then(Appearance::parse)
        .unwrap_or(Appearance::System)
}

/// Read the persisted appearance preference from this machine's
/// `preferences.json`.
#[must_use]
pub fn load() -> Appearance {
    preferences_path().map_or(Appearance::System, |path| load_from(&path))
}

/// Persist `appearance` to `path`, keeping every other key in the file.
///
/// Returns an error without overwriting if an existing file cannot be read or
/// parsed.
///
/// # Errors
/// Returns a message if reading an existing file or writing the updated file
/// fails.
pub fn save_to(path: &Path, appearance: Appearance) -> Result<(), String> {
    let mut fields = if path.exists() {
        read_preferences(path)?
    } else {
        Map::new()
    };
    fields.insert(
        APPEARANCE_FIELD.to_string(),
        Value::String(appearance.as_str().to_string()),
    );
    write_preferences(path, fields)
}

/// Persist `appearance` to this machine's `preferences.json`.
///
/// # Errors
/// Returns a message if no config directory exists or the file cannot be read
/// or written.
pub fn save(appearance: Appearance) -> Result<(), String> {
    let path = preferences_path()
        .ok_or_else(|| "This machine has no folder to keep Preferences in.".to_owned())?;
    save_to(&path, appearance)
}

/// How long a reading of the system's reduced-motion setting is kept before it is read again.
const REDUCE_MOTION_KEPT: Duration = Duration::from_secs(1);

/// A reading of a system setting, with when it was taken.
type Reading = Mutex<Option<(Instant, bool)>>;

/// The setting `kept` holds, read again with `read` when `kept` holds none or its reading is
/// `for_how_long` old at `now`. A setting the system cannot answer for (`read` gives `None`)
/// is `false`, and that answer is kept as any other is.
fn reading_kept(
    kept: &Reading,
    now: Instant,
    for_how_long: Duration,
    read: impl FnOnce() -> Option<bool>,
) -> bool {
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    match *kept {
        Some((at, value)) if now.saturating_duration_since(at) < for_how_long => return value,
        _ => {}
    }
    let value = read().unwrap_or(false);
    *kept = Some((now, value));
    value
}

/// Whether the person has asked the system for less motion, which stills the loading cue.
///
/// On macOS this is System Settings' Reduce motion, read from the shared workspace once a
/// second at most, since the cue asks on every frame it is drawn. No other platform's setting
/// is read, and those answer `false`.
#[must_use]
pub fn reduce_motion() -> bool {
    static KEPT: Reading = Mutex::new(None);
    reading_kept(
        &KEPT,
        Instant::now(),
        REDUCE_MOTION_KEPT,
        system_reduce_motion,
    )
}

/// The system's reduced-motion setting, or `None` where it cannot be read.
#[cfg(target_os = "macos")]
fn system_reduce_motion() -> Option<bool> {
    crate::mac_open::reduce_motion_setting()
}

/// The system's reduced-motion setting, which this platform is not asked for.
#[cfg(not(target_os = "macos"))]
const fn system_reduce_motion() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_read_once_while_its_reading_is_fresh() {
        let kept: Reading = Mutex::new(None);
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut reads = 0;
        assert!(reading_kept(&kept, start, second, || {
            reads += 1;
            Some(true)
        }));
        // Within the second the kept answer stands, though the system would now say otherwise.
        let soon = start + Duration::from_millis(999);
        assert!(reading_kept(&kept, soon, second, || {
            reads += 1;
            Some(false)
        }));
        assert_eq!(reads, 1, "a fresh reading was read again");
        // A second on, it is read again and the new answer is the one kept.
        let later = start + second;
        assert!(!reading_kept(&kept, later, second, || {
            reads += 1;
            Some(false)
        }));
        assert_eq!(reads, 2, "a reading a second old was not read again");
        assert!(!reading_kept(&kept, later, second, || Some(true)));
    }

    #[test]
    fn a_setting_the_system_cannot_answer_for_is_off_and_is_not_asked_again_at_once() {
        let kept: Reading = Mutex::new(None);
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut reads = 0;
        assert!(!reading_kept(&kept, start, second, || {
            reads += 1;
            None
        }));
        assert!(!reading_kept(&kept, start, second, || {
            reads += 1;
            None
        }));
        assert_eq!(
            reads, 1,
            "an unanswered setting was asked for twice in a second"
        );
    }

    #[test]
    fn reduced_motion_answers_without_a_window() {
        // Whatever this machine is set to, two readings within the second agree.
        assert_eq!(reduce_motion(), reduce_motion());
    }

    #[test]
    fn appearance_parses_and_round_trips() {
        for choice in Appearance::ALL {
            assert_eq!(Appearance::parse(choice.as_str()), Some(choice));
            assert_eq!(Appearance::from_index(choice.index()), Some(choice));
        }
        assert_eq!(Appearance::parse("DARK"), Some(Appearance::Dark));
        assert_eq!(Appearance::parse(" System "), Some(Appearance::System));
        assert_eq!(Appearance::parse("sepia"), None);
        assert_eq!(Appearance::from_index(3), None);
    }

    #[test]
    fn appearance_resolves_against_system_mode() {
        assert_eq!(Appearance::System.resolve(Some(Mode::Dark)), Mode::Dark);
        assert_eq!(Appearance::System.resolve(Some(Mode::Light)), Mode::Light);
        assert_eq!(Appearance::System.resolve(None), Mode::Light);
        assert_eq!(Appearance::Light.resolve(Some(Mode::Dark)), Mode::Light);
        assert_eq!(Appearance::Dark.resolve(Some(Mode::Light)), Mode::Dark);
    }

    #[test]
    fn apple_interface_style_parses_dark_and_light() {
        assert_eq!(parse_apple_interface_style(Some("Dark")), Mode::Dark);
        assert_eq!(parse_apple_interface_style(Some("dark")), Mode::Dark);
        assert_eq!(parse_apple_interface_style(None), Mode::Light);
        assert_eq!(parse_apple_interface_style(Some("")), Mode::Light);
        assert_eq!(parse_apple_interface_style(Some("Light")), Mode::Light);
    }

    #[test]
    fn save_to_and_load_from_preserve_other_preference_keys() {
        let dir = std::env::temp_dir().join(format!("bf-appearance-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("preferences.json");

        assert_eq!(load_from(&path), Appearance::System);

        std::fs::write(&path, r#"{"protocols_dir":"/tmp/protocols"}"#).expect("seed prefs");
        save_to(&path, Appearance::Dark).expect("save dark");
        assert_eq!(load_from(&path), Appearance::Dark);

        let raw = std::fs::read_to_string(&path).expect("read prefs");
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(parsed["protocols_dir"], "/tmp/protocols");
        assert_eq!(parsed["appearance"], "dark");

        save_to(&path, Appearance::System).expect("save system");
        assert_eq!(load_from(&path), Appearance::System);

        // Corrupt file falls back safely and is not clobbered on save.
        std::fs::write(&path, "{not valid json").expect("corrupt prefs");
        assert_eq!(load_from(&path), Appearance::System);
        assert!(save_to(&path, Appearance::Light).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).expect("corrupt preserved"),
            "{not valid json"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
