# Plan: one DuckDB build shared by every checkout

Spec: `docs/superpowers/specs/2026-12-22-shared-duckdb-build-design.md`.

Tasks 1 to 3 are in order (2 needs 1, 3 needs 2). Task 4 is independent of 2 and 3. Task 5 is last.

## Task 1: the store module and its tests

**Files.** New `vendor/libduckdb-sys/bundled_cache.rs`. New `xtask/src/duckdb_store_tests.rs` (or a `#[cfg(test)]` module in `xtask/src/main.rs`'s module list) that includes the module with `#[path = "../../vendor/libduckdb-sys/bundled_cache.rs"]`. `xtask/Cargo.toml` gains `sha2 = "0.11"` as a dev-dependency, the line the vendored crate's build script builds with, not the workspace's `0.10`.

**What it holds.** Only `std` and `sha2`. No `cc`, no cargo environment reads except through arguments, so the tests drive it.

- `store_root(setting: Option<&OsStr>, ci: bool, home: Option<&OsStr>, unix: bool) -> Option<PathBuf>`: the spec's "Where" rule.
- `Recipe`: an ordered list of labelled parts (`push(label, bytes)`), `text()` for `recipe.txt`, `key()` the hex SHA-256. Each part is hashed with its label and length, so two parts cannot run together.
- `relative_to_source(arg: &str, source_root: &Path) -> String`: replaces the source root's absolute path with `<src>`.
- `lock(root, key) -> io::Result<File>`: creates the store and takes an exclusive `File::lock` on `<key>.lock`.
- `lookup(root, key, libs: &[&str]) -> Option<PathBuf>`: the entry when `.complete` and every named library are there; rewrites `.used`.
- `store(root, key, recipe_text, libs: &[&Path]) -> io::Result<PathBuf>`: staging directory, copy, `recipe.txt`, `.used`, `.complete` last, rename; an existing complete entry wins.
- `prune(root, keep, max_age, now)`: removes entries whose `.used` is older, each under its own lock taken without waiting, and staging directories that old. Lock files stay.
- `INHERITED` and `push_inherited`, the variables a compiler reads for itself; `include_search_list`, the header search directories out of `-E -v`; `STORED_TIME`, the modification time every stored library is given.

**Tests** (each must fail if the behaviour regresses): the list under "Checking it" in the spec.

**Verify.** `cargo nextest run -p xtask duckdb_store` passes; `cargo xtask ci --step fmt` and `--step clippy` pass.

## Task 2: the build script uses the store

**Files.** `vendor/libduckdb-sys/build_bundled_cc.rs`, `vendor/libduckdb-sys/build.rs`, `vendor/libduckdb-sys/BRIGHTFIELD.patch`, `vendor/libduckdb-sys/BRIGHTFIELD.md`, `scripts/check-vendored-libduckdb-sys.sh`.

- `build.rs`: `mod bundled_cache;` under the bundled, non-cmake, non-managed cfg. Split `build_static_extension_autoregister` so the caller can get the configured `cc::Build` before it compiles (the key needs its compiler) without changing what the cmake backend does.
- `build_bundled_cc.rs`: configure everything first; build the `Recipe` from every ingredient the spec lists (`include_bytes!` for the script sources; `cfg.get_compiler()` for path, args and env; the compiler's `--version`; its `-E -v` search list through `include_search_list`; `push_inherited`; `xcrun --show-sdk-version` on an Apple target); `rerun-if-env-changed` for `BRIGHTFIELD_DUCKDB_BUILD_CACHE`, `CI` and each `INHERITED` variable; lock, lookup, and on a hit print the link lines (search path, `static:+whole-archive=duckdb_static_extension_autoregister` when the build has one, `static=duckdb`, the C++ standard library by `cc`'s rule including `CXXSTDLIB`, `rerun-if-changed` on the entry's `libduckdb.a`, `lib_dir`); on a miss compile as before, then `store` and `prune`, a store error becoming `cargo:warning`.
- Regenerate `BRIGHTFIELD.patch` against the published crate, add `build_bundled_cc.rs` to `CHANGED` and `bundled_cache.rs` to `ADDED` in the check script, and describe the second change in `BRIGHTFIELD.md`.

**Verify.** `scripts/check-vendored-libduckdb-sys.sh` passes. `cargo build -p brightfield-engine --locked` twice with two empty target directories and one empty store named by `BRIGHTFIELD_DUCKDB_BUILD_CACHE`: the first compiles and leaves a complete entry, the second's `libduckdb-sys` build folder holds no `.o` file and the build links. With the variable `off`, a third compiles. After the second, `cargo build` again in that target directory rebuilds nothing.

## Task 3: measure

On this tree, each in an empty target directory, `cargo test -p brightfield-shell --no-run --locked --timings`: store off (before), store filled (after). Record wall time, the `libduckdb-sys` build-script time from the timings report, and the size of each whole target directory. Also a compiler-cache trial on the same build for the record: cold, then a second target directory. Expected: the after build's `libduckdb-sys` build script runs in seconds and its folder holds no objects.

## Task 4: the gate stays out

**Files.** `xtask/src/isolate.rs` sets `BRIGHTFIELD_DUCKDB_BUILD_CACHE=off` on the child, with a test beside the existing environment tests if there are any that read the command's environment.

**Verify.** `cargo nextest run -p xtask` passes.

## Task 5: docs and fold

New `docs/shared-duckdb-build.md` (what the store is, the key, where it lives, how to turn it off or clear it, why the gate stays out, the rulings and measurements), one line in `CLAUDE.md`, a pointer from `docs/pull-request-gate.md`'s lane-reuse section. Delete this plan and the spec.

**Verify.** `cargo xtask ci --step comment-citations` and the full `cargo xtask ci`.
