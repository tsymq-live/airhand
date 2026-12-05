import { useEffect, useState, type FormEvent } from "react";
import { IconGlobe, IconMoon, IconSun } from "../../components/Icons";
import type { ThemeMode } from "../../components/Layout";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { HealthInfo } from "../../lib/types";

interface ForgotPasswordPageProps {
  health: HealthInfo;
  theme: ThemeMode;
  onToggleTheme: () => void;
  navigate: (to: string, opts?: { replace?: boolean }) => void;
}

export function ForgotPasswordPage({
  health,
  theme,
  onToggleTheme,
  navigate,
}: ForgotPasswordPageProps) {
  const { lang, setLang, t } = useI18n();
  const { toast } = useToast();

  const [email, setEmail] = useState("");
  const [code, setCode] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [cooldown, setCooldown] = useState(0);
  const [sendingCode, setSendingCode] = useState(false);
  const [codeSent, setCodeSent] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (cooldown <= 0) return;
    const timer = window.setInterval(() => {
      setCooldown((prev) => (prev <= 1 ? 0 : prev - 1));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [cooldown]);

  const enabled = Boolean(health.email?.passwordResetEnabled);

  const handleSendCode = async () => {
    setError(null);
    const trimmed = email.trim();
    if (!trimmed || !trimmed.includes("@")) {
      setError(t.auth.enterEmailFirst);
      return;
    }
    setSendingCode(true);
    try {
      const res = await api.sendEmailCode({
        purpose: "reset_password",
        email: trimmed,
        lang,
      });
      setCodeSent(true);
      setCooldown(res.cooldownSecs > 0 ? res.cooldownSecs : 60);
      toast(t.auth.codeSentToast, "good");
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setSendingCode(false);
    }
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if (newPassword !== confirmPassword) {
      setError(t.auth.passwordMismatch);
      return;
    }
    setSubmitting(true);
    try {
      await api.confirmPasswordReset({
        email: email.trim(),
        code: code.trim(),
        newPassword,
      });
      setDone(true);
      toast(t.auth.forgotSuccess, "good");
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="auth-page">
      <div className="auth-topbar">
        <div className="mobile-brand">
          <img src="/icon.png" alt="" className="brand-logo" draggable={false} />
          <span>{t.common.appName}</span>
        </div>
        <div style={{ display: "flex", gap: "8px" }}>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={onToggleTheme}
          >
            {theme === "dark" ? <IconSun /> : <IconMoon />}
            <span>{theme === "dark" ? t.common.lightTheme : t.common.darkTheme}</span>
          </button>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => setLang(lang === "zh" ? "en" : "zh")}
          >
            <IconGlobe />
            <span>{lang === "zh" ? t.common.switchToEn : t.common.switchToZh}</span>
          </button>
        </div>
      </div>

      <div className="auth-card">
        <div className="auth-head">
          <h1 className="auth-title">{t.auth.forgotTitle}</h1>
          <p className="auth-subtitle">{t.auth.forgotSubtitle}</p>
        </div>

        {!enabled ? (
          <div className="form-stack">
            <div className="alert alert-warn">{t.auth.forgotDisabled}</div>
            <button
              type="button"
              className="btn btn-secondary btn-full"
              onClick={() => navigate("/login")}
            >
              {t.auth.backToLogin}
            </button>
          </div>
        ) : done ? (
          <div className="form-stack">
            <div className="alert alert-good">{t.auth.forgotSuccess}</div>
            <button
              type="button"
              className="btn btn-primary btn-full"
              onClick={() => navigate("/login", { replace: true })}
            >
              {t.auth.backToLogin}
            </button>
          </div>
        ) : (
          <form className="form-stack" onSubmit={(e) => void handleSubmit(e)}>
            {error ? <div className="alert alert-danger">{error}</div> : null}
            {codeSent ? (
              <div className="alert alert-info">{t.auth.forgotSentBanner}</div>
            ) : null}

            <div className="field">
              <label className="field-label" htmlFor="forgot-email">
                {t.auth.email}
              </label>
              <div style={{ display: "flex", gap: "8px" }}>
                <input
                  id="forgot-email"
                  type="email"
                  className="input"
                  style={{ flex: 1 }}
                  value={email}
                  onChange={(e) => setEmail(e.target.value)}
                  autoComplete="email"
                  required
                />
                <button
                  type="button"
                  className="btn btn-secondary"
                  style={{ whiteSpace: "nowrap" }}
                  disabled={sendingCode || cooldown > 0}
                  onClick={() => void handleSendCode()}
                >
                  {sendingCode
                    ? t.common.loading
                    : cooldown > 0
                      ? t.auth.resendIn.replace("{secs}", String(cooldown))
                      : codeSent
                        ? t.auth.resendCode
                        : t.auth.sendCode}
                </button>
              </div>
            </div>

            <div className="field">
              <label className="field-label" htmlFor="forgot-code">
                {t.auth.emailCode}
              </label>
              <input
                id="forgot-code"
                className="input mono"
                inputMode="numeric"
                maxLength={6}
                placeholder={t.auth.emailCodePlaceholder}
                value={code}
                onChange={(e) => setCode(e.target.value)}
                required
              />
            </div>

            <div className="field">
              <label className="field-label" htmlFor="forgot-pw">
                {t.auth.newPassword}
              </label>
              <input
                id="forgot-pw"
                type="password"
                className="input"
                value={newPassword}
                onChange={(e) => setNewPassword(e.target.value)}
                autoComplete="new-password"
                required
                minLength={8}
                maxLength={128}
              />
              <span className="field-hint">{t.auth.passwordHint}</span>
            </div>

            <div className="field">
              <label className="field-label" htmlFor="forgot-pw-confirm">
                {t.auth.confirmNewPassword}
              </label>
              <input
                id="forgot-pw-confirm"
                type="password"
                className="input"
                value={confirmPassword}
                onChange={(e) => setConfirmPassword(e.target.value)}
                autoComplete="new-password"
                required
                minLength={8}
                maxLength={128}
              />
            </div>

            <button
              type="submit"
              className="btn btn-primary btn-full"
              disabled={submitting}
            >
              {submitting ? t.common.loading : t.auth.forgotSubmit}
            </button>

            <div style={{ marginTop: "6px", textAlign: "center" }}>
              <a
                href="/login"
                className="small"
                onClick={(e) => {
                  e.preventDefault();
                  navigate("/login");
                }}
              >
                {t.auth.backToLogin}
              </a>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}
