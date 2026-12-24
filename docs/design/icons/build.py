#!/usr/bin/env python3
"""Rebuild index.html from the icon table in macos/UI/StepIcons.swift."""
import html
import re
from pathlib import Path

here = Path(__file__).resolve().parent
source = (here.parents[2] / "macos/UI/StepIcons.swift").read_text()
rows = re.findall(r"^        case \.(\w+): HelixStepArt\((.*)\)$", source, re.M)


def svg_path(data):
    out = []
    for part in data.split():
        op, values = part[0], [float(v) for v in part[1:].split(",") if v]
        if op in "ML":
            out.append(f"{op}{values[0]} {values[1]}")
        elif op == "C":
            out.append("C" + " ".join(map(str, values)))
        elif op == "Z":
            out.append("Z")
        elif op == "O":
            x, y, r = values
            out.append(f"M{x - r} {y}a{r} {r} 0 1 0 {2 * r} 0a{r} {r} 0 1 0 {-2 * r} 0Z")
        elif op == "R":
            x, y, w, h, r = values
            out.append(f"M{x + r} {y}h{w - 2 * r}a{r} {r} 0 0 1 {r} {r}v{h - 2 * r}a{r} {r} 0 0 1 {-r} {r}"
                       f"h{2 * r - w}a{r} {r} 0 0 1 {-r} {-r}v{2 * r - h}a{r} {r} 0 0 1 {r} {-r}Z")
    return "".join(out)


def motion(text):
    """CSS class, inline style and label for one motion."""
    text = text or ".blink"
    name = re.search(r"\.(blink|draw|shift|pulse|spin|flip|grow)", text).group(1)
    numbers = [float(n) for n in re.findall(r"(?:x|y): (-?[\d.]+)", text)]
    style = ""
    if name == "shift":
        style = f"--x:{numbers[0]}px;--y:{numbers[1]}px"
    elif name in ("pulse", "spin"):
        style = f"transform-origin:{numbers[0]}px {numbers[1]}px"
    elif name == "flip":
        style = f"transform-origin:{numbers[0]}px 8px"
    elif name == "grow":
        style = f"transform-origin:8px {numbers[0]}px"
    return name, style


cards = []
for kind, arguments in rows:
    fields = dict(re.findall(r'(base|baseFill|mover|moverFill): "([^"]*)"', arguments))
    found = re.search(r"motion: (.*)$", arguments)
    name, style = motion(found.group(1) if found else "")
    parts = {key: svg_path(fields.get(key, "")) for key in ("base", "baseFill", "mover", "moverFill")}
    dash = ' pathLength="1"' if name == "draw" else ""
    glyph = (f'<path d="{parts["base"]}"/><path class="f" d="{parts["baseFill"]}"/>'
             f'<g class="m {name}" style="{style}"><path{dash} d="{parts["mover"]}"/>'
             f'<path class="f" d="{parts["moverFill"]}"/></g>')
    drawings = "".join(
        f'<svg class="{state}" viewBox="0 0 16 16"><g class="glyph">{glyph}</g>'
        + ('<path class="x" d="M10.75 10.75l3.5 3.5m0-3.5-3.5 3.5"/>' if state == "failed" else "")
        + "</svg>"
        for state in ("idle", "running", "success", "failed"))
    cards.append(f"<figure><div>{drawings}</div><figcaption><b>{html.escape(kind)}</b>"
                 f"<span>{name}</span></figcaption></figure>")

(here / "index.html").write_text(f"""<!doctype html>
<meta charset="utf-8"><meta name="viewport" content="width=device-width">
<title>Helix step icons</title>
<style>
:root{{color-scheme:light dark;--ink:light-dark(#4a4f58,#c6c9d0);--bad:light-dark(#c23a31,#ff6b61)}}
body{{font:13px system-ui;margin:32px;max-width:1100px}}
h1{{font-size:20px}} p{{color:var(--ink)}}
main{{display:grid;grid-template-columns:repeat(auto-fill,minmax(230px,1fr));gap:12px}}
figure{{margin:0;border:1px solid light-dark(#e3e5e9,#2d3036);border-radius:10px;padding:14px}}
figure div{{display:flex;justify-content:space-between}}
figcaption{{display:flex;justify-content:space-between;margin-top:10px;color:var(--ink)}}
svg{{width:32px;height:32px;fill:none;stroke:var(--ink);stroke-width:1.4;stroke-linecap:round;stroke-linejoin:round;overflow:visible}}
svg .f{{fill:var(--ink)}}
.failed{{stroke:var(--bad)}} .failed .f{{fill:var(--bad)}}
.failed .glyph{{mask:radial-gradient(circle at 12.5px 12.5px,#0000 4.25px,#000 4.3px)}}
.success .glyph{{transform-origin:8px 8px;animation:settle 2.4s ease-out infinite}}
.running .blink{{animation:blink 1.2s ease-in-out infinite}}
.running .draw>path:first-child{{stroke-dasharray:1;animation:draw 1.1s ease-in-out infinite}}
.running .shift{{animation:shift 1.4s ease-in-out infinite}}
.running .pulse{{animation:pulse 1.3s ease-in-out infinite}}
.running .spin{{animation:spin 2.2s linear infinite}}
.running .flip{{animation:flip 1.6s ease-in-out infinite}}
.running .grow{{animation:grow 1.4s ease-in-out infinite}}
@keyframes blink{{50%{{opacity:1}}75%{{opacity:.15}}}}
@keyframes draw{{0%{{stroke-dashoffset:.95}}50%,100%{{stroke-dashoffset:0}}}}
@keyframes shift{{50%{{transform:translate(var(--x),var(--y))}}}}
@keyframes pulse{{0%,100%{{transform:scale(.72);opacity:.4}}50%{{transform:scale(1.08);opacity:1}}}}
@keyframes spin{{to{{transform:rotate(1turn)}}}}
@keyframes flip{{50%{{transform:scaleX(.1)}}}}
@keyframes grow{{0%,100%{{transform:scaleY(.45)}}50%{{transform:scaleY(1)}}}}
@keyframes settle{{0%{{transform:scale(.82)}}8%{{transform:scale(1.14)}}16%,100%{{transform:none}}}}
@media (prefers-reduced-motion:reduce){{*{{animation:none!important}}}}
</style>
<h1>Helix step icons</h1>
<p>One family on a 16 pt grid with a 1.4 pt line. Each card shows idle, running, success and failed.
Generated by <code>build.py</code> from <code>macos/UI/StepIcons.swift</code>.</p>
<main>
{chr(10).join(cards)}
</main>
""")
print(f"{len(cards)} icons")
