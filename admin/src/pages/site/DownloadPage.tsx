import { useMemo, type ReactNode } from "react";
import { IconDownload, IconGlobe } from "../../components/Icons";
import { formatBytes } from "../../lib/format";
import {
  detectVisitorPlatform,
  formatPublishedDate,
  matchReleaseDownloads,
  resolveWebConsoleUrl,
  type DownloadLink,
  type PlatformId,
} from "../../lib/home";
import { useI18n } from "../../lib/i18n";
import type { HealthInfo, LatestReleaseInfo } from "../../lib/types";
import {
  DownloadAction,
  GITHUB_RELEASES_URL,
  IconAndroid,
  IconApple,
  IconLinux,
  IconMobile,
  IconWindows,
  MacInstallGuide,
} from "./SiteShell";

export interface DownloadPageProps {
  health: HealthInfo | null;
  releaseInfo: LatestReleaseInfo | null;
}

export function DownloadPage({ health, releaseInfo }: DownloadPageProps) {
  const { lang, t } = useI18n();

  const visitorOs = useMemo<PlatformId>(() => {
    if (typeof navigator === "undefined") return "windows";
    return detectVisitorPlatform(
      navigator.userAgent || "",
      navigator.platform || "",
      navigator.maxTouchPoints || 0,
    );
  }, []);

  const webConsoleUrl = useMemo(
    () =>
      resolveWebConsoleUrl(
        typeof window !== "undefined"
          ? window.location
          : { protocol: "https:", hostname: "localhost" },
      ),
    [],
  );

  const fallbackReleases = releaseInfo?.releaseUrl || GITHUB_RELEASES_URL;
  const matched = useMemo(
    () => matchReleaseDownloads(releaseInfo?.assets ?? [], fallbackReleases),
    [releaseInfo, fallbackReleases],
  );

  const versionBadge = releaseInfo?.tagName || (health?.version ? `v${health.version}` : "latest");
  const publishedDate = useMemo(
    () => formatPublishedDate(releaseInfo?.publishedAt, lang),
    [releaseInfo?.publishedAt, lang],
  );

  const primaryOs = useMemo<{
    label: string;
    icon: ReactNode;
    link: DownloadLink | null;
  }>(() => {
    switch (visitorOs) {
      case "windows":
        return { label: "Windows", icon: <IconWindows />, link: matched.windowsSetup };
      case "macos":
        return { label: "macOS", icon: <IconApple />, link: matched.macArm.direct ? matched.macArm : matched.macX64 };
      case "linux":
        return { label: "Linux", icon: <IconLinux />, link: matched.linuxX64.direct ? matched.linuxX64 : matched.linuxArm64 };
      case "android":
        return { label: "Android", icon: <IconAndroid />, link: matched.androidApk };
      case "ios":
        return { label: "iOS / iPadOS", icon: <IconMobile />, link: matched.iosIpa };
      default:
        return { label: t.home.webCardTitle, icon: <IconGlobe />, link: null };
    }
  }, [visitorOs, matched, t.home.webCardTitle]);

  const platformCards: Array<{
    id: PlatformId;
    title: string;
    role: string;
    desc: string;
    icon: ReactNode;
    note?: ReactNode;
    actions: ReactNode;
  }> = [
    {
      id: "windows",
      title: t.home.winCardTitle,
      role: t.home.roleDesktop,
      desc: t.home.winCardDesc,
      icon: <IconWindows />,
      actions: <DownloadAction label={t.home.winSetupBtn} link={matched.windowsSetup} primary />,
    },
    {
      id: "macos",
      title: t.home.macCardTitle,
      role: t.home.roleDesktop,
      desc: t.home.macCardDesc,
      icon: <IconApple />,
      note: (
        <a
          href="#macos-install-guide"
          className="mac-card-note"
          onClick={(e) => {
            e.preventDefault();
            document.getElementById("macos-install-guide")?.scrollIntoView({ behavior: "smooth" });
          }}
        >
          {t.home.macCardGuideLink}
        </a>
      ),
      actions: (
        <>
          <DownloadAction label={t.home.macArmBtn} link={matched.macArm} primary />
          <DownloadAction label={t.home.macX64Btn} link={matched.macX64} />
        </>
      ),
    },
    {
      id: "linux",
      title: t.home.linuxCardTitle,
      role: t.home.roleDesktop,
      desc: t.home.linuxCardDesc,
      icon: <IconLinux />,
      actions: (
        <>
          <DownloadAction label={t.home.linuxX64Btn} link={matched.linuxX64} primary />
          <DownloadAction label={t.home.linuxArm64Btn} link={matched.linuxArm64} />
        </>
      ),
    },
    {
      id: "android",
      title: t.home.androidCardTitle,
      role: t.home.roleMobileFull,
      desc: t.home.androidCardDesc,
      icon: <IconAndroid />,
      actions: <DownloadAction label={t.home.androidApkBtn} link={matched.androidApk} primary />,
    },
    {
      id: "ios",
      title: t.home.iosCardTitle,
      role: t.home.roleIos,
      desc: t.home.iosCardDesc,
      icon: <IconMobile />,
      actions: <DownloadAction label={t.home.iosIpaBtn} link={matched.iosIpa} primary />,
    },
    {
      id: "web",
      title: t.home.webCardTitle,
      role: t.home.roleWeb,
      desc: t.home.webCardDesc,
      icon: <IconGlobe />,
      actions: (
        <a
          className="dl-action-btn primary"
          href={webConsoleUrl}
          target="_blank"
          rel="noreferrer noopener"
        >
          <span style={{ display: "inline-flex", alignItems: "center", gap: "8px" }}>
            <IconGlobe />
            <span>{t.home.webOpenBtn}</span>
          </span>
        </a>
      ),
    },
  ];

  const quickSteps = [
    { num: "01", title: t.home.step1Title, desc: t.home.step1Desc },
    { num: "02", title: t.home.step2Title, desc: t.home.step2Desc },
    { num: "03", title: t.home.step3Title, desc: t.home.step3Desc },
  ];

  return (
    <>
      <section className="page-hero">
        <div className="site-container page-hero-inner">
          <div className="glass-eyebrow">
            <span className="glass-eyebrow-dot" aria-hidden="true" />
            <span>{t.home.latestVersionLabel}</span>
            <span>·</span>
            <span className="mono">{versionBadge}</span>
          </div>
          <h1 className="page-hero-title">{t.home.downloadTitle}</h1>
          <p className="hero-subtitle">{t.home.downloadSubtitle}</p>
        </div>
      </section>

      <section className="site-section-tight">
        <div className="site-container">
          <div className="dl-hero-banner glass-surface">
            <div className="dl-banner-info">
              <div className="glass-icon-box" aria-hidden="true">
                {primaryOs.icon}
              </div>
              <div className="dl-banner-meta">
                <div className="dl-meta-pills">
                  <span className="dl-tag-pill">{t.home.recommendedBadge}</span>
                  <span className="dl-tag-pill mono">{versionBadge}</span>
                  {publishedDate ? (
                    <span className="dl-date-text">
                      {t.home.publishedLabel}: {publishedDate}
                    </span>
                  ) : null}
                </div>
                <div className="card-heading">{primaryOs.label}</div>
              </div>
            </div>

            <div className="dl-banner-actions">
              {primaryOs.link ? (
                <a
                  href={primaryOs.link.url}
                  target="_blank"
                  rel="noreferrer noopener"
                  className="site-btn site-btn-primary"
                >
                  <IconDownload />
                  <span>{t.home.heroDownloadFor.replace("{os}", primaryOs.label)}</span>
                  {primaryOs.link.size ? (
                    <span className="dl-size">{formatBytes(primaryOs.link.size)}</span>
                  ) : null}
                </a>
              ) : (
                <a
                  href={webConsoleUrl}
                  target="_blank"
                  rel="noreferrer noopener"
                  className="site-btn site-btn-primary"
                >
                  <IconGlobe />
                  <span>{t.home.webOpenBtn}</span>
                </a>
              )}
            </div>
          </div>

          {visitorOs === "macos" ? (
            <div style={{ marginBottom: "24px" }}>
              <MacInstallGuide id="macos-install-guide" />
            </div>
          ) : null}

          <div className="cards-grid-3">
            {platformCards.map((card) => {
              const recommended = visitorOs === card.id;
              return (
                <article
                  key={card.id}
                  className={
                    recommended
                      ? "glass-card glass-surface glass-card-highlight"
                      : "glass-card glass-surface"
                  }
                >
                  <div className="dl-card-head">
                    <div className="dl-card-head-left">
                      <span className="glass-icon-box" aria-hidden="true">
                        {card.icon}
                      </span>
                      <div>
                        <h2 className="card-heading">{card.title}</h2>
                        <div className="dl-card-sub">{card.role}</div>
                      </div>
                    </div>
                    {recommended ? <span className="dl-rec-tag">{t.home.recommendedBadge}</span> : null}
                  </div>
                  <p className="card-copy">{card.desc}</p>
                  {card.note}
                  <div className="dl-links">{card.actions}</div>
                </article>
              );
            })}
          </div>

          {visitorOs !== "macos" ? (
            <div style={{ marginTop: "24px" }}>
              <MacInstallGuide id="macos-install-guide" />
            </div>
          ) : null}
        </div>
      </section>

      <section className="site-section">
        <div className="site-container">
          <div className="section-head-centered">
            <h2 className="section-title">{t.home.quickStartTitle}</h2>
            <p className="section-subtitle">{t.home.quickStartSubtitle}</p>
          </div>

          <div className="cards-grid-3">
            {quickSteps.map((step) => (
              <article key={step.num} className="glass-card glass-surface">
                <div className="glass-icon-box step-num-badge" aria-hidden="true">
                  {step.num}
                </div>
                <h3 className="card-heading">{step.title}</h3>
                <p className="card-copy">{step.desc}</p>
              </article>
            ))}
          </div>
        </div>
      </section>
    </>
  );
}
