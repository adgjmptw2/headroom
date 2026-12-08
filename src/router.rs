//! How a task goes, as `jev.py` decides it (its rules, ported exactly): whether it needs a plan first, how deep, and how
//! it is reviewed; what comes after a review (fix, ask, or done, under safety rules nothing overrides); and whether the
//! tool for the job has room by the measured limits — or which other company's tool to use instead. Another account of
//! the same company is never picked: switching accounts is the user's.

use serde::Serialize;

use crate::model::{FIVE_HOUR, MONTHLY, Vendor, WEEKLY};
use crate::report::AccountView;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Depth {
    High,
    Xhigh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Review {
    /// A small change: Carbon (agy) only.
    #[serde(rename = "carbon")]
    Carbon,
    /// Codex Astra.
    #[serde(rename = "astra")]
    Astra,
    /// Codex Astra and Neon (agy), across companies.
    #[serde(rename = "astra+neon")]
    AstraNeon,
}

impl Review {
    pub fn parse(s: &str) -> Option<Review> {
        match s {
            "carbon" => Some(Review::Carbon),
            "astra" => Some(Review::Astra),
            "astra+neon" => Some(Review::AstraNeon),
            _ => None,
        }
    }

    /// The tool that reviews: Codex for Astra, agy for Carbon.
    pub fn tool(self) -> Vendor {
        match self {
            Review::Carbon => Vendor::Agy,
            Review::Astra | Review::AstraNeon => Vendor::Codex,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub need_plan: bool,
    pub plan_depth: Depth,
    pub code_depth: Depth,
    pub review: Review,
}

/// Words that make a task risky (`jev.py` RISKY, matched without case).
const RISKY: &[&str] = &[
    "인증",
    "로그인",
    "토큰",
    "보안",
    "권한",
    "결제",
    "돈",
    "동시",
    "경쟁",
    "race",
    "lock",
    "마이그레이션",
    "스키마",
    "db",
    "삭제",
    "배포",
    "캐시",
    "성능",
    "auth",
    "security",
    "payment",
    "migration",
    "schema",
    "concurren",
];
/// Words that make a task small (`jev.py` TRIVIAL).
const TRIVIAL: &[&str] = &[
    "오타",
    "문구",
    "글자",
    "색",
    "여백",
    "간격",
    "아이콘",
    "이름 바꾸",
    "typo",
    "copy",
    "wording",
    "spacing",
    "color",
];

/// `jev.py start_rules`: big = 5+ files, 300+ lines or a task over 300 characters; a plan unless small, and for anything
/// risky, big or over 120 characters; extra depth and a review across companies only when risky and big.
pub fn plan(task: &str, files: u32, lines: u32) -> Plan {
    let t = task.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    let risky = has(RISKY);
    let trivial = has(TRIVIAL) && !risky;
    // characters, as Python counts them (not UTF-8 bytes: Korean would count three times)
    let chars = task.chars().count();
    let big = files >= 5 || lines >= 300 || chars > 300;
    let depth = if risky && big { Depth::Xhigh } else { Depth::High };
    Plan {
        need_plan: !trivial && (risky || big || chars > 120),
        plan_depth: depth,
        code_depth: depth,
        review: if trivial {
            Review::Carbon
        } else if risky && big {
            Review::AstraNeon
        } else {
            Review::Astra
        },
    }
}

/// How sure Jev must be for its answer to count.
pub const THRESHOLD: f64 = 0.75;

/// Jev's answers for a start, as (value, probability): need a plan, depth (`high`/`xhigh`), review.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StartAnswers {
    pub need_plan: Option<(bool, f64)>,
    pub depth: Option<(String, f64)>,
    pub review: Option<(String, f64)>,
}

/// The rules' plan with Jev's sure answers taken: never a lighter review than the rules' cross-company one.
pub fn adopt(rules: Plan, a: &StartAnswers) -> (Plan, Vec<&'static str>) {
    let mut p = rules;
    let mut picked = Vec::new();
    if let Some((v, prob)) = a.need_plan
        && prob >= THRESHOLD
    {
        p.need_plan = v;
        picked.push("need_plan");
    }
    if let Some((d, prob)) = &a.depth
        && *prob >= THRESHOLD
    {
        let depth = match d.as_str() {
            "high" => Some(Depth::High),
            "xhigh" => Some(Depth::Xhigh),
            _ => None,
        };
        if let Some(depth) = depth {
            p.plan_depth = depth;
            p.code_depth = depth;
            picked.push("depth");
        }
    }
    if let Some((r, prob)) = &a.review
        && *prob >= THRESHOLD
        && let Some(r) = Review::parse(r)
        && !(rules.review == Review::AstraNeon && r != Review::AstraNeon)
    {
        p.review = r;
        picked.push("review");
    }
    (p, picked)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tests {
    Pass,
    Fail,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Fix,
    Ask,
    Done,
}

/// What a review left, after `round` fix rounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Findings {
    pub round: u32,
    pub tests: Tests,
    pub confirmed_high: u32,
    pub confirmed: u32,
    pub unsure_high: u32,
    /// The same finding came back.
    pub repeat: bool,
}

/// At most this many fix rounds.
pub const MAX_ROUNDS: u32 = 2;
/// The one case Jev may decide (`jev.py next_step`): confirmed medium/low findings left after the first fix round.
pub const GREY: &str = "2회차 이후 남은 지적";

/// `jev.py next_step`'s safety rules, in order: a repeat asks; a failing test or a confirmed high is fixed (until the
/// round limit, then asked); an unconfirmed high asks; other confirmed findings are fixed once, then asked; else done.
pub fn next(f: &Findings) -> (Step, String) {
    let (step, why): (Step, String) = if f.repeat {
        (Step::Ask, "같은 지적이 되풀이됨".into())
    } else if f.tests == Tests::Fail || f.confirmed_high > 0 {
        if f.round < MAX_ROUNDS {
            (Step::Fix, "테스트 실패 또는 확인된 high".into())
        } else {
            (Step::Ask, format!("반복 상한 {MAX_ROUNDS}회"))
        }
    } else if f.unsure_high > 0 {
        (Step::Ask, "확인 못 한 high 지적".into())
    } else if f.confirmed > 0 {
        if f.round < 1 {
            (Step::Fix, "확인된 지적".into())
        } else {
            (Step::Ask, GREY.into())
        }
    } else {
        (Step::Done, "테스트 통과, 남은 지적 없음".into())
    };
    (step, why)
}

/// Whether Jev may decide this one: only the grey zone, before the round limit.
pub fn grey(f: &Findings, step: Step, why: &str) -> bool {
    step == Step::Ask && why == GREY && f.round < MAX_ROUNDS
}

/// Use above which a tool is left alone (`astra.py`: weekly 70 %, 5-hour 85 %).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub weekly: f64,
    pub five_hour: f64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            weekly: 70.0,
            five_hour: 85.0,
        }
    }
}

/// One account's room by its latest readings.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Room {
    pub vendor: Vendor,
    pub account: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weekly: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monthly: Option<f64>,
    /// Over a limit: leave this tool alone.
    pub over: bool,
    /// What is over (or that nothing is known).
    pub why: Vec<String>,
}

/// The account of `vendor` that would be used: the one named (name or id); else the one `in_use` names (the folder the
/// tool uses in this environment, e.g. `CODEX_HOME`'s); else the one logged in now (the first of several). Never a
/// hidden one, and only tools that are in the settings (a turned-off tool's old readings are not a tool to use).
fn pick<'a>(
    views: &'a [AccountView],
    vendor: Vendor,
    account: Option<&str>,
    in_use: Option<&str>,
) -> Option<&'a AccountView> {
    let mut of = views.iter().filter(|v| v.vendor == vendor && !v.hidden && v.in_config);
    match account {
        Some(a) => of.find(|v| v.name == a || v.id == a),
        None => {
            let all: Vec<&AccountView> = of.collect();
            all.iter()
                .find(|v| in_use.is_some_and(|id| v.id == id))
                .or_else(|| all.iter().find(|v| v.active))
                .or(all.first())
                .copied()
        }
    }
}

/// Used up for routing: a monthly meter at 100 % (the tool says so; 99.5 is only the forecast's cut-off).
const MONTH_FULL: f64 = 100.0;

/// The room an account has: the highest use of each window across its model groups (0 once a window reset).
pub fn room(v: &AccountView, limits: Limits) -> Room {
    let used = |window: &str| {
        v.windows
            .iter()
            .filter(|w| w.window == window)
            .map(|w| if w.reset_passed { 0.0 } else { w.used_percent })
            .reduce(f64::max)
    };
    let (five_hour, weekly, monthly) = (used(FIVE_HOUR), used(WEEKLY), used(MONTHLY));
    let mut why = Vec::new();
    if let Some(u) = weekly.filter(|u| *u >= limits.weekly) {
        why.push(format!("주간 {u:.0}% (기준 {:.0}%)", limits.weekly));
    }
    if let Some(u) = five_hour.filter(|u| *u >= limits.five_hour) {
        why.push(format!("5시간 {u:.0}% (기준 {:.0}%)", limits.five_hour));
    }
    if monthly.is_some_and(|u| u >= MONTH_FULL) {
        why.push("월간 다 씀".to_owned());
    }
    let over = !why.is_empty();
    // no 5-hour, weekly or monthly reading (none, or only windows of unknown length): nothing is known
    if five_hour.is_none() && weekly.is_none() && monthly.is_none() {
        why.push("한도 기록 없음".to_owned());
    }
    Room {
        vendor: v.vendor,
        account: v.id.clone(),
        name: v.name.clone(),
        five_hour,
        weekly,
        monthly,
        over,
        why,
    }
}

/// Which other companies' tools to try instead, in order.
pub fn others(tool: Vendor) -> [Vendor; 3] {
    match tool {
        Vendor::Claude => [Vendor::Codex, Vendor::Agy, Vendor::OpenCode],
        Vendor::Codex => [Vendor::Agy, Vendor::Claude, Vendor::OpenCode],
        Vendor::Agy => [Vendor::Codex, Vendor::Claude, Vendor::OpenCode],
        Vendor::OpenCode => [Vendor::Claude, Vendor::Codex, Vendor::Agy],
    }
}

/// The tool's room, and when it is over a limit the first other company's tool with room.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Route {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<Room>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alternative: Option<Room>,
    /// Use another company's tool (exit code 3).
    pub handoff: bool,
}

/// `in_use`: the account id of the folder each tool uses in this environment, when known.
pub fn route(
    views: &[AccountView],
    tool: Vendor,
    account: Option<&str>,
    in_use: &dyn Fn(Vendor) -> Option<String>,
    limits: Limits,
) -> Route {
    let Some(mine) = pick(views, tool, account, in_use(tool).as_deref()).map(|v| room(v, limits)) else {
        return Route {
            tool: None,
            alternative: None,
            handoff: false,
        };
    };
    if !mine.over {
        return Route {
            tool: Some(mine),
            alternative: None,
            handoff: false,
        };
    }
    let alternative = others(tool)
        .into_iter()
        .filter_map(|v| pick(views, v, None, in_use(v).as_deref()))
        .map(|v| room(v, limits))
        .find(|r| !r.over && r.why.is_empty());
    Route {
        tool: Some(mine),
        alternative,
        handoff: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::WindowView;

    #[test]
    fn the_rules_match_jev_py() {
        let cases: &[(&str, u32, u32, bool, Depth, Review)] = &[
            ("오타 고치기", 1, 2, false, Depth::High, Review::Carbon),
            ("Fix a typo in the README", 1, 1, false, Depth::High, Review::Carbon),
            ("로그인 오타", 1, 1, true, Depth::High, Review::Astra),
            ("버튼 추가", 2, 40, false, Depth::High, Review::Astra),
            ("버튼 추가", 5, 40, true, Depth::High, Review::Astra),
            ("버튼 추가", 1, 300, true, Depth::High, Review::Astra),
            ("버튼 추가", 1, 299, false, Depth::High, Review::Astra),
            ("DB 스키마 바꾸기", 1, 10, true, Depth::High, Review::Astra),
            ("DB 스키마 바꾸기", 6, 10, true, Depth::Xhigh, Review::AstraNeon),
            ("Race in the lock", 2, 500, true, Depth::Xhigh, Review::AstraNeon),
            ("Concurrency fix", 1, 10, true, Depth::High, Review::Astra),
            ("여백 조정", 9, 900, false, Depth::High, Review::Carbon),
            ("색 바꾸고 배포", 9, 900, true, Depth::Xhigh, Review::AstraNeon),
        ];
        for (task, files, lines, need, depth, review) in cases {
            let p = plan(task, *files, *lines);
            assert_eq!(
                (p.need_plan, p.plan_depth, p.code_depth, p.review),
                (*need, *depth, *depth, *review),
                "{task}"
            );
        }
        // length in characters: 121 Korean characters need a plan, 120 do not, 301 are big
        let ko = |n: usize| "가".repeat(n);
        assert!(!plan(&ko(120), 1, 1).need_plan);
        assert!(plan(&ko(121), 1, 1).need_plan);
        assert_eq!(plan(&format!("보안 {}", ko(300)), 1, 1).review, Review::AstraNeon);
    }

    #[test]
    fn jev_counts_only_when_sure_and_never_lightens_a_cross_review() {
        let risky_big = plan("DB 스키마 바꾸기", 6, 10);
        let a = StartAnswers {
            need_plan: Some((false, 0.74)),
            depth: Some(("high".into(), 0.75)),
            review: Some(("astra".into(), 0.99)),
        };
        let (p, picked) = adopt(risky_big, &a);
        assert!(p.need_plan, "0.74 is not sure enough");
        assert_eq!(p.code_depth, Depth::High);
        assert_eq!(
            p.review,
            Review::AstraNeon,
            "never lighter than the rules' cross review"
        );
        assert_eq!(picked, ["depth"]);
        let (p, _) = adopt(
            plan("버튼 추가", 1, 1),
            &StartAnswers {
                review: Some(("carbon".into(), 0.9)),
                ..StartAnswers::default()
            },
        );
        assert_eq!(p.review, Review::Carbon);
    }

    #[test]
    fn the_safety_rules_come_first_and_jev_only_gets_the_grey_zone() {
        let f = |round, tests, confirmed_high, confirmed, unsure_high, repeat| Findings {
            round,
            tests,
            confirmed_high,
            confirmed,
            unsure_high,
            repeat,
        };
        let step = |x: Findings| next(&x).0;
        assert_eq!(step(f(0, Tests::Pass, 0, 3, 0, true)), Step::Ask);
        assert_eq!(step(f(1, Tests::Fail, 0, 0, 0, false)), Step::Fix);
        assert_eq!(step(f(2, Tests::Pass, 1, 0, 0, false)), Step::Ask);
        assert_eq!(next(&f(2, Tests::Pass, 1, 0, 0, false)).1, "반복 상한 2회");
        assert_eq!(step(f(0, Tests::Pass, 0, 0, 1, false)), Step::Ask);
        assert_eq!(step(f(0, Tests::Pass, 0, 2, 0, false)), Step::Fix);
        assert_eq!(step(f(1, Tests::None, 0, 2, 0, false)), Step::Ask);
        assert_eq!(step(f(1, Tests::Pass, 0, 0, 0, false)), Step::Done);
        let grey_case = f(1, Tests::Pass, 0, 2, 0, false);
        let (s, why) = next(&grey_case);
        assert!(grey(&grey_case, s, &why));
        let late = f(2, Tests::Pass, 0, 2, 0, false);
        let (s, why) = next(&late);
        assert!(!grey(&late, s, &why), "not at the round limit");
    }

    fn view(vendor: Vendor, id: &str, active: bool, windows: &[(&str, f64, bool)]) -> AccountView {
        AccountView {
            vendor,
            name: id.into(),
            id: id.into(),
            dir: None,
            in_config: true,
            windows: windows
                .iter()
                .map(|(w, used, passed)| WindowView {
                    window: (*w).into(),
                    group: None,
                    used_percent: *used,
                    resets_at: None,
                    resets_at_s: None,
                    measured_at: String::new(),
                    age_s: 0,
                    reset_passed: *passed,
                    stale: false,
                    source: String::new(),
                    forecast: None,
                })
                .collect(),
            note: None,
            failed: None,
            active,
            hidden: false,
        }
    }

    #[test]
    fn over_a_limit_hands_off_to_another_company_never_to_another_account() {
        let views = [
            view(
                Vendor::Codex,
                "gpt-a",
                true,
                &[("five_hour", 10.0, false), ("weekly", 72.0, false)],
            ),
            // a second GPT account with room: never chosen
            view(
                Vendor::Codex,
                "gpt-b",
                false,
                &[("five_hour", 0.0, false), ("weekly", 5.0, false)],
            ),
            view(
                Vendor::Agy,
                "gemini",
                true,
                &[("five_hour", 20.0, false), ("weekly", 30.0, false)],
            ),
        ];
        let r = route(&views, Vendor::Codex, None, &|_| None, Limits::default());
        assert!(r.handoff);
        assert_eq!(r.tool.as_ref().unwrap().account, "gpt-a");
        assert_eq!(r.tool.as_ref().unwrap().why, ["주간 72% (기준 70%)"]);
        assert_eq!(r.alternative.as_ref().unwrap().vendor, Vendor::Agy);
        // the window reset since: 0, so no hand-off
        let reset = [view(Vendor::Codex, "gpt-a", true, &[("weekly", 72.0, true)])];
        assert!(!route(&reset, Vendor::Codex, None, &|_| None, Limits::default()).handoff);
        // 5-hour at 85 is over
        let busy = [view(Vendor::Codex, "gpt-a", true, &[("five_hour", 85.0, false)])];
        let r = route(&busy, Vendor::Codex, None, &|_| None, Limits::default());
        assert!(r.handoff && r.alternative.is_none());
        // naming the account checks that one
        let r = route(&views, Vendor::Codex, Some("gpt-b"), &|_| None, Limits::default());
        assert!(!r.handoff);
        assert_eq!(r.tool.unwrap().account, "gpt-b");
        assert!(
            route(&views, Vendor::Claude, None, &|_| None, Limits::default())
                .tool
                .is_none()
        );
        // the folder in use now is the one checked, not the first one listed
        let in_use = |v: Vendor| (v == Vendor::Codex).then(|| "gpt-b".to_owned());
        assert!(!route(&views, Vendor::Codex, None, &in_use, Limits::default()).handoff);
        // a turned-off tool, an unknown window, a monthly meter at 99.5: no room known / still usable
        let mut off = [
            view(
                Vendor::Codex,
                "gpt-a",
                true,
                &[("five_hour", 10.0, false), ("weekly", 72.0, false)],
            ),
            view(
                Vendor::Agy,
                "gemini",
                true,
                &[("five_hour", 20.0, false), ("weekly", 30.0, false)],
            ),
        ];
        off[1].in_config = false;
        assert!(
            route(&off, Vendor::Codex, None, &|_| None, Limits::default())
                .alternative
                .is_none()
        );
        let unknown = [
            view(
                Vendor::Codex,
                "gpt-a",
                true,
                &[("five_hour", 10.0, false), ("weekly", 72.0, false)],
            ),
            view(Vendor::Agy, "gemini", true, &[("unknown", 10.0, false)]),
        ];
        assert!(
            route(&unknown, Vendor::Codex, None, &|_| None, Limits::default())
                .alternative
                .is_none()
        );
        let month = [view(Vendor::OpenCode, "oc", true, &[("monthly", 99.5, false)])];
        assert!(!route(&month, Vendor::OpenCode, None, &|_| None, Limits::default()).handoff);
    }
}
