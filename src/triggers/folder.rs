//! What changed in a watched folder. File events only say when to look. The
//! stored size and modification time of every file decide what is new, so a
//! lost, repeated or late event cannot lose or repeat a change.
use helix_calendar::{Found, Stamp};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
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
/// Read the folder again even without an event, for volumes that send none.
pub const INTERVAL: Duration = Duration::from_secs(900);
const RETRY: Duration = Duration::from_secs(60);
/// Reading takes at most about a twentieth of the time.
const REST: u32 = 20;

pub const MISSING: &str = "The watched folder is missing. Restore it or choose another.";
pub const SLOW: &str = "The watched folder is not responding. Helix will retry.";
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

/// When to read one folder.
pub struct Plan {
    burst: Burst,
    /// No event starts a check before this moment.
    earliest: Instant,
    /// The next check without any event.
    fallback: Instant,
}

impl Plan {
    pub fn new(at: Instant) -> Self {
        Self {
            burst: Burst::default(),
            earliest: at,
            fallback: at,
        }
    }

    pub fn event(&mut self, at: Instant) {
        self.burst.event(at);
    }

    pub fn due(&self) -> Instant {
        self.burst
            .settled()
            .map_or(self.fallback, |at| at.max(self.earliest).min(self.fallback))
    }

    /// Events from now on belong to the next check.
    pub fn start(&mut self) {
        self.burst = Burst::default();
    }

    pub fn finish(&mut self, at: Instant, took: Duration, ok: bool) {
        let rest = (took * REST).clamp(QUIET, INTERVAL);
        self.fallback = at + if ok { INTERVAL } else { rest.max(RETRY) };
        self.earliest = if ok { at + rest } else { self.fallback };
    }
}

#[derive(Default)]
pub struct Scan {
    /// The device and inode of the folder itself.
    pub root: (u64, u64),
    files: HashMap<String, Stamp>,
    /// Paths that exist but could not be read. They and everything below them
    /// are unknown, not deleted.
    unknown: HashSet<PathBuf>,
}

impl Scan {
    /// Record a path in the same form as the stored ones, which are UTF-8.
    fn unread(&mut self, path: &Path) {
        self.unknown
            .insert(path.to_string_lossy().into_owned().into());
    }

    /// Whether this can be the folder seen before. An unmounted volume can leave
    /// an empty directory of another device at the same path. A new device alone
    /// proves nothing, because a restart or remount can renumber the same volume.
    /// The folder's inode or one unchanged file is then enough to know it.
    pub fn continues(&self, before: Option<(u64, u64)>, known: &HashMap<String, Stamp>) -> bool {
        let Some((device, inode)) = before else {
            return true;
        };
        self.root.0 == device
            || self.root.1 == inode
            || known.is_empty()
            || known.iter().any(|(path, old)| {
                self.files
                    .get(path)
                    .is_some_and(|new| (new.size, new.modified) == (old.size, old.modified))
            })
    }
}

fn unavailable(error: &std::io::Error) -> &'static str {
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => MISSING,
        _ => UNREADABLE,
    }
}

/// The device and inode of a folder, so a replaced one is not taken for it.
fn identity(root: &Path) -> Result<(u64, u64), &'static str> {
    let meta = root.metadata().map_err(|error| unavailable(&error))?;
    if meta.is_dir() {
        Ok((meta.dev(), meta.ino()))
    } else {
        Err(MISSING)
    }
}

/// Regular files and links below `root`. Links are not followed. Git's own
/// folder, Finder metadata and Helix's private data are left out.
pub fn scan(root: &Path, private: &Path) -> Result<Scan, &'static str> {
    let before = identity(root)?;
    let mut scan = walk(root, private)?;
    scan.root = before;
    // A volume that disappeared halfway leaves a list with files missing.
    if identity(root)? == before {
        Ok(scan)
    } else {
        Err(MISSING)
    }
}

fn walk(root: &Path, private: &Path) -> Result<Scan, &'static str> {
    let mut scan = Scan::default();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        let place = root.join(&folder);
        let entries = match place.read_dir() {
            Ok(entries) => entries,
            Err(error) if folder.as_os_str().is_empty() => {
                return Err(unavailable(&error));
            }
            // Removed since its parent was listed.
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => {
                scan.unread(&folder);
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                scan.unread(&folder);
                break;
            };
            let name = entry.file_name();
            if name == ".git" || name == ".DS_Store" {
                continue;
            }
            let path = folder.join(&name);
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => {
                    scan.unread(&path);
                    continue;
                }
            };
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
            Some(old) if (old.size, old.modified) == (stamp.size, stamp.modified) => {
                // A replacement can preserve its timestamp. Keep the new
                // identity for a later rename without reporting a save.
                if old.inode != stamp.inode {
                    found.files.push((path, Some(stamp)));
                }
            }
            Some(_) => {
                found.items.push(json!({"path":path,"change":"changed"}));
                found.files.push((path, Some(stamp)));
            }
            None => added.push((path, stamp)),
        }
    }
    known.retain(|path, _| {
        // Each file may be unreadable on its own, so look its folders up.
        !Path::new(path)
            .ancestors()
            .any(|place| scan.unknown.contains(place))
    });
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

    #[test]
    fn events_wait_out_a_failed_or_slow_check() {
        let start = Instant::now();
        let mut plan = Plan::new(start);
        assert_eq!(plan.due(), start);
        plan.finish(start, Duration::from_millis(10), true);
        plan.event(start);
        assert_eq!(plan.due(), start + QUIET);
        plan.start();
        plan.finish(start, Duration::from_secs(2), true);
        assert_eq!(plan.due(), start + INTERVAL);
        plan.event(start);
        assert_eq!(plan.due(), start + Duration::from_secs(40));
        plan.finish(start, Duration::from_secs(1), false);
        assert_eq!(plan.due(), start + RETRY);
        plan.finish(start, Duration::from_secs(100), false);
        assert_eq!(plan.due(), start + INTERVAL);
    }

    #[test]
    fn files_that_cannot_be_read_are_not_deletions() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/kept"), "x").unwrap();
        fs::write(root.join("subject"), "x").unwrap();
        let known = scan(root, Path::new("/none")).unwrap().files;
        assert_eq!(known.len(), 2);
        // Listing the folder still works, but not reading its entries.
        fs::set_permissions(root.join("sub"), PermissionsExt::from_mode(0o444)).unwrap();
        fs::remove_file(root.join("subject")).unwrap();
        let after = scan(root, Path::new("/none"));
        fs::set_permissions(root.join("sub"), PermissionsExt::from_mode(0o755)).unwrap();
        let after = after.unwrap();
        assert_eq!(after.unknown, HashSet::from([PathBuf::from("sub/kept")]));
        let found = compare(known, after);
        assert_eq!(found.items, [json!({"path":"subject","change":"removed"})]);
    }

    #[test]
    fn an_unreadable_folder_without_a_utf8_name_is_not_a_deletion() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        // APFS refuses such names, but network and older volumes can have them.
        let folder = Path::new(OsStr::from_bytes(b"caf\xe9"));
        let stamp = Stamp {
            size: 1,
            modified: 1,
            inode: 1,
        };
        let path = folder.join("kept").to_string_lossy().into_owned();
        let mut scan = Scan::default();
        scan.unread(folder);
        assert_eq!(compare(HashMap::from([(path, stamp)]), scan).count, 0);
    }

    #[test]
    fn a_replaced_folder_is_another_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let before = identity(&root).unwrap();
        std::fs::rename(&root, tmp.path().join("away")).unwrap();
        assert_eq!(identity(&root), Err(MISSING));
        std::fs::create_dir(&root).unwrap();
        assert_ne!(identity(&root), Ok(before));
    }
}
