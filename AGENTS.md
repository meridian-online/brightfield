# Agents

[`CLAUDE.md`](CLAUDE.md) holds the project's instructions: product positioning, public-repo rules, the local and pull-request gate (`cargo xtask ci` and `cargo xtask gate`), implementation pitfalls to check before committing, and the `docs/` index saying which design record to read before editing each subsystem.

[`REVIEW.md`](REVIEW.md) holds the shared review checklist and Brightfield-specific review guidelines (under `## Repo-specific`). Read the relevant `docs/` file and `CLAUDE.md`'s implementation pitfalls before making changes, and run the quick checks (`cargo xtask ci --step fmt`, `--step clippy`, touched tests including deferred `brightfield-shell` end-to-end tests, and `--step comment-citations` after committing) before pushing.
