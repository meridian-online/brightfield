# edgar_gleif Protocol fixture — provenance

`models/*.sql` are vendored **verbatim**, and `arcform.yaml` with the changes
named below, from the public
[open-analytics](https://github.com/meridian-online/open-analytics) repository
(MIT licence, same project family) at `datasets/edgar_gleif/`, the arcform
Protocol that builds the EDGAR ↔ GLEIF crosswalk dataset. Only the manifest and
its SQL models are vendored (no data, no build outputs).

**Source commit.** Both were copied from open-analytics at
[`a5f50b891785eec6da2ccd08677cdce0ee70d208`](https://github.com/meridian-online/open-analytics/tree/a5f50b891785eec6da2ccd08677cdce0ee70d208/datasets/edgar_gleif)
(2026-07-17). The four `models/*.sql` files are byte-for-byte that commit's.
open-analytics has changed the Protocol since; to see how far this copy lags,
diff this folder against `datasets/edgar_gleif/` at that commit and at
open-analytics' `main`.

**Changes made here to `arcform.yaml`**, so a diff against the source commit
shows these and nothing else:

- each source reads its open dataset at its namespaced address
  (`sec/company_tickers_exchange.parquet`, `gleif/lei.parquet`);
- the GLEIF fetch is arc's general `dlt@1` with its REST source written out,
  and the match is arc's general `splink@1` with its inputs by role and its
  model file, where the source commit had the dedicated `gleif_ra_fetch@1` and
  `splink_resolve@1`;
- each step carries a `description`, which the upstream manifest does not
  have: it says why the step is there, and Brightfield's inspector draws it as
  the step's Why when the step is picked. The same text is each step's
  `narrative.doc` in `crates/brightfield-protocol/fixtures/edgar_gleif.contract.json`,
  the run record the front door's crosswalk card opens, and
  `the_crosswalk_run_gives_each_step_its_manifests_reason` fails if the two
  differ.

The fixture exists because it is the real shape a Protocol DAG render
must handle: a 10-file fan-in, a four-quarter parameterised fetch+extract
family, a long-running operator step, a validation gate, and one terminal
Dataset sink.
