import { useState, type FormEvent } from "react";
import type { ThemeMode } from "../../components/Layout";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { UserRecord } from "../../lib/types";
import { AuthShell } from "./AuthShell";

interface SetupPageProps {
  theme: ThemeMode;
  onToggleTheme: () => void;
  onSetupComplete: (user: UserRecord) => void;
  navigate?: (to: string, opts?: { replace?: boolean }) => void;
}

export function SetupPage({ theme, onToggleTheme, onSetupComplete, navigate }: SetupPageProps) {
  const { t } = useI18n();
  const { toast } = useToast();
  const [username, setUsername] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if (password !== confirmPassword) return setError(t.auth.passwordMismatch);
    setSubmitting(true);
    try {
      const res = await api.completeSetup({
        username: username.trim(),
        password,
        displayName: displayName.trim() || undefined,
      });
      toast(res.user.username, "good");
      onSetupComplete(res.user);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <AuthShell theme={theme} onToggleTheme={onToggleTheme} title={t.auth.setupTitle} subtitle={t.auth.setupSubtitle} navigate={navigate}>
      <form className="form-stack" onSubmit={(e) => void handleSubmit(e)}>
        {error ? <div className="alert alert-danger">{error}</div> : null}
        <div className="field">
          <label className="field-label" htmlFor="setup-username">{t.auth.username}</label>
          <input id="setup-username" className="input" value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="username" required minLength={3} maxLength={32} />
          <span className="field-hint">{t.auth.usernameHint}</span>
        </div>
        <div className="field">
          <label className="field-label" htmlFor="setup-display-name">{t.auth.displayName}</label>
          <input id="setup-display-name" className="input" value={displayName} onChange={(e) => setDisplayName(e.target.value)} maxLength={64} />
        </div>
        <div className="field">
          <label className="field-label" htmlFor="setup-password">{t.auth.password}</label>
          <input id="setup-password" type="password" className="input" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="new-password" required minLength={8} maxLength={128} />
          <span className="field-hint">{t.auth.passwordHint}</span>
        </div>
        <div className="field">
          <label className="field-label" htmlFor="setup-confirm-password">{t.auth.confirmPassword}</label>
          <input id="setup-confirm-password" type="password" className="input" value={confirmPassword} onChange={(e) => setConfirmPassword(e.target.value)} autoComplete="new-password" required minLength={8} maxLength={128} />
        </div>
        <button type="submit" className="btn btn-primary btn-full" disabled={submitting}>
          {submitting ? t.common.creating : t.auth.setupSubmit}
        </button>
      </form>
    </AuthShell>
  );
}
