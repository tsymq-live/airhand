import { ActionConfirm } from "./ActionConfirm";
import { FileTypeIcon } from "./FileTypeIcon";
import { OS } from "../lib/platform";
import { AnnotationPanel, AnnotationToggle } from "./Annotation";
import {
  type FormEvent, type ReactNode, useCallback, useEffect,
  useId, useMemo,
  useRef, useState, useSyncExternalStore,
} from "react";
import { MAX_VIRTUAL_SESSIONS_PER_HOST, fmtCode, openSession, openVirtualScreen, switchDesktopMode, toggleFullscreen } from "../lib/actions";
import { api, MOUSE_MODES, type MouseMode, type Platform, type PortMappingRule } from "../lib/api";
import { isMutableNoticeKind } from "../lib/device-prefs";
import { FileWorkspace } from "./FileWorkspace";
import { LocalFiles } from "../lib/files";
import { gamepads } from "../lib/gamepad";
import { type MsgKey, t, useT } from "../lib/i18n";
import { errorText, gamepadHint, noticeText, sessionStateText } from "../lib/messages";
import { ConnectionInfo } from "./ConnectionInfo";
import { SCROLL_STYLES } from "../lib/scroll-style";
import { VIRTUAL_SCALES } from "../lib/device-prefs";
import { SCALE_MODES, ZOOM_LEVELS, type RemoteSession } from "../lib/session";
import { store, useSession, useSessionTitle, useStore, type Session } from "../lib/store";
import {
  IconAppWindow, IconArrowLeft, IconChevron, IconChevronRight, IconPlug, IconClipboard, IconClose, IconController, IconToolbar, IconEye, IconEyeActive,
  IconFileTransfer, IconNetworkTree, IconPlus, IconTrash, IconCheck,
  IconFit, IconGamepad, IconKeyboard, IconCamera, IconMic, IconMicOff, IconMonitor,
  IconMonitorPlus, IconMouse, IconPointer, IconPopIn, IconPopOut,
  IconShield, IconShieldOff, IconSliders, IconVirtualScreen,
  IconVolume, IconVolumeOff, IconWarn,
} from "./Icons";
import { AppShortcut, ApplicationPicker, ApplicationStatus, DetachedApplication } from "./ApplicationPanel";
import { Popover } from "./Popover";
import { QualityPanel } from "./QualityPanel";
import { CanvasHost, SessionStatusOverlay } from "./SessionShared";
import { FullscreenControls, SessionToolbar } from "./SessionToolbar";
import { SystemShortcuts } from "./SystemShortcuts";

type Combo = { label: MsgKey; keys: string[] };
const WINDOWS_COMBOS: Combo[] = [
  { label: "combo.ctrlAltDel", keys: ["ControlLeft", "AltLeft", "Delete"] },
  { label: "combo.winStart", keys: ["MetaLeft"] }, { label: "combo.altTab", keys: ["AltLeft", "Tab"] },
  { label: "combo.winD", keys: ["MetaLeft", "KeyD"] }, { label: "combo.winE", keys: ["MetaLeft", "KeyE"] },
  { label: "combo.winR", keys: ["MetaLeft", "KeyR"] }, { label: "combo.taskManager", keys: ["ControlLeft", "ShiftLeft", "Escape"] },
  { label: "combo.altF4", keys: ["AltLeft", "F4"] }, { label: "combo.printScreen", keys: ["PrintScreen"] },
];
const LINUX_COMBOS: Combo[] = [
  { label: "combo.super", keys: ["MetaLeft"] }, { label: "combo.altTab", keys: ["AltLeft", "Tab"] },
  { label: "combo.superD", keys: ["MetaLeft", "KeyD"] }, { label: "combo.terminal", keys: ["ControlLeft", "AltLeft", "KeyT"] },
  { label: "combo.altF2", keys: ["AltLeft", "F2"] }, { label: "combo.superL", keys: ["MetaLeft", "KeyL"] },
  { label: "combo.altF4", keys: ["AltLeft", "F4"] }, { label: "combo.printScreen", keys: ["PrintScreen"] },
];
const MAC_COMBOS: Combo[] = [
  { label: "combo.cmdTab", keys: ["MetaLeft", "Tab"] }, { label: "combo.spotlight", keys: ["MetaLeft", "Space"] },
  { label: "combo.missionControl", keys: ["ControlLeft", "ArrowUp"] }, { label: "combo.forceQuit", keys: ["MetaLeft", "AltLeft", "Escape"] },
  { label: "combo.cmdQ", keys: ["MetaLeft", "KeyQ"] }, { label: "combo.lockMac", keys: ["ControlLeft", "MetaLeft", "KeyQ"] },
  { label: "combo.screenshotMac", keys: ["MetaLeft", "ShiftLeft", "Digit5"] },
];
const combosFor = (platform: Platform | null, os: string) =>
  platform === "mac" ? MAC_COMBOS : platform === "linux" ? LINUX_COMBOS : platform === "windows" ? WINDOWS_COMBOS
    : (os === "" || /windows/i.test(os) ? WINDOWS_COMBOS : /^macos/i.test(os) ? MAC_COMBOS : LINUX_COMBOS);

type Menu = null | "advanced" | "network" | "peripherals" | "quality" | "scale" | "keys" | "display" | "clipboard" | "audio" | "privacy" | "notices" | "sessions";
const MOUSE_ICONS: Record<MouseMode, typeof IconMouse> = { auto: IconMouse, desktop: IconPointer, game: IconGamepad };
const formatFileSize = (size: number) => {
  if (size < 1024) return `${size} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = size / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit++; }
  return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[unit]}`;
};

function MenuToggle({ label, checked, disabled, onChange }: {
  label: ReactNode; checked: boolean; disabled?: boolean; onChange: (checked: boolean) => void;
}) {
  return (
    <label className={`dd-item toggle ${disabled ? "disabled" : ""}`}>
      <span>{label}</span>
      <input type="checkbox" className="switch" checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
    </label>
  );
}

export function SessionView({ s }: { s: RemoteSession }) {
  const swapId = useId();
  useT();
  useSession(s);
  const immersive = useStore((st) => st.immersive);
  const current = useStore(st=>st.view === s.id);
  useEffect(() => {
    if (!current || !s.fullscreenPending || s.state !== "live") return;
    s.fullscreenPending = false;
    if (!immersive) void toggleFullscreen().then(()=>s.focus());
  }, [current, immersive, s, s.state]);
  const multi = useStore((st) => st.sessions.length > 1);
  const title = useSessionTitle(s);
  const [menu, setMenu] = useState<Menu>(null);
  const [toast, setToast] = useState<string | null>(null);
  const wasAnnotating = useRef(false);
  useEffect(() => {
    // 被控端锁屏或无法显示标注：提示接下来的点击会恢复为操作。
    if (wasAnnotating.current && !s.annotationGeneration && s.state === "live" && !s.viewOnly && !s.privacyWanted) {
      setToast(t("annotation.unavailable"));
    }
    wasAnnotating.current = s.annotating && !s.localAnnotation;
  }, [s, s.annotating, s.annotationGeneration]);

  const [dropping, setDropping] = useState(false);
  const [filesOpen, setFilesOpen] = useState(false);
  const [pendingFiles, setPendingFiles] = useState<LocalFiles | null>(null);
  const selectedItems = useMemo(() => pendingFiles?.items() ?? [], [pendingFiles]);
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState(false);
  const stageFiles = (files: LocalFiles | null) => {
    setPendingFiles(files);
    setSendError(false);
  };
  const sendSelection = async () => {
    if (!pendingFiles || sending || s.sid === null || !s.clipboardSync || s.viewOnly) return;
    setSending(true);
    setSendError(false);
    try {
      await api.offerFiles(s.sid, pendingFiles);
      stageFiles(null);
      setToast(t("files.shared"));
    } catch {
      setSendError(true);
    } finally {
      setSending(false);
    }
  };
  const filePicker = useRef<HTMLInputElement>(null);
  const folderPicker = useRef<HTMLInputElement>(null);
  const stagePickedFiles = (files: FileList | null) => {
    if (!files?.length) return;
    stageFiles(LocalFiles.fromFileList(files));
  };
  const closeMenu = useCallback(() => { setMenu(null); s.focus(); }, [s]);
  const toggleMenu = (m: Menu) => setMenu((cur) => (cur === m ? null : m));
  const liveState = s.state === "live";

  useEffect(() => {
    if (!liveState) setDropping(false);
  }, [liveState]);
  useEffect(() => {
    if (!dropping) return;
    const clear = () => setDropping(false);
    window.addEventListener("blur", clear);
    window.addEventListener("dragend", clear);
    return () => {
      window.removeEventListener("blur", clear);
      window.removeEventListener("dragend", clear);
    };
  }, [dropping]);

  useEffect(() => {
    if (!toast) return;
    const id = window.setTimeout(() => setToast(null), 2400);
    return () => clearTimeout(id);
  }, [toast]);

  const warningKey = s.privacyWarning ? "privacy-" + s.privacyState : s.blockingNotice?.kind;
  const toastNoticeId = s.toastNotice?.id ?? null;

  const toolbarNoticeCount = s.toolbarNotices.length;
  useEffect(() => {
    if (toolbarNoticeCount === 0 && menu === "notices") setMenu(null);
  }, [toolbarNoticeCount, menu]);

  const pointerLocked = s.pointerLocked;
  const lockHinted = useRef(false);
  useEffect(() => {
    if (!pointerLocked || lockHinted.current) return;
    lockHinted.current = true;
    setToast(t("session.mouseLocked"));
  }, [pointerLocked]);

  const fullscreen = async () => { setMenu(null); await toggleFullscreen(); s.focus(); };

  const typeClipboard = async () => {
    try {
      const text = await api.localClipboardText();
      if (!text) return setToast(t("session.noClipboard"));
      s.sendText(text);
      setToast(t("session.typed", { n: text.length }));
    } catch (e) { setToast(errorText(e)); }
    s.focus();
  };

  const [compact, setCompact] = useState(() => localStorage.getItem("airhand.compact") === "1");
  const detached = !s.application && s.shown.length === 1 && s.isPopped(s.shown[0]);
  const live = s.state === "live";
  const detachedApp = s.application && s.isPopped(0);
  useEffect(() => {
    if (s.appPopupBlocked) setToast(t("apps.blocked"));
  }, [s.appPopupBlocked]);
  const showingAll = s.allDisplays && s.shown.length > 1;
  const audioPlaybackWarn = s.audioEnabled && (s.audioError !== null || s.noOpus);
  const audioWarn = audioPlaybackWarn || s.hostMuteFailed;
  const hostLabel = s.application ? `${s.appWindow?.title ?? t("connect.application")} · ${title}` : title;

  const openTool = (tool: "files" | "ports") => {
    closeMenu();
    void openSession(s.code, s.settings, { tool, hostKey: s.hostKey, resume: s.resumeToken, name: s.hostName, os: s.hostOs });
  };
  const filePanel = filesOpen && (
    <section className={`file-transfer-panel ${dropping ? "is-dropping" : ""}`} aria-label={t("files.title")}
      onDragOver={(e) => {
        if (!e.dataTransfer.types.includes("Files")) return;
        e.preventDefault(); e.stopPropagation();
        const accept = s.clipboardSync && !sending;
        e.dataTransfer.dropEffect = accept ? "copy" : "none";
        setDropping(accept);
      }}
      onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDropping(false); }}
      onDrop={(e) => {
        e.preventDefault(); e.stopPropagation(); setDropping(false);
        if (!s.clipboardSync || sending) return;
        const files = LocalFiles.fromDataTransfer(e.dataTransfer);
        if (files) stageFiles(files);
      }}>
      <header className="file-transfer-head">
        <div><strong>{t("files.title")}</strong><span>{t(s.clipboardSync ? "files.hint" : "files.disabled")}</span></div>
        <button type="button" className="icon-btn" aria-label={t("session.close")} onClick={() => setFilesOpen(false)}><IconClose size={16} /></button>
      </header>
      <input ref={filePicker} type="file" multiple hidden onChange={(e) => { stagePickedFiles(e.currentTarget.files); e.currentTarget.value = ""; }} />
      <input ref={folderPicker} type="file" multiple hidden onChange={(e) => { stagePickedFiles(e.currentTarget.files); e.currentTarget.value = ""; }} />
      <fieldset disabled={!s.clipboardSync} className="file-transfer-columns">
        <div className="file-transfer-card">
          <div className="file-transfer-card-title">{t("files.send")}</div>
          {pendingFiles ? <div className="file-transfer-selection">
            <div className="file-transfer-remote-list">
              {selectedItems.map(item => <div className="file-transfer-row" key={item.path[0]}>
                <FileTypeIcon name={item.path.at(-1) ?? ""} folder={item.kind === "dir"} /><span data-tooltip={item.path[0]}>{item.path[0]}</span>
                <small>{item.kind === "dir" ? t("files.folder") : formatFileSize(item.size)}</small>
                <button type="button" className="icon-btn" disabled={sending} aria-label={t("common.delete") + " " + item.path[0]}
                  onClick={() => stageFiles(pendingFiles.excluding([item.path[0]]))}><IconTrash size={15} /></button>
              </div>)}
            </div>
            {sendError && <div className="ports-error" role="alert">{t("files.failed")}</div>}
            <div className="file-transfer-actions">
              <button type="button" className="secondary-btn small" disabled={sending} onClick={() => stageFiles(null)}>{t("files.clear")}</button>
              <button type="button" className="primary-btn small" disabled={sending} onClick={() => void sendSelection()}>
                {sending ? t("files.sending") : t("files.sendNow") + " (" + selectedItems.length + ")"}
              </button>
            </div>
          </div> : <button type="button" className="file-transfer-choose" onClick={() => filePicker.current?.click()}>
            <IconFileTransfer size={26} /><span>{t("files.drop")}</span>
          </button>}
          {!pendingFiles && <button type="button" className="file-transfer-folder-btn" onClick={() => { folderPicker.current?.setAttribute("webkitdirectory", ""); folderPicker.current?.click(); }}>{t("files.chooseFolder")}</button>}
          <p className="file-transfer-note">{t("files.sendNote")}</p>
        </div>
        <div className="file-transfer-card">
          <div className="file-transfer-card-title">{t("files.receive")}{s.remoteFiles && <small> · {s.remoteFiles.items.length} {t("files.items")}</small>}</div>
          {s.download && <div className="transfer-progress" role="status">
            <progress max={s.download.total || 1} value={s.download.total ? s.download.done : undefined} />
            {formatFileSize(s.download.done)} / {formatFileSize(s.download.total)}
          </div>}
          {s.remoteFiles ? <>
            <div className="file-transfer-remote-list">{s.remoteFiles.items.map((item, index) => <div className="file-transfer-row" key={`${item.path.join("/")}-${index}`}>
              <FileTypeIcon name={item.path.at(-1) ?? ""} folder={item.kind === "dir"} /><span data-tooltip={item.path.join("/")}>{item.path.join("/")}</span>
              <small>{item.kind === "dir" ? t("files.folder") : formatFileSize(item.size)}</small>
            </div>)}</div>
            <div className="file-transfer-actions">
              <button type="button" className="primary-btn small" disabled={s.download !== null} onClick={() => void s.downloadRemoteFiles()}>
                {s.download ? t("session.downloading", { pct: s.download.total > 0 ? Math.floor(s.download.done * 100 / s.download.total) : 0 }) : t("session.download")}
              </button>
              <button type="button" className="secondary-btn small" disabled={s.download !== null} onClick={() => s.dismissRemoteFiles()}>{t("common.cancel")}</button>
            </div>
          </> : <div className="file-transfer-empty">{t("files.receiveEmpty")}</div>}
        </div>
      </fieldset>
    </section>
  );

  if (s.tool) {
    return <div className="session-tool">
      {!live ? <SessionStatusOverlay s={s} /> : s.tool === "ports"
        ? <PortMappingPanel key={s.sid} s={s} onClose={() => { s.dispose(); void api.frame?.destroy(); }} />
        : <FileWorkspace key={s.sid} s={s} title={title} />}
      {s.toastNotice && <div className="notice-toast">{noticeText(s.toastNotice.notice, s.hostPlatform)}<NoticeTimer key={s.toastNotice.id} expire={() => { if (s.toastNotice) s.dismissToast(s.toastNotice.id); }} /></div>}
      {toast && <div className="toast">{toast}</div>}
    </div>;
  }

  return (
    <div className={`session-view ${immersive ? "immersive" : ""}`}>
      <SessionToolbar fullscreen={immersive} compact={compact && live}>
        <div className="addr session-info">
          {immersive && multi ? (
            <div className="menu-anchor addr-switch">
              <button className={`addr-title switcher ${menu === "sessions" ? "on" : ""}`} data-tooltip={t("session.switchSession")} onClick={() => toggleMenu("sessions")}>
                <span className={`dot ${s.state}`} /><span className="host" data-tooltip={hostLabel}>{hostLabel}</span><IconChevron size={14} />
              </button>
              {menu === "sessions" && <SessionSwitcher current={s} onClose={closeMenu} />}
            </div>
          ) : null}
          {live ? <ConnectionInfo s={s} title={hostLabel} open={menu === "network"}
            toggle={() => toggleMenu("network")} close={closeMenu} />
            : <span className="muted">{sessionStateText(s)}</span>}
          {s.guestThrottled && live && (
            <span className="tag warn" data-tooltip={t("session.guestThrottledHint")}><span className="tag-text">{t("session.guestThrottled")}</span></span>
          )}
        </div>

        <div className="tb-right session-tools">
          {live && !s.application && (
            <button type="button" className={`tb-btn mode-toggle${s.viewOnly ? " on" : ""}`}
              aria-pressed={s.viewOnly} aria-busy={s.switchingMode} disabled={s.switchingMode}
              onClick={() => { closeMenu(); void switchDesktopMode(s).catch((e) => setToast(errorText(e))); }}
              aria-label={t(s.viewOnly ? "session.requestControl" : "session.switchView")}
              data-tooltip={t(s.viewOnly ? "session.requestControl" : "session.switchView")}>
              {s.viewOnly ? <IconEyeActive size={17} /> : <IconEye size={17} />}
              <span>{t("connect.viewOnly")}</span>
              {s.viewOnly && <span className="mode-action">{t("session.requestControl")}</span>}
            </button>
          )}
          {!s.application && <SystemShortcuts s={s} screen={s.screen} fullscreen={immersive} />}
          {live && s.appWindow && (
            <>
              <AppShortcut key={s.appWindow.title} s={s} title={s.appWindow.title} />
              <button className="tb-btn" data-tooltip={t("apps.switch")} aria-label={t("apps.switch")} onClick={() => s.listApplications()}>
                <IconArrowLeft size={16} /><span>{t("apps.switch")}</span>
              </button>
              {!detachedApp && (
                <button
                  className="tb-btn"
                  data-tooltip={t("session.popOut")}
                  aria-label={t("session.popOut")}
                  onClick={() => { if (!s.popOut(0)) setToast(t("apps.blocked")); }}
                >
                  <IconPopOut size={16} /><span>{t("session.popOut")}</span>
                </button>
              )}
            </>
          )}
          {s.toolbarNotices.length > 0 && (
            <div className="menu-anchor">
              <button type="button" className={`tb-btn notice-pill ${menu === "notices" ? "on" : ""}`} data-tooltip={t("notice.centerTitle")} onClick={() => toggleMenu("notices")}>
                <span key={s.toolbarNoticeSeq} className={`notice-pill-inner ${s.toolbarNoticeSeq > 0 ? "pulse" : ""}`}>
                  <IconWarn size={14} /><span>{t("notice.short")} {s.toolbarNotices.length}</span>
                </span>
              </button>
              {menu === "notices" && (
                <Dropdown onClose={closeMenu} className="notice-menu">
                  <div className="dd-title pop-title">{t("notice.centerTitle")}</div>
                  {s.toolbarNotices.map((n) => (
                    <div key={n.kind} className="notice-item">
                      <div className="notice-item-head"><IconWarn size={15} /><span>{noticeText(n, s.hostPlatform)}</span></div>
                      <div className="notice-item-actions">
                        <button type="button" className="notice-action" onClick={() => s.dismissToolbarNotice(n.kind)}>{t("notice.dismiss")}</button>
                        {isMutableNoticeKind(n.kind) && <button type="button" className="notice-action primary" onClick={() => isMutableNoticeKind(n.kind) && s.muteNotice(n.kind)}>{t("notice.muteForDevice")}</button>}
                      </div>
                    </div>
                  ))}
                  {s.mutedNoticeKinds.length > 0 && (
                    <><div className="dd-sep" /><button type="button" className="dd-item" onClick={() => s.clearMutedNotices()}>{t("notice.restoreMuted")}</button></>
                  )}
                </Dropdown>
              )}
            </div>
          )}

          {!s.application && s.displays.length > 1 && (
            <div className="menu-anchor">
              <button className="tb-btn" onClick={() => toggleMenu("display")} data-tooltip={t("session.switchDisplay")}>
                <IconMonitor size={16} />
                <span>{showingAll ? t("session.allDisplays") : t("session.display", { n: s.currentDisplay + 1 })}</span>
                <IconChevron size={14} />
              </button>
              {menu === "display" && (
                <Dropdown onClose={closeMenu} className="display-menu">
                  {s.displays.map((d) => {
                    const popped = s.isPopped(d.index);
                    const canPop = s.canPopOut(d.index);
                    return (
                      <div key={d.index} className="dd-row">
                        <button
                          className={`dd-item ${(showingAll ? s.shown.includes(d.index) : d.index === s.currentDisplay) ? "active" : ""}`}
                          onClick={() => {
                            if (popped) { setMenu(null); s.focusPopout(d.index); return; }
                            s.selectDisplay(d.index); closeMenu();
                          }}
                        >
                          <span>
                            {t("session.display", { n: d.index + 1 })}{d.primary ? t("session.primary") : ""}
                            {d.index === s.virtualDisplayIndex && <span className="vp-tag">{t("virtual.tag")}</span>}
                            {popped && <span className="muted small block">{t("session.inWindow")}</span>}
                          </span>
                          <span className="muted small">{d.width}×{d.height}</span>
                        </button>
                        {(popped || canPop) && (
                          <button
                            className="dd-icon" data-tooltip={popped ? t("session.popIn") : t("session.popOut")}
                            onClick={() => {
                              if (popped) { s.dockDisplay(d.index); closeMenu(); }
                              else { setMenu(null); if (!s.popOut(d.index)) setToast(t("session.popOutFailed")); }
                            }}
                          >{popped ? <IconPopIn size={16} /> : <IconPopOut size={16} />}</button>
                        )}
                      </div>
                    );
                  })}
                  {s.canShowAll && (
                    <>
                      <div className="dd-sep" />
                      <MenuToggle
                        checked={s.allDisplays}
                        onChange={(v) => { s.setAllDisplays(v); s.focus(); }}
                        label={<>{t("session.showAll")}<span className="muted small block">{t("session.showAllHint")}</span>{s.displays.length > s.maxStreams && <span className="muted small block">{t("session.showAllLimit", { n: s.maxStreams })}</span>}</>}
                      />
                      <div className="dd-foot muted small">{t("session.popOutHint")}</div>
                    </>
                  )}
                </Dropdown>
              )}
            </div>
          )}

          <div className="menu-anchor">
            <button data-tooltip={t("session.quality")} className={`tb-btn ${menu === "quality" ? "on" : ""}`} onClick={() => toggleMenu("quality")}><IconSliders size={16} /><span>{t("session.quality")}</span></button>
            {menu === "quality" && <QualityPanel s={s} onClose={closeMenu} />}
          </div>

          {!s.viewOnly && !s.application && (
            <div className="menu-anchor">
              <button className={`tb-btn ${menu === "clipboard" || s.clipboardSync ? "on" : ""}`} data-tooltip={t("session.clipboard")} onClick={() => toggleMenu("clipboard")}>
                <IconClipboard size={16} /><span>{t("session.clipboard")}</span>{s.clipboardSync && <span className="tb-dot" />}
              </button>
              {menu === "clipboard" && (
                <Dropdown onClose={closeMenu}>
                  <MenuToggle
                    checked={s.clipboardSync} onChange={(v) => s.setClipboardSync(v)}
                    label={<>{t("session.clipSync")}<span className="muted small block">{t(api.kind === "web" ? "session.clipSyncHintWeb" : "session.clipSyncHint")}</span><span className="muted small block">{t(api.kind === "web" ? "session.clipFilesHintWeb" : "session.clipFilesHint")}</span></>}
                  />
                  {s.clipboardSync && !s.viewOnly && <ClipboardSources target={s} />}
                  <button className="dd-item" onClick={() => { closeMenu(); void typeClipboard(); }}>
                    <span>{t("session.clipType")}<span className="muted small block">{t("session.clipTypeHint")}</span></span>
                  </button>
                </Dropdown>
              )}
            </div>
          )}

          {!s.application && (
            <div className="menu-anchor">
              <button className={`tb-btn ${menu === "audio" ? "on" : ""}`} data-tooltip={audioPlaybackWarn ? audioHint(s) : s.hostMuteFailed ? t("audio.hostMuteFailed") : s.audioEnabled ? t("session.sound") : t("session.soundMuted")} onClick={() => toggleMenu("audio")}>
                {s.audioEnabled ? <IconVolume size={16} /> : <IconVolumeOff size={16} />}<span>{t("session.sound")}</span>
                {audioWarn ? <span className="tb-dot warn" /> : s.audioEnabled && s.avSync && <span className="tb-dot" />}
              </button>
              {menu === "audio" && (
                <Dropdown onClose={closeMenu} className="audio-menu">
                  <MenuToggle checked={s.audioEnabled} onChange={(v) => s.setAudioEnabled(v)} label={<>{t("session.playSound")}<span className="muted small block">{audioHint(s)}</span></>} />
                  {!s.viewOnly && s.hostMute !== null && (
                    <MenuToggle
                      checked={s.hostMute}
                      onChange={(v) => s.setHostMute(v)}
                      label={
                        <>
                          {t("session.hostMute")}
                          <span className="muted small block" aria-live="polite">
                            {t(s.hostMuteFailed ? "audio.hostMuteFailed" : "audio.hostMuteHint")}
                          </span>
                        </>
                      }
                    />
                  )}
                  {!s.viewOnly && !s.application && s.hostMute !== null && (
                    <MenuToggle checked={s.autoHostMute} onChange={(v) => s.setAutoHostMute(v)}
                      label={<>{t("audio.autoHostMute")}<span className="muted small block">{t("audio.autoHostMuteHint")}</span></>} />
                  )}
                  <MenuToggle checked={s.avSync} disabled={!s.audioEnabled} onChange={(v) => s.setAvSync(v)} label={<>{t("session.avSync")}<span className="muted small block">{t("session.avSyncHint")}</span><span className="muted small block">{syncHint(s)}</span></>} />
                  {(s.isNoticeMuted("audioFailed") || s.isNoticeMuted("noOpus")) && (
                    <><div className="dd-sep" /><button type="button" className="dd-item" onClick={() => { s.unmuteNotice("audioFailed"); s.unmuteNotice("noOpus"); }}>{t("notice.restoreAudioNotice")}</button></>
                  )}
                </Dropdown>
              )}
            </div>
          )}

          <PeripheralMenu s={s} open={menu === "peripherals"} onToggle={() => toggleMenu("peripherals")} onClose={closeMenu} />

          {!s.viewOnly && !s.application && (s.virtualDisplayState !== null || s.privacyState !== null) && (
            <div className="menu-anchor">
              <button
                className={`tb-btn ${menu === "privacy" || virtualActive(s) || privacyActive(s) ? "on" : ""}`}
                data-tooltip={s.privacyState === "starting" || s.privacyState === "failed" || s.privacyState === "screenOnly" ? privacyHint(s) : privacyActive(s) ? t("session.privacyOn") : virtualActive(s) ? t("session.virtualOn") : t("session.virtualPrivacy")}
                onClick={() => toggleMenu("privacy")}
              >
                {privacyActive(s) ? <IconShield size={16} /> : virtualActive(s) ? <IconVirtualScreen size={16} /> : <IconShieldOff size={16} />}
                <span>{s.privacyState === "starting" ? t("privacy.pending") : s.privacyState === "screenOnly" ? t("privacy.partial") : s.privacyState === "failed" ? t("privacy.error") : privacyActive(s) ? t("session.privacyShortOn") : t("session.virtualPrivacyShort")}</span>
                {s.privacyState === "failed" || s.privacyState === "screenOnly" || s.virtualDisplayState === "failed" ? <span className="tb-dot warn" /> : (privacyActive(s) || virtualActive(s)) && <span className="tb-dot" />}
              </button>
              {menu === "privacy" && <VirtualPrivacyMenu s={s} onClose={closeMenu} />}
            </div>
          )}

          {live && <div className="menu-anchor">
            <button type="button" className={`tb-btn ${["advanced","scale","keys"].includes(menu ?? "") || s.annotating ? "on" : ""}`}
              aria-expanded={menu === "advanced"} onClick={() => toggleMenu("advanced")}>
              <IconToolbar size={16} edge="top" /><span>{t("session.advanced")}</span><IconChevron size={12}/>
            </button>
            {menu === "advanced" && <Dropdown className="advanced-tools" onClose={closeMenu}>
              {live && !s.application && api.kind === "desktop" && (
                <button type="button" className="tb-btn" disabled={s.viewOnly} data-tooltip={t("devices.ports")}
                  aria-label={t("devices.ports")}
                  onClick={() => { closeMenu(); openTool("ports"); }}>
                  <IconNetworkTree size={16} /><span>{t("devices.ports")}</span>
                </button>
              )}
              {!immersive && <button type="button" className={`tb-btn ${compact ? "on" : ""}`} aria-pressed={compact}
                onClick={() => {
                  setCompact(!compact);
                  localStorage.setItem("airhand.compact", compact ? "0" : "1");
                  closeMenu();
                }}>
                <IconToolbar edge="top" size={16}/><span>{t("toolbar.compactShort")}</span>
                {compact && <IconCheck size={14}/>}
              </button>}
              <AnnotationToggle s={s} screen={s.screen} onSelect={closeMenu} />
              {live && !s.application && (
                <button type="button" className={`tb-btn${filesOpen ? " on" : ""}`} data-tooltip={t("devices.files")}
                  aria-label={t("devices.files")} aria-expanded={filesOpen}
                  disabled={(!api.remoteWindow && !s.clipboardSync) || s.viewOnly}
                  onClick={() => { closeMenu(); if (api.remoteWindow) openTool("files"); else { setFilesOpen((open) => !open); closeMenu(); } }}>
                  <IconFileTransfer size={16} /><span>{t("devices.files")}</span>
                </button>
              )}
              {live && !s.application && !s.viewOnly && s.hostPlatform === "windows" && (
                <button
                  className="tb-btn"
                  data-tooltip={t("apps.alongside")}
                  aria-label={t("apps.alongside")}
                  onClick={() => { closeMenu(); void openSession(s.code, s.settings, { application: true }); }}
                >
                  <IconAppWindow size={16} /><span>{t("connect.application")}</span>
                </button>
              )}
              {(!s.application || (s.appWindow && !detachedApp)) && <button className="tb-btn" onClick={() => setMenu("scale")}>
                <IconFit size={16}/><span>{t("session.advancedScale")}</span><IconChevronRight size={14}/>
              </button>}
              {!s.viewOnly && !s.application && <button className="tb-btn" onClick={() => setMenu("keys")}>
                <IconKeyboard size={16}/><span>{t("session.shortcutsShort")}</span><IconChevronRight size={14}/>
              </button>}
            </Dropdown>}
            {menu === "scale" && <ScaleMenu s={s} onClose={closeMenu} />}
              {!s.viewOnly && !s.application && menu === "keys" && (
                <Dropdown onClose={closeMenu}>
                  {s.hostActions.length > 0
                    ? s.hostActions.map((a) => <button key={a} className="dd-item" onClick={() => { s.sendSystem(a); closeMenu(); s.focus(); }}>{t(`action.${a}` as const)}</button>)
                    : combosFor(s.hostPlatform, s.hostOs).map((c) => <button key={c.label} className="dd-item" onClick={() => { s.sendCombo(c.keys); closeMenu(); s.focus(); }}>{t(c.label)}</button>)}
                  {s.canSwapCtrlCommand && (
                    <>
                      <div className="dd-sep" />
                      <label className="dd-item toggle" htmlFor={swapId}>
                        <span>{t("session.swapCtrlCommand")}</span>
                        <input id={swapId} aria-describedby={s.hostPlatform === "windows" ? `${swapId}-hint` : undefined}
                          type="checkbox" className="switch" checked={s.swapCtrlCommand}
                          onChange={(e) => { s.setSwapCtrlCommand(e.target.checked); closeMenu(); s.focus(); }} />
                      </label>
                      {s.hostPlatform === "windows" && <div id={`${swapId}-hint`} className="dd-foot muted small">{t("session.swapCtrlCommandWindowsHint")}</div>}
                    </>
                  )}
                </Dropdown>
              )}
          </div>}

          <FullscreenControls fullscreen={immersive} target={s} onToggle={fullscreen} />
        </div>
      </SessionToolbar>

      <div
        className={`stage ${dropping ? "dropping" : ""}`}
        onDragOver={(e) => {
          if (s.application || api.kind !== "web" || !live || !e.dataTransfer.types.includes("Files")) return;
          if (!s.clipboardSync) { e.dataTransfer.dropEffect = "none"; return; }
          e.preventDefault(); e.dataTransfer.dropEffect = "copy";
          if (!dropping) setDropping(true);
        }}
        onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDropping(false); }}
        onDrop={(e) => {
          if (s.application || api.kind !== "web" || !live) return;
          e.preventDefault(); setDropping(false);
          if (!s.clipboardSync) return;
          const files = LocalFiles.fromDataTransfer(e.dataTransfer);
          if (files && s.offerFiles(files)) setToast(t("session.filesOffered"));
        }}
      >
        {filesOpen && live && !s.application && filePanel}
        {detached && <div className="detached-dock">
          <button onClick={() => s.focusPopout(s.shown[0])}>{t("session.inWindow")}</button>
          <button onClick={() => s.dockDisplay(s.shown[0])}><IconPopIn size={16}/>{t("session.popIn")}</button>
        </div>}
        {s.switchingMode && (
          <div className="mode-progress" role="status">
            <span className="spinner" />{t(s.viewOnly ? "session.requestingControl" : "session.enteringView")}
          </div>
        )}
        {!s.application ? <CanvasHost s={s} interactive={live && !s.switchingMode} /> : live && (
          !s.appWindow ? <ApplicationPicker s={s} /> : detachedApp ? <DetachedApplication s={s} /> : (
            <>
              <CanvasHost s={s} interactive={s.appInteractive} />
              <ApplicationStatus s={s} />
            </>
          )
        )}
        {dropping && <div className="drop-hint">{t("session.dropFiles")}</div>}
        {!live && <SessionStatusOverlay s={s} />}

        {(() => {
          const privacyNotice = s.privacyWarning ? (s.privacyState === "off" ? t("privacy.notStarted") : privacyHint(s)) : null;
          if (privacyNotice) {
            return (
              <div className="notice">
                <IconWarn size={16} /><span className="notice-body" role="alert">{privacyNotice}</span>
                <NoticeTimer key={warningKey} expire={() => s.dismissPrivacyWarning()} /><button type="button" className="notice-close" aria-label={t("notice.dismiss")} onClick={() => { s.dismissPrivacyWarning(); s.focus(); }}><IconClose size={14} /></button>
              </div>
            );
          }
          if (s.blockingNotice) {
            return (
              <div className="notice">
                <IconWarn size={16} /><span className="notice-body">{noticeText(s.blockingNotice, s.hostPlatform)}</span>
                <NoticeTimer key={warningKey} expire={() => s.dismissBlockingNotice()} /><button type="button" className="notice-close" aria-label={t("notice.dismiss")} onClick={() => s.dismissBlockingNotice()}><IconClose size={14} /></button>
              </div>
            );
          }
          return null;
        })()}
        {live && s.annotating && <AnnotationPanel s={s} screen={s.screen} />}
        {live && !s.annotating && s.gamePaused && <div className="lock-hint">{t("session.clickToLock")}</div>}
        {s.remoteFiles && (
          <div className="files-bar">
            <span className="files-bar-text">
              {s.download
                ? t("session.downloading", { pct: s.download.total > 0 ? Math.floor((s.download.done * 100) / s.download.total) : 0 })
                : t("session.remoteFiles", { n: s.remoteFiles.items.length, names: s.remoteFiles.items.slice(0, 3).map((i) => i.path[0]).join("、").concat(s.remoteFiles.items.length > 3 ? "…" : "") })}
            </span>
            <button className="primary-btn small" disabled={s.download !== null} onClick={() => void s.downloadRemoteFiles()}>{t("session.download")}</button>
            <button className="ghost-btn small" disabled={s.download !== null} onClick={() => s.dismissRemoteFiles()}>✕</button>
          </div>
        )}
        {s.toastNotice && (
          <div className="notice-toast">
            <div className="notice-toast-main">
              <IconWarn size={16} /><span className="notice-toast-text">{noticeText(s.toastNotice.notice, s.hostPlatform)}</span>
              <NoticeTimer key={toastNoticeId} expire={() => { if (toastNoticeId !== null) s.dismissToast(toastNoticeId); }} /><button type="button" className="notice-close" aria-label={t("notice.dismiss")} onClick={() => s.dismissToast(s.toastNotice!.id)}><IconClose size={14} /></button>
            </div>
            {(s.toastNotice.action === "muteAudio" || s.toastNotice.mutable) && (
              <div className="notice-toast-actions">
                {s.toastNotice.action === "muteAudio" && <button type="button" className="notice-action primary" onClick={() => s.setAudioEnabled(false)}>{t("notice.muteAudio")}</button>}
                {s.toastNotice.mutable && <button type="button" className="notice-action" onClick={() => s.muteNotice(s.toastNotice!.mutable!)}>{t("notice.muteShort")}</button>}
              </div>
            )}
          </div>
        )}
        {toast && <div className="toast">{toast}</div>}
      </div>
    </div>
  );
}

function PortMappingPanel({ s, onClose }: { s: RemoteSession; onClose: () => void }) {
  const t = useT();
  const [rules, setRules] = useState<PortMappingRule[]>([]);
  const [stopped, setStopped] = useState(new Set<string>());
  const [adding, setAdding] = useState(false);
  const [deleteRule,setDeleteRule]=useState<PortMappingRule|null>(null);
  const [confirmClose, setConfirmClose] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState({ name: "", localPort: "", targetAddress: "", targetPort: "", protocol: "tcp" as "tcp" | "udp" });
  useEffect(() => api.frame?.onCloseRequested(() => {
    if (busy) return false;
    if (!rules.length) {
      s.dispose();
      return true;
    }
    setDeleteRule(null);setConfirmClose(true);
    return false;
  }), [busy, rules.length, s]);

  useEffect(() => {
    const escape = (e: KeyboardEvent) => {
      if (busy || e.key !== "Escape" || e.isComposing) return;
      if (confirmClose) setConfirmClose(false);
      else if (adding) setAdding(false);
      setError(null);
    };
    window.addEventListener("keydown", escape);
    return () => window.removeEventListener("keydown", escape);
  }, [adding, busy, confirmClose]);

  const requestAdd = () => { setAdding(true); setError(null); };

  const saveRule = async (event: FormEvent) => {
    event.preventDefault();
    if (s.sid === null) return;
    const localPort = Number(draft.localPort);
    const targetPort = Number(draft.targetPort);
    if (!draft.name.trim() || !draft.targetAddress.trim() || !Number.isInteger(localPort) || localPort < 1 || localPort > 65535
      || !Number.isInteger(targetPort) || targetPort < 1 || targetPort > 65535) {
      setError(t("ports.invalid"));
      return;
    }
    if (rules.some(r => r.localPort === localPort && r.protocol === draft.protocol)) {
      setError(t("ports.duplicate"));
      return;
    }
    const host = draft.targetAddress.trim().replace(/^\[(.+)\]$/, "$1");
    try {
      if (/[\s/\\?#@%[\]]/.test(host) || new TextEncoder().encode(host).length > 255) throw new Error();
      if (host.includes(":")) new URL("http://[" + host + "]/");
    } catch {
      setError(t("ports.addressError"));
      return;
    }
    const rule: PortMappingRule = {
      id: crypto.randomUUID(), name: draft.name.trim(), localPort,
      targetAddress: host, targetPort, protocol: draft.protocol,
    };
    setBusy(true); setError(null);
    try {
      await api.command({ cmd: "portMappingAdd", sid: s.sid, rule });
      setRules((current) => [...current, rule]);
      setDraft({ name: "", localPort: "", targetAddress: "", targetPort: "", protocol: "tcp" });
      setAdding(false);
    } catch (e) {
      setError(typeof e === "string" ? e : t("ports.bindFailed"));
    } finally { setBusy(false); }
  };

  const changeRule = async (rule: PortMappingRule, action: "start" | "stop" | "delete") => {
    if (s.sid === null) return;
    setBusy(true); setError(null);
    try {
      if (action === "start") await api.command({ cmd: "portMappingAdd", sid: s.sid, rule });
      else if (!stopped.has(rule.id)) await api.command({ cmd: "portMappingRemove", sid: s.sid, id: rule.id });
      setStopped(previous => {
        const next = new Set(previous);
        if (action === "stop") next.add(rule.id);
        else next.delete(rule.id);
        return next;
      });
      if (action === "delete") setRules(current => current.filter(item => item.id !== rule.id));
    } catch { setError(t(action === "start" ? "ports.bindFailed" : "ports.operationFailed")); }
    finally { setBusy(false); }
  };

  const closeMapping = async () => {
    if (s.sid === null) return;
    setBusy(true); setError(null);
    try {
      await api.command({ cmd: "portMappingClear", sid: s.sid });
      setRules([]); setConfirmClose(false); onClose();
    } catch { setError(t("ports.operationFailed")); }
    finally { setBusy(false); }
  };

  if (s.sid === null) return null;
  return (
    <div className="ports-backdrop" role="presentation">
      <section inert={adding || confirmClose} className="ports-window" role="dialog" aria-modal="true" aria-labelledby="ports-title">
        <header className="ports-window-head"><div><h2 id="ports-title">{t("devices.ports")}</h2><strong>{s.hostName || s.code}</strong><span className="ports-connected"><i />{t("ports.connected")}</span></div>
        </header>
        <section className="ports-table-card">
          <header className="ports-table-head">
            <strong>{t("ports.list")} · {rules.length}</strong>
            <button type="button" className="primary-btn small" disabled={busy} onClick={requestAdd}><IconPlus size={15} />{t("ports.addTitle")}</button>
          </header>
          <div className="ports-table-wrap">
            {rules.length > 0 && <div className="ports-table-row ports-table-labels">
              <span>{t("ports.name")}</span><span>{t("ports.endpoint")}</span><span>{t("ports.destination")}</span>
              <span>{t("ports.status")}</span><span>{t("ports.actions")}</span>
            </div>}
            {rules.length ? rules.map(rule => {
              const off = stopped.has(rule.id);
              const target = (rule.targetAddress.includes(":") ? "[" + rule.targetAddress + "]" : rule.targetAddress) + ":" + rule.targetPort;
              return <div className="ports-table-row" key={rule.id}>
                <span className="ports-name"><b data-tooltip={rule.name}>{rule.name}</b><small>{rule.protocol.toUpperCase()}</small></span>
                <span className="mono">127.0.0.1:{rule.localPort}</span>
                <span className="mono" data-tooltip={target}>{target}</span>
                <span className={"ports-status" + (off ? " off" : "")}><i />{t(off ? "ports.off" : "ports.active")}</span>
                <span className="rule-controls">
                  <button className="secondary-btn small" type="button" disabled={busy} onClick={() => void changeRule(rule, off ? "start" : "stop")}>{t(off ? "ports.resume" : "ports.pause")}</button>
                  <button className="ports-delete" type="button" disabled={busy} data-tooltip={t("common.delete")} aria-label={t("common.delete") + " " + rule.name} onClick={() => setDeleteRule(rule)}><IconTrash size={16} /></button>
                </span>
              </div>;
            }) : <div className="ports-empty"><IconNetworkTree size={42} /><span>{t("ports.empty")}</span></div>}
          </div>
          <footer className="ports-table-foot">{t("ports.localOnly")}</footer>
        </section>
        {error && <div className="ports-error" role="alert">{error}</div>}
      </section>

      {adding && <div className="ports-dialog-backdrop" role="presentation">
        <form inert={confirmClose} className="ports-form-dialog" role="dialog" aria-modal="true" aria-labelledby="ports-add-title" onSubmit={(event) => void saveRule(event)}>
          <header><h2 id="ports-add-title">{t("ports.addTitle")}</h2><button type="button" className="icon-btn" aria-label={t("session.close")} disabled={busy} onClick={() => { setAdding(false); setError(null); }}><IconClose size={16} /></button></header>
          <p className="rule-hint">{t("ports.addressHint")}</p>
          <div className="ports-form-fields">
            <label><span>{t("ports.name")}</span><input required autoFocus maxLength={80} value={draft.name} placeholder={t("ports.namePlaceholder")} onChange={(e) => setDraft({ ...draft, name: e.target.value })} /></label>
            <label><span>{t("ports.localPort")}</span><input required type="number" min="1" max="65535" value={draft.localPort} placeholder={t("ports.portPlaceholder")} onChange={(e) => setDraft({ ...draft, localPort: e.target.value })} /></label>
            <label><span>{t("ports.protocol")}</span><select value={draft.protocol} onChange={(e) => setDraft({ ...draft, protocol: e.target.value as "tcp" | "udp" })}><option value="tcp">TCP</option><option value="udp">UDP</option></select></label>
            <label><span>{t("ports.target")}</span><input required maxLength={255} value={draft.targetAddress} placeholder={t("ports.addressPlaceholder")} onChange={(e) => setDraft({ ...draft, targetAddress: e.target.value })} /></label>
            <label><span>{t("ports.targetPort")}</span><input required type="number" min="1" max="65535" value={draft.targetPort} placeholder={t("ports.portPlaceholder")} onChange={(e) => setDraft({ ...draft, targetPort: e.target.value })} /></label>
          </div>
          {error && <div className="ports-error" role="alert">{error}</div>}
          <footer><button type="submit" className="primary-btn" disabled={busy}>{busy ? <span className="spinner tiny" /> : <IconCheck size={15} />}{t("ports.saveEnable")}</button><button type="button" className="secondary-btn" disabled={busy} onClick={() => { setAdding(false); setError(null); }}>{t("common.cancel")}</button></footer>
        </form>
      </div>}

      {deleteRule && <ActionConfirm title={t("transfer.removeRule")} detail={deleteRule.name+" · "+deleteRule.protocol.toUpperCase()+" 127.0.0.1:"+deleteRule.localPort} onCancel={()=>setDeleteRule(null)} onConfirm={()=>{void changeRule(deleteRule,"delete");setDeleteRule(null)}}/>}
      {confirmClose && <div className="ports-dialog-backdrop" role="presentation">
        <section className="ports-confirm-dialog" role="alertdialog" aria-modal="true" aria-labelledby="ports-close-title">
          <h2 id="ports-close-title">{t("ports.closeTitle")}</h2><p>{t("ports.closeBody")}</p>
          {error && <div className="ports-error" role="alert">{error}</div>}
          <footer><button type="button" className="primary-btn" disabled={busy} onClick={() => void closeMapping()}>{t("common.confirm")}</button><button type="button" className="secondary-btn" disabled={busy} onClick={() => { setConfirmClose(false); setError(null); }}>{t("common.cancel")}</button></footer>
        </section>
      </div>}
    </div>
  );
}

function ClipboardSources({target}:{target:RemoteSession}) {
  const sessions = useStore(st=>st.sessions);
  const [result,setResult] = useState("");
  return <>
    {sessions.map(source=>{
      if (source.kind!=="desktop" || source === target || !source.clipboardSync || !source.copiedFiles ||
          !source.sid || !target.sid || source.copiedFiles.expires <= Date.now()) return null;
      const from = source.sid, to = target.sid, copy = source.copiedFiles;
      return <button key={source.id} className="dd-item" onClick={()=>{
        if (Date.now()>=copy.expires) return setResult("文件已失效，请重新复制");
        void api.forwardClipboard(from,to,copy.clip).then(()=>setResult("已发送到当前设备剪贴板，请在目标目录粘贴"),
          ()=>setResult("文件已失效或剪贴板同步已关闭"));
      }}>从 {source.hostName} 复制 · {copy.name}</button>
    })}
    {result && <div className="dd-foot" role="status">{result}</div>}
  </>;
}

function PeripheralMenu({ s, open, onToggle, onClose }: {
  s: RemoteSession; open: boolean; onToggle: () => void; onClose: () => void;
}) {
  useSyncExternalStore(gamepads.subscribe, gamepads.getVersion);
  const pads = gamepads.pads;
  const canSendCamera = !s.viewOnly && s.cameraState !== null && s.cameraState !== "unsupported";
  const canOutputScreen = api.kind === "desktop" && OS !== "mac" && !s.application;
  const videoOn = s.cameraEnabled || s.screenEnabled;
  const videoProblem = s.cameraError || [s.cameraState, s.screenState].some(
    (state) => state && !["available", "ready", "streaming"].includes(state));
  const videoLabel = t(s.cameraEnabled ? "camera.sharing" : s.screenEnabled ? "camera.outputOn" : "camera.title");
  const control = !s.viewOnly && !s.application;
  const mouse = control && s.hostPlatform !== "android" && s.hostPlatform !== "ios";
  const mic = control && s.micState !== null && s.micState !== "unsupported";
  const video = s.state === "live" && (canSendCamera || canOutputScreen);
  const padState = s.gamepadState;
  const pad = control && padState !== null && (padState !== "unsupported" || pads.length > 0);
  const padOn = pad && pads.length > 0 && s.gamepadSendable;
  const padWarn = pad && pads.length > 0 && s.gamepadEnabled && s.gamepadState !== "ready";
  const warning = (mic && micProblem(s)) || (video && videoProblem) || padWarn;
  const active = (mouse && s.mouseMode === "game") || (mic && s.micLive) || (video && videoOn) || padOn;
  const label = [t("session.peripherals"), mic && s.micLive && t("session.micOn"),
    video && videoOn && videoLabel, padOn && t("session.gamepadOn")].filter(Boolean).join(" · ");
  const available = mouse || mic || video || pad;
  useEffect(() => {
    if (!available && open) onClose();
  }, [available, open, onClose]);
  if (!available) return null;
  return (
    <div className="menu-anchor peripheral-anchor">
      <button type="button" className={`tb-btn peripheral-trigger ${open || active ? "on" : ""}`}
        data-tooltip={label} aria-label={label} aria-expanded={open} onClick={onToggle}>
        {mic && s.micLive && <IconMic size={16} />}
        {video && videoOn && <IconCamera size={16} />}
        {!(mic && s.micLive) && !(video && videoOn) && <IconPlug size={16} />}
        <span>{t("session.peripherals")}</span><IconChevron size={12} />
        {warning ? <span className="tb-dot warn" /> : active && <span className="tb-dot" />}
      </button>
      {open && (
        <Dropdown onClose={onClose} className="peripheral-menu">
          {mouse && (
            <PeripheralItem icon={<IconMouse size={17} />} label={t("mouse.title")} detail={t(`mouse.${s.mouseMode}`)} active={s.mouseMode === "game"}>
              <MouseOptions s={s} onClose={onClose} />
            </PeripheralItem>
          )}
          {mic && (
            <PeripheralItem icon={s.micEnabled ? <IconMic size={17} /> : <IconMicOff size={17} />}
              label={t("session.micShort")} active={s.micLive} warning={micProblem(s)}>
              {micProblem(s) && <button className="dd-item" onClick={()=>s.setMicEnabled(true)}>重新连接麦克风</button>}
              <MenuToggle checked={s.micEnabled} onChange={(v) => s.setMicEnabled(v)} label={<>{t("mic.send")}<span className="muted small block">{micHint(s)}</span></>} />
            </PeripheralItem>
          )}
          {video && (
            <PeripheralItem icon={<IconCamera size={17} />} label={t("camera.title")} active={videoOn}
              detail={videoOn ? videoLabel : undefined} warning={Boolean(videoProblem)}>
              {canSendCamera && s.cameraError && <button className="dd-item" onClick={()=>{s.setCameraEnabled(false); s.setCameraEnabled(true)}}>重新连接摄像头</button>}
              {canSendCamera && <CameraSwitch s={s} output={false} />}
              {canOutputScreen && <CameraSwitch s={s} output />}
            </PeripheralItem>
          )}
          {pad && (
            <PeripheralItem icon={<IconController size={17} />} label={t("session.gamepad")} active={padOn} warning={padWarn}>
              {padWarn && <button className="dd-item" onClick={()=>{s.setGamepadEnabled(false); s.setGamepadEnabled(true)}}>重新连接手柄</button>}
              <MenuToggle checked={s.gamepadEnabled} onChange={(v) => s.setGamepadEnabled(v)} label={<>{t("gamepad.send")}<span className="muted small block">{gamepadHint(padState, s.hostPlatform, s.gamepadDetail)}</span></>} />
              <div className="dd-sep" />
              {pads.length === 0 ? (
                <div className="dd-foot muted small">{t("gamepad.none")}</div>
              ) : (
                <>
                  <div className="dd-foot muted small">{t("gamepad.pads")}</div>
                  {pads.map((p) => <div key={p.pad} className="dd-foot small">{t("gamepad.pad", { n: p.pad + 1, name: p.name })}{!p.rumble && <span className="muted"> {t("gamepad.noRumble")}</span>}</div>)}
                </>
              )}
              <div className="dd-sep" />
              <div className="dd-foot muted small">{t("gamepad.note")}</div>
            </PeripheralItem>
          )}
        </Dropdown>
      )}
    </div>
  );
}

function PeripheralItem({ icon, label, detail, active, warning, children }: {
  icon: ReactNode; label: string; detail?: string; active: boolean; warning?: boolean; children: ReactNode;
}) {
  const group = useId();
  return (
    <details className="peripheral-item" name="session-peripherals">
      <summary className="dd-item" aria-controls={group}>
        {icon}<span>{label}</span>
        <span className={warning ? "issue" : active ? "enabled" : ""}>
          {warning ? t("session.deviceIssue") : detail ?? t(active ? "session.deviceOn" : "session.deviceOff")}
        </span>
        <IconChevronRight size={14} />
      </summary>
      <div className="peripheral-options" id={group}>{children}</div>
    </details>
  );
}

function MouseOptions({ s, onClose }: { s: RemoteSession; onClose: () => void }) {
  const localCursor = useStore((st) => st.localCursor);
  const softwareCursor = useStore((st) => st.softwareCursor);
  const systemCursor = useStore((st) => st.systemCursor);
  const game = s.mouseMode === "game";
  return (
    <>
      {MOUSE_MODES.map((m) => {
        const Icon = MOUSE_ICONS[m];
        return (
          <button key={m} className={`dd-item mode ${s.mouseMode === m ? "active" : ""}`} onClick={() => { s.setMouseMode(m); onClose(); }}>
            <Icon size={18} />
            <span>{t(`mouse.${m}`)}<span className="muted small block">{t(`mouse.${m}.hint`)}</span></span>
          </button>
        );
      })}
      <div className="dd-sep" />
      <MenuToggle checked={systemCursor} disabled={game} onChange={(v) => store.setSystemCursor(v)} label={<>{t("mouse.systemCursor")}<span className="muted small block">{t(game ? "mouse.systemCursor.game" : "mouse.systemCursor.hint")}</span></>} />
      <MenuToggle checked={softwareCursor && !systemCursor} disabled={game || systemCursor} onChange={(v) => store.setSoftwareCursor(v)} label={<>{t("mouse.softwareCursor")}<span className="muted small block">{t("mouse.softwareCursor.hint")}</span></>} />
      <MenuToggle checked={localCursor} disabled={game} onChange={(v) => store.setLocalCursor(v)} label={<>{t("mouse.localCursor")}<span className="muted small block">{t(game ? "mouse.localCursor.game" : "mouse.localCursor.hint")}</span></>} />
      <div className="dd-sep" />
      <div className="dd-foot muted small">{t("mouse.footer")}</div>
    </>
  );
}

function ScaleMenu({ s, onClose }: { s: RemoteSession; onClose: () => void }) {
  const scrollStyle = useStore((st) => st.scrollStyle);
  const zoomed = s.scaleMode === "native" && s.zoom !== 1;
  return (
    <Dropdown onClose={onClose} className="scale-menu">
      {SCALE_MODES.filter(m => (!s.application && s.shown.length <= 1) || (m !== "wide" && m !== "cover")).map((m) => (
        <button key={m} className={`dd-item ${s.scaleMode === m && s.zoom === 1 ? "active" : ""}`} aria-pressed={s.scaleMode === m && s.zoom === 1} onClick={() => { s.setScaleMode(m); onClose(); }}>
          {t(`scale.${m}`)}
        </button>
      ))}
      <div className="dd-sep" />
      <div className="scale-levels">{ZOOM_LEVELS.map((zoom) => (
        <button key={zoom} className={`dd-item ${s.scaleMode === "native" && s.zoom === zoom ? "active" : ""}`} aria-pressed={s.scaleMode === "native" && s.zoom === zoom} onClick={() => { s.setScaleMode("native", zoom); onClose(); }}>
          {t("scale.zoomPercent", { percent: zoom * 100 })}
        </button>
      ))}</div>
      <div className="dd-sep" />
      <div className="dd-title pop-title">{t("scale.scrollStyle")}</div>
      {SCROLL_STYLES.map((m) => (
        <button key={m} className={`dd-item ${scrollStyle === m ? "active" : ""}`} disabled={zoomed} data-tooltip={zoomed ? t("scale.zoomScrollbar") : undefined} onClick={() => { store.setScrollStyle(m); onClose(); }}>
          {t(`scroll.${m}`)}
        </button>
      ))}
    </Dropdown>
  );
}

function audioHint(s: RemoteSession): string {
  if (!s.audioEnabled) return t("audio.muted");
  if (s.noOpus) return t("notice.noOpus");
  if (s.audioError !== null) return t("notice.audioFailed", { detail: s.audioError });
  const st = s.audio.stats;
  return st ? t("audio.jitter", { ms: Math.round(st.targetMs) }) : t("audio.remote");
}

const micProblem = (s: RemoteSession) => s.micError !== null || (s.micEnabled && s.micState !== "ready");

function micHint(s: RemoteSession): string {
  if (s.micError !== null) return t(`mic.local.${s.micError}` as const);
  const device = "Airhand Plus Microphone";
  switch (s.micState) {
    case "noDriver": return t("mic.noDriver");
    case "preparing": return t("mic.preparing");
    case "busy": return t("mic.busy");
    case "failed": return t("mic.failed", { device, detail: s.micDetail ?? "—" });
    default: {
      const hint = t(s.micLive ? "mic.live" : "mic.ready", { device });
      return s.hostPlatform === "mac" ? `${hint} ${t("mic.macPermission")}` : hint;
    }
  }
}

const virtualActive = (s: RemoteSession) => s.virtualDisplayWanted || s.virtualDisplayState === "on" || s.virtualDisplayState === "starting";
const virtualUsable = (s: RemoteSession) => s.virtualDisplayState !== null && s.virtualDisplayState !== "unavailable";
const privacyActive = (s: RemoteSession) =>
  s.privacyState === "on" || s.privacyState === "screenOnly";
const privacyUsable = (s: RemoteSession) =>
  s.privacyState !== null && s.privacyState !== "unavailable" && s.privacyState !== "notAllowed";

function virtualHint(s: RemoteSession): string {
  switch (s.virtualDisplayState) {
    case "unavailable": return t("virtual.unavailable");
    case "starting": return t("virtual.starting");
    case "on":
      if (s.virtualDisplayDetail === "virtualScaleFailed") return t("virtual.scaleFailed");
      if (s.virtualDisplayDetail === "resolutionDeferredDuringIsolation") return t("virtual.deferred");
      return s.virtualDisplayWidth > 0 && s.virtualDisplayHeight > 0 ? t("virtual.on", { w: s.virtualDisplayWidth, h: s.virtualDisplayHeight }) : t("virtual.onAuto");
    case "failed": return t("virtual.failed", { detail: s.virtualDisplayDetail ?? "—" });
    default: return t("virtual.off");
  }
}

function privacyHint(s: RemoteSession): string {
  const mac = s.hostPlatform === "mac";
  switch (s.privacyState) {
    case "unavailable": return t(mac ? "privacy.unavailableMac" : "privacy.unavailable");
    case "notAllowed": return t("privacy.notAllowed");
    case "starting": return t(mac ? "privacy.startingMac" : "privacy.starting");
    case "on": return t("privacy.on");
    case "screenOnly": return t("privacy.screenOnly");
    case "failed": return t("privacy.failed", { detail: s.privacyDetail === "confirmation_timeout" ? t("privacy.timeout") : s.privacyDetail ?? "—" });
    default: return t(mac ? "privacy.offMac" : "privacy.off");
  }
}

const VIRTUAL_RES_PRESETS: ReadonlyArray<{ w: number; h: number }> = [
  { w: 0, h: 0 }, { w: 1280, h: 720 }, { w: 1600, h: 900 }, { w: 1920, h: 1080 },
  { w: 1920, h: 1200 }, { w: 2560, h: 1440 }, { w: 2560, h: 1600 }, { w: 3440, h: 1440 }, { w: 3840, h: 2160 },
];

type ScreenPlan = { width: number; height: number; position: number; scale: number };
const defaultScreen = (): ScreenPlan => ({width:1920,height:1080,position:0,scale:0});

function ScreenLayout({s, slots, onClose}: {s:RemoteSession; slots:number; onClose:()=>void}) {
  const key = "airhand.screens." + (s.hostKey || s.code);
  const [screens,setScreens] = useState<ScreenPlan[]>(()=>{
    try {
      const data = JSON.parse(localStorage.getItem(key) || "[]");
      if (Array.isArray(data) && data.length && data.length < MAX_VIRTUAL_SESSIONS_PER_HOST &&
          data.every(item=>VIRTUAL_RES_PRESETS.some(p=>p.w && p.w===item.width && p.h===item.height) &&
            VIRTUAL_SCALES.includes(item.scale) && [0,1,2,3,4].includes(item.position))) return data;
    } catch { /* unavailable storage */ }
    return [defaultScreen()];
  });
  const update = (index:number, patch:Partial<ScreenPlan>) =>
    setScreens(all=>all.map((screen,i)=>i===index?{...screen,...patch}:screen));
  const apply = async () => {
    try { localStorage.setItem(key, JSON.stringify(screens)); } catch { /* session only */ }
    onClose();
    for (const screen of screens) {
      if (s.isDisposed || s.state !== "live") break;
      await openVirtualScreen(s, {...screen, scale:s.supportsVirtualScale?screen.scale:0});
    }
  };
  return <details style={{padding:"8px 12px"}}>
    <summary style={{cursor:"pointer"}}>多屏布局 · 可新增 {slots} 块</summary>
    {screens.map((screen,i)=><div key={i} style={{display:"flex",alignItems:"center",gap:5,paddingBlock:6,flexWrap:"wrap"}}>
      <span>{i+1}</span>
      <select aria-label="分辨率" value={screen.width+"×"+screen.height} onChange={e=>{
        const [width,height] = e.target.value.split("×").map(Number);
        update(i,{width,height});
      }}>{VIRTUAL_RES_PRESETS.slice(1).map(p=><option key={p.w+"x"+p.h}>{p.w}×{p.h}</option>)}</select>
      <select aria-label="相对位置" value={screen.position} onChange={e=>update(i,{position:Number(e.target.value)})}>
        {["自动","← 左","→ 右","↑ 上","↓ 下"].map((label,j)=><option key={j} value={j}>{label}</option>)}
      </select>
      {s.supportsVirtualScale && <select aria-label="缩放" value={screen.scale} onChange={e=>update(i,{scale:Number(e.target.value)})}>
        {VIRTUAL_SCALES.map(n=><option key={n} value={n}>{n?n+"%":"继承"}</option>)}
      </select>}
      {screens.length>1 && <button className="vp-chip" onClick={()=>setScreens(screens.filter((_,j)=>i!==j))}>移除</button>}
    </div>)}
    <div className="vp-presets">
      <button className="vp-chip" disabled={screens.length>=slots} onClick={()=>setScreens([...screens,defaultScreen()])}>＋ 添加屏幕</button>
      <button className="vp-chip active" disabled={screens.length>slots} onClick={()=>void apply()}>保存并打开</button>
    </div>
  </details>;
}

function VirtualPrivacyMenu({ s, onClose }: { s: RemoteSession; onClose: () => void }) {
  const t = useT();
  const hostSessions = useStore((st) => st.sessions.filter((x) => x.kind === "desktop" && !x.application && x.code === s.code).length);
  const [wInput, setWInput] = useState(s.virtualWidth > 0 ? String(s.virtualWidth) : "");
  const [hInput, setHInput] = useState(s.virtualHeight > 0 ? String(s.virtualHeight) : "");

  useEffect(() => {
    setWInput(s.virtualWidth > 0 ? String(s.virtualWidth) : "");
    setHInput(s.virtualHeight > 0 ? String(s.virtualHeight) : "");
  }, [s.virtualWidth, s.virtualHeight]);

  const vOn = virtualActive(s), vOk = virtualUsable(s), pOn = privacyActive(s), pOk = privacyUsable(s);
  const atLimit = hostSessions >= MAX_VIRTUAL_SESSIONS_PER_HOST;

  const width = s.virtualWidth || s.virtualDisplayWidth;
  const height = s.virtualHeight || s.virtualDisplayHeight;
  const portrait = height > width;
  const canRotate = height >= 640 && height <= 7680 && width >= 480 && width <= 4320
    && width !== height && width % 2 === 0 && height % 2 === 0;
  const presets = portrait ? VIRTUAL_RES_PRESETS.map(({ w, h }) => ({ w: h, h: w })) : VIRTUAL_RES_PRESETS;

  const applyManual = (e?: React.FormEvent) => {
    e?.preventDefault();
    const w = Number(wInput), h = Number(hInput);
    if (!w || !h) return;
    s.setVirtualDisplay(true, w, h);
  };

  return (
    <Dropdown onClose={onClose} className="vp-menu">
      {s.virtualDisplayState !== null && (
        <>
          <div className="vp-section-title">{t("virtual.section")}</div>
          <MenuToggle checked={vOn} disabled={!vOk || (vOn && (pOn || s.privacyWanted))} onChange={(v) => s.setVirtualDisplay(v)} label={<>{t("virtual.toggle")}<span className="muted small block">{virtualHint(s)}{vOn && (pOn || s.privacyWanted) && <span className="block">{t("privacy.required")}</span>}</span></>} />
          {vOk && (
            <div className="vp-res-box">
              <div className="vp-res-head"><span className="muted small">{t("virtual.position")}</span></div>
              <div className="vp-presets">
                {[t("virtual.auto"), "←", "→", "↑", "↓"].map((label, i) => (
                  <button key={i} type="button" className={`vp-chip ${s.virtualPosition === i ? "active" : ""}`}
                    aria-pressed={s.virtualPosition === i} onClick={() => s.setVirtualPosition(i)}>{label}</button>
                ))}
              </div>
              {s.supportsVirtualScale && (
                <>
                  <div className="vp-res-head"><span className="muted small">{t("virtual.scale")}</span></div>
                  <div className="vp-presets">
                    {VIRTUAL_SCALES.map((scale) => (
                      <button key={scale} type="button" className={`vp-chip ${s.virtualScale === scale ? "active" : ""}`}
                        aria-pressed={s.virtualScale === scale} onClick={() => s.setVirtualScale(scale)}>
                        {scale ? `${scale}%` : t("virtual.inherit")}
                      </button>
                    ))}
                  </div>
                  <span className="muted small">{t("virtual.scaleHint")}</span>
                </>
              )}
              <div className="vp-res-head"><span className="muted small">{t("virtual.resolution")}</span><span className="muted small">{t("virtual.resHint")}</span></div>
              <div className="vp-presets">
                <button type="button" className="vp-chip" disabled={!canRotate}
                  onClick={() => s.setVirtualResolution(height, width)}>
                  {t("virtual.rotate")}
                </button>
                {presets.map((p) => (
                  <button
                    key={`${p.w}x${p.h}`} type="button" className={`vp-chip ${s.virtualWidth === p.w && s.virtualHeight === p.h ? "active" : ""}`}
                    onClick={() => {
                      setWInput(p.w > 0 ? String(p.w) : ""); setHInput(p.h > 0 ? String(p.h) : "");
                      if (vOn) s.setVirtualDisplay(true, p.w, p.h); else s.setVirtualResolution(p.w, p.h);
                    }}
                  >{p.w === 0 ? t("virtual.auto") : `${p.w}×${p.h}`}</button>
                ))}
              </div>
              <form className="vp-custom-res" onSubmit={applyManual}>
                <input type="number" required min={640} max={7680} step={2} placeholder={t("virtual.width")} value={wInput} onChange={(e) => setWInput(e.target.value)} onKeyDown={(e) => e.stopPropagation()} aria-label={t("virtual.width")} />
                <span className="muted">×</span>
                <input type="number" required min={480} max={4320} step={2} placeholder={t("virtual.height")} value={hInput} onChange={(e) => setHInput(e.target.value)} onKeyDown={(e) => e.stopPropagation()} aria-label={t("virtual.height")} />
                <button type="submit" className="vp-apply">{t("virtual.apply")}</button>
              </form>
            </div>
          )}
        </>
      )}

      {s.virtualDisplayState !== null && s.privacyState !== null && <div className="dd-sep" />}

      {s.privacyState !== null && (
        <>
          <MenuToggle
            checked={pOn} disabled={!pOk || s.privacyState === "starting"} onChange={(v) => s.setPrivacy(v)}
            label={<>{t("privacy.toggle")}<span className="muted small block">{privacyHint(s)}</span></>}
          />
          <MenuToggle checked={s.privacyOnConnect} disabled={!pOk && !s.privacyOnConnect}
            onChange={(v) => s.setPrivacyOnConnect(v)} label={<>{t("privacy.onConnect")}<span className="muted small block">{t("privacy.onConnectHint")}</span></>} />
          {pOk && <div className="dd-foot muted small">{t("privacy.note")}</div>}
        </>
      )}

      {s.virtualDisplayState !== null && (
        <>
          <div className="dd-sep" />
          <button type="button" className="vp-new-btn" disabled={!vOk || atLimit} onClick={() => { onClose(); void openVirtualScreen(s); }}>
            <IconMonitorPlus size={15} /><span>{t("virtual.newTabBtn")}</span>
          </button>
          {vOk && !atLimit && <ScreenLayout s={s} slots={MAX_VIRTUAL_SESSIONS_PER_HOST-hostSessions} onClose={onClose} />}
          <div className="dd-foot muted small">{atLimit ? t("virtual.limitReached", { n: MAX_VIRTUAL_SESSIONS_PER_HOST }) : t("virtual.newTabHint")}</div>
        </>
      )}
    </Dropdown>
  );
}

function syncHint(s: RemoteSession): string {
  if (!s.audioEnabled) return t("sync.needSound");
  const { skewMs, videoDelayMs, extraMs } = s.syncStats;
  if (skewMs === null) return t("sync.waiting");
  const skew = Math.round(skewMs);
  if (!s.avSync) return skew >= 0 ? t("sync.audioLate", { ms: skew }) : t("sync.videoLate", { ms: -skew });
  const before = skew >= 0 ? t("sync.wasAudioLate", { ms: skew }) : t("sync.wasVideoLate", { ms: -skew });
  return extraMs > 0 ? t("sync.audioDelayed", { ms: Math.round(extraMs), before }) : t("sync.videoDelayed", { ms: Math.round(videoDelayMs), before });
}

function SessionSwitcher({ current, onClose }: { current: RemoteSession; onClose: () => void }) {
  const sessions = useStore((st) => st.sessions);
  return (
    <Dropdown onClose={onClose} className="left session-menu">
      {sessions.map((x) => <SwitcherItem key={x.id} s={x} active={x === current} onPick={() => { onClose(); store.setView(x.id); }} />)}
    </Dropdown>
  );
}

function SwitcherItem({ s, active, onPick }: { s: Session; active: boolean; onPick: () => void }) {
  useSession(s);
  const t = useT();
  const title = useSessionTitle(s);
  return (
    <button className={`dd-item ${active ? "active" : ""}`} onClick={onPick}>
      <span className="dd-main">
        <span className={`dot ${s.state}`} />
        <span className="ellipsis">{title}</span>
        {s.kind === "desktop" && s.viewOnly && <span className="badge">{t("connect.viewOnly")}</span>}
        {s.kind === "desktop" && s.application && <span className="badge">{t("connect.application")}</span>}
      </span>
      <span className="muted small">{s.state === "live" ? fmtCode(s.code) : sessionStateText(s)}</span>
    </button>
  );
}

function NoticeTimer({ expire }: { expire: () => void }) {
  const [seconds, setSeconds] = useState(8);
  const callback = useRef(expire);
  callback.current = expire;
  useEffect(() => {
    let left = 8;
    const id = window.setInterval(() => {
      if (--left > 0) setSeconds(left);
      else {
        window.clearInterval(id);
        callback.current();
      }
    }, 1000);
    return () => window.clearInterval(id);
  }, []);
  return <small>{seconds}s</small>;
}

const Dropdown = ({ children, onClose, className = "" }: { children: ReactNode; onClose: () => void; className?: string }) =>
  <Popover className={`dropdown ${className}`} onClose={onClose}>{children}</Popover>;

function CameraSwitch({ s, output }: { s: RemoteSession; output: boolean }) {
  const id = useId();
  const state = output ? s.screenState : s.cameraState;
  const on = output ? s.screenEnabled : s.cameraEnabled;
  const hint = () => {
    if (!output && s.cameraError) return t(`camera.local.${s.cameraError}` as const);
    switch (state) {
      case "ready": return t(output ? "camera.screenReady" : "camera.ready");
      case "streaming": return t(output ? "camera.screenLive" : "camera.live");
      case "noDriver": return t(output ? "camera.driverHere" : "camera.driverThere");
      case "noPermission": return t(output ? "camera.permissionHere" : "camera.permissionThere");
      case "busy": return t("camera.busy");
      case "failed": return t("camera.failed");
      default: return t(on ? "camera.starting" : output ? "camera.screenHint" : "camera.hint");
    }
  };
  return (
    <label className="dd-item toggle" htmlFor={id}>
      <span>
        <span id={`${id}-label`}>{t(output ? "camera.screen" : "camera.send")}</span>
        <span id={`${id}-hint`} className="muted small block" aria-live="polite">{hint()}</span>
      </span>
      <input id={id} type="checkbox" className="switch" checked={on}
        aria-labelledby={`${id}-label`} aria-describedby={`${id}-hint`}
        onChange={(e) => output ? s.setScreenEnabled(e.target.checked) : s.setCameraEnabled(e.target.checked)} />
    </label>
  );
}
