import { useLayoutEffect, useRef, useState } from "react";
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
    return () => { s.setInteractive(false); s.detach(); };
  }, [s]);
  useLayoutEffect(() => {
    s.setInteractive(active);
    if (active) s.focus();
  }, [s, active]);
  const native = active && s.scaleMode === "native";
  return <div ref={ref} className={`canvas-host ${native ? "native" : ""} ${native && !s.annotating && s.zoom === 1 && scrollStyle !== "bar" ? "auto-scroll" : ""}`} />;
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
