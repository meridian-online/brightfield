# Plan: checking each published Mosaic example against Mosaic itself

Spec: `docs/superpowers/specs/2026-12-24-mosaic-side-by-side-design.md`. Tasks run in order; 2 and 5 depend only on 1.

## Task 1: refresh the examples and vendor their data

- Copy the 57 YAML specs at `17bdd86`; update the curated copies, both READMEs, and any test that pins the old corpus.
- Copy the data files to `crates/brightfield-conformance/vendor/mosaic-data/`, with a README naming each file's upstream path, size and SHA-256.
- Add the 0.36.0 schema beside 0.24.2. The common marks work switches `build.rs` to it.

Check: `cargo nextest run -p brightfield-spec -p brightfield-conformance -p brightfield-sql`. About a minute once built.

## Task 2: capture Mosaic's output

- `scripts/mosaic-capture/`: `package.json`, lockfile, `capture.mjs`, `README.md`.
- Extracts of the five large remote files, and the map from URL to extract.
- `vendor/mosaic-output/*.json` for all 57.

Check: running the capture twice gives the same bytes. Under a minute over four processes.

## Task 3: the comparison crate

- `crates/brightfield-side-by-side`: load, encode, compare, record.
- Unit tests that a changed row, a dropped mark, a moved domain and a wrong selection are each reported.

Check: `cargo nextest run -p brightfield-side-by-side`.

## Task 4: the runner, the records and DEV-0001

- Layers 3 and 4 judge all 57 examples; the `conformance` binary moves to the new crate.
- `gaps.yaml` and one differences file per example, each line with a cause.
- Remove DEV-0001; regenerate `DEVIATIONS.md`.
- The gate step runs both corpora; the nightly network step runs the examples that need an extension.

Check: `cargo run --bin conformance -- --corpus observed --layers 1,3,4` exits 0, and exits 1 when a recorded line is deleted.

## Task 5: the count of supported names

- A generator and `docs/mosaic-support.md`, with a test that the page is current.

Check: `cargo nextest run -p brightfield-conformance`.

## Task 6: close out

- Fold the spec into `docs/mosaic-side-by-side.md`, add its line to `CLAUDE.md`, delete the spec and plan.
- `cargo xtask gate <pr>`, about 15 to 30 minutes when a lane is free, and roborev's branch review.
