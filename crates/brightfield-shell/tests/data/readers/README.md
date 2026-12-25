# Reader fixtures

One small file for each operator slot `tests/operator_reader_slots.rs` runs, and for each file reader form the `tests/operation_read_*.rs` tests run. Each is a copy of the file of the same name in arc's own reader fixtures (`tests/fixtures/readers/` at the arc commit `Cargo.toml` pins), byte for byte.

| File | Read by | Where it came from |
|---|---|---|
| `airline.sas7bdat` | `statistics_read@1` | From the pandas test suite (`pandas/tests/io/sas/data/airline.sas7bdat`), BSD-3-Clause. 32 rows, one for each year from 1948 to 1979. |
| `report.pdf` | `pdf_read@1` | Written for arc's tests: three pages, the second blank. |
| `new-user-security.evtx` | `evtx_read@1` | From the samples of github.com/omerbenamram/evtx, MIT or Apache-2.0. Four events. |
| `sites.tar.gz` | `archive_extract@1` | Written for arc's tests: two CSV files in a `sites` folder, a text file and a link. |
| `stores.yaml` | `read-yaml` | Written by hand for arc's tests: a list of two shops. |
| `access.log` | `read-log` | Written by hand for arc's tests: two requests in the Combined Log Format and a line that is not a request. Its addresses are from the ranges reserved for documentation. |
| `syslog.log` | `read-log` | Written by hand for arc's tests: RFC 5424 and BSD syslog messages, a blank line and a line that is not a message. |
| `stock.ods` | `read-ods` | Written for arc's tests: sheets `Stock` and `Sites`, two rows each. |
| `books.xml` | `read-xml` | Written by hand for arc's tests: two `book` records and a note. |
| `tables.html` | `read-html-table` | Written by hand for arc's tests: a page with two tables. |
