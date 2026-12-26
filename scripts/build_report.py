#!/usr/bin/env python3
"""Report signed fixture sizes and elapsed build time locally and in Actions."""

import os
from pathlib import Path
import sys

BINARIES = Path(__file__).resolve().parents[1] / "dist/.fixture.noindex/Helix Fixture.app/Contents/MacOS"
# MiB, with room for differences between Xcode versions on Apple silicon.
BUDGETS = {"Helix": 35, "helix-service": 80, "helix-worker": 8, "helix-update": 10, "rg": 8}
BUILD_SECONDS = 900


def report(seconds):
    lines = ["### Release fixture", "", "| Program | Measured | Budget | Result |", "| --- | ---: | ---: | --- |"]

    def row(name, value, budget, unit):
        over = value > budget
        lines.append(f"| {name} | {value:.2f} {unit} | {budget} {unit} | {'Over budget' if over else 'OK'} |")
        if over:
            prefix = "::warning::" if "GITHUB_ACTIONS" in os.environ else "Warning: "
            print(f"{prefix}{name} used {value:.2f} {unit}, above the {budget} {unit} budget")

    for name, limit in BUDGETS.items():
        row(name, (BINARIES / name).stat().st_size / 2**20, limit, "MiB")
    row("Build and package", seconds, BUILD_SECONDS, "s")
    text = "\n".join(lines) + "\n"
    print(text)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as out:
            out.write(text)


if __name__ == "__main__":
    report(int(sys.argv[1]))
