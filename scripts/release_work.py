#!/usr/bin/env python3
import argparse
import json
import os
from pathlib import Path
import plistlib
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
    version = json.loads((ROOT / "web/package.json").read_text())["version"]
    environment = os.environ | {"CARGO_TARGET_DIR": str(app / "target"), "MACOSX_DEPLOYMENT_TARGET": "13.0"}
    run("cargo", "build", "--release", "--locked", "--target", target, cwd=app, env=environment)
    stage = app / "target" / "installer"
    shutil.rmtree(stage, ignore_errors=True)
    application = stage / "Stampede Work.app"
    binaries = stage if windows else application / "Contents/MacOS"
    binaries.mkdir(parents=True)
    tray = "stampede-work.exe" if windows else "stampede-work"
    shutil.copy2(app / "target" / target / "release" / tray, binaries / tray)
    names = ("stampede.exe", "conpty.dll", "OpenConsole.exe", "ConPTY-LICENSE.txt") if windows else ("stampede",)
    with tarfile.open(out / f"stampede-{arch}-{platform}.tar.gz") as archive:
        for name in names:
            archive.extract(name, binaries, filter="data")
    if windows:
        compiler = shutil.which("makensis") or Path(os.environ["ProgramFiles(x86)"]) / "NSIS/makensis.exe"
        destination = out / f"stampede-work-{arch}-windows.exe"
        run(compiler, f"/DOUTPUT={destination}", f"/DVERSION={version}", "installer.nsi", cwd=app)
    else:
        contents = application / "Contents"
        (contents / "Resources").mkdir()
        shutil.copy2(app / "icons/icon.icns", contents / "Resources/icon.icns")
        with (contents / "Info.plist").open("wb") as file:
            plistlib.dump(dict(CFBundleIdentifier="com.stampede.work", CFBundleExecutable=tray,
                              CFBundleName="Stampede Work", CFBundleIconFile="icon.icns", CFBundlePackageType="APPL",
                              CFBundleVersion=version, CFBundleShortVersionString=version,
                              LSMinimumSystemVersion="13.0", LSUIElement=True), file)
        run("codesign", "--force", "--sign", "-", binaries / "stampede")
        run("codesign", "--force", "--sign", "-", application)
        run("codesign", "--verify", "--deep", "--strict", application)
        destination = out / f"stampede-work-{arch}-macos.tgz"
        with tarfile.open(destination, "w:gz") as archive:
            archive.add(application, arcname=application.name)
        print(destination)
        (stage / "Applications").symlink_to("/Applications")
        destination = out / f"stampede-work-{arch}-macos.dmg"
        run("hdiutil", "create", "-ov", "-volname", "Stampede Work", "-srcfolder", stage, "-format", "UDZO", destination)
    print(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Bundle the built Stampede Release into a Work desktop installer.")
    parser.add_argument("out", type=Path)
    arguments = parser.parse_args()
    build(arguments.out.resolve())
