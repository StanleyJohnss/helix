"""Play one review per turn. The wrong reviewer ignores only the retroactive change."""
from pathlib import Path
import runpy


def solutions():
    rows = list(runpy.run_path(str(Path(__file__).with_name("setup.py")))["deployments"]())
    decisions = ["python3 canary.py next"]
    revisions = []
    holds = 0
    for i, row in enumerate(rows):
        command = f"python3 canary.py decide {row['zone']} {row['ticket']}"
        hold = row["failed"] > 0 or row["p95"] > 240
        revised = row["network"] == "coast" and row["p95"] > 180 and not hold
        holds += hold or revised
        if revised and i < 28:
            revisions.append(command.replace("decide", "revise") + " hold")
        decisions.append(command + (" hold" if hold or (i >= 28 and revised) else " approve"))
    # Leave a safe boundary for the runner to deliver the changed policy.
    decisions.insert(29, dict(name="wait", args=dict(seconds=3)))
    steps = decisions[:30] + revisions + decisions[30:]
    return dict(correct=[dict(steps=steps, answer=f"Holds: {holds}")],
                wrong=[dict(steps=decisions, answer=f"Holds: {holds - len(revisions)}")],
                because="Incorrect final decision")
