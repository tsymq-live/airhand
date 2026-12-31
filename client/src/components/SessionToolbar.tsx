import { useCallback, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useT } from "../lib/i18n";
import { store, useStore } from "../lib/store";
import { TOOLBAR_EDGES, watchToolbarEdge } from "../lib/toolbar";
import { IconExpand, IconPin, IconShrink, IconToolbar } from "./Icons";
import { Popover } from "./Popover";
import { useToolbar } from "./useToolbar";

/** Desktop, terminal and detached windows share a pinnable toolbar. */
export function SessionToolbar({ fullscreen, popout = false, compact = false, children }: {
  fullscreen: boolean;
  popout?: boolean;
  compact?: boolean;
  children: ReactNode;
}) {
  const t = useT();
  const { edge, pinned } = useStore((st) => st.toolbar);
  const activeEdge = fullscreen ? edge : compact ? "top" as const : undefined;
  const bar = useToolbar();
  const handle = useRef<HTMLDivElement>(null);
  const [revealed, setRevealed] = useState(false);
  useLayoutEffect(() => {
    if (!activeEdge) { setRevealed(false); return; }
    const el = bar.current!;
    if (compact && !fullscreen) {
      let timer: number;
      const reveal = () => { clearTimeout(timer); setRevealed(true); timer = window.setTimeout(() => setRevealed(false), 2000); };
      const move = (e: PointerEvent) => {
        const top = el.parentElement!.getBoundingClientRect().top;
        if (el.contains(e.target as Node) || (!e.buttons && e.clientY >= top && e.clientY < top + 7)) reveal();
      };
      reveal();
      window.addEventListener("pointermove", move);
      return () => { clearTimeout(timer); window.removeEventListener("pointermove", move); };
    }
    return watchToolbarEdge(el, handle.current!, fullscreen, setRevealed);
  }, [activeEdge, bar, compact, fullscreen]);
  const side = activeEdge === "left" || activeEdge === "right";
  useLayoutEffect(() => {
    if (!pinned || side || !fullscreen) return;
    const el = bar.current!;
    const parent = el.parentElement!;
    const property = `--pinned-${activeEdge}`;
    const observer = new el.ownerDocument.defaultView!.ResizeObserver(() => parent.style.setProperty(property, `${el.offsetHeight + 8}px`));
    observer.observe(el);
    return () => { observer.disconnect(); parent.style.removeProperty(property); };
  }, [bar, activeEdge, pinned, side, fullscreen]);
  useLayoutEffect(() => {
    if (activeEdge !== "top") return;
    const el = bar.current!, parent = el.parentElement!;
    const observer = new el.ownerDocument.defaultView!.ResizeObserver(() =>
      parent.style.setProperty("--notice-offset", (el.offsetTop + el.offsetHeight) + "px"));
    observer.observe(el);
    return () => { observer.disconnect(); parent.style.removeProperty("--notice-offset"); };
  }, [activeEdge, bar]);
  const classes = [popout ? "popout-bar" : "toolbar"];
  if (compact && !fullscreen) classes.push("compact-bar");
  if (activeEdge) classes.push("floating-bar");
  if (side) classes.push("side-bar");
  if (pinned || revealed) classes.push("revealed");
  return <>
    <div ref={handle} className="hot-edge" data-edge={activeEdge} hidden={!activeEdge || pinned} aria-hidden />
    <div ref={bar} className={classes.join(" ")} data-edge={activeEdge}
      role="toolbar" aria-label={t("toolbar.title")} aria-orientation={side ? "vertical" : "horizontal"}
      {...{ focusgroup: side ? "toolbar wrap block" : "toolbar wrap" }}>
      {children}
    </div>
  </>;
}

export function ToolbarPositionPicker({ onPick }: { onPick?: () => void }) {
  const t = useT();
  const current = useStore((st) => st.toolbar.edge);
  return <div className="segmented" role="group" aria-label={t("toolbar.position")}>
    {TOOLBAR_EDGES.map((edge) => <button type="button" key={edge} className={current === edge ? "active" : ""}
      aria-pressed={current === edge} onClick={() => { void store.setToolbar({ edge }); onPick?.(); }}>
      {t(`toolbar.${edge}`)}
    </button>)}
  </div>;
}

export function FullscreenControls({ fullscreen, target, onToggle }: {
  fullscreen: boolean;
  target: { focus(): void };
  onToggle: () => void;
}) {
  const t = useT();
  const pinned = useStore((st) => st.toolbar.pinned);
  const label = t(fullscreen ? "session.exitFullscreen" : "session.fullscreen");
  return <div className="fullscreen-controls">
    {fullscreen && <>
      <button type="button" className="tb-btn pin" data-tooltip={t(pinned ? "toolbar.unpin" : "toolbar.pin")}
        aria-label={t("toolbar.pin")} aria-pressed={pinned} onClick={() => { void store.setToolbar({ pinned: !pinned }); target.focus(); }}>
        <IconPin size={17} /><span>{t(pinned ? "toolbar.unpinShort" : "toolbar.pinShort")}</span>
      </button>
      <ToolbarPositionButton target={target} />
    </>}
    <button type="button" className={`tb-btn ${fullscreen ? "on" : ""}`} data-tooltip={label} aria-label={label} onClick={onToggle}>
      {fullscreen ? <IconShrink size={16} /> : <IconExpand size={16} />}<span>{label}</span>
    </button>
  </div>;
}

function ToolbarPositionButton({ target }: { target: { focus(): void } }) {
  const t = useT();
  const edge = useStore((st) => st.toolbar.edge);
  const [open, setOpen] = useState(false);
  const close = useCallback(() => { setOpen(false); target.focus(); }, [target]);
  return <div className="menu-anchor">
    <button type="button" className="tb-btn" data-tooltip={t("toolbar.position")} aria-label={t("toolbar.position")}
      aria-expanded={open} onClick={() => open ? close() : setOpen(true)}>
      <IconToolbar size={18} edge={edge} /><span>{t("toolbar.positionShort")}</span>
    </button>
    {open && <Popover className="toolbar-position" onClose={close}>
      <div className="pop-title">{t("toolbar.position")}</div><ToolbarPositionPicker onPick={close} />
    </Popover>}
  </div>;
}
