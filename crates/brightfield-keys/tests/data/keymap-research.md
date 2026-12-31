# Keymap ergonomics research — digest

Derived by a 12-agent workflow (study → synthesize → 3× adversarial critique → reconcile). Visual
cheat-sheet in `keymap-candidate.html` (artifact:
https://claude.ai/code/artifact/8a9181d3-36e8-4bd0-903b-c80a8d6157e7). Full workflow output lives in
the session transcript, not the repo.

> **v1 scope note (added after the /orb:spec adversarial review).** The candidate below is the full
> scored design and stays the source of truth for *bindings and rationale*. But the review found the
> cross-filter verbs `f` / `g f` / `t` have **no keyboard predicate source** on shipped code
> (`propagate_selection` needs a pointer-derived `Predicate`), so **v1 DEFERS `f` / `g f` / `t`** — and
> with them the `g`-prefix wiring, which-key, and pending-prefix handling (their first live use ships
> with the deferred keyboard data-target). The **mark-altitude floor is CUT** (v1 focus = dashboard→view).
> `c` = set-colour-scheme becomes **`c` = cycle-colour-scheme** on the focused view's sequential-scheme
> marks (transient). The `g`-broadcast *mechanism* stays implemented + unit-tested in the resolver.
> A second pass (`/orb:review-spec`) then **confirmed `/` (focus-jump = jump-to-component, per row
> below) and `?` (help overlay) stay in v1** — wired in the spec, resolving a scope gap where
> they were scored v1 here but neither built nor deferred in the spec. See `spec.yaml` (v1.2) for the
> ratified v1 boundary.

## v1 shipped-binding provenance

Every key bound in the shipped registry (`brightfield-keys`) traces to a row here — no key is bound by
taste. The mechanical cross-ref `brightfield_keys::registry()` bound-longnames ↔ this table is asserted
by the provenance test; scores mirror `VerbEntry.scores` (frequency / mnemonic / convention,
1–5, with a motor-cost note).

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `dive-in` | `l` · `enter` | 5 / 4 / 5 | home-row `l` = right/in (ranger, miller-columns) |
| `pop-out` | `h` · `q` | 5 / 4 / 5 | home-row `h` = left/out (ranger, miller-columns) |
| `focus-next-sibling` | `j` · `tab` | 5 / 4 / 5 | home-row `j` = down/next (vim) |
| `focus-prev-sibling` | `k` · `shift-tab` | 5 / 4 / 5 | home-row `k` = up/prev (vim) |
| `toggle-focus` | `cmd-e` | 3 / 3 / 3 | cmd-e = editor swap; free of gpui-component Input's chord set |
| `focus-jump` | `/` | 3 / 4 / 5 | `/` = search/jump (vim, less) — jumps focus to a component |
| `open-palette` | `space` · `cmd-shift-p` | 5 / 5 / 5 | space = palette (helix, which-key); cmd-shift-p global twin (VS Code) |
| `open-help` | `?` | 2 / 4 / 5 | `?` = help (near-universal convention) |
| `clear-selection` | `escape` | 4 / 4 / 5 | esc = cancel/clear (universal); terminal rung of the Esc ladder |
| `reload-spec` | `cmd-r` | 2 / 4 / 4 | cmd-r = reload (browser); bare `r` NOT bound (dirty-guard) |
| `reload-data` | `cmd-shift-r` | 1 / 4 / 5 | cmd-shift-r = hard reload (browser convention); distinct chord from cmd-r's spec reload, since this re-reads the DATA file rather than the YAML |
| `open-home` | `cmd-shift-h` | 3 / 5 / 4 | cmd-shift-h = home; free of the editor chord set; keeps your place under Continue |
| `open` | `cmd-o` | 3 / 5 / 5 | cmd-o = open (universal Mac convention); global, so it reaches from any pane and a focused text field, where no field reads the chord; raises the door's Open picker |
| `new-protocol` | `cmd-n` | 2 / 5 / 5 | cmd-n = new (universal Mac convention); global, so it reaches from any pane and a focused text field, where no field reads the chord; asks where to make the Protocol, then makes an empty one there |
| `open-preferences` | `cmd-,` | 1 / 3 / 5 | cmd-, = preferences (universal Mac convention); global, so it reaches from any pane and a focused text field, where no field reads the chord; opens the sheet where the Protocols folder is chosen |
| `quit` | `cmd-q` | 2 / 5 / 5 | cmd-q = quit (universal Mac convention); global, asks the close question over a draft |
| `toggle-presentation` | `p` | 2 / 3 / 3 | `p` = present (shipped fixed point) |
| `save-spec` | `cmd-s` | 3 / 5 / 5 | cmd-s = save (universal; shipped, editor-scoped) |
| `save-protocol` | `cmd-s` | 4 / 5 / 5 | cmd-s = save (universal Mac convention); global, so it saves the Protocol from any pane and from a text field that does not read the chord; the editor's `save-spec` layers over it while the editor holds the keys, saving the buffer and then raising this |
| `rename-protocol` | `f2` | 1 / 2 / 4 | f2 = rename (Windows Explorer, VS Code, most file managers); global, since no text field reads a function key; opens the title band's name field, or a hovered front-door row's; cmd-r, the other candidate, is `reload-spec`'s |
| `untrust-protocol` | `cmd-shift-u` | 1 / 3 / 2 | cmd-shift-u = untrust; no app convention exists for taking trust away, so a three-key chord nobody presses by accident; global, as `rename-protocol` is; takes the open Protocol's own trust record away and opens it again restricted, which the restricted band's Trust undoes |
| `run-protocol` | `cmd-enter` | 3 / 3 / 5 | cmd-enter = run (notebook cells, SQL consoles); `cmd-r` is `reload-spec`'s, so the run takes the other run convention; global, so it reaches from the canvas as well as the ledger strip's Run control |
| `copy-chart-picture` | `cmd-shift-c` | 2 / 4 / 4 | cmd-shift-c = copy as PNG (Figma); `cmd-c` stays the text fields' copy; global, as `export-chart-picture` is |
| `export-chart-picture` | `cmd-shift-e` | 2 / 5 / 4 | cmd-shift-e = export (Figma's export chord); `cmd-e` is `toggle-focus`'s; global, so it reaches the chart under the pointer from any pane |
| `share` | `cmd-alt-s` | 2 / 4 / 2 | cmd-alt-s = share; no common convention binds Share, `cmd-s` is `save-protocol`'s and `cmd-shift-s` stays the platform's Save As; global, as `run-protocol` is, so it opens the Share menu from any pane |
| `cycle-colour-scheme` | `c` | 3 / 5 / 3 | `c` = colour (mnemonic); view-scoped, transient preview |
| `toggle-outline-rail` | `cmd-b` | 4 / 2 / 5 | cmd-b = the left dock (Zed `workspace::ToggleLeftDock`, VS Code `toggleSidebarVisibility`); round-trip focus, never a numeric |
| `cycle-spine-width` | `cmd-shift-b` | 4 / 3 / 4 | ⇧⌘B = Shift over ⌘B's left-rail key: cycles the spine between thin marks, the step list, and the graph |
| `toggle-inspector-rail` | `cmd-alt-b` | 3 / 3 / 4 | cmd-b is the left rail, so ⌘⌥B is the right one, as VS Code's secondary side bar is ⌘⌥B: hides the inspector and brings it back |
| `split-canvas` | `cmd-\` | 3 / 4 / 5 | ⌘\ splits an editor in two in VS Code and Zed: splits the canvas into the node in focus and its other activity, and closes the pane without focus |
| `toggle-console` | `cmd-j` | 4 / 2 / 5 | ⌘J is the bottom panel in VS Code and Zed: opens the console and puts it away to its one line |
| `open-run-log` | `cmd-shift-l` | 3 / 4 / 2 | L for log: opens the console on the run log |
| `open-run-quality` | `cmd-shift-m` | 3 / 2 / 5 | ⇧⌘M is Problems in VS Code: opens the console on the last run's problems |
| `open-chart-versions` | `cmd-shift-y` | 2 / 2 / 3 | ⌘Y is history in Safari and Chrome, and Shift keeps it off redo: opens the console on the chart's versions |
| `change-chart` | `shift-e` | 4 / 3 / 2 | shift-e = the wider edit beside `e`, which goes to the shelf: lists what a part of the chart could become |
| `show-connect-tab` | `alt-c` | 3 / 5 / 4 | ⌥ and the tab's initial, the Office KeyTip move: selects the ribbon's Connect tab |
| `show-shape-tab` | `alt-s` | 3 / 5 / 4 | ⌥ and the tab's initial, the Office KeyTip move: selects the ribbon's Shape tab |
| `show-model-tab` | `alt-m` | 3 / 5 / 4 | ⌥ and the tab's initial, the Office KeyTip move: selects the ribbon's Model tab |
| `show-publish-tab` | `alt-p` | 3 / 5 / 4 | ⌥ and the tab's initial, the Office KeyTip move: selects the ribbon's Publish tab |
| `show-context-tab` | `alt-x` | 3 / 5 / 4 | ⌥ and X, since the contextual tab's name changes with the canvas: selects the ribbon's contextual tab |
| `toggle-ribbon` | `alt-r` | 3 / 5 / 4 | ⌥ and R, beside the tabs' keys in the Office KeyTip move: collapses the ribbon to its tabs and opens it again |
| `show-stored-values` | `` ctrl-` `` | 2 / 3 / 5 | ⌃` is the key spreadsheets on the Mac show each cell's underlying value on, and ⌘` cycles a Mac's windows, so Control rather than Command: shows every grid cell's stored value in place of its formatted one, and back |
| `show-grid` | `cmd-alt-g` | 4 / 5 / 3 | ⌘⌥ and G for grid, since a bare g is the chart grammar's broadcast: shows the rows of the table or view in focus |
| `show-chart` | `cmd-alt-c` | 4 / 5 / 3 | ⌘⌥ and C for chart, since a bare c is the chart grammar's and ⌥C the Connect tab: shows the chart that reads the table or view in focus |
| `new-chart` | `cmd-alt-n` | 3 / 4 / 3 | ⌘⌥ and N for new, beside ⌘⌥C's Chart, since ⌘N alone is New Protocol: starts a new chart over the table or view in focus on the suggestion four-square |
| `step-back` | `cmd-alt-z` | 4 / 5 / 4 | ⌘⌥ and Z for step back, peeling off the last uncommitted exploratory move (filter, sort, summary/kept step, or chart tweak) without stealing ⌘Z from text fields or the shelf |
| `rename-chart` | `shift-f2` | 1 / 2 / 3 | ⇧F2, beside F2's rename of the Protocol, the rename key of Windows Explorer, VS Code and most file managers; global, since no text field reads a function key: renames the chart on the canvas, a saved chart's file and the dashboards that name it, or a new chart's name before its Save |
| `add-chart-to-dashboard` | `cmd-shift-d` | 2 / 4 / 2 | ⇧⌘D, D for dashboard, and a browser's add of the open tabs to its bookmarks; ⌥⌘D is the Mac's show and hide of the Dock: adds the saved chart on the canvas to a dashboard the window has open, another of the Protocol's, or a new one |
| `paste-table` | `cmd-v` | 3 / 5 / 5 | ⌘V, paste everywhere, while no text field has the keyboard: reads a table from the clipboard, shows it, and adds it to the Protocol as a file of its own |
| `relate` | `cmd-alt-m` | 3 / 4 / 3 | ⌘⌥ and M for model, since ⌥M alone is the Model tab: shows the model that relates the Protocol's sources |
| `quick-open` | `cmd-p` | 4 / 4 / 5 | ⌘P, the quick open of code editors and browsers' address bars: opens any table or view of the Protocol by its DuckDB name, from whatever holds the canvas |
| `next-place` | `cmd-shift-]` | 3 / 4 / 5 | ⇧⌘], a browser's next tab: makes the open place below the current one current |
| `prev-place` | `cmd-shift-[` | 3 / 4 / 5 | ⇧⌘[, a browser's previous tab: makes the open place above the current one current |
| `close-place` | `cmd-w` | 3 / 4 / 5 | ⌘W, a browser's close tab: closes the current place, and never the last one, so the window stays |

### Navigating the frame — pan, zoom, axis lock, reset

Added when the navigation extent landed. Scored against the same three axes as every row above,
and against one extra constraint this family has and the others do not: **the chart grammar's
home row is already spoken for.** `h`/`j`/`k`/`l` move FOCUS across the component tree, and a
family that borrowed them for panning would give one key two meanings resolved by an invisible
mode. So the frame verbs take the arrow keys, which every map, canvas and image viewer already
uses for exactly this, and which no bound verb in this registry claims. Convention scores of 5 are
earned rather than assumed: panning by arrow key and zooming by `+`/`-`/`0` are the two most
widely shared bindings in software that shows a viewport.

Direction is four verbs rather than one parameterised verb because the registry has no
parameterised verbs — a longname resolves to an action, and inventing an argument channel for this
family alone would be a bigger change than four rows.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `pan-left` | `left` | 4 / 5 / 5 | arrow keys = pan (every map and canvas); free of the `hjkl` focus grammar |
| `pan-right` | `right` | 4 / 5 / 5 | arrow keys = pan (every map and canvas); free of the `hjkl` focus grammar |
| `pan-up` | `up` | 4 / 5 / 5 | arrow keys = pan (every map and canvas); free of the `hjkl` focus grammar |
| `pan-down` | `down` | 4 / 5 / 5 | arrow keys = pan (every map and canvas); free of the `hjkl` focus grammar |
| `zoom-in` | `=` | 4 / 5 / 5 | `=` is the unshifted `+` (browsers, maps, editors); no shift reach for the common direction |
| `zoom-out` | `-` | 4 / 5 / 5 | `-` = zoom out, the universal twin of `+`; adjacent to `=` on every layout |
| `cycle-axis-lock` | `x` | 2 / 4 / 3 | `x` = axis (mnemonic); a view-scoped mode toggle, free of the shipped chart grammar. Cycles both → x → y |
| `reset-extent` | `0` | 3 / 4 / 5 | `0` = reset zoom (browsers `cmd-0`, maps); bare here because the chart owns the digit row. Separate from `escape`: a brush and a frame are different state |

### Protocol altitude — the asset-graph grammar

The protocol panel is a distinct altitude, so its verbs never collide with the chart grammar. Motion,
folds, and drill are **View**-tier (never logged); the object verb that names an asset is **Data**-tier
(logged by longname + dotted address, never a screen position). The topological verbs survive re-layout
because they walk the graph's edges, not pixel geometry.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `protocol-producer` | `h` | 5 / 4 / 5 | `h` = upstream/producer (vim left); topological, survives re-layout |
| `protocol-consumer` | `l` | 5 / 4 / 5 | `l` = downstream/consumer (vim right); topological, survives re-layout |
| `protocol-sibling-next` | `j` | 5 / 4 / 5 | `j` = next rank sibling (vim down); orders by node id within the layer |
| `protocol-sibling-prev` | `k` | 5 / 4 / 5 | `k` = prev rank sibling (vim up); orders by node id within the layer |
| `toggle-fold` | `z a` | 3 / 4 / 5 | `za` = toggle fold (vim fold family); one verb over both folds (family members, or a `sql:` step's CTEs), resolved by what the cursor is on; a fold is a view change, never logged |
| `protocol-drill-in` | `enter` | 4 / 4 / 5 | enter = dive (miller-columns); pushes the drill stack |
| `protocol-drill-out` | `escape` | 4 / 4 / 5 | esc = pop one level (Esc ladder); breadcrumb tracks the pop |
| `open-steps-sheet` | `shift-s` | 3 / 5 / 4 | `S` = steps sheet (VisiData sheet family); answers "where is my step list" |
| `fit-graph` | `f` | 3 / 5 / 4 | `f` = fit, and frame in 3D and node editors; left-hand home row, and the chart keeps `=`, `-` and `0` for its own zoom |
| `flip-flow` | `t` | 2 / 4 / 3 | `t` = transpose; left-hand top row, and the shelf keeps its own `t` for the label cell |
| `yank-address` | `y` | 3 / 5 / 4 | `y` = yank (vim); a Data verb — logged by longname + dotted address |
| `remove-step` | `d d` | 2 / 5 / 5 | `d d` = delete the line (vim); doubled so a stray `d` removes nothing; `d d` again puts the step back; the Protocol context keeps it apart from the chart's `remove-mark` on `d` |
| `pick-step` | `s` | 3 / 5 / 3 | `s` = step (mnemonic); left-hand home row, Protocol-only so it does not collide with Grid `split-column` |

> **Rename note.** The `z a` row was scored and recorded as `toggle-fold-family`, when the only thing
> that folded was a parameterised family. The verb was later broadened to also open a `sql:` step's
> CTEs under the cursor, so the row is now `toggle-fold`: same key, same scores, same rationale — a
> longname that no longer named half of what the key does was a help sheet and a palette that lied.

### The shelf — a chart's band and its open list, in a key context of their own

A chart's shelf is a band of one cell per channel (mark, x, y, colour) at the head of its tile, and an
open list of columns or settings under a cell. It takes the Protocol panel's precedent: a key context of
its own (`Shelf`), so its `h`, `l`, `m`, `x`, `y` and `c` never collide with the Workspace's pop-out,
dive-in, mark, axis-lock and colour bindings, or with the Protocol panel's producer, consumer and yank.
An open list takes letters as verbs (lazygit, Linear, Gmail), and `/` gives the query the keys. `Tab` turns the
list between its columns (its marks, on the mark's list), its settings and what is set on the chart.
Motion and back-out are **View**-tier; keeping a choice sets a channel, so it is **Data**-tier, as
`set-channel` is. `h` and `l` are the cell beside as drawn, left and right, and stop at the
mark's cell rather than popping out, because Esc is the way out. On a settings row they step the row's value instead of naming a cell: a scale from linear to log to symlog, a format from auto through its presets to custom, colour's scheme from viridis through blues and turbo to meridian, and a switch the other way, drawn at once, and the registry's help for each says so. `⌫` puts the row back to auto (`set-shelf-setting-to-auto`).

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `go-to-mark-cell` | `m` | 3 / 5 / 3 | `m` = mark, printed on the cell; the Shelf context keeps it apart from `change-mark-type` |
| `go-to-x-cell` | `x` | 3 / 5 / 3 | `x` = the x channel, printed on the cell; the Shelf context keeps it apart from `cycle-axis-lock` |
| `go-to-y-cell` | `y` | 3 / 5 / 3 | `y` = the y channel, printed on the cell; the Shelf context keeps it apart from `yank-address` |
| `go-to-colour-cell` | `c` | 3 / 5 / 3 | `c` = colour, printed on the cell; the Shelf context keeps it apart from `cycle-colour-scheme` |
| `go-to-label-cell` | `t` | 2 / 4 / 3 | `t` = the text a label prints, printed on the cell; `l` is the cell to the right; a `text` mark alone has the cell |
| `go-to-size-cell` | `s` | 2 / 5 / 3 | `s` = size, printed on the cell; a `dot` alone has the cell |
| `add-shelf-layer` | `a` | 3 / 5 / 4 | `a` = add, the button's own word; opens the Add layer sheet from the band or an open list; a Data verb |
| `move-shelf-next-row` | `j` · `down` | 5 / 4 / 5 | home-row `j` = down/next (vim, lazygit); the arrow is its twin; agrees with the Workspace's and the Protocol panel's `j` |
| `move-shelf-prev-row` | `k` · `up` | 5 / 4 / 5 | home-row `k` = up/prev (vim, lazygit); the arrow is its twin; agrees with the Workspace's and the Protocol panel's `k` |
| `move-shelf-left` | `h` · `left` | 5 / 4 / 5 | home-row `h` = left (vim), as drawn: mark, x, y, colour run left to right; stops at the mark |
| `move-shelf-right` | `l` · `right` | 5 / 4 / 5 | home-row `l` = right (vim), as drawn; the Protocol panel's `l` is likewise the node drawn to the right |
| `narrow-shelf-list` | `/` | 4 / 4 / 5 | `/` = search/narrow (vim, less, lazygit); the query takes letters as text until Esc; the Workspace's `/` is `focus-jump` |
| `turn-shelf-list` | `tab` | 4 / 4 / 4 | `Tab` = the next tab of the open list (browser tabs, IDE panes, lazygit's panels); the Shelf context keeps it apart from the Workspace's `focus-next-sibling`, and the list's tab strip prints the word it turns to |
| `set-shelf-setting-to-auto` | `backspace` | 3 / 4 / 4 | backspace = take the value back out; the query takes it as an edit while it has the keys |
| `keep-shelf-choice` | `enter` | 5 / 4 / 5 | enter = keep the row under the cursor, in the list and in the query (telescope, fzf); a Data verb |
| `back-out-of-shelf` | `escape` | 5 / 4 / 5 | esc = back out one level (the Esc ladder): a value not kept, the query, the list, the shelf |

`undo` gains two bindings in the Shelf context, `u` and `cmd-z`, with its scores unchanged: `u` works
from any state in the shelf, and `cmd-z` from the query, where a letter is typed. `set-channel`'s row is
unchanged in its key and scores; its help line names the shelf where it named an argument overlay.

The Outline's rows answer in the Protocol context, where `z a` is `toggle-fold`. A column's row has
nothing to fold and a spine row has no column to put, so `z x`, `z y` and `z c` act on a column's row and
do nothing on a spine row, and `z a` is left as it is. They are Data-tier, as `set-channel` is.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `put-column-on-x` | `z x` | 3 / 4 / 3 | `z` chord beside `z a`; the channel's own letter is the second key |
| `put-column-on-y` | `z y` | 3 / 4 / 3 | `z` chord beside `z a`; the channel's own letter is the second key |
| `put-column-on-colour` | `z c` | 3 / 4 / 3 | `z` chord beside `z a`; vim's `zc` closes a fold, which a column's row has none of; `u` takes it back |

### The grid's cursor — a cell of the table, in a key context of its own

The table's grid has a cursor on one cell, so on a row and a column at once. A press on a cell puts the
cursor there and gives the grid focus. It takes the shelf's precedent: a key context of its own (`Grid`),
so its `h`, `j`, `k`, `l` and arrows move the cursor one cell and never reach the Workspace's pop-out,
dive-in and pan bindings on the same keys. With the grid focused the zoom, axis-lock and reset keys
(`=`, `-`, `x`, `0`) resolve to nothing, so the chart beside the grid keeps its extent. VisiData moves
its cursor on the same keys, and every spreadsheet on the arrows. A move past the table's last row or
column leaves the cursor where it is. All four are **View**-tier: the cursor is where the explorer is
looking, and moving it writes nothing.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `move-cursor-down` | `j` · `down` | 5 / 4 / 5 | home-row `j` = down (vim, VisiData); the arrow is its twin, as in every spreadsheet; agrees with the shelf's and the Protocol panel's `j` |
| `move-cursor-up` | `k` · `up` | 5 / 4 / 5 | home-row `k` = up (vim, VisiData); the arrow is its twin, as in every spreadsheet; agrees with the shelf's and the Protocol panel's `k` |
| `move-cursor-left` | `h` · `left` | 5 / 4 / 5 | home-row `h` = left (vim, VisiData); the arrow is its twin; the Grid context keeps it apart from the Workspace's `pop-out` and `pan-left` |
| `move-cursor-right` | `l` · `right` | 5 / 4 / 5 | home-row `l` = right (vim, VisiData); the arrow is its twin; the Grid context keeps it apart from the Workspace's `dive-in` and `pan-right` |

### The row at the grid's foot — a condition and an order asked from the cursor's cell

Under the table sits a band with a `where` field and an `order by` field. A key on the cursor's cell opens one of them filled in from that cell: `w` opens `where` with the cell's column equal to its value, and `o` opens `order by` with the cell's column. Both resolve in the Grid context, so they act only with the grid focused. Both are **View**-tier: the field changes which rows the grid shows, and no file is written until a Save records it.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `filter-rows-at-cursor` | `w` | 4 / 5 / 3 | `w` = where, the clause the field writes; `o` beside it for order by |
| `keep-selection-as-filter` | `shift-w` | 4 / 5 / 3 | `shift-w` = promote the current brushed selection into the grid's `where` filter (pairs with `w` for where) |
| `sort-rows-at-cursor` | `o` | 3 / 5 / 3 | `o` = order by, the clause the field writes; `w` beside it for where |
| `copy-cell` | `cmd-c` | 5 / 5 / 5 | cmd-c = copy (universal); a text field with the keyboard keeps it, and shift and alt make it the chart's |
| `copy-row` | `,` | 4 / 3 / 4 | , = values side by side with commas between, which is a row; every bare and shifted letter on the grid is an operation's |
| `copy-column` | `\|` | 3 / 4 / 3 | \| = the upright line a column is; read from the text typed, whichever key a layout puts it on |
| `copy-rows` | `*` | 4 / 5 / 4 | * = every row, as in SQL's select; read from the text typed, whichever key a layout puts it on |
| `mark-row-selected` | `1` | 4 / 3 / 4 | 1 = the first of the three marks, in the order the row draws them; digits mark in photo libraries |
| `mark-row-flagged` | `2` | 4 / 3 / 4 | 2 = the second of the three marks, beside 1 and 3 |
| `mark-row-starred` | `3` | 3 / 3 / 4 | 3 = the third of the three marks, beside 1 and 2 |
| `mark-rows-shown` | `4` | 3 / 2 / 2 | 4 = beside the three marks; it asks which of them every row shown takes |
| `show-marked-rows` | `5` | 3 / 2 / 2 | 5 = beside 4, which marks the rows this shows |
| `add-check` | `shift-c` | 2 / 4 / 2 | `C` = check; bare `c` is free and Workspace `shift-c` is `change-join-keys` in its own context |
| `derive-by-example` | `shift-b` | 2 / 5 / 3 | `B` = by example; proposes a `derive-column` SQL expression from typed examples |

### The operations started from the grid's cursor — arc's operations on the cursor's column

Each of arcform's operations that reads the table in front has a key in the Grid context, which starts it on the cursor's column. Each is **View**-tier: starting it previews the result and keeps an unsaved step, and Save records the step through arc. A key joins the registry once its operation is built, and its row is added here with it.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `hide-column` | `-` | 3 / 4 / 4 | `-` is VisiData's hide; the Grid context keeps it apart from the Workspace's `-` zoom-out |
| `rename-column` | `shift-r` | 3 / 4 / 2 | `R` = rename; bare `r` stays free for the grid's movement, and a double-click on a header's name does the same |
| `derive-column` | `=` | 3 / 4 / 4 | `=` is VisiData's new column from an expression; the Grid context keeps it apart from the Workspace's `=` zoom-in |
| `fill-nulls` | `f` | 2 / 4 / 3 | `f` is VisiData's fill; the grid's filter is `w`, and a click on a header's missing count does the same |
| `cast-column` | `shift-t` | 2 / 4 / 2 | `T` = type; a click on a header's type does the same, and `retype-column` is the model's, in its own context |
| `summarise-rows` | `shift-f` | 3 / 3 / 5 | `F` is VisiData's frequency table of the cursor's column; "Summarise by this column" on a header's menu does the same |
| `limit-rows` | `shift-l` | 2 / 4 / 2 | `L` = limit; bare `l` stays the grid's move right, and "Top rows by this column" on a header's menu does the same |
| `dedupe-rows` | `shift-u` | 2 / 3 / 2 | `U` = unique; bare `u` is undo elsewhere, and "Remove duplicate rows" on a header's menu does the same |
| `append-rows` | `shift-a` | 2 / 4 / 3 | `A` = append; the tables are picked in the spine next, and "Append rows of other tables" on a header's menu does the same |
| `join-tables` | `&` | 2 / 4 / 5 | `&` is VisiData's join; it first picks the other table in the spine, and "Join on this column" on a header's menu does the same |
| `pivot-table` | `shift-p` | 2 / 4 / 3 | `P` = pivot; `shift-w` is `keep-selection-as-filter`, and "Pivot a table" on a header's menu does the same |
| `unpivot-table` | `shift-m` | 2 / 4 / 4 | `M` = melt, VisiData's and Polars' word for unpivot; "Unpivot a table" on a header's menu does the same |
| `transpose-table` | `shift-x` | 2 / 3 / 2 | `X` = transpose; `leave-out-table` is the model's, in its own context, and "Transpose a table" on a header's menu does the same |
| `rollup-rows` | `shift-g` | 2 / 4 / 2 | `G` = grouping sets and grand totals; "Add subtotals" on a header's menu does the same |
| `window-column` | `shift-o` | 2 / 4 / 2 | `O` = `OVER` window; bare `o` sorts rows, and "Calculate across rows" on a header's menu does the same |
| `normalise-table` | `shift-n` | 1 / 4 / 2 | `N` = normalise; "Gather rows into columns" on a header's menu does the same |
| `split-table` | `shift-s` | 2 / 4 / 2 | `S` = split; "Split a table" on a header's menu does the same |
| `correlate-columns` | `shift-k` | 2 / 4 / 2 | `K` = correlation; bare `k` moves the cursor up, `shift-c` is `add-check`, and "Measure correlation" on a header's menu does the same |
| `sample-rows` | `shift-y` | 2 / 3 / 2 | `Y` = sample; `shift-s` is `split-table`, `shift-r` is `rename-column`, and "Sample rows" on a header's menu does the same |
| `number-rows` | `shift-i` | 2 / 4 / 2 | `I` = index / row number; `shift-n` is `normalise-table`, and "Number or rank rows" on a header's menu does the same |
| `fill-rows` | `shift-d` | 2 / 4 / 2 | `D` = fill down; `f` is `fill-nulls`, `shift-f` is `summarise-rows`, and "Fill down or up" on a header's menu does the same |
| `expand-rows` | `shift-v` | 2 / 3 / 2 | `V` = vertical expand into rows; `shift-e` is `patch-rows`, `shift-x` is `transpose-table`, and "Split a list into rows" on a header's menu does the same |
| `patch-rows` | `shift-e` | 2 / 5 / 3 | `E` = edit cells by hand; shifted to stay beside the grid operation family, and "Edit cells by hand" on a header's menu does the same |
| `reorder-columns` | `shift-q` | 2 / 3 / 2 | `Q` = sequence columns; bare `q` is Workspace pop-out in its own context, and "Reorder columns" on a header's menu does the same |
| `split-column` | `s` | 2 / 4 / 2 | `s` = split a column, paired with `shift-s` (`split-table`); bare `s` refuses a held Shift, and "Split a column" on a header's menu does the same |
| `promote-headers` | `shift-h` | 2 / 5 / 2 | `H` = headers; bare `h` moves the cursor left, and "Promote a row to headers" on a header's menu does the same |
| `set-column-metadata` | `i` | 2 / 4 / 2 | `i` = info and metadata for a column, paired with `shift-i` (`number-rows`); bare `i` refuses a held Shift, and "Set column metadata or role" on a header's menu does the same |
| `encode-column` | `e` | 2 / 5 / 2 | `e` = encode categories, paired with `shift-e` (`patch-rows`); bare `e` refuses a held Shift, and "Encode categories as numbers" on a header's menu does the same |
| `scale-column` | `shift-z` | 2 / 4 / 2 | `Z` = z-score and numeric scaling, and "Rescale a number column" on a header's menu does the same |
| `map-schema` | `m` | 2 / 3 / 2 | `m` = map schema, paired with `shift-m` (`unpivot-table`); bare `m` refuses a held Shift, and "Fit columns to a layout" on a header's menu does the same |
| `cluster-values` | `v` | 2 / 4 / 2 | `v` = cluster values, paired with `shift-v` (`expand-rows`); bare `v` refuses a held Shift, and "Merge near-duplicate values" on a header's menu does the same |
| `join-positional` | `p` | 1 / 4 / 2 | `p` = positional join, paired with `shift-p` (`pivot-table`); bare `p` refuses a held Shift, and "Put tables side by side" on a header's menu does the same |
| `set-operation` | `n` | 2 / 3 / 2 | `n` = intersection symbol (cap), paired with `shift-n` (`normalise-table`); bare `n` refuses a held Shift, and "Intersect or subtract tables" on a header's menu does the same |
| `compare-tables` | `d` | 2 / 5 / 3 | `d` = diff / compare tables, paired with `shift-d` (`fill-rows`); bare `d` refuses a held Shift, and "Compare two tables" on a header's menu does the same |
| `join-range` | `r` | 2 / 4 / 2 | `r` = range / as-of join, paired with `shift-r` (`rename-column`); bare `r` refuses a held Shift, and "Join on a range or nearest time" on a header's menu does the same |
| `join-fuzzy` | `z` | 2 / 4 / 2 | `z` = fuzzy join, paired with `shift-z` (`scale-column`); bare `z` refuses a held Shift, and "Join on approximate matches" on a header's menu does the same |
| `group-matches` | `g` | 1 / 4 / 2 | `g` = group matched records, paired with `shift-g` (`rollup-rows`); bare `g` refuses a held Shift, and "Group matched records" on a header's menu does the same |
| `merge-tables` | `shift-j` | 2 / 3 / 2 | `J` = join-merge / upsert into a table, paired with `j` (`move-cursor-down`); bare `j` refuses a held Shift, and "Merge into a table" on a header's menu does the same |
| `pick-survivor` | `c` | 1 / 3 / 2 | `c` = collapse group to surviving record, paired with `shift-c` (`add-check`); bare `c` refuses a held Shift, and "Pick a surviving record" on a header's menu does the same |
| `find-similar` | `[` | 2 / 3 / 2 | `[` = vector literal for similarity search, paired beside `]` (`classify-neighbours`); bare `[` refuses a held Shift, and "Find similar rows" on a header's menu does the same |
| `find-outliers` | `a` | 2 / 5 / 2 | `a` = anomaly / outlier detection, paired with `shift-a` (`append-rows`); bare `a` refuses a held Shift, and "Find outliers" on a header's menu does the same |
| `find-itemsets` | `b` | 1 / 4 / 2 | `b` = basket analysis, paired with `shift-b` (`derive-by-example`); bare `b` refuses a held Shift, and "Find items that occur together" on a header's menu does the same |
| `evaluate-model` | `q` | 2 / 4 / 2 | `q` = model quality evaluation, paired with `shift-q` (`reorder-columns`); bare `q` refuses a held Shift, and "Evaluate a model" on a header's menu does the same |
| `build-features` | `x` | 2 / 4 / 2 | `x` = feature matrix X, paired with `shift-x` (`transpose-table`); bare `x` refuses a held Shift, and "Build features for a model" on a header's menu does the same |
| `walk-graph` | `u` | 1 / 3 / 2 | `u` = graph node `u -> v` traversal, paired with `shift-u` (`dedupe-rows`); bare `u` refuses a held Shift, and "Analyse a network" on a header's menu does the same |
| `fit-regression` | `y` | 2 / 5 / 2 | `y` = regress target `y` on `x`, paired with `shift-y` (`sample-rows`); bare `y` refuses a held Shift, and "Fit a regression" on a header's menu does the same |
| `classify-neighbours` | `]` | 1 / 3 / 2 | `]` = k-nearest-neighbours vector distance, paired beside `[` (`find-similar`); bare `]` refuses a held Shift, picks the `train` table in the spine, and "Classify by nearest neighbours" on a header's menu does the same |
| `resample-series` | `t` | 2 / 5 / 2 | `t` = time series transform, paired with `shift-t` (`cast-column`); bare `t` refuses a held Shift, and "Resample a time series" on a header's menu does the same |
| `read-delimited` | `ctrl-r` | 2 / 4 / 2 | `ctrl-r` = read delimited file; Control avoids every bare and shifted Grid letter |
| `list-files` | `ctrl-d` | 2 / 4 / 2 | `ctrl-d` = directory listing; Control avoids every bare and shifted Grid letter |
| `generate-rows` | `ctrl-g` | 2 / 5 / 2 | `ctrl-g` = generate rows; Control avoids every bare and shifted Grid letter |
| `manage-ddl` | `ctrl-t` | 2 / 4 / 2 | `ctrl-t` = table DDL; Control avoids every bare and shifted Grid letter |
| `read-columnar` | `ctrl-k` | 2 / 4 / 2 | `ctrl-k` = columnar table read; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings |
| `parse-xml` | `ctrl-m` | 2 / 4 / 2 | `ctrl-m` = XML markup parse; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings |
| `tokenise-text` | `ctrl-l` | 2 / 4 / 2 | `ctrl-l` = lex / language tokenise; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings |
| `read-yaml` | `ctrl-y` | 2 / 5 / 2 | `ctrl-y` = YAML read; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings |
| `read-log` | `ctrl-e` | 2 / 3 / 2 | `ctrl-e` = event log read; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings |
| `read-ods` | `ctrl-u` | 2 / 1 / 2 | `ctrl-u` = OpenDocument read; `o` and `s` are Open and Save off the Mac and `d` lists files, so it takes one of the Control letters left |
| `read-google-sheet` | `ctrl-h` | 2 / 2 / 2 | `ctrl-h` = Google Sheet read, for the h in sheet; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings |
| `read-xml` | `ctrl-i` | 2 / 2 / 2 | `ctrl-i` = import XML records, beside `ctrl-m` (`parse-xml`); Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings |
| `read-html-table` | `ctrl-f` | 2 / 2 / 1 | `ctrl-f` = fetch a table from a web page; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings |
| `make-geometry` | `ctrl-shift-g` | 2 / 5 / 2 | `ctrl-shift-g` = geometry; bare, shifted and Control letters are taken, and `g` is free of global `cmd-shift` bindings |
| `measure-geometry` | `ctrl-shift-a` | 2 / 4 / 2 | `ctrl-shift-a` = area; free of global `cmd-shift` and clipboard chords |
| `buffer-geometry` | `ctrl-shift-f` | 2 / 3 / 2 | `ctrl-shift-f` = fatten / buffer; `cmd-shift-b` is taken globally |
| `transform-geometry` | `ctrl-shift-t` | 2 / 5 / 2 | `ctrl-shift-t` = transform; free of global `cmd-shift` chords |
| `overlay-geometry` | `ctrl-shift-o` | 2 / 5 / 2 | `ctrl-shift-o` = overlay; `cmd-o` refuses a held Shift |
| `test-geometry-relation` | `ctrl-shift-i` | 2 / 4 / 2 | `ctrl-shift-i` = intersects / spatial relation; free of global `cmd-shift` chords |
| `geocode-address` | `ctrl-shift-k` | 2 / 3 / 2 | `ctrl-shift-k` = look up address; free of global `cmd-shift` chords |
| `grid-cell` | `ctrl-shift-n` | 2 / 3 / 2 | `ctrl-shift-n` = net of grid cells; `cmd-n` refuses a held Shift |
| `route-network` | `ctrl-shift-w` | 2 / 4 / 2 | `ctrl-shift-w` = way / route; `cmd-w` refuses a held Shift |
| `join-spatial` | `ctrl-shift-j` | 2 / 5 / 2 | `ctrl-shift-j` = join by location; `cmd-j` refuses a held Shift |

### The Versions panel's cursor — a row of a chart's saved versions, in a key context of its own

The ledger's Versions panel lists a chart's saved versions, newest first. With the panel focused, a
cursor moves over its rows and the chart is drawn as the version under it; `Enter` steps the chart back
to that version as an unsaved edit that Save writes, and `Esc` draws the chart as it was before the
cursor moved. It takes the grid's precedent: a key context of its own (`Versions`), so `j`, `k`, the
arrows, `Enter` and `Esc` never reach the Workspace's sibling focus, `dive-in` and `clear-selection` on
the same keys. lazygit walks its commit list on the same `j` and `k`, and the shelf's list keeps the row
under its cursor on the same `Enter`. A move past the oldest or the newest row leaves the cursor where
it is. The step back is **Data**-tier, since Save writes it and `u` takes it back; the other three are
**View**-tier and write nothing.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `move-version-cursor-down` | `j` · `down` | 4 / 4 / 5 | home-row `j` = down (vim, lazygit's commit list); the arrow is its twin; agrees with the grid's, the shelf's and the Protocol panel's `j` |
| `move-version-cursor-up` | `k` · `up` | 4 / 4 / 5 | home-row `k` = up (vim, lazygit's commit list); the arrow is its twin; agrees with the grid's, the shelf's and the Protocol panel's `k` |
| `step-back-to-version` | `enter` | 3 / 4 / 5 | enter = take the row under the cursor (the shelf's keep, telescope, fzf); a Data verb, since Save writes it; `u` takes it back |
| `return-to-now` | `escape` | 4 / 4 / 5 | esc = back out one level (the Esc ladder), as the shelf's `back-out-of-shelf`; writes nothing |
| `open-protocol-versions` | `p` | 2 / 5 / 3 | p = Protocol, in the Versions panel's own context |

### The spine's pick — the table an operation reads, in a key context of its own

An operation that reads a second table, as a join does, asks for it in the spine: the spine lists the
tables the operation can read, with a cursor on the likeliest. `Enter` takes the table under the cursor
and begins the operation with it; an operation that reads a list, as an append does, adds tables with
`Space` and takes them in the order they were added. `Esc` gives the keys back to the grid and begins
nothing. It takes the Versions panel's precedent: a key context of its own (`SpinePick`), so `j`, `k`,
the arrows, `Space`, `Enter` and `Esc` never reach the Protocol panel's sibling focus or the Workspace's
`open-palette`, `dive-in` and `clear-selection` on the same keys. yazi and the sources browser mark a
row on the same `Space`. All five are **View**-tier: the pick records nothing, and the operation it
begins is kept by its own `Enter`.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `pick-next-table` | `j` · `down` | 3 / 4 / 5 | home-row `j` = down (vim, lazygit); the arrow is its twin; agrees with the grid's, the Versions panel's and the Protocol panel's `j` |
| `pick-previous-table` | `k` · `up` | 3 / 4 / 5 | home-row `k` = up (vim, lazygit); the arrow is its twin; agrees with the grid's, the Versions panel's and the Protocol panel's `k` |
| `add-table-to-pick` | `space` | 2 / 4 / 5 | space = mark the row under the cursor (yazi, ranger, the sources browser's mark); writes nothing |
| `take-picked-table` | `enter` | 3 / 4 / 5 | enter = take the row under the cursor (the Versions panel's step back, telescope, fzf); a View verb, since the operation it begins is kept by its own Enter |
| `back-out-of-pick` | `escape` | 3 / 4 / 5 | esc = back out one level (the Esc ladder), as the Versions panel's `return-to-now`; writes nothing |

### The model pane — the tables an open found, shown three ways, at an altitude of its own

A folder, workbook or database opens into a model pane: the tables it found and the joins between them,
shown as a diagram, a list or the Ossie file the model is written as. `v` steps through the three, as a
viewer's view key does, and each view also has a key of its own so the palette can name it: `1`, `2` and
`3`, the views' places in one closed set of three. Finder numbers its views the same way with `cmd`, which
this window keeps off digits; a bare digit here moves no focus, so it addresses no surface. The verbs
apply at the model altitude and nowhere else, so `v` and the digits mean nothing to the chart or the asset
graph, and `h`, `j`, `k` and `l` keep their motion. All four are **View**-tier: which way the model is
drawn is never written anywhere.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `cycle-model-view` | `v` | 4 / 5 / 4 | `v` = view; one key steps diagram → list → file, as a viewer's view key does; h j k l stay motion |
| `show-model-diagram` | `1` | 2 / 3 / 4 | `1` = the first of the three views, the one the pane opens on |
| `show-model-list` | `2` | 2 / 3 / 4 | `2` = the second of the three views; Finder's list view is its second |
| `show-model-file` | `3` | 2 / 3 / 3 | `3` = the third of the three views; the file is the model as written |

The model pane's reshape verbs change the model itself: keep or drop a join, add one or change its
keys, give a table another role, fold or unfold it, split a combined one, leave it out or bring it back, and retype a column.
Each writes the Ossie file, so all eleven are **Data**-tier spec edits, and each acts on what is selected,
addressed by its name in the model (`relationship.<name>`, `dataset.<name>`) rather than by where it is
drawn. They apply at the model altitude only. Their keys keep off `h j k l`, `v` and the digits, and off
the bare letters the chart already binds in the same context (`a`, `c`, `d`, `x`), whose shifted forms
they take as the heavier, durable sibling; `f` stays with the deferred filter verbs and `t` with
the deferred point-select verb. (`z` here is the fold key; the `z` the scope model dropped below was a
scope prefix.)

Rediscover (`rediscover-model`) runs discovery again over the whole model and folds what it proposes
around the explorer's decisions. It rewrites the Ossie file, so it is a **Data**-tier spec edit too, and
it takes the shifted form of the role key beside it.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `keep-join` | `y` | 4 / 4 / 3 | `y` = yes to a proposal, the accept key of a y/n prompt |
| `drop-join` | `shift-d` | 3 / 4 / 4 | `shift-d` = delete (vim `D`); bare `d` is the chart's remove-mark |
| `add-join` | `shift-a` | 2 / 4 / 3 | `shift-a` = add (vim `A`); bare `a` is the chart's add-mark; a drag between cards opens the same picker |
| `change-join-keys` | `shift-c` | 2 / 4 / 3 | `shift-c` = change (vim `C`); bare `c` is the chart's colour scheme |
| `set-role` | `r` | 3 / 5 / 2 | `r` = role; reload keeps `cmd-r` |
| `fold-table` | `z` | 2 / 3 / 4 | `z` = fold (vim's `z` fold family) |
| `unfold-table` | `shift-z` | 2 / 3 / 3 | `shift-z` = the undoing sibling of `z` |
| `split-combined-table` | `shift-s` | 1 / 4 / 2 | `shift-s` = split; the shift makes taking a table apart deliberate, as it does for leave out |
| `leave-out-table` | `shift-x` | 2 / 4 / 3 | `shift-x` = cut it out (vim `X`); bare `x` is the chart's axis lock |
| `include-table` | `i` | 1 / 4 / 2 | `i` = include (vim's insert) |
| `retype-column` | `shift-t` | 2 / 4 / 2 | `shift-t` = type; bare `t` stays with the deferred point-select verb |
| `rediscover-model` | `shift-r` | 1 / 4 / 3 | `shift-r` = run again; bare `r` is set-role, and the shift makes a rewrite of the whole model deliberate; `cmd-shift-r` stays the data reload |

### The sources browser — adding files, folders and databases to a Protocol, in a key context of its own

The sources browser follows yazi: three columns, the places, the current folder's list and a preview of what is under the cursor, which for a folder is the canvas of the joins dovetail proposes between its tables. It takes the grid's precedent, a key context of its own (`Browser`) at an altitude of its own, so its `Space`, `a`, `v`, `h` and `l` never reach the chart's palette, add-mark, model view, pop-out and dive-in on the same keys. `l` and `Enter` are one verb, as yazi's smart-enter binds `l`: into a folder, or add the file. `a` adds what is highlighted without going in, a whole folder included. On a folder's canvas `j` and `k` move between its joins and `Space` accepts or drops one, the same gesture that marks a file. The arrows are the twins of `h` `j` `k` `l` for an explorer who has not learnt them. The two verbs that add a source are **Data**-tier, since an add is kept in the Protocol at once with no Save; the rest are **View**-tier and write nothing.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `move-browser-cursor-down` | `j` · `down` | 5 / 4 / 5 | `j` = down (vim, yazi); the arrow is its twin; on a folder's canvas, the next join |
| `move-browser-cursor-up` | `k` · `up` | 5 / 4 / 5 | `k` = up (vim, yazi); the arrow is its twin |
| `go-up-a-folder` | `h` · `left` | 5 / 4 / 5 | `h` = the parent column (yazi, ranger, miller columns); clears a glob first |
| `go-in-or-add` | `l` · `right` · `enter` | 5 / 4 / 5 | yazi's smart-enter: into a folder, or open the file, which here adds it; a Data verb |
| `add-sources` | `a` | 4 / 5 / 3 | `a` = add; the browser's purpose on one bare key; a Data verb |
| `mark-or-accept` | `space` | 4 / 4 / 5 | `space` = toggle the selection (yazi, ranger); accepts or drops a join on a folder's canvas |
| `next-browser-pane` | `tab` | 3 / 3 / 4 | `tab` = the next pane (dual-pane file managers, a dialog's next control) |
| `type-glob` | `/` | 3 / 4 / 5 | `/` = search and filter (vim, less, yazi's filter) |
| `sort-browser-list` | `s` | 3 / 5 / 4 | `s` = sort; ranger and lf also lead their sort keys with `s`; one key turns the list between newest first and by name |
| `fill-browser-with-preview` | `g t` | 2 / 3 / 3 | a `g` chord, so a stray `g` changes nothing; a filled canvas has room for a folder's joins |
| `switch-folder-preview` | `v` | 3 / 5 / 4 | `v` = view, as the model pane's `v` steps its views |
| `close-sources-browser` | `escape` | 4 / 4 / 5 | esc = close the sheet (macOS sheets, the Esc ladder) |

The browser is opened from a Protocol by a key of the Protocol context, which the spine answers while it holds the keys and the graph answers while it is on the canvas. It is a View verb: opening the browser writes nothing, and the add that may follow is the browser's own Data verb.

| longname | key(s) | freq / mnem / conv | motor note |
|----------|--------|--------------------|------------|
| `open-sources-browser` | `shift-a` | 3 / 5 / 3 | `A` = add sources (vim `A` appends); the browser's own bare `a` adds what is highlighted, so the shift opens the sheet the `a` then works in; the Protocol context keeps it apart from the model's `add-join` on the same key |
| `organise-joins` | `o` | 2 / 5 / 3 | `o` = organise the joins with dovetail; the grid's `o` sorts rows in the Grid context, so the Protocol context keeps them apart |

Reserved verbs are deliberately unscored (no key yet), shown greyed in the palette until their keys land:
needs-keyboard-target (`filter-view`, `cross-filter-all`, `toggle-point-select`, `set-param`) and
needs-command-log (`change-mark-type`, `add-mark`, `set-channel`, `remove-mark`, `undo`).

Recorded scope-model decisions (the manual-review half): selection-first (scope = focused node);
`g` = dashboard-broadcast mechanism, runtime verbs only, always resolves to root; `z` dropped;
view-altitude floor (no mark descent); `f`/`g f`/`t` deferred. These match the shipped resolver in
`brightfield-keys` (`scope.rs`, `focus.rs`).

---

Objective Hugh set: **balance frequency + mnemonic + convention, show the conflicts.** A 4th
motor-cost lens (KLM base × carpalx-style ergonomic multiplier) is folded into each score's conflict
note rather than collapsed into one scalar (so the three named axes stay visible).

---

## Methodology (design principles, priority order)

1. **Frequency-stratified assignment + explicit motor-cost lens.** `C = Σ freqᵢ·costᵢ`; tier-1 hot
   verbs get cheap, well-placed keys (motor wins, mnemonic irrelevant under the power law); cold-tail
   verbs get recall-strong convention/mnemonic keys; genuine conflicts live in the mid-band. Do NOT
   collapse to one number — it would hide the conflicts Hugh wants to see.
2. **Selection-first spine; scope is where focus sits; one flat runtime-broadcast prefix `g`, no `z`.**
3. **`g` has exactly one meaning/class — runtime scope-widening only, always resolves to root.**
   Structural edits are never `g`-prefixed (pop focus + bare verb instead).
4. **Context-scope every canvas verb; correct the false "global chord" premise.** `cmd-s` is
   editor-scoped (`shell.rs:90`), not global. Anything that must fire regardless of focus binds
   `context=None` on `WorkspaceRoot`.
5. **The focus model is a first-class v1 deliverable, not an assumption** (canvas focus is mouse-only).
6. **Uniform off-altitude policy; bare-key applicability mirrors the palette** (same predicate; an
   off-altitude bare verb rejects with a visible reason — never silent no-op, never auto-walk).
7. **Honour convention-locked + in-house fixed points** (Esc, cmd-s, `/`, `?`, Space, Enter, `u`, `^`,
   `-`, `=`, `#/%/@`, and the shipped bare `p`). Negative transfer is worse than an arbitrary key.
8. **Esc precedence ladder:** dismiss overlay › cancel pending prefix (`clear_pending_keystrokes`) ›
   clear selection. Does not auto-pop.
9. **Tree-navigation convention (ranger/miller), not vim screen-direction:** `h` out, `l` in, `j/k`
   siblings; `Enter`/`q` VisiData alternates. The ComponentPath tree has no consistent screen
   projection (hconcat vs vconcat), so no key promises a screen direction.
10. **Palette-first; mnemonics are opportunistic, not generative.** Build the palette first; it makes
    cryptic-but-fast keys affordable and shows each row's key inline. Leave gaps rather than
    manufacture a bad mnemonic.
11. **Build-readiness gates v1; the ceiling is two deferred builds (command log AND focus model).**
    Reserved verbs stay visible (greyed) so the vocabulary is taught before the keys exist.

---

## Scope-axis recommendation: **selection-first**

Scope = where focus sits on the `ComponentPath` tree. Navigate focus (`l`/`Enter` dive, `h`/`q` pop,
`j`/`k` siblings); a bare argumentless verb acts on the focused node at whatever altitude it occupies.
Down / lateral / choosing-which-altitude-to-edit are all done by focus, not a per-verb prefix. The
sole non-focus scope affordance is `g` = broadcast a runtime verb across the whole dashboard (flat
root-scope widen — safe at every altitude, never "delete my parent", runtime-only). `z` is **dropped**
(dive already gives containment-down more cheaply; frees `z` for future zoom; removes the `z`=zoom
collision).

**Evidence:** Helix models scope as movement over a real syntax tree (`Alt-o` parent, `Alt-i` child,
`Alt-n/p` sibling) — 1:1 with `root/vconcat[i]/plot[j]/mark[k]`. Zed/GPUI expresses scope as
context-tree position (deeper-context-wins), so a bare verb already acts on the focused node.
VisiData's own `g` is not pure containment (`s`=current row, `gs`=all rows) — honest proof a scope
prefix can't stay pure across verbs, which is why `g` is confined to one runtime class here.
ranger/miller-columns supply the `h/l`+`j/k` convention. Gmail/Linear/vim `g`="go to" warn that the
non-standard `g`=broadcast must be carried by a visible breadcrumb + which-key.

---

## Candidate keymap (scored; F/M/C are 0–5)

### v1 — nav & palette spine (this card builds; rides GPUI dispatch + the new focus model)

| Key | Verb | Scope behaviour | F/M/C | Status |
|---|---|---|---|---|
| `Space` / `⌘⇧P` | command-palette | fuzzy longname+help, focus-scoped, freq-ranked | 5/3/5 | v1 build |
| `⌘↩` | editor⇄canvas focus-toggle | **gates the whole grammar** (canvas focus is mouse-only) | 5/3/3 | v1 build |
| `l` / `↩` | dive-surface | descent stops at **mark** in v1 | 5/4/5 | v1 build |
| `h` / `q` | pop-surface | `q` convention dinged (quit/close) | 5/3/4 | v1 build |
| `j` / `k` | focus next/prev sibling | ranger convention; `Tab`/`⇧Tab` free alternates | 5/3/4 | v1 build |
| `/` `?` | search-jump · help-keys | uncontended conventions; `?` states the g-rule | 3/4/5 · 2/4/5 | v1 build |

### v1 — runtime verbs (drive already-built dispatch; no command log needed)

| Key | Verb | Scope behaviour | F/M/C | Status |
|---|---|---|---|---|
| `f` · `g f` | filter-view / cross-filter-all | bare=this view; `g f`=whole dashboard. *flag: f=filter ≠ VisiData f=fill — kept* | 5/4/2 | built |
| `t` | toggle-point-select | matches toggleX/toggleY interactor names | 4/5/4 | built |
| `Esc` | clear-selection | ladder rung 3; does not auto-pop | 4/3/5 | built |
| `p` | toggle-presentation | **shipped** bare `p`; immovable | 4/5/5 | shipped |
| `⌘S` · `⌘R` | save · reload spec | re-bind global; `⌘R` off bare `r` + dirty-buffer guard | 4/4/5 | built* |
| — | set-param | arrow-nudge on focused widget / palette value (no bare key) | 4/3/3 | built |

### reserved — needs command log (visible greyed in palette, unbound)

| Key | Verb | Why it waits | F/M/C | Status |
|---|---|---|---|---|
| `u` | undo | scores highest yet **cannot exist before the log** — the tell that no spec-edit verb precedes it | 4/5/5 | blocked |
| `c` | set-colour-scheme | **v1 early live-preview** via renderer_override (transient; persisting still waits) | 3/5/3 | early ✓ |
| `m` | change-mark-type | structural spec edit | 4/5/3 | reserved |
| `a` · `e` | add-mark · set-channel | structural; add-at-parent = pop + bare `a` (never `g a`) | 4/4/4 · 4/3/2 | reserved |
| `d` | remove-mark | destructive — must not bind before undo; structure rides focus so `g` never deletes parent | 3/4/4 | blocked |
| — | zoom-extent | `z` freed as future home once a gesture caller exists (`+`/`-` dropped: self-collide with `=`/`-`) | 2/2/3 | future |

*`c` = set-colour-scheme is the one authoring verb pulled into v1 (Hugh's choice), transient-preview only.*

---

## Palette & discoverability

**Palette** (`Space` in WORKSPACE; `⌘⇧P` global on `WorkspaceRoot`): fuzzy over longname+help,
focus-scoped by the same `scope_applicability` predicate the bare keys use, frequency-ranked + a
per-user recency counter, **each row shows its bound key inline** (the recognition→recall handoff).
Anchors **outside** the WORKSPACE subtree (canvas doesn't stop propagation) — add a focus-invariant
test: no bare verb dispatches while the palette is open. Sigil sub-modes in one field: bare text = verb
by name; `@` = jump to component (keyboard route = search-jump on `/`); `#`/`:` = data/column layer.
Reserved verbs greyed with "needs command log". A persistent "`g …` = same verb, whole dashboard"
affordance teaches the rule, not just the `gf` instance.

**Discoverability layers** (additive, expert path never lengthened): (0) the editor↔canvas focus
toggle, surfaced in menu + help (it gates everything); (1) the palette; (2) a which-key overlay after
`g` (and proactively on first bare `f`), using GPUI's ~1s pending engine; (3) the `?` help sheet
(every verb: longname, bindings, scope, help); (4) an always-visible breadcrumb + focus ring showing
altitude, pending prefix, and a g-verb's resolved root target; (5) the menu bar mirroring the palette.

---

## Reference lessons (how each model handles scope + top transfer/pitfall)

- **VisiData** — orthogonal stackable prefixes (`g`=embiggen/outward, `z`=zmallify/finer). *Transfer:*
  keystroke→longname decoupling + keymap-as-data. *Pitfall:* `z` is semantically overloaded
  (cell/scroll/typed/number/keep-priority) — relearned per verb; ours must mean one thing or drop it.
- **vim** — scope is a noun chosen *after* the verb (motion reach / count / text-objects). *Transfer:*
  frequency-weighted placement over mnemonic purity for the hottest few (hjkl). *Pitfall:* don't bolt
  verb-then-scope (operator-motion) onto our prefix-first grammar — opposite parse directions.
- **Helix/Kakoune** — selection-first; the selection IS the scope; hierarchical grow/shrink over a
  tree-sitter tree. *Transfer:* make focus a persistent highlighted selection + argumentless verbs
  (the model we adopted). *Pitfall:* don't copy vim-colliding remaps; lean on domain mnemonics.
- **Zed/GPUI** — scope = context-tree position + attribute flags (deeper-context-wins). *Transfer:*
  `.key_context()` per node + `>` descendant predicate map 1:1 onto ComponentPath. *Pitfall:* the
  editor `Input` swallows all bare printable keys + a large chord set (cmd-a/c/v/x/z, cmd-shift-z,
  cmd-f, cmd-., cmd-]/[, tab, arrows, escape, enter) — the collision surface for global chords.
- **Modern apps (Gmail/Linear/Superhuman/Sublime/VSCode)** — selection-first noun→verb + sigil
  namespaces in one palette field. *Transfer:* palette renders the resolved key inline + fuzzy on
  longname (nearly free for us). *Pitfall:* `g`="go to" convention conflict (surfaced as a decision).
- **HCI (KLM/GOMS)** — no scope primitive, but: broad-shallow beats narrow-deep (keep the prefix
  alphabet tiny); a silent prefix is a transient mode (make it self-revealing); per-key motor-cost
  table (home-row strong ×1.0 → Shift/Ctrl +1 K each + RSI flag). *Pitfall:* optimising pure motor
  cost ignores the ~1.35s mental-recall M term where bad mnemonics actually bleed.

---

## Brightfield command-frequency model (38 verbs)

Tiers estimate KLM/GOMS expert cost for a dashboard **author**. **Key asymmetry:** frequency ranking
and build-readiness do NOT coincide — several tier-2/3 verbs are already-built runtime ops
(filter/clear/set-param/save/reload/toggle-presentation/zoom) bindable today, while most tier-2..4
authoring edits are greenfield pending the spec-edit representation. Reserve the cheapest un-taken
keys for the built verbs an author can exercise now.

- **Tier 1 (innermost loop, every few seconds):** focus-sibling next/prev, dive, pop, command-palette.
- **Tier 2 (per-mark core):** set-channel, change-mark-type, add-mark, filter-view, clear-selection,
  set-param, save-spec.
- **Tier 3 (per-chart occasional):** set-colour-scheme, add-view, remove-mark, toggle-point-select,
  zoom-extent, toggle-presentation, reload-spec, undo, rename/hide/derive-column, fill-nulls.
- **Tier 4 (tuning, once/twice per chart):** set-inset/bandwidth/scale-domain/thresholds,
  reverse-scale, add-interactor/param-widget/legend, pan-extent, type-column, search-jump,
  cancel-query, remove-view.
- **Tier 5 (rarest):** edit-meta, help-keys.

**Scope-axis note from the model:** the ComponentPath ladder (`analysis.rs:95`, `parent_plot()` at
`:112`) is a genuine containment tree. Verbs split into *containment* (re-target the same verb at a
different node: filter, clear, add/remove-mark-vs-view, set-channel, colour, columns ops, nav) and
*magnitude* (modulate a scalar: zoom, pan, inset, bandwidth, scale-domain, set-param). VisiData
overloads `z` across both; selection-first dissolves the split by putting containment on the focus
axis and keeping only `g`=runtime-broadcast.
