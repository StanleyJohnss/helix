use crate::{
    bundle::Info,
    manifest::{MANIFEST_LIMIT, Manifest},
    *,
};
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Write},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::sync::watch;
use url::Url;

struct Prepared {
    dir: TempDir,
    manifest: Manifest,
}

struct Cache {
    fingerprint: Option<String>,
    /// A manifest whose archive was unpacked and refused. Trying the same
    /// bytes again only costs disk writes, until the owner asks for it.
    refused: Option<(String, String)>,
    staged: Option<Prepared>,
}

enum Channel {
    Local(PathBuf),
    Secure(Url, reqwest::Client),
}

// GitHub resolves "latest" to a tagged release, then to a signed asset URL.
// Keep other HTTPS channels on their existing direct-download policy.
fn github_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && match url.host_str() {
            Some("github.com") => url
                .path()
                .starts_with("/StanleyJohnss/helix/releases/download/"),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com") => true,
            _ => false,
        }
}

/// One updater per service. The background checker cannot trigger installation.
pub struct Updater {
    app: PathBuf,
    info: Info,
    root: PathBuf,
    service: Channel,
    cache: tokio::sync::Mutex<Cache>,
    status: watch::Sender<Value>,
}

impl Updater {
    pub fn new(root: &Path) -> Result<Self> {
        let app = bundle::current()?;
        let info = Info::load(&app)?;
        let root = root.canonicalize()?;
        manifest::private(&root)?;
        let service = if let Some(endpoint) = &info.feed {
            let redirects = if *endpoint == github_feed() {
                Policy::custom(|attempt| {
                    if github_redirect(attempt.url()) {
                        Policy::default().redirect(attempt)
                    } else {
                        attempt.stop()
                    }
                })
            } else {
                Policy::none()
            };
            let http = reqwest::Client::builder()
                // Keep the signed archive's original bytes and Content-Length.
                .no_gzip()
                .https_only(true)
                .redirect(redirects)
                .referer(false)
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(180))
                .build()?;
            Channel::Secure(Url::parse(endpoint)?, http)
        } else {
            let parent = app.parent().context("Application folder not found.")?;
            let installed = info.user_feed.is_some()
                && std::env::home_dir()
                    .and_then(|home| home.canonicalize().ok())
                    .is_some_and(|home| app == home.join("Applications/Helix.app"));
            Channel::Local(parent.join(if installed {
                bundle::USER_FEED
            } else {
                "Updates"
            }))
        };
        let status =
            json!({"state":"idle","build":info.build,"version":info.version,"progress":0.0});
        Ok(Self {
            app,
            info,
            root,
            service,
            cache: tokio::sync::Mutex::new(Cache {
                fingerprint: None,
                refused: None,
                staged: None,
            }),
            status: watch::Sender::new(status),
        })
    }

    pub fn status(&self) -> Value {
        self.status.borrow().clone()
    }

    /// A slow reader only needs the latest state, including the last progress update.
    pub fn subscribe(&self) -> watch::Receiver<Value> {
        self.status.subscribe()
    }

    pub fn local_feed(&self) -> Option<&Path> {
        match &self.service {
            Channel::Local(dir) => Some(dir),
            Channel::Secure(..) => None,
        }
    }

    fn publish(&self, next: Value) {
        self.status.send_if_modified(|status| {
            if *status == next {
                return false;
            }
            *status = next;
            true
        });
    }

    fn progress(status: &watch::Sender<Value>, fraction: f64) {
        status.send_modify(|current| current["progress"] = json!(fraction));
    }

    pub async fn poll(&self) -> Result<Value> {
        self.check(false).await
    }

    pub async fn refresh(&self) -> Result<Value> {
        self.check(true).await
    }

    fn state(&self, name: &str) -> Value {
        json!({"state":name,"build":self.info.build,"version":self.info.version,"progress":0.0,
            "source":match &self.service{Channel::Local(_)=>"local",Channel::Secure(_,_)=>"https"}})
    }

    fn failure(&self, err: &anyhow::Error) {
        let mut status = self.state("error");
        status["error"] = json!(err.to_string());
        self.publish(status);
    }

    async fn check(&self, force: bool) -> Result<Value> {
        let mut cache = self.cache.lock().await;
        if self.status.borrow()["state"] == "restarting" {
            return Ok(self.status());
        }
        let result = self.check_channel(&mut cache, force).await;
        if let Err(e) = &result {
            cache.staged = None;
            cache.fingerprint = None;
            self.failure(e);
        }
        result.map(|_| self.status())
    }

    async fn check_channel(&self, cache: &mut Cache, force: bool) -> Result<()> {
        let started = Instant::now();
        let manifest = match &self.service {
            Channel::Local(dir) => {
                let path = dir.join("latest.json");
                if !path.try_exists().context("Update folder unavailable.")? {
                    cache.staged = None;
                    cache.fingerprint = None;
                    self.publish(self.state("current"));
                    return Ok(());
                }
                manifest::read(&path, MANIFEST_LIMIT)
                    .context("Could not open the local update manifest.")?
            }
            Channel::Secure(url, http) => {
                self.publish(self.state("checking"));
                let mut response = http
                    .get(url.clone())
                    .send()
                    .await
                    .context("Unable to check for updates.")?;
                ensure!(
                    response.status().is_success(),
                    "The update feed could not be loaded."
                );
                let mut data = Vec::new();
                while let Some(chunk) =
                    response.chunk().await.context("Update feed interrupted.")?
                {
                    ensure!(
                        data.len() + chunk.len() <= MANIFEST_LIMIT as usize,
                        "Invalid update feed size."
                    );
                    data.extend_from_slice(&chunk);
                }
                data
            }
        };
        let fingerprint = manifest::hash(&manifest[..])?;
        if !force && matches!(self.service, Channel::Local(_)) {
            if cache.fingerprint.as_ref() == Some(&fingerprint) {
                return Ok(());
            }
            if let Some((_, error)) = cache.refused.as_ref().filter(|r| r.0 == fingerprint) {
                // The status may have changed while the feed was away.
                self.failure(&anyhow::anyhow!(error.clone()));
                return Ok(());
            }
        }
        self.publish(self.state("checking"));
        let signed = Manifest::verify(&manifest, &self.info)?;
        cache.fingerprint = Some(fingerprint.clone());
        cache.refused = None;
        let release = &signed.release;
        if release.build <= self.info.build {
            cache.staged = None;
            self.publish(self.state("current"));
            return Ok(());
        }
        let marker = install::failure_marker(&self.root, release.build);
        if marker.try_exists()? && !force {
            bail!(
                "The previous update did not start. Helix restored your app. Check again to retry."
            )
        }
        let mut state = self.state("preparing");
        state["available"] = json!(release.build);
        state["version"] = json!(release.version);
        self.publish(state.clone());
        if cache.staged.as_ref().is_none_or(|s| {
            s.manifest.release != *release || !s.dir.path().join(bundle::STAGED_BUNDLE).exists()
        }) {
            // This sibling holds the downloaded app, then the previous bundle after a swap.
            let dir = tempfile::Builder::new()
                .prefix(".helix-update-")
                .suffix(".noindex")
                .tempdir_in(self.app.parent().context("Application folder not found.")?)
                .context("Helix needs a writable app folder. Move it to your Applications folder and reopen it.")?;
            std::fs::set_permissions(
                dir.path(),
                std::os::unix::fs::PermissionsExt::from_mode(0o700),
            )?;
            let mut file = tempfile::tempfile_in(dir.path())?;
            match &self.service {
                Channel::Local(source) => {
                    let path = source.join(&release.file);
                    let length = release.size;
                    let status = self.status.clone();
                    file = tokio::task::spawn_blocking(move || -> Result<File> {
                        let mut input = manifest::file(&path, length)
                            .context("The local update archive is missing or incomplete.")?;
                        let mut buffer = vec![0; 256 * 1024];
                        let mut n = 0;
                        loop {
                            let used = input.read(&mut buffer)?;
                            if used == 0 {
                                break;
                            }
                            n += used as u64;
                            ensure!(n <= length, "Update larger than expected.");
                            file.write_all(&buffer[..used])?;
                            Self::progress(&status, 0.60 * n as f64 / length as f64);
                        }
                        Ok(file)
                    })
                    .await??;
                }
                Channel::Secure(url, http) => {
                    let mut response = http
                        .get(url.join(&release.file)?)
                        .send()
                        .await
                        .context("Could not download this update.")?;
                    ensure!(
                        response.status().is_success()
                            && response.content_length().is_none_or(|n| n == release.size),
                        "Unexpected update response."
                    );
                    let mut n = 0;
                    let mut remote = tokio::fs::File::from_std(file);
                    while let Some(bytes) = response
                        .chunk()
                        .await
                        .context("The update download was interrupted.")?
                    {
                        use tokio::io::AsyncWriteExt;
                        n += bytes.len() as u64;
                        ensure!(n <= release.size, "Update larger than expected.");
                        remote.write_all(&bytes).await?;
                        Self::progress(&self.status, 0.60 * n as f64 / release.size as f64);
                    }
                    file = remote.into_std().await;
                }
            }
            let (app, info, status) = (self.app.clone(), self.info.clone(), self.status.clone());
            let prepared = tokio::task::spawn_blocking(move || -> Result<Prepared> {
                let next = bundle::unpack(file, dir.path(), &signed.release)?;
                Self::progress(&status, 0.85);
                bundle::verify(&app, &info, &next, &signed.release)?;
                manifest::bounded_write(&dir.path().join("latest.json"), &manifest)?;
                Ok(Prepared {
                    dir,
                    manifest: signed,
                })
            })
            .await?;
            if let Err(error) = &prepared {
                cache.refused = Some((fingerprint, error.to_string()));
            }
            cache.staged = Some(prepared?);
        }
        state["progress"] = json!(1.0);
        state["elapsed_ms"] = json!(started.elapsed().as_millis());
        state["state"] = json!("ready");
        self.publish(state);
        Ok(())
    }

    pub async fn install(&self) -> Result<Value> {
        let mut cache = self.cache.lock().await;
        let mut state = self.status();
        ensure!(state["state"] == "ready", "No verified update is ready.");
        let staged = cache
            .staged
            .take()
            .context("The verified update is no longer available.")?;
        let (app, root) = (self.app.clone(), self.root.clone());
        let result = tokio::task::spawn_blocking(move || -> Result<()> {
            install::handoff(&app, &root, staged.dir.path())?;
            let _ = staged.dir.keep();
            Ok(())
        })
        .await?;
        if let Err(e) = result {
            cache.fingerprint = None;
            self.failure(&e);
            return Err(e);
        }
        state["state"] = json!("restarting");
        self.publish(state.clone());
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Release, filename, hash, public_key};

    #[test]
    fn github_release_assets_keep_their_repository_and_transport() -> Result<()> {
        let feed = Url::parse(&github_feed())?;
        let archive = feed.join(&filename(42))?;
        for asset in [feed, archive] {
            let tagged = asset
                .as_str()
                .replace("/latest/download/", "/download/v1.0/");
            assert!(github_redirect(&Url::parse(&tagged)?));
            assert!(!github_redirect(&Url::parse(
                &tagged.replace("/helix/", "/other/")
            )?));
        }
        assert!(github_redirect(&Url::parse(
            "https://release-assets.githubusercontent.com/asset?sig=test"
        )?));
        for other in [
            "http://release-assets.githubusercontent.com/asset",
            "https://release-assets.githubusercontent.com.example.org/asset",
            "https://user@objects.githubusercontent.com/asset",
        ] {
            assert!(!github_redirect(&Url::parse(other)?));
        }
        Ok(())
    }

    #[tokio::test]
    async fn progress_from_blocking_work_wakes_a_slow_reader_with_the_latest_value() -> Result<()> {
        let (status, mut reader) = watch::channel(json!({"state":"preparing","progress":0.0}));
        let writer = status.clone();
        tokio::task::spawn_blocking(move || {
            Updater::progress(&writer, 0.30);
            Updater::progress(&writer, 0.60);
        })
        .await?;
        assert!(reader.has_changed()?);
        assert_eq!(reader.borrow_and_update()["progress"], 0.60);
        assert!(!reader.has_changed()?);
        Ok(())
    }

    #[tokio::test]
    async fn a_refused_archive_is_prepared_once_until_the_owner_retries() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let (private, feed) = (root.join("signing"), root.join("Updates"));
        std::fs::create_dir(&feed)?;
        let info = Info::sample(public_key(&private)?, 1);
        let archive = feed.join(filename(2));
        let publish = |bytes: &[u8]| -> Result<()> {
            std::fs::write(&archive, bytes)?;
            let release = Release {
                schema: 1,
                id: info.id.clone(),
                arch: std::env::consts::ARCH.into(),
                build: 2,
                version: "2".into(),
                minimum: "14.4".into(),
                file: filename(2),
                size: bytes.len() as u64,
                archive_sha256: hash(bytes)?,
                bundle_sha256: "1".repeat(64),
            };
            let signed = Manifest::sign(&private, &info, release)?;
            Ok(std::fs::write(
                feed.join("latest.json"),
                serde_json::to_vec(&signed)?,
            )?)
        };
        publish(b"not an archive")?;
        let updater = Updater {
            app: root.join("Helix.app"),
            info: info.clone(),
            root: root.clone(),
            service: Channel::Local(feed.clone()),
            cache: tokio::sync::Mutex::new(Cache {
                fingerprint: None,
                refused: None,
                staged: None,
            }),
            status: watch::Sender::new(json!({"state":"idle"})),
        };
        // Feed notifications can arrive back-to-back, including after replacement.
        let mut status = updater.subscribe();
        assert!(updater.poll().await.is_err());
        assert!(status.has_changed()?);
        let error = status.borrow_and_update().clone();
        assert_eq!(error["state"], "error");
        // Without its archive, a second attempt would end in another error.
        std::fs::remove_file(&archive)?;
        assert_eq!(updater.poll().await?, error);
        assert!(!status.has_changed()?);
        // The feed folder may be away for a while.
        let (latest, away) = (feed.join("latest.json"), feed.join("away"));
        std::fs::rename(&latest, &away)?;
        assert_eq!(updater.poll().await?["state"], "current");
        std::fs::rename(&away, &latest)?;
        assert_eq!(updater.poll().await?, error);
        assert!(updater.refresh().await.is_err());
        assert_ne!(updater.status(), error);
        // An incomplete feed is read again, and so is a new manifest.
        assert!(updater.poll().await.is_err());
        publish(b"another archive")?;
        assert!(updater.poll().await.is_err());
        assert_eq!(updater.poll().await?["state"], "error");
        Ok(())
    }
}
