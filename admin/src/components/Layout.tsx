import { useState, type ReactNode } from "react";
import { useI18n, type Lang } from "../lib/i18n";
import type { UserRecord } from "../lib/types";
import {
  IconDevices,
  IconGlobe,
  IconHistory,
  IconLogout,
  IconLogs,
  IconMenu,
  IconMessageSquare,
  IconMoon,
  IconNodes,
  IconOverview,
  IconPlan,
  IconSecurity,
  IconSessions,
  IconSettings,
  IconSun,
  IconTicket,
  IconUsers,
} from "./Icons";

export type ThemeMode = "light" | "dark";

interface LayoutProps {
  currentPath: string;
  user: UserRecord;
  theme: ThemeMode;
  adminUnreadTickets?: number;
  userUnreadTickets?: number;
  onToggleTheme: () => void;
  onSignOut: () => Promise<void>;
  navigate: (to: string, opts?: { replace?: boolean }) => void;
  children: ReactNode;
}

interface NavItemDef {
  path: string;
  label: string;
  icon: ReactNode;
  badge?: number;
}

export function Layout({
  currentPath,
  user,
  theme,
  adminUnreadTickets = 0,
  userUnreadTickets = 0,
  onToggleTheme,
  onSignOut,
  navigate,
  children,
}: LayoutProps) {
  const { lang, setLang, t } = useI18n();
  const [drawerOpen, setDrawerOpen] = useState(false);

  const isAdmin = user.role === "admin";

  const adminNav: NavItemDef[] = [
    { path: "/manage/admin", label: t.nav.overview, icon: <IconOverview /> },
    { path: "/manage/admin/nodes", label: t.nav.nodes, icon: <IconNodes /> },
    { path: "/manage/admin/users", label: t.nav.users, icon: <IconUsers /> },
    { path: "/manage/admin/plans", label: t.nav.plans, icon: <IconPlan /> },
    { path: "/manage/admin/invites", label: t.nav.invites, icon: <IconTicket /> },
    { path: "/manage/admin/devices", label: t.nav.devices, icon: <IconDevices /> },
    { path: "/manage/admin/sessions", label: t.nav.sessions, icon: <IconSessions /> },
    { path: "/manage/admin/tickets", label: t.nav.tickets, icon: <IconMessageSquare />, badge: adminUnreadTickets },
    { path: "/manage/admin/settings", label: t.nav.settings, icon: <IconSettings /> },
    { path: "/manage/admin/logs", label: t.nav.logs, icon: <IconLogs /> },
  ];

  const portalNav: NavItemDef[] = [
    { path: "/manage/account/devices", label: t.nav.myDevices, icon: <IconDevices /> },
    { path: "/manage/account/subscription", label: t.nav.mySubscription, icon: <IconPlan /> },
    { path: "/manage/account/tickets", label: t.nav.myTickets, icon: <IconMessageSquare />, badge: userUnreadTickets },
    { path: "/manage/account/security", label: t.nav.accountSecurity, icon: <IconSecurity /> },
    { path: "/manage/account/connections", label: t.nav.myConnections, icon: <IconHistory /> },
  ];

  const displayName = user.displayName || user.username;
  const avatarChar = (displayName.trim()[0] || "U").toUpperCase();

  const toggleLang = () => {
    const next: Lang = lang === "zh" ? "en" : "zh";
    setLang(next);
  };

  const renderNavLink = (item: NavItemDef) => {
    const active = currentPath === item.path;
    return (
      <a
        key={item.path}
        href={item.path}
        className={`nav-item${active ? " active" : ""}`}
        aria-current={active ? "page" : undefined}
        onClick={(e) => {
          e.preventDefault();
          navigate(item.path);
          setDrawerOpen(false);
        }}
      >
        {item.icon}
        <span>{item.label}</span>
        {item.badge && item.badge > 0 ? (
          <span className="nav-badge num">{item.badge > 99 ? "99+" : item.badge}</span>
        ) : null}
      </a>
    );
  };

  return (
    <div className="shell">
      {drawerOpen ? (
        <div
          className="sidebar-scrim"
          aria-hidden="true"
          onClick={() => setDrawerOpen(false)}
        />
      ) : null}

      <aside className={`sidebar${drawerOpen ? " open" : ""}`}>
        <div className="brand-bar">
          <img src="/icon.png" alt="" className="brand-logo" draggable={false} />
          <div className="brand-title">
            <span className="brand-name">{t.common.appName}</span>
            <span className="brand-sub">
              {isAdmin ? t.common.adminSubtitle : t.common.portalSubtitle}
            </span>
          </div>
        </div>

        <nav className="nav-scroll" aria-label="Sidebar">
          {isAdmin ? (
            <>
              <div className="nav-group-label">{t.nav.adminSection}</div>
              <div className="nav-list">{adminNav.map(renderNavLink)}</div>
            </>
          ) : null}

          <div className="nav-group-label">{t.nav.portalSection}</div>
          <div className="nav-list">{portalNav.map(renderNavLink)}</div>
        </nav>

        <div className="sidebar-footer">
          <div className="user-pill">
            <div className="user-avatar" aria-hidden="true">
              {avatarChar}
            </div>
            <div className="user-meta">
              <div className="user-name">{displayName}</div>
              <div className="user-role">
                {isAdmin ? t.common.adminRole : t.common.userRole} · @{user.username}
              </div>
            </div>
          </div>

          <div className="sidebar-controls">
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={onToggleTheme}
              style={{ flex: 1 }}
            >
              {theme === "dark" ? <IconSun /> : <IconMoon />}
              <span>{theme === "dark" ? t.common.lightTheme : t.common.darkTheme}</span>
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={toggleLang}
            >
              <IconGlobe />
              <span>{lang === "zh" ? t.common.switchToEn : t.common.switchToZh}</span>
            </button>
          </div>

          <a
            href="/"
            className="btn btn-ghost btn-sm btn-full"
            style={{ justifyContent: "flex-start" }}
            onClick={(e) => {
              e.preventDefault();
              navigate("/");
              setDrawerOpen(false);
            }}
          >
            <IconGlobe />
            <span>{t.nav.backToHome}</span>
          </a>

          <button
            type="button"
            className="btn btn-ghost btn-sm btn-full"
            onClick={() => void onSignOut()}
            style={{ justifyContent: "flex-start" }}
          >
            <IconLogout />
            <span>{t.common.signOut}</span>
          </button>
        </div>
      </aside>

      <div className="main-wrap">
        <header className="mobile-topbar">
          <div className="mobile-brand">
            <button
              type="button"
              className="icon-btn"
              onClick={() => setDrawerOpen(true)}
              aria-label="Open menu"
            >
              <IconMenu />
            </button>
            <img src="/icon.png" alt="" className="brand-logo" draggable={false} />
            <span>{t.common.appName}</span>
          </div>
          <div style={{ display: "flex", gap: "6px" }}>
            <button
              type="button"
              className="icon-btn"
              onClick={onToggleTheme}
              aria-label={theme === "dark" ? t.common.lightTheme : t.common.darkTheme}
            >
              {theme === "dark" ? <IconSun /> : <IconMoon />}
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={toggleLang}
            >
              {lang === "zh" ? t.common.switchToEn : t.common.switchToZh}
            </button>
          </div>
        </header>

        <main className="content">{children}</main>
      </div>
    </div>
  );
}
