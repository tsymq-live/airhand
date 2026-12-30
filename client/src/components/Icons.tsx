import type { ReactNode, SVGProps } from "react";
import { resolveDeviceIcon, type DeviceForm, type OsBrand } from "../lib/device-icon";
import type { ToolbarEdge } from "../lib/toolbar";

type P = SVGProps<SVGSVGElement> & { size?: number };

const base = ({ size = 18, ...rest }: P, ch: ReactNode) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round" aria-hidden {...rest}>{ch}</svg>
);
const mk = (ch: ReactNode) => (p: P) => base(p, ch);
const win = (ch: ReactNode) => <svg width={10} height={10} viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth={1} aria-hidden>{ch}</svg>;

export const IconPlug = mk(<><path d="M8.5 3v5m7-5v5M6 8h12v4a6 6 0 0 1-12 0zM12 18v3M4.5 8h15" /></>);
export const IconPlus = mk(<path d="M12 5v14M5 12h14" />);
export const IconFileTransfer = mk(<path d="M9 19H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h5l2 2h9a2 2 0 0 1 2 2v3M3 9h7M13 15h9l-2.5-2.5M22 19h-9l2.5 2.5" />);
export const IconWatch = mk(<><rect x="2.5" y="4.5" width="19" height="15" rx="3" /><path d="m10 9 5 3-5 3z" /></>);
export const IconNetworkTree = mk(<><rect x="9" y="2" width="6" height="6" rx="1" /><path d="M12 8v4M5 16v-4h14v4" /><rect x="2" y="16" width="6" height="6" rx="1" /><rect x="16" y="16" width="6" height="6" rx="1" /></>);
export const IconPortMapping = mk(<><rect x="2" y="4" width="7" height="16" rx="3" /><rect x="15" y="4" width="7" height="16" rx="3" /><path d="M9 12h6M5.5 8v1M18.5 15v1" /></>);
export const IconAppWindow = mk(<><rect x="3" y="4" width="18" height="16" rx="2.5" /><path d="M3 9h18M6 6.5h.5M9 6.5h.5" /></>);
export const IconArrowLeft = mk(<path d="M19 12H5M11 6l-6 6 6 6" />);
export const IconArrowRight = mk(<path d="M5 12h14M13 6l6 6-6 6" />);
export const IconTerminal = mk(<><rect x="3" y="4.5" width="18" height="15" rx="2.5" /><path d="M7 9.5l3 2.5-3 2.5M12.5 15h4.5" /></>);
export const IconMouse = mk(<><rect x="6" y="3" width="12" height="18" rx="6" /><path d="M12 7v4" /></>);
export const IconPointer = mk(<path d="M6 3.5v15l4.2-4.1 2.9 6.4 2.6-1.2-2.9-6.3h5.7z" />);
export const IconGamepad = mk(<><path d="M7.5 7h9a4.5 4.5 0 0 1 4.4 5.4l-.9 4.3a2.3 2.3 0 0 1-4 1L14.3 16H9.7L8 17.7a2.3 2.3 0 0 1-4-1l-.9-4.3A4.5 4.5 0 0 1 7.5 7z" /><path d="M8 10v3M6.5 11.5h3M15.5 10.5h.01M17 12.5h.01" /></>);
export const IconController = mk(<><path d="M7.5 7h9a4.5 4.5 0 0 1 4.4 5.4l-.9 4.3a2.3 2.3 0 0 1-4 1L14.3 16H9.7L8 17.7a2.3 2.3 0 0 1-4-1l-.9-4.3A4.5 4.5 0 0 1 7.5 7z" /><circle cx="8.5" cy="11.2" r="1.6" /><circle cx="15.5" cy="13" r="1.6" /><path d="M12 4v3" /></>);
export const IconGrid = mk(<><rect x="3.5" y="3.5" width="7" height="7" rx="1.6" /><rect x="13.5" y="3.5" width="7" height="7" rx="1.6" /><rect x="3.5" y="13.5" width="7" height="7" rx="1.6" /><rect x="13.5" y="13.5" width="7" height="7" rx="1.6" /></>);
export const IconMonitor = mk(<><rect x="2.5" y="3.5" width="19" height="13" rx="2.2" /><path d="M8 20.5h8M12 16.5v4" /></>);
export const IconMonitorPlus = mk(<><rect x="2.5" y="3.5" width="19" height="13" rx="2.2" /><path d="M8 20.5h8M12 16.5v4M12 7.5v5M9.5 10h5" /></>);
export const IconVirtualScreen = mk(<><rect x="2.5" y="5.5" width="16" height="11" rx="2" /><path d="M6.5 3.5h13a2 2 0 0 1 2 2v8M8.5 20.5h6M10.5 16.5v4" /></>);
export const IconClose = mk(<path d="M6 6l12 12M18 6L6 18" />);
export const IconPopOut = mk(<path d="M13.5 4.5h6v6M19.5 4.5L11 13M17.5 14v4a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 18V8A1.5 1.5 0 0 1 6 6.5h4" />);
export const IconPopIn = mk(<path d="M19.5 4.5L12 12M12 7v5h5M17.5 14v4a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 18V8A1.5 1.5 0 0 1 6 6.5h4" />);
export const IconSliders = mk(<><path d="M4 6h10M18 6h2M4 12h4M12 12h8M4 18h12M20 18h0" /><circle cx="16" cy="6" r="2" /><circle cx="10" cy="12" r="2" /><circle cx="18" cy="18" r="2" /></>);
export const IconKeyboard = mk(<><rect x="2.5" y="5.5" width="19" height="13" rx="2.2" /><path d="M6.5 9.5h.01M10 9.5h.01M13.5 9.5h.01M17 9.5h.01M6.5 12.5h.01M17 12.5h.01M8 15.5h8M10 12.5h4" /></>);
export const IconClipboard = mk(<><rect x="5.5" y="4.5" width="13" height="16" rx="2" /><path d="M9 4.5V3.8c0-.7.5-1.3 1.2-1.3h3.6c.7 0 1.2.6 1.2 1.3v.7M9 10h6M9 14h4" /></>);
export const IconVolume = mk(<><path d="M4 9.5h3.2L12 5.5v13l-4.8-4H4zM15.5 9.2a4 4 0 0 1 0 5.6M18.3 6.6a7.6 7.6 0 0 1 0 10.8" /></>);
export const IconVolumeOff = mk(<><path d="M4 9.5h3.2L12 5.5v13l-4.8-4H4zM16 9.5l5 5M21 9.5l-5 5" /></>);
export const IconMic = mk(<><rect x="9" y="3" width="6" height="11" rx="3" /><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21M9 21h6" /></>);
export const IconMicOff = mk(<><path d="M15 9.5V6a3 3 0 0 0-5.7-1.3M9 9v2a3 3 0 0 0 4.6 2.5M5.5 11a6.5 6.5 0 0 0 10.4 5.2M18.4 12.6c.07-.5.1-1 .1-1.6M12 17.5V21M9 21h6M4 4l16 16" /></>);
export const IconShield = mk(<><path d="M12 3l7.5 3v5.5c0 4.6-3.2 8.3-7.5 9.5-4.3-1.2-7.5-4.9-7.5-9.5V6zM8.5 11.5c1.9 2 5.1 2 7 0M10 13.6l-.7 1.1M14 13.6l.7 1.1" /></>);
export const IconShieldOff = mk(<><path d="M12 3l7.5 3v5.5c0 4.6-3.2 8.3-7.5 9.5-4.3-1.2-7.5-4.9-7.5-9.5V6zM9 12h6" /></>);
export const IconExpand = mk(<path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />);
export const IconShrink = mk(<path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" />);
export const IconPin = mk(<><path d="M8 4h8l-1 5 3 3v2H6v-2l3-3zM12 14v7" /></>);
export const IconToolbar = ({ edge, ...p }: P & { edge: ToolbarEdge }) =>
  base(p, <>
    <rect x="3" y="4" width="18" height="16" rx="2.5" />
    <path strokeWidth={2.5} d={{ top: "M8 8h8", bottom: "M8 16h8", left: "M7 9v6", right: "M17 9v6" }[edge]} />
  </>);
export const IconPower = mk(<path d="M12 3v8M6.4 6.6a8 8 0 1 0 11.2 0" />);
export const IconRefresh = mk(<path d="M20 11a8 8 0 0 0-14.6-4.5M4 4v4h4M4 13a8 8 0 0 0 14.6 4.5M20 20v-4h-4" />);
export const IconChevron = mk(<path d="M6 9l6 6 6-6" />);
export const IconChevronLeft = mk(<path d="M14.5 6l-6 6 6 6" />);
export const IconChevronRight = mk(<path d="M9.5 6l6 6-6 6" />);
export const IconFit = mk(<><rect x="3" y="5" width="18" height="14" rx="2" /><path d="M8 12h8M8 12l2-2M8 12l2 2M16 12l-2-2M16 12l-2 2" /></>);
export const IconBolt = mk(<path d="M13 2.5L4.5 13.5H12l-1 8 8.5-11H12l1-8z" />);
export const IconCpu = mk(<><rect x="6" y="6" width="12" height="12" rx="2" /><path d="M9 2.5v3M15 2.5v3M9 18.5v3M15 18.5v3M2.5 9h3M2.5 15h3M18.5 9h3M18.5 15h3" /></>);
export const IconInfo = mk(<><circle cx="12" cy="12" r="9" /><path d="M12 11v5.5M12 7.5h.01" /></>);
export const IconWarn = mk(<path d="M12 3.5l9.5 16.5h-19L12 3.5zM12 10v4.5M12 17.5h.01" />);
export const IconPencil = mk(<path d="M4 20h4L19 9l-4-4L4 16v4zM13.5 6.5l4 4" />);
export const IconSettings = mk(<><path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z" /><circle cx="12" cy="12" r="3" /></>);
export const IconServer = mk(<><rect x="3.5" y="4" width="17" height="6.5" rx="2" /><rect x="3.5" y="13.5" width="17" height="6.5" rx="2" /><path d="M7.5 7.25h.01M7.5 16.75h.01M11 7.25h5.5M11 16.75h5.5" /></>);
export const IconCopy = mk(<><rect x="8.5" y="8.5" width="12" height="12" rx="2.2" /><path d="M15.5 8.5V5.7c0-1.2-1-2.2-2.2-2.2H5.7c-1.2 0-2.2 1-2.2 2.2v7.6c0 1.2 1 2.2 2.2 2.2h2.8" /></>);
export const IconCheck = mk(<path d="M5 12.5l4.5 4.5L19 7.5" />);
export const IconSearch = mk(<><circle cx="11" cy="11" r="6.5" /><path d="M16 16l4.5 4.5" /></>);
export const IconUser = mk(<><circle cx="12" cy="8.5" r="3.5" /><path d="M5.5 19.5c.8-3.4 3.4-5 6.5-5s5.7 1.6 6.5 5" /></>);
export const IconExternalLink = mk(<><path d="M14.5 4.5h5v5M19.5 4.5l-8.5 8.5M18.5 13.5v4a2 2 0 0 1-2 2h-10a2 2 0 0 1-2-2v-10a2 2 0 0 1 2-2h4" /></>);
export const IconFolder = mk(<path d="M3.5 6.5a2 2 0 0 1 2-2h4l2 2h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-11z" />);
export const IconLogout = mk(<><path d="M10 19.5H5.5a2 2 0 0 1-2-2v-11a2 2 0 0 1 2-2H10M14.5 8l4 4-4 4M9.5 12h9" /></>);
export const IconAssist = mk(<><circle cx="12" cy="12" r="9" /><circle cx="12" cy="12" r="4" /><path d="M4.9 4.9l4.3 4.3M14.8 14.8l4.3 4.3M19.1 4.9l-4.3 4.3M9.2 14.8l-4.3 4.3" /></>);
export const IconLock = mk(<><rect x="5" y="11" width="14" height="9.5" rx="2.4" /><path d="M8.2 11V7.8a3.8 3.8 0 0 1 7.6 0V11" /></>);
export const IconEye = mk(<><path d="M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z" /><circle cx="12" cy="12" r="2.7" /></>);
export const IconEyeActive = mk(<><path fill="currentColor" stroke="none" fillRule="evenodd" d="M1 12Q5 4 12 4Q19 4 23 12Q19 20 12 20Q5 20 1 12ZM8 12a4 4 0 1 0 8 0a4 4 0 1 0-8 0Z"/><circle cx="12" cy="12" r="1.5" fill="currentColor" stroke="none"/></>);
export const IconEyeOff = mk(<path d="M3 3l18 18M10.6 6.2A9.4 9.4 0 0 1 12 6c6 0 9.5 6 9.5 6a16.8 16.8 0 0 1-3.3 4.2M6.7 8A16.6 16.6 0 0 0 2.5 12s3.5 6 9.5 6a9.6 9.6 0 0 0 4.2-.9M9.9 9.9a3 3 0 0 0 4.2 4.2" />);
export const IconKey = mk(<><circle cx="8" cy="14" r="4" /><path d="M11.1 11.4L19.5 3M17 5.5l2.5 2.5M14.8 7.7l2 2" /></>);
export const IconUserPlus = mk(<><circle cx="9.5" cy="8.2" r="3.6" /><path d="M3.5 19.5a6 6 0 0 1 12 0M18.5 8v5M16 10.5h5" /></>);
export const IconMail = mk(<><rect x="3" y="5" width="18" height="14" rx="2" /><path d="m21 7-9 6-9-6" /></>);
export const IconGlobe = mk(<><circle cx="12" cy="12" r="9" /><path d="M3.5 9h17M3.5 15h17" /><ellipse cx="12" cy="12" rx="4" ry="9" /></>);
export const IconMoon = mk(<path d="M20.2 14.4A8.2 8.2 0 0 1 9.6 3.8a8.5 8.5 0 1 0 10.6 10.6z" />);
export const IconTrash = mk(<><path d="M4 7h16M9 7V4.8c0-.5.4-.8.8-.8h4.4c.4 0 .8.3.8.8V7M6.8 7l.8 11.4a1.6 1.6 0 0 0 1.6 1.6h5.6a1.6 1.6 0 0 0 1.6-1.6L17.2 7M10 11v5M14 11v5" /></>);
export const IconDownload = mk(<><path d="M12 4v11M7.5 11.5L12 16l4.5-4.5M4.5 19.5h15" /></>);
export const IconSupport = mk(<><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" /><path d="M8 9h8M8 13h5" /></>);
export const IconSend = mk(<path d="m22 2-7 20-4-9-9-4ZM22 2 11 13" />);
export const IconImage = mk(<><rect x="3" y="4" width="18" height="16" rx="2.2" /><circle cx="8.5" cy="9.5" r="1.5" /><path d="m21 15.5-5-4.5-8.5 7.5" /></>);

export const IconWinMinimize = () => win(<path d="M0 5h10" />);
export const IconWinMaximize = () => win(<rect x="0.5" y="0.5" width="9" height="9" rx="1.2" />);
export const IconWinRestore = () => win(<><rect x="0.5" y="2.5" width="7" height="7" rx="1.2" /><path d="M2.5 2.5v-.8c0-.66.54-1.2 1.2-1.2h4.6c.66 0 1.2.54 1.2 1.2v4.6c0 .66-.54 1.2-1.2 1.2h-.8" /></>);
export const IconWinClose = () => win(<path d="M.5.5l9 9M9.5.5l-9 9" />);

export const IconPlay = ({ size = 12, ...rest }: P) => (
  <svg width={size} height={size} viewBox="0 0 16 16" fill="currentColor" aria-hidden {...rest}><path d="M4.2 2.8a1 1 0 0 1 1.5-.86l7.8 4.9a1 1 0 0 1 0 1.7l-7.8 4.9A1 1 0 0 1 4.2 12.6V2.8z" /></svg>
);
export const IconMoreVertical = ({ size = 16, ...rest }: P) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden {...rest}><circle cx="12" cy="5.5" r="1.6" /><circle cx="12" cy="12" r="1.6" /><circle cx="12" cy="18.5" r="1.6" /></svg>
);
export const IconSort = ({ size = 13, ...rest }: P) => (
  <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round" aria-hidden {...rest}><path d="M5.5 6.2L8 3.7l2.5 2.5M5.5 9.8L8 12.3l2.5-2.5" /></svg>
);
export const IconGridFilled = ({ size = 14, ...rest }: P) => (
  <svg width={size} height={size} viewBox="0 0 16 16" fill="currentColor" aria-hidden {...rest}><rect x="2" y="2" width="5.2" height="5.2" rx="1.4" /><rect x="8.8" y="2" width="5.2" height="5.2" rx="1.4" /><rect x="2" y="8.8" width="5.2" height="5.2" rx="1.4" /><rect x="8.8" y="8.8" width="5.2" height="5.2" rx="1.4" /></svg>
);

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
  badgeRing = "var(--device-badge-ring, #ffffff)",
}: {
  os?: string | null;
  hostname?: string | null;
  name?: string | null;
  size?: number;
  badgeRing?: string;
}) {
  const { form, brand } = resolveDeviceIcon(os, hostname, name);
  return (
    <svg width={size} height={size} viewBox="0 0 32 32" aria-hidden>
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

export const IconCamera = (p: P) => base(p, <>
  <rect x="2.5" y="5.5" width="13" height="13" rx="3" />
  <path d="M15.5 10 21.5 6.5v11L15.5 14" />
</>);

export const IconLine = (p: P) => base(p, <path d="M4 20 20 4" />);
export const IconArrow = (p: P) => base(p, <path d="M4 20 20 4M9 4h11v11" />);
export const IconRectangle = (p: P) => base(p, <rect x="3" y="5" width="18" height="14" rx="1" />);
export const IconEllipse = (p: P) => base(p, <ellipse cx="12" cy="12" rx="9" ry="7" />);
export const IconUndo = (p: P) => base(p, <path d="M9 4 3 10l6 6M4 10h10a6 6 0 0 1 6 6v3" />);
