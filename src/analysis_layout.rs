//! The analysis window's view: the accounts the panel shows with each window's readings and forecast, the numbers
//! above the chart, and where everything goes (96-DPI pixels; the window multiplies by its scale). Pure, so it is
//! tested without a screen.

use crate::chart::{self, Cache, Point, Span};
use crate::identity::mask_email;
use crate::line::tool_label;
use crate::model::{FIVE_HOUR, MONTHLY, Vendor, WEEKLY, window_rank};
use crate::panel_layout::{Align, Font, Hit, Ink, Item, Layout, Rect, Surface};
use crate::predict::{self, Confidence, Forecast, Outlook};
use crate::report::AccountView;
use crate::time;
use crate::tray_view::{Level, countdown, level_of};

/// One limit window of an account.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub window: String,
    /// Oldest first; never empty.
    pub points: Vec<Point>,
    pub forecast: Option<Forecast>,
}

/// One line of the account list: an account (one model group of it) and its windows, shortest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub vendor: Vendor,
    pub id: String,
    pub group: Option<String>,
    pub title: String,
    /// Its account is the one logged in now.
    pub active: bool,
    pub series: Vec<Series>,
}

/// The accounts the panel shows (hidden ones left out), in its order and with its names, with every kept reading of
/// their windows. Each account stays on its own: nothing is summed or merged.
pub fn entries(views: &[AccountView], cache: &Cache, now_ms: i64) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for v in views.iter().filter(|v| !v.hidden) {
        let many = views.iter().filter(|x| x.vendor == v.vendor && !x.hidden).count() > 1;
        let first = out.len();
        for w in &v.windows {
            let group = w.group.as_deref().unwrap_or("");
            let key = format!("{}|{}|{group}|{}", v.vendor.as_str(), v.id, w.window);
            // a reading taken after its own window reset (an idle session) says nothing about any window now
            let points: Vec<Point> = cache
                .series
                .get(&key)
                .map(|v| {
                    v.iter()
                        .filter(|p| p.resets_at.is_none_or(|r| r * 1000 > p.t))
                        .copied()
                        .collect()
                })
                .unwrap_or_default();
            if points.is_empty() {
                continue;
            }
            let i = match out[first..].iter().position(|e| e.group == w.group) {
                Some(i) => first + i,
                None => {
                    out.push(Entry {
                        vendor: v.vendor,
                        id: v.id.clone(),
                        group: w.group.clone(),
                        title: tool_label(v.vendor, group),
                        active: v.active,
                        series: Vec::new(),
                    });
                    out.len() - 1
                }
            };
            let forecast = chart::forecast(&points, v.vendor, &w.window, now_ms);
            out[i].series.push(Series {
                window: w.window.clone(),
                points,
                forecast,
            });
        }
        // two groups with the same short name keep the tool's own names, as in the panel
        let titles: Vec<String> = out[first..].iter().map(|e| e.title.clone()).collect();
        for e in &mut out[first..] {
            let twice = titles.iter().filter(|t| **t == e.title).count() > 1;
            if let Some(raw) = e.group.as_deref().filter(|_| twice) {
                e.title = if e.vendor == Vendor::Agy && !raw.contains("Gemini") {
                    format!("agy:{raw}")
                } else {
                    raw.to_owned()
                };
            }
            if many {
                // a folder can be named after an address: never shown whole
                let name = if v.name.contains('@') {
                    mask_email(&v.name)
                } else {
                    v.name.clone()
                };
                e.title = format!("{} · {name}", e.title);
            }
            e.series.sort_by_key(|s| window_rank(&s.window));
        }
    }
    out
}

/// What the user picked, by name so it survives new data: an account, one of its windows, how far back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pick {
    pub entry: Option<(Vendor, String, Option<String>)>,
    pub window: Option<String>,
    pub span: Option<Span>,
}

/// A pick found in the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chosen {
    pub entry: usize,
    pub series: usize,
    pub span: Span,
}

impl Pick {
    /// The picked account and window; else the first account logged in now (else the first) and its shortest window.
    /// The span follows the window until one is picked.
    pub fn resolve(&self, entries: &[Entry]) -> Option<Chosen> {
        let picked = self.entry.as_ref().and_then(|(v, id, g)| {
            entries
                .iter()
                .position(|e| e.vendor == *v && e.id == *id && e.group == *g)
        });
        let e = picked.or_else(|| entries.iter().position(|e| e.active)).unwrap_or(0);
        let entry = entries.get(e)?;
        let s = self
            .window
            .as_ref()
            .and_then(|w| entry.series.iter().position(|s| s.window == *w))
            .unwrap_or(0);
        let series = entry.series.get(s)?;
        Some(Chosen {
            entry: e,
            series: s,
            span: self.span.unwrap_or_else(|| Span::for_window(&series.window)),
        })
    }

    /// A click on `hit` in the window showing `entries`. Whether the pick changed.
    pub fn apply(&mut self, hit: Hit, entries: &[Entry]) -> bool {
        let before = self.clone();
        match hit {
            Hit::Entry(i) => {
                if let Some(e) = entries.get(i) {
                    self.entry = Some((e.vendor, e.id.clone(), e.group.clone()));
                }
            }
            Hit::Limit(i) => {
                let now = self.resolve(entries);
                if let Some(s) = now.and_then(|c| entries[c.entry].series.get(i)) {
                    self.window = Some(s.window.clone());
                }
            }
            Hit::Span(span) => self.span = Some(span),
            _ => {}
        }
        *self != before
    }
}

/// `5시간`, `주간`, `월간`, `24시간`, `90분`.
pub fn window_name(window: &str) -> String {
    match window {
        FIVE_HOUR => "5시간".to_owned(),
        WEEKLY => "주간".to_owned(),
        MONTHLY => "월간".to_owned(),
        w => match w.strip_suffix('m').and_then(|n| n.parse::<u64>().ok()) {
            Some(m) if m % 60 == 0 => format!("{}시간", m / 60),
            Some(m) => format!("{m}분"),
            None => w.to_owned(),
        },
    }
}

/// The use now: 0 once the window reset after the last reading.
fn used_now(s: &Series, now: i64) -> f64 {
    match s.points.last() {
        Some(p) if p.resets_at.is_none_or(|r| r * 1000 > now) => p.used,
        _ => 0.0,
    }
}

/// One number above the chart.
#[derive(Clone, Debug, PartialEq)]
pub struct Kpi {
    pub label: &'static str,
    pub value: String,
    pub sub: String,
    pub ink: Ink,
}

/// `6.2%` below 10, `14%` above.
fn pct(v: f64) -> String {
    if v < 10.0 {
        format!("{v:.1}%")
    } else {
        format!("{v:.0}%")
    }
}

/// The use now, its pace, where it is headed, and when it resets.
pub fn kpis(s: &Series, now: i64) -> [Kpi; 4] {
    let last = s.points.last();
    let passed = last.is_some_and(|p| p.resets_at.is_some_and(|r| r * 1000 <= now));
    let used = used_now(s, now);
    // a forecast made before the window reset is about the old window
    let f = s.forecast.as_ref().filter(|_| !passed);
    let look_h = (predict::lookback_ms(&s.window) + 30 * 60_000) / 3_600_000;
    let (ahead, ahead_ink) = match f.map(|f| &f.outlook) {
        Some(Outlook::RunsOut { at_ms }) => (
            format!("{} 바닥", time::local_short(at_ms / 1000, now)),
            Ink::Level(Level::Danger),
        ),
        Some(Outlook::ResetsFirst { projected_at_reset: v }) | Some(Outlook::Steady { at_reset: v }) => {
            (format!("초기화 때 {v:.0}%"), Ink::Level(level_of(*v)))
        }
        Some(Outlook::Exhausted) => ("다 씀".to_owned(), Ink::Level(Level::Danger)),
        Some(Outlook::ResetPassed) => ("초기화됨".to_owned(), Ink::Primary),
        Some(Outlook::Stale) => ("최근 기록 없음".to_owned(), Ink::Tertiary),
        Some(Outlook::Unknown) => ("기록 부족".to_owned(), Ink::Tertiary),
        None if passed => ("초기화됨".to_owned(), Ink::Primary),
        None => ("기록 부족".to_owned(), Ink::Tertiary),
    };
    let sure = match f.map(|f| f.confidence) {
        Some(Confidence::High) => "신뢰 높음",
        Some(Confidence::Medium) => "신뢰 보통",
        Some(Confidence::Low) => "신뢰 낮음",
        Some(Confidence::None) | None => "",
    };
    let (reset, left) = match last.and_then(|p| p.resets_at) {
        Some(r) if r * 1000 > now => (time::local_short(r, now), format!("{} 남음", countdown(r, now))),
        Some(r) => (time::local_short(r, now), "지남".to_owned()),
        None => ("알 수 없음".to_owned(), String::new()),
    };
    [
        Kpi {
            label: "지금",
            value: format!("{used:.0}%"),
            sub: match last {
                _ if passed => "초기화됨".to_owned(),
                Some(p) => time::ago((now - p.t) / 1000),
                None => String::new(),
            },
            ink: Ink::Level(level_of(used)),
        },
        Kpi {
            label: "속도",
            value: f
                .and_then(|f| f.rate_per_hour)
                .map_or_else(|| "알 수 없음".to_owned(), |r| format!("시간당 {}", pct(r))),
            sub: format!("최근 {look_h}시간"),
            ink: Ink::Primary,
        },
        Kpi {
            label: "예상",
            value: ahead,
            sub: sure.to_owned(),
            ink: ahead_ink,
        },
        Kpi {
            label: "초기화",
            value: reset,
            sub: left,
            ink: Ink::Primary,
        },
    ]
}

/// The list line under an account's name: `5시간 43% · 주간 12%`.
fn summary(e: &Entry, now: i64) -> String {
    e.series
        .iter()
        .take(2)
        .map(|s| format!("{} {:.0}%", window_name(&s.window), used_now(s, now)))
        .collect::<Vec<_>>()
        .join(" · ")
}

pub struct Input<'a> {
    pub entries: &'a [Entry],
    pub chosen: Option<Chosen>,
    /// Nothing read yet.
    pub loading: bool,
    pub now: i64,
    /// The first account the list shows (scrolled down).
    pub first: usize,
}

/// The window's controls and text, and the box the chart is drawn in (its labels go around it).
pub struct Screen {
    pub layout: Layout,
    pub plot: Option<Rect>,
    /// How many accounts the list has room for.
    pub rows: usize,
    /// The list's right edge (the wheel scrolls the list left of it).
    pub side: i32,
}

/// The smallest window content, 96-DPI pixels.
pub const MIN_W: i32 = 680;
pub const MIN_H: i32 = 440;
/// The content a window opens with.
pub const OPEN_W: i32 = 820;
pub const OPEN_H: i32 = 540;
const ROW: i32 = 46;

fn text(r: Rect, text: &str, ink: Ink, font: Font, align: Align) -> Item {
    Item::Text {
        r,
        text: text.into(),
        ink,
        font,
        align,
    }
}

fn choice(l: &mut Layout, r: Rect, options: Vec<(String, Hit)>, selected: usize) {
    let ow = r.w / options.len().max(1) as i32;
    for (i, (_, hit)) in options.iter().enumerate() {
        l.hits.push((Rect::new(r.x + ow * i as i32, r.y, ow, r.h), *hit));
    }
    l.items.push(Item::Choice { r, options, selected });
}

/// Everything in a window `w`×`h` (96-DPI pixels): the account list on the left; the chosen account's name, its
/// windows, how far back, four numbers and the chart on the right.
pub fn layout(w: i32, h: i32, input: &Input) -> Screen {
    let (w, h) = (w.max(MIN_W), h.max(MIN_H));
    let mut l = Layout::new(w, h);
    let side = if w >= 800 { 210 } else { 176 };
    // full rows while they fit, else one line each; more than that scroll
    let n = input.entries.len() as i32;
    let room = h - 20;
    let full = n * (ROW + 4) <= room;
    let (rh, gap) = if full { (ROW, 4) } else { (32, 2) };
    let rows = ((room + gap) / (rh + gap)).max(1) as usize;
    let first = input.first.min(input.entries.len().saturating_sub(rows));
    let mut y = 12;
    for (i, e) in input.entries.iter().enumerate().skip(first).take(rows) {
        let r = Rect::new(8, y, side - 8, rh);
        let active = input.chosen.is_some_and(|c| c.entry == i);
        l.items.push(Item::Row {
            r,
            active,
            hit: Hit::Entry(i),
        });
        l.hits.push((r, Hit::Entry(i)));
        l.items.push(Item::Logo {
            r: Rect::new(18, y + (rh - 18) / 2, 18, 18),
            vendor: e.vendor,
            mono: false,
        });
        let font = if active { Font::Heading } else { Font::Body };
        let title_y = if full { y + 6 } else { y + (rh - 18) / 2 };
        l.items.push(text(
            Rect::new(44, title_y, side - 50, 18),
            &e.title,
            Ink::Primary,
            font,
            Align::Left,
        ));
        if full {
            l.items.push(text(
                Rect::new(44, y + 25, side - 50, 15),
                &summary(e, input.now),
                Ink::Tertiary,
                Font::Small,
                Align::Left,
            ));
        }
        y += rh + gap;
    }
    let (x0, x1) = (side + 12, w - 16);
    let chosen = input
        .chosen
        .filter(|c| input.entries.get(c.entry).is_some_and(|e| c.series < e.series.len()));
    let Some(c) = chosen else {
        let msg = if input.loading {
            "불러오는 중…"
        } else {
            "아직 기록 없음"
        };
        l.items.push(text(
            Rect::new(x0, h / 2 - 10, x1 - x0, 20),
            msg,
            Ink::Tertiary,
            Font::Body,
            Align::Center,
        ));
        return Screen {
            layout: l,
            plot: None,
            rows,
            side,
        };
    };
    let e = &input.entries[c.entry];
    let s = &e.series[c.series];
    let sw = 168;
    l.items.push(text(
        Rect::new(x0, 14, x1 - x0 - sw - 12, 28),
        &e.title,
        Ink::Primary,
        Font::Title,
        Align::Left,
    ));
    let spans = Span::ALL
        .iter()
        .map(|s| (s.label().to_owned(), Hit::Span(*s)))
        .collect();
    let at = Span::ALL.iter().position(|s| *s == c.span).unwrap_or(0);
    choice(&mut l, Rect::new(x1 - sw, 14, sw, 28), spans, at);
    let windows: Vec<(String, Hit)> = e
        .series
        .iter()
        .enumerate()
        .map(|(i, s)| (window_name(&s.window), Hit::Limit(i)))
        .collect();
    let ww = (64 * windows.len() as i32).min(x1 - x0);
    choice(&mut l, Rect::new(x0, 50, ww, 28), windows, c.series);
    let (ky, kh, gap) = (90, 62, 8);
    let kw = (x1 - x0 - 3 * gap) / 4;
    for (i, k) in kpis(s, input.now).iter().enumerate() {
        let r = Rect::new(x0 + i as i32 * (kw + gap), ky, kw, kh);
        l.items.push(Item::Panel {
            r,
            surface: Surface::Card,
        });
        let inner = |dy: i32, hh: i32| Rect::new(r.x + 12, r.y + dy, r.w - 20, hh);
        l.items
            .push(text(inner(7, 15), k.label, Ink::Tertiary, Font::Small, Align::Left));
        let font = if i == 0 { Font::Hero } else { Font::Heading };
        l.items.push(text(inner(22, 22), &k.value, k.ink, font, Align::Left));
        l.items
            .push(text(inner(43, 15), &k.sub, Ink::Tertiary, Font::Small, Align::Left));
    }
    let card = Rect::new(x0, ky + kh + gap, x1 - x0, h - 12 - (ky + kh + gap));
    l.items.push(Item::Panel {
        r: card,
        surface: Surface::Card,
    });
    // room for the % labels on the left, "지금" above and the times below
    let plot = Rect::new(card.x + 44, card.y + 22, card.w - 44 - 16, card.h - 22 - 30);
    Screen {
        layout: l,
        plot: Some(plot),
        rows,
        side,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Sample;
    use crate::report::WindowView;

    const T: i64 = 1_796_600_000_000;
    const MIN: i64 = 60_000;

    fn view(vendor: Vendor, id: &str, name: &str, windows: &[(&str, Option<&str>)], hidden: bool) -> AccountView {
        AccountView {
            vendor,
            name: name.into(),
            id: id.into(),
            dir: None,
            in_config: true,
            windows: windows
                .iter()
                .map(|(w, g)| WindowView {
                    window: (*w).into(),
                    group: g.map(str::to_owned),
                    used_percent: 0.0,
                    resets_at: None,
                    resets_at_s: None,
                    measured_at: String::new(),
                    age_s: 0,
                    reset_passed: false,
                    stale: false,
                    source: String::new(),
                    forecast: None,
                })
                .collect(),
            note: None,
            failed: None,
            active: true,
            hidden,
        }
    }

    fn cache(rows: &[(Vendor, &str, Option<&str>, &str, f64)]) -> Cache {
        let mut c = Cache::default();
        for (k, (vendor, id, group, window, used)) in rows.iter().enumerate() {
            for m in 0..12 {
                c.add(&Sample {
                    t: T - (60 - m * 5) * MIN + k as i64,
                    vendor: *vendor,
                    account: (*id).into(),
                    window: (*window).into(),
                    group: group.map(str::to_owned),
                    used_percent: used + m as f64 * 2.0,
                    resets_at: Some(T / 1000 + 3 * 3600),
                    source: "test".into(),
                });
            }
        }
        c
    }

    fn sample_entries() -> Vec<Entry> {
        let views = [
            view(
                Vendor::Claude,
                "id:a",
                "개인",
                &[("five_hour", None), ("weekly", None)],
                false,
            ),
            view(Vendor::Claude, "id:b", "회사", &[("five_hour", None)], false),
            view(Vendor::Claude, "id:c", "숨김", &[("five_hour", None)], true),
            view(
                Vendor::Codex,
                "c:\\codex",
                "default",
                &[("weekly", None), ("five_hour", None)],
                false,
            ),
            view(
                Vendor::Agy,
                "id:g",
                "ab…1@gmail.com",
                &[("five_hour", Some("Gemini Pro")), ("five_hour", Some("Gemini Flash"))],
                false,
            ),
        ];
        let c = cache(&[
            (Vendor::Claude, "id:a", None, "five_hour", 10.0),
            (Vendor::Claude, "id:a", None, "weekly", 5.0),
            (Vendor::Claude, "id:b", None, "five_hour", 1.0),
            (Vendor::Claude, "id:c", None, "five_hour", 1.0),
            (Vendor::Codex, "c:\\codex", None, "five_hour", 20.0),
            (Vendor::Codex, "c:\\codex", None, "weekly", 30.0),
            (Vendor::Agy, "id:g", Some("Gemini Pro"), "five_hour", 3.0),
            (Vendor::Agy, "id:g", Some("Gemini Flash"), "five_hour", 4.0),
        ]);
        entries(&views, &c, T)
    }

    #[test]
    fn accounts_stay_apart_hidden_ones_are_left_out_and_names_follow_the_panel() {
        let e = sample_entries();
        let titles: Vec<&str> = e.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Claude · 개인", "Claude · 회사", "GPT", "Gemini Pro", "Gemini Flash"]
        );
        // shortest window first, each with its own readings and a forecast
        assert_eq!(e[2].series[0].window, "five_hour");
        assert_eq!(e[2].series[0].points[0].used, 20.0);
        assert!(e[0].series.iter().all(|s| s.forecast.is_some()));
        assert_eq!(e[0].series.len(), 2);
    }

    #[test]
    fn a_pick_survives_new_data_and_defaults_to_the_account_in_use() {
        let mut e = sample_entries();
        e[0].active = false;
        let mut pick = Pick::default();
        let c = pick.resolve(&e).unwrap();
        assert_eq!((c.entry, c.series, c.span), (1, 0, Span::Day), "first account in use");
        assert!(pick.apply(Hit::Entry(2), &e));
        assert!(pick.apply(Hit::Limit(1), &e));
        let c = pick.resolve(&e).unwrap();
        assert_eq!(
            (c.entry, c.series, c.span),
            (2, 1, Span::Week),
            "weekly opens on a week"
        );
        assert!(pick.apply(Hit::Span(Span::Month), &e));
        // the list changed order: still the same account and window
        e.swap(0, 2);
        let c = pick.resolve(&e).unwrap();
        assert_eq!((e[c.entry].title.as_str(), c.series, c.span), ("GPT", 1, Span::Month));
        assert!(!pick.apply(Hit::Span(Span::Month), &e), "same again: no change");
    }

    #[test]
    fn numbers_say_where_it_is_headed() {
        let s = |outlook, confidence| Series {
            window: "five_hour".into(),
            points: vec![Point {
                t: T - 2 * MIN,
                used: 62.0,
                resets_at: Some(T / 1000 + 2 * 3600),
            }],
            forecast: Some(Forecast {
                outlook,
                confidence,
                rate_per_hour: Some(4.26),
                bins: 9,
                span_min: 55.0,
            }),
        };
        let k = kpis(&s(Outlook::RunsOut { at_ms: T + 3_600_000 }, Confidence::Medium), T);
        assert_eq!(k[0].value, "62%");
        assert_eq!(k[0].sub, "2분 전");
        assert_eq!(k[1].value, "시간당 4.3%");
        assert_eq!(k[1].sub, "최근 1시간");
        assert!(k[2].value.ends_with("바닥"), "{}", k[2].value);
        assert_eq!((k[2].sub.as_str(), k[2].ink), ("신뢰 보통", Ink::Level(Level::Danger)));
        assert_eq!(k[3].sub, "2h 0m 남음");
        let k = kpis(
            &s(
                Outlook::ResetsFirst {
                    projected_at_reset: 71.4,
                },
                Confidence::High,
            ),
            T,
        );
        assert_eq!(k[2].value, "초기화 때 71%");
        // after the reset: nothing used in the new window yet
        let k = kpis(&s(Outlook::ResetPassed, Confidence::None), T + 3 * 3_600_000);
        assert_eq!((k[0].value.as_str(), k[0].sub.as_str()), ("0%", "초기화됨"));
        assert_eq!(k[3].sub, "지남");
        assert_eq!(window_name("1440m"), "24시간");
        assert_eq!(window_name("90m"), "90분");
    }

    /// A month of readings (about 1,700 a day, as now) read and turned into the window's lists. Timing only means
    /// something in a release build: `cargo test --release --lib -- --ignored a_month --nocapture`.
    #[test]
    #[ignore]
    fn a_month_of_readings_loads_quickly() {
        use crate::store::Store;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("samples")).unwrap();
        let now = crate::time::now_ms();
        let keys = [
            (Vendor::Claude, "id:a", "five_hour"),
            (Vendor::Claude, "id:a", "weekly"),
            (Vendor::Codex, "c:\\codex", "five_hour"),
            (Vendor::Codex, "c:\\codex", "weekly"),
            (Vendor::Agy, "id:g", "five_hour"),
            (Vendor::OpenCode, "opencode", "monthly"),
        ];
        let mut lines = 0;
        for day in 0..30 {
            let mut text = String::new();
            let start = now - (30 - day) * 86_400_000;
            for i in 0..1_700 {
                let (vendor, account, window) = keys[i as usize % keys.len()];
                let s = Sample {
                    t: start + i * 50_000,
                    vendor,
                    account: account.into(),
                    window: window.into(),
                    group: None,
                    used_percent: (i % 100) as f64,
                    resets_at: Some((start + (i / 360 + 1) * 18_000_000) / 1000),
                    source: "statusline".into(),
                };
                text.push_str(&serde_json::to_string(&s).unwrap());
                text.push('\n');
                lines += 1;
            }
            let name = crate::time::day_of(start);
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.path().join("samples").join(format!("{name}.jsonl")))
                .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()))
                .unwrap();
        }
        let store = Store::new(dir.path().to_path_buf());
        let views: Vec<AccountView> = keys
            .iter()
            .map(|(v, id, w)| view(*v, id, id, &[(*w, None)], false))
            .collect();
        let t = std::time::Instant::now();
        let mut cache = Cache::default();
        cache.read_new(&store).unwrap();
        let read = t.elapsed();
        let e = entries(&views, &cache, now);
        let all = t.elapsed();
        let points: usize = cache.series.values().map(Vec::len).sum();
        println!(
            "{lines} lines: read {:.1} ms, lists {:.1} ms, {points} points ≈ {:.2} MB",
            read.as_secs_f64() * 1000.0,
            (all - read).as_secs_f64() * 1000.0,
            (points * size_of::<Point>()) as f64 / 1_048_576.0
        );
        assert!(!e.is_empty());
        // then a minute later only the newest day is read again
        let t = std::time::Instant::now();
        cache.read_new(&store).unwrap();
        println!("refresh {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    }

    #[test]
    fn a_long_list_shrinks_then_scrolls_and_every_account_can_be_reached() {
        let one = sample_entries().remove(2);
        let many: Vec<Entry> = (0..20)
            .map(|i| Entry {
                id: format!("c{i}"),
                ..one.clone()
            })
            .collect();
        let at = |first| {
            layout(
                MIN_W,
                MIN_H,
                &Input {
                    entries: &many,
                    chosen: Pick::default().resolve(&many),
                    loading: false,
                    now: T,
                    first,
                },
            )
        };
        let top = at(0);
        assert!(top.rows >= 12, "{}", top.rows);
        let mut reached: Vec<usize> = Vec::new();
        for first in 0..many.len() {
            let s = at(first);
            for (r, h) in &s.layout.hits {
                if let Hit::Entry(i) = h {
                    assert!(r.bottom() <= MIN_H, "row {i} below the window");
                    reached.push(*i);
                }
            }
        }
        reached.sort_unstable();
        reached.dedup();
        assert_eq!(reached.len(), many.len());
    }

    #[test]
    fn readings_of_an_ended_window_and_raw_addresses_are_left_out() {
        let views = [
            view(Vendor::Codex, "c:\\a", "a", &[("five_hour", None)], false),
            view(
                Vendor::Codex,
                "c:\\me@example.com",
                "me@example.com",
                &[("five_hour", None)],
                false,
            ),
        ];
        let mut c = cache(&[
            (Vendor::Codex, "c:\\a", None, "five_hour", 10.0),
            (Vendor::Codex, "c:\\me@example.com", None, "five_hour", 10.0),
        ]);
        // an idle session reports the old window after it reset
        c.add(&Sample {
            t: T,
            vendor: Vendor::Codex,
            account: "c:\\a".into(),
            window: "five_hour".into(),
            group: None,
            used_percent: 80.0,
            resets_at: Some(T / 1000 - 60),
            source: "rollout".into(),
        });
        let e = entries(&views, &c, T);
        assert!(e[0].series[0].points.iter().all(|p| p.used != 80.0));
        assert!(
            e.iter().all(|e| !e.title.contains("me@example.com")),
            "{:?}",
            e[1].title
        );
    }

    #[test]
    fn everything_fits_at_the_smallest_and_the_opening_size() {
        let e = sample_entries();
        for (w, h) in [(MIN_W, MIN_H), (OPEN_W, OPEN_H), (1400, 900)] {
            let chosen = Pick::default().resolve(&e);
            let s = layout(
                w,
                h,
                &Input {
                    entries: &e,
                    chosen,
                    loading: false,
                    now: T,
                    first: 0,
                },
            );
            for item in &s.layout.items {
                let r = item.rect();
                assert!(
                    r.x >= 0 && r.y >= 0 && r.right() <= w && r.bottom() <= h,
                    "{w}x{h}: {item:?}"
                );
            }
            let plot = s.plot.unwrap();
            assert!(plot.w >= 300 && plot.h >= 140, "{w}x{h}: {plot:?}");
            // every account, every window of the chosen one and every span can be clicked
            for i in 0..e.len() {
                assert!(s.layout.hits.iter().any(|(_, h)| *h == Hit::Entry(i)));
            }
            assert!(s.layout.hits.iter().any(|(_, h)| *h == Hit::Limit(1)));
            assert!(s.layout.hits.iter().any(|(_, h)| *h == Hit::Span(Span::Month)));
            // hit boxes do not overlap the chart
            assert!(
                s.layout
                    .hits
                    .iter()
                    .all(|(r, _)| r.bottom() <= plot.y || r.right() <= plot.x)
            );
        }
        let empty = layout(
            OPEN_W,
            OPEN_H,
            &Input {
                entries: &[],
                chosen: None,
                loading: true,
                now: T,
                first: 0,
            },
        );
        assert!(empty.plot.is_none());
        assert!(
            empty
                .layout
                .items
                .iter()
                .any(|i| matches!(i, Item::Text { text, .. } if text == "불러오는 중…"))
        );
    }
}
