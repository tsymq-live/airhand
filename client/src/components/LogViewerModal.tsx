import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, toProblem, type LogSourceId, type LogsSnapshot } from "../lib/api";
import { useT } from "../lib/i18n";
import { classifyLogLine, filterLogLines, formatBytes, type LogLevelFilter } from "../lib/logs";
import { problemText } from "../lib/messages";
import { store } from "../lib/store";
import { IconCheck, IconClose, IconCopy, IconDownload, IconFolder, IconRefresh, IconSearch, IconTrash } from "./Icons";

const SOURCES: readonly LogSourceId[] = ["all", "host", "app", "service"];
const LEVELS: readonly LogLevelFilter[] = ["all", "warn", "error"];

export function LogViewerModal() {
  const t = useT();
  const logsApi = api.logs;
  const [source, setSource] = useState<LogSourceId>("all");
  const [level, setLevel] = useState<LogLevelFilter>("all");
  const [query, setQuery] = useState("");
  const [snap, setSnap] = useState<LogsSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [exporting, setExporting] = useState(false);
  const [exportedPath, setExportedPath] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [clearConfirm, setClearConfirm] = useState(false);

  const viewportRef = useRef<HTMLDivElement>(null);
  const shouldScrollRef = useRef(true);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const clearTimerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const loadLogs = useCallback(async (src: LogSourceId) => {
    if (!logsApi) return;
    setLoading(true);
    setError(null);
    shouldScrollRef.current = true;
    try {
      const next = await logsApi.read(src);
      setSnap(next);
    } catch (e) {
      setError(t("logs.loadError", { detail: problemText(toProblem(e)) }));
    } finally {
      setLoading(false);
    }
  }, [logsApi, t]);

  useEffect(() => {
    void loadLogs(source);
  }, [loadLogs, source]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        store.closeLogViewer();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      clearTimeout(copyTimerRef.current);
      clearTimeout(clearTimerRef.current);
    };
  }, []);

  const filtered = useMemo(
    () => filterLogLines(snap?.content ?? "", level, query),
    [snap?.content, level, query],
  );

  useEffect(() => {
    if (!shouldScrollRef.current) return;
    shouldScrollRef.current = false;
    const el = viewportRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [filtered.lines]);

  if (!logsApi) return null;

  const availableSources = snap && snap.sources.length > 1
    ? SOURCES.filter((id) => id === "all" || snap.sources.some((s) => s.id === id))
    : [];

  const handleCopy = async () => {
    const text = filtered.lines.join("\n");
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => setCopied(false), 1800);
    } catch {
      // Ignore clipboard failures on locked/restricted environments
    }
  };

  const handleExport = async () => {
    setExporting(true);
    setError(null);
    try {
      const res = await logsApi.export(source);
      setExportedPath(res.path);
    } catch (e) {
      setError(t("logs.exportError", { detail: problemText(toProblem(e)) }));
    } finally {
      setExporting(false);
    }
  };

  const handleClear = async () => {
    if (!clearConfirm) {
      setClearConfirm(true);
      clearTimeout(clearTimerRef.current);
      clearTimerRef.current = setTimeout(() => setClearConfirm(false), 4000);
      return;
    }
    clearTimeout(clearTimerRef.current);
    setClearConfirm(false);
    setClearing(true);
    setError(null);
    shouldScrollRef.current = true;
    try {
      const next = await logsApi.clear();
      setSnap(next);
      setExportedPath(null);
    } catch (e) {
      setError(t("logs.loadError", { detail: problemText(toProblem(e)) }));
    } finally {
      setClearing(false);
    }
  };

  const usedText = formatBytes(snap?.totalBytes ?? 0);
  const maxText = formatBytes(snap?.maxBytes ?? 5 * 1024 * 1024);

  return (
    <div
      className="modal-backdrop"
      data-tauri-drag-region="false"
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) store.closeLogViewer();
      }}
    >
      <div className="modal log-modal" role="dialog" aria-modal="true" aria-labelledby="log-modal-title">
        <div className="log-modal-head">
          <div className="log-modal-title-row">
            <h3 id="log-modal-title">{t("logs.title")}</h3>
            <span className="log-usage-badge">
              {t("logs.usage", { used: usedText, max: maxText })}
            </span>
          </div>
          <button
            type="button"
            className="log-close-btn"
            aria-label={t("logs.close")}
            data-tooltip={t("logs.close")}
            onClick={() => store.closeLogViewer()}
          >
            <IconClose size={16} />
          </button>
        </div>

        {snap?.logDir && (
          <div className="log-modal-meta">
            <span className="log-dir-path" data-tooltip={snap.logDir}>{snap.logDir}</span>
            <button
              type="button"
              className="chip-btn"
              onClick={() => void logsApi.reveal("logDir").catch(() => {})}
            >
              <IconFolder size={13} />
              <span>{t("logs.openDir")}</span>
            </button>
          </div>
        )}

        <div className="log-toolbar">
          {availableSources.length > 0 && (
            <div className="log-pills" role="group">
              {availableSources.map((id) => (
                <button
                  key={id}
                  type="button"
                  className={`log-pill ${source === id ? "active" : ""}`}
                  onClick={() => setSource(id)}
                >
                  {t(`logs.source.${id}`)}
                </button>
              ))}
            </div>
          )}

          <div className="log-pills" role="group">
            {LEVELS.map((lv) => (
              <button
                key={lv}
                type="button"
                className={`log-pill ${level === lv ? "active" : ""}`}
                onClick={() => setLevel(lv)}
              >
                {t(`logs.level.${lv}`)}
              </button>
            ))}
          </div>

          <div className="log-search">
            <IconSearch size={14} className="log-search-icon" />
            <input
              type="search"
              value={query}
              placeholder={t("logs.searchPlaceholder")}
              onChange={(e) => setQuery(e.target.value)}
            />
          </div>
        </div>

        {(snap?.truncated || filtered.clipped) && (
          <div className="log-notice">
            {snap?.truncated && (
              <span>
                {t("logs.truncatedHint", {
                  shown: formatBytes(snap.returnedBytes),
                  total: usedText,
                })}
              </span>
            )}
            {filtered.clipped && (
              <span>
                {t("logs.clippedLinesHint", {
                  shown: filtered.lines.length,
                  total: filtered.totalMatched,
                })}
              </span>
            )}
          </div>
        )}

        <div ref={viewportRef} className="log-viewport">
          {loading && !snap ? (
            <div className="log-empty">{t("logs.loading")}</div>
          ) : filtered.lines.length === 0 ? (
            <div className="log-empty">{t("logs.empty")}</div>
          ) : (
            <pre className="log-pre">
              {filtered.lines.map((line, i) => {
                const sev = classifyLogLine(line);
                return (
                  <div key={i} className={`log-line ${sev !== "info" ? sev : ""}`}>
                    {line}
                  </div>
                );
              })}
            </pre>
          )}
        </div>

        {error && <div className="log-status error">{error}</div>}
        {exportedPath && (
          <div className="log-status ok">
            <span className="log-status-text" data-tooltip={exportedPath}>
              {t("logs.exportedTo", { path: exportedPath })}
            </span>
            <button
              type="button"
              className="chip-btn"
              onClick={() => void logsApi.reveal("lastExport").catch(() => {})}
            >
              <IconFolder size={13} />
              <span>{t("logs.openExportDir")}</span>
            </button>
          </div>
        )}

        <div className="log-modal-foot">
          <div className="log-foot-left">
            <button
              type="button"
              className="chip-btn"
              disabled={loading}
              onClick={() => void loadLogs(source)}
            >
              <IconRefresh size={13} />
              <span>{t("logs.refresh")}</span>
            </button>
            <button
              type="button"
              className={`chip-btn ${clearConfirm ? "danger" : ""}`}
              disabled={clearing}
              onClick={() => void handleClear()}
            >
              <IconTrash size={13} />
              <span>
                {clearing ? t("logs.clearing") : clearConfirm ? t("logs.clearConfirm") : t("logs.clear")}
              </span>
            </button>
          </div>
          <div className="log-foot-right">
            <button
              type="button"
              className="chip-btn"
              disabled={filtered.lines.length === 0}
              onClick={() => void handleCopy()}
            >
              {copied ? <IconCheck size={13} /> : <IconCopy size={13} />}
              <span>{copied ? t("logs.copied") : t("logs.copy")}</span>
            </button>
            <button
              type="button"
              className="chip-btn accent log-export-btn"
              disabled={exporting}
              onClick={() => void handleExport()}
            >
              <IconDownload size={14} />
              <span>{exporting ? t("logs.exporting") : t("logs.export")}</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
