"""Reproducible carrier certificates, including both sides of each threshold."""
import json
from pathlib import Path
import random


def certificates():
    rng = random.Random(4291)
    for batch, delay in enumerate([17, 26, 23, 12, 25, 8, 13, 11, 32, 25, 0, 12], 1):
        yield dict(batch=batch, receipt=f"R-{rng.randrange(10**7):07d}",
                   route="north" if batch % 3 == 1 else "west",
                   damaged=int(batch in (6, 11)), delay=delay)


if __name__ == "__main__":
    Path("certificates.json").write_text(json.dumps(list(certificates())))
