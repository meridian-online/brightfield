//! Fail-fast guard against running macOS window and GPU tests while the screen is locked.
//!
//! On macOS, window and GPU test binaries hang at 0% CPU while the console session's screen is
//! locked (`CGSSessionScreenIsLocked = Yes`) and resume only after unlock, holding build slots
//! for hours. Checking the IOKit registry (`/usr/sbin/ioreg -n Root -d1`) before opening a
//! headless window or GPU device avoids WindowServer IPC (so the check itself never blocks on
//! a locked screen) and turns an hours-long hang into an immediate failure.

#[cfg(target_os = "macos")]
use std::io;
#[cfg(target_os = "macos")]
use std::sync::{Mutex, PoisonError};
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

/// Environment variable used by automated tests to simulate a locked screen.
///
/// Strictly restrictive: `"1"` or `"true"` forces the guard to treat the screen as locked so
/// tests can verify fail-fast behaviour without locking the host display; unset or any other
/// value runs the normal platform probe and can never weaken a real lock check.
pub const SCREEN_LOCKED_ENV: &str = "BRIGHTFIELD_TEST_SCREEN_LOCKED";

/// Path to macOS's IOKit registry query tool. Using the absolute path keeps the check working
/// in tests that narrow `PATH`.
#[cfg(target_os = "macos")]
const IOREG_PATH: &str = "/usr/sbin/ioreg";

/// How long an unlocked probe result is reused within one process before re-probing.
///
/// Short enough to catch a screen lock that begins mid-run in a multi-test binary, and long
/// enough that a binary opening dozens of headless windows pays at most one ~10 ms `ioreg`
/// call every two seconds. Locked results are never cached.
#[cfg(target_os = "macos")]
const UNLOCKED_CACHE_TTL: Duration = Duration::from_secs(2);

#[cfg(target_os = "macos")]
static LAST_UNLOCKED: Mutex<Option<Instant>> = Mutex::new(None);

/// Why the screen-lock probe could not determine the lock state.
#[derive(Debug, PartialEq, Eq)]
pub enum ProbeError {
    /// Spawning the probe was denied by the OS (for example, inside the Mac App Store sandbox).
    PermissionDenied,
    /// Any other failure spawning or running the probe.
    Other(String),
}

/// Format the failure message emitted when a caller is blocked by a locked screen.
#[must_use]
pub fn locked_message(caller: &str) -> String {
    format!(
        "{caller}: the Mac's screen is locked (CGSSessionScreenIsLocked = Yes); \
         window and GPU rendering hang until the screen unlocks"
    )
}

/// Parse `ioreg -n Root -d1` stdout and return whether any console session reports
/// `CGSSessionScreenIsLocked = Yes`.
#[must_use]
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

/// Whether [`SCREEN_LOCKED_ENV`] forces the locked state for testing.
fn env_forced_locked() -> bool {
    std::env::var_os(SCREEN_LOCKED_ENV).is_some_and(|raw| {
        let text = raw.to_string_lossy();
        let trimmed = text.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    })
}

/// Evaluate the screen-lock guard against an injected probe, for unit tests.
///
/// Fails closed on [`ProbeError`] (`check_with_reports_locked_and_probe_errors`) unless
/// `allow_permission_denied` is true and the error is [`ProbeError::PermissionDenied`].
///
/// # Errors
///
/// Returns an error naming `caller` when the screen is locked or when the probe fails.
pub fn check_with(
    caller: &str,
    allow_permission_denied: bool,
    probe: impl FnOnce() -> Result<bool, ProbeError>,
) -> Result<(), String> {
    match probe() {
        Ok(false) => Ok(()),
        Ok(true) => Err(locked_message(caller)),
        Err(ProbeError::PermissionDenied) if allow_permission_denied => Ok(()),
        Err(ProbeError::PermissionDenied) => Err(format!(
            "{caller}: could not check whether the Mac's screen is locked: permission denied"
        )),
        Err(ProbeError::Other(detail)) => Err(format!(
            "{caller}: could not check whether the Mac's screen is locked: {detail}"
        )),
    }
}

/// Run `/usr/sbin/ioreg -n Root -d1` on macOS and return whether the screen is locked.
#[cfg(target_os = "macos")]
fn run_ioreg_probe() -> Result<bool, ProbeError> {
    let output = std::process::Command::new(IOREG_PATH)
        .args(["-n", "Root", "-d1"])
        .output()
        .map_err(|err| {
            if err.kind() == io::ErrorKind::PermissionDenied {
                ProbeError::PermissionDenied
            } else {
                ProbeError::Other(format!("failed to run `{IOREG_PATH} -n Root -d1`: {err}"))
            }
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(ProbeError::Other(if detail.is_empty() {
            format!("`{IOREG_PATH} -n Root -d1` exited with {}", output.status)
        } else {
            format!(
                "`{IOREG_PATH} -n Root -d1` exited with {}: {detail}",
                output.status
            )
        }));
    }
    Ok(parse_ioreg_locked(&String::from_utf8_lossy(&output.stdout)))
}

/// Probe whether the screen is locked, using a short TTL cache for unlocked results on macOS.
fn probe_screen_locked() -> Result<bool, ProbeError> {
    if env_forced_locked() {
        return Ok(true);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(at) = *LAST_UNLOCKED.lock().unwrap_or_else(PoisonError::into_inner) {
            if at.elapsed() < UNLOCKED_CACHE_TTL {
                return Ok(false);
            }
        }
        let locked = run_ioreg_probe()?;
        let mut guard = LAST_UNLOCKED.lock().unwrap_or_else(PoisonError::into_inner);
        if locked {
            *guard = None;
        } else {
            *guard = Some(Instant::now());
        }
        Ok(locked)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(false)
    }
}

/// Check that the Mac's screen is not locked, failing closed if the probe fails.
///
/// No-op on non-macOS hosts unless [`SCREEN_LOCKED_ENV`] is set.
///
/// # Errors
///
/// Returns an error when the screen is locked or the lock state cannot be read.
pub fn check_unlocked(caller: &str) -> Result<(), String> {
    check_with(caller, false, probe_screen_locked)
}

/// Check that the Mac's screen is not locked, allowing `PermissionDenied` when spawning `ioreg`
/// is blocked by the Mac App Store sandbox (for example, during in-app PNG/PDF exports).
///
/// # Errors
///
/// Returns an error when the screen is locked or the probe fails for a non-sandbox reason.
pub fn check_unlocked_allowing_sandbox(caller: &str) -> Result<(), String> {
    check_with(caller, true, probe_screen_locked)
}

/// Panic immediately if the Mac's screen is locked (or cannot be probed).
///
/// # Panics
///
/// Panics with [`locked_message`] when `CGSSessionScreenIsLocked = Yes`, or with the probe
/// error if the lock state cannot be read.
pub fn require_unlocked(caller: &str) {
    if let Err(message) = check_unlocked(caller) {
        panic!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ioreg_detects_locked_and_unlocked_sessions() {
        let unlocked = r#"
+-o Root  <class IORegistryEntry, id 0x100000100, retain 52>
    {
      "IOConsoleLocked" = No
      "IOConsoleUsers" = ({"kCGSSessionOnConsoleKey"=Yes,"kCGSSessionUserNameKey"="alice","kCGSSessionIDKey"=257})
    }
"#;
        assert!(!parse_ioreg_locked(unlocked));

        let explicitly_no = r#"
      "IOConsoleUsers" = ({"kCGSSessionOnConsoleKey"=Yes,"CGSSessionScreenIsLocked"=No})
"#;
        assert!(!parse_ioreg_locked(explicitly_no));

        let locked_compact = r#"
      "IOConsoleUsers" = ({"kCGSSessionOnConsoleKey"=Yes,"CGSSessionScreenIsLocked"=Yes,"kCGSSessionUserNameKey"="alice"})
"#;
        assert!(parse_ioreg_locked(locked_compact));

        let locked_spaced = r#"
      "IOConsoleUsers" = ({"CGSSessionScreenIsLocked" = Yes})
"#;
        assert!(parse_ioreg_locked(locked_spaced));

        let prefix_trap = r#"
      "IOConsoleUsers" = ({"CGSSessionScreenIsLocked"=Yesterday})
"#;
        assert!(!parse_ioreg_locked(prefix_trap));

        let second_user_locked = r#"
      "IOConsoleUsers" = ({"CGSSessionScreenIsLocked"=No},{"CGSSessionScreenIsLocked"=Yes})
"#;
        assert!(parse_ioreg_locked(second_user_locked));
    }

    #[test]
    fn check_with_reports_locked_and_probe_errors() {
        assert_eq!(check_with("test_caller", false, || Ok(false)), Ok(()));

        let locked = check_with("test_caller", false, || Ok(true)).unwrap_err();
        assert!(locked.contains("test_caller"), "{locked}");
        assert!(
            locked.contains("CGSSessionScreenIsLocked = Yes"),
            "{locked}"
        );

        let denied =
            check_with("test_caller", false, || Err(ProbeError::PermissionDenied)).unwrap_err();
        assert!(denied.contains("permission denied"), "{denied}");

        assert_eq!(
            check_with("test_caller", true, || Err(ProbeError::PermissionDenied)),
            Ok(())
        );

        let failed = check_with("test_caller", true, || {
            Err(ProbeError::Other("ioreg exited with 1".to_owned()))
        })
        .unwrap_err();
        assert!(failed.contains("ioreg exited with 1"), "{failed}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn live_ioreg_probe_runs_on_macos() {
        let result = run_ioreg_probe();
        assert!(
            result.is_ok(),
            "expected live /usr/sbin/ioreg probe to succeed on macOS: {result:?}"
        );
    }
}
