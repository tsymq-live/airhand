import { invoke } from "@tauri-apps/api/core";
import { useLayoutEffect, useState } from "react";
import { api } from "../lib/api";
import { pageFullscreen, type ShortcutStatus } from "../lib/keyboard-lock";
import { OS } from "../lib/platform";
import type { RemoteSession } from "../lib/session";

// 只有 Windows 桌面版的 WebView2 能在保持原窗口大小的同时进入网页全屏并锁定键盘。
const MAC = api.kind === "desktop" && OS === "mac";
const WINDOWED = MAC || (api.kind === "desktop" && OS === "win");

/** 主窗口和每个独立窗口只管自己的画面。仅观看、等首帧、重连时不占用快捷键。 */
export function SystemShortcuts({ s, screen, fullscreen }: {
  s: RemoteSession; screen: HTMLElement; fullscreen: boolean;
}) {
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

  // RemoteInput gates the native hook on focus/blur, independently of WebView2
  // Keyboard Lock (which can be unavailable or empty if Escape stays local).
  const capture = mode !== "local" && (fullscreen || (mode === "focus" &&
    (status === "locked" || (OS === "win" && !!api.keyboardCapture))));
  useLayoutEffect(() => {
    if (!WINDOWED || MAC) return;
    s.setShortcutCapture(screen, capture);
    return () => s.setShortcutCapture(screen, false);
  }, [s, screen, capture]);

  return null;
}
