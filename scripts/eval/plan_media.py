"""Live, disposable app-server experiment. Not a Helix provider or sign-in path."""

import argparse
import base64
import json
import os
import queue
import re
import subprocess
import tempfile
import threading
import time
import webbrowser
from pathlib import Path
from urllib.parse import urlsplit

from eval import BUNDLE

MODEL = "gpt-6.3-astra"


def clip(folder):
    # Neither the answer nor a descriptive filename goes into the prompt.
    path = folder / "sample.mp4"
    sound = (
        "aevalsrc=0.3*sin(2*PI*if(between(t\\,1.5\\,3.75)\\,330\\,1320)*t)"
        "*lt(mod(t\\,0.75)\\,0.5):s=24000:d=4.5"
    )
    subprocess.run(
        [
            "ffmpeg",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=320x240:d=4.5",
            "-f",
            "lavfi",
            "-i",
            sound,
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
            path,
        ],
        check=True,
    )
    request = {
        "type": "video_read_call",
        "start_seconds": 0,
        "end_seconds": 4.5,
        "modalities": ["frames", "audio"],
        "frames": {"fps": 2},
    }
    result = json.loads(
        subprocess.check_output([BUNDLE / "helix-video", path], input=json.dumps(request).encode())
    )
    if not isinstance(result, dict) or len(result.get("frames", [])) != 9 or not result.get("audio"):
        raise RuntimeError("Expected nine frames and a soundtrack from helix-video")
    return [{"type": "image", "url": f["image_url"]} for f in result["frames"]] + [
        {"type": "audio", "url": result["audio"]["audio_url"]}
    ]


class Session:
    """One stdio connection, one thread, one outstanding RPC at a time."""

    def __init__(self, process):
        self.process = process
        self.number = 0
        self.messages = queue.Queue()
        self.images = []
        self.text = []
        self.usage = None
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.process.stdout:
            self.messages.put(line)
        self.messages.put(None)

    def send(self, **body):
        self.process.stdin.write(json.dumps(body).encode() + b"\n")
        self.process.stdin.flush()

    def call(self, method, **params):
        self.number += 1
        self.send(id=self.number, method=method, params=params)
        return self.wait(reply=self.number)

    def wait(self, event=None, reply=None, timeout=180):
        end = time.monotonic() + timeout
        while True:
            line = self.messages.get(timeout=max(0, end - time.monotonic()))
            if not line:
                raise RuntimeError("App-server disconnected")
            msg = json.loads(line)
            method = msg.get("method")
            if method is None:
                if reply is None or msg.get("id") != reply or "error" in msg:
                    raise RuntimeError("Unexpected or unsuccessful RPC response")
                return msg["result"]
            if "id" in msg:
                self.send(id=msg["id"], error={"code": -32601, "message": "No interactive client"})
                continue
            data = msg.get("params", {})
            if method == event:
                return data
            if method == "thread/tokenUsage/updated":
                self.usage = data["tokenUsage"]["total"]
            if method == "item/completed":
                item = data["item"]
                if item["type"] == "agentMessage":
                    self.text.append(item["text"])
                if item["type"] == "imageGeneration" and item["status"] == "completed":
                    self.images.append(base64.b64decode(item["result"], validate=True))

    def login(self):
        self.call(
            "initialize",
            clientInfo={"name": "helix_media_eval", "title": "Helix Media Evaluation", "version": "0.1.0"},
            capabilities={"experimentalApi": True},
        )
        self.send(method="initialized")
        if self.call("account/read", refreshToken=False)["account"] is not None:
            raise RuntimeError("Expected an empty profile")
        login = self.call("account/login/start", type="chatgpt")
        url = login["authUrl"]
        if urlsplit(url).scheme != "https" or urlsplit(url).hostname not in (
            "auth.openai.com",
            "chatgpt.com",
        ):
            raise RuntimeError("Unexpected sign-in destination")
        if not webbrowser.open(url):
            raise RuntimeError("Could not launch the sign-in page")
        done = self.wait(event="account/login/completed", timeout=360)
        if not done["success"] or done["loginId"] != login["loginId"]:
            raise RuntimeError("Login did not complete")
        account = self.call("account/read", refreshToken=False)["account"]
        if account["type"] != "chatgpt":
            raise RuntimeError("Expected managed ChatGPT sign-in")
        print("ChatGPT plan:", account.get("planType"), flush=True)

    def turn(self, step, prompt, media=()):
        self.text.clear()
        self.usage = None
        start = self.call(
            "turn/start",
            threadId=self.thread,
            input=[{"type": "text", "text": prompt, "text_elements": []}, *media],
            effort="low",
        )
        done = self.wait(event="turn/completed")["turn"]
        if done["id"] != start["turn"]["id"] or done["status"] != "completed" or not self.usage:
            raise RuntimeError(f"{step}: missing completion or usage")
        # A generation can span multiple requests. Count cumulative deltas once.
        counts = {
            k: self.usage[k] - self.previous.get(k, 0)
            for k in ("inputTokens", "cachedInputTokens", "outputTokens", "cacheWriteInputTokens")
        }
        self.previous = self.usage
        counts["uncached"] = counts["inputTokens"] - counts["cachedInputTokens"]
        print(json.dumps(dict(step=step, **counts)), flush=True)
        return re.sub("[^A-Z]", "", self.text[-1].upper()) if self.text else ""

    def run(self, parts, output):
        models = self.call("model/list", includeHidden=True)["data"]
        if not any(m["model"] == MODEL and {"audio", "image"} <= set(m["inputModalities"]) for m in models):
            raise RuntimeError("Astra with audio and images not listed")
        if not self.call("modelProvider/capabilities/read")["imageGeneration"]:
            raise RuntimeError("Image generation not advertised")
        session = self.call("thread/start", model=MODEL, ephemeral=True, allowProviderModelFallback=False)
        if session["model"] != MODEL or session["modelProvider"] != "openai":
            raise RuntimeError("Unexpected model or provider")
        self.thread = session["thread"]["id"]
        self.previous = {}
        self.turn("warm", "Reply with just OK. No tools.")
        answer = self.turn(
            "clip",
            "These frames and sound are from the same 4.5s clip. Give only the solid color and the six beeps using H for high and L for low in order. Do not call tools.",
            parts,
        )
        if answer != "REDHHLLLH":
            raise RuntimeError("Wrong clip description. Stopping before generation.")
        if self.turn("reverse", "Repeat only the color and reversed beep sequence. No tools.") != "REDHLLLHH":
            raise RuntimeError("Incorrect recall. Stopping before generation.")
        self.turn(
            "generate",
            "Use built-in image generation exactly once. Make a square icon: a solid circle in the color of that clip on white with one black dot inside it per beep. No text. Do not use other tools.",
        )
        if len(self.images) != 1 or not self.images[0].startswith(b"\x89PNG\r\n\x1a\n"):
            raise RuntimeError("Expected one completed PNG")
        with output.open("xb") as file:
            file.write(self.images[0])
        if self.turn("recall", "Give just the original sequence in order, no tools.") != "HHLLLH":
            raise RuntimeError("Recall after generation failed")
        print("Inspect the PNG for a red circle with six black dots on white.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--server", type=Path, required=True, help="Executable in the unpacked app-server package"
    )
    parser.add_argument("--output", type=Path, required=True, help="New PNG path")
    parser.add_argument(
        "--live", action="store_true", required=True, help="Use ChatGPT plan and image allowance"
    )
    args = parser.parse_args()
    if args.output.exists() or not args.output.parent.is_dir():
        parser.error("Choose an unused PNG path in an existing folder")
    server = args.server.resolve(strict=True)
    if not server.with_name("codex-code-mode-host").is_file():
        parser.error("Use the full app-server package including Code Mode host")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        parts = clip(root)
        home = root / "profile"
        home.mkdir(mode=0o700)
        work = root / "work"
        work.mkdir()
        with subprocess.Popen(
            [server, "--forced-login-method", "chatgpt", "-c", 'cli_auth_credentials_store="file"'],
            cwd=work,
            env=dict(os.environ, CODEX_HOME=str(home)),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        ) as proc:
            session = Session(proc)
            try:
                session.login()
                try:
                    session.run(parts, args.output)
                finally:
                    session.call("account/logout")
                    if session.call("account/read", refreshToken=False)["account"] is not None:
                        raise RuntimeError("Could not verify sign-out")
            finally:
                proc.stdin.close()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()


if __name__ == "__main__":
    main()
