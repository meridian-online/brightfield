# Local secrets and credentials

A Protocol names the secrets its steps read in `arcform.yaml`, by logical environment-variable name only: a step's `secrets:` list, a top-level `secrets:` service secret's `env:` map, a top-level `connections:` credential map, or an operator's typed `with:` keys. Brightfield's main app process alone owns macOS Keychain storage behind `SecretStore` (`crates/brightfield-shell/src/secrets.rs`), keeps non-secret metadata and explicit per-Protocol bindings in `credentials.json`, and pipes resolved values into `arc run` over stdin (`--secrets-stdin`). `arc` itself stays vault-agnostic with no OS keychain crates and resolves Process env > `--secrets-stdin` / `--secrets-file` > `dotenv:`. Read this before changing the Keychain vault, the Credentials sheet, what the window says on open about missing secrets, how a Run asks for or injects secrets, which previews run, how an operation's form picks a secret, or the Store sandbox secrets probe.

## Keychain storage and explicit bindings

`CredentialsVault` (`crates/brightfield-shell/src/secrets.rs`) separates secret bytes from index metadata:

- **Secret values (`SecretStore`).** Production builds use `MacKeychainStore` (`keyring` with `apple-native` over macOS Security.framework) under the service name `online.meridian.brightfield.secrets`. Unit and integration tests use `MemorySecretStore` so test runs never touch the developer's macOS Keychain.
- **Single secrets and grouped credential sets.** A saved entry is either a single secret (`CredentialKind::Single`, with an optional `suggested_env` hint) or a grouped credential set (`CredentialKind::Group`) over one of ten templates (`S3 / R2`, `Google Cloud Storage`, `Azure Blob`, `Postgres`, `MySQL`, `Snowflake`, `BigQuery`, `HTTP Basic`, `OAuth2 Client Credentials`, and `Custom`). Each single secret or group slot is stored in Keychain under its own opaque UUID item ID rather than its label or environment-variable name.
- **Non-secret index (`credentials.json`).** Stored atomically with mode `0600` inside Brightfield's config directory (`CREDENTIALS_FILE`), holding schema version `1`, `entries`, and `protocol_bindings` keyed by canonical Protocol directory path. Secret values never enter `credentials.json` or `arcform.yaml`.
- **Zero-disk-residue handoff.** Right before spawning `arc run`, `CredentialsVault::resolve_bound_secrets_for_run` reads only the secrets explicitly bound to that Protocol, declared by its manifest, and not withheld by `secrets::withheld` (which pins saved database passwords to their saved address and connection; see `docs/databases.md`), merges any one-time values from the Run sheet, and hands them to `Run::begin_with_secrets_and_read_only` (`crates/brightfield-shell/src/run.rs`). When non-empty, `arc run` receives `--secrets-stdin`, writes the JSON object to child stdin, closes stdin immediately, and wipes all in-memory secret buffers with `zeroize`. When empty, it spawns `arc run --no-download-assets` with `Stdio::null()`.

## Credentials sheet

The Credentials sheet (`crates/brightfield-shell/src/credentials_sheet.rs`, `window/credentials_state.rs`) is reached from **Preferences -> Credentials**, the command palette (**Credentials**, `open-credentials`), the missing-secrets canvas banner (**Manage credentials**), the **Secrets for this run** sheet, and form secret pickers.

- **This Protocol** (shown whenever the open Protocol declares secrets): lists each declared variable, its consumers, and its live status (`Keychain: <label>`, `Keychain: <label> (<slot>)`, with `Environment overrides` when the process environment also defines it, `Environment`, `.env`, or `Missing`), with explicit **Bind**, **Change**, and **Unbind** controls. Opening or drawing this section reads `credentials.json`, environment existence, and declared `.env` key names without reading Keychain values.
- **Saved credentials**: lists saved single secrets and expandable grouped credential sets (slot names only, never values), with **Add secret**, **Add credential set**, **Edit** (masked by default, with explicit per-field **Reveal** reading Keychain only on demand), **Rename**, and **Delete** (asking inline confirmation naming bound Protocols before removing an entry and pruning its bindings). Mutating credentials or bindings updates Keychain and `credentials.json` only and never edits `arcform.yaml`.

## Managed edition (Mac App Store) parity

Only Brightfield's main app executable accesses macOS Keychain; `Contents/Helpers/brightfield-helper` runs `arc` under `packaging/store/Helper.entitlements` (`app-sandbox` and `inherit`, with zero `keychain-access-groups`) and receives explicitly bound values over `--secrets-stdin`. No extra entitlement is added to `packaging/store/Brightfield.entitlements`. `docs/app-sandbox.md` records the measured probe (`scripts/sandbox-measure.sh secrets`, driven by `crates/brightfield-shell/src/secrets_probe.rs`).

`beyond_edition.rs` mirrors `arc`'s prelude extension requirements: `httpfs`-backed top-level DuckDB secrets (`s3`, `r2`, `gcs`, `http`, `huggingface`, `bearer`) run in the managed edition because `httpfs` is compiled in, while unbundled extension secrets (`ai`, `azure`) open the Protocol restricted before runtime.

## Share confirmation

Beside excluding `.env` files (`stays here: credentials`), `share_protocol::plan` collects declared secret variable names and `share_dialog.rs` lists each as `stays here: stored in your Keychain (only its name travels, in the Protocol file)` (`docs/share.md`).

## On open

`secret_check::open_status` reads which required secrets nothing supplies: in-process, from the manifest, the process environment, the keys of the manifest's `.env` files and `credentials.json`'s index. It reads no Keychain value and starts no subprocess, so opening a Protocol never raises a Keychain prompt. `window/secret_gate.rs` reads it again whenever the window shows another folder, the manifest's modification time or length changes, the Protocol's bindings change, a `.env` file it names changes, or its trust does. A restricted Protocol is not checked until it is trusted.

When something is missing, the canvas banner names it in the same band as missing packs: `Needs 2 secrets (A, B)`, or `Needs <pack> (<size>) and a secret (A)` when both are missing, so two banners never stack. It offers **Configure & run**, which is a Run, and **Manage credentials**, which opens the Credentials sheet. Nothing opens on its own.

## On Run

`MeridianApp::gate_run` holds every Run, from the title band, a key, the palette, the banner or a panel. A Protocol that declares no secret goes straight to the pack gate (`docs/downloaded-assets.md`), with no extra subprocess. One that declares any runs `arc secrets check --runnable --json` on a worker. `--runnable` leaves out the steps `arc run` would skip as fresh, so editing a downstream SQL step does not ask for the credentials of an upstream fetch that will not run again.

A required secret of a step that would run, which neither the environment, a `.env` file nor a binding to a saved credential supplies, raises **Secrets for this run** (`secrets_run_sheet.rs`). Each secret offers:

- **Bind saved**: a saved credential, best matches first, recorded as an explicit binding of this Protocol.
- **Save new**: a label and a masked value, saved to the Keychain and bound.
- **Use once**: a masked value held in memory for this run only.

Secrets read in one place under one credential-set `group_hint` (an R2 bucket's key id and secret, say) are drawn together; the `single` hint `arc` gives a lone variable groups nothing, and two buckets of one kind stay apart. A saved credential set of that kind binds a group with one click. **Continue & run** is greyed, with its reason, until every secret has an answer. It records the bindings and new secrets, then hands the run to the pack gate carrying the one-time values. `launch_run` resolves the bound values from the Keychain at that moment only, merges the one-time values, and `Run::begin_with_secrets` writes them to `arc run --secrets-stdin` and wipes them. A write that fails keeps the sheet open, saying why; a secret saved before it is shown as bound to what was saved, so a retry binds it again rather than saving a second copy. **Cancel**, Esc, a click on the backdrop or a sheet that something else replaces leave the Protocol unrun, writing nothing to the Keychain or `credentials.json` beyond what such a failed attempt had already saved. **Manage credentials** lets the run go and opens the Credentials sheet.

While the check runs, Run reads as under way and a second press is the same press. A held run of a Protocol the window has left is let go, and its sheet closed. A check that fails hands the run on unchanged, so `arc` says what is wrong in its own words.

## Previews

The window's own runs never run a step that reads a secret, and never read a Keychain value:

- A node no run reached (`window/preview_run.rs`): a plain preview checks the manifest left after preview stripping (`preview_writes` / `preview_connections`), asking `arc secrets check --runnable --json` on what remains, and a sample checks the steps the node stands on in that stripped manifest (by name, or by a file one of them writes), with the hooks and connections that remain, since a sample's fresh copy skips nothing; a top-level secret no step or hook names holds no sample back, and a server connection left out of the preview holds neither a plain preview nor a sample back, while a `notify` webhook still defers since the copy would send it. If any remaining step would read a secret, supplied or not, the pane says **Needs secrets - click Run** and offers Run.
- `own_files::run_preview`, behind a model edit, a load and a chart's preview, answers the same words as its refusal. Reopening an own-files Protocol carries on past it over the tables the last run made, as it does past a refused step file.
- The model window's Run hands `arc` no secret, so it refuses a Protocol with a secret-bearing step that would run and says to run it from its Protocol window. While the model pane is shown on a trusted Protocol that declares a secret, a cached worker check (`window/secret_gate.rs`, asking `arc secrets check --runnable --json` under the Protocol's database lock and failing closed while in flight) drives `Condition::SecretsSupplied` across every Run route (the title band's Run, the ribbon, the Run key, the palette, the Protocol menu, and the canvas banner's **Configure & run** while keeping **Manage credentials** available). That greys Run whenever a runnable step reads a secret even after every secret is supplied, and keeps Run available when an unsupplied secret's step is fresh and `arc` would skip it. The cache invalidates whenever the manifest, database, run records, watched files, run parameters, or model generation change, and starts no subprocess on Protocols that declare no secrets or outside the model pane (where Run goes through the secret run gate, including from a table opened in the grid).

A table an earlier run made is read from the database as before, and a Protocol that declares no secret previews as before.

## Picking a secret in a form

`secrets_picker.rs` holds two pickers for operation forms: `SecretPicker` for one variable and `CredentialGroupPicker` for a credential set's slots, each with **New secret…** and **Manage credentials…**. `record_picks` keeps a pick: the form's `SpecEdit`s, which write only variable names, go through `arc::spec::edit_spec_with_history` first, so a manifest that would not load records nothing, and each name is then bound to its credential and slot for the Protocol.

For web, REST API, and cloud-storage operator forms (`http_fetch`, `html_link_discover`, `dlt`, `opendal_fetch`, `opendal_list`, and `opendal_put`), `operator_ui/web_creds.rs` renders nested secret-header (`headers_env`), API auth (`auth`), and store credential (`credential`) pickers from non-secret `CredentialsVault` index metadata (`secret_candidates` and `group_candidates`, zero Keychain reads while drawing), wires **New credential set…** to open the Credentials sheet directly on `begin_add_group`, and carries any credential set picked in the Destination modal into `with.credential.env` and staged `secret_picks` persisted to `credentials.json` only after Save succeeds.

## A step that writes to a store

A step that writes a file to an object store, made with a saved credential set, is recorded at Save with an entry of the Protocol file's `secrets:` that stands for the set (`sink_secret::ensure_remote_sink_secret_binding`). The entry lists an environment variable for each slot of the set, and each variable is bound to that slot for this Protocol, so the Run check finds every one supplied and `launch_run` reads the values from the Keychain as it does any bound secret. Save reads `credentials.json` and never a value. Editing the saved step keeps, replaces or removes the step's `secrets:` as its destination changes. `docs/operation-forms.md`, under "Where a step writes", says which.

## Listing a store with a saved set

The Destination modal's Remote layer lists a bucket through `arc storage ls` (`storage_browser.rs`). Picking a set reads only `credentials.json`; its values are read from Keychain when a folder is listed, and wiped when that listing ends. They go to the child over `--secrets-stdin`, and `--credential-json` on its command line holds the name each value goes under and no value. arc removes secret values from what it reports, and Brightfield removes them again before a message is shown. `docs/operation-forms.md` says how the modal works.

## Rulings

- **Brightfield owns macOS Keychain; `arc` stays vault-agnostic.** Only Brightfield's main app process accesses Keychain behind `SecretStore`, piping bound values to `arc run --secrets-stdin`. That keeps `arc` free of OS keychain crates, leaves zero temp secret files on disk, and gives full and Mac App Store editions identical behaviour with zero `keychain-access-groups` on `brightfield-helper`.
- **Logical environment-variable names only in `arcform.yaml`.** Manifests carry neither secret values nor provider URIs; per-step opt-in strips undeclared secrets from child environments, and `arc` scrubs resolved sensitive values centrally across run logs, `run.json`, and published records.
- **A set a step writes with is declared through variables, slot by slot.** The set's key id, region or account could be written into the Protocol file's entry as plain settings, and would save a binding each. They are bound as variables instead, so Save needs no Keychain read, the file holds nothing copied out of a credential set, and a person the Protocol is shared with binds a set of their own with no edit to the file.
- **Explicit bindings only.** A saved secret whose suggested name matches a declared variable is offered first in a chooser, but never injected into a Protocol without an explicit per-Protocol binding in `credentials.json`. Saved database passwords carry an additional address- and connection-pinned `Grant` (`docs/databases.md`); a changed address, an unallowed extra reader, or a binding without a grant withholds the password across open checks, the Run sheet, and Run itself.
- **The open check stays in-process; the Run check asks `arc`.** Only `arc` knows which steps a run will skip, and asking it on open would start a subprocess for every Protocol shown.
- **A preview defers even when the secret is bound or in `.env`.** A preview is a run nobody asked for, and an authenticated call or a Keychain prompt should follow a press of Run. Viewing tables already built by an earlier local or hosted run reads the database directly.
- **The model window's Run refuses rather than asking.** It runs outside the gate, and own-files Protocols rarely declare secrets; its Protocol window's Run asks.
- **A one-time value is not kept across a failed or cancelled hold.** It travels with the held run and is wiped when that run is let go, so a later Run asks again.
- **No secret values or hashes in `_arcform_state`.** Secret values are never stored or hashed into `.duckdb`; rotating a value while keeping its name uses `arc run --force` for deterministic transforms.
