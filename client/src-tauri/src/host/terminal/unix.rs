use std::ffi::{CStr, OsString};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use airhand_link::host::{Pty, PtyControl, SpawnError};
use airhand_proto::terminal::TermSize;
use tracing::info;

const KILL_WAIT: Duration = Duration::from_secs(2);
const POLL_MS: i32 = 250;

fn winsize(size: TermSize) -> libc::winsize {
    let size = size.sanitized();
    libc::winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

fn cloexec(fd: RawFd) -> std::io::Result<()> {
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn user_shell() -> (PathBuf, Option<PathBuf>) {
    let mut shell = None;
    let mut home = None;
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        let mut buf = vec![0 as libc::c_char; 16 * 1024];
        if libc::getpwuid_r(
            libc::getuid(),
            &mut pw,
            buf.as_mut_ptr(),
            buf.len(),
            &mut out,
        ) == 0
            && !out.is_null()
        {
            let s = |p: *const libc::c_char| {
                (!p.is_null())
                    .then(|| OsString::from_vec(CStr::from_ptr(p).to_bytes().to_vec()))
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
            };
            shell = s(pw.pw_shell);
            home = s(pw.pw_dir);
        }
    }
    let shell = shell
        .or_else(|| std::env::var_os("SHELL").map(PathBuf::from))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("/bin/sh"));
    (shell, home.or_else(dirs::home_dir))
}

struct Reader {
    fd: File,
    closed: Arc<AtomicBool>,
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.closed.load(Ordering::Relaxed) {
                return Ok(0);
            }
            let mut p = libc::pollfd {
                fd: self.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let n = unsafe { libc::poll(&mut p, 1, POLL_MS) };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            if n == 0 {
                continue;
            }
            return match self.fd.read(buf) {
                Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(0),
                r => r,
            };
        }
    }
}

#[derive(Default)]
struct ChildState {
    reaped: bool,
    exit_code: Option<i32>,
}

struct Control {
    master: OwnedFd,
    pid: libc::pid_t,
    state: Arc<Mutex<ChildState>>,
    closed: Arc<AtomicBool>,
}

fn signal(master: RawFd, pid: libc::pid_t, sig: libc::c_int) {
    unsafe {
        let fg = libc::tcgetpgrp(master);
        if fg > 0 && fg != pid {
            libc::kill(-fg, sig);
        }
        libc::kill(-pid, sig);
    }
}

impl PtyControl for Control {
    fn resize(&self, size: TermSize) -> std::io::Result<()> {
        let ws = winsize(size);
        if unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    fn wait(&self) -> Option<i32> {
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.reaped {
                return st.exit_code;
            }
        }

        let mut use_nohang_fallback = false;
        loop {
            let mut siginfo: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    self.pid as libc::id_t,
                    &mut siginfo,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            if r == 0 {
                break;
            }
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            if err.raw_os_error() == Some(libc::ENOSYS) {
                use_nohang_fallback = true;
            }
            break;
        }

        if use_nohang_fallback {
            loop {
                {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.reaped {
                        return st.exit_code;
                    }
                    let mut status = 0;
                    let r = unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) };
                    if r != 0 {
                        let code = (r == self.pid && libc::WIFEXITED(status))
                            .then(|| libc::WEXITSTATUS(status));
                        st.reaped = true;
                        st.exit_code = code;
                        return code;
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.reaped {
            return st.exit_code;
        }
        let mut status = 0;
        let r = loop {
            let r = unsafe { libc::waitpid(self.pid, &mut status, 0) };
            if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {
                continue;
            }
            break r;
        };
        let code = (r == self.pid && libc::WIFEXITED(status)).then(|| libc::WEXITSTATUS(status));
        st.reaped = true;
        st.exit_code = code;
        code
    }

    fn kill(&self) {
        self.closed.store(true, Ordering::SeqCst);
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.reaped {
                return;
            }
            signal(self.master.as_raw_fd(), self.pid, libc::SIGHUP);
        }
        let (pid, master, state) = (self.pid, self.master.try_clone().ok(), self.state.clone());
        let _ = std::thread::Builder::new()
            .name("terminal-kill".into())
            .spawn(move || {
                std::thread::sleep(KILL_WAIT);
                if let Some(m) = master {
                    let st = state.lock().unwrap_or_else(|e| e.into_inner());
                    if !st.reaped {
                        signal(m.as_raw_fd(), pid, libc::SIGKILL);
                    }
                }
            });
    }
}

pub fn spawn(size: TermSize, configured: Option<&str>) -> Result<Pty, SpawnError> {
    spawn_shell(size, configured).map_err(SpawnError::failed)
}

fn spawn_shell(size: TermSize, configured: Option<&str>) -> std::io::Result<Pty> {
    let (user_shell, home) = user_shell();
    let shell = configured
        .map(|s| PathBuf::from(s.trim()))
        .unwrap_or(user_shell);
    let (mut master, mut slave): (libc::c_int, libc::c_int) = (-1, -1);
    let mut ws = winsize(size);
    if unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut ws,
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    cloexec(master.as_raw_fd())?;
    cloexec(slave.as_raw_fd())?;

    let name = shell
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "sh".into());
    let mut cmd = Command::new(&shell);
    cmd.arg0(format!("-{name}"))
        .env("TERM", super::TERM)
        .env("COLORTERM", "truecolor")
        .env("TERM_PROGRAM", "Airhand Plus")
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    let has_locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()));
    if !has_locale {
        cmd.env(
            "LANG",
            if cfg!(target_os = "macos") {
                "en_US.UTF-8"
            } else {
                "C.UTF-8"
            },
        );
    }
    if let Some(home) = &home {
        cmd.current_dir(home);
        cmd.env("HOME", home);
    }
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    drop(cmd);
    let pid = child.id() as libc::pid_t;
    drop(child);
    info!(pid, shell = %shell.display(), "started a shell in a pseudo terminal");
    let closed = Arc::new(AtomicBool::new(false));
    let reader = Reader {
        fd: File::from(master.try_clone()?),
        closed: closed.clone(),
    };
    let writer = File::from(master.try_clone()?);
    Ok(Pty {
        reader: Box::new(reader),
        writer: Box::new(writer),
        control: Arc::new(Control {
            master,
            pid,
            state: Arc::new(Mutex::new(ChildState::default())),
            closed,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn runs_a_shell() {
        let pty = spawn(TermSize { cols: 80, rows: 25 }, Some("/bin/sh")).unwrap();
        let Pty {
            mut reader,
            mut writer,
            control,
        } = pty;
        let out = std::thread::spawn(move || {
            let mut all = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                all.extend_from_slice(&buf[..n]);
            }
            String::from_utf8_lossy(&all).into_owned()
        });
        control
            .resize(TermSize {
                cols: 100,
                rows: 30,
            })
            .unwrap();
        writer
            .write_all(b"echo airhand-$TERM-$(stty size | tr ' ' x)\nexit 7\n")
            .unwrap();
        assert_eq!(control.wait(), Some(7));
        let text = out.join().unwrap();
        assert!(text.contains("airhand-xterm-256color-30x100"), "{text}");
        control.kill();
    }

    #[test]
    fn kill_hangs_up() {
        let pty = spawn(TermSize::default(), Some("/bin/sh")).unwrap();
        let Pty {
            mut reader,
            writer: _w,
            control,
        } = pty;
        control.kill();
        assert_eq!(control.wait(), None);
        let mut buf = [0u8; 64];
        while reader.read(&mut buf).unwrap() != 0 {}
    }

    #[test]
    fn wait_is_idempotent_and_kill_after_wait_is_noop() {
        let pty = spawn(TermSize::default(), Some("/bin/sh")).unwrap();
        let Pty {
            reader: _r,
            mut writer,
            control,
        } = pty;
        writer.write_all(b"exit 9\n").unwrap();
        assert_eq!(control.wait(), Some(9));
        assert_eq!(control.wait(), Some(9));
        control.kill();
        assert_eq!(control.wait(), Some(9));
    }
}
