#!/usr/bin/env python3
"""Build helix-document and exercise it on PDFs and images generated here."""

import json
import os
from pathlib import Path
import signal
import struct
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]

FIXTURES = r'''
import AppKit
import PDFKit

let out = CommandLine.arguments[1]
func draw(_ text: String, _ context: CGContext, _ point: CGPoint, _ size: CGFloat) {
    let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: [
        .font: NSFont(name: "Helvetica", size: size)!, .foregroundColor: NSColor.black]))
    context.textPosition = point
    CTLineDraw(line, context)
}
func pdf(_ name: String, _ options: [CFString: Any] = [:], _ pages: Int, _ body: (CGContext, Int) -> Void) {
    var box = CGRect(x: 0, y: 0, width: 612, height: 792)
    let context = CGContext(URL(fileURLWithPath: out + "/" + name) as CFURL, mediaBox: &box, options as CFDictionary)!
    for page in 1...pages {
        context.beginPDFPage(nil)
        body(context, page)
        context.endPDFPage()
    }
    context.closePDF()
}
pdf("text.pdf", [:], 3) { context, page in
    draw("Quarterly revenue report, page \(page)", context, CGPoint(x: 72, y: 700), 18)
    draw(page == 2 ? "Выручка выросла на двенадцать процентов" : "Costs stayed flat this year", context, CGPoint(x: 72, y: 660), 14)
}
let turned = PDFDocument(url: URL(fileURLWithPath: out + "/text.pdf"))!
turned.page(at: 2)!.rotation = 90
turned.write(toFile: out + "/turned.pdf")

let bitmap = CGContext(data: nil, width: 1700, height: 2200, bitsPerComponent: 8, bytesPerRow: 0,
                       space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
bitmap.setFillColor(.white)
bitmap.fill(CGRect(x: 0, y: 0, width: 1700, height: 2200))
draw("Invoice number 48213", bitmap, CGPoint(x: 200, y: 1900), 80)
draw("Оплата получена полностью", bitmap, CGPoint(x: 200, y: 1600), 70)
draw("Zapłacono w całości", bitmap, CGPoint(x: 200, y: 1300), 70)
let image = bitmap.makeImage()!
pdf("scan.pdf", [:], 1) { context, _ in context.draw(image, in: CGRect(x: 0, y: 0, width: 612, height: 792)) }
pdf("long.pdf", [:], 50) { context, _ in context.draw(image, in: CGRect(x: 0, y: 0, width: 612, height: 792)) }
pdf("locked.pdf", [kCGPDFContextUserPassword: "secret", kCGPDFContextOwnerPassword: "owner"], 1) { context, _ in
    draw("Secret contents here", context, CGPoint(x: 72, y: 700), 18)
}
// A camera frame stored on its side: 4000 x 3000 pixels, shown 3000 x 4000.
let frame = CGContext(data: nil, width: 4000, height: 3000, bitsPerComponent: 8, bytesPerRow: 0,
                      space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
let side = CGImageDestinationCreateWithURL(URL(fileURLWithPath: out + "/side.jpg") as CFURL,
                                           "public.jpeg" as CFString, 1, nil)!
CGImageDestinationAddImage(side, frame.makeImage()!, [kCGImagePropertyOrientation: 6] as CFDictionary)
guard CGImageDestinationFinalize(side) else { fatalError("side.jpg") }
let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])!
try! png.write(to: URL(fileURLWithPath: out + "/scan.png"))
'''


def png_size(path):
    header = path.read_bytes()[:24]
    assert header[:8] == b"\x89PNG\r\n\x1a\n", path
    return struct.unpack(">II", header[16:24])


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def outlives_nobody(helper, scan):
    """A service that is killed leaves no helper recognizing pages."""
    parent = subprocess.Popen(
        ["/bin/sh", "-c", '"$0" text "$1" 1 50 >/dev/null & echo $!; wait', str(helper), str(scan)],
        stdout=subprocess.PIPE,
    )
    pid = int(parent.stdout.readline())
    time.sleep(1.5)
    assert alive(pid), "the helper finished too soon to test"
    parent.kill()
    parent.wait()
    started = time.monotonic()
    while alive(pid):
        if time.monotonic() - started > 3:
            os.kill(pid, signal.SIGKILL)
            raise AssertionError("the helper went on without its parent")
        time.sleep(0.05)


def main():
    with tempfile.TemporaryDirectory(prefix="helix-document-") as temp:
        scratch = Path(temp)
        app = scratch / "Helix.app"
        (app / "Contents/MacOS").mkdir(parents=True)
        subprocess.run([ROOT / "macos/Documents/build.sh", app], check=True, capture_output=True)
        helper = app / "Contents/MacOS/helix-document"
        source = scratch / "fixtures.swift"
        source.write_text(FIXTURES)
        subprocess.run(["xcrun", "swift", source, scratch], check=True)

        def run(*args, fails=None):
            result = subprocess.run([helper, *map(str, args)], capture_output=True, timeout=200)
            if fails:
                assert result.returncode != 0 and fails in result.stderr.decode(), result
                return []
            assert result.returncode == 0, result.stderr.decode()
            return [json.loads(line) for line in result.stdout.splitlines()]

        pages = run("text", scratch / "text.pdf")
        assert [p["page"] for p in pages] == [1, 2, 3] and all(p["pages"] == 3 for p in pages)
        assert not any(p["ocr"] for p in pages) and "Выручка выросла" in pages[1]["text"], pages
        assert (pages[0]["width"], pages[0]["height"]) == (612, 792)
        assert [p["page"] for p in run("text", scratch / "text.pdf", 2, 1)] == [2]
        run("text", scratch / "text.pdf", 9, fails="3 pages")

        turned = run("text", scratch / "turned.pdf", 3, 1)[0]
        assert (turned["width"], turned["height"]) == (792, 612)

        found = run("find", scratch / "text.pdf", "REVENUE")
        assert [m["page"] for m in found] == [1, 2, 3]
        x, y, w, h = found[0]["rect"]
        assert 0.1 < x < 0.5 and 0.08 < y < 0.13 and 0.05 < w < 0.3 and 0.01 < h < 0.05, found[0]
        assert [m["page"] for m in run("find", scratch / "text.pdf", "выручка", "1,2")] == [2]
        # After a 90 degree turn the line runs down the right side of the page.
        x, y, w, h = run("find", scratch / "turned.pdf", "revenue", "3")[0]["rect"]
        assert x > 0.8 and h > w, (x, y, w, h)

        scan = run("text", scratch / "scan.pdf")[0]
        assert scan["ocr"], scan
        for expected in ("48213", "Оплата получена", "całości"):
            assert expected in scan["text"], scan["text"]
        line = next(l for l in scan["lines"] if "48213" in l["text"])
        assert 0.05 < line["rect"][0] < 0.2 and 0.08 < line["rect"][1] < 0.2, line
        assert run("find", scratch / "scan.pdf", "48213")[0]["page"] == 1

        run("text", scratch / "locked.pdf", fails="password protected")
        run("text", scratch / "scan.png", fails="could not be read")

        out = scratch / "page.png"
        run("image", scratch / "text.pdf", 1, out)
        assert max(png_size(out)) == 2000
        run("image", scratch / "turned.pdf", 3, out)
        assert png_size(out)[0] == 2000 and png_size(out)[1] < 2000
        run("image", scratch / "text.pdf", 1, out, "0,0,0.5,0.25")
        width, height = png_size(out)
        assert width == 2000 and abs(height - 1294) < 4, (width, height)
        run("image", scratch / "scan.png", 1, out, "0,0,0.5,0.5")
        assert png_size(out) == (850, 1100), png_size(out)
        run("image", scratch / "scan.png", 1, scratch / "photo.jpg")
        assert (scratch / "photo.jpg").read_bytes()[:3] == b"\xff\xd8\xff"
        run("image", scratch / "side.jpg", 1, out, "0,0,1,0.1")
        assert png_size(out) == (2000, 267), png_size(out)
        run("image", scratch / "text.pdf", 7, out, fails="3 pages")
        outlives_nobody(helper, scratch / "long.pdf")
        print("helix-document: text, OCR, find, image, refusals and parent exit passed.")


if __name__ == "__main__":
    main()
