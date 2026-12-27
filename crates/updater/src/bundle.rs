//! Only flat, signed Helix application bundles are eligible for local installation.
use crate::manifest::{self, LIMIT, MANIFEST_LIMIT, Manifest, Release};
use crate::*;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    process::Command,
};
use walkdir::WalkDir;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(crate) const USER_FEED: &str = ".helix-update-feed.noindex";
// Launch Services can register an .app even inside a hidden .noindex
// directory. Only the live side of the atomic swap should have that suffix.
pub(crate) const STAGED_BUNDLE: &str = "Helix.app.noindex";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct Info {
    #[serde(rename = "CFBundleIdentifier")]
    pub id: String,
    #[serde(rename = "CFBundleExecutable")]
    main: String,
    #[serde(rename = "CFBundleShortVersionString")]
    pub version: String,
    #[serde(rename = "CFBundleVersion")]
    number: String,
    #[serde(rename = "HelixBuild")]
    pub build: u64,
    #[serde(rename = "LSMinimumSystemVersion")]
    pub minimum: String,
    #[serde(rename = "HelixUpdatePublicKey")]
    pub public_key: String,
    #[serde(default, rename = "HelixUpdateFeed")]
    pub feed: Option<String>,
    #[serde(default, rename = "HelixUserUpdateDirectory")]
    pub user_feed: Option<String>,
    #[serde(default, rename = "HelixFixture")]
    pub fixture: bool,
}

impl Info {
    pub(crate) fn load(app: &Path) -> Result<Self> {
        let data = manifest::read(&app.join("Contents/Info.plist"), 512 * 1024)?;
        let info: Self = plist::from_bytes(&data).context("No update channel in this build.")?;
        ensure!(
            info.id
                == if info.fixture {
                    "org.helix.desktop.fixture"
                } else {
                    "org.helix.desktop"
                }
                && info.main == "Helix"
                && info.build > 0
                && info.number == info.build.to_string(),
            "Unexpected app identity."
        );
        manifest::parse_key(&info.public_key)?;
        if let Some(dir) = &info.user_feed {
            ensure!(
                dir == USER_FEED && !info.fixture && info.feed.is_none(),
                "Invalid user installation channel."
            );
        }
        if let Some(feed) = &info.feed {
            let u = url::Url::parse(feed)?;
            ensure!(
                !info.fixture
                    && u.scheme() == "https"
                    && u.has_host()
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.query().is_none()
                    && u.fragment().is_none(),
                "A secure HTTPS address is required for the update feed."
            );
        }
        Ok(info)
    }

    #[cfg(test)]
    pub fn sample(key: String, build: u64) -> Self {
        Self {
            id: "org.helix.desktop.fixture".into(),
            main: "Helix".into(),
            build,
            number: build.to_string(),
            version: "1".into(),
            minimum: "14.4".into(),
            public_key: key,
            fixture: true,
            feed: None,
            user_feed: None,
        }
    }
}

/// Verify an existing product without running code inside the app or creating a new key.
pub fn check_user_build(private: &Path, app: &Path) -> Result<String> {
    let info = Info::load(app)?;
    ensure!(
        info.user_feed.as_deref() == Some(USER_FEED),
        "Build a local release with scripts/build.sh --release before installing."
    );
    manifest::require_key(private, &info.public_key)?;
    let uid = helix_process::effective_uid();
    for entry in WalkDir::new(app).follow_links(false) {
        let meta = entry?.metadata()?;
        ensure!(
            meta.uid() == uid
                && meta.mode() & 0o022 == 0
                && (meta.is_dir() || (meta.is_file() && meta.nlink() == 1)),
            "The application must contain only user-owned, unlinked files and directories."
        );
    }
    // Existing installations can predate the separate command-line client.
    architecture(app, app.join("Contents/MacOS/helix-cli").try_exists()?)?;
    signed_by(app, &info)
}

pub(crate) fn current() -> Result<PathBuf> {
    let current = std::env::current_exe()?.canonicalize()?;
    let app = current
        .ancestors()
        .nth(3)
        .context("No running application bundle.")?;
    ensure!(
        app.extension().is_some_and(|e| e == "app")
            && current
                .parent()
                .is_some_and(|p| p == app.join("Contents/MacOS")),
        "Updates require the packaged app."
    );
    Ok(app.to_owned())
}

fn paths(app: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut total = 0;
    ensure!(
        fs::symlink_metadata(app)?.is_dir(),
        "Expected a local application folder."
    );
    for entry in WalkDir::new(app).max_depth(32).follow_links(false) {
        let e = entry?;
        if e.file_type().is_dir() {
            continue;
        }
        ensure!(
            e.file_type().is_file(),
            "An update cannot contain links or device files."
        );
        let meta = e.metadata()?;
        ensure!(
            meta.nlink() == 1 && meta.mode() & 0o7000 == 0,
            "Unexpected file permissions in app bundle."
        );
        total += meta.len();
        ensure!(
            total <= LIMIT && files.len() < 2048,
            "Application exceeds update limits."
        );
        files.push(e.into_path());
    }
    files.sort_unstable();
    Ok(files)
}

fn relative<'a>(file: &'a Path, app: &Path) -> Result<&'a str> {
    file.strip_prefix(app)?
        .to_str()
        .context("Unsupported update file name.")
}

fn digest(app: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    for file in paths(app)? {
        let name = relative(&file, app)?;
        let mut input = manifest::file(&file, LIMIT)?;
        let metadata = input.metadata()?;
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name.as_bytes());
        hash.update([u8::from(metadata.mode() & 0o111 != 0)]);
        hash.update(metadata.len().to_be_bytes());
        manifest::hash_input(&mut hash, &mut input)?;
    }
    Ok(manifest::finish(hash))
}

fn zip_app(app: &Path, writer: impl Write + Seek) -> Result<()> {
    let mut archive = ZipWriter::new(writer);
    for file in paths(app)? {
        let mut input = manifest::file(&file, LIMIT)?;
        let mode = if input.metadata()?.mode() & 0o111 != 0 {
            0o755
        } else {
            0o644
        };
        let opts = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(1))
            .unix_permissions(mode);
        archive.start_file(format!("Helix.app/{}", relative(&file, app)?), opts)?;
        std::io::copy(&mut input, &mut archive)?;
    }
    archive.finish()?;
    Ok(())
}

fn require_system(minimum: &str) -> Result<()> {
    fn parse(version: &str) -> Result<[u32; 3]> {
        let mut numbers = [0u32; 3];
        for (slot, n) in version.trim().split('.').enumerate() {
            *numbers.get_mut(slot).context("Invalid macOS version.")? = n.parse()?;
        }
        Ok(numbers)
    }
    let version = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()?;
    ensure!(
        version.status.success()
            && parse(std::str::from_utf8(&version.stdout)?)? >= parse(minimum)?,
        "This update needs macOS {minimum} or later."
    );
    Ok(())
}

fn signed_by(app: &Path, info: &Info) -> Result<String> {
    let result = Command::new("/usr/bin/codesign")
        .args(["--display", "--verbose=4"])
        .arg(app)
        .output()?;
    let details = String::from_utf8_lossy(&result.stderr);
    ensure!(
        result.status.success(),
        "Cannot read the application signature."
    );
    let (signer, requirement) = signing_requirement(info, &details)?;
    // codesign treats a requirement without a leading equals sign as a file path.
    let valid = Command::new("/usr/bin/codesign")
        .args([
            "--verify",
            "--deep",
            "--strict",
            "--all-architectures",
            "-R",
        ])
        .arg(format!("={requirement}"))
        .arg(app)
        .output()?;
    ensure!(
        valid.status.success(),
        "The application signature or signing identity could not be verified."
    );
    Ok(signer)
}

fn signing_requirement(info: &Info, details: &str) -> Result<(String, String)> {
    let field = |name: &str| details.lines().find_map(|line| line.strip_prefix(name));
    ensure!(
        field("Identifier=") == Some(info.id.as_str()),
        "Code signature identifier does not match."
    );
    let team = field("TeamIdentifier=").context("Missing signing team.")?;
    if team == "not set" {
        ensure!(
            field("Signature=") == Some("adhoc"),
            "Unrecognized local signature."
        );
        return Ok((team.to_owned(), format!("identifier \"{}\"", info.id)));
    }
    ensure!(
        team.len() == 10 && team.bytes().all(|c| c.is_ascii_alphanumeric()),
        "Invalid signing team."
    );
    let base = format!(
        "anchor apple generic and identifier \"{}\" and certificate leaf[subject.OU] = \"{}\"",
        info.id, team
    );
    // The displayed authority selects a requirement. Only codesign can validate the chain.
    // Keep the original Developer ID receipt format distinct from a personal build on the same team.
    if field("Authority=").is_some_and(|name| name.starts_with("Apple Development:")) {
        ensure!(
            info.user_feed.as_deref() == Some(USER_FEED),
            "Apple Development signing requires a local user channel."
        );
        let requirement = format!(
            "{base} and certificate 1[field.1.2.840.113635.100.6.2.1] exists \
             and certificate leaf[field.1.2.840.113635.100.6.1.12] exists \
             and !(entitlement[\"com.apple.security.get-task-allow\"] exists)"
        );
        Ok((format!("development:{team}"), requirement))
    } else {
        let requirement =
            format!("{base} and certificate leaf[field.1.2.840.113635.100.6.1.13] exists");
        Ok((team.to_owned(), requirement))
    }
}

fn architecture(app: &Path, require_cli: bool) -> Result<()> {
    let cpu = match std::env::consts::ARCH {
        "aarch64" => 0x0100_000c_u32,
        "x86_64" => 0x0100_0007_u32,
        _ => bail!("Unsupported architecture."),
    };
    for bin in [
        "Helix",
        "helix-cli",
        "helix-service",
        "helix-update",
        "helix-worker",
        "helix-wake",
        "helix-waked",
        "helix-tab",
        "rg",
    ] {
        if bin == "helix-cli" && !require_cli {
            continue;
        }
        let mut f = manifest::file(&app.join("Contents/MacOS").join(bin), LIMIT)?;
        ensure!(
            f.metadata()?.mode() & 0o100 != 0,
            "Missing executable permission."
        );
        let mut header = [0u8; 8];
        f.read_exact(&mut header)?;
        ensure!(
            header[..4] == 0xfeed_facf_u32.to_le_bytes() && header[4..] == cpu.to_le_bytes(),
            "The update does not support this Mac."
        );
    }
    Ok(())
}

pub(crate) fn verify(live: &Path, info: &Info, next: &Path, release: &Release) -> Result<()> {
    ensure!(
        release.build > info.build,
        "Refusing to install an older or identical build."
    );
    let update = Info::load(next)?;
    ensure!(
        info.public_key == update.public_key
            && info.id == update.id
            && info.fixture == update.fixture
            && update.id == release.id
            && update.build == release.build
            && update.version == release.version
            && update.minimum == release.minimum,
        "The update metadata does not match the app."
    );
    require_system(&release.minimum)?;
    ensure!(
        digest(next)? == release.bundle_sha256,
        "Update contents changed after signing."
    );
    architecture(next, true)?;
    ensure!(
        signed_by(live, info)? == signed_by(next, &update)?,
        "Unexpected signing type or developer team."
    );
    Ok(())
}

pub(crate) fn unpack(mut input: File, dir: &Path, release: &Release) -> Result<PathBuf> {
    ensure!(
        input.metadata()?.len() == release.size,
        "Incomplete update."
    );
    input.rewind()?;
    ensure!(
        manifest::hash(&mut input)? == release.archive_sha256,
        "Update checksum mismatch."
    );
    input.rewind()?;
    let mut archive = ZipArchive::new(input)?;
    ensure!(
        (1..=2048).contains(&archive.len()),
        "Invalid update contents."
    );
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut f = archive.by_index(i)?;
        let path = f.enclosed_name().context("Invalid update path.")?;
        ensure!(
            f.is_file()
                && !f.is_symlink()
                && path.starts_with("Helix.app/Contents")
                && path
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                && path.components().count() <= 32,
            "Unexpected file in update."
        );
        // Keep the signed ZIP layout compatible with earlier versions.
        let dest = dir
            .join(STAGED_BUNDLE)
            .join(path.strip_prefix("Helix.app")?);
        fs::create_dir_all(dest.parent().context("Invalid destination.")?)?;
        let mut output = File::create_new(dest)?;
        let size = f.size();
        total = total.checked_add(size).context("Invalid expansion size.")?;
        ensure!(total <= LIMIT, "The update is too large.");
        let copied = std::io::copy(&mut (&mut f).take(size + 1), &mut output)?;
        ensure!(copied == size, "Unexpected entry size.");
        output.set_permissions(fs::Permissions::from_mode(
            if f.unix_mode().unwrap_or(0) & 0o111 != 0 {
                0o755
            } else {
                0o644
            },
        ))?;
    }
    Ok(dir.join(STAGED_BUNDLE))
}

pub fn stage(private: &Path, app: &Path, feed: &Path) -> Result<()> {
    ensure!(
        app.symlink_metadata()?.is_dir(),
        "The application must be a directory."
    );
    let app = app.canonicalize()?;
    let info = Info::load(&app)?;
    architecture(&app, true)?;
    signed_by(&app, &info)?;
    fs::create_dir_all(feed)?;
    ensure!(
        fs::symlink_metadata(feed)?.is_dir(),
        "Select a real update directory."
    );
    let feed = feed.canonicalize()?;
    let latest = if info.feed.as_ref().is_some_and(|url| *url == github_feed()) {
        feed.join(github_manifest())
    } else {
        feed.join("latest.json")
    };
    let lease = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(feed.join(".stage.lock"))?;
    let meta = lease.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1 && meta.uid() == helix_process::effective_uid(),
        "Expected a user-owned update lock with no links."
    );
    lease
        .try_lock()
        .context("Another build is already staging an update.")?;
    if latest.try_exists()? {
        let old = Manifest::verify(&manifest::read(&latest, MANIFEST_LIMIT)?, &info)?;
        ensure!(
            old.release.build < info.build,
            "An identical or newer build is already staged."
        );
    }
    let mut packed = tempfile::NamedTempFile::new_in(&feed)?;
    zip_app(&app, packed.as_file_mut())?;
    packed.as_file().sync_all()?;
    packed.as_file_mut().rewind()?;
    let release = Release {
        schema: 1,
        id: info.id.clone(),
        arch: std::env::consts::ARCH.to_owned(),
        build: info.build,
        version: info.version.clone(),
        minimum: info.minimum.clone(),
        file: manifest::filename(info.build),
        size: packed.as_file().metadata()?.len(),
        archive_sha256: manifest::hash(packed.as_file_mut())?,
        bundle_sha256: digest(&app)?,
    };
    ensure!(release.size <= LIMIT, "This update is too large.");
    let signed = Manifest::sign(private, &info, release)?;
    let data = serde_json::to_vec_pretty(&signed)?;
    packed
        .persist_noclobber(feed.join(&signed.release.file))
        .map_err(|e| e.error)?;
    manifest::bounded_write(&latest, &data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prepared_tree_is_checked_again_even_after_a_valid_download() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let private = root.join("signing");
        let live = Info::sample(manifest::public_key(&private)?, 1);
        let update = Info::sample(live.public_key.clone(), 2);
        let candidate = root.join("Candidate");
        fs::create_dir_all(candidate.join("Contents"))?;
        plist::to_file_xml(candidate.join("Contents/Info.plist"), &update)?;
        fs::write(candidate.join("Contents/example"), b"before")?;

        let mut packed = tempfile::tempfile()?;
        zip_app(&candidate, &mut packed)?;
        packed.rewind()?;
        let mut bytes = Vec::new();
        packed.read_to_end(&mut bytes)?;
        let mut release = Release::sample(&update, update.build, &bytes)?;
        release.bundle_sha256 = digest(&candidate)?;
        let signed = Manifest::sign(&private, &update, release)?;
        let verified = Manifest::verify(&serde_json::to_vec(&signed)?, &live)?;
        let next = unpack(packed, &root.join("stage"), &verified.release)?;
        assert_eq!(digest(&next)?, verified.release.bundle_sha256);

        fs::write(next.join("Contents/example"), b"edited")?;
        let err = verify(&root.join("Helix.app"), &live, &next, &verified.release).unwrap_err();
        assert_eq!(err.to_string(), "Update contents changed after signing.");
        Ok(())
    }

    #[test]
    fn personal_updates_keep_their_signing_type_and_team() {
        let mut info = Info::sample(String::new(), 1);
        info.fixture = false;
        info.id = "org.helix.desktop".into();
        info.user_feed = Some(USER_FEED.into());
        let signer = |authority: &str, team: &str| {
            let details = format!(
                "Identifier={}\nAuthority={authority}: Test\nTeamIdentifier={team}\n",
                info.id
            );
            signing_requirement(&info, &details).unwrap().0
        };
        let personal = signer("Apple Development", "A123456789");
        assert_eq!(personal, "development:A123456789");
        assert_ne!(personal, signer("Developer ID Application", "A123456789"));
        assert_ne!(personal, signer("Apple Development", "B123456789"));
    }

    #[test]
    fn development_signatures_cannot_authorize_remote_updates() {
        let mut info = Info::sample(String::new(), 1);
        info.fixture = false;
        info.id = "org.helix.desktop".into();
        info.feed = Some("https://example.org/latest.json".into());
        let details = "Identifier=org.helix.desktop\nAuthority=Apple Development: Test\nTeamIdentifier=A123456789\n";
        assert!(signing_requirement(&info, details).is_err());
    }
}
