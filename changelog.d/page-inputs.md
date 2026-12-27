### Added

- Spec-declared `menu`, `slider`, `search` and `table` inputs now draw directly on the chart page at the positions laid out by the spec, backed by framework-free models in `brightfield-model`.
- `input: menu` supports data-derived options with a leading **All** entry, `{ value, label }` objects, `null` and list values, `listMatch` (`any` and `all`), initial `value:` filtering on open, and dynamic `filterBy` option refreshes.
- `input: slider` supports `select: interval` and `select: point` alongside scalar parameters, derives missing `min`/`max` bounds from DuckDB (honouring `filterBy`) with a default step of 1/500th of the range, and shares coalesced drag state with the controls rail.
- `input: search` supports `contains`, `prefix`, `suffix` and `regexp` matching, `field:` overrides, `filterBy`-aware autocomplete queries, and coalesced typing.
- `input: table` supports batched incremental scroll loading (`rowBatch`), header-click sorting with Cmd/Ctrl-click reset, per-column `columns`, `width`, `maxWidth`, `height`, `align` and `header` options, `filterBy` reloads, and pointer-stillness row hover selections (`PointSet`).
- Standalone input-only specs (such as a bare `input: table`) now compose and display cleanly without requiring a plot mark.
