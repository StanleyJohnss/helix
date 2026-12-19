use anyhow::{Context, Result, ensure};
use diffy::{Line, Patch};
use image::{ImageFormat, ImageReader, Limits};
use serde_json::json;
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Cursor, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path},
    thread,
    time::Duration,
};

fn relative(name: &str) -> Result<&Path> {
    let path = Path::new(name);
    ensure!(
        !name.is_empty()
            && path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
        "Expected a project-relative filename"
    );
    Ok(path)
}

fn regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a regular file",
        ));
    }
    Ok(file)
}

fn version(meta: &Metadata) -> (u64, u64, i64, i64, i64, i64) {
    (
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    )
}

pub fn wait_file(name: &str) -> Result<()> {
    let path = relative(name)?;
    let mut previous = None;
    loop {
        match regular(path) {
            Ok(file) => {
                let metadata = file.metadata()?;
                let current = version(&metadata);
                if previous == Some(current) {
                    println!(
                        "{}",
                        json!({"path": name, "bytes": metadata.len(), "modified": metadata.mtime()})
                    );
                    return Ok(());
                }
                previous = Some(current);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => previous = None,
            Err(e) => return Err(e.into()),
        }
        thread::sleep(Duration::from_millis(250));
    }
}

pub fn image(name: &str) -> Result<()> {
    const MAX: u64 = 12 * 1024 * 1024;
    let file = regular(relative(name)?)?;
    let before = file.metadata()?;
    ensure!(before.len() <= MAX, "Image exceeds 12 MiB");
    let mut data = Vec::new();
    (&file).take(MAX + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 == before.len() && version(&file.metadata()?) == version(&before),
        "Image changed during read"
    );
    let mut reader = ImageReader::new(Cursor::new(&data)).with_guessed_format()?;
    let format = reader.format().context("Unrecognized image")?;
    ensure!(
        matches!(
            format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
        ),
        "Expected PNG, JPEG, WebP or GIF"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode()?;
    io::stdout().lock().write_all(&data)?;
    eprintln!(
        "{}",
        json!({"width":decoded.width(),"height":decoded.height(),
        "mime_type": format.to_mime_type(),"bytes":data.len()})
    );
    Ok(())
}

pub fn patch(source: &str) -> Result<String> {
    const MAX: u64 = 8 * 1024 * 1024;
    ensure!(source.len() <= 1024 * 1024, "Patch exceeds 1 MiB");
    let patch = Patch::from_str(source)?;
    let old = patch.original().context("Missing --- header")?;
    let new = patch.modified().context("Missing +++ header")?;
    ensure!(!patch.hunks().is_empty(), "Missing patch hunks");
    let name = if old == new {
        new
    } else {
        let target = new.strip_prefix("b/").context("Expected +++ b/path")?;
        ensure!(
            old.strip_prefix("a/") == Some(target),
            "Patch must edit one existing file"
        );
        target
    };
    let path = relative(name)?;
    let file = regular(path)?;
    let before = file.metadata()?;
    ensure!(
        before.len() <= MAX && before.nlink() == 1 && !before.permissions().readonly(),
        "Expected one writable file up to 8 MiB without additional hard links"
    );
    let mut text = String::new();
    (&file).take(MAX + 1).read_to_string(&mut text)?;
    ensure!(
        text.len() <= MAX as usize && !text.contains('\0'),
        "Expected a UTF-8 text file"
    );

    // Require each hunk's exact old location and text. A nearby duplicate
    // must never redirect an edit after the user changed the original.
    let mut lines = text.split_inclusive('\n');
    let mut edited = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for hunk in patch.hunks() {
        let range = hunk.old_range();
        let at = range
            .start()
            .checked_sub(usize::from(!range.is_empty()))
            .context("Invalid patch position")?;
        ensure!(at >= cursor, "Overlapping edits");
        while cursor < at {
            edited.push_str(lines.next().context("Hunk outside the original file")?);
            cursor += 1;
        }
        for line in hunk.lines() {
            if let Line::Delete(old) | Line::Context(old) = line {
                ensure!(
                    lines.next() == Some(*old),
                    "Patch context changed on line {}",
                    cursor + 1
                );
                cursor += 1;
            }
            if let Line::Insert(new) | Line::Context(new) = line {
                edited.push_str(new);
            }
        }
    }
    edited.extend(lines);
    let mut next = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    next.write_all(edited.as_bytes())?;
    next.as_file()
        .set_permissions(fs::Permissions::from_mode(before.mode() & 0o777))?;
    next.as_file().sync_all()?;
    ensure!(
        version(&regular(path)?.metadata()?) == version(&before),
        "File changed during patch"
    );
    next.persist(path)?;
    Ok(format!("Updated {name}"))
}
