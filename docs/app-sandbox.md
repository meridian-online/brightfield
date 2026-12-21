# Brightfield under App Sandbox

What App Sandbox does to Brightfield, measured rather than read from Apple's pages. It is the evidence behind the managed edition, the Mac App Store build. `scripts/sandbox-measure.sh` reproduces every scripted row below.

## Method

The kernel applies App Sandbox from the entitlements in a program's code signature, whoever signed it. So every row here was measured with ad-hoc signatures (`codesign --sign -`), with no Apple enrolment. Bundle identifiers are throwaway (`online.meridian.sandlab.*`), so nothing measured touches the real app's container or its Launch Services registration.

Measured on macOS 27.2, arm64, on 2026-11-17, against `main` at `2e0f3e1f` and the pinned DuckDB CLI, v2.0.0 `d54cbbe3df`.

## Premises: what a sandboxed app's child processes may do

`scripts/sandbox-measure.sh premises` builds a background-only probe app. It is signed with `app-sandbox`, `files.user-selected.read-write`, `files.bookmarks.app-scope` and `network.client`. It holds a helper copy of itself and two copies of the DuckDB CLI. It is handed a folder by `open -a Probe.app <folder>`, which is the open-documents route a Finder double-click takes. A sibling folder that nobody granted is the control.

| Row | What ran | Result |
| --- | --- | --- |
| parent-read | the app reads a file in the folder it was handed | read |
| parent-control | the app reads the ungranted sibling | refused: the sandbox is working |
| child-nobm | a helper signed `app-sandbox` + `inherit`, handed **no bookmark** | read |
| child-control | the same helper reads the ungranted sibling | refused: the child is sandboxed |
| grandchild | that helper's own child, no bookmark | read |
| self-child-nobm | the app's main executable started as its own child, no bookmark | read |
| sh | `/bin/sh -c 'cat <file>'` started by the app | read |
| duckdb-in-bundle | the DuckDB CLI in `Contents/Helpers`, keeping DuckDB's own signature, `read_text` on the file | read |
| duckdb-inherit-signed | the same CLI re-signed as a helper with `app-sandbox` + `inherit` | read |
| duckdb-control, duckdb-inherit-control | either CLI reads the ungranted sibling | refused: `IO Error: Cannot open file "…": Operation not permitted` |
| duckdb-writes-granted | the CLI writes a CSV into the granted folder | written |
| duckdb-in-granted-folder | a copy of the CLI inside the granted folder | not started: the spawn fails as if the file did not exist |
| duckdb-in-ungranted-folder | a copy of the CLI in the ungranted sibling | not started, the same way |
| scoped-saved | a security-scoped bookmark of the folder is saved in the container | saved |
| relaunch-read | the app relaunched with no document resolves the bookmark and starts access | read, not stale |
| relaunch-child-bm | after the relaunch, the helper and its child, handed a plain bookmark, read the folder | read |
| relaunch-child-nobm | after the relaunch, the helper and its child, handed **nothing**, read the folder | read (measured 2026-11-26) |
| relaunch-child-control | after the relaunch, the same helper reads the ungranted sibling | refused (measured 2026-11-26) |
| relaunch-duckdb-nobm | after the relaunch, the inherit-signed DuckDB CLI, handed nothing, reads the file | read (measured 2026-11-26) |
| relaunch-duckdb-control | after the relaunch, the same CLI reads the ungranted sibling | refused (measured 2026-11-26) |

What follows from the rows:

1. **A child inherits the folders the explorer granted after launch.** On macOS 27.2 a sandboxed app's children, and their children, get the grants the app holds when it starts them, whether those grants came from an open-documents event or from a resolved security-scoped bookmark, and with no bookmark handed down. Apple's archived Entitlement Key Reference says the opposite, that a child inherits "only the static rights defined in the main app's entitlements file". On this system it does not hold.
2. **DuckDB's own CLI runs as a sandboxed child, and within the grants.** It reads and writes the granted folder and is refused the rest, whether it keeps DuckDB's signature or is re-signed as an `inherit` helper. So the Store build can ship DuckDB's own CLI, rather than a smaller program standing in for it.
3. **Programs outside the bundle do not start, even from a granted folder.** This is Apple's documented rule, and it is what the managed edition's restriction on command steps rests on. `/bin/sh` and the system's own tools do start, and they run sandboxed.
4. **`open -a` grants what it opens.** So does a Finder open, which takes the same route. A Terminal function that calls `open -a Brightfield` is a working way in for the managed edition.
5. **A security-scoped bookmark survives a relaunch.** It was not stale, and the children it reached after the relaunch read the folder too, with nothing handed to them. This is the path a Protocol reopened from Recents and then run takes: the app resolves the bookmark at launch, and arc and DuckDB's CLI, started with no bookmark, read the folder and are refused its ungranted sibling.

## Signing the bundled DuckDB extensions

Unsandboxed, with the pinned CLI, `excel` was installed into a scratch directory and copied twice:

| Copy | `codesign --force --sign -` | `LOAD` with DuckDB's signature check on |
| --- | --- | --- |
| as installed | not run | loaded |
| re-signed | refused: "main executable failed strict validation"; `--no-strict` gives "internal error in Code Signing subsystem". The file is unchanged and keeps only its linker signature | loaded |

A control settles why. A plain dynamic library signed ad-hoc verifies under `codesign --verify --strict`, and the same library with 512 bytes appended fails it with "main executable failed strict validation". Anything after the code signature breaks it, whoever signed it.

Apple's `codesign` cannot sign a DuckDB extension, because DuckDB appends its metadata and signature block after the Mach-O image. The extension still loads, but it stays ad-hoc. The Mac App Store requires every piece of code in a submitted bundle to be signed with the developer's distribution identity, so shipping loadable extension files is blocked as they are built today. The signed download meets the same problem with FineType's extension under notarisation.

## Baseline: today's Brightfield, sandboxed

`scripts/sandbox-measure.sh baseline` wraps `brightfield-shot` in `.app` variants that differ only in their entitlements. `brightfield-shot` boots the real shell and renders offscreen. Each variant opens the edgar_gleif Protocol's `arcform.yaml`, and the script records the detector line on stderr, the exit status and the picture's hash. The temporary-exception entitlements stand in for a panel grant, as the v0.1.2 measurement did: a trailing `/` grants the folder, and its absence grants the file alone.

| Case | Exit | Picture | Detector |
| --- | --- | --- | --- |
| no sandbox | 0 | `0344b3aa` | `protocol edgar_gleif (23 collapsed / 34 full nodes, …)` |
| no sandbox, `models/` at mode `000` | 0 | `b2aeacd1` | `degraded step build_sec_entities: unreadable: …/models/sec_entities.sql: Permission denied (os error 13) — the read was refused. …` |
| sandboxed, nothing granted | 1 | none | `error: read …/arcform.yaml: Operation not permitted (os error 1)` |
| sandboxed, **the file alone** granted | 0 | `b2aeacd1` | `… unreadable: …/models/sec_entities.sql: Operation not permitted (os error 1) — the read was refused. …` |
| sandboxed, the folder granted read-only | 0 | `0344b3aa` | `protocol edgar_gleif (23 collapsed / 34 full nodes, …)` |
| sandboxed, the folder granted read-write | 0 | `0344b3aa` | the same |
| sandboxed, folder granted, `models/` at mode `000` | 0 | `b2aeacd1` | `… unreadable: … Permission denied (os error 13) …` |
| sandboxed, folder read-only, picture written into it | 1 | none | the protocol line, then the write refused |
| sandboxed, folder read-write, picture written into it | 0 | `0344b3aa` | the protocol line |

What changed since v0.1.2, and what did not:

- **A refused model is now named as refused.** The loader tells a refused read from a missing file, and stderr says "the read was refused", naming the model.
- **It is still drawn without the model, and still exits 0.** A grant on the file alone gives the same picture, byte for byte, as `models/` at mode `000`, at exit 0. Nothing in the window said the Protocol was incomplete beyond the chip's own label. A banner in the window and a non-zero headless exit were needed, and the package measured below has both.
- **A grant on the folder is indistinguishable from no sandbox,** read-only or read-write, as in v0.1.2.
- **Writing needs a read-write grant, and a refused write is loud,** as in v0.1.2.

The run used `brightfield-shot` rather than the window, because the window's first launch offers to make Brightfield the default app. In a measurement run that offer reached macOS's own dialog. The script now answers the offer in each case's preferences, and the headless binary opens no window at all.

## The Store package, measured

On 2026-11-26, macOS 27.2, arm64, the ad-hoc Mac App Store package that `scripts/package-store.sh` builds was measured with `scripts/sandbox-measure.sh baseline --package dist/store/Brightfield.app dist/store/brightfield-shot` and `scripts/sandbox-measure.sh premises dist/store/Brightfield.app`. Each baseline variant carries the package's `Contents/Frameworks`, `Contents/Helpers` and `Contents/Resources` around the managed edition's `brightfield-shot`, so it runs on Meridian's DuckDB library with its extensions compiled in. The probe ran the package's own DuckDB CLI with that library in place of the release CLI. Every probe row came out as in the table above.

| Case | Exit | Detector |
| --- | --- | --- |
| no sandbox | 0 | `protocol edgar_gleif (23 collapsed / 34 full nodes, …)` |
| no sandbox, `models/` at mode `000` | 3 | `degraded step build_sec_entities: unreadable: …/models/sec_entities.sql: Permission denied (os error 13) — the read was refused. …` |
| sandboxed, nothing granted | 1 | `error: read …/arcform.yaml: Operation not permitted (os error 1)` |
| sandboxed, **the file alone** granted | 3 | `… unreadable: …/models/sec_entities.sql: Operation not permitted (os error 1) — the read was refused. …` |
| sandboxed, the folder granted read-only | 0 | the protocol line |
| sandboxed, the folder granted read-write | 0 | the protocol line |
| sandboxed, folder granted, `models/` at mode `000` | 3 | `… Permission denied (os error 13) — the read was refused. …` |
| sandboxed, folder read-only, picture written into it | 1 | the protocol line, then the write refused |
| sandboxed, folder read-write, picture written into it | 0 | the protocol line |
| the Store entitlements, verbatim, nothing granted | 1 | `error: read …/arcform.yaml: Operation not permitted (os error 1)` |
| the Store entitlements, a CSV in `~/Downloads` | 0 | the CSV opened and drew |
| the Store entitlements, the same CSV outside Downloads | 1 | `DDL failed for source 'opened': IO Error: Cannot open file …` |

What changed from the baseline above:

- **A grant that does not reach a model now fails the headless run.** The file-alone grant, and `models/` at mode `000`, exit 3 naming the refused model, where they drew the degraded picture at exit 0. The window is meant to report the same refusal in its banner; on the first TestFlight build it reported it as a failed open instead (below).
- **The Downloads folder needs no grant.** Under `files.downloads.read-write`, which the Store entitlements carry, a CSV in `~/Downloads` opens with nothing granted, and the same file elsewhere is refused. So the managed edition can treat Downloads as readable without a grant and list it in the sources browser, as it does. Adding such a CSV as a source through the window is a hand case below.

## Downloaded asset packs in the container

`scripts/sandbox-measure.sh assets` wraps a Brightfield binary in a bundle signed with the Store's entitlements verbatim (`packaging/store/Brightfield.entitlements`), and runs it as arc (`BRIGHTFIELD_RUN_AS_ARC=1`) with `HOME` at the container, as launchd sets it for a sandboxed app. It serves a fixture pack of one 256 KiB file from `127.0.0.1` through a catalogue file in the container (`ARCFORM_ASSETS_CATALOGUE`), and points arc's store at the folder the managed edition hands it, `<container>/Library/Application Support/Brightfield/assets` (`assets::managed_assets_dir`). Its Protocol has one step of arc's `pack_probe` operator, which reads the pack and is built only into a debug binary, so the two run rows need a debug build, `target/debug/brightfield-shell`, which is the default. A release binary, the Store package's included, prints them as skipped and exits 3. The script exits 1 when any row it measured comes out otherwise.

Measured on 2026-12-09, macOS 27.2.1, arm64, against `main` at `9b0c13c2`, with the debug and release builds of `brightfield-shell`. Both gave the same rows, bar the run rows the release build skips.

| Row | What ran | Result |
| --- | --- | --- |
| run-missing | `arc run --no-download-assets` before the pack is in | exit 1, `needs fixture, which is not installed`, nothing downloaded |
| pull | `arc assets pull fixture --json` | exit 0, installed under `Library/Application Support/Brightfield/assets/packs/fixture/<pack sha>/data/` in the container, byte for byte the served file |
| backup-excluded | the store's root, read from outside | `com.apple.metadata:com_apple_backup_excludeItem` set; `tmutil isexcluded` answers `[Excluded]` |
| verify | `arc assets verify fixture --json` | exit 0, every revision ok |
| run-installed | `arc run --no-download-assets` with the pack in | exit 0, the step read the pack |
| verify-tampered | one byte of the installed file changed, length kept, then `verify` | exit 1, `SHA-256 mismatch for 'data.bin'` |
| remove | `arc assets remove fixture --json` | exit 0, `packs/` empty |
| outside-container | the same pull with `ARCFORM_ASSETS_DIR` outside the container, which nothing granted | exit 1, `store I/O at …: Operation not permitted (os error 1)` |

What follows from the rows:

- **The Store's entitlements are enough for downloaded packs.** `network.client` reaches the download, and the container holds the store with no grant, so the managed edition downloads, verifies, reads and removes a pack as the full edition does. No entitlement was added for it.
- **The store is kept out of Time Machine inside the container too.** arc sets the exclusion when it makes the store's root, and the sandbox lets it.
- **The store has to be in the container.** The same pull into a folder outside it is refused, which is why the managed edition hands arc a path inside its container rather than leaving arc's default, `~/.arcform/assets`, to the home folder.
- **A sandboxed app started straight from a shell begins in its container.** Its current directory is the container's `Data` folder, whatever directory it was started from, so the probe writes its Protocol there. The window's own arc children are started with the Protocol's folder as their directory and run there, as the TestFlight run below shows.

The managed edition's binary was not in the 2026-12-09 run: the probe gave arc the store path that binary would hand it, and `managed_assets_dir_override` is unit-tested for that edition. On 2026-12-14, `scripts/sandbox-measure.sh assets --package dist/store/Brightfield.app` ran against the ad-hoc Store package's own binary (FineType v0.6.69, DuckDB v2.0.1) and passed every non-run row (`pull`, `backup-excluded`, `verify`, `verify-tampered`, `remove`, `outside-container`), skipping the two debug-only `pack_probe` rows (exit 3) as expected for a release binary.

## Local secrets and Keychain in the sandbox

`scripts/sandbox-measure.sh secrets` wraps a Brightfield binary in a throwaway bundle (`online.meridian.sandlab.secrets`) signed inside out with verbatim Store entitlements: `Contents/Helpers/brightfield-helper` with `packaging/store/Helper.entitlements` (`app-sandbox` and `inherit`, zero `keychain-access-groups`), and `Contents/MacOS/brightfield` with `packaging/store/Brightfield.entitlements` (zero `keychain-access-groups`). It starts a local HTTP server on `127.0.0.1` outside the sandbox and runs the main binary under `BRIGHTFIELD_SECRETS_SANDBOX_PROBE=1` (`crates/brightfield-shell/src/secrets_probe.rs`), passing an ephemeral random token on stdin (never in argv or environment variables) and targeting an isolated throwaway Keychain service (`online.meridian.sandlab.secrets.probe`) that is cleaned up on exit via a drop guard.

Measured on 2026-12-17, macOS 27.2.1, arm64, from this change's tree (`main` at `f2ec2f2c` plus `secrets_probe.rs` and `scripts/sandbox-measure.sh secrets`) with both the default debug build and the managed-edition debug build (`--features managed-edition`) of `brightfield-shell`. Both builds passed all eleven rows with exit 0 and left zero items under `online.meridian.sandlab.secrets.probe` in the login Keychain.

| Row | What ran | Result |
| --- | --- | --- |
| sandbox-control | read an ungranted file outside the container | exit 0, `refused: Operation not permitted (os error 1)` |
| keychain-set | `CredentialsVault::add_single` backed by `MacKeychainStore` inside the sandboxed app | exit 0, stored opaque Keychain item; `credentials.json` mode `0600` with 0 secret bytes |
| keychain-get | `MacKeychainStore::get` on the opaque item ID | exit 0, read exact value back from Keychain |
| explicit-unbound | `CredentialsVault::resolve_bound_secrets_for_run` before explicit binding (matching `suggested_env`) | exit 0, 0 secrets resolved without explicit per-Protocol binding |
| helper-runner | `Runner::this_binary()` inside `Contents/MacOS/brightfield` | exit 0, resolved `Contents/Helpers/brightfield-helper` |
| stdin-handoff | bind variable, resolve, and call `Run::begin_with_secrets` running `http_fetch@1` with `headers_env` | exit 0, helper authenticated via `--secrets-stdin` and wrote `build/fetched.txt` |
| no-temp-files | inspect every file in the Protocol folder, `credentials.json`, `TMPDIR`, and arc's DB/cache/history dirs after the run | exit 0, 0 temp secret files; 0 raw secret bytes on disk |
| scrub-logs | `http_fetch@1` redirected to a `400` URL echoing the token | exit 0, scrubbed to `***REDACTED***` in run log and `run.json` (0 raw bytes across 2 artefacts) |
| keychain-delete | `CredentialsVault::delete` followed by `MacKeychainStore::get` | exit 0, deleted Keychain item and pruned bindings; follow-up get returned `None` |
| server-verified | local HTTP server audit outside the sandbox | exit 0, exact Bearer token received on `/secret-check` and `/scrub-check`, and `Authorization` stripped on redirect hop |
| container-clean | full-container byte scan over `Data/` outside the sandbox after probe exit | exit 0, 0 raw secret bytes across every file in the sandbox container |

What follows from the rows:

- **The Store's existing entitlements are enough for macOS Keychain storage.** `MacKeychainStore` (via `keyring` `apple-native` / Security.framework) sets, reads, and deletes opaque Keychain items inside the sandboxed main app with zero `keychain-access-groups` added to `Brightfield.entitlements` or `Helper.entitlements`.
- **Only the main app touches Keychain; the inherit-signed helper receives bound values over stdin.** `Runner::this_binary()` routes `Run::begin_with_secrets` to `Contents/Helpers/brightfield-helper`, which receives the resolved JSON payload over `--secrets-stdin` with zero temp secret files on disk and scrubs sensitive values before writing run logs and `run.json`.
- **Both editions run authenticated `http_fetch@1` steps identically.** The managed-edition build passed every row identically to the full edition, while `beyond_edition.rs` continues to allow `httpfs`-backed DuckDB secrets and restrict unbundled extension secrets (`ai`, `azure`).

## Hand cases

These need the open panel, Finder or the Run control, which a script cannot drive. Each is to be done on a managed build:

- open a CSV in `~/Downloads` and add it as a source, with no grant panel;
- open a Protocol folder from Cmd+O;
- open its `arcform.yaml` alone from Cmd+O;
- open the folder and the file through Finder's Open With;
- save, quit, relaunch and reopen from Recents;
- run;
- propose joins on a folder of tables;
- make Brightfield the default app for CSV;
- install the managed edition beside the full edition under one bundle identifier.

The default-app and shared-identifier cases change the Mac's own settings, so they were left for the TestFlight build, below. That run also covered opening files through the panel, saving, relaunching and running. The fresh macOS VM run below covered opening a Downloads CSV, opening `arcform.yaml` alone, proposing joins on a folder of tables, and confirming Launch Services (`NSWorkspace.shared.urlsForApplications(toOpen:)`) lists both editions under their separate bundle identifiers; adding a Downloads CSV as a source inside an existing Protocol and Finder's Open With were checked by hand on the signed 0.1.10 TestFlight build, in the section below (Finder offers no Open With on a folder, so a folder opens from Cmd+O).

## The first TestFlight build, by hand

On 2026-11-28 the Store package 0.1.9, signed for the Mac App Store and installed through TestFlight, was run by hand on an M1 Pro MacBook Pro (16 GB, macOS 27.2) in a user account that had run the full edition but never the Store edition. The Protocols folder was `~/Documents/Protocols`.

| Case | Result |
| --- | --- |
| First launch | Asked for the Protocols folder once, opening on the existing `~/Documents/Protocols`. |
| A CSV in `~/datasets`, opened through the panel | Opened and drew. |
| A CSV in iCloud Drive (`~/Library/Mobile Documents/com~apple~CloudDocs`) | Made a Protocol in the Protocols folder, ran it, and drew all 891 rows. |
| A kept step, saved | The step's SQL file, `arcform.yaml` and the dashboard file were written into the Protocol's folder. |
| Quit and relaunch | Reopened the last Protocol with no folder prompt. |
| A step's SQL file at mode `000` | The refusal was reported, naming the file and `Permission denied`. The Protocol did not open, and the report was headed as a data file. |
| Run | Ran to success. Every step was skipped as current, and each table was measured. |
| `edgar_gleif` | Opened restricted, drew its 19 steps, and named its first `uv` step as the one this edition can't run. Run was greyed. The version on open-analytics' `main` uses an operator, `dlt`, that this build's arc does not know, and was refused whole; the version before it was used. |
| Brightfield as the default app for CSV | A double-clicked CSV in `~/Downloads` opened as a new Protocol with no folder prompt. A CSV inside a folder holding an `arcform.yaml` opened that folder's Protocol instead, without saying so. |
| Beside the full edition, both `online.meridian.brightfield` | Each kept its own Recents. Finder's Open With listed one Brightfield, and Launch Services opened files in the full edition's copy. |

What it showed:

- **The grants work as designed.** Each file the checks read or wrote, in the Protocols folder, iCloud Drive and Downloads, was reached through a grant or the Downloads entitlement, and the one file made unreadable was reported as refused, though not as the window's banner should: the Protocol did not open, and the report was headed as a data file. Since then the Protocol opens over the tables its last run made, its step is marked `unreadable` on the spine, and the refused-access banner names the file in one sentence (`docs/opening-a-protocol.md`). Setting a step's file to mode `000` again on a TestFlight build is the check that it is fixed.
- **The two editions need different bundle identifiers.** With one identifier shared, Finder treats the two copies as one app and an explorer cannot choose which opens a file. The Store edition keeps `online.meridian.brightfield`, which its App Store Connect record is locked to, and the full edition takes `online.meridian.brightfield.direct`. `packaging/Info.plist` carries the full edition's, `scripts/package-store.sh` sets the Store's on its copy, `scripts/package.sh` refuses a full edition that carries the Store's, and the Store package's self-test checks it carries its own.
- **Dropping a file on the window aborted the app.** The file was in `~/datasets`, which holds an `arcform.yaml`, so the drop opened that folder's Protocol, and a Protocol needs its folder granted: the ask was for the folder, not for the file. The folder panel then ran modally from inside the frame that took the drop, while AppKit was still tracking the drag. The drag's tracking runs the run loop's default mode, where winit runs the events it queued, and winit, still inside that frame, panicked where the panic cannot unwind, which aborted the app. The full edition asks for no folder and does not crash.

  Since then no panel the window raises runs a modal loop inside a frame. The grant panel and the Protocols-folder panel open as a sheet on the window, the way Cmd+O's open panel does, and return at once. Each ask stands, holding the opens behind it, until a later frame reads the panel's answer (`a_drop_waits_for_the_grant_panel_to_answer_on_a_later_frame`). Off the Mac the panels still block, since the crash is AppKit's. Dropping a file again on a TestFlight build is the check that it is fixed.
- **A long open stalls the window.** Opening a 14,132-row CSV's Protocol kept the main thread busy for about 30 seconds, typing the columns and running each mark's query, so macOS showed the pinwheel.
- **A file inside another Protocol's folder opens that Protocol silently.** The note saying so did not appear, so the explorer saw a different dataset from the one they double-clicked.
- **A folder that does not exist is asked for.** A Protocol whose source points at a deleted folder showed the grant panel, opened on `/Volumes`, before failing to read the file.

  A grant can only help a path that exists but is out of reach, so a missing source is no longer asked for. The open check passes over a source file that is not there, and reopening the Protocol names that file as missing before anything runs, in place of DuckDB's "No files found that match the pattern" (`a_source_whose_folder_is_gone_is_reported_missing_not_asked_for`). The full edition gives the same message. This works under App Sandbox because the sandbox refuses a read outside the grants but not a lookup. Measured on 2026-11-29 with an ad-hoc signed probe holding `app-sandbox` and `files.user-selected.read-write`: `stat` on an ungranted folder that exists answered that it is a folder, and on paths that do not exist, ungranted ones included, it answered `No such file or directory`, while `open` on an existing ungranted file was refused with `Operation not permitted`. The panel opened on `/Volumes` because the machine in that run has no `/Volumes/Dev`, the volume the deleted folder was on.

## Re-check of the fixes in a fresh macOS VM

On 2026-12-14, the ad-hoc Store package (`online.meridian.brightfield`, `LSApplicationCategoryType` set to `public.app-category.productivity`, FineType v0.6.69 compiled into DuckDB v2.0.1) and the full-edition package (`online.meridian.brightfield.direct`) were built from this branch's tree (`main` at `bb046c7f` with the `LSApplicationCategoryType` change in `scripts/package-store.sh` and its self-test check) and checked side by side in a clean macOS 26.6.2 (arm64) VM that had never run either edition. The Store bundle was installed in `/Applications/Brightfield.app` and the full edition in `~/Applications/Brightfield.app`. On the host, `scripts/package-store-selftest.sh`, `scripts/sandbox-measure.sh baseline --package`, and `premises` passed against the same Store package, and `assets --package` passed its non-run rows while skipping the two debug-only `pack_probe` rows (exit 3, as recorded above).

| Case | Result |
| --- | --- |
| Launch Services Open With, both editions installed | `NSWorkspace.shared.urlsForApplications(toOpen:)` listed both `/Applications/Brightfield.app` and `~/Applications/Brightfield.app` for both CSV files and Protocol folders. |
| First launch and opt-in telemetry in the sandbox container | The Protocols-folder sheet opened on `~/Documents/Protocols` and saved a security-scoped bookmark to `grants.json` inside `~/Library/Containers/online.meridian.brightfield/Data/Library/Application Support/Brightfield/`. No `telemetry/` directory existed while undecided; choosing **Send usage** persisted `telemetry_consent: "enabled"`, a random UUID v4 `telemetry_install_id`, and `telemetry/sessions/` inside the container (an unkeyed ad-hoc build writes no `telemetry.log` and sends nothing). |
| CSV in `~/Downloads` | Opened with no grant panel, wrote its Protocol to `~/Documents/Protocols`, typed every column with FineType v0.6.69, and rendered the chart beside the grid. |
| Quit and relaunch with a step's SQL file at mode `000` | Reopened the Protocol with no folder prompt over its last run's tables, marked the step `unreadable` on the spine, and showed the `Brightfield was refused access` banner naming `models/02_silver_penguins_sample.sql`. |
| Finder drag-and-drop of a CSV inside an ungranted Protocol folder onto the front door | Opened the grant panel as a sheet (`Brightfield needs access to the folder drop_test`) with no crash and zero entries in `~/Library/Logs/DiagnosticReports/`. Confirming Open opened the Protocol and showed the `The file's Protocol was opened` banner. |
| Protocol whose source folder does not exist (`/Volumes/Nonexistent/gone.csv`) | Opened with no grant panel. |
| Folder of two joinable CSVs (`customers.csv` and `orders.csv`) | Sandboxed `Contents/Helpers/brightfield-helper` ran dovetail and wrote `model.ossie.yaml` proposing `orders_customers` (`N:1`, 0 orphans). |
| Opening `arcform.yaml` alone (`edgar_gleif`) | Opened the grant sheet for the enclosing folder rather than the file alone; confirming Open opened `edgar_gleif` restricted, naming `fetch_gleif_sec_registrations` as the step this edition cannot run. |
| Running the full edition beside the Store edition | Both processes ran concurrently with isolated state directories (`~/Library/Containers/online.meridian.brightfield/Data/Library/Application Support/Brightfield/` versus `~/Library/Application Support/Brightfield/`). |

Because macOS virtual machines cannot sign into Apple Accounts, iCloud Drive and installing the signed `.pkg` through TestFlight were physical-Mac checks before submitting to App Review; the next section records them.

## The signed 0.1.10 build, by hand

On 2026-12-21 the signed Store package 0.1.10, installed through TestFlight (internal group `Meridian`, build processed as valid), was run by hand on an M1 Pro MacBook Pro (14-inch, 16 GB, macOS 26.1), beside the direct-download 0.1.10 (`online.meridian.brightfield.direct`). This is the physical-Mac check the VM re-check above left open.

| Case | Result |
| --- | --- |
| First launch and opt-in telemetry, after clearing the container's preferences | The front-door card offered **Send usage** and **Don't send**, with sending off by default. Preferences showed the usage controls and the link to the local usage log. |
| A CSV in iCloud Drive (`~/Library/Mobile Documents/com~apple~CloudDocs`) | `titanic.csv` opened, made a Protocol, ran, typed its columns and drew the grid. |
| A CSV in `~/Downloads` added as a source inside an existing Protocol (**Add sources**) | After macOS's one-time Downloads prompt (Allow), `runways.csv` previewed and was added to the existing Protocol's spine with `a`, with no open-panel grant. |
| Finder's Open With on a CSV, both editions installed | Listed two entries, as Finder labelled them: `Brightfield` (the Store edition, marked default) and `Brightfield Studio` (the direct edition). Finder offers no Open With on a plain folder, even with `public.folder` declared. |
| Brightfield as the default app for CSV | Double-clicking a CSV opened it in Brightfield once it was the default, set from Finder. Accepting the in-app default-app prompt failed under the sandbox with "The file couldn't be opened" for CSV, Parquet and DuckDB files; that failure is still open. |
| Share after a run | Offered `Save rows as Excel (.xlsx)...`, `Save rows as CSV (.csv)...` and `Save a copy (.zip)...`. |

What it showed:

- **The shared-identifier fix holds on real hardware.** With the bundle identifiers split, Finder lists the two editions as two apps, as the first TestFlight run said it must.
- **A folder has no Open With in Finder.** The folder case in the hand list is covered by opening it from the window (Cmd+O) rather than from Finder.
- **The in-app default-app prompt does not work in the Store edition.** Setting the default from Finder does.
