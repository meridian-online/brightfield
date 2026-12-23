//! Tests of `scripts/run-test-binary.sh`, the runner `.cargo/config.toml`
//! gives cargo, over a stand-in for a test binary: a shell script in a `deps`
//! folder, where cargo keeps test binaries.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

/// A folder standing in for the system's temporary folder, removed on drop.
struct System(PathBuf);

impl System {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("xtask-runner-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("tmp")).unwrap();
        Self(dir)
    }

    fn tmp(&self) -> PathBuf {
        self.0.join("tmp")
    }

    /// The runner, set to start a script of `body` at `<folder>/<name>`.
    fn runner(&self, at: &str, body: &str) -> Command {
        let binary = self.0.join(at);
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&binary, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = Command::new(root().join("scripts/run-test-binary.sh"));
        command.arg(binary).env("TMPDIR", self.tmp());
        command
    }

    /// The test runs' folders now in the temporary folder.
    fn runs(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in fs::read_dir(self.tmp()).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(name.starts_with("brightfield-runs-"), "left {name}");
            found.extend(
                fs::read_dir(entry.path())
                    .unwrap()
                    .map(|e| e.unwrap().path()),
            );
        }
        found
    }

    /// Wait until `count` runs' folders each hold the stand-in's `scratch`.
    fn wait_for_scratch(&self, count: usize) -> Vec<PathBuf> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let runs = self.runs();
            if runs.iter().filter(|r| r.join("scratch").is_dir()).count() == count {
                return runs;
            }
            assert!(Instant::now() < deadline, "no scratch folder: {runs:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for System {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Signal the process group `child` leads, as cargo-nextest does to end a
/// test, and return how `child` ended.
fn signal_group(mut child: Child, signal: &str) -> std::process::ExitStatus {
    let sent = Command::new("kill")
        .args([signal, "--", &format!("-{}", child.id())])
        .status()
        .unwrap();
    assert!(sent.success());
    child.wait().unwrap()
}

const SLEEPS: &str = "mkdir \"$TMPDIR/scratch\"; exec sleep 60";

#[test]
fn a_test_that_passes_or_fails_leaves_nothing_and_keeps_its_exit_code() {
    let system = System::new("ends");
    for code in [0, 101] {
        let body = format!("mkdir \"$TMPDIR/bf-scenes-$$\" && echo \"$TMPDIR $1\"; exit {code}");
        let out = system.runner("deps/t", &body).arg("a b").output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        let said = String::from_utf8(out.stdout).unwrap();
        assert!(said.contains("/brightfield-runs-"), "{said}");
        assert!(said.ends_with(" a b\n"), "{said}");
        assert_eq!(system.runs(), Vec::<PathBuf>::new());
    }
}

#[test]
fn a_folder_the_test_made_unreadable_is_removed() {
    let system = System::new("unreadable");
    let body = "mkdir -p \"$TMPDIR/shut/in\" && chmod 000 \"$TMPDIR/shut\"";
    assert!(system.runner("deps/t", body).status().unwrap().success());
    assert_eq!(system.runs(), Vec::<PathBuf>::new());
}

#[test]
fn a_test_that_crashes_leaves_nothing_and_is_reported_as_its_signal() {
    let system = System::new("crash");
    let body = "mkdir \"$TMPDIR/scratch\"; kill -SEGV $$";
    let status = system.runner("deps/t", body).status().unwrap();
    assert_eq!(status.signal(), Some(11), "{status:?}");
    assert_eq!(system.runs(), Vec::<PathBuf>::new());
}

#[test]
fn a_test_stopped_by_its_run_leaves_nothing() {
    let system = System::new("stopped");
    let child = system
        .runner("deps/t", SLEEPS)
        .process_group(0)
        .spawn()
        .unwrap();
    system.wait_for_scratch(1);
    let status = signal_group(child, "-TERM");
    assert_eq!(status.signal(), Some(15), "{status:?}");
    assert_eq!(system.runs(), Vec::<PathBuf>::new());
}

#[test]
fn a_killed_test_is_swept_by_the_next_and_a_running_one_is_not() {
    let system = System::new("killed");
    let killed = system
        .runner("deps/t", SLEEPS)
        .process_group(0)
        .spawn()
        .unwrap();
    let killed_run = system.wait_for_scratch(1);
    let running = system
        .runner("deps/t", SLEEPS)
        .process_group(0)
        .spawn()
        .unwrap();
    let both = system.wait_for_scratch(2);
    signal_group(killed, "-KILL");
    assert_eq!(system.runs().len(), 2, "a killed run cannot tidy up");

    let next = system.runner("deps/next", "exit 0").status().unwrap();
    let left = system.runs();
    signal_group(running, "-KILL");
    assert!(next.success());
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(both.contains(&left[0]) && !killed_run.contains(&left[0]));
}

/// Another user could put a link at the runs' folder where all users share the
/// temporary folder, so one is refused and what it points to is kept.
#[test]
fn a_link_in_place_of_the_runs_folder_is_refused() {
    let system = System::new("link");
    assert!(system
        .runner("deps/t", "exit 0")
        .status()
        .unwrap()
        .success());
    let runs = fs::read_dir(system.tmp()).unwrap().next().unwrap().unwrap();
    fs::remove_dir(runs.path()).unwrap();
    let elsewhere = system.0.join("elsewhere");
    let mut ended = Command::new("true").spawn().unwrap();
    let kept = elsewhere.join(format!("{}-kept", ended.id()));
    ended.wait().unwrap();
    fs::create_dir_all(&kept).unwrap();
    std::os::unix::fs::symlink(&elsewhere, runs.path()).unwrap();

    let out = system.runner("deps/t", "echo ran").output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(kept.is_dir());
}

#[test]
fn only_a_test_binary_outside_xtask_is_given_a_folder() {
    let system = System::new("others");
    let says = "echo \"$TMPDIR\"";
    let app = system.runner("app", says).output().unwrap();
    assert_eq!(
        String::from_utf8(app.stdout).unwrap().trim_end(),
        system.tmp().to_str().unwrap()
    );

    let xtask_run = system.0.join("brightfield-tests-1-0");
    let step = system
        .runner("deps/t", says)
        .env("TMPDIR", &xtask_run)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(step.stdout).unwrap().trim_end(),
        xtask_run.to_str().unwrap()
    );
}

/// The library path a script is started without on macOS, from
/// cargo-nextest's copy or from where the binary is.
#[cfg(target_os = "macos")]
#[test]
fn a_test_is_given_back_the_library_path() {
    let system = System::new("dyld");
    // `/usr/bin/env`, like `/bin/sh`, starts without DYLD_*, so the stand-in's
    // shell cannot say what it was given; the trace of the runner can.
    let traced = |command: &mut Command| {
        let runner = root().join("scripts/run-test-binary.sh");
        let args: Vec<_> = command.get_args().map(ToOwned::to_owned).collect();
        let out = Command::new("/bin/sh")
            .arg("-x")
            .arg(runner)
            .args(args)
            .env("TMPDIR", system.tmp())
            .env_remove("BRIGHTFIELD_DUCKDB_MANAGED_DIR")
            .env_remove("NEXTEST_DYLD_FALLBACK_LIBRARY_PATH")
            .envs(command.get_envs().filter_map(|(k, v)| Some((k, v?))))
            .output()
            .unwrap();
        String::from_utf8(out.stderr).unwrap()
    };
    let mut nextest = system.runner("target/debug/deps/t", "exit 0");
    nextest.env("NEXTEST_DYLD_FALLBACK_LIBRARY_PATH", "/from/nextest");
    let said = traced(&mut nextest);
    assert!(
        said.contains("DYLD_FALLBACK_LIBRARY_PATH=/from/nextest\n"),
        "{said}"
    );

    let said = traced(&mut system.runner("target/debug/deps/t", "exit 0"));
    let target = system.0.join("target");
    let target = target.display();
    let repository = root().display();
    let expected = format!(
        "DYLD_FALLBACK_LIBRARY_PATH={target}/debug/deps:{target}/debug:{repository}/target/duckdb-managed/lib:"
    );
    assert!(said.contains(&expected), "{said}");
}

/// cargo reads the runner from the repository's config and starts test
/// binaries through it: a package of one test, holding copies of both files,
/// leaves nothing in the temporary folder.
#[test]
fn plain_cargo_test_starts_a_test_through_the_runner() {
    let system = System::new("cargo");
    let package = system.0.join("package");
    for folder in [".cargo", "scripts", "src"] {
        fs::create_dir_all(package.join(folder)).unwrap();
    }
    for file in [".cargo/config.toml", "scripts/run-test-binary.sh"] {
        fs::copy(root().join(file), package.join(file)).unwrap();
    }
    fs::write(
        package.join("Cargo.toml"),
        "[package]\nname = \"leaves\"\nedition = \"2021\"\n[lib]\ndoctest = false\n[workspace]\n",
    )
    .unwrap();
    fs::write(
        package.join("src/lib.rs"),
        "#[test]\nfn leaves() {\n    let dir = std::env::temp_dir().join(\"scratch\");\n    \
         std::fs::create_dir(&dir).unwrap();\n    println!(\"made {}\", dir.display());\n}\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO"))
        .args(["test", "--offline", "--", "--nocapture"])
        .current_dir(&package)
        .env("CARGO_TARGET_DIR", package.join("target"))
        .env("TMPDIR", system.tmp())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(
        said.contains("made ") && said.contains("/brightfield-runs-"),
        "{said}"
    );
    assert_eq!(system.runs(), Vec::<PathBuf>::new());
}
