//! What `status` shows: each account on its own, never summed.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::config::{Config, folder_name};
use crate::model::{Sample, Vendor, window_rank};
use crate::predict::{self, Forecast};
use crate::store::{Latest, State};
use crate::time;

#[derive(Debug, Serialize)]
pub struct WindowView {
    pub window: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub used_percent: f64,
    pub resets_at: Option<String>,
    #[serde(skip)]
    pub resets_at_s: Option<i64>,
    pub measured_at: String,
    pub age_s: i64,
    /// The window has reset since this reading, so the real value is lower now (not known until measured).
    pub reset_passed: bool,
    pub stale: bool,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forecast: Option<Forecast>,
}

#[derive(Debug, Serialize)]
pub struct AccountView {
    pub vendor: Vendor,
    pub name: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    pub in_config: bool,
    pub windows: Vec<WindowView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The last read failed (the readings shown are older): why.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// `history`: recent readings by `Sample::key` (see `predict::by_key`), used for the forecasts.
pub fn build(
    cfg: &Config,
    latest: &Latest,
    state: &State,
    history: &BTreeMap<String, Vec<Sample>>,
    now_ms: i64,
) -> Vec<AccountView> {
    let mut views: Vec<AccountView> = cfg
        .accounts
        .iter()
        .map(|a| AccountView {
            vendor: a.vendor,
            name: a.name.clone(),
            id: a.id.clone(),
            dir: a.dir.as_ref().map(|d| d.display().to_string()),
            in_config: true,
            windows: Vec::new(),
            note: None,
            failed: None,
        })
        .collect();
    for s in latest.samples.values() {
        let i = match views.iter().position(|v| v.vendor == s.vendor && v.id == s.account) {
            Some(i) => i,
            None => {
                views.push(AccountView {
                    vendor: s.vendor,
                    name: folder_name(&s.account),
                    id: s.account.clone(),
                    dir: None,
                    in_config: false,
                    windows: Vec::new(),
                    note: Some("accounts.toml에 없는 계정".to_owned()),
                    failed: None,
                });
                views.len() - 1
            }
        };
        views[i].windows.push(window_view(s, history.get(&s.key()), now_ms));
    }
    for v in &mut views {
        v.windows.sort_by(|a, b| {
            a.group
                .cmp(&b.group)
                .then(window_rank(&a.window).cmp(&window_rank(&b.window)))
        });
        if v.windows.is_empty() && v.note.is_none() {
            v.note = Some(empty_note(v.vendor, state));
        } else if v.in_config && !v.windows.is_empty() {
            // the readings shown are from before the failure
            v.failed = match v.vendor {
                Vendor::OpenCode => state.opencode_error.clone(),
                Vendor::Agy => state.agy_error.clone(),
                Vendor::Claude | Vendor::Codex => None,
            };
        }
    }
    views
}

fn window_view(s: &Sample, history: Option<&Vec<Sample>>, now_ms: i64) -> WindowView {
    let age_s = ((now_ms - s.t) / 1000).max(0);
    let mut h = history.cloned().unwrap_or_default();
    if h.iter().all(|x| x.t < s.t) {
        h.push(s.clone()); // latest.json can be ahead of what was read from the day files
    }
    WindowView {
        window: s.window.clone(),
        group: s.group.clone(),
        used_percent: s.used_percent,
        resets_at: s.resets_at.map(|r| time::iso_ms(r * 1000)),
        resets_at_s: s.resets_at,
        measured_at: time::iso_ms(s.t),
        age_s,
        reset_passed: s.resets_at.is_some_and(|r| r * 1000 <= now_ms),
        stale: now_ms - s.t > predict::STALE_AFTER_MS,
        source: s.source.clone(),
        forecast: predict::forecast(&h, now_ms),
    }
}

fn empty_note(vendor: Vendor, state: &State) -> String {
    match vendor {
        Vendor::Claude => {
            "아직 값 없음 — `headroom setup claude`로 상태줄을 켜면 Claude Code가 답할 때마다 기록됩니다".to_owned()
        }
        Vendor::Codex => "Codex 기록에 한도 정보가 아직 없음".to_owned(),
        Vendor::Agy => match &state.agy_error {
            Some(e) => format!("agy 조회 실패: {e}"),
            None => "아직 조회 안 함".to_owned(),
        },
        Vendor::OpenCode => match &state.opencode_error {
            Some(e) => e.clone(),
            None => "아직 조회 안 함".to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn accounts_stay_separate_and_flag_resets() {
        let cfg = Config::from_text(
            PathBuf::from("a.toml"),
            Some("[[codex]]\nname = \"a\"\ndir = \"C:/a\"\n[[codex]]\nname = \"b\"\ndir = \"C:/b\"\n[agy]\nenabled = false\n"),
        )
        .unwrap();
        let mut latest = Latest::default();
        let now = 1_796_500_000_000;
        for (acc, used, reset) in [
            ("c:\\a", 90.0, 1_796_400_000),
            ("c:\\b", 10.0, 1_796_600_000),
            ("e:\\x", 5.0, 1_796_600_000),
        ] {
            let s = Sample {
                t: now - 20 * 60_000,
                vendor: Vendor::Codex,
                account: acc.into(),
                window: "five_hour".into(),
                group: None,
                used_percent: used,
                resets_at: Some(reset),
                source: "rollout".into(),
            };
            latest.samples.insert(s.key(), s);
        }
        let v = build(&cfg, &latest, &State::default(), &BTreeMap::new(), now);
        let codex: Vec<_> = v.iter().filter(|x| x.vendor == Vendor::Codex).collect();
        assert_eq!(codex.len(), 3, "two configured + one seen only in data");
        let a = codex.iter().find(|x| x.name == "a").unwrap();
        assert!(a.windows[0].reset_passed && a.windows[0].stale);
        let b = codex.iter().find(|x| x.name == "b").unwrap();
        assert!(!b.windows[0].reset_passed);
        assert!(codex.iter().any(|x| !x.in_config && x.name == "x"));
        let claude = v.iter().find(|x| x.vendor == Vendor::Claude).unwrap();
        assert!(claude.windows.is_empty() && claude.note.is_some());
    }

    #[test]
    fn forecasts_use_only_their_own_account_and_window() {
        let cfg = Config::from_text(
            PathBuf::from("a.toml"),
            Some("[[codex]]\nname = \"fast\"\ndir = \"C:/f\"\n[[codex]]\nname = \"slow\"\ndir = \"C:/s\"\n[agy]\nenabled = false\n"),
        )
        .unwrap();
        let min = 60_000;
        let now = 1_796_500_000_000;
        let reset = (now + 200 * min) / 1000;
        let mut all = Vec::new();
        for (acc, window, per_5min) in [
            ("c:\\f", "five_hour", 5.0),
            ("c:\\s", "five_hour", 0.5),
            ("c:\\s", "1440m", 1.0),
        ] {
            for i in 0..=12 {
                all.push(Sample {
                    t: now - (60 - i * 5) * min,
                    vendor: Vendor::Codex,
                    account: acc.into(),
                    window: window.into(),
                    group: None,
                    used_percent: 10.0 + per_5min * i as f64,
                    resets_at: Some(reset),
                    source: "rollout".into(),
                });
            }
        }
        let history = predict::by_key(&all);
        let mut latest = Latest::default();
        for v in history.values() {
            let s = v.last().unwrap().clone();
            latest.samples.insert(s.key(), s);
        }
        let views = build(&cfg, &latest, &State::default(), &history, now);
        let rate = |name: &str, window: &str| {
            let a = views.iter().find(|v| v.name == name).unwrap();
            let w = a.windows.iter().find(|w| w.window == window).unwrap();
            w.forecast.as_ref().unwrap().rate_per_hour.unwrap()
        };
        assert!((rate("fast", "five_hour") - 60.0).abs() < 0.5);
        assert!((rate("slow", "five_hour") - 6.0).abs() < 0.5);
        assert!((rate("slow", "1440m") - 12.0).abs() < 0.5);
    }
}
