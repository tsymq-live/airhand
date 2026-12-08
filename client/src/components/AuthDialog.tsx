import { useEffect, useState, type FormEvent, type InputHTMLAttributes, type ReactNode } from "react";
import {
  cancelBrowserLogin, completeServerSetup, confirmPasswordReset, fetchServerAuthInfo,
  loginWithPassword, openAccountPortal, pollBrowserLogin, registerWithPassword,
  sendEmailCode, startBrowserLogin, toAccountError, verifyLoginEmail,
} from "../lib/actions";
import { api, isLoginChallenge, type LoginChallenge, type ServerAuthInfo } from "../lib/api";
import { getLang, useT, type MsgKey } from "../lib/i18n";
import { store, useStore, type AuthModalMode } from "../lib/store";
import { IconClose, IconExternalLink, IconEye, IconEyeOff, IconInfo, IconKey, IconLock, IconMail, IconUser, IconUserPlus, IconWarn } from "./Icons";
import { Logo } from "./Logo";

const USERNAME_RE = /^[A-Za-z0-9][A-Za-z0-9_.-]{2,31}$/;
const AUTH_ERROR_KEYS: Record<string, MsgKey> = {
  invalid_credentials: "account.errInvalidCredentials",
  username_taken: "account.errUsernameTaken",
  invalid_username: "account.errUsernameRule",
  invalid_password: "account.errPasswordLength",
  invite_required: "account.errInviteRequired",
  invalid_invite_code: "account.errInvalidInvite",
  invite_expired: "account.errInviteExpired",
  invite_exhausted: "account.errInviteExhausted",
  registration_disabled: "account.errRegistrationDisabled",
  account_disabled: "account.errAccountDisabled",
  rate_limited: "account.errRateLimited",
  setup_completed: "account.errSetupCompleted",
  email_required: "account.errEmailRequired",
  invalid_email: "account.errInvalidEmail",
  email_taken: "account.errEmailTaken",
  email_code_required: "account.errEmailCodeRequired",
  email_code_invalid: "account.errEmailCodeInvalid",
  email_code_expired: "account.errEmailCodeExpired",
  email_code_too_many_attempts: "account.errEmailCodeTooManyAttempts",
  email_cooldown: "account.errEmailCooldown",
  email_send_failed: "account.errEmailSendFailed",
  smtp_not_configured: "account.errSmtpNotConfigured",
  invalid_login_challenge: "account.errInvalidLoginChallenge",
  ambiguous_email: "account.errAmbiguousEmail",
  device_limit_reached: "account.errDeviceLimitReached",
  network_error: "account.errNetwork",
  tls_error: "account.errNetwork",
  invalid_server: "account.errNetwork",
};

const mapAuthError = (t: ReturnType<typeof useT>, err: unknown): string => {
  const ae = toAccountError(err);
  const key = AUTH_ERROR_KEYS[ae.code];
  return key ? t(key) : ae.message;
};

function FieldRow({ label, right, children }: { label: string; right?: ReactNode; children: ReactNode }) {
  return (
    <label className="auth-field">
      {right ? <div className="auth-label-row"><span className="auth-label">{label}</span>{right}</div> : <span className="auth-label">{label}</span>}
      {children}
    </label>
  );
}

function InputWrap({ icon, right, ...props }: InputHTMLAttributes<HTMLInputElement> & { icon: ReactNode; right?: ReactNode }) {
  return (
    <div className="auth-input-wrap">
      {icon}
      <input {...props} />
      {right}
    </div>
  );
}

function PasswordInput({ label, rightLabel, show, onToggleShow, t, ...props }: InputHTMLAttributes<HTMLInputElement> & {
  label: string; rightLabel?: ReactNode; show: boolean; onToggleShow: () => void; t: ReturnType<typeof useT>;
}) {
  return (
    <FieldRow label={label} right={rightLabel}>
      <InputWrap
        icon={<IconLock size={16} className="auth-input-icon" />}
        type={show ? "text" : "password"}
        {...props}
        right={
          <button type="button" className="auth-eye-btn" aria-label={show ? t("account.hidePassword") : t("account.showPassword")} onClick={onToggleShow}>
            {show ? <IconEyeOff size={16} /> : <IconEye size={16} />}
          </button>
        }
      />
    </FieldRow>
  );
}

export function AuthDialog() {
  const t = useT();
  const mode = useStore((s) => s.authModal);
  const account = useStore((s) => s.account);
  const signedIn = Boolean(account?.signedIn && account.user);
  const pendingTicket = Boolean(account?.pendingTicket && !signedIn);

  const [serverInfo, setServerInfo] = useState<ServerAuthInfo | null>(null);
  const [username, setUsername] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [email, setEmail] = useState("");
  const [emailCode, setEmailCode] = useState("");
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [inviteCode, setInviteCode] = useState("");
  const [cooldown, setCooldown] = useState(0);
  const [sendingCode, setSendingCode] = useState(false);
  const [codeSent, setCodeSent] = useState(false);
  const [challenge, setChallenge] = useState<LoginChallenge | null>(null);
  const [resetDone, setResetDone] = useState(false);
  const [showPwd, setShowPwd] = useState(false);
  const [showConfirmPwd, setShowConfirmPwd] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [browserLoginUrl, setBrowserLoginUrl] = useState<string | null>(null);

  useEffect(() => {
    if (cooldown <= 0) return;
    const timer = window.setInterval(() => setCooldown((p) => (p <= 1 ? 0 : p - 1)), 1000);
    return () => window.clearInterval(timer);
  }, [cooldown > 0]);

  useEffect(() => {
    if (!pendingTicket || signedIn) setBrowserLoginUrl(null);
  }, [pendingTicket, signedIn]);

  useEffect(() => {
    if (!pendingTicket) return;
    let cancelled = false;
    const timer = window.setInterval(() => {
      void pollBrowserLogin().then(
        (res) => { if (!cancelled && res.status === "approved") { setError(null); setBusy(false); setBrowserLoginUrl(null); } },
        (err) => { if (!cancelled) { setError(mapAuthError(t, err)); setBusy(false); } },
      );
    }, 1500);
    return () => { cancelled = true; window.clearInterval(timer); };
  }, [pendingTicket, t]);

  useEffect(() => {
    if (!mode || signedIn || !api.account) return;
    let cancelled = false;
    setError(null);
    void fetchServerAuthInfo().then((info) => { if (!cancelled) setServerInfo(info); }, () => {});
    return () => { cancelled = true; };
  }, [mode, signedIn, account?.server]);

  useEffect(() => {
    if (!mode || signedIn) return;
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape" && !busy) { setBrowserLoginUrl(null); store.closeAuth(); } };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [mode, signedIn, busy]);

  if (!mode || signedIn || !api.account) return null;

  const isSetup = Boolean(serverInfo?.needsSetup);
  const regMode = serverInfo?.registrationMode ?? "open";
  const verifyEmailOnRegister = Boolean(serverInfo?.email?.verifyOnRegister);
  const passwordResetEnabled = Boolean(serverInfo?.email?.passwordResetEnabled);
  const effectiveMode: "setup" | AuthModalMode = isSetup ? "setup" : mode;
  const providers = [
    serverInfo?.oauth.google && "Google",
    serverInfo?.oauth.github && "GitHub",
    serverInfo?.oauth.wechat && t("account.providerWechat"),
  ].filter(Boolean) as string[];

  const resetEmailState = () => { setEmailCode(""); setCooldown(0); setCodeSent(false); setChallenge(null); setResetDone(false); };
  const switchMode = (next: AuthModalMode) => { setError(null); setConfirmPassword(""); setShowPwd(false); setShowConfirmPwd(false); resetEmailState(); store.openAuth(next); };
  const handleClose = () => { if (!busy) { setError(null); setBrowserLoginUrl(null); resetEmailState(); store.closeAuth(); } };

  const runBusy = async (fn: () => Promise<unknown>, onErr?: (err: unknown) => void) => {
    setBusy(true); setError(null);
    try { await fn(); }
    catch (err) { setError(mapAuthError(t, err)); onErr?.(err); }
    finally { setBusy(false); }
  };

  const checkPasswordPair = () => {
    if (password.length < 8 || password.length > 128) return setError(t("account.errPasswordLength")), false;
    if (password !== confirmPassword) return setError(t("account.errPasswordMismatch")), false;
    return true;
  };

  const onSubmitLogin = (e: FormEvent) => {
    e.preventDefault();
    if (busy || !username.trim() || !password) return;
    void runBusy(async () => {
      const res = await loginWithPassword(username.trim(), password, getLang());
      if (isLoginChallenge(res)) {
        setChallenge(res); setEmail(""); setEmailCode("");
        setCodeSent(!res.needsEmailBinding);
        setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 0);
        return;
      }
      setPassword(""); resetEmailState();
    });
  };

  const onSendCode = async (purpose: "register" | "login" | "reset_password") => {
    if (sendingCode || cooldown > 0) return;
    setError(null);
    const trimmed = email.trim();
    const needsAddress = purpose !== "login" || Boolean(challenge?.needsEmailBinding);
    if (needsAddress && (!trimmed || !trimmed.includes("@"))) return setError(t("account.errInvalidEmail"));
    setSendingCode(true);
    try {
      const res = await sendEmailCode({
        purpose, email: needsAddress ? trimmed : undefined,
        challengeToken: purpose === "login" ? challenge?.challengeToken : undefined, lang: getLang(),
      });
      setCodeSent(true);
      setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 60);
    } catch (err) { setError(mapAuthError(t, err)); }
    finally { setSendingCode(false); }
  };

  const onSubmitChallenge = (e: FormEvent) => {
    e.preventDefault();
    if (!challenge || busy || !emailCode.trim()) return;
    if (challenge.needsEmailBinding && (!email.trim() || !email.trim().includes("@"))) return setError(t("account.errInvalidEmail"));
    void runBusy(async () => {
      await verifyLoginEmail({
        challengeToken: challenge.challengeToken, code: emailCode.trim(),
        email: challenge.needsEmailBinding ? email.trim() : undefined,
      });
      setPassword(""); resetEmailState();
    });
  };

  const onSubmitForgot = (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const trimmed = email.trim();
    if (!trimmed || !trimmed.includes("@")) return setError(t("account.errInvalidEmail"));
    if (!emailCode.trim()) return setError(t("account.errEmailCodeRequired"));
    if (!checkPasswordPair()) return;
    void runBusy(async () => {
      await confirmPasswordReset({ email: trimmed, code: emailCode.trim(), newPassword: password });
      setPassword(""); setConfirmPassword(""); setEmailCode(""); setResetDone(true);
    });
  };

  const onSubmitRegister = (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const u = username.trim();
    if (!USERNAME_RE.test(u)) return setError(t("account.errUsernameRule"));
    if (verifyEmailOnRegister) {
      if (!email.trim() || !email.trim().includes("@")) return setError(t("account.errEmailRequired"));
      if (!emailCode.trim()) return setError(t("account.errEmailCodeRequired"));
    }
    if (!checkPasswordPair()) return;
    if (regMode === "invite" && !inviteCode.trim()) return setError(t("account.errInviteRequired"));
    void runBusy(async () => {
      await registerWithPassword({
        username: u, password, displayName: displayName.trim() || undefined,
        inviteCode: inviteCode.trim() || undefined, email: email.trim() || undefined,
        emailCode: verifyEmailOnRegister ? emailCode.trim() : undefined,
      });
      setPassword(""); setConfirmPassword(""); resetEmailState();
    });
  };

  const onSubmitSetup = (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const u = username.trim();
    if (!USERNAME_RE.test(u)) return setError(t("account.errUsernameRule"));
    if (!checkPasswordPair()) return;
    void runBusy(
      async () => {
        await completeServerSetup({ username: u, password, displayName: displayName.trim() || undefined });
        setPassword(""); setConfirmPassword("");
      },
      (err) => { if (toAccountError(err).code === "setup_completed") void fetchServerAuthInfo().then(setServerInfo).catch(() => {}); },
    );
  };

  const title = effectiveMode === "setup" ? t("account.authSetupTitle")
    : effectiveMode === "forgot" ? t("account.authForgotTitle")
    : effectiveMode === "register" ? t("account.authRegisterTitle")
    : challenge ? t("account.verifyLoginTitle") : t("account.authLoginTitle");
  const subtitle = effectiveMode === "setup" ? t("account.authSetupSub")
    : effectiveMode === "forgot" ? t("account.authForgotSub")
    : effectiveMode === "register" ? t("account.authRegisterSub")
    : challenge ? (challenge.needsEmailBinding ? t("account.verifyLoginBindSub") : t("account.verifyLoginSentSub", { email: challenge.maskedEmail }))
    : t("account.authLoginSub");

  const codeBtnText = sendingCode ? t("account.submitting") : cooldown > 0 ? t("account.resendIn", { secs: cooldown }) : codeSent ? t("account.resendCode") : t("account.sendCode");
  const sendCodeBtn = (purpose: "register" | "login" | "reset_password") => (
    <button type="button" className="auth-code-btn" disabled={busy || sendingCode || cooldown > 0} onClick={() => void onSendCode(purpose)}>
      {codeBtnText}
    </button>
  );
  const emailCodeInput = (autoFocus = false) => (
    <FieldRow label={t("account.emailCode")}>
      <InputWrap
        icon={<IconKey size={16} className="auth-input-icon" />} type="text" autoFocus={autoFocus}
        inputMode="numeric" maxLength={6} value={emailCode} onChange={(e) => setEmailCode(e.target.value)}
        placeholder={t("account.emailCodePlaceholder")} autoComplete="one-time-code" disabled={busy}
      />
    </FieldRow>
  );
  const usernameAndDisplayFields = () => (
    <>
      <FieldRow label={t("account.registerUsername")}>
        <InputWrap
          icon={<IconUser size={16} className="auth-input-icon" />} type="text" autoFocus value={username}
          onChange={(e) => setUsername(e.target.value)} placeholder={t("account.registerUsernameHint")} autoComplete="username" disabled={busy}
        />
      </FieldRow>
      <FieldRow label={t("account.displayName")}>
        <InputWrap
          icon={<IconUserPlus size={16} className="auth-input-icon" />} type="text" value={displayName}
          onChange={(e) => setDisplayName(e.target.value)} placeholder={t("account.displayNamePlaceholder")} disabled={busy}
        />
      </FieldRow>
    </>
  );
  const confirmPasswordField = () => (
    <PasswordInput
      label={t("account.confirmPassword")} show={showConfirmPwd} onToggleShow={() => setShowConfirmPwd((v) => !v)} t={t}
      value={confirmPassword} onChange={(e) => setConfirmPassword(e.target.value)} placeholder={t("account.confirmPasswordPlaceholder")}
      autoComplete="new-password" disabled={busy}
    />
  );
  const portalFooter = (left: ReactNode) => (
    <div className="auth-footer">
      {left}
      <button type="button" className="am-link" onClick={() => void openAccountPortal().catch((err) => setError(mapAuthError(t, err)))}>
        {t("account.openPortal")}
      </button>
    </div>
  );

  return (
    <div className="modal-backdrop" data-tauri-drag-region="false" onPointerDown={(e) => e.target === e.currentTarget && handleClose()}>
      <div className="auth-modal" role="dialog" aria-modal="true" aria-labelledby="auth-dialog-title">
        <button type="button" className="auth-close icon-btn" aria-label={t("confirm.cancel")} disabled={busy} onClick={handleClose}><IconClose size={17} /></button>

        <div className="auth-head">
          <div className="auth-logo-wrap"><Logo size={32} /></div>
          {effectiveMode === "setup" && <span className="auth-setup-badge">{t("account.setupBadge")}</span>}
          <h2 id="auth-dialog-title">{title}</h2>
          <p className="muted small">{subtitle}</p>
        </div>

        {effectiveMode !== "setup" && effectiveMode !== "forgot" && !pendingTicket && !challenge && (
          <div className="segmented auth-tabs" role="tablist" aria-label={t("account.title")}>
            {([["login", t("account.tabLogin")], ["register", t("account.tabRegister")]] as const).map(([m, label]) => (
              <button key={m} type="button" role="tab" aria-selected={effectiveMode === m} className={effectiveMode === m ? "active" : ""} onClick={() => switchMode(m)}>{label}</button>
            ))}
          </div>
        )}

        {error && <div className="error-box left auth-error" role="alert"><IconWarn size={15} /><span>{error}</span></div>}

        {pendingTicket ? (
          <div className="auth-pending-box">
            <span className="spinner large" />
            <p className="muted small">{t("account.browserWaiting")}</p>
            {browserLoginUrl && (
              <a href={browserLoginUrl} target="_blank" rel="noopener noreferrer" className="secondary-btn small">
                {t("account.openBrowserLink")}
              </a>
            )}
            <button type="button" className="ghost-btn small" onClick={() => { setError(null); setBrowserLoginUrl(null); void cancelBrowserLogin().catch(() => {}); }}>{t("account.cancelBrowser")}</button>
          </div>
        ) : effectiveMode === "setup" ? (
          <form className="auth-form" onSubmit={onSubmitSetup}>
            {usernameAndDisplayFields()}
            <PasswordInput label={t("account.password")} show={showPwd} onToggleShow={() => setShowPwd((v) => !v)} t={t} value={password} onChange={(e) => setPassword(e.target.value)} placeholder={t("account.passwordHint")} autoComplete="new-password" disabled={busy} />
            {confirmPasswordField()}
            <button type="submit" className="primary-btn auth-submit" disabled={busy || !username.trim() || !password || !confirmPassword}>
              {busy ? <span className="spinner" /> : <IconUserPlus size={17} />}
              <span>{busy ? t("account.submitting") : t("account.submitSetup")}</span>
            </button>
          </form>
        ) : effectiveMode === "forgot" ? (
          !passwordResetEnabled ? (
            <div className="auth-disabled-card">
              <div className="auth-disabled-icon"><IconInfo size={20} /></div>
              <p className="muted small">{t("account.forgotDisabledHint")}</p>
              <div className="auth-disabled-actions"><button type="button" className="secondary-btn" onClick={() => switchMode("login")}>{t("account.backToLogin")}</button></div>
            </div>
          ) : resetDone ? (
            <div className="auth-form">
              <div className="auth-success-banner">{t("account.forgotSuccess")}</div>
              <button type="button" className="primary-btn auth-submit" onClick={() => switchMode("login")}>{t("account.backToLogin")}</button>
            </div>
          ) : (
            <>
              <form className="auth-form" onSubmit={onSubmitForgot}>
                <FieldRow label={t("account.email")}>
                  <div className="auth-code-row">
                    <InputWrap icon={<IconMail size={16} className="auth-input-icon" />} type="email" autoFocus value={email} onChange={(e) => setEmail(e.target.value)} placeholder={t("account.emailPlaceholder")} autoComplete="email" disabled={busy} />
                    {sendCodeBtn("reset_password")}
                  </div>
                </FieldRow>
                {codeSent && <div className="auth-hint-banner"><IconInfo size={15} /><span>{t("account.forgotSentBanner")}</span></div>}
                {emailCodeInput()}
                <PasswordInput label={t("account.newPassword")} show={showPwd} onToggleShow={() => setShowPwd((v) => !v)} t={t} value={password} onChange={(e) => setPassword(e.target.value)} placeholder={t("account.passwordHint")} autoComplete="new-password" disabled={busy} />
                {confirmPasswordField()}
                <button type="submit" className="primary-btn auth-submit" disabled={busy || !email.trim() || !emailCode.trim() || !password || !confirmPassword}>
                  {busy && <span className="spinner" />}<span>{busy ? t("account.submitting") : t("account.submitResetPassword")}</span>
                </button>
              </form>
              {portalFooter(<button type="button" className="text-btn small" onClick={() => switchMode("login")}>{t("account.backToLogin")}</button>)}
            </>
          )
        ) : effectiveMode === "login" && challenge ? (
          <form className="auth-form" onSubmit={onSubmitChallenge}>
            {challenge.needsEmailBinding ? (
              <FieldRow label={t("account.email")}>
                <div className="auth-code-row">
                  <InputWrap icon={<IconMail size={16} className="auth-input-icon" />} type="email" autoFocus value={email} onChange={(e) => setEmail(e.target.value)} placeholder={t("account.emailPlaceholder")} autoComplete="email" disabled={busy} />
                  {sendCodeBtn("login")}
                </div>
              </FieldRow>
            ) : (
              <div className="auth-hint-banner" style={{ justifyContent: "space-between", alignItems: "center" }}>
                <span>{challenge.maskedEmail}</span>
                <button type="button" className="auth-link-btn" disabled={busy || sendingCode || cooldown > 0} onClick={() => void onSendCode("login")}>
                  {sendingCode ? t("account.submitting") : cooldown > 0 ? t("account.resendIn", { secs: cooldown }) : t("account.resendCode")}
                </button>
              </div>
            )}
            {emailCodeInput(!challenge.needsEmailBinding)}
            <button type="submit" className="primary-btn auth-submit" disabled={busy || !emailCode.trim() || (challenge.needsEmailBinding && !email.trim())}>
              {busy && <span className="spinner" />}<span>{busy ? t("account.submitting") : t("account.submitVerifyLogin")}</span>
            </button>
            <button type="button" className="secondary-btn" disabled={busy} onClick={() => { setError(null); resetEmailState(); }}>{t("account.backToLogin")}</button>
          </form>
        ) : effectiveMode === "login" ? (
          <>
            <form className="auth-form" onSubmit={onSubmitLogin}>
              <FieldRow label={t("account.username")}>
                <InputWrap icon={<IconUser size={16} className="auth-input-icon" />} type="text" autoFocus value={username} onChange={(e) => setUsername(e.target.value)} placeholder={t("account.username")} autoComplete="username" disabled={busy} />
              </FieldRow>
              <PasswordInput
                label={t("account.password")} show={showPwd} onToggleShow={() => setShowPwd((v) => !v)} t={t}
                value={password} onChange={(e) => setPassword(e.target.value)} placeholder={t("account.password")} autoComplete="current-password" disabled={busy}
                rightLabel={passwordResetEnabled ? <button type="button" className="auth-link-btn" disabled={busy} onClick={() => switchMode("forgot")}>{t("account.forgotPassword")}</button> : undefined}
              />
              <button type="submit" className="primary-btn auth-submit" disabled={busy || !username.trim() || !password}>
                {busy && <span className="spinner" />}<span>{busy ? t("account.submitting") : t("account.submitLogin")}</span>
              </button>
            </form>
            <div className="auth-divider"><span>{t("account.orDivider")}</span></div>
            <button type="button" className="auth-oauth-btn" disabled={busy} onClick={() => !busy && void runBusy(async () => { const res = await startBrowserLogin(); setBrowserLoginUrl(res.loginUrl && /^https?:\/\//i.test(res.loginUrl) ? res.loginUrl : null); })}>
              <IconExternalLink size={15} />
              <span>{providers.length > 0 ? t("account.loginBrowserOAuth", { providers: providers.join(" / ") }) : t("account.loginBrowserAlt")}</span>
            </button>
            {portalFooter(<span><span className="muted small">{t("account.switchToRegisterPrompt")}</span> <button type="button" className="text-btn small" onClick={() => switchMode("register")}>{t("account.switchToRegisterLink")}</button></span>)}
          </>
        ) : regMode === "admin_only" ? (
          <div className="auth-disabled-card">
            <div className="auth-disabled-icon"><IconInfo size={20} /></div>
            <div className="auth-disabled-title">{t("account.registerDisabledTitle")}</div>
            <p className="muted small">{t("account.registerDisabledHint")}</p>
            <div className="auth-disabled-actions">
              <button type="button" className="secondary-btn" onClick={() => switchMode("login")}>{t("account.backToLogin")}</button>
              {providers.length > 0 && (
                <button type="button" className="ghost-btn small" disabled={busy} onClick={() => !busy && void runBusy(async () => { const res = await startBrowserLogin(); setBrowserLoginUrl(res.loginUrl && /^https?:\/\//i.test(res.loginUrl) ? res.loginUrl : null); })}>
                  <IconExternalLink size={14} /><span>{t("account.loginBrowserOAuth", { providers: providers.join(" / ") })}</span>
                </button>
              )}
            </div>
          </div>
        ) : (
          <>
            <form className="auth-form" onSubmit={onSubmitRegister}>
              {usernameAndDisplayFields()}
              <FieldRow label={verifyEmailOnRegister ? t("account.email") : t("account.emailOptional")}>
                {verifyEmailOnRegister ? (
                  <div className="auth-code-row">
                    <InputWrap icon={<IconMail size={16} className="auth-input-icon" />} type="email" value={email} onChange={(e) => setEmail(e.target.value)} placeholder={t("account.emailPlaceholder")} autoComplete="email" disabled={busy} />
                    {sendCodeBtn("register")}
                  </div>
                ) : (
                  <InputWrap icon={<IconMail size={16} className="auth-input-icon" />} type="email" value={email} onChange={(e) => setEmail(e.target.value)} placeholder={t("account.emailPlaceholder")} autoComplete="email" disabled={busy} />
                )}
              </FieldRow>
              {verifyEmailOnRegister && emailCodeInput()}
              <PasswordInput label={t("account.password")} show={showPwd} onToggleShow={() => setShowPwd((v) => !v)} t={t} value={password} onChange={(e) => setPassword(e.target.value)} placeholder={t("account.passwordHint")} autoComplete="new-password" disabled={busy} />
              {confirmPasswordField()}
              {regMode === "invite" && (
                <FieldRow label={t("account.inviteCode")}>
                  <InputWrap icon={<IconKey size={16} className="auth-input-icon" />} type="text" value={inviteCode} onChange={(e) => setInviteCode(e.target.value)} placeholder={t("account.inviteCodePlaceholder")} autoComplete="off" disabled={busy} />
                </FieldRow>
              )}
              <button
                type="submit" className="primary-btn auth-submit"
                disabled={busy || !username.trim() || !password || !confirmPassword || (verifyEmailOnRegister && (!email.trim() || !emailCode.trim())) || (regMode === "invite" && !inviteCode.trim())}
              >
                {busy && <span className="spinner" />}<span>{busy ? t("account.submitting") : t("account.submitRegister")}</span>
              </button>
            </form>
            {portalFooter(<span><span className="muted small">{t("account.switchToLoginPrompt")}</span> <button type="button" className="text-btn small" onClick={() => switchMode("login")}>{t("account.switchToLoginLink")}</button></span>)}
          </>
        )}
      </div>
    </div>
  );
}
