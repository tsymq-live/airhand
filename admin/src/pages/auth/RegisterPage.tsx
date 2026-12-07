import { useState, type FormEvent } from "react";
import type { ThemeMode } from "../../components/Layout";
import { api } from "../../lib/api";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { HealthInfo, UserRecord } from "../../lib/types";
import { AuthBanner, AuthShell, OAuthButtons, SendCodeBtn, useEmailCode } from "./AuthShell";

interface RegisterPageProps {
  health: HealthInfo;
  initialInviteCode: string;
  ticketId: string | null;
  theme: ThemeMode;
  onToggleTheme: () => void;
  onAuthenticated: (user: UserRecord, opts?: { stayForTicket?: boolean }) => void;
  navigate: (to: string, opts?: { replace?: boolean }) => void;
}

export function RegisterPage({ health, initialInviteCode, ticketId, theme, onToggleTheme, onAuthenticated, navigate }: RegisterPageProps) {
  const { t } = useI18n();
  const [username, setUsername] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [email, setEmail] = useState("");
  const [emailCode, setEmailCode] = useState("");
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [inviteCode, setInviteCode] = useState(initialInviteCode);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [approved, setApproved] = useState(false);
  const { cooldown, sending, sent, send } = useEmailCode(setError);

  const isDisabled = health.registrationMode === "admin_only";
  const needsInvite = health.registrationMode === "invite";
  const verifyEmail = Boolean(health.email?.verifyOnRegister);
  const loginHref = ticketId ? `/manage/login?ticketId=${encodeURIComponent(ticketId)}` : "/manage/login";

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if (password !== confirmPassword) return setError(t.auth.passwordMismatch);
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
    <AuthShell theme={theme} onToggleTheme={onToggleTheme} title={t.auth.registerTitle} subtitle={t.auth.registerSubtitle} navigate={navigate}>
      {approved ? (
        <AuthBanner kind="good" title={t.auth.desktopApprovedTitle} desc={t.auth.desktopApprovedDesc} />
      ) : isDisabled ? (
        <div className="form-stack">
          <div className="alert alert-warn">{t.auth.registrationDisabled}</div>
          <button type="button" className="btn btn-secondary btn-full" onClick={() => navigate(loginHref)}>{t.auth.goToLogin}</button>
        </div>
      ) : (
        <>
          {ticketId ? <AuthBanner kind="info" title={t.auth.desktopBannerTitle} desc={t.auth.desktopBannerDesc} marginBottom="14px" /> : null}
          {needsInvite ? <div className="alert alert-info" style={{ marginBottom: "14px" }}>{t.auth.inviteRequiredNotice}</div> : null}
          <form className="form-stack" onSubmit={(e) => void handleSubmit(e)}>
            {error ? <div className="alert alert-danger">{error}</div> : null}
            {needsInvite ? (
              <div className="field">
                <label className="field-label" htmlFor="reg-invite">{t.auth.inviteCode}</label>
                <input id="reg-invite" className="input mono" value={inviteCode} onChange={(e) => setInviteCode(e.target.value)} placeholder={t.auth.invitePlaceholder} required />
              </div>
            ) : null}
            <div className="field">
              <label className="field-label" htmlFor="reg-username">{t.auth.username}</label>
              <input id="reg-username" className="input" value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="username" required minLength={3} maxLength={32} />
              <span className="field-hint">{t.auth.usernameHint}</span>
            </div>
            <div className="field">
              <label className="field-label" htmlFor="reg-display-name">{t.auth.displayName}</label>
              <input id="reg-display-name" className="input" value={displayName} onChange={(e) => setDisplayName(e.target.value)} maxLength={64} />
            </div>
            <div className="field">
              <label className="field-label" htmlFor="reg-email">{verifyEmail ? t.auth.email : t.auth.emailOptional}</label>
              {verifyEmail ? (
                <div style={{ display: "flex", gap: "8px" }}>
                  <input id="reg-email" type="email" className="input" style={{ flex: 1 }} value={email} onChange={(e) => setEmail(e.target.value)} autoComplete="email" required />
                  <SendCodeBtn sending={sending} cooldown={cooldown} label={sent ? t.auth.resendCode : t.auth.sendCode} onClick={() => void send("register", { email })} />
                </div>
              ) : (
                <input id="reg-email" type="email" className="input" value={email} onChange={(e) => setEmail(e.target.value)} autoComplete="email" />
              )}
              {verifyEmail ? <span className="field-hint">{t.auth.emailRequiredHint}</span> : null}
            </div>
            {verifyEmail ? (
              <div className="field">
                <label className="field-label" htmlFor="reg-email-code">{t.auth.emailCode}</label>
                <input id="reg-email-code" className="input mono" inputMode="numeric" maxLength={6} placeholder={t.auth.emailCodePlaceholder} value={emailCode} onChange={(e) => setEmailCode(e.target.value)} required />
              </div>
            ) : null}
            <div className="field">
              <label className="field-label" htmlFor="reg-password">{t.auth.password}</label>
              <input id="reg-password" type="password" className="input" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="new-password" required minLength={8} maxLength={128} />
              <span className="field-hint">{t.auth.passwordHint}</span>
            </div>
            <div className="field">
              <label className="field-label" htmlFor="reg-confirm">{t.auth.confirmPassword}</label>
              <input id="reg-confirm" type="password" className="input" value={confirmPassword} onChange={(e) => setConfirmPassword(e.target.value)} autoComplete="new-password" required minLength={8} maxLength={128} />
            </div>
            <button type="submit" className="btn btn-primary btn-full" disabled={submitting}>
              {submitting ? t.common.loading : t.auth.registerSubmit}
            </button>
          </form>
          <OAuthButtons oauth={health.oauth} ticketId={ticketId} inviteCode={needsInvite ? inviteCode.trim() || undefined : undefined} redirect={ticketId ? `/manage/login?ticketId=${encodeURIComponent(ticketId)}` : undefined} />
          <div style={{ marginTop: "18px", textAlign: "center" }}>
            <a href={loginHref} className="small" onClick={(e) => { e.preventDefault(); navigate(loginHref); }}>{t.auth.goToLogin}</a>
          </div>
        </>
      )}
    </AuthShell>
  );
}
