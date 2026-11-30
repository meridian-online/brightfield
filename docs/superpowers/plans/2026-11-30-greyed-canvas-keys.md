# Greyed canvas keys say why Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A canvas key whose own view is on the canvas but whose declared need is missing refuses through `MeridianApp::refuse_key`, as a Global key does.

**Architecture:** Three key handlers in `crates/brightfield-shell/src/window.rs` (`model_keys`, `undo_key`, and `set-channel`'s entry in `shelf_keys`) call `refuse_key` before they answer or perform. `model_keys` and the shelf's branch are already gated on their own view. `undo_key` is not, since it only skips the graph, so its refusal is gated on a chart holding the canvas.

**Tech Stack:** Rust, egui, the shell's scene-driven tests (`tests/support/scenes.rs`).

**Spec:** `docs/superpowers/specs/2026-11-30-greyed-canvas-keys-design.md`

## Global Constraints

- A refused key performs nothing and is not recorded in `keys_answered`.
- A refusal that isn't a declared need, such as "orders is not folded into another table", stays an Error toast from `report_model_dispatch`.
- `Esc` with nothing selected stays silent.
- No private planning identifiers in code, comments or commit messages.

## Review Focus

- A model key pressed while a text field holds the keyboard: `model_keys` already returns early, so no sentence should appear.
- `u` while the shelf band holds the keys: `shelf_keys` takes it first and `undo_key` never sees it. This plan doesn't change that path.
- A model key pressed with the graph on the canvas: `model_keys` returns early because the pane isn't shown. The over-the-graph test in Task 1 covers this.
- Two reshape keys in one frame: each one is refused or performed on its own.

---

### Task 1: Canvas keys refuse on their own view

**Files:**
- Modify: `crates/brightfield-shell/src/window.rs` (`model_keys` near line 11421, `undo_key` near line 10547, the `shelf_entry_key` branch in `shelf_keys` near line 10725)
- Test: `crates/brightfield-shell/tests/ribbon.rs`
- Modify: `docs/ribbon.md` (the "Only Global keys are refused this way" ruling)

**Interfaces:**
- Consumes: `MeridianApp::refuse_key(&mut self, ctx, longname: &'static str) -> bool`, which answers `true` when it refused. Also `crate::model_pane::RESHAPE_VERBS` and `crate::shelf::UNDO`.

- [ ] **Step 1: Write the failing tests in `tests/ribbon.rs`**

  - `every_model_key_with_nothing_picked_says_its_sentence`: for each verb in `brightfield_shell::model_pane::RESHAPE_VERBS` that has a Workspace binding, set up `scenes::scene_for(verb, BindingContext::Workspace)`, then set `win.app.model_pane_mut().unwrap().focus.selected = None` and `win.settle()`. Take `sentence = missing(&win, verb)`, run `scenes::hold_keys`, and press the binding. Assert `!win.answered.contains(&verb)` and `on_screen(&win, &sentence)`. Assert the sweep ran more than zero keys.
  - `undo_with_nothing_to_take_back_says_its_sentence`: in `scenes::live_chart("crossfilter.yaml")`, run `hold_keys(Workspace, "undo")`, take `sentence = missing(&win, "undo")`, and press `"u"`. Assert it isn't answered and the sentence is on screen.
  - `a_canvas_key_over_another_view_says_nothing`: in `scenes::data_file()`, run `win.graph_to_canvas()`, then press `"u"` and then `"y"`. After each press, assert `win.app.ribbon_reason().is_none()` and that neither sentence for `undo` nor for `keep-join` is on screen.

  - In `a_canvas_key_over_another_view_says_nothing`, also press `"u"` on the model pane (`scenes::scene_for("keep-join", BindingContext::Workspace)`) and assert no reason opens and `undo`'s sentence is not on screen.

- [ ] **Step 2: Run them and check the first two fail**

  Run: `cargo test -p brightfield-shell --test ribbon -- model_key undo_with canvas_key_over`
  Expected: the first two fail, since the model keys put up an Error toast and record themselves as answered, and `u` records itself as answered. The third passes.

- [ ] **Step 3: Implement**

  - `model_keys`: for each pressed `longname`, `if self.refuse_key(ctx, longname) { continue; }` before `answered` and `perform_model_verb`.
  - `undo_key`: once the binding is consumed, `if self.situation().selected.contains(&Selected::Chart) && self.refuse_key(ctx, crate::shelf::UNDO) { return; }` before `answered`; off a chart `u` keeps today's behaviour.
  - `set-channel`: check whether a chart that holds the keys can have no band drawn. If it can, refuse `"set-channel"` on its key there. If it can't, the key is never greyed on its own view: leave the branch as it is and say so in the commit message.

- [ ] **Step 4: Run the tests and the sweeps that touch these keys**

  Run: `cargo test -p brightfield-shell --test ribbon` and `cargo test -p brightfield-shell --test model_reshape`, then `cargo xtask ci --step fmt` and `cargo xtask ci --step clippy`.
  Expected: all pass.

- [ ] **Step 5: Change the ruling in `docs/ribbon.md`**

  Replace the "Only Global keys are refused this way" bullet with a statement in "How a greyed command says why": a canvas key refuses the same way when its own view is on the canvas and only its pick or condition is missing. Over another view it stays silent and passes on, for the reason the old bullet gave. Mention that `Esc` stays silent and why. Move it out of "Rulings made in the build" into the main section, since Hugh made the ruling.

- [ ] **Step 6: Commit, then run `cargo xtask ci --step comment-citations`**
