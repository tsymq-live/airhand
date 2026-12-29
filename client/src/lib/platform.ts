import { api } from "./api";

export type Os = "mac" | "win" | "linux";
export type WindowRole = "main" | "remote";

const ua = typeof navigator === "undefined" ? "" : navigator.platform || navigator.userAgent;

export const OS: Os = /Mac/.test(ua) ? "mac" : /Win/.test(ua) ? "win" : "linux";

export const WINDOW_ROLE: WindowRole =
  typeof globalThis !== "undefined" &&
  (globalThis as { __AIRHAND_WINDOW__?: unknown }).__AIRHAND_WINDOW__ === "remote"
    ? "remote"
    : "main";

export const SESSION_TOOL = (globalThis as { __AIRHAND_TOOL__?: "files" | "ports" }).__AIRHAND_TOOL__;
export const IS_REMOTE_WINDOW = WINDOW_ROLE === "remote";

export const NATIVE_WINDOW_BUTTONS = api.frame !== null && OS === "mac";

export const APP_VERSION: string = typeof __APP_VERSION__ === "string" ? __APP_VERSION__ : "—";

export function markPlatform() {
  document.documentElement.classList.add(api.frame ? `os-${OS}` : "os-web");
  if (IS_REMOTE_WINDOW) document.documentElement.classList.add("win-remote");
}
