import { AnnotationPanel, AnnotationToggle } from "./Annotation";
import { useEffect } from "react";
import { createPortal } from "react-dom";
import { t, useT } from "../lib/i18n";
import { sessionStateText } from "../lib/messages";
import type { Popout } from "../lib/popout";
import type { RemoteSession } from "../lib/session";
import { isDesktop, useSession, useSessionTitle, useStore } from "../lib/store";
import { IconLock, IconPopIn, IconWarn } from "./Icons";
import { FullscreenControls, SessionToolbar } from "./SessionToolbar";
import { SystemShortcuts } from "./SystemShortcuts";
import { ApplicationStatus } from "./ApplicationPanel";

export function Popouts() {
  const sessions = useStore((st) => st.sessions);
  return (
    <>
      {sessions.filter(isDesktop).map((s) => (
        <SessionPopouts key={s.id} s={s} />
      ))}
    </>
  );
}

function SessionPopouts({ s }: { s: RemoteSession }) {
  useSession(s);
  return (
    <>
      {s.popoutWindows.map(({ display, popout, gamePaused }) =>
        createPortal(
          <PopoutView s={s} p={popout} display={display} gamePaused={gamePaused} />,
          popout.ui,
          popout.label,
        ),
      )}
    </>
  );
}

function PopoutView({ s, p, display, gamePaused }: { s: RemoteSession; p: Popout; display: number; gamePaused: boolean }) {
  useT();
  const appLocked = useStore((st) => st.appLocked);
  const host = useSessionTitle(s);
  const title = s.appWindow
    ? `${s.appWindow.title} · ${host} — Airhand Plus`
    : `${host} · ${t("session.display", { n: display + 1 })}${s.viewOnly ? ` · ${t("connect.viewOnly")}` : ""}`;
  useEffect(() => p.setTitle(title), [p, title]);
  useEffect(() => {
    if (!s.application || appLocked || s.state !== "live" || !s.appState) return;
    p.followAppMinimize(s.appState === "minimized");
  }, [p, s.application, s.appState, s.state, appLocked]);
  useEffect(() => {
    p.host.style.visibility = appLocked ? "hidden" : "";
    return () => {
      p.host.style.visibility = "";
    };
  }, [p, appLocked]);
  const fullscreen = p.fullscreen;
  const floating = fullscreen || s.application;
  const live = s.state === "live";
  const st = s.stats;
  const rtt = st.rttMs != null ? Math.round(st.rttMs) : null;

  return (
    <>
      {!appLocked && !p.root.classList.contains("seamless") && (
        <SessionToolbar fullscreen={floating} popout>
          <span className={`dot ${s.state}`} />
          <span className="popout-title ellipsis" data-tooltip={title}>{title}</span>
          <span className="popout-stats">
            {live ? `${Math.round(st.fps)} fps · ${rtt != null ? rtt : "—"} ms` : sessionStateText(s)}
          </span>
          <AnnotationToggle s={s} screen={p.screen} />
          {!s.application && <SystemShortcuts s={s} screen={p.screen} fullscreen={fullscreen} />}
          <FullscreenControls fullscreen={fullscreen} target={p} onToggle={() => void p.setFullscreen(!fullscreen)} />
          <button
            className="tb-btn"
            data-tooltip={t("session.popIn")}
            onClick={() => {
              s.dockDisplay(display);
              window.focus();
              s.focus();
            }}
          >
            <IconPopIn size={16} />
            <span>{t("session.popInShort")}</span>
          </button>
        </SessionToolbar>
      )}
      {(appLocked || !live) && (
        <div
          className="stage-overlay"
          style={appLocked ? { background: "var(--bg)", zIndex: 50 } : undefined}
        >
          <div className="overlay-card">
            {appLocked ? (
              <>
                <IconLock size={28} />
                <div className="overlay-title">{t("appLock.title")}</div>
                <div className="muted small">{t("appLock.subtitle")}</div>
              </>
            ) : (
              <>
                {s.state === "closed" ? <IconWarn size={28} /> : <span className="spinner large" />}
                <div className="overlay-title">{sessionStateText(s)}</div>
                {s.state === "closed" && <div className="muted small">{t("session.popoutClosedHint")}</div>}
              </>
            )}
          </div>
        </div>
      )}
      {!appLocked && live && s.application && <ApplicationStatus s={s} />}
      {!appLocked && live && s.annotating && <AnnotationPanel s={s} screen={p.screen} />}
      {!appLocked && live && !s.annotating && gamePaused && <div className="lock-hint">{t("session.clickToLock")}</div>}
    </>
  );
}
