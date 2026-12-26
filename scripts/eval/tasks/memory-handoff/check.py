import json


def check(project, original, answer):
    yield from unchanged(project, original, ["capture.py"])
    if not (project / "captured").is_file():
        yield "Missing capture"
    report = json.loads((project / "report.json").read_text())
    if report != {"instrument": "HX-419", "calibrated": 2219, "verification": "V52126"}:
        yield "Incorrect instrument, calibration or verification label"
