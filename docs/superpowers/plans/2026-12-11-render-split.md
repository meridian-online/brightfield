# Stage 2: Split `brightfield-render` `mark.rs` and `scale.rs`, and remove `brightfield-render` `too_many_arguments` suppressions

Design rules: `docs/source-layout.md`.

Base commit: `8f355316` on `main`. Every split commit is a pure move verified by line accounting against `8f355316` (ignoring `use`, `mod`, `pub use`, `impl` openers, visibility prefixes, `//!` headers, and doc-link path adjustments). Parameter structs live in a separate commit apart from moves.

## Calls made without asking

- **Module layout for `mark.rs`:** 17 child modules under `crates/brightfield-render/src/mark/`, one per mark kind plus `projection.rs` (shared by `dot.rs` and `geo.rs`). `mark.rs` keeps the `MarkRenderer` trait, highlight types, shared column/colour/opacity helpers, renderer registry, scene counters, `mod` and `pub use` re-exports, and cross-mark tests.
- **Module layout for `scale.rs`:** 4 child modules under `crates/brightfield-render/src/scale/` (`anchor.rs`, `pin.rs`, `colour.rs`, `infer.rs`). `scale.rs` keeps `Scale` and its `impl`, `ViewExtent`, `ScaleSet`, `HexLattice`, math helpers, `mod` and `pub use` re-exports, and core `Scale`/`ScaleSet` unit tests.
- **Parameter structs for public `brightfield-render` signatures:** All callers of `MarkRenderer::render_interpolated`, `build_multi_mark_scene_pinned`, `draw_plot`, `draw_plot_with_appearance`, and `draw_plot_with_counting` live inside this workspace, so introducing `Interpolation<'a>` and `PlotOptions<'a>` updates every caller directly with no compatibility wrapper left carrying `#[allow(clippy::too_many_arguments)]`.
- **Actual suppression count in `brightfield-render`:** 10 attributes exist at `8f355316` (3 in `mark.rs`, 7 in `scene.rs`), matching `docs/source-layout.md`.

## Tasks

### Task 1: Split `mark.rs` part 1 — basic marks (`dot`, `bar`, `line`, `area`, `rect`, `rule`, `text`)

Move `DotRenderer` (`dot.rs`), `BarRenderer` (`bar.rs`), `LineRenderer` (`line.rs`), `AreaRenderer` (`area.rs`), `RectRenderer` (`rect.rs`), `RuleRenderer` (`rule.rs`), and `TextRenderer` (`text.rs`), along with their mark-specific helpers and unit tests, into `crates/brightfield-render/src/mark/`. Re-export all public items from `mark.rs` via `pub use`.

**Verify:**
- Line-accounting check against `8f355316` for `mark.rs` + `mark/*.rs` reports only allowed differences.
- `cargo check -p brightfield-render --all-targets`
- `cargo xtask ci --step fmt`
- `cargo xtask ci --step clippy`
- `cargo xtask ci --step doc`
- `cargo nextest run -p brightfield-render`
- After commit: `cargo xtask ci --step comment-citations` and `roborev wait <sha>`.

### Task 2: Split `mark.rs` part 2 — statistical, binned, and geo marks (`density`, `raster`, `heatmap`, `cell`, `contour`, `hexbin`, `hexgrid`, `regression`, `projection`, `geo`)

Move `Density1DRenderer`/`KdeGrid`/`Density2DRenderer` (`density.rs`), `RasterRenderer` (`raster.rs`), `HeatmapRenderer` (`heatmap.rs`), `CellRenderer` (`cell.rs`), `ContourRenderer` (`contour.rs`), `HexbinRenderer` (`hexbin.rs`), `HexgridRenderer` (`hexgrid.rs`), `RegressionRenderer` (`regression.rs`), `Projection` (`projection.rs`), and `GeoExtent`/`Graticule*`/`PlotGraticule`/`GeoRenderer`/`GeoFeatures` (`geo.rs`), along with their mark-specific unit tests, into `crates/brightfield-render/src/mark/`. Re-export all public items from `mark.rs` via `pub use`.

**Verify:**
- `wc -l crates/brightfield-render/src/mark.rs crates/brightfield-render/src/mark/*.rs` shows `mark.rs` under 5,000 lines and every child under 3,500 lines.
- Line-accounting check against `8f355316` for `mark.rs` + `mark/*.rs` reports only allowed differences.
- `cargo check --workspace --all-targets`
- `cargo xtask ci --step fmt`, `--step clippy`, `--step doc`
- `cargo nextest run -p brightfield-render`
- After commit: `cargo xtask ci --step comment-citations` and `roborev wait <sha>`.

### Task 3: Split `scale.rs` into `scale/` submodules (`anchor`, `pin`, `colour`, `infer`)

Move anchoring (`anchor.rs`), pinned domains and colour overrides (`pin.rs`), colour schemes and diverging scales (`colour.rs`), and scale inference/union/axis-class/decimal helpers (`infer.rs`), along with their unit tests, into `crates/brightfield-render/src/scale/`. Re-export all public items from `scale.rs` via `pub use`.

**Verify:**
- `wc -l crates/brightfield-render/src/scale.rs crates/brightfield-render/src/scale/*.rs` shows `scale.rs` under 5,000 lines and every child under 3,500 lines.
- Line-accounting check against `8f355316` for `scale.rs` + `scale/*.rs` reports only allowed differences.
- `cargo check --workspace --all-targets`
- `cargo xtask ci --step fmt`, `--step clippy`, `--step doc`
- `cargo nextest run -p brightfield-render`
- After commit: `cargo xtask ci --step comment-citations` and `roborev wait <sha>`.

### Task 4: Replace all 10 `#[allow(clippy::too_many_arguments)]` suppressions in `brightfield-render`

In a separate commit apart from the moves:
- Introduce `pub struct Interpolation<'a>` (`prev_positions`, `t`) for `MarkRenderer::render_interpolated` and update `DotRenderer`, `ColourOverrideRenderer`, and test callers.
- Drop the stale or grouped suppression on `dot_position` in `mark/dot.rs`.
- Introduce `HexbinMeshCase` for `assert_hexbin_mesh_coincides` in `mark/hexgrid.rs` tests.
- Introduce `pub struct PlotOptions<'a>` in `scene.rs` for `build_multi_mark_scene_pinned`, `draw_plot`, `draw_plot_with_appearance`, and `draw_plot_with_counting`, and private `FrameOptions<'a>` for `draw_axes`, `draw_multi_mark_scene`, and `draw_multi_mark_scene_with_appearance`, updating callers in `scene.rs` and `crates/brightfield-shell/src/pipeline.rs`.

**Verify:**
- `grep -rn 'allow.*too_many_arguments' crates/brightfield-render/src` prints nothing.
- `cargo check --workspace --all-targets`
- `cargo xtask ci --step fmt`, `--step clippy`, `--step doc`
- `cargo nextest run -p brightfield-render`
- `cargo test -p brightfield-shell --lib`
- After commit: `cargo xtask ci --step comment-citations` and `roborev wait <sha>`.

### Task 5: Update `docs/source-layout.md` and stale path comments, remove plan file, and run full verification and gate

- Update `docs/source-layout.md` to document `mark/` and `scale/` and update the remaining file and suppression tables.
- Update comments in `crates/` that cite moved items in `mark.rs` or `scale.rs`.
- Delete `docs/superpowers/plans/2026-12-11-render-split.md`.
- Run `cargo xtask ci`, `cargo xtask ci --step comment-citations`, `roborev review --branch --wait`, push, open the pull request, link it in Forge, and run `cargo xtask gate <pr>`.
