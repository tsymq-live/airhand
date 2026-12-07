import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from "react";
import { IconGitHub, IconGoogle, IconRefresh, IconUnlink, IconWeChat } from "../../components/Icons";
import { useToast } from "../../components/Toast";
import { PageHeader } from "../../components/Ui";
import { api, oauthStartUrl } from "../../lib/api";
import { formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { HealthInfo, OAuthIdentityView, OAuthProviderName, UserRecord, UserSessionView } from "../../lib/types";
import { SendCodeBtn, useEmailCode } from "../auth/AuthShell";

interface AccountSecurityPageProps {
  user: UserRecord;
  health: HealthInfo;
  initialErrorCode: string | null;
  onUserUpdated: (user: UserRecord) => void;
}

export function AccountSecurityPage({ user, health, initialErrorCode, onUserUpdated }: AccountSecurityPageProps) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";
  const [displayName, setDisplayName] = useState(user.displayName);
  const [email, setEmail] = useState(user.email);
  const [savingProfile, setSavingProfile] = useState(false);
  const [profileError, setProfileError] = useState<string | null>(null);
  const [emailCode, setEmailCode] = useState("");
  const [sendingCode, setSendingCode] = useState(false);
  const [verifyingEmail, setVerifyingEmail] = useState(false);
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [savingPassword, setSavingPassword] = useState(false);
  const [passwordError, setPasswordError] = useState<string | null>(null);
  const [identities, setIdentities] = useState<OAuthIdentityView[]>([]);
  const [sessions, setSessions] = useState<UserSessionView[]>([]);
  const [loadingSecurity, setLoadingSecurity] = useState(true);
  const [oauthError, setOauthError] = useState<string | null>(null);
  const { cooldown, setCooldown } = useEmailCode(setProfileError);

  useEffect(() => { setDisplayName(user.displayName); setEmail(user.email); }, [user]);
  useEffect(() => {
    if (!initialErrorCode) return setOauthError(null);
    const map = t.errors as Record<string, string>;
    setOauthError(initialErrorCode in map ? map[initialErrorCode] : t.errors.generic.replace("{msg}", initialErrorCode));
  }, [initialErrorCode, t]);

  const loadSecurity = useCallback(async () => {
    setLoadingSecurity(true);
    try {
      const [o, s] = await Promise.all([api.listOAuth(), api.listSessions()]);
      setIdentities(o.identities); setSessions(s.sessions);
    } catch (err) { toast(apiErrorMessage(err, t), "danger"); }
    finally { setLoadingSecurity(false); }
  }, [t, toast]);

  useEffect(() => { void loadSecurity(); }, [loadSecurity]);

  const handleSaveProfile = async (e: FormEvent) => {
    e.preventDefault();
    setProfileError(null); setSavingProfile(true);
    try {
      onUserUpdated((await api.updateProfile({ displayName: displayName.trim(), email: email.trim() })).user);
      toast(t.security.profileSavedToast, "good");
    } catch (err) { setProfileError(apiErrorMessage(err, t)); } finally { setSavingProfile(false); }
  };

  const handleSendVerifyCode = async () => {
    setProfileError(null);
    const trimmed = email.trim();
    if (!trimmed || !trimmed.includes("@")) return setProfileError(t.auth.enterEmailFirst);
    setSendingCode(true);
    try {
      const res = await api.accountSendEmailCode({ email: trimmed, lang });
      setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 60);
      toast(t.auth.codeSentToast, "good");
    } catch (err) { setProfileError(apiErrorMessage(err, t)); } finally { setSendingCode(false); }
  };

  const handleVerifyEmail = async () => {
    setProfileError(null); setVerifyingEmail(true);
    try {
      const res = await api.accountVerifyEmail({ email: email.trim() || undefined, code: emailCode.trim() });
      setEmailCode(""); onUserUpdated(res.user); toast(t.security.emailVerifiedToast, "good");
    } catch (err) { setProfileError(apiErrorMessage(err, t)); } finally { setVerifyingEmail(false); }
  };

  const handleChangePassword = async (e: FormEvent) => {
    e.preventDefault();
    setPasswordError(null);
    if (newPassword !== confirmPassword) return setPasswordError(t.auth.passwordMismatch);
    setSavingPassword(true);
    try {
      await api.changePassword({ ...(user.hasPassword ? { currentPassword } : {}), newPassword });
      setCurrentPassword(""); setNewPassword(""); setConfirmPassword("");
      onUserUpdated((await api.me()).user);
      toast(t.security.passwordUpdatedToast, "good");
    } catch (err) { setPasswordError(apiErrorMessage(err, t)); } finally { setSavingPassword(false); }
  };

  const emailMatchesVerified = user.emailVerified && email.trim().toLowerCase() === user.email.trim().toLowerCase();
  const providers: Array<{ key: OAuthProviderName; label: string; icon: ReactNode; enabled: boolean }> = [
    { key: "google", label: "Google", icon: <IconGoogle />, enabled: health.oauth.google },
    { key: "github", label: "GitHub", icon: <IconGitHub />, enabled: health.oauth.github },
    { key: "wechat", label: "WeChat", icon: <IconWeChat />, enabled: health.oauth.wechat },
  ];

  return (
    <div>
      <PageHeader title={t.security.title} desc={t.security.desc}>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void loadSecurity()}><IconRefresh /><span>{t.common.refresh}</span></button>
      </PageHeader>
      <div className="grid-2" style={{ marginBottom: "18px" }}>
        <div className="card">
          <div className="card-header">
            <h2 className="card-title">{t.security.profileTitle}</h2>
            <span className="badge badge-neutral mono">@{user.username}</span>
          </div>
          <form className="form-stack" onSubmit={(e) => void handleSaveProfile(e)}>
            {profileError ? <div className="alert alert-danger">{profileError}</div> : null}
            <div className="field">
              <label className="field-label" htmlFor="prof-display">{t.auth.displayName}</label>
              <input id="prof-display" className="input" value={displayName} onChange={(e) => setDisplayName(e.target.value)} maxLength={64} />
            </div>
            <div className="field">
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: "8px" }}>
                <label className="field-label" htmlFor="prof-email">{t.users.email}</label>
                {email.trim() ? <span className={`badge ${emailMatchesVerified ? "badge-good" : "badge-warn"}`}>{emailMatchesVerified ? t.security.emailVerifiedBadge : t.security.emailUnverifiedBadge}</span> : null}
              </div>
              <input id="prof-email" type="email" className="input" value={email} onChange={(e) => setEmail(e.target.value)} />
            </div>
            <div><button type="submit" className="btn btn-primary" disabled={savingProfile}>{savingProfile ? t.common.saving : t.common.save}</button></div>
          </form>
          {health.email?.configured && email.trim().includes("@") && !emailMatchesVerified ? (
            <div style={{ marginTop: "16px", paddingTop: "16px", borderTop: "1px solid var(--border)" }}>
              <div style={{ fontWeight: 600, fontSize: "13px", marginBottom: "4px" }}>{t.security.verifyEmailTitle}</div>
              <p className="small muted" style={{ margin: "0 0 10px" }}>{t.security.verifyEmailDesc}</p>
              <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", alignItems: "center" }}>
                <SendCodeBtn sm sending={sendingCode} cooldown={cooldown} label={t.auth.sendCode} onClick={() => void handleSendVerifyCode()} />
                <input className="input mono" style={{ width: "140px" }} inputMode="numeric" maxLength={6} placeholder={t.auth.emailCodePlaceholder} value={emailCode} onChange={(e) => setEmailCode(e.target.value)} />
                <button type="button" className="btn btn-primary btn-sm" disabled={verifyingEmail || emailCode.trim().length < 6} onClick={() => void handleVerifyEmail()}>
                  {verifyingEmail ? t.common.loading : t.security.verifyEmailSubmit}
                </button>
              </div>
            </div>
          ) : null}
        </div>
        <div className="card">
          <div className="card-header"><h2 className="card-title">{t.security.passwordTitle}</h2></div>
          <form className="form-stack" onSubmit={(e) => void handleChangePassword(e)}>
            {!user.hasPassword ? <div className="alert alert-info">{t.security.setPasswordHint}</div> : null}
            {passwordError ? <div className="alert alert-danger">{passwordError}</div> : null}
            {user.hasPassword ? (
              <div className="field">
                <label className="field-label" htmlFor="pw-current">{t.security.currentPassword}</label>
                <input id="pw-current" type="password" className="input" value={currentPassword} onChange={(e) => setCurrentPassword(e.target.value)} autoComplete="current-password" required />
              </div>
            ) : null}
            <div className="field">
              <label className="field-label" htmlFor="pw-new">{t.security.newPassword}</label>
              <input id="pw-new" type="password" className="input" value={newPassword} onChange={(e) => setNewPassword(e.target.value)} autoComplete="new-password" required minLength={8} maxLength={128} />
              <span className="field-hint">{t.auth.passwordHint}</span>
            </div>
            <div className="field">
              <label className="field-label" htmlFor="pw-confirm">{t.auth.confirmPassword}</label>
              <input id="pw-confirm" type="password" className="input" value={confirmPassword} onChange={(e) => setConfirmPassword(e.target.value)} autoComplete="new-password" required minLength={8} maxLength={128} />
            </div>
            <div><button type="submit" className="btn btn-primary" disabled={savingPassword}>{savingPassword ? t.common.saving : t.common.save}</button></div>
          </form>
        </div>
      </div>
      <div className="card" style={{ marginBottom: "18px" }}>
        <div className="card-header"><div><h2 className="card-title">{t.security.oauthTitle}</h2><p className="small muted" style={{ margin: "4px 0 0" }}>{t.security.oauthDesc}</p></div></div>
        {oauthError ? <div className="alert alert-danger" style={{ marginBottom: "14px" }}>{oauthError}</div> : null}
        <div className="grid-3">
          {providers.map((p) => {
            const linked = identities.find((id) => id.provider === p.key);
            return (
              <div key={p.key} className="device-card">
                <div className="device-head">
                  <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>{p.icon}<strong>{p.label}</strong></div>
                  <span className={`badge ${linked ? "badge-good" : "badge-neutral"}`}>{linked ? t.common.enabled : t.security.notLinked}</span>
                </div>
                <div className="small muted ellipsis">{linked ? t.security.linkedAs.replace("{name}", linked.providerUsername || linked.providerEmail || linked.providerUid) : t.security.notLinked}</div>
                <div>
                  {linked ? (
                    <button type="button" className="btn btn-danger btn-sm" onClick={() => void api.unlinkOAuth(p.key).then(() => { toast(t.security.oauthUnlinkedToast, "good"); return loadSecurity(); }).catch((err) => setOauthError(apiErrorMessage(err, t)))}>
                      <IconUnlink /><span>{t.security.unlinkBtn}</span>
                    </button>
                  ) : p.enabled ? (
                    <a className="btn btn-secondary btn-sm" href={oauthStartUrl(p.key, { mode: "link", redirect: "/manage/account/security" })}>{p.icon}<span>{t.security.linkBtn}</span></a>
                  ) : <span className="badge badge-neutral">{t.common.disabled}</span>}
                </div>
              </div>
            );
          })}
        </div>
      </div>
      <div className="card">
        <div className="card-header"><div><h2 className="card-title">{t.security.sessionsTitle}</h2><p className="small muted" style={{ margin: "4px 0 0" }}>{t.security.sessionsDesc}</p></div></div>
        {loadingSecurity && sessions.length === 0 ? <div className="empty-state">{t.common.loading}</div>
        : sessions.length === 0 ? <div className="empty-state">{t.common.empty}</div>
        : (
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>{t.logs.colActor}</th><th>{t.logs.colIp}</th><th>{t.logs.colTime}</th><th>{t.invites.colExpiry}</th><th>{t.common.actions}</th></tr></thead>
              <tbody>
                {sessions.map((s) => (
                  <tr key={s.id}>
                    <td>
                      <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                        <span style={{ fontWeight: 600 }}>{s.clientName || s.clientType}</span>
                        <span className="badge badge-neutral mono">{s.clientType}</span>
                        {s.isCurrent ? <span className="badge badge-teal">{t.security.currentSessionBadge}</span> : null}
                      </div>
                    </td>
                    <td className="mono small muted">{s.ip || "—"}</td>
                    <td className="small muted num">{formatTimestamp(s.lastUsedAt, locale)}</td>
                    <td className="small muted num">{formatTimestamp(s.expiresAt, locale)}</td>
                    <td><button type="button" className="btn btn-danger btn-sm" disabled={s.isCurrent} onClick={() => void api.revokeSession(s.id).then(() => { toast(t.security.sessionRevokedToast, "good"); return loadSecurity(); }).catch((err) => toast(apiErrorMessage(err, t), "danger"))}>{t.security.revokeBtn}</button></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}
