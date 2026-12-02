//! Framework-free semantic layer for the selection-first keyboard grammar.
//!
//! Scope is where focus sits on the ComponentPath tree; a bare argumentless verb
//! acts on the focused node; a fuzzy Space palette carries discoverability so
//! single keys stay terse. This crate is the framework-FREE half of that
//! grammar — the command registry, focus state machine, path↔plot resolver,
//! scope resolver, palette filter, Esc ladder, and dispatch-resolution
//! projection all live here as plain data and state machines. "Could this run
//! headless? yes" — enforced by construction: this crate has NO UI-framework
//! dependency. The windowed shell (`brightfield-shell`) adapts a
//! [`BindingSpec`] into its own key handling and these decisions into views;
//! nothing here knows about the framework.
//!
//! Verification split: everything here is headless-unit-tested (verifies:
//! capability). The live windowed wiring that consumes it is verified by the
//! shell's scripted-keystroke capture tier and on-device eyeballs.

pub mod activity;
pub mod altitude;
pub mod availability;
pub mod dispatch;
pub mod esc;
pub mod focus;
pub mod fuzzy;
pub mod keystroke;
pub mod menus;
pub mod operations;
pub mod palette;
pub mod places;
pub mod registry;
pub mod ribbon;
pub mod scope;

pub use altitude::Altitude;
pub use availability::{
    availability, availability_named, sentence, sentence_named, Availability, ColumnKind,
    Condition, CursorColumn, Grant, Need, Requirement, Selected, Situation,
};
pub use dispatch::{fires, resolution_table, DispatchContext, ResolutionTable};
pub use esc::{esc_action, EscAction, EscState};
pub use focus::{focus_jump_candidates, FocusNode, FocusState, FocusTree, JumpCandidate, NodeKind};
pub use keystroke::{keys_label, parse_keystrokes, KeyPlatform, Keystroke, KEY_NAMES};
pub use menus::{item_title, items_without_native, menu_bar, Menu, MenuItem, NativeItem};
pub use palette::{
    palette_filter, rank_verb, sort_ranked, unix_now_secs, Frecency, PaletteCandidate,
};
pub use registry::{
    help_sheet, keymap_bindings, palette_corpus, registry, BindingContext, BindingSpec, BoundKey,
    CommandTier, Drives, HelpRow, PaletteEntry, ReservedReason, Scores, VerbEntry, VerbStatus,
};
pub use scope::{bare_applicable, resolve_scope, RejectReason, ScopeContext, ScopeResolution};

#[cfg(test)]
mod tests {
    //! Cross-module wiring tests (shared predicate; producers feed each other).
    use super::*;

    #[test]
    fn bare_resolver_and_palette_share_one_altitude_predicate() {
        // The verbs a bare key FIRES at an altitude equal the verbs the palette
        // ENABLES there (enabled = not-reserved, applicable) — one predicate.
        let reg = registry();
        let frecency = Frecency::new();
        for altitude in [Altitude::Dashboard, Altitude::View] {
            let bare_fires: std::collections::HashSet<&str> = reg
                .iter()
                .filter(|v| bare_applicable(v, altitude))
                .map(|v| v.longname)
                .collect();
            let palette_enables: std::collections::HashSet<&str> =
                palette_filter(&reg, altitude, "", &frecency, 0, None)
                    .into_iter()
                    .filter(|c| c.enabled)
                    .map(|c| c.longname)
                    .collect();
            assert_eq!(
                bare_fires, palette_enables,
                "predicate diverged at {altitude:?}"
            );
        }
    }

    #[test]
    fn kbg_registry_is_the_sole_input_to_every_producer() {
        // Smoke: the three producers + the resolution table all derive from one registry().
        let reg = registry();
        let _keys = keymap_bindings(&reg);
        let _corpus = palette_corpus(&reg);
        let _help = help_sheet(&reg);
        let table = resolution_table(&keymap_bindings(&reg));
        assert_eq!(table.rows().len(), keymap_bindings(&reg).len());
    }
}
