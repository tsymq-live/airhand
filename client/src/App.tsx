import { lazy, Suspense, useEffect, useRef } from "react";
import { AppLockOverlay } from "./components/AppLockOverlay";
import { AuthDialog } from "./components/AuthDialog";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { ConnectView } from "./components/ConnectView";
import { GridView } from "./components/GridView";
import { Popouts } from "./components/PopoutView";
import { SessionView } from "./components/SessionView";
import { TitleBar } from "./components/TitleBar";
import { WebUnsupported, webUnsupported } from "./components/WebUnsupported";
import {
  allowClose,
  applyFullscreen,
  handleConsoleShortcut,
  initAccount,
  initSettings,
  loadDevices,
  syncKeyboardLock,
} from "./lib/actions";
import { api } from "./lib/api";
import { supportedDecoders } from "./lib/codec";
import { setLang, useLang } from "./lib/i18n";
import { markPlatform } from "./lib/platform";
import { isDesktop, store, useStore } from "./lib/store";

markPlatform();

/** 远程终端的标签页（和 xterm.js 一起用到时才加载，见 lib/actions.ts 的 openTerminal） */
const TerminalView = lazy(() => import("./components/TerminalView").then((m) => ({ default: m.TerminalView })));

export function App() {
  // 语言切换时整个界面重新渲染
  useLang();
  // 网页版：不是安全页面（HTTPS / localhost）或浏览器太旧，没有视频解码可用
  const unsupported = webUnsupported();
  return unsupported ? <WebUnsupported reason={unsupported} /> : <Console />;
}

function Console() {
  const view = useStore((s) => s.view);
  const sessions = useStore((s) => s.sessions);
  const immersive = useStore((s) => s.immersive);
  const appLocked = useStore((s) => s.appLocked);
  const keyboardSettings = useStore((s) => s.settings?.keyboard);
  const appLockEnabled = useStore((s) => Boolean(s.settings?.security.appLockEnabled && s.settings?.security.hasLockPassword));
  const autoLockMinutes = useStore((s) => s.settings?.security.autoLockMinutes ?? 0);

  useEffect(() => {
    const unLang = api.onLangChanged(setLang);
    void api.appInfo().then((info) => {
      store.setApp(info);
      setLang(info.lang);
    });
    void api.serverStatus().then(store.setServer);
    // 自动更新（桌面版）：设置里显示，找到新版本时齿轮上有个小点
    const unUpdate = api.updates?.onChanged(store.setUpdate);
    void api.updates?.status().then(store.setUpdate);
    const unSettings = initSettings();
    // 本机编码显卡选择（桌面版）
    const unGpu = api.gpuSettings?.onChange(store.setGpu);
    void api.gpuSettings?.status().then(store.setGpu, () => {});
    void loadDevices();
    const unAccount = initAccount();
    void supportedDecoders().then(store.setDecoders);
    const unStatus = api.onServerStatus(store.setServer);
    const unOnline = api.onHostOnline(store.hostOnline);
    // 关闭窗口（标题栏的关闭按钮、任务栏、Alt+F4、macOS 的红灯）：有会话时先确认
    const unClose = api.frame?.onCloseRequested(allowClose);
    const onKey = (e: KeyboardEvent) => {
      if (store.get().appLocked) return;
      // 屏蔽 WebView 自带的刷新/查找/打印等快捷键，避免误触
      if (e.key === "F5" || ((e.ctrlKey || e.metaKey) && ["r", "p", "f", "g", "j", "u"].includes(e.key.toLowerCase()))) {
        e.preventDefault();
      } else if (handleConsoleShortcut(e, false)) {
        e.preventDefault();
      }
    };
    window.addEventListener("keydown", onKey);
    const noMenu = (e: MouseEvent) => {
      if (!(e.target instanceof HTMLInputElement)) e.preventDefault();
    };
    window.addEventListener("contextmenu", noMenu);
    // 网页版：关闭或刷新标签页会断开所有会话，先让浏览器确认一下
    const confirmLeave = (e: BeforeUnloadEvent) => {
      if (api.kind === "web" && store.get().sessions.length > 0) e.preventDefault();
    };
    window.addEventListener("beforeunload", confirmLeave);
    // 全屏被系统退出（长按 Esc、系统快捷键……）时同步状态
    const exitImmersive = () => {
      if (store.get().immersive) store.setImmersive(false);
    };
    const onFullscreenChange = () => {
      if (!document.fullscreenElement) exitImmersive();
    };
    document.addEventListener("fullscreenchange", onFullscreenChange);
    const unWinFs = api.onWindowFullscreenExit(exitImmersive);
    return () => {
      unSettings();
      unAccount();
      unStatus();
      unOnline();
      unLang();
      unUpdate?.();
      unGpu?.();
      unClose?.();
      unWinFs();
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("contextmenu", noMenu);
      window.removeEventListener("beforeunload", confirmLeave);
      document.removeEventListener("fullscreenchange", onFullscreenChange);
    };
  }, []);

  // 退出沉浸模式（包括关掉了全屏中的会话、切到了别的页面）时，窗口也退出全屏
  const wasImmersive = useRef(immersive);
  useEffect(() => {
    if (wasImmersive.current && !immersive) void applyFullscreen(false);
    wasImmersive.current = immersive;
  }, [immersive]);

  useEffect(() => {
    if (immersive) void syncKeyboardLock(true);
  }, [immersive, keyboardSettings]);

  // 无操作自动锁屏计时器（capture 监听确保远程控制画面的操作也会刷新空闲时间）
  useEffect(() => {
    if (!appLockEnabled || autoLockMinutes <= 0 || appLocked) return;
    const ms = autoLockMinutes * 60_000;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const reset = () => {
      clearTimeout(timer);
      timer = setTimeout(() => store.setAppLocked(true), ms);
    };
    reset();
    const events = ["pointerdown", "keydown", "wheel", "mousemove"] as const;
    for (const ev of events) window.addEventListener(ev, reset, { passive: true, capture: true });
    return () => {
      clearTimeout(timer);
      for (const ev of events) window.removeEventListener(ev, reset, true);
    };
  }, [appLockEnabled, autoLockMinutes, appLocked]);

  const active = sessions.find((s) => s.id === view);
  const homeOnly = !immersive && !active && !(view === "grid" && sessions.some(isDesktop)) && sessions.length === 0;

  return (
    <div className={`app ${immersive ? "immersive" : ""} ${homeOnly ? "home-only" : ""}`}>
      {!immersive && !homeOnly && <TitleBar />}
      <main className="main">
        {view === "grid" && sessions.some(isDesktop) ? (
          <GridView />
        ) : active?.kind === "terminal" ? (
          <Suspense fallback={null}>
            <TerminalView key={active.id} s={active} />
          </Suspense>
        ) : active ? (
          <SessionView key={active.id} s={active} />
        ) : (
          <ConnectView integratedChrome={homeOnly} />
        )}
      </main>
      <ConfirmDialog />
      <AuthDialog />
      <AppLockOverlay />
      {/* 放在单独窗口里的显示器：界面渲染到那些窗口里（portal） */}
      <Popouts />
    </div>
  );
}
