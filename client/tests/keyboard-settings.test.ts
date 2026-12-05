import assert from "node:assert/strict";
import { test } from "node:test";
import {
  applyMacRemotePreset,
  buildModifierMap,
  classifyHotkey,
  defaultKeyboardSettings,
  formatHotkeyLabel,
  keyboardLockCodes,
} from "../src/lib/keyboard-settings.ts";

test("applyMacRemotePreset presets and custom preservation", () => {
  const base = defaultKeyboardSettings().mac;
  const swapCtrl = applyMacRemotePreset(base, "swapCtrlCmd");
  assert.equal(swapCtrl.remotePreset, "swapCtrlCmd");
  assert.equal(swapCtrl.remoteCtrl, "meta");
  assert.equal(swapCtrl.remoteMeta, "ctrl");
  assert.equal(swapCtrl.remoteAlt, "alt");

  const swapAlt = applyMacRemotePreset(base, "swapAltCmd");
  assert.equal(swapAlt.remoteAlt, "meta");
  assert.equal(swapAlt.remoteMeta, "alt");

  const custom = applyMacRemotePreset(
    { ...swapCtrl, remoteCapsLock: "ctrl" },
    "custom",
  );
  assert.equal(custom.remotePreset, "custom");
  assert.equal(custom.remoteCtrl, "meta");
  assert.equal(custom.remoteCapsLock, "ctrl");
});

test("buildModifierMap handles remote mac presets, legacy swap, capsLock, and local mac modes", () => {
  const def = defaultKeyboardSettings().mac;

  // Legacy per-device swapCtrlCommand applies only when preset is default
  const legacyMap = buildModifierMap({
    localIsMac: false,
    remotePlatform: "mac",
    mac: def,
    legacySwapCtrlCmd: true,
  });
  assert.equal(legacyMap.get("ControlLeft"), "MetaLeft");
  assert.equal(legacyMap.get("MetaRight"), "ControlRight");

  // Explicit swapAltCmd overrides legacy swap
  const altCmd = applyMacRemotePreset(def, "swapAltCmd");
  const altMap = buildModifierMap({
    localIsMac: false,
    remotePlatform: "mac",
    mac: altCmd,
    legacySwapCtrlCmd: true,
  });
  assert.equal(altMap.get("AltLeft"), "MetaLeft");
  assert.equal(altMap.get("MetaRight"), "AltRight");
  assert.equal(altMap.has("ControlLeft"), false);

  // CapsLock mapped to Ctrl
  const capsToCtrl = buildModifierMap({
    localIsMac: false,
    remotePlatform: "mac",
    mac: {
      ...def,
      remotePreset: "custom",
      remoteCapsLock: "ctrl",
    },
  });
  assert.equal(capsToCtrl.get("CapsLock"), "ControlLeft");

  // Local macOS -> Windows/Linux
  const winMap = buildModifierMap({
    localIsMac: true,
    remotePlatform: "windows",
    mac: {
      ...def,
      localMacCmdMode: "cmdToCtrl",
      localMacOptMode: "meta",
    },
  });
  assert.equal(winMap.get("MetaLeft"), "ControlLeft");
  assert.equal(winMap.get("MetaRight"), "ControlRight");
  assert.equal(winMap.get("AltLeft"), "MetaLeft");
  assert.equal(winMap.has("ControlLeft"), false);
});

test("classifyHotkey honors master switch, per-hotkey toggles, console shortcuts, and custom rules", () => {
  const cfg = defaultKeyboardSettings();

  // Default: Alt+Tab passes through, Ctrl+T stays local console in desktop app
  assert.equal(
    classifyHotkey({ code: "Tab", altKey: true }, cfg, { isDesktopApp: true, isMacLocal: false }),
    "passthrough",
  );
  assert.equal(
    classifyHotkey({ code: "KeyT", ctrlKey: true }, cfg, { isDesktopApp: true, isMacLocal: false }),
    "local-console",
  );
  assert.equal(
    classifyHotkey({ code: "KeyT", ctrlKey: true }, cfg, { isDesktopApp: false, isMacLocal: false }),
    "passthrough",
  );

  // Master switch off: system hotkeys become local-system, F11 becomes local-fullscreen
  const off = { ...cfg, passthrough: { ...cfg.passthrough, enabled: false } };
  assert.equal(
    classifyHotkey({ code: "Tab", altKey: true }, off, { isDesktopApp: true, isMacLocal: false }),
    "local-system",
  );
  assert.equal(
    classifyHotkey({ code: "F11" }, off, { isDesktopApp: true, isMacLocal: false }),
    "local-fullscreen",
  );
  assert.equal(
    classifyHotkey({ code: "Escape" }, off, { isDesktopApp: true, isMacLocal: false }),
    "local-system",
  );

  // Custom rule overrides built-in behavior (first match wins)
  const customCfg = {
    ...off,
    customHotkeys: [
      {
        id: "r1",
        code: "Space",
        ctrl: false,
        alt: false,
        shift: false,
        meta: true,
        action: "passthrough" as const,
        enabled: true,
      },
      {
        id: "r2",
        code: "KeyK",
        ctrl: true,
        alt: false,
        shift: true,
        meta: false,
        action: "local" as const,
        enabled: true,
      },
    ],
  };
  assert.equal(
    classifyHotkey({ code: "Space", metaKey: true }, customCfg, { isDesktopApp: true, isMacLocal: true }),
    "passthrough",
  );
  assert.equal(
    classifyHotkey({ code: "KeyK", ctrlKey: true, shiftKey: true }, customCfg, { isDesktopApp: true, isMacLocal: false }),
    "local-system",
  );
});

test("keyboardLockCodes and formatHotkeyLabel", () => {
  const cfg = defaultKeyboardSettings();
  const codes = keyboardLockCodes(cfg);
  assert.ok(codes.includes("MetaLeft"));
  assert.ok(codes.includes("Escape"));
  assert.ok(!codes.includes("KeyT"));

  const disabled = { ...cfg, passthrough: { ...cfg.passthrough, enabled: false } };
  assert.deepEqual(keyboardLockCodes(disabled), []);

  assert.equal(
    formatHotkeyLabel({ code: "KeyK", ctrl: true, alt: true, shift: false, meta: false }, false),
    "Ctrl + Alt + K",
  );
  assert.equal(
    formatHotkeyLabel({ code: "Space", ctrl: false, alt: false, shift: false, meta: true }, true),
    "Cmd + Space",
  );
});
