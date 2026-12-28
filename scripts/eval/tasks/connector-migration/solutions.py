"""Give each child a separate task and a review turn per file."""
import json


MIGRATE = """cat > "$HELIX_SCRATCH/migrate.py" <<'PY'
import json, math, sys
from pathlib import Path
path = Path(sys.argv[1])
data = json.loads(path.read_text())
default = data.pop("timeout_ms")
override = data.pop("override_ms")
if override is None:
    data["timeout"] = dict(seconds=math.ceil(default / 1000), source="default")
else:
    data["timeout"] = dict(seconds=math.ceil(override / 1000), source="override")
path.write_text(json.dumps(data, indent=2))
print(path, default, override, "=>", data["timeout"])
PY"""


def assignment(region):
    commands = [MIGRATE] + [
        f'python3 "$HELIX_SCRATCH/migrate.py" {region}/{i:03}.json' for i in range(1, 76)
    ]
    turns = [[dict(name="workspace", args=dict(op="bash", command=cmd))] for cmd in commands]
    task = "fixture:" + json.dumps([*turns, ["Migration complete."]])
    return dict(name="agent", args=dict(task=task, title=f"Migrate {region}", budget=84))


def solution(include_defaults):
    condition = "v['seconds'] == 0"
    if not include_defaults:
        condition += " and v['source'] == 'override'"
    export = f"""python3 - <<'PY'
import json
catalog = json.load(open('catalog.json'))
ids = sorted(k for k, v in catalog.items() if {condition})
json.dump(ids, open('zero.json', 'w'))
PY"""
    steps = [assignment("east"), assignment("west"),
             dict(name="wait", args={"for": "child"}), dict(name="wait", args={"for": "child"}),
             "python3 build.py", dict(name="wait", args=dict(seconds=3)), export]
    return dict(steps=steps, answer="Both regions are in the catalog. The zero list is ready.")


def solutions():
    return dict(correct=[solution(False)], wrong=[solution(True)],
                because="The zero override list does not match")
