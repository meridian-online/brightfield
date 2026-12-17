# Secrets in a run

A Protocol names the secrets its steps read in `arcform.yaml`, by environment-variable name only: a step's `secrets:` list, a top-level `secrets:` service secret's `env:` map, or an operator's typed `with:` keys. Brightfield keeps the values in the macOS Keychain behind `SecretStore` (`crates/brightfield-shell/src/secrets.rs`) and binds a name to a saved value only when the analyst says so, per Protocol, in `credentials.json`. Read this before changing what the window says on open about missing secrets, how a Run asks for them, which previews run, or how an operation's form picks a secret.

## On open

`secret_check::open_status` reads which required secrets nothing supplies: in-process, from the manifest, the process environment, the keys of the manifest's `.env` files and `credentials.json`'s index. It reads no Keychain value and starts no subprocess, so opening a Protocol never raises a Keychain prompt. `window/secret_gate.rs` reads it again whenever the window shows another folder, the manifest's modification time or length changes, the Protocol's bindings change, a `.env` file it names changes, or its trust does. A restricted Protocol is not checked until it is trusted.

When something is missing, the canvas banner names it in the same band as missing packs: `Needs 2 secrets (A, B)`, or `Needs <pack> (<size>) and a secret (A)` when both are missing, so two banners never stack. It offers **Configure & run**, which is a Run, and **Manage credentials**, which opens the Credentials sheet. Nothing opens on its own.

## On Run

`MeridianApp::gate_run` holds every Run, from the title band, a key, the palette, the banner or a panel. A Protocol that declares no secret goes straight to the pack gate (`docs/downloaded-assets.md`), with no extra subprocess. One that declares any runs `arc secrets check --runnable --json` on a worker. `--runnable` leaves out the steps `arc run` would skip as fresh, so editing a downstream SQL step does not ask for the credentials of an upstream fetch that will not run again.

A required secret of a step that would run, which neither the environment, a `.env` file nor a binding to a saved credential supplies, raises **Secrets for this run** (`secrets_run_sheet.rs`). Each secret offers:

- **Bind saved**: a saved credential, best matches first, recorded as an explicit binding of this Protocol.
- **Save new**: a label and a masked value, saved to the Keychain and bound.
- **Use once**: a masked value held in memory for this run only.

Secrets read in one place under one credential-set `group_hint` (an R2 bucket's key id and secret, say) are drawn together; the `single` hint `arc` gives a lone variable groups nothing, and two buckets of one kind stay apart. A saved credential set of that kind binds a group with one click. **Continue & run** is greyed, with its reason, until every secret has an answer. It records the bindings and new secrets, then hands the run to the pack gate carrying the one-time values. `launch_run` resolves the bound values from the Keychain at that moment only, merges the one-time values, and `Run::begin_with_secrets` writes them to `arc run --secrets-stdin` and wipes them. A write that fails keeps the sheet open, saying why; a secret saved before it is shown as bound to what was saved, so a retry binds it again rather than saving a second copy. **Cancel**, Esc, a click on the backdrop or a sheet that something else replaces leave the Protocol unrun, writing nothing to the Keychain or `credentials.json` beyond what such a failed attempt had already saved. **Manage credentials** lets the run go and opens the Credentials sheet.

While the check runs, Run reads as under way and a second press is the same press. A held run of a Protocol the window has left is let go, and its sheet closed. A check that fails hands the run on unchanged, so `arc` says what is wrong in its own words.

## Previews

The window's own runs never run a step that reads a secret, and never read a Keychain value:

- A node no run reached (`window/preview_run.rs`): a plain preview asks `arc secrets check --runnable --json` first, and a sample checks the steps the node stands on in the manifest (by name, or by a file one of them writes), with the hooks and connections every run reads, since a sample's fresh copy skips nothing; a top-level secret no step or hook names holds no sample back, but a `notify` webhook does, since the sample's copy would send it. If any would read a secret, supplied or not, the pane says **Needs secrets - click Run** and offers Run.
- `own_files::run_preview`, behind a model edit, a load and a chart's preview, answers the same words as its refusal. Reopening an own-files Protocol carries on past it over the tables the last run made, as it does past a refused step file.
- The model window's Run hands `arc` no secret, so it refuses a Protocol with a secret-bearing step that would run and says to run it from its Protocol window. When the model pane is shown and secrets are missing, the canvas banner greys **Configure & run** with that same sentence while keeping **Manage credentials** available.

A table an earlier run made is read from the database as before, and a Protocol that declares no secret previews as before.

## Picking a secret in a form

`secrets_picker.rs` holds two pickers for operation forms: `SecretPicker` for one variable and `CredentialGroupPicker` for a credential set's slots, each with **New secret…** and **Manage credentials…**. `record_picks` keeps a pick: the form's `SpecEdit`s, which write only variable names, go through `arc::spec::edit_spec_with_history` first, so a manifest that would not load records nothing, and each name is then bound to its credential and slot for the Protocol.

## Rulings

- **Explicit bindings only.** A saved secret whose suggested name matches a declared variable is offered first in a chooser, but never injected without a binding.
- **The open check stays in-process; the Run check asks `arc`.** Only `arc` knows which steps a run will skip, and asking it on open would start a subprocess for every Protocol shown.
- **A preview defers even when the secret is bound or in `.env`.** A preview is a run nobody asked for, and an authenticated call or a Keychain prompt should follow a press of Run.
- **The model window's Run refuses rather than asking.** It runs outside the gate, and own-files Protocols rarely declare secrets; its Protocol window's Run asks.
- **A one-time value is not kept across a failed or cancelled hold.** It travels with the held run and is wiped when that run is let go, so a later Run asks again.
