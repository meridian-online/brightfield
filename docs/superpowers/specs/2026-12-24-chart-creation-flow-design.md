# Making any chart by pointing and clicking

An analyst can make any chart Mosaic can describe without knowing what anything is called, and sees what a choice does, on their own data, before keeping it.

A clickable prototype of this flow was driven and approved on 24 December 2026. This spec says what of it Brightfield builds.

## Goals

1. **Start from a picture.** A new chart opens on pictures drawn from the table in focus, found by looking or by saying what is wanted.
2. **Refine by pointing.** Clicking any part of a chart shows what that part could become, as pictures of this chart. Pointing at one previews it; a click keeps it.
3. **Nothing is cut off.** The pictures are a way in and never the limit. After them, each part lists every other setting Mosaic has for it, and one search covers all of it.
4. **Data is fitted in the Protocol.** When a picture needs its rows reshaped, it says which step it adds. The step waits with the chart, unsaved, until Save.
5. **Missing data is explained by the step that lost it.** The chart draws the table it is given and says nothing about what it never received.
6. **Two measures and notes.** A second measure can have its own axis on the right, and a chart can carry notes and shading.

## Non-goals

- **Drawing new marks or transforms.** That is separate work in progress. This flow offers whatever Brightfield can draw on the day.
- **Charts proposed by an agent.** The list of outcomes below is data an agent could call later. No agent is added here.
- **The product walkthrough.** It has a design of its own.
- **Editing a chart from inside a dashboard that names it.** It stays refused, as now.
- **A free drawing layer.** Notes are tied to data values, not to pixels.

## What the analyst sees

### Start

The four-square stays the first thing a new chart shows. It gains:

- **A box, "What do you want to see?"**, that filters the pictures by plain words as well as by chart name.
- **More pictures.** "More charts" opens the rest in a scrolling grid, each drawn from the table. The four-square's cells are the first of the same list.
- **Pictures that need a step.** A table with one column per product offers "One line for each product", with "Adds a step: unpivot columns" beneath it. The country map is the existing case, and it gains a picture where its rows are cheap to work out.
- **Every mark.** The list ends with all of Mosaic's marks, as the shelf's mark cell lists them now, each that cannot be drawn giving its reason.

### Refine

Clicking a part of the chart opens a **Change** section at the top of the right rail's Inspector. The parts are the marks, the x axis, the y axis, the legend, the title and the empty space. The section holds, in order:

1. **A box, "What would you change?"** It searches everything about the chart, not only the clicked part.
2. **Outcomes for that part**, each a small picture of this chart changed, a plain label, and Mosaic's own words in small print. An outcome that adds a step says so. One that needs a value, such as a target line, has a field.
3. **Every other setting for this part**, closed at first, with its count. Each row has Mosaic's name for it, the first sentence of Mosaic's description, and a control. A setting Brightfield does not draw yet is listed, greyed, with that as its reason.

With nothing clicked, the section offers the search box and every setting for the whole chart.

Moving the pointer or the arrow keys onto an outcome previews it on the chart itself, and leaving puts the chart back. Enter or a click keeps it. Esc closes the section. Each part takes keyboard focus, and Enter opens it.

The shelf stays as it is: the direct way to put a column on a channel. A click on a part of an axis opens the Change section where it now opens a row of the shelf's list. The same rows remain in the shelf's list.

### Explain

The chart carries no message about data it did not receive. The way to the answer is the spine:

- **A step that lost something shows it on its row**: `507 rows, 105 left out` for a filter, `612 rows, 105 values not converted` for a source typed as it loads.
- **Clicking the step** focuses its table, as now, and the Step section says what came in, what went out and what was lost. "Show the rows left out" or "Show the values not converted" opens them in the grid.
- **From a chart**, the Inspector's Reads line names the table and is a link to the step that made it.

Each step says only what is true of it:

| The step | What it shows |
|---|---|
| Filters rows | Rows in, rows out, rows left out, and the rows themselves |
| Types a source as it loads | Rows, which do not change, and how many values did not convert, with those values. The row stays and its value is missing |
| Changes a column's type, as an operation the analyst added | Rows only, where the step converts every value or fails, and the section shows a failure's reason |
| Fits columns to a layout, set to clear a value that will not convert | Rows, which do not change, and how many values did not convert and were cleared or replaced by the default |
| Summarises, joins, unpivots or removes duplicates | Rows in and rows out, with no "left out" |
| SQL that Brightfield cannot read as one of these | Rows out only |

The prototype's cleaning step dropped the rows it could not read. When Brightfield types a source as it loads, it keeps them, so the missing month is found in the same place and in truer words. A SQL step that drops them reads as a filter does.

Where a known repair fits, such as amounts written with a pound sign, the Step section offers it as an edit of that step, previewed like any other.

### Save and Step back

The rules already in place hold: everything above is exploration, drawn dashed on the spine until `⌘S` records it. Two rules are added:

- **A chart and the step it needed are one move.** One Step back removes both.
- **A waiting step goes when nothing uses it.** If the analyst picks a different chart that does not read the step, it leaves the spine, and Step back returns it. A saved step is never removed this way.

The country map's steps are drawn dashed until Save too, where they now stay off the spine. How the map writes them does not change; see "How it is built".

## Which work belongs to the chart

The chart keeps what Mosaic can say about drawing the rows it has: summarise, bin, sort, limit, smooth. Anything that changes what a row is, or adds, repairs or joins data, is a Protocol step: unpivot, join, fill, clear a value, "top five and the rest as Other". An outcome's definition states which it is.

## Two measures

For two unlike measures on y, three outcomes stand together:

1. **One chart, the second axis on the right.**
2. **Both as change since the first value**, on one scale that starts at 100.
3. **Two plots, one above the other**, sharing x.

Offering the first changes an earlier ruling that Brightfield writes no second axis. The reason then was that chart files must stay portable, and that still holds. A Mosaic plot has one y scale, so the file says it like this:

- The second line reads a rescaled column: `y: { sql: "250 + 10 * margin" }`.
- The right-hand labels are a `text` mark over literal rows, anchored to the right of the frame.
- `yDomain` fixes the left scale's ends.

This was run in Mosaic 0.24.2 on 24 December 2026. Both lines and all five right-hand labels drew.

What follows from it:

- **The ends are fixed when the outcome is kept.** If new data falls outside them, the chart says so and offers "Fit both axes again".
- **Brightfield recognises the form it wrote** and offers the right-hand axis as a part. If someone edits the file into another shape, its marks are ordinary marks again and nothing is lost.
- **The outcome says that where the lines cross depends on the two scales**, not only on the data.

## Notes and shading

- **"Write a note here"** places a `text` mark at the clicked x value, with a short rule to the data. The value and the words are literal rows in the chart file.
- **"Shade those days and say why"** is offered where a run of zero or missing values stands in a line. It writes a `rectX` mark and a `text` mark. It can be used with a gap in the line.
- A note is itself a part: a click offers its words, its place and Remove.

## How it is built

**Outcomes are a list, not code in the window.** Each entry has an id, the parts it belongs to, a test for whether it applies, a plain label, search words, any value it asks for, and what it does: a list of chart edits (`ChartEdit`), with an optional Protocol operation. The window draws the list and never decides what is in it. The list lives in a module with no window code, so every entry can be tested over every kind of chart.

**Four edits are new.** The existing edits each change one plot that is already there, so these are added, each written in place on Save and undone like the rest:

| Edit | For |
|---|---|
| Put a second plot under the first, and take it away | "Two plots, one above the other" |
| Set a legend option, and remove it | The legend's own settings, which belong to the legend's entry in the file and not to the plot |

**A saved chart may then hold two plots.** Today a chart is a spec with one plot. It becomes one plot, or two stacked plots that share x and read the same table. The shelf edits the plot last clicked, the upper one at first. A dashboard names and draws the pair as one chart. Any other arrangement of plots is still a dashboard.

**Settings come from Mosaic's schema.** The vendored schema gives each name, description and allowed values. The mark and settings work now under way records which of them Brightfield reads, and that record decides whether a row is live or greyed. One function gives every setting a part. Plot settings go to the part they name, and to the empty space when they name none. A mark's options go to the marks, and a legend's to the legend. Where a chart has no legend, the colour settings go to the marks. Keeping a setting writes `SetMarkOption`, `SetPlotAttribute` or the new legend edit.

**Pictures are drawn off the main thread**, by the worker that draws the four-square, over rows already loaded. An outcome that needs a step is worked out by the operations' preview, which writes nothing. A picture that is not ready leaves its label usable. A newer request replaces a waiting one.

**One move, one undo entry.** The draft chart already records what a country map wrote, so that it can be taken back. A move now holds its chart edits and the step it added. Until Save, that step's rows come from its preview, and nothing in the Protocol's folder is touched.

**The country map is the one exception.** It needs several steps, a relationship and two copied files, and its outlines are read from the folder. So it goes on writing when it is picked, and taking back what it wrote if it is not saved, as it does now: the steps, the relationship and the copied files. It joins the undo rule above, so one Step back does the same. Three things stay behind, as they do today: the run's output under `build/`, copies of rows under `.grid/`, and the Protocol itself when picking the map had to save a plain data file as one first. The outcome says before it is picked that it will save the file as a Protocol.

**Lost data reuses what is already recorded.** Typing a source already writes one row to a `<table>__failed` table for each value that did not convert, with a badge and a pill in the grid's header. The step's row and the Step section read that same table and count values, never rows: a row that fails in two columns is two values. The failures of a dataset folded into the table are in that total, and the rows opened show the column each value came from. The badge, the pill, the step's row and the rows opened all give the one total in the same words. A step that fits columns to a layout and clears what will not convert has no such table, so its count comes from a query over its input: values that are present and do not convert to the type asked for, whatever took their place. A worker takes it whenever the window holds a finished run with no count for that step, whoever ran it and whenever, and keeps it against that run. The step's row, the drawer's row and the section show that one figure before anyone clicks, and never leave a missing count blank:

- **Pending:** "not counted yet".
- **Failed:** "could not be counted", with the reason in the section. It is tried again after a new run or a reload, not by itself.
- **Restricted:** no query runs, since a restricted Protocol's tables are not opened. The row gives the restriction's own reason. Where that is trust, the count is taken once the Protocol is trusted. Where a step is beyond this edition or version, the row does not mention trust or promise a count.

For a filter, rows in and out are the two tables' counts from the last run. The rows left out are those for which the condition is false or missing, read by a query when they are asked for. Where the step has not run, or something above it has changed since, the counts are not shown and the section says to run it. When the step sits in a closed drawer on the spine, the drawer's row carries the count, as it carries the failed-rows badge now.

**Refusals stay where they are.** On an untrusted or read-only Protocol, outcomes that only change the chart still preview. Those that add a step are greyed with the existing reason.

## What it waits on

| Needs | From | Without it |
|---|---|---|
| SQL on any channel | The channel expressions work | Second axis, change since the first value, smoothing |
| The check that draws a chart file in Mosaic and compares it | The side-by-side comparison work | Proof that two-measure and note files are portable |
| `rectX`, anchored text, and the record of which settings are read | The common marks and settings work | Shading, right-hand labels, the greyed state of settings |

The start list, the Change section, one-move steps and the Step section's counts can be built first.

## Order of work

1. The outcomes list and the Change section, with outcomes that only edit the chart.
2. Every setting, from the schema, and the search across both.
3. Outcomes that add a step, and the two Step back rules.
4. What a step lost, on the spine and in the Step section.
5. The start list: words, more pictures, pictures that need a step.
6. Two measures.
7. Notes and shading.

Each is a pull request of its own and is usable when it lands.

## How we know it works

- **Nine tasks, end to end.** The prototype's tasks become window tests, driven by pointer and by keyboard: count by group, compare several columns over time, show which is biggest, match a picture, fix crowded labels, show a target, show two measures, explain closed days, find a missing month.
- **Nothing cut off.** One test takes every mark, every option of each mark, every plot setting and every legend option in the schema. It fails if any cannot be reached both from a part and from the search.
- **Nothing written early.** Keeping an outcome that adds a step, and then not saving, leaves the Protocol's folder byte for byte as it was. For the country map, taking it back leaves the manifest, the step files, the model file and `data/boundaries/` as they were after any first save.
- **Lost data is counted truly.** A source with one row that fails in two columns shows the same rows in and out and two values not converted. A folded dataset's failures are in every surface's total. A layout step set to clear values, over one that will not convert, reports it on the spine before the section is opened, with or without a default for that column, and also when the Protocol was run outside the window. Opening a restricted Protocol, whatever the reason, starts no such query. A filter whose condition is missing for a row counts that row as left out.
- **Every outcome holds.** Each is applied to each kind of chart it claims to fit. The result must draw, save, reopen the same, and step back to exactly where it began.
- **The chart file is portable.** Files written by the two-measure and note outcomes are drawn by Mosaic itself, at the release Brightfield vendors, in the side-by-side comparison now being built. Those outcomes do not ship until that check covers them, and it fails when Mosaic cannot run.
- **It keeps up.** Over a table of a million rows, the Change section opens in one frame and a preview never blocks the window.
- **People.** Five people who have not used Brightfield try the nine tasks with no help. We record where they first click, what they type and where they stop. A task that two of them cannot finish is redesigned before the promotion.

## Rulings

Hugh, 24 December 2026:

- On whether everything in Mosaic must be makeable by pointing and clicking: "Yes, but this is our opportunity to innovate".
- On scope: "I'm building for many users."
- On reshaping data: "this IS where 'Fit the data' needs to happen", of Protocols.
- On saving: "we're making space for exploration while trying to be deliberate about when to 'save' the protocol".
- On two measures: "I'd offer a dual-axis chart here so we could see the intersection".
- On closed days: "I'd offer annotations".
- On the pictures: "I just want to ensure that we don't 'trucate' the available options."
- On missing rows: "the chart uses the data it receives", and "I was expecting to find the March issue by clicking" the step.
- On the prototype: "Otherwise the mockup is good and we should proceed."

## Calls made on Hugh's behalf

1. **The options open in the right rail**, as in the prototype, and not in a card over the chart. A click on an axis therefore opens the rail where it now opens the shelf's list.
2. **A setting Brightfield cannot draw yet is listed and greyed**, not hidden and not writable.
3. **"Left out" is said only for steps that filter.** Typing a source keeps every row and counts values instead. A summary that turns 612 rows into 8 has not dropped 604.
4. **Clicking a step from a chart still opens that step's table.** The counts and the way to the left-out rows are beside it, in the rail.
5. **Agent proposals wait.** Hugh first described the flow as including them. The prototype did not, so they are left for a later design.
6. **A saved chart may hold two stacked plots.** Without it, the third way to show two measures would have to be a dashboard.
7. **The country map keeps writing as it is picked.** Holding its steps, relationship and files in memory would be a large change for no difference an analyst would see.
8. **Five newcomers, and two failures mean a redesign.** These numbers are mine.
9. **Newcomers try it alongside the build**, on the prototype first and then on the window, and do not hold up the first pull requests.
