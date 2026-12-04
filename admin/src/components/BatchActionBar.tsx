import type { ReactNode } from "react";
import { useI18n } from "../lib/i18n";

interface BatchActionBarProps {
  count: number;
  onClear: () => void;
  children: ReactNode;
}

export function BatchActionBar({ count, onClear, children }: BatchActionBarProps) {
  const { t } = useI18n();
  if (count <= 0) return null;

  return (
    <div className="batch-bar" role="region" aria-live="polite">
      <div className="batch-bar-left">
        <span className="badge badge-accent num">
          {t.common.selectedCount.replace("{n}", String(count))}
        </span>
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          onClick={onClear}
        >
          {t.common.clearSelection}
        </button>
      </div>
      <div className="batch-bar-actions">{children}</div>
    </div>
  );
}
