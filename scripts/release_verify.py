#!/usr/bin/env python3
import argparse
from pathlib import Path
import re
import subprocess
import sys
import tomllib


ROOT = Path(__file__).resolve().parents[1]


def version():
    return tomllib.loads((ROOT / "crates/stampede/Cargo.toml").read_text())["package"]["version"]


def tag(name):
    expected = f"v{version()}"
    return [] if name == expected else [f"tag {name} is not {expected}, the crate version"]


def main_ancestor(_):
    result = subprocess.run(["git", "-C", ROOT, "merge-base", "--is-ancestor", "HEAD", "origin/main"], capture_output=True, text=True)
    if result.returncode == 0:
        return []
    return [result.stderr.strip() or "the tagged commit is not on origin/main"]


def changelog(_):
    path = ROOT / "CHANGELOG.md"
    text = path.read_text() if path.exists() else ""
    if re.search(rf"^## {re.escape(version())}\s*$", text, re.MULTILINE):
        return []
    return [f"CHANGELOG.md has no section for {version()}"]


def keys(_):
    source = (ROOT / "crates/stampede/src/release.rs").read_text()
    placeholders = re.findall(r'^const (\w+): &str = "PLACEHOLDER', source, re.MULTILINE)
    return [f"trusted key {name} is still a placeholder" for name in placeholders]


CHECKS = {"tag": tag, "main": main_ancestor, "changelog": changelog, "keys": keys}


def main():
    parser = argparse.ArgumentParser(description="Refuse to publish a tag that is not fit for a Release.")
    parser.add_argument("tag", help="the pushed tag, such as v0.3.1")
    parser.add_argument("--only", choices=CHECKS, action="append", help="run only this check (repeatable)")
    arguments = parser.parse_args()
    failures = [failure for name in arguments.only or CHECKS for failure in CHECKS[name](arguments.tag)]
    for failure in failures:
        print(f"release_verify: {failure}", file=sys.stderr)
    if failures:
        sys.exit(1)
    print(f"{arguments.tag}: passed {', '.join(arguments.only or CHECKS)}")


if __name__ == "__main__":
    main()
