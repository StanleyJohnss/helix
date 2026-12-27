"""Generate both sides of the latency boundaries and shuffled candidate tickets."""
import json
from pathlib import Path
import random


def deployments():
    rng = random.Random(71)
    for number in range(1, 65):
        yield dict(zone=f"Z{number:02}", ticket=f"RC-{rng.randrange(10000, 99999)}",
                   network="coast" if number % 3 == 1 else "inland",
                   p95=rng.choice([156, 180, 181, 210, 240, 241, 307]),
                   failed=rng.choice([0, 0, 0, 1, 2]))


if __name__ == "__main__":
    Path("rollout.json").write_text(json.dumps(list(deployments()), indent=2))
