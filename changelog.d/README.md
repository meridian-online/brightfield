# Changelog entries

If someone using Brightfield would notice your change, add a file here, such as `join-label-edges.md`. Do not edit `CHANGELOG.md`: a file of your own does not clash with anyone else's.

Write the entry as it should appear in the release notes, under `### Added`, `### Changed` or `### Fixed`:

```markdown
### Fixed

- Join labels at the edge of the Model diagram are no longer cut off.
```

- **Say what a person using the app notices**, not how the code changed.
- **Name the file** in lower-case letters, digits and hyphens, after the change.
- **Use more than one heading or bullet** if the change needs it. Indent a bullet's further lines by two spaces.

`cargo xtask ci --step changelog-entries` checks the files. Preparing a release runs `scripts/changelog.py gather X.Y.Z`, which moves the entries into `CHANGELOG.md` and deletes their files.
