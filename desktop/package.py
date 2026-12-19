"""Assemble local Helix builds without changing the running copy or registering services."""

import base64
import ctypes
import fcntl
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
IDENTITY = os.environ.get("HELIX_SIGN_IDENTITY", "-")
ROLES = {"helix-service": "service", "helix-update": "update", "helix-worker": "worker", "rg": "rg"}


def run(*args):
    subprocess.run(args, check=True)


def fingerprint(files, *options):
    result = hashlib.sha256(json.dumps(options).encode())
    for path in files:
        result.update(path.name.encode() + b"\0")
        result.update(path.stat().st_size.to_bytes(8, "big"))
        with path.open("rb") as source:
            for chunk in iter(lambda: source.read(1024 * 1024), b""):
                result.update(chunk)
    return result.hexdigest()


def directory(path):
    path.mkdir(mode=0o700, exist_ok=True)
    if path.is_symlink() or not path.is_dir():
        raise ValueError("Expected a real directory at " + str(path))
    return path


def write_private(path, value):
    with tempfile.NamedTemporaryFile(dir=path.parent, mode="w", delete=False) as tmp:
        json.dump(value, tmp)
        tmp.flush()
        os.fsync(tmp.fileno())
    os.replace(tmp.name, path)


def active(app):
    """Match our exact bundle, including a service running after the UI quit."""
    match = subprocess.run(["/usr/bin/pgrep", "-x", "Helix|helix-(service|worker|wake|waked|update|tab)"],
                           stdout=subprocess.PIPE)
    if match.returncode not in (0, 1):
        raise ValueError("Could not check for a running copy of Helix.")
    proc = ctypes.CDLL("/usr/lib/libproc.dylib")
    path = ctypes.create_string_buffer(4096)
    for pid in match.stdout.splitlines():
        if proc.proc_pidpath(int(pid), path, len(path)) > 0:
            if Path(os.fsdecode(path.value)).parent == app / "Contents/MacOS":
                return True
    return False


def feed_url():
    address = os.environ.get("HELIX_UPDATE_FEED")
    if address:
        try:
            url = urlsplit(address)
            valid = (url.scheme == "https" and url.hostname and url.port != 0
                     and url.username is None and url.password is None
                     and not any(c in address for c in "?#\\")
                     and all(ord(ch) > 32 for ch in address))
        except ValueError:
            valid = False
        if not valid:
            raise ValueError("HELIX_UPDATE_FEED must be an HTTPS URL without credentials, query or fragment.")
    return address


def compile_helpers(item):
    """Cache each signed helper group with its exact resources and compiler inputs."""
    name, cache = item
    if not cache.exists():
        cache.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=cache.parent) as scratch:
            app = Path(scratch) / "Helix.app"
            (app / "Contents/MacOS").mkdir(parents=True)
            run(ROOT / "macos" / name / "build.sh", app)
            (app / "Contents").rename(cache)
    return cache


def helpers(build):
    sdk = subprocess.check_output(["xcrun", "--show-sdk-path"]).decode().strip()
    swift = subprocess.check_output(["xcrun", "swiftc", "--version"], stderr=subprocess.STDOUT).decode().strip()
    result = {}
    for name, patterns in {
        "System": ["Wake*.swift", "*.plist"],
        "Browser": ["BridgeProtocol.swift", "Host/*.swift", "Extension/*", "help.json"],
    }.items():
        source = ROOT / "macos" / name
        files = [source / "build.sh"] + sorted(p for g in patterns for p in source.glob(g) if p.is_file())
        tag = fingerprint(files, IDENTITY, sdk, swift, os.environ["MACOSX_DEPLOYMENT_TARGET"])
        result[name] = build.parent / "helix-helpers" / name / tag
    return result


def sign(path, role=None):
    args = ["codesign", "--force", "--sign", IDENTITY, "--options", "runtime"]
    if role:
        args.extend(["--identifier", "org.helix.desktop." + role])
    run(*args, path)


def build_bundle(app, info, binaries, resources, components):
    contents = app / "Contents"
    with ThreadPoolExecutor(max_workers=2) as pool:
        for part in pool.map(compile_helpers, components.items()):
            shutil.copytree(part, contents, dirs_exist_ok=True, copy_function=shutil.copy)
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    for path in resources:
        shutil.copyfile(path, contents / "Resources" / path.name)
    for path in binaries:
        dest = contents / "MacOS" / path.name
        shutil.copyfile(path, dest)
        dest.chmod(0o755)
        if path.name in ROLES:
            sign(dest, ROLES[path.name])
    sign(app)
    run("codesign", "--verify", "--deep", "--strict", app)
    run(contents / "MacOS/Helix", "--check-interface")
    subprocess.check_output([contents / "MacOS/rg", "--version"])


def pending_inputs(private, feed, installed):
    """Only reuse a pending build when both generated files still match our stamp."""
    stamp = private / "staged.json"
    manifest = feed / "latest.json"
    if not stamp.exists() or not manifest.is_file() or manifest.is_symlink():
        return None
    cached = json.loads(stamp.read_text())
    if cached["build"] <= installed or fingerprint([manifest]) != cached["manifest"]:
        return None
    filename = cached["file"]
    if not re.fullmatch(r"Helix-[0-9]+-(aarch64|x86_64)\.zip", filename):
        return None
    archive = feed / filename
    if archive.is_file() and not archive.is_symlink() and fingerprint([archive]) == cached["archive"]:
        return cached["digest"]
    return None


def package(build, tools, out, private, fixture, requested):
    app = out / "Helix.app"
    feed = out / "Updates"
    updater = build / "helix-update"
    info = plistlib.loads((ROOT / "macos/Info.plist").read_bytes())
    if fixture:
        info.update(CFBundleIdentifier="org.helix.desktop.fixture", CFBundleDisplayName="Helix Fixture",
                    HelixFixture=True)
    elif address := feed_url():
        info["HelixUpdateFeed"] = address
    old = {}
    if app.is_symlink() or feed.is_symlink():
        raise ValueError("The app and its local update folder cannot be symbolic links.")
    identity = app.stat().st_ino if app.exists() else None
    if identity is not None:
        old = plistlib.loads((app / "Contents/Info.plist").read_bytes())
        if old.get("CFBundleIdentifier") != info["CFBundleIdentifier"]:
            raise ValueError("Refusing to replace an unrecognized app bundle.")
    public = subprocess.check_output([updater, "key", private]).decode().strip()
    if len(base64.b64decode(public, validate=True)) != 32:
        raise ValueError("The update helper returned an invalid public key.")
    info["HelixUpdatePublicKey"] = public
    resources = [ROOT / "assets/macos" / f for f in ("Helix.icns", "helixTemplate.png", "helixTemplate@2x.png")]
    resources.append(tools / "ripgrep-15.2.0.txt")
    binaries = [build / n for n in ("Helix", "helix-service", "helix-update", "helix-worker")] + [tools / "bin/rg"]
    components = helpers(build)
    digest = fingerprint([Path(__file__), ROOT / "scripts/build.sh"] + resources + binaries,
                         info, IDENTITY, [dir.name for dir in components.values()])
    installed = int(old.get("HelixBuild", 0))
    pending = pending_inputs(private, feed, installed)
    if not requested and not pending and old.get("HelixInputs") == digest:
        run("codesign", "--verify", "--deep", "--strict", app)
        print("Up to date:", app)
        return
    update = requested or (app.exists() and active(app))
    if update and pending == digest:
        print("Update already staged:", feed / "latest.json")
        return

    # Reserve the build before packaging. Failed builds may leave a gap, never a duplicate.
    counter = private / "last-build"
    previous = int(counter.read_text()) if counter.is_file() else 0
    number = max(int(time.time()), previous + 1, installed + 1)
    write_private(counter, number)
    info.update(HelixBuild=number, CFBundleVersion=str(number), HelixInputs=digest)
    with tempfile.TemporaryDirectory(prefix=".build.", dir=out) as scratch:
        candidate = Path(scratch) / "Helix.app"
        build_bundle(candidate, info, binaries, resources, components)
        if app.is_symlink() or identity != (app.stat().st_ino if app.exists() else None):
            raise ValueError("Helix changed while building. Run the build again.")
        if update or (app.exists() and active(app)):
            if old and old.get("HelixUpdatePublicKey") != public:
                raise ValueError("The installed copy uses another update key or predates updates. "
                                 "Stop Helix Service and quit the interface before rebuilding it.")
            run(updater, "stage", private, candidate, feed)
            manifest = feed / "latest.json"
            filename = json.loads(manifest.read_text())["release"]["file"]
            write_private(private / "staged.json", dict(digest=digest, build=number, file=filename,
                          manifest=fingerprint([manifest]), archive=fingerprint([feed / filename])))
            print("Staged build", number, "at", manifest)
        else:
            # RENAME_SWAP preserves the previous app until the new directory is in place.
            if app.exists():
                libc = ctypes.CDLL(None, use_errno=True)
                if libc.renamex_np(bytes(candidate), bytes(app), 2):
                    raise OSError(ctypes.get_errno(), "Could not replace Helix.app atomically")
            else:
                candidate.rename(app)
            print("Built", app, "build", number)


def main():
    build, tools = map(Path, sys.argv[1:3])
    fixture, requested = (arg == "true" for arg in sys.argv[3:5])
    out = directory(ROOT / "dist")
    if fixture:
        out = directory(out / "Fixture")
    local = directory(ROOT / ".helix-local")
    private = directory(local / ("update-fixture" if fixture else "update"))
    if private.stat().st_uid != os.geteuid() or private.stat().st_mode & 0o077:
        raise ValueError("The update signing folder must be user-owned with mode 0700.")
    if any((private / file).is_symlink() for file in ("channel.key", "last-build", "staged.json")):
        raise ValueError("The update signing files cannot be symbolic links.")
    lock = os.open(private / "build.lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        package(build.resolve(), tools.resolve(), out, private, fixture, requested)
    finally:
        os.close(lock)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, plistlib.InvalidFileException) as error:
        sys.exit(f"Build failed. {error}")
    except subprocess.CalledProcessError as error:
        sys.exit(f"Build failed during {Path(error.cmd[0]).name}.")
