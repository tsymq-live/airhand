import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode, type RefObject } from "react";
import { api, type DriverInstallState, type DriverRunState, type DriverStatus, type HostSettingsAction, type PairingRefresh, type ProxyMode, type ProxySettingsInput, type ProxyTestResult, type SecuritySettingsPatch } from "../lib/api";
import { bindCurrentHost, fmtCode, lockApp, logoutAccount, runHostSettingsAction, saveKeyboardSettings, saveProxySettings, saveSecuritySettings, setAppLockPassword, testProxySettings, toAccountError, unbindCurrentHost } from "../lib/actions";
import { ENHANCE_LEVELS } from "../lib/enhance";
import { getLang, useT } from "../lib/i18n";
import { physicalCode } from "../lib/input";
import { applyMacRemotePreset, defaultKeyboardSettings, formatHotkeyLabel, type CustomHotkeyAction, type CustomHotkeyRule, type KeyboardSettings, type LocalMacCmdMode, type LocalMacOptMode, type MacRemotePreset, type ModifierTarget } from "../lib/keyboard-settings";
import { OS } from "../lib/platform";
import { SCROLL_STYLES } from "../lib/scroll-style";
import { serverStatus, store, useStore, type SettingsTab } from "../lib/store";
import { breakablePath, CopyButton, GpuGroup, LangSwitch, UpdateGroup } from "./AppMenu";
import { IconCpu, IconEye, IconEyeOff, IconGlobe, IconInfo, IconKeyboard, IconLink, IconLock, IconLogout, IconMoon, IconRefresh, IconServer, IconSettings, IconShield, IconTrash, IconUser, IconUserPlus, IconVirtualScreen, IconWarn } from "./Icons";
import { Logo } from "./Logo";

const MOD_ONLY_CODES = new Set(["ControlLeft", "ControlRight", "ShiftLeft", "ShiftRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight"]);
const AUTO_LOCK_OPTIONS = [0, 1, 5, 10, 15, 30, 60] as const;
const PAIRING_REFRESH_OPTIONS: PairingRefresh[] = ["never", "afterSession", "hourly", "daily", "weekly"];
const PROXY_MODES: ProxyMode[] = ["none", "system", "http", "https", "socks5"];
const MODIFIER_TARGETS: ModifierTarget[] = ["ctrl", "alt", "meta", "capsLock"];
const MAC_REMOTE_PRESETS: MacRemotePreset[] = ["default", "swapCtrlCmd", "swapAltCmd", "custom"];

function SwitchRow({ label, hint, checked, disabled, extra, id, onChange }: {
  label: ReactNode; hint?: ReactNode; checked: boolean; disabled?: boolean; extra?: ReactNode; id?: string; onChange: (v: boolean) => void;
}) {
  const switchEl = <input id={id} type="checkbox" className="switch" checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />;
  const control = extra ? <span className="sp-tools">{extra}{switchEl}</span> : switchEl;
  const labelEl = id ? <label className="am-label" htmlFor={id}>{label}</label> : <span className="am-label">{label}</span>;
  if (!hint) return <div className="am-row">{labelEl}{control}</div>;
  return (
    <div className="am-row am-stack">
      <div className="am-row-line">{labelEl}{control}</div>
      <div className="am-hint">{hint}</div>
    </div>
  );
}

function SettingsPasswordInput({
  value,
  placeholder,
  disabled,
  invalid,
  autoComplete,
  withIcon = false,
  inputRef,
  onChange,
}: {
  value: string;
  placeholder: string;
  disabled?: boolean;
  invalid?: boolean;
  autoComplete?: string;
  withIcon?: boolean;
  inputRef?: RefObject<HTMLInputElement | null>;
  onChange: (value: string) => void;
}) {
  const t = useT();
  const [show, setShow] = useState(false);
  return (
    <div className={`input-wrap${withIcon ? " has-icon" : ""}`}>
      {withIcon && <IconLock size={15} className="input-leading-icon" />}
      <input
        ref={inputRef}
        type={show ? "text" : "password"}
        className={`input${invalid ? " invalid" : ""}`}
        placeholder={placeholder}
        value={value}
        disabled={disabled}
        autoComplete={autoComplete}
        onChange={(e) => onChange(e.target.value)}
      />
      <button
        type="button"
        className="input-eye-btn"
        disabled={disabled}
        aria-label={t(show ? "appLock.hidePassword" : "appLock.showPassword")}
        onClick={() => setShow((v) => !v)}
      >
        {show ? <IconEyeOff size={15} /> : <IconEye size={15} />}
      </button>
    </div>
  );
}

export function SettingsPage() {
  const t = useT();
  const tab = useStore((s) => s.settingsTab);
  const updateAvailable = useStore((s) => s.update?.enabled && s.update.state === "available");

  const tabs: { id: SettingsTab; label: string; icon: typeof IconSettings; dot?: boolean }[] = [
    { id: "general", label: t("settings.tab.general"), icon: IconSettings },
    { id: "keyboard", label: t("settings.tab.keyboard"), icon: IconKeyboard },
    { id: "security", label: t("settings.tab.security"), icon: IconShield },
    { id: "proxy", label: t("settings.tab.proxy"), icon: IconGlobe },
    { id: "about", label: t("settings.tab.about"), icon: IconInfo, dot: Boolean(updateAvailable) },
  ];

  return (
    <div className="settings-page">
      <div className="dl-header"><span className="dl-header-icon"><IconSettings size={24} /></span><h1>{t("home.nav.settings")}</h1></div>
      <div className="settings-tabs" role="tablist" aria-label={t("home.nav.settings")}>
        {tabs.map(({ id, label, icon: Icon, dot }) => (
          <button key={id} type="button" role="tab" aria-selected={tab === id} className={`settings-tab ${tab === id ? "active" : ""}`} onClick={() => store.setSettingsTab(id)}>
            <Icon size={15} /><span>{label}</span>{dot && <span className="home-nav-dot" />}
          </button>
        ))}
      </div>
      <div className="settings-grid">
        {tab === "general" && <GeneralSettingsTab />}
        {tab === "keyboard" && <KeyboardSettingsTab />}
        {tab === "security" && <SecuritySettingsTab />}
        {tab === "proxy" && <ProxySettingsTab />}
        {tab === "about" && <AboutSettingsTab />}
      </div>
    </div>
  );
}

function GeneralSettingsTab() {
  const t = useT();
  const app = useStore((s) => s.app);
  const enhance = useStore((s) => s.enhance);
  const localCursor = useStore((s) => s.localCursor);
  const scrollStyle = useStore((s) => s.scrollStyle);
  const host = useStore((s) => s.settings?.host ?? null);
  const account = useStore((s) => s.account);
  const [acctBusy, setAcctBusy] = useState(false);
  const [acctError, setAcctError] = useState<string | null>(null);
  const [hostBusy, setHostBusy] = useState(false);
  const [cursorId, autostartId, sleepId, awdlId] = [useId(), useId(), useId(), useId()];

  const signedIn = Boolean(account?.signedIn && account.user);
  const user = account?.user ?? null;
  const hostBound = account?.hostBound ?? null;
  const canBindHost = Boolean(api.account?.bindHost && api.account?.unbindHost);

  const runAcct = async (fn: () => Promise<unknown>) => {
    if (acctBusy) return;
    setAcctBusy(true); setAcctError(null);
    try { await fn(); } catch (err) { setAcctError(toAccountError(err).message); } finally { setAcctBusy(false); }
  };

  const triggerHost = async (action: HostSettingsAction, value?: boolean) => {
    if (hostBusy) return;
    setHostBusy(true);
    try { await runHostSettingsAction(action, value); } finally { setHostBusy(false); }
  };

  return (
    <>
      {api.account && (
        <section className="settings-card">
          <div className="settings-card-title">{t("account.title")}</div>
          <div className="am-group">
            {signedIn && user ? (
              <>
                <div className="am-row settings-account-row">
                  <div className="settings-account-info">
                    <div className="account-avatar settings-avatar">{(user.displayName || user.username).slice(0, 1).toUpperCase()}</div>
                    <div className="settings-account-meta">
                      <div className="am-value">{user.displayName || user.username}</div>
                      <div className="muted small">@{user.username}{user.role ? ` · ${user.role}` : ""}</div>
                    </div>
                  </div>
                  <button type="button" className="chip-btn" disabled={acctBusy} onClick={() => void runAcct(logoutAccount)}>
                    <IconLogout size={13} /><span>{t("account.logout")}</span>
                  </button>
                </div>
                {canBindHost && (
                  <div className="am-row">
                    <span className="am-label"><IconLink size={14} /><span>{t("account.hostBinding")}</span></span>
                    <span className="sp-tools">
                      <span className="muted small">{hostBound ? t("account.boundTo", { username: hostBound.username }) : t("account.unbound")}</span>
                      <button type="button" className={hostBound ? "chip-btn" : "chip-btn accent"} disabled={acctBusy} onClick={() => void runAcct(() => hostBound ? unbindCurrentHost() : bindCurrentHost())}>
                        {hostBound ? t("account.unbindHost") : t("account.bindHost")}
                      </button>
                    </span>
                  </div>
                )}
              </>
            ) : (
              <div className="am-row settings-account-row">
                <div className="settings-account-info">
                  <span className="settings-account-badge"><IconUser size={18} /></span>
                  <div className="settings-account-meta">
                    <div className="am-value">{t("account.notSignedIn")}</div>
                    <div className="muted small">{t("account.notSignedInHint")}</div>
                  </div>
                </div>
                <div className="settings-account-actions">
                  <button type="button" className="chip-btn accent" onClick={() => store.openAuth("login")}>{t("account.signInNow")}</button>
                  <button type="button" className="chip-btn" onClick={() => store.openAuth("register")}><IconUserPlus size={12} /><span>{t("account.registerNow")}</span></button>
                </div>
              </div>
            )}
            {acctError && <div className="am-row"><span className="sp-invalid">{acctError}</span></div>}
          </div>
        </section>
      )}

      <section className="settings-card">
        <div className="settings-card-title">{t("home.settingsGeneral")}</div>
        <div className="am-group">
          <div className="am-row"><span className="am-label">{t("menu.name")}</span><span className="am-value">{app?.hostname || t("common.thisComputer")}</span></div>
          <div className="am-row"><span className="am-label">{t("menu.language")}</span><LangSwitch /></div>
          {host && host.autostart !== null && (
            <SwitchRow id={autostartId} label={t("settings.general.autostart")} hint={t("settings.general.autostartHint")} checked={host.autostart} disabled={hostBusy} onChange={(v) => void triggerHost("setAutostart", v)} />
          )}
          {host && host.preventSleep !== null && (
            <SwitchRow id={sleepId} label={t("settings.general.preventSleep")} hint={t("settings.general.preventSleepHint")} checked={host.preventSleep} disabled={hostBusy} onChange={(v) => void triggerHost("setPreventSleep", v)} />
          )}
          {host && host.pauseAwdl !== null && (
            <SwitchRow
              id={awdlId} label={t("settings.general.pauseAwdl")} hint={t("settings.general.pauseAwdlHint")}
              checked={host.pauseAwdl} disabled={hostBusy} onChange={(v) => void triggerHost("setPauseAwdl", v)}
              extra={<button type="button" className="chip-btn" disabled={hostBusy} onClick={() => void triggerHost("repairAwdl")}>{t("settings.general.repairAwdl")}</button>}
            />
          )}
          {app?.configPath && (
            <div className="am-row am-stack">
              <div className="am-row-line"><span className="am-label">{t("menu.config")}</span><CopyButton text={app.configPath} /></div>
              <div className="am-path">{breakablePath(app.configPath)}</div>
            </div>
          )}
        </div>
      </section>

      {api.gpuSettings && <section className="settings-card"><div className="settings-card-title">{t("gpu.title")}</div><GpuGroup hideTitle /></section>}

      {api.kind !== "web" && <DriversCard />}

      <section className="settings-card">
        <div className="settings-card-title">{t("home.settingsDisplay")}</div>
        <div className="am-group">
          <div className="am-row">
            <span className="am-label">{t("quality.enhance")}</span>
            <div className="segmented lang-switch" role="group" aria-label={t("quality.enhance")}>
              {ENHANCE_LEVELS.map((l) => <button key={l} type="button" className={enhance === l ? "active" : ""} onClick={() => store.setEnhance(l)}>{t(`quality.enhance.${l}`)}</button>)}
            </div>
          </div>
          <SwitchRow id={cursorId} label={t("mouse.localCursor")} checked={localCursor} onChange={(v) => store.setLocalCursor(v)} />
          <div className="am-row">
            <span className="am-label">{t("scale.scrollStyle")}</span>
            <div className="segmented lang-switch" role="group" aria-label={t("scale.scrollStyle")}>
              {SCROLL_STYLES.map((m) => <button key={m} type="button" className={scrollStyle === m ? "active" : ""} onClick={() => store.setScrollStyle(m)}>{t(`scroll.${m}`)}</button>)}
            </div>
          </div>
        </div>
      </section>
    </>
  );
}

type Translate = ReturnType<typeof useT>;

const DRIVER_ERROR_KEYS = {
  needAdmin: "settings.drivers.err.needAdmin",
  needRestart: "settings.drivers.err.needRestart",
  deviceMissing: "settings.drivers.err.deviceMissing",
  noDriver: "settings.drivers.err.noDriver",
  vddPathMissing: "settings.drivers.err.vddPathMissing",
  foreignVdd: "settings.drivers.err.foreignVdd",
  declined: "settings.drivers.err.declined",
  installFailed: "settings.drivers.err.installFailed",
  driverIncompatible: "settings.drivers.err.driverIncompatible",
  interfaceUnavailable: "settings.drivers.err.interfaceUnavailable",
  filterMissing: "settings.drivers.err.filterMissing",
  permissionDenied: "settings.drivers.err.permissionDenied",
  moduleNotLoaded: "settings.drivers.err.moduleNotLoaded",
  unsupportedArch: "settings.drivers.err.unsupportedArch",
  unsupportedOs: "settings.drivers.err.unsupportedOs",
  queryStatusFailed: "settings.drivers.err.queryStatusFailed",
  runtimeError: "settings.drivers.err.runtimeError",
} as const;

function driverInstallTone(state: DriverInstallState): string {
  switch (state) {
    case "installed":
    case "builtIn":
      return "good";
    case "external":
      return "soft-good";
    case "notInstalled":
      return "warn";
    default:
      return "muted";
  }
}

function driverRunTone(state: DriverRunState, needsReboot: boolean): string {
  switch (state) {
    case "running":
      return "good";
    case "standby":
      return needsReboot ? "warn" : "soft-good";
    case "stopped":
      return needsReboot ? "warn" : "muted";
    case "error":
      return "error";
    default:
      return "muted";
  }
}

function driverRunLabel(kind: "vdd" | "usbip", status: DriverStatus, t: Translate): string {
  if (status.runState === "running" && status.activeCount > 0) {
    return t(kind === "vdd" ? "settings.drivers.run.runningVdd" : "settings.drivers.run.runningUsbip", {
      n: status.activeCount,
    });
  }
  return t(`settings.drivers.run.${status.runState}`);
}

function driverErrorMessage(status: DriverStatus, t: Translate): string {
  const code = status.errorCode ?? "";
  if (code.startsWith("CM_PROB_")) {
    return t("settings.drivers.err.pnpProblem", { code });
  }
  if (Object.hasOwn(DRIVER_ERROR_KEYS, code)) {
    return t(DRIVER_ERROR_KEYS[code as keyof typeof DRIVER_ERROR_KEYS]);
  }
  return status.error || code;
}

function DriverRow({ kind, status, t }: { kind: "vdd" | "usbip"; status: DriverStatus; t: Translate }) {
  const title = t(kind === "vdd" ? "settings.drivers.vdd" : "settings.drivers.usbip");
  const basePurpose = t(kind === "vdd" ? "settings.drivers.vddPurpose" : "settings.drivers.usbipPurpose");
  const purpose = status.detail ? `${basePurpose} · ${status.detail}` : basePurpose;
  const meta = status.version ? `${status.name} · ${status.version}` : status.name;
  const hasIssue = Boolean(status.error || status.errorCode);
  const friendly = hasIssue ? driverErrorMessage(status, t) : "";
  const rawDetail = hasIssue
    ? status.error && status.error !== friendly
      ? status.errorCode && !status.error.includes(status.errorCode)
        ? `[${status.errorCode}] ${status.error}`
        : status.error
      : status.errorCode && status.errorCode !== friendly
        ? status.errorCode
        : null
    : null;
  const copyText = hasIssue
    ? [status.name, status.version, friendly, status.errorCode, status.error].filter(Boolean).join(" | ")
    : "";

  return (
    <div className="driver-row">
      <div className="driver-row-head">
        <div className="driver-title-wrap">
          <span className="driver-icon">
            {kind === "vdd" ? <IconVirtualScreen size={16} /> : <IconCpu size={16} />}
          </span>
          <div>
            <div className="driver-title">{title}</div>
            <div className="driver-meta">{meta}</div>
          </div>
        </div>
        <div className="driver-badges">
          <span className={`driver-pill ${driverInstallTone(status.installState)}`}>
            {t(`settings.drivers.install.${status.installState}`)}
          </span>
          <span className={`driver-pill ${driverRunTone(status.runState, status.needsReboot)}`}>
            {driverRunLabel(kind, status, t)}
          </span>
        </div>
      </div>
      <div className="driver-purpose">{purpose}</div>
      {status.needsReboot && (
        <div className="driver-reboot-tag">
          <IconWarn size={13} />
          <span>{t("settings.drivers.needsReboot")}</span>
        </div>
      )}
      {hasIssue && (
        <div className={`driver-error ${status.runState === "error" ? "error" : "warn"}`}>
          <div className="driver-error-head">
            <span>{t("settings.drivers.errorLabel")}</span>
            <CopyButton text={copyText} />
          </div>
          <div>{friendly}</div>
          {rawDetail && <div className="driver-error-detail">{rawDetail}</div>}
        </div>
      )}
    </div>
  );
}

function DriversCard() {
  const t = useT();
  const host = useStore((s) => s.settings?.host ?? null);
  const drivers = host?.drivers ?? null;
  const [refreshing, setRefreshing] = useState(false);
  const autoRefreshedRef = useRef(false);

  useEffect(() => {
    if (!host || drivers || autoRefreshedRef.current) return;
    autoRefreshedRef.current = true;
    setRefreshing(true);
    void runHostSettingsAction("refreshDrivers").catch(() => {}).finally(() => setRefreshing(false));
  }, [host, drivers]);

  const handleRefresh = async () => {
    if (refreshing || !host) return;
    setRefreshing(true);
    try {
      await runHostSettingsAction("refreshDrivers");
    } catch {
      // Driver probe errors are reported inside DriverStatus; keep UI responsive on transient failures.
    } finally {
      setRefreshing(false);
    }
  };

  return (
    <section className="settings-card">
      <div className="settings-card-head">
        <div className="settings-card-title">{t("settings.drivers.title")}</div>
        <button type="button" className="chip-btn" disabled={refreshing || !host} onClick={() => void handleRefresh()}>
          <IconRefresh size={13} className={refreshing ? "spin" : undefined} />
          <span>{t("settings.drivers.refresh")}</span>
        </button>
      </div>
      <div className="am-group">
        {drivers ? (
          <>
            <DriverRow kind="vdd" status={drivers.virtualDisplay} t={t} />
            <DriverRow kind="usbip" status={drivers.usbip} t={t} />
          </>
        ) : (
          <div className="am-row"><span className="muted small">{t("settings.drivers.loading")}</span></div>
        )}
      </div>
    </section>
  );
}

function KeyboardSettingsTab() {
  const t = useT();
  const web = api.kind === "web";
  const kb = useStore((s) => s.settings?.keyboard ?? defaultKeyboardSettings());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [recording, setRecording] = useState(false);
  const [draftRule, setDraftRule] = useState<Pick<CustomHotkeyRule, "code" | "ctrl" | "alt" | "shift" | "meta"> | null>(null);
  const [draftAction, setDraftAction] = useState<CustomHotkeyAction>("passthrough");

  const save = async (next: KeyboardSettings) => {
    setBusy(true); setError(null);
    try { await saveKeyboardSettings(next); }
    catch (err) { setError(err instanceof Error ? err.message : String(err)); }
    finally { setBusy(false); }
  };

  const setPassthrough = <K extends keyof KeyboardSettings["passthrough"]>(key: K, value: KeyboardSettings["passthrough"][K]) =>
    void save({ ...kb, passthrough: { ...kb.passthrough, [key]: value } });

  useEffect(() => {
    if (!recording) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault(); e.stopPropagation();
      const code = physicalCode(e);
      if (!code) return;
      if (code === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) return setRecording(false);
      if (MOD_ONLY_CODES.has(code) && !(code.startsWith("Meta") && !e.ctrlKey && !e.altKey && !e.shiftKey)) return;
      setDraftRule({ code, ctrl: e.ctrlKey, alt: e.altKey, shift: e.shiftKey, meta: e.metaKey });
      setRecording(false);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [recording]);

  const masterId = useId();
  const ptDisabled = !kb.passthrough.enabled || busy;
  const isMacLocal = OS === "mac";

  const passthroughItems: { key: keyof KeyboardSettings["passthrough"]; title: string; hint: string; desktopOnly?: boolean }[] = [
    { key: "altTab", title: t("settings.keyboard.item.altTab"), hint: t("settings.keyboard.item.altTabHint") },
    { key: "metaKey", title: t("settings.keyboard.item.metaKey"), hint: t("settings.keyboard.item.metaKeyHint") },
    { key: "altF4", title: t("settings.keyboard.item.altF4"), hint: t("settings.keyboard.item.altF4Hint") },
    { key: "printScreen", title: t("settings.keyboard.item.printScreen"), hint: t("settings.keyboard.item.printScreenHint") },
    { key: "ctrlShiftEsc", title: t("settings.keyboard.item.ctrlShiftEsc"), hint: t("settings.keyboard.item.ctrlShiftEscHint") },
    { key: "f11", title: t("settings.keyboard.item.f11"), hint: t("settings.keyboard.item.f11Hint") },
    { key: "spotlight", title: t("settings.keyboard.item.spotlight"), hint: t("settings.keyboard.item.spotlightHint") },
    { key: "escape", title: t("settings.keyboard.item.escape"), hint: t("settings.keyboard.item.escapeHint") },
    { key: "consoleTabSwitch", title: t("settings.keyboard.item.tabSwitch"), hint: t("settings.keyboard.item.tabSwitchHint"), desktopOnly: true },
    { key: "consoleTabManage", title: t("settings.keyboard.item.tabManage"), hint: t("settings.keyboard.item.tabManageHint"), desktopOnly: true },
  ];

  return (
    <>
      {error && <div className="settings-banner error">{error}</div>}
      <section className="settings-card">
        <div className="settings-card-title">{t("settings.keyboard.passthroughTitle")}</div>
        <div className="am-group">
          <SwitchRow id={masterId} label={t("settings.keyboard.passthroughMaster")} hint={t("settings.keyboard.passthroughMasterHint")} checked={kb.passthrough.enabled} disabled={busy} onChange={(v) => setPassthrough("enabled", v)} />
          {passthroughItems.filter((item) => !item.desktopOnly || !web).map((item) => (
            <SwitchRow key={item.key} label={item.title} hint={item.hint} checked={kb.passthrough[item.key]} disabled={ptDisabled} onChange={(v) => setPassthrough(item.key, v)} />
          ))}
        </div>
      </section>

      <section className="settings-card">
        <div className="settings-card-title">{t("settings.keyboard.customTitle")}</div>
        <div className="am-group">
          <div className="am-row am-stack">
            <div className="am-hint">{t("settings.keyboard.customHint")}</div>
            <div className="hotkey-recorder">
              <button type="button" className={`chip-btn ${recording ? "accent" : ""}`} onClick={() => setRecording((r) => !r)}>
                {recording ? t("settings.keyboard.recording") : draftRule ? formatHotkeyLabel(draftRule, isMacLocal) : t("settings.keyboard.recordPrompt")}
              </button>
              <select className="settings-select" aria-label={t("settings.keyboard.ruleAction")} value={draftAction} onChange={(e) => setDraftAction(e.target.value as CustomHotkeyAction)}>
                <option value="passthrough">{t("settings.keyboard.actionPassthrough")}</option>
                <option value="local">{t("settings.keyboard.actionLocal")}</option>
              </select>
              <button
                type="button" className="chip-btn accent" disabled={!draftRule || busy}
                onClick={() => {
                  if (!draftRule) return;
                  const rule: CustomHotkeyRule = { id: `rule-${Date.now()}`, ...draftRule, action: draftAction, enabled: true };
                  setDraftRule(null);
                  void save({ ...kb, customHotkeys: [...kb.customHotkeys, rule] });
                }}
              >{t("settings.keyboard.addRule")}</button>
            </div>
          </div>

          {kb.customHotkeys.length === 0 ? (
            <div className="am-row"><span className="muted small">{t("settings.keyboard.customEmpty")}</span></div>
          ) : kb.customHotkeys.map((rule) => (
            <div key={rule.id} className="am-row hotkey-rule-item">
              <span className="keys"><kbd>{formatHotkeyLabel(rule, isMacLocal)}</kbd></span>
              <span className="sp-tools">
                <select className="settings-select" value={rule.action} disabled={busy} onChange={(e) => void save({ ...kb, customHotkeys: kb.customHotkeys.map((r) => r.id === rule.id ? { ...r, action: e.target.value as CustomHotkeyAction } : r) })}>
                  <option value="passthrough">{t("settings.keyboard.actionPassthrough")}</option>
                  <option value="local">{t("settings.keyboard.actionLocal")}</option>
                </select>
                <input type="checkbox" className="switch" checked={rule.enabled} disabled={busy} onChange={(e) => void save({ ...kb, customHotkeys: kb.customHotkeys.map((r) => r.id === rule.id ? { ...r, enabled: e.target.checked } : r) })} />
                <button type="button" className="icon-btn" title={t("common.delete")} aria-label={t("common.delete")} disabled={busy} onClick={() => void save({ ...kb, customHotkeys: kb.customHotkeys.filter((r) => r.id !== rule.id) })}><IconTrash size={15} /></button>
              </span>
            </div>
          ))}
        </div>
      </section>

      <section className="settings-card">
        <div className="settings-card-title">{t("settings.keyboard.macTitle")}</div>
        <div className="am-group">
          <div className="am-row am-stack">
            <div className="am-row-line">
              <span className="am-label">{t("settings.keyboard.macRemotePreset")}</span>
              <select className="settings-select" value={kb.mac.remotePreset} disabled={busy} onChange={(e) => void save({ ...kb, mac: applyMacRemotePreset(kb.mac, e.target.value as MacRemotePreset) })}>
                {MAC_REMOTE_PRESETS.map((p) => <option key={p} value={p}>{t(`settings.keyboard.macPreset.${p}` as const)}</option>)}
              </select>
            </div>
            <div className="am-hint">{t("settings.keyboard.macRemoteHint")}</div>
          </div>

          <div className="am-row am-stack">
            <div className="settings-field-grid">
              {([
                ["remoteCtrl", t("settings.keyboard.modCtrl")],
                ["remoteAlt", t("settings.keyboard.modAlt")],
                ["remoteMeta", t("settings.keyboard.modMeta")],
                ["remoteCapsLock", t("settings.keyboard.modCapsLock")],
              ] as const).map(([field, label]) => (
                <label key={field} className="settings-field">
                  <span className="muted small">{label}</span>
                  <select className="settings-select" value={kb.mac[field]} disabled={busy} onChange={(e) => void save({ ...kb, mac: { ...kb.mac, remotePreset: "custom", [field]: e.target.value as ModifierTarget } })}>
                    {MODIFIER_TARGETS.map((target) => <option key={target} value={target}>{t(`settings.keyboard.target.${target}` as const)}</option>)}
                  </select>
                </label>
              ))}
            </div>
          </div>

          <div className="am-row am-stack">
            <div className="am-row-line">
              <span className="am-label">{t("settings.keyboard.localMacCmd")}</span>
              <select className="settings-select" value={kb.mac.localMacCmdMode} disabled={busy} onChange={(e) => void save({ ...kb, mac: { ...kb.mac, localMacCmdMode: e.target.value as LocalMacCmdMode } })}>
                <option value="default">{t("settings.keyboard.localCmd.default")}</option>
                <option value="swapCtrlCmd">{t("settings.keyboard.localCmd.swapCtrlCmd")}</option>
                <option value="cmdToCtrl">{t("settings.keyboard.localCmd.cmdToCtrl")}</option>
              </select>
            </div>
            <div className="am-hint">{t("settings.keyboard.localMacHint")}</div>
          </div>

          <div className="am-row">
            <span className="am-label">{t("settings.keyboard.localMacOpt")}</span>
            <select className="settings-select" value={kb.mac.localMacOptMode} disabled={busy} onChange={(e) => void save({ ...kb, mac: { ...kb.mac, localMacOptMode: e.target.value as LocalMacOptMode } })}>
              <option value="alt">{t("settings.keyboard.localOpt.alt")}</option>
              <option value="meta">{t("settings.keyboard.localOpt.meta")}</option>
            </select>
          </div>
        </div>
      </section>
    </>
  );
}

function formatTimestamp(unixSecs: number): string {
  if (!unixSecs) return "—";
  try { return new Intl.DateTimeFormat(getLang() === "zh" ? "zh-CN" : "en-US", { dateStyle: "short", timeStyle: "short" }).format(new Date(unixSecs * 1000)); }
  catch { return new Date(unixSecs * 1000).toLocaleString(); }
}

const secPatchOf = (s: SecuritySettingsPatch, partial: Partial<SecuritySettingsPatch>): SecuritySettingsPatch => ({
  allowRemoteControl: s.allowRemoteControl, pairingRefresh: s.pairingRefresh, allowClipboardSync: s.allowClipboardSync,
  dndEnabled: s.dndEnabled, dndStart: s.dndStart, dndEnd: s.dndEnd, appLockEnabled: s.appLockEnabled,
  autoLockMinutes: s.autoLockMinutes, appLockOnOpen: s.appLockOnOpen, lockOnEnd: s.lockOnEnd,
  remoteTerminal: s.remoteTerminal, privacyMode: s.privacyMode, ...partial,
});

function SecuritySettingsTab() {
  const t = useT();
  const web = api.kind === "web";
  const settings = useStore((s) => s.settings);
  const sec = settings?.security;
  const host = settings?.host;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showPairing, setShowPairing] = useState(false);
  const [pwFormOpen, setPwFormOpen] = useState(false);
  const [pendingEnableLock, setPendingEnableLock] = useState(false);
  const [curPw, setCurPw] = useState("");
  const [newPw, setNewPw] = useState("");
  const [confirmPw, setConfirmPw] = useState("");
  const [pwMessage, setPwMessage] = useState<string | null>(null);
  const [pwErrorField, setPwErrorField] = useState<"cur" | "new" | "confirm" | null>(null);
  const curPwRef = useRef<HTMLInputElement>(null);
  const newPwRef = useRef<HTMLInputElement>(null);
  const hasLockPassword = Boolean(sec?.hasLockPassword);

  useEffect(() => {
    if (hasLockPassword) setPendingEnableLock(false);
  }, [hasLockPassword]);

  useEffect(() => {
    if (!pwFormOpen) return;
    const id = requestAnimationFrame(() => {
      (hasLockPassword ? curPwRef.current : newPwRef.current)?.focus();
    });
    return () => cancelAnimationFrame(id);
  }, [pwFormOpen, hasLockPassword]);

  if (!sec) return <section className="settings-card"><div className="am-group"><div className="am-row"><span className="muted small">{t("common.loading")}</span></div></div></section>;

  const runBusy = async (fn: () => Promise<unknown>, onErr: (msg: string) => void = setError) => {
    setBusy(true); setError(null);
    try { await fn(); } catch (err) { onErr(err instanceof Error ? err.message : String(err)); } finally { setBusy(false); }
  };
  const updateSec = (partial: Partial<SecuritySettingsPatch>) => void runBusy(() => saveSecuritySettings(secPatchOf(sec, partial)));
  const triggerHost = (action: HostSettingsAction) => void runBusy(() => runHostSettingsAction(action));
  const closePwForm = () => {
    setCurPw("");
    setNewPw("");
    setConfirmPw("");
    setPwMessage(null);
    setPwErrorField(null);
    setPwFormOpen(false);
    setPendingEnableLock(false);
  };
  const localizeLockPwError = (raw: string): string => {
    const rateMatch = raw.match(/too many failed attempts.*?(\d+)\s*s/i);
    if (rateMatch) return t("appLock.rateLimited", { secs: Number(rateMatch[1]) });
    if (/current app lock password is incorrect/i.test(raw)) {
      setPwErrorField("cur");
      return t("settings.security.curPwIncorrect");
    }
    if (/at least 4 characters/i.test(raw)) {
      setPwErrorField("new");
      return t("settings.security.pwTooShort");
    }
    return raw;
  };
  const handleToggleAppLock = (nextEnabled: boolean) => {
    if (nextEnabled) {
      if (!sec.hasLockPassword) {
        setPendingEnableLock(true);
        setPwFormOpen(true);
        setPwMessage(null);
        setPwErrorField(null);
      } else {
        updateSec({ appLockEnabled: true });
      }
    } else if (pendingEnableLock) {
      closePwForm();
    } else {
      updateSec({ appLockEnabled: false });
    }
  };
  const saveLockPassword = (e?: FormEvent) => {
    e?.preventDefault();
    if (busy) return;
    setPwMessage(null);
    setPwErrorField(null);
    if (sec.hasLockPassword && !curPw) {
      setPwErrorField("cur");
      setPwMessage(t("settings.security.curPwRequired"));
      curPwRef.current?.focus();
      return;
    }
    if ([...newPw].length < 4) {
      setPwErrorField("new");
      setPwMessage(t("settings.security.pwTooShort"));
      newPwRef.current?.focus();
      return;
    }
    if (newPw !== confirmPw) {
      setPwErrorField("confirm");
      setPwMessage(t("settings.security.pwMismatch"));
      return;
    }
    void runBusy(async () => {
      const hadPw = sec.hasLockPassword;
      const shouldEnable = !hadPw || pendingEnableLock;
      const updated = await setAppLockPassword(hadPw ? curPw : null, newPw);
      if (shouldEnable && !updated.appLockEnabled && updated.hasLockPassword) {
        await saveSecuritySettings(secPatchOf(updated, { appLockEnabled: true }));
      }
      closePwForm();
    }, (msg) => setPwMessage(localizeLockPwError(msg)));
  };
  const clearLockPassword = () => {
    if (busy) return;
    setPwMessage(null);
    setPwErrorField(null);
    if (!curPw) {
      setPwErrorField("cur");
      setPwMessage(t("settings.security.curPwRequired"));
      curPwRef.current?.focus();
      return;
    }
    void runBusy(async () => {
      await setAppLockPassword(curPw, null);
      closePwForm();
    }, (msg) => setPwMessage(localizeLockPwError(msg)));
  };

  const formattedCode = host?.code ? fmtCode(String(host.code).padStart(6, "0")) : "—";
  const lockSwitchChecked = sec.appLockEnabled || pendingEnableLock;
  const lockActive = sec.appLockEnabled && sec.hasLockPassword;
  const lockHint = !sec.hasLockPassword
    ? t(pendingEnableLock ? "settings.security.appLockSetupHint" : "settings.security.appLockNeedPassword")
    : t("settings.security.appLockEnabledHint");

  return (
    <>
      {error && <div className="settings-banner error">{error}</div>}
      {!web && (
        <section className="settings-card">
          <div className="settings-card-title">{t("settings.security.remoteControlTitle")}</div>
          <div className="am-group">
            <SwitchRow label={t("settings.security.allowRemoteControl")} hint={t("settings.security.allowRemoteControlHint")} checked={sec.allowRemoteControl} disabled={busy} onChange={(v) => updateSec({ allowRemoteControl: v })} />
            {host && host.activeControllers > 0 && (
              <div className="am-row">
                <span className="am-label">{t("settings.security.activeControllers", { n: host.activeControllers })}</span>
                <button type="button" className="chip-btn" disabled={busy} onClick={() => triggerHost("kickAll")}>{t("settings.security.kickAll")}</button>
              </div>
            )}
            <SwitchRow label={t("settings.security.lockOnEnd")} checked={sec.lockOnEnd} disabled={busy} onChange={(v) => updateSec({ lockOnEnd: v })} />
            <SwitchRow label={t("settings.security.remoteTerminal")} checked={sec.remoteTerminal} disabled={busy} onChange={(v) => updateSec({ remoteTerminal: v })} />
            {host?.supportsPrivacyMode && (
              <SwitchRow label={t("settings.security.privacyMode")} hint={t("settings.security.privacyModeHint")} checked={sec.privacyMode} disabled={busy} onChange={(v) => updateSec({ privacyMode: v })} />
            )}
          </div>
        </section>
      )}

      {!web && (
        <section className="settings-card">
          <div className="settings-card-title">{t("settings.security.codesTitle")}</div>
          <div className="am-group">
            <div className="am-row">
              <span className="am-label">{t("settings.security.controlCode")}</span>
              <span className="sp-tools">
                <span className="am-value mono">{formattedCode}</span>
                {host?.code && <CopyButton text={String(host.code).padStart(6, "0")} />}
                <button type="button" className="chip-btn" disabled={busy} onClick={() => store.setConfirm({ kind: "newCode" })}><IconRefresh size={13} /><span>{t("settings.security.refreshCode")}</span></button>
              </span>
            </div>
            <div className="am-row am-stack">
              <div className="am-row-line">
                <span className="am-label"><span>{t("settings.security.pairingCode")}</span>{host?.pairingLocked && <span className="badge warn">{t("settings.security.pairingLocked")}</span>}</span>
                <span className="sp-tools">
                  <span className="am-value mono">{host?.pairing ? (showPairing ? host.pairing : "••••••") : "—"}</span>
                  {host?.pairing && <button type="button" className="chip-btn" onClick={() => setShowPairing((v) => !v)}>{showPairing ? t("settings.security.hide") : t("settings.security.show")}</button>}
                  {host?.pairing && <CopyButton text={host.pairing} />}
                  <button type="button" className="chip-btn" disabled={busy} onClick={() => triggerHost("newPairingCode")}><IconRefresh size={13} /><span>{t("settings.security.refreshPairing")}</span></button>
                </span>
              </div>
              <div className="am-row-line">
                <span className="muted small">{t("settings.security.pairedCount", { n: host?.paired ?? 0 })}</span>
                {(host?.paired ?? 0) > 0 && <button type="button" className="chip-btn" disabled={busy} onClick={() => store.setConfirm({ kind: "forgetPaired", n: host?.paired ?? 0 })}>{t("settings.security.forgetPaired")}</button>}
              </div>
            </div>
            <div className="am-row am-stack">
              <div className="am-row-line">
                <span className="am-label">{t("settings.security.pairingRefresh")}</span>
                <select className="settings-select" value={sec.pairingRefresh} disabled={busy} onChange={(e) => updateSec({ pairingRefresh: e.target.value as PairingRefresh })}>
                  {PAIRING_REFRESH_OPTIONS.map((opt) => <option key={opt} value={opt}>{t(`settings.security.refresh.${opt}` as const)}</option>)}
                </select>
              </div>
              <div className="am-hint">{t("settings.security.pairingUpdatedAt", { time: formatTimestamp(sec.pairingUpdatedAt) })}</div>
            </div>
          </div>
        </section>
      )}

      <section className="settings-card">
        <div className="settings-card-title">{t("settings.security.clipboardAndDndTitle")}</div>
        <div className="am-group">
          <SwitchRow label={t("settings.security.allowClipboardSync")} hint={t(web ? "settings.security.allowClipboardSyncWebHint" : "settings.security.allowClipboardSyncHint")} checked={sec.allowClipboardSync} disabled={busy} onChange={(v) => updateSec({ allowClipboardSync: v })} />
          {!web && (
            <>
              <SwitchRow
                label={<><IconMoon size={14} /><span>{t("settings.security.dnd")}</span>{sec.dndActive && <span className="dnd-badge">{t("settings.security.dndActiveNow")}</span>}</>}
                hint={t("settings.security.dndHint")} checked={sec.dndEnabled} disabled={busy} onChange={(v) => updateSec({ dndEnabled: v })}
              />
              {sec.dndEnabled && (
                <div className="am-row">
                  <span className="am-label">{t("settings.security.dndWindow")}</span>
                  <span className="sp-tools">
                    <input type="time" className="settings-time" aria-label={t("settings.security.dndStart")} value={sec.dndStart} disabled={busy} onChange={(e) => e.target.value && updateSec({ dndStart: e.target.value })} />
                    <span className="muted small">—</span>
                    <input type="time" className="settings-time" aria-label={t("settings.security.dndEnd")} value={sec.dndEnd} disabled={busy} onChange={(e) => e.target.value && updateSec({ dndEnd: e.target.value })} />
                  </span>
                </div>
              )}
            </>
          )}
        </div>
      </section>

      <section className="settings-card">
        <div className="settings-card-title">{t("settings.security.appLockTitle")}</div>
        <div className="am-group">
          <SwitchRow
            label={<><IconLock size={14} /><span>{t("settings.security.appLockEnabled")}</span></>}
            hint={lockHint}
            checked={lockSwitchChecked}
            disabled={busy}
            onChange={handleToggleAppLock}
            extra={lockActive ? <button type="button" className="chip-btn" disabled={busy} onClick={lockApp}>{t("settings.security.lockNow")}</button> : undefined}
          />
          {!sec.hasLockPassword && pwFormOpen && (
            <div className="am-row am-stack">
              <form
                className="settings-pw-form"
                onSubmit={saveLockPassword}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.stopPropagation();
                    closePwForm();
                  }
                }}
              >
                <SettingsPasswordInput
                  withIcon
                  inputRef={newPwRef}
                  placeholder={t("settings.security.newPwPlaceholder")}
                  value={newPw}
                  disabled={busy}
                  invalid={pwErrorField === "new"}
                  autoComplete="new-password"
                  onChange={(v) => {
                    setNewPw(v);
                    if (pwMessage) setPwMessage(null);
                    if (pwErrorField === "new" || pwErrorField === "confirm") setPwErrorField(null);
                  }}
                />
                <SettingsPasswordInput
                  withIcon
                  placeholder={t("settings.security.confirmPwPlaceholder")}
                  value={confirmPw}
                  disabled={busy}
                  invalid={pwErrorField === "confirm"}
                  autoComplete="new-password"
                  onChange={(v) => {
                    setConfirmPw(v);
                    if (pwMessage) setPwMessage(null);
                    if (pwErrorField === "confirm") setPwErrorField(null);
                  }}
                />
                {pwMessage && <span className="sp-invalid" role="alert">{pwMessage}</span>}
                <div className="settings-pw-actions">
                  <button type="submit" className="chip-btn accent" disabled={busy}>{t("settings.security.saveAndEnablePw")}</button>
                  <button type="button" className="chip-btn" disabled={busy} onClick={closePwForm}>{t("common.cancel")}</button>
                </div>
              </form>
            </div>
          )}
          {lockActive && (
            <>
              <div className="am-row">
                <span className="am-label">{t("settings.security.autoLockMinutes")}</span>
                <select className="settings-select" value={sec.autoLockMinutes} disabled={busy} onChange={(e) => updateSec({ autoLockMinutes: Number(e.target.value) })}>
                  {AUTO_LOCK_OPTIONS.map((m) => <option key={m} value={m}>{m === 0 ? t("settings.security.autoLockNever") : t("settings.security.autoLockEvery", { n: m })}</option>)}
                </select>
              </div>
              <SwitchRow label={t("settings.security.appLockOnOpen")} checked={sec.appLockOnOpen} disabled={busy} onChange={(v) => updateSec({ appLockOnOpen: v })} />
            </>
          )}
          {sec.hasLockPassword && (
            <div className="am-row am-stack">
              <div className="am-row-line">
                <span className="am-label">{t("settings.security.pwConfigured")}</span>
                {!pwFormOpen && (
                  <button
                    type="button"
                    className="chip-btn"
                    disabled={busy}
                    onClick={() => {
                      setPwFormOpen(true);
                      setPwMessage(null);
                      setPwErrorField(null);
                    }}
                  >
                    {t("settings.security.changePw")}
                  </button>
                )}
              </div>
              {pwFormOpen && (
                <form
                  className="settings-pw-form"
                  onSubmit={saveLockPassword}
                  onKeyDown={(e) => {
                    if (e.key === "Escape") {
                      e.stopPropagation();
                      closePwForm();
                    }
                  }}
                >
                  <SettingsPasswordInput
                    withIcon
                    inputRef={curPwRef}
                    placeholder={t("settings.security.curPwPlaceholder")}
                    value={curPw}
                    disabled={busy}
                    invalid={pwErrorField === "cur"}
                    autoComplete="current-password"
                    onChange={(v) => {
                      setCurPw(v);
                      if (pwMessage) setPwMessage(null);
                      if (pwErrorField === "cur") setPwErrorField(null);
                    }}
                  />
                  <SettingsPasswordInput
                    withIcon
                    inputRef={newPwRef}
                    placeholder={t("settings.security.newPwPlaceholder")}
                    value={newPw}
                    disabled={busy}
                    invalid={pwErrorField === "new"}
                    autoComplete="new-password"
                    onChange={(v) => {
                      setNewPw(v);
                      if (pwMessage) setPwMessage(null);
                      if (pwErrorField === "new" || pwErrorField === "confirm") setPwErrorField(null);
                    }}
                  />
                  <SettingsPasswordInput
                    withIcon
                    placeholder={t("settings.security.confirmPwPlaceholder")}
                    value={confirmPw}
                    disabled={busy}
                    invalid={pwErrorField === "confirm"}
                    autoComplete="new-password"
                    onChange={(v) => {
                      setConfirmPw(v);
                      if (pwMessage) setPwMessage(null);
                      if (pwErrorField === "confirm") setPwErrorField(null);
                    }}
                  />
                  {pwMessage && <span className="sp-invalid" role="alert">{pwMessage}</span>}
                  <div className="settings-pw-actions">
                    <button type="submit" className="chip-btn accent" disabled={busy}>{t("settings.security.savePw")}</button>
                    <button type="button" className="chip-btn danger" disabled={busy} onClick={clearLockPassword}>{t("settings.security.clearPw")}</button>
                    <button type="button" className="chip-btn" disabled={busy} onClick={closePwForm}>{t("common.cancel")}</button>
                  </div>
                </form>
              )}
            </div>
          )}
        </div>
      </section>
    </>
  );
}

function ProxySettingsTab() {
  const t = useT();
  const remoteProxy = useStore((s) => s.settings?.proxy ?? null);
  const [mode, setMode] = useState<ProxyMode>(remoteProxy?.mode ?? "none");
  const [host, setHost] = useState(remoteProxy?.host ?? "");
  const [port, setPort] = useState(remoteProxy?.port ? String(remoteProxy.port) : "");
  const [username, setUsername] = useState(remoteProxy?.username ?? "");
  const [password, setPassword] = useState("");
  const [clearPassword, setClearPassword] = useState(false);
  const [noProxy, setNoProxy] = useState(remoteProxy?.noProxy ?? "localhost,127.0.0.1,::1");
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<ProxyTestResult | null>(null);
  const [savedNotice, setSavedNotice] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!remoteProxy) return;
    setMode(remoteProxy.mode); setHost(remoteProxy.host); setPort(remoteProxy.port ? String(remoteProxy.port) : "");
    setUsername(remoteProxy.username); setNoProxy(remoteProxy.noProxy); setPassword(""); setClearPassword(false);
  }, [remoteProxy]);

  if (api.kind === "web") {
    return (
      <section className="settings-card">
        <div className="settings-card-title">{t("settings.proxy.title")}</div>
        <div className="am-group"><div className="am-row"><span className="muted small">{t("settings.proxy.webHint")}</span></div></div>
      </section>
    );
  }

  const manual = mode === "http" || mode === "https" || mode === "socks5";
  const buildInput = (): ProxySettingsInput => {
    const portNum = Number(port.trim());
    return {
      mode, host: host.trim(),
      port: Number.isInteger(portNum) && portNum > 0 && portNum <= 65535 ? portNum : 0,
      username: username.trim(), password: clearPassword ? "" : password.length > 0 ? password : undefined, noProxy: noProxy.trim(),
    };
  };

  const handleSave = async () => {
    setBusy(true); setError(null); setSavedNotice(false);
    try { await saveProxySettings(buildInput()); setPassword(""); setClearPassword(false); setSavedNotice(true); }
    catch (err) { setError(err instanceof Error ? err.message : String(err)); }
    finally { setBusy(false); }
  };

  const handleTest = async () => {
    setTesting(true); setError(null); setTestResult(null);
    try { setTestResult(await testProxySettings(buildInput())); }
    catch (err) { setTestResult({ ok: false, rttMs: null, udpSupported: null, message: err instanceof Error ? err.message : String(err) }); }
    finally { setTesting(false); }
  };

  return (
    <section className="settings-card">
      <div className="settings-card-title">{t("settings.proxy.title")}</div>
      <div className="am-group">
        <div className="am-row am-stack">
          <div className="am-row-line">
            <span className="am-label">{t("settings.proxy.mode")}</span>
            <div className="segmented lang-switch" role="group" aria-label={t("settings.proxy.mode")}>
              {PROXY_MODES.map((m) => (
                <button key={m} type="button" className={mode === m ? "active" : ""} onClick={() => { setMode(m); setTestResult(null); setSavedNotice(false); }}>
                  {t(`settings.proxy.mode.${m}` as const)}
                </button>
              ))}
            </div>
          </div>
          <div className="am-hint">{t(mode === "socks5" ? "settings.proxy.socks5Hint" : "settings.proxy.modeHint")}</div>
        </div>

        {manual && (
          <>
            <div className="am-row am-stack">
              <div className="settings-field-grid">
                <label className="settings-field"><span className="muted small">{t("settings.proxy.host")}</span><input type="text" className="input" autoComplete="off" spellCheck={false} placeholder="127.0.0.1" value={host} onChange={(e) => setHost(e.target.value)} /></label>
                <label className="settings-field"><span className="muted small">{t("settings.proxy.port")}</span><input type="number" min={1} max={65535} className="input" placeholder={mode === "socks5" ? "1080" : "8080"} value={port} onChange={(e) => setPort(e.target.value)} /></label>
                <label className="settings-field"><span className="muted small">{t("settings.proxy.username")}</span><input type="text" className="input" placeholder={t("settings.proxy.optional")} value={username} onChange={(e) => setUsername(e.target.value)} /></label>
                <label className="settings-field">
                  <span className="muted small">{t("settings.proxy.password")}</span>
                  <SettingsPasswordInput
                    withIcon={false}
                    disabled={busy}
                    autoComplete="new-password"
                    placeholder={remoteProxy?.hasPassword && !clearPassword ? t("settings.proxy.passwordSaved") : t("settings.proxy.optional")}
                    value={password}
                    onChange={(v) => { setPassword(v); if (clearPassword) setClearPassword(false); }}
                  />
                </label>
              </div>
              {remoteProxy?.hasPassword && !clearPassword && (
                <div><button type="button" className="chip-btn" onClick={() => { setClearPassword(true); setPassword(""); }}>{t("settings.proxy.clearPassword")}</button></div>
              )}
            </div>
            <div className="am-row am-stack">
              <span className="am-label">{t("settings.proxy.noProxy")}</span>
              <input type="text" className="input" autoComplete="off" spellCheck={false} placeholder="localhost,127.0.0.1,::1,*.local" value={noProxy} onChange={(e) => setNoProxy(e.target.value)} />
              <div className="am-hint">{t("settings.proxy.noProxyHint")}</div>
            </div>
          </>
        )}

        {error && <div className="am-row"><span className="sp-invalid">{error}</span></div>}
        {testResult && (
          <div className="am-row">
            <div className={`proxy-test-result ${testResult.ok ? "ok" : "fail"}`}>
              <strong>{t(testResult.ok ? "settings.proxy.testOk" : "settings.proxy.testFail")}</strong>
              {testResult.rttMs !== null && <span> · {testResult.rttMs} ms</span>}
              {testResult.udpSupported !== null && <span> · {testResult.udpSupported ? "UDP OK" : "UDP Unavailable"}</span>}
              <div className="muted small">{testResult.message}</div>
            </div>
          </div>
        )}
        <div className="am-row">
          <span className="muted small">{savedNotice ? t("settings.proxy.saved") : ""}</span>
          <span className="sp-tools">
            <button type="button" className="chip-btn" disabled={testing || busy} onClick={() => void handleTest()}>{t(testing ? "settings.proxy.testing" : "settings.proxy.testBtn")}</button>
            <button type="button" className="chip-btn accent" disabled={busy} onClick={() => void handleSave()}>{t("settings.proxy.saveBtn")}</button>
          </span>
        </div>
      </div>
    </section>
  );
}

function AboutSettingsTab() {
  const t = useT();
  const web = api.kind === "web";
  const app = useStore((s) => s.app);
  const server = useStore((s) => s.server);
  const status = useStore(serverStatus);
  const canUninstall = useStore((s) => Boolean(s.settings?.host.canUninstall));

  return (
    <>
      <section className="settings-card">
        <div className="settings-card-title">{t("home.nav.about")}</div>
        <div className="settings-about-card">
          <Logo size={36} />
          <div className="settings-about-meta">
            <div className="settings-about-name">Airhand Plus</div>
            <div className="muted small">{t(web ? "menu.versionWeb" : "menu.version", { version: app?.version ?? "0.4.2" })}</div>
          </div>
        </div>
        {!web && canUninstall && (
          <div className="am-group">
            <div className="am-row am-stack">
              <div className="am-row-line">
                <span className="am-label">{t("settings.about.uninstall")}</span>
                <button
                  type="button"
                  className="chip-btn danger"
                  onClick={() => void runHostSettingsAction("uninstall").catch(() => {})}
                >
                  <IconTrash size={13} />
                  <span>{t("settings.about.uninstall")}</span>
                </button>
              </div>
              <div className="am-hint">{t("settings.about.uninstallHint")}</div>
            </div>
          </div>
        )}
      </section>

      <section className="settings-card">
        <div className="settings-card-title">{t("home.settingsServer")}</div>
        <div className="am-group">
          <div className="am-row">
            <span className="am-label"><IconServer size={14} /><span>{t("server.title")}</span></span>
            <span className={`sp-state ${status}`} style={{ marginTop: 0 }}><span className="dot" />{t(`server.${server.state}`)}</span>
          </div>
          <div className="am-row"><span className="am-hint">{t("server.hint")}</span></div>
        </div>
      </section>

      <UpdateGroup />

      {!web && (
        <section className="settings-card">
          <div className="settings-card-title">{t("home.settingsShortcuts")}</div>
          <div className="am-keys settings-keys">
            {([
              [["Ctrl", "T"], t("shortcut.newTab")],
              [["Ctrl", "W"], t("shortcut.closeTab")],
              [["Ctrl", "Tab"], t("shortcut.nextTab")],
              [["Ctrl", "1~9"], t("shortcut.nthTab")],
              [["Ctrl", "Shift", "T"], t("shortcut.reopen")],
            ] as const).map(([keys, label]) => (
              <><span key={keys.join("+")} className="keys">{keys.map((k) => <kbd key={k}>{k}</kbd>)}</span><span>{label}</span></>
            ))}
          </div>
        </section>
      )}
    </>
  );
}
