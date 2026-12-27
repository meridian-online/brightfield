# Downloaded assets

Some operators read data too large to ship in the app: model weights, tokenisers, address tables, boundary data. arc keeps these as asset packs in a machine-level store and downloads each one once, verified by SHA-256, for every Protocol that needs it. Brightfield never lets arc download during a run. It checks a Protocol's packs before handing the run over, so the window can show a download and ask before a large one, and surfaces the machine's store in the Downloaded assets sheet. Read this before changing how a Run starts, the missing-pack banner over a Protocol that needs a pack, the Download confirmation sheet, the Downloaded assets sheet, or the title band's download progress.

## The packs there are

arc's built-in catalogue holds one pack: `libpostal`, named "International addresses (libpostal)", a 763 MB download that takes 1.9 GB on disk. `parse_international_address@1` reads it, the operator behind the Split international addresses form (`docs/operation-forms.md`). Brightfield builds arc with its `libpostal` feature on so that step runs here. The band and the sheet print a pack's name and sizes as arc's preflight reports them, so they follow the catalogue of the arc Brightfield pins.

## Who downloads

arc owns the pack catalogue, the store, the downloads and the checks. Brightfield drives them through the same child-process bridge as a run (`crates/brightfield-shell/src/assets.rs`):

- `arc run --preflight-assets --json` (`PreflightJob`) says which packs the steps that would run need, and sorts them into installed, small enough to download without asking, large enough to ask about, and damaged. It downloads nothing.
- `arc assets pull <pack> --json` (`AssetTransfer`) downloads one pack at a time and streams its progress, one JSON event a line. Cancel kills the child, and arc clears what it left half downloaded on its next call.
- Every run is started with `--no-download-assets` (`Run::begin`), so a pack the machine lacks fails the run in arc's words rather than downloading unseen. Opening, reloading and the previews never download.

The threshold between asking and not asking is arc's: 100 MB of download by default, `ARCFORM_AUTO_DOWNLOAD_MAX_BYTES` to change it.

## A Run waits for its packs

A Run, from the title band, a key, the palette or the missing-pack banner, goes through `MeridianApp::gate_run` (`crates/brightfield-shell/src/window/secret_gate.rs`), which first asks for any secrets its steps read (`docs/secrets.md`), then through the pack gate (`crates/brightfield-shell/src/window/asset_gate.rs`) before the run starts:

1. **A Protocol with no operator step runs at once.** Only an operator step can declare a pack, so a Protocol of SQL, command and check steps starts no preflight, and its run starts as it always has.
2. **Otherwise the preflight runs on a worker.** Every pack installed: the run starts. A preflight that fails hands the run to arc anyway, which says what is wrong in its own words.
3. **Small packs missing: they download without asking.** The title band's progress readout stands in Run's place, since the run waits on the download, and says `Downloading <pack> · <n>%`, with `(2 of 3)` when there are several, and a Cancel. The run starts when the last one is in.
4. **A large pack missing: the Download confirmation sheet asks.** It lists every pack the run would download once, large and small together, so a Protocol needing several large packs asks once rather than once per pack. Each pack shows its download and on-disk size and the steps that read it with arc's reason. The sheet also shows the combined sizes, that every file is SHA-256 verified, the folder the packs go in, and the free space there. Download & run is greyed when they do not fit. Download & run downloads them with the title band's progress, then runs. Cancel, Esc and a click on the backdrop download nothing and leave the Protocol unrun.
5. **A damaged pack is downloaded again** in the same transfer, with `--force`.

While a held run checks or downloads, Run reads as under way and a second press is the same press. A held run waiting on the sheet's answer is not under way. A sheet that something else replaces without an answer, such as the close question, counts as Cancel, so the next Run asks again. A held run may start after the window has moved to another document. It then leaves that document's log and panels alone, and it lands on nothing, as any run of a Protocol the window no longer holds does. A sheet about a Protocol the window has left is closed, and its held run let go. A held run counts as a run of its folder, so a preview of one of its nodes waits for it rather than racing the run for the folder's database. When the held run stops without running (the sheet is asked for, or its download is cancelled or fails), a preview waiting on it stops reading as running and says the node has no rows; moving to the node again asks again. The open's check is let go when the window leaves every Protocol, so a Protocol opened again is checked again, and an answer about a Protocol the window has left does not change the banner for the one it shows. A failed download raises a banner naming the pack and arc's reason, and the run is not started. A download does not hold the window's close: the close stops it, and the next Run asks again.

## Opening never downloads

When the window shows a Protocol with an operator step, it runs the same preflight on a worker (`check_assets_on_open`). It checks again when the window shows another folder or the manifest's modification time or length changes. If a large pack is missing, a calm banner inline at the top of the canvas says `Needs <pack> (<size>)` and offers Download & run, which is a Run and so asks with the sheet. Nothing is raised and nothing is downloaded on open. A missing small pack shows no banner, since a Run downloads it without asking. The banner hides while a download for that Protocol is under way, and comes back if the download is cancelled or fails before the large packs are in. A restricted Protocol is not checked: it runs nothing until it is trusted.

The folder checked is the one the window shows, including a hand-written Protocol opened with no table held. The window cannot run that Protocol, but the banner can still say what it needs. The banner draws inline at the top of the canvas (below the ribbon and clear of the rails), where the restricted banner draws when a Protocol is restricted; the two never show together since a restricted Protocol's packs are not checked. Its Download & run is offered on the terms Run is, greyed with Run's sentence wherever Run cannot act. When the Protocol also misses a secret, the same band names both and offers Configure & run instead (`docs/secrets.md`).

## The Downloaded assets sheet

The Downloaded assets sheet (`crates/brightfield-shell/src/downloaded_assets.rs`, window state in `crates/brightfield-shell/src/window/downloaded_assets_state.rs`) manages the machine's local store across three categories without mutating any open `arcform.yaml`:

- **Operator packs** (expanded by default, one row per catalogue pack): shows the pack's name, installed or download size, revision and freshness status, a primary Download / Update / Re-download button (or live inline progress with Cancel while transferring), and a `...` menu for Update, Inspect and Remove. Expanding Inspect shows the operators, licence, policy, per-revision SHA-256 digest and local path (with Reveal in Finder on macOS), and per-revision Remove buttons. Row-level Remove removes a single installed revision immediately and asks inline confirmation when more than one revision is installed.
- **Cached datasets** (collapsed by default): aggregate file count and byte total with Expand and Clear (`cached-datasets`).
- **Runtime artefacts** (collapsed by default): aggregate byte total with Expand showing the runtime stores and Clear on safe disposable categories (`working-dbs`). In the managed edition, `uv_cache` and `duckdb_extensions` rows are omitted from both the expanded list and the displayed totals.
  - **Earlier versions of examples** is a row here when a newer Brightfield has replaced an example that was opened before (`crates/brightfield-shell/src/earlier_examples.rs`). Its size is what the folders Clear would remove take; their working databases are counted under Working databases, though Clear removes them too. Clear takes each older folder that is unchanged, and keeps one that is open in the window or may hold changes; the row says how many are kept.

A transfer started from the sheet lives on `MeridianApp` rather than inside the modal overlay, so closing the sheet with Esc lets the download continue with title-band progress and Cancel (yielding the title band to a Protocol run while one is in progress). Such a transfer holds no run back, so Run stays drawn and can be taken, and the readout stands left of Run. Once a run of the open Protocol waits for the pack it is downloading, the readout stands in Run's place, as that run's own download would. When a Run's preflight finds it needs the pack currently downloading from the sheet, it waits for that transfer before preflighting again (and cancels cleanly if that transfer is cancelled), while Protocols needing other packs run at once.

The title band's readout is the design system's loading cue, then the download's label and share, then Cancel. On a narrow band it gives way in steps so that it never covers the document's name or Share: first to the cue, the share and Cancel, then to the cue alone, and where even the cue has no room it is not drawn (`docs/chrome.md`). The sheet draws the same cue while it reads what is on disk and while an action is busy. Each cue is still while the system's reduced-motion setting is on.

Five entry points open the sheet:

1. **Preferences (`Cmd+,`)**: the Downloaded assets section shows combined disk usage and a **Manage…** button.
2. **Command palette**: the `open-downloaded-assets` ("Downloaded assets") command.
3. **macOS App menu**: `Brightfield › Downloaded Assets…` below `Preferences…`, queued through `OpenQueue::ask_downloaded_assets`.
4. **Download confirmation sheet and missing-pack banner**: the **Manage downloaded assets** button.
5. **Title-band progress readout**: clicking the readout of an active download opens the Downloaded assets sheet, where a run's readout opens the run log.

## The managed edition

A pack is data in the app's own container, never a program, so the managed edition downloads and runs a pack-reading operator as the full edition does. `beyond_edition::OPERATORS` lists such an operator with no outside program. The managed edition's store is inside its sandbox container, at `<container>/Library/Application Support/Brightfield/assets` (`assets::managed_assets_dir`, handed to arc as `ARCFORM_ASSETS_DIR` on every arc child unless the environment already sets it). The Store's entitlements are enough: `network.client` reaches the download, the container needs no grant, and arc's Time Machine exclusion is set inside it. A store outside the container is refused by the sandbox. `docs/app-sandbox.md` records the measured probe (`scripts/sandbox-measure.sh assets`).

## Rulings

- **Only operator steps are preflighted.** An extra arc process before every run of a SQL Protocol would cost time and change nothing, since no other kind of step declares a pack.
- **The open check bands only large packs.** A band offering to download something a Run downloads without asking would add a step for nothing.
- **The banner's Download & run asks again.** It runs a fresh preflight rather than trusting the open's answer, since packs may have been downloaded or removed since.
- **Downloaded assets is a pure machine-store manager.** Updating or removing a pack in the sheet runs `arc assets` only and never edits an open Protocol's `arcform.yaml`.
- **An older version of an example is cleared only when asked, and only when unchanged.** An example's folder is an ordinary Protocol once it is written, so an analyst may have edited it, and a new version is written beside the old one rather than over it. Clear compares a folder with the hash recorded for its revision (`SHIPPED_FOLDER_HASHES`), so an edit, a saved chart or any added file keeps it. A file a step fetched must match the SHA-256 arc noted for it, and one a step unpacked must match its member in the archive, so data edited or replaced in place keeps the folder too. Dates are not used, since a copied file can keep an old one. Any doubt keeps the folder. A new revision of an example adds its hash and leaves the older rows, or the older folder could no longer be recognised.
- **Another Brightfield process is seen only while it runs the folder.** Clear keeps the Protocol its own window has open, and refuses a folder whose run lock another process holds (`run_lock.rs`). An older version that is only open in a second copy of Brightfield is judged like any other, so it is removed if unchanged on disk.
- **Installed packs never expire.** A pack stays until the analyst removes it, offline or not, and a newer revision in the catalogue marks it as having an update rather than replacing it. A Protocol that ran offline yesterday runs offline today.
- **Not yet here:** the confirmation sheet does not name the packs' upstream hosts, since the preflight report carries none.

## Tests

`crates/brightfield-shell/tests/assets_preflight_flow.rs` drives a headless window whose runner is the test binary, against a fixture catalogue served from `127.0.0.1`, through arc's test-only `pack_probe` operator. It covers the open's band with no sheet and no download, one sheet for two large packs chaining into the run, a small pack downloading with title-band progress and no sheet, and a Cancel leaving the Protocol unrun with the band back. `crates/brightfield-shell/tests/downloaded_assets_sheet.rs` covers the three-category sheet (expanded Operator packs and collapsed caches), Inspect details and multi-revision Remove confirmation, byte-identical `arcform.yaml` across updates and removals, all five entry points, and clearing the earlier versions of examples. `crates/brightfield-shell/tests/operator_matching_forms.rs` holds the band and the sheet to the real catalogue: over a saved international address step and an empty store, the band names the pack and its size, Run raises the sheet with both sizes and the step, and Cancel downloads nothing. Its `international_addresses_run_with_the_real_model` runs the step with the real model; it is `#[ignore]`d, and `scripts/nightly-network.sh` fetches the pack and runs it each night (`docs/pull-request-gate.md`). `crates/brightfield-shell/tests/assets_bridge.rs` covers the bridge underneath, and `asset_confirm.rs` and `downloaded_assets.rs` unit tests cover the sorting, edition filtering, copy and progress.
