//! The `brightfield-shell` binary becomes dovetail, under its variable.
//!
//! Dovetail's entry point parses the calling process's argv and returns an exit code, so it runs in
//! a child of this binary rather than on a thread of the window, whose argv is its own, the way
//! `arc` does.

use std::process::Command;

use brightfield_shell::discovery::DOVETAIL_ENV;

#[test]
fn the_binary_serves_as_dovetail_under_its_variable() {
    let out = Command::new(env!("CARGO_BIN_EXE_brightfield-shell"))
        .arg("--help")
        .env(DOVETAIL_ENV, "1")
        .output()
        .expect("the brightfield-shell binary starts");
    assert!(out.status.success(), "exit status: {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("dovetail — the modelling layer of meridian"),
        "stdout was: {stdout}"
    );
}

/// A dovetail child ends soon after the process that started it does, though the child is still in
/// the middle of its pass.
///
/// A shell stands in for the window. The child is held at the first file it reads, `--base`, a FIFO
/// this test opens for writing and never writes to: that open returns only once the child has the
/// file open, which is after its watchdog has started.
#[cfg(unix)]
#[test]
fn a_dovetail_child_ends_when_its_parent_has_gone() {
    use std::io::Read as _;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    let limit = Duration::from_secs(30);
    let dir = tempfile::tempdir().expect("a folder for the test");
    let fifo = dir.path().join("base.fifo");
    let made = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo failed: {made}");

    let mut parent = Command::new("/bin/sh")
        .args(["-c", r#""$@" & wait"#, "sh"])
        .arg(env!("CARGO_BIN_EXE_brightfield-shell"))
        .args(["model", "--pass", "sample", "--name", "held"])
        .arg("--db")
        .arg(dir.path().join("absent.duckdb"))
        .arg("--out")
        .arg(dir.path().join("out.yaml"))
        .arg("--base")
        .arg(&fifo)
        .env(DOVETAIL_ENV, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the shell starts");
    let mut stdout = parent.stdout.take().expect("the shell's stdout is piped");

    let (opened, held) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = opened.send(std::fs::OpenOptions::new().write(true).open(fifo));
    });
    let held = held.recv_timeout(limit);
    // The parent goes without a chance to stop its child, as a crash would have it.
    parent.kill().expect("the shell is killed");
    parent.wait().expect("the shell is reaped");
    let _held = held
        .expect("the child opened its base model")
        .expect("the FIFO opens for writing");

    // The child holds the shell's stdout too, so the pipe ends once both have gone.
    let (ended, end) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        let _ = ended.send(text);
    });
    assert!(
        end.recv_timeout(limit).is_ok(),
        "the child was still running {limit:?} after its parent had gone"
    );
}
