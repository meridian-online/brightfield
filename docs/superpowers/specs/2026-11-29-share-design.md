# Share

Written 2026-11-29 from a brainstorm with the owner. Calls marked *(assistant's call)* were made on his behalf and are his to correct; everything else is his.

## Why

Share is how a newcomer answers "I need to tell someone" about what they made. It is part of what a new analyst needs from their first hour, and the launch material waits on it.

An analyst tells someone in one of three ways, and each means something different:

- **A picture says "look at this insight."** It is chat friendly: pasted into Slack, WhatsApp or a slide.
- **A file says "here's the cut you asked for."** It is spreadsheet friendly: the cleaned rows of one table, for someone who will open them in Excel or Numbers.
- **The Protocol says "let's work on this together."** It assumes the receiver is ready to start with Brightfield, and will open it and run it.

Offering all three at once would be a kitchen sink. Share offers the one that fits what is selected, plus the Protocol.

Each free hand-over also has a paid next step: what it cannot do yet. Share names that step at the moment of sharing, and opens meridian.online's early-access page in the browser. No price is shown and nothing can be bought. Brightfield itself sends nothing over the network.

## Goals

1. A **Share button** at the right end of the title band, beside Run, opens the **Share menu**. Share is also on the ribbon's Publish tab, in the palette, and on a key.
2. The Share menu shows two sections: the one for the selected node, and the Protocol's.
3. A chart node's section copies or saves its picture.
4. A table node's section saves its rows as an Excel workbook or a CSV.
5. The Protocol's section saves the Protocol as a `.zip` that Brightfield opens on another Mac. It also offers Hosted protocols.
6. A Protocol only travels if it runs on arrival exactly as it ran here. Share refuses one that cannot, and says why and what to do instead.
7. Each paid row opens `https://meridian.online/early-access?want=<tag>&utm_source=brightfield&utm_medium=share` in the default browser.

## Non-goals

- **Parked elsewhere:** a credit on pictures, a page on meridian.online for each shared chart, link previews and public profiles. A picture exported at launch carries no credit.
- **Never uploaded:** nothing is uploaded, hosted or sent by Brightfield.
- **No system share panel:** not the Mac's system share panel, which is macOS only and has no room for the travel list or the paid rows. It may join the picture section later.
- **Formats left out:** SVG; the PDF report, which stays a Publish command and is not a Share action; Parquet, which stays on the command line because a spreadsheet user cannot open it.
- **No repointing:** the receiver does not repoint a missing source at their own copy.
- **No live collaboration:** no Collaboration button, collaborator list or permissions. Apple's guidance on collaboration and sharing puts a Collaboration button beside the Share button once a document is shared live. That belongs to Hosted protocols, so the title band leaves room beside Share for it later, and nothing is built for it now.

## Anti-goals

These would make Share a failure even if it worked:

- A menu that offers every format for every node.
- A Protocol that arrives and runs differently from how it ran for the sender. This includes a source the receiver points at a different copy. The owner ruled that this is a deviation in the Protocol and bad data practice.
- Data or credentials leaving the Mac without the analyst having seen them listed.
- An upsell that reads as an ad, or that shows a price.

## Approaches considered

1. **Share button and Share menu (picked).** One place to start, node-aware. The paid rows are offers made at the moment of sharing, and there is room for the Protocol's list of what travels. Each action is a registered verb, so the ribbon, the palette and keys reach them too.
2. **More commands on the Publish tab, with no menu.** Cheapest. But Share is then no single place, the paid links become permanent ribbon buttons, and the travel list has nowhere to show.
3. **The Mac's system share panel.** The most direct way to send a picture. It is macOS only while Brightfield also targets Linux and Windows, and it cannot show the travel list or the paid rows.

The owner picked 1. He noted that "share sheet" was borrowed from other software, so the control is the Share button and what it opens is the Share menu.

## The design

### Built from the design system

The flow is assembled from `meridian-egui` components, in line with what current document software does: Figma, Google Docs and Notion each put Share at the document's top right and open an anchored panel, and Figma keeps Export apart from Share.

| Part | Component |
|---|---|
| Share menu | `Popover` anchored below the Share button, holding `menu_item` rows with `menu_separator` between sections. A row that does not apply uses `menu_item`'s unavailable state with its reason. |
| Copied confirmation | `ToastLayer` |
| Save Protocol dialog | `ModalChrome` |
| Refusal inside that dialog | **Callout**, a new component: a boxed message with an icon, a title and a sentence. It is ruled on the design repo's `components/sheet.html` first and added to `meridian-egui` and its `INVENTORY.md`, then used here. |
| Saving files | The system save panel, opened as `⌘⇧E` opens it today: after the frame, under `dialogs_allowed`, starting in the Protocol's `exports/` folder. |

### The Share menu

The menu lists one action per line, kept concise. Each section has a quiet heading naming what it shares. Each paid row is quiet and ends in ↗.

```
 revenue_by_region
   Copy picture            ⌘⇧C
   Save picture…           ⌘⇧E
   Keep it published         ↗
 ──────────────────────────────
 sales_review
   Save Protocol…
   Hosted protocols          ↗
```

```
 ranking
   Save as Excel…
   Save as CSV…
   Send it on a schedule     ↗
 ──────────────────────────────
 sales_review
   Save Protocol…
   Hosted protocols          ↗
```

Which section shows:

- **A chart node** (a chart, a dashboard, or a panel opened from its tile) shows the picture section. The picture is the existing `copy-chart-picture` and `export-chart-picture`, unchanged: the plot under the pointer, or the first plot.
- **A table node** (a step selected in the spine or graph, or the grid over it) shows the rows section.
- **Anything else** (the graph with nothing selected, or the model pane) shows only the Protocol section.

On the Protocol's grid of panel tiles, the picture section is unavailable, with the reason "Open a tile to share its picture". That is the scope the picture export already has.

The final wording of each row is the builder's to fit, within these meanings.

### The picture

There is no new behaviour beyond what the export already does. Copy confirms with a toast. The paid row, **Keep it published**, opens the door with `want=publish`.

### The file

- **The rows are the node's whole output, as its last run left it.** The grid's draft filter or sort is not applied. A node that has not been run shows both save rows unavailable, with the reason "Run the Protocol to save its rows". *(assistant's call)*
- **Excel workbook.** It is written by DuckDB's `excel` extension through the same `COPY … TO` path `export-data` uses, as a third `DataFormat`. The extension is compiled into the managed edition's DuckDB, and the full edition installs it on first use as it does for reading `.xlsx`.
  - A table over 1,048,576 rows does not fit a sheet. Before writing, the Excel row is unavailable, with the reason naming the row count and offering CSV.
  - The builder verifies how the extension writes dates, timestamps and decimals. A date must arrive as an Excel date, not text. If the extension cannot do that, the builder casts in the `COPY`'s `SELECT`, or raises it.
- **CSV.** The existing `export-data` CSV path.
- **Where it saves.** The save panel opens in `exports/`, named after the node.
- **The paid row**, **Send it on a schedule**, opens the door with `want=schedule`.

### The Protocol

**Save Protocol…** opens a dialog that lists, before anything is written, every source and what happens to it, and the results that travel with their size.

| Source | What Share does |
|---|---|
| A URL, meridian.online's open data, a DuckLake or S3 location: anything reached the same way from any Mac | travels as a reference, unchanged |
| A file inside the Protocol's folder, up to 10 MB | travels in the folder |
| A file outside the folder, up to 10 MB | must first be **brought into the Protocol** (below) |
| A file over 10 MB that is only on this Mac, inside the folder or not | **refused** |
| A local database file the Protocol reads as a source | treated as a file, by the same size rule |

The 10 MB line is the owner's "some data is small and can travel", in the manner of dbt's seeds, expressed as a size. *(assistant's call on the figure)*

**The rule, in the owner's terms:** a Protocol travels only if it can be faithfully recreated where it lands. Its steps clean the data downstream and never change a source, so reaching the same sources, named the same way, is enough to reproduce it.

**Bringing outside files in** (the owner, 2026-11-29). A Protocol made by opening the analyst's own files lives in the Protocols folder and reads each file from outside it, by absolute path. The path is written in three places: the load step's SQL, `.sources.json` and `datapackage.json`. It also lands in every row, because the load step's `__source_file` lineage column holds that path, and later steps sort by it.

So a copy made only in the archive would run differently on arrival, and keeping the path would send the sender's home folder and username with every row. Instead, when every outside file is small, the dialog offers one action on the sender's Mac first: "Bring 2 files into sales_review (3.4 MB)". It does three things:

- copies the files into the Protocol's `data/` folder;
- rewrites the three places to name them by their path relative to the folder;
- runs the Protocol again.

The sender's Protocol and the archive are then the same Protocol, and no home path travels. The dialog says what it changes: the original files stay where they were, and the Protocol reads its own copies from then on, so a later edit to the original no longer reaches it. The action is recorded in the Protocol's history like any other change, so it can be restored.

**A refusal** shows as a callout in the dialog. It names each file that cannot travel and its size, and says that a copy the receiver points at would make a different Protocol. It suggests two ways round it:

- Storage both people can read, named as what arc fetches today: https and S3.
- **A managed dataset**, which opens the door with `want=dataset`.

Save is unavailable, with the reason "ledger.parquet can't travel". The list grows as arc compiles more of OpenDAL's backends.

**Fresh results only.** Save Protocol is unavailable until the last run matches the current steps, with the reason "Run the Protocol to share it". This also covers a Protocol that has never run. Otherwise the charts on arrival would show results the steps no longer produce. *(assistant's call)*

**What the archive holds.** It is what Brightfield's opener accepts: a `.zip` whose top level is one folder, named after the Protocol, holding `arcform.yaml`. It is built from an **allow-list**, not from the whole folder minus exclusions, so nothing leaves that the dialog did not list. *(assistant's call)* It contains:

- the authored files: the manifest and every file it names, the models and panels, the report, `datapackage.json`, the record of sources, and the provenance log that lives in the folder;
- the small files that travel;
- the last run's results, so that its charts draw on arrival before the receiver presses Trust. These are listed in the dialog with their size, because they are rows of the analyst's data. *(assistant's call)*

It never holds:

- the `.profile` folder, which holds Parquet copies of each raw table and is rebuilt on open;
- a dotenv file the manifest names, since those hold credentials. The dialog lists each one as "stays here: credentials", and the manifest keeps naming it for the receiver to supply their own. A dotenv named by an absolute path or outside the folder is refused with a callout, since the opener would refuse it. *(assistant's call)*
- the working database, the history snapshots, or the fetch cache, all of which live outside the folder by an earlier ruling, and arc rebuilds them;
- `exports/`, which holds hand-overs that have already been made. *(assistant's call)*
- any other file nobody reads, such as hidden files or unrelated large files left in the folder.

Share checks the archive with the same `check_contents` the opener runs before it writes the file. A Protocol Share produces can never be one Brightfield refuses to open.

**On arrival** nothing new is needed. The archive opens restricted, as every archive does: it shows its spine, steps, SQL and charts, and runs nothing until the receiver presses Trust. Run then reproduces the sender's results.

**The paid row**, **Hosted protocols**, is always shown in the Protocol section and opens the door with `want=collaborate`. It is the better way for two people to keep working on one Protocol, since a hand-over has no merge. "Hosted protocols" is the public product name the owner set for managed Protocol runs.

### The door

Each paid row opens `https://meridian.online/early-access?want=<tag>&utm_source=brightfield&utm_medium=share` with the system's URL opener, the way the managed edition opens its "full edition" link today. The four tags are `publish`, `schedule`, `collaborate` and `dataset`.

The page on meridian.online already takes the first three. **`dataset` is new.** The web repo's door accepts it and tags the sign-up's `source` as `early-access:dataset`. That is a small change in the web repo, carried by this plan as its own pull request there.

### Keys and verbs

- `share` opens the Share menu. Its key is the builder's to choose by the keymap research's scoring, among free chords. *(assistant's call to defer)*
- Each new row is its own registered verb with a palette entry: `save-rows-excel`, `save-rows-csv`, `save-protocol`, and one per door tag. The palette sweep in `overlay_wiring.rs` proves each one does something.
- The ribbon's Publish tab gains `share`, `save-rows-excel`, `save-rows-csv` and `save-protocol` beside the two picture verbs.

## Constraints

- Brightfield is a public repo: no private planning identifiers in code, commits or PR text.
- Every dialog is gated by `dialogs_allowed`, so headless tests and the gate never raise one.
- Under App Sandbox, saving goes through the save panel, which grants the chosen path. Copying an outside source into the archive reads a file the Protocol already reads, through the grant the Protocol already holds.
- The pixel baselines change wherever the title band gains the Share button. They are redrawn on the Mac Studio only.
- The new Callout component lands in the design repo first, and Brightfield takes it at its next `meridian-egui` bump.

## Left to the builder

- The exact row wording and the dialog's layout, within the meanings above.
- Whether Share's archive writer lives beside `protocol_archive.rs`, reusing its checks, or in its own module.
- How the archive carries the last run's results. `load_shipped` today draws from a database the manifest's `db:` names inside the folder, while a Protocol's working database lives outside it by default. The builder chooses the smallest faithful form, such as a results database holding only the tables the panels read. If that cannot be done without changing what the Protocol runs, the builder raises it.
- The `share` key.
