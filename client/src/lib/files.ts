import type { Backend, FileEntry, FileError } from "./api";

export const FILE_ERRORS: FileError[] = [
  "notFound",
  "denied",
  "changed",
  "io",
  "tooLarge",
  "expired",
  "invalid",
  "busy",
  "tooMany",
  "closed",
];

const CHUNK = 1 << 20;
const MAX_IN_MEMORY = 1 << 30;

type Node =
  | { kind: "file"; name: string; file: File | null; entry: FileSystemFileEntry | null; size: number; mtime: number | null }
  | { kind: "dir"; name: string; entry: FileSystemDirectoryEntry | null; children: Map<string, Node> | null };

const MAX_PATH_DEPTH = 64;
const MAX_DOWNLOAD_ENTRIES = 10_000;

export function validName(n: string): boolean {
  return n !== "" && n !== "." && n !== ".." && !/[/\\\0:\u0000-\u001f\u007f]/.test(n);
}

function sanitizePath(parts: string[]): string[] {
  if (!Array.isArray(parts) || parts.length === 0 || parts.length > MAX_PATH_DEPTH) throw "invalid";
  for (const seg of parts) {
    if (typeof seg !== "string" || !validName(seg)) throw "invalid";
  }
  return parts;
}

function fileOf(entry: FileSystemFileEntry): Promise<File> {
  return new Promise((resolve, reject) => entry.file(resolve, reject));
}

async function readDir(dir: FileSystemDirectoryEntry): Promise<FileSystemEntry[]> {
  const reader = dir.createReader();
  const out: FileSystemEntry[] = [];
  for (;;) {
    const batch = await new Promise<FileSystemEntry[]>((resolve, reject) => reader.readEntries(resolve, reject));
    if (batch.length === 0) return out;
    out.push(...batch);
  }
}

function entryOf(n: Node): FileEntry {
  return n.kind === "file"
    ? { path: [n.name], kind: "file", size: n.size, mtime: n.mtime }
    : { path: [n.name], kind: "dir", size: 0, mtime: null };
}

export class LocalFiles {
  private readonly roots: Map<string, Node>;

  private constructor(roots: Map<string, Node>) {
    this.roots = roots;
  }

  static fromDataTransfer(dt: DataTransfer | null): LocalFiles | null {
    if (!dt) return null;
    const roots = new Map<string, Node>();
    for (const item of Array.from(dt.items)) {
      if (item.kind !== "file") continue;
      const entry = item.webkitGetAsEntry?.() ?? null;
      if (entry?.isDirectory) {
        if (validName(entry.name) && !roots.has(entry.name)) {
          roots.set(entry.name, { kind: "dir", name: entry.name, entry: entry as FileSystemDirectoryEntry, children: null });
        }
        continue;
      }
      const file = item.getAsFile();
      if (file && validName(file.name) && !roots.has(file.name)) {
        roots.set(file.name, { kind: "file", name: file.name, file, entry: null, size: file.size, mtime: file.lastModified });
      }
    }
    return roots.size > 0 ? new LocalFiles(roots) : null;
  }

  static fromFileList(files: FileList | null): LocalFiles | null {
    if (!files?.length) return null;
    const roots = new Map<string, Node>();
    for (const file of Array.from(files)) {
      const relative = (file as File & { webkitRelativePath?: string }).webkitRelativePath;
      const parts = (relative || file.name).split(/[\\/]/).filter(Boolean);
      if (!parts.length || parts.some((part) => !validName(part))) continue;
      let parent = roots;
      let invalidParent = false;
      for (const part of parts.slice(0, -1)) {
        let node = parent.get(part);
        if (!node) {
          node = { kind: "dir", name: part, entry: null, children: new Map() };
          parent.set(part, node);
        }
        if (node.kind !== "dir") { invalidParent = true; break; }
        node.children ??= new Map();
        parent = node.children;
      }
      if (invalidParent) continue;
      const name = parts[parts.length - 1];
      if (!parent.has(name)) parent.set(name, { kind: "file", name, file, entry: null, size: file.size, mtime: file.lastModified });
    }
    return roots.size > 0 ? new LocalFiles(roots) : null;
  }

  async selection(path: string[], names: string[]): Promise<LocalFiles> {
    const selected = new Map<string, Node>();
    for (const name of names) {
      const node = await this.node([...path, name]);
      if (!node) throw "notFound";
      selected.set(name, node);
    }
    return new LocalFiles(selected);
  }

  excluding(names: Iterable<string>): LocalFiles | null {
    const roots = new Map(this.roots);
    for (const name of names) roots.delete(name);
    return roots.size ? new LocalFiles(roots) : null;
  }

  items(): FileEntry[] {
    return [...this.roots.values()].map(entryOf);
  }

  has(name: string): boolean {
    return this.roots.has(name);
  }

  private async node(path: string[]): Promise<Node | null> {
    let n = this.roots.get(path[0] ?? "") ?? null;
    for (const part of path.slice(1)) {
      if (!n || n.kind !== "dir") return null;
      n = (await this.children(n)).get(part) ?? null;
    }
    return n;
  }

  private async children(dir: Extract<Node, { kind: "dir" }>): Promise<Map<string, Node>> {
    if (dir.children) return dir.children;
    const map = new Map<string, Node>();
    if (!dir.entry) return map;
    for (const e of await readDir(dir.entry)) {
      if (!validName(e.name)) continue;
      if (e.isDirectory) {
        map.set(e.name, { kind: "dir", name: e.name, entry: e as FileSystemDirectoryEntry, children: null });
      } else if (e.isFile) {
        const file = await fileOf(e as FileSystemFileEntry).catch(() => null);
        if (file) map.set(e.name, { kind: "file", name: e.name, file, entry: e as FileSystemFileEntry, size: file.size, mtime: file.lastModified });
      }
    }
    dir.children = map;
    return map;
  }

  async list(path: string[]): Promise<FileEntry[]> {
    const n = await this.node(path);
    if (!n || n.kind !== "dir") throw "notFound";
    return [...(await this.children(n)).values()].map(entryOf).sort((a, b) => (a.path[0] < b.path[0] ? -1 : 1));
  }

  async read(path: string[], offset: number, len: number): Promise<Uint8Array> {
    const n = await this.node(path);
    if (!n || n.kind !== "file") throw "notFound";
    if (!Number.isSafeInteger(offset) || offset < 0 || !Number.isSafeInteger(len) || len < 0) throw "invalid";
    const file = n.file ?? (n.entry ? await fileOf(n.entry) : null);
    if (!file) throw "notFound";
    if (file.size !== n.size) throw "changed";
    if (offset >= file.size || len === 0) return new Uint8Array(0);
    const clamped = Math.min(len, CHUNK);
    return new Uint8Array(await file.slice(offset, offset + clamped).arrayBuffer());
  }
}

export function isPasteKey(e: KeyboardEvent): boolean {
  return (e.code === "KeyV" && (e.ctrlKey || e.metaKey) && !e.altKey) || (e.code === "Insert" && e.shiftKey);
}

interface Wanted {
  path: string[];
  kind: "file" | "dir";
  size: number;
  mtime: number | null;
}

let nextFile = 1;

async function plan(api: Backend, sid: number, clip: number, items: FileEntry[], checkpoint?: () => Promise<void>): Promise<Wanted[]> {
  const out: Wanted[] = [];
  const seen = new Set<string>();
  const push = (w: Wanted) => {
    if (out.length >= MAX_DOWNLOAD_ENTRIES) throw "tooMany";
    const key = w.path.join("\0");
    if (seen.has(key)) throw "invalid";
    seen.add(key);
    out.push(w);
  };
  for (const item of items) {
    if (item.kind !== "file" && item.kind !== "dir") continue;
    const rootPath = sanitizePath(item.path);
    if (!Number.isSafeInteger(item.size) || item.size < 0) throw "invalid";
    if (item.kind === "file") {
      push({ path: rootPath, kind: "file", size: item.size, mtime: item.mtime });
      continue;
    }
    push({ path: rootPath, kind: "dir", size: 0, mtime: null });
    await checkpoint?.();
    for (const e of await api.remoteList(sid, clip, rootPath, true)) {
      if (e.kind !== "file" && e.kind !== "dir") continue;
      const rel = sanitizePath(e.path);
      if (!Number.isSafeInteger(e.size) || e.size < 0) throw "invalid";
      push({
        path: sanitizePath([...rootPath, ...rel]),
        kind: e.kind,
        size: e.kind === "dir" ? 0 : e.size,
        mtime: e.mtime,
      });
    }
  }
  return out;
}

async function fetchFile(
  api: Backend,
  sid: number,
  clip: number,
  w: Wanted,
  sink: (chunk: Uint8Array) => Promise<void>,
  progress: (n: number) => void,
  checkpoint?: () => Promise<void>,
) {
  const file = nextFile++;
  try {
    let offset = 0;
    while (offset < w.size) {
      await checkpoint?.();
      const need = Math.min(CHUNK, w.size - offset);
      const chunk = await api.remoteRead(sid, clip, file, w.path, w.size, w.mtime, offset, need);
      if (chunk.length === 0) throw "io";
      if (chunk.length > need) throw "changed";
      await checkpoint?.();
      await sink(chunk);
      offset += chunk.length;
      progress(chunk.length);
    }
  } finally {
    api.remoteClose(sid, file);
  }
}

type Picker = {
  showDirectoryPicker?: (o?: { mode?: "readwrite" }) => Promise<FileSystemDirectoryHandle>;
  showSaveFilePicker?: (o?: { suggestedName?: string }) => Promise<FileSystemFileHandle>;
};

export async function download(
  api: Backend,
  sid: number,
  clip: number,
  items: FileEntry[],
  progress: (done: number, total: number) => void,
  checkpoint?: () => Promise<void>,
): Promise<boolean> {
  const wanted = await plan(api, sid, clip, items, checkpoint);
  await checkpoint?.();
  // Keep full paths for reads, but save relative to the directory being viewed.
  const parentDepth = (items[0]?.path.length ?? 1) - 1;
  const total = wanted.reduce((n, w) => n + w.size, 0);
  let done = 0;
  const step = (n: number) => progress((done += n), total);
  progress(0, total);
  const picker = window as unknown as Picker;
  const single = wanted.length === 1 && wanted[0].kind === "file" ? wanted[0] : null;
  const writeHandle = async (handle: FileSystemFileHandle, want: Wanted) => {
    const w = await handle.createWritable();
    try {
      await fetchFile(api, sid, clip, want, (c) => w.write(c as unknown as BufferSource), step, checkpoint);
      await checkpoint?.();
      await w.close();
    } catch (e) {
      await w.abort().catch(() => {});
      throw e;
    }
  };
  let pickedFile: FileSystemFileHandle | null = null;
  let pickedDir: FileSystemDirectoryHandle | null = null;
  if (single && picker.showSaveFilePicker) {
    try {
      pickedFile = await picker.showSaveFilePicker({ suggestedName: single.path[single.path.length - 1] });
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return false;
      if (e instanceof DOMException && (e.name === "SecurityError" || e.name === "NotAllowedError")) {
        pickedFile = null;
      } else {
        throw e;
      }
    }
  } else if (!single && picker.showDirectoryPicker) {
    try {
      pickedDir = await picker.showDirectoryPicker({ mode: "readwrite" });
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return false;
      if (e instanceof DOMException && (e.name === "SecurityError" || e.name === "NotAllowedError")) {
        pickedDir = null;
      } else {
        throw e;
      }
    }
  }
  await checkpoint?.();
  if (pickedFile && single) {
    await writeHandle(pickedFile, single);
    return true;
  }
  if (pickedDir) {
    for (const want of wanted) {
      await checkpoint?.();
      let dir = pickedDir;
      for (const part of want.path.slice(parentDepth, -1)) dir = await dir.getDirectoryHandle(part, { create: true });
      const name = want.path[want.path.length - 1];
      if (want.kind === "dir") await dir.getDirectoryHandle(name, { create: true });
      else await writeHandle(await dir.getFileHandle(name, { create: true }), want);
    }
    return true;
  }
  if (total > MAX_IN_MEMORY) throw "tooLarge";
  if (single) {
    const parts: Uint8Array[] = [];
    await fetchFile(api, sid, clip, single, async (c) => void parts.push(c), step, checkpoint);
    save(new Blob(parts as BlobPart[]), single.path[single.path.length - 1]);
    return true;
  }
  const zip = new ZipWriter();
  for (const want of wanted) {
    await checkpoint?.();
    const name = want.path.slice(parentDepth).join("/");
    if (want.kind === "dir") {
      zip.dir(name);
      continue;
    }
    const parts: Uint8Array[] = [];
    await fetchFile(api, sid, clip, want, async (c) => void parts.push(c), step, checkpoint);
    zip.file(name, parts, want.mtime);
  }
  const rawFirst = items[0]?.path.at(-1) ?? "";
  const first = validName(rawFirst) ? rawFirst : "airhand-plus-files";
  save(zip.finish(), `${items.length === 1 && validName(rawFirst) ? first : "airhand-plus-files"}.zip`);
  return true;
}

function save(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

export function crc32(parts: Uint8Array[]): number {
  let c = 0xffffffff;
  for (const p of parts) for (let i = 0; i < p.length; i++) c = CRC_TABLE[(c ^ p[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function dosTime(ms: number | null): [number, number] {
  const raw = ms !== null && Number.isFinite(ms) ? new Date(ms) : new Date();
  const d = Number.isNaN(raw.getTime()) ? new Date() : raw;
  const year = Math.min(2107, Math.max(1980, d.getFullYear()));
  const time = (d.getHours() << 11) | (d.getMinutes() << 5) | (d.getSeconds() >> 1);
  const date = ((year - 1980) << 9) | ((d.getMonth() + 1) << 5) | d.getDate();
  return [time, date];
}

export class ZipWriter {
  private parts: BlobPart[] = [];
  private central: Uint8Array[] = [];
  private offset = 0;
  private count = 0;

  dir(name: string) {
    this.entry(`${name}/`, [], null, 0x10);
  }

  file(name: string, data: Uint8Array[], mtime: number | null) {
    this.entry(name, data, mtime, 0);
  }

  private entry(name: string, data: Uint8Array[], mtime: number | null, attrs: number) {
    if (this.count >= 0xffff) throw "tooMany";
    const nameBytes = new TextEncoder().encode(name);
    if (nameBytes.length > 0xffff) throw "invalid";
    const size = data.reduce((n, p) => n + p.length, 0);
    if (size > 0xffffffff || this.offset + 30 + nameBytes.length + size > 0xffffffff) throw "tooLarge";
    const crc = crc32(data);
    const [time, date] = dosTime(mtime);
    const local = new DataView(new ArrayBuffer(30));
    local.setUint32(0, 0x04034b50, true);
    local.setUint16(4, 20, true);
    local.setUint16(6, 0x0800, true);
    local.setUint16(10, time, true);
    local.setUint16(12, date, true);
    local.setUint32(14, crc, true);
    local.setUint32(18, size, true);
    local.setUint32(22, size, true);
    local.setUint16(26, nameBytes.length, true);
    this.parts.push(local.buffer, nameBytes as BlobPart, ...(data as BlobPart[]));
    const cd = new DataView(new ArrayBuffer(46));
    cd.setUint32(0, 0x02014b50, true);
    cd.setUint16(4, 20, true);
    cd.setUint16(6, 20, true);
    new Uint8Array(cd.buffer, 8, 22).set(new Uint8Array(local.buffer, 6, 22));
    cd.setUint32(38, attrs, true);
    cd.setUint32(42, this.offset, true);
    this.central.push(new Uint8Array(cd.buffer), nameBytes);
    this.offset += 30 + nameBytes.length + size;
    this.count++;
  }

  finish(): Blob {
    const cdSize = this.central.reduce((n, p) => n + p.length, 0);
    if (cdSize > 0xffffffff || this.offset > 0xffffffff) throw "tooLarge";
    const end = new DataView(new ArrayBuffer(22));
    end.setUint32(0, 0x06054b50, true);
    end.setUint16(8, this.count, true);
    end.setUint16(10, this.count, true);
    end.setUint32(12, cdSize, true);
    end.setUint32(16, this.offset, true);
    return new Blob([...this.parts, ...(this.central as BlobPart[]), end.buffer], { type: "application/zip" });
  }
}
