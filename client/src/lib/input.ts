import type { InputEvent, MouseButton, MouseMode, NativeKeyEvent } from "./api";
import { isPasteKey } from "./files.ts";
import { pageFullscreen } from "./keyboard-lock.ts";
import { LocalIme } from "./local-ime.ts";
import type { HotkeyAction } from "./keyboard-settings.ts";

type Point = Pick<MouseEvent, "clientX" | "clientY">;

const IS_MAC = typeof navigator !== "undefined" && /Mac/.test(navigator.platform || navigator.userAgent);
const CTRL_COMMAND_SWAP = new Map([
  ["ControlLeft", "MetaLeft"], ["MetaLeft", "ControlLeft"],
  ["ControlRight", "MetaRight"], ["MetaRight", "ControlRight"],
]);
const META_KEYS = new Set(["MetaLeft", "MetaRight"]);
const MODIFIERS = new Set(["ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight", "CapsLock", "Fn"]);
const BUTTON_BITS: [number, MouseButton][] = [[1, "left"], [2, "right"], [4, "middle"], [8, "back"], [16, "forward"]];
/** PointerEvent.button（0 左、1 中、2 右、3 后退、4 前进）→ buttons 的位 */
const POINTER_BITS = [1, 4, 2, 8, 16];
/** 被控端光标隐藏着、只是移动（没按键）时，持续这么久光标还是隐藏的才锁定（见文件开头） */
const AUTO_LOCK_AFTER_MS = 300;
const MOVE_INTERVAL_MS = 8;
const ESC_HOLD_MS = 1000;
const LOCK_RETRY_MS = 500;

export function physicalCode(e: KeyboardEvent): string {
  if (e.code && e.code !== "Unidentified") return e.code;
  if (e.key === "Shift") return e.location === 1 ? "ShiftLeft" : "ShiftRight";
  return "";
}

export function isLockShortcut(
  e: Pick<KeyboardEvent, "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">,
): boolean {
  return e.code === "KeyM" && e.ctrlKey && e.altKey && e.shiftKey && !e.metaKey;
}

function nativeKeyLike(ev: NativeKeyEvent): KeyboardEvent {
  const key =
    ev.code.startsWith("Key") && ev.code.length === 4
      ? ev.code.slice(3).toLowerCase()
      : ev.code.startsWith("Digit") && ev.code.length === 6
        ? ev.code.slice(5)
        : ev.code;
  return {
    code: ev.code,
    key,
    ctrlKey: ev.ctrlKey,
    altKey: ev.altKey,
    shiftKey: ev.shiftKey,
    metaKey: ev.metaKey,
    repeat: ev.repeat,
  } as KeyboardEvent;
}

type Lockable = HTMLElement & { requestPointerLock(options?: { unadjustedMovement?: boolean }): Promise<void> | void };

export type Locate = (clientX: number, clientY: number) => { x: number; y: number; stream: number } | null;

import { LocalCursor } from "./cursor.ts";

export class RemoteInput {
  readonly cursor: LocalCursor;
  private canvas: HTMLElement;
  private readonly doc: Document | null;
  private readonly ime?: LocalIme;
  private locate: Locate | null;
  // undefined 继续在原窗口定位，null 只发送按键变化。
  locateDrag?: (e: PointerEvent) => { x: number; y: number; stream?: number } | null | undefined;
  private send: (events: InputEvent[]) => void;
  private connected: () => boolean;
  private waitForPress = false;
  private _interactive = false;
  private _focused = false;
  private _capturing = false;
  private captureAllowed = true;
  setNativeCaptureAllowed(allowed: boolean) {
    if (this.captureAllowed === allowed) return;
    if (!allowed && this._capturing && this.pressed.size) this.releaseAll();
    this.captureAllowed = allowed;
    this.syncCapture();
  }
  private queue: InputEvent[] = [];
  private timer: ReturnType<typeof setTimeout> | undefined;
  private scheduled = false;
  private lastSent = -Infinity;
  private generation = 0;
  private wheel = { x: 0, y: 0 };
  private lastPointer: Point | null = null;
  private pressed = new Set<string>();
  shouldSwapCtrlCommand: (() => boolean) | null = null;
  shouldSyncCapsLock: (() => boolean) | null = null;
  resolveKeyMap: (() => ReadonlyMap<string, string>) | null = null;
  classifyHotkey: ((e: KeyboardEvent) => HotkeyAction) | null = null;
  onLocalConsoleShortcut: ((e: KeyboardEvent) => void) | null = null;
  onLocalFullscreen: (() => void) | null = null;
  onCaptureChange: ((active: boolean) => void) | null = null;
  private chordMap: ReadonlyMap<string, string> | null = null;
  private snapshotChordMap() {
    if (this.pressed.size) return;
    if (this.resolveKeyMap) {
      this.chordMap = this.resolveKeyMap();
    } else {
      this.chordMap = this.shouldSwapCtrlCommand?.() ? CTRL_COMMAND_SWAP : null;
    }
  }
  private outgoingCode(code: string) {
    return this.chordMap?.get(code) ?? code;
  }
  private syncCapture() {
    const next = this.captureAllowed && this._interactive && this._focused && this.connected();
    if (next === this._capturing) return;
    this._capturing = next;
    this.onCaptureChange?.(next);
  }
  /** 无边框应用：标题栏的单击、双击仍交给对方，拖动才交给本机窗口管理器。 */
  windowDrag: { hit(x: number, y: number, alt: boolean): boolean; start(): void } | null = null;
  private captionPress: PointerEvent | null = null;
  private buttons = 0;
  private swallowed = new Set<string>();
  private abort = new AbortController();

  private remoteHidden = false;
  private remoteHiddenNow = false;
  private _mode: MouseMode = "auto";
  private lastMode: Exclude<MouseMode, "game"> = "auto";
  private swallowing = false;
  private lockPending = false;
  private lockRetryAt = 0;
  private unlocking = false;
  private userUnlocked = false;
  private hiddenMoveSince: number | null = null;
  private raw = false;
  private frac = { x: 0, y: 0 };
  private escHeld = false;
  private escTimer: ReturnType<typeof setTimeout> | undefined;
  private pasteTimer: ReturnType<typeof setTimeout> | undefined;
  private pasteCode: string | null = null;

  onModeChange: (() => void) | null = null;
  onMouseMode: ((mode: MouseMode) => void) | null = null;
  allowGame = true;
  onPaste: ((e: ClipboardEvent) => void) | null = null;
  onReleaseAll: (() => void) | null = null;

  constructor(canvas: HTMLElement, connected: () => boolean, send: (events: InputEvent[]) => void, locate?: Locate, imeLabel?: string) {
    this.cursor = new LocalCursor(canvas);
    this.canvas = canvas; this.connected = connected; this.send = send;
    this.locate = locate ?? null;
    this.doc = canvas.ownerDocument ?? (typeof document !== "undefined" ? document : null);
    if (imeLabel && canvas.ownerDocument) this.ime = new LocalIme(canvas, imeLabel, this.abort.signal, text => this.sendText(text));
    this.bind();
  }

  get interactive() { return this._interactive; }
  set interactive(v: boolean) {
    this._interactive = v;
    if (this.ime) { if (!v) this.ime.reset(); this.ime.field.readOnly = !v; }
    if (!v) this.cursor.leave();
    if (!v) {
      this.captionPress = null;
      this.waitForPress = true;
      this._focused = false;
      this.syncCapture();
      this.cancelEscHold();
      this.unlock();
      this.swallowing = false;
    } else {
      this._focused = (this.doc?.hasFocus ? this.doc.hasFocus() : true) && this.doc?.activeElement === this.canvas;
      this.syncCapture();
    }
  }

  get mode(): MouseMode {
    return this._mode;
  }

  setMode(mode: MouseMode, notify = true) {
    if (mode !== "game") this.lastMode = mode;
    if (mode === this._mode) {
      if (mode === "game") this.lock();
      return;
    }
    this._mode = mode;
    this.userUnlocked = false;
    this.hiddenMoveSince = null;
    this.frac = { x: 0, y: 0 };
    if (mode === "game") this.lock();
    else if (mode === "desktop" || !this.remoteHidden) this.unlock();
    this.onModeChange?.();
    if (notify) this.onMouseMode?.(mode);
  }

  toggleGame() {
    this.setMode(this._mode === "game" ? this.lastMode : "game");
  }

  get locked(): boolean {
    return this.doc?.pointerLockElement === this.canvas;
  }

  get relative(): boolean {
    switch (this._mode) {
      case "game": return this.locked || !this.canLock;
      case "desktop": return false;
      default: return this.locked || (this.remoteHidden && !this.userUnlocked);
    }
  }

  get gamePaused(): boolean {
    return this._mode === "game" && !this.relative;
  }

  private get canLock(): boolean {
    return typeof (this.canvas as unknown as Partial<Lockable>).requestPointerLock === "function";
  }

  reset() {
    this.ime?.reset();
    this.captionPress = null;
    this.generation++;
    clearTimeout(this.timer);
    this.timer = undefined;
    this.scheduled = false;
    this.queue = [];
    this.cancelPaste();
    this.pressed.clear();
    this.chordMap = null;
    this.swallowed.clear();
    this.buttons = 0;
    this.wheel = { x: 0, y: 0 };
    this.lastPointer = null;
    this.cursor.leave();
    this.frac = { x: 0, y: 0 };
    this.remoteHidden = false;
    this.remoteHiddenNow = false;
    this.hiddenMoveSince = null;
    this.userUnlocked = false;
    this.swallowing = false;
    this.cancelEscHold();
    this._focused = false;
    this.syncCapture();
    this.unlock();
  }
  dispose() { this.reset(); this.cursor.detach(); this.abort.abort(); this.ime?.field.remove(); }
  releaseAll() {
    this.captionPress = null;
    this.cancelEscHold();
    this.cancelPaste();
    this.pressed.clear();
    this.swallowed.clear();
    this.swallowing = false;
    this.chordMap = null;
    this.buttons = 0;
    this.enqueue([{ type: "releaseAll" }], true);
    this.settleRemoteCursor();
    this.onReleaseAll?.();
  }
  focus() { (this.ime?.field ?? this.canvas).focus({ preventScroll: true }); }
  private sendText(text: string) {
    const chars = Array.from(text.replace(/\r\n/g, "\n").replace(/\n/g, "\r"));
    for (let i = 0; i < chars.length; i += 1024) this.enqueue([{ type: "text", text: chars.slice(i, i + 1024).join("") }], true);
  }
  repoint(at?: Point) {
    if (!this._interactive || this.relative || this.gamePaused) return;
    // 在画面外按下后，边缘滚动也只能更新本机光标，不能拿上一次的坐标补发移动。
    if (this.waitForPress) {
      if (at) this.cursor.repoint(at);
      return;
    }
    if (at) this.lastPointer = { clientX: at.clientX, clientY: at.clientY };
    if (!this._interactive || this.relative || this.gamePaused || !this.lastPointer) return;
    const p = this.pos(this.lastPointer);
    if (at) this.cursor.repoint(this.lastPointer);
    if (p) this.enqueue([{ type: "mouseMove", ...p }], false);
  }

  enqueue(events: InputEvent[], urgent: boolean) {
    if (!this.connected()) return;
    for (const event of events) {
      const last = this.queue[this.queue.length - 1];
      if (event.type === "mouseMove" && last?.type === "mouseMove") {
        this.queue[this.queue.length - 1] = event;
      } else if (
        event.type === "gamepad" && last?.type === "gamepad"
        && last.pad === event.pad && (last.buttons ?? 0) === (event.buttons ?? 0)
      ) {
        this.queue[this.queue.length - 1] = event;
      } else if (event.type === "mouseDelta" && last?.type === "mouseDelta") {
        this.queue[this.queue.length - 1] = { type: "mouseDelta", dx: last.dx + event.dx, dy: last.dy + event.dy };
      } else this.queue.push(event);
      if (this.queue.length >= 64) this.flush();
    }
    if (this.scheduled || this.queue.length === 0) return;
    const gen = this.generation;
    const wait = urgent ? 0 : this.lastSent + MOVE_INTERVAL_MS - performance.now();
    if (wait <= 0) {
      this.scheduled = true;
      queueMicrotask(() => { if (gen === this.generation) this.flush(); });
    } else if (this.timer === undefined) {
      this.timer = setTimeout(() => { if (gen === this.generation) this.flush(); }, wait);
    }
  }
  private flush() {
    this.scheduled = false;
    clearTimeout(this.timer); this.timer = undefined;
    const batch = this.queue; this.queue = [];
    if (batch.length && this.connected()) {
      this.lastSent = performance.now();
      this.send(batch);
    }
  }

  setRemoteCursorHidden(hidden: boolean) {
    this.remoteHiddenNow = hidden;
    if (!hidden && this.remoteHidden && this.buttons !== 0) return;
    this.applyRemoteHidden(hidden);
  }

  private settleRemoteCursor() {
    if (this.buttons === 0 && this.remoteHidden && !this.remoteHiddenNow) this.applyRemoteHidden(false);
  }

  private applyRemoteHidden(hidden: boolean) {
    if (this.remoteHidden === hidden) return;
    this.remoteHidden = hidden;
    this.hiddenMoveSince = null;
    if (this._mode === "auto") {
      if (hidden) {
        if (this._interactive && this.buttons !== 0 && !this.userUnlocked) this.lock();
      } else {
        this.userUnlocked = false;
        this.unlock();
      }
      this.frac = { x: 0, y: 0 };
    }
    this.onModeChange?.();
  }

  release() {
    if (this._mode === "auto" && this.remoteHidden) this.userUnlocked = true;
    this.hiddenMoveSince = null;
    this.frac = { x: 0, y: 0 };
    this.unlock();
    this.onModeChange?.();
  }

  private holdEsc() {
    this.cancelEscHold();
    this.escHeld = true;
    this.escTimer = setTimeout(() => {
      this.escTimer = undefined;
      if (this.relative) this.release();
      // Windows 窗口模式接管了系统快捷键：长按 Esc 放开，下次点画面才重新接管
      const page = this.doc && pageFullscreen(this.doc);
      if (page?.windowedLocked) {
        this.canvas.blur(); // 触发 releaseAll
        page.releaseWindowed();
      }
    }, ESC_HOLD_MS);
  }
  private cancelEscHold() {
    this.escHeld = false;
    clearTimeout(this.escTimer);
    this.escTimer = undefined;
  }
  private cancelPaste() {
    clearTimeout(this.pasteTimer);
    this.pasteTimer = undefined;
    this.pasteCode = null;
  }

  private lock() {
    const c = this.canvas as unknown as Lockable;
    if (!this._interactive || this.locked || this.lockPending || typeof c.requestPointerLock !== "function") return;
    this.lockPending = true;
    const attempt = (raw: boolean): Promise<void> => {
      let r: Promise<void> | void;
      try {
        r = raw ? c.requestPointerLock({ unadjustedMovement: true }) : c.requestPointerLock();
      } catch (e) {
        return Promise.reject(e);
      }
      this.raw = raw && r instanceof Promise;
      return Promise.resolve(r);
    };
    attempt(true)
      .catch((e: unknown) => ((e as { name?: string })?.name === "NotSupportedError" ? attempt(false) : Promise.reject(e)))
      .catch(() => {})
      .finally(() => { this.lockPending = false; });
  }

  private unlock() {
    if (!this.locked) return;
    this.unlocking = true;
    this.doc?.exitPointerLock();
  }

  private onLockChange() {
    this.lockPending = false;
    // 请求发出后才进入标注或仅观看，迟到的锁定也要放开。
    if (!this._interactive && this.locked) this.unlock();
    this.frac = { x: 0, y: 0 };
    if (!this.locked) {
      if (!this.unlocking && this._mode === "auto" && this.remoteHidden) this.userUnlocked = true;
      this.unlocking = false;
    }
    this.onModeChange?.();
  }

  private moveBy(e: PointerEvent) {
    const dpr = this.doc?.defaultView?.devicePixelRatio ?? (typeof devicePixelRatio === "number" ? devicePixelRatio : 1);
    const scale = this.locked && this.raw ? 1 : dpr || 1;
    this.frac.x += e.movementX * scale;
    this.frac.y += e.movementY * scale;
    const dx = Math.trunc(this.frac.x), dy = Math.trunc(this.frac.y);
    if (!dx && !dy) return;
    this.frac.x -= dx; this.frac.y -= dy;
    this.enqueue([{ type: "mouseDelta", dx, dy }], false);
  }

  private pos(e: Point): { x: number; y: number; stream?: number } | null {
    if (this.locate) {
      const res = this.locate(e.clientX, e.clientY);
      if (!res) return null;
      return res.stream ? { x: res.x, y: res.y, stream: res.stream } : { x: res.x, y: res.y };
    }
    const r = this.canvas.getBoundingClientRect();
    return { x: Math.min(1, Math.max(0, (e.clientX - r.left) / Math.max(1, r.width))),
      y: Math.min(1, Math.max(0, (e.clientY - r.top) / Math.max(1, r.height))) };
  }

  private buttonEvents(now: number): InputEvent[] {
    const out: InputEvent[] = [];
    const changed = now ^ this.buttons;
    for (const [bit, button] of BUTTON_BITS) {
      if (changed & bit) out.push({ type: "mouseButton", button, down: (now & bit) !== 0 });
    }
    this.buttons = now;
    return out;
  }

  /**
   * 这个指针事件之后按着哪些键（PointerEvent.buttons 的位）。`move`：是 pointermove。
   *
   * 锁定时单纯的移动（button 是 -1 的 pointermove）不改按键状态：Windows 上的 Chromium / WebView2 按
   * unadjustedMovement 锁定之后，移动改从 Raw Input（WM_INPUT）拿，而 Raw Input 只有按下 / 松开的变化、
   * 没有"现在按着哪些键"，这些 pointermove 的 buttons 是 0（新版 Chromium 自己记了按键状态，可锁定之前就按着的键
   * 它还是不知道）。游戏里按着右键转视角正好是先按下、光标隐藏了才锁定：把这个 0 当成松开，就会给对方发右键松开，
   * 游戏退出转视角、光标出现、解除锁定，下一次移动又按下、又锁定……一秒钟好几次，每次都提示"按 Esc 显示光标"，
   * 视角走走停停。按下 / 松开（pointerdown / pointerup，同时按几个键时 button 不是 -1 的 pointermove）
   * 来自普通的鼠标消息，它们的 buttons 是对的
   */
  private buttonsAfter(e: PointerEvent, move: boolean, edge?: "down" | "up"): number {
    if (move && this.locked && !(e.button >= 0)) return this.buttons;
    // macOS 的 WebKit 按硬件此刻的状态（[NSEvent pressedMouseButtons]）填 buttons：触控板轻点（tap to click）
    // 没有真的按下，pointerdown 的 buttons 是 0，这一下就丢了。按下 / 松开以事件自己的 button 为准
    const bit = e.button >= 0 ? POINTER_BITS[e.button] ?? 0 : 0;
    if (edge === "down") return e.buttons | bit;
    if (edge === "up") return e.buttons & ~bit;
    return e.buttons;
  }

  /** 一个指针事件：位置（绝对坐标时）+ 按键变化。`move`：是 pointermove；`edge`：pointerdown / pointerup */
  private pointer(e: PointerEvent, urgent: boolean, move = false, edge?: "down" | "up") {
    // 游戏模式没锁定：什么也不发（不发绝对坐标，对方的光标留在原处）；点画面重新锁定的那一下也不发
    if (this.gamePaused || this.swallowing) return;
    if (this.waitForPress) {
      if (edge !== "down" && (edge === "up" || e.buttons)) {
        if (e.pointerType === "mouse" && !this.relative) this.cursor.move({ clientX: e.clientX, clientY: e.clientY });
        return;
      }
      this.waitForPress = false;
    }
    const dragging = this.buttons !== 0 && e.pointerType === "mouse" && edge !== "down";
    const buttons = this.buttonEvents(this.buttonsAfter(e, move, edge));
    if (this.relative) {
      this.moveBy(e);
      if (this._mode === "auto" && !this.locked && this.remoteHidden && !this.userUnlocked && move) {
        const now = performance.now();
        if (this.hiddenMoveSince === null) this.hiddenMoveSince = now;
        else if (now - this.hiddenMoveSince >= AUTO_LOCK_AFTER_MS && now >= this.lockRetryAt) this.lock();
      }
      if (buttons.length) this.enqueue(buttons, true);
    } else {
      const other = dragging ? this.locateDrag?.(e) : undefined;
      this.lastPointer = other === undefined ? { clientX: e.clientX, clientY: e.clientY } : null;
      const p = other === undefined ? this.pos(e) : other;
      if (e.pointerType === "mouse") {
        if (this.lastPointer) this.cursor.move(this.lastPointer);
        else this.cursor.leave();
      }
      if (p) this.enqueue([{ type: "mouseMove", ...p }, ...buttons], urgent || buttons.length > 0);
      else if (buttons.length) this.enqueue(buttons, true);
    }
    if (buttons.length) this.settleRemoteCursor();
  }

  private bind() {
    const c = this.canvas;
    const signal = this.abort.signal;
    const on = <K extends keyof HTMLElementEventMap>(name: K, fn: (e: HTMLElementEventMap[K]) => void, opts?: AddEventListenerOptions) =>
      c.addEventListener(name, fn as EventListener, { ...opts, signal });
    const doc = this.doc;
    if (doc) {
      // 切到别的程序或系统收回键盘锁时，画面元素不一定收到 blur / keyup
      const releaseHeld = () => {
        this.cursor.leave();
        if (!this.pressed.size && !this.buttons && !this.swallowed.size && !this.captionPress) return;
        this.releaseAll();
      };
      doc.addEventListener("visibilitychange", () => { if (doc.hidden) releaseHeld(); }, { signal });
      doc.addEventListener("fullscreenchange", () => { if (!doc.fullscreenElement) releaseHeld(); }, { signal });
      doc.addEventListener("pointerlockchange", () => this.onLockChange(), { signal });
      doc.addEventListener("pointerlockerror", () => {
        this.lockPending = false;
        this.lockRetryAt = performance.now() + LOCK_RETRY_MS;
        this.onModeChange?.();
      }, { signal });
      const win = doc.defaultView;
      if (win) {
        win.addEventListener("pointerup", (e) => {
          if (this.swallowing && e.buttons === 0) this.swallowing = false;
        }, { signal });
        win.addEventListener("pointercancel", () => {
          this.swallowing = false;
        }, { signal });
        win.addEventListener("blur", () => {
          if (!this._interactive && !this._focused) {
            releaseHeld();
            return;
          }
          if (this._focused) {
            this._focused = false;
            this.syncCapture();
          }
          this.cancelEscHold();
          this.releaseAll();
        }, { signal });
        win.addEventListener("focus", () => {
          if (this._interactive && this.doc?.activeElement === this.canvas) {
            this._focused = true;
            this.syncCapture();
          }
        }, { signal });
      }
    }
    on("pointerenter", e => {
      if (!this._interactive || e.pointerType !== "mouse") return;
      // 在工具栏等画面外按下的键不能靠移动事件补成远端点击，与光标绘制方式无关。
      if (e.buttons && !this.buttons && !this.locked) this.waitForPress = true;
      this.cursor.move({ clientX: e.clientX, clientY: e.clientY });
    });
    on("pointerleave", e => { if (e.pointerType === "mouse") this.cursor.leave(e.relatedTarget); });
    on("pointermove", e => {
      if (!this._interactive) return;
      const down = this.captionPress;
      if (down) {
        if (down.pointerId !== e.pointerId) return;
        if (!(e.buttons & 1)) this.captionPress = null;
        else if (Math.hypot(e.clientX - down.clientX, e.clientY - down.clientY) >= 4) {
          this.captionPress = null;
          // 系统拖动可能接管后续的松开。不能在重新进入画面时用 buttons 补出远端点击。
          this.waitForPress = true;
          if (this.pressed.size) this.releaseAll();
          this.windowDrag?.start();
        }
        return;
      }
      this.pointer(e, false, true);
    });
    on("pointerdown", e => {
      if (!this._interactive) return;
      e.preventDefault();
      // Anchor the local IME in the screen's CSS space, including in a scaled popout.
      if (this.ime && e.button === 0 && !this.locked && !this.gamePaused) {
        const rect = c.getBoundingClientRect();
        if (rect.width > 0 && rect.height > 0) {
          this.ime.position((e.clientX - rect.left) / rect.width, (e.clientY - rect.top) / rect.height);
        }
      }
      const wasCapturing = this._capturing;
      this.focus();
      // Retry a foreground check that raced window activation.
      if (wasCapturing && this._capturing && !this.pressed.size) this.onCaptureChange?.(true);
      if (this.gamePaused) {
        try { c.setPointerCapture(e.pointerId); } catch {}
        this.swallowing = true;
        this.lock();
        return;
      }
      if (!this.locked) try { c.setPointerCapture(e.pointerId); } catch {   }
      if (this.windowDrag && e.button === 0 && !this.buttons) {
        const pt = this.pos(e);
        if (pt && this.windowDrag.hit(pt.x, pt.y, e.altKey)) {
          this.captionPress = e;
          return;
        }
      }
      if (this.userUnlocked) { this.userUnlocked = false; this.onModeChange?.(); }
      if (this._mode === "auto" && this.remoteHidden) this.lock();
      this.pointer(e, true, false, "down");
    });
    on("pointerup", e => {
      if (!this._interactive) return;
      e.preventDefault();
      if (this.captionPress) {
        if (this.captionPress.pointerId !== e.pointerId) return;
        this.pointer(this.captionPress, true, false, "down");
        this.captionPress = null;
      }
      if (this.swallowing) {
        if (e.buttons === 0) this.swallowing = false;
        return;
      }
      this.pointer(e, true, false, "up");
    });
    on("pointercancel", () => { this.cursor.leave(); this.releaseAll(); });
    on("contextmenu", e => e.preventDefault());
    on("auxclick", e => e.preventDefault());
    on("wheel", e => {
      if (!this._interactive) return;
      e.preventDefault();
      if (this.gamePaused) return;
      const unit = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? 360 : 1.2;
      this.wheel.x += e.deltaX * unit; this.wheel.y -= e.deltaY * unit;
      const dx = Math.trunc(this.wheel.x), dy = Math.trunc(this.wheel.y);
      if (!dx && !dy) return;
      this.wheel.x -= dx; this.wheel.y -= dy;
      const clamp = (n: number) => Math.max(-32000, Math.min(32000, n));
      this.enqueue([{ type: "wheel", dx: clamp(dx), dy: clamp(dy) }], true);
    }, { passive: false });
    on("paste", e => { if (this._interactive) this.onPaste?.(e); });
    on("keydown", e => {
      if (this.ime?.handles(e)) return;
      if (!this._interactive) {
        this.swallowed.add(physicalCode(e));
        return;
      }
      if (!e.repeat) this.swallowed.delete(physicalCode(e));
      const paste = this.onPaste !== null && !e.repeat && isPasteKey(e);
      if (paste) {
        e.stopPropagation();
        const code = physicalCode(e);
        if (!code) return;
        this.cancelPaste();
        this.snapshotChordMap();
        this.pressed.add(code);
        const mapped = this.keyEvent(e, this.outgoingCode(code), true);
        const gen = this.generation;
        this.pasteCode = code;
        this.pasteTimer = setTimeout(() => {
          this.pasteTimer = undefined;
          this.pasteCode = null;
          if (gen !== this.generation || !this._interactive || !this.pressed.has(code)) return;
          this.enqueue([mapped], true);
        }, 0);
        return;
      }
      const code = physicalCode(e);
      if (!code) return;
      if (this.allowGame && isLockShortcut(e) && this.classifyHotkey?.(e) !== "passthrough") {
        e.preventDefault();
        e.stopPropagation();
        if (!e.repeat) this.toggleGame();
        this.swallowed.add(code);
        return;
      }
      const action = this.classifyHotkey?.(e) ?? "passthrough";
      if (action === "local-console") {
        e.preventDefault();
        e.stopPropagation();
        if (!e.repeat) {
          this.releaseAll();
          this.swallowed.add(code);
          this.onLocalConsoleShortcut?.(e);
        }
        return;
      }
      if (action === "local-fullscreen") {
        e.preventDefault();
        e.stopPropagation();
        if (!e.repeat) {
          this.releaseAll();
          this.swallowed.add(code);
          this.onLocalFullscreen?.();
        }
        return;
      }
      if (action === "local-system") {
        if (!e.repeat) this.releaseAll();
        this.swallowed.add(code);
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      this.snapshotChordMap();
      if (code === "Escape" && (this.escHeld || this.locked || (doc && pageFullscreen(doc).windowedLocked))) {
        if (e.repeat) return;
        this.holdEsc();
      }
      const out = this.outgoingCode(code);
      if (IS_MAC && code === "CapsLock" && out === "CapsLock") return this.tapCaps(e);
      if (e.repeat && !this.pressed.has(code)) return;
      this.pressed.add(code);
      this.enqueue([this.keyEvent(e, out, true)], true);
    });
    on("keyup", e => {
      if (!this._interactive) {
        this.swallowed.delete(physicalCode(e));
        return;
      }
      const code = physicalCode(e);
      if (!code) return;
      if (this.swallowed.delete(code)) return;
      if (code === this.pasteCode) {
        this.cancelPaste();
        e.preventDefault();
        e.stopPropagation();
        this.pressed.delete(code);
        if (!this.pressed.size) this.chordMap = null;
        return;
      }
      e.preventDefault(); e.stopPropagation();
      if (code === "Escape") this.cancelEscHold();
      const out = this.outgoingCode(code);
      if (IS_MAC && code === "CapsLock" && out === "CapsLock") return this.tapCaps(e);
      const held = this.pressed.delete(code);
      if (code === "CapsLock" && !held) return;
      const events: InputEvent[] = [];
      if (IS_MAC && META_KEYS.has(code)) {
        for (const held of this.pressed) {
          if (MODIFIERS.has(held)) continue;
          this.pressed.delete(held);
          events.push({ type: "key", code: this.outgoingCode(held), down: false });
        }
      }
      events.push(this.keyEvent(e, out, false));
      if (!this.pressed.size) this.chordMap = null;
      this.enqueue(events, true);
    });
    on("focus", () => {
      if (!this._interactive) return;
      this._focused = true;
      this.syncCapture();
    });
    on("blur", e => {
      if (this.ime && (e.relatedTarget === this.canvas || e.relatedTarget === this.ime.field)) return;
      if (!this._interactive && !this._focused) return;
      this._focused = false;
      this.syncCapture();
      this.cancelEscHold();
      this.releaseAll();
    });
  }

  handleNativeKey(ev: NativeKeyEvent) {
    if (!this._interactive || !ev.code) return;
    if (ev.down) {
      if (this.allowGame && isLockShortcut(ev) && this.classifyHotkey?.(nativeKeyLike(ev)) !== "passthrough") {
        if (!ev.repeat) this.toggleGame();
        this.swallowed.add(ev.code);
        return;
      }
      const keyEv = nativeKeyLike(ev);
      const action = this.classifyHotkey?.(keyEv) ?? "passthrough";
      if (action === "local-console") {
        if (!ev.repeat) {
          this.releaseAll();
          this.swallowed.add(ev.code);
          this.onLocalConsoleShortcut?.(keyEv);
        }
        return;
      }
      if (action === "local-fullscreen") {
        if (!ev.repeat) {
          this.releaseAll();
          this.swallowed.add(ev.code);
          this.onLocalFullscreen?.();
        }
        return;
      }
      if (action === "local-system") {
        if (!ev.repeat) this.releaseAll();
        this.swallowed.add(ev.code);
        return;
      }
      this.snapshotChordMap();
      if (
        ev.code === "Escape" &&
        !ev.ctrlKey &&
        !ev.altKey &&
        !ev.shiftKey &&
        !ev.metaKey &&
        (this.escHeld || this.locked || (this.doc && pageFullscreen(this.doc).windowedLocked))
      ) {
        if (ev.repeat) return;
        this.holdEsc();
      }
      const out = this.outgoingCode(ev.code);
      if (ev.repeat && !this.pressed.has(ev.code)) return;
      this.pressed.add(ev.code);
      this.enqueue([{ type: "key", code: out, down: true }], true);
      return;
    }

    if (this.swallowed.delete(ev.code)) return;
    if (ev.code === "Escape") this.cancelEscHold();
    const out = this.outgoingCode(ev.code);
    this.pressed.delete(ev.code);
    const events: InputEvent[] = [{ type: "key", code: out, down: false }];
    if (!this.pressed.size) this.chordMap = null;
    this.enqueue(events, true);
  }

  // 每个按下都带本机状态（不从字母大小写猜，Shift 和输入法不会影响它）。
  // CapsLock 自身的 keydown 可能还是切换前的值，两个边沿都标记，让被控端以 keyup 为准。
  private keyEvent(e: KeyboardEvent, code: string, down: boolean): InputEvent {
    const key: InputEvent = { type: "key", code, down };
    if (!this.chordMap?.has("CapsLock") && (down || code === "CapsLock") && this.shouldSyncCapsLock?.() && typeof e.getModifierState === "function") {
      key.capsLock = e.getModifierState("CapsLock");
    }
    return key;
  }

  private tapCaps(e: KeyboardEvent) {
    // macOS 开启和关闭时各只来一个事件，给旧被控端补全另一半。
    this.enqueue([this.keyEvent(e, "CapsLock", true), this.keyEvent(e, "CapsLock", false)], true);
  }
}
