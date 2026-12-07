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
  lockApp,
  refreshCloudDevicesIfStale,
  refreshSettings,
  syncKeyboardLock,
} from "./lib/actions";
import { api } from "./lib/api";
import { getMatchedProfiles, supportedDecoders } from "./lib/codec";
import { setLang, useLang } from "./lib/i18n";
import { markPlatform } from "./lib/platform";
import { isDesktop, store, useStore } from "./lib/store";

markPlatform();

const TerminalView = lazy(() => import("./components/TerminalView").then((m) => ({ default: m.TerminalView })));

export function App() {
  useLang();
  const unsupported = webUnsupported();
  return unsupported ? <WebUnsupported reason={unsupported} /> : <Console />;
}

function Console() {
  const view = useStore((s) => s.view);
  const sessions = useStore((s) => s.sessions);
  const immersive = useStore((s) => s.immersive);
  const appLocked = useStore((s) => s.appLocked);
  const keyboardSettings = useStore((s) => s.settings?.keyboard);
  const serverState = useStore((s) => s.server.state);
  const hasHostCode = useStore((s) => Boolean(s.settings?.host.code));
  const appLockEnabled = useStore((s) => Boolean(s.settings?.security.appLockEnabled && s.settings?.security.hasLockPassword));
  const autoLockMinutes = useStore((s) => s.settings?.security.autoLockMinutes ?? 0);

  useEffect(() => {
    const unLang = api.onLangChanged(setLang);
    void api.appInfo().then((info) => {
      store.setApp(info);
      setLang(info.lang);
    }).catch(() => {});
    void api.serverStatus().then(store.setServer).catch(() => {});
    const unUpdate = api.updates?.onChanged(store.setUpdate);
    void api.updates?.status().then(store.setUpdate).catch(() => {});
    const unSettings = initSettings();
    const unGpu = api.gpuSettings?.onChange(store.setGpu);
    void api.gpuSettings?.status().then(store.setGpu, () => {});
    void loadDevices();
    const unAccount = initAccount();
    void supportedDecoders().then((decoders) => {
      store.setDecoders(decoders);
      api.setDecoderProfiles?.(getMatchedProfiles());
    }).catch(() => {});
    const unStatus = api.onServerStatus(store.setServer);
    const unOnline = api.onHostOnline(store.hostOnline);
    const unClose = api.frame?.onCloseRequested(allowClose);
    const onFocusRefresh = () => {
      void refreshCloudDevicesIfStale(5000);
    };
    const onVisibilityRefresh = () => {
      if (document.visibilityState === "visible") void refreshCloudDevicesIfStale(5000);
    };
    window.addEventListener("focus", onFocusRefresh);
    document.addEventListener("visibilitychange", onVisibilityRefresh);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "F5" || ((e.ctrlKey || e.metaKey) && ["r", "p", "f", "g", "j", "u"].includes(e.key.toLowerCase()))) {
        e.preventDefault();
        return;
      }
      if (store.get().appLocked) return;
      if (handleConsoleShortcut(e, false)) {
        e.preventDefault();
      }
    };
    window.addEventListener("keydown", onKey);
    const noMenu = (e: MouseEvent) => {
      if (!(e.target instanceof HTMLInputElement)) e.preventDefault();
    };
    window.addEventListener("contextmenu", noMenu);
    const confirmLeave = (e: BeforeUnloadEvent) => {
      if (api.kind === "web" && store.get().sessions.length > 0) e.preventDefault();
    };
    window.addEventListener("beforeunload", confirmLeave);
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
      window.removeEventListener("focus", onFocusRefresh);
      document.removeEventListener("visibilitychange", onVisibilityRefresh);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("contextmenu", noMenu);
      window.removeEventListener("beforeunload", confirmLeave);
      document.removeEventListener("fullscreenchange", onFullscreenChange);
    };
  }, []);

  useEffect(() => {
    if (api.kind !== "web" && serverState === "connected" && !hasHostCode) {
      void refreshSettings();
    }
  }, [serverState, hasHostCode]);

  const wasImmersive = useRef(immersive);
  useEffect(() => {
    if (wasImmersive.current && !immersive) void applyFullscreen(false);
    wasImmersive.current = immersive;
  }, [immersive]);

  useEffect(() => {
    if (immersive) void syncKeyboardLock(true);
  }, [immersive, keyboardSettings]);

  useEffect(() => {
    if (!appLockEnabled || autoLockMinutes <= 0 || appLocked) return;
    const ms = autoLockMinutes * 60_000;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const reset = () => {
      clearTimeout(timer);
      timer = setTimeout(() => lockApp(), ms);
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
      <Popouts />
    </div>
  );
}
