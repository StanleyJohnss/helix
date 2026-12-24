#!/usr/bin/env python3
"""Opens, edits and compares real files in an isolated copy of the app.

Run scripts/build.sh --fixture first. An optional argument is a folder for screenshots.
"""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "macos/UI")]
from check import interface
from load import call, launch, wait_for


def pdf(path):
    objects = [b"<</Type/Catalog/Pages 2 0 R>>", b"<</Type/Pages/Kids[3 0 R]/Count 1>>",
               b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 420 594]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>",
               b"<</Length 58>>stream\nBT /F 20 Tf 50 500 Td (Signed agreement, page one) Tj ET \nendstream",
               b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>"]
    out, offsets = b"%PDF-1.4\n", []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj%s endobj\n" % (number, body)
    start = len(out)
    out += b"xref\n0 6\n0000000000 65535 f \n" + b"".join(b"%010d 00000 n \n" % o for o in offsets)
    path.write_bytes(out + b"trailer<</Size 6/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF" % start)


def main():
    shots = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else None
    with tempfile.TemporaryDirectory(prefix="helix-docs-", dir="/tmp") as directory:
        home = Path(directory).resolve()
        files = home.parent / (home.name + "-files")
        subprocess.run(["cargo", "run", "-q", "-p", "helix-documents", "--example", "samples", "--", files], cwd=ROOT, check=True)
        service = launch(home, "helix-service")
        try:
            (files / "notes.md").write_text("# Notes\n\nCall the **supplier** on Friday.\n\n- [x] Send the draft\n- [ ] Book the room\n\n```swift\nlet total = 4\n```\n")
            (files / "main.py").write_text("def total(rows):\n    # Sum of all rows\n    return sum(row.value for row in rows)\n")
            (files / "data.csv").write_text("city,people\nParis,2100000\nKyiv,2950000\n")
            pdf(files / "agreement.pdf")
            wait_for(lambda: (home / "control.sock").exists(), "Service did not start")

            def doc(name, **args):
                return {"cmd": "document", "path": str(files / name), **args}

            def shot(name, dark=False, width=1280):
                return {"cmd": "capture", "name": name, "width": width, "height": 820, "dark": dark}

            rows = interface(home, [
                {"cmd": "newChat"},
                doc("report.docx"), shot("word"),
                doc("report.docx", changes=[{"at": "p=2", "text": "Revenue grew by 21%."}]),
                doc("budget.xlsx", expect="January"), shot("excel"),
                doc("budget.xlsx", changes=[{"at": "cells=Budget!B2", "value": 20000}]), shot("excel-dark", dark=True),
                doc("deck.pptx"), shot("slides"),
                doc("deck.pptx", changes=[{"find": "18%", "replace": "21%"}]),
                doc("notes.md"), shot("markdown"),
                doc("notes.md", changes=[{"find": "Friday", "replace": "Monday"}]),
                doc("main.py"), shot("code", dark=True),
                doc("data.csv", changes=[{"at": "cells=data!B2", "value": 2200000}]),
                doc("agreement.pdf", at="page=1"), shot("pdf"),
                doc("report.docx", compare="v1"), shot("compare"), shot("narrow", width=760),
            ])
            if shots:
                shots.mkdir(parents=True, exist_ok=True)
                for image in home.glob("*.png"):
                    shutil.copy(image, shots)
            seen = [row for row in rows if "document" in row]
            texts = {}
            for row in seen:
                assert row["load"] == "ready" and not row["notice"], row
                texts.setdefault(row["document"], []).append(row)
            assert "Quarterly report" in texts["report.docx"][0]["text"]
            assert "January" in texts["budget.xlsx"][0]["text"]
            assert "Quarterly review" in texts["deck.pptx"][0]["text"]
            assert "supplier" in texts["notes.md"][0]["text"]
            for name in ["report.docx", "budget.xlsx", "deck.pptx", "notes.md"]:
                assert texts[name][1]["versions"] == texts[name][0]["versions"] + 1, texts[name]
            assert texts["report.docx"][2]["review"] >= 1
            assert "Monday" in (files / "notes.md").read_text()
            assert "Paris,2200000" in (files / "data.csv").read_text()
            with zipfile.ZipFile(files / "report.docx") as word:
                assert b"21%" in word.read("word/document.xml")
            assert not texts["agreement.pdf"][0]["editable"]
            print("Passed opening, editing and comparing Word, Excel, PowerPoint, Markdown, code, CSV and PDF files")
            call(home, "stop")
            assert service.wait(timeout=15) == 0
        finally:
            if service.poll() is None:
                service.terminate()
                service.wait(timeout=10)
            shutil.rmtree(files, ignore_errors=True)


if __name__ == "__main__":
    main()
