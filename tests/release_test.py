import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "release"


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
        self.assertIn("git push --atomic origin main v0.2.0", result.stdout)

        self.assertIn('version = "0.2.0"', (self.root / "crates/stampede/Cargo.toml").read_text())
        self.assertIn('name = "stampede"\nversion = "0.2.0"', (self.root / "Cargo.lock").read_text())
        self.assertIn('name = "axum"\nversion = "0.8.9"', (self.root / "Cargo.lock").read_text())
        self.assertEqual(json.loads((self.root / "web/package.json").read_text())["version"], "0.2.0")
        self.assertEqual((self.root / "CHANGELOG.md").read_text(), "## 0.2.0\n\n- Settings shows what changed in each Release.\n- Update no longer interrupts Codex Chats.\n")
        self.assertEqual(list((self.root / ".changeset").glob("*.md")), [])
        self.assertEqual(self.git("tag", "--points-at", "HEAD").split(), ["v0.2.0"])
        self.assertEqual(self.git("log", "-1", "--format=%s"), "Release 0.2.0\n")
        self.assertEqual(self.git("status", "--porcelain"), "?? unrelated.txt\n")


if __name__ == "__main__":
    unittest.main()
