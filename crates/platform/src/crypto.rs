//! SHA-256 and ECDSA P-256 through Windows CNG, for checking downloaded updates
//! (docs/adr/0010-updates.md) and for signing them when a release is made.

use std::io;

use windows::Win32::Foundation::NTSTATUS;
use windows::Win32::Security::Cryptography::{
    BCRYPT_ECCKEY_BLOB, BCRYPT_ECCPRIVATE_BLOB, BCRYPT_ECCPUBLIC_BLOB,
    BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_ECDSA_PRIVATE_P256_MAGIC, BCRYPT_ECDSA_PUBLIC_P256_MAGIC,
    BCRYPT_FLAGS, BCRYPT_HASH_HANDLE, BCRYPT_KEY_HANDLE, BCRYPT_SHA256_ALG_HANDLE,
    BCryptCreateHash, BCryptDestroyHash, BCryptDestroyKey, BCryptExportKey, BCryptFinalizeKeyPair,
    BCryptFinishHash, BCryptGenerateKeyPair, BCryptHashData, BCryptImportKeyPair, BCryptSignHash,
    BCryptVerifySignature,
};
use windows::core::PCWSTR;

/// A public key: the curve point's X and Y, 32 bytes each.
pub const PUBLIC_KEY_LEN: usize = 64;
/// A private key: X, Y and the secret D, 32 bytes each.
pub const PRIVATE_KEY_LEN: usize = 96;
/// A signature: r and s, 32 bytes each.
pub const SIGNATURE_LEN: usize = 64;

fn check(status: NTSTATUS, what: &str) -> io::Result<()> {
    if status.is_ok() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{what} failed (status {:#010x})",
            status.0
        )))
    }
}

/// SHA-256 of data given in pieces.
#[derive(Debug)]
pub struct Sha256(BCRYPT_HASH_HANDLE);

// SAFETY: a CNG hash object may be used from any thread, one call at a time, which `&mut
// self` guarantees.
unsafe impl Send for Sha256 {}

impl Sha256 {
    /// A new hash.
    pub fn new() -> io::Result<Self> {
        let mut handle = BCRYPT_HASH_HANDLE::default();
        // SAFETY: the SHA-256 pseudo-handle needs no provider; CNG allocates the hash
        // object itself when none is passed, and `handle` receives it.
        let status =
            unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut handle, None, None, 0) };
        check(status, "creating a hash")?;
        Ok(Self(handle))
    }

    /// Adds `data` to the hash.
    pub fn update(&mut self, data: &[u8]) -> io::Result<()> {
        // SAFETY: the handle is live until drop; CNG reads `data` within the call.
        check(unsafe { BCryptHashData(self.0, data, 0) }, "hashing")
    }

    /// The hash of everything added.
    pub fn finish(self) -> io::Result<[u8; 32]> {
        let mut out = [0u8; 32];
        // SAFETY: the handle is live; `out` is the 32 bytes SHA-256 produces.
        check(unsafe { BCryptFinishHash(self.0, &mut out, 0) }, "hashing")?;
        Ok(out)
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        // SAFETY: the handle came from BCryptCreateHash and is destroyed once.
        let _ = unsafe { BCryptDestroyHash(self.0) };
    }
}

/// SHA-256 of `data`.
pub fn sha256(data: &[u8]) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new()?;
    hash.update(data)?;
    hash.finish()
}

struct Key(BCRYPT_KEY_HANDLE);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle came from CNG and is destroyed once.
        let _ = unsafe { BCryptDestroyKey(self.0) };
    }
}

fn blob(magic: u32, parts: &[u8]) -> Vec<u8> {
    let header = BCRYPT_ECCKEY_BLOB {
        dwMagic: magic,
        cbKey: 32,
    };
    let mut out = Vec::with_capacity(8 + parts.len());
    out.extend_from_slice(&header.dwMagic.to_le_bytes());
    out.extend_from_slice(&header.cbKey.to_le_bytes());
    out.extend_from_slice(parts);
    out
}

fn import(kind: PCWSTR, data: &[u8]) -> io::Result<Key> {
    let mut handle = BCRYPT_KEY_HANDLE::default();
    // SAFETY: the P-256 pseudo-handle needs no provider; `data` is a key blob of the kind
    // named, which CNG validates, and `handle` receives the key.
    let status = unsafe {
        BCryptImportKeyPair(
            BCRYPT_ECDSA_P256_ALG_HANDLE,
            None,
            kind,
            &mut handle,
            data,
            0,
        )
    };
    check(status, "reading the key")?;
    Ok(Key(handle))
}

/// Whether `signature` is `public_key`'s signature of the SHA-256 hash `digest`.
pub fn verify(
    public_key: &[u8; PUBLIC_KEY_LEN],
    digest: &[u8; 32],
    signature: &[u8; SIGNATURE_LEN],
) -> io::Result<bool> {
    let key = import(
        BCRYPT_ECCPUBLIC_BLOB,
        &blob(BCRYPT_ECDSA_PUBLIC_P256_MAGIC, public_key),
    )?;
    // SAFETY: the key is live; CNG reads the digest and signature within the call.
    let status = unsafe { BCryptVerifySignature(key.0, None, digest, signature, BCRYPT_FLAGS(0)) };
    Ok(status.is_ok())
}

/// Signs the SHA-256 hash `digest` with `private_key`.
pub fn sign(
    private_key: &[u8; PRIVATE_KEY_LEN],
    digest: &[u8; 32],
) -> io::Result<[u8; SIGNATURE_LEN]> {
    let key = import(
        BCRYPT_ECCPRIVATE_BLOB,
        &blob(BCRYPT_ECDSA_PRIVATE_P256_MAGIC, private_key),
    )?;
    let mut out = [0u8; SIGNATURE_LEN];
    let mut written = 0u32;
    // SAFETY: the key is live; `out` holds the 64 bytes a P-256 signature takes and
    // `written` receives how many were used.
    let status = unsafe {
        BCryptSignHash(
            key.0,
            None,
            digest,
            Some(&mut out),
            &mut written,
            BCRYPT_FLAGS(0),
        )
    };
    check(status, "signing")?;
    if written as usize != SIGNATURE_LEN {
        return Err(io::Error::other("signing produced an unexpected length"));
    }
    Ok(out)
}

/// A new key pair: the private key, whose first 64 bytes are the public key.
pub fn generate() -> io::Result<[u8; PRIVATE_KEY_LEN]> {
    let mut handle = BCRYPT_KEY_HANDLE::default();
    // SAFETY: the P-256 pseudo-handle needs no provider; `handle` receives the key.
    let status =
        unsafe { BCryptGenerateKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, &mut handle, 256, 0) };
    check(status, "making a key")?;
    let key = Key(handle);
    // SAFETY: the key was just generated and is live.
    check(unsafe { BCryptFinalizeKeyPair(key.0, 0) }, "making a key")?;
    let mut exported = [0u8; 8 + PRIVATE_KEY_LEN];
    let mut written = 0u32;
    // SAFETY: the key is live and exportable; `exported` holds the header and three
    // 32-byte values of a P-256 private blob.
    let status = unsafe {
        BCryptExportKey(
            key.0,
            None,
            BCRYPT_ECCPRIVATE_BLOB,
            Some(&mut exported),
            &mut written,
            0,
        )
    };
    check(status, "exporting the key")?;
    if written as usize != exported.len() {
        return Err(io::Error::other("the key has an unexpected length"));
    }
    let mut out = [0u8; PRIVATE_KEY_LEN];
    out.copy_from_slice(&exported[8..]);
    Ok(out)
}

/// The public half of `private_key`.
pub fn public_of(private_key: &[u8; PRIVATE_KEY_LEN]) -> [u8; PUBLIC_KEY_LEN] {
    let mut out = [0u8; PUBLIC_KEY_LEN];
    out.copy_from_slice(&private_key[..PUBLIC_KEY_LEN]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_of_abc() {
        let hash = sha256(b"abc").unwrap();
        assert_eq!(
            hash[..4],
            [0xba, 0x78, 0x16, 0xbf],
            "the FIPS 180-2 test vector"
        );
        let mut pieces = Sha256::new().unwrap();
        pieces.update(b"a").unwrap();
        pieces.update(b"bc").unwrap();
        assert_eq!(pieces.finish().unwrap(), hash);
    }

    #[test]
    fn a_signature_verifies_and_a_changed_one_does_not() {
        let private = generate().unwrap();
        let public = public_of(&private);
        let digest = sha256(b"litebrisk-battery 1.2.3").unwrap();
        let signature = sign(&private, &digest).unwrap();
        assert!(verify(&public, &digest, &signature).unwrap());

        let mut wrong = signature;
        wrong[10] ^= 1;
        assert!(!verify(&public, &digest, &wrong).unwrap());
        let other = sha256(b"litebrisk-battery 1.2.4").unwrap();
        assert!(!verify(&public, &other, &signature).unwrap());
        let stranger = public_of(&generate().unwrap());
        assert!(!verify(&stranger, &digest, &signature).unwrap());
    }

    #[test]
    fn a_point_off_the_curve_is_refused() {
        assert!(verify(&[7u8; 64], &[0u8; 32], &[1u8; 64]).is_err());
    }
}
