# Copy standard

How Brightfield words what it says to the person using it: banners, chart checks, spec diagnostics, parse errors, gallery cards, folder prompts, modals, refusal sentences and toasts. Read it before adding or changing any of them.

## Who reads it

Brightfield is written for explorers: people with a question who work the data themselves. Some are advanced spreadsheet users, historians or journalists, and some are data engineers. The window is their way in, and the open files underneath (SQL, Mosaic YAML, Data Package) also serve people who write those files by hand and the agents that write them.

A notice the reader has to decode gets dismissed without action. So the window speaks plain British English to "you", about things you can see on screen. Where a noun is needed, the reader is an "explorer", never an "analyst".

## The five rules

1. **Say what happened, then what it changed, then what to do.** A notice answers three questions in order: what happened or what to watch for, what changed on screen (only when that is not obvious), and one concrete next step. A routine success stays one short phrase: `Saved sales.yaml`, `Ran orders`.
2. **Say each idea once.** When the heading states the condition, the body adds what the heading lacks: which chart or file, why, and the next step. It does not repeat the heading or name a setting twice.
3. **Name what is visible.** Use the chart's title, the horizontal or vertical axis, the chart shelf, the sidebar, a folder's name, a button's label. Unless the place is the news, as after a move, a toast gives a folder's name rather than its path, cut short when it is long: even though a toast caps its width with wrapping and lets clicks pass through, a long path still wraps over controls beneath it and obscures them. Leave out component paths (`root/vconcat[0]`), perceptual scores (`ΔE`) and the operating system's sandbox terms.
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

## What the standard leaves alone

- **Components and layout.** The notification layer, toast mechanics, banner placement, severities and the one banner per chart-check rule are unchanged by it. A banner gains no button or quick fix from a rewording.
- **Names in code and files.** Type and variant names, notification ids, CLI flags and YAML syntax keep their names.
- **The Run log.** Step names, SQL output and raw error codes stay in the Run log and the editor for whoever opens them. A banner quotes them, it does not replace them.
- **Words another tool wrote.** A reason arc or the operating system gives is quoted as given, so a banner over it does not re-case or reword it. Sentence case is applied where Brightfield writes the sentence.

## Why it is this way

- **The whole window, in one pass.** Rewording only the chart checks, spec diagnostics and folder sheets would have left `runner`, `panel`, `spine` and stiff passive phrasing in the operational banners, ribbon refusals, modals and toasts. Every notice was brought to the standard together so the window has one voice.
- **Chart checks dropped their keys, spec diagnostics kept theirs.** A chart check is fixed in the window, so it names the control. A spec diagnostic is fixed in a file, so dropping the key would leave a YAML author unable to search for the setting; the plain phrase comes first for everyone else.
- **`Chart 1`, `Chart 2` by document order.** A component path such as `root/vconcat[0]` means nothing on screen. A file with one unnamed chart says `This chart`, since a number there would suggest others.
- **The value-axis check is headed `Value axis without zero`.** It fires on area charts as well as bars, so a heading about bars would be false on some of the charts it covers.
- **Classification is exhaustive.** Each spec warning is sorted as an unused setting, a drawing note or repeated colours in a match with no catch-all arm, so a new warning cannot be added without choosing its heading. Report captions read the repeated-colours note by that type, not by its words.
- **The system is named by platform.** A sentence that opens with the system's name says `macOS` on a Mac and `Your system` elsewhere, and a remedy that sends the reader to System Settings is given only on a Mac; elsewhere it says to check the folder's permissions.
- **A key is read from the registry.** A notice that names a key (`Save (⌘S)`, the Run log's key, Quit's) takes it from the command's binding, so it stays true when a binding changes and on a platform with a different modifier. The failed run's hint names the key that opens the Run log tab, not the one that toggles the console, which would close an open console.
- **A failed run quotes the last line that carries `error:`.** The first error line in a log is often a warning's echo; the last is the one the run stopped on. A window that cannot open the Run log gives the summary alone.
- **A reserved command says what is not built.** A greyed command names an input the reader can supply. A reserved one names the feature it waits on, so the reader does not look for something to open or select.
- **A drawn string changes with its picture.** Where a pixel baseline draws a sentence, the sentence and the baseline are changed in the same commit, on the reference machine, and the commit says what moved.
