//! **Add database** form: type picker, type-specific fields, connection-string
//! paste, **Test connection** (over [`DatabaseSession`]), encryption default,
//! and **Allow writing** (off by default).
//!
//! Secret values typed or pasted into the form stay in [`Zeroizing`] buffers,
//! are wiped on drop, and are scrubbed from any Test connection error message
//! before display.

use std::collections::BTreeMap;

use arc::spec::{Connection, ConnectionType};
use brightfield_workbench::chrome;
use meridian_design::semantic;
use meridian_egui::{button, Button, Callout, CalloutTone, MeridianUi as _, Weight};
use zeroize::{Zeroize, Zeroizing};

use crate::connection_string;
use crate::database_session::{
    Answer, DatabaseSession, Opening, Request, RequestId, Sent, SessionState,
};
use crate::databases::{
    apply_encryption_option, connection_slug, is_local_host, SavedDatabase, SavedDatabases,
};
use crate::edition::{Capability, Edition};
use crate::run::Runner;
use crate::secrets::{CredentialUpdate, CredentialsVault, GroupTemplate, SecretBinding};

/// Modal title when adding a new database.
pub const TITLE_ADD: &str = "Add database";

/// Modal title when editing an existing saved database.
pub const TITLE_EDIT: &str = "Edit database";

/// Maximum height of the scrollable field list so the footer stays visible on
/// short windows.
const FORM_HEIGHT_BUDGET: f32 = 420.0;

/// Database types shown in the Add database form, in presentation order.
pub const FORM_TYPES: &[ConnectionType] = &[
    ConnectionType::Postgres,
    ConnectionType::Mysql,
    ConnectionType::Sqlite,
    ConnectionType::Duckdb,
    ConnectionType::Bigquery,
    ConnectionType::Snowflake,
];

/// Human-readable display label for a [`ConnectionType`] in the form.
#[must_use]
pub const fn type_label(kind: ConnectionType) -> &'static str {
    match kind {
        ConnectionType::Postgres => "Postgres",
        ConnectionType::Mysql => "MySQL",
        ConnectionType::Sqlite => "SQLite",
        ConnectionType::Duckdb => "DuckDB",
        ConnectionType::Bigquery => "BigQuery",
        ConnectionType::Snowflake => "Snowflake",
        ConnectionType::Ducklake => "DuckLake",
        ConnectionType::Motherduck => "MotherDuck",
        ConnectionType::Athena => "Athena",
        ConnectionType::Redshift => "Redshift",
    }
}

/// Whether `kind` requires Brightfield Studio (i.e. cannot run in the managed
/// App Store edition).
#[must_use]
pub const fn requires_studio(kind: ConnectionType) -> bool {
    matches!(
        kind,
        ConnectionType::Bigquery
            | ConnectionType::Snowflake
            | ConnectionType::Motherduck
            | ConnectionType::Athena
            | ConnectionType::Redshift
    )
}

/// Whether `edition` allows adding and connecting to `kind`.
#[must_use]
pub fn type_available(kind: ConnectionType, edition: Edition) -> bool {
    edition.allows(Capability::ExtensionInstall) || !requires_studio(kind)
}

/// Result of pressing **Test connection**.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestStatus {
    Idle,
    Testing,
    /// Connected and listed `table_count` tables (and views).
    Connected {
        table_count: usize,
        message: String,
    },
    /// Failed with one plain-English, secret-scrubbed sentence.
    Failed(String),
}

struct ActiveTest {
    session: DatabaseSession,
    request_id: RequestId,
}

/// What the form's footer buttons request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseFormAction {
    TestConnection,
    Save,
    Cancel,
}

/// State of the Add / Edit database form.
pub struct DatabaseForm {
    /// When editing an existing saved database, its `id`.
    pub editing_id: Option<String>,
    /// Existing credential entry ID when editing.
    pub existing_credential: Option<String>,
    /// Original normalised address when editing, so changing the address or
    /// type detaches the previous Keychain credential instead of sending it
    /// to another server.
    saved_address: Option<crate::secrets::Address>,
    pub edition: Edition,
    pub kind: ConnectionType,
    pub name: String,
    /// Temporary paste field; cleared immediately once applied so no password
    /// lingers in plain text.
    pub connection_string_input: Zeroizing<String>,
    pub host: String,
    pub port: String,
    pub database: String,
    pub schema: String,
    pub path: String,
    pub billing_project: String,
    pub warehouse: String,
    pub role: String,
    /// Non-secret connection options preserved across paste, edit, and save
    /// (such as stricter `sslmode: verify-full`, `ssl_mode: VERIFY_CA`,
    /// `ssl_ca`, and `connect_timeout`).
    pub options: BTreeMap<String, String>,
    pub user: String,
    pub password: Zeroizing<String>,
    pub password_revealed: bool,
    pub service_account_json: Zeroizing<String>,
    pub require_encryption: bool,
    pub encryption_touched: bool,
    /// Tracks whether `host` was local on the previous edit so moving from a
    /// local host to a remote host re-enables encryption by default.
    last_host_local: bool,
    pub allow_writing: bool,
    pub error: Option<String>,
    pub test_status: TestStatus,
    active_test: Option<ActiveTest>,
}

impl std::fmt::Debug for DatabaseForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DatabaseForm")
            .field("editing_id", &self.editing_id)
            .field("kind", &self.kind)
            .field("name", &self.name)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("allow_writing", &self.allow_writing)
            .field("require_encryption", &self.require_encryption)
            .field("password", &"<redacted>")
            .field("test_status", &self.test_status)
            .finish_non_exhaustive()
    }
}

impl DatabaseForm {
    /// Start a new **Add database** form for `edition`, defaulting to Postgres
    /// with **Allow writing** off.
    #[must_use]
    pub fn new(edition: Edition) -> Self {
        Self {
            editing_id: None,
            existing_credential: None,
            saved_address: None,
            edition,
            kind: ConnectionType::Postgres,
            name: String::new(),
            connection_string_input: Zeroizing::new(String::new()),
            host: String::new(),
            port: "5432".to_string(),
            database: String::new(),
            schema: String::new(),
            path: String::new(),
            billing_project: String::new(),
            warehouse: String::new(),
            role: String::new(),
            options: BTreeMap::new(),
            user: String::new(),
            password: Zeroizing::new(String::new()),
            password_revealed: false,
            service_account_json: Zeroizing::new(String::new()),
            require_encryption: true,
            encryption_touched: false,
            last_host_local: false,
            allow_writing: false,
            error: None,
            test_status: TestStatus::Idle,
            active_test: None,
        }
    }

    /// Populate a form to edit an existing [`SavedDatabase`] without reading
    /// its Keychain secret values.
    #[must_use]
    pub fn editing(saved: &SavedDatabase, edition: Edition) -> Self {
        let mut form = Self::new(edition);
        form.editing_id = Some(saved.id.clone());
        form.existing_credential = saved.credential.clone();
        form.saved_address = Some(crate::secrets::Address::of(&saved.connection));
        form.kind = saved.connection.r#type;
        form.name = saved.name.clone();
        form.host = saved.connection.host.clone().unwrap_or_default();
        form.port = saved
            .connection
            .port
            .map(|p| p.to_string())
            .unwrap_or_else(|| default_port_str(saved.connection.r#type).to_string());
        form.database = saved.connection.database.clone().unwrap_or_default();
        form.schema = saved.connection.schema.clone().unwrap_or_default();
        form.path = saved.connection.path.clone().unwrap_or_default();
        form.billing_project = saved
            .connection
            .options
            .get("billing_project")
            .cloned()
            .unwrap_or_default();
        form.warehouse = saved
            .connection
            .options
            .get("warehouse")
            .cloned()
            .unwrap_or_default();
        form.role = saved
            .connection
            .options
            .get("role")
            .cloned()
            .unwrap_or_default();
        form.options = saved.connection.options.clone();
        form.require_encryption = match saved.connection.r#type {
            ConnectionType::Postgres => saved.connection.options.get("sslmode").is_some_and(|v| {
                !matches!(
                    v.to_ascii_lowercase().as_str(),
                    "disable" | "allow" | "prefer"
                )
            }),
            ConnectionType::Mysql => saved.connection.options.get("ssl_mode").is_some_and(|v| {
                !matches!(v.to_ascii_uppercase().as_str(), "DISABLED" | "PREFERRED")
            }),
            _ => false,
        };
        form.encryption_touched = match saved.connection.r#type {
            ConnectionType::Postgres => saved.connection.options.contains_key("sslmode"),
            ConnectionType::Mysql => saved.connection.options.contains_key("ssl_mode"),
            _ => false,
        };
        form.last_host_local = is_local_host(&form.host);
        form.allow_writing = saved.allow_writing;
        form
    }

    /// Change the selected database type, updating the default port, clearing
    /// newly entered type-specific credential inputs, recomputing encryption
    /// defaults, and clearing any previous test result.
    pub fn set_kind(&mut self, kind: ConnectionType) {
        if !type_available(kind, self.edition) {
            return;
        }
        if self.kind != kind {
            self.kind = kind;
            self.port = default_port_str(kind).to_string();
            self.options.clear();
            self.user.clear();
            self.password = Zeroizing::new(String::new());
            self.password_revealed = false;
            self.service_account_json = Zeroizing::new(String::new());
            self.encryption_touched = false;
            self.sync_encryption_default();
            self.error = None;
            self.clear_test();
        }
    }

    /// Parse `text` as a connection string, fill the form's fields, move any
    /// password into the Keychain field, and wipe the paste buffer before
    /// parsing so a malformed string leaves no password visible
    /// (`security_hardening_atomic_sheet_links_concurrent_index_manifest_toctou_and_form_rules`).
    ///
    /// # Errors
    ///
    /// Returns a password-free error message if the string cannot be parsed or
    /// names a database type unavailable in this edition.
    pub fn paste_connection_string(&mut self, text: &str) -> Result<(), String> {
        let raw = Zeroizing::new(text.to_string());
        self.connection_string_input = Zeroizing::new(String::new());
        let (conn, mut creds) = connection_string::parse(raw.as_str())?;
        if !type_available(conn.r#type, self.edition) {
            for val in creds.values_mut() {
                val.zeroize();
            }
            return Err(format!(
                "{} needs Brightfield Studio.",
                type_label(conn.r#type)
            ));
        }

        self.kind = conn.r#type;
        self.host = conn.host.clone().unwrap_or_default();
        self.last_host_local = is_local_host(&self.host);
        self.port = conn
            .port
            .map(|p| p.to_string())
            .unwrap_or_else(|| default_port_str(conn.r#type).to_string());
        self.database = conn.database.clone().unwrap_or_default();
        self.schema = conn.schema.clone().unwrap_or_default();
        self.path = conn.path.clone().unwrap_or_default();
        self.billing_project.clear();
        self.warehouse.clear();
        self.role.clear();
        self.options = conn.options.clone();
        self.encryption_touched = false;

        match conn.r#type {
            ConnectionType::Postgres => {
                if let Some(ssl) = conn.options.get("sslmode") {
                    self.require_encryption = !matches!(
                        ssl.to_ascii_lowercase().as_str(),
                        "disable" | "allow" | "prefer"
                    );
                    self.encryption_touched = true;
                } else {
                    self.sync_encryption_default();
                }
            }
            ConnectionType::Mysql => {
                if let Some(ssl) = conn.options.get("ssl_mode") {
                    self.require_encryption =
                        !matches!(ssl.to_ascii_uppercase().as_str(), "DISABLED" | "PREFERRED");
                    self.encryption_touched = true;
                } else {
                    self.sync_encryption_default();
                }
            }
            _ => {}
        }

        // Clear previous credentials and detach any existing Keychain link on a
        // successful paste so a string without a password cannot reuse the
        // earlier database's password on a different host
        // (`editing_a_saved_database_detaches_prior_credential_on_paste_or_host_change`).
        self.existing_credential = None;
        self.user.clear();
        self.password = Zeroizing::new(String::new());
        self.password_revealed = false;
        self.service_account_json = Zeroizing::new(String::new());
        if let Some(u) = creds.remove("user") {
            self.user = u;
        }
        if let Some(p) = creds.remove("password") {
            self.password = Zeroizing::new(p);
        }
        for val in creds.values_mut() {
            val.zeroize();
        }
        self.error = None;
        self.clear_test();
        Ok(())
    }

    /// Update `require_encryption` from `host` locality, re-enabling encryption
    /// when moving from a local host to a remote host unless the explorer
    /// explicitly chose a setting for that remote target.
    pub fn sync_encryption_default(&mut self) {
        let now_local = is_local_host(&self.host);
        if self.last_host_local && !now_local {
            self.encryption_touched = false;
        }
        self.last_host_local = now_local;
        if !self.encryption_touched
            && matches!(self.kind, ConnectionType::Postgres | ConnectionType::Mysql)
        {
            self.require_encryption = !now_local;
        }
    }

    /// Build the non-secret [`Connection`] and raw credential slot values from
    /// the current form inputs.
    ///
    /// # Errors
    ///
    /// Returns a plain-English validation message if a required field is missing
    /// or malformed.
    pub fn build_connection(&self) -> Result<(Connection, BTreeMap<String, String>), String> {
        if !type_available(self.kind, self.edition) {
            return Err(format!(
                "{} needs Brightfield Studio.",
                type_label(self.kind)
            ));
        }

        let mut options = self.options.clone();
        let mut creds = BTreeMap::new();
        let mut host = None;
        let mut port = None;
        let mut database = None;
        let mut schema = None;
        let mut path = None;

        match self.kind {
            ConnectionType::Postgres | ConnectionType::Mysql => {
                let h = self.host.trim();
                if h.is_empty() {
                    return Err("Enter a host address.".to_string());
                }
                host = Some(h.to_string());
                let p_str = self.port.trim();
                if !p_str.is_empty() {
                    let parsed = p_str
                        .parse::<u16>()
                        .map_err(|_| "Port must be a whole number from 1 to 65535.".to_string())?;
                    if parsed == 0 {
                        return Err("Port must be a whole number from 1 to 65535.".to_string());
                    }
                    port = Some(parsed);
                }
                let db = self.database.trim();
                if !db.is_empty() {
                    database = Some(db.to_string());
                }
                if self.kind == ConnectionType::Postgres {
                    let sc = self.schema.trim();
                    if !sc.is_empty() {
                        schema = Some(sc.to_string());
                    }
                }
                if !self.user.trim().is_empty() {
                    creds.insert("user".to_string(), self.user.trim().to_string());
                }
                if !self.password.is_empty() {
                    creds.insert("password".to_string(), self.password.as_str().to_string());
                }
            }
            ConnectionType::Sqlite | ConnectionType::Duckdb => {
                let p = self.path.trim();
                if p.is_empty() {
                    return Err("Choose or enter the database file path.".to_string());
                }
                let expanded = if let Some(rest) = p.strip_prefix("~/") {
                    std::env::var_os("HOME")
                        .map(|h| std::path::PathBuf::from(h).join(rest))
                        .map(|pb| pb.display().to_string())
                        .unwrap_or_else(|| p.to_string())
                } else {
                    p.to_string()
                };
                if !std::path::Path::new(&expanded).is_absolute() {
                    return Err("Enter a full file path starting with / (for example, \
                         /path/to/database.sqlite) so this saved database points to the same file \
                         in every Protocol."
                        .to_string());
                }
                path = Some(expanded);
            }
            ConnectionType::Bigquery => {
                let proj = self.database.trim();
                if proj.is_empty() {
                    return Err("Enter the BigQuery project.".to_string());
                }
                database = Some(proj.to_string());
                let bp = self.billing_project.trim();
                if bp.is_empty() {
                    options.remove("billing_project");
                } else {
                    options.insert("billing_project".to_string(), bp.to_string());
                }
                if !self.service_account_json.trim().is_empty() {
                    creds.insert(
                        "service_account_json".to_string(),
                        self.service_account_json.as_str().to_string(),
                    );
                }
            }
            ConnectionType::Snowflake => {
                let acct = self.host.trim();
                if acct.is_empty() {
                    return Err("Enter the Snowflake account.".to_string());
                }
                host = Some(acct.to_string());
                let db = self.database.trim();
                if !db.is_empty() {
                    database = Some(db.to_string());
                }
                let sc = self.schema.trim();
                if !sc.is_empty() {
                    schema = Some(sc.to_string());
                }
                let wh = self.warehouse.trim();
                if wh.is_empty() {
                    options.remove("warehouse");
                } else {
                    options.insert("warehouse".to_string(), wh.to_string());
                }
                let rl = self.role.trim();
                if rl.is_empty() {
                    options.remove("role");
                } else {
                    options.insert("role".to_string(), rl.to_string());
                }
                if !self.user.trim().is_empty() {
                    creds.insert("user".to_string(), self.user.trim().to_string());
                }
                if !self.password.is_empty() {
                    creds.insert("password".to_string(), self.password.as_str().to_string());
                }
            }
            _ => {
                return Err(format!(
                    "{} is not supported in this form.",
                    type_label(self.kind)
                ));
            }
        }

        let mut conn = Connection {
            r#type: self.kind,
            host,
            port,
            database,
            schema,
            path,
            read_only: None,
            options,
            credentials: BTreeMap::new(),
        };
        if matches!(self.kind, ConnectionType::Postgres | ConnectionType::Mysql) {
            apply_encryption_option(&mut conn, self.require_encryption);
        }

        Ok((conn, creds))
    }

    /// Build a [`DatabaseSession`] [`Opening`] from the form's current values
    /// (falling back to existing Keychain values when editing and a password
    /// field was left blank).
    ///
    /// # Errors
    ///
    /// Returns an error if the form inputs are invalid or Keychain reading fails.
    pub fn build_test_opening(&self, vault: &CredentialsVault) -> Result<Opening, String> {
        let (mut conn, creds) = self.build_connection()?;
        let label = if self.name.trim().is_empty() {
            type_label(self.kind)
        } else {
            self.name.trim()
        };
        let conn_name = connection_slug(label, self.kind);
        conn.read_only = Some(true);

        let can_reuse = self.can_reuse_existing_credential(&conn);
        let mut secrets = BTreeMap::new();
        for (slot, val) in creds {
            let env_var = format!("{conn_name}_{slot}").to_ascii_uppercase();
            conn.credentials.insert(slot.clone(), env_var.clone());
            secrets.insert(
                env_var,
                Sent {
                    value: val,
                    from: SecretBinding {
                        entry_id: if can_reuse {
                            self.existing_credential.clone().unwrap_or_default()
                        } else {
                            String::new()
                        },
                        slot: Some(slot),
                        grant: None,
                    },
                },
            );
        }

        // When editing an existing database at the same address and type, pull
        // unfilled slots from Keychain; otherwise keep the opening free of the
        // old credential
        // (`editing_a_saved_database_detaches_prior_credential_on_paste_or_host_change`).
        if can_reuse {
            if let Some(cred_id) = self.existing_credential.as_deref() {
                if let Some(entry) = vault.entry(cred_id) {
                    for (arc_slot, vault_slot) in
                        crate::databases::credential_slots_for_type(self.kind, entry)
                    {
                        if conn.credentials.contains_key(arc_slot) {
                            continue;
                        }
                        if let Some(val) =
                            vault
                                .read_secret_value(cred_id, vault_slot.as_deref())
                                .map_err(|e| format!("Could not read saved credentials: {e}"))?
                        {
                            if !val.trim().is_empty() {
                                let env_var =
                                    format!("{conn_name}_{arc_slot}").to_ascii_uppercase();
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

    /// Start **Test connection** using `runner`, waking the window via `wake`.
    pub fn begin_test_connection(
        &mut self,
        runner: &Runner,
        vault: &CredentialsVault,
        wake: impl Fn() + Send + 'static,
    ) {
        match self.build_test_opening(vault) {
            Ok(opening) => {
                let session = DatabaseSession::open(runner, opening, wake);
                self.test_connection_with(session);
            }
            Err(err) => {
                self.test_status = TestStatus::Failed(self.scrub(&err));
                self.active_test = None;
            }
        }
    }

    /// Start **Test connection** over a caller-supplied [`DatabaseSession`]
    /// (for scripted or real-SQLite tests).
    pub fn test_connection_with(&mut self, mut session: DatabaseSession) {
        let request_id = session.ask(Request::Tables);
        self.test_status = TestStatus::Testing;
        self.active_test = Some(ActiveTest {
            session,
            request_id,
        });
    }

    /// Poll an in-flight **Test connection** session, updating [`Self::test_status`]
    /// and closing the session as soon as it answers or fails.
    pub fn poll_test(&mut self) -> bool {
        let Some(active) = self.active_test.as_mut() else {
            return false;
        };
        let answers = active.session.poll();
        let req_id = active.request_id;
        for (id, res) in answers {
            if id != req_id {
                continue;
            }
            match res {
                Ok(Answer::Tables(tables)) => {
                    let count = tables.len();
                    let msg = format_table_count(count);
                    self.test_status = TestStatus::Connected {
                        table_count: count,
                        message: msg,
                    };
                }
                Ok(_) => {
                    self.test_status = TestStatus::Failed(
                        "The database returned an unexpected answer.".to_string(),
                    );
                }
                Err(err) => {
                    let msg = self.scrub(&first_sentence(&err.message));
                    self.test_status = TestStatus::Failed(msg);
                }
            }
            self.active_test = None;
            return true;
        }
        if let SessionState::Ended(err) = active.session.state().clone() {
            let raw = err
                .map(|e| e.message)
                .unwrap_or_else(|| "Could not connect to this database.".to_string());
            self.test_status = TestStatus::Failed(self.scrub(&first_sentence(&raw)));
            self.active_test = None;
            return true;
        }
        false
    }

    /// Whether a **Test connection** request is currently in flight.
    #[must_use]
    pub fn is_testing(&self) -> bool {
        self.active_test.is_some()
    }

    /// Cancel any in-flight test and reset [`Self::test_status`] to Idle.
    pub fn clear_test(&mut self) {
        self.active_test = None;
        self.test_status = TestStatus::Idle;
    }

    /// Whether the form may reuse `self.existing_credential` for `conn`
    /// (`editing_a_saved_database_detaches_prior_credential_on_paste_or_host_change`).
    fn can_reuse_existing_credential(&self, conn: &Connection) -> bool {
        self.existing_credential.is_some()
            && !matches!(conn.r#type, ConnectionType::Sqlite | ConnectionType::Duckdb)
            && self
                .saved_address
                .as_ref()
                .is_some_and(|saved| *saved == crate::secrets::Address::of(conn))
    }

    /// Validate and save the form into `databases` and `vault`.
    ///
    /// Passwords are stored in Keychain through `vault` and never written to
    /// `databases.json`. If saving `databases.json` fails, any newly created
    /// Keychain entry is deleted and `databases` keeps its previous list.
    ///
    /// # Errors
    ///
    /// Returns a plain-English error message if validation, Keychain storage,
    /// or `databases.json` persistence fails.
    pub fn save_into(
        &self,
        databases: &mut SavedDatabases,
        vault: &mut CredentialsVault,
    ) -> Result<SavedDatabase, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Give this database a name.".to_string());
        }
        let (conn, mut creds) = self.build_connection()?;

        let res = if let Some(editing_id) = self.editing_id.as_deref() {
            let prev_saved = databases
                .get(editing_id)
                .cloned()
                .ok_or_else(|| format!("Unknown saved database '{editing_id}'."))?;
            let reusable_cred_id = self.existing_credential.as_deref().filter(|cid| {
                self.can_reuse_existing_credential(&conn) && vault.entry(cid).is_some()
            });
            if let Some(existing_id) = reusable_cred_id {
                let updated = databases.update(
                    editing_id,
                    name,
                    conn,
                    Some(existing_id.to_string()),
                    self.allow_writing,
                )?;
                if !creds.is_empty() {
                    let group_slots: BTreeMap<String, Option<Zeroizing<String>>> = creds
                        .iter()
                        .map(|(k, v)| (k.clone(), Some(Zeroizing::new(v.clone()))))
                        .collect();
                    if let Err(err) = vault.update(
                        existing_id,
                        CredentialUpdate {
                            label: Some(name.to_string()),
                            group_slots,
                            ..CredentialUpdate::default()
                        },
                    ) {
                        let _ = databases.update(
                            editing_id,
                            prev_saved.name,
                            prev_saved.connection,
                            prev_saved.credential,
                            prev_saved.allow_writing,
                        );
                        for val in creds.values_mut() {
                            val.zeroize();
                        }
                        return Err(format!("Could not update saved credentials: {err}"));
                    }
                }
                Ok(updated)
            } else {
                let mut newly_created_cred: Option<String> = None;
                let cred_id = if !creds.is_empty()
                    && !matches!(conn.r#type, ConnectionType::Sqlite | ConnectionType::Duckdb)
                {
                    let template = template_for_type(self.kind);
                    let entry = vault
                        .add_group(name, template, &creds)
                        .map_err(|e| format!("Could not save credentials to Keychain: {e}"))?;
                    newly_created_cred = Some(entry.id.clone());
                    Some(entry.id)
                } else {
                    None
                };
                match databases.update(editing_id, name, conn, cred_id, self.allow_writing) {
                    Ok(saved) => {
                        if let Some(old_cid) = prev_saved.credential.as_deref() {
                            if Some(old_cid) != saved.credential.as_deref()
                                && !databases.owns_credential(old_cid)
                            {
                                let _ = vault.delete(old_cid);
                            }
                        }
                        Ok(saved)
                    }
                    Err(err) => {
                        if let Some(id) = newly_created_cred {
                            let _ = vault.delete(&id);
                        }
                        Err(err)
                    }
                }
            }
        } else {
            let mut newly_created_cred: Option<String> = None;
            let cred_id = if !creds.is_empty() {
                let template = template_for_type(self.kind);
                let entry = vault
                    .add_group(name, template, &creds)
                    .map_err(|e| format!("Could not save credentials to Keychain: {e}"))?;
                newly_created_cred = Some(entry.id.clone());
                Some(entry.id)
            } else {
                None
            };
            match databases.add(name, conn, cred_id, self.allow_writing) {
                Ok(saved) => Ok(saved),
                Err(err) => {
                    if let Some(id) = newly_created_cred {
                        let _ = vault.delete(&id);
                    }
                    Err(err)
                }
            }
        };

        for val in creds.values_mut() {
            val.zeroize();
        }
        res
    }

    /// Scrub any secret currently held in this form from `text`.
    fn scrub(&self, text: &str) -> String {
        let mut out = text.to_string();
        for secret in [self.password.as_str(), self.service_account_json.as_str()] {
            if !secret.is_empty() && out.contains(secret) {
                out = out.replace(secret, "[redacted]");
            }
        }
        out
    }
}

fn default_port_str(kind: ConnectionType) -> &'static str {
    match kind {
        ConnectionType::Postgres => "5432",
        ConnectionType::Mysql => "3306",
        _ => "",
    }
}

fn template_for_type(kind: ConnectionType) -> GroupTemplate {
    match kind {
        ConnectionType::Postgres => GroupTemplate::Postgres,
        ConnectionType::Mysql => GroupTemplate::Mysql,
        ConnectionType::Snowflake => GroupTemplate::Snowflake,
        ConnectionType::Bigquery => GroupTemplate::BigQuery,
        _ => GroupTemplate::Custom,
    }
}

fn format_table_count(count: usize) -> String {
    match count {
        0 => "Connected. No tables found.".to_string(),
        1 => "Connected. Found 1 table.".to_string(),
        n => format!("Connected. Found {n} tables."),
    }
}

fn first_sentence(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Could not connect to this database.".to_string();
    }
    let line = trimmed.lines().next().unwrap_or(trimmed).trim();
    if line.ends_with('.') || line.ends_with('!') || line.ends_with('?') {
        line.to_string()
    } else {
        format!("{line}.")
    }
}

/// Draw the Add / Edit database form body inside a modal.
#[must_use]
pub fn body(ui: &mut egui::Ui, form: &mut DatabaseForm) -> Option<DatabaseFormAction> {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let mut action = None;

    // Snapshot connection-affecting fields before drawing so any edit to them
    // clears a stale or in-flight Test connection result (while renaming or
    // toggling Allow writing keeps it).
    let conn_snapshot_before = connection_fingerprint(form);

    if let Some(err) = form.error.clone() {
        Callout::new(CalloutTone::Warning, "Could not save this database")
            .body(&err)
            .show(ui);
        ui.add_space(t.section_gap);
    }

    egui::ScrollArea::vertical()
        .id_salt("database-form-fields")
        .max_height(FORM_HEIGHT_BUDGET)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            // Database type picker.
            ui.label(egui::RichText::new("Database type").strong());
            ui.add_space(t.space[1]);
            ui.horizontal_wrapped(|ui| {
                for &kind in FORM_TYPES {
                    let available = type_available(kind, form.edition);
                    let label = if available {
                        type_label(kind).to_string()
                    } else {
                        format!("{} (Brightfield Studio)", type_label(kind))
                    };
                    if available {
                        if ui.selectable_label(form.kind == kind, label).clicked() {
                            form.set_kind(kind);
                        }
                    } else {
                        let drawn = button(
                            ui,
                            Button::new(&label)
                                .dense()
                                .unavailable("Brightfield Studio"),
                        );
                        if let Some(anchor) = drawn.pointed_unavailable {
                            let _ = meridian_egui::Popover::show_reason(
                                ui.ctx(),
                                ("db-type-studio", type_label(kind)),
                                anchor,
                                "Brightfield Studio",
                                None,
                            );
                        }
                    }
                }
            });

            ui.add_space(t.section_gap);

            // Name field.
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.add(
                    egui::TextEdit::singleline(&mut form.name)
                        .hint_text("For example, shop_db")
                        .desired_width(240.0),
                );
            });

            // Connection string paste for network databases.
            if matches!(
                form.kind,
                ConnectionType::Postgres
                    | ConnectionType::Mysql
                    | ConnectionType::Sqlite
                    | ConnectionType::Duckdb
            ) {
                ui.add_space(t.space[2]);
                ui.horizontal(|ui| {
                    ui.label("Connection string");
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut *form.connection_string_input)
                            .password(true)
                            .hint_text("Paste a connection string to fill these fields")
                            .desired_width(240.0),
                    );
                    let apply_clicked =
                        button(ui, Button::new("Fill").weight(Weight::Quiet).dense()).clicked;
                    if apply_clicked
                        || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        let pasted = std::mem::replace(
                            &mut form.connection_string_input,
                            Zeroizing::new(String::new()),
                        );
                        if !pasted.trim().is_empty() {
                            if let Err(err) = form.paste_connection_string(pasted.as_str()) {
                                form.error = Some(err);
                            }
                        }
                    }
                });
            }

            ui.add_space(t.section_gap);

            match form.kind {
                ConnectionType::Postgres | ConnectionType::Mysql => {
                    ui.label(
                        egui::RichText::new(
                            "Use a read-only database account unless you plan to allow writing.",
                        )
                        .small()
                        .color(secondary),
                    );
                    ui.add_space(t.space[2]);

                    ui.horizontal(|ui| {
                        ui.label("Host");
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut form.host)
                                .hint_text("db.example.com")
                                .desired_width(220.0),
                        );
                        if resp.changed() {
                            form.sync_encryption_default();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Port");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.port)
                                .desired_width(90.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Database");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.database)
                                .desired_width(220.0),
                        );
                    });
                    if form.kind == ConnectionType::Postgres {
                        ui.horizontal(|ui| {
                            ui.label("Schema");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.schema)
                                    .hint_text("Optional")
                                    .desired_width(220.0),
                            );
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label("User");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.user)
                                .desired_width(220.0),
                        );
                    });
                    password_field(ui, form, "Saved in your Keychain");
                    ui.add_space(t.space[2]);
                    if ui
                        .checkbox(&mut form.require_encryption, "Require encryption")
                        .changed()
                    {
                        form.encryption_touched = true;
                    }
                }
                ConnectionType::Sqlite | ConnectionType::Duckdb => {
                    ui.horizontal(|ui| {
                        ui.label("File path");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.path)
                                .hint_text("/path/to/database.sqlite")
                                .desired_width(280.0),
                        );
                    });
                }
                ConnectionType::Bigquery => {
                    ui.horizontal(|ui| {
                        ui.label("Project");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.database)
                                .desired_width(220.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Billing project");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.billing_project)
                                .hint_text("Optional")
                                .desired_width(220.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Service account JSON");
                        ui.add(
                            egui::TextEdit::singleline(&mut *form.service_account_json)
                                .password(true)
                                .hint_text("Optional; leave blank for default sign-in")
                                .desired_width(220.0),
                        );
                    });
                }
                ConnectionType::Snowflake => {
                    ui.horizontal(|ui| {
                        ui.label("Account");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.host)
                                .desired_width(220.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Database");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.database)
                                .desired_width(220.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Warehouse");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.warehouse)
                                .hint_text("Optional")
                                .desired_width(220.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Role");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.role)
                                .hint_text("Optional")
                                .desired_width(220.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("User");
                        ui.add(
                            egui::TextEdit::singleline(&mut form.user)
                                .desired_width(220.0),
                        );
                    });
                    password_field(ui, form, "Saved in your Keychain");
                }
                _ => {}
            }

            ui.add_space(t.space[2]);
            ui.checkbox(&mut form.allow_writing, "Allow writing");
            ui.label(
                egui::RichText::new(
                    "Off by default. When off, Brightfield attaches this database read-only on every Run.",
                )
                .small()
                .color(secondary),
            );

            if connection_fingerprint(form) != conn_snapshot_before {
                form.clear_test();
            }

            // Test connection readout.
            match &form.test_status {
                TestStatus::Idle => {}
                TestStatus::Testing => {
                    ui.add_space(t.space[2]);
                    ui.label(
                        egui::RichText::new("Testing connection...")
                            .small()
                            .color(secondary),
                    );
                }
                TestStatus::Connected { message, .. } => {
                    ui.add_space(t.space[2]);
                    Callout::new(CalloutTone::Info, message).show(ui);
                }
                TestStatus::Failed(message) => {
                    ui.add_space(t.space[2]);
                    Callout::new(CalloutTone::Warning, "Connection failed")
                        .body(message)
                        .show(ui);
                }
            }
        });

    ui.add_space(t.section_gap);
    let testing = form.is_testing();
    ui.horizontal(|ui| {
        if button(ui, Button::new("Cancel").weight(Weight::Quiet)).clicked {
            action = Some(DatabaseFormAction::Cancel);
        }
        let mut test_btn = Button::new("Test connection").weight(Weight::Quiet);
        if testing {
            test_btn = test_btn.unavailable("Testing connection now.");
        }
        let test_drawn = button(ui, test_btn);
        if test_drawn.clicked && !testing {
            action = Some(DatabaseFormAction::TestConnection);
        }
        let save_label = if form.editing_id.is_some() {
            "Save changes"
        } else {
            "Save database"
        };
        if button(ui, Button::new(save_label).weight(Weight::Primary)).clicked {
            action = Some(DatabaseFormAction::Save);
        }
    });

    action
}

fn connection_fingerprint(form: &DatabaseForm) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    form.kind.canonical_name().hash(&mut h);
    form.host.hash(&mut h);
    form.port.hash(&mut h);
    form.database.hash(&mut h);
    form.schema.hash(&mut h);
    form.path.hash(&mut h);
    form.billing_project.hash(&mut h);
    form.warehouse.hash(&mut h);
    form.role.hash(&mut h);
    form.options.hash(&mut h);
    form.user.hash(&mut h);
    form.password.as_str().hash(&mut h);
    form.service_account_json.as_str().hash(&mut h);
    form.require_encryption.hash(&mut h);
    h.finish()
}

fn password_field(ui: &mut egui::Ui, form: &mut DatabaseForm, hint: &str) {
    ui.horizontal(|ui| {
        ui.label("Password");
        ui.add(
            egui::TextEdit::singleline(&mut *form.password)
                .password(!form.password_revealed)
                .hint_text(hint)
                .desired_width(220.0),
        );
        let label = if form.password_revealed {
            "Hide"
        } else {
            "Reveal"
        };
        if button(ui, Button::new(label).weight(Weight::Quiet).dense()).clicked {
            form.password_revealed = !form.password_revealed;
        }
    });
}
