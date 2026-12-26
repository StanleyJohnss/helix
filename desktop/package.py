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
import stat
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
ROLES = {"helix-cli": "cli", "helix-service": "service", "helix-update": "update", "helix-worker": "worker", "rg": "rg"}
USER_FEED = ".helix-update-feed.noindex"
INSTALL_RECORD = "installation.json"
DEV_FOLDER = ".development.noindex"
VIEWER = ROOT / "macos/Workspace/Viewer"
ENTITLEMENTS = ROOT / "macos/Helix.entitlements"
ACTIONS = "HelixActions/Metadata.appintents"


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
    match = subprocess.run(["/usr/bin/pgrep", "-x", "Helix|helix-(cli|service|worker|wake|waked|update|tab|video|document)"],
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


def owned_folder(path, *, private=False):
    meta = path.lstat()
    if (not stat.S_ISDIR(meta.st_mode) or meta.st_uid != os.geteuid()
            or meta.st_mode & (0o077 if private else 0o022) or path.resolve(strict=True) != path):
        raise ValueError(f"Expected an unlinked directory owned by this user at {path}.")


def signing_directory(channel, create=False):
    """The private key lives outside every checkout, one per user and channel."""
    support = Path.home() / "Library/Application Support"
    root = support / "org.helix.signing"
    keys = root / channel
    if create:
        support.mkdir(parents=True, exist_ok=True)
        directory(root)
        directory(keys)
    for path in (root, keys):
        if path.exists() or path.is_symlink():
            owned_folder(path, private=True)
    if (keys / "channel.key").is_symlink():
        raise ValueError("The update signing files cannot be symbolic links.")
    return keys


def key_bytes(path):
    meta = path.lstat()
    if (not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.geteuid() or meta.st_nlink != 1
            or stat.S_IMODE(meta.st_mode) != 0o600 or meta.st_size != 32):
        raise ValueError(f"Expected a user-owned, unlinked 32-byte key with mode 0600 at {path}.")
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as source:
        return source.read(33)


def move_legacy_key(private, keys, modify):
    """Move a key left in the checkout. Neither copy is ever overwritten or deleted."""
    legacy, key = private / "channel.key", keys / "channel.key"
    if not legacy.exists():
        return
    secret = key_bytes(legacy)
    if key.exists():
        if key_bytes(key) == secret:
            raise ValueError(f"The signing key is already at {key}. Remove the checkout copy at {legacy}.")
        raise ValueError(f"This checkout belongs to another update channel than {key}. Nothing was changed.")
    if not modify:
        raise ValueError("Run scripts/build.sh first to move the signing key out of the checkout.")
    signing_directory(private.name, create=True)
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.renamex_np(bytes(legacy), bytes(key), 0x04 | 0x10):
        raise OSError(ctypes.get_errno(), "Could not move the signing key without overwriting another file")
    print("Moved the update signing key to", key)


def record_matches(path, expected):
    meta = path.lstat()
    if (not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.geteuid() or meta.st_nlink != 1
            or meta.st_mode & 0o077 or meta.st_size > 8192 or json.loads(path.read_bytes()) != expected):
        raise ValueError("This installation belongs to another user, location or signing key.")


def verified_record(updater, keys, app):
    owned_folder(app)
    team = subprocess.check_output([updater, "check-user-build", keys, app]).decode().strip()
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    return {"schema": 1, "app": str(Path.home() / "Applications/Helix.app"),
            "key": info["HelixUpdatePublicKey"], "team": team}


def check_user_feed(feed, receipt):
    owned_folder(feed, private=True)
    record_matches(feed / ".channel.json", receipt)


def prepare_user_home():
    home = Path.home() / ".helix"
    for folder in (home, home / "skills", home / "scratch"):
        folder.mkdir(mode=0o700, exist_ok=True)
    # Existing profiles may still need the service to migrate saved instructions.
    history = Path.home() / "Library/Application Support/org.helix.desktop/history.sqlite3"
    if not history.exists() and not (home / "AGENTS.md").exists():
        try:
            (home / "agents.md").touch(mode=0o600, exist_ok=False)
        except FileExistsError:
            pass


def user_install(updater, private, keys, operation):
    """Move the exact verified build. Neither a marker nor a CLI flag can select a path."""
    if os.geteuid() == 0 or operation not in ("install", "--undo", "--check"):
        raise ValueError("Use scripts/install.sh [--check | --undo] as the current login user.")
    app_dir = Path.home() / "Applications"
    dist = ROOT / "dist"
    for parent in (Path.home(), ROOT):
        owned_folder(parent)
    undo = operation == "--undo"
    src, dest = (app_dir, dist) if undo else (dist, app_dir)
    owned_folder(src)
    if dest.exists() or dest.is_symlink():
        owned_folder(dest)
    source = src / "Helix.app"
    destination = dest / "Helix.app"
    if destination.exists() or destination.is_symlink():
        raise ValueError(f"Refusing to replace the existing {destination}.")
    if active(source) or active(destination):
        raise ValueError("Stop Helix Service and quit the interface before moving Helix.")
    before = source.lstat()
    receipt = verified_record(updater, keys, source)
    record = private / INSTALL_RECORD
    feed = app_dir / USER_FEED
    if undo or record.exists():
        record_matches(record, receipt)
    if undo or feed.exists() or feed.is_symlink():
        check_user_feed(feed, receipt)
    if before.st_dev != (dest if dest.exists() else dest.parent).stat().st_dev:
        raise ValueError("A safe move requires both folders on the same volume.")
    if operation == "--check":
        print("Verified inactive signed build. Ready to move to", destination)
        return

    if not undo:
        prepare_user_home()
    if not dest.exists():
        dest.mkdir(mode=0o700)
    owned_folder(dest)
    if not feed.exists():
        feed.mkdir(mode=0o700)
        write_private(feed / ".channel.json", receipt)
    check_user_feed(feed, receipt)
    # Reserve the routing record before moving. An interrupted move can be retried,
    # and a concurrent or later build cannot silently recreate a second application.
    if not record.exists():
        write_private(record, receipt)
    record_matches(record, receipt)
    if not os.path.samestat(before, source.lstat()) or active(source) or active(destination):
        raise ValueError("Helix changed or started during installation. Close it and retry.")
    # Darwin RENAME_EXCL | RENAME_NOFOLLOW_ANY rejects even a late conflict or link.
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.renamex_np(bytes(source), bytes(destination), 0x04 | 0x10):
        raise OSError(ctypes.get_errno(), "Could not move Helix without overwriting another file")
    if undo:
        record.unlink()
    print("Moved signed Helix to", destination)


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


def certificate_id(path):
    # codesign accepts the leaf certificate's SHA-1 fingerprint as a keychain selector.
    with tempfile.TemporaryDirectory() as scratch:
        subprocess.check_output(["codesign", "--display", "--extract-certificates=" + scratch + "/cert", path],
                                stderr=subprocess.STDOUT)
        return hashlib.sha1((Path(scratch) / "cert0").read_bytes()).hexdigest().upper()


def development_identity(app, team):
    """Prefer the installed certificate. A renewal must belong to the same team."""
    listing = subprocess.check_output(["/usr/bin/security", "find-identity", "-v", "-p", "codesigning"],
                                      text=True)
    valid = set(re.findall(r'^\s*\d+\) ([0-9A-F]{40}) "Apple Development:', listing, re.MULTILINE))
    current = certificate_id(app)
    if current in valid:
        return current
    return renewal_identity(valid, team)


def renewal_identity(valid, team):
    # The ID in a development certificate's display name identifies the person,
    # not the team. Check the actual organizational unit before using another key.
    matches = set()
    if valid:
        certificates = subprocess.check_output(["/usr/bin/security", "find-certificate", "-a", "-p",
                                                "-c", "Apple Development:"])
        for contents in re.findall(b"-----BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE-----", certificates, re.S):
            der = base64.b64decode(contents)
            identity = hashlib.sha1(der).hexdigest().upper()
            if identity in valid:
                subject = subprocess.check_output(["/usr/bin/openssl", "x509", "-inform", "DER", "-noout",
                                                   "-subject", "-nameopt", "sep_multiline"], input=der)
                if any(line.strip() == b"OU=" + team.encode() for line in subject.splitlines()):
                    matches.add(identity)
    if len(matches) != 1:
        raise ValueError("Select one valid Apple Development identity for the installed team "
                         "using HELIX_SIGN_IDENTITY. Renew it in Xcode if needed.")
    return matches.pop()


def signing_identity(build, app, installed_team, fixture):
    if fixture:
        return "-", False
    requested = os.environ.get("HELIX_SIGN_IDENTITY")
    development = installed_team.startswith("development:")
    if development and not requested:
        return development_identity(app, installed_team.split(":")[1]), True
    if not requested or requested == "-":
        if development:
            raise ValueError("The installed Apple Development build cannot receive ad hoc updates.")
        return "-", True

    # Let codesign resolve explicit names and hashes. Use the resolved certificate
    # for every helper and cache key, even after renewal under the same name.
    with tempfile.TemporaryDirectory(dir=build) as scratch:
        probe = Path(scratch) / "probe"
        shutil.copyfile(build / "helix-update", probe)
        sign(probe, requested)
        requirement = ("anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.1] exists "
                       "and certificate leaf[field.1.2.840.113635.100.6.1.12] exists")
        local = subprocess.run(["codesign", "--verify", "-R", "=" + requirement, probe],
                               stderr=subprocess.PIPE).returncode == 0
        return certificate_id(probe), local


def compile_helpers(item, identity):
    """Cache each signed helper group with its exact resources and compiler inputs."""
    name, (cache, args) = item
    if not cache.exists():
        cache.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix=".build.", suffix=".noindex", dir=cache.parent) as scratch:
            app = Path(scratch) / "Helix.app"
            (app / "Contents/MacOS").mkdir(parents=True)
            subprocess.run([ROOT / "macos" / name / "build.sh", app, *args], check=True,
                           env=dict(os.environ, HELIX_SIGN_IDENTITY=identity))
            (app / "Contents").rename(cache)
    return cache


def helpers(build, local_wake, identity):
    sdk = subprocess.check_output(["xcrun", "--show-sdk-path"]).decode().strip()
    swift = subprocess.check_output(["xcrun", "swiftc", "--version"], stderr=subprocess.STDOUT).decode().strip()
    result = {}
    for name, patterns in {
        "System": ["Wake*.swift", "*.plist"],
        "Video": ["*.swift"],
        "Documents": ["*.swift"],
        "Browser": ["BridgeProtocol.swift", "Host/*.swift", "Extension/*", "help.json"],
    }.items():
        source = ROOT / "macos" / name
        files = [source / "build.sh"] + sorted(p for g in patterns for p in source.glob(g) if p.is_file())
        args = ["--local-wake"] if name == "System" and local_wake else []
        tag = fingerprint(files, identity, sdk, swift, os.environ["MACOSX_DEPLOYMENT_TARGET"], args)
        result[name] = (build.parent / "helix-helpers" / name / tag, args)
    return result


def sign(path, identity, role=None, *, entitlements=None):
    args = ["codesign", "--force", "--sign", identity, "--options", "runtime"]
    if role:
        args.extend(["--identifier", "org.helix.desktop." + role])
    if entitlements:
        args.extend(["--entitlements", entitlements])
    run(*args, path)


def build_bundle(app, info, binaries, resources, components, identity, build):
    contents = app / "Contents"
    with ThreadPoolExecutor(max_workers=2) as pool:
        for part in pool.map(lambda group: compile_helpers(group, identity), components.items()):
            shutil.copytree(part, contents, dirs_exist_ok=True, copy_function=shutil.copy)
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    for path in resources:
        shutil.copyfile(path, contents / "Resources" / path.name)
    # The document viewer page keeps its own folder.
    if VIEWER.is_dir():
        shutil.copytree(VIEWER, contents / "Resources/Viewer", dirs_exist_ok=True, copy_function=shutil.copy)
    # Shortcuts looks for the actions of an app here.
    actions = build / ACTIONS
    if actions.is_dir():
        shutil.copytree(actions, contents / "Resources" / actions.name, copy_function=shutil.copy)
    for path in binaries:
        dest = contents / "MacOS" / path.name
        if build.name == "release":
            # Keep matching originals. Even rg's symbol table can name local Rust archives.
            run("xcrun", "strip", "-o", dest, path)
        else:
            shutil.copyfile(path, dest)
        dest.chmod(0o755)
        if path.name in ROLES:
            sign(dest, identity, ROLES[path.name])
    sign(app, identity, entitlements=ENTITLEMENTS)
    run("codesign", "--verify", "--deep", "--strict", app)
    run(contents / "MacOS/Helix", "--check-interface")
    subprocess.check_output([contents / "MacOS/helix-cli", "--help"])
    subprocess.check_output([contents / "MacOS/rg", "--version"])


def pending_inputs(private, manifest, installed):
    """Only reuse a pending build when both generated files still match our stamp."""
    stamp = private / "staged.json"
    if not stamp.exists() or not manifest.is_file() or manifest.is_symlink():
        return None
    cached = json.loads(stamp.read_text())
    if cached["build"] <= installed or fingerprint([manifest]) != cached["manifest"]:
        return None
    filename = cached["file"]
    if not re.fullmatch(r"Helix-[0-9]+-(aarch64|x86_64)\.zip", filename):
        return None
    archive = manifest.parent / filename
    if archive.is_file() and not archive.is_symlink() and fingerprint([archive]) == cached["archive"]:
        return cached["digest"]
    return None


def package(build, tools, out, private, keys, fixture, requested, installed_copy, *, migration=False, github=False):
    # System Settings can show the filename even when CFBundleDisplayName differs.
    app = out / ("Helix Fixture.app" if fixture else "Helix.app")
    if migration:
        # Only the live bundle should be registered by Launch Services.
        app = out / "Helix.app.noindex"
    if fixture and not os.path.lexists(app):
        legacy = out / "Helix.app"
        if legacy.is_dir() and not legacy.is_symlink():
            previous = plistlib.loads((legacy / "Contents/Info.plist").read_bytes())
            if previous.get("CFBundleIdentifier") == "org.helix.desktop.fixture" and previous.get("HelixFixture") is True:
                if active(legacy):
                    raise ValueError("Stop the old Helix Fixture and its service before renaming the test app.")
                legacy.rename(app)
    feed = out if github else out / (USER_FEED if installed_copy else "Updates")
    manifest = feed / "latest.json"
    updater = build / "helix-update"
    info = plistlib.loads((ROOT / "macos/Info.plist").read_bytes())
    if fixture:
        info.update(CFBundleIdentifier="org.helix.desktop.fixture", CFBundleName="Helix Fixture",
                    CFBundleDisplayName="Helix Fixture", HelixFixture=True, LSUIElement=True)
        # A test copy must never answer links meant for the owner's app.
        info.pop("CFBundleURLTypes", None)
    elif github or (address := feed_url()):
        if installed_copy:
            raise ValueError("Unset HELIX_UPDATE_FEED to update the installed local copy.")
        github_url = subprocess.check_output([updater, "github-feed"], text=True).strip()
        info["HelixUpdateFeed"] = github_url if github else address
        if info["HelixUpdateFeed"] == github_url:
            manifest = feed / github_url.rsplit("/", 1)[1]
    else:
        info["HelixUserUpdateDirectory"] = USER_FEED
    # The client ID is public. Secrets and mailbox credentials stay in Keychain.
    if not fixture and (client_id := os.environ.get("HELIX_GOOGLE_CLIENT_ID", "").strip()):
        if not re.fullmatch(r"[a-zA-Z0-9._-]+\.apps\.googleusercontent\.com", client_id):
            raise ValueError("HELIX_GOOGLE_CLIENT_ID must be a Google desktop client ID.")
        info["HelixGoogleClientID"] = client_id
    if installed_copy:
        owned_folder(out)
        if (ROOT / "dist/Helix.app").exists() or (ROOT / "dist/Helix.app").is_symlink():
            raise ValueError("Another Helix.app exists in dist. Check both copies before updating.")
        receipt = verified_record(updater, keys, app)
        record_matches(private / INSTALL_RECORD, receipt)
        check_user_feed(feed, receipt)
    signer, local_wake = signing_identity(build, app, receipt["team"] if installed_copy else "", fixture)
    if github and (local_wake or signer == "-"):
        raise ValueError("GitHub releases require a Developer ID Application identity.")
    if local_wake and signer != "-" and info.get("HelixUpdateFeed"):
        raise ValueError("Apple Development builds require a local update channel.")
    old = {}
    if app.is_symlink() or feed.is_symlink():
        raise ValueError("The app and its local update folder cannot be symbolic links.")
    identity = app.stat().st_ino if app.exists() else None
    if identity is not None:
        old = plistlib.loads((app / "Contents/Info.plist").read_bytes())
        if old.get("CFBundleIdentifier") != info["CFBundleIdentifier"]:
            raise ValueError("Refusing to replace an unrecognized app bundle.")
    public = subprocess.check_output([updater, "key", keys]).decode().strip()
    if len(base64.b64decode(public, validate=True)) != 32:
        raise ValueError("The update helper returned an invalid public key.")
    info["HelixUpdatePublicKey"] = public
    resources = [ROOT / "assets/macos" / f for f in (
        "Helix.icns", "helixCoilBlack.png", "helixCoil.png", "helixTemplate.png", "helixTemplate@2x.png",
    )]
    resources.extend(ROOT / "assets/macos/Fonts" / f
                     for f in ("InterVariable.ttf", "InterVariable-Italic.ttf", "Inter-OFL.txt"))
    resources.extend([ROOT / "LICENSE", tools / "THIRD-PARTY-NOTICES.txt", tools / "ripgrep-15.2.0-notices.txt"])
    resources.extend(p for p in [tools / "Rust-standard-library.html"] if p.exists())
    binaries = [build / n for n in ("Helix", "helix-cli", "helix-service", "helix-update", "helix-worker")] + [tools / "bin/rg"]
    if local_wake:
        info["HelixLocalWake"] = True
    components = helpers(build, local_wake, signer)
    viewer = sorted(path for path in VIEWER.rglob("*") if path.is_file()) if VIEWER.is_dir() else []
    actions = sorted(path for path in (build / ACTIONS).rglob("*") if path.is_file())
    digest = fingerprint([Path(__file__), ROOT / "scripts/build.sh", ENTITLEMENTS] + resources + viewer + actions + binaries,
                         info, signer, [cache.name for cache, _ in components.values()])
    installed = int(old.get("HelixBuild", 0))
    pending = pending_inputs(private, manifest, installed)
    if not requested and not pending and old.get("HelixInputs") == digest:
        run("codesign", "--verify", "--deep", "--strict", app)
        print("Up to date:", app)
        return
    update = installed_copy or requested or (app.exists() and active(app))
    if update and pending == digest:
        print("Update already staged:", manifest)
        return

    # Reserve the build before packaging. Failed builds may leave a gap, never a duplicate.
    counter = private / "last-build"
    previous = int(counter.read_text()) if counter.is_file() else 0
    number = max(int(time.time()), previous + 1, installed + 1)
    write_private(counter, number)
    info.update(HelixBuild=number, CFBundleVersion=str(number), HelixInputs=digest)
    # Keep partial bundles and the previous copy out of Spotlight during the swap.
    scratch_parent = build if installed_copy else out
    with tempfile.TemporaryDirectory(prefix=".build.", suffix=".noindex", dir=scratch_parent) as scratch:
        candidate = Path(scratch) / "Helix.app.noindex"
        build_bundle(candidate, info, binaries, resources, components, signer, build)
        if app.is_symlink() or identity != (app.stat().st_ino if app.exists() else None):
            raise ValueError("Helix changed while building. Run the build again.")
        if update or (app.exists() and active(app)):
            if installed_copy:
                if verified_record(updater, keys, candidate) != receipt:
                    raise ValueError("The new build must use the installed app's signing team and channel.")
                check_user_feed(feed, receipt)
            if old and old.get("HelixUpdatePublicKey") != public:
                raise ValueError("The installed copy uses another update key or predates updates. "
                                 "Stop Helix Service and quit the interface before rebuilding it.")
            run(updater, "stage", keys, candidate, feed)
            filename = json.loads(manifest.read_text())["release"]["file"]
            write_private(private / "staged.json", dict(digest=digest, build=number, file=filename,
                          manifest=fingerprint([manifest]), archive=fingerprint([feed / filename])))
            print("Staged build", number, "at", manifest)
            if github:
                print("GitHub release assets:", manifest, feed / filename)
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
    installing = sys.argv[1] == "--install"
    fixture = not installing and sys.argv[3] == "true"
    github = not installing and sys.argv[4] == "github"
    local = ROOT / ".helix-local"
    private = local / ("update-github" if github else "update-fixture" if fixture else "update")
    if not installing:
        directory(local)
        directory(private)
    owned_folder(local)
    owned_folder(private, private=True)
    if any((private / file).is_symlink() for file in ("channel.key", "last-build", "staged.json", INSTALL_RECORD)):
        raise ValueError("The update signing files cannot be symbolic links.")
    flags = os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK
    lock = os.open(private / "build.lock", flags if installing else flags | os.O_CREAT, 0o600)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        keys = signing_directory(private.name)
        move_legacy_key(private, keys, not installing or sys.argv[3] in ("install", "--undo"))
        if installing:
            user_install(Path(sys.argv[2]), private, keys, sys.argv[3])
            return
        signing_directory(private.name, create=True)
        build, tools = map(Path, sys.argv[1:3])
        installed_copy = not fixture and not github and (private / INSTALL_RECORD).exists()
        out = Path.home() / "Applications" if installed_copy else directory(ROOT / "dist")
        link = None
        if fixture:
            out = directory(out / ".fixture.noindex")
        elif github:
            out = directory(out / "GitHub")
        elif not installed_copy:
            # A parallel checkout has no installation record. Keep its build out
            # of Spotlight without redirecting it to the owner's update channel.
            alias = out / "Helix.app"
            target = Path(DEV_FOLDER) / "Helix.app"
            managed = alias.is_symlink() and os.readlink(alias) == str(target)
            if managed or (not os.path.lexists(alias) and (Path.home() / "Applications/Helix.app").is_dir()):
                out = directory(out / DEV_FOLDER)
                if not managed:
                    link = alias
        package(build.resolve(), tools.resolve(), out, private, keys, fixture,
                github or sys.argv[4] == "true", installed_copy, github=github)
        if link and (out / "Helix.app").is_dir():
            link.symlink_to(target)
            run("chflags", "-h", "hidden", link)
    finally:
        os.close(lock)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, plistlib.InvalidFileException) as error:
        sys.exit(f"Build failed. {error}")
    except subprocess.CalledProcessError as error:
        sys.exit(f"Build failed during {Path(error.cmd[0]).name}.")
