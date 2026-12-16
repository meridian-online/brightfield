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
    if let Ok(out) = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "HEAD"])
        .output()
    {
        if out.status.success() {
            if let Ok(head_path) = String::from_utf8(out.stdout) {
                let head_path = head_path.trim();
                if !head_path.is_empty() {
                    println!("cargo:rerun-if-changed={head_path}");
                }
            }
        }
    }
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=BRIGHTFIELD_GIT_COMMIT={commit}");
}
