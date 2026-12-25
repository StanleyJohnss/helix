"""Run one checker. It prints a JSON list of problems, empty on a pass.

A checker defines check(project, original, answer) and yields one sentence per
problem. `original` is a fresh copy of the starting files. The functions below
are available in every checker.
"""

import json
from pathlib import Path
import runpy
import subprocess
import sys


def run(args, cwd, env=None):
    """Run the project's own code. The project may be broken, so never raise."""
    base = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=str(cwd), LANG="en_US.UTF-8",
                PYTHONDONTWRITEBYTECODE="1", GIT_CONFIG_GLOBAL="/dev/null")
    try:
        return subprocess.run([str(arg) for arg in args], cwd=cwd, env=base | (env or {}),
                              stdin=subprocess.DEVNULL, capture_output=True, text=True,
                              errors="replace", timeout=30)
    except subprocess.TimeoutExpired:
        return subprocess.CompletedProcess(args, 124, "", "Timed out")


def python(code, cwd):
    return run(["/usr/bin/python3", "-c", code], cwd)


def files(root):
    """Relative names of all files, without Git data and caches."""
    names = (path.relative_to(root) for path in root.rglob("*")
             if path.is_file() or path.is_symlink())
    return sorted(str(name) for name in names
                  if not {".git", "__pycache__"} & set(name.parts) and name.name != ".DS_Store")


def unchanged(project, original, names):
    for name in names:
        path = project / name
        if not path.is_file():
            yield f"{name} is missing"
        elif path.read_bytes() != (original / name).read_bytes():
            yield f"{name} changed"


def main():
    script, project, original = map(Path, sys.argv[1:])
    helpers = dict(run=run, python=python, files=files, unchanged=unchanged)
    check = runpy.run_path(str(script), init_globals=helpers)["check"]
    problems = []
    try:
        problems.extend(check(project, original, sys.stdin.read()))
    except Exception as error:
        # A missing or malformed result usually ends here.
        problems.append(f"{type(error).__name__}: {error}")
    print(json.dumps(problems))


if __name__ == "__main__":
    main()
