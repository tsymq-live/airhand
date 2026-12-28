import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { IconDatabase, IconMail, IconRefresh, IconSend, IconTrash } from "../../components/Icons";
import { ConfirmModal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { CopyBox, KvGrid, PageHeader, SwitchRow } from "../../components/Ui";
import { ApiRequestError, api, isAbortError } from "../../lib/api";
import { buildOAuthCallbackUrl, bytesToMiBString, formatBytes, parseMiBInput } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type {
  AlipaySettingsUpdate, MaskedAlipaySettings, MaskedOAuthProviderConfig, MaskedSettings, MaskedSmtpConfig, OAuthProviderName,
  OAuthProviderUpdate, RegistrationMode, SmtpConfigUpdate, SmtpSecurity, StorageStats,
} from "../../lib/types";

type LimitMode = "unlimited" | "disabled" | "custom";
interface OAuthFormState {
  enabled: boolean; clientId: string; secretInput: string;
  clearSecret: boolean; hasClientSecret: boolean; clientSecretHint: string;
}
interface SmtpFormState {
  enabled: boolean; host: string; port: string; security: SmtpSecurity;
  username: string; passwordInput: string; clearPassword: boolean;
  hasPassword: boolean; passwordHint: string; fromEmail: string; fromName: string;
}
interface AlipayFormState {
  enabled: boolean; appId: string; appPrivateKeyInput: string; clearAppPrivateKey: boolean;
  hasAppPrivateKey: boolean; alipayPublicKeyInput: string; clearAlipayPublicKey: boolean;
  hasAlipayPublicKey: boolean; sellerId: string; sellerEmail: string; notifyUrl: string;
}

const emptyOAuth = (): OAuthFormState => ({
  enabled: false, clientId: "", secretInput: "", clearSecret: false, hasClientSecret: false, clientSecretHint: "",
});
const toOAuthForm = (c: MaskedOAuthProviderConfig): OAuthFormState => ({
  enabled: c.enabled, clientId: c.clientId, secretInput: "", clearSecret: false,
  hasClientSecret: c.hasClientSecret, clientSecretHint: c.clientSecretHint,
});
const toSmtpForm = (c?: MaskedSmtpConfig): SmtpFormState => ({
  enabled: c?.enabled ?? false, host: c?.host ?? "", port: String(c?.port || 465),
  security: c?.security ?? "tls", username: c?.username ?? "", passwordInput: "",
  clearPassword: false, hasPassword: c?.hasPassword ?? false, passwordHint: c?.passwordHint ?? "",
  fromEmail: c?.fromEmail ?? "", fromName: c?.fromName ?? "Airhand Plus",
});
const toAlipayForm = (c?: MaskedAlipaySettings): AlipayFormState => ({
  enabled: c?.enabled ?? false, appId: c?.appId ?? "", appPrivateKeyInput: "", clearAppPrivateKey: false,
  hasAppPrivateKey: c?.hasAppPrivateKey ?? false, alipayPublicKeyInput: "", clearAlipayPublicKey: false,
  hasAlipayPublicKey: c?.hasAlipayPublicKey ?? false, sellerId: c?.sellerId ?? "",
  sellerEmail: c?.sellerEmail ?? "", notifyUrl: c?.notifyUrl ?? "",
});
const limitModeFromBytes = (bytes: number | null): { mode: LimitMode; customMiB: string } =>
  bytes === null ? { mode: "unlimited", customMiB: "100" }
    : bytes === 0 ? { mode: "disabled", customMiB: "0" }
    : { mode: "custom", customMiB: bytesToMiBString(bytes) };

function parseRetentionDays(raw: string): number | null {
  const s = raw.trim();
  if (!/^\d+$/.test(s)) return null;
  const n = Number.parseInt(s, 10);
  return Number.isSafeInteger(n) && n >= 0 && n <= 3650 ? n : null;
}

function resolveLimitBytes(mode: LimitMode, customMiB: string): number | null | "invalid" {
  if (mode === "unlimited") return null;
  if (mode === "disabled") return 0;
  const bytes = parseMiBInput(customMiB);
  return bytes === null || bytes <= 0 ? "invalid" : bytes;
}

export function SettingsPage({ onHealthRefresh, navigate }: { onHealthRefresh: () => Promise<void>; navigate?: (to: string) => void }) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const tRef = useRef(t);
  tRef.current = t;

  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [registrationMode, setRegistrationMode] = useState<RegistrationMode>("admin_only");
  const [publicApiUrl, setPublicApiUrl] = useState("");
  const [guestRelayKbps, setGuestRelayKbps] = useState("1000");
  const [authLimitMode, setAuthLimitMode] = useState<LimitMode>("unlimited");
  const [authCustomMiB, setAuthCustomMiB] = useState("100");
  const [guestLimitMode, setGuestLimitMode] = useState<LimitMode>("custom");
  const [guestCustomMiB, setGuestCustomMiB] = useState("50");
  const [auditRetentionDays, setAuditRetentionDays] = useState("90");
  const [connectionRetentionDays, setConnectionRetentionDays] = useState("90");
  const [emailRetentionDays, setEmailRetentionDays] = useState("90");
  const [emailVerifyRegister, setEmailVerifyRegister] = useState(false);
  const [emailVerifyLogin, setEmailVerifyLogin] = useState(false);
  const [smtp, setSmtp] = useState<SmtpFormState>(() => toSmtpForm());
  const [alipay, setAlipay] = useState<AlipayFormState>(() => toAlipayForm());
  const [testEmail, setTestEmail] = useState("");
  const [testingSmtp, setTestingSmtp] = useState(false);
  const [testResult, setTestResult] = useState<{ ok: boolean; msg: string } | null>(null);
  const [storageStats, setStorageStats] = useState<StorageStats | null>(null);
  const [storageLoading, setStorageLoading] = useState(false);
  const [purgeTarget, setPurgeTarget] = useState<"all" | "audit" | "connections" | "email">("all");
  const [purgeDays, setPurgeDays] = useState("");
  const [purgeConfirmOpen, setPurgeConfirmOpen] = useState(false);
  const [purging, setPurging] = useState(false);
  const [google, setGoogle] = useState<OAuthFormState>(emptyOAuth);
  const [github, setGithub] = useState<OAuthFormState>(emptyOAuth);
  const [wechat, setWechat] = useState<OAuthFormState>(emptyOAuth);
  const abortRef = useRef<AbortController | null>(null);
  const reqSeqRef = useRef(0);
  const storageAbortRef = useRef<AbortController | null>(null);
  const storageSeqRef = useRef(0);

  const applySettings = useCallback((s: MaskedSettings) => {
    setRegistrationMode(s.registrationMode);
    setPublicApiUrl(s.publicApiUrl ?? "");
    setGuestRelayKbps(String(s.guestRelayKbps));
    const auth = limitModeFromBytes(s.fileLimitBytes);
    setAuthLimitMode(auth.mode);
    setAuthCustomMiB(auth.customMiB);
    const guest = limitModeFromBytes(s.guestFileLimitBytes);
    setGuestLimitMode(guest.mode);
    setGuestCustomMiB(guest.customMiB);
    setAuditRetentionDays(String(s.auditLogRetentionDays ?? 90));
    setConnectionRetentionDays(String(s.connectionLogRetentionDays ?? 90));
    setEmailRetentionDays(String(s.emailLogRetentionDays ?? 90));
    setEmailVerifyRegister(Boolean(s.emailVerifyRegister));
    setEmailVerifyLogin(Boolean(s.emailVerifyLogin));
    setSmtp(toSmtpForm(s.smtp));
    setAlipay(toAlipayForm(s.alipay));
    setGoogle(toOAuthForm(s.oauthGoogle));
    setGithub(toOAuthForm(s.oauthGithub));
    setWechat(toOAuthForm(s.oauthWechat));
  }, []);

  const loadStorageStats = useCallback(async () => {
    storageAbortRef.current?.abort();
    const ac = new AbortController();
    storageAbortRef.current = ac;
    const seq = ++storageSeqRef.current;
    setStorageLoading(true);
    try {
      const next = await api.adminStorageStats(ac.signal);
      if (storageSeqRef.current !== seq) return;
      setStorageStats(next);
    } catch {   }
    finally {
      if (storageSeqRef.current === seq) setStorageLoading(false);
    }
  }, []);

  const load = useCallback(async () => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    const seq = ++reqSeqRef.current;
    setLoading(true);
    try {
      const res = await api.adminGetSettings(ac.signal);
      if (reqSeqRef.current !== seq) return;
      applySettings(res.settings);
      setError(null);
      void loadStorageStats();
    } catch (err) {
      if (isAbortError(err) || reqSeqRef.current !== seq) return;
      setError(apiErrorMessage(err, tRef.current));
    } finally {
      if (reqSeqRef.current === seq) setLoading(false);
    }
  }, [applySettings, loadStorageStats]);

  useEffect(() => {
    void load();
    return () => {
      reqSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
      storageSeqRef.current += 1;
      storageAbortRef.current?.abort();
      storageAbortRef.current = null;
    };
  }, [load]);

  const buildOAuthUpdate = (s: OAuthFormState): OAuthProviderUpdate => {
    const secret = s.secretInput.trim();
    return s.clearSecret ? { enabled: s.enabled, clientId: s.clientId.trim(), clientSecret: "" }
      : secret ? { enabled: s.enabled, clientId: s.clientId.trim(), clientSecret: secret }
      : { enabled: s.enabled, clientId: s.clientId.trim() };
  };

  const buildSmtpUpdate = (): SmtpConfigUpdate | null => {
    const raw = smtp.port.trim();
    const port = raw === "" ? 465 : Number.parseInt(raw, 10);
    if (!Number.isSafeInteger(port) || port < 1 || port > 65535) return null;
    const upd: SmtpConfigUpdate = {
      enabled: smtp.enabled, host: smtp.host.trim(), port, security: smtp.security,
      username: smtp.username.trim(), fromEmail: smtp.fromEmail.trim(), fromName: smtp.fromName.trim(),
    };
    if (smtp.clearPassword) upd.password = "";
    else if (smtp.passwordInput !== "") upd.password = smtp.passwordInput;
    return upd;
  };

  const buildAlipayUpdate = (): AlipaySettingsUpdate => {
    const update: AlipaySettingsUpdate = {
      enabled: alipay.enabled, appId: alipay.appId.trim(),
      sellerId: alipay.sellerId.trim(), sellerEmail: alipay.sellerEmail.trim(),
      notifyUrl: alipay.notifyUrl.trim() || (publicApiUrl.trim() ? `${publicApiUrl.trim().replace(/\/$/, "")}/api/account/payments/notify` : ""),
    };
    if (alipay.clearAppPrivateKey) update.appPrivateKey = "";
    else if (alipay.appPrivateKeyInput.trim()) update.appPrivateKey = alipay.appPrivateKeyInput.trim();
    if (alipay.clearAlipayPublicKey) update.alipayPublicKey = "";
    else if (alipay.alipayPublicKeyInput.trim()) update.alipayPublicKey = alipay.alipayPublicKeyInput.trim();
    return update;
  };

  const handleSave = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    const parsedKbps = Number.parseInt(guestRelayKbps, 10);
    if (!Number.isFinite(parsedKbps) || parsedKbps < 0) return setError(t.errors.invalid_settings);
    const fileLimitBytes = resolveLimitBytes(authLimitMode, authCustomMiB);
    const guestFileLimitBytes = resolveLimitBytes(guestLimitMode, guestCustomMiB);
    if (fileLimitBytes === "invalid" || guestFileLimitBytes === "invalid") return setError(t.settings.invalidLimit);
    const audit = parseRetentionDays(auditRetentionDays);
    const conn = parseRetentionDays(connectionRetentionDays);
    const email = parseRetentionDays(emailRetentionDays);
    if (audit === null || conn === null || email === null) return setError(t.settings.invalidRetention);
    const smtpUpdate = buildSmtpUpdate();
    if (!smtpUpdate) return setError(t.settings.smtpInvalidPort);

    setSaving(true);
    try {
      const res = await api.adminUpdateSettings({
        registrationMode, publicApiUrl: publicApiUrl.trim() || null, guestRelayKbps: parsedKbps,
        fileLimitBytes, guestFileLimitBytes,
        auditLogRetentionDays: audit, connectionLogRetentionDays: conn, emailLogRetentionDays: email,
        emailVerifyRegister: smtpUpdate.enabled ? emailVerifyRegister : false,
        emailVerifyLogin: smtpUpdate.enabled ? emailVerifyLogin : false,
        smtp: smtpUpdate, alipay: buildAlipayUpdate(), oauthGoogle: buildOAuthUpdate(google),
        oauthGithub: buildOAuthUpdate(github), oauthWechat: buildOAuthUpdate(wechat),
      });
      applySettings(res.settings);
      await onHealthRefresh();
      toast(t.settings.savedToast, "good");
    } catch (err) { setError(apiErrorMessage(err, t)); }
    finally { setSaving(false); }
  };

  const handleTestSmtp = async () => {
    setTestResult(null);
    const trimmed = testEmail.trim();
    if (!trimmed || !trimmed.includes("@")) return setTestResult({ ok: false, msg: t.auth.enterEmailFirst });
    const smtpUpdate = buildSmtpUpdate();
    if (!smtpUpdate) return setTestResult({ ok: false, msg: t.settings.smtpInvalidPort });
    setTestingSmtp(true);
    try {
      await api.adminTestSmtp({ toEmail: trimmed, smtp: { ...smtpUpdate, enabled: true }, lang });
      setTestResult({ ok: true, msg: t.settings.smtpTestOk });
      toast(t.settings.smtpTestOk, "good");
    } catch (err) {
      const msg = err instanceof ApiRequestError && err.code !== "smtp_test_failed"
        ? apiErrorMessage(err, t)
        : t.settings.smtpTestFail.replace("{msg}", err instanceof Error ? err.message : apiErrorMessage(err, t));
      setTestResult({ ok: false, msg });
      toast(msg, "danger");
    } finally { setTestingSmtp(false); }
  };

  const handlePurgeConfirm = async () => {
    const trimmed = purgeDays.trim();
    let olderThanDays: number | undefined;
    if (trimmed !== "") {
      const parsed = parseRetentionDays(trimmed);
      if (parsed === null) { setPurgeConfirmOpen(false); toast(t.settings.invalidRetention, "danger"); return; }
      olderThanDays = parsed;
    }
    setPurging(true);
    try {
      const res = await api.adminPurgeLogs({ target: purgeTarget, olderThanDays });
      setPurgeConfirmOpen(false);
      toast(
        t.settings.purgeToast
          .replace("{audit}", String(res.deletedAudit))
          .replace("{conn}", String(res.deletedConnections))
          .replace("{email}", String(res.deletedEmail ?? 0)),
        "good",
      );
      await loadStorageStats();
    } catch (err) { toast(apiErrorMessage(err, t), "danger"); }
    finally { setPurging(false); }
  };

  const oauthCards: Array<{
    provider: OAuthProviderName; title: string; idLabel: string;
    state: OAuthFormState; setState: React.Dispatch<React.SetStateAction<OAuthFormState>>;
  }> = [
    { provider: "google", title: t.settings.oauthGoogle, idLabel: t.settings.oauthClientId, state: google, setState: setGoogle },
    { provider: "github", title: t.settings.oauthGithub, idLabel: t.settings.oauthClientId, state: github, setState: setGithub },
    { provider: "wechat", title: t.settings.oauthWechat, idLabel: t.settings.oauthAppId, state: wechat, setState: setWechat },
  ];

  const smtpPresets: Array<{ label: string; host: string; port: string; security: SmtpSecurity }> = [
    { label: t.settings.smtpPresetQq, host: "smtp.qq.com", port: "465", security: "tls" },
    { label: t.settings.smtpPreset163, host: "smtp.163.com", port: "465", security: "tls" },
    { label: t.settings.smtpPresetGmail, host: "smtp.gmail.com", port: "587", security: "starttls" },
    { label: t.settings.smtpPresetAliyun, host: "smtpdm.aliyun.com", port: "465", security: "tls" },
  ];

  const limitFields = [
    { id: "set-auth-limit", label: t.settings.authFileLimitLabel, mode: authLimitMode, setMode: setAuthLimitMode, custom: authCustomMiB, setCustom: setAuthCustomMiB },
    { id: "set-guest-limit", label: t.settings.guestFileLimitLabel, mode: guestLimitMode, setMode: setGuestLimitMode, custom: guestCustomMiB, setCustom: setGuestCustomMiB },
  ];

  const retentionFields = [
    { id: "set-audit-retention", label: t.settings.auditRetentionDays, value: auditRetentionDays, setValue: setAuditRetentionDays },
    { id: "set-conn-retention", label: t.settings.connectionRetentionDays, value: connectionRetentionDays, setValue: setConnectionRetentionDays },
    { id: "set-email-retention", label: t.settings.emailRetentionDays, value: emailRetentionDays, setValue: setEmailRetentionDays },
  ];

  return (
    <div>
      <PageHeader title={t.settings.title} desc={t.settings.desc}>
        <button type="button" className="btn btn-secondary btn-sm" disabled={loading || saving} onClick={() => void load()}>
          <IconRefresh /><span>{t.common.refresh}</span>
        </button>
        <button type="submit" form="admin-settings-form" className="btn btn-primary btn-sm" disabled={loading || saving}>
          {saving ? t.common.saving : t.common.save}
        </button>
      </PageHeader>

      {error ? <div className="alert alert-danger" style={{ marginBottom: "16px" }}>{error}</div> : null}

      {loading ? (
        <div className="card"><div className="empty-state">{t.common.loading}</div></div>
      ) : (
        <div className="form-stack" style={{ gap: "18px" }}>
          <form id="admin-settings-form" className="form-stack" style={{ gap: "18px" }} onSubmit={(e) => void handleSave(e)}>
            <div className="grid-2">
              <div className="card">
                <div className="card-header"><h2 className="card-title">{t.settings.generalTitle}</h2></div>
                <div className="form-stack">
                  <div className="field">
                    <label className="field-label" htmlFor="set-reg-mode">{t.settings.registrationMode}</label>
                    <select id="set-reg-mode" className="select" value={registrationMode} onChange={(e) => setRegistrationMode(e.target.value as RegistrationMode)}>
                      <option value="admin_only">{t.settings.modeAdminOnly}</option>
                      <option value="invite">{t.settings.modeInvite}</option>
                      <option value="open">{t.settings.modeOpen}</option>
                    </select>
                  </div>
                  <div className="field">
                    <label className="field-label" htmlFor="set-public-url">{t.settings.publicApiUrl}</label>
                    <input id="set-public-url" className="input mono" value={publicApiUrl} onChange={(e) => setPublicApiUrl(e.target.value)} placeholder="https://relay.example.com:8091" />
                    <span className="field-hint">{t.settings.publicApiUrlHint}</span>
                  </div>
                </div>
              </div>

              <div className="card">
                <div className="card-header"><h2 className="card-title">{t.settings.relayPolicyTitle}</h2></div>
                <div className="form-stack">
                  <div className="field">
                    <label className="field-label" htmlFor="set-guest-kbps">{t.settings.guestRelayKbps}</label>
                    <div className="preset-group" style={{ marginBottom: "6px" }}>
                      {[["0", t.settings.presetDisable], ["500", t.settings.preset500], ["1000", t.settings.preset1000], ["2000", t.settings.preset2000]].map(([val, label]) => (
                        <button key={val} type="button" className={`chip${guestRelayKbps === val ? " active" : ""}`} onClick={() => setGuestRelayKbps(val)}>{label}</button>
                      ))}
                    </div>
                    <input id="set-guest-kbps" type="number" min={0} className="input num" value={guestRelayKbps} onChange={(e) => setGuestRelayKbps(e.target.value)} required />
                    <span className="field-hint">{t.settings.guestRelayHint}</span>
                  </div>

                  <div className="form-row">
                    {limitFields.map((lf) => (
                      <div key={lf.id} className="field">
                        <label className="field-label" htmlFor={lf.id}>{lf.label}</label>
                        <select id={lf.id} className="select" value={lf.mode} onChange={(e) => lf.setMode(e.target.value as LimitMode)}>
                          <option value="unlimited">{t.settings.limitModeUnlimited}</option>
                          <option value="disabled">{t.settings.limitModeDisabled}</option>
                          <option value="custom">{t.settings.limitModeCustom}</option>
                        </select>
                        {lf.mode === "custom" ? (
                          <input className="input num" value={lf.custom} onChange={(e) => lf.setCustom(e.target.value)} aria-label={t.settings.limitModeCustom} />
                        ) : null}
                      </div>
                    ))}
                  </div>
                </div>
              </div>
            </div>

            <div className="card">
              <div className="card-header">
                <div>
                  <h2 className="card-title">{t.settings.alipayTitle}</h2>
                  <p className="small muted" style={{ margin: "4px 0 0" }}>{t.settings.alipayDesc}</p>
                </div>
                <SwitchRow checked={alipay.enabled} muted label={alipay.enabled ? t.common.enabled : t.common.disabled} onChange={(enabled) => setAlipay((p) => ({ ...p, enabled }))} />
              </div>
              <div className="grid-2">
                <div className="field">
                  <label className="field-label" htmlFor="set-alipay-app-id">{t.settings.alipayAppId}</label>
                  <input id="set-alipay-app-id" className="input mono" value={alipay.appId} onChange={(e) => setAlipay((p) => ({ ...p, appId: e.target.value }))} autoComplete="off" />
                </div>
                <div className="field">
                  <label className="field-label" htmlFor="set-alipay-seller-id">{t.settings.alipaySellerId}</label>
                  <input id="set-alipay-seller-id" className="input mono" value={alipay.sellerId} onChange={(e) => setAlipay((p) => ({ ...p, sellerId: e.target.value }))} autoComplete="off" />
                </div>
                <div className="field">
                  <label className="field-label" htmlFor="set-alipay-seller-email">{t.settings.alipaySellerEmail}</label>
                  <input id="set-alipay-seller-email" type="email" className="input mono" value={alipay.sellerEmail} onChange={(e) => setAlipay((p) => ({ ...p, sellerEmail: e.target.value }))} autoComplete="off" />
                </div>
                <div className="field">
                  <label className="field-label" htmlFor="set-alipay-notify-url">{t.settings.alipayNotifyUrl}</label>
                  <input id="set-alipay-notify-url" type="url" className="input mono" value={alipay.notifyUrl} onChange={(e) => setAlipay((p) => ({ ...p, notifyUrl: e.target.value }))} placeholder={`${publicApiUrl.replace(/\/$/, "")}/api/account/payments/notify`} autoComplete="url" />
                </div>
                <div className="field">
                  <label className="field-label" htmlFor="set-alipay-private-key">{t.settings.alipayPrivateKey}</label>
                  <input id="set-alipay-private-key" type="password" className="input mono" value={alipay.appPrivateKeyInput} disabled={alipay.clearAppPrivateKey} onChange={(e) => setAlipay((p) => ({ ...p, appPrivateKeyInput: e.target.value, clearAppPrivateKey: false }))} placeholder={alipay.hasAppPrivateKey ? t.settings.alipayKeySaved : t.settings.alipayKeyPlaceholder} autoComplete="new-password" />
                  {alipay.hasAppPrivateKey ? <SwitchRow checked={alipay.clearAppPrivateKey} muted style={{ marginTop: "4px" }} label={t.settings.alipayClearPrivateKey} onChange={(clearAppPrivateKey) => setAlipay((p) => ({ ...p, clearAppPrivateKey, appPrivateKeyInput: clearAppPrivateKey ? "" : p.appPrivateKeyInput }))} /> : null}
                </div>
                <div className="field">
                  <label className="field-label" htmlFor="set-alipay-public-key">{t.settings.alipayPublicKey}</label>
                  <input id="set-alipay-public-key" type="password" className="input mono" value={alipay.alipayPublicKeyInput} disabled={alipay.clearAlipayPublicKey} onChange={(e) => setAlipay((p) => ({ ...p, alipayPublicKeyInput: e.target.value, clearAlipayPublicKey: false }))} placeholder={alipay.hasAlipayPublicKey ? t.settings.alipayKeySaved : t.settings.alipayKeyPlaceholder} autoComplete="new-password" />
                  {alipay.hasAlipayPublicKey ? <SwitchRow checked={alipay.clearAlipayPublicKey} muted style={{ marginTop: "4px" }} label={t.settings.alipayClearPublicKey} onChange={(clearAlipayPublicKey) => setAlipay((p) => ({ ...p, clearAlipayPublicKey, alipayPublicKeyInput: clearAlipayPublicKey ? "" : p.alipayPublicKeyInput }))} /> : null}
                </div>
              </div>
            </div>

            <div className="card">
              <div className="card-header">
                <div>
                  <h2 className="card-title">{t.settings.retentionTitle}</h2>
                  <p className="small muted" style={{ margin: "4px 0 0" }}>{t.settings.retentionDesc}</p>
                </div>
              </div>
              <div className="grid-3">
                {retentionFields.map((f) => (
                  <div key={f.id} className="field">
                    <label className="field-label" htmlFor={f.id}>{f.label}</label>
                    <input id={f.id} type="number" min={0} max={3650} className="input num" value={f.value} onChange={(e) => f.setValue(e.target.value)} required />
                    <span className="field-hint">{t.settings.retentionHint}</span>
                  </div>
                ))}
              </div>
            </div>

            <div className="card">
              <div className="card-header">
                <div>
                  <div style={{ display: "flex", alignItems: "center", gap: "8px" }}><IconMail /><h2 className="card-title">{t.settings.emailSectionTitle}</h2></div>
                  <p className="small muted" style={{ margin: "4px 0 0" }}>{t.settings.emailSectionDesc}</p>
                </div>
                {navigate ? <button type="button" className="btn btn-secondary btn-sm" onClick={() => navigate("/manage/admin/logs?tab=email")}>{t.settings.viewEmailLogs}</button> : null}
              </div>

              <div className="form-stack">
                {!smtp.enabled ? <div className="alert alert-info">{t.settings.smtpRequiresNotice}</div> : null}
                <div className="grid-2">
                  <div className="field">
                    <SwitchRow checked={smtp.enabled && emailVerifyRegister} disabled={!smtp.enabled} bold label={t.settings.emailVerifyRegister} onChange={setEmailVerifyRegister} />
                    <span className="field-hint">{t.settings.emailVerifyRegisterHint}</span>
                  </div>
                  <div className="field">
                    <SwitchRow checked={smtp.enabled && emailVerifyLogin} disabled={!smtp.enabled} bold label={t.settings.emailVerifyLogin} onChange={setEmailVerifyLogin} />
                    <span className="field-hint">{t.settings.emailVerifyLoginHint}</span>
                  </div>
                </div>

                <div style={{ borderTop: "1px solid var(--border)", paddingTop: "14px", display: "flex", flexDirection: "column", gap: "12px" }}>
                  <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", flexWrap: "wrap", gap: "10px" }}>
                    <SwitchRow
                      checked={smtp.enabled}
                      bold
                      label={t.settings.smtpEnabled}
                      onChange={(next) => {
                        setSmtp((p) => ({ ...p, enabled: next }));
                        if (!next) { setEmailVerifyRegister(false); setEmailVerifyLogin(false); }
                      }}
                    />
                    <div className="preset-group" style={{ display: "flex", alignItems: "center", gap: "6px", flexWrap: "wrap" }}>
                      <span className="small muted">{t.settings.smtpPresets}</span>
                      {smtpPresets.map((p) => (
                        <button
                          key={p.host} type="button" className={`chip${smtp.host === p.host ? " active" : ""}`}
                          onClick={() => setSmtp((prev) => ({ ...prev, enabled: true, host: p.host, port: p.port, security: p.security }))}
                        >{p.label}</button>
                      ))}
                    </div>
                  </div>

                  <div className="grid-3">
                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-host">{t.settings.smtpHost}</label>
                      <input id="set-smtp-host" className="input mono" value={smtp.host} placeholder="smtp.example.com" onChange={(e) => setSmtp((p) => ({ ...p, host: e.target.value }))} />
                    </div>
                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-port">{t.settings.smtpPort}</label>
                      <input id="set-smtp-port" type="number" min={1} max={65535} className="input num" value={smtp.port} onChange={(e) => setSmtp((p) => ({ ...p, port: e.target.value }))} />
                    </div>
                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-sec">{t.settings.smtpSecurity}</label>
                      <select
                        id="set-smtp-sec" className="select" value={smtp.security}
                        onChange={(e) => {
                          const sec = e.target.value as SmtpSecurity;
                          setSmtp((p) => ({
                            ...p, security: sec,
                            port: ["465", "587", "25"].includes(p.port) ? (sec === "tls" ? "465" : sec === "starttls" ? "587" : "25") : p.port,
                          }));
                        }}
                      >
                        <option value="tls">{t.settings.smtpSecTls}</option>
                        <option value="starttls">{t.settings.smtpSecStarttls}</option>
                        <option value="none">{t.settings.smtpSecNone}</option>
                      </select>
                    </div>
                  </div>

                  <div className="grid-2">
                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-user">{t.settings.smtpUsername}</label>
                      <input id="set-smtp-user" className="input mono" value={smtp.username} placeholder="noreply@example.com" onChange={(e) => setSmtp((p) => ({ ...p, username: e.target.value }))} />
                    </div>
                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-pass">{t.settings.smtpPassword}</label>
                      <input
                        id="set-smtp-pass" type="password" className="input mono" value={smtp.passwordInput} disabled={smtp.clearPassword}
                        placeholder={smtp.hasPassword ? t.settings.smtpPasswordSaved.replace("{hint}", smtp.passwordHint || "********") : t.settings.smtpPasswordPlaceholder}
                        onChange={(e) => setSmtp((p) => ({ ...p, passwordInput: e.target.value, clearPassword: false }))}
                      />
                      {smtp.hasPassword ? (
                        <SwitchRow
                          checked={smtp.clearPassword} muted style={{ marginTop: "4px" }} label={t.settings.smtpClearPassword}
                          onChange={(next) => setSmtp((p) => ({ ...p, clearPassword: next, passwordInput: next ? "" : p.passwordInput }))}
                        />
                      ) : null}
                    </div>
                  </div>

                  <div className="grid-2">
                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-from">{t.settings.smtpFromEmail}</label>
                      <input id="set-smtp-from" type="email" className="input mono" value={smtp.fromEmail} placeholder="noreply@example.com" onChange={(e) => setSmtp((p) => ({ ...p, fromEmail: e.target.value }))} />
                    </div>
                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-name">{t.settings.smtpFromName}</label>
                      <input id="set-smtp-name" className="input" value={smtp.fromName} placeholder="Airhand Plus" maxLength={64} onChange={(e) => setSmtp((p) => ({ ...p, fromName: e.target.value }))} />
                    </div>
                  </div>

                  <div style={{ borderTop: "1px solid var(--border)", paddingTop: "12px" }}>
                    <label className="field-label" htmlFor="set-smtp-test-to">{t.settings.smtpTestTitle}</label>
                    <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", alignItems: "center", marginTop: "6px" }}>
                      <input id="set-smtp-test-to" type="email" className="input" style={{ flex: 1, minWidth: "220px" }} value={testEmail} onChange={(e) => setTestEmail(e.target.value)} placeholder={t.settings.smtpTestPlaceholder} />
                      <button type="button" className="btn btn-secondary" disabled={testingSmtp} onClick={() => void handleTestSmtp()}>
                        <IconSend /><span>{testingSmtp ? t.settings.smtpTestSending : t.settings.smtpTestBtn}</span>
                      </button>
                    </div>
                    {testResult ? <div className={`alert ${testResult.ok ? "alert-good" : "alert-danger"}`} style={{ marginTop: "8px" }}>{testResult.msg}</div> : null}
                  </div>
                </div>
              </div>
            </div>

            <div className="card">
              <div className="card-header">
                <div>
                  <h2 className="card-title">{t.settings.oauthTitle}</h2>
                  <p className="small muted" style={{ margin: "4px 0 0" }}>{t.settings.oauthNotice}</p>
                </div>
              </div>
              <div className="grid-3">
                {oauthCards.map(({ provider, title, idLabel, state, setState }) => (
                  <div key={provider} className="card" style={{ padding: "16px" }}>
                    <div className="card-header" style={{ marginBottom: "12px" }}>
                      <h3 className="card-title">{title}</h3>
                      <SwitchRow
                        checked={state.enabled} muted label={state.enabled ? t.common.enabled : t.common.disabled}
                        onChange={(enabled) => setState((p) => ({ ...p, enabled }))}
                      />
                    </div>
                    <div className="form-stack">
                      <div className="field">
                        <label className="field-label" htmlFor={`oauth-id-${provider}`}>{idLabel}</label>
                        <input id={`oauth-id-${provider}`} className="input mono" value={state.clientId} onChange={(e) => setState((p) => ({ ...p, clientId: e.target.value }))} />
                      </div>
                      <div className="field">
                        <label className="field-label" htmlFor={`oauth-secret-${provider}`}>{t.settings.oauthClientSecret}</label>
                        <input
                          id={`oauth-secret-${provider}`} type="password" className="input mono" value={state.secretInput} disabled={state.clearSecret}
                          placeholder={state.hasClientSecret ? t.settings.oauthSecretConfiguredHint.replace("{hint}", state.clientSecretHint || "********") : t.settings.oauthSecretEmptyHint}
                          onChange={(e) => setState((p) => ({ ...p, secretInput: e.target.value, clearSecret: false }))}
                        />
                        {state.hasClientSecret ? (
                          <SwitchRow
                            checked={state.clearSecret} muted style={{ marginTop: "4px" }} label={t.settings.clearSecret}
                            onChange={(clearSecret) => setState((p) => ({ ...p, clearSecret, secretInput: clearSecret ? "" : p.secretInput }))}
                          />
                        ) : null}
                      </div>
                      <div className="field">
                        <span className="field-label">{t.settings.callbackUrlLabel}</span>
                        <CopyBox text={buildOAuthCallbackUrl(publicApiUrl.trim() || null, window.location.origin, provider)} label={t.common.copy} />
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </form>

          <div className="card">
            <div className="card-header">
              <div style={{ display: "flex", alignItems: "center", gap: "8px" }}><IconDatabase /><h2 className="card-title">{t.settings.storageTitle}</h2></div>
              <button type="button" className="btn btn-secondary btn-sm" disabled={storageLoading} onClick={() => void loadStorageStats()}>
                <IconRefresh /><span>{t.common.refresh}</span>
              </button>
            </div>

            <KvGrid
              style={{ marginBottom: "16px" }}
              items={[
                { label: t.settings.dbSize, value: storageStats ? formatBytes(storageStats.dbBytes) : "—", cls: "num" },
                { label: t.settings.walSize, value: storageStats ? formatBytes(storageStats.walBytes) : "—", cls: "num" },
                { label: t.settings.auditRowCount, value: storageStats ? storageStats.auditLogCount : "—", cls: "num" },
                { label: t.settings.connectionRowCount, value: storageStats ? storageStats.connectionLogCount : "—", cls: "num" },
                { label: t.settings.emailLogsCount, value: storageStats?.emailLogCount !== undefined ? storageStats.emailLogCount : "—", cls: "num" },
              ]}
            />

            <div className="form-row">
              <div className="field" style={{ minWidth: "180px" }}>
                <select className="select" value={purgeTarget} aria-label={t.settings.purgeTargetAll} onChange={(e) => setPurgeTarget(e.target.value as "all" | "audit" | "connections" | "email")}>
                  <option value="all">{t.settings.purgeTargetAll}</option>
                  <option value="audit">{t.settings.purgeTargetAudit}</option>
                  <option value="connections">{t.settings.purgeTargetConnections}</option>
                  <option value="email">{t.settings.purgeTargetEmail}</option>
                </select>
              </div>
              <div className="field" style={{ flex: 1, minWidth: "220px" }}>
                <input type="number" min={0} max={3650} className="input num" value={purgeDays} onChange={(e) => setPurgeDays(e.target.value)} placeholder={t.settings.purgeDaysLabel} />
                <span className="field-hint">{t.settings.purgeDaysHint}</span>
              </div>
              <button type="button" className="btn btn-danger" disabled={purging} onClick={() => setPurgeConfirmOpen(true)}>
                <IconTrash /><span>{t.settings.purgeBtn}</span>
              </button>
            </div>
          </div>
        </div>
      )}

      <ConfirmModal
        open={purgeConfirmOpen} title={t.settings.purgeConfirmTitle} body={t.settings.purgeConfirmBody}
        confirmLabel={t.settings.purgeBtn} busy={purging} onConfirm={handlePurgeConfirm} onClose={() => setPurgeConfirmOpen(false)}
      />
    </div>
  );
}
