"""Drive each compiled host across launches using isolated disposable accounts."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import uuid

binary = Path(sys.argv[1]).resolve(strict=True)
identity = str(uuid.uuid4())


def environment(phase):
    env = dict(os.environ, LABELKIT_TEST_ID=identity, LABELKIT_TEST_PHASE=phase,
               TMPDIR=str(root), TEMP=str(root), TMP=str(root),
               NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
    env.pop("LABELKIT_NATIVE_SMOKE", None)
    return env


def window():
    log = root / "window.log"
    with log.open("w") as out:
        process = subprocess.Popen([str(binary)], env=environment("window"), stdout=out, stderr=out)
        try:
            subprocess.run(["swift", "window.swift", str(process.pid), str(log),
                            "Rehearsal About true"], check=True, timeout=120)
            print("Visible bundle passed light and dark focus, cancelled close, rejected submission and settings checks")
        except subprocess.SubprocessError:
            print(log.read_text(errors="replace")[-3500:], flush=True)
            raise
        finally:
            process.kill()
            process.wait()


def launch(phase, expected):
    result = subprocess.run([str(binary)], env=environment(phase), capture_output=True,
                            timeout=60, text=True)
    if result.returncode or expected not in result.stdout + result.stderr:
        raise RuntimeError(f"{phase}: {result.stderr[-1800:]}")
    print(expected)


with tempfile.TemporaryDirectory() as directory:
    root = Path(directory).resolve()
    try:
        launch("seed", "Legacy profile reopened")
        for phase in ("restore", "switch", "inspect", "signed-out"):
            if phase == "inspect" and sys.platform == "darwin":
                window()
            launch(phase, f"Verified native controls {phase}")
    finally:
        if (root / f"labelkit-rehearsal-{identity}").exists():
            launch("cleanup", "Disposable session removed")
