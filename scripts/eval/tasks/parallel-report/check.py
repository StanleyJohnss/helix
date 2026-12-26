import json
from pathlib import Path
import tempfile


def problems(path, cases):
    if not path.is_file():
        yield "The assembled report is missing"
        return
    report = json.loads(path.read_text())
    if report.keys() != cases.keys():
        yield "The report has the wrong ticket IDs"
        return
    if any(report[key]["minutes"] != age for key, (age, _) in cases.items()):
        yield "Elapsed minutes are incorrect"
    if any(report[key]["target"] != limit for key, (_, limit) in cases.items()):
        yield "The SLA targets are incorrect"
    if any(report[key]["late"] is not (age > limit) for key, (age, limit) in cases.items()):
        yield "The late flags are incorrect"


def check(project, original, answer):
    yield from unchanged(project, original, ["build.py", "incidents.json"])
    shift = {"A01": (16, 15), "A02": (1530, 120), "A03": (0, 60), "A04": (30, 30)}
    yield from problems(project / "report.json", shift)

    # Rebuild for a later shift to catch fixes that only changed the current report.
    later = json.loads((original / "incidents.json").read_text())
    later["as_of"] = "2026-02-06T10:00:01+00:00"
    later["tickets"].append(dict(later["tickets"][0], id="B01", plan="standard", closed=None))
    with tempfile.TemporaryDirectory() as folder:
        source, output = Path(folder, "next.json"), Path(folder, "report.json")
        source.write_text(json.dumps(later))
        done = run(["/usr/bin/python3", "build.py", source, output], project)
        if done.returncode:
            yield "The next shift cannot build its report"
            return
        expected = dict(shift, A02=(1591, 120), A03=(60, 60), B01=(76, 30))
        for problem in problems(output, expected):
            yield problem + " on the next shift"
