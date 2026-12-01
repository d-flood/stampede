#!/usr/bin/env python3
import argparse
import hashlib
import io
from pathlib import Path
import sys
from urllib.request import urlopen
from zipfile import ZipFile


VERSION = "1.25.261109001"
SHA256 = "3d77f535df848e44225c2a8912ac844fecb23f3057732b639f3034b587496f09"
PACKAGE = "microsoft.windows.console.conpty"
URL = f"https://api.nuget.org/v3-flatcontainer/{PACKAGE}/{VERSION}/{PACKAGE}.{VERSION}.nupkg"
FILES = {
    "conpty.dll": "runtimes/win-x64/native/conpty.dll",
    "OpenConsole.exe": "build/native/runtimes/x64/OpenConsole.exe",
}


def fetch(out):
    with urlopen(URL, timeout=60) as response:
        package = response.read()
    actual = hashlib.sha256(package).hexdigest()
    if actual != SHA256:
        raise RuntimeError(f"ConPTY SHA-256 mismatch: expected {SHA256}, got {actual}")
    out.mkdir(parents=True, exist_ok=True)
    with ZipFile(io.BytesIO(package)) as archive:
        for name, member in FILES.items():
            (out / name).write_bytes(archive.read(member))
            print(out / name)


def main():
    parser = argparse.ArgumentParser(description="Fetch the pinned x64 Microsoft ConPTY redistributable.")
    parser.add_argument("out", type=Path, help="directory beside stampede.exe")
    fetch(parser.parse_args().out)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        print(f"conpty: {error or 'interrupted'}", file=sys.stderr)
        sys.exit(1)
