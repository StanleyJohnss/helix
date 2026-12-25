#!/usr/bin/env python3
"""Write the files check-service.sh opens. Standard library only, and the same
bytes every run. The Office packages are written here, not by Helix.

    /usr/bin/python3 -B macos/Workspace/Tests/service-fixtures.py <folder>
"""

from pathlib import Path
import struct
import sys
import zipfile
import zlib

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
S = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
P = "http://schemas.openxmlformats.org/presentationml/2006/main"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
TYPES = "application/vnd.openxmlformats-officedocument."
NOTE = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n')


def relations(*items):
    body = "".join(f'<Relationship Id="rId{i}" Type="{R}/{kind}" Target="{target}"/>'
                   for i, (kind, target) in enumerate(items, 1))
    return f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>'


def package(path, main, parts, types):
    overrides = "".join(f'<Override PartName="/{name}" ContentType="{TYPES}{kind}+xml"/>'
                        for name, kind in types.items())
    parts = {
        "[Content_Types].xml":
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/>'
            f'<Default Extension="png" ContentType="image/png"/>{overrides}</Types>',
        "_rels/.rels": relations(("officeDocument", main)),
        **parts,
    }
    with zipfile.ZipFile(path, "w") as archive:
        for name, data in parts.items():
            info = zipfile.ZipInfo(name, (2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, data if isinstance(data, bytes) else NOTE + data)


def memo(path):
    def paragraph(text, properties=""):
        return f"<w:p><w:pPr>{properties}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"

    def item(text, level):
        return paragraph(text, f'<w:pStyle w:val="ListBullet"/><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="1"/></w:numPr>')

    body = (paragraph("Quarterly memo", '<w:pStyle w:val="Heading1"/>')
            + paragraph("Revenue grew by twelve percent.")
            + item("Renewals closed early", 0) + item("Two contracts moved", 1)
            + '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/>'
              '<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>')
    levels = "".join(
        f'<w:lvl w:ilvl="{i}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/>'
        f'<w:pPr><w:ind w:left="{720 * (i + 1)}" w:hanging="360"/></w:pPr></w:lvl>' for i in range(2))
    styles = (f'<w:styles xmlns:w="{W}">'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
              '<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>'
              '<w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="36"/></w:rPr></w:style>'
              '<w:style w:type="paragraph" w:styleId="ListBullet"><w:name w:val="List Bullet"/><w:basedOn w:val="Normal"/></w:style>'
              '</w:styles>')
    package(path, "word/document.xml", {
        "word/document.xml": f'<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>',
        "word/styles.xml": styles,
        "word/numbering.xml":
            f'<w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0">{levels}</w:abstractNum>'
            '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>',
        "word/_rels/document.xml.rels": relations(("styles", "styles.xml"), ("numbering", "numbering.xml")),
    }, {"word/document.xml": "wordprocessingml.document.main",
        "word/styles.xml": "wordprocessingml.styles",
        "word/numbering.xml": "wordprocessingml.numbering"})


def budget(path):
    def text(cell, value):
        return f'<c r="{cell}" t="inlineStr"><is><t>{value}</t></is></c>'

    rows = [f'<row r="1">{text("A1", "Item")}{text("B1", "Amount")}</row>']
    rows += [f'<row r="{n + 1}">{text(f"A{n + 1}", f"item {n}")}<c r="B{n + 1}"><v>{n}</v></c></row>'
             for n in range(1, 1501)]
    rows.append(f'<row r="1502">{text("A1502", "Total")}<c r="B1502"><f>SUM(B2:B1501)</f><v>{1500 * 1501 // 2}</v></c></row>')
    package(path, "xl/workbook.xml", {
        "xl/workbook.xml": f'<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/_rels/workbook.xml.rels": relations(("worksheet", "worksheets/sheet1.xml"), ("styles", "styles.xml")),
        "xl/worksheets/sheet1.xml": f'<worksheet xmlns="{S}"><dimension ref="A1:B1502"/><sheetData>{"".join(rows)}</sheetData></worksheet>',
        "xl/styles.xml":
            f'<styleSheet xmlns="{S}"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts>'
            '<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>'
            '<borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs>'
            '<cellXfs count="1"><xf xfId="0"/></cellXfs>'
            '<cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>',
    }, {"xl/workbook.xml": "spreadsheetml.sheet.main",
        "xl/worksheets/sheet1.xml": "spreadsheetml.worksheet",
        "xl/styles.xml": "spreadsheetml.styles"})


def png(width, height):
    """Two halves, so a crop to the right one is visible."""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    row = b"\0" + b"\xc0\x40\x40" * (width // 2) + b"\x40\x80\xc0" * (width - width // 2)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(row * height)) + chunk(b"IEND", b""))


def deck(path):
    spaces = f'xmlns:a="{A}" xmlns:p="{P}" xmlns:r="{R}"'

    def frame(tag, x, y, cx, cy):
        return f'<{tag}:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></{tag}:xfrm>'

    def words(number, name, place, box, paragraphs):
        return (f'<p:sp><p:nvSpPr><p:cNvPr id="{number}" name="{name}"/><p:cNvSpPr/><p:nvPr>{place}</p:nvPr></p:nvSpPr>'
                f'<p:spPr>{frame("a", *box)}</p:spPr><p:txBody><a:bodyPr/><a:lstStyle/>{paragraphs}</p:txBody></p:sp>')

    def line(text, properties=""):
        return f'<a:p>{properties}<a:r><a:rPr lang="en-US" sz="2000"/><a:t>{text}</a:t></a:r></a:p>'

    def title(text):
        return words(2, "Title", '<p:ph type="title"/>', (600000, 400000, 10900000, 1100000), line(text))

    def bullet(text, level):
        return line(text, f'<a:pPr lvl="{level}"><a:buChar char="•"/></a:pPr>')

    table = "".join(
        '<a:tr h="500000">' + "".join(f"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>{line(cell)}</a:txBody><a:tcPr/></a:tc>"
                                      for cell in row) + "</a:tr>"
        for row in (("Region", "Q4"), ("Europe", "1.4")))
    slides = [
        title("Quarterly review")
        + words(3, "Body", '<p:ph type="body" idx="1"/>', (600000, 1800000, 10900000, 4000000),
                bullet("Revenue and costs", 0) + bullet("Renewals", 1)),
        title("By region")
        + '<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="3" name="Table"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>'
        + frame("p", 600000, 1800000, 8000000, 1000000)
        + f'<a:graphic><a:graphicData uri="{A.rsplit("/", 1)[0]}/table"><a:tbl><a:tblPr/><a:tblGrid>'
          '<a:gridCol w="4000000"/><a:gridCol w="4000000"/></a:tblGrid>'
        + table + "</a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
        title("Picture")
        + '<p:pic><p:nvPicPr><p:cNvPr id="3" name="Halves"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr>'
          '<p:blipFill><a:blip r:embed="rId2"/><a:srcRect l="50000"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>'
        + f'<p:spPr>{frame("a", 600000, 1800000, 3000000, 3000000)}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>',
    ]
    tree = ('<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
            "<p:grpSpPr/>{}</p:spTree></p:cSld>")
    ids = "".join(f'<p:sldId id="{255 + n}" r:id="rId{n}"/>' for n in range(1, 4))
    parts = {
        "ppt/presentation.xml": f'<p:presentation {spaces}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId4"/></p:sldMasterIdLst>'
                                f'<p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>',
        "ppt/_rels/presentation.xml.rels": relations(*[("slide", f"slides/slide{n}.xml") for n in range(1, 4)],
                                                     ("slideMaster", "slideMasters/slideMaster1.xml")),
        "ppt/slideMasters/slideMaster1.xml": f'<p:sldMaster {spaces}>{tree.format("")}'
            '<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" '
            'accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>'
            '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>',
        "ppt/slideMasters/_rels/slideMaster1.xml.rels": relations(("slideLayout", "../slideLayouts/slideLayout1.xml"),
                                                                  ("theme", "../theme/theme1.xml")),
        "ppt/slideLayouts/slideLayout1.xml": f'<p:sldLayout {spaces}>{tree.format("")}</p:sldLayout>',
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels": relations(("slideMaster", "../slideMasters/slideMaster1.xml")),
        "ppt/theme/theme1.xml": theme(),
        "ppt/media/halves.png": png(80, 40),
    }
    types = {"ppt/presentation.xml": "presentationml.presentation.main",
             "ppt/slideMasters/slideMaster1.xml": "presentationml.slideMaster",
             "ppt/slideLayouts/slideLayout1.xml": "presentationml.slideLayout",
             "ppt/theme/theme1.xml": "theme"}
    for n, shapes in enumerate(slides, 1):
        links = [("slideLayout", "../slideLayouts/slideLayout1.xml")]
        if n == 3:
            links.append(("image", "../media/halves.png"))
        parts[f"ppt/slides/slide{n}.xml"] = f"<p:sld {spaces}>{tree.format(shapes)}</p:sld>"
        parts[f"ppt/slides/_rels/slide{n}.xml.rels"] = relations(*links)
        types[f"ppt/slides/slide{n}.xml"] = "presentationml.slide"
    package(path, "ppt/presentation.xml", parts, types)


def theme():
    colors = "".join(f'<a:{name}><a:srgbClr val="{value}"/></a:{name}>' for name, value in zip(
        "dk1 lt1 dk2 lt2 accent1 accent2 accent3 accent4 accent5 accent6 hlink folHlink".split(),
        "000000 FFFFFF 1F2937 F3F4F6 2563EB DC2626 16A34A 9333EA EA580C 0891B2 1D4ED8 7E22CE".split()))
    font = '<a:latin typeface="Helvetica"/><a:ea typeface=""/><a:cs typeface=""/>'
    fill = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    return (f'<a:theme xmlns:a="{A}" name="Check"><a:themeElements><a:clrScheme name="Check">{colors}</a:clrScheme>'
            f'<a:fontScheme name="Check"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme>'
            f'<a:fmtScheme name="Check"><a:fillStyleLst>{fill * 3}</a:fillStyleLst>'
            f'<a:lnStyleLst>{f"<a:ln>{fill}</a:ln>" * 3}</a:lnStyleLst>'
            f'<a:effectStyleLst>{"<a:effectStyle><a:effectLst/></a:effectStyle>" * 3}</a:effectStyleLst>'
            f'<a:bgFillStyleLst>{fill * 3}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>')


def main():
    folder = Path(sys.argv[1])
    folder.mkdir(parents=True, exist_ok=True)
    memo(folder / "memo.docx")
    budget(folder / "budget.xlsx")
    deck(folder / "deck.pptx")
    (folder / "notes.md").write_bytes(
        b"# Notes\n\n> [!NOTE]\n> Figures are **preliminary**.\n\n- Confirm the forecast\n- Prepare the deck\n")
    (folder / "main.rs").write_bytes(b'fn main() {\n    let total = 1;\n    println!("{total}");\n}\n')
    (folder / "people.csv").write_bytes(b"name;city\nAnna;Oslo\nBoris;Riga\n")


if __name__ == "__main__":
    main()
