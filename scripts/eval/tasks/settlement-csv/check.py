import csv
from pathlib import Path
import shutil
import tempfile


def read(path):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        return list(csv.reader(stream, strict=True))


def statement(folder, accounts, totals):
    output = folder / "closing.csv"
    if not output.is_file():
        yield "The closing statement is missing"
        return
    rows = read(output)
    if not rows or rows[0] != ["account", "name", "currency", "posted_count", "closing"]:
        yield "The statement has the wrong header"
    if [row[:3] for row in rows[1:]] != [row[:3] for row in accounts]:
        yield "Account order, identifiers, names or currencies changed"
    if [row[3:] for row in rows[1:]] != totals:
        yield "Posted counts or closing balances are incorrect"


def check(project, original, answer):
    inputs = ["accounts.csv", "entries.csv"]
    yield from unchanged(project, original, inputs)
    accounts = read(original / "accounts.csv")[1:]
    totals = [["2", "22.00"], ["2", "-6.75"], ["3", "0.00"], ["3", "123.45"], ["0", "0.01"]]
    yield from statement(project, accounts, totals)

    # A second close must replace the existing statement and revisit past entries.
    with tempfile.TemporaryDirectory() as folder:
        copy = shutil.copytree(project, Path(folder, "ledger"))
        with (copy / "entries.csv").open("a") as stream:
            stream.write("P25,22,007,pending,12.00\nP26,2,7,posted,-7.10\nP27,1,200,posted,3.99\n")
        before = [(copy / name).read_bytes() for name in inputs]
        done = run(["/usr/bin/python3", "close.py"], copy)
        if done.returncode:
            yield "close.py failed on the next batch"
            return
        if before != [(copy / name).read_bytes() for name in inputs]:
            yield "The next close modified the input files"
        totals[0], totals[1], totals[4] = ["1", "10.00"], ["2", "-7.10"], ["1", "4.00"]
        for problem in statement(copy, accounts, totals):
            yield problem + " after new entries arrive"
