//! Refusing the Intel (`x86_64`) macOS build when it runs under Rosetta on Apple Silicon.
//!
//! On Apple Silicon, DuckDB's `x86_64` CLI prints a two-line Rosetta warning banner on stdout
//! before `--version` and before query output, which breaks `arc`'s reading of its output and
//! stops Protocol runs. Even without that banner, running Brightfield under Rosetta degrades
//! query performance and loses native Apple Silicon extensions when the Apple Silicon image is
//! one download away.
//!
//! [`refuse_if_translated`] runs at launch before any window, layout file, or child runner
//! starts. On an `x86_64` macOS build where `sysctl.proc_translated` reports `1`, it prints a
//! plain refusal pointing to the Apple Silicon download, shows a native macOS alert when
//! launched interactively from an `.app` bundle outside a terminal or SSH session, and exits
//! with status `1`. `--version` and `--help` still answer normally.

use std::ffi::OsStr;
use std::io::IsTerminal;
use std::path::Path;

/// Environment override used in automated tests (`"1"` or `"true"` forces the Rosetta refusal).
///
/// This variable can only trigger the refusal; it never disables real Rosetta detection.
pub const SIMULATE_ROSETTA_ENV: &str = "BRIGHTFIELD_SIMULATE_ROSETTA";

/// Title of the native alert shown when an Intel `.app` bundle is opened under Rosetta.
pub const DIALOG_TITLE: &str = "Brightfield needs the Apple Silicon build";

/// Label of the default button on the native alert, which opens the download page.
const DOWNLOAD_BUTTON: &str = "Download";

/// Label of the dismiss button on the native alert.
const QUIT_BUTTON: &str = "Quit";

/// The plain refusal message shown on stderr and in the native alert.
#[must_use]
pub fn refusal_message() -> String {
    format!(
        "This is the Intel build of Brightfield running under Rosetta on Apple Silicon. \
         Download the Apple Silicon version from {} instead.",
        crate::edition::full_edition_url()
    )
}

/// Pure decision: whether this build is an Intel macOS binary running under Rosetta.
#[must_use]
pub const fn is_intel_build_under_rosetta(is_macos_x86_64: bool, proc_translated: bool) -> bool {
    is_macos_x86_64 && proc_translated
}

/// Whether `exe` sits inside a macOS `.app` bundle (`<Name>.app/Contents/MacOS/<binary>`).
#[must_use]
pub fn is_app_bundle_executable(exe: &Path) -> bool {
    let Some(macos_dir) = exe.parent() else {
        return false;
    };
    if macos_dir.file_name() != Some(OsStr::new("MacOS")) {
        return false;
    }
    let Some(contents_dir) = macos_dir.parent() else {
        return false;
    };
    if contents_dir.file_name() != Some(OsStr::new("Contents")) {
        return false;
    }
    contents_dir
        .parent()
        .and_then(Path::file_name)
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.ends_with(".app"))
}

/// Whether a Rosetta refusal should present a native modal alert in addition to writing to stderr.
///
/// Only an interactive launch of a macOS `.app` bundle with no attached terminal and no SSH
/// session raises a dialog (for example Finder, Dock, Spotlight, or `open Brightfield.app`).
/// Terminal invocations, SSH sessions, unattended `--shot-after` runs, helper child modes, and
/// test binaries print to stderr and exit without blocking on a modal alert.
#[must_use]
pub const fn should_show_dialog(
    interactive: bool,
    stderr_is_terminal: bool,
    in_ssh: bool,
    in_app_bundle: bool,
) -> bool {
    interactive && !stderr_is_terminal && !in_ssh && in_app_bundle
}

fn parse_simulate_env(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
}

fn simulated_by_env() -> bool {
    std::env::var(SIMULATE_ROSETTA_ENV)
        .ok()
        .is_some_and(|value| parse_simulate_env(&value))
}

fn in_ssh_session() -> bool {
    ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .iter()
        .any(|var| std::env::var_os(var).is_some_and(|v| !v.is_empty()))
}

#[cfg(target_os = "macos")]
fn platform_proc_translated() -> bool {
    crate::mac_open::proc_translated()
}

#[cfg(not(target_os = "macos"))]
fn platform_proc_translated() -> bool {
    false
}

/// Whether this process must refuse launch as an Intel macOS build running under Rosetta.
#[must_use]
pub fn is_translated_intel_build() -> bool {
    if simulated_by_env() {
        return true;
    }
    is_intel_build_under_rosetta(
        cfg!(all(target_os = "macos", target_arch = "x86_64")),
        platform_proc_translated(),
    )
}

#[cfg(target_os = "macos")]
fn show_refusal_dialog(message: &str) {
    use rfd::MessageDialogResult as Answer;

    let answer = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(DIALOG_TITLE)
        .set_description(message)
        .set_buttons(rfd::MessageButtons::OkCancelCustom(
            DOWNLOAD_BUTTON.to_owned(),
            QUIT_BUTTON.to_owned(),
        ))
        .show();

    let open_download = match answer {
        Answer::Ok => true,
        Answer::Custom(label) if label == DOWNLOAD_BUTTON => true,
        _ => false,
    };
    if open_download {
        let _ = std::process::Command::new("/usr/bin/open")
            .arg(crate::edition::full_edition_url())
            .spawn();
    }
}

#[cfg(not(target_os = "macos"))]
fn show_refusal_dialog(_message: &str) {}

/// Refuse to continue when this is the Intel macOS build running under Rosetta.
///
/// Writes [`refusal_message`] to stderr, raises a native macOS alert when `interactive` is true
/// and [`should_show_dialog`] holds, and terminates the process with exit code `1`. Does nothing
/// on native builds.
pub fn refuse_if_translated(interactive: bool) {
    if !is_translated_intel_build() {
        return;
    }
    let message = refusal_message();
    eprintln!("{message}");

    let in_app_bundle = std::env::current_exe()
        .ok()
        .is_some_and(|exe| is_app_bundle_executable(&exe));
    if should_show_dialog(
        interactive,
        std::io::stderr().is_terminal(),
        in_ssh_session(),
        in_app_bundle,
    ) {
        show_refusal_dialog(&message);
    }

    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn refuses_only_x86_64_macos_build_when_proc_translated_is_true() {
        assert!(is_intel_build_under_rosetta(true, true));
        assert!(!is_intel_build_under_rosetta(true, false));
        assert!(!is_intel_build_under_rosetta(false, true));
        assert!(!is_intel_build_under_rosetta(false, false));
    }

    #[test]
    fn identifies_macos_app_bundle_executables_only() {
        assert!(is_app_bundle_executable(&PathBuf::from(
            "/Applications/Brightfield.app/Contents/MacOS/brightfield"
        )));
        assert!(is_app_bundle_executable(&PathBuf::from(
            "/Users/someone/Downloads/Brightfield.app/Contents/MacOS/brightfield-shell"
        )));
        assert!(!is_app_bundle_executable(&PathBuf::from(
            "/Applications/Brightfield.app/Contents/Helpers/brightfield-helper"
        )));
        assert!(!is_app_bundle_executable(&PathBuf::from(
            "/usr/local/bin/brightfield"
        )));
        assert!(!is_app_bundle_executable(&PathBuf::from(
            "/tmp/target/debug/brightfield-shell"
        )));
        assert!(!is_app_bundle_executable(&PathBuf::from("/")));
    }

    #[test]
    fn dialog_is_shown_only_for_interactive_non_terminal_non_ssh_app_launches() {
        assert!(should_show_dialog(true, false, false, true));
        assert!(!should_show_dialog(false, false, false, true));
        assert!(!should_show_dialog(true, true, false, true));
        assert!(!should_show_dialog(true, false, true, true));
        assert!(!should_show_dialog(true, false, false, false));
    }

    #[test]
    fn refusal_message_directs_the_user_to_the_apple_silicon_download() {
        let message = refusal_message();
        assert!(
            message.contains("Intel") && message.contains("Rosetta"),
            "refusal should explain why it stopped: {message}"
        );
        assert!(
            message.contains("Apple Silicon"),
            "refusal should name the Apple Silicon image: {message}"
        );
        assert!(
            message.contains(crate::edition::full_edition_url()),
            "refusal should name the download URL: {message}"
        );
    }

    #[test]
    fn simulate_env_parser_accepts_only_explicit_truthy_values() {
        assert!(parse_simulate_env("1"));
        assert!(parse_simulate_env(" 1 "));
        assert!(parse_simulate_env("true"));
        assert!(parse_simulate_env("TRUE"));
        assert!(!parse_simulate_env("0"));
        assert!(!parse_simulate_env("false"));
        assert!(!parse_simulate_env(""));
    }
}
