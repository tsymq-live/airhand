// 客户端设置中心：常规设置 / 键盘设置 / 安全设置 / 网络代理 / 关于与更新（5 大分区）。
// 严格遵守安全与产品约定：不在设置页展示或编辑中转服务器地址与证书指纹（见 commit af2dfb8）。
import { useEffect, useId, useState } from "react";
import {
  api,
  type HostSettingsAction,
  type PairingRefresh,
  type ProxyMode,
  type ProxySettingsInput,
  type ProxyTestResult,
  type SecuritySettingsPatch,
} from "../lib/api";
import {
  bindCurrentHost,
  fmtCode,
  lockApp,
  logoutAccount,
  runHostSettingsAction,
  saveKeyboardSettings,
  saveProxySettings,
  saveSecuritySettings,
  setAppLockPassword,
  testProxySettings,
  toAccountError,
  unbindCurrentHost,
} from "../lib/actions";
import { ENHANCE_LEVELS } from "../lib/enhance";
import { getLang, useT } from "../lib/i18n";
import { physicalCode } from "../lib/input";
import {
  applyMacRemotePreset,
  defaultKeyboardSettings,
  formatHotkeyLabel,
  type CustomHotkeyAction,
  type CustomHotkeyRule,
  type KeyboardSettings,
  type LocalMacCmdMode,
  type LocalMacOptMode,
  type MacRemotePreset,
  type ModifierTarget,
} from "../lib/keyboard-settings";
import { OS } from "../lib/platform";
import { SCROLL_STYLES } from "../lib/scroll-style";
import { serverStatus, store, useStore, type SettingsTab } from "../lib/store";
import { breakablePath, CopyButton, GpuGroup, LangSwitch, UpdateGroup } from "./AppMenu";
import {
  IconGlobe,
  IconInfo,
  IconKeyboard,
  IconLink,
  IconLock,
  IconLogout,
  IconMoon,
  IconRefresh,
  IconServer,
  IconSettings,
  IconShield,
  IconTrash,
  IconUser,
  IconUserPlus,
} from "./Icons";
import { Logo } from "./Logo";

const MOD_ONLY_CODES = new Set([
  "ControlLeft",
  "ControlRight",
  "ShiftLeft",
  "ShiftRight",
  "AltLeft",
  "AltRight",
  "MetaLeft",
  "MetaRight",
]);

const AUTO_LOCK_OPTIONS = [0, 1, 5, 10, 15, 30, 60] as const;
const PAIRING_REFRESH_OPTIONS: PairingRefresh[] = ["never", "afterSession", "hourly", "daily", "weekly"];
const PROXY_MODES: ProxyMode[] = ["none", "system", "http", "https", "socks5"];
const MODIFIER_TARGETS: ModifierTarget[] = ["ctrl", "alt", "meta", "capsLock"];
const MAC_REMOTE_PRESETS: MacRemotePreset[] = ["default", "swapCtrlCmd", "swapAltCmd", "custom"];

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
      <div className="dl-header">
        <span className="dl-header-icon">
          <IconSettings size={24} />
        </span>
        <h1>{t("home.nav.settings")}</h1>
      </div>

      <div className="settings-tabs" role="tablist" aria-label={t("home.nav.settings")}>
        {tabs.map((item) => {
          const Icon = item.icon;
          const active = tab === item.id;
          return (
            <button
              key={item.id}
              type="button"
              role="tab"
              aria-selected={active}
              className={`settings-tab ${active ? "active" : ""}`}
              onClick={() => store.setSettingsTab(item.id)}
            >
              <Icon size={15} />
              <span>{item.label}</span>
              {item.dot && <span className="home-nav-dot" />}
            </button>
          );
        })}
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

// ───────────────────────────── 1. 常规设置 ─────────────────────────────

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
  const cursorId = useId();
  const autostartId = useId();
  const sleepId = useId();
  const awdlId = useId();

  const signedIn = Boolean(account?.signedIn && account.user);
  const user = account?.user ?? null;
  const hostBound = account?.hostBound ?? null;
  const canBindHost = Boolean(api.account?.bindHost && api.account?.unbindHost);

  const handleBind = async () => {
    if (acctBusy) return;
    setAcctBusy(true);
    setAcctError(null);
    try {
      if (hostBound) await unbindCurrentHost();
      else await bindCurrentHost();
    } catch (err) {
      setAcctError(toAccountError(err).message);
    } finally {
      setAcctBusy(false);
    }
  };

  const handleLogout = async () => {
    if (acctBusy) return;
    setAcctBusy(true);
    setAcctError(null);
    try {
      await logoutAccount();
    } catch (err) {
      setAcctError(toAccountError(err).message);
    } finally {
      setAcctBusy(false);
    }
  };

  const triggerHost = async (action: HostSettingsAction, value?: boolean) => {
    if (hostBusy) return;
    setHostBusy(true);
    try {
      await runHostSettingsAction(action, value);
    } finally {
      setHostBusy(false);
    }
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
                    <div className="account-avatar settings-avatar">
                      {(user.displayName || user.username).slice(0, 1).toUpperCase()}
                    </div>
                    <div className="settings-account-meta">
                      <div className="am-value">{user.displayName || user.username}</div>
                      <div className="muted small">
                        @{user.username}
                        {user.role ? ` · ${user.role}` : ""}
                      </div>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="chip-btn"
                    disabled={acctBusy}
                    onClick={() => void handleLogout()}
                  >
                    <IconLogout size={13} />
                    <span>{t("account.logout")}</span>
                  </button>
                </div>
                {canBindHost && (
                  <div className="am-row">
                    <span className="am-label">
                      <IconLink size={14} />
                      <span>{t("account.hostBinding")}</span>
                    </span>
                    <span className="sp-tools">
                      <span className="muted small">
                        {hostBound ? t("account.boundTo", { username: hostBound.username }) : t("account.unbound")}
                      </span>
                      <button
                        type="button"
                        className={hostBound ? "chip-btn" : "chip-btn accent"}
                        disabled={acctBusy}
                        onClick={() => void handleBind()}
                      >
                        {hostBound ? t("account.unbindHost") : t("account.bindHost")}
                      </button>
                    </span>
                  </div>
                )}
              </>
            ) : (
              <div className="am-row settings-account-row">
                <div className="settings-account-info">
                  <span className="settings-account-badge">
                    <IconUser size={18} />
                  </span>
                  <div className="settings-account-meta">
                    <div className="am-value">{t("account.notSignedIn")}</div>
                    <div className="muted small">{t("account.notSignedInHint")}</div>
                  </div>
                </div>
                <div className="settings-account-actions">
                  <button type="button" className="chip-btn accent" onClick={() => store.openAuth("login")}>
                    {t("account.signInNow")}
                  </button>
                  <button type="button" className="chip-btn" onClick={() => store.openAuth("register")}>
                    <IconUserPlus size={12} />
                    <span>{t("account.registerNow")}</span>
                  </button>
                </div>
              </div>
            )}
            {acctError && (
              <div className="am-row">
                <span className="sp-invalid">{acctError}</span>
              </div>
            )}
          </div>
        </section>
      )}

      <section className="settings-card">
        <div className="settings-card-title">{t("home.settingsGeneral")}</div>
        <div className="am-group">
          <div className="am-row">
            <span className="am-label">{t("menu.name")}</span>
            <span className="am-value">{app?.hostname || t("common.thisComputer")}</span>
          </div>
          <div className="am-row">
            <span className="am-label">{t("menu.language")}</span>
            <LangSwitch />
          </div>
          {host && host.autostart !== null && (
            <div className="am-row am-stack">
              <div className="am-row-line">
                <label className="am-label" htmlFor={autostartId}>
                  {t("settings.general.autostart")}
                </label>
                <input
                  id={autostartId}
                  type="checkbox"
                  className="switch"
                  checked={host.autostart}
                  disabled={hostBusy}
                  onChange={(e) => void triggerHost("setAutostart", e.target.checked)}
                />
              </div>
              <div className="am-hint">{t("settings.general.autostartHint")}</div>
            </div>
          )}
          {host && host.preventSleep !== null && (
            <div className="am-row am-stack">
              <div className="am-row-line">
                <label className="am-label" htmlFor={sleepId}>
                  {t("settings.general.preventSleep")}
                </label>
                <input
                  id={sleepId}
                  type="checkbox"
                  className="switch"
                  checked={host.preventSleep}
                  disabled={hostBusy}
                  onChange={(e) => void triggerHost("setPreventSleep", e.target.checked)}
                />
              </div>
              <div className="am-hint">{t("settings.general.preventSleepHint")}</div>
            </div>
          )}
          {host && host.pauseAwdl !== null && (
            <div className="am-row am-stack">
              <div className="am-row-line">
                <label className="am-label" htmlFor={awdlId}>
                  {t("settings.general.pauseAwdl")}
                </label>
                <span className="sp-tools">
                  <button
                    type="button"
                    className="chip-btn"
                    disabled={hostBusy}
                    onClick={() => void triggerHost("repairAwdl")}
                  >
                    {t("settings.general.repairAwdl")}
                  </button>
                  <input
                    id={awdlId}
                    type="checkbox"
                    className="switch"
                    checked={host.pauseAwdl}
                    disabled={hostBusy}
                    onChange={(e) => void triggerHost("setPauseAwdl", e.target.checked)}
                  />
                </span>
              </div>
              <div className="am-hint">{t("settings.general.pauseAwdlHint")}</div>
            </div>
          )}
          {app?.configPath && (
            <div className="am-row am-stack">
              <div className="am-row-line">
                <span className="am-label">{t("menu.config")}</span>
                <CopyButton text={app.configPath} />
              </div>
              <div className="am-path">{breakablePath(app.configPath)}</div>
            </div>
          )}
        </div>
      </section>

      {api.gpuSettings && (
        <section className="settings-card">
          <div className="settings-card-title">{t("gpu.title")}</div>
          <GpuGroup hideTitle />
        </section>
      )}

      <section className="settings-card">
        <div className="settings-card-title">{t("home.settingsDisplay")}</div>
        <div className="am-group">
          <div className="am-row">
            <span className="am-label">{t("quality.enhance")}</span>
            <div className="segmented lang-switch" role="group" aria-label={t("quality.enhance")}>
              {ENHANCE_LEVELS.map((l) => (
                <button key={l} type="button" className={enhance === l ? "active" : ""} onClick={() => store.setEnhance(l)}>
                  {t(`quality.enhance.${l}`)}
                </button>
              ))}
            </div>
          </div>
          <div className="am-row">
            <label className="am-label" htmlFor={cursorId}>
              {t("mouse.localCursor")}
            </label>
            <input
              id={cursorId}
              type="checkbox"
              className="switch"
              checked={localCursor}
              onChange={(e) => store.setLocalCursor(e.target.checked)}
            />
          </div>
          <div className="am-row">
            <span className="am-label">{t("scale.scrollStyle")}</span>
            <div className="segmented lang-switch" role="group" aria-label={t("scale.scrollStyle")}>
              {SCROLL_STYLES.map((m) => (
                <button key={m} type="button" className={scrollStyle === m ? "active" : ""} onClick={() => store.setScrollStyle(m)}>
                  {t(`scroll.${m}`)}
                </button>
              ))}
            </div>
          </div>
        </div>
      </section>
    </>
  );
}

// ───────────────────────────── 2. 键盘设置 ─────────────────────────────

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
    setBusy(true);
    setError(null);
    try {
      await saveKeyboardSettings(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const setPassthrough = <K extends keyof KeyboardSettings["passthrough"]>(
    key: K,
    value: KeyboardSettings["passthrough"][K],
  ) => {
    void save({
      ...kb,
      passthrough: {
        ...kb.passthrough,
        [key]: value,
      },
    });
  };

  const setMacPreset = (preset: MacRemotePreset) => {
    void save({
      ...kb,
      mac: applyMacRemotePreset(kb.mac, preset),
    });
  };

  const setMacRemoteMod = (
    field: "remoteCtrl" | "remoteAlt" | "remoteMeta" | "remoteCapsLock",
    value: ModifierTarget,
  ) => {
    void save({
      ...kb,
      mac: {
        ...kb.mac,
        remotePreset: "custom",
        [field]: value,
      },
    });
  };

  useEffect(() => {
    if (!recording) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const code = physicalCode(e);
      if (!code) return;
      if (code === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
        setRecording(false);
        return;
      }
      if (MOD_ONLY_CODES.has(code) && !(code.startsWith("Meta") && !e.ctrlKey && !e.altKey && !e.shiftKey)) {
        return;
      }
      setDraftRule({
        code,
        ctrl: e.ctrlKey,
        alt: e.altKey,
        shift: e.shiftKey,
        meta: e.metaKey,
      });
      setRecording(false);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [recording]);

  const addCustomRule = () => {
    if (!draftRule) return;
    const rule: CustomHotkeyRule = {
      id: `rule-${Date.now()}`,
      ...draftRule,
      action: draftAction,
      enabled: true,
    };
    setDraftRule(null);
    void save({
      ...kb,
      customHotkeys: [...kb.customHotkeys, rule],
    });
  };

  const toggleCustomRule = (id: string, enabled: boolean) => {
    void save({
      ...kb,
      customHotkeys: kb.customHotkeys.map((r) => (r.id === id ? { ...r, enabled } : r)),
    });
  };

  const changeCustomAction = (id: string, action: CustomHotkeyAction) => {
    void save({
      ...kb,
      customHotkeys: kb.customHotkeys.map((r) => (r.id === id ? { ...r, action } : r)),
    });
  };

  const removeCustomRule = (id: string) => {
    void save({
      ...kb,
      customHotkeys: kb.customHotkeys.filter((r) => r.id !== id),
    });
  };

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
          <div className="am-row am-stack">
            <div className="am-row-line">
              <label className="am-label" htmlFor={masterId}>
                {t("settings.keyboard.passthroughMaster")}
              </label>
              <input
                id={masterId}
                type="checkbox"
                className="switch"
                checked={kb.passthrough.enabled}
                disabled={busy}
                onChange={(e) => setPassthrough("enabled", e.target.checked)}
              />
            </div>
            <div className="am-hint">{t("settings.keyboard.passthroughMasterHint")}</div>
          </div>

          {passthroughItems
            .filter((item) => !item.desktopOnly || !web)
            .map((item) => (
              <div key={item.key} className="am-row am-stack">
                <div className="am-row-line">
                  <span className="am-label">{item.title}</span>
                  <input
                    type="checkbox"
                    className="switch"
                    checked={kb.passthrough[item.key]}
                    disabled={ptDisabled}
                    onChange={(e) => setPassthrough(item.key, e.target.checked)}
                  />
                </div>
                <div className="am-hint">{item.hint}</div>
              </div>
            ))}
        </div>
      </section>

      <section className="settings-card">
        <div className="settings-card-title">{t("settings.keyboard.customTitle")}</div>
        <div className="am-group">
          <div className="am-row am-stack">
            <div className="am-hint">{t("settings.keyboard.customHint")}</div>
            <div className="hotkey-recorder">
              <button
                type="button"
                className={`chip-btn ${recording ? "accent" : ""}`}
                onClick={() => setRecording((r) => !r)}
              >
                {recording
                  ? t("settings.keyboard.recording")
                  : draftRule
                    ? formatHotkeyLabel(draftRule, isMacLocal)
                    : t("settings.keyboard.recordPrompt")}
              </button>
              <select
                className="settings-select"
                aria-label={t("settings.keyboard.ruleAction")}
                value={draftAction}
                onChange={(e) => setDraftAction(e.target.value as CustomHotkeyAction)}
              >
                <option value="passthrough">{t("settings.keyboard.actionPassthrough")}</option>
                <option value="local">{t("settings.keyboard.actionLocal")}</option>
              </select>
              <button
                type="button"
                className="chip-btn accent"
                disabled={!draftRule || busy}
                onClick={addCustomRule}
              >
                {t("settings.keyboard.addRule")}
              </button>
            </div>
          </div>

          {kb.customHotkeys.length === 0 ? (
            <div className="am-row">
              <span className="muted small">{t("settings.keyboard.customEmpty")}</span>
            </div>
          ) : (
            kb.customHotkeys.map((rule) => (
              <div key={rule.id} className="am-row hotkey-rule-item">
                <span className="keys">
                  <kbd>{formatHotkeyLabel(rule, isMacLocal)}</kbd>
                </span>
                <span className="sp-tools">
                  <select
                    className="settings-select"
                    value={rule.action}
                    disabled={busy}
                    onChange={(e) => changeCustomAction(rule.id, e.target.value as CustomHotkeyAction)}
                  >
                    <option value="passthrough">{t("settings.keyboard.actionPassthrough")}</option>
                    <option value="local">{t("settings.keyboard.actionLocal")}</option>
                  </select>
                  <input
                    type="checkbox"
                    className="switch"
                    checked={rule.enabled}
                    disabled={busy}
                    onChange={(e) => toggleCustomRule(rule.id, e.target.checked)}
                  />
                  <button
                    type="button"
                    className="icon-btn"
                    title={t("common.delete")}
                    aria-label={t("common.delete")}
                    disabled={busy}
                    onClick={() => removeCustomRule(rule.id)}
                  >
                    <IconTrash size={15} />
                  </button>
                </span>
              </div>
            ))
          )}
        </div>
      </section>

      <section className="settings-card">
        <div className="settings-card-title">{t("settings.keyboard.macTitle")}</div>
        <div className="am-group">
          <div className="am-row am-stack">
            <div className="am-row-line">
              <span className="am-label">{t("settings.keyboard.macRemotePreset")}</span>
              <select
                className="settings-select"
                value={kb.mac.remotePreset}
                disabled={busy}
                onChange={(e) => setMacPreset(e.target.value as MacRemotePreset)}
              >
                {MAC_REMOTE_PRESETS.map((p) => (
                  <option key={p} value={p}>
                    {t(`settings.keyboard.macPreset.${p}` as const)}
                  </option>
                ))}
              </select>
            </div>
            <div className="am-hint">{t("settings.keyboard.macRemoteHint")}</div>
          </div>

          <div className="am-row am-stack">
            <div className="settings-field-grid">
              {(
                [
                  ["remoteCtrl", t("settings.keyboard.modCtrl")],
                  ["remoteAlt", t("settings.keyboard.modAlt")],
                  ["remoteMeta", t("settings.keyboard.modMeta")],
                  ["remoteCapsLock", t("settings.keyboard.modCapsLock")],
                ] as const
              ).map(([field, label]) => (
                <label key={field} className="settings-field">
                  <span className="muted small">{label}</span>
                  <select
                    className="settings-select"
                    value={kb.mac[field]}
                    disabled={busy}
                    onChange={(e) => setMacRemoteMod(field, e.target.value as ModifierTarget)}
                  >
                    {MODIFIER_TARGETS.map((target) => (
                      <option key={target} value={target}>
                        {t(`settings.keyboard.target.${target}` as const)}
                      </option>
                    ))}
                  </select>
                </label>
              ))}
            </div>
          </div>

          <div className="am-row am-stack">
            <div className="am-row-line">
              <span className="am-label">{t("settings.keyboard.localMacCmd")}</span>
              <select
                className="settings-select"
                value={kb.mac.localMacCmdMode}
                disabled={busy}
                onChange={(e) =>
                  void save({
                    ...kb,
                    mac: { ...kb.mac, localMacCmdMode: e.target.value as LocalMacCmdMode },
                  })
                }
              >
                <option value="default">{t("settings.keyboard.localCmd.default")}</option>
                <option value="swapCtrlCmd">{t("settings.keyboard.localCmd.swapCtrlCmd")}</option>
                <option value="cmdToCtrl">{t("settings.keyboard.localCmd.cmdToCtrl")}</option>
              </select>
            </div>
            <div className="am-hint">{t("settings.keyboard.localMacHint")}</div>
          </div>

          <div className="am-row">
            <span className="am-label">{t("settings.keyboard.localMacOpt")}</span>
            <select
              className="settings-select"
              value={kb.mac.localMacOptMode}
              disabled={busy}
              onChange={(e) =>
                void save({
                  ...kb,
                  mac: { ...kb.mac, localMacOptMode: e.target.value as LocalMacOptMode },
                })
              }
            >
              <option value="alt">{t("settings.keyboard.localOpt.alt")}</option>
              <option value="meta">{t("settings.keyboard.localOpt.meta")}</option>
            </select>
          </div>
        </div>
      </section>
    </>
  );
}

// ───────────────────────────── 3. 安全设置 ─────────────────────────────

function formatTimestamp(unixSecs: number): string {
  if (!unixSecs) return "—";
  try {
    return new Intl.DateTimeFormat(getLang() === "zh" ? "zh-CN" : "en-US", {
      dateStyle: "short",
      timeStyle: "short",
    }).format(new Date(unixSecs * 1000));
  } catch {
    return new Date(unixSecs * 1000).toLocaleString();
  }
}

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
  const [curPw, setCurPw] = useState("");
  const [newPw, setNewPw] = useState("");
  const [confirmPw, setConfirmPw] = useState("");
  const [pwMessage, setPwMessage] = useState<string | null>(null);

  if (!sec) {
    return (
      <section className="settings-card">
        <div className="am-group">
          <div className="am-row">
            <span className="muted small">{t("common.loading")}</span>
          </div>
        </div>
      </section>
    );
  }

  const updateSec = async (partial: Partial<SecuritySettingsPatch>) => {
    setBusy(true);
    setError(null);
    try {
      await saveSecuritySettings({
        allowRemoteControl: sec.allowRemoteControl,
        pairingRefresh: sec.pairingRefresh,
        allowClipboardSync: sec.allowClipboardSync,
        dndEnabled: sec.dndEnabled,
        dndStart: sec.dndStart,
        dndEnd: sec.dndEnd,
        appLockEnabled: sec.appLockEnabled,
        autoLockMinutes: sec.autoLockMinutes,
        appLockOnOpen: sec.appLockOnOpen,
        lockOnEnd: sec.lockOnEnd,
        remoteTerminal: sec.remoteTerminal,
        privacyMode: sec.privacyMode,
        ...partial,
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const triggerHost = async (action: HostSettingsAction) => {
    setBusy(true);
    setError(null);
    try {
      await runHostSettingsAction(action);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const saveLockPassword = async () => {
    setPwMessage(null);
    if ([...newPw].length < 4) {
      setPwMessage(t("settings.security.pwTooShort"));
      return;
    }
    if (newPw !== confirmPw) {
      setPwMessage(t("settings.security.pwMismatch"));
      return;
    }
    setBusy(true);
    try {
      const hadPw = sec.hasLockPassword;
      const updated = await setAppLockPassword(hadPw ? curPw : null, newPw);
      if (!hadPw && !updated.appLockEnabled && updated.hasLockPassword) {
        await saveSecuritySettings({
          allowRemoteControl: updated.allowRemoteControl,
          pairingRefresh: updated.pairingRefresh,
          allowClipboardSync: updated.allowClipboardSync,
          dndEnabled: updated.dndEnabled,
          dndStart: updated.dndStart,
          dndEnd: updated.dndEnd,
          appLockEnabled: true,
          autoLockMinutes: updated.autoLockMinutes,
          appLockOnOpen: updated.appLockOnOpen,
          lockOnEnd: updated.lockOnEnd,
          remoteTerminal: updated.remoteTerminal,
          privacyMode: updated.privacyMode,
        });
      }
      setCurPw("");
      setNewPw("");
      setConfirmPw("");
      setPwFormOpen(false);
    } catch (err) {
      setPwMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const clearLockPassword = async () => {
    setPwMessage(null);
    setBusy(true);
    try {
      await setAppLockPassword(curPw, null);
      setCurPw("");
      setNewPw("");
      setConfirmPw("");
      setPwFormOpen(false);
    } catch (err) {
      setPwMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const formattedCode = host?.code ? fmtCode(String(host.code).padStart(6, "0")) : "—";

  return (
    <>
      {error && <div className="settings-banner error">{error}</div>}

      {!web && (
        <section className="settings-card">
          <div className="settings-card-title">{t("settings.security.remoteControlTitle")}</div>
          <div className="am-group">
            <div className="am-row am-stack">
              <div className="am-row-line">
                <span className="am-label">{t("settings.security.allowRemoteControl")}</span>
                <input
                  type="checkbox"
                  className="switch"
                  checked={sec.allowRemoteControl}
                  disabled={busy}
                  onChange={(e) => void updateSec({ allowRemoteControl: e.target.checked })}
                />
              </div>
              <div className="am-hint">{t("settings.security.allowRemoteControlHint")}</div>
            </div>

            {host && host.activeControllers > 0 && (
              <div className="am-row">
                <span className="am-label">
                  {t("settings.security.activeControllers", { n: host.activeControllers })}
                </span>
                <button
                  type="button"
                  className="chip-btn"
                  disabled={busy}
                  onClick={() => void triggerHost("kickAll")}
                >
                  {t("settings.security.kickAll")}
                </button>
              </div>
            )}

            <div className="am-row">
              <span className="am-label">{t("settings.security.lockOnEnd")}</span>
              <input
                type="checkbox"
                className="switch"
                checked={sec.lockOnEnd}
                disabled={busy}
                onChange={(e) => void updateSec({ lockOnEnd: e.target.checked })}
              />
            </div>

            <div className="am-row">
              <span className="am-label">{t("settings.security.remoteTerminal")}</span>
              <input
                type="checkbox"
                className="switch"
                checked={sec.remoteTerminal}
                disabled={busy}
                onChange={(e) => void updateSec({ remoteTerminal: e.target.checked })}
              />
            </div>

            {host?.supportsPrivacyMode && (
              <div className="am-row am-stack">
                <div className="am-row-line">
                  <span className="am-label">{t("settings.security.privacyMode")}</span>
                  <input
                    type="checkbox"
                    className="switch"
                    checked={sec.privacyMode}
                    disabled={busy}
                    onChange={(e) => void updateSec({ privacyMode: e.target.checked })}
                  />
                </div>
                <div className="am-hint">{t("settings.security.privacyModeHint")}</div>
              </div>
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
                <button
                  type="button"
                  className="chip-btn"
                  disabled={busy}
                  onClick={() => void triggerHost("newCode")}
                >
                  <IconRefresh size={13} />
                  <span>{t("settings.security.refreshCode")}</span>
                </button>
              </span>
            </div>

            <div className="am-row am-stack">
              <div className="am-row-line">
                <span className="am-label">
                  <span>{t("settings.security.pairingCode")}</span>
                  {host?.pairingLocked && <span className="badge warn">{t("settings.security.pairingLocked")}</span>}
                </span>
                <span className="sp-tools">
                  <span className="am-value mono">
                    {host?.pairing ? (showPairing ? host.pairing : "••••••") : "—"}
                  </span>
                  {host?.pairing && (
                    <button
                      type="button"
                      className="chip-btn"
                      onClick={() => setShowPairing((v) => !v)}
                    >
                      {showPairing ? t("settings.security.hide") : t("settings.security.show")}
                    </button>
                  )}
                  {host?.pairing && <CopyButton text={host.pairing} />}
                  <button
                    type="button"
                    className="chip-btn"
                    disabled={busy}
                    onClick={() => void triggerHost("newPairingCode")}
                  >
                    <IconRefresh size={13} />
                    <span>{t("settings.security.refreshPairing")}</span>
                  </button>
                </span>
              </div>
              <div className="am-row-line">
                <span className="muted small">
                  {t("settings.security.pairedCount", { n: host?.paired ?? 0 })}
                </span>
                {(host?.paired ?? 0) > 0 && (
                  <button
                    type="button"
                    className="chip-btn"
                    disabled={busy}
                    onClick={() => void triggerHost("forgetPaired")}
                  >
                    {t("settings.security.forgetPaired")}
                  </button>
                )}
              </div>
            </div>

            <div className="am-row am-stack">
              <div className="am-row-line">
                <span className="am-label">{t("settings.security.pairingRefresh")}</span>
                <select
                  className="settings-select"
                  value={sec.pairingRefresh}
                  disabled={busy}
                  onChange={(e) => void updateSec({ pairingRefresh: e.target.value as PairingRefresh })}
                >
                  {PAIRING_REFRESH_OPTIONS.map((opt) => (
                    <option key={opt} value={opt}>
                      {t(`settings.security.refresh.${opt}` as const)}
                    </option>
                  ))}
                </select>
              </div>
              <div className="am-hint">
                {t("settings.security.pairingUpdatedAt", { time: formatTimestamp(sec.pairingUpdatedAt) })}
              </div>
            </div>
          </div>
        </section>
      )}

      <section className="settings-card">
        <div className="settings-card-title">{t("settings.security.clipboardAndDndTitle")}</div>
        <div className="am-group">
          <div className="am-row am-stack">
            <div className="am-row-line">
              <span className="am-label">{t("settings.security.allowClipboardSync")}</span>
              <input
                type="checkbox"
                className="switch"
                checked={sec.allowClipboardSync}
                disabled={busy}
                onChange={(e) => void updateSec({ allowClipboardSync: e.target.checked })}
              />
            </div>
            <div className="am-hint">
              {t(web ? "settings.security.allowClipboardSyncWebHint" : "settings.security.allowClipboardSyncHint")}
            </div>
          </div>

          {!web && (
            <>
              <div className="am-row am-stack">
                <div className="am-row-line">
                  <span className="am-label">
                    <IconMoon size={14} />
                    <span>{t("settings.security.dnd")}</span>
                    {sec.dndActive && <span className="dnd-badge">{t("settings.security.dndActiveNow")}</span>}
                  </span>
                  <input
                    type="checkbox"
                    className="switch"
                    checked={sec.dndEnabled}
                    disabled={busy}
                    onChange={(e) => void updateSec({ dndEnabled: e.target.checked })}
                  />
                </div>
                <div className="am-hint">{t("settings.security.dndHint")}</div>
              </div>

              {sec.dndEnabled && (
                <div className="am-row">
                  <span className="am-label">{t("settings.security.dndWindow")}</span>
                  <span className="sp-tools">
                    <input
                      type="time"
                      className="settings-time"
                      aria-label={t("settings.security.dndStart")}
                      value={sec.dndStart}
                      disabled={busy}
                      onChange={(e) => e.target.value && void updateSec({ dndStart: e.target.value })}
                    />
                    <span className="muted small">—</span>
                    <input
                      type="time"
                      className="settings-time"
                      aria-label={t("settings.security.dndEnd")}
                      value={sec.dndEnd}
                      disabled={busy}
                      onChange={(e) => e.target.value && void updateSec({ dndEnd: e.target.value })}
                    />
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
          <div className="am-row am-stack">
            <div className="am-row-line">
              <span className="am-label">
                <IconLock size={14} />
                <span>{t("settings.security.appLockEnabled")}</span>
              </span>
              <span className="sp-tools">
                {sec.hasLockPassword && (
                  <button type="button" className="chip-btn" onClick={lockApp}>
                    {t("settings.security.lockNow")}
                  </button>
                )}
                <input
                  type="checkbox"
                  className="switch"
                  checked={sec.appLockEnabled}
                  disabled={busy || !sec.hasLockPassword}
                  onChange={(e) => void updateSec({ appLockEnabled: e.target.checked })}
                />
              </span>
            </div>
            <div className="am-hint">
              {sec.hasLockPassword
                ? t("settings.security.appLockEnabledHint")
                : t("settings.security.appLockNeedPassword")}
            </div>
          </div>

          <div className="am-row">
            <span className="am-label">{t("settings.security.autoLockMinutes")}</span>
            <select
              className="settings-select"
              value={sec.autoLockMinutes}
              disabled={busy || !sec.appLockEnabled}
              onChange={(e) => void updateSec({ autoLockMinutes: Number(e.target.value) })}
            >
              {AUTO_LOCK_OPTIONS.map((m) => (
                <option key={m} value={m}>
                  {m === 0 ? t("settings.security.autoLockNever") : t("settings.security.autoLockEvery", { n: m })}
                </option>
              ))}
            </select>
          </div>

          <div className="am-row">
            <span className="am-label">{t("settings.security.appLockOnOpen")}</span>
            <input
              type="checkbox"
              className="switch"
              checked={sec.appLockOnOpen}
              disabled={busy || !sec.appLockEnabled || !sec.hasLockPassword}
              onChange={(e) => void updateSec({ appLockOnOpen: e.target.checked })}
            />
          </div>

          <div className="am-row am-stack">
            <div className="am-row-line">
              <span className="am-label">
                {sec.hasLockPassword ? t("settings.security.pwConfigured") : t("settings.security.pwNotSet")}
              </span>
              <button
                type="button"
                className="chip-btn accent"
                onClick={() => {
                  setPwFormOpen((v) => !v);
                  setPwMessage(null);
                }}
              >
                {sec.hasLockPassword ? t("settings.security.changePw") : t("settings.security.setPw")}
              </button>
            </div>

            {pwFormOpen && (
              <div className="settings-pw-form">
                {sec.hasLockPassword && (
                  <input
                    type="password"
                    className="input"
                    placeholder={t("settings.security.curPwPlaceholder")}
                    value={curPw}
                    onChange={(e) => setCurPw(e.target.value)}
                  />
                )}
                <input
                  type="password"
                  className="input"
                  placeholder={t("settings.security.newPwPlaceholder")}
                  value={newPw}
                  onChange={(e) => setNewPw(e.target.value)}
                />
                <input
                  type="password"
                  className="input"
                  placeholder={t("settings.security.confirmPwPlaceholder")}
                  value={confirmPw}
                  onChange={(e) => setConfirmPw(e.target.value)}
                />
                {pwMessage && <span className="sp-invalid">{pwMessage}</span>}
                <div className="settings-pw-actions">
                  <button type="button" className="chip-btn accent" disabled={busy} onClick={() => void saveLockPassword()}>
                    {t("settings.security.savePw")}
                  </button>
                  {sec.hasLockPassword && (
                    <button type="button" className="chip-btn" disabled={busy} onClick={() => void clearLockPassword()}>
                      {t("settings.security.clearPw")}
                    </button>
                  )}
                  <button type="button" className="chip-btn" onClick={() => setPwFormOpen(false)}>
                    {t("common.cancel")}
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      </section>
    </>
  );
}

// ───────────────────────────── 4. 网络代理 ─────────────────────────────

function ProxySettingsTab() {
  const t = useT();
  const web = api.kind === "web";
  const remoteProxy = useStore((s) => s.settings?.proxy ?? null);

  const [mode, setMode] = useState<ProxyMode>(remoteProxy?.mode ?? "system");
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
    setMode(remoteProxy.mode);
    setHost(remoteProxy.host);
    setPort(remoteProxy.port ? String(remoteProxy.port) : "");
    setUsername(remoteProxy.username);
    setNoProxy(remoteProxy.noProxy);
    setPassword("");
    setClearPassword(false);
  }, [remoteProxy]);

  if (web) {
    return (
      <section className="settings-card">
        <div className="settings-card-title">{t("settings.proxy.title")}</div>
        <div className="am-group">
          <div className="am-row">
            <span className="muted small">{t("settings.proxy.webHint")}</span>
          </div>
        </div>
      </section>
    );
  }

  const manual = mode === "http" || mode === "https" || mode === "socks5";
  const buildInput = (): ProxySettingsInput => {
    const portNum = Number(port.trim());
    return {
      mode,
      host: host.trim(),
      port: Number.isInteger(portNum) && portNum > 0 && portNum <= 65535 ? portNum : 0,
      username: username.trim(),
      password: clearPassword ? "" : password.length > 0 ? password : undefined,
      noProxy: noProxy.trim(),
    };
  };

  const handleSave = async () => {
    setBusy(true);
    setError(null);
    setSavedNotice(false);
    try {
      await saveProxySettings(buildInput());
      setPassword("");
      setClearPassword(false);
      setSavedNotice(true);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleTest = async () => {
    setTesting(true);
    setError(null);
    setTestResult(null);
    try {
      const res = await testProxySettings(buildInput());
      setTestResult(res);
    } catch (err) {
      setTestResult({
        ok: false,
        rttMs: null,
        udpSupported: null,
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setTesting(false);
    }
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
                <button
                  key={m}
                  type="button"
                  className={mode === m ? "active" : ""}
                  onClick={() => {
                    setMode(m);
                    setTestResult(null);
                    setSavedNotice(false);
                  }}
                >
                  {t(`settings.proxy.mode.${m}` as const)}
                </button>
              ))}
            </div>
          </div>
          <div className="am-hint">
            {mode === "socks5" ? t("settings.proxy.socks5Hint") : t("settings.proxy.modeHint")}
          </div>
        </div>

        {manual && (
          <>
            <div className="am-row am-stack">
              <div className="settings-field-grid">
                <label className="settings-field">
                  <span className="muted small">{t("settings.proxy.host")}</span>
                  <input
                    type="text"
                    className="input"
                    placeholder="127.0.0.1"
                    value={host}
                    onChange={(e) => setHost(e.target.value)}
                  />
                </label>
                <label className="settings-field">
                  <span className="muted small">{t("settings.proxy.port")}</span>
                  <input
                    type="number"
                    min={1}
                    max={65535}
                    className="input"
                    placeholder={mode === "socks5" ? "1080" : "8080"}
                    value={port}
                    onChange={(e) => setPort(e.target.value)}
                  />
                </label>
                <label className="settings-field">
                  <span className="muted small">{t("settings.proxy.username")}</span>
                  <input
                    type="text"
                    className="input"
                    placeholder={t("settings.proxy.optional")}
                    value={username}
                    onChange={(e) => setUsername(e.target.value)}
                  />
                </label>
                <label className="settings-field">
                  <span className="muted small">{t("settings.proxy.password")}</span>
                  <input
                    type="password"
                    className="input"
                    placeholder={
                      remoteProxy?.hasPassword && !clearPassword
                        ? t("settings.proxy.passwordSaved")
                        : t("settings.proxy.optional")
                    }
                    value={password}
                    onChange={(e) => {
                      setPassword(e.target.value);
                      if (clearPassword) setClearPassword(false);
                    }}
                  />
                </label>
              </div>
              {remoteProxy?.hasPassword && !clearPassword && (
                <div>
                  <button
                    type="button"
                    className="chip-btn"
                    onClick={() => {
                      setClearPassword(true);
                      setPassword("");
                    }}
                  >
                    {t("settings.proxy.clearPassword")}
                  </button>
                </div>
              )}
            </div>

            <div className="am-row am-stack">
              <span className="am-label">{t("settings.proxy.noProxy")}</span>
              <input
                type="text"
                className="input"
                placeholder="localhost,127.0.0.1,::1,*.local"
                value={noProxy}
                onChange={(e) => setNoProxy(e.target.value)}
              />
              <div className="am-hint">{t("settings.proxy.noProxyHint")}</div>
            </div>
          </>
        )}

        {error && (
          <div className="am-row">
            <span className="sp-invalid">{error}</span>
          </div>
        )}

        {testResult && (
          <div className="am-row">
            <div className={`proxy-test-result ${testResult.ok ? "ok" : "fail"}`}>
              <strong>{testResult.ok ? t("settings.proxy.testOk") : t("settings.proxy.testFail")}</strong>
              {testResult.rttMs !== null && <span> · {testResult.rttMs} ms</span>}
              {testResult.udpSupported === true && <span> · UDP OK</span>}
              {testResult.udpSupported === false && <span> · UDP Unavailable</span>}
              <div className="muted small">{testResult.message}</div>
            </div>
          </div>
        )}

        <div className="am-row">
          <span className="muted small">{savedNotice ? t("settings.proxy.saved") : ""}</span>
          <span className="sp-tools">
            <button type="button" className="chip-btn" disabled={testing || busy} onClick={() => void handleTest()}>
              {testing ? t("settings.proxy.testing") : t("settings.proxy.testBtn")}
            </button>
            <button type="button" className="chip-btn accent" disabled={busy} onClick={() => void handleSave()}>
              {t("settings.proxy.saveBtn")}
            </button>
          </span>
        </div>
      </div>
    </section>
  );
}

// ───────────────────────────── 5. 关于与更新 ─────────────────────────────

function AboutSettingsTab() {
  const t = useT();
  const web = api.kind === "web";
  const app = useStore((s) => s.app);
  const server = useStore((s) => s.server);
  const status = useStore(serverStatus);

  return (
    <>
      <section className="settings-card">
        <div className="settings-card-title">{t("home.nav.about")}</div>
        <div className="settings-about-card">
          <Logo size={36} />
          <div className="settings-about-meta">
            <div className="settings-about-name">Airhand Plus</div>
            <div className="muted small">
              {t(web ? "menu.versionWeb" : "menu.version", { version: app?.version ?? "0.4.1" })}
            </div>
          </div>
        </div>
      </section>

      <section className="settings-card">
        <div className="settings-card-title">{t("home.settingsServer")}</div>
        <div className="am-group">
          <div className="am-row">
            <span className="am-label">
              <IconServer size={14} />
              <span>{t("server.title")}</span>
            </span>
            <span className={`sp-state ${status}`} style={{ marginTop: 0 }}>
              <span className="dot" />
              {t(`server.${server.state}`)}
            </span>
          </div>
          <div className="am-row">
            <span className="am-hint">{t("server.hint")}</span>
          </div>
        </div>
      </section>

      <UpdateGroup />

      {!web && (
        <section className="settings-card">
          <div className="settings-card-title">{t("home.settingsShortcuts")}</div>
          <div className="am-keys settings-keys">
            <span className="keys"><kbd>Ctrl</kbd><kbd>T</kbd></span><span>{t("shortcut.newTab")}</span>
            <span className="keys"><kbd>Ctrl</kbd><kbd>W</kbd></span><span>{t("shortcut.closeTab")}</span>
            <span className="keys"><kbd>Ctrl</kbd><kbd>Tab</kbd></span><span>{t("shortcut.nextTab")}</span>
            <span className="keys"><kbd>Ctrl</kbd><kbd>1~9</kbd></span><span>{t("shortcut.nthTab")}</span>
            <span className="keys"><kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>T</kbd></span><span>{t("shortcut.reopen")}</span>
          </div>
        </section>
      )}
    </>
  );
}
