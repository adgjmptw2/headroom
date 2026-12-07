//! Is a game running? Only process names are read (a ToolHelp snapshot) — no handle is ever opened to a game or its
//! anti-cheat. While one runs, background agy checks wait.

/// Lower-case executable names.
pub const GAMES: [&str; 4] = [
    "league of legends.exe",
    "valorant-win64-shipping.exe",
    "valorant.exe",
    "eternalreturn.exe",
];

pub fn is_game(exe: &str) -> bool {
    GAMES.contains(&exe.to_ascii_lowercase().as_str())
}

#[cfg(windows)]
pub fn game_running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    // SAFETY: a process snapshot we own and close; the entry struct is sized before use.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            if is_game(&String::from_utf16_lossy(&e.szExeFile[..len])) {
                found = true;
                break;
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
        found
    }
}

#[cfg(not(windows))]
pub fn game_running() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_game("EternalReturn.exe"));
        assert!(is_game("League of Legends.exe"));
        assert!(!is_game("LeagueClient.exe"));
        // runs on the real process list without opening any process
        let _ = game_running();
    }
}
