//! In the managed edition Brightfield links the DuckDB library
//! `scripts/build-duckdb.sh` builds, by its install name
//! `@rpath/libduckdb.dylib`, and the Mac App Store bundle carries it in
//! `Contents/Frameworks/`. So the managed edition's binaries carry the rpath
//! `@executable_path/../Frameworks`, which from `Contents/MacOS/` is that
//! folder, and its test binaries an rpath to the built library's directory
//! (`DEP_DUCKDB_LIB_DIR`, from the vendored libduckdb-sys), for a test that
//! runs one under `sandbox-exec`, which strips Cargo's library path. A build
//! path never goes into a binary that ships. The full edition links DuckDB
//! statically, and this adds nothing to it.

fn main() {
    emit_git_commit();
    println!("cargo:rerun-if-env-changed=DEP_DUCKDB_LIB_DIR");
    if std::env::var_os("CARGO_FEATURE_MANAGED_DUCKDB").is_none() {
        return;
    }
    println!("cargo:rustc-link-arg-bins=-Wl,-rpath,@executable_path/../Frameworks");
    let lib_dir = std::env::var("DEP_DUCKDB_LIB_DIR")
        .expect("the managed edition's libduckdb-sys reports the library's directory");
    println!("cargo:rustc-link-arg-tests=-Wl,-rpath,{lib_dir}");
}

fn emit_git_commit() {
    println!("cargo:rerun-if-env-changed=BRIGHTFIELD_GIT_COMMIT");
    if let Ok(explicit) = std::env::var("BRIGHTFIELD_GIT_COMMIT") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            println!("cargo:rustc-env=BRIGHTFIELD_GIT_COMMIT={trimmed}");
            return;
        }
    }
    // Only stamp the git HEAD in release builds (which package `.app` bundles and run
    // bare-metal benchmarks); watching git refs in debug builds would force a full
    // recompile of `brightfield-shell` and its test suites on every `git commit`.
    if std::env::var("PROFILE").as_deref() != Ok("release") {
        println!("cargo:rustc-env=BRIGHTFIELD_GIT_COMMIT=dev");
        return;
    }
    let watch_git_path = |rel: &str| {
        if let Some(path) = git_stdout(&["rev-parse", "--git-path", rel]) {
            if std::path::Path::new(&path).exists() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    };
    watch_git_path("HEAD");
    if let Some(symbolic_ref) = git_stdout(&["symbolic-ref", "-q", "HEAD"]) {
        watch_git_path(&symbolic_ref);
    }
    watch_git_path("packed-refs");

    let commit = git_stdout(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=BRIGHTFIELD_GIT_COMMIT={commit}");
}

fn git_stdout(args: &[&str]) -> Option<String> {
    std::process::Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
