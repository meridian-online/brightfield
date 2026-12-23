# The window's frame takes the new look: plan

The second piece of the window's new look. Its design is `docs/superpowers/specs/2026-12-22-the-window-look-design.md` on the branch `the-first-screen-reads-as-a-workflow-the-file`, sections "The pieces of work" (number 2), "Where the controls went", "What sits where" and "Which button is filled". The look is settled there and is not reopened here. Where a still and the design's text disagree, the text wins.

This file is deleted before the branch is called ready, and what it settles is folded into `docs/chrome.md` and `docs/ribbon.md`.

## What this piece builds

1. The frame and the content are two tones. The title band, the foot and the ground between regions are `surfaces.frame`. Content sits on it as sheets of `surfaces.raised` with 3-point corners and 6-point gaps. No line is drawn between regions.
2. A quiet title band: the mark, the document's name, the stage tabs, then Share and Run at the right. Controls on the frame take the frame's own hover and pressed fills.
3. Keys leave the resting screen. They stay in the menus, the palette, a hover tooltip, the `?` sheet, the ribbon's row (which is dropped on request, as a menu is), the ⌥ key tips, the status band's teaching message, and beside a filled button.
4. The foot carries the count at its left and, at its right, the run's status and "Press ? for keys". A click on the run's status opens the console. The collapsed console draws nothing.
5. During a run, the title band shows progress where Run was. When the run ends, the foot takes over.
6. One rule decides which button is filled, and Run reads it.
7. The window has a minimum size of 960 by 640 points and holds there.
8. The Meridian loading cue replaces egui's three spinners.

## Not in this piece

- The column mark, the place kind's colour on a column, and the grid's header: the next piece.
- The canvas title, the rows' foot ("newest first"), "Details" as the Inspector tab's name, New chart's new place, and the breadcrumb going: the file-just-opened piece, which finishes that screen.
- "Keep as a step" as a name and as a drawn filled button, and a drawn Save button. The rule that decides the filled button is built here with all four lines so that Run never fills when an earlier line applies. The two buttons are drawn by the piece that finishes the screen they stand on.
- The shelf's cell keys, the graph's key grammar line and the Inspector's command list. Each belongs to its own screen's piece.
- Cancel for a Protocol run. None exists today, and the design leaves changes to how a Protocol runs out of this work. Cancel stays on a download. A follow-up is filed.

## Calls made on Hugh's behalf

Each can be changed without undoing the rest.

- **The bands keep their heights** (32 points each), so the macOS window controls keep their inset and the window's size arithmetic changes only by the gaps.
- **A gap is inside a region's own rectangle.** Each rail and the canvas fill their rectangle with the frame tone and inset their sheet by half the gap (3 points), so two neighbours stand 6 points apart and the declared regions still tile the window.
- **A sheet has no outline.** The 1-point outline round each pane goes with the lines between regions. Rules stay inside a sheet.
- **The thin spine is drawn on the frame,** as the stills show, and its marks take the frame's hover fill. The list and graph widths and the open places stand on a sheet.
- **A resize edge still shows a line under the pointer and while dragged.** That line is feedback on an action and not a division at rest.
- **The console stays the window's width when open.** Still 11 draws it under the canvas alone. The design's text does not say, and the narrower shape changes the arrangement's order for every rail.
- **The console's region may go away whole.** The arrangement's audit allowed that for a band only, because a band's reopening control is drawn elsewhere. The foot's run status is now that control for the console, so the audit allows it for a region that names the control that brings it back.
- **The foot's count stands first at the left,** before the node and selection it already names. "idle" is no longer written; "working" still is.
- **The foot's run status reads** "Not run yet", "Ran just now, 1.9 s", "Ran 23 Oct, 1.9 s", or "Failed 23 Oct" with the state's mark. The duration is the sum of the steps' recorded durations and is left out where no record holds one.
- **A document with no Protocol to run still has the control.** Over a chart spec opened on its own the foot's entry reads "Console" and opens the console on the tab it last showed, since "Not run yet" would promise a run that document cannot have. Every document with a console therefore has a drawn control that reopens it.
- **"Press ? for keys" is hidden while a text field has the keyboard,** since `?` types there and a key the chrome shows must act.
- **Run's progress replaces Run for the length of the run.** A refused Run key's sentence is shown under the progress readout. The step's name is drawn when arc's stream gives one, which it does not today, so the readout says how many steps are done of how many.
- **The name in the title band is a quiet button.** Pressed, or on F2, it opens the Name and Location fields in the band, on a fill of their own. They close on Enter, Escape or a press elsewhere.
- **The `?` sheet is titled "Keys" and names each command by its label,** not its long name. Its grouping and filter stay.
- **The ribbon can still be opened and left open** with ⌥R, for the analyst who wants it. Open, its row is a sheet under the title band.
- **Reduced motion is read from macOS** (`NSWorkspace`'s `accessibilityDisplayShouldReduceMotion`) once a second at most. Other platforms pass `false`.
- **The pull request's pictures are kept on a branch of their own** and linked from the description, so the repository's history does not carry them.

## Tasks

Each task ends with `cargo xtask ci --step fmt`, `--step clippy`, the tests it names, a commit, then `--step comment-citations`. A task that changes what a pixel baseline shows does not redraw baselines; task 10 redraws them all once.

The tasks are built in their numbered order, one at a time. 6 needs 3 and 5, 8 tests the bands that 3, 5, 6 and 7 settle, and 9 replaces the spinner in the readout that 6 moves.

The shell's end-to-end tests are three suites. A filter names tests in the suite that declares their file: `region_gate`, `versions_panel` and `versions_step_back` are in `gpu`, which runs on one thread, and the rest named here are in `shell`. In a command with several filters, one that matches nothing is not reported while another matches, so each command's output is read for tests from every module it names.

### 1. Move the design pin

Move `meridian-design` and `meridian-egui` to the revision that holds the shared values (`6e4261e`), update `Cargo.lock`, and fix what no longer compiles.

Verify: `cargo check --workspace --all-targets` passes. `cargo nextest run -p brightfield-workbench` passes, or each failure is a tone the later tasks own, listed in the commit message.

### 2. Two tones, no lines

In `crates/brightfield-workbench/src/chrome.rs`: `band_frame` fills `surfaces.frame`; `rail_frame` and `canvas_frame` fill `surfaces.frame` and carry the half-gap inset; `pane_frame` draws a sheet (`surfaces.raised`, `radius::PANEL`, no outline); the rail strips, the collapsed rail and the pane header take the sheet's own tone with the divider under them kept. In the shell: every edge panel passes `show_separator_line(false)`; the split's gap becomes the full gap; the right rail's Columns tab and the door's and the model's navigator stand on a sheet; the thin spine draws on the frame with `frame_hover`; the window's clear colour and the headless capture's are the frame tone. `chrome_budget`, `boot_tile_body` and `window_around` count the gaps.

Verify: `cargo nextest run -p brightfield-workbench` and `cargo nextest run -p brightfield-shell --test shell arrangement:: canvas_pane_group::` and `cargo nextest run -p brightfield-shell --test gpu --test-threads 1 region_gate::` pass, with these rewritten to the new rule and still able to fail: the band, rail and canvas fill is the frame tone; a sheet's corner pixel is the frame tone and its centre the raised tone; no pixel column between two neighbouring regions holds `borders.subtle` at rest; the regions tile the window.

### 3. A quiet title band

Run and Share are `Weight::Quiet` with `.on_frame()` and draw no key at rest. Each takes `tooltip_for_action` with its key. The document's name is 14-point SemiBold and is the quiet button that opens the Name and Location fields, which are no longer drawn at rest. The activity area is no longer drawn at rest (task 5 moves it). The mark takes the frame's hover fill.

Verify: `cargo nextest run -p brightfield-shell --test shell title_band:: ribbon:: share_menu:: rename_protocol:: rename_chart::` pass. New or rewritten tests: Run at rest records no keystroke and its tooltip names ⌘↩; pressing the name opens both fields and Escape closes them; F2 still renames.

### 4. Which button is filled

A pure function over the window's state returns the one filled button, by the design's four lines: a filter not yet kept; an unsaved step or change other than the step made by opening a file; a saved step not run or changed since it ran; otherwise none here. Run is drawn `Weight::Primary` with its key when the answer is Run, and quiet otherwise.

Verify: unit tests for each line and its order, and `cargo nextest run -p brightfield-shell --test shell title_band:: run_control::`: a file just opened fills nothing; a saved Protocol not yet run fills Run and shows ⌘↩; an unsaved step leaves Run quiet.

### 5. The foot and the console

The foot's right end is the run's status then "Press ? for keys"; its left end leads with the count. The run status is a clickable entry whose hover says "Open the run log" and which opens the console on Run log and teaches its key. `LastRun` gains the duration. The console draws nothing when collapsed: its region goes away whole, the audit allows it for a region that names its reopening control, and ⌘J, the View menu and the foot open it. Open, it is a sheet with its tabs and a Close control. The test helpers that opened the console from its strip open it with ⌘J first.

Verify: `cargo nextest run -p brightfield-workbench` and `cargo nextest run -p brightfield-shell --test shell status_rail:: teaching:: rail_entry_ids:: console:: arrangement:: named_controls:: calm_screen1:: run_control:: one_step_protocol:: bare_chart_rails::` and `cargo nextest run -p brightfield-shell --test gpu --test-threads 1 region_gate:: versions_panel::` pass. New tests: collapsed, the console has no rectangle and the canvas reaches the foot; a click on the foot's run status opens Run log; the foot reads "Not run yet" before a run and "Ran just now" with a duration after one; "Press ? for keys" is absent while the name field types; over a chart spec opened on its own, the console collapsed is reopened by a click on the foot's "Console" entry.

### 6. Progress where Run was

During a run or a download, the title band draws the readout at its right end in Run's place: the loading cue, the step's name when known, "3 of 7", and Cancel for a download. A refused Run key's sentence anchors under it. When the run ends, Run returns and the foot's status changes.

Verify: `cargo nextest run -p brightfield-shell --test shell run_control:: title_band:: downloaded_assets_sheet:: protocol_run_start::` pass, with the run-under-way test asserting the readout's rectangle is where Run's was and that Run is not drawn.

### 7. Keys leave the resting screen

The activity switcher's options, New chart and Step back draw no key at rest; each names its key in its hover tooltip. Width arithmetic that counted a key no longer does. The `?` sheet is titled "Keys" and names commands by label.

Verify: `cargo nextest run -p brightfield-workbench` and `cargo nextest run -p brightfield-shell --test shell activity_switcher:: model_pane:: non_blocking_exploration:: overlay_wiring::`, `cargo nextest run -p brightfield-shell --test gpu --test-threads 1 versions_step_back::` and `cargo nextest run -p brightfield-shell --lib overlays::` (the help sheet's own tests) pass. A new test walks the first screen's drawn controls and fails if any records a keystroke while no button is filled.

### 8. A minimum size

`ViewportBuilder::with_min_inner_size(960 x 640)`, and a saved or boot size below it is raised to it.

Verify: a new end-to-end test draws a dropped file and a saved Protocol at 960 by 640 and asserts that the mark, the name, every stage tab, Share and Run are drawn and do not overlap, that the regions tile the window, that the grid shows at least four columns, and that no foot entry overlaps another. `cargo nextest run -p brightfield-shell --test shell minimum_size::`.

### 9. The loading cue

`meridian_egui::loading` replaces the three `egui::Spinner`s, each with words that say what is waited for (`mark_only` where the words already stand beside it), and `still` set from the system's reduced-motion setting.

Verify: `cargo nextest run -p brightfield-shell --test shell downloaded_assets_sheet:: title_band::` pass; `grep -rn "Spinner" crates/*/src` finds none; a unit test covers the reduced-motion reader's fallback.

### 10. Baselines, whole-window pictures and the deferred suites

Redraw the pixel baselines on this machine and look at each changed picture before keeping it. Run the shell's three suites whole. Draw the whole window with `brightfield-shot` at 1440 by 900 over an earthquake file, in light and dark, for the resting screen, the `?` sheet, the dropped ribbon and the open run log, and again at 960 by 640, and set each beside its still.

Verify: `cargo xtask ci --step <the shell test steps> --nightly` pass; `cargo xtask ci` passes.

### 11. Docs

`docs/chrome.md`, `docs/ribbon.md` and `docs/shell-tests.md` say what the window now does and why, with the calls above under their own heading. `CLAUDE.md`'s lines for those docs are brought up to date. This plan is deleted.

Verify: `cargo xtask ci --step comment-citations` and `--step fmt` pass; `grep -rn "superpowers/plans" docs CLAUDE.md` finds nothing.
