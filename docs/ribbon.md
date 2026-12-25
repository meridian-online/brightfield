# The ribbon

The ribbon is the window's row of commands for the stage of the work in hand. Its tabs sit in the title band after the document's name. At rest it is collapsed to those tabs: a press on a tab drops that tab's commands in a row under the title band, as a menu title drops its menu, and an analyst who wants the row always on screen opens the ribbon and leaves it open, when the selected tab's commands sit in a band of their own under the title band. This doc says what each tab lists, how a command reads against what the window holds, and how a command that cannot act says why. Read it before changing the ribbon's tabs, its command row, or the way a refused key speaks.

## What it draws

- **Four stage tabs and a contextual tab.** The stages are Connect, Shape, Model and Publish, in that order. The contextual tab follows a divider and is named for what the canvas holds and the node it holds: `Grid · ranking` over a node's grid, `Chart · <dashboard>` over a chart, `Graph` or `Graph · <node>` over the graph, `Model` over the model pane, and `Step · <step>` over a step's own pane. The front door draws no ribbon.
- **The tabs stop short of Share and Run.** The title band draws Run at its right end first, then Share, or the progress readout that stands in Run's place while a run is under way, and the tabs after the name, no wider than the room left before them, so a narrow window cuts the last tabs rather than covering either. Before any tab is cut the contextual tab gives up its node's name, which the pane header says too (`the_contextual_tab_gives_up_its_nodes_name_before_a_tab_is_cut`). While the band's Name and Location fields are open, the Name field keeps its room before the tabs do. A tab cut away is not recorded as a control, and a refused key's sentence is not anchored to it. The band measures the tabs' width on the frame they first say something new and lays its other controls out against it.
- **The command row is its own region,** `RIBBON_BAND` in `brightfield_workbench::arrangement`, declared after the title band at the title band's height. It is a band that may be put away whole (`Collapse::Away`), since the tabs that bring it back are drawn elsewhere. A rail is reopened from its own strip and so collapses onto it, unless it names the control drawn elsewhere that brings it back, as the console does (`docs/chrome.md`). Open, the row stands under the title band in the raised tone of the window's sheets. Because the ribbon starts collapsed by default, the default window size (`chrome_budget`) and the panel tiles' first layout (`boot_tile_body`) omit the band's height.
- **A tab lists groups of commands.** A stage tab leads with its built operation forms, in arc's order, so a form joins its tab the day it is built. The Grid tab leads with the forms its foot row asks for, the filter and the sort. The rest of each tab is `brightfield_keys::ribbon`'s taxonomy. A command a tab's forms already list is not listed again, and a group left empty is not drawn.
- **Overflow stays labelled behind `More (N)`.** When a tab's commands (such as Shape's operation forms, or any tab at a narrow width or once grid-focus keycaps widen the buttons) would exceed the band's width, the row never collapses commands into unlabelled icon-only squares or shortcut-only pills. Instead it keeps every visible command with its full label and active keycap, preserves compact trailing stage taxonomy groups alongside the leading operation forms where room allows, and places the remaining commands into a trailing `More (N)` button that opens a scrollable popover menu (`meridian_egui::Popover::show_menu`) with full labels, active keycaps, and unavailable reasons. Escape dismisses the overflow menu before a dropped ribbon row or any lower handler.

## Collapse and the dropdown row

- **The ribbon is collapsed at rest,** and its commands come when asked for, by a press on a tab or the tab's key.
- **⌥R, View › Toggle ribbon, or a double click on a tab** opens the ribbon, to be left open, and collapses it to its tabs again. Collapsed, the command row's band is not drawn and the canvas takes its height.
- **A tab clicked on a collapsed ribbon drops that tab's commands** in a row under the title band, the window's width, in the design system's popover. Another tab moves the row to its commands, and the same tab again puts it away, as a menu title does. Escape or a press outside it puts it away too, and choosing a command puts it away and performs the command as the open row would. A tab's key does the same as its click.
- **The collapse is remembered** in the layout file (`SavedLayout::ribbon_collapsed`), defaulting to `true` (collapsed) so the window opens with a single-row header unless a saved layout explicitly sets `ribbon_collapsed: false`. A layout file written before the field existed also opens with the ribbon collapsed. The dropped row is not remembered.

## Key tips while ⌥ is held

- **Holding ⌥ alone puts each key on what it performs.** Each tab shows its key (⌥C, ⌥S, ⌥M, ⌥P, and ⌥X on the contextual tab) as a key tip, and each command on the row shows its keycap as a tip at the end of its label in place of the keycap it draws otherwise. Nothing moves when the tips come and go. A collapsed ribbon shows its tabs' tips, and a dropped row its commands'. `brightfield_shell::ribbon::key_tips_shown` reads the modifiers; ⌥ with Shift, Cmd or Ctrl shows none.
- **⌥ typed into a text field is the field's.** On macOS ⌥ types characters (⌥C types ç), so no tip shows and no tab opens while an egui text field has the keyboard, as the title band's Name and Location fields do while they are open and the palette's query line does, or while an operation's field in place on a column header, or the shelf's column list (its query, or a typed row's field), takes the typing. Neither of those is an egui text field, so the window says so itself: each takes a key held with ⌥ along with the text it types, and the ribbon's tips stay off while it types. A key held with Cmd or Ctrl is still the window's.
- A tip, like a keycap, is drawn only for a key that fires where the keys are now, so none shows while the mark's menus hold the keys.

## How a command reads

`brightfield_shell::ribbon::ribbon_views` reads each command against the window: its name from arc's operation catalogue (`operation_ui::verb_label`, which uses the catalogue title for built operations and the key registry's label for other commands), its icon, the keycap of its first binding that fires where the keys are now (`MeridianApp::dispatch_context`), and the sentence its declared needs give when the window does not meet them (naming any operation by its catalogue title). A command whose key does not fire where the keys are shows no keycap, because a keycap that does nothing when pressed teaches the wrong key. The row, dropped or open, is one of the places the window shows a command's key. The title band's and the pane header's controls draw none at rest and name theirs on hover (`docs/chrome.md`).

A click on a command goes the way a menu command goes: it joins the frame's requests as the verb and is performed by the same arm. The row takes no click on a greyed command.

## How a greyed command says why

- **Pointed at,** a greyed command opens its sentence in the reason popover under it.
- **Its key pressed,** a greyed command's handler refuses it (`MeridianApp::refuse_key`). The handler performs nothing and notes nothing in `keys_answered`, and the sentence is shown for four seconds: under the command when the window drew it (on the row, or Run in the title band, or the progress readout that stands in Run's place during a run), under its stage's tab when only the tab is drawn, and in an Info toast when neither is, as on the front door. `tests/ribbon.rs` presses every Global key of a command that is greyed on the front door and checks its sentence reaches the screen.
- **A canvas key is refused the same way on its own view.** The chart's and the model pane's bare keys (`u` and `e` on a chart, `y`, `r`, `z`, `i` and the shifted join and table keys on the model pane) say their sentence when their view is on the canvas and only what they act on is missing: a join or table picked, an edit to take back, a shelf. Hugh ruled this, for the reason that a key pressed on its own view is meant, so saying nothing makes it look broken. Over another view the key says nothing and passes on, since there the press is a stray one or another handler's key, and a sentence on every arrow over the graph would be noise. `u` is read off a chart too, so its refusal waits for a chart on the canvas. `Esc` with nothing selected stays silent, as it steps back through every layer of the window. A model key's refusal that is not a missing pick (a table not folded, say) stays the reshape's own Error toast.

## Publish tab: Export report as PDF

The Publish tab lists `export-report-pdf` (*Export report as PDF*, paired with `share-protocol` in the Protocol export group), reachable from the Publish ribbon tab, the command palette, and the Report canvas header bar. All three read their enabled state and refusal sentence from the same availability predicate (`Condition::ReportToExport`):

- No bound report file (or no open Protocol with a report): `"This Protocol has no report file."`
- Protocol not run (and no shipped `.results/run-summary.json`): `"Run the Protocol before exporting its report."`
- Latest run failed (non-green outcome): `"Fix the failed run before exporting its report."`
- Unreadable or out-of-folder shipped `.results/run-summary.json`: `"Shipped report results are unreadable."`
- Active run in progress: `"Wait for the run to finish before exporting its report."`
- Active PDF export in progress: `"Wait for the report PDF export to finish."`
- Protocol modified after its last run or holding unsaved step edits: `"Run the Protocol again before exporting its report: the Protocol changed after its last run."` or `"Save and run the Protocol before exporting its report."`

When `export-report-pdf` is invoked, Brightfield prompts for a destination path (defaulting to `<report-stem>.pdf`) and prepares the report and PDF off the UI thread. When any `<!-- guard: ... -->` block references a failed or unrun check, a confirmation modal opens listing each affected check's name, row count (or `not run`), and `risk:` line before compiling and writing the file; confirming writes the flagged PDF with the page-1 summary notice and inline **Premise failed** callouts, while cancelling or pressing `Escape` dismisses the modal without writing a file.

## Rulings made in the build

These were made while Hugh was away and can each be undone without changing what the ribbon offers.

- **F2 on the front door still renames the row under the pointer,** though Rename the Protocol needs a Protocol open; it is refused only where it would act on nothing.
- **⌘S is not refused while an operation is being made,** since Save keeps the operation first whatever else is left to write.
- **The reason's time is the window's frame clock,** not the wall clock, so a test's frames decide when it comes down.
- **The command row's region draws in the rail frame** and not the band frame: the row draws its own 32-point band, and the band frame's margin would push it past the height the arrangement declares.
- **A ribbon command named by both a form and the taxonomy** (the sources browser, on Connect) is listed once, with the forms. It reads "Add sources", the title of the sheet it opens, not its catalogue title "Read a file", since it adds folders and databases too.
- **`⇧A` in a grid opens the sources browser while the Protocol has one table.** There the key is Append rows', which needs a second table and could only refuse. The ribbon draws the key on Add sources and not on Append rows for as long as that holds (`MeridianApp::add_sources_takes_the_key`, read by the key and the ribbon). With a second table the key is Append rows' again, and on the model it is Add join's.
- **The ribbon can still be opened and left open,** though the window's look has it collapsed at rest and dropped on request. An analyst who wants the whole taxonomy on screen keeps it, and the collapse is remembered.
- **A double click on any tab collapses or opens the ribbon,** not on the selected tab alone. The double click's first click selects the tab, so by the time the double click is read the tab is the selected one either way.
- **The dropped row spans the window,** from its left edge, rather than starting under the tab clicked, so its commands sit where the open row draws them.
- **A tab's key on a collapsed ribbon drops the row,** as a click on the tab does, so the key and the click do one thing.
- **Explicit `ribbon_collapsed: false` in a saved layout is honoured without migration.** A layout file that opted into an open ribbon already carries its own saved `WindowGeometry`, whereas `chrome_budget` and `boot_tile_body` size a fresh window for the default collapsed ribbon; if a saved layout opens the ribbon over panel tiles, the first frame recomposes the tiles to the adjusted canvas height.
