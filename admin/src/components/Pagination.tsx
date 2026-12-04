import { useI18n } from "../lib/i18n";
import { IconChevronLeft, IconChevronRight } from "./Icons";

interface PaginationProps {
  total: number;
  limit: number;
  offset: number;
  loading?: boolean;
  pageSizes?: number[];
  onChange: (nextOffset: number, nextLimit: number) => void;
}

export function Pagination({
  total,
  limit,
  offset,
  loading = false,
  pageSizes = [25, 50, 100],
  onChange,
}: PaginationProps) {
  const { t } = useI18n();
  const safeLimit = Math.max(1, limit);
  const totalPages = Math.max(1, Math.ceil(total / safeLimit));
  const currentPage = Math.min(totalPages, Math.floor(offset / safeLimit) + 1);
  const hasPrev = offset > 0;
  const hasNext = offset + safeLimit < total;

  return (
    <div className="pagination">
      <div className="pagination-meta">
        <span className="small muted num">
          {t.common.totalItems.replace("{total}", String(total))}
        </span>
        <span className="small muted num">
          {t.common.pageOf
            .replace("{page}", String(currentPage))
            .replace("{pages}", String(totalPages))}
        </span>
      </div>
      <div className="pagination-controls">
        <select
          className="select select-sm"
          value={safeLimit}
          disabled={loading}
          aria-label={t.common.perPage.replace("{n}", String(safeLimit))}
          onChange={(e) => {
            const nextLim = Number(e.target.value) || safeLimit;
            onChange(0, nextLim);
          }}
        >
          {pageSizes.map((size) => (
            <option key={size} value={size}>
              {t.common.perPage.replace("{n}", String(size))}
            </option>
          ))}
        </select>
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          disabled={!hasPrev || loading}
          onClick={() => onChange(Math.max(0, offset - safeLimit), safeLimit)}
        >
          <IconChevronLeft />
          <span>{t.common.prev}</span>
        </button>
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          disabled={!hasNext || loading}
          onClick={() => onChange(offset + safeLimit, safeLimit)}
        >
          <span>{t.common.next}</span>
          <IconChevronRight />
        </button>
      </div>
    </div>
  );
}
