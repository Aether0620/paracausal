//! HTTPS through WinHTTP, which is part of Windows.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use limiter_model::Secret;
use windows::core::{w, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

use crate::api::{parse_key, Host, Method, Request, Response, Transport, Unreachable};
use crate::icons::IconTransport;

/// The only hosts this ever connects to.
fn address(host: Host) -> PCWSTR {
    match host {
        Host::Www => w!("www.bungie.net"),
        Host::Stats => w!("stats.bungie.net"),
    }
}

/// For the name, the connection and sending, in milliseconds.
const STEP_TIMEOUT: i32 = 5_000;
/// For each wait on the answer, in milliseconds.
const ANSWER_TIMEOUT: i32 = 10_000;
/// For reading a whole answer.
const READ_TIME: Duration = Duration::from_secs(20);
/// Larger answers are not what was asked for.
const MAX_ANSWER: usize = 16 * 1024 * 1024;
/// The same for a picture of a gun. They have about 6 KB.
const MAX_ICON: usize = 256 * 1024;

struct Handle(*mut c_void);

// SAFETY: WinHTTP handles can be used on any thread.
unsafe impl Send for Handle {}

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self, Unreachable> {
        if raw.is_null() {
            Err(Unreachable)
        } else {
            Ok(Self(raw))
        }
    }

    fn set(&self, option: u32, value: u32) -> Result<(), Unreachable> {
        // SAFETY: the handle is open.
        unsafe { WinHttpSetOption(Some(self.0), option, Some(&value.to_ne_bytes())) }
            .map_err(|_| Unreachable)
    }

    /// The `Content-Length` of the answer, if it has one. Compressed answers are
    /// neither asked for nor unpacked, so it counts the bytes that are read.
    fn content_length(&self) -> Result<Option<u64>, Unreachable> {
        let mut length = 0u64;
        let mut size = size_of::<u64>() as u32;
        // SAFETY: the handle is open, and the buffer has the given size.
        let result = unsafe {
            WinHttpQueryHeaders(
                self.0,
                WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
                PCWSTR::null(),
                Some((&raw mut length).cast()),
                &mut size,
                std::ptr::null_mut(),
            )
        };
        let missing = HRESULT::from_win32(ERROR_WINHTTP_HEADER_NOT_FOUND);
        match result {
            Ok(()) => Ok(Some(length)),
            Err(error) if error.code() == missing => Ok(None),
            Err(_) => Err(Unreachable),
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: opened by WinHTTP and closed only here.
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

/// The connections to Bungie. Nothing is sent before the first request.
#[derive(Default)]
pub struct WinHttp {
    /// Closed in this order.
    www: Option<Handle>,
    stats: Option<Handle>,
    session: Option<Handle>,
}

impl WinHttp {
    pub fn new() -> Self {
        Self::default()
    }

    fn connect(&mut self, host: Host) -> Result<&Handle, Unreachable> {
        if self.session.is_none() {
            let proxy = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
            // SAFETY: all texts are constant.
            let session = Handle::new(unsafe {
                WinHttpOpen(w!("Paracausal"), proxy, PCWSTR::null(), PCWSTR::null(), 0)
            })?;
            // SAFETY: the handle is open.
            unsafe {
                WinHttpSetTimeouts(
                    session.0,
                    STEP_TIMEOUT,
                    STEP_TIMEOUT,
                    STEP_TIMEOUT,
                    ANSWER_TIMEOUT,
                )
            }
            .map_err(|_| Unreachable)?;
            self.session = Some(session);
        }
        let session = self.session.as_ref().ok_or(Unreachable)?;
        let connection = match host {
            Host::Www => &mut self.www,
            Host::Stats => &mut self.stats,
        };
        if connection.is_none() {
            // SAFETY: the handle is open and the text is constant.
            *connection = Some(Handle::new(unsafe {
                WinHttpConnect(session.0, address(host), INTERNET_DEFAULT_HTTPS_PORT, 0)
            })?);
        }
        connection.as_ref().ok_or(Unreachable)
    }

    fn open(&mut self, request: &Request) -> Result<Handle, Unreachable> {
        let connection = self.connect(request.host)?;
        let verb = match request.method {
            Method::Get => w!("GET"),
            Method::Post => w!("POST"),
        };
        let path = HSTRING::from(request.path.as_str());
        // SAFETY: the texts live until the call returns. With the flag,
        // WinHTTP only talks TLS and checks the certificate.
        let handle = Handle::new(unsafe {
            WinHttpOpenRequest(
                connection.0,
                verb,
                &path,
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        })?;
        // The key must not follow a redirect to somewhere else.
        handle.set(
            WINHTTP_OPTION_REDIRECT_POLICY,
            WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
        )?;
        handle.set(
            WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION,
        )?;
        Ok(handle)
    }

    /// Sends a request with these headers, and reads at most this many bytes.
    fn exchange(
        &mut self,
        request: &Request,
        headers: &str,
        limit: usize,
    ) -> Result<Response, Unreachable> {
        let handle = self.open(request)?;
        let body = request.body.as_deref().unwrap_or("").as_bytes();
        exchange(&handle, headers, body, limit)
    }
}

/// Sends an open request, and reads the whole answer.
fn exchange(
    handle: &Handle,
    headers: &str,
    body: &[u8],
    limit: usize,
) -> Result<Response, Unreachable> {
    let headers: Vec<u16> = headers.encode_utf16().collect();
    let length = u32::try_from(body.len()).map_err(|_| Unreachable)?;
    let mut status = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the handle is open, and all buffers outlive the calls that
    // use them, since this handle works synchronously.
    unsafe {
        WinHttpAddRequestHeaders(handle.0, &headers, WINHTTP_ADDREQ_FLAG_ADD)
            .and_then(|()| {
                let body = (length > 0).then_some(body.as_ptr().cast::<c_void>());
                WinHttpSendRequest(handle.0, None, body, length, length, 0)
            })
            .and_then(|()| WinHttpReceiveResponse(handle.0, std::ptr::null_mut()))
            .and_then(|()| {
                WinHttpQueryHeaders(
                    handle.0,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some((&raw mut status).cast()),
                    &mut size,
                    std::ptr::null_mut(),
                )
            })
    }
    .map_err(|_| Unreachable)?;
    let expected = handle.content_length()?;

    let mut answer = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    let started = Instant::now();
    loop {
        let mut read = 0u32;
        // SAFETY: the buffer has the given length.
        unsafe {
            WinHttpReadData(
                handle.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
        }
        .map_err(|_| Unreachable)?;
        if read == 0 {
            break;
        }
        answer.extend_from_slice(&buffer[..(read as usize).min(buffer.len())]);
        if answer.len() > limit || started.elapsed() > READ_TIME {
            return Err(Unreachable);
        }
    }
    // WinHTTP reports a connection that was lost here as a normal end.
    if expected.is_some_and(|expected| (answer.len() as u64) < expected) {
        return Err(Unreachable);
    }
    Ok(Response {
        status: u16::try_from(status).unwrap_or(0),
        body: answer,
    })
}

impl Transport for WinHttp {
    fn send(&mut self, request: &Request, key: &Secret) -> Result<Response, Unreachable> {
        // Checked again, since it becomes part of the headers.
        let key = parse_key(key.expose()).ok_or(Unreachable)?;
        let headers = format!(
            "X-API-Key: {}\r\nAccept: application/json\r\nContent-Type: application/json\r\n",
            key.expose()
        );
        self.exchange(request, &headers, MAX_ANSWER)
    }
}

/// Has no key to send.
impl IconTransport for WinHttp {
    fn icon(&mut self, path: &str) -> Result<Response, Unreachable> {
        let request = Request {
            host: Host::Www,
            method: Method::Get,
            path: path.to_owned(),
            body: None,
        };
        self.exchange(&request, "Accept: image/jpeg\r\n", MAX_ICON)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener};

    use super::*;

    /// What comes of this answer from a server on this computer, without TLS.
    fn receive(answer: &str) -> Result<(u16, String), Unreachable> {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let answer = answer.to_owned();
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            stream.write_all(answer.as_bytes()).unwrap();
            stream.shutdown(Shutdown::Write).unwrap();
            // Until the other side has closed too.
            let _ = stream.read(&mut [0]);
            String::from_utf8(request).unwrap()
        });
        let none = PCWSTR::null();
        // SAFETY: the texts are constant, and each handle outlives the next one.
        let (session, connection, handle) = unsafe {
            let raw = WinHttpOpen(
                w!("Paracausal"),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                none,
                none,
                0,
            );
            let session = Handle::new(raw).unwrap();
            let raw = WinHttpConnect(session.0, w!("127.0.0.1"), port, 0);
            let connection = Handle::new(raw).unwrap();
            let flags = WINHTTP_OPEN_REQUEST_FLAGS(0);
            let types = std::ptr::null();
            let raw =
                WinHttpOpenRequest(connection.0, w!("GET"), w!("/"), none, none, types, flags);
            (session, connection, Handle::new(raw).unwrap())
        };
        handle
            .set(
                WINHTTP_OPTION_REDIRECT_POLICY,
                WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
            )
            .unwrap();
        handle
            .set(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_REDIRECTS)
            .unwrap();
        let result = exchange(&handle, "Accept: image/jpeg\r\n", b"", 100);
        drop((handle, connection, session));
        let request = thread.join().unwrap().to_lowercase();
        assert!(!request.contains("accept-encoding"), "{request}");
        result.map(|r| (r.status, String::from_utf8(r.body).unwrap()))
    }

    #[test]
    fn an_answer_shorter_than_its_length_is_a_lost_connection() {
        let whole = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123456789";
        assert_eq!(receive(whole), Ok((200, "0123456789".into())));
        for missing in [1, 5, 10] {
            let cut = &whole[..whole.len() - missing];
            assert_eq!(receive(cut), Err(Unreachable), "{missing} missing");
        }
        // Whatever the status.
        let moved = "HTTP/1.1 302 Found\r\nLocation: /x\r\nContent-Length: 4\r\n\r\nmove";
        assert_eq!(receive(moved), Ok((302, "move".into())));
        assert_eq!(receive(&moved[..moved.len() - 1]), Err(Unreachable));
        let empty = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
        assert_eq!(receive(empty), Ok((404, String::new())));
        // The limit still holds.
        let long = "x".repeat(101);
        let long = format!("HTTP/1.1 200 OK\r\nContent-Length: 101\r\n\r\n{long}");
        assert_eq!(receive(&long), Err(Unreachable));
        // It is the length of what is sent, and nothing is unpacked.
        let packed = "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 4\r\n\r\npack";
        assert_eq!(receive(packed), Ok((200, "pack".into())));
    }

    #[test]
    fn an_answer_without_a_length_is_taken_as_it_is() {
        let chunked = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
                       4\r\n0123\r\n6\r\n456789\r\n0\r\n\r\n";
        assert_eq!(receive(chunked), Ok((200, "0123456789".into())));
        let until_closed = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n0123";
        assert_eq!(receive(until_closed), Ok((200, "0123".into())));
        // WinHTTP itself notices if the last chunk is missing.
        let cut = &chunked[..chunked.len() - 12];
        assert_eq!(receive(cut), Err(Unreachable));
    }

    #[test]
    fn requests_can_be_set_up_without_contacting_anyone() {
        let mut http = WinHttp::new();
        let request = crate::api::activity(1);
        // Opens handles and sets every option. Sending is a separate step.
        assert!(http.open(&request).is_ok());
        assert!(http.open(&request).is_ok());
        assert!(http.stats.is_none(), "only once it is needed");
        let report = crate::api::report(1, Host::Stats);
        assert!(http.open(&report).is_ok());
    }

    #[test]
    fn there_are_only_two_hosts() {
        // SAFETY: constant texts.
        let name = |host| unsafe { address(host).to_string() }.unwrap();
        assert_eq!(name(Host::Www), "www.bungie.net");
        assert_eq!(name(Host::Stats), "stats.bungie.net");
    }

    /// Contacts www.bungie.net, so it only runs when asked for.
    #[test]
    #[ignore = "needs the internet"]
    fn bungie_has_all_pictures_of_the_guns() {
        let icons = crate::load_gun_icons(&mut WinHttp::new()).unwrap();
        assert_eq!(icons.len(), crate::GUN_LOOKS.len());
    }

    #[test]
    fn a_text_that_is_no_key_is_never_sent() {
        let mut http = WinHttp::new();
        let bad = Secret::new("abcdefghijklmnop\r\nHost: example.com");
        let result = http.send(&crate::api::activity(1), &bad);
        assert_eq!(result, Err(Unreachable));
        assert!(http.session.is_none() && http.www.is_none());
    }
}
