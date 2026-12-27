//! A signed description binds each archive to its channel, platform and exact bytes.
use crate::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use zeroize::Zeroizing;

pub(crate) const LIMIT: u64 = 320 * 1024 * 1024;
pub(crate) const MANIFEST_LIMIT: u64 = 16384;

pub(crate) fn file(path: &Path, max: u64) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = f.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= max,
        "Unexpected file type or size."
    );
    Ok(f)
}

pub(crate) fn read(path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file(path, max)?.take(max + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "File grew during verification.");
    Ok(bytes)
}

pub(crate) fn bounded_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing parent directory.")?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn private(dir: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir() && meta.mode() & 0o077 == 0 && meta.uid() == helix_process::effective_uid(),
        "The Helix signing or update folder must belong to this user with mode 0700."
    );
    Ok(())
}

fn key(dir: &Path, init: bool) -> Result<SigningKey> {
    if init {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    private(dir)?;
    let canonical = dir.canonicalize()?;
    let dir = canonical.as_path();
    let path = dir.join("channel.key");
    if init && !path.try_exists()? {
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(seed.as_mut())
            .map_err(|_| anyhow::anyhow!("Cannot initialize the local update key."))?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(seed.as_ref())?;
        tmp.as_file().sync_all()?;
        if let Err(e) = tmp.persist_noclobber(&path)
            && e.error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.error.into());
        }
    }
    let mut credentials =
        file(&path, 32).context("The local update signing key is unavailable.")?;
    let meta = credentials.metadata()?;
    ensure!(
        meta.len() == 32
            && meta.mode() & 0o077 == 0
            && meta.nlink() == 1
            && meta.uid() == helix_process::effective_uid(),
        "The update key must be a user-owned private file with mode 0600."
    );
    let mut bytes = Zeroizing::new([0u8; 32]);
    credentials.read_exact(bytes.as_mut())?;
    Ok(SigningKey::from_bytes(&bytes))
}

pub fn public_key(dir: &Path) -> Result<String> {
    Ok(STANDARD.encode(key(dir, true)?.verifying_key().as_bytes()))
}

pub(crate) fn require_key(dir: &Path, encoded: &str) -> Result<()> {
    ensure!(
        key(dir, false)?.verifying_key() == parse_key(encoded)?,
        "The app and checkout belong to different update channels."
    );
    Ok(())
}

pub(crate) fn parse_key(encoded: &str) -> Result<VerifyingKey> {
    let bytes: [u8; 32] = STANDARD
        .decode(encoded)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Invalid public update key."))?;
    Ok(VerifyingKey::from_bytes(&bytes)?)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Release {
    pub schema: u8,
    pub id: String,
    pub arch: String,
    pub build: u64,
    pub version: String,
    pub minimum: String,
    pub file: String,
    pub size: u64,
    pub archive_sha256: String,
    pub bundle_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub release: Release,
    signature: String,
}

impl Manifest {
    pub fn sign(dir: &Path, info: &bundle::Info, release: Release) -> Result<Self> {
        let signing = key(dir, false)?;
        ensure!(
            signing.verifying_key() == parse_key(&info.public_key)?,
            "The app belongs to a different update channel."
        );
        let signature: Signature = signing.sign(&serde_json::to_vec(&release)?);
        Ok(Self {
            release,
            signature: STANDARD.encode(signature.to_bytes()),
        })
    }
    pub fn verify(data: &[u8], info: &bundle::Info) -> Result<Self> {
        let manifest: Self = serde_json::from_slice(data).context("Invalid update manifest.")?;
        let r = &manifest.release;
        let signature = Signature::from_slice(&STANDARD.decode(&manifest.signature)?)?;
        parse_key(&info.public_key)?
            .verify_strict(&serde_json::to_vec(r)?, &signature)
            .context("This update failed signature verification.")?;
        ensure!(
            r.schema == 1 && r.id == info.id && r.arch == std::env::consts::ARCH,
            "Update is for another application or architecture."
        );
        ensure!(
            r.file == filename(r.build)
                && (1..=LIMIT).contains(&r.size)
                && r.archive_sha256.len() == 64
                && r.bundle_sha256.len() == 64,
            "Invalid update file metadata."
        );
        Ok(manifest)
    }
}

pub(crate) fn filename(build: u64) -> String {
    format!("Helix-{build}-{}.zip", std::env::consts::ARCH)
}

pub(crate) fn hash(reader: impl Read) -> Result<String> {
    let mut context = Sha256::new();
    hash_input(&mut context, reader)?;
    Ok(finish(context))
}

pub(crate) fn hash_input(ctx: &mut Sha256, reader: impl Read) -> Result<()> {
    let mut chunk = [0u8; 64 * 1024];
    let mut input = reader.take(LIMIT + 1);
    loop {
        let n = input.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        ctx.update(&chunk[..n]);
    }
    ensure!(input.limit() > 0, "File grew beyond the update size limit.");
    Ok(())
}

pub(crate) fn finish(ctx: Sha256) -> String {
    format!("{:x}", ctx.finalize())
}

#[test]
#[ignore]
fn fuzz_update_manifests() {
    // Deterministic test channel, independent of any signing directory.
    let key = SigningKey::from_bytes(&[42; 32]);
    let info = bundle::Info::sample(STANDARD.encode(key.verifying_key().as_bytes()), 1);
    crate::fuzz::run(|seed, rng| {
        let release = Release {
            schema: 1,
            id: info.id.clone(),
            arch: std::env::consts::ARCH.into(),
            build: seed,
            version: "1".into(),
            minimum: "14.4".into(),
            file: filename(seed),
            size: 1 + rng.below(LIMIT as usize) as u64,
            archive_sha256: "0".repeat(64),
            bundle_sha256: "1".repeat(64),
        };
        let signed = Manifest {
            signature: STANDARD.encode(key.sign(&serde_json::to_vec(&release).unwrap()).to_bytes()),
            release,
        };
        let bytes = serde_json::to_vec(&signed).unwrap();
        assert_eq!(
            Manifest::verify(&bytes, &info).unwrap().release,
            signed.release
        );
        if let Ok(parsed) = Manifest::verify(&rng.mutate(&bytes), &info) {
            assert_eq!(parsed.release, signed.release, "seed {seed}");
        }
    });
}

#[cfg(test)]
impl Release {
    pub fn sample(info: &bundle::Info, build: u64, archive: &[u8]) -> Result<Self> {
        Ok(Self {
            schema: 1,
            id: info.id.clone(),
            arch: std::env::consts::ARCH.into(),
            build,
            version: info.version.clone(),
            minimum: info.minimum.clone(),
            file: filename(build),
            size: archive.len() as u64,
            archive_sha256: hash(archive)?,
            bundle_sha256: "1".repeat(64),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_modified_or_foreign_release_never_verifies() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let private = tmp.path().join("signing");
        let mut info = bundle::Info::sample(public_key(&private)?, 1);
        let release = Release::sample(&info, 2, b"archive")?;
        let signed = Manifest::sign(&private, &info, release)?;
        let bytes = serde_json::to_vec_pretty(&signed)?;
        assert_eq!(Manifest::verify(&bytes, &info)?.release, signed.release);
        for (field, replacement) in [
            ("build", json!(3)),
            ("version", json!("3")),
            ("minimum", json!("15.0")),
            ("file", json!(filename(3))),
            ("size", json!(8)),
            ("archive_sha256", json!("0".repeat(64))),
            ("bundle_sha256", json!("0".repeat(64))),
        ] {
            let mut changed = serde_json::to_value(&signed)?;
            changed["release"][field] = replacement;
            let err = Manifest::verify(&serde_json::to_vec(&changed)?, &info).unwrap_err();
            assert!(
                err.to_string().contains("signature verification"),
                "{field}"
            );
        }
        let mut changed = signed.clone();
        changed.signature = STANDARD.encode([0; 64]);
        assert!(Manifest::verify(&serde_json::to_vec(&changed)?, &info).is_err());
        info.public_key = public_key(&tmp.path().join("other"))?;
        assert!(Manifest::verify(&bytes, &info).is_err());
        assert!(Manifest::sign(&private, &info, signed.release).is_err());
        Ok(())
    }

    #[test]
    fn a_valid_signature_is_not_enough_for_a_mismatched_target_or_archive() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let private = tmp.path().join("signing");
        let info = bundle::Info::sample(public_key(&private)?, 1);
        let release = Release::sample(&info, 2, b"archive")?;
        for (field, replacement) in [
            ("schema", json!(2)),
            ("id", json!("org.helix.desktop")),
            ("arch", json!("other")),
            ("file", json!(filename(3))),
            ("size", json!(0)),
            ("size", json!(LIMIT + 1)),
        ] {
            let mut changed = serde_json::to_value(&release)?;
            changed[field] = replacement;
            let signed = Manifest::sign(&private, &info, serde_json::from_value(changed)?)?;
            assert!(
                Manifest::verify(&serde_json::to_vec(&signed)?, &info).is_err(),
                "{field}"
            );
        }
        Ok(())
    }
}
