# Web Fetch, REST API, Cloud Storage, and Store-Writing Forms

## Goal

Build the seven Brightfield window forms for web fetches, REST/application APIs, HTML/XML element extraction, cloud/server storage reads and listings, and writing files to remote stores, on top of the operations already present in Brightfield's pinned `arc` revision (`972d247b`) and the shared destination modal and credentials infrastructure already merged on `main`:

1. **`http_fetch` (`http_fetch@1`)** - Connect stage operator slot supporting GET, POST, PUT, and PATCH requests, mutually exclusive `body` / `body_file`, `headers`, secret-backed `headers_env`, optional `sha256`, and inside-Protocol `out` path selection.
2. **`dlt` (`dlt@1`)** - Connect stage operator slot for paginated REST and application APIs with a structured `auth` credential picker (`bearer`, `api_key`, `http_basic`, `oauth2_client_credentials`) bound to saved Keychain secrets or credential sets, YAML `source` editor with **Insert example**, and inside-Protocol `.jsonl` `out` path selection.
3. **`html_link_discover` (`html_link_discover@1`)** - Connect stage operator slot discovering matching `href` links on an index page (`url`, `pattern`, `headers`, secret-backed `headers_env`, inside-Protocol `out`).
4. **`opendal_fetch` (`opendal_fetch@1`)** - Connect stage operator slot copying a file from S3, Cloudflare R2, Google Cloud Storage, Azure Blob, FTP, SFTP, WebHDFS, or HTTP/HTTPS into the Protocol folder, with remote storage browsing (`Browse remote...`), structured `credential` selection bound to saved Keychain credential sets, and HTTP-only `headers` / `headers_env`.
5. **`opendal_list` (`opendal_list@1`)** - Connect stage operator slot listing files in a bucket, file server, or HDFS into a Parquet file inside the Protocol folder, with remote folder browsing (`Browse remote...`), `recursive` toggle, and structured `credential` selection.
6. **`opendal_put` (`opendal_put@1`)** - Publish stage operator slot copying an existing local file byte for byte to S3, Cloudflare R2, Google Cloud Storage, Azure Blob, FTP, SFTP, or WebHDFS. Starts in the shared Destination modal on its Remote tab, pre-filling both the destination address (`to`) and `credential` + staged Keychain bindings from the modal choice, and stays editable in place with **Browse remote...**.
7. **`read-elements`** - Connect stage SQL operation form extracting rows by XPath from saved HTML or XML files (`path`, `format: html | xml`, `rows`, structured `fields` list, and XML-only `namespaces` list), with local bounded preview through `LocalReader::Elements` (`read_text` with `webbed` loaded pre-lock).

## Non-goals and boundaries

- **Table-to-store SQL sinks (`write-file`, `write-delimited`, `write-json`, `write-columnar`, `write-xlsx`, `write-xml`, `write-html-table`, `write-feed`, `write-map`) and `parquet_export`** are owned by separate parallel workstreams and stay untouched here so there is zero overlap or merge conflict.
- **No `arc` pin bump or `arcform` edits.** Every operation and operator above already exists, validates, records, and runs in Brightfield's pinned `arc` (`972d247b`) with `features = ["cli", "opendal"]` on `brightfield-shell`.
- **No secret values in `arcform.yaml` or `credentials.json` and zero Keychain reads while drawing forms.** Forms write only logical environment-variable names into `with:` and stage explicit per-Protocol `SecretPick` bindings that persist into `credentials.json` only after `arc operator record` or `arc operator update` succeeds.

## Architecture

### 1. Grouped credentials and nested secret picks in the operator form

`MakingOperator` and `OperatorFieldCx` currently expose only `CredentialKind::Single` entries (`secret_candidates`) and filter `secret_picks` at keep time against top-level string keys in `draft.with` (written for `encrypt_column.key_env`). Web and storage operators bind secrets nested inside `with.auth.*`, `with.credential.env.*`, and `with.headers_env.*`, and need grouped credential sets (`S3 / R2`, `Google Cloud Storage`, `Azure Blob`, `HTTP Basic`, `OAuth2 Client Credentials`, `Custom`):

- Add `GroupCandidate { id, label, template: GroupTemplate, slots: Vec<String> }` on `operator_ui` and expose `group_candidates: &[GroupCandidate]`, `nested_faults: &[(Option<String>, String)]` (all `check_operator_with` and parse faults at `with.<key>`, `with.<key>.*`, or `with.<key>[*]`), and `multiline_ids` on `OperatorFieldCx`, populated in `MakingOperator::sync_vault` from `CredentialsVault` index metadata without reading any Keychain value.
- Update `MakingOperator::sync_vault` so `secret_picks` retain any pick whose `entry_id` exists in `secret_candidates` (when `slot.is_none()`) or in `group_candidates` with that slot (when `slot.is_some()`).
- Update `MakingOperator::to_operator_step` so `secret_picks` retain every pick whose `env_var` is a valid env-var name and is actually referenced by `draft.with` (matching a top-level string, `auth.*_env`, `credential.env.*`, or `headers_env.*` string / `{ env }` entry, checked via a recursive env-var collector on `draft.with`).
- Wire `PickerAction::NewSet { template }` in `window/operation_host.rs` to a new `open_credentials_adding_group(ctx, template)` helper on `MeridianApp` that opens the Credentials sheet directly on `begin_add_group(template)`. When the Credentials sheet closes after adding a secret or credential set, `sync_vault` refreshes the active operator form's chip lists immediately so the newly saved entry is one click away (leaving `encrypt_column`'s existing auto-stage flow unchanged).

### 2. Shared web and storage credential widgets (`operator_ui/web_creds.rs`)

One focused helper module shared by the six operator slots:

- **`draw_headers_env_widget`**: renders `headers_env` as a bounded scrollable list of `(Header name, Env var, optional Prefix)` rows plus `+ Add header`. Each row offers saved single-secret chips (sorted with matching `suggested_env` first), live binding status (`Will bind on save`, `Bound to Keychain`, `Supplied by environment`, or `Not bound yet`), **New secret...**, and **Manage credentials...**. Preserves `{ env, prefix, suffix }` objects cleanly when editing saved steps.
- **`draw_store_credential_widget(allow_http: bool)`**: renders `credential` (`oneOf` over `s3`, `r2`, `gcs`, `azure`, `ftp`, `sftp`, `webhdfs`, plus `http` when `allow_http` is true) with:
  - Type selector chips (`None` plus the allowed types; when switching from `None`, suggests the type implied by `from` or `to`'s URI scheme if present).
  - Saved credential-set chips for matching `GroupTemplate` entries (`S3 / R2`, `Google Cloud Storage`, `Azure Blob`, `Custom`) that one-click populate `credential.type`, derive non-clashing uppercase env-var names from the set's label (`<SLUG>_<SLOT>`), and stage `SecretPick` bindings for every populated slot.
  - Editable env-var fields for each slot and non-secret setting fields (`region`, `endpoint`, `account_id`, `account_name`, `host_key`), plus **New credential set...** and **Manage credentials...**.
- **`apply_store_credential_group`**: shared helper invoked both by `draw_store_credential_widget` and by `MakingOperator::take_remote_destination` when the Destination modal returns a saved credential set alongside a remote URI.

### 3. Remote destination modal integration for operators

`opendal_put` starts in the shared Destination modal, and `opendal_fetch` / `opendal_list` / `opendal_put` can open it from their remote URI field via **Browse remote...**:

- Extend `DestinationOptions` with `allow_local: bool` (default `true` for all existing callers), `allow_file_servers: bool` (default `false` for SQL sinks, `true` for OpenDAL operators), `pick_existing_folder: bool` (default `false`; when `true` for `opendal_list.from`, an empty file/folder name is valid and resolves to `as_folder(&address)` without seeding `step_name` into `remote.name`, whereas write-folder SQL sinks keep requiring a folder name), and `modal_title: Option<&'static str>` so source pickers read `"Choose a remote source"` instead of `"Choose where to write"`.
- In `DestinationModal::new` and `DestinationModal::show_layer`, initialise `layer` to `StorageLayer::Remote` when `allow_local` is `false`, guard `StorageLayer::Local` behind `self.options.allow_local`, and hide the Local/Remote switcher when `allow_local` is `false`.
- Update `DestinationModal::holding` so file-server schemes (`ftp://`, `sftp://`, `webhdfs://`, `swebhdfs://`) and `http://` / `https://` addresses (when `allow_file_servers` is `true`) populate `self.remote.address` (and `self.remote.name` for files) on the Remote layer instead of falling into `self.local`.
- When `remote.address` uses a file-server or HTTP scheme, `compose_remote` accepts it directly when `allow_file_servers` is `true`, while `browse_remote()` and `enter_hint()` skip `arc storage ls` and cloud credential attachment and show a calm note that S3, R2, Google Cloud Storage, and Azure Blob browse interactively while file-server and HTTP addresses are typed directly.
- Add `OperatorStart::RemoteDestination { uri_role: &'static str, allow_directory: bool }` for `opendal_put` (`uri_role: "to"`, `allow_directory: false`). Starting `op-opendal-put` (when not correcting a kept step) opens `DestinationModal` on its Remote tab; **Continue** opens the `opendal_put` form pre-filled with `with.to` and, if a saved credential set was selected, `with.credential` and staged `secret_picks`. **Esc** cancels cleanly without starting a draft.
- Add `destination_picker::operator_remote_field(key, cx, ui, directory, pick_existing_folder, modal_title)` for `opendal_put.to`, `opendal_fetch.from`, and `opendal_list.from`, drawing the URI input and **Browse remote...** button (no `INSIDE_ONLY` refusal).
- In `MeridianApp::ask_destination_of_operator`, pass the operator's currently selected credential-group ID (resolved from staged `secret_picks` or existing `protocol_bindings` for `with.credential.env`) into `DestinationModal::holding` so reopening **Browse remote...** preserves the selected credential set.
- When `DestinationFor::Operator` returns `ChosenDestination { path, credential }`, `MakingOperator::take_remote_destination` writes `path` into `key` and, when `credential` is `Some(entry_id)`, populates `with.credential` and stages `secret_picks` from the vault's group metadata.

### 4. Six operator slots (`operator_ui/`)

| Operator | Verb | Stage | Icon | Start | Step name |
|---|---|---|---|---|---|
| `http_fetch@1` | `op-http-fetch` | Connect | `world-www` | `Protocol` | `fetch_<url stem>` / `fetch_http` |
| `dlt@1` | `op-dlt` | Connect | `braces` | `Protocol` | `fetch_<resource or out stem>` / `fetch_api` |
| `html_link_discover@1` | `op-html-link-discover` | Connect | `link` | `Protocol` | `discover_<url stem>` / `discover_links` |
| `opendal_fetch@1` | `op-opendal-fetch` | Connect | `cloud` | `Protocol` | `fetch_<from stem>` / `fetch_store` |
| `opendal_list@1` | `op-opendal-list` | Connect | `folder` | `Protocol` | `list_<bucket or folder>` / `list_stored_files` |
| `opendal_put@1` | `op-opendal-put` | Publish | `upload` | `RemoteDestination { uri_role: "to", allow_directory: false }` | `send_<from stem>` / `send_file` |

- `http_fetch`: `method` chips clear `body` and `body_file` when returning to `GET`; on `POST`/`PUT`/`PATCH`, a body-source toggle (`None` / `Inline body` / `From file`) enforces `x-at-most-one-of` and draws `body` as a bounded multiline textarea (registered in `multiline_ids` so bare Enter inserts newlines while Cmd+Enter keeps).
- `dlt`: bespoke `auth` widget with mode chips (`None`, `Bearer`, `API key`, `HTTP Basic`, `OAuth2`), single-secret pickers for `bearer` and `api_key`, and grouped credential-set pickers (`GroupTemplate::HttpBasic`, `GroupTemplate::OAuth2ClientCredentials`, `GroupTemplate::Custom`) for `http_basic` and `oauth2_client_credentials`.
- `html_link_discover`: `arc` 972d247 marks `html_link_discover` as `explorer_facing: false` (so `arc::words::of("html_link_discover")` is `None` and `arc operation list --json` omits it, though `arc operation describe`, `check_operator_with`, `arc operator record`, and `arc run` all support it). We add `op-html-link-discover` to `brightfield-keys::operations::all_operator_entries()` with title `"Discover links on a web page"`, update `operator_ui::title` to prefer `arc::words::of` then the registry label for built operators, update `CommandPalette::update_query` in `crates/brightfield-shell/src/overlays.rs` to fall back to `operator_ui::title(op_name)` and `op_name` when `arc::words::of(op_name)` is `None` (so both empty and typed palette queries show `"Discover links on a web page"` and match `"Discover links"` / `"html_link_discover"`), and let `tests/operation_registry.rs` permit `op-html-link-discover` beside arc's explorer-facing list until arc marks it explorer-facing.
- `opendal_fetch`: `from` with **Browse remote...**, `to` inside Protocol folder, `credential` with `allow_http: true`, and `headers` / `headers_env` shown only for `http://` / `https://` URIs (unless already set or faulted).
- `opendal_list`: `from` with **Browse remote...** (folder mode), `to` inside Protocol folder (`.parquet`), `recursive` toggle, `credential` with `allow_http: false`.
- `opendal_put`: starts in Destination modal on Remote, `from` file picker with Protocol asset chips, `to` with **Browse remote...**, `credential` with `allow_http: false`.

### 5. `read-elements` SQL operation form and local preview

- Add `LocalReader::Elements` in `crates/brightfield-engine/src/preview.rs` (`long_name() == "read-elements"`, `function() == "read_text"`). Verify `validate_local_file_model` accepts both the HTML and XML SQL shapes `arc` emits for `read-elements` (`LOAD webbed; CREATE OR REPLACE TABLE ... AS WITH files AS (... FROM read_text('...')) ...`).
- Wire `"read-elements"` in `crates/brightfield-shell/src/generated.rs` (`is_file_read`, `file_read_op`, `read_elements_op`) and `parse_any_generated` (already supports `LOAD webbed;` + `CREATE OR REPLACE TABLE ... AS WITH ...`).
- Register `read-elements` in `crates/brightfield-keys/src/operations.rs` as an unbound Connect-stage operation (`NEEDS_PROTOCOL`, `unbound_entry`, `READ_ELEMENTS_BUILT = true`) and in `crates/brightfield-shell/src/operation_ui/mod.rs` (`OPERATIONS`).
- Implement `crates/brightfield-shell/src/operation_ui/read_elements.rs` (`path`, `format: html | xml` chips clearing `namespaces` on `html`, `rows` XPath field, bounded scrollable `fields` editor with `name` / `path` / optional `type` and `+ Add column`, XML-only bounded scrollable `namespaces` editor with `prefix` / `uri` and `+ Add namespace`, step name `table_elements`).

## Calls made on Hugh's behalf

Each call below is reversible and aligns with existing Brightfield documentation and rulings:

1. **Table-to-store SQL sinks stay in their own parallel workstreams.** `write-file`, `write-delimited`, `write-json`, `write-columnar`, and the other file-writing operations already use `Start::DestinationModal { allow_remote: true }` and `sink_secret.rs` in sibling branches; this branch owns `opendal_put` (file-to-store), the five web/API/storage read & listing operators, and `read-elements`.
2. **`read-elements` is unbound in the Grid keymap.** Every bare letter, shifted letter, and safe Control letter in the Grid context is already assigned; `read-elements` is reachable from the command palette, the Connect ribbon tab, and the Protocol menu, matching the convention adopted for unbound file-writing operations.
3. **`html_link_discover` is registered in Brightfield using its registry title (`"Discover links on a web page"`) without bumping `arc`.** Because `arc` 972d247 already describes, checks, records, and runs `html_link_discover@1` while keeping `explorer_facing: false`, registering it in Brightfield delivers the form immediately and automatically adopts `arc::words` once a later `arc` bump marks it explorer-facing.
4. **`opendal_put` opens the shared Destination modal directly on its Remote tab (`allow_local: false`, `allow_file_servers: true`) and skips the modal when correcting a kept step or editing a saved step.** Because `opendal_put` only writes to remote stores, hiding the Local tab prevents an invalid local destination while still sharing the exact `DestinationModal` and `StorageBrowser` infrastructure.
5. **Picking a saved credential set in the Destination modal for `opendal_fetch`, `opendal_list`, or `opendal_put` writes env-var names into `with.credential.env` and stages explicit `credentials.json` bindings on Save.** Secret values never enter `arcform.yaml`, and no Keychain read occurs while configuring the form.
6. **`read-elements` previews local files and globs through `LocalReader::Elements` (`read_text` + pre-lock `LOAD webbed`)**, matching `read-xml` and `read-log` while leaving remote URLs and `~` paths to Run.
7. **End-to-end test execution scope and prerequisites.** `http_fetch`, `html_link_discover`, `opendal_fetch`, `opendal_list`, and `opendal_put` run fully offline and in-process against loopback `127.0.0.1` HTTP and S3-compatible servers with Keychain `--secrets-stdin` injection. `read-elements` runs locally via DuckDB using the `webbed` community extension (cached once on first use, matching `tests/operation_read_xml.rs`). `dlt` invokes external `uv`, so its `shell` test proves palette discovery, structured auth credential picking, keep, save, manifest content, and explicit Keychain binding without requiring uncached PyPI downloads in isolated runs, and runs `arc run` against a loopback paginated JSON API when `uv` and a cached `dlt` environment are available.
