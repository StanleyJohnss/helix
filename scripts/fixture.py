"""Run the isolated app bundle and talk to its private service socket."""
import json
from pathlib import Path
import socket
import subprocess
import time
import uuid

BUNDLE = Path(__file__).resolve().parents[1] / "dist/.fixture.noindex/Helix Fixture.app"


def call(home, cmd, **args):
    payload = dict(id=str(uuid.uuid4()), cmd=cmd, args=args)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(10)
        sock.connect(str(home / "control.sock"))
        sock.sendall(json.dumps(payload).encode() + b"\n")
        with sock.makefile("rb") as stream:
            reply = json.loads(stream.readline(64 * 1024 * 1024 + 1))
    if reply.get("ok") is not True:
        raise RuntimeError(f"{cmd} failed: {reply.get('error', 'no detail')}")
    return reply["data"]


def wait_for(predicate, message, timeout=30):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if predicate():
            return
        time.sleep(0.05)
    raise RuntimeError(message)


def launch(home, name):
    env = dict(HELIX_HOME=str(home), HELIX_FIXTURE="1", HOME=str(home),
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8")
    return subprocess.Popen([BUNDLE / "Contents/MacOS" / name], cwd=home, env=env,
                            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
