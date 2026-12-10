//! Release files in `dist/` (docs/adr/0009-installer.md, docs/adr/0010-updates.md):
//!
//! - `litebrisk-battery-<version>-setup.exe`: the setup with setup.manifest swapped in and
//!   the release appended;
//! - `litebrisk-battery-<version>-windows-x64.zip`: the same files, for running without
//!   installing;
//! - `litebrisk-battery-<version>-setup.exe.sig`, with `--key`: what the app checks before
//!   it runs a downloaded update;
//! - `SHA256SUMS`.
//!
//! Signing with a code-signing certificate, once there is one, comes after this step and
//! before the `.sig` is made; the setup finds its payload in front of the signature.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{APP, Failure, root};

const SETUP_PACKAGE: &str = "setup";
const SETUP_BIN: &str = "litebrisk-battery-setup.exe";
const FILES: [&str; 4] = [
    "litebrisk-battery.exe",
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "THIRD-PARTY-NOTICES.txt",
];

pub(crate) fn run(args: &[String]) -> Result<(), Failure> {
    let mut no_build = false;
    let mut key = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--no-build" => no_build = true,
            "--key" => {
                key = Some(PathBuf::from(rest.next().ok_or_else(|| {
                    Failure::Usage("--key needs the private key file".into())
                })?));
            }
            other => return Err(Failure::Usage(format!("dist: unknown argument `{other}`"))),
        }
    }
    let root = root();
    let version = version(&root)?;
    if !no_build {
        cargo(&[
            "build",
            "--release",
            "--locked",
            "--package",
            APP,
            "--package",
            SETUP_PACKAGE,
        ])?;
    }
    let release = root.join("target").join("release");
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).map_err(|e| broken("dist", &e))?;

    let sources: Vec<(&str, PathBuf)> = FILES
        .iter()
        .map(|name| {
            let path = if name.ends_with(".exe") {
                release.join(name)
            } else {
                root.join(name)
            };
            (*name, path)
        })
        .collect();
    for (_, path) in &sources {
        if !path.is_file() {
            return Err(Failure::Broken(format!("{} is missing", path.display())));
        }
    }

    let setup = dist.join(format!("litebrisk-battery-{version}-setup.exe"));
    std::fs::copy(release.join(SETUP_BIN), &setup).map_err(|e| broken(SETUP_BIN, &e))?;
    let manifest = std::fs::read_to_string(root.join("crates/setup/setup.manifest"))
        .map_err(|e| broken("setup.manifest", &e))?;
    platform::install::set_manifest(&setup, &manifest).map_err(|e| broken("the manifest", &e))?;
    let files: Vec<(&str, &Path)> = sources.iter().map(|(n, p)| (*n, p.as_path())).collect();
    install::payload::append(&setup, &files).map_err(|e| broken("the payload", &e))?;
    if install::payload::find(&setup).ok().flatten().is_none() {
        return Err(Failure::Broken(
            "the setup does not read its own payload".into(),
        ));
    }

    let zip = dist.join(format!("litebrisk-battery-{version}-windows-x64.zip"));
    let _ = std::fs::remove_file(&zip);
    zip_files(&zip, &sources)?;

    let mut outputs = vec![setup.clone(), zip];
    if let Some(key) = key {
        outputs.push(sign(&setup, &key, &version)?);
    }
    let mut sums = String::new();
    for path in &outputs {
        let data = std::fs::read(path).map_err(|e| broken("an output", &e))?;
        let hash = platform::crypto::sha256(&data).map_err(|e| broken("hashing", &e))?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        sums.push_str(&format!("{}  {name}\n", update::hex(&hash)));
        println!("{} ({:.1} MB)", path.display(), data.len() as f64 / 1e6);
    }
    std::fs::write(dist.join("SHA256SUMS"), sums).map_err(|e| broken("SHA256SUMS", &e))?;
    Ok(())
}

fn broken(what: &str, e: &dyn std::fmt::Display) -> Failure {
    Failure::Broken(format!("{what}: {e}"))
}

fn version(root: &Path) -> Result<String, Failure> {
    let toml =
        std::fs::read_to_string(root.join("Cargo.toml")).map_err(|e| broken("Cargo.toml", &e))?;
    toml.lines()
        .find_map(|l| l.strip_prefix("version = \""))
        .and_then(|v| v.strip_suffix('"'))
        .map(str::to_owned)
        .ok_or_else(|| Failure::Broken("no version in Cargo.toml".into()))
}

fn cargo(args: &[&str]) -> Result<(), Failure> {
    let status = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(args)
        .status()
        .map_err(|e| broken("cargo", &e))?;
    if status.success() {
        Ok(())
    } else {
        Err(Failure::Broken(format!("cargo {} failed", args.join(" "))))
    }
}

/// A zip made with Windows' own `tar.exe`, from a folder with just the release files.
fn zip_files(zip: &Path, sources: &[(&str, PathBuf)]) -> Result<(), Failure> {
    let stage = zip.with_extension("stage");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(|e| broken("the zip folder", &e))?;
    for (name, path) in sources {
        std::fs::copy(path, stage.join(name)).map_err(|e| broken(name, &e))?;
    }
    let tar = std::env::var_os("SystemRoot")
        .map(|r| PathBuf::from(r).join("System32").join("tar.exe"))
        .ok_or_else(|| Failure::Broken("SystemRoot is not set".into()))?;
    let status = Command::new(tar)
        .arg("-a")
        .arg("-c")
        .arg("-f")
        .arg(zip)
        .arg("-C")
        .arg(&stage)
        .args(sources.iter().map(|(n, _)| *n))
        .status()
        .map_err(|e| broken("tar.exe", &e));
    let _ = std::fs::remove_dir_all(&stage);
    if status?.success() {
        Ok(())
    } else {
        Err(Failure::Broken("tar.exe could not make the zip".into()))
    }
}

fn read_key(path: &Path) -> Result<[u8; platform::crypto::PRIVATE_KEY_LEN], Failure> {
    let text = std::fs::read_to_string(path).map_err(|e| broken("the key file", &e))?;
    update::unhex(text.trim()).ok_or_else(|| Failure::Broken("the key file is not a key".into()))
}

/// Writes `<setup>.sig` for the setup, signed with the private key in `key`.
fn sign(setup: &Path, key: &Path, version: &str) -> Result<PathBuf, Failure> {
    let private = read_key(key)?;
    let version = update::Version::parse(version)
        .ok_or_else(|| Failure::Broken(format!("{version} is not a release version")))?;
    let file = setup
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Failure::Broken("the setup has no name".into()))?
        .to_owned();
    let data = std::fs::read(setup).map_err(|e| broken("the setup", &e))?;
    let sha256 = platform::crypto::sha256(&data).map_err(|e| broken("hashing", &e))?;
    let digest =
        update::signed_digest(version, &file, &sha256).map_err(|e| broken("hashing", &e))?;
    let signature = platform::crypto::sign(&private, &digest).map_err(|e| broken("signing", &e))?;
    let signed = update::Signed {
        version,
        file,
        sha256,
        signature,
    };
    if !signed.verify(&platform::crypto::public_of(&private)) {
        return Err(Failure::Broken("the signature does not verify".into()));
    }
    let out = PathBuf::from(format!("{}.sig", setup.display()));
    std::fs::write(&out, signed.to_json()).map_err(|e| broken("the .sig file", &e))?;
    Ok(out)
}

/// `cargo xtask update-key <file>`: makes the update key pair once. The private key goes
/// to `<file>`, which must be outside the repository and must not exist yet; the public
/// key is printed for crates/update/src/lib.rs.
pub(crate) fn update_key(args: &[String]) -> Result<(), Failure> {
    let [path] = args else {
        return Err(Failure::Usage(
            "update-key takes the file for the private key".into(),
        ));
    };
    let path = PathBuf::from(path);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| Failure::Usage("give the key file as an absolute path".into()))?;
    let parent = std::fs::canonicalize(parent).map_err(|e| broken("the key's folder", &e))?;
    let repo = std::fs::canonicalize(root()).map_err(|e| broken("the repository", &e))?;
    if parent.starts_with(&repo) {
        return Err(Failure::Usage(
            "the private key must not be inside the repository".into(),
        ));
    }
    let private = platform::crypto::generate().map_err(|e| broken("making the key", &e))?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| broken("the key file", &e))?;
    std::io::Write::write_all(&mut file, update::hex(&private).as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|e| broken("the key file", &e))?;
    println!(
        "Private key written to {}. Keep it off the repository and back it up.\nPublic key for crates/update/src/lib.rs:\n{}",
        path.display(),
        update::hex(&platform::crypto::public_of(&private))
    );
    Ok(())
}
