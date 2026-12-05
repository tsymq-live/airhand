// 键盘与热键设置：热键穿透（系统热键 / 控制台标签热键 / 自定义规则）、macOS 键位映射、Keyboard Lock。
import type { Platform } from "./api";

export type ModifierTarget = "ctrl" | "alt" | "meta" | "capsLock";
export type MacRemotePreset = "default" | "swapCtrlCmd" | "swapAltCmd" | "custom";
export type LocalMacCmdMode = "default" | "swapCtrlCmd" | "cmdToCtrl";
export type LocalMacOptMode = "alt" | "meta";
export type CustomHotkeyAction = "passthrough" | "local";

export interface CustomHotkeyRule {
  id: string;
  code: string;
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  meta: boolean;
  action: CustomHotkeyAction;
  enabled: boolean;
}

export interface HotkeyPassthroughSettings {
  enabled: boolean;
  altTab: boolean;
  metaKey: boolean;
  altF4: boolean;
  printScreen: boolean;
  ctrlShiftEsc: boolean;
  f11: boolean;
  spotlight: boolean;
  escape: boolean;
  consoleTabSwitch: boolean;
  consoleTabManage: boolean;
}

export interface MacKeymapSettings {
  remotePreset: MacRemotePreset;
  remoteCtrl: ModifierTarget;
  remoteAlt: ModifierTarget;
  remoteMeta: ModifierTarget;
  remoteCapsLock: ModifierTarget;
  localMacCmdMode: LocalMacCmdMode;
  localMacOptMode: LocalMacOptMode;
}

export interface KeyboardSettings {
  passthrough: HotkeyPassthroughSettings;
  mac: MacKeymapSettings;
  customHotkeys: CustomHotkeyRule[];
}

export type HotkeyAction =
  | "passthrough"
  | "local-system"
  | "local-console"
  | "local-fullscreen";

export interface KeyEventLike {
  code: string;
  key?: string;
  ctrlKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  metaKey?: boolean;
  repeat?: boolean;
}

export const DEFAULT_HOTKEY_PASSTHROUGH: HotkeyPassthroughSettings = {
  enabled: true,
  altTab: true,
  metaKey: true,
  altF4: true,
  printScreen: true,
  ctrlShiftEsc: true,
  f11: true,
  spotlight: true,
  escape: true,
  consoleTabSwitch: false,
  consoleTabManage: false,
};

export const DEFAULT_MAC_KEYMAP: MacKeymapSettings = {
  remotePreset: "default",
  remoteCtrl: "ctrl",
  remoteAlt: "alt",
  remoteMeta: "meta",
  remoteCapsLock: "capsLock",
  localMacCmdMode: "default",
  localMacOptMode: "alt",
};

export const DEFAULT_KEYBOARD_SETTINGS: KeyboardSettings = {
  passthrough: DEFAULT_HOTKEY_PASSTHROUGH,
  mac: DEFAULT_MAC_KEYMAP,
  customHotkeys: [],
};

export function defaultKeyboardSettings(): KeyboardSettings {
  return {
    passthrough: { ...DEFAULT_HOTKEY_PASSTHROUGH },
    mac: { ...DEFAULT_MAC_KEYMAP },
    customHotkeys: [],
  };
}

function normMod(v: unknown, fallback: ModifierTarget): ModifierTarget {
  return v === "ctrl" || v === "alt" || v === "meta" || v === "capsLock" ? v : fallback;
}

export function applyMacRemotePreset(
  mac: MacKeymapSettings,
  preset: MacRemotePreset,
): MacKeymapSettings {
  switch (preset) {
    case "default":
      return {
        ...mac,
        remotePreset: "default",
        remoteCtrl: "ctrl",
        remoteAlt: "alt",
        remoteMeta: "meta",
        remoteCapsLock: "capsLock",
      };
    case "swapCtrlCmd":
      return {
        ...mac,
        remotePreset: "swapCtrlCmd",
        remoteCtrl: "meta",
        remoteAlt: "alt",
        remoteMeta: "ctrl",
        remoteCapsLock: "capsLock",
      };
    case "swapAltCmd":
      return {
        ...mac,
        remotePreset: "swapAltCmd",
        remoteCtrl: "ctrl",
        remoteAlt: "meta",
        remoteMeta: "alt",
        remoteCapsLock: "capsLock",
      };
    case "custom":
      return {
        ...mac,
        remotePreset: "custom",
      };
  }
}

export function sanitizeKeyboardSettings(raw?: Partial<KeyboardSettings> | null): KeyboardSettings {
  const def = defaultKeyboardSettings();
  if (!raw || typeof raw !== "object") return def;
  const pt = (raw.passthrough ?? {}) as Partial<HotkeyPassthroughSettings>;
  const passthrough: HotkeyPassthroughSettings = {
    enabled: pt.enabled ?? def.passthrough.enabled,
    altTab: pt.altTab ?? def.passthrough.altTab,
    metaKey: pt.metaKey ?? def.passthrough.metaKey,
    altF4: pt.altF4 ?? def.passthrough.altF4,
    printScreen: pt.printScreen ?? def.passthrough.printScreen,
    ctrlShiftEsc: pt.ctrlShiftEsc ?? def.passthrough.ctrlShiftEsc,
    f11: pt.f11 ?? def.passthrough.f11,
    spotlight: pt.spotlight ?? def.passthrough.spotlight,
    escape: pt.escape ?? def.passthrough.escape,
    consoleTabSwitch: pt.consoleTabSwitch ?? def.passthrough.consoleTabSwitch,
    consoleTabManage: pt.consoleTabManage ?? def.passthrough.consoleTabManage,
  };
  const m = (raw.mac ?? {}) as Partial<MacKeymapSettings>;
  const preset: MacRemotePreset =
    m.remotePreset === "default" ||
    m.remotePreset === "swapCtrlCmd" ||
    m.remotePreset === "swapAltCmd" ||
    m.remotePreset === "custom"
      ? m.remotePreset
      : "default";
  const baseMac: MacKeymapSettings = {
    remotePreset: preset,
    remoteCtrl: normMod(m.remoteCtrl, "ctrl"),
    remoteAlt: normMod(m.remoteAlt, "alt"),
    remoteMeta: normMod(m.remoteMeta, "meta"),
    remoteCapsLock: normMod(m.remoteCapsLock, "capsLock"),
    localMacCmdMode:
      m.localMacCmdMode === "swapCtrlCmd" || m.localMacCmdMode === "cmdToCtrl"
        ? m.localMacCmdMode
        : "default",
    localMacOptMode: m.localMacOptMode === "meta" ? "meta" : "alt",
  };
  const mac = preset === "custom" ? baseMac : applyMacRemotePreset(baseMac, preset);
  const customHotkeys: CustomHotkeyRule[] = Array.isArray(raw.customHotkeys)
    ? raw.customHotkeys
        .filter((r): r is CustomHotkeyRule => Boolean(r && typeof r.code === "string" && r.code.trim()))
        .slice(0, 64)
        .map((r, i) => ({
          id: typeof r.id === "string" && r.id.trim() ? r.id.trim() : `rule-${i + 1}`,
          code: r.code.trim(),
          ctrl: Boolean(r.ctrl),
          alt: Boolean(r.alt),
          shift: Boolean(r.shift),
          meta: Boolean(r.meta),
          action: r.action === "local" ? "local" : "passthrough",
          enabled: r.enabled !== false,
        }))
    : [];
  return { passthrough, mac, customHotkeys };
}

function targetCode(target: ModifierTarget, side: "Left" | "Right"): string {
  switch (target) {
    case "ctrl":
      return `Control${side}`;
    case "alt":
      return `Alt${side}`;
    case "meta":
      return `Meta${side}`;
    case "capsLock":
      return "CapsLock";
  }
}

/**
 * 构造物理键码 → 远端键码的修饰键映射表（不包含恒等映射）。
 */
export function buildModifierMap(opts: {
  localIsMac: boolean;
  remotePlatform: Platform | null;
  mac: MacKeymapSettings;
  legacySwapCtrlCmd?: boolean;
}): ReadonlyMap<string, string> {
  const map = new Map<string, string>();
  const setIfMapped = (from: string, to: string) => {
    if (from !== to) map.set(from, to);
  };

  if (opts.remotePlatform === "mac") {
    if (opts.mac.remotePreset === "default" && opts.legacySwapCtrlCmd) {
      map.set("ControlLeft", "MetaLeft");
      map.set("ControlRight", "MetaRight");
      map.set("MetaLeft", "ControlLeft");
      map.set("MetaRight", "ControlRight");
      return map;
    }
    const eff =
      opts.mac.remotePreset === "custom"
        ? opts.mac
        : applyMacRemotePreset(opts.mac, opts.mac.remotePreset);
    setIfMapped("ControlLeft", targetCode(eff.remoteCtrl, "Left"));
    setIfMapped("ControlRight", targetCode(eff.remoteCtrl, "Right"));
    setIfMapped("AltLeft", targetCode(eff.remoteAlt, "Left"));
    setIfMapped("AltRight", targetCode(eff.remoteAlt, "Right"));
    setIfMapped("MetaLeft", targetCode(eff.remoteMeta, "Left"));
    setIfMapped("MetaRight", targetCode(eff.remoteMeta, "Right"));
    setIfMapped("CapsLock", targetCode(eff.remoteCapsLock, "Left"));
    return map;
  }

  if (opts.localIsMac) {
    if (opts.mac.localMacCmdMode === "swapCtrlCmd") {
      map.set("ControlLeft", "MetaLeft");
      map.set("ControlRight", "MetaRight");
      map.set("MetaLeft", "ControlLeft");
      map.set("MetaRight", "ControlRight");
    } else if (opts.mac.localMacCmdMode === "cmdToCtrl") {
      map.set("MetaLeft", "ControlLeft");
      map.set("MetaRight", "ControlRight");
    }
    if (opts.mac.localMacOptMode === "meta") {
      map.set("AltLeft", "MetaLeft");
      map.set("AltRight", "MetaRight");
    }
  }

  return map;
}

/**
 * 判定远程画面获得焦点时，某一快捷键是穿透到远端还是留给本机/控制台处理。
 */
export function classifyHotkey(
  e: KeyEventLike,
  settings: KeyboardSettings,
  ctx: { isDesktopApp: boolean; isMacLocal: boolean },
): HotkeyAction {
  const code = e.code;
  const ctrl = Boolean(e.ctrlKey);
  const alt = Boolean(e.altKey);
  const shift = Boolean(e.shiftKey);
  const meta = Boolean(e.metaKey);

  for (const rule of settings.customHotkeys) {
    if (!rule.enabled) continue;
    if (
      rule.code === code &&
      rule.ctrl === ctrl &&
      rule.alt === alt &&
      rule.shift === shift &&
      rule.meta === meta
    ) {
      return rule.action === "local" ? "local-system" : "passthrough";
    }
  }

  const pt = settings.passthrough;
  const isConsoleSwitch =
    ctx.isDesktopApp &&
    ctrl &&
    !alt &&
    !meta &&
    (code === "Tab" ||
      code === "PageUp" ||
      code === "PageDown" ||
      (/^Digit[1-9]$/.test(code) && !shift));
  if (isConsoleSwitch) {
    return pt.enabled && pt.consoleTabSwitch ? "passthrough" : "local-console";
  }

  const isConsoleManage =
    ctx.isDesktopApp &&
    ctrl &&
    !alt &&
    !meta &&
    (code === "KeyT" || (code === "KeyW" && !shift));
  if (isConsoleManage) {
    return pt.enabled && pt.consoleTabManage ? "passthrough" : "local-console";
  }

  if (code === "F11" && !ctrl && !alt && !shift && !meta) {
    return pt.enabled && pt.f11 ? "passthrough" : "local-fullscreen";
  }

  const isAltTab =
    (code === "Tab" && alt && !ctrl && !meta) ||
    (ctx.isMacLocal && code === "Tab" && meta && !ctrl && !alt);
  if (isAltTab) {
    return pt.enabled && pt.altTab ? "passthrough" : "local-system";
  }

  const isMetaKey = (code === "MetaLeft" || code === "MetaRight") && !ctrl && !alt && !shift;
  if (isMetaKey) {
    return pt.enabled && pt.metaKey ? "passthrough" : "local-system";
  }

  const isAltF4 =
    (code === "F4" && alt && !ctrl && !meta) ||
    (ctx.isMacLocal && code === "KeyQ" && meta && !ctrl && !alt && !shift);
  if (isAltF4) {
    return pt.enabled && pt.altF4 ? "passthrough" : "local-system";
  }

  if (code === "PrintScreen") {
    return pt.enabled && pt.printScreen ? "passthrough" : "local-system";
  }

  if (code === "Escape" && ctrl && shift && !alt && !meta) {
    return pt.enabled && pt.ctrlShiftEsc ? "passthrough" : "local-system";
  }

  if (ctx.isMacLocal && code === "Space" && meta && !ctrl && !alt) {
    return pt.enabled && pt.spotlight ? "passthrough" : "local-system";
  }

  if (code === "Escape" && !ctrl && !alt && !shift && !meta) {
    return pt.enabled && pt.escape ? "passthrough" : "local-system";
  }

  return "passthrough";
}

/**
 * 全屏时向浏览器 Keyboard Lock API 申请锁定的物理键位列表。
 */
export function keyboardLockCodes(settings: KeyboardSettings): string[] {
  const pt = settings.passthrough;
  if (!pt.enabled) return [];

  const codes = new Set<string>();
  if (pt.altTab) {
    codes.add("Tab");
    codes.add("AltLeft");
    codes.add("AltRight");
  }
  if (pt.metaKey) {
    codes.add("MetaLeft");
    codes.add("MetaRight");
  }
  if (pt.altF4) {
    codes.add("F4");
    codes.add("AltLeft");
    codes.add("AltRight");
    codes.add("KeyQ");
  }
  if (pt.printScreen) {
    codes.add("PrintScreen");
  }
  if (pt.ctrlShiftEsc) {
    codes.add("Escape");
    codes.add("ControlLeft");
    codes.add("ControlRight");
    codes.add("ShiftLeft");
    codes.add("ShiftRight");
  }
  if (pt.f11) {
    codes.add("F11");
  }
  if (pt.spotlight) {
    codes.add("Space");
    codes.add("MetaLeft");
    codes.add("MetaRight");
  }
  if (pt.escape) {
    codes.add("Escape");
  }
  if (pt.consoleTabSwitch) {
    codes.add("Tab");
    codes.add("PageUp");
    codes.add("PageDown");
    for (let i = 1; i <= 9; i++) codes.add(`Digit${i}`);
  }
  if (pt.consoleTabManage) {
    codes.add("KeyT");
    codes.add("KeyW");
  }
  for (const rule of settings.customHotkeys) {
    if (rule.enabled && rule.action === "passthrough" && rule.code) {
      codes.add(rule.code);
    }
  }
  return [...codes];
}

const KEY_LABELS: Record<string, string> = {
  Escape: "Esc",
  Space: "Space",
  PrintScreen: "PrtSc",
  CapsLock: "CapsLock",
  Tab: "Tab",
  Enter: "Enter",
  Backspace: "Backspace",
  Delete: "Del",
  Insert: "Ins",
  Home: "Home",
  End: "End",
  PageUp: "PgUp",
  PageDown: "PgDn",
  ArrowUp: "↑",
  ArrowDown: "↓",
  ArrowLeft: "←",
  ArrowRight: "→",
  MetaLeft: "MetaLeft",
  MetaRight: "MetaRight",
  ControlLeft: "CtrlLeft",
  ControlRight: "CtrlRight",
  AltLeft: "AltLeft",
  AltRight: "AltRight",
  ShiftLeft: "ShiftLeft",
  ShiftRight: "ShiftRight",
};

function shortCodeLabel(code: string, isMac: boolean): string {
  if (code.startsWith("Key") && code.length === 4) return code.slice(3);
  if (code.startsWith("Digit") && code.length === 6) return code.slice(5);
  if (code.startsWith("Numpad")) return `Num${code.slice(6)}`;
  if (code === "MetaLeft" || code === "MetaRight") return isMac ? "Cmd" : "Win";
  return KEY_LABELS[code] ?? code;
}

export function formatHotkeyLabel(
  rule: Pick<CustomHotkeyRule, "code" | "ctrl" | "alt" | "shift" | "meta">,
  isMac = false,
): string {
  const parts: string[] = [];
  if (rule.ctrl) parts.push("Ctrl");
  if (rule.alt) parts.push(isMac ? "Opt" : "Alt");
  if (rule.shift) parts.push("Shift");
  if (rule.meta) parts.push(isMac ? "Cmd" : "Win");
  const main = shortCodeLabel(rule.code, isMac);
  if (
    !((main === "Win" || main === "Cmd") && rule.meta && parts.length === 1) &&
    main !== ""
  ) {
    parts.push(main);
  }
  return parts.join(" + ");
}
