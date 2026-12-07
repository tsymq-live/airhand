import { useMemo, useState } from "react";
import { IconActivity, IconDevices, IconDownload, IconSecurity } from "../../components/Icons";
import {
  detectVisitorPlatform,
  matchReleaseDownloads,
  resolveWebConsoleUrl,
  type DownloadLink,
  type PlatformId,
} from "../../lib/home";
import { useI18n } from "../../lib/i18n";
import type { HealthInfo, LatestReleaseInfo } from "../../lib/types";
import { GITHUB_RELEASES_URL, MacInstallGuide, ShotFrame } from "./SiteShell";

export interface SiteHomePageProps {
  health: HealthInfo | null;
  releaseInfo: LatestReleaseInfo | null;
  navigate: (to: string, opts?: { replace?: boolean }) => void;
}

type StageTab = "devices" | "assist" | "settings";

export function HomePage({ health, releaseInfo, navigate }: SiteHomePageProps) {
  const { t } = useI18n();
  const [stageTab, setStageTab] = useState<StageTab>("devices");

  const visitorOs = useMemo<PlatformId>(() => {
    if (typeof navigator === "undefined") return "windows";
    return detectVisitorPlatform(
      navigator.userAgent || "",
      navigator.platform || "",
      navigator.maxTouchPoints || 0,
    );
  }, []);
  const [showMacGuide, setShowMacGuide] = useState(() => visitorOs === "macos");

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

  const primaryOsMeta = useMemo<{ label: string; link: DownloadLink | null }>(() => {
    switch (visitorOs) {
      case "windows":
        return { label: "Windows", link: matched.windowsSetup };
      case "macos":
        return { label: "macOS", link: matched.macArm.direct ? matched.macArm : matched.macX64 };
      case "linux":
        return { label: "Linux", link: matched.linuxX64.direct ? matched.linuxX64 : matched.linuxArm64 };
      case "android":
        return { label: "Android", link: matched.androidApk };
      case "ios":
        return { label: "iOS", link: matched.iosIpa };
      default:
        return { label: "Web", link: null };
    }
  }, [visitorOs, matched]);

  const versionBadge = releaseInfo?.tagName || (health?.version ? `v${health.version}` : "latest");
  const primaryHref = primaryOsMeta.link?.direct ? primaryOsMeta.link.url : null;

  const activeShot =
    stageTab === "devices"
      ? {
          src: "/screenshots/desktop-devices.webp",
          alt: t.home.tabDevices,
          caption: t.home.shotDevicesCaption,
        }
      : stageTab === "assist"
        ? {
            src: "/screenshots/desktop-assist.webp",
            alt: t.home.tabAssist,
            caption: t.home.shotAssistCaption,
          }
        : {
            src: "/screenshots/desktop-settings.webp",
            alt: t.home.tabSettings,
            caption: t.home.shotSettingsCaption,
          };

  const highlights = [
    { icon: <IconActivity />, title: t.home.hl1Title, desc: t.home.hl1Desc },
    { icon: <IconDevices />, title: t.home.hl2Title, desc: t.home.hl2Desc },
    { icon: <IconSecurity />, title: t.home.hl3Title, desc: t.home.hl3Desc },
  ];

  return (
    <>
      <section className="site-hero">
        <div className="site-container hero-center">
          <div className="glass-eyebrow">
            <span className="glass-eyebrow-dot" aria-hidden="true" />
            <span>{t.home.heroEyebrow}</span>
            <span>·</span>
            <span className="mono">{versionBadge}</span>
          </div>

          <h1 className="hero-title">{t.home.heroTitle}</h1>
          <p className="hero-subtitle">{t.home.heroSubtitle}</p>

          <div className="hero-actions">
            {primaryHref ? (
              <a
                href={primaryHref}
                target="_blank"
                rel="noreferrer noopener"
                className="site-btn site-btn-primary"
              >
                <IconDownload />
                <span>{t.home.heroDownloadFor.replace("{os}", primaryOsMeta.label)}</span>
              </a>
            ) : (
              <button
                type="button"
                className="site-btn site-btn-primary"
                onClick={() => navigate("/download")}
              >
                <IconDownload />
                <span>{t.home.heroDownloadNow}</span>
              </button>
            )}

            <button
              type="button"
              className="site-btn site-btn-glass"
              onClick={() => navigate("/features")}
            >
              {t.home.heroExploreFeatures}
            </button>
          </div>

          <div className="hero-subline">
            <button
              type="button"
              className="hero-inline-link"
              onClick={() => navigate("/download")}
            >
              {t.home.heroDownloadAll}
            </button>
            <span aria-hidden="true">·</span>
            <a
              href={webConsoleUrl}
              target="_blank"
              rel="noreferrer noopener"
              className="hero-inline-link"
            >
              {t.home.heroWebCta}
            </a>
            <span aria-hidden="true">·</span>
            <button
              type="button"
              className="hero-inline-link"
              aria-expanded={showMacGuide}
              onClick={() => setShowMacGuide((v) => !v)}
            >
              {t.home.macGuideToggle}
            </button>
          </div>

          {showMacGuide ? <MacInstallGuide compact /> : null}
        </div>
      </section>

      <section className="stage-section">
        <div className="site-container">
          <div className="stage-controls">
            <div className="glass-segmented" role="tablist" aria-label={t.home.stageTitle}>
              <button
                type="button"
                role="tab"
                aria-selected={stageTab === "devices"}
                className={stageTab === "devices" ? "glass-seg-btn active" : "glass-seg-btn"}
                onClick={() => setStageTab("devices")}
              >
                {t.home.tabDevices}
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={stageTab === "assist"}
                className={stageTab === "assist" ? "glass-seg-btn active" : "glass-seg-btn"}
                onClick={() => setStageTab("assist")}
              >
                {t.home.tabAssist}
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={stageTab === "settings"}
                className={stageTab === "settings" ? "glass-seg-btn active" : "glass-seg-btn"}
                onClick={() => setStageTab("settings")}
              >
                {t.home.tabSettings}
              </button>
            </div>
          </div>

          <div className="stage-frame-wrap">
            <ShotFrame
              src={activeShot.src}
              alt={activeShot.alt}
              caption={activeShot.caption}
              priority
            />
          </div>
        </div>
      </section>

      <section className="site-section-tight">
        <div className="site-container">
          <div className="metrics-bar glass-surface">
            <div className="metric-cell">
              <span className="metric-val">{t.home.specFps}</span>
              <span className="metric-label">{t.home.specFpsLabel}</span>
            </div>
            <div className="metric-cell">
              <span className="metric-val">{t.home.specTransport}</span>
              <span className="metric-label">{t.home.specTransportLabel}</span>
            </div>
            <div className="metric-cell">
              <span className="metric-val">{t.home.specSecurity}</span>
              <span className="metric-label">{t.home.specSecurityLabel}</span>
            </div>
            <div className="metric-cell">
              <span className="metric-val">{t.home.specPlatforms}</span>
              <span className="metric-label">{t.home.specPlatformsLabel}</span>
            </div>
          </div>
        </div>
      </section>

      <section className="site-section">
        <div className="site-container">
          <div className="section-head">
            <div>
              <div className="glass-eyebrow" style={{ marginBottom: "12px" }}>
                <span>{t.home.highlightsEyebrow}</span>
              </div>
              <h2 className="section-title">{t.home.highlightsTitle}</h2>
            </div>
            <button
              type="button"
              className="hero-inline-link"
              onClick={() => navigate("/features")}
            >
              {t.home.highlightsMoreLink}
            </button>
          </div>

          <div className="cards-grid-3">
            {highlights.map((item) => (
              <article key={item.title} className="glass-card glass-surface">
                <div className="glass-icon-box" aria-hidden="true">
                  {item.icon}
                </div>
                <h3 className="card-heading">{item.title}</h3>
                <p className="card-copy">{item.desc}</p>
              </article>
            ))}
          </div>
        </div>
      </section>

      <section className="site-section">
        <div className="site-container">
          <div className="cta-band glass-surface">
            <div className="cta-band-copy">
              <h2 className="section-title">{t.home.homeCtaTitle}</h2>
              <p className="section-subtitle">{t.home.homeCtaSubtitle}</p>
            </div>
            <div className="cta-band-actions">
              <button
                type="button"
                className="site-btn site-btn-primary"
                onClick={() => navigate("/download")}
              >
                <IconDownload />
                <span>{t.home.homeCtaDownload}</span>
              </button>
              <a
                href={webConsoleUrl}
                target="_blank"
                rel="noreferrer noopener"
                className="site-btn site-btn-glass"
              >
                {t.home.homeCtaWeb}
              </a>
            </div>
          </div>
        </div>
      </section>
    </>
  );
}
