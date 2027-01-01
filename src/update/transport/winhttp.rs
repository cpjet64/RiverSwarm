use std::ffi::c_void;
use std::io::{self, Read};
use std::mem::size_of;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Networking::WinHttp::*;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn network_error(stage: &str) -> String {
    format!("{stage} failed: {}", io::Error::last_os_error())
}

fn success(result: i32, stage: &str) -> Result<(), String> {
    if result == 0 {
        Err(network_error(stage))
    } else {
        Ok(())
    }
}

struct Handle(*mut c_void);

impl Handle {
    fn take(raw: *mut c_void, stage: &str) -> Result<Self, String> {
        if raw.is_null() {
            Err(network_error(stage))
        } else {
            Ok(Self(raw))
        }
    }

    fn option(&self, key: u32, value: u32) -> Result<(), String> {
        success(
            unsafe {
                WinHttpSetOption(
                    self.0,
                    key,
                    (&raw const value).cast(),
                    size_of::<u32>() as u32,
                )
            },
            "Configuring update HTTP policy",
        )
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

pub(super) struct Response {
    // WinHTTP handles are closed from child to parent in declaration order.
    request: Handle,
    _connection: Handle,
    _session: Handle,
}

impl Response {
    pub(super) fn get(host: &str, path: &str, accept: &str) -> Result<Self, String> {
        let agent = wide(concat!("RiverSwarm-Updater/", env!("CARGO_PKG_VERSION")));
        let session = Handle::take(
            unsafe {
                WinHttpOpen(
                    agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    null(),
                    null(),
                    0,
                )
            },
            "Opening the update HTTP session",
        )?;
        success(
            unsafe { WinHttpSetTimeouts(session.0, 5_000, 8_000, 10_000, 15_000) },
            "Configuring update timeouts",
        )?;
        session.option(WINHTTP_OPTION_CONNECT_RETRIES, 1)?;
        session.option(WINHTTP_OPTION_MAX_RESPONSE_HEADER_SIZE, 32 * 1024)?;
        let host = wide(host);
        let connection = Handle::take(
            unsafe { WinHttpConnect(session.0, host.as_ptr(), 443, 0) },
            "Connecting to GitHub",
        )?;
        let object = wide(path);
        let media_type = wide(accept);
        let types = [media_type.as_ptr(), null()];
        let request = Handle::take(
            unsafe {
                WinHttpOpenRequest(
                    connection.0,
                    null(),
                    object.as_ptr(),
                    null(),
                    null(),
                    types.as_ptr(),
                    WINHTTP_FLAG_SECURE | WINHTTP_FLAG_ESCAPE_DISABLE,
                )
            },
            "Opening a GitHub request",
        )?;
        request.option(
            WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS,
        )?;
        request.option(
            WINHTTP_OPTION_AUTOLOGON_POLICY,
            WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
        )?;
        let headers = wide("Accept-Encoding: identity\r\n");
        success(
            unsafe {
                WinHttpSendRequest(
                    request.0,
                    headers.as_ptr(),
                    (headers.len() - 1) as u32,
                    null(),
                    0,
                    0,
                    0,
                )
            },
            "Sending a GitHub request",
        )?;
        success(
            unsafe { WinHttpReceiveResponse(request.0, null_mut()) },
            "Receiving a GitHub response",
        )?;
        Ok(Self {
            request,
            _connection: connection,
            _session: session,
        })
    }

    pub(super) fn status(&self) -> Result<u32, String> {
        let mut status = 0u32;
        let mut len = size_of::<u32>() as u32;
        success(
            unsafe {
                WinHttpQueryHeaders(
                    self.request.0,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    null(),
                    (&raw mut status).cast(),
                    &mut len,
                    null_mut(),
                )
            },
            "Reading GitHub response status",
        )?;
        Ok(status)
    }

    fn header(&self, key: u32) -> Result<Option<String>, String> {
        let mut buffer = [0u16; 16_385];
        let mut size = std::mem::size_of_val(&buffer) as u32;
        let result = unsafe {
            WinHttpQueryHeaders(
                self.request.0,
                key,
                null(),
                buffer.as_mut_ptr().cast(),
                &mut size,
                null_mut(),
            )
        };
        if result == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_WINHTTP_HEADER_NOT_FOUND as i32) {
                return Ok(None);
            }
            return Err(format!("Could not read a GitHub response header: {err}"));
        }
        let value = buffer
            .get(..size as usize / 2)
            .ok_or("GitHub response header is too large.")?;
        String::from_utf16(value)
            .map(Some)
            .map_err(|_| "Invalid GitHub response header.".into())
    }

    pub(super) fn length(&self) -> Result<Option<u64>, String> {
        self.header(WINHTTP_QUERY_CONTENT_LENGTH)?
            .map(|text| {
                if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) {
                    return Err("Invalid GitHub response length.".into());
                }
                text.parse()
                    .map_err(|_| "Invalid GitHub response length.".into())
            })
            .transpose()
    }

    pub(super) fn location(&self) -> Result<String, String> {
        self.header(WINHTTP_QUERY_LOCATION)?
            .ok_or_else(|| "Missing GitHub redirect location.".into())
    }
}

impl Read for Response {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let mut count = 0u32;
        let size = output.len().min(u32::MAX as usize) as u32;
        if unsafe { WinHttpReadData(self.request.0, output.as_mut_ptr().cast(), size, &mut count) }
            == 0
        {
            Err(io::Error::last_os_error())
        } else {
            Ok(count as usize)
        }
    }
}
