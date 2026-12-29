//! Parsing pasted database connection strings into `arc` [`Connection`] settings
//! and a separate map of credentials for the Keychain.
//!
//! Secret values (passwords, tokens) are separated into the returned credential
//! map rather than placed on [`Connection`] (`connection_strings_fill_the_form`
//! in `tests/databases.rs`).

use std::collections::BTreeMap;

use arc::spec::{Connection, ConnectionType};

/// The kind of database a connection string names, including types whose
/// `arc::spec::ConnectionType` lands in a later step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParsedKind {
    Known(ConnectionType),
    SqlServer,
    MongoDb,
}

/// Fields extracted from a pasted connection string, with credentials held
/// apart from non-secret connection settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedConnection {
    pub kind: ParsedKind,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub path: Option<String>,
    pub options: BTreeMap<String, String>,
    pub credentials: BTreeMap<String, String>,
}

/// Parse a pasted connection string into an [`arc::spec::Connection`] (holding
/// no secrets) and a map of logical credential slots to raw values for the
/// Keychain (`user`, `password`).
///
/// Supports `postgres://`, `postgresql://`, `mysql://`, `mysql2://`,
/// `sqlite://`, `sqlite3://`, `duckdb://`, and libpq `key=value` strings.
/// Recognises SQL Server (`Server=...;...`) and MongoDB (`mongodb://`,
/// `mongodb+srv://`) strings and returns a password-free message while those
/// types are not yet supported by the pinned engine.
///
/// # Errors
///
/// Returns a plain-English reason with no password or credential text when the
/// string cannot be read or names an unsupported database type.
pub fn parse(text: &str) -> Result<(Connection, BTreeMap<String, String>), String> {
    let parsed = parse_fields(text)?;
    let conn_type = match parsed.kind {
        ParsedKind::Known(t) => t,
        ParsedKind::SqlServer => {
            return Err(
                "SQL Server connections are not supported in this version yet.".to_string(),
            );
        }
        ParsedKind::MongoDb => {
            return Err("MongoDB connections are not supported in this version yet.".to_string());
        }
    };
    let conn = Connection {
        r#type: conn_type,
        host: parsed.host,
        port: parsed.port,
        database: parsed.database,
        schema: parsed.schema,
        path: parsed.path,
        read_only: None,
        options: parsed.options,
        credentials: BTreeMap::new(),
    };
    Ok((conn, parsed.credentials))
}

/// Parse any recognised database connection string into [`ParsedConnection`],
/// separating non-secret settings from credential values (`user`, `password`).
///
/// # Errors
///
/// Returns a password-free error message when the string is empty, unrecognised,
/// or malformed.
pub fn parse_fields(text: &str) -> Result<ParsedConnection, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Paste a connection string first.".to_string());
    }

    if let Some((scheme, rest)) = trimmed.split_once("://") {
        if is_valid_uri_scheme(scheme) {
            return match scheme.to_ascii_lowercase().as_str() {
                "postgres" | "postgresql" => parse_postgres_url(rest),
                "mysql" | "mysql2" => parse_mysql_url(rest),
                "sqlite" | "sqlite3" => parse_file_url(ConnectionType::Sqlite, rest),
                "duckdb" => parse_file_url(ConnectionType::Duckdb, rest),
                "mongodb" => parse_mongodb_url(rest, false),
                "mongodb+srv" => parse_mongodb_url(rest, true),
                _ => Err(
                    "Unrecognised database scheme. Expected postgres://, mysql://, sqlite://, \
                     duckdb://, mongodb://, or a SQL Server connection string."
                        .to_string(),
                ),
            };
        }
    }

    if looks_like_sql_server_kv(trimmed) {
        return parse_sql_server_kv(trimmed);
    }

    if looks_like_libpq_kv(trimmed) {
        return parse_libpq_kv(trimmed);
    }

    Err(
        "Could not read that connection string. Use postgres://, mysql://, sqlite://, \
         duckdb://, mongodb://, or Server=...;Database=...;."
            .to_string(),
    )
}

/// Decoded pieces of a `user:pass@host:port/db?k=v` URL body.
struct UrlParts {
    user: Option<String>,
    password: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    database: Option<String>,
    query: Vec<(String, String)>,
}

fn parse_url_parts(rest: &str) -> Result<UrlParts, String> {
    // Strip any fragment (#...) first only if it appears outside the userinfo.
    // Split authority from path/query carefully: authority ends at the first `/`, `?`, or `#`
    // that comes AFTER any `@` in the userinfo. Wait: passwords may contain percent-encoded
    // `/` or `?` or `#`, never raw ones in valid URLs, so we locate `/` or `?` first to bound
    // the authority, then split on the last `@` inside the authority.
    let (before_query, raw_query) = match rest.split_once('?') {
        Some((b, q)) => {
            let q = q.split('#').next().unwrap_or(q);
            (b, Some(q))
        }
        None => (rest.split('#').next().unwrap_or(rest), None),
    };

    let (authority, raw_path) = match before_query.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (before_query, None),
    };

    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };

    let (user, password) = match userinfo {
        None => (None, None),
        Some(ui) => match ui.split_once(':') {
            Some((u, p)) => (non_empty(percent_decode(u)?), non_empty(percent_decode(p)?)),
            None => (non_empty(percent_decode(ui)?), None),
        },
    };

    let (host, port) = parse_host_port(hostport)?;
    let database = match raw_path {
        Some(p) => {
            let segment = p.trim_matches('/');
            if segment.is_empty() {
                None
            } else {
                Some(percent_decode(segment)?)
            }
        }
        None => None,
    };

    let mut query = Vec::new();
    if let Some(q) = raw_query {
        for pair in q.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = match pair.split_once('=') {
                Some((k, v)) => (percent_decode(k)?, percent_decode(v)?),
                None => (percent_decode(pair)?, String::new()),
            };
            query.push((k, v));
        }
    }

    Ok(UrlParts {
        user,
        password,
        host,
        port,
        database,
        query,
    })
}

fn parse_host_port(hostport: &str) -> Result<(Option<String>, Option<u16>), String> {
    let trimmed = hostport.trim();
    if trimmed.is_empty() {
        return Ok((None, None));
    }
    if let Some(after_open) = trimmed.strip_prefix('[') {
        let Some((ipv6, rest)) = after_open.split_once(']') else {
            return Err("The host address is missing a closing bracket ']'.".to_string());
        };
        let host = non_empty(ipv6.to_string());
        let port = if let Some(p) = rest.strip_prefix(':') {
            Some(parse_port(p)?)
        } else if rest.is_empty() {
            None
        } else {
            return Err("Could not read the port after the host address.".to_string());
        };
        return Ok((host, port));
    }
    match trimmed.rsplit_once(':') {
        Some((h, p)) => {
            let port = if p.is_empty() {
                None
            } else {
                Some(parse_port(p)?)
            };
            Ok((non_empty(percent_decode(h)?), port))
        }
        None => Ok((non_empty(percent_decode(trimmed)?), None)),
    }
}

fn parse_port(raw: &str) -> Result<u16, String> {
    raw.trim()
        .parse::<u16>()
        .map_err(|_| "The port number must be a whole number from 1 to 65535.".to_string())
        .and_then(|p| {
            if p == 0 {
                Err("The port number must be a whole number from 1 to 65535.".to_string())
            } else {
                Ok(p)
            }
        })
}

fn parse_postgres_url(rest: &str) -> Result<ParsedConnection, String> {
    let parts = parse_url_parts(rest)?;
    let mut options = BTreeMap::new();
    let mut credentials = BTreeMap::new();
    let mut schema = None;
    let mut host = parts.host;
    let mut port = parts.port;
    let mut database = parts.database;

    if let Some(u) = parts.user {
        credentials.insert("user".to_string(), u);
    }
    if let Some(p) = parts.password {
        credentials.insert("password".to_string(), p);
    }

    for (k, v) in parts.query {
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        match k.to_ascii_lowercase().as_str() {
            "sslmode" => {
                options.insert("sslmode".to_string(), val.to_ascii_lowercase());
            }
            "connect_timeout" => {
                options.insert("connect_timeout".to_string(), val.to_string());
            }
            "schema" | "currentschema" => {
                schema = Some(val.to_string());
            }
            "host" if host.is_none() => {
                host = Some(val.to_string());
            }
            "port" if port.is_none() => {
                port = Some(parse_port(val)?);
            }
            "dbname" | "database" if database.is_none() => {
                database = Some(val.to_string());
            }
            "user" => {
                credentials
                    .entry("user".to_string())
                    .or_insert_with(|| val.to_string());
            }
            "password" => {
                credentials.entry("password".to_string()).or_insert(v);
            }
            _ => {}
        }
    }

    if host.is_none() {
        return Err("The Postgres connection string is missing a host.".to_string());
    }

    Ok(ParsedConnection {
        kind: ParsedKind::Known(ConnectionType::Postgres),
        host,
        port,
        database,
        schema,
        path: None,
        options,
        credentials,
    })
}

fn parse_mysql_url(rest: &str) -> Result<ParsedConnection, String> {
    let parts = parse_url_parts(rest)?;
    let mut options = BTreeMap::new();
    let mut credentials = BTreeMap::new();
    let mut host = parts.host;
    let mut port = parts.port;
    let mut database = parts.database;

    if let Some(u) = parts.user {
        credentials.insert("user".to_string(), u);
    }
    if let Some(p) = parts.password {
        credentials.insert("password".to_string(), p);
    }

    for (k, v) in parts.query {
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        match k.to_ascii_lowercase().as_str() {
            "ssl-mode" | "ssl_mode" | "sslmode" => {
                options.insert("ssl_mode".to_string(), val.to_ascii_uppercase());
            }
            "ssl-ca" | "ssl_ca" => {
                options.insert("ssl_ca".to_string(), val.to_string());
            }
            "host" if host.is_none() => {
                host = Some(val.to_string());
            }
            "port" if port.is_none() => {
                port = Some(parse_port(val)?);
            }
            "database" | "db" if database.is_none() => {
                database = Some(val.to_string());
            }
            "user" | "username" => {
                credentials
                    .entry("user".to_string())
                    .or_insert_with(|| val.to_string());
            }
            "password" => {
                credentials.entry("password".to_string()).or_insert(v);
            }
            _ => {}
        }
    }

    if host.is_none() {
        return Err("The MySQL connection string is missing a host.".to_string());
    }

    Ok(ParsedConnection {
        kind: ParsedKind::Known(ConnectionType::Mysql),
        host,
        port,
        database,
        schema: None,
        path: None,
        options,
        credentials,
    })
}

fn parse_file_url(kind: ConnectionType, rest: &str) -> Result<ParsedConnection, String> {
    let without_query = rest.split(['?', '#']).next().unwrap_or(rest);
    let path = percent_decode(without_query)?;
    let path = path.trim().to_string();
    if path.is_empty() {
        return Err(format!(
            "The {} connection string is missing a file path.",
            kind.canonical_name()
        ));
    }
    Ok(ParsedConnection {
        kind: ParsedKind::Known(kind),
        host: None,
        port: None,
        database: None,
        schema: None,
        path: Some(path),
        options: BTreeMap::new(),
        credentials: BTreeMap::new(),
    })
}

fn parse_mongodb_url(rest: &str, srv: bool) -> Result<ParsedConnection, String> {
    let parts = parse_url_parts(rest)?;
    let mut options = BTreeMap::new();
    let mut credentials = BTreeMap::new();

    if srv {
        options.insert("srv".to_string(), "true".to_string());
        options.insert("tls".to_string(), "true".to_string());
    }
    if let Some(u) = parts.user {
        credentials.insert("user".to_string(), u);
    }
    if let Some(p) = parts.password {
        credentials.insert("password".to_string(), p);
    }

    for (k, v) in parts.query {
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        match k.to_ascii_lowercase().as_str() {
            "authsource" => {
                options.insert("auth_source".to_string(), val.to_string());
            }
            "replicaset" => {
                options.insert("replica_set".to_string(), val.to_string());
            }
            "tls" | "ssl" => {
                options.insert("tls".to_string(), normalise_bool(val));
            }
            _ => {}
        }
    }

    if parts.host.is_none() {
        return Err("The MongoDB connection string is missing a host.".to_string());
    }

    Ok(ParsedConnection {
        kind: ParsedKind::MongoDb,
        host: parts.host,
        port: if srv { None } else { parts.port },
        database: parts.database,
        schema: None,
        path: None,
        options,
        credentials,
    })
}

fn looks_like_sql_server_kv(text: &str) -> bool {
    if !text.contains('=') {
        return false;
    }
    for (k, _) in split_semicolon_kv(text) {
        if matches!(
            k.to_ascii_lowercase().as_str(),
            "server" | "data source" | "initial catalog" | "trustservercertificate" | "user id"
        ) {
            return true;
        }
    }
    false
}

fn parse_sql_server_kv(text: &str) -> Result<ParsedConnection, String> {
    let mut host = None;
    let mut port = None;
    let mut database = None;
    let mut options = BTreeMap::new();
    let mut credentials = BTreeMap::new();

    for (k, v) in split_semicolon_kv(text) {
        match k.to_ascii_lowercase().as_str() {
            "server" | "data source" | "addr" | "address" => {
                let raw = v.trim();
                let raw = raw
                    .strip_prefix("tcp:")
                    .or_else(|| raw.strip_prefix("TCP:"))
                    .unwrap_or(raw);
                if let Some((h, p)) = raw.rsplit_once(',') {
                    host = non_empty(h.trim().to_string());
                    if !p.trim().is_empty() {
                        port = Some(parse_port(p)?);
                    }
                } else {
                    let (h, p) = parse_host_port(raw)?;
                    host = h;
                    port = p;
                }
            }
            "database" | "initial catalog" => {
                database = non_empty(v.trim().to_string());
            }
            "user id" | "uid" | "user" => {
                if !v.is_empty() {
                    credentials.insert("user".to_string(), v);
                }
            }
            "password" | "pwd" => {
                if !v.is_empty() {
                    credentials.insert("password".to_string(), v);
                }
            }
            "encrypt" => {
                let norm = normalise_bool(&v);
                if !norm.is_empty() {
                    options.insert("encrypt".to_string(), norm);
                }
            }
            "trustservercertificate" | "trust server certificate" => {
                let norm = normalise_bool(&v);
                if !norm.is_empty() {
                    options.insert("trust_server_certificate".to_string(), norm);
                }
            }
            _ => {}
        }
    }

    if host.is_none() {
        return Err("The SQL Server connection string is missing a server host.".to_string());
    }

    Ok(ParsedConnection {
        kind: ParsedKind::SqlServer,
        host,
        port,
        database,
        schema: None,
        path: None,
        options,
        credentials,
    })
}

fn looks_like_libpq_kv(text: &str) -> bool {
    let pairs = split_whitespace_kv(text);
    !pairs.is_empty()
        && pairs.iter().any(|(k, _)| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "host" | "dbname" | "sslmode"
            )
        })
}

fn parse_libpq_kv(text: &str) -> Result<ParsedConnection, String> {
    let mut host = None;
    let mut port = None;
    let mut database = None;
    let mut options = BTreeMap::new();
    let mut credentials = BTreeMap::new();

    for (k, v) in split_whitespace_kv(text) {
        match k.to_ascii_lowercase().as_str() {
            "host" => host = non_empty(v),
            "port" => {
                if !v.trim().is_empty() {
                    port = Some(parse_port(&v)?);
                }
            }
            "dbname" => database = non_empty(v),
            "user" => {
                if !v.is_empty() {
                    credentials.insert("user".to_string(), v);
                }
            }
            "password" => {
                if !v.is_empty() {
                    credentials.insert("password".to_string(), v);
                }
            }
            "sslmode" => {
                if !v.trim().is_empty() {
                    options.insert("sslmode".to_string(), v.trim().to_ascii_lowercase());
                }
            }
            "connect_timeout" => {
                if !v.trim().is_empty() {
                    options.insert("connect_timeout".to_string(), v.trim().to_string());
                }
            }
            _ => {}
        }
    }

    if host.is_none() {
        return Err("The Postgres connection string is missing a host.".to_string());
    }

    Ok(ParsedConnection {
        kind: ParsedKind::Known(ConnectionType::Postgres),
        host,
        port,
        database,
        schema: None,
        path: None,
        options,
        credentials,
    })
}

/// Split ADO.NET / ODBC `Key=Value;Key2=Value2;` pairs, respecting `{...}`,
/// `'...'`, and `"..."` quoting around values that contain `;`.
fn split_semicolon_kv(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] == b';' || bytes[i].is_ascii_whitespace()) {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && bytes[i] != b';' {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        let key = text[key_start..i].trim().to_string();
        i += 1; // skip '='
        while i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        let value = if i < bytes.len() && matches!(bytes[i], b'{' | b'\'' | b'"') {
            let open = bytes[i];
            let close = if open == b'{' { b'}' } else { open };
            i += 1;
            let mut val = String::new();
            while i < bytes.len() {
                if bytes[i] == close {
                    if i + 1 < bytes.len() && bytes[i + 1] == close {
                        val.push(close as char);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let Some(ch) = text[i..].chars().next() else {
                    break;
                };
                val.push(ch);
                i += ch.len_utf8();
            }
            while i < bytes.len() && bytes[i] != b';' {
                i += 1;
            }
            val
        } else {
            let val_start = i;
            while i < bytes.len() && bytes[i] != b';' {
                i += 1;
            }
            text[val_start..i].trim().to_string()
        };
        if !key.is_empty() {
            out.push((key, value));
        }
    }
    out
}

/// Split libpq `key=value key2='val with spaces'` pairs.
fn split_whitespace_kv(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while chars.peek().is_some() {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let mut key = String::new();
        while let Some(&c) = chars.peek() {
            if c == '=' || c.is_whitespace() {
                break;
            }
            key.push(c);
            chars.next();
        }
        if chars.peek() != Some(&'=') {
            while chars.peek().is_some_and(|c| !c.is_whitespace()) {
                chars.next();
            }
            continue;
        }
        chars.next(); // '='
        let mut val = String::new();
        if chars.peek() == Some(&'\'') {
            chars.next();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(escaped) = chars.next() {
                        val.push(escaped);
                    }
                } else if c == '\'' {
                    break;
                } else {
                    val.push(c);
                }
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                val.push(c);
                chars.next();
            }
        }
        if !key.is_empty() {
            out.push((key, val));
        }
    }
    out
}

fn percent_decode(raw: &str) -> Result<String, String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("The connection string has an incomplete percent escape.".to_string());
            }
            let hi = hex_digit(bytes[i + 1])?;
            let lo = hex_digit(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out)
        .map_err(|_| "The connection string contains invalid UTF-8 bytes.".to_string())
}

fn hex_digit(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err("The connection string has an invalid percent escape.".to_string()),
    }
}

fn normalise_bool(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "1" | "mandatory" => "true".to_string(),
        "false" | "no" | "0" | "optional" => "false".to_string(),
        other => other.to_string(),
    }
}

fn is_valid_uri_scheme(scheme: &str) -> bool {
    let mut bytes = scheme.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn non_empty(s: String) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}
