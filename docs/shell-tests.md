# brightfield-shell's tests

`crates/brightfield-shell/tests/` holds the window's end-to-end tests: over four hundred files and about 4,200 tests. This says how they are built and run, how to add one, what they share, and what a PNG baseline is for.

## Three suites

Cargo builds each file at the top of a crate's `tests/` folder as an executable of its own. For this crate each one statically linked DuckDB, Arrow, Vello, egui, arc and dovetail: 314 executables, 105 GB on disk, and a relink of every one after any change to the library.

The crate's manifest turns that discovery off (`autotests = false`) and declares three test targets. Each has a root file of `mod` lines, and each test file is a module of exactly one root:

| Suite | Root | Holds | How the gate runs it |
|---|---|---|---|
| `shell` | `tests/shell.rs` | every file not in the other two | `test-default`, under cargo-nextest at the run's threads |
| `gpu` | `tests/gpu.rs` | the files that open a GPU device, and `region_gate` | `test-one-thread`, under cargo-nextest, one test at a time |
| `managed` | `tests/managed.rs` | the files built a second time with a feature on | `test-default`; again in `managed-edition` and `managed-duckdb-test` with their features |

The test files stay at `tests/<file>.rs`. A root file is its executable's crate root, so `mod console;` in `tests/shell.rs` reads `tests/console.rs`. A test is named `<file>::<test>`.

`managed` is a suite of its own so that the managed edition's second build compiles a handful of files and not the whole of `shell`. `gpu` is a suite of its own because its tests contend for the device at default threads; `tests/gpu.rs` records how each file was found to open one.

## Each test has a process of its own

Many of these files set environment variables or keep statics, and each was written as an executable that shared its process with no other file. cargo-nextest runs every test in a process of its own, so that still holds, and it is the runner for all three suites. `cargo test --test shell` with no filter runs every file's tests as threads of one process, which these files were not written for.

Filtered to one file, `cargo test` is what it was before the suites: that file's tests, in one process.

The `gpu` suite, run this way one test at a time, took 1,406 s for its 536 tests on a machine busy with other builds; the nightly's one-thread step, which ran the same files as 48 executables plus the unit tests, has taken 16 to 25 minutes. Running the suite as one process under `cargo test` would start fewer processes, and would also let one file's statics and environment reach another's tests, so it stays under cargo-nextest.

## Each test binary has a temporary folder of its own

Many tests keep a scratch folder named for their process under `std::env::temp_dir()` and leave it there. With a process per test, that filled the Mac Studio's internal disk: 204 GB in a week.

So cargo starts every binary in the workspace through `scripts/run-test-binary.sh`, the `runner` in `.cargo/config.toml`, which `cargo test` and `cargo nextest run` both use. It gives a test binary a `TMPDIR` of its own, `brightfield-runs-<uid>/<pid>-<random>` under the system's temporary folder, and removes it when the binary ends, whether it passed, failed, crashed or was stopped. A run killed outright cannot do that, so each start first removes the folders whose process has ended. Tests need do nothing for this. To look at what a test left, start its binary directly, from `target/debug/deps/`.

- `cargo run` and `cargo xtask` go through the same script, which hands over to the program at once.
- `cargo xtask`'s test steps make one temporary folder for the whole run (`RunTmp` in `xtask/src/steps.rs`), and the script leaves a test under them to that.
- macOS drops `DYLD_*` variables when a script starts, so the script puts back the library path cargo set, which the managed edition's unit tests find `libduckdb.dylib` by. A `DYLD_*` variable of your own does not reach a program started with `cargo run`; start the built program directly.
- Windows has no such runner.

## Running a file's tests

```text
cargo nextest run -p brightfield-shell --test shell console::
cargo nextest run -p brightfield-shell --test gpu --test-threads 1 dashboard_baseline::
cargo nextest run -p brightfield-shell --features managed-edition --test managed grant_on_open::
```

A bare filter matches anywhere in a test's name, so `snapshot::` also runs `editor_snapshot::`, `edition::` also runs `beyond_edition::`, and `grants::` also runs `child_grants::`. Anchor it when that matters: `-E 'test(/^snapshot::/)'`. In a command with several filters, one that matches nothing is not reported while another matches, so read the output for tests from every file the command names.

A pull request's gate leaves these three targets to the nightly (`docs/pull-request-gate.md`), so run the files a change touches before pushing. `cargo xtask ci --step test-default --nightly` and `--step test-one-thread --nightly` run the whole of each group.

## Adding a test file

1. Write `tests/<file>.rs`.
2. Add `mod <file>;` to one root: `gpu.rs` if its process opens a GPU device (the sign that one was left in `shell.rs` is a test that fails at default threads and passes alone), `managed.rs` if it must also run in the managed edition's build, otherwise `shell.rs`.

A file no root names is not compiled, and cargo says nothing about it. `cargo xtask ci --step shell-test-suites` reads the folder and the roots and fails on a file in no suite, a file in two, or a `mod` line with no file. It builds nothing, so it runs in every pull request's gate and in `lint.yml`.

A test that runs its own executable again, as `front_door`'s network-denied test does, passes `--exact` the full name, `<file>::<test>`.

## What the files share

`tests/support/` holds scenes, fixtures and stubs. Each root declares it once with `mod support;`, and a test file takes a part with `use crate::support::<part>;`. Before the suites, each file compiled its own copy of each part through a `#[path]` attribute, 87 copies in all.

`tests/support/harness.rs` holds the small helpers many files carried a copy of: `runner`, `housing`, `example`, `capture_path`, `screen`, `button`, `click_at`, `press`, `key_down`, `command`, `compose`, `said`, `about`, `painted`, `collect_text` and `near`. A file imports the ones it uses, under its own name for one where that differed (`use crate::support::harness::{button as button_at};`). It also holds `open_console` and `open_console_tab`: a console put away draws nothing, so no click on it opens it, and a test that wants one of its tabs opens it first by its key, or by the status band's run status while a field holds the keyboard, and then clicks the tab's name on its strip.

A helper went there when its copies were the same but for comments and layout: 229 copies of those sixteen, 1,645 lines. A copy that behaves differently from the shared one, a `scratch` that names its own folder or a `frame` at another window size, stays in its file. Unifying those would be rewriting tests, so they were left; before adding a helper to a new test file, look in the harness and in `scenes.rs` first.

`tests/support/scenes.rs` builds each own-files Protocol fixture (`data_file`, `data_file_with_nulls`, `own_files`) once per test process under `scratch()/templates/` and clones that folder and its working DuckDB database into a fresh trusted Protocol folder for every window, then adopts it through `MeridianApp::adopt_own_protocol` without re-running `arc`. `scene_for` also seeds `Descriptions` once per process (so a sweep does not spawn `arc describe` children per operation on every window's first frame), picks the first scene from the command's declared needs and context (using the 3-row `data_file_with_nulls` table without map coordinates ahead of California Housing, and remembering each command's winning scene per process), and `tests/menu_commands.rs` splits its menu sweep by `SceneKind` so nextest runs the scene groups side by side.

## The gate's steps and hosted shards

`xtask` enters a suite as one item per file, `<suite>::<file>`, read from the root's `mod` lines. Locally and at night a step holds every file of a suite and names the target. On a hosted shard of `test.yml`, the packer spreads a suite's files over the shards by the `target-seconds:` figures, and a shard holding part of a suite passes cargo-nextest a filter that names its files, anchored at the start of the test name.

`test.yml`'s `serial-targets:` line names the targets that run one test at a time: the `gpu` suite and brightfield-render's two device targets.

## Why the files were not moved into folders

The usual shape for one executable of many test files is a folder per suite, `tests/shell/main.rs` beside its modules. The files were left in `tests/` with the roots beside them, for three reasons: about 500 comments and docs cite a test by its path, and each would have changed; each file's relative `include_str!` paths would have changed; and every open branch that adds a test file would have conflicted. The executables are the same either way. Moving the files later is `git mv` and a path rewrite.

## What it measured

Measured on the Mac Studio on 11 December 2026, with other builds running beside each measurement, so read the ratios and not the seconds. Each build is `cargo test -p brightfield-shell --tests --no-run` in a build folder that already held the crate's dependencies.

| | Before | After |
|---|---|---|
| Test executables of the crate | 321 | 10 (three suites, the library's unit tests, the binaries' own) |
| Their size on disk | 105.2 GB | 3.3 GB |
| Build folder | 123.4 GB | 13.3 GB |
| First build of the tests | 332 s wall, 2,758 CPU s | 32 s wall, 96 CPU s |
| Rebuild after touching `src/lib.rs` | 391 s wall, 2,585 CPU s | 11 s wall, 64 CPU s |
| Rebuild after touching one test file | 19 s | 5 s |
| Lines of Rust under `tests/` | 215,590 | 214,546 |
| PNG baselines | 206 | 194 |
| Tests cargo-nextest lists | 3,428 | 3,419 |

The test count fell by nine: twelve snapshot tests left with their baselines and three assertion tests came in, the other facts joining tests that were already there. Before the baselines changed, the two builds listed the same 3,428 names, file for file.

## PNG baselines

`tests/snapshots/` holds 211 PNG baselines, compared by `egui_kittest` under `kittest.toml`'s thresholds.

A picture is the right way to hold a top-level surface in a theme, and a state whose point is the pixels: ink and colour, a mark's geometry, spacing, a crop. It is the wrong way to hold a fact the window can state, such as which controls are present, a row's words, or that a legend is absent. A test can assert those from the AccessKit tree, the drawn text, a rect or the app's own state, and such a test says what broke where a red picture only says that something moved.

So a new baseline is for a surface or a look. Its test asserts the facts first and takes the picture last, so a reader of a red image can tell whether a fact or only the ink moved. An existing baseline is not redrawn to make a change pass: a change that moves a picture shows the moved picture for review.

### The audit

In December 2026 each of the then 206 baselines was read against the test that draws it and given a verdict: keep, or replace with assertions. None was a duplicate of another. 187 were kept outright; of the 19 judged replaceable, the 12 whose facts could be asserted in full, in both themes, were replaced and their PNGs removed, each new assertion seen to fail with its fact broken, and 7 were kept for the reason the table gives. `protocol_steps_light` was since fixed to draw the Steps sheet and moved from `replace, kept` to `keep`. Baselines of views the window no longer draws have since been removed with their tests.

Things the audit saw and left alone:

- Four dark legend baselines (`legend_heatmap_density_dark`, `legend_hexbin_count_dark`, `legend_short_chart_dark`, `legend_short_diverging_dark`) draw a light chart inside dark chrome: their tests compose the spec with no theme and pass the theme only to the capture.
- Many baseline tests assert the picture alone, with their facts in a sibling test of the same file.

| Baseline | Drawn by | Verdict | What the picture holds |
|---|---|---|---|
| `rows_past_four_ends_dark` | `axis_vocabulary_rows_past.rs::the_count_at_each_of_the_four_ends_light_and_dark_baselines` | keep | The same in dark, in the dark warning ink. |
| `rows_past_four_ends_light` | `axis_vocabulary_rows_past.rs::the_count_at_each_of_the_four_ends_light_and_dark_baselines` | keep | One plot with a warning-ink triangle and count at each of the four axis ends, outside the data area. |
| `close_question_dark` | `close_question_baseline.rs::the_close_question_dark_baseline` | keep | The same in dark. |
| `close_question_light` | `close_question_baseline.rs::the_close_question_light_baseline` | keep | The close question's card over the dimmed window with the edited chart behind it: file, edit list, three answers with key chips. |
| `column_explorer_categorical_dark` | `column_explorer_baseline.rs::a_categorical_card_dark_baseline` | keep | The same in dark. |
| `column_explorer_categorical_light` | `column_explorer_baseline.rs::a_categorical_card_light_baseline` | keep | The right rail's Columns tab with `region`'s card open: the tinted header strip, ten value rows, each a proportional bar, count and share, then a hatched `Other (2 values)` row and a `NULL` row. |
| `column_explorer_closed_dark` | `column_explorer_baseline.rs::the_closed_list_dark_baseline` | keep | The same in dark. |
| `column_explorer_closed_light` | `column_explorer_baseline.rs::the_closed_list_light_baseline` | keep | The right rail's Columns tab over five columns with every row closed: tab strip, filter box, `Examples`, sort words, and each row's glyph, name, picture (the histograms in their family's stroke ink), summary and share. |
| `column_explorer_numeric_dark` | `column_explorer_baseline.rs::a_numeric_card_dark_baseline` | keep | The same in dark. |
| `column_explorer_numeric_light` | `column_explorer_baseline.rs::a_numeric_card_light_baseline` | keep | `reading`'s card open: the scale switch, step histogram with gridlines and a dashed zero line (the range spans zero), rug, quartile ladder and nine statistics. |
| `column_explorer_temporal_dark` | `column_explorer_baseline.rs::a_temporal_card_dark_baseline` | keep | The same in dark. |
| `column_explorer_temporal_light` | `column_explorer_baseline.rs::a_temporal_card_light_baseline` | keep | `day`'s card open: the date histogram, its span in words and seven quantiles. |
| `column_explorer_words_dark` | `column_explorer_baseline.rs::a_card_in_words_dark_baseline` | keep | The same in dark. |
| `column_explorer_words_light` | `column_explorer_baseline.rs::a_card_in_words_light_baseline` | keep | An all-null column's card: the header strip and `Every row is null` in place of a picture. |
| `column_header_type_dark` | `column_header_type.rs::compact_band_dark_baseline` | keep | The same in dark, with the dark tints. |
| `column_header_type_light` | `column_header_type.rs::compact_band_light_baseline` | keep | Two compact header cells: mail icon, name, `Email Address` title, validity bar and count on the type-tinted ground; and an unlabelled one with the text icon. |
| `dashboard_dark` | `dashboard_baseline.rs::the_generated_dashboard_dark_baseline` | keep | The same Chart view in dark, the theme's ink over map, grid and chrome. |
| `dashboard_light` | `dashboard_baseline.rs::the_generated_dashboard_light_baseline` | keep | Whole window at 1662x916 after opening Chart (`⌥⌘C`) on a data file: hero point map with region outlines at the canvas's full width, a few of its rows with their compact header band beneath, and the Columns tab at the right with three linked cards open. |
| `grid_view_dark` | `dashboard_baseline.rs::the_grid_view_dark_baseline` | keep | The same grid view in dark. |
| `grid_view_light` | `dashboard_baseline.rs::the_grid_view_light_baseline` | keep | Whole window at 1440x900 with the grid as the canvas's only pane: compact header band beside the open right rail and List Protocol spine (on-canvas bar on the table row, no redundant `grid` sub-row). |
| `data_grid_dark` | `data_grid.rs::data_grid_dark_snapshot` | keep | The same in dark. |
| `data_grid_light` | `data_grid.rs::data_grid_light_snapshot` | keep | The grid pane's own golden: header, dense rows, zebra stripes, right-aligned numbers, footer. |
| `door_tree_dark` | `door_tree.rs::door_tree_dark_surface` | keep | The same in dark. |
| `door_tree_light` | `door_tree.rs::door_tree_light_surface` | keep | The door over a Protocols folder: nested groups with folder glyphs, indentation, each Protocol with its small spine. |
| `door_tree_recents_dark` | `door_tree.rs::door_tree_recents_dark_surface` | keep | The same in dark. |
| `door_tree_recents_light` | `door_tree.rs::door_tree_recents_light_surface` | keep | The same door with two recents, so both lists and their headings are drawn. |
| `editor_dark` | `editor_snapshot.rs::editor_dark_snapshot` | keep | The same in dark. |
| `editor_light` | `editor_snapshot.rs::editor_light_snapshot` | keep | The code surface's syntax ink per token kind, gutter numbers and foot, editable. |
| `editor_readonly_dark` | `editor_snapshot.rs::editor_readonly_dark_snapshot` | keep | The same in dark. |
| `editor_readonly_light` | `editor_snapshot.rs::editor_readonly_light_snapshot` | keep | The read-only treatment: the fill change and the "read-only" foot note. |
| `front_door_dark` | `front_door.rs::front_door_dark_surface` | keep | The same in dark, with the dark thumbnails. |
| `front_door_light` | `front_door.rs::front_door_light_surface` | keep | The first-run front door: the buttons with Open a file filled, the map drawn live over its row of tiles, and what will stand under `Your Protocols`. |
| `front_door_return_dark` | `front_door.rs::front_door_return_dark_surface` | keep | The same in dark. |
| `front_door_return_light` | `front_door.rs::front_door_return_light_surface` | keep | The returning door: three recents, each with its small spine, its name and how it stands, beside the map and its tiles. |
| `gallery_activity_switcher_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The activity switcher specimen in this theme. (judged as class, PNG not opened) |
| `gallery_activity_switcher_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The activity switcher specimen in this theme. (judged as class, PNG not opened) |
| `gallery_distribution_bar_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | Histogram and category bars with missing and rest segments, captions under each. (other theme viewed) |
| `gallery_distribution_bar_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | Histogram and category bars with missing and rest segments, captions under each. (PNG viewed) |
| `gallery_field_row_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The field row specimen in this theme. (judged as class, PNG not opened) |
| `gallery_field_row_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The field row specimen in this theme. (judged as class, PNG not opened) |
| `gallery_focus_ring_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The focus ring's stroke, radius and colour beside a button. (PNG viewed) |
| `gallery_focus_ring_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The focus ring's stroke, radius and colour beside a button. (other theme viewed) |
| `gallery_icon_set_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | Six icons at their stroke weight with names under them. (other theme viewed) |
| `gallery_icon_set_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | Six icons at their stroke weight with names under them. (PNG viewed) |
| `gallery_inspector_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The inspector specimen in this theme. (judged as class, PNG not opened) |
| `gallery_inspector_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The inspector specimen in this theme. (judged as class, PNG not opened) |
| `gallery_key_chip_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The key chip's frame, lip and monospace glyph. (judged as class, PNG not opened) |
| `gallery_key_chip_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The key chip's frame, lip and monospace glyph. (judged as class, PNG not opened) |
| `gallery_key_tip_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The key tip specimen in this theme. (judged as class, PNG not opened) |
| `gallery_key_tip_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The key tip specimen in this theme. (judged as class, PNG not opened) |
| `gallery_list_row_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | Three icon rows, the middle one washed with the accent bar. (PNG viewed) |
| `gallery_list_row_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | Three icon rows, the middle one washed with the accent bar. (PNG viewed) |
| `gallery_menu_item_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The menu item specimen in this theme. (judged as class, PNG not opened) |
| `gallery_menu_item_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The menu item specimen in this theme. (judged as class, PNG not opened) |
| `gallery_modal_chrome_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The modal card: border, radius, shadow, title row, button, footer key chip. (PNG viewed) |
| `gallery_modal_chrome_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The modal card: border, radius, shadow, title row, button, footer key chip. (other theme viewed) |
| `gallery_pane_header_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The pane header specimen in this theme. (judged as class, PNG not opened) |
| `gallery_pane_header_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The pane header specimen in this theme. (judged as class, PNG not opened) |
| `gallery_picker_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The picker specimen in this theme. (judged as class, PNG not opened) |
| `gallery_picker_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The picker specimen in this theme. (judged as class, PNG not opened) |
| `gallery_popover_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The popover specimen in this theme. (judged as class, PNG not opened) |
| `gallery_popover_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The popover specimen in this theme. (judged as class, PNG not opened) |
| `gallery_query_line_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The query line specimen in this theme. (judged as class, PNG not opened) |
| `gallery_query_line_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The query line specimen in this theme. (judged as class, PNG not opened) |
| `gallery_reason_popover_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The reason popover specimen in this theme. (judged as class, PNG not opened) |
| `gallery_reason_popover_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The reason popover specimen in this theme. (judged as class, PNG not opened) |
| `gallery_ribbon_row_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The ribbon row specimen in this theme. (judged as class, PNG not opened) |
| `gallery_ribbon_row_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The ribbon row specimen in this theme. (judged as class, PNG not opened) |
| `gallery_ribbon_tabs_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The ribbon tabs specimen in this theme. (judged as class, PNG not opened) |
| `gallery_ribbon_tabs_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The ribbon tabs specimen in this theme. (judged as class, PNG not opened) |
| `gallery_run_status_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The run status specimen in this theme. (judged as class, PNG not opened) |
| `gallery_run_status_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The run status specimen in this theme. (judged as class, PNG not opened) |
| `gallery_section_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The section specimen in this theme. (judged as class, PNG not opened) |
| `gallery_section_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The section specimen in this theme. (judged as class, PNG not opened) |
| `gallery_status_pill_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The status pill specimen in this theme. (judged as class, PNG not opened) |
| `gallery_status_pill_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The status pill specimen in this theme. (judged as class, PNG not opened) |
| `gallery_status_rail_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The status band: predicate text left, load state right, in the band's inks. (PNG viewed) |
| `gallery_status_rail_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The status band: predicate text left, load state right, in the band's inks. (other theme viewed) |
| `gallery_step_mark_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | Five step marks (ring, half, dot, diamond, target) in their status colours, one selected. (other theme viewed) |
| `gallery_step_mark_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | Five step marks (ring, half, dot, diamond, target) in their status colours, one selected. (PNG viewed) |
| `gallery_step_row_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The step row specimen in this theme. (judged as class, PNG not opened) |
| `gallery_step_row_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The step row specimen in this theme. (judged as class, PNG not opened) |
| `gallery_teaching_message_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | A teaching line: primary and muted ink with an inline key chip. (other theme viewed) |
| `gallery_teaching_message_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | A teaching line: primary and muted ink with an inline key chip. (PNG viewed) |
| `gallery_vertical_tab_dark` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The vertical tab specimen in this theme. (judged as class, PNG not opened) |
| `gallery_vertical_tab_light` | `gallery_gate.rs::every_gated_component_has_light_and_dark_goldens` | keep | The vertical tab specimen in this theme. (judged as class, PNG not opened) |
| `geo_quantile_dark` | `geo_quantile_baseline.rs::the_quartile_choropleth_dark_baseline` | keep | The same choropleth and legend in dark. |
| `geo_quantile_light` | `geo_quantile_baseline.rs::the_quartile_choropleth_light_baseline` | keep | Whole window at 1032x660 over `examples/geo-quantile.yaml`: four region fills in the quantile ramp and the stepped legend with five edge labels. |
| `graph_fit_names_dark` | `graph_fit_baseline.rs::a_fitted_graph_names_its_nodes_in_dark` | keep | Whole window at 1440x900 with the `edgar_gleif` graph fully open, fitted and flowing down, over a run in which one step failed: each node as its name on a plane tinted by how its step ran, names on two lines or cut in the middle. |
| `graph_fit_names_light` | `graph_fit_baseline.rs::a_fitted_graph_names_its_nodes_in_light` | keep | The same graph and run in light, flowing across. |
| `graph_fit_stages_light` | `graph_fit_baseline.rs::a_fitted_graph_too_small_for_names_shows_its_stages` | keep | The same graph and run in a 900x700 window: one tinted shape per stage, every stage name drawn over the shapes it overlaps, and the ring round the selected node's stage. |
| `graph_picked_step_dark` | `step_pane_baseline.rs::graph_picked_step_light_and_dark_baselines` | keep | The same picked-step graph in dark, with focus-ink part borders, tinted part planes, highlighted edges, and the unfolded Step section. |
| `graph_picked_step_light` | `step_pane_baseline.rs::graph_picked_step_light_and_dark_baselines` | keep | Whole window at 1440x900 on a multi-step Protocol graph with `rollup` picked via `s`: `AssetInk` highlights on `raw_items`, `load`, and `summary` and their edges, unfolded Step section with `Reads` and `Writes` rows and no `Address` or `y` hint. |
| `legend_channels_domains_dark` | `legend_channels_baseline.rs::legends_from_domains_alone_dark_baseline` | keep | The same page in dark. |
| `legend_channels_domains_light` | `legend_channels_baseline.rs::legends_from_domains_alone_light_baseline` | keep | A page of plots that hold no mark, each drawing its legends from the domain it sets: colour swatches, rows of shapes, opacity ramps, colour ramps and colour steps, with a second legend beside each plot and for it. |
| `legend_channels_right_dark` | `legend_channels_baseline.rs::three_legends_at_a_plots_right_dark_baseline` | keep | The same in dark, where the opacity ramp and the shapes wear the dark page's ink. |
| `legend_channels_right_light` | `legend_channels_baseline.rs::three_legends_at_a_plots_right_light_baseline` | keep | A plot of dots with a colour legend, an opacity ramp and a row for each shape stacked in the band at its right. |
| `legend_hero_diverging_dark` | `legend_baseline.rs::the_diverging_hero_legend_dark_baseline` | keep | The same in dark, where the ramp's midpoint ink differs (dark middle rather than white). |
| `legend_hero_diverging_light` | `legend_baseline.rs::the_diverging_hero_legend_light_baseline` | keep | Red to blue diverging ramp with the pivot label (18) at its middle, and the dots in the diverging inks. |
| `legend_hero_with_item_dark` | `legend_baseline.rs::the_coloured_hero_with_the_legend_item_dark_baseline` | keep | The same in dark: ramp and dot ink on the dark ground. |
| `legend_hero_with_item_light` | `legend_baseline.rs::the_coloured_hero_with_the_legend_item_light_baseline` | keep | Whole window, hero point map coloured by `reading` with the vertical viridis ramp, name and ends in the band at its right. |
| `legend_hero_without_item_dark` | `legend_baseline.rs::the_coloured_hero_without_the_legend_item_dark_baseline` | replaced by assertions, PNG removed | The same absence in dark. |
| `legend_hero_without_item_light` | `legend_baseline.rs::the_coloured_hero_without_the_legend_item_light_baseline` | replaced by assertions, PNG removed | Whole window, the same coloured hero with no legend and the plot at full width. |
| `legend_hero_below_dark` | `legend_below_baseline.rs::the_coloured_hero_with_its_legend_below_dark_baseline` | keep | The same in dark. |
| `legend_hero_below_light` | `legend_below_baseline.rs::the_coloured_hero_with_its_legend_below_light_baseline` | keep | Whole window, the hero with the horizontal ramp, name and ends in a band under the plot and nothing at its right. |
| `legend_ring_below_dark` | `legend_ring_baseline.rs::the_ring_below_dark_baseline` | keep | The same in dark. |
| `legend_ring_below_light` | `legend_ring_baseline.rs::the_ring_below_light_baseline` | keep | Whole window with the shelf's colour list open and the focus ring round the horizontal legend under the plot. |
| `legend_ring_right_rows_dark` | `legend_ring_baseline.rs::the_ring_at_the_right_on_rows_dark_baseline` | keep | The same in dark. |
| `legend_ring_right_rows_light` | `legend_ring_baseline.rs::the_ring_at_the_right_on_rows_light_baseline` | keep | Ring round the legend at the hero's right, inside the hero's pane, with a few of the chart's rows beneath it. |
| `legend_short_chart_dark` | `legend_short_chart.rs::the_short_chart_legend_dark_baseline` | keep | Dark chrome round the same light-ground short chart (see Notes). |
| `legend_short_chart_light` | `legend_short_chart.rs::the_short_chart_legend_light_baseline` | keep | A chart 120 tall whose ramp is shortened to fit the band, with both end labels inside it. |
| `legend_short_diverging_dark` | `legend_short_chart.rs::the_short_diverging_chart_legend_dark_baseline` | keep | Dark chrome round the same light-ground chart (see Notes). |
| `legend_short_diverging_light` | `legend_short_chart.rs::the_short_diverging_chart_legend_light_baseline` | keep | The short chart with a diverging ramp and its pivot label still drawn between the ends. |
| `legend_heatmap_density_dark` | `legend_transform_baseline.rs::the_heatmap_legend_dark_baseline` | keep | Dark chrome round the same chart, which is drawn on a light ground (see Notes). |
| `legend_heatmap_density_light` | `legend_transform_baseline.rs::the_heatmap_legend_light_baseline` | keep | Heatmap raster with the blues ramp and the word `density` over it at the plot's right. |
| `legend_hexbin_count_dark` | `legend_transform_baseline.rs::the_hexbin_legend_dark_baseline` | keep | Dark chrome round the same light-ground chart (see Notes). |
| `legend_hexbin_count_light` | `legend_transform_baseline.rs::the_hexbin_legend_light_baseline` | keep | Hexagon marks with the blues ramp and the word `count` over it. |
| `mark_options_dark` | `mark_options.rs::mark_options_dark_baseline` | keep | The same three plots in dark. |
| `mark_options_light` | `mark_options.rs::mark_options_light_baseline` | keep | Whole window at 1392x560 over an inline spec: sqrt-sized translucent bubbles with offset labels, inset bars and inset cells with white value text. |
| `specialist_marks_dark` | `specialist_marks_baseline.rs::the_specialist_marks_dark_baseline` | keep | The same page in dark. |
| `specialist_marks_light` | `specialist_marks_baseline.rs::the_specialist_marks_light_baseline` | keep | Whole window over `examples/specialist-marks.yaml`: a waffle, a Voronoi diagram under hulls, wind vectors, a line density, portraits cut to a circle, and a globe with its grid. |
| `spine_model_first_dark` | `navigator_spine.rs::spine_model_first_dark_surface` | keep | The same in dark. |
| `spine_model_first_light` | `navigator_spine.rs::spine_model_first_light_surface` | keep | The star's rail in List width, as a short Protocol's plain list: the step count with Graph and the list's menu, no stage headings, an ingest drawer under each table, and the `model` row, whole and unclipped. |
| `outline_list_inc_dark` | `outline_list.rs::the_list_with_inc_typed_dark_matches_its_baseline` | keep | The whole column list with `inc` typed: caret and focus underline in the query line, the match above a divider, rugs, the query-mode foot chips. |
| `outline_list_inc_light` | `outline_list.rs::the_list_with_inc_typed_light_matches_its_baseline` | keep | The whole column list with `inc` typed: caret and focus underline in the query line, the match above a divider, rugs, the query-mode foot chips. |
| `outline_list_mixed_dark` | `outline_list.rs::the_list_with_one_numeric_row_among_others_dark_matches_its_baseline` | keep | The list over a table of mixed types: one row with a rug beside three with type words, right-aligned in the same column. |
| `outline_list_mixed_light` | `outline_list.rs::the_list_with_one_numeric_row_among_others_light_matches_its_baseline` | keep | The list over a table of mixed types: one row with a rug beside three with type words, right-aligned in the same column. |
| `outline_list_rest_dark` | `outline_list.rs::the_list_at_rest_dark_matches_its_baseline` | keep | The whole column list at rest: head, tab strip, query line, nine rows with rugs, cursor bar and wash, key-chip foot. |
| `outline_list_rest_light` | `outline_list.rs::the_list_at_rest_light_matches_its_baseline` | keep | The whole column list at rest: head, tab strip, query line, nine rows with rugs, cursor bar and wash, key-chip foot. |
| `outline_list_settings_dark` | `outline_list.rs::the_settings_list_dark_matches_its_baseline` | keep | The whole settings tab: set rows (full ink, dot), auto rows (muted, ring), divider, help sentence, foot. |
| `outline_list_settings_light` | `outline_list.rs::the_settings_list_light_matches_its_baseline` | keep | The whole settings tab: set rows (full ink, dot), auto rows (muted, ring), divider, help sentence, foot. |
| `shelf_settings_chips_dark` | `outline_list.rs::the_cursors_row_with_its_chips_dark_matches_its_baseline` | keep | The cursor on a set scale row: the two arrow chips drawn at the trailing edge beside the dot. |
| `shelf_settings_chips_light` | `outline_list.rs::the_cursors_row_with_its_chips_light_matches_its_baseline` | keep | The cursor on a set scale row: the two arrow chips drawn at the trailing edge beside the dot. |
| `shelf_settings_found_dark` | `outline_list.rs::a_by_name_row_found_by_its_query_dark_matches_its_baseline` | keep | The settings tab with a query typed: one by-name row (`ticks 5 auto`, ring), its sentence, and the short query-mode foot. |
| `shelf_settings_found_light` | `outline_list.rs::a_by_name_row_found_by_its_query_light_matches_its_baseline` | keep | The settings tab with a query typed: one by-name row (`ticks 5 auto`, ring), its sentence, and the short query-mode foot. |
| `shelf_settings_muted_dark` | `outline_list.rs::a_muted_row_with_its_reason_dark_matches_its_baseline` | keep | A muted by-name row: muted name and value, the amber warning triangle in the dot's place, a two-line monospace reason inside the row. |
| `shelf_settings_muted_light` | `outline_list.rs::a_muted_row_with_its_reason_light_matches_its_baseline` | keep | A muted by-name row: muted name and value, the amber warning triangle in the dot's place, a two-line monospace reason inside the row. |
| `shelf_settings_scale_band_dark` | `outline_list.rs::a_scale_row_over_an_axis_of_names_dark_matches_its_baseline` | keep | A scale row at Brightfield's own value (`band`, muted, auto, ring, no chips under the cursor) above a head row muted with a wrapped reason. |
| `shelf_settings_scale_band_light` | `outline_list.rs::a_scale_row_over_an_axis_of_names_light_matches_its_baseline` | keep | A scale row at Brightfield's own value (`band`, muted, auto, ring, no chips under the cursor) above a head row muted with a wrapped reason. |
| `shelf_settings_scale_log_dark` | `outline_list.rs::a_scale_row_stepped_to_log_dark_matches_its_baseline` | replaced by assertions, PNG removed | Settings tab over a linear axis with `xScale: log`, cursor on the title row: scale reads `log` in full ink with a dot and no chips. |
| `shelf_settings_scale_log_light` | `outline_list.rs::a_scale_row_stepped_to_log_light_matches_its_baseline` | replaced by assertions, PNG removed | Settings tab over a linear axis with `xScale: log`, cursor on the title row: scale reads `log` in full ink with a dot and no chips. |
| `shelf_settings_scale_time_dark` | `outline_list.rs::a_scale_row_over_an_axis_of_dates_dark_matches_its_baseline` | replace, kept: the date format sample it shows is asserted nowhere | The same scene as `shelf_settings_scale_band_*` with different words: `time`, the date-range reason, a date format sample, the foot naming time. |
| `shelf_settings_scale_time_light` | `outline_list.rs::a_scale_row_over_an_axis_of_dates_light_matches_its_baseline` | replace, kept: the date format sample it shows is asserted nowhere | The same scene as `shelf_settings_scale_band_*` with different words: `time`, the date-range reason, a date format sample, the foot naming time. |
| `point_map_dark` | `point_map_baseline.rs::the_point_map_dashboard_dark_baseline` | keep | The same Chart view in dark, backdrop in the dark land tone. |
| `point_map_light` | `point_map_baseline.rs::the_point_map_dashboard_light_baseline` | keep | Whole window at 1662x916 after opening Chart (`⌥⌘C`): hero point map with the countries backdrop filling the plot behind eight dots, its rows in three columns beneath, and the Columns tab at the right with one linked card open. |
| `preferences_dark` | `dark_appearance.rs::system_dark_appearance_preferences_modal_baseline` | keep | Whole window started under `Appearance::System` with OS dark theme, showing dark chrome, hero map, data grid, and the Preferences modal with the Appearance segmented control (`System` selected). |
| `shelf_band_marked_dark` | `shelf_band.rs::the_band_with_a_scale_and_a_value_set_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_band_marked_light` | `shelf_band.rs::the_band_with_a_scale_and_a_value_set_light_matches_its_baseline` | keep | The set-value dot after "x axis · log" and after "y axis": its size, antialiasing and place on the mono line. |
| `shelf_band_preview_dark` | `shelf_band.rs::the_x_cell_open_and_previewing_a_column_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_band_preview_light` | `shelf_band.rs::the_x_cell_open_and_previewing_a_column_light_matches_its_baseline` | keep | The open x cell: the active tab bar along the foot, the previewed name muted, the word "preview". |
| `shelf_band_rest_dark` | `shelf_band.rs::the_band_at_rest_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_band_rest_light` | `shelf_band.rs::the_band_at_rest_light_matches_its_baseline` | keep | The whole shelf band on the neutral header ground: four cells, key caps, words, chevrons, dividers. |
| `shelf_fallback_card_dark` | `shelf_fallback.rs::the_card_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_fallback_card_light` | `shelf_fallback.rs::the_card_light_matches_its_baseline` | keep | The floating card hung from the cell: 0.5 px warm surface ring, panel radius, diffused overlay shadow, the column list with its distribution strips. |
| `shelf_fallback_settings_card_dark` | `shelf_fallback.rs::the_settings_card_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_fallback_settings_card_light` | `shelf_fallback.rs::the_settings_card_light_matches_its_baseline` | keep | The card turned to settings at its 320 width: a row of each state (auto ring, set dot) inside the card's frame, the foot wrapped to the wider card. |
| `shelf_dots_sized_by_a_column` | `shelf_label_and_size.rs::dots_sized_by_a_third_column_baseline` | keep | The composed scatter plot (`date` against `temp_max`) with dots sized by `wind` on a square-root scale. |
| `shelf_label_over_bars` | `shelf_label_and_size.rs::a_value_over_each_bar_baseline` | keep | The composed vertical bar chart of each weather's average `wind` with the rounded figure (`3.67`, `4.6`, `2.9`) standing clear above each bar, including the tallest. |
| `shelf_label_over_bars_across` | `shelf_label_and_size.rs::a_value_past_each_bar_across_baseline` | keep | The composed horizontal bar chart of each weather's average `wind` with the rounded figure (`2.9`, `4.6`, `3.67`) standing past each bar's right end, including the longest. |
| `shelf_settings_colour_domain_row_dark` | `shelf_settings_colour.rs::colours_domain_row_dark_matches_its_baseline` | replace, kept: the row's drawn text and ink are not asserted yet | The same in dark. |
| `shelf_settings_colour_domain_row_light` | `shelf_settings_colour.rs::colours_domain_row_light_matches_its_baseline` | replace, kept: the row's drawn text and ink are not asserted yet | One row found by typing "dom": "auto · 0 to 10" muted, the auto word, chips and a ring. |
| `shelf_settings_colour_scale_diverging_dark` | `shelf_settings_colour.rs::colours_scale_row_diverging_dark_matches_its_baseline` | replaced by assertions, PNG removed | The same in dark. |
| `shelf_settings_colour_scale_diverging_light` | `shelf_settings_colour.rs::colours_scale_row_diverging_light_matches_its_baseline` | replaced by assertions, PNG removed | Scale row under the cursor reading "diverging 3.47" with the pivot muted and the two chips. |
| `shelf_settings_colour_scale_pivot_field_dark` | `shelf_settings_colour.rs::colours_scale_row_pivot_field_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_settings_colour_scale_pivot_field_light` | `shelf_settings_colour.rs::colours_scale_row_pivot_field_light_matches_its_baseline` | keep | The only picture of a field sharing its row with the value word: sunken field, focus rule and caret after "diverging". |
| `shelf_settings_colour_scheme_dark` | `shelf_settings_colour.rs::colours_scheme_row_with_its_strip_dark_matches_its_baseline` | keep | The same panel in dark. |
| `shelf_settings_colour_scheme_diverging_strip_dark` | `shelf_settings_colour.rs::colours_scheme_row_diverging_strip_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_settings_colour_scheme_diverging_strip_light` | `shelf_settings_colour.rs::colours_scheme_row_diverging_strip_light_matches_its_baseline` | keep | Scheme row on a diverging scale: the blue-red pair and rdbu ramps, the pair ringed, the value cut to "blue-..." beside auto and the chips. |
| `shelf_settings_colour_scheme_light` | `shelf_settings_colour.rs::colours_scheme_row_with_its_strip_light_matches_its_baseline` | keep | Colour's settings panel with the cursor on scheme: the blues ramp, the strip of four gradient ramps and the focus ring. |
| `shelf_settings_format_custom_file_dark` | `shelf_settings_format.rs::the_format_row_on_a_files_custom_dark_matches_its_baseline` | replaced by assertions, PNG removed | The same in dark. |
| `shelf_settings_format_custom_file_light` | `shelf_settings_format.rs::the_format_row_on_a_files_custom_light_matches_its_baseline` | replaced by assertions, PNG removed | The format row reading "custom" with the sample "$35,000.00", no chips, and an eight-line foot. |
| `shelf_settings_format_custom_open_dark` | `shelf_settings_format.rs::the_format_custom_field_open_dark_matches_its_baseline` | replace, kept: the open field's foot sentence is not asserted yet | The same in dark. |
| `shelf_settings_format_custom_open_light` | `shelf_settings_format.rs::the_format_custom_field_open_light_matches_its_baseline` | replace, kept: the open field's foot sentence is not asserted yet | The format row's field open on ",d", selected, with the field's own foot and the Enter and Esc keys. |
| `shelf_settings_format_short_dark` | `shelf_settings_format.rs::the_format_row_on_short_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_settings_format_short_light` | `shelf_settings_format.rs::the_format_row_on_short_light_matches_its_baseline` | keep | The format row on a preset: name, sample in muted mono, chips, filled dot, and the six-line foot. |
| `shelf_settings_range_auto_dark` | `shelf_settings_range.rs::the_range_row_on_auto_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_settings_range_auto_light` | `shelf_settings_range.rs::the_range_row_on_auto_light_matches_its_baseline` | keep | The x axis settings panel at rest, cursor on range: every row at auto with muted values, the auto word and rings. |
| `shelf_settings_range_open_dark` | `shelf_settings_range.rs::the_range_fields_open_on_the_low_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_settings_range_open_light` | `shelf_settings_range.rs::the_range_fields_open_on_the_low_light_matches_its_baseline` | keep | The two sunken fields with the low selected: selection wash, focus rule under one field only, the dash between. |
| `shelf_settings_range_past_dark` | `shelf_settings_range.rs::the_range_row_with_a_count_past_one_end_dark_matches_its_baseline` | keep | The same in dark, amber on the dark row. |
| `shelf_settings_range_past_light` | `shelf_settings_range.rs::the_range_row_with_a_count_past_one_end_light_matches_its_baseline` | keep | The count "142" and its triangle in warning ink beside the high end, and the foot's extra sentence. |
| `shelf_settings_range_set_dark` | `shelf_settings_range.rs::the_range_row_on_a_files_two_ends_dark_matches_its_baseline` | replaced by assertions, PNG removed | The same in dark. |
| `shelf_settings_range_set_light` | `shelf_settings_range.rs::the_range_row_on_a_files_two_ends_light_matches_its_baseline` | replaced by assertions, PNG removed | The range row reading the file's "0 to 20000" in full ink with a filled dot and no auto word. |
| `shelf_settings_ticks_refused_dark` | `shelf_settings_typed.rs::a_refused_count_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_settings_ticks_refused_light` | `shelf_settings_typed.rs::a_refused_count_light_matches_its_baseline` | keep | A refused field: the row grown to hold the two-line mono refusal under the field, inside the cursor's band. |
| `shelf_settings_title_field_dark` | `shelf_settings_typed.rs::the_title_field_open_dark_matches_its_baseline` | keep | The same in dark. |
| `shelf_settings_title_field_light` | `shelf_settings_typed.rs::the_title_field_open_light_matches_its_baseline` | keep | The canonical open field: sunken, ruled in focus ink, selection wash behind "population", caret, the row's ring kept. |
| `chrome_dark` | `snapshot.rs::chrome_dark_snapshot` | keep | The same sheet in dark. |
| `chrome_light` | `snapshot.rs::chrome_light_snapshot` | keep | The design bridge's sheet: fonts, widget ink, swatches, slider, checkbox, button. |
| `four_square_dark` | `snapshot.rs::four_square_dark_snapshot` | keep | The same in dark. |
| `four_square_light` | `snapshot.rs::four_square_light_snapshot` | keep | A new chart's suggestions (drawn chart thumbnails) at the full width of the canvas under the shelf, the Columns tab at the right. |
| `step_pane_sql_split_dark` | `step_pane_baseline.rs::step_pane_sql_split_light_and_dark_baselines` | keep | The same `StepPane` SQL split in dark, showing the active clause wash, expression tint, the result sheet with its CTE chips and live grid, and unfolded Step inspector. |
| `step_pane_sql_split_light` | `step_pane_baseline.rs::step_pane_sql_split_light_and_dark_baselines` | keep | Whole window at 1440x900 with `rollup` open in `StepPane`: editable SQL editor with `regional` CTE selected, active clause wash and expression highlight, the sheet under it headed `What regional makes` with its row count, CTE chips (`regional`, `totals`, `final SELECT`) and live grid, and unfolded Step section. |
| `step_values_dark` | `snapshot.rs::step_values_dark_snapshot` | keep | The same in dark. |
| `step_values_light` | `snapshot.rs::step_values_light_snapshot` | keep | The inspector's Step section with arc's values for a umap step: sliders with their default marks, range ends, the metric chips, reads and writes. |
| `step_values_narrow` | `snapshot.rs::step_values_narrow_snapshot` | keep | The same section with the rail dragged to its minimum width: wrapped text, sliders still inside the rail, the section scrolling. |
| `sources_browser_canvas_dark` | `sources_browser_view.rs::the_sources_browser_on_a_folders_canvas_dark_baseline` | keep | The same in dark. |
| `sources_browser_canvas_light` | `sources_browser_view.rs::the_sources_browser_on_a_folders_canvas_light_baseline` | keep | A folder's canvas: the two table boxes with the drawn join curve, one accepted and one proposed join, cursor on the second. |
| `sources_browser_csv_dark` | `sources_browser_view.rs::the_sources_browser_on_a_csv_dark_baseline` | keep | The same in dark. |
| `sources_browser_csv_light` | `sources_browser_view.rs::the_sources_browser_on_a_csv_light_baseline` | keep | The whole Add sources sheet on a CSV: three panes, cursor wash, dimmed unreadable file, preview rows, key foot. |
| `protocol_cte_dark` | `surfaces.rs::protocol_cte_dark_surface` | keep | The same fold in dark. |
| `protocol_cte_light` | `surfaces.rs::protocol_cte_light_surface` | keep | The DAG with the CTE fold open on `sec_entities` (extra `ck`/`tk` nodes, re-laid edges), which only pixels can see. |
| `protocol_dark` | `surfaces.rs::protocol_dark_surface` | keep | The same in dark, the DAG raster's ink included (the white-sheet regression it was drawn for). |
| `protocol_light` | `surfaces.rs::protocol_light_surface` | keep | Whole Protocol window over the crosswalk fixture: the title band with its stage tabs, the spine rail, the graph (nodes, edges, selection) and the inspector as sheets on the frame, the Run log open in the sheet under them, and the status band. |
| `protocol_steps_light` | `surfaces.rs::protocol_steps_light_surface` | keep | The Protocol window after shift-S: the Steps sheet rendered on the canvas with its "Steps" head, six columns, row wash on the cursor row, and the sheet's status lead in the status band. |
| `shell_dark` | `surfaces.rs::shell_dark_surface` | keep | The same window in dark, including the chart raster composed in dark. |
| `shell_light` | `surfaces.rs::shell_light_surface` | keep | Whole window booted on a composed dashboard: the title band with its stage tabs, the navigator, the canvas with the Vello chart raster and the inspector as sheets on the frame, the Run log open in the sheet under them, and the status band. |
| `shell_palette_open_dark` | `surfaces.rs::shell_palette_open_dark_surface` | keep | The same overlay in dark. |
| `shell_palette_open_light` | `surfaces.rs::shell_palette_open_light_surface` | keep | The command palette open over the chart: scrim, card, greyed rows with their reasons, key chips, foot. |
| `typed_formats_dark` | `typed_formats_baseline.rs::light_and_dark_pngs_match` | keep | The same composed in dark. |
| `typed_formats_light` | `typed_formats_baseline.rs::light_and_dark_pngs_match` | keep | The generated dashboard through the chart renderer alone: seven tiles with scaled axis, unit titles and formatted ticks, none of it in the accessibility tree. |
| `typed_grid_dark` | `typed_formats_grid.rs::typed_grid_dark_snapshot` | replaced by assertions, PNG removed | The same in dark. |
| `typed_grid_light` | `typed_formats_grid.rs::typed_grid_light_snapshot` | replaced by assertions, PNG removed | The grid pane over four rows: unit in two headers, formatted money and percentage cells, two date columns, footer. |
| `typed_sql_palette_dark` | `typed_sql_baseline.rs::typed_sql_palette_dark_surface` | keep | The same in dark. |
| `typed_sql_palette_light` | `typed_sql_baseline.rs::typed_sql_palette_light_surface` | keep | Whole window with the statement card open over the canvas with no scrim, and the grid previewing the statement's first page. |
| `typed_sql_spine_dark` | `typed_sql_baseline.rs::typed_sql_spine_dark_surface` | keep | The same in dark. |
| `typed_sql_spine_light` | `typed_sql_baseline.rs::typed_sql_spine_light_surface` | keep | Whole window after Cmd+Enter: the kept step's row in the spine reading `not recorded`, its grid, and the Columns tab listing its two columns. |
| `versions_panel_dark` | `versions_panel.rs::the_versions_panel_dark_baseline` | keep | The same in dark. |
| `versions_panel_light` | `versions_panel.rs::the_versions_panel_light_baseline` | keep | The Versions panel at 236 high over four versions: caption line, four-column table, zebra rows, under the map. |
| `versions_step_back_dark` | `versions_step_back.rs::the_versions_cursor_dark_baseline` | keep | The same in dark. |
| `versions_step_back_light` | `versions_step_back.rs::the_versions_cursor_light_baseline` | keep | The panel with the cursor on the older version: row wash, the Step back control and Enter chip, the chart drawn as that version, the status line. |
| `workflow_graph_dark` | `workflow_graph_baseline.rs::the_workflow_graph_dark_baseline` | keep | The graph in dark. |
| `workflow_graph_light` | `workflow_graph_baseline.rs::the_workflow_graph_light_baseline` | keep | Whole window at 1440x900 with the asset graph on the canvas: file, table (with grid chip and not-run ring) and dashboard nodes, edges, the list's head row with Graph marked, the navigator open on the spine (with no redundant `grid` sub-row), the right rail open on its Details tab showing Step alone, and the console put away. |
