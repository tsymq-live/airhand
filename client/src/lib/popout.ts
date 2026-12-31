import { installTooltips } from "./tooltip";
import { api } from "./api";
import { pageFullscreen } from "./keyboard-lock";
import { OS } from "./platform";
import { watchVisibility } from "./visibility";

const READY_TIMEOUT_MS = 5000;
const READY_POLL_MS = 20;
const CLOSED_CHECK_MS = 500;
const FULLSCREEN_CHECK_MS = 250;
const FULLSCREEN_SETTLE_MS = 1500;

const WEB_FULLSCREEN = !(api.kind === "desktop" && OS === "mac");

type KeyboardLock = { unlock?: () => void };

let seq = 0;
const opened = new Set<Popout>();
if (typeof window !== "undefined") {
  window.addEventListener("pagehide", () => {
    for (const p of [...opened]) p.close();
  });
}

export class Popout {
  readonly label: string;
  readonly win: Window;
  doc!: Document;
  root!: HTMLDivElement;
  host!: HTMLDivElement;
  screen!: HTMLDivElement;
  ui!: HTMLDivElement;

  ready = false;
  closed = false;
  fullscreen = false;
  hidden = false;

  onReady: (() => void) | null = null;
  onClosed: (() => void) | null = null;
  onResize: (() => void) | null = null;
  /** 例如通过任务栏或 Alt+Tab 切回此窗口。 */
  onFocus: (() => void) | null = null;
  onVisibilityChange: (() => void) | null = null;
  onChange: (() => void) | null = null;

  private readonly abort = new AbortController();
  private readyTimer: ReturnType<typeof setTimeout> | undefined;
  private closedTimer: ReturnType<typeof setInterval> | undefined;
  private fsTimer: ReturnType<typeof setTimeout> | undefined;
  private fsAt = -Infinity;
  private lastViewport: { w: number; h: number } | null = null;

  private constructor(label: string, win: Window, title: string) {
    this.label = label;
    this.win = win;
    opened.add(this);
    this.closedTimer = setInterval(() => this.checkClosed(), CLOSED_CHECK_MS);
    this.waitReady(title);
  }

  static open(title: string, app?: { width: number; height: number }): Popout | null {
    // WebView2 不一定保留 features.size；给桌面端的 label 带原始像素，不用主窗口的 DPI 猜。
    const prefix = app ? `popout-app-${app.width}x${app.height}-` : "popout-";
    const label = `${prefix}${Date.now().toString(36)}-${(seq++).toString(36)}`;
    let features =
      api.kind === "desktop"
        ? "popup"
        : `popup,width=${Math.round(window.outerWidth * 0.8)},height=${Math.round(window.outerHeight * 0.8)}`;
    // 应用优先按原始像素打开，过大时等比缩到工作区内。之后用户可以自由移动、缩放。
    if (api.kind === "web" && app && app.width > 0 && app.height > 0) {
      const scale = Math.min(1 / (window.devicePixelRatio || 1),
        screen.availWidth * 0.9 / app.width, screen.availHeight * 0.85 / app.height);
      features = `popup,width=${Math.max(260, Math.round(app.width * scale))},height=${Math.max(160, Math.round(app.height * scale))}`;
    }
    let win: Window | null = null;
    try {
      win = window.open(`about:blank#${label}`, label, features);
    } catch (e) {
      console.warn("can't open a popout window", e);
    }
    return win ? new Popout(label, win, title) : null;
  }

  private waitReady(title: string) {
    const start = performance.now();
    const tick = () => {
      this.readyTimer = undefined;
      if (this.closed) return;
      let ok = false;
      try {
        ok = this.win.location.href.endsWith(`#${this.label}`) && this.win.document.readyState === "complete";
      } catch {
      }
      if (ok) return this.build(title);
      if (performance.now() - start > READY_TIMEOUT_MS) {
        console.warn("the popout window didn't load");
        this.close();
        return;
      }
      this.readyTimer = setTimeout(tick, READY_POLL_MS);
    };
    this.readyTimer = setTimeout(tick, 0);
  }

  private build(title: string) {
    const win = this.win;
    const doc = win.document;
    this.doc = doc;
    installTooltips(doc);
    doc.title = title;
    const html = doc.documentElement;
    html.lang = document.documentElement.lang;
    for (const c of document.documentElement.classList) if (c.startsWith("os-")) html.classList.add(c);
    for (const el of document.head.querySelectorAll('style, link[rel="stylesheet"]')) {
      const copy = doc.importNode(el, true);
      if (el instanceof HTMLLinkElement) (copy as HTMLLinkElement).href = el.href;
      doc.head.appendChild(copy);
    }
    const div = (cls: string) => {
      const d = doc.createElement("div");
      d.className = cls;
      return d;
    };
    this.root = div("popout");
    const stage = div("stage popout-stage");
    this.host = div("canvas-host");
    this.screen = div("remote-screen");
    this.screen.tabIndex = 0;
    this.ui = div("popout-ui");
    this.host.appendChild(this.screen);
    stage.appendChild(this.host);
    this.root.append(stage, this.ui);
    doc.body.appendChild(this.root);

    const signal = this.abort.signal;
    win.addEventListener("focus", () => this.onFocus?.(), { signal });
    const unVisibility = watchVisibility(doc, (hidden) => {
      this.hidden = hidden;
      this.onVisibilityChange?.();
    }, api.frame?.visibilityWindow(this.label));
    signal.addEventListener("abort", unVisibility, { once: true });
    const Observer = (win as unknown as typeof globalThis).ResizeObserver;
    const observer = new Observer(() => this.onResize?.());
    observer.observe(this.host);
    signal.addEventListener("abort", () => observer.disconnect());
    this.watchDpr();
    win.addEventListener("resize", () => this.scheduleFullscreenCheck(), { signal });
    doc.addEventListener(
      "fullscreenchange",
      () => {
        if (WEB_FULLSCREEN && this.fullscreen && !doc.fullscreenElement) void this.setFullscreen(false);
      },
      { signal },
    );
    win.addEventListener(
      "keydown",
      (e) => {
        if (e.key === "F5" || ((e.ctrlKey || e.metaKey) && ["r", "p", "f", "g", "j", "u"].includes(e.key.toLowerCase()))) {
          e.preventDefault();
        }
      },
      { signal },
    );
    win.addEventListener("contextmenu", (e) => e.preventDefault(), { signal });
    win.addEventListener("dragover", (e) => e.preventDefault(), { signal });
    win.addEventListener("drop", (e) => e.preventDefault(), { signal });
    win.addEventListener("pagehide", () => this.checkClosed(true), { signal });

    this.ready = true;
    this.onReady?.();
  }

  private watchDpr() {
    if (this.closed) return;
    const mq = this.win.matchMedia(`(resolution: ${this.win.devicePixelRatio}dppx)`);
    mq.addEventListener(
      "change",
      () => {
        this.onResize?.();
        this.watchDpr();
      },
      { once: true, signal: this.abort.signal },
    );
  }

  private checkClosed(gone = false) {
    if (this.closed) return;
    let replaced = false;
    try {
      replaced = this.ready && this.win.document !== this.doc;
    } catch {
      replaced = true;
    }
    if (gone || this.win.closed || replaced) this.close();
  }

  get viewport(): { w: number; h: number } | null {
    if (!this.ready || this.closed) return this.lastViewport;
    const r = this.host.getBoundingClientRect();
    const dpr = this.dpr;
    if (r.width > 0 && r.height > 0) {
      this.lastViewport = { w: Math.max(1, Math.round(r.width * dpr)), h: Math.max(1, Math.round(r.height * dpr)) };
    }
    return this.lastViewport;
  }

  get dpr(): number {
    return this.win.devicePixelRatio || 1;
  }

  private minimizedByHost = false;
  private appWindowChange = Promise.resolve();

  followAppMinimize(minimized: boolean) {
    const change = api.popouts?.setAppMinimized;
    if (!change || !this.label.startsWith("popout-app-")) return;
    // Serialize rapid minimize/restore events. Leave manually minimized windows alone.
    this.appWindowChange = this.appWindowChange.then(async () => {
      if (this.closed || this.minimizedByHost === minimized) return;
      const changed = await change(this.label, minimized);
      this.minimizedByHost = minimized && changed;
    }).catch((error) => console.warn("Cannot synchronize remote app window", error));
  }

  setTitle(title: string) {
    if (this.ready && !this.closed && this.doc.title !== title) this.doc.title = title;
  }

  focus() {
    if (this.closed) return;
    if (api.popouts) void api.popouts.focus(this.label).catch(() => this.win.focus());
    else this.win.focus();
    if (this.ready) this.screen.focus({ preventScroll: true });
  }

  async setFullscreen(on: boolean) {
    if (!this.ready || this.closed) return;
    this.fsAt = performance.now();
    this.applyFullscreenFlag(on);
    if (WEB_FULLSCREEN) await pageFullscreen(this.doc).setImmersive(on);
    if (this.closed) return;
    await api.popouts?.setFullscreen(this.label, on).catch(() => {});
    this.fsAt = performance.now();
    this.screen.focus({ preventScroll: true });
  }

  private applyFullscreenFlag(on: boolean) {
    if (this.fullscreen === on) return;
    this.fullscreen = on;
    this.root.classList.toggle("immersive", on);
    this.onChange?.();
  }

  private scheduleFullscreenCheck() {
    const frames = api.popouts;
    if (!frames) return;
    clearTimeout(this.fsTimer);
    this.fsTimer = setTimeout(() => {
      if (this.closed || performance.now() - this.fsAt < FULLSCREEN_SETTLE_MS) return;
      void frames.isFullscreen(this.label).then((on) => {
        if (this.closed || on === this.fullscreen || performance.now() - this.fsAt < FULLSCREEN_SETTLE_MS) return;
        if (on) this.applyFullscreenFlag(true);
        else void this.setFullscreen(false);
      }).catch(() => {});
    }, FULLSCREEN_CHECK_MS);
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    opened.delete(this);
    clearTimeout(this.readyTimer);
    this.readyTimer = undefined;
    clearInterval(this.closedTimer);
    clearTimeout(this.fsTimer);
    this.abort.abort();
    if (this.doc) {
      try {
        (this.win.navigator as Navigator & { keyboard?: KeyboardLock }).keyboard?.unlock?.();
      } catch {
      }
    }
    if (!this.win.closed) {
      if (api.popouts) {
        void api.popouts.close(this.label).catch(() => {
          try { this.win.close(); } catch {}
        });
      } else {
        try { this.win.close(); } catch {}
      }
    }
    this.onClosed?.();
  }
}

export function relockPopouts() {
  for (const p of opened) {
    if (p.ready && !p.closed && p.doc) pageFullscreen(p.doc).relock();
  }
}
