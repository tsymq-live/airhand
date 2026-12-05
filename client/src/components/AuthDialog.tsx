// 原生登录、注册与首次管理员初始化对话框（Google 极简白底 + 克制浅绿点缀风格）。
import { useEffect, useState, type FormEvent } from "react";
import {
  cancelBrowserLogin,
  completeServerSetup,
  confirmPasswordReset,
  fetchServerAuthInfo,
  loginWithPassword,
  openAccountPortal,
  pollBrowserLogin,
  registerWithPassword,
  sendEmailCode,
  startBrowserLogin,
  toAccountError,
  verifyLoginEmail,
} from "../lib/actions";
import { api, isLoginChallenge, type LoginChallenge, type ServerAuthInfo } from "../lib/api";
import { getLang, useT } from "../lib/i18n";
import { store, useStore, type AuthModalMode } from "../lib/store";
import {
  IconClose,
  IconExternalLink,
  IconEye,
  IconEyeOff,
  IconInfo,
  IconKey,
  IconLock,
  IconMail,
  IconUser,
  IconUserPlus,
  IconWarn,
} from "./Icons";
import { Logo } from "./Logo";

const USERNAME_RE = /^[A-Za-z0-9][A-Za-z0-9_.-]{2,31}$/;

function mapAuthError(t: ReturnType<typeof useT>, err: unknown): string {
  const ae = toAccountError(err);
  switch (ae.code) {
    case "invalid_credentials":
      return t("account.errInvalidCredentials");
    case "username_taken":
      return t("account.errUsernameTaken");
    case "invalid_username":
      return t("account.errUsernameRule");
    case "invalid_password":
      return t("account.errPasswordLength");
    case "invite_required":
      return t("account.errInviteRequired");
    case "invalid_invite_code":
      return t("account.errInvalidInvite");
    case "invite_expired":
      return t("account.errInviteExpired");
    case "invite_exhausted":
      return t("account.errInviteExhausted");
    case "registration_disabled":
      return t("account.errRegistrationDisabled");
    case "account_disabled":
      return t("account.errAccountDisabled");
    case "rate_limited":
      return t("account.errRateLimited");
    case "setup_completed":
      return t("account.errSetupCompleted");
    case "email_required":
      return t("account.errEmailRequired");
    case "invalid_email":
      return t("account.errInvalidEmail");
    case "email_taken":
      return t("account.errEmailTaken");
    case "email_code_required":
      return t("account.errEmailCodeRequired");
    case "email_code_invalid":
      return t("account.errEmailCodeInvalid");
    case "email_code_expired":
      return t("account.errEmailCodeExpired");
    case "email_code_too_many_attempts":
      return t("account.errEmailCodeTooManyAttempts");
    case "email_cooldown":
      return t("account.errEmailCooldown");
    case "email_send_failed":
      return t("account.errEmailSendFailed");
    case "smtp_not_configured":
      return t("account.errSmtpNotConfigured");
    case "invalid_login_challenge":
      return t("account.errInvalidLoginChallenge");
    case "ambiguous_email":
      return t("account.errAmbiguousEmail");
    case "network_error":
    case "tls_error":
    case "invalid_server":
      return t("account.errNetwork");
    default:
      return ae.message;
  }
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

  useEffect(() => {
    if (cooldown <= 0) return;
    const timer = window.setInterval(() => {
      setCooldown((prev) => (prev <= 1 ? 0 : prev - 1));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [cooldown]);

  // 后台持续轮询浏览器授权票据（关闭弹窗或切换页面后仍可完成登录）
  useEffect(() => {
    if (!pendingTicket) return;
    let cancelled = false;
    const timer = window.setInterval(() => {
      void pollBrowserLogin().then(
        (res) => {
          if (cancelled) return;
          if (res.status === "approved") {
            setError(null);
            setBusy(false);
          }
        },
        (err) => {
          if (cancelled) return;
          setError(mapAuthError(t, err));
          setBusy(false);
        },
      );
    }, 1500);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [pendingTicket, t]);

  // 打开登录 / 注册框时拉取服务端注册策略与 OAuth 开关（非阻塞）
  useEffect(() => {
    if (!mode || signedIn || !api.account) return;
    let cancelled = false;
    setError(null);
    void fetchServerAuthInfo()
      .then((info) => {
        if (!cancelled) setServerInfo(info);
      })
      .catch(() => {
        // 离线或接口暂不可达时不阻断基础账号表单展示
      });
    return () => {
      cancelled = true;
    };
  }, [mode, signedIn, account?.server]);

  // Esc 关闭弹窗
  useEffect(() => {
    if (!mode || signedIn) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) store.closeAuth();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [mode, signedIn, busy]);

  if (!mode || signedIn || !api.account) return null;

  const isSetup = Boolean(serverInfo?.needsSetup);
  const regMode = serverInfo?.registrationMode ?? "open";
  const verifyEmailOnRegister = Boolean(serverInfo?.email?.verifyOnRegister);
  const passwordResetEnabled = Boolean(serverInfo?.email?.passwordResetEnabled);
  const effectiveMode: "setup" | AuthModalMode = isSetup ? "setup" : mode;

  const providers: string[] = [];
  if (serverInfo?.oauth.google) providers.push("Google");
  if (serverInfo?.oauth.github) providers.push("GitHub");
  if (serverInfo?.oauth.wechat) providers.push(t("account.providerWechat"));

  const resetEmailState = () => {
    setEmailCode("");
    setCooldown(0);
    setCodeSent(false);
    setChallenge(null);
    setResetDone(false);
  };

  const switchMode = (next: AuthModalMode) => {
    setError(null);
    setConfirmPassword("");
    setShowPwd(false);
    setShowConfirmPwd(false);
    resetEmailState();
    store.openAuth(next);
  };

  const handleClose = () => {
    if (busy) return;
    setError(null);
    resetEmailState();
    store.closeAuth();
  };

  const onSubmitLogin = async (e: FormEvent) => {
    e.preventDefault();
    if (busy || !username.trim() || !password) return;
    setBusy(true);
    setError(null);
    try {
      const res = await loginWithPassword(username.trim(), password, getLang());
      if (isLoginChallenge(res)) {
        setChallenge(res);
        setEmail("");
        setEmailCode("");
        setCodeSent(!res.needsEmailBinding);
        setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 0);
        return;
      }
      setPassword("");
      resetEmailState();
    } catch (err) {
      setError(mapAuthError(t, err));
    } finally {
      setBusy(false);
    }
  };

  const onSendCode = async (purpose: "register" | "login" | "reset_password") => {
    if (sendingCode || cooldown > 0) return;
    setError(null);
    const trimmedEmail = email.trim();
    const needsAddress =
      purpose !== "login" || Boolean(challenge?.needsEmailBinding);
    if (needsAddress && (!trimmedEmail || !trimmedEmail.includes("@"))) {
      setError(t("account.errInvalidEmail"));
      return;
    }
    setSendingCode(true);
    try {
      const res = await sendEmailCode({
        purpose,
        email: needsAddress ? trimmedEmail : undefined,
        challengeToken: purpose === "login" ? challenge?.challengeToken : undefined,
        lang: getLang(),
      });
      setCodeSent(true);
      setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 60);
    } catch (err) {
      setError(mapAuthError(t, err));
    } finally {
      setSendingCode(false);
    }
  };

  const onSubmitChallenge = async (e: FormEvent) => {
    e.preventDefault();
    if (!challenge || busy || !emailCode.trim()) return;
    if (challenge.needsEmailBinding && (!email.trim() || !email.trim().includes("@"))) {
      setError(t("account.errInvalidEmail"));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await verifyLoginEmail({
        challengeToken: challenge.challengeToken,
        code: emailCode.trim(),
        email: challenge.needsEmailBinding ? email.trim() : undefined,
      });
      setPassword("");
      resetEmailState();
    } catch (err) {
      setError(mapAuthError(t, err));
    } finally {
      setBusy(false);
    }
  };

  const onSubmitForgot = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const trimmedEmail = email.trim();
    if (!trimmedEmail || !trimmedEmail.includes("@")) {
      setError(t("account.errInvalidEmail"));
      return;
    }
    if (!emailCode.trim()) {
      setError(t("account.errEmailCodeRequired"));
      return;
    }
    if (password.length < 8 || password.length > 128) {
      setError(t("account.errPasswordLength"));
      return;
    }
    if (password !== confirmPassword) {
      setError(t("account.errPasswordMismatch"));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await confirmPasswordReset({
        email: trimmedEmail,
        code: emailCode.trim(),
        newPassword: password,
      });
      setPassword("");
      setConfirmPassword("");
      setEmailCode("");
      setResetDone(true);
    } catch (err) {
      setError(mapAuthError(t, err));
    } finally {
      setBusy(false);
    }
  };

  const onSubmitRegister = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const u = username.trim();
    if (!USERNAME_RE.test(u)) {
      setError(t("account.errUsernameRule"));
      return;
    }
    if (verifyEmailOnRegister) {
      if (!email.trim() || !email.trim().includes("@")) {
        setError(t("account.errEmailRequired"));
        return;
      }
      if (!emailCode.trim()) {
        setError(t("account.errEmailCodeRequired"));
        return;
      }
    }
    if (password.length < 8 || password.length > 128) {
      setError(t("account.errPasswordLength"));
      return;
    }
    if (password !== confirmPassword) {
      setError(t("account.errPasswordMismatch"));
      return;
    }
    if (regMode === "invite" && !inviteCode.trim()) {
      setError(t("account.errInviteRequired"));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await registerWithPassword({
        username: u,
        password,
        displayName: displayName.trim() || undefined,
        inviteCode: inviteCode.trim() || undefined,
        email: email.trim() || undefined,
        emailCode: verifyEmailOnRegister ? emailCode.trim() : undefined,
      });
      setPassword("");
      setConfirmPassword("");
      resetEmailState();
    } catch (err) {
      setError(mapAuthError(t, err));
    } finally {
      setBusy(false);
    }
  };

  const onSubmitSetup = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const u = username.trim();
    if (!USERNAME_RE.test(u)) {
      setError(t("account.errUsernameRule"));
      return;
    }
    if (password.length < 8 || password.length > 128) {
      setError(t("account.errPasswordLength"));
      return;
    }
    if (password !== confirmPassword) {
      setError(t("account.errPasswordMismatch"));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await completeServerSetup({
        username: u,
        password,
        displayName: displayName.trim() || undefined,
      });
      setPassword("");
      setConfirmPassword("");
    } catch (err) {
      const ae = toAccountError(err);
      setError(mapAuthError(t, err));
      if (ae.code === "setup_completed") {
        void fetchServerAuthInfo().then(setServerInfo).catch(() => {});
      }
    } finally {
      setBusy(false);
    }
  };

  const onBrowserLogin = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await startBrowserLogin();
    } catch (err) {
      setError(mapAuthError(t, err));
    } finally {
      setBusy(false);
    }
  };

  const onCancelBrowser = async () => {
    setError(null);
    await cancelBrowserLogin().catch(() => {});
  };

  const onOpenPortal = async () => {
    setError(null);
    try {
      await openAccountPortal();
    } catch (err) {
      setError(mapAuthError(t, err));
    }
  };

  const title =
    effectiveMode === "setup"
      ? t("account.authSetupTitle")
      : effectiveMode === "forgot"
        ? t("account.authForgotTitle")
        : effectiveMode === "register"
          ? t("account.authRegisterTitle")
          : challenge
            ? t("account.verifyLoginTitle")
            : t("account.authLoginTitle");
  const subtitle =
    effectiveMode === "setup"
      ? t("account.authSetupSub")
      : effectiveMode === "forgot"
        ? t("account.authForgotSub")
        : effectiveMode === "register"
          ? t("account.authRegisterSub")
          : challenge
            ? challenge.needsEmailBinding
              ? t("account.verifyLoginBindSub")
              : t("account.verifyLoginSentSub", { email: challenge.maskedEmail })
            : t("account.authLoginSub");

  const registerDisabled = effectiveMode === "register" && regMode === "admin_only";

  return (
    <div
      className="modal-backdrop"
      data-tauri-drag-region="false"
      onPointerDown={(e) => e.target === e.currentTarget && handleClose()}
    >
      <div className="auth-modal" role="dialog" aria-modal="true" aria-labelledby="auth-dialog-title">
        <button
          type="button"
          className="auth-close icon-btn"
          aria-label={t("confirm.cancel")}
          disabled={busy}
          onClick={handleClose}
        >
          <IconClose size={17} />
        </button>

        <div className="auth-head">
          <div className="auth-logo-wrap">
            <Logo size={32} />
          </div>
          {effectiveMode === "setup" && <span className="auth-setup-badge">{t("account.setupBadge")}</span>}
          <h2 id="auth-dialog-title">{title}</h2>
          <p className="muted small">{subtitle}</p>
        </div>

        {effectiveMode !== "setup" && effectiveMode !== "forgot" && !pendingTicket && !challenge && (
          <div className="segmented auth-tabs" role="tablist" aria-label={t("account.title")}>
            <button
              type="button"
              role="tab"
              aria-selected={effectiveMode === "login"}
              className={effectiveMode === "login" ? "active" : ""}
              onClick={() => switchMode("login")}
            >
              {t("account.tabLogin")}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={effectiveMode === "register"}
              className={effectiveMode === "register" ? "active" : ""}
              onClick={() => switchMode("register")}
            >
              {t("account.tabRegister")}
            </button>
          </div>
        )}

        {error && (
          <div className="error-box left auth-error" role="alert">
            <IconWarn size={15} />
            <span>{error}</span>
          </div>
        )}

        {pendingTicket ? (
          <div className="auth-pending-box">
            <span className="spinner large" />
            <p className="muted small">{t("account.browserWaiting")}</p>
            <button type="button" className="ghost-btn small" onClick={() => void onCancelBrowser()}>
              {t("account.cancelBrowser")}
            </button>
          </div>
        ) : effectiveMode === "setup" ? (
          <form className="auth-form" onSubmit={(e) => void onSubmitSetup(e)}>
            <label className="auth-field">
              <span className="auth-label">{t("account.registerUsername")}</span>
              <div className="auth-input-wrap">
                <IconUser size={16} className="auth-input-icon" />
                <input
                  type="text"
                  autoFocus
                  value={username}
                  onChange={(e) => setUsername(e.target.value)}
                  placeholder={t("account.registerUsernameHint")}
                  autoComplete="username"
                  disabled={busy}
                />
              </div>
            </label>

            <label className="auth-field">
              <span className="auth-label">{t("account.displayName")}</span>
              <div className="auth-input-wrap">
                <IconUserPlus size={16} className="auth-input-icon" />
                <input
                  type="text"
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  placeholder={t("account.displayNamePlaceholder")}
                  disabled={busy}
                />
              </div>
            </label>

            <label className="auth-field">
              <span className="auth-label">{t("account.password")}</span>
              <div className="auth-input-wrap">
                <IconLock size={16} className="auth-input-icon" />
                <input
                  type={showPwd ? "text" : "password"}
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  placeholder={t("account.passwordHint")}
                  autoComplete="new-password"
                  disabled={busy}
                />
                <button
                  type="button"
                  className="auth-eye-btn"
                  aria-label={showPwd ? t("account.hidePassword") : t("account.showPassword")}
                  onClick={() => setShowPwd((v) => !v)}
                >
                  {showPwd ? <IconEyeOff size={16} /> : <IconEye size={16} />}
                </button>
              </div>
            </label>

            <label className="auth-field">
              <span className="auth-label">{t("account.confirmPassword")}</span>
              <div className="auth-input-wrap">
                <IconLock size={16} className="auth-input-icon" />
                <input
                  type={showConfirmPwd ? "text" : "password"}
                  value={confirmPassword}
                  onChange={(e) => setConfirmPassword(e.target.value)}
                  placeholder={t("account.confirmPasswordPlaceholder")}
                  autoComplete="new-password"
                  disabled={busy}
                />
                <button
                  type="button"
                  className="auth-eye-btn"
                  aria-label={showConfirmPwd ? t("account.hidePassword") : t("account.showPassword")}
                  onClick={() => setShowConfirmPwd((v) => !v)}
                >
                  {showConfirmPwd ? <IconEyeOff size={16} /> : <IconEye size={16} />}
                </button>
              </div>
            </label>

            <button
              type="submit"
              className="primary-btn auth-submit"
              disabled={busy || !username.trim() || !password || !confirmPassword}
            >
              {busy ? <span className="spinner" /> : <IconUserPlus size={17} />}
              <span>{busy ? t("account.submitting") : t("account.submitSetup")}</span>
            </button>
          </form>
        ) : effectiveMode === "forgot" ? (
          !passwordResetEnabled ? (
            <div className="auth-disabled-card">
              <div className="auth-disabled-icon">
                <IconInfo size={20} />
              </div>
              <p className="muted small">{t("account.forgotDisabledHint")}</p>
              <div className="auth-disabled-actions">
                <button type="button" className="secondary-btn" onClick={() => switchMode("login")}>
                  {t("account.backToLogin")}
                </button>
              </div>
            </div>
          ) : resetDone ? (
            <div className="auth-form">
              <div className="auth-success-banner">{t("account.forgotSuccess")}</div>
              <button
                type="button"
                className="primary-btn auth-submit"
                onClick={() => switchMode("login")}
              >
                {t("account.backToLogin")}
              </button>
            </div>
          ) : (
            <>
              <form className="auth-form" onSubmit={(e) => void onSubmitForgot(e)}>
                <label className="auth-field">
                  <span className="auth-label">{t("account.email")}</span>
                  <div className="auth-code-row">
                    <div className="auth-input-wrap">
                      <IconMail size={16} className="auth-input-icon" />
                      <input
                        type="email"
                        autoFocus
                        value={email}
                        onChange={(e) => setEmail(e.target.value)}
                        placeholder={t("account.emailPlaceholder")}
                        autoComplete="email"
                        disabled={busy}
                      />
                    </div>
                    <button
                      type="button"
                      className="auth-code-btn"
                      disabled={busy || sendingCode || cooldown > 0}
                      onClick={() => void onSendCode("reset_password")}
                    >
                      {sendingCode
                        ? t("account.submitting")
                        : cooldown > 0
                          ? t("account.resendIn", { secs: cooldown })
                          : codeSent
                            ? t("account.resendCode")
                            : t("account.sendCode")}
                    </button>
                  </div>
                </label>

                {codeSent && (
                  <div className="auth-hint-banner">
                    <IconInfo size={15} />
                    <span>{t("account.forgotSentBanner")}</span>
                  </div>
                )}

                <label className="auth-field">
                  <span className="auth-label">{t("account.emailCode")}</span>
                  <div className="auth-input-wrap">
                    <IconKey size={16} className="auth-input-icon" />
                    <input
                      type="text"
                      inputMode="numeric"
                      maxLength={6}
                      value={emailCode}
                      onChange={(e) => setEmailCode(e.target.value)}
                      placeholder={t("account.emailCodePlaceholder")}
                      autoComplete="one-time-code"
                      disabled={busy}
                    />
                  </div>
                </label>

                <label className="auth-field">
                  <span className="auth-label">{t("account.newPassword")}</span>
                  <div className="auth-input-wrap">
                    <IconLock size={16} className="auth-input-icon" />
                    <input
                      type={showPwd ? "text" : "password"}
                      value={password}
                      onChange={(e) => setPassword(e.target.value)}
                      placeholder={t("account.passwordHint")}
                      autoComplete="new-password"
                      disabled={busy}
                    />
                    <button
                      type="button"
                      className="auth-eye-btn"
                      aria-label={showPwd ? t("account.hidePassword") : t("account.showPassword")}
                      onClick={() => setShowPwd((v) => !v)}
                    >
                      {showPwd ? <IconEyeOff size={16} /> : <IconEye size={16} />}
                    </button>
                  </div>
                </label>

                <label className="auth-field">
                  <span className="auth-label">{t("account.confirmPassword")}</span>
                  <div className="auth-input-wrap">
                    <IconLock size={16} className="auth-input-icon" />
                    <input
                      type={showConfirmPwd ? "text" : "password"}
                      value={confirmPassword}
                      onChange={(e) => setConfirmPassword(e.target.value)}
                      placeholder={t("account.confirmPasswordPlaceholder")}
                      autoComplete="new-password"
                      disabled={busy}
                    />
                    <button
                      type="button"
                      className="auth-eye-btn"
                      aria-label={showConfirmPwd ? t("account.hidePassword") : t("account.showPassword")}
                      onClick={() => setShowConfirmPwd((v) => !v)}
                    >
                      {showConfirmPwd ? <IconEyeOff size={16} /> : <IconEye size={16} />}
                    </button>
                  </div>
                </label>

                <button
                  type="submit"
                  className="primary-btn auth-submit"
                  disabled={busy || !email.trim() || !emailCode.trim() || !password || !confirmPassword}
                >
                  {busy && <span className="spinner" />}
                  <span>{busy ? t("account.submitting") : t("account.submitResetPassword")}</span>
                </button>
              </form>

              <div className="auth-footer">
                <button type="button" className="text-btn small" onClick={() => switchMode("login")}>
                  {t("account.backToLogin")}
                </button>
                <button type="button" className="am-link" onClick={() => void onOpenPortal()}>
                  {t("account.openPortal")}
                </button>
              </div>
            </>
          )
        ) : effectiveMode === "login" && challenge ? (
          <form className="auth-form" onSubmit={(e) => void onSubmitChallenge(e)}>
            {challenge.needsEmailBinding ? (
              <label className="auth-field">
                <span className="auth-label">{t("account.email")}</span>
                <div className="auth-code-row">
                  <div className="auth-input-wrap">
                    <IconMail size={16} className="auth-input-icon" />
                    <input
                      type="email"
                      autoFocus
                      value={email}
                      onChange={(e) => setEmail(e.target.value)}
                      placeholder={t("account.emailPlaceholder")}
                      autoComplete="email"
                      disabled={busy}
                    />
                  </div>
                  <button
                    type="button"
                    className="auth-code-btn"
                    disabled={busy || sendingCode || cooldown > 0}
                    onClick={() => void onSendCode("login")}
                  >
                    {sendingCode
                      ? t("account.submitting")
                      : cooldown > 0
                        ? t("account.resendIn", { secs: cooldown })
                        : codeSent
                          ? t("account.resendCode")
                          : t("account.sendCode")}
                  </button>
                </div>
              </label>
            ) : (
              <div className="auth-hint-banner" style={{ justifyContent: "space-between", alignItems: "center" }}>
                <span>{challenge.maskedEmail}</span>
                <button
                  type="button"
                  className="auth-link-btn"
                  disabled={busy || sendingCode || cooldown > 0}
                  onClick={() => void onSendCode("login")}
                >
                  {sendingCode
                    ? t("account.submitting")
                    : cooldown > 0
                      ? t("account.resendIn", { secs: cooldown })
                      : t("account.resendCode")}
                </button>
              </div>
            )}

            <label className="auth-field">
              <span className="auth-label">{t("account.emailCode")}</span>
              <div className="auth-input-wrap">
                <IconKey size={16} className="auth-input-icon" />
                <input
                  type="text"
                  autoFocus={!challenge.needsEmailBinding}
                  inputMode="numeric"
                  maxLength={6}
                  value={emailCode}
                  onChange={(e) => setEmailCode(e.target.value)}
                  placeholder={t("account.emailCodePlaceholder")}
                  autoComplete="one-time-code"
                  disabled={busy}
                />
              </div>
            </label>

            <button
              type="submit"
              className="primary-btn auth-submit"
              disabled={busy || !emailCode.trim() || (challenge.needsEmailBinding && !email.trim())}
            >
              {busy && <span className="spinner" />}
              <span>{busy ? t("account.submitting") : t("account.submitVerifyLogin")}</span>
            </button>

            <button
              type="button"
              className="secondary-btn"
              disabled={busy}
              onClick={() => {
                setError(null);
                resetEmailState();
              }}
            >
              {t("account.backToLogin")}
            </button>
          </form>
        ) : effectiveMode === "login" ? (
          <>
            <form className="auth-form" onSubmit={(e) => void onSubmitLogin(e)}>
              <label className="auth-field">
                <span className="auth-label">{t("account.username")}</span>
                <div className="auth-input-wrap">
                  <IconUser size={16} className="auth-input-icon" />
                  <input
                    type="text"
                    autoFocus
                    value={username}
                    onChange={(e) => setUsername(e.target.value)}
                    placeholder={t("account.username")}
                    autoComplete="username"
                    disabled={busy}
                  />
                </div>
              </label>

              <label className="auth-field">
                <div className="auth-label-row">
                  <span className="auth-label">{t("account.password")}</span>
                  {passwordResetEnabled && (
                    <button
                      type="button"
                      className="auth-link-btn"
                      disabled={busy}
                      onClick={() => switchMode("forgot")}
                    >
                      {t("account.forgotPassword")}
                    </button>
                  )}
                </div>
                <div className="auth-input-wrap">
                  <IconLock size={16} className="auth-input-icon" />
                  <input
                    type={showPwd ? "text" : "password"}
                    value={password}
                    onChange={(e) => setPassword(e.target.value)}
                    placeholder={t("account.password")}
                    autoComplete="current-password"
                    disabled={busy}
                  />
                  <button
                    type="button"
                    className="auth-eye-btn"
                    aria-label={showPwd ? t("account.hidePassword") : t("account.showPassword")}
                    onClick={() => setShowPwd((v) => !v)}
                  >
                    {showPwd ? <IconEyeOff size={16} /> : <IconEye size={16} />}
                  </button>
                </div>
              </label>

              <button
                type="submit"
                className="primary-btn auth-submit"
                disabled={busy || !username.trim() || !password}
              >
                {busy && <span className="spinner" />}
                <span>{busy ? t("account.submitting") : t("account.submitLogin")}</span>
              </button>
            </form>

            <div className="auth-divider">
              <span>{t("account.orDivider")}</span>
            </div>

            <button
              type="button"
              className="auth-oauth-btn"
              disabled={busy}
              onClick={() => void onBrowserLogin()}
            >
              <IconExternalLink size={15} />
              <span>
                {providers.length > 0
                  ? t("account.loginBrowserOAuth", { providers: providers.join(" / ") })
                  : t("account.loginBrowserAlt")}
              </span>
            </button>

            <div className="auth-footer">
              <span>
                <span className="muted small">{t("account.switchToRegisterPrompt")}</span>{" "}
                <button type="button" className="text-btn small" onClick={() => switchMode("register")}>
                  {t("account.switchToRegisterLink")}
                </button>
              </span>
              <button type="button" className="am-link" onClick={() => void onOpenPortal()}>
                {t("account.openPortal")}
              </button>
            </div>
          </>
        ) : registerDisabled ? (
          <div className="auth-disabled-card">
            <div className="auth-disabled-icon">
              <IconInfo size={20} />
            </div>
            <div className="auth-disabled-title">{t("account.registerDisabledTitle")}</div>
            <p className="muted small">{t("account.registerDisabledHint")}</p>
            <div className="auth-disabled-actions">
              <button type="button" className="secondary-btn" onClick={() => switchMode("login")}>
                {t("account.backToLogin")}
              </button>
              {providers.length > 0 && (
                <button type="button" className="ghost-btn small" disabled={busy} onClick={() => void onBrowserLogin()}>
                  <IconExternalLink size={14} />
                  <span>{t("account.loginBrowserOAuth", { providers: providers.join(" / ") })}</span>
                </button>
              )}
            </div>
          </div>
        ) : (
          <>
            <form className="auth-form" onSubmit={(e) => void onSubmitRegister(e)}>
              <label className="auth-field">
                <span className="auth-label">{t("account.registerUsername")}</span>
                <div className="auth-input-wrap">
                  <IconUser size={16} className="auth-input-icon" />
                  <input
                    type="text"
                    autoFocus
                    value={username}
                    onChange={(e) => setUsername(e.target.value)}
                    placeholder={t("account.registerUsernameHint")}
                    autoComplete="username"
                    disabled={busy}
                  />
                </div>
              </label>

              <label className="auth-field">
                <span className="auth-label">{t("account.displayName")}</span>
                <div className="auth-input-wrap">
                  <IconUserPlus size={16} className="auth-input-icon" />
                  <input
                    type="text"
                    value={displayName}
                    onChange={(e) => setDisplayName(e.target.value)}
                    placeholder={t("account.displayNamePlaceholder")}
                    disabled={busy}
                  />
                </div>
              </label>

              <label className="auth-field">
                <span className="auth-label">
                  {verifyEmailOnRegister ? t("account.email") : t("account.emailOptional")}
                </span>
                {verifyEmailOnRegister ? (
                  <div className="auth-code-row">
                    <div className="auth-input-wrap">
                      <IconMail size={16} className="auth-input-icon" />
                      <input
                        type="email"
                        value={email}
                        onChange={(e) => setEmail(e.target.value)}
                        placeholder={t("account.emailPlaceholder")}
                        autoComplete="email"
                        disabled={busy}
                      />
                    </div>
                    <button
                      type="button"
                      className="auth-code-btn"
                      disabled={busy || sendingCode || cooldown > 0}
                      onClick={() => void onSendCode("register")}
                    >
                      {sendingCode
                        ? t("account.submitting")
                        : cooldown > 0
                          ? t("account.resendIn", { secs: cooldown })
                          : codeSent
                            ? t("account.resendCode")
                            : t("account.sendCode")}
                    </button>
                  </div>
                ) : (
                  <div className="auth-input-wrap">
                    <IconMail size={16} className="auth-input-icon" />
                    <input
                      type="email"
                      value={email}
                      onChange={(e) => setEmail(e.target.value)}
                      placeholder={t("account.emailPlaceholder")}
                      autoComplete="email"
                      disabled={busy}
                    />
                  </div>
                )}
              </label>

              {verifyEmailOnRegister && (
                <label className="auth-field">
                  <span className="auth-label">{t("account.emailCode")}</span>
                  <div className="auth-input-wrap">
                    <IconKey size={16} className="auth-input-icon" />
                    <input
                      type="text"
                      inputMode="numeric"
                      maxLength={6}
                      value={emailCode}
                      onChange={(e) => setEmailCode(e.target.value)}
                      placeholder={t("account.emailCodePlaceholder")}
                      autoComplete="one-time-code"
                      disabled={busy}
                    />
                  </div>
                </label>
              )}

              <label className="auth-field">
                <span className="auth-label">{t("account.password")}</span>
                <div className="auth-input-wrap">
                  <IconLock size={16} className="auth-input-icon" />
                  <input
                    type={showPwd ? "text" : "password"}
                    value={password}
                    onChange={(e) => setPassword(e.target.value)}
                    placeholder={t("account.passwordHint")}
                    autoComplete="new-password"
                    disabled={busy}
                  />
                  <button
                    type="button"
                    className="auth-eye-btn"
                    aria-label={showPwd ? t("account.hidePassword") : t("account.showPassword")}
                    onClick={() => setShowPwd((v) => !v)}
                  >
                    {showPwd ? <IconEyeOff size={16} /> : <IconEye size={16} />}
                  </button>
                </div>
              </label>

              <label className="auth-field">
                <span className="auth-label">{t("account.confirmPassword")}</span>
                <div className="auth-input-wrap">
                  <IconLock size={16} className="auth-input-icon" />
                  <input
                    type={showConfirmPwd ? "text" : "password"}
                    value={confirmPassword}
                    onChange={(e) => setConfirmPassword(e.target.value)}
                    placeholder={t("account.confirmPasswordPlaceholder")}
                    autoComplete="new-password"
                    disabled={busy}
                  />
                  <button
                    type="button"
                    className="auth-eye-btn"
                    aria-label={showConfirmPwd ? t("account.hidePassword") : t("account.showPassword")}
                    onClick={() => setShowConfirmPwd((v) => !v)}
                  >
                    {showConfirmPwd ? <IconEyeOff size={16} /> : <IconEye size={16} />}
                  </button>
                </div>
              </label>

              {regMode === "invite" && (
                <label className="auth-field">
                  <span className="auth-label">{t("account.inviteCode")}</span>
                  <div className="auth-input-wrap">
                    <IconKey size={16} className="auth-input-icon" />
                    <input
                      type="text"
                      value={inviteCode}
                      onChange={(e) => setInviteCode(e.target.value)}
                      placeholder={t("account.inviteCodePlaceholder")}
                      autoComplete="off"
                      disabled={busy}
                    />
                  </div>
                </label>
              )}

              <button
                type="submit"
                className="primary-btn auth-submit"
                disabled={
                  busy ||
                  !username.trim() ||
                  !password ||
                  !confirmPassword ||
                  (verifyEmailOnRegister && (!email.trim() || !emailCode.trim())) ||
                  (regMode === "invite" && !inviteCode.trim())
                }
              >
                {busy && <span className="spinner" />}
                <span>{busy ? t("account.submitting") : t("account.submitRegister")}</span>
              </button>
            </form>

            <div className="auth-footer">
              <span>
                <span className="muted small">{t("account.switchToLoginPrompt")}</span>{" "}
                <button type="button" className="text-btn small" onClick={() => switchMode("login")}>
                  {t("account.switchToLoginLink")}
                </button>
              </span>
              <button type="button" className="am-link" onClick={() => void onOpenPortal()}>
                {t("account.openPortal")}
              </button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
