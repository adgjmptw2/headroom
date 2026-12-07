//! Codex: `rate_limits` events in `$CODEX_HOME/sessions/**/rollout-*.jsonl`.
//! `primary` is the 5-hour window and `secondary` the weekly one, each with `used_percent`, `window_minutes` and
//! `resets_at` (epoch s). Only the newest files' tails are read.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::model::{Sample, Vendor, percent, window_key};
use crate::time;

pub const MAX_FILES: usize = 8;
pub const TAIL_BYTES: u64 = 256 * 1024;

/// Readings newer than `since_ms`, oldest first.
pub fn scan(home: &Path, account: &str, since_ms: i64) -> Vec<Sample> {
    let mut files = Vec::new();
    walk(&home.join("sessions"), 0, &mut files);
    files.sort_by_key(|f| std::cmp::Reverse(f.1));
    let mut out = Vec::new();
    // Modification times only pick the newest files; the event time decides what is new (a file's time can lag
    // behind the events in it).
    for (path, _) in files.into_iter().take(MAX_FILES) {
        if let Ok(text) = read_tail(&path, TAIL_BYTES) {
            out.extend(parse_lines(&text, account).into_iter().filter(|s| s.t > since_ms));
        }
    }
    out.sort_by_key(|s| s.t);
    out
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<(PathBuf, i64)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            if depth < 4 {
                walk(&path, depth + 1, out);
            }
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("rollout-") && name.ends_with(".jsonl") {
            // The directory listing's time is stale for a file Codex still has open; ask the file itself.
            let mtime = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            out.push((path, mtime));
        }
    }
}

/// The last `max` bytes, starting at a whole line.
fn read_tail(path: &Path, max: u64) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let cut = len > max;
    if cut {
        f.seek(SeekFrom::Start(len - max))?;
    }
    let mut buf = Vec::new();
    f.take(max).read_to_end(&mut buf)?;
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if cut {
        text = text
            .split_once('\n')
            .map(|(_, rest)| rest.to_owned())
            .unwrap_or_default();
    }
    Ok(text)
}

pub fn parse_lines(text: &str, account: &str) -> Vec<Sample> {
    let mut out = Vec::new();
    for line in text.lines() {
        if !line.contains("\"rate_limits\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(t) = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(time::parse_rfc3339_ms)
        else {
            continue;
        };
        let Some(rl) = v
            .pointer("/payload/rate_limits")
            .filter(|r| r.is_object())
            .or_else(|| find_key(&v, "rate_limits"))
        else {
            continue;
        };
        // `base_model_inference` and other ids are not the plan limit (always 0 %).
        if rl
            .get("limit_id")
            .and_then(Value::as_str)
            .is_some_and(|id| id != "codex")
        {
            continue;
        }
        for slot in ["primary", "secondary"] {
            let w = &rl[slot];
            let Some(used) = w.get("used_percent").and_then(Value::as_f64).filter(|f| f.is_finite()) else {
                continue;
            };
            let resets_at = w
                .get("resets_at")
                .and_then(Value::as_i64)
                .or_else(|| w.get("resets_in_seconds").and_then(Value::as_i64).map(|r| t / 1000 + r));
            out.push(Sample {
                t,
                vendor: Vendor::Codex,
                account: account.to_owned(),
                window: window_key(w.get("window_minutes").and_then(Value::as_u64)),
                group: None,
                used_percent: percent(used),
                resets_at,
                source: "rollout".to_owned(),
            });
        }
    }
    out
}

fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m
            .get(key)
            .filter(|x| x.is_object())
            .or_else(|| m.values().find_map(|x| find_key(x, key))),
        Value::Array(a) => a.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../tests/fixtures/codex-rollout.jsonl");

    #[test]
    fn reads_plan_windows_only() {
        let s = parse_lines(FIXTURE, "acc");
        let got: Vec<_> = s
            .iter()
            .map(|x| (x.window.as_str(), x.used_percent, x.resets_at))
            .collect();
        let legacy = time::parse_rfc3339_ms("2026-12-03T13:20:00Z").unwrap() / 1000 + 3600;
        assert_eq!(
            got,
            [
                ("five_hour", 85.0, Some(1_796_484_242)),
                ("weekly", 37.0, Some(1_796_888_534)),
                ("five_hour", 86.0, Some(1_796_484_242)),
                ("weekly", 37.0, Some(1_796_888_534)),
                // old log shape: resets_in_seconds from the event time
                ("five_hour", 12.5, Some(legacy)),
            ]
        );
        assert!(s.iter().all(|x| x.account == "acc" && x.source == "rollout"));
    }

    #[test]
    fn scan_reads_newest_files_after_cursor() {
        let tmp = tempfile::tempdir().unwrap();
        let day = tmp.path().join("sessions").join("2026").join("12").join("05");
        std::fs::create_dir_all(&day).unwrap();
        // a cut-off first line must not break parsing of the tail
        let big = format!("{}\n{FIXTURE}", "x".repeat(300 * 1024));
        std::fs::write(day.join("rollout-2026-12-05T21-56-43-a.jsonl"), big).unwrap();
        std::fs::write(day.join("notes.jsonl"), FIXTURE).unwrap();
        let all = scan(tmp.path(), "acc", 0);
        assert_eq!(all.len(), 5);
        assert!(all.windows(2).all(|w| w[0].t <= w[1].t));
        let cursor = all.iter().map(|s| s.t).max().unwrap();
        assert!(scan(tmp.path(), "acc", cursor).is_empty());
    }
}
