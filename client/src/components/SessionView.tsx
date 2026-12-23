import { OS } from "../lib/platform";
import { AnnotationPanel, AnnotationToggle } from "./Annotation";
import {
  type ReactNode, useCallback, useEffect,
  useId,
  useRef, useState, useSyncExternalStore,
} from "react";
import { MAX_VIRTUAL_SESSIONS_PER_HOST, fmtCode, openSession, openVirtualScreen, switchDesktopMode, toggleFullscreen } from "../lib/actions";
import { api, MOUSE_MODES, type MouseMode, type Platform } from "../lib/api";
import { isMutableNoticeKind } from "../lib/device-prefs";
import { LocalFiles } from "../lib/files";
import { gamepads } from "../lib/gamepad";
import { type MsgKey, t, useT } from "../lib/i18n";
import { errorText, gamepadHint, noticeText, sessionStateText } from "../lib/messages";
import { CODEC_LABEL } from "../lib/presets";
import { SCROLL_STYLES } from "../lib/scroll-style";
import { VIRTUAL_SCALES } from "../lib/device-prefs";
import { SCALE_MODES, ZOOM_LEVELS, type RemoteSession } from "../lib/session";
import { store, useSession, useSessionTitle, useStore, type Session } from "../lib/store";
import {
  IconAppWindow, IconArrowLeft, IconChevron, IconChevronRight, IconPlug, IconClipboard, IconClose, IconController, IconCpu, IconEye, IconEyeActive,
  IconFit, IconGamepad, IconKeyboard, IconCamera, IconMic, IconMicOff, IconMonitor,
  IconMonitorPlus, IconMouse, IconPointer, IconPopIn, IconPopOut,
  IconShield, IconShieldOff, IconSliders, IconVirtualScreen,
  IconVolume, IconVolumeOff, IconWarn,
} from "./Icons";
import { ApplicationPicker, ApplicationStatus, DetachedApplication } from "./ApplicationPanel";
import { Popover } from "./Popover";
import { QualityPanel, fmtKbps } from "./QualityPanel";
import { CanvasHost, SessionStatusOverlay } from "./SessionShared";
import { FullscreenControls, SessionToolbar } from "./SessionToolbar";
import { ShortcutPicker, SystemShortcuts } from "./SystemShortcuts";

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

type Menu = null | "peripherals" | "quality" | "scale" | "keys" | "display" | "clipboard" | "audio" | "privacy" | "notices" | "sessions";
const MOUSE_ICONS: Record<MouseMode, typeof IconMouse> = { auto: IconMouse, desktop: IconPointer, game: IconGamepad };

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
  useT();
  useSession(s);
  const immersive = useStore((st) => st.immersive);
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
    wasAnnotating.current = s.annotating;
  }, [s, s.annotating, s.annotationGeneration]);
  const [toastHovered, setToastHovered] = useState(false);
  const [dropping, setDropping] = useState(false);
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

  const toastNoticeId = s.toastNotice?.id ?? null;
  useEffect(() => { setToastHovered(false); }, [toastNoticeId]);
  useEffect(() => {
    if (toastNoticeId === null || toastHovered) return;
    const id = window.setTimeout(() => s.dismissToast(toastNoticeId), 5500);
    return () => clearTimeout(id);
  }, [s, toastNoticeId, toastHovered]);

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

  const st = s.stats;
  const live = s.state === "live";
  const detachedApp = s.application && s.isPopped(0);
  useEffect(() => {
    if (s.appPopupBlocked) setToast(t("apps.blocked"));
  }, [s.appPopupBlocked]);
  const showingAll = s.allDisplays && s.shown.length > 1;
  const rtt = st.rttMs != null ? Math.round(st.rttMs) : null;
  const rttClass = rtt == null ? "" : rtt < 60 ? "good" : rtt < 150 ? "ok" : "bad";
  const audioPlaybackWarn = s.audioEnabled && (s.audioError !== null || s.noOpus);
  const audioWarn = audioPlaybackWarn || s.hostMuteFailed;
  const hostLabel = s.application ? `${s.appWindow?.title ?? t("connect.application")} · ${title}` : title;

  return (
    <div className={`session-view ${immersive ? "immersive" : ""}`}>
      <SessionToolbar fullscreen={immersive}>
        <div className="addr">
          {immersive && multi ? (
            <div className="menu-anchor addr-switch">
              <button className={`addr-title switcher ${menu === "sessions" ? "on" : ""}`} title={t("session.switchSession")} onClick={() => toggleMenu("sessions")}>
                <span className={`dot ${s.state}`} /><span className="host" title={hostLabel}>{hostLabel}</span><IconChevron size={14} />
              </button>
              {menu === "sessions" && <SessionSwitcher current={s} onClose={closeMenu} />}
            </div>
          ) : (
            <div className="addr-title"><span className={`dot ${s.state}`} /><span className="host" title={hostLabel}>{hostLabel}</span></div>
          )}
          <span className="addr-code" title={s.safety ? `${t("session.safety", { code: s.safety })} · ${t("session.safetyHint")}` : undefined}>{fmtCode(s.code)}</span>
          <div className="addr-stats">
            {live && s.application && !s.appWindow ? null : live ? (
              <>
                <span>{Math.round(st.fps)} fps</span>
                <span>{fmtKbps(st.kbps)}</span>
                <span className={`rtt ${rttClass}`}>{rtt != null ? `${rtt} ms` : "— ms"}</span>
                {st.direct !== null && <span className="muted" title={t("session.pathTitle")}>{st.direct ? t("session.direct") : t("session.relayed")}</span>}
                {s.syncActive && s.syncStats.videoDelayMs >= 5 && <span className="muted" title={t("session.syncTitle")}>{t("session.sync", { ms: Math.round(s.syncStats.videoDelayMs) })}</span>}
                {st.width > 0 && <span className="muted stat-res">{st.width}×{st.height}</span>}
              </>
            ) : <span className="muted">{sessionStateText(s)}</span>}
          </div>
          {s.encoder && live && (!s.application || s.appWindow) && (
            <span className={`tag ${s.encoder.hardware ? "hw" : ""}`} title={s.encoder.name}>
              <IconCpu size={13} /><span className="tag-text">{CODEC_LABEL[s.encoder.codec]} · {s.encoder.hardware ? t("session.hwEncoding") : t("session.swEncoding")}</span>
            </span>
          )}
          {s.guestThrottled && live && (
            <span className="tag warn" title={t("session.guestThrottledHint")}><span className="tag-text">{t("session.guestThrottled")}</span></span>
          )}
        </div>

        <div className="tb-right session-tools">
          {live && !s.application && (
            <button type="button" className={`tb-btn mode-toggle${s.viewOnly ? " on" : ""}`}
              aria-pressed={s.viewOnly} aria-busy={s.switchingMode} disabled={s.switchingMode}
              onClick={() => { closeMenu(); void switchDesktopMode(s).catch((e) => setToast(errorText(e))); }}
              aria-label={t(s.viewOnly ? "session.requestControl" : "session.switchView")}
              title={t(s.viewOnly ? "session.requestControl" : "session.switchView")}>
              {s.viewOnly ? <IconEyeActive size={17} /> : <IconEye size={17} />}
              <span>{t("connect.viewOnly")}</span>
              {s.viewOnly && <span className="mode-action">{t("session.requestControl")}</span>}
            </button>
          )}
          <AnnotationToggle s={s} screen={s.screen} />
          {!s.application && <SystemShortcuts s={s} screen={s.screen} fullscreen={immersive} />}
          {live && !s.application && !s.viewOnly && s.hostPlatform === "windows" && (
            <button
              className="tb-btn icon"
              title={t("apps.alongside")}
              aria-label={t("apps.alongside")}
              onClick={() => void openSession(s.code, s.settings, { application: true })}
            >
              <IconAppWindow size={16} />
            </button>
          )}
          {live && s.appWindow && (
            <>
              <button className="tb-btn" title={t("apps.switch")} aria-label={t("apps.switch")} onClick={() => s.listApplications()}>
                <IconArrowLeft size={16} /><span>{t("apps.switch")}</span>
              </button>
              {!detachedApp && (
                <button
                  className="tb-btn icon"
                  title={t("session.popOut")}
                  aria-label={t("session.popOut")}
                  onClick={() => { if (!s.popOut(0)) setToast(t("apps.blocked")); }}
                >
                  <IconPopOut size={16} />
                </button>
              )}
            </>
          )}
          {s.toolbarNotices.length > 0 && (
            <div className="menu-anchor">
              <button type="button" className={`tb-btn notice-pill ${menu === "notices" ? "on" : ""}`} title={t("notice.centerTitle")} onClick={() => toggleMenu("notices")}>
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
              <button className="tb-btn" onClick={() => toggleMenu("display")} title={t("session.switchDisplay")}>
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
                            className="dd-icon" title={popped ? t("session.popIn") : t("session.popOut")}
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
            <button title={t("session.quality")} className={`tb-btn ${menu === "quality" ? "on" : ""}`} onClick={() => toggleMenu("quality")}><IconSliders size={16} /><span>{t("session.quality")}</span></button>
            {menu === "quality" && <QualityPanel s={s} onClose={closeMenu} />}
          </div>

          {!s.viewOnly && !s.application && (
            <div className="menu-anchor">
              <button className={`tb-btn ${menu === "keys" ? "on" : ""}`} title={t("session.shortcuts")} onClick={() => toggleMenu("keys")}>
                <IconKeyboard size={16} /><span>{t(s.hostActions.length > 0 ? "session.systemKeysShort" : "session.shortcutsShort")}</span>
              </button>
              {menu === "keys" && (
                <Dropdown onClose={closeMenu}>
                  {s.hostActions.length > 0
                    ? s.hostActions.map((a) => <button key={a} className="dd-item" onClick={() => { s.sendSystem(a); closeMenu(); s.focus(); }}>{t(`action.${a}` as const)}</button>)
                    : combosFor(s.hostPlatform, s.hostOs).map((c) => <button key={c.label} className="dd-item" onClick={() => { s.sendCombo(c.keys); closeMenu(); s.focus(); }}>{t(c.label)}</button>)}
                  <ShortcutPicker s={s} />
                  {s.hostPlatform === "mac" && (
                    <><div className="dd-sep" /><MenuToggle label={t("session.swapCtrlCommand")} checked={s.swapCtrlCommand} onChange={(v) => { s.setSwapCtrlCommand(v); closeMenu(); s.focus(); }} /></>
                  )}
                </Dropdown>
              )}
            </div>
          )}

          {!s.viewOnly && !s.application && (
            <div className="menu-anchor">
              <button className={`tb-btn ${menu === "clipboard" ? "on" : ""}`} title={t("session.clipboard")} onClick={() => toggleMenu("clipboard")}>
                <IconClipboard size={16} /><span>{t("session.clipboard")}</span>{s.clipboardSync && <span className="tb-dot" />}
              </button>
              {menu === "clipboard" && (
                <Dropdown onClose={closeMenu}>
                  <MenuToggle
                    checked={s.clipboardSync} onChange={(v) => s.setClipboardSync(v)}
                    label={<>{t("session.clipSync")}<span className="muted small block">{t(api.kind === "web" ? "session.clipSyncHintWeb" : "session.clipSyncHint")}</span><span className="muted small block">{t(api.kind === "web" ? "session.clipFilesHintWeb" : "session.clipFilesHint")}</span></>}
                  />
                  <button className="dd-item" onClick={() => { closeMenu(); void typeClipboard(); }}>
                    <span>{t("session.clipType")}<span className="muted small block">{t("session.clipTypeHint")}</span></span>
                  </button>
                </Dropdown>
              )}
            </div>
          )}

          {!s.application && (
            <div className="menu-anchor">
              <button className={`tb-btn ${menu === "audio" ? "on" : ""}`} title={audioPlaybackWarn ? audioHint(s) : s.hostMuteFailed ? t("audio.hostMuteFailed") : s.audioEnabled ? t("session.sound") : t("session.soundMuted")} onClick={() => toggleMenu("audio")}>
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
                title={s.privacyState === "screenOnly" ? t("privacy.screenOnly") : privacyActive(s) ? t("session.privacyOn") : virtualActive(s) ? t("session.virtualOn") : t("session.virtualPrivacy")}
                onClick={() => toggleMenu("privacy")}
              >
                {privacyActive(s) ? <IconShield size={16} /> : virtualActive(s) ? <IconVirtualScreen size={16} /> : <IconShieldOff size={16} />}
                <span>{privacyActive(s) ? t("session.privacyShortOn") : t("session.virtualPrivacyShort")}</span>
                {s.privacyState === "failed" || s.privacyState === "screenOnly" || s.virtualDisplayState === "failed" ? <span className="tb-dot warn" /> : (privacyActive(s) || virtualActive(s)) && <span className="tb-dot" />}
              </button>
              {menu === "privacy" && <VirtualPrivacyMenu s={s} onClose={closeMenu} />}
            </div>
          )}

          {(!s.application || (s.appWindow && !detachedApp)) && (
            <div className="menu-anchor">
              <button className={`tb-btn ${menu === "scale" || s.scaleMode !== "fit" ? "on" : ""}`} title={t("scale.title")} onClick={() => toggleMenu("scale")}>
                <IconFit size={16} /><span>{t("scale.short")}</span>
              </button>
              {menu === "scale" && <ScaleMenu s={s} onClose={closeMenu} />}
            </div>
          )}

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
                <button type="button" className="notice-close" aria-label={t("notice.dismiss")} onClick={() => { s.dismissPrivacyWarning(); s.focus(); }}><IconClose size={14} /></button>
              </div>
            );
          }
          if (s.blockingNotice) {
            return (
              <div className="notice">
                <IconWarn size={16} /><span className="notice-body">{noticeText(s.blockingNotice, s.hostPlatform)}</span>
                <button type="button" className="notice-close" aria-label={t("notice.dismiss")} onClick={() => s.dismissBlockingNotice()}><IconClose size={14} /></button>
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
          <div className="notice-toast" onMouseEnter={() => setToastHovered(true)} onMouseLeave={() => setToastHovered(false)}>
            <div className="notice-toast-main">
              <IconWarn size={16} /><span className="notice-toast-text">{noticeText(s.toastNotice.notice, s.hostPlatform)}</span>
              <button type="button" className="notice-close" aria-label={t("notice.dismiss")} onClick={() => s.dismissToast(s.toastNotice!.id)}><IconClose size={14} /></button>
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
        title={label} aria-label={label} aria-expanded={open} onClick={onToggle}>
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
              <MenuToggle checked={s.micEnabled} onChange={(v) => s.setMicEnabled(v)} label={<>{t("mic.send")}<span className="muted small block">{micHint(s)}</span></>} />
            </PeripheralItem>
          )}
          {video && (
            <PeripheralItem icon={<IconCamera size={17} />} label={t("camera.title")} active={videoOn}
              detail={videoOn ? videoLabel : undefined} warning={Boolean(videoProblem)}>
              {canSendCamera && <CameraSwitch s={s} output={false} />}
              {canOutputScreen && <CameraSwitch s={s} output />}
            </PeripheralItem>
          )}
          {pad && (
            <PeripheralItem icon={<IconController size={17} />} label={t("session.gamepad")} active={padOn} warning={padWarn}>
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
      {SCALE_MODES.map((m) => (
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
        <button key={m} className={`dd-item ${scrollStyle === m ? "active" : ""}`} disabled={zoomed} title={zoomed ? t("scale.zoomScrollbar") : undefined} onClick={() => { store.setScrollStyle(m); onClose(); }}>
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
  s.privacyState === "on" || s.privacyState === "screenOnly" || s.privacyState === "starting";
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
    case "failed": return t("privacy.failed", { detail: s.privacyDetail ?? "—" });
    default: return t(mac ? "privacy.offMac" : "privacy.off");
  }
}

const VIRTUAL_RES_PRESETS: ReadonlyArray<{ w: number; h: number }> = [
  { w: 0, h: 0 }, { w: 1280, h: 720 }, { w: 1600, h: 900 }, { w: 1920, h: 1080 },
  { w: 1920, h: 1200 }, { w: 2560, h: 1440 }, { w: 2560, h: 1600 }, { w: 3440, h: 1440 }, { w: 3840, h: 2160 },
];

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
          <MenuToggle checked={vOn} disabled={!vOk} onChange={(v) => s.setVirtualDisplay(v)} label={<>{t("virtual.toggle")}<span className="muted small block">{virtualHint(s)}</span></>} />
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
            checked={pOn} disabled={!pOk} onChange={(v) => s.setPrivacy(v)}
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
