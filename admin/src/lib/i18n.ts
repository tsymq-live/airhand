import { createContext, useContext } from "react";
import { en } from "../locales/en.ts";
import { zh, type LocaleMessages } from "../locales/zh.ts";
import { ApiRequestError } from "./api.ts";

export type Lang = "zh" | "en";

export const dictionaries: Record<Lang, LocaleMessages> = {
  zh,
  en,
};

export function detectInitialLang(): Lang {
  if (typeof window === "undefined") return "zh";
  const saved = window.localStorage.getItem("airhand_admin_lang");
  if (saved === "zh" || saved === "en") return saved;
  return window.navigator.language.toLowerCase().startsWith("zh") ? "zh" : "en";
}

export function apiErrorMessage(err: unknown, t: LocaleMessages): string {
  if (err instanceof ApiRequestError) {
    const map = t.errors as Record<string, string>;
    if (err.code in map) {
      return map[err.code];
    }
    return t.errors.generic.replace("{msg}", err.message);
  }
  if (err instanceof Error) {
    return t.errors.generic.replace("{msg}", err.message);
  }
  return t.errors.generic.replace("{msg}", String(err));
}

export interface I18nCtx {
  lang: Lang;
  setLang: (lang: Lang) => void;
  t: LocaleMessages;
}

export const I18nContext = createContext<I18nCtx>({
  lang: "zh",
  setLang: () => {},
  t: zh,
});

export function useI18n(): I18nCtx {
  return useContext(I18nContext);
}
