"""Inspect packaging and dependency manifests without accessing distribution credentials."""
import json
from pathlib import Path
import re
import subprocess
import sys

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

forbidden = re.compile(r"(?<![a-z0-9_])(electron|rune|tauri|wry)(?![a-z0-9_])", re.I)
repo = desktop.parent
for file in [*workflows.glob("*.y*ml"), repo / "pnpm-lock.yaml", repo / "pnpm-workspace.yaml",
             repo / "package.json", *repo.glob("packages/*/package.json"),
             *native.glob("*.sh"), *native.glob("*.ps1"), *native.glob("*.plist"),
             *native.glob("windows/*.csproj"), desktop / "Cargo.toml", *desktop.glob("*/Cargo.toml"), native / "update/Cargo.toml"]:
    assert not forbidden.search(file.read_text()), f"Retired framework in {file}"
print("Checked active workflows, package manifests, web lock and desktop build scripts")

if len(sys.argv) > 1:
    app, libraries = map(Path, sys.argv[1:])
    assert app.is_dir() and libraries.is_file()
    for entry in app.rglob("*"):
        assert not forbidden.search(str(entry.relative_to(app))), entry
    for line in libraries.read_text().splitlines()[1:]:
        assert not forbidden.search(line), line
        assert "WebKit.framework" not in line, line
    print("Inspected signed app paths and linked libraries")
