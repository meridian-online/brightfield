# Opt-In PostHog Usage Telemetry Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add explicit opt-in PostHog usage telemetry, a non-blocking front-door card and Preferences setting, a macOS managed preference override, a plain-text transparency log, Brightfield User-Agent identification on HTTP and DuckDB requests, `docs/telemetry.md`, updated release notes, and a live PostHog verification script.

**Architecture:** `brightfield-shell` owns a self-contained `telemetry` module (typed allowlisted events, consent and install-ID persistence in `preferences.json`, crash sentinel, 1 MiB bounded `telemetry.log`, 500-event atomic disk outbox, and a background delivery worker calling `posthog::Client::capture_batch_immediate` with `disable_geoip(true)`, `is_server(false)`, and a `before_send` hook). UI surfaces live in `telemetry/ui.rs` (front-door card) and `preferences.rs` (Usage section), attached to `MeridianApp` via `.with_telemetry(...)` so existing unrelated UI baselines stay untouched while dedicated tests exercise every state against a local capture server.

**Tech Stack:** Rust 1.95.0, `posthog` 1.9.1 (`default-features = false, features = ["tls"]`), `uuid` 1, `objc2-foundation` (`NSLocale`, `NSUserDefaults`), `egui` 0.35 / `eframe` 0.35, `ureq` 2, `duckdb` 1.20000.0, Python 3 stdlib (`scripts/check-telemetry.py`).

**Spec:** `docs/superpowers/specs/2026-12-01-opt-in-posthog-telemetry-design.md`

## Global Constraints

- Explicit opt-in only: Brightfield starts with capture off in both editions (`full` and `store`/`managed`), keeps no usage record before **Send usage**, and `scripts/verify-airgapped.sh` keeps passing.
- Only packaged release builds (`scripts/package.sh`, `scripts/package-store.sh`) carry `BRIGHTFIELD_POSTHOG_KEY`; development and CI builds carry no key and send nothing unless tests inject a local capture server.
- No private planning identifiers anywhere in code, comments, docs, commits, branch names, or PR text.
- `crates/brightfield-shell` enforces `unsafe_code = "deny"`; only macOS Objective-C interop modules allow `unsafe` if required (prefer safe `objc2-foundation` calls where available).
- Every event carries `app: "brightfield"`, `app_version`, `edition` (`"store"` or `"full"`), `arch`, optional 2-letter `region`, `$geoip_disable: true`, `$os`, `$os_version` (major version only), `$lib`, `$lib_version`, wire option `process_person_profile: false`, exact occurrence `timestamp`, per-event `uuid`, and random UUID v4 `distinct_id`.
- Never send file names, file paths, column names, cell values, SQL text, Protocol names or contents, step/model names, raw error messages, backtraces, email addresses, hardware IDs, or location beyond the Mac's region setting.
- Before every commit run `cargo xtask ci --step fmt`, `cargo xtask ci --step clippy`, and touched tests; after every commit run `cargo xtask ci --step comment-citations`.

## Review Focus

1. **Corrupt state resilience:** Corrupt `preferences.json` or corrupt files in `<config_dir>/telemetry/queue/` never panic or block launch; consent defaults safely to undecided/off and unreadable queue records are dropped quietly (pinned in Task 2).
2. **Held-key burst cap:** Repeated `command_refused` events for the same `(command_id, context)` within 1 second collapse to one event while distinct commands still record immediately (pinned in Task 3).
3. **Opt-out ordering and cleanup:** Turning sending off while offline events are queued stops the worker cleanly, deletes the queue dir, install ID, and crash sentinel, and writes the opt-out line strictly after every event that reached the capture server (pinned in Task 3).
4. **Zero private-data leakage:** Opening a Protocol and data file with distinctive sentinel path, filename, column names, and cell values and running all instrumented actions leaks zero sentinel substrings into captured HTTP bodies or `telemetry.log` (pinned in Task 5).
5. **Managed preference precedence:** When `DisableTelemetry` is forced on (`ManagedOff`), even a pre-existing `telemetry_consent = "enabled"` in `preferences.json` stays off, hides the front-door card, disables Preferences controls, and sends zero HTTP requests (pinned in Tasks 3 and 4).

---

### Task 1: Dependencies, User-Agent helper, and HTTP/DuckDB wiring

**Files:**
- Modify: `crates/brightfield-shell/Cargo.toml`
- Create: `crates/brightfield-shell/src/user_agent.rs`
- Modify: `crates/brightfield-shell/src/lib.rs`
- Modify: `crates/brightfield-shell/src/remote.rs`
- Modify: `crates/brightfield-shell/src/protocol_archive.rs`
- Modify: `crates/brightfield-engine/src/lib.rs`
- Modify: `crates/brightfield-engine/src/sources.rs`
- Modify: `crates/brightfield-shell/src/node_preview.rs`

**Interfaces:**
- Produces: `brightfield_shell::user_agent::brightfield_user_agent() -> String` returning `"brightfield/<version> (<os>-<arch>)"` (e.g. `"brightfield/0.1.9 (macos-aarch64)"`).
- Produces: `brightfield_engine::configure_user_agent(conn: &duckdb::Connection, user_agent: &str)` (and `LoadOptions::with_user_agent` / default application in `EngineSession::load_with_options`, `sources::Probe::new`, and `node_preview.rs`).

- [ ] **Step 1: Add crate dependencies to `crates/brightfield-shell/Cargo.toml`**
  Add `posthog = { version = "1.9", default-features = false, features = ["tls"] }`, `uuid = { version = "1", features = ["v4", "v7"] }`, and add `"NSLocale"` and `"NSUserDefaults"` to `[target.'cfg(target_os = "macos")'.dependencies].objc2-foundation.features`. Verify `cargo deny check licenses` and `cargo deny check advisories` pass cleanly.
- [ ] **Step 2: Write unit tests for `brightfield_user_agent()` and DuckDB `custom_user_agent`**
  Assert `brightfield_user_agent()` equals `format!("brightfield/{} ({}-{})", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH)` with no identifiers, and assert that `configure_user_agent` sets DuckDB's `SELECT current_setting('custom_user_agent')` to the supplied value (including safe escaping).
- [ ] **Step 3: Implement `user_agent.rs` and wire into `remote.rs`, `protocol_archive.rs`, `brightfield-engine`, and `node_preview.rs`**
  Wire `.user_agent(&crate::user_agent::brightfield_user_agent())` on both `ureq::AgentBuilder` sites and `custom_user_agent` on all three network-capable DuckDB connection sites (`EngineSession::load_with_options`, `sources::Probe::new`, `node_preview.rs`). Add a local TCP test in `remote.rs` verifying the `User-Agent` header sent by `ureq` matches `brightfield_user_agent()`.
- [ ] **Step 4: Run checks and commit**
  Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo xtask ci --step deny-licenses && cargo xtask ci --step deny-advisories && cargo test -p brightfield-engine user_agent && cargo test -p brightfield-shell --lib user_agent`
  Expected: PASS. Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 2: Platform reader, typed events, consent state, transparency log, and disk outbox

**Files:**
- Create: `crates/brightfield-shell/src/mac_prefs.rs`
- Create: `crates/brightfield-shell/src/telemetry/events.rs`
- Create: `crates/brightfield-shell/src/telemetry/state.rs`
- Create: `crates/brightfield-shell/src/telemetry/log.rs`
- Create: `crates/brightfield-shell/src/telemetry/queue.rs`
- Create: `crates/brightfield-shell/src/telemetry/mod.rs` (initial exports for Task 2 modules)
- Modify: `crates/brightfield-shell/src/lib.rs`

**Interfaces:**
- Produces:
  - `mac_prefs::managed_telemetry_disabled() -> bool`
  - `mac_prefs::system_region() -> Option<String>`
  - `telemetry::events::{UsageEvent, FileFormat, OpenHow, SizeBand, FileOpenFailureKind, ProtocolRunOutcome, ProtocolRunFailureKind, StageName, ALL_EVENT_NAMES}`
  - `telemetry::state::{ConsentChoice, PersistedTelemetry, load_state, save_state, clear_install_id_and_disable, read_and_clear_crash_sentinel, write_crash_sentinel, remove_crash_sentinel}`
  - `telemetry::log::{TransparencyLog, LOG_HEADER}` (`append_event_json`, `append_opt_out`, `path`, `exists`, 1 MiB compaction keeping header + newest half)
  - `telemetry::queue::{DiskQueue, QueuedEvent}` (`open`, `push` with 500-event cap, `peek_batch`, `remove`, `clear_all`)

- [ ] **Step 1: Write unit tests for `mac_prefs`, `events`, `state`, `log`, and `queue`**
  Include Review Focus #1 tests: corrupt `preferences.json` returns `ConsentChoice::Undecided` with no install ID; corrupt JSON file in `queue/` is skipped/deleted without panicking; `SizeBand::from_bytes` covers all 6 bands; `FileFormat::from_path` covers all formats; `TransparencyLog` enforces the `# sent or waiting to send` header, appends valid JSON lines, compacts above 1 MiB keeping the header, and appends the opt-out timestamp line; `DiskQueue` enforces FIFO ordering, atomic writes, 500-event cap eviction, and `clear_all` removal.
- [ ] **Step 2: Implement `mac_prefs.rs` and `telemetry/{events,state,log,queue}.rs`**
  Keep `mac_prefs.rs` free of `unsafe` if `objc2-foundation` safe APIs suffice (`NSUserDefaults::standardUserDefaults`, `NSLocale::currentLocale`), or explicitly scoped and documented if needed. Parse `LC_ALL`/`LC_CTYPE`/`LANG` fallback for region. Extract open-lake dataset slug strictly from `https://openlake.meridian.online/<slug>` paths (dropping `.parquet`/extension, rejecting non-openlake hosts).
- [ ] **Step 3: Run tests and commit**
  Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-shell --lib telemetry && cargo test -p brightfield-shell --lib mac_prefs`
  Expected: PASS. Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 3: PostHog sender worker and `Telemetry` controller

**Files:**
- Create: `crates/brightfield-shell/src/telemetry/sender.rs`
- Modify: `crates/brightfield-shell/src/telemetry/mod.rs`
- Create: `crates/brightfield-shell/tests/telemetry_delivery.rs`

**Interfaces:**
- Consumes: Task 2 (`events`, `state`, `log`, `queue`, `mac_prefs`).
- Produces:
  - `telemetry::Telemetry` (cloneable `Arc`-backed handle):
    - `Telemetry::disabled_for_tests() -> Self`
    - `Telemetry::open(config: TelemetryConfig) -> Self`
    - `Telemetry::for_app_launch() -> Self`
    - `Telemetry::consent_state(&self) -> ConsentState` (`Undecided | Enabled | Disabled | ManagedOff`)
    - `Telemetry::shows_front_door_card(&self) -> bool`
    - `Telemetry::start_after_first_frame(&self)`
    - `Telemetry::opt_in(&self)`
    - `Telemetry::decline(&self)`
    - `Telemetry::opt_out(&self)`
    - `Telemetry::record(&self, event: UsageEvent)`
    - `Telemetry::record_command_refused(&self, command_id: &'static str, stage: Option<StageName>, context: &'static str)` (1-second burst cap)
    - `Telemetry::log_path(&self) -> PathBuf`
    - `Telemetry::has_log(&self) -> bool`
    - `Telemetry::flush_for_tests(&self)`
    - `Telemetry::shutdown(&self)`

- [ ] **Step 1: Write integration tests in `crates/brightfield-shell/tests/telemetry_delivery.rs` against a local TCP capture server**
  Test all required contracts from the spec and Review Focus #2, #3, #5:
  1. Undecided or declined sends zero HTTP requests and writes no log or queue.
  2. Opting in creates one random UUID v4 install ID, sends `POST /i/v1/analytics/events` carrying `$geoip_disable: true`, `options.process_person_profile: false`, `$os_version` trimmed to major version, `$lib`, `$lib_version` (no `$lib_version__major/minor/patch`), `app: "brightfield"`, `app_version`, `edition`, `arch`, `distinct_id` identical across events and across relaunches.
  3. Request bodies received by the local server match `telemetry.log` line-for-line (same `event`, `uuid`, `distinct_id`, `timestamp`, `options`, `properties`).
  4. Property keys of every captured event are a subset of the documented allowlist.
  5. Offline persistence: when the capture server is unreachable, events stay in `queue/` across `shutdown()` and relaunch, and deliver once the server comes up on the next launch with the original occurrence timestamp.
  6. Opt-out cleanup (Review Focus #3): turning sending off deletes `queue/`, install ID, and crash sentinel, writes `# sending turned off at ...` strictly after every event the server received, and opting in again generates a different install ID.
  7. Managed preference (`ManagedOff`, Review Focus #5): overrides even a saved `telemetry_consent = "enabled"` in `preferences.json`, hides card, sends zero requests.
  8. Burst cap (Review Focus #2): 5 rapid `command_refused` calls for the same `(command_id, context)` emit 1 event, while a different `command_id` emits immediately.
  9. Crash detection: leaving `session-active.json` from `"0.1.8"` and launching with consent enabled emits `last_session_crashed { previous_version: "0.1.8" }`; clean `shutdown()` removes the sentinel so the next launch does not emit it.
  10. Dev/unkeyed build (`api_key: None`) sends zero network requests even if consent is enabled.
- [ ] **Step 2: Implement `telemetry/sender.rs` and `telemetry/mod.rs`**
  Use `posthog::ClientOptionsBuilder` (`disable_geoip(true)`, `is_server(false)`, `max_capture_attempts(1)`, `before_send` trimming `$os_version` to major version, stripping `$lib_version__major/minor/patch`, and logging each new `uuid` to `TransparencyLog` before HTTP POST). Background worker thread wakes on enqueue/flush/backoff/shutdown, sends batches with `capture_batch_immediate`, removes delivered keys on `Ok(summary)` when `summary.all_persisted()` (or per-event non-retryable verdict), and retries transient failures with capped exponential backoff.
- [ ] **Step 3: Run tests and commit**
  Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-shell --test telemetry_delivery`
  Expected: PASS. Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 4: Front-door opt-in card and Preferences Usage section

**Files:**
- Create: `crates/brightfield-shell/src/telemetry/ui.rs`
- Modify: `crates/brightfield-shell/src/telemetry/mod.rs`
- Modify: `crates/brightfield-shell/src/preferences.rs`
- Modify: `crates/brightfield-shell/src/window.rs`
- Modify: `crates/brightfield-shell/src/main.rs`
- Create: `crates/brightfield-shell/tests/telemetry_ui.rs`

**Interfaces:**
- Consumes: Task 3 (`Telemetry`, `ConsentState`).
- Produces:
  - `telemetry::ui::{TelemetryCardAction, front_door_card, DOCS_URL}`
  - `preferences::TelemetryPreferenceState`, `preferences::PreferencesAction::{EnableTelemetry, DisableTelemetry, OpenTelemetryDocs, OpenTelemetryLog}`
  - `MeridianApp::with_telemetry(mut self, telemetry: crate::telemetry::Telemetry) -> Self`
  - `MeridianApp::shutdown_telemetry(&mut self)` (called from `BrightfieldApp::on_exit` in `main.rs`)

- [ ] **Step 1: Write UI interaction and render tests in `crates/brightfield-shell/tests/telemetry_ui.rs`**
  Test:
  1. Front door renders the `Help shape Brightfield` card when `ConsentState::Undecided`, with equal-weight `Send usage` and `Don't send` buttons (asserting equal button sizes and unfilled styles) and `See what's sent ›`, while `Open…` and Datasets remain interactive without dismissing the card.
  2. Clicking `Don't send` closes the card permanently; clicking `Send usage` enables capture and closes the card.
  3. Under `ManagedOff`, the front-door card does not render, and Preferences displays `Off (managed by your organisation)` with controls disabled.
  4. In Preferences (`⌘,`), toggling `Send usage` / `Don't send` updates consent state and enables `Open usage log` once a log exists.
  5. Capture light and dark PNG renders of the front-door card and Preferences sheet into `target/telemetry-renders/` (for PR visual inspection) and verify non-empty renders without breaking existing `front_door` / `door_tree` baselines.
- [ ] **Step 2: Implement `telemetry/ui.rs`, update `preferences.rs`, `window.rs`, and `main.rs`**
  Start telemetry worker on the first rendered frame (`start_after_first_frame`), emit `app_launched` (and `last_session_crashed` if sentinel was found) only once after first frame when enabled, and call `shutdown_telemetry()` in `BrightfieldApp::on_exit`. Wire `See what's sent ›` and `Open usage log` via OS open (`open` on macOS, `xdg-open` on Linux) when `allowing_dialogs` is enabled.
- [ ] **Step 3: Run tests and commit**
  Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-shell --test telemetry_ui && cargo test -p brightfield-shell --test front_door front_door_light_surface`
  Expected: PASS. Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 5: Wire all 12 usage events in `MeridianApp` and verify zero private-data leakage

**Files:**
- Modify: `crates/brightfield-shell/src/window.rs`
- Modify: `crates/brightfield-shell/src/window/operation_host.rs`
- Modify: `crates/brightfield-shell/src/run.rs` (helper `has_run_on_earlier_day(dir, current_run_path) -> bool`)
- Create: `crates/brightfield-shell/tests/telemetry_events.rs`

**Interfaces:**
- Consumes: Task 3 (`Telemetry::record`, `Telemetry::record_command_refused`) and Task 2 (`UsageEvent`).
- Produces: `run::has_run_on_earlier_day(dir: &Path, current_record: Option<&Path>) -> bool` and full event emission across all 12 event points in `MeridianApp`.

- [ ] **Step 1: Write unit test for `run::has_run_on_earlier_day` and end-to-end tests in `crates/brightfield-shell/tests/telemetry_events.rs`**
  Test:
  1. `has_run_on_earlier_day` returns `false` on a first run and on multiple runs on the same UTC day, and `true` when an earlier whole-run record carries a prior UTC date (ignoring preview runs).
  2. With consent undecided or declined, opening a file, switching stages, drawing a chart, and running a Protocol sends zero requests to a local capture server.
  3. With consent enabled, opening a local Protocol and CSV whose folder name, file name, column name, and cell values contain distinctive sentinel strings (`SECRET_FOLDER_X9`, `secret_file_q7.csv`, `SECRET_COL_Z4`, `SECRET_VAL_K2`), switching stages, drawing a chart, abandoning an operation form, triggering a refused command, exporting a chart picture, opening an open-lake source, and running a Protocol emits the expected events AND zero captured HTTP bodies or `telemetry.log` lines contain any sentinel string (Review Focus #4).
- [ ] **Step 2: Wire all 12 events at their convergence points**
  - `app_launched` and `last_session_crashed`: first frame after startup when enabled (Task 4).
  - `file_opened`: `adopt_opened_file`, `adopt_one_source`, `open_model_pane`, `open_protocol_path` (carrying `OpenHow`, `FileFormat`, `SizeBand`).
  - `file_open_failed`: `say_open_failed`, `say_not_opened`, `open_protocol_path` error, `begin_link` error (classifying `FileFormat` and `FileOpenFailureKind`).
  - `start_taken`: `open_start` (with `start_id`).
  - `stage_opened`: `perform_ribbon_verb` when active stage changes.
  - `chart_made`: once per chart panel on first chart drawn (with `primary_mark().wire_name()`).
  - `protocol_run`: `land_run` (with `outcome`, optional `failing_operator`, optional `failure_kind`, `reads_remote`, `reads_open_lake`, `rerun`).
  - `command_refused`: `refuse_key`, `take_menu_verbs` (`Availability::Missing`), `start_operation` refusal (burst-capped).
  - `operation_form_abandoned`: `drop_making` on abandon paths only (Esc, Cancel, navigated off grid, superseded by another operation — never on apply).
  - `lake_dataset_opened`: when opening a remote start, `brightfield://` link, or spec/Protocol reading `openlake.meridian.online/<slug>`.
  - `chart_exported`: `save_picture` on successful export.
- [ ] **Step 3: Run tests and commit**
  Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-shell --test telemetry_events`
  Expected: PASS. Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 6: Release-build key injection, release notes, `docs/telemetry.md`, and `scripts/check-telemetry.py`

**Files:**
- Create: `docs/telemetry.md`
- Create: `scripts/check-telemetry.py`
- Create: `scripts/test_check_telemetry.py`
- Modify: `scripts/package.sh`
- Modify: `scripts/package-store.sh`
- Modify: `.github/workflows/release.yml`
- Modify: `CLAUDE.md` (one line pointing to `docs/telemetry.md` under Docs)

**Interfaces:**
- Produces:
  - `docs/telemetry.md`: complete public reference of consent, install ID, managed preference (`DisableTelemetry`), transparency log, every common property, every event and enum value, what is never sent, User-Agent, and air-gapped verification.
  - `scripts/check-telemetry.py`: `lint` (verifies `docs/telemetry.md` lists every event in `ALL_EVENT_NAMES` and every documented common property) and `check [--since <RFC3339>] [--install-id <id>]` (queries EU PostHog via `posthog-cli exp query run` for each event with `properties.app = 'brightfield'`, printing arrival times and exiting 1 if missing, 2 if PostHog cannot be queried).

- [ ] **Step 1: Write `docs/telemetry.md`, `scripts/check-telemetry.py`, and `scripts/test_check_telemetry.py`**
  Ensure `scripts/test_check_telemetry.py` tests `lint` (passing on real repo files and failing when an event is removed from a temp copy of `docs/telemetry.md`) and `check` (mocking `posthog-cli` output for all-present, missing-event exit 1, and CLI-error exit 2).
- [ ] **Step 2: Update `scripts/package.sh`, `scripts/package-store.sh`, and `.github/workflows/release.yml`**
  - Pass `BRIGHTFIELD_POSTHOG_KEY="${BRIGHTFIELD_POSTHOG_KEY:-phc_swREHYiKLy4e5wDiXeVmNQZ6ZGCjbYXf2FrGxxCSm5iZ}"` to `cargo build --release` in `scripts/package.sh` and `scripts/package-store.sh`.
  - Update `.github/workflows/release.yml` line 469 and `### What it reports` (keeping prose paragraphs on single physical lines per GFM rule!) and `scripts/package.sh`'s `README.txt` to state: nothing is sent unless you turn on usage sending, what is sent and never sent, link to `docs/telemetry.md`, and that `scripts/verify-airgapped.sh` still proves the app starts, renders, and opens a local Protocol with no network.
  - Add one pointer line to `CLAUDE.md` under `## Docs` for `docs/telemetry.md`.
- [ ] **Step 3: Run verification checks and commit**
  Run: `python3 -m unittest scripts/test_check_telemetry.py && python3 scripts/check-telemetry.py lint && cargo xtask ci --step check-release && cargo xtask ci --step workflow-coverage && cargo xtask ci --step package-artifact-staging-selftest`
  Expected: PASS. Commit and run `cargo xtask ci --step comment-citations`.
