"""Interleave two tenants that use the same batch numbers on different routes."""
from pathlib import Path


with Path("relay.log").open("w") as log:
    for batch in range(500, 950):
        for i, tenant in enumerate(("copper", "cedar")):
            route = (batch + i) % 2
            active, fallback = ("east", "west") if route == 0 else ("west", "east")
            queue = ("labels", "receipts")[(batch // 10 + i) % 2]
            timeout = 1000 + 10 * (batch % 100) + 5 * i
            tickets = [
                f"ticket=T-{batch}{i} approved timeout_ms={timeout}",
                f"ticket=T-{batch}{i + 2} withdrawn timeout_ms={timeout + 1000}",
            ]
            if route:
                tickets.reverse()
            print(f"dispatch tenant={tenant} batch={batch:04d}", file=log)
            print(f"active={active} fallback={fallback} queue={queue}", file=log)
            print(*tickets, sep="\n", file=log)
