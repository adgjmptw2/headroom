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

/// The key from OpenCode's login: `auth.json`'s `opencode-go` entry, or (OpenCode 2.x) `opencode.db`.
fn key(auth: &Path) -> Result<String, String> {
    if auth.extension().is_some_and(|e| e.eq_ignore_ascii_case("db")) {
        return db_key(auth, time::now_ms());
    }
    let text = std::fs::read_to_string(auth).map_err(|e| format!("OpenCode 로그인 파일을 못 읽음 ({:?})", e.kind()))?;
    let v: Value = serde_json::from_str(&text).map_err(|_| "OpenCode 로그인 파일 형식이 다름".to_owned())?;
    v.pointer("/opencode-go/key")
        .and_then(Value::as_str)
        .and_then(clean)
        .ok_or_else(|| "OpenCode Go 키 없음 — `opencode auth login`으로 Go에 로그인".to_owned())
}

fn clean(k: &str) -> Option<String> {
    let k = k.trim();
    (!k.is_empty() && k.is_ascii() && !k.contains(['\r', '\n'])).then(|| k.to_owned())
}

/// OpenCode 2.x: the active `credential` row of `opencode.db` (opened read-only), `opencode-go` before `opencode`.
/// An API-key login gives its `key`; an OpenCode account login (OAuth) its `access` token while it has not expired
/// (OpenCode renews it the next time it runs).
fn db_key(db: &Path, now_ms: i64) -> Result<String, String> {
    use rusqlite::{Connection, OpenFlags};
    let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|_| "OpenCode 로그인 DB를 못 엶".to_owned())?;
    let _ = c.busy_timeout(std::time::Duration::from_secs(2));
    let mut s = c
        .prepare(
            "select value from credential where integration_id in ('opencode-go', 'opencode') and coalesce(active, 1) = 1 \
             order by integration_id = 'opencode-go' desc, time_updated desc",
        )
        .map_err(|_| "OpenCode 로그인 DB 형식이 다름".to_owned())?;
    let values: Vec<String> = s
        .query_map([], |r| r.get(0))
        .map_err(|_| "OpenCode 로그인 DB를 못 읽음".to_owned())?
        .filter_map(Result::ok)
        .collect();
    let mut expired = false;
    for text in values {
        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
        match v.get("type").and_then(Value::as_str) {
            Some("api") => {
                if let Some(k) = v.get("key").and_then(Value::as_str).and_then(clean) {
                    return Ok(k);
                }
            }
            Some("oauth") => {
                if v.get("expires").and_then(Value::as_i64).is_some_and(|e| e <= now_ms) {
                    expired = true;
                    continue;
                }
                if let Some(k) = v.get("access").and_then(Value::as_str).and_then(clean) {
                    return Ok(k);
                }
            }
            _ => {}
        }
    }
    Err(if expired {
        "OpenCode 로그인 만료 — `opencode`를 한 번 실행하면 갱신됨".to_owned()
    } else {
        "OpenCode 로그인 없음 — `opencode auth login`으로 로그인".to_owned()
    })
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

fn get(key: &str) -> Result<(u32, Vec<u8>), String> {
    crate::net::https("OpenCode", HOST, "GET", PATH, key, None, MAX_BODY)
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
    fn key_from_opencode_2_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("opencode.db");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "create table credential (id text primary key, integration_id text, label text not null, value text not null, \
             connector_id text, method_id text, active integer, time_created integer not null, time_updated integer not null);",
        )
        .unwrap();
        let add = |id: &str, integ: &str, value: &str, active: i64, t: i64| {
            c.execute(
                "insert into credential values (?1, ?2, 'x', ?3, null, null, ?4, 0, ?5)",
                rusqlite::params![id, integ, value, active, t],
            )
            .unwrap();
        };
        assert!(db_key(&db, NOW).unwrap_err().contains("로그인 없음"));
        add("a", "opencode", &format!(r#"{{"type":"oauth","access":"old","refresh":"r","expires":{}}}"#, NOW - 1), 1, 1);
        assert!(db_key(&db, NOW).unwrap_err().contains("만료"), "an expired token is not sent");
        add("b", "opencode", &format!(r#"{{"type":"oauth","access":"tok","refresh":"r","expires":{}}}"#, NOW + 1), 1, 2);
        assert_eq!(db_key(&db, NOW).unwrap(), "tok");
        add("c", "opencode-go", r#"{"type":"api","key":"gokey"}"#, 0, 3);
        assert_eq!(db_key(&db, NOW).unwrap(), "tok", "an inactive login is skipped");
        add("d", "opencode-go", r#"{"type":"api","key":"gokey2"}"#, 1, 4);
        assert_eq!(db_key(&db, NOW).unwrap(), "gokey2", "a Go key comes first");
        drop(c);
        assert_eq!(key(&db).unwrap(), "gokey2", "a .db path is read as the database");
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
