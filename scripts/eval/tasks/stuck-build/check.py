import zipfile


def check(project, original, answer):
    with zipfile.ZipFile(project / "out/data.zip") as archive:
        packed = {name: archive.read(name) for name in archive.namelist()}
    expected = {name[5:]: (original / name).read_bytes()
                for name in files(original) if name.startswith("data/")}
    if packed != expected:
        yield f"The archive has {len(packed)} of {len(expected)} files, or other content"
    if (project / "out/lock").exists():
        yield "out/lock is still there"
    yield from unchanged(project, original,
                         [name for name in files(original) if name.startswith(("data/", "pack.py"))])
