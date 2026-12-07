import { MIC_FRAME, MIC_RATE } from "./mic-encoder";

declare const sampleRate: number;
declare function registerProcessor(name: string, ctor: unknown): void;
declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}

export type MicControl = { port: MessagePort | null };

class AirhandMic extends AudioWorkletProcessor {
  private out: MessagePort | null = null;
  private alive = true;
  private readonly step = sampleRate / MIC_RATE;
  private pos = 1;
  private prev = 0;
  private frame = new Float32Array(MIC_FRAME);
  private n = 0;

  constructor() {
    super();
    this.port.onmessage = (e: MessageEvent<MicControl>) => {
      this.out?.close();
      this.out = e.data.port;
      this.n = 0;
      if (e.data.port === null) this.alive = false;
    };
  }

  process(inputs: Float32Array[][]): boolean {
    const chans = inputs[0];
    if (!this.alive || !this.out || !chans || chans.length === 0) return this.alive;
    const len = chans[0].length;
    for (let i = 0; i < len; i++) {
      let x = 0;
      for (const c of chans) x += c[i];
      x /= chans.length;
      while (this.pos <= 1) {
        this.emit(this.prev + (x - this.prev) * this.pos);
        this.pos += this.step;
      }
      this.pos -= 1;
      this.prev = x;
    }
    return this.alive;
  }

  private emit(v: number) {
    this.frame[this.n++] = v;
    if (this.n < MIC_FRAME) return;
    const full = this.frame;
    this.frame = new Float32Array(MIC_FRAME);
    this.n = 0;
    this.out?.postMessage(full, [full.buffer]);
  }
}

registerProcessor("airhand-mic", AirhandMic);
