# Reference-data join suggestions in Brightfield

## Goals

- Suggest joins from an explorer's columns to hosted reference datasets already live in Meridian's open lake (`https://openlake.meridian.online/`), covering both the initial reference lists and the live postcode and deprivation tables.
- Show each suggested join in the Model inspector (when a table is selected) and in the Column inspector (both the Inspector tab's Column section and the Columns tab's open column card) with five required facts: the matched column (and any tidying applied), the share of values that match, the columns gained, the licence, and the download size.
- Run all value matching strictly on the explorer's machine so explorer column values never leave the device and never influence remote HTTP requests or byte-range access patterns.
- Tidy common postcode and code formats (unspaced/hyphenated/mixed-case Great Britain postcodes, unpadded integer US ZIP codes and ZIP+4, unpadded integer Australian 4-digit postcodes, case/whitespace on ISO and industry codes, and accented country names) before matching, and emit the exact tidying expression into the Protocol SQL step.
- Download the compact discovery index automatically when online (using conditional `ETag` requests), backed by a bundled offline seed so Brightfield works air-gapped and offline, with a switch in Preferences to turn automatic index downloads off.
- Download a reference dataset only when the explorer accepts a join (showing a calm confirmation sheet for datasets of 100 MB or larger when not already cached), writing ordinary reproducible `arcform.yaml` steps (`http_fetch@1` with pinned SHA-256 plus SQL load and `LEFT JOIN` steps, or bundled copies for Natural Earth countries) that execute through the preview path without triggering unrelated exports or publishing steps, and can be undone cleanly.

## Non-goals

- Publishing new upstream reference datasets or hosting held datasets (such as Canadian FSAs or Northern Ireland `BT*` postcodes).
- Building a live DuckLake attachment browser or Neighbourhood private-catalogue UI (this change focuses on the open lake's compact discovery index and local cache; the matcher consumes the same index format that future attached catalogues can emit).
- Automatically mutating a Protocol or downloading reference Parquet files on file open without explicit explorer acceptance.
- Sending explorer values over the network or running remote DuckDB `httpfs` semi-joins against sorted remote Parquet files during suggestion discovery.
- Altering `dovetail`'s internal-table foreign-key discovery rules.

## Architecture

### 1. Compact discovery index (`reference_index`)

Brightfield introduces a versioned, compact discovery index (`ReferenceIndex`, `version: 1`) stored as gzip-compressed JSON (`reference-index.json.gz`):

- **Schema:**
  - `version: u32` (`1`), `generated_at: String` (UTC RFC 3339), `catalog_url: String`.
  - `filters: BTreeMap<String, KeyFilter>` holding deduplicated, compact local membership filters keyed by filter ID (so datasets sharing a key domain such as `census/zcta_2020`, `census/acs_zcta`, and `census/zcta_2020_outlines`, or `abs/poa_2021`, `abs/seifa_poa_2021`, and `abs/poa_2021_outlines`, store their filter once).
    - `ExactBloom { num_bits, num_hashes, bits_b64 }`: 10 bits per key (about 0.8% false-positive rate, `k = 7` hashes using deterministic SHA-256 double-hashing `h1 + i * h2`) over canonicalised keys for datasets up to 150,000 keys.
    - `PrefixBloom { prefix_rule, num_bits, num_hashes, bits_b64 }`: compact prefix filter for multi-million-row datasets (`GbSector` for `ons/postcodes_gb` covering roughly 9,500 Great Britain postcode sectors and rejecting Northern Ireland `BT*`, Channel Islands `GY*`/`JE*`, and Isle of Man `IM*`; `LeiLouMod97` for `gleif/lei` checking ISO 17442 mod-97 plus LOU prefix; `NdcLabeler` for `fda/ndc` checking the labeler prefix before `-`).
  - `datasets: Vec<ReferenceDataset>` in deterministic ID order, each carrying: `id` (`<namespace>/<name>`), `table_name`, `title`, `description`, `homepage`, `url`, `sha256`, `download_bytes`, `row_count`, `licence_spdx`, `licence_title`, `attribution`, `keys: Vec<ReferenceKey>`, `enrichment_columns` (`name`, `data_type`), `has_geometry`, and `bundled` (true for `naturalearth/countries_110m` and `naturalearth/country_names`).
  - Each `ReferenceKey` carries: `column`, `data_type`, `finetype_labels: Vec<String>`, `pattern`, `normalisation` (`NormalisationRule`), `name_hints`, and `filter_id`. Supporting multiple keys per dataset lets Natural Earth country tables expose both `iso_a3` (`^[A-Z]{3}$`, `geography.location.country_code_alpha3` and `geography.location.country_code`) and `iso_a2` (`^[A-Z]{2}$`, `geography.location.country_code`) with distinct filters and exact column mappings carried through matching, SQL generation, and relationship metadata.
- **Offline seed and reproducible builder:**
  - `scripts/build-reference-index.py` reads live metadata from `https://openlake.meridian.online/catalog/open.ducklake` (`meta.descriptors`, `meta.fields`, and snapshots/publications) and each live Parquet file's key column(s) to build `crates/brightfield-shell/assets/reference-index.json.gz`.
  - Brightfield embeds `assets/reference-index.json.gz` with `include_bytes!` as its offline seed, covering the reference datasets already live on `openlake.meridian.online` (excluding non-joinable helper tables such as `naturalearth.land_50m`, crosswalk pairs `*_to_*`, synthetic `entry_id` title tables, and `library.edgar_lei`'s multi-key crosswalk).
- **Online refresh and local cache (`reference_index::IndexStore`):**
  - Default remote URL: `https://openlake.meridian.online/catalog/reference-index.json.gz`, overridable via `BRIGHTFIELD_REFERENCE_INDEX_URL` (setting `off` disables remote fetches for tests and air-gapped runs).
  - Cache location: `<config_dir>/reference-index/index.json.gz` alongside `etag.txt` (in the sandbox container for the managed edition, keeping everything inside permitted paths).
  - When online index downloads are enabled in Preferences and the process is not offline (`BRIGHTFIELD_OFFLINE` unset and URL not `off`), a background worker starts after the first interactive frame, sends a conditional HTTP `GET` (`If-None-Match` with stored ETag, `ureq`, Brightfield's User-Agent, 15s connect timeout, 30s read timeout, 10 MiB body cap), validates JSON and schema version before atomically renaming into place, and updates the in-memory `Arc<ReferenceIndex>` if changed.
  - A `304 Not Modified`, `404 Not Found`, or network failure quietly keeps the cached copy or bundled offline seed with no error modal or banner.
  - Headless modes (`--check-type-source`, `export-pdf`, `export-png`, `--shot-after`) never start the background refresh, preserving Brightfield's air-gapped contract.

### 2. Preferences setting (`reference_prefs`)

- Stored in `preferences.json` under `"reference_index_online": true|false` (default `true`, matching the accepted online-by-default ruling), preserving all other keys via `protocols_dir::{read_preferences, write_preferences}`.
- Rendered in Preferences (`crates/brightfield-shell/src/preferences.rs`) as a **Reference datasets** section with a segmented toggle (**Online** / **Offline only**), plain explanation that matching runs on the explorer's computer and datasets download only on accept, a concise status line (dataset count and source: cached/online vs bundled offline copy), and a **Refresh now** button while Online is selected.
- Switching to **Offline only** cancels any in-flight refresh (ignoring late replies) and stops future background refreshes while continuing to serve local matching from the cached or bundled index.

### 3. Local matching and postcode tidying (`reference_match`)

All matching runs on a background worker and never reads remote storage or blocks the UI thread.

- **Confined zero-network sampling:** Source column samples (up to 500 distinct non-null values) are read either from an already materialised local Parquet snapshot or through a strictly confined DuckDB connection configured identically to `protocol_panels::snapshot_tables_cancellable` (`SET autoinstall_known_extensions=false; SET autoload_known_extensions=false; SET custom_extension_repository='/dev/null/brightfield-no-network'; SET allowed_paths=[db, wal]; SET allowed_directories=[spill_dir]; SET enable_external_access=false;`). A view backed by a remote URL fails cleanly under `enable_external_access=false` and is skipped without making any network request.
- **Normalisation rules (`NormalisationRule`):** Shared between Rust local matching and generated DuckDB SQL so previewed match rates match accepted joins:
  - `GbPostcode`: strips whitespace and hyphens, uppercases, and for 5 to 7 character strings inserts a single space before the 3-character inward code (`sw1a1aa`, `SW1A  1AA`, `sw1a-1aa` -> `SW1A 1AA`).
  - `UsZip5`: strips whitespace; for hyphenated strings (`02139-1234`, `2139-1234`) takes the first part and left-pads to 5 digits (`coarsened = true`); for 8 to 9 digit pure numbers pads to 9 and takes the left 5 digits (`coarsened = true`); for 1 to 5 digit pure numbers left-pads to 5 digits (`2139` -> `02139`).
  - `AuPostcode4`: trims whitespace and left-pads 1 to 4 digit pure numbers to 4 digits (`800` -> `0800`).
  - `FipsCode`: trims whitespace; left-pads 3 to 5 digit numbers to 5 digits (`6037` -> `06037`) and 1 to 2 digit numbers to 2 digits (`6` -> `06`).
  - `FixedWidthPad(usize)`: trims whitespace and left-pads pure digits to fixed width (such as 4-digit UK SOC 2020).
  - `UpperTrim`: `upper(trim(CAST(col AS VARCHAR)))` for ISO country codes, UN/LOCODE, ICAO, NAICS, ICD-10-CM, HCPCS, HTS, Schedule B, Ticker, LEI, and LSOA codes.
  - `CountryNameFold`: lowercase, trimmed, accent-folded (`strip_accents(lower(trim(CAST(col AS VARCHAR))))`).
  - `PlainTrim`: `trim(CAST(col AS VARCHAR))`.
- **Stage 1 candidate generation (in-memory):**
  - Evaluates each `(dataset, key)` pair in `ReferenceIndex`.
  - **Specific FineType leaf match:** `source_finetype` is listed in `key.finetype_labels` (for example `iso_a2` matches `geography.location.country_code` with `^[A-Z]{2}$`, `iso_a3` matches `geography.location.country_code_alpha3` and `geography.location.country_code` with `^[A-Z]{3}$`, and `name_key` matches `geography.location.country`).
  - **Multi-jurisdiction narrowing:** every candidate key's `pattern` regex runs against the tidied sample values. Candidates whose tidied sample satisfies `< 30%` of `key.pattern` are discarded before Stage 2.
  - **Guarded generic recall:** for keys typed as `representation.identifier.numeric_code` or `representation.identifier.alphanumeric_id` (such as `census/fips`, `bls/soc_2018`, `ons/soc_2020`, `mhclg/imd_england`, `welsh_government/wimd`) or when a postal column was typed generically as integer/numeric_code because spreadsheets dropped leading zeros, Stage 1 admits the candidate only when at least 90% of tidied sample values satisfy `key.pattern` AND either the column name shares a token with `key.name_hints` or the pattern is jurisdiction-specific (`^E01[0-9]{6}$`, `^W01[0-9]{6}$`, `^[0-9]{2}-[0-9]{4}$`).
- **Stage 2 local overlap measurement & grading:**
  - Distinctness is counted **after** canonical normalisation and coarsening (deduplicating the normalised sample values so `SW1A 1AA` and `sw1a1aa` count as one distinct value, and `02139-1111` and `02139-2222` count as one distinct 5-digit ZCTA).
  - If the dataset is bundled (`naturalearth/countries_110m`, `naturalearth/country_names`) or already verified in `arc`'s shared fetch cache (`~/.arcform/fetch-cache` / `$ARCFORM_FETCH_CACHE`, verified by `sha256`), membership runs against the local Parquet file in confined DuckDB (`MatchVerification::ExactLocal`).
  - Otherwise, membership runs in memory against the key's `KeyFilter` from `ReferenceIndex` (`MatchVerification::IndexBloom` or `MatchVerification::IndexPrefixSketch`).
  - Grading follows complete, non-overlapping bands:
    - **Exact / whitespace-normalised specific leaf (`ExactLocal`):** `Likely` if `overlap >= 0.80` with `>= 3` distinct matched values (or `overlap == 1.0` when 1 to 2 distinct values); `Possible` if `overlap` in `[0.30, 0.80)` or (`overlap >= 0.80` with `< 3` matched and `< 1.0`); suppressed below `0.30`.
    - **Exact / whitespace-normalised specific leaf (`IndexBloom` / `IndexPrefixSketch`):** `Likely` if `overlap >= 0.80` with `>= 3` distinct matched values; `Possible` if `overlap >= 0.30` (including 1 to 2 distinct matched values, so a single-value Bloom false positive is never promoted to `Likely`); suppressed below `0.30`.
    - **Prefix / coarsened specific leaf (such as US ZIP+4 -> 5-digit ZCTA):** `Likely` if `overlap >= 0.80` with `>= 3` distinct matched values (or `overlap == 1.0` under `ExactLocal` only); `Possible` if `overlap >= 0.50`; suppressed below `0.50`.
    - **Guarded generic (`numeric_code`, `alphanumeric_id`, or generic-typed postcode):** `Likely` if `overlap >= 0.90` with `>= 3` distinct matched values; `Possible` if `overlap` in `[0.80, 0.90)` OR (`overlap >= 0.90` with `< 3` distinct matched values); suppressed below `0.80`.
  - Suggestions are sorted deterministically: `Likely` before `Possible`, then higher overlap, then smaller download size (putting `countries_110m` ahead of `countries_50m`/`countries_10m` and non-outline tables ahead of heavy outline tables when overlap ties), then dataset ID and key column ascending.
- **Worker lifecycle and cache keys:**
  - `ReferenceMatchWorker` runs on a single background worker thread, keyed by `(dir, table_name, column_signature, db_mtime, db_len, index_generation, cache_generation)`.
  - `cache_generation` increments whenever `arc assets clear --category cached-datasets` succeeds in `window/downloaded_assets_state.rs` or a reference join run finishes, ensuring `Cached locally` badges and exact-vs-Bloom verification refresh immediately after cache clears.
  - Cleared/invalidated on `documents_changed`, Protocol runs, Model saves, cache clears, and index refreshes, never reading the database on the UI thread.

### 4. Accepting a join, ordinary Protocol steps, preview run, and Undo (`reference_accept`)

Accepting a suggested join writes ordinary, inspectable steps into `arcform.yaml` and materialises the joined table safely:

- **Pre-checks:** Uses Brightfield's existing writable-Protocol predicates (refuses on restricted, untrusted, read-only, or busy-run Protocols with the same reason shown in the inspector). For an opened single data file whose Protocol has not been saved yet, uses its Protocol folder (saving first if needed, matching `pick_choropleth`).
- **Large dataset consent (`>= 100 MB`):** Re-checks `arc`'s shared fetch cache on disk at click time (`fetch_cache_holds_sha256`) rather than trusting stale UI state. When the dataset is not bundled, not verified on disk in the fetch cache, and `download_bytes >= 100 * 1024 * 1024` (100 MB), opens a calm `Overlay::ReferenceJoinConfirm` modal showing dataset title, ID, matched column and overlap, exact download size, licence and attribution, and **Download & join** / **Cancel**. Datasets under 100 MB or verified in cache proceed directly.
- **Per-column join identity (`already_joined`):** Each recorded join step begins with a `-- brightfield-ref-join: <json>` metadata comment (outside `arc`'s `-- generated:` / `-- operation:` namespace, matching `-- brightfield-join:`) carrying `{ source_table, source_column, dataset_id, target_key_column, sha256 }`. `already_joined(dir, source_table, source_column, dataset_id, target_key_column)` checks this recorded mapping so joining `billing_postcode` to `ons/postcodes_gb` marks `billing_postcode` as Already joined while still offering `ons/postcodes_gb` on `shipping_postcode`.
- **Two distinct acquisition paths (`AcquisitionResult`):**
  1. **Bundled (`naturalearth/countries_110m`, `naturalearth/country_names`):** Delegates to `boundaries::add_countries`, which writes `data/boundaries/*.parquet` and records `countries` and `country_names` (keeping a `boundaries::Written` snapshot for rollback/Undo). No `http_fetch@1` step, no `ref_<slug>` step, and no `data/reference/` file is created; the join SQL and model relationship target `boundaries::COUNTRIES` (or `boundaries::COUNTRY_NAMES`) directly.
  2. **Hosted (all remote `openlake.meridian.online` datasets):**
     - Verifies any existing candidate fetch step's operator (`http_fetch@1`), `url`, `out`, and `sha256`, and verifies any existing load step's exact SQL (`SELECT * FROM read_parquet('<out>')`) before reusing them.
     - If an existing step name or output path is occupied by an incompatible step (such as a different SHA-256 after an index refresh, or an analyst-authored step of the same name), allocates a distinct versioned name and path (`fetch_<slug>_<sha8>`, `data/reference/<slug>_<sha8>.parquet`, `ref_<slug>_<sha8>`) without modifying existing steps or joins.
     - Records `arc operator record http_fetch@1` with `url`, `out`, and `sha256` (so `arc`'s shared fetch cache downloads once per machine, verifies SHA-256, works in both Full and Managed editions, and runs offline afterwards), then records the SQL load step (`SELECT * FROM read_parquet('<out>')`).
- **Deterministic join SQL step:** Records `arc sql record --name <disambiguated_join_step> --stage join` with the `-- brightfield-ref-join: <json>` header and plain DuckDB SQL:
  - `LEFT JOIN` preserving every row and column of the explorer's table.
  - Deduplicates the reference table on its normalised key with a deterministic tie-breaker ordering across the selected key column and every non-geometry enrichment column in schema order (`QUALIFY row_number() OVER (PARTITION BY <norm_ref> ORDER BY "<key_col>" ASC NULLS LAST, "<e1>" ASC NULLS LAST, ...) = 1`), so reversing conflicting reference rows produces the exact same output.
  - Emits the explicit `NormalisationRule` SQL expression on both sides so postcode/code tidying is visible and editable.
  - Omits the duplicate reference key column and aliases any colliding enrichment column with `<slug>_<col>`.
- **Model relationship:** When `model.ossie.yaml` exists, appends a relationship (`from: <join_step>`, `to: <target_table>`, `from_columns: [<source_column>]`, `to_columns: [<target_key_column>]`, `decided_by: analyst`, `source_column: <source_column>`) in the same pattern `boundaries::record_relationship` uses, which `ModelPane::open` sets aside and preserves on save.
- **Transactional rollback on recording failure:** Mutations are tracked as they succeed inside `accept_reference_join`. If recording a later step or updating `model.ossie.yaml` fails, every mutation already written is rolled back immediately via `undo_reference_join` (reporting any secondary rollback failure clearly), so a failed record never leaves an orphaned `http_fetch@1` step behind.
- **Safe preview execution (no unrelated side effects):** Once recording succeeds, the window runs `own_files::run_preview` (`preview_writes::run`) on a background worker (holding `own_files::database_lock`) rather than an unrestricted full `Run`. Because `preview_writes` allows `http_fetch@1` while leaving out `COPY ... TO` exports, database writes, and lake publishers, clicking **Join** downloads only the accepted reference dataset and builds the joined table without executing unrelated pending exports or publications.
- **User Undo (`ReferenceJoinWritten` and `undo_reference_join`):**
  - On completed recording, stores `ReferenceJoinWritten` on `MeridianApp` (cleared when leaving the Protocol), keeping it available even if the subsequent preview run fails (for example offline without a cached copy).
  - Removes added steps in reverse order via `operation::remove_step`, removes added model relationships, delegates bundled file/step cleanup to `boundaries::undo` when bundled acquisition wrote steps, and deletes only Protocol-local `data/reference/<file>` copies added by that accept (never deleting the machine-level shared fetch cache entry).
  - Triggerable via an **Undo** button on the confirmation toast/banner and via an **Undo last reference join** control while live.

### 5. UI surfaces in Model inspector and Column inspector

- **Model inspector (`model_inspector.rs`, `model_pane.rs`, `window/model_pane.rs`):**
  - Inside `Inspected::Table(t)`, adds a **Reference joins** section below the table's columns (bounded scroll height so narrow or short inspectors never push sibling buttons off screen).
  - While matching is running, displays a quiet `Checking reference datasets…` line.
  - Each suggested join shows:
    - Target title + dataset ID (`Postcodes of England, Scotland and Wales · ons/postcodes_gb`) and grade pill (`Likely` / `Possible`).
    - Matched column line (`postcode → postcode · tidies postcode spacing & case`).
    - Match share: unqualified (`94% of 412 values match`) only for `MatchVerification::ExactLocal`; prefixed with `~` and labelled as an estimate (`~94% of 412 values match (key filter)` or `~94% of 412 values match (sector filter)`) for `IndexBloom` and `IndexPrefixSketch`, with a hover tooltip explaining exact vs filter vs prefix/sector coverage.
    - Columns gained (`+24 columns: latitude, longitude, lsoa_code, …`, capped with `+N more` and full list on hover).
    - Licence & size (`OGL-UK-3.0 · 52.9 MB` or `OGL-UK-3.0 · Cached locally` or `Public domain · Bundled`, full attribution on hover).
    - **Join** button (or **Already joined** label when already present for `(source_table, source_column, dataset_id, target_key_column)`; dimmed with refusal reason when the Protocol cannot be edited).
  - Records drawn lines and button rects in `InspectorDrawn` so tests verify every rendered field directly.
- **Column inspector (`inspector.rs`, `column_explorer/card.rs`, `window/rails.rs`, `window/explorer_rail.rs`):**
  - In `inspector.rs::column_body`, adds a **Reference joins** subheading for the selected column (rendered only when suggestions exist for that column) showing the same five facts and a **Join** button, wired through a `ReferenceSuggestionsHandle` beside `FormatHandle` and `CommandsHandle`.
  - In `column_explorer/card.rs`, when an open column card has suggestions for that column, renders a compact, narrow-rail-safe (220 pt) **Reference joins** block at the foot of the card with the same five facts and a **Join** button, reporting drawn cards in `CardDrawn`.
  - Clicking **Join** from either surface routes through one shared `MeridianApp::request_reference_join` entry point so large-dataset confirmation, step recording, background preview run, and Undo behave identically from Model view, Inspector tab, and Columns tab.

## Calls made on Hugh's behalf (reversible)

- **Compact gzipped index URL and embedded offline seed:** Brightfield checks `https://openlake.meridian.online/catalog/reference-index.json.gz` (with `ETag` conditional GET and `BRIGHTFIELD_REFERENCE_INDEX_URL` override) and falls back cleanly to a bundled offline seed built from the 39 live tables in `open.ducklake`. This lets reference suggestions work immediately offline and online without waiting on a server deploy; a follow-up Kata issue in `open-analytics` will publish `catalog/reference-index.json.gz` on each lake publish.
- **Two-tier Bloom filters in the index (`ExactBloom` <= 150K keys, `PrefixBloom` for multi-million-row tables):** Keeps the entire index under ~600 KB gzipped so automatic background refreshes stay lightweight while guaranteeing zero explorer values leave the machine and zero HTTP byte-range probing occurs on sorted remote Parquet files. Both Bloom modes display as local estimates (`~`), reserving unqualified percentages for exact local Parquet verification once bundled or cached in `~/.arcform/fetch-cache`.
- **Ordinary `http_fetch@1` + SQL steps run through `preview_writes`:** Recording accepted joins as `http_fetch@1` (with pinned `sha256` and `arc`'s shared fetch cache) plus plain SQL load and deterministic `LEFT JOIN` steps guarantees reproducibility across machines, full compatibility with both Full and Managed editions, visibility under Downloaded assets -> Cached datasets, safe execution without triggering unrelated pending exports or publishers, and clean single-action Undo via `operation::remove_step`.
- **100 MB download confirmation threshold:** Reuses `arc`'s existing 100 MB threshold (`LARGE_REFERENCE_THRESHOLD_BYTES`), re-checked against the local fetch cache at click time, so datasets under 100 MB (including `ons/postcodes_gb` at 52.9 MB) join smoothly on click while `gleif/lei` (148.3 MB) opens a confirmation sheet first when not yet cached.
- **Surfacing in both Inspector tab and Columns tab open cards:** Because Grid opens on the `Columns` tab by default while the `Inspector` tab holds the `Column` section, surfacing the same suggestion block in both (plus the Model inspector's table view) ensures explorers see offers immediately regardless of which right-rail tab is active, without changing any existing layout when a column has no matching reference dataset.
- **Follow-up issues to file outside this repo:** Publishing `catalog/reference-index.json.gz` in `open-analytics`, and updating `/privacy` in `web` to document the automatic index fetch (per the 2026-12-22 ruling).
