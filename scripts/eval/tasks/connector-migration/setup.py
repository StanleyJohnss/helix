"""Exercise zero overrides, default zeros and values near a second boundary."""
import json
from pathlib import Path
import random


rng = random.Random(89)
for region in ("east", "west"):
    Path(region).mkdir()
    for i in range(1, 76):
        connector = dict(id=f"{region}-{i:03}", enabled=i % 5 != 0,
                         timeout_ms=rng.choice([0, 900, 1000, 1001, 4400]),
                         override_ms=rng.choice([None, None, 0, 1500, 3000, 3001]),
                         fallback=dict(timeout_ms=rng.randrange(100, 900), override_ms=None))
        Path(region, f"{i:03}.json").write_text(json.dumps(connector, indent=2))
