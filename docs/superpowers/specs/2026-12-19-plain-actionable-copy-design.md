# Plain, Actionable Copy for Brightfield Banners, Diagnostics, and UI Notices

## Intent and why

Brightfield is built for **explorers**: people seeking an answer to a question who work the data themselves in a local-first desktop app rather than handing it off to a colleague or an agent. They are early adopters with middling technical depth (from advanced spreadsheet users, historians, and journalists to data engineers), and Brightfield's GUI, shelf, and panes are their way in, while the open specification layer underneath (SQL, Mosaic YAML, Data Package) also serves technical authors and agents.

During a newcomer's first hour, Brightfield should feel easy, fast, and clear. Today, many banners, chart quality checks, spec load diagnostics, folder-access prompts, refusal messages, and modals leak internal architecture, Mosaic YAML wire keys, component paths (`root.vstack[0].plot[1]`), perceptual metrics (`ΔE 8.4 < 20`), and macOS App Sandbox terms (`"Save makes the folder there and grants it."`, `"Brightfield was refused access"`, `"this window was started without a runner"`). Technical wording that an explorer has to decode becomes wallpaper that gets dismissed without action.

This project establishes a durable copy standard for Brightfield (`docs/copy-standard.md`) and applies it across every user-facing notice surface in the app: chart quality checks, spec load diagnostics and parse errors, panel gallery problem cards, folder-access sheets and refusal banners, chart and shelf faults, operational shell banners, confirmation modals and inline bands, ribbon and key refusal sentences, and toasts.

## Goals

- **Establish a durable copy standard (`docs/copy-standard.md`, linked from `CLAUDE.md`)** so future features and agents write to the same explorer-first standard and glossary.
- **Make every chart quality check actionable in GUI terms:** keep the neutral-blue, one-banner-per-rule layout, drop wire keys, component paths, and `ΔE` metrics, name charts cleanly (omitting chart location on single-plot charts), and tell the explorer what to adjust in the chart shelf.
- **Make spec load diagnostics understandable to both explorers and YAML authors:** remove duplicate `surface \`key\`:` prefixes and raw component paths (`root/vconcat[0]`), stop grouping drawing notes (such as repeated colours or blank marks) under a misleading *"had no effect"* heading, and rewrite all 45 `ParseWarning` messages so every YAML key is introduced by its plain human name with the exact key in parentheses, e.g. `The horizontal axis tick count (\`xTicks\`) needs a whole number from 1 to 1000, so Brightfield used the default tick count.`
- **Eliminate sandbox and internal-architecture jargon across the shell:** rewrite folder-access sheets, macOS permission banners, chart/shelf/engine faults, operational banners, confirmation modals, ribbon/key refusal sentences, and toasts so they speak in plain, calm, British English about what is visible on screen and what to do next.
- **Keep every existing behavioural contract and test suite green:** update assertions that pin old phrasing while preserving machine-parsed CLI contracts and keeping the banner layout clean at narrow widths.

## Non-goals

- **No redesign of notification components, severities, or layout geometry:** `NotificationLayer`, toast mechanics, banner placement, and the one-banner-per-check-rule structure stay unchanged.
- **No new interactive buttons or quick-fix actions inside banners:** this work rewrites copy and diagnostic formatting; adding click-to-fix actions inside banners is separate work.
- **No changes to internal code identifiers, CLI flags, YAML syntax, or machine-parsed stderr markers:** struct/variant names (`ParseWarning`, `CheckRule`, `GrantAsk`), `NotificationId` keys, and the headless `"refused access: "` stderr contract stay intact.
- **No changes to Protocol step names, SQL output, or raw error codes logged to the Run log console tab:** technical details stay available in the Run log and Editor tabs for people who open them, rather than being dumped raw into top-right banners.
- **No changes to marketing copy or documentation outside Brightfield's own `docs/`.**

## Anti-goals (what would make this a failure even if tests pass)

- **Losing searchability for YAML authors on hand-written spec warnings:** dropping the exact YAML key altogether from `ParseWarning` messages would leave someone editing a Mosaic file unable to find the setting that was not used. Every spec-setting warning must pair the plain phrase with the exact key in parentheses.
- **False reassurance or vague error messages:** replacing a technical error with *"Something went wrong"* or hiding what actually failed violates honesty and leaves the explorer stuck. Every error and warning must still state the real cause (when known) and a truthful next step.
- **Overlong banners that crowd the canvas or clip in tile note bands:** prose that explains a rule in three sentences pushes banners down over the chart and ellipsises inside the 2-line panel tile `NoteBand`. Copy must be short, scannable, and say each idea once.
- **Re-introducing "analyst" or playful/blaming tone:** on-screen text speaks to **"you"** (or **"explorer"** where a noun is needed), never *"analyst"*, and stays calm and matter-of-fact on blocked work, permissions, and data faults ("advise, do not police").
- **Breaking CLI or PDF export contracts:** breaking `"refused access: "` on stderr for headless capture or silently breaking `LoadDiagnostics::colours_repeat()` caption matching for PDF export is a regression.

## Approaches considered

Three scopes were considered before selecting the design:

1. **Copy standard plus the three technical-jargon surfaces (chart checks, spec diagnostics, and folder-access sheets):** targeted to the most visible first-hour jargon, keeping test churn smaller, but leaving stiff passive phrasing, `"runner"`, `"panel"`, `"spine"`, and `"d3-format specifier"` leaks in operational banners, ribbon refusals, modals, and toasts.
2. **Chart checks, banner framing, and folder sheets only (deferring the 45 `ParseWarning` bodies):** fastest diff, but leaving raw developer phrasing inside the amber spec-warning banner whenever someone opens a hand-written chart file.
3. **Full app-wide copy standard and sweep (Chosen):** writes `docs/copy-standard.md` and audits and rewrites all user-facing notice surfaces across `brightfield-spec`, `brightfield-conformance`, `brightfield-keys`, and `brightfield-shell`. Chosen by Hugh so Brightfield enters promotion with one consistent, plain voice across every banner, diagnostic, panel card, sheet, refusal, modal, and toast rather than fixing only half the surfaces.

## Constraints

- **Notification layout (`meridian-egui`):** banners are fixed at `480 px` wide with a `~398 px` text column; titles and bodies wrap cleanly clear of the dismiss button. Keep every banner title under `~52 characters` so it sits on one clean line beside the dismiss button, and keep body lines concise (no vertical scroll inside banners).
- **Panel tile note band (`protocol_panels.rs`, `panel_tiles.rs`):** `LoadDiagnostics::notes()` renders into a 2-line-per-note band (`NOTE_HEIGHT = 36 px`, `max_rows = 2`, max 2 notes shown before `"…and N more"`). Diagnostic messages returned by `notes()` must stay crisp enough to read within two narrow lines.
- **Headless stderr contract (`window/notices.rs`, `brightfield-shot.rs`):** `eprintln!("refused access: {}", ...)` is a machine-parsed contract asserted by headless exit-3 tests and MUST remain verbatim.
- **Typed repeated-colours detection (`diagnostics.rs`, `warnings.rs`, `export.rs`):** `LoadDiagnostics::colours_repeat()` currently finds the repeated-colours note via substring matching on `COLOURS_REPEAT_MARK` (`" colours, so the last "`). Replace this with a typed check (for example, a boolean or `DiagnosticKind` tag on `Diagnostic`) so prose edits cannot break Typst/PDF report captions.
- **GPU pixel baselines:** no committed PNG snapshot renders a `NotificationLayer` banner. One pair of committed snapshots (`shelf_settings_ticks_refused_light.png` and `shelf_settings_ticks_refused_dark.png`, driven by `crates/brightfield-shell/tests/shelf_settings_typed.rs`) renders an inline shelf refusal line from `shelf/settings.rs`. If that string changes, those two baselines must be redrawn on the Apple M5 Max Mac Studio (never from a hosted runner), or the inline tick-count refusal copy must be verified against them on the Mac Studio before merging.
- **Public repository rules:** no private planning identifiers, internal decision-record names, local paths, or em dashes (`—`) / en dashes (`–`) in user-facing copy, docs, or commit messages.
- **Deferred nightly tests:** `cargo xtask ci` defers `brightfield-shell`'s `shell`, `gpu`, and `managed` integration suites to nightly. Every implementation task must explicitly run the touched suites (`cargo nextest run -p brightfield-shell --test shell`, `--test managed`, and `--test gpu --test-threads 1` where affected).

## The Brightfield copy standard (`docs/copy-standard.md`)

`docs/copy-standard.md` becomes the single reference for UI copy, linked from `CLAUDE.md`'s Docs index. Its five rules:

1. **Lead with what happened, add practical impact, end with the next step.** Answer three questions in order: what happened or what to watch for, what changed on screen (only when not obvious), and what you can do next. Routine success toasts stay one short phrase (`"Saved sales.yaml"`, `"Ran orders"`).
2. **Say each idea once.** If the heading states the condition, the body adds new information (which chart or file, why, and the next step) rather than repeating the heading or echoing the attribute name twice.
3. **Speak in the explorer's visible world.** Use plain British English, address the reader as **"you"**, and name visible UI things (the chart title, horizontal/vertical axis, chart shelf, sidebar, folder name, button label). Never use `"analyst"`, internal paths (`root/vconcat[0]`), perceptual scores (`ΔE`), or OS sandbox terms.
4. **Pair every required YAML key with its plain name.** GUI-facing notices (chart checks, folder prompts, modals, operational banners, ribbon refusals, toasts) show no YAML wire keys at all. Hand-written Mosaic specification diagnostics lead with the plain human phrase and place the exact YAML key in parentheses so both explorers and YAML authors or agents recognise it (`The horizontal axis tick count (\`xTicks\`) ...`).
5. **Advise calmly, never blame or joke.** Match tone to consequence: matter-of-fact and helpful on advisories, direct and serious on blocked access, failed runs, or unsaved changes. Use sentence case for every title, body, refusal, and inline validation message (no lowercase sentence starts, no em dashes `—`).

### Jargon-to-plain glossary (enforced across all surfaces)

| Avoid in UI copy | Use instead |
|---|---|
| `analyst` | `you` (direct address) or `explorer` (noun) |
| `grant` / `granted` / `Grant a folder…` | `allow access` / `let Brightfield use` / `Allow access to a folder…` |
| `Brightfield was refused access` / `The system refused` | `Brightfield cannot access` / `macOS blocked access to` (or `Your system blocked access to` off macOS) |
| `was refused` (on chart controls / engine) | `Cannot change ...` / `Could not load data for this chart` |
| `runner` / `arc runner` | `Brightfield's engine` or omit (e.g., `Brightfield cannot run Protocols in this window.`) |
| `arcform.yaml` / `manifest` | `the Protocol file` (only include `arcform.yaml` in parentheses when a parse error points at the file itself) |
| `plot` / `root.vstack[0].plot[1]` | `chart` / chart title, `name`, `"This chart"`, or `"Chart 2"` |
| `panel` (when referring to a chart or view in banners/refusals) | `chart` or `dashboard` (keep `Panel` only where referring specifically to the Protocol Panels gallery/feature) |
| `spine` / `asset` / `node` (in refusal sentences) | `sidebar` / `table` or `step` (keep `step` and `table`, avoid `asset` and `node` in error/refusal prose) |
| `buffer` (editor) | `editor changes` or `file` |
| `asset action` | `download` / `update` / `removal` (name the actual action) |
| `materialised` / `when the run lands` | `created` / `when the run finishes` |
| `d3-format specifier` | `number format` (with concrete examples like `,.0f` or `.1%`) |
| `where` / `order by` (as nouns in UI refusals) | `filter` / `sort` |
| `brightfield` (lowercase in prose) | `Brightfield` |
| `—` (em dash in UI sentences) | `.`, `:`, `,`, or `;` |

## Surface-by-surface design

### 1. Structural changes to the diagnostic pipeline

Three small architectural changes eliminate the root causes of technical diagnostic copy:

1. **Human-readable chart naming (`chart_label` replacing raw component paths in `plot_label`):**
   - Replace raw path output (`root/vconcat[0] (`upper`)`) in user-facing diagnostics with a helper taking `(plot_index: usize, total_plots: usize, plot: &PlotNode)` (or equivalent in `crates/brightfield-spec/src/layout/frame.rs`):
     - If `resolve_plot_title(plot)` is `Some(title)`: return `title` (quoted or named naturally, e.g. `"Revenue"`).
     - Else if `plot.attributes.get("name")` is a non-empty string `name`: return `name`.
     - Else if `total_plots <= 1`: return `None` so sentences open with `"This chart"` instead of `"root"`.
     - Else (`total_plots > 1`): return `format!("Chart {}", plot_index + 1)` (1-based in `collect_plot_nodes` document order).
   - A key set under `plotDefaults:` and a single unnamed chart's own key are different cases. `ParseWarning::UnreadAxisAttribute { plot: None }` means `plotDefaults:` today, so its origin becomes a three-case type (`PlotDefaults`, `ThisChart`, `Named(String)`) in place of `Option<String>`, with the `plotDefaults:` wording ("every chart in this file") beside the per-chart wording.
   - Move `ParseWarning::UnreadAxisAttribute` collection from mid-walk (`crates/brightfield-spec/src/parse/walk.rs:710`) to post-walk (alongside `refuse_unframed_plots` in `crates/brightfield-spec/src/parse.rs`) so every plot-scoped warning has `plot_index` and `total_plots`. Update `ParseError::PlotFrame` (`crates/brightfield-spec/src/error.rs`, built by `refuse_unframed_plots` in `crates/brightfield-spec/src/parse.rs`) to use the same human chart naming so no user-facing diagnostic or parse error prints raw `root/hconcat[1]` component paths. Keep `ComponentPath` internally for editing/focus logic; never print it in banner or error prose.
2. **Stop `Diagnostic::fmt` from double-prefixing (`crates/brightfield-conformance/src/diagnostics.rs`):**
   - `Diagnostic` keeps its structured fields (`severity`, `wire_name`, `surface`, `message`) so conformance tests, grouping (`blocking_names`), and `LoadDiagnostics` queries keep working cleanly.
   - Change `Diagnostic::fmt` (and banner body rendering in `say_load_diagnostics` / `sync_check_banners`) to print `self.message` directly rather than prepending `"{surface} `{wire_name}`: "`. Every diagnostic's `message` is already a complete, self-contained sentence (with `(\`key\`)` where appropriate for YAML spec diagnostics).
   - Add a typed flag/kind on `Diagnostic` (e.g. `pub is_colours_repeat: bool` or `DiagnosticKind`) so `LoadDiagnostics::colours_repeat()` no longer depends on substring matching `COLOURS_REPEAT_MARK`.
3. **Accurate advisory banner grouping (`crates/brightfield-shell/src/window/notices.rs`):**
   - **Blocking banner:** Title `"Cannot show <plain feature name>"` (or `"Cannot show \`{name}\`"` when no plain alias exists, e.g. `"Cannot show Voronoi diagram (\`voronoi\`)"`). Body: `"Brightfield does not support this feature yet, so that part of the chart is not shown."` (noting count when > 1 occurrence in the document).
   - **Advisory banner (`spec-advisories`):** Distinguish pure *"unused setting"* advisories from drawing/behaviour notes with a typed classification on `Diagnostic`, set by one exhaustive match over `ParseWarning`. An unused setting is only a warning whose message says a key was ignored or fell back to its default and nothing else about the drawing changed (the invalid, unread or unrecognised plot-attribute and option variants). Every other advisory is a note: `ColoursRepeat`, `VersionMismatch`, `MarkDrewNothing`, `ColourNameShadowsColumn`, `MarkCannotProject`, `UnconsumedChannelTransform`, `UnknownAggregate`, `IntervalSliderIncomplete`, `Unimplemented`, `IntervalBrushUnderCurvedProjection`, `ParamTypeMismatch`, the interactor, legend and highlight binding warnings, and any other whose message says something was not drawn, was drawn differently or does not work. If all advisory lines are unused/ignored settings, title is `"1 setting in {document} was not used"` / `"{n} settings in {document} were not used"`. If any drawing/behaviour notes are present alongside or instead of unused settings, use `"Notes about {document}"` (or `"1 note about {document}"` / `"{n} notes about {document}"`) so the heading never falsely claims a repeated-colour or blank-mark note *"had no effect"*.

### 2. Chart quality checks (`CheckRule`, `compose.rs`, `notices.rs`)

An earlier decision opened each check line with the spec wire key (`plot \`yScale\`: ...`) to match ignored-setting lines. This design supersedes that line-format rule while preserving the neutral-blue (`Severity::Info`), one-banner-per-rule structure and single-line headings:

- **`CheckRule::ZeroBaseline`**
  - Heading: `"Bars on an axis without zero"` (or `"Bars start above zero"` when all findings are fixed ranges; keeping one static heading `"Bars on an axis without zero"` fits both log scales and fixed ranges cleanly in 28 chars).
  - Fixed numeric range omitting zero:
    - Single unnamed chart: `"This chart's vertical axis starts at 100 instead of 0, which can exaggerate differences in bar height. Clear the axis range in the chart shelf to include zero."` (adapts `vertical`/`horizontal` from `Channel::Y`/`Channel::X`, and `"ends at -10"` when `max < 0.0`).
    - Named/multi-plot chart: `"Revenue starts its vertical axis at 100 instead of 0, which can exaggerate differences in bar height. Clear the axis range in the chart shelf to include zero."`
  - Log or symlog scale on bars/areas:
    - `"This chart uses a log scale on its vertical axis, where bar lengths cannot be compared proportionally. Switch the axis scale to linear in the chart shelf."` (substituting `symlog` as `"symlog"` or `"symmetric log"` and chart name when present).
- **`CheckRule::RedGreenPalette`**
  - Heading: `"Hard to tell apart with red-green colour blindness"` (50 chars, fits one line beside `×`).
  - Body:
    - Single unnamed chart: `"Colours 1 (#d62728) and 2 (#2ca02c) look too similar with red-green colour blindness. Pick a colour-blind-safe palette in the chart shelf."`
    - Named/multi-plot chart: `"In Revenue, colours 1 (#d62728) and 2 (#2ca02c) look too similar with red-green colour blindness. Pick a colour-blind-safe palette in the chart shelf."`
  - Drops `plot \`colorRange\`:`, `root.plot[0]`, and `(ΔE 8.4 < 20)`.

### 3. All 45 `ParseWarning` variants (`crates/brightfield-spec/src/parse/warnings.rs`)

Rewrite every `ParseWarning::Display` arm to follow three rules: (a) open with the plain human concept plus the exact YAML key in parentheses (`plain phrase (\`key\`)`), (b) state plainly what Brightfield drew instead, and (c) use zero em dashes, zero `"this build"`, zero `"render path"`, zero `"degrades"`, zero `"guarded off"`, and human chart labels (omitting chart label on single-plot specs).

Representative mapping across the six themes (the builder applies the same template across all 45 variants):

- **Axis, scale, ticks, and domain (15):**
  - `InvalidTickCount`: `"The {axis} axis tick count (\`{attribute}\`) needs a whole number from 1 to 1000, so Brightfield used the default tick count."` (using `crate::layout::MAX_TICK_COUNT`, currently `1000`)
  - `InvalidGridSwitch`: `"The {axis} gridline setting (\`{attribute}\`) must be true or false, so Brightfield ignored it."`
  - `InvalidAxisEndSwitch`: `"The {axis} axis rounding setting (\`{attribute}\`) must be true or false, so Brightfield ignored it."`
  - `InvalidAxisReverseSwitch`: `"The {axis} axis direction setting (\`{attribute}\`) must be true or false, so Brightfield ignored it."`
  - `AxisEndsThroughZeroOnLog`: `"{chart_prefix}The {axis} axis range (\`{attribute}: {value}\`) crosses zero, which a log scale cannot show, so Brightfield fit the axis to your data."`
  - `UndrawnScale`: `"{chart_prefix}The {axis} axis scale (\`{attribute}: {value}\`) is not supported yet, so Brightfield drew it {fallback}."`
  - `TickFormatOnWrongAxis`: `"The {axis} tick format (\`{attribute}: {value}\`) is a {format} format on a {axis_kind} axis, so Brightfield used the default labels."`
  - `UnreadAxisAttribute`: `"The axis setting \`{attribute}\` is not supported yet, so Brightfield drew {target} without it."`
  - `NonNumericInset` / `NonStringLabel` / `InvalidTickFormat` / `UnreadDateDirective` / `AxisAttributeOnWrongAxis` / `UnreadAxisEnds` / `AxisEndsOnFixedAxis`: same plain-name + `(\`key\`)` + visible-result pattern.
- **Colours and palette (3):**
  - `UnreadColourKey`: `"The colour setting \`{attribute}\` (\`{value}\`) is not recognised, so Brightfield used the default colours."`
  - `ColourNameShadowsColumn`: `"\`{field}: {name}\` matches both a colour name and a column in \`{source}\`. Brightfield drew it as the colour \`{name}\`; grouping binned rectangles by a column is not supported yet."`
  - `ColoursRepeat`: `"{categories} series share {palette} colours, so the last {overflow} are grouped as \"Other\". Highlight the series you care about or split the chart."`
- **Marks, channels, aggregates, and transforms (5):**
  - `UnconsumedMarkOption`: `"The \`{key}\` option on \`{mark}\` is not supported yet, so it had no effect."`
  - `UnconsumedSort`: `"Sorting on \`{mark}\` (\`sort\`) is not supported in this form, so rows stayed in query order (and any \`limit\` beside it was skipped)."`
  - `UnconsumedChannelTransform`: `"The \`{transform}\` transform on \`{channel}\` is not supported yet, so this layer drew nothing."`
  - `UnknownAggregate`: `"The aggregate \`{name}\` on \`{field}\` is not recognised, so Brightfield drew the raw values instead."`
  - `MarkDrewNothing`: `"The \`{mark}\` layer drew nothing: {reason}."` (ensure `why_drew_nothing` reasons in `compose.rs` are plain sentence fragments with no internal jargon).
- **Interactors, legends, highlights, params, and inputs (12):**
  - Replace `"interactor"`, `"param"`, `"subscribers"`, `"stays inert"`, `"is guarded off"`, `"withheld"` with plain interaction language: e.g. `DeadParam`: `"The parameter \`{name}\` is not used by any chart or control."`; `InteractorBindingMissing`: `"An interactive selection references \`{name}\`, which is not declared under \`params:\`."`; `LegendBindingMissing`: `"The legend references \`{name}\`, which is not declared under \`params:\`, so clicking it will not filter the chart."`; `HighlightOnNonAdditiveAggregate`: `"Highlighting on \`{selection}\` is turned off for \`{mark}\` with \`{aggregate}\`: part-of-whole bars require \`count\` or \`sum\`."`; `IntervalSliderIncomplete`: `"A range slider is missing a fixed {missing} value, so the slider was not shown."` (dropping raw component `path`).
- **Projections, regions, and layout (7):**
  - Replace `"plot with a projectionType"`, `"do not invert separately"`, `"no interval brush is installed"` with plain map language: e.g. `UnknownProjection`: `"The map projection (\`projectionType: {value}\`) is not supported yet, so Brightfield drew the chart flat."`; `IntervalBrushUnderCurvedProjection`: `"Drag-to-filter (\`{interactor}\`) is not available on a curved \`{projection}\` map projection."`; `InvalidRegionsSwitch`: `"The dense-regions setting (\`regions: {value}\`) only accepts \`off\`, so Brightfield left regions on."`
- **Version and general (3):**
  - `UnknownOption`: `"The setting \`{key}\` is not recognised, so Brightfield ignored it."` (omitting raw `root/vconcat[0]` path where redundant or replacing with clean chart label).
  - `Unimplemented`: `"The {surface} \`{name}\` is not supported yet, so it was not drawn."`
  - `VersionMismatch`: `"This chart was written for Mosaic {declared}; Brightfield supports {supported}."`

### 4. Folder-access sheets, grant prompts, and refusal banners

Files: `ask_grant.rs`, `window/grants.rs`, `refusal.rs`, `grants.rs`, `protocols_dir.rs`, `mac_grants.rs`, `sources_browser.rs`, `window/notices.rs`.

- **First-launch Protocols Save sheet (`ask_grant.rs`):**
  - `WHY_PROTOCOLS`: `"Choose where to keep your Protocols. Click Save to create the folder and let Brightfield use it."`
  - `WHY_PROTOCOLS_EXISTING`: `"Choose where to keep your Protocols. Click Open to let Brightfield use this folder."`
  - `why_protocols_again`: `"Brightfield needs permission to use {folder} again to keep your Protocols there. Click Open to allow access."`
  - `why_open`: `"Brightfield needs permission to open {folder} for the files you chose. Click Open to allow access."`
  - `why_source`: `"Brightfield needs permission to read sources from {folder}. Click Open to allow access."`
  - `why_location`: `"Brightfield needs permission to move your Protocol into {folder}. Click Open to allow access."`
  - `WHY_BROWSE`: keep `"Choose a folder for Brightfield to read sources from."`
- **Sources browser entry (`sources_browser.rs`):** `"Grant a folder…"` -> `"Allow access to a folder…"`
- **Refused-access banner (`window/notices.rs`, `refusal.rs`):**
  - `REFUSED_TITLE`: `"Brightfield cannot access a file"` (or `"Brightfield cannot access this folder"` / `"macOS blocked access"`; `"Brightfield cannot access a file"` works across macOS and non-macOS and stays under 35 chars).
  - `Refusal::sentence` & `Refusal::remedy`:
    - A sentence that opens with the system's name uses its sentence-start form, `"macOS"` on macOS and `"Your system"` elsewhere; `SYSTEM`'s lowercase `"the system"` is for mid-sentence use only.
    - `ModelRead` / `SourceRead`: `"{SYSTEM} blocked access to {path}, so this Protocol is shown without it. {remedy}"`
    - `Run` / `Write`: `"{SYSTEM} blocked access to {path}, so the run could not finish. {remedy}"`
    - `Open`: `"{SYSTEM} blocked access to {path}, so the Protocol could not open. {remedy}"`
    - `StepFile`: `"Brightfield cannot read {rel_path}: {SYSTEM} blocked access. Check the file's permissions, then open the Protocol again."`
    - Remedies:
      - Managed edition (needs permission): `"Allow access to {folder}, then try again."`
      - Managed edition (already allowed, OS permissions): `"Brightfield has folder access to {folder}, but {SYSTEM} still blocked it. Check the file's permissions, then open the Protocol again."`
      - Full edition: `"Allow Brightfield to read {folder} in System Settings > Privacy & Security > Files and Folders (or check its permissions), then open the Protocol again."`
  - `why_refused`: `"Brightfield needs permission to open {folder} so it can load this Protocol in full. Click Open to allow access."`
- **Grant banners (`window/grants.rs`, `grants.rs`, `protocols_dir.rs`, `mac_grants.rs`):**
  - `NEEDS_GRANT_TITLE`: keep `"Brightfield needs access to a folder"`.
  - `NEEDS_GRANT_BANNER` body: `"Nothing was opened yet. Allow access to {folders} to open your files."` (replaces *"so nothing is drawn half-read. Grant access..."*).
  - `GRANT_WAITING_BANNER`: Title `"Finish the open folder prompt first"` / Body `"Brightfield is waiting for you to choose a folder. Try again once that prompt closes."`
  - `NO_PROTOCOLS_FOLDER_BANNER` & `PROTOCOLS_FOLDER_OUT_OF_REACH_BANNER`: stop anthropomorphising Preferences (*"and Preferences can choose another"* -> *"or pick another folder in Preferences"*), replace fallback `"it is not granted"` with `"Brightfield does not have permission to open it"`.
  - `grants.rs`, `protocols_dir.rs`, `mac_grants.rs`: replace `"grant it again"`, `"the grant did not resolve"`, `"the bookmark resolved to a URL with no path"`, `"the system refused it"` with plain permission wording.

### 5. Chart faults and shelf/engine refusals

Files: `app.rs`, `app/navigation.rs`, `navigation.rs`, `app/interact.rs`, `app/shelf_edit.rs`, `app/save.rs`, `shelf_edit.rs`, `shelf/settings.rs`.

- `ENGINE_REFUSED` (`app.rs:109`): `"Could not load data for this chart"` (instead of *"The chart is missing data the engine refused to query"*). Keep the concise engine detail in the body when present, stripped of redundant boilerplate where practical.
- `FRAME_OFF_THE_DATA` (`app/navigation.rs`): Title `"No data in this view"` / Body `"Nothing falls inside this range. Reset the view to bring the chart back to your data."`
- `AxisRefusal` (`navigation.rs`): Sentence case, no em dash, no `"plot"`: `"The {axis} axis shows categories; pan and zoom require numbers or dates."` / `"This chart has no {axis} axis to zoom or pan."`
- `app/shelf_edit.rs`: Sentence-case titles with clear meaning: `"Cannot change the scale here"`, `"Cannot toggle normalise here"`, `"Cannot toggle regions here"`, `"Could not update the chart"` (covers both column and mark edits instead of saying `"The column could not be put on the chart"` when placing a mark!), `"Could not load chart data"`, `"This chart has no live data connection."`
- `app/save.rs`: Sentence-case, drop `plot at {plot}` path leakage, plain version-restore errors (`"This version could not be opened"`, `"This window does not keep version history for this chart."`, `"Could not write this change into the chart file: {refusal}"`).
- `shelf/settings.rs`: Sentence-case every inline refusal and hint; replace `"d3-format specifier"` with `"Use a number format like ,.0f or .1% (ending in {letters})."`; make range, pivot, steps, and colour-reversal refusals plain and direct (`"Enter two numbers for the range; \"{quoted}\" is not a number."`, `"Enter a number between 2 and {MAX} for steps."`, `"Custom ranges on date axes are not supported yet."`, `"Only scatter-plot colours can be reversed."`). Check whether the tick-count refusal text affects `shelf_settings_ticks_refused_{light,dark}.png` and re-baseline those two PNGs on the Mac Studio if changed.

### 6. Operational shell banners (`window/*.rs`, ~64 sites)

Sweep all 19 `window/*.rs` files containing operational `Notification::new` banners against the copy standard. Already-clean banners (`window/closing.rs` wait/quit notices, `window/asset_gate.rs`, `window/apply.rs`) stay untouched. Targeted fixes:

- **Runner jargon (`run.rs`, `open.rs`, `save.rs`, `sources.rs`, `boot.rs`, `rails.rs`, `downloaded_assets_state.rs`, `own_files.rs`, `run.rs`, `assets.rs`):** replace `"without a runner to hand the run to"` / `"No arc runner is available"` with `"Brightfield cannot run Protocols in this window."` (or `"Brightfield could not start its background engine: {e}"` when spawning fails). Ensure every banner body starts with a capital letter.
- **Run failures (`window/run.rs:818,869` vs `window/model_pane.rs:908`):** keep title `"The run did not finish"` / `"The run did not start"`. In `window/run.rs` (where `settle_console_log` populates the Run log and the console rail is drawn), summarise the banner body to the first relevant error line (up to ~2 lines) followed by `"Open the Run log ({key}) for full details."`, where `{key}` is the platform's `toggle-console` keystroke as the registry prints it (`⌘J` on macOS, Ctrl+J elsewhere), never a hard-coded glyph (preserving the full log in the Run log tab and stderr). In `window/model_pane.rs:908` (where the model pane does not draw or populate the console rail), show a concise failure summary in the banner without pointing to `"Open the Run log (⌘J)"`, so Brightfield never gives an instruction the current view cannot fulfil.
- **Manifest and folder steps (`window/notices.rs:214-252`):**
  - `"The steps saved beside this file could not be read"` -> `"Could not read saved steps"` / `"{why}. Showing only the raw file for now."`
  - `"Could not read arcform.yaml"` -> `"Could not read this Protocol file"` / `"{why}. Check arcform.yaml for syntax errors and reopen the Protocol."`
- **Unsaved/panel/editor/move/preferences/sources banners:**
  - `window/save.rs`: `"The YAML editor's buffer was not saved"` -> `"Could not save editor changes"`; `"These edits were not saved"` -> `"Could not save changes"`; `"This window has no Protocol to save the chart beside."` -> `"Open or create a Protocol before saving this chart."`; removed step SQL file leftover adds remedy (`"You can delete it manually from the Protocol folder."`).
  - `window/run.rs` & `window/panel_tiles.rs`: replace `"The panel was not opened over unsaved edits"` / `"before going back to every panel"` with `"Save or undo your chart edits first"` / `"Save or undo your edits before returning to the gallery."`
  - `window/trust.rs` & `window/run.rs`: shorten `"This Protocol is not trusted, so it was not run"` -> `"Trust this Protocol before running it"` and `"This Protocol is restricted, so it was not run"` -> `"This Protocol cannot run yet"`.
  - `window/preferences.rs`: `"The Protocols moved, with something to see to"` -> `"Moved most Protocols, with some issues"`; `"The default-app answer was not kept"` -> `"Could not save your default-app choice"`; `"macOS kept some files with the apps they had"` -> `"Some file types still open in other apps"`.
  - `window/protocol_folder.rs`: `"This Protocol's folder is no longer there"` -> `"This Protocol's folder was moved or deleted"` / `"Changes cannot be saved to the original location. Move or save a copy elsewhere."`
  - `window/sources.rs` & `window/typed.rs` & `window/closing.rs` & `window/situation.rs`: replace passive/clunky phrasing (`"The rest of the drop was not added"` -> `"Only the Protocol was opened"`, `"This statement was not kept"` -> `"Could not save this step on a join"` / `"Save steps on one of the source tables instead of a join."`, `"The Versions panel lists them as closed unsaved."` -> `"Your unsaved edits were saved to Versions so you can recover them later."`).

### 7. Confirmation modals, sheets, and inline canvas bands

Files: `overlays.rs`, `beyond_edition.rs`, `window/trust.rs`, `downloaded_assets.rs`, `preferences.rs`, `share_dialog.rs`, `rosetta.rs`, `asset_confirm.rs`, `window/overlay.rs`.

- **`overlays.rs` (`CloseQuestion`):** tighten verbose button labels (`"Keep as a version and rename"` -> `"Save version and rename"`, `"Keep editing, and leave it"` -> `"Keep editing"`) and stiff body lines (`"{name} holds a chart edit that is not saved."` -> `"{name} has unsaved chart changes."`).
- **`beyond_edition.rs`:** `"This Brightfield can't run this Protocol"` -> `"A newer version of Brightfield is needed"`, `"This edition can't run this Protocol"` -> `"This Protocol needs the full edition of Brightfield"`. Tighten the 9 `Reason` sentences to remove double `"this edition"` and `"this Brightfield"`.
- **`window/trust.rs` (inline restricted band):** preserve `self.origin` and replace `"It came from {}. Its steps do not run, nothing it fetches is fetched, and its charts are pictures of the results it came with, until you trust it."` with `"From {}. Steps will not run and external data will not be fetched until you trust this Protocol. Charts show saved results only."` Hover: `"Allow this Protocol to run steps and update charts."`
- **`downloaded_assets.rs`:** replace `"Pinned (set in arcform.yaml packs:)"` -> `"Pinned by this Protocol"`, `"Wait for the current asset action to finish."` -> `"Wait for the current download or update to finish."`, tighten `"Used by open Protocol (rolling)"` -> `"Used by this Protocol (latest)"`.
- **`preferences.rs`:** replace cryptic `"Each moves as Location moves one, and the move stops at the first that cannot."` with `"Brightfield will move each Protocol one by one and stop if a folder cannot be moved."`
- **`share_dialog.rs`:** clarify `"A copy the receiver points at would make a different Protocol."` and remove capitalised `"Trust"` jargon (`"so charts still show before the recipient trusts the Protocol"`).
- **`rosetta.rs`:** `"Download the Apple Silicon image from {} instead."` -> `"Download the Apple Silicon version from {} instead."`
- **`window/overlay.rs`:** `"would then open"` -> `"will open"` in `default_app_body`. Keep `telemetry/ui.rs` and `ExportReportConfirm` (already clear).

### 8. Ribbon and key refusal sentences

Files: `crates/brightfield-keys/src/availability.rs`, `crates/brightfield-keys/src/registry.rs`, `crates/brightfield-shell/src/window/situation.rs`, `crates/brightfield-shell/src/window/grid_pane.rs`, `crates/brightfield-shell/src/window/trust.rs`.

- Rewrite unmet-need sentences in `availability.rs` (42 arms) and custom overrides in `registry.rs` (15 arms) + `window/situation.rs` + `window/grid_pane.rs` so they use visible UI nouns and end with a clear next step:
  - `"under the Outline's cursor"` -> `"Select a column in the table first."` (with `"number column"`, `"text or category column"`, `"date or time column"`, `"true/false column"` instead of `"quantitative"` / `"categorical"`).
  - `"an asset selected on the spine"` / `"a step selected on the spine that can be removed"` -> `"Select a table or step in the sidebar first."` / `"Select a removable step in the sidebar first."`
  - `"trust it from the band over its canvas"` -> `"Trust this Protocol in the banner above."`
  - `"waits for the run under way"` -> `"Wait for the current run to finish."`
  - `"save it to read the rows of the node in focus"` -> `"Save the Protocol to view rows for this step."`
  - `"save or clear the where and order by first"` -> `"Save or clear your filter and sort first."`
  - `"The where condition is already recorded; record or empty order by to change it."` -> `"Save or clear the sort before changing this filter."`
  - `"close the panels first"` / `"open a panel from its tile"` / `"the model and the panels open no other chart"` -> use `"chart"` / `"Protocol gallery"` consistently.
  - `window/grid_pane.rs`: replace `"Nothing has materialised this node yet."` / `"when the run lands"` with `"This step has not produced a table yet."` / `"Rows will appear here when the run finishes."`
  - `registry.rs` (`ReservedReason`): plain phrases (`"Requires command history"`, `"Requires an active focus target"`, `"Requires an open workspace"`, `"Requires keyboard chart editing"`, `"Requires multi-chart focus"`).
- Note: keep `docs/ribbon.md`'s documented `export-report-pdf` refusal sentences aligned if any wording changes there.

### 9. Toasts (`Toast::new`, ~68 sites across `window/*.rs`)

Audit all ~68 toast sites; keep concise success toasts (`"Saved {name}"`, `"Exported {name}"`, `"Opened {title}"`, `"Renamed to {name}"`, `"Ran {protocol}"`, `"Copied the chart as a picture"`) unchanged, and rewrite the ~15 stiff or jargon-heavy failure/info toasts:

- `window/draft_chart.rs`: `"A choropleth needs arc to add the countries to the Protocol."` -> `"Could not add country boundaries to this Protocol."`; `"The countries the unsaved map added to the Protocol could not all be taken back: {why}"` -> `"Could not undo all map changes: {why}"`; `"The new chart could not be drawn: {why}"` -> `"Could not display the new chart: {why}"`.
- `window/chart_choice.rs`: `"No run has made {table_label} yet: run the Protocol first"` -> `"Run the Protocol first to create {table_label}."`; `"{label} could not be drawn: {e}"` -> `"Could not display {label}: {e}"`.
- `window/downloaded_assets_state.rs`: `"Asset action failed: {err}"` -> `"Could not update downloaded assets: {err}"`.
- `window/export.rs`: `"The chart could not be drawn as a picture: {why}"` -> `"Could not export chart image: {why}"`; `"Exporting the report stopped unexpectedly."` -> `"Report export stopped unexpectedly. Try exporting again."`
- `window/trust.rs`: `"A folder above this Protocol trusts it: remove that folder in Preferences, Trusted folders, to stop trusting it"` -> `"This Protocol is trusted through a parent folder. Remove that folder in Preferences > Trusted folders to untrust it."`
- `window/preferences.rs`, `window/chart_rename_sheet.rs`, `window/draft_save.rs`, `window/share.rs`: tighten passive phrasing to active `"Could not ..."` with clear next steps.

### 10. Panel gallery error cards and note band (`protocol_panels.rs`, `panel_tiles.rs`)

Files: `crates/brightfield-shell/src/protocol_panels.rs` (`OpenProblem::message`, `PanelProblem::message`, `ProtocolPanels::live_tile`, `NoteBand::of`) and `crates/brightfield-shell/src/panel_tiles.rs`.

- Rewrite `OpenProblem::message()`, `PanelProblem::message()`, and `ProtocolPanels::live_tile()` in sentence case, replacing `"this Brightfield"`, `"pictures of the results it came with"`, and bare unsupported wire names (`waffleY`) with plain wording (pairing any Mosaic wire name with its plain feature name, matching Section 1's blocking-banner style).
- Keep `OpenProblem` and `PanelProblem` shared with `brightfield export` CLI stderr (`export.rs`) so the GUI gallery and headless CLI stay one source of truth (updating `export_cli` and `export_pdf` tests accordingly).
- For the three `PanelProblem` variants that currently delegate to `arc::ChartFinding::to_string()` (in the external `arc` crate), format them cleanly in Brightfield's own `PanelProblem::message()` without modifying `arc`.
- Reword `NoteBand::of`'s overflow line to `"…and {more} more notes about this chart: hover to read all"`. It needs no singular form: the line appears only when the notes outnumber the rows, so `more` is never below 2.
- Update existing repo docs that quote verbatim copy changed by this sweep (`docs/chart-checks.md`, `docs/ribbon.md`, `docs/opening-a-protocol.md`, `docs/share.md`, `docs/app-sandbox.md`).

## Decisions made vs calls left to the builder

### Decided with Hugh

- **Audience:** Brightfield writes for **explorers** (`"you"` on screen; never `"analyst"`), centre-right on adoption and middling on technical depth.
- **Line format for chart quality checks:** drop wire keys (`yDomain`, `colorRange`), component paths (`root.vstack[0].plot[1]`), and `ΔE` metrics in favour of plain UI language and shelf remedies (superseding the earlier rule that check lines open with the spec wire key; keeping one neutral-blue banner per rule).
- **YAML keys in hand-written spec diagnostics:** keep the exact YAML key, but always introduce it with a plain human phrase first (`The horizontal axis tick count (\`xTicks\`) ...`).
- **Scope:** full app-wide sweep (Approach 3) covering `docs/copy-standard.md` plus all user-facing notice surfaces.

### Calls made on Hugh's behalf (check while reading)

- **Multi-plot chart naming fallback:** when a dashboard has more than one plot and a plot has neither `title` nor `name`, call it `"Chart 1"`, `"Chart 2"`, etc. in document order; when there is only one plot, omit any chart identifier and say `"This chart"`.
- **Advisory banner heading split:** keep `"N settings in <file> were not used"` when all advisories are unused/ignored settings, and switch to `"Notes about <file>"` whenever drawing notes (such as repeated colours or blank marks) are present so the heading is never false.
- **Run-failure banner truncation and model-pane truthfulness:** in `window/run.rs` (where the console rail is drawn and populated), show the first relevant error summary (up to ~2 lines) plus `"Open the Run log (⌘J) for full details."` rather than dumping an unbounded raw log into the banner card; in `window/model_pane.rs` (which neither draws nor populates the console rail), show the failure summary directly without pointing to `"Run log (⌘J)"`.
- **Adjacent canvas error surfaces included (`protocol_panels.rs` and `ParseError::PlotFrame`):** include `OpenProblem`, `PanelProblem`, `live_tile`, `NoteBand` pluralisation, and `ParseError::PlotFrame` so no broken-tile card, empty state, or parse error leaks `"this Brightfield"`, `"pictures of the results"`, or raw `root/hconcat[1]` component paths. Keep `OpenProblem`/`PanelProblem` shared with `brightfield export` CLI stderr (one source of truth) and format `arc::ChartFinding`-backed variants cleanly inside Brightfield without changing the external `arc` crate.
- **Typed `colours_repeat` flag:** replace `COLOURS_REPEAT_MARK` substring matching with a typed field on `Diagnostic` so future wording changes cannot break report captions.
- **Keeping `"Panel"` for Protocol Panels:** replace `"panel"` with `"chart"` / `"dashboard"` / `"gallery"` where it leaks into general chart/refusal copy, while keeping `"Panel"` only where it names the Protocol Panels concept.
- **Keeping the `"refused access: "` stderr contract verbatim:** only user-facing UI strings change; headless stderr contracts stay untouched.

### Left to the builder

- Exact sentence wording for the remaining `ParseWarning` variants, operational banners, and `availability.rs` arms not individually scripted above, provided every string conforms to `docs/copy-standard.md`, the glossary, and the title-length / 2-line `NoteBand` constraints.
- Exact task decomposition and sequencing across crates (`brightfield-spec` -> `brightfield-conformance` -> `brightfield-keys` -> `brightfield-shell` + test updates).
- Whether `shelf/settings.rs` tick-count inline refusal stays byte-identical or re-baselines `shelf_settings_ticks_refused_{light,dark}.png` on the Mac Studio.

## Verification strategy (for planning)

- `cargo xtask ci --step fmt` and `cargo xtask ci --step clippy`
- Crate unit and integration tests for `brightfield-spec`, `brightfield-conformance`, and `brightfield-keys`
- Deferred `brightfield-shell` suites: `cargo nextest run -p brightfield-shell --test shell`, `--test managed`, and `--test gpu --test-threads 1` (covering `chart_checks`, `load_diagnostics`, `refused_access`, `open_makes_a_protocol`, `ribbon`, `colours_repeat_note`, `protocol_panels`, `protocol_panels_window`, `protocol_archive`, `plot_frame`, `export_cli`, `export_pdf`, and `shelf_settings_typed`)
- Automated copy-hygiene grep checks over user-facing strings (no `"analyst"`, no `"grants it"`, no `"was refused"`, no `"without a runner"`, no `"d3-format"`, no em dashes `—` in UI banners/diagnostics)
- `cargo xtask ci --step comment-citations` after committing
