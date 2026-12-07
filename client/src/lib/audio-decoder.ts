import type { PlayerMessage } from "./audio-worklet";

export const SAMPLE_RATE = 48000;
export const CHANNELS = 2;
const FRAME_SAMPLES = 960;
export const OPUS: AudioDecoderConfig = { codec: "opus", sampleRate: SAMPLE_RATE, numberOfChannels: CHANNELS };

export class AudioStream {
  private port: MessagePort | null = null;
  private decoder: AudioDecoder | null = null;
  private extraMs = 0;
  private inflight: { ts: number; hostUs: number; start: boolean }[] = [];

  setPort(port: MessagePort | null) {
    this.closeDecoder();
    this.port?.close();
    this.port = port;
    if (this.extraMs > 0) this.post({ type: "extra", ms: this.extraMs });
  }

  setExtraDelay(ms: number) {
    this.extraMs = ms;
    this.post({ type: "extra", ms });
  }

  reset() {
    this.closeDecoder();
    this.post({ type: "reset" });
  }

  push(start: boolean, hostUs: number, data: Uint8Array) {
    if (!this.port) return;
    if (!this.decoder || this.decoder.state === "closed") this.openDecoder();
    const dec = this.decoder;
    if (!dec || dec.decodeQueueSize > 25) {
      this.closeDecoder();
      return;
    }
    const ts = hostUs;
    this.inflight.push({ ts, hostUs, start });
    while (this.inflight.length > 64) this.inflight.shift();
    try {
      dec.decode(new EncodedAudioChunk({ type: "key", timestamp: ts, data }));
    } catch {
      this.closeDecoder();
    }
  }

  private post(m: PlayerMessage, transfer: Transferable[] = []) {
    this.port?.postMessage(m, transfer);
  }

  private openDecoder() {
    const decoder = new AudioDecoder({
      output: (d) => this.output(decoder, d),
      error: (e) => {
        console.warn("audio decoder error", e);
        if (this.decoder === decoder) this.closeDecoder();
      },
    });
    try {
      decoder.configure(OPUS);
      this.decoder = decoder;
    } catch (e) {
      if (decoder.state !== "closed") decoder.close();
      console.warn("can't configure the audio decoder", e);
    }
  }

  private closeDecoder() {
    if (this.decoder && this.decoder.state !== "closed") this.decoder.close();
    this.decoder = null;
    this.inflight = [];
  }

  private output(decoder: AudioDecoder, d: AudioData) {
    try {
      if (this.decoder !== decoder || !this.port) return;
      const idx = this.inflight.findIndex((x) => x.ts === d.timestamp);
      const info = idx >= 0 ? this.inflight.splice(0, idx + 1)[idx] : { hostUs: d.timestamp, start: false };
      const n = d.numberOfFrames;
      const planes: Float32Array[] = [];
      for (let c = 0; c < Math.min(d.numberOfChannels, CHANNELS); c++) {
        const p = new Float32Array(n);
        d.copyTo(p, { planeIndex: c, format: "f32-planar" });
        planes.push(p);
      }
      const hostUs = info.hostUs + (Math.max(0, FRAME_SAMPLES - n) / SAMPLE_RATE) * 1e6;
      this.post({ type: "pcm", planes, start: info.start, hostUs }, planes.map((p) => p.buffer));
    } finally {
      d.close();
    }
  }
}
