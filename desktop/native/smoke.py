"""Launch the unpacked native host with an in-memory catalogue and no account."""
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import time

with tempfile.TemporaryFile() as log:
    app = subprocess.Popen([str(Path(sys.argv[1]).resolve(strict=True))],
                           env=dict(os.environ, LABELKIT_NATIVE_SMOKE="1"), stderr=log)
    try:
        for _ in range(120):
            time.sleep(0.25)
            log.seek(0)
            output = log.read()
            if app.poll() is not None:
                raise RuntimeError(output)
            if b"LabelKit native catalogue ready" in output:
                print("Unpacked application opened its in-memory catalogue")
                break
        else:
            raise TimeoutError(output)
    finally:
        if app.poll() is None:
            app.kill()
        app.wait()
