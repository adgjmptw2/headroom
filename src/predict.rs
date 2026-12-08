//! Forecast per limit window: at the pace seen lately, does it run out before it resets — and when?
//!
//! Usage moves in steps (flat while idle, jumps during use) and is only seen when a tool reports it, so:
//! - readings are first thinned to one per time bin, so a burst of many readings does not outweigh the rest;
//! - the pace is a time-weighted slope over a lookback (60 min for the 5-hour window, ~34 h for the weekly one);
//! - a reading older than 15 min gets no forecast (the user may be away — or using the web app we cannot see);
//! - a jump across a long unseen gap lowers the confidence, and is never the whole story of a forecast;
//! - times are counted from now, assuming nothing was used since the last reading.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::model::{FIVE_HOUR, Sample, WEEKLY, window_rank};

pub const STALE_AFTER_MS: i64 = 15 * 60_000;
/// `resets_at` can differ by a second or so between readings of the same window.
pub const SAME_RESET_S: i64 = 90;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
/// At or above this the window counts as used up.
pub const FULL: f64 = 99.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    None,
    Low,
    Medium,
    High,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outlook {
    /// The window reset after the last reading; its current value is unknown (lower).
    ResetPassed,
    /// Already used up.
    Exhausted,
    /// Too few readings, or no reset time.
    Unknown,
    /// No reading for a while — no forecast.
    Stale,
    /// Not moving: ends where it is if nothing changes.
    Steady {
        at_reset: f64,
    },
    RunsOut {
        at_ms: i64,
    },
    ResetsFirst {
        projected_at_reset: f64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Forecast {
    #[serde(flatten)]
    pub outlook: Outlook,
    pub confidence: Confidence,
    /// Percentage points per hour over the lookback.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_per_hour: Option<f64>,
    /// Time bins with a reading in the lookback.
    pub bins: usize,
    pub span_min: f64,
}

/// Window length; unknown windows are treated as 5 hours.
pub fn window_ms(window: &str) -> i64 {
    match window_rank(window) {
        u64::MAX => 300 * MIN,
        m => (m as i64) * MIN,
    }
}

/// A fifth of the window, at least an hour, at most two days (5h → 60 min, weekly → 33.6 h).
pub fn lookback_ms(window: &str) -> i64 {
    (window_ms(window) / 5).clamp(HOUR, 48 * HOUR)
}

fn bin_ms(window: &str) -> i64 {
    match window {
        FIVE_HOUR => 5 * MIN,
        WEEKLY => HOUR,
        w => lookback_ms(w) / 12,
    }
}

/// A gap this long between readings means usage happened unseen.
pub fn gap_ms(window: &str) -> i64 {
    match window {
        FIVE_HOUR => 20 * MIN,
        WEEKLY => 6 * HOUR,
        w => lookback_ms(w) / 3,
    }
}

/// Readings must span at least this for more than low confidence.
fn long_span_ms(window: &str) -> i64 {
    match window {
        FIVE_HOUR => 30 * MIN,
        WEEKLY => 6 * HOUR,
        w => lookback_ms(w) / 2,
    }
}

pub fn same_window(a: &Sample, b: &Sample) -> bool {
    match (a.resets_at, b.resets_at) {
        (Some(x), Some(y)) => (x - y).abs() <= SAME_RESET_S,
        (None, None) => true,
        _ => false,
    }
}

/// `history`: readings of one window of one account (any order, may include earlier windows).
pub fn forecast(history: &[Sample], now_ms: i64) -> Option<Forecast> {
    let last = history.iter().max_by_key(|s| s.t)?;
    let plain = |outlook, confidence| Forecast {
        outlook,
        confidence,
        rate_per_hour: None,
        bins: 0,
        span_min: 0.0,
    };
    let Some(reset_ms) = last.resets_at.map(|r| r * 1000) else {
        return Some(plain(Outlook::Unknown, Confidence::None));
    };
    if reset_ms <= now_ms {
        return Some(plain(Outlook::ResetPassed, Confidence::None));
    }
    if last.used_percent >= FULL {
        return Some(plain(Outlook::Exhausted, Confidence::High));
    }
    if now_ms - last.t > STALE_AFTER_MS {
        return Some(plain(Outlook::Stale, Confidence::None));
    }
    let w = last.window.as_str();
    let look = lookback_ms(w);
    let pts = binned(history, last, look, bin_ms(w));
    let bins = pts.len();
    let span = pts.last().map_or(0, |l| l.0) - pts.first().map_or(0, |f| f.0);
    let span_min = span as f64 / MIN as f64;
    let unknown = Forecast {
        bins,
        span_min,
        ..plain(Outlook::Unknown, Confidence::None)
    };
    if bins < 2 || span < (5 * MIN).max(bin_ms(w)) {
        return Some(unknown);
    }
    // How much of the rise happened across long unseen gaps — on the raw readings, so a flat reading just before a
    // burst is not hidden inside the burst's bin.
    let mut raw: Vec<(i64, f64)> = history
        .iter()
        .filter(|s| s.t <= last.t && s.t >= last.t - look && same_window(s, last))
        .map(|s| (s.t, s.used_percent))
        .collect();
    raw.sort_by_key(|p| p.0);
    let (mut rise, mut gap_rise) = (0.0, 0.0);
    for p in raw.windows(2) {
        let inc = (p[1].1 - p[0].1).max(0.0);
        rise += inc;
        if p[1].0 - p[0].0 > gap_ms(w) {
            gap_rise += inc;
        }
    }
    if rise > 0.0 && gap_rise >= rise - 1e-9 {
        return Some(unknown); // the only change was unseen: no basis for a pace
    }
    let gap_share = if rise > 0.0 { gap_rise / rise } else { 0.0 };
    let rate = weighted_slope(&pts, last.t, look as f64 / 2.0).max(0.0);
    let confidence = if bins < 5 || span < long_span_ms(w) || gap_share > 0.5 || !stable(&pts) {
        Confidence::Low
    } else if bins >= 8 && span as f64 >= 0.75 * look as f64 && gap_share <= 0.2 {
        Confidence::High
    } else {
        Confidence::Medium
    };
    let outlook = if rate <= 1e-12 {
        Outlook::Steady {
            at_reset: last.used_percent,
        }
    } else {
        let at = now_ms + ((100.0 - last.used_percent) / rate) as i64;
        if at >= reset_ms {
            Outlook::ResetsFirst {
                projected_at_reset: (last.used_percent + rate * (reset_ms - now_ms) as f64).min(100.0),
            }
        } else {
            Outlook::RunsOut { at_ms: at }
        }
    };
    Some(Forecast {
        outlook,
        confidence,
        rate_per_hour: Some(rate * HOUR as f64),
        bins,
        span_min,
    })
}

/// Readings of `last`'s window inside the lookback, one per bin (the bin's newest), bins counted back from `last`.
fn binned(history: &[Sample], last: &Sample, look: i64, bin: i64) -> Vec<(i64, f64)> {
    let mut by_bin: BTreeMap<i64, (i64, f64)> = BTreeMap::new();
    for s in history
        .iter()
        .filter(|s| s.t <= last.t && s.t >= last.t - look && same_window(s, last))
    {
        // a reading exactly at the lookback edge belongs to the oldest bin, not a bin of its own
        let b = ((last.t - s.t) / bin).min((look - 1) / bin);
        let e = by_bin.entry(b).or_insert((s.t, s.used_percent));
        if s.t >= e.0 {
            *e = (s.t, s.used_percent);
        }
    }
    let mut v: Vec<_> = by_bin.into_values().collect();
    v.sort_by_key(|p| p.0);
    v
}

/// First and second half of the lookback move at a similar pace (within a factor of 2). The halves share the point
/// at the middle, so a jump between them shows up in the second half.
fn stable(pts: &[(i64, f64)]) -> bool {
    let mid = (pts[0].0 + pts[pts.len() - 1].0) / 2;
    let k = pts.partition_point(|p| p.0 <= mid);
    let (a, b) = (&pts[..k], &pts[k.saturating_sub(1)..]);
    let rate = |h: &[(i64, f64)]| {
        let (f, l) = (h.first()?, h.last()?);
        (l.0 > f.0).then(|| (l.1 - f.1).max(0.0) / (l.0 - f.0) as f64)
    };
    match (rate(a), rate(b)) {
        (Some(x), Some(y)) => {
            let (lo, hi) = if x < y { (x, y) } else { (y, x) };
            hi <= 0.0 || lo / hi >= 0.5
        }
        _ => true, // too few points in a half to judge
    }
}

/// Weighted least squares slope (per ms), weights `exp(-(last - t)/tau)`.
fn weighted_slope(pts: &[(i64, f64)], last: i64, tau: f64) -> f64 {
    if pts.len() == 2 {
        let (a, b) = (pts[0], pts[1]);
        return (b.1 - a.1) / (b.0 - a.0) as f64;
    }
    // Times relative to `last` keep the numbers small.
    let xs: Vec<f64> = pts.iter().map(|p| (p.0 - last) as f64).collect();
    let w: Vec<f64> = xs.iter().map(|x| (x / tau).exp()).collect();
    let sw: f64 = w.iter().sum();
    let mx = xs.iter().zip(&w).map(|(x, w)| w * x).sum::<f64>() / sw;
    let my = pts.iter().zip(&w).map(|(p, w)| w * p.1).sum::<f64>() / sw;
    let sxy: f64 = xs
        .iter()
        .zip(pts)
        .zip(&w)
        .map(|((x, p), w)| w * (x - mx) * (p.1 - my))
        .sum();
    let sxx: f64 = xs.iter().zip(&w).map(|(x, w)| w * (x - mx).powi(2)).sum();
    if sxx > 0.0 { sxy / sxx } else { 0.0 }
}

/// Readings grouped by account window (`Sample::key`), oldest first.
pub fn by_key(samples: &[Sample]) -> BTreeMap<String, Vec<Sample>> {
    let mut m: BTreeMap<String, Vec<Sample>> = BTreeMap::new();
    for s in samples {
        m.entry(s.key()).or_default().push(s.clone());
    }
    for v in m.values_mut() {
        v.sort_by_key(|s| s.t);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Vendor;

    const T0: i64 = 1_796_400_000_000;

    fn s(t: i64, used: f64, reset_ms: i64) -> Sample {
        Sample {
            t,
            vendor: Vendor::Claude,
            account: "a".into(),
            window: FIVE_HOUR.into(),
            group: None,
            used_percent: used,
            resets_at: Some(reset_ms / 1000),
            source: "statusline".into(),
        }
    }

    fn runs_out(f: &Forecast) -> i64 {
        match f.outlook {
            Outlook::RunsOut { at_ms } => at_ms,
            ref o => panic!("{o:?}"),
        }
    }

    #[test]
    fn steady_burn_runs_out_on_time() {
        // 1 point a minute for an hour from 0 %, reset far away: 40 points left → 40 min from now
        let reset = T0 + 4 * HOUR;
        let h: Vec<_> = (0..=60).map(|i| s(T0 + i * MIN, i as f64, reset)).collect();
        let now = T0 + 60 * MIN;
        let f = forecast(&h, now).unwrap();
        assert!((runs_out(&f) - (now + 40 * MIN)).abs() < 2_000);
        assert_eq!(f.confidence, Confidence::High);
        assert!((f.rate_per_hour.unwrap() - 60.0).abs() < 0.5);
    }

    #[test]
    fn one_step_in_the_middle_is_not_high_confidence() {
        let reset = T0 + 4 * HOUR;
        let h: Vec<_> = (0..=12)
            .map(|i| s(T0 + i * 5 * MIN, if i <= 6 { 10.0 } else { 40.0 }, reset))
            .collect();
        assert_eq!(forecast(&h, T0 + 60 * MIN).unwrap().confidence, Confidence::Low);
    }

    #[test]
    fn readings_at_the_lookback_edge_share_a_bin() {
        let reset = T0 + 4 * HOUR;
        let h = [
            s(T0, 10.0, reset),
            s(T0 + 1, 10.0, reset),
            s(T0 + 60 * MIN, 40.0, reset),
        ];
        assert_eq!(forecast(&h, T0 + 60 * MIN).unwrap().bins, 2);
    }

    #[test]
    fn slow_burn_resets_first_with_projection() {
        let reset = T0 + 70 * MIN;
        let h: Vec<_> = (0..=60)
            .step_by(5)
            .map(|i| s(T0 + i * MIN, 10.0 + i as f64 / 3.0, reset))
            .collect();
        let f = forecast(&h, T0 + 60 * MIN).unwrap();
        match f.outlook {
            Outlook::ResetsFirst { projected_at_reset } => assert!((projected_at_reset - 33.333).abs() < 0.05),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn eta_counts_from_now_and_is_never_in_the_past() {
        let reset = T0 + 4 * HOUR;
        let h: Vec<_> = (0..=20)
            .map(|i| s(T0 + i * MIN, 40.0 + 2.0 * i as f64, reset))
            .collect();
        // 80 % at T0+20m, 2 %/min; read 12 minutes later (not yet stale)
        let now = T0 + 32 * MIN;
        assert!(runs_out(&forecast(&h, now).unwrap()) >= now);
    }

    #[test]
    fn a_burst_does_not_earn_high_confidence() {
        let reset = T0 + 4 * HOUR;
        let mut h = vec![s(T0, 20.0, reset), s(T0 + 40 * MIN, 20.0, reset)];
        h.extend((0..15).map(|i| s(T0 + 40 * MIN + i * 8_000, 20.0 + i as f64, reset)));
        let f = forecast(&h, T0 + 42 * MIN).unwrap();
        assert!(f.bins <= 3, "burst collapsed into bins: {}", f.bins);
        assert!(f.confidence <= Confidence::Low);
    }

    #[test]
    fn a_jump_across_an_unseen_gap_is_not_a_pace() {
        let reset = T0 + 4 * HOUR;
        let only_gap = [s(T0, 10.0, reset), s(T0 + 45 * MIN, 50.0, reset)];
        assert_eq!(forecast(&only_gap, T0 + 45 * MIN).unwrap().outlook, Outlook::Unknown);
        let mut mostly_gap = vec![s(T0, 10.0, reset), s(T0 + 45 * MIN, 50.0, reset)];
        mostly_gap.extend((1..=3).map(|i| s(T0 + 45 * MIN + i * 5 * MIN, 50.0 + i as f64, reset)));
        assert_eq!(
            forecast(&mostly_gap, T0 + 60 * MIN).unwrap().confidence,
            Confidence::Low
        );
    }

    #[test]
    fn boundaries() {
        let old_reset = T0;
        let reset = T0 + 300 * MIN;
        let mut h = vec![s(T0 - 30 * MIN, 90.0, old_reset), s(T0 - 5 * MIN, 95.0, old_reset)];
        // jitter of 60 s in resets_at still counts as the same window
        h.extend([s(T0 + MIN, 2.0, reset), s(T0 + 9 * MIN, 4.0, reset + 60_000)]);
        let f = forecast(&h, T0 + 9 * MIN).unwrap();
        assert_eq!(f.bins, 2, "the earlier window is not mixed in");
        assert!(matches!(f.outlook, Outlook::ResetsFirst { .. }));
        assert_eq!(
            forecast(&h, T0 + 9 * MIN + STALE_AFTER_MS + 1).unwrap().outlook,
            Outlook::Stale
        );
        assert_eq!(forecast(&h, reset + 61_000).unwrap().outlook, Outlook::ResetPassed);
        assert_eq!(forecast(&h[2..3], T0 + 2 * MIN).unwrap().outlook, Outlook::Unknown);
        let mut no_reset = h[2].clone();
        no_reset.resets_at = None;
        assert_eq!(forecast(&[no_reset], T0 + 2 * MIN).unwrap().outlook, Outlook::Unknown);
        let flat: Vec<_> = (0..8).map(|i| s(T0 + i * 5 * MIN, 30.0, reset)).collect();
        assert_eq!(
            forecast(&flat, T0 + 35 * MIN).unwrap().outlook,
            Outlook::Steady { at_reset: 30.0 }
        );
        let full: Vec<_> = (0..3).map(|i| s(T0 + i * 5 * MIN, 100.0, reset)).collect();
        assert_eq!(forecast(&full, T0 + 10 * MIN).unwrap().outlook, Outlook::Exhausted);
    }

    #[test]
    fn other_window_lengths_get_their_own_scale() {
        assert_eq!(lookback_ms(FIVE_HOUR), HOUR);
        assert_eq!(lookback_ms(WEEKLY), 10_080 * MIN / 5);
        assert_eq!(lookback_ms("1440m"), 288 * MIN);
        assert_eq!(window_ms("unknown"), 300 * MIN);
    }
}
