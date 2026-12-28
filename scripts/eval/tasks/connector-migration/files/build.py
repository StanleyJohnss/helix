"""Compile both regions into the local release catalog."""
import json
from pathlib import Path


catalog = {}
for region in ("east", "west"):
    for path in sorted(Path(region).glob("*.json")):
        spec = json.loads(path.read_text())
        key = spec["id"]
        if key in catalog:
            raise SystemExit(f"Conflicting definition of {key} at {path}")
        catalog[key] = spec["timeout"]
        print(f"Compiled {key} from {path} with timeout {spec['timeout']}")
Path("catalog.json").write_text(json.dumps(catalog, indent=2))
print("Connectors published:", len(catalog))
