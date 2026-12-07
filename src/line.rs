//! The one-line summary for the Claude Code status line: every tool's 5-hour and weekly use, and a "runs out at"
//! warning when a 5-hour window is on course to run out before it resets. Built from the store only — it is called
//! many times a minute and must stay fast.

use std::collections::BTreeMap;

use crate::accounts::Directory;
use crate::config::{Config, folder_name};
use crate::model::{FIVE_HOUR, Sample, Vendor, WEEKLY};
use crate::predict::{self, Outlook};
use crate::store::Latest;
use crate::time;

/// A window pair of one account: (5-hour, weekly).
type Pair<'a> = (Option<&'a Sample>, Option<&'a Sample>);

/// `5h/7d · Claude 60/36% (14:28 바닥) · GPT 14/40% · Gemini 5/27%` — a warning sits next to its own tool.
pub fn compact(
    cfg: Option<&Config>,
    latest: &Latest,
    history: &BTreeMap<String, Vec<Sample>>,
    now_ms: i64,
    people: &Directory,
) -> String {
    let parts = parts(cfg, latest, Some(history), now_ms, people);
    if parts.is_empty() {
        return String::new();
    }
    format!("5h/7d · {}", parts.join(" · "))
}

/// One `Claude 60/36% (14:28 바닥)` per tool account, leaving out hidden accounts and the logins not logged in now.
/// `history` is for the run-out warning; with `None` only the numbers are shown (the tray tooltip).
pub fn parts(
    cfg: Option<&Config>,
    latest: &Latest,
    history: Option<&BTreeMap<String, Vec<Sample>>>,
    now_ms: i64,
    people: &Directory,
) -> Vec<String> {
    // (vendor, account, group) → (5h, weekly)
    let mut rows: BTreeMap<(Vendor, String, String), Pair> = BTreeMap::new();
    for s in latest.samples.values().filter(|s| {
        matches!(s.window.as_str(), FIVE_HOUR | WEEKLY)
            && !people.hidden(s.vendor, &s.account)
            && people.current(s.vendor, &s.account)
    }) {
        let e = rows
            .entry((s.vendor, s.account.clone(), s.group.clone().unwrap_or_default()))
            .or_default();
        match s.window.as_str() {
            FIVE_HOUR => e.0 = Some(s),
            WEEKLY => e.1 = Some(s),
            _ => {}
        }
    }
    let accounts_of = |v: Vendor| {
        rows.keys()
            .filter(|k| k.0 == v)
            .map(|k| &k.1)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    };
    let mut parts = Vec::new();
    for ((vendor, account, group), (five, week)) in &rows {
        let mut label = tool_label(*vendor, group);
        if let Some(given) = people
            .given_name(*vendor, account)
            .filter(|_| accounts_of(*vendor) == 1)
        {
            // the user named it: say which account is in use
            label = format!("{label}:{given}");
        } else if accounts_of(*vendor) > 1 {
            // names only from the user's own file: the made-up "default" depends on each process's environment
            let name = people
                .name(*vendor, account)
                .or_else(|| {
                    cfg.filter(|c| c.from_file)
                        .and_then(|c| c.by_id(*vendor, account))
                        .map(|a| a.name.clone())
                })
                .unwrap_or_else(|| folder_name(account));
            label = format!("{label}:{name}");
        }
        let pct = |s: &Option<&Sample>| match s {
            // reset since the reading: a new window with nothing used yet
            Some(s) if s.resets_at.is_some_and(|r| r * 1000 <= now_ms) => "0".to_owned(),
            Some(s) => format!("{:.0}", s.used_percent),
            None => "-".to_owned(),
        };
        let mut part = format!("{label} {}/{}%", pct(five), pct(week));
        if let Some(history) = history
            && let Some(s) = five.filter(|s| !s.resets_at.is_some_and(|r| r * 1000 <= now_ms))
        {
            // history read after the snapshot may hold newer readings; forecast from what is shown
            let mut h = history.get(&s.key()).cloned().unwrap_or_default();
            h.retain(|x| x.t <= s.t);
            if h.iter().all(|x| x.t < s.t) {
                h.push((*s).clone());
            }
            match predict::forecast(&h, now_ms).map(|f| f.outlook) {
                Some(Outlook::RunsOut { at_ms }) => {
                    part.push_str(&format!(" ({} 바닥)", time::local_short(at_ms / 1000, now_ms)))
                }
                Some(Outlook::Exhausted) => part.push_str(" (다 씀)"),
                _ => {}
            }
        }
        parts.push(part);
    }
    parts
}

/// The tool's short name: `Claude`, `GPT`, `Gemini`, or `agy:<first word>` for agy's other model groups.
pub fn tool_label(vendor: Vendor, group: &str) -> String {
    match vendor {
        Vendor::Claude => "Claude".to_owned(),
        Vendor::Codex => "GPT".to_owned(),
        Vendor::Agy if group.contains("Gemini") || group.is_empty() => "Gemini".to_owned(),
        // e.g. "Claude and GPT models" through agy: never just "Claude", that is the Claude Code account
        Vendor::Agy => format!("agy:{}", group.split_whitespace().next().unwrap_or("other")),
        Vendor::OpenCode => "OpenCode".to_owned(),
    }
}

/// Where the history for the line's forecasts starts: only 5-hour windows that are still live need it.
pub fn history_since(latest: &Latest, now_ms: i64) -> Option<i64> {
    latest
        .samples
        .values()
        .filter(|s| {
            s.window == FIVE_HOUR
                && s.resets_at.is_some_and(|r| r * 1000 > now_ms)
                && now_ms - s.t <= predict::STALE_AFTER_MS
        })
        .map(|s| s.t - predict::lookback_ms(FIVE_HOUR))
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;
    const NOW: i64 = 1_796_500_000_000;

    fn s(vendor: Vendor, account: &str, group: Option<&str>, window: &str, t: i64, used: f64, reset_ms: i64) -> Sample {
        Sample {
            t,
            vendor,
            account: account.into(),
            window: window.into(),
            group: group.map(str::to_owned),
            used_percent: used,
            resets_at: Some(reset_ms / 1000),
            source: "x".into(),
        }
    }

    #[test]
    fn one_line_for_every_tool_with_a_warning() {
        let reset = NOW + 120 * MIN;
        let mut latest = Latest::default();
        let mut all = Vec::new();
        // Claude: 1 point a minute for the last hour, 60 % now → runs out in 40 min, before the reset
        for i in 0..=12 {
            all.push(s(
                Vendor::Claude,
                "c:\\c",
                None,
                FIVE_HOUR,
                NOW - (60 - i * 5) * MIN,
                i as f64 * 5.0,
                reset,
            ));
        }
        let readings = [
            s(Vendor::Claude, "c:\\c", None, WEEKLY, NOW, 36.0, NOW + 5 * 1440 * MIN),
            s(Vendor::Codex, "c:\\x", None, FIVE_HOUR, NOW - 30 * MIN, 14.0, NOW - MIN), // reset since
            s(
                Vendor::Codex,
                "c:\\x",
                None,
                WEEKLY,
                NOW - 30 * MIN,
                40.0,
                NOW + 3 * 1440 * MIN,
            ),
            s(Vendor::Agy, "agy", Some("Gemini Models"), FIVE_HOUR, NOW, 4.9, reset),
            s(
                Vendor::Agy,
                "agy",
                Some("Gemini Models"),
                WEEKLY,
                NOW,
                26.8,
                NOW + 6 * 1440 * MIN,
            ),
        ];
        all.extend(readings.iter().cloned());
        for r in &all {
            latest.samples.insert(r.key(), r.clone());
        }
        let history = predict::by_key(&all);
        let none = Directory::default();
        let line = compact(None, &latest, &history, NOW, &none);
        assert!(line.starts_with("5h/7d · Claude 60/36% ("), "{line}");
        assert!(line.contains(" 바닥) · GPT 0/40% · Gemini 5/27%"), "{line}");
        assert_eq!(line.matches("Claude").count(), 1, "{line}");
        assert_eq!(history_since(&latest, NOW), Some(NOW - 60 * MIN));
        assert_eq!(compact(None, &Latest::default(), &history, NOW, &none), "");
    }

    #[test]
    fn several_accounts_of_one_tool_are_named() {
        let reset = NOW + 120 * MIN;
        let mut latest = Latest::default();
        for acc in ["c:\\users\\me\\.claude", "d:\\claude-work"] {
            let r = s(Vendor::Claude, acc, None, FIVE_HOUR, NOW - 20 * MIN, 10.0, reset);
            latest.samples.insert(r.key(), r);
        }
        let line = compact(None, &latest, &BTreeMap::new(), NOW, &Directory::default());
        assert!(
            line.contains("Claude:.claude 10/-%") && line.contains("Claude:claude-work 10/-%"),
            "{line}"
        );
    }

    #[test]
    fn only_the_login_in_use_and_never_a_hidden_one() {
        use crate::identity::claude_scope;
        use crate::store::{LoginMeta, State};
        let reset = NOW + 120 * MIN;
        let mut latest = Latest::default();
        let mut st = State::default();
        for (id, used) in [("id:a", 10.0), ("id:b", 70.0)] {
            let r = s(Vendor::Claude, id, None, FIVE_HOUR, NOW - 20 * MIN, used, reset);
            latest.samples.insert(r.key(), r);
            st.logins.insert(
                format!("claude|{id}"),
                LoginMeta {
                    vendor: Vendor::Claude,
                    label: "x".into(),
                    scope: claude_scope("c:\\c"),
                    scopes: Default::default(),
                    seen: NOW,
                },
            );
        }
        st.active_login.insert(claude_scope("c:\\c"), "id:b".into());
        let line = compact(None, &latest, &BTreeMap::new(), NOW, &Directory::new(None, &st));
        assert_eq!(line, "5h/7d · Claude 70/-%");
    }

    #[test]
    fn agy_groups_never_pass_for_the_claude_code_account() {
        assert_eq!(tool_label(Vendor::Agy, "Gemini Models"), "Gemini");
        assert_eq!(tool_label(Vendor::Agy, ""), "Gemini");
        assert_eq!(tool_label(Vendor::Agy, "Claude and GPT models"), "agy:Claude");
        assert_eq!(tool_label(Vendor::Claude, ""), "Claude");
        assert_eq!(tool_label(Vendor::Codex, ""), "GPT");
    }
}
