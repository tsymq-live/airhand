import { useCallback, useEffect, useState, type FormEvent } from "react";
import { Drawer } from "../../components/Drawer";
import {
  IconCopy,
  IconEdit,
  IconEye,
  IconPlus,
  IconPower,
  IconRefresh,
  IconTrash,
} from "../../components/Icons";
import { ConfirmModal, Modal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import {
  buildRelayDockerCompose,
  buildRelayDockerRun,
  calcUtilizationPct,
  formatBitrateBps,
  formatBytes,
  formatTimestamp,
} from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type {
  ActiveSessionSnapshot,
  AdminRelayNode,
  CreateNodeResponse,
  NodesSummary,
  ServerMode,
} from "../../lib/types";

async function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // fall through
    }
  }
  try {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

export function NodesPage() {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [nodes, setNodes] = useState<AdminRelayNode[]>([]);
  const [summary, setSummary] = useState<NodesSummary>({
    total: 0,
    online: 0,
    draining: 0,
    offline: 0,
    totalBps: 0,
    totalActiveSessions: 0,
  });
  const [serverMode, setServerMode] = useState<ServerMode>("full");
  const [controlUrl, setControlUrl] = useState<string>("");
  const [controlCertFp, setControlCertFp] = useState<string>("");

  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [busy, setBusy] = useState(false);

  // Create modal
  const [createOpen, setCreateOpen] = useState(false);
  const [cName, setCName] = useState("");
  const [cRegion, setCRegion] = useState("");
  const [cPublicAddr, setCPublicAddr] = useState("");
  const [cWeight, setCWeight] = useState("100");
  const [cMaxBw, setCMaxBw] = useState("0");
  const [cMaxSess, setCMaxSess] = useState("500");

  // Edit modal
  const [editing, setEditing] = useState<AdminRelayNode | null>(null);
  const [eName, setEName] = useState("");
  const [eRegion, setERegion] = useState("");
  const [ePublicAddr, setEPublicAddr] = useState("");
  const [eWeight, setEWeight] = useState("100");
  const [eMaxBw, setEMaxBw] = useState("0");
  const [eMaxSess, setEMaxSess] = useState("500");
  const [eDisabled, setEDisabled] = useState(false);

  // One-time deployment credentials modal (created or token reset)
  const [deployCreds, setDeployCreds] = useState<CreateNodeResponse | null>(null);
  const [snippetTab, setSnippetTab] = useState<"run" | "compose">("run");

  // Node detail drawer
  const [detailNode, setDetailNode] = useState<AdminRelayNode | null>(null);
  const [detailSessions, setDetailSessions] = useState<ActiveSessionSnapshot[]>([]);
  const [detailLoading, setDetailLoading] = useState(false);

  // Confirms
  const [resetting, setResetting] = useState<AdminRelayNode | null>(null);
  const [deleting, setDeleting] = useState<AdminRelayNode | null>(null);

  const load = useCallback(
    async (silent = false) => {
      if (!silent) setLoading(true);
      try {
        const res = await api.adminListNodes();
        setNodes(res.nodes);
        setSummary(res.summary);
        setServerMode(res.serverMode);
        setControlUrl(res.controlUrl || window.location.origin);
        setControlCertFp(res.controlCertFp || "");
        setError(null);
      } catch (err) {
        setError(apiErrorMessage(err, t));
      } finally {
        setLoading(false);
      }
    },
    [t],
  );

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

  const openDetail = async (node: AdminRelayNode) => {
    setDetailNode(node);
    setDetailLoading(true);
    try {
      const res = await api.adminNodeDetail(node.id);
      setDetailNode(res.node);
      setDetailSessions(res.activeSessions);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setDetailLoading(false);
    }
  };

  const handleCopy = async (txt: string) => {
    const ok = await copyText(txt);
    toast(ok ? t.common.copied : t.common.copyFailed, ok ? "good" : "danger");
  };

  const handleCreate = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    try {
      const weight = Number.parseInt(cWeight, 10);
      const maxBandwidthMbps = Number.parseInt(cMaxBw, 10);
      const maxSessions = Number.parseInt(cMaxSess, 10);
      const res = await api.adminCreateNode({
        name: cName.trim(),
        region: cRegion.trim(),
        publicAddr: cPublicAddr.trim(),
        weight: Number.isFinite(weight) ? weight : 100,
        maxBandwidthMbps: Number.isFinite(maxBandwidthMbps) ? maxBandwidthMbps : 0,
        maxSessions: Number.isFinite(maxSessions) ? maxSessions : 500,
      });
      setCreateOpen(false);
      setCName("");
      setCRegion("");
      setCPublicAddr("");
      setCWeight("100");
      setCMaxBw("0");
      setCMaxSess("500");
      setSnippetTab("run");
      setDeployCreds(res);
      toast(t.nodes.createdToast, "good");
      await load(true);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const openEdit = (n: AdminRelayNode) => {
    setEditing(n);
    setEName(n.name);
    setERegion(n.region);
    setEPublicAddr(n.publicAddr);
    setEWeight(String(n.weight));
    setEMaxBw(String(n.maxBandwidthMbps));
    setEMaxSess(String(n.maxSessions));
    setEDisabled(n.disabled);
  };

  const handleEdit = async (e: FormEvent) => {
    e.preventDefault();
    if (!editing) return;
    setBusy(true);
    try {
      const weight = Number.parseInt(eWeight, 10);
      const maxBandwidthMbps = Number.parseInt(eMaxBw, 10);
      const maxSessions = Number.parseInt(eMaxSess, 10);
      await api.adminUpdateNode(editing.id, {
        name: eName.trim(),
        region: eRegion.trim(),
        publicAddr: ePublicAddr.trim(),
        weight: Number.isFinite(weight) ? weight : editing.weight,
        maxBandwidthMbps: Number.isFinite(maxBandwidthMbps)
          ? maxBandwidthMbps
          : editing.maxBandwidthMbps,
        maxSessions: Number.isFinite(maxSessions) ? maxSessions : editing.maxSessions,
        disabled: eDisabled,
      });
      setEditing(null);
      toast(t.nodes.updatedToast, "good");
      await load(true);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const handleToggleDrain = async (n: AdminRelayNode) => {
    setBusy(true);
    try {
      await api.adminDrainNode(n.id, !n.draining);
      toast(!n.draining ? t.nodes.drainedToast : t.nodes.resumedToast, "good");
      await load(true);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const handleResetToken = async () => {
    if (!resetting) return;
    setBusy(true);
    try {
      const res = await api.adminResetNodeToken(resetting.id);
      setResetting(null);
      setSnippetTab("run");
      setDeployCreds(res);
      toast(t.nodes.tokenResetToast, "good");
      await load(true);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const handleDelete = async () => {
    if (!deleting) return;
    setBusy(true);
    try {
      await api.adminDeleteNode(deleting.id);
      setDeleting(null);
      toast(t.nodes.deletedToast, "good");
      await load(true);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const handleKickDetailSession = async (sessionId: string) => {
    setBusy(true);
    try {
      await api.adminKickSession(sessionId);
      toast(t.sessions.kickedToast, "good");
      if (detailNode) {
        const res = await api.adminNodeDetail(detailNode.id);
        setDetailNode(res.node);
        setDetailSessions(res.activeSessions);
      }
      await load(true);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const statusBadge = (n: AdminRelayNode) => {
    if (n.disabled) {
      return <span className="badge badge-danger">{t.common.disabled}</span>;
    }
    if (!n.connected || n.status === "offline") {
      return <span className="badge badge-neutral">{t.common.offline}</span>;
    }
    if (n.draining || n.status === "draining") {
      return <span className="badge badge-warn">{t.nodes.statusDraining}</span>;
    }
    return <span className="badge badge-good">{t.common.online}</span>;
  };

  const meterClass = (pct: number | null) => {
    if (pct === null) return "meter-fill";
    if (pct >= 90) return "meter-fill danger";
    if (pct >= 70) return "meter-fill warn";
    return "meter-fill";
  };

  const snippetText = deployCreds
    ? snippetTab === "run"
      ? buildRelayDockerRun({
          name: deployCreds.node.name,
          controlUrl: deployCreds.controlUrl || controlUrl || window.location.origin,
          controlCertFp: deployCreds.controlCertFp || controlCertFp,
          nodeToken: deployCreds.nodeToken,
          publicAddr: deployCreds.node.publicAddr,
          region: deployCreds.node.region,
        })
      : buildRelayDockerCompose({
          name: deployCreds.node.name,
          controlUrl: deployCreds.controlUrl || controlUrl || window.location.origin,
          controlCertFp: deployCreds.controlCertFp || controlCertFp,
          nodeToken: deployCreds.nodeToken,
          publicAddr: deployCreds.node.publicAddr,
          region: deployCreds.node.region,
        })
    : "";

  return (
    <div>
      <div className="page-header">
        <div>
          <div style={{ display: "flex", alignItems: "center", gap: "10px", flexWrap: "wrap" }}>
            <h1 className="page-title">{t.nodes.title}</h1>
            <span className="badge badge-teal mono">{serverMode}</span>
          </div>
          <p className="page-desc">{t.nodes.desc}</p>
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
          <button
            type="button"
            className="btn btn-primary btn-sm"
            onClick={() => setCreateOpen(true)}
          >
            <IconPlus />
            <span>{t.nodes.createBtn}</span>
          </button>
        </div>
      </div>

      <div className="kpi-grid" style={{ marginBottom: "18px" }}>
        <div className="kpi-card">
          <div className="kpi-label">{t.nodes.kpiOnline}</div>
          <div className="kpi-value num">{summary.online}</div>
          <div className="kpi-sub">
            {t.common.totalItems.replace("{total}", String(summary.total))}
          </div>
        </div>
        <div className="kpi-card">
          <div className="kpi-label">{t.nodes.kpiDraining}</div>
          <div className="kpi-value num">{summary.draining}</div>
          <div className="kpi-sub">{t.nodes.kpiDrainingHint}</div>
        </div>
        <div className="kpi-card">
          <div className="kpi-label">{t.nodes.kpiOffline}</div>
          <div className="kpi-value num">{summary.offline}</div>
          <div className="kpi-sub">{t.nodes.kpiOfflineHint}</div>
        </div>
        <div className="kpi-card">
          <div className="kpi-label">{t.nodes.kpiClusterBps}</div>
          <div className="kpi-value num">{formatBitrateBps(summary.totalBps)}</div>
          <div className="kpi-sub num">
            {t.nodes.kpiActiveSessions.replace("{n}", String(summary.totalActiveSessions))}
          </div>
        </div>
      </div>

      {error ? (
        <div className="alert alert-danger" style={{ marginBottom: "14px" }}>
          {error}
        </div>
      ) : null}

      <div className="card">
        {loading && nodes.length === 0 ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : nodes.length === 0 ? (
          <div className="empty-state">{t.nodes.emptyState}</div>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>{t.nodes.colName}</th>
                  <th>{t.nodes.colStatus}</th>
                  <th>{t.nodes.colEndpoint}</th>
                  <th>{t.nodes.colBandwidth}</th>
                  <th>{t.nodes.colSessions}</th>
                  <th>{t.nodes.colHeartbeat}</th>
                  <th>{t.common.actions}</th>
                </tr>
              </thead>
              <tbody>
                {nodes.map((n) => {
                  const bwPct =
                    n.maxBandwidthMbps > 0
                      ? calcUtilizationPct(n.currentBps * 8, n.maxBandwidthMbps * 1_000_000)
                      : null;
                  const sessPct = calcUtilizationPct(n.activeSessions, n.maxSessions);
                  return (
                    <tr key={n.id}>
                      <td>
                        <div style={{ fontWeight: 600 }}>{n.name}</div>
                        <div className="small muted">
                          {n.region || "—"} · {t.nodes.weightLabel} {n.weight}
                        </div>
                      </td>
                      <td>{statusBadge(n)}</td>
                      <td>
                        <div className="mono small">{n.publicAddr || "—"}</div>
                        <div className="mono small muted">
                          {n.version ? `v${n.version}` : "—"}
                        </div>
                      </td>
                      <td>
                        <div className="meter-stack">
                          <div className="mono small num">
                            {formatBitrateBps(n.currentBps)} /{" "}
                            {n.maxBandwidthMbps > 0 ? `${n.maxBandwidthMbps} Mbps` : t.common.unlimited}
                          </div>
                          {bwPct !== null ? (
                            <div className="meter-bar" title={`${bwPct}%`}>
                              <div className={meterClass(bwPct)} style={{ width: `${bwPct}%` }} />
                            </div>
                          ) : null}
                        </div>
                      </td>
                      <td>
                        <div className="meter-stack">
                          <div className="mono small num">
                            {n.activeSessions} / {n.maxSessions}
                          </div>
                          {sessPct !== null ? (
                            <div className="meter-bar" title={`${sessPct}%`}>
                              <div className={meterClass(sessPct)} style={{ width: `${sessPct}%` }} />
                            </div>
                          ) : null}
                        </div>
                      </td>
                      <td className="small muted num">
                        {formatTimestamp(n.lastHeartbeatAt, locale)}
                      </td>
                      <td>
                        <div style={{ display: "flex", gap: "6px", flexWrap: "wrap" }}>
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            onClick={() => void openDetail(n)}
                            title={t.common.viewDetail}
                          >
                            <IconEye />
                          </button>
                          <button
                            type="button"
                            className={`btn btn-sm ${n.draining ? "btn-primary" : "btn-secondary"}`}
                            disabled={busy}
                            onClick={() => void handleToggleDrain(n)}
                          >
                            <IconPower />
                            <span>{n.draining ? t.nodes.resumeBtn : t.nodes.drainBtn}</span>
                          </button>
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            onClick={() => openEdit(n)}
                            title={t.common.edit}
                          >
                            <IconEdit />
                          </button>
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            disabled={busy}
                            onClick={() => setResetting(n)}
                          >
                            {t.nodes.resetTokenBtn}
                          </button>
                          <button
                            type="button"
                            className="btn btn-danger btn-sm"
                            disabled={busy || n.connected}
                            title={n.connected ? t.nodes.deleteOnlineHint : t.common.delete}
                            onClick={() => setDeleting(n)}
                          >
                            <IconTrash />
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>

      {/* Create Node Modal */}
      <Modal
        open={createOpen}
        title={t.nodes.createTitle}
        onClose={() => !busy && setCreateOpen(false)}
      >
        <form className="form-stack" onSubmit={handleCreate}>
          <div className="field">
            <label className="field-label">{t.nodes.nameLabel}</label>
            <input
              className="input"
              required
              value={cName}
              onChange={(e) => setCName(e.target.value)}
              placeholder="hk-edge-1"
            />
          </div>
          <div className="grid-2">
            <div className="field">
              <label className="field-label">{t.nodes.regionLabel}</label>
              <input
                className="input"
                value={cRegion}
                onChange={(e) => setCRegion(e.target.value)}
                placeholder="ap-east"
              />
            </div>
            <div className="field">
              <label className="field-label">{t.nodes.publicAddrLabel}</label>
              <input
                className="input mono"
                value={cPublicAddr}
                onChange={(e) => setCPublicAddr(e.target.value)}
                placeholder="hk.example.com:4433"
              />
            </div>
          </div>
          <div className="grid-3">
            <div className="field">
              <label className="field-label">{t.nodes.weightLabel}</label>
              <input
                type="number"
                min={1}
                max={1000}
                className="input mono"
                value={cWeight}
                onChange={(e) => setCWeight(e.target.value)}
              />
            </div>
            <div className="field">
              <label className="field-label">{t.nodes.maxBwLabel}</label>
              <input
                type="number"
                min={0}
                className="input mono"
                value={cMaxBw}
                onChange={(e) => setCMaxBw(e.target.value)}
              />
            </div>
            <div className="field">
              <label className="field-label">{t.nodes.maxSessLabel}</label>
              <input
                type="number"
                min={1}
                max={100000}
                className="input mono"
                value={cMaxSess}
                onChange={(e) => setCMaxSess(e.target.value)}
              />
            </div>
          </div>
          <div className="modal-foot">
            <button
              type="button"
              className="btn btn-secondary"
              disabled={busy}
              onClick={() => setCreateOpen(false)}
            >
              {t.common.cancel}
            </button>
            <button type="submit" className="btn btn-primary" disabled={busy}>
              {busy ? t.common.creating : t.common.create}
            </button>
          </div>
        </form>
      </Modal>

      {/* Edit Node Modal */}
      <Modal
        open={editing !== null}
        title={t.nodes.editTitle}
        onClose={() => !busy && setEditing(null)}
      >
        <form className="form-stack" onSubmit={handleEdit}>
          <div className="field">
            <label className="field-label">{t.nodes.nameLabel}</label>
            <input
              className="input"
              required
              value={eName}
              onChange={(e) => setEName(e.target.value)}
            />
          </div>
          <div className="grid-2">
            <div className="field">
              <label className="field-label">{t.nodes.regionLabel}</label>
              <input
                className="input"
                value={eRegion}
                onChange={(e) => setERegion(e.target.value)}
              />
            </div>
            <div className="field">
              <label className="field-label">{t.nodes.publicAddrLabel}</label>
              <input
                className="input mono"
                value={ePublicAddr}
                onChange={(e) => setEPublicAddr(e.target.value)}
              />
            </div>
          </div>
          <div className="grid-3">
            <div className="field">
              <label className="field-label">{t.nodes.weightLabel}</label>
              <input
                type="number"
                min={1}
                max={1000}
                className="input mono"
                value={eWeight}
                onChange={(e) => setEWeight(e.target.value)}
              />
            </div>
            <div className="field">
              <label className="field-label">{t.nodes.maxBwLabel}</label>
              <input
                type="number"
                min={0}
                className="input mono"
                value={eMaxBw}
                onChange={(e) => setEMaxBw(e.target.value)}
              />
            </div>
            <div className="field">
              <label className="field-label">{t.nodes.maxSessLabel}</label>
              <input
                type="number"
                min={1}
                max={100000}
                className="input mono"
                value={eMaxSess}
                onChange={(e) => setEMaxSess(e.target.value)}
              />
            </div>
          </div>
          <label className="switch-row" style={{ marginTop: "4px" }}>
            <button
              type="button"
              role="switch"
              aria-checked={eDisabled}
              className={`switch${eDisabled ? " on" : ""}`}
              onClick={() => setEDisabled((v) => !v)}
            />
            <span>{t.nodes.disabledSwitch}</span>
          </label>
          <div className="modal-foot">
            <button
              type="button"
              className="btn btn-secondary"
              disabled={busy}
              onClick={() => setEditing(null)}
            >
              {t.common.cancel}
            </button>
            <button type="submit" className="btn btn-primary" disabled={busy}>
              {busy ? t.common.saving : t.common.save}
            </button>
          </div>
        </form>
      </Modal>

      {/* One-time Token & Docker Snippets Modal */}
      <Modal
        open={deployCreds !== null}
        title={t.nodes.deployTitle}
        maxWidth={680}
        onClose={() => setDeployCreds(null)}
        footer={
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setDeployCreds(null)}
          >
            {t.common.close}
          </button>
        }
      >
        {deployCreds ? (
          <div className="form-stack">
            <div className="alert alert-warn">{t.nodes.tokenOnceNotice}</div>
            <div className="field">
              <label className="field-label">{t.nodes.nodeTokenLabel}</label>
              <div className="copy-box">
                <code className="mono ellipsis">{deployCreds.nodeToken}</code>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={() => void handleCopy(deployCreds.nodeToken)}
                >
                  <IconCopy />
                  <span>{t.common.copy}</span>
                </button>
              </div>
            </div>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: "10px",
              }}
            >
              <div className="mode-pills">
                <button
                  type="button"
                  className={`mode-pill${snippetTab === "run" ? " active" : ""}`}
                  onClick={() => setSnippetTab("run")}
                >
                  docker run
                </button>
                <button
                  type="button"
                  className={`mode-pill${snippetTab === "compose" ? " active" : ""}`}
                  onClick={() => setSnippetTab("compose")}
                >
                  docker-compose.yml
                </button>
              </div>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => void handleCopy(snippetText)}
              >
                <IconCopy />
                <span>{t.nodes.copySnippet}</span>
              </button>
            </div>
            <pre className="code-snippet-box">{snippetText}</pre>
          </div>
        ) : null}
      </Modal>

      {/* Detail Drawer */}
      <Drawer
        open={detailNode !== null}
        title={detailNode?.name ?? ""}
        subtitle={detailNode?.id}
        onClose={() => setDetailNode(null)}
      >
        {detailNode ? (
          <>
            <div className="drawer-kv-grid">
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.nodes.colStatus}</div>
                <div className="drawer-kv-value">{statusBadge(detailNode)}</div>
              </div>
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.nodes.regionLabel}</div>
                <div className="drawer-kv-value">{detailNode.region || "—"}</div>
              </div>
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.nodes.publicAddrLabel}</div>
                <div className="drawer-kv-value mono">{detailNode.publicAddr || "—"}</div>
              </div>
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.nodes.colBandwidth}</div>
                <div className="drawer-kv-value mono num">
                  {formatBitrateBps(detailNode.currentBps)}
                </div>
              </div>
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.nodes.totalTrafficLabel}</div>
                <div className="drawer-kv-value small num">
                  {formatBytes(detailNode.relayTotalBytes)} / {formatBytes(detailNode.fileTotalBytes)}
                </div>
              </div>
              <div className="drawer-kv-item">
                <div className="drawer-kv-label">{t.nodes.colHeartbeat}</div>
                <div className="drawer-kv-value small num">
                  {formatTimestamp(detailNode.lastHeartbeatAt, locale)}
                </div>
              </div>
            </div>

            <div>
              <div className="field-label" style={{ marginBottom: "6px" }}>
                {t.nodes.certFpLabel}
              </div>
              <div className="copy-box">
                <code className="mono ellipsis">{detailNode.certFp || "—"}</code>
                {detailNode.certFp ? (
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={() => void handleCopy(detailNode.certFp)}
                  >
                    <IconCopy />
                  </button>
                ) : null}
              </div>
            </div>

            <div>
              <div className="field-label" style={{ marginBottom: "8px" }}>
                {t.nodes.detailSessionsTitle} ({detailSessions.length})
              </div>
              {detailLoading ? (
                <div className="empty-state">{t.common.loading}</div>
              ) : detailSessions.length === 0 ? (
                <div className="empty-state">{t.common.empty}</div>
              ) : (
                <div className="table-wrap">
                  <table className="table">
                    <thead>
                      <tr>
                        <th>{t.sessions.colSession}</th>
                        <th>{t.sessions.colHost}</th>
                        <th>{t.sessions.colCurrentBps}</th>
                        <th>{t.common.actions}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {detailSessions.map((s) => (
                        <tr key={s.sessionId}>
                          <td className="mono small">{s.sessionId}</td>
                          <td>{s.hostName || s.hostCode}</td>
                          <td className="mono num small">{formatBitrateBps(s.currentBps)}</td>
                          <td>
                            <button
                              type="button"
                              className="btn btn-danger btn-sm"
                              disabled={busy}
                              onClick={() => void handleKickDetailSession(s.sessionId)}
                            >
                              {t.sessions.kickBtn}
                            </button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </div>
          </>
        ) : null}
      </Drawer>

      <ConfirmModal
        open={resetting !== null}
        title={t.nodes.resetTokenTitle}
        body={t.nodes.resetTokenBody.replace("{name}", resetting?.name ?? "")}
        confirmLabel={t.nodes.resetTokenBtn}
        busy={busy}
        onConfirm={handleResetToken}
        onClose={() => setResetting(null)}
      />

      <ConfirmModal
        open={deleting !== null}
        title={t.nodes.deleteTitle}
        body={t.nodes.deleteBody.replace("{name}", deleting?.name ?? "")}
        confirmLabel={t.common.delete}
        busy={busy}
        onConfirm={handleDelete}
        onClose={() => setDeleting(null)}
      />
    </div>
  );
}
