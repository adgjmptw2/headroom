//! Antigravity: `agy usage --json` (official subcommand; read-only, uses no quota, takes ~5 s).
//! `command.data.groups[].buckets[]` with `window` (`5h`, `weekly`), `remaining_fraction` and `reset_time`
//! (`1970-01-01T00:00:00Z` = the window has not started). One account: agy has no official account switch.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use crate::model::{Sample, Vendor, percent, window_key};
use crate::proc;
use crate::store::State;
use crate::time;

pub const COOLDOWN_MS: i64 = 5 * 60 * 1000;
pub const FAIL_BACKOFF_MS: i64 = 2 * 60 * 1000;
pub const TIMEOUT: Duration = Duration::from_secs(45);

pub fn due(state: &State, now_ms: i64) -> bool {
    state.agy_last_ok.is_none_or(|t| now_ms - t >= COOLDOWN_MS)
        && state.agy_last_fail.is_none_or(|t| now_ms - t >= FAIL_BACKOFF_MS)
        && !running(state, now_ms)
}

/// Another process started `agy usage` and has not finished (or timed out) yet.
pub fn running(state: &State, now_ms: i64) -> bool {
    state
        .agy_started
        .is_some_and(|t| now_ms - t < TIMEOUT.as_millis() as i64 + 5_000)
}

/// agy's own switch: without it, a run 15 min after the last update check spawns a background updater, and that
/// process opens a console window on the user's screen even though agy itself was started hidden. Only `true` turns
/// it off (`1` does not: checked against agy 1.5's log, "Auto-update disabled via environment variable").
const NO_AUTO_UPDATE: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(["usage", "--json"]).env(NO_AUTO_UPDATE, "true");
    cmd
}

/// Runs `agy usage --json`: its output and the process id it ran as (its log names it).
pub fn run(exe: &Path) -> Result<(Vec<u8>, u32), String> {
    let out = proc::run_hidden(&mut command(exe), None, TIMEOUT)?;
    if out.code != Some(0) {
        return Err(format!("agy usage exited with {:?}", out.code));
    }
    Ok((out.stdout, out.pid))
}

/// The readings in `agy usage --json` output, as `account`'s.
pub fn parse(bytes: &[u8], now_ms: i64, account: &str) -> Result<Vec<Sample>, String> {
    let v = payload(bytes).ok_or("agy usage did not print JSON")?;
    if let Some(status) = v
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| !s.eq_ignore_ascii_case("SUCCESS"))
    {
        return Err(format!("agy usage status {status}"));
    }
    let groups = v
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .ok_or("agy usage JSON has no groups")?;
    let mut out = Vec::new();
    for g in groups {
        let group = g
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        for b in g.get("buckets").and_then(Value::as_array).into_iter().flatten() {
            let Some(rem) = b
                .get("remaining_fraction")
                .and_then(Value::as_f64)
                .filter(|f| f.is_finite())
            else {
                continue;
            };
            let resets_at = b
                .get("reset_time")
                .and_then(Value::as_str)
                .and_then(time::parse_rfc3339_ms)
                .map(|ms| ms / 1000)
                .filter(|&s| s > 0);
            if resets_at.is_none() && rem >= 1.0 {
                continue; // window not started (e.g. "Claude and GPT models" never used)
            }
            out.push(Sample {
                t: now_ms,
                vendor: Vendor::Agy,
                account: account.to_owned(),
                window: window_key(window_minutes(b.get("window").and_then(Value::as_str))),
                group: group.map(str::to_owned),
                used_percent: percent((1.0 - rem) * 100.0),
                resets_at,
                source: "agy-usage".to_owned(),
            });
        }
    }
    Ok(out)
}

/// The whole output, or its last JSON line if something was printed before it.
fn payload(bytes: &[u8]) -> Option<Value> {
    if let Ok(v) = serde_json::from_slice::<Value>(bytes) {
        return Some(v);
    }
    std::str::from_utf8(bytes)
        .ok()?
        .lines()
        .rev()
        .map(str::trim)
        .filter(|l| l.starts_with('{'))
        .find_map(|l| serde_json::from_str(l).ok())
}

/// `5h` · `weekly` · `daily` · `<N>h` · `<N>d` · `<N>m` → minutes.
fn window_minutes(raw: Option<&str>) -> Option<u64> {
    let s = raw?.trim().to_ascii_lowercase();
    match s.as_str() {
        "weekly" => return Some(10_080),
        "daily" => return Some(1440),
        _ => {}
    }
    let unit = s.chars().last()?;
    let n: u64 = s[..s.len() - unit.len_utf8()].parse().ok().filter(|&n| n > 0)?;
    match unit {
        'h' => Some(n * 60),
        'd' => Some(n * 1440),
        'm' => Some(n),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/agy-usage.json");

    #[test]
    fn reads_started_windows() {
        let s = parse(FIXTURE, 5, "agy").unwrap();
        let got: Vec<_> = s
            .iter()
            .map(|x| (x.group.as_deref().unwrap(), x.window.as_str(), x.used_percent))
            .collect();
        assert_eq!(
            got,
            [("Gemini Models", "weekly", 26.27), ("Gemini Models", "five_hour", 2.01)]
        );
        assert!(
            s.iter()
                .all(|x| x.account == "agy" && x.resets_at.is_some() && x.t == 5)
        );
    }

    #[test]
    fn errors_and_noise() {
        assert!(parse(br#"{"status":"ERROR"}"#, 0, "agy").is_err());
        assert!(parse(b"oops", 0, "agy").is_err());
        let noisy = [b"warning: update available\n".as_slice(), FIXTURE].concat();
        let one_line: Vec<u8> = noisy.iter().copied().filter(|&c| c != b'\r').collect();
        // the fixture is one JSON line, so the last-line fallback finds it
        assert_eq!(parse(&one_line, 0, "id:1").unwrap()[0].account, "id:1");
        assert_eq!(window_minutes(Some("5h")), Some(300));
        assert_eq!(window_minutes(Some("weekly")), Some(10_080));
        assert_eq!(window_minutes(Some("h")), None);
    }

    #[test]
    fn never_starts_the_updater() {
        let cmd = command(Path::new("agy.exe"));
        let envs: Vec<_> = cmd.get_envs().collect();
        assert!(
            envs.contains(&(NO_AUTO_UPDATE.as_ref(), Some("true".as_ref()))),
            "{envs:?}"
        );
    }

    #[test]
    fn cooldown() {
        let mut st = State::default();
        assert!(due(&st, 0));
        st.agy_last_ok = Some(1_000);
        assert!(!due(&st, 1_000 + COOLDOWN_MS - 1));
        assert!(due(&st, 1_000 + COOLDOWN_MS));
        st.agy_last_fail = Some(1_000 + COOLDOWN_MS);
        assert!(!due(&st, 1_000 + COOLDOWN_MS + 1));
    }
}
