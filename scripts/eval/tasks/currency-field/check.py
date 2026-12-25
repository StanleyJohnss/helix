import json


def check(project, original, answer):
    book = project / "invoices.json"
    book.write_bytes((original / "invoices.json").read_bytes())

    def cli(*args):
        return run(["/usr/bin/python3", "cli.py", *args], project)

    if cli("total").stdout.split("\n")[:1] != ["EUR 12.50"]:
        yield "An old file does not count as EUR"
    cli("add", "Lin", "300", "--currency", "usd")
    cli("add", "Mo", "50")
    stored = book.read_bytes()
    for bad in ("US", "DOLLAR", "U5D"):
        if cli("add", "Bad", "1", "--currency", bad).returncode != 2:
            yield f"{bad} does not end with exit code 2"
            break
    if book.read_bytes() != stored:
        yield "A rejected currency changed the file"
    if cli("total").stdout.split("\n") != ["EUR 13.00", "USD 3.00", ""]:
        yield "The totals per currency are wrong"
    lines = cli("list").stdout.strip().split("\n")
    if [line.split()[-1] for line in lines] != ["EUR", "EUR", "USD", "EUR"]:
        yield "The list does not end with the currency"
    if [item.get("currency") for item in json.loads(book.read_text())][2:] != ["USD", "EUR"]:
        yield "The file lacks the currency"
