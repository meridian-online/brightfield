# brightfield-shell's tests

`crates/brightfield-shell/tests/` holds the window's end-to-end tests: over three hundred files and about 3,400 tests. This says how they are built and run, how to add one, what they share, and what a PNG baseline is for.

## Three suites

Cargo builds each file at the top of a crate's `tests/` folder as an executable of its own. For this crate each one statically linked DuckDB, Arrow, Vello, egui, arc and dovetail: 314 executables, 105 GB on disk, and a relink of every one after any change to the library.

The crate's manifest turns that discovery off (`autotests = false`) and declares three test targets. Each has a root file of `mod` lines, and each test file is a module of exactly one root:

| Suite | Root | Holds | How the gate runs it |
|---|---|---|---|
| `shell` | `tests/shell.rs` | every file not in the other two | `test-default`, under cargo-nextest at the run's threads |
| `gpu` | `tests/gpu.rs` | the files that open a GPU device, and `region_gate` | `test-one-thread`, under cargo-nextest, one test at a time |
| `managed` | `tests/managed.rs` | the files built a second time with a feature on | `test-default`; again in `managed-edition` and `managed-duckdb-test` with their features |

The test files stay at `tests/<file>.rs`. A root file is its executable's crate root, so `mod console;` in `tests/shell.rs` reads `tests/console.rs`. A test is named `<file>::<test>`.

`managed` is a suite of its own so that the managed edition's second build compiles eight files and not the whole of `shell`. `gpu` is a suite of its own because its tests contend for the device at default threads; `tests/gpu.rs` records how each file was found to open one.

## Each test has a process of its own

Many of these files set environment variables or keep statics, and each was written as an executable that shared its process with no other file. cargo-nextest runs every test in a process of its own, so that still holds, and it is the runner for all three suites. `cargo test --test shell` with no filter runs every file's tests as threads of one process, which these files were not written for.

Filtered to one file, `cargo test` is what it was before the suites: that file's tests, in one process.

## Running a file's tests

```text
cargo nextest run -p brightfield-shell --test shell console::
cargo nextest run -p brightfield-shell --test gpu --test-threads 1 dashboard_baseline::
cargo nextest run -p brightfield-shell --features managed-edition --test managed grant_on_open::
```

A bare filter matches anywhere in a test's name, so `snapshot::` also runs `editor_snapshot::`, `edition::` also runs `beyond_edition::`, and `grants::` also runs `child_grants::`. Anchor it when that matters: `-E 'test(/^snapshot::/)'`.

A pull request's gate leaves these three targets to the nightly (`docs/pull-request-gate.md`), so run the files a change touches before pushing. `cargo xtask ci --step test-default --nightly` and `--step test-one-thread --nightly` run the whole of each group.

## Adding a test file

1. Write `tests/<file>.rs`.
2. Add `mod <file>;` to one root: `gpu.rs` if its process opens a GPU device (the sign that one was left in `shell.rs` is a test that fails at default threads and passes alone), `managed.rs` if it must also run in the managed edition's build, otherwise `shell.rs`.

A file no root names is not compiled, and cargo says nothing about it. `cargo xtask ci --step shell-test-suites` reads the folder and the roots and fails on a file in no suite, a file in two, or a `mod` line with no file. It builds nothing, so it runs in every pull request's gate and in `lint.yml`.

A test that runs its own executable again, as `front_door`'s network-denied test does, passes `--exact` the full name, `<file>::<test>`.

## What the files share

`tests/support/` holds scenes, fixtures and stubs. Each root declares it once with `mod support;`, and a test file takes a part with `use crate::support::<part>;`. Before the suites, each file compiled its own copy of each part through a `#[path]` attribute, 87 copies in all.

## The gate's steps and hosted shards

`xtask` enters a suite as one item per file, `<suite>::<file>`, read from the root's `mod` lines. Locally and at night a step holds every file of a suite and names the target. On a hosted shard of `test.yml`, the packer spreads a suite's files over the shards by the `target-seconds:` figures, and a shard holding part of a suite passes cargo-nextest a filter that names its files, anchored at the start of the test name.

`test.yml`'s `serial-targets:` line names the targets that run one test at a time: the `gpu` suite and brightfield-render's two device targets.

## Why the files were not moved into folders

The usual shape for one executable of many test files is a folder per suite, `tests/shell/main.rs` beside its modules. The files were left in `tests/` with the roots beside them, for three reasons: about 500 comments and docs cite a test by its path, and each would have changed; each file's relative `include_str!` paths would have changed; and every open branch that adds a test file would have conflicted. The executables are the same either way. Moving the files later is `git mv` and a path rewrite.
