# libduckdb-sys, vendored

This is libduckdb-sys 1.20001.0 as crates.io publishes it (duckdb-rs commit `e3b2d244c90e9074db5e4af635bad58ab469b672`, recorded in `.cargo_vcs_info.json`), with one feature added. The workspace's `Cargo.toml` puts it in place of the crates.io copy through `[patch.crates-io]`.

## The change

`managed-linked`, a new feature, makes the build script link the DuckDB library Brightfield's managed edition builds (`scripts/build-duckdb.sh`, into `target/duckdb-managed/`) instead of compiling the bundled DuckDB. Without the feature the crate builds exactly as published.

The files that differ from the published crate:

- `managed_linked.rs`, new: finds the managed library and hands it to the crate's own linked-library path, `build_linked.rs`, as `DUCKDB_LIB_DIR` would.
- `build.rs`: `main` runs `managed_linked::main` when the feature is on, and `build_linked`, `build_paths` and (with `download-lib`, a default feature) `build_version` compile when it is on as well as without `bundled`, since `build_linked` reads the other two.
- `Cargo.toml`: the `managed-linked` feature.
- `src/lib.rs`: the `bundled` build's reference to `duckdb_register_static_extensions`, which keeps DuckDB's static-extension loader linked in, is left out when the feature is on. The managed library is DuckDB's own CMake build, which gives that symbol hidden visibility, so the reference would leave the binary unable to link.
- `BRIGHTFIELD.md`, this file, and `BRIGHTFIELD.patch`, the change to `build.rs`, `Cargo.toml` and `src/lib.rs` as a diff against the published files. `scripts/check-vendored-libduckdb-sys.sh` applies it to the published crate and requires the result to equal these files byte for byte. `.cargo-ok`, Cargo's unpack marker, is left out.

## Why it is vendored

Brightfield, arcform and dovetail each depend on `duckdb` with `bundled`. Cargo features only add, so once any crate turns `bundled` on, nothing else in the build can turn it off, and the managed edition would compile and link a second DuckDB of its own. The only place to switch the bundled build off is libduckdb-sys's build script.

## Moving to a new version

When the workspace's `duckdb` moves, copy the new libduckdb-sys out of Cargo's registry (`~/.cargo/registry/src/*/libduckdb-sys-<version>`) over this directory, apply `BRIGHTFIELD.patch` to it (`patch -p0 -V none < BRIGHTFIELD.patch`, from this directory; `-V none` keeps patch from writing a backup over the crate's own `Cargo.toml.orig`), move the published sha256 in `scripts/check-vendored-libduckdb-sys.sh`, and move the version in the workspace's `libduckdb-sys` entry with `duckdb`'s.
