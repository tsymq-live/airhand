import { JitterBuffer, type JitterStats } from "./jitter";

declare const sampleRate: number;
declare const currentTime: number;
declare function registerProcessor(name: string, ctor: unknown): void;
declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}

export type PlayerMessage =
  | { type: "pcm"; planes: Float32Array[]; start: boolean; hostUs: number }
  | { type: "extra"; ms: number }
  | { type: "unsupported" }
  | { type: "reset" };

export type ControlMessage = { type: "port"; port: MessagePort } | { type: "close" };

export type WorkletMessage =
  | { type: "unsupported" }
  | ({ type: "stats" } & JitterStats)
  | { type: "clock"; ctxTime: number; hostUs: number; appliedMs: number };

interface Options {
  processorOptions?: { inputRate?: number };
}

const CLOCK_INTERVAL = 0.1;

class AirhandAudio extends AudioWorkletProcessor {
  private readonly jb: JitterBuffer;
  private player: MessagePort | null = null;
  private alive = true;
  private sinceStats = 0;
  private sinceClock = Infinity;

  constructor(options: Options) {
    super();
    this.jb = new JitterBuffer(options.processorOptions?.inputRate ?? 48000, sampleRate, 2);
    this.port.onmessage = (e: MessageEvent<ControlMessage>) => {
      const m = e.data;
      this.player?.close();
      this.player = null;
      if (m.type === "close") {
        this.alive = false;
        return;
      }
      this.player = m.port;
      m.port.onmessage = (e: MessageEvent<PlayerMessage>) => {
        const m = e.data;
        if (m.type === "pcm") this.jb.push(m.planes, m.start, m.hostUs, currentTime * 1000);
        else if (m.type === "extra") this.jb.setExtraMs(m.ms);
        else if (m.type === "unsupported") this.post(m);
        else this.jb.reset();
      };
    };
  }

  process(_inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    const out = outputs[0];
    if (out && out.length > 0) {
      const n = out[0].length;
      const clock = this.jb.clock();
      this.jb.pull(out, n);
      this.sinceClock += n / sampleRate;
      if (clock && this.sinceClock >= CLOCK_INTERVAL) {
        this.sinceClock = 0;
        this.post({ type: "clock", ctxTime: currentTime, hostUs: clock.hostUs, appliedMs: clock.appliedMs });
      }
      this.sinceStats += n;
      if (this.sinceStats >= sampleRate) {
        this.sinceStats = 0;
        this.post({ type: "stats", ...this.jb.stats() });
      }
    }
    return this.alive;
  }

  private post(m: WorkletMessage) {
    this.port.postMessage(m);
  }
}

registerProcessor("airhand-audio", AirhandAudio);
