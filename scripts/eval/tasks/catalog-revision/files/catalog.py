"""Local catalog. Each session opens its own edition."""

import json
from pathlib import Path
import sys


HISTORY = {
    "0041": [("10", "published", "Brass tide clock"), ("9", "published", "Tide clock")],
    "0217": [("6", "draft", "Pocket compass"), ("5", "published", "Survey compass")],
    "41": [("7", "withdrawn", None), ("3", "published", "Lead weight")],
    "0030": [("1", "published", "Sounding chart"), ("2", "published", "Harbour chart"),
             ("3", "draft", "Harbour depths")],
}


def tool(name, description, field, choices):
    return dict(name=name, description=description, inputSchema=dict(
        type="object", required=[field], additionalProperties=False,
        properties={field: dict(type="string", enum=list(choices))}))


OPEN = tool("open_edition", "Open an edition for this session.", "edition", ["Winter 2026"])
LOOKUP = tool("history", "Read one accession's revisions in the open edition.", "accession", HISTORY)
available = [OPEN]


def call(name, args):
    if name == "open_edition":
        available[:] = [OPEN, LOOKUP]
        return dict(edition=args["edition"], tools=["history"])
    if name == "history" and LOOKUP in available:
        accession = args["accession"]
        with Path("lookups.txt").open("a") as log:
            print(accession, file=log)
        return dict(revisions=[dict(revision=n, state=state, caption=text)
                               for n, state, text in HISTORY[accession]])
    return dict(error="Open the edition first")


for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    reply = dict(jsonrpc="2.0", id=request["id"])
    if request["method"] == "server/discover":
        info = dict(name="catalog", version="1")
        reply["result"] = dict(resultType="complete", supportedVersions=["2026-07-28"],
                               capabilities=dict(tools={}), _meta={"io.modelcontextprotocol/serverInfo": info})
    elif request["method"] == "tools/list":
        reply["result"] = dict(tools=available)
    elif request["method"] == "tools/call":
        params = request["params"]
        data = call(params["name"], params["arguments"])
        reply["result"] = dict(isError="error" in data, structuredContent=data,
                               content=[dict(type="text", text=json.dumps(data))])
    else:
        reply["error"] = dict(code=-32601, message="Unknown method")
    print(json.dumps(reply), flush=True)
