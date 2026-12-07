use chrono::{DateTime, Local, SecondsFormat, TimeZone, Utc};

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// RFC 3339 → epoch ms.
pub fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(s.trim())
        .ok()
        .map(|d| d.timestamp_millis())
}

/// Epoch ms → `2026-12-07T08:06:17Z`.
pub fn iso_ms(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// UTC day of an epoch-ms time, `YYYY-MM-DD` (sample file names).
pub fn day_of(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "1970-01-01".to_owned())
}

/// Local clock time for people: `17:05` today, `12/13 08:22` on another day.
pub fn local_short(secs: i64, now_ms: i64) -> String {
    let (Some(t), Some(now)) = (
        Local.timestamp_opt(secs, 0).single(),
        Local.timestamp_millis_opt(now_ms).single(),
    ) else {
        return "?".to_owned();
    };
    if t.date_naive() == now.date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%m/%d %H:%M").to_string()
    }
}

/// `방금` · `5분 전` · `3시간 전` · `2일 전`.
pub fn ago(age_s: i64) -> String {
    match age_s.max(0) {
        s if s < 60 => "방금".to_owned(),
        s if s < 3600 => format!("{}분 전", s / 60),
        s if s < 86_400 => format!("{}시간 전", s / 3600),
        s => format!("{}일 전", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats() {
        let ms = parse_rfc3339_ms("2026-12-05T12:56:54.137Z").unwrap();
        assert_eq!(iso_ms(ms), "2026-12-05T12:56:54Z");
        assert_eq!(day_of(ms), "2026-12-05");
        assert_eq!(ago(30), "방금");
        assert_eq!(ago(125), "2분 전");
        assert_eq!(ago(7200), "2시간 전");
    }
}
