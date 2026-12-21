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
/// OpenCode 2.x keeps logins in `opencode.db` next to it instead: that one when there is no `auth.json`.
pub fn default_opencode_auth() -> PathBuf {
    let dir = env_dir("XDG_DATA_HOME")
        .unwrap_or_else(|| paths::home().join(".local").join("share"))
        .join("opencode");
    let json = dir.join("auth.json");
    let db = dir.join("opencode.db");
    if !json.is_file() && db.is_file() { db } else { json }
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

/// The file at `path` as a table (empty when there is no file).
fn read_table(path: &Path) -> Result<toml::Table, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    text.parse().map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes `table` to `path` if it still loads: to a temporary file, then moved into place.
fn write_table(path: &Path, table: &toml::Table) -> Result<(), String> {
    let out = toml::to_string(table).map_err(|e| e.to_string())?;
    Config::from_text(path.to_path_buf(), Some(&out))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, out).map_err(|e| e.to_string())?;
    crate::store::replace_file(&tmp, path).map_err(|e| e.to_string())
}

/// Adds a `[[claude]]` or `[[codex]]` folder called `name` to the file at `path`. The first one added keeps the folder
/// used until now (as `default`), so its account does not disappear. A folder or name that is there already is
/// refused; nothing is written unless the result loads.
pub fn add_folder(path: &Path, vendor: Vendor, name: &str, dir: &Path) -> Result<(), String> {
    let (key, default) = match vendor {
        Vendor::Claude => ("claude", default_claude_dir()),
        Vendor::Codex => ("codex", default_codex_dir()),
        _ => return Err("Claude·Codex 폴더만 추가할 수 있음".to_owned()),
    };
    let name = name.trim();
    if name.is_empty() {
        return Err("이름이 비었음".to_owned());
    }
    let mut table = read_table(path)?;
    let mut list = match table.remove(key) {
        Some(toml::Value::Array(a)) => a,
        Some(_) => return Err(format!("{}: [[{key}]] 모양이 아님", path.display())),
        None => Vec::new(),
    };
    let entry = |name: &str, dir: &Path| {
        let mut t = toml::Table::new();
        t.insert("name".to_owned(), toml::Value::String(name.to_owned()));
        t.insert("dir".to_owned(), toml::Value::String(dir.display().to_string()));
        toml::Value::Table(t)
    };
    if list.is_empty() {
        list.push(entry("default", &default));
    }
    list.push(entry(name, dir));
    table.insert(key.to_owned(), toml::Value::Array(list));
    write_table(path, &table).map_err(|e| {
        if e.contains("appears twice") {
            "같은 이름이나 폴더가 이미 있음".to_owned()
        } else {
            e
        }
    })
}

/// What starts a tool on the login in `dir`, for the user to paste into a terminal (cmd or PowerShell): Claude Code
/// (then `/login` in it) or `codex login`. Never run here.
pub fn login_command(vendor: Vendor, dir: &Path) -> Option<String> {
    let raw = dir.display().to_string();
    // characters one of the two shells would expand (cmd `%`, PowerShell `$` and `` ` ``) or that end the quote: no
    // command is safe to give
    if raw.contains(['%', '$', '`', '"']) {
        return None;
    }
    // cmd's own operators, made plain with `^` (PowerShell passes `^` through inside double quotes)
    let mut d = String::with_capacity(raw.len());
    for c in raw.chars() {
        if matches!(c, '&' | '|' | '<' | '>' | '(' | ')' | '^') {
            d.push('^');
        }
        d.push(c);
    }
    match vendor {
        Vendor::Claude => Some(format!("cmd /c \"set CLAUDE_CONFIG_DIR={d}&& claude\"")),
        Vendor::Codex => Some(format!("cmd /c \"set CODEX_HOME={d}&& codex login\"")),
        Vendor::Agy | Vendor::OpenCode => None,
    }
}

/// A folder for a narrow line: `~` for the home folder, the end kept when it is long.
pub fn short_path(dir: &Path) -> String {
    let home = paths::home();
    let s = match dir.strip_prefix(&home) {
        Ok(rest) if !rest.as_os_str().is_empty() => format!("~\\{}", rest.display()),
        Ok(_) => "~".to_owned(),
        Err(_) => dir.display().to_string(),
    };
    let n = s.chars().count();
    if n > 30 {
        format!("…{}", s.chars().skip(n - 29).collect::<String>())
    } else {
        s
    }
}

/// Saves the user's name and hidden flag for one account as an `[[account]]` in the file at `path`, keeping its other
/// settings (comments are not kept). A blank name that is not hidden removes the entry. Written to a temporary file
/// and moved into place, and only if the result still loads.
pub fn save_account(path: &Path, entry: AccountEntry) -> Result<(), String> {
    let mut table = read_table(path)?;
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
    write_table(path, &table)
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

    #[test]
    fn adding_a_folder_keeps_the_one_in_use_and_refuses_twice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.toml");
        std::fs::write(
            &path,
            "[[account]]\nvendor = \"claude\"\nid = \"id:a\"\nname = \"개인\"\n",
        )
        .unwrap();
        add_folder(&path, Vendor::Claude, "회사", Path::new("D:/claude-work")).unwrap();
        let cfg = Config::from_text(path.clone(), Some(&std::fs::read_to_string(&path).unwrap())).unwrap();
        let names: Vec<&str> = cfg.of(Vendor::Claude).map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["default", "회사"], "the folder in use stays");
        assert_eq!(cfg.overrides.len(), 1, "names given before are kept");
        assert!(
            add_folder(&path, Vendor::Claude, "또", Path::new("D:/claude-work/")).is_err(),
            "same folder"
        );
        assert!(
            add_folder(&path, Vendor::Claude, "회사", Path::new("E:/x")).is_err(),
            "same name"
        );
        assert!(add_folder(&path, Vendor::Agy, "x", Path::new("E:/x")).is_err());
        let cmd = login_command(Vendor::Claude, Path::new("D:\\claude work")).unwrap();
        assert_eq!(cmd, "cmd /c \"set CLAUDE_CONFIG_DIR=D:\\claude work&& claude\"");
        assert!(
            login_command(Vendor::Codex, Path::new("D:\\c"))
                .unwrap()
                .ends_with("codex login\"")
        );
        assert_eq!(
            login_command(Vendor::Claude, Path::new("D:\\R&D (2)")).unwrap(),
            "cmd /c \"set CLAUDE_CONFIG_DIR=D:\\R^&D ^(2^)&& claude\""
        );
        assert_eq!(login_command(Vendor::Claude, Path::new("D:\\100%")), None);
        assert_eq!(login_command(Vendor::Claude, Path::new("D:\\$work")), None);
        assert!(short_path(Path::new("D:\\a\\very\\long\\folder\\name\\that\\goes\\on")).starts_with('…'));
    }
}
