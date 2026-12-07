//! Child processes: never a console window, always a time limit.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
}

/// `CREATE_NO_WINDOW` — no console flashes on the user's screen.
pub fn hide(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Runs `cmd` hidden, feeds `stdin`, and kills it after `timeout`.
pub fn run_hidden(cmd: &mut Command, stdin: Option<&[u8]>, timeout: Duration) -> Result<Output, String> {
    hide(cmd)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    if let (Some(input), Some(mut w)) = (stdin, child.stdin.take()) {
        let data = input.to_vec();
        std::thread::spawn(move || {
            let _ = w.write_all(&data);
        });
    }
    let mut out = child.stdout.take().ok_or("no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut out).take(8 << 20).read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("no answer within {} s", timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    let stdout = reader.join().unwrap_or_default();
    Ok(Output {
        code: status.code(),
        stdout,
    })
}

/// A shell like the one Claude Code runs status line commands in: Git Bash if present, else `cmd`.
pub fn shell(command: &str) -> Command {
    let bash = std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH")
        .map(PathBuf::from)
        .into_iter()
        .chain([PathBuf::from(r"C:\Program Files\Git\bin\bash.exe")])
        .find(|p| p.is_file());
    match bash {
        Some(b) => {
            let mut c = Command::new(b);
            c.args(["-c", command]);
            c
        }
        None => {
            let mut c = Command::new("cmd");
            c.args(["/C", command]);
            c
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_out_and_reads_output() {
        let mut ok = shell("echo hi");
        let out = run_hidden(&mut ok, None, Duration::from_secs(20)).unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");
        let mut slow = shell("sleep 5 || ping -n 6 127.0.0.1 >nul");
        assert!(run_hidden(&mut slow, None, Duration::from_millis(300)).is_err());
    }
}
