import { useCallback, useEffect, useId, useState, type ReactNode } from "react";
import { api, toProblem, type GpuInfo, type UpdateChannel, type UpdateStatus } from "../lib/api";
import { focusActive } from "../lib/actions";
import { findSelectedGpu, isMissingSelectedGpu, optionValueToPreference, preferenceToOptionValue } from "../lib/gpu";
import { setLang, t, useLang, useT, type Lang } from "../lib/i18n";
import { problemText, updateProblemText } from "../lib/messages";
import { APP_VERSION, IS_REMOTE_WINDOW } from "../lib/platform";
import { serverStatus, store, useStore } from "../lib/store";
import { IconCheck, IconChevron, IconCopy, IconKeyboard, IconRefresh, IconServer, IconSettings, IconWarn } from "./Icons";
import { Logo } from "./Logo";
import { Popover } from "./Popover";

function useMenu() {
  const [open, setOpen] = useState(false);
  const close = useCallback(() => { setOpen(false); focusActive(); }, []);
  const toggle = useCallback(() => setOpen((o) => !o), []);
  return { open, close, toggle };
}

export function SettingsButton() {
  const t = useT();
  const { open, close, toggle } = useMenu();
  const update = useStore((s) => (s.update?.enabled && s.update.state === "available" ? s.update.release.version : null));
  const title = update ? `${t("menu.title")} · ${t("update.badge", { version: update })}` : t("menu.title");
  return (
    <div className="menu-anchor">
      <button className={`title-btn title-settings ${open ? "on" : ""}`} data-tooltip={title} aria-label={title} aria-expanded={open} onClick={toggle}>
        <IconSettings size={16} /><span>{t("menu.title")}</span>{update && <span className="title-dot" />}
      </button>
      {open && <AppMenu onClose={close} />}
    </div>
  );
}

function AppMenu({ onClose }: { onClose: () => void }) {
  const t = useT();
  const app = useStore((s) => s.app);
  const web = api.kind === "web";
  const [keys, setKeys] = useState(false);

  return (
    <Popover className="app-menu" onClose={onClose}>
      <div className="am-head">
        <Logo size={38} />
        <div className="am-head-text">
          <div className="am-name">Airhand Plus</div>
          <div className="muted small">{t(web ? "menu.versionWeb" : "menu.version", { version: app?.version ?? APP_VERSION })}</div>
        </div>
      </div>

      <div className="am-actions">
        <button
          type="button"
          className="am-item"
          onClick={() => {
            onClose();
            if (IS_REMOTE_WINDOW && api.remoteWindow) void api.remoteWindow.focusMain("settings");
            else store.openSettings("general");
          }}
        >
          <span className="am-item-icon"><IconSettings size={16} /></span>
          <span className="am-item-text">{t("menu.openAllSettings")}</span>
        </button>
      </div>

      <div className="am-group">
        <div className="am-row">
          <span className="am-label">{t("menu.name")}</span>
          <span className="am-value" data-tooltip={web ? t("menu.nameHintWeb") : (app?.hostname ?? undefined)}>{app?.hostname || t("common.thisComputer")}</span>
        </div>
        <div className="am-row"><span className="am-label">{t("menu.language")}</span><LangSwitch /></div>
        {app?.configPath && (
          <div className="am-row am-stack" data-tooltip={t("menu.configHint")}>
            <div className="am-row-line"><span className="am-label">{t("menu.config")}</span><CopyButton text={app.configPath} /></div>
            <div className="am-path">{breakablePath(app.configPath)}</div>
          </div>
        )}
      </div>

      <GpuGroup />
      <UpdateGroup />

      {!web && (
        <div className="am-actions">
          <button className={`am-item ${keys ? "open" : ""}`} aria-expanded={keys} onClick={() => setKeys((k) => !k)}>
            <span className="am-item-icon"><IconKeyboard size={16} /></span>
            <span className="am-item-text">{t("menu.shortcuts")}<span className="muted small block">{t("menu.shortcutsHint")}</span></span>
            <IconChevron size={15} className="am-chevron" />
          </button>
          {keys && (
            <div className="am-keys">
              {([
                [["Ctrl", "T"], t("shortcut.newTab")], [["Ctrl", "W"], t("shortcut.closeTab")],
                [["Ctrl", "Tab"], t("shortcut.nextTab")], [["Ctrl", "1~9"], t("shortcut.nthTab")],
                [["Ctrl", "Shift", "T"], t("shortcut.reopen")],
              ] as const).map(([ks, label]) => <Keys key={ks.join("+")} keys={[...ks]}>{label}</Keys>)}
            </div>
          )}
        </div>
      )}
    </Popover>
  );
}

function gpuOptionLabel(g: GpuInfo, tr: ReturnType<typeof useT>): string {
  const tags = [g.hasDisplay && tr("gpu.tagDisplay"), !g.hasEncoder && tr("gpu.tagNoEncoder")].filter(Boolean) as string[];
  const suffix = g.detail ? ` (${g.detail})` : "";
  return tags.length > 0 ? `${g.name} · ${tags.join(" · ")}${suffix}` : `${g.name}${suffix}`;
}

export function GpuGroup({ hideTitle = false }: { hideTitle?: boolean }) {
  const t = useT();
  const gpu = useStore((s) => s.gpu);
  const gpuSettings = api.gpuSettings;
  const selectId = useId();
  const [busy, setBusy] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  if (!gpuSettings) return null;

  const selected = gpu ? findSelectedGpu(gpu) : null;
  const missing = gpu ? isMissingSelectedGpu(gpu) : false;

  const applyGpu = async (setBusyFlag: (b: boolean) => void, fn: () => Promise<typeof gpu>) => {
    setErr(null); setBusyFlag(true);
    try { const next = await fn(); if (next) store.setGpu(next); }
    catch (e) { setErr(t("gpu.applyFailed", { reason: problemText(toProblem(e)) })); }
    finally { setBusyFlag(false); }
  };

  const hint = gpu?.envOverride ? t("gpu.envOverrideHint") : missing ? t("gpu.missingHint")
    : selected && !selected.hasEncoder ? t("gpu.noEncoderHint") : gpu && gpu.gpus.length === 0 ? t("gpu.emptyHint") : t("gpu.hint");

  return (
    <div className="am-group">
      <div className="am-row am-stack">
        <div className="am-row-line">
          <label className="am-label" htmlFor={selectId}>{hideTitle ? t("gpu.selectLabel") : t("gpu.title")}</label>
          <button type="button" className="chip-btn" disabled={refreshing || busy} onClick={() => void applyGpu(setRefreshing, () => gpuSettings.refresh())}>
            <IconRefresh size={13} className={refreshing ? "spin" : undefined} /><span>{t("gpu.refresh")}</span>
          </button>
        </div>
        <select id={selectId} className="gpu-select" disabled={!gpu || gpu.envOverride || busy} value={gpu ? preferenceToOptionValue(gpu.preference) : "auto"} onChange={(e) => void applyGpu(setBusy, () => gpuSettings.setPreference(optionValueToPreference(e.target.value)))}>
          <option value="auto">{t("gpu.auto")}</option>
          {(gpu?.gpus ?? []).map((g) => <option key={g.id} value={preferenceToOptionValue({ mode: "device", id: g.id })}>{gpuOptionLabel(g, t)}</option>)}
          {gpu && missing && gpu.preference.mode === "device" && <option value={preferenceToOptionValue(gpu.preference)}>{t("gpu.missingOption", { id: gpu.preference.id })}</option>}
          <option value="software">{t("gpu.software")}</option>
        </select>
        {selected && <div className="gpu-meta">{selected.backend}{selected.detail ? ` · ${selected.detail}` : ""}</div>}
        <div className="am-hint">{hint}</div>
        {err && <div className="sp-invalid" role="alert">{err}</div>}
      </div>
    </div>
  );
}

const CHANNELS: UpdateChannel[] = ["stable", "prerelease"];

function UpdateProxy({ current, busy }: { current: string; busy: boolean }) {
  const t = useT();
  const preset = "https://gh-proxy.org/";
  const [value, setValue] = useState(current);
  const [custom, setCustom] = useState(current !== "" && current !== preset);
  const [error, setError] = useState(false);
  async function save(proxy: string) {
    setError(false);
    try {
      if (!await api.updates?.setProxy(proxy)) setError(true);
    } catch { setError(true); }
  }
  return (
    <div className="am-row am-stack">
      <div className="am-row-line">
        <span className="am-label">{t("update.proxy")}</span>
        <select disabled={busy} aria-label={t("update.proxy")} value={custom ? "custom" : current}
          onChange={(e) => {
            const next = e.currentTarget.value;
            setCustom(next === "custom");
            setError(false);
            if (next !== "custom") void save(next);
            else setValue("");
          }}>
          <option value="">{t("update.direct")}</option>
          <option value={preset}>GH-Proxy</option>
          <option value="custom">{t("update.custom")}</option>
        </select>
      </div>
      {custom && <form className="am-row-line" onSubmit={(e) => { e.preventDefault(); void save(value); }}>
        <input type="url" required disabled={busy} aria-label={t("update.proxy")} placeholder="https://proxy.example.com/"
          value={value} onChange={(e) => setValue(e.currentTarget.value)} />
        <button disabled={busy || !value.trim()}>{t("update.applyProxy")}</button>
      </form>}
      <div className="am-hint">{error ? t("update.invalidProxy") : t("update.proxyHint")}</div>
    </div>
  );
}

export function UpdateGroup() {
  const t = useT();
  const u = useStore((s) => s.update);
  const updates = api.updates;
  const autoId = useId();
  if (!u?.enabled || !updates) return null;
  const release = "release" in u ? u.release : null;
  const pct = u.state === "downloading" && u.total > 0 ? Math.min(100, Math.floor((u.received * 100) / u.total)) : 0;
  const showRestartHint = u.canInstall && (u.state === "available" || (u.state === "failed" && release));
  return (
    <div className="am-group">
      <div className="am-row am-stack">
        <div className="am-row-line"><span className="am-label">{t("update.title")}</span><UpdateButton u={u} /></div>
        <div className={`am-update ${u.state}`} role={u.state === "failed" ? "alert" : undefined}>
          <span>{updateStateText(u)}</span>
          {release?.prerelease && <span className="badge warn">{t("update.prereleaseBadge")}</span>}
          {release && <button className="am-link" onClick={() => void updates.openPage().catch(() => {})}>{t("update.notes")}</button>}
        </div>
        {u.state === "downloading" && <div className="am-progress" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}><div style={{ width: `${pct}%` }} /></div>}
        {showRestartHint && <div className="am-hint">{t("update.restartHint")}</div>}
        {!u.canInstall && release && <div className="am-hint">{t("update.manualHint")}</div>}
      </div>
      <div className="am-row am-stack">
        <div className="am-row-line">
          <span className="am-label">{t("update.channel")}</span>
          <div className="segmented lang-switch" role="group" aria-label={t("update.channel")}>
            {CHANNELS.map((c) => <button key={c} className={u.channel === c ? "active" : ""} aria-pressed={u.channel === c} onClick={() => void updates.setChannel(c).catch(() => {})}>{t(`update.channel.${c}` as const)}</button>)}
          </div>
        </div>
        <div className="am-hint">{t(`update.channelHint.${u.channel}` as const)}</div>
      </div>
      {u.proxy != null && <UpdateProxy key={u.proxy} current={u.proxy}
        busy={["downloading", "installing", "checking"].includes(u.state)} />}
      <div className="am-row" data-tooltip={t("update.autoHint")}>
        <label className="am-label" htmlFor={autoId}>{t("update.auto")}</label>
        <input id={autoId} type="checkbox" className="switch" checked={u.autoCheck} onChange={(e) => void updates.setAutoCheck(e.target.checked).catch(() => {})} />
      </div>
    </div>
  );
}

function updateStateText(u: UpdateStatus): string {
  switch (u.state) {
    case "idle": case "checking": case "upToDate": return t(`update.${u.state}`);
    case "available": return t("update.available", { version: u.release.version });
    case "downloading": return t("update.downloading", { version: u.release.version, pct: u.total > 0 ? Math.min(100, Math.floor((u.received * 100) / u.total)) : 0 });
    case "installing": return t("update.installing", { version: u.release.version });
    case "failed": {
      const reason = updateProblemText(u.problem);
      return u.release ? t("update.failedInstall", { version: u.release.version, reason }) : t("update.failedCheck", { reason });
    }
  }
}

function UpdateButton({ u }: { u: UpdateStatus }) {
  const t = useT();
  const updates = api.updates;
  if (!updates || u.state === "downloading" || u.state === "installing") return null;
  const release = "release" in u ? u.release : null;
  if (release) {
    const manual = !u.canInstall || (u.state === "failed" && u.problem.kind === "noPermission");
    return <button className="chip-btn accent" onClick={() => void updates.install().catch(() => {})}>{manual ? t("update.download") : t(u.state === "failed" ? "update.retry" : "update.install")}</button>;
  }
  return (
    <button className="chip-btn" disabled={u.state === "checking"} onClick={() => void updates.check().catch(() => {})}>
      <IconRefresh size={13} className={u.state === "checking" ? "spin" : undefined} /><span>{t("update.check")}</span>
    </button>
  );
}

export const breakablePath = (path: string): ReactNode[] =>
  path.split(/(?<=[\\/])/).map((part, i) => <span key={i}>{part}<wbr /></span>);

export function CopyButton({ text, label, className }: { text: string; label?: string; className?: string }) {
  const t = useT();
  const [done, setDone] = useState(false);
  useEffect(() => {
    if (!done) return;
    const id = window.setTimeout(() => setDone(false), 1500);
    return () => clearTimeout(id);
  }, [done]);
  return (
    <button
      type="button"
      className={`chip-btn ${done ? "done" : ""}${className ? ` ${className}` : ""}`}
      onClick={() => void navigator.clipboard?.writeText(text).then(() => setDone(true), () => {})}
    >
      {done ? <IconCheck size={13} /> : <IconCopy size={13} />}<span>{done ? t("menu.copied") : (label ?? t("menu.copy"))}</span>
    </button>
  );
}

const Keys = ({ keys, children }: { keys: string[]; children: ReactNode }) => (
  <><span className="keys">{keys.map((k) => <kbd key={k}>{k}</kbd>)}</span><span>{children}</span></>
);

const LANGS: { id: Lang; label: string }[] = [{ id: "zh", label: "中文" }, { id: "en", label: "EN" }];

export function LangSwitch() {
  const lang = useLang();
  return (
    <div className="segmented lang-switch" role="group" aria-label="Language / 语言" data-tooltip="Language / 语言">
      {LANGS.map((l) => (
        <button key={l.id} className={lang === l.id ? "active" : ""} aria-pressed={lang === l.id} onClick={() => { setLang(l.id); void api.setLanguage(l.id).catch(() => {}); }}>
          {l.label}
        </button>
      ))}
    </div>
  );
}

export function ServerIndicator() {
  const t = useT();
  const status = useStore(serverStatus);
  const server = useStore((s) => s.server);
  const { open, close, toggle } = useMenu();
  const label = t(`server.${server.state}`);
  return (
    <div className="menu-anchor title-server">
      <button className={`server-ind ${status} ${server.state === "connecting" ? "trying" : ""} ${open ? "on" : ""}`} data-tooltip={`${t("server.title")} · ${label}`} aria-expanded={open} onClick={toggle}>
        <span className="dot" /><span className="server-ind-text">{t(`server.short.${status}`)}</span>
      </button>
      {open && <ServerPanel onClose={close} />}
    </div>
  );
}

function ServerPanel({ onClose }: { onClose: () => void }) {
  const t = useT();
  const status = useStore(serverStatus);
  const server = useStore((s) => s.server);
  const problem = useStore((s) => s.serverProblem);
  return (
    <Popover className="server-panel" onClose={onClose}>
      <div className="sp-head">
        <span className={`sp-icon ${status}`}><IconServer size={18} /></span>
        <div className="sp-head-text">
          <div className="pop-title">{t("server.title")}</div>
          <div className={`sp-state ${status}`}><span className="dot" />{t(`server.${server.state}`)}</div>
        </div>
      </div>
      {problem && status !== "connected" && (
        <div className="error-box left" role="alert">
          <IconWarn size={15} /><span>{problemText(problem)}<span className="block sp-retry">{t(server.state === "connecting" ? "server.retrying" : "server.retryLater")}</span></span>
        </div>
      )}
      <p className="sp-hint">{t("server.hint")}</p>
    </Popover>
  );
}
