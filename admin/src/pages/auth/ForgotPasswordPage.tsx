import { useState, type FormEvent } from "react";
import type { ThemeMode } from "../../components/Layout";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { HealthInfo } from "../../lib/types";
import { AuthShell, SendCodeBtn, useEmailCode } from "./AuthShell";

interface ForgotPasswordPageProps {
  health: HealthInfo;
  theme: ThemeMode;
  onToggleTheme: () => void;
  navigate: (to: string, opts?: { replace?: boolean }) => void;
}

export function ForgotPasswordPage({ health, theme, onToggleTheme, navigate }: ForgotPasswordPageProps) {
  const { t } = useI18n();
  const { toast } = useToast();
  const [email, setEmail] = useState("");
  const [code, setCode] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { cooldown, sending, sent, send } = useEmailCode(setError);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if (newPassword !== confirmPassword) return setError(t.auth.passwordMismatch);
    setSubmitting(true);
    try {
      await api.confirmPasswordReset({ email: email.trim(), code: code.trim(), newPassword });
      setDone(true);
      toast(t.auth.forgotSuccess, "good");
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <AuthShell theme={theme} onToggleTheme={onToggleTheme} title={t.auth.forgotTitle} subtitle={t.auth.forgotSubtitle} navigate={navigate}>
      {!health.email?.passwordResetEnabled ? (
        <div className="form-stack">
          <div className="alert alert-warn">{t.auth.forgotDisabled}</div>
          <button type="button" className="btn btn-secondary btn-full" onClick={() => navigate("/manage/login")}>{t.auth.backToLogin}</button>
        </div>
      ) : done ? (
        <div className="form-stack">
          <div className="alert alert-good">{t.auth.forgotSuccess}</div>
          <button type="button" className="btn btn-primary btn-full" onClick={() => navigate("/manage/login", { replace: true })}>{t.auth.backToLogin}</button>
        </div>
      ) : (
        <form className="form-stack" onSubmit={(e) => void handleSubmit(e)}>
          {error ? <div className="alert alert-danger">{error}</div> : null}
          {sent ? <div className="alert alert-info">{t.auth.forgotSentBanner}</div> : null}
          <div className="field">
            <label className="field-label" htmlFor="forgot-email">{t.auth.email}</label>
            <div style={{ display: "flex", gap: "8px" }}>
              <input id="forgot-email" type="email" className="input" style={{ flex: 1 }} value={email} onChange={(e) => setEmail(e.target.value)} autoComplete="email" required />
              <SendCodeBtn sending={sending} cooldown={cooldown} label={sent ? t.auth.resendCode : t.auth.sendCode} onClick={() => void send("reset_password", { email })} />
            </div>
          </div>
          <div className="field">
            <label className="field-label" htmlFor="forgot-code">{t.auth.emailCode}</label>
            <input id="forgot-code" className="input mono" inputMode="numeric" maxLength={6} placeholder={t.auth.emailCodePlaceholder} value={code} onChange={(e) => setCode(e.target.value)} required />
          </div>
          <div className="field">
            <label className="field-label" htmlFor="forgot-pw">{t.auth.newPassword}</label>
            <input id="forgot-pw" type="password" className="input" value={newPassword} onChange={(e) => setNewPassword(e.target.value)} autoComplete="new-password" required minLength={8} maxLength={128} />
            <span className="field-hint">{t.auth.passwordHint}</span>
          </div>
          <div className="field">
            <label className="field-label" htmlFor="forgot-pw-confirm">{t.auth.confirmNewPassword}</label>
            <input id="forgot-pw-confirm" type="password" className="input" value={confirmPassword} onChange={(e) => setConfirmPassword(e.target.value)} autoComplete="new-password" required minLength={8} maxLength={128} />
          </div>
          <button type="submit" className="btn btn-primary btn-full" disabled={submitting}>
            {submitting ? t.common.loading : t.auth.forgotSubmit}
          </button>
          <div style={{ marginTop: "6px", textAlign: "center" }}>
            <a href="/manage/login" className="small" onClick={(e) => { e.preventDefault(); navigate("/manage/login"); }}>{t.auth.backToLogin}</a>
          </div>
        </form>
      )}
    </AuthShell>
  );
}
