# Implementation Plan: Web Fetch, REST API, Cloud Storage, and Store-Writing Forms

Spec: `docs/superpowers/specs/2026-12-26-web-api-and-storage-forms-design.md`

## Task Dependency Order

- Task 1 (shared credential & remote-destination infrastructure) -> unlocks Tasks 2 and 3.
- Tasks 2, 3, and 4 are independent once Task 1 lands (Task 4 is fully independent of Task 1).
- Task 5 (end-to-end window tests for all seven forms) depends on Tasks 2, 3, and 4.
- Task 6 (docs fold, changelog, cleanup, full verification, PR gate & review) depends on Task 5.

## Task 1: Shared operator credential, secret-pick, and remote-destination infrastructure

**Files:**
- `crates/brightfield-shell/src/operator_ui/mod.rs`
- `crates/brightfield-shell/src/operator_ui/web_creds.rs` (new)
- `crates/brightfield-shell/src/operator_form.rs`
- `crates/brightfield-shell/src/destination_picker.rs`
- `crates/brightfield-shell/src/window/destination.rs`
- `crates/brightfield-shell/src/window/operation_host.rs`
- `crates/brightfield-shell/src/window/credentials_state.rs`

**Work:**
1. Add `GroupCandidate` and `OperatorStart::RemoteDestination { uri_role, allow_directory }` to `operator_ui/mod.rs`, and expose `group_candidates`, `nested_faults` (matching `with.<key>`, `with.<key>.*`, and `with.<key>[*]`), and `multiline_ids` on `OperatorFieldCx`.
2. Update `MakingOperator::sync_vault` to populate `group_candidates` from `CredentialsVault` metadata (zero Keychain reads) and retain valid single and group `secret_picks`; update `MakingOperator::to_operator_step` to validate staged `secret_picks` against env-var names referenced anywhere in `draft.with` (top-level strings, `auth.*`, `credential.env.*`, `headers_env.*`).
3. Wire `PickerAction::NewSet { template }` in `window/operation_host.rs` to `MeridianApp::open_credentials_adding_group(ctx, template)` in `window/credentials_state.rs`.
4. Extend `DestinationOptions` with `allow_local: bool`, `allow_file_servers: bool`, `pick_existing_folder: bool`, and `modal_title: Option<&'static str>`. Update `DestinationModal::new`, `show_layer`, `holding`, `compose_remote`, `browse_remote`, and `enter_hint` so remote-only modals open on `StorageLayer::Remote`, existing-folder pickers accept empty `name` without seeding `step_name`, file-server/HTTP URIs stay on the Remote layer and skip `arc storage ls`, and `ask_destination_of_operator` passes the form's current credential-group ID into `holding`. Add `destination_picker::operator_remote_field`, wire `OperatorStart::RemoteDestination`, and make `take_remote_destination` apply both the URI and any chosen credential group (`with.credential` + staged `secret_picks`).
5. Create `operator_ui/web_creds.rs` with `draw_headers_env_widget`, `draw_store_credential_widget`, and `apply_store_credential_group` (rendering nested faults inline beside each offending row/slot), plus unit tests proving schema validity via `arc::spec::check_operator_with`, zero Keychain reads on sync/draw, and clean env-var binding preservation.

**Verification:**
- `cargo nextest run -p brightfield-shell --lib operator_ui:: operator_form:: destination_picker::` (all unit tests pass)
- `cargo nextest run -p brightfield-shell --test shell operator_form_flow:: destination_picker::` (existing flows stay green)

## Task 2: `http_fetch`, `html_link_discover`, and `dlt` operator slots

**Files:**
- `crates/brightfield-keys/src/operations.rs`
- `crates/brightfield-keys/src/registry.rs`
- `crates/brightfield-shell/src/overlays.rs`
- `crates/brightfield-shell/src/operator_ui/mod.rs`
- `crates/brightfield-shell/src/operator_ui/http_fetch.rs` (new)
- `crates/brightfield-shell/src/operator_ui/html_link_discover.rs` (new)
- `crates/brightfield-shell/src/operator_ui/dlt.rs` (new)
- `crates/brightfield-shell/tests/operation_registry.rs`
- `crates/brightfield-shell/tests/palette_words.rs`
- `crates/brightfield-shell/tests/operator_form_flow.rs`
- `crates/brightfield-shell/tests/overlay_wiring.rs`

**Work:**
1. Implement `http_fetch.rs` (`GET`/`POST`/`PUT`/`PATCH` method chips, mutually exclusive `body`/`body_file` hidden on `GET`, multiline `body` registered in `multiline_ids`, inside-Protocol `out`, `headers_env` via `web_creds::draw_headers_env_widget`, `fetch_<stem>` step name).
2. Implement `html_link_discover.rs` (`url`, `pattern`, inside-Protocol `out`, `headers_env` via `web_creds::draw_headers_env_widget`, `discover_<stem>` step name).
3. Implement `dlt.rs` (`source` YAML editor with Insert example, inside-Protocol `.jsonl` `out`, structured `auth` widget supporting `bearer`, `api_key`, `http_basic`, and `oauth2_client_credentials` bound to saved single secrets or `HttpBasic` / `OAuth2ClientCredentials` / `Custom` groups, `fetch_<resource>` step name).
4. Flip `OP_HTTP_FETCH_BUILT = true` and `OP_DLT_BUILT = true`, add `OP_HTML_LINK_DISCOVER_BUILT = true` (`op-html-link-discover`, `"Discover links on a web page"`), add `"HTTP"`, `"REST"`, and `"API"` to the sentence-case acronym allowlist in `crates/brightfield-keys/src/registry.rs`, register all three in `operator_ui::OPERATORS`, update `operator_ui::title` and `CommandPalette::update_query` in `crates/brightfield-shell/src/overlays.rs` so `op-html-link-discover` displays its title and ranks cleanly on empty and typed queries, and update the existing registry/palette/flow/overlay tests that previously assumed `http_fetch` or `dlt` were unbuilt.

**Verification:**
- `cargo nextest run -p brightfield-keys`
- `cargo nextest run -p brightfield-shell --lib operator_ui::`
- `cargo nextest run -p brightfield-shell --test shell operation_registry:: palette_words:: operator_form_flow:: overlay_wiring::`

## Task 3: `opendal_fetch`, `opendal_list`, and `opendal_put` operator slots

**Files:**
- `crates/brightfield-keys/src/operations.rs`
- `crates/brightfield-shell/src/operator_ui/mod.rs`
- `crates/brightfield-shell/src/operator_ui/opendal_fetch.rs` (new)
- `crates/brightfield-shell/src/operator_ui/opendal_list.rs` (new)
- `crates/brightfield-shell/src/operator_ui/opendal_put.rs` (new)
- `crates/brightfield-shell/tests/palette_words.rs`
- `crates/brightfield-shell/tests/operation_registry.rs`

**Work:**
1. Implement `opendal_fetch.rs` (`from` with `operator_remote_field`, inside-Protocol `to`, `credential` with `allow_http = true`, conditional `headers`/`headers_env` for HTTP/HTTPS, `fetch_<stem>` step name).
2. Implement `opendal_list.rs` (`from` with `operator_remote_field` in folder mode, inside-Protocol `.parquet` `to`, `recursive` toggle, `credential` with `allow_http = false`, `list_<bucket_or_folder>` step name).
3. Implement `opendal_put.rs` (`Stage::Publish`, `OperatorStart::RemoteDestination { uri_role: "to", allow_directory: false }`, local `from` file input with asset quick-pick chips, `to` with `operator_remote_field`, `credential` with `allow_http = false`, `send_<stem>` step name).
4. Flip `OP_OPENDAL_FETCH_BUILT`, `OP_OPENDAL_LIST_BUILT`, and `OP_OPENDAL_PUT_BUILT` to `true` in `brightfield-keys/src/operations.rs` and register all three in `operator_ui::OPERATORS`.

**Verification:**
- `cargo nextest run -p brightfield-keys`
- `cargo nextest run -p brightfield-shell --lib operator_ui::`
- `cargo nextest run -p brightfield-shell --test shell operation_registry:: palette_words:: overlay_wiring::`

## Task 4: `read-elements` SQL operation form and local preview

**Files:**
- `crates/brightfield-engine/src/preview.rs`
- `crates/brightfield-keys/src/operations.rs`
- `crates/brightfield-keys/src/menus.rs`
- `crates/brightfield-keys/src/registry.rs`
- `crates/brightfield-shell/src/generated.rs`
- `crates/brightfield-shell/src/operation_ui/mod.rs`
- `crates/brightfield-shell/src/operation_ui/read_elements.rs` (new)
- `crates/brightfield-shell/tests/operation_registry.rs`

**Work:**
1. Add `LocalReader::Elements` (`read-elements` -> `read_text`) in `brightfield-engine/src/preview.rs` and verify AST validation accepts `arc`'s HTML and XML `read-elements` models.
2. Wire `"read-elements"` in `generated.rs` (`is_file_read`, `file_read_op`, `read_elements_op`) with unit tests verifying both HTML and XML arc models parse and resolve local paths vs URLs.
3. Add `unbound_entry` and `READ_ELEMENTS_BUILT = true` in `crates/brightfield-keys/src/operations.rs` under `Stage::Connect` with `NEEDS_PROTOCOL`, updating `an_operations_verb_is_its_long_name_and_writes_nothing` to check `scores.is_some() == entry.is_bound()`, adding `"HTML"` to the acronym allowlist in `crates/brightfield-keys/src/registry.rs`, and updating `every_menu_command_is_a_built_verb_with_a_key` in `crates/brightfield-keys/src/menus.rs` so intentionally unbound built operations are allowed on the menu bar alongside operators.
4. Implement `operation_ui/read_elements.rs` (`path`, `format: html | xml`, `rows`, bounded scrollable `fields` list, XML-only bounded scrollable `namespaces` list, `table_elements` name rule) and register it in `operation_ui::OPERATIONS`.

**Verification:**
- `cargo nextest run -p brightfield-engine preview::`
- `cargo nextest run -p brightfield-keys`
- `cargo nextest run -p brightfield-shell --lib generated:: operation_ui::read_elements::`
- `cargo nextest run -p brightfield-shell --test shell operation_registry:: operation_availability:: overlay_wiring::`

## Task 5: End-to-end window tests for all seven forms

**Files:**
- `crates/brightfield-shell/tests/operator_web_and_storage_slots.rs` (new)
- `crates/brightfield-shell/tests/operation_read_elements.rs` (new)
- `crates/brightfield-shell/tests/shell.rs`

**Work:**
1. Write `operator_web_and_storage_slots.rs` with local `127.0.0.1` HTTP and S3-compatible test servers and `MemorySecretStore` covering every operator form end to end from the command palette through keep, save, Keychain binding verification, and `arc run`:
   - `http_fetch`: GET download and POST with body + bound `headers_env` secret verified on the loopback server.
   - `html_link_discover`: discovers matching links from a loopback HTML index page and writes the URL list.
   - `dlt`: configures `source` + Bearer auth bound to a saved Keychain secret, keeps, saves (`arcform.yaml` + `credentials.json` explicit binding), and runs against a loopback paginated JSON REST API when `uv` and a cached `dlt` environment are available (avoiding uncached PyPI downloads in isolated runs).
   - `opendal_fetch`, `opendal_list`, and `opendal_put`: exercises `opendal_put`'s Destination modal start (picking remote address + saved S3 credential set) and runs all three fully offline against a loopback S3-compatible server using `--secrets-stdin`, verifying uploaded bytes, downloaded bytes, and listed Parquet rows.
2. Write `operation_read_elements.rs` covering `read-elements` from the command palette over both HTML and XML local fixtures: live preview, field editing, namespace clearing on HTML switch, keep, save, reopen, and `arc run` reading back extracted DuckDB table rows (using the `webbed` community extension cached by DuckDB, matching `tests/operation_read_xml.rs`).
3. Register both files in `crates/brightfield-shell/tests/shell.rs`.

**Verification:**
- `cargo nextest run -p brightfield-shell --test shell operator_web_and_storage_slots:: operation_read_elements::`

## Task 6: Fold docs, add changelog entry, remove spec/plan, full checks, and PR readiness

**Files:**
- `docs/operation-forms.md`
- `docs/palette-search.md`
- `docs/secrets.md`
- `changelog.d/web-api-and-storage-forms.md` (new)
- Delete `docs/superpowers/specs/2026-12-26-web-api-and-storage-forms-design.md`
- Delete `docs/superpowers/plans/2026-12-26-web-api-and-storage-forms.md`

**Work:**
1. Fold the design and reversible calls into `docs/operation-forms.md`, `docs/palette-search.md`, and `docs/secrets.md`, and add `changelog.d/web-api-and-storage-forms.md`.
2. Delete the temporary spec and plan files before calling the branch ready.
3. Run quick checks (`cargo xtask ci --step fmt`, `--step clippy`, `--step comment-citations`, `--step shell-test-suites`, `--step changelog-entries`) and touched test suites.
4. Push, open the pull request, run `cargo xtask gate <pr>` and `roborev review --branch --wait`, address any Medium+ findings, and wait for `gh pr checks <pr> --watch` to turn green.
