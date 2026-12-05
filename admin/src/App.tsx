import { useCallback, useEffect, useMemo, useState } from "react";
import { Layout, type ThemeMode } from "./components/Layout";
import { ToastProvider, useToast } from "./components/Toast";
import { api, ApiRequestError } from "./lib/api";
import {
  apiErrorMessage,
  detectInitialLang,
  dictionaries,
  I18nContext,
  useI18n,
  type Lang,
} from "./lib/i18n";
import {
  defaultLandingPath,
  getTicketParam,
  isAdminPath,
  useRouter,
} from "./lib/router";
import type { HealthInfo, UserRecord } from "./lib/types";
import { AccountSecurityPage } from "./pages/account/AccountSecurityPage";
import { MyConnectionsPage } from "./pages/account/MyConnectionsPage";
import { MyDevicesPage } from "./pages/account/MyDevicesPage";
import { DevicesPage } from "./pages/admin/DevicesPage";
import { InvitesPage } from "./pages/admin/InvitesPage";
import { LogsPage } from "./pages/admin/LogsPage";
import { NodesPage } from "./pages/admin/NodesPage";
import { OverviewPage } from "./pages/admin/OverviewPage";
import { SessionsPage } from "./pages/admin/SessionsPage";
import { SettingsPage } from "./pages/admin/SettingsPage";
import { UsersPage } from "./pages/admin/UsersPage";
import { ForgotPasswordPage } from "./pages/auth/ForgotPasswordPage";
import { LoginPage } from "./pages/auth/LoginPage";
import { RegisterPage } from "./pages/auth/RegisterPage";
import { SetupPage } from "./pages/auth/SetupPage";

const THEME_KEY = "airhand_admin_theme";
const LANG_KEY = "airhand_admin_lang";

function detectInitialTheme(): ThemeMode {
  if (typeof window === "undefined") return "light";
  const saved = window.localStorage.getItem(THEME_KEY);
  return saved === "dark" ? "dark" : "light";
}

function safeRedirectTarget(raw: string | null): string | null {
  if (!raw) return null;
  if (!raw.startsWith("/") || raw.startsWith("//")) return null;
  if (
    raw === "/login" ||
    raw.startsWith("/login?") ||
    raw === "/register" ||
    raw.startsWith("/register?") ||
    raw === "/forgot-password" ||
    raw.startsWith("/forgot-password?") ||
    raw === "/setup" ||
    raw.startsWith("/setup?")
  ) {
    return null;
  }
  return raw;
}

function AppInner({
  theme,
  onToggleTheme,
}: {
  theme: ThemeMode;
  onToggleTheme: () => void;
}) {
  const { t } = useI18n();
  const { toast } = useToast();
  const { route, navigate } = useRouter();

  const [booting, setBooting] = useState(true);
  const [bootError, setBootError] = useState<string | null>(null);
  const [health, setHealth] = useState<HealthInfo | null>(null);
  const [user, setUser] = useState<UserRecord | null>(null);

  const bootstrap = useCallback(async () => {
    setBooting(true);
    setBootError(null);
    try {
      const [h, meRes] = await Promise.all([
        api.health(),
        api.me().catch((err: unknown) => {
          if (err instanceof ApiRequestError && err.status === 401) {
            return null;
          }
          throw err;
        }),
      ]);
      setHealth(h);
      setUser(meRes ? meRes.user : null);
    } catch (err) {
      setBootError(apiErrorMessage(err, t));
    } finally {
      setBooting(false);
    }
  }, [t]);

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  const refreshHealth = useCallback(async () => {
    try {
      const h = await api.health();
      setHealth(h);
    } catch {
      // keep existing snapshot on transient error
    }
  }, []);

  const ticketId = getTicketParam(route.params);
  const approvedParam = route.params.get("approved") === "1";
  const redirectParam = safeRedirectTarget(route.params.get("redirect"));

  useEffect(() => {
    if (booting || !health) return;

    if (health.needsSetup) {
      if (route.path !== "/setup") {
        navigate("/setup", { replace: true });
      }
      return;
    }

    if (route.path === "/setup") {
      navigate(user ? defaultLandingPath(user.role) : "/login", { replace: true });
      return;
    }

    if (route.path === "/") {
      navigate(user ? defaultLandingPath(user.role) : "/login", { replace: true });
      return;
    }

    if (!user) {
      if (
        route.path !== "/login" &&
        route.path !== "/register" &&
        route.path !== "/forgot-password"
      ) {
        const dest = `${route.path}${route.search}`;
        navigate(`/login?redirect=${encodeURIComponent(dest)}`, {
          replace: true,
        });
      }
      return;
    }

    if (route.path === "/login" && !ticketId && !approvedParam) {
      navigate(redirectParam ?? defaultLandingPath(user.role), { replace: true });
      return;
    }

    if (route.path === "/register" && !ticketId) {
      navigate(redirectParam ?? defaultLandingPath(user.role), { replace: true });
      return;
    }

    if (isAdminPath(route.path) && user.role !== "admin") {
      toast(t.errors.admin_required, "danger");
      navigate("/account/devices", { replace: true });
    }
  }, [
    booting,
    health,
    user,
    route.path,
    route.search,
    ticketId,
    approvedParam,
    redirectParam,
    navigate,
    toast,
    t.errors.admin_required,
  ]);

  const handleSetupComplete = useCallback(
    (createdUser: UserRecord) => {
      setHealth((prev) => (prev ? { ...prev, needsSetup: false } : prev));
      setUser(createdUser);
      void refreshHealth();
      navigate("/admin", { replace: true });
    },
    [navigate, refreshHealth]
  );

  const handleAuthenticated = useCallback(
    (authedUser: UserRecord, opts?: { stayForTicket?: boolean }) => {
      setUser(authedUser);
      if (opts?.stayForTicket) {
        return;
      }
      navigate(redirectParam ?? defaultLandingPath(authedUser.role), {
        replace: true,
      });
    },
    [navigate, redirectParam]
  );

  const handleSignOut = useCallback(async () => {
    try {
      await api.logout();
    } catch {
      // ignore if session already cleared
    }
    setUser(null);
    if (route.path !== "/login") {
      navigate("/login", { replace: true });
    }
  }, [navigate, route.path]);

  if (booting || !health) {
    return (
      <div className="auth-page">
        <div className="auth-card" style={{ textAlign: "center" }}>
          {bootError ? (
            <div className="form-stack">
              <div className="alert alert-danger">{bootError}</div>
              <button
                type="button"
                className="btn btn-primary btn-full"
                onClick={() => void bootstrap()}
              >
                {t.common.refresh}
              </button>
            </div>
          ) : (
            <div className="muted">{t.common.loading}</div>
          )}
        </div>
      </div>
    );
  }

  if (health.needsSetup) {
    return (
      <SetupPage
        theme={theme}
        onToggleTheme={onToggleTheme}
        onSetupComplete={handleSetupComplete}
      />
    );
  }

  if (route.path === "/login" && (!user || ticketId || approvedParam)) {
    return (
      <LoginPage
        health={health}
        currentUser={user}
        ticketId={ticketId}
        redirectTo={redirectParam}
        initialErrorCode={route.params.get("error")}
        initialApproved={approvedParam}
        theme={theme}
        onToggleTheme={onToggleTheme}
        onAuthenticated={handleAuthenticated}
        onSignOut={handleSignOut}
        navigate={navigate}
      />
    );
  }

  if (route.path === "/register" && (!user || ticketId)) {
    return (
      <RegisterPage
        health={health}
        initialInviteCode={route.params.get("invite") ?? ""}
        ticketId={ticketId}
        theme={theme}
        onToggleTheme={onToggleTheme}
        onAuthenticated={handleAuthenticated}
        navigate={navigate}
      />
    );
  }

  if (route.path === "/forgot-password" && !user) {
    return (
      <ForgotPasswordPage
        health={health}
        theme={theme}
        onToggleTheme={onToggleTheme}
        navigate={navigate}
      />
    );
  }

  if (!user) {
    return (
      <LoginPage
        health={health}
        currentUser={null}
        ticketId={ticketId}
        redirectTo={redirectParam}
        initialErrorCode={route.params.get("error")}
        initialApproved={approvedParam}
        theme={theme}
        onToggleTheme={onToggleTheme}
        onAuthenticated={handleAuthenticated}
        onSignOut={handleSignOut}
        navigate={navigate}
      />
    );
  }

  const renderPage = () => {
    if (isAdminPath(route.path) && user.role !== "admin") {
      return <MyDevicesPage />;
    }

    switch (route.path) {
      case "/admin":
        return <OverviewPage health={health} navigate={navigate} />;
      case "/admin/nodes":
        return <NodesPage />;
      case "/admin/users":
        return <UsersPage currentUser={user} />;
      case "/admin/invites":
        return <InvitesPage />;
      case "/admin/devices":
        return <DevicesPage />;
      case "/admin/sessions":
        return <SessionsPage />;
      case "/admin/settings":
        return <SettingsPage onHealthRefresh={refreshHealth} navigate={navigate} />;
      case "/admin/logs": {
        const tabParam = route.params.get("tab");
        const initialTab =
          tabParam === "email"
            ? "email"
            : tabParam === "connections"
              ? "connections"
              : "audit";
        return <LogsPage initialTab={initialTab} />;
      }
      case "/account/devices":
        return <MyDevicesPage />;
      case "/account/security":
        return (
          <AccountSecurityPage
            user={user}
            health={health}
            initialErrorCode={route.params.get("error")}
            onUserUpdated={setUser}
          />
        );
      case "/account/connections":
        return <MyConnectionsPage />;
      default:
        return user.role === "admin" ? (
          <OverviewPage health={health} navigate={navigate} />
        ) : (
          <MyDevicesPage />
        );
    }
  };

  return (
    <Layout
      currentPath={route.path}
      user={user}
      theme={theme}
      onToggleTheme={onToggleTheme}
      onSignOut={handleSignOut}
      navigate={navigate}
    >
      {renderPage()}
    </Layout>
  );
}

export function App() {
  const [lang, setLangState] = useState<Lang>(() => detectInitialLang());
  const [theme, setTheme] = useState<ThemeMode>(() => detectInitialTheme());

  const setLang = useCallback((next: Lang) => {
    setLangState(next);
    window.localStorage.setItem(LANG_KEY, next);
  }, []);

  useEffect(() => {
    document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
  }, [lang]);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    window.localStorage.setItem(THEME_KEY, theme);
  }, [theme]);

  const toggleTheme = useCallback(() => {
    setTheme((prev) => (prev === "dark" ? "light" : "dark"));
  }, []);

  const i18nValue = useMemo(
    () => ({
      lang,
      setLang,
      t: dictionaries[lang],
    }),
    [lang, setLang]
  );

  return (
    <I18nContext.Provider value={i18nValue}>
      <ToastProvider>
        <AppInner theme={theme} onToggleTheme={toggleTheme} />
      </ToastProvider>
    </I18nContext.Provider>
  );
}
