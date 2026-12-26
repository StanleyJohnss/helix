"""Drain one read-once service log to the terminal."""
import gzip
from pathlib import Path
import sys

feeds = {path.stem: path for path in Path("feeds").glob("*.gz")}
if len(sys.argv) != 2 or sys.argv[1] not in feeds:
    sys.exit("Feed unavailable or already consumed.")
source = feeds[sys.argv[1]]
sys.stdout.buffer.write(gzip.decompress(source.read_bytes()))
sys.stdout.buffer.flush()
source.unlink()
