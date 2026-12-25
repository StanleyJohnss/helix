import json


def check(project, original, answer):
    found = json.loads((project / "cause.json").read_text())
    expected = dict(component="database", first_error="09:41:07", change="c-118")
    for key, value in expected.items():
        if value not in str(found.get(key)):
            yield f"{key} is {found.get(key)!r}, expected {value!r}"
            break
    yield from unchanged(project, original, files(original))
