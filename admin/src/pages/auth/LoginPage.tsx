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
import { isLoginChallenge, type HealthInfo, type LoginChallengeResponse, type UserRecord } from "../../lib/types";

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
  const [challenge, setChallenge] = useState<LoginChallengeResponse | null>(null);
  const [bindEmail, setBindEmail] = useState("");
  const [challengeCode, setChallengeCode] = useState("");
  const [cooldown, setCooldown] = useState(0);
  const [sendingCode, setSendingCode] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [approved, setApproved] = useState(initialApproved);
  const [switchingAccount, setSwitchingAccount] = useState(false);

  useEffect(() => {
    setApproved(initialApproved);
  }, [initialApproved]);

  useEffect(() => {
    if (cooldown <= 0) return;
    const timer = window.setInterval(() => {
      setCooldown((prev) => (prev <= 1 ? 0 : prev - 1));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [cooldown]);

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
        lang,
      });
      if (isLoginChallenge(res)) {
        setChallenge(res);
        setChallengeCode("");
        setBindEmail("");
        setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 0);
        return;
      }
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

  const handleSendChallengeCode = async () => {
    if (!challenge) return;
    setError(null);
    const trimmedEmail = bindEmail.trim();
    if (challenge.needsEmailBinding && (!trimmedEmail || !trimmedEmail.includes("@"))) {
      setError(t.auth.enterEmailFirst);
      return;
    }
    setSendingCode(true);
    try {
      const res = await api.sendEmailCode({
        purpose: "login",
        challengeToken: challenge.challengeToken,
        email: challenge.needsEmailBinding ? trimmedEmail : undefined,
        lang,
      });
      setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 60);
      toast(t.auth.codeSentToast, "good");
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setSendingCode(false);
    }
  };

  const handleVerifyChallenge = async (e: FormEvent) => {
    e.preventDefault();
    if (!challenge) return;
    setError(null);
    setSubmitting(true);
    try {
      const res = await api.verifyLoginEmail({
        challengeToken: challenge.challengeToken,
        code: challengeCode.trim(),
        email: challenge.needsEmailBinding ? bindEmail.trim() : undefined,
      });
      setChallenge(null);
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
        ) : challenge ? (
          <form
            className="form-stack"
            onSubmit={(e) => void handleVerifyChallenge(e)}
          >
            <div className="alert alert-info">
              <div style={{ fontWeight: 600, marginBottom: "4px" }}>
                {t.auth.verifyLoginTitle}
              </div>
              <div>
                {challenge.needsEmailBinding
                  ? t.auth.verifyLoginBindDesc
                  : t.auth.verifyLoginSentDesc.replace("{email}", challenge.maskedEmail)}
              </div>
            </div>

            {error ? <div className="alert alert-danger">{error}</div> : null}

            {challenge.needsEmailBinding ? (
              <div className="field">
                <label className="field-label" htmlFor="login-bind-email">
                  {t.auth.email}
                </label>
                <div style={{ display: "flex", gap: "8px" }}>
                  <input
                    id="login-bind-email"
                    type="email"
                    className="input"
                    style={{ flex: 1 }}
                    value={bindEmail}
                    onChange={(e) => setBindEmail(e.target.value)}
                    autoComplete="email"
                    required
                  />
                  <button
                    type="button"
                    className="btn btn-secondary"
                    style={{ whiteSpace: "nowrap" }}
                    disabled={sendingCode || cooldown > 0}
                    onClick={() => void handleSendChallengeCode()}
                  >
                    {sendingCode
                      ? t.common.loading
                      : cooldown > 0
                        ? t.auth.resendIn.replace("{secs}", String(cooldown))
                        : t.auth.sendCode}
                  </button>
                </div>
              </div>
            ) : (
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  gap: "8px",
                }}
              >
                <span className="small muted mono">{challenge.maskedEmail}</span>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  disabled={sendingCode || cooldown > 0}
                  onClick={() => void handleSendChallengeCode()}
                >
                  {sendingCode
                    ? t.common.loading
                    : cooldown > 0
                      ? t.auth.resendIn.replace("{secs}", String(cooldown))
                      : t.auth.resendCode}
                </button>
              </div>
            )}

            <div className="field">
              <label className="field-label" htmlFor="login-email-code">
                {t.auth.emailCode}
              </label>
              <input
                id="login-email-code"
                className="input mono"
                inputMode="numeric"
                maxLength={6}
                placeholder={t.auth.emailCodePlaceholder}
                value={challengeCode}
                onChange={(e) => setChallengeCode(e.target.value)}
                autoFocus
                required
              />
            </div>

            <button
              type="submit"
              className="btn btn-primary btn-full"
              disabled={submitting}
            >
              {submitting ? t.common.loading : t.auth.verifyLoginSubmit}
            </button>

            <button
              type="button"
              className="btn btn-secondary btn-full"
              disabled={submitting}
              onClick={() => {
                setChallenge(null);
                setChallengeCode("");
                setBindEmail("");
                setCooldown(0);
                setError(null);
              }}
            >
              {t.auth.backToLogin}
            </button>
          </form>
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
                  {t.auth.usernameOrEmail}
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
                <div
                  style={{
                    display: "flex",
                    justifyContent: "space-between",
                    alignItems: "center",
                    gap: "8px",
                  }}
                >
                  <label className="field-label" htmlFor="login-password">
                    {t.auth.password}
                  </label>
                  {health.email?.passwordResetEnabled ? (
                    <a
                      href="/forgot-password"
                      className="small"
                      onClick={(e) => {
                        e.preventDefault();
                        navigate("/forgot-password");
                      }}
                    >
                      {t.auth.forgotPassword}
                    </a>
                  ) : null}
                </div>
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
