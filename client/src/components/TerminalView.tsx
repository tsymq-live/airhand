import { useEffect, useLayoutEffect, useRef } from "react";
import "@xterm/xterm/css/xterm.css";
import { closeTab, fmtCode, toggleFullscreen } from "../lib/actions";
import { t, useT } from "../lib/i18n";
import { pageFullscreen } from "../lib/keyboard-lock";
import { sessionStateText } from "../lib/messages";
import { OS } from "../lib/platform";
import { useSession, useSessionTitle, useStore } from "../lib/store";
import { FONT_SIZES, termErrorText, type TerminalSession } from "../lib/terminal";
import { IconInfo, IconRefresh, IconTerminal, IconWarn } from "./Icons";
import { SessionStatusOverlay } from "./SessionShared";
import { FullscreenControls, SessionToolbar } from "./SessionToolbar";

function TermHost({ s }: { s: TerminalSession }) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const host = ref.current!;
    s.attach(host);
    s.focus();
    const unbind = pageFullscreen(host.ownerDocument).bind(host, "fullscreen");
    return () => { unbind(); s.detach(); };
  }, [s]);
  return <div ref={ref} className="term-stage-host" />;
}

export function TerminalView({ s }: { s: TerminalSession }) {
  useT();
  useSession(s);
  const immersive = useStore((st) => st.immersive);
  const title = useSessionTitle(s);

  const termDone = s.state === "live" && (s.termState === "exited" || s.termState === "failed");
  useEffect(() => {
    if (s.state === "live" && s.termState === "open") s.focus();
  }, [s, s.state, s.termState]);

  const fontIndex = FONT_SIZES.indexOf(s.fontSize as (typeof FONT_SIZES)[number]);
  const rtt = s.rttMs != null ? Math.round(s.rttMs) : null;
  const rttClass = rtt == null ? "" : rtt < 60 ? "good" : rtt < 150 ? "ok" : "bad";
  const live = s.state === "live";

  return (
    <div className={`session-view terminal-view ${immersive ? "immersive" : ""}`}>
      <SessionToolbar fullscreen={immersive}>
        <div className="addr">
          <div className="addr-title"><span className={`dot ${s.state}`} /><IconTerminal size={15} className="addr-kind" /><span className="host" title={title}>{title}</span></div>
          <span className="addr-code" title={s.safety ? `${t("session.safety", { code: s.safety })} · ${t("session.safetyHint")}` : undefined}>{fmtCode(s.code)}</span>
          <div className="addr-stats">
            {live ? <span className={`rtt ${rttClass}`}>{rtt != null ? `${rtt} ms` : "— ms"}</span> : <span className="muted">{sessionStateText(s)}</span>}
          </div>
        </div>
        <div className="tb-right">
          <span className="tb-btn help" title={t(OS === "mac" ? "terminal.helpMac" : "terminal.help")}><IconInfo size={16} /><span>{t("terminal.helpShort")}</span></span>
          <button className="tb-btn icon font-btn" title={t("terminal.fontSmaller")} disabled={fontIndex <= 0} onClick={() => { s.setFontSize(FONT_SIZES[Math.max(0, fontIndex - 1)]); s.focus(); }}>
            A<sup>−</sup>
          </button>
          <button className="tb-btn icon font-btn" title={t("terminal.fontLarger")} disabled={fontIndex >= FONT_SIZES.length - 1} onClick={() => { s.setFontSize(FONT_SIZES[Math.min(FONT_SIZES.length - 1, fontIndex + 1)]); s.focus(); }}>
            A<sup>+</sup>
          </button>
          <FullscreenControls fullscreen={immersive} target={s} onToggle={() => void toggleFullscreen().then(() => s.focus())} />
        </div>
      </SessionToolbar>

      <div className="stage term-stage">
        <TermHost s={s} />
        {live && s.termState === "opening" && <div className="term-banner"><span className="spinner tiny" /><span>{t("terminal.opening")}</span></div>}
        {termDone && (
          <div className="stage-overlay">
            <div className="overlay-card">
              {s.termState === "failed" ? <IconWarn size={28} /> : <IconTerminal size={28} />}
              <div className="overlay-title">{s.termState === "failed" ? t("terminal.failed") : t("terminal.exited", s.exitCode !== null ? { code: s.exitCode } : {})}</div>
              {s.termState === "failed" && s.termError && <div className="muted">{termErrorText(s.termError)}</div>}
              <div className="overlay-actions">
                {s.canResume && <button className="primary-btn small" autoFocus onClick={() => s.retryResume()}>{t("terminal.retryResume")}</button>}
                <button className={s.canResume ? "ghost-btn" : "primary-btn small"} autoFocus={!s.canResume} onClick={() => s.restart()}><IconRefresh size={16} />{t("terminal.restart")}</button>
                <button className="ghost-btn" onClick={() => closeTab(s.id)}>{t("session.close")}</button>
              </div>
            </div>
          </div>
        )}
        {!live && <SessionStatusOverlay s={s} />}
      </div>
    </div>
  );
}
