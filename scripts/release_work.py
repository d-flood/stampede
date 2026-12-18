#!/usr/bin/env python3
import argparse
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import tarfile

from release_build import ROOT, architecture, operating_system, run


def sdk(tool):
    kits = Path(os.environ["ProgramFiles(x86)"]) / "Windows Kits/10/bin"
    found = sorted(kits.glob(f"10.*/x64/{tool}"), key=lambda path: [int(part) for part in path.parts[-3].split(".")])
    if not found:
        raise RuntimeError(f"{tool} needs the Windows SDK")
    return found[-1]


def store(directory, version, arch, files):
    if arch != "x86_64":
        raise RuntimeError("The Store manifest requires x64 binaries")
    stage = ROOT / "app/target/msix"
    shutil.rmtree(stage, ignore_errors=True)
    shutil.copytree(ROOT / "app/msix/Assets", stage / "Assets")
    for name, source in files.items():
        shutil.copy2(source, stage / name)
    shutil.copy2(files["stampede-work.exe"], stage / "stampede-login.exe")
    major, minor, patch = map(int, re.fullmatch(r"(\d+)\.(\d+)\.(\d+)", version).groups())
    manifest = (ROOT / "app/msix/AppxManifest.xml").read_text(encoding="utf-8")
    # The Store refuses a package version that starts with 0.
    (stage / "AppxManifest.xml").write_text(manifest.replace("@VERSION@", f"{major + 1}.{minor}.{patch}.0"), encoding="utf-8")
    run(sdk("makepri.exe"), "new", "/o", "/pr", stage, "/cf", ROOT / "app/msix/priconfig.xml",
        "/mn", stage / "AppxManifest.xml", "/of", stage / "resources.pri")
    directory.mkdir(parents=True, exist_ok=True)
    package = directory / f"stampede-work-{arch}-windows.msix"
    # /l accepts logos that exist only as the scaled files resources.pri names.
    run(sdk("makeappx.exe"), "pack", "/o", "/l", "/d", stage, "/p", package)
    print(package)


def build(out, store_directory=None):
    arch, platform = architecture(), operating_system()
    if platform not in ("macos", "windows"):
        raise RuntimeError("Stampede Work bundles build on macOS or Windows")
    windows = platform == "windows"
    if store_directory and not windows:
        raise RuntimeError("the Microsoft Store package builds on Windows")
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
        if store_directory:
            store(store_directory, version, arch, {name: binaries / name for name in (tray, *names)})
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
    parser.add_argument("--store", type=Path, metavar="DIRECTORY", help="also write the Microsoft Store package here (Windows)")
    arguments = parser.parse_args()
    build(arguments.out.resolve(), arguments.store and arguments.store.resolve())
