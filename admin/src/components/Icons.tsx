import type { ReactNode, SVGProps } from "react";
import { resolveDeviceIcon, type DeviceForm, type OsBrand } from "../lib/device-icon";

type IconProps = SVGProps<SVGSVGElement>;
type BrandProps = IconProps & { size?: number };

const mk =
  (body: ReactNode) =>
  ({ width = 16, height = 16, ...rest }: IconProps) => (
    <svg
      width={width}
      height={height}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.9"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      {...rest}
    >
      {body}
    </svg>
  );

export const IconOverview = mk(
  <>
    <rect x="3" y="3" width="7" height="9" rx="1.5" />
    <rect x="14" y="3" width="7" height="5" rx="1.5" />
    <rect x="14" y="12" width="7" height="9" rx="1.5" />
    <rect x="3" y="16" width="7" height="5" rx="1.5" />
  </>
);
export const IconUsers = mk(
  <>
    <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
    <circle cx="9" cy="7" r="4" />
    <path d="M22 21v-2a4 4 0 0 0-3-3.87" />
    <path d="M16 3.13a4 4 0 0 1 0 7.75" />
  </>
);
export const IconTicket = mk(
  <>
    <path d="M2 9a3 3 0 0 1 0 6v2a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-2a3 3 0 0 1 0-6V7a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2Z" />
    <path d="M13 5v2M13 17v2M13 11v2" />
  </>
);
export const IconDevices = mk(
  <>
    <rect x="2" y="4" width="20" height="14" rx="2" />
    <path d="M8 21h8M12 18v3" />
  </>
);
export const IconSessions = mk(
  <>
    <path d="M4.9 19.1C1 15.2 1 8.8 4.9 4.9M7.8 16.2c-2.3-2.3-2.3-6.1 0-8.5" />
    <circle cx="12" cy="12" r="2" />
    <path d="M16.2 7.8c2.3 2.3 2.3 6.1 0 8.5M19.1 4.9C23 8.8 23 15.1 19.1 19" />
  </>
);
export const IconSettings = mk(
  <path d="M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M2 14h4M10 8h4M18 16h4" />
);
export const IconLogs = mk(
  <>
    <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
    <path d="M14 2v6h6M8 13h8M8 17h6M8 9h2" />
  </>
);
export const IconSecurity = mk(
  <>
    <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" />
    <path d="m9 12 2 2 4-4" />
  </>
);
export const IconHistory = mk(
  <>
    <path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8" />
    <path d="M3 3v5h5M12 7v5l4 2" />
  </>
);
export const IconCopy = mk(
  <>
    <rect width="14" height="14" x="8" y="8" rx="2" />
    <path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" />
  </>
);
export const IconPlus = mk(<path d="M5 12h14M12 5v14" />);
export const IconTrash = mk(
  <path d="M3 6h18M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2" />
);
export const IconEdit = mk(
  <path d="M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5ZM15 5l4 4" />
);
export const IconRefresh = mk(
  <path d="M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5M3 12a9 9 0 0 0 9 9 9.75 9.75 0 0 0 6.74-2.74L21 16M16 16h5v5" />
);
export const IconSearch = mk(
  <>
    <circle cx="11" cy="11" r="8" />
    <path d="m21 21-4.3-4.3" />
  </>
);
export const IconSun = mk(
  <>
    <circle cx="12" cy="12" r="4" />
    <path d="M12 2v2M12 20v2m-7.07-15.07 1.41 1.41m11.32 11.32 1.41 1.41M2 12h2M20 12h2m-15.66 5.66-1.41 1.41M19.07 4.93l-1.41 1.41" />
  </>
);
export const IconMoon = mk(<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" />);
export const IconGlobe = mk(
  <>
    <circle cx="12" cy="12" r="10" />
    <path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20M2 12h20" />
  </>
);
export const IconLogout = mk(
  <>
    <path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4" />
    <polyline points="16 17 21 12 16 7" />
    <line x1="21" x2="9" y1="12" y2="12" />
  </>
);
export const IconMenu = mk(<path d="M4 12h16M4 6h16M4 18h16" />);
export const IconClose = mk(<path d="M18 6 6 18M6 6l12 12" />);
export const IconFolder = mk(
  <path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z" />
);
export const IconUnlink = mk(
  <path d="m18.84 12.25 1.72-1.71h-.02a5.004 5.004 0 0 0-.12-7.07 5.006 5.006 0 0 0-6.95 0l-1.72 1.71M5.17 11.75l-1.71 1.71a5.004 5.004 0 0 0 .12 7.07 5.006 5.006 0 0 0 6.95 0l1.71-1.71M8 2v3M2 8h3M16 19v3M19 16h3" />
);
export const IconDownload = mk(
  <>
    <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
    <polyline points="7 10 12 15 17 10" />
    <line x1="12" y1="15" x2="12" y2="3" />
  </>
);
export const IconPower = mk(
  <>
    <path d="M18.36 6.64a9 9 0 1 1-12.73 0" />
    <line x1="12" y1="2" x2="12" y2="12" />
  </>
);
export const IconDatabase = mk(
  <>
    <ellipse cx="12" cy="5" rx="9" ry="3" />
    <path d="M3 5v14c0 1.66 4.03 3 9 3s9-1.34 9-3V5M3 12c0 1.66 4.03 3 9 3s9-1.34 9-3" />
  </>
);
export const IconChevronLeft = mk(<polyline points="15 18 9 12 15 6" />);
export const IconChevronRight = mk(<polyline points="9 18 15 12 9 6" />);
export const IconEye = mk(
  <>
    <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8Z" />
    <circle cx="12" cy="12" r="3" />
  </>
);
export const IconNodes = mk(
  <>
    <rect x="2" y="3" width="8" height="6" rx="1.5" />
    <rect x="14" y="3" width="8" height="6" rx="1.5" />
    <rect x="8" y="15" width="8" height="6" rx="1.5" />
    <path d="M6 9v3a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V9M12 14v1" />
  </>
);
export const IconMail = mk(
  <>
    <rect x="2" y="4" width="20" height="16" rx="2" />
    <path d="m22 7-8.97 5.7a1.94 1.94 0 0 1-2.06 0L2 7" />
  </>
);
export const IconSend = mk(<path d="m22 2-7 20-4-9-9-4ZM22 2 11 13" />);
export const IconActivity = mk(<path d="M22 12h-4l-3 9L9 3l-3 9H2" />);
export const IconPlan = mk(
  <>
    <path d="M12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2Z" />
  </>
);
export const IconArrowUp = mk(<path d="m18 15-6-6-6 6" />);
export const IconArrowDown = mk(<path d="m6 9 6 6 6-6" />);

export function IconGoogle({ size = 16, ...rest }: BrandProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" {...rest}>
      <path fill="#4285F4" d="M23.49 12.27c0-.79-.07-1.54-.19-2.27H12v4.51h6.47a5.54 5.54 0 0 1-2.4 3.63v3.02h3.88c2.27-2.09 3.54-5.17 3.54-8.89Z" />
      <path fill="#34A853" d="M12 24c3.24 0 5.95-1.07 7.93-2.91l-3.88-3.02c-1.07.72-2.45 1.15-4.05 1.15-3.12 0-5.76-2.11-6.7-4.95H1.29v3.11A12 12 0 0 0 12 24Z" />
      <path fill="#FBBC05" d="M5.3 14.27a7.17 7.17 0 0 1 0-4.54V6.62H1.29a12 12 0 0 0 0 10.76l4.01-3.11Z" />
      <path fill="#EA4335" d="M12 4.78c1.76 0 3.34.61 4.58 1.8l3.44-3.44C17.94 1.19 15.23 0 12 0A12 12 0 0 0 1.29 6.62L5.3 9.73c.94-2.84 3.58-4.95 6.7-4.95Z" />
    </svg>
  );
}

export function IconGitHub({ size = 16, ...rest }: BrandProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" {...rest}>
      <path d="M12 .5C5.65.5.5 5.65.5 12c0 5.08 3.29 9.39 7.86 10.91.58.11.79-.25.79-.55v-2.15c-3.2.7-3.87-1.36-3.87-1.36-.52-1.33-1.28-1.68-1.28-1.68-1.04-.71.08-.7.08-.7 1.16.08 1.77 1.19 1.77 1.19 1.03 1.76 2.69 1.25 3.35.96.1-.74.4-1.25.73-1.54-2.55-.29-5.24-1.28-5.24-5.69 0-1.26.45-2.29 1.19-3.1-.12-.29-.52-1.46.11-3.05 0 0 .97-.31 3.17 1.18a11 11 0 0 1 5.78 0c2.2-1.49 3.17-1.18 3.17-1.18.63 1.59.23 2.76.11 3.05.74.81 1.19 1.84 1.19 3.1 0 4.42-2.7 5.4-5.27 5.68.41.36.79 1.07.79 2.15v3.19c0 .31.21.67.8.55A11.51 11.51 0 0 0 23.5 12C23.5 5.65 18.35.5 12 .5Z" />
    </svg>
  );
}

export const IconMessageSquare = mk(
  <>
    <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
  </>
);

export const IconImage = mk(
  <>
    <rect x="3" y="3" width="18" height="18" rx="2" />
    <circle cx="8.5" cy="8.5" r="1.5" />
    <path d="m21 15-5-5L5 21" />
  </>
);

export function IconWeChat({ size = 16, ...rest }: BrandProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" {...rest}>
      <path fill="#07C160" d="M9.5 3C5.36 3 2 5.83 2 9.32c0 1.98 1.08 3.74 2.78 4.91l-.71 2.14 2.47-1.24c.93.26 1.92.41 2.96.41.29 0 .58-.02.86-.04A6.14 6.14 0 0 1 10 13.7c0-3.22 3.13-5.84 7-5.84.29 0 .57.02.85.05C17.16 5.1 13.68 3 9.5 3Zm-2.6 4.8a.95.95 0 1 1 0-1.9.95.95 0 0 1 0 1.9Zm5.2 0a.95.95 0 1 1 0-1.9.95.95 0 0 1 0 1.9Z" />
      <path fill="#07C160" d="M17 9.1c-3.31 0-6 2.25-6 5.03 0 2.78 2.69 5.03 6 5.03.75 0 1.48-.12 2.15-.33l1.95.98-.55-1.69C22.02 17.17 23 15.74 23 14.13c0-2.78-2.69-5.03-6-5.03Zm-2 3.95a.8.8 0 1 1 0-1.6.8.8 0 0 1 0 1.6Zm4 0a.8.8 0 1 1 0-1.6.8.8 0 0 1 0 1.6Z" />
    </svg>
  );
}

const BADGE_BG: Record<Exclude<OsBrand, "none">, string> = {
  windows: "#0078D4",
  apple: "#1F2937",
  android: "#29B45F",
  ubuntu: "#E95420",
  linux: "#FCD34D",
  harmony: "#0A59F7",
};

function DeviceFormGlyph({ form }: { form: DeviceForm }) {
  const fg = "var(--device-icon-fg, #3c454e)";
  const screen = "var(--device-icon-screen, #ffffff)";
  switch (form) {
    case "laptop":
      return (
        <>
          <rect x="7.5" y="8.5" width="15" height="10" rx="1.6" fill={screen} stroke={fg} strokeWidth="1.7" />
          <path d="M5.5 21h19" stroke={fg} strokeWidth="1.9" strokeLinecap="round" />
        </>
      );
    case "phone":
      return (
        <>
          <rect x="10" y="6" width="10" height="18" rx="2.4" fill={screen} stroke={fg} strokeWidth="1.7" />
          <path d="M13.5 8.6h3M13.5 21.4h3" stroke={fg} strokeWidth="1.3" strokeLinecap="round" />
        </>
      );
    case "tablet":
      return (
        <>
          <rect x="7.2" y="7" width="15.6" height="16" rx="2.2" fill={screen} stroke={fg} strokeWidth="1.7" />
          <circle cx="15" cy="9.4" r="0.7" fill={fg} />
          <path d="M13 20.6h4" stroke={fg} strokeWidth="1.2" strokeLinecap="round" />
        </>
      );
    case "tv":
      return (
        <>
          <rect x="5.8" y="8" width="18.4" height="11.5" rx="1.8" fill={screen} stroke={fg} strokeWidth="1.7" />
          <path d="M11.5 19.5l-2 2.8M18.5 19.5l2 2.8" stroke={fg} strokeWidth="1.6" strokeLinecap="round" />
        </>
      );
    case "server":
      return (
        <>
          <rect x="6.8" y="7.5" width="16.4" height="6.2" rx="1.6" fill={screen} stroke={fg} strokeWidth="1.6" />
          <rect x="6.8" y="16.3" width="16.4" height="6.2" rx="1.6" fill={screen} stroke={fg} strokeWidth="1.6" />
          <circle cx="9.8" cy="10.6" r="0.9" fill={fg} />
          <circle cx="9.8" cy="19.4" r="0.9" fill={fg} />
          <path d="M13.2 10.6h7M13.2 19.4h7" stroke={fg} strokeWidth="1.5" strokeLinecap="round" />
        </>
      );
    default:
      return (
        <>
          <rect x="6.5" y="7.5" width="17" height="11.5" rx="2" fill={screen} stroke={fg} strokeWidth="1.7" />
          <path d="M15 19v3M11 22h8" stroke={fg} strokeWidth="1.7" strokeLinecap="round" />
        </>
      );
  }
}

function OsBrandGlyph({ brand }: { brand: Exclude<OsBrand, "none"> }) {
  switch (brand) {
    case "windows":
      return (
        <path
          fill="#ffffff"
          d="M-3.5 -3.3l3.2-.45v3.35h-3.2V-3.3zm3.8-.55L3.6 -4.4v3.8H.3v-3.25zM-3.5 .35h3.2v3.35l-3.2-.45V.35zm3.8 0H3.6v3.8L.3 3.65V.35z"
        />
      );
    case "apple":
      return (
        <g transform="scale(0.36) translate(-12, -12.5)">
          <path
            fill="#ffffff"
            d="M18.71 19.5c-.83 1.24-1.71 2.45-3.05 2.47-1.34.03-1.77-.79-3.29-.79-1.53 0-2 .77-3.27.82-1.31.05-2.3-1.32-3.14-2.53C4.25 17 2.94 12.45 4.7 9.39c.87-1.52 2.43-2.48 4.12-2.51 1.28-.02 2.5.87 3.29.87.78 0 2.26-1.07 3.81-.91.65.03 2.47.26 3.64 1.98-.09.06-2.17 1.28-2.15 3.81.03 3.02 2.65 4.03 2.68 4.04-.03.07-.42 1.44-1.38 2.83M13 3.5c.73-.83 1.94-1.46 2.94-1.5.13 1.17-.34 2.35-1.04 3.19-.69.85-1.83 1.51-2.95 1.42-.15-1.15.41-2.35 1.05-3.11z"
          />
        </g>
      );
    case "android":
      return (
        <>
          <path d="M-2.1 -1.2l-1 -1.55M2.1 -1.2l1 -1.55" stroke="#ffffff" strokeWidth="0.95" strokeLinecap="round" />
          <path fill="#ffffff" d="M-3.8 2.4a3.8 3.6 0 0 1 7.6 0Z" />
          <circle cx="-1.5" cy="0.9" r="0.55" fill="#29B45F" />
          <circle cx="1.5" cy="0.9" r="0.55" fill="#29B45F" />
        </>
      );
    case "ubuntu":
      return (
        <>
          <circle cx="0" cy="0" r="2.75" fill="none" stroke="#ffffff" strokeWidth="1.25" />
          <circle cx="-3.1" cy="0" r="1.15" fill="#ffffff" stroke="#E95420" strokeWidth="0.65" />
          <circle cx="1.55" cy="-2.68" r="1.15" fill="#ffffff" stroke="#E95420" strokeWidth="0.65" />
          <circle cx="1.55" cy="2.68" r="1.15" fill="#ffffff" stroke="#E95420" strokeWidth="0.65" />
        </>
      );
    case "linux":
      return (
        <>
          <ellipse cx="0" cy="1.1" rx="3.1" ry="3.4" fill="#18181B" />
          <ellipse cx="0" cy="1.6" rx="1.9" ry="2.3" fill="#ffffff" />
          <circle cx="0" cy="-1.9" r="2.1" fill="#18181B" />
          <circle cx="-0.8" cy="-2.1" r="0.55" fill="#ffffff" />
          <circle cx="0.8" cy="-2.1" r="0.55" fill="#ffffff" />
          <circle cx="-0.75" cy="-2.1" r="0.25" fill="#18181B" />
          <circle cx="0.75" cy="-2.1" r="0.25" fill="#18181B" />
          <path d="M-0.9 -1.1c.6-.35 1.2-.35 1.8 0l-.9 .95-.9-.95z" fill="#EA580C" />
          <ellipse cx="-1.5" cy="4.2" rx="1.1" ry="0.55" fill="#EA580C" />
          <ellipse cx="1.5" cy="4.2" rx="1.1" ry="0.55" fill="#EA580C" />
        </>
      );
    case "harmony":
      return (
        <>
          <circle cx="0" cy="-0.45" r="2.7" fill="none" stroke="#ffffff" strokeWidth="1.3" />
          <path d="M-2.2 3.55h4.4" stroke="#ffffff" strokeWidth="1.2" strokeLinecap="round" />
        </>
      );
  }
}

export function DeviceOsIcon({
  os,
  hostname,
  name,
  size = 32,
  badgeRing = "var(--device-badge-ring, var(--surface))",
}: {
  os?: string | null;
  hostname?: string | null;
  name?: string | null;
  size?: number;
  badgeRing?: string;
}) {
  const { form, brand } = resolveDeviceIcon(os, hostname, name);
  return (
    <svg width={size} height={size} viewBox="0 0 32 32" style={{ flexShrink: 0 }} aria-hidden="true">
      <rect
        x="1.5"
        y="1.5"
        width="27"
        height="27"
        rx="7.5"
        fill="var(--device-icon-bg, #eef2f5)"
        stroke="var(--device-icon-border, #dce3e8)"
        strokeWidth="1"
      />
      <DeviceFormGlyph form={form} />
      {brand !== "none" && (
        <>
          <circle cx="23.2" cy="23.2" r="8.2" fill={badgeRing} />
          <circle cx="23.2" cy="23.2" r="6.8" fill={BADGE_BG[brand]} />
          <g transform="translate(23.2, 23.2)">
            <OsBrandGlyph brand={brand} />
          </g>
        </>
      )}
    </svg>
  );
}
