use std::sync::OnceLock;

use tauri::image::Image;
#[cfg(target_os = "macos")]
use tauri::menu::{AboutMetadata, MenuBuilder, SubmenuBuilder, WINDOW_SUBMENU_ID};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Wry};

use crate::host::gpu::{GpuPreference, GpuStatus};
use crate::i18n::{self, Lang};
use crate::status::{AppStatus, ServiceStatus};
use crate::update::{Channel, UpdateProblem, UpdateState, UpdateStatus};
use airhand_link::{Problem, ServerState};

const TRAY_ID: &str = "airhand-plus";
static ICON_PNG: &[u8] = include_bytes!("../icons/tray.png");

fn icon_online() -> Image<'static> {
    static IMG: OnceLock<Image<'static>> = OnceLock::new();
    IMG.get_or_init(|| Image::from_bytes(ICON_PNG).expect("tray icon").to_owned())
        .clone()
}

fn icon_offline() -> Image<'static> {
    static IMG: OnceLock<Image<'static>> = OnceLock::new();
    IMG.get_or_init(|| {
        let src = icon_online();
        let mut rgba = src.rgba().to_vec();
        for px in rgba.as_chunks_mut::<4>().0 {
            let l = (px[0] as u32 * 30 + px[1] as u32 * 59 + px[2] as u32 * 11) / 100;
            let l = (l * 3 / 4 + 40).min(255) as u8;
            px[0] = l;
            px[1] = l;
            px[2] = l;
            px[3] = (px[3] as u32 * 85 / 100) as u8;
        }
        Image::new_owned(rgba, src.width(), src.height())
    })
    .clone()
}

pub fn available() -> bool {
    #[cfg(target_os = "linux")]
    {
        let names = [
            c"libayatana-appindicator3.so.1",
            c"libappindicator3.so.1",
            c"libayatana-appindicator3.so",
            c"libappindicator3.so",
        ];
        let found = names.iter().any(|n| unsafe {
            let h = libc::dlopen(n.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if !h.is_null() {
                libc::dlclose(h);
            }
            !h.is_null()
        });
        if !found {
            tracing::warn!(
                "AppIndicator library not found, can't show the tray icon (install libayatana-appindicator3-1); the control code is logged below"
            );
        }
        found
    }
    #[cfg(not(target_os = "linux"))]
    true
}

pub fn create(app: &AppHandle) -> tauri::Result<TrayIcon> {
    let st = AppStatus::default();
    let builder = TrayIconBuilder::with_id(TRAY_ID);
    #[cfg(target_os = "linux")]
    let builder = builder.temp_dir_path(crate::ephemeral::process_dir().join("tray"));
    builder
        .icon(icon_offline())
        .tooltip("Airhand Plus")
        .menu(&build_menu(app, &st)?)
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| crate::on_menu(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            if cfg!(target_os = "macos") {
                return;
            }
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::open_console(tray.app_handle());
            }
        })
        .build(app)
}

#[cfg(any(target_os = "macos", windows))]
pub fn remove(app: &AppHandle) {
    drop(app.remove_tray_by_id(TRAY_ID));
}

#[cfg(target_os = "macos")]
pub fn front_panel(mtm: objc2::MainThreadMarker, window: &objc2_app_kit::NSWindow) {
    #[allow(deprecated)]
    objc2_app_kit::NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    window.setLevel(objc2_app_kit::NSModalPanelWindowLevel);
}

fn label(app: &AppHandle, text: impl AsRef<str>) -> tauri::Result<MenuItem<Wry>> {
    MenuItem::new(app, text, false, None::<&str>)
}

fn server_line(server: &ServerState) -> String {
    match server {
        ServerState::Connecting => tr!("服务器：连接中…", "Server: connecting…"),
        ServerState::Connected => tr!("服务器：已连接 ●", "Server: connected ●"),
        ServerState::Disconnected { reason } => server_problem(reason),
    }
}

fn build_menu(app: &AppHandle, st: &AppStatus) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::new(app)?;
    #[cfg(target_os = "macos")]
    {
        menu.append(&item(
            app,
            "console",
            tr!("显示主界面", "Show main window"),
        )?)?;
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    menu.append(&label(
        app,
        format!("Airhand Plus  v{}", crate::config::VERSION),
    )?)?;
    update_banner(app, &menu, &st.update)?;
    #[cfg(windows)]
    if st.user_autostart.is_some() {
        menu.append(&label(
            app,
            tr!(
                "仅为当前用户安装：不能控制锁屏和 UAC",
                "Installed just for you: no lock screen or UAC control"
            ),
        )?)?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;

    match st.service {
        Some(svc) => service_items(app, &menu, st, svc)?,
        None => {
            host_items(app, &menu, st)?;
            menu.append(&PredefinedMenuItem::separator(app)?)?;
            #[cfg(not(target_os = "macos"))]
            menu.append(&item(
                app,
                "console",
                tr!("显示主界面", "Show main window"),
            )?)?;
            #[cfg(windows)]
            if let Some(on) = st.user_autostart {
                menu.append(&CheckMenuItem::with_id(
                    app,
                    "autostart",
                    tr!("登录时自动启动", "Start when you sign in"),
                    true,
                    on,
                    None::<&str>,
                )?)?;
            }
            #[cfg(target_os = "macos")]
            if let Some(s) = st.login_item {
                menu.append(&login_item_entry(app, s)?)?;
            }
        }
    }
    if let Some(on) = st.host.lock_on_end {
        menu.append(&CheckMenuItem::with_id(
            app,
            "lock_on_end",
            tr!("结束远程后锁屏", "Lock screen when remote control ends"),
            true,
            on,
            None::<&str>,
        )?)?;
    }
    if let Some(on) = st.host.remote_terminal {
        menu.append(&CheckMenuItem::with_id(
            app,
            "remote_terminal",
            tr!("允许远程终端", "Allow remote terminal"),
            true,
            on,
            None::<&str>,
        )?)?;
    }
    if let Some(on) = st.host.prevent_sleep {
        menu.append(&CheckMenuItem::with_id(
            app,
            "prevent_sleep",
            tr!("不自动睡眠", "Prevent automatic sleeping"),
            true,
            on,
            None::<&str>,
        )?)?;
    }
    #[cfg(target_os = "macos")]
    awdl_items(app, &menu)?;
    #[cfg(target_os = "macos")]
    {
        let (id, title, enabled) = crate::clipfiles::macos::menu_item();
        menu.append(&MenuItem::with_id(app, id, title, enabled, None::<&str>)?)?;
    }
    if st.service.is_none_or(|s| s.connected)
        && let Some(gpu) = &st.host.gpu
    {
        menu.append(&gpu_menu(app, gpu)?)?;
    }
    if st.update.enabled {
        menu.append(&update_menu(app, &st.update)?)?;
    }
    menu.append(&language_menu(app)?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    #[cfg(target_os = "macos")]
    if crate::login_item::bundle().is_some() {
        menu.append(&item(
            app,
            "uninstall",
            tr!("卸载 Airhand Plus…", "Uninstall Airhand Plus…"),
        )?)?;
    }
    menu.append(&item(app, "quit", tr!("退出", "Quit"))?)?;
    Ok(menu)
}

fn service_items(
    app: &AppHandle,
    menu: &Menu<Wry>,
    st: &AppStatus,
    svc: ServiceStatus,
) -> tauri::Result<()> {
    if svc.connected {
        host_items(app, menu, st)?;
    } else if !svc.running {
        menu.append(&label(
            app,
            tr!("被控端服务：未运行", "Host service: not running"),
        )?)?;
        menu.append(&item(
            app,
            "start_service",
            tr!("启动被控端服务", "Start the host service"),
        )?)?;
    } else if svc.elsewhere {
        menu.append(&label(
            app,
            tr!(
                "被控端在屏幕前的另一个用户那里运行",
                "The host runs for the other user at the screen"
            ),
        )?)?;
    } else {
        menu.append(&label(
            app,
            tr!("被控端服务：正在启动…", "Host service: starting…"),
        )?)?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&item(
        app,
        "console",
        tr!("显示主界面", "Show main window"),
    )?)?;
    menu.append(&CheckMenuItem::with_id(
        app,
        "autostart",
        tr!("开机自动启动", "Start with Windows"),
        svc.connected,
        svc.autostart,
        None::<&str>,
    )?)?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn login_item_entry(
    app: &AppHandle,
    s: crate::login_item::State,
) -> tauri::Result<CheckMenuItem<Wry>> {
    use crate::login_item::State;
    let text = match s {
        State::NotInstalled => tr!(
            "登录时自动启动（先把 Airhand Plus 拖进“应用程序”文件夹）",
            "Open at login (move Airhand Plus to the Applications folder first)"
        ),
        State::NeedsApproval => tr!(
            "登录时自动启动（要在系统设置里允许，点击打开）",
            "Open at login (allow it in System Settings, click to open)"
        ),
        State::On | State::Off => tr!("登录时自动启动", "Open at login"),
    };
    CheckMenuItem::with_id(
        app,
        "autostart",
        text,
        s != State::NotInstalled,
        s == State::On,
        None::<&str>,
    )
}

#[cfg(target_os = "macos")]
fn awdl_items(app: &AppHandle, menu: &Menu<Wry>) -> tauri::Result<()> {
    use crate::awdl::Installed;
    let v = crate::awdl::view();
    menu.append(&CheckMenuItem::with_id(
        app,
        "pause_awdl",
        tr!(
            "远程控制时暂停隔空投送（Wi-Fi 更流畅）",
            "Pause AirDrop during remote control (smoother Wi-Fi)"
        ),
        !v.busy,
        v.enabled,
        None::<&str>,
    )?)?;
    if v.busy {
        menu.append(&label(
            app,
            tr!(
                "    正在安装组件（在弹出的对话框里输入管理员密码）…",
                "    Installing the helper (enter an administrator password in the dialog)…"
            ),
        )?)?;
        return Ok(());
    }
    if !v.enabled {
        return Ok(());
    }
    let repair = match (v.installed, &v.error) {
        (Installed::No, _) => Some(tr!(
            "⚠ 暂停隔空投送的组件不见了（点击重新安装）",
            "⚠ The helper that pauses AirDrop is missing (click to reinstall)"
        )),
        (Installed::Outdated, _) => Some(tr!(
            "⚠ 暂停隔空投送的组件要更新（点击更新）",
            "⚠ The helper that pauses AirDrop needs an update (click to update)"
        )),
        (Installed::Yes, Some(_)) => Some(tr!(
            "⚠ 没能暂停隔空投送（点击重新安装组件）",
            "⚠ Couldn't pause AirDrop (click to reinstall the helper)"
        )),
        (Installed::Yes, None) => None,
    };
    if let Some(text) = repair {
        menu.append(&item(app, "repair_awdl", text)?)?;
    } else if v.paused {
        menu.append(&label(
            app,
            tr!(
                "    隔空投送已暂停，远程控制结束后恢复",
                "    AirDrop is paused until the remote control ends"
            ),
        )?)?;
    }
    Ok(())
}

fn host_items(app: &AppHandle, menu: &Menu<Wry>, st: &AppStatus) -> tauri::Result<()> {
    menu.append(&label(app, server_line(&st.host.server))?)?;
    if let Some(bound) = &st.host.bound_account {
        let u = &bound.username;
        menu.append(&label(app, tr!("已绑定账号：{u}", "Bound account: {u}"))?)?;
    }
    {
        #[cfg(target_os = "macos")]
        permission_items(app, menu)?;
        if let (ServerState::Connected, Some(code)) = (&st.host.server, st.host.code) {
            let code = airhand_proto::format_code(code);
            menu.append(&label(app, tr!("控制码：{code}", "Control code: {code}"))?)?;
            menu.append(&item(
                app,
                "copy_code",
                tr!("复制控制码", "Copy control code"),
            )?)?;
            menu.append(&item(
                app,
                "new_code",
                tr!(
                    "更换控制码（旧码立即失效，配对也全部作废）",
                    "Change control code (old code stops working, all pairings are revoked)"
                ),
            )?)?;
            pairing_items(app, menu, st)?;
        }
        if !st.host.controllers.is_empty() {
            menu.append(&PredefinedMenuItem::separator(app)?)?;
            menu.append(&label(
                app,
                format!("⚠ {}", controlled_by(st.host.controllers.len())),
            )?)?;
            for c in st.host.controllers.iter().take(5) {
                let name = if c.peer.name.is_empty() {
                    tr!("未知设备", "Unknown device")
                } else {
                    c.peer.name.clone()
                };
                let name = if c.terminal {
                    tr!("{name}（终端）", "{name} (terminal)")
                } else {
                    name
                };
                let line = match &c.safety {
                    Some(s) => tr!(
                        "    {name} ({ip}) · 安全码 {s}",
                        "    {name} ({ip}) · safety code {s}",
                        ip = c.peer.ip
                    ),
                    None => format!("    {name} ({})", c.peer.ip),
                };
                menu.append(&label(app, line)?)?;
            }
            menu.append(&item(
                app,
                "kick_all",
                tr!("断开所有控制端", "Disconnect all controllers"),
            )?)?;
        }
    }
    Ok(())
}

fn pairing_items(app: &AppHandle, menu: &Menu<Wry>, st: &AppStatus) -> tauri::Result<()> {
    let Some(pairing) = &st.host.pairing else {
        return Ok(());
    };
    if st.host.pairing_locked {
        menu.append(&item(
            app,
            "new_pairing",
            tr!(
                "⚠ 有人多次输错配对码，配对已暂停（点击换一个配对码）",
                "⚠ Pairing paused after too many wrong codes (click for a new pairing code)"
            ),
        )?)?;
    } else {
        let p = format!("{} {}", &pairing[..3], &pairing[3..]);
        menu.append(&label(
            app,
            tr!(
                "配对码：{p}（第一次连接本机时要输入）",
                "Pairing code: {p} (needed the first time a controller connects)"
            ),
        )?)?;
        menu.append(&item(
            app,
            "copy_pairing",
            tr!("复制配对码", "Copy pairing code"),
        )?)?;
        menu.append(&item(
            app,
            "new_pairing",
            tr!("更换配对码", "Change pairing code"),
        )?)?;
    }
    if st.host.paired > 0 {
        let n = st.host.paired;
        menu.append(&item(
            app,
            "forget_paired",
            tr!(
                "忘掉已配对的 {n} 个控制端（下次要重新输入配对码）",
                "Forget {n} paired controller(s) (they'll need the pairing code again)"
            ),
        )?)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn permission_items(app: &AppHandle, menu: &Menu<Wry>) -> tauri::Result<()> {
    let p = crate::host::macos::permissions();
    if !p.screen {
        menu.append(&item(
            app,
            "perm_screen",
            tr!(
                "⚠ 需要“屏幕与系统录音”权限（点击打开设置）",
                "⚠ Needs Screen & System Audio Recording permission (click to open Settings)"
            ),
        )?)?;
    }
    if !p.input {
        menu.append(&item(
            app,
            "perm_input",
            tr!(
                "⚠ 需要“辅助功能”权限才能操作本机（点击打开设置）",
                "⚠ Needs Accessibility permission to be controlled (click to open Settings)"
            ),
        )?)?;
    }
    if !p.screen || !p.input {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    Ok(())
}

fn item(app: &AppHandle, id: &str, text: String) -> tauri::Result<MenuItem<Wry>> {
    MenuItem::with_id(app, id, text, true, None::<&str>)
}

fn update_banner(app: &AppHandle, menu: &Menu<Wry>, u: &UpdateStatus) -> tauri::Result<()> {
    if !u.enabled {
        return Ok(());
    }
    match &u.state {
        UpdateState::Available { release } => {
            let v = &release.version;
            let text = if u.can_install {
                tr!(
                    "⬆ 有新版本 v{v}（点击更新）",
                    "⬆ Update to v{v} (click to install)"
                )
            } else {
                tr!(
                    "⬆ 有新版本 v{v}（点击打开下载页面）",
                    "⬆ v{v} is available (click to open the download page)"
                )
            };
            menu.append(&item(app, "update_install", text)?)?;
        }
        UpdateState::Downloading {
            release,
            received,
            total,
        } => {
            let v = &release.version;
            let pct = (received * 100).checked_div(*total).unwrap_or(0).min(100);
            menu.append(&label(
                app,
                tr!("正在下载 v{v}… {pct}%", "Downloading v{v}… {pct}%"),
            )?)?;
        }
        UpdateState::Installing { release } => {
            let v = &release.version;
            menu.append(&label(
                app,
                tr!(
                    "正在安装 v{v}，装好后 Airhand Plus 自动重新打开…",
                    "Installing v{v}, Airhand Plus reopens when it's done…"
                ),
            )?)?;
        }
        UpdateState::Failed {
            problem,
            release: Some(release),
        } => {
            let v = &release.version;
            let why = update_problem(problem);
            let text = if !u.can_install || *problem == UpdateProblem::NoPermission {
                tr!(
                    "⚠ 没能更新到 v{v}：{why}（点击打开下载页面）",
                    "⚠ Couldn't update to v{v}: {why} (click to open the download page)"
                )
            } else {
                tr!(
                    "⚠ 没能更新到 v{v}：{why}（点击重试）",
                    "⚠ Couldn't update to v{v}: {why} (click to retry)"
                )
            };
            menu.append(&item(app, "update_install", text)?)?;
        }
        _ => {}
    }
    Ok(())
}

fn update_menu(app: &AppHandle, u: &UpdateStatus) -> tauri::Result<Submenu<Wry>> {
    let sub = Submenu::new(app, tr!("更新", "Updates"), true)?;
    let line = match &u.state {
        UpdateState::Checking => Some(tr!("正在检查更新…", "Checking for updates…")),
        UpdateState::UpToDate => Some(tr!(
            "已是最新版本（v{v}）",
            "Airhand Plus is up to date (v{v})",
            v = u.current
        )),
        UpdateState::Available { release } => Some(tr!(
            "有新版本 v{v}",
            "v{v} is available",
            v = release.version
        )),
        UpdateState::Failed {
            problem,
            release: None,
        } => {
            let why = update_problem(problem);
            Some(tr!(
                "⚠ 没能检查更新：{why}",
                "⚠ Couldn't check for updates: {why}"
            ))
        }
        _ => None,
    };
    if let Some(line) = line {
        sub.append(&label(app, line)?)?;
    }
    sub.append(&MenuItem::with_id(
        app,
        "update_check",
        tr!("立即检查更新", "Check for updates now"),
        !u.state.busy(),
        None::<&str>,
    )?)?;
    if u.state.release().is_some() {
        sub.append(&item(
            app,
            "update_page",
            tr!("查看更新说明", "See what's new"),
        )?)?;
    }
    sub.append(&PredefinedMenuItem::separator(app)?)?;
    sub.append(&label(app, tr!("更新通道", "Update channel"))?)?;
    sub.append(&CheckMenuItem::with_id(
        app,
        "update_stable",
        tr!("正式版（推荐）", "Stable (recommended)"),
        true,
        u.channel == Channel::Stable,
        None::<&str>,
    )?)?;
    sub.append(&CheckMenuItem::with_id(
        app,
        "update_prerelease",
        tr!(
            "预发布版（抢先体验新功能，可能不稳定）",
            "Pre-release (new features sooner, may be unstable)"
        ),
        true,
        u.channel == Channel::Prerelease,
        None::<&str>,
    )?)?;
    sub.append(&PredefinedMenuItem::separator(app)?)?;
    sub.append(&CheckMenuItem::with_id(
        app,
        "update_auto",
        tr!("自动检查更新", "Check for updates automatically"),
        true,
        u.auto_check,
        None::<&str>,
    )?)?;
    Ok(sub)
}

fn update_problem(p: &UpdateProblem) -> String {
    match p {
        UpdateProblem::Network { .. } => tr!("连不上 GitHub", "can't reach GitHub"),
        UpdateProblem::Corrupted => tr!("下载的文件校验不对", "the download failed verification"),
        UpdateProblem::Declined => tr!("没有得到允许", "permission wasn't granted"),
        UpdateProblem::NoPermission => tr!(
            "没有权限替换 Airhand Plus，请用管理员账户更新或手动下载",
            "no permission to replace Airhand Plus, update from an administrator account or download it manually"
        ),
        UpdateProblem::Install { .. } => tr!("安装失败", "installation failed"),
    }
}

fn gpu_menu(app: &AppHandle, gpu: &GpuStatus) -> tauri::Result<Submenu<Wry>> {
    let sub = Submenu::new(app, tr!("编码显卡", "Encoding GPU"), true)?;
    let selectable = !gpu.env_override;
    if gpu.env_override {
        sub.append(&label(
            app,
            tr!(
                "已由 AIRHAND_GPU 环境变量固定",
                "Overridden by AIRHAND_GPU"
            ),
        )?)?;
        sub.append(&PredefinedMenuItem::separator(app)?)?;
    }
    sub.append(&CheckMenuItem::with_id(
        app,
        "gpu_auto",
        tr!("自动选择", "Automatic"),
        selectable,
        gpu.preference == GpuPreference::Auto,
        None::<&str>,
    )?)?;
    sub.append(&PredefinedMenuItem::separator(app)?)?;
    if gpu.gpus.is_empty() {
        sub.append(&label(
            app,
            tr!("未检测到硬件显卡", "No hardware GPU detected"),
        )?)?;
    } else {
        for g in &gpu.gpus {
            let mut text = g.name.clone();
            if g.has_display {
                text.push_str(&tr!(" · 当前显示器", " · Display"));
            }
            if !g.has_encoder {
                text.push_str(&tr!(" · 无硬编", " · No HW"));
            }
            if let Some(d) = &g.detail {
                text.push_str(&format!(" ({d})"));
            }
            let checked = matches!(&gpu.preference, GpuPreference::Device { id } if id == &g.id);
            sub.append(&CheckMenuItem::with_id(
                app,
                format!("gpu_dev:{}", g.id),
                text,
                selectable,
                checked,
                None::<&str>,
            )?)?;
        }
    }
    if let GpuPreference::Device { id } = &gpu.preference
        && !gpu.gpus.iter().any(|g| &g.id == id)
    {
        sub.append(&CheckMenuItem::with_id(
            app,
            format!("gpu_dev:{id}"),
            format!(
                "{} ({id})",
                tr!("未找到已选显卡", "Selected GPU unavailable")
            ),
            selectable,
            true,
            None::<&str>,
        )?)?;
    }
    sub.append(&PredefinedMenuItem::separator(app)?)?;
    sub.append(&CheckMenuItem::with_id(
        app,
        "gpu_software",
        tr!("仅软件编码 (CPU)", "Software only (CPU)"),
        selectable,
        gpu.preference == GpuPreference::Software,
        None::<&str>,
    )?)?;
    sub.append(&PredefinedMenuItem::separator(app)?)?;
    sub.append(&item(
        app,
        "gpu_refresh",
        tr!("重新检测显卡", "Refresh GPUs"),
    )?)?;
    Ok(sub)
}

fn language_menu(app: &AppHandle) -> tauri::Result<Submenu<Wry>> {
    let cur = i18n::current();
    let title = if cur == Lang::Zh {
        "语言 / Language"
    } else {
        "Language / 语言"
    };
    let zh = CheckMenuItem::with_id(
        app,
        "lang_zh",
        "简体中文",
        true,
        cur == Lang::Zh,
        None::<&str>,
    )?;
    let en = CheckMenuItem::with_id(
        app,
        "lang_en",
        "English",
        true,
        cur == Lang::En,
        None::<&str>,
    )?;
    Submenu::with_items(app, title, true, &[&zh, &en])
}

fn server_problem(p: &Problem) -> String {
    match p {
        Problem::ServerUnreachable { .. } => tr!("服务器：无法连接", "Server: can't connect"),
        Problem::CertMismatch => tr!("服务器：证书指纹不匹配", "Server: certificate mismatch"),
        Problem::Incompatible { server, client } if server > client => {
            tr!(
                "服务器：版本不兼容，请更新 Airhand Plus",
                "Server: incompatible, please update Airhand Plus"
            )
        }
        Problem::Incompatible { .. } => tr!(
            "服务器：版本不兼容，请更新服务器",
            "Server: incompatible, please update the server"
        ),
        _ => tr!("服务器：连接已断开", "Server: disconnected"),
    }
}

fn controlled_by(n: usize) -> String {
    match n {
        1 => tr!("正在被 1 个控制端控制", "Being controlled by 1 controller"),
        _ => tr!(
            "正在被 {n} 个控制端控制",
            "Being controlled by {n} controllers"
        ),
    }
}

pub fn refresh(app: &AppHandle, st: &AppStatus) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    if let Ok(menu) = build_menu(app, st) {
        let _ = tray.set_menu(Some(menu));
    }
    let host_known = st.service.is_none_or(|s| s.connected);
    let online = host_known && st.host.server == ServerState::Connected;
    let _ = tray.set_icon(Some(if online {
        icon_online()
    } else {
        icon_offline()
    }));
    let code_line = |code: u32| {
        let code = airhand_proto::format_code(code);
        tr!("控制码 {code}", "Control code {code}")
    };
    let controllers = st.host.controllers.len();
    let tip = match (&st.host.server, st.host.code) {
        _ if !host_known => match st.service {
            Some(s) if s.running => tr!("Airhand Plus · 被控端", "Airhand Plus · Host"),
            _ => tr!(
                "Airhand Plus · 被控端服务未运行",
                "Airhand Plus · Host service not running"
            ),
        },
        (ServerState::Connected, Some(code)) if controllers > 0 => {
            format!(
                "Airhand Plus · {}\n{}",
                controlled_by(controllers),
                code_line(code)
            )
        }
        (ServerState::Connected, Some(code)) => {
            format!(
                "Airhand Plus · {}\n{}",
                tr!("被控端", "Host"),
                code_line(code)
            )
        }
        (ServerState::Connected, None) => tr!("Airhand Plus · 被控端", "Airhand Plus · Host"),
        (ServerState::Connecting, _) => tr!(
            "Airhand Plus · 正在连接服务器…",
            "Airhand Plus · Connecting to server…"
        ),
        (ServerState::Disconnected { .. }, _) => tr!(
            "Airhand Plus · 未连接服务器",
            "Airhand Plus · Not connected to server"
        ),
    };
    let tip = if st.host.allow_remote_control == Some(false) {
        format!(
            "{tip}\n{}",
            tr!("已关闭远程控制本机", "Remote control disabled")
        )
    } else if st.host.dnd_active {
        format!("{tip}\n{}", tr!("勿扰时段中（拒绝新连接）", "Do Not Disturb active"))
    } else {
        tip
    };
    let tip = match &st.update.state {
        UpdateState::Available { release } if st.update.enabled => {
            let v = &release.version;
            format!("{tip}\n{}", tr!("有新版本 v{v}", "Update available: v{v}"))
        }
        _ => tip,
    };
    let _ = tray.set_tooltip(Some(tip));
}

#[cfg(target_os = "macos")]
fn build_app_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let about = AboutMetadata {
        name: Some("Airhand Plus".into()),
        version: Some(crate::config::VERSION.into()),
        ..Default::default()
    };
    let app_menu = SubmenuBuilder::new(app, "Airhand Plus")
        .item(&PredefinedMenuItem::about(
            app,
            Some(tr!("关于 Airhand Plus", "About Airhand Plus").as_str()),
            Some(about),
        )?)
        .separator()
        .item(&PredefinedMenuItem::services(
            app,
            Some(tr!("服务", "Services").as_str()),
        )?)
        .separator()
        .item(&PredefinedMenuItem::hide(
            app,
            Some(tr!("隐藏 Airhand Plus", "Hide Airhand Plus").as_str()),
        )?)
        .item(&PredefinedMenuItem::hide_others(
            app,
            Some(tr!("隐藏其他", "Hide Others").as_str()),
        )?)
        .item(&PredefinedMenuItem::show_all(
            app,
            Some(tr!("全部显示", "Show All").as_str()),
        )?)
        .separator()
        .item(&PredefinedMenuItem::quit(
            app,
            Some(tr!("退出 Airhand Plus", "Quit Airhand Plus").as_str()),
        )?)
        .build()?;

    let file_menu = SubmenuBuilder::new(app, tr!("文件", "File"))
        .item(&PredefinedMenuItem::close_window(
            app,
            Some(tr!("关闭窗口", "Close Window").as_str()),
        )?)
        .build()?;

    let edit_menu = SubmenuBuilder::new(app, tr!("编辑", "Edit"))
        .item(&PredefinedMenuItem::undo(
            app,
            Some(tr!("撤销", "Undo").as_str()),
        )?)
        .item(&PredefinedMenuItem::redo(
            app,
            Some(tr!("重做", "Redo").as_str()),
        )?)
        .separator()
        .item(&PredefinedMenuItem::cut(
            app,
            Some(tr!("剪切", "Cut").as_str()),
        )?)
        .item(&PredefinedMenuItem::copy(
            app,
            Some(tr!("复制", "Copy").as_str()),
        )?)
        .item(&PredefinedMenuItem::paste(
            app,
            Some(tr!("粘贴", "Paste").as_str()),
        )?)
        .item(&PredefinedMenuItem::select_all(
            app,
            Some(tr!("全选", "Select All").as_str()),
        )?)
        .build()?;

    let view_menu = SubmenuBuilder::new(app, tr!("显示", "View"))
        .item(&PredefinedMenuItem::fullscreen(
            app,
            Some(tr!("进入全屏幕", "Enter Full Screen").as_str()),
        )?)
        .build()?;

    let window_menu = SubmenuBuilder::with_id(app, WINDOW_SUBMENU_ID, tr!("窗口", "Window"))
        .item(&PredefinedMenuItem::minimize(
            app,
            Some(tr!("最小化", "Minimize").as_str()),
        )?)
        .item(&PredefinedMenuItem::maximize(
            app,
            Some(tr!("缩放", "Zoom").as_str()),
        )?)
        .separator()
        .item(&PredefinedMenuItem::close_window(
            app,
            Some(tr!("关闭窗口", "Close Window").as_str()),
        )?)
        .separator()
        .item(&PredefinedMenuItem::bring_all_to_front(
            app,
            Some(tr!("前置全部窗口", "Bring All to Front").as_str()),
        )?)
        .build()?;

    MenuBuilder::new(app)
        .item(&app_menu)
        .item(&file_menu)
        .item(&edit_menu)
        .item(&view_menu)
        .item(&window_menu)
        .build()
}

#[cfg(target_os = "macos")]
pub fn refresh_app_menu(app: &AppHandle) -> tauri::Result<()> {
    let menu = build_app_menu(app)?;
    let _ = app.set_menu(menu)?;
    Ok(())
}
