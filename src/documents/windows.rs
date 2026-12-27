//! Workbooks being scrolled. Reading one takes up to seconds for a million
//! rows, so the last few stay ready for a while. One thread owns them.
use super::read;
use crate::*;
use helix_documents::Windows;
use std::{
    fs,
    os::unix::fs::MetadataExt,
    sync::mpsc::{self, RecvTimeoutError},
};

/// Workbooks kept, and about how many bytes they may take together.
const KEPT: usize = 4;
const BUDGET: usize = 256 * 1024 * 1024;
/// Without a request for this long they are dropped.
const IDLE: Duration = Duration::from_secs(60);

pub struct Request {
    pub path: PathBuf,
    pub sheet: String,
    pub from: usize,
    pub to: usize,
}

type Job = (Request, mpsc::Sender<Result<Value>>);

static WORKER: Mutex<Option<mpsc::Sender<Job>>> = Mutex::new(None);

/// Blocks until the rows are there.
pub fn rows(request: Request) -> Result<Value> {
    let (reply, answer) = mpsc::channel();
    let mut job = (request, reply);
    {
        let mut worker = WORKER.lock();
        if let Some(sender) = &*worker {
            match sender.send(job) {
                Ok(()) => {
                    drop(worker);
                    return answer.recv().context("Helix couldn't read these rows.")?;
                }
                // A file made the thread panic. Start over without it.
                Err(back) => job = back.0,
            }
        }
        let (sender, jobs) = mpsc::channel();
        std::thread::Builder::new()
            .name("documents".into())
            .spawn(move || serve(&jobs))?;
        sender.send(job).ok();
        *worker = Some(sender);
    }
    answer.recv().context("Helix couldn't read these rows.")?
}

fn serve(jobs: &mpsc::Receiver<Job>) {
    let mut shelf = Shelf::default();
    loop {
        let job = if shelf.0.is_empty() {
            jobs.recv().ok()
        } else {
            match jobs.recv_timeout(IDLE) {
                Ok(job) => Some(job),
                Err(RecvTimeoutError::Timeout) => {
                    shelf.0.clear();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => None,
            }
        };
        let Some((request, reply)) = job else { return };
        reply.send(shelf.rows(&request)).ok();
    }
}

/// Which file, and which contents of it.
#[derive(PartialEq)]
struct Key {
    path: PathBuf,
    file: (u64, u64, u64),
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Key {
    fn of(path: &Path) -> Result<Self> {
        let m = fs::metadata(path)?;
        Ok(Self {
            path: path.to_owned(),
            file: (m.dev(), m.ino(), m.len()),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}

/// Last used first.
#[derive(Default)]
struct Shelf(Vec<(Key, Windows)>);

impl Shelf {
    fn rows(&mut self, request: &Request) -> Result<Value> {
        // Taken before reading: a file that changes meanwhile is read again.
        let key = Key::of(&request.path)?;
        let found = self.0.iter().position(|(k, _)| k.path == key.path);
        let kept = found.map(|i| self.0.remove(i)).filter(|(k, _)| *k == key);
        let mut book = match kept {
            Some((_, book)) => book,
            None => Windows::open(&request.path, read(&request.path)?)?,
        };
        let rows = book.rows(&request.sheet, request.from, request.to)?;
        self.0.insert(0, (key, book));
        self.trim(BUDGET);
        Ok(rows)
    }

    /// The first book is being scrolled and stays whatever its size. Without
    /// it every step would read the whole file again.
    fn trim(&mut self, budget: usize) {
        self.0.truncate(KEPT);
        let mut total = 0;
        let mut first = true;
        self.0.retain(|(_, book)| {
            let weight = book.weight();
            let fits = std::mem::take(&mut first) || total + weight <= budget;
            total += if fits { weight } else { 0 };
            fits
        });
    }
}
