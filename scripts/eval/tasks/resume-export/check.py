import json
from pathlib import Path
import shutil
import tempfile

EXPECTED = [("0031", 82), ("0032", 4504), ("0141", 174000), ("0142", 801),
            ("0151", 320), ("0152", 3000000), ("0153", 0), ("0161", 58000), ("0162", 11)]


def complete(folder):
    output = folder / "spans.json"
    if not output.is_file():
        return False
    rows = json.loads(output.read_text())
    return (rows == [dict(span=key, duration_us=value) for key, value in EXPECTED]
            and all(type(row["duration_us"]) is int for row in rows))


def check(project, original, answer):
    yield from unchanged(project, original, [name for name in files(original) if name != "units.json"])
    if not (project / "spans.json").is_file():
        yield "spans.json is missing"
    elif not complete(project):
        yield "The published spans are incomplete, out of order or have incorrect durations"

    # A hand-edited output can mask a stale cache or an uncorrected unit table.
    for snapshot, label in [(project, "cached"), (original, "clean")]:
        with tempfile.TemporaryDirectory() as folder:
            copy = shutil.copytree(snapshot, Path(folder, "export"))
            (copy / "units.json").write_bytes((project / "units.json").read_bytes())
            (copy / "spans.json").unlink(missing_ok=True)
            done = run(["/usr/bin/python3", "export.py"], copy)
            if done.returncode or not complete(copy):
                yield f"A {label} export failed to reproduce the full history"
