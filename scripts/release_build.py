#!/usr/bin/env python3
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tomllib

from conpty import fetch
from build_environment import build_environment, target_directory


ROOT = Path(__file__).resolve().parents[1]
GLIBC = (2, 28)
MACOS = (13, 0)
ARCHITECTURES = {"x86_64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64", "AMD64": "x86_64"}
OPERATING_SYSTEMS = {"Linux": "linux", "Darwin": "macos", "Windows": "windows"}


def operating_system():
    system = platform.system()
    if system not in OPERATING_SYSTEMS:
        raise RuntimeError(f"Releases build on Linux, macOS or Windows, not {system}")
    return OPERATING_SYSTEMS[system]


def architecture():
    machine = platform.machine()
    os_name = operating_system()
    if os_name == "windows" and machine not in ("AMD64", "x86_64"):
        raise RuntimeError(f"Windows Releases require x64, not {machine}")
    if machine not in ARCHITECTURES:
        raise RuntimeError(f"Releases build on x86_64 or aarch64, not {platform.system()} {machine}")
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


def macos_failures(program):
    load_commands = run("otool", "-l", program, capture_output=True, text=True).stdout
    versions = re.findall(r"^\s*minos\s+([0-9.]+)\s*$", load_commands, re.MULTILINE)
    if not versions:
        versions = re.findall(r"LC_VERSION_MIN_MACOSX[\s\S]*?^\s*version\s+([0-9.]+)\s*$", load_commands, re.MULTILINE)
    if not versions:
        return ["has no macOS deployment target"]
    failures = []
    for version in versions:
        parsed = tuple(map(int, version.split(".")))
        if parsed > MACOS:
            failures.append(f"needs macOS {version} (max {MACOS[0]}.{MACOS[1]})")
    return failures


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


def logic_failures(program):
    """Evaluates an Automation's logic with no interpreter or any other program in reach."""
    filtering = "warm = [room for room in rooms if room['heat'] > limit]\nif warm != state:\n    notify(warm[0]['name'])"
    environment = {name: os.environ[name] for name in ("SYSTEMROOT",) if operating_system() == "windows"}
    failures = []
    for code, expected in ((filtering, {"wants": {"name": "notify", "given": "attic"}}), ("while True: pass", {"failed": "It ran for longer than it may."})):
        job = {"code": code, "inputs": {"rooms": [{"name": "hall", "heat": 18}, {"name": "attic", "heat": 31}], "limit": 25}, "state": [], "actions": [], "now": 0, "offset": 0}
        try:
            # The empty line answers what the logic asks for.
            said = run(program, "run-logic", input=json.dumps(job) + "\n\n", env=environment, capture_output=True, text=True, timeout=60).stdout
            if json.loads(said.splitlines()[1]) != expected:
                failures.append(f"evaluates logic wrongly: {said}")
        except (subprocess.SubprocessError, OSError, ValueError, IndexError) as error:
            failures.append(f"cannot evaluate logic: {error}")
    return failures


def check(program):
    os_name = operating_system()
    platform_failures = {"linux": glibc_failures, "macos": macos_failures}.get(os_name)
    platform_failures = platform_failures(program) if platform_failures else []
    failures = [*platform_failures, *gate_failures(program), *version_failures(program), *logic_failures(program)]
    for failure in failures:
        print(f"{program}: {failure}", file=sys.stderr)
    if failures:
        raise RuntimeError(f"{program} is not fit to publish")
    requirement = {"linux": f"glibc <= {GLIBC[0]}.{GLIBC[1]}, ", "macos": f"macOS <= {MACOS[0]}.{MACOS[1]}, "}.get(os_name, "")
    print(f"{program}: {requirement}no test key, version matches, evaluates logic alone")


def build(out, work=False):
    arch = architecture()
    os_name = operating_system()
    if work and os_name not in ("macos", "windows"):
        raise RuntimeError("Stampede Work bundles build on macOS or Windows")
    commit = run("git", "-C", ROOT, "rev-parse", "HEAD", capture_output=True, text=True).stdout.strip()
    directory = target_directory(ROOT)
    with build_environment(directory, "stampede-release-") as environment:
        environment.pop("STAMPEDE_BUILD_ID", None)
        environment |= {
            "STAMPEDE_RELEASE": "1",
            "STAMPEDE_COMMIT": commit,
        }
        if os_name != "windows":
            environment["ZIG"] = str(ROOT / "scripts/release_zig")
        pnpm = shutil.which("pnpm") if os_name == "windows" else "pnpm"
        run(pnpm, "-C", "web", "install", "--frozen-lockfile", cwd=ROOT, env=environment)
        run(pnpm, "-C", "web", "build", cwd=ROOT, env=environment)
        if os_name == "linux":
            target = f"{arch}-unknown-linux-gnu"
            environment["STAMPEDE_ZIG_TARGET"] = f"{arch}-linux-gnu.{GLIBC[0]}.{GLIBC[1]}"
            run("cargo", "zigbuild", "--release", "--locked", "-p", "stampede", "--bin", "stampede",
                "--target", f"{target}.{GLIBC[0]}.{GLIBC[1]}", cwd=ROOT, env=environment)
        else:
            if os_name == "macos":
                target = f"{arch}-apple-darwin"
                deployment = f"{MACOS[0]}.{MACOS[1]}"
                environment |= {
                    "MACOSX_DEPLOYMENT_TARGET": deployment,
                    "STAMPEDE_ZIG_TARGET": f"{arch}-macos.{deployment}-none",
                }
            else:
                target = "x86_64-pc-windows-msvc"
            run("cargo", "build", "--release", "--locked", "-p", "stampede", "--bin", "stampede", "--target", target, cwd=ROOT, env=environment)
            if work:
                run("cargo", "build", "--release", "--locked", "-p", "stampede-verify", "--bin", "verify_release", "--target", target, cwd=ROOT, env=environment)
    program = directory / target / "release" / ("stampede.exe" if os_name == "windows" else "stampede")
    if os_name == "windows":
        fetch(program.parent)
    check(program)

    out.mkdir(parents=True, exist_ok=True)
    if work:
        extension = ".exe" if os_name == "windows" else ""
        shutil.copy2(program.parent / f"verify_release{extension}", out / f"stampede-verify-{arch}-{os_name}{extension}")
    archive = out / f"stampede-{arch}-{os_name}.tar.gz"

    def anonymous(info):
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        return info

    with tarfile.open(archive, "w:gz") as tar:
        tar.add(program, arcname=program.name, filter=anonymous)
        tar.add(ROOT / "licenses/Monty.txt", arcname="Monty-LICENSE.txt", filter=anonymous)
        if os_name == "windows":
            for name in ("conpty.dll", "OpenConsole.exe"):
                tar.add(program.parent / name, arcname=name, filter=anonymous)
            tar.add(ROOT / "licenses/ConPTY.txt", arcname="ConPTY-LICENSE.txt", filter=anonymous)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    (out / f"{archive.name}.sha256").write_text(f"{digest}  {archive.name}\n")
    print(archive)


def main():
    parser = argparse.ArgumentParser(description="Build this computer's Release archive for Linux (glibc 2.28+) macOS (13+) or Windows (x64). Reads no signing key.")
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("out", nargs="?", type=Path, help="directory to write the archive and its .sha256 into")
    action.add_argument("--check", type=Path, metavar="PROGRAM", help="only check an existing program")
    parser.add_argument("--work", action="store_true", help="also build the Work installer signature verifier")
    arguments = parser.parse_args()
    if arguments.check:
        check(arguments.check.resolve())
    else:
        build(arguments.out.resolve(), arguments.work)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        print(f"release_build: {error or 'interrupted'}", file=sys.stderr)
        sys.exit(1)
