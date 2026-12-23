# One DuckDB build shared by every checkout

`vendor/libduckdb-sys` compiles DuckDB's C++ from `duckdb.tar.gz` in its build script, and each checkout of this repository has its own `target/`. Without something shared, every checkout compiles the same source for itself, and a checkout compiles it again whenever cargo gives the build script's run a new name. This page says how the bundled build avoids both, and why it is built the way it is.

## What it does

The bundled build keeps finished DuckDB libraries in a store, a directory outside any checkout. An entry is named by a hash of the inputs that decide the compiled output, listed below. The build script works that hash out, links the entry when the store has it, and otherwise compiles exactly as the published crate does and then copies the result into the store.

The code is `vendor/libduckdb-sys/bundled_cache.rs` (the store) and `vendor/libduckdb-sys/build_bundled_cc.rs` (the build script's use of it). `vendor/libduckdb-sys/BRIGHTFIELD.md` lists them among Brightfield's changes to the crate.

## Where the store is, and turning it off

`BRIGHTFIELD_DUCKDB_BUILD_CACHE` decides:

| Value | The store |
| --- | --- |
| unset | `~/.cache/meridian/brightfield/duckdb-bundled`, and none when `CI` is set or `HOME` is not an absolute path |
| an absolute path | that directory, under `CI` too |
| `off`, `0`, empty, or a relative path | none |

There is no store on a target that is not Unix. With no store the bundled build is the published crate's.

Removing the store's directory, or any entry in it, is always safe. It costs the next build of that library one compile, and a checkout that was linking a removed entry compiles again by itself at its next build.

## What decides a match

The key is a SHA-256 over these, in order. An entry's `recipe.txt` holds the same list as text (large parts as their hash), so two entries can be compared with `diff` to see why a build missed.

1. The bytes of `duckdb.tar.gz`.
2. The source of the build script files that decide the compile: `build.rs`, `build_bundled_cc.rs`, `bundled_cache.rs`, `src/bundled_sources.rs` and the static-extension wrapper.
3. The crate's version.
4. The sorted list of C++ files to compile. The feature set enters here: `parquet`, `json` and `bundled-icu` each add files.
5. For the DuckDB compile and for the static-extension wrapper's: the compiler `cc` resolved, its environment, and its whole argument list (target, optimisation level, debug flags, `-std`, each `-D`, each `-I`, and what `CXXFLAGS` adds), with the unpacked source's own path replaced by `<src>` so two checkouts agree.
6. What that compiler prints for `--version`, so an update under the same path is seen.
7. The directories it searches for headers, from `-E -v`.
8. The variables a compiler reads for itself: `SDKROOT`, `DEVELOPER_DIR`, `MACOSX_DEPLOYMENT_TARGET`, `CPATH`, `C_INCLUDE_PATH`, `CPLUS_INCLUDE_PATH`, `OBJC_INCLUDE_PATH`, `OBJCPLUS_INCLUDE_PATH`, `CCC_OVERRIDE_OPTIONS` and `SOURCE_DATE_EPOCH`, unset told apart from empty. The build script runs again when one changes.
9. On an Apple target, `xcrun --show-sdk-version`, since the SDK's path is often a link with no version in it.
10. `TARGET`, `OPT_LEVEL` and `DEBUG` as cargo gives them to the build script.

If one of these cannot be read, the build does not use the store.

The key does not see a header changed in place under an unchanged compiler, SDK version and search list, such as a system package updated on Linux. Remove the store's directory after such a change.

## An entry

`<store>/<key>/` holds `libduckdb.a`, `libduckdb_static_extension_autoregister.a`, `recipe.txt`, `.used` and `.complete`.

- **Written whole.** The libraries are copied into a staging directory beside the entry, `.complete` is written last, and the directory is renamed into place. A reader sees a whole entry or none, and an entry without `.complete` or with a library missing is never linked. If another build stored the same entry first, this copy is discarded.
- **One compile at a time for a key.** Before looking, the build script takes the operating system's exclusive lock on `<store>/<key>.lock` and holds it until it has linked or stored. A second checkout wanting the same library waits and then links the first one's result. A build that dies releases the lock. If the lock cannot be taken the build goes on without it.
- **One fixed old time.** Each stored library's modification time is set to 2000-01-01. Cargo runs a build script again when a watched file is newer than the script's last start, and a build that waited on the lock started before the entry was written. Without the fixed time, that checkout's next build would rebuild `libduckdb-sys` and everything on it with nothing changed.
- **Pruned by last use.** A hit rewrites `.used`. After storing, a build removes each other entry whose `.used` is more than 30 days old, under that entry's own lock taken without waiting, with its age read again once the lock is held. Lock files are left, since removing one that another build holds would let a third build lock a new file of the same name.
- **Only the store's own folders are pruned.** The variable may name a directory that holds other things. Pruning considers a folder only when its name is a key (64 lowercase hex digits) and it holds `recipe.txt`, `.used` or `.complete`, or when its name is a staging directory's (`.staging-<process>-<number>`). It leaves any other folder as it is and makes no lock file for it. The files are asked for as well as the name because other caches name folders by a SHA-256 too.

## A hit and a miss

On a hit the build script still unpacks the source into the checkout's `target/duckdb-sources/`, because the headers there are what `DEP_DUCKDB_INCLUDE` gives other build scripts, and writes the bindings. It then prints for cargo what `cc` prints after a compile, pointing at the entry: the search path, the static-extension library with `+whole-archive`, `duckdb`, and the C++ standard library by `cc`'s rule (`CXXSTDLIB` in each form `cc` reads, else the target's own). It also asks cargo to watch the entry's `libduckdb.a`, which is how a checkout whose entry was removed compiles again.

The library is linked from the store in place. The build folder then holds no DuckDB objects or archive. Each `libduckdb-sys` rlib in `deps` still embeds the archive, since rustc bundles a static library into the crate that links it.

On a miss the build compiles into `OUT_DIR` and links from there, as published, then stores a copy. A failure to store is a cargo warning, not a failed build.

## The gate, the nightly and hosted CI

`xtask`'s isolated environment sets `BRIGHTFIELD_DUCKDB_BUILD_CACHE=off` (`xtask/src/isolate.rs`), so a pull request's gate and the nightly compile their own DuckDB and a verdict never rests on a library a session built. Each lane still reuses its own build between runs, as `docs/pull-request-gate.md` says. Hosted CI has no store, through `CI`.

## What a stored library carries

DuckDB's objects hold the absolute path of the source they were compiled from wherever the code uses `__FILE__`, and in debug information when a profile asks for it. A linked library therefore names the checkout that first compiled it. Nothing reads that path at run time, and the dev profile builds DuckDB with no debug information. A release is built on a hosted runner, which has no store.

## What checks it

- `xtask/src/duckdb_store.rs` includes `bundled_cache.rs` by path, since a path dependency's own tests are not the workspace's, and tests it with no DuckDB compile: a change to any one part changes the key and a different checkout path alone does not; a variable the compiler reads for itself changes the key; a stored library carries the fixed time; an entry that is not whole is not linked and is replaced; stores at once leave one whole entry; a second build waits for the first and then finds its entry; pruning removes only what is old, leaves an entry whose lock is held, and leaves every folder the store did not make; and the gate's variable is the one the build script reads. For this reason `bundled_cache.rs` uses only `std` and `sha2` and compiles under the 2021 edition as well as the vendored crate's 2024.
- `scripts/check-vendored-libduckdb-sys.sh` holds the vendored crate to the published one with `BRIGHTFIELD.patch` applied and the listed files added. A change to `build.rs` or `build_bundled_cc.rs` moves the patch with it.
- No test in the gate compiles DuckDB twice to watch a hit, since that is a build of several minutes. After a change to the build script, check by hand: build `brightfield-engine` into two empty target directories with `BRIGHTFIELD_DUCKDB_BUILD_CACHE` naming one empty directory. The first leaves a complete entry; the second's `libduckdb-sys` build folder holds no `.o` file and links; `cargo build` again in the second rebuilds nothing.

## Measured

On 2026-12-23, on the Mac Studio (Apple M5 Max) with two other builds running beside each, `cargo test -p brightfield-shell --no-run --locked` was run on one tree into empty target directories. Times leave out the wait for a build slot.

| Build | Store | The command | `libduckdb-sys` build script | DuckDB objects in the build folder |
| --- | --- | --- | --- | --- |
| Before | off | 410 s | 203 s | 381 |
| First with a store | empty | 509 s | 275 s | 381 |
| A new target directory | filled | 285 s | 5 s | 0 |
| The same directory again | filled | 1 s | not run | 0 |

The two compiles differ by what else the machine was doing. The 5 s of a hit is unpacking the source and writing the bindings. A compiler cache was not measured.

## Why it is built this way

- **Why one checkout made several builds.** On 2026-12-22 one checkout held nine `libduckdb-sys` build folders and three distinct libraries: 305 objects (no extension), 370 (`parquet`) and 381 (`parquet` and `json`), the archives equal in size to the byte within each group. Cargo names a build script's run by a hash covering more than what decides the C++, such as which packages a command selects, so the same compile ran again under a new name. A key on what decides the output answers this as well as the cost across checkouts.
- **A library in a store, not a compiler cache.** A compiler cache (ccache or sccache) needs a tool installed on each machine and compiler variables set in each session from outside the repository, still starts the compiler once per file, and still fills each build folder with objects. The store needs nothing installed and is on for anyone who builds the repository.
- **On by default.** A setting each session had to make would be missed by the sessions that most need it. The default directory is under the user's cache directory, and the variable turns it off.
- **Linked in place.** Copying the libraries into each build folder would cost about 0.4 GB for each of the several build-script runs a checkout makes.
- **A miss is the safe direction.** Everything in the key is something that could change the output, and anything unreadable turns the store off. A needless compile costs minutes; a stale library costs a wrong result nobody is looking for.
- **The gate stays out.** The gate's job is to say what the merged tree builds and does. Each lane already reuses its own DuckDB build.
- **Unix only.** The library file names, the standard-library rule and the lock are checked there. A Windows build is the published crate's.
