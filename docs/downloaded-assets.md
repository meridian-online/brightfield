# Downloaded assets

Some operators read data too large to ship in the app: model weights, tokenisers, address tables, boundary data. arc keeps these as asset packs in a machine-level store and downloads each one once, verified by SHA-256, for every Protocol that needs it. Brightfield never lets arc download during a run. It checks a Protocol's packs before handing the run over, so the window can show a download and ask before a large one. Read this before changing how a Run starts, the canvas banner over a Protocol that needs a pack, the Download confirmation sheet, or the title band's download progress.

## Who downloads

arc owns the pack catalogue, the store, the downloads and the checks. Brightfield drives them through the same child-process bridge as a run (`crates/brightfield-shell/src/assets.rs`):

- `arc run --preflight-assets --json` (`PreflightJob`) says which packs the steps that would run need, and sorts them into installed, small enough to download without asking, large enough to ask about, and damaged. It downloads nothing.
- `arc assets pull <pack> --json` (`AssetTransfer`) downloads one pack at a time and streams its progress, one JSON event a line. Cancel kills the child, and arc clears what it left half downloaded on its next call.
- Every run is started with `--no-download-assets` (`Run::begin`), so a pack the machine lacks fails the run in arc's words rather than downloading unseen. Opening, reloading and the previews never download.

The threshold between asking and not asking is arc's: 100 MB of download by default, `ARCFORM_AUTO_DOWNLOAD_MAX_BYTES` to change it.

## A Run waits for its packs

A Run, from the title band, a key, the palette or the canvas banner, goes through `MeridianApp::gate_run` (`crates/brightfield-shell/src/window/asset_gate.rs`) before the run starts:

1. **A Protocol with no operator step runs at once.** Only an operator step can declare a pack, so a Protocol of SQL, command and check steps starts no preflight, and its run starts as it always has.
2. **Otherwise the preflight runs on a worker.** Every pack installed: the run starts. A preflight that fails hands the run to arc anyway, which says what is wrong in its own words.
3. **Small packs missing: they download without asking.** The title band's activity area says `Downloading <pack> · <n>%`, with `(2 of 3)` when there are several, and a Cancel. The run starts when the last one is in.
4. **A large pack missing: the Download confirmation sheet asks.** It lists every pack the run would download once, large and small together, so a Protocol needing several large packs asks once rather than once per pack. Each pack shows its download and on-disk size and the steps that read it with arc's reason. The sheet also shows the combined sizes, that every file is SHA-256 verified, the folder the packs go in, and the free space there. Download & run is greyed when they do not fit. Download & run downloads them with the title band's progress, then runs. Cancel, Esc and a click on the backdrop download nothing and leave the Protocol unrun.
5. **A damaged pack is downloaded again** in the same transfer, with `--force`.

While a held run checks or downloads, Run reads as under way and a second press is the same press. A held run waiting on the sheet's answer is not under way. A sheet that something else replaces without an answer, such as the close question, counts as Cancel, so the next Run asks again. A held run may start after the window has moved to another document. It then leaves that document's log and panels alone, and it lands on nothing, as any run of a Protocol the window no longer holds does. A sheet about a Protocol the window has left is closed, and its held run let go. A held run counts as a run of its folder, so a preview of one of its nodes waits for it rather than racing the run for the folder's database. When the held run stops without running (the sheet is asked for, or its download is cancelled or fails), a preview waiting on it stops reading as running and says the node has no rows; moving to the node again asks again. The open's check is let go when the window leaves every Protocol, so a Protocol opened again is checked again, and an answer about a Protocol the window has left does not change the band over the one it shows. A failed download raises a banner naming the pack and arc's reason, and the run is not started. A download does not hold the window's close: the close stops it, and the next Run asks again.

## Opening never downloads

When the window shows a Protocol with an operator step, it runs the same preflight on a worker (`check_assets_on_open`). It checks again when the window shows another folder or the manifest's modification time or length changes. If a large pack is missing, a calm band over the canvas says `Needs <pack> (<size>)` and offers Download & run, which is a Run and so asks with the sheet. Nothing is raised and nothing is downloaded on open. A missing small pack draws no band, since a Run downloads it without asking. The band hides while a download for that Protocol is under way, and comes back if the download is cancelled or fails before the large packs are in. A restricted Protocol is not checked: it runs nothing until it is trusted.

The folder checked is the one the window shows, including a hand-written Protocol opened with no table held. The window cannot run that Protocol, but the band can still say what it needs. The band shares the restricted band's layer at the canvas top, since the two never show together (a restricted Protocol's packs are not checked). The band's Download & run is offered on the terms Run is, greyed with Run's sentence wherever Run cannot act.

## The managed edition

A pack is data in the app's own container, never a program, so the managed edition downloads and runs a pack-reading operator as the full edition does. `beyond_edition::OPERATORS` lists such an operator with no outside program. The managed edition's store is inside its sandbox container (`assets::managed_assets_dir`, handed to arc as `ARCFORM_ASSETS_DIR`).

## Rulings

- **Only operator steps are preflighted.** An extra arc process before every run of a SQL Protocol would cost time and change nothing, since no other kind of step declares a pack.
- **The open check bands only large packs.** A band offering to download something a Run downloads without asking would add a step for nothing.
- **The banner's Download & run asks again.** It runs a fresh preflight rather than trusting the open's answer, since packs may have been downloaded or removed since.
- **Not yet here:** the sheet does not name the packs' upstream hosts, since the preflight report carries none. The Manage downloaded assets link, and the activity area opening the Downloaded assets sheet while a download runs, arrive with that sheet. Until then a click on the activity area during a download opens the run log, as it does otherwise.

## Tests

`crates/brightfield-shell/tests/assets_preflight_flow.rs` drives a headless window whose runner is the test binary, against a fixture catalogue served from `127.0.0.1`, through arc's test-only `pack_probe` operator. It covers the open's band with no sheet and no download, one sheet for two large packs chaining into the run, a small pack downloading with title-band progress and no sheet, and a Cancel leaving the Protocol unrun with the band back. `crates/brightfield-shell/tests/assets_bridge.rs` covers the bridge underneath, and `asset_confirm.rs`'s unit tests cover the sorting, the band's words and the progress.
