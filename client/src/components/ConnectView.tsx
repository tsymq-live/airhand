// 软件首页（参考 Google 极简白底 + 柔和翠绿点缀风格）：
// 左侧导航栏（设备列表 / 远程协助 / 高级设置 + 底部关于 airhand），右侧纯白主工作区。
//
// * 设备列表（默认首页）：合并展示云端绑定设备、云端收藏设备与本地「我的设备」，支持分组过滤、搜索、排序、分页、
//   一键连接（桌面上有打开会话时直接切换）与行尾更多菜单（终端 / 重命名 / 移入分组 / 移除或解绑）；
// * 远程协助：6 位控制码输入、配对码、画质预设、桌面连接与远程终端入口（草稿保存在 store.draft，切页不丢）；
// * 高级设置：本机名称、语言、配置文件、中转服务器设置、本机显示与控制偏好、自动更新及快捷键参考。
import { useEffect, useId, useMemo, useRef, useState } from "react";
import type { CloudSavedDevice, Codec, DeviceGroup, OwnedDevice, SavedDevice } from "../lib/api";
import { api } from "../lib/api";
import {
  bindCurrentHost,
  createCloudGroup,
  deleteCloudGroup,
  fmtCode,
  forgetDevice,
  loadCloudDevices,
  loadDevices,
  logoutAccount,
  moveCloudSavedGroup,
  moveOwnedDeviceGroup,
  openSession,
  openTerminal,
  removeCloudSaved,
  renameCloudGroup,
  renameCloudSaved,
  renameDevice,
  renameOwnedDevice,
  resetDraft,
  restoreDevice,
  setDeviceUnlockPin,
  toAccountError,
  unbindCurrentHost,
  unbindOwnedDevice,
} from "../lib/actions";
import { bestCodec } from "../lib/codec";
import { UNLOCK_PIN_MAX_LEN, deviceTitle, isValidUnlockPin, relativeTime } from "../lib/devices";
import { ENHANCE_LEVELS } from "../lib/enhance";
import { getLang, useT } from "../lib/i18n";
import { problemText, sessionStateText } from "../lib/messages";
import { NATIVE_WINDOW_BUTTONS } from "../lib/platform";
import { CODEC_LABEL, PRESETS, presetDesc, presetName, presetSettings } from "../lib/presets";
import { SCROLL_STYLES } from "../lib/scroll-style";
import type { RemoteSession } from "../lib/session";
import { isDesktop, serverStatus, store, useSession, useStore, type Draft } from "../lib/store";
import { AccountButton } from "./AccountMenu";
import { breakablePath, CopyButton, LangSwitch, ServerIndicator, UpdateGroup } from "./AppMenu";
import {
  DeviceOsIcon,
  IconAssist,
  IconBolt,
  IconChevronLeft,
  IconChevronRight,
  IconClose,
  IconEye,
  IconEyeOff,
  IconFolder,
  IconGridFilled,
  IconInfo,
  IconLink,
  IconLock,
  IconLogout,
  IconMonitor,
  IconMoreVertical,
  IconPencil,
  IconPlay,
  IconRefresh,
  IconSearch,
  IconServer,
  IconSettings,
  IconSort,
  IconTerminal,
  IconUser,
  IconUserPlus,
  IconWarn,
} from "./Icons";
import { Logo } from "./Logo";
import { Popover } from "./Popover";
import { WindowButtons } from "./TitleBar";

type HomeTab = "devices" | "assist" | "settings";
type SortMode = "default" | "name" | "status";

/** 这些问题要用户输入配对码（对方的身份变了也是：重新配对才认新的身份） */
const PAIRING_PROBLEMS = new Set(["pairingRequired", "pairingFailed", "pairingUnavailable", "hostKeyChanged"]);

const isWindowsOrUnknownOs = (os: string) => os.trim() === "" || /windows|win10|win11/i.test(os);

const padCode = (n: number) => (n > 0 ? String(n).padStart(6, "0") : "");
const ownedTitle = (d: OwnedDevice) =>
  d.alias.trim() || d.liveName?.trim() || d.hostname || (d.code > 0 ? fmtCode(padCode(d.code)) : d.id);
const cloudSavedTitle = (d: CloudSavedDevice) => d.alias.trim() || d.hostName || fmtCode(padCode(d.code));

/** 统一后的设备表格行数据（兼容云端绑定、云端收藏与本地我的设备） */
interface UnifiedDevice {
  key: string;
  source: "owned" | "cloudSaved" | "local";
  id: string;
  code: string;
  title: string;
  hostname: string;
  os: string;
  groupId: string | null;
  /** true = 在线，false = 离线，null = 无在线状态（收藏/本地设备） */
  online: boolean | null;
  lastUsed: number | null;
  owned?: OwnedDevice;
  cloudSaved?: CloudSavedDevice;
  local?: SavedDevice;
}

export function ConnectView({ integratedChrome = false }: { integratedChrome?: boolean }) {
  const t = useT();
  const draft = useStore((s) => s.draft);
  const app = useStore((s) => s.app);
  const updateAvailable = useStore((s) => s.update?.enabled && s.update.state === "available");
  // 若正在输入控制码、或有连接错误/配对码，直接落在“远程协助”页，避免打断当前操作
  const [tab, setTab] = useState<HomeTab>(() => {
    const d = store.get().draft;
    if (d && (d.digits.some(Boolean) || d.error || d.pairing.length > 0)) return "assist";
    return "devices";
  });

  // 新建连接标签总是有的时候才显示这一页；万一没有（例如状态不一致），补一个
  useEffect(() => {
    if (!draft) store.newTab();
  }, [draft]);

  // 有配对或连接错误时自动切到远程协助页，让用户立刻看到提示与输入框
  const draftError = draft?.error ?? null;
  useEffect(() => {
    if (draftError) setTab("assist");
  }, [draftError]);

  if (!draft) return null;

  return (
    <div className={`home-shell ${integratedChrome ? "integrated" : ""} ${integratedChrome && NATIVE_WINDOW_BUTTONS ? "mac-inset" : ""}`}>
      {/* 左侧导航栏（参考 Google 极简白底 + 柔和浅绿激活胶囊） */}
      <aside className="home-sidebar" data-tauri-drag-region={integratedChrome ? "deep" : undefined}>
        <div className="home-brand" data-tauri-drag-region={integratedChrome ? "deep" : undefined}>
          <Logo size={28} />
          <span className="home-brand-name">airhand</span>
        </div>

        <nav className="home-nav" aria-label={t("app.title")}>
          <button
            type="button"
            className={`home-nav-item ${tab === "devices" ? "active" : ""}`}
            aria-current={tab === "devices" ? "page" : undefined}
            onClick={() => setTab("devices")}
          >
            <IconMonitor size={18} />
            <span>{t("home.nav.devices")}</span>
          </button>
          <button
            type="button"
            className={`home-nav-item ${tab === "assist" ? "active" : ""}`}
            aria-current={tab === "assist" ? "page" : undefined}
            onClick={() => setTab("assist")}
          >
            <IconAssist size={18} />
            <span>{t("home.nav.assist")}</span>
          </button>
          <button
            type="button"
            className={`home-nav-item ${tab === "settings" ? "active" : ""}`}
            aria-current={tab === "settings" ? "page" : undefined}
            onClick={() => setTab("settings")}
          >
            <IconSettings size={18} />
            <span>{t("home.nav.settings")}</span>
            {updateAvailable && <span className="home-nav-dot" />}
          </button>
        </nav>

        <button type="button" className="home-about" onClick={() => setTab("settings")}>
          <IconInfo size={16} />
          <span className="home-about-text">
            <span className="home-about-title">{t("home.nav.about")}</span>
            <span className="home-about-ver">v{app?.version ?? "0.4.1"}</span>
          </span>
        </button>
      </aside>

      {/* 右侧纯白主工作区 */}
      <div className="home-workspace">
        {integratedChrome && (
          <header className="home-topbar" data-tauri-drag-region="deep">
            <div className="home-topbar-actions">
              <ServerIndicator />
              <AccountButton />
            </div>
            {api.frame && !NATIVE_WINDOW_BUTTONS && <WindowButtons />}
          </header>
        )}

        <div className="home-content">
          {tab === "devices" ? (
            <DeviceListPage onGoAssist={() => setTab("assist")} />
          ) : tab === "assist" ? (
            <RemoteAssistPage />
          ) : (
            <AdvancedSettingsPage />
          )}
        </div>
      </div>
    </div>
  );
}

// ───────────────────────── 1. 设备列表（软件默认首页） ─────────────────────────

const PAGE_SIZES = [10, 20, 50] as const;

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

  const [query, setQuery] = useState("");
  const [groupFilter, setGroupFilter] = useState<string>("all");
  const [sortMode, setSortMode] = useState<SortMode>("default");
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState<number>(10);
  const [refreshing, setRefreshing] = useState(false);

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
  const preset = draft?.preset ?? "balanced";
  const onlineServer = server.state === "connected";
  const busy = draft?.busy ?? false;
  const openSessions = useMemo(() => {
    const map = new Map<string, RemoteSession>();
    for (const s of sessions) {
      if (isDesktop(s) && !map.has(s.code)) map.set(s.code, s);
    }
    return map;
  }, [sessions]);

  useEffect(() => {
    if (!removedLocal) return;
    const timer = window.setTimeout(() => setRemovedLocal(null), 6000);
    return () => clearTimeout(timer);
  }, [removedLocal]);

  useEffect(() => {
    if (!noticeText) return;
    const timer = window.setTimeout(() => setNoticeText(null), 4000);
    return () => clearTimeout(timer);
  }, [noticeText]);

  useEffect(() => {
    if (groupFilter !== "all" && groupFilter !== "ungrouped" && !groups.some((g) => g.id === groupFilter)) {
      setGroupFilter("all");
    }
  }, [groups, groupFilter]);

  // 合并云端绑定设备、云端收藏设备、本地我的设备（按 6 位控制码去重，保留本地 lastUsed）
  const allRows = useMemo<UnifiedDevice[]>(() => {
    const localByCode = new Map(devices.map((d) => [d.code, d]));
    const seenCodes = new Set<string>();
    const list: UnifiedDevice[] = [];

    if (signedIn && cloud) {
      for (const d of cloud.ownedDevices) {
        const codeStr = padCode(d.code);
        if (codeStr) seenCodes.add(codeStr);
        const loc = codeStr ? localByCode.get(codeStr) : undefined;
        list.push({
          key: `owned:${d.id}`,
          source: "owned",
          id: d.id,
          code: codeStr,
          title: ownedTitle(d),
          hostname: d.liveName || d.hostname,
          os: d.liveOs || d.os,
          groupId: d.groupId,
          online: d.online,
          lastUsed: loc?.lastUsed ?? null,
          owned: d,
          local: loc,
        });
      }
      for (const d of cloud.savedDevices) {
        const codeStr = padCode(d.code);
        if (codeStr && seenCodes.has(codeStr)) continue;
        if (codeStr) seenCodes.add(codeStr);
        const loc = codeStr ? localByCode.get(codeStr) : undefined;
        list.push({
          key: `saved:${d.id}`,
          source: "cloudSaved",
          id: d.id,
          code: codeStr,
          title: cloudSavedTitle(d),
          hostname: d.hostName,
          os: d.hostOs,
          groupId: d.groupId,
          online: null,
          lastUsed: loc?.lastUsed ?? null,
          cloudSaved: d,
          local: loc,
        });
      }
    }

    for (const d of devices) {
      if (seenCodes.has(d.code)) continue;
      seenCodes.add(d.code);
      list.push({
        key: `local:${d.code}`,
        source: "local",
        id: d.code,
        code: d.code,
        title: deviceTitle(d),
        hostname: d.name,
        os: d.os,
        groupId: null,
        online: null,
        lastUsed: d.lastUsed,
        local: d,
      });
    }
    return list;
  }, [signedIn, cloud, devices]);

  // 各分组计数
  const groupCounts = useMemo(() => {
    const map = new Map<string, number>();
    let ungrouped = 0;
    for (const r of allRows) {
      if (!r.groupId) ungrouped++;
      else map.set(r.groupId, (map.get(r.groupId) ?? 0) + 1);
    }
    return { total: allRows.length, ungrouped, map };
  }, [allRows]);

  // 搜索 + 分组过滤 + 排序
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const out = allRows.filter((r) => {
      const inGroup =
        groupFilter === "all" || (groupFilter === "ungrouped" ? !r.groupId : r.groupId === groupFilter);
      if (!inGroup) return false;
      if (!q) return true;
      return [r.title, r.hostname, r.os, r.code, fmtCode(r.code)].some((v) => v.toLowerCase().includes(q));
    });

    if (sortMode === "name") {
      out.sort((a, b) => a.title.localeCompare(b.title, getLang() === "zh" ? "zh-CN" : "en"));
    } else if (sortMode === "status") {
      const rank = (r: UnifiedDevice) => {
        if (r.code && openSessions.has(r.code)) return 0;
        if (r.online === true) return 1;
        if (r.online === null) return 2;
        return 3;
      };
      out.sort((a, b) => rank(a) - rank(b) || a.title.localeCompare(b.title));
    }
    return out;
  }, [allRows, groupFilter, query, sortMode, openSessions]);

  const totalPages = Math.max(1, Math.ceil(filtered.length / pageSize));
  const safePage = Math.min(page, totalPages);
  const visible = filtered.slice((safePage - 1) * pageSize, safePage * pageSize);

  useEffect(() => {
    setPage(1);
  }, [query, groupFilter, pageSize]);

  const handleRefresh = async () => {
    if (refreshing) return;
    setRefreshing(true);
    try {
      await Promise.all([loadDevices(), signedIn ? loadCloudDevices() : Promise.resolve()]);
    } finally {
      window.setTimeout(() => setRefreshing(false), 320);
    }
  };

  const onCreateGroup = async () => {
    const trimmed = newGroupName.trim();
    if (!trimmed) {
      setAddingGroup(false);
      return;
    }
    try {
      await createCloudGroup(trimmed);
      setNewGroupName("");
      setAddingGroup(false);
    } catch (e) {
      setNoticeText(toAccountError(e).message);
    }
  };

  const connectRow = (row: UnifiedDevice) => {
    if (!row.code) return;
    if (row.source === "owned" && row.owned) {
      const d = row.owned;
      void openSession(row.code, row.local?.quality ?? presetSettings(preset, codec), {
        hostKey: d.hostKey || null,
        name: d.liveName || d.hostname,
        os: d.liveOs || d.os,
        pairing: null,
      });
    } else if (row.source === "cloudSaved" && row.cloudSaved) {
      const d = row.cloudSaved;
      void openSession(row.code, row.local?.quality ?? presetSettings(preset, codec), {
        hostKey: d.hostKey || null,
        resume: d.resumeToken,
        name: d.hostName,
        os: d.hostOs,
      });
    } else if (row.local) {
      void openSession(row.local.code, row.local.quality ?? presetSettings(preset, codec));
    }
  };

  const openRowTerminal = (row: UnifiedDevice) => {
    if (!row.code) return;
    if (row.source === "owned" && row.owned) {
      const d = row.owned;
      void openTerminal(row.code, {
        hostKey: d.hostKey || null,
        name: d.liveName || d.hostname,
        os: d.liveOs || d.os,
        pairing: null,
      });
    } else if (row.source === "cloudSaved" && row.cloudSaved) {
      const d = row.cloudSaved;
      void openTerminal(row.code, {
        hostKey: d.hostKey || null,
        resume: d.resumeToken,
        name: d.hostName,
        os: d.hostOs,
      });
    } else if (row.local) {
      void openTerminal(row.local.code);
    }
  };

  const commitRename = (row: UnifiedDevice, nextVal: string) => {
    const trimmed = nextVal.trim();
    setEditingRowKey(null);
    if (trimmed === row.title) return;
    if (row.source === "owned" && row.owned) {
      void renameOwnedDevice(row.owned.id, trimmed).catch((err) => setNoticeText(toAccountError(err).message));
    } else if (row.source === "cloudSaved" && row.cloudSaved) {
      void renameCloudSaved(row.cloudSaved.id, trimmed).catch((err) => setNoticeText(toAccountError(err).message));
    } else if (row.local) {
      renameDevice(row.local.code, trimmed);
    }
  };

  const removeRow = (row: UnifiedDevice) => {
    setMenuRowKey(null);
    if (row.source === "owned" && row.owned) {
      void unbindOwnedDevice(row.owned.id).catch((err) => setNoticeText(toAccountError(err).message));
    } else if (row.source === "cloudSaved" && row.cloudSaved) {
      void removeCloudSaved(row.cloudSaved.id).catch((err) => setNoticeText(toAccountError(err).message));
    } else if (row.local) {
      forgetDevice(row.local.code);
      setRemovedLocal(row.local);
    }
  };

  const cycleSort = () => {
    setSortMode((m) => (m === "default" ? "name" : m === "name" ? "status" : "default"));
  };

  return (
    <div className="dl-page">
      {/* 标题行 */}
      <div className="dl-header">
        <span className="dl-header-icon">
          <IconMonitor size={24} />
        </span>
        <h1>{t("home.nav.devices")}</h1>
      </div>

      {/* 搜索条 + 刷新 */}
      <div className="dl-search-row">
        <label className="dl-search-pill">
          <IconSearch size={17} />
          <input
            value={query}
            placeholder={t("home.searchPlaceholder")}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => e.key === "Escape" && setQuery("")}
          />
          {query && (
            <button type="button" className="dl-search-clear" aria-label={t("connect.clear")} onClick={() => setQuery("")}>
              <IconClose size={13} />
            </button>
          )}
        </label>
        <button
          type="button"
          className="dl-refresh-btn"
          title={t("home.refresh")}
          aria-label={t("home.refresh")}
          onClick={() => void handleRefresh()}
        >
          <IconRefresh size={18} className={refreshing || cloudLoading ? "spin" : undefined} />
        </button>
      </div>

      {/* 分组过滤胶囊 + 创建分组 */}
      <div className="dl-groups-row">
        <div className="dl-groups-list">
          <button
            type="button"
            className={`dl-chip ${groupFilter === "all" ? "active" : ""}`}
            onClick={() => setGroupFilter("all")}
          >
            <IconGridFilled size={14} />
            <span>{t("home.allDevices")}</span>
            <span className="dl-chip-count">{groupCounts.total}</span>
          </button>

          {groups.map((g) => (
            <div key={g.id} className={`dl-chip-wrap ${groupFilter === g.id ? "active" : ""}`}>
              {editingGroupId === g.id ? (
                <input
                  className="group-edit-input"
                  autoFocus
                  defaultValue={g.name}
                  maxLength={32}
                  onFocus={(e) => e.target.select()}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      const v = e.currentTarget.value.trim();
                      setEditingGroupId(null);
                      if (v && v !== g.name) {
                        void renameCloudGroup(g.id, v).catch((err) => setNoticeText(toAccountError(err).message));
                      }
                    } else if (e.key === "Escape") {
                      setEditingGroupId(null);
                    }
                  }}
                  onBlur={(e) => {
                    const v = e.currentTarget.value.trim();
                    setEditingGroupId(null);
                    if (v && v !== g.name) {
                      void renameCloudGroup(g.id, v).catch((err) => setNoticeText(toAccountError(err).message));
                    }
                  }}
                />
              ) : (
                <>
                  <button type="button" className="dl-chip-btn" onClick={() => setGroupFilter(g.id)}>
                    <IconFolder size={14} />
                    <span>{g.name}</span>
                    <span className="dl-chip-count">{groupCounts.map.get(g.id) ?? 0}</span>
                  </button>
                  <button
                    type="button"
                    className="group-mini-btn"
                    title={t("devices.rename")}
                    onClick={() => setEditingGroupId(g.id)}
                  >
                    <IconPencil size={11} />
                  </button>
                  <button
                    type="button"
                    className="group-mini-btn"
                    title={t("cloud.deleteGroup")}
                    onClick={() => void deleteCloudGroup(g.id).catch((err) => setNoticeText(toAccountError(err).message))}
                  >
                    <IconClose size={11} />
                  </button>
                </>
              )}
            </div>
          ))}

          {(signedIn || groupCounts.ungrouped > 0) && (
            <button
              type="button"
              className={`dl-chip ${groupFilter === "ungrouped" ? "active" : ""}`}
              onClick={() => setGroupFilter("ungrouped")}
            >
              <IconFolder size={14} />
              <span>{t("cloud.ungrouped")}</span>
              <span className="dl-chip-count">{groupCounts.ungrouped}</span>
            </button>
          )}
        </div>

        <span className="dl-groups-sep" aria-hidden />

        {addingGroup ? (
          <form
            className="group-add-form"
            onSubmit={(e) => {
              e.preventDefault();
              void onCreateGroup();
            }}
          >
            <input
              className="group-add-input"
              autoFocus
              value={newGroupName}
              maxLength={32}
              placeholder={t("cloud.groupNamePlaceholder")}
              onChange={(e) => setNewGroupName(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  setAddingGroup(false);
                  setNewGroupName("");
                }
              }}
            />
            <button type="submit" className="text-btn small">
              {t("cloud.add")}
            </button>
          </form>
        ) : (
          <button
            type="button"
            className="dl-create-group"
            onClick={() => {
              if (!signedIn) setNoticeText(t("home.signInGroupHint"));
              else setAddingGroup(true);
            }}
          >
            <span>+ {t("home.createGroup")}</span>
          </button>
        )}
      </div>

      {/* 状态提示 / 撤销移除条 */}
      {(cloudError || noticeText) && (
        <div className="undo-bar" role="status">
          <span>{cloudError || noticeText}</span>
          {cloudError ? (
            <button type="button" className="text-btn" onClick={() => void loadCloudDevices()}>
              {t("cloud.retry")}
            </button>
          ) : !signedIn && api.account && noticeText === t("home.signInGroupHint") ? (
            <button
              type="button"
              className="text-btn"
              onClick={() => {
                setNoticeText(null);
                store.openAuth("login");
              }}
            >
              {t("account.signInNow")}
            </button>
          ) : null}
        </div>
      )}
      {removedLocal && (
        <div className="undo-bar" role="status">
          <span>{t("devices.removed", { name: deviceTitle(removedLocal) })}</span>
          <button
            type="button"
            className="text-btn"
            onClick={() => {
              restoreDevice(removedLocal);
              setRemovedLocal(null);
            }}
          >
            {t("devices.undo")}
          </button>
        </div>
      )}

      {/* 设备表格主区域 */}
      <div className="dl-table-wrap">
        {allRows.length === 0 && !cloudLoading ? (
          <div className="dl-empty">
            <div className="dl-empty-icon">
              <IconMonitor size={28} />
            </div>
            <div className="dl-empty-title">{t("home.emptyTitle")}</div>
            <p className="muted small">{t("home.emptyHint")}</p>
            <div className="dl-empty-actions">
              {!signedIn && api.account && (
                <button type="button" className="primary-btn small" onClick={() => store.openAuth("login")}>
                  <IconUser size={15} />
                  <span>{t("account.signInNow")} / {t("account.registerNow")}</span>
                </button>
              )}
              <button
                type="button"
                className={!signedIn && api.account ? "secondary-btn small" : "primary-btn small"}
                onClick={onGoAssist}
              >
                <IconAssist size={15} />
                <span>{t("home.goAssist")}</span>
              </button>
            </div>
          </div>
        ) : (
          <div className="dl-table" role="table" aria-label={t("home.nav.devices")}>
            <div className="dl-thead" role="row">
              <div className="dl-th dl-col-name" role="columnheader">
                <button type="button" className="dl-sort-btn" title={t("home.sortHint")} onClick={cycleSort}>
                  <span>{t("home.colName")}</span>
                  <IconSort size={13} className={sortMode !== "default" ? "active" : undefined} />
                </button>
              </div>
              <div className="dl-th dl-col-status" role="columnheader">
                {t("home.colStatus")}
              </div>
              <div className="dl-th dl-col-time" role="columnheader">
                {t("home.colLastConnected")}
              </div>
              <div className="dl-th dl-col-act" role="columnheader">
                {t("home.colActions")}
              </div>
            </div>

            <div className="dl-tbody" role="rowgroup">
              {visible.length === 0 ? (
                <div className="dl-no-match muted small">{t("devices.noMatch")}</div>
              ) : (
                visible.map((row) => (
                  <DeviceTableRow
                    key={row.key}
                    row={row}
                    session={row.code ? openSessions.get(row.code) : undefined}
                    groups={groups}
                    disabled={busy || !onlineServer}
                    editing={editingRowKey === row.key}
                    menuOpen={menuRowKey === row.key}
                    onConnect={() => connectRow(row)}
                    onTerminal={() => {
                      setMenuRowKey(null);
                      openRowTerminal(row);
                    }}
                    onStartEdit={() => {
                      setMenuRowKey(null);
                      setEditingRowKey(row.key);
                    }}
                    onConfigurePin={() => {
                      setMenuRowKey(null);
                      setPinRow(row);
                    }}
                    onCommitEdit={(v) => commitRename(row, v)}
                    onCancelEdit={() => setEditingRowKey(null)}
                    onToggleMenu={() => setMenuRowKey((cur) => (cur === row.key ? null : row.key))}
                    onCloseMenu={() => setMenuRowKey(null)}
                    onMoveGroup={(gid) => {
                      setMenuRowKey(null);
                      if (row.source === "owned" && row.owned) {
                        void moveOwnedDeviceGroup(row.owned.id, gid).catch((e) => setNoticeText(toAccountError(e).message));
                      } else if (row.source === "cloudSaved" && row.cloudSaved) {
                        void moveCloudSavedGroup(row.cloudSaved.id, gid).catch((e) => setNoticeText(toAccountError(e).message));
                      }
                    }}
                    onRemove={() => removeRow(row)}
                  />
                ))
              )}
            </div>
          </div>
        )}
      </div>

      {/* 底部分页条 */}
      <footer className="dl-footer">
        <span className="dl-total">{t("home.totalDevices", { n: filtered.length })}</span>
        <div className="dl-pager">
          <button
            type="button"
            className="dl-page-btn"
            disabled={safePage <= 1}
            aria-label="Previous"
            onClick={() => setPage((p) => Math.max(1, p - 1))}
          >
            <IconChevronLeft size={15} />
          </button>
          {Array.from({ length: totalPages }, (_, idx) => idx + 1)
            .slice(Math.max(0, safePage - 3), Math.min(totalPages, safePage + 2))
            .map((p) => (
              <button
                key={p}
                type="button"
                className={`dl-page-btn num ${p === safePage ? "active" : ""}`}
                onClick={() => setPage(p)}
              >
                {p}
              </button>
            ))}
          <button
            type="button"
            className="dl-page-btn"
            disabled={safePage >= totalPages}
            aria-label="Next"
            onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
          >
            <IconChevronRight size={15} />
          </button>
          <select
            className="dl-page-size"
            value={pageSize}
            aria-label={t("home.perPage", { n: pageSize })}
            onChange={(e) => setPageSize(Number(e.target.value))}
          >
            {PAGE_SIZES.map((n) => (
              <option key={n} value={n}>
                {t("home.perPage", { n })}
              </option>
            ))}
          </select>
        </div>
      </footer>
      {pinRow && (
        <UnlockPinDialog
          row={pinRow}
          savedPin={devices.find((d) => d.code === pinRow.code)?.unlockPin ?? null}
          onClose={() => setPinRow(null)}
        />
      )}
    </div>
  );
}

function DeviceTableRow({
  row,
  session,
  groups,
  disabled,
  editing,
  menuOpen,
  onConnect,
  onTerminal,
  onStartEdit,
  onConfigurePin,
  onCommitEdit,
  onCancelEdit,
  onToggleMenu,
  onCloseMenu,
  onMoveGroup,
  onRemove,
}: {
  row: UnifiedDevice;
  session: RemoteSession | undefined;
  groups: DeviceGroup[];
  disabled: boolean;
  editing: boolean;
  menuOpen: boolean;
  onConnect: () => void;
  onTerminal: () => void;
  onStartEdit: () => void;
  onConfigurePin: () => void;
  onCommitEdit: (value: string) => void;
  onCancelEdit: () => void;
  onToggleMenu: () => void;
  onCloseMenu: () => void;
  onMoveGroup: (groupId: string | null) => void;
  onRemove: () => void;
}) {
  const t = useT();
  useSession(session);
  const canConnect = session ? true : !disabled && row.code.length === 6 && row.online !== false;
  const canTerminal = !disabled && row.code.length === 6 && row.online !== false;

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
      : relativeTime(row.lastUsed, Date.now(), getLang() === "zh" ? "zh-CN" : "en")
    : row.os || (row.code ? fmtCode(row.code) : "—");

  return (
    <div
      className={`dl-tr ${row.online === false && !session ? "is-offline" : ""}`}
      role="row"
      onDoubleClick={() => canConnect && !editing && onConnect()}
    >
      <div className="dl-td dl-col-name" role="cell">
        <span className="dl-os-icon">
          <DeviceOsIcon os={row.os} name={row.title} size={24} />
        </span>
        <div className="dl-name-wrap">
          {editing ? (
            <input
              className="dl-rename-input"
              autoFocus
              defaultValue={row.title}
              maxLength={60}
              onFocus={(e) => e.target.select()}
              onKeyDown={(e) => {
                if (e.key === "Enter") onCommitEdit(e.currentTarget.value);
                else if (e.key === "Escape") onCancelEdit();
              }}
              onBlur={(e) => onCommitEdit(e.currentTarget.value)}
            />
          ) : (
            <>
              <span className="dl-name-text" title={[row.hostname, row.os, row.code && fmtCode(row.code)].filter(Boolean).join(" · ")}>
                {row.title}
              </span>
              {row.local?.unlockPin && (
                <span className="dl-pin-badge" title={t("devices.unlockPinBadge")} aria-label={t("devices.unlockPinBadge")}>
                  <IconLock size={12} />
                </span>
              )}
              {row.code && <span className="dl-code-hint mono">{fmtCode(row.code)}</span>}
            </>
          )}
        </div>
      </div>

      <div className="dl-td dl-col-status" role="cell">
        <span className={`dl-status ${statusKind}`}>
          <span className="dl-status-dot" />
          <span>{statusLabel}</span>
        </span>
      </div>

      <div className="dl-td dl-col-time" role="cell">
        <span className="dl-time-text">{timeLabel}</span>
      </div>

      <div className="dl-td dl-col-act" role="cell">
        <button type="button" className="dl-connect-btn" disabled={!canConnect} onClick={onConnect}>
          <IconPlay size={11} />
          <span>{t(session ? "home.switch" : "home.connect")}</span>
        </button>

        <div className="menu-anchor">
          <button
            type="button"
            className={`dl-more-btn ${menuOpen ? "on" : ""}`}
            title={t("home.more")}
            aria-label={t("home.more")}
            aria-expanded={menuOpen}
            onClick={onToggleMenu}
          >
            <IconMoreVertical size={16} />
          </button>

          {menuOpen && (
            <Popover className="dropdown dl-row-menu" onClose={onCloseMenu}>
              <button type="button" className="dd-item" disabled={!canTerminal} onClick={onTerminal}>
                <span className="dd-main">
                  <IconTerminal size={15} />
                  <span>{t("devices.terminal")}</span>
                </span>
              </button>
              <button type="button" className="dd-item" onClick={onStartEdit}>
                <span className="dd-main">
                  <IconPencil size={14} />
                  <span>{t("devices.rename")}</span>
                </span>
              </button>
              {row.code.length === 6 && isWindowsOrUnknownOs(row.os) && (
                <button type="button" className="dd-item" onClick={onConfigurePin}>
                  <span className="dd-main">
                    <IconLock size={14} />
                    <span>{t("devices.unlockPin")}</span>
                  </span>
                  {row.local?.unlockPin && <span className="dl-pin-pill">{t("devices.unlockPinSet")}</span>}
                </button>
              )}
              {row.source !== "local" && groups.length > 0 && (
                <>
                  <div className="dd-sep" />
                  <div className="dl-menu-label">{t("cloud.moveGroup")}</div>
                  <button
                    type="button"
                    className={`dd-item ${row.groupId === null ? "active" : ""}`}
                    onClick={() => onMoveGroup(null)}
                  >
                    <span className="dd-main">
                      <IconFolder size={14} />
                      <span>{t("cloud.ungrouped")}</span>
                    </span>
                  </button>
                  {groups.map((g) => (
                    <button
                      key={g.id}
                      type="button"
                      className={`dd-item ${row.groupId === g.id ? "active" : ""}`}
                      onClick={() => onMoveGroup(g.id)}
                    >
                      <span className="dd-main">
                        <IconFolder size={14} />
                        <span>{g.name}</span>
                      </span>
                    </button>
                  ))}
                </>
              )}
              <div className="dd-sep" />
              <button type="button" className="dd-item account-logout-item" onClick={onRemove}>
                <span className="dd-main">
                  <IconClose size={14} />
                  <span>{t(row.source === "owned" ? "cloud.unbind" : "devices.forget")}</span>
                </span>
              </button>
            </Popover>
          )}
        </div>
      </div>
    </div>
  );
}

function UnlockPinDialog({
  row,
  savedPin,
  onClose,
}: {
  row: UnifiedDevice;
  savedPin: string | null;
  onClose: () => void;
}) {
  const t = useT();
  const titleId = useId();
  const [pin, setPin] = useState(savedPin ?? "");
  const [show, setShow] = useState(false);

  useEffect(() => {
    const esc = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", esc);
    return () => window.removeEventListener("keydown", esc);
  }, [onClose]);

  const valid = isValidUnlockPin(pin);
  const showError = pin.length > 0 && !valid;
  const targetMeta = {
    code: row.code,
    name: row.hostname || row.title,
    os: row.os,
    hostKey: row.local?.hostKey ?? row.owned?.hostKey ?? row.cloudSaved?.hostKey ?? null,
  };

  return (
    <div
      className="modal-backdrop"
      data-tauri-drag-region="false"
      onPointerDown={(e) => e.target === e.currentTarget && onClose()}
    >
      <div className="modal" role="dialog" aria-modal="true" aria-labelledby={titleId}>
        <div className="modal-icon accent">
          <IconLock size={20} />
        </div>
        <h3 id={titleId}>{t("devices.unlockPinTitle")}</h3>
        <p className="pin-modal-target">{t("devices.unlockPinTarget", { name: row.title })}</p>
        <p>{t("devices.unlockPinHint")}</p>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (!valid) return;
            setDeviceUnlockPin(targetMeta, pin);
            onClose();
          }}
        >
          <div className="auth-input-wrap pin-input-wrap">
            <IconLock size={15} className="auth-input-icon" />
            <input
              type={show ? "text" : "password"}
              inputMode="numeric"
              pattern="[0-9]*"
              autoComplete="off"
              spellCheck={false}
              maxLength={UNLOCK_PIN_MAX_LEN}
              autoFocus
              aria-label={t("devices.unlockPinTitle")}
              placeholder={t("devices.unlockPinPlaceholder")}
              value={pin}
              onChange={(e) => setPin(e.target.value.replace(/\D/g, "").slice(0, UNLOCK_PIN_MAX_LEN))}
            />
            <button
              type="button"
              className="auth-eye-btn"
              aria-label={t(show ? "devices.unlockPinHide" : "devices.unlockPinShow")}
              title={t(show ? "devices.unlockPinHide" : "devices.unlockPinShow")}
              onClick={() => setShow((v) => !v)}
            >
              {show ? <IconEyeOff size={15} /> : <IconEye size={15} />}
            </button>
          </div>
          {showError && <p className="pin-error">{t("devices.unlockPinInvalid")}</p>}
          <div className="modal-actions pin-modal-actions">
            {savedPin !== null && (
              <button
                type="button"
                className="danger-btn pin-modal-clear"
                onClick={() => {
                  setDeviceUnlockPin(targetMeta, null);
                  onClose();
                }}
              >
                {t("devices.unlockPinClear")}
              </button>
            )}
            <button type="button" className="ghost-btn" onClick={onClose}>
              {t("devices.unlockPinCancel")}
            </button>
            <button type="submit" className="primary-btn" disabled={!valid}>
              {t("devices.unlockPinSave")}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}

// ───────────────────────── 2. 远程协助（6 位控制码快速连接） ─────────────────────────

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

  useEffect(() => {
    if (!busy && error && !PAIRING_PROBLEMS.has(error.kind)) inputs.current[5]?.focus();
  }, [busy, error]);

  if (!draft) return null;
  const { digits, preset, presetTouched, pairing } = draft;
  const codec: Codec = bestCodec(decoders);
  const code = digits.join("");
  const ready = /^\d{6}$/.test(code) && code[0] !== "0";
  const online = server.state === "connected";

  const knownLocal = ready ? devices.find((d) => d.code === code) : undefined;
  const knownCloudOwned = ready && signedIn && !knownLocal ? cloud?.ownedDevices.find((d) => padCode(d.code) === code) : undefined;
  const knownCloudSaved =
    ready && signedIn && !knownLocal && !knownCloudOwned
      ? cloud?.savedDevices.find((d) => padCode(d.code) === code)
      : undefined;
  const knownTitle = knownLocal
    ? deviceTitle(knownLocal)
    : knownCloudOwned
      ? ownedTitle(knownCloudOwned)
      : knownCloudSaved
        ? cloudSavedTitle(knownCloudSaved)
        : null;

  const pairingProblem = error && PAIRING_PROBLEMS.has(error.kind);
  const showPairing = pairingProblem || pairing.length > 0;
  const pairingReady = /^\d{6}$/.test(pairing);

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

  const connect = () => {
    if (!ready || busy || !online) return;
    void openSession(code, presetSettings(preset, codec), {
      pairing: pairingReady ? pairing : null,
      overrideQuality: presetTouched,
    });
  };

  const connectTerminal = () => {
    if (!ready || busy || !online) return;
    void openTerminal(code, { pairing: pairingReady ? pairing : null });
  };

  const enter = () => (draft.terminal ? connectTerminal() : connect());

  return (
    <div className="assist-page">
      <div className="dl-header">
        <span className="dl-header-icon">
          <IconAssist size={24} />
        </span>
        <h1>{t("home.nav.assist")}</h1>
      </div>

      <section className="nt-card assist-card">
        <div className="nt-head">
          <h2>{t("connect.title")}</h2>
          <p className="muted">{t("connect.hint")}</p>
        </div>

        <div className="nt-field">
          <div className="nt-label">
            <span>
              {t("connect.code")}
              {knownTitle && <span className="nt-known">{t("devices.known", { name: knownTitle })}</span>}
            </span>
            {code.length > 0 && !busy && (
              <button type="button" className="text-btn" onClick={() => (resetDraft(), inputs.current[0]?.focus())}>
                {t("connect.clear")}
              </button>
            )}
          </div>
          <div
            className={`code-inputs ${error ? "invalid" : ""}`}
            onPaste={(e) => (e.preventDefault(), setFrom(0, e.clipboardData.getData("text")))}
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
                  if (v.length > 1) return setFrom(i, v);
                  if (/^\d$/.test(v)) setFrom(i, v);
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

        {showPairing && (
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
              onChange={(e) => store.patchDraft({ pairing: e.target.value.replace(/\D/g, "").slice(0, 6) })}
              onKeyDown={(e) => {
                if (e.key === "Enter") enter();
              }}
            />
            <div className="preset-desc muted small">{t("connect.pairingHint")}</div>
          </div>
        )}

        <div className="nt-field">
          <div className="nt-label">
            <span>{t("connect.quality")}</span>
          </div>
          <div className="segmented presets">
            {PRESETS.map((p) => (
              <button
                type="button"
                key={p.id}
                className={preset === p.id ? "active" : ""}
                title={presetDesc(p.id)}
                onClick={() => store.patchDraft({ preset: p.id, presetTouched: true })}
                disabled={busy}
              >
                {presetName(p.id)}
              </button>
            ))}
          </div>
          <div className="preset-desc muted small">
            {presetDesc(preset)} · {t("connect.prefer", { codec: CODEC_LABEL[codec] })}
          </div>
        </div>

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
          <button type="button" className="primary-btn" disabled={!ready || busy || !online} onClick={connect}>
            {busy && !draft.terminal ? <span className="spinner" /> : <IconBolt size={18} />}
            <span>{busy ? t("connect.busy") : !online ? t("connect.waitServer") : t("connect.go")}</span>
          </button>
          <button
            type="button"
            className="secondary-btn"
            disabled={!ready || busy || !online}
            title={t("connect.terminalTip")}
            onClick={connectTerminal}
          >
            {busy && draft.terminal ? <span className="spinner" /> : <IconTerminal size={18} />}
            <span>{t("connect.terminal")}</span>
          </button>
        </div>
      </section>
    </div>
  );
}

// ───────────────────────── 3. 高级设置（Google 极简卡片式设置页） ─────────────────────────

function AdvancedSettingsPage() {
  const t = useT();
  const app = useStore((s) => s.app);
  const account = useStore((s) => s.account);
  const status = useStore(serverStatus);
  const server = useStore((s) => s.server);
  const enhance = useStore((s) => s.enhance);
  const localCursor = useStore((s) => s.localCursor);
  const scrollStyle = useStore((s) => s.scrollStyle);
  const [acctBusy, setAcctBusy] = useState(false);
  const [acctError, setAcctError] = useState<string | null>(null);
  const cursorId = useId();
  const web = api.kind === "web";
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

  return (
    <div className="settings-page">
      <div className="dl-header">
        <span className="dl-header-icon">
          <IconSettings size={24} />
        </span>
        <h1>{t("home.nav.settings")}</h1>
      </div>

      <div className="settings-grid">
        {/* 账号与登录 */}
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

        {/* 常规设置 */}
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

        {/* 中转服务器 */}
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

        {/* 画面与控制偏好 */}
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

        {/* 自动更新（桌面版启用时显示） */}
        <UpdateGroup />

        {/* 快捷键（桌面版） */}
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

        {/* 关于 */}
        <section className="settings-card">
          <div className="settings-card-title">{t("home.nav.about")}</div>
          <div className="settings-about-card">
            <Logo size={36} />
            <div className="settings-about-meta">
              <div className="settings-about-name">airhand</div>
              <div className="muted small">
                {t(web ? "menu.versionWeb" : "menu.version", { version: app?.version ?? "0.4.1" })}
              </div>
            </div>
          </div>
        </section>
      </div>
    </div>
  );
}
