//! The analysis window's chart, pure so it is tested without a screen: each account window's readings as a line
//! (straight from reading to reading, dim across a long unseen stretch, held to now), one line per window (a reset ends
//! it), the forecast ahead of now, the time shown and how zooming and the range bar move it, time labels, and which
//! line the pointer is on.

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Local, TimeZone, Timelike};

use crate::model::{Sample, Vendor, window_rank};
use crate::predict::{self, Confidence, Forecast, Outlook};
use crate::store::{KEEP_DAYS, Store};

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;
/// Readings older than this are not kept: as many days as the store keeps.
pub const KEEP_MS: i64 = KEEP_DAYS * DAY;
/// The forecast never looks further back than this (the longest lookback, see `predict::lookback_ms`).
const FORECAST_MS: i64 = 48 * HOUR;

/// How far back the chart reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Day,
    Week,
    Month,
}

impl Span {
    pub const ALL: [Span; 3] = [Span::Day, Span::Week, Span::Month];

    pub fn ms(self) -> i64 {
        match self {
            Span::Day => DAY,
            Span::Week => 7 * DAY,
            Span::Month => 30 * DAY,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Span::Day => "1일",
            Span::Week => "1주",
            Span::Month => "1달",
        }
    }

    /// What a window opens on: a day for windows up to 5 hours, a week up to a week, else a month.
    pub fn for_window(window: &str) -> Span {
        match window_rank(window) {
            m if m <= 300 => Span::Day,
            m if m <= 10_080 => Span::Week,
            _ => Span::Month,
        }
    }
}

/// One reading, small: a month of every account fits in about a megabyte.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub t: i64,
    pub used: f64,
    /// Epoch seconds.
    pub resets_at: Option<i64>,
}

impl Point {
    fn reset_ms(&self) -> Option<i64> {
        self.resets_at.map(|r| r * 1000)
    }
}

/// Every account window's readings, oldest first, kept up to date by adding what was appended to the day files since
/// the last read. Keyed strictly by `Sample::key`: readings from before logins were told apart stay under their old key
/// and are never shown as a login's.
#[derive(Clone, Debug, Default)]
pub struct Cache {
    pub series: BTreeMap<String, Vec<Point>>,
    /// Bytes read so far per day file.
    cursor: BTreeMap<String, u64>,
}

impl Cache {
    /// Adds what was appended to the store's day files since the last call: every kept day the first time (also the
    /// day the 30 days start in, whose earlier readings say where the line starts), then only new lines, wherever
    /// they were written.
    pub fn read_new(&mut self, store: &Store) -> std::io::Result<()> {
        let mut cursor = std::mem::take(&mut self.cursor);
        let r = store.for_each_new_sample(&mut cursor, |s| {
            self.add(&s);
        });
        self.cursor = cursor;
        r
    }

    /// Adds a reading; one at the same time as a kept one replaces it (the later write wins, as in `latest.json`).
    /// Whether anything changed.
    pub fn add(&mut self, s: &Sample) -> bool {
        // taken after its own window reset (an idle session): it says nothing about any window
        if s.resets_at.is_some_and(|r| r * 1000 <= s.t) {
            return false;
        }
        let key = s.key();
        let v = match self.series.get_mut(&key) {
            Some(v) => v,
            None => self.series.entry(key).or_default(),
        };
        let p = Point {
            t: s.t,
            used: s.used_percent,
            resets_at: s.resets_at,
        };
        let i = v.partition_point(|q| q.t < s.t);
        match v.get_mut(i) {
            Some(q) if q.t == s.t => {
                let changed = *q != p;
                *q = p;
                changed
            }
            _ => {
                v.insert(i, p);
                true
            }
        }
    }

    /// Drops readings older than kept, except the last one before (the value the line starts from).
    pub fn prune(&mut self, now_ms: i64) {
        let cut = now_ms - KEEP_MS;
        for v in self.series.values_mut() {
            let k = v.partition_point(|p| p.t < cut);
            if k > 1 {
                v.drain(..k - 1);
            }
        }
    }
}

/// The forecast of one window from its readings, made as `headroom status` makes it.
pub fn forecast(points: &[Point], vendor: Vendor, window: &str, now_ms: i64) -> Option<Forecast> {
    let last = points.last()?;
    let from = points.partition_point(|p| p.t < last.t - FORECAST_MS);
    let history: Vec<Sample> = points[from..]
        .iter()
        .map(|p| Sample {
            t: p.t,
            vendor,
            account: String::new(),
            window: window.to_owned(),
            group: None,
            used_percent: p.used,
            resets_at: p.resets_at,
            source: String::new(),
        })
        .collect();
    predict::forecast(&history, now_ms)
}

/// Two readings of the same window: reset times a moment apart, or neither has one (nothing says it reset).
fn same_reset(a: &Point, b: &Point) -> bool {
    match (a.resets_at, b.resets_at) {
        (Some(x), Some(y)) => (x - y).abs() <= predict::SAME_RESET_S,
        (None, None) => true,
        _ => false,
    }
}

/// How the line reaches a corner from the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Readings close together, or the value did not change: drawn as measured.
    Seen,
    /// A long stretch with no reading across which the value changed (somewhere unseen in it), or a value held past
    /// the last reading for a while: drawn dim.
    Unseen,
}

/// One window's line, straight from reading to reading.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    /// Corners in time order with the edge into each (the first one's is `Seen`).
    pub pts: Vec<(i64, f64, Edge)>,
    /// The window reset: the line stops at its last reading, marked hollow.
    pub ended: bool,
}

/// One line per window from `points` (oldest first) up to `now`. A window starts at 0 (its reset time minus its
/// length) when that is after the line before; readings close together are joined as measured, a change across a long
/// unseen stretch dimly; the window still running holds its last value to now (dim when that reading is old); a window
/// that reset ends at its last reading.
pub fn segments(points: &[Point], window: &str, now: i64) -> Vec<Segment> {
    let gap = predict::gap_ms(window);
    let len = predict::window_ms(window);
    let edge = |a: i64, b: i64, same: bool| {
        if b - a <= gap || same { Edge::Seen } else { Edge::Unseen }
    };
    let mut out: Vec<Segment> = Vec::new();
    let mut prev: Option<&Point> = None;
    for p in points.iter().filter(|p| p.t <= now) {
        let new_window = prev.is_none_or(|q| !same_reset(q, p) || q.reset_ms().is_some_and(|r| r <= p.t));
        if !new_window {
            let q = prev.expect("a window goes on from a reading");
            if let Some(seg) = out.last_mut() {
                seg.pts.push((p.t, p.used, edge(q.t, p.t, p.used == q.used)));
            }
            prev = Some(p);
            continue;
        }
        if let (Some(seg), Some(q)) = (out.last_mut(), prev) {
            seg.ended = q.reset_ms().is_some_and(|r| r <= p.t);
        }
        let mut pts = Vec::new();
        // the window began empty, when that was after the line before
        let start = p.reset_ms().map(|r| r - len);
        match start {
            Some(s) if s < p.t && prev.is_none_or(|q| s >= q.t) => {
                pts.push((s, 0.0, Edge::Seen));
                pts.push((p.t, p.used, edge(s, p.t, p.used == 0.0)));
            }
            _ => pts.push((p.t, p.used, Edge::Seen)),
        }
        out.push(Segment { pts, ended: false });
        prev = Some(p);
    }
    if let (Some(seg), Some(q)) = (out.last_mut(), prev) {
        if q.reset_ms().is_some_and(|r| r <= now) {
            seg.ended = true;
        } else if now > q.t {
            let stale = now - q.t > predict::STALE_AFTER_MS;
            seg.pts
                .push((now, q.used, if stale { Edge::Unseen } else { Edge::Seen }));
        }
    }
    out
}

/// The corners of a line inside `t0..=t1` (and one beyond each side, so it reaches the edges), at most four per pixel
/// column of `cols` (first, lowest, highest, last), so a month draws as fast as a day without losing a jump. A dropped
/// corner's `Unseen` edge carries to the next one kept.
pub fn thin(line: &[(i64, f64, Edge)], t0: i64, t1: i64, cols: usize) -> Vec<(i64, f64, Edge)> {
    if line.is_empty() || t1 <= t0 || cols == 0 || line[line.len() - 1].0 < t0 || line[0].0 > t1 {
        return Vec::new();
    }
    let a = line.partition_point(|c| c.0 < t0).saturating_sub(1);
    let b = (line.partition_point(|c| c.0 <= t1) + 1).min(line.len());
    let part = &line[a..b];
    let col = |t: i64| ((t - t0) as f64 / (t1 - t0) as f64 * cols as f64).floor() as i64;
    let mut out = Vec::with_capacity(part.len().min(4 * cols + 4));
    let mut i = 0;
    while i < part.len() {
        let c = col(part[i].0);
        let j = i + part[i..].partition_point(|p| col(p.0) == c);
        let run = &part[i..j];
        if run.len() <= 4 {
            out.extend_from_slice(run);
        } else {
            let by = |f: fn(f64, f64) -> bool| {
                (0..run.len())
                    .reduce(|x, y| if f(run[y].1, run[x].1) { y } else { x })
                    .unwrap_or(0)
            };
            let mut keep = [0, by(|x, y| x < y), by(|x, y| x > y), run.len() - 1];
            keep.sort_unstable();
            let mut last: Option<usize> = None;
            for k in keep {
                if last == Some(k) {
                    continue;
                }
                let from = last.map_or(k, |l| l + 1);
                let unseen = run[from..=k].iter().any(|p| p.2 == Edge::Unseen);
                out.push((run[k].0, run[k].1, if unseen { Edge::Unseen } else { Edge::Seen }));
                last = Some(k);
            }
        }
        i = j;
    }
    out
}

/// The time the chart shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub t0: i64,
    pub t1: i64,
    pub now: i64,
}

impl Frame {
    /// `span` back from now and a quarter of it ahead, for the forecast.
    pub fn new(span: Span, now: i64) -> Frame {
        Frame {
            t0: now - span.ms(),
            t1: now + span.ms() / 4,
            now,
        }
    }

    /// `t` across a width `w` starting at `x0`.
    pub fn x(&self, t: i64, x0: f64, w: f64) -> f64 {
        x0 + (t - self.t0) as f64 / (self.t1 - self.t0).max(1) as f64 * w
    }

    /// The time at `x`.
    pub fn t_at(&self, x: f64, x0: f64, w: f64) -> i64 {
        if w <= 0.0 {
            return self.t0;
        }
        self.t0
            .saturating_add(((x - x0) / w * (self.t1 - self.t0) as f64).round() as i64)
    }
}

/// A use of `used` % across a height `h` starting at `y0` (100 % at the top).
pub fn y(used: f64, y0: f64, h: f64) -> f64 {
    y0 + h * (1.0 - used.clamp(0.0, 100.0) / 100.0)
}

/// What the chart shows: a span back from now (moving with it), or a stretch zoomed to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum View {
    Span(Span),
    Fixed { t0: i64, t1: i64 },
}

/// The shortest stretch one can zoom to.
pub const MIN_VIEW_MS: i64 = 15 * MIN;

impl View {
    pub fn frame(&self, now: i64) -> Frame {
        match *self {
            View::Span(s) => Frame::new(s, now),
            View::Fixed { t0, t1 } => Frame { t0, t1, now },
        }
    }

    pub fn span(&self) -> Option<Span> {
        match self {
            View::Span(s) => Some(*s),
            View::Fixed { .. } => None,
        }
    }
}

/// Everything the range bar covers: the kept days, and a week ahead (as far as a forecast reaches).
pub fn domain(now: i64) -> (i64, i64) {
    (now - KEEP_MS, now + Span::Month.ms() / 4)
}

/// `t0..t1` as a fixed view: at least [`MIN_VIEW_MS`] long and inside the domain (moved in whole when it sticks out).
pub fn fixed(t0: i64, t1: i64, now: i64) -> View {
    let (d0, d1) = domain(now);
    let (mut a, mut b) = (t0.min(t1), t0.max(t1));
    let len = (b - a).clamp(MIN_VIEW_MS, d1 - d0);
    if b - a < len {
        let mid = a + (b - a) / 2;
        a = mid - len / 2;
        b = a + len;
    }
    if a < d0 {
        a = d0;
        b = a + len;
    }
    if b > d1 {
        b = d1;
        a = b - len;
    }
    View::Fixed { t0: a, t1: b }
}

/// Zoomed by `factor` (below 1: closer) around `at`, which stays where it is on the screen.
pub fn zoom(f: &Frame, at: i64, factor: f64) -> View {
    let (d0, d1) = domain(f.now);
    let span = (f.t1 - f.t0).max(1);
    // the length first (never shorter than the least, never longer than all), then placed around the pointer
    let len = ((span as f64 * factor.max(0.0)).round() as i64).clamp(MIN_VIEW_MS, (d1 - d0).max(MIN_VIEW_MS));
    let at = at.clamp(f.t0, f.t1);
    let a = at - ((at - f.t0) as f64 / span as f64 * len as f64).round() as i64;
    fixed(a, a.saturating_add(len), f.now)
}

/// Moved by `dt` (the same length).
pub fn pan(f: &Frame, dt: i64) -> View {
    fixed(f.t0 + dt, f.t1 + dt, f.now)
}

/// Where a press on the range bar landed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    /// The handle's left or right edge: resizes.
    Left,
    Right,
    /// The handle: moves it.
    Body,
    /// The bar beside the handle: the handle jumps there, then moves.
    Track,
}

/// The range bar: the whole domain across `w` pixels from `x0`, the view as a handle on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub x0: f64,
    pub w: f64,
    pub d0: i64,
    pub d1: i64,
}

impl Brush {
    pub fn new(x0: f64, w: f64, now: i64) -> Brush {
        let (d0, d1) = domain(now);
        Brush { x0, w, d0, d1 }
    }

    pub fn x(&self, t: i64) -> f64 {
        self.x0 + (t - self.d0) as f64 / (self.d1 - self.d0).max(1) as f64 * self.w
    }

    pub fn t(&self, x: f64) -> i64 {
        self.d0 + (((x - self.x0) / self.w.max(1.0)).clamp(0.0, 1.0) * (self.d1 - self.d0) as f64).round() as i64
    }

    /// The handle's left and right x for the frame: at least `min_w` wide (a short view still has a handle to take),
    /// inside the bar.
    pub fn handle(&self, f: &Frame, min_w: f64) -> (f64, f64) {
        let (mut a, mut b) = (self.x(f.t0), self.x(f.t1));
        if b - a < min_w {
            let mid = (a + b) / 2.0;
            a = mid - min_w / 2.0;
            b = mid + min_w / 2.0;
        }
        let (lo, hi) = (self.x0, self.x0 + self.w);
        if a < lo {
            b += lo - a;
            a = lo;
        }
        if b > hi {
            a -= b - hi;
            b = hi;
        }
        (a, b)
    }

    /// What a press at `x` takes hold of; `grip`: how near an edge counts as the edge. A handle too narrow to tell its
    /// edges from its middle is only moved.
    pub fn grab(&self, f: &Frame, x: f64, grip: f64, min_w: f64) -> Grab {
        let (a, b) = self.handle(f, min_w);
        let edges = b - a > 3.0 * grip;
        if edges && (x - a).abs() <= grip {
            Grab::Left
        } else if edges && (x - b).abs() <= grip {
            Grab::Right
        } else if x >= a && x <= b {
            Grab::Body
        } else {
            Grab::Track
        }
    }
}

/// The forecast drawn ahead of now: from the last value at now to 100 % when it runs out, or to the value it would
/// have at the reset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ahead {
    pub from: (i64, f64),
    pub to: (i64, f64),
    pub runs_out: bool,
    pub confidence: Confidence,
}

impl Ahead {
    pub fn of(points: &[Point], f: &Forecast, now: i64) -> Option<Ahead> {
        let last = points.last()?;
        // a window that already reset starts again from 0: the old one's line says nothing
        let reset = last.reset_ms().filter(|r| *r > now)?;
        let to = match f.outlook {
            Outlook::RunsOut { at_ms } => (at_ms, 100.0),
            Outlook::ResetsFirst { projected_at_reset } => (reset, projected_at_reset),
            Outlook::Steady { at_reset } => (reset, at_reset),
            _ => return None,
        };
        (to.0 > now).then_some(Ahead {
            from: (now, last.used),
            to,
            runs_out: matches!(f.outlook, Outlook::RunsOut { .. }),
            confidence: f.confidence,
        })
    }

    /// The value on the line at `t` (between its ends).
    pub fn at(&self, t: i64) -> Option<f64> {
        let (a, b) = (self.from, self.to);
        (t >= a.0 && t <= b.0).then(|| a.1 + (b.1 - a.1) * (t - a.0) as f64 / (b.0 - a.0).max(1) as f64)
    }

    /// The part before `t1` (the frame's right edge); `None` when it starts after it.
    pub fn clipped(&self, t1: i64) -> Option<((i64, f64), (i64, f64))> {
        if t1 <= self.from.0 {
            None
        } else if self.to.0 <= t1 {
            Some((self.from, self.to))
        } else {
            Some((self.from, (t1, self.at(t1).unwrap_or(self.to.1))))
        }
    }
}

/// The local time's offset from UTC at `now_ms`.
pub fn local_offset_ms(now_ms: i64) -> i64 {
    Local
        .timestamp_millis_opt(now_ms)
        .single()
        .map_or(0, |d| i64::from(d.offset().local_minus_utc()) * 1000)
}

const WEEKDAYS: [&str; 7] = ["월", "화", "수", "목", "금", "토", "일"];

fn local(t: i64, offset_ms: i64) -> Option<chrono::NaiveDateTime> {
    DateTime::from_timestamp_millis(t + offset_ms).map(|d| d.naive_utc())
}

/// `12.08.(화) 16:58` in local time.
pub fn when(t: i64, offset_ms: i64) -> String {
    local(t, offset_ms).map_or_else(String::new, |d| {
        format!(
            "{:02}.{:02}.({}) {:02}:{:02}",
            d.month(),
            d.day(),
            WEEKDAYS[d.weekday().num_days_from_monday() as usize],
            d.hour(),
            d.minute()
        )
    })
}

/// `12.08.(화)`.
pub fn day(t: i64, offset_ms: i64) -> String {
    local(t, offset_ms).map_or_else(String::new, |d| {
        format!(
            "{:02}.{:02}.({})",
            d.month(),
            d.day(),
            WEEKDAYS[d.weekday().num_days_from_monday() as usize]
        )
    })
}

/// A time label along the bottom; `day` goes under it at local midnight.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub t: i64,
    pub label: String,
    pub day: Option<String>,
}

const STEPS: [i64; 11] = [
    15 * MIN,
    30 * MIN,
    HOUR,
    2 * HOUR,
    3 * HOUR,
    6 * HOUR,
    12 * HOUR,
    DAY,
    2 * DAY,
    5 * DAY,
    7 * DAY,
];

/// Labels at round local times, the closest together that stay `min_px` apart across a width `w`: hours (`05시`, the
/// date under midnight) or days (`9일(수)`).
pub fn ticks(f: &Frame, w: f64, min_px: f64, offset_ms: i64) -> Vec<Tick> {
    let span = (f.t1 - f.t0).max(1) as f64;
    let step = STEPS
        .iter()
        .copied()
        .find(|s| *s as f64 / span * w >= min_px)
        .unwrap_or(7 * DAY);
    let mut out = Vec::new();
    let mut at = (f.t0 + offset_ms).div_euclid(step) * step + step;
    while at - offset_ms <= f.t1 {
        let t = at - offset_ms;
        let Some(d) = local(t, offset_ms) else {
            break;
        };
        let wd = WEEKDAYS[d.weekday().num_days_from_monday() as usize];
        let tick = if step < DAY {
            let label = if step < HOUR {
                format!("{:02}:{:02}", d.hour(), d.minute())
            } else {
                format!("{:02}시", d.hour())
            };
            let day = (at.rem_euclid(DAY) == 0).then(|| format!("{}일({wd})", d.day()));
            Tick { t, label, day }
        } else {
            Tick {
                t,
                label: format!("{}일({wd})", d.day()),
                day: None,
            }
        };
        out.push(tick);
        at += step;
    }
    out
}

/// Which line (pixel points, left to right) passes nearest the pointer at `(px, py)`, within `reach` pixels: its index
/// and its height at the pointer.
pub fn nearest(lines: &[Vec<(f64, f64)>], px: f64, py: f64, reach: f64) -> Option<(usize, f64)> {
    let mut best: Option<(usize, f64, f64)> = None;
    for (i, l) in lines.iter().enumerate() {
        let k = l.partition_point(|p| p.0 < px);
        let y = match (k.checked_sub(1).and_then(|a| l.get(a)), l.get(k)) {
            (Some(a), Some(b)) if b.0 > a.0 => a.1 + (b.1 - a.1) * (px - a.0) / (b.0 - a.0),
            (_, Some(b)) if (b.0 - px).abs() < 0.5 => b.1,
            (Some(a), _) if (a.0 - px).abs() < 0.5 => a.1,
            _ => continue,
        };
        let d = (y - py).abs();
        if d <= reach && best.is_none_or(|b| d < b.2) {
            best = Some((i, y, d));
        }
    }
    best.map(|(i, y, _)| (i, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_796_600_000_000;

    fn p(t_min: i64, used: f64, reset_min: Option<i64>) -> Point {
        Point {
            t: T + t_min * MIN,
            used,
            resets_at: reset_min.map(|r| (T + r * MIN) / 1000),
        }
    }

    #[test]
    fn the_forecast_line_ends_at_full_or_at_the_reset_and_is_cut_at_the_edge() {
        let pts = [p(0, 50.0, Some(300))];
        let now = T + 10 * MIN;
        let f = |outlook| Forecast {
            outlook,
            confidence: Confidence::Medium,
            rate_per_hour: Some(10.0),
            bins: 5,
            span_min: 40.0,
        };
        let out = Ahead::of(&pts, &f(Outlook::RunsOut { at_ms: now + 2 * HOUR }), now).unwrap();
        assert_eq!(
            (out.from, out.to, out.runs_out),
            ((now, 50.0), (now + 2 * HOUR, 100.0), true)
        );
        assert_eq!(out.at(now + HOUR), Some(75.0));
        let cut = out.clipped(now + HOUR).unwrap();
        assert_eq!(cut.1, (now + HOUR, 75.0));
        assert_eq!(
            out.clipped(now - MIN),
            None,
            "a view that ends before now shows no forecast"
        );
        let first = Ahead::of(
            &pts,
            &f(Outlook::ResetsFirst {
                projected_at_reset: 80.0,
            }),
            now,
        )
        .unwrap();
        assert_eq!(first.to, (T + 300 * MIN, 80.0));
        assert!(Ahead::of(&pts, &f(Outlook::Stale), now).is_none());
    }

    #[test]
    fn a_window_starts_empty_rises_reading_to_reading_and_ends_at_its_reset() {
        // 5-hour window resetting at 300: began at 0; then a new window resetting at 700
        let pts = [
            p(10, 10.0, Some(300)),
            p(20, 30.0, Some(300)),
            // a long unseen stretch with a change
            p(200, 60.0, Some(300)),
            p(420, 5.0, Some(700)),
        ];
        let segs = segments(&pts, "five_hour", T + 430 * MIN);
        assert_eq!(segs.len(), 2);
        let first = &segs[0];
        assert!(first.ended, "the first window reset");
        assert_eq!(first.pts[0], (T, 0.0, Edge::Seen), "began empty at its start");
        assert_eq!(first.pts[1].2, Edge::Seen);
        assert_eq!(first.pts[3], (T + 200 * MIN, 60.0, Edge::Unseen));
        assert_eq!(first.pts.last().unwrap().0, T + 200 * MIN, "stops at its last reading");
        // the running window holds its value to now
        let second = &segs[1];
        assert!(!second.ended);
        assert_eq!(second.pts.last(), Some(&(T + 430 * MIN, 5.0, Edge::Seen)));
        // its start (400) is after the line before, so it begins at 0 too
        assert_eq!(second.pts[0], (T + 400 * MIN, 0.0, Edge::Seen));
    }

    #[test]
    fn an_old_last_reading_is_held_dimly_and_an_unchanged_value_is_seen() {
        let pts = [p(0, 40.0, Some(290)), p(120, 40.0, Some(290))];
        let segs = segments(&pts, "five_hour", T + 200 * MIN);
        let s = &segs[0];
        assert_eq!(s.pts[2].2, Edge::Seen, "no change across the gap: nothing unseen");
        assert_eq!(
            s.pts.last().unwrap().2,
            Edge::Unseen,
            "held for 80 minutes past the last reading"
        );
    }

    #[test]
    fn thinning_keeps_jumps_marks_unseen_stretches_and_reaches_the_edges() {
        let mut line: Vec<(i64, f64, Edge)> = (0..2000)
            .map(|i| (T + i * 1800, 20.0 + (i % 7) as f64, Edge::Seen))
            .collect();
        line[1000].1 = 95.0;
        line[1001].2 = Edge::Unseen;
        let out = thin(&line, T - HOUR, T + HOUR, 100);
        assert!(out.len() <= 4 * 100 + 4, "{}", out.len());
        assert!(out.iter().any(|p| p.1 == 95.0), "the spike survives");
        assert!(
            out.iter().any(|p| p.2 == Edge::Unseen),
            "the unseen stretch is still marked"
        );
        assert!(out.windows(2).all(|w| w[0].0 <= w[1].0));
        // one corner beyond each edge, so the line crosses them
        let sparse = [
            (T - 3 * HOUR, 10.0, Edge::Seen),
            (T + 30 * MIN, 20.0, Edge::Seen),
            (T + 3 * HOUR, 30.0, Edge::Seen),
        ];
        assert_eq!(thin(&sparse, T, T + HOUR, 60).len(), 3);
    }

    #[test]
    fn zoom_and_pan_stay_inside_what_is_kept_and_never_shrink_below_a_quarter_hour() {
        let now = T;
        let f = View::Span(Span::Day).frame(now);
        // zooming keeps the time under the pointer where it is
        let at = now - 6 * HOUR;
        let z = zoom(&f, at, 0.5).frame(now);
        let before = (at - f.t0) as f64 / (f.t1 - f.t0) as f64;
        let after = (at - z.t0) as f64 / (z.t1 - z.t0) as f64;
        assert!((before - after).abs() < 1e-3);
        assert_eq!(z.t1 - z.t0, (f.t1 - f.t0) / 2);
        // never below 15 minutes, never outside the kept days
        let tiny = fixed(now, now + MIN, now).frame(now);
        assert_eq!(tiny.t1 - tiny.t0, MIN_VIEW_MS);
        let (d0, d1) = domain(now);
        let far = pan(&f, -40 * DAY).frame(now);
        assert_eq!((far.t0, far.t1 - far.t0), (d0, f.t1 - f.t0), "moved in whole");
        let wide = zoom(&f, now, 100.0).frame(now);
        assert_eq!((wide.t0, wide.t1), (d0, d1));
    }

    #[test]
    fn zooming_far_never_overflows_and_keeps_the_pointer_where_it_is() {
        let now = T;
        let f = View::Span(Span::Day).frame(now);
        let (d0, d1) = domain(now);
        let out = zoom(&f, now, 0.8f64.powi(-200)).frame(now);
        assert_eq!((out.t0, out.t1), (d0, d1));
        let tight = fixed(now - 30 * MIN, now - 15 * MIN, now).frame(now);
        let z = zoom(&tight, tight.t0, 0.5).frame(now);
        assert_eq!(
            (z.t0, z.t1 - z.t0),
            (tight.t0, MIN_VIEW_MS),
            "the left edge under the pointer stays"
        );
    }

    #[test]
    fn readings_without_reset_times_make_one_line_and_a_zero_start_is_kept() {
        let pts = [p(0, 10.0, None), p(5, 30.0, None)];
        let segs = segments(&pts, "five_hour", T + 10 * MIN);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].pts.len(), 3);
        let zero = [p(30, 0.0, Some(300))];
        let segs = segments(&zero, "five_hour", T + 40 * MIN);
        assert_eq!(
            segs[0].pts[0],
            (T, 0.0, Edge::Seen),
            "the window's start, though nothing was used yet"
        );
    }

    #[test]
    fn the_range_bar_tells_edges_handle_and_track_apart() {
        let now = T;
        let b = Brush::new(100.0, 600.0, now);
        let f = View::Span(Span::Week).frame(now);
        let (l, r) = b.handle(&f, 10.0);
        assert!(l > 100.0 && r < 700.0 && l < r);
        assert_eq!(b.grab(&f, l + 2.0, 6.0, 10.0), Grab::Left);
        assert_eq!(b.grab(&f, r - 2.0, 6.0, 10.0), Grab::Right);
        assert_eq!(b.grab(&f, (l + r) / 2.0, 6.0, 10.0), Grab::Body);
        assert_eq!(b.grab(&f, 101.0, 6.0, 10.0), Grab::Track);
        // a quarter hour is a fraction of a pixel: the handle is 10 wide and only moves
        let short = fixed(now - 20 * MIN, now - 5 * MIN, now).frame(now);
        let (l, r) = b.handle(&short, 10.0);
        assert!((r - l - 10.0).abs() < 1e-9);
        assert_eq!(b.grab(&short, (l + r) / 2.0 + 3.0, 6.0, 10.0), Grab::Body);
        assert!((b.t(b.x(now)) - now).abs() < 60_000);
    }

    #[test]
    fn labels_are_round_local_times_far_enough_apart() {
        let off = 9 * HOUR;
        // 2026-12-07 00:30 local (UTC+9), a day and a quarter wide over 900 pixels
        let t0 = 1_796_601_600_000 - off + 30 * MIN;
        let f = Frame {
            t0,
            t1: t0 + DAY + 6 * HOUR,
            now: t0 + DAY,
        };
        let ticks = ticks(&f, 900.0, 60.0, off);
        assert!(
            ticks
                .windows(2)
                .all(|w| (w[1].t - w[0].t) as f64 / (f.t1 - f.t0) as f64 * 900.0 >= 60.0)
        );
        assert!(ticks.iter().all(|t| t.label.ends_with('시')), "{ticks:?}");
        let midnight = ticks.iter().find(|t| t.day.is_some()).expect("a midnight");
        assert_eq!(midnight.day.as_deref(), Some("8일(화)"));
        let month = Frame {
            t0: t0 - 29 * DAY,
            t1: t0 + DAY,
            now: t0,
        };
        assert!(
            super::ticks(&month, 900.0, 60.0, off)
                .iter()
                .all(|t| t.label.ends_with(')'))
        );
        assert_eq!(when(t0, off), "12.07.(월) 00:30");
    }

    #[test]
    fn the_pointer_finds_the_nearest_line_within_reach() {
        let a = vec![(0.0, 100.0), (100.0, 0.0)];
        let b = vec![(0.0, 50.0), (100.0, 50.0)];
        let short = vec![(80.0, 10.0), (90.0, 10.0)];
        let lines = [a, b, short];
        assert_eq!(
            nearest(&lines, 50.0, 48.0, 10.0),
            Some((0, 50.0)),
            "a tie goes to the first"
        );
        assert_eq!(nearest(&lines, 10.0, 88.0, 10.0), Some((0, 90.0)));
        assert_eq!(nearest(&lines, 10.0, 20.0, 10.0), None, "nothing within reach");
        assert_eq!(nearest(&lines, 85.0, 12.0, 10.0).map(|n| n.0), Some(2));
    }

    #[test]
    fn readings_written_late_into_an_older_day_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let s = |t: i64, used: f64| Sample {
            t,
            vendor: Vendor::Codex,
            account: "c:\\codex".into(),
            window: "five_hour".into(),
            group: None,
            used_percent: used,
            resets_at: None,
            source: "rollout".into(),
        };
        let now = T + DAY;
        store.lock().unwrap().record(&[s(now - 5 * MIN, 30.0)]).unwrap();
        let mut c = Cache::default();
        c.read_new(&store).unwrap();
        assert_eq!(c.series.values().map(Vec::len).sum::<usize>(), 1);
        // a scan of an old Codex log files a reading from yesterday, after today's
        store.lock().unwrap().record(&[s(now - DAY + HOUR, 10.0)]).unwrap();
        c.read_new(&store).unwrap();
        let v = &c.series["codex|c:\\codex||five_hour"];
        assert_eq!(v.iter().map(|p| p.used).collect::<Vec<_>>(), [10.0, 30.0]);
        // nothing new: nothing read
        c.read_new(&store).unwrap();
        assert_eq!(c.series["codex|c:\\codex||five_hour"].len(), 2);
        // a day file replaced by a shorter one, first with half a line, then whole lines: read from its start
        let day = dir
            .path()
            .join("samples")
            .join(format!("{}.jsonl", crate::time::day_of(now)));
        std::fs::write(&day, b"{\"t\":").unwrap();
        c.read_new(&store).unwrap();
        let line = serde_json::to_string(&s(now - MIN, 55.0)).unwrap();
        std::fs::write(&day, format!("{line}\n{line}\n{line}\n")).unwrap();
        c.read_new(&store).unwrap();
        assert!(c.series["codex|c:\\codex||five_hour"].iter().any(|p| p.used == 55.0));
        // a reading taken after its own window reset is not kept
        let mut ended = s(now, 80.0);
        ended.resets_at = Some((now - MIN) / 1000);
        assert!(!c.add(&ended));
    }

    #[test]
    fn the_cache_adds_only_new_readings_and_keeps_where_the_line_starts() {
        let s = |t: i64, used: f64| Sample {
            t,
            vendor: Vendor::Claude,
            account: "id:a".into(),
            window: "five_hour".into(),
            group: None,
            used_percent: used,
            resets_at: None,
            source: "statusline".into(),
        };
        let mut c = Cache::default();
        assert!(c.add(&s(T, 1.0)));
        assert!(!c.add(&s(T, 1.0)), "the same reading twice");
        assert!(c.add(&s(T - MIN, 0.5)), "out of order");
        let v = &c.series["claude|id:a||five_hour"];
        assert!(v[0].t < v[1].t);
        // the same time again with another value: the later write wins
        assert!(c.add(&s(T, 3.0)));
        assert_eq!(c.series["claude|id:a||five_hour"][1].used, 3.0);
        c.add(&s(T - KEEP_MS - DAY, 9.0));
        c.add(&s(T - KEEP_MS - 2 * DAY, 8.0));
        c.prune(T);
        let v = &c.series["claude|id:a||five_hour"];
        assert_eq!(v.len(), 3, "one reading before the cut stays");
        assert_eq!(v[0].used, 9.0);
    }
}
