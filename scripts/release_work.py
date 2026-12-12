#!/usr/bin/env python3
import argparse
import json
import os
from pathlib import Path
import shutil
import tarfile

from release_build import ROOT, architecture, operating_system, run


def build(out):
    arch, platform = architecture(), operating_system()
    if platform not in ("macos", "windows"):
        raise RuntimeError("Stampede Work bundles build on macOS or Windows")
    windows = platform == "windows"
    target = f"{arch}-pc-windows-msvc" if windows else f"{arch}-apple-darwin"
    app = ROOT / "app"
    binaries = app / "binaries"
    binaries.mkdir(exist_ok=True)
    program = "stampede.exe" if windows else "stampede"
    sidecar = binaries / f"stampede-{target}{'.exe' if windows else ''}"
    with tarfile.open(out / f"stampede-{arch}-{platform}.tar.gz") as archive:
        with archive.extractfile(program) as source, sidecar.open("wb") as destination:
            shutil.copyfileobj(source, destination)
        sidecar.chmod(0o755)
        if windows:
            for name in ("conpty.dll", "OpenConsole.exe", "ConPTY-LICENSE.txt"):
                archive.extract(name, binaries, filter="data")

    extension, kind = ("exe", "nsis") if windows else ("dmg", "dmg")
    bundle = app / "target" / target / "release" / "bundle" / kind
    environment = os.environ | {"CARGO_TARGET_DIR": str(app / "target")}
    run(shutil.which("tauri") or "tauri", "build", "--ci", "--target", target, "--", "--locked", cwd=app, env=environment)
    version = json.loads((ROOT / "web/package.json").read_text())["version"]
    candidates = list(bundle.glob(f"*_{version}_*.{extension}"))
    if len(candidates) != 1:
        raise RuntimeError(f"expected one {version} installer in {bundle}, found {candidates}")
    destination = out / f"stampede-work-{arch}-{platform}.{extension}"
    shutil.copy2(candidates[0], destination)
    print(destination)
    if not windows:
        application = bundle.parent / "macos" / "Stampede Work.app"
        destination = out / f"stampede-work-{arch}-macos.tgz"
        with tarfile.open(destination, "w:gz") as archive:
            archive.add(application, arcname=application.name)
        print(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Bundle the built Stampede Release into a Work desktop installer.")
    parser.add_argument("out", type=Path)
    build(parser.parse_args().out.resolve())
