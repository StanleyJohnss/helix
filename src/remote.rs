//! An optional second owner interface. Only the native socket can open a
//! listener, mint an invitation or revoke devices. A phone never gets IPC.
use crate::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use std::{fs, io::Write};
use tokio::sync::Mutex as AsyncMutex;

mod api;
pub(super) use api::check_target;
mod network;
#[cfg(test)]
mod tests;
mod web;

const FILE: &str = "remote.json";
const INVITATION_LIFETIME: i64 = 5 * 60;
const DEVICE_LIFETIME: i64 = 30 * 24 * 60 * 60;

#[derive(Default)]
pub struct Remote(AsyncMutex<State>);

#[derive(Default)]
struct State {
    saved: Saved,
    pair_changed: Arc<Notify>,
    running: Option<network::Running>,
    error: Option<String>,
}

// Do not put these preferences in the model-facing config tool or receipts.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    settings: Settings,
    #[serde(default)]
    origin: Option<String>,
    #[serde(default)]
    pair: Option<Invitation>,
    #[serde(default)]
    devices: Vec<Device>,
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Tailscale,
    Lan,
    Loopback,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
struct Settings {
    enabled: bool,
    bind_mode: Mode,
    #[serde(default)]
    address: String,
    port: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_mode: Mode::Tailscale,
            address: String::new(),
            port: 7742,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Invitation {
    id: String,
    hash: String,
    expires: i64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Device {
    name: String,
    hash: String,
    created: i64,
    expires: i64,
}

fn secret() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("Could not create a pairing key."))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn save_private(path: &Path, value: &impl Serialize) -> Result<()> {
    // NamedTempFile is created as 0600. Never write a plaintext cookie or
    // invitation to disk, including while replacing the settings file.
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("Missing folder")?)?;
    serde_json::to_writer(&mut file, value)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

impl Saved {
    fn write(&self, root: &Path) -> Result<()> {
        save_private(&root.join(FILE), self).context("Could not save Mobile Remote settings.")
    }

    fn prune(&mut self) {
        let at = now();
        self.devices.retain(|d| d.expires > at);
        if self.pair.as_ref().is_some_and(|p| p.expires <= at) {
            self.pair = None;
        }
    }

    fn clear(&mut self) {
        self.devices.clear();
        self.pair = None;
    }
}

impl State {
    fn describe(&self) -> Value {
        let running = self.running.as_ref();
        let pair = self.saved.pair.as_ref().filter(|p| p.expires > now());
        let mut value = json!(self.saved.settings);
        value["addresses"] = json!(network::interfaces().unwrap_or_default());
        value["url"] = json!(running.map(|r| &r.origin));
        value["fingerprint"] = json!(running.and_then(|r| r.fingerprint.as_deref()));
        value["error"] = json!(self.error);
        value["pair_id"] = json!(pair.map(|p| &p.id));
        value["pair_expires"] = json!(pair.map(|p| p.expires));
        value["devices"] = Value::Array(
            self.saved
                .devices
                .iter()
                .filter(|d| d.expires > now())
                .map(|d| json!({"name":d.name,"created":d.created,"expires":d.expires}))
                .collect(),
        );
        value
    }

    fn invite(&mut self, root: &Path) -> Result<String> {
        let running = self
            .running
            .as_ref()
            .context("Enable Mobile Remote first.")?;
        let token = secret()?;
        let mut next = self.saved.clone();
        next.prune();
        next.pair = Some(Invitation {
            id: uuid(),
            hash: digest(&token),
            expires: now() + INVITATION_LIFETIME,
        });
        next.write(root)?;
        self.saved = next;
        Ok(format!("{}/#pair={token}", running.origin))
    }

    /// Check and consume under the same lock. A second scan can never issue
    /// another cookie, even when both requests arrived together.
    fn exchange(&mut self, app: &App, origin: &str, token: &str, name: &str) -> Result<String> {
        ensure!(
            self.saved.origin.as_deref() == Some(origin)
                && self.running.is_some()
                && self
                    .saved
                    .pair
                    .as_ref()
                    .is_some_and(|p| p.expires > now() && p.hash == digest(token)),
            "This code expired or was already used. Get a new one on your Mac."
        );
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 100 && !name.chars().any(char::is_control),
            "Enter a short device name."
        );
        let session = secret()?;
        let created = now();
        let mut next = self.saved.clone();
        next.prune();
        next.pair = None;
        next.devices.push(Device {
            name: name.to_owned(),
            hash: digest(&session),
            created,
            expires: created + DEVICE_LIFETIME,
        });
        next.write(&app.root)?;
        self.saved = next;
        self.pair_changed.notify_waiters();
        app.changed();
        Ok(session)
    }

    fn expires(&self, origin: &str, cookie: &str) -> Option<i64> {
        if self.running.is_none() || self.saved.origin.as_deref() != Some(origin) {
            return None;
        }
        let hash = digest(cookie);
        self.saved
            .devices
            .iter()
            .find(|d| d.expires > now() && d.hash == hash)
            .map(|d| d.expires)
    }

    async fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            running.close().await;
        }
    }

    async fn revoke(&mut self, app: &App, disable: bool) -> Result<()> {
        self.saved.clear();
        if disable {
            self.saved.settings.enabled = false;
            self.saved.origin = None;
            self.error = None;
            self.stop().await;
        } else if let Some(running) = &self.running {
            running.disconnect().await;
        }
        if let Err(error) = self.saved.write(&app.root) {
            // A full disk must not keep the listener or old sessions alive.
            self.stop().await;
            self.saved.settings.enabled = false;
            self.saved.origin = None;
            self.error = Some(if fs::remove_file(app.root.join(FILE)).is_ok() {
                "Could not save the change. Mobile Remote is off.".to_owned()
            } else {
                "Mobile Remote stopped, but the change could not be saved. Check disk access before restarting Helix.".to_owned()
            });
            self.pair_changed.notify_waiters();
            return Err(error);
        }
        Ok(())
    }

    async fn configure(&mut self, app: &App, settings: Settings) -> Result<()> {
        if !settings.enabled {
            self.saved.settings = settings;
            return self.revoke(app, true).await;
        }
        ensure!(
            settings.port != 0 || app.fixture,
            "Choose a port from 1 to 65535."
        );
        let endpoint = network::resolve(&settings)?;
        if let Some(current) = &self.running
            && current.address == endpoint.address
            && current.port == settings.port
            && self.saved.settings.bind_mode == settings.bind_mode
        {
            if self.saved.settings != settings {
                // Switching between an explicit address and Automatic may
                // resolve to the same socket. The UI still promises logout.
                let mut next = self.saved.clone();
                next.settings = settings;
                next.clear();
                next.write(&app.root)?;
                current.disconnect().await;
                self.saved = next;
            }
            self.error = None;
            return Ok(());
        }
        // Bind before replacing a working listener. On error the previous
        // endpoint remains available and is still the one shown in Settings.
        let server = network::bind(app, endpoint, settings.port)?;
        let settings = Settings {
            port: server.port,
            ..settings
        };
        let mut next = self.saved.clone();
        if next.origin.as_deref() != Some(&server.origin) || next.settings != settings {
            next.clear();
        }
        next.settings = settings;
        next.origin = Some(server.origin.clone());
        next.prune();
        next.write(&app.root)?;
        self.stop().await;
        self.running = Some(server.start(app));
        self.saved = next;
        self.error = None;
        Ok(())
    }
}

/// A missing or damaged file must never prevent the main service from starting.
pub async fn restore(app: &App) {
    let mut state = app.remote.0.lock().await;
    match fs::read(app.root.join(FILE)) {
        Ok(bytes) => match serde_json::from_slice::<Saved>(&bytes) {
            Ok(data) => {
                state.saved = data;
                let settings = state.saved.settings.clone();
                if settings.enabled
                    && let Err(error) = state.configure(app, settings).await
                {
                    state.error = Some(error.to_string());
                }
            }
            Err(_) => {
                state.error =
                    Some("Could not read Mobile Remote settings. Choose your network again.".into())
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => state.error = Some("Could not open Mobile Remote settings.".into()),
    }
}

/// Keep a single read open for this public invitation ID. Only pairing
/// changes and clock adjustments can change the deadline or invalidate it.
async fn wait(app: &App, id: &str) -> Result<Value> {
    let mut clock = app.power.subscribe();
    loop {
        let state = app.remote.0.lock().await;
        let remaining = state
            .saved
            .pair
            .as_ref()
            .filter(|pair| pair.id == id)
            .and_then(|pair| chrono::DateTime::from_timestamp(pair.expires, 0))
            .and_then(|expires| (expires - chrono::Utc::now()).to_std().ok());
        let Some(remaining) = remaining else {
            return Ok(state.describe());
        };
        // Register under the same lock as exchange so a scan cannot be lost.
        let changed = state.pair_changed.clone().notified_owned();
        drop(state);
        tokio::select! {
            _ = changed => {},
            _ = tokio::time::sleep(remaining) => {},
            _ = clock.changed() => {},
            _ = app.shutdown.cancelled() => bail!("Helix is stopping."),
        }
    }
}

/// Called only by the private native socket. Secrets stay out of snapshots and
/// the generic command receipt table.
pub async fn command(app: &App, op: &str, args: &Value) -> Result<Value> {
    if op == "wait" {
        return wait(app, required(args, "pair_id")?).await;
    }
    let mut state = app.remote.0.lock().await;
    let mut link = None;
    match op {
        "get" => return Ok(state.describe()),
        "set" => {
            let settings = if args["enabled"] == false {
                Settings {
                    enabled: false,
                    ..state.saved.settings.clone()
                }
            } else {
                serde_json::from_value(args.clone()).context("Choose a network and port.")?
            };
            state.configure(app, settings).await?;
        }
        "pair" => link = Some(state.invite(&app.root)?),
        "revoke" => state.revoke(app, false).await?,
        _ => bail!("Unknown Mobile Remote command"),
    }
    state.pair_changed.notify_waiters();
    app.changed();
    let mut value = state.describe();
    if let Some(link) = link {
        value["pair_url"] = json!(link);
    }
    Ok(value)
}
