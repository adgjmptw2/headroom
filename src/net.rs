//! One HTTPS request through WinHTTP (no HTTP crate): OpenCode's usage meter and, when asked for, Jev.

/// One HTTPS request with WinHTTP (system proxy settings, 15 s limits) to `host`, with the key as a bearer token and
/// `body` as JSON. A redirect is answered, never followed (the key goes to `host` only). Returns the status code and
/// the body (at most `max_body` bytes). `who` names the service in errors.
#[cfg(windows)]
pub fn https(
    who: &str,
    host: &str,
    verb: &str,
    path: &str,
    key: &str,
    body: Option<&[u8]>,
    max_body: usize,
) -> Result<(u32, Vec<u8>), String> {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Networking::WinHttp::{
        INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
        WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
        WinHttpSetTimeouts,
    };

    /// Closes a WinHTTP handle when dropped.
    struct Handle(*mut c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: a handle WinHTTP gave us, closed once.
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    let fail = |what: &str| format!("{who}에 연결 못 함 ({what}, 오류 {})", std::io::Error::last_os_error());

    let agent = wide(concat!("Headroom/", env!("CARGO_PKG_VERSION")));
    // SAFETY: each call gets live, NUL-terminated strings and handles opened just before; handles close on drop.
    unsafe {
        let session = Handle(WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ));
        if session.0.is_null() {
            return Err(fail("open"));
        }
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 10_000, 15_000);
        let host = wide(host);
        let connect = Handle(WinHttpConnect(session.0, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if connect.0.is_null() {
            return Err(fail("connect"));
        }
        let (verb, path) = (wide(verb), wide(path));
        let request = Handle(WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err(fail("request"));
        }
        // the key goes to this host only: a redirect is an answer, not somewhere to send it
        let never: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        if WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&never as *const u32).cast(),
            size_of::<u32>() as u32,
        ) == 0
        {
            return Err(fail("redirect policy"));
        }
        let content = if body.is_some() {
            "Content-Type: application/json\r\n"
        } else {
            ""
        };
        // built piece by piece in UTF-16 only, so no plain copy of the key is left behind
        let mut headers: Vec<u16> = "Authorization: Bearer "
            .encode_utf16()
            .chain(key.encode_utf16())
            .chain("\r\nAccept: application/json\r\n".encode_utf16())
            .chain(content.encode_utf16())
            .chain([0])
            .collect();
        let data = body.unwrap_or_default();
        let sent = WinHttpSendRequest(
            request.0,
            headers.as_ptr(),
            u32::MAX,
            data.as_ptr().cast(),
            data.len() as u32,
            data.len() as u32,
            0,
        ) != 0;
        // the key does not stay in our memory longer than needed
        headers.iter_mut().for_each(|c| *c = 0);
        if !sent {
            return Err(fail("send"));
        }
        if WinHttpReceiveResponse(request.0, null_mut()) == 0 {
            return Err(fail("receive"));
        }
        let (mut status, mut len) = (0u32, 4u32);
        if WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut status as *mut u32).cast(),
            &mut len,
            null_mut(),
        ) == 0
        {
            return Err(fail("status"));
        }
        let mut out = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut read = 0u32;
            if WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read) == 0 {
                return Err(fail("read"));
            }
            if read == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..read as usize]);
            if out.len() > max_body {
                return Err(format!("{who} 응답이 너무 큼"));
            }
        }
        Ok((status, out))
    }
}

#[cfg(not(windows))]
pub fn https(
    who: &str,
    _host: &str,
    _verb: &str,
    _path: &str,
    _key: &str,
    _body: Option<&[u8]>,
    _max_body: usize,
) -> Result<(u32, Vec<u8>), String> {
    Err(format!("{who}: Windows에서만 됨"))
}
