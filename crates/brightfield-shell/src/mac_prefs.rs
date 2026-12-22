//! macOS platform readers for telemetry managed preferences, system region, and
//! major OS version.
//!
//! Reads the `DisableTelemetry` managed preference through `NSUserDefaults`
//! (`objectIsForcedForKey`) so an organisation can keep telemetry off via a
//! configuration profile, reads the Mac's region setting through
//! `NSLocale::currentLocale` (standing in for country when GeoIP is off), and
//! reads the macOS major version through `NSProcessInfo::processInfo`.

/// macOS managed preference key (boolean `true` keeps usage sending off).
pub const MANAGED_DISABLE_TELEMETRY_KEY: &str = "DisableTelemetry";

/// macOS AppKit user-default key that tells `NSPersistentUIRestorer` to skip
/// saved-state window restoration and its "quit unexpectedly while reopening
/// windows" modal alert.
pub const APPLE_PERSISTENCE_IGNORE_STATE_KEY: &str = "ApplePersistenceIgnoreState";

/// Disable macOS AppKit's saved-state window restoration for this process in
/// the volatile `NSArgumentDomain` (in memory, leaving on-disk preferences
/// untouched; verified by `ignore_saved_application_state_sets_volatile_user_default`).
///
/// Brightfield restores its own window geometry and document from
/// `workspace-layout.json` rather than AppKit's `NSPersistentUI`, so letting
/// AppKit consult its crash-history counter after an unexpected termination
/// risks blocking a subsequent launch on the modal "quit unexpectedly while
/// reopening windows" alert (`promptToIgnorePersistentStateWithCrashHistory:`).
/// Calling this before `NSApplication` starts suppresses that alert on both
/// scripted (`--exit-after-first-frame`, `--shot-after`) and interactive
/// launches.
#[cfg(target_os = "macos")]
pub fn ignore_saved_application_state() {
    crate::mac_open::ignore_saved_application_state(APPLE_PERSISTENCE_IGNORE_STATE_KEY);
}

/// No-op on non-macOS targets, which have no AppKit `NSPersistentUIRestorer`.
#[cfg(not(target_os = "macos"))]
pub fn ignore_saved_application_state() {}

/// Environment override used in automated tests (`"1"` / `"true"` forces
/// managed-off; `"0"` / `"false"` forces not managed-off).
pub const MANAGED_OFF_ENV: &str = "BRIGHTFIELD_TELEMETRY_MANAGED_OFF";

/// Whether a managed preference (or a restrictive test override) requires
/// telemetry to stay off. The environment variable can only add a restriction
/// (`1` / `true`); it cannot weaken a macOS managed profile.
pub fn managed_telemetry_disabled() -> bool {
    if let Ok(val) = std::env::var(MANAGED_OFF_ENV) {
        let trimmed = val.trim();
        if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
            return true;
        }
    }
    platform_managed_disabled()
}

#[cfg(target_os = "macos")]
fn platform_managed_disabled() -> bool {
    use objc2_foundation::{NSString, NSUserDefaults};

    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(MANAGED_DISABLE_TELEMETRY_KEY);
    defaults.objectIsForcedForKey(&key) && defaults.boolForKey(&key)
}

#[cfg(not(target_os = "macos"))]
fn platform_managed_disabled() -> bool {
    false
}

/// The Mac's two-letter ISO region code (for example `"AU"` or `"US"`), read
/// from the system locale setting with a POSIX locale-env fallback.
pub fn system_region() -> Option<String> {
    if let Some(code) = platform_system_region() {
        return Some(code);
    }
    for var in ["LC_ALL", "LC_CTYPE", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            if let Some(code) = parse_region_from_locale(&val) {
                return Some(code);
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn platform_system_region() -> Option<String> {
    use objc2_foundation::NSLocale;

    let locale = NSLocale::currentLocale();
    parse_region_from_locale(&locale.localeIdentifier().to_string())
}

#[cfg(not(target_os = "macos"))]
fn platform_system_region() -> Option<String> {
    None
}

/// The host OS major version string (for example `"15"` on macOS 15.4.1), read
/// without spawning a subprocess.
pub fn system_os_major_version() -> Option<String> {
    platform_os_major_version()
}

#[cfg(target_os = "macos")]
fn platform_os_major_version() -> Option<String> {
    use objc2_foundation::NSProcessInfo;

    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    (version.majorVersion > 0).then(|| version.majorVersion.to_string())
}

#[cfg(not(target_os = "macos"))]
fn platform_os_major_version() -> Option<String> {
    None
}

fn normalize_region_code(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 2 && trimmed.bytes().all(|b| b.is_ascii_alphabetic()) {
        Some(trimmed.to_ascii_uppercase())
    } else {
        None
    }
}

/// Extract a two-letter region subtag from a locale string such as `en_AU.UTF-8`,
/// `en-GB`, or `fr_CA@euro`.
pub(crate) fn parse_region_from_locale(locale: &str) -> Option<String> {
    let core = locale.split(['.', '@']).next()?.trim();
    let mut parts = core.split(['_', '-']);
    let _lang = parts.next()?;
    for part in parts {
        if let Some(code) = normalize_region_code(part) {
            return Some(code);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_two_letter_region_codes_from_locale_strings() {
        assert_eq!(
            parse_region_from_locale("en_AU.UTF-8").as_deref(),
            Some("AU")
        );
        assert_eq!(parse_region_from_locale("en-gb").as_deref(), Some("GB"));
        assert_eq!(
            parse_region_from_locale("fr_CA@euro").as_deref(),
            Some("CA")
        );
        assert_eq!(
            parse_region_from_locale("zh_Hans_SG").as_deref(),
            Some("SG")
        );
        assert_eq!(parse_region_from_locale("C"), None);
        assert_eq!(parse_region_from_locale("POSIX"), None);
        assert_eq!(parse_region_from_locale("en"), None);
        assert_eq!(parse_region_from_locale("en_123"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ignore_saved_application_state_sets_volatile_user_default() {
        use objc2_foundation::{NSString, NSUserDefaults};

        ignore_saved_application_state();
        let defaults = NSUserDefaults::standardUserDefaults();
        let key = NSString::from_str(APPLE_PERSISTENCE_IGNORE_STATE_KEY);
        assert!(
            defaults.boolForKey(&key),
            "ApplePersistenceIgnoreState must be true in NSUserDefaults after opt-out"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn system_os_major_version_returns_numeric_major_version() {
        let major = system_os_major_version().expect("macOS reports a major OS version");
        assert!(
            !major.is_empty() && major.bytes().all(|b| b.is_ascii_digit()),
            "expected digits-only major OS version, got {major:?}"
        );
    }
}
