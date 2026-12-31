import { useEffect, useId, useState } from "react";
import { api } from "../lib/api";
import { fmtCode } from "../lib/actions";
import { useT } from "../lib/i18n";
import { CODEC_LABEL } from "../lib/presets";
import type { RemoteSession } from "../lib/session";
import { IconChevron, IconCopy, IconRefresh } from "./Icons";
import { Popover } from "./Popover";
import { fmtKbps } from "./QualityPanel";

const ms = (value?: number | null) => value == null ? "—" : Math.round(value) + " ms";
const pct = (value?: number | null) => value == null ? "—" : value.toFixed(1) + "%";

export function ConnectionInfo({ s, title, open, toggle, close }: {
  s: RemoteSession; title: string; open: boolean; toggle(): void; close(): void;
}) {
  const t = useT();
  const gradient = useId();
  const [message, setMessage] = useState("");
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!open) { setMessage(""); return; }
    setNow(Date.now());
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [open]);
  const st = s.stats, route = st.route;
  const path = st.direct == null ? t("net.wait") : t(st.direct ? "session.direct" : "session.relayed");
  const label = [route?.family, path].filter(Boolean).join(" ");
  const tone = st.rttMs == null ? "" : st.rttMs < 60 ? "good" : st.rttMs < 150 ? "ok" : "bad";
  const codec = s.encoder && CODEC_LABEL[s.encoder.codec];
  const resolution = st.width ? st.width + "×" + st.height : "—";
  const fps = Math.round(st.fps) + " FPS";
  const rate = fmtKbps(st.kbps);
  const points = open ? s.latencyHistory.filter(p => now - p.at < 60000) : [];
  const peak = Math.max(10, ...points.map(p => p.ms));
  const line = points.map(p => [Math.max(0, 300 - Math.max(0, now - p.at) / 200), 50 - p.ms / peak * 44]);
  const rows = [
    [t("net.local"), route ? t(route.kind === "physical_bypass" ? "net.physical" : route.kind === "system" ? "net.system" : "session.relayed") : "—"],
    [t("net.backup"), route?.standby ? route.standby + " " + t("session.direct") : "—"],
    [t("net.transport"), ms(route?.transportMs)],
    [t("net.loss"), pct(route?.lostPct)],
    [t("net.jitter"), ms(st.jitterMs)],
    [t("net.stall"), pct(st.stallPct)],
    [t("net.video"), resolution + " · " + fps],
    [t("net.rate"), rate],
    [t("net.codec"), s.encoder ? codec + " · " + t(s.encoder.hardware ? "session.hwEncoding" : "session.swEncoding") : "—"],
    [t("net.decode"), st.decodeMs > 0 ? ms(st.decodeMs) : "—"],
    ...(s.syncActive ? [[t("net.sync"), ms(s.syncStats.videoDelayMs)]] : []),
  ];
  const copy = async () => {
    try {
      await navigator.clipboard.writeText([new Date().toISOString(), label, ms(st.rttMs),
        ...rows.map(r => r.join("  ")), "RTT (ms) " + points.map(p => Math.round(p.ms)).join(", ")].join("\n"));
      setMessage(t("net.copied"));
    } catch { setMessage(t("net.failed")); }
  };
  const probe = async () => {
    if (s.sid === null || Date.now() < s.probeAfter) return;
    s.probeAfter = Date.now() + 15000;
    setNow(Date.now());
    try {
      await api.command({ cmd: "reprobe", sid: s.sid });
      setMessage(t("net.requested"));
    } catch { s.probeAfter = 0; setMessage(t("net.failed")); }
  };
  return <>
    <div className="menu-anchor net-anchor">
      <button className={'net-trigger ' + tone} onClick={toggle} aria-expanded={open} data-tooltip={t("net.title")}>
        <svg width="16" height="16" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
          {[4,7,10,13].map((h,i) => <rect key={h} x={i*4} y={15-h} width="2.6" height={h} rx="1" />)}
        </svg>
        <span>{label}</span><strong>{ms(st.rttMs)}</strong><IconChevron size={13} />
      </button>
      {open && <Popover className="net-panel" onClose={close}>
        <div className="net-head"><b>{t("net.title")}</b><span>{label}</span></div>
        <div className="net-device">{title} · {fmtCode(s.code)}</div>
        {s.safety && <div className="net-device" data-tooltip={t("session.safetyHint")}>{t("session.safety", {code:s.safety})}</div>}
        <div className="net-chart">
          <div><span>{t("net.latency")}</span><strong>{ms(st.rttMs)}</strong></div>
          <svg viewBox="0 0 300 54" preserveAspectRatio="none" aria-hidden="true">
            <defs><linearGradient id={gradient} x2="0" y2="1"><stop stopColor="#16a363" stopOpacity=".24"/><stop offset="1" stopColor="#16a363" stopOpacity="0"/></linearGradient></defs>
            <path d="M0 7H300 M0 28H300 M0 50H300" stroke="#d6e7df" strokeDasharray="3 4"/>
            {line.length > 0 && <>
              <polygon points={[...line,[line.at(-1)![0],54],[line[0][0],54]].join(" ")} fill={'url(#'+gradient+')'} />
              <polyline points={line.join(" ")} fill="none" stroke="#15945b" strokeWidth="1.7" strokeLinejoin="round"/>
              <circle cx={line.at(-1)![0]} cy={line.at(-1)![1]} r="2.6" fill="#15945b"/>
            </>}
          </svg>
        </div>
        <dl>{rows.map(([key,value]) => <div key={key}><dt>{key}</dt><dd>{value}</dd></div>)}</dl>
        <div className="net-note" role="status">{message || t("net.note")}</div>
        <div className="net-actions">
          <button onClick={copy}><IconCopy size={14}/>{t("net.copy")}</button>
          {api.kind !== "web" && <button disabled={now < s.probeAfter} onClick={probe}><IconRefresh size={14}/>{t("net.probe")}</button>}
        </div>
      </Popover>}
    </div>
    <div className="net-summary">
      <span>{fps}</span><span>{rate}</span><span>{resolution}</span>
      {codec && <span data-tooltip={s.encoder?.name}>{codec.split(" /")[0]}</span>}
    </div>
  </>;
}
