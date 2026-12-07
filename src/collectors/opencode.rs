//! OpenCode Go: its official usage endpoint, `GET https://opencode.ai/inference/go/v1/usage` with the Go key
//! (<https://opencode.ai/docs/go>, "Usage"). The answer has one meter per limit — `rolling` (the 5-hour window),
//! `weekly` and `monthly` — each with `percent` (0–100), `resetsAt` (ISO 8601) and `status` (`ok`, `rate-limited`).
//!
//! The key is the `opencode-go` entry of OpenCode's own login file. It is read right before the request, sent only to
//! opencode.ai over HTTPS, and never printed, logged or stored; no error message contains it.

use std::path::Path;

use serde_json::Value;

use crate::config::OPENCODE_ID;
use crate::model::{FIVE_HOUR, MONTHLY, Sample, Vendor, WEEKLY, percent};
use crate::store::State;
use crate::time;

/// The tray reads every two minutes; a little less here so timer jitter never skips a turn.
pub const COOLDOWN_MS: i64 = 100 * 1000;
/// After a failure (no key, no network, no subscription), ask less often.
pub const FAIL_BACKOFF_MS: i64 = 5 * 60 * 1000;
/// "Read now" still waits this long after the last request.
pub const FORCE_GAP_MS: i64 = 10 * 1000;
const HOST: &str = "opencode.ai";
const PATH: &str = "/inference/go/v1/usage";
/// Bigger answers are not a usage answer.
const MAX_BODY: usize = 64 * 1024;

pub fn due(state: &State, now_ms: i64, force: bool) -> bool {
    let wait = if force {
        FORCE_GAP_MS
    } else if state.opencode_error.is_some() {
        FAIL_BACKOFF_MS
    } else {
        COOLDOWN_MS
    };
    // a stamp in the future (the clock moved back) does not block forever
    state.opencode_asked.is_none_or(|t| now_ms - t >= wait || t > now_ms)
}

/// Asks the usage endpoint; samples stamped `now_ms`.
pub fn read(auth: &Path, now_ms: i64) -> Result<Vec<Sample>, String> {
    let key = key(auth)?;
    let (status, body) = get(&key)?;
    let result = match status {
        200 => parse(&body, now_ms),
        401 => Err("OpenCode가 Go 키를 받지 않음 (401) — `opencode auth login`으로 다시 로그인".to_owned()),
        // the server's reason, unless it repeats the key
        403 => Err(format!("OpenCode Go 사용 불가 (403): {}", server_message(&body, &key))),
        code => Err(format!("OpenCode 응답 {code}")),
    };
    drop(key);
    result
}

/// The `opencode-go` key from OpenCode's login file.
fn key(auth: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(auth).map_err(|e| format!("OpenCode 로그인 파일을 못 읽음 ({:?})", e.kind()))?;
    let v: Value = serde_json::from_str(&text).map_err(|_| "OpenCode 로그인 파일 형식이 다름".to_owned())?;
    v.pointer("/opencode-go/key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|k| !k.is_empty() && k.is_ascii() && !k.contains(['\r', '\n']))
        .map(str::to_owned)
        .ok_or_else(|| "OpenCode Go 키 없음 — `opencode auth login`으로 Go에 로그인".to_owned())
}

/// The error message OpenCode sent (`{"error": {"message": …}}`), cut short; dropped if it contains the key.
fn server_message(body: &[u8], key: &str) -> String {
    let msg = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    if msg.is_empty() || msg.contains(key) {
        return "이유 없음".to_owned();
    }
    msg.chars().take(120).collect()
}

pub fn parse(bytes: &[u8], now_ms: i64) -> Result<Vec<Sample>, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| "OpenCode 응답이 JSON이 아님".to_owned())?;
    let usage = v.get("usage").ok_or("OpenCode 응답에 usage가 없음")?;
    let mut out = Vec::new();
    for (meter, window) in [("rolling", FIVE_HOUR), ("weekly", WEEKLY), ("monthly", MONTHLY)] {
        let Some(m) = usage.get(meter) else { continue };
        let Some(p) = m.get("percent").and_then(Value::as_f64) else {
            continue;
        };
        let limited = m.get("status").and_then(Value::as_str) == Some("rate-limited");
        out.push(Sample {
            t: now_ms,
            vendor: Vendor::OpenCode,
            account: OPENCODE_ID.to_owned(),
            window: window.to_owned(),
            group: None,
            // a used-up limit is full even if the percent was rounded down
            used_percent: if limited { 100.0 } else { percent(p) },
            resets_at: m
                .get("resetsAt")
                .and_then(Value::as_str)
                .and_then(time::parse_rfc3339_ms)
                .map(|ms| ms / 1000),
            source: "opencode-usage".to_owned(),
        });
    }
    if out.is_empty() {
        return Err("OpenCode 응답에 한도 값이 없음".to_owned());
    }
    Ok(out)
}

/// One HTTPS GET with WinHTTP (system proxy settings, 15 s limits). Returns the status code and the body.
#[cfg(windows)]
fn get(key: &str) -> Result<(u32, Vec<u8>), String> {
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
    let fail = |what: &str| {
        format!(
            "OpenCode에 연결 못 함 ({what}, 오류 {})",
            std::io::Error::last_os_error()
        )
    };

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
        let host = wide(HOST);
        let connect = Handle(WinHttpConnect(session.0, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if connect.0.is_null() {
            return Err(fail("connect"));
        }
        let (verb, path) = (wide("GET"), wide(PATH));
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
        // the key goes to opencode.ai only: a redirect is an answer, not somewhere to send it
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
        let mut headers: Vec<u16> = format!("Authorization: Bearer {key}\r\nAccept: application/json\r\n")
            .encode_utf16()
            .chain([0])
            .collect();
        let sent = WinHttpSendRequest(request.0, headers.as_ptr(), u32::MAX, null(), 0, 0, 0) != 0;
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
        let mut body = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut read = 0u32;
            if WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read) == 0 {
                return Err(fail("read"));
            }
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > MAX_BODY {
                return Err("OpenCode 응답이 너무 큼".to_owned());
            }
        }
        Ok((status, body))
    }
}

#[cfg(not(windows))]
fn get(_key: &str) -> Result<(u32, Vec<u8>), String> {
    Err("OpenCode 사용량은 Windows에서만 읽음".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_000_000_000;

    #[test]
    fn reads_the_three_meters() {
        let body = br#"{"usage":{
            "rolling":{"status":"ok","percent":30,"resetsAt":"2026-11-21T15:00:00.000Z"},
            "weekly":{"status":"rate-limited","percent":99,"resetsAt":"2026-11-23T00:00:00.000Z"},
            "monthly":{"status":"ok","percent":50,"resetsAt":"2026-12-01T00:00:00.000Z"}}}"#;
        let s = parse(body, NOW).unwrap();
        let got: Vec<(&str, f64)> = s.iter().map(|x| (x.window.as_str(), x.used_percent)).collect();
        assert_eq!(got, [(FIVE_HOUR, 30.0), (WEEKLY, 100.0), (MONTHLY, 50.0)]);
        assert_eq!(
            s[0].resets_at,
            Some(time::parse_rfc3339_ms("2026-11-21T15:00:00Z").unwrap() / 1000)
        );
        assert!(
            s.iter()
                .all(|x| x.vendor == Vendor::OpenCode && x.account == OPENCODE_ID && x.t == NOW)
        );
        assert!(parse(b"{\"usage\":{}}", NOW).is_err());
        assert!(parse(b"<html>", NOW).is_err());
    }

    #[test]
    fn key_comes_only_from_the_go_entry_and_errors_never_show_it() {
        let dir = tempfile::tempdir().unwrap();
        let auth = dir.path().join("auth.json");
        std::fs::write(
            &auth,
            r#"{"other":{"type":"api","key":"sk-other"},"opencode-go":{"type":"api","key":" sk-go "}}"#,
        )
        .unwrap();
        assert_eq!(key(&auth).unwrap(), "sk-go");
        std::fs::write(&auth, r#"{"other":{"type":"api","key":"sk-other"}}"#).unwrap();
        let e = key(&auth).unwrap_err();
        assert!(!e.contains("sk-"), "{e}");
        let body =
            br#"{"type":"error","error":{"type":"EntitlementError","message":"OpenCode Go subscription required."}}"#;
        assert!(server_message(body, "sk-go").contains("subscription"));
        let echo = br#"{"error":{"message":"Invalid key sk-go"}}"#;
        assert!(!server_message(echo, "sk-go").contains("sk-go"));
    }

    #[test]
    fn asks_every_couple_of_minutes_and_backs_off_after_failures() {
        let mut st = State::default();
        assert!(due(&st, NOW, false));
        st.opencode_asked = Some(NOW);
        assert!(!due(&st, NOW + 60_000, false));
        assert!(due(&st, NOW + COOLDOWN_MS, false));
        assert!(!due(&st, NOW + 5_000, true) && due(&st, NOW + FORCE_GAP_MS, true));
        st.opencode_error = Some("x".into());
        assert!(!due(&st, NOW + COOLDOWN_MS, false) && due(&st, NOW + FAIL_BACKOFF_MS, false));
        assert!(due(&st, NOW - 1000, false), "a clock moved back does not block");
    }
}
