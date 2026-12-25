# Vendored Mosaic spec schema

Mosaic's published JSON Schema for its declarative spec, copied byte for byte. It sits beside the example corpus in `../mosaic-specs/` and was taken from the same upstream commit, so it describes the vocabulary those examples are written in.

## Upstream

- **Repo:** https://github.com/uwdata/mosaic
- **Commit SHA:** `17bdd86f5b23ca4735dca4ca9f514b77e897db4e` (vgplot spec 0.36.0)
- **Date:** 2026-12-22
- **Path in upstream:** `docs/public/schema/v0.36.0.json`
- **SHA-256 of the copy:** `083fcc3d685771d3c33e3e81214bde5b8a376bdfa20dab4ae1d9686726116ea8`

## What reads it

`crates/brightfield-spec/build.rs` reads `definitions.PlotAttributes.properties` and keeps each axis attribute name: `grid` and `axis` and `align` and `padding` and `xyDomain` and `facetGrid` and `facetLabel`, which carry no `x` or `y` before a capital letter and are listed by name in `crates/brightfield-spec/src/axis_vocabulary/schema.rs`; every name that is `x` or `y` followed by a capital letter; and every name that is `fx` or `fy` followed by a capital letter, a facet axis's. `facetMargin` and the other `facet…` names are not axis attributes by that rule. The names become `brightfield_spec::axis_vocabulary::SCHEMA_AXIS_ATTRIBUTES`, and a plot that sets one of them which brightfield does not read is named in a `ParseWarning::UnreadAxisAttribute`. Removing a name from this file stops that warning for it, because the list is read from here at build time and nowhere else.

It also reads every property of `definitions.PlotAttributes` into `brightfield_spec::support::SCHEMA_PLOT_ATTRIBUTES`, and the properties of each definition whose `mark` is a constant into `SCHEMA_MARK_OPTIONS`, less `mark` and `data`. `crates/brightfield-spec/src/support.rs` gives each of those names one status, and `tests/support_census.rs` lists the ones not drawn yet, so a refresh that adds a name fails until it is listed or drawn.

## Refresh procedure

1. `cd <path to upstream mosaic clone>` and check out the release to copy.
2. `cp docs/public/schema/v<version>.json <this dir>/` and delete the old file.
3. Update the path in `crates/brightfield-spec/build.rs` (`SCHEMA_PATH`), and the **Commit SHA**, **Date**, **Path** and **SHA-256** entries above.
4. Re-run `cargo test -p brightfield-spec --test axis_vocabulary_unread --test support_census`. A new axis name in the schema that a corpus spec carries is a real signal: either brightfield reads it now (add it to `READ_AXIS_ATTRIBUTES`) or the corpus test's expected list grows.

## Licensing

Upstream Mosaic is BSD-3-Clause (Copyright (c) 2023-2025, UW Interactive Data Lab). The schema is reproduced unmodified under the same licence terms, for reading the names of Mosaic's plot attributes.
