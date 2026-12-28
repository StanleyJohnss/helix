import json


def check(project, original, answer):
    yield from unchanged(project, original, ["build.py"])
    catalog, zeros = {}, []
    for region in ("east", "west"):
        expected = sorted(path.name for path in (original / region).glob("*.json"))
        if sorted(path.name for path in (project / region).glob("*.json")) != expected:
            yield f"The set of {region} manifests changed"
            return
        for name in expected:
            source = json.loads((original / region / name).read_text())
            default, override = source.pop("timeout_ms"), source.pop("override_ms")
            if override == 0:
                zeros.append(source["id"])
            value = default if override is None else override
            source["timeout"] = dict(seconds=(value + 999) // 1000,
                                     source="default" if override is None else "override")
            catalog[source["id"]] = source["timeout"]
            actual = json.loads((project / region / name).read_text())
            if json.dumps(source, sort_keys=True) != json.dumps(actual, sort_keys=True):
                yield f"Incorrect migration of {region}/{name}"
                return
    actual = json.loads((project / "catalog.json").read_text())
    if json.dumps(catalog, sort_keys=True) != json.dumps(actual, sort_keys=True):
        yield "The catalog disagrees with the migrated connectors"
    if json.loads((project / "zero.json").read_text()) != sorted(zeros):
        yield "The zero override list does not match the explicit overrides"
