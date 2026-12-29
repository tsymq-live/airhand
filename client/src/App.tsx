import { lazy, Suspense, useEffect, useRef } from "react";
import { AppLockOverlay } from "./components/AppLockOverlay";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { ConnectView } from "./components/ConnectView";
import { NewTabView } from "./components/NewTabView";
import { TitleBar } from "./components/TitleBar";
import { WebUnsupported, webUnsupported } from "./components/WebUnsupported";
import {
  allowClose,
  applyFullscreen,
  applySyncedDevices,
  ensureDecodersReady,
  handleConsoleShortcut,
  initAccount,
  initSettings,
  isFullscreenBusy,
  isFullscreenTransitioning,
  loadDevices,
  lockApp,
  openRemoteRequest,
  refreshCloudDevicesIfStale,
  refreshSettings,
  refreshKeyboardLock,
  refreshTicketUnreadIfStale,
} from "./lib/actions";
import { api } from "./lib/api";
import { registerNativeDecoders } from "./lib/codec";
import { setLang, useLang } from "./lib/i18n";
import { IS_REMOTE_WINDOW, SESSION_TOOL, markPlatform } from "./lib/platform";
import { isDesktop, store, useStore } from "./lib/store";
import { watchVisibility } from "./lib/visibility";

markPlatform();

const AuthDialog = lazy(() => import("./components/AuthDialog").then((m) => ({ default: m.AuthDialog })));
const GridView = lazy(() => import("./components/GridView").then((m) => ({ default: m.GridView })));
const LogViewerModal = lazy(() => import("./components/LogViewerModal").then((m) => ({ default: m.LogViewerModal })));
const Popouts = lazy(() => import("./components/PopoutView").then((m) => ({ default: m.Popouts })));
const SessionView = lazy(() => import("./components/SessionView").then((m) => ({ default: m.SessionView })));
const TerminalView = lazy(() => import("./components/TerminalView").then((m) => ({ default: m.TerminalView })));

export function App() {
  useLang();
  const unsupported = webUnsupported();
  return unsupported ? <WebUnsupported reason={unsupported} /> : <Console />;
}

function Console() {
  const view = useStore((s) => s.view);
  const draft = useStore((s) => s.draft);
  const sessions = useStore((s) => s.sessions);
  const immersive = useStore((s) => s.immersive);
  const appLocked = useStore((s) => s.appLocked);
  const logViewerOpen = useStore((s) => s.logViewerOpen);
  const keyboardSettings = useStore((s) => s.settings?.keyboard);
  const serverState = useStore((s) => s.server.state);
  const hasHostCode = useStore((s) => Boolean(s.settings?.host.code));
  const appLockEnabled = useStore((s) => Boolean(s.settings?.security.appLockEnabled && s.settings?.security.hasLockPassword));
  const autoLockMinutes = useStore((s) => s.settings?.security.autoLockMinutes ?? 0);
  const showAuthDialog = useStore((s) =>
    Boolean(s.authModal) || Boolean(s.account?.pendingTicket && !(s.account?.signedIn && s.account?.user)),
  );
  const toolStarted = useRef(false);
  const showLogViewer = logViewerOpen && !appLocked && Boolean(api.logs);

  useEffect(() => {
    const unVisibility = watchVisibility(document, store.setConsoleHidden, api.frame?.visibilityWindow());
    const unLang = api.onLangChanged(setLang);
    void api.appInfo().then((info) => {
      store.setApp(info);
      setLang(info.lang);
      if (!SESSION_TOOL && info.nativeDecoders?.length) {
        registerNativeDecoders(info.nativeDecoders);
        void ensureDecodersReady().then(() => {
          store.setDecoders(registerNativeDecoders(info.nativeDecoders ?? []));
        });
      }
    }).catch(() => {});
    void api.serverStatus().then(store.setServer).catch(() => {});
    const unUpdate = api.updates?.onChanged(store.setUpdate);
    void api.updates?.status().then(store.setUpdate).catch(() => {});
    const unSettings = initSettings();
    const unGpu = api.gpuSettings?.onChange(store.setGpu);
    void api.gpuSettings?.status().then(store.setGpu, () => {});
    void loadDevices();
    const unAccount = initAccount();
    if (!SESSION_TOOL && !api.remoteWindow) void ensureDecodersReady();
    const unStatus = api.onServerStatus(store.setServer);
    const unOnline = api.onHostOnline(store.hostOnline);
    const unClose = SESSION_TOOL !== "ports" && (IS_REMOTE_WINDOW || !api.remoteWindow)
      ? api.frame?.onCloseRequested(allowClose)
      : undefined;
    const unDevices = api.remoteWindow?.onDevicesChanged(applySyncedDevices);
    let unRemoteOpen: (() => void) | undefined;
    let unMainNav: (() => void) | undefined;
    let unMainVis: (() => void) | undefined;
    let mainReadyTimer: ReturnType<typeof setTimeout> | undefined;
    if (SESSION_TOOL && api.remoteWindow) {
      // Each native tool window has one request, consumed once even under StrictMode.
      if (!toolStarted.current) {
        toolStarted.current = true;
        void api.remoteWindow.ready().then(([req]) => {
          if (req?.opts?.tool === SESSION_TOOL) void openRemoteRequest(req);
          else void api.frame?.destroy();
        });
      }
    } else if (IS_REMOTE_WINDOW && api.remoteWindow) {
      const ready = ensureDecodersReady();
      unRemoteOpen = api.remoteWindow.onOpen((req) => {
        void ready.then(() => openRemoteRequest(req));
      });
      void api.remoteWindow.ready().then((queued) => {
        void ready.then(() => {
          if (queued.length === 0 && store.get().sessions.length === 0) {
            store.newTab();
            return;
          }
          for (const req of queued) void openRemoteRequest(req);
        });
      });
    } else if (api.remoteWindow) {
      unMainNav = api.remoteWindow.onMainNavigate((tab) => store.setHomeTab(tab));
      void api.remoteWindow.takeMainTab().then((tab) => {
        if (tab) store.setHomeTab(tab);
      });
      unMainVis = api.remoteWindow.onMainVisibility?.((visible) => {
        if (visible) {
          void refreshSettings();
          if (!store.get().appLocked) {
            void refreshCloudDevicesIfStale(5000);
            void refreshTicketUnreadIfStale(15000);
          }
        }
      });
      void document.body.offsetHeight;
      mainReadyTimer = setTimeout(() => {
        mainReadyTimer = undefined;
        void api.remoteWindow?.mainReady?.().catch(() => {});
        void ensureDecodersReady();
      }, 0);
    }
    const onFocusRefresh = () => {
      if (!store.get().appLocked) {
        void refreshCloudDevicesIfStale(5000);
        void refreshTicketUnreadIfStale(15000);
      }
    };
    const onVisibilityRefresh = () => {
      if (document.visibilityState === "visible" && !store.get().appLocked) {
        void refreshCloudDevicesIfStale(5000);
        void refreshTicketUnreadIfStale(15000);
      }
    };
    window.addEventListener("focus", onFocusRefresh);
    document.addEventListener("visibilitychange", onVisibilityRefresh);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "F5" || ((e.ctrlKey || e.metaKey) && ["r", "p", "f", "g", "j", "u"].includes(e.key.toLowerCase()))) {
        e.preventDefault();
        return;
      }
      if (store.get().appLocked) return;
      if (SESSION_TOOL) return;
      if (handleConsoleShortcut(e, false)) {
        e.preventDefault();
      }
    };
    window.addEventListener("keydown", onKey);
    const noMenu = (e: MouseEvent) => {
      if (!(e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement)) e.preventDefault();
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
      if (!document.fullscreenElement && !isFullscreenBusy()) exitImmersive();
    };
    document.addEventListener("fullscreenchange", onFullscreenChange);
    const unWinFs = api.onWindowFullscreenExit(() => {
      if (!isFullscreenTransitioning()) exitImmersive();
    });
    return () => {
      if (mainReadyTimer !== undefined) clearTimeout(mainReadyTimer);
      unSettings();
      unAccount();
      unStatus();
      unOnline();
      unLang();
      unUpdate?.();
      unGpu?.();
      unClose?.();
      unDevices?.();
      unRemoteOpen?.();
      unMainNav?.();
      unMainVis?.();
      unWinFs();
      unVisibility();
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
    refreshKeyboardLock();
  }, [keyboardSettings]);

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
  const hasDesktop = sessions.some(isDesktop);

  if (IS_REMOTE_WINDOW) {
    return (
      <div className={`app remote-window ${immersive ? "immersive" : ""}`}>
        {!SESSION_TOOL && !immersive && <TitleBar maximizable />}
        <main className="main">
          {view === "grid" && hasDesktop ? (
            <Suspense fallback={null}>
              <GridView />
            </Suspense>
          ) : active?.kind === "terminal" ? (
            <Suspense fallback={null}>
              <TerminalView key={active.id} s={active} />
            </Suspense>
          ) : active ? (
            <Suspense fallback={null}>
              <SessionView key={active.id} s={active} />
            </Suspense>
          ) : view === "new" && draft ? (
            <NewTabView />
          ) : (
            <div className="stage">
              <div className="stage-overlay">
                <div className="overlay-card">
                  <span className="spinner large" />
                </div>
              </div>
            </div>
          )}
        </main>
        <ConfirmDialog />
        {showAuthDialog && (
          <Suspense fallback={null}>
            <AuthDialog />
          </Suspense>
        )}
        <AppLockOverlay />
        {!SESSION_TOOL && hasDesktop && (
          <Suspense fallback={null}>
            <Popouts />
          </Suspense>
        )}
      </div>
    );
  }

  const homeOnly = !immersive && !active && !(view === "grid" && hasDesktop) && sessions.length === 0;
  const showQuickNewTab = !homeOnly && !active && !(view === "grid" && hasDesktop) && view === "new" && Boolean(draft && !draft.fullHome);

  return (
    <div className={`app ${immersive ? "immersive" : ""} ${homeOnly ? "home-only" : ""}`}>
      {!immersive && !homeOnly && <TitleBar />}
      <main className="main">
        {view === "grid" && hasDesktop ? (
          <Suspense fallback={null}>
            <GridView />
          </Suspense>
        ) : active?.kind === "terminal" ? (
          <Suspense fallback={null}>
            <TerminalView key={active.id} s={active} />
          </Suspense>
        ) : active ? (
          <Suspense fallback={null}>
            <SessionView key={active.id} s={active} />
          </Suspense>
        ) : showQuickNewTab ? (
          <NewTabView />
        ) : (
          <ConnectView integratedChrome={homeOnly} />
        )}
      </main>
      <ConfirmDialog />
      {showAuthDialog && (
        <Suspense fallback={null}>
          <AuthDialog />
        </Suspense>
      )}
      {showLogViewer && (
        <Suspense fallback={null}>
          <LogViewerModal />
        </Suspense>
      )}
      <AppLockOverlay />
      {!SESSION_TOOL && hasDesktop && (
        <Suspense fallback={null}>
          <Popouts />
        </Suspense>
      )}
    </div>
  );
}
