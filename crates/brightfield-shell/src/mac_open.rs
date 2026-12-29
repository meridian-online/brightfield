//! The Mac's open events, onto the window's open queue.
//!
//! A file double-clicked in Finder, chosen under Open With or dropped on the Dock icon reaches an
//! app as an open-documents Apple Event, and a `brightfield://` link as a get-URL one. winit does
//! not forward either from the application delegate it installs, so this module registers its own
//! handlers with `NSAppleEventManager`. Each file the event names is pushed as
//! [`OpenRequest::Path`] and each link as [`OpenRequest::Link`], and the window opens them on its
//! next frame.
//!
//! [`install`] runs before the event loop starts, so the event a launch by double-click delivers
//! has a handler to land in. AppKit installs handlers of its own for the core events while the app
//! finishes launching, which would replace one registered earlier, so the handlers are registered
//! again when the app posts that it will finish launching and once more when it has: the
//! documents a launch opens are delivered between the two, and every later event after both.
//!
//! **Quitting comes here too.** The Dock's Quit, and a logout, reach an app as a quit Apple Event,
//! and the app menu's Quit item, on Cmd+Q, calls `terminate:` on the application, which ends the
//! process without the window's close request: neither would ask the close question over a
//! draft. The quit event's handler is replaced with one that asks the window to quit on its queue
//! ([`OpenQueue::ask_quit`]), and so is the menu item's action once the menu exists
//! ([`route_menu_quit`]). The window then asks, and closes itself once answered, which ends the
//! app as closing its one window always has. The same call adds Preferences… on Cmd+,,
//! Downloaded Assets… below it, and Credentials… below that to the app menu, which ask the
//! window to open Preferences, Downloaded assets, or Credentials on its queue
//! ([`OpenQueue::ask_preferences`], [`OpenQueue::ask_downloaded_assets`],
//! [`OpenQueue::ask_credentials`]).
//!
//! **Becoming the default app comes here too**, since it is the crate's other Objective-C call:
//! [`ask_default_app`] asks the workspace to make the app the default for a content type, which
//! macOS confirms with the analyst itself ([`crate::default_app`] says when it is asked).
//! [`proc_translated`] also lives here so macOS's `sysctl.proc_translated` check stays inside
//! the crate's existing macOS platform FFI boundary, and so does [`reduce_motion_setting`], the
//! workspace's answer to whether System Settings asks for less motion.
//!
//! The Apple Event methods that take a four-character code are sent by selector rather than
//! through the `objc2-foundation` methods that declare them, which need a feature whose crate the
//! dependency graph does not otherwise hold. The workspace, bundle and content-type classes are
//! sent messages by selector for the same reason.

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, Sel};
use objc2::{class, define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSString};

use crate::default_app::NotMade;
use crate::open_queue::{OpenQueue, OpenRequest};

/// A four-character code, as the Apple Event Manager spells its classes, ids and types.
const fn code(c: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*c)
}

/// `kCoreEventClass`.
const CORE_EVENT_CLASS: u32 = code(b"aevt");
/// `kAEOpenDocuments`.
const OPEN_DOCUMENTS: u32 = code(b"odoc");
/// `kAEQuitApplication`.
const QUIT_APPLICATION: u32 = code(b"quit");
/// `kInternetEventClass` and `kAEGetURL`, which share their code.
const GET_URL: u32 = code(b"GURL");
/// `keyDirectObject`: the parameter an event's subject is in.
const DIRECT_OBJECT: u32 = code(b"----");
/// `typeAEList`.
const LIST: u32 = code(b"list");

/// The moment AppKit has finished launching, by which it has delivered the documents a launch
/// opens, named as AppKit posts it.
const DID_FINISH_LAUNCHING: &str = "NSApplicationDidFinishLaunchingNotification";

/// The two moments AppKit may have replaced the handlers by, named as AppKit posts them.
const LAUNCH_NOTIFICATIONS: [&str; 2] = [
    "NSApplicationWillFinishLaunchingNotification",
    DID_FINISH_LAUNCHING,
];

struct Ivars {
    queue: OpenQueue,
    wake: Box<dyn Fn() + Send + Sync>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `OpenHandler` does not implement Drop.
    #[unsafe(super(NSObject))]
    // Named for this app, so no other class of the same runtime name can make defining it fail.
    #[name = "BrightfieldOpenHandler"]
    #[ivars = Ivars]
    struct OpenHandler;

    impl OpenHandler {
        #[unsafe(method(handleOpenDocuments:withReplyEvent:))]
        fn handle_open_documents(
            &self,
            event: &NSAppleEventDescriptor,
            _reply: Option<&NSAppleEventDescriptor>,
        ) {
            // The files of one event are one gesture, such as several chosen together in Finder,
            // so they go onto the queue together.
            // What the Finder hands over the system grants, and in the managed edition it is kept.
            let paths = documents(event);
            crate::ask_grant::keep(&paths);
            if let Some(request) = OpenRequest::of_paths(paths) {
                self.ivars().queue.push(request);
            }
            (self.ivars().wake)();
        }

        #[unsafe(method(handleGetURL:withReplyEvent:))]
        fn handle_get_url(
            &self,
            event: &NSAppleEventDescriptor,
            _reply: Option<&NSAppleEventDescriptor>,
        ) {
            if let Some(link) = direct_object(event).and_then(|d| d.stringValue()) {
                self.ivars().queue.push(OpenRequest::Link(link.to_string()));
            }
            (self.ivars().wake)();
        }

        #[unsafe(method(handleQuit:withReplyEvent:))]
        fn handle_quit(
            &self,
            _event: &NSAppleEventDescriptor,
            _reply: Option<&NSAppleEventDescriptor>,
        ) {
            self.ivars().queue.ask_quit();
            (self.ivars().wake)();
        }

        #[unsafe(method(quitFromMenu:))]
        fn quit_from_menu(&self, _sender: Option<&AnyObject>) {
            self.ivars().queue.ask_quit();
            (self.ivars().wake)();
        }

        #[unsafe(method(preferencesFromMenu:))]
        fn preferences_from_menu(&self, _sender: Option<&AnyObject>) {
            self.ivars().queue.ask_preferences();
            (self.ivars().wake)();
        }

        #[unsafe(method(downloadedAssetsFromMenu:))]
        fn downloaded_assets_from_menu(&self, _sender: Option<&AnyObject>) {
            self.ivars().queue.ask_downloaded_assets();
            (self.ivars().wake)();
        }

        #[unsafe(method(credentialsFromMenu:))]
        fn credentials_from_menu(&self, _sender: Option<&AnyObject>) {
            self.ivars().queue.ask_credentials();
            (self.ivars().wake)();
        }

        #[unsafe(method(appFinishingLaunch:))]
        fn app_finishing_launch(&self, note: &NSNotification) {
            self.register();
            self.launch_moment(&note.name().to_string());
        }
    }
);

impl OpenHandler {
    fn new(queue: OpenQueue, wake: Box<dyn Fn() + Send + Sync>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Ivars { queue, wake });
        // SAFETY: NSObject's `init` is its designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// Mark the queue launched when `name` is AppKit's post that it has finished launching: the
    /// documents a launch opens are delivered before it, so from here the queue holds every one
    /// of them. The post before it, that it will finish, leaves the queue waiting.
    fn launch_moment(&self, name: &str) {
        if name == DID_FINISH_LAUNCHING {
            self.ivars().queue.mark_launched();
            (self.ivars().wake)();
        }
    }

    /// Make this object the handler for the open, link and quit events, replacing whichever was
    /// registered.
    fn register(&self) {
        let manager = NSAppleEventManager::sharedAppleEventManager();
        let handlers: [(Sel, u32, u32); 3] = [
            (
                sel!(handleOpenDocuments:withReplyEvent:),
                CORE_EVENT_CLASS,
                OPEN_DOCUMENTS,
            ),
            (sel!(handleGetURL:withReplyEvent:), GET_URL, GET_URL),
            (
                sel!(handleQuit:withReplyEvent:),
                CORE_EVENT_CLASS,
                QUIT_APPLICATION,
            ),
        ];
        for (selector, class, id) in handlers {
            // SAFETY: `self` responds to `selector`, which takes the event and its reply as the
            // manager calls it, and the manager does not retain the handler: `install` keeps it
            // alive for the life of the process.
            let () = unsafe {
                msg_send![
                    &*manager,
                    setEventHandler: self,
                    andSelector: selector,
                    forEventClass: class,
                    andEventID: id
                ]
            };
        }
    }
}

/// The event's direct object, the parameter its subject is in.
fn direct_object(event: &NSAppleEventDescriptor) -> Option<Retained<NSAppleEventDescriptor>> {
    // SAFETY: `paramDescriptorForKeyword:` takes an `AEKeyword`, a four-character code.
    unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] }
}

/// The files an open-documents event names: its direct object, a list of file descriptors, or
/// one on its own. An entry that is not a file is skipped.
fn documents(event: &NSAppleEventDescriptor) -> Vec<std::path::PathBuf> {
    let Some(direct) = direct_object(event) else {
        return Vec::new();
    };
    // SAFETY: `descriptorType` returns a `DescType`, a four-character code.
    let kind: u32 = unsafe { msg_send![&*direct, descriptorType] };
    let items: Vec<Retained<NSAppleEventDescriptor>> = if kind == LIST {
        // A list descriptor counts its items from one.
        (1..=direct.numberOfItems())
            .filter_map(|i| direct.descriptorAtIndex(i))
            .collect()
    } else {
        vec![direct]
    };
    items
        .iter()
        // `fileURLValue` coerces an alias or bookmark to a file URL where it can.
        .filter_map(|item| item.fileURLValue())
        .filter_map(|url| url.to_file_path())
        .collect()
}

/// Listen for the Mac's open events for the rest of the process, pushing each onto `queue` and
/// then calling `wake` so a frame runs. It runs on the main thread, which `_main` proves, before
/// the event loop starts.
pub fn install(_main: MainThreadMarker, queue: OpenQueue, wake: impl Fn() + Send + Sync + 'static) {
    register_for_life(queue, wake);
}

/// [`install`] without the proof of the main thread, which a test thread cannot give. The handlers
/// are the process's, so a later call replaces an earlier one's.
fn register_for_life(queue: OpenQueue, wake: impl Fn() + Send + Sync + 'static) {
    let handler = OpenHandler::new(queue, Box::new(wake));
    handler.register();
    let center = objc2_foundation::NSNotificationCenter::defaultCenter();
    for name in LAUNCH_NOTIFICATIONS {
        let name = NSString::from_str(name);
        // SAFETY: `appFinishingLaunch:` takes the notification, and the handler outlives the
        // centre's reference to it because it is never released.
        unsafe {
            center.addObserver_selector_name_object(
                &handler,
                sel!(appFinishingLaunch:),
                Some(&name),
                None,
            );
        }
    }
    // Neither the event manager nor the notification centre keeps the handler alive, and both
    // call it for as long as the process runs.
    std::mem::forget(handler);
}

/// The macOS application menu's title, and the app name shown in its About, Hide and Quit items.
pub const APP_MENU_TITLE: &str = "Brightfield";

/// **Normalise the macOS application menu's title and standard items** inside `main_menu`:
/// keep the top-left application menu titled [`APP_MENU_TITLE`] (`Brightfield`) and capitalise
/// `About Brightfield`, `Hide Brightfield` and `Quit Brightfield` in place of the lowercase
/// executable name winit reads from `NSProcessInfo.processName`.
///
/// # Safety
///
/// `main_menu` must be an `NSMenu` whose items and submenus are `NSMenuItem` / `NSMenu` objects.
unsafe fn normalize_app_menu(main_menu: &AnyObject) {
    // SAFETY: `numberOfItems`, `itemAtIndex:`, `submenu`, `action` and `setTitle:` are NSMenu's
    // and NSMenuItem's, called with the types AppKit declares.
    unsafe {
        let count: isize = msg_send![main_menu, numberOfItems];
        if count <= 0 {
            return;
        }
        let app_item: Option<Retained<AnyObject>> = msg_send![main_menu, itemAtIndex: 0_isize];
        let Some(app_item) = app_item else {
            return;
        };
        let app_title = NSString::from_str(APP_MENU_TITLE);
        let () = msg_send![&*app_item, setTitle: &*app_title];
        let app_menu: Option<Retained<AnyObject>> = msg_send![&*app_item, submenu];
        let Some(app_menu) = app_menu else {
            return;
        };
        let () = msg_send![&*app_menu, setTitle: &*app_title];
        let entries: isize = msg_send![&*app_menu, numberOfItems];
        for j in 0..entries {
            let entry: Option<Retained<AnyObject>> = msg_send![&*app_menu, itemAtIndex: j];
            let Some(entry) = entry else {
                continue;
            };
            let action: Option<Sel> = msg_send![&*entry, action];
            let replacement = if action == Some(sel!(orderFrontStandardAboutPanel:)) {
                Some("About Brightfield")
            } else if action == Some(sel!(hide:)) {
                Some("Hide Brightfield")
            } else if action == Some(sel!(terminate:)) || action == Some(sel!(quitFromMenu:)) {
                Some("Quit Brightfield")
            } else {
                None
            };
            if let Some(words) = replacement {
                let title = NSString::from_str(words);
                let () = msg_send![&*entry, setTitle: &*title];
            }
        }
    }
}

/// **Have the app menu's Quit ask the window to quit on `queue`** rather than end the process, so
/// Cmd+Q asks the close question over a draft. Call it on the main thread, which `_main` proves,
/// once the event loop has made the menu: the first frame is late enough. Answers whether a Quit
/// item was found and routed; a menu without one is left as it is.
///
/// The item is the one whose action is `terminate:`, in any of the main menu's submenus, which is
/// where winit's default menu puts it. That submenu is the app menu: its title is normalised to
/// [`APP_MENU_TITLE`] with capitalised `About Brightfield`, `Hide Brightfield` and
/// `Quit Brightfield`, and Preferences… on Cmd+,, Downloaded Assets… and Credentials… are added
/// after About unless already present.
pub fn route_menu_quit(
    _main: MainThreadMarker,
    queue: OpenQueue,
    wake: impl Fn() + Send + Sync + 'static,
) -> bool {
    // SAFETY: `sharedApplication` and `mainMenu` are NSApplication's, called on the main thread.
    let menu: Option<Retained<AnyObject>> = unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![class!(NSApplication), sharedApplication];
        match &app {
            Some(app) => msg_send![&**app, mainMenu],
            None => None,
        }
    };
    let Some(menu) = menu else {
        return false;
    };
    // SAFETY: `menu` is `NSApplication.mainMenu`, a valid `NSMenu` on the main thread.
    unsafe { route_app_menu_in(&menu, queue, wake) }
}

/// Route Quit and normalise the application menu inside `menu`. Split from [`route_menu_quit`] so
/// tests can verify real `NSMenu` title and item normalisation without relying on `NSApplication`'s
/// process-global menu bar.
///
/// # Safety
///
/// `menu` must be an `NSMenu` whose items and submenus are `NSMenuItem` / `NSMenu` objects.
unsafe fn route_app_menu_in(
    menu: &AnyObject,
    queue: OpenQueue,
    wake: impl Fn() + Send + Sync + 'static,
) -> bool {
    // SAFETY: `numberOfItems`, `itemAtIndex:`, `submenu` and `action` are NSMenu's and
    // NSMenuItem's, called with the types they declare; each object returned is retained for as
    // long as it is used here.
    let quit_item = unsafe {
        let items: isize = msg_send![menu, numberOfItems];
        let mut found: Option<(Retained<AnyObject>, Retained<AnyObject>)> = None;
        'menus: for i in 0..items {
            let item: Option<Retained<AnyObject>> = msg_send![menu, itemAtIndex: i];
            let sub: Option<Retained<AnyObject>> = match &item {
                Some(item) => msg_send![&**item, submenu],
                None => None,
            };
            let Some(sub) = sub else {
                continue;
            };
            let entries: isize = msg_send![&*sub, numberOfItems];
            for j in 0..entries {
                let entry: Option<Retained<AnyObject>> = msg_send![&*sub, itemAtIndex: j];
                let Some(entry) = entry else {
                    continue;
                };
                let action: Option<Sel> = msg_send![&*entry, action];
                if action == Some(sel!(terminate:)) {
                    found = Some((entry, sub.clone()));
                    break 'menus;
                }
            }
        }
        found
    };
    let Some((item, app_menu)) = quit_item else {
        return false;
    };
    let handler = OpenHandler::new(queue, Box::new(wake));
    // SAFETY: `numberOfItems`, `itemAtIndex:`, `action`, `separatorItem`, `insertItem:atIndex:`,
    // and NSMenuItem's `new`, `setTitle:`, `setAction:`, `setKeyEquivalent:` and `setTarget:` are
    // AppKit's, called with the types they declare; the menu retains what is inserted, and the
    // handler is kept for the life of the process below.
    unsafe {
        let entries: isize = msg_send![&*app_menu, numberOfItems];
        let mut prefs_index: Option<isize> = None;
        let mut assets_index: Option<isize> = None;
        let mut credentials_present = false;
        for j in 0..entries {
            let entry: Option<Retained<AnyObject>> = msg_send![&*app_menu, itemAtIndex: j];
            if let Some(entry) = entry {
                let action: Option<Sel> = msg_send![&*entry, action];
                if action == Some(sel!(preferencesFromMenu:)) {
                    prefs_index = Some(j);
                }
                if action == Some(sel!(downloadedAssetsFromMenu:)) {
                    assets_index = Some(j);
                }
                credentials_present |= action == Some(sel!(credentialsFromMenu:));
            }
        }
        if prefs_index.is_none() {
            let title = NSString::from_str("Preferences\u{2026}");
            let key = NSString::from_str(",");
            let preferences: Option<Retained<AnyObject>> = msg_send![class!(NSMenuItem), new];
            if let Some(preferences) = preferences {
                let () = msg_send![&*preferences, setTitle: &*title];
                let () = msg_send![&*preferences, setAction: sel!(preferencesFromMenu:)];
                let () = msg_send![&*preferences, setKeyEquivalent: &*key];
                let () = msg_send![&*preferences, setTarget: &*handler];
                let at = entries.min(1);
                let () = msg_send![&*app_menu, insertItem: &*preferences, atIndex: at];
                let separator: Option<Retained<AnyObject>> =
                    msg_send![class!(NSMenuItem), separatorItem];
                if let Some(separator) = separator {
                    let () = msg_send![&*app_menu, insertItem: &*separator, atIndex: at];
                    prefs_index = Some(at + 1);
                    if let Some(ref mut idx) = assets_index {
                        if *idx >= at {
                            *idx += 2;
                        }
                    }
                } else {
                    prefs_index = Some(at);
                    if let Some(ref mut idx) = assets_index {
                        if *idx >= at {
                            *idx += 1;
                        }
                    }
                }
            }
        }
        if assets_index.is_none() {
            let title = NSString::from_str("Downloaded Assets\u{2026}");
            let key = NSString::from_str("");
            let downloaded_assets: Option<Retained<AnyObject>> = msg_send![class!(NSMenuItem), new];
            if let Some(downloaded_assets) = downloaded_assets {
                let () = msg_send![&*downloaded_assets, setTitle: &*title];
                let () = msg_send![&*downloaded_assets, setAction: sel!(downloadedAssetsFromMenu:)];
                let () = msg_send![&*downloaded_assets, setKeyEquivalent: &*key];
                let () = msg_send![&*downloaded_assets, setTarget: &*handler];
                let count: isize = msg_send![&*app_menu, numberOfItems];
                let at = prefs_index.map_or(count.min(1), |idx| (idx + 1).min(count));
                let () = msg_send![&*app_menu, insertItem: &*downloaded_assets, atIndex: at];
                assets_index = Some(at);
            }
        }
        if !credentials_present {
            let title = NSString::from_str("Credentials\u{2026}");
            let key = NSString::from_str("");
            let credentials: Option<Retained<AnyObject>> = msg_send![class!(NSMenuItem), new];
            if let Some(credentials) = credentials {
                let () = msg_send![&*credentials, setTitle: &*title];
                let () = msg_send![&*credentials, setAction: sel!(credentialsFromMenu:)];
                let () = msg_send![&*credentials, setKeyEquivalent: &*key];
                let () = msg_send![&*credentials, setTarget: &*handler];
                let count: isize = msg_send![&*app_menu, numberOfItems];
                let after = assets_index.or(prefs_index);
                let at = after.map_or(count.min(1), |idx| (idx + 1).min(count));
                let () = msg_send![&*app_menu, insertItem: &*credentials, atIndex: at];
            }
        }
    }
    // SAFETY: `setTarget:` and `setAction:` are NSMenuItem's; the handler responds to
    // `quitFromMenu:`, which takes the sender, and the menu item does not retain its target, so
    // the handler is kept for the life of the process below.
    unsafe {
        let () = msg_send![&*item, setTarget: &*handler];
        let () = msg_send![&*item, setAction: sel!(quitFromMenu:)];
        normalize_app_menu(menu);
    }
    std::mem::forget(handler);
    true
}

/// Whether an open panel [`begin_open_panel`] raised is still up, so a second Cmd+O while it is
/// does not raise another over it.
static PANEL_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `NSModalResponseOK`, the answer an open panel gives when the analyst chose Open.
const MODAL_RESPONSE_OK: isize = 1;

/// **Raise the Mac's open panel, choosing files and folders in the one panel, and return at
/// once.** The panel is attached to the key window as a sheet when there is one, and runs on its
/// own otherwise; either way AppKit runs it from the event loop the window's frames run in, so
/// the window goes on drawing behind it and nothing beachballs. When the analyst chooses Open,
/// `answer` is called on the main thread with the chosen paths; a cancel calls nothing.
///
/// Files are offered only with one of `extensions`, and every folder can be chosen. Answers
/// whether a panel was raised: `false` when one is already up, or off the main thread.
pub fn begin_open_panel(
    message: &str,
    extensions: &[&str],
    answer: impl Fn(Vec<std::path::PathBuf>) + 'static,
) -> bool {
    use std::sync::atomic::Ordering;
    if MainThreadMarker::new().is_none() || PANEL_UP.swap(true, Ordering::SeqCst) {
        return false;
    }
    // SAFETY: each message below is NSOpenPanel's, NSSavePanel's, NSMutableArray's or
    // NSApplication's, sent on the main thread (checked above) with the argument types AppKit
    // declares: `BOOL` setters, an `NSString`, an array of strings, an `NSWindow` and a block
    // taking an `NSModalResponse`.
    unsafe {
        let panel: Option<Retained<AnyObject>> = msg_send![class!(NSOpenPanel), openPanel];
        let Some(panel) = panel else {
            PANEL_UP.store(false, Ordering::SeqCst);
            return false;
        };
        let () = msg_send![&*panel, setCanChooseFiles: true];
        let () = msg_send![&*panel, setCanChooseDirectories: true];
        let () = msg_send![&*panel, setAllowsMultipleSelection: true];
        let () = msg_send![&*panel, setResolvesAliases: true];
        let message = NSString::from_str(message);
        let () = msg_send![&*panel, setMessage: &*message];
        let types: Retained<AnyObject> = msg_send![class!(NSMutableArray), array];
        for ext in extensions {
            let ext = NSString::from_str(ext);
            let () = msg_send![&*types, addObject: &*ext];
        }
        // Deprecated in favour of content types, which need a framework the graph does not
        // hold; it still filters, and leaves folders choosable.
        let () = msg_send![&*panel, setAllowedFileTypes: &*types];

        let chosen = panel.clone();
        let done = block2::RcBlock::new(move |response: isize| {
            PANEL_UP.store(false, Ordering::SeqCst);
            if response != MODAL_RESPONSE_OK {
                return;
            }
            let paths = panel_paths(&chosen);
            if !paths.is_empty() {
                // What the panel chose the system grants, and in the managed edition it is kept.
                crate::ask_grant::keep(&paths);
                answer(paths);
            }
        });
        present(&panel, &done);
    }
    true
}

/// Find the host `NSWindow` to attach a modal sheet to: the key window when it can be a main
/// window, else the main window, else the first visible main-capable window in AppKit's ordered
/// window list or window list (so a sheet raised before activation completes still attaches to the
/// app window instead of floating modelessly).
///
/// # Safety
///
/// Must be called on the main thread.
unsafe fn host_window() -> Option<Retained<AnyObject>> {
    // SAFETY: `sharedApplication`, `keyWindow`, `mainWindow`, `orderedWindows`, `windows`,
    // `canBecomeMainWindow`, `isVisible`, `count` and `objectAtIndex:` are AppKit/Foundation
    // selectors called on the main thread with the types they declare.
    unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![class!(NSApplication), sharedApplication];
        let app = app?;
        let key: Option<Retained<AnyObject>> = msg_send![&*app, keyWindow];
        if let Some(key) = key {
            let can_main: bool = msg_send![&*key, canBecomeMainWindow];
            if can_main {
                return Some(key);
            }
        }
        let main: Option<Retained<AnyObject>> = msg_send![&*app, mainWindow];
        if let Some(main) = main {
            return Some(main);
        }
        let ordered: Option<Retained<AnyObject>> = msg_send![&*app, orderedWindows];
        let all: Option<Retained<AnyObject>> = msg_send![&*app, windows];
        for list in [ordered, all].into_iter().flatten() {
            let count: usize = msg_send![&*list, count];
            for i in 0..count {
                let win: Option<Retained<AnyObject>> = msg_send![&*list, objectAtIndex: i];
                let Some(win) = win else {
                    continue;
                };
                let visible: bool = msg_send![&*win, isVisible];
                let can_main: bool = msg_send![&*win, canBecomeMainWindow];
                if visible && can_main {
                    return Some(win);
                }
            }
        }
        None
    }
}

/// Whether `window` already has an attached AppKit sheet.
///
/// # Safety
///
/// Must be called on the main thread with `window` an `NSWindow`.
unsafe fn has_attached_sheet(window: &AnyObject) -> bool {
    // SAFETY: `attachedSheet` is NSWindow's, returning `NSWindow *` or nil.
    let sheet: Option<Retained<AnyObject>> = unsafe { msg_send![window, attachedSheet] };
    sheet.is_some()
}

/// Show `panel`, an open or save panel, without a modal loop: as a sheet on the host window when
/// one is available, else on its own for standalone open panels. `done` is called with its
/// response once it is answered.
///
/// # Safety
///
/// Called on the main thread, with `panel` an `NSSavePanel` or a subclass of it.
unsafe fn present(panel: &AnyObject, done: &block2::Block<dyn Fn(isize)>) {
    // SAFETY: `host_window` and NSSavePanel's two begin methods are called on the main thread with
    // the argument types AppKit declares.
    unsafe {
        if let Some(window) = host_window() {
            if !has_attached_sheet(&window) {
                let () = msg_send![
                    panel,
                    beginSheetModalForWindow: &*window,
                    completionHandler: done
                ];
                return;
            }
        }
        let () = msg_send![panel, beginWithCompletionHandler: done];
    }
}

/// What [`begin_panel`] asks for.
#[derive(Debug, Clone, Copy)]
pub enum Panel<'a> {
    /// An open panel that chooses one folder, opened on `on`, which offers New Folder when
    /// `create` is set.
    Folder {
        on: &'a std::path::Path,
        create: bool,
    },
    /// A save panel opened on `on` with `name` filled in, which offers New Folder.
    Save {
        on: &'a std::path::Path,
        name: &'a str,
    },
}

/// Why [`begin_panel`] raised no panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotRaised {
    /// This is not the main thread, where AppKit's panels belong.
    OffMainThread,
    /// Another of this module's panels (or an attached sheet on the host window) is up.
    PanelUp,
    /// No host `NSWindow` is ready yet to attach a window-modal sheet to; callers retry on a later
    /// frame instead of falling back to a modeless floating panel.
    NoWindow,
}

/// **Raise a window-modal folder or save sheet showing `message`, and return at once**, as
/// [`begin_open_panel`] does: AppKit runs it from the event loop the window's frames run in, with
/// no modal loop inside the frame that asked. `answer` is called on the main thread with the path
/// chosen, or `None` for a cancel.
///
/// Unlike [`begin_open_panel`], this does not fall back to a modeless
/// `beginWithCompletionHandler:` panel: if no host window is ready yet it returns
/// [`NotRaised::NoWindow`] so the caller retries once the window is mapped, keeping the sheet
/// strictly window-modal.
///
/// A modal loop run from inside a frame is the one thing this avoids: while a drag that dropped
/// files is still being tracked, AppKit runs winit's queued events inside that loop, and winit,
/// already inside the frame, panics where the panic cannot unwind and aborts the app.
///
/// # Errors
///
/// [`NotRaised`] when no panel was raised; `answer` is then never called.
pub fn begin_panel(
    message: &str,
    panel: Panel<'_>,
    answer: impl Fn(Option<std::path::PathBuf>) + 'static,
) -> Result<(), NotRaised> {
    use std::sync::atomic::Ordering;
    if MainThreadMarker::new().is_none() {
        return Err(NotRaised::OffMainThread);
    }
    if PANEL_UP.swap(true, Ordering::SeqCst) {
        return Err(NotRaised::PanelUp);
    }
    // SAFETY: each message below is NSOpenPanel's, NSSavePanel's, NSWindow's or NSURL's, sent on
    // the main thread (checked above) with the argument types AppKit declares: `BOOL` setters, an
    // `NSString`, an `NSURL`, an `NSWindow` and a block taking an `NSModalResponse`.
    unsafe {
        let Some(window) = host_window() else {
            PANEL_UP.store(false, Ordering::SeqCst);
            return Err(NotRaised::NoWindow);
        };
        if has_attached_sheet(&window) {
            PANEL_UP.store(false, Ordering::SeqCst);
            return Err(NotRaised::PanelUp);
        }
        let (made, on): (Option<Retained<AnyObject>>, &std::path::Path) = match panel {
            Panel::Folder { on, .. } => (msg_send![class!(NSOpenPanel), openPanel], on),
            Panel::Save { on, .. } => (msg_send![class!(NSSavePanel), savePanel], on),
        };
        let Some(made) = made else {
            PANEL_UP.store(false, Ordering::SeqCst);
            return Err(NotRaised::PanelUp);
        };
        let save = match panel {
            Panel::Folder { create, .. } => {
                let () = msg_send![&*made, setCanChooseFiles: false];
                let () = msg_send![&*made, setCanChooseDirectories: true];
                let () = msg_send![&*made, setAllowsMultipleSelection: false];
                let () = msg_send![&*made, setCanCreateDirectories: create];
                false
            }
            Panel::Save { name, .. } => {
                let name = NSString::from_str(name);
                let () = msg_send![&*made, setNameFieldStringValue: &*name];
                let () = msg_send![&*made, setCanCreateDirectories: true];
                true
            }
        };
        let message = NSString::from_str(message);
        let () = msg_send![&*made, setMessage: &*message];
        let dir = objc2_foundation::NSURL::fileURLWithPath_isDirectory(
            &NSString::from_str(&on.to_string_lossy()),
            true,
        );
        let () = msg_send![&*made, setDirectoryURL: &*dir];

        let chosen = made.clone();
        let done = block2::RcBlock::new(move |response: isize| {
            PANEL_UP.store(false, Ordering::SeqCst);
            if response != MODAL_RESPONSE_OK {
                answer(None);
                return;
            }
            let path = if save {
                let url: Option<Retained<objc2_foundation::NSURL>> = msg_send![&*chosen, URL];
                url.and_then(|u| u.to_file_path())
            } else {
                panel_paths(&chosen).into_iter().next()
            };
            answer(path);
        });
        let () = msg_send![
            &*made,
            beginSheetModalForWindow: &*window,
            completionHandler: &*done
        ];
    }
    Ok(())
}

/// The file paths an open panel's chosen URLs name, in the order it lists them.
fn panel_paths(panel: &AnyObject) -> Vec<std::path::PathBuf> {
    // SAFETY: `URLs` is NSOpenPanel's, an array of `NSURL`; `count` and `objectAtIndex:` are
    // NSArray's, the index below the count.
    unsafe {
        let urls: Option<Retained<AnyObject>> = msg_send![panel, URLs];
        let Some(urls) = urls else {
            return Vec::new();
        };
        let count: usize = msg_send![&*urls, count];
        (0..count)
            .filter_map(|i| {
                let url: Option<Retained<objc2_foundation::NSURL>> =
                    msg_send![&*urls, objectAtIndex: i];
                url.and_then(|u| u.to_file_path())
            })
            .collect()
    }
}

// The content-type class the default-app call takes, `UTType`, is in this framework. AppKit loads
// it on the systems that have the call, and linking it says so rather than relying on that.
#[link(name = "UniformTypeIdentifiers", kind = "framework")]
extern "C" {}

/// The selector of the workspace's default-app call, which macOS 12 added.
fn set_default_selector() -> Sel {
    sel!(setDefaultApplicationAtURL:toOpenContentType:completionHandler:)
}

/// The app this process runs from and the shared workspace, when it can ask macOS to make the app
/// a default: it runs from an app bundle, and the system has the call.
fn default_app_parts() -> Result<(Retained<objc2_foundation::NSURL>, Retained<AnyObject>), String> {
    let not_the_app = || {
        "Brightfield is not running from its app, so macOS cannot make it the default. Open it \
         from Applications to do this."
            .to_owned()
    };
    let bundle = AnyClass::get(c"NSBundle").ok_or_else(not_the_app)?;
    // SAFETY: `mainBundle` is NSBundle's, returning the bundle or nil, and `bundleURL` is
    // NSBundle's, returning a file URL.
    let app: Option<Retained<objc2_foundation::NSURL>> = unsafe {
        let main: Option<Retained<AnyObject>> = msg_send![bundle, mainBundle];
        match main {
            Some(main) => msg_send![&*main, bundleURL],
            None => None,
        }
    };
    let app = app
        .filter(|url| {
            url.to_file_path()
                .is_some_and(|path| path.extension().is_some_and(|ext| ext == "app"))
        })
        .ok_or_else(not_the_app)?;
    let too_old = || "Making Brightfield the default app needs macOS 12 or later.".to_owned();
    let workspace = AnyClass::get(c"NSWorkspace").ok_or_else(too_old)?;
    // SAFETY: `sharedWorkspace` is NSWorkspace's, and `respondsToSelector:` NSObject's, taking a
    // selector and returning a BOOL.
    let workspace: Retained<AnyObject> = unsafe {
        let shared: Option<Retained<AnyObject>> = msg_send![workspace, sharedWorkspace];
        let shared = shared.ok_or_else(too_old)?;
        let can: bool = msg_send![&*shared, respondsToSelector: set_default_selector()];
        if !can || AnyClass::get(c"UTType").is_none() {
            return Err(too_old());
        }
        shared
    };
    Ok((app, workspace))
}

/// Whether this process can ask macOS to make it the default app for a content type: it runs from
/// an app bundle, on macOS 12 or later. `Err` says why not, in a sentence.
///
/// # Errors
///
/// Why it cannot ask.
pub fn default_app_available() -> Result<(), String> {
    default_app_parts().map(|_| ())
}

/// **Ask macOS to make this app the default for each of `types`**, a content type each, in turn:
/// each is asked once macOS has answered for the one before, so the system's confirmations come one
/// at a time. `answered` is called with each type's index in `types` and macOS's answer, `Ok` when
/// the app is now the default for it, else macOS's reason. It is called off the main thread, from
/// the workspace's completion handler.
///
/// # Errors
///
/// Why this process cannot ask, as [`default_app_available`] says it; nothing is asked then.
pub fn ask_default_app(
    types: &'static [&'static str],
    answered: impl Fn(usize, Result<(), NotMade>) + Send + Sync + 'static,
) -> Result<(), String> {
    let (app, workspace) = default_app_parts()?;
    ask_default_from(app, workspace, types, 0, std::sync::Arc::new(answered));
    Ok(())
}

/// Ask for the content type at `at` in `types`, and from its answer the next.
fn ask_default_from(
    app: Retained<objc2_foundation::NSURL>,
    workspace: Retained<AnyObject>,
    types: &'static [&'static str],
    at: usize,
    answered: std::sync::Arc<dyn Fn(usize, Result<(), NotMade>) + Send + Sync>,
) {
    let Some(identifier) = types.get(at) else {
        return;
    };
    let class = AnyClass::get(c"UTType");
    let identifier = NSString::from_str(identifier);
    // SAFETY: `typeWithIdentifier:` is UTType's, taking a string and returning the type or nil.
    let content_type: Option<Retained<AnyObject>> = match class {
        Some(class) => unsafe { msg_send![class, typeWithIdentifier: &*identifier] },
        None => None,
    };
    let Some(content_type) = content_type else {
        answered(
            at,
            Err(NotMade::Failed(format!(
                "macOS does not know the type {identifier}."
            ))),
        );
        ask_default_from(app, workspace, types, at + 1, answered);
        return;
    };
    let (next_app, next_workspace) = (app.clone(), workspace.clone());
    let done = block2::RcBlock::new(move |error: *mut AnyObject| {
        // SAFETY: the completion handler is given an NSError, or nil when the change was made.
        let answer = match unsafe { error.as_ref() } {
            None => Ok(()),
            Some(error) => Err(not_made(error)),
        };
        answered(at, answer);
        ask_default_from(
            next_app.clone(),
            next_workspace.clone(),
            types,
            at + 1,
            answered.clone(),
        );
    });
    // SAFETY: the call is NSWorkspace's, checked present by `default_app_parts`, taking the app's
    // file URL, a UTType and a block taking an NSError or nil; the workspace copies the block.
    unsafe {
        let () = msg_send![
            &*workspace,
            setDefaultApplicationAtURL: &*app,
            toOpenContentType: &*content_type,
            completionHandler: &*done
        ];
    }
}

/// Why the default-app call answered with `error`. A confirmation answered Keep comes back as a
/// Cocoa error saying the file couldn't be opened, and only the error beneath it says it was
/// cancelled, so each error in the chain is read. Anything else is told by its whole chain.
fn not_made(error: &AnyObject) -> NotMade {
    /// `userCanceledErr`, in the OSStatus domain.
    const OS_CANCELLED: isize = -128;
    /// `NSUserCancelledError`, in the Cocoa domain.
    const COCOA_CANCELLED: isize = 3072;
    /// Deeper than any chain macOS gives, so a chain that loops ends.
    const DEEPEST: usize = 8;

    let underlying_key = NSString::from_str("NSUnderlyingError");
    let mut told = Vec::new();
    // SAFETY: `error` is a live object, which retaining keeps so.
    let mut next = unsafe { Retained::retain(std::ptr::from_ref(error).cast_mut()) };
    while let Some(error) = next.take().filter(|_| told.len() < DEEPEST) {
        // SAFETY: `domain` and `localizedDescription` are NSError's, returning strings, `code`
        // its integer, and `userInfo` its dictionary, whose value under `NSUnderlyingError` is an
        // NSError where there is one.
        let (domain, code, text, underlying) = unsafe {
            let domain: Option<Retained<NSString>> = msg_send![&*error, domain];
            let code: isize = msg_send![&*error, code];
            let text: Option<Retained<NSString>> = msg_send![&*error, localizedDescription];
            let info: Option<Retained<AnyObject>> = msg_send![&*error, userInfo];
            let underlying: Option<Retained<AnyObject>> =
                info.and_then(|info| msg_send![&*info, objectForKey: &*underlying_key]);
            (domain, code, text, underlying)
        };
        let domain = domain.map_or_else(String::new, |d| d.to_string());
        if matches!(
            (domain.as_str(), code),
            ("NSOSStatusErrorDomain", OS_CANCELLED) | ("NSCocoaErrorDomain", COCOA_CANCELLED)
        ) {
            return NotMade::Kept;
        }
        let text = text.map_or_else(String::new, |t| t.to_string());
        told.push(format!("{domain} {code}: {text}"));
        next = underlying;
    }
    NotMade::Failed(told.join(", from "))
}

/// Whether this process is running under Rosetta translation on Apple Silicon.
///
/// Queries macOS's `sysctl.proc_translated` via `sysctlbyname`: `1` means translated under
/// Rosetta, `0` means native, and a non-zero return code (such as `ENOENT` on a real Intel Mac
/// without Rosetta) means not translated.
#[must_use]
pub fn proc_translated() -> bool {
    use std::ffi::{c_char, c_int, c_void};

    unsafe extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *const c_void,
            newlen: usize,
        ) -> c_int;
    }

    let mut translated: c_int = 0;
    let mut size = std::mem::size_of::<c_int>();
    // SAFETY: `c"sysctl.proc_translated"` is a static NUL-terminated string, `translated` is a
    // valid writable `c_int` of byte size `size`, and `newp` is null with `newlen` 0 (read-only).
    let rc = unsafe {
        sysctlbyname(
            c"sysctl.proc_translated".as_ptr(),
            (&raw mut translated).cast::<c_void>(),
            &raw mut size,
            std::ptr::null(),
            0,
        )
    };
    rc == 0 && size == std::mem::size_of::<c_int>() && translated == 1
}

/// System Settings' Reduce motion, as the shared workspace reports it, or `None` in a process
/// that has no workspace to ask, such as one that has not loaded AppKit.
///
/// It lives here so the message stays inside the crate's macOS platform FFI boundary;
/// [`crate::appearance::reduce_motion`] is what the window asks, and it keeps the answer for a
/// second.
#[must_use]
pub fn reduce_motion_setting() -> Option<bool> {
    let class = AnyClass::get(c"NSWorkspace")?;
    // SAFETY: `sharedWorkspace` is NSWorkspace's class method, returning the shared workspace
    // or nil, and `accessibilityDisplayShouldReduceMotion` is its property, returning a BOOL.
    unsafe {
        let workspace: Option<Retained<AnyObject>> = msg_send![class, sharedWorkspace];
        let workspace = workspace?;
        let reduce: bool = msg_send![&*workspace, accessibilityDisplayShouldReduceMotion];
        Some(reduce)
    }
}

/// Set `key_name` to `true` in `NSUserDefaults`'s volatile `NSArgumentDomain`
/// (in memory, preserving existing argument-domain entries and leaving
/// on-disk preferences untouched). Called by [`crate::mac_prefs::ignore_saved_application_state`]
/// so AppKit skips `NSPersistentUIRestorer`'s crash-history modal alert.
pub(crate) fn ignore_saved_application_state(key_name: &str) {
    use objc2_foundation::{
        NSArgumentDomain, NSDictionary, NSMutableDictionary, NSNumber, NSUserDefaults,
    };

    let defaults = NSUserDefaults::standardUserDefaults();
    // SAFETY: `NSArgumentDomain` is an immutable Foundation constant string.
    let domain_name = unsafe { NSArgumentDomain };
    let existing = defaults.volatileDomainForName(domain_name);
    let updated = NSMutableDictionary::<NSString, AnyObject>::dictionaryWithDictionary(&existing);
    let key = NSString::from_str(key_name);
    let value = NSNumber::numberWithBool(true);
    let value_obj: &AnyObject = value.as_ref();
    updated.insert(&*key, value_obj);
    let dict: &NSDictionary<NSString, AnyObject> = updated.as_ref();
    // SAFETY: `dict` contains `NSString` keys and valid Objective-C property-list
    // values (`NSNumber` plus any existing `NSArgumentDomain` entries).
    unsafe {
        defaults.setVolatileDomain_forName(dict, domain_name);
    }
}

/// The handler `install` would register, kept by the caller, so a test can send it an event.
#[cfg(test)]
fn handler_for_test(
    queue: OpenQueue,
    wake: impl Fn() + Send + Sync + 'static,
) -> Retained<OpenHandler> {
    OpenHandler::new(queue, Box::new(wake))
}

/// An `AEDesc`, the record an `NSAppleEventDescriptor` wraps, as its encoding names it.
#[cfg(test)]
#[repr(C)]
struct AEDesc {
    descriptor_type: u32,
    data_handle: *mut std::ffi::c_void,
}

#[cfg(test)]
// SAFETY: the encoding is the one the runtime records for `AEDesc`: a `DescType` and an
// `AEDataStorage`, which is a pointer to a pointer to an opaque struct.
unsafe impl objc2::encode::RefEncode for AEDesc {
    const ENCODING_REF: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct(
            "AEDesc",
            &[
                objc2::encode::Encoding::UInt,
                objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Pointer(
                    &objc2::encode::Encoding::Struct("OpaqueAEDataStorageType", &[]),
                )),
            ],
        ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSURL;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// An Apple Event of `class` and `id` whose direct object is `direct`.
    fn event(
        class: u32,
        id: u32,
        direct: &NSAppleEventDescriptor,
    ) -> Retained<NSAppleEventDescriptor> {
        let target = NSAppleEventDescriptor::nullDescriptor();
        // SAFETY: the selector takes an event class and id, a target descriptor, a return id and a
        // transaction id, with the types given; -1 and 0 are `kAutoGenerateReturnID` and
        // `kAnyTransactionID`.
        let event: Retained<NSAppleEventDescriptor> = unsafe {
            msg_send![
                NSAppleEventDescriptor::class(),
                appleEventWithEventClass: class,
                eventID: id,
                targetDescriptor: &*target,
                returnID: -1i16,
                transactionID: 0i32
            ]
        };
        // SAFETY: `setParamDescriptor:forKeyword:` takes a descriptor and an `AEKeyword`.
        let () =
            unsafe { msg_send![&*event, setParamDescriptor: direct, forKeyword: DIRECT_OBJECT] };
        event
    }

    /// An open-documents event naming `paths`, as Finder sends one: a list of file URLs.
    fn open_documents(paths: &[PathBuf]) -> Retained<NSAppleEventDescriptor> {
        let list = NSAppleEventDescriptor::listDescriptor();
        for path in paths {
            let url = NSURL::from_file_path(path).expect("a file URL");
            // Index 0 appends.
            list.insertDescriptor_atIndex(&NSAppleEventDescriptor::descriptorWithFileURL(&url), 0);
        }
        event(CORE_EVENT_CLASS, OPEN_DOCUMENTS, &list)
    }

    fn counter() -> (Arc<AtomicUsize>, impl Fn() + Send + Sync + 'static) {
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        (woken, move || {
            w.fetch_add(1, Ordering::SeqCst);
        })
    }

    use objc2::ClassType as _;

    /// An NSError as macOS makes one, over the error beneath it when there is one.
    fn ns_error(domain: &str, code: isize, underlying: Option<&AnyObject>) -> Retained<AnyObject> {
        let domain = NSString::from_str(domain);
        let key = NSString::from_str("NSUnderlyingError");
        // SAFETY: `dictionaryWithObject:forKey:` takes two objects, the key one that copies, and
        // `errorWithDomain:code:userInfo:` a string, an integer and a dictionary or nil.
        unsafe {
            let info: Option<Retained<AnyObject>> = underlying.map(
                |error| msg_send![class!(NSDictionary), dictionaryWithObject: error, forKey: &*key],
            );
            msg_send![
                class!(NSError),
                errorWithDomain: &*domain,
                code: code,
                userInfo: info.as_deref()
            ]
        }
    }

    /// Keep on macOS's confirmation answers with Cocoa's 256, "The file couldn't be opened.", over
    /// the OSStatus that says it was cancelled.
    #[test]
    fn keeping_the_current_app_is_told_from_a_failure() {
        let cancelled = ns_error("NSOSStatusErrorDomain", -128, None);
        let kept = ns_error("NSCocoaErrorDomain", 256, Some(&cancelled));
        assert_eq!(not_made(&kept), NotMade::Kept);

        let refused = ns_error("NSOSStatusErrorDomain", -54, None);
        let failed = ns_error("NSCocoaErrorDomain", 256, Some(&refused));
        let NotMade::Failed(why) = not_made(&failed) else {
            panic!("a permission error is not a Keep");
        };
        assert!(why.contains("NSCocoaErrorDomain 256"), "{why}");
        assert!(why.contains("NSOSStatusErrorDomain -54"), "{why}");
    }

    #[test]
    fn an_open_documents_event_queues_its_files_together_and_wakes_the_window() {
        let queue = OpenQueue::default();
        let (woken, wake) = counter();
        let handler = handler_for_test(queue.clone(), wake);
        let paths = [
            PathBuf::from("/tmp/Données brutes/houses 2024.csv"),
            PathBuf::from("/tmp/shop"),
        ];
        // A space survives the trip through a file URL. An accent does too, in the decomposed form
        // a file URL's path takes, which the Mac's file systems read as the same name.
        let delivered = [
            PathBuf::from("/tmp/Donne\u{301}es brutes/houses 2024.csv"),
            PathBuf::from("/tmp/shop"),
        ];
        let event = open_documents(&paths);
        let reply = NSAppleEventDescriptor::nullDescriptor();
        let () =
            unsafe { msg_send![&*handler, handleOpenDocuments: &*event, withReplyEvent: &*reply] };
        assert_eq!(
            queue.drain(),
            vec![OpenRequest::Paths(delivered.to_vec())],
            "the files of one event are one request"
        );
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    /// AppKit's panels belong to the main thread, and a test's thread is not it: the ask is
    /// declined there rather than raising a panel AppKit would refuse, and it leaves no panel
    /// counted as up.
    #[test]
    fn the_open_panel_is_not_raised_off_the_main_thread() {
        assert!(!begin_open_panel("Open", &["csv"], |_| {}));
        assert!(!PANEL_UP.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn finishing_launching_marks_the_queue_launched() {
        let queue = OpenQueue::awaiting_launch();
        let (woken, wake) = counter();
        let handler = handler_for_test(queue.clone(), wake);

        handler.launch_moment(LAUNCH_NOTIFICATIONS[0]);
        assert!(
            !queue.has_launched(),
            "will-finish leaves the queue waiting"
        );

        handler.launch_moment(DID_FINISH_LAUNCHING);
        assert!(queue.has_launched(), "did-finish marks it launched");
        assert_eq!(woken.load(Ordering::SeqCst), 1, "and wakes the window");
    }

    #[test]
    fn a_get_url_event_queues_the_link() {
        let queue = OpenQueue::default();
        let (woken, wake) = counter();
        let handler = handler_for_test(queue.clone(), wake);
        let link = "brightfield://open?url=https://meridian.online/p.zip";
        let event = event(
            GET_URL,
            GET_URL,
            &NSAppleEventDescriptor::descriptorWithString(&NSString::from_str(link)),
        );
        let reply = NSAppleEventDescriptor::nullDescriptor();
        let () = unsafe { msg_send![&*handler, handleGetURL: &*event, withReplyEvent: &*reply] };
        assert_eq!(queue.drain(), vec![OpenRequest::Link(link.to_string())]);
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn downloaded_assets_menu_action_asks_the_window_to_open_downloaded_assets() {
        let queue = OpenQueue::default();
        let (woken, wake) = counter();
        let handler = handler_for_test(queue.clone(), wake);
        let no_sender: Option<&AnyObject> = None;
        let () = unsafe { msg_send![&*handler, downloadedAssetsFromMenu: no_sender] };
        assert!(
            queue.take_downloaded_assets(),
            "Downloaded Assets… reached the queue"
        );
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn credentials_menu_action_asks_the_window_to_open_credentials() {
        let queue = OpenQueue::default();
        let (woken, wake) = counter();
        let handler = handler_for_test(queue.clone(), wake);
        let no_sender: Option<&AnyObject> = None;
        let () = unsafe { msg_send![&*handler, credentialsFromMenu: no_sender] };
        assert!(queue.take_credentials(), "Credentials… reached the queue");
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_quit_event_asks_the_window_to_quit() {
        let queue = OpenQueue::default();
        let (woken, wake) = counter();
        let handler = handler_for_test(queue.clone(), wake);
        let event = event(
            CORE_EVENT_CLASS,
            QUIT_APPLICATION,
            &NSAppleEventDescriptor::nullDescriptor(),
        );
        let reply = NSAppleEventDescriptor::nullDescriptor();
        let () = unsafe { msg_send![&*handler, handleQuit: &*event, withReplyEvent: &*reply] };
        assert!(queue.take_quit(), "the quit reached the queue");
        assert!(queue.drain().is_empty(), "a quit opens nothing");
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    /// The installed handlers are the ones the event manager calls: an event dispatched through
    /// it lands on the queue `install` was given. This is the manager's own routing, short of
    /// Launch Services sending the event from Finder. The handlers it registers are the whole
    /// process's, so this is the one test that registers any; the others send their events to a
    /// handler of their own.
    #[test]
    fn the_event_manager_routes_open_events_to_the_installed_queue() {
        let queue = OpenQueue::default();
        let (woken, wake) = counter();
        register_for_life(queue.clone(), wake);
        let manager = NSAppleEventManager::sharedAppleEventManager();
        let path = PathBuf::from("/tmp/dispatched.csv");
        let link = "brightfield://open?url=https://meridian.online/q.zip";
        let events = [
            open_documents(std::slice::from_ref(&path)),
            event(
                GET_URL,
                GET_URL,
                &NSAppleEventDescriptor::descriptorWithString(&NSString::from_str(link)),
            ),
        ];
        for event in &events {
            let reply = NSAppleEventDescriptor::nullDescriptor();
            // SAFETY: both descriptors are live for the call, and `aeDesc` points into them.
            let err: i16 = unsafe {
                let raw: *const AEDesc = msg_send![&**event, aeDesc];
                let raw_reply: *const AEDesc = msg_send![&*reply, aeDesc];
                msg_send![
                    &*manager,
                    dispatchRawAppleEvent: raw,
                    withRawReply: raw_reply.cast_mut(),
                    handlerRefCon: std::ptr::null_mut::<std::ffi::c_void>()
                ]
            };
            assert_eq!(err, 0, "the manager dispatched the event");
        }
        assert_eq!(
            queue.drain(),
            vec![OpenRequest::Path(path), OpenRequest::Link(link.to_string())]
        );
        assert_eq!(woken.load(Ordering::SeqCst), 2);
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn native_arm64_process_is_not_rosetta_translated() {
        assert!(
            !proc_translated(),
            "a native arm64 process must not report sysctl.proc_translated == 1"
        );
    }

    /// Build a real AppKit `mainMenu` shaped like winit's `menu::initialize` (lowercase
    /// `brightfield` items from `NSProcessInfo.processName`) and pre-mutated with `menu_title`
    /// (simulating eframe's `AppTitleIconSetter` overwriting the app menu title with a Protocol
    /// name).
    fn winit_like_main_menu(menu_title: &str) -> (Retained<AnyObject>, Retained<AnyObject>) {
        // SAFETY: NSMenu and NSMenuItem constructors and setters are AppKit's, called with the
        // argument types AppKit declares.
        unsafe {
            let main_menu: Retained<AnyObject> = msg_send![class!(NSMenu), new];
            let app_item: Retained<AnyObject> = msg_send![class!(NSMenuItem), new];
            let app_menu: Retained<AnyObject> = msg_send![class!(NSMenu), new];
            let initial_title = NSString::from_str(menu_title);
            let () = msg_send![&*app_menu, setTitle: &*initial_title];

            let add_item = |title: &str, action: Option<Sel>, key: &str| {
                let item: Retained<AnyObject> = msg_send![class!(NSMenuItem), new];
                let t = NSString::from_str(title);
                let k = NSString::from_str(key);
                let () = msg_send![&*item, setTitle: &*t];
                if let Some(sel) = action {
                    let () = msg_send![&*item, setAction: sel];
                }
                let () = msg_send![&*item, setKeyEquivalent: &*k];
                let () = msg_send![&*app_menu, addItem: &*item];
            };

            add_item(
                "About brightfield",
                Some(sel!(orderFrontStandardAboutPanel:)),
                "",
            );
            let sep1: Retained<AnyObject> = msg_send![class!(NSMenuItem), separatorItem];
            let () = msg_send![&*app_menu, addItem: &*sep1];
            add_item("Services", None, "");
            add_item("Hide brightfield", Some(sel!(hide:)), "h");
            add_item("Hide Others", Some(sel!(hideOtherApplications:)), "h");
            add_item("Show All", Some(sel!(unhideAllApplications:)), "");
            let sep2: Retained<AnyObject> = msg_send![class!(NSMenuItem), separatorItem];
            let () = msg_send![&*app_menu, addItem: &*sep2];
            add_item("Quit brightfield", Some(sel!(terminate:)), "q");

            let () = msg_send![&*app_item, setSubmenu: &*app_menu];
            let () = msg_send![&*main_menu, addItem: &*app_item];
            (main_menu, app_menu)
        }
    }

    fn menu_title(menu: &AnyObject) -> String {
        // SAFETY: `title` is NSMenu's / NSMenuItem's getter returning `NSString *`.
        let title: Retained<NSString> = unsafe { msg_send![menu, title] };
        title.to_string()
    }

    fn app_menu_item_titles(app_menu: &AnyObject) -> Vec<String> {
        // SAFETY: `numberOfItems`, `itemAtIndex:`, `isSeparatorItem` and `title` are NSMenu's and
        // NSMenuItem's selectors.
        unsafe {
            let count: isize = msg_send![app_menu, numberOfItems];
            let mut titles = Vec::new();
            for i in 0..count {
                let item: Option<Retained<AnyObject>> = msg_send![app_menu, itemAtIndex: i];
                let Some(item) = item else {
                    continue;
                };
                let sep: bool = msg_send![&*item, isSeparatorItem];
                if !sep {
                    titles.push(menu_title(&item));
                }
            }
            titles
        }
    }

    #[test]
    fn app_menu_stays_titled_brightfield_with_capitalised_items_across_welcome_and_protocol_switches(
    ) {
        let (main_menu, app_menu) = winit_like_main_menu("Protocol · Palmer Penguins");
        let queue = OpenQueue::default();
        let (_woken, wake) = counter();
        let routed = unsafe { route_app_menu_in(&main_menu, queue, wake) };
        assert!(routed, "Quit item was found and routed");

        let assert_menu_clean = |stage: &str| {
            let top_item: Retained<AnyObject> =
                unsafe { msg_send![&*main_menu, itemAtIndex: 0_isize] };
            assert_eq!(
                menu_title(&top_item),
                APP_MENU_TITLE,
                "{stage}: top-level app menu holder must be titled Brightfield"
            );
            assert_eq!(
                menu_title(&app_menu),
                APP_MENU_TITLE,
                "{stage}: macOS application menu title must stay Brightfield"
            );
            let titles = app_menu_item_titles(&app_menu);
            assert!(
                titles.iter().any(|t| t == "About Brightfield"),
                "{stage}: expected capitalised About Brightfield, got {titles:?}"
            );
            assert!(
                titles.iter().any(|t| t == "Hide Brightfield"),
                "{stage}: expected capitalised Hide Brightfield, got {titles:?}"
            );
            assert!(
                titles.iter().any(|t| t == "Quit Brightfield"),
                "{stage}: expected capitalised Quit Brightfield, got {titles:?}"
            );
            assert!(
                titles.iter().all(|t| !t.contains("brightfield")),
                "{stage}: no app menu item may contain lowercase brightfield, got {titles:?}"
            );
        };

        assert_menu_clean("initial route");

        // Drive a window through Welcome -> Protocol -> Home -> different CSV, collecting every
        // ViewportCommand::Title so we prove the window retitles across switches while the macOS
        // application menu title and items stay invariant.
        let scratch =
            std::env::temp_dir().join(format!("bf-mac-menu-title-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).expect("scratch dir");
        let csv_path = scratch.join("airports_check.csv");
        std::fs::write(&csv_path, "code,flights\nSYD,42\nMEL,37\n").expect("sample CSV");

        let ctx = egui::Context::default();
        let mut app = crate::window::MeridianApp::headless(
            crate::window::Boot::empty(),
            crate::design::Mode::Light,
        );
        let run_frames = |app: &mut crate::window::MeridianApp, count: usize| -> Vec<String> {
            let mut emitted = Vec::new();
            for _ in 0..count {
                let out = ctx.run_ui(egui::RawInput::default(), |ui| app.draw(ui));
                for viewport in out.viewport_output.values() {
                    for cmd in &viewport.commands {
                        if let egui::ViewportCommand::Title(t) = cmd {
                            emitted.push(t.clone());
                        }
                    }
                }
            }
            emitted
        };

        // 1. Welcome screen.
        let welcome_titles = run_frames(&mut app, 2);
        assert_eq!(
            welcome_titles.last().map(String::as_str),
            Some("Brightfield")
        );
        assert_menu_clean("Welcome");

        // 2. Open a Protocol (crosswalk start, as a restored session or start open does).
        let crosswalk = crate::startup::opening_boot(
            None,
            Some(crate::starts::CROSSWALK),
            brightfield_protocol::Flow::Vertical,
            None,
        )
        .expect("crosswalk start loads");
        let protocol_title = crosswalk.title();
        assert!(
            protocol_title.starts_with("Protocol · "),
            "expected Protocol · window title, got {protocol_title:?}"
        );
        let mut protocol_app =
            crate::window::MeridianApp::headless(crosswalk, crate::design::Mode::Light);
        let protocol_titles = run_frames(&mut protocol_app, 2);
        assert_eq!(protocol_titles.last(), Some(&protocol_title));
        assert_menu_clean("Protocol open");

        // 3. Return to File -> Home via the menu verb.
        protocol_app.open_queue().ask_verb("open-home");
        let home_titles = run_frames(&mut protocol_app, 3);
        assert!(
            protocol_app.front_door_is_live(),
            "File -> Home returned to Welcome"
        );
        assert_eq!(home_titles.last().map(String::as_str), Some("Brightfield"));
        assert_menu_clean("after File -> Home");

        // 4. Open a different CSV (generates its own window title).
        let csv_boot = crate::window::Boot::open(
            &csv_path.to_string_lossy(),
            brightfield_protocol::Flow::Vertical,
            None,
        )
        .expect("CSV opens");
        let csv_title = csv_boot.title();
        assert_ne!(csv_title, protocol_title);
        let mut csv_app =
            crate::window::MeridianApp::headless(csv_boot, crate::design::Mode::Light);
        let csv_titles = run_frames(&mut csv_app, 2);
        assert_eq!(csv_titles.last(), Some(&csv_title));
        assert_menu_clean("after opening different CSV");

        // Normalisation is also idempotent after Quit has already been retargeted to quitFromMenu:.
        unsafe { normalize_app_menu(&main_menu) };
        assert_menu_clean("idempotent normalize");

        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn begin_panel_is_not_raised_off_the_main_thread() {
        let dir = std::env::temp_dir();
        assert_eq!(
            begin_panel(
                "Choose Protocols folder",
                Panel::Save {
                    on: &dir,
                    name: "Protocols",
                },
                |_| {},
            ),
            Err(NotRaised::OffMainThread)
        );
        assert!(!PANEL_UP.load(std::sync::atomic::Ordering::SeqCst));
    }
}
