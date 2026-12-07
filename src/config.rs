//! `accounts.toml` — which config folders are which accounts.
//!
//! ```toml
//! [[claude]]
//! name = "main"
//! dir = "~/.claude"
//!
//! [[claude]]
//! name = "work"
//! dir = "D:/claude-work"     # logged in with CLAUDE_CONFIG_DIR=D:/claude-work claude
//!
//! [[codex]]
//! name = "main"
//! dir = "~/.codex"
//!
//! [agy]
//! enabled = true
//! # exe = "C:/Users/me/AppData/Local/agy/bin/agy.exe"
//!
//! [opencode]
//! enabled = true
//! # auth = "~/.local/share/opencode/auth.json"
//!
//! [[account]]                # a name for an account, or hide it (the tray's 계정 tab writes these)
//! vendor = "claude"
//! id = "id:1a2b3c4d5e6f"     # a login (see `identity`), a folder id, `agy` or `opencode`
//! name = "회사"
//! hidden = false
//! ```
//!
//! Without the file (or without a section) each vendor has one `default` account: `CLAUDE_CONFIG_DIR` or
//! `~/.claude`, `CODEX_HOME` or `~/.codex`, agy if `agy.exe` is installed, and OpenCode Go if OpenCode's login
//! file exists (its `opencode-go` key is read only to ask OpenCode's usage endpoint, and never shown or stored).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::Vendor;
use crate::paths;

pub const AGY_ID: &str = "agy";
pub const OPENCODE_ID: &str = "opencode";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileCfg {
    #[serde(default)]
    claude: Vec<DirEntry>,
    #[serde(default)]
    codex: Vec<DirEntry>,
    #[serde(default)]
    agy: Option<AgyEntry>,
    #[serde(default)]
    opencode: Option<OpenCodeEntry>,
    #[serde(default)]
    account: Vec<AccountEntry>,
}

/// The user's name for one account, and whether it is hidden.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AccountEntry {
    pub vendor: Vendor,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenCodeEntry {
    #[serde(default = "yes")]
    enabled: bool,
    auth: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DirEntry {
    name: String,
    dir: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgyEntry {
    #[serde(default = "yes")]
    enabled: bool,
    exe: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub vendor: Vendor,
    /// Stable id: config folder id, or `agy`.
    pub id: String,
    pub name: String,
    pub dir: Option<PathBuf>,
}

#[derive(Debug)]
pub struct Config {
    pub path: PathBuf,
    pub from_file: bool,
    pub accounts: Vec<Account>,
    pub agy_exe: Option<PathBuf>,
    /// OpenCode's login file, when OpenCode Go is shown.
    pub opencode_auth: Option<PathBuf>,
    /// The user's names and hidden flags (`[[account]]`).
    pub overrides: Vec<AccountEntry>,
}

pub fn config_path() -> PathBuf {
    paths::data_dir().join("accounts.toml")
}

fn env_dir(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The folder Claude Code uses in this environment.
pub fn default_claude_dir() -> PathBuf {
    env_dir("CLAUDE_CONFIG_DIR").unwrap_or_else(|| paths::home().join(".claude"))
}

/// The folder Codex uses in this environment.
pub fn default_codex_dir() -> PathBuf {
    env_dir("CODEX_HOME").unwrap_or_else(|| paths::home().join(".codex"))
}

/// OpenCode's login file: `$XDG_DATA_HOME/opencode/auth.json`, else `~/.local/share/opencode/auth.json`.
pub fn default_opencode_auth() -> PathBuf {
    env_dir("XDG_DATA_HOME")
        .unwrap_or_else(|| paths::home().join(".local").join("share"))
        .join("opencode")
        .join("auth.json")
}

/// `%LOCALAPPDATA%\agy\bin\agy.exe`, then `agy.exe` on PATH.
pub fn find_agy() -> Option<PathBuf> {
    let installed = env_dir("LOCALAPPDATA").map(|d| d.join("agy").join("bin").join("agy.exe"));
    if let Some(p) = installed.filter(|p| p.is_file()) {
        return Some(p);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("agy.exe"))
        .find(|p| p.is_file())
}

/// Saves the user's name and hidden flag for one account as an `[[account]]` in the file at `path`, keeping its other
/// settings (comments are not kept). A blank name that is not hidden removes the entry. Written to a temporary file
/// and moved into place, and only if the result still loads.
pub fn save_account(path: &Path, entry: AccountEntry) -> Result<(), String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut table: toml::Table = text.parse().map_err(|e| format!("{}: {e}", path.display()))?;
    let mut list: Vec<AccountEntry> = match table.remove("account") {
        Some(v) => v.try_into().map_err(|e| format!("{}: {e}", path.display()))?,
        None => Vec::new(),
    };
    list.retain(|e| !(e.vendor == entry.vendor && e.id == entry.id));
    let name = entry
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned);
    if entry.hidden || name.is_some() {
        list.push(AccountEntry { name, ..entry });
    }
    if !list.is_empty() {
        table.insert(
            "account".to_owned(),
            toml::Value::try_from(&list).map_err(|e| e.to_string())?,
        );
    }
    let out = toml::to_string(&table).map_err(|e| e.to_string())?;
    Config::from_text(path.to_path_buf(), Some(&out))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, out).map_err(|e| e.to_string())?;
    crate::store::replace_file(&tmp, path).map_err(|e| e.to_string())
}

impl Config {
    pub fn load() -> Result<Config, String> {
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => Config::from_text(path, Some(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::from_text(path, None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn from_text(path: PathBuf, text: Option<&str>) -> Result<Config, String> {
        let file: FileCfg = match text {
            Some(t) => toml::from_str(t).map_err(|e| format!("{}: {e}", path.display()))?,
            None => FileCfg::default(),
        };
        let mut accounts = Vec::new();
        dir_accounts(Vendor::Claude, &file.claude, default_claude_dir, &mut accounts)?;
        dir_accounts(Vendor::Codex, &file.codex, default_codex_dir, &mut accounts)?;
        let agy = file.agy.unwrap_or(AgyEntry {
            enabled: true,
            exe: None,
        });
        let agy_exe = if agy.enabled {
            agy.exe.as_deref().map(paths::expand).or_else(find_agy)
        } else {
            None
        };
        if agy_exe.is_some() {
            accounts.push(Account {
                vendor: Vendor::Agy,
                id: AGY_ID.to_owned(),
                name: "default".to_owned(),
                dir: None,
            });
        }
        let oc = file.opencode.unwrap_or(OpenCodeEntry {
            enabled: true,
            auth: None,
        });
        let opencode_auth = oc
            .enabled
            .then(|| oc.auth.as_deref().map_or_else(default_opencode_auth, paths::expand))
            .filter(|p| p.is_file());
        if opencode_auth.is_some() {
            accounts.push(Account {
                vendor: Vendor::OpenCode,
                id: OPENCODE_ID.to_owned(),
                name: "default".to_owned(),
                dir: None,
            });
        }
        Ok(Config {
            path,
            from_file: text.is_some(),
            accounts,
            agy_exe,
            opencode_auth,
            overrides: file.account,
        })
    }

    pub fn of(&self, vendor: Vendor) -> impl Iterator<Item = &Account> {
        self.accounts.iter().filter(move |a| a.vendor == vendor)
    }

    pub fn by_name(&self, vendor: Vendor, name: &str) -> Option<&Account> {
        self.of(vendor).find(|a| a.name == name)
    }

    pub fn by_id(&self, vendor: Vendor, id: &str) -> Option<&Account> {
        self.of(vendor).find(|a| a.id == id)
    }

    /// The account of a config folder. A folder missing from the file is named after the folder.
    pub fn dir_account(&self, vendor: Vendor, dir: &Path) -> Account {
        let id = paths::folder_id(dir);
        self.by_id(vendor, &id).cloned().unwrap_or_else(|| Account {
            vendor,
            name: folder_name(&id),
            id,
            dir: Some(dir.to_path_buf()),
        })
    }
}

/// Last part of a folder id (`c:\users\me\.claude-work` → `.claude-work`).
pub fn folder_name(id: &str) -> String {
    id.rsplit('\\')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(id)
        .to_owned()
}

fn dir_accounts(
    vendor: Vendor,
    entries: &[DirEntry],
    default_dir: fn() -> PathBuf,
    out: &mut Vec<Account>,
) -> Result<(), String> {
    if entries.is_empty() {
        let dir = default_dir();
        out.push(Account {
            vendor,
            id: paths::folder_id(&dir),
            name: "default".to_owned(),
            dir: Some(dir),
        });
        return Ok(());
    }
    for e in entries {
        let name = e.name.trim();
        if name.is_empty() {
            return Err(format!("[[{}]] needs a name", vendor.as_str()));
        }
        let dir = paths::expand(&e.dir);
        let id = paths::folder_id(&dir);
        if out.iter().any(|a| a.vendor == vendor && (a.name == name || a.id == id)) {
            return Err(format!(
                "[[{}]] `{name}`: the same name or folder appears twice",
                vendor.as_str()
            ));
        }
        out.push(Account {
            vendor,
            id,
            name: name.to_owned(),
            dir: Some(dir),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(text: &str) -> Result<Config, String> {
        Config::from_text(PathBuf::from("accounts.toml"), Some(text))
    }

    #[test]
    fn named_accounts_from_file() {
        let c = cfg(
            "[[claude]]\nname = \"main\"\ndir = \"C:/a/.claude\"\n[[claude]]\nname = \"work\"\ndir = \"D:/claude-work/\"\n\
             [[codex]]\nname = \"main\"\ndir = \"C:/a/.codex\"\n[agy]\nenabled = false\n",
        )
        .unwrap();
        let claude: Vec<_> = c.of(Vendor::Claude).map(|a| (a.name.as_str(), a.id.as_str())).collect();
        assert_eq!(claude, [("main", "c:\\a\\.claude"), ("work", "d:\\claude-work")]);
        assert_eq!(c.of(Vendor::Codex).count(), 1);
        assert_eq!(c.of(Vendor::Agy).count(), 0);
        assert_eq!(c.dir_account(Vendor::Claude, Path::new("d:\\Claude-Work")).name, "work");
        assert_eq!(c.dir_account(Vendor::Claude, Path::new("E:/other")).name, "other");
    }

    #[test]
    fn missing_sections_fall_back_to_default() {
        let c = cfg("[agy]\nenabled = false\n").unwrap();
        assert_eq!(c.of(Vendor::Claude).next().unwrap().name, "default");
        assert_eq!(c.of(Vendor::Codex).next().unwrap().name, "default");
    }

    #[test]
    fn rejects_duplicates_and_unknown_keys() {
        assert!(
            cfg("[[claude]]\nname = \"a\"\ndir = \"C:/x\"\n[[claude]]\nname = \"b\"\ndir = \"c:\\\\X\\\\\"\n").is_err()
        );
        assert!(cfg("[[claude]]\nname = \"a\"\ndir = \"C:/x\"\ntoken = \"no\"\n").is_err());
        assert!(cfg("[opencode]\nkey = \"no\"\n").is_err(), "keys never go in this file");
    }

    #[test]
    fn account_names_are_saved_without_touching_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.toml");
        let entry = |id: &str, name: Option<&str>, hidden: bool| AccountEntry {
            vendor: Vendor::Claude,
            id: id.into(),
            name: name.map(str::to_owned),
            hidden,
        };
        // no file yet
        save_account(&path, entry("id:a", Some(" 회사 "), false)).unwrap();
        save_account(&path, entry("id:b", None, true)).unwrap();
        let c = Config::from_text(path.clone(), Some(&std::fs::read_to_string(&path).unwrap())).unwrap();
        assert_eq!(
            c.overrides,
            [entry("id:a", Some("회사"), false), entry("id:b", None, true)]
        );
        // the user's own settings stay
        std::fs::write(
            &path,
            format!("[agy]\nenabled = false\n\n{}", std::fs::read_to_string(&path).unwrap()),
        )
        .unwrap();
        save_account(&path, entry("id:a", Some("개인"), false)).unwrap();
        save_account(&path, entry("id:b", Some(""), false)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let c = Config::from_text(path.clone(), Some(&text)).unwrap();
        assert_eq!(
            c.overrides,
            [entry("id:a", Some("개인"), false)],
            "blank and shown: gone"
        );
        assert_eq!(c.of(Vendor::Agy).count(), 0, "{text}");
        // a file that does not load is not overwritten
        std::fs::write(&path, "[[claude]]\nbroken").unwrap();
        assert!(save_account(&path, entry("id:a", Some("x"), false)).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[[claude]]\nbroken");
    }

    #[test]
    fn opencode_needs_its_login_file() {
        let dir = tempfile::tempdir().unwrap();
        let auth = dir.path().join("auth.json");
        let text = format!("[opencode]\nauth = '{}'\n", auth.display());
        assert_eq!(
            cfg(&text).unwrap().of(Vendor::OpenCode).count(),
            0,
            "no file, no account"
        );
        std::fs::write(&auth, "{}").unwrap();
        let c = cfg(&text).unwrap();
        assert_eq!(c.of(Vendor::OpenCode).next().unwrap().id, OPENCODE_ID);
        assert_eq!(c.opencode_auth.as_deref(), Some(auth.as_path()));
        let off = cfg(&format!("[opencode]\nenabled = false\nauth = '{}'\n", auth.display())).unwrap();
        assert!(off.opencode_auth.is_none() && off.of(Vendor::OpenCode).count() == 0);
    }
}
