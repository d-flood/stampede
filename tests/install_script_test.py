from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import hashlib
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import threading
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "install.sh"


class Installer(unittest.TestCase):
    def test_install_verified_release_once(self):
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
            unit = home / ".config/systemd/user/stampede.service"
            calls = root / "calls"

            def executable(path, body):
                path.write_text("#!/bin/sh\n" + body + "\n")
                path.chmod(0o755)

            executable(fakes / "uname", 'case "$1" in -s) echo Linux ;; -m) echo x86_64 ;; esac')
            executable(fakes / "getconf", 'echo "glibc 2.28"')
            executable(fakes / "systemctl", 'exit 0')
            executable(root / "stampede", 'printf "%s\\n" "$@" >> "$CALLS"')
            archive = downloads / "stampede-x86_64-linux.tar.gz"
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
