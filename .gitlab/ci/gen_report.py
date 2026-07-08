#!/usr/bin/env python3
"""Aggregate WireGate CI artifacts into a single human-readable report package.

Consumes the artifacts collected by the ``report:aggregate`` job (per-suite
``test-results/**/api-tests-*.json`` reports, benchmark summaries under
``test-results/benchmarks/`` and the traffic-weir coverage output) and emits:

  * ``<out>/SUMMARY.md``   — Markdown index of every suite / benchmark / coverage
  * ``<out>/index.html``   — the same, browsable straight from the artifact zip
  * ``<out>/junit.xml``    — combined JUnit XML (wired to artifacts:reports:junit)

Design goals mirror the rest of the harness: no third-party deps (stdlib only)
and defensive parsing — a missing or malformed artifact is summarised as such,
never a hard failure, so the report is always produced even when suites fail.
"""

from __future__ import annotations

import glob
import html
import json
import os
import sys
from datetime import datetime, timezone
from xml.sax.saxutils import quoteattr


def _now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _safe_int(value, default: int = 0) -> int:
    try:
        return int(value)
    except (TypeError, ValueError):
        return default


def _rel(path: str, root: str) -> str:
    try:
        return os.path.relpath(path, root)
    except ValueError:
        return path


# ── suite (api-tests-*.json) parsing ────────────────────────────────────────
def _group_for(rel_path: str) -> str:
    """Derive a human group label from a report's path under test-results/."""
    parts = rel_path.replace("\\", "/").split("/")
    # test-results/<group>/api-tests-*.json  → <group>; top-level → "unit"
    if len(parts) >= 2 and parts[0] == "test-results" and not parts[1].startswith("api-tests-"):
        return parts[1]
    return "unit"


def load_suites(results_dir: str):
    """Return (suites, totals) parsed from every api-tests-*.json under results_dir."""
    suites = []
    totals = {"total": 0, "passed": 0, "failed": 0, "skipped": 0, "duration": 0}
    pattern = os.path.join(results_dir, "**", "api-tests-*.json")
    for path in sorted(glob.glob(pattern, recursive=True)):
        rel = _rel(path, os.path.dirname(results_dir) or ".")
        entry = {
            "path": rel,
            "group": _group_for(_rel(path, os.path.dirname(results_dir) or ".")),
            "suite": os.path.basename(path)[len("api-tests-"):-len(".json")],
            "passed": 0,
            "failed": 0,
            "skipped": 0,
            "total": 0,
            "duration": 0,
            "timestamp": "",
            "tests": [],
            "parse_error": "",
        }
        try:
            with open(path, "r", encoding="utf-8", errors="replace") as fh:
                data = json.load(fh)
            entry["suite"] = str(data.get("suite", entry["suite"]))
            entry["passed"] = _safe_int(data.get("passed"))
            entry["failed"] = _safe_int(data.get("failed"))
            entry["skipped"] = _safe_int(data.get("skipped"))
            entry["total"] = _safe_int(
                data.get("total_tests"),
                entry["passed"] + entry["failed"] + entry["skipped"],
            )
            entry["duration"] = _safe_int(data.get("duration_seconds"))
            entry["timestamp"] = str(data.get("timestamp", ""))
            tests = data.get("tests")
            if isinstance(tests, list):
                for t in tests:
                    if not isinstance(t, dict):
                        continue
                    entry["tests"].append({
                        "name": str(t.get("name", "")),
                        "status": str(t.get("status", "")).lower(),
                        "message": str(t.get("message", "")),
                    })
        except Exception as exc:  # noqa: BLE001 — never fail the report
            entry["parse_error"] = f"{type(exc).__name__}: {exc}"
            entry["failed"] = entry["failed"] or 0

        suites.append(entry)
        totals["total"] += entry["total"]
        totals["passed"] += entry["passed"]
        totals["failed"] += entry["failed"]
        totals["skipped"] += entry["skipped"]
        totals["duration"] += entry["duration"]
    return suites, totals


# ── benchmark summary parsing ───────────────────────────────────────────────
def load_benchmarks(results_dir: str):
    rows = []
    pattern = os.path.join(results_dir, "benchmarks", "**", "summary-*.json")
    for path in sorted(glob.glob(pattern, recursive=True)):
        rel = _rel(path, os.path.dirname(results_dir) or ".")
        row = {"path": rel, "mode": "", "summary_ts": "", "benchmarks": [], "parse_error": ""}
        try:
            with open(path, "r", encoding="utf-8", errors="replace") as fh:
                data = json.load(fh)
            row["mode"] = str(data.get("mode", ""))
            row["summary_ts"] = str(data.get("summary_ts", ""))
            benches = data.get("benchmarks")
            if isinstance(benches, list):
                row["benchmarks"] = benches
        except Exception as exc:  # noqa: BLE001
            row["parse_error"] = f"{type(exc).__name__}: {exc}"
        rows.append(row)
    return rows


# ── coverage detection ──────────────────────────────────────────────────────
def load_coverage(coverage_dir: str):
    info = {"present": False, "total": "", "html": "", "cobertura": "", "lcov": "", "summary": ""}
    if not coverage_dir or not os.path.isdir(coverage_dir):
        return info
    info["present"] = True
    html_index = os.path.join(coverage_dir, "html", "index.html")
    if os.path.isfile(html_index):
        info["html"] = html_index
    for name in ("cobertura.xml", "lcov.info", "summary.txt"):
        p = os.path.join(coverage_dir, name)
        if os.path.isfile(p):
            info[name.split(".")[0] if name != "summary.txt" else "summary"] = p
    # Parse the TOTAL line out of the llvm-cov --summary-only text.
    if info["summary"]:
        try:
            with open(info["summary"], "r", encoding="utf-8", errors="replace") as fh:
                for line in fh:
                    if line.strip().upper().startswith("TOTAL"):
                        pcts = [tok for tok in line.split() if tok.endswith("%")]
                        if pcts:
                            info["total"] = pcts[-1]
        except Exception:  # noqa: BLE001
            pass
    return info


# ── JUnit XML emission ──────────────────────────────────────────────────────
def write_junit(suites, out_path: str):
    total = sum(len(s["tests"]) or (s["passed"] + s["failed"] + s["skipped"]) for s in suites)
    failures = sum(s["failed"] for s in suites)
    skipped = sum(s["skipped"] for s in suites)
    duration = sum(s["duration"] for s in suites)

    lines = ['<?xml version="1.0" encoding="UTF-8"?>']
    lines.append(
        f'<testsuites name="WireGate CI" tests="{total}" failures="{failures}" '
        f'skipped="{skipped}" time="{duration}">'
    )
    for s in suites:
        classname = f"{s['group']}.{s['suite']}"
        s_total = len(s["tests"]) or (s["passed"] + s["failed"] + s["skipped"])
        lines.append(
            f'  <testsuite name={quoteattr(classname)} tests="{s_total}" '
            f'failures="{s["failed"]}" skipped="{s["skipped"]}" time="{s["duration"]}">'
        )
        if s["parse_error"]:
            lines.append(
                f'    <testcase name="artifact-parse" classname={quoteattr(classname)}>'
            )
            lines.append(
                f'      <error message={quoteattr(s["parse_error"])}></error>'
            )
            lines.append("    </testcase>")
        for t in s["tests"]:
            name = t["name"] or "unnamed"
            case = f'    <testcase name={quoteattr(name)} classname={quoteattr(classname)}>'
            status = t["status"]
            if status == "fail":
                lines.append(case)
                lines.append(f'      <failure message={quoteattr(t["message"])}></failure>')
                lines.append("    </testcase>")
            elif status == "skip":
                lines.append(case)
                lines.append(f'      <skipped message={quoteattr(t["message"])}></skipped>')
                lines.append("    </testcase>")
            else:
                lines.append(
                    f'    <testcase name={quoteattr(name)} classname={quoteattr(classname)}></testcase>'
                )
        lines.append("  </testsuite>")
    lines.append("</testsuites>")
    with open(out_path, "w", encoding="utf-8") as fh:
        fh.write("\n".join(lines) + "\n")


# ── Markdown + HTML emission ────────────────────────────────────────────────
def _verdict(failed: int) -> str:
    return "FAIL" if failed else "PASS"


def _meta():
    keys = [
        ("Project", "CI_PROJECT_PATH"),
        ("Pipeline", "CI_PIPELINE_URL"),
        ("Pipeline ID", "CI_PIPELINE_ID"),
        ("Commit", "CI_COMMIT_SHORT_SHA"),
        ("Ref", "CI_COMMIT_REF_NAME"),
        ("Triggered by", "GITLAB_USER_LOGIN"),
    ]
    return [(label, os.environ[env]) for label, env in keys if os.environ.get(env)]


def write_markdown(suites, totals, benchmarks, coverage, out_path: str):
    L = []
    L.append("# WireGate CI Report")
    L.append("")
    L.append(f"Generated: `{_now()}`")
    L.append("")
    for label, value in _meta():
        L.append(f"- **{label}:** {value}")
    L.append("")
    L.append("## Overall")
    L.append("")
    L.append(f"- **Verdict:** {_verdict(totals['failed'])}")
    L.append(f"- **Total:** {totals['total']}")
    L.append(f"- **Passed:** {totals['passed']}")
    L.append(f"- **Failed:** {totals['failed']}")
    L.append(f"- **Skipped:** {totals['skipped']}")
    L.append(f"- **Duration (sum):** {totals['duration']}s")
    if coverage["present"]:
        cov = coverage["total"] or "n/a"
        L.append(f"- **traffic-weir coverage:** {cov}")
    L.append("")

    L.append("## Test suites")
    L.append("")
    if suites:
        L.append("| Group | Suite | Result | Passed | Failed | Skipped | Duration | Report |")
        L.append("|-------|-------|--------|--------|--------|---------|----------|--------|")
        for s in sorted(suites, key=lambda x: (x["group"], x["suite"])):
            result = "parse-error" if s["parse_error"] else _verdict(s["failed"])
            L.append(
                f"| {s['group']} | {s['suite']} | {result} | {s['passed']} | "
                f"{s['failed']} | {s['skipped']} | {s['duration']}s | "
                f"`{s['path']}` |"
            )
    else:
        L.append("_No suite reports (api-tests-*.json) were found in the collected artifacts._")
    L.append("")

    # Individual failures, for a quick triage index.
    fails = [
        (s["group"], s["suite"], t["name"], t["message"])
        for s in suites
        for t in s["tests"]
        if t["status"] == "fail"
    ]
    if fails:
        L.append("### Failures")
        L.append("")
        for group, suite, name, msg in fails:
            msg_one = " ".join(msg.split())
            L.append(f"- **{group}/{suite}** — {name}: {msg_one}")
        L.append("")

    L.append("## Benchmarks")
    L.append("")
    if benchmarks:
        for row in benchmarks:
            title = f"mode=`{row['mode'] or '?'}`" + (f" @ {row['summary_ts']}" if row["summary_ts"] else "")
            L.append(f"### Benchmark summary ({title})")
            L.append("")
            L.append(f"- Source: `{row['path']}`")
            if row["parse_error"]:
                L.append(f"- Parse error: {row['parse_error']}")
            for bench in row["benchmarks"]:
                if isinstance(bench, dict):
                    name = bench.get("benchmark") or bench.get("name") or "benchmark"
                    metrics = {
                        k: v for k, v in bench.items()
                        if k not in ("benchmark", "name") and not isinstance(v, (dict, list))
                    }
                    metric_str = ", ".join(f"{k}={v}" for k, v in metrics.items())
                    L.append(f"  - **{name}**: {metric_str}")
            L.append("")
    else:
        L.append("_No benchmark summaries were found in the collected artifacts._")
    L.append("")

    L.append("## Coverage")
    L.append("")
    if coverage["present"]:
        L.append(f"- traffic-weir total: {coverage['total'] or 'n/a'}")
        if coverage["html"]:
            L.append("- HTML report: `coverage/traffic-weir/index.html`")
        if coverage["cobertura"]:
            L.append("- Cobertura: `coverage/cobertura.xml`")
        if coverage["lcov"]:
            L.append("- LCOV: `coverage/lcov.info`")
    else:
        L.append("_No coverage artifacts were found in the collected artifacts._")
    L.append("")

    with open(out_path, "w", encoding="utf-8") as fh:
        fh.write("\n".join(L) + "\n")


def write_html(suites, totals, benchmarks, coverage, out_path: str):
    def esc(v):
        return html.escape(str(v))

    rows = []
    for s in sorted(suites, key=lambda x: (x["group"], x["suite"])):
        result = "parse-error" if s["parse_error"] else _verdict(s["failed"])
        cls = "fail" if (s["failed"] or s["parse_error"]) else "pass"
        rows.append(
            f'<tr class="{cls}"><td>{esc(s["group"])}</td><td>{esc(s["suite"])}</td>'
            f'<td>{esc(result)}</td><td>{s["passed"]}</td><td>{s["failed"]}</td>'
            f'<td>{s["skipped"]}</td><td>{s["duration"]}s</td>'
            f'<td><code>{esc(s["path"])}</code></td></tr>'
        )
    suite_rows = "\n".join(rows) or '<tr><td colspan="8">No suite reports found.</td></tr>'

    bench_html = []
    for row in benchmarks:
        bench_html.append(f'<h3>mode={esc(row["mode"] or "?")} <small>{esc(row["summary_ts"])}</small></h3>')
        bench_html.append(f'<p>Source: <code>{esc(row["path"])}</code></p><ul>')
        for bench in row["benchmarks"]:
            if isinstance(bench, dict):
                name = bench.get("benchmark") or bench.get("name") or "benchmark"
                metrics = {
                    k: v for k, v in bench.items()
                    if k not in ("benchmark", "name") and not isinstance(v, (dict, list))
                }
                metric_str = ", ".join(f"{esc(k)}={esc(v)}" for k, v in metrics.items())
                bench_html.append(f"<li><b>{esc(name)}</b>: {metric_str}</li>")
        bench_html.append("</ul>")
    bench_section = "\n".join(bench_html) or "<p>No benchmark summaries found.</p>"

    cov_section = "<p>No coverage artifacts found.</p>"
    if coverage["present"]:
        parts = [f"<p>traffic-weir total: <b>{esc(coverage['total'] or 'n/a')}</b></p><ul>"]
        if coverage["html"]:
            parts.append('<li><a href="coverage/traffic-weir/index.html">HTML coverage report</a></li>')
        if coverage["cobertura"]:
            parts.append('<li><a href="coverage/cobertura.xml">Cobertura XML</a></li>')
        if coverage["lcov"]:
            parts.append('<li><a href="coverage/lcov.info">LCOV</a></li>')
        parts.append("</ul>")
        cov_section = "\n".join(parts)

    meta_rows = "\n".join(
        f"<tr><th>{esc(label)}</th><td>{esc(value)}</td></tr>" for label, value in _meta()
    )
    verdict = _verdict(totals["failed"])
    verdict_cls = "fail" if totals["failed"] else "pass"

    doc = f"""<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>WireGate CI Report</title>
<style>
  body {{ font-family: system-ui, -apple-system, Segoe UI, Roboto, sans-serif; margin: 2rem; color: #1b1b1b; }}
  h1 {{ margin-bottom: 0.25rem; }}
  .muted {{ color: #666; }}
  .badge {{ display: inline-block; padding: .2rem .6rem; border-radius: .4rem; font-weight: 600; color: #fff; }}
  .badge.pass {{ background: #1a7f37; }}
  .badge.fail {{ background: #cf222e; }}
  table {{ border-collapse: collapse; width: 100%; margin: 1rem 0; }}
  th, td {{ border: 1px solid #d0d7de; padding: .4rem .6rem; text-align: left; font-size: .92rem; }}
  th {{ background: #f6f8fa; }}
  tr.fail td {{ background: #ffebe9; }}
  tr.pass td:first-child {{ border-left: 3px solid #1a7f37; }}
  .cards {{ display: flex; gap: 1rem; flex-wrap: wrap; margin: 1rem 0; }}
  .card {{ border: 1px solid #d0d7de; border-radius: .5rem; padding: .8rem 1.2rem; min-width: 8rem; }}
  .card .n {{ font-size: 1.6rem; font-weight: 700; }}
  code {{ background: #f6f8fa; padding: 0 .25rem; border-radius: .25rem; }}
</style>
</head>
<body>
<h1>WireGate CI Report</h1>
<p class="muted">Generated {esc(_now())}</p>
<p>Verdict: <span class="badge {verdict_cls}">{verdict}</span></p>
<table style="width:auto">{meta_rows}</table>
<div class="cards">
  <div class="card"><div class="n">{totals['total']}</div>total</div>
  <div class="card"><div class="n" style="color:#1a7f37">{totals['passed']}</div>passed</div>
  <div class="card"><div class="n" style="color:#cf222e">{totals['failed']}</div>failed</div>
  <div class="card"><div class="n" style="color:#9a6700">{totals['skipped']}</div>skipped</div>
  <div class="card"><div class="n">{esc(coverage['total'] or 'n/a')}</div>tw coverage</div>
</div>
<h2>Test suites</h2>
<table>
<thead><tr><th>Group</th><th>Suite</th><th>Result</th><th>Passed</th><th>Failed</th><th>Skipped</th><th>Duration</th><th>Report</th></tr></thead>
<tbody>
{suite_rows}
</tbody>
</table>
<h2>Benchmarks</h2>
{bench_section}
<h2>Coverage</h2>
{cov_section}
<hr>
<p class="muted">Raw per-suite JSON, logs and coverage live under <code>artifacts/</code> in this package.</p>
</body>
</html>
"""
    with open(out_path, "w", encoding="utf-8") as fh:
        fh.write(doc)


def main(argv):
    import argparse

    parser = argparse.ArgumentParser(description="Aggregate WireGate CI artifacts.")
    parser.add_argument("--results-dir", default="test-results",
                        help="root dir holding api-tests-*.json / benchmarks/")
    parser.add_argument("--coverage-dir", default="",
                        help="traffic-weir coverage_reports dir (optional)")
    parser.add_argument("--out", default="report", help="output report dir")
    args = parser.parse_args(argv)

    os.makedirs(args.out, exist_ok=True)

    suites, totals = load_suites(args.results_dir) if os.path.isdir(args.results_dir) else ([], {"total": 0, "passed": 0, "failed": 0, "skipped": 0, "duration": 0})
    benchmarks = load_benchmarks(args.results_dir) if os.path.isdir(args.results_dir) else []
    coverage = load_coverage(args.coverage_dir)

    write_junit(suites, os.path.join(args.out, "junit.xml"))
    write_markdown(suites, totals, benchmarks, coverage, os.path.join(args.out, "SUMMARY.md"))
    write_html(suites, totals, benchmarks, coverage, os.path.join(args.out, "index.html"))

    # Machine-readable rollup + a coverage line the CI job regex can scrape.
    rollup = {
        "generated_at": _now(),
        "totals": totals,
        "suite_count": len(suites),
        "benchmark_files": len(benchmarks),
        "coverage_total": coverage["total"],
        "verdict": _verdict(totals["failed"]),
    }
    with open(os.path.join(args.out, "rollup.json"), "w", encoding="utf-8") as fh:
        json.dump(rollup, fh, indent=2)

    print(f"Suites: {len(suites)}  Total: {totals['total']}  "
          f"Passed: {totals['passed']}  Failed: {totals['failed']}  "
          f"Skipped: {totals['skipped']}")
    if coverage["total"]:
        print(f"Total coverage: {coverage['total']}")
    print(f"Report written to {args.out}/ (index.html, SUMMARY.md, junit.xml, rollup.json)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
