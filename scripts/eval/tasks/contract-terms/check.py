import re
import zipfile


def text(xml):
    return "".join(re.findall(r"<w:t(?: [^>]*)?>([^<]*)</w:t>", xml))


def check(project, original, answer):
    old = zipfile.ZipFile(original / "contract.docx")
    new = zipfile.ZipFile(project / "contract.docx")
    before, after = (z.read("word/document.xml").decode() for z in (old, new))
    split = re.compile(r"<w:p[ >].*?</w:p>", re.S)
    first, last = split.findall(before), split.findall(after)
    if len(first) != len(last):
        yield "The document has another number of paragraphs"
        return
    expected = [text(p) for p in first]
    expected = ["1,350" if t == "1,200" else
                t.replace("30 days", "45 days") if "notice" in t else t for t in expected]
    wrong = [t for p, t in zip(last, expected) if text(p) != t]
    if wrong:
        yield f"{len(wrong)} paragraphs differ from the expected text, first: {wrong[0]!r}"

    def style(paragraphs):
        return [(re.findall(r'<w:pStyle w:val="([^"]*)"', p), text("".join(
            re.findall(r"<w:r>(?=<w:rPr>(?:(?!</w:rPr>).)*<w:b/>).*?</w:r>", p, re.S))))
            for p in paragraphs]

    if [a for a, _ in style(first)] != [a for a, _ in style(last)]:
        yield "Paragraph styles changed"
    bold = [b.replace("30 days", "45 days") for _, b in style(first)]
    if bold != [b for _, b in style(last)]:
        yield "Bold text changed"
    for name in ("word/header1.xml", "word/styles.xml"):
        if name not in new.namelist() or text(old.read(name).decode()) != text(new.read(name).decode()):
            yield f"{name} changed"
