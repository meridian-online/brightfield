//! Token discipline: this crate may not spell colour or the box model as raw
//! literals. Colour belongs to the Meridian scales, spacing to the ladder, radii
//! to the radius ladder — all reached through `meridian-egui`/`meridian-design`,
//! never invented inline. This test greps the crate's own `src/` for the four
//! ways that drift creeps back:
//!
//! - `Color32::from_rgb(` — a colour built from raw channels rather than a token
//!   (the sanctioned boundary is `to_color32`, which uses `from_rgba_unmultiplied`
//!   and is not matched by this precise, paren-anchored needle);
//! - a six-hex literal (`0xRRGGBB`) — a hand-typed colour, which also catches
//!   the gpui-era `rgb(0x…)` spelling;
//! - a bare float in `add_space(` / `Margin::` / `inner_margin(` / `Vec2::splat(`
//!   — a hand-typed gap or margin where a spacing/radius token belongs;
//! - a hand-rolled overlay — `egui::Window` / `egui::Area` / `egui::Modal`
//!   constructed in this crate. Overlay chrome comes from `meridian-egui`'s
//!   one `ModalLayer` / `NotificationLayer` / `ToastLayer`, or it drifts:
//!   the audit behind the design system found one conceptual modal card
//!   re-declared at four widths with three escape hints. The layers
//!   themselves construct their `Area`s inside `meridian-egui`, where the
//!   treatment is singular; this crate has no business doing so.
//!
//! Load-bearing since the overlay increment: the shell now hosts a modal
//! slot, banners and toasts, all through the `meridian-egui` layers, and
//! this file is what keeps a second copy from creeping in beside them.
//!
//! Each rule has an allowlist, capped at five entries, and every entry must
//! carry a justification. The lists ship empty — the cap and the mandatory
//! reason are what stop the gate from quietly absorbing new drift.

use std::fs;
use std::path::{Path, PathBuf};

/// One sanctioned exception: `(path suffix, line substring, justification)`.
type Allow = (&'static str, &'static str, &'static str);

const COLOUR_ALLOW: &[Allow] = &[];
const HEX_ALLOW: &[Allow] = &[];
const FLOAT_ALLOW: &[Allow] = &[];
const OVERLAY_ALLOW: &[Allow] = &[
    (
        "src/chart_item.rs",
        r#"egui::Area::new(egui::Id::new("chart-hover-readout"))"#,
        "The hover readout is a non-interactable, non-dismissable multi-line panel \
         that follows the pointer. meridian-egui's Popover::show is dismissable \
         (consuming Escape from brushes, modals and the shelf while hovering a mark) \
         and interactable (stealing pointer hover when clamped near a viewport edge), \
         while Popover::show_reason is a fixed-240px single-string tooltip. This \
         readout takes its frame and shadow from chrome::overlay_frame and \
         Elevation::Overlay rather than inventing either. The entry is anchored to \
         this Area's id salt, so an unsanctioned hand-rolled overlay in this file is \
         still a violation \
         (a_second_hand_rolled_overlay_in_the_chart_pane_is_still_a_violation). \
         The standing fix is a non-interactable, non-dismissable pointer-anchored \
         layer in meridian-egui.",
    ),
    (
        "src/chart_item.rs",
        r#"egui::Area::new(egui::Id::new("chart-axis-tooltip"))"#,
        "The axis hover action tooltip is a non-interactable, non-dismissable \
         label-plus-key-chip card anchored outside the plot's data area. Like \
         chart-hover-readout, meridian-egui's Popover::show is dismissable and \
         interactable, while Popover::show_reason is fixed-240px plain text without \
         a key chip. This tooltip takes its frame and shadow from overlay_card_frame \
         (chrome::overlay_frame and Elevation::Overlay). The entry is anchored to \
         this Area's id salt, so an unsanctioned hand-rolled overlay in this file is \
         still a violation \
         (a_second_hand_rolled_overlay_in_the_chart_pane_is_still_a_violation).",
    ),
    (
        "src/shelf/card.rs",
        r#"egui::Area::new(egui::Id::new("shelf-column-card"))"#,
        "The shelf's column list is a card hung flush from a band cell (0px gap) \
         when the navigator rail is shut. meridian-egui's Popover::show opens with \
         a fixed SPACE_2 gap, unconditionally consumes Escape (conflicting with the \
         list's two-step query-clear Escape and any modal drawn after the shelf card), \
         and dismisses on pointer-down outside the anchor (whereas this card backs \
         out on click release including on its own anchor cell). It takes its frame \
         from chrome::overlay_frame and Elevation::Overlay \
         (shelf::floating_card_frame) rather than inventing either. The entry is \
         anchored to this Area's id salt, so a second hand-rolled overlay in this \
         file is still a violation \
         (a_second_hand_rolled_overlay_in_the_shelf_is_still_a_violation).",
    ),
    (
        "src/typed_card.rs",
        r#"egui::Area::new(egui::Id::new(STATEMENT_CARD_ID))"#,
        "The chart palette's statement form, the Area whose id is \
         STATEMENT_CARD_ID (bf-overlay-statement). It is drawn without a scrim so \
         the grid preview beside it stays readable and live while the statement \
         is typed, and ModalLayer always lays a scrim over the page. Its card \
         is meridian-egui's own overlay_frame, so the chrome is the one modal \
         treatment and only the scrim is left out. The entry is anchored to that \
         id, so a second hand-rolled overlay in this file is still a violation \
         (a_second_hand_rolled_overlay_beside_the_statement_form_is_still_a_violation).",
    ),
    (
        "src/ask_grant.rs",
        r#"egui::Area::new(egui::Id::new(NATIVE_FOLDER_SHEET_MODAL_ID))"#,
        "An invisible full-viewport hit blocker registered at Order::Foreground \
         while a native macOS folder-grant or Protocols-folder sheet is active. \
         It draws no overlay chrome at all: meridian-egui's ModalLayer always \
         paints a scrim and card and dismisses on outside click, which conflicts \
         with an OS sheet that owns the window. The entry is anchored to \
         NATIVE_FOLDER_SHEET_MODAL_ID, so a second hand-rolled overlay in this \
         file is still a violation \
         (a_second_hand_rolled_overlay_in_ask_grant_is_still_a_violation).",
    ),
];

/// Call fragments that construct a floating layer by hand. `egui::Modal` has
/// no paren anchor because `Modal::new(egui::Id…)` is exactly the call the
/// `meridian-egui` layer makes — the needle here is this *crate* naming the
/// type at all.
const OVERLAY_NEEDLES: &[&str] = &["egui::Window::new", "egui::Area::new", "egui::Modal"];

/// Call fragments after which a bare float is a hand-typed box-model value.
const FLOAT_CALLS: &[&str] = &["add_space(", "Margin::", "inner_margin(", "Vec2::splat("];

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("src/ is readable") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// A source file's path as the scan and the allowlists name it: from the
/// crate's folder, with `/` between its parts.
fn rel_of(manifest: &str, file: &Path) -> String {
    file.strip_prefix(manifest)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

/// `src/window.rs` and each file under `src/window/`, as [`rel_of`] names
/// them: the files the window's code is in.
fn window_family() -> Vec<String> {
    let manifest = env!("CARGO_MANIFEST_DIR");
    let mut files = vec![Path::new(manifest).join("src/window.rs")];
    rs_files(&Path::new(manifest).join("src/window"), &mut files);
    let family: Vec<String> = files.iter().map(|file| rel_of(manifest, file)).collect();
    assert!(
        family.len() > 1 && family.iter().any(|rel| rel == "src/window.rs"),
        "found no window modules under {manifest}/src/window: {family:?}"
    );
    family
}

/// `src/shelf.rs` and each file under `src/shelf/`, as [`rel_of`] names
/// them: the files the shelf's code is in.
fn shelf_family() -> Vec<String> {
    let manifest = env!("CARGO_MANIFEST_DIR");
    let mut files = vec![Path::new(manifest).join("src/shelf.rs")];
    rs_files(&Path::new(manifest).join("src/shelf"), &mut files);
    let family: Vec<String> = files.iter().map(|file| rel_of(manifest, file)).collect();
    assert!(
        family.len() > 1 && family.iter().any(|rel| rel == "src/shelf.rs"),
        "found no shelf modules under {manifest}/src/shelf: {family:?}"
    );
    family
}

fn is_hex(b: u8) -> bool {
    b.is_ascii_hexdigit()
}

/// The first `0x` followed by *exactly* six hex digits (a `0xRRGGBB` colour),
/// returned as the matched slice. `0xff`, `0x1234_5678` and longer runs do not
/// match — this is a colour needle, not a "no hex anywhere" rule.
fn six_hex(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'0' && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
            let start = i + 2;
            let mut j = start;
            while j < bytes.len() && is_hex(bytes[j]) {
                j += 1;
            }
            if j - start == 6 {
                return Some(&line[i..j]);
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    None
}

/// Whether `s` contains a bare float literal (`<digits>.<digits>`) not attached
/// to an identifier or path (so `SPACE_4` and `foo.bar` do not count, `6.0`
/// does). `s` is the slice starting at a call fragment, so a float before the
/// call on the same line is not considered.
fn has_bare_float(s: &str) -> bool {
    let b = s.as_bytes();
    for i in 0..b.len() {
        if b[i].is_ascii_digit() {
            // Must start a float: the char before is a boundary (not part of an
            // identifier, a path, or a preceding number).
            let boundary = i == 0
                || !matches!(b[i - 1], b'_' | b'.' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z');
            if !boundary {
                continue;
            }
            let mut j = i;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j < b.len() && b[j] == b'.' && j + 1 < b.len() && b[j + 1].is_ascii_digit() {
                return true;
            }
        }
    }
    false
}

fn allowed(allow: &[Allow], rel: &str, line: &str) -> bool {
    allow
        .iter()
        .any(|(suffix, needle, _why)| rel.ends_with(suffix) && line.contains(needle))
}

#[test]
fn allowlists_stay_small_and_justified() {
    for (name, list) in [
        ("COLOUR_ALLOW", COLOUR_ALLOW),
        ("HEX_ALLOW", HEX_ALLOW),
        ("FLOAT_ALLOW", FLOAT_ALLOW),
        ("OVERLAY_ALLOW", OVERLAY_ALLOW),
    ] {
        assert!(list.len() <= 5, "{name} exceeds the five-entry cap");
        for (suffix, needle, why) in list {
            assert!(
                !why.trim().is_empty(),
                "{name} entry {suffix}/{needle} carries no justification"
            );
        }
    }
}

/// **Each sanctioned chart-pane overlay is sanctioned by its id, not by its file.**
///
/// An allowlist entry is a hole in a gate, and a hole the width of a file is a
/// different thing from a hole the width of one call. `OVERLAY_ALLOW`'s entries
/// for `src/chart_item.rs` name each overlay's own id salt (`chart-hover-readout`
/// and `chart-axis-tooltip`), so this asks the matcher directly: both sanctioned
/// lines pass, and the same construction in the same file under a different id
/// does not.
///
/// Written because the entries' justifications claim exactly this, and a
/// justification nothing checks is a sentence.
#[test]
fn a_second_hand_rolled_overlay_in_the_chart_pane_is_still_a_violation() {
    for sanctioned in [
        r#"        egui::Area::new(egui::Id::new("chart-hover-readout"))"#,
        r#"        egui::Area::new(egui::Id::new("chart-axis-tooltip"))"#,
    ] {
        assert!(
            allowed(OVERLAY_ALLOW, "src/chart_item.rs", sanctioned),
            "the sanctioned chart overlay `{sanctioned}` is not matched by the entry \
             that exists for it — the gate is red on the line it was widened for"
        );
        assert!(
            !allowed(OVERLAY_ALLOW, "src/inspector.rs", sanctioned),
            "the allowlist admits `{sanctioned}` in another file"
        );
    }
    for other in [
        r#"        egui::Area::new(egui::Id::new("chart-second-overlay"))"#,
        r#"        egui::Window::new("chart-hover-readout")"#,
        r#"        egui::Window::new("chart-axis-tooltip")"#,
        r#"        let m = egui::Modal::new(egui::Id::new("chart-hover-readout"));"#,
        r#"        let m = egui::Modal::new(egui::Id::new("chart-axis-tooltip"));"#,
    ] {
        assert!(
            !allowed(OVERLAY_ALLOW, "src/chart_item.rs", other),
            "the allowlist admits `{other}` — the entry is wider than the \
             sanctioned calls it was written for"
        );
    }
}

/// **The shelf's card is sanctioned by its id, as the hover readout is.**
///
/// The second entry's justification claims it is as narrow as the first: this
/// asks the matcher directly, so the claim is checked and not only written.
#[test]
fn a_second_hand_rolled_overlay_in_the_shelf_is_still_a_violation() {
    let sanctioned = r#"        egui::Area::new(egui::Id::new("shelf-column-card"))"#;
    assert!(
        allowed(OVERLAY_ALLOW, "src/shelf/card.rs", sanctioned),
        "the shelf card's own Area is not matched by the entry that exists for it"
    );
    for other in [
        r#"        egui::Area::new(egui::Id::new("shelf-second-card"))"#,
        r#"        egui::Window::new("shelf-column-card")"#,
        r#"        let m = egui::Modal::new(egui::Id::new("shelf-column-card"));"#,
    ] {
        assert!(
            !allowed(OVERLAY_ALLOW, "src/shelf/card.rs", other),
            "the allowlist admits `{other}` in the shelf card — the entry is wider \
             than the one call it was written for"
        );
    }
    for rel in shelf_family() {
        if rel == "src/shelf/card.rs" {
            continue;
        }
        assert!(
            !allowed(OVERLAY_ALLOW, &rel, sanctioned),
            "the allowlist admits the card's line in another shelf module, {rel}"
        );
    }
    for rel in window_family() {
        assert!(
            !allowed(OVERLAY_ALLOW, &rel, sanctioned),
            "the allowlist admits the card's line in another file, {rel}"
        );
    }
}

/// **The statement form is sanctioned by its id, as the shelf's card is.**
#[test]
fn a_second_hand_rolled_overlay_beside_the_statement_form_is_still_a_violation() {
    let sanctioned = r#"        let shown = egui::Area::new(egui::Id::new(STATEMENT_CARD_ID))"#;
    assert!(
        allowed(OVERLAY_ALLOW, "src/typed_card.rs", sanctioned),
        "the statement form's own Area is not matched by the entry that exists for it"
    );
    for other in [
        r#"        egui::Area::new(egui::Id::new("bf-overlay-statement-2"))"#,
        r#"        egui::Area::new(id)"#,
        r#"        egui::Window::new(STATEMENT_CARD_ID)"#,
        r#"        let m = egui::Modal::new(egui::Id::new(STATEMENT_CARD_ID));"#,
    ] {
        assert!(
            !allowed(OVERLAY_ALLOW, "src/typed_card.rs", other),
            "the allowlist admits `{other}` beside the statement form — the entry \
             is wider than the one call it was written for"
        );
    }
    for rel in window_family() {
        assert!(
            !allowed(OVERLAY_ALLOW, &rel, sanctioned),
            "the allowlist admits the form's line in another file, {rel}"
        );
    }
}

/// **The native folder-sheet hit blocker is sanctioned by its id, not by its file.**
#[test]
fn a_second_hand_rolled_overlay_in_ask_grant_is_still_a_violation() {
    let sanctioned =
        r#"    let area = egui::Area::new(egui::Id::new(NATIVE_FOLDER_SHEET_MODAL_ID))"#;
    assert!(
        allowed(OVERLAY_ALLOW, "src/ask_grant.rs", sanctioned),
        "the native folder-sheet blocker's own Area is not matched by the entry that exists for it"
    );
    for other in [
        r#"    let area = egui::Area::new(egui::Id::new("bf-other-grant-overlay"))"#,
        r#"    let area = egui::Area::new(id)"#,
        r#"    egui::Window::new(NATIVE_FOLDER_SHEET_MODAL_ID)"#,
        r#"    let m = egui::Modal::new(egui::Id::new(NATIVE_FOLDER_SHEET_MODAL_ID));"#,
    ] {
        assert!(
            !allowed(OVERLAY_ALLOW, "src/ask_grant.rs", other),
            "the allowlist admits `{other}` in ask_grant — the entry is wider than the one call \
             it was written for"
        );
    }
    for rel in window_family() {
        assert!(
            !allowed(OVERLAY_ALLOW, &rel, sanctioned),
            "the allowlist admits the blocker's line in another file, {rel}"
        );
    }
}

/// **The window's files have no sanctioned hand-rolled overlay.** The sources browser sheet moved
/// onto `meridian-egui`'s `ModalLayer` (`ModalWidth::Sheet`), and the restricted-Protocol trust
/// band and missing-pack band moved inline into the canvas (with the folder list in
/// `Popover::show`). This asks two things of `src/window.rs` and of the files under
/// `src/window/`, since the window's code is in those files: that `OVERLAY_ALLOW` has no entry
/// whose path suffix is one of them, and that it admits neither the retired sheet and band nor
/// two constructions like them there.
#[test]
fn the_window_files_allow_no_hand_rolled_overlays() {
    for rel in window_family() {
        for (suffix, needle, _why) in OVERLAY_ALLOW {
            assert!(
                !rel.ends_with(suffix),
                "the allowlist has an entry for {rel} (`{needle}`), and the window's files \
                 have no sanctioned hand-rolled overlay"
            );
        }
        for line in [
            r#"                let shown = egui::Modal::new(egui::Id::new("bf-overlay-sources-browser"))"#,
            r#"    egui::Area::new(egui::Id::new("bf-restricted-band"))"#,
            r#"                let shown = egui::Modal::new(egui::Id::new("bf-overlay-other-sheet"))"#,
            r#"    egui::Window::new("bf-restricted-band")"#,
        ] {
            assert!(
                !allowed(OVERLAY_ALLOW, &rel, line),
                "the allowlist still admits `{line}` in {rel} after migration onto meridian-egui"
            );
        }
    }
}

#[test]
fn the_shell_spells_no_colour_or_box_model_as_a_raw_literal() {
    let manifest = env!("CARGO_MANIFEST_DIR");
    let src = Path::new(manifest).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    assert!(
        !files.is_empty(),
        "found no src/ files to scan under {manifest}"
    );

    let mut violations = Vec::new();
    for file in &files {
        let rel = rel_of(manifest, file);
        let text = fs::read_to_string(file).expect("source file is UTF-8");
        for (n, line) in text.lines().enumerate() {
            // Token discipline governs code, not prose. A comment that *names* a
            // forbidden pattern — a doc comment describing the `add_space(6.0)`
            // calls it removed, say — is documentation, not a hand-typed
            // literal, and must not trip the gate.
            if line.trim_start().starts_with("//") {
                continue;
            }
            let loc = format!("{rel}:{}", n + 1);
            if line.contains("Color32::from_rgb(") && !allowed(COLOUR_ALLOW, &rel, line) {
                violations.push(format!(
                    "{loc}: `Color32::from_rgb(` — colour is a token, not raw channels"
                ));
            }
            if let Some(hex) = six_hex(line) {
                if !allowed(HEX_ALLOW, &rel, line) {
                    violations.push(format!("{loc}: six-hex colour literal `{hex}`"));
                }
            }
            for call in FLOAT_CALLS {
                if let Some(idx) = line.find(call) {
                    if has_bare_float(&line[idx..]) && !allowed(FLOAT_ALLOW, &rel, line) {
                        violations.push(format!(
                            "{loc}: bare float in `{call}` — use a spacing/radius token"
                        ));
                    }
                }
            }
            for needle in OVERLAY_NEEDLES {
                if line.contains(needle) && !allowed(OVERLAY_ALLOW, &rel, line) {
                    violations.push(format!(
                        "{loc}: `{needle}` — overlay chrome comes from meridian-egui's \
                         ModalLayer/NotificationLayer/ToastLayer, never hand-rolled here"
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "token-discipline violations ({}):\n{}",
        violations.len(),
        violations.join("\n")
    );
}
