# Plan: split `window.rs` (stage 1)

Spec: `docs/superpowers/specs/2026-12-11-source-file-splits-design.md`. Read its "How a file is split", "Checking a move" and "Parameter structs" sections before any task; they are the rules each task is held to.

Base commit: `54d1992d`. Line numbers below are `crates/brightfield-shell/src/window.rs` at that commit and are a guide to where an item sat, not an instruction: an item is found by name.

## Order and dependence

Tasks 1 to 9 all edit `window.rs` and run one after another, each on the commit the last one left. Task 1 makes the tooling and settles the conventions the rest use, so nothing starts before it. Tasks 2 to 9 are independent of each other in content and could be reordered. Task 10 follows the moves. Task 11 follows task 10. Task 12 is last.

One `cargo` runs at a time in the session, and may wait for a build slot.

## Verification commands

| Name | Command | Cost |
| --- | --- | --- |
| check | `cargo check -p brightfield-shell --all-targets` | minutes when warm; compiles every test target |
| accounting | `python3 <scratchpad>/moved_lines.py 54d1992d crates/brightfield-shell/src/window.rs` | seconds |
| fmt | `cargo xtask ci --step fmt` | seconds |
| clippy | `cargo xtask ci --step clippy` | minutes |
| unit | `cargo test -p brightfield-shell --lib` | minutes |
| region | `cargo test -p brightfield-shell --test <target>` for the targets a task names | minutes each |
| citations | `cargo xtask ci --step comment-citations`, after the commit | seconds |
| whole suite | `cargo xtask ci --step <shell test step> --nightly` | the longest; once, in task 12 |
| gate | `cargo xtask ci` | the full pull-request gate; once, in task 12 |

Every moving task ends with: check, accounting (reporting only edits the spec allows), fmt, clippy, unit, its region tests, commit, citations.

## Task 1: tooling, a pilot module and the conventions

1. Write `moved_lines.py` in the scratchpad: given a base commit and a file `foo.rs`, compare the lines of `foo.rs` and `foo/*.rs` at the base with the same set now. Strip leading and trailing space; drop blank lines, `use` lines and their continuation lines, `mod` lines, `impl ... {` openers and lone `}`; strip a leading `pub(super) `, `pub(crate) ` or `pub(in ...) `. Print each remaining line whose count differs, with both counts, and exit non-zero when any differ. Prove it can fail: change one moved line by hand, see it reported, restore it.
2. Write `move_items.py` in the scratchpad: given a file, a destination module and a list of item names (free items, or methods of a named `impl` block), cut each item with its doc comment and attributes out of the file and append it to the destination, wrapping methods in one `impl` block. Items are found by their rustfmt indentation. It refuses a name that matches no item or more than one.
3. Pilot: move the notices (`say_load_diagnostics` to `refused`, lines 5730 to 6308; `Refused` goes with `save.rs` in task 7) to `window/notices.rs`. Fix imports and visibility by the compiler's messages.
4. Run the whole per-task check list. Learn what `comment-citations` says about moved comments. If it reports claims in comments that only moved, teach `scripts/check-comment-citations.py` to leave out a comment line that appears unchanged in a file the same diff deleted it from, with a selftest case in the script's own selftest, as a commit of its own before the pilot's.
5. Record in this plan, under "Conventions found", anything the later tasks need: the order of `impl` blocks and free items in a module, how intra-doc links are written across modules, what the accounting script reports for an allowed edit.

Verification: the check list passes; `moved_lines.py` exits 0 or reports only allowed edits; `wc -l` shows `window.rs` shorter by the pilot's lines.

## Task 2: boot, grants, start and open

- `boot.rs`: lines 832 to 2505 less what belongs elsewhere (`Surface`, `DisplayFit`, `CanvasHolds`, `Boot`, the window-size functions, `opening_canvas`, `names_a_data_file`).
- `grants.rs`: `asking_grants_with` to `answer_grant_ask` (7944 to 8485), `ProtocolsFolderThen`, `ProtocolsPanel`, `GrantAsk`, `GrantThen` and their banners.
- `start.rs`: `open_home` to `poll_fetch`, `adopt_boot` to `fetching_archives_with` (18969 to 19961), `PendingStart`, `Landing`, `PendingLanding`, `ArchiveJob`, the link and archive notices.
- `open.rs`: `say_open_failed` to `reopen_at_launch` and on to `open_protocol_dir` (19961 to 20855), `open_protocol_path` to `land_protocol_open` (25749 to 26329), `OneSourceOpenKind` to `OpenRead` (3025 to 3140).

Region tests: `front_door`, `one_window`, `opening_a_protocol` or the nearest targets by name (`ls crates/brightfield-shell/tests | grep -i -E "open|start|grant|boot"` and pick those that drive these paths).

## Task 3: keys, ribbon, situation and apply

- `keys.rs`: `consume_token` to `navigation_verb` (3468 to 3855); the handlers `overlay_open_keys`, `home_key`, `open_key` to `share_key` (11755 to 12232, less the menu and overlay accessors), `split_key` to `navigation_keys` (13300 to 13526), `grid_has_focus` to `versions_keys` (14139 to 14328), `OverlayKeys`.
- `ribbon.rs`: `ribbon_keys` to `activity_keys` (12232 to 12566), `RibbonRowDrawn`, `ribbon_row_ui`.
- `situation.rs`: `has_protocol_to_save` to `availability_of` (14481 to 14979).
- `apply.rs`: `apply`, `step_sql_in_front`, `ask_remove_step` (18349 to 18969), the remove-step sentences (614 to 691).

Region tests: the targets named for the ribbon, keys, palette and commands.

## Task 4: overlay, typed and closing

- `overlay.rs`: `Overlay`, `DefaultAppQuestion`, `BrowserOverlay`, `WhichProtocolSheet`, `NewProtocolPlace`, `NewProtocolSheet` and their words (2580 to 2841), `open_jump` to `overlay_ui` (14979 to 15650), `open_overlay` to `open_palette_hint` (17190 to 17293), `open_model_palette`, `open_protocol_palette`, `open_chart_palette`, `open_chart_search`.
- `typed.rs`: `typed_follows_the_overlay` to `poll_typed_counts` (15650 to 16284), `typed_statement` to `finish_typed_reads` (17101 to 17190), `TypedCount`.
- `closing.rs`: `Leaving`, `Ask`, `observe_close_request` to `save_for_close` (16284 to 17101), the closing banners.

Region tests: the targets named for the palette, quick open, typed SQL and closing or quitting.

## Task 5: places, title band, status and rails

- `places.rs`: `place_keys` to `open_model_places` (12566 to 12953), `Move`, `PlaceField`, `PlaceEdit`, `TitlePlaceRects`, `PlaceDrawn`, `place_band_ui`, `place_move_verb`.
- `title_band.rs`: `title_band` (17449 to 17829), `TopBar`, `right_group_width` to `text_width` (32825 to 33320) less the ribbon row.
- `status.rs`: `status_lead` to `take_graph_yank` (17829 to 18224), the status ids and count words (27362 to 27455).
- `rails.rs`: the rail accessors (7218 to 7433), `teaching` to `sync_versions` (8527 to 8853) where they are the inspector's, `name_controls`, `rail`, `navigator_panel` to `collapse_hint` (27614 to 27939), `InspectorDocs`, `draw_inspector_sections`, `section_scroll_style`, `RailBeforeAsk`.

Region tests: the targets named for the title band, places, status, navigator, inspector and rail.

## Task 6: front door, sources, preferences and trust

- `front_door.rs`: the door constants (243 to 400), `DoorRow`, the door accessors (7709 to 7823), `front_door_ui` to `ensure_door_thumbs` (26329 to 27098), `door_zone_heading` to `relative_time` (27455 to 27614), `tree_lines` to `saved_chart_base` where they are the door's (27999 to 28400).
- `sources.rs`: `browser_requested` to `select_source` (20855 to 21477).
- `preferences.rs`: `new_protocol_key` to `reopen_moved` (21577 to 22631) and `rename_protocol` to `open_place_field` where they are not the title band's.
- `trust.rs`: `Restricted`, `TrustScope`, `open_restricted` to `trust_restricted` (25469 to 25749), `trust_folder_menu_ui`, the inline restricted banner (32362 to 32525).

Region tests: `front_door`, and the targets named for sources, preferences, telemetry, trust and restricted.

## Task 7: save, panel tiles, run and the model pane

- `save.rs`: `reload_data_file` to `save_picture` (23034 to 24308), `Refused`, `ArchiveToSave`, `PictureToSave`, `RowsToSave`, their file-name functions.
- `panel_tiles.rs`: `crumb_link_rect` to `poll_panel_tiles` (24308 to 24552), `panel_tiles_of`.
- `run.rs`: `refresh_agent_protocol` to `finish_shipped_landing` (24552 to 25469), `PendingRun`, `follow_stream`, `reads_table`, the run labels, `classify_protocol_run_outcome`.
- `model_pane.rs`: `reopen_model_pane` to `model_pane_mut` (22631 to 23034), `ModelDoc`, `ModelSpine`, `draw_model_pane`, `draw_model_navigator_rail`.

Region tests: the targets named for save, share, export, run, panel and model.

## Task 8: the canvas and the frame

- `canvas_panes.rs`: `pane_labels` to `draw_canvas_standalone_split` (28419 to 29700), `CanvasPane`, `CanvasPanes`, `CanvasPaneRects`, `CanvasHeader`, the canvas header and crumb methods (6968 to 7200), `split_partner` to `split_canvas` (13108 to 13300).
- `columns_pane.rs`: `transposed_row_count` to `band_drawn_of_list_line` (29699 to 31105).
- `grid_pane.rs`: `grid_pane_body` to `draw_word_switch` (31105 to 32137) less the shelf's, the grid view methods (7478 to 7610), `UnheldGrid`.
- `shelf_host.rs`: `shelf_undo` to `set_shelf_band_drawn` (13403 to 14139), `ShelfHold`, `carve_shelf_band` to `page_offered_marks` (31156 to 31322).
- `frame.rs`: `draw` (8949 to 11755), whole.

Region tests: the targets named for the canvas, split, grid, columns, list, shelf and charts, and three pixel targets.

## Task 9: what is left, and the size targets

Read what remains in `window.rs`. Move any remaining group that has a home in the spec's table or forms a concern of its own; move unit tests that name one module's items to that module. Stop when `window.rs` is under 5,000 lines and every module but `frame.rs` is under 3,500, or record why a file stays larger.

## Task 10: tests and prose that name `window.rs`

1. `token_discipline.rs` (`rs_files`) and `rail_entry_ids.rs` (`production_sources`) already walk `src/` recursively; do not narrow them. Find what is keyed to the path instead: `grep -rn "window\.rs" crates/*/tests xtask scripts`. That is each allowlist's path suffixes, and `token_discipline.rs`'s assertions that pass the literal `"src/window.rs"` (`window_rs_allows_no_hand_rolled_overlays` and the two beside it). Make each hold for `src/window.rs` and every file under `src/window/`. For `window_rs_allows_no_hand_rolled_overlays`, show it fails when an allowlist entry admits a line in a moved module, then remove the plant. If the search finds a scanner that reads one named file, give it the same treatment.
2. Correct comments and `docs/` pages that cite `window.rs` with a line number or name an item as living in `window.rs` when it has moved (`grep -rn "window\.rs" crates docs`), per the spec.

Verification: `cargo test -p brightfield-shell --test token_discipline --test rail_entry_ids` passes, the path-keyed assertion failed on its plant, and citations passes.

## Task 11: the 24 `too_many_arguments` suppressions

For each function under `crates/brightfield-shell/src/window.rs` and `src/window/` carrying `#[allow(clippy::too_many_arguments)]`, apply the spec's "Parameter structs" rules. Group functions by module and commit per module. No accounting check applies; the check is the compiler, clippy with the attribute gone, unit tests and the region tests of each module touched.

Verification: `grep -rn "too_many_arguments" crates/brightfield-shell/src/window.rs crates/brightfield-shell/src/window/` prints nothing; clippy passes.

## Task 12: fold, gate and ready

1. Write `docs/source-layout.md`: how a large file is split in this repository (the spec's rules, stated as standing rules), the map of `window/` modules and what each holds, and the files still over 5,000 lines. Add its line to `CLAUDE.md`'s Docs list. Correct `docs/telemetry.md` and `docs/operation-forms.md` where they name `window.rs` for something that moved.
2. Delete `docs/superpowers/`.
3. Run the gate and the whole shell suite with `--nightly`. Record test totals for the pull request description.
4. Open the pull request, start `cargo xtask gate <pr>`, and follow the repository's ready steps.

## Conventions found

Found by moving the notices (10 methods and 2 constants, 312 lines) to `window/notices.rs`.

**The pilot's scope.** `Refused` (line 4026) is the reason a Save did not complete and is used only by the save code, so it was left for `save.rs` in task 7. Lines 5730 to 6308 also hold `open_chart`, `ws`, `canvas_holds`, `reconcile_canvas_holds` and `documents_changed`, which are not notices and stayed. A line range in this plan is where to look; what moves is chosen by name.

**The tools** are in the session's scratchpad, each with `--help`:

- `move_items.py SRC DEST SPEC...` cuts items and pastes them verbatim. A SPEC is `name` (a free item), `MeridianApp::name` (a method), `"impl Type"` or `"impl Trait for Type"` (a whole block), or `A..B` (every item from A to B in one block); `@LINE` picks one of several matches and `#all` takes each. `--list` and `--list --in MeridianApp` print items with their lines, and `--dry-run` changes nothing. It adds `mod <name>;` to `window.rs`. Write the new file's `//!` header first, since the tool appends to a file that exists.
- `fix_imports.py window.rs window/<name>.rs` writes the child's named `use` lines from what `window.rs` has in scope, takes out of `window.rs` the imports that left with the code, adds `pub use <name>::{...}` for moved `pub` free items (and `use` plus `pub(super)` for a private free item `window.rs` or a sibling still names), and writes a doc link's path where the name is no longer in scope. Run `cargo fmt --all` after it.
- `widen.py msgs.json crates/brightfield-shell/src/window` reads `cargo check -p brightfield-shell --all-targets --message-format=json > msgs.json` and puts `pub(super)` on each private method, item or field the compiler says a caller lost, then lists every other error and warning once.
- `moved_lines.py 54d1992d crates/brightfield-shell/src/window.rs` is the accounting. It exits 0 when every line is accounted for, 3 when the only differences are doc-link paths (printed under `DOC-LINK PATHS`, to be read), and 1 when anything else differs.
- `citations_preview.py` runs the comment check over the uncommitted tree, so a finding is seen before the commit and not after it.

**The order of a move.** Header, `move_items.py`, `fix_imports.py`, `cargo fmt --all`, check with JSON messages, `widen.py`, check again until clean, accounting, then the rest of the list. The pilot needed one check to find seven private methods and one more to pass. rustc reports missing names before privacy, so a move with import errors takes a third.

**Order inside a module.** `//!` header, `use` lines in four groups (std, other crates, `crate::`, `super::`), then constants, types and free functions, then `impl MeridianApp`, then `mod tests`. This is the order the nine older modules have, and `move_items.py` writes it: free items go above the module's largest inherent `impl`, methods at the end of the `impl` block with the same header.

**Visibility.**

- A child sees everything in `window.rs`, private fields of `MeridianApp` included, so a move adds no accessor.
- A moved method called from `window.rs` (its `mod tests` included) or from a sibling becomes `pub(super)`. A method only its own module calls stays private (`raise_refused` did). Let the compiler choose: `widen.py` acts only on its privacy errors.
- A moved `pub` free item needs `pub use <module>::Name;` in `window.rs`, beside the `mod` lines, so `brightfield_shell::window::Name` still resolves. `pub` methods need nothing.
- A moved type whose fields `window.rs` reads needs those fields `pub(super)`; `widen.py` does this from the compiler's field errors.

**Doc links.** The `doc` gate step (`cargo xtask ci --step doc`) denies a link that does not resolve, private items included, so it is part of every task's list. A link resolves in the scope of the module its comment sits in. A name the moved code uses is imported and its links still resolve; a name only a comment mentions is not imported (the import would be unused), so its link is written with its path, as the older modules do: [`ChartFault`] became [`crate::app::ChartFault`], and a name defined in `window.rs` becomes [`super::Name`]. Links through `Self::` and `MeridianApp::` need no change. A link in `window.rs` to a private free item that moved needs the module's name in front.

**What the accounting reports for an allowed edit.** One line at the base and one now, the same but for the link's path, under `DOC-LINK PATHS`, and exit 3. The new module's `//!` lines are counted apart and not reported. Visibility prefixes, `use`, `mod` and `impl` lines are never reported.

**The comment check.** `comment-citations` read every moved comment line as added, and `window.rs` holds 44 completeness claims with no test named, so moves would have reported old claims. The script now leaves out an added comment line whose text the same diff deleted, one deletion for one addition. What it still reads: the new module's `//!` header, and each line a doc-link edit touched. If such a line carries an old claim the check will report it; `citations_preview.py` shows this before the commit. Resolve it with the smallest edit that is true (name the test in the sentence where one exists) and say so in the commit message.

**Tests.** `window.rs`'s `mod tests` uses `use super::*` and calls private methods, which is one reason a moved method needs `pub(super)`. A glob does not reach a child's items, so a moved private free item that `mod tests` names needs the `use` that `fix_imports.py` adds to `window.rs`.

**rustfmt.** A method moved between `impl` blocks and a free item moved between files keep their indentation, so nothing is re-wrapped. `cargo fmt --all` sorts and wraps the `use` lines and the `mod` lines only.

**Times on this machine, once a build slot is held.** `check` 35 to 45 seconds warm (4 minutes cold); `clippy` 40 seconds; `unit` 5 to 6 minutes, nearly all of it building the test binary; an end-to-end target about 40 seconds to build and seconds to run; `doc` 40 seconds; `fmt` 5 seconds. Waiting for a slot took between seconds and 16 minutes.

### Found by moving boot, grants, start and open

**Several modules, one build.** Four modules were moved before the first check: for each in turn, header, `move_items.py`, `fix_imports.py`, with no build between, then `cargo fmt --all` and the check rounds once for all four. A later module's `fix_imports.py` reads the earlier modules' `use super::` lines and re-imports into `window.rs` what they still name, so the order does not matter.

**What left the plan's lists, and why.**

- `adopt_boot` went to `boot.rs`, not `start.rs`: it takes a `Boot` into a window that exists, and the starts, the opens, the model pane and the restricted open all call it.
- `load_saved_chart` and `saved_chart_base` went to `boot.rs`: only `Boot` calls them.
- `open_data_file`, `archive_handed_over`, `request_paths` and the worker-open switches (`opening_protocols_on_a_worker`, `set_opening_protocols_on_a_worker`, `opening_protocol`) went to `open.rs`.
- Left in `window.rs` from the ranges: `subject_name`, `recorded_run_state` and `shown_run_state` (the window's name and run state, read by run, save, trust and open); `previewed_step_columns` (the grid's, read by `draw`); `which_protocol_choices` (the Which Protocol sheet's hook, with the overlay); `empty_protocol` (New Protocol's, with the sources); `display_name` and `remembered_id` (shared); `fetch_urls_in` and `agent_protocol_inputs` (the run's); `panel_tiles_of` (the panel tiles'); the `CARD_*` measures (the door's).

**Section banners.** A `// ----` banner with a blank line under it is attached to no item, so `move_items.py` leaves it behind and says so. Where every item under a banner moved, the banner was cut and pasted by hand above the same item in the new module.

**rustfmt does re-wrap, a little.** `pub(super) ` is eleven characters, and a signature it pushes past the line width is wrapped one argument to a line by `cargo fmt` (four of this move's 61 widened methods). `moved_lines.py` now joins a wrapped `fn` signature into its one-line form on both sides before it counts, so this is not reported.

**What the tools did not do, fixed by hand or in the tool.**

- `fix_imports.py` took out of `window.rs` its own re-import of a sibling's item (`use start::REST_NOT_OPENED_BANNER`) because only the new child named it, while telling the child to reach it as `super::`. It now keeps such an import.
- `fix_imports.py` prunes an import of `window.rs` only when the name appears nowhere in its code, so a name that is also another path's last part (`Layout` beside `egui::Layout`) stays and the compiler warns it is unused. `widen.py` lists those warnings; remove them by hand. An import only `mod tests` still uses moves into `mod tests`, under its `use super::*`.
- `fix_imports.py` imported `Request` for an enum variant of that name; the compiler's unused-import warning named it.
- `widen.py` now reads E0451 (a struct literal written where the struct's private fields are out of reach) and widens the fields named.
- A doc link in `window.rs` to a private free item that moved and that `window.rs` no longer calls is not rewritten by `fix_imports.py`; the `doc` step names it, and it takes the module's name in front, and the item `pub(super)` so the link resolves from the parent ([`chrome_budget`] became [`boot::chrome_budget`], and `Surface`, the type of its argument, was widened with it, since the compiler refuses a function more visible than a type in its signature).


**Two tests that fail before the move too.** `a_protocol_with_an_unreadable_step_file_opens_and_names_the_file` and `a_model_protocol_with_an_unreadable_load_step_file_opens_and_names_the_file` in `tests/open_makes_a_protocol.rs` fail on this machine at the commit before this move as they do after it (the open is refused over the step file made unreadable), so they are not the move's. `cargo test` stops at the first target that fails; pass `--no-fail-fast` so the targets after it still run.

### Found by moving keys, ribbon, situation and apply

**What left the plan's lists, and why.** The plan's key ranges were read as: `keys.rs` takes the key handlers the plan names, the tokens and bindings, and the frame's record of the keys answered; what a verb does once its key or its request arrives stays with the module of the region it acts on.

- Went to `keys.rs` and not `ribbon.rs`: `dispatch_context` (where the keys are, read by the frame, the overlays, the dispatch, telemetry, the Share menu and the operation host) and `keycap_of` (the key that performs a command there).
- Went to `apply.rs`: `verbs_applied`, the record `apply` writes, though it sat among the menu accessors.
- Left in `window.rs` for the shelf's module: `shelf_owns`, `hero_has_focus`, `shelf_undo`, `rebind_shelf_after_keep`, `rebind_shelf`. `shelf_entry_key` and `is_bare_tab` did move to `keys.rs`: the first is a binding read off the registry that another moved comment links to, the second a key predicate the operation host reads too.
- Left for the save module: `save_everything` and `anything_to_save`. For the rails: `toggle_inspector_rail` and `toggle_navigator_focus`. For the grid pane: `toggle_stored_values`. For the title band, with `perform_activity`: `activity_keys`, though the plan's ribbon range ends on it.
- Left with no home in the spec's table, for the last moving task to place: `toggle_console`, `open_console_tab` and `console_tab_of` (the console's), `model_keys` and `perform_model_verb` (the model pane's, outside its listed range), `node_in_focus`, `chart_reading` and `chart_for`.
- Left for the typed module: `NOT_KEPT_READS_REMOVED` and `reads_removed_sentence`, which keeping a statement says. `named_list`, which they call, went to `apply.rs` with its other three callers and is `pub(super)`.
- Left where they were: the menu accessors and `take_menu_verbs`, the overlay accessors and palette openers, and the verbs' longname constants (`QUIT`, `OPEN_VERB`, `NAVIGATOR_TOGGLE` and the rest), which every module reads.
- The "overlay slot" banner stayed in `window.rs` above the overlay's methods.

**What the tools did not do.**

- A free item an earlier module of the same batch took, which only a later module calls (`registered_longname` and `navigation_verb`, in `keys.rs`, called by `apply`): `window.rs` no longer names it, so `fix_imports.py` did not see it. It now reads the sibling modules' free items, imports one as `use super::<sibling>::Name;` and widens it in the sibling's file. So the order of the modules in a batch can matter; run `fix_imports.py` once more over each new module after the last one.
- A sibling that names a moved item in place as `super::name` (the operation host's `super::is_bare_tab`), with no `use super::` line: `fix_imports.py` now reads those paths too and keeps the item imported in `window.rs`.
- Still by hand, from the compiler's messages: a lower-case name used as a value and not called (`.any(is_bare_tab)`), and a name imported for the module that a `use` inside a function already brings in (`Selection` in `situation.rs`, reported as unused).

**Tests.** No test failed. The region targets were `ribbon`, `ribbon_keys`, `keys_answered`, `menu_commands`, `availability`, `remove_step`, `model_inspector`, `overlay_wiring`, `palette_words`, `operation_registry`, `cmd_s_saves_the_protocol`, `grid_cursor`, `versions_panel` and `shelf_undo`.

### Found by moving overlay, typed and closing

**What left the plan's lists, and why.**

- Went to `overlay.rs` beyond the list: `open_palette_for_canvas`, `sheet` (what stands over the window, as the menus read it), `open_quick_open`, `quick_open_to`, `quick_open_rows`, `which_protocol_choices` and `PALETTE_ID`, with the "overlay slot" banner above the first of them.
- Went to `typed.rs` beyond the list: `typed_step_in_front` and `statement_in_front` (they sat among the palette openers), `reads_table`, `NOT_KEPT_READS_REMOVED`, `reads_removed_sentence` and the not-kept-on-a-join banner and body.
- Went to `closing.rs` beyond the list: the `leaving` test hook and `say_menu_quit_unrouted` with its banner and title.
- Left in `window.rs`: `Ask`, which the plan lists under closing but which says whether a reading of the Protocol's refusals may ask for folders (it is read where a Protocol is opened, run or laid out again, and not by the close); `empty_canvas_words` (the canvas's, read by `draw`); `say_protocols_stayed` (the move of the Protocols folder's, for the preferences module, still private, since a child module calls its parent's private methods); `share_dialog_drawn` (Share's, for the save module); `EDITOR_NOT_SAVED_BANNER` (only `save_editor_buffer` raises it); `Move`, `PlaceField`, `PlaceEdit` and `RailBeforeAsk`.
- Left in `window.rs` with no banner above them now: the menu accessors (`menu_rows`, `menu_state`, `menu_host`, `set_menu_host`, `on_menu_host`, `menu_said`, `take_menu_verbs`), which the spec's table gives no module, for the last moving task to place, and `mark_rect` and `mark_menu_drawn`, the title band's.
- The types the plan lists stayed with the overlay though other modules will hold what acts on them: `DefaultAppQuestion` and `default_app_body` (the preferences module's methods raise and answer it), `NewProtocolSheet`, `NewProtocolPlace` and `new_protocol_body` (the sources module's `ask_new_protocol` makes the sheet), `BrowserOverlay`. `overlay_ui` draws each, and the fields those methods read are `pub(super)`.

**What the tools did not do.**

- An import an earlier module of the batch took out of `window.rs`, which a later module also needs (`TypedAnswer`, taken by `overlay.rs`, used by `typed.rs`): the later `fix_imports.py` run no longer found it in `window.rs`. It now reads the sibling modules' imports from outside the family and imports a name by the path they write, when they agree on one. That widens what it may import wrongly: an enum variant or a name a `use` inside a function brings in (`Landed`, `TryRecvError`, `Draft` on this tree). The compiler's unused-import warning names each; remove them by hand.
- `fix_imports.py` imported `Landed` into `closing.rs` for the variant `Leaving::Landed`, as it did `Request` before.
- `StatementCard` is an import only `mod tests` still uses, so it moved under its `use super::*`; `CloseQuestion` and `TypedSource` were left unused in `window.rs` and came out by hand.
- A range's two ends both take the type: `MeridianApp::a..MeridianApp::b`.
- The field errors come in rounds: a struct's private fields are reported only once its type is reachable, so this move took four checks.

**Tests.** No test failed. The region targets were `overlay_wiring`, `palette_words`, `palette_history`, `quick_open`, `typed_sql_keep`, `typed_sql_palette`, `typed_sql_end_to_end`, `typed_sql_reads`, `operation_keep`, `close_question_every_way_out`, `close_question_keeps_unsaved`, `chart_save_close_asks`, `draft_leave_asks`, `new_protocol` and `open_gestures`.

### Found by moving places, the title band, the status band and the rails

**What left the plan's lists, and why.**

- "Activity" names two things. The title band's activity area tells of the Protocol's runs: `activity`, `TitleActivity`, `title_activity_ui` and `activity_area_rect` went to `title_band.rs`, `activity` from the run's range. A node's activities (Grid, Chart, Relate) are the switcher in the canvas's pane header: `activity_keys`, `perform_activity` and `activity_keycap` stayed in `window.rs` with `node_in_focus`, `chart_reading` and `chart_for`, for the canvas's module or the last moving task.
- The console is the ledger rail: it is collapsed, drawn and measured by the same record and functions as the other two rails, so `toggle_console`, `open_console_tab`, `console_tab_of` and `open_ledger_on` went to `rails.rs` with `toggle_inspector_rail` and `toggle_navigator_focus`.
- Went to `rails.rs` beyond the list: `ledger_opens_collapsed` and `apply_rail_defaults`, `ManifestMark` (the Step section's mark of the manifest it last read), `bump_step_values_revision`, and `region_panes` (the panes a rail declares).
- Went to `status.rs` and not `rails.rs`: `teaching`, `teach_for_verb`, `TEACH_FOR` and `TeachingShown` (the command the status band teaches), and `rail`, which is the status band's drawn record.
- Went to `places.rs`: `place_field`, `title_place_rects` and `open_place_field` from the preferences range, and `NAME_FIELD_EDIT_WIDTH` and `name_field_width` from the title band's.
- Went to `title_band.rs` beyond the list: `mark_rect`, `mark_menu_drawn`, `home_rect`, `run_control_rect`, `share_control_rect`, `TITLE_MARK_SIDE`, `HOME_CONTROL_NAME` and `MENUS_CONTROL_NAME`.
- Left in `window.rs`: `Move` (a rename or a move of the Protocol's folder, for the preferences module; the place field only makes one); `name_controls` (it reads every region's records, with `named_controls`); `sync_versions` (the Versions panel's listing, not the inspector's); `step_values_dir` (the open Protocol's folder, read by the asset gate and the downloaded assets in ten places and by the Step section in one); `panel_id`, `band_extent` and `canvas_occupants` under the "Reading the arrangement" banner (every region's, the bands' and the canvas's); `draw_model_navigator_rail` (the model pane's); `share_menu_rows` (Share's); `spine_rows`, `spine_curves`, `spine_body`, `inspector_selection`, `region_rect` and `drawn_regions`; `INSPECTOR_RAIL_WIDTH` and `INSPECTOR_RAIL_MIN_WIDTH` (with `BAR_HEIGHT` and `DOCK_INSET`, the window's chrome budget); `plural`, `declared_sentence`, `steps_tab_is_active` and `GRID_ROWS_TABLE`; the verbs' longname constants.
- The menu accessors (`menu_rows`, `menu_state`, `menu_host`, `set_menu_host`, `on_menu_host`, `menu_said`, `take_menu_verbs`) stayed in `window.rs`. They are the menu bar's, which the host's native bar draws on a host that has one; the title band draws them only where the mark opens the menus. They want a module of their own in the last moving task.

**What the tools did not do.**

- `fix_imports.py` took `mut` before a name as a binding being made (`let mut x`), so a type first written as `&'a mut ProtocolView` was not imported. A capitalised name after `mut` is now read as a use.
- `fix_imports.py` rewrote a link's reference definition (``[`Verb`]: brightfield_workbench::Verb`` became ``[`brightfield_workbench::Verb`]: ...``). It now leaves a definition line and the links it defines alone.
- An import only `mod tests` still uses (`section_scroll_style`, `composed_count_words`) moved under its `use super::*` by hand, written as `use super::rails::section_scroll_style;`.
- Removed by hand from the compiler's warnings: `Stage`, `needed` and `Selection` (each a variant or a name a `use` inside a function brings in), and a top-level `use crate::operation::{DescriptionState, Descriptions}` beside the same `use` inside `sync_operation`. Do not run `fix_imports.py` again after removing them: it puts them back.

**Two more tests that fail before the move too.** `every_control_on_the_housing_baseline_carries_a_name` and `with_the_graph_on_the_canvas_every_control_still_carries_a_name` in `tests/named_controls.rs` fail on this machine at `54d1992d` and at the commit before this move as they do after it (the spine row named `load` is recorded where no widget senses a click).

**Tests.** No other test failed. The region targets were `title_band`, `mark_menu`, `open_places`, `rename_protocol`, `status_rail`, `teaching`, `navigator_spine`, `spine_widths`, `inspector_contract`, `step_values`, `console`, `named_controls`, `arrangement`, `dashboard_baseline` and `spine_beside_the_model`.

### Found by moving the front door, the sources, preferences, the Protocol's folder and trust

**One module more than planned.** `preferences.rs` as planned held two concerns, so it was cut in two. `preferences.rs` holds what the Preferences sheet reaches for the whole app: the Protocols folder and moving the old folder's Protocols, the default-app question, and telemetry. `protocol_folder.rs` holds the folder of the one Protocol the window holds: `Move`, renaming and moving it and opening it again there, what did not follow, and the folder that has gone.

**What left the plan's lists, and why.**

- Went to `front_door.rs` beyond the list: the `CARD_*` measures, `front_door_new_protocol_rect`, `door_rename_row` and `door_telemetry_rects` (records the door draws, read back by tests), `open_door_rename`, `rename_door_row`, `forget_door_listing` and `door_run_state` from the preferences range, `door_empty_navigator` with the `NAVIGATOR_DOOR_*` words, `own_protocol_recent`, `protocol_dir_of`, `door_row_dir`, `reopenable`, `count_protocols` and `drawn_glyphs`. The "front door's own measures" banner went with the measures, and the "front door" banner inside the `impl` went above `front_door_ui`.
- Went to `sources.rs`: `empty_protocol`, `new_protocol_key`, the New Protocol sheet's hooks and the banners an add or a drop raises. `NewProtocolSheet`, `NewProtocolPlace` and `BrowserOverlay` stay in `overlay.rs`.
- Went to `preferences.rs`: `say_protocols_stayed`, `is_within`, `protocols_dir_override`, the telemetry methods and the methods that raise and answer the default-app question. `DefaultAppQuestion` stays in `overlay.rs`.
- Went to `protocol_folder.rs`: `rename_key` (F2 opens the name field of a door row or of the title band), `held_protocol_dir`, `gone_protocol_dir`, `say_if_the_folder_is_gone` and `refuse_if_the_folder_is_gone`, with the banners of a move and of a folder gone. `DOOR_RENAME_UNDER_A_RUN` and `FINDER_MOVE_NOT_FOLLOWED_TITLE` went with the banners their comments call "that banner", though the door and the open raise them.
- Went to `trust.rs` beyond the list: `untrust_key`, `held_untrusted`, `record_older_protocols_once`, `recording_older_protocols_once`, `made_by_brightfield` and `trust_folder_label`.
- A key handler went with the module of what its key does (`new_protocol_key`, `preferences_key`, `untrust_key`, `rename_key`, `browser_key`), since the plan lists them here and not under `keys.rs`.
- Left in `window.rs` for the save module: `reload_key`, `share_menu_rows`, `BEYOND_EDITION_TITLE` and `BEYOND_EDITION_BANNER` (only `record_pending` raises them). For the model pane: `open_organise_joins` and `organise_joins_rows`. For the canvas and grid: `empty_canvas_said`, `unheld_grid_said`, `draw_empty_canvas` (it reads `DOOR_COLUMN_WIDTH`, now imported), `canvas_condition_frame`, `draw_inline_missing_packs_banner` and `with_canvas_banner` (the canvas's banner, which draws the restricted band or the missing-packs one), `clear_selection_key`, `keep_selection_as_filter` and `keep_selection_as_filter_key`.
- Left in `window.rs` with no home in the spec's table, for the last moving task to place: `remember_own_protocol`, `remembered_id`, `fold_parent_dirs`, `read_grid_view` and `now_secs` (what Recents records, written by the opens, the save, the sources and the model pane), `pick_requested`, `picker_asks` and `allowing_dialogs` (the file dialog), `first_error_line` (the run's), `NEEDS_NEWER_BRIGHTFIELD` (only `situation.rs` reads it), `UNSAVED_MARK` (the title's, which sat under the door's banner), and `set_active_tab`, `read_active_tab` and `sweep` (the frame's, which sat under the "front door" banner).
- The verbs' longname constants (`NEW_PROTOCOL`, `OPEN_PREFERENCES`, `RENAME_PROTOCOL`, `UNTRUST_PROTOCOL` and the rest) stayed, as before.

**Doc links.** Three links in `window.rs` were written with a path: [`Recent`] became [`brightfield_workbench::Recent`] (the door took the only code that named it), and [`reopenable`], twice in `remembered_id`'s comment, became [`front_door::reopenable`], with `reopenable` made `pub(super)` so the link resolves from the parent. `fix_imports.py` rewrote none of them; the `doc` step named each. The comment check reported nothing on the three lines.

**What the tools did not do.** `relative_time` is an import only `mod tests` still uses, so it moved under its `use super::*` by hand, as `use super::front_door::relative_time;`. Nothing else needed a hand: one check found the forty private methods and fields to widen, and the next passed.

**Three more tests that fail before the move too.** `door_tree_dark_surface` and `door_tree_light_surface` in `tests/door_tree.rs` (21 and 20 pixels off their baselines, low at the right of the door) and `either_route_to_the_same_subject_leaves_the_same_window` in `tests/front_door.rs` (the card records no work to restore for `palmer-penguins`) fail on this machine at the commit before this move as they do after it, with the same pixel counts. They were checked from a second worktree of that commit built into the same target folder. The baselines were not redrawn.

**Tests.** No other test failed. The region targets were `front_door`, `front_door_open`, `door_tree`, `rename_protocol`, `sources_browser_view`, `new_protocol`, `open_gestures`, `preferences`, `telemetry_ui`, `telemetry_events`, `protocols_dir`, `protocol_archive`, `beyond_edition` and `open_hand_written`.

### Found by moving saving, exporting, Share, the panel tiles, the runs and the model pane

**Two modules more than planned.** `save.rs` as planned held three concerns, so it was cut in three. `save.rs` holds what Cmd+S saves (the YAML editor's buffer, the Protocol and the chart beside it), the work recorded through arc as steps, and taking on the Protocol the folder then holds. `export.rs` holds a chart's picture and a table's rows, each held for the save dialog that runs after the frame. `share.rs` holds the Share menu, the Save a copy to share dialog, the run state it reads and the archive it saves.

**What left the plan's lists, and why.**

- Went to `open.rs`, an earlier module, and not `save.rs`: `reload_key`, `reload_data_file`, `data_file_to_reload` and `reload_now` (a reload is the open of the same file again), `pending_open` (the open's test hook, which sat in the model pane's range) and `open_writing` (whether an open's worker is still writing, which sat in the run's range).
- Went to `save.rs` beyond the list: `save_everything`, `anything_to_save`, `editor_unsaved`, `editor_unsaved_name`, `perform_on_editor` and `save_editor_buffer` (the first half of Cmd+S) with `EDITOR_NOT_SAVED_BANNER`, `record_one`, and `BEYOND_EDITION_TITLE` and `BEYOND_EDITION_BANNER`.
- Went to `share.rs`: `share_dialog_drawn`, `share_menu_rows` and `protocol_run_state_on_disk` (only `share_run_state` calls it).
- Went to `panel_tiles.rs` beyond the list: `save_panel_tile` (the open panel saved to its own file, from the save's range), `refresh_agent_protocol` (it reads the tiles' Protocol into the rails again, from the run's range) and `agent_protocol_inputs`, which it, the boot, the starts and the model pane's spine call.
- Went to `run.rs` beyond the list: `recorded_run_state` and `shown_run_state`, `fetch_urls_in` and `first_error_line`. `reads_table` had already gone to `typed.rs`.
- Went to `model_pane.rs` beyond the list: `model_draft_unsaved`, `save_model_draft` and `keep_model_draft`, `model_keys` and `perform_model_verb`, `open_organise_joins` and `organise_joins_rows`, `run_model_protocol`, `model_pane_run_said` and `model_pane_run` (from the run's range), and `DISCOVERY_POLL_MS`.
- Left in `window.rs` from the ranges: `preview_request` (the preview the grid shows, for the grid pane's module); `plot_under` (the plot under the pointer, read by `draw`) and `crumb_link_rect` (the pane header's record), for the canvas's module; `document_source_about` (the title band's hover; it could join `title_band.rs`); `drop_editor_buffer` (only the close calls it; it could join `closing.rs`); `subject_name` and `Ask`, which several modules read; `RUN_LABEL`, which only the title band reads, and `RUN_PROTOCOL` with the other longname constants; the builders and setters a window is made with (`exporting_files_to`, `exporting_pictures_to`, `running_with`, `set_runner`, `set_run_clock`, `keeping_history`, `set_history`).
- `has_unsaved_work` and `carries_unsaved_mark` stayed with `title`: the title, Cmd+S and the close question each read them.

**Module names.** `window/run.rs`, `export.rs`, `panel_tiles.rs` and `model_pane.rs` share a name with a module of the crate. Nothing clashes, since every path to the crate's module is written `crate::<name>::`; keep writing it so in `window.rs` and its children.

**Doc links.** Five links took a path, each written by `fix_imports.py`: [`ChartDoc::…`] became [`crate::app::ChartDoc::…`] three times in `save.rs` and once in `panel_tiles.rs`, and [`ProtocolModel::recorded_run_state`] became [`crate::protocol::ProtocolModel::recorded_run_state`] in `run.rs`. The comment check reported nothing on them.

**What the tools did not do.**

- `moved_lines.py` reported a struct field as changed where `pub(super)` pushed it past the line width and rustfmt put its type on the next line (`marks:` in `ModelSpine`). It now joins a field written `name:` alone with the type line under it, on both sides, as it joins a wrapped signature.
- `ModelSpine` was widened by hand: `widen.py` widened `ModelDoc::spine`, which returns it, and its fields, and the compiler then said the type was more private than the method.
- Removed by hand from `window.rs`: the unused `Path` import. `Flow` is an import only `mod tests` still uses, so it moved under its `use super::*`.
- Three checks were needed: the first widened 73 methods and fields, the second the seven fields it uncovered, the third `ModelSpine`.

**Tests.** No test failed. The region targets were `cmd_s_saves_the_protocol`, `chart_save_writes_chart`, `save_records_operation`, `reload_data_file`, `chart_picture`, `share_rows`, `share_menu`, `share_protocol_window`, `protocol_panels_window`, `run_control`, `protocol_run_start`, `model_pane`, `dashboard_baseline` and `close_question_baseline`.

### Found by moving the canvas's panes, the column views, the grid pane, the shelf and the frame

**Five modules, as planned, in one build.** `canvas_panes.rs` (1,909 lines), `columns_pane.rs` (1,637), `grid_pane.rs` (1,208), `shelf_host.rs` (999) and `frame.rs` (2,919). `window.rs` is 4,575 lines. No module needed a further cut: the pane header and the activity switcher stay in `canvas_panes.rs`, as the spec's table has them.

**What left the plan's lists, and why.**

- Went to `columns_pane.rs` and not `canvas_panes.rs`: the list beside the rows on a wide pane (`SIDE_LIST_FROM`, `SIDE_LIST_WIDTH`, `split_rows_and_side_list`, `draw_side_list_divider`, `SideListConfig`, `draw_side_list_in_rows_pane`), which is the column list drawn in a second place, and what the preview's column views say (`UNRUN_BRUSH_NOTICE`, `PREVIEW_REQUIRES_DATA_FILE`, `split_unrun_notice_band`, `draw_unrun_brush_notice`, `draw_preview_pane_message`), which only they draw.
- Went to `canvas_panes.rs` and not `grid_pane.rs`: `pane_body_drawn` and `pane_header_of`, which every pane of the group uses. Beyond the list: `empty_canvas_words`, `draw_empty_canvas` and `empty_canvas_said`; `subject_icon`, `draw_chart_body`, `canvas_head` and `activity_keycap`; `canvas_condition_frame`, `draw_inline_missing_packs_banner` and `with_canvas_banner`; `canvas_scroll`, `canvas_split`, `canvas_panes`, `canvas_chips` and `projection`; `activity_keys`, `perform_activity`, `node_in_focus`, `chart_reading` and `chart_for`; `plot_under`, `crumb_link_rect` and `clear_selection_key`. Both banners ("Drawing a region's occupant" and "The canvas's pane group") went by hand.
- Went to `grid_pane.rs` beyond the list: `grid_rows_note` (from the canvas's range; it is the grid pane's header note), `read_grid_view`, `toggle_stored_values`, `previewed_step_columns`, `preview_request`, `unheld_grid_said`, `keep_selection_as_filter` and `keep_selection_as_filter_key`.
- Went to `shelf_host.rs` beyond the list: `shelf_owns`, `HERO_PLOT`, `loading_shelf_pages_on_a_worker` and its setter, and the Outline's methods (`outline_keys`, `outline_put`, `outline_chip_preview`, `outline_chips`, `chip_preview_is_up`), which sit in the shelf's range and put a column on a channel as the shelf does.
- Went to `frame.rs` with `draw`: `RegionPicks`, `set_active_tab`, `read_active_tab` and `sweep`, which only `draw` uses.
- Left in `window.rs` from the ranges: `pane_labels` (a rail's selector strip's words, which only `draw` calls; it could join `rails.rs`), `region_rect` and `drawn_regions`, and `follow_grid_condition`, `grid_rows_profile_under_way` and `GRID_ROWS_TABLE`, which belong with the column profiles (below).

**A re-export only a test names.** `map_pane_title` is `pub(crate)` and the one caller outside the window's modules is a unit test in `one_step.rs`, so its re-export in `window.rs` is unused in a build without tests. It is written `#[cfg(test)] pub(crate) use canvas_panes::map_pane_title;`. `moved_lines.py` now counts a `#[cfg(...)]` line directly above a `use` statement as part of that statement.

**Doc links.** Five took a path, each written by `fix_imports.py`: [`draw_transposed_pane_group`] became [`super::columns_pane::draw_transposed_pane_group`] and [`ProtocolModel::charts_reading`] became [`crate::protocol::ProtocolModel::charts_reading`] twice in `canvas_panes.rs`, and [`ProtocolModel::show_column_list_card`] and [`ProtocolModel::feed_column_chord`] took `crate::protocol::` in `shelf_host.rs`. The comment check reported nothing on them.

**What the tools did not do.**

- `fix_imports.py` took out of `window.rs` an import from outside the family that `window.rs` no longer names but an older sibling reaches as `use super::Name` (`Notification` in four modules, `CHART` in `draft_chart.rs`). It now keeps an import a sibling reaches through the parent. With `window.rs` this small, most of what it still imports is there for a sibling.
- `who.py` read the item lists of an earlier move; it now lists the file's items itself.
- By hand, from the compiler's messages: `use egui_tiles::Behavior;` into `canvas_panes.rs` (a trait whose method is called, not named; it came out of `window.rs`); `CanvasHolds` into `grid_pane.rs` (named only in a `let ... else` pattern); `is_bare_tab` into `shelf_host.rs` (a function passed as a value); `FocusedNode` and `NodeActivity` out of `canvas_panes.rs` and `NodeActivity` out of `frame.rs` (a `use` inside a function already brings each in); `semantic`, `spacing` and `GridDensity` out of `window.rs`; `PaneColumns` and `PreparedColumnMeta` widened, since `widen.py` widened their fields and the functions that take them but not the types. Five imports only `mod tests` uses (`band_drawn_of_receipt`, `column_meta_facts`, `fallback_profile`, `histogram_x_scale`, `prepare_column_meta`) moved under its `use super::*`.
- Four checks: the first found the missing names, the next two widened 58 methods and fields, the fourth passed.
- A list of `--test` flags held in a shell variable is one word in zsh, and `cargo test` then takes it as a name filter and runs nothing while every target reports `ok` with all tests filtered out. Run the list from a `bash` script, and read the pass counts.

**Two more tests that fail before the move too.** `a_wide_table_queries_only_the_lines_on_screen` in `tests/grid_column_list.rs` fails at the commit before this move with the same message (25 queries for 24 tiles). `a_press_over_no_pane_of_the_group_is_over_no_page` in `tests/canvas_pane_group.rs` passes alone and fails on some runs of its whole target: the test binary built from the commit before this move failed in four of six whole-target runs.

**Tests.** No other test failed. The region targets were `canvas_pane_group`, `pane_reflow`, `keyed_canvas`, `activity_switcher`, `chart_nodes`, `data_grid`, `grid_column_list`, `grid_transposed_layout`, `grid_view_switches`, `column_header_band`, `column_header_type`, `stored_values`, `grid_any_table`, `grid_filter_selection`, `keep_brush_as_filter`, `shelf_band`, `shelf_band_window`, `shelf_undo`, `shelf_settings_window`, `outline_list`, `dashboard_baseline`, `four_square`, `region_baseline`, `snapshot`, `typed_formats_baseline`, `one_window`, `node_preview_run` and `automatic_sample`.

**What is left in `window.rs`** (4,575 lines), by group, with rough line counts:

- The module's doc comment and `use` lines: 95.
- The chrome budget (`BAR_HEIGHT`, `DOCK_INSET`, the inspector rail's widths): 50.
- The verbs' longname constants, `UNSAVED_MARK`, `RUN_LABEL`, `NEEDS_NEWER_BRIGHTFIELD`, `Ask` and `display_name`: 110, and five more constants lower down (`NAVIGATOR_TOGGLE` to `SHOW_STORED_VALUES`): 20.
- `ChartView`, `wire_columns`, `ProtocolView` and `ProfileAsk`: 110.
- The `MeridianApp` struct and its `Drop`: 900.
- `new`, `with_layout`, `headless`, `headless_with_layout` and `assemble`: 620.
- What the canvas holds and the documents (`open_chart`, `ws`, `ws_mut`, `graph_on_canvas`, `canvas_holds`, `reconcile_canvas_holds`, `sync_table_sessions_type_source`, `documents_changed`, `documents_changed_within`): 280.
- The title and focus (`focused_pane`, `title`, `retitle`, `retitle_if_changed`, `carries_unsaved_mark`, `has_unsaved_work`, `subject_title`, `subject_name`, `focus_pane`, `clear_focus`, `drop_editor_buffer`, `document_source_about`): 150.
- The column profiles (`column_facts_for`, `column_profile_for`, `follow_grid_condition`, `grid_rows_profile_under_way`, `inspector_awaits_columns`, `column_profile_under_way`, `column_profiles_started`, `column_table_for`, `inspected_table`, with `ProfileAsk` and `GRID_ROWS_TABLE`): 230. A concern of its own, with no module in the spec's table.
- Pane titles and what the last frame drew, mostly test hooks (`chart_pane_title`, `chart_pane_toolbar`, `chart_pane_status`, `pane_title_of`, `pane_titles`, `latest_log_entry`, `chart_viewport`, `inspector_selection`, `region_rect`, `drawn_regions`, `composed_plot_rects`, `spine_rows`, `spine_curves`, `spine_body`, `affordance_rect`, `named_controls`, `name_controls`): 330.
- The file dialog (`pick_requested`, `picker_asks`, `allowing_dialogs`): 25.
- The builders and setters a window is made with (`exporting_files_to` to `set_clock`, `now`): 70.
- `step_values_dir`, `sync_versions`, `protocol_model`, `chart_doc`, `protocol_doc`, `chart_doc_mut`: 100.
- The layout file (`layout`, `observe_window`, `poll_layout`, `layout_armed`, `flush_layout`), under its banner: 65.
- The menu accessors and `take_menu_verbs`: 70.
- `notifications`, `dismiss_chart_fault`, `toasts`: 25.
- Recents (`remember_own_protocol`, `remembered_id`, `fold_parent_dirs`, `now_secs`): 105.
- Free helpers (`steps_tab_is_active`, `plural`, `declared_sentence`, `panel_id`, `band_extent`, `canvas_occupants` under "Reading the arrangement", `pane_labels`): 95.
- The `mod`, `use` and `pub use` lines: 150.
- `mod tests`: 950.

### Found by moving what was left

**Three modules.** `column_profiles.rs` (236 lines), `menus.rs` (79) and `recents.rs` (223, tests included). `window.rs` is 3,491 lines, and every module but `frame.rs` (2,919) is under 2,100.

**What moved, and why.**

- To `column_profiles.rs`: `ProfileAsk`, `GRID_ROWS_TABLE` and the nine methods from `column_facts_for` to `inspected_table`.
- To `menus.rs`: the seven methods from `menu_rows` to `take_menu_verbs`.
- To `recents.rs`: `remember_own_protocol`, `remembered_id`, `fold_parent_dirs` and `now_secs`. No existing module owns them: the boot, the opens, the save, the sources, the model pane, the door and trust each call one. `read_grid_view` stays in `grid_pane.rs`.
- To the module of its one caller: `pane_labels` to `rails.rs`, `RUN_LABEL` and `document_source_about` to `title_band.rs`, `drop_editor_buffer` to `closing.rs`, `NEEDS_NEWER_BRIGHTFIELD` to `situation.rs`.
- Left in `window.rs`: the struct and its construction, the documents and what the canvas holds, the title and focus, the last frame's test hooks, the builders and setters, the layout file, the chrome budget, the verbs' longname constants, `Ask`, `display_name`, `plural`, `declared_sentence` and `steps_tab_is_active`, which several modules read. The file dialog's three methods (25 lines), `notifications`, `dismiss_chart_fault` and `toasts` (25), and the three functions under "Reading the arrangement" (45) are each too small for a module and have no one caller.

**Unit tests.** Fourteen of the 21 tests in `window.rs`'s `mod tests` moved to a `mod tests` in the one module whose items they name: one to `rails.rs`, one to `front_door.rs`, one to `keys.rs`, four to `status.rs`, two to `recents.rs`, four to `columns_pane.rs` and one to `run.rs`. Each new `mod tests` names its imports. Seven stayed: `the_refusals_the_window_says_are_declared` reads `window.rs`'s own constants; three that open a start share the `app()` fixture with `a_protocol_opened_over_a_chart_leaves_the_chart_on_the_canvas`, which spans the starts, the frame and the canvas; `preview_grid_pane_without_preview_source_does_not_draw_live_side_list` names the grid pane and `node_move`; `drawn_as_keeps_columns_layout_when_statement_overlay_has_no_typed_rows` names the grid pane and the overlay. Eight functions that were `pub(super)` only so `window.rs`'s tests could call them are private again (`section_scroll_style`, `relative_time`, `composed_count_words`, `fallback_profile`, `prepare_column_meta`, `histogram_x_scale`, `column_meta_facts`, `band_drawn_of_receipt`). The move's commit message says fifteen tests; fourteen is the count.

**What the tools did not do.**

- `move_items.py` does not reach inside `mod tests`; `move_tests.py`, beside it, cuts a test with its doc comment and attributes and pastes it into the destination's `mod tests`, which it opens when there is none.
- `moved_lines.py` reported the seven new `#[cfg(test)]` and `mod tests {` openers. It now leaves out a `mod tests {` opener and a `#[cfg(test)]` directly above one, as it does an `impl` opener.
- `fix_imports.py` was run only over the three new modules. The four older modules took their imports by hand from the compiler's messages: `PaneKey` and `EDITOR` into `closing.rs`, and the moved names out of the `use super::` lines of `situation.rs` and `title_band.rs`. `pane_labels` is `pub(super)` and imported in `window.rs`, since `frame.rs` reaches it through the parent.

**Doc links.** Three took a path: [`reopenable`], twice in `remembered_id`'s comment, is [`super::front_door::reopenable`] in `recents.rs`, and [`Subject`] in `pane_labels`'s comment is [`brightfield_workbench::Subject`] in `rails.rs`; the `doc` step named the last. The comment check reported nothing on them.

**One more test that fails before the move too.** `a_protocol_saved_over_a_relative_path_reopens_from_a_third_directory` in `tests/saved_protocol_working_directory.rs` fails at the commit before this move with the same message (the pane header's crumbs lead with `dashboard`, not `california_housing_sample`), checked from a second worktree of that commit.

**Tests.** No other test failed. The unit tests number 893 before and after. The region targets were `menu_commands`, `inspector_contract`, `column_header_band`, `saved_protocol_working_directory`, `title_band`, `close_question_keeps_unsaved`, `grid_filter_selection`, `mark_menu`, `status_rail`, `keys_answered` and `new_protocol`.
