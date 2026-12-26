#!/usr/bin/env python3
"""Write the licenses of all crates linked into a program.

Usage: notices.py MANIFEST OUTPUT. It reads the locked dependency graph and the
crate sources Cargo downloaded. `assets/licenses` holds the upstream texts of
crates that publish none. A crate without any text fails the build. The Rust
standard library is not in the graph. `build.sh` copies its own notice.
"""
import json
import os
from pathlib import Path
import platform
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
NAMES = ("licen", "copying", "copyright", "notice", "unlicense")
CODE = {".rs", ".c", ".h", ".toml", ".json", ".py", ".sh", ".html", ".yml"}
SKIPPED = {".github", "tests", "test", "benches", "examples", "fuzz", "contrib", "resources"}
UPSTREAM = {
    "asn1-rs.txt": ("asn1-rs-impl",),
    "dashu.txt": ("dashu-base", "dashu-ratio"),
    "dimforge.txt": ("parry3d-f64", "rapier3d-f64"),
    "eventsource-stream.txt": ("eventsource-stream",),
    "jsonschema.txt": ("jsonschema-graph", "jsonschema-regex", "jsonschema-value"),
    "objc2.txt": ("dispatch2", "objc2", "objc2-app-kit", "objc2-core-foundation", "objc2-encode", "objc2-foundation"),
    "profiling.txt": ("profiling", "profiling-procmacros"),
    "rquickjs.txt": ("rquickjs-core", "rquickjs-sys"),
    "rstar.txt": ("rstar",),
    "simd.txt": ("uuid-simd", "vsimd"),
}


def linked(manifest):
    arch = {"arm64": "aarch64"}.get(platform.machine(), platform.machine())
    graph = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version", "1",
        "--filter-platform", arch + "-apple-darwin", "--manifest-path", manifest]))
    nodes = {n["id"]: n for n in graph["resolve"]["nodes"]}
    todo, found = list(graph["workspace_members"]), set()
    while todo:
        node = todo.pop()
        if node not in found:
            found.add(node)
            todo += [d["pkg"] for d in nodes[node]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return [p for p in graph["packages"] if p["id"] in found]


def notice_files(folder):
    def on_error(error):
        # As with Path.rglob on the Mac, skip inaccessible directories but surface I/O errors.
        if not isinstance(error, PermissionError):
            raise error

    if not folder.is_dir():
        return
    # Prune skipped subtrees early. Only create and sort paths for potential notices.
    for root, directories, names in os.walk(folder, onerror=on_error):
        directories[:] = [name for name in directories if name not in SKIPPED]
        inherited = os.path.basename(root).lower().lstrip(".").startswith("licen")
        for name in names:
            if name not in SKIPPED and (inherited or name.lower().startswith(NAMES)):
                path = Path(root) / name
                if path.suffix.lower() not in CODE and path.is_file():
                    yield path


def texts(package):
    files = sorted(notice_files(Path(package["manifest_path"]).parent))
    files += [ROOT / "assets/licenses" / name for name, crates in UPSTREAM.items() if package["name"] in crates]
    return [p.read_text(errors="replace").strip() for p in files]


def main(manifest, output):
    packages = [p for p in linked(manifest) if p["source"] or p["name"] == "ripgrep"]
    users, missing = {}, []
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        label = f"{package['name']} {package['version']} ({package['license'] or 'see text'})"
        found = texts(package)
        if not found:
            missing.append(label)
        for text in found:
            users.setdefault(text, dict())[label] = None
    if missing:
        sys.exit("No license text for: " + ", ".join(missing) + ". Add it to assets/licenses.")
    parts = ["This program includes the Rust crates below. If libsqlite3-sys is listed, SQLite is included too. It is in the public domain."]
    parts += ["\n".join(labels) + "\n\n" + text for text, labels in users.items()]
    Path(output).write_text(("\n\n" + "=" * 78 + "\n\n").join(parts) + "\n")
    print(f"Notices for {len(packages)} crates")


main(*sys.argv[1:])
