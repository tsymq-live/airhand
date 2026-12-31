import { ConnectionDefaults } from "./ConnectionDefaults";
import { DeviceActions } from "./DeviceActions";
import { CopyDeviceCode } from "./CopyDeviceCode";
import { useWallpaper } from "./Wallpaper";
import { lazy, Suspense, useEffect, useId, useMemo, useRef, useState } from "react";
import type { Codec, DeviceGroup, HostSettingsAction, SavedDevice } from "../lib/api";
import { api, toProblem } from "../lib/api";
import {
  cancelConnect, createCloudGroup, deleteCloudGroup, fmtCode, forgetDevice, loadCloudDevices,
  loadDevices, lockApp, moveCloudSavedGroup, moveOwnedDeviceGroup, openSession,
  openTerminal, refreshSettings, removeCloudSaved, renameCloudGroup, renameCloudSaved, renameDevice,
  renameOwnedDevice, resetDraft, restoreDevice, runHostSettingsAction, setDeviceUnlockPin,
  unbindOwnedDevice,
} from "../lib/actions";
import { bestCodec } from "../lib/codec";
import {
  buildUnifiedDevices, deviceSections, groupByPresence, type DeviceSection, cloudSavedTitle, ownedTitle, padCode, rowSessionOpts, type UnifiedDevice,
} from "../lib/device-list";
import { UNLOCK_PIN_MAX_LEN, canQuickConnectFromRowEvent, deviceTitle, isValidUnlockPin } from "../lib/devices";
import { getLang, useT } from "../lib/i18n";
import { createTapTrigger } from "../lib/logs";
import { PAIRING_PROBLEMS, accountErrorText, problemText, sanitizeServerAddress, sessionStateText } from "../lib/messages";
import { APP_VERSION, NATIVE_WINDOW_BUTTONS } from "../lib/platform";
import { DEFAULT_PRESET, presetSettings } from "../lib/presets";
import type { RemoteSession } from "../lib/session";
import { isDesktop, store, useSession, useStore, type Draft, type HomeTab } from "../lib/store";
import { AccountButton } from "./AccountMenu";
import { CopyButton, ServerIndicator } from "./AppMenu";
import {
  DeviceOsIcon, IconAppWindow, IconAssist, IconBolt, IconClose,
  IconFileTransfer, IconPortMapping, IconEye, IconEyeOff, IconFolder, IconGrid, IconInfo, IconLock, IconMonitor,
  IconMoreVertical, IconPencil, IconChevron, IconCheck, IconPower, IconRefresh, IconSearch, IconSettings,
  IconShield, IconSort, IconSupport, IconTerminal, IconUser, IconWarn,
} from "./Icons";
import { Logo } from "./Logo";
import { Popover } from "./Popover";
import { BeingControlledBadge, WindowButtons } from "./TitleBar";

const SettingsPage = lazy(() => import("./SettingsPage").then((m) => ({ default: m.SettingsPage })));
const SupportPage = lazy(() => import("./SupportPage").then((m) => ({ default: m.SupportPage })));

type SortMode = "default" | "name";
const DEVICE_BATCH = 30;

function lastSeen(seconds: number) {
  const minutes = Math.max(1, Math.floor((Date.now() / 1000 - seconds) / 60));
  const format = new Intl.RelativeTimeFormat(getLang(), { numeric: "always" });
  if (minutes < 60) return format.format(-minutes, "minute");
  if (minutes < 1440) return format.format(-Math.floor(minutes / 60), "hour");
  return format.format(-Math.floor(minutes / 1440), "day");
}

const isWindowsOrUnknownOs = (os: string) => os.trim() === "" || /windows|win10|win11/i.test(os);

export function ConnectView({ integratedChrome = false }: { integratedChrome?: boolean }) {
  const t = useT();
  const draft = useStore((s) => s.draft);
  const app = useStore((s) => s.app);
  const tab = useStore((s) => s.homeTab);
  const canLock = useStore((s) => Boolean(s.settings?.security.appLockEnabled && s.settings?.security.hasLockPassword));
  const updateAvailable = useStore((s) => s.update?.enabled && s.update.state === "available");
  const ticketUnread = useStore((s) => s.ticketUnreadCount);
  const wallpaper = useWallpaper();
  const aboutTapRef = useRef(createTapTrigger(5, 1500));

  useEffect(() => {
    const st = store.get();
    const d = st.draft;
    if (st.homeTab === "devices" && d && (d.digits.some(Boolean) || d.error || d.pairing.length > 0)) store.setHomeTab("assist");
  }, []);
  useEffect(() => { if (!draft) store.newTab(); }, [draft]);
  const draftError = draft?.error ?? null;
  useEffect(() => { if (draftError) store.setHomeTab("assist"); }, [draftError]);

  if (!draft) return null;

  const navItems: { id: HomeTab; icon: typeof IconMonitor; label: string; dot?: boolean; badge?: number }[] = [
    { id: "devices", icon: IconMonitor, label: t("home.nav.devices") },
    { id: "assist", icon: IconAssist, label: t("home.nav.assist") },
    { id: "support", icon: IconSupport, label: t("home.nav.support"), badge: ticketUnread },
    { id: "settings", icon: IconSettings, label: t("home.nav.settings"), dot: Boolean(updateAvailable) },
  ];

  return (
    <div style={wallpaper ? { backgroundImage: `url("${wallpaper}")` } : undefined} className={`home-shell ${wallpaper ? "custom-wallpaper" : ""} ${integratedChrome ? "integrated" : ""} ${integratedChrome && NATIVE_WINDOW_BUTTONS ? "mac-inset" : ""}`}>
      <aside className="home-sidebar" data-tauri-drag-region={integratedChrome ? "deep" : undefined}>
        <div className="home-brand" data-tauri-drag-region={integratedChrome ? "deep" : undefined}>
          <Logo size={28} /><span className="home-brand-name">Airhand Plus</span>
        </div>
        <nav className="home-nav" aria-label={t("app.title")}>
          {navItems.map(({ id, icon: Icon, label, dot, badge }) => (
            <button key={id} type="button" className={`home-nav-item ${tab === id ? "active" : ""}`} aria-current={tab === id ? "page" : undefined} onClick={() => store.setHomeTab(id)}>
              <Icon size={18} />
              <span>{label}</span>
              {badge !== undefined && badge > 0 ? (
                <span className="home-nav-badge">{badge > 99 ? "99+" : badge}</span>
              ) : dot ? (
                <span className="home-nav-dot" />
              ) : null}
            </button>
          ))}
        </nav>
        <div className="home-sidebar-foot">
          {canLock && !integratedChrome && (
            <button type="button" className="home-about" onClick={lockApp}>
              <IconLock size={16} /><span className="home-about-text"><span className="home-about-title">{t("settings.security.lockNow")}</span></span>
            </button>
          )}
          <button
            type="button"
            className="home-about settings-about-trigger"
            onClick={() => {
              store.openSettings("about");
              if (api.logs && aboutTapRef.current.tap()) {
                store.openLogViewer();
              }
            }}
          >
            <IconInfo size={16} />
            <span className="home-about-text"><span className="home-about-title">{t("home.nav.about")}</span><span className="home-about-ver">v{app?.version ?? APP_VERSION}</span></span>
          </button>
        </div>
      </aside>

      <div className="home-workspace">
        {integratedChrome && (
          <header className="home-topbar" data-tauri-drag-region="deep">
            <div className="home-topbar-actions">
              <BeingControlledBadge /><ServerIndicator /><AccountButton />
              {canLock && <button type="button" className="title-btn" data-tooltip={t("settings.security.lockNow")} aria-label={t("settings.security.lockNow")} onClick={lockApp}><IconLock size={15} /></button>}
            </div>
            {api.frame && !NATIVE_WINDOW_BUTTONS && <WindowButtons />}
          </header>
        )}
        <div className="home-content">
          {tab === "devices" ? (
            <DeviceListPage onGoAssist={() => store.setHomeTab("assist")} />
          ) : tab === "assist" ? (
            <RemoteAssistPage />
          ) : tab === "support" ? (
            <Suspense fallback={null}>
              <SupportPage />
            </Suspense>
          ) : (
            <Suspense fallback={null}>
              <SettingsPage />
            </Suspense>
          )}
        </div>
      </div>
    </div>
  );
}

function DeviceListPage({ onGoAssist }: { onGoAssist: () => void }) {
  const t = useT();
  const server = useStore((s) => s.server);
  const draft = useStore((s) => s.draft);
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

  const [query, setQuery] = useState("");
  const [groupFilter, setGroupFilter] = useState("all");
  const [sortMode, setSortMode] = useState<SortMode>("default");
  const [collapsed, setCollapsed] = useState<Partial<Record<DeviceSection, boolean>>>({});
  const [limit, setLimit] = useState(DEVICE_BATCH);
  const tableRef = useRef<HTMLDivElement>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const [refreshing, setRefreshing] = useState(false);
  const refreshTimerRef = useRef<number | undefined>(undefined);
  const [addingGroup, setAddingGroup] = useState(false);
  const [newGroupName, setNewGroupName] = useState("");
  const [editingGroupId, setEditingGroupId] = useState<string | null>(null);
  const [editingRowKey, setEditingRowKey] = useState<string | null>(null);
  const [menuRowKey, setMenuRowKey] = useState<string | null>(null);
  const [pinRow, setPinRow] = useState<UnifiedDevice | null>(null);
  const [removedLocal, setRemovedLocal] = useState<SavedDevice | null>(null);
  const [noticeText, setNoticeText] = useState<string | null>(null);

  const groups: DeviceGroup[] = cloud?.groups ?? [];
  const codec = bestCodec(decoders);
  const onlineServer = server.state === "connected";
  const busy = draft?.busy ?? false;

  const openSessions = useMemo(() => {
    const map = new Map<string, RemoteSession>();
    for (const s of sessions) if (isDesktop(s) && !s.viewOnly && !s.application && !map.has(s.code)) map.set(s.code, s);
    return map;
  }, [sessions]);

  useEffect(() => () => clearTimeout(refreshTimerRef.current), []);
  useEffect(() => { if (removedLocal) { const id = window.setTimeout(() => setRemovedLocal(null), 6000); return () => clearTimeout(id); } }, [removedLocal]);
  useEffect(() => { if (noticeText) { const id = window.setTimeout(() => setNoticeText(null), 4000); return () => clearTimeout(id); } }, [noticeText]);
  useEffect(() => {
    if (groupFilter !== "all" && !groups.some((g) => g.id === groupFilter)) setGroupFilter("all");
  }, [groups, groupFilter]);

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

  const groupCounts = useMemo(() => {
    const map = new Map<string, number>();
    for (const r of allRows) {
      if (r.groupId) map.set(r.groupId, (map.get(r.groupId) ?? 0) + 1);
    }
    return { total: allRows.length, map };
  }, [allRows]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const out = allRows.filter((r) => {
      const inGroup = groupFilter === "all" || r.groupId === groupFilter;
      if (!inGroup) return false;
      return !q || [r.title, r.hostname, r.os, r.code, fmtCode(r.code)].some((v) => v.toLowerCase().includes(q));
    });
    if (sortMode === "name") out.sort((a, b) => a.title.localeCompare(b.title, getLang() === "zh" ? "zh-CN" : "en"));
    return out;
  }, [allRows, groupFilter, query, sortMode]);

  useEffect(() => setCollapsed({}), [query, groupFilter]);
  const sections = useMemo(() => groupByPresence(filtered, openSessions), [filtered, openSessions]);
  // Only expanded rows consume the shared infinite-scroll budget.
  let remaining = limit;
  const visible = deviceSections.map(kind => {
    const rows = sections[kind];
    const items = collapsed[kind] ? [] : rows.slice(0, Math.max(0, remaining));
    if (!collapsed[kind]) remaining -= rows.length;
    return { kind, count: rows.length, items };
  });
  const hasMore = remaining < 0;
  useEffect(() => {
    setLimit(DEVICE_BATCH);
    tableRef.current?.scrollTo(0, 0);
    setMenuRowKey(null);
  }, [query, groupFilter, sortMode]);
  useEffect(() => {
    if (!hasMore || !endRef.current) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) setLimit(limit + DEVICE_BATCH);
    }, { root: tableRef.current, rootMargin: "0px 0px 240px" });
    observer.observe(endRef.current);
    return () => observer.disconnect();
  }, [hasMore, limit]);

  const onErrNotice = (err: unknown) => setNoticeText(accountErrorText(err));
  const cloudErrorText = cloudError ? accountErrorText(cloudError) : null;

  const handleRefresh = async () => {
    if (refreshing) return;
    setRefreshing(true);
    try { await Promise.all([loadDevices(), signedIn ? loadCloudDevices() : Promise.resolve()]); }
    finally {
      clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = window.setTimeout(() => setRefreshing(false), 320);
    }
  };

  const commitGroupRename = (g: DeviceGroup, raw: string) => {
    const v = raw.trim();
    setEditingGroupId(null);
    if (v && v !== g.name) void renameCloudGroup(g.id, v).catch(onErrNotice);
  };

  const commitRename = (row: UnifiedDevice, nextVal: string) => {
    const trimmed = nextVal.trim();
    setEditingRowKey(null);
    if (trimmed === row.title) return;
    if (row.source === "owned" && row.owned) void renameOwnedDevice(row.owned.id, trimmed).catch(onErrNotice);
    else if (row.source === "cloudSaved" && row.cloudSaved) void renameCloudSaved(row.cloudSaved.id, trimmed).catch(onErrNotice);
    else if (row.local) renameDevice(row.local.code, trimmed);
  };

  const removeRow = (row: UnifiedDevice) => {
    setMenuRowKey(null);
    if (row.source === "owned" && row.owned) void unbindOwnedDevice(row.owned.id).catch(onErrNotice);
    else if (row.source === "cloudSaved" && row.cloudSaved) void removeCloudSaved(row.cloudSaved.id).catch(onErrNotice);
    else if (row.local) { forgetDevice(row.local.code); setRemovedLocal(row.local); }
  };

  return (
    <div className="dl-page">
      <div className="dl-header">
        <span className="dl-header-icon"><IconMonitor size={22} /></span>
        <h1>{t("home.nav.devices")}</h1>
      </div>

      <div className="dl-search-row">
        <label className="dl-search-pill">
          <IconSearch size={17} />
          <input value={query} aria-label={t("home.deviceSearch")} placeholder={t("home.deviceSearch")} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => e.key === "Escape" && setQuery("")} />
          {query && <button type="button" className="dl-search-clear" aria-label={t("connect.clear")} onClick={() => setQuery("")}><IconClose size={13} /></button>}
        </label>
        <button type="button" className="dl-refresh-btn" data-tooltip={t("home.refresh")} aria-label={t("home.refresh")} onClick={() => void handleRefresh()}>
          <IconRefresh size={18} className={refreshing || cloudLoading ? "spin" : undefined} />
        </button>
      </div>

      <div className="dl-groups-row">
        <div className="dl-groups-list">
          <button type="button" className={`dl-chip ${groupFilter === "all" ? "active" : ""}`} onClick={() => setGroupFilter("all")}>
            <IconGrid size={14} /><span>{t("home.allDevices")}</span><span className="dl-chip-count">{groupCounts.total}</span>
          </button>
          {groups.map((g) => (
            <div key={g.id} className={`dl-chip-wrap ${groupFilter === g.id ? "active" : ""}`}>
              {editingGroupId === g.id ? (
                <input
                  className="group-edit-input" autoFocus defaultValue={g.name} maxLength={32}
                  onFocus={(e) => e.target.select()}
                  onKeyDown={(e) => { if (e.key === "Enter") commitGroupRename(g, e.currentTarget.value); else if (e.key === "Escape") setEditingGroupId(null); }}
                  onBlur={(e) => commitGroupRename(g, e.currentTarget.value)}
                />
              ) : (
                <>
                  <button type="button" className="dl-chip-btn" onClick={() => setGroupFilter(g.id)}>
                    <span>{g.name}</span><span className="dl-chip-count">{groupCounts.map.get(g.id) ?? 0}</span>
                  </button>
                  <button type="button" className="group-mini-btn" aria-label={t("devices.rename")} data-tooltip={t("devices.rename")} onClick={() => setEditingGroupId(g.id)}><IconPencil size={11} /></button>
                  <button type="button" className="group-mini-btn" aria-label={t("cloud.deleteGroup")} data-tooltip={t("cloud.deleteGroup")} onClick={() => void deleteCloudGroup(g.id).catch(onErrNotice)}><IconClose size={11} /></button>
                </>
              )}
            </div>
          ))}
        </div>


        {addingGroup ? (
          <form
            className="group-add-form"
            onSubmit={(e) => {
              e.preventDefault();
              const trimmed = newGroupName.trim();
              if (!trimmed) return setAddingGroup(false);
              void createCloudGroup(trimmed).then(() => { setNewGroupName(""); setAddingGroup(false); }, onErrNotice);
            }}
          >
            <input
              className="group-add-input" autoFocus value={newGroupName} maxLength={32} placeholder={t("cloud.groupNamePlaceholder")}
              onChange={(e) => setNewGroupName(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Escape") { setAddingGroup(false); setNewGroupName(""); } }}
            />
            <button type="submit" className="text-btn small">{t("cloud.add")}</button>
          </form>
        ) : (
          <button type="button" className="dl-create-group" onClick={() => signedIn ? setAddingGroup(true) : setNoticeText(t("home.signInGroupHint"))}>
            <span>+ {t("home.createGroup")}</span>
          </button>
        )}
      </div>

      {(cloudErrorText || noticeText) && (
        <div className="undo-bar" role="status">
          <span>{cloudErrorText || noticeText}</span>
          {cloudErrorText ? <button type="button" className="text-btn" onClick={() => void loadCloudDevices()}>{t("cloud.retry")}</button>
            : !signedIn && api.account && noticeText === t("home.signInGroupHint")
              ? <button type="button" className="text-btn" onClick={() => { setNoticeText(null); store.openAuth("login"); }}>{t("account.signInNow")}</button>
              : null}
        </div>
      )}
      {removedLocal && (
        <div className="undo-bar" role="status">
          <span>{t("devices.removed", { name: deviceTitle(removedLocal) })}</span>
          <button type="button" className="text-btn" onClick={() => { restoreDevice(removedLocal); setRemovedLocal(null); }}>{t("devices.undo")}</button>
        </div>
      )}

      <div className="dl-table-wrap" ref={tableRef}>
        {allRows.length === 0 && !cloudLoading ? (
          <div className="dl-empty">
            <div className="dl-empty-icon"><IconMonitor size={28} /></div>
            <div className="dl-empty-title">{t("home.emptyTitle")}</div>
            <p className="muted small">{t("home.emptyHint")}</p>
            <div className="dl-empty-actions">
              {!signedIn && api.account && (
                <button type="button" className="primary-btn small" onClick={() => store.openAuth("login")}>
                  <IconUser size={15} /><span>{t("account.signInNow")} / {t("account.registerNow")}</span>
                </button>
              )}
              <button type="button" className={!signedIn && api.account ? "secondary-btn small" : "primary-btn small"} onClick={onGoAssist}>
                <IconAssist size={15} /><span>{t("home.goAssist")}</span>
              </button>
            </div>
          </div>
        ) : (
          <div className="dl-table" role="table" aria-label={t("home.nav.devices")}>
            <div className="dl-thead" role="row">
              <div className="dl-th dl-col-name" role="columnheader" aria-sort={sortMode === "name" ? "ascending" : "none"}>
                <button type="button" className="dl-sort-btn" data-tooltip={t("home.sortHint")} onClick={() => setSortMode(m => m === "name" ? "default" : "name")}>
                  {t("home.colName")}<IconSort size={13} className={sortMode === "name" ? "active" : undefined} />
                </button>
              </div>
              <div className="dl-th dl-col-group" role="columnheader">{t("home.colGroup")}</div>
              <div className="dl-th dl-col-act" role="columnheader">{t("home.colActions")}</div>
            </div>
            {!filtered.length && <div className="dl-no-match muted small">{t("devices.noMatch")}</div>}
            {visible.map(({ kind, count, items }) => count > 0 && (
              <div key={kind} className="dl-tbody" role="rowgroup">
                <div role="row">
                  <div role="cell" aria-colspan={3}>
                    <button type="button" className={`dl-section ${kind}`} aria-expanded={!collapsed[kind]}
                      onClick={() => setCollapsed(prev => ({ ...prev, [kind]: !prev[kind] }))}>
                      <IconChevron size={14} />
                      <strong>{t(`home.section.${kind}`)}</strong> ({count})
                      <span>{t(collapsed[kind] ? "home.expand" : "home.collapse")}</span>
                    </button>
                  </div>
                </div>
                {items.map(row => (
                  <DeviceTableRow
                    onNotice={setNoticeText} key={row.key} row={row} session={row.code ? openSessions.get(row.code) : undefined}
                    groups={groups} disabled={busy || !onlineServer} editing={editingRowKey === row.key} menuOpen={menuRowKey === row.key}
                    onConnect={() => row.code && void openSession(row.code, row.local?.quality ?? presetSettings(DEFAULT_PRESET, codec), rowSessionOpts(row))}
                    onFiles={() => { setMenuRowKey(null); if (row.code) void openSession(row.code, row.local?.quality ?? presetSettings(DEFAULT_PRESET, codec), { ...rowSessionOpts(row), tool: "files" }); }}
                    onPorts={api.kind === "desktop" ? () => {
                      setMenuRowKey(null);
                      if (row.code) void openSession(row.code, row.local?.quality ?? presetSettings(DEFAULT_PRESET, codec), { ...rowSessionOpts(row), tool: "ports" });
                    } : undefined}
                    onViewOnly={() => { setMenuRowKey(null); if (row.code) void openSession(row.code, row.local?.quality ?? presetSettings(DEFAULT_PRESET, codec), { ...rowSessionOpts(row), viewOnly: true }); }}
                    onApp={() => { setMenuRowKey(null); if (row.code) void openSession(row.code, row.local?.quality ?? presetSettings(DEFAULT_PRESET, codec), { ...rowSessionOpts(row), application: true }); }}
                    onTerminal={() => { setMenuRowKey(null); if (row.code) void openTerminal(row.code, rowSessionOpts(row)); }}
                    onStartEdit={() => { setMenuRowKey(null); setEditingRowKey(row.key); }}
                    onConfigurePin={() => { setMenuRowKey(null); setPinRow(row); }}
                    onCommitEdit={(v) => commitRename(row, v)} onCancelEdit={() => setEditingRowKey(null)}
                    onToggleMenu={() => setMenuRowKey((cur) => (cur === row.key ? null : row.key))}
                    onCloseMenu={() => setMenuRowKey(null)}
                    onMoveGroup={(gid) => {
                      setMenuRowKey(null);
                      if (row.source === "owned" && row.owned) void moveOwnedDeviceGroup(row.owned.id, gid).catch(onErrNotice);
                      else if (row.source === "cloudSaved" && row.cloudSaved) void moveCloudSavedGroup(row.cloudSaved.id, gid).catch(onErrNotice);
                    }}
                    onRemove={() => removeRow(row)}
                  />
                ))}
              </div>
            ))}
            {hasMore && <div ref={endRef} className="dl-end" aria-hidden />}
          </div>
        )}
      </div>

      {pinRow && <UnlockPinDialog row={pinRow} savedPin={devices.find((d) => d.code === pinRow.code)?.unlockPin ?? null} onClose={() => setPinRow(null)} />}
    </div>
  );
}

function DeviceTableRow({
  onNotice, row, session, groups, disabled, editing, menuOpen, onConnect, onFiles, onPorts, onViewOnly, onApp, onTerminal,
  onStartEdit, onConfigurePin, onCommitEdit, onCancelEdit, onToggleMenu, onCloseMenu, onMoveGroup, onRemove,
}: {
  onNotice: (message: string) => void;
  row: UnifiedDevice; session: RemoteSession | undefined; groups: DeviceGroup[];
  disabled: boolean; editing: boolean; menuOpen: boolean;
  onConnect: () => void; onFiles: () => void; onPorts?: () => void; onViewOnly: () => void; onApp: () => void; onTerminal: () => void; onStartEdit: () => void; onConfigurePin: () => void;
  onCommitEdit: (value: string) => void; onCancelEdit: () => void; onToggleMenu: () => void;
  onCloseMenu: () => void; onMoveGroup: (groupId: string | null) => void; onRemove: () => void;
}) {
  const t = useT();
  useSession(session);
  const [waking, setWaking] = useState(false);
  const wakeStatus = row.owned?.wakeStatus;
  const canWake = wakeStatus === "ready" && !!api.account && !waking;
  const wake = async () => {
    if (!canWake || !api.account) return;
    setWaking(true);
    try {
      const { status } = await api.account.wakeOwned(row.id);
      onNotice(t(`home.wake.${status}`));
      if (status !== "sent") void loadCloudDevices();
    } catch (err) {
      onNotice(accountErrorText(err));
    } finally {
      setWaking(false);
    }
  };
  const validCode = /^[1-9]\d{5}$/.test(row.code);
  const canConnect = session ? true : !disabled && validCode && row.online !== false;
  const canStart = !disabled && validCode && row.online !== false;
  const rowConnectHint = canConnect && !editing ? t(session ? "home.doubleClickSwitch" : "home.doubleClickConnect") : undefined;

  const [groupOpen, setGroupOpen] = useState(false);
  const group = groups.find(g => g.id === row.groupId)?.name;
  const rtt = session?.state === "live" ? session.stats.rttMs : null;
  const seen = row.online === false && !session ? row.owned?.lastSeenAt : null;
  const statusLabel = session
    ? (session.state === "live" ? t("home.statusOpen") : sessionStateText(session))
    : (row.online === true ? t("cloud.online") : row.online === false ? t("cloud.offline") : t("home.statusSaved"));

  return (
    <div
      className={`dl-tr ${row.online === false && !session ? "is-offline" : ""} ${canConnect && !editing ? "can-connect" : ""}`}
      role="row"
      tabIndex={canConnect && !editing ? 0 : undefined}
      data-tooltip={[rowConnectHint, statusLabel, rtt != null && Math.round(rtt) + " ms",
        seen && t("home.lastSeen", { time: lastSeen(seen) })].filter(Boolean).join(" · ")}
      onDoubleClick={(e) => {
        if (canQuickConnectFromRowEvent(e.target, { canConnect, editing, menuOpen })) onConnect();
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter" && e.target === e.currentTarget && canConnect && !editing && !menuOpen) {
          e.preventDefault();
          onConnect();
        }
      }}
    >
      <div className="dl-td dl-col-name" role="cell">
        <span className="dl-os-icon"><DeviceOsIcon os={row.os} hostname={row.hostname} name={row.title} size={32} /></span>
        <div className="dl-name-wrap">
          {editing ? (
            <input
              className="dl-rename-input" autoFocus defaultValue={row.title} maxLength={60}
              onFocus={(e) => e.target.select()}
              aria-label={t("devices.rename")} onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
                if (e.key === "Enter") e.currentTarget.blur();
                else if (e.key === "Escape") { e.currentTarget.value = row.title; onCancelEdit(); }
              }}
              onBlur={(e) => onCommitEdit(e.currentTarget.value)}
            />
          ) : (
            <>
              <div className="dl-title-line">
                <span className="dl-name-text" data-tooltip={[row.hostname, row.os, row.code && fmtCode(row.code), rowConnectHint].filter(Boolean).join(" · ")}>{row.title}</span>
                {row.local?.unlockPin && <span className="dl-pin-badge" data-tooltip={t("devices.unlockPinBadge")} aria-label={t("devices.unlockPinBadge")}><IconLock size={12} /></span>}
              </div>
            </>
          )}
        </div>
      </div>

      <div className="dl-td dl-col-group" role="cell">
        {row.source === "local" || !groups.length ? "—" : (
          <div className="menu-anchor dl-group-anchor">
            <button type="button" className="dl-group-tag" aria-expanded={groupOpen}
              data-tooltip={t("cloud.moveGroup")} aria-label={t("cloud.moveGroup") + " · " + (group || t("home.noGroup"))}
              onClick={() => setGroupOpen(v => !v)}>{group || "—"}</button>
            {groupOpen && (
              <Popover className="dropdown left dl-group-popup" onClose={() => setGroupOpen(false)}>
                {[...groups, { id: null, name: t("home.noGroup") }].map(g => (
                  <button type="button" key={g.id ?? "none"} className="dd-item" aria-pressed={row.groupId === g.id}
                    onClick={() => { setGroupOpen(false); if (g.id !== row.groupId) onMoveGroup(g.id); }}>
                    <span>{g.name}</span>{row.groupId === g.id && <IconCheck size={16} />}
                  </button>
                ))}
              </Popover>
            )}
          </div>
        )}
      </div>
      <div className="dl-td dl-col-act" role="cell">
        <DeviceActions compact disabled={!canStart} onFiles={onFiles} onPorts={onPorts} onApp={isWindowsOrUnknownOs(row.os) ? onApp : undefined}
          onViewOnly={onViewOnly} onTerminal={onTerminal} />
        {row.online === false && !session ? (
          <span data-tooltip={t(wakeStatus === "ready" ? "home.wake.ready" : wakeStatus === "noRelay" ? "home.wake.noRelay" : "home.wake.unsupported")}>
            <button type="button" disabled={!canWake} aria-busy={waking} className="dl-connect-btn" onClick={() => void wake()}>
              {waking ? <span className="spinner tiny" /> : <IconPower size={14} />}{t("home.wake")}
            </button>
          </span>
        ) : (
          <button type="button" className="dl-connect-btn" disabled={!canConnect} onClick={onConnect}>
            {t(session ? "home.switch" : "connect.desktop")}
          </button>
        )}
        <div className="menu-anchor">
          <button type="button" className={`dl-more-btn ${menuOpen ? "on" : ""}`} data-tooltip={t("home.more")} aria-label={t("home.more")} aria-expanded={menuOpen} onClick={onToggleMenu}>
            <IconMoreVertical size={16} />
          </button>
          {menuOpen && (
            <Popover className="dropdown dl-row-menu" onClose={onCloseMenu}>
              <div className="dl-overflow-actions">
              <button type="button" className="dd-item" disabled={!canStart} onClick={onFiles}><span className="dd-main"><IconFileTransfer size={15} /><span>{t("devices.files")}</span></span></button>
              {onPorts && <button type="button" className="dd-item" disabled={!canStart} onClick={onPorts}><span className="dd-main"><IconPortMapping size={15} /><span>{t("devices.ports")}</span></span></button>}
              {isWindowsOrUnknownOs(row.os) && (
                <button type="button" className="dd-item" disabled={!canStart} onClick={onApp}><span className="dd-main"><IconAppWindow size={15} /><span>{t("connect.application")}</span></span></button>
              )}
              <button type="button" className="dd-item" disabled={!canStart} onClick={onViewOnly}><span className="dd-main"><IconEye size={15} /><span>{t("connect.viewOnly")}</span></span></button>
              <button type="button" className="dd-item" disabled={!canStart} onClick={onTerminal}><span className="dd-main"><IconTerminal size={15} /><span>{t("devices.terminal")}</span></span></button>
              </div>
              <ConnectionDefaults code={row.code} />
              <CopyDeviceCode code={row.code} menu />
              <button type="button" className="dd-item" onClick={onStartEdit}><span className="dd-main"><IconPencil size={14} /><span>{t("devices.rename")}</span></span></button>
              {row.code.length === 6 && isWindowsOrUnknownOs(row.os) && (
                <button type="button" className="dd-item" onClick={onConfigurePin}>
                  <span className="dd-main"><IconLock size={14} /><span>{t("devices.unlockPin")}</span></span>
                  {row.local?.unlockPin && <span className="dl-pin-pill">{t("devices.unlockPinSet")}</span>}
                </button>
              )}
              {row.source !== "local" && groups.length > 0 && (
                <>
                  <div className="dd-sep" /><div className="dl-menu-label">{t("cloud.moveGroup")}</div>
                  {groups.map((g) => <button key={g.id} type="button" className={`dd-item ${row.groupId === g.id ? "active" : ""}`} onClick={() => onMoveGroup(g.id)}><span className="dd-main"><IconFolder size={14} /><span>{g.name}</span></span></button>)}
                  {row.groupId !== null && (
                    <button type="button" className="dd-item" onClick={() => onMoveGroup(null)}><span className="dd-main"><IconFolder size={14} /><span>{t("cloud.removeFromGroup")}</span></span></button>
                  )}
                </>
              )}
              <div className="dd-sep" />
              <button type="button" className="dd-item account-logout-item" onClick={onRemove}>
                <span className="dd-main"><IconClose size={14} /><span>{t(row.source === "owned" ? "cloud.unbind" : "devices.forget")}</span></span>
              </button>
            </Popover>
          )}
        </div>
      </div>
    </div>
  );
}

function UnlockPinDialog({ row, savedPin, onClose }: { row: UnifiedDevice; savedPin: string | null; onClose: () => void }) {
  const t = useT();
  const titleId = useId();
  const [pin, setPin] = useState(savedPin ?? "");
  const [show, setShow] = useState(false);

  useEffect(() => {
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    window.addEventListener("keydown", esc);
    return () => window.removeEventListener("keydown", esc);
  }, [onClose]);

  const valid = isValidUnlockPin(pin);
  const targetMeta = { code: row.code, name: row.hostname || row.title, os: row.os, hostKey: row.local?.hostKey ?? row.owned?.hostKey ?? row.cloudSaved?.hostKey ?? null };

  return (
    <div className="modal-backdrop" data-tauri-drag-region="false" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal" role="dialog" aria-modal="true" aria-labelledby={titleId}>
        <div className="modal-icon accent"><IconLock size={20} /></div>
        <h3 id={titleId}>{t("devices.unlockPinTitle")}</h3>
        <p className="pin-modal-target">{t("devices.unlockPinTarget", { name: row.title })}</p>
        <p>{t("devices.unlockPinHint")}</p>
        <form onSubmit={(e) => { e.preventDefault(); if (valid) { setDeviceUnlockPin(targetMeta, pin); onClose(); } }}>
          <div className="auth-input-wrap pin-input-wrap">
            <IconLock size={15} className="auth-input-icon" />
            <input
              type={show ? "text" : "password"} inputMode="numeric" pattern="[0-9]*" autoComplete="off" spellCheck={false}
              maxLength={UNLOCK_PIN_MAX_LEN} autoFocus aria-label={t("devices.unlockPinTitle")} placeholder={t("devices.unlockPinPlaceholder")}
              value={pin} onChange={(e) => setPin(e.target.value.replace(/\D/g, "").slice(0, UNLOCK_PIN_MAX_LEN))}
            />
            <button type="button" className="auth-eye-btn" aria-label={t(show ? "devices.unlockPinHide" : "devices.unlockPinShow")} data-tooltip={t(show ? "devices.unlockPinHide" : "devices.unlockPinShow")} onClick={() => setShow((v) => !v)}>
              {show ? <IconEyeOff size={15} /> : <IconEye size={15} />}
            </button>
          </div>
          {pin.length > 0 && !valid && <p className="pin-error">{t("devices.unlockPinInvalid")}</p>}
          <div className="modal-actions pin-modal-actions">
            {savedPin !== null && <button type="button" className="danger-btn pin-modal-clear" onClick={() => { setDeviceUnlockPin(targetMeta, null); onClose(); }}>{t("devices.unlockPinClear")}</button>}
            <button type="button" className="ghost-btn" onClick={onClose}>{t("devices.unlockPinCancel")}</button>
            <button type="submit" className="primary-btn" disabled={!valid}>{t("devices.unlockPinSave")}</button>
          </div>
        </form>
      </div>
    </div>
  );
}

function HostCodeSection() {
  const t = useT();
  const app = useStore((s) => s.app);
  const server = useStore((s) => s.server);
  const settings = useStore((s) => s.settings);
  const host = settings?.host ?? null;
  const sec = settings?.security ?? null;
  const [showPairing, setShowPairing] = useState(false);
  const [busyAction, setBusyAction] = useState<HostSettingsAction | null>(null);
  const [hostError, setHostError] = useState<string | null>(null);

  useEffect(() => {
    if (!store.get().settings?.host.code) void refreshSettings();
  }, []);

  const triggerHost = (action: HostSettingsAction) => {
    if (busyAction !== null) return;
    setBusyAction(action);
    setHostError(null);
    void runHostSettingsAction(action)
      .catch((err) => setHostError(err instanceof Error ? sanitizeServerAddress(err.message) : problemText(toProblem(err))))
      .finally(() => setBusyAction(null));
  };

  const rawCode = host?.code ? String(host.code).padStart(6, "0") : "";
  const formattedCode = rawCode ? fmtCode(rawCode) : "--- ---";
  const rawPairing = host?.pairing ?? "";
  const formattedPairing = rawPairing ? fmtCode(rawPairing) : "";
  const disabledRemote = Boolean(sec && !sec.allowRemoteControl);
  const dndActive = Boolean(sec?.dndActive);
  const activeControllers = host?.activeControllers ?? 0;
  const serviceDisconnected = Boolean(host?.serviceMode && host.serviceConnected === false);
  const serviceStopped = serviceDisconnected && host?.serviceRunning === false;
  const serviceElsewhere = serviceDisconnected && Boolean(host?.serviceElsewhere);
  const hostServer = host?.server ?? null;

  let statusKind: "good" | "warn" | "offline";
  let statusLabel: string;
  let fetching = false;
  if (disabledRemote) {
    statusKind = "offline";
    statusLabel = t("assist.hostDisabled");
  } else if (dndActive) {
    statusKind = "warn";
    statusLabel = t("assist.hostDnd");
  } else if (activeControllers > 0) {
    statusKind = "good";
    statusLabel = t("settings.security.activeControllers", { n: activeControllers });
  } else if (rawCode) {
    statusKind = "good";
    statusLabel = t("assist.hostReady");
  } else if (serviceElsewhere) {
    statusKind = "offline";
    statusLabel = t("assist.hostServiceElsewhere");
  } else if (serviceStopped) {
    statusKind = "offline";
    statusLabel = t("assist.hostServiceStopped");
  } else if (serviceDisconnected) {
    statusKind = "warn";
    statusLabel = t("assist.hostServiceStarting");
    fetching = true;
  } else if (hostServer?.state === "disconnected" || server.state === "disconnected") {
    statusKind = "offline";
    statusLabel = t("server.disconnected");
  } else {
    statusKind = "warn";
    statusLabel = t("assist.hostFetching");
    fetching = true;
  }

  return (
    <div className="assist-host-section">
      <div className="assist-host-head">
        <div className="assist-host-head-row">
          <div className="assist-host-title-wrap">
            <h2>{t("assist.hostTitle")}</h2>
            {app?.hostname && <span className="assist-host-name ellipsis" data-tooltip={app.hostname}>{app.hostname}</span>}
          </div>
          <span className={`assist-host-status ${statusKind}${fetching ? " trying" : ""}`}>
            <span className="dot" />
            <span>{statusLabel}</span>
          </span>
        </div>
        <p className="muted">{t("assist.hostHint")}</p>
      </div>

      <div className="assist-host-rows">
        <div className={`assist-code-panel ${rawCode ? "ready" : "empty"}`}>
          <div className="assist-kv-main">
            <span className="assist-kv-label">{t("settings.security.controlCode")}</span>
            <span className="assist-code-value mono">{formattedCode}</span>
          </div>
          <div className="assist-code-actions">
            {rawCode && <CopyButton text={rawCode} />}
            <button
              type="button"
              className="chip-btn"
              disabled={busyAction !== null || !rawCode}
              data-tooltip={t("assist.refreshCodeHint")}
              onClick={() => store.setConfirm({ kind: "newCode" })}
            >
              <IconRefresh size={13} className={busyAction === "newCode" ? "spin" : undefined} />
              <span>{t("settings.security.refreshCode")}</span>
            </button>
          </div>
        </div>

        <div className="assist-pairing-block">
          <div className="assist-pairing-row">
            {host?.pairingLocked ? (
              <>
                <div className="assist-kv-main">
                  <span className="assist-kv-label">{t("connect.pairing")}</span>
                  <span className="badge warn">{t("settings.security.pairingLocked")}</span>
                </div>
                <button type="button" className="chip-btn accent" disabled={busyAction !== null} onClick={() => triggerHost("newPairingCode")}>
                  <IconRefresh size={13} className={busyAction === "newPairingCode" ? "spin" : undefined} />
                  <span>{t("settings.security.refreshPairing")}</span>
                </button>
              </>
            ) : (
              <>
                <div className="assist-kv-main">
                  <span className="assist-kv-label">{t("connect.pairing")}</span>
                  <span className={`assist-pairing-value mono${rawPairing ? "" : " empty"}`}>
                    {rawPairing ? (showPairing ? formattedPairing : "••• •••") : "—"}
                  </span>
                </div>
                <span className="sp-tools">
                  {rawPairing && (
                    <button type="button" className="chip-btn" onClick={() => setShowPairing((v) => !v)}>
                      {showPairing ? <IconEyeOff size={13} /> : <IconEye size={13} />}
                      <span>{showPairing ? t("settings.security.hide") : t("settings.security.show")}</span>
                    </button>
                  )}
                  {rawPairing && <CopyButton text={rawPairing} />}
                  <button type="button" className="chip-btn" disabled={busyAction !== null} onClick={() => triggerHost("newPairingCode")}>
                    <IconRefresh size={13} className={busyAction === "newPairingCode" ? "spin" : undefined} />
                    <span>{t("settings.security.refreshPairing")}</span>
                  </button>
                </span>
              </>
            )}
          </div>
          <div className="preset-desc muted small">{host?.pairingLocked ? t("assist.pairingLockedHint") : t("assist.pairingHint")}</div>
        </div>
      </div>

      {rawCode && rawPairing && !host?.pairingLocked && (
        <div className="assist-share-row">
          <CopyButton
            text={t("assist.copyBothText", { code: formattedCode, pairing: formattedPairing })}
            label={t("assist.copyBoth")}
            className="assist-copy-both"
          />
        </div>
      )}

      {hostError && <div className="error-box" role="alert"><IconWarn size={15} /><span>{hostError}</span></div>}
      {activeControllers > 0 && (
        <div className="assist-controllers" role="status">
          <div className="assist-controllers-head">
            <span className="assist-controllers-title">
              <span className="dot live" />
              <span>{t("settings.security.activeControllers", { n: activeControllers })}</span>
            </span>
            <button type="button" className="chip-btn" disabled={busyAction !== null} onClick={() => triggerHost("kickAll")}>
              {t("settings.security.kickAll")}
            </button>
          </div>
          {(host?.controllers?.length ?? 0) > 0 && (
            <ul className="assist-controller-list">
              {host!.controllers!.map((c) => {
                const displayName = c.name || c.ip;
                const metaParts = [
                  c.name && c.name !== c.ip ? c.ip : null,
                  c.safety ? t("assist.controllerSafety", { code: c.safety }) : null,
                ].filter(Boolean);
                return (
                  <li key={c.id} className="assist-controller-item">
                    <span className="assist-controller-main">
                      <span className="assist-controller-name ellipsis" data-tooltip={displayName}>{displayName}</span>
                      {c.viewOnly && (
                        <span className="badge soft">
                          <IconEye size={11} />
                          <span>{t("connect.viewOnly")}</span>
                        </span>
                      )}
                      {c.application && (
                        <span className="badge soft">
                          <IconAppWindow size={11} />
                          <span>{t("connect.application")}</span>
                        </span>
                      )}
                      {c.terminal && (
                        <span className="badge soft">
                          <IconTerminal size={11} />
                          <span>{t("assist.controllerTerminal")}</span>
                        </span>
                      )}
                    </span>
                    {metaParts.length > 0 && (
                      <span className="assist-controller-meta muted small mono">{metaParts.join(" · ")}</span>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      )}
      {disabledRemote && (
        <div className="assist-notice warn" role="status">
          <span>{t("assist.hostDisabledHint")}</span>
          <button type="button" className="text-btn" onClick={() => store.openSettings("security")}>
            {t("assist.openSecurity")}
          </button>
        </div>
      )}
      {!disabledRemote && dndActive && (
        <div className="assist-notice warn" role="status">
          <span>{t("assist.hostDndHint")}</span>
          <button type="button" className="text-btn" onClick={() => store.openSettings("security")}>
            {t("assist.openSecurity")}
          </button>
        </div>
      )}
      {!disabledRemote && !rawCode && (
        serviceElsewhere ? (
          <div className="assist-notice warn" role="status">
            <span>{t("assist.hostServiceElsewhereHint")}</span>
          </div>
        ) : serviceStopped ? (
          <div className="assist-notice warn" role="status">
            <span>{t("assist.hostServiceStoppedHint")}</span>
            <button type="button" className="chip-btn" disabled={busyAction !== null} onClick={() => triggerHost("startService")}>
              {t("assist.startService")}
            </button>
          </div>
        ) : serviceDisconnected ? (
          <div className="assist-notice soft" role="status">
            <span>{t("assist.hostServiceStartingHint")}</span>
          </div>
        ) : hostServer?.state === "disconnected" ? (
          <div className="assist-notice warn" role="status">
            <span>{problemText(hostServer.reason)}</span>
          </div>
        ) : (
          <div className="assist-notice soft" role="status">
            <span>{t("assist.hostOfflineHint")}</span>
          </div>
        )
      )}
      {host?.permissions && (host.permissions.screen || host.permissions.input) && (
        <div className="assist-notice warn" role="status">
          <span>
            {t(
              host.permissions.screen && host.permissions.input
                ? "assist.permBothTitle"
                : host.permissions.screen
                  ? "assist.permScreenTitle"
                  : "assist.permInputTitle",
            )}
          </span>
          <span className="assist-notice-actions">
            {host.permissions.screen && (
              <button
                type="button"
                className="chip-btn"
                disabled={busyAction !== null}
                onClick={() => triggerHost("openPermissionScreen")}
              >
                {t("assist.openScreenPerm")}
              </button>
            )}
            {host.permissions.input && (
              <button
                type="button"
                className="chip-btn"
                disabled={busyAction !== null}
                onClick={() => triggerHost("openPermissionInput")}
              >
                {t("assist.openInputPerm")}
              </button>
            )}
          </span>
        </div>
      )}
      {host?.windowsToGo && (
        <div className="assist-notice warn" role="status">
          <span>{t("assist.windowsToGo")}</span>
        </div>
      )}

      <div className="assist-host-foot">
        <span className="muted small">
          {(host?.paired ?? 0) > 0 ? t("settings.security.pairedCount", { n: host?.paired ?? 0 }) : t("assist.securityTip")}
        </span>
        <button type="button" className="text-btn assist-sec-link" onClick={() => store.openSettings("security")}>
          <IconShield size={13} />
          <span>{t("settings.tab.security")}</span>
        </button>
      </div>
    </div>
  );
}

function RemoteAssistPage() {
  const t = useT();
  const draft = useStore((s) => s.draft);
  const server = useStore((s) => s.server);
  const serverProblem = useStore((s) => s.serverProblem);
  const decoders = useStore((s) => s.decoders);
  const devices = useStore((s) => s.devices);
  const signedIn = useStore((s) => Boolean(s.account?.signedIn));
  const cloud = useStore((s) => s.cloud);
  const inputs = useRef<(HTMLInputElement | null)[]>([]);
  const busy = draft?.busy ?? false;
  const error = draft?.error ?? null;

  useEffect(() => {
    const digits = store.get().draft?.digits ?? [];
    const i = digits.findIndex((d) => !d);
    inputs.current[i < 0 ? 5 : i]?.focus();
  }, []);
  useEffect(() => { if (!busy && error && !PAIRING_PROBLEMS.has(error.kind)) inputs.current[5]?.focus(); }, [busy, error]);

  if (!draft) return null;
  const { digits, pairing } = draft;
  const codec: Codec = bestCodec(decoders);
  const code = digits.join("");
  const ready = /^\d{6}$/.test(code) && code[0] !== "0";
  const online = server.state === "connected";

  const knownLocal = ready ? devices.find((d) => d.code === code) : undefined;
  const knownCloudOwned = ready && signedIn && !knownLocal ? cloud?.ownedDevices.find((d) => padCode(d.code) === code) : undefined;
  const knownCloudSaved = ready && signedIn && !knownLocal && !knownCloudOwned ? cloud?.savedDevices.find((d) => padCode(d.code) === code) : undefined;
  const knownTitle = knownLocal ? deviceTitle(knownLocal) : knownCloudOwned ? ownedTitle(knownCloudOwned) : knownCloudSaved ? cloudSavedTitle(knownCloudSaved) : null;

  const pairingProblem = error && PAIRING_PROBLEMS.has(error.kind);
  const pairingReady = /^\d{6}$/.test(pairing);

  const setFrom = (start: number, text: string) => {
    const only = text.replace(/\D/g, "");
    if (!only) return;
    const next = [...digits];
    let i = start, used = 0;
    for (const ch of only) { if (i > 5) break; next[i++] = ch; used++; }
    const rest = only.slice(used);
    const patch: Partial<Draft> = { digits: next, error: null };
    if (start === 0 && rest.length === 6) patch.pairing = rest;
    store.patchDraft(patch);
    inputs.current[Math.min(i, 5)]?.focus();
  };

  const connect = () => ready && !busy && online && void openSession(code, presetSettings(DEFAULT_PRESET, codec), { pairing: pairingReady ? pairing : null });
  const connectViewOnly = () => ready && !busy && online && void openSession(code, presetSettings(DEFAULT_PRESET, codec), { pairing: pairingReady ? pairing : null, viewOnly: true });
  const connectApp = () => ready && !busy && online && void openSession(code, presetSettings(DEFAULT_PRESET, codec), { pairing: pairingReady ? pairing : null, application: true });
  const connectTerminal = () => ready && !busy && online && void openTerminal(code, { pairing: pairingReady ? pairing : null });
  const enter = () => (draft.mode === "terminal" ? connectTerminal() : draft.mode === "application" ? connectApp() : draft.mode === "viewOnly" ? connectViewOnly() : connect());

  return (
    <div className="assist-page">
      <div className="dl-header"><span className="dl-header-icon"><IconAssist size={24} /></span><h1>{t("home.nav.assist")}</h1></div>
      <section className={`nt-card assist-card${api.kind === "web" ? " web-only" : ""}`}>
        <div className="assist-connect-section">
          <div className="assist-section-head">
            <h2>{t("connect.title")}</h2>
            <p className="muted">{t("connect.hint")}</p>
          </div>

          <div className="nt-field">
            <div className="nt-label">
              <span>{t("connect.code")}{knownTitle && <span className="nt-known">{t("devices.known", { name: knownTitle })}</span>}</span>
              {code.length > 0 && !busy && <button type="button" className="text-btn" onClick={() => (resetDraft(), inputs.current[0]?.focus())}>{t("connect.clear")}</button>}
            </div>
            <div className={`code-inputs ${error ? "invalid" : ""}`} onPaste={(e) => (e.preventDefault(), setFrom(0, e.clipboardData.getData("text")))}>
              {digits.map((d, i) => (
                <input
                  key={i} ref={(el) => { inputs.current[i] = el; }}
                  className={`code-box ${d ? "filled" : ""} ${i === 3 ? "gap" : ""}`} value={d}
                  inputMode="numeric" autoComplete="off" maxLength={1} disabled={busy}
                  aria-label={`${t("connect.code")} ${i + 1}`} onFocus={(e) => e.target.select()}
                  onChange={(e) => { const v = e.target.value; if (v.length > 1 || /^\d$/.test(v)) setFrom(i, v); }}
                  onKeyDown={(e) => {
                    if (e.key === "Backspace") {
                      e.preventDefault();
                      const next = [...digits];
                      if (next[i]) next[i] = ""; else if (i > 0) { next[i - 1] = ""; inputs.current[i - 1]?.focus(); }
                      store.patchDraft({ digits: next, error: null });
                    } else if (e.key === "Delete") {
                      e.preventDefault();
                      const next = [...digits]; next[i] = ""; store.patchDraft({ digits: next, error: null });
                    } else if (e.key === "ArrowLeft" && i > 0) inputs.current[i - 1]?.focus();
                    else if (e.key === "ArrowRight" && i < 5) inputs.current[i + 1]?.focus();
                    else if (e.key === "Home") inputs.current[0]?.focus();
                    else if (e.key === "End") inputs.current[5]?.focus();
                    else if (e.key === "Enter") enter();
                  }}
                />
              ))}
            </div>
          </div>

          {(pairingProblem || pairing.length > 0) && (
            <div className="nt-field">
              <div className="nt-label"><span>{t("connect.pairing")}</span></div>
              <input
                className={`pairing-input ${pairingProblem && !pairingReady ? "invalid" : ""}`}
                value={pairing} inputMode="numeric" autoComplete="off" maxLength={7} placeholder="000 000"
                disabled={busy} aria-label={t("connect.pairing")} autoFocus={!!pairingProblem}
                onChange={(e) => store.patchDraft({ pairing: e.target.value.replace(/\D/g, "").slice(0, 6) })}
                onKeyDown={(e) => { if (e.key === "Enter") enter(); }}
              />
              <div className="preset-desc muted small">{t("connect.pairingHint")}</div>
            </div>
          )}

          {error && <div className="error-box" role="alert"><IconWarn size={15} /><span>{problemText(error)}</span></div>}
          {!online && serverProblem && (
            <div className="error-box soft" role="status">
              <span className={`dot ${server.state === "connecting" ? "connecting" : "closed"}`} />
              <span>{problemText(serverProblem)}<span className="muted small block">{t(server.state === "connecting" ? "server.retrying" : "server.retryLater")}</span></span>
            </div>
          )}

          <div className="nt-actions">
            <button type="button" className="primary-btn" disabled={!ready || busy || !online} onClick={connect}>
              {busy && draft.mode === "desktop" ? <span className="spinner" /> : <IconBolt size={18} />}
              <span>{busy ? t("connect.busy") : !online ? t("connect.waitServer") : t("connect.go")}</span>
            </button>
            <button type="button" className="secondary-btn" disabled={!ready || busy || !online} data-tooltip={t("connect.viewOnlyTip")} onClick={connectViewOnly}>
              {busy && draft.mode === "viewOnly" ? <span className="spinner" /> : <IconEye size={18} />}<span>{t("connect.viewOnly")}</span>
            </button>
            <button type="button" className="secondary-btn" disabled={!ready || busy || !online} data-tooltip={t("connect.applicationTip")} onClick={connectApp}>
              {busy && draft.mode === "application" ? <span className="spinner" /> : <IconAppWindow size={18} />}<span>{t("connect.application")}</span>
            </button>
            <button type="button" className="secondary-btn" disabled={!ready || busy || !online} data-tooltip={t("connect.terminalTip")} onClick={connectTerminal}>
              {busy && draft.mode === "terminal" ? <span className="spinner" /> : <IconTerminal size={18} />}<span>{t("connect.terminal")}</span>
            </button>
            {busy && (
              <button type="button" className="ghost-btn" onClick={cancelConnect}>
                {t("connect.cancel")}
              </button>
            )}
          </div>
        </div>
        {api.kind !== "web" && <HostCodeSection />}
      </section>
    </div>
  );
}
