import { useCallback, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useT } from "../lib/i18n";
import { store, useStore } from "../lib/store";
import { TOOLBAR_EDGES, watchToolbarEdge } from "../lib/toolbar";
import { IconExpand, IconPin, IconShrink, IconToolbar } from "./Icons";
import { Popover } from "./Popover";
import { useToolbar } from "./useToolbar";

/** 桌面、终端和单独窗口共用。 */
export function SessionToolbar({ fullscreen, popout = false, compact = false, children }: {
  fullscreen: boolean;
  popout?: boolean;
  compact?: boolean;
  children: ReactNode;
}) {
  const edge = useStore((st) => (fullscreen ? st.toolbarEdge : compact ? "top" as const : undefined));
  const bar = useRef<HTMLElement>(null);
  // 在全屏中切换连接时鼠标还在工具栏上，先显示新工具栏。
  const [revealed, setRevealed] = useState(!!edge);
  useEffect(() => {
    if (!edge) {
      setRevealed(false);
      return;
    }
    const el = bar.current!;
    if (compact && !fullscreen) {
      let timer: number;
      const reveal = () => {
        clearTimeout(timer);
        setRevealed(true);
        timer = window.setTimeout(() => setRevealed(false), 2000);
      };
      const move = (e: PointerEvent) => {
        const top = el.parentElement!.getBoundingClientRect().top;
        if (el.contains(e.target as Node) || (!e.buttons && e.clientY >= top && e.clientY < top + 7)) reveal();
      };
      reveal();
      window.addEventListener("pointermove", move);
      return () => { clearTimeout(timer); window.removeEventListener("pointermove", move); };
    }
    return watchToolbarEdge(el, edge, setRevealed);
  }, [edge, compact, fullscreen]);
  const classes = [popout ? "popout-bar" : "toolbar"];
  if (compact && !fullscreen) classes.push("compact-bar");
  if (edge) classes.push("floating-bar");
  if (edge === "left" || edge === "right") classes.push("side-bar");
  if (revealed) classes.push("revealed");
  return (
    <>
      <div ref={handle} className="hot-edge" data-edge={edge} hidden={pinned} aria-hidden />
      <div ref={bar} className={classes.join(" ")} data-edge={edge}
        role="toolbar" aria-label={t("toolbar.title")} aria-orientation={side ? "vertical" : "horizontal"}
        {...{ focusgroup: side ? "toolbar wrap block" : "toolbar wrap" }}>
        {children}
      </div>
    </>
  );
}

/** 设置页和悬浮条中的快捷菜单都改本机的同一份偏好。 */
export function ToolbarPositionPicker({ onPick }: { onPick?: () => void }) {
  const t = useT();
  const current = useStore((st) => st.toolbar.edge);
  return (
    <div className="segmented" role="group" aria-label={t("toolbar.position")}>
      {TOOLBAR_EDGES.map((edge) => (
        <button
          type="button"
          key={edge}
          className={current === edge ? "active" : ""}
          aria-pressed={current === edge}
          onClick={() => {
            void store.setToolbar({ edge });
            onPick?.();
          }}
        >
          {t(`toolbar.${edge}`)}
        </button>
      ))}
    </div>
  );
}

/** 固定、停靠位置和全屏始终排在一起。操作后把焦点还给原来的画面或终端。 */
export function ToolbarControls({ fullscreen, target, onToggle, children }: {
  fullscreen: boolean;
  target: { focus(): void };
  onToggle: () => void;
  children: ReactNode;
}) {
  const t = useT();
  const pinned = useStore((st) => st.toolbar.pinned);
  const label = t(fullscreen ? "session.exitFullscreen" : "session.fullscreen");
  return (
    <div className="toolbar-controls" role="group" aria-label={t("toolbar.view")}>
      <button
        type="button"
        className="tb-btn icon pin"
        title={t(pinned ? "toolbar.unpin" : "toolbar.pin")}
        aria-label={t("toolbar.pin")}
        aria-pressed={pinned}
        onClick={() => {
          void store.setToolbar({ pinned: !pinned });
          target.focus();
        }}
      >
        <IconPin size={17} />
      </button>
      <ToolbarPositionButton target={target} />
      <button
        type="button"
        className={`tb-btn ${fullscreen ? "on" : ""}`}
        title={label}
        aria-label={label}
        onClick={onToggle}
      >
        {fullscreen ? <IconShrink size={16} /> : <IconExpand size={16} />}
        <span>{t("session.fullscreen")}</span>
      </button>
      {children}
    </div>
  );
}

function ToolbarPositionButton({ target }: { target: { focus(): void } }) {
  const t = useT();
  const edge = useStore((st) => st.toolbar.edge);
  const [open, setOpen] = useState(false);
  const close = useCallback(() => {
    setOpen(false);
    target.focus();
  }, [target]);
  return (
    <div className="menu-anchor">
      <button
        type="button"
        className="tb-btn icon"
        title={t("toolbar.position")}
        aria-label={t("toolbar.position")}
        aria-expanded={open}
        onClick={() => (open ? close() : setOpen(true))}
      >
        <IconToolbar size={18} edge={edge} />
      </button>
      {open && (
        <Popover className="toolbar-position" onClose={close}>
          <div className="pop-title">{t("toolbar.position")}</div>
          <ToolbarPositionPicker onPick={close} />
        </Popover>
      )}
    </div>
  );
}
