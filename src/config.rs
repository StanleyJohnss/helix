//! Per-installation preferences shared by the service and its agents.
use crate::*;
use serde::{Deserialize, Serialize};
use std::{fs, io::Write};

mod themes;

pub const BUILT_INS: &[&str] = themes::BUILT_INS;
pub const ACCENTS: &[&str] = &[
    "theme", "system", "blue", "purple", "pink", "red", "orange", "yellow", "green", "teal",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub context_window: u64,
    pub max_subagents: usize,
    /// Written only when off, so an older Helix can still read the file.
    #[serde(skip_serializing_if = "Clone::clone")]
    pub auto_compact: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_send: Option<bool>,
    // Only the Mac knows both halves of a system pair. An explicit theme
    // choice takes precedence, even if the same ID happens to be active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theme_paired: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    appearance_revision: Option<u64>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            context_window: 400_000,
            max_subagents: 4,
            auto_compact: true,
            theme: None,
            mode: None,
            accent: None,
            accent_send: None,
            theme_paired: None,
            appearance_revision: None,
        }
    }
}

impl Config {
    fn validate(&self) -> Result<()> {
        ensure!(self.context_window > 0, "context_window must be positive");
        if let Some(mode) = self.mode.as_deref() {
            ensure!(
                matches!(mode, "system" | "light" | "dark"),
                "Use system, light or dark for mode."
            );
        }
        if let Some(accent) = self.accent.as_deref() {
            ensure!(
                ACCENTS.contains(&accent) || themes::hex(accent),
                "Use theme, system, an accent preset or #RRGGBB."
            );
        }
        Ok(())
    }

    // Snapshots stay small. Custom palettes live only in their original files.
    pub fn appearance(&self) -> Value {
        json!({
            "revision": self.appearance_revision.unwrap_or_default(),
            "theme": self.theme, "paired": self.theme_paired.unwrap_or(false),
            "mode": self.mode, "accent": self.accent, "accent_send": self.accent_send,
        })
    }

    fn preferences(&self, directory: &Path) -> Result<Value> {
        let mut data = json!(self);
        let fields = data.as_object_mut().context("Expected config fields")?;
        fields.remove("appearance_revision");
        fields.remove("theme_paired");
        if let Some(id) = self.theme.as_deref() {
            match themes::resolve(directory, id) {
                Ok(Some((_, theme))) => data["custom_theme"] = theme,
                Ok(None) => (),
                Err(error) => data["theme_error"] = json!(error.to_string()),
            }
        }
        Ok(data)
    }
}

const FILE: &str = "config.json";

fn stage(root: &Path, config: &impl Serialize) -> Result<tempfile::NamedTempFile> {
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
    config.validate()?;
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

type Fields = serde_json::Map<String, Value>;

enum Writer<'a> {
    Lead(&'a Run, &'a CancellationToken),
    Interface(u64),
}

fn change(app: &Service, r: &Run, mut args: Value, stopped: &CancellationToken) -> Result<Value> {
    let fields = args.as_object_mut().context("Expected config fields")?;
    let op = fields.remove("op").unwrap_or(json!("get"));
    if op == "get" {
        r.check(&app.db.lock())?;
        let directory = app.home.join("themes");
        if fields.is_empty() {
            return load(&app.root)?.preferences(&directory);
        }
        // Inspect an inactive file before editing it without switching the
        // owner's theme just to read its contents.
        ensure!(
            fields.len() == 1,
            "Use get with an optional custom_theme ID."
        );
        let id = required(&args, "custom_theme")?;
        let (_, file) = themes::resolve(&directory, id)?.context("Choose a custom theme ID.")?;
        return Ok(json!({"custom_theme":file}));
    }
    ensure!(
        op == "set" && !fields.is_empty(),
        "Use get or set with at least one setting."
    );
    ensure!(
        r.parent.is_none() && !r.scheduled,
        "Only the interactive lead can change Helix settings."
    );
    r.check(&app.db.lock())?;
    ensure!(
        !fields.contains_key("appearance_revision") && !fields.contains_key("theme_paired"),
        "Use theme to select a theme."
    );
    let config = write(app, Writer::Lead(r, stopped), fields)?;
    config.preferences(&app.home.join("themes"))
}

const APPEARANCE: &[&str] = &["theme", "mode", "accent", "accent_send"];

// Settings and the View menu can change only the displayed preferences. They
// never send theme files, limits or model settings back to the service.
pub fn sync_appearance(app: &Service, mut args: Value) -> Result<Value> {
    let revision = args["revision"]
        .as_u64()
        .context("Missing appearance revision")?;
    let fields = args
        .as_object_mut()
        .context("Expected appearance settings")?;
    fields.remove("revision");
    let paired = fields.remove("paired");
    ensure!(
        !fields.is_empty() && fields.keys().all(|k| APPEARANCE.contains(&k.as_str())),
        "Expected appearance settings"
    );
    if let Some(paired) = paired {
        ensure!(
            fields.contains_key("theme") && paired.is_boolean(),
            "Expected a theme and pairing state"
        );
        if paired == true {
            fields.insert("theme_paired".into(), paired);
        }
    }
    Ok(write(app, Writer::Interface(revision), fields)?.appearance())
}

struct ThemeEdit {
    path: PathBuf,
    before: Option<Stamp>,
    file: tempfile::TempPath,
}

impl ThemeEdit {
    fn prepare(directory: &Path, id: &str, data: &Value) -> Result<Self> {
        fs::create_dir_all(directory)?;
        let path = themes::target(directory, id)?;
        let before = Stamp::read(&path);
        let parent = path.parent().context("Missing theme directory")?;
        let staged = stage(parent, data)?;
        if before.is_some() {
            staged
                .as_file()
                .set_permissions(fs::metadata(&path)?.permissions())?;
        }
        let file = staged.into_temp_path();
        ensure!(
            themes::target(directory, id)? == path,
            "The theme changed while saving."
        );
        Ok(Self { path, before, file })
    }

    fn publish(self) -> Result<(), tempfile::PathPersistError> {
        if self.before.is_some() {
            self.file.persist(self.path)
        } else {
            self.file.persist_noclobber(self.path)
        }
    }
}

fn write(app: &Service, writer: Writer<'_>, fields: &mut Fields) -> Result<Config> {
    // Keep partial updates ordered while readers use the last published file.
    static WRITES: Mutex<()> = parking_lot::const_mutex(());
    let _write = WRITES.lock();
    let path = app.root.join(FILE);
    let before = Stamp::read(&path);
    let current = load(&app.root)?;
    let revision = current.appearance_revision.unwrap_or_default();
    if let Writer::Interface(expected) = writer
        && expected != revision
    {
        // The Mac will merge any outstanding local edits with this new state.
        return Ok(current);
    }

    let directory = app.home.join("themes");
    let payload = fields.remove("custom_theme");
    let custom_id = payload.as_ref().map(themes::validate).transpose()?;
    if let Some(theme) = fields.get("theme") {
        let id = theme.as_str().context("Expected a theme ID")?;
        if Some(id) != custom_id {
            themes::resolve(&directory, id)?;
        }
    }
    let mut next = serde_json::to_value(&current)?;
    let values = next.as_object_mut().context("Expected config fields")?;
    if fields.contains_key("theme") {
        values.remove("theme_paired");
    }
    ensure!(
        !fields.values().any(Value::is_null),
        "A setting cannot be null."
    );
    let appearance = payload.is_some() || APPEARANCE.iter().any(|key| fields.contains_key(*key));
    values.append(fields);
    let mut config: Config = serde_json::from_value(next)?;
    config.validate()?;
    if appearance {
        config.appearance_revision = Some(
            revision
                .checked_add(1)
                .context("Invalid appearance revision")?,
        );
    }
    let theme = custom_id
        .zip(payload.as_ref())
        .map(|(id, data)| ThemeEdit::prepare(&directory, id, data))
        .transpose()?;
    let temp = stage(&app.root, &config)?.into_temp_path();
    let _publication = PUBLICATION.write();
    ensure!(
        Stamp::read(&path) == before
            && theme
                .as_ref()
                .is_none_or(|t| Stamp::read(&t.path) == t.before),
        "Settings changed on disk. Read them again before saving."
    );
    // Keep only the atomic renames ordered with cancellation. No stat, file
    // contents, sync or cleanup of a rejected edit under the database lock.
    let (result, theme_saved) = {
        let db = app.db.lock();
        if let Writer::Lead(r, stopped) = writer {
            r.check(&db)?;
            ensure!(!stopped.is_cancelled(), "Cancelled");
        }
        // Publish the palette first so a newly selected ID always resolves.
        let (result, theme_saved) = match theme.map(ThemeEdit::publish) {
            Some(Err(error)) => (Err(error), false),
            published => (temp.persist(path), published.is_some()),
        };
        if result.is_ok() {
            app.changed();
        }
        (result, theme_saved)
    };
    // An error owns the rejected path. Drop it after releasing the writer.
    if theme_saved {
        result.context("Saved the theme file, but could not save the settings")?;
    } else {
        result?;
    }
    Ok(config)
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
async fn appearance_changes_are_partial_and_follow_the_live_snapshot() -> Result<()> {
    let (_tmp, app, r) = crate::tests::setup().await?;
    let set = |args| tool(&app, &r, args);
    let before = snapshot::read(&app, json!({})).await?;
    let edit =
        json!({"op":"set","theme":"washi","mode":"dark","accent":"#FFFF00","accent_send":true});
    let result = set(edit).await?;
    assert_eq!(result, set(json!({"op":"get"})).await?);
    assert_eq!(result["accent_send"], true);
    assert_eq!(result["mode"], "dark");
    assert_eq!(result["theme"], "washi");
    let next = snapshot::read(&app, json!({"cursor":before["cursor"]})).await?;
    let preferences = &next["appearance"];
    assert_eq!(preferences["accent"], "#FFFF00");
    assert_ne!(preferences["revision"], before["appearance"]["revision"]);

    let change = json!({"revision":preferences["revision"],"accent":"teal"});
    let update = commands::handle(&app, "appearance.set", &change, &uuid()).await?;
    assert_eq!(update["accent"], "teal");
    assert_eq!(update["theme"], "washi");
    let stale = json!({"revision":preferences["revision"],"accent":"red"});
    assert_eq!(
        commands::handle(&app, "appearance.set", &stale, &uuid()).await?,
        update
    );
    assert!(
        commands::handle(
            &app,
            "appearance.set",
            &json!({"revision":update["revision"],"context_window":1}),
            &uuid()
        )
        .await
        .is_err()
    );
    let after = set(json!({"op":"set","max_subagents":2})).await?;
    assert_eq!(after["accent"], "teal");
    assert_eq!(after["accent_send"], true);
    assert_eq!(after["context_window"], 400000);
    assert_eq!(snapshot::read(&app, json!({})).await?["appearance"], update);
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn only_interactive_leads_can_publish_valid_appearance_edits() -> Result<()> {
    let (_tmp, app, r) = crate::tests::setup().await?;
    let path = app.home.join("themes").join("tide.json");
    let payload = json!({"id":"tide","name":"Tide","dark":{"mint":"#13CF9A"}});
    let save = json!({"op":"set","theme":"tide","custom_theme":payload});
    let mut child = r.clone();
    child.parent = Some(uuid());
    let mut schedule = r.clone();
    schedule.scheduled = true;
    for run in [&child, &schedule] {
        assert!(
            tool(&app, run, save.clone())
                .await
                .unwrap_err()
                .to_string()
                .contains("interactive lead")
        );
    }
    for args in [
        json!({"op":"set","mode":"night","custom_theme":payload}),
        json!({"op":"set","accent":"#FFFFFG"}),
        json!({"op":"set","accent":"#fff"}),
        json!({"op":"set","accent_send":"true"}),
        json!({"op":"set","accent":null}),
        json!({"op":"set","theme":"missing"}),
        json!({"op":"set","custom_theme":{"id":"../tide"}}),
        json!({"op":"set","custom_theme":{"id":"InStruMent"}}),
        json!({"op":"set","custom_theme":{"id":"tide","light":{"ink":"bad"}}}),
    ] {
        assert!(tool(&app, &r, args.clone()).await.is_err(), "{args}");
    }
    assert!(!path.exists() && !app.home.join("tide.json").exists());
    assert_eq!(tool(&app, &r, json!({})).await?, json!(Config::default()));
    tool(&app, &r, save).await?;
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path)?)?, payload);
    let mut edited = payload;
    edited["name"] = json!("High tide");
    fs::write(&path, edited.to_string())?;
    let live = tool(&app, &r, json!({})).await?;
    assert_eq!(live["custom_theme"], edited);
    assert_eq!(live["theme"], "tide");
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn an_inactive_custom_theme_can_be_read_and_updated_in_place() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let (_tmp, app, r) = crate::tests::setup().await?;
    let directory = app.home.join("themes");
    fs::create_dir_all(&directory)?;
    let file = directory.join("import.json");
    fs::write(&file, r#"{"id":"tide","name":"Tide","texture":"dots"}"#)?;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640))?;
    let mut edit = tool(&app, &r, json!({"op":"get","custom_theme":"tide"})).await?;
    edit["custom_theme"]["name"] = json!("High Tide");
    edit["op"] = json!("set");
    let settings = tool(&app, &r, edit).await?;
    assert!(settings.get("theme").is_none());
    let updated: Value = serde_json::from_slice(&fs::read(&file)?)?;
    assert_eq!(
        updated,
        json!({"id":"tide","name":"High Tide","texture":"dots"})
    );
    assert_eq!(file.metadata()?.permissions().mode() & 0o777, 0o640);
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
