//! The analysis window's view: the accounts the panel shows with each window's readings and forecast; a card per
//! account (its windows now, what is left, where it is headed) that shows or hides its lines; and where everything goes
//! (96-DPI pixels; the window multiplies by its scale). Pure, so it is tested without a screen.

use std::collections::BTreeSet;

use crate::chart::{self, Cache, Frame, Point, Span, View};
use crate::identity::mask_email;
use crate::line::tool_label;
use crate::model::{FIVE_HOUR, MONTHLY, Vendor, WEEKLY, window_rank};
use crate::panel_layout::{Align, Font, Hit, Ink, Item, Layout, Rect, Surface};
use crate::predict::{Forecast, Outlook};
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

/// An account (one model group of it) and its windows, shortest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub vendor: Vendor,
    pub id: String,
    pub group: Option<String>,
    pub title: String,
    /// Its account is the one logged in now.
    pub active: bool,
    /// Its colour on the chart (an index into the theme's series colours).
    pub colour: u8,
    pub series: Vec<Series>,
}

/// What names an entry across new data.
pub type EntryKey = (Vendor, String, Option<String>);

impl Entry {
    pub fn key(&self) -> EntryKey {
        (self.vendor, self.id.clone(), self.group.clone())
    }
}

/// The colour slot of an entry: each tool its own hue, a second account of it another shade.
fn colour_for(vendor: Vendor, group: &str, nth: usize) -> u8 {
    let pair = |a: u8, b: u8| if nth == 0 { a } else { b };
    match vendor {
        Vendor::Claude => pair(0, 1),
        Vendor::Codex => pair(2, 3),
        Vendor::Agy if group.is_empty() || group.contains("Gemini") => pair(4, 5),
        Vendor::Agy => pair(6, 9),
        Vendor::OpenCode => pair(7, 8),
    }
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
                        .filter(|p| p.t <= now_ms && p.resets_at.is_none_or(|r| r * 1000 > p.t))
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
                    // the other accounts of the same tool before this one take the first shades
                    let slot = colour_for(v.vendor, group, 0);
                    let others: BTreeSet<&str> = out
                        .iter()
                        .filter(|e| colour_for(e.vendor, e.group.as_deref().unwrap_or(""), 0) == slot && e.id != v.id)
                        .map(|e| e.id.as_str())
                        .collect();
                    let colour = colour_for(v.vendor, group, others.len());
                    out.push(Entry {
                        vendor: v.vendor,
                        id: v.id.clone(),
                        group: w.group.clone(),
                        title: tool_label(v.vendor, group),
                        active: v.active,
                        colour,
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
pub fn used_now(s: &Series, now: i64) -> f64 {
    match s.points.last() {
        Some(p) if p.resets_at.is_none_or(|r| r * 1000 > now) => p.used,
        _ => 0.0,
    }
}

/// Which windows the chart draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Windows {
    #[default]
    All,
    FiveHour,
    /// Weekly and longer.
    Longer,
}

impl Windows {
    pub const ALL: [(Windows, &'static str); 3] = [
        (Windows::All, "전체"),
        (Windows::FiveHour, "5시간"),
        (Windows::Longer, "주간"),
    ];

    pub fn shows(self, window: &str) -> bool {
        match self {
            Windows::All => true,
            Windows::FiveHour => window == FIVE_HOUR,
            Windows::Longer => window != FIVE_HOUR,
        }
    }
}

/// What the chart shows: the accounts whose lines are hidden, the windows, and the time.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub hidden: BTreeSet<EntryKey>,
    pub windows: Windows,
    pub view: View,
}

impl Default for Shown {
    fn default() -> Shown {
        Shown {
            hidden: BTreeSet::new(),
            windows: Windows::All,
            view: View::Span(Span::Day),
        }
    }
}

impl Shown {
    pub fn visible(&self, e: &Entry) -> bool {
        !self.hidden.contains(&e.key())
    }

    /// A line the chart draws.
    pub fn draws(&self, e: &Entry, s: &Series) -> bool {
        self.visible(e) && self.windows.shows(&s.window)
    }

    /// A click on card `i`: shows or hides its lines. `solo` (Ctrl+click): only its lines, or every line again when
    /// only its are shown.
    pub fn toggle(&mut self, entries: &[Entry], i: usize, solo: bool) {
        let Some(e) = entries.get(i) else {
            return;
        };
        let key = e.key();
        if solo {
            let alone = entries.iter().all(|x| (x.key() == key) == self.visible(x));
            self.hidden = if alone {
                BTreeSet::new()
            } else {
                entries.iter().map(Entry::key).filter(|k| *k != key).collect()
            };
        } else if !self.hidden.remove(&key) {
            self.hidden.insert(key);
        }
    }
}

/// The line under a card's name: when a window runs out, else what it will be at the reset when that is high, else
/// when the first window resets, else how old the reading is.
pub fn outlook(e: &Entry, now: i64) -> (String, Ink) {
    let live = |s: &&Series| {
        s.points
            .last()
            .is_some_and(|p| p.resets_at.is_some_and(|r| r * 1000 > now))
    };
    let runs_out = e
        .series
        .iter()
        .filter(live)
        .filter_map(|s| match s.forecast.as_ref()?.outlook {
            Outlook::RunsOut { at_ms } => Some(at_ms),
            _ => None,
        })
        .min();
    if let Some(at) = runs_out {
        return (
            format!("{} 바닥 예상", time::local_short(at / 1000, now)),
            Ink::Level(Level::Danger),
        );
    }
    let high = e
        .series
        .iter()
        .filter(live)
        .filter_map(|s| match s.forecast.as_ref()?.outlook {
            Outlook::ResetsFirst { projected_at_reset: v } | Outlook::Steady { at_reset: v } => Some(v),
            _ => None,
        })
        .fold(f64::NAN, f64::max);
    if high >= 60.0 {
        return (format!("초기화 때 {high:.0}% 예상"), Ink::Level(level_of(high)));
    }
    if let Some(r) = e.series.iter().filter(live).find_map(|s| s.points.last()?.resets_at) {
        return (format!("{} 뒤 초기화", countdown(r, now)), Ink::Tertiary);
    }
    let newest = e.series.iter().filter_map(|s| s.points.last()).map(|p| p.t).max();
    (
        newest.map_or_else(String::new, |t| time::ago((now - t) / 1000)),
        Ink::Tertiary,
    )
}

/// How many readings the lines drawn have in the frame.
pub fn readings_in(entries: &[Entry], shown: &Shown, f: &Frame) -> usize {
    entries
        .iter()
        .flat_map(|e| e.series.iter().filter(move |s| shown.draws(e, s)))
        .map(|s| {
            let a = s.points.partition_point(|p| p.t < f.t0);
            let b = s.points.partition_point(|p| p.t <= f.t1);
            b.saturating_sub(a)
        })
        .sum()
}

pub struct Input<'a> {
    pub entries: &'a [Entry],
    pub shown: &'a Shown,
    /// Nothing read yet.
    pub loading: bool,
    pub now: i64,
    /// The first card in the strip (scrolled along).
    pub card_first: usize,
}

/// The window's controls and text, and the boxes the window draws itself: the chart and the range bar.
pub struct Screen {
    pub layout: Layout,
    pub plot: Option<Rect>,
    pub brush: Option<Rect>,
    /// The card strip, and how far along it is scrolled.
    pub cards: Rect,
    pub card_first: usize,
}

/// The smallest window content, 96-DPI pixels.
pub const MIN_W: i32 = 680;
pub const MIN_H: i32 = 440;
/// The content a window opens with.
pub const OPEN_W: i32 = 960;
pub const OPEN_H: i32 = 600;
const CARD_MIN_W: i32 = 176;
const PAD: i32 = 12;
// Segoe MDL2 Assets
const GLYPH_LEFT: char = '\u{E76B}';
const GLYPH_RIGHT: char = '\u{E76C}';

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

/// One card: name and colour, its first two windows as meters with what is left, and (when tall) where it is headed.
fn card(l: &mut Layout, r: Rect, e: &Entry, i: usize, visible: bool, tall: bool, now: i64) {
    l.items.push(Item::Panel {
        r,
        surface: Surface::Card,
    });
    l.hits.push((r, Hit::Card(i)));
    let ink = if visible { Ink::Primary } else { Ink::Tertiary };
    l.items.push(Item::Logo {
        r: Rect::new(r.x + 10, r.y + 9, 16, 16),
        vendor: e.vendor,
        mono: !visible,
    });
    l.items.push(text(
        Rect::new(r.x + 32, r.y + 8, r.w - 58, 18),
        &e.title,
        ink,
        Font::Heading,
        Align::Left,
    ));
    if visible {
        l.items.push(text(
            Rect::new(r.right() - 24, r.y + 8, 14, 18),
            "✓",
            Ink::Series(e.colour),
            Font::Heading,
            Align::Center,
        ));
    }
    for (k, s) in e.series.iter().take(2).enumerate() {
        let y = r.y + 30 + k as i32 * 18;
        let line_ink = if visible { Ink::Series(e.colour) } else { Ink::Tertiary };
        l.items.push(Item::Swatch {
            r: Rect::new(r.x + 10, y + 7, 14, 2),
            ink: line_ink,
            dashed: s.window != FIVE_HOUR,
        });
        l.items.push(text(
            Rect::new(r.x + 28, y, 36, 16),
            &window_name(&s.window),
            Ink::Tertiary,
            Font::Small,
            Align::Left,
        ));
        let used = used_now(s, now);
        let meter = Rect::new(r.x + 66, y, r.w - 76, 16);
        l.items.push(Item::Meter {
            r: meter,
            used: Some(used),
            ink: line_ink,
        });
        l.items.push(text(
            Rect::new(meter.x + 6, y, meter.w - 10, 16),
            &format!("{used:.0}% · 잔여 {:.0}%", (100.0 - used).max(0.0)),
            ink,
            Font::Small,
            Align::Left,
        ));
    }
    if tall {
        let (line, out_ink) = outlook(e, now);
        l.items.push(text(
            Rect::new(r.x + 10, r.y + 67, r.w - 20, 14),
            &line,
            if visible { out_ink } else { Ink::Tertiary },
            Font::Small,
            Align::Left,
        ));
    }
}

/// Everything in a window `w`×`h` (96-DPI pixels): a strip of cards, the chart, and under it which windows, how far
/// back, the range bar, and the dates shown with how many readings.
pub fn layout(w: i32, h: i32, input: &Input) -> Screen {
    let (w, h) = (w.max(MIN_W), h.max(MIN_H));
    let mut l = Layout::new(w, h);
    let tall = h >= 520;
    let card_h = if tall { 88 } else { 70 };
    let strip = Rect::new(PAD, 10, w - 2 * PAD, card_h);
    let n = input.entries.len();
    let gap = 8;
    let fits = |avail: i32| ((avail + gap) / (CARD_MIN_W + gap)).max(1) as usize;
    let mut first = 0;
    if n > 0 {
        let (area, count) = if n <= fits(strip.w) {
            (strip, n)
        } else {
            // more cards than fit: arrows at both ends, the strip scrolls
            let arrow = 24;
            l.items.push(Item::Button {
                r: Rect::new(strip.x, strip.y + (card_h - 28) / 2, arrow, 28),
                glyph: GLYPH_LEFT,
                on: false,
                hit: Hit::CardPage(-1),
            });
            l.hits
                .push((Rect::new(strip.x, strip.y, arrow, card_h), Hit::CardPage(-1)));
            l.items.push(Item::Button {
                r: Rect::new(strip.right() - arrow, strip.y + (card_h - 28) / 2, arrow, 28),
                glyph: GLYPH_RIGHT,
                on: false,
                hit: Hit::CardPage(1),
            });
            l.hits.push((
                Rect::new(strip.right() - arrow, strip.y, arrow, card_h),
                Hit::CardPage(1),
            ));
            let inner = Rect::new(strip.x + arrow + 4, strip.y, strip.w - 2 * (arrow + 4), card_h);
            (inner, fits(inner.w))
        };
        first = input.card_first.min(n - count);
        let cw = ((area.w - gap * (count as i32 - 1)) / count as i32).min(260);
        for (k, (i, e)) in input.entries.iter().enumerate().skip(first).take(count).enumerate() {
            let r = Rect::new(area.x + k as i32 * (cw + gap), area.y, cw, card_h);
            card(&mut l, r, e, i, input.shown.visible(e), tall, input.now);
        }
    }
    // from the bottom: the dates line, then the controls row
    let foot = Rect::new(PAD, h - 8 - 16, w - 2 * PAD, 16);
    let row = Rect::new(PAD, foot.y - 6 - 26, w - 2 * PAD, 26);
    let top = strip.bottom() + 10;
    let card = Rect::new(PAD, top, w - 2 * PAD, row.y - 8 - top);
    l.items.push(Item::Panel {
        r: card,
        surface: Surface::Card,
    });
    if n == 0 {
        let msg = if input.loading {
            "불러오는 중…"
        } else {
            "아직 기록 없음"
        };
        l.items.push(text(
            Rect::new(card.x, card.y + card.h / 2 - 10, card.w, 20),
            msg,
            Ink::Tertiary,
            Font::Body,
            Align::Center,
        ));
        return Screen {
            layout: l,
            plot: None,
            brush: None,
            cards: strip,
            card_first: first,
        };
    }
    l.items.push(text(
        Rect::new(card.x + 12, card.y + 6, 120, 14),
        "사용률 %",
        Ink::Tertiary,
        Font::Small,
        Align::Left,
    ));
    let plot = Rect::new(card.x + 44, card.y + 28, card.w - 44 - 18, card.h - 28 - 38);
    let windows = Windows::ALL
        .iter()
        .map(|(v, name)| ((*name).to_owned(), Hit::Windows(*v)))
        .collect();
    let at = Windows::ALL
        .iter()
        .position(|(v, _)| *v == input.shown.windows)
        .unwrap_or(0);
    choice(&mut l, Rect::new(row.x, row.y, 156, row.h), windows, at);
    let spans = Span::ALL
        .iter()
        .map(|s| (s.label().to_owned(), Hit::Span(*s)))
        .collect();
    let picked = input
        .shown
        .view
        .span()
        .and_then(|s| Span::ALL.iter().position(|x| *x == s))
        .unwrap_or(usize::MAX);
    choice(&mut l, Rect::new(row.x + 166, row.y, 144, row.h), spans, picked);
    let bx = row.x + 166 + 144 + 14;
    let brush = Rect::new(bx, row.y + 3, row.right() - bx, row.h - 6);
    let f = input.shown.view.frame(input.now);
    let off = chart::local_offset_ms(input.now);
    l.items.push(text(
        Rect::new(foot.x, foot.y, foot.w - 140, foot.h),
        &format!("{} – {}", chart::when(f.t0, off), chart::when(f.t1, off)),
        Ink::Tertiary,
        Font::Small,
        Align::Left,
    ));
    let count = readings_in(input.entries, input.shown, &f);
    l.items.push(text(
        Rect::new(foot.right() - 140, foot.y, 140, foot.h),
        &format!("기록 {count}건"),
        Ink::Tertiary,
        Font::Small,
        Align::Right,
    ));
    Screen {
        layout: l,
        plot: Some(plot),
        brush: Some(brush),
        cards: strip,
        card_first: first,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Sample;
    use crate::predict::Confidence;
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
    fn accounts_stay_apart_with_their_own_colours_and_hidden_ones_are_left_out() {
        let e = sample_entries();
        let titles: Vec<&str> = e.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Claude · 개인", "Claude · 회사", "GPT", "Gemini Pro", "Gemini Flash"]
        );
        let colours: Vec<u8> = e.iter().map(|e| e.colour).collect();
        assert_eq!(
            colours,
            [0, 1, 2, 4, 4],
            "a second Claude account gets the second Claude colour"
        );
        assert_eq!(e[2].series[0].window, "five_hour");
        assert_eq!(e[2].series[0].points[0].used, 20.0);
        assert!(e[0].series.iter().all(|s| s.forecast.is_some()));
    }

    #[test]
    fn cards_toggle_their_lines_and_ctrl_shows_one_alone_then_all_again() {
        let e = sample_entries();
        let mut s = Shown::default();
        s.toggle(&e, 1, false);
        assert!(!s.visible(&e[1]) && s.visible(&e[0]));
        s.toggle(&e, 1, false);
        assert!(s.visible(&e[1]));
        s.toggle(&e, 2, true);
        assert!(e.iter().enumerate().all(|(i, x)| s.visible(x) == (i == 2)), "only GPT");
        s.toggle(&e, 2, true);
        assert!(e.iter().all(|x| s.visible(x)), "everything again");
        s.windows = Windows::FiveHour;
        assert!(s.draws(&e[0], &e[0].series[0]) && !s.draws(&e[0], &e[0].series[1]));
    }

    #[test]
    fn the_card_line_says_where_it_is_headed() {
        let s = |outlook| Series {
            window: "five_hour".into(),
            points: vec![Point {
                t: T - 2 * MIN,
                used: 62.0,
                resets_at: Some(T / 1000 + 2 * 3600),
            }],
            forecast: Some(Forecast {
                outlook,
                confidence: Confidence::Medium,
                rate_per_hour: Some(4.0),
                bins: 9,
                span_min: 55.0,
            }),
        };
        let e = |outlook| Entry {
            vendor: Vendor::Claude,
            id: "id:a".into(),
            group: None,
            title: "Claude".into(),
            active: true,
            colour: 0,
            series: vec![s(outlook)],
        };
        let (line, ink) = outlook(&e(Outlook::RunsOut { at_ms: T + 3_600_000 }), T);
        assert!(line.ends_with("바닥 예상"), "{line}");
        assert_eq!(ink, Ink::Level(Level::Danger));
        let (line, _) = outlook(
            &e(Outlook::ResetsFirst {
                projected_at_reset: 71.4,
            }),
            T,
        );
        assert_eq!(line, "초기화 때 71% 예상");
        let (line, _) = outlook(
            &e(Outlook::ResetsFirst {
                projected_at_reset: 20.0,
            }),
            T,
        );
        assert_eq!(line, "2h 0m 뒤 초기화");
        // after the reset: nothing to say about the old window but its age
        let (line, _) = outlook(&e(Outlook::ResetPassed), T + 3 * 3_600_000);
        assert_eq!(line, "3시간 전");
        assert_eq!(window_name("1440m"), "24시간");
    }

    fn many(n: usize) -> Vec<Entry> {
        let one = sample_entries().remove(2);
        (0..n)
            .map(|i| Entry {
                id: format!("c{i}"),
                ..one.clone()
            })
            .collect()
    }

    #[test]
    fn everything_fits_from_the_smallest_size_up_with_one_to_ten_accounts() {
        for n in [1, 5, 10] {
            let e = many(n);
            let shown = Shown::default();
            for (w, h) in [(MIN_W, MIN_H), (OPEN_W, OPEN_H), (1400, 900)] {
                for first in [0, 3, 99] {
                    let s = layout(
                        w,
                        h,
                        &Input {
                            entries: &e,
                            shown: &shown,
                            loading: false,
                            now: T,
                            card_first: first,
                        },
                    );
                    for item in &s.layout.items {
                        let r = item.rect();
                        assert!(
                            r.x >= 0 && r.y >= 0 && r.right() <= w && r.bottom() <= h,
                            "{n} {w}x{h}: {item:?}"
                        );
                    }
                    let plot = s.plot.unwrap();
                    assert!(plot.w >= 580 && plot.h >= 200, "{n} {w}x{h}: {plot:?}");
                    let brush = s.brush.unwrap();
                    assert!(brush.w >= 250 && brush.y > plot.bottom());
                    // the cards do not overlap each other, the arrows or the chart
                    let cards: Vec<Rect> = s
                        .layout
                        .hits
                        .iter()
                        .filter(|(_, h)| matches!(h, Hit::Card(_) | Hit::CardPage(_)))
                        .map(|(r, _)| *r)
                        .collect();
                    for (a, ra) in cards.iter().enumerate() {
                        assert!(ra.bottom() < plot.y);
                        for rb in &cards[a + 1..] {
                            assert!(ra.right() <= rb.x || rb.right() <= ra.x, "{n} {w}x{h}");
                        }
                    }
                    assert!(s.card_first < n);
                }
            }
        }
        // every card can be reached by scrolling
        let e = many(10);
        let shown = Shown::default();
        let mut seen = BTreeSet::new();
        for first in 0..10 {
            let s = layout(
                MIN_W,
                MIN_H,
                &Input {
                    entries: &e,
                    shown: &shown,
                    loading: false,
                    now: T,
                    card_first: first,
                },
            );
            for (_, h) in &s.layout.hits {
                if let Hit::Card(i) = h {
                    seen.insert(*i);
                }
            }
        }
        assert_eq!(seen.len(), 10);
    }

    #[test]
    fn the_dates_and_the_number_of_readings_follow_the_view() {
        let e = sample_entries();
        let mut shown = Shown::default();
        let f = shown.view.frame(T);
        let all = readings_in(&e, &shown, &f);
        assert_eq!(
            all,
            12 * 7,
            "every reading of the lines drawn (the hidden account is not in the list)"
        );
        shown.toggle(&e, 0, false);
        assert_eq!(readings_in(&e, &shown, &f), 12 * 5);
        let empty = layout(
            OPEN_W,
            OPEN_H,
            &Input {
                entries: &[],
                shown: &shown,
                loading: true,
                now: T,
                card_first: 0,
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

    #[test]
    fn raw_addresses_never_show() {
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
        let c = cache(&[
            (Vendor::Codex, "c:\\a", None, "five_hour", 10.0),
            (Vendor::Codex, "c:\\me@example.com", None, "five_hour", 10.0),
        ]);
        let e = entries(&views, &c, T);
        assert!(
            e.iter().all(|e| !e.title.contains("me@example.com")),
            "{:?}",
            e[1].title
        );
    }

    /// A month of readings (about 1,700 a day, as now) read, turned into the window's lists and drawn as lines. Timing
    /// only means something in a release build: `cargo test --release --lib -- --ignored a_month --nocapture`.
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
        // every series over the month as lines thinned to 900 columns: what one paint does
        let t2 = std::time::Instant::now();
        let f = View::Span(Span::Month).frame(now);
        let mut corners = 0;
        for x in &e {
            for s in &x.series {
                for seg in chart::segments(&s.points, &s.window, now) {
                    corners += chart::thin(&seg.pts, f.t0, f.t1, 900).len();
                }
            }
        }
        let paint = t2.elapsed();
        let points: usize = cache.series.values().map(Vec::len).sum();
        println!(
            "{lines} lines: read {:.1} ms, lists {:.1} ms, lines {:.1} ms ({corners} corners), {points} points ≈ {:.2} MB",
            read.as_secs_f64() * 1000.0,
            (all - read).as_secs_f64() * 1000.0,
            paint.as_secs_f64() * 1000.0,
            (points * size_of::<Point>()) as f64 / 1_048_576.0
        );
        assert!(!e.is_empty());
        let t = std::time::Instant::now();
        cache.read_new(&store).unwrap();
        println!("refresh {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    }
}
