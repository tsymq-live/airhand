use std::fs::File;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_link::host::{Pty, PtyControl, SpawnError};
use airhand_proto::terminal::{TermError, TermSize};
use tracing::warn;
use windows::Win32::Foundation::{ERROR_NO_TOKEN, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, INFINITE, TerminateProcess, WaitForSingleObject,
};

use crate::host::user_process::{self, Owned};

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

pub fn spawn_as_user(size: TermSize, configured: Option<&str>) -> Result<Pty, SpawnError> {
    let token = user_process::user_token().map_err(|e| {
        if e.code() == ERROR_NO_TOKEN.to_hresult() {
            return SpawnError::new(TermError::NoUser);
        }
        SpawnError {
            error: TermError::NoUser,
            detail: Some(format!("WTSQueryUserToken: {e}")),
        }
    })?;
    let size = size.sanitized();
    let mut cmdline = format!("--terminal {} {}", size.cols, size.rows);
    if let Some(shell) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        if shell.contains(['\0', '\r', '\n']) {
            return Err(SpawnError::failed(
                "configured shell contains invalid control characters".into(),
            ));
        }
        cmdline.push_str(" -- ");
        cmdline.push_str(shell);
    }
    let child =
        user_process::launch(&token, &cmdline).map_err(|e| SpawnError::failed(format!("{e:#}")))?;
    let input: Input = Arc::new(Mutex::new(child.input));
    Ok(Pty {
        reader: Box::new(child.output),
        writer: Box::new(HelperWriter(input.clone())),
        control: Arc::new(HelperControl {
            input,
            process: Arc::new(child.process),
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

    /// 和单窗口采集共用助手启动逻辑。检查命令行、两个管道和助手退出码。
    #[test]
    #[ignore]
    fn terminal_helper_runs_a_shell() {
        let mut child = user_process::test_child("--terminal 80 25 -- cmd.exe /D /Q").unwrap();
        child
            .input
            .write_all(&message(DATA, b"echo airhand-%COLORTERM%\r\nexit 7\r\n"))
            .unwrap();
        let mut code = 0;
        unsafe {
            if WaitForSingleObject(child.process.0, 5000) != WAIT_OBJECT_0 {
                let _ = TerminateProcess(child.process.0, 1);
                panic!("terminal helper didn't exit");
            }
            GetExitCodeProcess(child.process.0, &mut code).unwrap();
        }
        assert_eq!(code, 7);
        let mut output = Vec::new();
        child.output.read_to_end(&mut output).unwrap();
        assert!(String::from_utf8_lossy(&output).contains("airhand-truecolor"));
    }
}
