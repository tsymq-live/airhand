// 与应用图标一致的品牌 Logo（使用用户提供的透明 PNG 资源）
import logoUrl from "../assets/logo.png";

export function Logo({ size = 28 }: { size?: number }) {
  return (
    <img
      src={logoUrl}
      width={size}
      height={size}
      alt=""
      aria-hidden
      draggable={false}
      className="brand-logo-img"
    />
  );
}
