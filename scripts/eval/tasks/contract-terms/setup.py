import zipfile

W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'


def run(text, bold=False):
    style = "<w:rPr><w:b/></w:rPr>" if bold else ""
    return f'<w:r>{style}<w:t xml:space="preserve">{text}</w:t></w:r>'


def paragraph(*runs, style=None):
    style = f'<w:pPr><w:pStyle w:val="{style}"/></w:pPr>' if style else ""
    return f"<w:p>{style}{''.join(runs)}</w:p>"


def table(rows):
    width = '<w:tcPr><w:tcW w:w="4500" w:type="dxa"/></w:tcPr>'
    return ('<w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr>'
            '<w:tblGrid><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/></w:tblGrid>'
            + "".join("<w:tr>" + "".join(f"<w:tc>{width}{paragraph(run(cell))}</w:tc>" for cell in row)
                      + "</w:tr>" for row in rows) + "</w:tbl>")


body = [
    paragraph(run("Service contract"), style="Heading1"),
    paragraph(run("1. Payment"), style="Heading2"),
    paragraph(run("Invoices are due within 30 days. Late payments "), run("must", True),
              run(" include interest.")),
    table([["Item", "Euros"], ["Monthly fee", "1,200"], ["Setup, once", "12,000"]]),
    paragraph(run("2. Ending the contract"), style="Heading2"),
    paragraph(run("Either party may end this contract with a notice of 30 days "),
              run("in writing", True), run(".")),
    paragraph(run("Data is deleted 30 days after the last working day.")),
]
files = {
    "[Content_Types].xml": '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    + "".join(f'<Override PartName="/word/{part}.xml" ContentType="application/vnd.openxmlformats-'
              f'officedocument.wordprocessingml.{kind}+xml"/>' for part, kind in
              (("document", "document.main"), ("styles", "styles"), ("header1", "header"))) + "</Types>",
    "_rels/.rels": '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    f'<Relationship Id="r1" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>',
    "word/_rels/document.xml.rels":
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    f'<Relationship Id="r1" Type="{R}/styles" Target="styles.xml"/>'
    f'<Relationship Id="r2" Type="{R}/header" Target="header1.xml"/></Relationships>',
    "word/styles.xml": f"<w:styles {W}>" + "".join(
        f'<w:style w:type="paragraph" w:styleId="{key}"><w:name w:val="{name}"/>'
        f'<w:rPr><w:b/><w:sz w:val="{size}"/></w:rPr></w:style>'
        for key, name, size in (("Heading1", "heading 1", 36), ("Heading2", "heading 2", 26)))
    + "</w:styles>",
    "word/header1.xml": f"<w:hdr {W}>{paragraph(run('Draft 30, confidential'))}</w:hdr>",
    "word/document.xml": f'<w:document {W} xmlns:r="{R}"><w:body>{"".join(body)}'
    '<w:sectPr><w:headerReference w:type="default" r:id="r2"/></w:sectPr></w:body></w:document>',
}
with zipfile.ZipFile("contract.docx", "w", zipfile.ZIP_DEFLATED) as out:
    for name, text in files.items():
        out.writestr(zipfile.ZipInfo(name), HEAD + text)
