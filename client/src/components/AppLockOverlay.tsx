import { useEffect, useRef, useState, type FormEvent } from "react";
import { verifyAppLockPassword } from "../lib/actions";
import { useT } from "../lib/i18n";
import { useStore } from "../lib/store";
import { IconEye, IconEyeOff, IconLock } from "./Icons";
import { Logo } from "./Logo";

export function AppLockOverlay() {
  const t = useT();
  const locked = useStore((s) => s.appLocked);
  const settings = useStore((s) => s.settings);
  const hasPassword = Boolean(settings?.security.hasLockPassword);
  const [password, setPassword] = useState("");
  const [show, setShow] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [cooldownSecs, setCooldownSecs] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const overlayRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!locked) {
      setPassword("");
      setShow(false);
      setError(null);
      setCooldownSecs(0);
      return;
    }
    const active = document.activeElement;
    if (active instanceof HTMLElement && !overlayRef.current?.contains(active)) {
      active.blur();
    }
    const raf = requestAnimationFrame(() => inputRef.current?.focus());
    return () => cancelAnimationFrame(raf);
  }, [locked, hasPassword]);

  useEffect(() => {
    if (!locked || (!hasPassword && settings !== null)) return;
    const trap = (e: KeyboardEvent) => {
      if (e.key === "F5" || ((e.ctrlKey || e.metaKey) && ["r", "p", "f", "g", "j", "u"].includes(e.key.toLowerCase()))) {
        e.preventDefault();
      }
      if (settings === null) {
        e.preventDefault();
        e.stopPropagation();
        return;
      }
      const target = e.target as Node | null;
      if (!target || !overlayRef.current?.contains(target)) {
        e.preventDefault();
        e.stopPropagation();
        inputRef.current?.focus();
      }
    };
    window.addEventListener("keydown", trap, true);
    return () => window.removeEventListener("keydown", trap, true);
  }, [locked, hasPassword, settings]);

  useEffect(() => {
    if (cooldownSecs <= 0) return;
    const id = setInterval(() => {
      setCooldownSecs((c) => (c <= 1 ? 0 : c - 1));
    }, 1000);
    return () => clearInterval(id);
  }, [cooldownSecs > 0]);

  if (!locked) return null;
  if (settings === null) {
    return (
      <div
        ref={overlayRef}
        className="app-lock-overlay"
        role="dialog"
        aria-modal="true"
        aria-label={t("appLock.title")}
        onKeyDown={(e) => e.stopPropagation()}
      >
        <div className="app-lock-card">
          <div className="app-lock-brand">
            <Logo size={48} />
            <span className="app-lock-badge">
              <IconLock size={16} />
            </span>
          </div>
          <span className="spinner" />
        </div>
      </div>
    );
  }
  if (!hasPassword) return null;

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
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      ref={overlayRef}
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
