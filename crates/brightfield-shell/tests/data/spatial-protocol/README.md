A small offline Protocol that installs and loads DuckDB's `spatial` extension (`INSTALL spatial;` in `models/regions.sql` and `INSTALL spatial FROM core;` in `models/hub_summary.sql`).

`scripts/check-duckdb-parity.sh` runs it on both DuckDB's release command line and Meridian's managed DuckDB build to verify that `arc` skips the statically linked installs on the managed build, records the skips, and produces identical tables and outputs on both editions. `crates/brightfield-shell/tests/beyond_edition.rs` checks that it opens unrestricted in the managed edition.
