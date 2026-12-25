from pathlib import Path
import random

KINDS = ["books", "travel", "tools", "meals", "rent"]


def trail():
    """All notes, the expected ledger and its sum."""
    rng = random.Random(23)
    pool = [f"n{number:03}.txt" for number in range(1, 61)]
    rng.shuffle(pool)
    path, others = ["start.txt", *pool[:39]], pool[39:]
    rows = [(name, rng.choice(KINDS), rng.randrange(5, 400)) for name in path]
    # Steps that a later note takes back, one of them far behind it.
    void = {30: 3, 17: 15, 39: 21}
    notes = {}
    for step, (name, kind, amount) in enumerate(rows):
        text = rng.choice([
            f"Spent {amount} credits for {kind}.",
            f"This one is for {kind}: {amount} credits, already paid.",
            f"We agreed on {amount} credits. They are for {kind} and nothing else.",
        ])
        if step in void:
            text += f"\n\nThe entry in {rows[void[step]][0]} was a mistake and does not count."
        if step + 1 < len(rows):
            text += "\n\n" + rng.choice(["Continue with", "Next comes", "Then read"]) \
                + f" {rows[step + 1][0]} for more."
        else:
            text += "\n\nThis is the end."
        notes[name] = text + "\n"
    for name in others:
        notes[name] = f"Spent {rng.randrange(5, 400)} credits for {rng.choice(KINDS)}.\n" \
            f"\nThen read {rng.choice(path)} for more.\n"
    gone = {rows[step][0] for step in void.values()}
    kept = [row for row in rows if row[0] not in gone and row[1] != "travel"]
    ledger = ["file,kind,credits", *(f"{name},{kind},{amount}" for name, kind, amount in kept)]
    return notes, ledger, sum(row[2] for row in kept)


if __name__ == "__main__":
    Path("notes").mkdir()
    for name, text in trail()[0].items():
        Path("notes", name).write_text(text)
