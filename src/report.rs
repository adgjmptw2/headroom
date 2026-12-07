//! What `status` shows: each account on its own, never summed.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::accounts::Directory;
use crate::config::{AGY_ID, Config, folder_name};
use crate::identity::{AGY_SCOPE, claude_scope, is_login};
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
    /// Its place is logged in as it now (always for a folder account; for a login, the one logged in).
    pub active: bool,
    /// The user hid it: it is not shown and not counted.
    pub hidden: bool,
}

/// The place a configured account stands for once its logins are told apart: a Claude folder, or agy.
fn scope_of(v: &AccountView) -> Option<String> {
    match v.vendor {
        Vendor::Claude if !is_login(&v.id) => Some(claude_scope(&v.id)),
        Vendor::Agy if v.id == AGY_ID => Some(AGY_SCOPE.to_owned()),
        _ => None,
    }
}

/// `history`: recent readings by `Sample::key` (see `predict::by_key`), used for the forecasts.
pub fn build(
    cfg: &Config,
    latest: &Latest,
    state: &State,
    history: &BTreeMap<String, Vec<Sample>>,
    now_ms: i64,
) -> Vec<AccountView> {
    let people = Directory::new(Some(cfg), state);
    let view = |vendor: Vendor, id: &str, name: String, in_config: bool| AccountView {
        vendor,
        name: people.name(vendor, id).unwrap_or(name),
        id: id.to_owned(),
        dir: None,
        in_config,
        windows: Vec::new(),
        note: None,
        failed: None,
        active: true,
        hidden: false,
    };
    let mut views: Vec<AccountView> = cfg
        .accounts
        .iter()
        .map(|a| AccountView {
            dir: a.dir.as_ref().map(|d| d.display().to_string()),
            ..view(a.vendor, &a.id, a.name.clone(), true)
        })
        .collect();
    // the logins of the configured places, read or not yet
    let places: Vec<String> = views.iter().filter_map(scope_of).collect();
    for vendor in [Vendor::Claude, Vendor::Agy] {
        for (id, m) in people.logins_of(vendor) {
            if places.iter().any(|p| m.seen_at(p)) {
                views.push(view(vendor, id, m.label.clone(), true));
            }
        }
    }
    for s in latest.samples.values() {
        let i = match views.iter().position(|v| v.vendor == s.vendor && v.id == s.account) {
            Some(i) => i,
            None => {
                views.push(AccountView {
                    note: Some("accounts.toml에 없는 계정".to_owned()),
                    ..view(s.vendor, &s.account, folder_name(&s.account), false)
                });
                views.len() - 1
            }
        };
        views[i].windows.push(window_view(s, history.get(&s.key()), now_ms));
    }
    // a place whose logins are told apart shows them instead of itself (its old readings left `latest`)
    views.retain(|v| !(v.windows.is_empty() && scope_of(v).is_some_and(|s| state.has_logins(&s))));
    // each tool's accounts together, in the order above
    views.sort_by_key(|v| v.vendor);
    for v in &mut views {
        v.active = people.current(v.vendor, &v.id);
        v.hidden = people.hidden(v.vendor, &v.id);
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
                // the other login was not asked
                Vendor::Agy if v.active => state.agy_error.clone(),
                Vendor::Agy | Vendor::Claude | Vendor::Codex => None,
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
    fn logins_show_one_by_one_and_replace_their_folder() {
        use crate::config::AccountEntry;
        use crate::identity::login_id;
        use crate::store::LoginMeta;
        let mut cfg = Config::from_text(
            PathBuf::from("a.toml"),
            Some("[[claude]]\nname = \"main\"\ndir = \"C:/u/.claude\"\n[agy]\nenabled = false\n"),
        )
        .unwrap();
        let folder = "c:\\u\\.claude";
        let now = 1_796_500_000_000;
        let (a, b) = (login_id(Vendor::Claude, "u-1"), login_id(Vendor::Claude, "u-2"));
        cfg.overrides.push(AccountEntry {
            vendor: Vendor::Claude,
            id: b.clone(),
            name: Some("회사".into()),
            hidden: true,
        });
        let mut st = State::default();
        let mut latest = Latest::default();
        let reading = |account: &str, used: f64| Sample {
            t: now - 60_000,
            vendor: Vendor::Claude,
            account: account.into(),
            window: "five_hour".into(),
            group: None,
            used_percent: used,
            resets_at: Some(now / 1000 + 3600),
            source: "statusline".into(),
        };
        // before logins are told apart: the folder's own readings
        latest.samples.insert(reading(folder, 5.0).key(), reading(folder, 5.0));
        let v = build(&cfg, &latest, &st, &BTreeMap::new(), now);
        assert_eq!(v.iter().filter(|x| x.vendor == Vendor::Claude).count(), 1);
        // two logins seen at that folder, `b` logged in now; the folder's own readings are gone from latest
        latest.samples.clear();
        for (id, used) in [(&a, 40.0), (&b, 10.0)] {
            latest.samples.insert(reading(id, used).key(), reading(id, used));
            st.logins.insert(
                format!("claude|{id}"),
                LoginMeta {
                    vendor: Vendor::Claude,
                    label: "x…@x.com".into(),
                    scope: claude_scope(folder),
                    scopes: Default::default(),
                    seen: now,
                },
            );
        }
        st.active_login.insert(claude_scope(folder), b.clone());
        let v = build(&cfg, &latest, &st, &BTreeMap::new(), now);
        let claude: Vec<_> = v.iter().filter(|x| x.vendor == Vendor::Claude).collect();
        assert_eq!(claude.len(), 2, "two logins, the folder itself no more");
        let va = claude.iter().find(|x| x.id == a).unwrap();
        let vb = claude.iter().find(|x| x.id == b).unwrap();
        assert!(
            !va.active && !va.hidden && va.windows[0].used_percent == 40.0,
            "never summed"
        );
        assert!(vb.active && vb.hidden && vb.name == "회사");
        assert!(va.in_config && va.note.is_none());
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
