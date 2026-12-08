use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use serde_json::{Value, json};

use headroom::accounts::Directory;
use headroom::accuracy;
use headroom::collectors::{self, AgyMode};
use headroom::config::{self, Config};
use headroom::model::{FIVE_HOUR, MONTHLY, Vendor, WEEKLY};
use headroom::predict::{self, Confidence, Outlook};
use headroom::report::{self, AccountView};
use headroom::setup::{self, Action};
use headroom::store::Store;
use headroom::{identity, line, paths, proc, time};

#[derive(Parser)]
#[command(
    name = "headroom",
    version,
    about = "Plan limits of Claude Code, Codex and Antigravity, per account"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show each account's limits (reads new Codex logs first, and agy when due)
    Status {
        #[arg(long)]
        json: bool,
        /// Only show what is stored; read nothing new
        #[arg(long)]
        offline: bool,
        /// Ask agy now even inside its 5-minute cooldown
        #[arg(long)]
        refresh: bool,
    },
    /// Read new values without showing them
    Scan {
        #[arg(long)]
        force_agy: bool,
        #[arg(long)]
        json: bool,
    },
    /// Claude Code status line command (reads Claude Code's JSON on stdin)
    Statusline,
    /// Connect a tool to headroom
    Setup {
        #[command(subcommand)]
        what: SetupCmd,
    },
    /// Show config and data paths
    Config,
    /// Start the notification-area icon (headroom-tray.exe next to this program)
    Tray,
    /// Start the icon when you log in to Windows: `on`, `off`, or nothing to see which
    Autostart {
        #[arg(value_parser = ["on", "off"])]
        state: Option<String>,
    },
    /// How well the forecast did on windows that have already reset
    Stats {
        /// Replay stored history and score the forecasts
        #[arg(long)]
        accuracy: bool,
        /// How many days back (1–3650)
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=3650))]
        days: u32,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum SetupCmd {
    /// Point a Claude account's status line at headroom (shows the change unless --apply / --undo)
    Claude {
        /// Config folder (default: CLAUDE_CONFIG_DIR or ~/.claude)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Account name from accounts.toml
        #[arg(long, conflicts_with = "dir")]
        account: Option<String>,
        #[arg(long)]
        apply: bool,
        #[arg(long, conflicts_with = "apply")]
        undo: bool,
    },
}

/// Turns starting the tray at log-in on or off, or says which it is.
fn autostart(state: Option<&str>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let tray = headroom::autostart::tray_exe(&exe);
    match state {
        Some(s) => {
            headroom::autostart::set(s == "on", &tray)?;
            println!(
                "{}",
                if s == "on" {
                    "Windows에 로그인하면 트레이가 켜집니다"
                } else {
                    "자동 시작을 껐습니다"
                }
            );
        }
        None => println!(
            "자동 시작: {}",
            if headroom::autostart::is_on() {
                "켜짐"
            } else {
                "꺼짐"
            }
        ),
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.cmd {
        Cmd::Statusline => {
            statusline();
            Ok(())
        }
        Cmd::Status { json, offline, refresh } => status(json, offline, refresh),
        Cmd::Scan { force_agy, json } => scan(force_agy, json),
        Cmd::Setup {
            what:
                SetupCmd::Claude {
                    dir,
                    account,
                    apply,
                    undo,
                },
        } => setup_claude(dir, account, apply, undo),
        Cmd::Config => show_config(),
        Cmd::Tray => start_tray(),
        Cmd::Autostart { state } => autostart(state.as_deref()),
        Cmd::Stats {
            accuracy: _,
            days,
            json,
        } => stats(days, json),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("headroom: {e}");
            ExitCode::FAILURE
        }
    }
}

fn store() -> Store {
    Store::new(paths::data_dir())
}

/// How often the status line starts a background `scan` so the other tools' numbers stay fresh.
const BG_SCAN_EVERY_MS: i64 = 2 * 60_000;

/// Must be quick and must never fail loudly: Claude Code shows whatever this prints.
fn statusline() {
    let mut input = Vec::new();
    let _ = std::io::stdin().take(4 << 20).read_to_end(&mut input);
    let now = time::now_ms();
    let dir = config::default_claude_dir();
    let id = paths::folder_id(&dir);
    let mut samples = collectors::claude::parse_statusline(&input, &id, now);
    let cfg = Config::load().ok();
    let store = store();
    let mut previous = None;
    let mut latest = None;
    let mut people = None;
    let mut start_scan = false;
    if let Ok(mut l) = store.lock() {
        // whose limits these are: the account this folder is logged in as now (switched with /login)
        let (login, mut changed) = collectors::claude::login(&mut l.state, &dir, &id);
        let scope = identity::claude_scope(&id);
        match &login {
            Some(lg) => {
                // a session that has not asked anything since /login still shows the account it had
                let whose = collectors::claude::owner(&l.latest, &l.state, &scope, &samples, &lg.id)
                    .unwrap_or_else(|| lg.id.clone());
                for s in &mut samples {
                    s.account = whose.clone();
                }
                changed |= l.note_login(Vendor::Claude, &scope, lg, &id, now).unwrap_or(false);
            }
            // signed out: an older session's readings still belong to whose reset times they carry; the place has no
            // login now. Before logins were told apart, the folder's own readings as before.
            None if l.state.has_logins(&scope) => {
                match collectors::claude::owner(&l.latest, &l.state, &scope, &samples, identity::SIGNED_OUT) {
                    Some(whose) => samples.iter_mut().for_each(|s| s.account = whose.clone()),
                    None => samples.clear(),
                }
                if l.state.active_login.get(&scope).map(String::as_str) != Some(identity::SIGNED_OUT) {
                    l.state
                        .active_login
                        .insert(scope.clone(), identity::SIGNED_OUT.to_owned());
                    changed = true;
                }
            }
            None => {}
        }
        if !samples.is_empty() {
            let _ = l.record(&samples);
        }
        let due = l.state.bg_scan_started.is_none_or(|t| now - t >= BG_SCAN_EVERY_MS);
        if due {
            l.state.bg_scan_started = Some(now);
            changed = true;
        }
        let saved = !changed || l.save_state().is_ok();
        start_scan = due && saved;
        latest = Some(l.latest.clone());
        people = Some(Directory::new(cfg.as_ref(), &l.state));
        previous = l
            .state
            .claude_previous_statusline
            .get(&id)
            .filter(|v| !setup::is_ours(v))
            .and_then(|v| v.get("command"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    let mut lines = Vec::new();
    if let Some(cmd) = previous.filter(|c| !c.trim().is_empty())
        && let Ok(out) = proc::run_hidden(&mut proc::shell(&cmd), Some(&input), Duration::from_secs(5))
    {
        let text = String::from_utf8_lossy(&out.stdout).trim_end().to_owned();
        if !text.is_empty() {
            lines.push(text);
        }
    }
    if let (Some(latest), Some(people)) = (latest, people) {
        let history = line::history_since(&latest, now)
            .and_then(|since| store.read_samples(since).ok())
            .map(|s| predict::by_key(&s))
            .unwrap_or_default();
        let ours = line::compact(cfg.as_ref(), &latest, &history, now, &people);
        if !ours.is_empty() {
            lines.push(ours);
        }
    }
    println!("{}", lines.join("\n"));
    if start_scan {
        spawn_background_scan();
    }
}

/// `headroom scan` in the background (Codex now, agy when due), hidden and not waited for.
fn spawn_background_scan() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = proc::spawn_detached(std::process::Command::new(exe).arg("scan"));
    }
}

fn status(as_json: bool, offline: bool, refresh: bool) -> Result<(), String> {
    let cfg = Config::load()?;
    let store = store();
    let collected = if offline {
        None
    } else {
        let mode = if refresh { AgyMode::Force } else { AgyMode::Auto };
        Some(collectors::collect(&cfg, &store, mode).map_err(|e| e.to_string())?)
    };
    let now = time::now_ms();
    // History only as far back as the windows that can still get a forecast need.
    let need = {
        let l = store.lock().map_err(|e| e.to_string())?;
        l.latest
            .samples
            .values()
            .filter(|s| {
                s.resets_at.is_some_and(|r| r * 1000 > now)
                    && now - s.t <= predict::STALE_AFTER_MS
                    && s.used_percent < predict::FULL
            })
            .map(|s| s.t - predict::lookback_ms(&s.window))
            .min()
    };
    let history = match need {
        Some(since) => predict::by_key(&store.read_samples(since).map_err(|e| e.to_string())?),
        None => Default::default(),
    };
    let views = {
        let l = store.lock().map_err(|e| e.to_string())?;
        report::build(&cfg, &l.latest, &l.state, &history, now)
    };
    if as_json {
        let out = json!({ "generated_at": time::iso_ms(now), "accounts": views, "collected": collected });
        println!("{}", serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?);
    } else {
        print_status(&views, now);
        if let Some(agy) = collected.and_then(|c| c.agy).filter(|a| !a.ok) {
            println!("\nagy 조회 실패: {}", agy.error.unwrap_or_default());
        }
    }
    Ok(())
}

fn print_status(views: &[AccountView], now_ms: i64) {
    for (i, v) in views.iter().filter(|v| !v.hidden).enumerate() {
        if i > 0 {
            println!();
        }
        let dir = v.dir.as_deref().map(|d| format!("  {d}")).unwrap_or_default();
        // the other login of a folder or of agy: its numbers are from when it was last logged in
        let away = if v.active {
            ""
        } else {
            "  (지금 쓰는 계정 아님)"
        };
        println!("{} · {}{dir}{away}", vendor_label(v.vendor), v.name);
        if let Some(n) = &v.note {
            println!("  {n}");
        }
        if let Some(e) = &v.failed {
            println!("  마지막 조회 실패 — 아래는 그 전 값: {e}");
        }
        for w in &v.windows {
            let group = w.group.as_deref().map(|g| format!("{g} ")).unwrap_or_default();
            let label = match w.window.as_str() {
                FIVE_HOUR => "5시간".to_owned(),
                WEEKLY => "주간".to_owned(),
                MONTHLY => "월간".to_owned(),
                other => other.to_owned(),
            };
            let reset = match w.resets_at_s {
                Some(_) if w.reset_passed => "초기화 지남 — 지금은 더 낮음".to_owned(),
                Some(r) => format!("초기화 {}", time::local_short(r, now_ms)),
                None => String::new(),
            };
            let outlook = w
                .forecast
                .as_ref()
                .map(|f| outlook_text(&f.outlook, f.confidence, now_ms))
                .unwrap_or_default();
            println!(
                "  {group}{label:<4} {:>5.1}%   {reset}   ({}){outlook}",
                w.used_percent,
                time::ago(w.age_s)
            );
        }
    }
}

/// What the forecast says, in the user's words. Empty when it has nothing to add.
fn outlook_text(o: &Outlook, c: Confidence, now_ms: i64) -> String {
    let sure = match c {
        Confidence::High => "높음",
        Confidence::Medium => "보통",
        _ => "낮음",
    };
    match o {
        Outlook::RunsOut { at_ms } => {
            format!(
                "   · 이 속도면 {}에 바닥 (신뢰 {sure})",
                time::local_short(at_ms / 1000, now_ms)
            )
        }
        Outlook::ResetsFirst { projected_at_reset } => {
            format!("   · 이 속도면 초기화 때 약 {projected_at_reset:.0}% (신뢰 {sure})")
        }
        Outlook::Steady { .. } => "   · 변화 없음".to_owned(),
        Outlook::Exhausted => "   · 다 씀".to_owned(),
        Outlook::Stale => "   · 최근 기록 없음 — 예측 안 함".to_owned(),
        Outlook::Unknown | Outlook::ResetPassed => String::new(),
    }
}

fn stats(days: u32, as_json: bool) -> Result<(), String> {
    let now = time::now_ms();
    let samples = store()
        .read_samples(now - i64::from(days) * 86_400_000)
        .map_err(|e| e.to_string())?;
    let rep = accuracy::replay(&samples, now);
    if as_json {
        println!("{}", serde_json::to_string_pretty(&rep).map_err(|e| e.to_string())?);
        return Ok(());
    }
    let pct = (rep.forecasts * 100).checked_div(rep.points).unwrap_or(0);
    println!(
        "끝난 창 {}개 (끝을 못 본 창 {}개) · 판단 시점 {}개 중 예측 {}개 ({pct}%)",
        rep.windows_done, rep.windows_unseen_end, rep.points, rep.forecasts
    );
    if rep.rows.is_empty() {
        println!("아직 채점할 기록이 없습니다. 며칠 쓰면서 쌓이면 다시 보세요.");
        return Ok(());
    }
    println!(
        "
{:<8} {:<6} {:>4}  {:<22} {:<22} {:>5} {:>4}",
        "창", "누가", "시점", "바닥 시각 오차(분)", "초기화 때 오차(%p)", "헛경고", "놓침"
    );
    let num = |m: Option<f64>, a: Option<f64>, n: usize| match (m, a) {
        (Some(m), Some(a)) => format!("{m:.1} / {a:.1} ({n})"),
        _ => "-".to_owned(),
    };
    for r in &rep.rows {
        let window = match r.window.as_str() {
            FIVE_HOUR => "5시간".to_owned(),
            WEEKLY => "주간".to_owned(),
            MONTHLY => "월간".to_owned(),
            w => w.to_owned(),
        };
        let by = match r.by.as_str() {
            "high" => "신뢰 높음",
            "medium" => "신뢰 보통",
            "low" => "신뢰 낮음",
            _ => "단순 평균",
        };
        println!(
            "{window:<8} {by:<6} {:>4}  {:<22} {:<22} {:>5} {:>4}",
            r.points,
            num(r.runs_out_median_min, r.runs_out_mean_min, r.runs_out_n),
            num(r.reset_median_pct, r.reset_mean_pct, r.reset_n),
            r.false_alarms,
            r.misses
        );
    }
    println!(
        "
오차는 중앙값 / 평균 (개수). '단순 평균'은 창이 시작된 뒤 평균 속도로 같은 시점에 낸 예측입니다."
    );
    Ok(())
}

fn vendor_label(v: Vendor) -> &'static str {
    match v {
        Vendor::Claude => "Claude",
        Vendor::Codex => "Codex",
        Vendor::Agy => "Antigravity",
        Vendor::OpenCode => "OpenCode Go",
    }
}

fn scan(force_agy: bool, as_json: bool) -> Result<(), String> {
    let cfg = Config::load()?;
    let mode = if force_agy { AgyMode::Force } else { AgyMode::Auto };
    let rep = collectors::collect(&cfg, &store(), mode).map_err(|e| e.to_string())?;
    if as_json {
        println!("{}", serde_json::to_string(&rep).map_err(|e| e.to_string())?);
    } else {
        print!("Codex 새 값 {}개", rep.codex_new);
        match &rep.agy {
            Some(a) if a.ok => println!(" · agy 새 값 {}개 ({:.1}초)", a.new, a.ms as f64 / 1000.0),
            Some(a) => println!(" · agy 실패: {}", a.error.as_deref().unwrap_or("")),
            None => println!(" · agy는 이번에 건너뜀(5분 간격)"),
        }
        match &rep.opencode {
            Some(o) if o.ok => println!("OpenCode 새 값 {}개 ({:.1}초)", o.new, o.ms as f64 / 1000.0),
            Some(o) => println!("OpenCode 실패: {}", o.error.as_deref().unwrap_or("")),
            None => {}
        }
    }
    Ok(())
}

fn setup_claude(dir: Option<PathBuf>, account: Option<String>, apply: bool, undo: bool) -> Result<(), String> {
    let cfg = Config::load()?;
    let dir = match (dir, account) {
        // `~` is not expanded by cmd, and `.` must become the real folder before it names an account
        (Some(d), _) => {
            let d = if d.to_string_lossy().starts_with('~') {
                paths::expand(&d.to_string_lossy())
            } else {
                d
            };
            std::path::absolute(&d).unwrap_or(d)
        }
        (None, Some(name)) => cfg
            .by_name(Vendor::Claude, &name)
            .and_then(|a| a.dir.clone())
            .ok_or_else(|| format!("accounts.toml에 Claude 계정 `{name}`이 없습니다"))?,
        (None, None) => config::default_claude_dir(),
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let action = if apply {
        Action::Apply
    } else if undo {
        Action::Undo
    } else {
        Action::Show
    };
    let o = setup::claude(&dir, &exe, action, &store())?;
    let show = |v: &Option<Value>| v.as_ref().map_or("(없음)".to_owned(), |v| v.to_string());
    println!("{}", o.settings.display());
    println!("  statusLine 지금: {}", show(&o.before));
    if o.changed || action == Action::Show {
        println!("  statusLine 다음: {}", show(&o.after));
    }
    println!("{}", o.message);
    Ok(())
}

fn start_tray() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let tray = exe.with_file_name(if cfg!(windows) {
        "headroom-tray.exe"
    } else {
        "headroom-tray"
    });
    if !tray.is_file() {
        return Err(format!(
            "{} 이 없습니다 (cargo install --path . 로 함께 설치됩니다)",
            tray.display()
        ));
    }
    proc::spawn_detached(&mut std::process::Command::new(tray)).map_err(|e| e.to_string())?;
    println!("트레이를 켰습니다. 이미 켜져 있으면 그대로 둡니다.");
    Ok(())
}

fn show_config() -> Result<(), String> {
    let cfg = Config::load()?;
    let note = if cfg.from_file {
        ""
    } else {
        "  (없음 — 기본값 사용)"
    };
    println!("설정 파일: {}{note}", cfg.path.display());
    println!("데이터: {}", paths::data_dir().display());
    match &cfg.agy_exe {
        Some(p) => println!("agy: {}", p.display()),
        None => println!("agy: 없음"),
    }
    for a in &cfg.accounts {
        let dir = a.dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default();
        println!("  {:<7} {:<10} {dir}", a.vendor.as_str(), a.name);
    }
    if !cfg.from_file {
        println!("\n계정을 나누려면 설정 파일에 예를 들어:\n");
        println!(
            "[[claude]]\nname = \"main\"\ndir = \"~/.claude\"\n\n[[claude]]\nname = \"work\"\ndir = \"D:/claude-work\""
        );
    }
    Ok(())
}
