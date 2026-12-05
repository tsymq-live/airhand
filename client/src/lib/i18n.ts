import { useSyncExternalStore } from "react";
import en from "../locales/en.ts";
import zh from "../locales/zh.ts";

export type Lang = "zh" | "en";

export type Params = Record<string, string | number | boolean>;
export type Msg = string | ((p: Params) => string);
export type MsgKey = keyof typeof zh;

const DICT: Record<Lang, Record<MsgKey, Msg>> = { zh, en };

export function langFromTag(tag: string | undefined | null): Lang {
  return /^zh(?:[-_.@]|$)/i.test(tag?.trim() ?? "") ? "zh" : "en";
}

function initialLang(): Lang {
  const injected = (globalThis as { __AIRHAND_LANG__?: unknown }).__AIRHAND_LANG__;
  if (injected === "zh" || injected === "en") return injected;
  return langFromTag(globalThis.navigator?.language);
}

let lang: Lang = initialLang();
const listeners = new Set<() => void>();

function applyDocument() {
  if (typeof document === "undefined") return;
  document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
  document.title = t("app.title");
}
applyDocument();

export const getLang = () => lang;

export function setLang(next: Lang) {
  if (next === lang) return;
  lang = next;
  applyDocument();
  for (const l of listeners) l();
}

function subscribe(fn: () => void) {
  listeners.add(fn);
  return () => void listeners.delete(fn);
}

export function t(key: MsgKey, params?: Params): string {
  const m = DICT[lang][key] ?? key;
  if (typeof m === "function") return m(params ?? {});
  if (!params) return m;
  return m.replace(/\{(\w+)\}/g, (all, k: string) => (k in params ? String(params[k]) : all));
}

export function useT(): typeof t {
  useSyncExternalStore(subscribe, getLang);
  return t;
}

export function useLang(): Lang {
  return useSyncExternalStore(subscribe, getLang);
}
