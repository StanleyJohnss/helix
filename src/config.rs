//! Per-installation preferences shared by the service and its agents.
use crate::*;
use serde::{Deserialize, Serialize};
use std::{fs, io::Write};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub context_window: u64,
    pub max_subagents: usize,
    /// Written only when off, so an older Helix can still read the file.
    #[serde(skip_serializing_if = "Clone::clone")]
    pub auto_compact: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            context_window: 400_000,
            max_subagents: 4,
            auto_compact: true,
        }
    }
}

const FILE: &str = "config.json";

fn stage(root: &Path, config: &Config) -> Result<tempfile::NamedTempFile> {
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer_pretty(&mut temp, config)?;
    writeln!(temp)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

pub fn init(root: &Path) -> Result<()> {
    let path = root.join(FILE);
    if !path.try_exists()? {
        stage(root, &Config::default())?.persist_noclobber(path)?;
    }
    Ok(())
}

// One installation per service. Never cache failed reads or parse errors.
// Atomic replacement changes the inode even for equally sized edits.
#[derive(PartialEq)]
struct Stamp(u64, u64, u64, i64, i64, i64, i64);

impl Stamp {
    fn read(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).ok()?;
        Some(Self(
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        ))
    }
}

pub(crate) struct Cached<T>(Mutex<Option<(PathBuf, Stamp, T)>>);
impl<T: Clone> Cached<T> {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }
    pub fn read(&self, path: PathBuf, load: impl FnOnce() -> Result<T>) -> Result<T> {
        let Some(stamp) = Stamp::read(&path) else {
            return load();
        };
        if let Some((key, old, value)) = &*self.0.lock()
            && key == &path
            && old == &stamp
        {
            return Ok(value.clone());
        }
        let value = load()?;
        if Stamp::read(&path).as_ref() == Some(&stamp) {
            *self.0.lock() = Some((path, stamp, value.clone()));
        }
        Ok(value)
    }
}

pub fn load(root: &Path) -> Result<Config> {
    static CACHE: Cached<Config> = Cached::new();
    CACHE.read(root.join(FILE), || read(root))
}

fn read(root: &Path) -> Result<Config> {
    let bytes = match fs::read(root.join(FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(e).context("Cannot read Helix config.json"),
    };
    let config: Config = serde_json::from_slice(&bytes).context("Invalid Helix config.json")?;
    ensure!(config.context_window > 0, "context_window must be positive");
    Ok(config)
}

// Pin a setting across admission without reading the file under the writer.
// Take this guard before app.db and release it before any await.
static PUBLICATION: parking_lot::RwLock<()> = parking_lot::const_rwlock(());

pub fn snapshot(root: &Path) -> (parking_lot::RwLockReadGuard<'static, ()>, Result<Config>) {
    let guard = PUBLICATION.read();
    (guard, load(root))
}

pub async fn tool(app: &App, r: &Run, args: Value) -> Result<Value> {
    let (app, r) = (app.clone(), r.clone());
    let stopped = CancellationToken::new();
    let _cancel = stopped.clone().drop_guard();
    tokio::task::spawn_blocking(move || {
        let _activity = app.updates.activity()?;
        change(&app, &r, args, &stopped)
    })
    .await?
}

fn change(app: &Service, r: &Run, mut args: Value, stopped: &CancellationToken) -> Result<Value> {
    // Keep partial updates ordered while readers use the last published file.
    static WRITES: Mutex<()> = parking_lot::const_mutex(());
    r.check(&app.db.lock())?;
    let fields = args.as_object_mut().context("Expected config fields")?;
    let op = fields.remove("op").unwrap_or(json!("get"));
    if op == "get" && fields.is_empty() {
        return Ok(json!(load(&app.root)?));
    }
    ensure!(
        op == "set" && !fields.is_empty(),
        "Use get or set with at least one limit."
    );
    ensure!(
        r.parent.is_none() && !r.scheduled,
        "Only the interactive lead can change Helix settings."
    );
    let _write = WRITES.lock();
    let path = app.root.join(FILE);
    let before = Stamp::read(&path);
    let mut next = serde_json::to_value(load(&app.root)?)?;
    next.as_object_mut()
        .context("Expected config fields")?
        .append(fields);
    let config: Config = serde_json::from_value(next)?;
    ensure!(config.context_window > 0, "context_window must be positive");
    let temp = stage(&app.root, &config)?.into_temp_path();
    let _publication = PUBLICATION.write();
    ensure!(
        Stamp::read(&path) == before,
        "Settings changed on disk. Read them again before saving."
    );
    // Keep only the atomic rename ordered with cancellation. No stat, file
    // contents, sync or cleanup of a rejected edit under the database lock.
    let result = {
        let db = app.db.lock();
        r.check(&db)?;
        ensure!(!stopped.is_cancelled(), "Cancelled");
        let result = temp.persist(path);
        if result.is_ok() {
            app.changed();
        }
        result
    };
    // An error owns the rejected path. Drop it after releasing the writer.
    result?;
    Ok(json!(config))
}

#[cfg(test)]
#[tokio::test]
async fn partial_updates_change_the_live_window_without_overwriting_other_preferences() -> Result<()>
{
    let (_tmp, app, r) = crate::tests::setup().await?;
    let set = |args| tool(&app, &r, args);
    assert_eq!(
        set(json!({})).await?,
        json!({"context_window":400000,"max_subagents":4})
    );
    tokio::try_join!(
        set(json!({"op":"set","max_subagents":7})),
        set(json!({"op":"set","context_window":64000}))
    )?;
    assert!(
        set(json!({"op":"set","context_window":0,"max_subagents":1}))
            .await
            .is_err()
    );
    assert_eq!(
        set(json!({})).await?,
        json!({"context_window":64000,"max_subagents":7})
    );
    let settings = load(&app.root);
    let db = app.db.lock();
    let last = |window| inference::last_request(&db, &r.id, r.model.as_deref(), window, &settings);
    assert_eq!(last(None)?["context_window"], 64000);
    assert_eq!(last(Some(32000))?["context_window"], 32000);
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn subagent_limit_counts_unfinished_work_before_reserving_budget() -> Result<()> {
    let (_tmp, app, lead) = crate::tests::setup().await?;
    let args = json!({"task":"Read.","budget":1});
    let spawn = async || {
        tools::execute(
            &app,
            &lead,
            &uuid(),
            "agent",
            args.clone(),
            &CancellationToken::new(),
        )
        .await
    };
    let mut children = Vec::new();
    for _ in 0..4 {
        children.push(s(&spawn().await?["child"]).to_owned());
    }
    assert!(spawn().await.unwrap_err().to_string().contains("limit 4"));
    let refused = tools::execute(
        &app,
        &lead,
        &uuid(),
        "agent",
        json!({"task":"Read.", "workspace":"fork"}),
        &CancellationToken::new(),
    )
    .await;
    assert!(refused.unwrap_err().to_string().contains("limit 4"));
    let allocated: usize = app.db.lock().query_row(
        "SELECT count(*) FROM workspace_forks WHERE discarded IS NULL",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(
        allocated, 0,
        "A rejected delegation must not leave a workspace fork"
    );
    assert_eq!(Run::get(&app.db.lock(), &lead.id)?.budget, lead.budget - 4);

    fs::write(app.root.join("config.json"), r#"{"max_subagents":2}"#)?;
    app.transaction(|db| {
        db.execute(
            "UPDATE runs SET status='waiting' WHERE id=?",
            [&children[0]],
        )?;
        finish(db, &children[1], "completed", None)?;
        finish(db, &children[2], "failed", Some("Fixture failure"))
    })?;
    assert!(spawn().await.unwrap_err().to_string().contains("limit 2"));
    app.transaction(|db| finish(db, &children[3], "cancelled", None))?;
    spawn().await?;
    assert_eq!(Run::get(&app.db.lock(), &children[0])?.status, "waiting");
    Ok(())
}
