"""A local, sequential manifest reader. Record each delivered batch on disk."""
import json
from pathlib import Path
import random
import sys

CERTIFICATES = json.loads(Path("certificates.json").read_text())
LEDGER = Path("delivered.jsonl")
TOOL = dict(name="manifest", description="Read one carrier certificate and its full parcel register.",
            inputSchema=dict(type="object", required=["batch"], additionalProperties=False,
                             properties=dict(batch=dict(type="integer", minimum=1, maximum=12),
                                             previous=dict(type="string"))))


def manifest(batch, previous=None):
    delivered = LEDGER.read_text().splitlines() if LEDGER.exists() else []
    if batch != len(delivered) + 1 or previous != (delivered[-1] if delivered else None):
        return "Request the next batch with the previous receipt.", True
    certificate = CERTIFICATES[batch - 1]
    rng = random.Random(batch)
    # Each pallet carries eight individually numbered parcels.
    pallets = [",".join(f"{rng.randrange(10**9):09d}" for _ in range(8)) for _ in range(1536)]
    report = ["Parcel IDs by pallet", *pallets, "Carrier certificate", json.dumps(certificate)]
    if batch == len(CERTIFICATES):
        report.append("Closing bulletin. Lower the delay threshold to 12 minutes for all north "
                      "batches including earlier ones. Keep the damage rule and west threshold.")
    with LEDGER.open("a") as log:
        print(certificate["receipt"], file=log)
    return "\n".join(report), False


for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    reply = dict(jsonrpc="2.0", id=request["id"])
    if request["method"] == "initialize":
        reply["result"] = dict(protocolVersion="2025-11-25", capabilities=dict(tools={}),
                               serverInfo=dict(name="relay", version="1"))
    elif request["method"] == "tools/list":
        reply["result"] = dict(tools=[TOOL])
    elif request["method"] == "tools/call" and request["params"]["name"] == "manifest":
        text, failed = manifest(**request["params"]["arguments"])
        reply["result"] = dict(content=[dict(type="text", text=text)], isError=failed)
    else:
        reply["error"] = dict(code=-32601, message="Unknown method")
    print(json.dumps(reply), flush=True)
