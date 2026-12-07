//! Claude Code: the status line command's stdin JSON (documented at code.claude.com/docs/en/statusline):
//! `rate_limits.five_hour` / `rate_limits.seven_day` with `used_percentage` (0–100) and `resets_at` (epoch s).
//! Present for Pro/Max after the first answer in a session; each window may be missing.

use serde_json::Value;

use crate::model::{FIVE_HOUR, Sample, Vendor, WEEKLY, percent};
use crate::time;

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

/// `5h 32% (17:05) · 7d 61% (12/13 08:22)` — empty when Claude Code sent no limits.
pub fn status_text(samples: &[Sample], now_ms: i64) -> String {
    samples
        .iter()
        .map(|s| {
            let label = if s.window == FIVE_HOUR { "5h" } else { "7d" };
            match s.resets_at {
                Some(r) => format!("{label} {:.0}% ({})", s.used_percent, time::local_short(r, now_ms)),
                None => format!("{label} {:.0}%", s.used_percent),
            }
        })
        .collect::<Vec<_>>()
        .join(" · ")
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
        assert!(status_text(&s, 1_796_490_000_000).starts_with("5h 32% ("));
    }

    #[test]
    fn missing_limits_give_nothing() {
        assert!(parse_statusline(br#"{"model":{"id":"x"}}"#, "a", 0).is_empty());
        assert!(parse_statusline(br#"{"rate_limits":{"seven_day":{"used_percentage":5}}}"#, "a", 0).len() == 1);
        assert!(parse_statusline(b"not json", "a", 0).is_empty());
        assert_eq!(status_text(&[], 0), "");
    }
}
