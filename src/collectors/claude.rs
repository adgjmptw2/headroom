//! Claude Code: the status line command's stdin JSON (documented at code.claude.com/docs/en/statusline):
//! `rate_limits.five_hour` / `rate_limits.seven_day` with `used_percentage` (0–100) and `resets_at` (epoch s).
//! Present for Pro/Max after the first answer in a session; each window may be missing.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::identity::{self, Login};
use crate::model::{FIVE_HOUR, Sample, Vendor, WEEKLY, percent};
use crate::store::{FileStamp, Latest, State};

/// Whose readings these are, when not `current`'s (the login the folder says now): a Claude Code session that has not
/// asked anything since `/login` still shows the limits of the account it had. Its reset times tell — but Claude
/// rounds them, so two accounts can share one: `current` wins a tie, and another login is chosen only when both windows'
/// reset times are its own and no other login's. `None`: `current`'s.
pub fn owner(latest: &Latest, state: &State, scope: &str, samples: &[Sample], current: &str) -> Option<String> {
    let timed: Vec<&Sample> = samples.iter().filter(|s| s.resets_at.is_some()).collect();
    let fits = |id: &str| {
        timed.iter().all(|s| {
            latest
                .samples
                .get(&format!("claude|{id}||{}", s.window))
                .is_some_and(|p| p.resets_at == s.resets_at)
        })
    };
    if timed.len() < 2 || fits(current) {
        return None;
    }
    let mut others = state
        .logins
        .iter()
        .filter(|(_, m)| m.vendor == Vendor::Claude && m.seen_at(scope))
        .filter_map(|(k, _)| k.split_once('|').map(|(_, id)| id))
        .filter(|id| *id != current && fits(id));
    let one = others.next()?;
    others.next().is_none().then(|| one.to_owned())
}

/// Who Claude folder `dir` (id `folder`) is logged in as now, from its `.claude.json` — read again only when the file
/// changed since last time (its size and change time stay in the state). Returns whether the state changed.
pub fn login(state: &mut State, dir: &Path, folder: &str) -> (Option<Login>, bool) {
    let path = identity::claude_json_path(dir);
    let cached = state.claude_json.get(folder).cloned();
    let meta = match fs::metadata(&path) {
        Ok(m) => m,
        // no file: nobody is logged in there
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let changed = cached.is_some();
            state.claude_json.remove(folder);
            return (None, changed);
        }
        // held by another program for a moment: keep who it was, try again next time
        Err(_) => return (cached.and_then(|c| c.login), false),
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
    fn a_session_still_showing_the_old_account_is_told_by_its_reset_times() {
        use crate::store::LoginMeta;
        let scope = "claude|c:\\u\\.claude";
        let mut st = State::default();
        let mut latest = Latest::default();
        for (id, reset5, reset7) in [("id:old", 1_000, 9_000), ("id:new", 2_000, 8_000)] {
            st.logins.insert(
                format!("claude|{id}"),
                LoginMeta {
                    vendor: Vendor::Claude,
                    label: "x".into(),
                    scope: scope.into(),
                    scopes: Default::default(),
                    seen: 0,
                },
            );
            for (w, r) in [(FIVE_HOUR, reset5), (WEEKLY, reset7)] {
                let s = Sample {
                    t: 1,
                    vendor: Vendor::Claude,
                    account: id.into(),
                    window: w.into(),
                    group: None,
                    used_percent: 10.0,
                    resets_at: Some(r),
                    source: "statusline".into(),
                };
                latest.samples.insert(s.key(), s);
            }
        }
        let reading = |r5, r7| {
            parse_statusline(
            format!(r#"{{"rate_limits":{{"five_hour":{{"used_percentage":95,"resets_at":{r5}}},"seven_day":{{"used_percentage":63,"resets_at":{r7}}}}}}}"#).as_bytes(),
            "folder",
            5,
        )
        };
        assert_eq!(
            owner(&latest, &st, scope, &reading(1_000, 9_000), "id:new").as_deref(),
            Some("id:old")
        );
        assert_eq!(
            owner(&latest, &st, scope, &reading(2_000, 8_000), "id:new").as_deref(),
            None
        );
        assert_eq!(
            owner(&latest, &st, scope, &reading(3_000, 9_000), "id:new"),
            None,
            "a new window: the folder's login"
        );
        assert_eq!(
            owner(&latest, &st, "claude|d:\\other", &reading(1_000, 9_000), "id:new"),
            None,
            "another folder"
        );
        let no_weekly_reset = parse_statusline(
            br#"{"rate_limits":{"five_hour":{"used_percentage":80,"resets_at":1000},"seven_day":{"used_percentage":40}}}"#,
            "folder",
            5,
        );
        assert_eq!(no_weekly_reset.len(), 2);
        assert_eq!(
            owner(&latest, &st, scope, &no_weekly_reset, "id:new"),
            None,
            "one reset time alone could be another account's by chance"
        );
        // the login in use shares its reset times with another: it keeps its own readings
        assert_eq!(owner(&latest, &st, scope, &reading(1_000, 9_000), "id:old"), None);
        // signed out: still found by its reset times
        assert_eq!(
            owner(&latest, &st, scope, &reading(2_000, 8_000), crate::identity::SIGNED_OUT).as_deref(),
            Some("id:new")
        );
    }

    #[test]
    fn missing_limits_give_nothing() {
        assert!(parse_statusline(br#"{"model":{"id":"x"}}"#, "a", 0).is_empty());
        assert!(parse_statusline(br#"{"rate_limits":{"seven_day":{"used_percentage":5}}}"#, "a", 0).len() == 1);
        assert!(parse_statusline(b"not json", "a", 0).is_empty());
    }
}
