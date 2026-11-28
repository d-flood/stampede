#!/usr/bin/env python3
import argparse
import base64
import hashlib
import json
from pathlib import Path
import platform
import re
import subprocess
import sys
import tarfile
import tomllib

from build_environment import build_environment, target_directory


ROOT = Path(__file__).resolve().parents[1]
GLIBC = (2, 28)
ARCHITECTURES = {"x86_64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"}


def architecture():
    machine = platform.machine()
    if platform.system() != "Linux" or machine not in ARCHITECTURES:
        raise RuntimeError(f"Releases build on x86_64 or aarch64 Linux, not {platform.system()} {machine}")
    return ARCHITECTURES[machine]


def run(*command, **kwargs):
    return subprocess.run([str(part) for part in command], check=True, **kwargs)


def glibc_failures(program):
    symbols = run("objdump", "-T", program, capture_output=True, text=True).stdout
    newer = {}
    for version, symbol in re.findall(r"GLIBC_([0-9.]+)\)?\s+(\S+)\s*$", symbols, re.MULTILINE):
        if tuple(map(int, version.split("."))) > GLIBC:
            newer.setdefault(version, []).append(symbol)
    return [f"needs glibc {version} for {', '.join(sorted(names))}" for version, names in sorted(newer.items())]


def gate_failures(program):
    binary = program.read_bytes()
    failures = []
    for path in sorted((ROOT / "crates/stampede/keys").glob("*.pub")):
        encoded = path.read_text().splitlines()[-1].strip()
        if encoded.encode() in binary or base64.b64decode(encoded)[10:] in binary:
            failures.append(f"contains the test key {path.name}")
    return failures


def version_failures(program):
    expected = tomllib.loads((ROOT / "crates/stampede/Cargo.toml").read_text())["package"]["version"]
    try:
        reported = json.loads(run(program, "release-info", capture_output=True, text=True).stdout)["version"]
    except (subprocess.CalledProcessError, ValueError, KeyError) as error:
        return [f"cannot report its version: {error}"]
    return [] if reported == expected else [f"reports version {reported}, but the crate manifest says {expected}"]


def check(program):
    failures = [*glibc_failures(program), *gate_failures(program), *version_failures(program)]
    for failure in failures:
        print(f"{program}: {failure}", file=sys.stderr)
    if failures:
        raise RuntimeError(f"{program} is not fit to publish")
    print(f"{program}: glibc <= {GLIBC[0]}.{GLIBC[1]}, no test key, version matches")


def build(out):
    arch = architecture()
    target = f"{arch}-unknown-linux-gnu"
    commit = run("git", "-C", ROOT, "rev-parse", "HEAD", capture_output=True, text=True).stdout.strip()
    directory = target_directory(ROOT)
    with build_environment(directory, "stampede-release-") as environment:
        environment.pop("STAMPEDE_BUILD_ID", None)
        environment |= {
            "STAMPEDE_RELEASE": "1",
            "STAMPEDE_COMMIT": commit,
            "ZIG": str(ROOT / "scripts/release_zig"),
            "STAMPEDE_ZIG_TARGET": f"{arch}-linux-gnu.{GLIBC[0]}.{GLIBC[1]}",
        }
        run("pnpm", "-C", "web", "install", "--frozen-lockfile", cwd=ROOT, env=environment)
        run("pnpm", "-C", "web", "build", cwd=ROOT, env=environment)
        run("cargo", "zigbuild", "--release", "--locked", "-p", "stampede", "--bin", "stampede",
            "--target", f"{target}.{GLIBC[0]}.{GLIBC[1]}", cwd=ROOT, env=environment)
    program = directory / target / "release/stampede"
    check(program)

    out.mkdir(parents=True, exist_ok=True)
    archive = out / f"stampede-{arch}-linux.tar.gz"

    def anonymous(info):
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        return info

    with tarfile.open(archive, "w:gz") as tar:
        tar.add(program, arcname="stampede", filter=anonymous)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    (out / f"{archive.name}.sha256").write_text(f"{digest}  {archive.name}\n")
    print(archive)


def main():
    parser = argparse.ArgumentParser(description="Build this computer's Release archive for glibc 2.28 and later. Reads no signing key.")
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("out", nargs="?", type=Path, help="directory to write the archive and its .sha256 into")
    action.add_argument("--check", type=Path, metavar="PROGRAM", help="only check an existing program")
    arguments = parser.parse_args()
    if arguments.check:
        check(arguments.check.resolve())
    else:
        build(arguments.out.resolve())


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        print(f"release_build: {error or 'interrupted'}", file=sys.stderr)
        sys.exit(1)
