//! Finding a newer release on GitHub, downloading its setup and checking it before anything
//! runs it (docs/adr/0010-updates.md). Nothing here starts on its own: the app calls
//! [`check`] when the user has turned checking on, and [`download`] when they click.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use platform::crypto;
use platform::http::{self, HttpError, Limits};
use serde_json::Value;

/// The project's update key: the public half of the key `cargo xtask update-key` made.
/// Until it is set, every download is refused as unverified.
const PUBLIC_KEY: Option<&str> = None;

const LATEST: &str = "https://api.github.com/repos/thirisnospoon/litebrisk-battery/releases/latest";
const DOWNLOADS: &str = "https://github.com/thirisnospoon/litebrisk-battery/releases/download/";
const PAGES: &str = "https://github.com/thirisnospoon/litebrisk-battery/releases/";
const MAX_FEED: u64 = 1024 * 1024;
const MAX_SIGNATURE: u64 = 4 * 1024;
const MAX_SETUP: u64 = 64 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
const PART: &str = "part";

/// A release version: major, minor, patch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// `1.2.3` or `v1.2.3`; anything else (a pre-release included) is not a version here.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.');
        let mut next = || -> Option<u32> {
            let part = parts.next()?;
            (!part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse().ok())
                .flatten()
        };
        let version = Self(next()?, next()?, next()?);
        parts.next().is_none().then_some(version)
    }

    /// The version of this build.
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self(0, 0, 0))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// A file attached to a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// A newer release and what it takes to install it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// The release notes on GitHub.
    pub page: String,
    pub setup: Asset,
    pub signature: Asset,
}

/// Why checking or downloading failed.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("Cannot reach GitHub: {0}.")]
    Network(#[from] HttpError),
    #[error("GitHub's answer was not what the app expects.")]
    Feed,
    #[error("The download could not be verified, so it was deleted.")]
    Unverified,
    #[error("Cannot save the download: {0}.")]
    Disk(io::Error),
}

fn setup_name(version: Version) -> String {
    format!("litebrisk-battery-{version}-setup.exe")
}

fn fetch(
    url: &str,
    accept: &str,
    max_bytes: u64,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, UpdateError> {
    let mut body = Vec::new();
    http::get(
        url,
        accept,
        Limits {
            max_bytes,
            timeout: TIMEOUT,
        },
        cancel,
        |piece, _| {
            body.extend_from_slice(piece);
            Ok(())
        },
    )?;
    Ok(body)
}

/// The release described by GitHub's `releases/latest` answer, when it is newer than
/// `current` and carries a setup and its signature.
pub fn parse_release(json: &[u8], current: Version) -> Result<Option<Release>, UpdateError> {
    let value: Value = serde_json::from_slice(json).map_err(|_| UpdateError::Feed)?;
    let tag = value
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or(UpdateError::Feed)?;
    let Some(version) = Version::parse(tag) else {
        return Ok(None);
    };
    if version <= current || value.get("draft").and_then(Value::as_bool) == Some(true) {
        return Ok(None);
    }
    let page = value
        .get("html_url")
        .and_then(Value::as_str)
        .filter(|u| u.starts_with(PAGES) && http::split_url(u).is_some())
        .ok_or(UpdateError::Feed)?
        .to_owned();
    let assets = value
        .get("assets")
        .and_then(Value::as_array)
        .ok_or(UpdateError::Feed)?;
    let find = |name: &str| -> Option<Asset> {
        assets.iter().take(64).find_map(|a| {
            (a.get("name")?.as_str()? == name).then_some(())?;
            let url = a.get("browser_download_url")?.as_str()?;
            let expected = format!("{DOWNLOADS}{tag}/{name}");
            (url == expected).then(|| Asset {
                name: name.to_owned(),
                url: url.to_owned(),
                size: a.get("size").and_then(Value::as_u64).unwrap_or(0),
            })
        })
    };
    let setup_file = setup_name(version);
    let (Some(setup), Some(signature)) = (find(&setup_file), find(&format!("{setup_file}.sig")))
    else {
        return Ok(None);
    };
    if setup.size > MAX_SETUP {
        return Ok(None);
    }
    Ok(Some(Release {
        version,
        page,
        setup,
        signature,
    }))
}

/// Asks GitHub for the latest release; `Some` when it is newer than this build.
pub fn check(cancel: &AtomicBool) -> Result<Option<Release>, UpdateError> {
    let json = fetch(LATEST, "application/vnd.github+json", MAX_FEED, cancel)?;
    parse_release(&json, Version::current())
}

/// What the `.sig` file next to a setup says.
#[derive(Debug, PartialEq, Eq)]
pub struct Signed {
    pub version: Version,
    pub file: String,
    pub sha256: [u8; 32],
    pub signature: [u8; crypto::SIGNATURE_LEN],
}

/// The hash the signature covers: the version, the file name and the file's hash, so a
/// signature cannot be moved to another file or version.
pub fn signed_digest(version: Version, file: &str, sha256: &[u8; 32]) -> io::Result<[u8; 32]> {
    crypto::sha256(
        format!(
            "litebrisk-battery update\n{version}\n{file}\n{}\n",
            hex(sha256)
        )
        .as_bytes(),
    )
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = [0u8; N];
    for (i, [high, low]) in text.as_chunks::<2>().0.iter().enumerate() {
        out[i] = digit(*high)? << 4 | digit(*low)?;
    }
    Some(out)
}

impl Signed {
    pub fn parse(json: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(json).ok()?;
        let field = |name: &str| value.get(name).and_then(Value::as_str);
        Some(Self {
            version: Version::parse(field("version")?)?,
            file: field("file")?.to_owned(),
            sha256: unhex(field("sha256")?)?,
            signature: unhex(field("signature")?)?,
        })
    }

    pub fn to_json(&self) -> String {
        serde_json::json!({
            "version": self.version.to_string(),
            "file": self.file,
            "sha256": hex(&self.sha256),
            "signature": hex(&self.signature),
        })
        .to_string()
    }

    /// Whether `key` signed this.
    pub fn verify(&self, key: &[u8; crypto::PUBLIC_KEY_LEN]) -> bool {
        signed_digest(self.version, &self.file, &self.sha256)
            .and_then(|digest| crypto::verify(key, &digest, &self.signature))
            .unwrap_or(false)
    }
}

fn public_key() -> Option<[u8; crypto::PUBLIC_KEY_LEN]> {
    PUBLIC_KEY.and_then(unhex)
}

/// Downloads the release's setup into `dir`, checks its signature and returns its path.
/// `progress` gets the bytes received and the size. Whatever fails, nothing unchecked is
/// left behind.
pub fn download(
    release: &Release,
    dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<PathBuf, UpdateError> {
    download_with(release, dir, progress, public_key(), &|url, max, sink| {
        http::get(
            url,
            "application/octet-stream",
            Limits {
                max_bytes: max,
                timeout: TIMEOUT,
            },
            cancel,
            sink,
        )
    })
}

/// Takes the body of a response piece by piece, with the announced length.
type Sink<'a> = dyn FnMut(&[u8], Option<u64>) -> io::Result<()> + 'a;
type Getter<'a> = dyn Fn(&str, u64, &mut Sink<'_>) -> Result<(), HttpError> + 'a;

fn download_with(
    release: &Release,
    dir: &Path,
    progress: &mut dyn FnMut(u64, u64),
    key: Option<[u8; crypto::PUBLIC_KEY_LEN]>,
    get: &Getter<'_>,
) -> Result<PathBuf, UpdateError> {
    let mut sig = Vec::new();
    get(&release.signature.url, MAX_SIGNATURE, &mut |piece, _| {
        sig.extend_from_slice(piece);
        Ok(())
    })?;
    let signed = Signed::parse(&sig).ok_or(UpdateError::Unverified)?;
    let key = key.ok_or(UpdateError::Unverified)?;
    if signed.version != release.version
        || signed.file != release.setup.name
        || !signed.verify(&key)
    {
        return Err(UpdateError::Unverified);
    }

    fs::create_dir_all(dir).map_err(UpdateError::Disk)?;
    let target = dir.join(&release.setup.name);
    let part = dir.join(format!("{}.{PART}", release.setup.name));
    let result = (|| {
        let mut file = File::create(&part).map_err(UpdateError::Disk)?;
        let mut hash = crypto::Sha256::new().map_err(UpdateError::Disk)?;
        let mut received = 0u64;
        get(&release.setup.url, MAX_SETUP, &mut |piece, total| {
            file.write_all(piece)?;
            hash.update(piece)?;
            received += piece.len() as u64;
            progress(received, total.unwrap_or(release.setup.size).max(received));
            Ok(())
        })?;
        file.sync_all().map_err(UpdateError::Disk)?;
        drop(file);
        if hash.finish().map_err(UpdateError::Disk)? != signed.sha256 {
            return Err(UpdateError::Unverified);
        }
        let _ = fs::remove_file(&target);
        fs::write(sig_path(&target), signed.to_json()).map_err(UpdateError::Disk)?;
        fs::rename(&part, &target).map_err(UpdateError::Disk)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(sig_path(&target));
        return Err(e);
    }
    Ok(target)
}

fn sig_path(setup: &Path) -> PathBuf {
    let mut name = setup.as_os_str().to_owned();
    name.push(".sig");
    PathBuf::from(name)
}

/// Checks a downloaded setup again, right before it runs: its signature file, its hash
/// and its version, which must be newer than this build.
pub fn verify_file(setup: &Path) -> Result<Version, UpdateError> {
    verify_file_with(setup, public_key(), Version::current())
}

fn verify_file_with(
    setup: &Path,
    key: Option<[u8; crypto::PUBLIC_KEY_LEN]>,
    current: Version,
) -> Result<Version, UpdateError> {
    let key = key.ok_or(UpdateError::Unverified)?;
    let sig = fs::read(sig_path(setup)).map_err(|_| UpdateError::Unverified)?;
    let signed = Signed::parse(&sig).ok_or(UpdateError::Unverified)?;
    let name = setup
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if name != setup_name(signed.version) || signed.version <= current || !signed.verify(&key) {
        return Err(UpdateError::Unverified);
    }
    let mut file = File::open(setup).map_err(|_| UpdateError::Unverified)?;
    if file.metadata().map_or(true, |m| m.len() > MAX_SETUP) {
        return Err(UpdateError::Unverified);
    }
    let mut hash = crypto::Sha256::new().map_err(UpdateError::Disk)?;
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = io::Read::read(&mut file, &mut buffer).map_err(UpdateError::Disk)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]).map_err(UpdateError::Disk)?;
    }
    if hash.finish().map_err(UpdateError::Disk)? != signed.sha256 {
        return Err(UpdateError::Unverified);
    }
    Ok(signed.version)
}

/// The newest setup downloaded into `dir` whose name says it is newer than this build:
/// "Install" is offered again after the app restarts. [`verify_file`] checks it before it
/// runs.
pub fn ready(dir: &Path) -> Option<(Version, PathBuf)> {
    let entries = fs::read_dir(dir).ok()?;
    entries
        .take(64)
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let version = name
                .strip_prefix("litebrisk-battery-")?
                .strip_suffix("-setup.exe")?;
            let version = Version::parse(version)?;
            (version > Version::current()).then(|| (version, e.path()))
        })
        .max_by_key(|(v, _)| *v)
}

/// Deletes downloads that are not newer than this build, and unfinished ones.
pub fn clean(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let keep = ready(dir).map(|(_, path)| path);
    let keep_sig = keep.as_deref().map(sig_path);
    for entry in entries.take(256).filter_map(Result::ok) {
        let path = entry.path();
        if path.is_file() && Some(&path) != keep.as_ref() && Some(&path) != keep_sig.as_ref() {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests;
