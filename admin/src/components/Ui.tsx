import { useState, type CSSProperties, type ReactNode } from "react";
import { copyText } from "../lib/format";
import { useI18n } from "../lib/i18n";
import { IconCopy } from "./Icons";
import { useToast } from "./Toast";

export function useCopyToast() {
  const { t } = useI18n();
  const { toast } = useToast();
  return async (text: string) => {
    const ok = await copyText(text);
    toast(ok ? t.common.copied : t.common.copyFailed, ok ? "good" : "danger");
  };
}

export function useSelection() {
  const [selected, setSelected] = useState<string[]>([]);
  const toggle = (id: string) =>
    setSelected((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  const toggleAll = (ids: string[], allSelected: boolean) => setSelected(allSelected ? [] : ids);
  const clear = () => setSelected([]);
  return { selected, setSelected, toggle, toggleAll, clear };
}

export function SwitchRow({
  checked,
  onChange,
  label,
  disabled,
  muted,
  bold,
  style,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  disabled?: boolean;
  muted?: boolean;
  bold?: boolean;
  style?: CSSProperties;
}) {
  return (
    <div className="switch-row" style={style}>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        className={`switch${checked ? " on" : ""}`}
        disabled={disabled}
        onClick={() => onChange(!checked)}
        aria-label={label}
      />
      <span className={muted ? "small muted" : "small"} style={bold ? { fontWeight: 600, fontSize: "13px" } : undefined}>
        {label}
      </span>
    </div>
  );
}

export function PageHeader({
  title,
  desc,
  badge,
  style,
  children,
}: {
  title: string;
  desc: string;
  badge?: ReactNode;
  style?: CSSProperties;
  children?: ReactNode;
}) {
  return (
    <div className="page-header" style={style}>
      <div>
        {badge ? (
          <div style={{ display: "flex", alignItems: "center", gap: "10px", flexWrap: "wrap" }}>
            <h1 className="page-title">{title}</h1>
            {badge}
          </div>
        ) : (
          <h1 className="page-title">{title}</h1>
        )}
        <p className="page-desc">{desc}</p>
      </div>
      {children ? <div className="page-actions">{children}</div> : null}
    </div>
  );
}

export function CopyBox({ text, label }: { text?: string; label?: string }) {
  const copy = useCopyToast();
  return (
    <div className="copy-box">
      <code className="mono ellipsis">{text || "—"}</code>
      {text ? (
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void copy(text)}>
          <IconCopy />
          {label ? <span>{label}</span> : null}
        </button>
      ) : null}
    </div>
  );
}

export function OnlineBadge({ online, onlineText, offlineText }: { online: boolean; onlineText: string; offlineText: string }) {
  return (
    <span className={`badge ${online ? "badge-good" : "badge-neutral"}`}>
      <span className="dot" />
      <span>{online ? onlineText : offlineText}</span>
    </span>
  );
}

export function KvGrid({ items, style }: { items: Array<{ label: string; value: ReactNode; cls?: string } | false | null | undefined>; style?: CSSProperties }) {
  return (
    <div className="drawer-kv-grid" style={style}>
      {items.filter(Boolean).map((item, i) => {
        const it = item as { label: string; value: ReactNode; cls?: string };
        return (
          <div key={i} className="drawer-kv-item">
            <div className="drawer-kv-label">{it.label}</div>
            <div className={it.cls ? `drawer-kv-value ${it.cls}` : "drawer-kv-value"}>{it.value}</div>
          </div>
        );
      })}
    </div>
  );
}
