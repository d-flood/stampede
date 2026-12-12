#!/usr/bin/env python3
"""Run cargo-nextest with optional skip files and copy its JUnit report."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile


VERSION = "0.9.152"
NATIVE_TESTS = ("update::", "install::", "language_servers::", "cloud::", "export::", "terminal_", "watcher::", "data_compatibility::")
TARGETS = {
    "Linux-X64": ("x86_64-unknown-linux-gnu", "d039b43c3e0958441b6ad0a39c8884d018b3d2e8fb9928f209074b1100b5e17a"),
    "Linux-ARM64": ("aarch64-unknown-linux-gnu", "ca1f81a5b86533eb45ab97e0064aa88e925e53aab9a698ca6331a7cad1f85f07"),
    "macOS": ("universal-apple-darwin", "2fadf57df4243e691f088ee3bff4f4ab9af16da0c95a1db84b5cb1685e098a76"),
    "Windows-X64": ("x86_64-pc-windows-msvc", "0384fc89a5a547d4fd5e183fcc101d31dba2837feafd8e64d5ea003a0ddb1941"),
}


def nextest():
    if not os.environ.get("GITHUB_ACTIONS"):
        return ["cargo", "nextest"]
    system = os.environ["RUNNER_OS"]
    target, digest = TARGETS[system if system == "macOS" else f"{system}-{os.environ['RUNNER_ARCH']}"]
    name = f"cargo-nextest-{VERSION}"
    archive = Path.home() / ".cache/stampede-nextest" / f"{name}-{target}.tar.gz"
    if not archive.exists() or hashlib.sha256(archive.read_bytes()).hexdigest() != digest:
        archive.parent.mkdir(parents=True, exist_ok=True)
        url = f"https://github.com/nextest-rs/nextest/releases/download/{name}/{archive.name}"
        subprocess.run(["curl", "-fsSL", "--retry", "4", "--retry-all-errors", "-o", archive, url], check=True)
        if hashlib.sha256(archive.read_bytes()).hexdigest() != digest:
            raise RuntimeError(f"Checksum mismatch for {url}")
    program = Path(os.environ["RUNNER_TEMP"]) / ("cargo-nextest.exe" if system == "Windows" else "cargo-nextest")
    with tarfile.open(archive) as tar:
        program.write_bytes(tar.extractfile(program.name).read())
    program.chmod(0o755)
    return [str(program), "nextest"]


def load_skips(paths):
    skips = []
    for path in paths:
        for line in Path(path).read_text().splitlines():
            entry = line.split("#", 1)[0].strip()
            if entry:
                skips.append(entry)
    return skips


def filter_expression(skips):
    if not skips:
        return None
    clauses = " | ".join(f"test(~{entry})" for entry in skips)
    return f"not ({clauses})"


def main():
    parser = argparse.ArgumentParser(description="Run cargo-nextest with skip files and optional JUnit export.")
    parser.add_argument("--profile", default="ci")
    parser.add_argument("--native-only", action="store_true", help="Run platform integration checks on the second architecture of an OS.")
    parser.add_argument("--skip-file", action="append", default=[])
    parser.add_argument("--skip", action="append", default=[])
    parser.add_argument("--junit-out", type=Path)
    parser.add_argument("nextest_args", nargs=argparse.REMAINDER)
    args = parser.parse_args()

    extra = list(args.nextest_args)
    if extra and extra[0] == "--":
        extra = extra[1:]

    skips = [*load_skips(args.skip_file), *args.skip]
    expr = filter_expression(skips)

    command = [*nextest(), "run", "--profile", args.profile]
    if expr:
        command.extend(["-E", expr])
    command.extend(extra)
    if args.native_only:
        command.extend(NATIVE_TESTS)

    if args.junit_out:
        # Nextest resolves its store relative to the workspace even when Cargo builds elsewhere.
        source = Path("target/nextest") / args.profile / "junit.xml"
        source.unlink(missing_ok=True)
        args.junit_out.unlink(missing_ok=True)

    print("+", " ".join(command), flush=True)
    result = subprocess.run(command)

    if args.junit_out:
        if source.is_file():
            args.junit_out.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, args.junit_out)
        elif result.returncode == 0:
            raise RuntimeError(f"Missing nextest report: {source}")

    return result.returncode


if __name__ == "__main__":
    sys.exit(main())
