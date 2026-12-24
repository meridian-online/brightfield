# Making any chart by pointing and clicking

An analyst can make any chart Mosaic can describe without knowing what anything is called, and sees what a choice does, on their own data, before keeping it.

A clickable prototype of this flow was driven and approved on 24 December 2026. This spec says what of it Brightfield builds.

## Goals

1. **Start from a picture.** A new chart opens on pictures drawn from the table in focus, found by looking or by saying what is wanted.
2. **Refine by pointing.** Clicking any part of a chart shows what that part could become, as pictures of this chart. Pointing at one previews it; a click keeps it.
3. **Nothing is cut off.** The pictures are a way in and never the limit. After them, each part lists every other setting Mosaic has for it, and one search covers all of it.
4. **Data is fitted in the Protocol.** When a picture needs its rows reshaped, it says which step it adds. The step waits with the chart, unsaved, until Save.
5. **A missing row is explained by the step that dropped it.** The chart draws the table it is given and says nothing about rows it never received.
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

The chart carries no message about rows it did not receive. The way to the answer is the spine:

- **A step that dropped rows shows it on its row**: `507 rows, 105 left out`.
- **Clicking the step** focuses its table, as now, and the Step section says what came in, what went out and what was left out. "Show the rows left out" opens them in the grid.
- **From a chart**, the Inspector's Reads line names the table and is a link to the step that made it.

"Left out" is said only where it is true:

| The step | What it shows |
|---|---|
| Filters rows, or sets aside rows that fail to convert | Rows in, rows out, rows left out, and the rows themselves |
| Summarises, joins, unpivots or removes duplicates | Rows in and rows out, with no "left out" |
| SQL that Brightfield cannot read as one of these | Rows out only |

Where a known repair fits the dropped rows, such as amounts written with a pound sign, the Step section offers it as an edit of that step, previewed like any other.

### Save and Step back

The rules already in place hold: everything above is exploration, drawn dashed on the spine until `⌘S` records it. Two rules are added:

- **A chart and the step it needed are one move.** One Step back removes both.
- **A waiting step goes when nothing uses it.** If the analyst picks a different chart that does not read the step, it leaves the spine, and Step back returns it. A saved step is never removed this way.

This replaces the country map's rule that its steps stay off the spine until Save. They are drawn dashed instead, like any other waiting step.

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

**Outcomes are a list, not code in the window.** Each entry has an id, the parts it belongs to, a test for whether it applies, a plain label, search words, any value it asks for, and what it does: a list of the chart edits that exist now (`ChartEdit`), with an optional Protocol operation. The window draws the list and never decides what is in it. The list lives in a module with no window code, so every entry can be tested over every kind of chart.

**Settings come from Mosaic's schema.** The vendored schema gives each name, description and allowed values. The mark and settings work now under way records which of them Brightfield reads, and that record decides whether a row is live or greyed. Plot settings are shared out among the parts by one function, and a setting it does not place goes to the empty space, so none can be lost. Keeping one writes `SetMarkOption` or `SetPlotAttribute`.

**Pictures are drawn off the main thread**, by the worker that draws the four-square, over rows already loaded. An outcome that needs a step is worked out by the operations' preview, which writes nothing. A picture that is not ready leaves its label usable. A newer request replaces a waiting one.

**One move, one undo entry.** The draft chart already records what a country map wrote, so that it can be taken back. That becomes the general case: a move holds its chart edits and the steps it added. Until Save, a step's rows come from its preview, and the Protocol's file is not touched.

**Refusals stay where they are.** On an untrusted or read-only Protocol, outcomes that only change the chart still preview. Those that add a step are greyed with the existing reason.

## What it waits on

| Needs | From | Without it |
|---|---|---|
| SQL on any channel | The channel expressions work | Second axis, change since the first value, smoothing |
| `rectX`, anchored text, and the record of which settings are read | The common marks and settings work | Shading, right-hand labels, the greyed state of settings |

The start list, the Change section, one-move steps and the Step section's counts can be built first.

## Order of work

1. The outcomes list and the Change section, with outcomes that only edit the chart.
2. Every setting, from the schema, and the search across both.
3. Outcomes that add a step, and the two Step back rules.
4. Rows in, out and left out on the spine and in the Step section.
5. The start list: words, more pictures, pictures that need a step.
6. Two measures.
7. Notes and shading.

Each is a pull request of its own and is usable when it lands.

## How we know it works

- **Nine tasks, end to end.** The prototype's tasks become window tests, driven by pointer and by keyboard: count by group, compare several columns over time, show which is biggest, match a picture, fix crowded labels, show a target, show two measures, explain closed days, find a missing month.
- **Nothing cut off.** One test takes the marks and plot settings in the schema and fails if any cannot be reached both from a part and from the search.
- **Every outcome holds.** Each is applied to each kind of chart it claims to fit. The result must draw, save, reopen the same, and step back to exactly where it began.
- **The chart file is portable.** Files written by the two-measure and note outcomes are drawn by Mosaic itself in the side-by-side check.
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
3. **"Left out" is said only for steps that filter or set rows aside.** A summary that turns 612 rows into 8 has not dropped 604.
4. **Clicking a step from a chart still opens that step's table.** The counts and the way to the left-out rows are beside it, in the rail.
5. **Agent proposals wait.** Hugh first described the flow as including them. The prototype did not, so they are left for a later design.
6. **Newcomers try it alongside the build**, on the prototype first and then on the window, and do not hold up the first pull requests.
