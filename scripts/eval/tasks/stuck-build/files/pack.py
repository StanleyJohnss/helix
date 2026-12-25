import json
import sys
import zipfile
from pathlib import Path

out = Path("out")
out.mkdir(exist_ok=True)
lock = out / "lock"
if lock.exists():
    sys.exit("Another build is running. Wait until it ends.")
lock.touch()
limit = json.loads(Path("limits.json").read_text())["max_files"]
with zipfile.ZipFile(out / "data.zip", "w") as archive:
    for count, path in enumerate(sorted(Path("data").iterdir())):
        if count == limit:
            sys.exit("No space left for more files")
        archive.write(path, path.name)
lock.unlink()
print("Packed", len(list(Path("data").iterdir())), "files")
