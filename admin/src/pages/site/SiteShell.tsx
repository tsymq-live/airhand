import { useEffect, useState, type ReactNode } from "react";
import { IconDownload, IconEye, IconMoon, IconSun } from "../../components/Icons";
import type { ThemeMode } from "../../components/Layout";
import { formatBytes } from "../../lib/format";
import { resolveWebConsoleUrl, type DownloadLink } from "../../lib/home";
import { useI18n } from "../../lib/i18n";
import type { HealthInfo, UserRecord } from "../../lib/types";
import "../../home.css";

export const GITHUB_REPO_URL = "https://github.com/tsymq-live/airhand";
export const GITHUB_RELEASES_URL = "https://github.com/tsymq-live/airhand/releases";

export function IconWindows() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <path d="M3 5.5 10.6 4.4v7.1H3V5.5Zm8.6-1.2L21 3v8.5h-9.4V4.3ZM3 12.5h7.6v7.1L3 18.5v-6Zm8.6 0H21V21l-9.4-1.3v-7.2Z" />
    </svg>
  );
}

export function IconApple() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <path d="M16.36 12.76c-.02-2.2 1.8-3.26 1.88-3.31-1.02-1.5-2.61-1.7-3.17-1.72-1.35-.14-2.64.8-3.32.8-.69 0-1.75-.78-2.88-.76-1.48.02-2.85.86-3.61 2.19-1.54 2.67-.39 6.62 1.11 8.79.73 1.06 1.61 2.25 2.76 2.21 1.11-.04 1.53-.72 2.87-.72 1.34 0 1.72.72 2.88.7 1.2-.02 1.95-1.08 2.68-2.15.84-1.24 1.19-2.44 1.21-2.5-.03-.01-2.39-.92-2.41-3.53ZM14.18 6.32c.61-.74 1.02-1.77.91-2.8-.88.04-1.95.59-2.58 1.33-.56.65-1.06 1.7-.93 2.7.99.08 2-.5 2.6-1.23Z" />
    </svg>
  );
}

export function IconLinux() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="4" y="4" width="16" height="16" rx="3" />
      <path d="m8.5 10 3 2.5-3 2.5M12.5 15h3" />
    </svg>
  );
}

export function IconAndroid() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M5 10v6a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-6H5Z" />
      <path d="M7 10a5 5 0 0 1 10 0M8.5 5.5 7 3.5M15.5 5.5 17 3.5" />
      <circle cx="9.5" cy="8.2" r="0.6" fill="currentColor" />
      <circle cx="14.5" cy="8.2" r="0.6" fill="currentColor" />
    </svg>
  );
}

export function IconMobile() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="6" y="2.5" width="12" height="19" rx="2.5" />
      <path d="M10.5 18.5h3" />
    </svg>
  );
}

export function DownloadAction({
  label,
  link,
  primary,
}: {
  label: string;
  link: DownloadLink;
  primary?: boolean;
}) {
  return (
    <a
      className={primary ? "dl-action-btn primary" : "dl-action-btn"}
      href={link.url}
      target="_blank"
      rel="noreferrer noopener"
    >
      <span style={{ display: "inline-flex", alignItems: "center", gap: "8px", minWidth: 0 }}>
        <IconDownload />
        <span>{label}</span>
      </span>
      {link.size ? <span className="dl-size">{formatBytes(link.size)}</span> : null}
    </a>
  );
}

export function ShotFrame({
  src,
  alt,
  caption,
  priority,
}: {
  src: string;
  alt: string;
  caption?: string;
  priority?: boolean;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);

  useEffect(() => {
    if (!open) return;
    const prevOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      document.body.style.overflow = prevOverflow;
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  return (
    <>
      <figure className="shot-figure">
        <button
          type="button"
          className="shot-frame glass-surface"
          onClick={() => setOpen(true)}
          aria-label={`${alt} — ${t.home.zoomHint}`}
        >
          <img
            src={src}
            alt={alt}
            loading={priority ? "eager" : "lazy"}
            decoding="async"
          />
          <span className="shot-zoom-badge" aria-hidden="true">
            <IconEye />
            <span>{t.home.zoomHint}</span>
          </span>
        </button>
        {caption ? <figcaption className="shot-caption">{caption}</figcaption> : null}
      </figure>

      {open ? (
        <div
          className="shot-lightbox"
          role="dialog"
          aria-modal="true"
          aria-label={alt}
          onClick={(e) => {
            if (e.target === e.currentTarget) setOpen(false);
          }}
        >
          <div className="shot-lightbox-dialog">
            <div className="shot-lightbox-bar">
              <span>{caption || alt}</span>
              <button
                type="button"
                className="shot-lightbox-close"
                onClick={() => setOpen(false)}
              >
                {t.home.closePreview}
              </button>
            </div>
            <img src={src} alt={alt} />
          </div>
        </div>
      ) : null}
    </>
  );
}

export interface SiteShellProps {
  currentPath: string;
  health: HealthInfo | null;
  user: UserRecord | null;
  theme: ThemeMode;
  onToggleTheme: () => void;
  navigate: (to: string, opts?: { replace?: boolean }) => void;
  children: ReactNode;
}

export function SiteShell({
  currentPath,
  health,
  user,
  theme,
  onToggleTheme,
  navigate,
  children,
}: SiteShellProps) {
  const { lang, setLang, t } = useI18n();

  const webConsoleUrl = resolveWebConsoleUrl(
    typeof window !== "undefined"
      ? window.location
      : { protocol: "https:", hostname: "localhost" },
  );

  const manageCtaLabel = health?.needsSetup
    ? t.home.ctaSetupServer
    : user
      ? t.home.ctaEnterConsole
      : t.home.ctaManage;

  const docsUrl =
    lang === "zh"
      ? `${GITHUB_REPO_URL}/blob/main/docs/deploy.zh-CN.md`
      : `${GITHUB_REPO_URL}/blob/main/docs/deploy.md`;

  const goInternal = (path: string) => (e: React.MouseEvent<HTMLAnchorElement>) => {
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return;
    e.preventDefault();
    navigate(path);
  };

  return (
    <div className="site-wrap">
      <div className="site-ambient" aria-hidden="true">
        <span className="site-orb site-orb-1" />
        <span className="site-orb site-orb-2" />
        <span className="site-orb site-orb-3" />
        <span className="site-orb site-orb-4" />
      </div>

      <header className="site-header-wrap">
        <div className="site-header-pill glass-surface">
          <a href="/" className="site-brand" onClick={goInternal("/")}>
            <img src="/icon.png" alt="Airhand Plus" className="site-brand-logo" />
            <span>{t.home.brandName}</span>
          </a>

          <nav className="site-nav" aria-label="Primary navigation">
            <a
              href="/"
              className={currentPath === "/" ? "site-nav-link active" : "site-nav-link"}
              onClick={goInternal("/")}
            >
              {t.home.navHome}
            </a>
            <a
              href="/features"
              className={currentPath === "/features" ? "site-nav-link active" : "site-nav-link"}
              onClick={goInternal("/features")}
            >
              {t.home.navFeatures}
            </a>
            <a
              href="/download"
              className={currentPath === "/download" ? "site-nav-link active" : "site-nav-link"}
              onClick={goInternal("/download")}
            >
              {t.home.navDownload}
            </a>
          </nav>

          <div className="site-actions">
            <a
              href={webConsoleUrl}
              target="_blank"
              rel="noreferrer noopener"
              className="site-btn site-btn-ghost site-btn-sm hide-mobile"
            >
              {t.home.navWebConsole}
            </a>
            <button
              type="button"
              className="site-icon-btn"
              onClick={() => setLang(lang === "zh" ? "en" : "zh")}
              aria-label={t.home.toggleLang}
              title={t.home.toggleLang}
            >
              {lang === "zh" ? "EN" : "中"}
            </button>
            <button
              type="button"
              className="site-icon-btn"
              onClick={onToggleTheme}
              aria-label={theme === "dark" ? t.home.toggleThemeLight : t.home.toggleThemeDark}
              title={theme === "dark" ? t.home.toggleThemeLight : t.home.toggleThemeDark}
            >
              {theme === "dark" ? <IconSun /> : <IconMoon />}
            </button>
            <a
              href="/manage"
              className="site-btn site-btn-primary site-btn-sm"
              onClick={goInternal("/manage")}
            >
              {manageCtaLabel}
            </a>
          </div>
        </div>
      </header>

      <main className="site-main">{children}</main>

      <footer className="site-footer">
        <div className="site-container site-footer-inner">
          <span>{t.home.footerCopy}</span>
          <div className="site-footer-links">
            <a href="/" className="site-footer-link" onClick={goInternal("/")}>
              {t.home.navHome}
            </a>
            <a href="/features" className="site-footer-link" onClick={goInternal("/features")}>
              {t.home.navFeatures}
            </a>
            <a href="/download" className="site-footer-link" onClick={goInternal("/download")}>
              {t.home.navDownload}
            </a>
            <a href="/manage" className="site-footer-link" onClick={goInternal("/manage")}>
              {manageCtaLabel}
            </a>
            <a href={docsUrl} target="_blank" rel="noreferrer noopener" className="site-footer-link">
              {t.home.footerDocs}
            </a>
            <a href={GITHUB_RELEASES_URL} target="_blank" rel="noreferrer noopener" className="site-footer-link">
              {t.home.footerReleases}
            </a>
            <a href={GITHUB_REPO_URL} target="_blank" rel="noreferrer noopener" className="site-footer-link">
              {t.home.footerGithub}
            </a>
          </div>
        </div>
      </footer>
    </div>
  );
}
