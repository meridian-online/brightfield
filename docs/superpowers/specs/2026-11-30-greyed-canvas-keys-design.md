# A greyed canvas key says why, on its own view

## Intent

The ribbon's Global keys already refuse with a sentence when their command is greyed (`MeridianApp::refuse_key`). The canvas's own keys were left out, because a sentence on every stray key over the graph would be noise and could take a key that another handler reads. Hugh's ruling: a canvas key says why only when its own view is on the canvas and the thing it acts on is missing. Pressed over another view, it stays silent and the key passes on.

## What the code does today

- **Model pane keys** that reshape the model (`y`, `⇧D`, `⇧C`, `⇧A`, `r`, `z`, `⇧Z`, `⇧X`, `i`, `⇧T`) already answer when nothing is picked. They put up an Error toast with the declared sentence and record the key in `keys_answered`. So they speak, but in a different way from a Global key.
- **`u` on a chart** with nothing to take back records itself in `keys_answered` and does nothing.
- **`e` on a chart** with no shelf band drawn does nothing.
- The remaining canvas keys need only their view (pan, zoom, axis lock, reset extent, the model's view keys, and `/` over the graph). They are never greyed on their own view, so this change doesn't touch them.

## Goals

- On its own view, a canvas key whose declared need is missing refuses through `refuse_key`. That means it performs nothing and records nothing in `keys_answered`. The sentence appears under the command on the ribbon when the ribbon draws it, and in an Info toast when it doesn't.
- The model pane's reshape keys move from their Error toast to that refusal, so a missing pick reads the same way whichever key it came from.
- A refusal that isn't a declared need stays as it is, an Error toast saying what went wrong. An example is "orders is not folded into another table".

## Non-goals

- Keys pressed over a view other than their own: they stay silent and pass on.
- `Esc` (clear the selection) with nothing selected. `Esc` steps back through every layer of the window, so a sentence there would be noise (my call).
- `⌘Z` and the shelf's own keys while the band holds the keyboard.

## Approaches

1. **Speak on the key's own view only** (picked). It covers the deliberate press and leaves stray presses and other handlers alone.
2. Leave every canvas key silent. This keeps a key looking broken on exactly the view where it is expected to work.
3. Speak on every greyed key. A stray arrow over the graph would put up a toast, and other handlers would lose keys they read.

## How it is built

- `model_keys`: before `perform_model_verb`, call `refuse_key` for each pressed reshape verb, and skip both the answer and the perform when it refuses.
- `undo_key`: when the `u` binding is down, a chart holds the canvas (`Selected::Chart` is held) and `refuse_key(UNDO)` refuses, record nothing. `undo_key` does not check for a chart itself, so without that gate `u` would say "needs a chart" on the model pane or a table view.
- `e` when no band is drawn: `refuse_key("set-channel")`, consuming the key only when the chart is on the canvas.
- Tests in `tests/ribbon.rs`: on the model pane with nothing picked, every reshape key shows its sentence and records nothing. On a chart, `u` with no edit to take back does the same. Over the graph, a model key and `u` show nothing; on the model pane, `u` shows nothing.
- Change the ruling in `docs/ribbon.md` to match.

## Left to the builder

- Where exactly `e`'s refusal sits in `shelf_keys`, so that it doesn't take a key the band or the list wants.
