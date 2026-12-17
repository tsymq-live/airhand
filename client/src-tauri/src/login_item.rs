use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

/// 启动、刷新和切换都在同一条后台串行队列里做，避免较慢的查询覆盖刚切换的结果。
pub fn run_async(work: impl FnOnce() + Send + 'static) {
    static QUEUE: LazyLock<DispatchRetained<DispatchQueue>> =
        LazyLock::new(|| DispatchQueue::new("app.airhandplus.login-item", None));
    QUEUE.exec_async(work);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    NotInstalled,
    Off,
    On,
    NeedsApproval,
}

pub fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    bundle_of(&exe.canonicalize().unwrap_or(exe))
}

pub fn state() -> Option<State> {
    let bundle = bundle()?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if !installed(&bundle, home.as_deref()) {
        return Some(State::NotInstalled);
    }
    Some(state_of(status()))
}

pub fn set(on: bool, interactive: bool) -> Result<State, String> {
    let before = state().ok_or("Airhand Plus isn't running from an app bundle")?;
    // 查一次就能决定做什么；只有实际登记 / 注销之后才需要再问系统。
    let after = match step(on, before) {
        Step::Nothing | Step::OpenSettings => before,
        Step::Register | Step::Unregister => {
            let svc = unsafe { SMAppService::mainAppService() };
            let result = if on {
                unsafe { svc.registerAndReturnError() }
            } else {
                unsafe { svc.unregisterAndReturnError() }
            };
            result.map_err(|e| failed(if on { "register" } else { "unregister" }, &e))?;
            state_of(unsafe { svc.status() })
        }
    };
    if interactive && on && after == State::NeedsApproval {
        open_settings();
    }
    Ok(after)
}

pub fn unregister() -> Result<(), String> {
    if bundle().is_none() {
        return Ok(());
    }
    let svc = unsafe { SMAppService::mainAppService() };
    if step(false, state_of(unsafe { svc.status() })) == Step::Unregister {
        unsafe { svc.unregisterAndReturnError() }.map_err(|e| failed("unregister", &e))?;
    }
    Ok(())
}

fn failed(what: &str, e: &objc2_foundation::NSError) -> String {
    format!(
        "can't {what} the login item: {} {} ({})",
        e.domain(),
        e.code(),
        e.localizedDescription()
    )
}

pub fn open_settings() {
    unsafe { SMAppService::openSystemSettingsLoginItems() };
}

fn status() -> SMAppServiceStatus {
    unsafe { SMAppService::mainAppService().status() }
}

fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let is_app = app
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("app"));
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app)
        .then(|| app.to_path_buf())
}

fn installed(bundle: &Path, home: Option<&Path>) -> bool {
    bundle.starts_with("/Applications")
        || home.is_some_and(|h| bundle.starts_with(h.join("Applications")))
}

fn state_of(status: SMAppServiceStatus) -> State {
    match status {
        SMAppServiceStatus::Enabled => State::On,
        SMAppServiceStatus::RequiresApproval => State::NeedsApproval,
        _ => State::Off,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Register,
    Unregister,
    OpenSettings,
    Nothing,
}

fn step(on: bool, state: State) -> Step {
    match (on, state) {
        (true, State::Off) => Step::Register,
        (true, State::NeedsApproval) => Step::OpenSettings,
        // 等用户允许的也要注销，不然用户之后在系统设置里一允许又打开了
        (false, State::On | State::NeedsApproval) => Step::Unregister,
        _ => Step::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_bundle() {
        let p = |s: &str| bundle_of(Path::new(s));
        assert_eq!(
            p("/Applications/Airhand Plus.app/Contents/MacOS/airhand-plus"),
            Some(PathBuf::from("/Applications/Airhand Plus.app"))
        );
        assert_eq!(p("/Users/me/airhand/target/release/airhand-plus"), None);
        assert_eq!(p("/Applications/Airhand Plus/Contents/MacOS/airhand-plus"), None);
        assert_eq!(p("/x/Airhand Plus.app/Contents/Resources/airhand-plus"), None);
        assert_eq!(p("airhand-plus"), None);
    }

    #[test]
    fn only_from_the_applications_folder() {
        let home = Some(Path::new("/Users/me"));
        assert!(installed(Path::new("/Applications/Airhand Plus.app"), home));
        assert!(installed(
            Path::new("/Applications/Tools/Airhand Plus.app"),
            home
        ));
        assert!(installed(
            Path::new("/Users/me/Applications/Airhand Plus.app"),
            home
        ));
        assert!(!installed(
            Path::new("/Users/me/Downloads/Airhand Plus.app"),
            home
        ));
        assert!(!installed(Path::new("/Volumes/Airhand Plus/Airhand Plus.app"), home));
        assert!(!installed(
            Path::new("/private/var/folders/ab/T/AppTranslocation/X/d/Airhand Plus.app"),
            home
        ));
        assert!(!installed(Path::new("/ApplicationsX/Airhand Plus.app"), home));
        assert!(!installed(
            Path::new("/Users/me/Applications/Airhand Plus.app"),
            None
        ));
    }

    #[test]
    fn steps() {
        use SMAppServiceStatus as S;
        let all = [
            S::NotRegistered,
            S::Enabled,
            S::RequiresApproval,
            S::NotFound,
        ];
        let states = all.map(state_of);
        assert_eq!(
            states,
            [State::Off, State::On, State::NeedsApproval, State::Off]
        );
        assert_eq!(
            states.map(|s| step(true, s)),
            [
                Step::Register,
                Step::Nothing,
                Step::OpenSettings,
                Step::Register
            ]
        );
        assert_eq!(
            states.map(|s| step(false, s)),
            [
                Step::Nothing,
                Step::Unregister,
                Step::Unregister,
                Step::Nothing
            ]
        );
        assert_eq!(step(true, State::NotInstalled), Step::Nothing);
        assert_eq!(step(false, State::NotInstalled), Step::Nothing);
    }
}
