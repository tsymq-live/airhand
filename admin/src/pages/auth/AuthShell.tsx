import { useEffect, useState, type ReactNode } from "react";
import { IconGitHub, IconGlobe, IconGoogle, IconMoon, IconSun, IconWeChat } from "../../components/Icons";
import type { ThemeMode } from "../../components/Layout";
import { useToast } from "../../components/Toast";
import { api, oauthStartUrl } from "../../lib/api";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { HealthInfo } from "../../lib/types";

export function useEmailCode(onError: (msg: string | null) => void) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const [cooldown, setCooldown] = useState(0);
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);

  const counting = cooldown > 0;
  useEffect(() => {
    if (!counting) return;
    const id = window.setInterval(() => setCooldown((c) => (c <= 1 ? 0 : c - 1)), 1000);
    return () => window.clearInterval(id);
  }, [counting]);

  const send = async (
    purpose: "register" | "login" | "reset_password",
    opts: { email?: string; challengeToken?: string; requireEmail?: boolean }
  ) => {
    onError(null);
    const trimmed = opts.email?.trim();
    if (opts.requireEmail !== false && (!trimmed || !trimmed.includes("@"))) {
      onError(t.auth.enterEmailFirst);
      return;
    }
    setSending(true);
    try {
      const res = await api.sendEmailCode({
        purpose,
        email: trimmed,
        challengeToken: opts.challengeToken,
        lang,
      });
      setSent(true);
      setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 60);
      toast(t.auth.codeSentToast, "good");
    } catch (err) {
      onError(apiErrorMessage(err, t));
    } finally {
      setSending(false);
    }
  };

  return { cooldown, setCooldown, sending, sent, send };
}

export function SendCodeBtn({
  sending,
  cooldown,
  label,
  sm,
  onClick,
}: {
  sending: boolean;
  cooldown: number;
  label: string;
  sm?: boolean;
  onClick: () => void;
}) {
  const { t } = useI18n();
  return (
    <button
      type="button"
      className={`btn btn-secondary${sm ? " btn-sm" : ""}`}
      style={sm ? undefined : { whiteSpace: "nowrap" }}
      disabled={sending || cooldown > 0}
      onClick={onClick}
    >
      {sending ? t.common.loading : cooldown > 0 ? t.auth.resendIn.replace("{secs}", String(cooldown)) : label}
    </button>
  );
}

export function AuthShell({
  theme,
  onToggleTheme,
  title,
  subtitle,
  navigate,
  children,
}: {
  theme: ThemeMode;
  onToggleTheme: () => void;
  title: string;
  subtitle: string;
  navigate?: (to: string, opts?: { replace?: boolean }) => void;
  children: ReactNode;
}) {
  const { lang, setLang, t } = useI18n();
  const goHome = (e: React.MouseEvent<HTMLAnchorElement>) => {
    if (!navigate) return;
    e.preventDefault();
    navigate("/");
  };
  return (
    <div className="auth-page">
      <div className="auth-topbar">
        <a
          href="/"
          className="mobile-brand"
          style={{ color: "inherit", textDecoration: "none" }}
          onClick={goHome}
        >
          <img src="/icon.png" alt="" className="brand-logo" draggable={false} />
          <span>{t.common.appName}</span>
        </a>
        <div style={{ display: "flex", gap: "8px" }}>
          <a href="/" className="btn btn-ghost btn-sm" onClick={goHome}>
            <span>{t.common.backToHome}</span>
          </a>
          <button type="button" className="btn btn-secondary btn-sm" onClick={onToggleTheme}>
            {theme === "dark" ? <IconSun /> : <IconMoon />}
            <span>{theme === "dark" ? t.common.lightTheme : t.common.darkTheme}</span>
          </button>
          <button type="button" className="btn btn-secondary btn-sm" onClick={() => setLang(lang === "zh" ? "en" : "zh")}>
            <IconGlobe />
            <span>{lang === "zh" ? t.common.switchToEn : t.common.switchToZh}</span>
          </button>
        </div>
      </div>
      <div className="auth-card">
        <div className="auth-head">
          <h1 className="auth-title">{title}</h1>
          <p className="auth-subtitle">{subtitle}</p>
        </div>
        {children}
      </div>
    </div>
  );
}

export function AuthBanner({ kind, title, desc, marginBottom }: { kind: "good" | "info"; title: string; desc: string; marginBottom?: string }) {
  return (
    <div className={`alert alert-${kind}`} style={marginBottom ? { marginBottom } : undefined}>
      <div style={{ fontWeight: 600, marginBottom: "4px" }}>{title}</div>
      <div>{desc}</div>
    </div>
  );
}

export function OAuthButtons({
  oauth,
  ticketId,
  redirect,
  inviteCode,
}: {
  oauth: HealthInfo["oauth"];
  ticketId: string | null;
  redirect?: string | null;
  inviteCode?: string;
}) {
  const { t } = useI18n();
  const items = [
    oauth.google && ["google", <IconGoogle key="g" />, t.auth.google],
    oauth.github && ["github", <IconGitHub key="h" />, t.auth.github],
    oauth.wechat && ["wechat", <IconWeChat key="w" />, t.auth.wechat],
  ].filter(Boolean) as [("google" | "github" | "wechat"), ReactNode, string][];
  if (!items.length) return null;
  return (
    <>
      <div className="divider">{t.auth.orContinueWith}</div>
      <div className="oauth-grid">
        {items.map(([p, icon, label]) => (
          <a key={p} className="btn btn-secondary btn-full" href={oauthStartUrl(p, { mode: "login", ticketId, inviteCode, redirect })}>
            {icon}
            <span>{label}</span>
          </a>
        ))}
      </div>
    </>
  );
}
