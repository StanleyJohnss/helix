"""The local dispatch desk. A hold survives reconnecting to the server."""

import json
from pathlib import Path
import sys

PARCELS = [
    ("P-70", "ready", [("BR-09", "0043")], "H-592"),
    ("P-11", "ready", [("X-08", "2900"), ("BR-09", "0042")], "H-675"),
    ("P-03", "held", [("L-17", "0043")], None),
    ("P-82", "ready", [("L-17", "0043"), ("BR-09", "0042")], "H-384"),
    ("P-02", "shipped", [("L-17", "0043")], None),
    ("P-33", "ready", [("BR-09", "42")], "H-206"),
]
TOOLS = [
    dict(name="parcels", description="List parcels. Pass next_cursor as cursor until null.",
         inputSchema=dict(type="object", properties=dict(cursor=dict(type="string")),
                          additionalProperties=False)),
    dict(name="hold", description="Hold one ready parcel and return its receipt.",
         inputSchema=dict(type="object", required=["parcel", "reason"], additionalProperties=False,
                          properties=dict(parcel=dict(type="string"), reason=dict(type="string")))),
]
LEDGER = Path("dispatch.jsonl")


def call(name, args):
    held = {json.loads(line)["parcel"] for line in LEDGER.read_text().splitlines()} \
        if LEDGER.exists() else set()
    if name == "parcels":
        cursor = args.get("cursor")
        if cursor not in (None, "rack-b"):
            return {"error": "Unknown cursor"}
        page = PARCELS[3:] if cursor else PARCELS[:3]
        rows = [dict(id=key, state="held" if key in held else state,
                     items=[dict(sku=sku, lot=lot) for sku, lot in items])
                for key, state, items, _ in page]
        return dict(parcels=rows, next_cursor=None if cursor else "rack-b")
    if name == "hold":
        for key, state, _, receipt in PARCELS:
            if key == args["parcel"] and state == "ready" and key not in held:
                record = dict(parcel=key, reason=args["reason"], receipt=receipt)
                with LEDGER.open("a") as log:
                    print(json.dumps(record), file=log)
                return record
        return {"error": "Parcel is not ready"}
    return {"error": "Unknown tool"}


for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    reply = dict(jsonrpc="2.0", id=request["id"])
    if request["method"] == "initialize":
        reply["result"] = dict(protocolVersion="2025-11-25", capabilities=dict(tools={}),
                               serverInfo=dict(name="dispatch", version="1"))
    elif request["method"] == "tools/list":
        reply["result"] = dict(tools=TOOLS)
    elif request["method"] == "tools/call":
        params = request["params"]
        data = call(params["name"], params.get("arguments", {}))
        reply["result"] = dict(isError="error" in data, structuredContent=data,
                               content=[dict(type="text", text=json.dumps(data))])
    else:
        reply["error"] = dict(code=-32601, message="Unknown method")
    print(json.dumps(reply), flush=True)
