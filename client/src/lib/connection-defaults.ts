import type { MouseMode } from "./api";
import type { ShortcutMode } from "./keyboard-lock";

export type Defaults = { fullscreen?: boolean; shortcut?: ShortcutMode; mouse?: MouseMode; clipboard?: boolean; audio?: boolean };
const key = (code: string) => "airhand.connection.v1." + (code.replace(/\s/g, "") || "default");

export function readDefaults(code = ""): Defaults {
  try {
    const raw = JSON.parse(localStorage.getItem(key(code)) ?? "{}");
    const values: Defaults = {};
    for (const k of ["fullscreen", "audio", "clipboard"] as const)
      if (typeof raw[k] === "boolean") values[k] = raw[k];
    if (["auto","desktop","game"].includes(raw.mouse)) values.mouse = raw.mouse;
    if (["fullscreen","focus","local"].includes(raw.shortcut)) values.shortcut = raw.shortcut;
    return values;
  } catch { return {}; }
}

export function writeDefaults(code: string, value: Defaults) {
  localStorage.setItem(key(code), JSON.stringify(value));
}
