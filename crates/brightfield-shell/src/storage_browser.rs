//! **Listing a bucket or container on a worker**: what the destination picker's
//! Remote tab browses with.
//!
//! arc holds the storage client. [`ArcStorageLister`] runs `arc storage ls --json`
//! as a child of this binary, the way [`crate::run`] runs a Protocol, and gives it
//! the picked credential's values over `--secrets-stdin`, in place of an argument, an
//! environment variable or a file. The child is told each value's name in
//! `--credential-json`, which holds no value.
//!
//! [`StorageBrowser`] holds one listing at a time. Asking for another, or dropping
//! the browser, kills the child still running and drops its answer, so a slow
//! listing of a folder the explorer has left never replaces the one on screen
//! (`storage_browser_cancels_in_flight_request_and_drops_stale_responses` in
//! `tests/destination_picker.rs`).
//!
//! arc removes secret values from what it reports. They are removed again here
//! before a message reaches the window, since a child that ends badly may say
//! something arc did not write.

use std::fmt;
use std::io::{Read, Write as _};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use zeroize::Zeroizing;

use crate::run::{arc_command, without_colour_codes, Runner};

/// What a secret value is replaced with in a message.
const REDACTED: &str = "[hidden]";

/// Whether a listed entry is a folder or a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageEntryKind {
    /// A prefix, which is listed in turn.
    Dir,
    /// An object.
    File,
}

/// One folder or file of a listing.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct StorageEntry {
    /// Its name within the folder listed; a folder's ends in `/`.
    pub name: String,
    /// Its whole address.
    pub uri: String,
    /// Folder or file.
    pub kind: StorageEntryKind,
    /// A file's size in bytes, when the store gives one.
    #[serde(default)]
    pub size: Option<u64>,
    /// When a file was last written, when the store says.
    #[serde(default)]
    pub last_modified: Option<String>,
}

/// One page of a folder, as `arc storage ls --json` prints it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct StorageListing {
    /// The folder listed.
    pub uri: String,
    /// Its folders, then its files.
    #[serde(default)]
    pub entries: Vec<StorageEntry>,
    /// Whether the folder holds more than this page.
    #[serde(default)]
    pub truncated: bool,
    /// What the next page is asked for with. Absent on the last page, or when
    /// arc stopped at the most it will read of one folder.
    #[serde(default)]
    pub next_cursor: Option<String>,
}

/// Why a listing failed.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct StorageFailure {
    /// arc's word for the kind of failure, such as `auth_failed`.
    #[serde(rename = "error")]
    pub code: String,
    /// The store's or arc's own account of it, holding no secret value.
    pub message: String,
}

impl StorageFailure {
    fn engine(message: impl Into<String>) -> Self {
        Self {
            code: "storage_error".to_string(),
            message: message.into(),
        }
    }

    /// What happened and what to do, in Brightfield's words. arc's own account is
    /// [`Self::message`].
    #[must_use]
    pub fn sentence(&self) -> &'static str {
        match self.code.as_str() {
            "auth_failed" | "missing_secret" => {
                "The store did not accept these credentials. Check them, or pick another set."
            }
            "permission_denied" => {
                "These credentials cannot list this folder. You can still type the full address \
                 below."
            }
            "not_found" => "There is no bucket or folder at this address.",
            "invalid_uri" => "This address cannot be read. Check the bucket and folder names.",
            "network_error" => {
                "The store could not be reached. Check your connection, then browse again."
            }
            _ => "This folder could not be listed. You can still type the full address below.",
        }
    }
}

/// **A credential for one listing**: the kind of store, and each slot's value.
/// The values are wiped when it is dropped, and its `Debug` prints
/// the slots' names in their place.
pub struct StorageCredential {
    kind: &'static str,
    slots: Vec<(String, Zeroizing<String>)>,
}

impl fmt::Debug for StorageCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.slots.iter().map(|(slot, _)| slot.as_str()).collect();
        f.debug_struct("StorageCredential")
            .field("kind", &self.kind)
            .field("slots", &names)
            .finish()
    }
}

impl StorageCredential {
    /// A credential of arc's `kind` (`s3`, `r2`, `gcs` or `azure`) holding `slots`.
    #[must_use]
    pub fn new(kind: &'static str, slots: Vec<(String, Zeroizing<String>)>) -> Self {
        Self { kind, slots }
    }

    /// The name `slot`'s value goes to the child under. arc prefers a variable of
    /// its environment to one on stdin, so the names are Brightfield's own and the
    /// child is started without them.
    fn variable(slot: &str) -> String {
        format!("BRIGHTFIELD_STORAGE_{}", slot.to_ascii_uppercase())
    }

    /// What `--credential-json` is given: the kind of store and the name each
    /// slot's value goes under, and no value.
    #[must_use]
    pub fn metadata_json(&self) -> String {
        let env: serde_json::Map<String, serde_json::Value> = self
            .slots
            .iter()
            .map(|(slot, _)| (slot.clone(), Self::variable(slot).into()))
            .collect();
        serde_json::json!({ "type": self.kind, "env": env }).to_string()
    }

    /// What goes over stdin: each value under its name. The buffer is sized first,
    /// so it does not grow and leave a copy of a value behind.
    fn stdin_payload(&self) -> Result<Zeroizing<Vec<u8>>, serde_json::Error> {
        let named: std::collections::BTreeMap<String, &str> = self
            .slots
            .iter()
            .map(|(slot, value)| (Self::variable(slot), value.as_str()))
            .collect();
        let room = named.iter().map(|(k, v)| k.len() + v.len() * 6 + 8).sum();
        let mut payload = Zeroizing::new(Vec::with_capacity(room));
        serde_json::to_writer(&mut *payload, &named)?;
        Ok(payload)
    }

    /// `text` with each secret value taken out, the longest first so that one value
    /// inside another leaves nothing of the longer behind.
    fn scrub(&self, text: &str) -> String {
        let mut values: Vec<&str> = self
            .slots
            .iter()
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.trim().is_empty())
            .collect();
        values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        values.into_iter().fold(text.to_string(), |said, value| {
            said.replace(value, REDACTED)
        })
    }
}

/// One listing to make.
#[derive(Debug)]
pub struct StorageRequest {
    /// The folder to list, such as `s3://bucket/exports/`.
    pub uri: String,
    /// The credential to list it with; `None` for a public bucket.
    pub credential: Option<StorageCredential>,
    /// Where to go on from, for a folder's next page.
    pub cursor: Option<String>,
}

/// **The way to stop one listing**: shared by the browser, which stops it, and the
/// lister, which says what to stop.
#[derive(Clone, Debug, Default)]
pub struct StorageCancel {
    stopped: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl StorageCancel {
    /// Whether the listing was stopped.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Stop the listing, killing its child when it has one. The worker reaps it.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(child) = self.lock().as_mut() {
            let _ = child.kill();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Child>> {
        self.child.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What lists a folder of a store. A test gives the picker one of its own, so that
/// it reaches no network.
pub trait StorageLister: Send + Sync {
    /// List the folder `request` names, returning early once `cancel` is stopped.
    ///
    /// # Errors
    ///
    /// Why the store or arc did not list it, with no secret value in the message.
    fn list(
        &self,
        request: &StorageRequest,
        cancel: &StorageCancel,
    ) -> Result<StorageListing, StorageFailure>;
}

/// The lister the window uses: `arc storage ls`, as a child of this binary.
#[derive(Clone, Debug)]
pub struct ArcStorageLister {
    runner: Runner,
}

impl ArcStorageLister {
    /// A lister that runs arc through `runner`.
    #[must_use]
    pub const fn new(runner: Runner) -> Self {
        Self { runner }
    }
}

impl StorageLister for ArcStorageLister {
    fn list(
        &self,
        request: &StorageRequest,
        cancel: &StorageCancel,
    ) -> Result<StorageListing, StorageFailure> {
        let credential = request.credential.as_ref();
        let mut args = vec!["storage".to_string(), "ls".to_string(), request.uri.clone()];
        if let Some(credential) = credential {
            args.push("--credential-json".to_string());
            args.push(credential.metadata_json());
            args.push("--secrets-stdin".to_string());
        }
        if let Some(cursor) = &request.cursor {
            args.push("--cursor".to_string());
            args.push(cursor.clone());
        }
        args.push("--json".to_string());

        // No Protocol is read, so the child is given no folder to look for a dotenv in.
        let mut command = arc_command(self.runner.program(), &std::env::temp_dir(), &args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let payload = match credential {
            Some(credential) => {
                for (slot, _) in &credential.slots {
                    command.env_remove(StorageCredential::variable(slot));
                }
                command.stdin(Stdio::piped());
                Some(credential.stdin_payload().map_err(|_| {
                    StorageFailure::engine("Brightfield could not prepare the credentials.")
                })?)
            }
            None => None,
        };

        // Started under the lock, so a stop either comes first and starts no child, or
        // finds the child to kill.
        let (stdin, stdout, stderr) = {
            let mut held = cancel.lock();
            if cancel.is_stopped() {
                return Err(stopped());
            }
            let mut child = command.spawn().map_err(|e| {
                StorageFailure::engine(format!(
                    "Brightfield could not start its background engine: {e}"
                ))
            })?;
            let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
            *held = Some(child);
            pipes
        };
        // A child that ended before reading its stdin says why on its stdout.
        if let (Some(mut stdin), Some(payload)) = (stdin, payload) {
            let _ = stdin.write_all(&payload).and_then(|()| stdin.flush());
        }

        let errors = std::thread::spawn(move || read_all(stderr));
        let said = read_all(stdout);
        let errors = errors.join().unwrap_or_default();
        let child = cancel.lock().take();
        let succeeded = child
            .and_then(|mut child| child.wait().ok())
            .is_some_and(|status| status.success());
        if cancel.is_stopped() {
            return Err(stopped());
        }

        let scrub = |text: &str| credential.map_or_else(|| text.to_string(), |c| c.scrub(text));
        if succeeded {
            return serde_json::from_str(&said).map_err(|e| {
                StorageFailure::engine(format!("the listing could not be read: {e}"))
            });
        }
        let mut failure = serde_json::from_str::<StorageFailure>(&said).unwrap_or_else(|_| {
            let errors = without_colour_codes(&errors);
            let errors = errors.trim();
            StorageFailure::engine(if errors.is_empty() {
                "the listing ended without saying why"
            } else {
                errors
            })
        });
        failure.message = scrub(&failure.message);
        Err(failure)
    }
}

/// The answer of a listing that was stopped, which no one reads.
fn stopped() -> StorageFailure {
    StorageFailure::engine("the listing was stopped")
}

fn read_all(pipe: Option<impl Read>) -> String {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The listing being made.
struct Listing {
    cancel: StorageCancel,
    answer: Receiver<Result<StorageListing, StorageFailure>>,
}

/// **One listing at a time, on a worker.** The window asks with [`Self::begin`] and
/// reads the answer with [`Self::poll`] once a frame.
pub struct StorageBrowser {
    lister: Arc<dyn StorageLister>,
    listing: Option<Listing>,
}

impl fmt::Debug for StorageBrowser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StorageBrowser")
            .field("listing", &self.listing.is_some())
            .finish_non_exhaustive()
    }
}

impl StorageBrowser {
    /// A browser that lists with `lister`.
    #[must_use]
    pub fn new(lister: Arc<dyn StorageLister>) -> Self {
        Self {
            lister,
            listing: None,
        }
    }

    /// List what `request` names, stopping the listing before it. `wake` is called
    /// from the worker once there is an answer to poll.
    pub fn begin(&mut self, request: StorageRequest, wake: impl Fn() + Send + 'static) {
        self.cancel();
        let (tx, answer) = mpsc::channel();
        let cancel = StorageCancel::default();
        let (lister, stop) = (self.lister.clone(), cancel.clone());
        std::thread::spawn(move || {
            let listed = lister.list(&request, &stop);
            // The credential goes as soon as the listing is done with it.
            drop(request);
            if !stop.is_stopped() && tx.send(listed).is_ok() {
                wake();
            }
        });
        self.listing = Some(Listing { cancel, answer });
    }

    /// Whether a listing is being made.
    #[must_use]
    pub const fn is_listing(&self) -> bool {
        self.listing.is_some()
    }

    /// Stop the listing being made and drop its answer. Whether there was one.
    pub fn cancel(&mut self) -> bool {
        self.listing
            .take()
            .map(|listing| listing.cancel.stop())
            .is_some()
    }

    /// The answer of the listing last begun, once, when it has come.
    pub fn poll(&mut self) -> Option<Result<StorageListing, StorageFailure>> {
        let answer = match self.listing.as_ref()?.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(StorageFailure::engine(
                "the listing stopped without an answer",
            )),
        };
        self.listing = None;
        Some(answer)
    }
}

impl Drop for StorageBrowser {
    fn drop(&mut self) {
        self.cancel();
    }
}
