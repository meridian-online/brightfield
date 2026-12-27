# Protocol versions and stepping back

The console's Versions panel lists a chart's versions or the Protocol's own versions, and can step a Protocol back to an earlier version with every step's SQL and `model.ossie.yaml` restored together. Read this before changing `brightfield-protocol`'s `protocol_history.rs`, `versions.rs`, or `window/protocol_versions.rs`.

| What | Key | Also reached from |
| --- | --- | --- |
| List the Protocol's versions, or the chart's again | `p` in the Versions panel | the switch at the panel's head, the palette (`open-protocol-versions`) |
| Move over the listed versions | `j` / `k` or arrows in the Versions panel | clicking in the panel |
| Step the Protocol back to the version under the cursor | `Enter` in the Versions panel | the `Step back` button on the cursor's row |
| Clear the cursor | `Esc` in the Versions panel | clicking outside the panel |

## How the Versions panel switches

- **One panel for both histories.** When the open window has both a chart file and a Protocol folder, a switch at the trailing end of the head line toggles between the chart's versions and the Protocol's (`Show the Protocol's versions` / `Show the chart's versions`, or `p` while the panel holds focus). With no chart to list (such as a hand-written Protocol with no chart), the panel lists the Protocol's versions directly and draws no switch.
- **Step descriptions.** Each Protocol version row names the steps added, changed or removed since the version before it, and `other settings changed` for changes outside the steps.
- **Focus rules.** While the console is drawn and the Versions panel holds focus, the grid and workflow graph do not consume its keys (`j`, `k`, `Enter`, `Esc`, `p`). Clicking back into the canvas returns keyboard focus without closing the console, and switching to surfaces that draw no console (such as Model view, the front door, or an empty Protocol) releases Versions focus cleanly.

## Recorded step SQL and `model.ossie.yaml`

- **Each version carries its own recorded state.** `arcform.yaml` names step SQL files and does not contain them, and `arc`'s per-file history prunes after 50 writes and snapshots no SQL files on manifest edits. Instead of inferring SQL from file timestamps, Brightfield records a `ProtocolState` bundle beside each manifest version in the history store (`protocol-state/<version-id>.json`, outside the Protocol folder under the manifest's history key directory).
- **What is recorded.** Every Brightfield Protocol write (`operation::*`, `manifest_edit::write`, `secrets_picker::record_picks`) captures all relative `sql:`, `check:`, and `measure:` step files named by the manifest, plus `model.ossie.yaml` when present. Join materialisations, rewrites, drops, and country boundary model updates refresh the latest recorded version's `model.ossie.yaml` after writing the model file.
- **Folder moves and copies.** Reading a version's recorded state adopts `protocol-state/<id>.json` from an earlier key directory via `protocol-versions.jsonl` if the Protocol folder was renamed, moved, or copied, matching `arc`'s snapshot adoption. State files are pruned alongside `arc`'s 50-entry manifest bound, so rewriting one step's SQL more than 50 times never prunes an earlier manifest version's SQL.
- **Versions without recorded SQL are refused.** Versions written by `arc` outside Brightfield, and versions saved before this change, have no recorded `ProtocolState` and are refused before any file is written, with a plain explanation.
- **`model.ossie.yaml` across joins.** Because `model.ossie.yaml` is recorded and restored (or removed when stepping back to a version before it existed) with each version, stepping back across a join materialisation, key-clean rewrite, country join, or dropped join keeps `model.ossie.yaml` and `arcform.yaml` in lockstep, and stepping forward restores the later state.

## Guards and rollback on reopen failure

- **Concurrent-writer and unsaved-work guards.** Stepping back is refused before touching disk while a run (`run_outstanding`), a step preview (`node_preview.runs_in`), an add-sources worker (`being_added_to`), or an open (`open_writing` or `reopen_running`) is writing in the folder, while unsaved changes exist, when the Protocol is untrusted or its folder is gone, when the version predates a source that has since been added (`load_step_names`), or when only step SQL or `model.ossie.yaml` differs from the current manifest (so the replaced state could not be recorded as a distinct version).
- **Two-phase step back with rollback.** `HistoryStore::stage_step_protocol_back` writes the target version's SQL files, `model.ossie.yaml`, and `arcform.yaml`, removes SQL files named only by the replaced steps, and returns a `StagedStepBack`. The window then reopens the Protocol synchronously (`reopen_stepped_back`).
  - When reopening succeeds, `StagedStepBack::commit` checkpoints the replaced manifest (recording its exact on-disk SQL and `model.ossie.yaml`, updating the newest matching entry if `arc` deduplicates the checkpoint onto it) and records the restored manifest as an unmerged save, then shows the confirmation toast.
  - When reopening fails (for example, the preview run fails), `StagedStepBack::rollback` restores `arcform.yaml`, every modified or removed SQL file, and `model.ossie.yaml` with no history entry written, raises an error banner saying the Protocol was put back as it was, and shows no success toast.

`crates/brightfield-protocol/src/protocol_history.rs` and `crates/brightfield-shell/tests/protocol_versions.rs` test each of these invariants.
