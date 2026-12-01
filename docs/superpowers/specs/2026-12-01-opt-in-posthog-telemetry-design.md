# Opt-In PostHog Usage Telemetry Design

## Intent and Why

Brightfield runs locally on an explorer's Mac, so Meridian previously had no visibility into whether people who downloaded Brightfield opened a file, tried a stage, made a chart, or ran a Protocol again on a later day. This feature adds opt-in usage telemetry sent to Meridian's EU PostHog project so launch quality, usability, and repeat-use signals can be measured without ever sending user data or acting before explicit consent.

## Goals

- **Explicit opt-in only.** Brightfield starts with capture off in both the full and managed (Mac App Store) editions. Nothing is sent and no usage record is kept before the explorer chooses **Send usage**.
- **Transparent and reversible.** Every event is written as it will be sent to a plain-text log in Brightfield's settings folder (`telemetry.log`), viewable from the prompt and Preferences. Turning sending off stops capture immediately and deletes the install ID and any unsent queued events.
- **Enterprise-manageable.** A macOS managed preference (`DisableTelemetry`) keeps capture off, hides the prompt card, and marks the Preferences setting as managed by the organisation.
- **One random install ID per opt-in.** Choosing **Send usage** creates a random UUID v4 install ID derived from nothing on the machine. Turning sending off deletes it; turning sending back on creates a new one.
- **Survives offline sessions and restarts.** Queued events are persisted to disk in the settings folder and delivered once the network is reachable.
- **Self-identifying HTTP and DuckDB requests.** Independently of telemetry consent, Brightfield's own HTTP fetches and DuckDB engine requests send `brightfield/<version> (macos-<arch>)` as their User-Agent (with no identifier) so open-lake request logs can distinguish Brightfield from other DuckDB clients.
- **Public documentation and live verification.** Ship `docs/telemetry.md` listing every event and property, update release notes' "What it reports", and ship a script that checks each event's arrival in PostHog.

## Non-Goals and Anti-Goals

- **No account linking yet.** Linking usage to a Meridian account (`Link to my account` / `Don't link` and PostHog aliasing) waits until sign-in exists in Brightfield.
- **No `share_used` event yet.** The Share feature does not exist on `main` yet; `share_used` will be added when Share lands.
- **No blocking first-launch modal.** The consent ask never stands in front of opening a file, taking a start, or opening a Protocol.
- **No user data ever sent.** File names or paths, column names, cell values, SQL text, Protocol names or contents, step or model names, raw error messages or backtraces, email addresses, hardware identifiers, or location beyond the Mac's region setting never enter an event.
- **No GeoIP lookup or person profiles.** Every event disables PostHog GeoIP (`$geoip_disable: true`) and person-profile creation (`options.process_person_profile: false`).
- **No telemetry in development or CI builds.** Only packaged release builds carry the PostHog project capture key; development builds and tests send nothing unless explicitly pointed at a local test capture server.
- **No extra HTTP stack or async runtime.** Verified first with `cargo tree -p brightfield-shell --edges normal`: `reqwest` 0.13.5, `tokio` 1.54.1, and `hyper` 1.12.0 already reach `brightfield-shell` (via `dovetail -> finetype-core -> jsonschema`) in both default and `managed-edition` builds.

## Approaches Considered

1. **PostHog's `posthog` Rust crate (1.9.1, blocking client + TLS) with a small disk-backed outbox in Brightfield's settings folder (chosen).**
   - Uses `posthog` 1.9.1 with `default-features = false, features = ["tls"]`, unifying cleanly on `reqwest` 0.13 already in `brightfield-shell`'s normal dependency graph.
   - Investigation of `posthog` 1.9.1 revealed that its `stateful` feature's disk-store modules (`FileEventStore`, `TransportHandle::spawn_stateful`) are `pub(crate)` and not yet exposed in the public `ClientOptions` API. Pairing `posthog::Client::capture_batch_immediate` (which runs PostHog's full V1 capture pipeline, `disable_geoip`, `$os`/`$os_version`/`$lib`/`$lib_version` enrichment, and `before_send` hooks before posting to `/i/v1/analytics/events`) with a small atomic file queue under `<config_dir>/telemetry/queue/` satisfies both using PostHog's official crate and offline persistence across quits and relaunches. When `posthog` exposes its public stateful client API, only `telemetry/sender.rs` changes.
   - Confirmed by inspecting `posthog` 1.9.1 source that the crate keeps no persistent identifier of its own beside `distinct_id` and per-event `uuid`.
2. **Custom `ureq` HTTP sender.**
   - Avoided because the approved decision chose PostHog's `posthog` crate as long as `reqwest`/`tokio`/`hyper` already reach the shipped app (which they do).
3. **`posthog` crate in-memory background transport alone.**
   - Rejected because in-memory queues drop offline events on quit, violating the requirement that events recorded while offline are delivered after a quit and relaunch.

## Detailed Design

### 1. Consent, Storage, and Lifecycle

- **Settings storage (`<config_dir>/preferences.json`):**
  - Stored via the existing atomic `read_preferences` / `write_preferences` helpers in `protocols_dir.rs` (preserving unknown keys).
  - Keys:
    - `telemetry_consent`: `"undecided"` (default when absent), `"enabled"`, or `"disabled"`.
    - `telemetry_install_id`: random UUID v4 string, present only when `telemetry_consent == "enabled"`.
- **Store container placement:**
  - Under macOS App Sandbox, `$HOME` resolves to `~/Library/Containers/online.meridian.brightfield/Data`, so `config_dir` (`$HOME/Library/Application Support/Brightfield`) and `<config_dir>/telemetry/` automatically live inside the Store container with no extra entitlements. Tests isolate via `BRIGHTFIELD_CONFIG_DIR`.
- **Telemetry directory (`<config_dir>/telemetry/`):**
  - `queue/`: disk-backed FIFO outbox (`<seq:020>.json`, written via `.tmp` + rename, `0700`/`0600` permissions on Unix, capped at 500 events with oldest-first eviction).
  - `telemetry.log`: plain-text transparency log headed `# sent or waiting to send`, one JSON event object per line, bounded at 1 MiB (retaining the header and newest ~512 KiB when compacted).
  - `session-active.json`: crash-detection sentinel (`{"version": "<crate-version>"}`), created only while consent is `enabled` and removed on clean exit (`eframe::App::on_exit`) or when turning sending off. If present on a subsequent launch while consent is `enabled`, Brightfield emits `last_session_crashed` with the previous version.
- **Turning sending off:**
  - Stops and joins the background sender worker, removes `<config_dir>/telemetry/queue/` and `session-active.json`, clears `telemetry_install_id` and sets `telemetry_consent = "disabled"` in `preferences.json`, and appends `# sending turned off at <RFC3339 UTC>; any unsent events were deleted` to `telemetry.log`.
  - PostHog's public capture key (`phc_...`) cannot delete already-sent personless events, so neither the card nor docs claim server-side retroactive deletion.
- **Turning sending on again:**
  - Generates a fresh random UUID v4 `telemetry_install_id`, persists `telemetry_consent = "enabled"`, writes `session-active.json`, and starts the background sender.
- **Managed preference:**
  - Key name: `DisableTelemetry` (boolean).
  - On macOS, read via `NSUserDefaults::standardUserDefaults().objectIsForcedForKey("DisableTelemetry")` and `boolForKey("DisableTelemetry")`. Overridable in tests via `BRIGHTFIELD_TELEMETRY_MANAGED_OFF=1` or explicit constructor config.
  - When active: consent resolves to `ManagedOff`, capture never starts, the front-door card is hidden, and Preferences shows usage sending as off and managed by the organisation with controls disabled.
- **Nothing on the start path:**
  - The background sender starts only after the first window frame renders (`start_after_first_frame`). Send failures are logged quietly to stderr/debug and never surfaced to the explorer.
- **Release-only key:**
  - `option_env!("BRIGHTFIELD_POSTHOG_KEY")` provides the compile-time project key. Only `scripts/package.sh` and `scripts/package-store.sh` set `BRIGHTFIELD_POSTHOG_KEY` (defaulting to Meridian's public EU capture key `phc_swREHYiKLy4e5wDiXeVmNQZ6ZGCjbYXf2FrGxxCSm5iZ`). Development builds and CI tests compile with `None` and send nothing unless tests explicitly supply a local capture server endpoint and test key.

### 2. UI Surfaces

- **Front-door card (`telemetry/ui.rs`, rendered inside `MeridianApp::front_door_ui`):**
  - Shown when `ConsentState::Undecided` (never when `Enabled`, `Disabled`, or `ManagedOff`).
  - Placed inside the front door's centred column (`DOOR_COLUMN_WIDTH`) immediately below the Start verb spine (`Open…`, `New Protocol…`, `Keyboard help`) and above the Datasets/Protocols sections, so it is visible on first launch without scrolling while keeping `Open…` primary and blocking nothing.
  - Copy:
    - Heading: `Help shape Brightfield`
    - Body: `Send Meridian what you do here, such as which stages you use and whether a chart got made, under a random ID for this Mac that isn't tied to you. Never your files, column names, data or location. Nothing is sent unless you choose Send usage.`
    - Actions: two equal-weight, unfilled buttons of the same size (`Send usage` and `Don't send`), plus `See what's sent ›` link aligned on the right opening `https://github.com/meridian-online/brightfield/blob/main/docs/telemetry.md` (and `Open usage log` when a log file exists).
- **Preferences sheet (`preferences.rs`):**
  - Adds a **Usage** section in `PreferencesSheet` (`⌘,`) with the same explanation, equal-weight `Send usage` and `Don't send` controls reflecting the active state, `See what's sent ›` link, and `Open usage log` button (opening `telemetry.log` when present).
  - When `ManagedOff`, displays `Off (managed by your organisation)` with the toggle buttons disabled.

### 3. Wire Format, Common Properties, and Events

- **PostHog endpoint:** `https://eu.i.posthog.com` (`/i/v1/analytics/events` via `posthog` 1.9.1 Capture V1).
- **Wire options on every event:** `process_person_profile: false`.
- **Common properties on every event:**
  - `app`: `"brightfield"`
  - `app_version`: crate version (`env!("CARGO_PKG_VERSION")`)
  - `edition`: `"store"` (managed edition) or `"full"` (full edition)
  - `arch`: target CPU architecture (`"aarch64"`, `"x86_64"`, etc.)
  - `region`: two-letter ISO region code from `NSLocale::currentLocale` (fallback to `LC_ALL`/`LC_CTYPE`/`LANG`), omitted if unavailable
  - `$geoip_disable`: `true`
  - `$os`: set by `posthog` crate (e.g. `"Mac OS"`)
  - `$os_version`: trimmed in `before_send` to major version (e.g. `"15"`)
  - `$lib`: `"posthog-rs"` (set by `posthog` crate)
  - `$lib_version`: crate version (set by `posthog` crate; `$lib_version__major/minor/patch` stripped in `before_send` so wire properties match the public list cleanly)
- **Top-level fields:** `event`, `uuid` (UUID v7), `distinct_id` (random install ID), `timestamp` (exact UTC RFC 3339 when the event occurred).
- **The 12 shipped events:**
  1. `app_launched`: none
  2. `file_opened`: `format` (`csv | tsv | parquet | json | ndjson | xlsx | duckdb | sqlite | yaml | zip | other`), `how` (`picker | drop | finder | start | cli | recent`), `size_band` (`<1mb | 1mb-10mb | 10mb-100mb | 100mb-1gb | >=1gb | unknown`)
  3. `start_taken`: `start_id` (published start catalogue ID)
  4. `stage_opened`: `stage` (`connect | shape | model | publish`)
  5. `chart_made`: `mark_type` (`MarkKind::wire_name()`)
  6. `protocol_run`: `outcome` (`succeeded | failed | stopped`), optional `failing_operator` (arc operator name or step kind), optional `failure_kind` (`step_failed | sandbox_refused | edition_refused | untrusted | manifest_invalid | runner_error | other`), `reads_remote` (bool), `reads_open_lake` (bool), `rerun` (bool, true when an earlier whole-run record in `<protocol>/build/.arcform/runs/` has an earlier UTC calendar date)
  7. `file_open_failed`: `format`, `failure_kind` (`unreadable | unsupported | too_large | sandbox_refused | other`)
  8. `last_session_crashed`: `previous_version`
  9. `command_refused`: `command_id` (registry ID), `stage` (`connect | shape | model | publish | none`), `context` (active pane/dispatch context). Burst-capped to at most 1 event per second per `(command_id, context)`.
  10. `operation_form_abandoned`: `operation_id` (operation registry ID)
  11. `lake_dataset_opened`: `dataset` (published open-lake dataset slug extracted from `openlake.meridian.online` path, never arbitrary user URLs)
  12. `chart_exported`: none

### 4. Brightfield User-Agent

- Format: `brightfield/<version> (macos-<arch>)` (using `std::env::consts::OS` and `ARCH`, producing `brightfield/0.1.9 (macos-aarch64)` on Apple Silicon).
- Applied unconditionally (whether or not telemetry is on) to:
  - Both `ureq::AgentBuilder` sites in `brightfield-shell` (`remote.rs` and `protocol_archive.rs`).
  - Network-capable DuckDB connections in `brightfield-engine` (`EngineSession::load_with_options`, `sources::Probe::new`) and `brightfield-shell` (`node_preview.rs`), via DuckDB's `custom_user_agent` setting.

### 5. Calls Made with Hugh Away (Reversible)

- Paired `posthog` 1.9.1's `capture_batch_immediate` with a small disk-backed outbox in `<config_dir>/telemetry/queue/` because `posthog` 1.9.1's `stateful` disk-store API is `pub(crate)` only; isolated to `telemetry/sender.rs` and `telemetry/queue.rs` so it can swap when `posthog` publishes its stateful client API.
- Placed the front-door card below the Start verb spine and above Datasets/Protocols (rather than at the bottom of the scroll view) so first-launch explorers see it without scrolling; screenshots of light and dark renders will be attached to the PR for review.
- Chose `DisableTelemetry` as the macOS managed preference key name (`NSUserDefaults` forced key).
- Chose 1 MiB for the transparency log bound, 500 events for the offline queue cap, 1 second per `(command_id, context)` for the `command_refused` burst cap, and the size band thresholds (`<1mb`, `1mb-10mb`, `10mb-100mb`, `100mb-1gb`, `>=1gb`, `unknown`).
- Stripped `$lib_version__major/minor/patch` in `before_send` so wire properties match the documented common property list strictly.
- Confirmed PostHog's public capture key cannot delete personless events retroactively, so turning sending off deletes only local unsent events and the install ID (matching the website privacy page).
- Kept `MeridianApp::new` with telemetry unset/inactive by default (matching `offering_default_app`), attaching live telemetry in `main.rs` via `.with_telemetry(...)`, so existing unrelated front-door snapshots remain hermetic while dedicated telemetry UI snapshots verify the card and Preferences sheet in both themes.
