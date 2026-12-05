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

interface RegisterPageProps {
  health: HealthInfo;
  initialInviteCode: string;
  ticketId: string | null;
  theme: ThemeMode;
  onToggleTheme: () => void;
  onAuthenticated: (user: UserRecord, opts?: { stayForTicket?: boolean }) => void;
  navigate: (to: string, opts?: { replace?: boolean }) => void;
}

export function RegisterPage({
  health,
  initialInviteCode,
  ticketId,
  theme,
  onToggleTheme,
  onAuthenticated,
  navigate,
}: RegisterPageProps) {
  const { lang, setLang, t } = useI18n();
  const { toast } = useToast();

  const [username, setUsername] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [email, setEmail] = useState("");
  const [emailCode, setEmailCode] = useState("");
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [inviteCode, setInviteCode] = useState(initialInviteCode);
  const [cooldown, setCooldown] = useState(0);
  const [sendingCode, setSendingCode] = useState(false);
  const [codeSent, setCodeSent] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [approved, setApproved] = useState(false);

  useEffect(() => {
    if (cooldown <= 0) return;
    const timer = window.setInterval(() => {
      setCooldown((prev) => (prev <= 1 ? 0 : prev - 1));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [cooldown]);

  const isDisabled = health.registrationMode === "admin_only";
  const needsInvite = health.registrationMode === "invite";
  const verifyEmail = Boolean(health.email?.verifyOnRegister);
  const anyOAuth = health.oauth.google || health.oauth.github || health.oauth.wechat;

  const loginHref = ticketId
    ? `/login?ticketId=${encodeURIComponent(ticketId)}`
    : "/login";

  const handleSendCode = async () => {
    setError(null);
    const trimmed = email.trim();
    if (!trimmed || !trimmed.includes("@")) {
      setError(t.auth.enterEmailFirst);
      return;
    }
    setSendingCode(true);
    try {
      const res = await api.sendEmailCode({
        purpose: "register",
        email: trimmed,
        lang,
      });
      setCodeSent(true);
      setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 60);
      toast(t.auth.codeSentToast, "good");
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setSendingCode(false);
    }
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if (password !== confirmPassword) {
      setError(t.auth.passwordMismatch);
      return;
    }

    setSubmitting(true);
    try {
      const res = await api.register({
        username: username.trim(),
        password,
        displayName: displayName.trim() || undefined,
        inviteCode: needsInvite ? inviteCode.trim() : undefined,
        email: email.trim() || undefined,
        emailCode: verifyEmail ? emailCode.trim() || undefined : undefined,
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
          <h1 className="auth-title">{t.auth.registerTitle}</h1>
          <p className="auth-subtitle">{t.auth.registerSubtitle}</p>
        </div>

        {approved ? (
          <div className="alert alert-good">
            <div style={{ fontWeight: 600, marginBottom: "4px" }}>
              {t.auth.desktopApprovedTitle}
            </div>
            <div>{t.auth.desktopApprovedDesc}</div>
          </div>
        ) : isDisabled ? (
          <div className="form-stack">
            <div className="alert alert-warn">{t.auth.registrationDisabled}</div>
            <button
              type="button"
              className="btn btn-secondary btn-full"
              onClick={() => navigate(loginHref)}
            >
              {t.auth.goToLogin}
            </button>
          </div>
        ) : (
          <>
            {ticketId ? (
              <div className="alert alert-info" style={{ marginBottom: "14px" }}>
                <div style={{ fontWeight: 600, marginBottom: "4px" }}>
                  {t.auth.desktopBannerTitle}
                </div>
                <div>{t.auth.desktopBannerDesc}</div>
              </div>
            ) : null}

            {needsInvite ? (
              <div className="alert alert-info" style={{ marginBottom: "14px" }}>
                {t.auth.inviteRequiredNotice}
              </div>
            ) : null}

            <form className="form-stack" onSubmit={(e) => void handleSubmit(e)}>
              {error ? <div className="alert alert-danger">{error}</div> : null}

              {needsInvite ? (
                <div className="field">
                  <label className="field-label" htmlFor="reg-invite">
                    {t.auth.inviteCode}
                  </label>
                  <input
                    id="reg-invite"
                    className="input mono"
                    value={inviteCode}
                    onChange={(e) => setInviteCode(e.target.value)}
                    placeholder={t.auth.invitePlaceholder}
                    required
                  />
                </div>
              ) : null}

              <div className="field">
                <label className="field-label" htmlFor="reg-username">
                  {t.auth.username}
                </label>
                <input
                  id="reg-username"
                  className="input"
                  value={username}
                  onChange={(e) => setUsername(e.target.value)}
                  autoComplete="username"
                  required
                  minLength={3}
                  maxLength={32}
                />
                <span className="field-hint">{t.auth.usernameHint}</span>
              </div>

              <div className="field">
                <label className="field-label" htmlFor="reg-display-name">
                  {t.auth.displayName}
                </label>
                <input
                  id="reg-display-name"
                  className="input"
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  maxLength={64}
                />
              </div>

              <div className="field">
                <label className="field-label" htmlFor="reg-email">
                  {verifyEmail ? t.auth.email : t.auth.emailOptional}
                </label>
                {verifyEmail ? (
                  <div style={{ display: "flex", gap: "8px" }}>
                    <input
                      id="reg-email"
                      type="email"
                      className="input"
                      style={{ flex: 1 }}
                      value={email}
                      onChange={(e) => setEmail(e.target.value)}
                      autoComplete="email"
                      required
                    />
                    <button
                      type="button"
                      className="btn btn-secondary"
                      style={{ whiteSpace: "nowrap" }}
                      disabled={sendingCode || cooldown > 0}
                      onClick={() => void handleSendCode()}
                    >
                      {sendingCode
                        ? t.common.loading
                        : cooldown > 0
                          ? t.auth.resendIn.replace("{secs}", String(cooldown))
                          : codeSent
                            ? t.auth.resendCode
                            : t.auth.sendCode}
                    </button>
                  </div>
                ) : (
                  <input
                    id="reg-email"
                    type="email"
                    className="input"
                    value={email}
                    onChange={(e) => setEmail(e.target.value)}
                    autoComplete="email"
                  />
                )}
                {verifyEmail ? (
                  <span className="field-hint">{t.auth.emailRequiredHint}</span>
                ) : null}
              </div>

              {verifyEmail ? (
                <div className="field">
                  <label className="field-label" htmlFor="reg-email-code">
                    {t.auth.emailCode}
                  </label>
                  <input
                    id="reg-email-code"
                    className="input mono"
                    inputMode="numeric"
                    maxLength={6}
                    placeholder={t.auth.emailCodePlaceholder}
                    value={emailCode}
                    onChange={(e) => setEmailCode(e.target.value)}
                    required
                  />
                </div>
              ) : null}

              <div className="field">
                <label className="field-label" htmlFor="reg-password">
                  {t.auth.password}
                </label>
                <input
                  id="reg-password"
                  type="password"
                  className="input"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  autoComplete="new-password"
                  required
                  minLength={8}
                  maxLength={128}
                />
                <span className="field-hint">{t.auth.passwordHint}</span>
              </div>

              <div className="field">
                <label className="field-label" htmlFor="reg-confirm">
                  {t.auth.confirmPassword}
                </label>
                <input
                  id="reg-confirm"
                  type="password"
                  className="input"
                  value={confirmPassword}
                  onChange={(e) => setConfirmPassword(e.target.value)}
                  autoComplete="new-password"
                  required
                  minLength={8}
                  maxLength={128}
                />
              </div>

              <button
                type="submit"
                className="btn btn-primary btn-full"
                disabled={submitting}
              >
                {submitting ? t.common.loading : t.auth.registerSubmit}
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
                        inviteCode: needsInvite ? inviteCode.trim() || undefined : undefined,
                        redirect: ticketId ? "/login?approved=1" : undefined,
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
                        inviteCode: needsInvite ? inviteCode.trim() || undefined : undefined,
                        redirect: ticketId ? "/login?approved=1" : undefined,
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
                        inviteCode: needsInvite ? inviteCode.trim() || undefined : undefined,
                        redirect: ticketId ? "/login?approved=1" : undefined,
                      })}
                    >
                      <IconWeChat />
                      <span>{t.auth.wechat}</span>
                    </a>
                  ) : null}
                </div>
              </>
            ) : null}

            <div style={{ marginTop: "18px", textAlign: "center" }}>
              <a
                href={loginHref}
                className="small"
                onClick={(e) => {
                  e.preventDefault();
                  navigate(loginHref);
                }}
              >
                {t.auth.goToLogin}
              </a>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
