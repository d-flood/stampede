import json
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import ci_nextest
import ci_summary


class CiNextestTest(unittest.TestCase):
    def test_skip_files_ignore_comments_and_build_filter_expression(self):
        with tempfile.TemporaryDirectory() as scratch:
            skip = Path(scratch) / "skip.txt"
            skip.write_text("# header\ncloud:: # no cloud on windows\n\ninstall::foo # comment\n")
            entries = ci_nextest.load_skips([skip])
            self.assertEqual(entries, ["cloud::", "install::foo"])
            self.assertEqual(
                ci_nextest.filter_expression(entries),
                "not (test(~cloud::) | test(~install::foo))",
            )
            self.assertIsNone(ci_nextest.filter_expression([]))


class CiSummaryTest(unittest.TestCase):
    def test_nextest_junit_distinguishes_flaky_and_failed(self):
        with tempfile.TemporaryDirectory() as scratch:
            junit = Path(scratch) / "junit.xml"
            junit.write_text(
                """<?xml version="1.0" encoding="UTF-8"?>
<testsuites>
  <testsuite name="stampede::integration">
    <testcase classname="stampede::integration" name="ok_test" time="0.5"/>
    <testcase classname="stampede::integration" name="flaky_test" time="1.2">
      <failure type="flaky failure"/>
      <flakyFailure type="test failure">first try failed</flakyFailure>
    </testcase>
    <testcase classname="stampede::integration" name="broken_test" time="2.0">
      <failure type="test failure">first try</failure>
      <rerunFailure type="test failure">second try</rerunFailure>
    </testcase>
  </testsuite>
</testsuites>
"""
            )
            flaky, failed = ci_summary.parse_nextest_junit(junit)
            self.assertEqual(flaky, [("stampede::integration::flaky_test", 2, "1.2")])
            self.assertEqual(failed, [("stampede::integration::broken_test", 2, "2.0")])
            md = ci_summary.format_markdown("Linux", flaky, failed)
            self.assertIn("Flaky tests (passed on retry): 1", md)
            self.assertIn("flaky_test", md)
            self.assertIn("broken_test", md)

    def test_playwright_json_extracts_flaky_and_failed(self):
        with tempfile.TemporaryDirectory() as scratch:
            report = Path(scratch) / "e2e.json"
            report.write_text(json.dumps({
                "suites": [{
                    "title": "editor.spec.ts",
                    "suites": [],
                    "specs": [
                        {
                            "title": "flaky preview",
                            "file": "editor.spec.ts",
                            "line": 42,
                            "tests": [{
                                "projectName": "desktop",
                                "status": "flaky",
                                "results": [
                                    {"status": "failed", "duration": 1500},
                                    {"status": "passed", "duration": 1000},
                                ],
                            }],
                        },
                        {
                            "title": "broken preview",
                            "file": "editor.spec.ts",
                            "line": 73,
                            "tests": [{
                                "projectName": "pixel",
                                "status": "unexpected",
                                "results": [
                                    {"status": "timedOut", "duration": 3000},
                                    {"status": "failed", "duration": 1200},
                                ],
                            }],
                        },
                        {
                            "title": "clean pass",
                            "file": "editor.spec.ts",
                            "line": 10,
                            "tests": [{
                                "projectName": "desktop",
                                "status": "expected",
                                "results": [{"status": "passed", "duration": 500}],
                            }],
                        },
                    ],
                }]
            }))
            flaky, failed = ci_summary.parse_playwright_json(report)
            self.assertEqual(flaky, [("editor.spec.ts:42 — [desktop] flaky preview", 2, "2.5s")])
            self.assertEqual(failed, [("editor.spec.ts:73 — [pixel] broken preview", 2, "4.2s")])


if __name__ == "__main__":
    unittest.main()
