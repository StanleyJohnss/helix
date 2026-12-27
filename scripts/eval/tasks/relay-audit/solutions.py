"""A reviewer who applies the bulletin and one who keeps the original threshold."""
import json
from pathlib import Path
import runpy


def solutions():
    rows = list(runpy.run_path(str(Path(__file__).with_name("setup.py")))["certificates"]())
    steps, holds, original = [], [], []
    for row in rows:
        args = dict(batch=row["batch"])
        if steps:
            args["previous"] = rows[len(steps) - 1]["receipt"]
        steps.append(dict(name="extensions", args=dict(op="call", server="relay",
                                                       tool="manifest", arguments=args)))
        if row["damaged"] or row["delay"] > 25:
            original.append(row["receipt"])
            holds.append(row["receipt"])
        elif row["route"] == "north" and row["delay"] > 12:
            holds.append(row["receipt"])

    def review(entries):
        summary = dict(opening=rows[0]["receipt"], closing=rows[-1]["receipt"], holds=entries)
        return [dict(steps=steps, answer=json.dumps(summary))]

    return dict(correct=review(holds), wrong=review(original), because="The hold list")
