### Changed

- Folded reference tables in multi-table Protocols now pack their non-key columns into one `STRUCT` column named by `fold_column` (falling back to the reference table's name) instead of flat `<reference>_<field>` columns.

### Added

- Struct columns now expand into their leaf fields (such as `category.name`) in the Column Explorer, filters, chart shelf, generated dashboards, and chart suggestions, binding charts through Mosaic's native `{ sql: '"category"."name"', label: "category.name" }` channel syntax.
