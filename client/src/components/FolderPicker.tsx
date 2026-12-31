import { useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { IconCheck, IconChevron, IconMonitor } from "./Icons";
import { FileTypeIcon } from "./FileTypeIcon";

type Props = { root: string; path: string[]; folders: string[]; go(path: string[]): void };

export function FolderPicker({ root, path, folders, go }: Props) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const choices = [[], ...Array.from({length:path.length}, (_, i) => path.slice(0,i+1)),
    ...folders.filter(name => name !== path[0]).map(name => [name])];

  useLayoutEffect(() => {
    if (!open) return;
    const button = trigger.current!, list = menu.current!;
    const doc = button.ownerDocument, win = doc.defaultView!;
    const fit = () => {
      const rect = button.getBoundingClientRect();
      const below = win.innerHeight - rect.bottom - 10;
      const above = rect.top - 10;
      const up = below < Math.min(list.scrollHeight, 230) && above > below;
      const width = Math.min(Math.max(212, rect.width), win.innerWidth - 16);
      Object.assign(list.style, {
        width: width+"px", left: Math.max(8, Math.min(rect.right-width, win.innerWidth-width-8))+"px",
        maxHeight: Math.min(350, up ? above : below)+"px",
        top: up ? "auto" : rect.bottom+2+"px", bottom: up ? win.innerHeight-rect.top+2+"px" : "auto",
      });
    };
    const outside = (e: Event) => {
      if (!list.contains(e.target as Node) && !button.contains(e.target as Node)) setOpen(false);
    };
    fit();
    list.querySelector<HTMLElement>('[aria-checked=true]')?.focus();
    doc.addEventListener("pointerdown", outside, true);
    doc.addEventListener("focusin", outside);
    win.addEventListener("resize", fit);
    win.addEventListener("scroll", fit, true);
    return () => {
      doc.removeEventListener("pointerdown", outside, true);
      doc.removeEventListener("focusin", outside);
      win.removeEventListener("resize", fit);
      win.removeEventListener("scroll", fit, true);
    };
  }, [open]);
  function close() {
    setOpen(false);
    trigger.current?.focus();
  }
  return <>
    <button ref={trigger} type="button" className="fw-location" aria-haspopup="menu" aria-expanded={open}
      aria-controls={open ? id : undefined} data-tooltip={[root,...path].join(" / ")}
      onClick={()=>setOpen(!open)} onKeyDown={e=>{
        if (e.key === "ArrowDown") { e.preventDefault(); setOpen(true); }
      }}>
      <span>{path.at(-1) ?? root}</span><IconChevron size={16}/>
    </button>
    {open && createPortal(<div role="menu" aria-label={root} ref={menu} id={id} className="fw-places"
      onKeyDown={e=>{
        const items = Array.from(e.currentTarget.querySelectorAll("button"));
        const index = items.indexOf(e.target as HTMLButtonElement);
        if (e.key === "Escape" || e.key === "Tab") close();
        else if (e.key === "Home") items[0].focus();
        else if (e.key === "End") items.at(-1)?.focus();
        else if (e.key === "ArrowDown" || e.key === "ArrowUp")
          items[(index + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length].focus();
        else return;
        e.preventDefault();
        e.stopPropagation();
      }}>
      {choices.map((parts,i)=>{
        const name = parts.at(-1) ?? root;
        return <button key={JSON.stringify(parts)} type="button" role="menuitemradio" aria-checked={i===path.length}
          tabIndex={-1} onClick={()=>{ close(); if (i!==path.length) go(parts); }}>
          {i===path.length ? <IconCheck size={15}/> : <span/>}
          {parts.length ? <FileTypeIcon folder name={name}/> : <IconMonitor size={18}/>}
          <span data-tooltip={parts.length>1 ? parts.join(" / ") : undefined}>{parts.length>1 ? "↳ " : ""}{name}</span>
        </button>;
      })}
    </div>, trigger.current!.ownerDocument.body)}
  </>;
}
