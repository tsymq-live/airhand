import type { ControlMessage, WorkletMessage } from "./audio-worklet";
import workletUrl from "./audio-worklet?worker&url";
import { CHANNELS, OPUS, SAMPLE_RATE } from "./audio-decoder";
import type { JitterStats } from "./jitter";

let shared: { ctx: AudioContext; ready: Promise<void> } | null = null;

function audioContext() {
  if (shared) return shared;
  let ctx: AudioContext;
  try {
    ctx = new AudioContext({ latencyHint: "interactive", sampleRate: SAMPLE_RATE });
  } catch {
    ctx = new AudioContext({ latencyHint: "interactive" });
  }
  const ready = ctx.audioWorklet.addModule(workletUrl).catch((e) => {
    if (shared?.ctx === ctx) {
      shared = null;
      window.removeEventListener("pointerdown", resume, { capture: true });
      window.removeEventListener("keydown", resume, { capture: true });
      void ctx.close().catch(() => {});
    }
    throw e;
  });
  const resume = () => {
    if (ctx.state === "suspended") void ctx.resume().catch(() => {});
  };
  window.addEventListener("pointerdown", resume, { capture: true });
  window.addEventListener("keydown", resume, { capture: true });
  resume();
  shared = { ctx, ready };
  return shared;
}

let support: Promise<boolean> | null = null;

export function opusSupported(): Promise<boolean> {
  support ??= (async () => {
    if (typeof AudioDecoder === "undefined") return false;
    try {
      return (await AudioDecoder.isConfigSupported(OPUS)).supported === true;
    } catch {
      return false;
    }
  })();
  return support;
}

export class AudioOutput {
  stats: JitterStats | null = null;
  onUnsupported: (() => void) | null = null;
  onClock: ((hostUs: number, localMs: number, appliedMs: number) => void) | null = null;

  private enabled = false;
  private gen = 0;
  private node: AudioWorkletNode | null = null;
  private ctx: AudioContext | null = null;
  private readonly attach: (port: MessagePort | null) => void;

  constructor(attach: (port: MessagePort | null) => void) {
    this.attach = attach;
  }

  enable() {
    if (this.enabled) return;
    this.enabled = true;
    const gen = ++this.gen;
    void (async () => {
      if (!(await opusSupported())) {
        if (gen === this.gen) {
          this.enabled = false;
          this.onUnsupported?.();
        }
        return;
      }
      const { ctx, ready } = audioContext();
      try {
        await ready;
      } catch (e) {
        if (gen === this.gen) this.enabled = false;
        console.warn("can't load the audio worklet", e);
        return;
      }
      if (gen !== this.gen) return;
      let node: AudioWorkletNode;
      try {
        node = new AudioWorkletNode(ctx, "airhand-audio", {
          numberOfInputs: 0,
          numberOfOutputs: 1,
          outputChannelCount: [CHANNELS],
          processorOptions: { inputRate: SAMPLE_RATE },
        });
      } catch (e) {
        if (gen === this.gen) this.enabled = false;
        console.warn("can't create the audio worklet node", e);
        return;
      }
      node.port.onmessage = (e: MessageEvent<WorkletMessage>) => this.onWorklet(e.data);
      node.connect(ctx.destination);
      this.node = node;
      this.ctx = ctx;
      const pipe = new MessageChannel();
      this.post({ type: "port", port: pipe.port2 }, [pipe.port2]);
      this.attach(pipe.port1);
    })();
  }

  disable() {
    if (!this.enabled) return;
    this.enabled = false;
    this.gen++;
    if (this.node) {
      this.attach(null);
      this.post({ type: "close" });
      this.node.disconnect();
      this.node = null;
    }
    this.stats = null;
  }

  private onWorklet(m: WorkletMessage) {
    if (m.type === "stats") {
      this.stats = m;
    } else if (m.type === "clock" && this.ctx && this.onClock) {
      const ts = this.ctx.getOutputTimestamp();
      if (
        typeof ts.performanceTime !== "number" ||
        !Number.isFinite(ts.performanceTime) ||
        ts.performanceTime <= 0 ||
        typeof ts.contextTime !== "number" ||
        !Number.isFinite(ts.contextTime)
      ) {
        return;
      }
      this.onClock(m.hostUs, ts.performanceTime + (m.ctxTime - ts.contextTime) * 1000, m.appliedMs);
    }
  }

  private post(m: ControlMessage, transfer: Transferable[] = []) {
    this.node?.port.postMessage(m, transfer);
  }
}
