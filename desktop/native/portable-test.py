"""Check a development package under an isolated test-only public key."""
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile

windows = sys.platform == "win32"
platform = "windows" if windows else "linux"
files = (["LabelKit.exe", "LabelKit.dll", "LabelKit.runtimeconfig.json",
          "LabelKit.deps.json", "labelkit_native.dll"] if windows else
         ["labelkit-native", "liblabelkit_native.so"])
folder = Path(sys.argv[1])
launcher = "labelkit-launch.exe" if windows else "labelkit-launch"
assert (folder / launcher).is_file()
for entry in folder.rglob("*"):
    assert not re.search(r"electron|tauri|rune|webview|wry", entry.name, re.I), entry
    if entry.suffix == ".json":
        assert not re.search(r"\b(electron|tauri|rune|wry)\b", entry.read_text(encoding="utf-8-sig"), re.I)
version = re.search(r'^version = "([^"]+)"', Path("Cargo.toml").read_text(), re.M)[1]
with tempfile.TemporaryDirectory() as tmp:
    manifest = Path(tmp, "manifest")
    manifest.write_text(f"co.labelkit.desktop {platform} x86_64 {version}")
    archive = Path(tmp, "LabelKit.tar.gz")
    with tarfile.open(archive, "w:gz", compresslevel=1) as tar:
        tar.add(manifest, "manifest")
        for file in files:
            tar.add(folder / file, file)
    key = Path("update/tests/portable/key.txt").read_text().strip()
    subprocess.run(["cargo", "test", "--locked", "-p", "labelkit-verify", "--lib",
                    "portable_upgrade_and_rollback", "--", "--ignored"],
                   env=dict(os.environ, LABELKIT_NATIVE_UPDATE_PUBLIC_KEY=key,
                            TEST_PORTABLE_PACKAGE=str(archive)), check=True)
