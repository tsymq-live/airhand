import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { t, useT } from "../lib/i18n";
import { sessionStateText } from "../lib/messages";
import type { Popout } from "../lib/popout";
import type { RemoteSession } from "../lib/session";
import { isDesktop, useSession, useSessionTitle, useStore } from "../lib/store";
import { IconExpand, IconLock, IconPopIn, IconShrink, IconWarn } from "./Icons";
import { useToolbarReveal } from "./SessionShared";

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
  const title = `${host} · ${t("session.display", { n: display + 1 })}`;
  useEffect(() => p.setTitle(title), [p, title]);
  useEffect(() => {
    p.host.style.visibility = appLocked ? "hidden" : "";
    return () => {
      p.host.style.visibility = "";
    };
  }, [p, appLocked]);
  const fullscreen = p.fullscreen;
  const bar = useRef<HTMLElement>(null);
  const revealed = useToolbarReveal(fullscreen, bar, p.win);
  const live = s.state === "live";
  const st = s.stats;
  const rtt = st.rttMs != null ? Math.round(st.rttMs) : null;

  return (
    <>
      {fullscreen && !appLocked && <div className="hot-edge" />}
      {!appLocked && (
        <header ref={bar} className={`popout-bar ${revealed ? "revealed" : ""}`}>
          <span className={`dot ${s.state}`} />
          <span className="popout-title ellipsis">{title}</span>
          <span className="popout-stats">
            {live ? `${Math.round(st.fps)} fps · ${rtt != null ? rtt : "—"} ms` : sessionStateText(s)}
          </span>
          <button
            className={`tb-btn ${fullscreen ? "on" : ""}`}
            title={fullscreen ? t("session.exitFullscreen") : t("session.fullscreen")}
            onClick={() => void p.setFullscreen(!fullscreen)}
          >
            {fullscreen ? <IconShrink size={16} /> : <IconExpand size={16} />}
            <span>{t("session.fullscreen")}</span>
          </button>
          <button
            className="tb-btn"
            title={t("session.popIn")}
            onClick={() => {
              s.dockDisplay(display);
              window.focus();
              s.focus();
            }}
          >
            <IconPopIn size={16} />
            <span>{t("session.popInShort")}</span>
          </button>
        </header>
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
      {!appLocked && live && gamePaused && <div className="lock-hint">{t("session.clickToLock")}</div>}
    </>
  );
}
