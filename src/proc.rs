//! Child processes: never a console window, always a time limit.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    /// The process id it ran as.
    pub pid: u32,
}

/// `CREATE_NO_WINDOW` — no console flashes on the user's screen. Also makes our own stdin/stdout/stderr
/// non-inheritable: a child (or anything it starts in the background) keeps every handle it inherits open, so a
/// caller reading our output (Claude Code reading the status line) would otherwise wait until that child finished.
/// The child's own stdio is still passed to it explicitly.
pub fn hide(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation};
        use windows_sys::Win32::System::Console::{
            GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        };
        for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: plain Win32 calls on this process's own standard handles.
            unsafe {
                let h = GetStdHandle(which);
                if !h.is_null() && h != INVALID_HANDLE_VALUE {
                    SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Starts `cmd` hidden (see [`hide`]) and does not wait for it. It asks to leave the caller's job, so it is not
/// ended together with us; if that is refused it stays inside.
pub fn spawn_detached(cmd: &mut Command) -> std::io::Result<()> {
    hide(cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd.creation_flags(0x0800_0000 | 0x0100_0000); // CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB
        if cmd.spawn().is_ok() {
            return Ok(());
        }
        cmd.creation_flags(0x0800_0000);
        cmd.spawn().map(drop)
    }
    #[cfg(not(windows))]
    {
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd.spawn().map(drop)
    }
}

/// Exit code, what was printed, the errors.
pub type Both = (Option<i32>, Vec<u8>, Vec<u8>);

/// Runs `cmd` hidden and stops it and everything it started after `timeout`, keeping both what it printed and its
/// errors (each read on its own thread, so a full pipe never blocks the other). Exit code, output, errors.
pub fn run_hidden_both(cmd: &mut Command, timeout: Duration) -> Result<Both, String> {
    hide(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let job = job::Job::for_child(&child);
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = (&mut p).take(64 << 20).read_to_end(&mut buf);
            }
            let _ = tx.send(buf);
        });
        rx
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let deadline = Instant::now() + timeout;
    let stop = |child: &mut Child| {
        if let Some(j) = &job {
            j.terminate();
        }
        let _ = child.kill();
        let _ = child.wait();
        format!("no answer within {} s", timeout.as_secs())
    };
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if Instant::now() >= deadline {
            return Err(stop(&mut child));
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    let left = || deadline.saturating_duration_since(Instant::now());
    let stdout = out.recv_timeout(left()).map_err(|_| stop(&mut child))?;
    let stderr = err.recv_timeout(left()).map_err(|_| stop(&mut child))?;
    Ok((status.code(), stdout, stderr))
}

/// Runs `cmd` hidden, feeds `stdin`, and stops it and everything it started after `timeout`.
pub fn run_hidden(cmd: &mut Command, stdin: Option<&[u8]>, timeout: Duration) -> Result<Output, String> {
    hide(cmd)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    let job = job::Job::for_child(&child);
    if let (Some(input), Some(mut w)) = (stdin, child.stdin.take()) {
        let data = input.to_vec();
        std::thread::spawn(move || {
            let _ = w.write_all(&data);
        });
    }
    let mut out = child.stdout.take().ok_or("no stdout")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut out).take(8 << 20).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    // One deadline for both the exit and the end of output: a background process started by the command can keep
    // the pipe open long after the command itself exits.
    let deadline = Instant::now() + timeout;
    let stop = |child: &mut Child| {
        if let Some(j) = &job {
            j.terminate();
        }
        let _ = child.kill();
        let _ = child.wait();
        format!("no answer within {} s", timeout.as_secs())
    };
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if Instant::now() >= deadline {
            return Err(stop(&mut child));
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    let left = deadline.saturating_duration_since(Instant::now());
    let stdout = rx.recv_timeout(left).map_err(|_| stop(&mut child))?;
    Ok(Output {
        code: status.code(),
        stdout,
        pid,
    })
}

/// A Windows job holding the child, so a timeout also ends what it started. Processes it leaves behind after a
/// normal exit are not touched (closing the job does not kill them).
#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject};

    pub struct Job(HANDLE);

    impl Job {
        pub fn for_child(child: &Child) -> Option<Job> {
            // SAFETY: plain Win32 calls on a handle we own; the child handle stays valid while `child` lives.
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return None;
                }
                if AssignProcessToJobObject(h, child.as_raw_handle() as HANDLE) == 0 {
                    CloseHandle(h);
                    return None;
                }
                Some(Job(h))
            }
        }

        pub fn terminate(&self) {
            // SAFETY: `self.0` is a job handle owned by this value.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: closed once, here.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(not(windows))]
mod job {
    pub struct Job;

    impl Job {
        pub fn for_child(_: &std::process::Child) -> Option<Job> {
            None
        }

        pub fn terminate(&self) {}
    }
}

/// A shell like the one Claude Code runs status line commands in: Git Bash if there is one, else `cmd`.
pub fn shell(command: &str) -> Command {
    match git_bash() {
        Some(b) => {
            let mut c = Command::new(b);
            c.args(["-c", command]);
            c
        }
        None => cmd_shell(command),
    }
}

/// `CLAUDE_CODE_GIT_BASH_PATH`, the usual install folder, or next to `git.exe` on PATH. Never
/// `System32\bash.exe` (that one starts WSL).
fn git_bash() -> Option<PathBuf> {
    let from_env = std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH").map(PathBuf::from);
    let usual = PathBuf::from(r"C:\Program Files\Git\bin\bash.exe");
    // every git.exe on PATH, not just the first (the first can be a shim with no bash beside it)
    let near_git = std::env::var_os("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .filter(|d| d.join("git.exe").is_file())
                .filter_map(|d| Some(d.parent()?.join("bin").join("bash.exe")))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    from_env
        .into_iter()
        .chain([usual])
        .chain(near_git)
        .find(|p| p.is_file())
}

#[cfg(windows)]
fn cmd_shell(command: &str) -> Command {
    use std::os::windows::process::CommandExt;
    // `/S` strips exactly the outer quotes we add, so quotes inside the command reach cmd as written.
    let mut c = Command::new("cmd");
    c.raw_arg(format!("/D /S /C \"{command}\""));
    c
}

#[cfg(not(windows))]
fn cmd_shell(command: &str) -> Command {
    let mut c = Command::new("sh");
    c.args(["-c", command]);
    c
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

    #[test]
    fn background_child_holding_the_pipe_does_not_stretch_the_limit() {
        let mut cmd = shell("sleep 4 & echo hi");
        let start = Instant::now();
        let r = run_hidden(&mut cmd, None, Duration::from_millis(800));
        assert!(start.elapsed() < Duration::from_secs(3), "waited {:?}", start.elapsed());
        assert!(r.is_err());
    }

    #[cfg(windows)]
    #[test]
    fn cmd_keeps_inner_quotes() {
        let mut c = cmd_shell(r#""C:\Windows\System32\cmd.exe" /C echo quoted ok"#);
        let out = run_hidden(&mut c, None, Duration::from_secs(20)).unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "quoted ok");
    }
}
