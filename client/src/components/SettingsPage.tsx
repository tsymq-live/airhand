import { LocalTerminals } from "./LocalTerminals";
import { Wallpaper } from "./Wallpaper";
import { Fragment, useEffect, useId, useRef, useState, type FormEvent, type ReactNode, type RefObject } from "react";
import { api, type DriverInstallState, type DriverRunState, type DriverStatus, type HostSettingsAction, type PairingRefresh, type PrivacySettings, type PrivacySettingsChange, type ProxyMode, type ProxySettingsInput, type ProxyTestResult, type SecuritySettingsPatch } from "../lib/api";
import { fmtCode, lockApp, logoutAccount, runHostSettingsAction, saveGamepadSettings, saveKeyboardSettings, saveProxySettings, saveSecuritySettings, setAppLockPassword, testProxySettings } from "../lib/actions";
import { ENHANCE_LEVELS } from "../lib/enhance";
import { BUTTONS, defaultGamepadSettings, gamepads, MAX_DEADZONE, type GamepadSettings, type InspectedPad } from "../lib/gamepad";
import { getLang, useT, type MsgKey } from "../lib/i18n";
import { physicalCode } from "../lib/input";
import { applyMacRemotePreset, defaultKeyboardSettings, formatHotkeyLabel, type CustomHotkeyAction, type CustomHotkeyRule, type KeyboardSettings, type LocalMacCmdMode, type LocalMacOptMode, type MacRemotePreset, type ModifierTarget } from "../lib/keyboard-settings";
import { createTapTrigger } from "../lib/logs";
import { accountErrorText } from "../lib/messages";
import { APP_VERSION, OS } from "../lib/platform";
import { SCROLL_STYLES } from "../lib/scroll-style";
import { sliderStyle } from "../lib/slider";
import { serverStatus, store, useStore, type SettingsTab } from "../lib/store";
import { breakablePath, CopyButton, GpuGroup, LangSwitch, UpdateGroup } from "./AppMenu";
import { IconController, IconCpu, IconEye, IconEyeOff, IconGlobe, IconInfo, IconKeyboard, IconLock, IconLogout, IconMoon, IconRefresh, IconServer, IconSettings, IconShield, IconTrash, IconUser, IconUserPlus, IconVirtualScreen, IconWarn } from "./Icons";
import { Logo } from "./Logo";
import { ToolbarPositionPicker } from "./SessionToolbar";

const MOD_ONLY_CODES = new Set(["ControlLeft", "ControlRight", "ShiftLeft", "ShiftRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight"]);
const AUTO_LOCK_OPTIONS = [0, 1, 5, 10, 15, 30, 60] as const;
const PAIRING_REFRESH_OPTIONS: PairingRefresh[] = ["never", "afterSession", "hourly", "daily", "weekly"];
const PROXY_MODES: ProxyMode[] = ["none", "system", "http", "https", "socks5"];
const MODIFIER_TARGETS: ModifierTarget[] = ["ctrl", "alt", "meta", "capsLock"];
const MAC_REMOTE_PRESETS: MacRemotePreset[] = ["default", "swapCtrlCmd", "swapAltCmd", "custom"];
const DEFAULT_KEYBOARD_SETTINGS = defaultKeyboardSettings();
const DEFAULT_GAMEPAD_SETTINGS = defaultGamepadSettings();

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
    { id: "gamepad", label: t("settings.tab.gamepad"), icon: IconController },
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
        {tab === "gamepad" && <GamepadSettingsTab />}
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
  const remoteSoundId = useId();
  const playRemoteSound = useStore((s) => s.playRemoteSound);
  const softwareCursorId = useId();
  const softwareCursor = useStore((s) => s.softwareCursor);
  const systemCursor = useStore((s) => s.systemCursor);
  const scrollStyle = useStore((s) => s.scrollStyle);
  const host = useStore((s) => s.settings?.host ?? null);
  const account = useStore((s) => s.account);
  const [acctBusy, setAcctBusy] = useState(false);
  const [acctError, setAcctError] = useState<string | null>(null);
  const [hostBusy, setHostBusy] = useState(false);
  const [cursorId, systemCursorId, autostartId, sleepId, awdlId] = [useId(), useId(), useId(), useId(), useId()];

  const signedIn = Boolean(account?.signedIn && account.user);
  const user = account?.user ?? null;

  const runAcct = async (fn: () => Promise<unknown>) => {
    if (acctBusy) return;
    setAcctBusy(true); setAcctError(null);
    try { await fn(); } catch (err) { setAcctError(accountErrorText(err)); } finally { setAcctBusy(false); }
  };

  const triggerHost = async (action: HostSettingsAction, value?: boolean) => {
    if (hostBusy) return;
    setHostBusy(true);
    try { await runHostSettingsAction(action, value); } finally { setHostBusy(false); }
  };

  // macOS 的登录项也能在系统设置里改。只在进入本页、切回本页时查，不在后台轮询。
  useEffect(() => {
    if (OS !== "mac") return;
    const refresh = () => {
      void runHostSettingsAction("refreshAutostart").catch(() => {});
    };
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, []);

  return (
    <>
      {api.account && (
        <section className="settings-card">
          <div className="settings-card-title">{t("account.title")}</div>
          <div className="am-group">
            {signedIn && user ? (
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
          <Wallpaper />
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
          <SwitchRow id={remoteSoundId} label={t("sound.default")} hint={t("sound.defaultHint")} checked={playRemoteSound} onChange={(v) => store.setPlayRemoteSound(v)} />
          <SwitchRow id={systemCursorId} label={t("mouse.systemCursor")} checked={systemCursor} onChange={(v) => store.setSystemCursor(v)} />
          <SwitchRow id={softwareCursorId} label={t("mouse.softwareCursor")} hint={t("mouse.softwareCursor.hint")} disabled={systemCursor} checked={softwareCursor && !systemCursor} onChange={(v) => store.setSoftwareCursor(v)} />
          <SwitchRow id={cursorId} label={t("mouse.localCursor")} checked={localCursor} onChange={(v) => store.setLocalCursor(v)} />
          <div className="am-row">
            <span className="am-label">{t("scale.scrollStyle")}</span>
            <div className="segmented lang-switch" role="group" aria-label={t("scale.scrollStyle")}>
              {SCROLL_STYLES.map((m) => <button key={m} type="button" className={scrollStyle === m ? "active" : ""} onClick={() => store.setScrollStyle(m)}>{t(`scroll.${m}`)}</button>)}
            </div>
          </div>
          <div className="am-row am-stack">
            <div className="am-row-line">
              <span className="am-label">{t("toolbar.position")}</span>
              <ToolbarPositionPicker />
            </div>
            <div className="am-hint">{t("toolbar.hint")}</div>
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

const LINUX_UINPUT_UDEV_CMD =
  'echo \'KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"\' | sudo tee /etc/udev/rules.d/60-airhand-uinput.rules && sudo udevadm control --reload-rules && sudo udevadm trigger';

function usbipInstallMode(status: DriverStatus): "install" | "repair" | null {
  if (OS !== "win" || status.needsReboot) return null;
  if (status.installState === "notInstalled") return "install";
  if (status.installState === "installed" && (status.runState === "error" || status.runState === "stopped")) {
    return "repair";
  }
  return null;
}

function linuxUsbipCommand(status: DriverStatus): string | null {
  if (OS !== "linux") return null;
  if (status.errorCode === "moduleNotLoaded") return "sudo modprobe uinput";
  if (status.errorCode === "permissionDenied") return LINUX_UINPUT_UDEV_CMD;
  return null;
}

function useDriversControl() {
  const t = useT();
  const host = useStore((s) => s.settings?.host ?? null);
  const drivers = host?.drivers ?? null;
  const [refreshing, setRefreshing] = useState(false);
  const [installingUsbip, setInstallingUsbip] = useState(false);
  const [installError, setInstallError] = useState<string | null>(null);
  const autoRefreshedRef = useRef(false);

  useEffect(() => {
    if (!host || drivers || autoRefreshedRef.current) return;
    autoRefreshedRef.current = true;
    setRefreshing(true);
    void runHostSettingsAction("refreshDrivers").catch(() => {}).finally(() => setRefreshing(false));
  }, [host, drivers]);

  const handleRefresh = async () => {
    if (refreshing || installingUsbip || !host) return;
    setRefreshing(true);
    setInstallError(null);
    try {
      await runHostSettingsAction("refreshDrivers");
    } catch {
      // Driver probe errors are reported inside DriverStatus; keep UI responsive on transient failures.
    } finally {
      setRefreshing(false);
    }
  };

  const handleInstallUsbip = async () => {
    if (installingUsbip || refreshing || !host) return;
    setInstallingUsbip(true);
    setInstallError(null);
    try {
      await runHostSettingsAction("installUsbip");
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      setInstallError(/declined/i.test(raw) ? t("settings.drivers.installDeclined") : raw);
    } finally {
      setInstallingUsbip(false);
    }
  };

  return { host, drivers, refreshing, installingUsbip, installError, handleRefresh, handleInstallUsbip };
}

function DriverRow({
  kind,
  status,
  t,
  installing,
  onInstallUsbip,
}: {
  kind: "vdd" | "usbip";
  status: DriverStatus;
  t: Translate;
  installing?: boolean;
  onInstallUsbip?: () => void;
}) {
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
  const installMode = kind === "usbip" && onInstallUsbip ? usbipInstallMode(status) : null;
  const linuxCmd = kind === "usbip" ? linuxUsbipCommand(status) : null;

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
      {linuxCmd && (
        <div className="driver-cmd">
          <div className="driver-cmd-head">
            <span>{t("settings.drivers.linuxCmdLabel")}</span>
            <CopyButton text={linuxCmd} />
          </div>
          <code className="driver-cmd-code">{linuxCmd}</code>
        </div>
      )}
      {installMode && (
        <div className="driver-actions">
          <button type="button" className="chip-btn accent" disabled={installing} onClick={onInstallUsbip}>
            {installing
              ? t("settings.drivers.installing")
              : t(installMode === "install" ? "settings.drivers.installBtn" : "settings.drivers.repairBtn")}
          </button>
        </div>
      )}
    </div>
  );
}

function DriversCard() {
  const t = useT();
  const { host, drivers, refreshing, installingUsbip, installError, handleRefresh, handleInstallUsbip } = useDriversControl();

  return (
    <section className="settings-card">
      <div className="settings-card-head">
        <div className="settings-card-title">{t("settings.drivers.title")}</div>
        <button type="button" className="chip-btn" disabled={refreshing || installingUsbip || !host} onClick={() => void handleRefresh()}>
          <IconRefresh size={13} className={refreshing ? "spin" : undefined} />
          <span>{t("settings.drivers.refresh")}</span>
        </button>
      </div>
      <div className="am-group">
        {installError && <div className="am-row"><span className="sp-invalid">{installError}</span></div>}
        {drivers ? (
          <>
            <DriverRow kind="vdd" status={drivers.virtualDisplay} t={t} />
            <DriverRow kind="usbip" status={drivers.usbip} t={t} installing={installingUsbip} onInstallUsbip={() => void handleInstallUsbip()} />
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
  const kb = useStore((s) => s.settings?.keyboard) ?? DEFAULT_KEYBOARD_SETTINGS;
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

const PAD_BUTTON_LABELS: readonly [string, number][] = [
  ["A", BUTTONS.a],
  ["B", BUTTONS.b],
  ["X", BUTTONS.x],
  ["Y", BUTTONS.y],
  ["LB", BUTTONS.leftShoulder],
  ["RB", BUTTONS.rightShoulder],
  ["Back", BUTTONS.back],
  ["Start", BUTTONS.start],
  ["Guide", BUTTONS.guide],
  ["↑", BUTTONS.dpadUp],
  ["↓", BUTTONS.dpadDown],
  ["←", BUTTONS.dpadLeft],
  ["→", BUTTONS.dpadRight],
  ["LS", BUTTONS.leftThumb],
  ["RS", BUTTONS.rightThumb],
];

function stickCoordNorm(v: number): number {
  return v < 0 ? v / 32768 : v / 32767;
}

function StickVisualizer({
  label,
  rawX,
  rawY,
  outX,
  outY,
  deadzone,
}: {
  label: string;
  rawX: number;
  rawY: number;
  outX: number;
  outY: number;
  deadzone: number;
}) {
  const px = stickCoordNorm(outX);
  const py = stickCoordNorm(outY);
  const active = outX !== 0 || outY !== 0;
  return (
    <div className="gp-stick-col">
      <div className="gp-stick-pad" aria-label={label}>
        <div className="gp-stick-axis-x" />
        <div className="gp-stick-axis-y" />
        {deadzone > 0 && (
          <div
            className="gp-stick-deadzone"
            style={{ width: `${deadzone}%`, height: `${deadzone}%` }}
          />
        )}
        <div
          className="gp-stick-raw"
          style={{
            left: `${(rawX * 0.5 + 0.5) * 100}%`,
            top: `${(-rawY * 0.5 + 0.5) * 100}%`,
          }}
        />
        <div
          className={`gp-stick-dot ${active ? "active" : ""}`}
          style={{
            left: `${(px * 0.5 + 0.5) * 100}%`,
            top: `${(-py * 0.5 + 0.5) * 100}%`,
          }}
        />
      </div>
      <div className="gp-stick-meta">
        <span className="muted small">{label}</span>
        <span className="gp-stick-coords">{outX}, {outY}</span>
      </div>
    </div>
  );
}

function GamepadTesterCard({ settings }: { settings: GamepadSettings }) {
  const t = useT();
  const [inspected, setInspected] = useState<InspectedPad[]>(() => gamepads.inspect());
  const [rumblingPad, setRumblingPad] = useState<number | null>(null);
  const rumbleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    setInspected(gamepads.inspect());
    const id = setInterval(() => {
      if (!document.hidden) setInspected(gamepads.inspect());
    }, 33);
    return () => {
      clearInterval(id);
      if (rumbleTimerRef.current) clearTimeout(rumbleTimerRef.current);
    };
  }, []);

  const triggerTestRumble = (pad: number) => {
    if (!gamepads.testRumble(pad, 450)) return;
    setRumblingPad(pad);
    if (rumbleTimerRef.current) clearTimeout(rumbleTimerRef.current);
    rumbleTimerRef.current = setTimeout(() => {
      rumbleTimerRef.current = null;
      setRumblingPad(null);
    }, 450);
  };

  return (
    <section className="settings-card">
      <div className="settings-card-title">{t("settings.gamepad.testerTitle")}</div>
      <div className="am-group">
        <div className="am-row"><span className="am-hint">{t("settings.gamepad.testerHint")}</span></div>
        {inspected.length === 0 ? (
          <div className="gp-empty">
            <IconController size={28} />
            <div className="gp-empty-title">{t("settings.gamepad.emptyTitle")}</div>
            <div className="am-hint">{t("settings.gamepad.emptyHint")}</div>
          </div>
        ) : (
          inspected.map((pad) => {
            const canTestRumble = pad.rumble && settings.rumbleEnabled && settings.rumbleIntensity > 0;
            const testing = rumblingPad === pad.pad;
            return (
              <div key={pad.pad} className="gp-pad-card">
                <div className="gp-pad-head">
                  <div className="gp-pad-title">
                    <span className="gp-slot">#{pad.pad + 1}</span>
                    <span className="gp-pad-name">{pad.name}</span>
                    <span className={`driver-pill ${pad.rumble ? "soft-good" : "muted"}`}>
                      {t(pad.rumble ? "settings.gamepad.rumbleSupported" : "settings.gamepad.rumbleUnsupported")}
                    </span>
                  </div>
                  <button
                    type="button"
                    className={`chip-btn ${testing ? "accent" : ""}`}
                    disabled={!canTestRumble || testing}
                    onClick={() => triggerTestRumble(pad.pad)}
                  >
                    {t(testing ? "settings.gamepad.rumbleTesting" : "settings.gamepad.testRumble")}
                  </button>
                </div>

                <div className="gp-tester-grid">
                  <div className="gp-sticks">
                    <StickVisualizer
                      label={t("settings.gamepad.leftStick")}
                      rawX={pad.rawLeftX}
                      rawY={pad.rawLeftY}
                      outX={pad.state.leftX}
                      outY={pad.state.leftY}
                      deadzone={settings.deadzone}
                    />
                    <StickVisualizer
                      label={t("settings.gamepad.rightStick")}
                      rawX={pad.rawRightX}
                      rawY={pad.rawRightY}
                      outX={pad.state.rightX}
                      outY={pad.state.rightY}
                      deadzone={settings.deadzone}
                    />
                  </div>

                  <div className="gp-triggers">
                    {([
                      ["LT", pad.state.leftTrigger],
                      ["RT", pad.state.rightTrigger],
                    ] as const).map(([label, val]) => (
                      <div key={label} className="gp-trigger-row">
                        <span className="gp-trigger-label">{label}</span>
                        <div className="gp-trigger-bar">
                          <div className="gp-trigger-fill" style={{ width: `${(val / 255) * 100}%` }} />
                        </div>
                        <span className="gp-trigger-val">{val}</span>
                      </div>
                    ))}
                  </div>
                </div>

                <div className="gp-buttons">
                  {PAD_BUTTON_LABELS.map(([label, bit]) => (
                    <span key={label} className={`gp-btn-pill ${(pad.state.buttons & bit) !== 0 ? "active" : ""}`}>
                      {label}
                    </span>
                  ))}
                </div>
              </div>
            );
          })
        )}
      </div>
    </section>
  );
}

function HostUsbipDriverCard() {
  const t = useT();
  const { host, drivers, refreshing, installingUsbip, installError, handleRefresh, handleInstallUsbip } = useDriversControl();

  return (
    <section className="settings-card">
      <div className="settings-card-head">
        <div className="settings-card-title">{t("settings.gamepad.hostDriverTitle")}</div>
        <button type="button" className="chip-btn" disabled={refreshing || installingUsbip || !host} onClick={() => void handleRefresh()}>
          <IconRefresh size={13} className={refreshing ? "spin" : undefined} />
          <span>{t("settings.drivers.refresh")}</span>
        </button>
      </div>
      <div className="am-group">
        <div className="am-row"><span className="am-hint">{t("settings.gamepad.hostDriverHint")}</span></div>
        {installError && <div className="am-row"><span className="sp-invalid">{installError}</span></div>}
        {drivers ? (
          <DriverRow kind="usbip" status={drivers.usbip} t={t} installing={installingUsbip} onInstallUsbip={() => void handleInstallUsbip()} />
        ) : (
          <div className="am-row"><span className="muted small">{t("settings.drivers.loading")}</span></div>
        )}
      </div>
    </section>
  );
}

function GamepadSettingsTab() {
  const t = useT();
  const saved = useStore((s) => s.settings?.gamepad) ?? DEFAULT_GAMEPAD_SETTINGS;
  const [draft, setDraft] = useState<GamepadSettings>(saved);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingRef = useRef<GamepadSettings | null>(null);
  const [rumbleId, intensityId, deadzoneId] = [useId(), useId(), useId()];

  useEffect(() => {
    if (!saveTimerRef.current) setDraft(saved);
  }, [saved]);

  useEffect(() => {
    return () => {
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
        if (pendingRef.current) {
          const toFlush = pendingRef.current;
          pendingRef.current = null;
          void saveGamepadSettings(toFlush).catch(() => {});
        }
      }
    };
  }, []);

  const persist = async (next: GamepadSettings) => {
    setBusy(true);
    setError(null);
    try {
      await saveGamepadSettings(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const commitNow = (next: GamepadSettings) => {
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    pendingRef.current = null;
    setDraft(next);
    gamepads.setSettings(next);
    void persist(next);
  };

  const scheduleSave = (next: GamepadSettings) => {
    setDraft(next);
    gamepads.setSettings(next);
    pendingRef.current = next;
    if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    saveTimerRef.current = setTimeout(() => {
      saveTimerRef.current = null;
      const toSave = pendingRef.current;
      pendingRef.current = null;
      if (toSave) void persist(toSave);
    }, 150);
  };

  const flushScheduled = () => {
    if (!saveTimerRef.current) return;
    clearTimeout(saveTimerRef.current);
    saveTimerRef.current = null;
    const toSave = pendingRef.current;
    pendingRef.current = null;
    if (toSave) void persist(toSave);
  };

  return (
    <>
      {error && <div className="settings-banner error">{error}</div>}
      <section className="settings-card">
        <div className="settings-card-title">{t("settings.gamepad.prefsTitle")}</div>
        <div className="am-group">
          <SwitchRow
            id={rumbleId}
            label={t("settings.gamepad.rumble")}
            hint={t("settings.gamepad.rumbleHint")}
            checked={draft.rumbleEnabled}
            disabled={busy}
            onChange={(v) => commitNow({ ...draft, rumbleEnabled: v })}
          />
          <div className="am-row">
            <label className="am-label" htmlFor={intensityId}>{t("settings.gamepad.rumbleIntensity")}</label>
            <div className="settings-range-wrap">
              <input
                id={intensityId}
                type="range"
                className="settings-range"
                min={0}
                max={100}
                step={5}
                value={draft.rumbleIntensity}
                style={sliderStyle(draft.rumbleIntensity, 0, 100)}
                disabled={!draft.rumbleEnabled}
                onChange={(e) => scheduleSave({ ...draft, rumbleIntensity: Number(e.target.value) })}
                onPointerUp={flushScheduled}
                onKeyUp={flushScheduled}
                onBlur={flushScheduled}
              />
              <span className="settings-range-val">{draft.rumbleIntensity}%</span>
            </div>
          </div>
          <div className="am-row am-stack">
            <div className="am-row-line">
              <label className="am-label" htmlFor={deadzoneId}>{t("settings.gamepad.deadzone")}</label>
              <div className="settings-range-wrap">
                <input
                  id={deadzoneId}
                  type="range"
                  className="settings-range"
                  min={0}
                  max={MAX_DEADZONE}
                  step={1}
                  value={draft.deadzone}
                  style={sliderStyle(draft.deadzone, 0, MAX_DEADZONE)}
                  onChange={(e) => scheduleSave({ ...draft, deadzone: Number(e.target.value) })}
                  onPointerUp={flushScheduled}
                  onKeyUp={flushScheduled}
                  onBlur={flushScheduled}
                />
                <span className="settings-range-val">{draft.deadzone}%</span>
              </div>
            </div>
            <div className="am-hint">{t("settings.gamepad.deadzoneHint")}</div>
          </div>
        </div>
      </section>

      <GamepadTesterCard settings={draft} />

      {api.kind !== "web" && <HostUsbipDriverCard />}
    </>
  );
}

function formatTimestamp(unixSecs: number): string {
  if (!unixSecs) return "—";
  try { return new Intl.DateTimeFormat(getLang() === "zh" ? "zh-CN" : "en-US", { dateStyle: "short", timeStyle: "short" }).format(new Date(unixSecs * 1000)); }
  catch { return new Date(unixSecs * 1000).toLocaleString(); }
}

const secPatchOf = (s: SecuritySettingsPatch, partial: Partial<SecuritySettingsPatch>): SecuritySettingsPatch => ({
  rememberWayland: s.rememberWayland ?? false,
  nativeWlr: s.nativeWlr ?? false,
  hostRoute: s.hostRoute ?? "auto", forceViewOnly: s.forceViewOnly ?? false,
  allowRemoteControl: s.allowRemoteControl, pairingRefresh: s.pairingRefresh, allowClipboardSync: s.allowClipboardSync, disableUsbInput: s.disableUsbInput ?? false,
  dndEnabled: s.dndEnabled, dndStart: s.dndStart, dndEnd: s.dndEnd, appLockEnabled: s.appLockEnabled,
  autoLockMinutes: s.autoLockMinutes, appLockOnOpen: s.appLockOnOpen, lockOnEnd: s.lockOnEnd,
  remoteTerminal: s.remoteTerminal, privacyMode: s.privacyMode, privacyOnStart: s.privacyOnStart, ...partial,
});

function SecuritySettingsTab() {
  const t = useT();
  const web = api.kind === "web";
  const settings = useStore((s) => s.settings);
  const sec = settings?.security;
  const host = settings?.host;
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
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
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true); setError(null);
    try { await fn(); } catch (err) { onErr(err instanceof Error ? err.message : String(err)); } finally { busyRef.current = false; setBusy(false); }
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
            {OS === "win" && !web && (
              <SwitchRow label={t("settings.security.usbInput")} hint={t("settings.security.usbInputHint")} checked={!sec.disableUsbInput} disabled={busy} onChange={(v) => updateSec({ disableUsbInput: !v })} />
            )}
            {!web && (
              <div className="am-row am-stack">
                <label className="am-row-line">
                  <span className="am-label">{t("settings.security.hostRoute")}</span>
                  <select className="settings-select" disabled={busy} value={sec.hostRoute ?? "auto"}
                    onChange={(e) => updateSec({ hostRoute: e.target.value as SecuritySettingsPatch["hostRoute"] })}>
                    <option value="auto">{t("settings.security.routeAuto")}</option>
                    <option value="preferDirect">{t("settings.security.routeDirect")}</option>
                    <option value="relayOnly">{t("settings.security.routeRelay")}</option>
                  </select>
                </label>
                <div className="am-hint">{t("settings.security.routeHint")}</div>
              </div>
            )}
            {!web && OS === "linux" && <SwitchRow label={t("settings.security.nativeWlr")} hint={t("settings.security.nativeWlrHint")}
              checked={sec.nativeWlr ?? false} disabled={busy} onChange={(v) => updateSec({ nativeWlr: v })} />}
            {!web && OS === "linux" && <SwitchRow label={t("settings.security.rememberWayland")} hint={t("settings.security.rememberWaylandHint")}
              checked={sec.rememberWayland ?? false} disabled={busy} onChange={(v) => updateSec({ rememberWayland: v })} />}
            {!web && <SwitchRow label={t("settings.security.forceViewOnly")} hint={t("settings.security.forceViewOnlyHint")}
              checked={sec.forceViewOnly ?? false} disabled={busy} onChange={(v) => updateSec({ forceViewOnly: v })} />}
            <SwitchRow label={t("settings.security.remoteTerminal")} extra={!web && sec.remoteTerminal ? <LocalTerminals /> : undefined} checked={sec.remoteTerminal} disabled={busy} onChange={(v) => updateSec({ remoteTerminal: v })} />
            {host?.supportsPrivacyMode && (
              <div className="am-row am-stack">
                <div className="am-row-line">
                  <span className="am-label">{t("settings.security.privacyMode")}</span>
                  <select
                    className="settings-select"
                    value={!sec.privacyMode ? "disabled" : sec.privacyOnStart ? "automatic" : "manual"}
                    disabled={busy}
                    onChange={(e) => {
                      const v = e.target.value;
                      updateSec({ privacyMode: v !== "disabled", privacyOnStart: v === "automatic" });
                    }}
                  >
                    <option value="disabled">{t("settings.security.privacyDisabled")}</option>
                    <option value="manual">{t("settings.security.privacyManual")}</option>
                    <option value="automatic">{t("settings.security.privacyAutomatic")}</option>
                  </select>
                </div>
                <div className="am-hint">{t(sec.privacyMode && sec.privacyOnStart ? "settings.security.privacyAutomaticHint" : "settings.security.privacyModeHint")}</div>
              </div>
            )}
            {host?.privacySettings && sec.privacyMode && <PrivacyMethodRows value={host.privacySettings} disabled={busy} />}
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
  const [physicalOnly, setPhysicalOnly] = useState(remoteProxy?.physicalOnly ?? false);
  const [smartTunRouting, setSmartTunRouting] = useState(remoteProxy?.smartTunRouting ?? true);
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<ProxyTestResult | null>(null);
  const [savedNotice, setSavedNotice] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const syncedProxyKeyRef = useRef<string | null>(null);

  useEffect(() => {
    if (!remoteProxy) return;
    const nextKey = `${remoteProxy.mode}|${remoteProxy.host}|${remoteProxy.port}|${remoteProxy.username}|${remoteProxy.hasPassword}|${remoteProxy.noProxy}`;
    if (syncedProxyKeyRef.current === nextKey) return;
    syncedProxyKeyRef.current = nextKey;
    setMode(remoteProxy.mode); setHost(remoteProxy.host); setPort(remoteProxy.port ? String(remoteProxy.port) : "");
    setPhysicalOnly(remoteProxy.physicalOnly ?? false);
    setUsername(remoteProxy.username); setNoProxy(remoteProxy.noProxy); setSmartTunRouting(remoteProxy.smartTunRouting ?? true); setPassword(""); setClearPassword(false);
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
      smartTunRouting,
      physicalOnly: mode !== "socks5" && smartTunRouting && physicalOnly,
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

        {mode !== "socks5" && (
          <SwitchRow
            label={t("settings.proxy.smartTun")}
            hint={t("settings.proxy.smartTunHint")}
            checked={smartTunRouting}
            disabled={busy}
            onChange={(v) => { setSmartTunRouting(v); setSavedNotice(false); }}
          />
        )}

        {mode !== "socks5" && smartTunRouting && (
          <SwitchRow
            label={t("settings.proxy.physicalOnly")}
            hint={t("settings.proxy.physicalOnlyHint")}
            checked={physicalOnly}
            disabled={busy}
            onChange={(v) => { setPhysicalOnly(v); setSavedNotice(false); }}
          />
        )}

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

async function privacyImage(file: File): Promise<string> {
  const limit = 32 * 1024 * 1024;
  if (file.size > limit || !["image/png", "image/jpeg", "image/webp"].includes(file.type)) throw new Error();
  const bitmap = await createImageBitmap(file);
  const canvas = document.createElement("canvas");
  try {
    const { width, height } = bitmap;
    const scale = Math.min(1, 3840 / Math.max(width, height), Math.sqrt((3840 * 2160) / (width * height)));
    canvas.width = Math.max(1, Math.floor(width * scale));
    canvas.height = Math.max(1, Math.floor(height * scale));
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error();
    ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  } finally {
    bitmap.close();
  }
  const png = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
  if (!png || png.size > limit) throw new Error();
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve((reader.result as string).split(",")[1]);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(png);
  });
}

function PrivacyMethodRows({ value, disabled }: { value: PrivacySettings; disabled: boolean }) {
  const t = useT();
  const id = useId();
  const picker = useRef<HTMLInputElement>(null);
  const [pending, setPending] = useState<number | null>(null);
  const [reading, setReading] = useState(false);
  const [message, setMessage] = useState<MsgKey | null>(null);
  const busy = disabled || reading || pending !== null;

  useEffect(() => {
    if (pending === null) return;
    if (value.revision !== pending) {
      setPending(null);
      setMessage(value.failed ? "settings.security.privacySaveFailed" : "settings.security.privacySaved");
      return;
    }
    const timer = window.setTimeout(() => {
      setPending(null);
      setMessage("settings.security.privacySaveFailed");
    }, 15000);
    return () => clearTimeout(timer);
  }, [pending, value.revision, value.failed]);

  const save = (change: PrivacySettingsChange) => {
    setMessage(null);
    const setMethod = api.settings?.setPrivacyMethod;
    if (!setMethod) {
      setMessage("settings.security.privacySaveFailed");
      return;
    }
    setPending(value.revision);
    void setMethod(change).catch(() => {
      setPending(null);
      setMessage("settings.security.privacySaveFailed");
    });
  };

  const choose = async (file: File) => {
    setReading(true);
    setMessage(null);
    try {
      save({ image: await privacyImage(file) });
    } catch {
      setMessage("settings.security.privacyInvalid");
    } finally {
      setReading(false);
    }
  };

  return (
    <div className="am-row am-stack" aria-busy={busy}>
      <div className="am-row-line">
        <span className="am-label" id={id}>{t("settings.security.privacyMethod")}</span>
        <div className="sp-tools privacy-choices" role="radiogroup" aria-labelledby={id} aria-describedby={`${id}-hint`}>
          {[true, false].map((saver) => (
            <label key={String(saver)} htmlFor={`${id}-${saver}`}>
              <input
                id={`${id}-${saver}`}
                type="radio"
                name="privacy_saver"
                checked={value.saver === saver}
                aria-disabled={busy}
                onChange={() => { if (!busy) save({ saver }); }}
              />
              <span>{t(saver ? "settings.security.privacySaver" : "settings.security.privacyIsolate")}</span>
            </label>
          ))}
        </div>
      </div>
      <div className="am-hint" id={`${id}-hint`}>
        {t(value.saver ? "settings.security.privacySaverHint" : value.vddUsable ? "settings.security.privacyIsolateHint" : "settings.security.privacyNoDriver")}
      </div>
      {value.saver && value.saverUsb != null && (
        <div className="am-stack">
          <label htmlFor={`${id}-saver-usb`}>
            <input
              id={`${id}-saver-usb`}
              type="checkbox"
              name="privacy_saver_usb"
              checked={value.saverUsb}
              aria-describedby={`${id}-usb-hint`}
              aria-disabled={busy}
              onChange={(e) => { if (!busy) save({ saverUsb: e.target.checked }); }}
            />
            <span>{" "}{t("settings.security.privacySaverUsb")}</span>
          </label>
          <div className="am-hint" id={`${id}-usb-hint`}>{t("settings.security.privacySaverUsbHint")}</div>
        </div>
      )}
      {value.saver && (
        <div className="sp-tools privacy-choices">
          <span className="am-hint">{t(value.image ? "settings.security.privacyCustom" : "settings.security.privacyBlack")}</span>
          <input
            ref={picker}
            hidden
            type="file"
            accept="image/png,image/jpeg,image/webp"
            onChange={(e) => {
              const file = e.target.files?.[0];
              e.target.value = "";
              if (file) void choose(file);
            }}
          />
          <button type="button" className="chip-btn" disabled={busy} onClick={() => picker.current?.click()}>
            {t("settings.security.privacyChoose")}
          </button>
          {value.image && (
            <button type="button" className="chip-btn" disabled={busy} onClick={() => save({ image: null })}>
              {t("settings.security.privacyClear")}
            </button>
          )}
        </div>
      )}
      <div className="am-hint" role="status">
        {busy ? t("settings.security.privacySaving") : message ? t(message) : t("settings.security.privacyNext")}
      </div>
    </div>
  );
}

function AboutSettingsTab() {
  const t = useT();
  const web = api.kind === "web";
  const app = useStore((s) => s.app);
  const server = useStore((s) => s.server);
  const status = useStore(serverStatus);
  const canUninstall = useStore((s) => Boolean(s.settings?.host.canUninstall));
  const tapTriggerRef = useRef(createTapTrigger(5, 1500));

  const onAboutTap = () => {
    if (api.logs && tapTriggerRef.current.tap()) {
      store.openLogViewer();
    }
  };

  return (
    <>
      <section className="settings-card">
        <div className="settings-card-title settings-about-trigger" onClick={onAboutTap}>{t("home.nav.about")}</div>
        <div className="settings-about-card settings-about-trigger" onClick={onAboutTap}>
          <Logo size={36} />
          <div className="settings-about-meta">
            <div className="settings-about-name">Airhand Plus</div>
            <div className="muted small">{t(web ? "menu.versionWeb" : "menu.version", { version: app?.version ?? APP_VERSION })}</div>
          </div>
        </div>
        <a href="https://github.com/tsymq-live/airhand" target="_blank" rel="noopener noreferrer">GitHub · tsymq-live/airhand</a>
        {!web && canUninstall && (
          <div className="am-group">
            <div className="am-row am-stack">
              <div className="am-row-line">
                <span className="am-label">{t("settings.about.uninstall")}</span>
                <button
                  type="button"
                  className="chip-btn danger"
                  onClick={() => store.setConfirm({ kind: "uninstall" })}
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
              <Fragment key={keys.join("+")}><span className="keys">{keys.map((k) => <kbd key={k}>{k}</kbd>)}</span><span>{label}</span></Fragment>
            ))}
          </div>
        </section>
      )}
    </>
  );
}
