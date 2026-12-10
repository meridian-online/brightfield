# brightfield-shell's tests as three suites

## The problem

`crates/brightfield-shell/tests/` holds 314 top-level `.rs` files (305 when this was raised). Cargo builds each as its own executable, and each one statically links DuckDB, Arrow, Vello, egui, arc and dovetail. A change to the library relinks all of them. The eight helper files under `tests/support/` are compiled again in every file that names one with `#[path]` (87 times in all), and 104 helper functions are copied into four or more files each (8,382 lines, of which 3,679 are copies identical to another copy). 206 PNG baselines sit under `tests/snapshots/`, drawn by 42 files.

## Goals

1. Cargo links three test executables for the crate where it linked 314, with every test still run, each in a process of its own.
2. Each support file is compiled once per suite, and a helper that several files carried a copy of lives in one place.
3. Every baseline has a written verdict: keep, or replace with assertions on what the window says. The ones replaced are replaced in this change.
4. Build time, disk use, test lines and baseline count are measured before and after and recorded.

## Non-goals

- No test is deleted, merged or rewritten beyond what moving a helper or replacing a baseline needs.
- No kept baseline's bytes change. No baseline is redrawn.
- The other crates' tests are left as they are.
- The hosted `test.yml` matrix keeps its shard count and its ceilings.

## Design

### Three suites, files where they are

`Cargo.toml` sets `autotests = false` and declares three test targets, each a root file of `mod` lines:

| Target | Root | Holds | Runs under |
|---|---|---|---|
| `shell` | `tests/shell.rs` | every file not named below | cargo-nextest, default threads |
| `gpu` | `tests/gpu.rs` | the 48 of this crate's files that `test.yml`'s `serial-targets:` lines name today: those that open a Metal device, and `region_gate` | cargo-nextest, one test at a time |
| `managed` | `tests/managed.rs` | the seven files the `managed-edition` step runs with its feature on, and `managed_duckdb_link` | cargo-nextest with the default group, and again in the two managed steps with their features |

The test files stay at `tests/<name>.rs`. A root file is the crate root, so `mod console;` in `tests/shell.rs` reads `tests/console.rs`, and each file becomes a module. A test once named `console::<test>` in the `console` executable is now `console::<test>` in the `shell` executable.

`managed` is its own suite because its files are built a second time with `--features managed-edition`, and a third with `managed-duckdb`. In `shell` that second build would compile and link all 258 modules for seven.

### Why one process per test still holds

Seventy-seven files set or remove environment variables and seventy-one hold statics. As separate executables they never shared a process. cargo-nextest runs every test in a process of its own, so that stays true for all three suites. `cargo test --test shell` would run them as threads of one process, so the docs name cargo-nextest as the runner for the suites.

The `gpu` suite moves from `cargo test -- --test-threads=1` to `cargo nextest run --test-threads 1` for the same reason: under `cargo test` its 48 files would share one process where each had its own.

### The gate's steps

- `test-one-thread` runs `cargo test -- --test-threads=1` over `--lib` and brightfield-render's two device targets, `frame_ink` and `model_scene`, as now, then `cargo nextest run --test gpu --test-threads 1`.
- `test-default` runs cargo-nextest over the other targets as now, `shell` and `managed` among them.
- A pull request's gate still leaves out the targets only `brightfield-shell` has, now three names, and the nightly still runs them.
- `managed-edition` runs `cargo nextest run --features managed-edition --test managed`, so the seven files' tests keep a process each: five of them set the same process-wide folders from their own scratch roots. Its ignored disk-image test stays under `cargo test --test managed -- --ignored --test-threads=1 grants::`, a run in which only `grants`' tests execute, and keeps its floor of one executed. `managed-duckdb-test` runs `cargo test --features managed-duckdb --test managed managed_duckdb_link::`, likewise one file's tests in the process.
- On a hosted shard, a suite is split by module. The packer's items for a suite are `<suite>::<module>`, read from the root file's `mod` lines, weighed by the `target-seconds:` lines under that name. A shard holding part of a suite passes cargo-nextest a filter naming its modules, anchored at the start of the test name. A local run and the nightly run whole suites and pass no filter.
- `test.yml`'s `serial-targets:` lines become one line, `gpu frame_ink model_scene`: the suite and brightfield-render's two targets, which stay on the one-thread list. Why each file is in that suite moves to the comment above its `mod` line in `tests/gpu.rs`.
- `.config/nextest.toml`'s three filters name `binary(shell)` and the module.

### A check that no file is left out

With `autotests = false` a test file no root names is not compiled, and says nothing. A new step, `shell-test-suites`, reads the folder and the three roots and fails when a `tests/*.rs` file is neither a root nor named by exactly one root's `mod` line, when a `mod` line names no file, or when `Cargo.toml` lacks `autotests = false` or a root's `[[test]]` entry. It reads files only, so it runs in every pull request's gate in well under a second, and `lint.yml` runs it on Linux.

### One support module, one harness

`tests/support/mod.rs` declares the eight support files, and each root says `mod support;`. A test file's `#[path = "support/scenes.rs"] mod scenes;` becomes `use crate::support::scenes;`, which leaves every call in the file as it was.

Helpers move to `tests/support/harness.rs` under one rule: a function moves when its copies are identical once comments and whitespace are set aside, or differ only in one literal that becomes an argument. A copy that differs in behaviour stays in its file. The plan lists the functions and their copy counts.

### The baseline audit

Each of the 206 baselines gets one of three verdicts, recorded in a table in `docs/shell-tests.md`:

- **Keep**: a top-level surface in a theme, or a picture whose point is the pixels themselves (ink, colour, a mark's geometry, antialiasing, a crop).
- **Replace**: the picture stands for a fact the window can state, such as which controls are present, the order of rows, a label's text or a state after a key. The test gains assertions on that fact read from the AccessKit tree, the drawn text or a rect, shown to fail when the fact is broken, and then the baseline and its snapshot call are removed.
- **Duplicate**: another kept baseline shows the same thing with the same inputs. Removed, naming the one that covers it.

A baseline is replaced only when the reviewer of that file can name the fact and the assertion. Where the intent is unclear the verdict is keep.

### Measurement

`cargo test -p brightfield-shell --tests --no-run` is timed in a build folder of its own, with dependencies and the library's unit tests built first and left out: from cold, after touching `src/lib.rs`, and after touching one test file. Wall and CPU seconds are both recorded, since other builds share the machine. Also recorded: the count and bytes of test executables, the build folder's size, test lines, baseline count, and the nightly's two test steps' wall times before and the same steps' after.

## Calls made on Hugh's behalf

1. **Files stay in `tests/`, with root files beside them, where the issue's example was `tests/shell/main.rs` and `tests/gpu/main.rs`.** Moving 314 files would change about 500 cited paths in comments and docs, every relative `include_str!`, and each file's history, and would conflict with every open branch that adds a test. The executables are the same either way. Moving them later is `git mv` and a path rewrite.
2. **A third suite, `managed`**, for the reason above.
3. **The `gpu` suite runs under cargo-nextest, one at a time.** If its wall time under cargo-nextest is more than a third longer than last night's `test-one-thread`, the fallback is `cargo test --test gpu -- --test-threads=1`, and the docs will say which was taken and the figures.
4. **Baselines are removed in this change, not only listed.** The issue asks for the count before and after. Each removal is in a commit of its own kind, and the pull request lists every file removed and what replaced it, so they can be read apart from the suite change.
5. **A helper moves only when its copies are identical or differ in one literal.** Unifying copies that behave differently would be a rewrite of tests.

## Risks

- A sibling branch adds `tests/new.rs` without a `mod` line. The `shell-test-suites` step fails on the merged tree and says which root to add it to.
- A test depended on being alone in its executable in a way cargo-nextest does not preserve. The full suite is run after the consolidation and compared, test for test, with the names the nightly ran.
- The hosted shard filter cannot be run here. Its selection is covered by unit tests and by a local run with a shard's environment set.
