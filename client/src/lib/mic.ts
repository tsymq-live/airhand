import workletUrl from "./mic-worklet?worker&url";
import type { MicControl } from "./mic-worklet";

export type MicError = "unsupported" | "denied" | "noDevice" | "failed";

function errorOf(e: unknown): MicError {
  const name = e instanceof DOMException ? e.name : "";
  if (name === "NotAllowedError" || name === "SecurityError") return "denied";
  if (name === "NotFoundError" || name === "OverconstrainedError") return "noDevice";
  return "failed";
}

export class MicCapture {
  onEnded: ((error: MicError) => void) | null = null;

  private gen = 0;
  private stream: MediaStream | null = null;
  private ctx: AudioContext | null = null;
  private node: AudioWorkletNode | null = null;
  private readonly attach: (port: MessagePort | null) => void;

  constructor(attach: (port: MessagePort | null) => void) {
    this.attach = attach;
  }

  get running(): boolean {
    return this.node !== null;
  }

  async start(): Promise<void> {
    if (this.running) return;
    const gen = ++this.gen;
    if (!navigator.mediaDevices?.getUserMedia || typeof AudioWorkletNode === "undefined" || typeof AudioContext === "undefined") {
      throw "unsupported" satisfies MicError;
    }
    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({
        audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 },
      });
    } catch (e) {
      if (gen !== this.gen) return;
      throw errorOf(e);
    }
    if (gen !== this.gen) {
      for (const t of stream.getTracks()) t.stop();
      return;
    }
    let ctx: AudioContext | undefined;
    let node: AudioWorkletNode | null = null;
    try {
      ctx = new AudioContext({ latencyHint: "interactive" });
      await ctx.audioWorklet.addModule(workletUrl);
      if (gen !== this.gen) throw new Error("stopped");
      node = new AudioWorkletNode(ctx, "airhand-mic", {
        numberOfInputs: 1,
        numberOfOutputs: 1,
        outputChannelCount: [1],
      });
      ctx.createMediaStreamSource(stream).connect(node);
      node.connect(ctx.destination);
      const pipe = new MessageChannel();
      node.port.onmessage = (e) => {
        if (gen !== this.gen || e.data.type !== "unsupported") return;
        this.stop();
        this.onEnded?.("unsupported");
      };
      node.port.postMessage({ port: pipe.port2 } satisfies MicControl, [pipe.port2]);
      this.attach(pipe.port1);
      this.stream = stream;
      this.ctx = ctx;
      this.node = node;
      void ctx.resume().catch(() => {});
    } catch (e) {
      node?.disconnect();
      for (const t of stream.getTracks()) t.stop();
      void ctx?.close().catch(() => {});
      if (gen !== this.gen) return;
      console.warn("can't start the microphone", e);
      throw "failed" satisfies MicError;
    }
    const track = stream.getAudioTracks()[0];
    if (track?.readyState === "ended") {
      this.stop();
      this.onEnded?.("noDevice");
      return;
    }
    track?.addEventListener("ended", () => {
      if (gen !== this.gen) return;
      this.stop();
      this.onEnded?.("noDevice");
    });
  }

  stop() {
    this.gen++;
    if (this.node) {
      this.attach(null);
      this.node.port.postMessage({ port: null } satisfies MicControl);
      this.node.disconnect();
      this.node = null;
    }
    void this.ctx?.close().catch(() => {});
    this.ctx = null;
    for (const t of this.stream?.getTracks() ?? []) t.stop();
    this.stream = null;
  }
}
