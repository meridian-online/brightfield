# Maps: backdrops, boundaries and choropleths

A point map of longitude and latitude draws over the world's countries in a neutral grey, so coordinates read as places rather than dots in space. A table with a column of countries (as names or ISO codes) can be joined to the bundled country boundaries by a Protocol step and drawn as a filled choropleth: every country outlined, those with data coloured from light to dark, those without in grey with hairline borders, taking part in the page's crossfilter with unmatched rows counted beside it.

This note records where the bundled boundaries come from, how the point-map backdrop works, how a choropleth joins, lowers, crossfilters and reports unmatched rows, how `log` and `quantile` colour scales draw, and the design rulings behind each choice.

The code lives in `crates/brightfield-shell/src/boundaries.rs` (bundled files, copying into a Protocol, the join step, model relationships and undo), `crates/brightfield-shell/src/chart_kinds.rs` (`backdrop_layer`, `point_map`, `choropleth_offer`, `choose_choropleth`, `choropleth_block`), `crates/brightfield-shell/src/dashboard.rs` (`country_column`), `crates/brightfield-shell/src/chart_item.rs` and `crates/brightfield-shell/src/pipeline/{handles,live}.rs` (`ShapeLayer`, shape clicks, hover tips and unmatched notes), `crates/brightfield-spec/src/{parse,analysis}.rs` and `crates/brightfield-conformance/src/support.rs` (`select: toggle` on `geo` plots), `crates/brightfield-sql/src/lower.rs` (`GeometryKey`, `GeoLowerer`), `crates/brightfield-engine/src/{lib,rows}.rs` (`set_geometry_keys`, `Session::unmatched`), and `crates/brightfield-render/src/{mark,scale,legend}.rs` (cartesian `geo` rendering, hit-testing, `LogSequential` and `Quantile` scales and legends).

## Bundled boundaries

Brightfield bundles Natural Earth's 1:110m `admin_0_countries` dataset as two Parquet files prepared by an arcform Protocol and published to `https://openlake.meridian.online/naturalearth/`:

- **`countries_110m.parquet`** (`countries`): one row per country (177 rows) with `iso_a3` (non-null, unique), `iso_a2`, `name` (Natural Earth's `NAME`), `continent`, and `geom` stored as GeoJSON text. Where Natural Earth's `ISO_A3` or `ISO_A2` holds `-99` (such as France and Norway in recent releases), the published table takes `ISO_A3_EH` and `ISO_A2_EH`, so every country has a valid code. Antarctica is kept in the table and filtered out in plots whose data does not reach it.
- **`country_names.parquet`** (`country_names`): one row per normalised spelling (`name_key` non-null and unique, `iso_a3` non-null). Each `name_key` is trimmed, lower-cased and accent-folded with DuckDB's `strip_accents(lower(trim(x)))`, drawn from Natural Earth's name fields (`NAME`, `NAME_LONG`, `FORMAL_EN`, `ADMIN`, `SOVEREIGNT`, `NAME_ALT`, and the `NAME_<lang>` fields across roughly 25 languages), two- and three-letter ISO codes, and a curated alias list for common abbreviations Natural Earth omits (such as `usa`, `us`, `uk`, `rsa` and `eire`). Any spelling that maps to more than one country is dropped.

**Offline and air-gap design.** Storing `geom` as GeoJSON text (`VARCHAR`) lets `geo` layers render offline in every edition without DuckDB's `spatial` extension or network access (`GeoLowerer` passes `VARCHAR` GeoJSON through without `ST_AsGeoJSON`). The download edition fetches `spatial` only on first use, while the Store edition compiles `spatial` and GEOS in so Protocols that read an explorer's own shapefiles through `ST_Read` run there too.

**Size budget and refresh.** The two Parquet files stay under 400 KB together (roughly 190 KB today). `scripts/fetch-boundaries.sh` downloads both from the lake, checks row counts, uniqueness, absence of `-99` codes and total byte size, and writes them to `crates/brightfield-shell/assets/boundaries/` and to `data/boundaries/` in each shipped start that draws countries (`usgs-earthquakes-2025` and `online-retail-ii`). A test in `crates/brightfield-shell/tests/boundaries.rs` keeps every start's copy equal to the app's own copy.

**Licensing and resolution limits.** Natural Earth is in the public domain, which permits bundling without attribution restrictions. GADM is excluded (its licence bars commercial use), and OpenStreetMap boundary data is excluded (ODbL share-alike would bind derived work). The 1:110m scale omits small states and territories (such as Singapore, Hong Kong, Malta, Bahrain and the Channel Islands); rows naming them appear in the unmatched note rather than disappearing silently. Finer country sets, states and provinces, and point-of-view disputed border sets wait for hosted boundary datasets in `open-analytics`.

## Copying countries into a Protocol

`boundaries::add_countries` copies both embedded Parquet files into `<protocol>/data/boundaries/` and records two SQL steps (`countries`, casting `geom::VARCHAR AS geom`, and `country_names`) reading them from that relative path. Because each Protocol holds its own copy, it stays portable and runs offline wherever the folder moves.

- Calling `add_countries` when both steps already hold the recorded statements is a no-op (`Added::AlreadyThere`).
- If the Protocol already has an explorer's own step named `countries` or `country_names` with different SQL, `add_countries` refuses and writes nothing.
- Adding a data source file whose stem collides with an existing step name (such as `countries.csv` after a map added `countries`) assigns the new source a free name (`countries_2`) so it does not overwrite the step.
- Opening someone else's Protocol never writes to it. Generating a dashboard for an explorer's own file (`own_files`) calls `add_countries` when a coordinate pair is detected, and `boundaries::backdrop_copy` stages a Parquet snapshot (`countries.backdrop.parquet`, atomically replaced only when bytes change) for the map's backdrop.

## The point-map backdrop and hover tooltips

`chart_kinds::backdrop_layer` writes a `geo` layer over `countries` as the first layer of a generated point map so it draws underneath every data layer:

- **Always rendered offline:** `OpenOptions::default` (`CountriesBackdrop::Bundled`), Protocol step table sessions (`table_session`), and standalone/bundled-Protocol four-square suggestions (`point-map` and `dashboard` previews, gated by `boundaries::backdrop_allowed` so saved Protocols without a bundled `countries` step or with an analyst's own `countries` table never emit an unbound `from: countries`) resolve `boundaries::bundled_backdrop_copy` lazily when a point map is present. The copy is written once via an atomic `tempfile` staging directory to a content-addressed file in the user's cache directory (with `geom::VARCHAR`) and reused across processes. The backdrop renders independently of the dense-regions cluster overlay (`regions: off`), so a geographic point map never appears borderless.
- **Styling:** filled in the design system's quietest surface tint (`#7f7a7530`) and stroked in `var(--plot-background)` at `strokeWidth: 0.5`, so country borders read as subtle gaps in both light and dark themes without competing with data marks.
- **Antarctica:** carries `filter: "iso_a3 <> 'ATA'"` unless the table's latitude minimum reaches below 60 degrees south (the earthquake start keeps Antarctica because earthquakes occur south of 60 degrees south).
- **Unprojected cartesian plots:** when a plot has no `projectionType` (such as the earthquake start's map with `xDomain: Fixed`, `yDomain: Fixed`, a `dot` layer and a `hexbin` layer), `GeoRenderer` draws longitude through the plot's linear x scale and latitude through its linear y scale, leaving the plot's axes, zoom and brush intact. A literal-filled backdrop contributes no extent to the plot's axes; only a data- or parameter-filled `geo` layer widens unfixed axes (`widen_by_mapped_geometry`).
- **Non-interactive backdrop:** a literal-filled countries backdrop carries no tip and no selection, so a brush sweeps the point layer's columns and a click near an axis belongs to the axis rather than the backdrop. Only a data-filled or parameter-filled `geo` layer frames the map or takes clicks.
- **Inferred identity hover tooltips:** `dashboard::point_map_tooltip_columns` selects up to 3 top identity columns (preferring semantic name/label, city, country, and region/state fields before high-cardinality plain text, skipping coordinates, lineage metadata, constants, numeric/temporal/technical/code columns, and reserved Mosaic lift keys) and writes them onto the subset `dot` mark using standard Mosaic `channels: { col: col }` syntax. `HoverLayer::tooltip_channels` reads `channels:` on `dot` marks and includes those fields ahead of longitude and latitude in the hover readout without duplicating any encoded channel; if a hand-written `channels:` entry names a missing column or expression, the probe falls back to the encoded channels so coordinates still display.

## The choropleth

### Detecting a country column

`dashboard::country_column` finds a country column in two passes, matching the pattern `coordinate_pair` uses for point maps:

1. **FineType label:** `geography.location.country_code` yields `CountryForm::Alpha2`; `geography.location.country` yields `CountryForm::Name`. (Three-letter ISO code typing is tracked in FineType; until it lands, three-letter columns are detected by name or value length.)
2. **Column name (case-insensitive):** `iso2`, `iso_a2` and `country_code` yield `Alpha2`; `iso3`, `iso_a3` and `country_iso3` yield `Alpha3`; `country`, `country_name` and `nation` yield `Name`. When a `country_code` column is chosen, `boundaries::values_are_three_long` checks its non-blank trimmed values and switches to `Alpha3` if every value has length 3.

### Offer, choice and undo

`chart_kinds::choropleth_offer` offers the `choropleth` kind (`icon: globe`) when a table has a country column. For a column of names, the offer notes that names match less reliably than codes. Over a Protocol that operation forms cannot write to (such as a shared start), the offer is greyed with the forms' own refusal sentence.

`chart_kinds::choose_choropleth` writes through the forms' write path: it records `countries`, `country_names` and the join step `<table>_countries`, writes the model relationship, and emits a self-contained Mosaic plot block (`choropleth_block`). Choosing a choropleth a second time over the same table reuses the existing sources and join step. `boundaries::before`, `boundaries::written_since` and `boundaries::undo` track everything one choice added (steps, relationships, a newly created model file and copied Parquet files) so Undo reverses it completely without touching unrelated model entries.

### Where the window offers it

The Chart editor offers the map, in the suggestion four-square a new chart opens on (`four_square::suggestions`). A table with a country column gets a `choropleth` cell in the registry's order of preference, after the histogram, scatter and point map, so it takes one of the three chart cells when fewer than three of those apply. The cell draws no picture before it is picked, since the map reads tables the pick writes. In place of a picture it says what picking it does (*Picking it adds the world's countries to the Protocol and joins <column> to them.*), or the greyed offer's sentence. A table with no country column gets no choropleth cell, as before.

- **Picking it** (`MeridianApp::pick_suggestion`, then `pick_choropleth`) calls `choose_choropleth` over the held table with no measure, so the map counts each country's rows. A data file whose Protocol has no manifest yet is saved first, as a draft's own Save saves it. The block is drawn as the draft over the rows of `countries` and `<table>_countries` from the run the choice made, with the Protocol's model, which gives the join its outlines. The draft is named `<table>_choropleth` and reads as edited.
- **Save keeps the map and its join.** The draft's Save writes `charts/<name>.yaml` reading `countries` and `<table>_countries` by name, and reads the folder again, so the two steps join the spine with the chart.
- **A map left unsaved takes its join back.** The draft holds what the pick wrote (`ChartDraft::wrote`). When the draft goes without a Save (closed without saving, replaced by another document, the window closed or quit, or the Protocol moved, renamed, reloaded or left for another), `boundaries::undo` takes the steps, the relationship and the copied files back. Before a move or a reopen reads the folder, the draft goes with them, so a way out that is then refused leaves no map over steps that are gone. While a run, or a worker opening a Protocol, may write into the folder, the take-back waits until it finishes. A pick waits for the same work: while any run or worker open is still going, picking the map says so and writes nothing, so a waiting take-back never removes steps a new pick found already there. A pick that finds the countries and the join already there writes nothing, and its draft takes nothing back.
- **Ruling (2026-12-04):** the steps a pick writes stay off the spine until the Save, as a form's kept step is unsaved until then, so an unsaved map leaves the Protocol as it was. The pick runs the Protocol on the window's thread, as a form's Save records through arc.

### The model pane keeps the relationship

The relationship runs from `<table>_countries` to `countries`, which are steps and not tables of the model pane's model. The pane sets such a relationship aside when it opens the file (`ModelPane::open`), as its file view sets one aside, so it is left out of the diagram and the silver steps and written back with the model at each Save. `tests/model_pane.rs` holds it: a Save from the pane writes the relationship back.

### The join step and model relationship

`boundaries::add_country_join` records a step `<table>_countries` as a **table** (`CREATE OR REPLACE TABLE`) produced by `boundaries::country_join_sql`:

- It is a `LEFT JOIN` that keeps every column and every row of `table` and appends `iso_a3` (or `iso_a3_matched`, `iso_a3_matched_2`, ... if `table` already has an `iso_a3` column).
- Codes match `upper(trim(col))` against `countries` (`iso_a2` or `iso_a3`); names match `strip_accents(lower(trim(col)))` against `country_names.name_key` joined to `countries`. Blank strings are turned into `NULL` via `NULLIF(..., '')`, so blanks and nulls stay unmatched (`iso_a3 IS NULL`) and never match a country.
- Each match key is deduplicated before joining so no source row is duplicated.
- The joined table stores the matched code and **no copy of `geom`**. Recording the join as a table rather than a view avoids re-folding names and re-joining on every brush, keeping keyed choropleth queries at 1.1 to 1.4 times a plain `GROUP BY` over a million rows rather than roughly 8 times as a view (see Keyed lowering below).

`record_relationship` adds a relationship to `model.ossie.yaml` (`from: <table>_countries`, `to: countries`, `from_columns: [<key>]`, `to_columns: [iso_a3]`) carrying Meridian metadata `geometry: "geom"` and `source_column: "<column>"`. Because writing `model.ossie.yaml` must not reclassify a one-source Protocol or shipped start as a multi-table own-files folder, `own_files` determines a Protocol's shape from its recorded sources rather than from whether `model.ossie.yaml` exists.

### Keyed `geo` lowering

The generated choropleth spec stays plain Mosaic syntax with no Brightfield-specific attributes: a backdrop `geo` layer over `countries` (filtering out Antarctica), a data `geo` layer `from: <table>_countries` with `filter: "<key> <> 'ATA'"`, `filterBy: $sel`, `fill: { count: }` or `{ sum: <measure> }`, `stroke: "var(--plot-background)"`, `strokeWidth: 0.5`, `tip: true`, `select: toggle` as `$sel`, `colorScheme: blues`, `colorScale: linear`, and `projectionType: equirectangular`.

When `LiveDashboard` loads a spec in a folder with a `model.ossie.yaml`, `boundaries::geometry_keys_in` passes every relationship carrying `geometry` metadata into `Session::set_geometry_keys` as a `GeometryKey { key, shapes, shapes_key }`. For an aggregating `geo` layer:

- **With a `GeometryKey`:** `GeoLowerer` aggregates the filtered rows by `key` first, then left-joins onto `shapes` (`countries`) with shapes first (`SELECT s.geom, s.<shapes_key>, s.name, a.<agg> FROM <shapes> s LEFT JOIN (SELECT <key>, <agg> FROM t [WHERE ...] GROUP BY <key>) a ON s.<shapes_key> = a.<key>`). Every country is returned; countries with no matched rows have a null aggregate and render in the design system's null ink (`scales.ink().null`) with the layer's hairline `var(--plot-background)` borders separating neighbouring countries (whether filled or empty). Key filters such as `iso_a3 <> 'ATA'` apply to the shapes side too, and `s.<shapes_key>` and `s.name` are carried through for click selection and hover tips. Only a reader that reads the model's relationship can draw the data layer over a table-of-codes join; without the relationship, only the backdrop layer draws and Brightfield reports the missing relationship.
- **Without a `GeometryKey`:** `GeoLowerer` emits the portable `SELECT geom, <agg> FROM t WHERE geom IS NOT NULL [AND ...] GROUP BY geom`. If a map reads a country join whose model relationship was deleted, the table has no `geom` column; the pipeline detects this and reports the missing relationship rather than a missing column error.

Performance is pinned by `crates/brightfield-engine/tests/geo_key_timing.rs`: over 1,000,000 rows joined by the exact statement a Protocol records against the bundled countries, the keyed query stays within 3 times a plain `GROUP BY` (measured at 1.1 to 1.4 times in release builds, compared to roughly 8 times when the join was recorded as a view).

### Crossfiltering and tips

- **`select: toggle` on `geo` layers:** `vocab.rs` keeps `InteractorKind::Toggle` unimplemented in general, while `crates/brightfield-spec/src/parse/walk.rs` (`in_geo_plot`), `crates/brightfield-spec/src/analysis.rs` (`BrushKind::Shape`) and `crates/brightfield-conformance/src/support.rs` allow it on `geo` plots (other marks keep their existing warning). Clicking a country hit-tests `GeoRenderer`'s projected paths (`geo_feature_at`) and, through `chart_item.rs` and `pipeline/{handles,live}.rs` (`ShapeLayer`, `LiveDashboard::shape_clause`), publishes `"<source_column>" IN (...)` containing every distinct value in the table whose matched key equals that country's code. Two spellings of one country (such as `UK` and `United Kingdom`) both select together, and sibling plots reading the original unjoined table filter without moving onto `<table>_countries`. Clicking the selected country again or pressing Escape clears the clause.
- **Following other plots:** the `geo` layer's `filterBy:` re-queries under clauses from other plots on the page (such as a ranked country bar's `toggleY` or a time brush), with crossfilter self-exclusion.
- **Hover tip:** shows the country's `name` and aggregate value, or `name` alone when the layer has a non-aggregate colour fill.

### Unmatched rows note

Below any `geo` plot whose table has a `GeometryKey` and `source_column`, `LiveDashboard::count_unmatched` calls `Session::unmatched(table, key, source_column)` once per load (cached until reload so gestures do not rescan the table). It counts rows with a null key across the whole table and returns the top five unmatched values ordered by row count descending, ties by value ascending. `chart_item.rs` draws `"{rows} rows not drawn: {v1} {n1}, ..."` in caption type below the plot, ignoring the page's selection (because it reports join coverage, not brush state) and hiding when `rows == 0`.

### A colour legend beside a map

A map keeps its shape, so a projected plot in a box taller than the map needs draws the map centred, with empty space above and below it. A colour legend at the plot's right gives up a band of the box (`legend::carve_right`), and the band starts level with the map's top rather than the box's (`legend::map_top`, applied in `pipeline/compose.rs`), so the legend stands beside the map it describes and not alone in the space above it. The map's top is where its data's northern or southern edge lands through the projection and the plot's fitted y scale, sampled along the edge so a curved projection's bowed parallels are read too. `tests/shelf_edit.rs` (`a_maps_legend_starts_level_with_the_top_of_the_map`) holds it.

The band is as wide as the legend it holds (`legend::right_band_width_of`). A list of categories takes at least the default block, a swatch and a 96-point label column (`legend::block_width`), so a renamed category never moves the plot. A number legend (a ramp, a log or diverging ramp, or steps) takes its ramp, the gap and the widest of its values, measured in the face it is drawn in and rounded up to the next 4 points with 4 to spare, capped at `legend::block_width`. Its values change only with the domain, and they are a few digits, so this is about half the categories' band. Either legend kind widens up to `legend::MAX_BLOCK_WIDTH` (192 points) when its title is wider than its value or swatch column, so common column names such as `median_house_value` fit whole without truncation while runaway titles still elide inside the ceiling. A projected map in a portrait pane is limited by its width, so every point the band does not take draws the map larger. Whether a plot draws a number legend and how wide its band needs to be are known only once its scales are, so the composition's first pass carves the default band and its second pass carves the legend's own, and the next composition starts from that answer. `tests/shelf_edit.rs` (`a_number_on_the_maps_colour_takes_a_band_as_wide_as_its_values`) and the unit test `a_number_legends_block_holds_its_values_and_is_narrower_than_a_lists` hold it.

## `log` and `quantile` colour scales

`log` and `quantile` are drawn colour scales in `crates/brightfield-spec/src/layout/colour.rs` (`DRAWN_COLOUR_SCALES`) with their own render scales and legends (`crates/brightfield-render/src/{scale,legend}.rs`):

- **`colorScale: log`** (`Scale::LogSequential`): maps `ln(v)` linearly across the positive domain; values `<= 0` map to the low end of the ramp rather than producing NaN or missing fill.
- **`colorScale: quantile`** (`Scale::Quantile`): cuts values into `colorN` equal-count steps (default 9), weighting thinned layers and keeping cuts pinned under a fixed domain, with a stepped legend showing each cut's edges. `examples/geo-quantile.yaml` and `crates/brightfield-shell/tests/geo_quantile_baseline.rs` hold the rendered baseline.

## Shipped starts

- **USGS Earthquakes 2025** (`examples/starts/usgs-earthquakes-2025`, revision 3): includes `countries` and `country_names` steps reading `data/boundaries/` and places the grey country backdrop layer first in its unprojected earthquake map (keeping Antarctica because earthquakes reach below 60 degrees south).
- **Online Retail II** (`examples/starts/online-retail-ii`, revision 3): includes `countries`, `country_names`, the `retail_orders_countries` join step, `model.ossie.yaml`, and a log-scaled choropleth of orders by country beside its "Orders, by country (top eight)" bar, both wired to `$sel`. A log scale is used because the United Kingdom holds roughly nine orders in ten, so a linear scale leaves every other country near the bottom of the ramp. Aliases match `EIRE`, `RSA` and `USA`; unmatched values (such as `Unspecified`, `European Community` and small territories outside 1:110m) appear in the unmatched note.

## Design rulings (Hugh, 2026-11-26)

- **Boundaries are a dataset Meridian prepares, not a file the explorer brings.** Geographic reference data should work regardless of locale rather than relying on US-centric example bundles.
- **Bundle a small canonical set, host the rest.** A compact public-domain country set ships inside Brightfield for offline use; finer resolutions, sub-national divisions and alternate projections belong in hosted open-analytics datasets.
- **States and provinces wait for hosted sets.** The bundled set carries countries only.
- **FineType finds the column, the Chart editor offers the map, Relate shows the join.** Keeping the join as ordinary Protocol SQL lets Relate inspect its match rate and lets other charts reuse the joined table.
- **The choropleth and the ranked bar are complementary.** The map supplies a familiar spatial frame; the bar beside it supplies exact rankings and figures, and both filter each other.
- **Defaults stay ordinary Mosaic attributes.** Every generated default (`colorScheme`, `colorScale`, `projectionType`, backdrop fill and stroke, Antarctica filter) lives in the spec where the explorer can edit or remove it.
- **The join is a Protocol step keyed by country code, with shapes attached after aggregation.** Chosen over embedding SQL inside a chart spec (hidden from Relate and editors) and over a Brightfield-only country-keyed mark (not portable Mosaic), keeping interactive brush latency close to a plain `GROUP BY`.
