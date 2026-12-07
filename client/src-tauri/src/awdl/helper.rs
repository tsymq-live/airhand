use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use base64::Engine;

pub const LABEL: &str = "app.airhandplus.awdl";
const TOOLS: &str = "/Library/PrivilegedHelperTools";
pub const PROGRAM: &str = "/Library/PrivilegedHelperTools/app.airhandplus.awdl";
pub const PLIST: &str = "/Library/LaunchDaemons/app.airhandplus.awdl.plist";
pub const SOCKET: &str = "/var/run/app.airhandplus.awdl.sock";
pub const VERSION: u32 = 1;
const GREETING: &str = "airhand-plus-awdl ";

pub static BINARY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/airhand-plus-awdl"));

const ANSWER: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    No,
    Yes,
    Outdated,
}

fn safe_root_file(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    meta.file_type().is_file() && meta.uid() == 0 && (meta.mode() & 0o022) == 0
}

pub fn installed() -> Installed {
    if !safe_root_file(Path::new(PLIST)) {
        return Installed::No;
    }
    if std::fs::symlink_metadata(PROGRAM).is_err() {
        return Installed::No;
    }
    if !safe_root_file(Path::new(PROGRAM)) {
        return Installed::Outdated;
    }
    match std::fs::read(PROGRAM) {
        Ok(bytes) if bytes == BINARY => Installed::Yes,
        Ok(_) | Err(_) => Installed::Outdated,
    }
}

#[cfg(test)]
fn version_in(binary: &[u8]) -> Option<u32> {
    let at = binary
        .windows(GREETING.len())
        .position(|w| w == GREETING.as_bytes())?;
    let digits: String = binary[at + GREETING.len()..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .map(|&b| b as char)
        .collect();
    digits.parse().ok()
}

pub struct Lease {
    stream: UnixStream,
    pub error: Option<io::Error>,
}

impl Lease {
    pub fn alive(&self) -> bool {
        use std::os::fd::AsRawFd;
        let mut b = [0u8; 1];
        let n = unsafe {
            libc::recv(
                self.stream.as_raw_fd(),
                b.as_mut_ptr().cast(),
                1,
                libc::MSG_PEEK | libc::MSG_DONTWAIT,
            )
        };
        match n {
            0 => false,
            n if n > 0 => true,
            _ => matches!(
                io::Error::last_os_error().kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ),
        }
    }
}

pub fn hold(socket: &Path) -> io::Result<Lease> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(ANSWER))?;
    stream.set_write_timeout(Some(ANSWER))?;
    let hello = read_line(&mut stream)?;
    if hello
        .strip_prefix(GREETING)
        .and_then(|v| v.parse::<u32>().ok())
        .is_none()
    {
        return Err(io::Error::other(format!("unexpected greeting {hello:?}")));
    }
    stream.write_all(b"hold\n")?;
    let answer = read_line(&mut stream)?;
    let error = match answer.as_str() {
        "ok" => None,
        a => match a.strip_prefix("error ").and_then(|e| e.parse::<i32>().ok()) {
            Some(errno) => Some(io::Error::from_raw_os_error(errno)),
            None => return Err(io::Error::other(format!("unexpected answer {a:?}"))),
        },
    };
    stream.set_read_timeout(None)?;
    Ok(Lease { stream, error })
}

fn read_line(stream: &mut UnixStream) -> io::Result<String> {
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    loop {
        match stream.read(&mut b)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            _ if b[0] == b'\n' => break,
            _ if line.len() >= 64 => return Err(io::Error::other("line too long")),
            _ => line.push(b[0]),
        }
    }
    String::from_utf8(line).map_err(io::Error::other)
}

#[derive(Debug)]
pub enum AdminError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for AdminError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdminError::Cancelled => f.write_str("cancelled"),
            AdminError::Failed(e) => f.write_str(e),
        }
    }
}

pub fn install(prompt: &str) -> Result<(), AdminError> {
    run_as_admin(&install_script(BINARY), prompt)
}

pub fn uninstall(prompt: &str) -> Result<(), AdminError> {
    run_as_admin(&uninstall_script(), prompt)
}

fn plist() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{PROGRAM}</string>
	</array>
	<key>AssociatedBundleIdentifiers</key>
	<array>
		<string>{bundle}</string>
	</array>
	<key>Sockets</key>
	<dict>
		<key>Listeners</key>
		<dict>
			<key>SockPathName</key>
			<string>{SOCKET}</string>
			<key>SockPathMode</key>
			<integer>438</integer>
		</dict>
	</dict>
</dict>
</plist>
"#,
        bundle = crate::config::BUNDLE_ID,
    )
}

fn install_script(binary: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(binary);
    let lines: Vec<&str> = encoded
        .as_bytes()
        .chunks(76)
        .map(|c| std::str::from_utf8(c).expect("base64 is ASCII"))
        .collect();
    let lines = lines.join("\n");
    let plist = plist();
    format!(
        r#"set -e
umask 022
if [ ! -d {TOOLS} ]; then
  /bin/mkdir -m 755 {TOOLS}
  /usr/sbin/chown root:wheel {TOOLS}
fi
new="{TOOLS}/.{LABEL}.$$"
trap '/bin/rm -f "$new"' EXIT
/usr/bin/base64 -D -o "$new" <<'AIRHAND_EOF'
{lines}
AIRHAND_EOF
/usr/sbin/chown root:wheel "$new"
/bin/chmod 755 "$new"
/bin/mv -f "$new" {PROGRAM}
/bin/cat > {PLIST} <<'AIRHAND_EOF'
{plist}AIRHAND_EOF
/usr/sbin/chown root:wheel {PLIST}
/bin/chmod 644 {PLIST}
/bin/launchctl bootout system/{LABEL} 2>/dev/null || true
if /bin/launchctl print-disabled system | /usr/bin/grep -q '"{LABEL}" => disabled'; then
  /bin/launchctl enable system/{LABEL}
fi
i=0
while ! /bin/launchctl bootstrap system {PLIST}; do
  i=$((i + 1))
  if [ $i -ge 10 ]; then exit 1; fi
  /bin/sleep 0.5
done
"#
    )
}

fn uninstall_script() -> String {
    format!(
        "/bin/launchctl bootout system/{LABEL} 2>/dev/null || true\n\
         /bin/rm -f {PLIST} {PROGRAM} {SOCKET} {TOOLS}/.{LABEL}.*\n\
         /bin/rmdir {TOOLS} 2>/dev/null || true\n"
    )
}

fn run_as_admin(script: &str, prompt: &str) -> Result<(), AdminError> {
    let out = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "do shell script (item 1 of argv) with prompt (item 2 of argv) with administrator privileges",
            "-e",
            "end run",
            script,
            prompt,
        ])
        .output()
        .map_err(|e| AdminError::Failed(format!("can't run osascript: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if stderr.contains("(-128)") {
        Err(AdminError::Cancelled)
    } else {
        Err(AdminError::Failed(stderr))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Stdio};

    #[test]
    fn embedded_helper_has_this_version() {
        assert!(BINARY.len() > 1000 && BINARY.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]));
        assert_eq!(version_in(BINARY), Some(VERSION));
        assert_eq!(version_in(b"xx airhand-plus-awdl 12\n"), Some(12));
        assert_eq!(version_in(b"airhand-plus-awdl x"), None);
    }

    #[test]
    fn install_script_carries_the_helper() {
        let script = install_script(b"\x00binary\xffcontent");
        let b64 = script
            .split("<<'AIRHAND_EOF'\n")
            .nth(1)
            .unwrap()
            .split("\nAIRHAND_EOF")
            .next()
            .unwrap()
            .replace('\n', "");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(b64)
                .unwrap(),
            b"\x00binary\xffcontent"
        );
        assert!(
            script.contains(
                "launchctl bootstrap system /Library/LaunchDaemons/app.airhandplus.awdl.plist"
            )
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.plist");
        std::fs::write(&file, plist()).unwrap();
        let ok = Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(&file)
            .status()
            .unwrap()
            .success();
        assert!(ok);
    }

    #[test]
    fn scripts_are_valid_and_decode_with_the_system_tools() {
        let install = install_script(BINARY);
        for s in [&install, &uninstall_script()] {
            let ok = Command::new("/bin/sh")
                .args(["-n", "-c", s])
                .status()
                .unwrap()
                .success();
            assert!(ok, "{s:.200}");
        }
        let lines = install
            .split("<<'AIRHAND_EOF'\n")
            .nth(1)
            .unwrap()
            .split("\nAIRHAND_EOF")
            .next()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("helper");
        let ok = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!(
                "/usr/bin/base64 -D -o \"$0\" <<'AIRHAND_EOF'\n{lines}\nAIRHAND_EOF\n"
            ))
            .arg(&out)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        assert!(std::fs::read(&out).unwrap() == BINARY);
    }

    #[test]
    fn uninstall_leaves_nothing_behind() {
        use std::os::unix::fs::PermissionsExt;
        fn tree(root: &Path) -> Vec<String> {
            let mut out = Vec::new();
            let mut stack = vec![root.to_path_buf()];
            while let Some(dir) = stack.pop() {
                for e in std::fs::read_dir(&dir).unwrap().flatten() {
                    let p = e.path();
                    out.push(p.strip_prefix(root).unwrap().display().to_string());
                    if p.is_dir() {
                        stack.push(p);
                    }
                }
            }
            out.sort();
            out
        }
        for others in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("root");
            std::fs::create_dir_all(root.join("Library/LaunchDaemons")).unwrap();
            std::fs::create_dir_all(root.join("var/run")).unwrap();
            if others {
                std::fs::create_dir_all(root.join("Library/PrivilegedHelperTools")).unwrap();
                std::fs::write(
                    root.join("Library/PrivilegedHelperTools/com.example.helper"),
                    b"x",
                )
                .unwrap();
            }
            let log = dir.path().join("launchctl.log");
            let stub = dir.path().join("launchctl");
            std::fs::write(
                &stub,
                format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display()),
            )
            .unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
            let sandbox = |script: String| {
                let r = root.display().to_string();
                script
                    .replace("/bin/launchctl", &stub.display().to_string())
                    .replace("/usr/sbin/chown", "/usr/bin/true")
                    .replace("/Library/", &format!("{r}/Library/"))
                    .replace("/var/run/", &format!("{r}/var/run/"))
            };
            let run = |script: String| {
                let ok = Command::new("/bin/sh")
                    .arg("-c")
                    .arg(sandbox(script))
                    .status()
                    .unwrap()
                    .success();
                assert!(ok);
            };
            let before = tree(&root);
            run(install_script(b"helper"));
            assert_eq!(
                std::fs::read(root.join("Library/PrivilegedHelperTools/app.airhandplus.awdl"))
                    .unwrap(),
                b"helper"
            );
            assert!(
                root.join("Library/LaunchDaemons/app.airhandplus.awdl.plist")
                    .is_file()
            );
            std::fs::write(root.join("var/run/app.airhandplus.awdl.sock"), b"").unwrap();
            std::fs::write(
                root.join("Library/PrivilegedHelperTools/.app.airhandplus.awdl.123"),
                b"",
            )
            .unwrap();
            run(uninstall_script());
            assert_eq!(tree(&root), before, "others = {others}");
            let calls = std::fs::read_to_string(&log).unwrap();
            assert!(!calls.contains("enable"), "{calls}");
            assert!(
                calls.contains("bootstrap system")
                    && calls.contains("bootout system/app.airhandplus.awdl")
            );
        }
    }

    struct Helper {
        child: Child,
        _dir: tempfile::TempDir,
        socket: std::path::PathBuf,
    }

    impl Helper {
        fn stop(&mut self) {
            if let Ok(None) = self.child.try_wait() {
                unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
                let _ = self.child.wait();
            }
        }
    }

    impl Drop for Helper {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn spawn_helper() -> Helper {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("helper");
        std::fs::write(&program, BINARY).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let socket = dir.path().join("s.sock");
        let child = Command::new(&program)
            .arg("--socket")
            .arg(&socket)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..100 {
            if socket.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Helper {
            child,
            _dir: dir,
            socket,
        }
    }

    #[test]
    fn talks_to_the_helper() {
        let h = spawn_helper();
        let lease = hold(&h.socket).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            let e = lease
                .error
                .as_ref()
                .expect("can't take awdl0 down without root");
            assert_eq!(e.raw_os_error(), Some(libc::EPERM));
        }
        assert!(lease.alive());
        let second = hold(&h.socket).unwrap();
        assert!(second.alive());
        drop(lease);
        drop(second);
        let mut s = UnixStream::connect(&h.socket).unwrap();
        s.set_read_timeout(Some(ANSWER)).unwrap();
        assert!(read_line(&mut s).unwrap().starts_with(GREETING));
        s.write_all(b"down please\n").unwrap();
        assert_eq!(
            read_line(&mut s).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn notices_the_helper_going_away() {
        let mut h = spawn_helper();
        let lease = hold(&h.socket).unwrap();
        assert!(lease.alive());
        h.stop();
        assert!(!lease.alive());
        assert!(hold(&h.socket).is_err());
    }
}
