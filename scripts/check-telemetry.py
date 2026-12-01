#!/usr/bin/env python3
"""Verify Brightfield's telemetry documentation and live PostHog event arrival.

Subcommands:
    lint    Check that every event name, common property key, and event
            property key in crates/brightfield-shell/src/telemetry/events.rs
            is documented in docs/telemetry.md.
    check   Query Meridian's EU PostHog project via posthog-cli and verify
            that every shipped Brightfield event has arrived.

Exit codes:
    0   All checks passed.
    1   Documentation drift found (lint) or one or more events missing (check).
    2   Could not run (missing files, invalid arguments, or posthog-cli error).
"""

from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Sequence

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_EVENTS_RS = ROOT / "crates/brightfield-shell/src/telemetry/events.rs"
DEFAULT_DOCS_MD = ROOT / "docs/telemetry.md"
DEFAULT_HOST = "https://eu.posthog.com"

RFC3339_RE = re.compile(
    r"^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})?$"
)
INSTALL_ID_RE = re.compile(r"^[A-Za-z0-9_-]{1,128}$")
EVENT_NAME_RE = re.compile(r"^[a-z][a-z0-9_]*$")


def parse_rust_str_slice(source: str, const_name: str) -> list[str]:
    """Extract string literals from `pub const <const_name>: &[&str] = &[...];`."""
    pattern = re.compile(
        rf"pub\s+const\s+{re.escape(const_name)}\s*:\s*&\[&str\]\s*=\s*&\[(.*?)\];",
        re.DOTALL,
    )
    match = pattern.search(source)
    if not match:
        raise ValueError(f"could not find `pub const {const_name}: &[&str]`")
    return re.findall(r'"([^"]+)"', match.group(1))


def load_declared_telemetry(events_rs: Path) -> tuple[list[str], list[str], list[str]]:
    """Read declared events, common property keys, and event property keys."""
    source = events_rs.read_text(encoding="utf-8")
    events = parse_rust_str_slice(source, "ALL_EVENT_NAMES")
    common_keys = parse_rust_str_slice(source, "COMMON_PROPERTY_KEYS")
    event_keys = parse_rust_str_slice(source, "EVENT_PROPERTY_KEYS")
    if not events:
        raise ValueError("ALL_EVENT_NAMES is empty")
    return events, common_keys, event_keys


def find_missing_doc_entries(
    docs_text: str,
    events: Sequence[str],
    common_keys: Sequence[str],
    event_keys: Sequence[str],
) -> tuple[list[str], list[str], list[str]]:
    """Return lists of event names, common keys, and event keys absent from docs."""
    missing_events = [name for name in events if f"`{name}`" not in docs_text]
    missing_common = [key for key in common_keys if f"`{key}`" not in docs_text]
    missing_event_keys = [key for key in event_keys if f"`{key}`" not in docs_text]
    return missing_events, missing_common, missing_event_keys


def build_hogql_query(
    events: Sequence[str],
    since: str | None = None,
    install_id: str | None = None,
) -> str:
    """Build a HogQL query aggregating arrival counts and latest timestamps."""
    if not events:
        raise ValueError("--events names no events")
    for name in events:
        if not EVENT_NAME_RE.match(name):
            raise ValueError(f"invalid event name: {name!r}")
    if since is not None and not RFC3339_RE.match(since):
        raise ValueError(
            f"--since must be an ISO-8601 / RFC 3339 timestamp, got {since!r}"
        )
    if install_id is not None and not INSTALL_ID_RE.match(install_id):
        raise ValueError(
            f"--install-id may contain only letters, digits, '-' and '_', got {install_id!r}"
        )

    quoted_events = ", ".join(f"'{name}'" for name in events)
    predicates = [
        "properties.app = 'brightfield'",
        f"event IN ({quoted_events})",
    ]
    if since is not None:
        predicates.append(f"timestamp >= parseDateTimeBestEffort('{since}')")
    if install_id is not None:
        predicates.append(f"distinct_id = '{install_id}'")

    where_clause = " AND ".join(predicates)
    return (
        "SELECT event, count() AS arrivals, max(timestamp) AS latest "
        f"FROM events WHERE {where_clause} GROUP BY event ORDER BY event"
    )


def parse_query_rows(stdout: str) -> dict[str, tuple[int, str]]:
    """Parse JSONL rows emitted by `posthog-cli exp query run`."""
    arrivals: dict[str, tuple[int, str]] = {}
    for raw_line in stdout.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        row = json.loads(line)
        if isinstance(row, list) and len(row) >= 3:
            event_name = str(row[0])
            count = int(row[1])
            latest = str(row[2])
        elif isinstance(row, dict) and "event" in row:
            event_name = str(row["event"])
            count = int(row.get("arrivals", row.get("count", 0)))
            latest = str(row.get("latest", row.get("max(timestamp)", "")))
        else:
            raise ValueError(f"unexpected row shape from posthog-cli: {row!r}")
        arrivals[event_name] = (count, latest)
    return arrivals


def cmd_lint(events_rs: Path, docs_md: Path) -> int:
    try:
        events, common_keys, event_keys = load_declared_telemetry(events_rs)
        docs_text = docs_md.read_text(encoding="utf-8")
    except (OSError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    missing_events, missing_common, missing_event_keys = find_missing_doc_entries(
        docs_text, events, common_keys, event_keys
    )
    if missing_events or missing_common or missing_event_keys:
        if missing_events:
            print(
                "missing events in docs/telemetry.md: " + ", ".join(missing_events),
                file=sys.stderr,
            )
        if missing_common:
            print(
                "missing common properties in docs/telemetry.md: "
                + ", ".join(missing_common),
                file=sys.stderr,
            )
        if missing_event_keys:
            print(
                "missing event properties in docs/telemetry.md: "
                + ", ".join(missing_event_keys),
                file=sys.stderr,
            )
        return 1

    print(
        f"telemetry docs OK ({len(events)} events, {len(common_keys)} common properties, "
        f"{len(event_keys)} event properties)"
    )
    return 0


def cmd_check(
    events_rs: Path,
    host: str,
    since: str | None,
    install_id: str | None,
    events_override: str | None,
    cli_bin: str = "posthog-cli",
) -> int:
    try:
        declared_events, _, _ = load_declared_telemetry(events_rs)
    except (OSError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    if events_override:
        expected = [item.strip() for item in events_override.split(",") if item.strip()]
    else:
        expected = declared_events

    try:
        query = build_hogql_query(expected, since=since, install_id=install_id)
    except ValueError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    resolved_cli = shutil.which(cli_bin)
    if resolved_cli is None:
        print(
            f"error: {cli_bin} not found on PATH. Install posthog-cli and authenticate "
            "with `posthog-cli login` (or set POSTHOG_CLI_API_KEY and POSTHOG_CLI_PROJECT_ID).",
            file=sys.stderr,
        )
        return 2

    cmd = [resolved_cli, "--host", host, "exp", "query", "run", query]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    except OSError as exc:
        print(f"error: failed to run {cli_bin}: {exc}", file=sys.stderr)
        return 2

    if proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip() or f"exit {proc.returncode}"
        print(f"error: posthog-cli query failed: {detail}", file=sys.stderr)
        return 2

    try:
        arrivals = parse_query_rows(proc.stdout)
    except (json.JSONDecodeError, ValueError) as exc:
        print(f"error: could not parse posthog-cli output: {exc}", file=sys.stderr)
        return 2

    missing: list[str] = []
    width = max(len(name) for name in expected)
    for name in expected:
        entry = arrivals.get(name)
        if entry and entry[0] > 0:
            count, latest = entry
            print(f"ok       {name:<{width}}  count={count:<6}  latest={latest}")
        else:
            missing.append(name)
            print(f"missing  {name:<{width}}  count=0       latest=-")

    if missing:
        print(
            f"\n{len(missing)} of {len(expected)} Brightfield events missing in PostHog: "
            + ", ".join(missing),
            file=sys.stderr,
        )
        return 1

    print(f"\nAll {len(expected)} Brightfield events verified in PostHog.")
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Lint Brightfield telemetry docs and verify live PostHog arrival."
    )
    sub = parser.add_subparsers(dest="command", required=True)

    lint_parser = sub.add_parser(
        "lint", help="Check docs/telemetry.md against telemetry/events.rs"
    )
    lint_parser.add_argument("--events-rs", type=Path, default=DEFAULT_EVENTS_RS)
    lint_parser.add_argument("--docs", type=Path, default=DEFAULT_DOCS_MD)

    check_parser = sub.add_parser(
        "check", help="Query EU PostHog via posthog-cli for all shipped events"
    )
    check_parser.add_argument("--events-rs", type=Path, default=DEFAULT_EVENTS_RS)
    check_parser.add_argument("--host", default=DEFAULT_HOST)
    check_parser.add_argument(
        "--since",
        help="Only count events at or after this RFC 3339 timestamp (UTC)",
    )
    check_parser.add_argument(
        "--install-id",
        help="Filter to a single Brightfield telemetry_install_id (distinct_id)",
    )
    check_parser.add_argument(
        "--events",
        help="Comma-separated subset of event names to verify (defaults to all shipped events)",
    )

    args = parser.parse_args(argv)
    if args.command == "lint":
        return cmd_lint(args.events_rs, args.docs)
    if args.command == "check":
        return cmd_check(
            events_rs=args.events_rs,
            host=args.host,
            since=args.since,
            install_id=args.install_id,
            events_override=args.events,
        )
    return 2


if __name__ == "__main__":
    sys.exit(main())
