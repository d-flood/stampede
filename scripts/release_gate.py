#!/usr/bin/env python3
import argparse
import base64
import configparser
import csv
from functools import partial
import hashlib
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import threading
import time

from build_environment import build_environment, target_directory
from release_build import ROOT, architecture, operating_system


OS = operating_system()
LABEL = "io.github.d-flood.stampede"
UNITS = Path.home() / ("Library/LaunchAgents" if OS == "macos" else ".config/systemd/user")
PROGRAM = Path.home() / ".local/lib/stampede/stampede"
LINK = Path.home() / ".local/bin/stampede"
if OS == "windows":
    DATA = Path(os.environ["LOCALAPPDATA"]) / "stampede"
    CONFIG = Path(os.environ["APPDATA"]) / "stampede"
    PROGRAM = DATA / "program"
    LINK = DATA / "bin/stampede.cmd"
    INSTALLER = "install.ps1"
else:
    INSTALLER = "install.sh"
GATE_KEY = ROOT / "crates/stampede/keys/gate.key"
WINDOWS_WORKSTATION = r"""
    function Get-CimInstance($ClassName) {
        $result = CimCmdlets\Get-CimInstance $ClassName
        if ($ClassName -eq 'Win32_OperatingSystem') {
            [pscustomobject]@{ ProductType = 1; BuildNumber = $result.BuildNumber }
        } else { $result }
    }
"""


class Failure(Exception):
    pass


def windows_shell(script):
    encoded = base64.b64encode(script.encode("utf-16-le")).decode()
    return ["powershell.exe", "-NoProfile", "-NonInteractive", "-EncodedCommand", encoded]


def windows_environment():
    return {key: value for key, value in os.environ.items() if key.lower() != "psmodulepath"}


def powershell(script):
    return subprocess.run(windows_shell(script), env=windows_environment(),
                          capture_output=True, text=True, check=True).stdout.strip()


def windows_task():
    return powershell("""
        $name = 'stampede-' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        $task = Get-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue
        if ($task) { if ($task.Description) { $task.Description } else { $task.TaskName } }
        exit 0
    """)


def installed_services():
    if OS == "windows":
        return ["Stampede Scheduled Task"] if windows_task() else []
    if OS == "macos":
        plists = [path for path in sorted(UNITS.glob("*.plist")) if path.is_file() and "<key>X-Stampede</key>" in path.read_text()]
        named = [f"{path.name} ({path})" for path in plists]
        loaded = subprocess.run(["launchctl", "print", f"gui/{os.getuid()}/{LABEL}"],
                                capture_output=True, text=True).returncode == 0
        if loaded and not any(path.name == f"{LABEL}.plist" for path in plists):
            named.append(LABEL)
        return named
    units = [path for path in sorted(UNITS.glob("*.service")) if path.is_file() and "[X-Stampede]" in path.read_text().splitlines()]
    named = [f"{path.name} ({path})" for path in units]
    loaded = subprocess.run(["systemctl", "--user", "show", "-p", "LoadState", "--value", "stampede.service"],
                            capture_output=True, text=True).stdout.strip() == "loaded"
    if loaded and not any(path.name == "stampede.service" for path in units):
        named.append("stampede.service")
    return named


def run(*command, env=None, check=True, timeout=None):
    print("+", " ".join(str(part) for part in command), flush=True)
    result = subprocess.run([str(part) for part in command], env=env, stdin=subprocess.DEVNULL, timeout=timeout)
    if check and result.returncode != 0:
        raise Failure(f"{' '.join(str(part) for part in command)} exited with {result.returncode}")
    return result


def archive(program, directory):
    name = f"stampede-{architecture()}-{OS}.tar.gz"

    def anonymous(info):
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        info.mode = 0o755
        return info

    with tarfile.open(directory / name, "w:gz") as tar:
        tar.add(program, arcname="stampede", filter=anonymous)
    digest = hashlib.sha256((directory / name).read_bytes()).hexdigest()
    (directory / f"{name}.sha256").write_text(f"{digest}  {name}\n")
    return digest


def version_of(directory):
    return json.loads((directory / "release.json").read_text())["version"]


class Releases:
    """A releases root on disk at `directory`, served at `url`."""

    def __init__(self, directory, url):
        self.directory, self.url = directory, url
        (directory / "latest").mkdir(parents=True)

    def add(self, files):
        version = version_of(files)
        destination = self.directory / "download" / f"v{version}"
        shutil.copytree(files, destination)
        return version

    def latest(self, version):
        link = self.directory / "latest/download"
        if OS == "windows":
            if link.exists():
                shutil.rmtree(link)
            shutil.copytree(self.directory / "download" / f"v{version}", link)
            return
        staged = link.with_name("download.new")
        staged.symlink_to(self.directory / "download" / f"v{version}")
        staged.replace(link)


class Device:
    """A minimal WebSocket client speaking the Device protocol."""

    def __init__(self, port):
        self.socket = socket.create_connection(("127.0.0.1", port), timeout=30)
        key = base64.b64encode(os.urandom(16)).decode()
        self.socket.sendall((f"GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                             f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        self.stream = self.socket.makefile("rb")
        status = self.stream.readline()
        if b" 101 " not in status:
            raise Failure(f"the Host refused a Device: {status.decode(errors='replace').strip()}")
        while self.stream.readline() not in (b"\r\n", b""):
            pass
        self.send(1, json.dumps({"type": "hello", "deviceId": "release-gate"}).encode())
        self.hello = self.next("hello")

    def send(self, opcode, payload):
        mask = os.urandom(4)
        length = len(payload)
        if length < 126:
            header = bytes([0x80 | opcode, 0x80 | length])
        elif length < 65536:
            header = bytes([0x80 | opcode, 0x80 | 126]) + length.to_bytes(2, "big")
        else:
            header = bytes([0x80 | opcode, 0x80 | 127]) + length.to_bytes(8, "big")
        self.socket.sendall(header + mask + bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload)))

    def read(self, count):
        data = self.stream.read(count)
        if len(data) != count:
            raise Failure("the Host closed the Device's connection")
        return data

    def receive(self):
        message, kind = b"", None
        while True:
            first, second = self.read(2)
            length = second & 0x7F
            if length == 126:
                length = int.from_bytes(self.read(2), "big")
            elif length == 127:
                length = int.from_bytes(self.read(8), "big")
            payload = self.read(length)
            opcode = first & 0x0F
            if opcode == 8:
                raise Failure("the Host closed the Device's connection")
            if opcode == 9:
                self.send(10, payload)
                continue
            if opcode == 10:
                continue
            kind = kind or opcode
            message += payload
            if first & 0x80:
                return kind, message

    def control(self, message):
        self.send(1, json.dumps(message).encode())

    def next(self, kind):
        while True:
            opcode, payload = self.receive()
            if opcode == 1 and (message := json.loads(payload)).get("type") == kind:
                return message

    def terminal(self):
        self.control({"type": "project.open", "path": "~"})
        project = self.next("project.opened")["projectId"]
        self.control({"type": "terminal.create", "projectId": project})
        terminal = self.next("terminal.created")["terminal"]["id"]
        self.control({"type": "terminal.attach", "terminalId": terminal})
        return terminal, self.next("terminal.attached")["channel"]

    def type(self, channel, text):
        self.send(2, bytes([2]) + channel.to_bytes(4, "big") + text.encode())

    def close(self):
        self.socket.close()


def alive(pid):
    if OS == "windows":
        output = subprocess.run(["tasklist", "/FI", f"PID eq {pid}", "/FO", "CSV", "/NH"],
                                capture_output=True, text=True, check=True).stdout
        return any(len(row) > 1 and row[1] == str(pid) for row in csv.reader(output.splitlines()))
    if OS == "macos":
        result = subprocess.run(["ps", "-o", "state=", "-p", str(pid)], capture_output=True, text=True)
        state = result.stdout.strip()
        return result.returncode == 0 and bool(state) and not state.startswith("Z")
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1][0] != "Z"
    except (OSError, IndexError):
        return False


def status():
    result = subprocess.run([LINK, "status"], capture_output=True, text=True, stdin=subprocess.DEVNULL)
    version = re.search(r"^Version: (.+)$", result.stdout, re.MULTILINE)
    return result.returncode == 0, version[1] if version else None


def reports(version, leg, seconds=60):
    deadline = time.monotonic() + seconds
    while (current := status()) != (True, version):
        if time.monotonic() >= deadline:
            raise Failure(f"leg {leg}: `stampede status` reports {current}, not a running {version}")
        time.sleep(0.5)
    print(f"leg {leg}: the service is running Stampede {version}", flush=True)


def unit():
    if OS == "windows":
        meta = json.loads(base64.b64decode(windows_task().removeprefix("X-Stampede:")))
        return int(meta["port"]), Path(meta["data_dir"])
    if OS == "macos":
        meta = plistlib.loads((UNITS / f"{LABEL}.plist").read_bytes())["X-Stampede"]
        return int(meta["Port"]), Path(meta["DataDir"])
    parsed = configparser.ConfigParser(interpolation=None, strict=False)
    parsed.read_string((UNITS / "stampede.service").read_text())
    return int(parsed["X-Stampede"]["Port"]), Path(parsed["X-Stampede"]["DataDir"])


def install(releases, leg):
    if OS == "windows":
        # Server 2025 shares Windows 11's build, but is not a workstation.
        script = WINDOWS_WORKSTATION + r"""
            $installer = (& curl.exe -fsS "$env:STAMPEDE_RELEASES_URL/latest/download/install.ps1") -join "`n"
            if ($LASTEXITCODE -ne 0) { exit 1 }
            & ([scriptblock]::Create($installer)) --local-only | Out-Host
            exit 0
        """
        result = run(*windows_shell(script),
                     env=windows_environment() | {"STAMPEDE_RELEASES_URL": releases.url}, check=False, timeout=180)
        if result.returncode:
            raise Failure(f"leg {leg}: install.ps1 exited with {result.returncode}")
        return
    script = subprocess.run(["curl", "-fsSL", f"{releases.url}/latest/download/install.sh"],
                            capture_output=True, check=True).stdout
    print(f"+ curl -fsSL {releases.url}/latest/download/install.sh | sh -s -- --local-only", flush=True)
    environment = os.environ | {"STAMPEDE_RELEASES_URL": releases.url}
    result = subprocess.run(["sh", "-s", "--", "--local-only"], input=script, env=environment)
    if result.returncode != 0:
        raise Failure(f"leg {leg}: install.sh exited with {result.returncode}")


def update(releases, *args, check=True):
    return run(LINK, "update", *args, env=os.environ | {"STAMPEDE_RELEASES_URL": releases.url}, check=check)


def current_program():
    if OS == "windows":
        return PROGRAM / LINK.with_suffix(".current").read_text().strip() / "stampede.exe"
    return PROGRAM


def windows_uninstall():
    run(LINK, "uninstall", "--purge")
    deadline = time.monotonic() + 60
    while installed_services() or any(path.exists() for path in (DATA, CONFIG)):
        if time.monotonic() >= deadline:
            raise Failure("Windows uninstall left the task or program/config/data directories")
        time.sleep(0.5)
    print("Windows task, program and data removed", flush=True)


def install_and_update(releases, previous, candidate, scratch):
    if OS == "windows":
        print(f"\ninstall candidate Stampede {candidate} with {INSTALLER}", flush=True)
        releases.latest(candidate)
        install(releases, 1)
        reports(candidate, 1)
        if previous is None:
            return
        windows_uninstall()
    print(f"\nleg 1: install Stampede {previous or candidate} with {INSTALLER}", flush=True)
    releases.latest(previous or candidate)
    install(releases, 1)
    reports(previous or candidate, 1)

    if previous is None:
        print("\nleg 2: skipped, because there is no previous Release to Update from", flush=True)
        return
    print(f"\nleg 2: Update Stampede {previous} to {candidate} with a Terminal open", flush=True)
    releases.latest(candidate)
    port, _ = unit()
    pidfile = scratch / "terminal.pid"
    device = Device(port)
    terminal, channel = device.terminal()
    for _ in range(4):
        if OS == "windows":
            device.type(channel, f"$PID | Set-Content -Encoding ascii -LiteralPath '{pidfile}'; Read-Host\r")
        else:
            device.type(channel, f"printf '%s\\n' $$ > '{pidfile}'; read -r _\r")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not (pidfile.exists() and pidfile.read_text().strip()):
            time.sleep(0.1)
        if pidfile.exists() and pidfile.read_text().strip():
            break
    else:
        raise Failure("leg 2: the Terminal never ran its command")
    shell = int(pidfile.read_text())
    device.close()

    original_program = current_program()
    original = original_program.read_bytes()
    # A candidate that drops the Terminal's holder protocol refuses without consent, then ends the Terminal with it.
    ends = update(releases, check=False).returncode != 0
    if ends:
        reports(previous, 2)
        if current_program().read_bytes() != original or not alive(shell):
            raise Failure("leg 2: `stampede update` without --yes failed but changed the program or ended the Terminal")
        update(releases, "--yes")
    reports(candidate, 2)
    if OS != "windows" and not PROGRAM.with_name("stampede.previous").exists():
        raise Failure(f"leg 2: {PROGRAM.with_name('stampede.previous')} is missing")
    if OS == "windows" and not ends and not original_program.exists():
        raise Failure("leg 2: the running holder's previous program folder is missing")
    if alive(shell) == ends:
        raise Failure(f"leg 2: the Terminal's shell {shell} {'outlived' if ends else 'ended with'} the Update")
    expected = "ended" if ends else "live"
    device = Device(port)
    listed = next((listed for listed in device.hello["terminals"] if listed["id"] == terminal), None)
    if listed is None or listed["state"] != expected:
        raise Failure(f"leg 2: the Host lists the Terminal as {listed and listed['state']}, not {expected}")
    device.control({"type": "terminal.close", "terminalId": terminal})
    device.close()
    previous_location = " beside stampede.previous" if OS != "windows" else ""
    print(f"leg 2: Stampede {candidate} is running{previous_location}, and the Terminal is {expected}", flush=True)


def gate_program():
    target = target_directory(ROOT)
    with build_environment(target, "stampede-gate-") as environment:
        for name in ("STAMPEDE_BUILD_ID", "STAMPEDE_RELEASE"):
            environment.pop(name, None)
        run("pnpm", "-C", "web", "install", "--frozen-lockfile", env=environment)
        run("pnpm", "-C", "web", "build", env=environment)
        run("cargo", "build", "--locked", "-p", "stampede", "--bin", "stampede", "--example", "minisign",
            "--features", "gate", env=environment)
    return target / "debug/stampede", target / "debug/examples/minisign"


def restores(releases, scratch):
    print("\nleg 3: a gate build restores itself after a Release that cannot start", flush=True)
    program, signer = gate_program()
    version = json.loads(subprocess.run([program, "release-info"], check=True, capture_output=True, text=True).stdout)["version"]
    staged = scratch / "gate"
    staged.mkdir()
    archive(program, staged)
    run(sys.executable, ROOT / "scripts/release_assemble.py", staged)
    run(signer, "-S", "-s", GATE_KEY, "-m", *sorted(staged.glob(f"stampede-*-{OS}.tar.gz")), staged / "release.json")
    releases.add(staged)
    releases.latest(version)
    install(releases, 3)
    reports(version, 3)

    major, minor, patch = map(int, re.match(r"(\d+)\.(\d+)\.(\d+)", version).groups())
    broken_version = f"{major}.{minor}.{patch + 1}"
    broken = scratch / "broken"
    broken.mkdir()
    exits = scratch / "exits"
    exits.write_text("#!/bin/sh\nexit 1\n")
    digest = archive(exits, broken)
    holders = json.loads((staged / "release.json").read_text())["holders"]
    entries = [{"version": broken_version, "notes": ["A Release that cannot start."]}]
    manifest = {"version": broken_version, "holders": holders, "entries": entries, "artifacts": {f"{architecture()}-{OS}": {"sha256": digest}}}
    (broken / "release.json").write_text(json.dumps(manifest, indent=2) + "\n")
    run(signer, "-S", "-s", GATE_KEY, "-m", *sorted(broken.glob(f"stampede-*-{OS}.tar.gz")), broken / "release.json")
    releases.add(broken)
    releases.latest(broken_version)

    original = PROGRAM.read_bytes()
    if update(releases, check=False).returncode == 0:
        raise Failure(f"leg 3: `stampede update` to {broken_version}, which cannot start, succeeded")
    reports(version, 3)
    if PROGRAM.read_bytes() != original:
        raise Failure(f"leg 3: {PROGRAM} is not the gate build it was before the Update")
    _, data_dir = unit()
    recorded = json.loads((data_dir / "update.json").read_text())
    if recorded.get("version") != broken_version or recorded.get("state") != "restored" or not recorded.get("failure"):
        raise Failure(f"leg 3: the Update recorded {recorded}, not a restored {broken_version} with its failure")
    print(f"leg 3: Stampede {version} is restored, and the failure is recorded: {recorded['failure']}", flush=True)


def install_work(releases, version, scratch):
    if OS not in ("macos", "windows"):
        return
    releases.latest(version)
    environment = os.environ | {"STAMPEDE_RELEASES_URL": releases.url}
    release = releases.directory / "download" / f"v{version}"
    if OS == "windows":
        environment = windows_environment() | {"STAMPEDE_RELEASES_URL": releases.url}
        destination = Path(environment["LOCALAPPDATA"]) / "Stampede Work"
        if powershell(r"Test-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Stampede Work'") == "True":
            raise Failure("refusing to replace an installed Stampede Work app")
        command = windows_shell(WINDOWS_WORKSTATION + f"\n$ErrorActionPreference = 'Stop'; Invoke-RestMethod '{releases.url}/latest/download/install-work.ps1' | Invoke-Expression")
        program = destination / "stampede.exe"
        required = [destination / name for name in ("stampede-work.exe", "conpty.dll", "OpenConsole.exe", "ConPTY-LICENSE.txt")]
        signature = release / "stampede-work-x86_64-windows.exe.minisig"
    else:
        home = scratch / "work-home"
        home.mkdir()
        environment["HOME"] = str(home)
        destination = home / "Applications" / "Stampede Work.app"
        command = ["sh", release / "install-work.sh"]
        program = destination / "Contents/MacOS/stampede"
        required = [destination / "Contents/MacOS/stampede-work"]
        signature = release / f"stampede-work-{architecture()}-macos.dmg.minisig"
    if destination.exists():
        raise Failure(f"refusing to replace {destination}")

    extension = "exe" if OS == "windows" else "tgz"
    package = release / f"stampede-work-{architecture()}-{OS}.{extension}"
    artifacts = json.loads((release / "release.json").read_text())["artifacts"]
    if OS != "windows" or os.environ.get("PUBLISH_WINDOWS") != "false":
        if artifacts[package.name]["sha256"] != hashlib.sha256(package.read_bytes()).hexdigest():
            raise Failure(f"{package.name} does not match the Work update in release.json")
    comment = (release / f"{package.name}.minisig").read_text().splitlines()[2]
    if f"version:{version}" not in comment.split("\t"):
        raise Failure(f"{package.name} signature does not include version {version}")

    original = signature.read_bytes()
    try:
        signature.write_text("invalid signature\n")
        if run(*command, env=environment, check=False, timeout=180).returncode == 0 or destination.exists():
            raise Failure("Work installer accepted an invalid signature")
    finally:
        signature.write_bytes(original)
    run(*command, env=environment, timeout=180)
    for path in [program, *required]:
        if not path.is_file():
            raise Failure(f"Work installation is missing {path}")
    info = json.loads(subprocess.run([program, "release-info"], check=True, capture_output=True, text=True).stdout)
    if info["version"] != version:
        raise Failure(f"Work bundles Stampede {info['version']}, not {version}")
    if OS == "windows":
        shortcuts = Path(environment["APPDATA"]) / "Microsoft/Windows/Start Menu/Programs"
        if not any(shortcuts.rglob("Stampede Work.lnk")):
            raise Failure("Work installer did not create a Start menu shortcut")
        uninstaller = destination / "uninstall.exe"
        run(*windows_shell(f"$p = Start-Process -FilePath '{uninstaller}' -ArgumentList '/S' -PassThru -Wait; exit $p.ExitCode"), env=environment, timeout=180)
    else:
        with (destination / "Contents/Info.plist").open("rb") as file:
            if plistlib.load(file)["CFBundleShortVersionString"] != version:
                raise Failure(f"Work app bundle version is not {version}")
        with tarfile.open(package) as update:
            for binary in [program, *required]:
                member = binary.relative_to(destination.parent).as_posix()
                if update.extractfile(member).read() != binary.read_bytes():
                    raise Failure(f"{member} differs between the Work updater and installer")
    print(f"Stampede Work {version}: installer rejects bad signatures and installs the matching Host", flush=True)


def validate(previous_files, candidate_files):
    archive_name = f"stampede-{architecture()}-{OS}.tar.gz"
    for name in ("release.json", INSTALLER, archive_name):
        if not (candidate_files / name).is_file():
            raise Failure(f"{candidate_files / name} is missing")
    if previous_files is not None:
        if not (previous_files / archive_name).is_file():
            print(f"previous Release has no {archive_name}; skipping upgrade from previous Release", flush=True)
            previous_files = None
        else:
            for name in ("release.json", INSTALLER):
                if not (previous_files / name).is_file():
                    raise Failure(f"{previous_files / name} is missing")
    return previous_files


def gate(previous_files, candidate_files, rollback):
    if candidate_files:
        previous_files = validate(previous_files, candidate_files)
    with tempfile.TemporaryDirectory(prefix="stampede-gate-") as scratch:
        scratch = Path(scratch)
        site = scratch / "site"

        class Handler(SimpleHTTPRequestHandler):
            def log_message(self, *args):
                pass

        site.mkdir()
        server = ThreadingHTTPServer(("127.0.0.1", 0), partial(Handler, directory=site))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            address = f"http://127.0.0.1:{server.server_port}"
            if candidate_files:
                published = Releases(site / "published", f"{address}/published")
                previous = published.add(previous_files) if previous_files else None
                candidate = published.add(candidate_files)
                install_work(published, candidate, scratch)
                install_and_update(published, previous, candidate, scratch)
                if OS == "windows":
                    windows_uninstall()
                else:
                    run(LINK, "uninstall", "--purge")
            if rollback:
                restores(Releases(site / "gate", f"{address}/gate"), scratch)
        finally:
            server.shutdown()
            server.server_close()
    print("\nrelease_gate: every leg passed", flush=True)


def main():
    parser = argparse.ArgumentParser(
        description="Install the previous Release, Update it to the candidate, and check that a failed Update restores. "
                    "Installs a real stampede user service: run only on a disposable computer.")
    parser.add_argument("--previous", type=Path, metavar="DIR", help="the previous Release's files, if there is one")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--rollback-only", action="store_true")
    mode.add_argument("--candidate-only", action="store_true")
    parser.add_argument("candidate", type=Path, nargs="?", metavar="DIR", help="the candidate Release's signed files")
    arguments = parser.parse_args()
    if arguments.rollback_only:
        if arguments.candidate or arguments.previous or OS == "windows":
            parser.error("--rollback-only takes no Release files and requires Linux or macOS")
    elif not arguments.candidate:
        parser.error("provide the signed candidate directory")
    if installed := installed_services():
        raise Failure(f"refusing to run: the Stampede service {', '.join(installed)} is installed here, and the gate "
                      "installs, updates and purges a real stampede user service; run it only on a disposable computer")
    gate(arguments.previous and arguments.previous.resolve(), arguments.candidate and arguments.candidate.resolve(),
         rollback=OS != "windows" and not arguments.candidate_only)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        print(f"release_gate: {error or 'interrupted'}", file=sys.stderr)
        sys.exit(1)
