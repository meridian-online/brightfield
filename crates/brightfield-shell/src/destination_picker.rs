//! **Choosing where a step writes**: the Destination modal an operation that
//! writes a file opens before its form, and the field that changes the destination
//! afterwards.
//!
//! [`DestinationModal`] has two layers. **Local** is a path, which **Browse…** fills
//! from the system's save panel, or its folder panel for a step that writes a
//! folder. A path inside the Protocol's folder is kept relative to it, so that the
//! Protocol still writes there from wherever it is moved to. **Remote** is an
//! address in S3, R2, Google Cloud Storage or Azure Blob, listed a folder at a time
//! through [`crate::storage_browser`]. Listing is a help and never a condition: a
//! typed address is taken whether or not anything has been listed, since a key that
//! may write to a bucket often may not list it
//! (`remote_tab_allows_direct_uri_without_listing_and_composes_filename` in
//! `tests/destination_picker.rs`).
//!
//! [`field`] is the same choice inside a form: the path as text, and the buttons
//! that open the modal on it. An operation's form draws it with [`draft_field`];
//! the operator form draws it for a value whose schema says `x-kind: output_path`,
//! and a slot's `field_widget` with [`operator_field`]. An operator's destination is
//! always inside the Protocol's folder, which arc describes an operator's outputs as
//! relative to.
//!
//! The modal asks its window for what it cannot do itself, a system panel or the
//! Credentials sheet, through [`DestinationEffect`].

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};
use meridian_egui::{button, Button, Weight};

use crate::edition::Edition;
use crate::operation_ui::{Draft, FormEvent};
use crate::operator_ui::OperatorFieldCx;
use crate::protocol::{mono_font, ui_font};
use crate::protocols_dir::home;
use crate::secrets::{CredentialKind, CredentialsVault, GroupTemplate};
use crate::storage_browser::{
    StorageBrowser, StorageCredential, StorageEntry, StorageEntryKind, StorageFailure,
    StorageLister, StorageRequest,
};

/// The modal's title when picking a write destination.
pub const TITLE: &str = "Choose where to write";
/// The modal's title when picking a remote source (e.g. `opendal_fetch`, `opendal_list`).
pub const SOURCE_TITLE: &str = "Choose a remote source";
/// Calm note shown when browsing is invoked on a file-server or HTTP address.
pub const DIRECT_URI_ONLY: &str =
    "Browse lists S3, Cloudflare R2, Google Cloud Storage, and Azure Blob. Type FTP, SFTP, WebHDFS, or HTTP addresses directly.";
/// The button that opens the system's panel, and a field's that opens the modal.
pub const BROWSE: &str = "Browse\u{2026}";
/// A field's button that opens the modal on its Remote layer.
pub const BROWSE_REMOTE: &str = "Browse remote\u{2026}";
/// The button that lists the address typed.
pub const LIST: &str = "Browse";
/// The button that takes the destination.
pub const CONTINUE: &str = "Continue";
/// The button that opens the Credentials sheet.
pub const ADD_CREDENTIALS: &str = "+ Add credentials\u{2026}";
/// The choice of no saved credential, for a store that arc lists without one.
pub const NO_SAVED: &str = "No saved credentials";
/// What listing with no saved credential does. arc signs such a listing with what it
/// finds on the computer, so it is not called anonymous.
pub const NO_SAVED_NOTE: &str =
    "Browsing uses any sign-in this computer already has for this store.";
/// What a store that needs a credential is said to need before it is listed.
pub const NEEDS_CREDENTIALS: &str =
    "This store needs credentials before you can browse it. Pick a saved set, or add one.";
/// The button that asks for a folder's next page.
pub const LOAD_MORE: &str = "Load more";
/// What the remote browser says while a folder's listing is under way.
pub const LISTING_FOLDER: &str = "Listing the folder\u{2026}";
/// The button that stops a listing.
pub const STOP_LISTING: &str = "Cancel";
/// What a path inside the Protocol's folder is said to be.
pub const INSIDE: &str = "Inside the Protocol folder, so it works wherever the Protocol is moved.";
/// What a path outside it is said to be.
pub const OUTSIDE: &str = "Outside the Protocol folder, so it may not work on another computer.";
/// Why a step that writes only inside the Protocol's folder refuses a path.
pub const INSIDE_ONLY: &str =
    "This step writes only inside the Protocol folder. Choose a path there.";

/// The most a listing takes of the modal's height; the rest scrolls.
const LISTING_MAX_HEIGHT: f32 = 180.0;

/// The local path's field.
#[must_use]
pub fn local_path_id() -> egui::Id {
    egui::Id::new("destination-local-path")
}

/// The remote address's field.
#[must_use]
pub fn remote_address_id() -> egui::Id {
    egui::Id::new("destination-remote-address")
}

/// The remote file's name field.
#[must_use]
pub fn remote_name_id() -> egui::Id {
    egui::Id::new("destination-remote-name")
}

/// What a step may write, as its operation declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DestinationOptions {
    /// The extension a file is given, without its dot; empty for none.
    pub default_ext: &'static str,
    /// Whether the step can write a folder.
    pub allow_directory: bool,
    /// Whether the step can write to an object store.
    pub allow_remote: bool,
    /// Whether the step writes only inside the Protocol's folder.
    pub inside_only: bool,
}

/// Where a destination is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StorageLayer {
    /// On this computer.
    #[default]
    Local,
    /// In an object store.
    Remote,
}

/// What a field asks its window to open the modal for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DestinationAsk {
    /// The layer to open on.
    pub layer: StorageLayer,
    /// Whether the step writes a folder as its form stands.
    pub directory: bool,
    /// What the step may write.
    pub options: DestinationOptions,
    /// Whether only the Remote layer is offered (for remote-only operators).
    pub remote_only: bool,
    /// Whether `ftp://`, `sftp://`, `webhdfs://`, `swebhdfs://`, and `http(s)://`
    /// addresses are accepted directly on the Remote layer.
    pub allow_file_servers: bool,
    /// Whether picking an existing folder or prefix may leave `name` empty
    /// (for `opendal_list.from`), without seeding a default subfolder name.
    pub pick_existing_folder: bool,
    /// Optional modal title override (defaults to [`TITLE`]).
    pub title: Option<&'static str>,
}

/// What the explorer chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChosenDestination {
    /// The path or address, as the step records it.
    pub path: String,
    /// The saved credential set picked for an address, by its id in the vault.
    pub credential: Option<String>,
}

/// What the modal asks of its window on a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DestinationEffect {
    /// Nothing.
    None,
    /// Take this destination and close.
    Continue(ChosenDestination),
    /// Raise the system's panel, and give what it answers to
    /// [`DestinationModal::take_local_pick`].
    BrowseLocal,
    /// Open the Credentials sheet, and come back to this modal after it.
    AddCredentials,
}

/// The object stores the Remote layer writes to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RemoteService {
    /// Amazon S3, or a store that speaks its protocol.
    #[default]
    S3,
    /// Cloudflare R2.
    R2,
    /// Google Cloud Storage.
    Gcs,
    /// Azure Blob.
    Azure,
}

impl RemoteService {
    /// Every store, in the order they are offered.
    pub const ALL: [Self; 4] = [Self::S3, Self::R2, Self::Gcs, Self::Azure];

    /// Its name.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::S3 => "Amazon S3",
            Self::R2 => "Cloudflare R2",
            Self::Gcs => "Google Cloud Storage",
            Self::Azure => "Azure Blob",
        }
    }

    /// The scheme its addresses are written with. Azure's is `az`, the one of its
    /// schemes that DuckDB writes to and arc lists.
    #[must_use]
    pub const fn scheme(self) -> &'static str {
        match self {
            Self::S3 => "s3",
            Self::R2 => "r2",
            Self::Gcs => "gcs",
            Self::Azure => "az",
        }
    }

    /// arc's word for its kind of credential.
    pub(crate) const fn credential_kind(self) -> &'static str {
        match self {
            Self::S3 => "s3",
            Self::R2 => "r2",
            Self::Gcs => "gcs",
            Self::Azure => "azure",
        }
    }

    /// The store the scheme of an address names.
    fn of_scheme(scheme: &str) -> Option<Self> {
        match scheme.to_ascii_lowercase().as_str() {
            "s3" => Some(Self::S3),
            "r2" => Some(Self::R2),
            "gcs" | "gs" => Some(Self::Gcs),
            "az" | "azure" | "azblob" => Some(Self::Azure),
            _ => None,
        }
    }

    /// The store `address` is in, when it names one.
    #[must_use]
    pub fn of_address(address: &str) -> Option<Self> {
        Self::of_scheme(address.trim().split_once("://")?.0)
    }

    /// The slots of a credential set both arc's listing and DuckDB's writing take.
    pub(crate) const fn slots(self) -> &'static [&'static str] {
        match self {
            Self::S3 => &["key_id", "secret", "session_token", "region", "endpoint"],
            Self::R2 => &["key_id", "secret", "account_id", "endpoint", "region"],
            Self::Gcs => &["key_id", "secret", "endpoint"],
            Self::Azure => &[
                "account_name",
                "account_key",
                "connection_string",
                "endpoint",
            ],
        }
    }

    /// Whether a set holding `has` holds enough to sign in with.
    pub(crate) fn enough(self, has: impl Fn(&str) -> bool) -> bool {
        match self {
            Self::S3 | Self::Gcs => has("key_id") && has("secret"),
            Self::R2 => has("key_id") && has("secret") && (has("account_id") || has("endpoint")),
            Self::Azure => has("connection_string") || (has("account_name") && has("account_key")),
        }
    }

    /// Whether arc refuses to list this store without a credential.
    const fn needs_credential(self) -> bool {
        matches!(self, Self::R2 | Self::Azure)
    }

    /// The saved sets that can sign in to this store, as `(id, label)`: those of its
    /// own template, custom sets, and for Google Cloud Storage the S3 sets saved
    /// before it had a template.
    #[must_use]
    pub fn credentials(self, vault: &CredentialsVault) -> Vec<(String, String)> {
        vault
            .entries()
            .iter()
            .filter(|entry| match &entry.kind {
                CredentialKind::Group { template, slots } => {
                    let fits = match template {
                        GroupTemplate::Custom => true,
                        GroupTemplate::S3R2 => self != Self::Azure,
                        GroupTemplate::Gcs => self == Self::Gcs,
                        GroupTemplate::AzureBlob => self == Self::Azure,
                        _ => false,
                    };
                    fits && self.enough(|slot| slots.contains_key(slot))
                }
                CredentialKind::Single { .. } => false,
            })
            .map(|entry| (entry.id.clone(), entry.label.clone()))
            .collect()
    }

    /// Read the values of the set `id` for one listing.
    fn read_credential(
        self,
        vault: &CredentialsVault,
        id: &str,
    ) -> Result<StorageCredential, String> {
        let mut slots = Vec::new();
        for slot in self.slots() {
            let held = vault
                .entry(id)
                .is_some_and(|entry| entry.item_id_for_slot(Some(slot)).is_some());
            if !held {
                continue;
            }
            if let Some(value) = vault
                .read_secret_value(id, Some(slot))
                .map_err(|e| e.to_string())?
            {
                slots.push(((*slot).to_string(), value));
            }
        }
        Ok(StorageCredential::new(self.credential_kind(), slots))
    }
}

/// `address` with a scheme arc reads and DuckDB writes to: in lower case, the only one
/// arc reads, and `az` for `azblob`, which DuckDB does not know. Text that is not an
/// address in one of the stores is left alone.
fn plain_scheme(address: &str) -> String {
    match address.split_once("://") {
        Some((scheme, rest)) if RemoteService::of_address(address).is_some() => {
            let scheme = scheme.trim_start().to_ascii_lowercase();
            let scheme = if scheme == "azblob" { "az" } else { &scheme };
            format!("{scheme}://{rest}")
        }
        _ => address.to_string(),
    }
}

/// [`plain_scheme`] of `address`, with `service`'s scheme put on a bare `bucket/folder`.
fn with_scheme(service: RemoteService, address: &str) -> String {
    let address = address.trim();
    if address.contains("://") {
        plain_scheme(address)
    } else {
        format!("{}://{}", service.scheme(), address.trim_start_matches('/'))
    }
}

/// The part of `address` after its scheme.
fn after_scheme(address: &str) -> &str {
    address.split_once("://").map_or(address, |(_, rest)| rest)
}

/// Whether `address` names a bucket.
fn names_a_bucket(address: &str) -> bool {
    let bucket = after_scheme(address).split('/').next();
    bucket.is_some_and(|bucket| !bucket.trim().is_empty())
}

/// Whether `address` already names the file: its last part, past the bucket, has an
/// extension. A folder with a dot in its name is told apart by its closing `/`.
fn names_a_file(address: &str) -> bool {
    after_scheme(address)
        .rsplit_once('/')
        .is_some_and(|(_, last)| last.contains('.'))
}

/// `text` ending in one `/`. An address with nothing after its scheme stays as it is,
/// so it still reads as one with no bucket.
fn as_folder(text: &str) -> String {
    match text.split_once("://") {
        Some((scheme, rest)) if rest.trim_end_matches('/').is_empty() => format!("{scheme}://"),
        _ => format!("{}/", text.trim_end_matches('/')),
    }
}

/// Whether `address` starts with a file-server or WebHDFS scheme (`ftp`, `sftp`,
/// `webhdfs`, `swebhdfs`).
#[must_use]
pub fn is_file_server_address(address: &str) -> bool {
    address.trim().split_once("://").is_some_and(|(scheme, _)| {
        matches!(
            scheme.to_ascii_lowercase().as_str(),
            "ftp" | "sftp" | "webhdfs" | "swebhdfs"
        )
    })
}

/// Whether `address` starts with `http://` or `https://`.
#[must_use]
pub fn is_http_address(address: &str) -> bool {
    address
        .trim()
        .split_once("://")
        .is_some_and(|(scheme, _)| matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https"))
}

/// Whether `address` uses a remote scheme accepted directly without OpenDAL bucket
/// listing (file servers and HTTP/HTTPS).
fn is_direct_remote_address(address: &str) -> bool {
    is_file_server_address(address) || is_http_address(address)
}

/// Normalise scheme casing for a file-server or HTTP address while leaving the rest
/// verbatim.
fn plain_direct_scheme(address: &str) -> String {
    match address.trim().split_once("://") {
        Some((scheme, rest)) if is_direct_remote_address(address) => {
            format!("{}://{rest}", scheme.to_ascii_lowercase())
        }
        _ => address.trim().to_string(),
    }
}

/// **The address a remote step writes to**: `address` alone when it names a file,
/// and otherwise `name` in the folder `address` names.
///
/// # Errors
///
/// What is still to be filled in.
pub fn compose_remote(
    service: RemoteService,
    address: &str,
    name: &str,
    directory: bool,
) -> Result<String, &'static str> {
    compose_remote_with(service, address, name, directory, false, false)
}

/// Configurable version of [`compose_remote`] supporting file-server / HTTP schemes
/// (`allow_file_servers`) and picking an existing folder or prefix without a required
/// subfolder name (`pick_existing_folder`).
///
/// # Errors
///
/// What is still to be filled in.
pub fn compose_remote_with(
    service: RemoteService,
    address: &str,
    name: &str,
    directory: bool,
    allow_file_servers: bool,
    pick_existing_folder: bool,
) -> Result<String, &'static str> {
    let trimmed = address.trim();
    if allow_file_servers && is_direct_remote_address(trimmed) {
        let addr = plain_direct_scheme(trimmed);
        if !names_a_bucket(&addr) {
            return Err("Enter a host.");
        }
        if pick_existing_folder {
            let name = name.trim().trim_matches('/');
            return Ok(if name.is_empty() {
                as_folder(&addr)
            } else {
                as_folder(&format!("{}{name}", as_folder(&addr)))
            });
        }
        if !directory && names_a_file(&addr) {
            return Ok(addr);
        }
        let name = name.trim().trim_matches('/');
        if name.is_empty() {
            return Err(if directory {
                "Name the folder to write."
            } else {
                "Name the file to write."
            });
        }
        let whole = format!("{}{name}", as_folder(&addr));
        return Ok(if directory { as_folder(&whole) } else { whole });
    }

    let address = with_scheme(service, trimmed);
    if RemoteService::of_address(&address).is_none() {
        return Err(if allow_file_servers {
            "Enter an address that starts with s3://, r2://, gcs://, az://, ftp://, sftp://, webhdfs://, or https://."
        } else {
            "Enter an address that starts with s3://, r2://, gcs:// or az://."
        });
    }
    if !names_a_bucket(&address) {
        return Err("Enter a bucket.");
    }
    if pick_existing_folder {
        let name = name.trim().trim_matches('/');
        return Ok(if name.is_empty() {
            as_folder(&address)
        } else {
            as_folder(&format!("{}{name}", as_folder(&address)))
        });
    }
    if !directory && names_a_file(&address) {
        return Ok(address);
    }
    let name = name.trim().trim_matches('/');
    if name.is_empty() {
        return Err(if directory {
            "Name the folder to write."
        } else {
            "Name the file to write."
        });
    }
    let whole = format!("{}{name}", as_folder(&address));
    Ok(if directory { as_folder(&whole) } else { whole })
}

/// The folder to list for `address`: the one it names, or the one its file is in.
fn listed_folder(service: RemoteService, address: &str) -> String {
    let address = with_scheme(service, address);
    if names_a_file(&address) {
        if let Some((folder, _)) = address.rsplit_once('/') {
            return as_folder(folder);
        }
    }
    as_folder(&address)
}

/// The folders above and including `uri`, as `(name, address)`, the bucket first.
fn breadcrumbs(uri: &str) -> Vec<(String, String)> {
    let Some((scheme, rest)) = uri.split_once("://") else {
        return Vec::new();
    };
    let mut address = format!("{scheme}://");
    rest.split('/')
        .filter(|part| !part.is_empty())
        .map(|part| {
            address.push_str(part);
            address.push('/');
            (part.to_string(), address.clone())
        })
        .collect()
}

/// The destination a step over `table` starts with, inside the Protocol's folder:
/// `exports/<table>.<ext>`, or `exports/<table>/` for a folder.
#[must_use]
pub fn default_destination(table_slug: &str, ext: &str, directory: bool) -> String {
    format!("exports/{}", default_name(table_slug, ext, directory))
}

fn default_name(table_slug: &str, ext: &str, directory: bool) -> String {
    let stem = if table_slug.is_empty() {
        "export"
    } else {
        table_slug
    };
    match (directory, ext) {
        (true, _) => format!("{stem}/"),
        (false, "") => stem.to_string(),
        (false, ext) => format!("{stem}.{ext}"),
    }
}

/// `path` with its `.` and `..` parts worked out.
fn without_dots(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// `path` with its links followed as far as it exists. A file about to be written
/// does not exist yet, and `/var` is a link on a Mac.
fn links_followed(path: &Path) -> PathBuf {
    let path = without_dots(path);
    for above in path.ancestors() {
        if let Ok(real) = above.canonicalize() {
            return match path.strip_prefix(above) {
                Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
                _ => real,
            };
        }
    }
    path
}

/// **A path picked on this computer, as the step records it**: relative to the
/// Protocol's folder when it is inside it, and whole otherwise.
#[must_use]
pub fn normalise_local(picked: &Path, protocol_dir: Option<&Path>, directory: bool) -> String {
    let inside = protocol_dir.and_then(|dir| {
        links_followed(picked)
            .strip_prefix(links_followed(dir))
            .ok()
            .map(Path::to_path_buf)
    });
    let path = inside.unwrap_or_else(|| picked.to_path_buf());
    let text = path.to_string_lossy().into_owned();
    match (directory, text.is_empty()) {
        // The Protocol's folder itself.
        (_, true) => "./".to_string(),
        (true, false) => as_folder(&text),
        (false, false) => text,
    }
}

/// The path `text` names on this computer, with a `file://` or `~/` start worked out.
fn local_target(text: &str) -> PathBuf {
    let text = text.trim();
    let text = text.strip_prefix("file://").unwrap_or(text);
    match text.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None => PathBuf::from(text),
    }
}

/// Whether `text` is an address elsewhere and not a path on this computer.
fn is_elsewhere(text: &str) -> bool {
    text.contains("://") && !text.trim().starts_with("file://")
}

/// The path on this computer `text` names, when it is outside the Protocol's
/// folder: `None` inside it.
#[must_use]
pub fn outside_protocol(text: &str, protocol_dir: Option<&Path>) -> Option<PathBuf> {
    let path = local_target(text);
    let Some(dir) = protocol_dir else {
        return path.is_absolute().then_some(path);
    };
    let path = links_followed(&dir.join(path));
    (!path.starts_with(links_followed(dir))).then_some(path)
}

/// **The paths on this computer, outside its own folder, that the Protocol in `dir`
/// writes when it runs**: where each `COPY ... TO` and `EXPORT DATABASE` of its SQL
/// steps writes, read from the SQL as the folder holds it, so a step edited by hand is
/// read as one arc wrote is. A remote address is not one, and neither is a
/// destination the SQL works out as it runs. Empty for a Protocol whose file does not
/// read: arc says what is wrong with it when it is run.
#[must_use]
pub fn local_writes_outside(dir: &Path) -> Vec<PathBuf> {
    let Ok(manifest) = arc::spec::Manifest::load(dir) else {
        return Vec::new();
    };
    let mut outside: Vec<PathBuf> = Vec::new();
    for file in manifest
        .leaves()
        .into_iter()
        .filter_map(|step| step.sql.as_deref())
    {
        let Ok(sql) = std::fs::read_to_string(dir.join(file)) else {
            continue;
        };
        if !crate::sql_reading::may_write_a_file(&sql) {
            continue;
        }
        let writes = crate::sql_reading::file_writes(&sql)
            .map(|found| found.writes)
            .unwrap_or_default();
        for to in writes.into_iter().filter_map(|write| write.to) {
            let remote = to
                .split_once("://")
                .is_some_and(|(scheme, _)| !scheme.eq_ignore_ascii_case("file"));
            if remote {
                continue;
            }
            if let Some(path) = outside_protocol(&to, Some(dir)) {
                if !outside.contains(&path) {
                    outside.push(path);
                }
            }
        }
    }
    outside
}

/// The folder the system's panel opens on: the Protocol's `exports` folder, the
/// Protocol's own, or Downloads when there is no Protocol folder yet.
#[must_use]
pub fn browse_from(protocol_dir: Option<&Path>) -> PathBuf {
    match protocol_dir {
        Some(dir) => Some(dir.join("exports"))
            .filter(|exports| exports.is_dir())
            .unwrap_or_else(|| dir.to_path_buf()),
        None => home().join("Downloads"),
    }
}

/// What the modal has listed.
#[derive(Clone, Debug)]
struct Listed {
    uri: String,
    entries: Vec<StorageEntry>,
    truncated: bool,
    next_cursor: Option<String>,
}

/// The Remote layer.
#[derive(Debug)]
struct Remote {
    service: RemoteService,
    credential: Option<String>,
    address: String,
    name: String,
    filter: String,
    listed: Option<Listed>,
    failure: Option<(String, String)>,
    /// Whether the listing under way is the next page of what is listed.
    more: bool,
    browser: StorageBrowser,
}

impl Remote {
    /// Go to another store: its addresses, credentials and folders are not this
    /// one's. Also switches a direct file-server or HTTP address back to
    /// `service`'s scheme when the analyst clicks that store's tab.
    fn turn_to(&mut self, service: RemoteService) {
        if service == self.service && RemoteService::of_address(&self.address) == Some(service) {
            return;
        }
        self.service = service;
        self.credential = None;
        if RemoteService::of_address(&self.address) != Some(service) {
            self.address = format!("{}://{}", service.scheme(), after_scheme(&self.address));
        }
        self.forget_listing();
    }

    fn pick_credential(&mut self, credential: Option<String>) {
        if self.credential != credential {
            self.credential = credential;
            self.forget_listing();
        }
    }

    /// Let go of a set this store does not take, or that is no longer saved.
    fn keep_fitting_credential(&mut self, vault: &CredentialsVault) {
        let Some(held) = self.credential.as_deref() else {
            return;
        };
        let fits = self
            .service
            .credentials(vault)
            .iter()
            .any(|(id, _)| id == held);
        if !fits {
            self.pick_credential(None);
        }
    }

    fn forget_listing(&mut self) {
        self.browser.cancel();
        self.listed = None;
        self.failure = None;
        self.filter.clear();
    }

    /// List the folder `uri`, or go on from `cursor` in the one listed.
    fn list(
        &mut self,
        uri: String,
        cursor: Option<String>,
        vault: &CredentialsVault,
        ctx: &egui::Context,
    ) {
        self.failure = None;
        self.more = cursor.is_some();
        if !self.more {
            self.listed = None;
            self.filter.clear();
        }
        let credential = match self.credential.as_deref() {
            Some(id) => match self.service.read_credential(vault, id) {
                Ok(credential) => Some(credential),
                Err(why) => {
                    self.browser.cancel();
                    self.failure = Some((
                        "Brightfield could not read these credentials.".to_string(),
                        why,
                    ));
                    return;
                }
            },
            None if self.service.needs_credential() => {
                self.browser.cancel();
                self.failure = Some((NEEDS_CREDENTIALS.to_string(), String::new()));
                return;
            }
            None => None,
        };
        let wake = ctx.clone();
        self.browser.begin(
            StorageRequest {
                uri,
                credential,
                cursor,
            },
            move || wake.request_repaint(),
        );
    }

    /// Take the answer of a listing, when one has come.
    fn poll(&mut self) {
        match self.browser.poll() {
            Some(Ok(page)) => match (&mut self.listed, self.more) {
                (Some(listed), true) => {
                    listed.entries.extend(page.entries);
                    listed.truncated = page.truncated;
                    listed.next_cursor = page.next_cursor;
                }
                _ => {
                    self.listed = Some(Listed {
                        uri: page.uri,
                        entries: page.entries,
                        truncated: page.truncated,
                        next_cursor: page.next_cursor,
                    });
                }
            },
            Some(Err(failure)) => {
                self.failure = Some(said_of(&failure, self.credential.is_some()));
            }
            None => {}
        }
    }
}

/// What a failed listing says. One made with no saved credential has none to check.
fn said_of(failure: &StorageFailure, signed_in: bool) -> (String, String) {
    let refused = matches!(
        failure.code.as_str(),
        "auth_failed" | "missing_secret" | "permission_denied"
    );
    let said = if refused && !signed_in {
        NEEDS_CREDENTIALS
    } else {
        failure.sentence()
    };
    (said.to_string(), failure.message.clone())
}

/// **The Destination modal.** See the module's own account.
#[derive(Debug)]
pub struct DestinationModal {
    options: DestinationOptions,
    allow_local: bool,
    allow_file_servers: bool,
    pick_existing_folder: bool,
    title: &'static str,
    table_slug: String,
    directory: bool,
    layer: StorageLayer,
    local: String,
    remote: Remote,
    /// Whether the first field has been given the keyboard.
    focused: bool,
}

impl DestinationModal {
    /// The modal for a new step over the table `table_slug`, on its default
    /// destination inside the Protocol's folder.
    #[must_use]
    pub fn new(
        options: DestinationOptions,
        table_slug: &str,
        directory: bool,
        lister: Arc<dyn StorageLister>,
    ) -> Self {
        let directory = directory && options.allow_directory;
        Self {
            options,
            allow_local: true,
            allow_file_servers: false,
            pick_existing_folder: false,
            title: TITLE,
            table_slug: table_slug.to_string(),
            directory,
            layer: StorageLayer::Local,
            local: default_destination(table_slug, options.default_ext, directory),
            remote: Remote {
                service: RemoteService::default(),
                credential: None,
                address: format!("{}://", RemoteService::default().scheme()),
                name: default_name(table_slug, options.default_ext, directory),
                filter: String::new(),
                listed: None,
                failure: None,
                more: false,
                browser: StorageBrowser::new(lister),
            },
            focused: false,
        }
    }

    /// Configure this modal for a remote-only operator step: hides the Local tab,
    /// opens directly on [`StorageLayer::Remote`], optionally accepts file-server
    /// / HTTP addresses directly, and optionally allows selecting an existing
    /// folder or prefix without requiring a subfolder name.
    #[must_use]
    pub fn remote_only(
        mut self,
        allow_file_servers: bool,
        pick_existing_folder: bool,
        title: Option<&'static str>,
    ) -> Self {
        self.options.allow_remote = true;
        self.allow_local = false;
        self.allow_file_servers = allow_file_servers;
        self.pick_existing_folder = pick_existing_folder;
        if let Some(t) = title {
            self.title = t;
        }
        self.layer = StorageLayer::Remote;
        if pick_existing_folder {
            self.remote.name.clear();
        }
        self
    }

    /// The modal's title.
    #[must_use]
    pub const fn title(&self) -> &'static str {
        self.title
    }

    /// The modal opened again on a destination already chosen, with `credential` the
    /// saved set it was chosen with.
    #[must_use]
    pub fn holding(mut self, path: &str, credential: Option<String>, layer: StorageLayer) -> Self {
        let path = path.trim();
        if let Some(service) = RemoteService::of_address(path) {
            self.remote.service = service;
            self.remote.credential = credential;
            if self.pick_existing_folder {
                self.remote.address = as_folder(path);
                self.remote.name.clear();
            } else {
                // A folder's address, for a step that writes one file, names no file yet.
                let names_output = self.directory || !path.ends_with('/');
                let whole = path.trim_end_matches('/');
                match whole.rsplit_once('/') {
                    Some((folder, name)) if names_output && !folder.ends_with('/') => {
                        self.remote.address = as_folder(folder);
                        self.remote.name = if self.directory {
                            as_folder(name)
                        } else {
                            name.to_string()
                        };
                    }
                    _ => self.remote.address = as_folder(path),
                }
            }
        } else if self.allow_file_servers && is_direct_remote_address(path) {
            self.remote.credential = None;
            if self.pick_existing_folder {
                self.remote.address = as_folder(path);
                self.remote.name.clear();
            } else {
                let names_output = self.directory || !path.ends_with('/');
                let whole = path.trim_end_matches('/');
                match whole.rsplit_once('/') {
                    Some((folder, name)) if names_output && !folder.ends_with('/') => {
                        self.remote.address = as_folder(folder);
                        self.remote.name = if self.directory {
                            as_folder(name)
                        } else {
                            name.to_string()
                        };
                    }
                    _ => self.remote.address = path.to_string(),
                }
            }
        } else if !path.is_empty() && self.allow_local {
            self.local = path.to_string();
        }
        self.show_layer(layer);
        self
    }

    /// Turn to `layer`, when the step allows that layer.
    pub fn show_layer(&mut self, layer: StorageLayer) {
        match layer {
            StorageLayer::Local if self.allow_local => self.layer = StorageLayer::Local,
            StorageLayer::Remote if self.options.allow_remote => self.layer = StorageLayer::Remote,
            _ => {}
        }
    }

    /// The layer shown.
    #[must_use]
    pub const fn layer(&self) -> StorageLayer {
        self.layer
    }

    /// Whether the step writes a folder.
    #[must_use]
    pub const fn directory(&self) -> bool {
        self.directory
    }

    /// The local path as it stands.
    #[must_use]
    pub fn local_path(&self) -> &str {
        &self.local
    }

    /// Type `address` and `name` in the Remote layer's fields.
    pub fn set_remote(&mut self, address: &str, name: &str) {
        self.set_address(address);
        self.remote.name = name.to_string();
    }

    /// Pick the saved credential set `id`, or none.
    pub fn pick_credential(&mut self, id: Option<String>) {
        self.remote.pick_credential(id);
    }

    /// The entries listed, before the filter.
    #[must_use]
    pub fn entries(&self) -> &[StorageEntry] {
        self.remote
            .listed
            .as_ref()
            .map_or(&[], |listed| listed.entries.as_slice())
    }

    /// Whether a listing is under way.
    #[must_use]
    pub const fn is_listing(&self) -> bool {
        self.remote.browser.is_listing()
    }

    /// What the last listing failed with: Brightfield's sentence, then the store's.
    #[must_use]
    pub fn failure(&self) -> Option<(&str, &str)> {
        self.remote
            .failure
            .as_ref()
            .map(|(said, detail)| (said.as_str(), detail.as_str()))
    }

    /// List the folder the address names.
    pub fn browse_remote(&mut self, vault: &CredentialsVault, ctx: &egui::Context) {
        if self.allow_file_servers && is_direct_remote_address(&self.remote.address) {
            self.remote.forget_listing();
            self.remote.failure = Some((DIRECT_URI_ONLY.to_string(), String::new()));
            return;
        }
        self.remote.keep_fitting_credential(vault);
        let uri = listed_folder(self.remote.service, &self.remote.address);
        if RemoteService::of_address(&uri).is_none() {
            self.remote.forget_listing();
            self.remote.failure = Some((
                "Enter an address that starts with s3://, r2://, gcs:// or az://.".to_string(),
                String::new(),
            ));
            return;
        }
        if !names_a_bucket(&uri) {
            self.remote.forget_listing();
            self.remote.failure = Some(("Enter a bucket to browse.".to_string(), String::new()));
            return;
        }
        self.remote.list(uri, None, vault, ctx);
    }

    /// Go into the folder `uri`, listing it.
    pub fn descend(&mut self, uri: &str, vault: &CredentialsVault, ctx: &egui::Context) {
        self.set_address(uri);
        self.browse_remote(vault, ctx);
    }

    /// Take the answer of a listing, when one has come.
    pub fn poll(&mut self) {
        self.remote.poll();
    }

    /// An address of another store turns the selector to that store.
    fn set_address(&mut self, address: &str) {
        self.remote.address = address.to_string();
        if let Some(service) = RemoteService::of_address(address) {
            self.remote.turn_to(service);
        }
    }

    /// What Enter does with the keyboard where it is: the address lists its folder
    /// until it names a file (or uses a file-server / HTTP scheme that is typed directly).
    #[must_use]
    pub fn enter_hint(&self, ctx: &egui::Context) -> &'static str {
        let on_address = ctx.memory(|memory| memory.has_focus(remote_address_id()));
        if self.layer == StorageLayer::Remote
            && on_address
            && !self.names_whole_file()
            && !(self.allow_file_servers && is_direct_remote_address(&self.remote.address))
        {
            "browse"
        } else {
            "continue"
        }
    }

    /// Whether the remote address already names the file, so no name is asked for.
    fn names_whole_file(&self) -> bool {
        !self.directory && names_a_file(&self.remote.address)
    }

    /// The path on this computer that Continue would write to, when it is outside the
    /// Protocol's folder and the step may write there.
    #[must_use]
    pub fn outside(&self, protocol_dir: Option<&Path>) -> Option<PathBuf> {
        if self.layer == StorageLayer::Remote || self.options.inside_only {
            return None;
        }
        outside_protocol(&self.local, protocol_dir)
    }

    /// Take the path the system's panel answered with.
    pub fn take_local_pick(&mut self, picked: &Path, protocol_dir: Option<&Path>) {
        self.local = normalise_local(picked, protocol_dir, self.directory);
    }

    /// The name the system's save panel proposes.
    #[must_use]
    pub fn proposed_name(&self) -> String {
        Path::new(self.local.trim())
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                default_name(&self.table_slug, self.options.default_ext, self.directory)
            })
    }

    /// **The destination as it stands.**
    ///
    /// # Errors
    ///
    /// What is still to be filled in.
    pub fn destination(
        &self,
        protocol_dir: Option<&Path>,
    ) -> Result<ChosenDestination, &'static str> {
        match self.layer {
            StorageLayer::Local => {
                let text = self.local.trim();
                if is_elsewhere(text) {
                    return Err(if self.options.allow_remote {
                        "This is a remote address. Enter it under Remote."
                    } else {
                        "This step writes on this computer only. Enter a path."
                    });
                }
                let target = local_target(text);
                if target.as_os_str().is_empty() || (!self.directory && text.ends_with('/')) {
                    return Err(if self.directory {
                        "Name the folder to write."
                    } else {
                        "Name the file to write."
                    });
                }
                if self.options.inside_only && outside_protocol(text, protocol_dir).is_some() {
                    return Err(INSIDE_ONLY);
                }
                let path = if target.is_absolute() {
                    normalise_local(&target, protocol_dir, self.directory)
                } else if self.directory {
                    as_folder(&target.to_string_lossy())
                } else {
                    target.to_string_lossy().into_owned()
                };
                Ok(ChosenDestination {
                    path,
                    credential: None,
                })
            }
            StorageLayer::Remote => {
                let remote = &self.remote;
                let direct = self.allow_file_servers && is_direct_remote_address(&remote.address);
                Ok(ChosenDestination {
                    path: compose_remote_with(
                        remote.service,
                        &remote.address,
                        &remote.name,
                        self.directory,
                        self.allow_file_servers,
                        self.pick_existing_folder,
                    )?,
                    credential: if direct {
                        None
                    } else {
                        remote.credential.clone()
                    },
                })
            }
        }
    }

    /// Draw the modal's body and say what it asks for.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        vault: &CredentialsVault,
        protocol_dir: Option<&Path>,
    ) -> DestinationEffect {
        self.poll();
        self.remote.keep_fitting_credential(vault);
        let mut effect = DestinationEffect::None;
        if self.allow_local && self.options.allow_remote {
            ui.horizontal(|ui| {
                for (layer, words) in [
                    (StorageLayer::Local, "Local"),
                    (StorageLayer::Remote, "Remote"),
                ] {
                    if ui.selectable_label(self.layer == layer, words).clicked()
                        && self.layer != layer
                    {
                        self.layer = layer;
                        self.focused = false;
                    }
                }
            });
            ui.add_space(spacing::SPACE_4);
        }
        let entered = match self.layer {
            StorageLayer::Local => self.local_ui(ui, protocol_dir, &mut effect),
            StorageLayer::Remote => self.remote_ui(ui, vault, &mut effect),
        };
        ui.add_space(spacing::SPACE_5);
        let destination = self.destination(protocol_dir);
        let clicked = match &destination {
            Ok(_) => button(ui, Button::new(CONTINUE).weight(Weight::Primary)).clicked,
            Err(why) => {
                button(ui, Button::new(CONTINUE).unavailable(why));
                note(ui, why);
                false
            }
        };
        if let (true, Ok(chosen)) = (clicked || entered, destination) {
            effect = DestinationEffect::Continue(chosen);
        }
        effect
    }

    /// The Local layer. Whether Enter was pressed in its field.
    fn local_ui(
        &mut self,
        ui: &mut egui::Ui,
        protocol_dir: Option<&Path>,
        effect: &mut DestinationEffect,
    ) -> bool {
        note(
            ui,
            if self.directory {
                "Folder to write"
            } else {
                "File to write"
            },
        );
        let typed = text_field(ui, local_path_id(), &mut self.local);
        self.focus_once(&typed);
        let place = place_note(&self.local, protocol_dir);
        // Continue says why an address, or a path outside for a step that may not write
        // there, is refused.
        let refused = is_elsewhere(&self.local) || (self.options.inside_only && place == OUTSIDE);
        if !refused {
            note(ui, place);
        }
        ui.add_space(spacing::SPACE_2);
        if button(ui, Button::new(BROWSE)).clicked {
            *effect = DestinationEffect::BrowseLocal;
        }
        entered(ui, &typed)
    }

    /// The Remote layer. Whether Enter was pressed in its name field, or in an address
    /// that names the file.
    fn remote_ui(
        &mut self,
        ui: &mut egui::Ui,
        vault: &CredentialsVault,
        effect: &mut DestinationEffect,
    ) -> bool {
        let is_direct = self.allow_file_servers && is_direct_remote_address(&self.remote.address);
        ui.horizontal_wrapped(|ui| {
            for service in RemoteService::ALL {
                if ui
                    .selectable_label(
                        !is_direct && self.remote.service == service,
                        service.label(),
                    )
                    .clicked()
                {
                    self.remote.turn_to(service);
                }
            }
        });
        let is_direct = self.allow_file_servers && is_direct_remote_address(&self.remote.address);
        if !self.allow_file_servers
            && !is_direct
            && self.remote.service == RemoteService::Azure
            && crate::edition::current() == Edition::Managed
        {
            note(
                ui,
                "Brightfield from the Mac App Store cannot run a step that writes to Azure Blob.",
            );
        }

        if !is_direct {
            ui.add_space(spacing::SPACE_4);
            note(ui, "Credentials");
            ui.horizontal_wrapped(|ui| {
                let none = self.remote.credential.is_none();
                if !self.remote.service.needs_credential()
                    && ui.selectable_label(none, NO_SAVED).clicked()
                {
                    self.remote.pick_credential(None);
                }
                for (id, label) in self.remote.service.credentials(vault) {
                    let held = self.remote.credential.as_deref() == Some(id.as_str());
                    if ui.selectable_label(held, label).clicked() {
                        self.remote.pick_credential(Some(id));
                    }
                }
                if button(
                    ui,
                    Button::new(ADD_CREDENTIALS).weight(Weight::Quiet).dense(),
                )
                .clicked
                {
                    *effect = DestinationEffect::AddCredentials;
                }
            });

            if self.remote.credential.is_none() && !self.remote.service.needs_credential() {
                note(ui, NO_SAVED_NOTE);
            }
        }

        ui.add_space(spacing::SPACE_4);
        note(
            ui,
            if self.allow_file_servers {
                "Bucket, folder, or server address"
            } else {
                "Bucket and folder"
            },
        );
        let mut address = self.remote.address.clone();
        let typed = text_field(ui, remote_address_id(), &mut address);
        self.focus_once(&typed);
        if address != self.remote.address {
            self.set_address(&address);
        }
        ui.add_space(spacing::SPACE_2);
        let is_direct = self.allow_file_servers && is_direct_remote_address(&self.remote.address);
        let list = !is_direct && button(ui, Button::new(LIST)).clicked;
        let whole = self.names_whole_file();
        let mut enter = entered(ui, &typed);
        if list || (enter && !whole && !is_direct) {
            self.browse_remote(vault, ui.ctx());
            if enter {
                typed.request_focus();
            }
            enter = false;
        }
        if is_direct {
            note(ui, DIRECT_URI_ONLY);
        } else {
            self.listing_ui(ui, vault);
        }

        ui.add_space(spacing::SPACE_4);
        if !self.names_whole_file() {
            note(
                ui,
                if self.pick_existing_folder {
                    "Subfolder or prefix (optional)"
                } else {
                    "Name"
                },
            );
            let typed = text_field(ui, remote_name_id(), &mut self.remote.name);
            enter |= entered(ui, &typed);
        }
        if let Ok(address) = compose_remote_with(
            self.remote.service,
            &self.remote.address,
            &self.remote.name,
            self.directory,
            self.allow_file_servers,
            self.pick_existing_folder,
        ) {
            ui.label(egui::RichText::new(address).font(mono_font()));
        }
        enter
    }

    /// What is listed, being listed or was not listed.
    fn listing_ui(&mut self, ui: &mut egui::Ui, vault: &CredentialsVault) {
        if let Some((said, detail)) = &self.remote.failure {
            let critical = critical_ink(ui);
            ui.label(egui::RichText::new(said).font(ui_font()).color(critical));
            if !detail.is_empty() {
                note(ui, detail);
            }
        }
        let mut go_to = None;
        let mut file = None;
        let mut more = None;
        if let Some(listed) = &self.remote.listed {
            ui.horizontal_wrapped(|ui| {
                for (name, uri) in breadcrumbs(&listed.uri) {
                    if ui.link(format!("{name}/")).clicked() {
                        go_to = Some(uri);
                    }
                }
            });
            egui::TextEdit::singleline(&mut self.remote.filter)
                .font(ui_font())
                .hint_text("Filter this list")
                .desired_width(f32::INFINITY)
                .show(ui);
            let wanted = self.remote.filter.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .id_salt("destination-listing")
                .max_height(LISTING_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if listed.entries.is_empty() {
                        note(ui, "This folder is empty.");
                    }
                    for entry in listed
                        .entries
                        .iter()
                        .filter(|entry| entry.name.to_lowercase().contains(&wanted))
                    {
                        match entry.kind {
                            StorageEntryKind::Dir => {
                                if ui.selectable_label(false, &entry.name).clicked() {
                                    go_to = Some(entry.uri.clone());
                                }
                            }
                            StorageEntryKind::File => {
                                let muted =
                                    chrome::colour(semantic(ui.visuals().dark_mode).text.muted);
                                let row = egui::RichText::new(file_row(entry)).color(muted);
                                // A step that writes a folder overwrites no file.
                                if self.directory {
                                    ui.label(row);
                                } else if ui.selectable_label(false, row).clicked() {
                                    file = Some((listed.uri.clone(), entry.name.clone()));
                                }
                            }
                        }
                    }
                });
            if listed.truncated && !self.remote.browser.is_listing() {
                match &listed.next_cursor {
                    Some(cursor) => {
                        if button(ui, Button::new(LOAD_MORE).dense()).clicked {
                            more = Some((listed.uri.clone(), cursor.clone()));
                        }
                    }
                    None => note(ui, "This folder holds more than can be listed here."),
                }
            }
        }
        if self.remote.browser.is_listing() {
            ui.horizontal(|ui| {
                // Still under reduced motion, which the cue reads from the context.
                let _ = meridian_egui::loading(ui, meridian_egui::Loading::new(LISTING_FOLDER));
                if button(ui, Button::new(STOP_LISTING).dense()).clicked {
                    self.remote.browser.cancel();
                }
            });
        }
        if let Some(uri) = go_to {
            self.descend(&uri, vault, ui.ctx());
        } else if let Some((folder, name)) = file {
            self.remote.address = folder;
            self.remote.name = name;
        } else if let Some((uri, cursor)) = more {
            self.remote.list(uri, Some(cursor), vault, ui.ctx());
        }
    }

    /// Give `field` the keyboard the first time its layer is drawn.
    fn focus_once(&mut self, field: &egui::Response) {
        if !self.focused {
            field.request_focus();
            self.focused = true;
        }
    }
}

/// A file's row: its name, then its size and when it was written, when known.
fn file_row(entry: &StorageEntry) -> String {
    let mut parts = vec![entry.name.clone()];
    parts.extend(entry.size.map(crate::protocol::human_bytes));
    parts.extend(
        entry
            .last_modified
            .as_deref()
            .map(|at| at.replace('T', " ").trim_end_matches('Z').to_string()),
    );
    parts.join("  \u{b7}  ")
}

fn place_note(path: &str, protocol_dir: Option<&Path>) -> &'static str {
    match (path.trim().is_empty(), outside_protocol(path, protocol_dir)) {
        (true, _) => "",
        (false, None) => INSIDE,
        (false, Some(_)) => OUTSIDE,
    }
}

fn critical_ink(ui: &egui::Ui) -> egui::Color32 {
    let mode = if ui.visuals().dark_mode {
        crate::design::Mode::Dark
    } else {
        crate::design::Mode::Light
    };
    chrome::tone_colour(Tone::Critical, mode)
}

fn note(ui: &mut egui::Ui, words: &str) {
    let muted = chrome::colour(semantic(ui.visuals().dark_mode).text.secondary);
    ui.label(egui::RichText::new(words).font(ui_font()).color(muted));
}

fn text_field(ui: &mut egui::Ui, id: egui::Id, text: &mut String) -> egui::Response {
    egui::TextEdit::singleline(text)
        .id(id)
        .font(mono_font())
        .desired_width(f32::INFINITY)
        .show(ui)
        .response
        .response
}

fn entered(ui: &egui::Ui, field: &egui::Response) -> bool {
    field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

/// What a destination's field did with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldEvent {
    /// Nothing.
    None,
    /// Its text changed.
    Changed,
    /// It asked for the modal.
    Browse(DestinationAsk),
}

/// **A destination's field in a form**: `text` to edit, the buttons that open the
/// modal on it, and where a local path lands.
pub fn field(
    ui: &mut egui::Ui,
    id: egui::Id,
    text: &mut String,
    directory: bool,
    options: DestinationOptions,
    protocol_dir: Option<&Path>,
) -> FieldEvent {
    let mut event = FieldEvent::None;
    if text_field(ui, id, text).changed() {
        *text = plain_scheme(text);
        event = FieldEvent::Changed;
    }
    let ask = |layer| {
        FieldEvent::Browse(DestinationAsk {
            layer,
            directory,
            options,
            remote_only: false,
            allow_file_servers: false,
            pick_existing_folder: false,
            title: None,
        })
    };
    ui.horizontal_wrapped(|ui| {
        if button(ui, Button::new(BROWSE).dense()).clicked {
            event = ask(StorageLayer::Local);
        }
        if options.allow_remote && button(ui, Button::new(BROWSE_REMOTE).dense()).clicked {
            event = ask(StorageLayer::Remote);
        }
    });
    if RemoteService::of_address(text).is_none() && !text.trim().is_empty() {
        // A refused path is said by the form, as the field's fault.
        if refusal(text, options, protocol_dir).is_none() {
            note(ui, place_note(text, protocol_dir));
        }
    }
    event
}

/// Why a form may not keep `text` as a destination: a step that writes only inside the
/// Protocol's folder is given a path elsewhere, or one that starts with `~` or holds
/// `://`, which arc takes as a folder's name.
#[must_use]
pub fn refusal(
    text: &str,
    options: DestinationOptions,
    protocol_dir: Option<&Path>,
) -> Option<&'static str> {
    let elsewhere = || {
        text.trim().starts_with('~')
            || text.contains("://")
            || outside_protocol(text, protocol_dir).is_some()
    };
    (options.inside_only && !text.trim().is_empty() && elsewhere()).then_some(INSIDE_ONLY)
}

/// [`field`] over the value `key` of an operation's draft.
pub fn draft_field(
    ui: &mut egui::Ui,
    draft: &mut Draft,
    key: &'static str,
    directory: bool,
    options: DestinationOptions,
    protocol_dir: Option<&Path>,
) -> FormEvent {
    let mut text = draft.value(key).unwrap_or_default().to_string();
    let id = egui::Id::new(("operation-destination", key));
    match field(ui, id, &mut text, directory, options, protocol_dir) {
        FieldEvent::None => FormEvent::None,
        FieldEvent::Changed => {
            draft.set(key, text);
            FormEvent::Changed
        }
        FieldEvent::Browse(ask) => FormEvent::BrowseDestination(key, ask),
    }
}

/// What an operator's destination may be: a path inside the Protocol's folder. Every
/// operator arc describes gives its outputs relative to that folder; some refuse any
/// other path when they run, and some do not.
#[must_use]
pub const fn operator_options(default_ext: &'static str, directory: bool) -> DestinationOptions {
    DestinationOptions {
        default_ext,
        allow_directory: directory,
        allow_remote: false,
        inside_only: true,
    }
}

/// [`field`] over the value `key` of an operator's draft, for a slot's
/// [`crate::operator_ui::OperatorUi::field_widget`] whose operator does not mark the
/// value `x-kind: output_path`. Answers `true`: it drew the field.
pub fn operator_field(
    key: &str,
    cx: &mut OperatorFieldCx<'_>,
    ui: &mut egui::Ui,
    default_ext: &'static str,
    directory: bool,
) -> bool {
    let mut text = cx
        .draft
        .with
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    note(ui, key);
    let id = crate::operator_form::field_id(key);
    let options = operator_options(default_ext, directory);
    match field(ui, id, &mut text, directory, options, cx.protocol_dir) {
        FieldEvent::None => {}
        FieldEvent::Changed => {
            if text.is_empty() {
                cx.draft.with.remove(key);
            } else {
                cx.draft.with.insert(key.to_string(), text.into());
            }
            cx.changed = true;
        }
        FieldEvent::Browse(ask) => *cx.destination_ask = Some((key.to_string(), ask)),
    }
    let written = cx.draft.with.get(key).and_then(serde_json::Value::as_str);
    cx.refused = refusal(written.unwrap_or_default(), options, cx.protocol_dir);
    if let Some(fault) = cx.fault {
        let critical = critical_ink(ui);
        ui.label(egui::RichText::new(fault).font(ui_font()).color(critical));
    }
    true
}

/// Remote URI field for an operator slot (`opendal_put.to`, `opendal_fetch.from`,
/// `opendal_list.from`), pairing direct URI typing with **Browse remote…** on the
/// shared Destination modal's Remote layer (no local-only refusal).
pub fn operator_remote_field(
    key: &str,
    cx: &mut OperatorFieldCx<'_>,
    ui: &mut egui::Ui,
    directory: bool,
    pick_existing_folder: bool,
    title: Option<&'static str>,
) -> bool {
    let mut text = cx
        .draft
        .with
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    note(ui, key);
    let id = crate::operator_form::field_id(key);
    if text_field(ui, id, &mut text).changed() {
        if text.trim().is_empty() {
            cx.draft.with.remove(key);
        } else {
            cx.draft.with.insert(key.to_string(), text.into());
        }
        cx.changed = true;
    }
    ui.horizontal_wrapped(|ui| {
        if button(ui, Button::new(BROWSE_REMOTE).dense()).clicked {
            *cx.destination_ask = Some((
                key.to_string(),
                DestinationAsk {
                    layer: StorageLayer::Remote,
                    directory,
                    options: DestinationOptions {
                        default_ext: "",
                        allow_directory: directory,
                        allow_remote: true,
                        inside_only: false,
                    },
                    remote_only: true,
                    allow_file_servers: true,
                    pick_existing_folder,
                    title,
                },
            ));
        }
    });
    if let Some(fault) = cx.fault {
        let critical = critical_ink(ui);
        ui.label(egui::RichText::new(fault).font(ui_font()).color(critical));
    }
    true
}
