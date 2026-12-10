use std::cell::RefCell;

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("litebrisk-update-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn feed(tag: &str, assets: &[&str]) -> Vec<u8> {
    let assets: Vec<Value> = assets
        .iter()
        .map(|name| {
            serde_json::json!({
                "name": name,
                "size": 11,
                "browser_download_url": format!("{DOWNLOADS}{tag}/{name}"),
            })
        })
        .collect();
    serde_json::json!({
        "tag_name": tag,
        "html_url": format!("{PAGES}tag/{tag}"),
        "draft": false,
        "assets": assets,
    })
    .to_string()
    .into_bytes()
}

#[test]
fn versions_parse_and_order() {
    assert_eq!(Version::parse("v1.2.3"), Some(Version(1, 2, 3)));
    assert_eq!(Version::parse("0.10.0"), Some(Version(0, 10, 0)));
    for bad in [
        "1.2",
        "1.2.3.4",
        "1.2.3-beta",
        "",
        "v",
        "1..3",
        "+1.2.3",
        "99999999999.0.0",
    ] {
        assert_eq!(Version::parse(bad), None, "{bad}");
    }
    assert!(Version(0, 10, 0) > Version(0, 9, 9));
    assert!(Version(1, 0, 0) > Version(0, 99, 99));
}

#[test]
fn a_newer_release_with_both_files_is_offered() {
    let json = feed(
        "v0.2.0",
        &[
            "litebrisk-battery-0.2.0-setup.exe",
            "litebrisk-battery-0.2.0-setup.exe.sig",
        ],
    );
    let release = parse_release(&json, Version(0, 1, 0)).unwrap().unwrap();
    assert_eq!(release.version, Version(0, 2, 0));
    assert_eq!(release.setup.name, "litebrisk-battery-0.2.0-setup.exe");
    assert!(release.signature.url.ends_with(".sig"));
    assert_eq!(parse_release(&json, Version(0, 2, 0)).unwrap(), None);
    assert_eq!(parse_release(&json, Version(0, 3, 0)).unwrap(), None);
}

#[test]
fn a_release_without_a_signature_or_from_elsewhere_is_not_offered() {
    let json = feed("v0.2.0", &["litebrisk-battery-0.2.0-setup.exe"]);
    assert_eq!(parse_release(&json, Version(0, 1, 0)).unwrap(), None);

    let mut value: Value = serde_json::from_slice(&feed(
        "v0.2.0",
        &[
            "litebrisk-battery-0.2.0-setup.exe",
            "litebrisk-battery-0.2.0-setup.exe.sig",
        ],
    ))
    .unwrap();
    value["assets"][0]["browser_download_url"] =
        "https://evil.example/litebrisk-battery-0.2.0-setup.exe".into();
    let json = value.to_string().into_bytes();
    assert_eq!(parse_release(&json, Version(0, 1, 0)).unwrap(), None);

    value["html_url"] = "https://evil.example/".into();
    assert!(parse_release(&value.to_string().into_bytes(), Version(0, 1, 0)).is_err());
    assert!(parse_release(b"not json", Version(0, 1, 0)).is_err());
    assert!(parse_release(b"{}", Version(0, 1, 0)).is_err());
}

#[test]
fn hex_round_trips() {
    let bytes = [0u8, 1, 0xab, 0xff];
    assert_eq!(hex(&bytes), "0001abff");
    assert_eq!(unhex::<4>("0001ABff"), Some(bytes));
    assert_eq!(unhex::<4>("0001abf"), None);
    assert_eq!(unhex::<4>("0001abfg"), None);
}

struct Fake {
    setup: Vec<u8>,
    sig: String,
    asked: RefCell<Vec<String>>,
}

impl Fake {
    fn get(&self, url: &str, max: u64, sink: &mut Sink<'_>) -> Result<(), HttpError> {
        self.asked.borrow_mut().push(url.to_owned());
        let body = if url.ends_with(".sig") {
            self.sig.as_bytes()
        } else {
            &self.setup[..]
        };
        if body.len() as u64 > max {
            return Err(HttpError::TooLarge);
        }
        for piece in body.chunks(4) {
            sink(piece, Some(body.len() as u64))?;
        }
        Ok(())
    }
}

fn signed_release(
    setup: &[u8],
    key: &[u8; crypto::PRIVATE_KEY_LEN],
    version: Version,
) -> (Release, String) {
    let name = setup_name(version);
    let sha256 = crypto::sha256(setup).unwrap();
    let digest = signed_digest(version, &name, &sha256).unwrap();
    let signed = Signed {
        version,
        file: name.clone(),
        sha256,
        signature: crypto::sign(key, &digest).unwrap(),
    };
    let release = Release {
        version,
        page: format!("{PAGES}tag/v{version}"),
        setup: Asset {
            name: name.clone(),
            url: format!("{DOWNLOADS}v{version}/{name}"),
            size: setup.len() as u64,
        },
        signature: Asset {
            name: format!("{name}.sig"),
            url: format!("{DOWNLOADS}v{version}/{name}.sig"),
            size: 0,
        },
    };
    (release, signed.to_json())
}

#[test]
fn a_signed_download_is_kept_and_checks_again() {
    let d = Dir::new("good");
    let key = crypto::generate().unwrap();
    let public = crypto::public_of(&key);
    let setup = b"MZ new setup".to_vec();
    let (release, sig) = signed_release(&setup, &key, Version(9, 0, 0));
    let fake = Fake {
        setup: setup.clone(),
        sig,
        asked: RefCell::default(),
    };
    let mut seen = Vec::new();
    let path = download_with(
        &release,
        &d.0,
        &mut |got, total| seen.push((got, total)),
        Some(public),
        &|u, m, s| fake.get(u, m, s),
    )
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), setup);
    assert_eq!(seen.last(), Some(&(12, 12)));
    assert_eq!(
        verify_file_with(&path, Some(public), Version(0, 1, 0)).unwrap(),
        Version(9, 0, 0)
    );
    assert!(
        verify_file_with(&path, Some(public), Version(9, 0, 0)).is_err(),
        "not newer"
    );
    assert!(
        verify_file_with(&path, None, Version(0, 1, 0)).is_err(),
        "no key"
    );

    fs::write(&path, b"MZ changed!!").unwrap();
    assert!(
        verify_file_with(&path, Some(public), Version(0, 1, 0)).is_err(),
        "a changed file"
    );
}

#[test]
fn a_tampered_or_unsigned_download_leaves_nothing() {
    let key = crypto::generate().unwrap();
    let public = crypto::public_of(&key);
    let setup = b"MZ new setup".to_vec();
    let (release, sig) = signed_release(&setup, &key, Version(9, 0, 0));

    let cases: Vec<(&str, Fake, Option<[u8; 64]>)> = vec![
        (
            "changed bytes",
            Fake {
                setup: b"MZ evil setup".to_vec(),
                sig: sig.clone(),
                asked: RefCell::default(),
            },
            Some(public),
        ),
        (
            "another key",
            Fake {
                setup: setup.clone(),
                sig: sig.clone(),
                asked: RefCell::default(),
            },
            Some(crypto::public_of(&crypto::generate().unwrap())),
        ),
        (
            "no key in the build",
            Fake {
                setup: setup.clone(),
                sig,
                asked: RefCell::default(),
            },
            None,
        ),
        (
            "garbage signature",
            Fake {
                setup: setup.clone(),
                sig: "{}".into(),
                asked: RefCell::default(),
            },
            Some(public),
        ),
    ];
    for (what, fake, key) in cases {
        let d = Dir::new("bad");
        let result = download_with(&release, &d.0, &mut |_, _| {}, key, &|u, m, s| {
            fake.get(u, m, s)
        });
        assert!(matches!(result, Err(UpdateError::Unverified)), "{what}");
        let left: Vec<_> = fs::read_dir(&d.0).unwrap().collect();
        assert!(left.is_empty(), "{what}: {left:?}");
    }

    // A signature for another version does not carry over.
    let (other, other_sig) = signed_release(&setup, &key, Version(8, 0, 0));
    let _ = other;
    let fake = Fake {
        setup,
        sig: other_sig,
        asked: RefCell::default(),
    };
    let d = Dir::new("moved");
    let result = download_with(&release, &d.0, &mut |_, _| {}, Some(public), &|u, m, s| {
        fake.get(u, m, s)
    });
    assert!(matches!(result, Err(UpdateError::Unverified)));
    assert_eq!(
        fake.asked.borrow().len(),
        1,
        "the setup is not fetched after a bad signature"
    );
}

#[test]
fn cleaning_keeps_only_the_newest_ready_setup() {
    let d = Dir::new("clean");
    for name in [
        "litebrisk-battery-0.0.0-setup.exe",
        "litebrisk-battery-7.0.0-setup.exe",
        "litebrisk-battery-7.0.0-setup.exe.sig",
        "litebrisk-battery-8.0.0-setup.exe.part",
        "other.txt",
    ] {
        fs::write(d.0.join(name), "x").unwrap();
    }
    assert_eq!(ready(&d.0).map(|(v, _)| v), Some(Version(7, 0, 0)));
    clean(&d.0);
    let mut left: Vec<String> = fs::read_dir(&d.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            "litebrisk-battery-7.0.0-setup.exe",
            "litebrisk-battery-7.0.0-setup.exe.sig"
        ]
    );
}
