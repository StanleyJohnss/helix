use crate::events::Events;
use anyhow::{Context, Result, ensure};
use diffy::{Line, Patch};
use image::{ImageFormat, ImageReader, Limits};
use serde_json::json;
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Cursor, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    time::Duration,
};

fn patch_path(name: &str) -> Result<&Path> {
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

fn input_file(path: &Path) -> io::Result<File> {
    let resolved = path.canonicalize()?;
    helix_worker::check_install_path(&resolved).map_err(io::Error::other)?;
    regular(&resolved)
}

fn regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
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

const MOVED: u32 = libc::NOTE_RENAME | libc::NOTE_DELETE | libc::NOTE_REVOKE;
const CHANGED: u32 = MOVED | libc::NOTE_WRITE | libc::NOTE_EXTEND | libc::NOTE_ATTRIB;

fn same_file(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

struct Missing {
    entry: PathBuf,
    // Closing a descriptor also removes its kqueue registration.
    _nodes: Vec<File>,
}

impl Missing {
    fn wait(self, events: &Events) -> io::Result<()> {
        // Check after arming to cover creation during registration, then
        // keep the same watches on unrelated sibling writes.
        while let Err(error) = self.entry.symlink_metadata() {
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error);
            }
            if events.wait(None)?.is_some_and(|notes| notes & MOVED != 0) {
                break;
            }
        }
        Ok(())
    }
}

// Waiting for a known name only needs search access to its directory.
fn watch_directory(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags(libc::O_EVTONLY | libc::O_SEARCH)
        .open(path)
}

// A vnode follows an inode across renames. Watch moves along the path too,
// including the link itself when its target has not been created yet. Only
// the nearest existing directory needs notifications about new entries.
fn watch_missing(events: &Events, path: &Path) -> io::Result<Option<Missing>> {
    let mut nodes = Vec::new();
    let mut prefix = PathBuf::from(".");
    let mut remaining = path.to_owned();
    'resolve: loop {
        let mut parts = remaining.components();
        while let Some(part) = parts.next() {
            prefix.push(part);
            let node = match File::options()
                .read(true)
                .custom_flags(libc::O_EVTONLY | libc::O_SYMLINK | libc::O_NONBLOCK)
                .open(&prefix)
            {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => watch_directory(&prefix)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let parent = watch_directory(prefix.parent().unwrap_or(Path::new(".")))?;
                    events.vnode(&parent, MOVED | libc::NOTE_WRITE)?;
                    nodes.push(parent);
                    return Ok(Some(Missing {
                        entry: prefix,
                        _nodes: nodes,
                    }));
                }
                Err(e) => return Err(e),
            };
            events.vnode(&node, MOVED)?;
            let opened = node.metadata()?;
            let current = prefix.symlink_metadata()?;
            if !same_file(&opened, &current) {
                return Ok(None);
            }
            nodes.push(node);
            if opened.is_symlink() {
                // A link can become cyclic after input_file. Let macOS
                // report ELOOP before following the target ourselves.
                prefix.try_exists()?;
                let target = match fs::read_link(&prefix) {
                    Ok(target) => target,
                    // A regular entry replaced the link after we opened it.
                    Err(e) if e.kind() == io::ErrorKind::InvalidInput => return Ok(None),
                    Err(e) => return Err(e),
                };
                remaining = target.join(parts.as_path());
                prefix.pop();
                continue 'resolve;
            }
        }
        return Ok(None);
    }
}

// Keep the advertised 250 ms quiet period so a partial write does not
// report readiness. The caller reopens the path to verify the settled version.
fn settled(events: &Events, path: &Path, mut metadata: Metadata) -> io::Result<Option<Metadata>> {
    while let Some(notes) = events.wait(Some(Duration::from_millis(250)))? {
        if notes & MOVED != 0 {
            return Ok(None);
        }
        // A link or ancestor may now point elsewhere while the writer
        // continues to update the old inode.
        metadata = match path.metadata() {
            Ok(current) if same_file(&metadata, &current) => current,
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
    }
    Ok(Some(metadata))
}

pub fn wait_file(name: &str) -> Result<()> {
    ensure!(!name.is_empty(), "Missing path");
    let path = Path::new(name);
    let events = Events::new()?;
    let mut previous: Option<Metadata> = None;
    loop {
        match input_file(path) {
            Ok(file) => {
                events.vnode(&file, CHANGED)?;
                let metadata = file.metadata()?;
                if previous.as_ref().is_some_and(|old| {
                    same_file(old, &metadata) && version(old) == version(&metadata)
                }) {
                    println!(
                        "{}",
                        json!({"path": name, "bytes": metadata.len(), "modified": metadata.mtime()})
                    );
                    return Ok(());
                }
                previous = settled(&events, path, metadata)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                previous = None;
                match watch_missing(&events, path) {
                    Ok(Some(missing)) => missing.wait(&events)?,
                    Ok(None) => (),
                    // An ancestor moved while the watch was being installed.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e.into()),
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
}

pub fn image(name: &str) -> Result<()> {
    const MAX: u64 = 12 * 1024 * 1024;
    let file = input_file(Path::new(name))?;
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

/// Escapes make whitespace and line endings visible.
fn quoted(line: &str) -> String {
    format!("{:?}", &line[..line.floor_char_boundary(200)])
}

fn excerpt(text: &str, line: usize) -> String {
    let start = line.saturating_sub(4);
    text.lines()
        .enumerate()
        .skip(start)
        .take(line + 5 - start)
        .map(|(i, text)| format!("{}: {}\n", i + 1, &text[..text.floor_char_boundary(200)]))
        .collect()
}

pub fn patch(source: &str) -> Result<String> {
    let patch = Patch::from_str(source).context(
        "Invalid unified diff. Use --- a/path, +++ b/path and @@ -start,count +start,count @@ with exact line counts",
    )?;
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
    // Resolve a symlink before atomic replacement so the original link
    // remains intact. Other hard links keep their previous contents.
    let requested = patch_path(name)?;
    let path = helix_worker::resolve_within(&std::env::current_dir()?, requested)?;
    helix_worker::check_install_path(&path)?;
    let file = regular(&path)?;
    let before = file.metadata()?;
    ensure!(!before.permissions().readonly(), "Expected a writable file");
    let mut text = String::new();
    (&file).read_to_string(&mut text)?;
    ensure!(!text.contains('\0'), "Expected a UTF-8 text file");

    // Require each hunk's exact old location and text. A nearby duplicate
    // must never redirect an edit after the user changed the original.
    let mut lines = text.split_inclusive('\n');
    let mut edited = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (number, hunk) in patch.hunks().iter().enumerate() {
        let number = number + 1;
        let range = hunk.old_range();
        let at = range
            .start()
            .checked_sub(usize::from(!range.is_empty()))
            .context("Invalid patch position")?;
        ensure!(
            at >= cursor,
            "Hunk {number} overlaps the previous hunk or is out of order. No changes were made."
        );
        while cursor < at {
            edited.push_str(lines.next().with_context(|| {
                format!("Hunk {number} starts at line {}, but the file has {cursor} lines. No changes were made. Read the file again before retrying.", at + 1)
            })?);
            cursor += 1;
        }
        for line in hunk.lines() {
            if let Line::Delete(old) | Line::Context(old) = line {
                let found = lines.next();
                ensure!(
                    found == Some(*old),
                    "Hunk {number} does not match the file on line {}. No changes were made.\nExpected: {}\nFound: {}\nCurrent lines:\n{}Read this part of the file again and send a new patch with exact lines and positions.",
                    cursor + 1,
                    quoted(old),
                    found.map_or("end of file".into(), quoted),
                    excerpt(&text, cursor)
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
        requested.canonicalize()? == path
            && version(&regular(&path)?.metadata()?) == version(&before),
        "File changed during patch"
    );
    next.persist(path)?;
    Ok(format!("Updated {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn wait_file_watches_missing_link_targets_and_replaced_parents() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let link = root.join("latest");
        let stage = root.join("stage");
        let file = stage.join("data/report");
        symlink("stage/data/report", &link)?;
        let events = Events::new()?;
        let changed = || -> Result<()> {
            ensure!(events.wait(Some(Duration::from_secs(2)))?.is_some());
            Ok(())
        };
        let watch = watch_missing(&events, &link)?.unwrap();
        fs::create_dir_all(file.parent().unwrap())?;
        changed()?;
        drop(watch);

        // A drop folder can allow name lookup without a directory listing.
        let parent = file.parent().unwrap();
        let permissions = parent.metadata()?.permissions();
        fs::set_permissions(parent, fs::Permissions::from_mode(0o311))?;
        let registration = watch_missing(&events, &link);
        fs::set_permissions(parent, permissions)?;
        let watch = registration?.unwrap();
        fs::rename(&stage, root.join("old"))?;
        changed()?;
        drop(watch);

        let watch = watch_missing(&events, &link)?.unwrap();
        fs::rename(root.join("old"), &stage)?;
        fs::write(&file, "complete")?;
        changed()?;
        drop(watch);
        // An entry created during registration must not need a second write.
        assert!(watch_missing(&events, &link)?.is_none());
        assert_eq!(input_file(&link)?.metadata()?.len(), 8);
        Ok(())
    }

    #[test]
    fn wait_file_rechecks_a_retargeted_link_while_the_old_file_is_busy() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("old");
        let link = temp.path().join("latest");
        fs::write(&old, "in progress")?;
        fs::write(temp.path().join("new"), "complete")?;
        symlink("old", &link)?;
        let events = Events::new()?;
        let file = input_file(&link)?;
        events.vnode(&file, CHANGED)?;
        let initial = file.metadata()?;
        fs::remove_file(&link)?;
        symlink("new", &link)?;
        fs::write(&old, "still writing")?;
        assert!(settled(&events, &link, initial)?.is_none());
        Ok(())
    }

    #[test]
    fn wait_file_reports_a_link_cycle_created_during_registration() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let link = temp.path().join("latest");
        symlink("missing", &link)?;
        assert_eq!(
            input_file(&link).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::remove_file(&link)?;
        fs::create_dir(temp.path().join("stage"))?;
        symlink("stage/../latest", &link)?;
        let error = watch_missing(&Events::new()?, &link).err().unwrap();
        assert_eq!(error.raw_os_error(), Some(libc::ELOOP));
        Ok(())
    }
}
