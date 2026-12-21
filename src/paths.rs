use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `HEADROOM_HOME` (tests, portable use), else `~/.headroom` when that folder exists, else `%LOCALAPPDATA%\headroom`.
///
/// `~/.headroom` is for PCs where programs see different `%LOCALAPPDATA%` folders (packaged apps get a private copy
/// of it): the status line, run by Claude Code inside such an app, and the tray would otherwise keep two stores.
/// It does not depend on an environment variable reaching every process.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("HEADROOM_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(d);
    }
    let shared = home().join(".headroom");
    if shared.is_dir() {
        return shared;
    }
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("AppData").join("Local"))
        .join("headroom")
}

/// `~` at the start means the home folder.
pub fn expand(s: &str) -> PathBuf {
    let s = s.trim();
    if s == "~" {
        return home();
    }
    match s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        Some(rest) => home().join(rest),
        None => PathBuf::from(s),
    }
}

/// Stable id for a config folder: absolute, backslashes, no trailing separator, lower case (Windows paths ignore
/// case). A relative `CLAUDE_CONFIG_DIR=.claude` in two folders is two accounts, so it is made absolute first.
pub fn folder_id(p: &Path) -> String {
    let abs = if p.is_relative() {
        std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
    } else {
        p.to_path_buf()
    };
    let s = abs.to_string_lossy().replace('/', "\\");
    s.trim_end_matches('\\').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_ids_match_across_spellings() {
        assert_eq!(folder_id(Path::new("C:/Users/Me/.claude/")), "c:\\users\\me\\.claude");
        assert_eq!(folder_id(Path::new("c:\\users\\ME\\.claude")), "c:\\users\\me\\.claude");
        let rel = folder_id(Path::new(".claude"));
        assert!(
            rel.len() > ".claude".len() && rel.ends_with("\\.claude"),
            "relative folders become absolute"
        );
    }

    #[test]
    fn tilde_expands_to_home() {
        assert_eq!(expand("~/.codex"), home().join(".codex"));
        assert_eq!(expand("D:/x"), PathBuf::from("D:/x"));
    }
}
