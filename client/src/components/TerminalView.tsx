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

export function TerminalView({ s: root }: { s: TerminalSession }) {
  useT();
  useSession(root);
  const s = root.active;
  const close = () => root.tabs.length === 1 ? closeTab(root.id) : root.closeShell(s);
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.altKey || e.metaKey || !s.element.isConnected) return;
      if (e.shiftKey && e.code === "KeyT") root.newShell();
      else if (e.key === "Tab") root.selectShell(root.tabs[(root.tabs.indexOf(s) + (e.shiftKey ? -1 : 1) + root.tabs.length) % root.tabs.length]);
      else return;
      e.preventDefault();
      e.stopImmediatePropagation();
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [root, s]);
  const immersive = useStore((st) => st.immersive);
  const title = useSessionTitle(root);

  const termDone = root.state === "live" && (s.termState === "exited" || s.termState === "failed");
  useEffect(() => {
    if (root.state === "live" && s.termState === "open") s.focus();
  }, [s, root.state, s.termState]);

  const fontIndex = FONT_SIZES.indexOf(s.fontSize as (typeof FONT_SIZES)[number]);
  const rtt = root.rttMs != null ? Math.round(root.rttMs) : null;
  const rttClass = rtt == null ? "" : rtt < 60 ? "good" : rtt < 150 ? "ok" : "bad";
  const live = root.state === "live";

  return (
    <div className="session-view terminal-view">
      <SessionToolbar fullscreen={immersive}>
        <div className="addr">
          <div className="addr-title"><span className={`dot ${root.state}`} /><IconTerminal size={15} className="addr-kind" /><span className="host" data-tooltip={title}>{title}</span></div>
          <span className="addr-code" data-tooltip={root.safety ? `${t("session.safety", { code: root.safety })} · ${t("session.safetyHint")}` : undefined}>{fmtCode(s.code)}</span>
          <div className="addr-stats">
            {live ? <span className={`rtt ${rttClass}`}>{rtt != null ? `${rtt} ms` : "— ms"}</span> : <span className="muted">{sessionStateText(root)}</span>}
          </div>
        </div>
        <div className="tb-right">
          <span className="tb-btn help" data-tooltip={t(OS === "mac" ? "terminal.helpMac" : "terminal.help")}><IconInfo size={16} /><span>{t("terminal.helpShort")}</span></span>
          <button className="tb-btn icon font-btn" data-tooltip={t("terminal.fontSmaller")} disabled={fontIndex <= 0} onClick={() => { s.setFontSize(FONT_SIZES[Math.max(0, fontIndex - 1)]); s.focus(); }}>
            A<sup>−</sup>
          </button>
          <button className="tb-btn icon font-btn" data-tooltip={t("terminal.fontLarger")} disabled={fontIndex >= FONT_SIZES.length - 1} onClick={() => { s.setFontSize(FONT_SIZES[Math.min(FONT_SIZES.length - 1, fontIndex + 1)]); s.focus(); }}>
            A<sup>+</sup>
          </button>
          <FullscreenControls fullscreen={immersive} target={root} onToggle={() => void toggleFullscreen().then(() => s.focus())} />
        </div>
      </SessionToolbar>

      <div style={{display:"flex", overflowX:"auto", flexShrink:0, gap:4, padding:"4px 8px", background:"#18212a"}}>
        {root.tabs.map(tab => <div key={tab.id} style={{display:"flex",alignItems:"center",background:s===tab?"#344555":"transparent",borderRadius:6}}>
          <button style={{color:tab.unread?"#55eeb4":"#eee",padding:"6px 12px",whiteSpace:"nowrap"}} onClick={()=>root.selectShell(tab)}
            onDoubleClick={e=>{e.currentTarget.hidden=true; const field=e.currentTarget.nextElementSibling as HTMLInputElement; field.hidden=false; field.select()}}>
            {tab.unread && "● "}{tab.alias}</button>
          <input hidden maxLength={32} defaultValue={tab.alias} onBlur={e=>{
            tab.alias=e.currentTarget.value.trim() || tab.alias;
            e.currentTarget.value=tab.alias;
            e.currentTarget.hidden=true;
            (e.currentTarget.previousElementSibling as HTMLElement).hidden=false;
            root.selectShell(tab);
          }} onKeyDown={e=>{if(e.key==="Escape") e.currentTarget.value=tab.alias; if(["Enter","Escape"].includes(e.key)) e.currentTarget.blur()}}/>
          <button style={{color:"#ccc",padding:6}} aria-label={t("session.close")} onClick={()=>root.tabs.length===1?close():root.closeShell(tab)}>×</button>
        </div>)}
        <button style={{color:"#eee",padding:"0 10px"}} disabled={!live || root.tabs.length>=8} onClick={()=>root.newShell()} data-tooltip="Ctrl+Shift+T">＋</button>
      </div>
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
                <button className="ghost-btn" onClick={() => close()}>{t("session.close")}</button>
              </div>
            </div>
          </div>
        )}
        {!live && <SessionStatusOverlay s={s} />}
      </div>
    </div>
  );
}
