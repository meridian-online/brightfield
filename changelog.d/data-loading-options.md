### Added

- A chart file can give its rows under `data:` beside a `select`, and name a file's format with `type`, so a CSV can have any file ending.

### Fixed

- A chart file's `delimiter` and `sample_size` on a CSV are followed.
- A chart file that sets a loading option Brightfield does not use now says so in the window.
- A chart file that asks for DuckDB's map functions with `extensions: spatial` can use them in its data.
