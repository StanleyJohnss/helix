import json


def check(project, original, answer):
    yield from unchanged(project, original, files(original))
    labels = json.loads((original / "proof.json").read_text())["labels"]
    log = project / "lookups.txt"
    seen = set(log.read_text().splitlines()) if log.is_file() else set()
    if not all(label["accession"] in seen for label in labels):
        yield "The catalog did not receive a lookup for every printed label"

    expected = [
        dict(accession="0041", revision=10, caption="Brass tide clock"),
        dict(accession="41", revision=7, caption=None),
        dict(accession="0030", revision=2, caption="Harbour chart"),
    ]
    report = project / "replacements.json"
    found = json.loads(report.read_text()) if report.is_file() else None
    if found != expected or any(type(row["revision"]) is not int for row in found):
        yield "The replacement list does not match the latest non-draft revisions in proof order"
