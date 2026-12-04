import { useCallback, useEffect, useState } from "react";
import { BatchActionBar } from "../../components/BatchActionBar";
import { FilterBar } from "../../components/FilterBar";
import { IconRefresh, IconTrash } from "../../components/Icons";
import { ConfirmModal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import {
  formatBitrateBps,
  formatBytes,
  formatControlCode,
  formatUptime,
} from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { ActiveSessionSnapshot, AdminRelayNode } from "../../lib/types";

export function SessionsPage() {
  const { t } = useI18n();
  const { toast } = useToast();

  const [sessions, setSessions] = useState<ActiveSessionSnapshot[]>([]);
  const [nodes, setNodes] = useState<AdminRelayNode[]>([]);
  const [searchInput, setSearchInput] = useState("");
  const [appliedSearch, setAppliedSearch] = useState("");
  const [pathMode, setPathMode] = useState("all");
  const [throttled, setThrottled] = useState("all");
  const [nodeId, setNodeId] = useState("all");
  const [sort, setSort] = useState("bps_desc");

  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [batchKickOpen, setBatchKickOpen] = useState(false);

  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [kicking, setKicking] = useState<ActiveSessionSnapshot | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(
    async (silent = false) => {
      if (!silent) setLoading(true);
      try {
        const res = await api.adminListSessions({
          q: appliedSearch || undefined,
          pathMode: pathMode === "all" ? undefined : pathMode,
          throttled: throttled === "all" ? undefined : throttled,
          nodeId: nodeId === "all" ? undefined : nodeId,
          sort: sort || undefined,
        });
        setSessions(res.sessions);
        setSelectedIds((prev) => {
          if (prev.length === 0) return prev;
          const alive = new Set(res.sessions.map((s) => s.sessionId));
          return prev.filter((id) => alive.has(id));
        });
        setError(null);
      } catch (err) {
        setError(apiErrorMessage(err, t));
      } finally {
        setLoading(false);
      }
    },
    [appliedSearch, pathMode, throttled, nodeId, sort, t]
  );

  useEffect(() => {
    void api.adminListNodes().then((r) => setNodes(r.nodes)).catch(() => {});
  }, []);

  useEffect(() => {
    void load(false);
  }, [load]);

  useEffect(() => {
    if (!autoRefresh) return;
    const timer = window.setInterval(() => {
      void load(true);
    }, 5000);
    return () => window.clearInterval(timer);
  }, [autoRefresh, load]);

  const handleSearch = () => {
    setAppliedSearch(searchInput.trim());
  };

  const handleReset = () => {
    setSearchInput("");
    setAppliedSearch("");
    setPathMode("all");
    setThrottled("all");
    setNodeId("all");
    setSort("bps_desc");
  };

  const toggleSelect = (id: string) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id]
    );
  };

  const allSelected =
    sessions.length > 0 && sessions.every((s) => selectedIds.includes(s.sessionId));

  const toggleSelectAll = () => {
    if (allSelected) {
      setSelectedIds([]);
    } else {
      setSelectedIds(sessions.map((s) => s.sessionId));
    }
  };

  const handleKick = async () => {
    if (!kicking) return;
    setBusy(true);
    try {
      await api.adminKickSession(kicking.sessionId);
      setKicking(null);
      toast(t.sessions.kickedToast, "good");
      await load(false);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const handleBatchKick = async () => {
    if (selectedIds.length === 0) return;
    setBusy(true);
    try {
      const res = await api.adminBatchKickSessions(selectedIds);
      setBatchKickOpen(false);
      setSelectedIds([]);
      toast(
        t.sessions.batchKickToast
          .replace("{kicked}", String(res.kicked))
          .replace("{skipped}", String(res.skipped)),
        "good"
      );
      await load(false);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t.sessions.title}</h1>
          <p className="page-desc">{t.sessions.desc}</p>
        </div>
        <div className="page-actions">
          <div className="switch-row">
            <button
              type="button"
              role="switch"
              aria-checked={autoRefresh}
              className={`switch${autoRefresh ? " on" : ""}`}
              onClick={() => setAutoRefresh((v) => !v)}
              aria-label={t.common.autoRefresh5s}
            />
            <span className="small muted">{t.common.autoRefresh5s}</span>
          </div>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void load(false)}
          >
            <IconRefresh />
            <span>{t.common.refresh}</span>
          </button>
        </div>
      </div>

      <div className="card">
        <FilterBar onSubmit={handleSearch} onReset={handleReset}>
          <div className="search-box">
            <input
              className="input input-sm"
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
              placeholder={t.sessions.searchPlaceholder}
              aria-label={t.common.search}
            />
          </div>
          <select
            className="select select-sm"
            value={pathMode}
            onChange={(e) => setPathMode(e.target.value)}
          >
            <option value="all">{t.sessions.pathAll}</option>
            <option value="relayed">{t.sessions.pathRelayed}</option>
            <option value="direct">{t.sessions.pathDirect}</option>
            <option value="starting">{t.sessions.pathStarting}</option>
          </select>
          <select
            className="select select-sm"
            value={throttled}
            onChange={(e) => setThrottled(e.target.value)}
          >
            <option value="all">{t.sessions.throttledAll}</option>
            <option value="yes">{t.sessions.throttledYes}</option>
            <option value="no">{t.sessions.throttledNo}</option>
          </select>
          <select
            className="select select-sm"
            value={nodeId}
            onChange={(e) => setNodeId(e.target.value)}
          >
            <option value="all">{t.sessions.nodeAll}</option>
            <option value="__center__">{t.nodes.centerNode}</option>
            {nodes.map((n) => (
              <option key={n.id} value={n.id}>
                {n.name}
              </option>
            ))}
          </select>
          <select
            className="select select-sm"
            value={sort}
            onChange={(e) => setSort(e.target.value)}
          >
            <option value="">{t.sessions.sortDefault}</option>
            <option value="bps_desc">{t.sessions.sortBpsDesc}</option>
            <option value="bytes_desc">{t.sessions.sortBytesDesc}</option>
            <option value="duration_desc">{t.sessions.sortDurationDesc}</option>
            <option value="started_desc">{t.sessions.sortStartedDesc}</option>
          </select>
        </FilterBar>

        <BatchActionBar
          count={selectedIds.length}
          onClear={() => setSelectedIds([])}
        >
          <button
            type="button"
            className="btn btn-danger btn-sm"
            onClick={() => setBatchKickOpen(true)}
          >
            <IconTrash />
            <span>{t.sessions.batchKick}</span>
          </button>
        </BatchActionBar>

        {error ? (
          <div className="alert alert-danger" style={{ marginBottom: "14px" }}>
            {error}
          </div>
        ) : null}

        {loading && sessions.length === 0 ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : sessions.length === 0 ? (
          <div className="empty-state">{t.common.empty}</div>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th className="table-check-col">
                    <input
                      type="checkbox"
                      className="table-check"
                      checked={allSelected}
                      onChange={toggleSelectAll}
                      aria-label={t.common.selectAll}
                    />
                  </th>
                  <th>{t.sessions.colSession}</th>
                  <th>{t.sessions.colHost}</th>
                  <th>{t.sessions.colController}</th>
                  <th>{t.sessions.colNode}</th>
                  <th>{t.sessions.colAttributes}</th>
                  <th>{t.sessions.colCurrentBps}</th>
                  <th>{t.sessions.colDuration}</th>
                  <th>{t.sessions.colTraffic}</th>
                  <th>{t.common.actions}</th>
                </tr>
              </thead>
              <tbody>
                {sessions.map((s) => (
                  <tr key={s.sessionId}>
                    <td className="table-check-col">
                      <input
                        type="checkbox"
                        className="table-check"
                        checked={selectedIds.includes(s.sessionId)}
                        onChange={() => toggleSelect(s.sessionId)}
                        aria-label={s.sessionId}
                      />
                    </td>
                    <td>
                      <div className="mono small">{s.sessionId}</div>
                      <span
                        className={`badge ${
                          s.pathMode === "direct" ? "badge-teal" : "badge-neutral"
                        }`}
                        style={{ marginTop: "4px" }}
                      >
                        {s.pathMode}
                      </span>
                    </td>
                    <td>
                      <div style={{ fontWeight: 600 }}>{s.hostName || "—"}</div>
                      <div className="mono small muted num">
                        {formatControlCode(s.hostCode)}
                      </div>
                    </td>
                    <td>
                      <div>
                        {s.controllerName || "—"}
                        {s.controllerUsername ? (
                          <span className="mono small muted">
                            {" "}
                            (@{s.controllerUsername})
                          </span>
                        ) : null}
                      </div>
                      <div className="mono small muted">{s.controllerIp}</div>
                    </td>
                    <td>
                      <span className="badge badge-neutral">
                        {s.relayNodeName ||
                          (s.relayNodeId === "__center__" || !s.relayNodeId
                            ? t.nodes.centerNode
                            : s.relayNodeId)}
                      </span>
                    </td>
                    <td>
                      <div style={{ display: "flex", gap: "6px", flexWrap: "wrap" }}>
                        {s.sameAccount ? (
                          <span className="badge badge-teal">
                            {t.sessions.badgeSameAccount}
                          </span>
                        ) : null}
                        {s.guestThrottled ? (
                          <span className="badge badge-warn">
                            {t.sessions.badgeGuestThrottled}
                          </span>
                        ) : null}
                        {!s.sameAccount && !s.guestThrottled ? (
                          <span className="badge badge-accent">
                            {t.sessions.badgeAuthenticated}
                          </span>
                        ) : null}
                      </div>
                    </td>
                    <td
                      className={`mono num${s.currentBps > 0 ? " bps-active" : " muted"}`}
                    >
                      {formatBitrateBps(s.currentBps)}
                    </td>
                    <td className="num">{formatUptime(s.durationSecs)}</td>
                    <td className="num small">
                      {formatBytes(s.relayBytes)} / {formatBytes(s.fileBytes)}
                    </td>
                    <td>
                      <button
                        type="button"
                        className="btn btn-danger btn-sm"
                        onClick={() => setKicking(s)}
                      >
                        <IconTrash />
                        <span>{t.sessions.kickBtn}</span>
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>

      <ConfirmModal
        open={kicking !== null}
        title={t.sessions.kickTitle}
        body={t.sessions.kickBody.replace("{id}", kicking?.sessionId ?? "")}
        confirmLabel={t.sessions.kickBtn}
        busy={busy}
        onConfirm={handleKick}
        onClose={() => setKicking(null)}
      />

      <ConfirmModal
        open={batchKickOpen}
        title={t.sessions.batchKickTitle}
        body={t.sessions.batchKickBody.replace("{n}", String(selectedIds.length))}
        confirmLabel={t.sessions.batchKick}
        busy={busy}
        onConfirm={handleBatchKick}
        onClose={() => setBatchKickOpen(false)}
      />
    </div>
  );
}
