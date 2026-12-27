//! NUL-delimited Git diffstats for both project and private snapshot trees.
use super::*;
use std::{fs, io::Read, os::unix::fs::OpenOptionsExt};

#[derive(Default, serde::Serialize)]
pub(crate) struct Counts {
    pub added: u64,
    pub removed: u64,
    pub binary: bool,
}

pub(crate) struct Stat<'a> {
    pub path: &'a str,
    pub from: Option<&'a str>,
    pub counts: Counts,
}

/// With -z a rename has an empty name followed by two separate records.
/// Do not split a path on tabs, spaces, newlines or a literal " => ".
pub(crate) fn parse<'a>(text: &'a str, mut visit: impl FnMut(Stat<'a>)) -> Result<()> {
    let mut records = text.split_terminator('\0');
    while let Some(record) = records.next() {
        let mut fields = record.splitn(3, '\t');
        let mut count = || -> Result<Option<u64>> {
            match fields.next().context("Missing Git line count")? {
                "-" => Ok(None),
                n => Ok(Some(n.parse()?)),
            }
        };
        let added = count()?;
        let removed = count()?;
        let (from, path) = match fields.next().context("Missing Git path")? {
            "" => (
                Some(records.next().context("Missing original Git path")?),
                records.next().context("Missing renamed Git path")?,
            ),
            path => (None, path),
        };
        visit(Stat {
            path,
            from,
            counts: Counts {
                added: added.unwrap_or_default(),
                removed: removed.unwrap_or_default(),
                binary: added.is_none() || removed.is_none(),
            },
        });
    }
    Ok(())
}

impl Repo<'_> {
    async fn tracked_counts(&self, files: &mut [Value], staged: bool) -> Result<()> {
        if !files.iter().any(|file| file["status"] != "untracked") {
            return Ok(());
        }
        let mut args = vec![
            "diff",
            "--numstat",
            "-z",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-relative",
            "--submodule=short",
        ];
        if staged {
            args.push("--cached");
        }
        let output = self.read(&args).await?.check()?;
        let mut counts = HashMap::new();
        parse(std::str::from_utf8(&output.out)?, |stat| {
            counts.insert(stat.path, stat.counts);
        })?;
        for file in files {
            if let Some(counts) = counts.get(s(&file["path"])) {
                counts.apply(file);
            }
        }
        Ok(())
    }

    /// Stats are optional. A race with the editor or an unreadable untracked
    /// file must not prevent a status refresh, particularly after a commit.
    pub(super) async fn add_counts(&self, state: &mut State) {
        let staged = state.staged.len().min(LISTED);
        let unstaged = state.unstaged.len().min(LISTED);
        let files = &mut state.unstaged[..unstaged];
        let untracked = files
            .iter()
            .enumerate()
            .filter_map(|(i, file)| {
                let path = file["path"].as_str()?;
                (file["status"] == "untracked" && !path.ends_with('/'))
                    .then(|| (i, self.root.join(path)))
            })
            .collect::<Vec<_>>();
        let stop = self.tools.stop.clone();
        let new_files = async {
            if untracked.is_empty() {
                return vec![];
            }
            tokio::task::spawn_blocking(move || {
                untracked
                    .into_iter()
                    .take_while(|_| !stop.is_cancelled())
                    .filter_map(|(i, path)| Some((i, untracked_counts(&path, &stop).ok()?)))
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default()
        };
        let (_, _, new_files) = tokio::join!(
            self.tracked_counts(&mut state.staged[..staged], true),
            self.tracked_counts(files, false),
            new_files,
        );
        for (i, counts) in new_files {
            counts.apply(&mut files[i]);
        }
    }
}

impl Counts {
    fn apply(&self, file: &mut Value) {
        file["added"] = json!(self.added);
        file["removed"] = json!(self.removed);
        file["binary"] = json!(self.binary);
    }
}

/// Git's --numstat skips untracked files. Count them in one blocking job,
/// including a last line without LF, without launching a Git process per file.
fn untracked_counts(path: &Path, stop: &CancellationToken) -> Result<Counts> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_symlink() {
        let target = fs::read_link(path)?;
        let bytes = target.as_os_str().as_encoded_bytes();
        return Ok(Counts {
            added: bytes.iter().filter(|&&b| b == b'\n').count() as u64
                + u64::from(!bytes.ends_with(b"\n")),
            ..Counts::default()
        });
    }
    ensure!(meta.is_file(), "Not a regular file");
    let mut input = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    let mut buffer = [0; 64 * 1024];
    let mut added = 0;
    let mut tail = false;
    // Git checks the first 8000 bytes for a NUL before diffing text.
    let mut sample = 8000;
    loop {
        ensure!(!stop.is_cancelled(), "Helix Service stopped");
        let n = input.read(&mut buffer)?;
        if n == 0 {
            return Ok(Counts {
                added: added + u64::from(tail),
                ..Counts::default()
            });
        }
        if buffer[..n.min(sample)].contains(&0) {
            return Ok(Counts {
                binary: true,
                ..Counts::default()
            });
        }
        sample = sample.saturating_sub(n);
        added += buffer[..n].iter().filter(|&&byte| byte == b'\n').count() as u64;
        tail = buffer[n - 1] != b'\n';
    }
}
