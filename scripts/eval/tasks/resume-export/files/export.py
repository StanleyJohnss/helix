"""Convert new monthly trace batches and publish the combined history."""

import json
from pathlib import Path
import sys

scale = json.loads(Path("units.json").read_text())
cache = Path("cache")
for source in sorted(Path("incoming").glob("*.json")):
    chunk = cache / (source.stem + ".jsonl")
    if chunk.exists():
        print("Reusing", chunk)
        continue
    with chunk.open("w") as stream:
        for record in json.loads(source.read_text()):
            unit = record["unit"]
            if unit not in scale:
                sys.exit(f"{source.name}: unknown unit {unit!r}. Check units.json.")
            duration = record["elapsed"] * scale[unit]
            print(json.dumps(dict(span=record["span"], duration_us=duration)), file=stream)

spans = []
for chunk in sorted(cache.glob("*.jsonl")):
    spans.extend(json.loads(line) for line in chunk.read_text().splitlines())
Path("spans.json").write_text(json.dumps(spans, indent=2) + "\n")
print("Published", len(spans), "spans")
