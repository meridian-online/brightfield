//! The Kata issues that flag main's state for Hugh: one open issue per label,
//! raised when its condition holds and cleared when it ends. The pull-request
//! gate and the nightly gate share this code, so both keep the same issue in
//! step.
//!
//! Nothing here stops a gate: a failed tracker call is printed and passed
//! over, since a flag is a note for Hugh and not part of any verdict.

use std::ffi::OsStr;

use serde_json::Value;

use crate::gate::output_of;

/// One kind of flag: the label that finds its one open issue, the title and
/// body an issue is opened with, the line `work.attention_msg` shows, and
/// whether a raise asks for a person. An alarm does; a report, whose findings
/// are fixed in batches, and a main that has only just gone red, which a
/// session fixes, open or comment on their issue and ask for no one.
#[derive(Debug)]
pub struct Flag {
    pub label: &'static str,
    pub title: &'static str,
    pub body: &'static str,
    pub attention: &'static str,
    pub asks_for_a_person: bool,
}

/// Main's nightly gate failed: main is red.
pub const MAIN_RED: Flag = Flag {
    label: "main-red",
    title: "main is red",
    body: "The nightly gate on the Mac Studio runs `cargo xtask ci` on main's newest commit and posts its verdict as the `nightly-gate` commit status. Its newest verdict is a failure, so main is red. The nightly and `cargo xtask gate`, which reads that status before each pull request's gate, each comment a red commit here once, and either closes this issue when the newest verdict is a success. A red main does not stop a pull request's gate, since the fix goes forward. The issue is a coding session's to fix on the first two red nights, and asks for a person from the third red night in a row.",
    attention: "main is red: the nightly gate failed",
    asks_for_a_person: false,
};

/// [`MAIN_RED`] once main has stayed red: the same issue, now asking for a
/// person.
pub const MAIN_STAYS_RED: Flag = Flag {
    attention: "main is still red: the nightly gate has failed three or more nights in a row",
    asks_for_a_person: true,
    ..MAIN_RED
};

/// How many nightlies in a row must be red before the `main-red` issue asks
/// for a person. Before that a session fixes it, with nothing to decide.
pub const RED_NIGHTS_BEFORE_ASKING: u32 = 3;

/// The flag to raise when main's last `nights` nightlies in a row were red.
pub fn main_red(nights: u32) -> &'static Flag {
    if nights >= RED_NIGHTS_BEFORE_ASKING {
        &MAIN_STAYS_RED
    } else {
        &MAIN_RED
    }
}

/// Main has gone too long without a nightly verdict.
pub const NIGHTLY_MISSING: Flag = Flag {
    label: "nightly-missing",
    title: "main's nightly gate has not given a verdict",
    body: "The nightly gate posts a `success` or `failure` `nightly-gate` status on main each night. Main has gone more than 36 hours without one, or the nightly stopped before its steps, so main's state is unknown. The nightly may not be scheduled, the machine may have been off, or the run may have stopped early; its log says which. `cargo xtask gate` raises this issue but never closes it: only the nightly's next verdict does.",
    attention: "main's nightly gate has not given a verdict",
    asks_for_a_person: true,
};

/// Main's nightly network alarm failed: a shipped start that reads the open
/// lake, the layer under it, the preview's loading of DuckDB extensions from
/// their repositories, the international address, Splink, forecast or
/// recommend step run for real, the published Mosaic examples' comparison, or the tests over the
/// pinned FineType bundle. A reader would see the first of these fail, so it
/// asks for a person, though a
/// host being down does not make main red. The nightly gate raises and
/// clears it; the pull-request gate does not read the network tests.
pub const NIGHTLY_NETWORK: Flag = Flag {
    label: "nightly-network",
    title: "main's nightly network tests failed",
    body: "The nightly gate runs the network alarm tests on main and posts their verdict as the `nightly-network` commit status. One of them failed: a shipped start that reads the open lake, DuckDB's reading of the lake under it, the preview's loading of DuckDB extensions from their repositories, the international address step run with its downloaded model, the Splink, forecast or recommend step run through uv, the published Mosaic examples compared with Mosaic, or the grid's tests over the pinned FineType bundle. The nightly's log names the one. A reader opening that start or running that step would see it fail, or the comparison or the bundle tests caught a regression. A host being down fails them too, so this does not make main red. The nightly closes this issue when they pass again.",
    attention: "main's nightly network tests failed",
    asks_for_a_person: true,
};

/// Main's nightly drift report found the published data has moved away from
/// what this repo holds: a committed copy no longer matches its source, or a
/// published table has left the size a chart was sized for. Nothing a reader
/// sees has failed, so it is a report: the issue is opened or commented on
/// and asks for no one, and its findings are fixed in a batch.
pub const NIGHTLY_DRIFT: Flag = Flag {
    label: "nightly-drift",
    title: "main's nightly drift report has findings",
    body: "The nightly runs the drift report on main and posts its verdict as the `nightly-drift` commit status. It compares what this repo holds with the published data: a committed copy against the source it was taken from, and a published table against the size a chart was built for. It found a difference. Nothing a reader opens has failed, so this is a report, not an alarm: it asks for no one and does not make main red, and its findings are fixed in a batch. The nightly closes this issue when the report is clean again.",
    attention: "main's nightly drift report has findings",
    asks_for_a_person: false,
};

/// The key a `MAIN_RED` raise for the commit `sha7` dedups on. The nightly
/// and the pull-request gate both raise with it, so a red commit gains one
/// comment whichever of them sees it first.
pub fn main_red_key(sha7: &str) -> String {
    format!("nightly gate failed on main at {sha7}")
}

fn say(message: &str) {
    eprintln!("cargo xtask: the issue tracker call failed, and the run carries on: {message}");
}

/// Run kata through `program` in brightfield's project, so a test can stand a
/// shim in for it.
fn kata_with(program: &OsStr, args: &[&str]) -> Result<String, String> {
    let mut all = args.to_vec();
    all.extend(["--project", "brightfield"]);
    output_of(program, &all)
}

/// The short id of the open issue labelled `label`, if there is one.
fn open_issue(program: &OsStr, label: &str) -> Result<Option<String>, String> {
    let json = kata_with(program, &["list", "--label", label, "--json"])?;
    let doc: Value =
        serde_json::from_str(&json).map_err(|e| format!("`kata list` is not JSON: {e}"))?;
    Ok(doc
        .pointer("/issues/0/short_id")
        .and_then(Value::as_str)
        .map(str::to_owned))
}

/// Raise `flag` with the real `kata`.
pub fn raise(flag: &Flag, key: &str, comment: &str) {
    raise_with(OsStr::new("kata"), flag, key, comment);
}

/// Clear `flag` with the real `kata`.
pub fn clear(flag: &Flag, sha: &str, note: &str) {
    clear_with(OsStr::new("kata"), flag, sha, note);
}

/// Find the open issue labelled `flag.label`, or open one, flag it for Hugh
/// when `flag.asks_for_a_person`, and add `comment` unless a comment on it already holds `key`. The key names
/// the sighting (a commit, a day) and the comment its details, which can change
/// from run to run (a wall time, a log path), so a sighting is commented once
/// however its details vary, as `the_same_key_with_new_details_comments_once`
/// checks. A comment that does not hold its key is posted after it, so the
/// next raise finds it.
pub fn raise_with(kata: &OsStr, flag: &Flag, key: &str, comment: &str) {
    let comment = if comment.contains(key) {
        comment.to_owned()
    } else {
        format!("{key}: {comment}")
    };
    if let Err(e) = try_raise(kata, flag, key, &comment) {
        say(&e);
    }
}

fn try_raise(kata: &OsStr, flag: &Flag, key: &str, comment: &str) -> Result<(), String> {
    let issue = match open_issue(kata, flag.label)? {
        Some(issue) => issue,
        None => {
            // `--force-new` past a closed look-alike is safe because this runs
            // under the backstop lock, after finding no open one.
            kata_with(
                kata,
                &[
                    "create",
                    flag.title,
                    "--body",
                    flag.body,
                    "--label",
                    flag.label,
                    "--force-new",
                    "--agent",
                ],
            )?;
            open_issue(kata, flag.label)?
                .ok_or_else(|| format!("`kata create` left no open {} issue", flag.label))?
        }
    };
    // An alarm is flagged on every raise, not only when it is opened, so an
    // issue Hugh set back to `ok` while its condition still holds asks for him
    // again. A flag that asks for no one sets neither key, as
    // `a_report_raise_asks_for_no_one` checks for a report.
    let metas: &[(&str, &str)] = if flag.asks_for_a_person {
        &[
            ("work.attention", "needs-human"),
            ("work.attention_msg", flag.attention),
        ]
    } else {
        &[]
    };
    for &(key, value) in metas {
        if let Err(e) = kata_with(kata, &["meta", "set", &issue, key, value, "--agent"]) {
            say(&e);
        }
    }
    let shown = kata_with(kata, &["show", &issue, "--json"])?;
    let noted = serde_json::from_str::<Value>(&shown)
        .ok()
        .and_then(|doc| doc.get("comments").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|c| c.get("body").and_then(Value::as_str))
        .any(|body| body.contains(key));
    if !noted {
        kata_with(kata, &["comment", &issue, "--body", comment, "--agent"])?;
    }
    Ok(())
}

/// Close the open issue labelled `flag.label`, if there is one, with `sha` as
/// its evidence: kata refuses a done close without evidence. `note` rides on
/// the close as its `--comment`, which kata posts only once the close
/// succeeds, so a refused close leaves no note to repeat on the next run.
pub fn clear_with(kata: &OsStr, flag: &Flag, sha: &str, note: &str) {
    let issue = match open_issue(kata, flag.label) {
        Ok(Some(issue)) => issue,
        Ok(None) => return,
        Err(e) => {
            say(&e);
            return;
        }
    };
    // kata wants a done close's message at least 40 characters long.
    let message = format!("The condition this issue flagged has cleared: {note}");
    let closed = kata_with(
        kata,
        &[
            "close",
            &issue,
            "--done",
            "--message",
            &message,
            "--commit",
            sha,
            "--comment",
            note,
            "--agent",
        ],
    );
    if let Err(e) = closed {
        say(&e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("flags-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A kata that logs its arguments to `calls` on each call, lists an open issue `flag1`
    /// once one has been created (or from the start, when `open`), shows the
    /// comments made on it so far, and refuses a done close without evidence,
    /// as the real one does.
    fn shim(dir: &Path, open: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let kata = dir.join("kata");
        if open {
            fs::write(dir.join("created"), "").unwrap();
        }
        let d = dir.display();
        fs::write(
            &kata,
            format!(
                r#"#!/bin/sh
echo "$*" >> '{d}/calls'
case "$1" in
  list) if [ -f '{d}/created' ]; then echo '{{"issues":[{{"short_id":"flag1"}}]}}'; else echo '{{"issues":[]}}'; fi ;;
  create) touch '{d}/created' ;;
  comment) printf '%s' "$4" > '{d}/comment' ;;
  show) if [ -f '{d}/comment' ]; then printf '{{"comments":[{{"body":"%s"}}]}}' "$(cat '{d}/comment')"; else echo '{{"comments":[]}}'; fi ;;
  close) case "$*" in *--commit*) ;; *) echo 'evidence required for reason=done' >&2; exit 3 ;; esac ;;
esac
"#
            ),
        )
        .unwrap();
        fs::set_permissions(&kata, fs::Permissions::from_mode(0o755)).unwrap();
        kata
    }

    fn calls(dir: &Path) -> Vec<String> {
        fs::read_to_string(dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn raise_opens_flags_and_comments_once() {
        let dir = scratch("raise");
        let kata = shim(&dir, false);
        let comment = "the nightly gate failed on main at abc1234: failed at clippy";
        raise_with(kata.as_os_str(), &MAIN_STAYS_RED, "abc1234", comment);
        let first = calls(&dir);
        let creates: Vec<_> = first.iter().filter(|c| c.starts_with("create ")).collect();
        assert_eq!(creates.len(), 1, "{first:?}");
        assert!(creates[0].contains("--label main-red"), "{first:?}");
        assert!(creates[0].contains("--force-new"), "{first:?}");
        let metas: Vec<_> = first
            .iter()
            .filter(|c| c.starts_with("meta set flag1 "))
            .collect();
        assert_eq!(metas.len(), 2, "{first:?}");
        assert!(metas[0].contains("work.attention needs-human"), "{first:?}");
        assert!(
            metas[1].contains("work.attention_msg main is still red: the nightly gate has failed"),
            "{first:?}"
        );
        let comments: Vec<_> = first.iter().filter(|c| c.starts_with("comment ")).collect();
        assert_eq!(comments.len(), 1, "{first:?}");
        assert!(comments[0].contains(comment), "{first:?}");

        // The shim now lists the issue and its comment: a second raise with
        // the same comment opens nothing and adds no comment.
        raise_with(kata.as_os_str(), &MAIN_STAYS_RED, "abc1234", comment);
        let second = &calls(&dir)[first.len()..];
        assert!(
            !second.iter().any(|c| c.starts_with("create ")),
            "{second:?}"
        );
        assert!(
            !second.iter().any(|c| c.starts_with("comment ")),
            "{second:?}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_report_raise_asks_for_no_one() {
        let dir = scratch("report");
        let kata = shim(&dir, false);
        let key = "drift found on main at abc1234";
        raise_with(
            kata.as_os_str(),
            &NIGHTLY_DRIFT,
            key,
            "the crosswalk shrank",
        );
        raise_with(
            kata.as_os_str(),
            &NIGHTLY_DRIFT,
            key,
            "the crosswalk shrank",
        );
        let lines = calls(&dir);
        let creates: Vec<_> = lines.iter().filter(|c| c.starts_with("create ")).collect();
        assert_eq!(creates.len(), 1, "{lines:?}");
        assert!(creates[0].contains("--label nightly-drift"), "{lines:?}");
        assert!(
            !creates[0].contains("--priority"),
            "a report is opened with no priority: {lines:?}"
        );
        assert!(
            !lines.iter().any(|c| c.starts_with("meta ")),
            "a report sets no attention: {lines:?}"
        );
        let comments: Vec<_> = lines.iter().filter(|c| c.starts_with("comment ")).collect();
        assert_eq!(comments.len(), 1, "{lines:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_same_key_with_new_details_comments_once() {
        let dir = scratch("key");
        let kata = shim(&dir, false);
        let key = "nightly gate failed on main at abc1234";
        raise_with(
            kata.as_os_str(),
            &MAIN_RED,
            key,
            "the nightly gate failed on main at abc1234: failed at clippy after 3 steps, 1m 00s; log a.log",
        );
        raise_with(
            kata.as_os_str(),
            &MAIN_RED,
            key,
            "the nightly gate failed on main at abc1234: failed at clippy after 3 steps, 2m 10s; log b.log",
        );
        let lines = calls(&dir);
        let comments: Vec<_> = lines.iter().filter(|c| c.starts_with("comment ")).collect();
        assert_eq!(comments.len(), 1, "{lines:?}");

        // A new commit is a new sighting.
        raise_with(
            kata.as_os_str(),
            &MAIN_RED,
            "nightly gate failed on main at def5678",
            "the nightly gate failed on main at def5678: failed at doc",
        );
        let lines = calls(&dir);
        let comments: Vec<_> = lines.iter().filter(|c| c.starts_with("comment ")).collect();
        assert_eq!(comments.len(), 2, "{lines:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_comment_without_its_key_is_posted_after_it() {
        let dir = scratch("prefix");
        let kata = shim(&dir, false);
        raise_with(
            kata.as_os_str(),
            &NIGHTLY_MISSING,
            "stopped on 20261118",
            "lock held",
        );
        let lines = calls(&dir);
        assert!(
            lines
                .iter()
                .any(|c| c.starts_with("comment ") && c.contains("stopped on 20261118: lock held")),
            "{lines:?}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clear_closes_with_the_commit_as_evidence() {
        let dir = scratch("clear");
        let kata = shim(&dir, true);
        clear_with(
            kata.as_os_str(),
            &MAIN_RED,
            "abc1234def",
            "main is green at abc1234",
        );
        let lines = calls(&dir);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("list --label main-red "), "{lines:?}");
        assert!(lines[1].starts_with("close flag1 --done"), "{lines:?}");
        assert!(lines[1].contains("--commit abc1234def"), "{lines:?}");
        assert!(
            lines[1].contains("--comment main is green at abc1234"),
            "{lines:?}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clear_with_nothing_open_calls_only_list() {
        let dir = scratch("clear-none");
        let kata = shim(&dir, false);
        clear_with(kata.as_os_str(), &NIGHTLY_NETWORK, "abc1234def", "passed");
        let lines = calls(&dir);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("list --label nightly-network "),
            "{lines:?}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
