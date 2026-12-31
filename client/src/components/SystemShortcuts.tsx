import { runHostSettingsAction } from "../lib/actions";
import { invoke } from "@tauri-apps/api/core";
import { useLayoutEffect, useState } from "react";
import { api } from "../lib/api";
import { useT } from "../lib/i18n";
import { pageFullscreen, SHORTCUT_MODES, type ShortcutStatus } from "../lib/keyboard-lock";
import { OS } from "../lib/platform";
import type { RemoteSession } from "../lib/session";
import { IconKeyboard, IconWarn } from "./Icons";

// 只有 Windows 桌面版的 WebView2 能在保持原窗口大小的同时进入网页全屏并锁定键盘。
const MAC = api.kind === "desktop" && OS === "mac";
const WINDOWED = MAC || (api.kind === "desktop" && OS === "win");

export function ShortcutPicker({ s, onClose }: { s: RemoteSession; onClose: () => void }) {
  const t = useT();
  if (!WINDOWED || s.hostPlatform === "ios") return null;
  return (
    <>
      <div className="dd-sep" />
      <fieldset className="shortcut-modes" aria-describedby="shortcut-hint">
        <legend className="pop-title">{t("shortcuts.title")}</legend>
        {SHORTCUT_MODES.map((mode) => (
          <label key={mode} className="dd-item toggle">
            {t(`shortcuts.${mode}`)}
            <input type="radio" name="shortcuts" value={mode} checked={s.shortcutMode === mode}
              onChange={() => { s.setShortcutMode(mode); onClose(); requestAnimationFrame(()=>s.focus()); }} />
          </label>
        ))}
        <div id="shortcut-hint" className="dd-foot muted small">{t("shortcuts.hint")}</div>
        {MAC && s.shortcutMode !== "local" && <button className="dd-item" type="button"
          onClick={()=>void runHostSettingsAction("openPermissionInput").catch(()=>{})}>打开 macOS 辅助功能权限设置</button>}
      </fieldset>
    </>
  );
}

/** 主窗口和每个独立窗口只管自己的画面。仅观看、等首帧、重连时不占用快捷键。 */
export function SystemShortcuts({ s, screen, fullscreen }: {
  s: RemoteSession; screen: HTMLElement; fullscreen: boolean;
}) {
  const t = useT();
  const [status, setStatus] = useState<ShortcutStatus>("off");
  const mode = !s.canCaptureKeyboard ? "local" : WINDOWED ? s.shortcutMode : "fullscreen";
  useLayoutEffect(() => {
    setStatus("off");
    if (!MAC) return pageFullscreen(screen.ownerDocument).bind(screen, mode, setStatus);
    if (mode === "local" || (mode === "fullscreen" && !fullscreen)) return;
    const doc = screen.ownerDocument, win = doc.defaultView!;
    const label = screen === s.screen ? null : win.location.hash.slice(1);
    const events = new AbortController();
    const opts = { signal: events.signal };
    let seq = 0, paused = false;
    const update = (active: boolean) => {
      const id = ++seq;
      void invoke<boolean>("mac_shortcuts", { active, label }).catch(() => false).then(ok => {
        if (seq === id && !events.signal.aborted) setStatus(!active ? "off" : ok ? "locked" : "failed");
      });
    };
    const sync = () => update(!paused && !doc.hidden && doc.hasFocus() && screen.contains(doc.activeElement));
    const release = () => update(false);
    screen.addEventListener("focusin", sync, opts);
    screen.addEventListener("focusout", release, opts);
    screen.addEventListener("pointerdown", () => { paused = false; queueMicrotask(sync); }, opts);
    win.addEventListener("keydown", e => {
      if (e.key === "Escape" && !e.metaKey && !e.altKey && !e.ctrlKey) { paused = true; release(); }
    }, opts);
    win.addEventListener("focus", sync, opts);
    win.addEventListener("blur", release, opts);
    win.addEventListener("pagehide", release, opts);
    doc.addEventListener("visibilitychange", sync, opts);
    sync();
    return () => { events.abort(); release(); };
  }, [screen, mode, s, fullscreen]);

  // WebView2 长按 Esc 释放键盘锁时画布仍可保持焦点，原生钩子也需要解除。
  useLayoutEffect(() => {
    if (screen !== s.screen) return;
    s.mainImmersive = fullscreen;
    return () => { s.mainImmersive = false; };
  }, [s, screen, fullscreen]);

  // WebView2 can reject Keyboard Lock while the native foreground hook is available.
  // Keep "off" distinct from "failed" so Escape and blur still release capture.
  const capture = mode !== "local" && (fullscreen || (mode === "focus" &&
    (status === "locked" || (status === "failed" && OS === "win" && !!api.keyboardCapture))));
  useLayoutEffect(() => {
    if (!WINDOWED || MAC) return;
    s.setShortcutCapture(screen, capture);
    return () => s.setShortcutCapture(screen, false);
  }, [s, screen, capture]);

  if ((!MAC && fullscreen) || mode === "local" || status === "off") return null;
  return status === "locked" ? (
    <span className="badge" role="status" data-tooltip={t("shortcuts.hint")}><IconKeyboard size={15} />{t("shortcuts.locked")}</span>
  ) : (
    <span className="badge warn" role="status"><IconWarn size={15} />{t("shortcuts.failed")}</span>
  );
}
