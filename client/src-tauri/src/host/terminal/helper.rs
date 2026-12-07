use std::fs::File;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_link::host::{Pty, PtyControl, SpawnError};
use airhand_proto::terminal::{TermError, TermSize};
use tracing::{info, warn};
use windows::Win32::Foundation::{
    ERROR_NO_TOKEN, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSQueryUserToken};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcessId, GetExitCodeProcess, INFINITE,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Shell::GetUserProfileDirectoryW;
use windows::core::{PCWSTR, PWSTR};

use super::conpty::{AttrList, Owned, pipe, wide};

const DATA: u8 = 1;
const RESIZE: u8 = 2;
const CLOSE: u8 = 3;
const MAX_MESSAGE: usize = 1 << 20;
const MAX_WRITE_CHUNK: usize = 64 * 1024;
const KILL_WAIT: Duration = Duration::from_secs(3);

fn message(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(5 + payload.len());
    m.push(kind);
    m.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    m.extend_from_slice(payload);
    m
}

type Input = Arc<Mutex<File>>;

fn send(input: &Input, kind: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut f = input.lock().unwrap_or_else(|e| e.into_inner());
    f.write_all(&message(kind, payload))?;
    f.flush()
}

struct HelperWriter(Input);

impl Write for HelperWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        for chunk in buf.chunks(MAX_WRITE_CHUNK) {
            send(&self.0, DATA, chunk)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct HelperControl {
    input: Input,
    process: Arc<Owned>,
}

impl PtyControl for HelperControl {
    fn resize(&self, size: TermSize) -> std::io::Result<()> {
        let size = size.sanitized();
        let mut p = size.cols.to_le_bytes().to_vec();
        p.extend_from_slice(&size.rows.to_le_bytes());
        send(&self.input, RESIZE, &p)
    }

    fn wait(&self) -> Option<i32> {
        unsafe { WaitForSingleObject(self.process.0, INFINITE) };
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.process.0, &mut code) }
            .is_ok()
            .then_some(code as i32)
    }

    fn kill(&self) {
        let input = self.input.clone();
        let process = self.process.clone();
        let _ = std::thread::Builder::new()
            .name("terminal-kill".into())
            .spawn(move || {
                let _ = send(&input, CLOSE, &[]);
                let waited =
                    unsafe { WaitForSingleObject(process.0, KILL_WAIT.as_millis() as u32) };
                if waited != WAIT_OBJECT_0 {
                    warn!("the terminal helper didn't exit, terminating it");
                    unsafe {
                        let _ = TerminateProcess(process.0, 1);
                    }
                }
            });
    }
}

fn inherit(h: &Owned, on: bool) -> windows::core::Result<()> {
    let flags = if on {
        HANDLE_FLAG_INHERIT
    } else {
        Default::default()
    };
    unsafe { SetHandleInformation(h.0, HANDLE_FLAG_INHERIT.0, flags) }
}

struct EnvBlock(*mut core::ffi::c_void);

impl Drop for EnvBlock {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DestroyEnvironmentBlock(self.0);
            }
        }
    }
}

pub fn spawn_as_user(size: TermSize, configured: Option<&str>) -> Result<Pty, SpawnError> {
    let mut session = 0u32;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }
        .map_err(|e| SpawnError::failed(format!("ProcessIdToSessionId: {e}")))?;
    let mut token = HANDLE::default();
    if let Err(e) = unsafe { WTSQueryUserToken(session, &mut token) } {
        if e.code() == ERROR_NO_TOKEN.to_hresult() {
            return Err(SpawnError::new(TermError::NoUser));
        }
        return Err(SpawnError {
            error: TermError::NoUser,
            detail: Some(format!("WTSQueryUserToken: {e}")),
        });
    }
    let token = Owned(token);
    launch(&token, size, configured).map_err(|e| SpawnError::failed(format!("{e:#}")))
}

fn launch(token: &Owned, size: TermSize, configured: Option<&str>) -> anyhow::Result<Pty> {
    use anyhow::Context;
    let (child_in, to_child) = pipe().context("CreatePipe")?;
    let (from_child, child_out) = pipe().context("CreatePipe")?;
    inherit(&child_in, true).context("SetHandleInformation")?;
    inherit(&child_out, true).context("SetHandleInformation")?;

    let mut env = EnvBlock(std::ptr::null_mut());
    unsafe { CreateEnvironmentBlock(&mut env.0, Some(token.0), false) }
        .context("CreateEnvironmentBlock")?;
    let mut profile = vec![0u16; 1024];
    let mut len = profile.len() as u32;
    let home =
        unsafe { GetUserProfileDirectoryW(token.0, Some(PWSTR(profile.as_mut_ptr())), &mut len) }
            .is_ok()
            .then_some(profile);

    let handles = [child_in.0, child_out.0];
    let mut attrs = AttrList::new(1).context("InitializeProcThreadAttributeList")?;
    attrs
        .set(
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            handles.as_ptr().cast(),
            size_of_val(&handles),
        )
        .context("UpdateProcThreadAttribute")?;
    let mut desktop = wide("winsta0\\default");
    let si = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: child_in.0,
            hStdOutput: child_out.0,
            ..Default::default()
        },
        lpAttributeList: attrs.ptr(),
    };
    let exe = std::env::current_exe().context("current_exe")?;
    let size = size.sanitized();
    let mut cmdline = format!(
        "\"{}\" --terminal {} {}",
        exe.display(),
        size.cols,
        size.rows
    );
    if let Some(shell) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        anyhow::ensure!(
            !shell.contains(['\0', '\r', '\n']),
            "configured shell contains invalid control characters"
        );
        cmdline.push_str(" -- ");
        cmdline.push_str(shell);
    }
    let mut cmdline = wide(&cmdline);
    let exe = wide(&exe);
    let mut pi = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessAsUserW(
            Some(token.0),
            PCWSTR(exe.as_ptr()),
            Some(PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            Some(env.0),
            home.as_ref().map_or(PCWSTR::null(), |h| PCWSTR(h.as_ptr())),
            &si.StartupInfo,
            &mut pi,
        )
    }
    .context("CreateProcessAsUser")?;
    drop(attrs);
    drop((child_in, child_out));
    drop(Owned(pi.hThread));
    info!(
        pid = pi.dwProcessId,
        "started a terminal helper as the signed-in user"
    );
    let input: Input = Arc::new(Mutex::new(to_child.into_file()));
    Ok(Pty {
        reader: Box::new(from_child.into_file()),
        writer: Box::new(HelperWriter(input.clone())),
        control: Arc::new(HelperControl {
            input,
            process: Arc::new(Owned(pi.hProcess)),
        }),
    })
}

pub fn helper_main(args: &[String]) -> i32 {
    let num = |i: usize| args.get(i).and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    let size = TermSize {
        cols: num(0),
        rows: num(1),
    }
    .sanitized();
    let raw = std::env::args_os().collect::<Vec<_>>();
    let configured = raw
        .iter()
        .position(|a| a == "--")
        .map(|_| shell_from_command_line())
        .filter(|s| !s.is_empty());
    let pty = match super::conpty::spawn(size, configured.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            let mut out = std::io::stdout();
            let _ = writeln!(out, "\r\nAirhand Plus: {}\r", e.detail.unwrap_or_default());
            let _ = out.flush();
            return 1;
        }
    };
    let Pty {
        mut reader,
        mut writer,
        control,
    } = pty;
    let copier = std::thread::spawn(move || {
        let mut out = std::io::stdout();
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out.write_all(&buf[..n]).and_then(|()| out.flush()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let input_control = control.clone();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut head = [0u8; 5];
        let mut body = Vec::new();
        loop {
            if stdin.read_exact(&mut head).is_err() {
                break;
            }
            let len = u32::from_le_bytes(head[1..5].try_into().unwrap()) as usize;
            if len > MAX_MESSAGE {
                break;
            }
            body.resize(len, 0);
            if stdin.read_exact(&mut body).is_err() {
                break;
            }
            match head[0] {
                DATA => {
                    if writer
                        .write_all(&body)
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
                RESIZE if body.len() == 4 => {
                    let cols = u16::from_le_bytes([body[0], body[1]]);
                    let rows = u16::from_le_bytes([body[2], body[3]]);
                    let _ = input_control.resize(TermSize { cols, rows });
                }
                CLOSE => break,
                _ => {}
            }
        }
        input_control.kill();
    });
    let code = control.wait();
    let _ = copier.join();
    code.unwrap_or(1)
}

fn extract_shell_after_double_dash(cmdline: &str) -> String {
    let bytes = cmdline.as_bytes();
    let mut i = 0;
    let n = bytes.len();
    while i < n {
        while i < n && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= n {
            break;
        }
        let tok_start = i;
        let mut has_quote = false;
        let mut in_quotes = false;
        let mut backslashes = 0usize;
        while i < n {
            let b = bytes[i];
            if !in_quotes && matches!(b, b' ' | b'\t') {
                break;
            }
            if b == b'\\' {
                backslashes += 1;
                i += 1;
                continue;
            }
            if b == b'"' {
                has_quote = true;
                if backslashes.is_multiple_of(2) {
                    in_quotes = !in_quotes;
                }
                backslashes = 0;
                i += 1;
                continue;
            }
            backslashes = 0;
            i += 1;
        }
        if !has_quote && &cmdline[tok_start..i] == "--" {
            return cmdline[i..].trim().to_string();
        }
    }
    String::new()
}

fn shell_from_command_line() -> String {
    let raw = unsafe { windows::Win32::System::Environment::GetCommandLineW() };
    let line = unsafe { raw.to_string() }.unwrap_or_default();
    extract_shell_after_double_dash(&line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_framed() {
        assert_eq!(message(DATA, b"ab"), [1, 2, 0, 0, 0, b'a', b'b']);
        assert_eq!(message(CLOSE, &[]), [3, 0, 0, 0, 0]);
    }

    #[test]
    fn extract_shell_after_double_dash_respects_quotes() {
        assert_eq!(
            extract_shell_after_double_dash(
                r#""C:\Program Files\Airhand -- Dev\airhand.exe" --terminal 80 25 -- "C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo -- extra"#
            ),
            r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo -- extra"#
        );
        assert_eq!(
            extract_shell_after_double_dash(
                r#""C:\foo\" -- bar\airhand.exe" --terminal 80 25 -- cmd.exe"#
            ),
            "cmd.exe"
        );
        assert_eq!(
            extract_shell_after_double_dash(
                r#""C:\foo\\" -- "pwsh.exe""#
            ),
            r#""pwsh.exe""#
        );
        assert_eq!(
            extract_shell_after_double_dash(r#""C:\airhand.exe" --terminal 80 25"#),
            ""
        );
        assert_eq!(
            extract_shell_after_double_dash(r#""C:\airhand.exe" --terminal 80 25 --"#),
            ""
        );
    }
}
