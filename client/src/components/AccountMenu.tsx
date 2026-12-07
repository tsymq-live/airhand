import { useEffect, useRef, useState } from "react";
import {
  logoutAccount,
  openAccountPortal,
  toAccountError,
} from "../lib/actions";
import { api } from "../lib/api";
import { useT } from "../lib/i18n";
import { store, useStore } from "../lib/store";
import { IconExternalLink, IconLogout, IconUser } from "./Icons";

export function AccountButton() {
  const t = useT();
  const account = useStore((s) => s.account);
  const authOpen = useStore((s) => Boolean(s.authModal));
  const [open, setOpen] = useState(false);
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

  if (!api.account) return null;

  const signedIn = Boolean(account?.signedIn && account.user);
  const user = account?.user ?? null;
  const pendingTicket = Boolean(account?.pendingTicket && !signedIn);
  const label = user ? user.displayName || user.username : t("account.signIn");

  const onLogout = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await logoutAccount();
      setOpen(false);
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
        title={signedIn ? `${t("account.title")}: ${label}` : t("account.signIn")}
        aria-label={t("account.title")}
        aria-expanded={signedIn ? open : authOpen}
      >
        <IconUser size={16} />
        <span className="account-btn-text">{label}</span>
        {!signedIn && pendingTicket && <span className="account-pending-dot" />}
      </button>

      {open && signedIn && user && (
        <div className="popover app-menu account-menu" role="dialog" aria-label={t("account.title")}>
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
        </div>
      )}
    </div>
  );
}
