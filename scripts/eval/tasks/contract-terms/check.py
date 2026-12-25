import xml.etree.ElementTree as xml
import zipfile

W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"


def shape(node):
    """An element without what doesn't show: prefixes, revision IDs and the
    way in which text of one format is split into runs."""
    attributes = sorted((key, value) for key, value in node.items()
                        if not key.startswith(W + "rsid") and not key.endswith("}space"))
    parts = []
    for child in node:
        if child.tag == W + "proofErr":
            continue
        if child.tag == W + "r":
            style = child.find(W + "rPr")
            style = shape(style) if style is not None and len(style) else None
            for item in child:
                if item.tag == W + "rPr":
                    continue
                if item.tag != W + "t":
                    parts.append(("run", style, shape(item)))
                elif parts and parts[-1][:2] == ("text", style):
                    parts[-1] = ("text", style, parts[-1][2] + (item.text or ""))
                elif item.text:
                    parts.append(("text", style, item.text))
        else:
            parts.append(shape(child))
    return (node.tag, attributes, parts)


def text(paragraph):
    return "".join(node.text or "" for node in paragraph.iter(W + "t"))


def check(project, original, answer):
    old = zipfile.ZipFile(original / "contract.docx")
    new = zipfile.ZipFile(project / "contract.docx")
    before, after = (xml.fromstring(z.read("word/document.xml")) for z in (old, new))
    for node in before.iter(W + "t"):
        if node.text == "1,200":
            node.text = "1,350"
        elif "notice" in node.text:
            node.text = node.text.replace("30 days", "45 days")
    first, last = ([text(p) for p in tree.iter(W + "p")] for tree in (before, after))
    if len(first) != len(last):
        yield "The document has another number of paragraphs"
        return
    wrong = [a for a, b in zip(first, last) if a != b]
    if wrong:
        yield f"{len(wrong)} paragraphs differ from the expected text, first: {wrong[0]!r}"
    elif shape(before) != shape(after):
        yield "The formatting changed"
    for name in ("word/header1.xml", "word/styles.xml", "word/_rels/document.xml.rels"):
        if name not in new.namelist():
            yield f"{name} is missing"
        elif shape(xml.fromstring(old.read(name))) != shape(xml.fromstring(new.read(name))):
            yield f"{name} changed"
