#!/usr/bin/env python3
"""Unit tests for scripts/check-telemetry.py."""

from __future__ import annotations

import importlib.util
import io
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True

SCRIPT_PATH = Path(__file__).resolve().parent / "check-telemetry.py"
SPEC = importlib.util.spec_from_file_location("check_telemetry", SCRIPT_PATH)
assert SPEC and SPEC.loader
check_telemetry = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check_telemetry)


class CheckTelemetryTests(unittest.TestCase):
    def test_lint_passes_on_repository_files(self) -> None:
        buf = io.StringIO()
        with redirect_stdout(buf):
            code = check_telemetry.cmd_lint(
                check_telemetry.DEFAULT_EVENTS_RS,
                check_telemetry.DEFAULT_DOCS_MD,
            )
        self.assertEqual(code, 0)
        self.assertIn("12 events", buf.getvalue())

    def test_lint_reports_missing_event_and_property(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            docs = Path(tmp) / "telemetry.md"
            docs.write_text("Only `app_launched` and `app` are listed.\n", encoding="utf-8")
            err = io.StringIO()
            with redirect_stderr(err):
                code = check_telemetry.cmd_lint(
                    check_telemetry.DEFAULT_EVENTS_RS,
                    docs,
                )
            self.assertEqual(code, 1)
            self.assertIn("missing events in docs/telemetry.md", err.getvalue())
            self.assertIn("missing common properties in docs/telemetry.md", err.getvalue())
            self.assertIn("missing event properties in docs/telemetry.md", err.getvalue())

    def test_build_hogql_query_includes_filters_and_rejects_bad_inputs(self) -> None:
        query = check_telemetry.build_hogql_query(
            ["app_launched", "chart_made"],
            since="2026-12-01T00:00:00Z",
            install_id="550e8400-e29b-41d4-a716-446655440000",
        )
        self.assertIn("properties.app = 'brightfield'", query)
        self.assertIn("event IN ('app_launched', 'chart_made')", query)
        self.assertIn("parseDateTimeBestEffort('2026-12-01T00:00:00Z')", query)
        self.assertIn("distinct_id = '550e8400-e29b-41d4-a716-446655440000'", query)

        with self.assertRaises(ValueError):
            check_telemetry.build_hogql_query(["app_launched"], since="not-a-timestamp")
        with self.assertRaises(ValueError):
            check_telemetry.build_hogql_query(["app_launched"], install_id="bad' OR 1=1")
        with self.assertRaises(ValueError):
            check_telemetry.build_hogql_query(["Bad-Event"])
        with self.assertRaises(ValueError):
            check_telemetry.build_hogql_query([])

    def test_check_returns_2_when_events_flag_is_empty(self) -> None:
        err = io.StringIO()
        with redirect_stderr(err):
            code = check_telemetry.cmd_check(
                events_rs=check_telemetry.DEFAULT_EVENTS_RS,
                host=check_telemetry.DEFAULT_HOST,
                since=None,
                install_id=None,
                events_override=" , ",
            )
        self.assertEqual(code, 2)
        self.assertIn("names no events", err.getvalue())

    def test_parse_query_rows_supports_array_and_object_jsonl(self) -> None:
        raw = (
            '["app_launched", 3, "2026-12-01T10:00:00Z"]\n'
            '{"event": "chart_made", "arrivals": 2, "latest": "2026-12-01T10:05:00Z"}\n'
        )
        parsed = check_telemetry.parse_query_rows(raw)
        self.assertEqual(
            parsed,
            {
                "app_launched": (3, "2026-12-01T10:00:00Z"),
                "chart_made": (2, "2026-12-01T10:05:00Z"),
            },
        )

    def test_check_returns_0_when_all_events_arrive_and_1_when_any_missing(self) -> None:
        ok_proc = subprocess.CompletedProcess(
            args=["posthog-cli"],
            returncode=0,
            stdout=(
                '["app_launched", 1, "2026-12-01T10:00:00Z"]\n'
                '["chart_exported", 2, "2026-12-01T10:01:00Z"]\n'
            ),
            stderr="",
        )
        with (
            mock.patch.object(check_telemetry.shutil, "which", return_value="/usr/bin/posthog-cli"),
            mock.patch.object(check_telemetry.subprocess, "run", return_value=ok_proc),
        ):
            out = io.StringIO()
            with redirect_stdout(out):
                code = check_telemetry.cmd_check(
                    events_rs=check_telemetry.DEFAULT_EVENTS_RS,
                    host=check_telemetry.DEFAULT_HOST,
                    since=None,
                    install_id=None,
                    events_override="app_launched,chart_exported",
                )
            self.assertEqual(code, 0)
            self.assertIn("All 2 Brightfield events verified", out.getvalue())

        missing_proc = subprocess.CompletedProcess(
            args=["posthog-cli"],
            returncode=0,
            stdout='["app_launched", 1, "2026-12-01T10:00:00Z"]\n',
            stderr="",
        )
        with (
            mock.patch.object(check_telemetry.shutil, "which", return_value="/usr/bin/posthog-cli"),
            mock.patch.object(check_telemetry.subprocess, "run", return_value=missing_proc),
        ):
            out = io.StringIO()
            err = io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                code = check_telemetry.cmd_check(
                    events_rs=check_telemetry.DEFAULT_EVENTS_RS,
                    host=check_telemetry.DEFAULT_HOST,
                    since=None,
                    install_id=None,
                    events_override="app_launched,chart_exported",
                )
            self.assertEqual(code, 1)
            self.assertIn("chart_exported", err.getvalue())

    def test_check_returns_2_when_posthog_cli_missing_or_fails(self) -> None:
        with mock.patch.object(check_telemetry.shutil, "which", return_value=None):
            err = io.StringIO()
            with redirect_stderr(err):
                code = check_telemetry.cmd_check(
                    events_rs=check_telemetry.DEFAULT_EVENTS_RS,
                    host=check_telemetry.DEFAULT_HOST,
                    since=None,
                    install_id=None,
                    events_override="app_launched",
                )
            self.assertEqual(code, 2)
            self.assertIn("not found on PATH", err.getvalue())

        fail_proc = subprocess.CompletedProcess(
            args=["posthog-cli"],
            returncode=1,
            stdout="",
            stderr="unauthenticated",
        )
        with (
            mock.patch.object(check_telemetry.shutil, "which", return_value="/usr/bin/posthog-cli"),
            mock.patch.object(check_telemetry.subprocess, "run", return_value=fail_proc),
        ):
            err = io.StringIO()
            with redirect_stderr(err):
                code = check_telemetry.cmd_check(
                    events_rs=check_telemetry.DEFAULT_EVENTS_RS,
                    host=check_telemetry.DEFAULT_HOST,
                    since=None,
                    install_id=None,
                    events_override="app_launched",
                )
            self.assertEqual(code, 2)
            self.assertIn("unauthenticated", err.getvalue())


if __name__ == "__main__":
    unittest.main()
