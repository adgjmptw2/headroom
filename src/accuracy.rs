//! `stats --accuracy`: replay windows that have already reset and score what the forecast would have said.
//!
//! Made hard to flatter (review notes): decisions on a fixed time grid instead of at every reading; no points in
//! the last stretch (≥ 95 % used or < 10 min to reset); a window whose end was not seen is never scored as a false
//! alarm or a reset error; a hit is timed only when the reading before it is recent; a naive baseline (average pace
//! since the window started) is scored on the same points; and coverage is reported.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::model::{FIVE_HOUR, Sample, WEEKLY};
use crate::predict::{self, Confidence, FULL, Outlook, STALE_AFTER_MS};

const MIN: i64 = 60_000;
const ENDGAME_PCT: f64 = 95.0;
const ENDGAME_MS: i64 = 10 * MIN;

fn grid_ms(window: &str) -> i64 {
    match window {
        FIVE_HOUR => 15 * MIN,
        WEEKLY => 4 * 60 * MIN,
        w => predict::lookback_ms(w) / 4,
    }
}

/// The last reading must be this close to the reset for the window's end to count as seen.
fn end_tolerance_ms(window: &str) -> i64 {
    match window {
        FIVE_HOUR => 30 * MIN,
        WEEKLY => 6 * 60 * MIN,
        w => predict::window_ms(w) / 10,
    }
}

#[derive(Debug, Default)]
struct Score {
    points: usize,
    runs_out_err_min: Vec<f64>,
    reset_err_pct: Vec<f64>,
    false_alarms: usize,
    misses: usize,
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub window: String,
    /// `high` · `medium` · `low` · `baseline`
    pub by: String,
    pub points: usize,
    pub runs_out_n: usize,
    pub runs_out_median_min: Option<f64>,
    pub runs_out_mean_min: Option<f64>,
    pub reset_n: usize,
    pub reset_median_pct: Option<f64>,
    pub reset_mean_pct: Option<f64>,
    pub false_alarms: usize,
    pub misses: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    /// Windows that have reset and were replayed.
    pub windows_done: usize,
    /// Of those, windows whose end was not seen (only partly scored).
    pub windows_unseen_end: usize,
    /// Decision points on the grid.
    pub points: usize,
    /// Points where the forecast said something.
    pub forecasts: usize,
    pub rows: Vec<Row>,
}

enum Said {
    RunsOut(i64),
    AtReset(f64),
}

struct Truth {
    hit_t: Option<i64>,
    hit_timed: bool,
    end_seen: bool,
    final_used: f64,
}

impl Score {
    /// A window whose end was not seen cannot be scored at all, so it does not count as a point either (it would
    /// dilute false alarms and misses). It still counts toward coverage in [`Report`].
    fn add(&mut self, said: Said, truth: &Truth) {
        if !truth.end_seen {
            return;
        }
        self.points += 1;
        match said {
            Said::RunsOut(at) => match truth.hit_t {
                Some(h) if truth.hit_timed => self.runs_out_err_min.push((at - h).abs() as f64 / MIN as f64),
                Some(_) => {}
                None if truth.end_seen => self.false_alarms += 1,
                None => {}
            },
            Said::AtReset(p) => {
                if truth.hit_t.is_some() {
                    self.misses += 1;
                } else if truth.end_seen {
                    self.reset_err_pct.push((p - truth.final_used).abs());
                }
            }
        }
    }
}

pub fn replay(samples: &[Sample], now_ms: i64) -> Report {
    let mut rep = Report::default();
    let mut scores: BTreeMap<(u64, String, u8), Score> = BTreeMap::new();
    // A reading without a reset time cannot be placed in a window (and gets no forecast anyway).
    let known: Vec<Sample> = samples.iter().filter(|s| s.resets_at.is_some()).cloned().collect();
    for hist in predict::by_key(&known).values() {
        for inst in split_windows(hist) {
            let reset_ms = inst[inst.len() - 1].resets_at.unwrap_or(i64::MAX / 1000) * 1000;
            if reset_ms > now_ms {
                continue; // still running
            }
            // Only what could be seen before the reset counts as this window's truth.
            let owned: Vec<Sample> = inst.iter().filter(|s| s.t <= reset_ms).map(|s| (*s).clone()).collect();
            let Some(last) = owned.last() else {
                continue;
            };
            rep.windows_done += 1;
            let w = last.window.as_str();
            let hit = owned.iter().position(|s| s.used_percent >= FULL);
            let truth = Truth {
                hit_t: hit.map(|i| owned[i].t),
                hit_timed: hit.is_some_and(|i| i > 0 && owned[i].t - owned[i - 1].t <= STALE_AFTER_MS),
                end_seen: hit.is_some() || reset_ms - last.t <= end_tolerance_ms(w),
                final_used: last.used_percent,
            };
            if !truth.end_seen {
                rep.windows_unseen_end += 1;
            }
            // From the first reading, so a point with too little to go on counts against coverage.
            let mut g = owned[0].t;
            while g <= reset_ms - ENDGAME_MS {
                if truth.hit_t.is_some_and(|h| h <= g) {
                    break;
                }
                let upto = &owned[..owned.partition_point(|s| s.t <= g)];
                let seen = &upto[upto.len() - 1];
                if seen.used_percent >= ENDGAME_PCT {
                    g += grid_ms(w);
                    continue;
                }
                rep.points += 1;
                let f = predict::forecast(upto, g);
                let said = f.as_ref().and_then(|f| match f.outlook {
                    Outlook::RunsOut { at_ms } => Some(Said::RunsOut(at_ms)),
                    Outlook::ResetsFirst { projected_at_reset: p } | Outlook::Steady { at_reset: p } => {
                        Some(Said::AtReset(p))
                    }
                    _ => None,
                });
                if let (Some(said), Some(f)) = (said, f) {
                    rep.forecasts += 1;
                    let rank = predict::window_ms(w) as u64;
                    scores
                        .entry((rank, w.to_owned(), conf_order(f.confidence)))
                        .or_default()
                        .add(said, &truth);
                    if let Some(base) = baseline(seen, g) {
                        scores.entry((rank, w.to_owned(), 9)).or_default().add(base, &truth);
                    }
                }
                g += grid_ms(w);
            }
        }
    }
    rep.rows = scores
        .into_iter()
        .filter(|(_, s)| s.points > 0)
        .map(|((_, window, order), s)| Row {
            window,
            by: ["high", "medium", "low"]
                .get(order as usize)
                .copied()
                .unwrap_or("baseline")
                .to_owned(),
            points: s.points,
            runs_out_n: s.runs_out_err_min.len(),
            runs_out_median_min: median(&s.runs_out_err_min),
            runs_out_mean_min: mean(&s.runs_out_err_min),
            reset_n: s.reset_err_pct.len(),
            reset_median_pct: median(&s.reset_err_pct),
            reset_mean_pct: mean(&s.reset_err_pct),
            false_alarms: s.false_alarms,
            misses: s.misses,
        })
        .collect();
    rep
}

/// The naive forecast at `now` from what was known then: average pace since the window started, using the reset
/// time the reading itself reported.
fn baseline(seen: &Sample, now: i64) -> Option<Said> {
    let reset = seen.resets_at? * 1000;
    let elapsed = now - (reset - predict::window_ms(&seen.window));
    if elapsed <= 0 {
        return None;
    }
    let rate = seen.used_percent / elapsed as f64;
    if rate <= 0.0 {
        return Some(Said::AtReset(seen.used_percent));
    }
    // compared in f64 first: a tiny rate gives a huge time that must not be cast and added
    let rem = (100.0 - seen.used_percent) / rate;
    Some(if rem >= (reset - now) as f64 {
        Said::AtReset((seen.used_percent + rate * (reset - now) as f64).min(100.0))
    } else {
        Said::RunsOut(now + rem as i64)
    })
}

/// High first, baseline last.
fn conf_order(c: Confidence) -> u8 {
    match c {
        Confidence::High => 0,
        Confidence::Medium => 1,
        _ => 2,
    }
}

/// Consecutive runs of readings that belong to the same window (same reset time).
fn split_windows(hist: &[Sample]) -> Vec<Vec<&Sample>> {
    let mut out: Vec<Vec<&Sample>> = Vec::new();
    for s in hist {
        match out.last_mut() {
            // compared with the window's first reading, so small drifts do not chain into a different window
            Some(cur) if predict::same_window(cur[0], s) => cur.push(s),
            _ => out.push(vec![s]),
        }
    }
    out
}

fn median(v: &[f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    Some(if v.len() % 2 == 1 {
        v[m]
    } else {
        (v[m - 1] + v[m]) / 2.0
    })
}

fn mean(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Vendor;

    const T0: i64 = 1_796_400_000_000;

    fn s(account: &str, t: i64, used: f64, reset_ms: i64) -> Sample {
        Sample {
            t,
            vendor: Vendor::Codex,
            account: account.into(),
            window: FIVE_HOUR.into(),
            group: None,
            used_percent: used,
            resets_at: Some(reset_ms / 1000),
            source: "rollout".into(),
        }
    }

    #[test]
    fn linear_ramp_scores_near_zero_and_beats_nothing_it_should_not() {
        // 0.5 %/min from the window start, read every 2 min, hits 100 % at 200 min; reset at 300 min
        let start = T0;
        let reset = start + 300 * MIN;
        let h: Vec<_> = (0..=100)
            .map(|i| s("a", start + i * 2 * MIN, (i as f64).min(100.0), reset))
            .collect();
        let rep = replay(&h, reset + MIN);
        assert_eq!(rep.windows_done, 1);
        assert_eq!(rep.windows_unseen_end, 0);
        let model: Vec<_> = rep.rows.iter().filter(|r| r.by != "baseline").collect();
        assert!(model.iter().map(|r| r.runs_out_n).sum::<usize>() > 0);
        for r in &model {
            assert!(r.runs_out_median_min.unwrap() < 3.0, "{r:?}");
            assert_eq!((r.false_alarms, r.misses), (0, 0));
        }
        // the baseline is exact on a constant pace too
        let base = rep.rows.iter().find(|r| r.by == "baseline").unwrap();
        assert!(base.runs_out_median_min.unwrap() < 3.0);
    }

    #[test]
    fn bursts_are_one_grid_point_and_unseen_ends_are_not_scored() {
        let reset = T0 + 300 * MIN;
        // 30 readings in 3 minutes, then nothing seen until the reset
        let h: Vec<_> = (0..30)
            .map(|i| s("b", T0 + i * 6_000, 10.0 + i as f64, reset))
            .collect();
        let rep = replay(&h, reset + MIN);
        assert_eq!(rep.windows_unseen_end, 1);
        // grid points exist, but stale readings give no forecast and nothing is scored
        assert!(rep.points > 0);
        assert!(
            rep.rows
                .iter()
                .all(|r| r.false_alarms == 0 && r.reset_n == 0 && r.runs_out_n == 0)
        );
    }

    #[test]
    fn coverage_counts_the_first_point_and_late_readings_do_not_fake_an_end() {
        let noon = T0 + 300 * MIN;
        let h = [s("d", noon - 30 * MIN, 20.0, noon), s("d", noon - 15 * MIN, 20.0, noon)];
        let rep = replay(&h, noon + MIN);
        assert_eq!(
            (rep.points, rep.forecasts),
            (2, 1),
            "first point has too little to go on"
        );
        // a reading after the reset that still carries the old reset time is not "seeing the end"
        let late = [
            s("e", noon - 120 * MIN, 20.0, noon),
            s("e", noon - 105 * MIN, 20.0, noon),
            s("e", noon + 60 * MIN, 20.0, noon),
        ];
        let rep = replay(&late, noon + 90 * MIN);
        assert_eq!(rep.windows_unseen_end, 1);
        assert!(rep.rows.iter().all(|r| r.reset_n == 0));
    }

    #[test]
    fn readings_without_a_reset_time_are_left_out() {
        let noon = T0 + 300 * MIN;
        let mut odd = s("f", noon - 100 * MIN, 21.0, noon);
        odd.resets_at = None;
        let h = [
            s("f", noon - 120 * MIN, 20.0, noon),
            odd,
            s("f", noon - 20 * MIN, 100.0, noon),
        ];
        assert_eq!(replay(&h, noon + MIN).windows_done, 1);
    }

    #[test]
    fn running_windows_are_skipped() {
        let reset = T0 + 300 * MIN;
        let h: Vec<_> = (0..20).map(|i| s("c", T0 + i * 5 * MIN, i as f64, reset)).collect();
        let rep = replay(&h, T0 + 100 * MIN);
        assert_eq!((rep.windows_done, rep.points), (0, 0));
    }

    #[test]
    fn median_and_mean() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), Some(2.5));
        assert_eq!(mean(&[]), None);
    }
}
