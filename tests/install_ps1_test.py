from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import hashlib
import os
from pathlib import Path
import subprocess
import shutil
import tarfile
import tempfile
import threading
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "install.ps1"
ARCHIVE = "stampede-x86_64-windows.tar.gz"


@unittest.skipUnless(os.name == "nt", "Windows installer")
class Installer(unittest.TestCase):
    def test_verified_release_and_platform_requirements(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            downloads = root / "latest/download"
            downloads.mkdir(parents=True)
            local = root / "local"
            calls = root / "calls"
            shutil.copyfile(SCRIPT, downloads / "install.ps1")
            fake = root / "stampede.exe"
            environment = {k: v for k, v in os.environ.items() if k.lower() != "psmodulepath"}
            compiler = root / "compile.ps1"
            compiler.write_text(r"""
                Add-Type -OutputAssembly $env:FAKE -OutputType ConsoleApplication -TypeDefinition @'
                using System;
                using System.IO;
                public class Stampede {
                    public static void Main(string[] args) {
                        if (args[0] == "release-info") {
                            Console.WriteLine("{\"version\":\"1.2.3\"}");
                        } else {
                            File.WriteAllLines(Environment.GetEnvironmentVariable("CALLS"), args);
                            Console.WriteLine("Local: http://127.0.0.1:4580");
                            Console.WriteLine("Tailnet: https://stampede.example:8443");
                        }
                    }
                }
'@
                """)
            subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", str(compiler)],
                           env=environment | {"FAKE": str(fake)}, check=True)
            archive = downloads / ARCHIVE
            with tarfile.open(archive, "w:gz") as tar:
                tar.add(fake, arcname=fake.name)
                for name in ("conpty.dll", "OpenConsole.exe", "ConPTY-LICENSE.txt", "Monty-LICENSE.txt"):
                    file = root / name
                    file.write_text(name)
                    tar.add(file, arcname=name)
            checksum = downloads / f"{ARCHIVE}.sha256"

            class Handler(SimpleHTTPRequestHandler):
                extensions_map = {**SimpleHTTPRequestHandler.extensions_map, ".ps1": "text/plain"}

                def log_message(self, *args):
                    pass

            server = ThreadingHTTPServer(("127.0.0.1", 0), partial(Handler, directory=root))
            thread = threading.Thread(target=server.serve_forever)
            thread.start()
            try:
                url = f"http://127.0.0.1:{server.server_port}"

                def install(shell, *, build=26100, product=1, arch=9):
                    command = f"""
                        function Get-CimInstance($ClassName) {{
                            if ($ClassName -eq 'Win32_OperatingSystem') {{
                                [pscustomobject]@{{ BuildNumber = {build}; ProductType = {product} }}
                            }} else {{ [pscustomobject]@{{ Architecture = {arch} }} }}
                        }}
                        function Get-ScheduledTask {{}}
                        $oldPath = [Environment]::GetEnvironmentVariable('Path', 'User')
                        try {{
                            irm '{url}/latest/download/install.ps1' | iex
                        }} finally {{
                            [Environment]::SetEnvironmentVariable('Path', $oldPath, 'User')
                        }}
                    """
                    runner = root / "test.ps1"
                    runner.write_text(command)
                    return subprocess.run([shell, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", str(runner)],
                                          env=environment | {"LOCALAPPDATA": str(local), "CALLS": str(calls),
                                                            "STAMPEDE_RELEASES_URL": url, "STAMPEDE_RELEASE_VERSION": ""},
                                          capture_output=True, text=True)

                for shell in ("powershell.exe", "pwsh.exe"):
                    with self.subTest(shell=shell):
                        for args, message in [({"build": 19045}, "Windows 11"),
                                              ({"product": 3}, "Windows 11"),
                                              ({"arch": 12}, "x64 Windows")]:
                            result = install(shell, **args)
                            self.assertNotEqual(result.returncode, 0)
                            self.assertIn(message, result.stderr)
                            self.assertFalse(local.exists())

                        checksum.write_text(f"{'0' * 64}  {ARCHIVE}\n")
                        result = install(shell)
                        self.assertNotEqual(result.returncode, 0)
                        self.assertIn("checksum does not match", result.stderr)
                        self.assertFalse(local.exists())
                        self.assertFalse(calls.exists())

                        checksum.write_text(f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {ARCHIVE}\n")
                        result = install(shell)
                        self.assertEqual(result.returncode, 0, result.stderr)
                        program = local / "stampede/program/1.2.3"
                        self.assertEqual((program / "stampede.exe").read_bytes(), fake.read_bytes())
                        self.assertEqual({p.name for p in program.iterdir()},
                                         {"stampede.exe", "conpty.dll", "OpenConsole.exe", "ConPTY-LICENSE.txt", "Monty-LICENSE.txt"})
                        self.assertEqual(calls.read_text().splitlines(), ["install"])
                        self.assertIn("Local: http://127.0.0.1:4580", result.stdout)
                        self.assertIn("Tailnet: https://stampede.example:8443", result.stdout)
                        shutil.rmtree(local)
                        calls.unlink()
            finally:
                server.shutdown()
                server.server_close()
                thread.join()
