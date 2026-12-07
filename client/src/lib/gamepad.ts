import type { InputEvent } from "./api";

export const MAX_PADS = 4;
const POLL_MS = 4;
export const STICK_STEP = 64;
const RUMBLE_MS = 5000;
const RUMBLE_REFRESH_MS = 4000;

export const BUTTONS = {
  dpadUp: 0x0001,
  dpadDown: 0x0002,
  dpadLeft: 0x0004,
  dpadRight: 0x0008,
  start: 0x0010,
  back: 0x0020,
  leftThumb: 0x0040,
  rightThumb: 0x0080,
  leftShoulder: 0x0100,
  rightShoulder: 0x0200,
  guide: 0x0400,
  a: 0x1000,
  b: 0x2000,
  x: 0x4000,
  y: 0x8000,
} as const;

const STANDARD: (number | null)[] = [
  BUTTONS.a, BUTTONS.b, BUTTONS.x, BUTTONS.y,
  BUTTONS.leftShoulder, BUTTONS.rightShoulder,
  null, null,
  BUTTONS.back, BUTTONS.start,
  BUTTONS.leftThumb, BUTTONS.rightThumb,
  BUTTONS.dpadUp, BUTTONS.dpadDown, BUTTONS.dpadLeft, BUTTONS.dpadRight,
  BUTTONS.guide,
];

export interface PadState {
  buttons: number;
  leftTrigger: number;
  rightTrigger: number;
  leftX: number;
  leftY: number;
  rightX: number;
  rightY: number;
}

const REST: PadState = { buttons: 0, leftTrigger: 0, rightTrigger: 0, leftX: 0, leftY: 0, rightX: 0, rightY: 0 };

const atRest = (s: PadState) => (Object.keys(REST) as (keyof PadState)[]).every((k) => s[k] === 0);

type ButtonLike = Pick<GamepadButton, "pressed" | "value">;

function stick(v: number | undefined): number {
  const x = Math.max(-1, Math.min(1, Number.isFinite(v) ? (v as number) : 0));
  return Math.round(x < 0 ? x * 32768 : x * 32767) || 0;
}

function trigger(b: ButtonLike | undefined): number {
  if (!b) return 0;
  const v = Number.isFinite(b.value) && b.value > 0 ? b.value : b.pressed ? 1 : 0;
  return Math.round(Math.max(0, Math.min(1, v)) * 255);
}

export function readPad(gp: { buttons: readonly ButtonLike[]; axes: readonly number[] }): PadState {
  let buttons = 0;
  STANDARD.forEach((bit, i) => {
    if (bit !== null && gp.buttons[i]?.pressed) buttons |= bit;
  });
  return {
    buttons,
    leftTrigger: trigger(gp.buttons[6]),
    rightTrigger: trigger(gp.buttons[7]),
    leftX: stick(gp.axes[0]),
    leftY: stick(-(gp.axes[1] ?? 0)),
    rightX: stick(gp.axes[2]),
    rightY: stick(-(gp.axes[3] ?? 0)),
  };
}

const AXES = ["leftX", "leftY", "rightX", "rightY"] as const;

export function changed(prev: PadState | null, next: PadState): boolean {
  if (!prev) return true;
  if (prev.buttons !== next.buttons || prev.leftTrigger !== next.leftTrigger || prev.rightTrigger !== next.rightTrigger) {
    return true;
  }
  return AXES.some((k) => Math.abs(prev[k] - next[k]) >= STICK_STEP || ((prev[k] === 0) !== (next[k] === 0)));
}

export function padEvent(pad: number, s: PadState): InputEvent {
  const e: InputEvent & { type: "gamepad" } = { type: "gamepad", pad };
  if (s.buttons) e.buttons = s.buttons;
  if (s.leftTrigger) e.leftTrigger = s.leftTrigger;
  if (s.rightTrigger) e.rightTrigger = s.rightTrigger;
  for (const k of AXES) if (s[k]) e[k] = s[k];
  return e;
}

export interface GamepadTarget {
  gamepadInput(events: InputEvent[], urgent: boolean): void;
}

export interface LocalPad {
  pad: number;
  name: string;
  rumble: boolean;
}

export interface Source {
  getGamepads(): readonly (Gamepad | null)[];
}

type Actuator = {
  playEffect?: (type: string, params: Record<string, number>) => Promise<unknown>;
  reset?: () => Promise<unknown>;
};

export class GamepadHub {
  private readonly source: Source | null;
  private target: GamepadTarget | null = null;
  private readonly slots: (number | null)[] = Array(MAX_PADS).fill(null);
  private readonly sent: (PadState | null)[] = Array(MAX_PADS).fill(null);
  private readonly rumbles: ({ large: number; small: number; at: number } | null)[] = Array(MAX_PADS).fill(null);
  private timer: ReturnType<typeof setInterval> | undefined;
  private readonly listeners = new Set<() => void>();
  version = 0;

  constructor(source: Source | null = browserGamepads()) {
    this.source = source;
    if (typeof window !== "undefined" && source) {
      const onChange = () => (this.target ? this.poll() : this.scan());
      window.addEventListener("gamepadconnected", onChange);
      window.addEventListener("gamepaddisconnected", onChange);
    }
    if (typeof document !== "undefined" && source) {
      document.addEventListener("visibilitychange", () => {
        if (document.visibilityState === "hidden") this.onHidden();
      });
    }
  }

  get pads(): LocalPad[] {
    const out: LocalPad[] = [];
    const all = this.gamepads();
    this.slots.forEach((index, pad) => {
      const gp = index === null ? undefined : all.find((g) => g.index === index);
      if (gp) out.push({ pad, name: gp.id, rumble: !!this.actuator(gp)?.playEffect });
    });
    return out;
  }

  subscribe = (fn: () => void) => {
    this.listeners.add(fn);
    return () => void this.listeners.delete(fn);
  };
  getVersion = () => this.version;

  claim(t: GamepadTarget) {
    if (this.target === t) return;
    if (this.target) this.release(this.target);
    this.stopRumble();
    this.target = t;
    this.sent.fill(null);
    this.scan();
    const removed: InputEvent[] = [];
    this.slots.forEach((index, pad) => {
      if (index === null) removed.push({ type: "gamepadRemoved", pad });
    });
    if (removed.length) t.gamepadInput(removed, true);
    this.poll();
    this.syncTimer();
  }

  release(t: GamepadTarget) {
    if (this.target !== t) return;
    const rest: InputEvent[] = [];
    this.sent.forEach((s, pad) => {
      if (s && !atRest(s)) rest.push(padEvent(pad, REST));
    });
    if (rest.length) t.gamepadInput(rest, true);
    this.stopRumble();
    this.target = null;
    this.syncTimer();
  }

  private syncTimer() {
    const want = this.target !== null && this.source !== null && this.slots.some((s) => s !== null);
    if (want && this.timer === undefined) {
      this.timer = setInterval(() => this.poll(), POLL_MS);
      (this.timer as { unref?: () => void }).unref?.();
    } else if (!want && this.timer !== undefined) {
      clearInterval(this.timer);
      this.timer = undefined;
    }
  }

  resync(t: GamepadTarget) {
    if (this.target !== t) return;
    this.slots.forEach((index, pad) => {
      if (index !== null) this.sent[pad] = null;
    });
  }

  rumble(from: GamepadTarget, pad: number, large: number, small: number) {
    if (from !== this.target || pad < 0 || pad >= MAX_PADS) return;
    this.rumbles[pad] = large || small ? { large, small, at: -Infinity } : null;
    this.applyRumble(pad, performance.now());
  }

  private onHidden() {
    if (!this.target) return;
    const rest: InputEvent[] = [];
    this.sent.forEach((s, pad) => {
      if (s && !atRest(s)) rest.push(padEvent(pad, REST));
      this.sent[pad] = null;
    });
    if (rest.length) this.target.gamepadInput(rest, true);
    this.stopRumble();
  }

  poll() {
    if (!this.target) return;
    if (typeof document !== "undefined" && document.visibilityState === "hidden") {
      this.onHidden();
      return;
    }
    const all = this.gamepads();
    const events: InputEvent[] = [];
    let urgent = false;
    this.scan(all);
    this.slots.forEach((index, pad) => {
      if (index === null && this.sent[pad]) {
        this.sent[pad] = null;
        this.rumbles[pad] = null;
        events.push({ type: "gamepadRemoved", pad });
        urgent = true;
      }
    });
    const now = performance.now();
    this.slots.forEach((index, pad) => {
      const gp = index === null ? undefined : all.find((g) => g.index === index);
      if (!gp) return;
      const state = readPad(gp);
      const prev = this.sent[pad];
      if (changed(prev, state)) {
        if (!prev || prev.buttons !== state.buttons) urgent = true;
        this.sent[pad] = state;
        events.push(padEvent(pad, state));
      }
      const r = this.rumbles[pad];
      if (r && now - r.at >= RUMBLE_REFRESH_MS) this.applyRumble(pad, now);
    });
    if (events.length) this.target.gamepadInput(events, urgent);
  }

  private gamepads(): Gamepad[] {
    let list: readonly (Gamepad | null)[] = [];
    try {
      list = this.source?.getGamepads() ?? [];
    } catch {
    }
    return list.filter((g): g is Gamepad => !!g && g.connected !== false);
  }

  private scan(all = this.gamepads()): boolean {
    let changedAny = false;
    this.slots.forEach((index, pad) => {
      if (index !== null && !all.some((g) => g.index === index)) {
        this.slots[pad] = null;
        changedAny = true;
      }
    });
    for (const gp of all) {
      if (this.slots.includes(gp.index)) continue;
      const free = this.slots.indexOf(null);
      if (free < 0) break;
      this.slots[free] = gp.index;
      changedAny = true;
    }
    if (changedAny) {
      this.version++;
      for (const l of this.listeners) l();
      this.syncTimer();
    }
    return changedAny;
  }

  private actuator(gp: Gamepad): Actuator | null {
    return ((gp as unknown as { vibrationActuator?: Actuator | null }).vibrationActuator ?? null);
  }

  private applyRumble(pad: number, now: number) {
    const index = this.slots[pad];
    const gp = index === null ? undefined : this.gamepads().find((g) => g.index === index);
    const act = gp && this.actuator(gp);
    if (!act?.playEffect) return;
    const r = this.rumbles[pad];
    if (!r) {
      void (act.reset?.() ?? act.playEffect("dual-rumble", { duration: 0, strongMagnitude: 0, weakMagnitude: 0 })).catch(() => {});
      return;
    }
    r.at = now;
    void act
      .playEffect("dual-rumble", { startDelay: 0, duration: RUMBLE_MS, strongMagnitude: r.large / 255, weakMagnitude: r.small / 255 })
      .catch(() => {});
  }

  private stopRumble() {
    this.rumbles.forEach((r, pad) => {
      if (!r) return;
      this.rumbles[pad] = null;
      this.applyRumble(pad, 0);
    });
  }
}

function browserGamepads(): Source | null {
  if (typeof navigator === "undefined") return null;
  const nav = navigator as Partial<Source>;
  return typeof nav.getGamepads === "function" ? (navigator as Source) : null;
}

export const gamepads = new GamepadHub();
