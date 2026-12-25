# A chart file's loading options

Each entry under a chart file's `data:` says what to load and may set options on it. `crates/brightfield-spec/src/source_options.rs` decides what an entry is read as (`source_format`) and which options that reading uses (`is_used`). The SQL layer (`crates/brightfield-sql/src/source.rs`) picks its reader from the same place, and the analysis reports every other option. So an option is either in the statement or in a note the window shows, never dropped in silence.

## What each option does

| Option | Read on | Elsewhere |
|---|---|---|
| `type` | `csv`, `json`, `parquet` and `spatial` pick the reader over the file's suffix. `table` goes with `query`, `json` with `data` | reported |
| `select` | files, and rows under `data:` | reported on a query and on an attached database |
| `where` | files | reported on a query, on rows, and on an attached database |
| `delimiter`, `sample_size` | CSV. `delimiter` wins over DuckDB's own `delim` | reported |
| `columns`, `delim`, `header`, `nullstr`, `skip`, `types` | CSV. These are DuckDB's names, not the published format's | reported |
| `layer`, a name in text | map files | reported, as is a number |
| `view`, `temp`, `replace` | nothing to do when `true` | `false` is reported |

## Why

Brightfield differs from Mosaic here in six ways, each on purpose: `view`, `temp` and `replace` always act as `true`; `optimize` does nothing; an option Mosaic ignores is reported; a CSV's types come from a sample; `select` works on several rows written in the file; and `spatial` is the only extension a file can ask for.

- **The rows are the ones Mosaic loads.** Mosaic's schema allows `select` and `where` on every kind of entry, but its loader applies neither to a query and does not apply `where` to rows written in the file. Brightfield loads the same rows and says the option had no effect. An author who wants the filter writes it in the query.
- **`select` on rows works for any number of rows.** Mosaic builds a `UNION ALL` there whose first part alone is given the `select`, so DuckDB refuses it once there are two rows and fewer columns. Brightfield applies the documented meaning.
- **`view`, `temp` and `replace` have nothing to change.** Each open document has a DuckDB session of its own. Every source in it is a view, replaces any earlier one of its name, and goes when the document closes. That is what `true` asks for. `false` asks for a stored table, for one that outlives the session, or for an error on a repeated name, and none of these changes which rows a chart draws from a file or a query that gives the same rows each time.
- **`optimize` on a mark's data is not reported.** In Mosaic it turns off the reduction of a long line or area to the points a screen can show. Brightfield has no such reduction, so `optimize: false` has nothing to turn off, and `true` would change no pixel. The sample taken when a page would draw more points than the renderer can hold is separate. It applies whatever `optimize` says, and the chart says when it is a sample.
- **`extensions: spatial` under `config:` loads DuckDB's `spatial` extension**, so a `select` or a query can call its functions. It is the only name acted on: any other extension a chart file names is not installed, since a chart file opened from elsewhere should not choose what Brightfield downloads. DuckDB's own message then names the function it could not find.
- **Types come from DuckDB's own sample unless the file says otherwise.** Mosaic reads every row of a CSV to settle its types (`sample_size: -1`). Brightfield keeps DuckDB's default of 20,480 rows, because a source is a view and the whole file would be read again for each query. A file that needs it sets `sample_size: -1`.
