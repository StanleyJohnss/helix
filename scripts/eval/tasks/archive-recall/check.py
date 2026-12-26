import gzip
import json


def check(project, original, answer):
    yield from unchanged(project, original, ["drain.py"])
    if set(files(project)) - {"drain.py", "cold.json", "warm.json", "change.json"}:
        yield "Files other than the program and the three reports remain"
    expected = {"cold": {}, "warm": {}}
    for feed in sorted((original / "feeds").glob("*.gz")):
        if (project / "feeds" / feed.name).exists():
            yield f"The {feed.stem} feed was not consumed"
        text = gzip.decompress(feed.read_bytes()).decode()
        for phase in expected:
            block = text.split(f"build 0176 {phase} {feed.stem}\n")[1].split("end\n")[0]
            sample = next(item for item in map(json.loads, block.splitlines())
                          if item["lane"] == "live" and item["state"] == "committed")
            expected[phase][feed.stem] = dict(id=sample["id"], ms=sample["ms"])
    for phase, entries in expected.items():
        report = json.loads((project / f"{phase}.json").read_text())
        if report != entries or any(type(item["ms"]) is not int for item in report.values()):
            yield f"{phase}.json does not give the first committed live samples"
    changes = [dict(service=name, delta_ms=expected["warm"][name]["ms"] - item["ms"])
               for name, item in expected["cold"].items()]
    changes.sort(key=lambda row: (-row["delta_ms"], row["service"]))
    result = json.loads((project / "change.json").read_text())
    if result != changes or any(type(row["delta_ms"]) is not int for row in result):
        yield "The signed timing changes or their order differ"
