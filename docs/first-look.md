# What a file looks like when it first opens

Someone who opens a file sees Brightfield's guesses before they do anything: a type on each column, a chart, and the charts New chart suggests. This page says how to print those guesses for any file, how to find what caused a wrong one, and what an audit of 23 public files found.

## Printing the guesses

```sh
scripts/stage-finetype-bundle-for-source-run.sh
scripts/fetch-duckdb-cli.sh "$(rustc -vV | sed -n 's/^host: //p')" target/duckdb-cli
export ARC_DUCKDB_BIN="$PWD/target/duckdb-cli/duckdb"
cargo build -p brightfield-shell --bin brightfield-shell --example first_look
target/debug/examples/first_look --bundle target/debug/finetype some.csv
```

`crates/brightfield-shell/examples/first_look.rs` opens each file with `data_file::open_any_with_type_source`, the way a file chosen or dropped on the start screen opens: a Protocol is made of it and run, the loaded table is typed, its columns are converted, and the converted table is opened. It prints one JSON object a line:

- **`column`**: the DuckDB type as loaded (`loaded_as`) and after conversion (`storage`); what FineType said of each (`loaded` and `opened`, with the label, its state, and the values checked and failed); the values present before (`loaded_non_null`) and after (`non_null`), so a drop is the number the conversion emptied; the type shown, the colour, and the chart the dashboard gave it (`tile`) or why it gave none (`because`).
- **`chart`**: each chart of the generated dashboard, and each of the four suggestions a new chart opens on.
- **`file`**: rows, columns, whether a point map was drawn, and the columns whose DuckDB type the conversion changed.

A `state` is one of:

- `labelled`: the label stands.
- `dropped`: more than 10% of the checked values fail the label, so the column shows its DuckDB type.
- `unlabelled`: FineType had no answer.
- `unanswered`: FineType could not be asked, as with a list column. `why` gives the reason.
- `not asked`: no FineType bundle was loaded.

A label that stands in `loaded` is carried to `opened` and not checked again. A dropped or missing one is asked for again on the converted table, with another sample, so the two can differ. `opened` is what the reader sees.

The Protocol, its database and history, and Brightfield's settings all go to a temporary folder, so no setting of a person's changes the output and none is written. Brightfield's own caches are used as they are in the window. The command stops with an error when every column is `not asked`, since that means the bundle did not load.

A file named on Brightfield's command line takes another route, with no Protocol. It draws a different sample and keeps a column as text unless every value converts (`docs/column-formats.md`), so its types can differ from these.

## Finding the cause

| Cause | How to tell |
|---|---|
| **a. Brightfield** | The label is right and the check, the conversion or the choice of chart lost it. Or `finetype_profile` in the bundled extension gives the right label for most other samples of the column, and Brightfield's sample gives a wrong one. |
| **b. A FineType rule** | `finetype profile -f FILE -o json` names a rule in `disambiguation_rule`, or the label is right and its own rule refuses the values. |
| **c. The FineType model** | The extension gives the wrong label on most samples, and the command names no rule. |

Two traps:

- **The command and the extension differ.** Brightfield uses FineType's DuckDB extension. The command has a fallback the extension lacks, so on the same 100 rows they disagreed on 25 of 275 columns. A right answer from the command alone does not put the fault in Brightfield: ask the extension about the same values under the same column name.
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

- **Suggested charts:** 19 of the 21 files offered a histogram first got one of an identifier, a row number, a code, a year or a coordinate. Two got a measure worth seeing.
- **Wrong specific types shown:** 31 columns. The model alone set 20, a rule set 9, and Brightfield's sample 2.
- **Right types dropped:** 29 columns. Brightfield's side caused 22 and FineType's rules 7.
- **Values emptied:** five files lose values when a column is converted. The worst is the UK house prices, where all 20,000 `transaction_id` values become empty. The lost text is kept in the Protocol's failed rows.
- **Types that depend on the sample:** 70 of the 254 columns with more than 100 values got more than one type over ten samples. This covers 21 files, leaving out the World Bank's and Airbnb's.
- **Maps:** every map the dashboard drew belongs there. One is missing, on the building permits, and the same file is offered a world map of `permit_status` as a suggestion.

### Charts

| File | What the reader sees | Cause |
|---|---|---|
| Titanic, Chicago crimes, OpenFlights, OurAirports (4), SEC, NAICS, Majestic, permits, Airbnb | The first suggestion is a histogram of an id, a code or a row number, such as `PassengerId` | a: suggestions read the storage type and file order, not the label |
| Connecticut wages, GLEIF, payroll, Seattle, San Francisco, World Bank, earthquakes | The first suggestion is a histogram of an area code, a legal form code, a year, a postcode or a latitude | a: the same |
| Titanic, Majestic, frequencies, San Francisco, Connecticut wages | A line is suggested with an id, a postcode or an area code as its time axis | a: the same |
| Chicago crimes, OurAirports runways and frequencies | The dashboard charts an id: `id`, `airport_ref` | a: an id with a dropped label, or labelled as a whole number, is charted by its storage type |
| Connecticut wages | The seven annual wage columns get a histogram and the seven hourly ones get nothing | a: `N/A` counts as a failed value, and only the hourly columns pass the 10% limit |
| Building permits | A world map of `permit_status` is suggested | c: ISSUED and IN PROCESS are labelled countries, and a: the values are not compared with country names |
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
| Earthquakes: `place` | full address | c |
| OurAirports airports: `name` | full address | c |
| Permits: `permit_status` (ISSUED) | country | c |
| OurAirports countries: `keywords` | city | c |
| Code list: `code` (ICD-10 and NAICS) | postal code | c |
| San Francisco: `naic_code` | postal code | c, on half the samples |
| OpenFlights: `tz_database_time_zone` | city | a: 9 of 10 other samples say time zone |
| Titanic: `Ticket` | Excel number format | a: 1 of 10 other samples says so |

`type` in the OurAirports frequencies file was called a password on 2 of 10 samples, though not on Brightfield's own.

### Right types dropped

| File and column | Right type | Cause |
|---|---|---|
| Connecticut wages: seven hourly wage columns | decimal number | a: `N/A` counts as a failure, and the first 500 rows hold more of them than the rest |
| Airbnb: `price` and three other amounts | currency amount | a: a space at the end of each value counts as a failure |
| Titanic: `Age`. Airbnb: four counts | whole number | a: a DOUBLE is checked as `22.0` |
| Permits: four date columns | ISO date | a: two date formats in one column |
| World Bank: `REF_AREA` | three-letter country code | a: the first 500 rows are regional totals |
| OpenFlights: `iata` | IATA code | a: the `\N` missing marker counts as a failure |
| OurAirports airports and countries: `continent` | continent | b: the rule takes names and not two-letter codes |
| Airbnb: four dates such as 8/3/11 | short date | b: the rule needs two digits for the month and day |
| Connecticut wages: `Employment` | whole number | b: the rule refuses `1,160` |

### Values emptied

A value that does not convert becomes empty, and its text goes to the failed rows.

| File and column | Converted to | Values emptied |
|---|---|---|
| UK prices: `transaction_id` (an identifier in braces) | JSON | 20,000 of 20,000 |
| Airbnb: `host_verifications`, `amenities` | JSON | 4 of 4, 3 of 4 |
| GLEIF: `legal_form` (8888, XSNP) | whole number | 18 of 200 |
| OpenFlights: `utc_offset` (`\N`) | decimal number | 353 of 7,698 |
| Connecticut wages: seven annual columns (`N/A`) | currency amount | 78 of 3,829 each |

The last two are missing-value markers, so empty is the right answer. In the same wage columns `>239,200` becomes 239200 and is not counted as failed.

## Running it again

`first_look` always draws the samples Brightfield draws, so it does not reproduce the ten-sample figure. For that, each of ten samples took the 100 non-empty values of a column that come first by `hash(rowid, n)`, for `n` from 0 to 9, and passed them with the column's name to `finetype_profile` in the bundled extension. The comparison with FineType's command used the first 100 rows of the same 21 files.

Run the command over the same files after a change to how a column is sampled, checked, cast or charted, or after a new FineType version, and compare the counts above. Say which FineType version was used, and add a dated section here rather than editing the one above.
