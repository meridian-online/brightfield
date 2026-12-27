### Added

- Export tables directly from the command palette, Publish ribbon tab, and Data menu to Excel workbooks (`.xlsx`), XML files, HTML tables and web pages, RSS 2.0 and Atom feeds, and spatial map files (GeoJSON, GeoPackage, Shapefile, FlatGeobuf, KML, and FileGDB), each with the Destination modal, non-writing preview, Save, in-place Edit step, and post-Run output summary in the Inspector.
- Export tables to Stata (`.dta`) files and Google Sheets spreadsheets, and pack Protocol files into deterministic `.zip`, `.tar`, or `.tar.gz` archives from the command palette, Publish ribbon tab, and Data menu, with folder-bounded Browse dialogs, Keychain secret selection for Google Sheets, in-place Edit step, and post-Run output summaries (**Reveal in Finder** for local files and **Copy URI** for Google Sheets).

### Fixed

- Tables containing a DuckDB `GEOMETRY` column now open cleanly in the data grid and preview panes instead of failing with a transaction error.
- Editing a saved operator step in place now marks the step stale until the next Run.
