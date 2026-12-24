import { useEffect, useState } from "react";
import { useT } from "../lib/i18n";
import { IconCheck, IconCopy } from "./Icons";

export function CopyDeviceCode({ code }: { code: string }) {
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
    <button type="button" className="newtab-tool-btn" title={label} aria-label={label}
      onClick={(e) => {
        e.stopPropagation();
        void navigator.clipboard.writeText(code).then(() => setCopied(code), () => {});
      }}>
      {done ? <IconCheck /> : <IconCopy />}
    </button>
  );
}
