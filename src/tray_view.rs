//! What the tray shows, kept free of any GUI code so it can be tested: the tooltip, the menu rows, the icon (a tile
//! with the most-used live 5-hour percent, coloured by how much is used) and the click panel's rows.
//!
//! The tray shows only what was measured: use and reset times. Run-out forecasts stay in the status line and
//! `headroom status`.

use crate::identity::is_login;
use crate::line;
use crate::model::{FIVE_HOUR, MONTHLY, Vendor, WEEKLY};
use crate::predict::{self, FULL};
use crate::report::{AccountView, WindowView};
use crate::time;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Nothing live to show.
    Unknown,
    Ok,
    /// 60 % or more.
    Warn,
    /// 85 % or more.
    Danger,
}

/// How a piece of panel text is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Muted,
}

/// One limit window in the panel: `5시간 ━━━━──── 44%` over `17:48 초기화`.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelRow {
    pub label: &'static str,
    /// `Some(0.0)` once the window reset after the reading (nothing used in the new window yet); `None` draws an
    /// empty track.
    pub used: Option<f64>,
    pub level: Level,
    /// `17:48 초기화`, `초기화됨`, or empty when the tool gave no reset time.
    pub note: String,
    /// Time left until the reset: `20m`, `2h 41m`, `4d 13h`; empty when unknown or passed.
    pub countdown: String,
    /// How much of the window has passed, 0–1; `None` when its reset time is unknown or passed.
    pub elapsed: Option<f64>,
}

/// One tool in the panel (one account, one model group).
#[derive(Clone, Debug, PartialEq)]
pub struct PanelGroup {
    pub vendor: Vendor,
    pub title: String,
    /// The account's name (the user's name for it, else its label or folder name).
    pub account: String,
    /// The newest reading is recent enough to trust as "now".
    pub live: bool,
    /// Age of the newest reading (`방금`, `1시간 전`); empty with no reading.
    pub age: String,
    pub rows: Vec<PanelRow>,
    /// Why there are no rows.
    pub note: Option<String>,
    /// Its account is the one logged in now (the taskbar strip shows only these).
    pub active: bool,
}

/// One account in the 계정 tab (hidden ones too).
#[derive(Clone, Debug, PartialEq)]
pub struct AccountRow {
    pub vendor: Vendor,
    pub id: String,
    /// The user's name for it, else its label or folder name.
    pub name: String,
    /// `지금 로그인됨 · 방금`, `3시간 전`, `값 없음`.
    pub status: String,
    /// It is a login (a Claude account, an agy Google account) and its place is on it now.
    pub logged_in: bool,
    pub hidden: bool,
}

/// A Claude or Codex config folder, for the 계정 tab's folder rows (a Claude folder's own account row goes away once its
/// logins are told apart; these stay).
#[derive(Clone, Debug, PartialEq)]
pub struct FolderRow {
    pub vendor: Vendor,
    pub name: String,
    pub dir: std::path::PathBuf,
    /// `~\.claude`, the end of a long one.
    pub path: String,
    /// Claude only: its status line.
    pub statusline: Option<crate::setup::Statusline>,
}

/// The folders in the settings (Claude and Codex).
pub fn folder_rows(cfg: &crate::config::Config) -> Vec<FolderRow> {
    cfg.accounts
        .iter()
        .filter(|a| matches!(a.vendor, Vendor::Claude | Vendor::Codex))
        .filter_map(|a| {
            let dir = a.dir.clone()?;
            Some(FolderRow {
                vendor: a.vendor,
                name: a.name.clone(),
                path: crate::config::short_path(&dir),
                statusline: (a.vendor == Vendor::Claude).then(|| crate::setup::statusline_of(&dir)),
                dir,
            })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub tooltip: String,
    pub rows: Vec<String>,
    pub level: Level,
    /// Highest live 5-hour use, 0–100; 100 also when a live weekly window is used up (nothing can be used then).
    pub fill: f64,
    pub panel: Vec<PanelGroup>,
    /// Every account, for the 계정 tab.
    pub accounts: Vec<AccountRow>,
    /// The config folders, for the 계정 tab.
    pub folders: Vec<FolderRow>,
    /// When the view was made, `15:54`.
    pub made_at: String,
}

impl View {
    /// The icon's number: `44`, `100`, or `–` with nothing live.
    pub fn badge(&self) -> String {
        if self.level == Level::Unknown {
            "–".to_owned()
        } else {
            format!("{:.0}", self.fill.clamp(0.0, 100.0))
        }
    }
}

/// Windows cuts tray tooltips at 127 characters.
const TOOLTIP_MAX: usize = 127;

pub fn build(views: &[AccountView], parts: &[String], now_ms: i64) -> View {
    let mut tooltip = String::from("Headroom · 5시간/주간");
    for p in parts {
        // the limit is in UTF-16 units, which is what Windows stores
        if tooltip.encode_utf16().count() + 1 + p.encode_utf16().count() > TOOLTIP_MAX {
            break;
        }
        tooltip.push('\n');
        tooltip.push_str(p);
    }
    let mut rows = Vec::new();
    let mut panel = Vec::new();
    let (mut level, mut fill) = (Level::Unknown, 0.0_f64);
    for v in views.iter().filter(|v| !v.hidden) {
        let many = views.iter().filter(|x| x.vendor == v.vendor && !x.hidden).count() > 1;
        panel.extend(groups(v, many, now_ms));
        let name = match v.vendor {
            Vendor::Claude => "Claude",
            Vendor::Codex => "GPT",
            Vendor::Agy => "Gemini",
            Vendor::OpenCode => "OpenCode",
        };
        if v.windows.is_empty() {
            rows.push(format!(
                "{name} · {} — {}",
                v.name,
                v.note.as_deref().unwrap_or("값 없음")
            ));
            continue;
        }
        let mut cells = Vec::new();
        for w in &v.windows {
            let label = window_label(&w.window).unwrap_or(w.window.as_str());
            if w.reset_passed {
                // a new window with nothing used yet
                cells.push(format!("{label} 0%"));
                if w.window == FIVE_HOUR && v.active {
                    level = worse(level, Level::Ok);
                }
                continue;
            }
            let mut cell = format!("{label} {:.0}%", w.used_percent);
            if let Some(r) = w.resets_at_s {
                cell.push_str(&format!(" (초기화 {})", time::local_short(r, now_ms)));
            }
            cells.push(cell);
            // an old reading with no reset time says nothing about the window now
            if w.resets_at_s.is_none() && w.stale {
                continue;
            }
            // a login not logged in now cannot be used now: it does not colour the icon
            if !v.active {
                continue;
            }
            if w.window == FIVE_HOUR {
                fill = fill.max(w.used_percent);
                level = worse(level, level_of(w.used_percent));
            } else if matches!(w.window.as_str(), WEEKLY | MONTHLY) && w.used_percent >= FULL {
                // the 5-hour window cannot be used either
                fill = 100.0;
                level = Level::Danger;
            }
        }
        let failed = if v.failed.is_some() { "   (조회 실패)" } else { "" };
        rows.push(format!("{name} · {}   {}{failed}", v.name, cells.join(" · ")));
    }
    View {
        tooltip,
        rows,
        level,
        fill,
        panel,
        accounts: views.iter().map(account_row).collect(),
        folders: Vec::new(),
        made_at: time::local_short(now_ms / 1000, now_ms),
    }
}

fn account_row(v: &AccountView) -> AccountRow {
    let logged_in = is_login(&v.id) && v.active;
    let mut status = match v.windows.iter().map(|w| w.age_s).min() {
        Some(age) => time::ago(age),
        None => "값 없음".to_owned(),
    };
    if logged_in {
        status = format!("지금 로그인됨 · {status}");
    }
    if v.failed.is_some() {
        status.push_str(" · 조회 실패");
    }
    AccountRow {
        vendor: v.vendor,
        id: v.id.clone(),
        name: v.name.clone(),
        status,
        logged_in,
        hidden: v.hidden,
    }
}

/// `5시간`, `주간`, `월간` for the windows the panel shows.
fn window_label(window: &str) -> Option<&'static str> {
    match window {
        FIVE_HOUR => Some("5시간"),
        WEEKLY => Some("주간"),
        MONTHLY => Some("월간"),
        _ => None,
    }
}

pub fn level_of(used: f64) -> Level {
    if used >= 85.0 {
        Level::Danger
    } else if used >= 60.0 {
        Level::Warn
    } else {
        Level::Ok
    }
}

/// The panel's groups for one account: one per model group, 5-hour, weekly and monthly windows only.
fn groups(v: &AccountView, many: bool, now_ms: i64) -> Vec<PanelGroup> {
    let suffix = if many { format!(" · {}", v.name) } else { String::new() };
    // (the tool's own group name, group, age of its newest reading)
    let mut out: Vec<(&str, PanelGroup, i64)> = Vec::new();
    for w in v.windows.iter().filter(|w| window_label(&w.window).is_some()) {
        let raw = w.group.as_deref().unwrap_or("");
        let i = match out.iter().position(|(r, _, _)| *r == raw) {
            Some(i) => i,
            None => {
                let g = PanelGroup {
                    vendor: v.vendor,
                    title: line::tool_label(v.vendor, raw),
                    account: v.name.clone(),
                    live: false,
                    age: String::new(),
                    rows: Vec::new(),
                    note: None,
                    active: v.active,
                };
                out.push((raw, g, i64::MAX));
                out.len() - 1
            }
        };
        out[i].2 = out[i].2.min(w.age_s);
        out[i].1.rows.push(panel_row(w, now_ms));
    }
    if out.is_empty() {
        return vec![PanelGroup {
            vendor: v.vendor,
            title: format!("{}{suffix}", line::tool_label(v.vendor, "")),
            account: v.name.clone(),
            live: false,
            age: String::new(),
            rows: Vec::new(),
            note: Some(v.note.clone().unwrap_or_else(|| "값 없음".to_owned())),
            active: v.active,
        }];
    }
    // two groups with the same short name (e.g. "Gemini Pro" and "Gemini Flash") keep the tool's own names
    let titles: Vec<String> = out.iter().map(|(_, g, _)| g.title.clone()).collect();
    out.into_iter()
        .map(|(raw, mut g, age)| {
            if !raw.is_empty() && titles.iter().filter(|t| **t == g.title).count() > 1 {
                // agy's non-Gemini groups keep "agy:" so they never read as the Claude Code account
                g.title = if v.vendor == Vendor::Agy && !raw.contains("Gemini") {
                    format!("agy:{raw}")
                } else {
                    raw.to_owned()
                };
            }
            g.title.push_str(&suffix);
            // the readings are from before a failed read: say so where the age goes
            g.age = if v.failed.is_some() {
                "조회 실패".to_owned()
            } else {
                time::ago(age)
            };
            g.live = age * 1000 <= predict::STALE_AFTER_MS;
            g
        })
        .collect()
}

fn panel_row(w: &WindowView, now_ms: i64) -> PanelRow {
    let label = window_label(&w.window).unwrap_or("주간");
    if w.reset_passed {
        // the next reset time is not known until the tool is read again
        return PanelRow {
            label,
            used: Some(0.0),
            level: Level::Ok,
            note: "초기화됨".to_owned(),
            countdown: String::new(),
            elapsed: None,
        };
    }
    PanelRow {
        label,
        used: Some(w.used_percent),
        level: level_of(w.used_percent),
        note: w
            .resets_at_s
            .map(|r| format!("{} 초기화", time::local_short(r, now_ms)))
            .unwrap_or_default(),
        countdown: w.resets_at_s.map(|r| countdown(r, now_ms)).unwrap_or_default(),
        elapsed: w.resets_at_s.and_then(|r| elapsed(&w.window, r, now_ms)),
    }
}

/// How much of a 5-hour or weekly window ending at `resets_at_s` has passed, 0–1; `None` once it ended, and for other
/// windows (a month's length is not known from its end alone).
pub fn elapsed(window: &str, resets_at_s: i64, now_ms: i64) -> Option<f64> {
    let len_s: i64 = match window {
        FIVE_HOUR => 5 * 3600,
        WEEKLY => 7 * 86_400,
        _ => return None,
    };
    let left_ms = resets_at_s * 1000 - now_ms;
    if left_ms <= 0 {
        return None;
    }
    Some((1.0 - left_ms as f64 / (len_s * 1000) as f64).clamp(0.0, 1.0))
}

fn worse(a: Level, b: Level) -> Level {
    let rank = |l: Level| match l {
        Level::Unknown => 0,
        Level::Ok => 1,
        Level::Warn => 2,
        Level::Danger => 3,
    };
    if rank(b) > rank(a) { b } else { a }
}

/// The level's colour (icon tile, dark-theme bars).
pub fn colour(level: Level) -> [u8; 3] {
    match level {
        Level::Unknown => [107, 114, 128],
        Level::Ok => [34, 197, 94],
        Level::Warn => [245, 158, 11],
        Level::Danger => [244, 63, 94],
    }
}

/// Time left until `resets_at_s`: `20m`, `2h 41m`, `4d 13h`; empty once it passed.
pub fn countdown(resets_at_s: i64, now_ms: i64) -> String {
    let left_ms = resets_at_s * 1000 - now_ms;
    if left_ms <= 0 {
        return String::new();
    }
    let m = (left_ms + 59_999) / 60_000; // round up: "0m" never shows while time is left
    match m {
        m if m < 60 => format!("{m}m"),
        m if m < 24 * 60 => format!("{}h {}m", m / 60, m % 60),
        m => format!("{}d {}h", m / 1440, (m % 1440) / 60),
    }
}

/// Number colour on the tile. Dark ink reads best on all four tile colours (contrast 6–10 : 1; white would be
/// 2–3.5 : 1).
const INK: [u8; 3] = [20, 20, 20];

/// `size`×`size` RGBA: a rounded tile in the level's colour with the badge on it. `mask` is the badge's coverage
/// (0–255 per pixel, row by row, `size`×`size`), drawn by the caller with the system's fonts.
pub fn icon_rgba(level: Level, size: usize, mask: &[u8]) -> Vec<u8> {
    let tile = colour(level);
    let s = size as f64;
    let r = (s / 6.0).max(2.0); // corner radius
    let mut px = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            // distance past the nearest corner's circle, for a soft edge
            let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
            let (cx, cy) = (fx.clamp(r, s - r), fy.clamp(r, s - r));
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let alpha = (r - d + 0.5).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let c = f64::from(mask.get(y * size + x).copied().unwrap_or(0)) / 255.0;
            let i = (y * size + x) * 4;
            for k in 0..3 {
                px[i + k] = (f64::from(tile[k]) * (1.0 - c) + f64::from(INK[k]) * c).round() as u8;
            }
            px[i + 3] = (alpha * 255.0).round() as u8;
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::predict::{Confidence, Forecast, Outlook};

    fn window(window: &str, used: f64) -> WindowView {
        WindowView {
            window: window.into(),
            group: None,
            used_percent: used,
            resets_at: None,
            resets_at_s: Some(1_796_627_400),
            measured_at: String::new(),
            age_s: 0,
            reset_passed: false,
            stale: false,
            source: "x".into(),
            forecast: None,
        }
    }

    fn account(vendor: Vendor, windows: Vec<WindowView>) -> AccountView {
        AccountView {
            vendor,
            name: "default".into(),
            id: "x".into(),
            dir: None,
            in_config: true,
            windows,
            note: None,
            failed: None,
            active: true,
            hidden: false,
        }
    }

    #[test]
    fn elapsed_is_the_share_of_a_five_hour_or_weekly_window_gone() {
        let reset = 1_796_627_400_i64;
        let at = |left_s: i64| (reset - left_s) * 1000;
        assert_eq!(elapsed(FIVE_HOUR, reset, at(5 * 3600)), Some(0.0));
        assert_eq!(elapsed(FIVE_HOUR, reset, at(3600)), Some(0.8));
        assert_eq!(elapsed(WEEKLY, reset, at(7 * 86_400 / 2)), Some(0.5));
        // a reading taken before the window began counts as its start
        assert_eq!(elapsed(WEEKLY, reset, at(8 * 86_400)), Some(0.0));
        assert_eq!(elapsed(FIVE_HOUR, reset, at(0)), None, "passed");
        assert_eq!(elapsed(MONTHLY, reset, at(86_400)), None, "a month's length is unknown");
        let g = &groups(&account(Vendor::Claude, vec![window(FIVE_HOUR, 40.0)]), false, at(3600))[0];
        assert_eq!(g.account, "default");
        assert_eq!(g.rows[0].elapsed, Some(0.8));
    }

    #[test]
    fn worst_live_five_hour_window_sets_the_icon_and_no_forecast_is_shown() {
        let now = 1_796_620_000_000;
        let mut claude = window(FIVE_HOUR, 74.0);
        claude.forecast = Some(Forecast {
            outlook: Outlook::RunsOut { at_ms: now + 1_800_000 },
            confidence: Confidence::High,
            rate_per_hour: None,
            bins: 2,
            span_min: 10.0,
        });
        let views = [
            account(Vendor::Claude, vec![claude, window(WEEKLY, 37.0)]),
            account(Vendor::Codex, vec![window(FIVE_HOUR, 32.0)]),
            account(Vendor::Agy, vec![]),
        ];
        let parts = vec!["Claude 74/37%".to_owned(), "GPT 32/42%".to_owned()];
        let v = build(&views, &parts, now);
        assert_eq!(v.level, Level::Warn, "the colour follows use only");
        assert_eq!((v.fill, v.badge()), (74.0, "74".to_owned()));
        assert!(v.tooltip.starts_with("Headroom · 5시간/주간\nClaude 74/37%"));
        assert_eq!(v.rows.len(), 3);
        assert!(!v.rows[0].contains("바닥"), "{}", v.rows[0]);
        assert!(v.rows[2].contains("값 없음"));
        assert!(v.panel.iter().flat_map(|g| &g.rows).all(|r| !r.note.contains("바닥")));
    }

    #[test]
    fn panel_has_a_group_per_tool() {
        let now = 1_796_620_000_000;
        let mut gone = window(FIVE_HOUR, 60.0);
        gone.reset_passed = true;
        let mut other = window(FIVE_HOUR, 12.0);
        other.group = Some("Claude and GPT models".into());
        let mut gemini = window(WEEKLY, 93.0);
        gemini.group = Some("Gemini Models".into());
        gemini.age_s = 300;
        let views = [
            account(Vendor::Claude, vec![window(FIVE_HOUR, 74.0), window(WEEKLY, 37.0)]),
            account(Vendor::Codex, vec![gone]),
            account(Vendor::Agy, vec![other, gemini]),
        ];
        let v = build(&views, &[], now);
        let titles: Vec<_> = v.panel.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(titles, ["Claude", "GPT", "agy:Claude", "Gemini"]);
        let claude = &v.panel[0];
        assert_eq!(claude.age, "방금");
        assert_eq!((claude.rows[0].label, claude.rows[0].level), ("5시간", Level::Warn));
        assert!(claude.rows[0].note.ends_with("초기화"), "{}", claude.rows[0].note);
        let reset = &v.panel[1].rows[0];
        assert_eq!(reset.used, Some(0.0), "reset since the reading: a new window");
        assert_eq!(
            (reset.level, reset.note.as_str(), reset.countdown.as_str()),
            (Level::Ok, "초기화됨", "")
        );
        assert_eq!(
            (v.panel[3].rows[0].label, v.panel[3].rows[0].level),
            ("주간", Level::Danger)
        );
        assert_eq!(v.panel[3].age, "5분 전");
    }

    #[test]
    fn used_up_week_fills_the_icon_and_empty_accounts_say_why() {
        let now = 1_796_620_000_000;
        let mut a = account(Vendor::Claude, vec![window(FIVE_HOUR, 5.0)]);
        a.name = "a".into();
        let mut b = account(Vendor::Claude, vec![]);
        b.name = "b".into();
        b.note = Some("아직 값 없음".into());
        let views = [
            a,
            b,
            account(Vendor::Codex, vec![window(FIVE_HOUR, 5.0), window(WEEKLY, 100.0)]),
        ];
        let v = build(&views, &[], now);
        assert_eq!((v.level, v.fill, v.badge()), (Level::Danger, 100.0, "100".to_owned()));
        assert_eq!(v.panel[0].title, "Claude · a");
        assert_eq!(v.panel[1].title, "Claude · b");
        assert_eq!(v.panel[1].note.as_deref(), Some("아직 값 없음"));
        assert!(v.panel[1].rows.is_empty());
        assert_eq!(build(&[], &[], now).badge(), "–");
    }

    #[test]
    fn a_reset_window_reads_zero_not_a_dash() {
        let now = 1_796_620_000_000;
        let mut gone = window(FIVE_HOUR, 60.0);
        gone.reset_passed = true;
        let mut month = window(MONTHLY, 50.0);
        month.reset_passed = false;
        let v = build(&[account(Vendor::OpenCode, vec![gone, month])], &[], now);
        assert_eq!((v.level, v.badge()), (Level::Ok, "0".to_owned()));
        assert!(
            v.rows[0].starts_with("OpenCode") && v.rows[0].contains("5시간 0%"),
            "{}",
            v.rows[0]
        );
        let labels: Vec<_> = v.panel[0].rows.iter().map(|r| r.label).collect();
        assert_eq!(labels, ["5시간", "월간"]);
        // a live reading elsewhere still decides the colour
        let v = build(
            &[
                account(
                    Vendor::Codex,
                    vec![{
                        let mut g = window(FIVE_HOUR, 60.0);
                        g.reset_passed = true;
                        g
                    }],
                ),
                account(Vendor::Claude, vec![window(FIVE_HOUR, 74.0)]),
            ],
            &[],
            now,
        );
        assert_eq!((v.level, v.badge()), (Level::Warn, "74".to_owned()));
        // a used-up month blocks use: full and red
        let v = build(
            &[account(
                Vendor::OpenCode,
                vec![window(FIVE_HOUR, 5.0), window(MONTHLY, 100.0)],
            )],
            &[],
            now,
        );
        assert_eq!((v.level, v.badge()), (Level::Danger, "100".to_owned()));
        // a failed read next to older readings is said, in the menu and the panel
        let mut oc = account(Vendor::OpenCode, vec![window(FIVE_HOUR, 5.0)]);
        oc.failed = Some("OpenCode 응답 500".into());
        let v = build(&[oc], &[], now);
        assert!(v.rows[0].ends_with("(조회 실패)"), "{}", v.rows[0]);
        assert_eq!(v.panel[0].age, "조회 실패");
    }

    #[test]
    fn groups_with_the_same_short_name_keep_their_own_names() {
        let mut pro = window(FIVE_HOUR, 20.0);
        pro.group = Some("Gemini Pro".into());
        let mut flash = window(FIVE_HOUR, 80.0);
        flash.group = Some("Gemini Flash".into());
        let mut flash_week = window(WEEKLY, 30.0);
        flash_week.group = Some("Gemini Flash".into());
        let v = build(
            &[account(Vendor::Agy, vec![pro, flash, flash_week])],
            &[],
            1_796_620_000_000,
        );
        let titles: Vec<_> = v.panel.iter().map(|g| (g.title.as_str(), g.rows.len())).collect();
        assert_eq!(titles, [("Gemini Pro", 1), ("Gemini Flash", 2)]);
        let mut a = window(FIVE_HOUR, 10.0);
        a.group = Some("Claude Opus".into());
        let mut b = window(FIVE_HOUR, 20.0);
        b.group = Some("Claude Sonnet".into());
        let v = build(&[account(Vendor::Agy, vec![a, b])], &[], 1_796_620_000_000);
        let titles: Vec<_> = v.panel.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(titles, ["agy:Claude Opus", "agy:Claude Sonnet"]);
    }

    #[test]
    fn countdowns_read_like_a_clock() {
        let now = 1_796_620_000_000;
        assert_eq!(countdown(now / 1000 + 20 * 60, now), "20m");
        assert_eq!(countdown(now / 1000 + 30, now), "1m");
        assert_eq!(countdown(now / 1000 + 2 * 3600 + 41 * 60, now), "2h 41m");
        assert_eq!(countdown(now / 1000 + 4 * 86_400 + 13 * 3600, now), "4d 13h");
        assert_eq!(countdown(now / 1000 - 5, now), "");
        assert_eq!(level_of(59.0), Level::Ok);
        assert_eq!(level_of(60.0), Level::Warn);
        assert_eq!(level_of(85.0), Level::Danger);
    }

    #[test]
    fn tooltip_is_cut_at_windows_limit() {
        let parts: Vec<String> = (0..20).map(|i| format!("Claude:account{i} 10/20%")).collect();
        let v = build(&[], &parts, 0);
        assert!(v.tooltip.encode_utf16().count() <= TOOLTIP_MAX);
        let wide = vec!["😀".repeat(60), "b".to_owned()];
        assert!(build(&[], &wide, 0).tooltip.encode_utf16().count() <= TOOLTIP_MAX);
        assert_eq!(v.level, Level::Unknown);
    }

    #[test]
    fn icon_is_a_rounded_tile_with_ink_where_the_mask_is() {
        let n = 16;
        let mut mask = vec![0u8; n * n];
        mask[8 * n + 8] = 255;
        let px = icon_rgba(Level::Warn, n, &mask);
        assert_eq!(px.len(), n * n * 4);
        let at = |x: usize, y: usize| &px[(y * n + x) * 4..(y * n + x) * 4 + 4];
        assert_eq!(at(4, 4), &[245, 158, 11, 255], "tile");
        assert_eq!(at(8, 8), &[20, 20, 20, 255], "number");
        assert!(at(0, 0)[3] < 64, "rounded corner");
        assert_eq!(
            icon_rgba(Level::Ok, n, &[])[(8 * n + 8) * 4..(8 * n + 8) * 4 + 3],
            [34, 197, 94]
        );
    }
}
