//! Starting the tray when the user logs in to Windows: one value in the user's own Run key
//! (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, no admin rights), nothing else.

use std::path::{Path, PathBuf};

/// The value's name in the Run key.
pub const NAME: &str = "Headroom";

/// The tray program next to `exe` (the running `headroom.exe` or `headroom-tray.exe`).
pub fn tray_exe(exe: &Path) -> PathBuf {
    exe.with_file_name("headroom-tray.exe")
}

/// What Windows runs at log-in: the path, quoted (it may hold spaces).
pub fn command_for(tray: &Path) -> String {
    format!("\"{}\"", tray.display())
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };

    const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    /// Where Task Manager's Startup tab keeps its own on/off per entry (first byte odd = turned off there).
    const APPROVED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";

    /// Turned off in Task Manager's Startup tab (the Run value stays, but Windows skips it).
    pub fn disabled_in_task_manager() -> bool {
        let (key, name) = (wide(APPROVED), wide(super::NAME));
        let mut buf = [0u8; 16];
        let mut len = buf.len() as u32;
        // SAFETY: reads one binary value into `buf`, whose size is passed.
        let ok = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_BINARY,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            ) == 0
        };
        ok && len > 0 && buf[0] % 2 == 1
    }

    /// Forgets Task Manager's on/off for our entry (turning it on here means on); not there is fine.
    pub fn clear_task_manager() -> Result<(), String> {
        let (key, name) = (wide(APPROVED), wide(super::NAME));
        // SAFETY: deletes one value of the user's own key.
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) } {
            0 | 2 => Ok(()),
            e => Err(format!("작업 관리자의 시작 프로그램 설정을 지우지 못함 (오류 {e})")),
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// The command stored under our name, if any.
    pub fn read() -> Option<String> {
        let (key, name) = (wide(RUN), wide(super::NAME));
        let mut buf = vec![0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: reads one string value into `buf`, whose size in bytes is passed.
        let ok = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            ) == 0
        };
        if !ok {
            return None;
        }
        let n = (len as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        Some(s.trim_end_matches('\0').to_owned())
    }

    pub fn write(command: Option<&str>) -> Result<(), String> {
        let (key, name) = (wide(RUN), wide(super::NAME));
        // SAFETY: writes or deletes one value of the user's own Run key.
        let r = unsafe {
            match command {
                Some(c) => {
                    let data = wide(c);
                    RegSetKeyValueW(
                        HKEY_CURRENT_USER,
                        key.as_ptr(),
                        name.as_ptr(),
                        REG_SZ,
                        data.as_ptr().cast(),
                        (data.len() * 2) as u32,
                    )
                }
                None => match RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) {
                    2 => 0, // ERROR_FILE_NOT_FOUND: already off
                    e => e,
                },
            }
        };
        if r == 0 {
            Ok(())
        } else {
            Err(format!("자동 시작 설정을 바꾸지 못함 (오류 {r})"))
        }
    }
}

/// Whether the tray starts at log-in (our value is there).
pub fn is_on() -> bool {
    #[cfg(windows)]
    {
        imp::read().is_some_and(|c| c.to_lowercase().contains("headroom-tray")) && !imp::disabled_in_task_manager()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Turns starting at log-in on (running `tray`) or off.
pub fn set(on: bool, tray: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        if on && !tray.is_file() {
            return Err(format!("{} 이 없음", tray.display()));
        }
        imp::write(on.then(|| command_for(tray)).as_deref())?;
        if on {
            imp::clear_task_manager()?;
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (on, tray);
        Err("Windows에서만 됩니다".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_the_tray_next_to_the_program_quoted() {
        let t = tray_exe(Path::new("D:\\rust\\cargo\\bin\\headroom.exe"));
        assert_eq!(t, Path::new("D:\\rust\\cargo\\bin\\headroom-tray.exe"));
        assert_eq!(
            command_for(Path::new("C:\\Program Files\\h\\headroom-tray.exe")),
            "\"C:\\Program Files\\h\\headroom-tray.exe\""
        );
    }
}
