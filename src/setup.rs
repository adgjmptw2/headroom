//! `setup claude`: point one Claude account's `statusLine` at `headroom statusline`.
//! Shows the change first; `--apply` writes it (first backup kept as `settings.json.headroom-backup`), `--undo`
//! puts back what was there. A status line the user already had keeps running: `statusline` runs it and prints
//! its output above ours.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::paths;
use crate::store::Store;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Show,
    Apply,
    Undo,
}

#[derive(Debug)]
pub struct Outcome {
    pub settings: PathBuf,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub changed: bool,
    pub message: String,
}

/// Forward slashes work in both Git Bash and cmd.
pub fn command_for(exe: &Path) -> String {
    format!("\"{}\" statusline", exe.to_string_lossy().replace('\\', "/"))
}

pub fn is_ours(v: &Value) -> bool {
    v.get("command").and_then(Value::as_str).is_some_and(|c| {
        let c = c.trim();
        c.ends_with(" statusline") && c.to_ascii_lowercase().contains("headroom")
    })
}

/// A Claude folder's status line: none, Headroom's, or another program's (which Headroom would keep running).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Statusline {
    Off,
    Ours,
    Other,
}

/// What `dir`'s settings say now (a file that cannot be read counts as none).
pub fn statusline_of(dir: &Path) -> Statusline {
    match read_settings(&dir.join("settings.json"))
        .ok()
        .and_then(|m| m.get("statusLine").cloned())
    {
        None => Statusline::Off,
        Some(v) if is_ours(&v) => Statusline::Ours,
        Some(_) => Statusline::Other,
    }
}

pub fn claude(dir: &Path, exe: &Path, action: Action, store: &Store) -> Result<Outcome, String> {
    let settings = dir.join("settings.json");
    let id = paths::folder_id(dir);
    let new = json!({ "type": "command", "command": command_for(exe) });
    if action == Action::Show {
        // A preview touches nothing, not even the store.
        let before = read_settings(&settings)?.get("statusLine").cloned();
        let (after, message) = if before.as_ref().is_some_and(is_ours) {
            (before.clone(), "이미 켜져 있습니다.")
        } else {
            (Some(new), "바꿀 내용입니다. 적용하려면 --apply 를 붙이세요.")
        };
        return Ok(Outcome {
            settings,
            before,
            after,
            changed: false,
            message: message.to_owned(),
        });
    }
    // Held from reading settings.json to the last write, so two runs cannot interleave.
    let mut l = store.lock().map_err(|e| e.to_string())?;
    let mut root = read_settings(&settings)?;
    let before = root.get("statusLine").cloned();
    let outcome = |after: Option<Value>, changed: bool, message: &str| Outcome {
        settings: settings.clone(),
        before: before.clone(),
        after,
        changed,
        message: message.to_owned(),
    };
    match action {
        Action::Show => unreachable!("handled above"),
        Action::Apply => {
            if before.as_ref().is_some_and(is_ours) {
                return Ok(outcome(before.clone(), false, "이미 켜져 있습니다."));
            }
            l.state
                .claude_previous_statusline
                .insert(id.clone(), before.clone().unwrap_or(Value::Null));
            l.state.claude_installed_statusline.insert(id, new.clone());
            l.save_state().map_err(|e| e.to_string())?;
            backup(&settings)?;
            root.insert("statusLine".to_owned(), new.clone());
            write_settings(&settings, &root)?;
            Ok(outcome(
                Some(new),
                true,
                "켰습니다. Claude Code가 다음에 답할 때부터 기록됩니다. 되돌리기: headroom setup claude --undo",
            ))
        }
        Action::Undo => {
            let Some(current) = &before else {
                return Err("상태줄 설정이 없어 되돌릴 것이 없습니다.".to_owned());
            };
            match l.state.claude_installed_statusline.get(&id) {
                Some(installed) if installed == current => {}
                Some(_) => return Err("상태줄이 headroom이 넣은 그대로가 아니라서 건드리지 않습니다.".to_owned()),
                None => {
                    return Err(format!(
                        "headroom이 이 폴더에 상태줄을 넣은 기록이 없습니다. 원래 파일은 {} 에 있습니다.",
                        settings.with_file_name("settings.json.headroom-backup").display()
                    ));
                }
            }
            let after = match l.state.claude_previous_statusline.get(&id) {
                Some(prev) if !prev.is_null() => {
                    root.insert("statusLine".to_owned(), prev.clone());
                    Some(prev.clone())
                }
                _ => {
                    root.shift_remove("statusLine");
                    None
                }
            };
            write_settings(&settings, &root)?;
            l.state.claude_previous_statusline.remove(&id);
            l.state.claude_installed_statusline.remove(&id);
            l.save_state().map_err(|e| e.to_string())?;
            Ok(outcome(after, true, "되돌렸습니다."))
        }
    }
}

fn read_settings(path: &Path) -> Result<Map<String, Value>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(format!("{}: JSON 객체가 아닙니다", path.display())),
        Err(e) => Err(format!("{}: 읽을 수 없어 고치지 않습니다 ({e})", path.display())),
    }
}

/// Keeps the first backup only — that is the user's original file.
fn backup(path: &Path) -> Result<(), String> {
    let bak = path.with_file_name("settings.json.headroom-backup");
    if path.is_file() && !bak.exists() {
        fs::copy(path, &bak).map_err(|e| format!("{}: {e}", bak.display()))?;
    }
    Ok(())
}

fn write_settings(path: &Path, root: &Map<String, Value>) -> Result<(), String> {
    let mut text = serde_json::to_string_pretty(root).map_err(|e| e.to_string())?;
    text.push('\n');
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    fs::write(&tmp, text).map_err(|e| e.to_string())?;
    crate::store::replace_file(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"D:\headroom\target\release\headroom.exe";

    fn setup() -> (tempfile::TempDir, PathBuf, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let claude = tmp.path().join(".claude");
        fs::create_dir_all(&claude).unwrap();
        let store = Store::new(tmp.path().join("data"));
        (tmp, claude, store)
    }

    #[test]
    fn apply_and_undo_keep_other_keys_and_order() {
        let (_tmp, dir, store) = setup();
        let original = "{\n  \"env\": {\"A\": \"1\"},\n  \"model\": \"opus\",\n  \"theme\": \"dark\"\n}\n";
        fs::write(dir.join("settings.json"), original).unwrap();
        let shown = claude(&dir, Path::new(EXE), Action::Show, &store).unwrap();
        assert!(!shown.changed);
        assert_eq!(
            fs::read_to_string(dir.join("settings.json")).unwrap(),
            original,
            "show writes nothing"
        );

        let applied = claude(&dir, Path::new(EXE), Action::Apply, &store).unwrap();
        assert!(applied.changed);
        let now: Value = serde_json::from_str(&fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
        let keys: Vec<_> = now.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["env", "model", "theme", "statusLine"]);
        assert_eq!(
            now["statusLine"]["command"],
            "\"D:/headroom/target/release/headroom.exe\" statusline"
        );
        assert_eq!(
            fs::read_to_string(dir.join("settings.json.headroom-backup")).unwrap(),
            original
        );
        assert!(
            !claude(&dir, Path::new(EXE), Action::Apply, &store).unwrap().changed,
            "second apply is a no-op"
        );

        claude(&dir, Path::new(EXE), Action::Undo, &store).unwrap();
        let back: Value = serde_json::from_str(&fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
        assert_eq!(back, serde_json::from_str::<Value>(original).unwrap());
    }

    #[test]
    fn undo_restores_previous_status_line_and_refuses_foreign_ones() {
        let (_tmp, dir, store) = setup();
        let mine = json!({"statusLine": {"type": "command", "command": "~/bin/my-line.sh"}});
        fs::write(dir.join("settings.json"), mine.to_string()).unwrap();
        claude(&dir, Path::new(EXE), Action::Apply, &store).unwrap();
        {
            let l = store.lock().unwrap();
            assert_eq!(
                l.state.claude_previous_statusline.values().next().unwrap(),
                &mine["statusLine"]
            );
        }
        claude(&dir, Path::new(EXE), Action::Undo, &store).unwrap();
        let back: Value = serde_json::from_str(&fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
        assert_eq!(back, mine);
        assert!(
            claude(&dir, Path::new(EXE), Action::Undo, &store).is_err(),
            "not ours any more"
        );
    }

    #[test]
    fn undo_leaves_a_status_line_the_user_changed_after_apply() {
        let (_tmp, dir, store) = setup();
        claude(&dir, Path::new(EXE), Action::Apply, &store).unwrap();
        let theirs =
            json!({"statusLine": {"type": "command", "command": "python C:/tools/headroom-theme.py statusline"}});
        fs::write(dir.join("settings.json"), theirs.to_string()).unwrap();
        assert!(claude(&dir, Path::new(EXE), Action::Undo, &store).is_err());
        let now: Value = serde_json::from_str(&fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
        assert_eq!(now, theirs);
    }

    #[test]
    fn preview_does_not_touch_the_store() {
        let (tmp, dir, store) = setup();
        let data = tmp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("state.json"), "{").unwrap();
        claude(&dir, Path::new(EXE), Action::Show, &store).unwrap();
        assert_eq!(fs::read_to_string(data.join("state.json")).unwrap(), "{");
    }

    #[test]
    fn broken_settings_are_left_alone() {
        let (_tmp, dir, store) = setup();
        fs::write(dir.join("settings.json"), "{ broken").unwrap();
        assert!(claude(&dir, Path::new(EXE), Action::Apply, &store).is_err());
        assert_eq!(fs::read_to_string(dir.join("settings.json")).unwrap(), "{ broken");
    }
}
