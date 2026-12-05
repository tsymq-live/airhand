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
