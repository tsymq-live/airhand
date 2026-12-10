export type LogLevelFilter = "all" | "warn" | "error";
export type LogLineSeverity = "info" | "warn" | "error";

const LEVEL_PREFIX_RE = /^\S+\s+(ERROR|WARN|PANIC|INFO|DEBUG|TRACE)\b/;

export interface TapTrigger {
  tap(now?: number): boolean;
  reset(): void;
}

export function createTapTrigger(threshold = 5, maxGapMs = 1500): TapTrigger {
  let count = 0;
  let lastAt = 0;
  return {
    tap(now = Date.now()) {
      if (count > 0 && now - lastAt <= maxGapMs) {
        count += 1;
      } else {
        count = 1;
      }
      lastAt = now;
      if (count >= threshold) {
        count = 0;
        lastAt = 0;
        return true;
      }
      return false;
    },
    reset() {
      count = 0;
      lastAt = 0;
    },
  };
}

export function classifyLogLine(line: string): LogLineSeverity {
  const m = LEVEL_PREFIX_RE.exec(line);
  if (m) {
    if (m[1] === "ERROR" || m[1] === "PANIC") return "error";
    if (m[1] === "WARN") return "warn";
  }
  return "info";
}

export interface FilteredLogs {
  lines: string[];
  totalMatched: number;
  clipped: boolean;
}

export function filterLogLines(
  content: string,
  level: LogLevelFilter,
  query: string,
  maxLines = 3000,
): FilteredLogs {
  if (!content) {
    return { lines: [], totalMatched: 0, clipped: false };
  }
  const raw = content.split(/\r?\n/);
  if (raw.length > 0 && raw[raw.length - 1] === "") raw.pop();

  const needle = query.trim().toLowerCase();
  const matched: string[] = [];
  for (const line of raw) {
    const sev = classifyLogLine(line);
    if (level === "error" && sev !== "error") continue;
    if (level === "warn" && sev === "info") continue;
    if (needle && !line.toLowerCase().includes(needle)) continue;
    matched.push(line);
  }

  const totalMatched = matched.length;
  if (totalMatched > maxLines) {
    return {
      lines: matched.slice(totalMatched - maxLines),
      totalMatched,
      clipped: true,
    };
  }
  return { lines: matched, totalMatched, clipped: false };
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}
