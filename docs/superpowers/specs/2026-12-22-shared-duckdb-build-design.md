# One DuckDB build shared by every checkout

## The problem

`vendor/libduckdb-sys` compiles DuckDB's C++ from `duckdb.tar.gz` in its build script. Every checkout of this repository has its own `target/`, so every checkout compiles the same source for itself. On 2026-12-22 the Mac Studio held 26 checkouts with a byte-identical `duckdb.tar.gz`, and the 20 newest debug builds cost at least 98 minutes of compiling between them.

One checkout also compiles the same library more than once. A checkout with nine `libduckdb-sys` build folders held only three distinct libraries: 305 objects (no extension), 370 (`parquet`) and 381 (`parquet` and `json`), the archives equal in size to the byte within each group. Cargo names a build script's run by a hash that covers more than what decides the C++ (which packages a command selects, the build script's own dependencies' features), so the same compile runs again under a new name.

## Goals

- A new checkout at an unchanged DuckDB pin builds the shell's tests without compiling DuckDB's C++.
- One checkout compiles each distinct library at most once, whatever cargo names the run.
- A changed pin, vendored source, feature set, profile, compiler or compiler flag never links a library built from the old one.
- A fresh clone and hosted CI build exactly as they do today when nothing shared is present.
- The pull-request gate and the nightly never link a library a session built.

## Non-goals

- Sharing Rust artefacts between checkouts. Only the C++ library is shared.
- Speeding up the first compile of a library. It costs what it costs today, once per machine.
- The managed edition's DuckDB (`scripts/build-duckdb.sh`), which is already built once and linked.
- Windows. The shared store is used on Unix targets only; a Windows build is the published crate's.
- Changing how a gate lane reuses its own DuckDB build (`xtask/src/duckdb_times.rs`).

## Design

The bundled build keeps a store of finished libraries outside any checkout, keyed by a hash of everything that decides the compiled output. The build script works out the key, links the stored library when the store has it, and otherwise compiles as today and then puts the result in the store.

### The key

A SHA-256 over, in order:

1. The bytes of `duckdb.tar.gz` and of the static-extension wrapper source written beside it.
2. The source of the build script files that decide the compile: `build.rs`, `build_bundled_cc.rs`, `bundled_cache.rs`, `src/bundled_sources.rs`.
3. The crate's version.
4. The sorted list of C++ files to compile, relative to the unpacked source. This is where the feature set enters: `parquet`, `json` and `bundled-icu` each add files.
5. The compiler `cc` resolved for the DuckDB build and for the static-extension wrapper build: its path, its environment, and its full argument list (target, optimisation level, debug flags, `-std`, each `-D`, each `-I`, and anything `CXXFLAGS` adds), with the unpacked source's absolute path replaced by a fixed word so two checkouts agree.
6. What the compiler prints for `--version`, so a compiler update under the same path changes the key.
7. The directories the compiler searches for headers, from what it prints for `-E -v`, and on an Apple target the SDK's version from `xcrun --show-sdk-version`, since the SDK's path is often a link with no version in it.
8. The variables a compiler reads for itself, which choose headers or change output without appearing among the arguments: `SDKROOT`, `DEVELOPER_DIR`, `MACOSX_DEPLOYMENT_TARGET`, `CPATH`, `C_INCLUDE_PATH`, `CPLUS_INCLUDE_PATH`, `OBJC_INCLUDE_PATH`, `OBJCPLUS_INCLUDE_PATH`, `CCC_OVERRIDE_OPTIONS` and `SOURCE_DATE_EPOCH`, unset told apart from empty. The build script runs again when one changes.
9. `TARGET`, `OPT_LEVEL` and `DEBUG` as cargo gives them to the build script.

If any of these cannot be read (the compiler will not report a version or its search list, say), the store is not used for that build.

What the key does not see is a header changed in place under an unchanged compiler, SDK version and search list, such as a system package updated on Linux. Removing the store's directory is always safe and costs one compile.

### The store

- **Where.** `$BRIGHTFIELD_DUCKDB_BUILD_CACHE` when it names a directory. When it is unset, `$HOME/.cache/meridian/brightfield/duckdb-bundled`. The store is off when the variable is `off`, `0` or empty, when `CI` is set, when `HOME` is unset and no directory is named, and on a non-Unix target.
- **An entry** is `<store>/<key>/`, holding `libduckdb.a`, `libduckdb_static_extension_autoregister.a` when the build has one, `recipe.txt` (the text that was hashed, for a person reading a miss), `.used` (rewritten at each hit) and `.complete`.
- **Writing.** After a compile, the libraries are copied into `<store>/.staging-<pid>-<n>/`, `.complete` is written last, and the directory is renamed to `<store>/<key>`. A reader sees a whole entry or none. If another build got there first, this copy is discarded.
- **One compile at a time per key.** Before looking, the build script takes an exclusive lock on `<store>/<key>.lock` and holds it until it has linked or stored. A second checkout wanting the same library waits for the first and then links its result. The lock is the operating system's, so a build that dies releases it. If the lock cannot be taken the build goes on without it.
- **Times.** Each stored library is given one fixed old modification time (2000-01-01). Cargo runs a build script again when a watched file is newer than the script's last start, and a build that waited on the lock started before the entry was written. An entry never changes, so only its absence has to be seen.
- **Pruning.** After storing, entries whose `.used` is more than 30 days old are removed, never the one just written. Each is removed under its own lock, taken without waiting, with its age read again once held; lock files are left.

### A hit

The build script still unpacks the source into the checkout's `target/duckdb-sources/` (the headers are what `DEP_DUCKDB_INCLUDE` points other build scripts at) and writes the bindings. It then prints the lines `cc` would have printed, pointing at the entry: the search path, the static-extension library with `+whole-archive`, `duckdb`, the C++ standard library, and `lib_dir`. It also prints `rerun-if-changed` for the entry's `libduckdb.a`, so a checkout whose entry was pruned compiles again by itself at its next build.

The library is linked from the store, not copied into the checkout's build folder, so for a hit that folder holds no DuckDB objects or archive, where each holds 0.65 to 4 GB today. Each `libduckdb-sys` rlib in `deps` still embeds the archive, as rustc bundles a static library into the crate that links it, so that copy stays.

### A miss

Compiles into `OUT_DIR` exactly as the published crate does, links from there, and stores a copy. A failure to store is printed as a cargo warning and does not fail the build.

### The gate

`xtask`'s isolated environment sets `BRIGHTFIELD_DUCKDB_BUILD_CACHE=off` for the gate and the nightly. A merge's verdict then rests only on a library the lane itself compiled from the merged tree. Hosted CI is off through `CI`.

### What a stored library carries

DuckDB's objects hold the absolute path of the source they were compiled from where the code uses `__FILE__`, and in debug information when a profile asks for it. A linked library therefore names the checkout that first compiled it. That is true today of the machine that builds a release; nothing reads the path at run time. The dev profile builds DuckDB with no debug information.

## Checking it

- `bundled_cache.rs` uses only `std` and `sha2`, so `xtask`'s tests include it by path and test it without compiling DuckDB: a key changes when any one ingredient changes and not when only the source's absolute path changes; a variable the compiler reads for itself changes the key; a stored library carries the fixed time; an entry without `.complete` or with a library missing is not a hit; two concurrent stores leave one whole entry; the second locker waits for the first; pruning removes only old entries and leaves one whose lock is held; each spelling of off is off.
- `scripts/check-vendored-libduckdb-sys.sh` holds the vendored crate to the published one plus `BRIGHTFIELD.patch` and the listed added files, as now.
- Measured by hand, on this tree, and recorded in the pull request: a cold build of the shell's tests with the store off, and the same build in a second empty target directory with the store filled.

## Leads weighed

- **A compiler cache (ccache or sccache).** Measured alongside; the figures go in the pull request. Whatever its hit rate, it needs a tool installed on each machine and compiler variables set in each session from outside the repository, it still starts the compiler driver once per file, and it still fills each build folder with objects.
- **A prebuilt library per pin and feature set.** This design.

## Calls made without Hugh

Each can be undone by a later change and none changes what the app is.

- The store is on by default for anyone who builds the repository, in `~/.cache/meridian/brightfield/duckdb-bundled`, and off under `CI` and in the gate.
- The library is linked from the store in place, not copied into the checkout.
- Entries unused for 30 days are removed.
- Unix targets only.
- The gate and the nightly do not use the store.
