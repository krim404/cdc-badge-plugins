//! \file
//! \brief HTTP client wrapper over the host's chunked transport.
//!
//! Plugins build a request through [`Request::open`], optionally set
//! headers and body, then call [`Request::perform`] to send it. The
//! response body is read with [`Request::read_to_string`] or streamed with
//! [`Request::read_chunk`]. The transport
//! handle is closed automatically when the `Request` is dropped.
//! [`open_in_browser`] hands a URL to the badge browser.

use crate::{check, cstring, ffi, Error, Result};
use alloc::string::String;
use alloc::vec::Vec;

pub const GET: u8 = ffi::HTTP_GET as u8;
pub const POST: u8 = ffi::HTTP_POST as u8;
pub const PUT: u8 = ffi::HTTP_PUT as u8;
pub const DELETE: u8 = ffi::HTTP_DELETE as u8;

/// Largest response body the host buffers (1 MiB).
pub const BODY_MAX: usize = 1024 * 1024;
/// Longest redirect target [`Request::location`] returns, in bytes.
pub const LOCATION_MAX: usize = 2048;
const READ_CHUNK: usize = 1024;

/// \brief A pending or in-flight HTTP request. Closes its host handle on drop.
pub struct Request {
    handle: i32,
}

impl Request {
    /// \brief Open a new HTTP request handle.
    /// \param method     One of `GET`, `POST`, `PUT`, `DELETE`.
    /// \param url        Absolute URL including scheme.
    /// \param timeout_ms Timeout of each network operation (connect, send,
    ///                   receive) in milliseconds; 0 selects 5 s, values
    ///                   above 30 s are capped at 30 s.
    /// \return The request; `Err(Error::InvalidArg)` for an unknown method,
    ///         `Err(Error::NoMemory)` when the network descriptors all plugins
    ///         share are used up, another `Err` on URL/host failure.
    pub fn open(method: u8, url: &str, timeout_ms: u32) -> Result<Self> {
        let url_c = cstring(url)?;
        let rc = unsafe { ffi::host_http_open(method, url_c.as_ptr(), timeout_ms) };
        if rc <= 0 {
            return Err(Error::from_code(rc));
        }
        Ok(Self { handle: rc })
    }

    /// \brief Add a request header.
    /// \param key   Header name (case-insensitive).
    /// \param value Header value; CR/LF are rejected.
    /// \return `Ok(())` on success, `Err` on encoding failure.
    pub fn header(&self, key: &str, value: &str) -> Result<()> {
        if key.contains(['\r', '\n', ':']) || value.contains(['\r', '\n']) {
            return Err(Error::InvalidArg);
        }
        let k = cstring(key)?;
        let v = cstring(value)?;
        check(unsafe { ffi::host_http_set_header(self.handle, k.as_ptr(), v.as_ptr()) })
    }

    /// \brief Set the request body.
    /// \param body Raw bytes to send, at most 1 MiB; the Content-Length header
    ///             is added automatically by the host.
    /// \return `Ok(())` on success, `Err` on failure.
    pub fn body(&self, body: &[u8]) -> Result<()> {
        check(unsafe { ffi::host_http_set_body(self.handle, crate::slice_ptr(body), body.len()) })
    }

    /// \brief Send the request and read the whole response.
    ///
    /// Redirects are followed only within the same `scheme://host[:port]`;
    /// any other redirect is the response, and [`Request::location`] gives
    /// its target. A request still running 60 s after the call started is
    /// stopped.
    /// \return The HTTP status of a complete response. `Err(Error::Timeout)`
    ///         when an operation or the 60 s total ran out,
    ///         `Err(Error::NoMemory)` when the body exceeds [`BODY_MAX`],
    ///         `Err(Error::Generic)` when the connection failed or ended before
    ///         the end of the body. After an `Err`, [`Request::status`] still
    ///         reports a status when the response headers arrived, and the body
    ///         read so far stays readable.
    pub fn perform(&self) -> Result<i32> {
        check(unsafe { ffi::host_http_perform(self.handle) })?;
        self.status()
    }

    /// \brief HTTP status of the response whose headers the last
    ///        [`Request::perform`] read.
    /// \return The status, `0` when no response headers arrived.
    pub fn status(&self) -> Result<i32> {
        let rc = unsafe { ffi::host_http_status(self.handle) };
        if rc < 0 {
            return Err(Error::from_code(rc));
        }
        Ok(rc)
    }

    /// \brief Location header of the last response, the target of a redirect
    ///        that was not followed.
    /// \return The target, `Ok(None)` when the response had none,
    ///         `Err(Error::NoMemory)` when it is longer than
    ///         [`LOCATION_MAX`] bytes.
    pub fn location(&self) -> Result<Option<String>> {
        let target = crate::host_read_str(LOCATION_MAX + 1, |buf, cap| unsafe {
            ffi::host_http_location(self.handle, buf, cap)
        })?;
        Ok(Some(target).filter(|t| !t.is_empty()))
    }

    /// \brief Response Content-Length advertised by the server.
    /// \return The byte count, or `0` when unknown or chunked.
    pub fn content_length(&self) -> usize {
        unsafe { ffi::host_http_content_length(self.handle) }
    }

    /// \brief Read the entire response body into a UTF-8 string.
    ///
    /// Same as [`Request::read_to_string_max`] with the host's body cap
    /// ([`BODY_MAX`]).
    /// \return The decoded body, or `Err` on network failure or non-UTF-8
    ///         content.
    pub fn read_to_string(&self) -> Result<String> {
        self.read_to_string_max(BODY_MAX)
    }

    /// \brief Read at most `max` bytes of the response body into a UTF-8
    ///        string; a longer body is cut at `max` bytes and then back to
    ///        the end of its last complete character.
    ///
    /// Internally streams the response in 1 KiB chunks; suitable for
    /// JSON, XML, plain text.
    /// \return The decoded body, or `Err` on network failure;
    ///         `Err(Error::Generic)` when the body holds bytes that are not
    ///         UTF-8.
    pub fn read_to_string_max(&self, max: usize) -> Result<String> {
        let mut body = self.read_to_vec_max(max)?;
        if let Err(e) = core::str::from_utf8(&body) {
            // `error_len() == None`: the bytes end inside a character.
            if e.error_len().is_some() {
                return Err(Error::Generic);
            }
            body.truncate(e.valid_up_to());
        }
        String::from_utf8(body).map_err(|_| Error::Generic)
    }

    /// \brief Read at most `max` bytes of the response body as raw bytes; a
    ///        longer body is cut at `max` bytes.
    /// \return The body bytes, or `Err` on network failure.
    pub fn read_to_vec_max(&self, max: usize) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(self.content_length().min(max));
        let mut buf = [0u8; READ_CHUNK];
        while out.len() < max {
            let want = buf.len().min(max - out.len());
            let n = self.read_chunk(&mut buf[..want])?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        Ok(out)
    }

    /// \brief Read the next piece of the response body into `buf`.
    /// \param buf Destination; at most `buf.len()` bytes are written.
    /// \return The number of bytes read; `Ok(0)` marks the end of the body.
    ///         `Err` on network failure.
    pub fn read_chunk(&self, buf: &mut [u8]) -> Result<usize> {
        let n = unsafe { ffi::host_http_read_chunk(self.handle, buf.as_mut_ptr(), buf.len()) };
        if n < 0 {
            return Err(Error::from_code(n));
        }
        Ok(n as usize)
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        unsafe {
            ffi::host_http_close(self.handle);
        }
    }
}

/// \brief Open `url` in the badge browser, which takes over the screen and
///        loads it. Requires the `http` capability. Works only for the
///        foreground plugin of an unlocked badge.
/// \param url Target URL (UTF-8).
/// \return `Ok(())` once the browser opens, `Err(Error::InvalidArg)` for an
///         empty URL or one with a NUL byte, `Err(Error::NoCapability)`
///         without `http`, `Err(Error::NotSupported)` when the firmware has no
///         browser, `Err(Error::Busy)` for a background plugin or a locked
///         badge.
pub fn open_in_browser(url: &str) -> Result<()> {
    let u = cstring(url)?;
    check(unsafe { ffi::host_browser_open(u.as_ptr()) })
}
