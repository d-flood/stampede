#!/usr/bin/env python3
"""Summarize flaky and failed tests from cargo-nextest JUnit XML and Playwright JSON."""
import argparse
import json
import os
from pathlib import Path
import sys
import xml.etree.ElementTree as ET


def parse_nextest_junit(path):
    flaky = []
    failed = []
    tree = ET.parse(path)
    for case in tree.iter("testcase"):
        suite = case.attrib.get("classname", "")
        name = case.attrib.get("name", "")
        full = f"{suite}::{name}" if suite else name
        duration = case.attrib.get("time", "")
        flaky_nodes = list(case.findall("flakyFailure")) + list(case.findall("flakyError"))
        fail_nodes = list(case.findall("failure")) + list(case.findall("error"))
        if flaky_nodes:
            flaky.append((full, len(flaky_nodes) + 1, duration))
        elif fail_nodes:
            reruns = len(case.findall("rerunFailure")) + len(case.findall("rerunError"))
            failed.append((full, len(fail_nodes) + reruns, duration))
    return flaky, failed


def walk_playwright_suites(suites, prefix=()):
    for suite in suites or []:
        title = suite.get("title") or ""
        next_prefix = (*prefix, title) if title else prefix
        for spec in suite.get("specs") or []:
            spec_title = spec.get("title") or ""
            file_name = spec.get("file") or ""
            line = spec.get("line")
            location = f"{file_name}:{line}" if file_name and line else file_name
            for test in spec.get("tests") or []:
                project = test.get("projectName") or ""
                results = test.get("results") or []
                status = test.get("status") or ""
                passed_eventually = any(r.get("status") == "passed" for r in results)
                is_flaky = status == "flaky" or (len(results) > 1 and passed_eventually)
                is_failed = status == "unexpected" or (results and not passed_eventually and status not in ("skipped", "expected"))
                label_parts = [p for p in (*next_prefix, spec_title) if p and p != file_name]
                name = " › ".join(label_parts) or spec_title
                if project:
                    name = f"[{project}] {name}"
                if location:
                    name = f"{location} — {name}"
                total_ms = sum(int(r.get("duration") or 0) for r in results)
                yield name, len(results), f"{total_ms / 1000:.1f}s", is_flaky, is_failed
        yield from walk_playwright_suites(suite.get("suites"), next_prefix)


def parse_playwright_json(path):
    data = json.loads(Path(path).read_text())
    flaky = []
    failed = []
    for name, attempts, duration, is_flaky, is_failed in walk_playwright_suites(data.get("suites")):
        if is_flaky:
            flaky.append((name, attempts, duration))
        elif is_failed:
            failed.append((name, attempts, duration))
    return flaky, failed


def format_markdown(label, flaky, failed):
    if not flaky and not failed:
        return ""
    lines = [f"### Test stability — {label}", ""]
    if flaky:
        lines.append(f"**Flaky tests (passed on retry): {len(flaky)}**")
        lines.append("")
        lines.append("| Test | Attempts | Duration |")
        lines.append("| --- | ---: | ---: |")
        for name, attempts, duration in flaky:
            safe = name.replace("|", "\\|")
            lines.append(f"| `{safe}` | {attempts} | {duration} |")
        lines.append("")
    if failed:
        lines.append(f"**Failed tests: {len(failed)}**")
        lines.append("")
        lines.append("| Test | Attempts | Duration |")
        lines.append("| --- | ---: | ---: |")
        for name, attempts, duration in failed:
            safe = name.replace("|", "\\|")
            lines.append(f"| `{safe}` | {attempts} | {duration} |")
        lines.append("")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description="Report flaky and failed tests to stdout and GITHUB_STEP_SUMMARY.")
    parser.add_argument("--label", required=True)
    parser.add_argument("--nextest-junit", action="append", default=[], type=Path)
    parser.add_argument("--playwright-json", action="append", default=[], type=Path)
    args = parser.parse_args()

    flaky = []
    failed = []
    for path in args.nextest_junit:
        if path.is_file():
            f_flaky, f_failed = parse_nextest_junit(path)
            flaky.extend(f_flaky)
            failed.extend(f_failed)
    for path in args.playwright_json:
        if path.is_file():
            f_flaky, f_failed = parse_playwright_json(path)
            flaky.extend(f_flaky)
            failed.extend(f_failed)

    for name, attempts, duration in flaky:
        print(f"::error::Flaky test ({args.label}, passed on attempt {attempts}): {name}")

    markdown = format_markdown(args.label, flaky, failed)
    if markdown:
        print(markdown)
        summary = os.environ.get("GITHUB_STEP_SUMMARY")
        if summary:
            with Path(summary).open("a", encoding="utf-8") as handle:
                handle.write(markdown)
    return 0


if __name__ == "__main__":
    sys.exit(main())
