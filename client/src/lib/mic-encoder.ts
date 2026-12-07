import { audioPacket } from "./media";

export const MIC_RATE = 48000;
export const MIC_FRAME = 960;

export const MIC_CONFIG: AudioEncoderConfig = {
  codec: "opus",
  sampleRate: MIC_RATE,
  numberOfChannels: 1,
  bitrate: 32_000,
  opus: { frameDuration: 20_000 },
};

const MAX_OPUS = 900;
const MAX_QUEUE = 10;

export class MicEncoder {
  private port: MessagePort | null = null;
  private encoder: AudioEncoder | null = null;
  private seq = 0;
  private first = true;
  private base = 0;
  private frames = 0;
  private readonly out: (packet: Uint8Array) => void;

  constructor(out: (packet: Uint8Array) => void) {
    this.out = out;
  }

  setPort(port: MessagePort | null) {
    this.closeEncoder();
    this.port?.close();
    this.port = port;
    if (port) port.onmessage = (e: MessageEvent<Float32Array<ArrayBuffer>>) => this.push(e.data);
  }

  private push(pcm: Float32Array<ArrayBuffer>) {
    if (pcm.length === 0) return;
    if (!this.encoder || this.encoder.state === "closed") this.openEncoder();
    const enc = this.encoder;
    if (!enc) return;
    if (enc.encodeQueueSize > MAX_QUEUE) {
      this.closeEncoder();
      return;
    }
    const timestamp = this.base + Math.round((this.frames * 1e6) / MIC_RATE);
    this.frames += pcm.length;
    const data = new AudioData({
      format: "f32-planar",
      sampleRate: MIC_RATE,
      numberOfChannels: 1,
      numberOfFrames: pcm.length,
      timestamp,
      data: pcm,
    });
    try {
      enc.encode(data);
    } catch {
      this.closeEncoder();
    } finally {
      data.close();
    }
  }

  private openEncoder() {
    const encoder = new AudioEncoder({
      output: (chunk) => this.output(encoder, chunk),
      error: (e) => {
        console.warn("microphone encoder error", e);
        if (this.encoder === encoder) this.closeEncoder();
      },
    });
    try {
      encoder.configure(MIC_CONFIG);
    } catch (e) {
      if (encoder.state !== "closed") encoder.close();
      console.warn("can't configure the microphone encoder", e);
      return;
    }
    this.encoder = encoder;
    this.first = true;
    this.frames = 0;
    this.base = Math.round((performance.timeOrigin + performance.now()) * 1000);
  }

  private closeEncoder() {
    if (this.encoder && this.encoder.state !== "closed") this.encoder.close();
    this.encoder = null;
  }

  private output(encoder: AudioEncoder, chunk: EncodedAudioChunk) {
    if (this.encoder !== encoder || chunk.byteLength > MAX_OPUS) return;
    const opus = new Uint8Array(chunk.byteLength);
    chunk.copyTo(opus);
    this.seq = (this.seq + 1) >>> 0;
    this.out(audioPacket({ seq: this.seq, start: this.first, captureUs: chunk.timestamp }, opus));
    this.first = false;
  }
}
