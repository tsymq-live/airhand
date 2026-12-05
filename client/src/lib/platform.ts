import { api } from "./api";

export type Os = "mac" | "win" | "linux";

const ua = typeof navigator === "undefined" ? "" : navigator.platform || navigator.userAgent;

export const OS: Os = /Mac/.test(ua) ? "mac" : /Win/.test(ua) ? "win" : "linux";

export const NATIVE_WINDOW_BUTTONS = api.frame !== null && OS === "mac";

export function markPlatform() {
  document.documentElement.classList.add(api.frame ? `os-${OS}` : "os-web");
}
