# Plain, Actionable Brightfield UI Copy Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Establish Brightfield's durable explorer-first copy standard (`docs/copy-standard.md`) and rewrite every user-facing banner, chart check, spec load diagnostic, parse error, panel gallery error card, folder-access prompt, chart/shelf/engine fault, operational banner, modal, ribbon/key refusal, and stiff failure toast to follow it.

**Architecture:** Build bottom-up across the workspace so each crate's contract settles before its callers update: first lock the copy standard doc, then replace raw component paths and rewrite `ParseWarning` / `ParseError::PlotFrame` in `brightfield-spec`, then simplify `Diagnostic::fmt` and add typed advisory/check metadata in `brightfield-conformance` alongside chart checks and spec banners in `brightfield-shell`, then sweep the remaining shell notice families (folder access, faults and gallery cards, operational banners, modals and toasts) and `brightfield-keys` ribbon refusals, finishing with synced `docs/*.md` quotes and a workspace-wide copy-hygiene gate.

**Tech Stack:** Rust workspace (`brightfield-spec`, `brightfield-conformance`, `brightfield-keys`, `brightfield-shell`), `meridian-egui`, `cargo-nextest`, `cargo xtask ci`.

**Spec:** `docs/superpowers/specs/2026-12-19-plain-actionable-copy-design.md`

## Global Constraints

- **Audience and voice:** Plain British English addressing the reader directly as `"you"` (or `"explorer"` where a noun is needed); never `"analyst"`. Sentence case on every title, body, refusal, and inline validation message; no em dashes (`U+2014`) or en dashes (`U+2013`) in UI prose.
- **Structure of every notice:** State what happened or what to watch for, practical impact on screen (only when not obvious), and one concrete next step; say each idea once. Routine success toasts stay one short phrase (`"Saved sales.yaml"`, `"Ran orders"`).
- **YAML keys rule:** GUI-facing notices (chart checks, folder prompts, modals, operational banners, ribbon refusals, toasts) show no YAML wire keys. Hand-written Mosaic spec diagnostics lead with the plain human phrase and place the exact YAML key in parentheses, e.g. `The horizontal axis tick count (\`xTicks\`) needs a whole number from 1 to 1000, so Brightfield used the default tick count.` (using `crate::layout::MAX_TICK_COUNT`).
- **Forbidden jargon in UI copy:** No `"grant"` / `"granted"`, `"was refused"`, `"The system refused"`, `"without a runner"` / `"arc runner"`, `"d3-format specifier"`, `"buffer"`, `"asset action"`, `"materialised"`, `"when the run lands"`, lowercase `"brightfield"`, raw `root/vconcat[0]` paths, or `ΔE` scores.
- **Notification and tile geometry:** Banner titles stay under `~52` characters (single line clear of the dismiss button inside `~398 px`); `LoadDiagnostics::notes()` messages fit cleanly within 2 narrow lines (`NOTE_HEIGHT = 36 px`, `max_rows = 2`).
- **Preserved machine contracts:** `eprintln!("refused access: {}", ...)` in `crates/brightfield-shell/src/window/notices.rs` MUST remain verbatim for `brightfield-shot` exit-3 parsing. Internal code identifiers and `NotificationId` keys stay unchanged.
- **GPU pixel baselines:** `shelf_settings_ticks_refused_light.png` and `shelf_settings_ticks_refused_dark.png` (`crates/brightfield-shell/tests/shelf_settings_typed.rs`) render the inline tick-count refusal from `shelf/settings.rs`. Either keep that exact string untouched or re-baseline both PNGs on the Apple M5 Max Mac Studio (never from a hosted runner).
- **Public repository hygiene:** No private planning identifiers, internal decision-record names, local paths, or em dashes in tracked files or commit messages. Run `cargo xtask ci --step comment-citations` after every commit.
- **Deferred nightly tests:** Explicitly run touched `brightfield-shell` suites (`cargo nextest run -p brightfield-shell --test shell <filter>`, `--test managed <filter>`, and `--test gpu --test-threads 1 <filter>`). The managed edition's copy and its assertions compile only with the feature on, so a task that touches them also runs `cargo nextest run -p brightfield-shell --features managed-edition --test managed <filter>`; the default-feature run of `managed` skips those assertions.

## Review Focus

- **Multi-plot chart naming precedence (Task 2):** A 3-plot dashboard mixing a `title:` plot, a `name:` plot, and an unnamed plot must label them `"Revenue"`, `"units"`, and `"Chart 3"` (never `"root/vconcat[2]"`), while a single unnamed plot resolves to `None` (`"This chart"`).
- **Mixed advisory diagnostics and typed repeated-colours detection (Task 3):** A spec emitting both an unused setting and `ColoursRepeat` must raise a `"Notes about ..."` (or `"2 notes about ..."`) banner rather than `"2 settings ... were not used"`, and `LoadDiagnostics::colours_repeat()` must still return the repeated-colours sentence without relying on a brittle prose substring.
- **Managed-edition covered-folder permissions vs unpermitted folder and stderr contract (Task 4):** An OS permission failure on an already-permitted folder must tell the explorer to check permissions without saying `"Allow access"`, while stderr still emits verbatim `"refused access: <path>"`.
- **Long multi-line run-failure log with key error near the end in `window/run.rs` vs `window/model_pane.rs` (Task 6):** A 40-line failure log whose real error sits near the end, after an earlier line that merely contains the word error, must produce a concise ~2-line banner quoting the line the one shared rule picks (not overflowing the window), appending `"Open the Run log ({key}) for full details."` in `window/run.rs`, with `{key}` the platform's `toggle-console` keystroke as the registry prints it (`⌘J` on macOS), and omitting any mention of the Run log in `window/model_pane.rs`.
- **Panel `NoteBand` overflow line and single-plot `ParseError::PlotFrame` (Tasks 2 and 5):** `NoteBand::of`'s overflow line always counts at least two hidden notes (`more = notes.len() - (max - 1)` with `notes.len() > max`), so it needs no singular form, only the reworded line `"…and {more} more notes about this chart: hover to read all"`; an unframed single-plot spec must format `ParseError::PlotFrame` with `"This chart"` instead of `"plot \`root\`"`.
- **A plot's own unread key vs one set under `plotDefaults:` (Task 2):** on a single unnamed chart the chart label is absent, and `ParseWarning::UnreadAxisAttribute { plot: None }` already means the key was set under `plotDefaults:`. The two must stay different cases in the type and in the words.

---

### Task 1: Publish `docs/copy-standard.md` and index it in `CLAUDE.md`

**Files:**
- Create: `docs/copy-standard.md`
- Modify: `CLAUDE.md` (Docs index at the end of the file)

**Interfaces:**
- Consumes: `docs/superpowers/specs/2026-12-19-plain-actionable-copy-design.md`
- Produces: `docs/copy-standard.md` (canonical reference for all downstream tasks and future PRs)

- [ ] **Step 1: Write `docs/copy-standard.md`**

Create `docs/copy-standard.md` containing:
- Audience summary (explorers, direct `"you"`, plain British English, never `"analyst"`).
- The five copy rules (what + impact + next step; say each idea once; visible UI terms first; pair every YAML spec key with its plain phrase first; advise calmly without blame or jokes).
- The full jargon-to-plain glossary table from the spec (`grant`, `refused`, `runner`, `arcform.yaml`, `plot`/`root.vstack[0]`, `panel`, `spine`/`asset`/`node`, `buffer`, `asset action`, `materialised`, `d3-format specifier`, `where`/`order by`, lowercase `brightfield`, em dashes).
- Formatting and length rules (banner titles under `~52` chars, sentence case, 2-line `NoteBand` budget, keeping `refused access:` stderr contract intact).
- Before-and-after exemplars covering chart checks, hand-written spec warnings (using real key `xTicks` and bound `1000`), folder prompts, and run failures.

- [ ] **Step 2: Link `docs/copy-standard.md` from `CLAUDE.md`**

Add one line to `CLAUDE.md`'s `## Docs` section explaining when to read `docs/copy-standard.md` (before adding or editing any banner, chart check, diagnostic, modal, folder prompt, refusal sentence, or toast).

- [ ] **Step 3: Verify formatting and public hygiene**

Run: `rg -n "—|–|/Users/|/Volumes/" docs/copy-standard.md; git diff main -- CLAUDE.md | rg '^\+.*(—|–|/Users/|/Volumes/)'`
Expected: no output from either (name banned punctuation as `U+2014` and `U+2013`), so `rg` exits 1 for both.

- [ ] **Step 4: Commit**

```bash
git add docs/copy-standard.md CLAUDE.md
git commit -m "Document Brightfield's plain, actionable UI copy standard"
cargo xtask ci --step comment-citations
```

---

### Task 2: Human chart naming, post-walk unread attributes, `ParseError::PlotFrame`, and all 45 `ParseWarning` rewrites (`brightfield-spec`)

**Files:**
- Modify: `crates/brightfield-spec/src/layout/frame.rs:277-286` (add `chart_label` and `chart_prefix`)
- Modify: `crates/brightfield-spec/src/layout.rs:48` (re-export `chart_label`, `chart_prefix`)
- Modify: `crates/brightfield-spec/src/parse/walk.rs:709-717` (record pending unread axis attributes with raw path instead of formatting `plot_label` mid-walk)
- Modify: `crates/brightfield-spec/src/parse.rs:219-272` (resolve pending unread plot labels post-walk; update `refuse_unframed_plots` to use `chart_label`)
- Modify: `crates/brightfield-spec/src/error.rs:197-208` (update `ParseError::PlotFrame` display and field docs)
- Modify: `crates/brightfield-spec/src/analysis.rs:1420-1485` (update `check_undrawn_scales` and `check_unread_axis_ends` to use `chart_label`)
- Modify: `crates/brightfield-spec/src/parse/warnings.rs:700-985` (rewrite all 45 `ParseWarning::Display` arms; retain `COLOURS_REPEAT_MARK` temporarily until Task 3 replaces it, or keep it synced)
- Test: `crates/brightfield-spec/src/layout/frame.rs` (unit tests), `crates/brightfield-spec/tests/undrawn_scale_warning.rs`, `crates/brightfield-spec/tests/axis_vocabulary_unread.rs`, `crates/brightfield-spec/tests/regions_attribute.rs`

**Interfaces:**
- Consumes: `docs/copy-standard.md`
- Produces:
  - `pub fn brightfield_spec::layout::chart_label(plot_index: usize, total_plots: usize, plot: &PlotNode) -> Option<String>`: returns `resolve_plot_title(plot)`, else non-empty `plot.attributes.get("name")`, else `None` when `total_plots <= 1`, else `Some(format!("Chart {}", plot_index + 1))`.
  - `pub fn brightfield_spec::layout::chart_prefix(plot: Option<&str>) -> String`: returns `String::new()` when `None`, or `format!("{label}: ")` when `Some(label)` (so a prefixed sentence keeps its own capitalised start cleanly).
  - `pub enum brightfield_spec::ChartRef { PlotDefaults, ThisChart, Named(String) }` (or an equivalent three-case type) as `ParseWarning::UnreadAxisAttribute`'s origin in place of `plot: Option<String>`: `PlotDefaults` for a key set under `plotDefaults:` (worded "every chart in this file"), `ThisChart` for a single unnamed chart's own key, `Named(label)` for a chart `chart_label` names. A single-plot spec's own unread key never reads as a `plotDefaults:` key, nor the reverse.
  - `ParseWarning::Display`: every one of the 45 variants is a standalone, sentence-cased, plain-English sentence pairing any YAML key with its plain human name (`plain phrase (\`key\`)`), with zero em dashes (`U+2014`), zero `"this build"`, `"render path"`, `"degrades"`, `"guarded off"`, or raw `root/vconcat[0]` paths.
  - `ParseError::PlotFrame`: formats cleanly with `"This chart"` when `plot` is empty or `"This chart"`, or the human chart label when named/multi-plot (`"{plot} has no room to draw: {fault}"`).

- [ ] **Step 1: Write failing unit tests for `chart_label` precedence and `ParseError::PlotFrame` (Review Focus 1 and 5)**

In `crates/brightfield-spec/src/layout/frame.rs` (unit test module), add:
```rust
#[test]
fn chart_label_prefers_title_then_name_then_ordinal_and_omits_single_unnamed() {
    let titled = plot_with_attrs(&[("title", "Revenue"), ("name", "rev")]);
    let named = plot_with_attrs(&[("name", "units")]);
    let plain = plot_with_attrs(&[]);
    assert_eq!(chart_label(0, 1, &plain), None);
    assert_eq!(chart_label(0, 1, &titled).as_deref(), Some("Revenue"));
    assert_eq!(chart_label(0, 3, &titled).as_deref(), Some("Revenue"));
    assert_eq!(chart_label(1, 3, &named).as_deref(), Some("units"));
    assert_eq!(chart_label(2, 3, &plain).as_deref(), Some("Chart 3"));
}
```
And in `crates/brightfield-spec/src/parse.rs` tests, add `unframed_single_plot_error_uses_this_chart_not_root` asserting `ParseError::PlotFrame` for a single unnamed plot starts with `"This chart has no room to draw:"` and does not contain `"root"`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo nextest run -p brightfield-spec chart_label_prefers_title_then_name_then_ordinal_and_omits_single_unnamed`
Expected: FAIL (`chart_label` not defined).

- [ ] **Step 3: Implement `chart_label` and post-walk `UnreadAxisAttribute` resolution**

- Implement `pub fn chart_label(plot_index: usize, total_plots: usize, plot: &PlotNode) -> Option<String>` in `crates/brightfield-spec/src/layout/frame.rs` and re-export it from `crates/brightfield-spec/src/layout.rs`.
- In `crates/brightfield-spec/src/parse/walk.rs`, record `pending_unread_axis: Vec<(String, Vec<String>)>` before the `plot_defaults` merge (preserving the rule that inherited `plotDefaults:` keys are not reported per plot).
- In `crates/brightfield-spec/src/parse.rs`, resolve `walker.pending_unread_axis` against `collect_plot_nodes(&spec)` right after `walker.walk_spec(&value)?`, mapping each raw path to its `(index, total, plot)` and calling `chart_label`, giving `ChartRef::Named(label)` or `ChartRef::ThisChart`. The `plotDefaults:` push in `walk.rs` becomes `ChartRef::PlotDefaults`. Add a test that a single-plot spec with one unread key on the plot and another under `plotDefaults:` yields two warnings whose words differ ("This chart" against "every chart in this file"). Update `refuse_unframed_plots` to pass `chart_label(idx, total, plot).unwrap_or_else(|| "This chart".to_string())` to `ParseError::PlotFrame`, and change `ParseError::PlotFrame`'s `#[error(...)]` to `"{plot} has no room to draw: {fault}"`.
- Update `check_undrawn_scales` and `check_unread_axis_ends` in `crates/brightfield-spec/src/analysis.rs` to use `chart_label` (storing `chart_label(...).unwrap_or_default()` or changing `plot: String` / `Option<String>` cleanly so `ParseWarning::Display` handles single-plot without printing `"root"`).

- [ ] **Step 4: Rewrite all 45 `ParseWarning::Display` arms in `crates/brightfield-spec/src/parse/warnings.rs`**

Rewrite all 45 arms grouped across the 6 themes in the spec (axis/scale/ticks/domain [15], colours/palette [3], marks/channels/aggregates/transforms [5], interactors/legends/highlights/params/inputs [12], projections/regions/layout [7], version/general [3]):
- Use helper `axis_direction(attribute: &str) -> &'static str` (`x*` -> `"horizontal"`, `y*` -> `"vertical"`, `xy*` -> `"axis"`).
- Pair every YAML key with its plain human phrase (`The horizontal axis tick count (\`xTicks\`) needs a whole number from 1 to {MAX_TICK_COUNT}, so Brightfield used the default tick count.`).
- Keep `COLOURS_REPEAT_MARK` updated in lockstep with `ColoursRepeat::fmt` until Task 3 replaces it with a typed field.
- Add a unit test in `warnings.rs` asserting that a sample of all 45 variants has sentence-case starts, zero `" — "`, zero `"this build"`, zero `"render path"`, and zero `"root/vconcat"`.

- [ ] **Step 5: Update `brightfield-spec` tests and run full crate suite**

Update assertions in `crates/brightfield-spec/tests/undrawn_scale_warning.rs`, `axis_vocabulary_unread.rs`, `regions_attribute.rs`, and any unit tests in `crates/brightfield-spec/src/`.
Run: `cargo nextest run -p brightfield-spec`
Expected: PASS (0 failed).

- [ ] **Step 6: Commit**

```bash
git add crates/brightfield-spec
git commit -m "Use plain human wording and chart labels in spec warnings and frame errors"
cargo xtask ci --step fmt
cargo xtask ci --step clippy
cargo xtask ci --step comment-citations
```

---

### Task 3: Diagnostic formatting, typed advisory/repeat flags, chart quality checks, and spec load banners (`brightfield-conformance` + `brightfield-shell`)

**Files:**
- Modify: `crates/brightfield-conformance/src/diagnostics.rs:26-376`
- Modify: `crates/brightfield-shell/src/pipeline/compose.rs:950-1015, 1523-1710`
- Modify: `crates/brightfield-render/src/scene.rs` (`why_drew_nothing`, defined here near line 1747 and only imported by `compose.rs`, and the scene unit test that asserts its text)
- Modify: `crates/brightfield-shell/src/window/notices.rs:37-160`
- Modify: `crates/brightfield-spec/src/parse/warnings.rs:700-701` (remove obsolete `COLOURS_REPEAT_MARK` once `is_colours_repeat` replaces it, if unused elsewhere)
- Test: `crates/brightfield-conformance/src/diagnostics.rs`, `crates/brightfield-conformance/tests/colour_scheme_warning.rs`, `crates/brightfield-shell/tests/{chart_checks,load_diagnostics,colours_repeat_note,axis_vocabulary_unread,axis_vocabulary_inert,axis_vocabulary_domain,axis_vocabulary_param,axis_vocabulary_names_format,bar_aggregate_highlight,interval_slider,plot_frame,number_band,line_over_time_kind,protocol_panels_window,export_cli}.rs`

**Interfaces:**
- Consumes: `brightfield_spec::layout::chart_label`, updated `ParseWarning::Display` (Task 2)
- Produces:
  - `pub enum AdvisoryKind { UnusedSetting, DrawingNote, ColoursRepeat }` on `Diagnostic` (or `pub advisory_kind: Option<AdvisoryKind>` on `Diagnostic`), exposed via `LoadDiagnostics::has_drawing_notes(&self) -> bool` and `LoadDiagnostics::colours_repeat(&self) -> Option<&str>` (typed lookup, no substring scan).
  - `Diagnostic::fmt`: writes `self.message` directly (no `"{surface} `{wire_name}`: "` double prefix). Structured `wire_name` and `surface` fields remain on `Diagnostic`.
  - `CheckRule::heading(self) -> &'static str`: `ZeroBaseline` -> `"Bars on an axis without zero"` (28 chars); `RedGreenPalette` -> `"Hard to tell apart with red-green colour blindness"` (50 chars).
  - `pub fn brightfield_conformance::plain_feature_name(wire_name: &str) -> Option<&'static str>`, beside the vocabulary registry so the window's banner and the panel card (`protocol_panels.rs`, outside `window`'s private `notices` module) share it: maps known unimplemented Mosaic feature wire names (e.g. `"voronoi"` -> `"Voronoi diagram"`, `"waffleY"` -> `"waffle chart"`) to plain display names for blocking banners and `PanelProblem::Unsupported`.
  - `MeridianApp::say_load_diagnostics`: blocking banners titled `"Cannot show <plain name> (\`{name}\`)"` (falling back to `"Cannot show \`{name}\`"`), body starting with capital `"Brightfield"`; advisory banner titled `"{n} setting(s) in {document} was/were not used"` when all advisories are `UnusedSetting`, else `"{n} note(s) about {document}"`.

- [ ] **Step 1: Write failing tests for `Diagnostic::fmt`, typed `colours_repeat`, mixed advisory heading split, and plain chart check lines (Review Focus 2)**

In `crates/brightfield-conformance/src/diagnostics.rs` unit tests, add:
- `diagnostic_display_prints_plain_message_without_wire_prefix` asserting `d.to_string() == d.message` while `d.wire_name` and `d.surface` stay populated.
- `mixed_unused_setting_and_colours_repeat_marks_drawing_notes_and_finds_repeat_by_type` asserting `found.has_drawing_notes()` is `true` and `found.colours_repeat().is_some()` via `AdvisoryKind::ColoursRepeat`.

In `crates/brightfield-shell/tests/chart_checks.rs`, add/update tests asserting:
- `ZeroBaseline` banner heading is `"Bars on an axis without zero"`, single unnamed bar chart body says `"This chart's vertical axis starts at 10 instead of 0..."` and mentions `"chart shelf"`, with no `"plot \`yDomain\`:"` and no `"root"`.
- `RedGreenPalette` banner heading is `"Hard to tell apart with red-green colour blindness"`, body names `"Colours 1 (#d62728) and 2 (#2ca02c)"` and `"chart shelf"`, with no `"plot \`colorRange\`:"`, no `"root"`, and no `"ΔE"`.

In `crates/brightfield-shell/tests/load_diagnostics.rs`, add `mixed_unused_setting_and_repeated_colours_uses_notes_heading` asserting the `spec-advisories` banner title uses `"notes about"` rather than `"had no effect"` or `"were not used"`, and `a_layer_that_drew_nothing_alone_is_a_note_not_an_unused_setting`, whose spec's only advisory is `UnconsumedChannelTransform` (or `MarkCannotProject`), asserting the title says `"note"` and not `"was not used"`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo nextest run -p brightfield-conformance diagnostic_display_prints_plain_message_without_wire_prefix`
Expected: FAIL (`Diagnostic::fmt` still prefixes `surface \`wire_name\`:`).

- [ ] **Step 3: Update `brightfield-conformance/src/diagnostics.rs`**

- Add `AdvisoryKind` (`UnusedSetting`, `DrawingNote`, `ColoursRepeat`) and classify each `ParseWarning` variant in one exhaustive `match` with no wildcard arm, so a new variant must be classified to compile. `ColoursRepeat` -> `ColoursRepeat`. `UnusedSetting` is only for a warning whose message says a key was ignored or fell back to its default and nothing else about the drawing changed (the invalid, unread or unrecognised plot-attribute and option variants). Every variant whose message says a layer, mark, control or interaction was not drawn, was drawn differently, or does not work is a `DrawingNote`: at least `VersionMismatch`, `MarkDrewNothing`, `ColourNameShadowsColumn`, `MarkCannotProject`, `UnconsumedChannelTransform`, `UnknownAggregate`, `IntervalSliderIncomplete`, `Unimplemented`, `IntervalBrushUnderCurvedProjection`, `ParamTypeMismatch`, and the interactor, legend and highlight binding warnings. Decide the rest by reading each rewritten sentence from Task 2. Expose `LoadDiagnostics::has_drawing_notes(&self) -> bool`.
- Rewrite `LoadDiagnostics::colours_repeat(&self)` to match `d.advisory_kind == Some(AdvisoryKind::ColoursRepeat)`.
- Update `Diagnostic::fmt` to write `self.message` directly.
- Update `CheckRule::heading` and blocking diagnostic wording (`"Brightfield cannot show ..."`).

- [ ] **Step 4: Update `compose.rs` checks and `notices.rs` spec banners**

- In `crates/brightfield-shell/src/pipeline/compose.rs`, compute `let label = chart_label(plot_idx, plot_nodes.len(), node);` (matching `plot_nodes` index), pass `label.as_deref()` into `zero_baseline_checks`, `red_green_palette_checks`, and `inert_axis_instructions`, and rewrite both check builders and `why_drew_nothing` to the spec's plain explorer copy.
- Add `plain_feature_name(wire_name: &str) -> Option<&'static str>` to `brightfield-conformance` for common unimplemented Mosaic features (`voronoi` -> `"Voronoi diagram"`, etc.), rewrite `why_drew_nothing`'s reasons in `crates/brightfield-render/src/scene.rs` as plain sentence fragments (updating its scene test), and in `crates/brightfield-shell/src/window/notices.rs` update blocking banner title/body (`"Brightfield does not support this feature yet, so that part of the chart is not shown."`), and split the `spec-advisories` title using `diagnostics.has_drawing_notes()`.

- [ ] **Step 5: Update affected diagnostic and check tests and verify**

Update exact/substring assertions in `brightfield-conformance` and the listed `brightfield-shell` test files.
Run:
```bash
cargo nextest run -p brightfield-conformance
cargo nextest run -p brightfield-render
cargo nextest run -p brightfield-shell --test shell -E 'test(chart_checks) | test(load_diagnostics) | test(colours_repeat_note) | test(axis_vocabulary) | test(bar_aggregate_highlight) | test(interval_slider) | test(plot_frame) | test(number_band) | test(line_over_time_kind) | test(protocol_panels_window) | test(export_cli)'
```
Expected: PASS (0 failed).

- [ ] **Step 6: Commit**

```bash
git add crates/brightfield-spec crates/brightfield-conformance crates/brightfield-render crates/brightfield-shell
git commit -m "Rewrite chart checks, diagnostic formatting, and spec load banners in plain language"
cargo xtask ci --step fmt
cargo xtask ci --step clippy
cargo xtask ci --step comment-citations
```

---

### Task 4: Folder-access sheets, permission prompts, and refusal banners (`brightfield-shell`)

**Files:**
- Modify: `crates/brightfield-shell/src/ask_grant.rs:135-268`
- Modify: `crates/brightfield-shell/src/refusal.rs:77-155`
- Modify: `crates/brightfield-shell/src/window/notices.rs:15-19, 375-390` (`REFUSED_TITLE`; keep `eprintln!("refused access: ...")` verbatim!)
- Modify: `crates/brightfield-shell/src/window/grants.rs:15-26, 278-325, 437-540`
- Modify: `crates/brightfield-shell/src/grants.rs` (`GrantError` Display strings)
- Modify: `crates/brightfield-shell/src/protocols_dir.rs` (`ClaimError`, `setting_problem`, `adopt`/`set_root_saying` strings)
- Modify: `crates/brightfield-shell/src/mac_grants.rs:60-70` (remove `"bookmark"` jargon)
- Modify: `crates/brightfield-shell/src/sources_browser.rs:240-245` (`"Grant a folder…"` -> `"Allow access to a folder…"`)
- Test: `crates/brightfield-shell/tests/refused_access.rs`, `crates/brightfield-shell/tests/open_makes_a_protocol.rs`, `crates/brightfield-shell/tests/sources_browser_view.rs`, `crates/brightfield-shell/src/ask_grant.rs` unit tests

**Interfaces:**
- Consumes: `docs/copy-standard.md`
- Produces:
  - `ask_grant::WHY_PROTOCOLS` = `"Choose where to keep your Protocols. Click Save to create the folder and let Brightfield use it."`
  - `ask_grant::WHY_PROTOCOLS_EXISTING` = `"Choose where to keep your Protocols. Click Open to let Brightfield use this folder."`
  - `window::REFUSED_TITLE` = `"Brightfield cannot access a file"`
  - Preserved invariant: `eprintln!("refused access: {}", ...)` in `window/notices.rs:283,353,368` unchanged.

- [ ] **Step 1: Write/update tests pinning plain permission copy and preserved stderr contract (Review Focus 3)**

In `crates/brightfield-shell/tests/refused_access.rs`:
- Update `a_refused_folder_a_grant_already_covers_is_not_asked_for` to assert the managed-edition covered-folder body contains `"Check the file's permissions"` (or `"permissions"`), does NOT contain `"Allow access"` or `"Grant access"`, and that `REFUSED_TITLE` is `"Brightfield cannot access a file"`.
- Keep assertions verifying stderr still contains verbatim `"refused access: "`.
In `crates/brightfield-shell/src/ask_grant.rs` unit tests, add `folder_prompts_contain_no_sandbox_grant_jargon` asserting none of `WHY_PROTOCOLS`, `WHY_PROTOCOLS_EXISTING`, `why_protocols_again`, `why_open`, `why_source`, `why_location`, `WHY_BROWSE` contains `"grant"` (case-insensitive).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo nextest run -p brightfield-shell --lib ask_grant::`
Expected: FAIL (`WHY_PROTOCOLS` still contains `"grants it"`).

- [ ] **Step 3: Rewrite permission prompts, refusal banners, and grant errors**

Apply the exact wording from Spec Section 4 across `ask_grant.rs`, `refusal.rs`, `window/notices.rs` (`REFUSED_TITLE` only, leaving `eprintln!("refused access: ...")` untouched), `window/grants.rs`, `grants.rs`, `protocols_dir.rs`, `mac_grants.rs`, and `sources_browser.rs`.

- [ ] **Step 4: Update remaining assertions and run `shell` and `managed` suites**

Update string assertions in `tests/refused_access.rs`, `tests/open_makes_a_protocol.rs`, and `tests/sources_browser_view.rs`.
Run:
```bash
cargo nextest run -p brightfield-shell --lib ask_grant:: refusal:: grants:: protocols_dir:: sources_browser::
cargo nextest run -p brightfield-shell --test shell -E 'test(refused_access) | test(open_makes_a_protocol) | test(sources_browser_view)'
cargo nextest run -p brightfield-shell --test managed -E 'test(refused_access)'
cargo nextest run -p brightfield-shell --features managed-edition --test managed -E 'test(refused_access)'
```
The covered-folder body is asserted only when the edition is the managed one, so the last command is the one that tests it. A sentence that opens with the system's name uses a sentence-start form (`"macOS"`, or `"Your system"` off macOS), keeping `SYSTEM`'s lowercase `"the system"` for mid-sentence use.
Expected: PASS (0 failed).

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell
git commit -m "Replace sandbox grant and refusal jargon with plain folder-access copy"
cargo xtask ci --step fmt
cargo xtask ci --step clippy
cargo xtask ci --step comment-citations
```

---

### Task 5: Chart, shelf, and engine faults plus panel gallery error cards and `NoteBand` (`brightfield-shell`)

**Files:**
- Modify: `crates/brightfield-shell/src/app.rs:105-115` (`ENGINE_REFUSED`)
- Modify: `crates/brightfield-shell/src/app/navigation.rs:11-25, 205-215` (`FRAME_OFF_THE_DATA`)
- Modify: `crates/brightfield-shell/src/navigation.rs:150-165` (`AxisRefusal`)
- Modify: `crates/brightfield-shell/src/app/shelf_edit.rs:20-35, 210-225, 485-545, 655-670`
- Modify: `crates/brightfield-shell/src/app/save.rs:10-48, 105-125, 575-590, 670-685`
- Modify: `crates/brightfield-shell/src/shelf_edit.rs`, `crates/brightfield-shell/src/shelf/settings.rs`
- Modify: `crates/brightfield-shell/src/protocol_panels.rs:150-336, 1232-1259` (`OpenProblem::message`, `PanelProblem::message`, `live_tile`, `NoteBand::of`)
- Modify: `crates/brightfield-shell/src/panel_tiles.rs:840-855, 900-935, 1020-1040`
- Test: `crates/brightfield-shell/tests/{protocol_panels,protocol_panels_window,protocol_archive,export_cli,export_pdf,shelf_settings_typed,shelf_settings_pointer}.rs` (`protocol_archive` is in the `managed` suite; the rest, `shelf_settings_typed` and its two tick-refusal baselines included, are in `shell`)

**Interfaces:**
- Consumes: `docs/copy-standard.md`, `brightfield_conformance::plain_feature_name` (Task 3)
- Produces:
  - `app::ENGINE_REFUSED` = `"Could not load data for this chart"`
  - `app::navigation::FRAME_OFF_THE_DATA` = `"No data in this view"`
  - `PanelProblem::message(&self) -> String` formats all 6 variants in sentence-cased plain English (formatting the 3 `ChartFinding`-backed variants cleanly inside Brightfield without touching `arc`) and remains shared with `export.rs` CLI stderr.
  - `NoteBand::of`: the overflow line reads `"…and {more} more notes about this chart: hover to read all"`. It has no singular form, since `more` is never below 2.

- [ ] **Step 1: Write failing tests for `NoteBand::of` pluralisation, `PanelProblem`/`OpenProblem` plain wording, and `shelf/settings.rs` format hints (Review Focus 5)**

In `crates/brightfield-shell/src/protocol_panels.rs` unit tests, add:
- `note_band_overflow_line_names_the_chart_and_counts_the_hidden_notes` asserting three notes at `max == 2` give the line `"…and 2 more notes about this chart: hover to read all"` and no line says `"panel"`.
- `open_and_panel_problems_use_plain_sentence_case_without_this_brightfield` asserting every `OpenProblem` and `PanelProblem` variant starts with an uppercase letter and contains neither `"this Brightfield"` nor `"pictures of the results"`.

In `crates/brightfield-shell/src/shelf/settings.rs` unit tests, add `format_refusal_uses_plain_examples_not_d3_format` asserting the format error message contains `",.0f"` and does not contain `"d3-format"`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo nextest run -p brightfield-shell --lib note_band_overflow_line_names_the_chart_and_counts_the_hidden_notes`
Expected: FAIL (the line still says `"about this panel: hover it for them all"`).

- [ ] **Step 3: Rewrite chart/shelf/engine faults and panel gallery error cards**

- Apply Spec Section 5 across `app.rs`, `app/navigation.rs`, `navigation.rs`, `app/shelf_edit.rs`, `app/save.rs`, `shelf_edit.rs`, and `shelf/settings.rs` (note: check `shelf_settings_ticks_refused_{light,dark}.png` with `cargo nextest run -p brightfield-shell --test shell shelf_settings_typed::`; if the tick-count refusal copy changed, re-baseline on the Apple M5 Max Mac Studio in the same task, or keep that single tick-count refusal line matched and update all other `shelf/settings.rs` lines cleanly).
- Apply Spec Section 10 across `protocol_panels.rs` (`OpenProblem::message`, `PanelProblem::message`, `live_tile`, `NoteBand::of`) and `panel_tiles.rs`.

- [ ] **Step 4: Update affected tests and verify**

Update assertions in `protocol_panels`, `protocol_panels_window`, `protocol_archive`, `export_cli`, `export_pdf`, `shelf_settings_typed`, and `shelf_settings_pointer`.
Run:
```bash
cargo nextest run -p brightfield-shell --lib app:: navigation:: shelf:: protocol_panels:: panel_tiles::
cargo nextest run -p brightfield-shell --test shell -E 'test(protocol_panels) | test(export_cli) | test(export_pdf) | test(shelf_settings)'
cargo nextest run -p brightfield-shell --test managed protocol_archive::
cargo nextest run -p brightfield-shell --features managed-edition --test managed protocol_archive::
```
Expected: PASS (0 failed).

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell
git commit -m "Rewrite chart faults, shelf hints, and panel error cards in plain language"
cargo xtask ci --step fmt
cargo xtask ci --step clippy
cargo xtask ci --step comment-citations
```

---

### Task 6: Operational shell banners and truthful run-failure summaries (`brightfield-shell`)

**Files:**
- Modify: `crates/brightfield-shell/src/window/run.rs` (add `summarise_run_failure`, update runner/trust/restricted/unsaved/failure banners)
- Modify: `crates/brightfield-shell/src/window/model_pane.rs:735-915` (use `summarise_run_failure(..., false)` without Run-log hint; clean unsaved/unread banners)
- Modify: `crates/brightfield-shell/src/window/notices.rs:210-255` (`folder-steps` and `protocol-reading-refused`)
- Modify: `crates/brightfield-shell/src/window/{save,open,sources,protocol_folder,preferences,closing,typed,situation,node_move,start,panel_tiles,boot,rails,downloaded_assets_state}.rs`
- Modify: `crates/brightfield-shell/src/{own_files,run,assets}.rs` (runner-error strings surfaced into banners)
- Test: `crates/brightfield-shell/src/window/run.rs` (unit tests), `crates/brightfield-shell/tests/{protocol_run_start,run_control,model_pane,open_makes_a_protocol,preferences}.rs` and whichever other files the grep in Step 4 finds (run affected shell/managed tests)

**Interfaces:**
- Consumes: `docs/copy-standard.md`
- Produces:
  - `pub(crate) fn window::run::summarise_run_failure(log: &str, run_log_key: Option<&str>) -> String`: the failed step's line when the log names one, then the line that says what went wrong, capped at 2 lines and ~240 chars so a long run log never covers the right rail. With `Some(key)` it appends `"\nOpen the Run log ({key}) for full details."`, where `key` is the `toggle-console` keystroke the window reads off the registry at boot (`window.rs`, near line 1093); `window/run.rs` passes it and `window/model_pane.rs` passes `None`.
  - One rule picks the line that says what went wrong, for the banner and for every caller of `first_error_line` (`model_pane.rs:894`, `node_preview.rs:443`, `preview_run.rs:253`), so one failed run never quotes two different errors. The rule must not pick a line where "error" appears only inside an identifier such as a step named `error_rates`: read the run logs arc writes (the fixtures the shell tests use) and choose, for example, the last matching line or a line that carries `Error:`. Apply the choice in `first_error_line` itself, say the rule in its doc comment, and keep the test's assertion fixed on the real error.

- [ ] **Step 1: Write failing unit tests for `summarise_run_failure` (Review Focus 4)**

In `crates/brightfield-shell/src/window/run.rs` unit tests, add:
```rust
#[test]
fn summarise_run_failure_quotes_the_shared_error_line_and_adds_the_run_log_hint_only_with_a_key() {
    let mut log = String::new();
    for i in 1..=35 {
        log.push_str(&format!("step load_{i}: ok\n"));
    }
    // An earlier line where "error" is only part of a step's name. The banner must never
    // quote it: whatever the rule, it picks the line that says what went wrong.
    log.insert_str(0, "step error_rates: ok\n");
    log.push_str("step build_sales: failed\nError: Binder Error: column \"rev\" not found\n");

    let with_hint = summarise_run_failure(&log, Some("⌘J"));
    assert!(with_hint.contains("column \"rev\" not found"));
    assert!(with_hint.contains("Open the Run log (⌘J) for full details."));
    assert!(with_hint.lines().count() <= 3);

    let without_hint = summarise_run_failure(&log, None);
    assert!(without_hint.contains("column \"rev\" not found"));
    assert!(!without_hint.contains("Run log"));
    assert!(without_hint.lines().count() <= 2);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo nextest run -p brightfield-shell --lib summarise_run_failure_quotes_the_shared_error_line_and_adds_the_run_log_hint_only_with_a_key`
Expected: FAIL (`summarise_run_failure` not defined).

- [ ] **Step 3: Implement `summarise_run_failure` and sweep operational banners**

- Implement `summarise_run_failure` in `window/run.rs`, passing the `toggle-console` key in `window/run.rs:818,869` and `None` in `window/model_pane.rs:908`.
- Apply Spec Section 6 across all listed `window/*.rs` files and `own_files.rs` / `run.rs` / `assets.rs`: replace `"runner"` leaks, `"Could not read arcform.yaml"`, `"The YAML editor's buffer"`, `"with something to see to"`, `"Only the file's load is shown"`, `"The rest of the drop was not added"`, `"This statement was not kept"`, and lowercase banner bodies. Leave already-clean banners (`closing.rs` wait/quit, `asset_gate.rs`, `apply.rs`) intact.

- [ ] **Step 4: Update affected operational banner tests and run suites**

Grep for any test asserting old banner strings (`rg -n "without a runner|Could not read arcform|buffer was not saved|something to see to|Only the file's load" crates/brightfield-shell/tests/`), update those assertions, and run:
```bash
cargo nextest run -p brightfield-shell --lib window::
cargo nextest run -p brightfield-shell --test shell
```
Expected: PASS (0 failed).

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell
git commit -m "Rewrite operational shell banners and summarise run-failure banners"
cargo xtask ci --step fmt
cargo xtask ci --step clippy
cargo xtask ci --step comment-citations
```

---

### Task 7: Confirmation modals, sheets, inline bands, and failure toasts (`brightfield-shell`)

**Files:**
- Modify: `crates/brightfield-shell/src/overlays.rs:1100-1280` (`CloseQuestion` titles, button labels, body lines)
- Modify: `crates/brightfield-shell/src/beyond_edition.rs:120-135, 315-355`
- Modify: `crates/brightfield-shell/src/window/trust.rs:20-60, 200-215, 535-545` (preserve `self.origin`!)
- Modify: `crates/brightfield-shell/src/downloaded_assets.rs:205-225, 595-650`
- Modify: `crates/brightfield-shell/src/preferences.rs:170-235`
- Modify: `crates/brightfield-shell/src/share_dialog.rs:115-140, 205-220`
- Modify: `crates/brightfield-shell/src/rosetta.rs:25-45`
- Modify: `crates/brightfield-shell/src/window/overlay.rs:200-212`
- Modify: `crates/brightfield-shell/src/window/{draft_chart,chart_choice,downloaded_assets_state,export,preferences,chart_rename_sheet,draft_save,share}.rs` (stiff/jargon `Toast::new` sites)
- Test: `crates/brightfield-shell/tests/{beyond_edition,downloaded_assets_sheet,share_protocol_window,close_question_every_way_out,close_question_keeps_unsaved,rename_chart}.rs` (and all matching `shell`/`managed` tests; `beyond_edition` is in `managed`, and `close_question_baseline` in `gpu` draws the close question, so run it and redraw its baseline on the Mac Studio only if its words changed)

**Interfaces:**
- Consumes: `docs/copy-standard.md`
- Produces: Plain, consistent copy across all confirmation modals, restricted bands, edition dialogs, and failure toasts, keeping already-clean success toasts (`"Saved {name}"`, `"Exported {name}"`, `"Opened {title}"`, `"Ran {protocol}"`) unchanged.

- [ ] **Step 1: Write failing unit tests for restricted band origin preservation and edition/modal wording**

In `crates/brightfield-shell/src/window/trust.rs` unit tests, add `restricted_band_keeps_origin_and_drops_repetitive_phrasing` asserting `Restricted::said()` includes `self.origin`, does not contain `"nothing it fetches is fetched"`, and does not contain `"pictures of the results"`.
In `crates/brightfield-shell/src/beyond_edition.rs` unit tests, add `beyond_edition_copy_drops_this_brightfield_jargon` asserting `NEWER_TITLE` and every `Reason` sentence does not contain `"this Brightfield"` or `"This Brightfield"`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo nextest run -p brightfield-shell --lib restricted_band_keeps_origin_and_drops_repetitive_phrasing`
Expected: FAIL.

- [ ] **Step 3: Rewrite modals, sheets, inline bands, and stiff toasts**

Apply Spec Sections 7 and 9 across `overlays.rs`, `beyond_edition.rs`, `window/trust.rs`, `downloaded_assets.rs`, `preferences.rs`, `share_dialog.rs`, `rosetta.rs`, `window/overlay.rs`, and the ~15 stiff failure/info `Toast::new` sites.

- [ ] **Step 4: Update affected assertions and run `shell` and `managed` suites**

Run:
```bash
cargo nextest run -p brightfield-shell --lib overlays:: beyond_edition:: downloaded_assets:: preferences:: share_dialog:: rosetta::
cargo nextest run -p brightfield-shell --test shell
cargo nextest run -p brightfield-shell --test managed
cargo nextest run -p brightfield-shell --features managed-edition --test managed
cargo nextest run -p brightfield-shell --test gpu --test-threads 1 close_question_baseline::
```
Expected: PASS (0 failed).

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell
git commit -m "Rewrite confirmation modals, restricted bands, and failure toasts in plain language"
cargo xtask ci --step fmt
cargo xtask ci --step clippy
cargo xtask ci --step comment-citations
```

---

### Task 8: Ribbon and key refusal sentences, docs sync, and full copy-hygiene gate (`brightfield-keys` + `brightfield-shell` + `docs/`)

**Files:**
- Modify: `crates/brightfield-keys/src/availability.rs:162-279` (every `Need::default_sentence` arm: 48 today, being 2 Sources, 5 Column, 13 Selected, 1 Grant and 27 Condition)
- Modify: `crates/brightfield-keys/src/registry.rs` (custom `Requirement::new` overrides and 5 `ReservedReason` strings)
- Modify: `crates/brightfield-shell/src/window/situation.rs` (`instead` refusal overrides)
- Modify: `crates/brightfield-shell/src/window/grid_pane.rs:630-665` (`UnheldGrid` body strings)
- Modify: `crates/brightfield-shell/src/window/trust.rs:61-78` (`run_refused`)
- Modify: `docs/chart-checks.md`, `docs/ribbon.md`, `docs/opening-a-protocol.md`, `docs/share.md`, `docs/app-sandbox.md` (sync quoted UI copy)
- Test: `crates/brightfield-keys/src/`, `crates/brightfield-shell/tests/ribbon.rs`, `crates/brightfield-shell/tests/overlay_wiring.rs`, `crates/brightfield-shell/tests/inspector_contract.rs`

**Interfaces:**
- Consumes: `docs/copy-standard.md`
- Produces: Plain, actionable ribbon/key refusal sentences using visible UI nouns (sidebar, table, step, column, filter, sort, chart), synced `docs/*.md`, and a passing workspace-wide copy-hygiene check.

- [ ] **Step 1: Write failing unit tests for `availability.rs` jargon removal**

In `crates/brightfield-keys/src/availability.rs` unit tests, add `default_sentences_use_plain_ui_nouns` iterating over all `Need` variants and asserting no sentence contains `"Outline's cursor"`, `"on the spine"`, `"band over its canvas"`, `"node in focus"`, `"where and order by"`, `"quantitative"`, or `"categorical"`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo nextest run -p brightfield-keys default_sentences_use_plain_ui_nouns`
Expected: FAIL.

- [ ] **Step 3: Rewrite `availability.rs`, `registry.rs`, `situation.rs`, `grid_pane.rs`, and `trust.rs`**

Apply Spec Section 8 across every `Need::default_sentence` arm, custom `Requirement::new` overrides, `ReservedReason`, `UnheldGrid` (`"This step has not produced a table yet."` / `"Rows will appear here when the run finishes."`), and `window/situation.rs` overrides.

- [ ] **Step 4: Sync verbatim UI copy quotes in `docs/*.md`**

Update `docs/chart-checks.md`, `docs/ribbon.md`, `docs/opening-a-protocol.md`, `docs/share.md`, and `docs/app-sandbox.md` wherever they quote banner headings, chart check lines, or refusal sentences rewritten in Tasks 2 to 8.

- [ ] **Step 5: Run full verification and copy-hygiene checks**

Run:
```bash
cargo nextest run -p brightfield-keys
cargo nextest run -p brightfield-shell --test shell
cargo nextest run -p brightfield-shell --test managed
cargo nextest run -p brightfield-shell --features managed-edition --test managed
cargo nextest run -p brightfield-shell --test gpu --test-threads 1
cargo xtask ci --step fmt
cargo xtask ci --step clippy
```
And run copy-hygiene greps across user-facing source strings (excluding comments/tests):
```bash
rg -n 'grants it|Grant a folder|was refused|without a runner|d3-format|this Brightfield|nothing it fetches is fetched|pictures of the results|materialised this node' crates/brightfield-spec/src crates/brightfield-conformance/src crates/brightfield-keys/src crates/brightfield-shell/src
```
Expected: the grep covers whole `src` folders, so it also prints comments and the negative assertions Tasks 5 and 7 add in `#[cfg(test)]` modules. Read each match: every one must be a comment or a test's banned-phrase assertion, and none a string the window can print. All tests, `fmt`, and `clippy` PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/brightfield-keys crates/brightfield-shell docs
git commit -m "Rewrite ribbon and key refusal sentences and sync docs with plain copy standard"
cargo xtask ci --step comment-citations
```
