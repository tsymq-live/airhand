import { api, type FileEntry } from "./api";
import { type LocalFiles, validName } from "./files";

export class DiskTransfer {
  paused = false;
  cancelled = false;
  private async checkpoint() {
    while (this.paused && !this.cancelled) await wait();
    if (this.cancelled) throw new DOMException("Cancelled", "AbortError");
  }

  async run(
    sid: number,
    inbound: boolean,
    source: string[],
    destination: string[],
    selected: FileEntry[],
    picked: LocalFiles | null,
    progress: (done: number, total: number) => void,
    forwardFrom?: number,
  ) {
    if (forwardFrom !== undefined && (inbound || picked || forwardFrom === sid)) throw "invalid";
    const origin = forwardFrom ?? sid;
    const remote = inbound || forwardFrom !== undefined;
    const plan: { entry: FileEntry; relative: string[] }[] = [];
    let total = 0,
      done = 0;
    const collect = async (rows: FileEntry[], parent: string[]) => {
      for (const entry of rows) {
        const name = entry.path[0];
        if (
          entry.kind === "link" ||
          entry.path.length !== 1 ||
          !validName(name) ||
          !Number.isSafeInteger(entry.size) ||
          entry.size < 0
        )
          throw "invalid";
        const relative = [...parent, name];
        if (plan.length >= 10000 || Math.max(source.length, destination.length) + relative.length > 64)
          throw "tooMany";
        plan.push({ entry, relative });
        if (entry.kind === "dir") {
          await this.checkpoint();
          const path = [...source, ...relative];
          const children = picked
            ? await picked.list(path)
            : (await api.disk(origin, remote, { op: "list", path })).entries;
          await collect(children, relative);
        } else total += entry.size;
      }
    };
    await collect(selected, []);
    progress(0, total);
    for (const { entry, relative } of plan) {
      await this.checkpoint();
      const path = [...destination, ...relative];
      if (entry.kind === "dir") {
        await api.disk(sid, !inbound, { op: "mkdir", path });
        continue;
      }
      const src = [...source, ...relative];
      const sourceClip = picked
        ? await api.preparePicked(sid, await picked.selection(src.slice(0, -1), [entry.path[0]]))
        : (await api.disk(origin, remote, { op: "prepare", path: src, expected: entry })).clip;
      let clip = sourceClip, clipPrepared = false;
      let receiving = false;
      try {
        await this.checkpoint();
        if (forwardFrom !== undefined) {
          clip = await api.prepareForward(sid, origin, sourceClip, entry);
          clipPrepared = true;
        }
        await this.checkpoint();
        receiving = true;
        let reply = await api.disk(sid, !inbound, { op: "receive", path, entry, clip });
        let paused = false;
        while (!reply.finished) {
          if (this.cancelled) throw new DOMException("Cancelled", "AbortError");
          progress(done + reply.bytes, total);
          await wait();
          if (this.cancelled) throw new DOMException("Cancelled", "AbortError");
          const changed = paused !== this.paused;
          paused = this.paused;
          reply = await api.disk(sid, !inbound, changed ? { op: "pause", clip, paused } : { op: "status", clip });
        }
        if (reply.bytes !== entry.size) throw "changed";
        receiving = false;
        done += entry.size;
        progress(done, total);
      } finally {
        if (receiving) await api.disk(sid, !inbound, { op: "cancel", clip }).catch(() => {});
        if (forwardFrom !== undefined && clipPrepared) await api.disk(sid, false, { op: "release", clip }).catch(() => {});
        await api.disk(origin, remote, { op: "release", clip: sourceClip }).catch(() => {});
      }
    }
  }
}
const wait = () => new Promise<void>((resolve) => setTimeout(resolve, 200));
