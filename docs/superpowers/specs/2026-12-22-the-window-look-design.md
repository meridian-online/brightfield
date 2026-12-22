# The window's look: eight screens

How Brightfield's whole window should look, drawn as eight screens, and the order to build it in. No screen is built from this document alone: each becomes its own piece of work, with its brief below.

The stills are in `2026-12-22-the-window-look/`, beside this file. They come from a throwaway page running on 14,132 real earthquakes from 2024. **The stills show the look. Where a still and this text disagree, this text wins.** The page is not product code and nothing is to be copied from it.

## Why

Brightfield's parts are right, but the window reads as a workbench: panels of equal weight on one near-white ground, with small headings and many controls. Hugh's words for what is wanted are "more simple and compelling", and for the screens drawn here, "the new look seems more intuitive and we should proceed".

The first screen should read as a workflow without being explained: the file, the step, the picture.

## Goals

1. On every screen one thing is seen first, and a person can say what it is from a step back.
2. A column looks the same wherever it appears: same glyph, name and colour.
3. The data is brighter than the frame around it.
4. The next move is plain, because at most one button on a screen is filled.
5. Each screen can be built by a separate session, without reopening the look.

## Not in this work

- **Themes.** They wait until this is done. The frame and the content become two separate tones here, which a theme will need to set.
- **What the chart shelf can express**, such as a summary on the x or y cell. That is separate work and is settled before the chart screen starts.
- **New operations, new chart types, or changes to how a Protocol runs.**
- **The Model screen's detail.** Its place in the look is settled, its layout is not (see "Model").

## What would make it a failure

- A control is brighter than the data beside it.
- Colour is used to mark anything but a column's kind, a status, or a chart's own marks.
- Two places draw the same column differently.
- A screen is judged from stills rather than in the running app.
- A control that works today, other than the breadcrumb, can no longer be found.

## The rules

### The frame is darker than the content

The frame is a warm grey, `#e6e4e1` in light mode, and content sits on it as near-white sheets. The step between them separates regions, so the thin lines between regions go. Corners stay at 2 and 3 points.

Dark mode follows the same rule: content is a different tone from the frame, and tone replaces the lines. In dark mode the frame is the darker of the two. The design repository picks the dark values, checks them with its palette gate and shows them on the file-just-opened screen.

### Colour names a column's kind

There are four kinds. The light-mode values are:

| Kind | Text | Bars and top rule | Wash |
| --- | --- | --- | --- |
| Number | `#0a612e` | `#218a45` | `#f3f7f4` |
| Words | `#0a567c` | `#3f93cb` | `#f3f7f8` |
| Date and time | `#56468c` | `#6a55b8` | `#f6f5f8` |
| Place | `#a8234c` | `#ee4e89` | `#fdf4f7` |

Place is new. The words bar is darker than today's `#5da9dc`, which has too little contrast on the sheet. Dark-mode values are the design repository's to choose, through the same gate.

**How a column gets its kind**, in this order:

1. FineType's label, when Brightfield can use it. A label is unusable when more than 10% of the column's values fail its check, which is the rule the app already has (`SemanticType::Unusable`).
   - A `datetime` label gives date and time.
   - A `geography` label gives place, for these groups only: `address`, `coordinate`, `format`, `index`, `location`, and the airport and port codes in `transportation` (`iata_code`, `icao_code`, `unlocode`). `coordinate.geohash` is left out, because a column of short IDs can pass its check. Customs codes, shipping container codes and calling codes are not places.
   - Any other label says nothing about colour, so the next steps decide.
2. A column the app already treats as half of a latitude and longitude pair (`dashboard::coordinate_pair`, which also goes by name and range) is place, with or without a usable label. This keeps its colour in step with its pin and the map.
3. The storage type, as today: numbers, words (including true or false, and UUIDs) and dates. A nested or binary column stays neutral.

A column whose label is missing or unusable, and which is not half of a coordinate pair, takes its storage colour. There is no confidence threshold: on a set of 640 labelled columns, raising the confidence bar to 0.95 did not make place labels more often right (90% without a bar, 87% with it), while the check on the values did (95% right where at least 80% of values passed).

Colour is never the only sign. A glyph always sits beside the name, since the text colours of words and numbers are close for some colour-blind readers.

**The colour is the kind, and the glyph is the type.** The icons the app draws for each FineType family today stay (`type_glyph.rs`): a post box, a plane, a coin. The stills show one glyph for each kind only because the example file has few types. Hugh has already ruled that coarse glyphs misrepresent the variety in the data. Where Brightfield has only the storage type it draws what it draws today: the clock, Aa and # in the stills, the toggle for true or false, and the question mark for nested, binary and unknown types. One thing changes: UUID and enum columns, which draw the question mark today, take Aa to match their colour as words.

**What gives up its colour:** the shelf's channel names (mark, x, y, colour) and the Protocol's stages are shown by word and glyph, with no hue. A shelf cell shows the column's own mark instead.

**What keeps its colour:** status (green, amber, red), a chart's own marks and scales, and the blue used for selection and the filled button. In the grid, these states also stay: the wash on a column being filtered or used by an open form, the wash on a previewed column, the pill round a missing-value token such as `NA`, and the tint on a cell that fails its type's check. They say what is happening to a column or a value, so they count as status. The design repository checks that each is told apart from the four washes.

### One thing leads, and one button is filled

Each screen has a title readable from a step back. At most one button is filled, and it is the next move. Every other button is plain. The briefs below name it for each screen; a screen with no obvious next move has none.

### Everything you do leaves a mark

A filter changes the picture, the rows, the count and the spine at the same moment, with the whole kept in grey behind the part. The app does most of this now and it must not be lost.

Waiting uses the Meridian animation in place of egui's spinner. It is drawn in three places today: twice in `downloaded_assets.rs` and once in `window/title_band.rs`.

### Detail arrives when asked for

The resting screen is calm. Hugh: "I often find keys in software through a menu bar or command palette, long hover tooltip and pressing `?` for a help modal." So keys show in the menus, the palette, a hover tooltip and the `?` sheet, and beside a filled button. Other commands on a resting screen do not show theirs. The foot says "Press ? for keys". Holding ⌥ still shows key tips, and the status band still names a command's key after it is used with the mouse.

This narrows an earlier rule in `docs/chrome.md`, that every visible command shows its key. The frame's piece of work updates that doc.

## Where the controls went

The stills leave out or move controls the app has today. All stay but the breadcrumb.

| Control | Where it goes |
| --- | --- |
| Ribbon | Collapsed at rest. Pressing a stage name drops it over the content (still 10) |
| FineType label and share of valid values | On hover over a column header. An amber mark shows at rest when values are missing |
| Order by | The foot of the rows, at the right, in words: "newest first" |
| New chart | Beside the Grid and Chart switch |
| Inspector | A tab named "Details" beside "Columns" |
| Console | Opens from the run status in the foot (still 11) |
| Breadcrumb | Goes. The screen's title and the spine say where you are, and Esc, the spine and the back button still lead back |
| Size, on the shelf | Shown only when the chart type can use it |
| The table's or chart's own ribbon tab | Stays, after the stage names, and drops the same way |
| Open places | Above the spine, as now, and only when more than one place is open |
| Split, a grid beside its chart | View menu, palette and `?` sheet. It still puts the two side by side |
| Step back, and the "failed rows" pill | Beside the Grid and Chart switch, as now, only when they apply |
| Name and location | The name stays in the title band and opens both fields when pressed |
| Join workbench | Where it is today, until the Model screen's own design |
| Model, as an activity | Beside Grid and Chart on a table that can be joined |
| Progress of a run | The title band, where Run was, with the step's name, how many are done and Cancel. The foot takes over when it ends |

`docs/open-places.md`, `docs/inspector.md` and `docs/grid-columns.md` are updated by whichever piece of work changes what they describe.

## What sits where

- **The canvas** holds the screen's title and what leads. The rule that one thing fills the canvas stands.
- **On Chart, the rows sit beneath the picture as part of that screen.** They are the rows the chart reads, and are not a second pane. The side-by-side split stays for anyone who asks for it.
- **The right rail** has its two tabs, Columns and Details, on every screen that shows a table or a chart, even where a still leaves the tabs out. On Chart it opens on Columns, where today it opens on the Inspector.
- **The linked charts beside a chart are the rail's own column cards,** opened at full size for the first three number or date columns the main chart does not place on x or y. They are not saved and not new charts. Opening or closing a card works as it does now.
- **A dashboard's smaller views** are the dashboard's own, in its author's layout.
- **Operation forms** open in Details, as they do in the Inspector now. **Joining tables is the exception:** its workbench stays docked on the canvas, at the top of the grid and the foot of Model, until the Model screen's own design says otherwise.

## What "Keep as a step" does

It adds the filter to the spine as an unsaved step, which is what "Keep as filter" does today under a new name. Nothing is written until Save, and nothing runs until Run.

The Model screen's button writes the step and runs the Protocol at once today. It keeps its present name and behaviour until that screen's own design settles whether it should follow this rule.

## Which button is filled

The first of these that applies, on every screen, so there is never more than one:

1. A filter not yet kept: Keep as a step.
2. A step or change the person has made and not saved: Save. The step made by opening a file does not count, so a file just opened fills nothing, though Save is still there to press.
3. A saved step that has not run, or has changed since it ran: Run.
4. Otherwise, the button the table below names for that screen, or none.

A screen that cannot offer the button, such as Keep as a step on the Protocol graph, moves on to the next line.

## The eight screens

"First" is what a person sees first. The filled button is the one shown when none of the first three lines above applies.

| Screen | First | Then | Filled button | It has failed if |
| --- | --- | --- | --- | --- |
| 1. Front door | A real dataset, drawn live | Recent Protocols, each with a small spine | Open a file | A tile shows a picture of the window instead of the chart |
| 2. File just opened | The rows, with each column's shape | The map or main chart, then the columns | None | Someone cannot say what the file is about in two seconds |
| 3. Chart | The picture and its title | Its rows beneath, linked charts beside | None | A control is brighter than the marks |
| 4. Step | What the step makes | Its SQL and the same thing in plain words | None | You need another panel to learn what the step does |
| 5. Dashboard | The claim, as the title | One view that shows it, larger than the others | None. The foot invites a drag | The tiles are all one size |
| 6. Protocol graph | The path from source to answer | The chosen step and its state | None. When Run is filled it says how many steps have changed | Colour marks stages rather than state |
| 7. Model | How well the tables join | The rows that did not match | For its own design to settle | The match quality is a click away |
| 8. Run finishing | What changed in the data | The log, if opened | Share | An empty log takes space |

### Notes for each

1. **Front door.** The large view is a bundled dataset, drawn live. The tiles show charts. Today's bundled pictures are shots of the whole window, two with a warning in them, and need redrawing.
2. **File just opened.** Most of this exists. Every column is reachable; the still shows 9 of 22. Header, Column Explorer row and column card all use the shared column mark. No part of this screen is a raw egui widget when it is done.
3. **Chart.** Waits for the separate work on what the shelf can express.
4. **Step.** The SQL and the plain words are two views of one step, and changing either changes the other, for filter and sort steps that Brightfield or arc wrote, which are the two the app can read back from their SQL today. SQL a person has typed or changed is recognised only as a filter, so a sort whose SQL no longer matches its template becomes SQL alone. Every other step shows its SQL with the operation's name, inputs and output in words beside it, not editable there. Widening this is separate work.
5. **Dashboard.** The title and the line under it are the author's own text, and the app does not write claims. If the dashboard's file has nowhere to keep the line today, this piece adds it. The figure that changes as you filter, in the still, is not part of this work, since a dashboard cannot hold one yet. Which view is largest is the author's layout.
6. **Protocol graph.** Colour marks state only: ran, changed since it ran, or failed, each with its own shape as well. Choosing a step dims what is not on its path.
7. **Model.** See below.
8. **Run finishing.** Row counts before and after come from the run before this one. With no earlier run, show the counts alone and say it is the first run. New rows can be shown only where the app can tell them apart; where it cannot, show the counts and the whole table.

### Model

The still is a direction and not a layout to build. Hugh finds that it says what to check before trusting a join, and wants its detail worked out in a design session of its own. That session starts with these findings:

- **Balance.** A version with large circles holding the row counts felt more balanced but took a lot of room. This one, with small soft glyphs like today's, uses the room better. The new layout needs both.
- **Rules before lookups.** Matching values by hand makes a lookup table: it fixes the values seen today and says nothing about tomorrow's. In the example data one rule, dropping the word "region" from the end, matches 8 values and 608 rows. Ignoring hyphens and spaces matches another 184. The screen should offer the rule first, with the number of rows it would recover, and keep hand-picked values for the exceptions.
- **Some rows have no right answer.** Tonga has 602 earthquakes and is not in the countries file at all. The screen should help a person see that the other table is short of rows, and not offer a near spelling.
- **All seven join types stay,** each with its glyph, and unmatched rows are shown for both tables.

**Two faults to fix first, whatever the layout.** Suggestions are drawn only from right-hand values that nothing has matched yet, so once "Fiji" has matched, "Fiji region" is never offered it. And the 0.72 score offers wrong matches in one click, such as Togo for Tonga and Malaysia for Alaska. Suggestions should be drawn from every right-hand value, and one click offered only where the right-hand value's words begin the left-hand value, in order. The rest stay behind "Choose". That rule was tried on one dataset, and it still offers Greenland for "Greenland Sea".

## Approaches

| Approach | What it costs |
| --- | --- |
| **One screen finished first (chosen).** Shared parts, then the file just opened, built completely and tried in the app, then the rest in parallel | For a while one finished screen sits beside seven with only the new colours and frame |
| Everything behind a setting, switched on together | Two looks to maintain and test, and the new one is used late |
| One change at a time across every screen | The app always matches itself, but no screen is finished until the end |

The first was chosen because the look is judged in the running app, the finished screen arrives soonest, and a correction made there is made once.

## The pieces of work, in order

1. **Design repository: the shared values.** Frame and content tones, the four kinds' colours in light and dark, title sizes, the filled button, and the Meridian loading animation as an egui component. Its identity guide is rewritten to match.
2. **The frame in Brightfield.** Takes up the new values: tones in place of lines, the quiet title band, keys at rest, the collapsed ribbon and its drop, the foot. Updates `docs/chrome.md` and `docs/ribbon.md`. Every screen changes tone here.
3. **The column mark.** One component for glyph, name, colour and shape, used by the grid, Column Explorer, shelf, SQL and filter line. It replaces two separate lists of column kinds, `ColumnTypeFamily` in `grid_shading.rs` and `Family` in `column_explorer/row.rs`.
4. **File just opened, finished completely.** Hugh tries it in the app before any other screen starts.
5. **The other screens,** one piece each, in parallel: front door, chart, step, dashboard, Protocol graph, run finishing. Chart also waits for the shelf work.
6. **Join suggestions,** the two faults above. This can start at any time.
7. **Model,** after its design session and after the join suggestions.
8. **The website's type pages** take the same colours for the same kinds. This needs only the first piece.

## How a screen is shown to be done

- The pull request shows the whole window beside its still, at the same size and on the same kind of file, in light and dark. A component on its own does not count.
- Shrunk to a thumbnail, the thing listed first is still seen first.
- Every control the screen had before, except the breadcrumb, is still reachable, and the pull request lists where each one went.
- The screen holds at 960 by 640 points. The window has no minimum size today, and the frame's piece of work sets that as one.
- Hugh uses it in the running app. This is the last check, and stills do not replace it.

## Calls made on Hugh's behalf

- Which FineType labels count as places, and leaving out geohash.
- No confidence threshold for colour.
- A darker blue for the bars of word columns.
- The chosen join type's glyph is blue and the other six are grey, so that blue does not read as the kind for words.
- "Keep as a step" is a new name for "Keep as filter", with the same behaviour.
- Rows sit beneath the chart as part of the Chart screen, and the rail opens on Columns there.
- The linked charts beside a chart are the rail's column cards.
- Each FineType family keeps its own glyph.
- Editing a step from its plain words covers filters and sorts only.
- A dashboard figure that changes as you filter is left out.
- A minimum window size of 960 by 640 points.
- The order that decides which button is filled.
- The place chosen for each control in the table above, and dropping the breadcrumb.
- Dark mode follows the same rules, with its values chosen in the design repository.
- The dashboard shows only what its author wrote, and the run screen admits when it cannot tell which rows are new.

## Left to the builder

Component boundaries, exact spacing, animation timing, test structure, and how each control is drawn at narrow widths, within the rules above and `docs/chrome.md`.
