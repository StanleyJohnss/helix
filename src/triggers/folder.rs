//! What changed in a watched folder. File events only say when to look. The
//! stored size and modification time of every file decide what is new, so a
//! lost, repeated or late event cannot lose or repeat a change.
use helix_calendar::{Found, Stamp};
use serde_json::json;
use std::{
    collections::HashMap,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::Instant;

const MAX_FILES: usize = 50_000;
/// Wait for a pause in the changes, but not forever.
const QUIET: Duration = Duration::from_secs(3);
const LONGEST: Duration = Duration::from_secs(60);

pub const MISSING: &str = "The watched folder is missing. Restore it or choose another.";
const UNREADABLE: &str = "Helix cannot read the watched folder. Check its permissions.";
const TOO_LARGE: &str = "The watched folder has over 50,000 files. Choose a smaller one.";

/// File events that arrive close together.
#[derive(Default)]
pub struct Burst(Option<(Instant, Instant)>);

impl Burst {
    pub fn event(&mut self, at: Instant) {
        let first = self.0.map_or(at, |(first, _)| first);
        self.0 = Some((first, at));
    }

    pub fn settled(&self) -> Option<Instant> {
        self.0
            .map(|(first, last)| (last + QUIET).min(first + LONGEST))
    }
}

#[derive(Default)]
pub struct Scan {
    files: HashMap<String, Stamp>,
    /// Subfolders that exist but could not be read. Their files are unknown,
    /// not deleted.
    unknown: Vec<String>,
}

/// Regular files and links below `root`. Links are not followed. Git's own
/// folder, Finder metadata and Helix's private data are left out.
pub fn scan(root: &Path, private: &Path) -> Result<Scan, &'static str> {
    let mut scan = Scan::default();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        let place = root.join(&folder);
        let entries = match place.read_dir() {
            Ok(entries) => entries,
            Err(error) if folder.as_os_str().is_empty() => {
                return Err(match error.kind() {
                    ErrorKind::NotFound | ErrorKind::NotADirectory => MISSING,
                    _ => UNREADABLE,
                });
            }
            // Removed since its parent was listed.
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => {
                scan.unknown.push(format!("{}/", folder.to_string_lossy()));
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                scan.unknown.push(if folder.as_os_str().is_empty() {
                    String::new()
                } else {
                    format!("{}/", folder.to_string_lossy())
                });
                break;
            };
            let name = entry.file_name();
            if name == ".git" || name == ".DS_Store" {
                continue;
            }
            let path = folder.join(&name);
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                if root.join(&path) != private {
                    folders.push(path);
                }
            } else if meta.is_file() || meta.is_symlink() {
                scan.files.insert(
                    path.to_string_lossy().into_owned(),
                    Stamp {
                        size: meta.size() as i64,
                        modified: meta
                            .mtime()
                            .saturating_mul(1_000_000_000)
                            .saturating_add(meta.mtime_nsec()),
                        inode: meta.ino() as i64,
                    },
                );
                if scan.files.len() > MAX_FILES {
                    return Err(TOO_LARGE);
                }
            }
        }
    }
    Ok(scan)
}

/// A save through a temporary file is one change to the final name. A moved
/// file is one rename.
pub fn compare(mut known: HashMap<String, Stamp>, scan: Scan) -> Found {
    let mut found = Found::default();
    let mut added = vec![];
    for (path, stamp) in scan.files {
        match known.remove(&path) {
            Some(old) if (old.size, old.modified) == (stamp.size, stamp.modified) => {}
            Some(_) => {
                found.items.push(json!({"path":path,"change":"changed"}));
                found.files.push((path, Some(stamp)));
            }
            None => added.push((path, stamp)),
        }
    }
    known.retain(|path, _| !scan.unknown.iter().any(|prefix| path.starts_with(prefix)));
    let mut gone: HashMap<Stamp, String> = HashMap::new();
    for (path, stamp) in known {
        found.files.push((path.clone(), None));
        if let Some(twin) = gone.insert(stamp, path) {
            found.items.push(json!({"path":twin,"change":"removed"}));
        }
    }
    for (path, stamp) in added {
        found.items.push(match gone.remove(&stamp) {
            Some(from) => json!({"path":path,"change":"renamed","from":from}),
            None => json!({"path":path,"change":"added"}),
        });
        found.files.push((path, Some(stamp)));
    }
    for path in gone.into_values() {
        found.items.push(json!({"path":path,"change":"removed"}));
    }
    found.count = found.items.len() as i64;
    found
        .items
        .sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_waits_for_a_pause_but_never_longer_than_a_minute() {
        let start = Instant::now();
        let mut burst = Burst::default();
        assert!(burst.settled().is_none());
        burst.event(start);
        burst.event(start + Duration::from_secs(2));
        assert_eq!(burst.settled(), Some(start + Duration::from_secs(5)));
        for second in 3..=80 {
            burst.event(start + Duration::from_secs(second));
        }
        assert_eq!(burst.settled(), Some(start + LONGEST));
    }
}
