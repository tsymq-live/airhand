import { useEffect, useState } from "react";
import { useT } from "../lib/i18n";
import { IconCheck, IconCopy } from "./Icons";

export function CopyDeviceCode({ code, menu = false }: { code: string; menu?: boolean }) {
  const t = useT();
  const [copied, setCopied] = useState("");
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(""), 1500);
    return () => clearTimeout(timer);
  }, [copied]);
  if (!/^[1-9]\d{5}$/.test(code) || !navigator.clipboard?.writeText) return null;
  const done = copied === code;
  const label = t(done ? "menu.copied" : "devices.copyCode");
  return (
    <button type="button" className={menu ? "dd-item" : "device-copy"} data-tooltip={label} aria-label={label}
      onClick={(e) => {
        e.stopPropagation();
        void navigator.clipboard.writeText(code).then(() => setCopied(code), () => {});
      }}>
      <span className="dd-main">{done ? <IconCheck size={15} /> : <IconCopy size={15} />}{menu && <span>{label}</span>}</span>
    </button>
  );
}
