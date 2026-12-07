import { useMemo } from "react";
import { IconDownload, IconSecurity } from "../../components/Icons";
import { resolveWebConsoleUrl } from "../../lib/home";
import { useI18n } from "../../lib/i18n";
import { ShotFrame } from "./SiteShell";

export interface FeaturesPageProps {
  navigate: (to: string, opts?: { replace?: boolean }) => void;
}

export function FeaturesPage({ navigate }: FeaturesPageProps) {
  const { t } = useI18n();

  const webConsoleUrl = useMemo(
    () =>
      resolveWebConsoleUrl(
        typeof window !== "undefined"
          ? window.location
          : { protocol: "https:", hostname: "localhost" },
      ),
    [],
  );

  const bands = [
    {
      eyebrow: t.home.band1Eyebrow,
      title: t.home.band1Title,
      desc: t.home.band1Desc,
      bullets: [t.home.band1B1, t.home.band1B2, t.home.band1B3],
      src: "/screenshots/desktop-devices.webp",
      alt: t.home.tabDevices,
      caption: t.home.shotDevicesCaption,
      reverse: false,
      priority: true,
    },
    {
      eyebrow: t.home.band2Eyebrow,
      title: t.home.band2Title,
      desc: t.home.band2Desc,
      bullets: [t.home.band2B1, t.home.band2B2, t.home.band2B3],
      src: "/screenshots/desktop-assist.webp",
      alt: t.home.tabAssist,
      caption: t.home.shotAssistCaption,
      reverse: true,
      priority: false,
    },
    {
      eyebrow: t.home.band3Eyebrow,
      title: t.home.band3Title,
      desc: t.home.band3Desc,
      bullets: [t.home.band3B1, t.home.band3B2, t.home.band3B3],
      src: "/screenshots/desktop-settings.webp",
      alt: t.home.tabSettings,
      caption: t.home.shotSettingsCaption,
      reverse: false,
      priority: false,
    },
  ];

  const securityItems = [
    { title: t.home.sec1Title, desc: t.home.sec1Desc },
    { title: t.home.sec2Title, desc: t.home.sec2Desc },
    { title: t.home.sec3Title, desc: t.home.sec3Desc },
    { title: t.home.sec4Title, desc: t.home.sec4Desc },
  ];

  return (
    <>
      <section className="page-hero">
        <div className="site-container page-hero-inner">
          <div className="glass-eyebrow">
            <span className="glass-eyebrow-dot" aria-hidden="true" />
            <span>{t.home.navFeatures}</span>
          </div>
          <h1 className="page-hero-title">{t.home.featuresTitle}</h1>
          <p className="hero-subtitle">{t.home.featuresSubtitle}</p>
        </div>
      </section>

      <section className="site-section-tight">
        <div className="site-container feature-bands">
          {bands.map((band) => (
            <div
              key={band.src}
              className={band.reverse ? "feature-band reverse" : "feature-band"}
            >
              <div className="feature-band-copy">
                <span className="glass-eyebrow">{band.eyebrow}</span>
                <h2 className="feature-band-title">{band.title}</h2>
                <p className="card-copy">{band.desc}</p>
                <ul className="feature-bullets">
                  {band.bullets.map((b) => (
                    <li key={b}>
                      <span className="feature-bullet-dot" aria-hidden="true" />
                      <span>{b}</span>
                    </li>
                  ))}
                </ul>
              </div>
              <div className="feature-band-media">
                <ShotFrame
                  src={band.src}
                  alt={band.alt}
                  caption={band.caption}
                  priority={band.priority}
                />
              </div>
            </div>
          ))}
        </div>
      </section>

      <section className="site-section">
        <div className="site-container">
          <div className="section-head-centered">
            <h2 className="section-title">{t.home.securityTitle}</h2>
            <p className="section-subtitle">{t.home.securitySubtitle}</p>
          </div>

          <div className="cards-grid-2">
            {securityItems.map((item) => (
              <article key={item.title} className="glass-card glass-surface">
                <div className="glass-icon-box" aria-hidden="true">
                  <IconSecurity />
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
