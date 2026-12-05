use std::ffi::OsString;
use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use airhand_link::host::{Pty, PtyControl, SpawnError};
use airhand_proto::terminal::TermSize;
use tracing::info;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

pub(super) struct Owned(pub HANDLE);

impl Owned {
    pub fn into_raw(self) -> HANDLE {
        let h = self.0;
        std::mem::forget(self);
        h
    }

    pub fn into_file(self) -> File {
        unsafe { File::from_raw_handle(self.into_raw().0 as RawHandle) }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

unsafe impl Send for Owned {}
unsafe impl Sync for Owned {}

pub(super) fn pipe() -> windows::core::Result<(Owned, Owned)> {
    let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
    unsafe { CreatePipe(&mut r, &mut w, None, 0)? };
    Ok((Owned(r), Owned(w)))
}

pub(super) struct AttrList(Vec<usize>);

impl AttrList {
    pub fn new(count: u32) -> windows::core::Result<Self> {
        let mut size = 0usize;
        let _ = unsafe { InitializeProcThreadAttributeList(None, count, None, &mut size) };
        let mut list = Self(vec![0usize; size.div_ceil(size_of::<usize>()).max(1)]);
        unsafe { InitializeProcThreadAttributeList(Some(list.ptr()), count, None, &mut size)? };
        Ok(list)
    }

    pub fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.0.as_mut_ptr().cast())
    }

    pub fn set(
        &mut self,
        attribute: u32,
        value: *const core::ffi::c_void,
        size: usize,
    ) -> windows::core::Result<()> {
        unsafe {
            UpdateProcThreadAttribute(
                self.ptr(),
                0,
                attribute as usize,
                Some(value),
                size,
                None,
                None,
            )
        }
    }
}

impl Drop for AttrList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.ptr()) };
    }
}

pub(super) fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

fn coord(size: TermSize) -> COORD {
    let size = size.sanitized();
    COORD {
        X: size.cols as i16,
        Y: size.rows as i16,
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

pub(super) fn shell_command(configured: Option<&str>) -> String {
    if let Some(s) = configured {
        return s.trim().to_string();
    }
    let quoted = |p: &Path| format!("\"{}\" -NoLogo", p.display());
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let pwsh = find_in_path("pwsh.exe").or_else(|| {
        program_files
            .map(|p| p.join(r"PowerShell\7\pwsh.exe"))
            .filter(|p| p.is_file())
    });
    if let Some(p) = pwsh {
        return quoted(&p);
    }
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let powershell = PathBuf::from(windows).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if powershell.is_file() {
        return quoted(&powershell);
    }
    std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into())
}

fn env_block(extra: &[(&str, &str)]) -> Vec<u16> {
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(k, _)| !extra.iter().any(|(e, _)| k.eq_ignore_ascii_case(e)))
        .collect();
    vars.extend(extra.iter().map(|(k, v)| (k.into(), v.into())));
    vars.sort_by_key(|(k, _)| k.to_ascii_uppercase());
    let mut block = Vec::new();
    for (k, v) in vars {
        block.extend(k.encode_wide());
        block.push(b'=' as u16);
        block.extend(v.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

struct Control {
    hpc: Mutex<Option<HPCON>>,
    process: Owned,
}

unsafe impl Send for Control {}
unsafe impl Sync for Control {}

impl Control {
    fn close(&self) {
        let hpc = self.hpc.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = hpc {
            unsafe { ClosePseudoConsole(h) };
        }
    }
}

impl PtyControl for Control {
    fn resize(&self, size: TermSize) -> std::io::Result<()> {
        let hpc = self.hpc.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = *hpc {
            unsafe { ResizePseudoConsole(h, coord(size)) }.map_err(std::io::Error::other)?;
        }
        Ok(())
    }

    fn wait(&self) -> Option<i32> {
        unsafe { WaitForSingleObject(self.process.0, INFINITE) };
        let mut code = 0u32;
        let ok = unsafe { GetExitCodeProcess(self.process.0, &mut code) }.is_ok();
        self.close();
        ok.then_some(code as i32)
    }

    fn kill(&self) {
        unsafe {
            let _ = TerminateProcess(self.process.0, 1);
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn spawn(size: TermSize, configured: Option<&str>) -> Result<Pty, SpawnError> {
    let command = shell_command(configured);
    spawn_command(size, &command).map_err(|e| SpawnError::failed(format!("{command}: {e}")))
}

fn spawn_command(size: TermSize, command: &str) -> windows::core::Result<Pty> {
    let (input, to_input) = pipe()?;
    let (from_output, output) = pipe()?;
    let hpc = unsafe { CreatePseudoConsole(coord(size), input.0, output.0, 0)? };
    drop((input, output));
    let control = |process| Control {
        hpc: Mutex::new(Some(hpc)),
        process,
    };
    let mut attrs = match AttrList::new(1) {
        Ok(a) => a,
        Err(e) => {
            drop(control(Owned(HANDLE::default())));
            return Err(e);
        }
    };
    if let Err(e) = attrs.set(
        PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
        hpc.0 as *const core::ffi::c_void,
        size_of::<HPCON>(),
    ) {
        drop(control(Owned(HANDLE::default())));
        return Err(e);
    }
    let si = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: INVALID_HANDLE_VALUE,
            hStdOutput: INVALID_HANDLE_VALUE,
            hStdError: INVALID_HANDLE_VALUE,
            ..Default::default()
        },
        lpAttributeList: attrs.ptr(),
    };
    let env = env_block(&[("COLORTERM", "truecolor"), ("TERM_PROGRAM", "Airhand Plus")]);
    let home = std::env::var_os("USERPROFILE").map(wide);
    let mut cmdline = wide(command);
    let mut pi = PROCESS_INFORMATION::default();
    let created = unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            false,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            Some(env.as_ptr().cast()),
            home.as_ref().map_or(PCWSTR::null(), |h| PCWSTR(h.as_ptr())),
            &si.StartupInfo,
            &mut pi,
        )
    };
    drop(attrs);
    if let Err(e) = created {
        drop(control(Owned(HANDLE::default())));
        return Err(e);
    }
    drop(Owned(pi.hThread));
    info!(pid = pi.dwProcessId, %command, "started a shell in a pseudo console");
    let control = Arc::new(control(Owned(pi.hProcess)));
    Ok(Pty {
        reader: Box::new(from_output.into_file()),
        writer: Box::new(to_input.into_file()),
        control,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn runs_a_shell() {
        let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
        let pty = spawn(
            TermSize { cols: 80, rows: 25 },
            Some(&format!("\"{comspec}\" /Q")),
        )
        .unwrap();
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
            .write_all(b"echo airhand-%COLORTERM%\r\nexit 7\r\n")
            .unwrap();
        assert_eq!(control.wait(), Some(7));
        let text = out.join().unwrap();
        assert!(text.contains("airhand-truecolor"), "{text}");
        control.kill();
    }
}
