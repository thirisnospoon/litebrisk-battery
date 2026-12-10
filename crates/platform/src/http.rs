//! HTTPS GET through WinHTTP, part of Windows: the proxy, TLS and certificates are the
//! system's. Used only for update checks the user turned on (docs/adr/0010-updates.md).

use std::ffi::c_void;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_COOKIES, WINHTTP_FLAG_SECURE,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
    WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
    WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::core::{HSTRING, PCWSTR};

/// What a request may cost.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The most body bytes accepted.
    pub max_bytes: u64,
    /// For resolving, connecting, sending, and each wait for more of the answer.
    pub timeout: Duration,
}

/// Why a request failed.
#[derive(Debug)]
pub enum HttpError {
    /// Not an `https://host/path` URL this module accepts.
    Url,
    /// The server answered with this status instead of 200.
    Status(u32),
    /// The answer is longer than the limit.
    TooLarge,
    /// The caller cancelled.
    Cancelled,
    /// No connection, a timeout, a TLS failure, or the sink refused the data.
    Io(io::Error),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url => f.write_str("the address is not one the app accepts"),
            Self::Status(code) => write!(f, "the server answered {code}"),
            Self::TooLarge => f.write_str("the answer is larger than expected"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for HttpError {}

impl From<io::Error> for HttpError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<windows::core::Error> for HttpError {
    fn from(e: windows::core::Error) -> Self {
        Self::Io(e.into())
    }
}

/// The host and the path with its query, from an `https://` URL.
pub fn split_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, "/"),
    };
    let host_ok = !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let path_ok = path.len() <= 2048 && path.bytes().all(|b| b.is_ascii_graphic());
    (host_ok && path_ok).then_some((host, path))
}

struct Internet(*mut c_void);

impl Internet {
    fn new(handle: *mut c_void) -> io::Result<Self> {
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    fn set(&self, option: u32, value: u32) -> io::Result<()> {
        // SAFETY: the handle is live; WinHTTP reads the four bytes within the call.
        unsafe { WinHttpSetOption(Some(self.0), option, Some(&value.to_le_bytes())) }?;
        Ok(())
    }

    fn number(&self, query: u32) -> Option<u64> {
        let mut value = 0u32;
        let mut size = 4u32;
        // SAFETY: the handle is a request with a response; `value` takes the four bytes a
        // numeric query writes and `size` says so.
        unsafe {
            WinHttpQueryHeaders(
                self.0,
                query | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&raw mut value).cast()),
                &mut size,
                std::ptr::null_mut(),
            )
        }
        .ok()
        .map(|()| u64::from(value))
    }
}

impl Drop for Internet {
    fn drop(&mut self) {
        // SAFETY: the handle came from WinHTTP and is closed once; children close first
        // because they are dropped first.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Fetches `url` and hands the body to `sink` piece by piece, with the length the server
/// announced when it did. `cancel` is checked between pieces.
pub fn get(
    url: &str,
    accept: &str,
    limits: Limits,
    cancel: &AtomicBool,
    mut sink: impl FnMut(&[u8], Option<u64>) -> io::Result<()>,
) -> Result<(), HttpError> {
    let (host, path) = split_url(url).ok_or(HttpError::Url)?;
    let ms = i32::try_from(limits.timeout.as_millis()).unwrap_or(i32::MAX);

    // SAFETY: the agent string is a constant; no proxy names are passed with the automatic
    // proxy setting.
    let session = Internet::new(unsafe {
        WinHttpOpen(
            &HSTRING::from("litebrisk-battery"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    })?;
    session.set(
        WINHTTP_OPTION_SECURE_PROTOCOLS,
        WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
    )?;
    session.set(
        WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
    )?;
    session.set(WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS, 5)?;
    // SAFETY: the session handle is live.
    unsafe { WinHttpSetTimeouts(session.0, ms, ms, ms, ms) }?;

    // SAFETY: the session handle is live; the host is a checked string.
    let connection =
        Internet::new(unsafe { WinHttpConnect(session.0, &HSTRING::from(host), 443, 0) })?;
    // SAFETY: the connection handle is live; the verb and path are checked strings and no
    // accept types are passed (the header below says it).
    let request = Internet::new(unsafe {
        WinHttpOpenRequest(
            connection.0,
            &HSTRING::from("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    })?;
    request.set(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES)?;

    let headers: Vec<u16> = format!("Accept: {accept}\r\n").encode_utf16().collect();
    // SAFETY: the request handle is live; the headers slice is read within the call and
    // there is no body.
    unsafe { WinHttpSendRequest(request.0, Some(&headers), None, 0, 0, 0) }?;
    if cancel.load(Ordering::Relaxed) {
        return Err(HttpError::Cancelled);
    }
    // SAFETY: the request was sent.
    unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) }?;

    let status = request.number(WINHTTP_QUERY_STATUS_CODE).unwrap_or(0);
    if status != 200 {
        return Err(HttpError::Status(u32::try_from(status).unwrap_or(0)));
    }
    let total = request.number(WINHTTP_QUERY_CONTENT_LENGTH);
    if total.is_some_and(|t| t > limits.max_bytes) {
        return Err(HttpError::TooLarge);
    }

    let mut buffer = vec![0u8; 64 * 1024];
    let mut received = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(HttpError::Cancelled);
        }
        let mut read = 0u32;
        // SAFETY: the request has a response; `buffer` is writable for its whole length,
        // which is passed, and `read` receives how much was filled.
        unsafe {
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
        }?;
        if read == 0 {
            break;
        }
        received += u64::from(read);
        if received > limits.max_bytes {
            return Err(HttpError::TooLarge);
        }
        sink(&buffer[..read as usize], total)?;
    }
    if total.is_some_and(|t| t != received) {
        return Err(HttpError::Io(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the download ended early",
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_urls_are_accepted() {
        assert_eq!(
            split_url("https://api.github.com/repos/a/b/releases/latest"),
            Some(("api.github.com", "/repos/a/b/releases/latest"))
        );
        assert_eq!(split_url("https://example.com"), Some(("example.com", "/")));
        for bad in [
            "http://example.com/",
            "https://",
            "https://user@example.com/",
            "https://example.com:8080/",
            "https://example.com/a b",
            "https://exa mple.com/",
            "file:///C:/x",
        ] {
            assert_eq!(split_url(bad), None, "{bad}");
        }
    }

    /// Needs the network: a GitHub API answer, then a release file behind a redirect to
    /// GitHub's download host. Uses the family's IDE, which has releases.
    #[test]
    #[ignore = "uses the network"]
    fn github_answers_and_a_release_file_downloads() {
        let cancel = AtomicBool::new(false);
        let limits = Limits {
            max_bytes: 1024 * 1024,
            timeout: Duration::from_secs(30),
        };
        let mut body = Vec::new();
        get(
            "https://api.github.com/repos/thirisnospoon/litebrisk-ide/releases/latest",
            "application/vnd.github+json",
            limits,
            &cancel,
            |piece, _| {
                body.extend_from_slice(piece);
                Ok(())
            },
        )
        .unwrap();
        let text = String::from_utf8(body).unwrap();
        assert!(text.contains("\"tag_name\""));
        let url = text
            .split('"')
            .find(|s| s.starts_with("https://github.com/") && s.ends_with(".sig.json"))
            .unwrap()
            .to_owned();
        let mut got = 0;
        let mut announced = None;
        get(
            &url,
            "application/octet-stream",
            limits,
            &cancel,
            |piece, total| {
                got += piece.len();
                announced = total;
                Ok(())
            },
        )
        .unwrap();
        assert!(got > 0);
        assert_eq!(announced, Some(got as u64));

        let small = Limits {
            max_bytes: 10,
            ..limits
        };
        let result = get(&url, "*/*", small, &cancel, |_, _| Ok(()));
        assert!(matches!(result, Err(HttpError::TooLarge)));
        let missing = get(
            "https://api.github.com/repos/thirisnospoon/litebrisk-ide/releases/tags/no-such-tag",
            "application/vnd.github+json",
            limits,
            &cancel,
            |_, _| Ok(()),
        );
        assert!(matches!(missing, Err(HttpError::Status(404))));
        cancel.store(true, Ordering::Relaxed);
        let cancelled = get(&url, "*/*", limits, &cancel, |_, _| Ok(()));
        assert!(matches!(cancelled, Err(HttpError::Cancelled)));
    }

    #[test]
    fn a_bad_url_fails_before_the_network() {
        let cancel = AtomicBool::new(false);
        let limits = Limits {
            max_bytes: 10,
            timeout: Duration::from_secs(1),
        };
        let result = get("http://example.com/", "*/*", limits, &cancel, |_, _| Ok(()));
        assert!(matches!(result, Err(HttpError::Url)));
    }
}
