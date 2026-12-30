//! The window's keys: the registry's keystroke tokens read as egui keys, the
//! bindings of the navigation, grid and Versions families, where the keys are
//! as the registry's contexts resolve, the record of the verbs a key performed
//! on a frame, and the handlers that take a command's key when it is down.

use brightfield_keys::activity::SPLIT_CANVAS;
use brightfield_workbench::{arrangement, PaneKey};

use crate::data_grid::DATA;
use crate::editor::EDITOR;
use crate::protocol::OUTLINE;

use super::{
    region_panes, Leaving, MeridianApp, Overlay, CLEAR_SELECTION, CYCLE_SPINE_WIDTH,
    INSPECTOR_TOGGLE, NAVIGATOR_TOGGLE, OPEN_VERB, QUICK_OPEN, QUIT, RUN_PROTOCOL, SAVE_PROTOCOL,
    SHOW_STORED_VALUES, TOGGLE_CONSOLE,
};

/// The registry-bound keystrokes that open overlays, resolved once at boot.
///
/// Tokens, not `egui::Key`s, because the registry speaks tokens; the one
/// token → key mapping is [`consume_token`]. Resolved from
/// `brightfield_keys::registry()` so the shell opens its overlays on the keys
/// the registry declares — the shell may not invent bindings any more than it
/// may invent verbs.
pub(super) struct OverlayKeys {
    /// Each key `open-palette` is bound to, the bare one and the chord.
    pub(super) palette: Vec<&'static str>,
    pub(super) help: Option<&'static str>,
    pub(super) jump: Option<&'static str>,
    pub(super) quick_open: Option<&'static str>,
}

impl OverlayKeys {
    pub(super) fn from_registry() -> Self {
        let reg = brightfield_keys::registry();
        let primary = |longname: &str| {
            reg.iter()
                .find(|v| v.longname == longname)
                .and_then(brightfield_keys::VerbEntry::primary_key)
        };
        Self {
            palette: reg
                .iter()
                .find(|v| v.longname == "open-palette")
                .map(|v| v.binding_specs.iter().map(|b| b.keystrokes).collect())
                .unwrap_or_default(),
            help: primary("open-help"),
            jump: primary("focus-jump"),
            quick_open: primary(QUICK_OPEN),
        }
    }
}

/// Consume the pressed key a registry keystroke token names, if it is down
/// this frame. Only the tokens the shell actually wires live — the overlay
/// openers and open-home — are mapped; an unmapped token is simply never
/// consumed, which fails safe: nothing opens, and nothing else changes.
pub(super) fn consume_token(ctx: &egui::Context, token: &str) -> bool {
    use egui::{Key, Modifiers};
    match token {
        "space" => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space)),
        "/" => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Slash)),
        // `?` is shift-`/` on most layouts, its own key on some — egui
        // reports the logical key either way, with or without the shift.
        "?" => ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Questionmark)
                || i.consume_key(Modifiers::SHIFT, Key::Questionmark)
        }),
        "cmd-shift-h" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::H))
        }
        "cmd-shift-p" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::P))
        }
        "cmd-shift-u" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::U))
        }
        "cmd-shift-r" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::R))
        }
        "cmd-shift-b" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::B))
        }
        // Add to dashboard.
        "cmd-shift-d" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::D))
        }
        "cmd-b" => ctx.input_mut(|i| {
            !i.modifiers.shift && !i.modifiers.alt && i.consume_key(Modifiers::COMMAND, Key::B)
        }),
        // The ribbon's keys: ⌥ and the tab's initial, X for the contextual tab.
        "alt-s" => ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::S)),
        "alt-m" => ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::M)),
        "alt-p" => ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::P)),
        "alt-c" => ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::C)),
        "alt-x" => ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::X)),
        "alt-r" => ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::R)),
        // The node's activities: ⌘⌥ and the activity's initial.
        "cmd-alt-g" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::G))
        }
        "cmd-alt-b" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::B))
        }
        "cmd-alt-m" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::M))
        }
        "cmd-alt-n" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::N))
        }
        "cmd-alt-z" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::Z))
        }
        // C with the command key held arrives as `Event::Copy`, as for
        // cmd-shift-c below, here with ⌥ held and Shift not.
        "cmd-alt-c" => ctx.input_mut(|i| {
            let held = i.modifiers.command && i.modifiers.alt && !i.modifiers.shift;
            let before = i.events.len();
            i.events
                .retain(|e| !(held && matches!(e, egui::Event::Copy)));
            i.events.len() != before || i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::C)
        }),
        // egui's key match lets a Shift or Alt the pattern leaves out through,
        // and Control-Shift-O is overlay-geometry's chord off the Mac.
        "cmd-o" => ctx.input_mut(|i| {
            !i.modifiers.shift && !i.modifiers.alt && i.consume_key(Modifiers::COMMAND, Key::O)
        }),
        "cmd-\\" => ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Backslash)),
        // The open places. A US layout's Shift turns a bracket into a brace,
        // and egui reports the logical key, so either spelling is the chord.
        "cmd-shift-]" => ctx.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::CloseBracket)
                || i.consume_key(
                    Modifiers::COMMAND | Modifiers::SHIFT,
                    Key::CloseCurlyBracket,
                )
        }),
        "cmd-shift-[" => ctx.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::OpenBracket)
                || i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::OpenCurlyBracket)
        }),
        // egui's key match lets a Shift or an ⌥ the pattern leaves out through.
        "cmd-w" => ctx.input_mut(|i| {
            !i.modifiers.shift && !i.modifiers.alt && i.consume_key(Modifiers::COMMAND, Key::W)
        }),
        // Quick open. egui's key match ignores a Shift or an ⌥ the pattern
        // leaves out, so without the guard ⌘P would also take the palette's
        // ⇧⌘P.
        "cmd-p" => ctx.input_mut(|i| {
            !i.modifiers.shift && !i.modifiers.alt && i.consume_key(Modifiers::COMMAND, Key::P)
        }),
        // egui's key match lets a Shift or Alt the pattern leaves out through,
        // and Control-Shift-N is grid-cell's chord off the Mac.
        "cmd-n" => ctx.input_mut(|i| {
            !i.modifiers.shift && !i.modifiers.alt && i.consume_key(Modifiers::COMMAND, Key::N)
        }),
        "cmd-," => ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)),
        // egui's key match lets an ⌥ the pattern leaves out through, and ⌘⌥S is Share's.
        "cmd-s" => ctx.input_mut(|i| !i.modifiers.alt && i.consume_key(Modifiers::COMMAND, Key::S)),
        "cmd-alt-s" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::S))
        }
        "cmd-q" => ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Q)),
        // egui's key match lets a Shift the pattern leaves out through, and
        // ⇧F2 is Rename chart's.
        "f2" => ctx.input_mut(|i| !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::F2)),
        "shift-f2" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F2)),
        // egui's key match lets a Shift or Alt the pattern leaves out through,
        // and Control-Shift-J is join-spatial's chord off the Mac.
        "cmd-j" => ctx.input_mut(|i| {
            !i.modifiers.shift && !i.modifiers.alt && i.consume_key(Modifiers::COMMAND, Key::J)
        }),
        // Control, not the command key, on every host: ⌘` cycles a Mac's
        // windows, and ⌃` is the key a Mac spreadsheet shows stored values on.
        "ctrl-`" => ctx.input_mut(|i| {
            !i.modifiers.shift && !i.modifiers.alt && i.consume_key(Modifiers::CTRL, Key::Backtick)
        }),
        "ctrl-r" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::R)
        }),
        "ctrl-d" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::D)
        }),
        "ctrl-g" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::G)
        }),
        "ctrl-t" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::T)
        }),
        "ctrl-k" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::K)
        }),
        "ctrl-m" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::M)
        }),
        "ctrl-l" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::L)
        }),
        "ctrl-y" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::Y)
        }),
        "ctrl-e" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::E)
        }),
        "ctrl-u" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::U)
        }),
        "ctrl-h" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::H)
        }),
        "ctrl-i" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::I)
        }),
        "ctrl-f" => ctx.input_mut(|i| {
            !i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL, Key::F)
        }),
        // Map-operation chords: Control + Shift, refusing Alt and the Mac's
        // Command key so they act on every platform without shadowing Cmd.
        "ctrl-shift-g" => ctx.input_mut(|i| {
            i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::G)
        }),
        "ctrl-shift-a" => ctx.input_mut(|i| {
            i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::A)
        }),
        "ctrl-shift-f" => ctx.input_mut(|i| {
            i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::F)
        }),
        "ctrl-shift-t" => ctx.input_mut(|i| {
            i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::T)
        }),
        "ctrl-shift-o" => ctx.input_mut(|i| {
            i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::O)
        }),
        "ctrl-shift-i" => ctx.input_mut(|i| {
            i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::I)
        }),
        "ctrl-shift-k" => ctx.input_mut(|i| {
            i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::K)
        }),
        "ctrl-shift-n" => ctx.input_mut(|i| {
            i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::N)
        }),
        "ctrl-shift-w" => ctx.input_mut(|i| {
            i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::W)
        }),
        "ctrl-shift-j" => ctx.input_mut(|i| {
            i.modifiers.shift
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::J)
        }),
        // The console's tabs.
        "cmd-shift-l" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::L))
        }
        "cmd-shift-m" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::M))
        }
        "cmd-shift-y" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Y))
        }
        "cmd-enter" => ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)),
        // egui-winit 0.35 turns a press of C with the command key held, Shift
        // or not, into `Event::Copy` and drops the key event, so the chord
        // arrives as a copy with Shift held; the key form is another host's.
        "cmd-shift-c" => ctx.input_mut(|i| {
            let held = i.modifiers.command && i.modifiers.shift;
            let before = i.events.len();
            i.events
                .retain(|e| !(held && matches!(e, egui::Event::Copy)));
            i.events.len() != before || i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::C)
        }),
        // The grid's copy, which arrives as the chart's does, with neither
        // Shift nor ⌥ held.
        "cmd-c" => ctx.input_mut(|i| {
            if i.modifiers.shift || i.modifiers.alt {
                return false;
            }
            let before = i.events.len();
            i.events.retain(|e| !matches!(e, egui::Event::Copy));
            i.events.len() != before || i.consume_key(Modifiers::COMMAND, Key::C)
        }),
        // The clipboard's own text takes this key's place wherever
        // egui turns ⌘V into a paste on (`MeridianApp::paste_table_key`).
        "cmd-v" => ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::V)),
        "cmd-shift-e" => {
            ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::E))
        }
        // The navigation family. Bare keys, and mapped here for the same
        // reason the overlay openers are: the shell may not invent a binding,
        // so the token comes off the registry and only its egui spelling lives
        // in this table.
        // The grid's cursor keys: the home row, beside the arrows below.
        // Bare `h`, `j`, `k`, and `l` refuse a held Shift so shifted grid
        // operations (`shift-h`, `shift-k`, `shift-l`) never move the cursor.
        "h" => ctx.input_mut(|i| consume_unshifted(i, Key::H)),
        "shift-h" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::H)),
        "j" => ctx.input_mut(|i| consume_unshifted(i, Key::J)),
        "k" => ctx.input_mut(|i| consume_unshifted(i, Key::K)),
        "shift-k" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::K)),
        "l" => ctx.input_mut(|i| consume_unshifted(i, Key::L)),
        // The grid's two keys that open a field of the row at its foot, plus
        // Shift+W to keep a brushed condition as `where`. Bare `w` refuses a
        // held Shift so Shift+W never opens the cursor cell's filter instead.
        "w" => ctx.input_mut(|i| consume_unshifted(i, Key::W)),
        "shift-w" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::W)),
        "o" => ctx.input_mut(|i| consume_unshifted(i, Key::O)),
        "shift-o" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::O)),
        "left" => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowLeft)),
        "right" => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowRight)),
        "up" => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)),
        "down" => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)),
        // `=` and `+` are one key: egui reports the logical key, and a reader
        // pressing shift to say "bigger" means the same verb.
        "=" => ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Equals)
                || i.consume_key(Modifiers::SHIFT, Key::Equals)
                || i.consume_key(Modifiers::NONE, Key::Plus)
        }),
        "-" => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Minus)),
        "x" => ctx.input_mut(|i| consume_unshifted(i, Key::X)),
        "u" => ctx.input_mut(|i| consume_unshifted(i, Key::U)),
        "0" => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Num0)),
        // The model pane's view keys. A digit is read from the text it types, since a layout may
        // put another symbol on its key and the digit on that key with Shift.
        "v" => ctx.input_mut(|i| consume_unshifted(i, Key::V)),
        "1" => consume_digit(ctx, "1", Key::Num1),
        "2" => consume_digit(ctx, "2", Key::Num2),
        "3" => consume_digit(ctx, "3", Key::Num3),
        // The model pane's reshape keys. Their bare letters refuse a held Shift
        // (`shift_z_unfolds_rather_than_folds` in `tests/model_reshape.rs`): egui's `consume_key`
        // lets a Shift the pattern does not name through, so a bare `z` would take the `shift-z`
        // that unfolds.
        "y" => ctx.input_mut(|i| consume_unshifted(i, Key::Y)),
        "r" => ctx.input_mut(|i| consume_unshifted(i, Key::R)),
        "z" => ctx.input_mut(|i| consume_unshifted(i, Key::Z)),
        "i" => ctx.input_mut(|i| consume_unshifted(i, Key::I)),
        "shift-d" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::D)),
        "shift-a" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::A)),
        "shift-c" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::C)),
        "shift-z" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::Z)),
        "shift-x" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::X)),
        "shift-t" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::T)),
        // Rediscover, the shifted form of the role key.
        "shift-r" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::R)),
        // The grid's keys that start an operation. Bare letters refuse a held
        // Shift so shifted operations never trigger them.
        "a" => ctx.input_mut(|i| consume_unshifted(i, Key::A)),
        "b" => ctx.input_mut(|i| consume_unshifted(i, Key::B)),
        "c" => ctx.input_mut(|i| consume_unshifted(i, Key::C)),
        "d" => ctx.input_mut(|i| consume_unshifted(i, Key::D)),
        "e" => ctx.input_mut(|i| consume_unshifted(i, Key::E)),
        "f" => ctx.input_mut(|i| consume_unshifted(i, Key::F)),
        "g" => ctx.input_mut(|i| consume_unshifted(i, Key::G)),
        "m" => ctx.input_mut(|i| consume_unshifted(i, Key::M)),
        "n" => ctx.input_mut(|i| consume_unshifted(i, Key::N)),
        "p" => ctx.input_mut(|i| consume_unshifted(i, Key::P)),
        "q" => ctx.input_mut(|i| consume_unshifted(i, Key::Q)),
        "s" => ctx.input_mut(|i| consume_unshifted(i, Key::S)),
        "t" => ctx.input_mut(|i| consume_unshifted(i, Key::T)),
        "[" => ctx.input_mut(|i| consume_unshifted(i, Key::OpenBracket)),
        "]" => ctx.input_mut(|i| consume_unshifted(i, Key::CloseBracket)),
        "shift-b" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::B)),
        "shift-e" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::E)),
        "shift-f" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F)),
        "shift-g" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::G)),
        "shift-i" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::I)),
        "shift-j" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::J)),
        "shift-u" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::U)),
        "shift-l" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::L)),
        "shift-m" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::M)),
        "shift-n" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::N)),
        "shift-p" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::P)),
        "shift-q" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::Q)),
        "shift-s" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::S)),
        "shift-v" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::V)),
        "shift-y" => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::Y)),
        // egui 0.35 has no key for `&` or `*`, so a symbol is read from the text the keystroke
        // makes, whichever key a layout puts it on.
        "&" => consume_typed(ctx, "&"),
        "|" => consume_typed(ctx, "|"),
        "*" => consume_typed(ctx, "*"),
        "4" => consume_digit(ctx, "4", Key::Num4),
        "5" => consume_digit(ctx, "5", Key::Num5),
        // Unshifted. ⌘, is Preferences.
        "," => ctx.input_mut(|i| consume_unshifted(i, Key::Comma)),
        _ => false,
    }
}

/// Consume `symbol` typed, and answer whether it was.
fn consume_typed(ctx: &egui::Context, symbol: &str) -> bool {
    ctx.input_mut(|i| {
        let before = i.events.len();
        i.events
            .retain(|e| !matches!(e, egui::Event::Text(t) if t == symbol));
        i.events.len() != before
    })
}

/// Consume `digit` typed, with the press of `key` that typed it, and answer whether it was.
fn consume_digit(ctx: &egui::Context, digit: &str, key: egui::Key) -> bool {
    let typed = consume_typed(ctx, digit);
    if typed {
        ctx.input_mut(|i| {
            i.events.retain(
                |e| !matches!(e, egui::Event::Key { key: k, pressed: true, .. } if *k == key),
            );
        });
    }
    typed
}

/// Consume a press of `key` with no modifier held, Shift included, and answer whether there was
/// one.
fn consume_unshifted(i: &mut egui::InputState, key: egui::Key) -> bool {
    let before = i.events.len();
    i.events.retain(|event| {
        !matches!(
            event,
            egui::Event::Key { key: k, modifiers, pressed: true, .. }
                if *k == key && modifiers.matches_exact(egui::Modifiers::NONE)
        )
    });
    i.events.len() != before
}

/// Whether `event` is the keyboard's: a key, the text it typed, or the copy,
/// cut or paste a host makes of a chord in place of its key event.
pub(super) fn is_keyboard_event(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key { .. }
            | egui::Event::Text(_)
            | egui::Event::Copy
            | egui::Event::Cut
            | egui::Event::Paste(_)
    )
}

/// The registry's own spelling of `longname`, when it registers the verb: the
/// name with the lifetime the window's records keep.
pub(super) fn registered_longname(longname: &str) -> Option<&'static str> {
    static NAMES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| {
            brightfield_keys::registry()
                .iter()
                .map(|v| v.longname)
                .collect()
        })
        .iter()
        .copied()
        .find(|name| *name == longname)
}

/// The egui key the registry's `clear-selection` is bound to. Read off the
/// registry as [`shelf_entry_key`] reads its key; a token this does not map is
/// a key that clears no selection.
pub(super) fn clear_selection_egui_key() -> Option<egui::Key> {
    static TOKEN: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    let token = *TOKEN.get_or_init(|| {
        brightfield_keys::registry()
            .iter()
            .find(|v| v.longname == CLEAR_SELECTION)
            .and_then(brightfield_keys::VerbEntry::primary_key)
    });
    match token? {
        "escape" => Some(egui::Key::Escape),
        _ => None,
    }
}

/// The egui key the registry's `set-channel` is bound to, which hands the
/// hero pane's keys to the shelf band.
///
/// Read off the registry like every token the shell wires, so a key moved there
/// moves here; a token this does not map is a key that opens no cell, which fails
/// safe as [`consume_token`] does.
pub(super) fn shelf_entry_key() -> Option<egui::Key> {
    static TOKEN: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    let token = *TOKEN.get_or_init(|| {
        brightfield_keys::registry()
            .iter()
            .find(|v| v.longname == "set-channel")
            .and_then(brightfield_keys::VerbEntry::primary_key)
    });
    match token? {
        "e" => Some(egui::Key::E),
        _ => None,
    }
}

/// Whether `event` is a press of `Tab` with no modifier held, which egui reads
/// as a request to move focus.
pub(super) fn is_bare_tab(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key {
            key: egui::Key::Tab,
            pressed: true,
            modifiers,
            ..
        } if modifiers.is_none()
    )
}

/// The navigation family's `(keystroke token, longname)` pairs, off the
/// registry. A verb the registry leaves unbound simply does not appear, so it
/// stays reachable from the palette and unreachable by key — which is what
/// "unbound" means.
pub(super) fn navigation_bindings() -> Vec<(&'static str, &'static str)> {
    let reg = brightfield_keys::registry();
    crate::navigation::verb::ALL
        .iter()
        .filter_map(|longname| {
            let entry = reg.iter().find(|v| v.longname == *longname)?;
            Some((entry.primary_key()?, entry.longname))
        })
        .collect()
}

/// The grid's `(keystroke token, longname)` pairs: every binding the registry
/// declares in its Grid context, the arrow twins included.
pub(super) fn grid_bindings() -> Vec<(&'static str, &'static str)> {
    brightfield_keys::registry()
        .iter()
        .flat_map(|verb| {
            verb.binding_specs
                .iter()
                .filter(|spec| spec.context == brightfield_keys::BindingContext::Grid)
                .map(move |spec| (spec.keystrokes, verb.longname))
        })
        .collect()
}

/// The Versions panel's `(keystroke token, longname)` pairs: every binding the
/// registry declares in its Versions context, the arrow twins included.
fn versions_bindings() -> Vec<(&'static str, &'static str)> {
    brightfield_keys::registry()
        .iter()
        .flat_map(|verb| {
            verb.binding_specs
                .iter()
                .filter(|spec| spec.context == brightfield_keys::BindingContext::Versions)
                .map(move |spec| (spec.keystrokes, verb.longname))
        })
        .collect()
}

/// [`consume_token`] with the Versions panel's two keys no other caller
/// consumes as a bare token, `enter` and `escape`. They are spelled here rather
/// than in [`consume_token`] so a verb elsewhere whose primary key is one of
/// them does not start consuming it.
fn consume_versions_token(ctx: &egui::Context, token: &str) -> bool {
    use egui::{Key, Modifiers};
    match token {
        "enter" => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)),
        "escape" => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)),
        other => consume_token(ctx, other),
    }
}

/// Perform a navigation verb on the chart document, or report that this is not
/// one. The one place a longname becomes a frame movement.
pub(super) fn navigation_verb(doc: &mut crate::app::ChartDoc, longname: &str) -> bool {
    use crate::navigation::{verb, KEY_PAN_FRACTION, KEY_ZOOM_FACTOR};
    let f = KEY_PAN_FRACTION;
    match longname {
        verb::PAN_LEFT => doc.pan_view(f, 0.0),
        verb::PAN_RIGHT => doc.pan_view(-f, 0.0),
        verb::PAN_UP => doc.pan_view(0.0, f),
        verb::PAN_DOWN => doc.pan_view(0.0, -f),
        verb::ZOOM_IN => doc.zoom_view(KEY_ZOOM_FACTOR),
        verb::ZOOM_OUT => doc.zoom_view(1.0 / KEY_ZOOM_FACTOR),
        verb::CYCLE_AXIS_LOCK => {
            doc.cycle_axis_lock();
            true
        }
        verb::RESET_EXTENT => {
            doc.reset_navigation();
            true
        }
        _ => return false,
    };
    true
}

impl MeridianApp {
    /// Open an overlay if its registry-declared key was pressed this frame.
    ///
    /// The palette opens either way, but the candidate list differs: with the
    /// graph on the canvas, `Altitude::Protocol`'s registry scope dispatches
    /// through the model, with the rows that would put the Outline's column on
    /// a chart the graph hides greyed — [`Self::open_protocol_palette`]. With a chart
    /// there, most `Altitude::View` verbs have no handler in this
    /// shell yet — the editing bridge that would let `add-mark`,
    /// `set-channel` and the rest apply a `ChartEdit` is not landed — so
    /// [`Self::open_chart_palette`] restricts the list to
    /// [`CHART_PALETTE_VERBS`](crate::overlays::CHART_PALETTE_VERBS): exactly
    /// what [`Self::apply`]'s chart arm dispatches. A palette of rows that
    /// silently no-op would be worse than none. The Graph filter search (`/` /
    /// `focus-jump`) stays with the graph — it has no chart equivalent — and
    /// the help sheet is read-only and opens anywhere.
    pub(super) fn overlay_open_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if self.overlay.is_some() {
            return;
        }
        // A bare key is a text field's while one holds the keyboard: a space
        // or a `?` typed there is text. The palette's chord is no field's, so
        // it opens the palette from a field too, as ⌘O and ⌘S act there.
        let typing = ctx.egui_wants_keyboard_input();
        let pressed =
            |token: Option<&'static str>| !typing && token.is_some_and(|t| consume_token(ctx, t));
        // Each of `open-palette`'s keys is read, so a frame carrying two of
        // them leaves neither for a later handler.
        let mut palette = false;
        for token in &self.overlay_keys.palette {
            if !typing || token.starts_with("cmd-") {
                palette |= consume_token(ctx, token);
            }
        }
        // Quick open's chord is no field's either, so it opens from a field as
        // the palette's does.
        let quick_open = self
            .overlay_keys
            .quick_open
            .is_some_and(|t| (!typing || t.starts_with("cmd-")) && consume_token(ctx, t));
        if palette {
            self.open_palette_for_canvas(ctx, graph_on_canvas);
            self.answered("open-palette");
        } else if quick_open {
            if !self.refuse_key(ctx, QUICK_OPEN) {
                self.answered(QUICK_OPEN);
                self.open_quick_open(ctx);
            }
        } else if self.graph_filter_header_visible() && pressed(self.overlay_keys.jump) {
            ctx.input_mut(|i| {
                i.events
                    .retain(|e| !matches!(e, egui::Event::Text(text) if text == "/"));
            });
            self.protocol.doc.model.drop_chord();
            self.protocol.doc.model.filter_search_focused = true;
            self.answered("focus-jump");
            ctx.request_repaint();
        } else if pressed(self.overlay_keys.help) {
            self.open_help(ctx);
            self.answered("open-help");
        }
    }

    /// Return home if the registry's `open-home` keystroke was pressed this
    /// frame and no overlay owns the keyboard.
    ///
    /// A sibling of [`overlay_open_keys`](Self::overlay_open_keys) rather than
    /// a case inside it: `open-home` is a runtime dispatch, not an overlay
    /// opener, and [`OverlayKeys`] holds the overlay openers. It
    /// still invents no binding — the token comes off the registry
    /// ([`Self::home_binding`]) and runs through the same
    /// [`consume_token`]. `open_home` is a no-op on the front door, so an
    /// idle press there costs nothing.
    pub(super) fn home_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self.home_binding.is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, "open-home")
        {
            self.answered("open-home");
            self.leave(ctx, Leaving::Home);
        }
    }

    /// **Note that a key performed `verb` this frame**, where its handler took
    /// the key.
    pub(super) fn answered(&mut self, verb: &'static str) {
        self.keys_answered.push(verb);
    }

    /// [`Self::answered`], answering `true`, for a chain of conditions.
    fn note(&mut self, verb: &'static str) -> bool {
        self.answered(verb);
        true
    }

    /// Consume `token`'s key if it is down this frame, noting `verb` as the one
    /// it performed. Answers whether the key was down.
    fn took(&mut self, ctx: &egui::Context, token: &str, verb: &'static str) -> bool {
        consume_token(ctx, token) && self.note(verb)
    }

    /// Take what the panes' own key paths noted (the Protocol model with its
    /// column list, the shelf band and the chart document) into the frame's
    /// record.
    pub(super) fn take_pane_keys_answered(&mut self) {
        let mut taken = self.protocol.doc.model.take_keys_answered();
        if let Some(band) = self.charts.shelf.band.as_mut() {
            taken.append(&mut band.take_keys_answered());
        }
        taken.append(&mut self.charts.doc.take_keys_answered());
        self.keys_answered.append(&mut taken);
    }

    /// The verbs a key performed on the last frame drawn, in the order their
    /// handlers took them. A verb is here when a handler took its key, whether
    /// or not the verb then found work to do.
    #[must_use]
    pub fn keys_answered(&self) -> &[&'static str] {
        &self.keys_answered
    }

    /// Ask for the picker if the registry's `open` keystroke was pressed this frame and no overlay
    /// owns the keyboard.
    ///
    /// Unlike [`Self::home_key`] it fires while a text field holds the keyboard, as Cmd+O does in
    /// any Mac app: no text field here reads the chord, so taking it leaves typing as it was. The
    /// ask is latched, as the door's Open button's is, and taken later in the frame.
    pub(super) fn open_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if self.open_binding.is_some_and(|t| consume_token(ctx, t)) {
            self.pick_requested = true;
            self.answered(OPEN_VERB);
        }
    }

    /// Save the Protocol if the registry's `save-protocol` keystroke is down this frame.
    ///
    /// It fires whatever pane holds focus, and while a text field holds the keyboard, as Cmd+S
    /// does in any Mac app: no text field but the YAML editor reads the chord, and the editor has
    /// taken it already when its text holds the keys ([`crate::editor`]). The close question is
    /// the one overlay it stands down under, since that question asks about saving itself.
    pub(super) fn save_key(&mut self, ctx: &egui::Context) {
        if matches!(self.overlay, Some(Overlay::CloseQuestion(_))) {
            return;
        }
        if self.save_binding.is_some_and(|t| consume_token(ctx, t)) {
            // An operation being made is kept by Save whatever else is left to write, so it is
            // never refused for having nothing else to save.
            if self.charts.doc.making().is_none()
                && self.charts.doc.making_check().is_none()
                && self.charts.doc.making_command().is_none()
                && self.charts.doc.making_by_example().is_none()
                && self.charts.doc.making_operator().is_none()
                && self.charts.doc.making_settings().is_none()
                && self.refuse_key(ctx, SAVE_PROTOCOL)
            {
                return;
            }
            self.answered(SAVE_PROTOCOL);
            self.save_everything(ctx);
        }
    }

    /// Quit if the registry's `quit` keystroke is down this frame, asking the close question
    /// first over a draft. On the Mac the app menu's Quit takes Cmd+Q before the window sees it
    /// and reaches here by the open queue instead; this is the key where no menu takes it.
    pub(super) fn quit_key(&mut self, ctx: &egui::Context) {
        if self.quit_binding.is_some_and(|t| consume_token(ctx, t)) {
            self.answered(QUIT);
            self.leave(ctx, Leaving::Quit);
        }
    }

    /// Move focus to the navigator rail, or put it back, if the registry's
    /// `toggle-outline-rail` keystroke is down this frame.
    ///
    /// Gated exactly as [`Self::home_key`] is: no overlay open, no widget
    /// holding the keyboard.
    pub(super) fn navigator_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        // ⇧⌘B before ⌘B: egui matches a key with Shift held against the bare
        // Command binding too, so reading ⌘B first would swallow ⇧⌘B.
        if self
            .cycle_spine_width_binding
            .is_some_and(|t| consume_token(ctx, t))
        {
            if !self.refuse_key(ctx, CYCLE_SPINE_WIDTH) {
                self.answered(CYCLE_SPINE_WIDTH);
                self.cycle_spine_width(ctx);
            }
            return;
        }
        if self
            .navigator_binding
            .is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, NAVIGATOR_TOGGLE)
        {
            self.answered(NAVIGATOR_TOGGLE);
            self.toggle_navigator_focus(ctx);
        }
    }

    /// Hide the inspector rail, or bring it back, if the registry's
    /// `toggle-inspector-rail` keystroke is down this frame. Gated exactly as
    /// [`Self::home_key`] is.
    pub(super) fn inspector_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self
            .inspector_binding
            .is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, INSPECTOR_TOGGLE)
        {
            self.answered(INSPECTOR_TOGGLE);
            self.toggle_inspector_rail(ctx);
        }
    }

    /// Show the grid's stored values, or its formatted ones again, if the
    /// registry's `show-stored-values` keystroke is down this frame. Gated
    /// exactly as [`Self::home_key`] is.
    pub(super) fn stored_values_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self
            .stored_values_binding
            .is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, SHOW_STORED_VALUES)
        {
            self.answered(SHOW_STORED_VALUES);
            self.toggle_stored_values(ctx);
        }
    }

    /// Open the console, or put it away, if the registry's
    /// `toggle-console` keystroke is down this frame, and open it on a tab if
    /// that tab's keystroke is. Gated exactly as [`Self::home_key`] is.
    pub(super) fn console_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self.console_binding.is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, TOGGLE_CONSOLE)
        {
            self.answered(TOGGLE_CONSOLE);
            self.toggle_console(ctx);
        }
        for (token, verb) in self.console_tab_bindings.clone() {
            if consume_token(ctx, token) && !self.refuse_key(ctx, verb) {
                self.answered(verb);
                self.open_console_tab(ctx, verb);
            }
        }
    }

    /// Run the open Protocol if the registry's `run-protocol` keystroke is down
    /// this frame. Gated exactly as [`Self::home_key`] is.
    pub(super) fn run_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self.run_binding.is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, RUN_PROTOCOL)
        {
            self.answered(RUN_PROTOCOL);
            self.run_protocol(ctx);
        }
    }

    /// Open the Share menu if the registry's `share` keystroke is down this
    /// frame. Gated exactly as [`Self::home_key`] is.
    pub(super) fn share_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self.share_binding.is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, crate::share_menu::SHARE)
        {
            self.answered(crate::share_menu::SHARE);
            self.open_share_menu(ctx);
        }
    }

    /// **Where the keys are**, as the registry's binding contexts resolve:
    /// the situation a command's keycap is read in. An overlay holds them over
    /// everything; then the spine's pick, the sources browser, the shelf, the
    /// editor, the grid and the Versions panel, each while it holds them; then
    /// the Protocol's panes, while the graph holds the canvas or the outline
    /// is focused; and the canvas otherwise.
    #[must_use]
    pub fn dispatch_context(&self) -> brightfield_keys::DispatchContext {
        use brightfield_keys::DispatchContext;
        let focus = self.ws().focus();
        if self.overlay.is_some() {
            DispatchContext::OverlayOpen
        } else if self.operation.is_picking() {
            DispatchContext::SpinePickFocused
        } else if self.sources_browser().is_some() {
            DispatchContext::BrowserFocused
        } else if self.shelf_holds_keys() {
            DispatchContext::ShelfFocused
        } else if focus == Some(PaneKey::new(EDITOR)) {
            DispatchContext::EditorFocused
        } else if self.grid_has_keys() {
            DispatchContext::GridFocused
        } else if self.versions_hold && self.versions_are_shown() {
            DispatchContext::VersionsFocused
        } else if self.graph_on_canvas() || focus == Some(PaneKey::new(OUTLINE)) {
            DispatchContext::ProtocolFocused
        } else {
            DispatchContext::CanvasFocused
        }
    }

    /// The key that performs `longname` where the keys are now, as its keycap
    /// reads.
    pub(super) fn keycap_of(&self, longname: &str) -> Option<String> {
        self.keycap_of_in(longname, self.dispatch_context())
    }

    /// The key that performs `longname` in `dispatch`, as its keycap reads,
    /// honouring [`Self::add_sources_takes_the_key_in`] so the ribbon, its
    /// refusal popovers and the status band's key reminder agree on `A`.
    pub(super) fn keycap_of_in(
        &self,
        longname: &str,
        dispatch: brightfield_keys::DispatchContext,
    ) -> Option<String> {
        let platform = brightfield_keys::KeyPlatform::host();
        let keycap = crate::ribbon::keycap_of(longname, dispatch, platform);
        let Some(token) = self.browser_binding else {
            return keycap;
        };
        let browser_keycap = brightfield_keys::keys_label(token, platform);
        let affected = longname == crate::protocol::OPEN_SOURCES_BROWSER
            || keycap.as_ref() == Some(&browser_keycap);
        if !affected || !self.add_sources_takes_the_key_in(dispatch) {
            return keycap;
        }
        if longname == crate::protocol::OPEN_SOURCES_BROWSER {
            Some(browser_keycap)
        } else {
            None
        }
    }

    /// Split the canvas, or close the pane without focus, if the registry's
    /// `split-canvas` keystroke is down this frame. Gated exactly as
    /// [`Self::home_key`] is. Where a split would change nothing the key is
    /// refused with Split's sentence, as its greyed row says it.
    pub(super) fn split_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self.split_binding.is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, SPLIT_CANVAS)
        {
            self.answered(SPLIT_CANVAS);
            self.split_canvas(ctx);
        }
    }

    /// Copy or export the chart under the pointer if the registry's
    /// `copy-chart-picture` or `export-chart-picture` keystroke is down this
    /// frame. Gated as [`Self::home_key`] is, and while a chart holds the canvas:
    /// the graph has no chart to picture.
    pub(super) fn picture_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if graph_on_canvas || self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        for (token, longname) in self.picture_bindings {
            if token.is_some_and(|t| consume_token(ctx, t)) && !self.refuse_key(ctx, longname) {
                self.answered(longname);
                self.chart_picture(ctx, longname);
            }
        }
    }

    /// Take back the last column kept from the shelf if the registry's `undo`
    /// keystroke is down this frame.
    ///
    /// Gated as [`Self::navigation_keys`] is: no overlay open, no widget
    /// holding the keyboard, the chart on the canvas and not the grid focused.
    /// With the band or its list holding the keys the shelf has taken the key
    /// already ([`Self::shelf_keys`]) and no `u` reaches here, so this is the
    /// `u` of a pane that holds the keys with the band at rest
    /// (`u_acts_with_the_band_at_rest`).
    pub(super) fn undo_key(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if graph_on_canvas
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.grid_has_focus()
        {
            return;
        }
        if self.undo_binding.is_some_and(|t| consume_token(ctx, t)) {
            // On a chart with nothing to take back `u` says why. This handler
            // also sees `u` on the model pane and a table's view, which are not
            // its own, so the refusal waits for a chart on the canvas.
            let on_chart = self
                .situation()
                .selected
                .contains(&brightfield_keys::Selected::Chart);
            if on_chart && self.refuse_key(ctx, crate::shelf::UNDO) {
                return;
            }
            self.answered(crate::shelf::UNDO);
            if self.shelf_undo() {
                ctx.request_repaint();
            }
        }
    }

    /// Perform whichever navigation verb's key is down this frame.
    ///
    /// Gated exactly as [`Self::home_key`] is — no overlay open, no widget
    /// holding the keyboard — plus the chart being the thing on the canvas,
    /// because a frame verb over the asset graph has no frame to move and its
    /// bare keys would shadow the graph's own grammar.
    ///
    /// And not while the grid holds focus: its arrows are the cursor's, and a
    /// zoom, axis-lock or reset typed at the table would move a chart the
    /// reader is not looking at.
    pub(super) fn navigation_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if graph_on_canvas
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.grid_has_focus()
        {
            return;
        }
        for (token, longname) in self.nav_bindings.clone() {
            if consume_token(ctx, token) {
                self.answered(longname);
                if navigation_verb(&mut self.charts.doc, longname) {
                    ctx.request_repaint();
                }
            }
        }
    }

    /// Whether the table's grid is the focused pane — the situation its key
    /// context, the registry's Grid, resolves in.
    fn grid_has_focus(&self) -> bool {
        self.ws().focus() == Some(PaneKey::new(DATA))
    }

    /// Whether the grid's keys are read: it has the focus, and the Versions panel, which a
    /// command or a press gives the keys without moving that focus, does not hold them.
    fn grid_has_keys(&self) -> bool {
        self.grid_has_focus() && !(self.versions_hold && self.versions_are_shown())
    }

    /// Move the grid's cursor for whichever of the grid's keys is down this
    /// frame.
    ///
    /// Gated as [`Self::navigation_keys`] is — the chart on the canvas, no
    /// overlay open, no widget holding the keyboard — and on the grid holding
    /// focus, which a press on one of its cells gives it. Each binding comes
    /// off the registry's Grid context ([`Self::grid_bindings`]), so the keys
    /// the help sheet lists for the grid are the keys that move it. A key is
    /// consumed whether or not the cursor could move, so a move off the
    /// table's edge does not fall through to a frame verb.
    ///
    /// A key that starts an operation goes to
    /// [`Self::start_operation_verb`], the filter's and the sort's with the
    /// rest. One that cannot start says what it needs on the status band.
    pub(super) fn grid_cursor_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if graph_on_canvas
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || !self.grid_has_keys()
        {
            return;
        }
        // A click on a label highlights none of it, but egui keeps a caret
        // there and would copy the whole label. A double click's word is
        // highlighted later in this frame.
        if ctx.input(|i| i.pointer.primary_clicked() && !i.modifiers.shift) {
            ctx.with_plugin(|labels: &mut egui::text_selection::LabelSelectionState| {
                labels.clear_selection();
            });
        }
        // A shifted or Control-Shift key before its bare or Control letter:
        // egui lets a held Shift the pattern does not name through, so a bare
        // `l` taken first would take the `shift-l` that limits rows.
        let mut bindings = self.grid_bindings.clone();
        bindings.sort_by_key(|(token, _)| {
            (
                !token.starts_with("cmd-"),
                !token.starts_with("ctrl-shift-"),
                !token.starts_with("ctrl-"),
                !token.starts_with("shift-"),
            )
        });
        for (token, longname) in bindings {
            // The keys that copy, or say what they need.
            if crate::grid_copy::COPY_VERBS.contains(&longname) {
                // Text highlighted in a label, such as why a preview was
                // refused, is what ⌘C copies while it is highlighted.
                if token == "cmd-c"
                    && ctx
                        .with_plugin(|labels: &mut egui::text_selection::LabelSelectionState| {
                            labels.has_selection()
                        })
                        .unwrap_or(false)
                {
                    continue;
                }
                if consume_token(ctx, token) && !self.refuse_key(ctx, longname) {
                    self.answered(longname);
                    self.copy_from_grid(ctx, longname);
                }
                continue;
            }
            // The keys that mark rows, on the same terms.
            if crate::row_marks::MARK_VERBS.contains(&longname) {
                if consume_token(ctx, token) && !self.refuse_key(ctx, longname) {
                    self.answered(longname);
                    self.mark_verb(ctx, longname);
                }
                continue;
            }
            // The check form's key opens the check form in the inspector.
            if longname == crate::check_form::ADD_CHECK_VERB {
                if self.took(ctx, token, longname) {
                    ctx.input_mut(|i| {
                        i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
                    });
                    self.start_check_form(ctx);
                    ctx.request_repaint();
                }
                continue;
            }
            // The derive-by-example form's key opens the example form in the inspector.
            if longname == crate::by_example::DERIVE_BY_EXAMPLE_VERB {
                if self.took(ctx, token, longname) {
                    ctx.input_mut(|i| {
                        i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
                    });
                    self.start_by_example_form(ctx);
                    ctx.request_repaint();
                }
                continue;
            }
            // An operation's key starts it, or says what it needs to start.
            if crate::operation_ui::by_verb(longname).is_some() {
                if self.took(ctx, token, longname) {
                    // The text the same keystroke made is the key's, not a field's: a shifted
                    // key makes its upper-case letter, so the frame's text goes whole.
                    ctx.input_mut(|i| {
                        i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
                    });
                    self.start_operation_verb(ctx, longname);
                    ctx.request_repaint();
                }
                continue;
            }
            // A built operator slot with a key binding starts its operator form.
            if crate::operator_ui::by_verb(longname).is_some() {
                if self.took(ctx, token, longname) {
                    ctx.input_mut(|i| {
                        i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
                    });
                    self.start_operator(longname, ctx);
                    ctx.request_repaint();
                }
                continue;
            }
            let Some(step) = crate::data_grid::CursorStep::of_verb(longname) else {
                continue;
            };
            if self.took(ctx, token, longname) && self.charts.doc.move_grid_cursor(step) {
                ctx.request_repaint();
            }
        }
    }

    /// **Enter and Esc for the field of the grid's foot row being edited**,
    /// ahead of every other handler of either key: Enter asks the band to
    /// apply the field's text as the grid's view and Esc puts the field back.
    /// Cmd+Enter keeps the text as Enter does, as it keeps a statement on the
    /// statement form, so the chord is the field's here and runs nothing.
    /// Both take the keyboard from the field. Esc has already taken it by the time this runs
    /// (egui lets go of the focused widget on Esc as the frame begins), which
    /// is why the keys are read here rather than in the field's own draw: a
    /// later handler would read the Esc as the window's.
    pub(super) fn grid_foot_keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        // Only a field that held the keyboard at the end of the last draw takes
        // them: one opened and not yet drawn, or drawn nowhere, leaves both
        // keys to the window.
        if self.overlay.is_some() || !self.charts.doc.grid_foot().holds_keys() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if let Some(field) = self.charts.doc.foot_cancel() {
                ctx.memory_mut(|m| m.surrender_focus(field.id()));
            }
            // The rail the key moved goes back as it stood: shut again if the
            // key opened it, and on the pane it was on.
            self.restore_rail_after_ask();
            ctx.request_repaint();
        } else if ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Enter)
                || i.consume_key(Modifiers::COMMAND, Key::Enter)
        }) && self.charts.doc.foot_press_enter()
        {
            // Applied by the band's draw, after the field has taken the
            // frame's own typing — see `ChartDoc::foot_press_enter`.
            ctx.request_repaint();
        }
    }

    /// Whether the ledger's Versions panel holds the keys and is drawn — the
    /// situation its key context, the registry's Versions, resolves in.
    ///
    /// A press in the panel gives it the keys and a press anywhere else takes
    /// them away ([`crate::versions::Versions::take_press`]), as a press does
    /// for the shelf. The rail's panes are not the dock's, so the workspace's
    /// focus record does not reach them.
    fn versions_has_focus(&mut self) -> bool {
        if let Some(inside) = self.charts.doc.versions_mut().take_press() {
            self.versions_hold = inside;
        }
        if !self.versions_hold {
            return false;
        }
        self.versions_are_shown()
    }

    /// Whether the console is open on the Versions panel and actually drawn on
    /// the current surface (the front door, Model view, and empty Protocols
    /// draw no console rail).
    pub(super) fn versions_are_shown(&self) -> bool {
        if self.front_door_is_live()
            || self.model.as_deref().is_some_and(super::ModelDoc::shown)
            || self.empty_protocol.is_some()
        {
            return false;
        }
        let ledger = arrangement::default_arrangement().expect_region(arrangement::LEDGER_RAIL);
        let panes = region_panes(ledger);
        !self.collapsed.contains(&ledger.id)
            && panes.get(self.ledger_panel.min(panes.len().saturating_sub(1)))
                == Some(&crate::versions::VERSIONS)
    }

    /// **Give the Versions panel its keys**: the cursor's row, the step back,
    /// and the way back to now.
    ///
    /// Gated as [`Self::grid_cursor_keys`] is — the chart on the canvas, no
    /// overlay open, no widget holding the keyboard — and on the panel holding
    /// focus, which a press in it gives it. Each binding comes off the
    /// registry's Versions context, so the keys the help sheet lists for the
    /// panel are the keys that act.
    ///
    /// - `j` and `k`, and the arrows, move the cursor a row and draw the chart
    ///   as the version it is on ([`crate::app::ChartDoc::move_version_cursor`]). They are
    ///   consumed whether or not the cursor could move, so a move off the
    ///   list's end does not fall through to a Workspace verb.
    /// - `Enter`, and a click on the Step back control the cursor's row drew,
    ///   step the chart back to that version as an unsaved edit
    ///   ([`crate::app::ChartDoc::step_back_to_cursor`]).
    /// - `Esc` draws the chart as it was before the cursor moved
    ///   ([`crate::app::ChartDoc::return_to_now`]).
    ///
    /// `Enter` and `Esc` are taken with the cursor on a row and left to the
    /// window's other handlers when the cursor is off the rows. **The panel letting go of the keys
    /// is the way back to now too**: the version drawn under the cursor is a
    /// preview of the panel's, and a chart left drawn as it with the keys gone
    /// elsewhere would take a shelf edit or a switch made to a spec Save does
    /// not write.
    pub(super) fn versions_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        let clicked = self.charts.doc.versions_mut().take_step_back_click();
        // Drain `take_press()` before inspecting `graph_on_canvas` so a click
        // inside the panel over the Graph does not leave `pressed_in` pending
        // to steal focus after switching to Grid
        // (`graph_versions_p_toggles_symmetrically_and_click_does_not_steal_grid_focus`).
        let focused = self.versions_has_focus();
        // The Protocol's versions need no chart on the canvas, so the keys act
        // over the graph too.
        let of_protocol = self.charts.doc.versions().lists_protocol();
        if graph_on_canvas && !of_protocol {
            if self.charts.doc.return_to_now() {
                self.rebind_shelf();
                ctx.request_repaint();
            }
            if !focused {
                self.versions_hold = false;
                return;
            }
            // Chart version cursor previews do not act over the Graph, but `p`
            // still switches back to the Protocol's versions while the panel
            // holds focus.
            if self.overlay.is_none() && !ctx.egui_wants_keyboard_input() {
                for (token, longname) in versions_bindings() {
                    if longname == crate::versions::OPEN_PROTOCOL_VERSIONS
                        && self.took(ctx, token, longname)
                    {
                        self.open_protocol_versions(ctx);
                        return;
                    }
                }
            }
            return;
        }
        if !focused {
            self.versions_hold = false;
            if self.charts.doc.return_to_now() {
                self.rebind_shelf();
                ctx.request_repaint();
            }
            return;
        }
        if of_protocol {
            if clicked {
                self.step_protocol_back(ctx);
            } else if self.overlay.is_none() && !ctx.egui_wants_keyboard_input() {
                self.protocol_versions_keys(ctx);
            }
            return;
        }
        self.charts.doc.protocol_confined =
            self.restricted.is_some() || self.held_untrusted().is_some();
        if clicked && self.charts.doc.step_back_to_cursor() {
            self.rebind_shelf();
            ctx.request_repaint();
        }
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        for (token, longname) in versions_bindings() {
            let on_row = self.charts.doc.versions().cursor().is_some();
            if longname == crate::versions::OPEN_PROTOCOL_VERSIONS {
                if self.took(ctx, token, longname) {
                    self.open_protocol_versions(ctx);
                    return;
                }
                continue;
            }
            let acted = match longname {
                "move-version-cursor-down" | "move-version-cursor-up" => {
                    self.took(ctx, token, longname)
                        && self
                            .charts
                            .doc
                            .move_version_cursor(longname == "move-version-cursor-down")
                }
                "step-back-to-version" => {
                    on_row
                        && consume_versions_token(ctx, token)
                        && self.note(longname)
                        && self.charts.doc.step_back_to_cursor()
                }
                "return-to-now" => {
                    on_row
                        && consume_versions_token(ctx, token)
                        && self.note(longname)
                        && self.charts.doc.return_to_now()
                }
                _ => false,
            };
            if acted {
                self.rebind_shelf();
                ctx.request_repaint();
            }
        }
    }

    /// [`Self::versions_keys`] over the Protocol's versions: the cursor leaves
    /// the canvas as it is, and Enter steps the Protocol back
    /// ([`Self::step_protocol_back`]).
    fn protocol_versions_keys(&mut self, ctx: &egui::Context) {
        for (token, longname) in versions_bindings() {
            let on_row = self.charts.doc.versions().cursor().is_some();
            let taken = match longname {
                "step-back-to-version" | "return-to-now" => {
                    on_row && consume_versions_token(ctx, token) && self.note(longname)
                }
                _ => self.took(ctx, token, longname),
            };
            if !taken {
                continue;
            }
            match longname {
                "step-back-to-version" => return self.step_protocol_back(ctx),
                "return-to-now" => self.charts.doc.versions_mut().clear_cursor(),
                crate::versions::OPEN_PROTOCOL_VERSIONS => {
                    self.open_protocol_versions(ctx);
                    return;
                }
                _ => {
                    let down = longname == "move-version-cursor-down";
                    self.charts.doc.versions_mut().move_cursor(down);
                }
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{consume_token, OverlayKeys};

    fn synthetic_events_for_token(token: &str) -> (egui::Modifiers, Vec<egui::Event>) {
        use egui::{Event, Key, Modifiers};
        let key_press = |key: Key, modifiers: Modifiers| {
            (
                modifiers,
                vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
            )
        };
        let letter = |c: char| {
            Key::from_name(&c.to_ascii_uppercase().to_string())
                .unwrap_or_else(|| panic!("no egui::Key for {c}"))
        };
        match token {
            "left" => key_press(Key::ArrowLeft, Modifiers::NONE),
            "right" => key_press(Key::ArrowRight, Modifiers::NONE),
            "up" => key_press(Key::ArrowUp, Modifiers::NONE),
            "down" => key_press(Key::ArrowDown, Modifiers::NONE),
            "-" => key_press(Key::Minus, Modifiers::NONE),
            "=" => key_press(Key::Equals, Modifiers::NONE),
            "[" => key_press(Key::OpenBracket, Modifiers::NONE),
            "]" => key_press(Key::CloseBracket, Modifiers::NONE),
            "," => key_press(Key::Comma, Modifiers::NONE),
            "&" | "|" | "*" | "1" | "2" | "3" | "4" | "5" => {
                (Modifiers::NONE, vec![Event::Text(token.to_string())])
            }
            "cmd-c" => key_press(Key::C, Modifiers::COMMAND),
            "cmd-shift-c" => key_press(Key::C, Modifiers::COMMAND | Modifiers::SHIFT),
            "cmd-alt-c" => key_press(Key::C, Modifiers::COMMAND | Modifiers::ALT),
            s if s.starts_with("ctrl-shift-") => {
                let c = s.chars().last().expect("letter");
                key_press(letter(c), Modifiers::CTRL | Modifiers::SHIFT)
            }
            s if s.starts_with("ctrl-") => {
                let c = s.chars().last().expect("letter");
                key_press(letter(c), Modifiers::CTRL)
            }
            s if s.starts_with("shift-") => {
                let c = s.chars().last().expect("letter");
                key_press(letter(c), Modifiers::SHIFT)
            }
            bare => {
                let c = bare.chars().next().expect("key");
                key_press(letter(c), Modifiers::NONE)
            }
        }
    }

    fn run_consume(modifiers: egui::Modifiers, events: Vec<egui::Event>, token: &str) -> bool {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            modifiers,
            events,
            ..Default::default()
        };
        let mut hit = false;
        let _ = ctx.run_ui(raw, |ui| {
            hit = consume_token(ui.ctx(), token);
        });
        hit
    }

    /// Check that `consume_token` answers each Grid keystroke declared in the
    /// registry or on any operation entry (`every_grid_keystroke_in_the_registry_is_consumed`).
    #[test]
    fn every_grid_keystroke_in_the_registry_is_consumed() {
        let mut grid_tokens = std::collections::BTreeSet::new();
        for verb in brightfield_keys::registry() {
            for spec in &verb.binding_specs {
                if spec.context == brightfield_keys::BindingContext::Grid {
                    grid_tokens.insert(spec.keystrokes);
                }
            }
        }
        for (_, verb) in brightfield_keys::operations::all_operation_entries() {
            for spec in &verb.binding_specs {
                if spec.context == brightfield_keys::BindingContext::Grid {
                    grid_tokens.insert(spec.keystrokes);
                }
            }
        }
        for token in grid_tokens {
            let (mods, events) = synthetic_events_for_token(token);
            assert!(
                run_consume(mods, events, token),
                "Grid token {token:?} was not consumed by consume_token"
            );
        }
    }

    /// Sending each map operation's Control-Shift chord as Linux and Windows
    /// report it (Control, Command and Shift held, Mac Cmd unset) consumes the
    /// operation's token and triggers no Global command; plain Cmd-O, Cmd-J
    /// and Cmd-N still trigger theirs.
    #[test]
    fn ctrl_shift_map_chords_do_not_trigger_global_cmd_commands() {
        use egui::{Event, Key, Modifiers};
        let non_mac_ctrl_shift = Modifiers {
            alt: false,
            ctrl: true,
            shift: true,
            mac_cmd: false,
            command: true,
        };
        let global_tokens: Vec<&str> = brightfield_keys::registry()
            .into_iter()
            .flat_map(|v| {
                v.binding_specs
                    .into_iter()
                    .filter(|b| b.context == brightfield_keys::BindingContext::Global)
                    .map(|b| b.keystrokes)
            })
            .collect();
        let chords = [
            ("ctrl-shift-g", Key::G),
            ("ctrl-shift-a", Key::A),
            ("ctrl-shift-f", Key::F),
            ("ctrl-shift-t", Key::T),
            ("ctrl-shift-o", Key::O),
            ("ctrl-shift-i", Key::I),
            ("ctrl-shift-k", Key::K),
            ("ctrl-shift-n", Key::N),
            ("ctrl-shift-w", Key::W),
            ("ctrl-shift-j", Key::J),
        ];
        for (token, key) in chords {
            let events = vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: non_mac_ctrl_shift,
            }];
            for &global in &global_tokens {
                assert!(
                    !run_consume(non_mac_ctrl_shift, events.clone(), global),
                    "Global {global:?} must not consume {token:?} on Linux/Windows"
                );
            }
            assert!(
                run_consume(non_mac_ctrl_shift, events, token),
                "{token:?} must be consumed on Linux/Windows"
            );
        }
        // Plain Cmd-O, Cmd-J and Cmd-N still work without Shift.
        for (token, key) in [("cmd-o", Key::O), ("cmd-j", Key::J), ("cmd-n", Key::N)] {
            let events = vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }];
            assert!(
                run_consume(Modifiers::COMMAND, events, token),
                "plain {token:?} must still be consumed"
            );
        }
    }

    /// The overlay openers are read off the registry, not invented here — if
    /// a binding moves in `brightfield-keys`, the shell follows it.
    #[test]
    fn the_overlay_keys_come_from_the_registry() {
        let keys = OverlayKeys::from_registry();
        let reg = brightfield_keys::registry();
        let primary = |name: &str| {
            reg.iter()
                .find(|v| v.longname == name)
                .and_then(brightfield_keys::VerbEntry::primary_key)
        };
        assert_eq!(keys.palette.first().copied(), primary("open-palette"));
        assert_eq!(keys.palette, ["space", "cmd-shift-p"]);
        assert_eq!(keys.help, primary("open-help"));
        assert_eq!(keys.jump, primary("focus-jump"));
        assert_eq!(keys.quick_open, primary("quick-open"));
        // …and every token an opener binds today is one `consume_token` can
        // map to a key, so none of them is silently unwired.
        let tokens = keys.palette.iter().copied().chain(
            [keys.help, keys.jump, keys.quick_open]
                .into_iter()
                .flatten(),
        );
        for token in tokens {
            assert!(
                matches!(token, "space" | "cmd-shift-p" | "/" | "?" | "cmd-p"),
                "registry token {token:?} has no key mapping in consume_token — \
                 the opener would be dead"
            );
        }
    }
}
