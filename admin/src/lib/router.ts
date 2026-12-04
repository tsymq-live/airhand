import { useCallback, useEffect, useState } from "react";

export interface RouteState {
  path: string;
  search: string;
  params: URLSearchParams;
}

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

export function isAdminPath(path: string): boolean {
  return path === "/admin" || path.startsWith("/admin/");
}

export function defaultLandingPath(role: string): string {
  return role === "admin" ? "/admin" : "/account/devices";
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
