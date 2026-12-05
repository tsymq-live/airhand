// 内联线性图标（24×24，currentColor），不依赖任何图标库
import type { SVGProps } from "react";

type P = SVGProps<SVGSVGElement> & { size?: number };

function base({ size = 18, ...rest }: P, children: React.ReactNode) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.8}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
      {...rest}
    >
      {children}
    </svg>
  );
}

export const IconPlus = (p: P) => base(p, <path d="M12 5v14M5 12h14" />);
/** 终端（远程终端：不传画面，只开命令行） */
export const IconTerminal = (p: P) =>
  base(
    p,
    <>
      <rect x="3" y="4.5" width="18" height="15" rx="2.5" />
      <path d="M7 9.5l3 2.5-3 2.5M12.5 15h4.5" />
    </>,
  );
/** 鼠标（鼠标菜单：自动模式） */
export const IconMouse = (p: P) =>
  base(
    p,
    <>
      <rect x="6" y="3" width="12" height="18" rx="6" />
      <path d="M12 7v4" />
    </>,
  );
/** 指针箭头（鼠标菜单：桌面模式） */
export const IconPointer = (p: P) => base(p, <path d="M6 3.5v15l4.2-4.1 2.9 6.4 2.6-1.2-2.9-6.3h5.7z" />);
/** 手柄（鼠标菜单：游戏模式） */
export const IconGamepad = (p: P) =>
  base(
    p,
    <>
      <path d="M7.5 7h9a4.5 4.5 0 0 1 4.4 5.4l-.9 4.3a2.3 2.3 0 0 1-4 1L14.3 16H9.7L8 17.7a2.3 2.3 0 0 1-4-1l-.9-4.3A4.5 4.5 0 0 1 7.5 7z" />
      <path d="M8 10v3M6.5 11.5h3" />
      <path d="M15.5 10.5h.01M17 12.5h.01" />
    </>,
  );
/** 本机的手柄插到对方电脑上（工具栏的手柄按钮）：两个摇杆，和鼠标的游戏模式分开 */
export const IconController = (p: P) =>
  base(
    p,
    <>
      <path d="M7.5 7h9a4.5 4.5 0 0 1 4.4 5.4l-.9 4.3a2.3 2.3 0 0 1-4 1L14.3 16H9.7L8 17.7a2.3 2.3 0 0 1-4-1l-.9-4.3A4.5 4.5 0 0 1 7.5 7z" />
      <circle cx="8.5" cy="11.2" r="1.6" />
      <circle cx="15.5" cy="13" r="1.6" />
      <path d="M12 4v3" />
    </>,
  );
export const IconGrid = (p: P) =>
  base(
    p,
    <>
      <rect x="3.5" y="3.5" width="7" height="7" rx="1.6" />
      <rect x="13.5" y="3.5" width="7" height="7" rx="1.6" />
      <rect x="3.5" y="13.5" width="7" height="7" rx="1.6" />
      <rect x="13.5" y="13.5" width="7" height="7" rx="1.6" />
    </>,
  );
export const IconMonitor = (p: P) =>
  base(
    p,
    <>
      <rect x="2.5" y="3.5" width="19" height="13" rx="2.2" />
      <path d="M8 20.5h8M12 16.5v4" />
    </>,
  );
export const IconMonitorPlus = (p: P) =>
  base(
    p,
    <>
      <rect x="2.5" y="3.5" width="19" height="13" rx="2.2" />
      <path d="M8 20.5h8M12 16.5v4M12 7.5v5M9.5 10h5" />
    </>,
  );
/** 虚拟屏幕（双层屏幕轮廓） */
export const IconVirtualScreen = (p: P) =>
  base(
    p,
    <>
      <rect x="2.5" y="5.5" width="16" height="11" rx="2" />
      <path d="M6.5 3.5h13a2 2 0 0 1 2 2v8M8.5 20.5h6M10.5 16.5v4" />
    </>,
  );
export const IconClose = (p: P) => base(p, <path d="M6 6l12 12M18 6L6 18" />);
/** 放到单独的窗口里（弹出窗口） */
export const IconPopOut = (p: P) =>
  base(p, <path d="M13.5 4.5h6v6M19.5 4.5L11 13M17.5 14v4a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 18V8A1.5 1.5 0 0 1 6 6.5h4" />);
/** 放回主窗口 */
export const IconPopIn = (p: P) =>
  base(p, <path d="M19.5 4.5L12 12M12 7v5h5M17.5 14v4a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 18V8A1.5 1.5 0 0 1 6 6.5h4" />);
export const IconSliders = (p: P) =>
  base(
    p,
    <>
      <path d="M4 6h10M18 6h2M4 12h4M12 12h8M4 18h12M20 18h0" />
      <circle cx="16" cy="6" r="2" />
      <circle cx="10" cy="12" r="2" />
      <circle cx="18" cy="18" r="2" />
    </>,
  );
export const IconKeyboard = (p: P) =>
  base(
    p,
    <>
      <rect x="2.5" y="5.5" width="19" height="13" rx="2.2" />
      <path d="M6.5 9.5h.01M10 9.5h.01M13.5 9.5h.01M17 9.5h.01M6.5 12.5h.01M17 12.5h.01M8 15.5h8M10 12.5h4" />
    </>,
  );
export const IconClipboard = (p: P) =>
  base(
    p,
    <>
      <rect x="5.5" y="4.5" width="13" height="16" rx="2" />
      <path d="M9 4.5V3.8c0-.7.5-1.3 1.2-1.3h3.6c.7 0 1.2.6 1.2 1.3v.7M9 10h6M9 14h4" />
    </>,
  );
export const IconVolume = (p: P) =>
  base(
    p,
    <>
      <path d="M4 9.5h3.2L12 5.5v13l-4.8-4H4z" />
      <path d="M15.5 9.2a4 4 0 0 1 0 5.6M18.3 6.6a7.6 7.6 0 0 1 0 10.8" />
    </>,
  );
export const IconVolumeOff = (p: P) =>
  base(
    p,
    <>
      <path d="M4 9.5h3.2L12 5.5v13l-4.8-4H4z" />
      <path d="M16 9.5l5 5M21 9.5l-5 5" />
    </>,
  );
/** 麦克风（把本机的麦克风发给对方） */
export const IconMic = (p: P) =>
  base(
    p,
    <>
      <rect x="9" y="3" width="6" height="11" rx="3" />
      <path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21M9 21h6" />
    </>,
  );
export const IconMicOff = (p: P) =>
  base(
    p,
    <>
      <path d="M15 9.5V6a3 3 0 0 0-5.7-1.3M9 9v2a3 3 0 0 0 4.6 2.5" />
      <path d="M5.5 11a6.5 6.5 0 0 0 10.4 5.2M18.4 12.6c.07-.5.1-1 .1-1.6M12 17.5V21M9 21h6M4 4l16 16" />
    </>,
  );
/** 盾牌里一只闭着的眼睛（防窥模式开着：对方的屏幕看不到） */
export const IconShield = (p: P) =>
  base(
    p,
    <>
      <path d="M12 3l7.5 3v5.5c0 4.6-3.2 8.3-7.5 9.5-4.3-1.2-7.5-4.9-7.5-9.5V6z" />
      <path d="M8.5 11.5c1.9 2 5.1 2 7 0M10 13.6l-.7 1.1M14 13.6l.7 1.1" />
    </>,
  );
/** 空的盾牌（防窥模式关着） */
export const IconShieldOff = (p: P) =>
  base(
    p,
    <>
      <path d="M12 3l7.5 3v5.5c0 4.6-3.2 8.3-7.5 9.5-4.3-1.2-7.5-4.9-7.5-9.5V6z" />
      <path d="M9 12h6" />
    </>,
  );
export const IconExpand = (p: P) => base(p, <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />);
export const IconShrink = (p: P) => base(p, <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" />);
export const IconPower = (p: P) => base(p, <path d="M12 3v8M6.4 6.6a8 8 0 1 0 11.2 0" />);
export const IconRefresh = (p: P) =>
  base(p, <path d="M20 11a8 8 0 0 0-14.6-4.5M4 4v4h4M4 13a8 8 0 0 0 14.6 4.5M20 20v-4h-4" />);
export const IconChevron = (p: P) => base(p, <path d="M6 9l6 6 6-6" />);
export const IconFit = (p: P) =>
  base(
    p,
    <>
      <rect x="3" y="5" width="18" height="14" rx="2" />
      <path d="M8 12h8M8 12l2-2M8 12l2 2M16 12l-2-2M16 12l-2 2" />
    </>,
  );
export const IconBolt = (p: P) => base(p, <path d="M13 2.5L4.5 13.5H12l-1 8 8.5-11H12l1-8z" />);
export const IconCpu = (p: P) =>
  base(
    p,
    <>
      <rect x="6" y="6" width="12" height="12" rx="2" />
      <path d="M9 2.5v3M15 2.5v3M9 18.5v3M15 18.5v3M2.5 9h3M2.5 15h3M18.5 9h3M18.5 15h3" />
    </>,
  );
/** 说明（ⓘ）：鼠标停在上面看详细说明 */
export const IconInfo = (p: P) =>
  base(
    p,
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 11v5.5M12 7.5h.01" />
    </>,
  );
export const IconWarn = (p: P) =>
  base(p, <path d="M12 3.5l9.5 16.5h-19L12 3.5zM12 10v4.5M12 17.5h.01" />);
export const IconHistory = (p: P) =>
  base(p, <path d="M3.5 12a8.5 8.5 0 1 0 2.5-6M3.5 4v4h4M12 7.5V12l3 2" />);
export const IconArrowRight = (p: P) => base(p, <path d="M5 12h14M13 6l6 6-6 6" />);
export const IconPencil = (p: P) => base(p, <path d="M4 20h4L19 9l-4-4L4 16v4zM13.5 6.5l4 4" />);
/** 设置（标签栏右侧的主菜单） */
export const IconSettings = (p: P) =>
  base(
    p,
    <>
      <path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z" />
      <circle cx="12" cy="12" r="3" />
    </>,
  );
/** 中转服务器 */
export const IconServer = (p: P) =>
  base(
    p,
    <>
      <rect x="3.5" y="4" width="17" height="6.5" rx="2" />
      <rect x="3.5" y="13.5" width="17" height="6.5" rx="2" />
      <path d="M7.5 7.25h.01M7.5 16.75h.01M11 7.25h5.5M11 16.75h5.5" />
    </>,
  );
export const IconCopy = (p: P) =>
  base(
    p,
    <>
      <rect x="8.5" y="8.5" width="12" height="12" rx="2.2" />
      <path d="M15.5 8.5V5.7c0-1.2-1-2.2-2.2-2.2H5.7c-1.2 0-2.2 1-2.2 2.2v7.6c0 1.2 1 2.2 2.2 2.2h2.8" />
    </>,
  );
export const IconCheck = (p: P) => base(p, <path d="M5 12.5l4.5 4.5L19 7.5" />);
export const IconSearch = (p: P) =>
  base(
    p,
    <>
      <circle cx="11" cy="11" r="6.5" />
      <path d="M16 16l4.5 4.5" />
    </>,
  );
export const IconUser = (p: P) =>
  base(
    p,
    <>
      <circle cx="12" cy="8.5" r="3.5" />
      <path d="M5.5 19.5c.8-3.4 3.4-5 6.5-5s5.7 1.6 6.5 5" />
    </>,
  );
export const IconLink = (p: P) =>
  base(
    p,
    <>
      <path d="M10 13.5a4 4 0 0 0 5.7 0l2.8-2.8a4 4 0 0 0-5.7-5.7l-1.5 1.5" />
      <path d="M14 10.5a4 4 0 0 0-5.7 0L5.5 13.3a4 4 0 0 0 5.7 5.7l1.5-1.5" />
    </>,
  );
export const IconExternalLink = (p: P) =>
  base(
    p,
    <>
      <path d="M14.5 4.5h5v5" />
      <path d="M19.5 4.5l-8.5 8.5" />
      <path d="M18.5 13.5v4a2 2 0 0 1-2 2h-10a2 2 0 0 1-2-2v-10a2 2 0 0 1 2-2h4" />
    </>,
  );
export const IconFolder = (p: P) =>
  base(
    p,
    <path d="M3.5 6.5a2 2 0 0 1 2-2h4l2 2h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-11z" />,
  );
export const IconLogout = (p: P) =>
  base(
    p,
    <>
      <path d="M10 19.5H5.5a2 2 0 0 1-2-2v-11a2 2 0 0 1 2-2H10" />
      <path d="M14.5 8l4 4-4 4" />
      <path d="M9.5 12h9" />
    </>,
  );

// 窗口按钮：细线图标（10×10），与 Windows 11 的标题栏按钮一致
function win(children: React.ReactNode) {
  return (
    <svg width={10} height={10} viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth={1} aria-hidden>
      {children}
    </svg>
  );
}
export const IconWinMinimize = () => win(<path d="M0 5h10" />);
export const IconWinMaximize = () => win(<rect x="0.5" y="0.5" width="9" height="9" rx="1.2" />);
export const IconWinRestore = () =>
  win(
    <>
      <rect x="0.5" y="2.5" width="7" height="7" rx="1.2" />
      <path d="M2.5 2.5v-.8c0-.66.54-1.2 1.2-1.2h4.6c.66 0 1.2.54 1.2 1.2v4.6c0 .66-.54 1.2-1.2 1.2h-.8" />
    </>,
  );
export const IconWinClose = () => win(<path d="M.5.5l9 9M9.5.5l-9 9" />);

/** 远程协助（救生圈 / 协作图标） */
export const IconAssist = (p: P) =>
  base(
    p,
    <>
      <circle cx="12" cy="12" r="9" />
      <circle cx="12" cy="12" r="4" />
      <path d="M4.9 4.9l4.3 4.3M14.8 14.8l4.3 4.3M19.1 4.9l-4.3 4.3M9.2 14.8l-4.3 4.3" />
    </>,
  );

/** 连接按钮里的实心播放三角 */
export const IconPlay = ({ size = 12, ...rest }: P) => (
  <svg width={size} height={size} viewBox="0 0 16 16" fill="currentColor" aria-hidden {...rest}>
    <path d="M4.2 2.8a1 1 0 0 1 1.5-.86l7.8 4.9a1 1 0 0 1 0 1.7l-7.8 4.9A1 1 0 0 1 4.2 12.6V2.8z" />
  </svg>
);

/** 更多操作（三竖点） */
export const IconMoreVertical = ({ size = 16, ...rest }: P) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden {...rest}>
    <circle cx="12" cy="5.5" r="1.6" />
    <circle cx="12" cy="12" r="1.6" />
    <circle cx="12" cy="18.5" r="1.6" />
  </svg>
);

/** 表格列排序图标 */
export const IconSort = ({ size = 13, ...rest }: P) => (
  <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round" aria-hidden {...rest}>
    <path d="M5.5 6.2L8 3.7l2.5 2.5M5.5 9.8L8 12.3l2.5-2.5" />
  </svg>
);

export const IconChevronLeft = (p: P) => base(p, <path d="M14.5 6l-6 6 6 6" />);
export const IconChevronRight = (p: P) => base(p, <path d="M9.5 6l6 6-6 6" />);

/** 全部设备芯片里的实心四宫格 */
export const IconGridFilled = ({ size = 14, ...rest }: P) => (
  <svg width={size} height={size} viewBox="0 0 16 16" fill="currentColor" aria-hidden {...rest}>
    <rect x="2" y="2" width="5.2" height="5.2" rx="1.4" />
    <rect x="8.8" y="2" width="5.2" height="5.2" rx="1.4" />
    <rect x="2" y="8.8" width="5.2" height="5.2" rx="1.4" />
    <rect x="8.8" y="8.8" width="5.2" height="5.2" rx="1.4" />
  </svg>
);

/** 设备列表里根据操作系统名称渲染对应的彩色设备图标 */
export function DeviceOsIcon({ os, name, size = 24 }: { os?: string | null; name?: string | null; size?: number }) {
  const s = `${os ?? ""} ${name ?? ""}`.toLowerCase();
  if (/windows|win11|win10/.test(s)) {
    return (
      <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden>
        <path fill="#1890FF" d="M3 5.4l7.8-1.1v7.2H3V5.4zm8.8-1.2L21 3v8.5h-9.2V4.2zM3 12.5h7.8v7.2L3 18.6v-6.1zm8.8 0H21V21l-9.2-1.2v-7.3z" />
      </svg>
    );
  }
  if (/ubuntu/.test(s)) {
    return (
      <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden>
        <circle cx="12" cy="12" r="10" fill="#E95420" />
        <circle cx="12" cy="12" r="4.2" fill="none" stroke="#fff" strokeWidth="1.8" />
        <circle cx="6.7" cy="12" r="1.45" fill="#fff" />
        <circle cx="14.7" cy="7.4" r="1.45" fill="#fff" />
        <circle cx="14.7" cy="16.6" r="1.45" fill="#fff" />
      </svg>
    );
  }
  if (/mac|darwin|imac|macbook/.test(s)) {
    return (
      <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden>
        <defs>
          <linearGradient id="mac-finder" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0" stopColor="#5EC2FF" />
            <stop offset="1" stopColor="#1A73E8" />
          </linearGradient>
        </defs>
        <rect x="2.5" y="2.5" width="19" height="19" rx="4.8" fill="url(#mac-finder)" />
        <path d="M12.3 2.5h4.4A4.8 4.8 0 0 1 21.5 7.3v9.4a4.8 4.8 0 0 1-4.8 4.8h-4.4c-1.3-3.1-1.6-6.2-1.2-9.5h2.1c-.4-3.1-.1-6.2.8-9.5z" fill="#8CD8FF" opacity="0.55" />
        <circle cx="8.6" cy="9.7" r="1.1" fill="#0B3566" />
        <circle cx="15.4" cy="9.7" r="1.1" fill="#0B3566" />
        <path d="M8.4 14.8c1.7 1.6 5.5 1.6 7.2 0" fill="none" stroke="#0B3566" strokeWidth="1.5" strokeLinecap="round" />
      </svg>
    );
  }
  if (/\bnas\b/.test(s)) {
    return (
      <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden>
        <rect x="3.5" y="3.5" width="17" height="4.8" rx="1.4" fill="#4B5563" />
        <rect x="3.5" y="9.6" width="17" height="4.8" rx="1.4" fill="#4B5563" />
        <rect x="3.5" y="15.7" width="17" height="4.8" rx="1.4" fill="#4B5563" />
        <circle cx="6.8" cy="5.9" r="0.9" fill="#E5E7EB" />
        <circle cx="6.8" cy="12" r="0.9" fill="#E5E7EB" />
        <circle cx="6.8" cy="18.1" r="0.9" fill="#E5E7EB" />
        <rect x="14.2" y="5.3" width="3.8" height="1.2" rx="0.6" fill="#9CA3AF" />
        <rect x="14.2" y="11.4" width="3.8" height="1.2" rx="0.6" fill="#9CA3AF" />
        <rect x="14.2" y="17.5" width="3.8" height="1.2" rx="0.6" fill="#9CA3AF" />
      </svg>
    );
  }
  if (/linux|debian|fedora|arch|centos/.test(s)) {
    return (
      <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden>
        <ellipse cx="12" cy="13.8" rx="6.6" ry="7.4" fill="#202124" />
        <ellipse cx="12" cy="15.2" rx="4.2" ry="5.1" fill="#F8F9FA" />
        <circle cx="12" cy="7.5" r="4.3" fill="#202124" />
        <circle cx="10.4" cy="7.1" r="1.05" fill="#fff" />
        <circle cx="13.6" cy="7.1" r="1.05" fill="#fff" />
        <circle cx="10.5" cy="7.1" r="0.45" fill="#111" />
        <circle cx="13.5" cy="7.1" r="0.45" fill="#111" />
        <path d="M10.3 9.2c1.1-.6 2.3-.6 3.4 0l-1.7 1.7-1.7-1.7z" fill="#F59E0B" />
        <ellipse cx="8.6" cy="20.4" rx="2.3" ry="1.1" fill="#F59E0B" />
        <ellipse cx="15.4" cy="20.4" rx="2.3" ry="1.1" fill="#F59E0B" />
      </svg>
    );
  }
  if (/server|rack|节点|服务器/.test(s)) {
    return (
      <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden>
        <rect x="3.5" y="3.5" width="17" height="4.8" rx="1.4" fill="#4B5563" />
        <rect x="3.5" y="9.6" width="17" height="4.8" rx="1.4" fill="#4B5563" />
        <rect x="3.5" y="15.7" width="17" height="4.8" rx="1.4" fill="#4B5563" />
        <circle cx="6.8" cy="5.9" r="0.9" fill="#E5E7EB" />
        <circle cx="6.8" cy="12" r="0.9" fill="#E5E7EB" />
        <circle cx="6.8" cy="18.1" r="0.9" fill="#E5E7EB" />
        <rect x="14.2" y="5.3" width="3.8" height="1.2" rx="0.6" fill="#9CA3AF" />
        <rect x="14.2" y="11.4" width="3.8" height="1.2" rx="0.6" fill="#9CA3AF" />
        <rect x="14.2" y="17.5" width="3.8" height="1.2" rx="0.6" fill="#9CA3AF" />
      </svg>
    );
  }
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden>
      <rect x="3" y="4" width="18" height="12.5" rx="2.4" fill="#E5E9EC" stroke="#4B5563" strokeWidth="1.6" />
      <path d="M8.5 20h7M12 16.5V20" stroke="#4B5563" strokeWidth="1.7" strokeLinecap="round" />
    </svg>
  );
}

/** 密码锁图标 */
export const IconLock = (p: P) =>
  base(
    p,
    <>
      <rect x="5" y="11" width="14" height="9.5" rx="2.4" />
      <path d="M8.2 11V7.8a3.8 3.8 0 0 1 7.6 0V11" />
    </>,
  );

/** 显示密码 */
export const IconEye = (p: P) =>
  base(
    p,
    <>
      <path d="M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z" />
      <circle cx="12" cy="12" r="2.7" />
    </>,
  );

/** 隐藏密码 */
export const IconEyeOff = (p: P) =>
  base(
    p,
    <>
      <path d="M3 3l18 18" />
      <path d="M10.6 6.2A9.4 9.4 0 0 1 12 6c6 0 9.5 6 9.5 6a16.8 16.8 0 0 1-3.3 4.2M6.7 8A16.6 16.6 0 0 0 2.5 12s3.5 6 9.5 6a9.6 9.6 0 0 0 4.2-.9" />
      <path d="M9.9 9.9a3 3 0 0 0 4.2 4.2" />
    </>,
  );

/** 邀请码 / 钥匙图标 */
export const IconKey = (p: P) =>
  base(
    p,
    <>
      <circle cx="8" cy="14" r="4" />
      <path d="M11.1 11.4L19.5 3M17 5.5l2.5 2.5M14.8 7.7l2 2" />
    </>,
  );

/** 创建账号 / 注册用户图标 */
export const IconUserPlus = (p: P) =>
  base(
    p,
    <>
      <circle cx="9.5" cy="8.2" r="3.6" />
      <path d="M3.5 19.5a6 6 0 0 1 12 0" />
      <path d="M18.5 8v5M16 10.5h5" />
    </>,
  );

/** 邮箱图标 */
export const IconMail = (p: P) =>
  base(
    p,
    <>
      <rect x="3" y="5" width="18" height="14" rx="2" />
      <path d="m21 7-9 6-9-6" />
    </>,
  );

/** 网络代理 / 全球网络图标 */
export const IconGlobe = (p: P) =>
  base(
    p,
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M3.5 9h17M3.5 15h17" />
      <ellipse cx="12" cy="12" rx="4" ry="9" />
    </>,
  );

/** 勿扰时段 / 月亮图标 */
export const IconMoon = (p: P) =>
  base(
    p,
    <path d="M20.2 14.4A8.2 8.2 0 0 1 9.6 3.8a8.5 8.5 0 1 0 10.6 10.6z" />,
  );

/** 删除 / 垃圾桶图标 */
export const IconTrash = (p: P) =>
  base(
    p,
    <>
      <path d="M4 7h16" />
      <path d="M9 7V4.8c0-.5.4-.8.8-.8h4.4c.4 0 .8.3.8.8V7" />
      <path d="M6.8 7l.8 11.4a1.6 1.6 0 0 0 1.6 1.6h5.6a1.6 1.6 0 0 0 1.6-1.6L17.2 7" />
      <path d="M10 11v5M14 11v5" />
    </>,
  );
