//! Screen-lock detection for `xtask` test steps on macOS.
//!
//! Window and GPU tests hang at 0% CPU while the Mac's screen is locked
//! (`CGSSessionScreenIsLocked = Yes`) and resume only after unlock, holding build slots
//! overnight. Checking `/usr/sbin/ioreg -n Root -d1` queries IOKit without contacting
//! WindowServer, so the check returns in milliseconds even while the screen is locked.

use std::time::Duration;

/// Restrictive test hook: `"1"` or `"true"` forces the check to report the screen as locked so
/// automated tests can exercise fail-fast paths without locking the host display. Unset or any
/// other value runs the real macOS probe.
pub const SCREEN_LOCKED_ENV: &str = "BRIGHTFIELD_TEST_SCREEN_LOCKED";

/// Marker substring carried by screen-lock refusal and watchdog errors so
/// `gate` and `nightly` can distinguish a locked-screen stop from a code
/// failure in `summary.json`.
pub const LOCKED_MARKER: &str = "CGSSessionScreenIsLocked = Yes";

#[cfg(target_os = "macos")]
const IOREG_PATH: &str = "/usr/sbin/ioreg";

#[cfg(target_os = "macos")]
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Parse `ioreg -n Root -d1` stdout and return whether any console session reports
/// `CGSSessionScreenIsLocked = Yes`.
pub fn parse_ioreg_locked(stdout: &str) -> bool {
    const KEY: &str = "\"CGSSessionScreenIsLocked\"";
    let mut rest = stdout;
    while let Some(pos) = rest.find(KEY) {
        rest = &rest[pos + KEY.len()..];
        let after_key = rest.trim_start_matches([' ', '\t']);
        let Some(after_eq) = after_key.strip_prefix('=') else {
            continue;
        };
        let after_eq = after_eq.trim_start_matches([' ', '\t']);
        let value_len = after_eq
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(after_eq.len());
        let value = &after_eq[..value_len];
        if value.eq_ignore_ascii_case("yes") || value.eq_ignore_ascii_case("true") || value == "1" {
            return true;
        }
    }
    false
}

/// Format the refusal emitted when a step cannot start because the screen is locked.
pub fn locked_message(step: &str) -> String {
    format!(
        "{step}: the Mac's screen is locked ({LOCKED_MARKER}); \
         window and GPU tests hang until the screen unlocks"
    )
}

/// True when a step failure reason indicates the step stopped because the
/// Mac's screen was locked.
pub fn reason_is_screen_locked(reason: &str) -> bool {
    reason.contains(LOCKED_MARKER)
}

fn env_forced_locked() -> bool {
    std::env::var_os(SCREEN_LOCKED_ENV).is_some_and(|raw| {
        let text = raw.to_string_lossy();
        let trimmed = text.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    })
}

/// Query macOS IOKit via `/usr/sbin/ioreg -n Root -d1` with a bounded timeout.
fn probe_locked() -> Result<bool, String> {
    if env_forced_locked() {
        return Ok(true);
    }
    #[cfg(target_os = "macos")]
    {
        let stdout = crate::gate::output_within(IOREG_PATH, &["-n", "Root", "-d1"], PROBE_TIMEOUT)?;
        Ok(parse_ioreg_locked(&stdout))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = Duration::ZERO;
        Ok(false)
    }
}

/// Evaluate `probe` and fail closed on a locked screen or a probe error.
pub fn check_with(step: &str, probe: impl FnOnce() -> Result<bool, String>) -> Result<(), String> {
    match probe() {
        Ok(false) => Ok(()),
        Ok(true) => Err(locked_message(step)),
        Err(detail) => Err(format!(
            "{step}: could not check whether the Mac's screen is locked: {detail}"
        )),
    }
}

/// Fail immediately if the Mac's screen is locked (or cannot be queried).
pub fn check_unlocked(step: &str) -> Result<(), String> {
    check_with(step, probe_locked)
}

/// Best-effort lock check for mid-run monitoring: returns `true` when the screen is confirmed
/// locked (or forced by [`SCREEN_LOCKED_ENV`]), and `false` otherwise so a transient probe
/// error does not spuriously kill a running test step whose wall-clock deadline still applies.
pub fn is_locked() -> bool {
    probe_locked().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ioreg_recognises_locked_and_unlocked_output() {
        assert!(!parse_ioreg_locked(
            r#""IOConsoleUsers" = ({"kCGSSessionOnConsoleKey"=Yes,"kCGSSessionUserNameKey"="alice"})"#
        ));
        assert!(!parse_ioreg_locked(
            r#""IOConsoleUsers" = ({"CGSSessionScreenIsLocked"=No})"#
        ));
        assert!(parse_ioreg_locked(
            r#""IOConsoleUsers" = ({"CGSSessionScreenIsLocked"=Yes})"#
        ));
        assert!(parse_ioreg_locked(
            r#""IOConsoleUsers" = ({"CGSSessionScreenIsLocked" = Yes})"#
        ));
        assert!(!parse_ioreg_locked(
            r#""IOConsoleUsers" = ({"CGSSessionScreenIsLocked"=Yesterday})"#
        ));
    }

    #[test]
    fn check_with_fails_closed_on_lock_or_probe_error() {
        assert_eq!(check_with("test-one-thread", || Ok(false)), Ok(()));

        let locked = check_with("test-one-thread", || Ok(true)).unwrap_err();
        assert!(locked.contains("test-one-thread"), "{locked}");
        assert!(
            locked.contains("CGSSessionScreenIsLocked = Yes"),
            "{locked}"
        );

        let failed =
            check_with("test-one-thread", || Err("ioreg timed out".to_owned())).unwrap_err();
        assert!(failed.contains("ioreg timed out"), "{failed}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn live_probe_succeeds_on_macos() {
        assert!(probe_locked().is_ok());
    }
}
