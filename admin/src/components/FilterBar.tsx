import type { FormEvent, ReactNode } from "react";
import { useI18n } from "../lib/i18n";
import { IconSearch } from "./Icons";

export type TimeRangeKey = "all" | "1h" | "24h" | "7d" | "30d";

interface FilterBarProps {
  onSubmit?: () => void;
  onReset?: () => void;
  timeRange?: TimeRangeKey;
  onTimeRangeChange?: (range: TimeRangeKey) => void;
  actions?: ReactNode;
  children: ReactNode;
}

export function FilterBar({
  onSubmit,
  onReset,
  timeRange,
  onTimeRangeChange,
  actions,
  children,
}: FilterBarProps) {
  const { t } = useI18n();

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    onSubmit?.();
  };

  const rangeOptions: Array<{ key: TimeRangeKey; label: string }> = [
    { key: "all", label: t.common.rangeAll },
    { key: "1h", label: t.common.range1h },
    { key: "24h", label: t.common.range24h },
    { key: "7d", label: t.common.range7d },
    { key: "30d", label: t.common.range30d },
  ];

  return (
    <form className="filter-bar" onSubmit={handleSubmit}>
      <div className="filter-row">
        {children}
        <div className="filter-actions">
          {onSubmit ? (
            <button type="submit" className="btn btn-secondary btn-sm">
              <IconSearch />
              <span>{t.common.search}</span>
            </button>
          ) : null}
          {onReset ? (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={onReset}
            >
              {t.common.reset}
            </button>
          ) : null}
          {actions}
        </div>
      </div>
      {timeRange !== undefined && onTimeRangeChange ? (
        <div className="preset-group">
          {rangeOptions.map((opt) => (
            <button
              key={opt.key}
              type="button"
              className={`chip${timeRange === opt.key ? " active" : ""}`}
              onClick={() => onTimeRangeChange(opt.key)}
            >
              {opt.label}
            </button>
          ))}
        </div>
      ) : null}
    </form>
  );
}
