//! Pure-function DuckDB SQL emitter for Mosaic spec data sources.
//!
//! Translates [`brightfield_spec::ast::DataSource`] nodes into executable DuckDB
//! SQL. Each data source produces a `CREATE OR REPLACE VIEW` statement (or
//! `ATTACH` for `.duckdb`/`.db` files) at spec-mount time.
//!
//! This crate performs **no I/O and holds no DuckDB connection** — it is a
//! pure string-generation layer. A later round extends it with per-plot SELECT
//! emission.

pub mod bar_sums;
pub mod binding;
pub mod bins;
pub mod clause;
pub(crate) mod computed;
pub mod conform;
pub mod cube;
mod density_curve;
pub mod emit;
pub mod error;

// Re-exports for downstream crates.
pub use emit::{collect_marks, collect_plot_groups, plot_of_each_mark, PlotGroup};
pub mod ir;
pub mod lower;
pub mod navigation_filter_pass;
pub mod passes;
pub mod pixel_grid;
pub mod readout_keys;
pub mod regions;
pub mod render;
pub(crate) mod source;
