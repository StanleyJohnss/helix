"""Create read-once logs. The requested samples are far from either edge."""
import gzip
import json
from pathlib import Path
import random

rng = random.Random(773)
noise = "".join(
    f"tick {i:05} replica={i % 7} health=ready capacity={i % 37} lag_ms={i % 19}\n"
    for i in range(20000)
)
feeds = Path("feeds")
feeds.mkdir()
for name, change in zip(("api", "auth", "ledger", "mail", "queue", "search"),
                        (-220, 0, 130, -107, 130, 24)):
    cold = rng.randrange(300, 800)
    log = [f"Service {name}\n", noise]
    for phase, ms in (("cold", cold), ("warm", cold + change)):
        for build, value in (("0175", ms + 100), ("0176", ms)):
            log.append(f"build {build} {phase} {name}\n")
            for lane, state, duration in (("shadow", "committed", value - 30),
                                          ("live", "draft", value + 10),
                                          ("live", "committed", value),
                                          ("live", "committed", value + 20)):
                sample = dict(id=f"{rng.randrange(1000000):08}", lane=lane, state=state, ms=duration)
                log.append(json.dumps(sample) + "\n")
            log.append("end\n")
        log.append(noise)
    data = "".join(log).encode()
    (feeds / f"{name}.gz").write_bytes(gzip.compress(data, compresslevel=1, mtime=0))
