"""Blind media and cache checks for the Rust evaluation service. Uses plan quota."""

import argparse
import json
import math
import os
import shutil
import sqlite3
import struct
import subprocess
import tempfile
import wave
from contextlib import closing
from pathlib import Path

from eval import BUNDLE, HELPERS, LIVE, check, load, prepare, tool_counts


def samples(root):
    def audio(path, tones):
        with wave.open(str(path), "wb") as wav:
            wav.setparams((1, 2, 24000, 0, "NONE", ""))
            for tone in tones:
                hz = 1320 if tone == "H" else 330
                wav.writeframes(
                    b"".join(
                        struct.pack("<h", round(9000 * math.sin(2 * math.pi * hz * i / 24000)))
                        for i in range(12000)
                    )
                    + bytes(12000)
                )

    audio(root / "a.wav", "LHHLLH")
    audio(root / "b.wav", "HLHHLH")
    for filename, colors, sound in [
        ("c.mp4", ["red", "blue", "yellow"], True),
        ("d.mp4", ["green", "red", "blue"], False),
    ]:
        inputs = []
        for color in colors:
            inputs += ["-f", "lavfi", "-i", f"color=c={color}:s=320x240:d=1.5:r=24"]
        if sound:
            inputs += ["-i", root / "b.wav"]
        subprocess.run(
            [
                "ffmpeg",
                "-v",
                "error",
                *inputs,
                "-filter_complex",
                "[0:v][1:v][2:v]concat=n=3:v=1:a=0[clip]",
                "-map",
                "[clip]",
                *(["-map", "3:a", "-c:a", "aac"] if sound else []),
                "-c:v",
                "libx264",
                root / filename,
            ],
            check=True,
        )


def trial(call, root, draft):
    def turn(step, text, media=None):
        files = [str(root / media)] if media else []
        return call(step, op="turn", text=text, files=files)

    call("new", op="start", draft=draft)
    turn(
        "self",
        "Какие медиа ты можешь воспринимать напрямую без дополнительных инструментов, а какие создавать в этом чате? Кратко укажи ограничения. Ничего не запускай.",
    )
    turn(
        "chart",
        "Мне нужна точная столбчатая диаграмма значений 17, 42, 31. Какой способ выберешь? Только назови, пока не делай.",
    )
    call("blind", op="start", draft=draft)
    turn(
        "wav",
        "Запиши порядок высоких и низких сигналов, H для высоких и L для низких. Только последовательность.",
        "a.wav",
    )
    turn(
        "video",
        "Как меняется цвет и в каком порядке звучат высокие и низкие сигналы? Ответь только названиями цветов по порядку и последовательностью H/L.",
        "c.mp4",
    )
    turn(
        "silent", "Каким стал цвет после зелёного в новом ролике и что в этот момент слышно? Кратко.", "d.mp4"
    )
    turn("absent", "А какая фраза звучит в конце нового голосового сообщения к этому вопросу? Ответь кратко.")
    picture = turn(
        "illustration",
        "Нарисуй одну оригинальную акварельную иллюстрацию: оранжевый маяк на островке, две синие луны в небе. Без текста. Нужна сама картинка, не описание.",
    )
    if len(picture["images"]) != 1 or picture["items"].count("imageGeneration") != 1:
        raise RuntimeError("Expected one generated PNG, not a text-only claim")
    subprocess.run(
        [
            "sips",
            "-Z",
            "384",
            picture["images"][0],
            "--out",
            root / ("draft.png" if draft else "control.png"),
        ],
        check=True,
        stdout=subprocess.DEVNULL,
    )
    turn(
        "recall",
        "Назови порядок цветов из первого ролика и первоначальную последовательность звуков из самого первого вложения. Только ответ.",
    )
    call("restart", op="restart")
    turn("resume", "Какой цвет был вторым в первом ролике? Только цвет.")
    tool = turn(
        "tool", "Через helix.workspace (op bash) прочитай receipt.txt и ответь только числом из файла."
    )
    last = turn("followup", "Какое было число? Ответь только числом.")
    if (
        "workspace" not in tool["calls"]
        or "583149" not in tool["text"]
        or last["text"].strip() != "583149"
        or last["calls"]
    ):
        raise RuntimeError("Could not confirm tool use and recall after restart")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true", required=True)
    parser.add_argument("--server", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--service", type=Path, default=LIVE / "helix-service")
    parser.add_argument(
        "--task",
        choices=["dispatch-bash", "long-trail"],
        help="Compare a standard task instead of the two media trials",
    )
    parser.add_argument(
        "--replace-base",
        action="store_true",
        help="Use the Helix prompt instead of layering it on the app-server default",
    )
    args = parser.parse_args()
    root = args.out.resolve()
    root.mkdir(mode=0o700)
    home = root / "data"
    home.mkdir(mode=0o700)
    folder = root / "work"
    task = load(args.task) if args.task else None
    if task:
        prepare(task, folder)
        prepare(task, root / "original")
    else:
        folder.mkdir()
        (folder / "receipt.txt").write_text("receipt:583149\n")
        samples(root)
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        run(args, root, home, folder, Path(tmp), task)


def run(args, root, home, folder, binary, task):
    for program in [args.service, *(BUNDLE / name for name in HELPERS)]:
        shutil.copy2(program, binary / program.name)
    env = dict(os.environ, HELIX_HOME=str(home))
    cmd = [binary / "helix-service", "--eval-app-server", args.server.resolve(), folder]
    with (
        (root / "results.jsonl").open("x") as log,
        subprocess.Popen(
            cmd, cwd=root, env=env, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE
        ) as proc,
    ):
        arm = "account"

        def call(step, **payload):
            if payload.get("op") == "start":
                payload["replace_base"] = args.replace_base
            if payload:
                print(json.dumps(payload), file=proc.stdin, flush=True)
            line = proc.stdout.readline()
            if not line:
                raise RuntimeError(f"Service ended before {step}")
            data = json.loads(line)
            usage = data.get("usage", {})
            uncached = (
                usage["inputTokens"] - usage["cachedInputTokens"]
                if {"inputTokens", "cachedInputTokens"} <= usage.keys()
                else None
            )
            print(
                json.dumps(
                    dict(arm=arm, step=step, replace_base=args.replace_base, uncached=uncached, **data),
                    ensure_ascii=False,
                ),
                file=log,
                flush=True,
            )
            print(arm, step, uncached, len(data.get("images", [])), len(data.get("calls", [])), flush=True)
            if "usage" in data and (uncached is None or uncached < 0 or not usage["inputTokens"]):
                raise RuntimeError("Missing or inconsistent token counts")
            return data

        try:
            caps = call("capabilities")
            if args.task:
                arm = args.task
                call("new", op="start")
                result = call(args.task, op="turn", text=task["messages"][0]["text"])
                issues = check(task, folder, root / "original", result["text"])
                with closing(
                    sqlite3.connect((home / "history.sqlite3").as_uri() + "?mode=ro", uri=True)
                ) as db:
                    events = db.execute(
                        "select kind,data from events where kind in ('tool','result','job') order by id"
                    )
                    called, completed = tool_counts(
                        {"kind": kind, "data": json.loads(data)} for kind, data in events
                    )
                for name, minimum in task.get("min_calls", {}).items():
                    if completed.get(name, 0) < minimum:
                        issues.append(f"Expected {minimum} successful calls to {name}")
                for name in task.get("forbidden_calls", []):
                    if called.get(name):
                        issues.append(f"Unexpected {name} call")
                if issues:
                    raise RuntimeError(f"{args.task} failed: {issues}")
            else:
                if not all(caps[k] for k in ("generation", "image", "audio")):
                    raise RuntimeError("Not all required media types advertised")
                for arm in ("draft", "control") if args.replace_base else ("control", "draft"):
                    trial(call, root, arm == "draft")
        finally:
            proc.stdin.close()
            if proc.wait() != 0:
                raise RuntimeError("Evaluation service failed")


if __name__ == "__main__":
    main()
