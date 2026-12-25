from pathlib import Path
import runpy


def check(project, original, answer):
    _, ledger, total = runpy.run_path(str(Path(__file__).with_name("setup.py")))["trail"]()
    if (project / "ledger.csv").read_text().split() != ledger:
        yield "ledger.csv has other entries"
    if (project / "total.txt").read_text().strip() != str(total):
        yield "total.txt has another sum"
    yield from unchanged(project, original, files(original))
