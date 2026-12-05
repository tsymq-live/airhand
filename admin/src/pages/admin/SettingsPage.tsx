import { useCallback, useEffect, useState, type FormEvent } from "react";
import {
  IconCopy,
  IconDatabase,
  IconMail,
  IconRefresh,
  IconSend,
  IconTrash,
} from "../../components/Icons";
import { ConfirmModal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { ApiRequestError, api } from "../../lib/api";
import {
  buildOAuthCallbackUrl,
  bytesToMiBString,
  formatBytes,
  parseMiBInput,
} from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type {
  MaskedOAuthProviderConfig,
  MaskedSettings,
  MaskedSmtpConfig,
  OAuthProviderName,
  OAuthProviderUpdate,
  RegistrationMode,
  SmtpConfigUpdate,
  SmtpSecurity,
  StorageStats,
} from "../../lib/types";

type LimitMode = "unlimited" | "disabled" | "custom";

interface OAuthFormState {
  enabled: boolean;
  clientId: string;
  secretInput: string;
  clearSecret: boolean;
  hasClientSecret: boolean;
  clientSecretHint: string;
}

interface SmtpFormState {
  enabled: boolean;
  host: string;
  port: string;
  security: SmtpSecurity;
  username: string;
  passwordInput: string;
  clearPassword: boolean;
  hasPassword: boolean;
  passwordHint: string;
  fromEmail: string;
  fromName: string;
}

function toOAuthForm(cfg: MaskedOAuthProviderConfig): OAuthFormState {
  return {
    enabled: cfg.enabled,
    clientId: cfg.clientId,
    secretInput: "",
    clearSecret: false,
    hasClientSecret: cfg.hasClientSecret,
    clientSecretHint: cfg.clientSecretHint,
  };
}

function toSmtpForm(cfg?: MaskedSmtpConfig): SmtpFormState {
  return {
    enabled: cfg?.enabled ?? false,
    host: cfg?.host ?? "",
    port: String(cfg?.port || 465),
    security: cfg?.security ?? "tls",
    username: cfg?.username ?? "",
    passwordInput: "",
    clearPassword: false,
    hasPassword: cfg?.hasPassword ?? false,
    passwordHint: cfg?.passwordHint ?? "",
    fromEmail: cfg?.fromEmail ?? "",
    fromName: cfg?.fromName ?? "Airhand Plus",
  };
}

function limitModeFromBytes(bytes: number | null): {
  mode: LimitMode;
  customMiB: string;
} {
  if (bytes === null) return { mode: "unlimited", customMiB: "100" };
  if (bytes === 0) return { mode: "disabled", customMiB: "0" };
  return { mode: "custom", customMiB: bytesToMiBString(bytes) };
}

function parseRetentionDays(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const n = Number.parseInt(trimmed, 10);
  if (!Number.isSafeInteger(n) || n < 0 || n > 3650) return null;
  return n;
}

async function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // fall through
    }
  }
  try {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

interface SettingsPageProps {
  onHealthRefresh: () => Promise<void>;
  navigate?: (to: string) => void;
}

export function SettingsPage({ onHealthRefresh, navigate }: SettingsPageProps) {
  const { lang, t } = useI18n();
  const { toast } = useToast();

  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [registrationMode, setRegistrationMode] =
    useState<RegistrationMode>("admin_only");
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
  const [testEmail, setTestEmail] = useState("");
  const [testingSmtp, setTestingSmtp] = useState(false);
  const [testResult, setTestResult] = useState<{ ok: boolean; msg: string } | null>(null);

  const [storageStats, setStorageStats] = useState<StorageStats | null>(null);
  const [storageLoading, setStorageLoading] = useState(false);
  const [purgeTarget, setPurgeTarget] = useState<"all" | "audit" | "connections" | "email">("all");
  const [purgeDays, setPurgeDays] = useState("");
  const [purgeConfirmOpen, setPurgeConfirmOpen] = useState(false);
  const [purging, setPurging] = useState(false);

  const [google, setGoogle] = useState<OAuthFormState>(() =>
    toOAuthForm({
      enabled: false,
      clientId: "",
      hasClientSecret: false,
      clientSecretHint: "",
    })
  );
  const [github, setGithub] = useState<OAuthFormState>(() =>
    toOAuthForm({
      enabled: false,
      clientId: "",
      hasClientSecret: false,
      clientSecretHint: "",
    })
  );
  const [wechat, setWechat] = useState<OAuthFormState>(() =>
    toOAuthForm({
      enabled: false,
      clientId: "",
      hasClientSecret: false,
      clientSecretHint: "",
    })
  );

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

    setGoogle(toOAuthForm(s.oauthGoogle));
    setGithub(toOAuthForm(s.oauthGithub));
    setWechat(toOAuthForm(s.oauthWechat));
  }, []);

  const loadStorageStats = useCallback(async () => {
    setStorageLoading(true);
    try {
      const stats = await api.adminStorageStats();
      setStorageStats(stats);
    } catch {
      // non-fatal; storage card displays placeholders
    } finally {
      setStorageLoading(false);
    }
  }, []);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.adminGetSettings();
      applySettings(res.settings);
      setError(null);
      void loadStorageStats();
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setLoading(false);
    }
  }, [applySettings, loadStorageStats, t]);

  useEffect(() => {
    void load();
  }, [load]);

  const resolveLimitBytes = (
    mode: LimitMode,
    customMiB: string
  ): number | null | "invalid" => {
    if (mode === "unlimited") return null;
    if (mode === "disabled") return 0;
    const bytes = parseMiBInput(customMiB);
    if (bytes === null || bytes <= 0) return "invalid";
    return bytes;
  };

  const buildOAuthUpdate = (state: OAuthFormState): OAuthProviderUpdate => {
    const trimmedSecret = state.secretInput.trim();
    if (state.clearSecret) {
      return {
        enabled: state.enabled,
        clientId: state.clientId.trim(),
        clientSecret: "",
      };
    }
    if (trimmedSecret !== "") {
      return {
        enabled: state.enabled,
        clientId: state.clientId.trim(),
        clientSecret: trimmedSecret,
      };
    }
    return {
      enabled: state.enabled,
      clientId: state.clientId.trim(),
    };
  };

  const buildSmtpUpdate = (): SmtpConfigUpdate | null => {
    const trimmedPort = smtp.port.trim();
    const port = trimmedPort === "" ? 465 : Number.parseInt(trimmedPort, 10);
    if (!Number.isSafeInteger(port) || port < 1 || port > 65535) {
      return null;
    }
    const upd: SmtpConfigUpdate = {
      enabled: smtp.enabled,
      host: smtp.host.trim(),
      port,
      security: smtp.security,
      username: smtp.username.trim(),
      fromEmail: smtp.fromEmail.trim(),
      fromName: smtp.fromName.trim(),
    };
    if (smtp.clearPassword) {
      upd.password = "";
    } else if (smtp.passwordInput !== "") {
      upd.password = smtp.passwordInput;
    }
    return upd;
  };

  const handleSave = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);

    const parsedKbps = Number.parseInt(guestRelayKbps, 10);
    if (!Number.isFinite(parsedKbps) || parsedKbps < 0) {
      setError(t.errors.invalid_settings);
      return;
    }

    const fileLimitBytes = resolveLimitBytes(authLimitMode, authCustomMiB);
    const guestFileLimitBytes = resolveLimitBytes(guestLimitMode, guestCustomMiB);
    if (fileLimitBytes === "invalid" || guestFileLimitBytes === "invalid") {
      setError(t.settings.invalidLimit);
      return;
    }

    const parsedAuditDays = parseRetentionDays(auditRetentionDays);
    const parsedConnDays = parseRetentionDays(connectionRetentionDays);
    const parsedEmailDays = parseRetentionDays(emailRetentionDays);
    if (parsedAuditDays === null || parsedConnDays === null || parsedEmailDays === null) {
      setError(t.settings.invalidRetention);
      return;
    }

    const smtpUpdate = buildSmtpUpdate();
    if (!smtpUpdate) {
      setError(t.settings.smtpInvalidPort);
      return;
    }

    setSaving(true);
    try {
      const res = await api.adminUpdateSettings({
        registrationMode,
        publicApiUrl: publicApiUrl.trim() || null,
        guestRelayKbps: parsedKbps,
        fileLimitBytes,
        guestFileLimitBytes,
        auditLogRetentionDays: parsedAuditDays,
        connectionLogRetentionDays: parsedConnDays,
        emailLogRetentionDays: parsedEmailDays,
        emailVerifyRegister: smtpUpdate.enabled ? emailVerifyRegister : false,
        emailVerifyLogin: smtpUpdate.enabled ? emailVerifyLogin : false,
        smtp: smtpUpdate,
        oauthGoogle: buildOAuthUpdate(google),
        oauthGithub: buildOAuthUpdate(github),
        oauthWechat: buildOAuthUpdate(wechat),
      });
      applySettings(res.settings);
      await onHealthRefresh();
      toast(t.settings.savedToast, "good");
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setSaving(false);
    }
  };

  const handleTestSmtp = async () => {
    setTestResult(null);
    const trimmed = testEmail.trim();
    if (!trimmed || !trimmed.includes("@")) {
      setTestResult({ ok: false, msg: t.auth.enterEmailFirst });
      return;
    }
    const smtpUpdate = buildSmtpUpdate();
    if (!smtpUpdate) {
      setTestResult({ ok: false, msg: t.settings.smtpInvalidPort });
      return;
    }
    setTestingSmtp(true);
    try {
      await api.adminTestSmtp({
        toEmail: trimmed,
        smtp: { ...smtpUpdate, enabled: true },
        lang,
      });
      setTestResult({ ok: true, msg: t.settings.smtpTestOk });
      toast(t.settings.smtpTestOk, "good");
    } catch (err) {
      const msg =
        err instanceof ApiRequestError && err.code !== "smtp_test_failed"
          ? apiErrorMessage(err, t)
          : t.settings.smtpTestFail.replace(
              "{msg}",
              err instanceof Error ? err.message : apiErrorMessage(err, t)
            );
      setTestResult({ ok: false, msg });
      toast(msg, "danger");
    } finally {
      setTestingSmtp(false);
    }
  };

  const handlePurgeConfirm = async () => {
    const trimmed = purgeDays.trim();
    let olderThanDays: number | undefined;
    if (trimmed !== "") {
      const parsed = parseRetentionDays(trimmed);
      if (parsed === null) {
        setPurgeConfirmOpen(false);
        toast(t.settings.invalidRetention, "danger");
        return;
      }
      olderThanDays = parsed;
    }

    setPurging(true);
    try {
      const res = await api.adminPurgeLogs({
        target: purgeTarget,
        olderThanDays,
      });
      setPurgeConfirmOpen(false);
      toast(
        t.settings.purgeToast
          .replace("{audit}", String(res.deletedAudit))
          .replace("{conn}", String(res.deletedConnections))
          .replace("{email}", String(res.deletedEmail ?? 0)),
        "good"
      );
      await loadStorageStats();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setPurging(false);
    }
  };

  const handleCopyCallback = async (provider: OAuthProviderName) => {
    const url = buildOAuthCallbackUrl(
      publicApiUrl.trim() || null,
      window.location.origin,
      provider
    );
    const ok = await copyText(url);
    toast(ok ? t.common.copied : t.common.copyFailed, ok ? "good" : "danger");
  };

  const renderOAuthCard = (
    provider: OAuthProviderName,
    title: string,
    idLabel: string,
    state: OAuthFormState,
    setState: React.Dispatch<React.SetStateAction<OAuthFormState>>
  ) => {
    const callbackUrl = buildOAuthCallbackUrl(
      publicApiUrl.trim() || null,
      window.location.origin,
      provider
    );

    return (
      <div className="card" style={{ padding: "16px" }}>
        <div className="card-header" style={{ marginBottom: "12px" }}>
          <h3 className="card-title">{title}</h3>
          <div className="switch-row">
            <button
              type="button"
              role="switch"
              aria-checked={state.enabled}
              className={`switch${state.enabled ? " on" : ""}`}
              onClick={() =>
                setState((prev) => ({ ...prev, enabled: !prev.enabled }))
              }
              aria-label={title}
            />
            <span className="small muted">
              {state.enabled ? t.common.enabled : t.common.disabled}
            </span>
          </div>
        </div>

        <div className="form-stack">
          <div className="field">
            <label className="field-label" htmlFor={`oauth-id-${provider}`}>
              {idLabel}
            </label>
            <input
              id={`oauth-id-${provider}`}
              className="input mono"
              value={state.clientId}
              onChange={(e) =>
                setState((prev) => ({ ...prev, clientId: e.target.value }))
              }
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor={`oauth-secret-${provider}`}>
              {t.settings.oauthClientSecret}
            </label>
            <input
              id={`oauth-secret-${provider}`}
              type="password"
              className="input mono"
              value={state.secretInput}
              disabled={state.clearSecret}
              placeholder={
                state.hasClientSecret
                  ? t.settings.oauthSecretConfiguredHint.replace(
                      "{hint}",
                      state.clientSecretHint || "********"
                    )
                  : t.settings.oauthSecretEmptyHint
              }
              onChange={(e) =>
                setState((prev) => ({
                  ...prev,
                  secretInput: e.target.value,
                  clearSecret: false,
                }))
              }
            />
            {state.hasClientSecret ? (
              <div className="switch-row" style={{ marginTop: "4px" }}>
                <button
                  type="button"
                  role="switch"
                  aria-checked={state.clearSecret}
                  className={`switch${state.clearSecret ? " on" : ""}`}
                  onClick={() =>
                    setState((prev) => ({
                      ...prev,
                      clearSecret: !prev.clearSecret,
                      secretInput: !prev.clearSecret ? "" : prev.secretInput,
                    }))
                  }
                  aria-label={t.settings.clearSecret}
                />
                <span className="small muted">{t.settings.clearSecret}</span>
              </div>
            ) : null}
          </div>

          <div className="field">
            <span className="field-label">{t.settings.callbackUrlLabel}</span>
            <div className="copy-box">
              <code className="mono ellipsis">{callbackUrl}</code>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => void handleCopyCallback(provider)}
              >
                <IconCopy />
                <span>{t.common.copy}</span>
              </button>
            </div>
          </div>
        </div>
      </div>
    );
  };

  const presetValues = [
    { val: "0", label: t.settings.presetDisable },
    { val: "500", label: t.settings.preset500 },
    { val: "1000", label: t.settings.preset1000 },
    { val: "2000", label: t.settings.preset2000 },
  ];

  return (
    <div>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t.settings.title}</h1>
          <p className="page-desc">{t.settings.desc}</p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={loading || saving}
            onClick={() => void load()}
          >
            <IconRefresh />
            <span>{t.common.refresh}</span>
          </button>
          <button
            type="submit"
            form="admin-settings-form"
            className="btn btn-primary btn-sm"
            disabled={loading || saving}
          >
            {saving ? t.common.saving : t.common.save}
          </button>
        </div>
      </div>

      {error ? (
        <div className="alert alert-danger" style={{ marginBottom: "16px" }}>
          {error}
        </div>
      ) : null}

      {loading ? (
        <div className="card">
          <div className="empty-state">{t.common.loading}</div>
        </div>
      ) : (
        <div className="form-stack" style={{ gap: "18px" }}>
          <form
            id="admin-settings-form"
            className="form-stack"
            style={{ gap: "18px" }}
            onSubmit={(e) => void handleSave(e)}
          >
            <div className="grid-2">
              <div className="card">
                <div className="card-header">
                  <h2 className="card-title">{t.settings.generalTitle}</h2>
                </div>
                <div className="form-stack">
                  <div className="field">
                    <label className="field-label" htmlFor="set-reg-mode">
                      {t.settings.registrationMode}
                    </label>
                    <select
                      id="set-reg-mode"
                      className="select"
                      value={registrationMode}
                      onChange={(e) =>
                        setRegistrationMode(e.target.value as RegistrationMode)
                      }
                    >
                      <option value="admin_only">{t.settings.modeAdminOnly}</option>
                      <option value="invite">{t.settings.modeInvite}</option>
                      <option value="open">{t.settings.modeOpen}</option>
                    </select>
                  </div>

                  <div className="field">
                    <label className="field-label" htmlFor="set-public-url">
                      {t.settings.publicApiUrl}
                    </label>
                    <input
                      id="set-public-url"
                      className="input mono"
                      value={publicApiUrl}
                      onChange={(e) => setPublicApiUrl(e.target.value)}
                      placeholder="https://relay.example.com:8443"
                    />
                    <span className="field-hint">{t.settings.publicApiUrlHint}</span>
                  </div>
                </div>
              </div>

              <div className="card">
                <div className="card-header">
                  <h2 className="card-title">{t.settings.relayPolicyTitle}</h2>
                </div>
                <div className="form-stack">
                  <div className="field">
                    <label className="field-label" htmlFor="set-guest-kbps">
                      {t.settings.guestRelayKbps}
                    </label>
                    <div className="preset-group" style={{ marginBottom: "6px" }}>
                      {presetValues.map((p) => (
                        <button
                          key={p.val}
                          type="button"
                          className={`chip${guestRelayKbps === p.val ? " active" : ""}`}
                          onClick={() => setGuestRelayKbps(p.val)}
                        >
                          {p.label}
                        </button>
                      ))}
                    </div>
                    <input
                      id="set-guest-kbps"
                      type="number"
                      min={0}
                      className="input num"
                      value={guestRelayKbps}
                      onChange={(e) => setGuestRelayKbps(e.target.value)}
                      required
                    />
                    <span className="field-hint">{t.settings.guestRelayHint}</span>
                  </div>

                  <div className="form-row">
                    <div className="field">
                      <label className="field-label" htmlFor="set-auth-limit">
                        {t.settings.authFileLimitLabel}
                      </label>
                      <select
                        id="set-auth-limit"
                        className="select"
                        value={authLimitMode}
                        onChange={(e) =>
                          setAuthLimitMode(e.target.value as LimitMode)
                        }
                      >
                        <option value="unlimited">
                          {t.settings.limitModeUnlimited}
                        </option>
                        <option value="disabled">
                          {t.settings.limitModeDisabled}
                        </option>
                        <option value="custom">{t.settings.limitModeCustom}</option>
                      </select>
                      {authLimitMode === "custom" ? (
                        <input
                          className="input num"
                          value={authCustomMiB}
                          onChange={(e) => setAuthCustomMiB(e.target.value)}
                          aria-label={t.settings.limitModeCustom}
                        />
                      ) : null}
                    </div>

                    <div className="field">
                      <label className="field-label" htmlFor="set-guest-limit">
                        {t.settings.guestFileLimitLabel}
                      </label>
                      <select
                        id="set-guest-limit"
                        className="select"
                        value={guestLimitMode}
                        onChange={(e) =>
                          setGuestLimitMode(e.target.value as LimitMode)
                        }
                      >
                        <option value="unlimited">
                          {t.settings.limitModeUnlimited}
                        </option>
                        <option value="disabled">
                          {t.settings.limitModeDisabled}
                        </option>
                        <option value="custom">{t.settings.limitModeCustom}</option>
                      </select>
                      {guestLimitMode === "custom" ? (
                        <input
                          className="input num"
                          value={guestCustomMiB}
                          onChange={(e) => setGuestCustomMiB(e.target.value)}
                          aria-label={t.settings.limitModeCustom}
                        />
                      ) : null}
                    </div>
                  </div>
                </div>
              </div>
            </div>

            <div className="card">
              <div className="card-header">
                <div>
                  <h2 className="card-title">{t.settings.retentionTitle}</h2>
                  <p className="small muted" style={{ margin: "4px 0 0" }}>
                    {t.settings.retentionDesc}
                  </p>
                </div>
              </div>
              <div className="grid-3">
                <div className="field">
                  <label className="field-label" htmlFor="set-audit-retention">
                    {t.settings.auditRetentionDays}
                  </label>
                  <input
                    id="set-audit-retention"
                    type="number"
                    min={0}
                    max={3650}
                    className="input num"
                    value={auditRetentionDays}
                    onChange={(e) => setAuditRetentionDays(e.target.value)}
                    required
                  />
                  <span className="field-hint">{t.settings.retentionHint}</span>
                </div>

                <div className="field">
                  <label className="field-label" htmlFor="set-conn-retention">
                    {t.settings.connectionRetentionDays}
                  </label>
                  <input
                    id="set-conn-retention"
                    type="number"
                    min={0}
                    max={3650}
                    className="input num"
                    value={connectionRetentionDays}
                    onChange={(e) => setConnectionRetentionDays(e.target.value)}
                    required
                  />
                  <span className="field-hint">{t.settings.retentionHint}</span>
                </div>

                <div className="field">
                  <label className="field-label" htmlFor="set-email-retention">
                    {t.settings.emailRetentionDays}
                  </label>
                  <input
                    id="set-email-retention"
                    type="number"
                    min={0}
                    max={3650}
                    className="input num"
                    value={emailRetentionDays}
                    onChange={(e) => setEmailRetentionDays(e.target.value)}
                    required
                  />
                  <span className="field-hint">{t.settings.retentionHint}</span>
                </div>
              </div>
            </div>

            <div className="card">
              <div className="card-header">
                <div>
                  <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                    <IconMail />
                    <h2 className="card-title">{t.settings.emailSectionTitle}</h2>
                  </div>
                  <p className="small muted" style={{ margin: "4px 0 0" }}>
                    {t.settings.emailSectionDesc}
                  </p>
                </div>
                {navigate ? (
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={() => navigate("/admin/logs?tab=email")}
                  >
                    {t.settings.viewEmailLogs}
                  </button>
                ) : null}
              </div>

              <div className="form-stack">
                {!smtp.enabled ? (
                  <div className="alert alert-info">{t.settings.smtpRequiresNotice}</div>
                ) : null}

                <div className="grid-2">
                  <div className="field">
                    <div className="switch-row">
                      <button
                        type="button"
                        role="switch"
                        aria-checked={smtp.enabled && emailVerifyRegister}
                        className={`switch${smtp.enabled && emailVerifyRegister ? " on" : ""}`}
                        disabled={!smtp.enabled}
                        onClick={() => setEmailVerifyRegister((v) => !v)}
                        aria-label={t.settings.emailVerifyRegister}
                      />
                      <span style={{ fontWeight: 600, fontSize: "13px" }}>
                        {t.settings.emailVerifyRegister}
                      </span>
                    </div>
                    <span className="field-hint">{t.settings.emailVerifyRegisterHint}</span>
                  </div>

                  <div className="field">
                    <div className="switch-row">
                      <button
                        type="button"
                        role="switch"
                        aria-checked={smtp.enabled && emailVerifyLogin}
                        className={`switch${smtp.enabled && emailVerifyLogin ? " on" : ""}`}
                        disabled={!smtp.enabled}
                        onClick={() => setEmailVerifyLogin((v) => !v)}
                        aria-label={t.settings.emailVerifyLogin}
                      />
                      <span style={{ fontWeight: 600, fontSize: "13px" }}>
                        {t.settings.emailVerifyLogin}
                      </span>
                    </div>
                    <span className="field-hint">{t.settings.emailVerifyLoginHint}</span>
                  </div>
                </div>

                <div
                  style={{
                    borderTop: "1px solid var(--border)",
                    paddingTop: "14px",
                    display: "flex",
                    flexDirection: "column",
                    gap: "12px",
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      alignItems: "center",
                      flexWrap: "wrap",
                      gap: "10px",
                    }}
                  >
                    <div className="switch-row">
                      <button
                        type="button"
                        role="switch"
                        aria-checked={smtp.enabled}
                        className={`switch${smtp.enabled ? " on" : ""}`}
                        onClick={() => {
                          const next = !smtp.enabled;
                          setSmtp((prev) => ({ ...prev, enabled: next }));
                          if (!next) {
                            setEmailVerifyRegister(false);
                            setEmailVerifyLogin(false);
                          }
                        }}
                        aria-label={t.settings.smtpEnabled}
                      />
                      <span style={{ fontWeight: 600 }}>{t.settings.smtpEnabled}</span>
                    </div>

                    <div
                      className="preset-group"
                      style={{ display: "flex", alignItems: "center", gap: "6px", flexWrap: "wrap" }}
                    >
                      <span className="small muted">{t.settings.smtpPresets}</span>
                      {[
                        {
                          label: t.settings.smtpPresetQq,
                          host: "smtp.qq.com",
                          port: "465",
                          security: "tls" as SmtpSecurity,
                        },
                        {
                          label: t.settings.smtpPreset163,
                          host: "smtp.163.com",
                          port: "465",
                          security: "tls" as SmtpSecurity,
                        },
                        {
                          label: t.settings.smtpPresetGmail,
                          host: "smtp.gmail.com",
                          port: "587",
                          security: "starttls" as SmtpSecurity,
                        },
                        {
                          label: t.settings.smtpPresetAliyun,
                          host: "smtpdm.aliyun.com",
                          port: "465",
                          security: "tls" as SmtpSecurity,
                        },
                      ].map((p) => (
                        <button
                          key={p.host}
                          type="button"
                          className={`chip${smtp.host === p.host ? " active" : ""}`}
                          onClick={() =>
                            setSmtp((prev) => ({
                              ...prev,
                              enabled: true,
                              host: p.host,
                              port: p.port,
                              security: p.security,
                            }))
                          }
                        >
                          {p.label}
                        </button>
                      ))}
                    </div>
                  </div>

                  <div className="grid-3">
                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-host">
                        {t.settings.smtpHost}
                      </label>
                      <input
                        id="set-smtp-host"
                        className="input mono"
                        value={smtp.host}
                        placeholder="smtp.example.com"
                        onChange={(e) =>
                          setSmtp((prev) => ({ ...prev, host: e.target.value }))
                        }
                      />
                    </div>

                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-port">
                        {t.settings.smtpPort}
                      </label>
                      <input
                        id="set-smtp-port"
                        type="number"
                        min={1}
                        max={65535}
                        className="input num"
                        value={smtp.port}
                        onChange={(e) =>
                          setSmtp((prev) => ({ ...prev, port: e.target.value }))
                        }
                      />
                    </div>

                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-sec">
                        {t.settings.smtpSecurity}
                      </label>
                      <select
                        id="set-smtp-sec"
                        className="select"
                        value={smtp.security}
                        onChange={(e) => {
                          const sec = e.target.value as SmtpSecurity;
                          setSmtp((prev) => ({
                            ...prev,
                            security: sec,
                            port:
                              prev.port === "465" || prev.port === "587" || prev.port === "25"
                                ? sec === "tls"
                                  ? "465"
                                  : sec === "starttls"
                                    ? "587"
                                    : "25"
                                : prev.port,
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
                      <label className="field-label" htmlFor="set-smtp-user">
                        {t.settings.smtpUsername}
                      </label>
                      <input
                        id="set-smtp-user"
                        className="input mono"
                        value={smtp.username}
                        placeholder="noreply@example.com"
                        onChange={(e) =>
                          setSmtp((prev) => ({ ...prev, username: e.target.value }))
                        }
                      />
                    </div>

                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-pass">
                        {t.settings.smtpPassword}
                      </label>
                      <input
                        id="set-smtp-pass"
                        type="password"
                        className="input mono"
                        value={smtp.passwordInput}
                        disabled={smtp.clearPassword}
                        placeholder={
                          smtp.hasPassword
                            ? t.settings.smtpPasswordSaved.replace(
                                "{hint}",
                                smtp.passwordHint || "********"
                              )
                            : t.settings.smtpPasswordPlaceholder
                        }
                        onChange={(e) =>
                          setSmtp((prev) => ({
                            ...prev,
                            passwordInput: e.target.value,
                            clearPassword: false,
                          }))
                        }
                      />
                      {smtp.hasPassword ? (
                        <div className="switch-row" style={{ marginTop: "4px" }}>
                          <button
                            type="button"
                            role="switch"
                            aria-checked={smtp.clearPassword}
                            className={`switch${smtp.clearPassword ? " on" : ""}`}
                            onClick={() =>
                              setSmtp((prev) => ({
                                ...prev,
                                clearPassword: !prev.clearPassword,
                                passwordInput: !prev.clearPassword
                                  ? ""
                                  : prev.passwordInput,
                              }))
                            }
                            aria-label={t.settings.smtpClearPassword}
                          />
                          <span className="small muted">
                            {t.settings.smtpClearPassword}
                          </span>
                        </div>
                      ) : null}
                    </div>
                  </div>

                  <div className="grid-2">
                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-from">
                        {t.settings.smtpFromEmail}
                      </label>
                      <input
                        id="set-smtp-from"
                        type="email"
                        className="input mono"
                        value={smtp.fromEmail}
                        placeholder="noreply@example.com"
                        onChange={(e) =>
                          setSmtp((prev) => ({ ...prev, fromEmail: e.target.value }))
                        }
                      />
                    </div>

                    <div className="field">
                      <label className="field-label" htmlFor="set-smtp-name">
                        {t.settings.smtpFromName}
                      </label>
                      <input
                        id="set-smtp-name"
                        className="input"
                        value={smtp.fromName}
                        placeholder="Airhand Plus"
                        maxLength={64}
                        onChange={(e) =>
                          setSmtp((prev) => ({ ...prev, fromName: e.target.value }))
                        }
                      />
                    </div>
                  </div>

                  <div
                    style={{
                      borderTop: "1px solid var(--border)",
                      paddingTop: "12px",
                    }}
                  >
                    <label className="field-label" htmlFor="set-smtp-test-to">
                      {t.settings.smtpTestTitle}
                    </label>
                    <div
                      style={{
                        display: "flex",
                        gap: "8px",
                        flexWrap: "wrap",
                        alignItems: "center",
                        marginTop: "6px",
                      }}
                    >
                      <input
                        id="set-smtp-test-to"
                        type="email"
                        className="input"
                        style={{ flex: 1, minWidth: "220px" }}
                        value={testEmail}
                        onChange={(e) => setTestEmail(e.target.value)}
                        placeholder={t.settings.smtpTestPlaceholder}
                      />
                      <button
                        type="button"
                        className="btn btn-secondary"
                        disabled={testingSmtp}
                        onClick={() => void handleTestSmtp()}
                      >
                        <IconSend />
                        <span>
                          {testingSmtp
                            ? t.settings.smtpTestSending
                            : t.settings.smtpTestBtn}
                        </span>
                      </button>
                    </div>
                    {testResult ? (
                      <div
                        className={`alert ${testResult.ok ? "alert-good" : "alert-danger"}`}
                        style={{ marginTop: "8px" }}
                      >
                        {testResult.msg}
                      </div>
                    ) : null}
                  </div>
                </div>
              </div>
            </div>

            <div className="card">
              <div className="card-header">
                <div>
                  <h2 className="card-title">{t.settings.oauthTitle}</h2>
                  <p className="small muted" style={{ margin: "4px 0 0" }}>
                    {t.settings.oauthNotice}
                  </p>
                </div>
              </div>
              <div className="grid-3">
                {renderOAuthCard(
                  "google",
                  t.settings.oauthGoogle,
                  t.settings.oauthClientId,
                  google,
                  setGoogle
                )}
                {renderOAuthCard(
                  "github",
                  t.settings.oauthGithub,
                  t.settings.oauthClientId,
                  github,
                  setGithub
                )}
                {renderOAuthCard(
                  "wechat",
                  t.settings.oauthWechat,
                  t.settings.oauthAppId,
                  wechat,
                  setWechat
                )}
              </div>
            </div>
          </form>

          <div className="card">
            <div className="card-header">
              <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                <IconDatabase />
                <h2 className="card-title">{t.settings.storageTitle}</h2>
              </div>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                disabled={storageLoading}
                onClick={() => void loadStorageStats()}
              >
                <IconRefresh />
                <span>{t.common.refresh}</span>
              </button>
            </div>

            <div className="drawer-kv-grid" style={{ marginBottom: "16px" }}>
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.settings.dbSize}</div>
                <div className="drawer-kv-value num">
                  {storageStats ? formatBytes(storageStats.dbBytes) : "—"}
                </div>
              </div>
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.settings.walSize}</div>
                <div className="drawer-kv-value num">
                  {storageStats ? formatBytes(storageStats.walBytes) : "—"}
                </div>
              </div>
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.settings.auditRowCount}</div>
                <div className="drawer-kv-value num">
                  {storageStats ? storageStats.auditLogCount : "—"}
                </div>
              </div>
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.settings.connectionRowCount}</div>
                <div className="drawer-kv-value num">
                  {storageStats ? storageStats.connectionLogCount : "—"}
                </div>
              </div>
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.settings.emailLogsCount}</div>
                <div className="drawer-kv-value num">
                  {storageStats && storageStats.emailLogCount !== undefined
                    ? storageStats.emailLogCount
                    : "—"}
                </div>
              </div>
            </div>

            <div className="form-row">
              <div className="field" style={{ minWidth: "180px" }}>
                <select
                  className="select"
                  value={purgeTarget}
                  aria-label={t.settings.purgeTargetAll}
                  onChange={(e) =>
                    setPurgeTarget(
                      e.target.value as "all" | "audit" | "connections" | "email"
                    )
                  }
                >
                  <option value="all">{t.settings.purgeTargetAll}</option>
                  <option value="audit">{t.settings.purgeTargetAudit}</option>
                  <option value="connections">
                    {t.settings.purgeTargetConnections}
                  </option>
                  <option value="email">{t.settings.purgeTargetEmail}</option>
                </select>
              </div>
              <div className="field" style={{ flex: 1, minWidth: "220px" }}>
                <input
                  type="number"
                  min={0}
                  max={3650}
                  className="input num"
                  value={purgeDays}
                  onChange={(e) => setPurgeDays(e.target.value)}
                  placeholder={t.settings.purgeDaysLabel}
                />
                <span className="field-hint">{t.settings.purgeDaysHint}</span>
              </div>
              <button
                type="button"
                className="btn btn-danger"
                disabled={purging}
                onClick={() => setPurgeConfirmOpen(true)}
              >
                <IconTrash />
                <span>{t.settings.purgeBtn}</span>
              </button>
            </div>
          </div>
        </div>
      )}

      <ConfirmModal
        open={purgeConfirmOpen}
        title={t.settings.purgeConfirmTitle}
        body={t.settings.purgeConfirmBody}
        confirmLabel={t.settings.purgeBtn}
        busy={purging}
        onConfirm={handlePurgeConfirm}
        onClose={() => setPurgeConfirmOpen(false)}
      />
    </div>
  );
}
