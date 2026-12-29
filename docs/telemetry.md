# Usage telemetry in Brightfield

Brightfield runs locally on your Mac and starts with usage sending off in both the direct download and Mac App Store editions. Nothing is sent, no install ID is created, and no usage log is written unless you explicitly choose **Send usage**.

## Consent and controls

When you open Brightfield for the first time, a non-blocking card appears on the front door beside the Welcome and Start controls (or beneath Start on narrow windows) offering two equal-weight buttons: **Send usage** and **Don't send**, along with **See what's sent ›** (which opens this document). Cold launch itself has zero modals and zero folder-grant sheets in both editions; if a folder-grant sheet or default-app modal is active, the card waits until it finishes so onboarding prompts never stack, and once shown it never blocks opening a file, taking a start, or opening a Protocol.

- **Choosing Send usage** creates a random UUID v4 install ID stored in `<config_dir>/preferences.json` (`telemetry_consent: "enabled"`, `telemetry_install_id: "<uuid>"`), records a session sentinel, and starts the background sender after the first window frame renders.
- **Choosing Don't send** persists `telemetry_consent: "disabled"`, hides the card permanently, and sends nothing.
- **Ignoring the card** keeps `telemetry_consent: "undecided"`. No events are recorded, queued, or sent while undecided.
- **Preferences (`⌘,`)** includes a **Usage** section where you can switch between **Send usage** and **Don't send** at any time, open this document, or open the local usage log (`telemetry.log`) once it exists.

### Turning sending off

Choosing **Don't send** in Preferences stops the background sender without blocking the interface, deletes all unsent queued events in `<config_dir>/telemetry/queue/`, removes the active session sentinel, deletes `telemetry_install_id` from `preferences.json`, and appends a timestamped note (`# sending turned off at <UTC timestamp>; any unsent events were deleted`) to `telemetry.log`.

Turning sending back on later generates a fresh random UUID v4 install ID that is not linked to the previous one.

Because events are sent without person profiles using a write-only capture key, turning sending off stops all future collection and deletes unsent local events, but cannot retroactively delete anonymous events already received by PostHog.

### Enterprise managed preference

Organisations managing Macs with MDM can force usage sending off using the macOS managed preference key `DisableTelemetry` (boolean `true`) on Brightfield's app domain. Brightfield checks `NSUserDefaults.standardUserDefaults().objectIsForcedForKey("DisableTelemetry")` and `boolForKey("DisableTelemetry")`. When forced off, usage capture never starts, the front-door card is hidden, and Preferences shows **Managed by your organisation: usage sending is kept off.** with the toggle controls disabled.

## Transparency log and offline queue

Brightfield stores all telemetry files inside its settings folder (`~/Library/Application Support/Brightfield/telemetry/` for the direct download, or inside the app sandbox container `~/Library/Containers/online.meridian.brightfield/Data/Library/Application Support/Brightfield/telemetry/` for the Mac App Store edition):

- **`telemetry.log`** is a plain-text log headed `# sent or waiting to send`, containing one JSON line per recorded event with the exact fields sent over the wire. The file is capped at 1 MiB (retaining the header and the newest ~512 KiB on compaction).
- **`queue/`** holds unsent events as atomic JSON files named with UUID v7 timestamps (`0700` directory and `0600` file permissions on Unix), capped at 500 events with oldest-first eviction. Events recorded offline survive quitting and relaunching Brightfield and drain once the network is reachable. A non-blocking cross-process file lock coordinates draining across multiple open windows.
- **`sessions/`** holds per-window lock-backed sentinel files while usage sending is enabled (`<uuid_v7>.json`). A clean exit deletes the window's file; if a previous window crashed, its unlocked sentinel is detected on the next launch and emits `last_session_crashed`.

## Endpoint, wire format, and build key

- **Destination:** Meridian's EU PostHog project at `https://eu.i.posthog.com` (`/i/v1/analytics/events` via PostHog's Capture V1 API).
- **No person profiles and no GeoIP:** Every event sets `options.process_person_profile: false` and `$geoip_disable: true`.
- **Release builds only:** The compile-time PostHog project capture key (`BRIGHTFIELD_POSTHOG_KEY`) is injected only in release tag builds (`.github/workflows/release.yml` on `v*` tags and `.github/workflows/store.yml` on `store-v*` tags). Development builds, pull-request builds, and local rehearsal packages compile without a key and never transmit events.
- **No startup impact and quiet failures:** The background sender starts only after the first window frame draws. Network failures leave events in the local queue and never interrupt the explorer with dialogs or banners.

## Common properties on every event

Every event carries top-level `event`, `uuid` (UUID v7), `distinct_id` (the random UUID v4 install ID), and `timestamp` (UTC RFC 3339 when the action happened), plus `options.process_person_profile: false` and these properties:

| Property | Value |
|---|---|
| `app` | Always `"brightfield"`. |
| `app_version` | Brightfield crate version (for example `"0.1.9"`). |
| `edition` | `"store"` for the Mac App Store managed edition, `"full"` for the direct download edition. |
| `arch` | Target CPU architecture (for example `"aarch64"` or `"x86_64"`). |
| `region` | Two-letter ISO region code from macOS locale settings (`NSLocale.currentLocale`, with `LC_ALL`/`LC_CTYPE`/`LANG` fallback), omitted if unavailable. Never derived from IP address. |
| `$geoip_disable` | Always `true`. |
| `$os` | Operating system name (for example `"Mac OS"`). |
| `$os_version` | Major OS version only (for example `"15"`, read from `NSProcessInfo` on macOS). |
| `$lib` | Telemetry sender name (`"brightfield"`). |
| `$lib_version` | Brightfield crate version string (for example `"0.1.10"`). |

## Shipped events

Brightfield ships 13 typed, allowlisted events. Every event name and property value comes from a closed Rust enum or Meridian-published catalogue identifier.

| Event | When it fires | Properties |
|---|---|---|
| `app_launched` | Once per session when Brightfield starts with usage sending enabled. | None |
| `file_opened` | When a local or remote file opens successfully. | `format` (`csv`, `tsv`, `parquet`, `json`, `ndjson`, `xlsx`, `duckdb`, `sqlite`, `yaml`, `zip`, `other`), `how` (`picker`, `drop`, `finder`, `cli`, `recent`), `size_band` (`<1mb`, `1mb-10mb`, `10mb-100mb`, `100mb-1gb`, `>=1gb`, `unknown`) |
| `start_taken` | When the explorer opens one of Brightfield's bundled starts. | `start_id` (published start catalogue ID) |
| `stage_opened` | When the explorer switches to a ribbon stage tab. | `stage` (`connect`, `shape`, `model`, `publish`) |
| `chart_made` | When a chart is drawn or created. | `mark_type` (Mosaic mark wire name, for example `barY`, `lineY`, `dot`) |
| `protocol_run` | When a Protocol Run finishes. | `outcome` (`succeeded` or `failed`; `stopped` is reserved until Brightfield supports cancelling a run), optional `failing_operator` (closed allowlist of arc operator/step kinds such as `sql`, `command`, `http_fetch`, `filter_rows`, or `other`), optional `failure_kind` (`step_failed`, `sandbox_refused`, `edition_refused`, `untrusted`, `manifest_invalid`, `runner_error`, `other`), `reads_remote` (bool), `reads_open_lake` (bool), `rerun` (bool, true when an earlier whole-run record in the Protocol's run history has an earlier UTC calendar date) |
| `file_open_failed` | When opening a file fails. | `format` (same closed set as `file_opened`), `failure_kind` (`unreadable`, `unsupported`, `too_large`, `sandbox_refused`, `other`) |
| `last_session_crashed` | On launch when an unlocked session sentinel from a prior crashed window is found. | `previous_version` (Brightfield version string from the crashed session) |
| `command_refused` | When a command invoked by key or menu is refused because its preconditions are unmet (burst-capped to at most 1 event per second per `(command_id, context)`). | `command_id` (key-registry command ID), `stage` (`connect`, `shape`, `model`, `publish`, `none`), `context` (active pane or dispatch context) |
| `operation_form_abandoned` | When an in-progress operation form is discarded via Esc, Cancel, navigating away, or starting another operation without applying it. | `operation_id` (operation registry ID) |
| `lake_dataset_opened` | When a dataset hosted on `openlake.meridian.online` is opened. | `dataset` (published `<collection>/<dataset>` slug from `openlake.meridian.online`, never arbitrary user URLs) |
| `chart_exported` | When a chart image is exported. | None |
| `share_used` | When a Protocol archive is saved, a table's rows are exported, or a bound report PDF is exported. | `action` (`protocol_archive`, `table_export`, `pdf_report`), `format` (`zip`, `xlsx`, `csv`, `parquet`, `pdf`; `parquet` is reserved for future window table exports) |

Planned future additions not yet shipped: optional Meridian account linking (will wait until sign-in exists in Brightfield).

## What is never sent

Brightfield never puts any of the following into a telemetry event or log line:

- File names, folder names, or file paths.
- Column names, table names, schema contents, or cell values.
- SQL queries, operation expressions, or filter text.
- Protocol names, descriptions, user-chosen step names, or manifest contents.
- Arbitrary URLs outside Meridian's published `openlake.meridian.online` catalogue slugs.
- Raw error messages, stack traces, or crash dumps.
- Names, email addresses, hardware serials, MAC addresses, or IP-derived location.

## Brightfield User-Agent on network requests

Independently of telemetry consent, Brightfield sets the HTTP User-Agent `brightfield/<version> (<os>-<arch>)` (for example `brightfield/0.1.9 (macos-aarch64)`) on its own HTTP fetches and DuckDB connections whenever a spec or dataset asks to read over the network. This header carries no unique identifier and lets open-lake logs distinguish Brightfield requests from generic DuckDB clients. Protocol Runs executed by the bundled `arc` binary continue to carry `arc`'s User-Agent until `arc` accepts a caller name.

## Where the parts live

| Part | Where | What it does |
|---|---|---|
| Typed events and allowlists | `crates/brightfield-shell/src/telemetry/events.rs` | `UsageEvent`, `ALL_EVENT_NAMES`, `COMMON_PROPERTY_KEYS`, `EVENT_PROPERTY_KEYS`, closed format/failure/operator classifiers, and the `openlake.meridian.online` slug parser. |
| Consent state and crash sentinels | `crates/brightfield-shell/src/telemetry/state.rs` | `preferences.json` persistence (`telemetry_consent`, `telemetry_install_id`), managed-preference resolution, and lock-backed per-window crash sentinels. |
| Transparency log | `crates/brightfield-shell/src/telemetry/log.rs` | `# sent or waiting to send` append-only JSONL log with 1 MiB compaction and opt-out marker. |
| Offline disk queue | `crates/brightfield-shell/src/telemetry/queue.rs` | Atomic UUID v7 FIFO queue in `<config_dir>/telemetry/queue/` with 500-event cap and cross-process drain lock. |
| Background PostHog sender | `crates/brightfield-shell/src/telemetry/sender.rs` | Posts PostHog Capture V1 batches (`/i/v1/analytics/events`) from `telemetry/queue/` on a background thread over `ureq` using Brightfield's User-Agent, with exponential backoff on transient failures and terminal drops on 4xx rejections. |
| Telemetry controller | `crates/brightfield-shell/src/telemetry/mod.rs` | Public API used by the window (`window.rs` and the modules under `window/`) and `main.rs`, caching consent state and log presence off the UI hot path, burst-capping `command_refused`, and stopping the sender non-blockingly on opt-out and exit. |
| macOS defaults, locale, and OS version | `crates/brightfield-shell/src/mac_prefs.rs` | Safe `objc2-foundation` reads of forced `DisableTelemetry`, `NSLocale` region code, and `NSProcessInfo` major OS version. |
| Front-door card and Preferences | `crates/brightfield-shell/src/telemetry/ui.rs`, `crates/brightfield-shell/src/preferences.rs` | Non-blocking front-door opt-in card and Preferences **Usage** section. |
| User-Agent | `crates/brightfield-shell/src/user_agent.rs`, `crates/brightfield-engine/src/lib.rs` | Builds `brightfield/<version> (<os>-<arch>)` and passes it to `ureq` agents and DuckDB `custom_user_agent` config. |

## Verification

- **Air-gapped check:** `scripts/verify-airgapped.sh` denies network access in a sandbox, confirms the denial bites, and verifies Brightfield starts, renders, and opens a local Protocol without needing the network.
- **Documentation drift lint:** `python3 scripts/check-telemetry.py lint` checks that every event name, common property key, and event property key in `crates/brightfield-shell/src/telemetry/events.rs` is documented in this file.
- **Live PostHog arrival check:** `python3 scripts/check-telemetry.py check` queries Meridian's EU PostHog project via `posthog-cli` and reports arrival counts and latest timestamps for all 13 shipped events.

## Reversible implementation defaults

- `telemetry/sender.rs` posts PostHog Capture V1 batches (`/i/v1/analytics/events`) directly over `ureq` (the same blocking HTTP/TLS stack used by remote fetches, Protocol archive downloads, and `arc`'s `http_fetch`), paired with Brightfield's atomic disk queue under `telemetry/queue/`. The binary also carries a second stack (`reqwest`, `hyper`, `rustls-platform-verifier`, `aws-lc-rs`), which `arc`'s `opendal` feature brings in for the child process that runs a Protocol. Keeping delivery on `ureq` means the window's own process needs no async runtime for telemetry, while preserving the Capture V1 wire contract and per-event retry semantics.
- The front-door opt-in card sits beside the Welcome and Start controls on wide windows (and beneath Start on narrow windows), above Datasets and Protocols, so first-launch explorers see it without scrolling while keeping **Open…** primary and keeping the Protocols section visible.
- The macOS managed preference key is `DisableTelemetry`, the transparency log cap is 1 MiB, the offline queue cap is 500 events, the `command_refused` burst cap is 1 second per `(command_id, context)`, and file size bands split at 1 MiB, 10 MiB, 100 MiB, and 1 GiB.
