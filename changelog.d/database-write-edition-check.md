### Changed

- In the Mac App Store edition, a `database_write` step is judged by the database its connection reaches: local SQLite, DuckDB, Postgres and MySQL connections run, while connections needing an unbundled extension such as BigQuery or Snowflake open restricted naming the step.
