//! Who is logged in, told apart without credentials:
//! - Claude: the config folder's `.claude.json` `oauthAccount` — its account id and email only (`.credentials.json`,
//!   which holds the tokens, is never opened). Switching with `/login` changes it.
//! - agy: the account an `agy` run signed in as, from that run's own log (it names its process id and the account).
//!
//! A login is kept as `id:` and a hash, so readings and state never hold the email; its label masks the email.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::model::Vendor;
use crate::paths;

pub const LOGIN_PREFIX: &str = "id:";

/// A login told apart by its account: `id` for the readings, `label` to show until the user names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub id: String,
    pub label: String,
}

pub fn is_login(account: &str) -> bool {
    account.starts_with(LOGIN_PREFIX)
}

/// Where agy logs in: one place for the machine.
pub const AGY_SCOPE: &str = "agy";

/// The login a place is on when it is signed out (`active_login`): no login id is empty.
pub const SIGNED_OUT: &str = "";

/// Where a Claude login logs in: its config folder.
pub fn claude_scope(folder_id: &str) -> String {
    format!("claude|{folder_id}")
}

/// A stable id that does not show whose it is: `id:` and 12 hex digits of a 64-bit FNV-1a hash of the vendor and the
/// account key (Claude's account id, agy's email, lowercased).
pub fn login_id(vendor: Vendor, key: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in vendor
        .as_str()
        .bytes()
        .chain(*b":")
        .chain(key.trim().to_ascii_lowercase().bytes())
    {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{LOGIN_PREFIX}{:012x}", h >> 16)
}

/// `so…e@gmail.com`: enough to tell two accounts apart on the user's own screen, not the whole address.
pub fn mask_email(email: &str) -> String {
    let email = email.trim();
    let Some((local, domain)) = email.split_once('@') else {
        return "계정".to_owned();
    };
    let chars: Vec<char> = local.chars().collect();
    let shown = match chars.len() {
        0 => String::new(),
        1..=3 => format!("{}…", chars[0]),
        n => format!("{}{}…{}", chars[0], chars[1], chars[n - 1]),
    };
    format!("{shown}@{domain}")
}

// ---------------------------------------------------------------------------------------------------------------
// Claude

/// Where Claude Code keeps the folder's account info: `<folder>/.claude.json`, or `~/.claude.json` for the default
/// `~/.claude` folder.
pub fn claude_json_path(dir: &Path) -> PathBuf {
    let inside = dir.join(".claude.json");
    let home = paths::home();
    if !inside.is_file() && paths::folder_id(dir) == paths::folder_id(&home.join(".claude")) {
        return home.join(".claude.json");
    }
    inside
}

#[derive(Deserialize)]
struct ClaudeJson {
    #[serde(rename = "oauthAccount")]
    oauth: Option<OAuthAccount>,
}

#[derive(Deserialize)]
struct OAuthAccount {
    #[serde(rename = "accountUuid")]
    uuid: Option<String>,
    #[serde(rename = "emailAddress")]
    email: Option<String>,
    #[serde(rename = "displayName")]
    display: Option<String>,
}

/// The logged-in account in a `.claude.json`: `Ok(None)` when logged out, `Err` when the file is not JSON. Read into a
/// small typed struct: everything else in the file is skipped, not kept.
pub fn claude_login(json: &[u8]) -> Result<Option<Login>, String> {
    let file = serde_json::from_slice::<ClaudeJson>(json).map_err(|e| e.to_string())?;
    Ok(file.oauth.and_then(oauth_login))
}

fn oauth_login(o: OAuthAccount) -> Option<Login> {
    let uuid = o.uuid.filter(|u| !u.trim().is_empty())?;
    let label = match (o.email.as_deref(), o.display.as_deref()) {
        (Some(e), _) if e.contains('@') => mask_email(e),
        (_, Some(d)) if d.contains('@') => mask_email(d),
        (_, Some(d)) if !d.trim().is_empty() => d.trim().to_owned(),
        _ => "Claude 계정".to_owned(),
    };
    Some(Login {
        id: login_id(Vendor::Claude, &uuid),
        label,
    })
}

// ---------------------------------------------------------------------------------------------------------------
// agy

/// Where agy writes one log per run: `cli-YYYYMMDD_HHMMSS.log`.
pub fn agy_log_dir() -> PathBuf {
    paths::home().join(".gemini").join("antigravity-cli").join("log")
}

/// Bytes read from the start of a log: the run's process id and its sign-in come within the first ~16 KB.
const LOG_HEAD: u64 = 64 * 1024;

/// The account the agy run with process id `pid` signed in as: the log changed since `since` that names `pid` as its
/// own process. Other agy runs at the same time (other apps) write their own logs with their own ids.
pub fn agy_login(dir: &Path, pid: u32, since: SystemTime) -> Option<Login> {
    let since = since.checked_sub(std::time::Duration::from_secs(2)).unwrap_or(since);
    let mut logs: Vec<(SystemTime, PathBuf)> = fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.starts_with("cli-") && n.ends_with(".log")
        })
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let t = m.modified().ok()?;
            (m.is_file() && t >= since).then(|| (t, e.path()))
        })
        .collect();
    // newest first: ours is among the last few
    logs.sort_by_key(|l| std::cmp::Reverse(l.0));
    logs.into_iter().take(20).find_map(|(_, p)| {
        let mut head = Vec::new();
        fs::File::open(&p).ok()?.take(LOG_HEAD).read_to_end(&mut head).ok()?;
        agy_log_email(&String::from_utf8_lossy(&head), pid)
    })
}

/// The account in one agy log, if that log is the run `pid`'s: `Starting language server process with pid <pid>`
/// and `OAuth: authenticated successfully as <email>` (or `applyAuthResult: email=<email>,`).
fn agy_log_email(text: &str, pid: u32) -> Option<Login> {
    let marker = format!("process with pid {pid}");
    let ours = text
        .match_indices(&marker)
        .any(|(i, m)| !text[i + m.len()..].chars().next().is_some_and(|c| c.is_ascii_digit()));
    if !ours {
        return None;
    }
    let after = |key: &str| {
        text.find(key).map(|i| {
            text[i + key.len()..]
                .split(|c: char| c.is_whitespace() || c == ',')
                .next()
                .unwrap_or("")
                .trim_end_matches(['.', ')', ']'])
                .to_owned()
        })
    };
    let email = after("authenticated successfully as ")
        .filter(|e| e.contains('@'))
        .or_else(|| after("applyAuthResult: email=").filter(|e| e.contains('@')))?;
    Some(Login {
        id: login_id(Vendor::Agy, &email),
        label: mask_email(&email),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_ids_are_stable_and_say_nothing() {
        let a = login_id(Vendor::Agy, "Someone@Gmail.com ");
        assert_eq!(
            a,
            login_id(Vendor::Agy, "someone@gmail.com"),
            "case and spaces do not matter"
        );
        assert_ne!(
            a,
            login_id(Vendor::Claude, "someone@gmail.com"),
            "the tool is part of the id"
        );
        assert!(a.starts_with("id:") && a.len() == 15 && !a.contains("someone"), "{a}");
        assert!(is_login(&a) && !is_login("agy") && !is_login("c:\\users\\me\\.claude"));
    }

    #[test]
    fn emails_are_masked() {
        assert_eq!(mask_email("someone.else@gmail.com"), "so…e@gmail.com");
        assert_eq!(mask_email("abc@x.io"), "a…@x.io");
        assert_eq!(mask_email("no-at-sign"), "계정");
    }

    #[test]
    fn claude_login_reads_only_the_account() {
        let json = br#"{"numStartups":3,"projects":{"a":{"x":1}},"oauthAccount":{"accountUuid":"8f0c-1",
            "emailAddress":"person.one@example.com","displayName":"P","organizationName":"o"},"tips":[1,2]}"#;
        let l = claude_login(json).unwrap().unwrap();
        assert_eq!(l.label, "pe…e@example.com");
        assert_eq!(l.id, login_id(Vendor::Claude, "8f0c-1"));
        assert_eq!(claude_login(br#"{"projects":{}}"#), Ok(None), "logged out");
        assert_eq!(
            claude_login(br#"{"oauthAccount":{"emailAddress":"a@b.c"}}"#),
            Ok(None),
            "no id"
        );
        assert!(
            claude_login(b"{\"oauthAccount\":").is_err(),
            "half a file is not a logout"
        );
        let only_name = claude_login(br#"{"oauthAccount":{"accountUuid":"u","displayName":"alice@example.com"}}"#);
        assert_eq!(
            only_name.unwrap().unwrap().label,
            "al…e@example.com",
            "an email as the name is masked too"
        );
    }

    #[test]
    fn agy_logs_are_matched_by_their_process_id() {
        let log = "I1208 00:19:17.47 53 server.go:2994] Starting language server process with pid 37140\n\
                   W1208 00:19:17.48 49 cache.go:269] error getting token source: You are not logged into Antigravity.\n\
                   I1208 00:19:17.97 1 server_oauth.go:221] applyAuthResult: email=Some.One@gmail.com, authMethod=consumer\n\
                   I1208 00:19:17.97 1 server_oauth.go:226] OAuth: authenticated successfully as Some.One@gmail.com\n";
        let l = agy_log_email(log, 37140).unwrap();
        assert_eq!(l.id, login_id(Vendor::Agy, "some.one@gmail.com"));
        assert_eq!(l.label, "So…e@gmail.com");
        assert!(
            agy_log_email(log, 3714).is_none(),
            "a prefix of the id is another process"
        );
        assert!(agy_log_email(log, 1).is_none());
        let only_apply = log.replace("OAuth: authenticated successfully as Some.One@gmail.com", "");
        assert_eq!(agy_log_email(&only_apply, 37140).unwrap().id, l.id);
        let signed_out = "Starting language server process with pid 9\nYou are not logged into Antigravity.\n";
        assert!(agy_log_email(signed_out, 9).is_none());
    }

    #[test]
    fn agy_login_finds_its_own_log_among_others() {
        let dir = tempfile::tempdir().unwrap();
        let since = SystemTime::now();
        let write = |name: &str, pid: u32, email: &str| {
            fs::write(
                dir.path().join(name),
                format!(
                    "Starting language server process with pid {pid}\nOAuth: authenticated successfully as {email}\n"
                ),
            )
            .unwrap();
        };
        write("cli-20261208_001917.log", 100, "first@gmail.com");
        write("cli-20261208_001917b.log", 200, "second@gmail.com");
        fs::write(dir.path().join("other.txt"), "process with pid 200").unwrap();
        assert_eq!(
            agy_login(dir.path(), 200, since).unwrap().id,
            login_id(Vendor::Agy, "second@gmail.com")
        );
        assert_eq!(
            agy_login(dir.path(), 100, since).unwrap().id,
            login_id(Vendor::Agy, "first@gmail.com")
        );
        assert!(agy_login(dir.path(), 300, since).is_none());
        assert!(agy_login(&dir.path().join("missing"), 100, since).is_none());
    }

    #[test]
    fn the_default_folder_keeps_its_file_at_home() {
        let home = paths::home();
        assert_eq!(claude_json_path(&home.join(".claude")), home.join(".claude.json"));
        assert_eq!(
            claude_json_path(Path::new("D:/claude-work")),
            Path::new("D:/claude-work").join(".claude.json")
        );
    }
}
