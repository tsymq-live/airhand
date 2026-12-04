// 新建连接标签：输入控制码连接；下面是"我的设备"（连接过的电脑，保存在 config.toml 里），点一下就连。
//
// 输入的内容放在 store 里（Draft），切到别的标签再回来时还在。
import { useEffect, useRef, useState } from "react";
import type { CloudSavedDevice, DeviceGroup, OwnedDevice, SavedDevice } from "../lib/api";
import {
  createCloudGroup,
  deleteCloudGroup,
  fmtCode,
  forgetDevice,
  loadCloudDevices,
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
  toAccountError,
  unbindOwnedDevice,
} from "../lib/actions";
import { deviceTitle, matchDevice, relativeTime } from "../lib/devices";
import { getLang, useT } from "../lib/i18n";
import { problemText, sessionStateText } from "../lib/messages";
import { bestCodec } from "../lib/codec";
import { CODEC_LABEL, PRESETS, matchPreset, presetDesc, presetName, presetSettings, type PresetId } from "../lib/presets";
import type { RemoteSession } from "../lib/session";
import { isDesktop, store, useSession, useStore, type Draft } from "../lib/store";
import type { Codec } from "../lib/api";

/** 这些问题要用户输入配对码（对方的身份变了也是：重新配对才认新的身份） */
const PAIRING_PROBLEMS = new Set(["pairingRequired", "pairingFailed", "pairingUnavailable", "hostKeyChanged"]);
import { IconBolt, IconClose, IconFolder, IconMonitor, IconPencil, IconSearch, IconTerminal, IconWarn } from "./Icons";

export function ConnectView() {
  const t = useT();
  const draft = useStore((s) => s.draft);
  const server = useStore((s) => s.server);
  const serverProblem = useStore((s) => s.serverProblem);
  const decoders = useStore((s) => s.decoders);
  const devices = useStore((s) => s.devices);
  const signedIn = useStore((s) => Boolean(s.account?.signedIn));
  const cloud = useStore((s) => s.cloud);
  const inputs = useRef<(HTMLInputElement | null)[]>([]);

  // 新建连接标签总是有的时候才显示这一页；万一没有（例如状态不一致），补一个
  useEffect(() => {
    if (!draft) store.newTab();
  }, [draft]);

  const busy = draft?.busy ?? false;
  const error = draft?.error ?? null;

  // 打开这一页时光标放在第一个空格里；连接失败后放在最后一格，方便改
  useEffect(() => {
    const digits = store.get().draft?.digits ?? [];
    const i = digits.findIndex((d) => !d);
    inputs.current[i < 0 ? 5 : i]?.focus();
  }, []);
  useEffect(() => {
    // 要配对码时光标留在配对码里
    if (!busy && error && !PAIRING_PROBLEMS.has(error.kind)) inputs.current[5]?.focus();
  }, [busy, error]);

  if (!draft) return null;
  const { digits, preset, presetTouched, pairing } = draft;
  // 还不知道对方支持什么：先按本机能解码的选，连上后会按双方都支持的重新选（见 RemoteSession.fitCodec）
  const codec = bestCodec(decoders);
  const code = digits.join("");
  const ready = /^\d{6}$/.test(code) && code[0] !== "0";
  const online = server.state === "connected";
  // 输入的是我的设备 / 云端设备里的：告诉用户是哪台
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

  // 对方要配对码（或者已经粘贴 / 输入了配对码）：显示配对码一栏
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
    // 一次粘贴了控制码和配对码（12 位）：后面 6 位是配对码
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

  /** 只开终端（不传画面，见 lib/terminal.ts） */
  const connectTerminal = () => {
    if (!ready || busy || !online) return;
    void openTerminal(code, { pairing: pairingReady ? pairing : null });
  };

  /** 回车：接着最近一次的连法（要配对码时输完配对码按回车） */
  const enter = () => (draft.terminal ? connectTerminal() : connect());

  /** 我的设备：用上次的画质和偏好连（没记下画质的用默认预设） */
  const openDevice = (d: SavedDevice) => void openSession(d.code, d.quality ?? presetSettings(preset, codec));

  return (
    <div className="newtab">
      <div className="nt-wrap">
        <section className="nt-card">
          <div className="nt-head">
            <div className="hero-icon">
              <IconMonitor size={26} />
            </div>
            <h1>{t("connect.title")}</h1>
            <p className="muted">{t("connect.hint")}</p>
          </div>

          <div className="nt-field">
            <div className="nt-label">
              <span>
                {t("connect.code")}
                {knownTitle && <span className="nt-known">{t("devices.known", { name: knownTitle })}</span>}
              </span>
              {code.length > 0 && !busy && (
                <button className="text-btn" onClick={() => (resetDraft(), inputs.current[0]?.focus())}>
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
          {/* 连不上服务器：说明为什么连接按钮不能点（会自动重试，重试期间也留着） */}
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
            <button className="primary-btn" disabled={!ready || busy || !online} onClick={connect}>
              {busy && !draft.terminal ? <span className="spinner" /> : <IconBolt size={18} />}
              <span>{busy ? t("connect.busy") : !online ? t("connect.waitServer") : t("connect.go")}</span>
            </button>
            {/* 只想跑命令行程序：不传画面，开一个终端 */}
            <button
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

        {signedIn && <CloudDevices preset={preset} codec={codec} disabled={busy || !online} />}
        {(!signedIn || devices.length > 0) && (
          <MyDevices onOpen={openDevice} onTerminal={(d) => void openTerminal(d.code)} disabled={busy || !online} />
        )}
      </div>
    </div>
  );
}

const padCode = (n: number) => (n > 0 ? String(n).padStart(6, "0") : "");
const ownedTitle = (d: OwnedDevice) =>
  d.alias.trim() || d.liveName?.trim() || d.hostname || (d.code > 0 ? fmtCode(padCode(d.code)) : d.id);
const cloudSavedTitle = (d: CloudSavedDevice) =>
  d.alias.trim() || d.hostName || fmtCode(padCode(d.code));

function matchesCloudQuery(parts: (string | number | null | undefined)[], query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return parts.some((p) => p !== null && p !== undefined && String(p).toLowerCase().includes(q));
}

function GroupSelect({
  value,
  groups,
  onChange,
}: {
  value: string | null;
  groups: DeviceGroup[];
  onChange: (groupId: string | null) => void;
}) {
  const t = useT();
  return (
    <select
      className="device-group-select"
      value={value ?? ""}
      aria-label={t("cloud.group")}
      title={t("cloud.moveGroup")}
      onClick={(e) => e.stopPropagation()}
      onChange={(e) => {
        e.stopPropagation();
        onChange(e.target.value || null);
      }}
    >
      <option value="">{t("cloud.ungrouped")}</option>
      {groups.map((g) => (
        <option key={g.id} value={g.id}>
          {g.name}
        </option>
      ))}
    </select>
  );
}

function CloudDevices({
  preset,
  codec,
  disabled,
}: {
  preset: PresetId;
  codec: Codec;
  disabled: boolean;
}) {
  const t = useT();
  const cloud = useStore((s) => s.cloud);
  const loading = useStore((s) => s.cloudLoading);
  const cloudError = useStore((s) => s.cloudError);
  const sessions = useStore((s) => s.sessions);
  const [groupFilter, setGroupFilter] = useState<string>("all");
  const [query, setQuery] = useState("");
  const [addingGroup, setAddingGroup] = useState(false);
  const [newGroupName, setNewGroupName] = useState("");
  const [editingGroupId, setEditingGroupId] = useState<string | null>(null);
  const [editingOwnedId, setEditingOwnedId] = useState<string | null>(null);
  const [editingSavedId, setEditingSavedId] = useState<string | null>(null);
  const [actionErr, setActionErr] = useState<string | null>(null);

  const groups = cloud?.groups ?? [];
  const owned = cloud?.ownedDevices ?? [];
  const saved = cloud?.savedDevices ?? [];

  useEffect(() => {
    if (groupFilter !== "all" && groupFilter !== "ungrouped" && !groups.some((g) => g.id === groupFilter)) {
      setGroupFilter("all");
    }
  }, [groups, groupFilter]);

  const byGroup = (groupId: string | null) =>
    groupFilter === "all" || (groupFilter === "ungrouped" ? !groupId : groupId === groupFilter);

  const filteredOwned = owned.filter(
    (d) =>
      byGroup(d.groupId) &&
      matchesCloudQuery([d.alias, d.liveName, d.hostname, d.os, d.liveOs, padCode(d.code)], query),
  );
  const filteredSaved = saved.filter(
    (d) =>
      byGroup(d.groupId) &&
      matchesCloudQuery([d.alias, d.hostName, d.hostOs, padCode(d.code)], query),
  );

  const openSessions = new Map(sessions.filter(isDesktop).map((s) => [s.code, s]));

  const onCreateGroup = async () => {
    const trimmed = newGroupName.trim();
    if (!trimmed) {
      setAddingGroup(false);
      return;
    }
    setActionErr(null);
    try {
      await createCloudGroup(trimmed);
      setNewGroupName("");
      setAddingGroup(false);
    } catch (e) {
      setActionErr(toAccountError(e).message);
    }
  };

  const openOwned = (d: OwnedDevice) => {
    if (d.code <= 0) return;
    const codeStr = padCode(d.code);
    void openSession(codeStr, presetSettings(preset, codec), {
      hostKey: d.hostKey || null,
      name: d.liveName || d.hostname,
      os: d.liveOs || d.os,
      pairing: null,
    });
  };

  const openOwnedTerminal = (d: OwnedDevice) => {
    if (d.code <= 0) return;
    const codeStr = padCode(d.code);
    void openTerminal(codeStr, {
      hostKey: d.hostKey || null,
      name: d.liveName || d.hostname,
      os: d.liveOs || d.os,
      pairing: null,
    });
  };

  const openCloudSaved = (d: CloudSavedDevice) => {
    const codeStr = padCode(d.code);
    void openSession(codeStr, presetSettings(preset, codec), {
      hostKey: d.hostKey || null,
      resume: d.resumeToken,
      name: d.hostName,
      os: d.hostOs,
    });
  };

  const openCloudSavedTerminal = (d: CloudSavedDevice) => {
    const codeStr = padCode(d.code);
    void openTerminal(codeStr, {
      hostKey: d.hostKey || null,
      resume: d.resumeToken,
      name: d.hostName,
      os: d.hostOs,
    });
  };

  if (loading && !cloud) {
    return <p className="nt-empty muted small">{t("cloud.loading")}</p>;
  }

  return (
    <div className="cloud-devices">
      {(cloudError || actionErr) && (
        <div className="undo-bar" role="status">
          <span>{cloudError || actionErr}</span>
          <button
            className="text-btn"
            onClick={() => {
              setActionErr(null);
              void loadCloudDevices();
            }}
          >
            {t("cloud.retry")}
          </button>
        </div>
      )}

      <div className="cloud-toolbar">
        <div className="cloud-groups">
          <button
            className={`group-pill ${groupFilter === "all" ? "active" : ""}`}
            onClick={() => setGroupFilter("all")}
          >
            {t("cloud.allGroups")}
          </button>
          <button
            className={`group-pill ${groupFilter === "ungrouped" ? "active" : ""}`}
            onClick={() => setGroupFilter("ungrouped")}
          >
            {t("cloud.ungrouped")}
          </button>
          {groups.map((g) => (
            <div key={g.id} className={`group-pill-wrap ${groupFilter === g.id ? "active" : ""}`}>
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
                        void renameCloudGroup(g.id, v).catch((err) => setActionErr(toAccountError(err).message));
                      }
                    } else if (e.key === "Escape") {
                      setEditingGroupId(null);
                    }
                  }}
                  onBlur={(e) => {
                    const v = e.currentTarget.value.trim();
                    setEditingGroupId(null);
                    if (v && v !== g.name) {
                      void renameCloudGroup(g.id, v).catch((err) => setActionErr(toAccountError(err).message));
                    }
                  }}
                />
              ) : (
                <>
                  <button className="group-pill-btn" onClick={() => setGroupFilter(g.id)}>
                    <IconFolder size={12} />
                    <span>{g.name}</span>
                  </button>
                  <button
                    className="group-mini-btn"
                    title={t("devices.rename")}
                    onClick={() => setEditingGroupId(g.id)}
                  >
                    <IconPencil size={11} />
                  </button>
                  <button
                    className="group-mini-btn"
                    title={t("cloud.deleteGroup")}
                    onClick={() =>
                      void deleteCloudGroup(g.id).catch((err) => setActionErr(toAccountError(err).message))
                    }
                  >
                    <IconClose size={11} />
                  </button>
                </>
              )}
            </div>
          ))}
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
            <button className="group-pill add" onClick={() => setAddingGroup(true)}>
              + {t("cloud.newGroup")}
            </button>
          )}
        </div>

        {(owned.length + saved.length > 0 || query) && (
          <label className="nt-search">
            <IconSearch size={14} />
            <input
              value={query}
              placeholder={t("devices.search")}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === "Escape" && setQuery("")}
            />
          </label>
        )}
      </div>

      <section className="nt-devices">
        <div className="section-title">
          <span>
            <IconMonitor size={14} />
            {t("cloud.ownedTitle")}
            <span className="count">{filteredOwned.length}</span>
          </span>
          <span className="small">{t("cloud.ownedHint")}</span>
        </div>

        {filteredOwned.length === 0 ? (
          <p className="nt-empty muted small">{t(owned.length === 0 ? "cloud.ownedEmpty" : "devices.noMatch")}</p>
        ) : (
          <div className="device-list">
            {filteredOwned.map((d) => {
              const codeStr = padCode(d.code);
              const session = codeStr ? openSessions.get(codeStr) : undefined;
              const off = !session && (disabled || !d.online || d.code <= 0);
              const editing = editingOwnedId === d.id;
              const title = ownedTitle(d);
              const osLabel = d.liveOs || d.os;
              return (
                <div
                  key={d.id}
                  role="button"
                  tabIndex={0}
                  className={`device-item ${session ? "open" : ""} ${off ? "disabled" : ""} ${editing ? "editing" : ""}`}
                  title={[d.hostname, osLabel, codeStr && fmtCode(codeStr)].filter(Boolean).join(" · ")}
                  onClick={() => !off && !editing && openOwned(d)}
                  onKeyDown={(e) => e.key === "Enter" && !off && !editing && openOwned(d)}
                >
                  <span className="avatar">
                    {title.slice(0, 1).toUpperCase()}
                    <span className={`status-dot ${d.online ? "online" : "offline"}`} />
                  </span>
                  <span className="device-meta">
                    {editing ? (
                      <input
                        className="device-rename"
                        autoFocus
                        defaultValue={title}
                        maxLength={60}
                        onClick={(e) => e.stopPropagation()}
                        onFocus={(e) => e.target.select()}
                        onKeyDown={(e) => {
                          e.stopPropagation();
                          if (e.key === "Enter") {
                            const val = e.currentTarget.value.trim();
                            setEditingOwnedId(null);
                            void renameOwnedDevice(d.id, val).catch((err) => setActionErr(toAccountError(err).message));
                          } else if (e.key === "Escape") {
                            setEditingOwnedId(null);
                          }
                        }}
                        onBlur={(e) => {
                          const val = e.currentTarget.value.trim();
                          setEditingOwnedId(null);
                          if (val !== title) {
                            void renameOwnedDevice(d.id, val).catch((err) => setActionErr(toAccountError(err).message));
                          }
                        }}
                      />
                    ) : (
                      <span className="device-name">{title}</span>
                    )}
                    <span className="device-sub">
                      {session && <span className={`dot ${session.state}`} />}
                      {d.online ? t("cloud.online") : t("cloud.offline")}
                      {codeStr ? ` · ${fmtCode(codeStr)}` : ""}
                      {osLabel ? ` · ${osLabel}` : ""}
                    </span>
                  </span>
                  {!editing && (
                    <span className="device-actions">
                      <GroupSelect
                        value={d.groupId}
                        groups={groups}
                        onChange={(gid) =>
                          void moveOwnedDeviceGroup(d.id, gid).catch((err) => setActionErr(toAccountError(err).message))
                        }
                      />
                      <button
                        className="icon-btn subtle"
                        title={t("devices.terminal")}
                        disabled={disabled || !d.online || d.code <= 0}
                        onClick={(e) => {
                          e.stopPropagation();
                          openOwnedTerminal(d);
                        }}
                      >
                        <IconTerminal size={14} />
                      </button>
                      <button
                        className="icon-btn subtle"
                        title={t("devices.rename")}
                        onClick={(e) => {
                          e.stopPropagation();
                          setEditingOwnedId(d.id);
                        }}
                      >
                        <IconPencil size={13} />
                      </button>
                      <button
                        className="icon-btn subtle"
                        title={t("cloud.unbind")}
                        onClick={(e) => {
                          e.stopPropagation();
                          void unbindOwnedDevice(d.id).catch((err) => setActionErr(toAccountError(err).message));
                        }}
                      >
                        <IconClose size={13} />
                      </button>
                    </span>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </section>

      <section className="nt-devices">
        <div className="section-title">
          <span>
            <IconMonitor size={14} />
            {t("cloud.savedTitle")}
            <span className="count">{filteredSaved.length}</span>
          </span>
          <span className="small">{t("cloud.savedHint")}</span>
        </div>

        {filteredSaved.length === 0 ? (
          <p className="nt-empty muted small">{t(saved.length === 0 ? "cloud.savedEmpty" : "devices.noMatch")}</p>
        ) : (
          <div className="device-list">
            {filteredSaved.map((d) => {
              const codeStr = padCode(d.code);
              const session = openSessions.get(codeStr);
              const off = disabled && !session;
              const editing = editingSavedId === d.id;
              const title = cloudSavedTitle(d);
              return (
                <div
                  key={d.id}
                  role="button"
                  tabIndex={0}
                  className={`device-item ${session ? "open" : ""} ${off ? "disabled" : ""} ${editing ? "editing" : ""}`}
                  title={[d.hostName, d.hostOs, fmtCode(codeStr)].filter(Boolean).join(" · ")}
                  onClick={() => !off && !editing && openCloudSaved(d)}
                  onKeyDown={(e) => e.key === "Enter" && !off && !editing && openCloudSaved(d)}
                >
                  <span className="avatar">{title.slice(0, 1).toUpperCase()}</span>
                  <span className="device-meta">
                    {editing ? (
                      <input
                        className="device-rename"
                        autoFocus
                        defaultValue={title}
                        maxLength={60}
                        onClick={(e) => e.stopPropagation()}
                        onFocus={(e) => e.target.select()}
                        onKeyDown={(e) => {
                          e.stopPropagation();
                          if (e.key === "Enter") {
                            const val = e.currentTarget.value.trim();
                            setEditingSavedId(null);
                            void renameCloudSaved(d.id, val).catch((err) => setActionErr(toAccountError(err).message));
                          } else if (e.key === "Escape") {
                            setEditingSavedId(null);
                          }
                        }}
                        onBlur={(e) => {
                          const val = e.currentTarget.value.trim();
                          setEditingSavedId(null);
                          if (val !== title) {
                            void renameCloudSaved(d.id, val).catch((err) => setActionErr(toAccountError(err).message));
                          }
                        }}
                      />
                    ) : (
                      <span className="device-name">{title}</span>
                    )}
                    <span className="device-sub">
                      {session && <span className={`dot ${session.state}`} />}
                      {fmtCode(codeStr)}
                      {d.hostOs ? ` · ${d.hostOs}` : ""}
                    </span>
                  </span>
                  {!editing && (
                    <span className="device-actions">
                      <GroupSelect
                        value={d.groupId}
                        groups={groups}
                        onChange={(gid) =>
                          void moveCloudSavedGroup(d.id, gid).catch((err) => setActionErr(toAccountError(err).message))
                        }
                      />
                      <button
                        className="icon-btn subtle"
                        title={t("devices.terminal")}
                        disabled={disabled}
                        onClick={(e) => {
                          e.stopPropagation();
                          openCloudSavedTerminal(d);
                        }}
                      >
                        <IconTerminal size={14} />
                      </button>
                      <button
                        className="icon-btn subtle"
                        title={t("devices.rename")}
                        onClick={(e) => {
                          e.stopPropagation();
                          setEditingSavedId(d.id);
                        }}
                      >
                        <IconPencil size={13} />
                      </button>
                      <button
                        className="icon-btn subtle"
                        title={t("devices.forget")}
                        onClick={(e) => {
                          e.stopPropagation();
                          void removeCloudSaved(d.id).catch((err) => setActionErr(toAccountError(err).message));
                        }}
                      >
                        <IconClose size={13} />
                      </button>
                    </span>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
}

/** 超过这么多台时显示搜索框 */
const SEARCH_FROM = 7;

/** 我的设备：连接过的电脑，最近连过的在前面。点一下就连；可以重命名、移除（能撤销） */
function MyDevices({
  onOpen,
  onTerminal,
  disabled,
}: {
  onOpen: (d: SavedDevice) => void;
  onTerminal: (d: SavedDevice) => void;
  disabled: boolean;
}) {
  const t = useT();
  const devices = useStore((s) => s.devices);
  const saved = useStore((s) => s.devicesSaved);
  const sessions = useStore((s) => s.sessions);
  const [query, setQuery] = useState("");
  const [editing, setEditing] = useState<string | null>(null);
  const [removed, setRemoved] = useState<SavedDevice | null>(null);

  // 撤销的机会只保留一会儿
  useEffect(() => {
    if (!removed) return;
    const timer = window.setTimeout(() => setRemoved(null), 6000);
    return () => clearTimeout(timer);
  }, [removed]);

  if (devices.length === 0 && !removed) {
    // 第一次用：告诉用户连过的电脑会出现在这里
    return saved ? <p className="nt-empty muted small">{t("devices.empty")}</p> : null;
  }
  // 桌面会话开着的显示"已打开"、点一下切过去；终端可以开好几个，不算
  const open = new Map(sessions.filter(isDesktop).map((s) => [s.code, s]));
  const shown = devices.filter((d) => matchDevice(d, query));

  return (
    <section className="nt-devices">
      <div className="section-title">
        <span>
          <IconMonitor size={14} />
          {t("devices.title")}
          <span className="count">{devices.length}</span>
        </span>
        {devices.length >= SEARCH_FROM ? (
          <label className="nt-search">
            <IconSearch size={14} />
            <input
              value={query}
              placeholder={t("devices.search")}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === "Escape" && setQuery("")}
            />
          </label>
        ) : (
          <span className="small">{t(saved ? "devices.hint" : "devices.hintWeb")}</span>
        )}
      </div>

      {removed && (
        <div className="undo-bar" role="status">
          <span>{t("devices.removed", { name: deviceTitle(removed) })}</span>
          <button
            className="text-btn"
            onClick={() => {
              restoreDevice(removed);
              setRemoved(null);
            }}
          >
            {t("devices.undo")}
          </button>
        </div>
      )}

      <div className="device-list">
        {shown.map((d) => (
          <DeviceItem
            key={d.code}
            d={d}
            session={open.get(d.code)}
            disabled={disabled}
            editing={editing === d.code}
            onOpen={() => onOpen(d)}
            onTerminal={() => onTerminal(d)}
            onEdit={(on) => setEditing(on ? d.code : null)}
            onForget={() => {
              forgetDevice(d.code);
              setRemoved(d);
            }}
          />
        ))}
      </div>
      {shown.length === 0 && <p className="nt-empty muted small">{t("devices.noMatch")}</p>}
    </section>
  );
}

function DeviceItem({
  d,
  session,
  disabled,
  editing,
  onOpen,
  onTerminal,
  onEdit,
  onForget,
}: {
  d: SavedDevice;
  /** 已经打开的标签（点一下就切过去） */
  session: RemoteSession | undefined;
  disabled: boolean;
  editing: boolean;
  onOpen: () => void;
  onTerminal: () => void;
  onEdit: (on: boolean) => void;
  onForget: () => void;
}) {
  const t = useT();
  useSession(session);
  const title = deviceTitle(d);
  // 打开着的可以随时切过去；其余的要等服务器连上、没有正在进行的连接
  const off = disabled && !session;
  const status = session
    ? session.state === "live"
      ? t("devices.open")
      : sessionStateText(session)
    : relativeTime(d.lastUsed, Date.now(), getLang() === "zh" ? "zh-CN" : "en");
  const p = d.quality ? matchPreset(d.quality) : null;
  const finish = (value: string | null) => {
    if (value !== null) renameDevice(d.code, value);
    onEdit(false);
  };

  return (
    <div
      role="button"
      tabIndex={0}
      className={`device-item ${session ? "open" : ""} ${off ? "disabled" : ""} ${editing ? "editing" : ""}`}
      title={[title !== d.name && d.name, d.os, fmtCode(d.code)].filter(Boolean).join(" · ")}
      onClick={() => !off && !editing && onOpen()}
      onKeyDown={(e) => e.key === "Enter" && !off && !editing && onOpen()}
    >
      <span className="avatar">{title.slice(0, 1).toUpperCase()}</span>
      <span className="device-meta">
        {editing ? (
          <input
            className="device-rename"
            autoFocus
            defaultValue={title}
            maxLength={60}
            onClick={(e) => e.stopPropagation()}
            onFocus={(e) => e.target.select()}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Enter") finish(e.currentTarget.value);
              else if (e.key === "Escape") finish(null);
            }}
            onBlur={(e) => finish(e.currentTarget.value)}
          />
        ) : (
          <span className="device-name">{title}</span>
        )}
        <span className="device-sub">
          {session && <span className={`dot ${session.state}`} />}
          {fmtCode(d.code)}
          {status && ` · ${status}`}
          {!session && d.quality && ` · ${p ? presetName(p) : t("connect.customQuality")}`}
        </span>
      </span>
      {!editing && (
        <span className="device-actions">
          <button
            className="icon-btn subtle"
            title={t("devices.terminal")}
            disabled={disabled}
            onClick={(e) => {
              e.stopPropagation();
              onTerminal();
            }}
          >
            <IconTerminal size={14} />
          </button>
          <button
            className="icon-btn subtle"
            title={t("devices.rename")}
            onClick={(e) => {
              e.stopPropagation();
              onEdit(true);
            }}
          >
            <IconPencil size={13} />
          </button>
          <button
            className="icon-btn subtle"
            title={t("devices.forget")}
            onClick={(e) => {
              e.stopPropagation();
              onForget();
            }}
          >
            <IconClose size={13} />
          </button>
        </span>
      )}
    </div>
  );
}
