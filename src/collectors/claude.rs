//! Claude Code: the status line command's stdin JSON (documented at code.claude.com/docs/en/statusline):
//! `rate_limits.five_hour` / `rate_limits.seven_day` with `used_percentage` (0–100) and `resets_at` (epoch s).
//! Present for Pro/Max after the first answer in a session; each window may be missing.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::identity::{self, Login};
use crate::model::{FIVE_HOUR, Sample, Vendor, WEEKLY, percent};
use crate::store::{FileStamp, State};

/// Who Claude folder `dir` (id `folder`) is logged in as now, from its `.claude.json` — read again only when the file
/// changed since last time (its size and change time stay in the state). Returns whether the state changed.
pub fn login(state: &mut State, dir: &Path, folder: &str) -> (Option<Login>, bool) {
    let path = identity::claude_json_path(dir);
    let cached = state.claude_json.get(folder).cloned();
    let Ok(meta) = fs::metadata(&path) else {
        // no file: nobody is logged in there
        let changed = cached.is_some();
        state.claude_json.remove(folder);
        return (None, changed);
    };
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64);
    if let Some(c) = &cached
        && c.size == meta.len()
        && c.modified_ms == modified_ms
    {
        return (c.login.clone(), false);
    }
    // a file being written or held by another program says nothing new: keep who it was, try again next time
    let Ok(bytes) = fs::read(&path) else {
        return (cached.and_then(|c| c.login), false);
    };
    let Ok(login) = identity::claude_login(&bytes) else {
        return (cached.and_then(|c| c.login), false);
    };
    state.claude_json.insert(
        folder.to_owned(),
        FileStamp {
            size: meta.len(),
            modified_ms,
            login: login.clone(),
        },
    );
    (login, true)
}

pub fn parse_statusline(input: &[u8], account: &str, now_ms: i64) -> Vec<Sample> {
    let Ok(v) = serde_json::from_slice::<Value>(input) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, window) in [("five_hour", FIVE_HOUR), ("seven_day", WEEKLY)] {
        let w = &v["rate_limits"][key];
        let Some(used) = w
            .get("used_percentage")
            .and_then(Value::as_f64)
            .filter(|f| f.is_finite())
        else {
            continue;
        };
        let resets_at = w
            .get("resets_at")
            .and_then(|r| r.as_i64().or_else(|| r.as_f64().map(|f| f as i64)));
        out.push(Sample {
            t: now_ms,
            vendor: Vendor::Claude,
            account: account.to_owned(),
            window: window.to_owned(),
            group: None,
            used_percent: percent(used),
            resets_at,
            source: "statusline".to_owned(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/claude-statusline.json");

    #[test]
    fn reads_both_windows() {
        let s = parse_statusline(FIXTURE, "c:\\users\\me\\.claude", 1_000);
        let got: Vec<_> = s
            .iter()
            .map(|x| (x.window.as_str(), x.used_percent, x.resets_at))
            .collect();
        assert_eq!(
            got,
            [
                ("five_hour", 32.4, Some(1_796_500_000)),
                ("weekly", 61.0, Some(1_796_900_000))
            ]
        );
    }

    #[test]
    fn the_login_is_read_again_only_when_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        let mut st = State::default();
        assert_eq!(login(&mut st, dir.path(), "f"), (None, false), "no file");
        std::fs::write(
            &file,
            br#"{"oauthAccount":{"accountUuid":"u-1","emailAddress":"one@x.com"}}"#,
        )
        .unwrap();
        let (a, changed) = login(&mut st, dir.path(), "f");
        assert!(changed && a.as_ref().unwrap().label == "o…@x.com");
        assert_eq!(
            login(&mut st, dir.path(), "f"),
            (a.clone(), false),
            "unchanged file: from the state"
        );
        // switched with /login: a longer file, so the stamp differs even within the same clock tick
        std::fs::write(
            &file,
            br#"{"oauthAccount":{"accountUuid":"u-22","emailAddress":"two.b@x.com"}}"#,
        )
        .unwrap();
        let (b, changed) = login(&mut st, dir.path(), "f");
        assert!(changed && b.unwrap().id != a.as_ref().unwrap().id);
        // half written: keeps the last one it knew
        std::fs::write(&file, br#"{"oauthAccount":"#).unwrap();
        assert!(login(&mut st, dir.path(), "f").0.is_some());
        std::fs::write(&file, br#"{"numStartups":1}"#).unwrap();
        assert_eq!(login(&mut st, dir.path(), "f").0, None, "logged out");
    }

    #[test]
    fn missing_limits_give_nothing() {
        assert!(parse_statusline(br#"{"model":{"id":"x"}}"#, "a", 0).is_empty());
        assert!(parse_statusline(br#"{"rate_limits":{"seven_day":{"used_percentage":5}}}"#, "a", 0).len() == 1);
        assert!(parse_statusline(b"not json", "a", 0).is_empty());
    }
}
