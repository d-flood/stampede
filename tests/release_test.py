import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tarfile
import sys
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().parents[1] / "release"
sys.path.insert(0, str(SCRIPT.parent / "scripts"))
import release_build
import release_assemble


class Release(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        shutil.copy2(SCRIPT, self.root / "release")
        files = {
            "crates/stampede/Cargo.toml": '[package]\nname = "stampede"\nversion = "0.1.4"\n\n[dependencies]\naxum = { version = "0.8.9" }\n',
            "Cargo.lock": '[[package]]\nname = "axum"\nversion = "0.8.9"\n\n[[package]]\nname = "stampede"\nversion = "0.1.4"\n',
            "web/package.json": '{\n  "name": "web",\n  "version": "0.1.4",\n  "dependencies": { "x": "1.0.0" }\n}\n',
            ".changeset/fix.md": "---\nbump: patch\n---\n\nUpdate no longer interrupts Codex Chats.\n",
            ".changeset/feature.md": "---\nbump: minor\n---\n\nSettings shows what changed\nin each Release.\n",
        }
        for name, text in files.items():
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            (self.root / name).write_text(text)
        identity = dict(GIT_AUTHOR_NAME="check", GIT_AUTHOR_EMAIL="check@example.invalid", GIT_COMMITTER_NAME="check", GIT_COMMITTER_EMAIL="check@example.invalid")
        self.environment = {**os.environ, **identity, "GIT_CONFIG_GLOBAL": os.devnull}
        self.git("init", "-b", "main")
        self.git("add", ".")
        self.git("commit", "-m", "Start")

    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.root, env=self.environment, check=True, capture_output=True, text=True).stdout

    def test_release_takes_the_highest_bump_and_tags_main(self):
        (self.root / "unrelated.txt").write_text("another agent's work")
        result = subprocess.run([str(self.root / "release")], cwd=self.root, env=self.environment, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)

        self.assertIn('version = "0.2.0"', (self.root / "crates/stampede/Cargo.toml").read_text())
        self.assertIn('name = "stampede"\nversion = "0.2.0"', (self.root / "Cargo.lock").read_text())
        self.assertIn('name = "axum"\nversion = "0.8.9"', (self.root / "Cargo.lock").read_text())
        self.assertEqual(json.loads((self.root / "web/package.json").read_text())["version"], "0.2.0")
        self.assertEqual((self.root / "CHANGELOG.md").read_text(), "## 0.2.0\n\n- Settings shows what changed in each Release.\n- Update no longer interrupts Codex Chats.\n")
        self.assertEqual(list((self.root / ".changeset").glob("*.md")), [])
        self.assertEqual(self.git("tag", "--points-at", "HEAD").split(), ["v0.2.0"])
        self.assertEqual(self.git("log", "-1", "--format=%s"), "Release 0.2.0\n")
        self.assertEqual(self.git("status", "--porcelain"), "?? unrelated.txt\n")

    def test_publishing_a_checked_commit_preserves_later_changesets(self):
        base = self.git("rev-parse", "HEAD").strip()
        remote = self.root / "remote.git"
        self.git("clone", "--bare", ".", str(remote))
        self.git("remote", "add", "origin", str(remote))
        subprocess.run([str(self.root / "release")], cwd=self.root, env=self.environment, check=True)
        release = self.git("rev-parse", "HEAD").strip()
        bundle = self.root / "release.bundle"
        self.git("bundle", "create", str(bundle), "^" + base, "refs/tags/v0.2.0")
        other = self.root / "other"
        self.git("clone", str(remote), str(other))
        (other / ".changeset/later.md").write_text("---\nbump: patch\n---\nLater.\n")
        self.git("-C", str(other), "add", ".changeset/later.md")
        self.git("-C", str(other), "commit", "-m", "Later")
        self.git("-C", str(other), "push", "origin", "main")
        newer = self.git("-C", str(other), "rev-parse", "HEAD").strip()
        publish = [str(SCRIPT.parent / "scripts/release_push"), str(bundle), "v0.2.0", base, release]
        subprocess.run(publish, cwd=other, env=self.environment, check=True)
        self.assertEqual(self.git("--git-dir", str(remote), "rev-parse", "v0.2.0^{commit}").strip(), release)
        self.assertEqual(self.git("--git-dir", str(remote), "log", "-1", "--format=%P", "main").split(), [newer, release])
        self.assertEqual(self.git("--git-dir", str(remote), "ls-tree", "-r", "--name-only", "main", ".changeset").split(), [".changeset/later.md"])
        published = self.git("--git-dir", str(remote), "show-ref")
        subprocess.run(publish, cwd=other, env=self.environment, check=True)
        self.assertEqual(self.git("--git-dir", str(remote), "show-ref"), published)


class ReleaseArchive(unittest.TestCase):
    def test_windows_archive_and_manifest(self):
        with tempfile.TemporaryDirectory() as scratch:
            target = Path(scratch) / "target"
            program = target / "x86_64-pc-windows-msvc/release"
            program.mkdir(parents=True)
            for name in ("stampede.exe", "conpty.dll", "OpenConsole.exe"):
                (program / name).write_text(name)
            verifier = program / "verify_release.exe"
            verifier.write_text("verifier")
            out = Path(scratch) / "out"
            with patch.object(release_build, "operating_system", return_value="windows"), \
                 patch.object(release_build, "architecture", return_value="x86_64"), \
                 patch.object(release_build, "target_directory", return_value=target), \
                 patch.object(release_build, "run", return_value=subprocess.CompletedProcess([], 0, stdout="commit")) as run, \
                 patch.object(release_build, "fetch"), patch.object(release_build, "check"):
                release_build.build(out, work=True)
            host_build, = [call.args for call in run.call_args_list if "-p" in call.args and "stampede" in call.args]
            self.assertNotIn("--example", host_build)
            verifier_build, = [call.args for call in run.call_args_list if "-p" in call.args and "stampede-verify" in call.args]
            self.assertIn("verify_release", verifier_build)
            archive = out / "stampede-x86_64-windows.tar.gz"
            with tarfile.open(archive) as tar:
                self.assertEqual(set(tar.getnames()), {"stampede.exe", "conpty.dll", "OpenConsole.exe", "ConPTY-LICENSE.txt", "Monty-LICENSE.txt"})
                self.assertEqual(tar.extractfile("Monty-LICENSE.txt").read(),
                                 (SCRIPT.parent / "licenses/Monty.txt").read_bytes())
                self.assertEqual(tar.extractfile("ConPTY-LICENSE.txt").read(),
                                 (SCRIPT.parent / "licenses/ConPTY.txt").read_bytes())
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            self.assertEqual((out / (archive.name + ".sha256")).read_text().split()[0], digest)

            native = out / "stampede-x86_64-linux.tar.gz"
            with tarfile.open(native, "w:gz") as tar:
                tar.add(program / "stampede.exe", arcname="stampede")
            (out / (native.name + ".sha256")).write_text(hashlib.sha256(native.read_bytes()).hexdigest())
            (out / "stampede-work-x86_64-windows.exe").write_bytes(b"installer")
            with patch.object(release_assemble, "operating_system", return_value="linux"), \
                 patch.object(release_assemble, "architecture", return_value="x86_64"), \
                 patch.object(release_assemble.subprocess, "run", side_effect=[
                     subprocess.CompletedProcess([], 0, stdout='{"version":"1.2.3","holders":[]}'),
                     subprocess.CompletedProcess([], 0, stdout="[]")]):
                release_assemble.assemble(out)
            artifacts = json.loads((out / "release.json").read_text())["artifacts"]
            self.assertEqual(set(artifacts), {"x86_64-linux", "x86_64-windows"})
            self.assertEqual(artifacts["x86_64-windows"], {"sha256": digest})
            self.assertEqual((out / "install.ps1").read_bytes(), (SCRIPT.parent / "install.ps1").read_bytes())
            self.assertEqual((out / "stampede-verify-x86_64-windows.exe").read_bytes(), verifier.read_bytes())
            work = (out / "install-work.ps1").read_text()
            self.assertIn(hashlib.sha256(verifier.read_bytes()).hexdigest(), work)
            self.assertIn("/download/v1.2.3", work)
            self.assertNotRegex(work, r"@[A-Z0-9_]+@")


if __name__ == "__main__":
    unittest.main()
