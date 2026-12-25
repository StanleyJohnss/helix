from pathlib import Path

Path("data").mkdir()
for number in range(1, 27):
    Path("data", f"part-{number:02}.txt").write_text(f"Part {number}\n" * number)
