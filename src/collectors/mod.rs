pub mod agy;
pub mod claude;
pub mod codex;
pub mod opencode;

use std::time::{Instant, SystemTime};

use serde::Serialize;

use crate::config::{AGY_ID, Config};
use crate::identity::{self, AGY_SCOPE};
use crate::model::Vendor;
use crate::store::Store;
use crate::time;

/// How to treat the tools that are asked rather than read from disk (agy, OpenCode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgyMode {
    /// Run when the cooldown has passed.
    Auto,
    Force,
    Skip,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub codex_new: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agy: Option<AgyRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opencode: Option<AgyRun>,
}

#[derive(Debug, Serialize)]
pub struct AgyRun {
    pub ok: bool,
    pub new: usize,
    pub ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Reads new Codex log events for every Codex account, then OpenCode Go's usage endpoint and `agy usage` if asked or
/// due.
/// The store lock is held only to read cursors and to write results — never while reading logs or running agy —
/// because Claude status lines wait on it.
pub fn collect(cfg: &Config, store: &Store, agy_mode: AgyMode) -> std::io::Result<Report> {
    let mut rep = Report::default();
    let cursors = store.lock()?.state.codex_cursor.clone();
    let scans: Vec<_> = cfg
        .of(Vendor::Codex)
        .filter_map(|acc| {
            let since = cursors.get(&acc.id).copied().unwrap_or(0);
            Some((acc.id.clone(), codex::scan(acc.dir.as_ref()?, &acc.id, since)))
        })
        .collect();
    let agy_exe = {
        let mut l = store.lock()?;
        for (id, samples) in scans {
            // another process may have moved the cursor while we were reading
            let since = l.state.codex_cursor.get(&id).copied().unwrap_or(0);
            let fresh: Vec<_> = samples.into_iter().filter(|s| s.t > since).collect();
            if let Some(newest) = fresh.iter().map(|s| s.t).max() {
                rep.codex_new += l.record(&fresh)?;
                l.state.codex_cursor.insert(id, newest);
            }
        }
        l.prune(time::now_ms())?;
        // Decided and stamped last, right before the lock is released and agy starts.
        let now_ms = time::now_ms();
        let run = match agy_mode {
            AgyMode::Skip => false,
            AgyMode::Force => !agy::running(&l.state, now_ms),
            // during a game agy waits (only process names are looked at)
            AgyMode::Auto => agy::due(&l.state, now_ms) && !crate::game_guard::game_running(),
        };
        let exe = cfg.agy_exe.clone().filter(|_| run);
        if exe.is_some() {
            l.state.agy_started = Some(now_ms);
        }
        l.save_state()?;
        exe.map(|e| (e, now_ms))
    };
    if let Some((exe, stamp)) = agy_exe {
        let start = Instant::now();
        let since = SystemTime::now();
        // who it signed in as: its own log names its process id and the account
        let result =
            agy::run(&exe).map(|(bytes, pid)| (bytes, identity::agy_login(&identity::agy_log_dir(), pid, since)));
        let ms = start.elapsed().as_millis() as u64;
        let mut l = store.lock()?;
        let finished = time::now_ms();
        // Only our own marker: a later run may have started after ours timed out.
        if l.state.agy_started == Some(stamp) {
            l.state.agy_started = None;
        }
        let result = result.and_then(|(bytes, login)| {
            let account = match &login {
                Some(lg) => lg.id.clone(),
                // once logins are told apart, a reading nobody can place would show as one more account
                None if l.state.has_logins(AGY_SCOPE) => return Err("어느 계정인지 확인하지 못함".to_owned()),
                None => AGY_ID.to_owned(),
            };
            Ok((agy::parse(&bytes, finished, &account)?, login))
        });
        rep.agy = Some(match result {
            Ok((samples, login)) => {
                if let Some(lg) = &login {
                    l.note_login(Vendor::Agy, AGY_SCOPE, lg, AGY_ID, finished)?;
                }
                let new = l.record(&samples)?;
                l.state.agy_last_ok = Some(finished);
                l.state.agy_error = None;
                AgyRun {
                    ok: true,
                    new,
                    ms,
                    error: None,
                }
            }
            Err(e) => {
                l.state.agy_last_fail = Some(finished);
                l.state.agy_error = Some(e.clone());
                AgyRun {
                    ok: false,
                    new: 0,
                    ms,
                    error: Some(e),
                }
            }
        });
        l.save_state()?;
    }
    // After agy, so a slow answer here never delays agy past its running marker; decided and stamped right before
    // the request, so the stamp says when it was really asked. A quick HTTPS request: fine during a game too.
    let oc = match &cfg.opencode_auth {
        Some(auth) if agy_mode != AgyMode::Skip => {
            let mut l = store.lock()?;
            let now_ms = time::now_ms();
            if opencode::due(&l.state, now_ms, agy_mode == AgyMode::Force) {
                l.state.opencode_asked = Some(now_ms);
                l.save_state()?;
                Some((auth.clone(), now_ms))
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some((auth, stamp)) = oc {
        let start = Instant::now();
        let result = opencode::read(&auth, time::now_ms());
        let ms = start.elapsed().as_millis() as u64;
        let mut l = store.lock()?;
        // another process may have asked again since; its answer is the newer one
        let newest = l.state.opencode_asked == Some(stamp);
        rep.opencode = Some(match result {
            Ok(samples) => {
                let new = l.record(&samples)?;
                if newest {
                    l.state.opencode_last_ok = Some(time::now_ms());
                    l.state.opencode_error = None;
                }
                AgyRun {
                    ok: true,
                    new,
                    ms,
                    error: None,
                }
            }
            Err(e) => {
                if newest {
                    l.state.opencode_error = Some(e.clone());
                }
                AgyRun {
                    ok: false,
                    new: 0,
                    ms,
                    error: Some(e),
                }
            }
        });
        l.save_state()?;
    }
    Ok(rep)
}
