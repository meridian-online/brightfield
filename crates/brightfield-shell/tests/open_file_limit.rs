//! Brightfield raises the limit on open files macOS starts an app with, and
//! the processes it starts have the raised one.

/// What a command line run by the app, as a `command:` step is, sees as its
/// soft limit when the app itself was started under `limit`.
#[cfg(unix)]
fn limit_of_a_child_started_under(limit: &str) -> u64 {
    let out = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            r#"ulimit -Sn "$1" && exec "$0" shell -c 'sh -c "ulimit -Sn"'"#,
            env!("CARGO_BIN_EXE_brightfield-shell"),
            limit,
        ])
        .env(brightfield_shell::run::RUNNER_ENV, "1")
        .output()
        .expect("the app starts");
    let said = String::from_utf8_lossy(&out.stdout);
    said.trim().parse().unwrap_or_else(|e| {
        panic!(
            "no limit in {said:?} ({e}): {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
#[cfg(unix)]
fn a_child_of_an_app_started_under_256_open_files_may_open_more() {
    assert!(limit_of_a_child_started_under("256") > 256);
}
