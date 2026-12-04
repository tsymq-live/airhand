// 标题栏右侧的账号入口：密码登录、浏览器授权登录（OAuth/注册）、本机绑定与解绑、网页门户与登出。
import { useEffect, useRef, useState, type FormEvent } from "react";
import {
  bindCurrentHost,
  cancelBrowserLogin,
  loginWithPassword,
  logoutAccount,
  openAccountPortal,
  pollBrowserLogin,
  startBrowserLogin,
  toAccountError,
  unbindCurrentHost,
} from "../lib/actions";
import { api } from "../lib/api";
import { useT } from "../lib/i18n";
import { useStore } from "../lib/store";
import { IconExternalLink, IconLink, IconLogout, IconUser } from "./Icons";

export function AccountButton() {
  const t = useT();
  const account = useStore((s) => s.account);
  const [open, setOpen] = useState(false);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const anchor = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      if (!anchor.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("pointerdown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);

  // 浏览器授权等待期间持续轮询登录凭证状态（即使菜单中途收起也能完成）
  const pendingTicket = Boolean(account?.pendingTicket && !account.signedIn);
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
          const ae = toAccountError(err);
          setError(ae.message);
          setBusy(false);
        },
      );
    }, 1500);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [pendingTicket]);

  if (!api.account) return null;

  const signedIn = Boolean(account?.signedIn && account.user);
  const user = account?.user ?? null;
  const hostBound = account?.hostBound ?? null;
  const canBindHost = Boolean(api.account.bindHost && api.account.unbindHost);
  const label = user ? user.displayName || user.username : t("account.signIn");

  const onPasswordLogin = async (e: FormEvent) => {
    e.preventDefault();
    if (busy || !username.trim() || !password) return;
    setBusy(true);
    setError(null);
    try {
      await loginWithPassword(username.trim(), password);
      setPassword("");
    } catch (err) {
      setError(toAccountError(err).message);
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
      setError(toAccountError(err).message);
    } finally {
      setBusy(false);
    }
  };

  const onCancelBrowser = async () => {
    setError(null);
    await cancelBrowserLogin().catch(() => {});
  };

  const onBindHost = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await bindCurrentHost();
    } catch (err) {
      setError(toAccountError(err).message);
    } finally {
      setBusy(false);
    }
  };

  const onUnbindHost = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await unbindCurrentHost();
    } catch (err) {
      setError(toAccountError(err).message);
    } finally {
      setBusy(false);
    }
  };

  const onLogout = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await logoutAccount();
    } catch (err) {
      setError(toAccountError(err).message);
    } finally {
      setBusy(false);
    }
  };

  const onOpenPortal = async () => {
    setError(null);
    try {
      await openAccountPortal();
    } catch (err) {
      setError(toAccountError(err).message);
    }
  };

  return (
    <div className="menu-anchor" ref={anchor}>
      <button
        className={`title-btn account-btn ${open ? "on" : ""} ${signedIn ? "signed-in" : ""}`}
        onClick={() => {
          setError(null);
          setOpen((v) => !v);
        }}
        title={signedIn ? `${t("account.title")}: ${label}` : t("account.signIn")}
        aria-label={t("account.title")}
        aria-expanded={open}
      >
        <IconUser size={16} />
        <span className="account-btn-text">{label}</span>
        {canBindHost && hostBound && <span className="account-bound-dot" />}
      </button>

      {open && (
        <div className="popover app-menu account-menu" role="dialog" aria-label={t("account.title")}>
          {signedIn && user ? (
            <>
              <div className="am-head account-head">
                <div className="account-avatar">
                  {(user.displayName || user.username).slice(0, 1).toUpperCase()}
                </div>
                <div className="account-meta">
                  <div className="am-name">{user.displayName || user.username}</div>
                  <div className="muted small">
                    @{user.username}
                    {user.role ? ` · ${user.role}` : ""}
                  </div>
                </div>
              </div>

              {error && <div className="account-error">{error}</div>}

              {canBindHost && (
                <div className="am-group">
                  <div className="am-row am-stack">
                    <div className="am-row-line">
                      <span className="am-label">
                        <IconLink size={13} /> {t("account.hostBinding")}
                      </span>
                      <span className="small muted">
                        {hostBound ? t("account.boundTo", { username: hostBound.username }) : t("account.unbound")}
                      </span>
                    </div>
                    <div className="account-row-actions">
                      {hostBound ? (
                        <button className="account-action-btn danger" disabled={busy} onClick={() => void onUnbindHost()}>
                          {t("account.unbindHost")}
                        </button>
                      ) : (
                        <button className="account-action-btn primary" disabled={busy} onClick={() => void onBindHost()}>
                          {t("account.bindHost")}
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              )}

              <div className="am-group">
                <button className="dd-item" onClick={() => void onOpenPortal()}>
                  <span className="dd-main">
                    <IconExternalLink size={15} />
                    <span>{t("account.openPortal")}</span>
                  </span>
                </button>
                <button className="dd-item account-logout-item" disabled={busy} onClick={() => void onLogout()}>
                  <span className="dd-main">
                    <IconLogout size={15} />
                    <span>{t("account.logout")}</span>
                  </span>
                </button>
              </div>
            </>
          ) : (
            <div className="account-panel">
              <div className="account-panel-head">
                <span className="pop-title">{t("account.title")}</span>
                {account?.resolvedApiUrl && <span className="muted tiny account-url">{account.resolvedApiUrl}</span>}
              </div>

              {error && <div className="account-error">{error}</div>}

              {pendingTicket ? (
                <div className="account-pending">
                  <p className="muted small">{t("account.browserWaiting")}</p>
                  <button className="account-action-btn" onClick={() => void onCancelBrowser()}>
                    {t("account.cancelBrowser")}
                  </button>
                </div>
              ) : (
                <>
                  <form className="account-form" onSubmit={(e) => void onPasswordLogin(e)}>
                    <input
                      className="account-input"
                      type="text"
                      value={username}
                      onChange={(e) => setUsername(e.target.value)}
                      placeholder={t("account.username")}
                      autoComplete="username"
                      disabled={busy}
                    />
                    <input
                      className="account-input"
                      type="password"
                      value={password}
                      onChange={(e) => setPassword(e.target.value)}
                      placeholder={t("account.password")}
                      autoComplete="current-password"
                      disabled={busy}
                    />
                    <button
                      type="submit"
                      className="account-action-btn primary full"
                      disabled={busy || !username.trim() || !password}
                    >
                      {t("account.loginPassword")}
                    </button>
                  </form>

                  <div className="dd-sep" />

                  <div className="account-secondary-actions">
                    <button className="account-action-btn full" disabled={busy} onClick={() => void onBrowserLogin()}>
                      <IconExternalLink size={14} />
                      <span>{t("account.loginBrowser")}</span>
                    </button>
                    <button className="text-btn small" onClick={() => void onOpenPortal()}>
                      {t("account.openPortal")}
                    </button>
                  </div>
                </>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
