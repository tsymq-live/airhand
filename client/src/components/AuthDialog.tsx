// 原生登录、注册与首次管理员初始化对话框（Google 极简白底 + 克制浅绿点缀风格）。
import { useEffect, useState, type FormEvent } from "react";
import {
  cancelBrowserLogin,
  completeServerSetup,
  fetchServerAuthInfo,
  loginWithPassword,
  openAccountPortal,
  pollBrowserLogin,
  registerWithPassword,
  startBrowserLogin,
  toAccountError,
} from "../lib/actions";
import { api, type ServerAuthInfo } from "../lib/api";
import { useT } from "../lib/i18n";
import { store, useStore, type AuthModalMode } from "../lib/store";
import {
  IconClose,
  IconExternalLink,
  IconEye,
  IconEyeOff,
  IconInfo,
  IconKey,
  IconLock,
  IconServer,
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
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [inviteCode, setInviteCode] = useState("");
  const [showPwd, setShowPwd] = useState(false);
  const [showConfirmPwd, setShowConfirmPwd] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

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
  const effectiveMode: "setup" | AuthModalMode = isSetup ? "setup" : mode;

  const providers: string[] = [];
  if (serverInfo?.oauth.google) providers.push("Google");
  if (serverInfo?.oauth.github) providers.push("GitHub");
  if (serverInfo?.oauth.wechat) providers.push(t("account.providerWechat"));

  const switchMode = (next: AuthModalMode) => {
    setError(null);
    setConfirmPassword("");
    setShowPwd(false);
    setShowConfirmPwd(false);
    store.openAuth(next);
  };

  const handleClose = () => {
    if (busy) return;
    setError(null);
    store.closeAuth();
  };

  const onSubmitLogin = async (e: FormEvent) => {
    e.preventDefault();
    if (busy || !username.trim() || !password) return;
    setBusy(true);
    setError(null);
    try {
      await loginWithPassword(username.trim(), password);
      setPassword("");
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
      });
      setPassword("");
      setConfirmPassword("");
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
      : effectiveMode === "register"
        ? t("account.authRegisterTitle")
        : t("account.authLoginTitle");
  const subtitle =
    effectiveMode === "setup"
      ? t("account.authSetupSub")
      : effectiveMode === "register"
        ? t("account.authRegisterSub")
        : t("account.authLoginSub");

  const registerDisabled = effectiveMode === "register" && regMode === "admin_only";
  const serverHost = account?.resolvedApiUrl || account?.server;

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
          {serverHost && (
            <span className="auth-server-pill" title={serverHost}>
              <IconServer size={12} />
              <span className="ellipsis">{serverHost}</span>
            </span>
          )}
        </div>

        {effectiveMode !== "setup" && !pendingTicket && (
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
                <span className="auth-label">{t("account.password")}</span>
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
