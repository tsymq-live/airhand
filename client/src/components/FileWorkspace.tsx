import { FolderPicker } from "./FolderPicker";
import { FileTypeIcon, fileExtension, isShortcutFolder } from "./FileTypeIcon";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { api, type FileEntry, type FileError } from "../lib/api";
import { ActionConfirm } from "./ActionConfirm";
import { DiskTransfer } from "../lib/disk-transfer";
import { FILE_ERRORS, LocalFiles, validName } from "../lib/files";
import { t, useT } from "../lib/i18n";
import type { RemoteSession } from "../lib/session";
import { useStore } from "../lib/store";
import {
  IconArrowLeft,
  IconArrowRight,
  IconMonitor,
  IconFileTransfer,
  IconFolder,
  IconPlus,
  IconRefresh,
  IconTrash,
} from "./Icons";
import "./FileWorkspace.css";

type Selection = { sid: number; title: string; path: string[]; chosen: FileEntry[]; source: null; expires: number };
let copied: Selection | null = null;
const copyChanged = new EventTarget();

type Source = LocalFiles | null;
const size = (n: number) => {
  const i = Math.min(4, Math.floor(Math.log(Math.max(1, n)) / Math.log(1024)));
  return (n / 1024 ** i).toFixed(i ? 1 : 0) + " " + ["B", "KB", "MB", "GB", "TB"][i];
};
const date = (ms: number | null) => {
  if (!ms) return "—";
  const d = new Date(ms);
  return Number.isNaN(+d) ? "—" : [d.getFullYear(), d.getMonth() + 1, d.getDate()].join("/");
};
function usePane(source: Source, sid: number | null, remote: boolean) {
  const [path, setPath] = useState<string[]>([]);
  const [history, setHistory] = useState<string[][]>([]);
  const [folders, setFolders] = useState<string[]>([]);
  const [rows, setRows] = useState<FileEntry[]>([]);
  const [selected, select] = useState(new Set<string>());
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [revision, reload] = useState(0);
  const current = useRef(source);
  useEffect(() => {
    if (current.current !== source) {
      current.current = source;
      setPath([]);
      setHistory([]);
      setFolders([]);
    }
  }, [source]);
  useEffect(() => {
    let stale = false;
    select(new Set());
    setRows([]);
    setError("");
    setLoading(true);
    async function read() {
      if (sid === null) return [];
      if (source instanceof LocalFiles) return path.length ? source.list(path) : source.items();
      return (await api.disk(sid, remote, { op: "list", path })).entries;
    }
    void read()
      .then((list) => {
        if (stale) return;
        const entries = list.filter(e => e.kind !== "link" && e.path.length === 1 && validName(e.path[0]));
        setRows(entries);
        if (!path.length) setFolders(entries.filter(e=>e.kind==="dir").map(e=>e.path[0])
          .filter(name=>!name.startsWith("."))
          .sort((a,b)=>Number(isShortcutFolder(b))-Number(isShortcutFolder(a)) || a.localeCompare(b, undefined, {numeric:true})));
      })
      .catch((e) => {
        if (!stale)
          setError(
            t(
              remote && e === "denied"
                ? "transfer.denied"
                : e === "closed"
                  ? "transfer.offline"
                  : "transfer.error",
            ),
          );
      })
      .finally(() => {
        if (!stale) setLoading(false);
      });
    return () => {
      stale = true;
    };
  }, [source, path, sid, remote, revision]);
  const go = (next: string[]) => {
    setHistory([...history.slice(-49), path]);
    setPath(next);
  };
  const back = () => {
    setPath(history.at(-1) ?? []);
    setHistory(history.slice(0, -1));
  };
  return {
    rows, folders,
    source,
    remote,
    path,
    selected,
    select,
    go,
    back,
    canBack: !!history.length,
    loading,
    error,
    refresh: () => reload((x) => x + 1),
    chosen: rows.filter((e) => selected.has(e.path[0])),
  };
}

function Pane({
  pane: p,
  actions,
  empty,
}: {
  pane: ReturnType<typeof usePane>;
  actions?: ReactNode;
  empty: ReactNode;
}) {
  const [reverse, setReverse] = useState(false);
  const [limit, setLimit] = useState(120);
  useEffect(() => setLimit(120), [p.rows]);
  const root = t(p.source ? "transfer.picked" : "transfer.home");
  const full = !!p.rows.length && p.selected.size === p.rows.length;
  const ordered = useMemo(
    () =>
      [...p.rows].sort(
        (a, b) =>
          Number(b.kind === "dir") - Number(a.kind === "dir") ||
          (reverse ? -1 : 1) * a.path[0].localeCompare(b.path[0], undefined, { numeric: true }),
      ),
    [p.rows, reverse],
  );
  return (
    <section className="fw-pane" aria-label={root}>
      <div className="fw-nav">
        <button aria-label={t("transfer.back")} data-tooltip={t("transfer.back")} disabled={!p.canBack} onClick={p.back}>
          <IconArrowLeft />
        </button>
        <button aria-label={t("transfer.up")} data-tooltip={t("transfer.up")} disabled={!p.path.length} onClick={() => p.go(p.path.slice(0, -1))}>
          <IconArrowLeft style={{ transform: "rotate(90deg)" }} />
        </button>
        <button aria-label={t("transfer.reload")} data-tooltip={t("transfer.reload")} disabled={p.loading} onClick={p.refresh}>
          <IconRefresh />
        </button>
        {actions}
        <FolderPicker root={root} path={p.path} folders={p.folders} go={p.go} />
      </div>
      <div className="fw-grid fw-heading">
        <input
          type="checkbox"
          aria-label={t("transfer.all")}
          disabled={!p.rows.length}
          checked={full}
          ref={(el) => {
            if (el) el.indeterminate = !full && !!p.selected.size;
          }}
          onChange={() => p.select(new Set(full ? [] : p.rows.map((e) => e.path[0])))}
        />
        <button onClick={() => setReverse(!reverse)}>
          {t("ports.name")} {reverse ? "↓" : "↑"}
        </button>
        <span>{t("transfer.modified")}</span>
        <span>{t("transfer.type")}</span>
        <span>{t("transfer.size")}</span>
      </div>
      <div
        className="fw-scroll"
        key={JSON.stringify(p.path)}
        onScroll={(e) => {
          const view = e.currentTarget;
          if (view.scrollTop + view.clientHeight >= view.scrollHeight - 120 && limit < ordered.length)
            setLimit((n) => n + 120);
        }}
      >
        {p.loading ? (
          <div className="fw-empty">
            <i className="spinner" />
          </div>
        ) : p.error ? (
          <div className="fw-empty" role="alert">
            {p.error}
          </div>
        ) : !ordered.length ? (
          <div className="fw-empty">{p.path.length ? t("transfer.empty") : empty}</div>
        ) : (
          ordered.slice(0, limit).map((item) => {
            const name = item.path[0],
              dir = item.kind === "dir",
              checked = p.selected.has(name);
            const toggle = () => {
              const next = new Set(p.selected);
              if (checked) next.delete(name);
              else next.add(name);
              p.select(next);
            };
            return (
              <div key={name} className={"fw-grid fw-row" + (checked ? " checked" : "")}>
                <input type="checkbox" aria-label={name} checked={checked} onChange={toggle} />
                <button
                  data-tooltip={dir ? t("transfer.view") + " · " + name : name}
                  onClick={dir ? () => p.go([...p.path, name]) : toggle}
                >
                  <FileTypeIcon name={name} folder={dir} />
                  <span>{name}</span>
                </button>
                <span>{date(item.mtime)}</span>
                <span>{dir ? t("files.folder") : fileExtension(name).toUpperCase() || t("transfer.file")}</span>
                <span>{dir ? "—" : size(item.size)}</span>
              </div>
            );
          })
        )}
      </div>
      <footer>
        {t("transfer.select", { n: p.selected.size, total: p.rows.length })}
        {p.chosen.length > 0 &&
          p.chosen.every((e) => e.kind === "file") &&
          " · " + size(p.chosen.reduce((sum, e) => sum + e.size, 0))}
      </footer>
    </section>
  );
}

type Task = {
  error?: FileError;
  id: number;
  name: string;
  folder: boolean;
  count: number;
  status: "active" | "paused" | "done" | "cancelled" | "failed";
  total: number | null;
  done: number;
  from: string;
  to: string;
};
export function FileWorkspace({ s, title }: { s: RemoteSession; title: string }) {
  const t = useT();
  const computer = useStore((st) => st.app?.hostname) || t("transfer.local");
  const [local, setLocal] = useState<LocalFiles | null>(null);
  const left = usePane(local, s.sid, false),
    right = usePane(null, s.sid, true);
  const [tasks, setTasks] = useState<Task[]>([]);
  const [drag, setDrag] = useState(false);
  const files = useRef<HTMLInputElement>(null),
    folder = useRef<HTMLInputElement>(null);
  const seq = useRef(0),
    control = useRef<DiskTransfer | null>(null);
  useEffect(
    () => () => {
      if (control.current) control.current.cancelled = true;
    },
    [],
  );
  const active = tasks.find((x) => x.status === "active" || x.status === "paused");
  const [modal, setModal] = useState<React.ComponentProps<typeof ActionConfirm> | null>(null);
  const [message, setMessage] = useState("");
  const [editing, setEditing] = useState(false);
  const busy = !!active || editing;
  const unavailable = busy || left.loading || right.loading || !!left.error || !!right.error;
  const confirm = (title: string, detail: string, run: (value: string) => void, input = false) =>
    setModal({
      title,
      detail,
      input,
      onCancel: () => setModal(null),
      onConfirm: (value) => {
        setModal(null);
        run(value);
      },
    });
  const actions = (pane: ReturnType<typeof usePane>) => {
    const device = pane.remote ? title : computer;
    const location = [device, t("transfer.home"), ...pane.path].join(" / ");
    const edit = async (name?: string) => {
      if (s.sid === null) return;
      setEditing(true);
      setMessage("");
      try {
        if (name !== undefined) {
          if (!validName(name)) {
            setMessage(t("transfer.invalid"));
            return;
          }
          await api.disk(s.sid, pane.remote, { op: "mkdir", path: [...pane.path, name] });
        } else {
          for (const expected of pane.chosen)
            await api.disk(s.sid, pane.remote, { op: "remove", path: [...pane.path, expected.path[0]], expected });
        }
      } catch (e) {
        setMessage(t(e === "changed" ? "transfer.conflict" : "transfer.failedOp"));
      } finally {
        pane.refresh();
        setEditing(false);
      }
    };
    return (
      <>
        {!pane.source && (
          <button
            aria-label={t("transfer.mkdir")} data-tooltip={t("transfer.mkdir")}
            disabled={busy || pane.loading || !!pane.error}
            onClick={() => confirm(t("transfer.mkdir"), location, (name) => void edit(name), true)}
          >
            <IconPlus />
          </button>
        )}
        {!pane.remote && (
          <>
            <button aria-label={t("transfer.add")} data-tooltip={t("transfer.add")} disabled={busy} onClick={() => files.current?.click()}>
              <IconFileTransfer />
            </button>
            <button aria-label={t("files.chooseFolder")} data-tooltip={t("files.chooseFolder")} disabled={busy} onClick={pickFolder}>
              <IconFolder />
            </button>
            {local && (
              <button aria-label={t("transfer.home")} data-tooltip={t("transfer.home")} disabled={busy} onClick={() => setLocal(null)}>
                <IconMonitor />
              </button>
            )}
          </>
        )}
        <button
          aria-label={t(pane.source ? "transfer.remove" : "common.delete")} data-tooltip={t(pane.source ? "transfer.remove" : "common.delete")}
          disabled={busy || !pane.chosen.length || (!!pane.source && !!pane.path.length)}
          onClick={() =>
            pane.source
              ? confirm(t("transfer.removePicked"), pane.chosen.map((e) => e.path[0]).join("\n"), () =>
                  setLocal(pane.source!.excluding(pane.selected)),
                )
              : confirm(
                  t("transfer.deleteTitle"),
                  location +
                    "\n" +
                    pane.chosen.map((e) => e.path[0]).join("\n") +
                    "\n\n" +
                    t("transfer.deleteHint"),
                  () => void edit(),
                )
          }
        >
          <IconTrash />
        </button>
      </>
    );
  };
  const update = (id: number, patch: Partial<Task>) =>
    setTasks((list) => list.map((x) => (x.id === id ? { ...x, ...patch } : x)));
  const pickFolder = () => {
    folder.current?.setAttribute("webkitdirectory", "");
    folder.current?.click();
  };
  const [selection, setSelection] = useState(copied);
  useEffect(() => {
    const update = () => setSelection(copied);
    const channel = new BroadcastChannel("airhand-file-selection");
    channel.onmessage = e => {
      if (e.data === "request") {
        if (copied && copied.sid === s.sid && copied.expires > Date.now()) channel.postMessage(copied);
      } else if (e.data?.expires > Date.now() && (!copied || e.data.expires >= copied.expires)) {
        copied = e.data;
        update();
      }
    };
    channel.postMessage("request");
    copyChanged.addEventListener("change", update);
    return () => { channel.close(); copyChanged.removeEventListener("change", update); };
  }, [s.sid]);
  useEffect(() => {
    if (!selection) return;
    const timer = setTimeout(() => {
      if (copied === selection) copied = null;
      setSelection(null);
    }, Math.max(0, selection.expires - Date.now()));
    return () => clearTimeout(timer);
  }, [selection]);
  const copyRemote = () => {
    if (s.sid === null || unavailable || !right.chosen.length) return;
    copied = { sid:s.sid, path:right.path, title, chosen:right.chosen, source:null, expires:Date.now()+120000 };
    copyChanged.dispatchEvent(new Event("change"));
    const channel = new BroadcastChannel("airhand-file-selection");
    channel.postMessage(copied);
    channel.close();
  };
  const transfer = async (inbound: boolean, forward?: Selection) => {
    if (forward && (forward.expires <= Date.now() || forward.sid === s.sid)) return;
    const pane = forward ?? (inbound ? right : left);
    const sid = s.sid;
    const destination = inbound ? left : right;
    if (unavailable || !pane.chosen.length || sid === null || destination.source || control.current) return;
    setMessage("");
    const id = ++seq.current;
    const names = pane.chosen.map((e) => e.path[0]);
    const job: Task = {
      id,
      status: "active",
      done: 0,
      name: names[0],
      folder: pane.chosen[0].kind === "dir",
      count: names.length,
      total: pane.chosen.some((e) => e.kind === "dir") ? null : pane.chosen.reduce((n, e) => n + e.size, 0),
      from: [forward?.title ?? (inbound ? title : computer), ...pane.path].join("/"),
      to: [inbound ? computer : title, ...destination.path].join("/"),
    };
    setTasks((list) => [job, ...list.slice(0, 99)]);
    const token = new DiskTransfer();
    control.current = token;
    try {
      await token.run(sid, inbound, pane.path, destination.path, pane.chosen, pane.source, (done, total) =>
        update(id, { done, total }), forward?.sid,
      );
      update(id, { status: "done" });
    } catch (e) {
      update(id, {
        error: FILE_ERRORS.find((code) => code === e),
        status: e instanceof DOMException && e.name === "AbortError" ? "cancelled" : "failed",
      });
    } finally {
      destination.refresh();
      control.current = null;
    }
  };
  return (
    <div
      className={"fw" + (drag ? " fw-drag" : "")}
      onDragOver={(e) => {
        e.preventDefault();
        if (!busy && e.dataTransfer.types.includes("Files")) setDrag(true);
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDrag(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDrag(false);
        if (busy) return;
        const next = LocalFiles.fromDataTransfer(e.dataTransfer);
        if (next) setLocal(next);
      }}
    >
      <header className="fw-top">
        <div>
          <strong data-tooltip={computer}>{computer}</strong>
          {computer !== t("transfer.local") && <small>{t("transfer.local")}</small>}
        </div>
        <button disabled={unavailable || !left.chosen.length} onClick={() => void transfer(false)}>
          {t("files.sendNow")}
          <IconArrowRight size={16} />
        </button>
        <button disabled={unavailable || !!local || !right.chosen.length} onClick={() => void transfer(true)}>
          <IconArrowLeft size={16} />
          {t("files.sendNow")}
        </button>
        <div>
          <button disabled={unavailable || !right.chosen.length} onClick={copyRemote}>复制到其他设备</button>
          {selection && selection.sid !== s.sid && <button disabled={unavailable} data-tooltip={selection.title}
            onClick={() => confirm("粘贴到当前目录", selection.title + " → " + [title, ...right.path].join("/") + " · " + selection.chosen.length + " 项", () => void transfer(false, selection))}>粘贴</button>}
          <small>{selection && selection.sid === s.sid ? "已复制" : t("transfer.remote")}</small>
          <strong data-tooltip={title}>{title}</strong>
        </div>
      </header>
      <input
        hidden
        multiple
        type="file"
        ref={files}
        onChange={(e) => {
          if (e.target.files?.length) setLocal(LocalFiles.fromFileList(e.target.files));
          e.target.value = "";
        }}
      />
      <input
        hidden
        multiple
        type="file"
        ref={folder}
        onChange={(e) => {
          if (e.target.files?.length) setLocal(LocalFiles.fromFileList(e.target.files));
          e.target.value = "";
        }}
      />
      <div className="fw-panes">
        <Pane pane={left} actions={actions(left)} empty={t("transfer.empty")} />
        <Pane pane={right} actions={actions(right)} empty={t("transfer.empty")} />
      </div>
      {modal && <ActionConfirm {...modal} />}
      <section className="fw-tasks">
        <header>
          <b>
            {t("transfer.jobs")} · {tasks.length}
          </b>
          <button
            disabled={!tasks.some((x) => x !== active)}
            onClick={() =>
              confirm(t("transfer.removeTask"), t("transfer.clear"), () =>
                setTasks((list) => list.filter((x) => x.id === active?.id)),
              )
            }
          >
            <IconTrash size={15} />
            {t("transfer.clear")}
          </button>
        </header>
        <div className="fw-job fw-heading">
          <span>{t("ports.name")}</span>
          <span>{t("transfer.status")}</span>
          <span>{t("transfer.size")}</span>
          <span>{t("transfer.direction")}</span>
          <span>{t("ports.actions")}</span>
        </div>
        <div className="fw-scroll" aria-live="polite">
          {!tasks.length && <div className="fw-empty">{t("transfer.idle")}</div>}
          {tasks.map((x) => (
            <div className="fw-job" key={x.id}>
              <span className="fw-task-name" data-tooltip={x.name}>
                <FileTypeIcon name={x.name} folder={x.folder} size={16} />
                <span>{x.name}</span>
                {x.count > 1 && <small>+{x.count - 1}</small>}
              </span>
              <span data-tooltip={x.error ? t(`fileError.${x.error}`) : undefined} className={x.status}>
                {x.error === "changed"
                  ? t("transfer.conflict")
                  : x.error
                    ? t(`fileError.${x.error}`)
                    : x.status === "done"
                      ? t("transfer.complete")
                      : x.status === "active"
                        ? t("transfer.busy")
                        : t(`transfer.${x.status}`)}
                {x === active && !!x.total && " " + Math.floor((x.done * 100) / x.total) + "%"}
              </span>
              <span>{x.total === null ? "—" : size(x.total)}</span>
              <span data-tooltip={x.from + " → " + x.to}>
                {x.from} → {x.to}
              </span>
              <div>
                {x !== active && (
                  <button
                    aria-label={t("common.delete")}
                    onClick={() =>
                      confirm(t("transfer.removeTask"), x.name, () =>
                        setTasks((list) => list.filter((job) => job.id !== x.id)),
                      )
                    }
                  >
                    <IconTrash size={14} />
                  </button>
                )}
                {x === active && (
                  <>
                    <button
                      onClick={() => {
                        const pause = x.status !== "paused";
                        if (control.current) control.current.paused = pause;
                        update(x.id, { status: pause ? "paused" : "active" });
                      }}
                    >
                      {t(x.status === "paused" ? "transfer.resume" : "transfer.pause")}
                    </button>
                    <button
                      onClick={() => {
                        if (control.current) control.current.cancelled = true;
                      }}
                    >
                      {t("common.cancel")}
                    </button>
                  </>
                )}
              </div>
            </div>
          ))}
        </div>
      </section>
      <footer className="fw-foot">
        <span role="status" className={message ? "fw-warning" : ""}>
          {message || t(local ? "transfer.pickedHint" : "transfer.direct")}
        </span>
      </footer>
    </div>
  );
}
