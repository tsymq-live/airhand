import { useEffect, useState, type FormEvent } from "react";
import type { ThemeMode } from "../../components/Layout";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import { isLoginChallenge, type HealthInfo, type LoginChallengeResponse, type UserRecord } from "../../lib/types";
import { AuthBanner, AuthShell, OAuthButtons, SendCodeBtn, useEmailCode } from "./AuthShell";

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
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [challenge, setChallenge] = useState<LoginChallengeResponse | null>(null);
  const [bindEmail, setBindEmail] = useState("");
  const [challengeCode, setChallengeCode] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [approved, setApproved] = useState(initialApproved);
  const [switchingAccount, setSwitchingAccount] = useState(false);
  const { cooldown, setCooldown, sending: sendingCode, send } = useEmailCode(setError);

  useEffect(() => { setApproved(initialApproved); }, [initialApproved]);
  useEffect(() => {
    if (!initialErrorCode) return;
    const map = t.errors as Record<string, string>;
    setError(initialErrorCode in map ? map[initialErrorCode] : t.errors.generic.replace("{msg}", initialErrorCode));
  }, [initialErrorCode, t]);

  const finishAuth = (user: UserRecord) => {
    if (ticketId) {
      setApproved(true);
      onAuthenticated(user, { stayForTicket: true });
    } else {
      onAuthenticated(user);
    }
  };

  const handlePasswordSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    setSubmitting(true);
    try {
      const res = await api.login({ username: username.trim(), password, ticketId: ticketId ?? undefined, lang });
      if (isLoginChallenge(res)) {
        setChallenge(res);
        setChallengeCode("");
        setBindEmail("");
        setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 0);
        return;
      }
      finishAuth(res.user);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setSubmitting(false);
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
      finishAuth(res.user);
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
    try { await onSignOut(); } finally { setSwitchingAccount(false); }
  };

  const registerHref = ticketId ? `/manage/register?ticketId=${encodeURIComponent(ticketId)}` : "/manage/register";

  return (
    <AuthShell theme={theme} onToggleTheme={onToggleTheme} title={t.auth.loginTitle} subtitle={t.auth.loginSubtitle} navigate={navigate}>
      {approved ? (
        <div className="form-stack">
          <AuthBanner kind="good" title={t.auth.desktopApprovedTitle} desc={t.auth.desktopApprovedDesc} />
          {currentUser ? (
            <button type="button" className="btn btn-secondary btn-full" onClick={() => navigate(currentUser.role === "admin" ? "/manage/admin" : "/manage/account/devices", { replace: true })}>
              {currentUser.role === "admin" ? t.nav.overview : t.nav.myDevices}
            </button>
          ) : null}
        </div>
      ) : ticketId && currentUser ? (
        <div className="form-stack">
          <AuthBanner kind="info" title={t.auth.desktopBannerTitle} desc={t.auth.desktopBannerDesc} />
          {error ? <div className="alert alert-danger">{error}</div> : null}
          <div className="card" style={{ padding: "14px" }}>
            <div className="small muted">
              {t.auth.desktopSignedInAs.replace("{user}", currentUser.displayName ? `${currentUser.displayName} (@${currentUser.username})` : `@${currentUser.username}`)}
            </div>
          </div>
          <button type="button" className="btn btn-primary btn-full" disabled={submitting || switchingAccount} onClick={() => void handleApproveExisting()}>
            {submitting ? t.common.loading : t.auth.desktopApproveBtn}
          </button>
          <button type="button" className="btn btn-secondary btn-full" disabled={submitting || switchingAccount} onClick={() => void handleSwitchAccount()}>
            {t.auth.desktopSwitchBtn}
          </button>
        </div>
      ) : challenge ? (
        <form className="form-stack" onSubmit={(e) => void handleVerifyChallenge(e)}>
          <AuthBanner kind="info" title={t.auth.verifyLoginTitle} desc={challenge.needsEmailBinding ? t.auth.verifyLoginBindDesc : t.auth.verifyLoginSentDesc.replace("{email}", challenge.maskedEmail)} />
          {error ? <div className="alert alert-danger">{error}</div> : null}
          {challenge.needsEmailBinding ? (
            <div className="field">
              <label className="field-label" htmlFor="login-bind-email">{t.auth.email}</label>
              <div style={{ display: "flex", gap: "8px" }}>
                <input id="login-bind-email" type="email" className="input" style={{ flex: 1 }} value={bindEmail} onChange={(e) => setBindEmail(e.target.value)} autoComplete="email" required />
                <SendCodeBtn sending={sendingCode} cooldown={cooldown} label={t.auth.sendCode} onClick={() => void send("login", { email: bindEmail, challengeToken: challenge.challengeToken, requireEmail: true })} />
              </div>
            </div>
          ) : (
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: "8px" }}>
              <span className="small muted mono">{challenge.maskedEmail}</span>
              <SendCodeBtn sm sending={sendingCode} cooldown={cooldown} label={t.auth.resendCode} onClick={() => void send("login", { challengeToken: challenge.challengeToken, requireEmail: false })} />
            </div>
          )}
          <div className="field">
            <label className="field-label" htmlFor="login-email-code">{t.auth.emailCode}</label>
            <input id="login-email-code" className="input mono" inputMode="numeric" maxLength={6} placeholder={t.auth.emailCodePlaceholder} value={challengeCode} onChange={(e) => setChallengeCode(e.target.value)} autoFocus required />
          </div>
          <button type="submit" className="btn btn-primary btn-full" disabled={submitting}>{submitting ? t.common.loading : t.auth.verifyLoginSubmit}</button>
          <button type="button" className="btn btn-secondary btn-full" disabled={submitting} onClick={() => { setChallenge(null); setChallengeCode(""); setBindEmail(""); setCooldown(0); setError(null); }}>
            {t.auth.backToLogin}
          </button>
        </form>
      ) : (
        <>
          {ticketId ? <AuthBanner kind="info" title={t.auth.desktopBannerTitle} desc={t.auth.desktopBannerDesc} marginBottom="16px" /> : null}
          <form className="form-stack" onSubmit={(e) => void handlePasswordSubmit(e)}>
            {error ? <div className="alert alert-danger">{error}</div> : null}
            <div className="field">
              <label className="field-label" htmlFor="login-username">{t.auth.usernameOrEmail}</label>
              <input id="login-username" className="input" value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="username" required />
            </div>
            <div className="field">
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: "8px" }}>
                <label className="field-label" htmlFor="login-password">{t.auth.password}</label>
                {health.email?.passwordResetEnabled ? (
                  <a href="/manage/forgot-password" className="small" onClick={(e) => { e.preventDefault(); navigate("/manage/forgot-password"); }}>{t.auth.forgotPassword}</a>
                ) : null}
              </div>
              <input id="login-password" type="password" className="input" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="current-password" required />
            </div>
            <button type="submit" className="btn btn-primary btn-full" disabled={submitting}>{submitting ? t.common.loading : t.auth.loginSubmit}</button>
          </form>
          <OAuthButtons oauth={health.oauth} ticketId={ticketId} redirect={ticketId ? `/manage/login?ticketId=${encodeURIComponent(ticketId)}` : redirectTo} />
          {health.registrationMode !== "admin_only" ? (
            <div style={{ marginTop: "18px", textAlign: "center" }}>
              <a href={registerHref} className="small" onClick={(e) => { e.preventDefault(); navigate(registerHref); }}>{t.auth.goToRegister}</a>
            </div>
          ) : null}
        </>
      )}
    </AuthShell>
  );
}
