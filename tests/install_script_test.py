from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import threading
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "install.sh"


class Installer(unittest.TestCase):
    def _run_platform_test(self, *, os_name, arch, uname_m, archive_name, service_file, setup_fakes):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            downloads = root / "latest/download"
            downloads.mkdir(parents=True)
            fakes = root / "bin"
            fakes.mkdir()
            home = root / "home"
            home.mkdir()
            program = home / ".local/lib/stampede/stampede"
            link = home / ".local/bin/stampede"
            unit = home / service_file
            calls = root / "calls"

            def executable(path, body):
                path.write_text("#!/bin/sh\n" + body + "\n")
                path.chmod(0o755)

            executable(fakes / "uname", f'case "$1" in -s) echo {os_name} ;; -m) echo {uname_m} ;; esac')
            setup_fakes(fakes, executable)
            executable(root / "stampede", 'printf "%s\\n" "$@" >> "$CALLS"')
            archive = downloads / archive_name
            with tarfile.open(archive, "w:gz") as tar:
                tar.add(root / "stampede", arcname="stampede")
            checksum = archive.with_suffix(".gz.sha256")

            class Handler(SimpleHTTPRequestHandler):
                def log_message(self, *args):
                    pass

            server = ThreadingHTTPServer(("127.0.0.1", 0), partial(Handler, directory=root))
            thread = threading.Thread(target=server.serve_forever)
            thread.start()
            try:
                env = dict(os.environ, HOME=str(home), PATH=f"{fakes}:{os.environ['PATH']}",
                           CALLS=str(calls), STAMPEDE_RELEASES_URL=f"http://127.0.0.1:{server.server_port}")

                def install():
                    return subprocess.run(["sh", "-s", "--", "--local-only"], input=SCRIPT.read_text(),
                                          env=env, capture_output=True, text=True)

                checksum.write_text(f"{'0' * 64}  {archive.name}\n")
                result = install()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("checksum does not match", result.stderr)
                self.assertFalse((home / ".local").exists())
                self.assertFalse(calls.exists())

                checksum.write_text(f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n")
                result = install()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(program.read_bytes(), (root / "stampede").read_bytes())
                self.assertEqual(link.readlink(), program)
                self.assertEqual(calls.read_text(), "install\n--local-only\n")

                unit.parent.mkdir(parents=True)
                unit.write_text("existing unit")
                program.write_text("running program")
                result = install()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("stampede update", result.stderr)
                self.assertEqual(program.read_text(), "running program")
                self.assertEqual(unit.read_text(), "existing unit")
                self.assertEqual(link.readlink(), program)
                self.assertEqual(calls.read_text(), "install\n--local-only\n")
            finally:
                server.shutdown()
                server.server_close()
                thread.join()

    def test_install_verified_release_once_on_linux(self):
        def setup_fakes(fakes, executable):
            executable(fakes / "getconf", 'echo "glibc 2.28"')
            executable(fakes / "systemctl", 'exit 0')
            if not shutil.which("sha256sum"):
                executable(fakes / "sha256sum", 'exec shasum -a 256 "$@"')

        self._run_platform_test(
            os_name="Linux",
            arch="x86_64",
            uname_m="x86_64",
            archive_name="stampede-x86_64-linux.tar.gz",
            service_file=".config/systemd/user/stampede.service",
            setup_fakes=setup_fakes,
        )

    def test_install_verified_release_once_on_macos(self):
        def setup_fakes(fakes, executable):
            executable(fakes / "sw_vers", 'echo "15.2"')
            executable(fakes / "launchctl", 'case "$1:$2" in print:gui/*/*) exit 113 ;; print:gui/*) exit 0 ;; *) exit 0 ;; esac')
            if not shutil.which("shasum"):
                executable(fakes / "shasum", 'shift 2; exec sha256sum "$@"')

        self._run_platform_test(
            os_name="Darwin",
            arch="aarch64",
            uname_m="arm64",
            archive_name="stampede-aarch64-macos.tar.gz",
            service_file="Library/LaunchAgents/io.github.d-flood.stampede.plist",
            setup_fakes=setup_fakes,
        )
