## Product Positioning

Brightfield targets analytics **authors** — the people who build dashboards and visualisations — much like Canva/Illustrator targets graphic designers. The primary user is an explorer who declares what they want to see in a Mosaic spec and gets an interactive, GPU-accelerated rendering.

Analytics **consumers** (people who view and interact with published dashboards) are a future audience. Good architectural choices now — portable specs via Mosaic, clean separation between authoring and rendering — ensure consumer-facing delivery can be enabled later without rearchitecting.

**Platform targets:** macOS, Linux, and Windows — the egui/eframe + wgpu window stack supports all three (Metal on macOS, Vulkan on Linux/Windows); macOS is the validated target today.

**Reference projects for data expression:** RillData (real-time analytics dashboards, DuckDB-native), MotherDuck (cloud DuckDB, query visualisation UX), apple/embedding-atlas (GPU-accelerated interactive data visualisation at scale).

## Planning

Feature cards, specs, and decisions for Brightfield are tracked centrally, outside this repository — this repo holds the code, not the planning substrate.

**This repo is public, and the planning substrate is not.** Identifiers from it — decision-record refs, task ids, milestone ids, acceptance-criterion shorthand, document ids, card ids, spec AC ids — resolve nowhere for a reader here and leak the shape of private work. Don't put them in code comments, doc comments, prose, commit messages, or PR text. If a pointer carried real meaning, write the actual rationale in plain English instead.

## The gate

`cargo xtask ci` is the one list of checks. It runs the steps in order, test-one-thread and test-default side by side, stops at the first that fails, and ends with a summary naming each step, its wall time, and the steps the failure skipped. `cargo xtask ci --list` names the steps, and `cargo xtask ci --step <name>` re-runs one of them. The workflow files call the same steps by name, and the `workflow-coverage` step keeps the two lists one list.

A pull request's gate is `cargo xtask gate <pr>`, on the Mac Studio. It merges the pull request's head with `main` in a clean worktree, runs that tree's own `cargo xtask ci` in an isolated environment, and posts the verdict as the `local-gate` commit status on the head, which Forge shows beside GitHub's checks. `local-gate-pending.yml`, a Linux job on each push to a pull request, marks the head's `local-gate` pending first, so Forge shows the gate before it starts. A merge waits on a green `local-gate` and a closed roborev branch review. Start the gate as soon as the branch is pushed, without waiting for roborev, and run it again after each fix round, since a new head's `local-gate` stays pending until the gate runs on it. Two gates run on the machine at once, each in a lane of its own (`~/.cache/meridian/gate/lanes/<n>/`, with its own lock, build folder and worktrees), and a third waits for a lane, queued gates starting in the order they were queued with the nightly ahead of them; a gate is its session's one cargo build while it runs. It takes every core when no other build holds a slot, and a session's 6 otherwise. The gate leaves `brightfield-shell`'s own test targets, its end-to-end and screenshot tests, and the managed edition's tests to the nightly, so before pushing run the end-to-end tests your change touches (`cargo nextest run -p brightfield-shell --test <suite> <file>::`, with `--test-threads 1` for the `gpu` suite); `cargo xtask ci --step <name> --nightly` runs a test step over the whole suite. `docs/pull-request-gate.md` says how it works and why.

No push, pull request or schedule starts a hosted macOS job. `main`'s backstop is the Mac Studio's nightly: a LaunchAgent runs `cargo xtask nightly` at 02:30 local time, which runs the full gate on `main`'s head plus the network tests and the managed-DuckDB build, and posts the `nightly-gate` commit status (and `nightly-network`, an alarm that does not make `main` red, and `nightly-drift`, a report whose `nightly-drift` issue asks for no one). Each gate reads the newest nightly verdict first. A red one is flagged on the `main-red` Kata issue and fixed forward, with no revert, and a nightly with no verdict in 36 hours is flagged on `nightly-missing`. Install the agent with `scripts/nightly/install.sh install`, run it now with `scripts/nightly/install.sh run-now`; its log is `~/.cache/meridian/gate/logs/nightly-<sha7>-<date>.log`. `lint.yml` runs `fmt` and `comment-citations` on Linux for each pull request; the other hosted workflows (`test`, `lint-macos`, `nightly-network`, `managed-duckdb`, `brew-install-branch`, `signing-rehearsal`) run by hand with `gh workflow run <file> --ref <branch>`, and the gate prints the command for the packaging checks when a pull request touches their paths. `release` and its clean-Mac install check keep GitHub's Macs, for release tags only, and `store`, which builds and signs the Mac App Store package, runs by hand and on `store-v*` tags. `license`, `public-hygiene` and `local-gate-pending` run on pull requests.

Before each commit, run `cargo xtask ci --step fmt` and `--step clippy`, and the tests the change touches. After each commit, run `--step comment-citations`. It reads the branch's commits rather than the staged work and checks the claims in changed comments at `HEAD`, so a bad comment is caught before the branch is pushed.

Pixel baselines are drawn on the Mac Studio's Apple M5 Max, which holds every snapshot to `kittest.toml`'s floor. The hosted runner's paravirtual GPU is allowed the per-test failed-pixel counts its runs measured (`crates/brightfield-shell/tests/support/gpu_jitter.rs`). Never redraw a baseline from a hosted run's output.

A full run needs the pinned toolchain, `cargo-deny`, `cargo-nextest`, `python3` and the pinned DuckDB CLI in `target/duckdb-cli`. A step missing one of them stops and says what to install or where to put it. The gate tests Brightfield's own Protocols only. The nightly also reports which Protocols on open-analytics' `main` the pinned arc refuses (`cargo xtask ci --step sibling-manifests`, with a clone of `open-analytics` beside this checkout), on its own status and outside the gate's verdict, since a check against another repository's `main` never blocks a merge.

Keep private planning identifiers out of code, commit messages, pull request text and branch names; no CI step scans for them.

## Implementation pitfalls

Check these recurring Brightfield failure modes before committing:

- **UI availability, visibility, and target alignment:** Derive command availability, shortcut routing, hit-test controls, and disabled state from the same visibility and target predicates used to render the UI. Never act on a hidden widget or a mismatched cursor column, and never wrap a clickable dimmed control in a disabled UI container (`add_enabled_ui(false)`).
- **State lifecycle, cache keys, and frame resets:** When adding window state, caches, or per-frame UI records, clear or invalidate them on every transition (document swaps such as `documents_changed`, session rebuilds, async worker updates, and top-of-frame `draw` resets). Include every output-affecting input (`path`, `mtime`, `len`, parameter-interpolated SQL) in cache and job keys, and ensure repaint loops do not immediately clear transient refusal notices.
- **Bounded layouts at narrow viewports:** Bound dynamic lists and collapsible sections with an explicit scroll height budget, constrain right-aligned header notes against adjacent controls, never register off-screen hit or anchor rects for clipped controls, and verify default rail widths preserve row state cues.
- **Non-vacuous tests and deferred nightly suites:** Make sure every new test exercises the code path under test and can fail on regression, and make sure verification scripts fail (never exit 0 or print PASS) when a core check cannot run. When changing drawn test-hook records (such as `spine_drawn`), command registries, or palette/menu scopes, grep and run the `brightfield-shell` end-to-end and sweep tests that the fast PR gate defers to nightly.
- **Doc-comment attachment (`///`):** Never insert a new constant, helper, or other item between a `///` doc block and its target item (`comment-citations` checks this on diffs), and verify that any test cited by a comment actually asserts the claimed invariant.
- **Packaging and build-script cold-build hygiene:** Honour `CARGO_TARGET_DIR` instead of hardcoding `target/`, handle cold builds and uncompacted tool databases (such as `vcpkg/updates/`), keep cache/stamp input lists in sync with policy files (such as `deny.toml`), avoid uncached network downloads in gated runs, and pin vendored path-dependency notices to their repository commit.

## Docs

`docs/chrome.md` says what the window's chrome is for, its regions as they stand (the title band, the ribbon's row, the navigator rail, the canvas's pane header and split, the inspector, the console and the status band), the five things that would make it a failure, and the rulings behind it; read it before adding, moving or removing a region, changing what a band or rail carries, or adding a command's key.

`docs/operation-forms.md` says how arc's operations are started, made, previewed, kept and saved in the window, what each needs and why; read it before changing an operation, its slot or key, the shared preview and keep path, or adding one.

`docs/palette-search.md` says how the palette finds an operation by its title, long name or another tool's word, where those words come from, its six ranking tiers, what a row's detail reads, its frecency and history file, and the rulings behind them; read it before changing the palette's matching or ranking, a row's detail, its history, or how the window names an operation.

`docs/ribbon.md` says what the ribbon's tabs list, how a command reads against the window, and how a greyed command or its refused key says why; read it before changing the ribbon or a Global key handler's refusal.

`docs/inspector.md` says what the right rail's Inspector tab's sections are and when each opens, how an operator step's values are drawn in the Step section and why arc works them out, the rail's key, and what a table's checks and measures show and which earlier run a measure is compared with; read it before changing what the Inspector tab draws, which section opens when, how a step's values are asked for or drawn, or how a run's checks and measures are shown.

`docs/open-places.md` says what a place above the spine is, when one is added or closed, and its keys; read it before changing the navigator's place list.

`docs/charts-and-dashboards.md` says what a chart and a dashboard node are, the `charts/` and `dashboards/` folders, what Chart and New chart do over a table or view, the preview run and sample, the suggestion four-square, drafts, their Save and leave question, Rename chart, and why the shelf loads a changed column's page on a worker; read it before changing any of these.

`docs/chart-checks.md` says how the shelf restricts scale choices on zero-baseline value axes, what the two composition-time chart quality checks test (`ZeroBaseline` and `RedGreenPalette`), which defaults are exempt, and how live check banners refresh without re-raising dismissed advisories; read it before changing `zero_baseline_channel_for`, the scale picker's bar restriction, `CheckRule`, or check banner behaviour.

`docs/map-regions.md` says how a plot's dense regions are found, named, drawn and selected, and why; read it before changing the region pipeline, its thresholds, its naming rules or the regions switch.

`docs/column-explorer.md` says what the right rail's two tabs (Columns and Inspector) are and when each is shown, what the Columns tab describes and why it follows the grid's header band, its closed rows and open cards, filtering, sorting and examples, where its figures come from, how a card's `log` and `symlog` bins are read on a worker, the column views it replaced and the rulings behind it; read it before changing which tab the rail shows, what the Columns tab draws or reads, a card's scale or its re-binning, or adding a column view elsewhere in the window.

`docs/grid-columns.md` says what the grid draws (its rows under the column header band), the Stored values view, how a scroll reads its rows ahead, the header band's range row, its valid share and FineType glyph rules, the band under a `where` and over typed SQL, the ran-step and unrun-step table paths, keeping a brush as a filter, and the design rulings behind them; read it before changing the grid pane, what Stored values shows, the header band's range, valid share or type glyph, how the grid reads its rows as it scrolls, or Keep as filter.

`docs/column-formats.md` says how a column's FineType type chooses the number and date format its tiles, the grid and the tooltip print it in, the column record kept on `datapackage.json` fields and what it holds, and the inspector's format drop-down that sets a column's preferred format; read it before changing the representation rule, the column record, or that drop-down.

`docs/maps.md` says where the bundled country boundaries come from, how the point-map backdrop works, how a choropleth is offered and picked in the four-square, joins, lowers, crossfilters and reports unmatched rows, and how `log` and `quantile` colour scales draw; read it before changing `boundaries.rs`, the point-map backdrop, the choropleth's cell or pick, keyed `geo` lowering, choropleth interaction or colour scales.

`docs/opening-a-protocol.md` says what opening a saved Protocol reads, why a small file is copied into each session first, which part of the open runs on a worker, what the window does while it runs, what it says when a file opens the Protocol whose folder it sits in, and how a Protocol whose step file the system refuses still opens; read it before changing `open_protocol_path`, the worker open, how a saved chart's session is loaded, that banner, or an own-files Protocol's open failure.

`docs/hand-written-protocols.md` says how a Protocol Brightfield did not make opens through arc's reading of it, what each step must satisfy and the mark it carries otherwise, creating an asset versus changing it, what the window refuses, and how a trusted one holds a table and takes new steps through arc; read it before changing which Protocols open, the route through arc's reading, a mark or its words, or how such a Protocol is edited.

`docs/telemetry.md` says how opt-in usage telemetry works, its consent and managed-preference rules, its transparency log and offline queue, the complete allowlisted event and property schema, and the Brightfield User-Agent; read it before adding, renaming or removing a telemetry event or changing consent or delivery behaviour.

`docs/downloaded-assets.md` says how a Run waits for the downloaded asset packs its steps read, when the Download confirmation sheet asks and when a pack downloads without asking, the title band's download progress and Cancel, and the calm inline banner at the top of the canvas over a Protocol opened without a large pack it needs; read it before changing how a run starts, the preflight or download path, or the banner, sheet or progress.

`docs/secrets.md` says how the window names missing secrets on open without reading the Keychain, how Run asks for the secrets of the steps that would run on Secrets for this run (bind saved, save new, use once, grouped credential sets), why previews defer on secret-bearing steps, how a form's secret picker writes names and records bindings, and the rulings behind them; read it before changing the secrets banner, the Run secret gate, preview deferral, or the pickers.

`docs/share.md` says what Share hands over for each node, when a Protocol may travel and why; read it before changing Share, the Protocol archive Share writes, or a door link.

`docs/bound-reports.md` says how bound Markdown reports work (frontmatter, inline value/table/chart bindings, `check:` guards, render-time provenance, offline Typst PDF export, the read-only Report node and worker preview, Publish tab export, and pre-Trust Share packaging) and the design rulings behind them; read it before changing bound-report integration, `brightfield-report`, `export-pdf`, `report_view`, or report packaging in `share_protocol`.

`docs/source-layout.md` says how a source file over 5,000 lines is split into child modules by pure moves and how a move is checked, the rules for a parameter struct in place of a long argument list, and what each module under `crates/brightfield-shell/src/{window,protocol,app,pipeline,shelf,column_explorer}/`, `crates/brightfield-render/src/{mark,scale}/`, `crates/brightfield-engine/src/`, and `crates/brightfield-spec/src/{layout,parse}/` holds; read it before splitting a source file, adding or moving code in those module families, or adding a function with many arguments.

`docs/shell-tests.md` says how `brightfield-shell`'s end-to-end tests build as three suites (`shell`, `gpu`, `managed`) and why, how to run one file's tests, where a new test file is declared, and what the files share; read it before adding or moving a test file in `crates/brightfield-shell/tests/`, changing a suite's root or the manifest's test targets, or changing how the gate's test steps name them.
