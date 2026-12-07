//! What the tray shows, kept free of any GUI code so it can be tested: the tooltip, the menu rows, and the icon
//! (a bar that fills with the most-used live 5-hour window, coloured by how close it is to running out).

use crate::model::{FIVE_HOUR, Vendor, WEEKLY};
use crate::predict::Outlook;
use crate::report::AccountView;
use crate::time;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Nothing live to show.
    Unknown,
    Ok,
    /// 70 % or more.
    Warn,
    /// 90 % or more, used up, or forecast to run out before the reset.
    Danger,
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub tooltip: String,
    pub rows: Vec<String>,
    pub level: Level,
    /// Most-used live 5-hour window, 0–100.
    pub fill: f64,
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
    let (mut level, mut fill) = (Level::Unknown, 0.0_f64);
    for v in views {
        let name = match v.vendor {
            Vendor::Claude => "Claude",
            Vendor::Codex => "GPT",
            Vendor::Agy => "Gemini",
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
            let label = match w.window.as_str() {
                FIVE_HOUR => "5시간",
                WEEKLY => "주간",
                other => other,
            };
            if w.reset_passed {
                cells.push(format!("{label} 초기화됨"));
                continue;
            }
            let mut cell = format!("{label} {:.0}%", w.used_percent);
            if let Some(r) = w.resets_at_s {
                cell.push_str(&format!(" (초기화 {})", time::local_short(r, now_ms)));
            }
            let outlook = w.forecast.as_ref().map(|f| &f.outlook);
            match outlook {
                Some(Outlook::RunsOut { at_ms }) => {
                    cell.push_str(&format!(" → {} 바닥", time::local_short(at_ms / 1000, now_ms)))
                }
                Some(Outlook::Exhausted) => cell.push_str(" 다 씀"),
                _ => {}
            }
            // an old reading with no reset time says nothing about the window now
            if w.window == FIVE_HOUR && !(w.resets_at_s.is_none() && w.stale) {
                fill = fill.max(w.used_percent);
                let here = if matches!(outlook, Some(Outlook::RunsOut { .. } | Outlook::Exhausted))
                    || w.used_percent >= 90.0
                {
                    Level::Danger
                } else if w.used_percent >= 70.0 {
                    Level::Warn
                } else {
                    Level::Ok
                };
                level = worse(level, here);
            }
            cells.push(cell);
        }
        rows.push(format!("{name} · {}   {}", v.name, cells.join(" · ")));
    }
    View {
        tooltip,
        rows,
        level,
        fill,
    }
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

pub const ICON: u32 = 32;

/// 32×32 RGBA: a light rounded frame, filled from the bottom by `fill` percent in the level's colour.
pub fn icon_rgba(level: Level, fill: f64) -> Vec<u8> {
    let n = ICON as usize;
    let mut px = vec![0u8; n * n * 4];
    let colour: [u8; 3] = match level {
        Level::Unknown => [139, 148, 158],
        Level::Ok => [63, 185, 80],
        Level::Warn => [210, 153, 34],
        Level::Danger => [248, 81, 73],
    };
    let (x0, x1, y0, y1) = (6usize, 25usize, 2usize, 29usize); // frame, inclusive
    let inner = (y1 - y0 - 3) as f64; // rows inside the frame
    let filled = ((fill.clamp(0.0, 100.0) / 100.0) * inner).round() as usize;
    let filled = if level == Level::Unknown { 0 } else { filled.max(1) };
    for y in 0..n {
        for x in 0..n {
            let frame = (x == x0 || x == x1 || x == x0 + 1 || x == x1 - 1) && (y0 + 1..=y1 - 1).contains(&y)
                || (y == y0 || y == y1 || y == y0 + 1 || y == y1 - 1) && (x0 + 1..=x1 - 1).contains(&x);
            let inside = x > x0 + 2 && x < x1 - 2 && y > y0 + 2 && y < y1 - 2;
            let bar = inside && y >= y1 - 2 - filled;
            let i = (y * n + x) * 4;
            if bar {
                px[i..i + 4].copy_from_slice(&[colour[0], colour[1], colour[2], 255]);
            } else if frame {
                px[i..i + 4].copy_from_slice(&[200, 200, 200, 255]);
            }
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::predict::{Confidence, Forecast};
    use crate::report::WindowView;

    fn window(window: &str, used: f64, outlook: Option<Outlook>) -> WindowView {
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
            forecast: outlook.map(|o| Forecast {
                outlook: o,
                confidence: Confidence::Low,
                rate_per_hour: None,
                bins: 2,
                span_min: 10.0,
            }),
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
        }
    }

    #[test]
    fn worst_live_five_hour_window_sets_the_icon() {
        let now = 1_796_620_000_000;
        let views = [
            account(
                Vendor::Claude,
                vec![
                    window(FIVE_HOUR, 74.0, Some(Outlook::RunsOut { at_ms: now + 1_800_000 })),
                    window(WEEKLY, 37.0, None),
                ],
            ),
            account(Vendor::Codex, vec![window(FIVE_HOUR, 32.0, None)]),
            account(Vendor::Agy, vec![]),
        ];
        let parts = vec!["Claude 74/37% (14:41 바닥)".to_owned(), "GPT 32/42%".to_owned()];
        let v = build(&views, &parts, now);
        assert_eq!(v.level, Level::Danger, "a runs-out forecast is danger even under 90 %");
        assert_eq!(v.fill, 74.0);
        assert!(v.tooltip.starts_with("Headroom · 5시간/주간\nClaude 74/37%"));
        assert_eq!(v.rows.len(), 3);
        assert!(v.rows[0].contains("→") && v.rows[0].contains("바닥"), "{}", v.rows[0]);
        assert!(v.rows[2].contains("값 없음"));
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
    fn icon_fills_from_the_bottom() {
        let px = icon_rgba(Level::Warn, 50.0);
        assert_eq!(px.len(), 32 * 32 * 4);
        let at = |x: usize, y: usize| &px[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
        assert_eq!(at(15, 25), &[210, 153, 34, 255], "bottom of the bar is filled");
        assert_eq!(at(15, 6)[3], 0, "top half is empty");
        assert_eq!(at(6, 15), &[200, 200, 200, 255], "frame");
        assert_eq!(
            icon_rgba(Level::Unknown, 80.0)[(25 * 32 + 15) * 4 + 3],
            0,
            "no data, no bar"
        );
    }
}
