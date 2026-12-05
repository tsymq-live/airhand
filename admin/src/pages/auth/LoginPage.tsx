import { useEffect, useState, type FormEvent } from "react";
import {
  IconGitHub,
  IconGlobe,
  IconGoogle,
  IconMoon,
  IconSun,
  IconWeChat,
} from "../../components/Icons";
import type { ThemeMode } from "../../components/Layout";
import { useToast } from "../../components/Toast";
import { api, oauthStartUrl } from "../../lib/api";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { HealthInfo, UserRecord } from "../../lib/types";

interface LoginPageProps {
  health: HealthInfo;
  currentUser: UserRecord | null;
  ticketId: string | null;
  redirectTo: string | null;
  initialErrorCode: string | null;
  initialApproved: boolean;
  theme: ThemeMode;
  onToggleTheme: () => void;
  onAuthenticated: (user: UserRecord, opts?: { stayForTicket?: boolean }) => void;
  onSignOut: () => Promise<void>;
  navigate: (to: string, opts?: { replace?: boolean }) => void;
}

export function LoginPage({
  health,
  currentUser,
  ticketId,
  redirectTo,
  initialErrorCode,
  initialApproved,
  theme,
  onToggleTheme,
  onAuthenticated,
  onSignOut,
  navigate,
}: LoginPageProps) {
  const { lang, setLang, t } = useI18n();
  const { toast } = useToast();

  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [approved, setApproved] = useState(initialApproved);
  const [switchingAccount, setSwitchingAccount] = useState(false);

  useEffect(() => {
    setApproved(initialApproved);
  }, [initialApproved]);

  useEffect(() => {
    if (!initialErrorCode) {
      return;
    }
    const map = t.errors as Record<string, string>;
    setError(
      initialErrorCode in map
        ? map[initialErrorCode]
        : t.errors.generic.replace("{msg}", initialErrorCode)
    );
  }, [initialErrorCode, t]);

  const anyOAuth = health.oauth.google || health.oauth.github || health.oauth.wechat;
  const canRegister = health.registrationMode !== "admin_only";

  const handlePasswordSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    setSubmitting(true);
    try {
      const res = await api.login({
        username: username.trim(),
        password,
        ticketId: ticketId ?? undefined,
      });
      if (ticketId) {
        setApproved(true);
        onAuthenticated(res.user, { stayForTicket: true });
      } else {
        onAuthenticated(res.user);
      }
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setSubmitting(false);
    }
  };

  const handleApproveExisting = async () => {
    if (!ticketId) return;
    setError(null);
    setSubmitting(true);
    try {
      await api.approveTicket(ticketId);
      setApproved(true);
      toast(t.auth.desktopApprovedTitle, "good");
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setSubmitting(false);
    }
  };

  const handleSwitchAccount = async () => {
    setSwitchingAccount(true);
    setError(null);
    try {
      await onSignOut();
    } finally {
      setSwitchingAccount(false);
    }
  };

  const oauthRedirectTarget = ticketId ? "/login?approved=1" : redirectTo;

  const registerHref = ticketId
    ? `/register?ticketId=${encodeURIComponent(ticketId)}`
    : "/register";

  return (
    <div className="auth-page">
      <div className="auth-topbar">
        <div className="mobile-brand">
          <img src="/icon.png" alt="" className="brand-logo" draggable={false} />
          <span>{t.common.appName}</span>
        </div>
        <div style={{ display: "flex", gap: "8px" }}>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={onToggleTheme}
          >
            {theme === "dark" ? <IconSun /> : <IconMoon />}
            <span>{theme === "dark" ? t.common.lightTheme : t.common.darkTheme}</span>
          </button>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => setLang(lang === "zh" ? "en" : "zh")}
          >
            <IconGlobe />
            <span>{lang === "zh" ? t.common.switchToEn : t.common.switchToZh}</span>
          </button>
        </div>
      </div>

      <div className="auth-card">
        <div className="auth-head">
          <h1 className="auth-title">{t.auth.loginTitle}</h1>
          <p className="auth-subtitle">{t.auth.loginSubtitle}</p>
        </div>

        {approved ? (
          <div className="form-stack">
            <div className="alert alert-good">
              <div style={{ fontWeight: 600, marginBottom: "4px" }}>
                {t.auth.desktopApprovedTitle}
              </div>
              <div>{t.auth.desktopApprovedDesc}</div>
            </div>
            {currentUser ? (
              <button
                type="button"
                className="btn btn-secondary btn-full"
                onClick={() =>
                  navigate(
                    currentUser.role === "admin" ? "/admin" : "/account/devices",
                    { replace: true }
                  )
                }
              >
                {currentUser.role === "admin"
                  ? t.nav.overview
                  : t.nav.myDevices}
              </button>
            ) : null}
          </div>
        ) : ticketId && currentUser ? (
          <div className="form-stack">
            <div className="alert alert-info">
              <div style={{ fontWeight: 600, marginBottom: "4px" }}>
                {t.auth.desktopBannerTitle}
              </div>
              <div>{t.auth.desktopBannerDesc}</div>
            </div>

            {error ? <div className="alert alert-danger">{error}</div> : null}

            <div className="card" style={{ padding: "14px" }}>
              <div className="small muted">
                {t.auth.desktopSignedInAs.replace(
                  "{user}",
                  currentUser.displayName
                    ? `${currentUser.displayName} (@${currentUser.username})`
                    : `@${currentUser.username}`
                )}
              </div>
            </div>

            <button
              type="button"
              className="btn btn-primary btn-full"
              disabled={submitting || switchingAccount}
              onClick={() => void handleApproveExisting()}
            >
              {submitting ? t.common.loading : t.auth.desktopApproveBtn}
            </button>

            <button
              type="button"
              className="btn btn-secondary btn-full"
              disabled={submitting || switchingAccount}
              onClick={() => void handleSwitchAccount()}
            >
              {t.auth.desktopSwitchBtn}
            </button>
          </div>
        ) : (
          <>
            {ticketId ? (
              <div className="alert alert-info" style={{ marginBottom: "16px" }}>
                <div style={{ fontWeight: 600, marginBottom: "4px" }}>
                  {t.auth.desktopBannerTitle}
                </div>
                <div>{t.auth.desktopBannerDesc}</div>
              </div>
            ) : null}

            <form
              className="form-stack"
              onSubmit={(e) => void handlePasswordSubmit(e)}
            >
              {error ? <div className="alert alert-danger">{error}</div> : null}

              <div className="field">
                <label className="field-label" htmlFor="login-username">
                  {t.auth.username}
                </label>
                <input
                  id="login-username"
                  className="input"
                  value={username}
                  onChange={(e) => setUsername(e.target.value)}
                  autoComplete="username"
                  required
                />
              </div>

              <div className="field">
                <label className="field-label" htmlFor="login-password">
                  {t.auth.password}
                </label>
                <input
                  id="login-password"
                  type="password"
                  className="input"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  autoComplete="current-password"
                  required
                />
              </div>

              <button
                type="submit"
                className="btn btn-primary btn-full"
                disabled={submitting}
              >
                {submitting ? t.common.loading : t.auth.loginSubmit}
              </button>
            </form>

            {anyOAuth ? (
              <>
                <div className="divider">{t.auth.orContinueWith}</div>
                <div className="oauth-grid">
                  {health.oauth.google ? (
                    <a
                      className="btn btn-secondary btn-full"
                      href={oauthStartUrl("google", {
                        mode: "login",
                        ticketId,
                        redirect: oauthRedirectTarget,
                      })}
                    >
                      <IconGoogle />
                      <span>{t.auth.google}</span>
                    </a>
                  ) : null}
                  {health.oauth.github ? (
                    <a
                      className="btn btn-secondary btn-full"
                      href={oauthStartUrl("github", {
                        mode: "login",
                        ticketId,
                        redirect: oauthRedirectTarget,
                      })}
                    >
                      <IconGitHub />
                      <span>{t.auth.github}</span>
                    </a>
                  ) : null}
                  {health.oauth.wechat ? (
                    <a
                      className="btn btn-secondary btn-full"
                      href={oauthStartUrl("wechat", {
                        mode: "login",
                        ticketId,
                        redirect: oauthRedirectTarget,
                      })}
                    >
                      <IconWeChat />
                      <span>{t.auth.wechat}</span>
                    </a>
                  ) : null}
                </div>
              </>
            ) : null}

            {canRegister ? (
              <div style={{ marginTop: "18px", textAlign: "center" }}>
                <a
                  href={registerHref}
                  className="small"
                  onClick={(e) => {
                    e.preventDefault();
                    navigate(registerHref);
                  }}
                >
                  {t.auth.goToRegister}
                </a>
              </div>
            ) : null}
          </>
        )}
      </div>
    </div>
  );
}
