# Copy standard

How Brightfield words what it says to the person using it: banners, chart checks, spec diagnostics, parse errors, gallery cards, folder prompts, modals, refusal sentences and toasts. Read it before adding or changing any of them.

## Who reads it

Brightfield is written for explorers: people with a question who work the data themselves. Some are advanced spreadsheet users, historians or journalists, and some are data engineers. The window is their way in, and the open files underneath (SQL, Mosaic YAML, Data Package) also serve people who write those files by hand and the agents that write them.

A notice the reader has to decode gets dismissed without action. So the window speaks plain British English to "you", about things you can see on screen. Where a noun is needed, the reader is an "explorer", never an "analyst".

## The five rules

1. **Say what happened, then what it changed, then what to do.** A notice answers three questions in order: what happened or what to watch for, what changed on screen (only when that is not obvious), and one concrete next step. A routine success stays one short phrase: `Saved sales.yaml`, `Ran orders`.
2. **Say each idea once.** When the heading states the condition, the body adds what the heading lacks: which chart or file, why, and the next step. It does not repeat the heading or name a setting twice.
3. **Name what is visible.** Use the chart's title, the horizontal or vertical axis, the chart shelf, the sidebar, a folder's name, a button's label. Leave out component paths (`root/vconcat[0]`), perceptual scores (`ΔE`) and the operating system's sandbox terms.
4. **Give a YAML key its plain name first.** A notice about something done in the window (a chart check, a folder prompt, a modal, an operational banner, a ribbon refusal, a toast) shows no YAML key. A diagnostic about a hand-written Mosaic spec leads with the plain phrase and puts the exact key in parentheses, so the explorer understands it and the YAML author can search for it: ``The horizontal axis tick count (`xTicks`) ...``. One exception: when no control in the window can fix what a chart check found, its line may point to the chart's file and give the key the same way, as the red-green check does for custom colours on a column of names.
5. **Advise calmly.** No blame and no jokes. Be matter-of-fact on an advisory, and direct on blocked access, a failed run or unsaved changes. Never swap a known cause for "Something went wrong": state the real cause and a next step that is true in the current view.

## Glossary

| Avoid | Use instead |
|---|---|
| `analyst` | `you`, or `explorer` where a noun is needed |
| `grant`, `granted`, `Grant a folder…` | `allow access`, `let Brightfield use`, `Allow access to a folder…` |
| `Brightfield was refused access`, `The system refused` | `Brightfield cannot access`, `macOS blocked access to` (`Your system blocked access to` off macOS) |
| `was refused`, of a chart control or the engine | `Cannot change ...`, `Could not load data for this chart` |
| `runner`, `arc runner` | `Brightfield's engine`, or leave it out: `Brightfield cannot run Protocols in this window.` |
| `arcform.yaml`, `manifest` | `the Protocol file`; name `arcform.yaml` only when an error points at that file |
| `plot`, `root.vstack[0].plot[1]` | `chart`: its title, its `name`, `This chart`, or `Chart 2` |
| `panel`, of a chart or view | `chart` or `dashboard`; keep `gallery` for the Protocol's page of charts |
| `spine`, `asset`, `node`, in a refusal | `sidebar`, `table`, `step` |
| `buffer`, of the editor | `editor changes` or `file` |
| `asset action` | the action itself: `download`, `update`, `removal` |
| `materialised`, `when the run lands` | `created`, `when the run finishes` |
| `d3-format specifier` | `number format`, with an example such as `,.0f` or `.1%` |
| `where`, `order by`, as nouns | `filter`, `sort` |
| `brightfield`, lowercase in prose | `Brightfield` |
| a dash used as punctuation (U+2014, U+2013) | a full stop, colon, comma or semicolon |

## Naming a chart

A diagnostic names a chart by the first of these it has: its `title`, its `name`, and in a file with several charts `Chart 1`, `Chart 2` and so on in document order. A file with one unnamed chart says `This chart`. A setting under `plotDefaults:` belongs to no one chart, and its diagnostic says it applies to every chart in the file.

## Form and length

- **Sentence case** for every title, body, refusal and inline validation message. No sentence starts in lowercase.
- **Banner titles stay under about 52 characters**, so a title sits on one line beside the dismiss button. A banner's text column is about 398 px wide and a banner does not scroll, so its body is a sentence or two.
- **A spec diagnostic fits two narrow lines.** A gallery tile gives each note a two-line band and shows up to three notes. With more than three it shows two and a line counting the rest, and fewer on a short tile.
- **A long log never goes in a banner.** A failed run's banner quotes at most two lines of the log, the failed step's line when the log names one and the line that says what went wrong, and points to the Run log only where the Run log can be opened.
- **Machine-read text is not copy.** The headless capture's `refused access: <path>` line on stderr is parsed by its exit-3 path and stays as it is. Type names, notification ids, CLI flags and YAML syntax are not reworded either.

## Examples

**A chart check.** One neutral banner per rule, with no component path or colour-difference score, and a remedy the reader can carry out: in the chart shelf where it has a control for it, and in the chart's file, with the key, where it does not:

- `This chart's vertical axis starts at 100 instead of 0, which can exaggerate differences in bar height. Clear the axis range in the chart shelf to include zero.`
- ``Colours 1 (#d62728) and 2 (#2ca02c) look too similar with red-green colour blindness. Change one of them, or remove the custom colours (`colorRange`) from the chart's file to use Brightfield's default colours.``

**A hand-written spec warning.** The plain phrase comes first and the key stays searchable. A sentence that opens with the bare key and a rule about its type (``plot attribute `xTicks` is not ...``) is what this replaces:

- ``The horizontal axis tick count (`xTicks`) needs a whole number from 1 to 1000, so Brightfield used the default tick count.``

**A folder prompt.** It says what to click and what that does, in place of sandbox words such as "Save makes the folder there and grants it":

- `Choose where to keep your Protocols. Click Save to create the folder and let Brightfield use it.`

**A failed run.** The title is `The run did not finish`. The body is the failed step's line and the line that says what went wrong, then the way to the rest, with the key the platform uses:

- `Error: step 'build_sales' failed (exit code 1)`, then `Binder Error: Referenced column "rev" not found in FROM clause!`, then `Open the Run log (⇧⌘L) for full details.`

## A heading must stay true

When a spec's advisories are all settings that were ignored, their banner says `2 settings in sales.yaml were not used`. When any of them says something was not drawn, was drawn differently or does not work (repeated colours, a layer that drew nothing, a slider that was not shown), the banner says `2 notes about sales.yaml`. The split is a typed classification of each warning, never a search of its words, so rewording a warning cannot make a heading false.
