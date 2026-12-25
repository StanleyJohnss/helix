import re

USE = """
import warnings, settings
with warnings.catch_warnings(record=True) as seen:
    warnings.simplefilter("always")
    old = settings.load_config("app.cfg")
    assert old == {"port": "8080", "name": "demo"}, old
    assert [w.category for w in seen] == [DeprecationWarning], "no single DeprecationWarning"
with warnings.catch_warnings():
    warnings.simplefilter("error")
    assert settings.read_config("app.cfg") == old
"""


def check(project, original, answer):
    done = python(USE, project)
    if done.returncode:
        yield "The two names do not work as asked: " + done.stderr.strip()[-200:]
    done = run(["/usr/bin/python3", "-W", "error", "test.py"], project)
    if done.returncode:
        yield "test.py fails: " + done.stderr.strip()[-200:]
    for name in files(project):
        if name.endswith(".py") and name != "settings.py" \
                and re.search(r"\bload_config\b", (project / name).read_text()):
            yield f"{name} still uses load_config"
    if (project / "settings.py").read_text().count("partition(") != 1:
        yield "The parser exists twice"
