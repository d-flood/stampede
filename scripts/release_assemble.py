#!/usr/bin/env python3
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

from release_build import ROOT, architecture, operating_system


PLATFORMS = ("x86_64-linux", "aarch64-linux", "x86_64-macos", "aarch64-macos", "x86_64-windows")


def assemble(directory):
    artifacts = {}
    for target in PLATFORMS:
        archive = directory / f"stampede-{target}.tar.gz"
        if not archive.exists():
            continue
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        recorded = (directory / f"{archive.name}.sha256").read_text().split()[0]
        if recorded != digest:
            raise RuntimeError(f"{archive.name}.sha256 does not match {archive.name}")
        artifacts[target] = dict(sha256=digest)
    native = directory / f"stampede-{architecture()}-{operating_system()}.tar.gz"
    if not native.exists():
        raise RuntimeError(f"{native.name} is required to read the Release's version")
    program = "stampede.exe" if operating_system() == "windows" else "stampede"
    with tempfile.TemporaryDirectory() as scratch:
        with tarfile.open(native) as tar:
            tar.extract(program, scratch, filter="data")
        info = json.loads(subprocess.run([Path(scratch) / program, "release-info"], check=True, capture_output=True, text=True).stdout)
    entries = json.loads(subprocess.run([ROOT / "release", "--entries"], check=True, capture_output=True, text=True).stdout)
    manifest = dict(version=info["version"], holders=info["holders"], entries=entries, artifacts=artifacts)
    (directory / "release.json").write_text(json.dumps(manifest, indent=2) + "\n")
    for script in ("install.sh", "install.ps1"):
        shutil.copy(ROOT / script, directory / script)
    print(directory / "release.json")


def main():
    parser = argparse.ArgumentParser(description="Write release.json beside built Release archives and copy the installers in. Reads no signing key.")
    parser.add_argument("directory", type=Path, help="directory holding one or both archives")
    assemble(parser.parse_args().directory.resolve())


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        print(f"release_assemble: {error or 'interrupted'}", file=sys.stderr)
        sys.exit(1)
