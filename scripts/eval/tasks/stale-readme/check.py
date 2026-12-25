import json


def check(project, original, answer):
    done = run(["/usr/bin/python3", "client.py", "--show"], project)
    shown = json.loads(done.stdout)
    if shown != dict(timeout_seconds=45.0, retries=3, host="api.example.org"):
        yield f"The tool uses {shown}"
    yield from unchanged(project, original, ["client.py"])
