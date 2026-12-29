//! The `managed` suite: the tests that are built and run twice, once in the
//! default build with the other suites and once with a feature on. The
//! `managed-edition` step runs these files, `managed_duckdb_link` aside, with
//! `--features managed-edition`, and the `managed-duckdb-test` step runs
//! `managed_duckdb_link`, which is empty without `--features managed-duckdb`.
//!
//! They are a suite of their own so that the second build compiles these
//! files and not the whole of `shell.rs`. Run one file's tests with
//! `cargo nextest run -p brightfield-shell --test managed <file>::`, adding
//! `--features managed-edition` for the managed build.
//!
//! A file no root names is not compiled; `cargo xtask ci --step
//! shell-test-suites` fails on one.

mod support;

mod beyond_edition;
mod child_grants;
mod destination_access;
mod edition;
mod first_launch_onboarding;
mod grant_on_open;
mod grants;
mod grid_cell;
mod managed_csv_typing;
mod managed_duckdb_link;
mod protocol_archive;
mod refused_access;
