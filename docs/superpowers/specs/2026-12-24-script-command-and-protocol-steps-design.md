# Steps that run a script, a command or another Protocol

## What this adds

Five kinds of step can be written by hand in a Protocol's file today and not made in the window: a Python script, a JavaScript or TypeScript script, an R script, a line of shell, and a run of another Protocol. This gives each a form that is found from the palette, kept, saved and run as every other step is, and has the Mac App Store edition say which of them it cannot run.

Four of the five are arc operators (`uv@1`, `bun@1`, `uvr@1`, `run_protocol@1`) and join the shared operator form through a slot each, as `docs/operation-forms.md` describes. The fifth, a `command:` step, is not in arc's catalogue. It gets a form of its own and is written through `manifest_edit::write`, the one path the window has for a manifest key that is not an operation's.

## Goals

1. **The arc pin moves** to the arc that holds `bun@1` and `uvr@1`, and everything the newer catalogue adds is registered so the registry tests hold: each new operator has a keys entry (unbuilt unless listed here), each new operation an unbuilt slot, and each new operator a row in `beyond_edition::OPERATORS` saying which outside program it starts.
2. **Run a Python script, Run a JavaScript or TypeScript script, Run an R script.** Three operator slots, started on any trusted, writable Protocol (`OperatorStart::Protocol`), in the Shape stage where arc files them.
   - `script` offers the files in the Protocol's folder that carry the language's extensions, and takes a typed path.
   - `sha256` is filled from the file when the script is chosen. Under it the form says whether the digest matches the file as it is on disk, and when it does not, offers "Use the file's digest".
   - A script that is not in the folder, and a digest that does not match the file, are faults that stop Keep and Save, since arc would refuse the step at Run.
   - Every other key (`reads`, `produces`, `deps`, `args`, and R's `r`) is drawn by the shared form.
3. **Run a reusable Protocol.** One operator slot, started on any trusted, writable Protocol.
   - `protocol` offers the folders beside and beneath the Protocol that hold a Protocol file, as relative references, and takes a typed reference, including a registry one.
   - When the reference is a local folder whose Protocol file reads, `params`, `inputs` and `outputs` are drawn from what the child declares: a row for each declared parameter with its default as the hint, a row for each input slot, and a row for each declared output with the place it lands in this Protocol. A reference the form cannot read (a registry reference, or a folder that is not there yet) falls back to the shared key and value table.
   - `secrets` and `allow_publish` are drawn by the shared form.
4. **Run a command.** A new form, `add-command-step`, in the inspector's Operation section.
   - Fields: the step's name, an optional one-line description, the command line (several lines allowed), what it reads (`depends_on`), what it produces (`produces`), the programs it uses, and whether what it prints is kept, with the name it is kept under (`output`).
   - Each program named is written as a `tool:` precondition (`name`, with `$ARC_TOOL --version` as its version line), since arc refuses a command line that calls a program outside its core set unless the step declares it. The form says what declaring a program changes: the step is then skipped on a later run until its command, what it reads, what it produces or one of its programs changes.
   - Checked on every edit, in process, by loading a one-step Protocol holding the draft through arc's own loader, which checks the step's shape. A fault stops Keep. arc checks the line's shell syntax and the programs it calls only when a run starts, and its library does not offer that check, so a line that does not parse, or that calls a program the step does not name, is refused at Run in arc's words. The form's hint says so.
   - ⌘↵ or the Keep button keeps it, as the check form does, since Enter is a new line in the command. Esc cancels.
   - A kept command step is drawn on the graph and the sidebar from its declared reads and outputs with the not-recorded mark, reopens in the form for correction, and is taken back by `remove-step`.
   - Save appends the step to the Protocol file through `manifest_edit::write`, as one version in the Protocol's history.
   - A data-file Protocol that holds a saved command step reopens, and takes further steps.
   - The form opens with one line saying a SQL step or an operation is the better choice where one does the work.
5. **The inspector shows a command step's command line** in its Step section.
6. **The Mac App Store edition says what it cannot run.**
   - The commands that start a script form and the command form are greyed in that edition, and the reason reads "<command> needs Brightfield Studio.", through the `FullEdition` need the availability rules already hold.
   - `bun` and `uvr` join `uv` as operators that start an outside program, so a Protocol holding one opens restricted with the step named.
   - Run a reusable Protocol is offered in that edition. A Protocol whose `run_protocol` step names a local child holding a step the edition cannot run opens restricted, and the sentence names both steps. A `run_protocol` step that names a registry reference opens restricted too, since Brightfield cannot read the child's steps before the run fetches them.
7. **Each form has an end-to-end test** that finds it from the palette, fills it, keeps it, saves it and runs it.

## Non-goals

- **Writing or editing the script itself.** The Protocol carries the script; the form picks one that is already in its folder. Nothing here creates a starter script or opens an editor on one.
- **Editing a saved command step's command line.** Step settings already edits a saved step's retry, time limit, conditions and description. Changing the command, its reads or its outputs after Save is done in the Protocol's file.
- **A step's own `secrets:` list** on a script or command step. `arc operator record` takes no step-level key, and the list is written by hand until a later change adds it to the forms.
- **Suggestions for `reads` and `produces`** beyond what the shared list widget draws.
- **Keys for any of the five.** No operator has a key, and a shell step is the last resort among step kinds.
- **Checking a command's shell syntax and programs before Run.** arc's library does not offer the check its run makes. Asking arc to offer it is a follow-up for arc.
- **Building any other operator or operation the newer arc adds.** They are registered unbuilt.
- **A proof under the real App Sandbox** that a child Protocol outside the granted folder is reached. The managed test suite covers the edition's rules; the sandbox itself is measured on a TestFlight build, which is outside this change.

## Design

### The pin move

`Cargo.toml`'s `rev` and `Cargo.lock` move together, following the README's procedure. The registry tests then name what is missing: keys entries for the new operators, unbuilt slots for the new operations, and a retitled label. `beyond_edition::OPERATORS` gains a row for every operator arc now holds, each read from arc's operator code: `Some(program)` where it starts one, `None` where arc does the work itself. A test is added that holds that list to arc's catalogue in both directions, so the next pin move cannot leave an operator unlisted. The two other lists kept by hand follow in the same task: `preview_writes.rs`'s `PUBLISHERS`, the operators a preview must not run, and `node_preview.rs`'s `NETWORK_OPS`, each new operator placed by arc's stage and ingress marking at the new revision, so a preview never uploads or fetches for an operator the lists had not heard of.

### The script slots

One module, `operator_ui/script.rs`, holds the three slots and what they share:

- **`script` widget.** A line with chips for the matching files found by walking the Protocol's folder (skipping `build/`, `db/` and dot-folders, capped), each a path relative to the folder. Choosing or typing a path that names a file fills `sha256` when it is blank or held the last file's digest.
- **`sha256` widget.** The digest as a read-only line with its state beneath: "Matches scripts/clean.py", or "scripts/clean.py has changed since this digest was taken" with the button. The digest of the file is read when the script path changes and when the form is opened, not on every frame: the form keeps the last reading keyed by path, modified time and length.
- **A slot-level check.** `OperatorUi` gains an optional `check` function, given the draft and the Protocol's folder, that returns faults by key. The form adds them to arc's faults, so they are drawn under their fields and stop Keep. The script slots use it for the missing file and the stale digest.
- **Defaults.** The first matching file under the folder, if there is one, with its digest; `r` empty for R so the explorer names the version; step name `run_<script stem>`.

### The Protocol slot

`operator_ui/run_protocol.rs`:

- **`protocol` widget.** Chips for each folder that holds a Protocol file: children of the Protocol's folder as `./name`, siblings as `../name`. A typed value is kept as typed.
- **Reading the child.** For a local reference, the child's Protocol file is parsed (without arc's full validation, as arc's own resolver does) and its declared `params`, `inputs` and `outputs` are kept on the form, keyed by the reference, the file's modified time and its length.
- **`params`, `inputs`, `outputs` widgets.** One row per declared name. A blank row is left out of `with:`, so a parameter with a default takes it. An output row's destination defaults to the output's own path. A value already in `with:` under a name the child no longer declares is still drawn, marked, so nothing is dropped silently.
- **A slot-level check.** When the child's Protocol file reads, a required input left blank, a parameter with no default left blank, and a name the child does not declare are faults that stop Keep, since arc refuses each when the run starts. A blank optional input and a blank parameter with a default keep. A reference the form cannot read raises none of these.
- **Step name** `run_<child folder or name>`.

### The command form

`command_form.rs`, modelled on the check form's wiring and on Step settings for a form with no preview:

- **State.** `MakingCommand` on the window, cleared wherever the check form's state is cleared (document swaps, `close_open_forms`).
- **The step text.** One function turns the draft into the YAML list item Save appends, through `serde_yaml`, so quoting is YAML's own. The same text is what the live check loads.
- **Kept.** `TypedStep` gains a `command` field carrying the draft and its declared reads and outputs. It is laid out by a `StepReading` of kind command, so the graph draws it as it draws a saved one.
- **Save.** `record_pending` gains a command arm that calls `manifest_edit::write` with an `Append` to `steps` (a `Replace` when the list is empty). A refusal is shown in arc's words and the step stays kept.
- **Reopen.** `generated.rs` gains `parse_command_step` beside `parse_check_step`, and a command effect, so a data-file Protocol holding one reads back and `writes_beside` lets the next Save through.
- **Availability.** Needs an editable Protocol and the full edition. Reached from the palette and the Shape ribbon tab.

### The edition

- `uv`, `bun`, `uvr` operator verbs and `add-command-step` carry `Need::Grant(Grant::FullEdition)`. For the operators, `OperatorUi` gains a `full_edition: bool` that `verb_entry` reads, and the keys entries carry the same need.
- `beyond_edition` gains a reason for a child: the step, the child, and the reason found in the child. Local children are followed to the depth arc allows, with a guard against a cycle. A registry reference gives a reason of its own.

### Words

All new sentences follow `docs/copy-standard.md`: "you", no YAML key in a window notice, sentence case. The banner and refusal sentences:

- "Step {step} runs the Protocol {child}, whose step {inner} runs {program}, which this edition cannot run."
- "Step {step} runs a Protocol from the registry, which this edition cannot check before it runs."
- Command form notice: "A command runs on your Mac outside Brightfield's checks. Use a SQL step or an operation where one does the work."
- Programs hint: "Name each program the command starts, apart from the shell's own commands and the basic file commands such as cp, mv and mkdir. Run refuses a step that starts a program it does not name, and a line the shell cannot read. A step that names its programs is skipped on a later run until its command, what it reads, what it produces or one of its programs changes."

## Calls made on the owner's behalf

Each is reversible and the owner's to overturn.

1. **All four operators sit in the Shape stage**, where arc's catalogue files the three script operators. `run_protocol` has no stage in arc; Shape keeps the four together.
2. **The command form is reached from the palette and the ribbon, with no key and no Data menu item.** The menu holds only commands with a key, and a shell step is the last resort, so it does not take one of the grid's few free letters.
3. **A missing script and a stale digest stop Keep**, where arc would refuse only at Run. A step known to fail is not worth recording.
4. **The digest follows the file when the script is chosen, and is never changed silently afterwards.** After that the explorer presses the button, so a changed script is noticed.
5. **Programs are declared by bare name with `$ARC_TOOL --version`.** A program at a path, or one identified by its bytes, is written by hand.
6. **The Mac App Store edition does not run a Protocol fetched from the registry by a `run_protocol` step.** It cannot be read before the run, and it could hold a command step. This one is a product call as much as a technical one, and is flagged for the owner: the edition could instead trust registry Protocols, or check them after the fetch.
7. **Run a reusable Protocol is offered in the Mac App Store edition** for a local child, on the reading that arc runs the child with its own code. Its reach under the real sandbox is not measured here.
8. **The form does not create scripts.**

## Testing

- Unit tests beside each slot: defaults pass arc's check, the slot check names a missing file and a stale digest, the child's declarations are read.
- `beyond_edition` unit tests: `bun`, `uvr`, a local child with a command step, a cycle of children, a registry reference, and the catalogue-coverage test.
- End-to-end, in the `shell` suite: one test per form (palette, fill, keep, save, run). The gate runs offline and its machine need not hold `uv`, `bun` or `uvr`, so each script test puts a stand-in program of that name first on the run's `PATH`: a few lines of shell that answer the version question arc asks and write the file the step produces. The test then asserts the run finished and the file is there, which proves the step Brightfield saved is one arc starts. The command and Protocol tests need no stand-in: the command uses arc's core programs, and the child Protocol is a SQL step.
- The command form's test also reopens the saved data-file Protocol and saves a further step.
- Managed suite: the four gated verbs are refused with the Studio sentence, and Run a reusable Protocol opens.
