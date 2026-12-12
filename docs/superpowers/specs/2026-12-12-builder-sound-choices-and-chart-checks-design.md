# Builder sound choices and chart quality checks

## Intent and why

A confident chart that misleads its reader is the failure Brightfield exists to prevent. Brightfield's builder should offer sound choices by default and leave unsound options off its pick lists, while still drawing any valid hand-written Mosaic specification and advising the analyst calmly when a chart breaks a rule backed by strong empirical evidence. Rules graded as contested or taste remain style choices and are not checked.

## Goals, non-goals, and anti-goals

**Goals:**

- Leave `log` and `symlog` off the shelf's scale picker for the value axis of zero-baseline marks (`barX`, `barY`, `areaX`, `areaY`, `rectX`, `rectY`), while keeping `log` and `symlog` available on non-value axes (such as a histogram's binned x-axis) and on position-based marks (`dot`, `line`).
- Allow typed custom ranges in the shelf's range row on zero-baseline marks (blocking only mathematically undrawable entries such as a log range through zero), and report zero-less bar axes immediately through the check banner.
- Run two non-blocking chart quality checks at composition time: **Bars on an axis with no zero** (covering `log`/`symlog` scales and fixed domains omitting zero on zero-baseline marks) and **Colours a red-green colour-blind reader cannot tell apart** (covering analyst-supplied `colorRange` palettes and ramps under Machado protan/deutan simulation).
- Surface each broken rule to the analyst in its own neutral-blue (`Info`) banner below the amber no-effect banner, with all offending plots grouped under their rule's heading and each line opening with the surface, key, and plot label.
- Refresh check banners live when a shelf edit or undo introduces or fixes a rule violation, without re-raising dismissed no-effect notices.
- Share the house colour-vision threshold (`CVD_TARGET`) from `meridian-design::validate` so the house palette gate and the analyst check never drift apart.

**Non-goals:**

- Blocking or refusing to draw valid Mosaic specs that break either rule.
- Checking or removing `turbo` from the scheme row (it stays offered and unchecked, with the risk accepted).
- Reporting pan or zoom gestures that temporarily move a bar axis off zero (checks inspect the spec's resolved settings, not reader viewport gestures).
- Adding marks or notices onto exported chart ink (reports are for the analyst in the banner).
- Persisting banner dismissals across file opens.
- Rewriting banner and diagnostic copy into plainer non-technical phrasing (tracked separately as a broader copy pass across all banners and diagnostics).

**Anti-goals:**

- False alarms on Brightfield's own defaults: generated dashboards, curated starting points, the built-in Harbour categorical palette, and Brightfield's built-in blue-red diverging pair must never trigger a check.
- False alarms on smooth multi-stop sequential ramps whose adjacent stops are close by design (for example, a 10-stop single-hue or viridis `colorRange`).
- Grouping chart checks under the amber *"had no effect"* banner, which is false for instructions Brightfield obeyed and trains analysts to ignore warnings.

## Constraints

- Valid Mosaic remains drawable: hand-written specs with `yScale: log`, `yScale: symlog`, `yDomain: [10, 40]`, or a red-green `colorRange` must still render normally.
- A notification heading in `meridian-egui` does not wrap, so rule headings must remain short enough to clear the dismiss button (*Bars on an axis with no zero* and *Colours a red-green colour-blind reader cannot tell apart*).
- `brightfield-spec` does not depend on `meridian-design`; colour-vision simulation runs in `brightfield-shell` / `brightfield-render` where `meridian-design` is already a dependency.
- No pixel baselines are redrawn unless a new baseline specifically captures the check banner layout contract.

## Approaches considered

1. **Shared thresholds in `meridian-design` + a `Check` tier on `LoadDiagnostics` (chosen):** Export `CVD_TARGET` (`8.0`) and `NORMAL_FLOOR` (`15.0`) from `meridian-design::validate` (matching `TEXT_MIN` and `NON_TEXT_MIN`) in a small prerequisite pull request, bump Brightfield's `meridian-design` pin, add a `Check` tier with a typed `CheckRule` to `LoadDiagnostics`, run both checks per plot during composition in `brightfield-shell/src/pipeline/compose.rs`, render per-rule `Severity::Info` banners in `window/notices.rs`, and restrict `SCALE_STEPS` on zero-baseline value axes in `shelf/settings.rs`. Trade-off: requires a two-line export PR in `meridian-design` plus a pin bump and updating a few `DiagnosticSeverity` match arms, in exchange for one source of truth for thresholds and one unified diagnostic model across banners, panel notes, and future views.
2. **Standalone `ChartChecks` list on `Composed` + local constant (not chosen):** Duplicate `8.0` inside `brightfield-shell` and carry checks on a separate `Composed.checks` field without touching `brightfield-conformance` or `meridian-design`. Avoids the cross-repo pin bump, but allows threshold drift and splits load findings across two parallel types.
3. **Static parse-time checks in `brightfield-spec` (ruled out):** `$param`-held scales, domains, and colour ranges, as well as whether a colour channel draws as categorical or continuous, are only known after data execution and scale resolution, and `brightfield-spec` deliberately does not depend on `meridian-design`.

## Design

### 1. Shared threshold export (`meridian-design`)

Move `CVD_TARGET: f64 = 8.0` and `NORMAL_FLOOR: f64 = 15.0` from `meridian-design/tests/palette_gate.rs` into `pub const` exports in `meridian-design/src/validate.rs`, and import them in `palette_gate.rs`. Bump `meridian-design` and `meridian-egui` rev pins in Brightfield's workspace `Cargo.toml`.

### 2. Diagnostic model and banner presentation

- Add `CheckRule` (`ZeroBaseline`, `RedGreenPalette`) with stable heading text (*Bars on an axis with no zero* and *Colours a red-green colour-blind reader cannot tell apart*) and stable notification ID suffixes.
- Add `DiagnosticSeverity::Check(CheckRule)` (or a `Check` variant plus `rule: Option<CheckRule>` on `Diagnostic`) in `brightfield-conformance`, keeping `blocking()` and `advisory()` unchanged so *"had no effect"* never absorbs a check.
- In `window/notices.rs`, `say_load_diagnostics` renders blocking banners (`Severity::Error`), then the single amber `spec-advisories` banner (`Severity::Warning`), then one neutral-blue (`Severity::Info`) banner per distinct `CheckRule` present in first-seen order.
- Each line inside a rule's banner opens with the surface and wire key (`plot \`yScale\`: ...`, `plot \`yDomain\`: ...`, `plot \`colorRange\`: ...`) followed by `plot_label` and a concise explanation; for palette failures, name the 1-based colour slots and colour strings of the worst failing pair.
- Track check banner IDs separately from load-time blocking/advisory banner IDs so that in-place shelf edits and shelf undo refresh only the check banners (raising new rules, updating lines, and dismissing cleared rules) without re-raising a no-effect banner the analyst already dismissed.

### 3. Composition-time checks (`brightfield-shell/src/pipeline/compose.rs`)

Run both checks per plot beside `repeated_colours` and `inert_axis_instructions`:

- **Zero-baseline check:** Determine the plot's zero-baseline value axes from its drawn marks using the same mark-to-axis rule as `zero_baseline_channel` (`barY`/`areaY`/`rectY` -> `Y`, `barX`/`areaX`/`rectX` -> `X`; bare `rect` has none). For each such axis:
  - If the drawn scale is `Scale::Log` or `Scale::Symlog`, emit a `ZeroBaseline` check keyed on `xScale` or `yScale`.
  - Else if the spec wrote fixed numeric ends (`xDomain`, `yDomain`, or `xyDomain`) that held on the axis and omit zero (`lo > 0.0 || hi < 0.0`), emit a `ZeroBaseline` check keyed on that domain attribute. Pan and zoom gestures do not trigger the check.
- **Red-green colour-blind check:** Inspect analyst-supplied `colorRange` colours (resolved through `$param`s) on plots whose colour channel (`Fill`, falling back to `Stroke`) actually draws that range. Skip plots with no custom `colorRange`, skip Brightfield's Harbour categorical palette (light or dark), and skip Brightfield's own blue-red diverging pair (`is_own_diverging_range`). Convert colours to `meridian_design::colour::Rgba` and test with `delta_e_cvd(..., ...) < CVD_TARGET`:
  - **Categorical (`Scale::Colour`) and stepped (`Scale::Quantized`):** Test every adjacent pair across the range plus every pair among the first four colours (matching the house palette gate).
  - **Continuous sequential (`Scale::Sequential`, `Scale::LogSequential`) and diverging (`Scale::Diverging`):** Test the outer endpoints (first colour against last colour), catching red-to-green and red-white-green gradients without false alarms on smooth multi-stop ramps.
  - Emit at most one `RedGreenPalette` line per plot (reporting the worst failing pair).

### 4. Builder controls (`brightfield-shell/src/shelf/settings.rs`)

- Pass the plot's marks (already available in `ChannelSettings::build`) into `axis_rows`.
- Derive whether an axis is a zero-baseline value axis from the same shared mark-to-axis helper used by the renderer and composition check.
- On a zero-baseline value axis, the scale row offers `linear` only (leaving `log` and `symlog` off the list). If a hand-written file already sets `log` or `symlog`, the row displays the file's word as set and stepping (`h`/`l`) or `Backspace` returns it to `linear`.
- Leave the range row accepting typed numeric ends as today (blocking only undrawable values like `LOG_CANNOT`); typing a zero-less range on a bar axis updates the chart and immediately refreshes the check banner.
- Scheme row is unchanged: it already offers no CVD-failing palette, and `turbo` stays offered and unchecked.

## Calls made on Hugh's behalf and builder latitude

- **Category palette check uses the written `colorRange` slots regardless of temporary filter cardinality:** Evaluating the palette's slots (adjacent + first four) rather than only currently visible categories keeps the check stable when a crossfilter temporarily narrows a chart to one category.
- **One red-green line per plot, reporting the worst failing pair:** Avoids flooding a banner when a custom palette has several colliding pairs, while naming the exact slots and colour values to fix first.
- **`delta_e_cvd < CVD_TARGET` alone triggers the red-green banner:** `NORMAL_FLOOR` is still exported from `meridian-design::validate` so `palette_gate.rs` shares both constants, while the analyst banner tests `delta_e_cvd < CVD_TARGET` so the banner never claims a red-green failure on a non-CVD condition.
- **Exact internal enum shape and helper placement** (such as placing the `MarkKind` -> zero-baseline `Channel` helper in `brightfield-render` so both mark renderers, `compose.rs`, and `shelf/settings.rs` share one definition, and deciding whether `LoadDiagnostics::notes()` includes checks for panel tiles) are left to the builder, provided `blocking()` and `advisory()` remain unaffected and generated dashboards stay clean.

## Verification

- `meridian-design`: `cargo test` confirms `palette_gate` passes using the newly exported `CVD_TARGET` and `NORMAL_FLOOR`.
- `brightfield-conformance`: unit tests verify `Check` diagnostics stay out of `blocking()` and `advisory()`, preserve `CheckRule` grouping, and format with surface + key.
- `brightfield-shell` unit and window tests:
  - Hand-written `barY`/`barX`/`areaY`/`rectY` with `yScale: log`, `yScale: symlog`, or `yDomain: [10, 40]` draws and raises one neutral-blue *Bars on an axis with no zero* banner; two offending plots share one banner with two lines.
  - Pan/zoom on a bar chart does not raise the banner.
  - Hand-written categorical or stepped `colorRange` failing adjacent or first-four CVD, and continuous or diverging `colorRange` (e.g. red-green or red-white-green) failing endpoint CVD, draws and raises one neutral-blue *Colours a red-green colour-blind reader cannot tell apart* banner naming the failing slots and colours.
  - Generated dashboards, curated starts, Harbour categorical, Brightfield's own diverging pair, smooth multi-stop viridis/blue ramps, and `turbo` raise zero checks.
  - Shelf scale row on a bar/area/histogram value axis offers `linear` only (while a histogram's binned x-axis still offers `log` and `symlog`); fixing a hand-written `yScale: log` or zero-less `yDomain` in the shelf clears the check banner without re-raising a dismissed no-effect banner; typing a zero-less range in the shelf raises the check banner immediately.
- Run `cargo xtask ci --step fmt`, `--step clippy`, touched `brightfield-shell` end-to-end tests, and `--step comment-citations`.
