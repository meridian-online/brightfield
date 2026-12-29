//! Saved database connections, persisted in `databases.json` (mode `0600`)
//! beside `credentials.json`, and the link from each Protocol's `connections:`
//! entry back to its saved database.
//!
//! A [`SavedDatabase`] holds non-secret settings, a reference to a Keychain
//! credential entry in [`CredentialsVault`], and `allow_writing` (off by
//! default); passwords stay out of `databases.json` and `arcform.yaml`
//! (`the_password_is_in_the_keychain_and_in_no_file` in `tests/databases.rs`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use arc::spec::{Connection, ConnectionType, LocalHistory, Manifest, PathPart, SpecEdit};
use serde::{Deserialize, Serialize};

use crate::database_session::{Opening, Sent};
use crate::secrets::{
    canonical_protocol_key, write_atomic_0600, Address, CredentialKind, CredentialsVault, Grant,
    SecretBinding,
};

/// File name inside Brightfield's config directory holding saved databases and
/// per-Protocol database links (zero secret values).
pub const DATABASES_FILE: &str = "databases.json";

/// Schema version recorded in `databases.json`.
pub const DATABASES_SCHEMA_VERSION: u32 = 1;

/// One saved database connection in Brightfield's machine-wide settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedDatabase {
    pub id: String,
    pub name: String,
    pub connection: Connection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
    #[serde(default)]
    pub allow_writing: bool,
}

/// Which saved database backs one `connections.<name>` entry in a Protocol, and
/// the address that connection held when the explorer linked it.
///
/// Stored in `databases.json` beside any password's [`Grant`], so a saved
/// database with no password (such as a SQLite or DuckDB file) still gets
/// `--read-only` when `allow_writing` is off or when its address has changed
/// (`a_database_that_does_not_allow_writing_is_attached_read_only` in
/// `tests/databases.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ProtocolDatabaseUse {
    database_id: String,
    address: Address,
}

fn default_schema_version() -> u32 {
    DATABASES_SCHEMA_VERSION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DatabasesIndex {
    #[serde(default = "default_schema_version")]
    version: u32,
    #[serde(default)]
    entries: Vec<SavedDatabase>,
    #[serde(default)]
    protocol_uses: BTreeMap<PathBuf, BTreeMap<String, ProtocolDatabaseUse>>,
}

impl Default for DatabasesIndex {
    fn default() -> Self {
        Self {
            version: DATABASES_SCHEMA_VERSION,
            entries: Vec::new(),
            protocol_uses: BTreeMap::new(),
        }
    }
}

/// Brightfield's machine-wide list of saved databases (`databases.json`).
#[derive(Debug, Clone)]
pub struct SavedDatabases {
    path: Option<PathBuf>,
    index: DatabasesIndex,
    /// True when `databases.json` failed to load at startup so callers fail
    /// closed rather than treating the unreadable file as an empty store.
    degraded: bool,
}

impl Default for SavedDatabases {
    fn default() -> Self {
        Self::in_memory()
    }
}

/// Default config directory holding `databases.json`.
#[must_use]
pub fn default_databases_dir() -> Option<PathBuf> {
    crate::startup::config_dir()
}

/// Load Brightfield's production saved databases (`databases.json`).
///
/// Fails closed on a corrupt or unreadable file: returns an in-memory store
/// (with no disk path so it cannot overwrite the unreadable file) alongside
/// the error message.
#[must_use]
pub fn load_production_saved_databases() -> (SavedDatabases, Option<String>) {
    let Some(dir) = default_databases_dir() else {
        return (
            SavedDatabases::degraded(),
            Some("Could not locate Brightfield's config directory for databases.json.".into()),
        );
    };
    match SavedDatabases::load(&dir) {
        Ok(dbs) => (dbs, None),
        Err(err) => (SavedDatabases::degraded(), Some(err)),
    }
}

impl SavedDatabases {
    /// Load `databases.json` from `dir`, starting empty if the file does not
    /// exist yet.
    ///
    /// # Errors
    ///
    /// Fails closed when an existing `databases.json` cannot be read, does not
    /// parse as JSON, or carries an unsupported schema version.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join(DATABASES_FILE);
        let index = match std::fs::read_to_string(&path) {
            Ok(raw) => {
                let parsed: DatabasesIndex = serde_json::from_str(&raw).map_err(|e| {
                    format!(
                        "Could not read saved databases from {}: {e}",
                        path.display()
                    )
                })?;
                if parsed.version != DATABASES_SCHEMA_VERSION {
                    return Err(format!(
                        "Unsupported saved databases version {} in {} (expected {}).",
                        parsed.version,
                        path.display(),
                        DATABASES_SCHEMA_VERSION
                    ));
                }
                parsed
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => DatabasesIndex::default(),
            Err(e) => {
                return Err(format!(
                    "Could not read saved databases from {}: {e}",
                    path.display()
                ));
            }
        };
        Ok(Self {
            path: Some(path),
            index,
            degraded: false,
        })
    }

    /// Create an in-memory store with no backing file (for tests and headless
    /// sessions).
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            path: None,
            index: DatabasesIndex::default(),
            degraded: false,
        }
    }

    /// Create an empty fail-closed store representing an unreadable
    /// `databases.json` so ownership checks refuse rather than treating it as
    /// empty (`degraded_databases_json_fails_closed_for_bind_and_resolution_and_reserved_names_test_cleanly`).
    #[must_use]
    pub fn degraded() -> Self {
        Self {
            path: None,
            index: DatabasesIndex::default(),
            degraded: true,
        }
    }

    /// Mark whether this store is in a degraded (unreadable `databases.json`)
    /// state.
    pub fn set_degraded(&mut self, degraded: bool) {
        self.degraded = degraded;
    }

    /// Whether `databases.json` failed to load at startup.
    #[must_use]
    pub const fn is_degraded(&self) -> bool {
        self.degraded
    }

    /// Persist `databases.json` atomically with mode `0600` on Unix.
    ///
    /// # Errors
    ///
    /// Returns an error if creating parent directories, serialising, writing,
    /// or atomically replacing `databases.json` fails.
    pub fn save(&self) -> Result<(), String> {
        let Some(ref path) = self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
        }
        let bytes = serde_json::to_vec_pretty(&self.index)
            .map_err(|e| format!("Could not serialise saved databases: {e}"))?;
        write_atomic_0600(path, &bytes).map_err(|e| e.to_string())
    }

    /// All saved databases in saved order.
    #[must_use]
    pub fn entries(&self) -> &[SavedDatabase] {
        &self.index.entries
    }

    /// Look up one saved database by its opaque `id`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&SavedDatabase> {
        self.index.entries.iter().find(|d| d.id == id)
    }

    /// Whether a saved database owns the Keychain credential entry `entry_id`,
    /// failing closed (`true`) when `databases.json` failed to load at startup
    /// (`degraded_databases_json_fails_closed_for_bind_and_resolution_and_reserved_names_test_cleanly`).
    #[must_use]
    pub fn owns_credential(&self, entry_id: &str) -> bool {
        self.degraded
            || self
                .index
                .entries
                .iter()
                .any(|d| d.credential.as_deref() == Some(entry_id))
    }

    /// Add a saved database and persist `databases.json`. If saving fails,
    /// restores the previous list unchanged (`a_failed_save_puts_the_old_list_back`).
    ///
    /// # Errors
    ///
    /// Returns an error if the name is empty, the connection fails validation,
    /// or persisting `databases.json` fails.
    pub fn add(
        &mut self,
        name: impl Into<String>,
        connection: Connection,
        credential: Option<String>,
        allow_writing: bool,
    ) -> Result<SavedDatabase, String> {
        let name = validate_db_name(&name.into())?;
        let mut cleaned = connection;
        cleaned.credentials.clear();
        cleaned.read_only = None;
        let entry = SavedDatabase {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            connection: cleaned,
            credential,
            allow_writing,
        };
        let prev = self.index.clone();
        self.index.entries.push(entry.clone());
        if let Err(err) = self.save() {
            self.index = prev;
            return Err(err);
        }
        Ok(entry)
    }

    /// Update an existing saved database by `id` and persist `databases.json`,
    /// restoring the previous list if saving fails.
    ///
    /// # Errors
    ///
    /// Returns an error if `id` is unknown, validation fails, or persisting
    /// `databases.json` fails.
    pub fn update(
        &mut self,
        id: &str,
        name: impl Into<String>,
        connection: Connection,
        credential: Option<String>,
        allow_writing: bool,
    ) -> Result<SavedDatabase, String> {
        let name = validate_db_name(&name.into())?;
        let pos = self
            .index
            .entries
            .iter()
            .position(|d| d.id == id)
            .ok_or_else(|| format!("Unknown saved database '{id}'."))?;
        let mut cleaned = connection;
        cleaned.credentials.clear();
        cleaned.read_only = None;

        let prev = self.index.clone();
        let updated = SavedDatabase {
            id: id.to_string(),
            name,
            connection: cleaned,
            credential,
            allow_writing,
        };
        self.index.entries[pos] = updated.clone();
        if let Err(err) = self.save() {
            self.index = prev;
            return Err(err);
        }
        Ok(updated)
    }

    /// Toggle `allow_writing` for saved database `id`, rolling back if saving
    /// fails.
    ///
    /// # Errors
    ///
    /// Returns an error if `id` is unknown or persisting `databases.json` fails.
    pub fn set_allow_writing(&mut self, id: &str, allow_writing: bool) -> Result<(), String> {
        let pos = self
            .index
            .entries
            .iter()
            .position(|d| d.id == id)
            .ok_or_else(|| format!("Unknown saved database '{id}'."))?;
        let prev = self.index.clone();
        self.index.entries[pos].allow_writing = allow_writing;
        if let Err(err) = self.save() {
            self.index = prev;
            return Err(err);
        }
        Ok(())
    }

    /// Remove saved database `id`, rolling back if saving fails.
    ///
    /// Existing Protocol links are kept so linked connections remain attached
    /// read-only until the explorer picks a database again
    /// (`removing_a_linked_database_keeps_read_only_and_withholds_password`).
    ///
    /// # Errors
    ///
    /// Returns an error if persisting `databases.json` fails.
    pub fn remove(&mut self, id: &str) -> Result<bool, String> {
        let Some(pos) = self.index.entries.iter().position(|d| d.id == id) else {
            return Ok(false);
        };
        let prev = self.index.clone();
        self.index.entries.remove(pos);
        if let Err(err) = self.save() {
            self.index = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Writes the `connections:` entry into `dir/arcform.yaml` and records the
    /// grant in `vault` and the link in `databases.json`. Answers the
    /// connection's name in the Protocol.
    ///
    /// Reads no Keychain value; only non-secret metadata from `vault` and
    /// `databases.json`. If writing `arcform.yaml`, binding credentials, or
    /// saving `databases.json` fails, prior state is restored.
    ///
    /// # Errors
    ///
    /// Returns an error if `id` is unknown, `arcform.yaml` cannot be read or
    /// validated, credential binding fails, or `databases.json` cannot be saved.
    pub fn use_in(
        &mut self,
        id: &str,
        dir: &Path,
        vault: &mut CredentialsVault,
        history: &LocalHistory,
    ) -> Result<String, String> {
        self.use_in_with_writer(id, dir, vault, |edits| {
            arc::spec::edit_spec_with_history(dir, edits, history)
                .map(drop)
                .map_err(|e| e.to_string())
        })
    }

    /// Like [`Self::use_in`], using the window's optional [`HistoryStore`](brightfield_protocol::HistoryStore)
    /// so headless windows with no history store do not touch the user's global
    /// history directory.
    ///
    /// # Errors
    ///
    /// Returns an error if `id` is unknown, `arcform.yaml` cannot be read or
    /// validated, credential binding fails, or `databases.json` cannot be saved.
    pub fn use_in_with_history_store(
        &mut self,
        id: &str,
        dir: &Path,
        vault: &mut CredentialsVault,
        history: Option<&brightfield_protocol::HistoryStore>,
    ) -> Result<String, String> {
        self.use_in_with_writer(id, dir, vault, |edits| {
            crate::manifest_edit::write(dir, edits, history)
        })
    }

    fn use_in_with_writer<F>(
        &mut self,
        id: &str,
        dir: &Path,
        vault: &mut CredentialsVault,
        write_edits: F,
    ) -> Result<String, String>
    where
        F: FnOnce(&[arc::spec::SpecEdit]) -> Result<(), String>,
    {
        let saved = self
            .get(id)
            .cloned()
            .ok_or_else(|| format!("Unknown saved database '{id}'."))?;

        let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
        let original_yaml = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("Could not read {}: {e}", manifest_path.display()))?;
        let manifest = Manifest::from_yaml_str(&original_yaml)
            .map_err(|e| format!("Could not load {}: {e}", manifest_path.display()))?;

        let canon_dir = canonical_protocol_key(dir);
        let saved_address = Address::of(&saved.connection);

        // Reuse an existing connection in this Protocol if it is already linked
        // to the same saved database at the same address.
        let existing_conn_name = self.protocol_uses_for(dir).and_then(|map| {
            map.iter().find_map(|(conn_name, u)| {
                if u.database_id == saved.id {
                    manifest
                        .connections
                        .get(conn_name)
                        .filter(|c| Address::of(c) == saved_address)
                        .map(|_| conn_name.clone())
                } else {
                    None
                }
            })
        });
        let reused_connection = existing_conn_name.is_some();

        // Snapshot existing Protocol bindings before mutating so rollback
        // restores them and reuse preserves `allowed_steps`
        // (`use_in_reuse_preserves_allowed_steps_and_restores_prior_bindings_on_failure`).
        let existing_bindings: BTreeMap<String, crate::secrets::SecretBinding> = vault
            .bindings_for_protocol(dir)
            .cloned()
            .unwrap_or_default();

        let (conn_name, written_conn, slot_bindings) = if let Some(name) = existing_conn_name {
            let existing = manifest.connections[&name].clone();
            let bindings = plan_credential_bindings_for_existing(&saved, &existing, vault)?;
            (name, existing, bindings)
        } else {
            let conn_name = unique_connection_name(&saved.name, saved.connection.r#type, &manifest);
            let used_env_vars = declared_env_vars(&manifest);
            let (conn, bindings) =
                build_protocol_connection(&saved, &conn_name, vault, &used_env_vars)?;

            let edits = connection_insert_edits(&original_yaml, &conn_name, &conn)?;
            write_edits(&edits)
                .map_err(|e| format!("Could not add connection '{conn_name}': {e}"))?;

            (conn_name, conn, bindings)
        };

        let conn_address = Address::of(&written_conn);

        // Bind each declared credential variable with this address-pinned Grant.
        let mut newly_bound: Vec<String> = Vec::new();
        for (env_var, entry_id, vault_slot) in &slot_bindings {
            let allowed_steps = if reused_connection {
                existing_bindings
                    .get(env_var)
                    .and_then(|b| b.grant.as_ref())
                    .filter(|g| {
                        g.database == saved.id
                            && g.connection == conn_name
                            && g.address == conn_address
                    })
                    .map(|g| g.allowed_steps.clone())
                    .unwrap_or_default()
            } else {
                BTreeSet::new()
            };
            let grant = Grant {
                database: saved.id.clone(),
                connection: conn_name.clone(),
                address: conn_address.clone(),
                allowed_steps,
            };
            if let Err(err) = vault.bind_protocol_var_with_grant(
                dir,
                env_var.clone(),
                entry_id.clone(),
                vault_slot.clone(),
                grant,
            ) {
                for bound_var in &newly_bound {
                    vault.restore_protocol_binding(
                        dir,
                        bound_var,
                        existing_bindings.get(bound_var).cloned(),
                    );
                }
                if !reused_connection {
                    let _ = std::fs::write(&manifest_path, &original_yaml);
                }
                return Err(format!(
                    "Could not bind credential for '{conn_name}': {err}"
                ));
            }
            newly_bound.push(env_var.clone());
        }

        // Record the database link in `databases.json` so even passwordless
        // databases get `--read-only` when `allow_writing` is off.
        let prev = self.index.clone();
        self.index
            .protocol_uses
            .entry(canon_dir)
            .or_default()
            .insert(
                conn_name.clone(),
                ProtocolDatabaseUse {
                    database_id: saved.id.clone(),
                    address: conn_address,
                },
            );
        if let Err(err) = self.save() {
            self.index = prev;
            for bound_var in &newly_bound {
                vault.restore_protocol_binding(
                    dir,
                    bound_var,
                    existing_bindings.get(bound_var).cloned(),
                );
            }
            if !reused_connection {
                let _ = std::fs::write(&manifest_path, &original_yaml);
            }
            return Err(err);
        }

        Ok(conn_name)
    }

    /// Record or update the link from `(dir, connection)` to saved database `id`
    /// at `address` (used when re-granting a saved database from Secrets for
    /// this run).
    ///
    /// # Errors
    ///
    /// Returns an error if `id` is unknown or persisting `databases.json` fails.
    pub fn record_protocol_use(
        &mut self,
        dir: &Path,
        connection: &str,
        id: &str,
        address: Address,
    ) -> Result<(), String> {
        if self.get(id).is_none() {
            return Err(format!("Unknown saved database '{id}'."));
        }
        let canon_dir = canonical_protocol_key(dir);
        let prev = self.index.clone();
        self.index
            .protocol_uses
            .entry(canon_dir)
            .or_default()
            .insert(
                connection.to_string(),
                ProtocolDatabaseUse {
                    database_id: id.to_string(),
                    address,
                },
            );
        if let Err(err) = self.save() {
            self.index = prev;
            return Err(err);
        }
        Ok(())
    }

    /// Relocate Protocol database links when a staged or moved Protocol folder
    /// changes path.
    ///
    /// # Errors
    ///
    /// Returns an error if persisting `databases.json` fails (rolling back
    /// in-memory state).
    pub fn repoint_protocol_uses(
        &mut self,
        from_dirs: &[&Path],
        to_dir: &Path,
    ) -> Result<bool, String> {
        let to_key = canonical_protocol_key(to_dir);
        let mut keys_to_move: Vec<PathBuf> = Vec::new();
        for &dir in from_dirs {
            for candidate in [canonical_protocol_key(dir), dir.to_path_buf()] {
                if candidate != to_key
                    && self.index.protocol_uses.contains_key(&candidate)
                    && !keys_to_move.contains(&candidate)
                {
                    keys_to_move.push(candidate);
                }
            }
        }
        if keys_to_move.is_empty() {
            return Ok(false);
        }
        let prev = self.index.clone();
        let mut moved = BTreeMap::new();
        for old_key in keys_to_move {
            if let Some(uses) = self.index.protocol_uses.remove(&old_key) {
                moved.extend(uses);
            }
        }
        self.index
            .protocol_uses
            .entry(to_key)
            .or_default()
            .extend(moved);
        if let Err(err) = self.save() {
            self.index = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// The saved database behind a Protocol's connection, with a password or
    /// without one.
    #[must_use]
    pub fn behind(&self, dir: &Path, connection: &str) -> Option<&SavedDatabase> {
        let use_rec = self.protocol_uses_for(dir)?.get(connection)?;
        self.get(&use_rec.database_id)
    }

    /// The connection names in `manifest` that Brightfield must pass
    /// `--read-only <name>` for on Run.
    ///
    /// A connection backed by a saved database is attached read-only whenever:
    /// - its saved database has `allow_writing == false` (or was deleted), OR
    /// - the connection's address in `arcform.yaml` changed from the address
    ///   it was linked at (or differs from the saved database's current address).
    ///
    /// A hand-written connection with no saved database behind it is never
    /// added here, keeping `arcform.yaml`'s own `read_only:` rule.
    #[must_use]
    pub fn read_only_connections_for_run(&self, dir: &Path, manifest: &Manifest) -> Vec<String> {
        let Some(uses) = self.protocol_uses_for(dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (conn_name, conn) in &manifest.connections {
            let Some(use_rec) = uses.get(conn_name) else {
                continue;
            };
            let now = Address::of(conn);
            let allowed = self.get(&use_rec.database_id).is_some_and(|saved| {
                saved.allow_writing
                    && now == use_rec.address
                    && now == Address::of(&saved.connection)
            });
            if !allowed {
                out.push(conn_name.clone());
            }
        }
        out
    }

    fn protocol_uses_for(&self, dir: &Path) -> Option<&BTreeMap<String, ProtocolDatabaseUse>> {
        let canon = canonical_protocol_key(dir);
        self.index
            .protocol_uses
            .get(&canon)
            .or_else(|| self.index.protocol_uses.get(dir))
    }
}

impl SavedDatabase {
    /// Build a [`DatabaseSession`](crate::database_session::DatabaseSession)
    /// [`Opening`] for this saved database, reading its Keychain credentials on
    /// demand for Test connection or browsing.
    ///
    /// # Errors
    ///
    /// Returns an error if the credential entry is missing or Keychain reading
    /// fails.
    pub fn opening(&self, vault: &CredentialsVault) -> Result<Opening, String> {
        let conn_name = connection_slug(&self.name, self.connection.r#type);
        let mut conn = self.connection.clone();
        conn.credentials.clear();
        conn.read_only = Some(true);

        let mut secrets = BTreeMap::new();
        if let Some(cred_id) = self.credential.as_deref() {
            let entry = vault.entry(cred_id).ok_or_else(|| {
                "The saved credentials for this database could not be found.".to_string()
            })?;
            for (arc_slot, vault_slot) in credential_slots_for_type(self.connection.r#type, entry) {
                let env_var = format!("{conn_name}_{arc_slot}").to_ascii_uppercase();
                if let Some(val) = vault
                    .read_secret_value(cred_id, vault_slot.as_deref())
                    .map_err(|e| format!("Could not read saved credentials: {e}"))?
                {
                    if !val.trim().is_empty() {
                        conn.credentials
                            .insert(arc_slot.to_string(), env_var.clone());
                        secrets.insert(
                            env_var,
                            Sent {
                                value: val.as_str().to_string(),
                                from: SecretBinding {
                                    entry_id: cred_id.to_string(),
                                    slot: vault_slot,
                                    grant: None,
                                },
                            },
                        );
                    }
                }
            }
        }

        let mut connections = BTreeMap::new();
        connections.insert(conn_name, conn);
        Ok(Opening {
            connections,
            secrets,
            protocol: None,
            dir: None,
        })
    }
}

/// Whether `host` refers to this Mac (`localhost`, `127.0.0.1`, `::1`, or a
/// Unix socket path), where encryption is optional by default.
#[must_use]
pub fn is_local_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    h.is_empty()
        || h == "localhost"
        || h == "127.0.0.1"
        || h == "::1"
        || h == "[::1]"
        || h.starts_with('/')
}

/// Apply Brightfield's encryption default for `connection` when `require_encryption`
/// is set on a non-local host: Postgres `sslmode: require`, MySQL
/// `ssl_mode: REQUIRED`.
pub fn apply_encryption_option(connection: &mut Connection, require_encryption: bool) {
    match connection.r#type {
        ConnectionType::Postgres => {
            if require_encryption {
                connection
                    .options
                    .entry("sslmode".to_string())
                    .or_insert_with(|| "require".to_string());
                if matches!(
                    connection.options.get("sslmode").map(String::as_str),
                    Some("disable" | "allow" | "prefer" | "")
                ) {
                    connection
                        .options
                        .insert("sslmode".to_string(), "require".to_string());
                }
            } else {
                connection.options.remove("sslmode");
            }
        }
        ConnectionType::Mysql => {
            if require_encryption {
                connection
                    .options
                    .entry("ssl_mode".to_string())
                    .or_insert_with(|| "REQUIRED".to_string());
                if matches!(
                    connection
                        .options
                        .get("ssl_mode")
                        .map(|s| s.to_ascii_uppercase())
                        .as_deref(),
                    Some("DISABLED" | "PREFERRED" | "")
                ) {
                    connection
                        .options
                        .insert("ssl_mode".to_string(), "REQUIRED".to_string());
                }
            } else {
                connection.options.remove("ssl_mode");
            }
        }
        _ => {}
    }
}

/// Valid `arc` credential slots for `kind`, matching `arc/src/connection.rs`.
#[must_use]
pub const fn arc_credential_slots(kind: ConnectionType) -> &'static [&'static str] {
    match kind {
        ConnectionType::Postgres => &["user", "password", "oauth_token"],
        ConnectionType::Mysql => &["user", "password"],
        ConnectionType::Sqlite | ConnectionType::Duckdb => &[],
        ConnectionType::Ducklake | ConnectionType::Athena | ConnectionType::Redshift => {
            &["key_id", "secret", "session_token"]
        }
        ConnectionType::Motherduck => &["token"],
        ConnectionType::Bigquery => &["service_account_path", "service_account_json"],
        ConnectionType::Snowflake => &[
            "user",
            "password",
            "private_key",
            "private_key_password",
            "token",
        ],
    }
}

/// Map a saved credential slot name (including legacy template names such as
/// `username` and `credentials_json`) to the slot name `arc` expects for `kind`.
#[must_use]
pub fn map_to_arc_slot(kind: ConnectionType, cred_slot: &str) -> Option<&'static str> {
    let normalised = match cred_slot {
        "username" | "user" => "user",
        "credentials_json" | "service_account_json" => "service_account_json",
        other => other,
    };
    arc_credential_slots(kind)
        .iter()
        .copied()
        .find(|&allowed| allowed == normalised)
}

/// Pairs of `(arc_slot_name, vault_slot_name)` from `entry` that apply to
/// `kind`, in deterministic order.
#[must_use]
pub fn credential_slots_for_type(
    kind: ConnectionType,
    entry: &crate::secrets::CredentialEntry,
) -> Vec<(&'static str, Option<String>)> {
    match &entry.kind {
        CredentialKind::Single { .. } => {
            let primary = match kind {
                ConnectionType::Postgres | ConnectionType::Mysql | ConnectionType::Snowflake => {
                    Some("password")
                }
                ConnectionType::Motherduck => Some("token"),
                ConnectionType::Bigquery => Some("service_account_json"),
                ConnectionType::Ducklake | ConnectionType::Athena | ConnectionType::Redshift => {
                    Some("secret")
                }
                ConnectionType::Sqlite | ConnectionType::Duckdb => None,
            };
            primary.into_iter().map(|s| (s, None)).collect()
        }
        CredentialKind::Group { slots, .. } => {
            let mut seen = BTreeSet::new();
            let mut pairs = Vec::new();
            // Emit in arc's canonical slot order (`user` before `password`, etc.).
            for &arc_slot in arc_credential_slots(kind) {
                // Prefer exact arc slot name (`user`, `service_account_json`), then
                // legacy template alias (`username`, `credentials_json`).
                let vault_slot = if slots.contains_key(arc_slot) {
                    Some(arc_slot.to_string())
                } else {
                    slots
                        .keys()
                        .find(|k| map_to_arc_slot(kind, k) == Some(arc_slot))
                        .cloned()
                };
                if let Some(vs) = vault_slot {
                    if seen.insert(arc_slot) {
                        pairs.push((arc_slot, Some(vs)));
                    }
                }
            }
            pairs
        }
    }
}

/// Turn a saved database display name into an `arc` connection name matching
/// `[a-z][a-z0-9_]*` and avoiding DuckDB/arc reserved catalog names.
#[must_use]
pub fn connection_slug(name: &str, kind: ConnectionType) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_');
    let slug = if out.starts_with(|c: char| c.is_ascii_lowercase()) {
        out.to_string()
    } else if out.is_empty() {
        kind.canonical_name().to_string()
    } else {
        format!("{}_{out}", kind.canonical_name())
    };
    if RESERVED_CONNECTION_NAMES.contains(&slug.as_str()) {
        format!("{slug}_db")
    } else {
        slug
    }
}

const RESERVED_CONNECTION_NAMES: &[&str] = &["memory", "temp", "system", "main"];

fn unique_connection_name(name: &str, kind: ConnectionType, manifest: &Manifest) -> String {
    let base = connection_slug(name, kind);
    let is_taken = |candidate: &str| {
        RESERVED_CONNECTION_NAMES.contains(&candidate)
            || candidate == manifest.name
            || manifest.connections.contains_key(candidate)
            || manifest.secrets.contains_key(candidate)
    };
    if !is_taken(&base) {
        return base;
    }
    for n in 2.. {
        let candidate = format!("{base}_{n}");
        if !is_taken(&candidate) {
            return candidate;
        }
    }
    unreachable!("unbounded suffix range")
}

fn declared_env_vars(manifest: &Manifest) -> BTreeSet<String> {
    arc::spec::required_secrets(manifest)
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.env_var)
        .collect()
}

type PlannedBinding = (String, String, Option<String>);

fn build_protocol_connection(
    saved: &SavedDatabase,
    conn_name: &str,
    vault: &CredentialsVault,
    used_env_vars: &BTreeSet<String>,
) -> Result<(Connection, Vec<PlannedBinding>), String> {
    let mut conn = saved.connection.clone();
    conn.credentials.clear();
    conn.read_only = None;

    let mut bindings = Vec::new();
    if let Some(cred_id) = saved.credential.as_deref() {
        let entry = vault.entry(cred_id).ok_or_else(|| {
            format!(
                "Saved credentials for '{}' could not be found in Keychain index.",
                saved.name
            )
        })?;
        for (arc_slot, vault_slot) in credential_slots_for_type(saved.connection.r#type, entry) {
            let base_var = format!("{conn_name}_{arc_slot}").to_ascii_uppercase();
            let env_var = if !used_env_vars.contains(&base_var) {
                base_var
            } else {
                let mut chosen = base_var.clone();
                for n in 2.. {
                    let cand = format!("{base_var}_{n}");
                    if !used_env_vars.contains(&cand) {
                        chosen = cand;
                        break;
                    }
                }
                chosen
            };
            conn.credentials
                .insert(arc_slot.to_string(), env_var.clone());
            bindings.push((env_var, cred_id.to_string(), vault_slot));
        }
    }
    Ok((conn, bindings))
}

fn plan_credential_bindings_for_existing(
    saved: &SavedDatabase,
    existing: &Connection,
    vault: &CredentialsVault,
) -> Result<Vec<PlannedBinding>, String> {
    let Some(cred_id) = saved.credential.as_deref() else {
        return Ok(Vec::new());
    };
    let entry = vault.entry(cred_id).ok_or_else(|| {
        format!(
            "Saved credentials for '{}' could not be found in Keychain index.",
            saved.name
        )
    })?;
    let slot_map: BTreeMap<&'static str, Option<String>> =
        credential_slots_for_type(saved.connection.r#type, entry)
            .into_iter()
            .collect();
    let mut out = Vec::new();
    for (arc_slot, env_var) in &existing.credentials {
        if let Some(vault_slot) = slot_map.get(arc_slot.as_str()) {
            out.push((env_var.clone(), cred_id.to_string(), vault_slot.clone()));
        }
    }
    Ok(out)
}

fn format_connection_block(conn: &Connection, indent: usize) -> Result<String, String> {
    let yaml = serde_yaml::to_string(conn)
        .map_err(|e| format!("Could not format connection as YAML: {e}"))?;
    let pad = " ".repeat(indent);
    let mut out = String::new();
    for line in yaml.lines() {
        out.push('\n');
        if !line.is_empty() {
            out.push_str(&pad);
            out.push_str(line);
        }
    }
    Ok(out)
}

/// Build [`SpecEdit`]s to insert `connections.<conn_name>` into `original_yaml`
/// without disturbing existing comments or unrelated keys.
fn connection_insert_edits(
    original_yaml: &str,
    conn_name: &str,
    conn: &Connection,
) -> Result<Vec<SpecEdit>, String> {
    let connections_path = vec![PathPart::Key("connections".to_string())];
    let entry_path = vec![
        PathPart::Key("connections".to_string()),
        PathPart::Key(conn_name.to_string()),
    ];
    let parsed: serde_yaml::Value = serde_yaml::from_str(original_yaml)
        .map_err(|e| format!("Could not parse arcform.yaml: {e}"))?;
    let existing_connections = parsed
        .as_mapping()
        .and_then(|m| m.get(serde_yaml::Value::String("connections".to_string())));

    match existing_connections {
        None => {
            let block = format_connection_block(conn, 4)?;
            Ok(vec![
                SpecEdit::Add {
                    path: Vec::new(),
                    key: "connections".to_string(),
                    value: String::new(),
                },
                SpecEdit::Add {
                    path: connections_path,
                    key: conn_name.to_string(),
                    value: String::new(),
                },
                SpecEdit::Replace {
                    path: entry_path,
                    value: block,
                },
            ])
        }
        Some(serde_yaml::Value::Null) => {
            let block = format_connection_block(conn, 4)?;
            Ok(vec![SpecEdit::Replace {
                path: connections_path,
                value: format!("\n  {conn_name}:{block}"),
            }])
        }
        Some(serde_yaml::Value::Mapping(map)) if map.is_empty() => {
            // Handles flow `{}` or empty mapping cleanly.
            let block = format_connection_block(conn, 4)?;
            Ok(vec![SpecEdit::Replace {
                path: connections_path,
                value: format!("\n  {conn_name}:{block}"),
            }])
        }
        Some(serde_yaml::Value::Mapping(_)) => {
            let child_indent = connections_child_indent(original_yaml).unwrap_or(2);
            let block = format_connection_block(conn, child_indent + 2)?;
            Ok(vec![
                SpecEdit::Add {
                    path: connections_path,
                    key: conn_name.to_string(),
                    value: String::new(),
                },
                SpecEdit::Replace {
                    path: entry_path,
                    value: block,
                },
            ])
        }
        Some(_) => Err("The connections section in arcform.yaml is not a mapping.".to_string()),
    }
}

/// Detect the indentation (in spaces) of the first existing entry under the
/// top-level `connections:` block in `yaml`, so newly spliced connection fields
/// indent two spaces deeper than sibling connection keys even in 4-space files.
fn connections_child_indent(yaml: &str) -> Option<usize> {
    let mut lines = yaml.lines();
    let mut base_indent = None;
    for line in &mut lines {
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if indent == 0 && (trimmed == "connections:" || trimmed.starts_with("connections: ")) {
            base_indent = Some(indent);
            break;
        }
    }
    let base = base_indent?;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent <= base {
            return None;
        }
        return Some(indent);
    }
    None
}

fn validate_db_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Give this database a name.".to_string());
    }
    Ok(trimmed.to_string())
}
