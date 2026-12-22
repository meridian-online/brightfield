# libduckdb-sys, vendored

This is libduckdb-sys 1.20001.0 as crates.io publishes it (duckdb-rs commit `e3b2d244c90e9074db5e4af635bad58ab469b672`, recorded in `.cargo_vcs_info.json`), with two changes. The workspace's `Cargo.toml` puts it in place of the crates.io copy through `[patch.crates-io]`.

## The changes

**`managed-linked`**, a new feature, makes the build script link the DuckDB library Brightfield's managed edition builds (`scripts/build-duckdb.sh`, into `target/duckdb-managed/`) instead of compiling the bundled DuckDB.

**A store of finished bundled builds.** The bundled build (`bundled` without `bundled-cmake`) links a DuckDB library that some checkout on the machine has already compiled from the same source, files, compiler and flags, when a directory outside the checkout holds one, and otherwise compiles as published and puts the result there. `docs/shared-duckdb-build.md` in Brightfield says what decides a match, where the directory is and how to turn it off (`BRIGHTFIELD_DUCKDB_BUILD_CACHE=off`). With the store off, and on a target that is not Unix, the bundled build is the published one.

The files that differ from the published crate:

- `managed_linked.rs`, new: finds the managed library and hands it to the crate's own linked-library path, `build_linked.rs`, as `DUCKDB_LIB_DIR` would.
- `build.rs`: `main` runs `managed_linked::main` when the feature is on, and `build_linked`, `build_paths` and (with `download-lib`, a default feature) `build_version` compile when it is on as well as without `bundled`, since `build_linked` reads the other two. For the store, `build_static_extension_autoregister` is split into the compile's configuration, the compile and the lines that link it, so the bundled build can describe that compile before deciding whether to run it; the CMake build calls it as before.
- `bundled_cache.rs`, new: the store. Its key, its entries, the lock one build holds while it compiles, and pruning. Brightfield's `xtask` includes this file by path to test it (`xtask/src/duckdb_store.rs`), so it uses only `std` and `sha2` and compiles under the 2021 edition as well as this crate's 2024.
- `build_bundled_cc.rs`: configures both compiles first, looks the store up, links the stored libraries on a match, and otherwise compiles and stores them.
- `Cargo.toml`: the `managed-linked` feature.
- `src/lib.rs`: the `bundled` build's reference to `duckdb_register_static_extensions`, which keeps DuckDB's static-extension loader linked in, is left out when the feature is on. The managed library is DuckDB's own CMake build, which gives that symbol hidden visibility, so the reference would leave the binary unable to link.
- `BRIGHTFIELD.md`, this file, and `BRIGHTFIELD.patch`, the changes to `build.rs`, `build_bundled_cc.rs`, `Cargo.toml` and `src/lib.rs` as a diff against the published files. `scripts/check-vendored-libduckdb-sys.sh` applies it to the published crate and requires the result to equal these files byte for byte. `.cargo-ok`, Cargo's unpack marker, is left out.

## Why it is vendored

Brightfield, arcform and dovetail each depend on `duckdb` with `bundled`. Cargo features only add, so once any crate turns `bundled` on, nothing else in the build can turn it off, and the managed edition would compile and link a second DuckDB of its own. The only place to switch the bundled build off is libduckdb-sys's build script.

## Moving to a new version

When the workspace's `duckdb` moves, copy the new libduckdb-sys out of Cargo's registry (`~/.cargo/registry/src/*/libduckdb-sys-<version>`) over this directory, apply `BRIGHTFIELD.patch` to it (`patch -p0 -V none < BRIGHTFIELD.patch`, from this directory; `-V none` keeps patch from writing a backup over the crate's own `Cargo.toml.orig`), move the published sha256 in `scripts/check-vendored-libduckdb-sys.sh`, and move the version in the workspace's `libduckdb-sys` entry with `duckdb`'s.
