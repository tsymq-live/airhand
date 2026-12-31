import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import {
  api,
  toProblem,
  type Command,
  type Platform,
  type Problem,
  type ResumeToken,
  type SavedDevice,
  type SessionEvent,
  type TermError,
} from "./api";
import { ConnectionAttempt } from "./connection-attempt";
import { chunks, cut } from "./term-text";
import { t } from "./i18n";
import { OS } from "./platform";
import type { SessionState } from "./session";

const NO_SERVER_RETRY_MS = 5_000;
const WAIT_CHECK_MS = 60_000;
const MAX_RETRIES = 30;
const GIVE_UP = new Set<Problem["kind"]>([
  "codeNotFound", "rateLimited", "invalidCode", "kicked", "guestRelayDisabled",
  "remoteControlDisabled", "doNotDisturb", "sessionLimitReached",
  "hostKeyChanged", "pairingRequired", "pairingFailed", "pairingUnavailable", "peerIncompatible",
  "terminalUnavailable",
]);
const NO_SERVER = new Set<Problem["kind"]>(["notConnected", "serverLost", "serverUnreachable", "consoleLost"]);
const ACK_BYTES = 32 * 1024;
const ACK_DELAY_MS = 30;
const RESIZE_DELAY_MS = 80;
const MAX_PASTE = 512 * 1024;
const INPUT_CHUNK = 64 * 1024;
const OPEN_TIMEOUT_MS = 15_000;
const FONT_KEY = "airhand.termFontSize";
export const FONT_SIZES = [11, 12, 13, 14, 15, 16, 18, 20, 22, 24] as const;
const DEFAULT_FONT = 14;

export type TermState = "opening" | "open" | "exited" | "failed";

let nextId = 1;

function loadFontSize(): number {
  try {
    const v = Number(globalThis.localStorage?.getItem(FONT_KEY));
    return (FONT_SIZES as readonly number[]).includes(v) ? v : DEFAULT_FONT;
  } catch {
    return DEFAULT_FONT;
  }
}

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    try {
      ta.select();
      return document.execCommand("copy");
    } finally {
      ta.remove();
    }
  }
}

const THEME = {
  background: "#111815",
  foreground: "#E4EFE8",
  cursor: "#6DE0A4",
  cursorAccent: "#111815",
  selectionBackground: "rgba(109, 224, 164, 0.28)",
  black: "#1C2621",
  red: "#F27474",
  green: "#5CD696",
  yellow: "#EBC06D",
  blue: "#6FB3F2",
  magenta: "#C79CE8",
  cyan: "#5ED3C6",
  white: "#D6E3DB",
  brightBlack: "#64766C",
  brightRed: "#FF9292",
  brightGreen: "#84EAB4",
  brightYellow: "#F6D48E",
  brightBlue: "#93C9FA",
  brightMagenta: "#DAB7F5",
  brightCyan: "#89E6DC",
  brightWhite: "#FFFFFF",
};

export class TerminalSession {
  readonly kind = "terminal" as const;
  readonly id = `t${nextId++}`;
  readonly code: string;
  state: SessionState = "connecting";
  closedReason: Problem | null = null;
  sid: number | null = null;
  hostName = "";
  hostOs = "";
  hostPlatform: Platform | null = null;
  hostKey: string | null = null;
  safety: string | null = null;
  rttMs: number | null = null;
  retries = 0;
  termState: TermState = "opening";
  exitCode: number | null = null;
  termError: { error: TermError; detail: string | null } | null = null;
  fontSize = loadFontSize();

  onConnected: ((s: TerminalSession) => void) | null = null;

  version = 0;
  private listeners = new Set<() => void>();
  private readonly codeNum: number;
  private readonly attempt = new ConnectionAttempt();
  private disposed = false;
  private retryTimer: number | undefined;
  private resume: ResumeToken | null = null;
  private pairing: string | null = null;
  private connectedOnce = false;
  private attemptAt = 0;
  private onlineAt = -1;

  readonly element: HTMLDivElement;
  private readonly term: Terminal;
  private readonly fit = new FitAddon();
  private opened = false;
  private host: HTMLElement | null = null;
  private resizeObs: ResizeObserver | null = null;
  private resizeTimer: number | undefined;
  private termId = 0;
  private counter = 0;
  private owner?: TerminalSession;
  tabs: TerminalSession[] = [this];
  active: TerminalSession = this;
  alias = "Shell 1";
  unread = false;
  private serial = 1;

  newShell() {
    if (this.appLocked || this.sid === null || this.tabs.length >= 8 || this.owner) return;
    const child = new TerminalSession(this.code);
    child.owner = this;
    child.sid = this.sid;
    child.state = "live";
    child.term.options.windowsPty = this.term.options.windowsPty;
    child.alias = "Shell " + ++this.serial;
    this.tabs.push(child);
    child.openTerminal();
    this.selectShell(child);
  }

  selectShell(tab: TerminalSession) {
    if (!this.tabs.includes(tab)) return;
    this.active = tab;
    tab.unread = false;
    this.emit();
    tab.focus();
  }

  closeShell(tab: TerminalSession) {
    const i = this.tabs.indexOf(tab);
    if (i < 0 || this.tabs.length === 1) return;
    this.tabs.splice(i, 1);
    if (tab !== this) tab.dispose();
    else {
      if (this.sid !== null) this.command({ cmd: "terminalClose", sid: this.sid, term: this.termId });
      this.clearSessionTimers();
      this.termId = 0;
      this.token = null;
      this.termState = "exited";
      this.term.reset();
    }
    this.selectShell(this.active === tab ? this.tabs[Math.min(i, this.tabs.length - 1)] : this.active);
  }
  private token: string | null = null;
  private received = 0;
  private processed = 0;
  private acked = 0;
  private ackTimer: number | undefined;
  private openTimer: number | undefined;
  private appLocked = false;

  setAppLocked(locked: boolean) {
    if (this.appLocked === locked) return;
    this.appLocked = locked;
    for (const tab of this.tabs) if (tab !== this) tab.setAppLocked(locked);
    if (locked) this.term.blur();
  }

  private clearSessionTimers() {
    clearTimeout(this.ackTimer);
    this.ackTimer = undefined;
    clearTimeout(this.openTimer);
    this.openTimer = undefined;
  }

  constructor(code: string, saved?: Pick<SavedDevice, "resume" | "name" | "os" | "hostKey">, pairing?: string | null) {
    this.code = code;
    this.codeNum = Number(code.replace(/\D/g, ""));
    if (saved) {
      this.resume = saved.resume;
      this.hostName = saved.name;
      this.hostOs = saved.os;
      this.hostKey = saved.hostKey ?? null;
    }
    this.pairing = pairing ?? null;
    this.element = document.createElement("div");
    this.element.className = "term-host";
    this.term = new Terminal({
      allowProposedApi: true,
      cursorBlink: true,
      fontFamily: '"Cascadia Mono", "Cascadia Code", Consolas, "SF Mono", Menlo, "DejaVu Sans Mono", "Noto Sans Mono", "Microsoft YaHei UI", monospace',
      fontSize: this.fontSize,
      lineHeight: 1.1,
      scrollback: 10_000,
      theme: THEME,
      macOptionIsMeta: true,
      rightClickSelectsWord: false,
    });
    this.term.loadAddon(this.fit);
    this.term.loadAddon(new Unicode11Addon());
    this.term.unicode.activeVersion = "11";
    this.term.onData((data) => this.input(data));
    this.term.onResize(() => this.scheduleResize());
    this.term.attachCustomKeyEventHandler((e) => this.onKey(e));
    this.element.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      if (this.term.hasSelection()) void this.copySelection();
      else void this.pasteClipboard();
    });
  }

  subscribe = (fn: () => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };
  getVersion = () => this.version;

  private emit() {
    this.owner?.emit();
    this.version++;
    for (const l of this.listeners) l();
  }

  private async start(): Promise<void> {
    const gen = this.attempt.begin();
    const onEvent = (ev: SessionEvent) => {
      if (this.attempt.accepts(gen)) this.onEvent(ev);
    };
    this.attemptAt = performance.now();
    let info;
    try {
      info = await api.connect(
        this.code,
        {
          resume: this.resume,
          hostKey: this.hostKey,
          pairing: this.pairing,
          settings: { fps: 30, bitrateKbps: 4000, maxShort: 1080, adaptive: true, codec: "h264" },
          audio: false,
          terminal: true,
        },
        null,
        onEvent,
        false,
      );
    } catch (e) {
      if (!this.attempt.accepts(gen) || this.disposed) return;
      throw e;
    } finally {
      this.attempt.finish(gen);
    }
    if (!this.attempt.accepts(gen) || this.disposed) {
      this.command({ cmd: "disconnect", sid: info.sid });
      return;
    }
    this.resume = info.resume;
    this.hostKey = info.hostKey;
    this.safety = info.safety;
    this.pairing = null;
    this.connectedOnce = true;
    this.sid = info.sid;
    this.hostName = info.hostName;
    this.hostOs = info.hostOs;
    this.retries = 0;
    this.closedReason = null;
    this.state = "live";
    for (const tab of this.tabs) {
      tab.sid = this.sid;
      tab.state = "live";
      tab.openTerminal();
    }
    this.emit();
    this.onConnected?.(this);
  }

  private async connect(): Promise<void> {
    try {
      await this.start();
    } catch (e) {
      if (toProblem(e).kind !== "kicked" || this.resume === null || this.disposed) throw e;
      this.resume = null;
      if (this.connectedOnce) throw e;
      await this.start();
    }
  }

  async open(): Promise<void> {
    try {
      await this.connect();
    } catch (e) {
      const p = toProblem(e);
      if (p.kind !== "hostOffline" || this.disposed) throw e;
      this.scheduleRetry(p);
    }
  }

  failOpen(problem: Problem) {
    if (this.disposed) return;
    this.state = "closed";
    this.closedReason = problem;
    this.emit();
  }

  get isDisposed(): boolean {
    return this.disposed;
  }

  get resumeToken(): ResumeToken | null {
    return this.resume;
  }

  private scheduleRetry(reason: Problem | null) {
    if (this.disposed) return;
    this.sid = null;
    this.closedReason = reason;
    clearTimeout(this.retryTimer);
    this.retryTimer = undefined;
    this.clearSessionTimers();
    const kind = reason?.kind;
    let delay: number;
    if (kind === "hostOffline") {
      this.state = "waiting";
      this.retries = 0;
      delay = this.onlineAt >= this.attemptAt ? 0 : WAIT_CHECK_MS;
    } else if (kind && GIVE_UP.has(kind)) {
      this.state = "closed";
      this.emit();
      return;
    } else if (kind && NO_SERVER.has(kind)) {
      this.state = "reconnecting";
      delay = NO_SERVER_RETRY_MS;
    } else {
      if (this.retries >= MAX_RETRIES) {
        this.state = "closed";
        this.emit();
        return;
      }
      this.state = "reconnecting";
      delay = Math.min(1000 * 2 ** Math.min(this.retries, 3), 8000);
      this.retries++;
    }
    this.emit();
    this.retryTimer = window.setTimeout(() => this.retryNow(), delay);
  }

  private retryNow() {
    clearTimeout(this.retryTimer);
    this.retryTimer = undefined;
    if (this.disposed || this.attempt.attempting) return;
    this.connect().catch((e) => this.scheduleRetry(toProblem(e)));
  }

  hostOnline(code: number) {
    if (code !== this.codeNum || this.disposed) return;
    this.onlineAt = performance.now();
    if (this.state === "waiting") this.retryNow();
  }

  serverConnected() {
    const kind = this.closedReason?.kind;
    if (this.state === "waiting" || (this.state === "reconnecting" && kind && NO_SERVER.has(kind))) this.retryNow();
  }

  pairWith(pairing: string) {
    this.pairing = pairing.replace(/\D/g, "");
    this.reconnect();
  }

  reconnect() {
    if (this.disposed) return;
    this.retries = 0;
    this.state = "reconnecting";
    this.emit();
    this.retryNow();
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    for (const tab of this.tabs) if (tab !== this) tab.dispose();
    this.attempt.invalidate();
    clearTimeout(this.retryTimer);
    this.retryTimer = undefined;
    clearTimeout(this.resizeTimer);
    this.resizeTimer = undefined;
    this.clearSessionTimers();
    if (this.sid !== null) {
      if (this.termId) this.command({ cmd: "terminalClose", sid: this.sid, term: this.termId });
      if (!this.owner) this.command({ cmd: "disconnect", sid: this.sid });
    }
    this.sid = null;
    this.state = "closed";
    this.detach();
    this.term.dispose();
    this.emit();
  }

  private openTerminal() {
    if (this.sid === null) return;
    if (this.termState === "exited" || this.termState === "failed") return;
    this.termState = "opening";
    this.termId = ++(this.owner ?? this).counter;
    const resume = this.token !== null ? { token: this.token, offset: this.received } : undefined;
    this.command({ cmd: "terminalOpen", sid: this.sid, term: this.termId, size: this.size(), resume });
    const term = this.termId;
    clearTimeout(this.openTimer);
    this.openTimer = window.setTimeout(() => {
      if (this.termId !== term || this.termState !== "opening" || this.sid === null) return;
      this.termState = "failed";
      this.termError = { error: "unavailable", detail: "no answer" };
      this.emit();
    }, OPEN_TIMEOUT_MS);
  }

  get canResume() {
    return this.token !== null && this.termState === "failed" && this.sid !== null;
  }

  retryResume() {
    if (this.disposed || this.appLocked || !this.canResume) return;
    this.termState = "opening";
    this.termError = null;
    this.openTerminal();
    this.emit();
  }

  restart() {
    if (this.disposed) return;
    this.clearSessionTimers();
    this.token = null;
    this.received = 0;
    this.processed = 0;
    this.acked = 0;
    this.termState = "opening";
    this.exitCode = null;
    this.termError = null;
    this.term.reset();
    this.emit();
    this.openTerminal();
    this.focus();
  }

  private size() {
    return { cols: Math.max(1, this.term.cols), rows: Math.max(1, this.term.rows) };
  }

  private onEvent(ev: SessionEvent) {
    if (!this.owner && "term" in ev && ev.term !== this.termId) {
      this.tabs.find(tab => tab !== this && tab.termId === ev.term)?.onEvent(ev);
      return;
    }
    switch (ev.type) {
      case "hello":
        this.hostName = ev.hostname;
        this.hostOs = ev.os;
        this.hostPlatform = ev.platform;
        this.term.options.windowsPty = ev.platform === "windows" ? { backend: "conpty", buildNumber: 22000 } : {};
        break;
      case "stats":
        this.rttMs = ev.rttMs;
        break;
      case "terminalOpened": {
        if (ev.term !== this.termId) return;
        const resumedFrom = this.received;
        if (ev.resumed && ev.offset > resumedFrom) {
          this.term.write(`\r\n\x1b[2m${t("terminal.gap")}\x1b[0m\r\n`);
        } else if (!ev.resumed && this.token !== null) {
          this.term.write(`\r\n\x1b[2m${t("terminal.newShell")}\x1b[0m\r\n`);
        }
        clearTimeout(this.openTimer);
        this.token = ev.token;
        this.received = this.processed = this.acked = ev.offset;
        this.termState = "open";
        this.sendResize();
        break;
      }
      case "terminalOutput": {
        const termId = this.termId;
        if (ev.term !== termId) return;
        if ((this.owner ?? this).active !== this && !this.unread) {
          this.unread = true;
          this.emit();
        }
        this.received += ev.bytes;
        const end = this.received;
        this.term.write(ev.data, () => {
          if (this.disposed || this.termId !== termId) return;
          this.processed = Math.max(this.processed, end);
          this.scheduleAck();
        });
        return;
      }
      case "terminalExited":
        if (ev.term !== this.termId) return;
        this.clearSessionTimers();
        this.received = 0;
        this.processed = 0;
        this.acked = 0;
        this.termState = "exited";
        this.exitCode = ev.code;
        this.token = null;
        break;
      case "terminalFailed":
        if (ev.term !== this.termId) return;
        clearTimeout(this.openTimer);
        if (ev.error === "expired" && this.token !== null) {
          this.token = null;
          this.term.write(`\r\n\x1b[2m${t("terminal.expired")}\x1b[0m\r\n`);
          this.openTerminal();
          return;
        }
        this.termState = "failed";
        this.termError = { error: ev.error, detail: ev.detail };
        break;
      case "closed":
        for (const tab of this.tabs) if (tab !== this) {
          tab.clearSessionTimers();
          tab.sid = null;
          tab.state = "closed";
        }
        if (this.disposed) return;
        this.attempt.invalidate();
        clearTimeout(this.retryTimer);
        this.retryTimer = undefined;
        this.clearSessionTimers();
        // The emulator survives reconnects. Resume after bytes already queued
        // for display and let terminalOpened establish the new ACK baseline.
        if (ev.retry) {
          this.scheduleRetry(ev.reason);
        } else {
          this.sid = null;
          this.closedReason = ev.reason;
          if (ev.reason.kind === "codeChanged" || ev.reason.kind === "kicked") {
            this.resume = null;
            this.token = null;
          }
          this.state = "closed";
          this.emit();
        }
        return;
      default:
        return;
    }
    this.emit();
  }

  private scheduleAck() {
    if (this.processed - this.acked >= ACK_BYTES) {
      this.sendAck();
    } else if (this.ackTimer === undefined) {
      this.ackTimer = window.setTimeout(() => this.sendAck(), ACK_DELAY_MS);
    }
  }

  private sendAck() {
    clearTimeout(this.ackTimer);
    this.ackTimer = undefined;
    if (this.sid === null || this.termState !== "open" || this.processed <= this.acked) return;
    this.acked = this.processed;
    this.command({ cmd: "terminalAck", sid: this.sid, term: this.termId, offset: this.acked });
  }

  private input(data: string) {
    if (this.appLocked || this.disposed || this.sid === null || this.termState !== "open" || !data) return;
    if (data.length > MAX_PASTE) data = data.slice(0, cut(data, MAX_PASTE));
    for (const part of chunks(data, INPUT_CHUNK)) {
      this.command({ cmd: "terminalInput", sid: this.sid, term: this.termId, data: part });
    }
  }

  private scheduleResize() {
    clearTimeout(this.resizeTimer);
    this.resizeTimer = window.setTimeout(() => this.sendResize(), RESIZE_DELAY_MS);
  }

  private sendResize() {
    clearTimeout(this.resizeTimer);
    if (this.sid === null || this.termState !== "open") return;
    this.command({ cmd: "terminalResize", sid: this.sid, term: this.termId, size: this.size() });
  }

  private onKey(e: KeyboardEvent): boolean {
    if (this.appLocked) return false;
    if (e.type !== "keydown") return true;
    const mod = OS === "mac" ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
    if (!mod || e.altKey) return true;
    if (e.code === "KeyC" && (e.shiftKey || this.term.hasSelection())) {
      if (this.term.hasSelection()) void this.copySelection();
      e.preventDefault();
      return false;
    }
    if (e.code === "KeyV") return false;
    return true;
  }

  private async copySelection() {
    const text = this.term.getSelection();
    if (!text) return;
    await copyText(text);
    this.term.clearSelection();
    this.focus();
  }

  private async pasteClipboard() {
    if (this.appLocked || this.disposed) return;
    try {
      const text = await api.localClipboardText();
      if (!this.appLocked && !this.disposed && text) this.paste(text);
    } catch {
    }
    this.focus();
  }

  paste(text: string) {
    if (this.appLocked || this.disposed) return;
    this.term.paste(text.slice(0, cut(text, MAX_PASTE)));
  }

  attach(host: HTMLElement) {
    this.detach();
    this.host = host;
    host.appendChild(this.element);
    if (!this.opened) {
      this.term.open(this.element);
      this.opened = true;
    }
    this.resizeObs = new ResizeObserver(() => this.refit());
    this.resizeObs.observe(host);
    this.refit();
  }

  detach() {
    this.resizeObs?.disconnect();
    this.resizeObs = null;
    if (this.host && this.element.parentElement === this.host) this.host.removeChild(this.element);
    this.host = null;
  }

  private refit() {
    if (!this.host || this.host.clientWidth === 0 || this.host.clientHeight === 0) return;
    try {
      this.fit.fit();
    } catch {
    }
  }

  focus() {
    if (this.appLocked || this.disposed) return;
    this.term.focus();
  }

  setFontSize(size: number) {
    if (!(FONT_SIZES as readonly number[]).includes(size) || size === this.fontSize) return;
    this.fontSize = size;
    this.term.options.fontSize = size;
    try {
      globalThis.localStorage?.setItem(FONT_KEY, String(size));
    } catch {
    }
    this.refit();
    this.emit();
  }

  /** 切到这个标签时重新计算终端尺寸。 */
  setForeground(foreground: boolean) {
    if (foreground) queueMicrotask(() => this.refit());
  }

  private command(c: Command) {
    void api.command(c).catch(() => {});
  }
}

export function termErrorText(e: { error: TermError; detail: string | null }): string {
  return t(`terminal.error.${e.error}` as const, { detail: e.detail ?? "—" });
}
