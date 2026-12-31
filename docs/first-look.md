# What a file looks like when it first opens

Someone who opens a file sees Brightfield's guesses before they do anything: a type on each column, a chart, and the charts New chart suggests. This page says how to print those guesses for any file, how to find what caused a wrong one, and what an audit of 23 public files found.

## Printing the guesses

```sh
scripts/stage-finetype-bundle-for-source-run.sh
cargo run -p brightfield-shell --example first_look -- --bundle target/debug/finetype some.csv
```

`crates/brightfield-shell/examples/first_look.rs` opens each file with `data_file::open_traced`, the call the window makes for a lone file, and prints one JSON object a line:

- **`column`**: the DuckDB type (`storage`), FineType's label, whether Brightfield kept it (`state`), the values checked and failed, the type shown, the colour, and the chart the dashboard gave it (`tile`) or why it gave none (`because`).
- **`chart`**: each chart of the generated dashboard, and each of the four suggestions a new chart opens on.
- **`file`**: rows, columns, whether a point map was drawn, and the columns cast from text.

`state` is `labelled` when the label stands, `dropped` when more than 10% of the checked values fail it (the column then shows its DuckDB type), and `unlabelled` when FineType had no answer. The command keeps its settings in a temporary folder, so a format someone chose for a file neither changes the output nor is changed. It stops with an error when no column could be typed, since that means the bundle did not load.

A file over 64 MB is read from disk for each question, as it is in the window, so a debug build takes minutes over one.

## Finding the cause

| Cause | How to tell |
|---|---|
| **a. Brightfield** | FineType's own command gives the right type, or the type is right and the check, the cast or the choice of chart lost it. |
| **b. A FineType rule** | `finetype profile -f FILE -o json` names a rule in `disambiguation_rule`, or the label is right and its own rule refuses the values. |
| **c. The FineType model** | The command gives the same wrong label with no rule named. |

Two traps:

- **The command and the extension differ.** Brightfield uses FineType's DuckDB extension. The command has a fallback the extension lacks, so on the same 100 rows they disagreed on 25 of 275 columns.
- **One answer is one sample.** Brightfield asks about 100 values from each column. Ask again with other samples before blaming a rule or the model.

## The audit of 1 January 2027

FineType v0.6.72, 23 files, 412 columns, 404 of them with values. The right answers were judged by reading each column's name and values, by one reader, so treat the counts as a work list and not as an accuracy score.

### The files

| Files | Where they are | Rows |
|---|---|---|
| Chicago crimes, New York building permits, New York payroll, San Francisco businesses, Seattle library checkouts, UK house prices, OurAirports airports, the Majestic Million | `eval/datasets/gold_external` in `meridian-online/finetype` at `8e75a424` | 20,000 each |
| OpenFlights airports, Connecticut wages (`ct_oes_2022`), USGS earthquakes for May 2026, GLEIF companies, SEC companies, and three code lists (ICD-10, NAICS and a mix of both) | the same folder | 7,698, 3,829, 2,022, 200, 200, and 30, 30 and 60 |
| Titanic, sports events | `eval/datasets/csv` in the same repository | 891, 100 |
| OurAirports countries, runways and airport frequencies | ourairports.com, fetched 1 January 2027 | 249, 49,971, 30,428 |
| World Bank Human Capital Project, `WB_HCP.csv` | data360.worldbank.org, fetched 1 January 2027 | 869,379 |
| An Airbnb listings extract, `nyc-listings.parquet` | the GitTables collection | 5 |

The files from FineType's repository are fixed by that commit. The rest can change at their source. These are the starts of the SHA-256 of the copies used:

| File | SHA-256 |
|---|---|
| countries | `2a9dbee69112` |
| runways | `5d057ba2b992` |
| airport frequencies | `bb6811ab887f` |
| `WB_HCP.csv` | `34fc8737c505` |
| `nyc-listings.parquet` | `a2d34caf97b8` |

### In short

- **Suggested charts:** 18 of the 20 files offered a histogram first got one of an identifier, a row number, a code, a year or a coordinate. Two got a measure worth seeing.
- **Wrong specific types shown:** 29 columns. The model alone set 19, a rule set 9, and Brightfield's sample 1.
- **Right types dropped:** 31 columns. Brightfield's side caused 24 and FineType's rules 7.
- **Types that depend on the sample:** 70 of the 254 columns with more than 100 values got more than one type over ten samples. This covers 21 files, leaving out the World Bank's and Airbnb's.
- **Maps:** none was drawn that should not have been. One is missing, on the building permits.

### Charts

| File | What the reader sees | Cause |
|---|---|---|
| Titanic, Chicago crimes, OpenFlights, OurAirports (4), SEC, NAICS, Majestic, permits, Airbnb | The first suggestion is a histogram of an id, a code or a row number, such as `PassengerId` | a: suggestions read the storage type and file order, not the label |
| Connecticut wages, payroll, Seattle, San Francisco, World Bank, earthquakes | The first suggestion is a histogram of an area code, a year, a postcode or a latitude | a: the same |
| Titanic, permits, Majestic, frequencies, San Francisco | A line is suggested with an id or a postcode as its time axis | a: the same |
| Chicago crimes, OurAirports runways and frequencies | The dashboard charts an id: `id`, `airport_ref` | a: an id with a dropped label, or labelled as a whole number, is charted by its storage type |
| Connecticut wages | 22 columns of wages, and the only charts are an area code and an area name | a: a few `N/A` values keep a column text |
| Building permits | No chart over time, though there are four date columns | a: the file mixes `1994-06-13` with `01/03/1990`, so the columns stay text |
| Building permits | No map, though there are coordinates | b: `gis_longitude` is labelled a latitude |
| Earthquakes | The grid ends with two columns the file does not have, `time by day` and `updated by day` | a: columns added for the charts are not hidden |

### Wrong types shown

| File and column | Shown as | Cause |
|---|---|---|
| Airbnb: six image address columns | query string | b |
| Permits: `gis_longitude` | latitude | b |
| UK prices: `transaction_id`, `street` | JSON, full address | b |
| UK prices: `ppd_category_type` (A, B) | blood type | c |
| Connecticut wages: `State FIPS` (always 9) | gender code | c |
| World Bank: `TIME_FORMAT_LABEL` (always CCYY) | DNA sequence | c |
| World Bank: `AGE` (Y15T24) | Excel number format | c |
| World Bank: `UNIT_MEASURE_LABEL` (Percentage) | country | c |
| World Bank: `STRUCTURE_ID`, `AGG_METHOD_LABEL` | city, list | c |
| Airbnb: `name`, `property_type`, `cancellation_policy` | city, city, country | c |
| Earthquakes: `net`, `type`, `locationSource`, `magSource` | region | c |
| Earthquakes: `id`, `place` | username, full address | c |
| OurAirports countries: `keywords` | city | c |
| Code list: `code` (ICD-10 and NAICS) | postal code | c |
| San Francisco: `naic_code` | postal code | c, on half the samples |
| OpenFlights: `tz_database_time_zone` | city | a: 9 of 10 other samples say time zone |

`type` in the OurAirports frequencies file was called a password on 2 of 10 samples. Brightfield's own sample gave another label, which was dropped.

### Right types dropped

| File and column | Right type | Cause |
|---|---|---|
| Connecticut wages: seven hourly wage columns | decimal number | a: `N/A` counts as a failure, and the first 500 rows hold more of them than the rest |
| Airbnb: `price` and three other amounts | currency amount | a: a space at the end of each value counts as a failure |
| Titanic: `Age`. Airbnb: four counts | whole number | a: a DOUBLE is checked as `22.0` |
| Permits: four date columns | ISO date | a: two date formats in one column |
| UK prices: `town_city`, `district` | city, region | a: an unlucky sample |
| World Bank: `REF_AREA` | three-letter country code | a: the first 500 rows are regional totals |
| OpenFlights: `iata` | IATA code | a: the `\N` missing marker counts as a failure |
| OurAirports airports and countries: `continent` | continent | b: the rule takes names and not two-letter codes |
| Airbnb: four dates such as 8/3/11 | short date | b: the rule needs two digits for the month and day |
| Connecticut wages: `Employment` | whole number | b: the rule refuses `1,160` |

The seven annual wage columns keep their currency label and stay text, for the same `N/A` values.

## Running it again

`first_look` always draws the sample Brightfield draws, so it does not reproduce the ten-sample figure. For that, each of ten samples took the 100 non-empty values of a column that come first by `hash(rowid, n)`, for `n` from 0 to 9, and passed them with the column's name to `finetype_profile` in the bundled extension. The comparison with FineType's command used the first 100 rows of the same 21 files.

Run the command over the same files after a change to how a column is sampled, checked, cast or charted, or after a new FineType version, and compare the counts above. Say which FineType version was used, and add a dated section here rather than editing the one above.
