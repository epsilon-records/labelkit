"""Check the retained desktop command inventory against actual Rust call sites."""
from pathlib import Path
import re

root = Path(__file__).resolve().parent
commands = set((root / "commands.txt").read_text().splitlines())
assert len(commands) >= 73, "The original desktop command inventory is incomplete"
native = "\n".join((root / "src" / file).read_text() for file in ("actions.rs", "transfers.rs", "campaign.rs"))
calls = set(re.findall(r"\b(\w+)\s*\(", native))
definitions = "\n".join(p.read_text() for p in (root / "src").glob("*.rs"))
handlers = set(re.findall(r"\bfn (\w+)\s*\(", definitions))
missing = commands - (calls & handlers)
print(f"{len(commands - missing)}/{len(commands)} desktop commands defined and called")
if missing:
    raise SystemExit(f"Unmapped desktop commands: {sorted(missing)}")
