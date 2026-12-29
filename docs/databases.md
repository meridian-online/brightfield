# Saved databases and connection grants

Brightfield keeps a machine-wide list of saved database connections (`databases.json`, mode `0600` beside `credentials.json`) so an explorer can add a database once, test it, keep its password in macOS Keychain, and attach it to any Protocol without repeating credentials or writing secrets to disk. Read this before changing `databases.rs`, `database_form.rs`, `connection_string.rs`, database grants (`Grant`, `Address`, `Withheld`, `withheld`) in `secrets.rs`, or how Runs enforce `--read-only`.

## Saved databases (`databases.json`)

Each [`SavedDatabase`](../crates/brightfield-shell/src/databases.rs) holds an opaque `id`, a display `name`, its non-secret `arc::spec::Connection` settings (`type`, `host`, `port`, `database`, `schema`, `path`, `options`), an optional `credential` ID pointing to an entry in `CredentialsVault` (`credentials.json` + macOS Keychain), and `allow_writing`, which defaults to `false`.

- **Atomic writes with rollback.** Every mutation persists `databases.json` atomically at mode `0600` via `secrets::write_atomic_0600` (which names its temporary file after the target filename). If saving `databases.json` fails, the previous list is restored unchanged and any newly created Keychain entry from the form is removed.
- **Deleting a saved database.** Removing a saved database removes its owned Keychain credential (when no other saved database references it), keeps its `protocol_uses` links so previously linked connections remain attached read-only on Run, and withholds any remaining grant (`Withheld::NoGrant`) until the explorer chooses a database again.
- **Zero secret values on disk.** Passwords and service-account keys live only in Keychain behind `SecretStore`, never in `databases.json`, `credentials.json`, or `arcform.yaml`.
- **Encryption by default.** For any Postgres or MySQL host other than this machine (`localhost`, `127.0.0.1`, `::1`, or a Unix socket path), encryption is on by default (`sslmode: require` for Postgres, `ssl_mode: REQUIRED` for MySQL) unless the explorer explicitly turns it off.

## Add database form and connection strings

`database_form.rs` renders the Add / Edit database form, opened from **Credentials -> Saved databases -> Add database…** (and from **Secrets for this run -> Add database…** when a connection needs a saved database):

- **Type picker and editions.** Postgres, MySQL, SQLite, and DuckDB are available in both editions. BigQuery and Snowflake require Brightfield Studio and appear greyed out with `"Brightfield Studio"` in the managed App Store edition.
- **Read-only account advice.** For Postgres and MySQL, the form recommends a read-only database account unless the explorer plans to allow writing.
- **Pasting a connection string.** `connection_string::parse` (and `parse_fields`) parses `postgres://`, `postgresql://`, `mysql://`, `mysql2://`, `sqlite://`, `duckdb://`, libpq `key=value` strings, and recognises SQL Server (`Server=...;...`) and MongoDB (`mongodb://`, `mongodb+srv://`) syntax. Percent-encoded passwords are decoded directly into the form's `Zeroizing` password field, the paste buffer is cleared immediately, stricter TLS options (`sslmode: verify-full`, `ssl_mode: VERIFY_CA`, `ssl_ca`, `connect_timeout`) survive paste, save, and edit, and error messages never echo raw credentials.
- **Test connection.** Starts a read-only `DatabaseSession` (`arc database serve`), asks for `tables`, and reports either how many tables it found (`Connected. Found 12 tables.`) or a single secret-scrubbed failure sentence, closing the session as soon as it answers.

## Using a saved database in a Protocol

`SavedDatabases::use_in` (and the **Use in this Protocol** button on each row of **Credentials -> Saved databases** when a Protocol is open) links a saved database to a Protocol folder:

- Splices a `connections.<name>:` entry into `arcform.yaml` through `arc::spec::edit_spec_with_history`, preserving comments and formatting.
- Maps the saved credential set's slots to `arc`'s slot names (`username` to `user`, `credentials_json` to `service_account_json`), declaring logical environment variable names `<CONNECTION>_<SLOT>` (such as `SHOP_DB_USER` and `SHOP_DB_PASSWORD`) without reading Keychain values.
- Records an address- and connection-pinned `Grant` on each variable's `SecretBinding` in `credentials.json`.
- Records the link from `(protocol_dir, connection_name)` to `(database_id, address)` in `databases.json` (`protocol_uses`), so even a passwordless saved database (such as a SQLite or DuckDB file) is tracked by `SavedDatabases::behind`.

## Address- and consumer-pinned grants

`secrets::withheld` checks every bound variable before `secret_check::is_bound`, `secret_check::open_status`, the Credentials sheet, the Run gate, and `CredentialsVault::resolve_bound_secrets_for_run` treat a secret as supplied or read Keychain:

- **One address (`Address::of`).** A `Grant` pins every setting on `Connection` that can redirect a password or weaken transport security: database type, lowercased host, port (with the usual default port filled in: `5432` for Postgres, `3306` for MySQL, `5439` for Redshift), database, file path, and all options except `role`, `warehouse`, and `connect_timeout`. Five settings that cannot redirect a password (`schema`, `role`, `warehouse`, `connect_timeout`, `read_only`) and host/SSL-mode letter case do not break the grant. Changing host, port, database, type, turning encryption off, or lowering `sslmode` withholds the password (`Withheld::AddressChanged`) with zero Keychain reads and makes Run open **Secrets for this run**.
- **One connection (`Withheld::AlsoReadBy`).** `withheld` inspects every consumer returned by `arc::spec::required_secrets` across connections, top-level `secrets:`, steps (`command:`, SQL, `uv` and other operators), lifecycle hooks, and `notify:`. Non-connection readers withhold the password until the explorer explicitly allows that reader by name in `allowed_steps`; another database connection cannot share a saved database password via `allowed_steps` and must use its own variable or saved database.
- **No silent bypass (`Withheld::NoGrant`).** A database connection credential bound without going through Add database (no `Grant`), or a Keychain credential owned by a saved database bound to another step without a `Grant`, is withheld too.
- **SQL isolation.** `arc` delivers `--secrets-stdin` credentials only to the connection prelude and drops temporary connection secrets right after `ATTACH`, so DuckDB SQL (`getenv('SHOP_DB_PASSWORD')`) cannot read a saved database password.

## Read-only enforcement on Run

Writing to a saved database requires both sides: `read_only: false` on the connection in `arcform.yaml` and **Allow writing** enabled on the saved database in `databases.json`.

- Before spawning `arc run`, `window/run.rs` and `window/model_pane.rs` ask `MeridianApp::read_only_connections_for` which connections in the manifest have a saved database link whose saved database has `allow_writing` off, was deleted, or whose address has changed since it was linked. If `databases.json` could not be loaded at startup, every connection in the manifest is attached read-only and a warning banner names the load error.
- Brightfield passes `--read-only <name>` to `arc run` for every such connection, whether or not the database has a password. `arc` enforces read-only attachment over every step and operator for that connection.
- A hand-written connection with no saved database behind it (`behind` returns `None`) is left to `arcform.yaml`'s own `read_only:` rule once the Protocol is trusted (when `databases.json` loaded cleanly or does not exist yet).
