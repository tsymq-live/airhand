import { useEffect, useRef, useState, type FormEvent } from "react";
import { verifyAppLockPassword } from "../lib/actions";
import { useT } from "../lib/i18n";
import { useStore } from "../lib/store";
import { IconEye, IconEyeOff, IconLock } from "./Icons";
import { Logo } from "./Logo";

export function AppLockOverlay() {
  const t = useT();
  const locked = useStore((s) => s.appLocked);
  const hasPassword = useStore((s) => Boolean(s.settings?.security.hasLockPassword));
  const [password, setPassword] = useState("");
  const [show, setShow] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [cooldownSecs, setCooldownSecs] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!locked) {
      setPassword("");
      setShow(false);
      setError(null);
      setCooldownSecs(0);
      return;
    }
    requestAnimationFrame(() => inputRef.current?.focus());
  }, [locked]);

  useEffect(() => {
    if (cooldownSecs <= 0) return;
    const id = setInterval(() => {
      setCooldownSecs((c) => (c <= 1 ? 0 : c - 1));
    }, 1000);
    return () => clearInterval(id);
  }, [cooldownSecs > 0]);

  if (!locked || !hasPassword) return null;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (busy || cooldownSecs > 0 || !password) return;
    setBusy(true);
    setError(null);
    try {
      const res = await verifyAppLockPassword(password);
      if (res.ok) {
        setPassword("");
      } else if (res.retryAfterSecs > 0) {
        setCooldownSecs(res.retryAfterSecs);
        setError(t("appLock.rateLimited", { secs: res.retryAfterSecs }));
      } else {
        setError(t("appLock.wrongPassword"));
        inputRef.current?.select();
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="app-lock-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={t("appLock.title")}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <form className="app-lock-card" onSubmit={(e) => void submit(e)}>
        <div className="app-lock-brand">
          <Logo size={48} />
          <span className="app-lock-badge">
            <IconLock size={16} />
          </span>
        </div>
        <h2>{t("appLock.title")}</h2>
        <p className="muted small">{t("appLock.subtitle")}</p>

        <div className="app-lock-input-wrap">
          <input
            ref={inputRef}
            type={show ? "text" : "password"}
            className={`input app-lock-input${error || cooldownSecs > 0 ? " invalid" : ""}`}
            placeholder={t("appLock.placeholder")}
            value={password}
            disabled={busy || cooldownSecs > 0}
            autoComplete="current-password"
            onChange={(e) => {
              setPassword(e.target.value);
              if (error) setError(null);
            }}
          />
          <button
            type="button"
            className="icon-btn app-lock-eye"
            aria-label={show ? t("appLock.hidePassword") : t("appLock.showPassword")}
            onClick={() => setShow((v) => !v)}
          >
            {show ? <IconEyeOff size={16} /> : <IconEye size={16} />}
          </button>
        </div>

        {(error || cooldownSecs > 0) && (
          <div className="app-lock-error" role="alert">
            {cooldownSecs > 0 ? t("appLock.rateLimited", { secs: cooldownSecs }) : error}
          </div>
        )}

        <button
          type="submit"
          className="primary-btn app-lock-submit"
          disabled={busy || cooldownSecs > 0 || password.length === 0}
        >
          {t("appLock.unlock")}
        </button>
      </form>
    </div>
  );
}
