import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { useT } from "../lib/i18n";
import { useStore } from "../lib/store";

interface LocalView {
  terminals: [number, boolean][];
  chunk: [{ cols: number; rows: number }, number, string, boolean] | null;
}

export function LocalTerminals() {
  const t = useT();
  const locked = useStore(s => s.appLocked);
  const [open, setOpen] = useState(false);
  useEffect(() => { if (locked) setOpen(false); }, [locked]);
  return <>
    <button className="chip-btn" type="button" onClick={() => setOpen(true)}>{t("terminal.local")}</button>
    {open && !locked && <LocalViewer close={() => setOpen(false)} />}
  </>;
}

function LocalViewer({ close }: { close: () => void }) {
  const t = useT();
  const dialog = useRef<HTMLDialogElement>(null);
  const output = useRef<HTMLDivElement>(null);
  const [number, select] = useState<number | null>(null);
  const [list, setList] = useState<LocalView["terminals"] | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => { dialog.current?.showModal(); }, []);
  useEffect(() => {
    const term = new Terminal({ disableStdin: true, cursorBlink: false, fontSize: 14, scrollback: 2000 });
    if (number !== null) term.open(output.current!);
    let stopped = false;
    let timer: number;
    let offset = 0;
    function schedule(ms: number) {
      if (!stopped) timer = window.setTimeout(read, ms);
    }
    async function read() {
      if (document.hidden) return schedule(500);
      try {
        const { terminals, chunk } = await invoke<LocalView>("local_terminals", { number, offset });
        if (stopped) return;
        setFailed(false);
        setList(terminals);
        if (!terminals.some(([id]) => id === number)) {
          select(terminals[0]?.[0] ?? null);
          return schedule(900);
        }
        if (!chunk) return schedule(300);
        const [size, start, encoded, more] = chunk;
        if (term.cols !== size.cols || term.rows !== size.rows) term.resize(size.cols, size.rows);
        if (offset !== start) {
          term.reset();
          term.writeln(t("terminal.gap"));
        }
        const data = Uint8Array.from(atob(encoded), c => c.charCodeAt(0));
        offset = start + data.length;
        if (data.length) term.write(data, () => schedule(more ? 0 : 150));
        else schedule(400);
      } catch {
        if (!stopped) setFailed(true);
        schedule(1200);
      }
    }
    void read();
    return () => { stopped = true; clearTimeout(timer); term.dispose(); };
  }, [number, t]);

  return <dialog ref={dialog} className="local-terms" onClose={close} aria-label={t("terminal.local")}>
    <header>
      <strong>{t("terminal.readOnly")}</strong>
      <button type="button" className="chip-btn" onClick={close}>{t("session.close")}</button>
    </header>
    {!!list?.length && <nav aria-label={t("terminal.local")} style={{display:"flex",gap:6,overflowX:"auto",flexShrink:0,paddingBlock:6}}>
      {list.map(([id, attached]) => <button key={id} type="button" aria-pressed={id===number}
        className={"chip-btn" + (id===number?" accent":"")} onClick={()=>select(id)}>
        <span style={{color:attached?"#12b981":"#999"}}>●</span> #{id}{attached ? "" : " · " + t("common.disconnected")}
      </button>)}
    </nav>}
    {failed ? <p role="alert">{t("terminal.readFailed")}</p> : !list?.length &&
      <p>{t(list ? "terminal.empty" : "common.loading")}</p>}
    <div className="local-term-output" ref={output} hidden={number === null} />
  </dialog>;
}
