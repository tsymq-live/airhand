import { useEffect, useId, useRef, useState } from "react";
import { api, type Codec, type QualitySettings } from "../lib/api";
import { useT } from "../lib/i18n";
import { CODEC_CHOICES, codecUsable, needsWindowsHevcExtension } from "../lib/codec";
import { ENHANCE_LEVELS } from "../lib/enhance";
import { CODEC_LABEL, PRESETS, codecHint, matchPreset, presetDesc, presetName, presetSettings } from "../lib/presets";
import type { RemoteSession } from "../lib/session";
import { sliderStyle } from "../lib/slider";
import { store, useSession, useStore } from "../lib/store";
import { IconInfo } from "./Icons";
import { Popover } from "./Popover";

const FPS = [15, 24, 30, 60, 90, 120];
const RES: { v: number; label?: string }[] = [
  { v: 720, label: "720p" },
  { v: 1080, label: "1080p" },
  { v: 1440, label: "1440p" },
  { v: 2160, label: "4K" },
  { v: 0 },
];

const MIN_KBPS = 500;
const MAX_KBPS = 100000;
const toSlider = (kbps: number) => (Math.log(kbps / MIN_KBPS) / Math.log(MAX_KBPS / MIN_KBPS)) * 100;
const fromSlider = (v: number) => {
  const k = MIN_KBPS * Math.pow(MAX_KBPS / MIN_KBPS, v / 100);
  return k >= 10000 ? Math.round(k / 1000) * 1000 : Math.round(k / 100) * 100;
};
export const fmtKbps = (k: number) =>
  k >= 1000 ? `${(k / 1000).toFixed(k >= 10000 ? 0 : 1)} Mbps` : `${Math.round(k)} kbps`;

function Label({ text, hint, htmlFor }: { text: string; hint?: string; htmlFor?: string }) {
  return (
    <label className="qp-label" data-tooltip={hint} htmlFor={htmlFor}>
      {text}
      {hint && <IconInfo size={12} />}
    </label>
  );
}

export function QualityPanel({ s, onClose }: { s: RemoteSession; onClose: () => void }) {
  const t = useT();
  useSession(s);
  const decoders = useStore((st) => st.decoders);
  const enhance = useStore((st) => st.enhance);
  const [draftKbps, setDraftKbps] = useState(s.settings.bitrateKbps);
  const timer = useRef<number | undefined>(undefined);
  const adaptiveId = useId();
  const cur = s.settings;
  const preset = matchPreset(cur);

  useEffect(() => setDraftKbps(cur.bitrateKbps), [cur.bitrateKbps]);
  useEffect(() => () => clearTimeout(timer.current), []);

  const apply = (patch: Partial<QualitySettings>) => {
    clearTimeout(timer.current);
    timer.current = undefined;
    s.updateSettings({ ...s.settings, ...patch });
  };
  const codecOk = (c: Codec) => codecUsable(c, decoders, s.hostCodecs);
  const winHevcExtMissing = !decoders.includes("h265") && needsWindowsHevcExtension(undefined, undefined, api.kind !== "web");
  const activeCodec = s.encoder?.codec ?? cur.codec;
  const encoderLine =
    s.encoder &&
    t("quality.encoder", {
      name: s.encoder.name,
      kind: s.encoder.hardware ? t("quality.hardware") : t("quality.software"),
      size: `${s.encoder.width}×${s.encoder.height}`,
    });

  return (
    <Popover className="quality-panel" onClose={onClose}>
      <div className="qp-head pop-title">{t("quality.title")}</div>

      <div className="qp-body">
        <div className="segmented wrap" role="group" aria-label={t("quality.preset")}>
          {PRESETS.map((p) => (
            <button
              key={p.id}
              className={preset === p.id ? "active" : ""}
              data-tooltip={presetDesc(p.id)}
              onClick={() => {
                clearTimeout(timer.current);
                timer.current = undefined;
                s.updateSettings(presetSettings(p.id, cur.codec));
              }}
            >
              {presetName(p.id)}
            </button>
          ))}
          <button className={preset === null ? "active" : ""} disabled>
            {t("quality.custom")}
          </button>
        </div>

        <div className="qp-grid">
          <Label text={t("quality.resolution")} />
          <div className="segmented">
            {RES.map((r) => (
              <button key={r.v} className={cur.maxShort === r.v ? "active" : ""} onClick={() => apply({ maxShort: r.v })}>
                {r.label ?? t("quality.native")}
              </button>
            ))}
          </div>

          <Label text={t("quality.fps")} />
          <div className="segmented">
            {FPS.map((f) => (
              <button key={f} className={cur.fps === f ? "active" : ""} onClick={() => apply({ fps: f })}>
                {f}
              </button>
            ))}
          </div>

          <Label text={t("quality.bitrate")} hint={`0.5 ~ 100 Mbps · ${t("quality.idleHint")}`} />
          <div className="qp-bitrate">
            <input
              type="range"
              min={0}
              max={100}
              step={0.5}
              value={toSlider(draftKbps)}
              style={sliderStyle(toSlider(draftKbps), 0, 100)}
              aria-label={t("quality.bitrate")}
              onChange={(e) => {
                const k = fromSlider(Number(e.target.value));
                setDraftKbps(k);
                clearTimeout(timer.current);
                timer.current = window.setTimeout(() => apply({ bitrateKbps: k }), 250);
              }}
            />
            <span className="qp-value">{fmtKbps(draftKbps)}</span>
          </div>

          <Label text={t("quality.adaptive")} hint={t("quality.adaptiveHint")} htmlFor={adaptiveId} />
          <input
            id={adaptiveId}
            type="checkbox"
            className="switch"
            checked={cur.adaptive}
            onChange={(e) => apply({ adaptive: e.target.checked })}
          />

          <Label text={t("quality.codec")} />
          <div className="segmented qp-codecs">
            {CODEC_CHOICES.map((c) => {
              const ok = codecOk(c);
              const why = !decoders.includes(c)
                ? c === "h265" && winHevcExtMissing
                  ? t("quality.noDecoderHevcWin")
                  : t("quality.noDecoder")
                : t("quality.noEncoder");
              return (
                <span key={c} className="segmented-item" data-tooltip={ok ? codecHint(c) : why}>
                  <button
                    className={activeCodec === c ? "active" : ""}
                    disabled={!ok}
                    onClick={() => apply({ codec: c })}
                  >
                    {c === "h265" ? "H.265" : c === "av1High" ? "4:4:4" : CODEC_LABEL[c]}
                  </button>
                </span>
              );
            })}
          </div>
          {cur.codec === "riv" && (
            <label className="qp-note qp-lossless">
              <input type="checkbox" checked={s.rivLossless} onChange={(ev) => s.setRivLossless(ev.currentTarget.checked)} />
              {t("quality.losslessOnly")}
            </label>
          )}
          {winHevcExtMissing && (s.hostCodecs?.includes("h265") ?? true) && (
            <div className="qp-note">{t("quality.noDecoderHevcWinNote")}</div>
          )}

          <div className="qp-section">{t("quality.local")}</div>
          <Label text={t("quality.enhance")} hint={t("quality.enhance.hint")} />
          <div className="segmented">
            {ENHANCE_LEVELS.map((l) => (
              <button key={l} className={enhance === l ? "active" : ""} onClick={() => store.setEnhance(l)}>
                {t(`quality.enhance.${l}`)}
              </button>
            ))}
          </div>
        </div>
      </div>

      {encoderLine && (
        <div className="qp-foot" data-tooltip={encoderLine}>
          {encoderLine}
        </div>
      )}
    </Popover>
  );
}
