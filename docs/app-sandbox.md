# Brightfield under App Sandbox

The architecture, design rulings, and measured evidence behind Brightfield's managed edition, the Mac App Store build. The first two sections record how the edition switch, folder grants, refused-access reporting, sandboxed child processes, restricted mode, and managed DuckDB fit together, with each design ruling and its rationale. The sections from [Method](#method) onward hold the App Sandbox measurements (`scripts/sandbox-measure.sh`), the VM re-check, and the physical-Mac TestFlight runs that back those decisions.

## Architecture

### Editions and the edition switch

Brightfield ships two desktop editions from one code base, defined by what they may run rather than by where they are downloaded:

| Edition | Internal name | Bundle identifier | Channel | Sandbox and capabilities |
| --- | --- | --- | --- | --- |
| **Brightfield** | `managed` (`Edition::Managed`) | `online.meridian.brightfield` | Mac App Store (and the same edition name for future iPad and iPhone builds, with no separate viewer edition) | Runs under App Sandbox. Runs `arc`'s built-in operators, Meridian's bundled FineType CLI helper, and the fixed set of DuckDB extensions compiled into the app's `libduckdb.dylib`. Runs no program outside the app bundle, installs no DuckDB extensions from the network, installs no `brightfield` CLI command on `PATH`, and reads only granted folders, `~/Downloads`, and its sandbox container. |
| **Brightfield Studio** | `full` (`Edition::Full`) | `online.meridian.brightfield.direct` | Self-installed: Homebrew cask, notarised `.dmg` download, tarball, and future Linux and Windows packages | Unsandboxed. Runs `command:` steps, shell preconditions, outside programs such as `uv`, any DuckDB extension, and the `brightfield` CLI command, and reads local paths without folder grants (macOS privacy controls aside). |

Both editions are free and MIT-licensed. The managed edition keeps its own Preferences, Recents, trust store (`trust.json`), grant store (`grants.json`), staged Protocols, and downloaded asset store inside its sandbox container (`~/Library/Containers/online.meridian.brightfield/Data/Library/Application Support/Brightfield/`) and does not import state from a Brightfield Studio install.

The build-time switch lives in `crates/brightfield-shell/src/edition.rs`. It is the one place that inspects `cfg!(feature = "managed-edition")` (`edition::current()`). Code elsewhere asks `edition.allows(Capability::...)` against five capabilities: `CommandSteps`, `OutsidePrograms`, `ExtensionInstall`, `LauncherCommand`, and `UngrantedPaths`. Crates below the shell, such as `brightfield-engine`, receive the choice as an argument rather than gaining a Cargo feature of their own. Enabling `--features managed-duckdb` turns on both `managed-edition` and the linked managed DuckDB library (`docs/managed-duckdb.md`), while `--features managed-edition` alone keeps bundled DuckDB so managed-edition tests can build without compiling DuckDB from source.

### Folder grants, security-scoped bookmarks, and first open

Under App Sandbox the managed edition reaches only paths inside its container, `~/Downloads` (covered by `com.apple.security.files.downloads.read-write`), and folders or files the explorer hands it through a system panel, Finder Open With, double-click, or drag-and-drop. Every grant is read-write (`com.apple.security.files.user-selected.read-write` and `com.apple.security.files.bookmarks.app-scope`), because Brightfield writes steps, models, charts, and run outputs into the Protocols it opens.

`crates/brightfield-shell/src/grants.rs` and `mac_grants.rs` maintain `grants.json` beside `trust.json` in the config folder, keeping one security-scoped bookmark per granted folder or file together with its mount point for non-root volumes:

- **Launch resolution.** `Grants::load` resolves every stored bookmark (`NSURLBookmarkResolutionWithSecurityScope`) and starts access (`startAccessingSecurityScopedResource`). If a folder was renamed or moved in Finder, the bookmark follows it and `grants.json` is re-saved with the new path and refreshed bookmark.
- **Unmounted drives and deleted folders.** If a bookmark fails to resolve because its external volume is unmounted, the entry is kept (not dropped) and reported as `GrantError::Unmounted`; once the drive is plugged back in, the next lookup resolves it again. If a bookmark fails to resolve otherwise (such as a deleted folder), the entry is dropped and reported as `GrantError::Unresolvable`, and the folder will be requested again on next use.
- **Full-edition pass-through.** In Brightfield Studio, `Grants::needs` always returns empty and `ask_grant::keep` is a no-op, so callers need no edition checks and Studio writes no `grants.json`.

Every way a path enters the window passes through the grant checks (`ask_grant.rs`, `open_queue.rs`, `window/grants.rs`, `protocols_dir.rs`, `sources_browser.rs`):

- **First open and deferred Protocols folder.** Cold launch asks for no folder up front. When an explorer opens or drops raw data files before choosing a Protocols folder, Brightfield stages the new Protocol inside its sandbox container (`staged-protocols/` under its config folder, `protocols_dir::staging_root`), which needs no grant, so the explorer sees their data immediately without a permission prompt. Brightfield asks once for the Protocols folder (opening on `~/Documents` with `Protocols` proposed, or offering to open an existing `~/Documents/Protocols`) when the explorer saves a staged Protocol (`⌘S`, moving it out of staging into the chosen folder), chooses **New Protocol** (`⌘N`), opens a Protocol archive or `brightfield://open` link, or sets the folder in Preferences. Cancelling leaves the front door open and asks again when needed. If a previously chosen Protocols folder is out of reach on a later launch, Brightfield asks for that same folder again rather than replacing it with a fresh proposal (`protocols_dir::out_of_reach`).
- **Open panels, Finder, and drops.** Items chosen via `⌘O`, the front door picker, Finder Open With, double-click, Dock drops, or window drops are saved with `ask_grant::keep`. A Protocol's `arcform.yaml` alone is not enough to read sibling `models/` or external sources, so `open_queue::route` returns `OpenOutcome::NeedsGrant` for the enclosing Protocol folder and any ungranted source folders instead of drawing a half-read Protocol.
- **Recents and launch restore.** Reopening a Protocol from Recents or restoring the last Protocol at launch checks the grant store and reports or requests ungranted folders rather than opening half-read.
- **Lone data files and DuckDB databases.** A lone data file opened via Finder, panel, or drop is read through the grant macOS gave on that file, with nothing written beside it. A `.duckdb` or `.db` file opens read-only; if DuckDB reports a refusal because it needs a sibling file such as a write-ahead log (`.wal`), `ask_grant::database_needs_folder` asks for the enclosing folder.
- **Downloads and external sources.** Files inside `~/Downloads` require no open-panel grant under `files.downloads.read-write` (macOS shows its own one-time Downloads prompt). Adding a source outside every granted folder and outside Downloads asks for its enclosing folder. A source whose folder does not exist on disk (such as a deleted path or detached volume) is distinguished by `stat` (`ENOENT` rather than `EPERM`) and reported as missing rather than raising a folder-grant panel.
- **Before a run.** A Protocol opened again, moved from another computer or written by hand may hold a step that writes outside its folder to a place no ask has covered, and DuckDB's refusal part way through a run says less than an ask does. So `gate_run` first reads where each `COPY ... TO` and `EXPORT DATABASE` of the Protocol's SQL steps writes (`destination_picker::local_writes_outside`), and asks for each folder outside the Protocol's that no grant covers (`GrantThen::Run`), under a banner naming it. Allowing each starts the run as it was asked for; a folder not allowed leaves the Protocol unrun with the banner up, and Run asks again. A destination the SQL works out as it runs, and a remote address, are not asked about. The full edition asks for nothing.
- **Running Protocol tests.** `arc test` creates each test's temporary working copy as a hidden sibling directory beside the Protocol folder (`<parent>/.<folder>.arc-test-<random>`) and runs with a working database inside that copy. In the managed edition, `protocol_tests::parent_grant_refusal_for` checks that the Protocol's parent folder is covered by a grant before offering **Run tests** (Protocols kept inside the granted Protocols folder already satisfy this) and refuses with a plain sentence otherwise; `protocol_tests::hold_for_tests` holds the parent folder alongside `run::folders_of(dir)` while `arc test` runs. The full edition asks for nothing.
- **Where a step writes.** A folder picked for a step's output is kept as it is picked. A save panel gives access to one file, and a run writes that file again later, so the Destination modal asks for the file's folder when no grant covers it (`GrantThen::Destination`). A typed path asks when Continue takes it. Cancelling either ask keeps the path, and a path just asked about is not asked about again on Continue. A path typed from `~/` is in the person's own home folder, not the container's. Interactive remote storage browsing (`BRIGHTFIELD_RUN_AS_ARC storage ls --secrets-stdin --json`) runs over `network.client` in both editions, and once a local file-writing step succeeds, the Inspector's **Reveal in Finder** opens Finder on the written file or folder without changing grants.
- **Typed Location field and sources browser.** In the managed edition, typing a path into the Location field accepts only granted folders and raises a grant sheet for an ungranted target. A `~` typed there is the person's own home folder, not the container (`protocols_dir::home`). The folders offered under **Trust a folder above it** stop at that same folder, and the panel **Allow access to a folder…** opens on it. A `~` in a Protocol's own source path is still read from the container's `HOME`, as DuckDB and arc read it when the Protocol runs. The sources browser lists granted folders and Downloads as its places, ending with **Allow access to a folder…**. Its Downloads is `~/Downloads` itself, not the container's link to it (`protocols_dir::home_outside_container`), so a file added is recorded by its own path. A Protocol that already records the container's path is left as it is, and its spine shows `~/Downloads/…` (`protocols_dir::shown_from_home`).
- **Non-blocking sheets on macOS.** Every grant sheet and Protocols-folder sheet opens asynchronously as a modal window sheet (`mac_open::begin_panel` returning `ask_grant::PanelAnswer`), never running a nested modal run loop inside an egui/winit frame, so drag-and-drop and open events cannot re-enter winit and abort the app.

### Refused access reporting

Refused reads and writes are reported in both editions (`crates/brightfield-shell/src/refusal.rs`, `window/notices.rs`), because macOS privacy controls and Unix file permissions can block access in Brightfield Studio just as App Sandbox does in Brightfield:

- **Model reads, open previews, runs, and writes.** Any model classified as `ModelUnreadable` in the protocol graph (`refusals_in_graph`), any step file refused during open preview (`RefusedDuring::StepFile`, leaving the Protocol open over its last run's tables with the step marked `unreadable` on the spine; `docs/opening-a-protocol.md`), and any `Permission denied` or `Operation not permitted` error parsed from `arc`, DuckDB CLI, or `dovetail` output (`refusal_in_engine_text`) raises the error banner **Brightfield cannot access a file** (`REFUSED_BANNER`) naming the refused path.
- **Edition-aware remedy.** In the managed edition, when no grant covers the refused folder, the banner tells the explorer to allow access and the window raises the folder-grant sheet to reopen the Protocol once granted. When a grant already covers the folder (for example, a file at mode `000`), the banner tells the explorer to check file permissions instead of prompting for access again. In Brightfield Studio on macOS, the banner directs the explorer to `System Settings > Privacy & Security > Files and Folders` (or file permissions).
- **Headless exit status.** `brightfield-shot` checks `boot.protocol.refusals()` (which calls `refusal::refusals_in_graph` on the full protocol graph, matching the refused model reads the window reports), prints the degrade lines and one `refused access:` line per path to stderr, writes the PNG, and then exits with status `3` (`refusal::EXIT_REFUSED`) once the PNG is written, so automated checks cannot treat a half-drawn Protocol as success.

### Child processes and `GrantHold`

A Protocol run executes `Brightfield -> arc -> DuckDB CLI`, and model discovery executes `Brightfield -> dovetail`. In the Store bundle, `arc` and `dovetail` run via `Contents/Helpers/brightfield-helper` (a copy of the Brightfield executable), DuckDB runs via `Contents/Helpers/duckdb` (`ARC_DUCKDB_BIN`), and FineType's CLI runs via `Contents/Helpers/finetype` (`FINETYPE_BIN`), each signed with exactly `com.apple.security.app-sandbox` and `com.apple.security.inherit`.

Because macOS child processes inherit the dynamic folder grants held by the parent process (measured in [Premises](#premises-what-a-sandboxed-apps-child-processes-may-do) below), Brightfield passes no bookmarks to child processes. Instead, it resolves saved bookmarks at launch and keeps access open while any child runs: `run::hold_for` takes a `GrantHold` over the Protocol folder, its source folders, and the Protocols folder for the full lifetime of every `arc` run and `dovetail` pass (`crates/brightfield-shell/src/run.rs`, `discovery.rs`), and `protocol_tests::hold_for_tests` additionally holds the Protocol's parent folder during `arc test` runs so `arc test` can create its hidden sibling copy beside the Protocol folder (`crates/brightfield-shell/src/protocol_tests.rs`).

Under App Sandbox, `HOME` and `TMPDIR` resolve inside the app container, so `arc`'s working databases, history, and fetch cache, and DuckDB's temporary files, stay inside the container automatically, with the one exception of `arc test`'s temporary sibling copy under the Protocol's parent folder (covered by `hold_for_tests` above). Downloaded asset packs are placed inside the container at `<container>/Library/Application Support/Brightfield/assets` (`docs/downloaded-assets.md`), and local secrets stay in macOS Keychain read only by the main app and passed to `brightfield-helper` over `--secrets-stdin` with zero helper Keychain entitlements (`docs/secrets.md`).

### Protocols beyond the edition

Before a run and on open, `crates/brightfield-shell/src/beyond_edition.rs` walks a Protocol's steps (including steps inside blocks, block `only_if:` conditions, and `wait:` steps), lifecycle hooks, `connections:`, `secrets:`, and non-DuckDB `engine:` entries. In the managed edition, a Protocol is beyond the edition when it contains:

- a `command:` step, a shell precondition, or a tool precondition that runs a shell command;
- an `arc` operator that spawns an outside program (`uv`, `bun` or `uvr`), with `finetype` exempted because `Contents/Helpers/finetype` ships inside the bundle (any operator absent from `beyond_edition::OPERATORS` defaults to restricted rather than running unvetted);
- a `run_protocol` step whose other Protocol is a folder holding anything in this list, a folder with no Protocol file to read before the run, or a name in the registry (below);
- an unbundled DuckDB extension declared in `extensions:`, loaded with `LOAD`, or installed with `INSTALL` in a `sql:`, `check:`, or `measure:` file or in an inline `only_if:` or `wait.for.query` expression, or any `FORCE INSTALL`, `UPDATE EXTENSIONS`, non-`core` repository install, `VERSION` clause, or extension file path;
- a SQL step that copies rows out to an Azure address (`az://`, `azure://`, `azblob://` or `abfss://`), which DuckDB writes through its unbundled `azure` extension. A copy to a local path runs, and so does one to S3, R2 or Google Cloud Storage, through the built-in `httpfs`;
- a step (`connection:` or `database_write`'s `with.connection`), top-level `connections:` or `secrets:` entry, or non-DuckDB `engine:` whose service type needs an unbundled extension (`motherduck`, `bigquery`, `snowflake`, `athena`, `redshift`, `ai`, `azure`; `duckdb`, `sqlite`, `ducklake`, `postgres`, `mysql`, and `httpfs`-backed secrets run).

Standalone `INSTALL [AND LOAD] <name>` and `INSTALL [AND LOAD] <name> FROM core` statements naming a built-in extension are allowed, because `arc` and Brightfield's in-process engine skip them before running against the managed DuckDB library (`docs/managed-duckdb.md`).

A Protocol beyond the edition opens in restricted mode, showing its spine, steps, SQL, and any saved results without running anything (`trust::refuses_run`). Trust does not lift an edition restriction. Where Brightfield Studio runs the step, the banner is headed `This Protocol needs Brightfield Studio`, and in the managed edition the banner and edition-limit warnings use plain informational text naming **Brightfield Studio** with no clickable download button or external URL (`window/trust.rs`). A step that runs a Protocol from the registry, or one in a folder Brightfield could not read or was not allowed to read, is not Studio's to run either, so each carries a headline and a remedy of its own (below), the grid of a table says the banner gives the reason, and a greyed command says it "needs a Protocol Brightfield can run". Adding a step outside the edition inside the managed edition warns at the moment the step is added. In both editions, a step naming an operator unknown to the pinned `arc` opens restricted as `A newer version of Brightfield is needed` (`unknown_operator.rs`), ranked ahead of edition limits.

### Steps that run a script, a command or another Protocol

What the managed edition does with each of the five kinds of step that run something a Protocol brings with it:

| Step | Adding one in the window | A Protocol that holds one |
|---|---|---|
| A Python script (`uv@1`) | Run a Python script is greyed, and says "Run a Python script needs Brightfield Studio." | Opens restricted: "Step clean runs uv, which this edition cannot run." |
| A JavaScript or TypeScript script (`bun@1`) | Run a JavaScript or TypeScript script is greyed, with the same sentence under its own name. | Opens restricted, naming the step and `bun`. |
| An R script (`uvr@1`) | Run an R script is greyed, with the same sentence under its own name. | Opens restricted, naming the step and `uvr`. |
| A line of shell (`command:`) | Run a command is greyed, and says "Run a command needs Brightfield Studio." | Opens restricted, naming the step and the program its line starts. |
| Another Protocol (`run_protocol@1`) | Run a reusable Protocol is offered, and its form opens. | Runs when the other Protocol is a folder whose steps the edition runs. Otherwise opens restricted, as below. |

The three script commands are greyed through the `FullEdition` need their slots carry (`OperatorUi::full_edition`), as is Fetch from a REST API, whose `dlt` operator starts `uv`, and Run a command through the same need on its registry entry, so the palette, the ribbon and a refused start say the one sentence.

A `run_protocol` step is read through to the Protocol it runs (`child_beyond` in `beyond_edition.rs`):

- **A folder (`./name` or `../name`).** The other Protocol's file is loaded and its steps and hooks are asked the same questions. The first thing found there holds the step back, and the sentence names both steps: "Step run_shared runs the Protocol shared_rules, whose step clean runs uv, which this edition cannot run." That Protocol's own `run_protocol` steps are followed in turn, 16 Protocols deep, which is as deep as arc runs them (`MAX_CHILD_DEPTH`). A Protocol already on the way down is not entered again, so Protocols that run each other end the walk. What is found in a Protocol is kept for the next step that runs it, except an answer of nothing found where one of its steps was not followed, for the depth or for a cycle: a nearer way in, or one from outside the cycle, follows that step, so the Protocol is read again from there.
- **The registry (`namespace/name`).** There are no steps to read on open, so the step holds the Protocol back: "Step run_shared runs a Protocol from the registry, which this edition cannot check before it runs." The pinned arc reads such a name and then refuses to run it, in either edition, so the banner is headed `A Protocol from the registry cannot be run yet` and asks for a folder path such as `../shared`, with no word of Brightfield Studio.
- **A folder with no Protocol to read.** arc resolves the folder and loads its Protocol file when the step runs, after the steps ahead of it, and a failure there before the run only marks the step as due. So an earlier step that unpacks or downloads into `./shared` could put a Protocol there, a line of shell included, that nothing read on open. Where the folder is not there, or its Protocol file does not load, the step holds the Protocol back: "Step run_shared runs the Protocol in ./shared, where Brightfield found no Protocol it could read." The banner is headed `A step runs a Protocol Brightfield could not read` and says the folder must hold a Protocol file that opens before the run starts. The full edition, which runs each kind of step, holds nothing back.
- **A folder Brightfield was not allowed to read.** A folder no grant covers, or one whose permissions shut Brightfield out, may well hold a Protocol, so it is not said to hold none. Where the system refuses the read of the folder or of its Protocol file, the step holds the Protocol back with "Step run_shared runs the Protocol in ../shared, a folder Brightfield was not allowed to read." The banner is headed `Brightfield was not allowed to read a Protocol` and says to open the Protocol again and allow access to the folder when Brightfield asks, or to check the folder's permissions. An open asks for the folder of each Protocol a step or a hook runs (`a_protocol_a_hook_runs_is_asked_for_too`), where that folder is there and no grant covers it, beside the Protocol's own folder and its sources' (`open_queue::admit`), so the walk reads it once it is granted. The Protocols that Protocol runs in turn are asked for the same way (`protocols_it_reaches` in `open_queue.rs`), to the depth the walk goes and past a Protocol already met. A folder still to grant hides what its own Protocol runs, so each open asks for the next folder along, and the banner's advice to open the Protocol again holds however far down the folder is (`a_protocol_run_through_another_asks_for_its_folder_too`). A folder that did not resolve is named in the banner as the step's path reads with its `..` taken out.
- **What is left to arc.** A reference arc refuses as written (blank, padded, absolute, or a bare name such as `shared` that is neither a folder's path nor a registry name), a cycle and a Protocol deeper than arc runs hold nothing back here, since arc refuses to run each. An operator arc does not know inside the other Protocol is left to arc the same way, and as a step of the open Protocol it raises `A newer version of Brightfield is needed`.
- **What the check does not see.** The other Protocol is read on open, on Run and on Save, and arc reads it again when the step runs. A step ahead of it that rewrites a folder already holding a Protocol is not followed.

A step added in the window is asked as it is saved, with the folder it is saved to (`operator_step_in`), so a kept `run_protocol` step whose other Protocol is beyond the edition raises the same warning any step beyond the edition does.

arc starts the other Protocol's run from the executable it is running in. In the Store bundle that is `Contents/Helpers/brightfield-helper`, which serves such a run as arc as it serves the first one (`run::is_child_run`), with the DuckDB CLI, FineType's CLI and the assets folder handed down in the variables arc passes on. This is read from the code and held by the full edition's tests. A `run_protocol` step has not been run under the real App Sandbox, and whether a Protocol in a folder beside the allowed one is reached there is not measured.

### Managed DuckDB, parity gate, and Store packaging

- **DuckDB with extensions compiled in (`docs/managed-duckdb.md`).** `scripts/build-duckdb.sh` builds DuckDB from the pinned source once into `Contents/Frameworks/libduckdb.dylib` with `autocomplete`, `excel`, `sqlite`, `postgres`, `mysql`, `httpfs`, `ducklake`, `spatial`, and `finetype` compiled in (alongside `core_functions`, `parquet`, `json`, and `icu`), `ENABLE_EXTENSION_LOAD=OFF`, and GEOS (`libgeos.dylib`, `libgeos_c.dylib`) and MariaDB Connector/C (`libmariadb.3.dylib`) beside it as replaceable LGPL-2.1 libraries. Both Brightfield (`--features managed-duckdb` via vendored `vendor/libduckdb-sys/`) and `Contents/Helpers/duckdb` link that one library, and zero `.duckdb_extension` files ship in the bundle.
- **Execution parity gate (`docs/managed-duckdb.md`).** `scripts/check-duckdb-parity.sh` (the `duckdb-parity` step, run nightly, by hand, and in the gate of a pull request that moves arc) runs every offline shipped Protocol, the agent Protocols, and `spatial-protocol` on both DuckDB's official release CLI and the managed build, comparing tables, views, macros, run records, files, stdout, and exit status byte for byte, and runs the pinned `arcform` engine and tokenizer test suite against the managed CLI.
- **Packaging and signing (`packaging/README.md`).** `scripts/package-store.sh` assembles the Store bundle with the five app entitlements (`packaging/store/Brightfield.entitlements`), two helper entitlements (`packaging/store/Helper.entitlements`), `ITSAppUsesNonExemptEncryption` false, `LSApplicationCategoryType` set to `public.app-category.productivity`, and third-party licence notices (`Contents/Resources/licenses/`), signs inside out, and wraps the `.pkg` with `productbuild`. `scripts/package-store-selftest.sh` verifies entitlements, signatures, and the absence of `.duckdb_extension` files and of private `CGS` and `SLS` imports; the published winit links two for window blur, which App Review refused, so `vendor/winit/` carries it without them (`vendor/winit/BRIGHTFIELD.md`). `.github/workflows/store.yml` runs the signed build on `workflow_dispatch` and `store-v*` tags.
- **Opening from Terminal.** The Store edition installs no `brightfield` CLI command onto `PATH`. `open -a Brightfield <path>` routes through macOS's open-documents Apple Event and grants the path, matching a Finder double-click (see premise 4 below).

## Design rulings

Each architectural decision behind the managed edition, with its rationale and accepted risks:

- **Pragmatic capability across channels (2026-11-16).** The principle that no distribution channel silently costs capability stands, applied pragmatically: the Store edition may run less than Brightfield Studio so long as it shows the full Protocol restricted, names the step it cannot run, and never fails silently or draws a Protocol with unreadable models omitted.
- **Edition names and one App Store edition across Apple devices (2026-11-17).** Hugh ruled that the Mac App Store edition is plain **Brightfield** and the self-installed edition is **Brightfield Studio**, rather than adding a qualifier to the Store edition or using "Pro"/"Advanced" (which collide with Meridian Pro) or size words (since the Store build bundles extensions and is larger than an unfetched Studio download). The plain name is the base and `Studio` marks additive capability. There is no separate viewer edition: future iPad and iPhone builds share the **Brightfield** name (with device limits noted where editions are compared), and running `arc` and DuckDB inside the app on iOS/iPadOS is acceptable subject to the same execution-parity gate. Both editions remain free and MIT-licensed, and the code's internal `Full` and `Managed` identifiers stay unchanged.
- **Local-first work and Meridian's hosted products (2026-11-16).** Triggering hosted Protocols and querying managed datasets stays easy and encouraged in every edition (`network.client`, `httpfs`, `ducklake`), while local authoring and runs remain the default where work fits on the explorer's Mac. Meridian Pro stays a web product tied to a profile, with no in-app purchase in the Store edition; the App Review guideline 3.1.3(b) risk applies only once sign-in arrives, not on the initial submission.
- **Real DuckDB CLI as an `inherit` helper (2026-11-17).** Initially planned as a custom DuckDB CLI stand-in compiled into Brightfield to resolve passed bookmarks (under Hugh's 2026-11-16 execution-parity condition), the design switched to shipping DuckDB's real shell as an `inherit` helper once the sandbox re-measure proved macOS child processes inherit dynamic folder grants. Accepted risk: if a future macOS enforces Apple's archived documentation and stops inheriting dynamic grants, the bookmark-resolving stand-in returns as the fix. Execution parity with DuckDB's release CLI still binds the Store shell.
- **Extensions compiled once into a shared library, keeping `spatial` (2026-11-17).** Because `codesign` rejects DuckDB's post-Mach-O trailer and App Review forbids runtime extension downloads (guidelines 2.4.5(iv) and 2.5.2), DuckDB and its built-in extensions are compiled from pinned source once into `Contents/Frameworks/libduckdb.dylib` loaded by both Brightfield and the CLI helper, avoiding shipping DuckDB twice and keeping in-process and CLI execution identical. `spatial` stays in the built-in set at the measured sizes (`docs/managed-duckdb.md`) because spatial visualisations over Mosaic are a key showcase; a large size jump goes back for review rather than dropping `spatial`. FineType reaches each edition by the route that fits its channel (compiled in for the Store edition, split Mach-O plus trailer for Studio's signed download, ruled 2026-11-19).
- **GEOS shipped as a replaceable library (2026-11-26).** GEOS (LGPL-2.1, required by `spatial` and GDAL) ships as `libgeos.dylib` and `libgeos_c.dylib` beside `libduckdb.dylib` with its licence text and a three-year written offer of source (`docs/managed-duckdb.md`), rather than dropping GEOS (which would break spatial parity) or blocking launch on legal review. Accepted risk: a rights-holder objection under App Store terms would require shipping a Store build without GEOS; keeping GEOS separate keeps that fallback contained.
- **Postgres and MySQL built into the Store edition (2026-12-24).** `postgres_scanner` (statically linking permissive `libpq` and `lz4`) and `mysql_scanner` are compiled into `libduckdb.dylib` at DuckDB v2.0.1's pinned commits, with MariaDB Connector/C (`libmariadb.3.dylib`, LGPL-2.1-or-later) shipped beside GEOS as its own replaceable library with its licence text and three-year written source offer (`docs/managed-duckdb.md`). Same-commit `.pkg` growth measured +3.64 MB (well within the 29 MB ceiling accepted on 2026-12-24), and a live sandboxed run against PostgreSQL 18.7 and MySQL 8.4.13 verified reads from both servers.
- **Separate bundle identifiers (2026-11-28).** After the first TestFlight run showed a shared `online.meridian.brightfield` collapsed Finder's Open With to one entry and routed double-clicks to the direct build, the Store edition kept `online.meridian.brightfield` (locked on its App Store Connect record and preserving universal-purchase compatibility for iPad and iPhone) and Brightfield Studio moved to `online.meridian.brightfield.direct`.
- **Separate app names (2026-12-22).** Two identifiers still left two apps both called Brightfield in Spotlight, Launchpad, the Dock and Open With, so the self-installed edition ships as `Brightfield Studio.app` and the Store edition stays `Brightfield.app`. `packaging/README.md` says what the rename covers.
- **Skipping compiled-in `INSTALL` statements in `arc` (2026-11-29).** Because `ENABLE_EXTENSION_LOAD=OFF` refuses `INSTALL spatial`, `arc` queries `duckdb_extensions()` for statically linked extensions and skips standalone `INSTALL <name>` and `INSTALL <name> FROM core` statements (recording each skip in the run record without editing Protocol files), rather than patching DuckDB's core statement handling or wrapping the CLI (`docs/managed-duckdb.md`).
- **Plain-text Brightfield Studio guidance in the Store build (2026-12-20).** Before tagging `0.1.10`, the Store edition dropped the clickable external download button and raw `meridian.online/brightfield` URLs from the restricted banner and edition-limit notices in favour of plain text naming Brightfield Studio (and a newer Brightfield for unknown operators), avoiding App Review guidelines 2.4.5, 2.5.2, and 3.1.1 rejection risk.
- **Deferred Protocols folder prompt and deferred enterprise IT policies.** Deferring the Protocols folder prompt until Save, New Protocol, archive/link open, or Preferences (staging raw-file opens in the container) keeps first open free of upfront permission dialogs. Additional enterprise IT controls beyond App Sandbox (network volume caps, CPU/GPU limits, MDM configuration profiles) are deferred to later work.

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
| Brightfield as the default app for CSV | Double-clicking a CSV opened it in Brightfield once it was the default, set from Finder. Accepting the in-app default-app prompt showed "The file couldn't be opened" for CSV, Parquet and DuckDB files; the next section says why. |
| Share after a run | Offered `Save rows as Excel (.xlsx)...`, `Save rows as CSV (.csv)...` and `Save a copy (.zip)...`. |

What it showed:

- **The shared-identifier fix holds on real hardware.** With the bundle identifiers split, Finder lists the two editions as two apps, as the first TestFlight run said it must.
- **A folder has no Open With in Finder.** The folder case in the hand list is covered by opening it from the window (Cmd+O) rather than from Finder.
- **The in-app default-app prompt appeared to fail.** The next section measures it: the sandbox allows it.

## Making Brightfield the default app

App Sandbox allows an app to ask to be the default. On 2026-12-22, in a clean macOS 26.6.2 VM, a small app signed ad hoc with the Store entitlements and the same app with no sandbox each called `NSWorkspace`'s `setDefaultApplication(at:toOpen:)` for CSV while another app was the default:

| Answer to macOS's confirmation | Sandboxed | Not sandboxed |
| --- | --- | --- |
| Use | Became the default, no error | Became the default, no error |
| Keep | `NSCocoaErrorDomain` 256, "The file couldn't be opened.", over `NSOSStatusErrorDomain` -128 (`userCanceledErr`) | The same |

Brightfield's own code, signed the same way over a rival app holding CSV, Parquet and DuckDB files, then became the default for all three on Use, and reported all three as kept on Keep.

So the text the 0.1.10 run showed is what macOS says when its confirmation is answered Keep, in either edition. Keep is the button macOS preselects, so pressing Enter through the prompts keeps every app as it was. That run was on macOS 26.1 with the TestFlight signature, which the VM did not repeat, so another cause there is not ruled out.

- **Brightfield reads the error beneath.** A cancelled confirmation is told from a failure by its code (`keeping_the_current_app_is_told_from_a_failure`), and macOS's text is never shown, since it names a file and there is none.
- **It says which button to press.** The first-launch question and the button's hover text say to choose Use, not Keep.
- **The banner gives the next step.** Kinds that were kept point back to the button in Preferences. Kinds macOS would not change for another reason point to Finder's Get Info, and the full error goes to stderr.
