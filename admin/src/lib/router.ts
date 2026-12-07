import { useCallback, useEffect, useState } from "react";

export const MANAGE_BASE = "/manage";

export interface RouteState {
  path: string;
  search: string;
  params: URLSearchParams;
}

const LEGACY_EXACT = new Set(["/login", "/register", "/forgot-password", "/setup"]);
const NON_REDIRECT_MANAGE_PATHS = new Set([
  "/manage",
  "/manage/login",
  "/manage/register",
  "/manage/forgot-password",
  "/manage/setup",
]);

export function normalizePath(pathname: string): string {
  const trimmed = pathname.replace(/\/+$/, "");
  return trimmed === "" ? "/" : trimmed;
}

export function parseLocation(pathname: string, search: string): RouteState {
  return {
    path: normalizePath(pathname),
    search,
    params: new URLSearchParams(search),
  };
}

export function getTicketParam(params: URLSearchParams): string | null {
  const val = (params.get("ticketId") || params.get("ticket") || "").trim();
  return val ? val : null;
}

export function isManagePath(path: string): boolean {
  return path === MANAGE_BASE || path.startsWith(`${MANAGE_BASE}/`);
}

export const SITE_PATHS = new Set<string>(["/", "/features", "/download"]);

export function isSitePath(path: string): boolean {
  return SITE_PATHS.has(path);
}

export function legacyToManagePath(path: string): string | null {
  if (
    LEGACY_EXACT.has(path) ||
    path === "/admin" ||
    path.startsWith("/admin/") ||
    path === "/account" ||
    path.startsWith("/account/")
  ) {
    return `${MANAGE_BASE}${path}`;
  }
  return null;
}

export function isAdminPath(path: string): boolean {
  return path === `${MANAGE_BASE}/admin` || path.startsWith(`${MANAGE_BASE}/admin/`);
}

export function defaultLandingPath(role: string): string {
  return role === "admin" ? `${MANAGE_BASE}/admin` : `${MANAGE_BASE}/account/devices`;
}

export function safeRedirectTarget(raw: string | null): string | null {
  if (!raw || !raw.startsWith("/") || raw.startsWith("//") || raw.includes("\\") || /[\x00-\x1f\x7f]/.test(raw)) {
    return null;
  }
  const qIdx = raw.indexOf("?");
  const rawPath = qIdx >= 0 ? raw.slice(0, qIdx) : raw;
  const query = qIdx >= 0 ? raw.slice(qIdx) : "";
  const norm = normalizePath(rawPath);
  const mapped = legacyToManagePath(norm) ?? norm;
  if (!isManagePath(mapped) || NON_REDIRECT_MANAGE_PATHS.has(mapped)) return null;
  return `${mapped}${query}`;
}

export function useRouter() {
  const [route, setRoute] = useState<RouteState>(() =>
    parseLocation(window.location.pathname, window.location.search),
  );

  useEffect(() => {
    const onPop = () => {
      setRoute(parseLocation(window.location.pathname, window.location.search));
    };
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, []);

  const navigate = useCallback((to: string, opts?: { replace?: boolean }) => {
    const url = new URL(to, window.location.origin);
    const full = `${url.pathname}${url.search}`;
    const next = parseLocation(url.pathname, url.search);
    if (opts?.replace) {
      window.history.replaceState(null, "", full);
    } else {
      window.history.pushState(null, "", full);
    }
    setRoute(next);
  }, []);

  return { route, navigate };
}
