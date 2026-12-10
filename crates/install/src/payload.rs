//! The files the setup carries, at the end of its executable (docs/adr/0009-installer.md):
//!
//! ```text
//! <exe> { <name length: u16 LE> <name> <size: u64 LE> <bytes> }* <payload length: u64 LE> LBBATPAY
//! ```
//!
//! `cargo xtask package-setup` appends it; the uninstaller is the exe without it. A signed
//! exe has its certificate table after everything else, so the trailer is looked for before
//! that table when the PE header names one.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAGIC: &[u8; 8] = b"LBBATPAY";
const TRAILER: u64 = 16;
/// Limits that keep a damaged or hostile setup from writing anything odd.
pub const MAX_FILES: usize = 16;
pub const MAX_TOTAL: u64 = 64 * 1024 * 1024;
const MAX_NAME: usize = 260;

/// One file in the payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// A plain file name, never a path.
    pub name: String,
    /// Where its bytes start in the setup exe.
    pub offset: u64,
    pub size: u64,
}

/// The files a setup carries and where its own program ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payload {
    /// The exe without the payload: what `uninstall.exe` is.
    pub head: u64,
    pub entries: Vec<Entry>,
}

impl Payload {
    /// The total size of the files.
    pub fn size(&self) -> u64 {
        self.entries.iter().map(|e| e.size).sum()
    }
}

fn read_at(f: &mut File, at: u64, buf: &mut [u8]) -> bool {
    f.seek(SeekFrom::Start(at)).is_ok() && f.read_exact(buf).is_ok()
}

/// Where the certificate table starts when `f` is a signed PE file; else its length.
fn content_end(f: &mut File, len: u64) -> u64 {
    let mut b4 = [0u8; 4];
    let mut b2 = [0u8; 2];
    if !read_at(f, 0x3c, &mut b4) {
        return len;
    }
    let pe = u64::from(u32::from_le_bytes(b4));
    if !read_at(f, pe, &mut b4) || &b4 != b"PE\0\0" || !read_at(f, pe + 24, &mut b2) {
        return len;
    }
    // The data directories follow the optional header's fixed part: 96 bytes in PE32, 112
    // in PE32+. The security directory is the fifth; its address is a file offset.
    let dirs = pe
        + 24
        + if u16::from_le_bytes(b2) == 0x20b {
            112
        } else {
            96
        };
    let mut d = [0u8; 8];
    if !read_at(f, dirs + 4 * 8, &mut d) {
        return len;
    }
    let at = u64::from(u32::from_le_bytes([d[0], d[1], d[2], d[3]]));
    let size = u64::from(u32::from_le_bytes([d[4], d[5], d[6], d[7]]));
    if at > 0 && size > 0 && at + size <= len {
        at
    } else {
        len
    }
}

fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.ends_with('.')
        && !name.ends_with(' ')
        && name
            .chars()
            .all(|c| !c.is_control() && !r#"\/:*?"<>|"#.contains(c))
}

fn bad(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

/// The payload of the setup `exe`, if it carries one. A payload that breaks a limit or
/// names anything but a plain file is an error.
pub fn find(exe: &Path) -> io::Result<Option<Payload>> {
    let mut f = File::open(exe)?;
    let len = f.metadata()?.len();
    let end = content_end(&mut f, len);
    // Up to 7 bytes of padding may sit between the trailer and the certificate table.
    let mut found = None;
    for pad in 0..8u64 {
        let Some(at) = end.checked_sub(TRAILER + pad) else {
            break;
        };
        let mut t = [0u8; 16];
        if !read_at(&mut f, at, &mut t) {
            break;
        }
        if &t[8..] == MAGIC {
            let mut n = [0u8; 8];
            n.copy_from_slice(&t[..8]);
            found = Some((at, u64::from_le_bytes(n)));
            break;
        }
        if end == len {
            break;
        }
    }
    let Some((trailer, payload_len)) = found else {
        return Ok(None);
    };
    if payload_len > MAX_TOTAL + (MAX_FILES as u64) * (2 + MAX_NAME as u64 + 8) {
        return Err(bad("the setup's payload is larger than allowed"));
    }
    let head = trailer
        .checked_sub(payload_len)
        .ok_or_else(|| bad("the setup's payload is damaged"))?;
    let mut at = head;
    let mut entries = Vec::new();
    while at < trailer {
        if entries.len() == MAX_FILES {
            return Err(bad("the setup carries too many files"));
        }
        let mut b2 = [0u8; 2];
        if !read_at(&mut f, at, &mut b2) {
            return Err(bad("the setup's payload is damaged"));
        }
        let name_len = usize::from(u16::from_le_bytes(b2));
        if name_len > MAX_NAME {
            return Err(bad("a file name in the setup is too long"));
        }
        let mut name = vec![0u8; name_len];
        let mut b8 = [0u8; 8];
        if !read_at(&mut f, at + 2, &mut name)
            || !read_at(&mut f, at + 2 + name_len as u64, &mut b8)
        {
            return Err(bad("the setup's payload is damaged"));
        }
        let name =
            String::from_utf8(name).map_err(|_| bad("a file name in the setup is not text"))?;
        if !plain_name(&name)
            || entries
                .iter()
                .any(|e: &Entry| e.name.eq_ignore_ascii_case(&name))
        {
            return Err(bad("the setup names a file it may not write"));
        }
        let size = u64::from_le_bytes(b8);
        let offset = at + 2 + name_len as u64 + 8;
        let next = offset
            .checked_add(size)
            .filter(|&n| n <= trailer)
            .ok_or_else(|| bad("the setup's payload is damaged"))?;
        entries.push(Entry { name, offset, size });
        at = next;
    }
    let payload = Payload { head, entries };
    if payload.size() > MAX_TOTAL {
        return Err(bad("the setup's payload is larger than allowed"));
    }
    Ok(Some(payload))
}

/// Copies `len` bytes of `src` from `offset` to the new file `dest`, flushed to disk.
pub fn copy_range(src: &Path, offset: u64, len: u64, dest: &Path) -> io::Result<()> {
    let mut f = File::open(src)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut out = File::create(dest)?;
    let copied = io::copy(&mut f.take(len), &mut out)?;
    if copied != len {
        return Err(bad("the setup ended early"));
    }
    out.sync_all()
}

/// Appends `files` to `exe` as its payload: the packaging step, before signing.
pub fn append(exe: &Path, files: &[(&str, &Path)]) -> io::Result<()> {
    if files.len() > MAX_FILES {
        return Err(bad("too many files"));
    }
    let mut out = std::fs::OpenOptions::new().append(true).open(exe)?;
    let mut total = 0u64;
    for (name, path) in files {
        if !plain_name(name) || name.len() > MAX_NAME {
            return Err(bad("not a plain file name"));
        }
        let data = std::fs::read(path)?;
        out.write_all(&(name.len() as u16).to_le_bytes())?;
        out.write_all(name.as_bytes())?;
        out.write_all(&(data.len() as u64).to_le_bytes())?;
        out.write_all(&data)?;
        total += 2 + name.len() as u64 + 8 + data.len() as u64;
    }
    out.write_all(&total.to_le_bytes())?;
    out.write_all(MAGIC)?;
    out.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(std::path::PathBuf);

    impl Dir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("litebrisk-payload-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn files_round_trip() {
        let d = Dir::new("trip");
        let (exe, a, b) = (d.0.join("s.exe"), d.0.join("a"), d.0.join("b"));
        std::fs::write(&exe, b"MZ program").unwrap();
        assert_eq!(find(&exe).unwrap(), None);
        std::fs::write(&a, b"first").unwrap();
        std::fs::write(&b, b"").unwrap();
        append(&exe, &[("app.exe", &a), ("LICENSE-MIT", &b)]).unwrap();
        let p = find(&exe).unwrap().unwrap();
        assert_eq!(p.head, 10);
        assert_eq!(p.entries.len(), 2);
        assert_eq!(
            (p.entries[0].name.as_str(), p.entries[0].size),
            ("app.exe", 5)
        );
        assert_eq!(
            (p.entries[1].name.as_str(), p.entries[1].size),
            ("LICENSE-MIT", 0)
        );
        let out = d.0.join("out");
        copy_range(&exe, p.entries[0].offset, p.entries[0].size, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"first");
        copy_range(&exe, 0, p.head, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"MZ program");
    }

    #[test]
    fn found_before_a_signature() {
        let d = Dir::new("sig");
        let (exe, a) = (d.0.join("s.exe"), d.0.join("a"));
        let mut head = vec![0u8; 0x200];
        head[..2].copy_from_slice(b"MZ");
        head[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        head[0x80..0x84].copy_from_slice(b"PE\0\0");
        head[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
        std::fs::write(&exe, &head).unwrap();
        std::fs::write(&a, b"PK").unwrap();
        append(&exe, &[("a.exe", &a)]).unwrap();
        let mut bytes = std::fs::read(&exe).unwrap();
        bytes.extend_from_slice(&[0, 0, 0]);
        let sig_at = bytes.len() as u32;
        bytes.extend_from_slice(&[7u8; 24]);
        let dir = 0x98 + 112 + 32;
        bytes[dir..dir + 4].copy_from_slice(&sig_at.to_le_bytes());
        bytes[dir + 4..dir + 8].copy_from_slice(&24u32.to_le_bytes());
        std::fs::write(&exe, &bytes).unwrap();
        let p = find(&exe).unwrap().unwrap();
        assert_eq!((p.head, p.entries[0].size), (0x200, 2));
    }

    #[test]
    fn paths_and_damage_are_refused() {
        let d = Dir::new("bad");
        let exe = d.0.join("s.exe");
        let write = |name: &[u8], size: u64, body: &[u8]| {
            let mut bytes = b"MZ".to_vec();
            let mut payload = (name.len() as u16).to_le_bytes().to_vec();
            payload.extend_from_slice(name);
            payload.extend_from_slice(&size.to_le_bytes());
            payload.extend_from_slice(body);
            bytes.extend_from_slice(&payload);
            bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
            bytes.extend_from_slice(MAGIC);
            std::fs::write(&exe, bytes).unwrap();
        };
        for name in [&b"..\\evil.exe"[..], b"a/b", b"C:x", b"", b"..", b"x."] {
            write(name, 1, b"x");
            assert!(find(&exe).is_err(), "{}", String::from_utf8_lossy(name));
        }
        write(b"ok.exe", 1000, b"x");
        assert!(find(&exe).is_err(), "a size past the end");
        write(b"ok.exe", 1, b"x");
        assert!(find(&exe).unwrap().is_some());

        let mut bytes = b"MZ".to_vec();
        bytes.extend_from_slice(&u64::MAX.to_le_bytes());
        bytes.extend_from_slice(MAGIC);
        std::fs::write(&exe, bytes).unwrap();
        assert!(find(&exe).is_err(), "a length past the start");
    }
}
