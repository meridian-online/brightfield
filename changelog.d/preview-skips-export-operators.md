### Fixed

- Opening a Protocol of your own files, adding a file or a join to it, or looking at a table no run has made no longer runs its `parquet_export`, `datapackage_describe`, `ducklake_write`, `ducklake_publish` and `lake_descriptor` steps. Only Run writes or publishes their files.
