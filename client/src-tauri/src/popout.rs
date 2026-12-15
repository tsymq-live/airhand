use tauri::webview::{Color, NewWindowFeatures, NewWindowResponse};
use tauri::{
    AppHandle, Manager, Monitor, PhysicalPosition, PhysicalSize, Url, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};
use tracing::warn;

const PREFIX: &str = "popout-";
const SHARE: f64 = 0.8;
const MAX_POPOUTS: usize = 16;

pub fn on_new_window(
    app: &AppHandle,
    url: Url,
    features: NewWindowFeatures,
) -> NewWindowResponse<tauri::Wry> {
    let Some(label) = label_of(&url) else {
        warn!(%url, "refusing to open a window");
        return NewWindowResponse::Deny;
    };
    if app.get_webview_window(&label).is_some() {
        warn!(label, "popout window already exists");
        return NewWindowResponse::Deny;
    }
    let open_popouts = app
        .webview_windows()
        .keys()
        .filter(|k| k.starts_with(PREFIX))
        .count();
    if open_popouts >= MAX_POPOUTS {
        warn!(count = open_popouts, "too many popout windows open");
        return NewWindowResponse::Deny;
    }
    let application = label.starts_with("popout-app-");
    let size = features.size().filter(|_| application);
    let (min_w, min_h) = if application {
        (260., 160.)
    } else {
        (480., 300.)
    };
    let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(blank()))
        .window_features(features)
        .title("Airhand Plus")
        .min_inner_size(min_w, min_h)
        .visible(false)
        .disable_drag_drop_handler()
        .background_color(Color(5, 6, 10, 255))
        .theme(Some(tauri::Theme::Dark))
        .on_document_title_changed(|window, title| {
            let _ = window.set_title(&title);
        });
    #[cfg(windows)]
    let builder = builder.incognito(true);
    match builder.build() {
        Ok(window) => {
            place(app, &window, size);
            let _ = window.show();
            let _ = window.set_focus();
            NewWindowResponse::Create { window }
        }
        Err(e) => {
            warn!("can't open a popout window: {e}");
            NewWindowResponse::Deny
        }
    }
}

fn blank() -> Url {
    Url::parse("about:blank").expect("about:blank is a valid URL")
}

fn label_of(url: &Url) -> Option<String> {
    if url.scheme() != "about" || url.path() != "blank" {
        return None;
    }
    let label = url.fragment()?;
    let rest = label.strip_prefix(PREFIX)?;
    let ok = !rest.is_empty()
        && label.len() <= 64
        && rest
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then(|| label.to_owned())
}

pub fn window(app: &AppHandle, label: &str) -> Option<WebviewWindow> {
    if !label.starts_with(PREFIX) {
        return None;
    }
    app.get_webview_window(label)
}

pub fn close_all(app: &AppHandle) {
    for (label, window) in app.webview_windows() {
        if label.starts_with(PREFIX) {
            let _ = window.destroy();
        }
    }
}

fn place(app: &AppHandle, window: &WebviewWindow, size: Option<tauri::LogicalSize<f64>>) {
    let monitors = window.available_monitors().unwrap_or_default();
    let console = app
        .get_webview_window(crate::REMOTE)
        .or_else(|| app.get_webview_window(crate::CONSOLE))
        .and_then(|c| c.current_monitor().ok().flatten());
    let taken: Vec<Monitor> = app
        .webview_windows()
        .into_iter()
        .filter(|(label, _)| label.starts_with(PREFIX) && label != window.label())
        .filter_map(|(_, w)| w.current_monitor().ok().flatten())
        .collect();
    let same = |a: &Monitor, b: &Monitor| a.position() == b.position() && a.size() == b.size();
    let not_console = |m: &&Monitor| console.as_ref().is_none_or(|c| !same(m, c));
    let target = monitors
        .iter()
        .filter(not_console)
        .find(|m| !taken.iter().any(|t| same(m, t)))
        .or_else(|| monitors.iter().find(not_console))
        .or(console.as_ref());
    let Some(target) = target else {
        return;
    };
    let area = target.work_area();
    let (w, h) = match size {
        Some(s) if s.width > 0. && s.height > 0. => {
            let scale = target
                .scale_factor()
                .min(f64::from(area.size.width) * 0.9 / s.width)
                .min(f64::from(area.size.height) * 0.85 / s.height);
            (
                (s.width * scale).round() as u32,
                (s.height * scale).round() as u32,
            )
        }
        _ => (
            (f64::from(area.size.width) * SHARE).round() as u32,
            (f64::from(area.size.height) * SHARE).round() as u32,
        ),
    };
    let x = area
        .position
        .x
        .saturating_add((area.size.width.saturating_sub(w) / 2) as i32);
    let y = area
        .position
        .y
        .saturating_add((area.size.height.saturating_sub(h) / 2) as i32);
    let _ = window.set_position(PhysicalPosition::new(x, y));
    let _ = window.set_size(PhysicalSize::new(w, h));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_popout_labels_are_accepted() {
        let label = |s: &str| label_of(&Url::parse(s).unwrap());
        assert_eq!(
            label("about:blank#popout-k2x9-3").as_deref(),
            Some("popout-k2x9-3")
        );
        assert_eq!(label("about:blank"), None);
        assert_eq!(label("about:blank#popout-"), None);
        assert_eq!(label("about:blank#main"), None);
        assert_eq!(label("about:blank#popout-A"), None);
        assert_eq!(label("about:blank#popout-a/b"), None);
        assert_eq!(label("https://example.com/#popout-a"), None);
        assert_eq!(
            label(&format!("about:blank#popout-{}", "a".repeat(64))),
            None
        );
    }
}
