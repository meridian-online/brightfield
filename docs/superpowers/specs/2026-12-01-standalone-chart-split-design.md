# Standalone Chart Split Design

## Intent and why

Retiring the bottom rail's Rows panel left a standalone Mosaic chart file opened with no Protocol behind it (such as `examples/scatter.yaml`) with no way to view its rows on screen. Split (`⌘\`) only paired a Protocol's dashboard or draft with its table node, and Grid (`⌘⌥G`) needs a table node. Yet a standalone chart opened live already holds a live DuckDB session whose rows `DataGridItem` can query, cross-filter under brushes, and filter via the foot row (`w` and `o`).

For a first-hour author opening a bare `.yaml` spec from the command line or File > Open, pressing `⌘\` to inspect the rows behind the marks should work rather than refusing.

## Goals

- Keep a standalone chart file opening as one chart pane by default (no layout or screenshot baseline changes).
- Allow **Split (`⌘\`)** (keystroke, menu, ribbon, and command palette) on any live standalone chart (`CanvasHolds::Chart` with no Protocol panel tiles and `charts.doc.is_live()`) to open the live `Data` grid beside the chart with the existing draggable canvas divider.
- Support brush cross-filtering, column resize, off-screen column readout (`rows_note`), pane focus switching by click, and the grid's foot row (`w` for `where`, `o` for `order by`) in that split.
- Allow pressing **Split (`⌘\`)** again from either pane to close the grid and return to the chart alone.
- Keep non-live (one-shot / still) standalone charts refusing Split with `SPLIT_NEEDS`.
- Restore `operation_start::a_window_with_no_protocol_still_opens_the_where_field` using `split-canvas`.

## Non-goals

- Synthesising a Protocol or spine nodes when opening a bare `.yaml` file.
- Enabling `Grid` (`⌘⌥G`), `Save`, `Run`, or `arc` operations on a standalone chart without a Protocol.
- Adding a table-selector control for multi-table standalone specs (the grid tabulates `LiveDashboard::rows_mark`, matching existing `DataGridItem` behaviour).
- Changing how Protocol dashboards, saved charts, drafts, or `panels/` tiles behave.
- Adding a "Create Protocol from this chart" promotion command (a separate future feature if wanted).

## Anti-goals

- Breaking single-pane rendering on open for authored specs (`an_authored_spec_still_draws_one_pane`) or redrawing screenshot baselines.
- Leaving the user trapped in a lone grid pane with no `Chart` switcher or way back to the chart.
- Adding a shelf band or generated-dashboard layout width math (`gutter + tile_width`) to a standalone chart.

## Constraints

- A standalone chart has no Protocol node (`CanvasHolds::Chart`), so its split panes draw no node-activity switcher (`Grid | Chart`).
- Protocol windows (including multi-step Protocols that open on the graph before navigating to a chart) must still default to `split_open = true`.
- Public repository rules apply: no private planning identifiers in code, docs, or commits.

## Approaches

1. **Direct canvas split over the live chart's existing DuckDB session (chosen).**
   - A live standalone chart starts unsplit (`split_open = false` on boot / document change when `CanvasHolds::Chart` with no panel tiles). Pressing `⌘\` sets `split_open = true` and renders two panes side by side via `canvas_pane_rects` and `drag_canvas_split`: the left pane draws `draw_canvas_chart_pane` unchanged, and the right pane draws `grid_pane_body` + `DATA` (`DataGridItem`) at compact density. Pressing `⌘\` again closes the split back to the chart alone.
   - Trade-offs: Small, contained diff with zero churn to baselines or existing no-Protocol tests. Multi-table standalone specs show one mark's table (`rows_mark`), and Protocol-only commands stay unavailable.

2. **Synthesise an in-memory Protocol on open for standalone `.yaml` specs (not chosen).**
   - Wrap each `data:` entry as a synthetic Protocol table node so `Split`, `Grid`, spine rows, and operations all go through the Protocol path.
   - Trade-offs: Avoids a non-Protocol split branch, but requires compiling arbitrary Mosaic `data:` definitions (inline YAML rows, DuckDB SQL queries, multiple tables, relative files) into `arc` steps, overturns existing no-Protocol tests (`navigator_spine`, `chart_save_close_asks`, `operation_start`), and turns a small change into a project.

## Decisions made

- **Owner ruling:** Standalone live charts get their grid on the canvas on demand via Split (`⌘\`), using Approach 1.
- **Calls made on owner's behalf:**
  - Closing the split from either pane returns to the chart alone (because a standalone chart has no Protocol table node or activity switcher to return from a lone grid).
  - Non-live (one-shot) standalone charts still refuse `Split` with `SPLIT_NEEDS` rather than opening an empty "still frame" grid pane.
  - When a standalone chart is split, `canvas_panes()` records the two panes (`"map"` / `"chart"` and `"grid"`, matching the pane-group shape) and remains empty when unsplit.
  - Ribbon contextual tab reads `Grid` when the split grid pane is focused on a standalone chart, or stays `Chart` if ribbon context stays keyed on `CanvasHolds` (builder to keep consistent with Protocol splits).

## Left to the builder

- Exact helper naming in `window.rs` (e.g., `standalone_split_open` / `can_split_standalone`) and reusing `grid_pane_body` + `rows_note` without duplicating `draw_canvas_pane_group`.
- Ensuring `split_focus`, `pane_pressed`, `grid_density`, `canvas_draws_grid`, `focus_pane(DATA)`, and `w`/`o` foot-row key routing all behave cleanly when the standalone split opens and closes.
- Checking whether `ribbon_context()` on a Protocol split switches context on `split_focus` and matching that behaviour for standalone splits.
- Updating `docs/` at the fold before opening the pull request.
