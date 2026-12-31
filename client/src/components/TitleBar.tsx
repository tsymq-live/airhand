import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { createPortal } from "react-dom";
import { api } from "../lib/api";
import { MAX_VIRTUAL_SESSIONS_PER_HOST, closeTab, fmtCode, lockApp, openVirtualScreen } from "../lib/actions";
import { useT } from "../lib/i18n";
import { sessionStateText } from "../lib/messages";
import { IS_REMOTE_WINDOW, NATIVE_WINDOW_BUTTONS, OS } from "../lib/platform";
import { isDesktop, showGrid, store, useSession, useSessionBadge, useSessionTitle, useStore, type Session } from "../lib/store";
import { AccountButton } from "./AccountMenu";
import { ServerIndicator, SettingsButton } from "./AppMenu";
import {
  DeviceOsIcon, IconAppWindow, IconClose, IconEyeActive, IconGrid, IconLock, IconMonitor, IconMonitorPlus, IconPlus, IconPopOut, IconPopIn,
  IconRefresh, IconTerminal, IconWarn, IconWinClose, IconWinMaximize, IconWinMinimize, IconWinRestore,
} from "./Icons";
import remoteIcon from "../assets/remote-window.png";
import { Logo } from "./Logo";

const moving = new Set<string>();
async function moveTab(s: Extract<Session, { popOut: unknown }>) {
  if (!api.remoteWindow?.move) {
    s.popOut(s.shown[0], true);
    return;
  }
  if (moving.has(s.id)) return;
  moving.add(s.id);
  try {
    const moved = await api.remoteWindow.move({
      kind: "desktop", code: s.code, settings: s.settings,
      opts: { hostKey: s.hostKey, resume: s.resumeToken, name: s.hostName, viewOnly: s.viewOnly,
        application: s.application, shortcutTitle: s.appWindow?.title, overrideQuality: true, playSound: s.audioEnabled },
    });
    if (moved && store.get().sessions.includes(s)) closeTab(s.id);
  } catch (error) {
    console.warn("Could not move remote session", error);
  } finally {
    moving.delete(s.id);
  }
}

const DRAG_THRESHOLD = 4;
const BUSY = new Set(["connecting", "reconnecting"]);
const keepFocus = (e: React.MouseEvent) => e.preventDefault();
const middleClickCloses = (view: string) => ({
  onMouseDown: keepFocus,
  onAuxClick: (e: React.MouseEvent) => { if (e.button === 1) closeTab(view); },
});

export function BeingControlledBadge() {
  const t = useT();
  const activeControllers = useStore((s) => s.settings?.host.activeControllers ?? 0);
  if (api.kind === "web" || activeControllers <= 0) return null;
  return (
    <button
      type="button"
      className="controlled-ind"
      data-tooltip={t("host.beingControlledTip", { n: activeControllers })}
      onMouseDown={keepFocus}
      onClick={() => (IS_REMOTE_WINDOW && api.remoteWindow ? void api.remoteWindow.focusMain("assist") : store.openAssist())}
    >
      <span className="dot" />
      <span>
        {activeControllers > 1
          ? t("host.beingControlledCount", { n: activeControllers })
          : t("host.beingControlled")}
      </span>
    </button>
  );
}

export function TitleBar({ maximizable = false }: { maximizable?: boolean }) {
  const t = useT();
  const canLock = useStore((s) => Boolean(s.settings?.security.appLockEnabled && s.settings?.security.hasLockPassword));
  return (
    <header className={`titlebar ${NATIVE_WINDOW_BUTTONS ? "native-buttons" : ""}`} data-tauri-drag-region="deep">
      {!NATIVE_WINDOW_BUTTONS && (
        <div className="brand" aria-hidden>
          {IS_REMOTE_WINDOW && OS === "win" ? (
            <img src={remoteIcon} alt="" width={20} height={20} draggable={false} />
          ) : <Logo size={20} />}
        </div>
      )}
      <TabStrip />
      <div className="title-actions">
        <BeingControlledBadge />
        {!IS_REMOTE_WINDOW && <><ServerIndicator /><AccountButton /></>}
        {canLock && (
          <button type="button" className="title-btn" data-tooltip={t("settings.security.lockNow")} aria-label={t("settings.security.lockNow")} onMouseDown={keepFocus} onClick={lockApp}>
            <IconLock size={15} />
          </button>
        )}
        <SettingsButton />
      </div>
      {api.frame && !NATIVE_WINDOW_BUTTONS && <WindowButtons maximizable={maximizable} />}
    </header>
  );
}

function TabStrip() {
  const t = useT();
  const sessions = useStore((s) => s.sessions);
  const view = useStore((s) => s.view);
  const draft = useStore((s) => s.draft);
  const grid = useStore(showGrid);
  const strip = useRef<HTMLDivElement>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number; sessionId: string } | null>(null);
  const ctxSession = ctxMenu ? sessions.find((x) => x.id === ctxMenu.sessionId) ?? null : null;

  useEffect(() => () => dragCleanupRef.current?.(), []);

  useEffect(() => {
    const el = strip.current!;
    const wheel = (e: WheelEvent) => {
      if (el.scrollWidth <= el.clientWidth || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
      e.preventDefault();
      el.scrollLeft += e.deltaY;
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, []);
  useEffect(() => {
    strip.current?.querySelector(".tab.active")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [view, sessions.length]);

  const press = (e: ReactPointerEvent<HTMLElement>, id: string) => {
    if (e.button !== 0) return;
    dragCleanupRef.current?.();
    store.setView(id);
    const el = e.currentTarget;
    let startX = e.clientX, dragging = false;
    const move = (ev: PointerEvent) => {
      let dx = ev.clientX - startX;
      if (!dragging) {
        if (Math.abs(dx) < DRAG_THRESHOLD) return;
        dragging = true;
        el.classList.add("dragging");
      }
      const tabs = [...el.parentElement!.querySelectorAll<HTMLElement>(".tab[data-session]")];
      const i = tabs.indexOf(el), next = tabs[i + 1], prev = tabs[i - 1];
      if (next) {
        const shift = next.offsetLeft + next.offsetWidth - (el.offsetLeft + el.offsetWidth);
        if (dx > shift / 2) { store.move(id, i + 1); startX += shift; dx -= shift; }
      }
      if (prev) {
        const shift = el.offsetLeft - prev.offsetLeft;
        if (dx < -shift / 2) { store.move(id, i - 1); startX -= shift; dx += shift; }
      }
      const min = tabs[0].offsetLeft - el.offsetLeft;
      const max = tabs[tabs.length - 1].offsetLeft + tabs[tabs.length - 1].offsetWidth - (el.offsetLeft + el.offsetWidth);
      el.style.transform = `translateX(${Math.max(min, Math.min(max, dx))}px)`;
    };
    const cleanup = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      el.style.transform = "";
      el.classList.remove("dragging");
      if (dragCleanupRef.current === cleanup) dragCleanupRef.current = null;
    };
    const up = (event: PointerEvent) => {
      const s = sessions.find(item => item.id === id);
      const detach = event.clientY > el.getBoundingClientRect().bottom + 48;
      cleanup();
      if (detach && s && isDesktop(s) && !s.application && s.shown.length === 1) {
        void moveTab(s);
      }
    };
    dragCleanupRef.current = cleanup;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  return (
    <div className="tabstrip" ref={strip} role="tablist">
      {grid && (
        <div role="tab" aria-selected={view === "grid"} className={`tab pinned ${view === "grid" ? "active" : ""}`} data-tooltip={t("tabs.grid")} onPointerDown={(e) => e.button === 0 && store.setView("grid")} onMouseDown={keepFocus}>
          <IconGrid size={15} /><span className="tab-grid-label">{t("tabs.gridShort")}</span><span className="tab-count">{sessions.filter(isDesktop).length}</span>
        </div>
      )}
      {sessions.map((s) => <SessionTab key={s.id} s={s} active={view === s.id} onPress={press} onContextMenu={(x, y, sessionId) => setCtxMenu({ x, y, sessionId })} />)}
      {draft && (
        <div role="tab" aria-selected={view === "new"} className={`tab draft ${view === "new" ? "active" : ""}`} data-tooltip={t("tabs.new")} onPointerDown={(e) => e.button === 0 && store.setView("new")} {...middleClickCloses("new")}>
          <span className="tab-icon">{draft.busy ? <span className="spinner tiny" /> : <IconMonitor size={15} />}</span>
          <span className="tab-title">{t("tabs.new")}</span>
          {(sessions.length > 0 || IS_REMOTE_WINDOW) && <CloseButton view="new" title={t("tabs.closeDraft")} />}
        </div>
      )}
      <button
        className="tab-add"
        aria-label={t("tabs.newTip")} data-tooltip={t("tabs.newTip")}
        onMouseDown={keepFocus}
        onClick={() => store.newTab()}
      >
        <IconPlus size={16} />
      </button>
      {ctxMenu && ctxSession && (
        <TabContextMenu
          x={ctxMenu.x} y={ctxMenu.y} session={ctxSession}
          hostDesktopCount={sessions.filter((x) => isDesktop(x) && !x.application && x.code === ctxSession.code).length}
          onClose={() => setCtxMenu(null)}
        />
      )}
    </div>
  );
}

function TabContextMenu({ x, y, session, hostDesktopCount, onClose }: {
  x: number; y: number; session: Session; hostDesktopCount: number; onClose: () => void;
}) {
  const t = useT();
  const ref = useRef<HTMLDivElement>(null);
  useSession(session);
  useEffect(() => {
    const down = (e: PointerEvent) => { if (!ref.current?.contains(e.target as Node)) onClose(); };
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    window.addEventListener("pointerdown", down, true);
    window.addEventListener("keydown", key);
    window.addEventListener("blur", onClose);
    window.addEventListener("scroll", onClose, true);
    return () => {
      window.removeEventListener("pointerdown", down, true);
      window.removeEventListener("keydown", key);
      window.removeEventListener("blur", onClose);
      window.removeEventListener("scroll", onClose, true);
    };
  }, [onClose]);

  const desktop = isDesktop(session) ? session : null;
  const target = desktop?.shown[0];
  const detached = desktop && target !== undefined && desktop.isPopped(target);
  const atLimit = hostDesktopCount >= MAX_VIRTUAL_SESSIONS_PER_HOST;
  const unavailable = desktop?.virtualDisplayState === "unavailable";
  const newDisabled = atLimit || unavailable;

  return createPortal(
    <div ref={ref} className="tab-ctx-menu" style={{ left: Math.max(8, Math.min(x, window.innerWidth - 236)), top: Math.max(8, Math.min(y, window.innerHeight - 202)) }} role="menu" onMouseDown={keepFocus}>
      {desktop && desktop.state === "live" && target !== undefined && desktop.shown.length === 1 &&
        (!desktop.application || desktop.appWindow) && (
        <button className="dd-item" onClick={() => {
          onClose();
          if (detached) desktop.dockDisplay(target);
          else void moveTab(desktop);
        }}>
          <span className="tab-ctx-label">
            {detached ? <IconPopIn size={16} /> : <IconPopOut size={16} />}
            {t(detached ? "session.popIn" : "tabs.popOut")}
          </span>
        </button>
      )}
      {desktop && !desktop.viewOnly && !desktop.application && (
        <button className={`dd-item ${newDisabled ? "disabled" : ""}`} disabled={newDisabled} onClick={() => { onClose(); void openVirtualScreen(desktop); }}>
          <span className="tab-ctx-label">
            <IconMonitorPlus size={15} />
            <span>
              {t("tabs.newVirtualScreen")}
              {atLimit ? <span className="muted small block">{t("tabs.newVirtualScreenLimit", { n: MAX_VIRTUAL_SESSIONS_PER_HOST })}</span>
                : unavailable && <span className="muted small block">{t("tabs.newVirtualScreenUnavailable")}</span>}
            </span>
          </span>
        </button>
      )}
      {session.state === "closed" && (
        <button className="dd-item" onClick={() => { onClose(); session.reconnect(); }}>
          <span className="tab-ctx-label"><IconRefresh size={15} /><span>{t("tabs.reconnect")}</span></span>
        </button>
      )}
      <div className="dd-sep" />
      <button className="dd-item" onClick={() => { onClose(); closeTab(session.id); }}>
        <span className="tab-ctx-label"><IconClose size={14} /><span>{t("tabs.closeSession")}</span></span>
      </button>
    </div>,
    document.body,
  );
}

function SessionTab({ s, active, onPress, onContextMenu }: {
  s: Session; active: boolean;
  onPress: (e: ReactPointerEvent<HTMLElement>, id: string) => void;
  onContextMenu: (x: number, y: number, id: string) => void;
}) {
  const t = useT();
  useSession(s);
  const name = useSessionTitle(s);
  const badge = useSessionBadge(s);
  const terminal = s.kind === "terminal";
  const app = !terminal && s.application;
  const viewOnly = s.kind === "desktop" && s.viewOnly;
  const tabName = app ? (s.appWindow?.title ?? t("connect.application")) : name;
  const mode = t(terminal ? "terminal.label" : app ? "connect.application" : viewOnly ? "connect.viewOnly" : "connect.desktop");
  const title = `${app && s.appWindow ? `${tabName} · ` : ""}${name} · ${mode} · ${fmtCode(s.code)}\n${sessionStateText(s)}`;
  return (
    <div
      role="tab" aria-selected={active} data-session={s.id}
      className={`tab ${active ? "active" : ""} ${s.state} ${terminal ? "terminal" : ""}`}
      data-tooltip={title}
      onPointerDown={(e) => onPress(e, s.id)}
      onContextMenu={(e) => { e.preventDefault(); e.stopPropagation(); onContextMenu(e.clientX, e.clientY, s.id); }}
      {...middleClickCloses(s.id)}
    >
      <span className="tab-icon">
        {BUSY.has(s.state) ? <span className="spinner tiny" />
          : s.state === "closed" ? <IconWarn size={14} className="tab-warn" />
          : terminal ? <IconTerminal size={15} className={`tab-term ${s.state}`} />
          : app ? <IconAppWindow size={16} className={`tab-term ${s.state}`} />
          : viewOnly ? <IconEyeActive size={15} className={`tab-term ${s.state}`} />
          : s.kind === "desktop" && s.hostPlatform ? <DeviceOsIcon os={s.hostPlatform === "mac" ? "macOS" : s.hostPlatform} name={name} size={18} />
          : <span className={`avatar tiny ${s.state}`}>{name.slice(0, 1).toUpperCase()}</span>}
      </span>
      <span className="tab-title">{tabName}</span>
      {badge && (
        <span className={`tab-badge ${badge.virtual ? "virtual" : ""}`}>
          {badge.virtual ? (badge.total > 1 ? t("tabs.virtualIndexBadge", { n: badge.index }) : t("tabs.virtualBadge")) : t("tabs.sessionIndexBadge", { n: badge.index })}
        </span>
      )}
      <CloseButton view={s.id} title={t("tabs.closeSession")} />
    </div>
  );
}

function CloseButton({ view, title }: { view: string; title: string }) {
  return (
    <button className="tab-close" aria-label={title} data-tooltip={title} onPointerDown={(e) => e.stopPropagation()} onMouseDown={keepFocus} onClick={(e) => { e.stopPropagation(); closeTab(view); }}>
      <IconClose size={12} />
    </button>
  );
}

export function WindowButtons({ maximizable = false }: { maximizable?: boolean }) {
  const t = useT();
  const frame = api.frame!;
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    if (!maximizable) return;
    const update = () =>
      void frame.isMaximized().then((m) => {
        setMaximized(m);
        document.documentElement.classList.toggle("maximized", m);
      });
    update();
    return frame.onResized(update);
  }, [frame, maximizable]);
  return (
    <div className="win-buttons">
      <button type="button" className="win-btn" aria-label={t("window.minimize")} data-tooltip={t("window.minimize")} onMouseDown={keepFocus} onClick={() => void frame.minimize()}><IconWinMinimize /></button>
      {maximizable && (
        <button type="button" className="win-btn" data-tooltip={t(maximized ? "window.restore" : "window.maximize")} onMouseDown={keepFocus} onClick={() => void frame.toggleMaximize()}>
          {maximized ? <IconWinRestore /> : <IconWinMaximize />}
        </button>
      )}
      <button type="button" className="win-btn close" aria-label={t("window.close")} data-tooltip={t("window.close")} onClick={() => void frame.close()}><IconWinClose /></button>
    </div>
  );
}
