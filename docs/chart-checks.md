# Builder sound choices and chart quality checks

Brightfield's builder offers sound defaults and leaves unsound options off its pick lists, while still rendering any valid hand-written Mosaic specification and advising the analyst calmly when a chart breaks a rule backed by strong empirical evidence. Rules graded as contested or taste remain style choices and are not checked.

## Builder controls

- **Zero-baseline scale picker (`crates/brightfield-shell/src/shelf/settings.rs`):** On the value axis of a zero-baseline mark (`barY`, `areaY`, `rectY` on `y`; `barX`, `areaX`, `rectX` on `x`), the shelf's scale row offers `linear` only, leaving `log` and `symlog` off the list. Non-value axes (such as a histogram's binned x-axis) and position-based marks (`dot`, `line`, bare `rect`) keep `linear`, `log`, and `symlog`. The mark-to-axis mapping is shared through `brightfield_render::mark::zero_baseline_channel_for` so mark renderers, composition checks, and the shelf never drift apart.
- **Hand-written non-linear bar scales:** If a hand-written file already sets `log`, `symlog`, or an undrawn scale on a bar's value axis, the scale row displays the file's word as set and stepping (`h`/`l`) or `Backspace` returns it to `linear`.
- **Range row:** Accepts typed numeric ends on zero-baseline marks (blocking only mathematically undrawable entries such as a log range through zero). Typing a zero-less range on a bar axis updates the chart and immediately raises the check banner.
- **Scheme row:** Already offers no colour-vision-failing palette. `turbo` stays offered and unchecked by explicit product ruling, accepting the stated risk that a rainbow chart can be shared without a warning from Brightfield.

## Composition-time checks

Both checks run per plot during composition in `crates/brightfield-shell/src/pipeline/compose.rs`, after scales are resolved, and emit `DiagnosticSeverity::Check(CheckRule)` entries on `LoadDiagnostics`:

- **Bars on an axis with no zero (`CheckRule::ZeroBaseline`):** Checks each zero-baseline value axis of the plot's drawn marks. If the drawn scale is `Scale::Log` or `Scale::Symlog`, reports `xScale` or `yScale`. Otherwise, if the spec wrote fixed numeric ends (`xDomain`, `yDomain`, or `xyDomain`) that held on the axis and omit zero, reports that domain attribute. Pan and zoom gestures modify viewport extents rather than spec-written domains, so reader navigation never triggers this check.
- **Colours a red-green colour-blind reader cannot tell apart (`CheckRule::RedGreenPalette`):** Inspects analyst-supplied `colorRange` values (including `$param`-held values) on plots whose drawn colour channel (`Fill`, falling back to `Stroke`) actually uses that range, testing with Machado 2009 protan and deutan simulation (`meridian_design::validate::delta_e_cvd < meridian_design::validate::CVD_TARGET`). Categorical (`Scale::Colour`) and stepped (`Scale::Quantized`) scales test every adjacent pair plus every pair among the first four colours, matching the house palette gate. Continuous sequential (`Scale::Sequential`, `Scale::LogSequential`), diverging (`Scale::Diverging`), and quantile (`Scale::Quantile`) ramps test their outer endpoints so smooth multi-stop ramps never false-alarm. Emits at most one finding per plot naming the worst failing pair (1-based slots and colour values).

## Default exemptions

Generated dashboards, curated starts, Brightfield's built-in Harbour categorical palette in light or dark mode (`is_harbour_palette`), and Brightfield's built-in blue-red diverging pair (`is_own_diverging_range`) never trigger a check.

## Banner presentation and live refresh

- Check diagnostics stay out of `LoadDiagnostics::blocking()`, `LoadDiagnostics::advisory()`, and `LoadDiagnostics::notes()`, so *"had no effect"* never absorbs a check and exported chart ink / panel chrome stay clean.
- `MeridianApp::say_load_diagnostics` raises blocking banners (`Severity::Error`), then the single amber `spec-advisories` banner (`Severity::Warning`), then one neutral-blue (`Severity::Info`) banner per distinct `CheckRule` in first-seen order. Each line opens with the surface and wire key (`plot \`yScale\`: ...`, `plot \`yDomain\`: ...`, `plot \`colorRange\`: ...`) followed by `plot_label`.
- Check banner IDs and their last rendered rule/line snapshot are tracked separately from load-time blocking and advisory banners (`MeridianApp::sync_check_banners`), so in-place shelf edits, shelf undo, and worker-loaded shelf pages raise new rules, update changed lines, and dismiss cleared rules on the same frame without re-raising a dismissed no-effect banner or an unchanged dismissed check banner.
