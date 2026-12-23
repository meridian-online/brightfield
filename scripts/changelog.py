#!/usr/bin/env python3
"""Each pull request's changelog entry is a file of its own, gathered at a release.

WHY
    When every pull request adds its line near the top of CHANGELOG.md, one
    merge makes the next pull request clash, and each clash costs a new commit
    and usually another full gate. Two pull requests that each add a file do
    not clash.

AN ENTRY
    `changelog.d/<short-name>.md`, written as it will appear in CHANGELOG.md:

        ### Fixed

        - Join labels at the edge of the Model diagram are no longer cut off.

    The headings are `### Added`, `### Changed` and `### Fixed`. A file may use
    more than one of them, each once, with at least one bullet under it. A
    bullet's further lines are indented by two spaces. The name is lower-case
    letters, digits and hyphens. `README.md` and dotfiles are not entries.

USAGE
    scripts/changelog.py check [--root DIR]
        Every entry reads as above, and CHANGELOG.md's `## [Unreleased]`
        section holds its pointer to changelog.d/ and nothing else.
    scripts/changelog.py gather X.Y.Z [--date YYYY-MM-DD] [--root DIR]
        Writes the entries into CHANGELOG.md as `## [X.Y.Z] - DATE`, grouped by
        heading and in file-name order within one, then deletes their files.
        The date is today's unless given. Nothing is written or deleted unless
        `check` would pass.
    scripts/changelog.py self-test

    Exit 0 on success, 1 on a finding, 2 when a file cannot be read or written.
    `scripts/check-release-tag.py --tag` refuses a release with entries left in
    changelog.d/.
"""

from __future__ import annotations

import argparse
import datetime
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHANGELOG_REL = "CHANGELOG.md"
ENTRIES_REL = "changelog.d"
README = "README.md"

HEADINGS = ("Added", "Changed", "Fixed")
NAME_RE = re.compile(r"^[a-z0-9]+(-[a-z0-9]+)*\.md$")
VERSION_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+$")
UNRELEASED = "## [Unreleased]"
UNRELEASED_NOTE = (
    "Entries for the next release are files in [`changelog.d/`](changelog.d/README.md), "
    "gathered here when the release is prepared."
)


class Refused(Exception):
    """One or more findings, a line each."""


def entry_paths(root: Path) -> list[Path]:
    """Everything in changelog.d/ that is not its README or a dotfile, by name."""
    folder = root / ENTRIES_REL
    if not (folder / README).is_file():
        raise Refused(f"{ENTRIES_REL}/{README} is missing; {CHANGELOG_REL} sends people there to add an entry")
    return sorted(
        (p for p in folder.iterdir() if p.name != README and not p.name.startswith(".")),
        key=lambda p: p.name,
    )


def parse_entry(path: Path) -> dict[str, list[str]]:
    """The entry's bullets under each heading, each bullet with its further lines."""
    where = f"{ENTRIES_REL}/{path.name}"
    if not path.is_file() or not NAME_RE.match(path.name):
        raise Refused(
            f"{where}: an entry is a file named in lower-case letters, digits and hyphens, ending `.md`"
        )
    sections: dict[str, list[str]] = {}
    bullets: list[str] | None = None
    for number, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.rstrip()
        if not line:
            continue
        if line.startswith("### ") and line[4:] in HEADINGS:
            if line[4:] in sections:
                raise Refused(f"{where}:{number}: `{line}` is there twice")
            bullets = sections[line[4:]] = []
        elif line.startswith("- ") and bullets is not None:
            bullets.append(line)
        elif line.startswith("  ") and bullets:
            bullets[-1] += f"\n{line}"
        else:
            raise Refused(
                f"{where}:{number}: expected `### Added`, `### Changed` or `### Fixed`, "
                f"then `- ` bullets under it, and found `{line}`"
            )
    empty = [h for h in sections if not sections[h]]
    if empty or not sections:
        raise Refused(f"{where}: " + (f"`### {empty[0]}` has no bullet under it" if empty else "the file is empty"))
    return sections


def split_changelog(text: str) -> tuple[str, str]:
    """CHANGELOG.md up to the end of its Unreleased section, and from there on."""
    lines = text.splitlines(keepends=True)
    starts = [i for i, line in enumerate(lines) if line.rstrip() == UNRELEASED]
    if len(starts) != 1:
        raise Refused(f"{CHANGELOG_REL}: expected one `{UNRELEASED}` heading, found {len(starts)}")
    end = next((i for i in range(starts[0] + 1, len(lines)) if lines[i].startswith("## ")), len(lines))
    if "".join(lines[starts[0] + 1 : end]).strip() != UNRELEASED_NOTE:
        raise Refused(
            f"{CHANGELOG_REL}: `{UNRELEASED}` holds something other than its pointer to {ENTRIES_REL}/. "
            f"Move each entry to a file there ({ENTRIES_REL}/{README} says how), and leave this line alone "
            f"under the heading:\n{UNRELEASED_NOTE}"
        )
    return "".join(lines[:end]), "".join(lines[end:])


def read_all(root: Path) -> tuple[list[Path], dict[str, list[str]], str, str]:
    """Every entry and the changelog, or one refusal naming every finding."""
    findings: list[str] = []
    bullets: dict[str, list[str]] = {h: [] for h in HEADINGS}
    paths = entry_paths(root)
    for path in paths:
        try:
            for heading, items in parse_entry(path).items():
                bullets[heading] += items
        except Refused as exc:
            findings.append(str(exc))
    head = tail = ""
    try:
        head, tail = split_changelog((root / CHANGELOG_REL).read_text(encoding="utf-8"))
    except Refused as exc:
        findings.append(str(exc))
    if findings:
        raise Refused("\n".join(findings))
    return paths, bullets, head, tail


def check(root: Path) -> None:
    paths, *_ = read_all(root)
    print(f"changelog: {len(paths)} entries in {ENTRIES_REL}/ read as they should.")


def gather(root: Path, version: str, date: str) -> None:
    if not VERSION_RE.match(version):
        raise Refused(f"`{version}` is not three dot-separated numbers, like 0.1.12")
    paths, bullets, head, tail = read_all(root)
    if not paths:
        raise Refused(f"{ENTRIES_REL}/ holds no entry, so {version} would have no release notes")
    if re.search(rf"^## \[{re.escape(version)}\]", tail, re.M):
        raise Refused(f"{CHANGELOG_REL} already has a `## [{version}]` section")
    section = f"## [{version}] - {date}\n\n"
    for heading in HEADINGS:
        if bullets[heading]:
            section += f"### {heading}\n\n" + "\n".join(bullets[heading]) + "\n\n"
    text = f"{head.rstrip()}\n\n{section}{tail}".rstrip() + "\n"
    (root / CHANGELOG_REL).write_text(text, encoding="utf-8")
    for path in paths:
        path.unlink()
    print(f"changelog: {len(paths)} entries gathered under `## [{version}] - {date}` and their files deleted.")


# ── self-test ───────────────────────────────────────────────────────────────


def self_test() -> int:
    passed = 0
    failed: list[str] = []

    def expect(label: str, ok: bool) -> None:
        nonlocal passed
        if ok:
            passed += 1
        else:
            failed.append(label)

    def refusal(fn) -> str | None:
        try:
            fn()
        except Refused as exc:
            return str(exc)
        return None

    released = "## [1.2.2] - 2026-10-01\n\n### Fixed\n\n- Older.\n"
    log = f"# Changelog\n\n{UNRELEASED}\n\n{UNRELEASED_NOTE}\n\n{released}"
    fixed = "### Fixed\n\n- A thing.\n"

    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)

        def tree(name: str, entries: dict[str, str], changelog: str = log) -> Path:
            root = base / name
            (root / ENTRIES_REL).mkdir(parents=True)
            (root / CHANGELOG_REL).write_text(changelog, encoding="utf-8")
            for file, text in {README: "How to write one.\n", ".DS_Store": "x", **entries}.items():
                (root / ENTRIES_REL / file).write_text(text, encoding="utf-8")
            return root

        good = tree(
            "good",
            {
                "b-second.md": "### Added\n\n- B.\n\n### Fixed\n\n- B fix,\n  on two lines.\n",
                "a-first.md": "### Fixed\n- A fix.\n- Another.\n",
            },
        )
        expect("check: well-formed entries", refusal(lambda: check(good)) is None)
        expect("gather: well-formed entries", refusal(lambda: gather(good, "1.2.3", "2026-10-14")) is None)
        want = (
            f"# Changelog\n\n{UNRELEASED}\n\n{UNRELEASED_NOTE}\n\n## [1.2.3] - 2026-10-14\n\n"
            "### Added\n\n- B.\n\n### Fixed\n\n- A fix.\n- Another.\n- B fix,\n  on two lines.\n\n"
        ) + released
        expect("gather: the section it writes", (good / CHANGELOG_REL).read_text(encoding="utf-8") == want)
        expect("gather: entry files deleted, README kept", entry_paths(good) == [] and (good / ENTRIES_REL / README).is_file())
        expect("check: the tree after a gather", refusal(lambda: check(good)) is None)
        expect("gather: nothing to gather", "holds no entry" in (refusal(lambda: gather(good, "1.2.4", "2026-10-15")) or ""))

        first = tree("first", {"a.md": fixed}, f"{UNRELEASED}\n\n{UNRELEASED_NOTE}\n")
        gather(first, "0.0.1", "2026-10-14")
        expect(
            "gather: a changelog with no release yet",
            (first / CHANGELOG_REL).read_text(encoding="utf-8")
            == f"{UNRELEASED}\n\n{UNRELEASED_NOTE}\n\n## [0.0.1] - 2026-10-14\n\n{fixed}",
        )

        for label, file, text, words in (
            ("a bullet with no heading", "a.md", "- A thing.\n", "a.md:1: expected"),
            ("a heading that is not one of the three", "a.md", "### Security\n\n- A thing.\n", "a.md:1: expected"),
            ("prose between bullets", "a.md", f"{fixed}\nProse.\n", "a.md:5: expected"),
            ("a release heading", "a.md", f"## [1.2.3]\n\n{fixed}", "a.md:1: expected"),
            ("a heading twice", "a.md", fixed + fixed, "there twice"),
            ("a heading with no bullet", "a.md", f"### Added\n\n{fixed}", "`### Added` has no bullet"),
            ("an empty file", "a.md", "\n", "the file is empty"),
            ("a name with capitals", "My_Entry.md", fixed, "lower-case"),
            ("a file that is not Markdown", "a.txt", fixed, "lower-case"),
        ):
            root = tree(label.replace(" ", "-"), {"0-good.md": fixed, file: text})
            expect(f"check: refuses {label}", words in (refusal(lambda: check(root)) or ""))
            expect(f"gather: refuses {label}", words in (refusal(lambda: gather(root, "1.2.3", "2026-10-14")) or ""))
            expect(
                f"gather: {label} leaves the tree as it was",
                (root / CHANGELOG_REL).read_text(encoding="utf-8") == log and len(entry_paths(root)) == 2,
            )

        stray = tree("stray", {"a.md": fixed}, log.replace(UNRELEASED_NOTE, f"{UNRELEASED_NOTE}\n\n{fixed.rstrip()}"))
        expect("check: refuses a bullet under Unreleased", "Move each entry" in (refusal(lambda: check(stray)) or ""))
        expect("gather: refuses a bullet under Unreleased", "Move each entry" in (refusal(lambda: gather(stray, "1.2.3", "2026-10-14")) or ""))
        headless = tree("headless", {"a.md": fixed}, released)
        expect("check: refuses a changelog with no Unreleased heading", "found 0" in (refusal(lambda: check(headless)) or ""))
        gone = tree("gone", {})
        (gone / ENTRIES_REL / README).unlink()
        expect("check: refuses a folder with no README", "is missing" in (refusal(lambda: check(gone)) or ""))
        (gone / ENTRIES_REL / ".DS_Store").unlink()
        (gone / ENTRIES_REL).rmdir()
        expect("check: refuses a tree with no changelog.d/", "is missing" in (refusal(lambda: check(gone)) or ""))
        again = tree("again", {"a.md": fixed})
        expect("gather: refuses a version already there", "already has" in (refusal(lambda: gather(again, "1.2.2", "2026-10-14")) or ""))
        expect("gather: refuses a version that is not three numbers", "three dot-separated" in (refusal(lambda: gather(again, "v1.2.3", "2026-10-14")) or ""))

        # The clash this exists to end: two branches off one commit, merged one
        # after the other. The same two entries written into CHANGELOG.md are
        # the control, and must clash, or the clean merge proves nothing.
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env |= {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
        for who in ("AUTHOR", "COMMITTER"):
            env |= {f"GIT_{who}_NAME": "self-test", f"GIT_{who}_EMAIL": "self-test@example.invalid"}

        def merges(name: str, write) -> list[int]:
            root = tree(name, {})

            def git(*args: str, ok: bool = True) -> int:
                return subprocess.run(["git", *args], cwd=root, env=env, capture_output=True, check=ok).returncode

            git("init", "-q", "-b", "main")
            git("add", ".")
            git("commit", "-q", "-m", "base")
            for branch in ("one", "two"):
                git("switch", "-q", "-c", branch, "main")
                write(root, branch)
                git("add", ".")
                git("commit", "-q", "-m", branch)
            git("switch", "-q", "main")
            return [git("merge", "-q", "--no-ff", "--no-edit", b, ok=False) for b in ("one", "two")]

        def as_file(root: Path, branch: str) -> None:
            (root / ENTRIES_REL / f"{branch}.md").write_text(f"### Fixed\n\n- {branch}.\n", encoding="utf-8")

        def as_line(root: Path, branch: str) -> None:
            text = log.replace(UNRELEASED_NOTE, f"{UNRELEASED_NOTE}\n\n### Fixed\n\n- {branch}.")
            (root / CHANGELOG_REL).write_text(text, encoding="utf-8")

        expect("merge: two branches that each add an entry file", merges("files", as_file) == [0, 0])
        expect("merge: both entries are there to gather", [p.name for p in entry_paths(base / "files")] == ["one.md", "two.md"])
        expect("merge: the same two entries in CHANGELOG.md clash", merges("lines", as_line) == [0, 1])

    print(f"self-test: {passed} passed, {len(failed)} failed")
    for label in failed:
        print(f"  FAILED {label}", file=sys.stderr)
    return 1 if failed else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    modes = parser.add_subparsers(dest="mode", required=True)
    for mode in ("check", "gather"):
        sub = modes.add_parser(mode)
        sub.add_argument("--root", type=Path, default=ROOT)
        if mode == "gather":
            sub.add_argument("version")
            sub.add_argument("--date", type=datetime.date.fromisoformat, default=None)
    modes.add_parser("self-test")
    args = parser.parse_args()
    if args.mode == "self-test":
        return self_test()
    try:
        if args.mode == "check":
            check(args.root)
        else:
            gather(args.root, args.version, str(args.date or datetime.date.today()))
    except Refused as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    except (OSError, UnicodeDecodeError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
