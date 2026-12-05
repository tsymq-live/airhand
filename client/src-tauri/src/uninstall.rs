use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertStyle};
use objc2_foundation::{NSFileManager, NSString, NSURL};
use tracing::{info, warn};

pub struct Plan {
    pub bundle: Option<PathBuf>,
    pub bundle_id: String,
    pub exe_name: String,
    pub config_dir: Option<PathBuf>,
}

pub fn confirm(mtm: MainThreadMarker) -> bool {
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&NSString::from_str(&tr!(
        "卸载 Airhand Plus？",
        "Uninstall Airhand Plus?"
    )));
    let mut text = tr!(
        "会移除 Airhand Plus 虚拟麦克风，关掉登录时自动启动，清除 Airhand Plus 的“屏幕与系统录音”“辅助功能”等权限，删除配置文件（本机的控制码、“我的设备”里保存的电脑）和系统为它生成的缓存、记下的菜单栏图标设置，然后把 Airhand Plus 移到废纸篓并退出。\n\n正在控制本机的连接会断开。已接收的文件会保留。",
        "This removes Airhand Plus Microphone, turns off open at login, clears Airhand Plus's permissions (Screen & System Audio Recording, Accessibility and so on), deletes the configuration file (this computer's control code and the computers saved in My devices) and the caches and menu bar icon settings macOS keeps for it, then moves Airhand Plus to the Trash and quits.\n\nAnyone controlling this computer will be disconnected. Files you have received will be kept."
    );
    if crate::awdl::present() {
        text.push_str(&tr!(
            "\n\n还会移除远程控制时暂停隔空投送的组件，要输入一次管理员密码。",
            "\n\nThe helper that pauses AirDrop during remote control is removed too, which needs an administrator password."
        ));
    }
    alert.setInformativeText(&NSString::from_str(&text));
    alert.addButtonWithTitle(&NSString::from_str(&tr!("取消", "Cancel")));
    let uninstall = alert.addButtonWithTitle(&NSString::from_str(&tr!("卸载", "Uninstall")));
    uninstall.setHasDestructiveAction(true);
    show(mtm, &alert) == objc2_app_kit::NSAlertSecondButtonReturn
}

pub fn done(mtm: MainThreadMarker, problems: &[String]) {
    let alert = NSAlert::new(mtm);
    let text = if problems.is_empty() {
        alert.setMessageText(&NSString::from_str(&tr!(
            "Airhand Plus 已卸载",
            "Airhand Plus has been uninstalled"
        )));
        tr!(
            "Airhand Plus 已经移到废纸篓，清空废纸篓就彻底删掉了。",
            "Airhand Plus is in the Trash now; empty the Trash to delete it for good."
        )
    } else {
        alert.setAlertStyle(NSAlertStyle::Warning);
        alert.setMessageText(&NSString::from_str(&tr!(
            "Airhand Plus 没有完全卸载",
            "Airhand Plus wasn't completely uninstalled"
        )));
        let list = problems
            .iter()
            .map(|p| format!("• {p}"))
            .collect::<Vec<_>>()
            .join("\n");
        tr!(
            "下面几项没有做成，可以按使用指南里“卸载”一节手动清理：\n\n{list}",
            "These steps didn't work out; see \"Uninstalling\" in the usage guide to clean them up by hand:\n\n{list}"
        )
    };
    alert.setInformativeText(&NSString::from_str(&text));
    alert.addButtonWithTitle(&NSString::from_str(&tr!("好", "OK")));
    show(mtm, &alert);
}

fn show(mtm: MainThreadMarker, alert: &NSAlert) -> objc2_app_kit::NSModalResponse {
    crate::tray::front_panel(mtm, &alert.window());
    alert.runModal()
}

pub fn run(plan: &Plan) -> Vec<String> {
    let mut problems = Vec::new();
    let mut step = |what: String, r: Result<(), String>| {
        if let Err(e) = r {
            warn!("uninstall: {what}: {e}");
            problems.push(what);
        }
    };
    if let Err(e) = crate::clipfiles::macos::shutdown() {
        let what = tr!(
            "清理未完成的文件接收（{e}）",
            "Clean up the incomplete file transfer ({e})"
        );
        step(what, Err(e.to_string()));
    }
    if crate::awdl::present() {
        step(
            tr!(
                "移除远程控制时暂停隔空投送的组件（/Library/PrivilegedHelperTools/app.airhandplus.awdl）",
                "Remove the helper that pauses AirDrop during remote control (/Library/PrivilegedHelperTools/app.airhandplus.awdl)"
            ),
            crate::awdl::remove(),
        );
    }
    step(
        tr!("移除 Airhand Plus 虚拟麦克风", "Remove Airhand Plus Microphone"),
        crate::host::mic::shutdown().map_err(|e| e.to_string()),
    );
    step(
        tr!("关掉登录时自动启动", "Turn off open at login"),
        crate::login_item::unregister(),
    );
    step(
        tr!(
            "清除权限记录（系统设置 → 隐私与安全性）",
            "Clear the permissions (System Settings → Privacy & Security)"
        ),
        reset_permissions(&plan.bundle_id),
    );
    if let Some(dir) = &plan.config_dir {
        let shown = dir.display();
        step(
            tr!(
                "删除配置文件（{shown}）",
                "Delete the configuration ({shown})"
            ),
            remove_config(dir, &plan.bundle_id),
        );
    }
    step(
        tr!(
            "删除系统为它生成的缓存",
            "Delete the caches macOS created for it"
        ),
        remove_caches(&plan.bundle_id),
    );
    step(
        tr!("删除崩溃报告", "Delete the crash reports"),
        remove_crash_reports(&plan.exe_name),
    );
    step(
        tr!(
            "删除菜单栏图标的设置（~/Library/Preferences/{id}.plist）",
            "Delete the menu bar icon settings (~/Library/Preferences/{id}.plist)",
            id = plan.bundle_id
        ),
        remove_preferences(&plan.bundle_id),
    );
    if let Some(bundle) = &plan.bundle {
        let shown = bundle.display();
        step(
            tr!(
                "把 Airhand Plus 移到废纸篓（{shown}）",
                "Move Airhand Plus to the Trash ({shown})"
            ),
            trash(bundle),
        );
    }
    info!(problems = problems.len(), "uninstalled");
    problems
}

fn reset_permissions(bundle_id: &str) -> Result<(), String> {
    let out = std::process::Command::new("/usr/bin/tccutil")
        .args(["reset", "All", bundle_id])
        .output()
        .map_err(|e| format!("can't run tccutil: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "tccutil: {} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn remove_config(dir: &Path, bundle_id: &str) -> Result<(), String> {
    if dir.file_name().and_then(|n| n.to_str()) != Some(bundle_id) {
        return Err(format!(
            "unexpected configuration directory {}",
            dir.display()
        ));
    }
    remove(dir)
}

fn remove_caches(bundle_id: &str) -> Result<(), String> {
    let mut errors = Vec::new();
    for dir in [
        user_dir(libc::_CS_DARWIN_USER_CACHE_DIR),
        user_dir(libc::_CS_DARWIN_USER_TEMP_DIR),
    ]
    .into_iter()
    .flatten()
    {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| is_cache_of(n, bundle_id))
                && !is_protected(&path)
                && let Err(e) = remove(&path)
            {
                errors.push(e);
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn is_protected(path: &Path) -> bool {
    use std::os::macos::fs::MetadataExt;
    const SF_RESTRICTED: u32 = 0x0008_0000;
    const SF_NOUNLINK: u32 = 0x0010_0000;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.st_flags() & (SF_RESTRICTED | SF_NOUNLINK) != 0)
}

fn is_cache_of(name: &str, bundle_id: &str) -> bool {
    name == bundle_id
        || name
            .strip_suffix(bundle_id)
            .is_some_and(|rest| rest.ends_with('+'))
}

fn remove_crash_reports(exe_name: &str) -> Result<(), String> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok(());
    };
    let mut errors = Vec::new();
    for dir in [
        home.join("Library/Logs/DiagnosticReports"),
        home.join("Library/Application Support/CrashReporter"),
    ] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| is_crash_report_of(n, exe_name))
                && let Err(e) = remove(&entry.path())
            {
                errors.push(e);
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn remove_preferences(bundle_id: &str) -> Result<(), String> {
    let out = std::process::Command::new("/usr/bin/defaults")
        .args(["delete", bundle_id])
        .output()
        .map_err(|e| format!("can't run defaults: {e}"))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() && !stderr.contains("not found") {
        return Err(format!("defaults: {} {}", out.status, stderr.trim()));
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok(());
    };
    remove(&home.join(format!("Library/Preferences/{bundle_id}.plist")))
}

fn is_crash_report_of(name: &str, exe_name: &str) -> bool {
    let Some(rest) = name.strip_prefix(exe_name) else {
        return false;
    };
    (rest.starts_with('-') && rest.ends_with(".ips"))
        || (rest.starts_with('_') && rest.ends_with(".plist"))
}

fn trash(path: &Path) -> Result<(), String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| {
            format!(
                "can't move {} to the Trash: {} {} ({})",
                path.display(),
                e.domain(),
                e.code(),
                e.localizedDescription()
            )
        })
}

fn remove(path: &Path) -> Result<(), String> {
    let r = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match r {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn user_dir(name: libc::c_int) -> Option<PathBuf> {
    let mut buf = vec![0u8; 1024];
    let n = unsafe { libc::confstr(name, buf.as_mut_ptr().cast(), buf.len()) };
    if n == 0 || n > buf.len() {
        return None;
    }
    buf.truncate(n - 1);
    Some(PathBuf::from(OsString::from_vec(buf)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_its_own_caches_only() {
        let id = "app.airhandplus.client";
        for ours in [
            "app.airhandplus.client",
            "com.apple.WebKit.GPU+app.airhandplus.client",
            "com.apple.WebKit.Networking+app.airhandplus.client",
            "com.apple.WebKit.WebContent+app.airhandplus.client",
        ] {
            assert!(is_cache_of(ours, id), "{ours}");
        }
        for theirs in [
            "com.apple.WebKit.GPU+com.example.app",
            "com.apple.WebKit.GPU.Sandbox",
            "myapp.airhandplus.client",
            "app.airhandplus.client.other",
            "app.airhandplus.android",
            "app.airhand.client",
            "com.apple.metal",
        ] {
            assert!(!is_cache_of(theirs, id), "{theirs}");
        }
    }

    #[test]
    fn finds_its_own_crash_reports_only() {
        for ours in [
            "airhand-plus-2026-11-08-231352.ips",
            "airhand-plus_CB7C7C2B-7CB9-5D42-99A3-7CE19346F1B6.plist",
        ] {
            assert!(is_crash_report_of(ours, "airhand-plus"), "{ours}");
        }
        for theirs in [
            "airhand-plusx-2026-11-08-231352.ips",
            "airhand-plus-2026-11-08.txt",
            "airhand-2026-11-08-231352.ips",
            "Safari-2026-11-08-231352.ips",
            "airhand-plus_x.ips",
            "airhand-plus.ips",
        ] {
            assert!(!is_crash_report_of(theirs, "airhand-plus"), "{theirs}");
        }
    }

    #[test]
    fn refuses_an_unexpected_config_dir() {
        let dir = std::env::temp_dir()
            .join(format!("airhand-plus-uninstall-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(remove_config(&dir, "app.airhandplus.client").is_err());
        assert!(dir.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn removes_preferences() {
        let id = format!("app.airhandplus.uninstall-test-{}", std::process::id());
        let file = PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(format!("Library/Preferences/{id}.plist"));
        let written = std::process::Command::new("/usr/bin/defaults")
            .args([
                "write",
                &id,
                "NSStatusItem VisibleCC Item-0",
                "-bool",
                "false",
            ])
            .status()
            .unwrap()
            .success();
        assert!(written && file.exists());
        remove_preferences(&id).unwrap();
        assert!(!file.exists());
        remove_preferences(&id).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn ordinary_dirs_are_not_protected() {
        let dir = std::env::temp_dir()
            .join(format!("airhand-plus-protected-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_protected(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!is_protected(&dir));
    }

    #[test]
    fn system_dirs() {
        let temp = user_dir(libc::_CS_DARWIN_USER_TEMP_DIR).unwrap();
        let cache = user_dir(libc::_CS_DARWIN_USER_CACHE_DIR).unwrap();
        assert!(temp.is_dir() && cache.is_dir(), "{temp:?} {cache:?}");
        assert_ne!(temp, cache);
    }
}
