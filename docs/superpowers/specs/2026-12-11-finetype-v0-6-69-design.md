# FineType v0.6.69: `finetype_*` names, `C_STRUCT_UNSTABLE` ABI, and static v2 C API

## Intent and why

FineType v0.6.69 renames its DuckDB functions from `ft_*` to `finetype_*` (keeping `ft_*` as deprecated aliases for one release before v0.6.70 removes them), moves registration to DuckDB 2.0.1's v2 C API with full function descriptions and built-in system-catalog table macros, and populates `x-finetype-icon` on every entry of `taxonomy-schemas.json`. Brightfield is already on DuckDB 2.0.1, so adopting v0.6.69 now moves both Brightfield Studio and the managed (Mac App Store) edition onto the `finetype_*` names before the aliases leave.

## Goals, non-goals, and anti-goals

- **Goals:**
  - Call every FineType SQL function in Brightfield's engine, tests, and managed DuckDB selftest by its `finetype_*` name (`finetype_version`, `finetype_profile`, `finetype_validate_text`, `finetype_validate`), leaving no `ft_*` call in code or scripts.
  - Bump the FineType pin to `v0.6.69` (`a626e542dad245f707d3713918293ffe5671c5ac`), keep model revision `9ae2112f37e4e949605ac18dccb002c935417406` (`m2v8m-s43`), regenerate vendored `transforms.json` and `displays.json`, and update Frictionless default-format typing for `representation.numeric.decimal_number`.
  - Accept `C_STRUCT_UNSTABLE` with an exact DuckDB version match in `semantic::check_abi` while keeping `C_STRUCT` as a floor check and refusing any other ABI (such as `CPP`).
  - Port the managed edition's static FineType wrapper from DuckDB's v1 C API to v2 (`entry_capi_v2`, `CreateAPIv2()`, `finetype_init_c_api_v2`), removing `move-table-macros.py` and building FineType unmodified.
- **Non-goals:**
  - Changing the compact header band's UI rendering or redrawing screenshot baselines (already built; icons flow automatically from the v0.6.69 catalogue).
  - Modifying FineType's own Rust crate or adding a direct-symbol static build mode to `finetype-duckdb-sys`.
- **Anti-goals:**
  - Accepting a `C_STRUCT_UNSTABLE` extension built for a different DuckDB patch version (which would read a mismatched v2 function table at load time).
  - Silently succeeding in the managed static wrapper if `get_api` rejects an API version mismatch.

## Constraints

- DuckDB version is pinned to `v2.0.1` (`libduckdb-sys =1.20001.0`, commit `8d78114e90a53823803660bf821f6073ac87da8c`).
- FineType tag is `v0.6.69` (`a626e542dad245f707d3713918293ffe5671c5ac`), whose extension stamps ABI `C_STRUCT_UNSTABLE` and DuckDB version `v2.0.1`.
- Model revision remains `9ae2112f37e4e949605ac18dccb002c935417406` (`m2v8m-s43`).
- In the managed build, `ENABLE_EXTENSION_LOAD=OFF` stays on, no `.duckdb_extension` file ships, and table macros live in DuckDB's system catalog without writing to any database file.

## Approaches

1. **Adopt v0.6.69 with `C_STRUCT_UNSTABLE` exact matching and a thin v2 static wrapper (picked).** Keep FineType unmodified, wrap `finetype_init_c_api_v2` in `finetype_static_entry.cpp` to hand it `CreateAPIv2()` via `entry_capi_v2`, delete `move-table-macros.py`, and allow `C_STRUCT_UNSTABLE` with exact DuckDB version matching in `semantic::check_abi`.
2. **Patch FineType to link DuckDB v2 C symbols directly in static builds (rejected).** Requires maintaining a second binding mode inside `finetype-duckdb-sys` or patching FineType during Brightfield's build, adding cross-repo maintenance with no user-visible gain over the 35-line C++ wrapper.
3. **Wait for DuckDB to stabilise the v2 C API (rejected).** DuckDB 2.0.1 ships v2 as `C_STRUCT_UNSTABLE`, and FineType v0.6.70 removes the `ft_*` aliases.

## Decided how and what is left to the builder

- **Decided:** Exact version equality (`stamped == running`) for `C_STRUCT_UNSTABLE` in `semantic::check_abi`; `C_STRUCT` keeps floor comparison (`stamped <= running`); all other ABIs remain refused. `scripts/check-bundled-extension.sh` accepts `C_STRUCT` or `C_STRUCT_UNSTABLE` and leaves exact DuckDB version matching to `semantic::check_abi` and `--check-type-source`.
- **Decided:** `finetype_static_entry.cpp` checks the requested version string against `duckdb_v2_library_version`, writes an error into `*input->err` on mismatch (because DuckDB's static v2 loader skips the `api_requested` check), and uses `thread_local` storage for the error handle during init.
- **Left to the builder:** Exact wording of error messages and doc-comment updates, and verifying that no third-party licence notice change in FineType v0.6.69 breaks `deny.toml` or `notices.py`.
