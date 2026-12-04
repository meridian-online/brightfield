# edgar_gleif Protocol fixture — provenance

`models/*.sql` are vendored **verbatim**, and `arcform.yaml` with one change
named below, from the public
[open-analytics](https://github.com/meridian-online/open-analytics) repository
(MIT licence, same project family) at `datasets/edgar_gleif/` — the arcform
Protocol that builds the EDGAR ↔ GLEIF crosswalk dataset. Only the manifest and
its SQL models are vendored (no data, no build outputs). The one change is a
`description` on each step of `arcform.yaml`, which the upstream manifest does
not have: it says why the step is there, and Brightfield's inspector draws it as
the step's Why when the step is picked. The same text is each step's
`narrative.doc` in `crates/brightfield-protocol/fixtures/edgar_gleif.contract.json`,
the run record the front door's crosswalk card opens, and
`the_crosswalk_run_gives_each_step_its_manifests_reason` fails if the two differ.
The fixture exists because it is the real shape a Protocol DAG render
must handle: a 10-file fan-in, a four-quarter parameterised fetch+extract
family, a long-running operator step, a validation gate, and one terminal
Dataset sink.
