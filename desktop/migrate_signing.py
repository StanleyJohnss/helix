"""Move an inactive local installation from ad hoc to Apple Development once."""

from contextlib import ExitStack
import ctypes
import fcntl
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile

# The build runs Python in isolated mode. Load only this checkout's packaging code.
sys.path.insert(0, str(Path(__file__).resolve().parent))
import package


def info(app):
    return plistlib.loads((app / "Contents/Info.plist").read_bytes())


def finish(records, old, new):
    """An interrupted swap may leave either receipt on the old signature."""
    if old["team"] != "not set" or not new["team"].startswith("development:") or \
            new != dict(old, team=new["team"]):
        raise ValueError("Expected the same local update channel and an Apple Development build.")
    pending = []
    for record in records:
        try:
            package.record_matches(record, new)
        except ValueError:
            package.record_matches(record, old)
            pending.append(record)
    for record in pending:
        package.write_private(record, new)


def migrate(build, tools):
    private = package.ROOT / ".helix-local/update"
    apps = Path.home() / "Applications"
    live = apps / "Helix.app"
    feed = apps / package.USER_FEED
    backup = feed / "Helix-adhoc.app.noindex"
    updater = build / "helix-update"
    keys = package.signing_directory("update")
    records = (private / package.INSTALL_RECORD, feed / ".channel.json")
    package.owned_folder(private, private=True)
    package.owned_folder(apps)
    package.owned_folder(feed, private=True)
    if os.geteuid() == 0 or package.feed_url() or os.path.lexists(package.ROOT / "dist/Helix.app"):
        raise ValueError("Use the original local installation checkout as the owner with no second copy.")

    with ExitStack() as stack:
        lock = stack.enter_context((private / "build.lock").open("r+"))
        fcntl.flock(lock, fcntl.LOCK_EX)
        current = package.verified_record(updater, keys, live)
        if current["team"].startswith("development:") and backup.exists():
            finish(records, package.verified_record(updater, keys, backup), current)
            print("Apple Development signing is already active.")
            return
        if current["team"] != "not set":
            raise ValueError("Expected a local ad hoc installation.")
        if os.path.lexists(backup):
            raise ValueError(f"Previous signing backup exists at {backup}. Move it aside before retrying.")
        for record in records:
            package.record_matches(record, current)
        if package.active(live):
            raise ValueError("Stop the Helix service and quit the interface before migrating.")
        original = live.stat()
        previous = info(live)
        counter = private / "last-build"
        if counter.is_symlink() or int(counter.read_text()) < previous["HelixBuild"]:
            raise ValueError("Restore the original build counter before migrating.")
        if previous.get("HelixGoogleClientID"):
            os.environ.setdefault("HELIX_GOOGLE_CLIENT_ID", previous["HelixGoogleClientID"])

        scratch = Path(stack.enter_context(tempfile.TemporaryDirectory(dir=feed, suffix=".noindex")))
        package.package(build, tools, scratch, private, keys, False, False, False, migration=True)
        candidate = scratch / "Helix.app.noindex"
        new = package.verified_record(updater, keys, candidate)
        if not new["team"].startswith("development:") or new != dict(current, team=new["team"]) \
                or not info(candidate).get("HelixLocalWake"):
            raise ValueError("The replacement must use Apple Development, local wake and the original key.")

        root = Path.home() / "Library/Application Support/org.helix.desktop"
        if root.exists():
            for name in ("update.lock", "interface.lock", "service.lock"):
                handle = stack.enter_context((root / name).open("a"))
                try:
                    fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    raise ValueError("Close Helix and its service before migrating.") from None
        if package.active(live) or not os.path.samestat(original, live.stat()) or \
                package.verified_record(updater, keys, live) != current:
            raise ValueError("Helix started or changed during the migration. Try again.")
        for record in records:
            package.record_matches(record, current)
        # Keep the old bundle outside the temporary directory, even on interruption.
        libc = ctypes.CDLL(None, use_errno=True)
        if libc.renamex_np(bytes(candidate), bytes(backup), 4):  # RENAME_EXCL
            raise OSError(ctypes.get_errno(), "Could not reserve the signing backup")
        if libc.renamex_np(bytes(backup), bytes(live), 2):  # RENAME_SWAP
            error = ctypes.get_errno()
            backup.rename(candidate)
            raise OSError(error, "Could not switch the signed app")
        finish(records, current, new)
        print("Switched to Apple Development. Previous app:", backup)


if __name__ == "__main__":
    try:
        migrate(*(Path(arg).resolve() for arg in sys.argv[1:]))
    except subprocess.CalledProcessError as exc:
        sys.exit(f"Signing migration failed during {Path(exc.cmd[0]).name}.")
    except (OSError, ValueError, KeyError, plistlib.InvalidFileException) as exc:
        sys.exit(f"Signing migration failed. {exc}")
