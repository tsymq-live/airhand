import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Layout, type ThemeMode } from "./components/Layout";
import { ToastProvider, useToast } from "./components/Toast";
import { api, ApiRequestError, isAbortError, onUnauthorized } from "./lib/api";
import { apiErrorMessage, detectInitialLang, dictionaries, I18nContext, useI18n, type Lang } from "./lib/i18n";
import {
  defaultLandingPath,
  getTicketParam,
  isAdminPath,
  isManagePath,
  isSitePath,
  legacyToManagePath,
  safeRedirectTarget,
  useRouter,
} from "./lib/router";
import type { HealthInfo, LatestReleaseInfo, UserRecord } from "./lib/types";
import { DownloadPage } from "./pages/site/DownloadPage";
import { FeaturesPage } from "./pages/site/FeaturesPage";
import { HomePage } from "./pages/site/HomePage";
import { SiteShell } from "./pages/site/SiteShell";
import { AccountSecurityPage } from "./pages/account/AccountSecurityPage";
import { MyConnectionsPage } from "./pages/account/MyConnectionsPage";
import { MyDevicesPage } from "./pages/account/MyDevicesPage";
import { MySubscriptionPage } from "./pages/account/MySubscriptionPage";
import { UpgradePage } from "./pages/account/UpgradePage";
import { MyTicketsPage } from "./pages/account/MyTicketsPage";
import { DevicesPage } from "./pages/admin/DevicesPage";
import { InvitesPage } from "./pages/admin/InvitesPage";
import { LogsPage } from "./pages/admin/LogsPage";
import { NodesPage } from "./pages/admin/NodesPage";
import { OverviewPage } from "./pages/admin/OverviewPage";
import { PlansPage } from "./pages/admin/PlansPage";
import { SessionsPage } from "./pages/admin/SessionsPage";
import { SettingsPage } from "./pages/admin/SettingsPage";
import { TicketsPage } from "./pages/admin/TicketsPage";
import { UsersPage } from "./pages/admin/UsersPage";
import { ForgotPasswordPage } from "./pages/auth/ForgotPasswordPage";
import { LoginPage } from "./pages/auth/LoginPage";
import { RegisterPage } from "./pages/auth/RegisterPage";
import { SetupPage } from "./pages/auth/SetupPage";

const THEME_KEY = "airhand_admin_theme";
const LANG_KEY = "airhand_admin_lang";
const PUBLIC_MANAGE_PATHS = new Set([
  "/manage/login",
  "/manage/register",
  "/manage/forgot-password",
  "/manage/setup",
]);

function detectInitialTheme(): ThemeMode {
  return typeof window !== "undefined" && window.localStorage.getItem(THEME_KEY) === "dark" ? "dark" : "light";
}

function AppInner({ theme, onToggleTheme }: { theme: ThemeMode; onToggleTheme: () => void }) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const { route, navigate } = useRouter();
  const tRef = useRef(t);
  tRef.current = t;
  const bootAbortRef = useRef<AbortController | null>(null);
  const bootSeqRef = useRef(0);

  const [booting, setBooting] = useState(true);
  const [bootError, setBootError] = useState<string | null>(null);
  const [health, setHealth] = useState<HealthInfo | null>(null);
  const [user, setUser] = useState<UserRecord | null>(null);
  const [releaseInfo, setReleaseInfo] = useState<LatestReleaseInfo | null>(null);
  const [adminUnreadTickets, setAdminUnreadTickets] = useState(0);
  const [userUnreadTickets, setUserUnreadTickets] = useState(0);

  const bootstrap = useCallback(async () => {
    bootAbortRef.current?.abort();
    const ac = new AbortController();
    bootAbortRef.current = ac;
    const seq = ++bootSeqRef.current;
    setBooting(true);
    setBootError(null);
    try {
      const [h, meRes] = await Promise.all([
        api.health(ac.signal),
        api.me(ac.signal).catch((err: unknown) => (err instanceof ApiRequestError && err.status === 401 ? null : Promise.reject(err))),
      ]);
      if (bootSeqRef.current !== seq) return;
      setHealth(h);
      setUser(meRes ? meRes.user : null);
    } catch (err) {
      if (isAbortError(err) || bootSeqRef.current !== seq) return;
      setBootError(apiErrorMessage(err, tRef.current));
    } finally {
      if (bootSeqRef.current === seq) setBooting(false);
    }
  }, []);

  useEffect(() => {
    void bootstrap();
    return () => {
      bootAbortRef.current?.abort();
    };
  }, [bootstrap]);
  useEffect(() => {
    const ac = new AbortController();
    void api.latestRelease(ac.signal).then(setReleaseInfo).catch(() => {});
    return () => {
      ac.abort();
    };
  }, []);
  useEffect(() => onUnauthorized(() => {
    setUser(null);
  }), []);

  const refreshTicketBadges = useCallback(async (currentUser: UserRecord | null) => {
    if (!currentUser) {
      setAdminUnreadTickets(0);
      setUserUnreadTickets(0);
      return;
    }
    try {
      const userSum = await api.myTicketSummary();
      setUserUnreadTickets(userSum.unreadCount);
    } catch {
      // Non-fatal badge poll error.
    }
    if (currentUser.role === "admin") {
      try {
        const adminSum = await api.adminTicketSummary();
        setAdminUnreadTickets(adminSum.unread);
      } catch {
        // Non-fatal badge poll error.
      }
    } else {
      setAdminUnreadTickets(0);
    }
  }, []);

  useEffect(() => {
    if (!user) {
      setAdminUnreadTickets(0);
      setUserUnreadTickets(0);
      return;
    }
    void refreshTicketBadges(user);
    const id = window.setInterval(() => {
      if (document.visibilityState === "visible") {
        void refreshTicketBadges(user);
      }
    }, 30_000);
    return () => window.clearInterval(id);
  }, [user, refreshTicketBadges]);

  const refreshHealth = useCallback(async () => {
    try { setHealth(await api.health()); } catch {   }
  }, []);

  const legacyMapped = legacyToManagePath(route.path);
  const isManage = isManagePath(route.path);

  useEffect(() => {
    if (isManage || legacyMapped) {
      document.title = lang === "zh" ? "Airhand Plus — 管理后台与账号中心" : "Airhand Plus — Admin & Account Portal";
      return;
    }
    if (route.path === "/features") document.title = t.home.featuresPageTitle;
    else if (route.path === "/download") document.title = t.home.downloadPageTitle;
    else document.title = t.home.pageTitle;
  }, [isManage, legacyMapped, lang, route.path, t.home.pageTitle, t.home.featuresPageTitle, t.home.downloadPageTitle]);

  useEffect(() => {
    if (!isManage && isSitePath(route.path)) {
      window.scrollTo({ top: 0, behavior: "instant" as ScrollBehavior });
    }
  }, [isManage, route.path]);

  const ticketId = getTicketParam(route.params);
  const approvedParam = route.params.get("approved") === "1";
  const redirectParam = safeRedirectTarget(route.params.get("redirect"));

  useEffect(() => {
    if (legacyMapped) {
      navigate(`${legacyMapped}${route.search}`, { replace: true });
      return;
    }
    if (!isManage) {
      if (!isSitePath(route.path)) navigate("/", { replace: true });
      return;
    }
    if (booting || !health) return;
    if (health.needsSetup) {
      if (route.path !== "/manage/setup") navigate("/manage/setup", { replace: true });
      return;
    }
    if (route.path === "/manage/setup" || route.path === "/manage") {
      navigate(user ? defaultLandingPath(user.role) : "/manage/login", { replace: true });
      return;
    }
    if (!user) {
      if (!PUBLIC_MANAGE_PATHS.has(route.path)) {
        navigate(`/manage/login?redirect=${encodeURIComponent(`${route.path}${route.search}`)}`, { replace: true });
      }
      return;
    }
    if ((route.path === "/manage/login" && !ticketId && !approvedParam) || (route.path === "/manage/register" && !ticketId)) {
      navigate(redirectParam ?? defaultLandingPath(user.role), { replace: true });
      return;
    }
    if (isAdminPath(route.path) && user.role !== "admin") {
      toast(t.errors.admin_required, "danger");
      navigate("/manage/account/devices", { replace: true });
    }
  }, [
    legacyMapped,
    isManage,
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

  const handleSetupComplete = useCallback((createdUser: UserRecord) => {
    setHealth((prev) => (prev ? { ...prev, needsSetup: false } : prev));
    setUser(createdUser);
    void refreshHealth();
    navigate("/manage/admin", { replace: true });
  }, [navigate, refreshHealth]);

  const handleAuthenticated = useCallback((authedUser: UserRecord, opts?: { stayForTicket?: boolean }) => {
    setUser(authedUser);
    if (!opts?.stayForTicket) navigate(redirectParam ?? defaultLandingPath(authedUser.role), { replace: true });
  }, [navigate, redirectParam]);

  const handleSignOut = useCallback(async () => {
    try { await api.logout(); } catch {   }
    setUser(null);
    if (isManage && route.path !== "/manage/login") navigate("/manage/login", { replace: true });
  }, [isManage, navigate, route.path]);

  if (legacyMapped) {
    return (
      <div className="auth-page">
        <div className="auth-card" style={{ textAlign: "center" }}>
          <div className="muted">{t.common.loading}</div>
        </div>
      </div>
    );
  }

  if (!isManage) {
    return (
      <SiteShell
        currentPath={route.path === "/features" || route.path === "/download" ? route.path : "/"}
        theme={theme}
        onToggleTheme={onToggleTheme}
        navigate={navigate}
      >
        {route.path === "/features" ? (
          <FeaturesPage navigate={navigate} />
        ) : route.path === "/download" ? (
          <DownloadPage health={health} releaseInfo={releaseInfo} />
        ) : (
          <HomePage
            health={health}
            releaseInfo={releaseInfo}
            navigate={navigate}
          />
        )}
      </SiteShell>
    );
  }

  if (booting || !health) {
    return (
      <div className="auth-page">
        <div className="auth-card" style={{ textAlign: "center" }}>
          {bootError ? (
            <div className="form-stack">
              <div className="alert alert-danger">{bootError}</div>
              <button type="button" className="btn btn-primary btn-full" onClick={() => void bootstrap()}>{t.common.refresh}</button>
            </div>
          ) : <div className="muted">{t.common.loading}</div>}
        </div>
      </div>
    );
  }

  if (health.needsSetup) {
    return <SetupPage theme={theme} onToggleTheme={onToggleTheme} onSetupComplete={handleSetupComplete} navigate={navigate} />;
  }

  const loginPage = (u: UserRecord | null) => (
    <LoginPage
      health={health} currentUser={u} ticketId={ticketId} redirectTo={redirectParam}
      initialErrorCode={route.params.get("error")} initialApproved={approvedParam}
      theme={theme} onToggleTheme={onToggleTheme} onAuthenticated={handleAuthenticated}
      onSignOut={handleSignOut} navigate={navigate}
    />
  );

  if (route.path === "/manage/login" && (!user || ticketId || approvedParam)) return loginPage(user);
  if (route.path === "/manage/register" && (!user || ticketId)) {
    return (
      <RegisterPage
        health={health} initialInviteCode={route.params.get("invite") ?? ""} ticketId={ticketId}
        theme={theme} onToggleTheme={onToggleTheme} onAuthenticated={handleAuthenticated} navigate={navigate}
      />
    );
  }
  if (route.path === "/manage/forgot-password" && !user) {
    return <ForgotPasswordPage health={health} theme={theme} onToggleTheme={onToggleTheme} navigate={navigate} />;
  }
  if (!user) return loginPage(null);

  const tabParam = route.params.get("tab");
  const initialLogTab = tabParam === "email" ? "email" : tabParam === "connections" ? "connections" : "audit";
  const renderPage = () => {
    if (isAdminPath(route.path) && user.role !== "admin") return <MyDevicesPage />;
    switch (route.path) {
      case "/manage/admin": return <OverviewPage health={health} navigate={navigate} />;
      case "/manage/admin/nodes": return <NodesPage />;
      case "/manage/admin/users": return <UsersPage currentUser={user} />;
      case "/manage/admin/plans": return <PlansPage />;
      case "/manage/admin/invites": return <InvitesPage />;
      case "/manage/admin/devices": return <DevicesPage />;
      case "/manage/admin/sessions": return <SessionsPage />;
      case "/manage/admin/tickets": return <TicketsPage onTicketStatsChange={(stats) => setAdminUnreadTickets(stats.unread)} />;
      case "/manage/admin/settings": return <SettingsPage onHealthRefresh={refreshHealth} navigate={navigate} />;
      case "/manage/admin/logs": return <LogsPage initialTab={initialLogTab} />;
      case "/manage/account/devices": return <MyDevicesPage />;
      case "/manage/account/subscription": return <MySubscriptionPage />;
      case "/manage/account/upgrade": return <UpgradePage />;
      case "/manage/account/tickets": return <MyTicketsPage onUnreadChange={setUserUnreadTickets} />;
      case "/manage/account/security":
        return <AccountSecurityPage user={user} health={health} initialErrorCode={route.params.get("error")} onUserUpdated={setUser} />;
      case "/manage/account/connections": return <MyConnectionsPage />;
      default: return user.role === "admin" ? <OverviewPage health={health} navigate={navigate} /> : <MyDevicesPage />;
    }
  };

  return (
    <Layout
      currentPath={route.path}
      user={user}
      theme={theme}
      adminUnreadTickets={adminUnreadTickets}
      userUnreadTickets={userUnreadTickets}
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
  const setLang = useCallback((next: Lang) => { setLangState(next); window.localStorage.setItem(LANG_KEY, next); }, []);

  useEffect(() => { document.documentElement.lang = lang === "zh" ? "zh-CN" : "en"; }, [lang]);
  useEffect(() => { document.documentElement.dataset.theme = theme; window.localStorage.setItem(THEME_KEY, theme); }, [theme]);

  const toggleTheme = useCallback(() => setTheme((prev) => (prev === "dark" ? "light" : "dark")), []);
  const i18nValue = useMemo(() => ({ lang, setLang, t: dictionaries[lang] }), [lang, setLang]);

  return (
    <I18nContext.Provider value={i18nValue}>
      <ToastProvider><AppInner theme={theme} onToggleTheme={toggleTheme} /></ToastProvider>
    </I18nContext.Provider>
  );
}
