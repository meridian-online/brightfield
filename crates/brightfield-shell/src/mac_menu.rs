//! The Mac's menu bar, built from the command list.
//!
//! Each menu of [`brightfield_keys::menu_bar`] after the first becomes an
//! `NSMenu` on the main menu; the first is the app menu winit makes, which
//! [`crate::mac_open::route_menu_quit`] routes. A command's item carries the
//! command's place in [`crate::menu_bar::menu_rows`] as its tag. As a menu
//! opens, each item is enabled or greyed, with its sentence as the tooltip,
//! from the rows the window last published ([`MenuState`]); an item chosen
//! puts its command on the window's open queue
//! ([`OpenQueue::ask_verb`]), where the window performs or refuses it as it
//! does one chosen anywhere else.
//!
//! **The menus claim no key.** Command items carry no key equivalent while
//! their menu is closed: `menuNeedsUpdate:` installs each single-stroke key
//! equivalent just before AppKit measures and draws an opening menu,
//! `menuDidClose:` clears them when the menu closes, and
//! `menuHasKeyEquivalent:forEvent:target:action:` clears any left over from an
//! off-menu update (such as Help search) before returning `false` so AppKit
//! skips `menuNeedsUpdate:` and finds no matching command item. Every key press
//! therefore reaches the window, where the registry's own handlers read it: a
//! key typed into a text field is typed, a chord the editor takes is the
//! editor's, and keyboard shortcuts do not fire as menu clicks.
//!
//! The AppKit messages are sent by selector, as [`crate::mac_open`] sends
//! them, so the crate declares no AppKit classes.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use brightfield_keys::{
    keys_label, parse_keystrokes, KeyPlatform, Keystroke, Menu, MenuItem, NativeItem, Situation,
};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, Sel};
use objc2::{class, define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker};
use objc2_foundation::NSString;

use crate::menu_bar::{menu_rows, MenuRow, MenuState, Sheet};
use crate::open_queue::OpenQueue;

/// `NSEventModifierFlagShift`.
const SHIFT: usize = 1 << 17;
/// `NSEventModifierFlagControl`.
const CONTROL: usize = 1 << 18;
/// `NSEventModifierFlagOption`.
const OPTION: usize = 1 << 19;
/// `NSEventModifierFlagCommand`.
const COMMAND: usize = 1 << 20;

/// The tag of an item that is not a command: a window item AppKit answers.
const NO_COMMAND: isize = -1;

/// The key equivalent AppKit shows for one keystroke, and its modifier mask:
/// a letter in lower case with the shift mask for ⇧, and AppKit's own
/// characters for the named keys. `None` for a key AppKit has no character
/// for, whose item then shows no key.
fn key_equivalent(stroke: &Keystroke) -> Option<(String, usize)> {
    let key = match stroke.key {
        "enter" => "\r".to_owned(),
        "escape" => "\u{1b}".to_owned(),
        "tab" => "\t".to_owned(),
        "space" => " ".to_owned(),
        "backspace" => "\u{8}".to_owned(),
        "up" => "\u{F700}".to_owned(),
        "down" => "\u{F701}".to_owned(),
        "left" => "\u{F702}".to_owned(),
        "right" => "\u{F703}".to_owned(),
        key => {
            let function = key
                .strip_prefix('f')
                .and_then(|n| n.parse::<u32>().ok())
                .filter(|n| (1..=12).contains(n));
            if let Some(n) = function {
                char::from_u32(0xF704 + n - 1)?.to_string()
            } else if key.chars().count() == 1 {
                key.to_lowercase()
            } else {
                return None;
            }
        }
    };
    let mut mask = 0;
    for (held, flag) in [
        (stroke.shift, SHIFT),
        (stroke.control, CONTROL),
        (stroke.alt, OPTION),
        (stroke.command, COMMAND),
    ] {
        if held {
            mask |= flag;
        }
    }
    Some((key, mask))
}

/// The one keystroke of `row`'s key AppKit can show beside the title, when
/// its key is a single stroke.
fn single_stroke(row: &MenuRow) -> Option<(String, usize)> {
    match parse_keystrokes(row.keys?).as_slice() {
        [stroke] => key_equivalent(stroke),
        _ => None,
    }
}

/// The title of `row`'s item. A command whose key is a chord of strokes has
/// no key equivalent AppKit can show, so the chord is written after the
/// title: "Remove step  D D".
fn native_title(row: &MenuRow) -> String {
    match row.keys {
        Some(keys) if parse_keystrokes(keys).len() > 1 => {
            format!("{}  {}", row.title, keys_label(keys, KeyPlatform::Mac))
        }
        _ => row.title.clone(),
    }
}

/// A window item's title, and the action AppKit answers it with.
fn native_item(item: NativeItem) -> (&'static str, Sel) {
    match item {
        NativeItem::Minimize => ("Minimize", sel!(performMiniaturize:)),
        NativeItem::Zoom => ("Zoom", sel!(performZoom:)),
        NativeItem::BringAllToFront => ("Bring All to Front", sel!(arrangeInFront:)),
    }
}

struct Ivars {
    queue: OpenQueue,
    state: MenuState,
    /// Each command's longname at its tag: its place in
    /// [`crate::menu_bar::menu_rows`].
    names: Vec<&'static str>,
    /// Each command's single-stroke key equivalent and modifier mask, shown
    /// while its menu is open and cleared once closed so AppKit never matches
    /// command shortcuts ahead of the window.
    equivalents: Vec<Option<(String, usize)>>,
    /// Addresses of `NSMenu`s whose command items currently carry displayed key
    /// equivalents, cleared on close or on a key-equivalent scan.
    armed_menus: Mutex<HashSet<usize>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `MenuDelegate` does not implement Drop.
    #[unsafe(super(NSObject))]
    // Named for this app, so no other class of the same runtime name can make defining it fail.
    #[name = "BrightfieldMenuDelegate"]
    #[ivars = Ivars]
    struct MenuDelegate;

    impl MenuDelegate {
        /// A menu is about to open: grey what the window cannot take now and
        /// show each command's key equivalent for the open menu.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: Option<&AnyObject>) {
            let Some(menu) = menu else {
                return;
            };
            let rows = self.ivars().state.rows();
            let mut armed = false;
            // SAFETY: `numberOfItems`, `itemAtIndex:`, `tag`, `setEnabled:`, `setToolTip:`,
            // `setKeyEquivalent:` and `setKeyEquivalentModifierMask:` are NSMenu's and
            // NSMenuItem's, called with the types they declare; AppKit calls this method on the
            // main thread, and each item is retained while it is used.
            unsafe {
                let items: isize = msg_send![menu, numberOfItems];
                for at in 0..items {
                    let item: Option<Retained<AnyObject>> = msg_send![menu, itemAtIndex: at];
                    let Some(item) = item else {
                        continue;
                    };
                    // An item this module made for a command sends the delegate's own
                    // action. A separator, a window item and anything AppKit adds to
                    // the menu (the window list, Help's search field) are left as
                    // they are, whatever tag they carry.
                    let action: Option<Sel> = msg_send![&*item, action];
                    if action != Some(sel!(menuItemChosen:)) {
                        continue;
                    }
                    let tag: isize = msg_send![&*item, tag];
                    let Ok(tag) = usize::try_from(tag) else {
                        continue;
                    };
                    if let Some(row) = rows.get(tag) {
                        let () = msg_send![&*item, setEnabled: row.missing.is_none()];
                        let tip = row.missing.as_deref().map(NSString::from_str);
                        let () = msg_send![&*item, setToolTip: tip.as_deref()];
                    }
                    if let Some(Some((key, mask))) = self.ivars().equivalents.get(tag) {
                        let key = NSString::from_str(key);
                        let () = msg_send![&*item, setKeyEquivalent: &*key];
                        let () = msg_send![&*item, setKeyEquivalentModifierMask: *mask];
                        armed = true;
                    }
                }
            }
            if armed {
                let addr = std::ptr::from_ref(menu) as usize;
                self.ivars()
                    .armed_menus
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(addr);
            }
        }

        /// The menu closed: clear command key equivalents so AppKit does not
        /// match them on later key presses.
        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, menu: Option<&AnyObject>) {
            if let Some(menu) = menu {
                self.clear_equivalents(menu);
            }
        }

        /// Returning `false` tells AppKit to skip `menuNeedsUpdate:` and scan
        /// the menu's items directly; clearing any equivalents left over from
        /// an off-menu update guarantees no command item matches, so every key
        /// press reaches the window. The last argument is AppKit's `SEL *`,
        /// taken as an untyped pointer since it is not read.
        #[unsafe(method(menuHasKeyEquivalent:forEvent:target:action:))]
        fn menu_has_key_equivalent(
            &self,
            menu: Option<&AnyObject>,
            _event: Option<&AnyObject>,
            _target: *mut *mut AnyObject,
            _action: *mut std::ffi::c_void,
        ) -> bool {
            if let Some(menu) = menu {
                self.clear_equivalents(menu);
            }
            false
        }

        #[unsafe(method(menuItemChosen:))]
        fn menu_item_chosen(&self, sender: Option<&AnyObject>) {
            let Some(sender) = sender else {
                return;
            };
            // SAFETY: the sender of a menu item's action is the NSMenuItem, whose `tag` is an
            // NSInteger.
            let tag: isize = unsafe { msg_send![sender, tag] };
            self.choose(tag);
        }
    }
);

impl MenuDelegate {
    fn new(
        queue: OpenQueue,
        state: MenuState,
        names: Vec<&'static str>,
        equivalents: Vec<Option<(String, usize)>>,
    ) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Ivars {
            queue,
            state,
            names,
            equivalents,
            armed_menus: Mutex::new(HashSet::new()),
        });
        // SAFETY: NSObject's `init` is its designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// Clear displayed key equivalents on every command item of `menu`, when
    /// `menu` currently has them set.
    fn clear_equivalents(&self, menu: &AnyObject) {
        let addr = std::ptr::from_ref(menu) as usize;
        let was_armed = self
            .ivars()
            .armed_menus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&addr);
        if !was_armed {
            return;
        }
        let empty = NSString::from_str("");
        // SAFETY: `numberOfItems`, `itemAtIndex:`, `action`, `setKeyEquivalent:` and
        // `setKeyEquivalentModifierMask:` are NSMenu's and NSMenuItem's, called with the types
        // they declare.
        unsafe {
            let items: isize = msg_send![menu, numberOfItems];
            for at in 0..items {
                let item: Option<Retained<AnyObject>> = msg_send![menu, itemAtIndex: at];
                let Some(item) = item else {
                    continue;
                };
                let action: Option<Sel> = msg_send![&*item, action];
                if action != Some(sel!(menuItemChosen:)) {
                    continue;
                }
                let () = msg_send![&*item, setKeyEquivalent: &*empty];
                let () = msg_send![&*item, setKeyEquivalentModifierMask: 0_usize];
            }
        }
    }

    /// Put the command at `tag` on the window's queue. A tag that names no
    /// command asks nothing.
    fn choose(&self, tag: isize) {
        let name = usize::try_from(tag)
            .ok()
            .and_then(|tag| self.ivars().names.get(tag));
        if let Some(name) = name {
            self.ivars().queue.ask_verb(name);
        }
    }
}

/// One item of a menu as `install` builds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Planned {
    /// A rule between groups.
    Separator,
    /// A window item AppKit answers.
    Native(NativeItem),
    /// A command, with its tag: its place in [`crate::menu_bar::menu_rows`].
    Command(usize),
}

/// The menus `install` builds, each with its title and items: the menus after
/// the first, which is the app menu winit makes. A command's tag is its place
/// among the menus' commands counted from the app menu's, which is its place
/// in `menu_rows` (`each_planned_command_is_tagged_with_its_row`).
fn plan(menus: &[Menu]) -> Vec<(&'static str, Vec<Planned>)> {
    let mut tag = 0_usize;
    let mut planned = Vec::new();
    for (at, menu) in menus.iter().enumerate() {
        let items = menu
            .items
            .iter()
            .map(|item| match item {
                MenuItem::Separator => Planned::Separator,
                MenuItem::Native(which) => Planned::Native(*which),
                MenuItem::Command { .. } => {
                    tag += 1;
                    Planned::Command(tag - 1)
                }
            })
            .collect();
        if at > 0 {
            planned.push((menu.title, items));
        }
    }
    planned
}

/// Whether the menus have been built, so a second call builds no second set.
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// **Build the menu bar's menus after the app menu** from `menus`, greyed from
/// `state` as each opens, with a chosen command put on `queue`. Call it on the
/// main thread, which `_main` proves, once the event loop has made the main
/// menu. Answers whether the menus are built: `false` when there is no main
/// menu to add them to yet.
pub fn install(
    _main: MainThreadMarker,
    menus: &[Menu],
    queue: OpenQueue,
    state: MenuState,
) -> bool {
    if INSTALLED.load(Ordering::SeqCst) {
        return true;
    }
    // The titles and keys are the command list's and do not move with what the
    // window holds, so they are read once, against nothing held.
    let rows = menu_rows(&Situation::default(), Sheet::None);
    let names: Vec<&'static str> = rows.iter().map(|row| row.longname).collect();
    let equivalents: Vec<Option<(String, usize)>> = rows.iter().map(single_stroke).collect();
    // SAFETY: `sharedApplication` and `mainMenu` are NSApplication's, called on the main thread.
    let (app, bar) = unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![class!(NSApplication), sharedApplication];
        let bar: Option<Retained<AnyObject>> = match &app {
            Some(app) => msg_send![&**app, mainMenu],
            None => None,
        };
        (app, bar)
    };
    let (Some(app), Some(bar)) = (app, bar) else {
        return false;
    };
    let delegate = MenuDelegate::new(queue, state, names, equivalents);
    for (menu_title, items) in plan(menus) {
        // SAFETY: NSMenu's and NSMenuItem's `new`, `setTitle:`, `setAutoenablesItems:`,
        // `setDelegate:`, `addItem:`, `setSubmenu:`, `separatorItem`, `setAction:`, `setTarget:`,
        // `setTag:`, `setKeyEquivalent:` and `setKeyEquivalentModifierMask:`, and NSApplication's
        // `setWindowsMenu:` and `setHelpMenu:`, are AppKit's, called with the types they declare
        // on the main thread. A menu retains the items added to it and an item its submenu; the
        // delegate, which a menu and an item hold without retaining, is kept for the life of the
        // process below.
        unsafe {
            let title = NSString::from_str(menu_title);
            let native: Option<Retained<AnyObject>> = msg_send![class!(NSMenu), new];
            let holder: Option<Retained<AnyObject>> = msg_send![class!(NSMenuItem), new];
            let (Some(native), Some(holder)) = (native, holder) else {
                continue;
            };
            let () = msg_send![&*native, setTitle: &*title];
            let () = msg_send![&*native, setAutoenablesItems: false];
            let () = msg_send![&*native, setDelegate: &*delegate];
            for item in items {
                let entry: Option<Retained<AnyObject>> = match item {
                    Planned::Separator => msg_send![class!(NSMenuItem), separatorItem],
                    Planned::Native(_) | Planned::Command(_) => {
                        msg_send![class!(NSMenuItem), new]
                    }
                };
                let Some(entry) = entry else {
                    continue;
                };
                match item {
                    Planned::Separator => {}
                    Planned::Native(which) => {
                        let (words, action) = native_item(which);
                        let words = NSString::from_str(words);
                        let () = msg_send![&*entry, setTitle: &*words];
                        let () = msg_send![&*entry, setAction: action];
                        let () = msg_send![&*entry, setTag: NO_COMMAND];
                    }
                    Planned::Command(tag) => {
                        if let Some(row) = rows.get(tag) {
                            let words = NSString::from_str(&native_title(row));
                            let () = msg_send![&*entry, setTitle: &*words];
                        }
                        let () = msg_send![&*entry, setAction: sel!(menuItemChosen:)];
                        let () = msg_send![&*entry, setTarget: &*delegate];
                        let () = msg_send![&*entry, setTag: tag.cast_signed()];
                    }
                }
                let () = msg_send![&*native, addItem: &*entry];
            }
            let () = msg_send![&*holder, setTitle: &*title];
            let () = msg_send![&*holder, setSubmenu: &*native];
            let () = msg_send![&*bar, addItem: &*holder];
            match menu_title {
                "Window" => {
                    let () = msg_send![&*app, setWindowsMenu: &*native];
                }
                "Help" => {
                    let () = msg_send![&*app, setHelpMenu: &*native];
                }
                _ => {}
            }
        }
    }
    // The menus and their items hold the delegate without retaining it, for the life of the
    // process.
    std::mem::forget(delegate);
    INSTALLED.store(true, Ordering::SeqCst);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(keys: &'static str) -> Keystroke {
        let strokes = parse_keystrokes(keys);
        assert_eq!(strokes.len(), 1, "{keys} is one stroke");
        strokes[0]
    }

    fn row(longname: &str) -> MenuRow {
        menu_rows(&Situation::default(), Sheet::None)
            .into_iter()
            .find(|r| r.longname == longname)
            .unwrap_or_else(|| panic!("{longname} is on no menu"))
    }

    #[test]
    fn single_keystrokes_become_key_equivalents_with_their_modifier_mask() {
        assert_eq!(
            key_equivalent(&stroke("cmd-shift-p")),
            Some(("p".to_owned(), SHIFT | COMMAND))
        );
        assert_eq!(
            key_equivalent(&stroke("cmd-enter")),
            Some(("\r".to_owned(), COMMAND))
        );
        assert_eq!(
            key_equivalent(&stroke("f2")),
            Some(("\u{F705}".to_owned(), 0))
        );
        assert_eq!(key_equivalent(&stroke("w")), Some(("w".to_owned(), 0)));
        assert_eq!(
            key_equivalent(&stroke("shift-d")),
            Some(("d".to_owned(), SHIFT))
        );
        assert_eq!(key_equivalent(&stroke("pageup")), None);
    }

    #[test]
    fn a_chord_is_written_after_the_title_and_claims_no_equivalent() {
        let remove = row("remove-step");
        assert_eq!(remove.keys, Some("d d"));
        assert_eq!(native_title(&remove), "Remove step  D D");
        assert_eq!(single_stroke(&remove), None);

        let open = row("open");
        assert_eq!(native_title(&open), "Open…");
        assert_eq!(single_stroke(&open), Some(("o".to_owned(), COMMAND)));
    }

    fn item_key_equivalent(item: &AnyObject) -> (String, usize) {
        // SAFETY: `keyEquivalent` and `keyEquivalentModifierMask` are NSMenuItem's.
        unsafe {
            let key: Retained<NSString> = msg_send![item, keyEquivalent];
            let mask: usize = msg_send![item, keyEquivalentModifierMask];
            (key.to_string(), mask)
        }
    }

    fn key_down_event(chars: &str, chars_ignoring_mods: &str, mask: usize) -> Retained<AnyObject> {
        let chars = NSString::from_str(chars);
        let ignoring = NSString::from_str(chars_ignoring_mods);
        let zero = objc2_foundation::NSPoint::new(0.0, 0.0);
        // `NSEventTypeKeyDown` is 10.
        const KEY_DOWN: usize = 10;
        // SAFETY: `keyEventWithType:location:modifierFlags:timestamp:windowNumber:context:characters:charactersIgnoringModifiers:isARepeat:keyCode:`
        // is NSEvent's class constructor, called with the argument types AppKit declares.
        let event: Option<Retained<AnyObject>> = unsafe {
            msg_send![
                class!(NSEvent),
                keyEventWithType: KEY_DOWN,
                location: zero,
                modifierFlags: mask,
                timestamp: 0.0_f64,
                windowNumber: 0_isize,
                context: std::ptr::null::<AnyObject>(),
                characters: &*chars,
                charactersIgnoringModifiers: &*ignoring,
                isARepeat: false,
                keyCode: 0_u16,
            ]
        };
        event.expect("NSEvent constructed")
    }

    #[test]
    fn the_menus_claim_no_key_so_every_key_reaches_the_window() {
        let rows = menu_rows(&Situation::default(), Sheet::None);
        let names: Vec<&'static str> = rows.iter().map(|r| r.longname).collect();
        let equivalents: Vec<Option<(String, usize)>> = rows.iter().map(single_stroke).collect();
        let close_tag = names
            .iter()
            .position(|name| *name == "close-place")
            .expect("Close place is on a menu");
        let next_tag = names
            .iter()
            .position(|name| *name == "next-place")
            .expect("Next place is on a menu");

        let queue = OpenQueue::default();
        let state = MenuState::default();
        let mut enabled_rows = rows;
        for row in &mut enabled_rows {
            row.missing = None;
        }
        state.publish(enabled_rows);
        let delegate = MenuDelegate::new(queue.clone(), state, names, equivalents);

        // Build a real Window-like NSMenu with Close place, Next place, and a native Minimize item.
        // SAFETY: NSMenu and NSMenuItem selectors are AppKit's, called with declared types.
        let (menu, close_item, next_item, native_min) = unsafe {
            let menu: Retained<AnyObject> = msg_send![class!(NSMenu), new];
            let () = msg_send![&*menu, setAutoenablesItems: false];
            let () = msg_send![&*menu, setDelegate: &*delegate];

            let make_cmd = |tag: usize| -> Retained<AnyObject> {
                let item: Retained<AnyObject> = msg_send![class!(NSMenuItem), new];
                let () = msg_send![&*item, setAction: sel!(menuItemChosen:)];
                let () = msg_send![&*item, setTarget: &*delegate];
                let () = msg_send![&*item, setTag: tag.cast_signed()];
                let () = msg_send![&*menu, addItem: &*item];
                item
            };
            let close_item = make_cmd(close_tag);
            let next_item = make_cmd(next_tag);

            let native_min: Retained<AnyObject> = msg_send![class!(NSMenuItem), new];
            let min_key = NSString::from_str("m");
            let () = msg_send![&*native_min, setAction: sel!(performMiniaturize:)];
            let () = msg_send![&*native_min, setKeyEquivalent: &*min_key];
            let () = msg_send![&*native_min, setKeyEquivalentModifierMask: COMMAND];
            let () = msg_send![&*native_min, setTag: NO_COMMAND];
            let () = msg_send![&*menu, addItem: &*native_min];
            (menu, close_item, next_item, native_min)
        };

        let cmd_w = key_down_event("w", "w", COMMAND);
        let shift_cmd_rbracket = key_down_event("}", "]", SHIFT | COMMAND);

        // 1. Closed menu at install: empty key equivalents and performKeyEquivalent: ignores both.
        assert!(item_key_equivalent(&close_item).0.is_empty());
        assert!(item_key_equivalent(&next_item).0.is_empty());
        let handled_w: bool = unsafe { msg_send![&*menu, performKeyEquivalent: &*cmd_w] };
        let handled_next: bool =
            unsafe { msg_send![&*menu, performKeyEquivalent: &*shift_cmd_rbracket] };
        assert!(!handled_w);
        assert!(!handled_next);
        assert!(queue.take_verbs().is_empty());

        // 2. Opening the menu (menuNeedsUpdate:) populates key equivalents for display.
        let () = unsafe { msg_send![&*delegate, menuNeedsUpdate: &*menu] };
        assert_eq!(item_key_equivalent(&close_item), ("w".to_owned(), COMMAND));
        assert_eq!(
            item_key_equivalent(&next_item),
            ("]".to_owned(), SHIFT | COMMAND)
        );

        // 3. Closing the menu (menuDidClose:) clears command equivalents while preserving native items.
        let () = unsafe { msg_send![&*delegate, menuDidClose: &*menu] };
        assert!(item_key_equivalent(&close_item).0.is_empty());
        assert!(item_key_equivalent(&next_item).0.is_empty());
        assert_eq!(item_key_equivalent(&native_min), ("m".to_owned(), COMMAND));
        let handled_w: bool = unsafe { msg_send![&*menu, performKeyEquivalent: &*cmd_w] };
        assert!(!handled_w);
        assert!(queue.take_verbs().is_empty());

        // 4. An off-menu menuNeedsUpdate: without menuDidClose: (such as Help search) is cleared
        //    on the next performKeyEquivalent: so AppKit still does not hijack the shortcut.
        let () = unsafe { msg_send![&*delegate, menuNeedsUpdate: &*menu] };
        assert_eq!(item_key_equivalent(&close_item), ("w".to_owned(), COMMAND));
        let handled_w: bool = unsafe { msg_send![&*menu, performKeyEquivalent: &*cmd_w] };
        let handled_next: bool =
            unsafe { msg_send![&*menu, performKeyEquivalent: &*shift_cmd_rbracket] };
        assert!(!handled_w);
        assert!(!handled_next);
        assert!(item_key_equivalent(&close_item).0.is_empty());
        assert!(item_key_equivalent(&next_item).0.is_empty());
        assert_eq!(item_key_equivalent(&native_min), ("m".to_owned(), COMMAND));
        assert!(queue.take_verbs().is_empty());

        // Detach delegate before dropping `menu` so AppKit holds no dangling pointer.
        let no_delegate: Option<&AnyObject> = None;
        let () = unsafe { msg_send![&*menu, setDelegate: no_delegate] };
    }

    #[test]
    fn choosing_an_item_queues_its_verb() {
        let rows = menu_rows(&Situation::default(), Sheet::None);
        let names: Vec<&'static str> = rows.iter().map(|r| r.longname).collect();
        let equivalents: Vec<Option<(String, usize)>> = rows.iter().map(single_stroke).collect();
        let run = names
            .iter()
            .position(|name| *name == "run-protocol")
            .expect("Run is on a menu");
        let queue = OpenQueue::default();
        let delegate = MenuDelegate::new(queue.clone(), MenuState::default(), names, equivalents);
        delegate.choose(run.cast_signed());
        delegate.choose(NO_COMMAND);
        delegate.choose(isize::MAX);
        assert_eq!(queue.take_verbs(), ["run-protocol"]);
    }

    /// The tags `install` gives the items count the app menu's commands first
    /// and pass over the Window menu's native items, so a tag is its command's
    /// place in `menu_rows`.
    #[test]
    fn each_planned_command_is_tagged_with_its_row() {
        let menus = brightfield_keys::menu_bar();
        let rows = menu_rows(&Situation::default(), Sheet::None);
        let planned = plan(&menus);
        assert_eq!(
            planned.iter().map(|(title, _)| *title).collect::<Vec<_>>(),
            ["File", "Edit", "View", "Protocol", "Data", "Window", "Help"]
        );
        let mut seen = 0;
        for ((title, items), menu) in planned.iter().zip(&menus[1..]) {
            assert_eq!(items.len(), menu.items.len(), "{title}");
            for (item, source) in items.iter().zip(&menu.items) {
                match (item, source) {
                    (Planned::Command(tag), MenuItem::Command { longname, .. }) => {
                        seen += 1;
                        assert_eq!(rows[*tag].longname, *longname, "{title}");
                        assert_eq!(rows[*tag].menu, *title);
                    }
                    (Planned::Separator, MenuItem::Separator) => {}
                    (Planned::Native(a), MenuItem::Native(b)) => assert_eq!(a, b),
                    other => panic!("{title} plans {other:?}"),
                }
            }
        }
        let app_commands = menus[0]
            .items
            .iter()
            .filter(|item| matches!(item, MenuItem::Command { .. }))
            .count();
        assert_eq!(seen + app_commands, rows.len());
    }
}
