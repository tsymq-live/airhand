import { useEffect, useRef, useState } from "react";
import {
  logoutAccount,
  openAccountPortal,
  refreshAccountState,
} from "../lib/actions";
import { api } from "../lib/api";
import { useT } from "../lib/i18n";
import { accountErrorText } from "../lib/messages";
import { store, useStore } from "../lib/store";
import { IconBolt, IconExternalLink, IconLogout, IconUser } from "./Icons";

import { Paywall } from "./Paywall";

export function AccountButton() {
  const t = useT();
  const account = useStore((s) => s.account);
  const authOpen = useStore((s) => Boolean(s.authModal));
  const [paywall, setPaywall] = useState(false);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const anchor = useRef<HTMLDivElement>(null);

  const signedIn = Boolean(account?.signedIn && account.user);
  const user = account?.user ?? null;
  const sub = account?.subscription ?? null;
  const pendingTicket = Boolean(account?.pendingTicket && !signedIn);
  const label = user ? user.displayName || user.username : t("account.signIn");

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

  useEffect(() => {
    if (!open || !signedIn) return;
    void refreshAccountState().catch(() => {});
  }, [open, signedIn]);

  if (!api.account) return null;

  const onLogout = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await logoutAccount();
      setOpen(false);
    } catch (err) {
      setError(accountErrorText(err));
    } finally {
      setBusy(false);
    }
  };

  const onOpenPortal = async () => {
    setError(null);
    try {
      await openAccountPortal();
    } catch (err) {
      setError(accountErrorText(err));
    }
  };

  return (
    <div className="menu-anchor" ref={anchor}>
      {paywall && signedIn && <Paywall currentPlan={sub?.planName} onClose={() => setPaywall(false)} />}
      <button
        className={`title-btn account-btn ${signedIn ? (open ? "on signed-in" : "signed-in") : authOpen ? "on signed-out" : "signed-out"}`}
        onClick={() => {
          if (!signedIn) {
            setOpen(false);
            store.openAuth("login");
            return;
          }
          setError(null);
          setOpen((v) => !v);
        }}
        data-tooltip={signedIn ? `${t("account.title")}: ${label}` : t("account.signIn")}
        aria-label={t("account.title")}
        aria-expanded={signedIn ? open : authOpen}
      >
        <IconUser size={16} />
        <span className="account-btn-text">{label}</span>
        {!signedIn && pendingTicket && <span className="account-pending-dot" />}
      </button>

      {open && signedIn && user && (
        <div className="popover app-menu account-menu" role="dialog" aria-label={t("account.title")} data-tauri-drag-region="false">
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

          {sub && (
            <div className="am-group account-plan-card">
              <div className="account-plan-head">
                <span className="account-plan-label">{t("account.planLabel")}</span>
                <div className="account-plan-title-row">
                  <span className="account-plan-name">{sub.planName}</span>
                  {sub.planBadge ? (
                    <span className="account-plan-badge">{sub.planBadge}</span>
                  ) : null}
                  {sub.adminExempt ? (
                    <span className="account-plan-badge accent">{t("account.planAdminExempt")}</span>
                  ) : sub.status === "expired" ? (
                    <span className="account-plan-badge warn">{t("account.planExpired")}</span>
                  ) : null}
                </div>
              </div>
              <div className="account-plan-quotas small muted">
                <span>
                  {t("account.planDevices", {
                    used: sub.boundDevices,
                    limit: sub.adminExempt || sub.maxOwnedDevices == null ? t("account.planUnlimited") : sub.maxOwnedDevices,
                  })}
                </span>
                <span>
                  {t("account.planSessions", {
                    used: sub.activeSessions,
                    limit: sub.adminExempt || sub.maxConcurrentSessions == null ? t("account.planUnlimited") : sub.maxConcurrentSessions,
                  })}
                </span>
                {!sub.adminExempt && sub.maxRelayKbps != null && (
                  <span>
                    {t("account.planBandwidth", {
                      rate: sub.maxRelayKbps >= 1024
                        ? `${Number((sub.maxRelayKbps / 1024).toFixed(1))} Mbps`
                        : `${sub.maxRelayKbps} kbps`,
                    })}
                  </span>
                )}
              </div>
            </div>
          )}

          {error && <div className="account-error">{error}</div>}

          <div className="am-group">
            {!sub?.adminExempt && (
              <button className="dd-item account-upgrade-link" type="button" onClick={() => { setOpen(false); setPaywall(true); }}>
                <span className="dd-main"><IconBolt size={15} /><span>{t("account.upgrade")}</span></span>
              </button>
            )}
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
        </div>
      )}
    </div>
  );
}
