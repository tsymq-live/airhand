import { type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";
import { closeTab } from "../lib/actions";
import { type Problem } from "../lib/api";
import { t } from "../lib/i18n";
import { PAIRING_PROBLEMS, problemText } from "../lib/messages";
import type { RemoteSession } from "../lib/session";
import { useStore } from "../lib/store";
import { IconRefresh, IconWarn } from "./Icons";

export function CanvasHost({ s, interactive }: { s: RemoteSession; interactive: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  const scrollStyle = useStore((st) => st.scrollStyle);
  const appLocked = useStore((st) => st.appLocked);
  const active = interactive && !appLocked;
  useLayoutEffect(() => {
    const el = ref.current!;
    s.attach(el);
    s.setInteractive(active);
    if (active) s.focus();
    return () => { s.setInteractive(false); s.detach(); };
  }, [s, active]);
  const native = active && s.scaleMode === "native";
  return <div ref={ref} className={`canvas-host ${native ? "native" : ""} ${native && s.zoom === 1 && scrollStyle !== "bar" ? "auto-scroll" : ""}`} />;
}

const HOT_EDGE = 6, LEAVE_TOP = 48, KEEP_NEAR = 32;

export function useToolbarReveal(active: boolean, toolbar: RefObject<HTMLElement | null>, win: Window = window) {
  const [revealed, setRevealed] = useState(active);
  const shown = useRef(active);
  useEffect(() => {
    const set = (v: boolean) => { shown.current = v; setRevealed(v); };
    if (!active) return set(false);
    const near = (x: number, y: number) => {
      const r = toolbar.current?.getBoundingClientRect();
      return !!r && x >= r.left - KEEP_NEAR && x <= r.right + KEEP_NEAR && y <= r.bottom + KEEP_NEAR;
    };
    const onPointer = (e: PointerEvent) => {
      if (e.clientY <= HOT_EDGE && (e.buttons === 0 || e.type === "pointerdown")) set(true);
      else if (shown.current && !near(e.clientX, e.clientY)) set(false);
    };
    const onLeave = (e: MouseEvent) => {
      if (!e.relatedTarget) set(e.clientY <= LEAVE_TOP && e.buttons === 0);
    };
    const doc = win.document;
    win.addEventListener("pointermove", onPointer);
    win.addEventListener("pointerdown", onPointer);
    doc.addEventListener("mouseout", onLeave);
    return () => {
      win.removeEventListener("pointermove", onPointer);
      win.removeEventListener("pointerdown", onPointer);
      doc.removeEventListener("mouseout", onLeave);
    };
  }, [active, toolbar, win]);
  return revealed;
}

export function SessionStatusOverlay({ s }: {
  s: { id: string; state: string; retries: number; closedReason: Problem | null; pairWith(code: string): void; reconnect(): void };
}) {
  const [pairing, setPairing] = useState("");
  const needsPairing = s.state === "closed" && !!s.closedReason && PAIRING_PROBLEMS.has(s.closedReason.kind);
  return (
    <div className="stage-overlay">
      {s.state === "closed" ? (
        <div className="overlay-card">
          <IconWarn size={28} />
          <div className="overlay-title">{s.retries > 0 ? t("session.reconnectFailed") : t("session.lost")}</div>
          <div className="muted">{s.closedReason ? problemText(s.closedReason) : t("session.ended")}</div>
          {needsPairing && (
            <input
              className="pairing-input" value={pairing} inputMode="numeric" autoComplete="off"
              placeholder="000 000" aria-label={t("connect.pairing")} autoFocus
              onChange={(e) => setPairing(e.target.value.replace(/\D/g, "").slice(0, 6))}
              onKeyDown={(e) => { if (e.key === "Enter" && pairing.length === 6) s.pairWith(pairing); }}
            />
          )}
          <div className="overlay-actions">
            {needsPairing ? (
              <button className="primary-btn small" disabled={pairing.length !== 6} onClick={() => s.pairWith(pairing)}>
                <IconRefresh size={16} />{t("session.pairAndReconnect")}
              </button>
            ) : (
              <button className="primary-btn small" onClick={() => s.reconnect()}>
                <IconRefresh size={16} />{t("session.reconnect")}
              </button>
            )}
            <button className="ghost-btn" onClick={() => closeTab(s.id)}>{t("session.close")}</button>
          </div>
        </div>
      ) : s.state === "waiting" ? (
        <div className="overlay-card">
          <span className="spinner large" />
          <div className="overlay-title">{t("session.waiting")}</div>
          <div className="muted small">{t("session.waitingHint")}</div>
          <div className="overlay-actions"><button className="ghost-btn" onClick={() => closeTab(s.id)}>{t("session.close")}</button></div>
        </div>
      ) : (
        <div className="overlay-card">
          <span className="spinner large" />
          <div className="overlay-title">{s.state === "reconnecting" ? t("session.reconnecting") : t("session.connecting")}</div>
          {s.closedReason && <div className="muted small">{problemText(s.closedReason)}</div>}
          {s.retries > 0 && <div className="muted small">{t("session.attempt", { n: s.retries })}</div>}
        </div>
      )}
    </div>
  );
}
