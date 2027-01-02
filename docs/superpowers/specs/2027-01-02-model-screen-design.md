# Model Screen Layout, Join Quality, and Rules Before Lookups

## Intent and why

Brightfield's Model screen is the last core screen without a settled layout. Today it splits two tightly connected tasks awkwardly: opening Model shows a multi-table diagram whose edge pills report distinct-value overlap, while clicking an edge docks a 3-column workbench at the bottom whose headline counts only the left table's rows. In live walkthroughs joining `countries.csv` (249 rows) to `world_cities.csv` (33,237 rows), five concrete failures surfaced:

1. **Starting a join was buried:** `+ Add join` appeared in three places and opened an inspector whose form sat one and a half screens down; unrelated table cards turned solid grey and looked disabled.
2. **The headline hid the real problem:** leading with `94.8%` and `13 unmatched` counted countries while 4,629 unmatched cities sat below the fold, and the diagram edge pill showed distinct-value overlap instead of row coverage.
3. **Ordinary one-to-many joins read as errors:** joining countries to cities showed a red `Row multiplication` alert with a `Deduplicate` button even though one country having many cities is expected.
4. **The default join type and orientation went unexplained:** defaulting to a left join with the lookup table on the left dropped unmatched cities and inflated counts with zero-city countries without explaining why.
5. **Internal jargon leaked into the UI:** labels such as `Ossie file`, `Materialise as Protocol step`, `fan-out`, and `2 unclear` were opaque to analysts.

Meanwhile, the earlier single-join direction sketch solved clarity for two tables (`earthquakes_2024` joined to `countries`), but left open how the screen scales to multi-table schemas, how rules come before hand-picked lookups with rows recovered and broken, how to handle rows that genuinely have no match in the other table, whether Model evolves as derived tables are joined, and whether edits wait for Save and Run.

This design settles the Model screen as a **three-level layout** where the Model graph leads, a narrowed foldable bottom strip gives horizontal room for join overview rows, cleaning rules, and unmatched values, and a docked collapsible right rail holds the join's full balance, join-type controls, trust checks, output schema, and action button (or the Table inspector when a table card is selected). Both Model and Grid joins share one join-type-accurate view model and upfront rule engine.

## Goals

1. **Match quality is visible without clicking.** Every join edge on the diagram carries a compact in-edge pill showing row-level match health for both tables (never distinct-value overlap and never left-only counts hiding unmatched rows on the other side).
2. **Three coordinated layers with fair minimised forms.** The Model diagram leads (~65 to 70% height), the bottom strip stays compact and foldable (~28 to 32% default, folding to a single summary bar and yielding automatically when Brightfield's Console opens), and the docked floating right rail collapses cleanly with `›`, matching Grid and Chart.
3. **Join-type mathematical accuracy everywhere.** Every bar, percentage, label, trust check, bottom tab, and output column list stays 100% accurate to the active join type (`Left`, `Inner`, `Right`, `Full`, `Semi`, `Anti`, `Cross`).
4. **Rules before hand-picked lookups, with pill-level undo and SQL transparency.** Upfront cleaning rules (including ignoring hyphens/spaces and stripping recurring prefix/suffix words such as trailing `" region"`) show exact rows recovered and rows broken over the full column before the analyst touches a single value. Every active rule, mapping, or exclusion is a dismissible pill with an inline `×` undo and a SQL peek showing what it writes into `<table>_clean_keys`.
5. **Honest handling of genuine gaps, always amber when unmatched.** Values missing from the other table (such as Tonga or Kosovo) carry a plain `Not in <table>` note instead of forcing a near spelling, and a join with any unmatched rows always stays amber.
6. **Calm one-to-many joins, red strictly on `N:M` row multiplication.** New and suggested joins orient many-to-one by default; ordinary `N:1` and `1:N` joins explain their shape calmly across Model, Grid, and Spine, reserving red row-multiplication warnings strictly for `N:M` joins (duplicate keys on both sides).
7. **Model evolves cleanly with joined derived tables.** Base (silver) tables, accepted reference datasets, and derived tables participating in a join appear on the Model canvas, while plumbing steps and unjoined intermediates stay out of Model by default.
8. **Explicit Save and Run.** Model join edits and key fixes preview live in memory and write to disk only on **Keep as a step / Save**, with nothing running until **Run**.
9. **Plain analyst vocabulary.** Retire internal terms (`Ossie file` -> `Model file`, `Materialise as Protocol step` -> `Keep as a step`, `unclear` -> `Needs role`, `fan-out` -> plain row-multiplication phrasing), add plain tooltips on `Fold into` and table roles, and format every row count with thousands separators.

## Non-goals

- **Standalone bug fixes already tracked separately:** fixing one-click near-spelling ranking when a higher-scoring candidate exists or target is already matched, wiring the broken `Deduplicate` and `Inspect duplicates` button handlers, and suggesting country-to-country joins during initial folder open. This design relies on those fixes landing independently and does not redesign their scoring heuristics.
- **Custom rule authoring and learning rules from an example pick:** typing arbitrary regex/expression rules or synthesising a new rule from a single hand pick is deferred to a dedicated follow-on feature. The `Rules first` strip and `KeyRule` schema here are designed so example-learned and custom rules plug straight in later.
- **Downstream propagation of unmatched join warnings:** deciding whether downstream summary tables, Problems, or exports repeat upstream join loss is separate work outside the Model screen.
- **Changing Brightfield's visual design tokens or chrome regions:** this screen builds strictly on B · Crisp Studio (flush `#ffffff` / `#111317` centre workspace, floating lifted `#f8f9fb` / `#16181e` rails, Cobalt `#2563eb` / `#60a5fa` primary accent, unchanged column-kind hues) and `docs/chrome.md`'s existing region budget.

## Anti-goals (what would make this a failure)

- Match quality is hidden behind a click, or one side's unmatched rows are buried below the fold while the headline celebrates the other side's percentage.
- An oversized middle card on the diagram overlaps or displaces table cards instead of sitting cleanly inside the graph edge.
- A Cross, Anti, Semi, Left, Right, or Full join displays inaccurate bar labels, phantom unmatched warnings, or contradictory trust checks (for example, showing key-mismatch warnings or `left out` counts on a Cross join).
- Opening Brightfield's bottom Console crushes the Model canvas or hides rows off-screen.
- A join with unmatched rows turns green or hides its amber status.
- An ordinary one-to-many join triggers a red row-multiplication warning.
- Unrelated cards turn opaque solid grey when a table or join is selected.
- Editing a join mutates `model.ossie.yaml` or triggers `arc run` before the analyst clicks Save or Run.

## Constraints

- **Minimum window size:** must hold cleanly at `960 x 640` points (`brightfield_workbench::MIN_WINDOW_SIZE`) in both Light and Dark modes, with bounded scroll areas and zero clipped off-screen hit rects.
- **One filled button per screen:** follows `window/filled.rs` priority strictly (`Keep as a step` / `Save` while edits are unsaved -> `Run` once saved and unrun -> none at rest). Every other button is plain.
- **Colour means column kind or status only:** column glyphs and names use the four column-kind hues (Number, Words, Date/time, Place); join health uses status colours (green clean, amber unmatched, red duplicate-key fan-out, neutral Cross); selected edges and the single filled button use Cobalt accent.
- **File size discipline (`docs/source-layout.md`):** `crates/brightfield-shell/src/join_profile_ui.rs` is already 4,946 lines, right at the 5,000-line ceiling; this work decomposes it cleanly rather than pushing it over the cap.
- **Zero helper column leakage & hand-edited SQL protection (`docs/model-joins.md`):** `__join_key_*` helper columns never leak into joined output tables; hand-authored join SQL files without Brightfield or `arc` headers remain untouched; schema-breaking in-place rewrites still pass through `check_rewrite_schema_guard`.
- **SQL reading via DuckDB:** any schema inspection or profiling runs through DuckDB's own read-only worker connection (`JoinProfileWorker` / `DESCRIBE`), never hand-rolled SQL parsers.
- **Backward compatibility:** existing `model.ossie.yaml` files and `-- brightfield-join:` / `-- brightfield-clean-keys:` headers without new rule or derived-table fields must deserialise cleanly.
- **Managed edition parity:** everything on the Model screen runs identically in both the full edition and the sandboxed managed edition (zero external binaries required for rule evaluation or join profiling).

## Approaches considered

Three implementation approaches were evaluated against the codebase (`brightfield-ossie`, `brightfield-engine`, `brightfield-render`, `brightfield-shell`):

| Approach | Summary | Trade-offs |
| --- | --- | --- |
| **1. Shared join-model primitives + `join_ui/` split for Model and Grid (Chosen)** | Build one pure `JoinSummaryView::from_profile(profile, kind)` and upfront whole-column rule engine (`recovered_rows`, `broken_rows`) in `brightfield-engine` + structured `KeyRule` on `brightfield-ossie::KeyCleaning`, then split the 4,946-line `join_profile_ui.rs` into a `join_ui/` module family rendered by two thin hosts: Model's three-level layout and Grid's compact top strip. | Touches four crates and refactors `join_profile_ui.rs` upfront, but keeps Model and Grid driven by one mathematically accurate source of truth, avoids crossing the 5,000-line file cap, delivers full rules-before-lookups and joined derived tables in one coherent design, and provides clean crate boundaries if the build plan is split by size. |
| **2. Patch `join_profile_ui.rs` and `model_inspector.rs` in place** | Add the same engine and Ossie changes, but branch on `JoinWorkbenchMode::ModelEdge` inside the existing `join_profile_ui.rs` and `model_inspector.rs`. | Fewer moved files, but pushes `join_profile_ui.rs` past 5,000 lines and entangles Model's two-region layout (bottom strip + right rail) with Grid's single-strip layout in one file. |
| **3. Ship three-level layout and accuracy fixes first; defer word-removal rules and derived-table inclusion** | Use Approach 1's `join_ui/` split and accuracy fixes over the existing four normalisation switches only, deferring `Drop trailing " region"`, `Ignore hyphens & spaces`, `broken_rows` scoring, and derived-table inclusion to follow-on work. | Smaller first delivery, but ships without the signature upfront word-removal rule recovery and leaves joined derived tables (such as `quake_regions`) invisible in Model until a follow-up lands. |

Approach 1 was selected by Hugh because it ships the full three-level layout alongside the rules engine, derived-table support, and unified Grid parity without accumulating monolith debt.

## Detailed design

### 1. Three-level Model screen layout

The Model screen sits inside Brightfield's existing window regions (title band, floating left Protocol Spine, flush centre workspace, global docked collapsible floating **`INSPECTOR_RAIL`**, global collapsible bottom **`LEDGER_RAIL` (Console)**, status band). No new global chrome region is added: Model mounts its right rail inside the window's global `INSPECTOR_RAIL` (sharing `⌘⌥B`, resize persistence, and `tests/region_gate.rs` accounting with Grid and Chart) and enables the global `LEDGER_RAIL` (Console) and status-band run-status trigger on Model view (updating `docs/chrome.md` and `window/frame.rs`).

```
┌─ Spine ─┐ ┌─ Centre Workspace (flush #ffffff / #111317) ───────────────────────┐ ┌─ Floating Right Rail (~332 pt, collapsible ›) ─┐
│  ● src  │ │ Title · 2 tables · 1 join    [+ Add join] Rediscover [Diagram|List|Model file] │ │ world_cities → countries        [›]  │
│  │      │ ├────────────────────────────────────────────────────────────────────┤ │ country = name · N:1  [⇄ Flip]       │
│  ◉ mdl  │ │ [+ Reference datasets 2]                                           │ │                                      │
│  │      │ │                                                                    │ │ MATCH BALANCE                        │
│  ● stp  │ │   ┌─ ENTITY ──────┐                    ┌─ REFERENCE ────┐          │ │ world_cities  86.1% · 4,629 empty R  │
│         │ │   │ world_cities  │───● 86.1%/94.8%────│ countries      │          │ │ [████████████████░░░░]               │
│         │ │   │ 33,237 rows   │   4,629 unmatched  │ 249 rows       │          │ │ countries     94.8% · 13 dropped     │
│         │ │   └───────────────┘                    └────────────────┘          │ │ [███████████████████░]               │
│         │ │                        [Fit | - 100% +]                            │ │                                      │
│         │ ╞═════════════════════════ drag splitter ════════════════════════════╡ │ JOIN TYPE                            │
│         │ │ [All joins*] [Unmatched left 4,629] [Unmatched right 13] [Matched] │ │ [Left][Inner][Right][Full]           │
│         │ │                              33,237 output rows · 4,629 unmatched ⌄│ │ [Semi][Anti] [Cross]                 │
│         │ ├────────────────────────────────────────────────────────────────────┤ │ Keeps every world_cities row...      │
│         │ │ Rules first  (Drop " region" +608·0) (Ignore hyphens +184·0)       │ │                                      │
│         │ │ Active fixes (✓ Drop " region" ×) (✓ Timor Leste→Timor-Leste ×)    │ │ CAN THIS JOIN BE TRUSTED?            │
│         │ │ VALUE              ROWS   SHARE       FIX                          │ │ ● No row is counted twice            │
│         │ │ United States     3,395   █████░░░    [Use United States of…] ...  │ │ ● No empty keys                      │
│         │ │ Kosovo (XK)          21   █░░░░░░░    Not in countries  Choose…    │ │ ● 4,629 world_cities rows unmatched  │
│         │ │                                                                    │ │                                      │
│         │ └────────────────────────────────────────────────────────────────────┘ │ WHAT IT MAKES                        │
│         │                                                                        │ world_cities_joined_countries        │
│         │                                                                        │ 33,237 rows · columns (kind colours) │
│         │                                                                        ├──────────────────────────────────────┤
│         │                                                                        │ Previews live · waits for Save       │
│         │                                                                        │ [Reset]     [ Keep as a step  ⌘S ]   │
└─────────┘                                                                        └──────────────────────────────────────┘
```

#### Pane header and views

- **Left side:** Screen title (e.g. `World cities joined to countries` for a single-join model, or the Protocol/model name for multi-join models) and compact summary counts (`5 tables · 4 joins · 2 need attention`, using thousands separators and plain wording, never `unclear`).
- **Right side:**
  - **`+ Add join` button:** the single direct join-creation trigger in the pane header (retiring duplicate header/inspector button confusion while keeping `+` drag ports on diagram cards and `+ Join` inside `List` view). Clicking `+ Add join` opens a **compact inline popover** anchored directly beneath the button (`meridian_egui::Popover::show`) with: left table/column picker, right table/column picker, pre-filled with the highest-overlap candidate pair oriented **many-to-one**, a live sampled overlap line (`86.1% of city rows match (28,608 of 33,237)`), and `Cancel` / `Create join`. Creating a join stages it in memory, selects it on the diagram, opens it in the right rail, and refreshes the bottom strip immediately.
  - **`Rediscover` button:** keeps its existing async worker behaviour (`discovery::RunningPass`) and prints a clear status summary even when nothing new is found.
  - **View segmented control:** `Diagram | List | Model file` (renaming `Ossie file` to `Model file`).

#### Layer 1: Dominant Model Diagram (top centre)

- **Default share:** occupies ~68% of the centre workspace height (with a 150 pt minimum when the bottom strip is dragged up), ensuring the graph always leads and never feels letterboxed.
- **Table cards (`brightfield-render::model_scene`):**
  - Eyebrow row: plain role label (`Entity`, `Event`, `Reference`, `Bridge`, `Snapshot`, `Needs role`; if the role is marginal, a subtle outlined marker beside the label matching `docs/model-roles-and-combined-tables.md`) plus a subtle `Derived` badge when the table comes from a derived Protocol step, and thousands-separated row count (`33,237 rows`).
  - Title: dataset/table name.
  - Columns: up to four prioritised columns (active join keys highlighted subtly, primary keys, FineType-classified columns, remaining columns), each drawn with Brightfield's shared column-kind glyph and colour, plus `+<N> more` footer when more columns exist.
  - `+` drag connector ports appear on hover or selection for direct column-to-column or card-to-card drag joining.
- **Soft dimming on selection (fixing solid-grey cards):** when a table or join is selected, unrelated cards stay on `pal.card` fill with reduced text/border opacity (~48% opacity equivalent blended cleanly against canvas in both Light and Dark modes) rather than filling the card background with `pal.dimmed`. Every card remains readable and clickable.
- **Uniform in-edge pills (never overlapping cards):**
  - Every join (whether 1 join between 2 tables or 10 joins across a complex schema) renders as a compact rounded pill centred inside its connecting edge (`model_scene::lay_out` guarantees spacing and overlap avoidance against all cards and sibling pills, widening edge gaps automatically for 2-table graphs so the pill sits cleanly on the connector with generous margins).
  - Status dot colour reflects `JoinSummaryView::severity`: **green** (clean match, 0 unmatched, 0 fan-out), **amber** (any unmatched rows, always staying amber while unmatched > 0), **red** (true duplicate-key fan-out), or **neutral grey** (Cross join).
  - Pill text comes directly from `JoinSummaryView::edge_pill_text` (e.g. `86.1% / 94.8% · 4,629 unmatched`, `N:1 · 100%`, `N:M · +1,240 extra`, `Cross · 8,276,013 rows`, `Anti · 4,629 unmatched`), using **row percentages** from `JoinProfile` once measured (falling back cleanly to `Measuring…` while the worker runs, never showing conflicting distinct-value percentages beside row percentages).
- **Canvas floating controls:**
  - Top-left: quiet opt-in `+ Reference datasets [N]` pill (collapsed at rest, toggling the existing reference-join shelf from `docs/reference-joins.md` without cluttering the ERD).
  - Bottom-centre: quiet zoom/fit pill (`Fit | - 100% +`, bound to `f` fit-to-pane just like the Protocol graph).

#### Layer 2: Narrowed, foldable bottom strip (bottom centre)

- **Default height and collapse rules:**
  - Opens at ~30% of centre height (clamped to 170 to 228 pt by default so 4 to 5 data rows sit cleanly below the graph without overpowering it), resizable smoothly via a 7 pt horizontal drag splitter up to 55% of centre height, and foldable via `⌄` / `⌃` (or dragging below 56 pt) to a single **36 pt summary bar**.
  - **Console auto-yield:** when Brightfield's bottom Console (`Run log | Problems | Versions | Editor`) opens and remaining vertical room would drop below comfortable bounds, the Model bottom strip automatically folds to its 36 pt summary bar (restoring its previous height when Console closes) so neither the graph nor rows are ever squeezed off-screen.
- **Header bar (always visible even when folded):**
  - Left side tabs:
    - `All joins [N]`: shown whenever the model has 2 or more joins. Lists every join as one scannable row: `left → right`, key columns, Left mini match bar + %, Right mini match bar + %, observed cardinality, and status badge (`Clean`, `4,629 unmatched`, `+1,240 extra`, or `Cross`). Clicking a row selects that join on the diagram, updates the right rail, and switches to its unmatched tab (or stays on `All joins` if clicking just to inspect; double-click or clicking the status badge jumps directly to unmatched rows).
    - `Unmatched <left> [N]`, `Unmatched <right> [N]`, `Matched [N]`: shown for the active join when `kind != Cross`. When `kind == Cross`, those three tabs are replaced by one `Cartesian product [N rows]` tab explaining that every row from both non-empty tables pairs with every row of the other and no keys are compared.
  - Right side roll-up totals: active join's output row count (`33,237 output rows`), plus model-wide warning badges when multi-join (`1 fan-out`, `494 unmatched`, or `All clean`), and the fold toggle (`⌄` / `⌃`).
- **`Rules first` strip and pill-level undo (shown above the unmatched table on equality joins):**
  - **`Rules first` row:** lists candidate upfront rules discovered for this join (see Section 3), each showing its plain title and exact full-column impact (`+608 rows · 0 broken`, or amber `+618 rows · 1,006 broken` if any existing match would break). Clicking an inactive rule pill applies it immediately to the live preview.
  - **`Active fixes` pill row (shown whenever `>= 1` rule, mapping, or exclusion is active):** every applied rule (`✓ Drop trailing " region" ×`), value mapping (`✓ Timor Leste → Timor-Leste ×`), value exclusion (`✓ Exclude "test" ×`), or NULL exclusion (`✓ Exclude NULLs ×`) appears as its own dismissible pill with an inline `×` for **pill-level undo**.
  - **SQL implementation peek:** hovering any rule or fix pill (or clicking a quiet `Show SQL` toggle at the end of the active-fixes row) shows the exact DuckDB SQL expression that rule emits into `<table>_clean_keys` (for example `regexp_replace("region", ' region$', '')`), so analysts can verify how every rule works without leaving the Model screen.
- **Unmatched values table (`Unmatched <left>` and `Unmatched <right>`):**
  - Displays up to 50 top unmatched values sorted by row count descending (plus a separate `NULL` key row with `Exclude NULLs` toggle when NULLs exist).
  - Columns: `<table.column>`, `Rows` (thousands-separated), `Share` (proportional bar), and `Fix`.
  - **Resolutions:**
    - When a safe one-click suggestion exists (subject to the standalone one-click ranking rules), offers `Use <target>` beside `Choose…`.
    - When no candidate meets the similarity floor (`0.72`), for genuine gaps like `Tonga`, `south of the Fiji Islands`, or `Kosovo (XK)`, renders a calm italic `Not in <table>` note beside a quiet `Choose…` button (allowing manual override or `Exclude rows` if desired, without ever pushing a wrong near spelling).
    - Clicking a row or `Open in Grid` opens the corresponding diagnostic slice in the Grid view (`docs/model-joins.md`).

#### Layer 3: Docked collapsible floating right rail (~332 pt default)

Rendered as a B · Crisp Studio floating lifted panel (`14 px` radius, `#f8f9fb` Light / `#16181e` Dark) with a `›` collapse button in its top-right corner (collapsing to a 38 pt stub with `‹`, identical in feel to Grid and Chart's right rail). On narrow viewports (`960 x 640`), the rail narrows cleanly to 288 pt (or collapses on demand) while keeping every section scrollable inside its own bounded scroll area.

When a **join** is selected (default on landing if at least one join exists):

1. **Header:** `<left> → <right>` (`×` for Cross), key clause summary (`country = name · N:1`) with an inline `Edit keys` trigger and a `⇄` flip-direction button (swapping left and right tables cleanly), plus collapse `›`.
2. **Match balance** (titled **`Rows included`** on Cross): two stacked horizontal bars (one for the left table, one for the right table) whose fill share, colour, and right-aligned text come strictly from `JoinSummaryView` (Section 2).
3. **Join type:** compact 4+3 grid of all seven clickable Venn glyphs (`Left`, `Inner`, `Right`, `Full`, `Semi`, `Anti`, `Cross`, with only the active glyph in Cobalt and the other six neutral), followed by a crisp boxed **plain-English sentence** stating exact output row count and what is kept, kept with empty fields, or dropped.
4. **`Can this join be trusted?`:** three structured status rows (green/amber/red/neutral dot + bold headline + one-line detail), driven strictly by `JoinSummaryView`:
   - **Row multiplication check:** green (`No row is counted twice`) on `1:1`, `N:1`, `Semi`, and `Anti`; calm neutral info (`Each <left> row matches ~N <right> rows (normal one-to-many)` with a `Flip to N:1` button) on ordinary `1:N` where left is unique and right is non-unique; **red** (`Rows are multiplied: +<N> extra rows`) strictly on `N:M` (duplicate keys on both sides), accompanied by `Inspect duplicates` and `Deduplicate <table>` buttons; on Cross, neutral/amber Cartesian product notice naming `left × right = output rows`.
   - **Empty keys check:** green (`No empty keys`) or amber (`<N> rows have empty keys` with `Exclude NULLs` quick toggle); replaced on Cross by `Neither table is empty` (or amber `One table is empty: output has 0 rows`).
   - **Unmatched rows check:** always amber whenever `left_unmatched > 0 || right_unmatched > 0` (on non-Cross, non-Anti joins), naming BOTH sides' unmatched counts clearly (`4,629 world_cities rows unmatched` / `13 countries rows have no match`); green only when both sides have 0 unmatched rows; on Anti, explicitly reports how many unmatched rows are kept and matched rows excluded; omitted on Cross.
5. **`What it makes`:** output step name (`world_cities_joined_countries`), exact output row count, optional right-column prefix field (hidden on `Semi` and `Anti`), and the output column list rendered with Brightfield's column-kind glyphs and colours (omitting right-side columns on `Semi` and `Anti`).
6. **Pinned footer:** one-line status note (`2 key fixes staged as an upstream clean step · waits for Save`, or `Up to date with Protocol`), a plain `Reset` button when unsaved edits exist, and the screen's single filled Cobalt button (**`Keep as a step ⌘S`** for an unmaterialised or dirty join, switching to plain once saved so `Run ⌘↩` takes the fill).

When a **table card** is selected:

- Header shows `<table_name>`, role + thousands-separated row count (`Entity · 33,237 rows`), a quiet `Join` pill to return to the active join inspector, and collapse `›`.
- Sections: **Table role** (plain description + marginal score breakdown if marginal + `Change role…` with plain-language definitions for `Entity`, `Event`, `Reference`, `Bridge`, `Snapshot`, `Needs role`), **Table actions** (`Fold into…` with tooltip *"Packs this lookup table into a single structured column on its parent table"*, `Unfold`, `Split` for combined tables, `Leave out` / `Include`, `Retype column…`, `Open in Grid`), and **Columns** with column-kind glyphs and key badges.

### 2. Join-type-accurate `JoinSummaryView` contract

One pure function in `brightfield-engine::join_profile`, `JoinSummaryView::from_profile(profile: &JoinProfile, kind: JoinKind) -> JoinSummaryView`, computes all displayed percentages, bar labels, trust checks, edge pill text, bottom tab visibility, and output row counts. Both Model and Grid read this struct exclusively so no UI branch can drift out of sync with join semantics.

| Join kind | Left bar label & % | Right bar label & % | Output rows | Fan-out check | Unmatched check | Edge pill & severity |
| --- | --- | --- | --- | --- | --- | --- |
| **Left** | `<L%> matched · <LU> empty right` | `<R%> matched · <RU> dropped` | `L_total + extra` | Calm on `1:1`/`N:1`/`1:N`; red strictly on `N:M` | Amber if `LU > 0 \|\| RU > 0`; green if both 0 | `<L%> / <R%> · <LU+RU> unmatched` (amber if any unmatched, red if `N:M`, green if clean) |
| **Inner** | `<L%> matched · <LU> dropped` | `<R%> matched · <RU> dropped` | `L_matched + extra` | Calm on `1:1`/`N:1`/`1:N`; red strictly on `N:M` | Amber if `LU > 0 \|\| RU > 0`; green if both 0 | `<L%> / <R%> · <LU+RU> dropped` |
| **Right** | `<L%> matched · <LU> dropped` | `<R%> matched · <RU> empty left` | `R_matched + RU + right_extra` | Calm on `1:1`/`N:1`/`1:N`; red strictly on `N:M` | Amber if `LU > 0 \|\| RU > 0`; green if both 0 | `<L%> / <R%> · <LU+RU> unmatched` |
| **Full** | `<L%> matched · <LU> empty right` | `<R%> matched · <RU> empty left` | `L_total + RU + extra` | Calm on `1:1`/`N:1`/`1:N`; red strictly on `N:M` | Amber if `LU > 0 \|\| RU > 0`; green if both 0 | `<L%> / <R%> · <LU+RU> unmatched` |
| **Semi** | `<L%> kept · <LU> dropped` | `<R%> matched (no columns added)` | `L_matched` | Always green (`Semi` never multiplies rows) | Amber if `LU > 0` (notes `RU` if `> 0`); green if `LU == 0` | `Semi · <L%> kept` |
| **Anti** | `<LU%> kept (<LU>) · <LM> excluded` | `0% in output (filter only)` | `L_unmatched` | Always green (`Anti` never multiplies rows) | Neutral/good: reports `<LU>` kept and `<LM>` excluded | `Anti · <LU> kept` (neutral/good) |
| **Cross** | `100% · all <L> paired` (or `0% · other table empty`) | `100% · all <R> paired` (or `0% · other table empty`) | `L_total × R_total` | Cartesian product notice (`L × R = out`; amber only if `out > 1,000,000` or either side empty) | Omitted (no keys compared); hides unmatched/matched tabs and rules | `Cross · <out> rows` (neutral) |

**Always-amber invariant:** whenever `kind` is `Left`, `Inner`, `Right`, `Full`, or `Semi` and any unmatched rows exist (`left_unmatched_rows > 0 || right_unmatched_rows > 0` for `Left`/`Inner`/`Right`/`Full`, or `left_unmatched_rows > 0` for `Semi`), `severity` is at least `Warning` (amber) unless superseded by `Danger` (red `N:M` fan-out).

**Default orientation and strictly-`N:M` red fan-out (unified across Model, Grid, and Spine):**

- When creating a join (via `+ Add join`, card-to-card drag, or discovery suggestion), if one candidate key column is unique (`distinct == non_null_rows`) and the other is non-unique, Brightfield orients the join **many-to-one** (`non_unique_table -> unique_table`, e.g. `world_cities -> countries`).
- `JoinProfile::has_fanout_warning`, `JoinSummaryView`, Spine warning marks (`join_profile_warning_mark`), and `brightfield_ossie::verify::apply_evidence` all share one pure rule based on observed cardinality:
  - `1:1` and `N:1` (right key unique, `left_extra_rows == 0`): green `No row is counted twice`.
  - `1:N` (left key unique, right key non-unique, `left_duplicate_keys == 0 && right_duplicate_keys > 0`): calm neutral info (`Each <left> row matches ~<avg> <right> rows (normal one-to-many)`) with a `Flip to N:1` button. Never red; Grid hides the `Duplicates` tab on calm `1:N` joins.
  - `N:M` (duplicate keys on **both** sides: `left_duplicate_keys > 0 && right_duplicate_keys > 0`, producing `left_extra_rows > 0` on Left/Inner/Full or `right_extra_rows > 0` on Right): **red** `Row multiplication` warning naming the duplicating column and exact `+extra rows`, with `Inspect duplicates` and `Deduplicate <table>`, and Grid shows the `Duplicates` diagnostic tab.

### 3. Upfront rules engine, `KeyRule` schema, and SQL generation

#### Structured `KeyRule` model (`brightfield-ossie` and `brightfield-engine`)

Extend `KeyCleaning` in `crates/brightfield-ossie/src/model.rs` and `JoinCleaningSpec` in `crates/brightfield-engine/src/join_profile.rs` with a backward-compatible `rules: Vec<KeyRule>` field (plus `ignore_hyphens_and_spaces` either as a `KeyRule` variant or `KeyNormalise` flag; keeping `KeyNormalise`'s four existing booleans intact for round-trip compatibility with existing YAML and SQL headers):

```rust
pub enum KeyRule {
    TrimSpaces,
    IgnoreCase,
    StripAccents,
    StripSpaces,
    IgnoreHyphensAndSpaces,
    StripPrefixWord { side: CleanSide, column: String, word: String },
    StripSuffixWord { side: CleanSide, column: String, word: String },
}
```

- Existing `model.ossie.yaml` files and `-- brightfield-join:` headers with only `normalise: { trim_spaces, ignore_case, strip_accents, ignore_whitespace }` read cleanly and map directly into the same pill list and SQL emitter.
- Every `KeyRule` has a deterministic human label (e.g. `Drop trailing " region"`, `Ignore hyphens & spaces`) and a deterministic `sql_preview(&self, col: &str) -> String` used both by the SQL emitter and by the pill-level SQL peek tooltip/drawer.

#### Whole-column rule discovery and scoring (`brightfield-engine::join_profile`)

During `compute_join_profile` (on equality joins with a single key clause or per equality clause when `left_unmatched_rows > 0 || right_unmatched_rows > 0`), the engine evaluates candidate upfront rules not yet active:

1. **Symmetric rules:**
   - `Trim spaces & ignore case` (combined when both help, or individual when only one recovers rows)
   - `Strip accents`
   - `Ignore hyphens & spaces` (strips ASCII hyphens, Unicode dashes `\u2013`/`\u2014`, underscores, and whitespace on both sides)
   - `Strip spaces` (if distinct from hyphens & spaces)
2. **Prefix/suffix word-removal rules (bounded, deterministic, both sides):**
   - For each side (`Left` unmatched values against all `Right` key values, and `Right` unmatched values against all `Left` key values, scanning up to the top 500 unmatched distinct values per side) where an unmatched value contains a space-separated token boundary, test whether stripping its leading token (`"<word> "`) or trailing token (`" <word>"`) produces an exact (case- and accent-folded) match against the opposite side's full key set (matched or unmatched).
   - Aggregate candidate `(side, column, prefix/suffix word)` rules across unmatched values. Keep candidates that recover at least 2 rows (or at least 2 distinct values, or 1 value with `>= 2` rows).
3. **Full-column impact verification (`recovered_rows` AND `broken_rows`):**
   - For every surviving candidate rule (capped at top 8 candidates before SQL verification so profiling stays fast), compute over the **entire** key column in DuckDB:
     - `recovered_rows` / `recovered_distinct`: currently unmatched rows/values that now match.
     - `broken_rows` / `broken_distinct`: currently matched rows/values that would *stop* matching if the rule were applied.
   - Surface only rules with `recovered_rows > 0`. Sort rules with `broken_rows == 0` first (descending by `recovered_rows`), followed by any rule with `broken_rows > 0` clearly tagged with an amber `N broken` badge (never silently hiding damage).

#### Deterministic SQL emission (`join_sql.rs`)

In `<table>_clean_keys`, transformations execute in a fixed, readable order:

1. **Per-column word-removal rules** (`StripPrefixWord` / `StripSuffixWord`, emitted with case-insensitive boundary check, e.g. `CASE WHEN lower(right(CAST("region" AS VARCHAR), 7)) = ' region' THEN left(CAST("region" AS VARCHAR), length(CAST("region" AS VARCHAR)) - 7) ELSE CAST("region" AS VARCHAR) END`).
2. **Explicit value mappings (`CASE <step_1_expr> WHEN ... ELSE <step_1_expr> END`):** running after word-stripping guarantees both that a hand pick made in the UI after enabling a rule matches the exact post-rule value displayed in the unmatched list (e.g. `"West Fiji" -> "Fiji"`) and that a hand-picked target value can never be stripped or altered by a generic word rule.
3. **Symmetric normalisation:** `CAST(expr AS VARCHAR)` -> `trim` -> `lower` -> `strip_accents` -> `regexp_replace(..., '[-\u2013\u2014_\s]+', '', 'g')` for `IgnoreHyphensAndSpaces`, or `\s+` for `StripSpaces`.

When only in-place mappings and/or word-strip rules are active (no symmetric normalisation), `SELECT * REPLACE (...)` updates the key column in place with zero `__join_key_*` helper columns. When symmetric normalisation is active, `__join_key_<col>` is generated for the join condition and stripped cleanly from the joined step's output (`docs/model-joins.md`).

### 4. Derived tables in Model

Model represents the analytical tables and relationships of the Protocol without duplicating every step in the Protocol graph:

- **Default visibility rule:**
  - **Included on the Model canvas:** all base (silver) source tables, all accepted reference datasets, and **any derived Protocol table that participates in a join** (either as `from` or `to` of a relationship in `model.ossie.yaml`).
  - **Excluded from Model by default:** plumbing steps (`load_*`, `raw_*`, `silver_*`, `*_clean_keys`, `*_failed` quarantine tables), materialised join steps (`-- brightfield-join:` or `operation: join-tables`, which are already represented as join edges on the ERD rather than duplicate cards), and unjoined intermediate shaping steps (filters, sorts, renames, terminal summaries).
- **Schema metadata (`brightfield-ossie::DatasetMeta`):** add optional `derived: bool` (`#[serde(default, skip_serializing_if = "is_false")]`) and `source_step: Option<String>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`). Existing Ossie files without these keys default to base tables cleanly.
- **Adding a derived table to Model:**
  - The `+ Add join` inline popover groups selectable tables into `Source tables` (base + reference) and a quiet `Derived tables` section listing non-plumbing, non-join derived Protocol tables. Creating a join that references a derived table adds it to `model.ossie.yaml` with `derived: true` and renders it on the diagram with a subtle `Derived` eyebrow beside its role.
  - `join_sync::sync_grid_join_to_model` is extended so Grid `&` joins whose inputs are non-plumbing, non-join derived Protocol tables also sync cleanly into `model.ossie.yaml` (inserting the derived dataset node if absent), while joins built on top of an already-materialised join step stay out of the ERD.
  - Dropping the last relationship touching a `derived: true` dataset removes that derived card from `model.ossie.yaml` (leaving the Protocol step untouched) so Model never accumulates orphaned derived nodes.

### 5. Explicit Save and Run lifecycle

Model now aligns with Brightfield's explicit run model (`docs/chrome.md` and Grid joins) while preserving the two-tier split between lightweight Model relationships and materialised Protocol steps:

- **Live in-memory staging:** changing a join's type, keys, direction, rules, mappings, exclusions, adding/dropping a join, reshaping a table (`Fold into`, `Split`, `Change role`, `Retype column`), or editing the `Model file` text mutates an in-memory staged `Model` + `JoinWorkbenchState` and immediately refreshes `JoinProfileWorker` previews (using read-only CTEs over the existing DuckDB tables, just as Grid drafts already do). Nothing is written to `model.ossie.yaml`, `arcform.yaml`, or `steps/*.sql`, and `arc run` is not called.
- **Two-tier commit (`Keep as a step` vs `Save ⌘S`):**
  - **`Keep as a step`** (right rail footer button for an unmaterialised or edited join): opts the selected join into `arcform.yaml` (writing/updating its `*_clean_keys` and join SQL steps, guarded by `check_rewrite_schema_guard` for committed joins, and reordering pre-join cleans ahead of the join) and saves all pending `model.ossie.yaml` edits in the same commit.
  - **`Save` (`⌘S`):** writes pending `model.ossie.yaml` changes (including table reshapes and exploratory relationships) and updates any already-materialised join steps (and silver steps where required), without forcing exploratory unmaterialised edges onto the Spine.
  - Neither action auto-runs `arc`. Committed new or edited steps are marked **not run / stale** on the Spine, dirty state clears, and **`Run ⌘↩`** immediately becomes the window's single filled Cobalt button.
- **`Open in Grid` and clicking unmatched rows before Run:**
  - When a join or table has staged edits or is saved-but-unrun, clicking an unmatched row or **`Open in Grid`** opens a **read-only live CTE preview** over the existing DuckDB tables (reusing the same read-only CTE sub-grid path as Grid join drafts) without writing disk or triggering `arc run`. Once `Run` executes, the Spine node holds the materialised table.
- **`Model file` editor and `Rediscover`:**
  - `Model file` edits parse on pause into the staged in-memory `Model` (showing parse errors inline without mutating disk or running silver on blur) and commit only on explicit `Save`.
  - `Rediscover` merges new discovery proposals directly into the staged model when there are no unsaved edits; if unsaved edits exist, it surfaces a calm inline notice offering to merge or discard rather than silently overwriting staged work.
- **Walking away / Undo:**
  - `Reset` in the right rail footer (or `⌘Z` undo stack) reverts staged edits cleanly.
  - Leaving the Model pane with unsaved edits follows Brightfield's non-blocking dirty-state pattern (inline Save / Discard prompt rather than silently writing or discarding).

### 6. Grid `&` join parity

Grid's `&` (`join-tables`) workflow and committed join step inspection keep their compact top-docked workbench above the Grid rows (leaving Grid's right rail on `Columns` and preserving the `All | Matched (J) | Left Unmatched (L) | Right Unmatched (R) | Duplicates` diagnostic tabs). Through the shared `join_ui/` module family, Grid automatically gains:

- `JoinSummaryView` join-type-accurate stacked bars, plain-English join sentence, Cross/Anti/Semi accuracy, and calm `1:N` vs red `N:M` fan-out checks.
- The `Rules first` strip with whole-column `recovered_rows` / `broken_rows`, pill-level `×` undo, and SQL peek.
- Plain `Not in <table>` notes for genuine gaps and always-amber unmatched status.
- Plain join cast errors naming both columns and one offending value (never `_bf_jk_*`).

### 7. Module decomposition (`join_ui/` and Model hosts)

To respect `docs/source-layout.md`'s 5,000-line ceiling and keep Model and Grid cleanly separated over shared primitives:

- **`brightfield-engine::join_profile`** (and a child `join_profile/rules.rs` if needed to stay well below 5,000 lines): `JoinSummaryView`, `JoinSeverity`, `KeyRule`, upfront rule discovery + whole-column `recovered_rows`/`broken_rows` evaluation, calm `1:N` vs red `N:M` logic, and many-to-one orientation helper.
- **`brightfield-ossie`:** `KeyRule` on `KeyCleaning`, `derived` + `source_step` on `DatasetMeta`.
- **`brightfield-render::model_scene`:** soft opacity dimming for unselected cards (replacing solid-grey `pal.dimmed` fills), `Derived` card eyebrow, uniform in-edge pills driven by `JoinSummaryView` row metrics with guaranteed edge clearance, and thousands-separated row counts.
- **`brightfield-shell::join_ui/`** (replacing the 4,946-line `join_profile_ui.rs`):
  - `join_ui/mod.rs` & `join_ui/state.rs`: `JoinWorkbenchState`, `JoinWorkbenchAction`, `JoinWorkbenchMode`, `MappingPopoverState`, pill-level undo helpers.
  - `join_ui/venn.rs`: seven Venn join-type glyphs and plain-English sentence renderer.
  - `join_ui/rules.rs`: `Rules first` strip, `Active fixes` dismissible pill bar (`×`), and SQL expression peek.
  - `join_ui/unmatched.rs`: left/right unmatched value tables, `Not in <table>` notes, `Choose…` popover, `NULL` key row, and `All joins` overview table.
  - `join_ui/inspector.rs`: Model's docked collapsible right-rail join inspector (`Match balance`, `Join type`, `Can this join be trusted?`, `What it makes`, pinned `Keep as a step` footer).
  - `join_ui/grid_strip.rs`: Grid's compact top workbench and diagnostic `All | Matched | Left Unmatched | Right Unmatched | Duplicates` tab strip.
- **`brightfield-shell::model_pane.rs`, `model_inspector.rs`, `window/join_workbench.rs`, `join_sql.rs`, `join_sync.rs`:**
  - Inline `+ Add join` popover (with base + derived table groups and overlap-ranked many-to-one defaults).
  - Three-level layout host in `model_pane.rs` / `window/join_workbench.rs` (dominant Diagram + resizable/foldable bottom strip with Console auto-yield + docked collapsible right rail hosting `join_ui/inspector.rs` or `model_inspector.rs`).
  - Explicit Save/Run staging for Model edits and `join_sql.rs` / `join_sync.rs` support for `KeyRule` SQL emission and derived-table sync.

## Calls made on Hugh's behalf

These implementation defaults follow settled rulings and are noted here for confirmation during spec review:

- **Global `INSPECTOR_RAIL` and `LEDGER_RAIL` on Model view:** Model mounts its collapsible right rail inside the window's global `INSPECTOR_RAIL` (sharing `⌘⌥B`, resize persistence, and region-gate accounting with Grid and Chart) and enables the global `LEDGER_RAIL` (Console) and status-band run-status trigger on Model view (updating `docs/chrome.md` and `window/frame.rs`).
- **Word-removal rules run before `CASE` mappings, and rule discovery scans both sides:** running `StripPrefixWord` / `StripSuffixWord` before explicit `CASE` mappings guarantees hand picks match post-rule UI values and cannot be stripped by generic rules; scanning unmatched values on both sides catches suffix/prefix noise on lookup tables as well as left tables.
- **Materialised join steps excluded from `Derived tables`:** single-table derived steps (such as `quake_regions`) join cleanly into Model, while materialised join steps stay out of the derived-table pool so chained joins do not duplicate existing join edges as extra cards on the ERD.
- **`Model file` and `Rediscover` staging:** `Model file` edits stage in memory until explicit `Save` (no auto-write on pause or auto-run on blur), and `Rediscover` confirms before touching unsaved staged edits.
- **Default bottom-strip height and Console auto-yield:** bottom strip opens at ~30% of centre height (clamped to 170 to 228 pt), folds to 36 pt on chevron click or dragging below 56 pt, and automatically folds to 36 pt when Brightfield's bottom Console opens (restoring when Console closes).
- **Candidate rule discovery bounds:** prefix/suffix word-removal rules scan up to the top 500 unmatched values per side, require recovering at least 2 rows (or 2 distinct values), verify at most the top 8 candidates over the full DuckDB column, and sort zero-broken rules first.
- **SQL peek presentation:** hovering any rule or active-fix pill shows its DuckDB SQL expression in a tooltip, with an optional `Show SQL` toggle on the active-fixes row to inspect all staged expressions at once without leaving Model.
- **Orphaned derived table cleanup:** dropping the last join attached to a `derived: true` table removes that derived card from `model.ossie.yaml` while leaving its Protocol step intact.
- **Table-reshape staging:** Model table actions (`Fold into`, `Split`, `Change role`, `Retype column`) join the same explicit Save staging as joins so no single click silently writes disk or triggers `arc run`.
- **Flip-direction control:** a compact `⇄` button in the right rail's join header lets an analyst reverse left and right tables on an existing join (for example turning an explicit `1:N` into `N:1`) without recreating it.

## What is left to the builder

- Exact internal struct/helper layout inside `join_ui/`, `join_profile/rules.rs`, and `window/join_workbench.rs`, provided every file stays well under 5,000 lines and follows `docs/source-layout.md`.
- Exact pixel padding, animation easing curves (honouring `appearance::reduce_motion()` and zero idle repaints), and wrapping thresholds at `960 x 640`, provided every control stays clickable and unclipped and all existing `minimum_size` and `egui_kittest` invariants hold.
- Test fixture construction and organisation across unit tests (`brightfield-engine`, `brightfield-ossie`, `brightfield-render`) and shell end-to-end tests (`brightfield-shell`).
- Updating `docs/model-joins.md`, `docs/model-roles-and-combined-tables.md`, and `changelog.d/` when implementation lands.
