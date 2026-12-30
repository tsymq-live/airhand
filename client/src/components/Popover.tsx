import { useEffect, useLayoutEffect, useRef, type ReactNode } from "react";

const MARGIN = 12;

export function Popover({ className, onClose, children }: { className: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const win = ref.current!.ownerDocument.defaultView!;
    const close = (e: PointerEvent) => {
      const anchor = ref.current?.parentElement;
      if (anchor && !anchor.contains(e.target as Node)) onClose();
    };
    const esc = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    const timer = win.setTimeout(() => win.addEventListener("pointerdown", close), 0);
    win.addEventListener("keydown", esc);
    return () => {
      win.clearTimeout(timer);
      win.removeEventListener("pointerdown", close);
      win.removeEventListener("keydown", esc);
    };
  }, [onClose]);
  useLayoutEffect(() => {
    const el = ref.current;
    const anchor = el?.parentElement;
    if (!el || !anchor) return;
    const win = el.ownerDocument.defaultView!;
    const bar = anchor.closest<HTMLElement>("header, .floating-bar");
    const list = anchor.closest<HTMLElement>(".dl-table-wrap");
    const fit = () => {
      const edge = bar?.dataset.edge;
      const bounds = bar?.parentElement?.getBoundingClientRect();
      const min = (bounds?.top ?? 0) + MARGIN;
      const max = (bounds?.bottom ?? win.innerHeight) - MARGIN;
      const anchorTop = anchor.getBoundingClientRect().top;
      if (list) {
        const bounds = list.getBoundingClientRect();
        const trigger = anchor.getBoundingClientRect();
        const header = list.querySelector(".dl-thead")?.getBoundingClientRect();
        const above = trigger.top - (header?.bottom ?? bounds.top) - MARGIN;
        const below = bounds.bottom - trigger.bottom - MARGIN;
        const flip = below < el.scrollHeight && above > below;
        el.classList.toggle("above", flip);
        el.style.setProperty("--pop-max-h", Math.max(48, flip ? above : below) + "px");
      } else if (bar && (edge === "left" || edge === "right")) {
        el.style.setProperty("--pop-max-h", `${max - min}px`);
        const top = Math.max(min, Math.min(anchorTop, max - el.offsetHeight));
        el.style.setProperty("--pop-top", `${top - bar.getBoundingClientRect().top - bar.clientTop}px`);
      } else {
        const top = anchorTop + el.offsetTop;
        const space = edge === "bottom" ? top + el.offsetHeight - min : max - top;
        el.style.setProperty("--pop-max-h", `${Math.max(64, space)}px`);
      }
      el.style.removeProperty("--pop-shift");
      const rect = el.getBoundingClientRect();
      const shift = Math.max(8 - rect.left, Math.min(0, win.innerWidth - 8 - rect.right));
      el.style.setProperty("--pop-shift", `${shift}px`);
    };
    fit();
    const observer = new win.ResizeObserver(fit);
    observer.observe(anchor);
    observer.observe(el);
    if (bar) observer.observe(bar);
    if (list) observer.observe(list);
    list?.addEventListener("scroll", fit);
    const buttons = anchor.closest(".tb-right");
    buttons?.addEventListener("scroll", fit);
    win.addEventListener("resize", fit);
    return () => {
      observer.disconnect();
      list?.removeEventListener("scroll", fit);
      buttons?.removeEventListener("scroll", fit);
      win.removeEventListener("resize", fit);
    };
  }, []);
  return (
    <div className={`popover ${className}`} ref={ref} data-tauri-drag-region="false">
      {children}
    </div>
  );
}
