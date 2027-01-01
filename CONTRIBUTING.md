# Contributing to Brightfield

Thank you for helping. This guide says what you can send, how to extend Brightfield without changing it, how to build and test it, and what we check in a review.

## What you can send

**Send these directly.** They need no discussion first:

- a bug report, with the smallest data file, chart or Protocol that shows the problem
- a bug fix, with a test that fails without it
- a documentation fix
- a test

**Open an issue first for a new feature.** That includes a change to how the window looks or behaves. Use the [feature request form](https://github.com/meridian-online/brightfield/issues/new?template=feature-request.yml), and wait for a maintainer to agree before you write the code. A large feature that arrives without an issue may be closed without a review.

**Ask for a dataset, or report an error in one,** through the [open-analytics issue forms](https://github.com/meridian-online/open-analytics/issues/new/choose).

**Report a security problem privately,** as the [security policy](https://github.com/meridian-online/.github/blob/main/SECURITY.md) says. Please do not open a public issue.

## Extending Brightfield

Brightfield takes no code plug-ins. You extend it with files that it reads:

- **Charts.** A chart is a [Mosaic](https://idl.uw.edu/mosaic/) spec in a YAML file under `charts/` in a Protocol's folder, and a dashboard is one under `dashboards/`. [Charts and dashboards](docs/charts-and-dashboards.md) says what each holds, and [`examples/`](examples/) has specs to start from. [DEVIATIONS.md](DEVIATIONS.md) lists where Brightfield differs from Mosaic.
- **Colours.** A chart can set its own with `colorScheme` or `colorRange`. There are no theme files: the window itself is light or dark.
- **Protocols.** A Protocol is a folder of data steps that [arc](https://github.com/meridian-online/arcform) runs and Brightfield draws. Share the folder and someone else can open it. To add a kind of step or a SQL function, see [Extending arc](https://github.com/meridian-online/arcform/blob/main/docs/EXTENDING.md).

## What the Mac App Store edition can run

There are two editions, built from this one code base. **Brightfield**, the Mac App Store edition, runs under Apple's App Sandbox. **Brightfield Studio**, the edition you install yourself, does not. A build from source with no features turned on is Brightfield Studio.

The Mac App Store edition does not run:

- a `command:` step, or a precondition that runs a shell command
- an operator that starts a program from outside the app, such as `uv`
- a DuckDB extension that is not built into the app. The built-in ones include `excel`, `sqlite`, `postgres`, `mysql`, `httpfs`, `ducklake`, `spatial` and `finetype`.
- a connection or secret that needs one of those other extensions, such as `bigquery` or `snowflake`

It opens such a Protocol in restricted mode, where you can read its steps and saved results but not run it. It also reads only the folders you allow it to, plus `~/Downloads`.

So a change that downloads code, starts another program or reads a path you did not choose cannot work in that edition. Say in your pull request how your change behaves there. [Brightfield under App Sandbox](docs/app-sandbox.md) has the full rules.

## Build and test

macOS is the platform we test on. Linux and Windows builds are not validated yet.

You need:

- **Rust**, through [rustup](https://rustup.rs). [`rust-toolchain.toml`](rust-toolchain.toml) picks the version.
- **A C++ compiler**, for DuckDB, which is built from source. On macOS, `xcode-select --install` provides it. The first build takes a while.
- **A C compiler and `make`**, for libpostal, the address parser arc's `parse_international_address` operator runs, which is also built from source. On macOS, `xcode-select --install` provides both. GCC 14 and later refuse one line of libpostal's source unless the build is started with `CFLAGS=-Wno-incompatible-pointer-types`; Apple's compiler needs nothing.
- **For the window's end-to-end tests:** [cargo-nextest](https://nexte.st), and the pinned DuckDB command line tool for those that run a Protocol.
- **For the full run of checks:** cargo-nextest, Python 3, [jq](https://jqlang.org), [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) and the pinned DuckDB command line tool.

Run the app on an example:

```sh
cargo run -p brightfield-shell -- examples/scatter.yaml
```

A build from source shows no column types until you run `scripts/stage-finetype-bundle-for-source-run.sh`.

While you work:

```sh
cargo xtask ci --step fmt
cargo xtask ci --step clippy
cargo test -p <the crate you changed>
```

Two crates need something else on that last line:

- **`brightfield-render`** has tests that share the graphics device, so run them one at a time: `cargo test -p brightfield-render -- --test-threads=1`.
- **`brightfield-shell`**, the crate that holds the window, has end-to-end tests that each need a process of their own, so `cargo test` over the whole crate is not supported. Its unit tests share the graphics device and environment variables, so run them one at a time. Then run the end-to-end files you touched with [cargo-nextest](https://nexte.st):

  ```sh
  cargo test -p brightfield-shell --lib -- --test-threads=1
  scripts/fetch-duckdb-cli.sh "$(rustc -vV | sed -n 's/^host: //p')" target/duckdb-cli
  export ARC_DUCKDB_BIN="$PWD/target/duckdb-cli/duckdb"
  cargo nextest run -p brightfield-shell --test shell <file>::
  cargo nextest run -p brightfield-shell --test gpu --test-threads 1 <file>::
  ```

  [Shell tests](docs/shell-tests.md) says which suite a file is in. The full run of checks leaves these end-to-end tests out, so run them yourself if you changed what the window does.

Before you open a pull request, commit your work and run everything:

```sh
cargo install --locked cargo-nextest@0.9.152 cargo-deny@0.20.2
scripts/fetch-duckdb-cli.sh "$(rustc -vV | sed -n 's/^host: //p')" target/duckdb-cli
cargo xtask ci
```

If your branch changes the arcform revision in `Cargo.lock`, the run ends with the DuckDB parity check, which builds DuckDB from source the first time: 30 to 90 minutes, and it needs `cmake` and `ninja`. The run compares your branch with `origin/main`, so if `origin` is your fork, bring its `main` up to date first, or an arc that moved here since will read as your change.

`cargo xtask ci --list` names each step, and `cargo xtask ci --step <name>` runs one again.

Some tests compare pictures against images drawn on one particular Mac. If one fails on your machine and your change does not affect drawing, say so in the pull request. Please do not redraw the image.

## What runs on your pull request

GitHub runs the formatting, comment, licence, advisory and repository checks. The full build and test run happens on a maintainer's Mac and posts a `local-gate` status. It does not run code from a fork, so your pull request will not show that status, and a maintainer arranges the run after reading your change. [The pull-request gate](docs/pull-request-gate.md) says how it works.

## Using AI tools

You may use AI tools. We do too. The change is still yours:

- Understand each line you send, and be ready to explain it.
- Run the tests yourself.
- Write the issue or pull request in your own words.
- If a reviewer asks how you used AI, say so.

We close fully automated submissions, and changes their author cannot explain.

## Before you open a pull request

- Keep it to one change, and say what it does and why.
- Read [REVIEW.md](REVIEW.md). It is the checklist we review against.
- Add a file to [`changelog.d/`](changelog.d/README.md) if someone using Brightfield would notice the change. Do not edit `CHANGELOG.md`.
- Check the licence of each dependency you add. Permissive licences such as MIT, BSD and Apache-2.0 are fine. We do not accept GPL or AGPL dependencies. Name any other licence in the pull request so we can decide.

## Licence

There is nothing to sign. You keep the copyright in your work, and you offer it under this repository's [MIT licence](LICENSE).

Everyone taking part follows the [code of conduct](https://github.com/meridian-online/.github/blob/main/CODE_OF_CONDUCT.md).
