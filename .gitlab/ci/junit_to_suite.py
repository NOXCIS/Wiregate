#!/usr/bin/env python3
"""Convert a JUnit XML file into a WireGate suite-JSON report.

The report:aggregate job expects each test suite to drop an
``api-tests-<suite>.json`` file (the schema produced by ``generate_json_report``
in ``scripts/test_helpers.sh``).  pytest emits JUnit XML instead, so this tiny
stdlib-only shim rewrites a JUnit file into the harness schema so the Python
unit suite shows up in SUMMARY.md / index.html / the combined junit alongside
every other suite.

Usage:
    junit_to_suite.py <junit.xml> <out.json> [suite_name]
"""

from __future__ import annotations

import json
import sys
from datetime import datetime, timezone
from xml.etree import ElementTree as ET


def _now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def convert(junit_path: str, suite_name: str) -> dict:
    tests: list[dict] = []
    passed = failed = skipped = 0
    duration = 0.0

    try:
        root = ET.parse(junit_path).getroot()
    except Exception as exc:  # noqa: BLE001 — never hard-fail the report
        return {
            "timestamp": _now(),
            "suite": suite_name,
            "total_tests": 0,
            "passed": 0,
            "failed": 1,
            "skipped": 0,
            "duration_seconds": 0,
            "tests": [{
                "name": "junit-parse",
                "status": "fail",
                "message": f"{type(exc).__name__}: {exc}",
            }],
        }

    # <testsuites> may wrap one or more <testsuite>; handle both shapes.
    suites = root.iter("testsuite")
    for ts in suites:
        try:
            duration += float(ts.get("time", "0") or 0)
        except ValueError:
            pass
        for case in ts.iter("testcase"):
            classname = case.get("classname", "")
            name = case.get("name", "test")
            full = f"{classname}::{name}" if classname else name
            failure = case.find("failure")
            error = case.find("error")
            skip = case.find("skipped")
            if failure is not None or error is not None:
                node = failure if failure is not None else error
                failed += 1
                tests.append({
                    "name": full,
                    "status": "fail",
                    "message": (node.get("message") or (node.text or "")).strip()[:500],
                })
            elif skip is not None:
                skipped += 1
                tests.append({
                    "name": full,
                    "status": "skip",
                    "message": (skip.get("message") or "").strip()[:500],
                })
            else:
                passed += 1
                tests.append({"name": full, "status": "pass", "message": ""})

    return {
        "timestamp": _now(),
        "suite": suite_name,
        "total_tests": len(tests),
        "passed": passed,
        "failed": failed,
        "skipped": skipped,
        "duration_seconds": int(round(duration)),
        "tests": tests,
    }


def main(argv: list[str]) -> int:
    if len(argv) < 2:
        print("usage: junit_to_suite.py <junit.xml> <out.json> [suite_name]", file=sys.stderr)
        return 2
    junit_path = argv[0]
    out_path = argv[1]
    suite_name = argv[2] if len(argv) > 2 else "python"
    data = convert(junit_path, suite_name)
    with open(out_path, "w", encoding="utf-8") as fh:
        json.dump(data, fh, indent=2)
    print(f"Wrote {out_path}: total={data['total_tests']} "
          f"passed={data['passed']} failed={data['failed']} skipped={data['skipped']}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
