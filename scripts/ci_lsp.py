"""Cache verified language servers before starting the timed integration tests."""
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import tomllib


def prepare():
    root = Path(__file__).resolve().parents[1] / "crates/stampede"
    cache = Path(os.environ["STAMPEDE_LSP_CACHE"])
    cache.mkdir(parents=True, exist_ok=True)
    pins = tomllib.loads((root / "language-servers.toml").read_text())
    system = {"Darwin": "macos", "Linux": "linux"}[platform.system()]
    arch = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64"}[platform.machine()]
    for name in ("typescript", "node", "ruff"):
        pin = pins[name]
        asset = pin[f"{system}-{arch}"]
        url = asset["url"].format(version=pin["version"])
        path = cache / url.rsplit("/", 1)[1]
        if path.is_file() and hashlib.sha256(path.read_bytes()).hexdigest() == asset["sha256"]:
            continue
        subprocess.run(["curl", "-fsSL", "--retry", "4", "--retry-all-errors", "-o", path, url], check=True)
        if hashlib.sha256(path.read_bytes()).hexdigest() != asset["sha256"]:
            raise RuntimeError(f"Checksum mismatch for {url}")

    with tempfile.TemporaryDirectory() as scratch:
        for name in ("package.json", "package-lock.json"):
            shutil.copy(root / "language-servers/astro" / name, scratch)
        subprocess.run(["npm", "ci", "--ignore-scripts", "--prefer-offline", "--no-audit", "--no-fund",
                        "--cache", cache / "npm"], cwd=scratch, check=True)


if __name__ == "__main__":
    prepare()
