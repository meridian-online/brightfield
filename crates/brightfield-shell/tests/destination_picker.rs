//! The Destination modal and the listing behind it: where a step's file goes by
//! default, what a picked path is recorded as, a listing that is stopped, arc's
//! listing of a store with a saved credential, and the modal in a window.
//!
//! The store is a stub on this machine and every vault is in memory, so no test
//! reaches a network or the Keychain.

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use brightfield_shell::destination_picker::{
    self as picker, DestinationModal, DestinationOptions, RemoteService, StorageLayer,
};
use brightfield_shell::secrets::{CredentialsVault, GroupTemplate, MemorySecretStore};
use brightfield_shell::storage_browser::{
    ArcStorageLister, StorageBrowser, StorageCancel, StorageCredential, StorageEntry,
    StorageEntryKind, StorageFailure, StorageLister, StorageListing, StorageRequest,
};
use zeroize::Zeroizing;

use crate::support::operations::{runner, OpWindow};
use crate::support::writer::{self, start_writer, EVERYWHERE};

const PATIENCE: Duration = Duration::from_secs(60);
const KEY_ID: &str = "AKIAEXAMPLEKEY1234";
const SECRET: &str = "a-secret-s3-value-987654321";

/// A lister that answers at once with one folder and one file.
struct Shelf;

impl StorageLister for Shelf {
    fn list(
        &self,
        request: &StorageRequest,
        _: &StorageCancel,
    ) -> Result<StorageListing, StorageFailure> {
        Ok(listing(&request.uri))
    }
}

fn listing(uri: &str) -> StorageListing {
    let entry = |name: &str, kind| StorageEntry {
        name: name.to_string(),
        uri: format!("{uri}{name}"),
        kind,
        size: None,
        last_modified: None,
    };
    StorageListing {
        uri: uri.to_string(),
        entries: vec![
            entry("daily/", StorageEntryKind::Dir),
            entry("old.parquet", StorageEntryKind::File),
        ],
        truncated: false,
        next_cursor: None,
    }
}

fn modal(options: DestinationOptions, directory: bool) -> DestinationModal {
    DestinationModal::new(options, "orders", directory, Arc::new(Shelf))
}

fn empty_vault() -> CredentialsVault {
    CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()))
}

fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let started = Instant::now();
    while !ready() {
        assert!(started.elapsed() < PATIENCE, "{what} never came");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn destination_modal_defaults_to_portable_relative_path_and_normalises_local_picks() {
    let tmp = tempfile::tempdir().expect("a temp folder");
    let protocol = tmp.path().join("protocol");
    std::fs::create_dir_all(&protocol).expect("the Protocol's folder");
    let dir = Some(protocol.as_path());
    let chosen = |modal: &DestinationModal| modal.destination(dir).expect("a destination").path;

    let mut file = modal(EVERYWHERE, false);
    assert_eq!(chosen(&file), "exports/orders.csv");
    let mut folder = modal(EVERYWHERE, true);
    assert_eq!(chosen(&folder), "exports/orders/");
    let only_files = DestinationOptions {
        allow_directory: false,
        ..EVERYWHERE
    };
    assert_eq!(
        chosen(&modal(only_files, true)),
        "exports/orders.csv",
        "a step that writes no folder is never given one"
    );

    // Inside the Protocol's folder, by its own spelling and by its real one, which
    // differ where the temp folder is behind a link. Neither file exists yet.
    file.take_local_pick(&protocol.join("out/orders.csv"), dir);
    assert_eq!(chosen(&file), "out/orders.csv");
    let real = protocol.canonicalize().expect("the real folder");
    file.take_local_pick(&real.join("out/../orders.csv"), dir);
    assert_eq!(chosen(&file), "orders.csv");
    folder.take_local_pick(&protocol.join("parts"), dir);
    assert_eq!(chosen(&folder), "parts/");

    // Outside it, including a sibling whose name starts the same way.
    let outside = tmp.path().join("protocol-two/orders.csv");
    file.take_local_pick(&outside, dir);
    assert_eq!(chosen(&file), outside.to_string_lossy());
    assert!(picker::outside_protocol(&chosen(&file), dir).is_some());
    assert!(picker::outside_protocol("../orders.csv", dir).is_some());
    assert!(picker::outside_protocol("exports/orders.csv", dir).is_none());

    // A path typed from the home folder is recorded as a picked one is.
    let home = std::env::home_dir().expect("a home folder");
    let under_home = home.join("a-protocol-of-this-test");
    let at = |typed: &str| {
        let held = modal(EVERYWHERE, false).holding(typed, None, StorageLayer::Local);
        held.destination(Some(&under_home)).expect("a path").path
    };
    assert_eq!(at("~/a-protocol-of-this-test/out/a.csv"), "out/a.csv");
    assert_eq!(at("~/a.csv"), home.join("a.csv").to_string_lossy());
    assert_eq!(at("file://exports/a.csv"), "exports/a.csv");
    let folder = |typed: &str| {
        let held = modal(EVERYWHERE, true).holding(typed, None, StorageLayer::Local);
        held.destination(Some(&under_home)).map(|taken| taken.path)
    };
    assert_eq!(folder("file://parts"), Ok("parts/".to_string()));
    assert_eq!(folder("file://"), Err("Name the folder to write."));

    // With no folder yet, the panel opens on Downloads; then the Protocol, then exports.
    assert!(picker::browse_from(None).ends_with("Downloads"));
    assert_eq!(picker::browse_from(dir), protocol);
    std::fs::create_dir(protocol.join("exports")).expect("exports");
    assert_eq!(picker::browse_from(dir), protocol.join("exports"));
}

/// A lister that holds each listing until its cancel is stopped or it is let go.
struct Held {
    begun: Mutex<mpsc::Sender<(String, StorageCancel)>>,
    release: Arc<Mutex<Vec<String>>>,
    ended: Arc<AtomicUsize>,
}

impl StorageLister for Held {
    fn list(
        &self,
        request: &StorageRequest,
        cancel: &StorageCancel,
    ) -> Result<StorageListing, StorageFailure> {
        let uri = request.uri.clone();
        let _ = self
            .begun
            .lock()
            .unwrap()
            .send((uri.clone(), cancel.clone()));
        // It answers even when stopped, as a listing that ended just before would.
        while !cancel.is_stopped() && !self.release.lock().unwrap().contains(&uri) {
            std::thread::sleep(Duration::from_millis(2));
        }
        self.ended.fetch_add(1, Ordering::SeqCst);
        Ok(listing(&uri))
    }
}

#[test]
fn storage_browser_cancels_in_flight_request_and_drops_stale_responses() {
    let (tx, begun) = mpsc::channel();
    let release = Arc::new(Mutex::new(Vec::new()));
    let ended = Arc::new(AtomicUsize::new(0));
    let lister: Arc<dyn StorageLister> = Arc::new(Held {
        begun: Mutex::new(tx),
        release: release.clone(),
        ended: ended.clone(),
    });
    let ask = |uri: &str| StorageRequest {
        uri: uri.to_string(),
        credential: None,
        cursor: None,
    };

    let mut browser = StorageBrowser::new(lister.clone());
    browser.begin(ask("s3://bucket/a/"), || {});
    let (_, first) = begun
        .recv_timeout(PATIENCE)
        .expect("the first listing begins");
    browser.begin(ask("s3://bucket/b/"), || {});
    let (_, second) = begun.recv_timeout(PATIENCE).expect("the second begins");
    assert!(
        first.is_stopped(),
        "a new prefix stops the listing before it"
    );
    assert!(!second.is_stopped());
    wait_until("the end of the first", || ended.load(Ordering::SeqCst) == 1);
    assert!(browser.poll().is_none(), "the first's answer is dropped");
    release.lock().unwrap().push("s3://bucket/b/".to_string());
    let mut answer = None;
    wait_until("the second's answer", || {
        answer = browser.poll();
        answer.is_some()
    });
    assert_eq!(answer.unwrap().expect("it lists").uri, "s3://bucket/b/");
    assert!(!browser.is_listing());

    // The modal: another credential stops the listing, and so does closing it.
    let vault = empty_vault();
    let ctx = egui::Context::default();
    let mut modal = DestinationModal::new(EVERYWHERE, "orders", false, lister);
    modal.show_layer(StorageLayer::Remote);
    modal.set_remote("s3://bucket/c/", "orders.csv");
    modal.browse_remote(&vault, &ctx);
    let (_, third) = begun.recv_timeout(PATIENCE).expect("the third begins");
    modal.pick_credential(Some("another".to_string()));
    assert!(third.is_stopped());
    assert!(!modal.is_listing());
    modal.pick_credential(None);
    modal.browse_remote(&vault, &ctx);
    let (_, fourth) = begun.recv_timeout(PATIENCE).expect("the fourth begins");
    modal.set_remote("s3://", "orders.csv");
    modal.browse_remote(&vault, &ctx);
    assert!(fourth.is_stopped(), "an address with no bucket stops it");
    assert!(!modal.is_listing());
    modal.set_remote("s3://bucket/c/", "orders.csv");
    modal.browse_remote(&vault, &ctx);
    let (_, fifth) = begun.recv_timeout(PATIENCE).expect("the fifth begins");
    drop(modal);
    assert!(fifth.is_stopped(), "closing the modal stops its listing");
}

/// A store on this machine that answers every request with `status` and `body`,
/// and keeps what each asked for.
fn stub_store(status: u16, body: String) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let endpoint = format!("http://{}", listener.local_addr().expect("its address"));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let keep = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut lines = BufReader::new(stream.try_clone().expect("the stream clones"));
            let mut request = String::new();
            loop {
                let mut line = String::new();
                if lines.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                request.push_str(&line);
            }
            keep.lock().unwrap().push(request);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} Said\r\nContent-Type: application/xml\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (endpoint, asked)
}

fn s3_credential(endpoint: &str) -> StorageCredential {
    let slot = |name: &str, value: &str| (name.to_string(), Zeroizing::new(value.to_string()));
    StorageCredential::new(
        "s3",
        vec![
            slot("key_id", KEY_ID),
            slot("secret", SECRET),
            slot("region", "us-east-1"),
            slot("endpoint", endpoint),
        ],
    )
}

#[test]
fn arc_storage_lister_runs_child_with_secrets_stdin_and_scrubs_errors() {
    let page = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Name>bucket</Name><Prefix>exports/</Prefix><KeyCount>2</KeyCount>
  <MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated>
  <Contents><Key>exports/orders.parquet</Key>
    <LastModified>2026-12-18T08:30:00.000Z</LastModified>
    <ETag>"a1"</ETag><Size>1048576</Size></Contents>
  <CommonPrefixes><Prefix>exports/2026/</Prefix></CommonPrefixes>
</ListBucketResult>"#;
    let (endpoint, asked) = stub_store(200, page.to_string());
    let lister = ArcStorageLister::new(runner());
    let request = |endpoint: &str| StorageRequest {
        uri: "s3://bucket/exports/".to_string(),
        credential: Some(s3_credential(endpoint)),
        cursor: None,
    };

    let listed = lister
        .list(&request(&endpoint), &StorageCancel::default())
        .expect("the stub store lists");
    let named: Vec<_> = listed
        .entries
        .iter()
        .map(|e| (e.name.as_str(), e.kind, e.size))
        .collect();
    assert_eq!(
        named,
        [
            ("2026/", StorageEntryKind::Dir, None),
            ("orders.parquet", StorageEntryKind::File, Some(1_048_576)),
        ]
    );
    // The key only reaches the store when the child read it from stdin.
    let requests = asked.lock().unwrap().join("\n");
    assert!(
        requests.contains(KEY_ID),
        "the request was not signed: {requests}"
    );

    // What names the values on the command line holds none of them.
    let credential = s3_credential(&endpoint);
    for shown in [credential.metadata_json(), format!("{credential:?}")] {
        for secret in [KEY_ID, SECRET, endpoint.as_str()] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    // A store that repeats the values in its refusal.
    let refusal = format!(
        "<Error><Code>AccessDenied</Code><Message>{KEY_ID} with {SECRET} is refused</Message>\
         </Error>"
    );
    let (endpoint, asked) = stub_store(403, refusal);
    let failure = lister
        .list(&request(&endpoint), &StorageCancel::default())
        .expect_err("the stub store refuses");
    assert!(
        !asked.lock().unwrap().is_empty(),
        "the store was never asked"
    );
    let said = format!("{failure:?} {}", failure.sentence());
    assert!(!said.contains(KEY_ID) && !said.contains(SECRET), "{said}");
    assert_ne!(failure.code, "storage_error", "{said}");

    // One stopped before it starts runs no child.
    let before = asked.lock().unwrap().len();
    let stopped = StorageCancel::default();
    stopped.stop();
    assert!(lister.list(&request(&endpoint), &stopped).is_err());
    assert_eq!(asked.lock().unwrap().len(), before);
}

/// A stop while the store holds its answer kills the child, so the listing ends
/// long before arc's own 30 second limit.
#[test]
fn stopping_a_listing_kills_its_child() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let endpoint = format!("http://{}", listener.local_addr().expect("its address"));
    let cancel = StorageCancel::default();
    let stop = cancel.clone();
    let (tx, ended) = mpsc::channel();
    std::thread::spawn(move || {
        let request = StorageRequest {
            uri: "s3://bucket/exports/".to_string(),
            credential: Some(s3_credential(&endpoint)),
            cursor: None,
        };
        let _ = tx.send(ArcStorageLister::new(runner()).list(&request, &cancel));
    });
    let _held = listener.accept().expect("the child asks the store");
    stop.stop();
    let answer = ended
        .recv_timeout(Duration::from_secs(15))
        .expect("the listing ends once it is stopped");
    assert!(answer.is_err());
}

#[test]
fn remote_tab_allows_direct_uri_without_listing_and_composes_filename() {
    let mut modal = modal(EVERYWHERE, false);
    modal.show_layer(StorageLayer::Remote);
    modal.set_remote("s3://bucket/exports/", "orders.parquet");
    assert!(modal.entries().is_empty(), "nothing has been listed");
    let path = |modal: &DestinationModal| modal.destination(None).map(|chosen| chosen.path);
    assert_eq!(
        path(&modal).as_deref(),
        Ok("s3://bucket/exports/orders.parquet")
    );
    modal.set_remote("s3://bucket/exports/whole.csv", "");
    assert_eq!(path(&modal).as_deref(), Ok("s3://bucket/exports/whole.csv"));
    modal.set_remote("s3://bucket/exports/", " ");
    assert!(path(&modal).is_err(), "a folder alone names no file");
    modal.set_remote("s3://", "orders.csv");
    assert!(path(&modal).is_err(), "no bucket");

    let compose = |service, address, name, directory| {
        picker::compose_remote(service, address, name, directory).expect("an address")
    };
    // A dot in a bucket's name is not a file's extension.
    assert_eq!(
        compose(RemoteService::S3, "s3://my.bucket", "a.csv", false),
        "s3://my.bucket/a.csv"
    );
    assert_eq!(
        compose(RemoteService::R2, "bucket/x", "parts", true),
        "r2://bucket/x/parts/"
    );
    assert_eq!(
        compose(RemoteService::Azure, "azblob://box/x/", "a.csv", false),
        "az://box/x/a.csv"
    );
    // The scheme in capitals is recorded as arc reads it; the bucket is kept as typed.
    assert_eq!(
        compose(RemoteService::S3, "S3://Bucket/x/", "a.csv", false),
        "s3://Bucket/x/a.csv"
    );

    // Opened again on a destination, it holds the same one.
    for (address, directory) in [
        ("s3://bucket/exports/orders.parquet", false),
        ("gcs://bucket/orders.csv", false),
        ("r2://bucket/exports/parts/", true),
    ] {
        let again = DestinationModal::new(EVERYWHERE, "x", directory, Arc::new(Shelf)).holding(
            address,
            None,
            StorageLayer::Remote,
        );
        assert_eq!(path(&again).as_deref(), Ok(address));
    }
    // A folder's address, for a step that writes one file, takes the default name.
    let folder = DestinationModal::new(EVERYWHERE, "orders", false, Arc::new(Shelf)).holding(
        "s3://bucket/exports/",
        None,
        StorageLayer::Remote,
    );
    assert_eq!(
        path(&folder).as_deref(),
        Ok("s3://bucket/exports/orders.csv")
    );

    // Under Local, a remote address is told where it goes, folder or not.
    for address in ["s3://bucket/a.csv", "s3://bucket/exports/"] {
        let mut local = DestinationModal::new(EVERYWHERE, "orders", false, Arc::new(Shelf));
        local.take_local_pick(Path::new(address), None);
        let said = path(&local).expect_err("not a path here");
        assert!(said.contains("under Remote"), "{address}: {said}");
    }
}

#[test]
fn a_store_is_offered_only_the_sets_that_can_sign_in_to_it() {
    let mut vault = empty_vault();
    let slots = |names: &[&str]| -> BTreeMap<String, String> {
        names
            .iter()
            .map(|name| ((*name).to_string(), "value".to_string()))
            .collect()
    };
    for (label, template, names) in [
        ("s3", GroupTemplate::S3R2, &["key_id", "secret"][..]),
        ("half", GroupTemplate::Custom, &["key_id"][..]),
        (
            "azure",
            GroupTemplate::AzureBlob,
            &["account_name", "account_key"][..],
        ),
    ] {
        vault
            .add_group(label, template, &slots(names))
            .expect("the set is saved");
    }
    let offered = |service: RemoteService| -> Vec<String> {
        service
            .credentials(&vault)
            .into_iter()
            .map(|(_, label)| label)
            .collect()
    };
    assert_eq!(offered(RemoteService::S3), ["s3"]);
    assert!(
        offered(RemoteService::R2).is_empty(),
        "no account or endpoint"
    );
    assert_eq!(offered(RemoteService::Azure), ["azure"]);
}

/// A lister that refuses every folder, and counts how often it is asked.
struct Refuses(AtomicUsize);

impl StorageLister for Refuses {
    fn list(
        &self,
        _: &StorageRequest,
        _: &StorageCancel,
    ) -> Result<StorageListing, StorageFailure> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(StorageFailure {
            code: "auth_failed".to_string(),
            message: "failed to load signing credential".to_string(),
        })
    }
}

#[test]
fn a_store_that_needs_credentials_says_so_when_none_are_picked() {
    let refuses = Arc::new(Refuses(AtomicUsize::new(0)));
    let mut modal = DestinationModal::new(EVERYWHERE, "orders", false, refuses.clone());
    modal.show_layer(StorageLayer::Remote);
    let (vault, ctx) = (empty_vault(), egui::Context::default());

    // arc refuses these without a credential, so it is not asked.
    for address in ["r2://bucket/", "az://box/"] {
        modal.set_remote(address, "orders.csv");
        modal.browse_remote(&vault, &ctx);
        assert!(!modal.is_listing());
        assert_eq!(modal.failure(), Some((picker::NEEDS_CREDENTIALS, "")));
        // The address can still be written to unlisted.
        assert!(modal.destination(None).is_ok());
    }
    assert_eq!(refuses.0.load(Ordering::SeqCst), 0);

    // S3 is asked, and its refusal does not speak of credentials no one gave.
    modal.set_remote("s3://bucket/", "orders.csv");
    modal.browse_remote(&vault, &ctx);
    wait_until("the refusal", || {
        modal.poll();
        modal.failure().is_some()
    });
    assert_eq!(refuses.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        modal.failure(),
        Some((
            picker::NEEDS_CREDENTIALS,
            "failed to load signing credential"
        ))
    );
}

#[test]
fn an_address_with_no_bucket_is_not_listed() {
    let refuses = Arc::new(Refuses(AtomicUsize::new(0)));
    let mut modal = DestinationModal::new(EVERYWHERE, "orders", false, refuses.clone());
    modal.show_layer(StorageLayer::Remote);
    let (vault, ctx) = (empty_vault(), egui::Context::default());

    // As the layer opens, then as typed.
    for address in [
        None,
        Some(""),
        Some("s3:///"),
        Some("s3:///a.csv"),
        Some("s3://  /"),
        Some("r2://"),
    ] {
        if let Some(address) = address {
            modal.set_remote(address, "orders.csv");
        }
        modal.browse_remote(&vault, &ctx);
        assert!(!modal.is_listing(), "{address:?}");
        assert_eq!(
            modal.failure(),
            Some(("Enter a bucket to browse.", "")),
            "{address:?}"
        );
    }
    assert_eq!(refuses.0.load(Ordering::SeqCst), 0);
}

#[test]
fn a_set_that_does_not_fit_the_store_is_let_go() {
    let mut vault = empty_vault();
    let slots = BTreeMap::from(["key_id", "secret"].map(|s| (s.to_string(), "value".to_string())));
    vault
        .add_group("s3", GroupTemplate::S3R2, &slots)
        .expect("the set is saved");
    let id = vault.entries()[0].id.clone();
    let ctx = egui::Context::default();
    let held_after = |address: &str, vault: &CredentialsVault| {
        let mut modal =
            modal(EVERYWHERE, false).holding(address, Some(id.clone()), StorageLayer::Remote);
        modal.browse_remote(vault, &ctx);
        modal.destination(None).expect("a destination").credential
    };
    assert_eq!(
        held_after("s3://bucket/a.csv", &vault),
        Some(id.clone()),
        "a set that fits stays picked"
    );
    assert_eq!(held_after("az://box/a.csv", &vault), None);
    assert_eq!(
        held_after("s3://bucket/a.csv", &empty_vault()),
        None,
        "a set no longer saved"
    );
}

#[test]
fn enter_in_the_address_browses_until_it_names_a_file() {
    let mut win = window();
    start_writer(&mut win);
    assert!(win.texts.iter().any(|t| t == "continue"), "{:?}", win.texts);
    win.click_text("Remote");
    win.settle();
    for (address, hint) in [
        ("s3://bucket/exports/", "browse"),
        ("s3://bucket/exports/whole.csv", "continue"),
    ] {
        win.key_with(egui::Key::A, egui::Modifiers::COMMAND);
        win.type_text(address);
        win.settle();
        assert!(win.texts.iter().any(|t| t == hint), "{:?}", win.texts);
        win.key(egui::Key::Enter);
        win.settle();
    }
    assert_eq!(win.app.open_overlay(), None);
    let draft = win.making().expect("Enter took the address");
    assert_eq!(draft.value("target"), Some("s3://bucket/exports/whole.csv"));
}

fn window() -> OpWindow {
    let mut win = OpWindow::on_copy_of("with_nulls.csv");
    win.app = win
        .app
        .with_descriptions(writer::descriptions())
        .with_credentials_vault(empty_vault())
        .listing_storage_with(Arc::new(Shelf));
    win.settle();
    win
}

#[test]
fn a_step_that_writes_a_file_asks_where_before_its_form_opens() {
    let mut win = window();
    let before = win.snapshot();
    start_writer(&mut win);
    assert!(win.making().is_none(), "the draft waits on the destination");
    assert!(
        win.texts.iter().any(|t| t == picker::INSIDE),
        "{:?}",
        win.texts
    );

    // A remote address is not called a place inside the folder.
    win.key_with(egui::Key::A, egui::Modifiers::COMMAND);
    win.type_text("s3://bucket/a.csv");
    win.settle();
    assert!(win.texts.iter().any(|t| t.contains("remote address")));
    assert!(!win.texts.iter().any(|t| t == picker::INSIDE));

    // Esc leaves nothing behind.
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.making().is_none());
    assert_eq!(win.snapshot(), before);

    // Enter takes the default.
    start_writer(&mut win);
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None);
    let draft = win.making().expect("the form opens on the destination");
    assert_eq!(draft.value("target"), Some("exports/with_nulls.csv"));

    // The form's own button opens the modal on what it holds, and gives it back.
    win.click_text(picker::BROWSE_REMOTE);
    assert_eq!(win.app.open_overlay(), Some("destination"));
    let modal = win.app.destination_modal_mut().expect("the modal");
    assert_eq!(modal.layer(), StorageLayer::Remote);
    modal.set_remote("s3://bucket/exports/", "nulls.csv");
    win.settle();
    win.click_text(picker::CONTINUE);
    assert_eq!(
        win.making().expect("still being made").value("target"),
        Some("s3://bucket/exports/nulls.csv")
    );

    // An address typed in the form is held with the scheme arc reads.
    for (typed, held) in [
        ("S3://Bucket/a.csv", "s3://Bucket/a.csv"),
        ("azblob://box/a.csv", "az://box/a.csv"),
        ("exports/A file.csv", "exports/A file.csv"),
    ] {
        let field = egui::Id::new(("operation-destination", "target"));
        win.ctx.memory_mut(|m| m.request_focus(field));
        win.settle();
        win.key_with(egui::Key::A, egui::Modifiers::COMMAND);
        win.type_text(typed);
        let draft = win.making().expect("still being made");
        assert_eq!(draft.value("target"), Some(held));
    }
}

#[test]
fn the_system_panel_opens_on_the_protocol_and_its_answer_fills_the_path() {
    let mut win = window();
    let protocol = win.app.held_protocol_dir().expect("a Protocol folder");
    let asked: Arc<Mutex<Vec<(PathBuf, String, bool)>>> = Arc::default();
    let keep = asked.clone();
    let mut answers = vec![None, Some(protocol.join("sheets/nulls.csv"))];
    win.app =
        win.app
            .asking_destinations_with(Box::new(move |on: &Path, name: &str, folder: bool| {
                keep.lock()
                    .unwrap()
                    .push((on.to_path_buf(), name.to_string(), folder));
                answers.pop().flatten()
            }));
    start_writer(&mut win);
    win.click_text(picker::BROWSE);
    let path = |win: &mut OpWindow| {
        let modal = win.app.destination_modal_mut().expect("the modal stays up");
        modal.local_path().to_string()
    };
    assert_eq!(path(&mut win), "sheets/nulls.csv");
    assert_eq!(
        *asked.lock().unwrap(),
        [(protocol, "with_nulls.csv".to_string(), false)]
    );
    // A cancel changes nothing.
    win.click_text(picker::BROWSE);
    assert_eq!(asked.lock().unwrap().len(), 2);
    assert_eq!(path(&mut win), "sheets/nulls.csv");
}

#[test]
fn the_credentials_sheet_gives_the_modal_back_as_it_was() {
    let mut win = window();
    start_writer(&mut win);
    win.click_text("Remote");
    let modal = win.app.destination_modal_mut().expect("the modal");
    modal.set_remote("s3://bucket/kept/", "kept.csv");
    win.settle();
    win.click_text(picker::ADD_CREDENTIALS);
    assert_eq!(win.app.open_overlay(), Some("credentials"));
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), Some("destination"));
    let modal = win.app.destination_modal_mut().expect("the modal is back");
    assert_eq!(
        modal.destination(None).map(|chosen| chosen.path).as_deref(),
        Ok("s3://bucket/kept/kept.csv")
    );
}

#[test]
fn another_document_closes_the_modal_and_the_one_set_aside() {
    for set_aside in [false, true] {
        let mut win = window();
        let second = win.dir().join("second.csv");
        std::fs::copy(win.dir().join("with_nulls.csv"), &second).expect("a second file");
        let held = win.app.held_protocol_dir();
        start_writer(&mut win);
        assert_eq!(win.app.open_overlay(), Some("destination"));
        if set_aside {
            win.click_text("Remote");
            win.click_text(picker::ADD_CREDENTIALS);
            assert_eq!(win.app.open_overlay(), Some("credentials"));
        }

        let ctx = win.ctx.clone();
        win.app.open_data_file(&ctx, &second.to_string_lossy());
        win.settle();
        assert_eq!(
            win.app.held_protocol_dir(),
            held,
            "the folder alone does not tell the two documents apart"
        );
        if win.app.open_overlay() == Some("credentials") {
            win.key(egui::Key::Escape);
            win.settle();
        }
        assert_eq!(win.app.open_overlay(), None, "set aside: {set_aside}");
        assert!(win.app.destination_modal_mut().is_none());
    }
}

#[test]
fn a_listed_folder_is_browsed_and_a_listed_file_names_the_destination() {
    let mut win = window();
    start_writer(&mut win);
    win.click_text("Remote");
    let ctx = win.ctx.clone();
    let vault = empty_vault();
    let modal = win.app.destination_modal_mut().expect("the modal");
    modal.set_remote("s3://bucket/", "orders.csv");
    modal.browse_remote(&vault, &ctx);
    for uri in ["s3://bucket/daily/daily/", "s3://bucket/daily/"] {
        wait_until("a listing", || {
            win.run(Vec::new());
            win.app
                .destination_modal_mut()
                .is_some_and(|modal| !modal.is_listing() && !modal.entries().is_empty())
        });
        win.settle();
        if uri == "s3://bucket/daily/daily/" {
            win.click_text("daily/");
        }
    }
    win.click_text("old.parquet");
    let modal = win.app.destination_modal_mut().expect("the modal");
    assert_eq!(
        modal.destination(None).map(|chosen| chosen.path).as_deref(),
        Ok("s3://bucket/daily/old.parquet")
    );
}
