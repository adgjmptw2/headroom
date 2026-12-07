//! The analysis window's chart, pure so it is tested without a screen: an account window's readings as a step line
//! (a value holds until the next reading; a reset drops it to 0 at the reset time), thinned to the pixels it is drawn
//! on, the forecast from now, the time labels and the value under the pointer.

use std::collections::BTreeMap;

use chrono::{DateTime, Local, TimeZone};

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
            Span::Week => "7일",
            Span::Month => "30일",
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

fn same_reset(a: &Point, b: &Point) -> bool {
    matches!((a.resets_at, b.resets_at), (Some(x), Some(y)) if (x - y).abs() <= predict::SAME_RESET_S)
}

/// The corners of the step line from the first reading to `now`, and the reset times on it. A value holds until the
/// next reading; when the window reset in between it drops to 0 at the reset time. A reading taken after its own
/// window ended (a session that has not asked anything since) says nothing about the window now and is left out.
pub fn steps(points: &[Point], now: i64) -> (Vec<(i64, f64)>, Vec<i64>) {
    let mut c: Vec<(i64, f64)> = Vec::with_capacity(points.len() * 2 + 4);
    let mut resets = Vec::new();
    let mut prev: Option<&Point> = None;
    let mut drop_at = |c: &mut Vec<(i64, f64)>, r: i64, held: f64| {
        c.push((r, held));
        c.push((r, 0.0));
        resets.push(r);
    };
    for p in points
        .iter()
        .filter(|p| p.t <= now && p.reset_ms().is_none_or(|r| r > p.t))
    {
        if let Some(q) = prev {
            let mut held = q.used;
            if let Some(r) = q.reset_ms().filter(|r| *r <= p.t && !same_reset(q, p)) {
                drop_at(&mut c, r, held);
                held = 0.0;
            }
            if held != p.used {
                c.push((p.t, held));
            }
        }
        c.push((p.t, p.used));
        prev = Some(p);
    }
    if let Some(q) = prev {
        let mut held = q.used;
        if let Some(r) = q.reset_ms().filter(|r| *r <= now) {
            drop_at(&mut c, r, held);
            held = 0.0;
        }
        c.push((now, held));
    }
    (c, resets)
}

/// The value the step line holds at `t`; `None` before its first corner.
pub fn value_at(corners: &[(i64, f64)], t: i64) -> Option<f64> {
    let k = corners.partition_point(|c| c.0 <= t);
    (k > 0).then(|| corners[k - 1].1)
}

/// The corners inside `t0..=t1`, at most four per pixel column of `cols` (first, lowest, highest, last), so a month of
/// readings draws as fast as a day's without losing a jump. The value held at `t0` starts the line.
pub fn thin(corners: &[(i64, f64)], t0: i64, t1: i64, cols: usize) -> Vec<(i64, f64)> {
    let mut out = Vec::new();
    if corners.is_empty() || t1 <= t0 || cols == 0 {
        return out;
    }
    let k = corners.partition_point(|c| c.0 <= t0);
    if k > 0 {
        out.push((t0, corners[k - 1].1));
    }
    let end = corners.partition_point(|c| c.0 <= t1);
    let rest = &corners[k.min(end)..end];
    let col = |t: i64| ((t - t0) as f64 / (t1 - t0) as f64 * cols as f64).floor() as i64;
    let mut i = 0;
    while i < rest.len() {
        let c = col(rest[i].0);
        let j = i + rest[i..].partition_point(|p| col(p.0) == c);
        let run = &rest[i..j];
        if run.len() <= 4 {
            out.extend_from_slice(run);
        } else {
            let by = |f: fn(f64, f64) -> bool| {
                (0..run.len())
                    .reduce(|a, b| if f(run[b].1, run[a].1) { b } else { a })
                    .unwrap_or(0)
            };
            let mut idx = [0, by(|a, b| a < b), by(|a, b| a > b), run.len() - 1];
            idx.sort_unstable();
            let mut last = usize::MAX;
            for ix in idx {
                if ix != last {
                    out.push(run[ix]);
                    last = ix;
                }
            }
        }
        i = j;
    }
    out
}

/// The time the chart shows: `span` back from now and a quarter of it ahead, for the forecast.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub t0: i64,
    pub t1: i64,
    pub now: i64,
}

impl Frame {
    pub fn new(span: Span, now: i64) -> Frame {
        Frame {
            t0: now - span.ms(),
            t1: now + span.ms() / 4,
            now,
        }
    }

    /// `t` across a width `w` starting at `x0`.
    pub fn x(&self, t: i64, x0: f64, w: f64) -> f64 {
        x0 + (t - self.t0) as f64 / (self.t1 - self.t0) as f64 * w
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

    /// The part inside the frame: cut at its right edge.
    pub fn clipped(&self, t1: i64) -> ((i64, f64), (i64, f64)) {
        if self.to.0 <= t1 {
            (self.from, self.to)
        } else {
            (self.from, (t1, self.at(t1).unwrap_or(self.to.1)))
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

/// Time labels along the bottom: every 3 hours over a day (the date at midnight), every day over a week, every 5
/// days over a month. `offset_ms`: the local time's offset from UTC.
pub fn ticks(frame: &Frame, span: Span, offset_ms: i64) -> Vec<(i64, String)> {
    let step = match span {
        Span::Day => 3 * HOUR,
        Span::Week => DAY,
        Span::Month => 5 * DAY,
    };
    let mut out = Vec::new();
    let mut local = (frame.t0 + offset_ms).div_euclid(step) * step + step;
    while local - offset_ms <= frame.t1 {
        let Some(d) = DateTime::from_timestamp_millis(local) else {
            break;
        };
        let fmt = if span == Span::Day && local.rem_euclid(DAY) != 0 {
            "%H:%M"
        } else {
            "%m/%d"
        };
        out.push((local - offset_ms, d.naive_utc().format(fmt).to_string()));
        local += step;
    }
    out
}

/// What the pointer at `t` reads: the value held then, or the forecast's ahead of now (`true`).
pub fn read_at(corners: &[(i64, f64)], ahead: Option<&Ahead>, t: i64, now: i64) -> Option<(f64, bool)> {
    if t <= now {
        value_at(corners, t).map(|v| (v, false))
    } else {
        ahead.and_then(|a| a.at(t)).map(|v| (v, true))
    }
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
    fn values_hold_until_the_next_reading_and_drop_at_a_reset() {
        let pts = [
            p(0, 10.0, Some(100)),
            p(30, 40.0, Some(100)),
            // the window reset at 100: a new one
            p(160, 5.0, Some(400)),
        ];
        let (c, resets) = steps(&pts, T + 200 * MIN);
        let at = |m: i64| value_at(&c, T + m * MIN).unwrap();
        assert_eq!(at(0), 10.0);
        assert_eq!(at(29), 10.0, "held until the next reading");
        assert_eq!(at(99), 40.0);
        assert_eq!(at(100), 0.0, "the reset empties it");
        assert_eq!(at(159), 0.0);
        assert_eq!(at(170), 5.0);
        assert_eq!(resets, [T + 100 * MIN]);
        assert_eq!(value_at(&c, T - 1), None, "nothing before the first reading");
        // ends at now
        assert_eq!(c.last(), Some(&(T + 200 * MIN, 5.0)));
    }

    #[test]
    fn a_reset_after_the_last_reading_shows_and_old_window_readings_are_left_out() {
        let pts = [
            p(0, 60.0, Some(50)),
            // read after its own window ended (an idle session): left out
            p(70, 60.0, Some(50)),
        ];
        let (c, resets) = steps(&pts, T + 90 * MIN);
        assert_eq!(resets, [T + 50 * MIN]);
        assert_eq!(value_at(&c, T + 80 * MIN), Some(0.0));
        // reset times a second apart are the same window: no drop
        let pts = [p(0, 10.0, Some(300)), p(5, 20.0, Some(300))];
        let jitter = Point {
            resets_at: pts[1].resets_at.map(|r| r + 1),
            ..pts[1]
        };
        let (_, resets) = steps(&[pts[0], jitter], T + 10 * MIN);
        assert!(resets.is_empty());
    }

    #[test]
    fn thinning_keeps_every_jump_and_at_most_four_corners_a_column() {
        // 2,000 corners in one hour, a spike in the middle
        let mut c: Vec<(i64, f64)> = (0..2000).map(|i| (T + i * 1800, 20.0 + (i % 7) as f64)).collect();
        c[1000].1 = 95.0;
        let out = thin(&c, T - HOUR, T + HOUR, 100);
        assert!(out.len() <= 4 * 100 + 1, "{}", out.len());
        assert!(out.iter().any(|p| p.1 == 95.0), "the spike survives");
        assert!(out.windows(2).all(|w| w[0].0 <= w[1].0), "in time order");
        // the value held at the left edge starts the line
        let held = [(T - 2 * HOUR, 33.0), (T + 10 * MIN, 40.0)];
        assert_eq!(thin(&held, T, T + HOUR, 60)[0], (T, 33.0));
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
        let cut = out.clipped(now + HOUR);
        assert_eq!(cut.1, (now + HOUR, 75.0));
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
    fn labels_fall_on_local_hours_and_days() {
        // a frame from 00:30 local (UTC+9) over one day
        let off = 9 * HOUR;
        let t0 = 1_796_601_600_000 - off + 30 * MIN; // 2026-12-07 00:30 local
        let f = Frame {
            t0,
            t1: t0 + DAY + 6 * HOUR,
            now: t0 + DAY,
        };
        let ticks = ticks(&f, Span::Day, off);
        assert_eq!(ticks[0].1, "03:00");
        assert!(ticks.iter().any(|t| t.1 == "12/08"), "{ticks:?}");
        assert!(ticks.iter().all(|t| t.0 > f.t0 && t.0 <= f.t1));
        let week = Frame::new(Span::Week, t0);
        assert!(super::ticks(&week, Span::Week, off).iter().all(|t| t.1.contains('/')));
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
