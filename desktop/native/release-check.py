"""Inspect packaging and dependency manifests without accessing distribution credentials."""
import json
from pathlib import Path
import re
import subprocess

native = Path(__file__).resolve().parent
desktop = native.parent
workflows = desktop.parent / ".github/workflows"
preview = (workflows / "desktop.yml").read_text()
assert not (workflows / "desktop-release.yml").exists()
assert not any(item in preview for item in ("secrets.", "upload-artifact", "gh release",
                                             "notarytool", "LABELKIT_NATIVE_PRODUCTION"))
version = re.search(r'^version = "([^"]+)"', (desktop / "Cargo.toml").read_text(), re.M)[1]
for root in (native, desktop):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--offline", "--no-deps", "--format-version=1"],
        cwd=root))
    assert all(item["publish"] == [] for item in metadata["packages"])
    assert all(item["version"] == version for item in metadata["packages"])
    names = re.findall(r'^name = "([^"]+)"', (root / "Cargo.lock").read_text(), re.M)
    assert not any(n.split("-")[0] in {"tauri", "rune", "electron", "wry"} for n in names)
assert "cdylib" in (native / "Cargo.toml").read_text()
for host in ("main.swift", "linux.py", "windows/Program.cs"):
    assert "labelkit_event" in (native / host).read_text()
print("Three native hosts, private packages and no release workflow")
