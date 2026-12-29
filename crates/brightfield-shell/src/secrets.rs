//! Local credential vault, macOS Keychain backend, and explicit per-Protocol secret bindings.
//!
//! Brightfield's main application process alone owns macOS Keychain access behind [`SecretStore`],
//! so both the full and Mac App Store editions work identically with zero helper entitlements.
//! Non-secret credential metadata and explicit per-Protocol bindings live in `credentials.json`
//! (mode `0600`) inside Brightfield's config directory; secret values are never written to disk
//! or to `arcform.yaml`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// macOS Keychain service name under which Brightfield stores opaque credential items.
pub const KEYCHAIN_SERVICE: &str = "online.meridian.brightfield.secrets";

/// File name inside Brightfield's config directory holding non-secret credential metadata and
/// explicit per-Protocol secret bindings.
pub const CREDENTIALS_FILE: &str = "credentials.json";

/// Schema version recorded in [`CredentialsIndex`].
pub const CREDENTIALS_SCHEMA_VERSION: u32 = 1;

/// Errors returned by [`SecretStore`] and [`CredentialsVault`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretStoreError {
    /// No OS secret store is available on this platform.
    Unavailable(String),
    /// The underlying secret store backend returned an error.
    Backend(String),
    /// Filesystem I/O failed while reading or writing the metadata index.
    Io(String),
    /// `credentials.json` could not be parsed or had an unsupported format.
    InvalidFormat(String),
    /// The referenced credential entry or slot does not exist.
    NotFound(String),
    /// A caller supplied an empty label, invalid env-var name, or invalid slot specification.
    InvalidArgument(String),
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(msg)
            | Self::Backend(msg)
            | Self::Io(msg)
            | Self::InvalidFormat(msg)
            | Self::NotFound(msg)
            | Self::InvalidArgument(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for SecretStoreError {}

/// Internal secret storage seam implemented by [`MacKeychainStore`] in production and
/// [`MemorySecretStore`] in tests.
pub trait SecretStore: Send + Sync {
    /// Read the secret value stored under `item_id`, or `Ok(None)` when absent.
    ///
    /// # Errors
    ///
    /// Returns [`SecretStoreError::Backend`] or [`SecretStoreError::Unavailable`] when the
    /// underlying store cannot be queried.
    fn get(&self, item_id: &str) -> Result<Option<String>, SecretStoreError>;

    /// Store or overwrite `value` under `item_id`.
    ///
    /// # Errors
    ///
    /// Returns [`SecretStoreError::Backend`], [`SecretStoreError::Unavailable`], or
    /// [`SecretStoreError::InvalidArgument`] on failure.
    fn set(&self, item_id: &str, value: &str) -> Result<(), SecretStoreError>;

    /// Delete any secret value stored under `item_id` (succeeds when already absent).
    ///
    /// # Errors
    ///
    /// Returns [`SecretStoreError::Backend`] or [`SecretStoreError::Unavailable`] on failure.
    fn delete(&self, item_id: &str) -> Result<(), SecretStoreError>;
}

/// Production macOS Keychain secret store backed by Security.framework via `keyring`.
#[derive(Debug, Clone)]
pub struct MacKeychainStore {
    service: String,
}

impl Default for MacKeychainStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MacKeychainStore {
    /// Create a store bound to Brightfield's production Keychain service name
    /// ([`KEYCHAIN_SERVICE`]).
    #[must_use]
    pub fn new() -> Self {
        Self::with_service(KEYCHAIN_SERVICE)
    }

    /// Create a store bound to a custom Keychain service name (for isolated sandbox probes).
    #[must_use]
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    /// The Keychain service name this store targets.
    #[must_use]
    pub fn service(&self) -> &str {
        &self.service
    }
}

/// The platform default [`SecretStore`]: [`MacKeychainStore`] bound to [`KEYCHAIN_SERVICE`].
#[must_use]
pub fn default_secret_store() -> Arc<dyn SecretStore> {
    Arc::new(MacKeychainStore::new())
}

#[cfg(target_os = "macos")]
impl SecretStore for MacKeychainStore {
    fn get(&self, item_id: &str) -> Result<Option<String>, SecretStoreError> {
        if item_id.is_empty() {
            return Err(SecretStoreError::InvalidArgument(
                "Keychain item id must not be empty".to_string(),
            ));
        }
        let entry = keyring::Entry::new(&self.service, item_id)
            .map_err(|e| SecretStoreError::Backend(format!("Keychain entry error: {e}")))?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SecretStoreError::Backend(format!(
                "could not read Keychain item: {e}"
            ))),
        }
    }

    fn set(&self, item_id: &str, value: &str) -> Result<(), SecretStoreError> {
        if item_id.is_empty() {
            return Err(SecretStoreError::InvalidArgument(
                "Keychain item id must not be empty".to_string(),
            ));
        }
        let entry = keyring::Entry::new(&self.service, item_id)
            .map_err(|e| SecretStoreError::Backend(format!("Keychain entry error: {e}")))?;
        entry
            .set_password(value)
            .map_err(|e| SecretStoreError::Backend(format!("could not write Keychain item: {e}")))
    }

    fn delete(&self, item_id: &str) -> Result<(), SecretStoreError> {
        if item_id.is_empty() {
            return Err(SecretStoreError::InvalidArgument(
                "Keychain item id must not be empty".to_string(),
            ));
        }
        let entry = keyring::Entry::new(&self.service, item_id)
            .map_err(|e| SecretStoreError::Backend(format!("Keychain entry error: {e}")))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretStoreError::Backend(format!(
                "could not delete Keychain item: {e}"
            ))),
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl SecretStore for MacKeychainStore {
    fn get(&self, _item_id: &str) -> Result<Option<String>, SecretStoreError> {
        Err(SecretStoreError::Unavailable(
            "macOS Keychain storage is only available on macOS".to_string(),
        ))
    }

    fn set(&self, _item_id: &str, _value: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable(
            "macOS Keychain storage is only available on macOS".to_string(),
        ))
    }

    fn delete(&self, _item_id: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable(
            "macOS Keychain storage is only available on macOS".to_string(),
        ))
    }
}

/// In-memory [`SecretStore`] used by unit and integration tests so test runs never touch the
/// developer's macOS Keychain.
#[derive(Default)]
pub struct MemorySecretStore {
    items: Mutex<BTreeMap<String, Zeroizing<String>>>,
    get_count: AtomicUsize,
}

impl fmt::Debug for MemorySecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let len = self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        f.debug_struct("MemorySecretStore")
            .field("item_count", &len)
            .field("get_count", &self.get_count.load(Ordering::SeqCst))
            .finish()
    }
}

impl MemorySecretStore {
    /// Create an empty in-memory secret store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of [`SecretStore::get`] calls observed since creation or [`Self::reset_get_count`].
    #[must_use]
    pub fn get_count(&self) -> usize {
        self.get_count.load(Ordering::SeqCst)
    }

    /// Reset the observed [`SecretStore::get`] call counter to zero.
    pub fn reset_get_count(&self) {
        self.get_count.store(0, Ordering::SeqCst);
    }

    /// Number of stored items currently held in memory.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Whether no items are stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, item_id: &str) -> Result<Option<String>, SecretStoreError> {
        if item_id.is_empty() {
            return Err(SecretStoreError::InvalidArgument(
                "item id must not be empty".to_string(),
            ));
        }
        self.get_count.fetch_add(1, Ordering::SeqCst);
        let guard = self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(guard.get(item_id).map(|v| v.as_str().to_string()))
    }

    fn set(&self, item_id: &str, value: &str) -> Result<(), SecretStoreError> {
        if item_id.is_empty() {
            return Err(SecretStoreError::InvalidArgument(
                "item id must not be empty".to_string(),
            ));
        }
        let mut guard = self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.insert(item_id.to_string(), Zeroizing::new(value.to_string()));
        Ok(())
    }

    fn delete(&self, item_id: &str) -> Result<(), SecretStoreError> {
        if item_id.is_empty() {
            return Err(SecretStoreError::InvalidArgument(
                "item id must not be empty".to_string(),
            ));
        }
        let mut guard = self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(item_id);
        Ok(())
    }
}

/// Supported templates for grouped credential sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupTemplate {
    S3R2,
    Gcs,
    AzureBlob,
    Postgres,
    Mysql,
    Snowflake,
    BigQuery,
    HttpBasic,
    OAuth2ClientCredentials,
    Custom,
}

impl GroupTemplate {
    /// Every supported group template in UI presentation order.
    pub const ALL: &'static [Self] = &[
        Self::S3R2,
        Self::Gcs,
        Self::AzureBlob,
        Self::Postgres,
        Self::Mysql,
        Self::Snowflake,
        Self::BigQuery,
        Self::HttpBasic,
        Self::OAuth2ClientCredentials,
        Self::Custom,
    ];

    /// Human-readable label for display in credential pickers and sheets.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::S3R2 => "S3 / R2",
            Self::Gcs => "Google Cloud Storage",
            Self::AzureBlob => "Azure Blob",
            Self::Postgres => "Postgres",
            Self::Mysql => "MySQL",
            Self::Snowflake => "Snowflake",
            Self::BigQuery => "BigQuery",
            Self::HttpBasic => "HTTP Basic",
            Self::OAuth2ClientCredentials => "OAuth2 Client Credentials",
            Self::Custom => "Custom",
        }
    }

    /// Suggested logical slot names for this template.
    #[must_use]
    pub const fn default_slots(self) -> &'static [&'static str] {
        match self {
            Self::S3R2 => &[
                "key_id",
                "secret",
                "account_id",
                "region",
                "endpoint",
                "session_token",
            ],
            // The slots both DuckDB and arc's storage listing take, so one set
            // serves each.
            Self::Gcs => &["key_id", "secret"],
            Self::AzureBlob => &[
                "account_name",
                "account_key",
                "connection_string",
                "endpoint",
            ],
            Self::Postgres | Self::Mysql => &["username", "password", "host", "database"],
            Self::Snowflake => &["account", "username", "password", "warehouse", "role"],
            Self::BigQuery => &["project_id", "credentials_json"],
            Self::HttpBasic => &["username", "password"],
            Self::OAuth2ClientCredentials => &["client_id", "client_secret"],
            Self::Custom => &[],
        }
    }

    /// Whether this template matches a `group_hint` emitted by `arc::spec::required_secrets`.
    #[must_use]
    pub fn matches_group_hint(self, hint: &str) -> bool {
        match self {
            // A set saved for Google Cloud Storage before it had a template of
            // its own is an S3 one.
            Self::S3R2 => matches!(hint, "s3_r2" | "s3" | "r2" | "gcs"),
            Self::Gcs => hint == "gcs",
            Self::AzureBlob => hint == "azure",
            Self::Postgres => hint == "postgres",
            Self::Mysql => hint == "mysql",
            Self::Snowflake => hint == "snowflake",
            Self::BigQuery => hint == "bigquery",
            Self::HttpBasic => hint == "http_basic",
            Self::OAuth2ClientCredentials => hint == "oauth2_client_credentials",
            Self::Custom => true,
        }
    }
}

/// Whether a saved credential is a single secret or a grouped set of named slots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CredentialKind {
    Single {
        item_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        suggested_env: Option<String>,
    },
    Group {
        template: GroupTemplate,
        /// Maps logical slot name -> opaque Keychain `item_id`.
        slots: BTreeMap<String, String>,
    },
}

/// Non-secret metadata for one saved credential or credential set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialEntry {
    pub id: String,
    pub label: String,
    pub kind: CredentialKind,
    pub created_at: String,
    pub updated_at: String,
}

impl CredentialEntry {
    /// All opaque Keychain item IDs owned by this entry.
    #[must_use]
    pub fn item_ids(&self) -> Vec<&str> {
        match &self.kind {
            CredentialKind::Single { item_id, .. } => vec![item_id.as_str()],
            CredentialKind::Group { slots, .. } => slots.values().map(String::as_str).collect(),
        }
    }

    /// Resolve the opaque Keychain item ID for `slot` (`None` for a single secret,
    /// `Some(slot_name)` for a grouped credential set).
    #[must_use]
    pub fn item_id_for_slot(&self, slot: Option<&str>) -> Option<&str> {
        match (&self.kind, slot) {
            (CredentialKind::Single { item_id, .. }, None) => Some(item_id.as_str()),
            (CredentialKind::Group { slots, .. }, Some(name)) => {
                slots.get(name).map(String::as_str)
            }
            _ => None,
        }
    }
}

/// Normalised connection address that a database password [`Grant`] is pinned
/// to.
///
/// Captures the settings on [`arc::spec::Connection`] that can redirect a
/// password or weaken transport security: database type, lowercased host,
/// port (with the type's default port filled in), database, file path, and
/// options other than `role`, `warehouse`, and `connect_timeout`
/// (`a_changed_address_gets_no_password`,
/// `renaming_the_same_address_in_another_case_still_holds` in
/// `tests/databases.rs`). Leaves out `schema`, `role`, `warehouse`,
/// `connect_timeout`, `read_only`, and the credential variable names.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub struct Address(pub BTreeMap<String, String>);

impl Address {
    /// Compute the normalised [`Address`] of `connection`.
    #[must_use]
    pub fn of(connection: &arc::spec::Connection) -> Self {
        let mut map = BTreeMap::new();
        map.insert(
            "type".to_string(),
            connection.r#type.canonical_name().to_string(),
        );
        if let Some(host) = connection.host.as_deref() {
            let trimmed = host.trim();
            if !trimmed.is_empty() {
                map.insert("host".to_string(), trimmed.to_ascii_lowercase());
            }
        }
        let port = connection
            .port
            .or_else(|| default_port_for(connection.r#type));
        if let Some(port) = port {
            map.insert("port".to_string(), port.to_string());
        }
        if let Some(database) = connection.database.as_deref() {
            let trimmed = database.trim();
            if !trimmed.is_empty() {
                map.insert("database".to_string(), trimmed.to_string());
            }
        }
        if let Some(path) = connection.path.as_deref() {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                map.insert("path".to_string(), trimmed.to_string());
            }
        }
        for (key, value) in &connection.options {
            let k = key.trim().to_ascii_lowercase();
            if matches!(k.as_str(), "role" | "warehouse" | "connect_timeout") {
                continue;
            }
            let v = value.trim();
            if v.is_empty() {
                continue;
            }
            let normalised = if matches!(
                k.as_str(),
                "sslmode" | "ssl_mode" | "encrypt" | "trust_server_certificate" | "tls" | "srv"
            ) {
                v.to_ascii_lowercase()
            } else {
                v.to_string()
            };
            map.insert(format!("option.{k}"), normalised);
        }
        Self(map)
    }

    /// Plain-English one-line description of this address for UI notices.
    #[must_use]
    pub fn summary(&self) -> String {
        let kind = self.0.get("type").map_or("database", String::as_str);
        if let Some(path) = self.0.get("path") {
            return format!("{kind} at {path}");
        }
        let mut parts = vec![kind.to_string()];
        if let Some(host) = self.0.get("host") {
            if let Some(port) = self.0.get("port") {
                parts.push(format!("{host}:{port}"));
            } else {
                parts.push(host.clone());
            }
        }
        if let Some(db) = self.0.get("database") {
            parts.push(db.clone());
        }
        parts.join(" ")
    }
}

const fn default_port_for(kind: arc::spec::ConnectionType) -> Option<u16> {
    match kind {
        arc::spec::ConnectionType::Postgres => Some(5432),
        arc::spec::ConnectionType::Mysql => Some(3306),
        arc::spec::ConnectionType::Redshift => Some(5439),
        arc::spec::ConnectionType::Sqlite
        | arc::spec::ConnectionType::Duckdb
        | arc::spec::ConnectionType::Ducklake
        | arc::spec::ConnectionType::Motherduck
        | arc::spec::ConnectionType::Bigquery
        | arc::spec::ConnectionType::Snowflake
        | arc::spec::ConnectionType::Athena => None,
    }
}

/// Address- and consumer-pinned grant attached to a database password's
/// [`SecretBinding`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// Saved database ID in `databases.json`.
    pub database: String,
    /// Connection name under `connections:` in the Protocol file.
    pub connection: String,
    /// Normalised address the password was granted for.
    pub address: Address,
    /// Additional non-connection readers (steps, hooks, notify) explicitly
    /// allowed by name to read this variable. Another connection cannot be
    /// allowed by name.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub allowed_steps: BTreeSet<String>,
}

/// Why a bound database password is withheld instead of sent to `arc`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Withheld {
    /// The Protocol's connection address (or encryption setting) changed from
    /// the address the password was saved and granted for.
    AddressChanged { saved: Address, now: Address },
    /// Another connection, service secret, step, hook, or `notify:` names the
    /// same variable and has not been allowed by name.
    AlsoReadBy { reader: String },
    /// A database password was bound without going through Add database (no
    /// address-pinned [`Grant`]).
    NoGrant,
}

impl Withheld {
    /// Plain-English explanation shown in the Secrets for this run sheet.
    #[must_use]
    pub fn description(&self) -> String {
        match self {
            Self::AddressChanged { saved, now } => {
                let saved_summary = saved.summary();
                let now_summary = now.summary();
                if saved_summary != now_summary {
                    format!(
                        "This database address changed from {saved_summary} to {now_summary}. \
                         Choose a saved database or enter a value for this run."
                    )
                } else {
                    let detail = describe_option_diff(saved, now);
                    format!(
                        "{detail} Choose a saved database or enter a value for this run."
                    )
                }
            }
            Self::AlsoReadBy { reader } if reader.starts_with("connections.") => format!(
                "Also read by {reader}. A saved database password cannot be shared with another \
                 connection; give {reader} its own variable or saved database, or enter a value \
                 for this run."
            ),
            Self::AlsoReadBy { reader } => format!(
                "Also read by {reader}. Allow {reader} to use this password, or choose another credential."
            ),
            Self::NoGrant => {
                "This database password has no saved address grant. Choose a saved database or enter a value for this run."
                    .to_string()
            }
        }
    }
}

fn describe_option_diff(saved: &Address, now: &Address) -> String {
    let mut all_keys: BTreeSet<&str> = saved.0.keys().map(String::as_str).collect();
    all_keys.extend(now.0.keys().map(String::as_str));
    for key in all_keys {
        let old = saved.0.get(key).map(String::as_str);
        let new = now.0.get(key).map(String::as_str);
        if old == new {
            continue;
        }
        let label = match key {
            "option.sslmode" | "option.ssl_mode" | "option.encrypt" | "option.tls" => {
                "encryption setting"
            }
            "option.trust_server_certificate" => "certificate verification setting",
            "option.ssl_ca" => "CA certificate setting",
            other => other.strip_prefix("option.").unwrap_or(other),
        };
        return match (old, new) {
            (Some(a), Some(b)) => format!("This database's {label} changed from {a} to {b}."),
            (Some(a), None) => format!("This database's {label} ({a}) was removed."),
            (None, Some(b)) => format!("This database's {label} was set to {b}."),
            (None, None) => continue,
        };
    }
    "This database's connection settings changed.".to_string()
}

/// Check whether `binding` for `env_var` in `manifest` must be withheld rather
/// than treated as supplied or sent to `arc`.
///
/// Called by both [`CredentialsVault::resolve_bound_secrets_for_run`] and
/// [`crate::secret_check::is_bound`] so the Run button, open banner, Secrets
/// for this run sheet, and Run itself agree
/// (`a_changed_address_gets_no_password`,
/// `anything_else_that_names_the_variable_gets_no_password` in
/// `tests/databases.rs`).
#[must_use]
pub fn withheld(
    binding: &SecretBinding,
    manifest: &arc::spec::Manifest,
    env_var: &str,
    databases: &crate::databases::SavedDatabases,
) -> Option<Withheld> {
    let declared = match arc::spec::required_secrets(manifest) {
        Ok(list) => list,
        Err(_) => {
            return if binding.grant.is_some() || databases.owns_credential(&binding.entry_id) {
                Some(Withheld::NoGrant)
            } else {
                None
            };
        }
    };
    let entry = declared.iter().find(|d| d.env_var == env_var);

    let Some(grant) = &binding.grant else {
        let used_by_connection =
            entry.is_some_and(|d| d.consumers.iter().any(|c| c.kind == "connection"));
        if used_by_connection || databases.owns_credential(&binding.entry_id) {
            return Some(Withheld::NoGrant);
        }
        return None;
    };

    if databases.is_degraded() {
        return Some(Withheld::NoGrant);
    }
    let Some(conn) = manifest.connections.get(&grant.connection) else {
        return Some(Withheld::NoGrant);
    };
    let now = Address::of(conn);
    if now != grant.address {
        return Some(Withheld::AddressChanged {
            saved: grant.address.clone(),
            now,
        });
    }
    let Some(saved_db) = databases.get(&grant.database) else {
        return Some(Withheld::NoGrant);
    };
    let saved_addr = Address::of(&saved_db.connection);
    if now != saved_addr {
        return Some(Withheld::AddressChanged {
            saved: saved_addr,
            now,
        });
    }

    let Some(entry) = entry else {
        return Some(Withheld::NoGrant);
    };

    let mut granted_connection_reads_it = false;
    let mut first_secondary_conn: Option<String> = None;
    let mut first_unallowed: Option<String> = None;
    for consumer in &entry.consumers {
        if consumer.kind == "connection" {
            let conn_name = consumer
                .step_name
                .strip_prefix("connections.")
                .unwrap_or(&consumer.step_name);
            if conn_name == grant.connection {
                granted_connection_reads_it = true;
                continue;
            }
            // Another connection cannot share a saved database credential via
            // name-only `allowed_steps`, because its address is not pinned by
            // this grant.
            first_secondary_conn.get_or_insert_with(|| consumer.step_name.clone());
            continue;
        }
        let reader = consumer.step_name.as_str();
        if !grant.allowed_steps.contains(reader) {
            first_unallowed.get_or_insert_with(|| reader.to_string());
        }
    }

    if !granted_connection_reads_it {
        return Some(Withheld::NoGrant);
    }
    if let Some(reader) = first_secondary_conn {
        return Some(Withheld::AlsoReadBy { reader });
    }
    if let Some(reader) = first_unallowed {
        return Some(Withheld::AlsoReadBy { reader });
    }
    None
}

/// The non-granted readers of `env_var` in `manifest` not yet listed in
/// `binding.grant.allowed_steps`.
#[must_use]
pub fn unallowed_readers(
    binding: &SecretBinding,
    manifest: &arc::spec::Manifest,
    env_var: &str,
) -> Vec<String> {
    let Some(grant) = &binding.grant else {
        return Vec::new();
    };
    let Ok(declared) = arc::spec::required_secrets(manifest) else {
        return Vec::new();
    };
    let Some(entry) = declared.iter().find(|d| d.env_var == env_var) else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for consumer in &entry.consumers {
        if consumer.kind == "connection" {
            let conn_name = consumer
                .step_name
                .strip_prefix("connections.")
                .unwrap_or(&consumer.step_name);
            if conn_name != grant.connection {
                // Secondary connections cannot be approved via `allowed_steps`, so
                // approving sibling steps would still leave the secret withheld.
                return Vec::new();
            }
            continue;
        }
        let reader = consumer.step_name.as_str();
        if !grant.allowed_steps.contains(reader) && seen.insert(reader.to_string()) {
            out.push(reader.to_string());
        }
    }
    out
}

/// Explicit grant binding one declared Protocol environment variable to a saved credential entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretBinding {
    pub entry_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<Grant>,
}

fn default_schema_version() -> u32 {
    CREDENTIALS_SCHEMA_VERSION
}

/// On-disk JSON representation of `credentials.json` (holds zero secret values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialsIndex {
    #[serde(default = "default_schema_version")]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<CredentialEntry>,
    /// Keyed by canonical Protocol directory path; maps declared `env_var` -> explicit binding.
    #[serde(default)]
    pub protocol_bindings: BTreeMap<PathBuf, BTreeMap<String, SecretBinding>>,
}

impl Default for CredentialsIndex {
    fn default() -> Self {
        Self {
            version: CREDENTIALS_SCHEMA_VERSION,
            entries: Vec::new(),
            protocol_bindings: BTreeMap::new(),
        }
    }
}

/// Changes to apply to an existing [`CredentialEntry`] through [`CredentialsVault::update`].
#[derive(Clone, Default)]
pub struct CredentialUpdate {
    /// Replacement display label, when renaming.
    pub label: Option<String>,
    /// Replacement suggested env-var hint for a [`CredentialKind::Single`] entry.
    pub suggested_env: Option<Option<String>>,
    /// Replacement secret value for a [`CredentialKind::Single`] entry.
    pub single_value: Option<Zeroizing<String>>,
    /// Per-slot updates for a [`CredentialKind::Group`] entry: `Some(val)` sets or adds the slot,
    /// `None` removes the slot and deletes its Keychain item and any dangling bindings.
    pub group_slots: BTreeMap<String, Option<Zeroizing<String>>>,
}

impl fmt::Debug for CredentialUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialUpdate")
            .field("label", &self.label)
            .field("suggested_env", &self.suggested_env)
            .field(
                "single_value",
                &self.single_value.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "group_slots",
                &self
                    .group_slots
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_ref().map(|_| "<redacted>")))
                    .collect::<BTreeMap<_, _>>(),
            )
            .finish()
    }
}

/// Whether `name` is a valid logical environment-variable name (`[A-Za-z_][A-Za-z0-9_]*`).
#[must_use]
pub fn is_valid_env_var_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Whether `slot` is a valid logical slot name within a grouped credential set.
#[must_use]
pub fn is_valid_slot_name(slot: &str) -> bool {
    !slot.is_empty()
        && slot
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Canonical key for a Protocol directory in `credentials.json`'s `protocol_bindings`.
///
/// Falls back to `dir` unchanged when the path cannot be canonicalised (for example when
/// cleaning up a binding for a removed directory).
#[must_use]
pub fn canonical_protocol_key(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// Default location of `credentials.json` inside Brightfield's config directory.
#[must_use]
pub fn default_index_path() -> Option<PathBuf> {
    crate::startup::config_dir().map(|dir| dir.join(CREDENTIALS_FILE))
}

/// Coordinates non-secret `credentials.json` metadata, explicit per-Protocol bindings, and the
/// [`SecretStore`] backend.
pub struct CredentialsVault {
    path: Option<PathBuf>,
    index: CredentialsIndex,
    store: Arc<dyn SecretStore>,
}

impl fmt::Debug for CredentialsVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialsVault")
            .field("path", &self.path)
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

impl CredentialsVault {
    /// Load `credentials.json` from `index_path`, starting empty if the file does not exist yet.
    ///
    /// # Errors
    ///
    /// Fails closed when an existing `index_path` cannot be read, contains invalid JSON, or
    /// carries an unsupported schema version.
    pub fn load(
        index_path: PathBuf,
        store: Arc<dyn SecretStore>,
    ) -> Result<Self, SecretStoreError> {
        let index = match std::fs::read_to_string(&index_path) {
            Ok(raw) => {
                let parsed: CredentialsIndex = serde_json::from_str(&raw).map_err(|e| {
                    SecretStoreError::InvalidFormat(format!(
                        "could not parse {}: {e}",
                        index_path.display()
                    ))
                })?;
                if parsed.version != CREDENTIALS_SCHEMA_VERSION {
                    return Err(SecretStoreError::InvalidFormat(format!(
                        "unsupported credentials index version {} in {} (expected {})",
                        parsed.version,
                        index_path.display(),
                        CREDENTIALS_SCHEMA_VERSION
                    )));
                }
                parsed
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => CredentialsIndex::default(),
            Err(e) => {
                return Err(SecretStoreError::Io(format!(
                    "could not read {}: {e}",
                    index_path.display()
                )));
            }
        };
        Ok(Self {
            path: Some(index_path),
            index,
            store,
        })
    }

    /// Create a purely in-memory vault with no backing `credentials.json` file.
    #[must_use]
    pub fn in_memory(store: Arc<dyn SecretStore>) -> Self {
        Self {
            path: None,
            index: CredentialsIndex::default(),
            store,
        }
    }

    /// Persist `credentials.json` atomically with mode `0600` on Unix.
    ///
    /// # Errors
    ///
    /// Returns [`SecretStoreError::Io`] when creating, writing, setting permissions, or
    /// renaming the file fails.
    pub fn save(&self) -> Result<(), SecretStoreError> {
        let Some(ref path) = self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                SecretStoreError::Io(format!("could not create {}: {e}", parent.display()))
            })?;
        }
        let bytes = serde_json::to_vec_pretty(&self.index).map_err(|e| {
            SecretStoreError::InvalidFormat(format!("could not serialise credentials index: {e}"))
        })?;
        write_atomic_0600(path, &bytes)
    }

    /// Borrow the non-secret metadata index.
    #[must_use]
    pub fn index(&self) -> &CredentialsIndex {
        &self.index
    }

    /// Slice of saved credential entries.
    #[must_use]
    pub fn entries(&self) -> &[CredentialEntry] {
        &self.index.entries
    }

    /// Look up one saved credential entry by its opaque `entry_id`.
    #[must_use]
    pub fn entry(&self, entry_id: &str) -> Option<&CredentialEntry> {
        self.index.entries.iter().find(|e| e.id == entry_id)
    }

    /// Explicit secret bindings recorded for `protocol_dir`, if any.
    #[must_use]
    pub fn bindings_for_protocol(
        &self,
        protocol_dir: &Path,
    ) -> Option<&BTreeMap<String, SecretBinding>> {
        let canon = canonical_protocol_key(protocol_dir);
        self.index
            .protocol_bindings
            .get(&canon)
            .or_else(|| self.index.protocol_bindings.get(protocol_dir))
    }

    /// Protocol directories currently holding an explicit binding to `entry_id`.
    #[must_use]
    pub fn protocols_binding_entry(&self, entry_id: &str) -> Vec<PathBuf> {
        self.index
            .protocol_bindings
            .iter()
            .filter(|(_, vars)| vars.values().any(|b| b.entry_id == entry_id))
            .map(|(dir, _)| dir.clone())
            .collect()
    }

    /// Read one secret value directly from [`SecretStore`] (for explicit Reveal-on-edit UI).
    ///
    /// # Errors
    ///
    /// Returns [`SecretStoreError::NotFound`] when the entry or slot is absent, or propagates
    /// [`SecretStore::get`] errors.
    pub fn read_secret_value(
        &self,
        entry_id: &str,
        slot: Option<&str>,
    ) -> Result<Option<Zeroizing<String>>, SecretStoreError> {
        let entry = self.entry(entry_id).ok_or_else(|| {
            SecretStoreError::NotFound(format!("unknown credential '{entry_id}'"))
        })?;
        let item_id = entry.item_id_for_slot(slot).ok_or_else(|| {
            SecretStoreError::NotFound(format!(
                "credential '{}' does not have the requested slot",
                entry.label
            ))
        })?;
        Ok(self.store.get(item_id)?.map(Zeroizing::new))
    }

    /// Save a single secret in [`SecretStore`] and record its metadata in `credentials.json`.
    ///
    /// # Errors
    ///
    /// Returns an error if validation, Keychain write, or index persistence fails.
    pub fn add_single(
        &mut self,
        label: impl Into<String>,
        suggested_env: Option<String>,
        value: &str,
    ) -> Result<CredentialEntry, SecretStoreError> {
        let label = validate_label(&label.into())?;
        let suggested_env = validate_optional_env_var(suggested_env)?;
        if value.trim().is_empty() {
            return Err(SecretStoreError::InvalidArgument(
                "secret value must not be empty".to_string(),
            ));
        }

        let entry_id = uuid::Uuid::new_v4().to_string();
        let item_id = uuid::Uuid::new_v4().to_string();
        self.store.set(&item_id, value)?;

        let now = chrono::Utc::now().to_rfc3339();
        let entry = CredentialEntry {
            id: entry_id,
            label,
            kind: CredentialKind::Single {
                item_id: item_id.clone(),
                suggested_env,
            },
            created_at: now.clone(),
            updated_at: now,
        };
        self.index.entries.push(entry.clone());
        if let Err(e) = self.save() {
            self.index.entries.pop();
            let _ = self.store.delete(&item_id);
            return Err(e);
        }
        Ok(entry)
    }

    /// Save a grouped credential set in [`SecretStore`] and record its metadata in
    /// `credentials.json`.
    ///
    /// # Errors
    ///
    /// Returns an error if validation, Keychain writes, or index persistence fails.
    pub fn add_group(
        &mut self,
        label: impl Into<String>,
        template: GroupTemplate,
        slot_values: &BTreeMap<String, String>,
    ) -> Result<CredentialEntry, SecretStoreError> {
        let label = validate_label(&label.into())?;
        if slot_values.is_empty() {
            return Err(SecretStoreError::InvalidArgument(
                "credential set must contain at least one slot".to_string(),
            ));
        }
        for (slot, val) in slot_values {
            if !is_valid_slot_name(slot) {
                return Err(SecretStoreError::InvalidArgument(format!(
                    "invalid slot name '{slot}'"
                )));
            }
            if val.trim().is_empty() {
                return Err(SecretStoreError::InvalidArgument(format!(
                    "value for slot '{slot}' must not be empty"
                )));
            }
        }

        let mut slots = BTreeMap::new();
        let mut written_ids: Vec<String> = Vec::with_capacity(slot_values.len());
        for (slot, val) in slot_values {
            let item_id = uuid::Uuid::new_v4().to_string();
            if let Err(e) = self.store.set(&item_id, val) {
                for id in &written_ids {
                    let _ = self.store.delete(id);
                }
                return Err(e);
            }
            written_ids.push(item_id.clone());
            slots.insert(slot.clone(), item_id);
        }

        let now = chrono::Utc::now().to_rfc3339();
        let entry = CredentialEntry {
            id: uuid::Uuid::new_v4().to_string(),
            label,
            kind: CredentialKind::Group { template, slots },
            created_at: now.clone(),
            updated_at: now,
        };
        self.index.entries.push(entry.clone());
        if let Err(e) = self.save() {
            self.index.entries.pop();
            for id in &written_ids {
                let _ = self.store.delete(id);
            }
            return Err(e);
        }
        Ok(entry)
    }

    /// Update an existing credential's label, suggested env var, or secret value(s).
    ///
    /// # Errors
    ///
    /// Returns an error if the entry does not exist or validation, Keychain, or disk writes fail.
    pub fn update(
        &mut self,
        entry_id: &str,
        changes: CredentialUpdate,
    ) -> Result<CredentialEntry, SecretStoreError> {
        let pos = self
            .index
            .entries
            .iter()
            .position(|e| e.id == entry_id)
            .ok_or_else(|| {
                SecretStoreError::NotFound(format!("unknown credential '{entry_id}'"))
            })?;

        let new_label = match changes.label {
            Some(l) => Some(validate_label(&l)?),
            None => None,
        };
        let new_suggested = match changes.suggested_env {
            Some(opt) => Some(validate_optional_env_var(opt)?),
            None => None,
        };

        // Validate shape compatibility and non-empty values before mutating anything.
        match &self.index.entries[pos].kind {
            CredentialKind::Single { .. } => {
                if !changes.group_slots.is_empty() {
                    return Err(SecretStoreError::InvalidArgument(
                        "cannot apply group slot updates to a single credential".to_string(),
                    ));
                }
                if let Some(ref val) = changes.single_value {
                    if val.trim().is_empty() {
                        return Err(SecretStoreError::InvalidArgument(
                            "secret value must not be empty".to_string(),
                        ));
                    }
                }
            }
            CredentialKind::Group { slots, .. } => {
                if new_suggested.is_some() || changes.single_value.is_some() {
                    return Err(SecretStoreError::InvalidArgument(
                        "cannot apply single-secret fields to a grouped credential".to_string(),
                    ));
                }
                let mut resulting_slots: BTreeSet<&str> =
                    slots.keys().map(String::as_str).collect();
                for (slot, opt_val) in &changes.group_slots {
                    if !is_valid_slot_name(slot) {
                        return Err(SecretStoreError::InvalidArgument(format!(
                            "invalid slot name '{slot}'"
                        )));
                    }
                    match opt_val {
                        Some(val) => {
                            if val.trim().is_empty() {
                                return Err(SecretStoreError::InvalidArgument(format!(
                                    "value for slot '{slot}' must not be empty"
                                )));
                            }
                            resulting_slots.insert(slot.as_str());
                        }
                        None => {
                            resulting_slots.remove(slot.as_str());
                        }
                    }
                }
                if resulting_slots.is_empty() {
                    return Err(SecretStoreError::InvalidArgument(
                        "credential set must keep at least one slot".to_string(),
                    ));
                }
            }
        }

        let prev_index = self.index.clone();
        let mut newly_created_ids: Vec<String> = Vec::new();
        let mut superseded_item_ids: Vec<String> = Vec::new();
        let mut removed_slots: BTreeSet<String> = BTreeSet::new();

        // Stage updated secret values under fresh opaque item IDs so a mid-update or index-save
        // failure leaves the original Keychain values untouched
        // (`failed_update_save_keeps_original_keychain_value`).
        match &mut self.index.entries[pos].kind {
            CredentialKind::Single {
                item_id,
                suggested_env,
            } => {
                if let Some(val) = changes.single_value {
                    let new_id = uuid::Uuid::new_v4().to_string();
                    if let Err(e) = self.store.set(&new_id, val.as_str()) {
                        self.index = prev_index;
                        return Err(e);
                    }
                    newly_created_ids.push(new_id.clone());
                    let old_id = std::mem::replace(item_id, new_id);
                    superseded_item_ids.push(old_id);
                }
                if let Some(env_opt) = new_suggested {
                    *suggested_env = env_opt;
                }
            }
            CredentialKind::Group { slots, .. } => {
                for (slot, opt_val) in changes.group_slots {
                    match opt_val {
                        Some(val) => {
                            let new_id = uuid::Uuid::new_v4().to_string();
                            if let Err(e) = self.store.set(&new_id, val.as_str()) {
                                self.index = prev_index;
                                for id in &newly_created_ids {
                                    let _ = self.store.delete(id);
                                }
                                return Err(e);
                            }
                            newly_created_ids.push(new_id.clone());
                            if let Some(old_id) = slots.insert(slot, new_id) {
                                superseded_item_ids.push(old_id);
                            }
                        }
                        None => {
                            if let Some(old_id) = slots.remove(&slot) {
                                superseded_item_ids.push(old_id);
                                removed_slots.insert(slot);
                            }
                        }
                    }
                }
            }
        }

        if let Some(label) = new_label {
            self.index.entries[pos].label = label;
        }
        self.index.entries[pos].updated_at = chrono::Utc::now().to_rfc3339();

        // Remove any protocol bindings pointing to slots deleted in this update.
        if !removed_slots.is_empty() {
            prune_bindings(&mut self.index.protocol_bindings, |binding| {
                binding.entry_id == entry_id
                    && binding
                        .slot
                        .as_deref()
                        .is_some_and(|s| removed_slots.contains(s))
            });
        }

        if let Err(e) = self.save() {
            self.index = prev_index;
            for id in &newly_created_ids {
                let _ = self.store.delete(id);
            }
            return Err(e);
        }

        // Delete superseded and removed Keychain items only after the saved index points away
        // from them; best-effort cleanup so a single Keychain error does not roll back a saved
        // update.
        for old_id in &superseded_item_ids {
            let _ = self.store.delete(old_id);
        }

        Ok(self.index.entries[pos].clone())
    }

    /// Delete a saved credential, its Keychain item(s), and any dangling Protocol bindings.
    ///
    /// Persists the updated index before removing Keychain items so a failed save leaves both
    /// the index entry and its secrets intact (`failed_delete_save_keeps_entry_and_keychain_items`).
    ///
    /// # Errors
    ///
    /// Returns an error if index persistence or Keychain deletion fails.
    pub fn delete(&mut self, entry_id: &str) -> Result<bool, SecretStoreError> {
        let Some(pos) = self.index.entries.iter().position(|e| e.id == entry_id) else {
            return Ok(false);
        };
        let item_ids: Vec<String> = self.index.entries[pos]
            .item_ids()
            .into_iter()
            .map(str::to_string)
            .collect();

        let prev_index = self.index.clone();
        self.index.entries.remove(pos);
        prune_bindings(&mut self.index.protocol_bindings, |binding| {
            binding.entry_id == entry_id
        });
        if let Err(e) = self.save() {
            self.index = prev_index;
            return Err(e);
        }
        // Best-effort cleanup across all Keychain items once the index no longer references them,
        // so one backend error neither aborts remaining item deletions nor reports a completed
        // index delete as failed.
        for item_id in &item_ids {
            let _ = self.store.delete(item_id);
        }
        Ok(true)
    }

    /// Explicitly bind one declared environment variable of `protocol_dir` to a saved credential
    /// entry (and slot for grouped entries).
    ///
    /// # Errors
    ///
    /// Returns an error if `env_var` is invalid, the entry or slot is missing, or saving fails.
    pub fn bind_protocol_var(
        &mut self,
        protocol_dir: &Path,
        env_var: impl Into<String>,
        entry_id: impl Into<String>,
        slot: Option<String>,
    ) -> Result<(), SecretStoreError> {
        let env_var = env_var.into();
        let entry_id = entry_id.into();
        if !is_valid_env_var_name(&env_var) {
            return Err(SecretStoreError::InvalidArgument(format!(
                "invalid environment variable name '{env_var}'"
            )));
        }
        let entry = self.entry(&entry_id).ok_or_else(|| {
            SecretStoreError::NotFound(format!("unknown credential '{entry_id}'"))
        })?;
        match (&entry.kind, slot.as_deref()) {
            (CredentialKind::Single { .. }, None) => {}
            (CredentialKind::Single { .. }, Some(_)) => {
                return Err(SecretStoreError::InvalidArgument(format!(
                    "single credential '{}' does not accept a slot name",
                    entry.label
                )));
            }
            (CredentialKind::Group { slots, .. }, Some(slot_name)) => {
                if !slots.contains_key(slot_name) {
                    return Err(SecretStoreError::NotFound(format!(
                        "credential set '{}' has no slot '{slot_name}'",
                        entry.label
                    )));
                }
            }
            (CredentialKind::Group { .. }, None) => {
                return Err(SecretStoreError::InvalidArgument(format!(
                    "credential set '{}' requires a slot name when binding",
                    entry.label
                )));
            }
        }

        let key = canonical_protocol_key(protocol_dir);
        let prev_index = self.index.clone();
        self.index.protocol_bindings.entry(key).or_default().insert(
            env_var,
            SecretBinding {
                entry_id,
                slot,
                grant: None,
            },
        );
        if let Err(e) = self.save() {
            self.index = prev_index;
            return Err(e);
        }
        Ok(())
    }

    /// Explicitly bind one declared environment variable of `protocol_dir` to a
    /// saved credential entry with an address- and connection-pinned [`Grant`].
    ///
    /// # Errors
    ///
    /// Returns an error if `env_var` is invalid, the entry or slot is missing,
    /// or saving fails.
    pub fn bind_protocol_var_with_grant(
        &mut self,
        protocol_dir: &Path,
        env_var: impl Into<String>,
        entry_id: impl Into<String>,
        slot: Option<String>,
        grant: Grant,
    ) -> Result<(), SecretStoreError> {
        let env_var = env_var.into();
        let entry_id = entry_id.into();
        if !is_valid_env_var_name(&env_var) {
            return Err(SecretStoreError::InvalidArgument(format!(
                "invalid environment variable name '{env_var}'"
            )));
        }
        let entry = self.entry(&entry_id).ok_or_else(|| {
            SecretStoreError::NotFound(format!("unknown credential '{entry_id}'"))
        })?;
        match (&entry.kind, slot.as_deref()) {
            (CredentialKind::Single { .. }, None) => {}
            (CredentialKind::Single { .. }, Some(_)) => {
                return Err(SecretStoreError::InvalidArgument(format!(
                    "single credential '{}' does not accept a slot name",
                    entry.label
                )));
            }
            (CredentialKind::Group { slots, .. }, Some(slot_name)) => {
                if !slots.contains_key(slot_name) {
                    return Err(SecretStoreError::NotFound(format!(
                        "credential set '{}' has no slot '{slot_name}'",
                        entry.label
                    )));
                }
            }
            (CredentialKind::Group { .. }, None) => {
                return Err(SecretStoreError::InvalidArgument(format!(
                    "credential set '{}' requires a slot name when binding",
                    entry.label
                )));
            }
        }

        let key = canonical_protocol_key(protocol_dir);
        let prev_index = self.index.clone();
        self.index.protocol_bindings.entry(key).or_default().insert(
            env_var,
            SecretBinding {
                entry_id,
                slot,
                grant: Some(grant),
            },
        );
        if let Err(e) = self.save() {
            self.index = prev_index;
            return Err(e);
        }
        Ok(())
    }

    /// Restore a previous binding (or remove it when `previous` is `None`) for
    /// `env_var` in `protocol_dir`, used for atomic rollback when a multi-step
    /// link operation fails.
    pub(crate) fn restore_protocol_binding(
        &mut self,
        protocol_dir: &Path,
        env_var: &str,
        previous: Option<SecretBinding>,
    ) {
        let key = canonical_protocol_key(protocol_dir);
        match previous {
            Some(binding) => {
                self.index
                    .protocol_bindings
                    .entry(key)
                    .or_default()
                    .insert(env_var.to_string(), binding);
            }
            None => {
                if let Some(vars) = self.index.protocol_bindings.get_mut(&key) {
                    vars.remove(env_var);
                    if vars.is_empty() {
                        self.index.protocol_bindings.remove(&key);
                    }
                }
            }
        }
        let _ = self.save();
    }

    /// Allow `reader` by name on an existing database [`Grant`] for `env_var`
    /// in `protocol_dir`, persisting `credentials.json`.
    ///
    /// # Errors
    ///
    /// Returns an error if the binding or its grant is missing, or if saving
    /// fails (rolling back in-memory state).
    pub fn allow_grant_reader(
        &mut self,
        protocol_dir: &Path,
        env_var: &str,
        reader: &str,
    ) -> Result<(), SecretStoreError> {
        if reader.starts_with("connections.") {
            return Err(SecretStoreError::InvalidArgument(
                "Another database connection cannot share a saved database password by name."
                    .to_string(),
            ));
        }
        let canon = canonical_protocol_key(protocol_dir);
        let target_key = if self.index.protocol_bindings.contains_key(&canon) {
            canon
        } else if self.index.protocol_bindings.contains_key(protocol_dir) {
            protocol_dir.to_path_buf()
        } else {
            return Err(SecretStoreError::NotFound(format!(
                "no binding for '{env_var}' in this Protocol"
            )));
        };

        let prev_index = self.index.clone();
        let Some(binding) = self
            .index
            .protocol_bindings
            .get_mut(&target_key)
            .and_then(|vars| vars.get_mut(env_var))
        else {
            return Err(SecretStoreError::NotFound(format!(
                "no binding for '{env_var}' in this Protocol"
            )));
        };
        let Some(grant) = binding.grant.as_mut() else {
            return Err(SecretStoreError::InvalidArgument(format!(
                "binding for '{env_var}' has no database grant"
            )));
        };
        grant.allowed_steps.insert(reader.to_string());
        if let Err(e) = self.save() {
            self.index = prev_index;
            return Err(e);
        }
        Ok(())
    }

    /// Remove an explicit Protocol binding for `env_var`.
    ///
    /// # Errors
    ///
    /// Returns an error if persisting the updated index fails.
    pub fn unbind_protocol_var(
        &mut self,
        protocol_dir: &Path,
        env_var: &str,
    ) -> Result<bool, SecretStoreError> {
        let canon = canonical_protocol_key(protocol_dir);
        let target_key = if self.index.protocol_bindings.contains_key(&canon) {
            canon
        } else if self.index.protocol_bindings.contains_key(protocol_dir) {
            protocol_dir.to_path_buf()
        } else {
            return Ok(false);
        };

        let prev_index = self.index.clone();
        let removed = self
            .index
            .protocol_bindings
            .get_mut(&target_key)
            .and_then(|vars| vars.remove(env_var))
            .is_some();
        if !removed {
            return Ok(false);
        }
        if self
            .index
            .protocol_bindings
            .get(&target_key)
            .is_some_and(BTreeMap::is_empty)
        {
            self.index.protocol_bindings.remove(&target_key);
        }
        if let Err(e) = self.save() {
            self.index = prev_index;
            return Err(e);
        }
        Ok(true)
    }

    /// Relocate any explicit Protocol bindings stored under `from_dirs` (such as a staged
    /// Protocol folder and its pre-move canonical path) to `to_dir`, persisting the index
    /// when any bindings moved (`repoint_protocol_bindings_migrates_staged_bindings`).
    ///
    /// # Errors
    ///
    /// Returns an error if persisting the updated index fails (rolling back in-memory state).
    pub fn repoint_protocol_bindings(
        &mut self,
        from_dirs: &[&Path],
        to_dir: &Path,
    ) -> Result<bool, SecretStoreError> {
        let to_key = canonical_protocol_key(to_dir);
        let mut keys_to_move: Vec<PathBuf> = Vec::new();
        for &dir in from_dirs {
            for candidate in [canonical_protocol_key(dir), dir.to_path_buf()] {
                if candidate != to_key
                    && self.index.protocol_bindings.contains_key(&candidate)
                    && !keys_to_move.contains(&candidate)
                {
                    keys_to_move.push(candidate);
                }
            }
        }
        if keys_to_move.is_empty() {
            return Ok(false);
        }
        let prev_index = self.index.clone();
        let mut moved = BTreeMap::new();
        for old_key in keys_to_move {
            if let Some(bindings) = self.index.protocol_bindings.remove(&old_key) {
                moved.extend(bindings);
            }
        }
        self.index
            .protocol_bindings
            .entry(to_key)
            .or_default()
            .extend(moved);
        if let Err(e) = self.save() {
            self.index = prev_index;
            return Err(e);
        }
        Ok(true)
    }

    /// Resolve only the secrets explicitly bound to `protocol_dir` and declared by `manifest`,
    /// excluding any database password withheld by [`withheld`]
    /// (`undeclared_bindings_are_not_resolved_for_run`).
    ///
    /// Never matches Keychain items by variable name alone and performs zero [`SecretStore::get`]
    /// calls when `protocol_dir` has no explicit bindings or when a binding is withheld
    /// (`explicit_wins_unbound_protocol_receives_no_keychain_secrets` in `tests/secrets_bridge.rs`).
    ///
    /// # Errors
    ///
    /// Returns an error if `manifest` secret discovery fails or the [`SecretStore`] backend errors.
    pub fn resolve_bound_secrets_for_run(
        &self,
        protocol_dir: &Path,
        manifest: &arc::spec::Manifest,
        databases: &crate::databases::SavedDatabases,
    ) -> Result<BTreeMap<String, String>, SecretStoreError> {
        let declared = arc::spec::required_secrets(manifest).map_err(|e| {
            SecretStoreError::InvalidArgument(format!("could not read manifest secrets: {e}"))
        })?;
        if declared.is_empty() {
            return Ok(BTreeMap::new());
        }
        let Some(bindings) = self.bindings_for_protocol(protocol_dir) else {
            return Ok(BTreeMap::new());
        };
        let declared_vars: BTreeSet<&str> = declared.iter().map(|d| d.env_var.as_str()).collect();
        let mut resolved = BTreeMap::new();
        for (env_var, binding) in bindings {
            if !declared_vars.contains(env_var.as_str()) {
                continue;
            }
            if withheld(binding, manifest, env_var, databases).is_some() {
                continue;
            }
            let Some(entry) = self.entry(&binding.entry_id) else {
                continue;
            };
            let Some(item_id) = entry.item_id_for_slot(binding.slot.as_deref()) else {
                continue;
            };
            if let Some(value) = self.store.get(item_id)? {
                if !value.trim().is_empty() {
                    resolved.insert(env_var.clone(), value);
                }
            }
        }
        Ok(resolved)
    }
}

/// Inspect declared `manifest.dotenv` files inside `protocol_dir` and return the set of
/// environment-variable names that have non-empty values, without retaining secret values in
/// memory.
///
/// Paths that resolve outside `protocol_dir` or cannot be read are skipped
/// (`dotenv_defined_keys_handles_export_quotes_overrides_and_outside_paths`).
#[must_use]
pub fn dotenv_defined_keys(protocol_dir: &Path, dotenv_paths: &[String]) -> BTreeSet<String> {
    let Ok(canon_dir) = std::fs::canonicalize(protocol_dir) else {
        return BTreeSet::new();
    };
    let mut keys = BTreeSet::new();
    for rel in dotenv_paths {
        let candidate = protocol_dir.join(rel);
        let Ok(canon_file) = std::fs::canonicalize(&candidate) else {
            continue;
        };
        if !canon_file.starts_with(&canon_dir) || !canon_file.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&canon_file) else {
            continue;
        };
        let contents = Zeroizing::new(raw);
        for line in contents.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let body = trimmed
                .strip_prefix("export ")
                .or_else(|| trimmed.strip_prefix("export\t"))
                .map_or(trimmed, str::trim_start);
            let Some((raw_key, raw_val)) = body.split_once('=') else {
                continue;
            };
            let key = raw_key.trim();
            if !is_valid_env_var_name(key) {
                continue;
            }
            let val = raw_val.trim();
            let effective = if val.len() >= 2
                && ((val.starts_with('"') && val.ends_with('"'))
                    || (val.starts_with('\'') && val.ends_with('\'')))
            {
                &val[1..val.len() - 1]
            } else if val.starts_with('#') {
                ""
            } else {
                val.split(" #").next().unwrap_or(val).trim()
            };
            if effective.trim().is_empty() {
                keys.remove(key);
            } else {
                keys.insert(key.to_string());
            }
        }
    }
    keys
}

fn validate_label(raw: &str) -> Result<String, SecretStoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SecretStoreError::InvalidArgument(
            "credential label must not be empty".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_optional_env_var(opt: Option<String>) -> Result<Option<String>, SecretStoreError> {
    match opt {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if !is_valid_env_var_name(trimmed) {
                return Err(SecretStoreError::InvalidArgument(format!(
                    "invalid suggested environment variable name '{trimmed}'"
                )));
            }
            Ok(Some(trimmed.to_string()))
        }
    }
}

fn prune_bindings(
    protocol_bindings: &mut BTreeMap<PathBuf, BTreeMap<String, SecretBinding>>,
    mut should_remove: impl FnMut(&SecretBinding) -> bool,
) {
    for vars in protocol_bindings.values_mut() {
        vars.retain(|_, binding| !should_remove(binding));
    }
    protocol_bindings.retain(|_, vars| !vars.is_empty());
}

pub(crate) fn write_atomic_0600(path: &Path, bytes: &[u8]) -> Result<(), SecretStoreError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("brightfield");
    let tmp_name = format!(".{file_name}.tmp.{}", uuid::Uuid::new_v4());
    let tmp_path = parent.join(tmp_name);

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let mut file = opts.open(&tmp_path).map_err(|e| {
        SecretStoreError::Io(format!("could not create {}: {e}", tmp_path.display()))
    })?;

    let write_res = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    })();

    if let Err(e) = write_res {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(SecretStoreError::Io(format!(
            "could not write {}: {e}",
            tmp_path.display()
        )));
    }
    drop(file);

    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(SecretStoreError::Io(format!(
            "could not replace {}: {e}",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_var_and_slot_validation_rejects_bad_names() {
        assert!(is_valid_env_var_name("OPENAI_API_KEY"));
        assert!(is_valid_env_var_name("_PRIVATE_1"));
        assert!(!is_valid_env_var_name(""));
        assert!(!is_valid_env_var_name("1ABC"));
        assert!(!is_valid_env_var_name("BAD-NAME"));
        assert!(!is_valid_env_var_name("WITH SPACE"));

        assert!(is_valid_slot_name("key_id"));
        assert!(is_valid_slot_name("api-key"));
        assert!(!is_valid_slot_name(""));
        assert!(!is_valid_slot_name("has space"));
    }

    #[test]
    fn debug_formatting_never_exposes_secret_values() {
        let store = MemorySecretStore::new();
        let secret = "super-secret-debug-probe-918273";
        store.set("item-1", secret).unwrap();
        let store_dbg = format!("{store:?}");
        assert!(!store_dbg.contains(secret), "{store_dbg}");

        let update = CredentialUpdate {
            label: Some("Renamed".into()),
            single_value: Some(Zeroizing::new(secret.to_string())),
            ..CredentialUpdate::default()
        };
        let update_dbg = format!("{update:?}");
        assert!(!update_dbg.contains(secret), "{update_dbg}");
        assert!(update_dbg.contains("<redacted>"), "{update_dbg}");
    }

    #[test]
    fn corrupt_credentials_json_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("credentials.json");
        std::fs::write(&path, "{not valid json").unwrap();
        let err = CredentialsVault::load(path.clone(), Arc::new(MemorySecretStore::new()))
            .expect_err("corrupt JSON must fail closed");
        assert!(matches!(err, SecretStoreError::InvalidFormat(_)), "{err:?}");

        std::fs::write(
            &path,
            r#"{"version":999,"entries":[],"protocol_bindings":{}}"#,
        )
        .unwrap();
        let err = CredentialsVault::load(path, Arc::new(MemorySecretStore::new()))
            .expect_err("unsupported schema version must fail closed");
        assert!(matches!(err, SecretStoreError::InvalidFormat(_)), "{err:?}");
    }

    #[test]
    fn removing_a_group_slot_prunes_only_bindings_for_that_slot() {
        let tmp = tempfile::tempdir().unwrap();
        let proto = tmp.path().join("proto");
        std::fs::create_dir_all(&proto).unwrap();
        let store = Arc::new(MemorySecretStore::new());
        let mut vault =
            CredentialsVault::load(tmp.path().join("credentials.json"), store.clone()).unwrap();

        let mut slots = BTreeMap::new();
        slots.insert("key_id".into(), "id-val".into());
        slots.insert("secret".into(), "sec-val".into());
        slots.insert("session_token".into(), "tok-val".into());
        let group = vault.add_group("R2", GroupTemplate::S3R2, &slots).unwrap();

        vault
            .bind_protocol_var(&proto, "R2_KEY_ID", &group.id, Some("key_id".into()))
            .unwrap();
        vault
            .bind_protocol_var(
                &proto,
                "R2_SESSION_TOKEN",
                &group.id,
                Some("session_token".into()),
            )
            .unwrap();

        let mut slot_updates = BTreeMap::new();
        slot_updates.insert("session_token".into(), None);
        vault
            .update(
                &group.id,
                CredentialUpdate {
                    group_slots: slot_updates,
                    ..CredentialUpdate::default()
                },
            )
            .unwrap();

        let bindings = vault.bindings_for_protocol(&proto).expect("key_id kept");
        assert!(bindings.contains_key("R2_KEY_ID"));
        assert!(!bindings.contains_key("R2_SESSION_TOKEN"));
        assert_eq!(store.len(), 2);
    }

    #[test]
    fn undeclared_bindings_are_not_resolved_for_run() {
        let tmp = tempfile::tempdir().unwrap();
        let proto = tmp.path().join("proto");
        std::fs::create_dir_all(&proto).unwrap();
        let yaml = "name: narrow\nengine: duckdb\nsteps:\n  - name: s\n    command: echo ok\n    secrets: [DECLARED_VAR]\n";
        std::fs::write(proto.join("arcform.yaml"), yaml).unwrap();
        let manifest = arc::spec::Manifest::load(&proto).unwrap();

        let store = Arc::new(MemorySecretStore::new());
        let mut vault = CredentialsVault::in_memory(store.clone());
        let a = vault.add_single("A", None, "val-a").unwrap();
        let b = vault.add_single("B", None, "val-b").unwrap();
        vault
            .bind_protocol_var(&proto, "DECLARED_VAR", &a.id, None)
            .unwrap();
        vault
            .bind_protocol_var(&proto, "STALE_UNDECLARED_VAR", &b.id, None)
            .unwrap();
        store.reset_get_count();

        let resolved = vault
            .resolve_bound_secrets_for_run(
                &proto,
                &manifest,
                &crate::databases::SavedDatabases::in_memory(),
            )
            .unwrap();
        assert_eq!(resolved.len(), 1);
        assert_eq!(
            resolved.get("DECLARED_VAR").map(String::as_str),
            Some("val-a")
        );
        assert!(!resolved.contains_key("STALE_UNDECLARED_VAR"));
        assert_eq!(store.get_count(), 1);
    }

    #[test]
    fn failed_delete_save_keeps_entry_and_keychain_items() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("credentials.json");
        let store = Arc::new(MemorySecretStore::new());
        let mut vault = CredentialsVault::load(index_path.clone(), store.clone()).unwrap();
        let entry = vault
            .add_single("Keep Me", None, "secret-value-must-survive")
            .unwrap();
        let item_id = entry.item_ids()[0].to_string();

        // Replace `credentials.json` with a directory so atomic rename fails on delete().
        std::fs::remove_file(&index_path).unwrap();
        std::fs::create_dir(&index_path).unwrap();

        let err = vault
            .delete(&entry.id)
            .expect_err("delete must fail when credentials.json cannot be saved");
        assert!(matches!(err, SecretStoreError::Io(_)), "{err:?}");
        assert!(
            vault.entry(&entry.id).is_some(),
            "entry must remain in index after failed save"
        );
        assert_eq!(
            store.get(&item_id).unwrap(),
            Some("secret-value-must-survive".to_string()),
            "Keychain item must not be deleted when index save fails"
        );
    }

    #[test]
    fn failed_update_save_keeps_original_keychain_value() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("credentials.json");
        let store = Arc::new(MemorySecretStore::new());
        let mut vault = CredentialsVault::load(index_path.clone(), store.clone()).unwrap();
        let entry = vault
            .add_single("Original", None, "original-secret-value")
            .unwrap();
        let original_item_id = entry.item_ids()[0].to_string();

        // Replace `credentials.json` with a directory so save() fails during update().
        std::fs::remove_file(&index_path).unwrap();
        std::fs::create_dir(&index_path).unwrap();

        let err = vault
            .update(
                &entry.id,
                CredentialUpdate {
                    label: Some("Rotated".to_string()),
                    single_value: Some(Zeroizing::new("rotated-secret-value".to_string())),
                    ..CredentialUpdate::default()
                },
            )
            .expect_err("update must fail when credentials.json cannot be saved");
        assert!(matches!(err, SecretStoreError::Io(_)), "{err:?}");

        let kept = vault.entry(&entry.id).expect("entry stays in index");
        assert_eq!(kept.label, "Original");
        assert_eq!(kept.item_ids(), vec![original_item_id.as_str()]);
        assert_eq!(
            store.get(&original_item_id).unwrap(),
            Some("original-secret-value".to_string()),
            "original Keychain value must remain untouched after failed update save"
        );
        assert_eq!(
            store.len(),
            1,
            "staged replacement Keychain item must be cleaned up on rollback"
        );
    }

    #[test]
    fn dotenv_defined_keys_handles_export_quotes_overrides_and_outside_paths() {
        let root = tempfile::tempdir().unwrap();
        let proto = root.path().join("proto");
        std::fs::create_dir_all(&proto).unwrap();
        std::fs::write(root.path().join("outside.env"), "OUTSIDE_SECRET=nope\n").unwrap();
        std::fs::write(
            proto.join(".env"),
            "# comment\nPLAIN=abc\nexport QUOTED=\"xyz\"\nEMPTY=\nCOMMENT_ONLY= # fill me in\nHASH_ONLY=#comment\nCLEARED=was_set\n",
        )
        .unwrap();
        std::fs::write(proto.join(".env.local"), "CLEARED=\nEXTRA='123'\n").unwrap();

        let keys = dotenv_defined_keys(
            &proto,
            &[
                "../outside.env".to_string(),
                ".env".to_string(),
                ".env.local".to_string(),
            ],
        );
        assert!(keys.contains("PLAIN"));
        assert!(keys.contains("QUOTED"));
        assert!(keys.contains("EXTRA"));
        assert!(!keys.contains("EMPTY"));
        assert!(!keys.contains("COMMENT_ONLY"));
        assert!(!keys.contains("HASH_ONLY"));
        assert!(!keys.contains("CLEARED"));
        assert!(!keys.contains("OUTSIDE_SECRET"));
    }

    #[test]
    fn repoint_protocol_bindings_migrates_staged_bindings() {
        let root = tempfile::tempdir().unwrap();
        let index_path = root.path().join("credentials.json");
        let staged = root.path().join("staged_proto");
        let promoted = root.path().join("protocols").join("promoted_proto");
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::create_dir_all(&promoted).unwrap();
        let staged_canonical = staged.canonicalize().unwrap();

        let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
        let mut vault = CredentialsVault::load(index_path.clone(), Arc::clone(&store)).unwrap();
        let entry = vault
            .add_single(
                "PII Key",
                Some("PII_KEY".to_string()),
                "secret-value-for-migration-123",
            )
            .unwrap();
        vault
            .bind_protocol_var(&staged, "PII_KEY", &entry.id, None)
            .unwrap();
        assert!(vault.bindings_for_protocol(&staged).is_some());

        // Simulate moving/deleting the staging directory before repointing.
        std::fs::remove_dir_all(&staged).unwrap();
        assert!(vault
            .repoint_protocol_bindings(&[&staged, &staged_canonical], &promoted)
            .unwrap());

        assert!(vault.bindings_for_protocol(&staged).is_none());
        assert!(vault.bindings_for_protocol(&staged_canonical).is_none());
        let bound = vault
            .bindings_for_protocol(&promoted)
            .expect("promoted dir carries migrated binding");
        assert_eq!(bound["PII_KEY"].entry_id, entry.id);

        // Reload from disk to verify credentials.json persisted the migration.
        let reloaded = CredentialsVault::load(index_path, store).unwrap();
        assert!(reloaded.bindings_for_protocol(&staged_canonical).is_none());
        assert_eq!(
            reloaded
                .bindings_for_protocol(&promoted)
                .expect("persisted migrated binding")["PII_KEY"]
                .entry_id,
            entry.id
        );
    }
}
