import { useEffect, useMemo, useRef, useState } from "react";
import {
  cancelConnect, fmtCode, loadCloudDevices, loadDevices, openSession, openTerminal,
  refreshCloudDevicesIfStale, resetDraft,
} from "../lib/actions";
import { api, type Codec, type DeviceGroup } from "../lib/api";
import { bestCodec } from "../lib/codec";
import {
  buildUnifiedDevices, filterAndSortQuickDevices, rowSessionOpts, type UnifiedDevice,
} from "../lib/device-list";
import { relativeTime } from "../lib/devices";
import { getLang, useT } from "../lib/i18n";
import { PAIRING_PROBLEMS, accountErrorText, problemText, sessionStateText } from "../lib/messages";
import { IS_REMOTE_WINDOW } from "../lib/platform";
import { DEFAULT_PRESET, presetSettings } from "../lib/presets";
import type { RemoteSession } from "../lib/session";
import { isDesktop, store, useSession, useStore, type Draft } from "../lib/store";
import {
  DeviceOsIcon, IconAppWindow, IconMonitor, IconClose, IconExternalLink, IconEye, IconFolder, IconGridFilled,
  IconLock, IconPlay, IconMonitorPlus, IconRefresh, IconSearch, IconTerminal, IconUser, IconWarn,
} from "./Icons";

const EMPTY_GROUPS: DeviceGroup[] = [];

export function NewTabView() {
  const t = useT();
  const draft = useStore((s) => s.draft);
  const server = useStore((s) => s.server);
  const serverProblem = useStore((s) => s.serverProblem);
  const decoders = useStore((s) => s.decoders);
  const devices = useStore((s) => s.devices);
  const signedIn = useStore((s) => Boolean(s.account?.signedIn));
  const cloud = useStore((s) => s.cloud);
  const cloudLoading = useStore((s) => s.cloudLoading);
  const cloudError = useStore((s) => s.cloudError);
  const sessions = useStore((s) => s.sessions);
  const localDeviceId = useStore((s) => s.account?.hostBound?.deviceId ?? null);
  const localHostCode = useStore((s) => s.settings?.host.code ?? null);
  const localHostKey = useStore((s) => s.settings?.host.hostKey ?? null);

  const [helpOpen, setHelpOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [groupFilter, setGroupFilter] = useState("all");
  const [refreshing, setRefreshing] = useState(false);
  const refreshTimerRef = useRef<number | undefined>(undefined);
  const inputs = useRef<(HTMLInputElement | null)[]>([]);

  const busy = draft?.busy ?? false;
  const error = draft?.error ?? null;

  useEffect(() => {
    void refreshCloudDevicesIfStale(5000);
    const digits = store.get().draft?.digits ?? [];
    const i = digits.findIndex((d) => !d);
    inputs.current[i < 0 ? 5 : i]?.focus();
    return () => clearTimeout(refreshTimerRef.current);
  }, []);

  useEffect(() => {
    if (!busy && error && !PAIRING_PROBLEMS.has(error.kind)) {
      inputs.current[5]?.focus();
    }
  }, [busy, error]);

  const groups = cloud?.groups ?? EMPTY_GROUPS;
  useEffect(() => {
    if (groupFilter !== "all" && !groups.some((g) => g.id === groupFilter)) {
      setGroupFilter("all");
    }
  }, [groups, groupFilter]);

  const openSessions = useMemo(() => {
    const map = new Map<string, RemoteSession>();
    for (const s of sessions) if (isDesktop(s) && !s.viewOnly && !s.application && !map.has(s.code)) map.set(s.code, s);
    return map;
  }, [sessions]);

  const openCodes = useMemo(() => new Set(openSessions.keys()), [openSessions]);

  const allRows = useMemo<UnifiedDevice[]>(
    () =>
      buildUnifiedDevices({
        signedIn,
        cloud,
        devices,
        localIdentity: { deviceId: localDeviceId, code: localHostCode, hostKey: localHostKey },
      }),
    [signedIn, cloud, devices, localDeviceId, localHostCode, localHostKey],
  );

  const locale = getLang() === "zh" ? "zh-CN" : "en";
  const filtered = useMemo(
    () =>
      filterAndSortQuickDevices(allRows, {
        query,
        groupId: groupFilter,
        openCodes,
        locale,
      }),
    [allRows, query, groupFilter, openCodes, locale],
  );

  if (!draft) return null;

  const { digits, pairing } = draft;
  const codec: Codec = bestCodec(decoders);
  const code = digits.join("");
  const ready = /^\d{6}$/.test(code) && code[0] !== "0";
  const online = server.state === "connected";

  const knownDevice = ready ? allRows.find((r) => r.code === code) : undefined;
  const pairingProblem = error && PAIRING_PROBLEMS.has(error.kind);
  const pairingReady = /^\d{6}$/.test(pairing);
  const cloudErrorText = cloudError ? accountErrorText(cloudError) : null;

  const handleRefresh = async () => {
    if (refreshing) return;
    setRefreshing(true);
    try {
      await Promise.all([loadDevices(), signedIn ? loadCloudDevices() : Promise.resolve()]);
    } finally {
      clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = window.setTimeout(() => setRefreshing(false), 320);
    }
  };

  const openMainConsole = () => {
    if (IS_REMOTE_WINDOW && api.remoteWindow) void api.remoteWindow.focusMain("devices");
    else store.openHome("devices");
  };

  const setFrom = (start: number, text: string) => {
    const only = text.replace(/\D/g, "");
    if (!only) return;
    const next = [...digits];
    let i = start;
    let used = 0;
    for (const ch of only) {
      if (i > 5) break;
      next[i++] = ch;
      used++;
    }
    const rest = only.slice(used);
    const patch: Partial<Draft> = { digits: next, error: null };
    if (start === 0 && rest.length === 6) patch.pairing = rest;
    store.patchDraft(patch);
    inputs.current[Math.min(i, 5)]?.focus();
  };

  const buildCodeOpts = () => {
    const base = knownDevice ? rowSessionOpts(knownDevice) : undefined;
    return {
      ...base,
      pairing: pairingReady ? pairing : (base?.pairing ?? null),
    };
  };

  const connectByCode = () => {
    if (!ready || busy || !online) return;
    const quality = knownDevice?.local?.quality ?? presetSettings(DEFAULT_PRESET, codec);
    void openSession(code, quality, buildCodeOpts());
  };

  const connectViewOnlyByCode = () => {
    if (!ready || busy || !online) return;
    const quality = knownDevice?.local?.quality ?? presetSettings(DEFAULT_PRESET, codec);
    void openSession(code, quality, { ...buildCodeOpts(), viewOnly: true });
  };

  const connectAppByCode = () => {
    if (!ready || busy || !online) return;
    const quality = knownDevice?.local?.quality ?? presetSettings(DEFAULT_PRESET, codec);
    void openSession(code, quality, { ...buildCodeOpts(), application: true });
  };

  const connectTerminalByCode = () => {
    if (!ready || busy || !online) return;
    void openTerminal(code, buildCodeOpts());
  };

  const enter = () => (draft.mode === "terminal" ? connectTerminalByCode() : draft.mode === "application" ? connectAppByCode() : draft.mode === "viewOnly" ? connectViewOnlyByCode() : connectByCode());

  const connectRow = (row: UnifiedDevice) => {
    if (!row.code) return;
    store.patchDraft({ pairing: "", error: null });
    void openSession(row.code, row.local?.quality ?? presetSettings(DEFAULT_PRESET, codec), rowSessionOpts(row));
  };

  const connectRowViewOnly = (row: UnifiedDevice) => {
    if (!row.code) return;
    store.patchDraft({ pairing: "", error: null });
    void openSession(row.code, row.local?.quality ?? presetSettings(DEFAULT_PRESET, codec), { ...rowSessionOpts(row), viewOnly: true });
  };

  const connectRowApp = (row: UnifiedDevice) => {
    if (!row.code) return;
    store.patchDraft({ pairing: "", error: null });
    void openSession(row.code, row.local?.quality ?? presetSettings(DEFAULT_PRESET, codec), { ...rowSessionOpts(row), application: true });
  };

  const connectRowTerminal = (row: UnifiedDevice) => {
    if (!row.code) return;
    store.patchDraft({ pairing: "", error: null });
    void openTerminal(row.code, rowSessionOpts(row));
  };

  return (
    <div className="newtab-page">
      <div className="newtab-inner">
        <header className="newtab-head">
          <div className="newtab-head-main">
            <span className="newtab-head-icon" aria-hidden>
              <IconMonitorPlus size={20} />
            </span>
            <div className="newtab-head-text">
              <h1>{t("tabs.new")}</h1>
              <p className="muted">{t("newTab.subtitle")}</p>
            </div>
          </div>
          <div className="newtab-head-actions">
            <button type="button" className="secondary-btn small newtab-main-btn" onClick={openMainConsole}>
              <IconExternalLink size={14} />
              <span>{t("newTab.openMain")}</span>
            </button>
          </div>
        </header>

        <div className="newtab-grid">
          <section className="nt-card newtab-code-card" aria-label={t("newTab.codeTitle")}>
            <div className="newtab-code-head">
              <h2>{t("newTab.codeTitle")}</h2>
              <button type="button" className="text-btn" aria-expanded={helpOpen}
                aria-controls="newtab-help" onClick={() => setHelpOpen(!helpOpen)}>
                {t("newTab.help")}
              </button>
            </div>

            <p id="newtab-help" hidden={!helpOpen}>{t("connect.hint")}</p>
            <div className="nt-field">
              <div className="nt-label">
                <span>
                  {t("connect.code")}
                  {knownDevice && (
                    <span className="nt-known">{t("devices.known", { name: knownDevice.title })}</span>
                  )}
                </span>
                {code.length > 0 && !busy && (
                  <button
                    type="button"
                    className="text-btn"
                    onClick={() => {
                      resetDraft();
                      inputs.current[0]?.focus();
                    }}
                  >
                    {t("connect.clear")}
                  </button>
                )}
              </div>

              <div
                className={`code-inputs ${error && !pairingProblem ? "invalid" : ""}`}
                onPaste={(e) => {
                  e.preventDefault();
                  setFrom(0, e.clipboardData.getData("text"));
                }}
              >
                {digits.map((d, i) => (
                  <input
                    key={i}
                    ref={(el) => {
                      inputs.current[i] = el;
                    }}
                    className={`code-box ${d ? "filled" : ""} ${i === 3 ? "gap" : ""}`}
                    value={d}
                    inputMode="numeric"
                    autoComplete="off"
                    maxLength={1}
                    disabled={busy}
                    aria-label={`${t("connect.code")} ${i + 1}`}
                    onFocus={(e) => e.target.select()}
                    onChange={(e) => {
                      const v = e.target.value;
                      if (v.length > 1 || /^\d$/.test(v)) setFrom(i, v);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Backspace") {
                        e.preventDefault();
                        const next = [...digits];
                        if (next[i]) next[i] = "";
                        else if (i > 0) {
                          next[i - 1] = "";
                          inputs.current[i - 1]?.focus();
                        }
                        store.patchDraft({ digits: next, error: null });
                      } else if (e.key === "Delete") {
                        e.preventDefault();
                        const next = [...digits];
                        next[i] = "";
                        store.patchDraft({ digits: next, error: null });
                      } else if (e.key === "ArrowLeft" && i > 0) {
                        inputs.current[i - 1]?.focus();
                      } else if (e.key === "ArrowRight" && i < 5) {
                        inputs.current[i + 1]?.focus();
                      } else if (e.key === "Home") {
                        inputs.current[0]?.focus();
                      } else if (e.key === "End") {
                        inputs.current[5]?.focus();
                      } else if (e.key === "Enter") {
                        enter();
                      }
                    }}
                  />
                ))}
              </div>
            </div>

            {(pairingProblem || pairing.length > 0) && (
              <div className="nt-field">
                <div className="nt-label">
                  <span>{t("connect.pairing")}</span>
                </div>
                <input
                  className={`pairing-input ${pairingProblem && !pairingReady ? "invalid" : ""}`}
                  value={pairing}
                  inputMode="numeric"
                  autoComplete="off"
                  maxLength={7}
                  placeholder="000 000"
                  disabled={busy}
                  aria-label={t("connect.pairing")}
                  autoFocus={!!pairingProblem}
                  onChange={(e) =>
                    store.patchDraft({ pairing: e.target.value.replace(/\D/g, "").slice(0, 6) })
                  }
                  onKeyDown={(e) => {
                    if (e.key === "Enter") enter();
                  }}
                />
                <div className="preset-desc muted small">{t("connect.pairingHint")}</div>
              </div>
            )}

            {error && (
              <div className="error-box" role="alert">
                <IconWarn size={15} />
                <span>{problemText(error)}</span>
              </div>
            )}

            {!online && serverProblem && (
              <div className="error-box soft" role="status">
                <span className={`dot ${server.state === "connecting" ? "connecting" : "closed"}`} />
                <span>
                  {problemText(serverProblem)}
                  <span className="muted small block">
                    {t(server.state === "connecting" ? "server.retrying" : "server.retryLater")}
                  </span>
                </span>
              </div>
            )}

            <div className="nt-actions">
              <button
                type="button"
                className="primary-btn"
                disabled={!ready || busy || !online}
                onClick={connectByCode}
              >
                {busy && draft.mode === "desktop" ? <span className="spinner" /> : <IconMonitor size={18} />}
                <span>
                  {busy && draft.mode === "desktop" ? t("connect.busy") : !online ? t("connect.waitServer") : t("newTab.desktop")}
                </span>
              </button>
              <button
                type="button"
                className="secondary-btn"
                disabled={!ready || busy || !online}
                title={t("connect.viewOnlyTip")}
                onClick={connectViewOnlyByCode}
              >
                {busy && draft.mode === "viewOnly" ? <span className="spinner" /> : <IconEye size={18} />}
                <span>{t("connect.viewOnly")}</span>
              </button>
              <button
                type="button"
                className="secondary-btn"
                disabled={!ready || busy || !online}
                title={t("connect.applicationTip")}
                onClick={connectAppByCode}
              >
                {busy && draft.mode === "application" ? <span className="spinner" /> : <IconAppWindow size={18} />}
                <span>{t("connect.application")}</span>
              </button>
              <button
                type="button"
                className="secondary-btn"
                disabled={!ready || busy || !online}
                title={t("connect.terminalTip")}
                onClick={connectTerminalByCode}
              >
                {busy && draft.mode === "terminal" ? <span className="spinner" /> : <IconTerminal size={18} />}
                <span>{t("connect.terminal")}</span>
              </button>
              {busy && (
                <button type="button" className="ghost-btn" onClick={cancelConnect}>
                  {t("connect.cancel")}
                </button>
              )}
            </div>

            <div className="newtab-code-foot muted small"><kbd>Enter ↵</kbd>{t("newTab.shortcutEnter")}</div>
          </section>

          <section className="nt-card newtab-devices-card" aria-label={t("newTab.devicesTitle")}>
            <div className="newtab-card-head">
              <div className="newtab-card-title-row">
                <h2>{t("newTab.devicesTitle")}</h2>
                <span className="newtab-count-badge">{filtered.length}</span>
              </div>
              <button
                type="button"
                className="dl-refresh-btn"
                title={t("home.refresh")}
                aria-label={t("home.refresh")}
                onClick={() => void handleRefresh()}
              >
                <IconRefresh size={16} className={refreshing || cloudLoading ? "spin" : undefined} />
              </button>
            </div>

            <div className="newtab-filter-bar">
              <label className="dl-search-pill">
                <IconSearch size={16} />
                <input
                  value={query}
                  aria-label={t("home.searchPlaceholder")}
                  placeholder={t("home.searchPlaceholder")}
                  onChange={(e) => setQuery(e.target.value)}
                  onKeyDown={(e) => e.key === "Escape" && setQuery("")}
                />
                {query && (
                  <button
                    type="button"
                    className="dl-search-clear"
                    aria-label={t("connect.clear")}
                    onClick={() => setQuery("")}
                  >
                    <IconClose size={13} />
                  </button>
                )}
              </label>

              {groups.length > 0 && (
                <div className="newtab-groups" role="group" aria-label={t("cloud.group")}>
                  <button
                    type="button"
                    className={`dl-chip ${groupFilter === "all" ? "active" : ""}`}
                    onClick={() => setGroupFilter("all")}
                  >
                    <IconGridFilled size={13} />
                    <span>{t("home.allDevices")}</span>
                  </button>
                  {groups.map((g) => (
                    <button
                      key={g.id}
                      type="button"
                      className={`dl-chip ${groupFilter === g.id ? "active" : ""}`}
                      onClick={() => setGroupFilter(g.id)}
                    >
                      <IconFolder size={13} />
                      <span>{g.name}</span>
                    </button>
                  ))}
                </div>
              )}
            </div>

            {cloudErrorText && (
              <div className="undo-bar" role="status">
                <span>{cloudErrorText}</span>
                <button type="button" className="text-btn" onClick={() => void loadCloudDevices()}>
                  {t("cloud.retry")}
                </button>
              </div>
            )}

            <div className="newtab-device-list" role="list">
              {cloudLoading && allRows.length === 0 ? (
                <div className="newtab-empty">
                  <span className="spinner large" />
                </div>
              ) : allRows.length === 0 ? (
                <div className="newtab-empty">
                  <span className="newtab-empty-icon"><IconMonitor size={30} /></span>
                  <div className="newtab-empty-title">{t("newTab.emptyTitle")}</div>
                  <p className="muted small">{t("newTab.emptyHint")}</p>
                  {!signedIn && api.account && (
                    <button
                      type="button"
                      className="primary-btn small"
                      onClick={() => store.openAuth("login")}
                    >
                      <IconUser size={15} />
                      <span>{t("newTab.signInSync")}</span>
                    </button>
                  )}
                </div>
              ) : filtered.length === 0 ? (
                <div className="newtab-empty">
                  <div className="muted small">{t("devices.noMatch")}</div>
                  {(query || groupFilter !== "all") && (
                    <button
                      type="button"
                      className="secondary-btn small"
                      onClick={() => {
                        setQuery("");
                        setGroupFilter("all");
                      }}
                    >
                      {t("newTab.clearFilter")}
                    </button>
                  )}
                </div>
              ) : (
                filtered.map((row) => (
                  <QuickDeviceRow
                    key={row.key}
                    row={row}
                    session={row.code ? openSessions.get(row.code) : undefined}
                    busy={busy}
                    connectingDesktop={busy && draft.mode === "desktop" && code === row.code}
                    connectingViewOnly={busy && draft.mode === "viewOnly" && code === row.code}
                    connectingApp={busy && draft.mode === "application" && code === row.code}
                    connectingTerminal={busy && draft.mode === "terminal" && code === row.code}
                    onlineServer={online}
                    locale={locale}
                    onConnect={() => connectRow(row)}
                    onViewOnly={() => connectRowViewOnly(row)}
                    onApp={() => connectRowApp(row)}
                    onTerminal={() => connectRowTerminal(row)}
                  />
                ))
              )}
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}

function QuickDeviceRow({
  row,
  session,
  busy,
  connectingDesktop,
  connectingApp,
  connectingViewOnly,
  connectingTerminal,
  onlineServer,
  locale,
  onConnect,
  onApp,
  onViewOnly,
  onTerminal,
}: {
  row: UnifiedDevice;
  session: RemoteSession | undefined;
  busy: boolean;
  connectingDesktop: boolean;
  connectingApp: boolean;
  connectingViewOnly: boolean;
  connectingTerminal: boolean;
  onlineServer: boolean;
  locale: string;
  onConnect: () => void;
  onApp: () => void;
  onViewOnly: () => void;
  onTerminal: () => void;
}) {
  const t = useT();
  useSession(session);
  const validCode = /^[1-9]\d{5}$/.test(row.code);
  const canConnect = session ? true : !busy && onlineServer && validCode && row.online !== false;
  const canApp = !busy && onlineServer && validCode && row.online !== false;
  const canViewOnly = !busy && onlineServer && validCode && row.online !== false;
  const canTerminal = !busy && onlineServer && validCode && row.online !== false;

  const statusKind = session
    ? session.state === "live"
      ? "online"
      : session.state === "closed"
        ? "offline"
        : "busy"
    : row.online === true
      ? "online"
      : row.online === false
        ? "offline"
        : "saved";

  const statusLabel = session
    ? session.state === "live"
      ? t("home.statusOpen")
      : sessionStateText(session)
    : row.online === true
      ? t("cloud.online")
      : row.online === false
        ? t("cloud.offline")
        : t("home.statusSaved");

  const timeLabel = row.lastUsed
    ? Date.now() - row.lastUsed < 60_000
      ? t("home.justNow")
      : relativeTime(row.lastUsed, Date.now(), locale)
    : row.os || "";

  const rowHint = canConnect
    ? t(session ? "newTab.clickSwitch" : "newTab.clickConnect")
    : undefined;

  return (
    <div
      role="listitem"
      className={`newtab-dev-row ${row.online === false && !session ? "is-offline" : ""} ${canConnect ? "can-connect" : ""}`}
      tabIndex={canConnect ? 0 : undefined}
      title={rowHint}
      onClick={() => {
        if (canConnect) onConnect();
      }}
      onKeyDown={(e) => {
        if ((e.key === "Enter" || e.key === " ") && e.target === e.currentTarget && canConnect) {
          e.preventDefault();
          onConnect();
        }
      }}
    >
      <span className="newtab-dev-icon">
        <DeviceOsIcon os={row.os} hostname={row.hostname} name={row.title} size={34} />
      </span>

      <div className="newtab-dev-info">
        <div className="newtab-dev-top">
          <span className="newtab-dev-title" title={[row.hostname, row.os, row.code && fmtCode(row.code)].filter(Boolean).join(" · ")}>
            {row.title}
          </span>
          {row.local?.unlockPin && (
            <span
              className="dl-pin-badge"
              title={t("devices.unlockPinBadge")}
              aria-label={t("devices.unlockPinBadge")}
            >
              <IconLock size={12} />
            </span>
          )}
        </div>
        <div className="newtab-dev-meta">
          <span className={`dl-status ${statusKind}`}>
            <span className="dl-status-dot" />
            <span>{statusLabel}</span>
          </span>
          {row.code && <span className="newtab-dev-code mono">{fmtCode(row.code)}</span>}
          {timeLabel && <span className="newtab-dev-time muted small">{timeLabel}</span>}
        </div>
      </div>

      <div className="newtab-dev-actions">
        <button
          type="button"
          className="dl-connect-btn newtab-connect-btn"
          disabled={!canConnect}
          onClick={(e) => {
            e.stopPropagation();
            onConnect();
          }}
        >
          {connectingDesktop ? <span className="spinner tiny" /> : <IconPlay size={11} />}
          <span>{t(session ? "home.switch" : "home.connect")}</span>
        </button>
        <button
          type="button"
          className="newtab-term-btn"
          disabled={!canViewOnly}
          title={t("connect.viewOnly")}
          aria-label={t("connect.viewOnly")}
          onClick={(e) => {
            e.stopPropagation();
            onViewOnly();
          }}
        >
          {connectingViewOnly ? <span className="spinner tiny" /> : <IconEye size={14} />}
        </button>
        {(row.os.trim() === "" || /windows|win10|win11/i.test(row.os)) && (
          <button
            type="button"
            className="newtab-term-btn"
            disabled={!canApp}
            title={t("apps.choose")}
            aria-label={t("apps.choose")}
            onClick={(e) => {
              e.stopPropagation();
              onApp();
            }}
          >
            {connectingApp ? <span className="spinner tiny" /> : <IconAppWindow size={14} />}
          </button>
        )}
        <button
          type="button"
          className="newtab-term-btn"
          disabled={!canTerminal}
          title={t("devices.terminal")}
          aria-label={t("devices.terminal")}
          onClick={(e) => {
            e.stopPropagation();
            onTerminal();
          }}
        >
          {connectingTerminal ? <span className="spinner tiny" /> : <IconTerminal size={14} />}
        </button>
      </div>
    </div>
  );
}
