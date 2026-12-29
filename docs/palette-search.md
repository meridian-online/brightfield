# Finding a command in the palette

The palette finds an operation by its title ("Fill in missing values"), its arc long name (`fill-nulls`), a fuzzy spelling of either, its sentence, or a word another tool uses for it ("Keep Only", `fill_null`). Choosing the row starts the operation exactly as its key does, and the step it records is the same, byte for byte. Each row shows the operation's key, so the palette teaches the shortcut an analyst uses once they know the operation.

This page says where the words come from, how rows are ranked, what a row reads, how use is remembered, and the rulings behind each. Read it before changing the palette's matching or ranking, a row's detail, its history file, or how the window names an operation.

## Why

An analyst who has never used Brightfield knows what they want to do to a table, and often another tool's word for it, but not what Brightfield calls it. Brightfield's own names are what the analyst learns. Other tools' words are a way in, not a second vocabulary: they find an operation and travel no further.

The owner's ruling on the taxonomy: other tools are good reference, but nothing binds Brightfield to their names. What matters most is that Brightfield's own names are intuitive, coherent and named on consistent rules.

The owner's ruling on names: an analyst may learn the long names or a shorthand, as some learn a library's method names, but most will search by title and come to know the key. So a row leads with the title, the long name ranks as high as the title, and every row shows its key.

## Where the words come from

Each operation's title, sentence and aliases are held once, in Meridian's operation catalogue, the same catalogue the public operation pages are built from. There is one catalogue for operations and operators, never two.

- **The catalogue writes a public extract.** Its build writes a small file holding each operation's long name, title, sentence and aliases, with each alias's source already decided. It carries no links, no unpublished classes and no proprietary tool's name. arc embeds that file (`src/operations.json` in arcform, stamped with the catalogue commit it was taken from) and never the catalogue itself, since arc is public.
- **arc holds the words and the one matcher.** `arc::words::of(long_name)` gives an operation's words, and `arc::words::rank(query, candidate)` gives a match's tier, its score within the tier and what it matched. `arc operation describe` carries `title`, `sentence` and `aliases`, and `arc operation search <text>` and the MCP tool `operation_search` answer with the same matcher, in tier order with no frecency. So an agent searching through arc finds what the palette finds.
- **Brightfield holds no words of its own for an operation.** It reads the extract embedded in the `arc` library, so the palette ranks and titles its rows from the first frame, before the `arc` binary's description arrives and with no arc binary at all, and its order does not change when the description comes in. `OperationDescription` (`crates/brightfield-shell/src/operation.rs`) parses the same fields from the binary's description. The words reach Brightfield by moving its arc pin (README, "The arcform dependency").
- **An operation built later needs no extra work.** Its catalogue entry already exists, and its row is listed, and its words match, once its key is built. A word for an operation the window has not built matches nothing.

Each operation's sentence is the one line the palette shows and matches. arc's longer `summary` stays as the text a caller of `describe` reads. A verb that is not an operation keeps its help line.

## Aliases and their sources

Each operation carries a list of words other tools use for it. An operation takes the words of only the catalogue variants it performs, never of a nearest class, so a word naming the opposite of what it does never becomes its alias. A word several tools use is one alias, compared case-folded.

An alias names its source only when that source may be named:

- **a well-known open-source tool or library**, such as DuckDB, Polars, Ibis, DataFusion, dbt, SQLMesh, OpenRefine, VisiData, KNIME, Apache Hop, Apache NiFi, subtoken, mlpack and YDF;
- **a canonical spec**, which for operations is the SQL standard, named "SQL" (`WHERE`, `ORDER BY`, `GROUP BY`). A word that extends the standard, such as DuckDB's `PIVOT`, is named as its tool's.

Every other tool's word is an alias with no source. The owner's ruling: a proprietary or closed-source tool is not named beside its word, in the palette, in arc's output or in these docs. An open-source tool or a canonical spec may be named. This replaced an earlier ruling that each row named its word's tool; what still stands of that one is that a row found by a word is listed under the operation's own name, and the word is never recorded.

## Ranking

A row's tier is the best of its matches, lowest number first. At each degree of match, Brightfield's own names rank above an alias:

1. An exact match, case-folded, on the title or the long name.
2. A prefix of the title or the long name, or of any word in either, with the long name split at its hyphens. So "filter" lists "Filter rows" before an operation another tool calls "Filter", and "derive" and "cast" find "Add a calculated column" and "Change a column's type" through `derive-column` and `cast-column`, ranked with a title prefix. The long names keep the working words an analyst uses (derive, cast, dedupe, summarise) while the titles say it in plain English, so both are searched at the same tier.
3. An exact match, case-folded, on a whole alias.
4. A prefix of any word inside an alias, so "kee" finds "Keep Only" but not "Peek".
5. A fuzzy subsequence match on the title or the long name.
6. A match in the operation's sentence or the verb's help.

A query is trimmed, case-folded and apostrophe-folded before it is matched, so "KEEP ONLY ", "column's" and "column’s" match alike.

**Aliases never match fuzzily.** Three typed letters must not list a dozen rows matched through stray letters in other tools' words, so an alias matches by whole words and word prefixes only.

**Usage never outranks a correct match.** Inside a tier, rows order by score, then frecency, then the registry's frequency, then long name (`brightfield_keys::sort_ranked`). Frecency never moves a row across tiers, so a row the analyst uses often never pushes down one they named exactly.

A word several operations share lists each operation once, at its own best tier, in a fixed order. When a row matches on both its title and an alias, the better tier wins, and between equals the title wins.

These rules follow what the code of real command palettes and launchers does: a name outranks a synonym, and exact and prefix matches outrank fuzzy ones. No learning per query: the palette does not rank by the query that led to a choice, since almost no palette whose code can be read does.

**One matcher, one scale.** In the window every row on a typed query, operation or not, is ranked by arc's matcher, called in `CommandPalette::update_query` (`crates/brightfield-shell/src/overlays.rs`), so the two kinds of row interleave in one list. A verb that is not an operation has no title and no aliases, so it matches on its long name in tiers 1, 2 and 5 and on its help in tier 6. When an operation's catalogue words do not match a query, its row is ranked again on the registry entry's own label, verb and help, so a command whose menu name differs from its catalogue title (Add sources for `read-file`) is still found by its menu name. `brightfield-keys` keeps its own copy of the tiers, `rank_verb` in `crates/brightfield-keys/src/palette.rs`, which `palette_filter` uses on a typed query, so that crate stays free of the `arc` dependency; the window calls `palette_filter` with an empty query and does its own ranking, so changing `rank_verb` alone changes no row in the window. A parity test in `crates/brightfield-shell/tests/palette_words.rs` holds `rank_verb` to arc's tiers over alias-free inputs.

## What a row reads

A row leads with the title. Its muted detail says how it matched (`operation_detail` in `overlays.rs`):

| Matched on | Detail |
|---|---|
| The title or the sentence | the operation's sentence |
| The long name | the long name, such as `derive-column` |
| An alias with a source | `<word> in <source>`, such as `fill_null in Polars` or `WHERE in SQL` |
| An alias with no source | `also known as “<word>”`, with typographic quotes |

On an empty query, rows read under the ribbon's stage headings with their sentence as the detail, as before. filter-rows' and sort-rows' key verbs (`filter-rows-at-cursor`, `sort-rows-at-cursor`) differ from their long names; their rows read "Filter rows" and "Sort rows" and match on `filter-rows` and `sort-rows`.

**The cursor's column raises what fits it.** With an empty query and the grid's cursor on a column, a live operation that fits that column moves to the head of its own stage's rows: fill-nulls for a column with missing values, and cast-column for a column whose FineType type differs from the type it is stored as. Stage order stays as it is, and a greyed row is never raised.

## One title everywhere

Each place the window names an operation reads its catalogue title through `operation_ui::title(long_name)` (`crates/brightfield-shell/src/operation_ui/mod.rs`): the palette, the ribbon, a header's menu, the inspector's Operation section and the status band's sentences. An unknown name reads as its long name in words. So the title and the long name never drift apart: the window, arc and the public pages read one title from one place.

A title added later follows the same pattern as the thirteen the owner approved: plain words, in sentence case, saying what the analyst gets. The thirteen are Filter rows, Sort rows, Hide a column, Rename a column, Add a calculated column, Change a column's type, Fill in missing values, Summarise by group, Deduplicate rows, Take the first or last rows, Join tables on a key, Append tables and Read a file. They are the catalogue's to change, not the window's.

## Which commands each palette lists

Over the graph the palette lists every command the registry scopes to the Protocol. Over a chart, a draft, a grid or a dashboard it lists a fixed set (`chart_palette_verbs` in `crates/brightfield-shell/src/overlays.rs`): the chart's own commands, Save, Run and the row saves, the built operations, Split, the ribbon's tabs, the early-access doors, and the window's own commands. The window's own are the ones that mean the same whatever the canvas holds: the Outline and inspector rails, the console and each of its tabs, the open places, Grid, Chart, Relate and New chart, quick open, and Open, New, Rename, Untrust, Preferences and Quit. The window's `apply` takes each of these before either document sees it, so it acts from either palette, and one whose input is missing is listed greyed with its sentence, as over the graph. The console's tabs are scoped to the chart altitudes for that reason: the console is the window's, so they sit wherever its key does.

A command joins the chart palette only with a proof that choosing it there acts: `every_chart_palette_candidate_actually_dispatches` in `crates/brightfield-shell/tests/overlay_wiring.rs` chooses each row through the palette and reads the state it changes, and panics on a row it has no arm for. The window's own commands are proved apart, by `every_window_verb_on_the_chart_palette_acts_from_it` in the same file, which runs the proof `window_verb_proof` names for each, on a test thread of its own: the sweep's frame already holds a window for each of its arms, and one more overflows the thread's stack. So a window command added to the chart palette takes a proof in `window_verb_proof` and raises that test's count.

## Operators

An operator, one of arc's packaged executors recorded as an `op:` step (such as `parquet_export` or `http_fetch`), is listed as an operation is, from the same catalogue. Its title, sentence and aliases are arc's (`arc::words::of` on its bare name), `arc operation list` and `arc operation search` list the explorer-facing operators with the operations, and the palette ranks an operator's row on the same six tiers.

- **No group or badge of its own.** An operator's row sits under its stage (Connect, Shape, Model or Publish) among that stage's operations, led by its title, as an operation's is (`stage_of_verb` in `overlays.rs`). The owner ruled on 2026-12-16 that the analyst sees one catalogue. An operator runs only on Run, where an operation previews as it is made; its form says so (see `docs/operation-forms.md`), and its row does not.
- **A long name is split at `_` as well as `-`.** Operators are named in snake case, so "export" finds `parquet_export` at the long name's tier as "derive" finds `derive-column`.
- **Listed when its slot is built.** As with an operation, an operator's row is in the palette, the ribbon's stage tab and the Data menu once its window slot is (`crate::operator_ui::built`), and a word for an operator with no slot matches nothing. Today `convert_charset`, `encrypt_column`, `uv`, `bun`, `uvr`, `run_protocol`, `standardise_contact` and `parse_international_address` are built production slots under Shape, `http_fetch`, `dlt`, `html_link_discover`, `opendal_fetch`, `opendal_list`, `archive_extract`, `statistics_read`, `pdf_read` and `evtx_read` under Connect, `statsforecast`, `surprise`, `reconcile`, `splink`, `image_embed`, `ydf`, `ydf_apply`, `sklearn_linear` and `model_store` under Model, and `parquet_export`, `opendal_put`, `archive_create`, `stata_write` and `google_sheets_write` under Publish; `html_link_discover` displays its key-registry title and matches its title, bare name, and verb until `arc`'s catalogue lists it. `registered_operator_slot_interleaves_seamlessly_under_its_stage` in `tests/palette_words.rs` checks both production rows and temporary test slots across stages.
- **No key by default.** An operator's row shows a key only when its slot takes one, since the grid's letters are the operations'.
- **A greyed row says which edition runs it.** The three script rows need the full edition, so in the Mac App Store edition each is greyed, and the reason it gives, as a refused start does, is "<title> needs Brightfield Studio." (`the_script_step_forms_need_brightfield_studio` in `tests/beyond_edition.rs`; `docs/ribbon.md` says how a greyed command reads).
- **Run a command is the window's own row.** A step that runs a line of shell is no operator and is in no catalogue of arc's, so `add-command-step` is a verb of the window's registry with no aliases from arc. The palette matches such a verb on its long name and its help, so its help opens with the title the ribbon shows, "Run a command", and the title finds it. It needs the full edition as the script rows do.

## Choosing a row

Confirming a row goes through `MeridianApp::start_operation`, the entry point its key uses, and nothing about the word travels: the step, the panel and the history say the long name. Long names are still looked up exactly when an operation is recorded; aliases are for finding an operation only. A filter or sort chosen from the palette is asked in the row at the grid's foot, as its key asks, and each other operation starts in its own place. `crates/brightfield-shell/tests/operation_from_a_word.rs` types a word, takes the row, saves, and holds the step to the one its key records for the same cell and arguments, byte for byte.

## Frecency

`brightfield_keys::Frecency` keeps each use of a command from the palette as its long name and the time it was made. A use's weight halves every fourteen days and never falls to nothing, so a command used once long ago still ranks above one never used. Only the newest 1,000 uses are kept. Frecency is kept per command, not per query.

It is kept between sessions in `palette-history.json` in the user config folder (`crates/brightfield-model/src/palette_history_file.rs`, located by `crates/brightfield-shell/src/palette_history.rs`), beside the dock layout and like it never part of a Protocol. A file that is missing, empty, corrupt or written in a later format loads as no history without a word to the analyst, and the next pick overwrites it. A process that has not named its config folder, such as a test, keeps the history in the folder `BRIGHTFIELD_CONFIG_DIR` names, or else in memory only.

Frecency orders rows within a tier on a typed query, and within each stage on an empty one.

## Out of scope

- **Spreadsheet formulas.** Most are functions used inside an expression, not operations, and are a design of their own.
- **The palette's layout, card and where it opens** are unchanged by word search.
