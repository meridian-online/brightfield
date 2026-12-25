# Capturing what Mosaic draws

`capture.mjs` runs each of Mosaic's published examples in Mosaic itself and writes what Mosaic encoded to `crates/brightfield-conformance/vendor/mosaic-output/<example>.json`: every mark's channels and rows, the scales, and what each control changed when it was used. The side-by-side check compares Brightfield with those files. Neither the check nor the pull request gate runs this folder, so neither needs Node.

Its packages are not shipped with Brightfield. `json-bignum` 0.0.3 shows no licence in the lock file because it declares it in an old form; it is MIT.

It captures Mosaic 0.36.0, upstream commit `17bdd86f5b23ca4735dca4ca9f514b77e897db4e`.

## Running it

```
cd scripts/mosaic-capture
npm ci
node capture.mjs            # write all the files, in about 20 seconds
node capture.mjs weather    # write one
node capture.mjs --check    # write nothing; fail if a file would change
```

The examples that read the DuckDB `spatial` and `datasketches` extensions fetch them on the first run.

## What is set so the output repeats

- Mosaic's line and area marks drop points that share a pixel. That is turned off unless the example asks for it, so every row is compared.
- Node and DuckDB both run in UTC, whatever the machine's time zone. A brush over dates reads the wrong hours otherwise.
- DuckDB runs on one thread, and Mosaic's pre-aggregated tables are off.
- A mark of up to 300 rows is written whole. A larger one is written as a summary of each column.
- `linear-regression-10m`'s menu is not used. Its other choices read tables the example samples at random, so they hold different rows on each run. The file records the action as left out.
- A grid mark records its cells before smoothing, so an action that only changes the smoothing shows no changed rows.

## Refreshing to a new Mosaic release

1. Check out the release in a clone of https://github.com/uwdata/mosaic.
2. Copy `docs/public/specs/yaml/*.yaml` to `crates/brightfield-spec/vendor/mosaic-specs/yaml/`, and the ten curated copies to `crates/brightfield-conformance/vendor/curated/yaml/`.
3. Copy the data files the examples name to `crates/brightfield-conformance/vendor/mosaic-data/`, and run `./extract-remote.sh ../../crates/brightfield-conformance/vendor/mosaic-data/remote` if an example reads a new remote file or column.
4. Set the four `@uwdata` versions in `package.json`, run `npm install`, then `node capture.mjs`.
5. Update the commit, date and checksums in the README beside each vendored folder.
