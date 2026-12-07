import { useMemo, useState, type ReactNode } from "react";
import { IconCopy, IconDownload, IconGlobe } from "../../components/Icons";
import { useToast } from "../../components/Toast";
import { copyText, formatBytes } from "../../lib/format";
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
} from "./SiteShell";

export interface DownloadPageProps {
  health: HealthInfo | null;
  releaseInfo: LatestReleaseInfo | null;
}

const SERVER_COMPOSE = `services:
  airhand-plus-server:
    image: ghcr.io/tsymq-live/airhand-plus-server:latest
    restart: unless-stopped
    ports:
      - "4433:4433/udp"
      - "8091:8091"
    volumes:
      - ./data:/data`;

const SERVER_DOCKER_RUN = `docker run -d --name airhand-plus-server --restart unless-stopped \\
  -p 4433:4433/udp \\
  -p 8091:8091 \\
  -v airhand-plus-data:/data \\
  ghcr.io/tsymq-live/airhand-plus-server:latest`;

const WEB_COMPOSE = `services:
  airhand-plus-web:
    image: ghcr.io/tsymq-live/airhand-plus-web:latest
    restart: unless-stopped
    ports:
      - "8090:8090"`;

const WEB_DOCKER_RUN = `docker run -d --name airhand-plus-web --restart unless-stopped \\
  -p 8090:8090 \\
  ghcr.io/tsymq-live/airhand-plus-web:latest`;

export function DownloadPage({ health, releaseInfo }: DownloadPageProps) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const [deployTab, setDeployTab] = useState<"server" | "web">("server");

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

  const handleCopy = async (text: string) => {
    const ok = await copyText(text);
    toast(ok ? t.home.deployCopied : t.common.copyFailed, ok ? "good" : "danger");
  };

  const composeText = deployTab === "server" ? SERVER_COMPOSE : WEB_COMPOSE;
  const runText = deployTab === "server" ? SERVER_DOCKER_RUN : WEB_DOCKER_RUN;

  const platformCards: Array<{
    id: PlatformId;
    title: string;
    role: string;
    desc: string;
    icon: ReactNode;
    actions: ReactNode;
  }> = [
    {
      id: "windows",
      title: t.home.winCardTitle,
      role: t.home.hostAndController,
      desc: t.home.winCardDesc,
      icon: <IconWindows />,
      actions: <DownloadAction label={t.home.winSetupBtn} link={matched.windowsSetup} primary />,
    },
    {
      id: "macos",
      title: t.home.macCardTitle,
      role: t.home.hostAndController,
      desc: t.home.macCardDesc,
      icon: <IconApple />,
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
      role: t.home.hostAndController,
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
      role: t.home.controllerOnly,
      desc: t.home.androidCardDesc,
      icon: <IconAndroid />,
      actions: <DownloadAction label={t.home.androidApkBtn} link={matched.androidApk} primary />,
    },
    {
      id: "ios",
      title: t.home.iosCardTitle,
      role: t.home.hostBroadcastController,
      desc: t.home.iosCardDesc,
      icon: <IconMobile />,
      actions: <DownloadAction label={t.home.iosIpaBtn} link={matched.iosIpa} primary />,
    },
    {
      id: "web",
      title: t.home.webCardTitle,
      role: t.home.controllerOnly,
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
              <a
                href={fallbackReleases}
                target="_blank"
                rel="noreferrer noopener"
                className="site-btn site-btn-glass"
              >
                {t.home.allReleasesBtn}
              </a>
            </div>
          </div>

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
                  <div className="dl-links">{card.actions}</div>
                </article>
              );
            })}
          </div>
        </div>
      </section>

      <section className="site-section">
        <div className="site-container">
          <div className="server-bin-card glass-surface">
            <div className="section-head" style={{ marginBottom: 0 }}>
              <div>
                <h2 className="section-title" style={{ fontSize: "clamp(1.25rem, 2.2vw, 1.6rem)" }}>
                  {t.home.serverBinariesTitle}
                </h2>
                <p className="card-copy" style={{ marginTop: "6px" }}>
                  {t.home.serverBinariesSubtitle}
                </p>
              </div>
              <span className="dl-tag-pill mono">{versionBadge}</span>
            </div>

            <div className="server-bin-grid">
              <DownloadAction label={t.home.serverLinuxX64Btn} link={matched.serverLinuxX64} primary />
              <DownloadAction label={t.home.serverLinuxArm64Btn} link={matched.serverLinuxArm64} />
              <DownloadAction label={t.home.serverWinX64Btn} link={matched.serverWinX64} />
              <DownloadAction label={t.home.checksumsBtn} link={matched.checksums} />
            </div>
          </div>
        </div>
      </section>

      <section className="site-section">
        <div className="site-container">
          <div className="section-head">
            <div>
              <h2 className="section-title">{t.home.deployTitle}</h2>
              <p className="section-subtitle" style={{ marginTop: "8px" }}>
                {t.home.deploySubtitle}
              </p>
            </div>
            <div className="glass-segmented" role="tablist" aria-label={t.home.deployTitle}>
              <button
                type="button"
                role="tab"
                aria-selected={deployTab === "server"}
                className={deployTab === "server" ? "glass-seg-btn active" : "glass-seg-btn"}
                onClick={() => setDeployTab("server")}
              >
                {t.home.deployTabServer}
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={deployTab === "web"}
                className={deployTab === "web" ? "glass-seg-btn active" : "glass-seg-btn"}
                onClick={() => setDeployTab("web")}
              >
                {t.home.deployTabWeb}
              </button>
            </div>
          </div>

          <div className="deploy-grid">
            <div className="deploy-code-card glass-surface">
              <div className="deploy-code-head">
                <span className="deploy-code-label">{t.home.deployComposeLabel}</span>
                <button
                  type="button"
                  className="site-btn site-btn-glass site-btn-sm"
                  onClick={() => void handleCopy(composeText)}
                >
                  <IconCopy />
                  <span>{t.common.copy}</span>
                </button>
              </div>
              <pre className="deploy-pre">{composeText}</pre>
            </div>

            <div className="deploy-code-card glass-surface">
              <div className="deploy-code-head">
                <span className="deploy-code-label">{t.home.deployRunLabel}</span>
                <button
                  type="button"
                  className="site-btn site-btn-glass site-btn-sm"
                  onClick={() => void handleCopy(runText)}
                >
                  <IconCopy />
                  <span>{t.common.copy}</span>
                </button>
              </div>
              <pre className="deploy-pre">{runText}</pre>
            </div>
          </div>
        </div>
      </section>
    </>
  );
}
