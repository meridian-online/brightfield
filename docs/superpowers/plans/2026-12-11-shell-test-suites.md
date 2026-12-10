# Plan: brightfield-shell's tests as three suites

Spec: `docs/superpowers/specs/2026-12-11-shell-test-suites-design.md`.

Tasks run in order; each depends on the one before unless it says otherwise. Every cargo command below holds a build slot. Before each commit: `cargo xtask ci --step fmt` and `--step clippy`. After each commit: `cargo xtask ci --step comment-citations`.

## Task 0: Measure before

A checkout of the starting commit, in a build folder of its own.

- Time `cargo test --locked -p brightfield-shell --tests --no-run` from cold (dependencies and `--lib` built first), after `touch crates/brightfield-shell/src/lib.rs`, and after `touch crates/brightfield-shell/tests/console.rs`. Wall and CPU seconds.
- Count and size the test executables and the build folder.
- `cargo nextest list -p brightfield-shell --tests` into a file: the names every later task is compared with.
- Test lines (`wc -l tests/*.rs tests/support/*.rs`), baseline count, and last night's `test-one-thread` and `test-default` wall times from the nightly's log.

**Verify:** the figures file holds each number. Cost: one cold build of 314 executables, about 15 to 40 minutes and tens of gigabytes.

## Task 1: The three suites

- `Cargo.toml`: `autotests = false`; `[[test]]` entries `shell`, `gpu`, `managed` with their root paths.
- `tests/gpu.rs`: `mod` lines for the 48 of this crate's files on `test.yml`'s `serial-targets:` lines (the other two names there, `frame_ink` and `model_scene`, are brightfield-render's and stay as they are), each group under the comment that says why it is there. `tests/managed.rs`: `edition`, `grants`, `grant_on_open`, `refused_access`, `child_grants`, `beyond_edition`, `protocol_archive`, `managed_duckdb_link`. `tests/shell.rs`: every other file.
- `tests/support/mod.rs` declaring the eight support files; `mod support;` in each root; each `#[path = "support/<x>.rs"] mod <x>;` becomes `use crate::support::<x>;`.
- `.config/nextest.toml`: the three filters name `binary(shell)` and the module.
- Fix what no longer compiles as a module (crate-level attributes, names that clash).

**Verify:** `cargo test --locked -p brightfield-shell --tests --no-run` builds three integration executables; `cargo nextest list -p brightfield-shell --tests` names the same tests as task 0's list, with each old executable's name as the module (a script compares the two sets and prints the difference, which must be empty). Cost: one build, about 5 minutes.

## Task 2: The gate's steps

In `xtask`:

- `shard.rs`: a suite's items are `<suite>::<module>`, read from the root file's `mod` lines; `Part` yields cargo's target flags and, when it holds part of a suite, a cargo-nextest filter anchored at the module; `without` drops a suite's items with its target; unit tests for each.
- `steps.rs`: `test-one-thread` runs `--lib`, `frame_ink` and `model_scene` under `cargo test`, then the `gpu` suite under cargo-nextest at one test thread; `managed-edition` runs the `managed` target under cargo-nextest with its feature, and its ignored grant test under `cargo test -- --ignored --test-threads=1 grants::`, where only that file's tests execute; `managed-duckdb-test` runs `cargo test --test managed managed_duckdb_link::`; `warm_cache` builds the `managed` target; step descriptions updated.
- A new step `shell-test-suites` (files only), placed with the other fast checks, and invoked from `lint.yml`.
- `test.yml`: `serial-targets:` becomes `gpu frame_ink model_scene`; the comment says where the list now lives; `target-seconds:` names gain their suite.

**Verify:** `cargo test -p xtask` passes; `cargo xtask ci --step workflow-coverage` and `--step shell-test-suites` pass; `shell-test-suites` fails when a `mod` line is removed from a root (tried by hand, restored); with `SHARD_NAME=default-0 SHARD_INDEX=<n> SHARD_TOTAL=<t> ONE_THREAD_SHARDS=<k>` set as `test.yml` sets them, `cargo xtask ci --step test-default --nightly` prints a packing in which every module appears on exactly one shard. Cost: seconds, bar the shard check.

## Task 3: Run everything

- `cargo xtask ci --step test-one-thread --nightly`
- `cargo xtask ci --step test-default --nightly`
- `cargo xtask ci --step managed-edition`

`test-one-thread`'s log must still show `frame_ink` and `model_scene` run on one thread.

**Verify:** all three pass, the count of tests run equals task 0's list, and the two test steps' wall times are recorded. If `gpu` under cargo-nextest takes over a third longer than last night's `test-one-thread`, switch to the fallback in the spec and run again. Cost: about 30 minutes and about 1 to 3 hours.

A test that fails here and also fails on `main` is recorded and left.

## Task 4: Say how to run them

`CLAUDE.md`'s gate section, `docs/pull-request-gate.md`, `README.md`, the `release` skill if it names a target, and each comment or doc line that gives a `--test <name>` command for a shell test: the command becomes `cargo nextest run -p brightfield-shell --test <suite> <module>::`.

**Verify:** `grep -rn -- "-p brightfield-shell --test "` finds only the three suite names; `cargo xtask ci --step comment-citations` passes.

## Task 5: One harness

Depends on task 3 being green. For each helper copied into four or more files, group the copies by body with comments and whitespace set aside. Move a group of identical copies, or copies differing in one literal, to `tests/support/harness.rs`; replace each copy with a `use`. Leave the rest. Record, per function, copies before and copies left.

**Verify:** the build passes with no new warning; `cargo nextest list` names the same tests; the full run of task 3 passes again. Cost: as task 3.

## Task 6: The baseline audit

Depends on task 3. One reviewer per group of snapshot-drawing files, each returning a verdict per baseline (keep, replace, duplicate) with the fact the picture stands for. For each replace: write the assertion, show it failing with the fact broken, remove the snapshot call and the PNG. For each duplicate: remove it and name the baseline that covers it. No kept PNG changes.

**Verify:** `git diff --stat origin/main -- crates/brightfield-shell/tests/snapshots` shows deletions only; every file touched passes under `cargo nextest run -p brightfield-shell --test <suite> <module>::`; the table in `docs/shell-tests.md` has 206 rows. Cost: minutes per file.

## Task 7: Measure after, fold, open the pull request

- Repeat task 0's measurements on the branch.
- `docs/shell-tests.md`: the three suites and why, how to run one module, how to add a test file, the support module and harness, the baseline table and the rule for a new baseline, the before and after figures, and the calls in the spec with their reasons. One line for it in `CLAUDE.md`.
- Delete the spec and this plan.
- Merge `origin/main`, add any new test file to its root, run `cargo xtask ci`, push, start `cargo xtask gate <pr>`, and run the branch review.

**Verify:** `cargo xtask ci` passes; the gate posts a green `local-gate`; the branch review closes with a pass.
