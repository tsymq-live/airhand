export const ACK_INTERVAL_MS = 8;

export function ackMessage(sid: number, seq: number, stream = 0): ArrayBuffer {
  const buf = new ArrayBuffer(10);
  const dv = new DataView(buf);
  dv.setUint8(0, 1);
  dv.setUint32(1, sid, true);
  dv.setUint32(5, seq, true);
  dv.setUint8(9, stream);
  return buf;
}

type Clock = { now(): number; setTimeout(fn: () => void, ms: number): unknown; clearTimeout(t: unknown): void };

const realClock: Clock = {
  now: () => performance.now(),
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (t) => clearTimeout(t as ReturnType<typeof setTimeout>),
};

export class AckCoalescer {
  private latest: number | null = null;
  private last = -Infinity;
  private timer: unknown = null;
  private readonly send: (seq: number) => void;
  private readonly clock: Clock;

  constructor(send: (seq: number) => void, clock: Clock = realClock) {
    this.send = send;
    this.clock = clock;
  }

  push(seq: number) {
    this.latest = seq;
    if (this.timer !== null) return;
    const wait = this.last + ACK_INTERVAL_MS - this.clock.now();
    if (wait <= 0) {
      this.flush();
    } else {
      this.timer = this.clock.setTimeout(() => {
        this.timer = null;
        this.flush();
      }, wait);
    }
  }

  dispose() {
    if (this.timer !== null) this.clock.clearTimeout(this.timer);
    this.timer = null;
    this.latest = null;
  }

  private flush() {
    const seq = this.latest;
    if (seq === null) return;
    this.latest = null;
    this.last = this.clock.now();
    this.send(seq);
  }
}
