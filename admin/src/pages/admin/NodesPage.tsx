import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { Drawer } from "../../components/Drawer";
import { IconCopy, IconEdit, IconEye, IconPlus, IconPower, IconRefresh, IconTrash } from "../../components/Icons";
import { ConfirmModal, Modal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { CopyBox, KvGrid, PageHeader, SwitchRow, useCopyToast } from "../../components/Ui";
import { api, isAbortError } from "../../lib/api";
import { buildRelayDockerCompose, buildRelayDockerRun, calcUtilizationPct, formatBitrateBps, formatBytes, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { ActiveSessionSnapshot, AdminRelayNode, CreateNodeResponse, NodesSummary, ServerMode } from "../../lib/types";

interface NodeFormState {
  editing: AdminRelayNode | null;
  name: string; region: string; publicAddr: string;
  weight: string; maxBw: string; maxSess: string; disabled: boolean;
}

const emptySummary: NodesSummary = { total: 0, online: 0, draining: 0, offline: 0, totalBps: 0, totalActiveSessions: 0 };

function parseNum(raw: string, fallback: number): number {
  const n = Number.parseInt(raw, 10);
  return Number.isFinite(n) ? n : fallback;
}

export function NodesPage() {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const copy = useCopyToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [nodes, setNodes] = useState<AdminRelayNode[]>([]);
  const [summary, setSummary] = useState<NodesSummary>(emptySummary);
  const [serverMode, setServerMode] = useState<ServerMode>("full");
  const [controlUrl, setControlUrl] = useState("");
  const [controlCertFp, setControlCertFp] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [busy, setBusy] = useState(false);

  const [nodeForm, setNodeForm] = useState<NodeFormState | null>(null);
  const [deployCreds, setDeployCreds] = useState<CreateNodeResponse | null>(null);
  const [snippetTab, setSnippetTab] = useState<"run" | "compose">("run");
  const [detailNode, setDetailNode] = useState<AdminRelayNode | null>(null);
  const [detailSessions, setDetailSessions] = useState<ActiveSessionSnapshot[]>([]);
  const [detailLoading, setDetailLoading] = useState(false);
  const [resetting, setResetting] = useState<AdminRelayNode | null>(null);
  const [deleting, setDeleting] = useState<AdminRelayNode | null>(null);

  const tRef = useRef(t);
  tRef.current = t;
  const listAbortRef = useRef<AbortController | null>(null);
  const listSeqRef = useRef(0);
  const inFlightRef = useRef(false);
  const detailAbortRef = useRef<AbortController | null>(null);
  const detailSeqRef = useRef(0);

  useEffect(() => () => {
    listAbortRef.current?.abort();
    detailAbortRef.current?.abort();
  }, []);

  const load = useCallback(async (silent = false) => {
    if (silent && inFlightRef.current) return;
    const seq = ++listSeqRef.current;
    listAbortRef.current?.abort();
    const ac = new AbortController();
    listAbortRef.current = ac;
    inFlightRef.current = true;
    if (!silent) setLoading(true);
    try {
      const res = await api.adminListNodes(ac.signal);
      if (seq !== listSeqRef.current) return;
      setNodes(res.nodes);
      setSummary(res.summary);
      setServerMode(res.serverMode);
      setControlUrl(res.controlUrl || window.location.origin);
      setControlCertFp(res.controlCertFp || "");
      setError(null);
    } catch (err) {
      if (isAbortError(err) || seq !== listSeqRef.current) return;
      setError(apiErrorMessage(err, tRef.current));
    } finally {
      if (seq === listSeqRef.current) {
        inFlightRef.current = false;
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => { void load(false); }, [load]);
  useEffect(() => {
    if (!autoRefresh) return;
    const timer = window.setInterval(() => void load(true), 5000);
    return () => window.clearInterval(timer);
  }, [autoRefresh, load]);

  const runAction = async (fn: () => Promise<void>, toastMsg?: string) => {
    setBusy(true);
    try {
      await fn();
      if (toastMsg) toast(toastMsg, "good");
      await load(true);
    } catch (err) { toast(apiErrorMessage(err, tRef.current), "danger"); }
    finally { setBusy(false); }
  };

  const openDetail = async (node: AdminRelayNode) => {
    const seq = ++detailSeqRef.current;
    detailAbortRef.current?.abort();
    const ac = new AbortController();
    detailAbortRef.current = ac;
    setDetailNode(node);
    setDetailSessions([]);
    setDetailLoading(true);
    try {
      const res = await api.adminNodeDetail(node.id, ac.signal);
      if (seq !== detailSeqRef.current) return;
      setDetailNode(res.node);
      setDetailSessions(res.activeSessions);
    } catch (err) {
      if (isAbortError(err) || seq !== detailSeqRef.current) return;
      toast(apiErrorMessage(err, tRef.current), "danger");
    } finally {
      if (seq === detailSeqRef.current) setDetailLoading(false);
    }
  };

  const openCreate = () => setNodeForm({
    editing: null, name: "", region: "", publicAddr: "", weight: "100", maxBw: "0", maxSess: "500", disabled: false,
  });

  const openEdit = (n: AdminRelayNode) => setNodeForm({
    editing: n, name: n.name, region: n.region, publicAddr: n.publicAddr,
    weight: String(n.weight), maxBw: String(n.maxBandwidthMbps), maxSess: String(n.maxSessions), disabled: n.disabled,
  });

  const handleSubmitForm = (e: FormEvent) => {
    e.preventDefault();
    if (!nodeForm) return;
    const { editing, name, region, publicAddr, weight, maxBw, maxSess, disabled } = nodeForm;
    if (editing) {
      void runAction(async () => {
        await api.adminUpdateNode(editing.id, {
          name: name.trim(), region: region.trim(), publicAddr: publicAddr.trim(),
          weight: parseNum(weight, editing.weight),
          maxBandwidthMbps: parseNum(maxBw, editing.maxBandwidthMbps),
          maxSessions: parseNum(maxSess, editing.maxSessions),
          disabled,
        });
        setNodeForm(null);
      }, t.nodes.updatedToast);
    } else {
      void runAction(async () => {
        const res = await api.adminCreateNode({
          name: name.trim(), region: region.trim(), publicAddr: publicAddr.trim(),
          weight: parseNum(weight, 100), maxBandwidthMbps: parseNum(maxBw, 0), maxSessions: parseNum(maxSess, 500),
        });
        setNodeForm(null);
        setSnippetTab("run");
        setDeployCreds(res);
      }, t.nodes.createdToast);
    }
  };

  const statusBadge = (n: AdminRelayNode) =>
    n.disabled ? <span className="badge badge-danger">{t.common.disabled}</span>
      : (!n.connected || n.status === "offline") ? <span className="badge badge-neutral">{t.common.offline}</span>
      : (n.draining || n.status === "draining") ? <span className="badge badge-warn">{t.nodes.statusDraining}</span>
      : <span className="badge badge-good">{t.common.online}</span>;

  const meterClass = (pct: number) => pct >= 90 ? "meter-fill danger" : pct >= 70 ? "meter-fill warn" : "meter-fill";

  const deployOpts = deployCreds ? {
    name: deployCreds.node.name,
    controlUrl: deployCreds.controlUrl || controlUrl || window.location.origin,
    controlCertFp: deployCreds.controlCertFp || controlCertFp,
    nodeToken: deployCreds.nodeToken,
    publicAddr: deployCreds.node.publicAddr,
    region: deployCreds.node.region,
  } : null;
  const snippetText = deployOpts
    ? (snippetTab === "run" ? buildRelayDockerRun(deployOpts) : buildRelayDockerCompose(deployOpts))
    : "";

  const kpis = [
    { label: t.nodes.kpiOnline, val: summary.online, sub: t.common.totalItems.replace("{total}", String(summary.total)) },
    { label: t.nodes.kpiDraining, val: summary.draining, sub: t.nodes.kpiDrainingHint },
    { label: t.nodes.kpiOffline, val: summary.offline, sub: t.nodes.kpiOfflineHint },
    { label: t.nodes.kpiClusterBps, val: formatBitrateBps(summary.totalBps), sub: t.nodes.kpiActiveSessions.replace("{n}", String(summary.totalActiveSessions)) },
  ];

  return (
    <div>
      <PageHeader title={t.nodes.title} desc={t.nodes.desc} badge={<span className="badge badge-teal mono">{serverMode}</span>}>
        <SwitchRow checked={autoRefresh} muted label={t.common.autoRefresh5s} onChange={setAutoRefresh} />
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void load(false)}><IconRefresh /><span>{t.common.refresh}</span></button>
        <button type="button" className="btn btn-primary btn-sm" onClick={openCreate}><IconPlus /><span>{t.nodes.createBtn}</span></button>
      </PageHeader>

      <div className="kpi-grid" style={{ marginBottom: "18px" }}>
        {kpis.map((k) => (
          <div key={k.label} className="kpi-card">
            <div className="kpi-label">{k.label}</div>
            <div className="kpi-value num">{k.val}</div>
            <div className="kpi-sub num">{k.sub}</div>
          </div>
        ))}
      </div>

      {error ? <div className="alert alert-danger" style={{ marginBottom: "14px" }}>{error}</div> : null}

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
                  <th>{t.nodes.colName}</th><th>{t.nodes.colStatus}</th><th>{t.nodes.colEndpoint}</th>
                  <th>{t.nodes.colBandwidth}</th><th>{t.nodes.colSessions}</th><th>{t.nodes.colHeartbeat}</th><th>{t.common.actions}</th>
                </tr>
              </thead>
              <tbody>
                {nodes.map((n) => {
                  const bwPct = n.maxBandwidthMbps > 0 ? calcUtilizationPct(n.currentBps * 8, n.maxBandwidthMbps * 1_000_000) : null;
                  const sessPct = calcUtilizationPct(n.activeSessions, n.maxSessions);
                  return (
                    <tr key={n.id}>
                      <td>
                        <div style={{ fontWeight: 600 }}>{n.name}</div>
                        <div className="small muted">{n.region || "—"} · {t.nodes.weightLabel} {n.weight}</div>
                      </td>
                      <td>{statusBadge(n)}</td>
                      <td>
                        <div className="mono small">{n.publicAddr || "—"}</div>
                        <div className="mono small muted">{n.version ? `v${n.version}` : "—"}</div>
                      </td>
                      <td>
                        <div className="meter-stack">
                          <div className="mono small num">{formatBitrateBps(n.currentBps)} / {n.maxBandwidthMbps > 0 ? `${n.maxBandwidthMbps} Mbps` : t.common.unlimited}</div>
                          {bwPct !== null ? <div className="meter-bar" title={`${bwPct}%`}><div className={meterClass(bwPct)} style={{ width: `${bwPct}%` }} /></div> : null}
                        </div>
                      </td>
                      <td>
                        <div className="meter-stack">
                          <div className="mono small num">{n.activeSessions} / {n.maxSessions}</div>
                          {sessPct !== null ? <div className="meter-bar" title={`${sessPct}%`}><div className={meterClass(sessPct)} style={{ width: `${sessPct}%` }} /></div> : null}
                        </div>
                      </td>
                      <td className="small muted num">{formatTimestamp(n.lastHeartbeatAt, locale)}</td>
                      <td>
                        <div style={{ display: "flex", gap: "6px", flexWrap: "wrap" }}>
                          <button type="button" className="btn btn-secondary btn-sm" onClick={() => void openDetail(n)} title={t.common.viewDetail}><IconEye /></button>
                          <button
                            type="button" className={`btn btn-sm ${n.draining ? "btn-primary" : "btn-secondary"}`} disabled={busy}
                            onClick={() => void runAction(() => api.adminDrainNode(n.id, !n.draining).then(() => undefined), !n.draining ? t.nodes.drainedToast : t.nodes.resumedToast)}
                          >
                            <IconPower /><span>{n.draining ? t.nodes.resumeBtn : t.nodes.drainBtn}</span>
                          </button>
                          <button type="button" className="btn btn-secondary btn-sm" onClick={() => openEdit(n)} title={t.common.edit}><IconEdit /></button>
                          <button type="button" className="btn btn-secondary btn-sm" disabled={busy} onClick={() => setResetting(n)}>{t.nodes.resetTokenBtn}</button>
                          <button type="button" className="btn btn-danger btn-sm" disabled={busy || n.connected} title={n.connected ? t.nodes.deleteOnlineHint : t.common.delete} onClick={() => setDeleting(n)}><IconTrash /></button>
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

      <Modal open={nodeForm !== null} title={nodeForm?.editing ? t.nodes.editTitle : t.nodes.createTitle} onClose={() => !busy && setNodeForm(null)}>
        {nodeForm ? (
          <form className="form-stack" onSubmit={handleSubmitForm}>
            <div className="field">
              <label className="field-label">{t.nodes.nameLabel}</label>
              <input className="input" required value={nodeForm.name} placeholder={!nodeForm.editing ? "hk-edge-1" : undefined} onChange={(e) => setNodeForm({ ...nodeForm, name: e.target.value })} />
            </div>
            <div className="grid-2">
              <div className="field">
                <label className="field-label">{t.nodes.regionLabel}</label>
                <input className="input" value={nodeForm.region} placeholder={!nodeForm.editing ? "ap-east" : undefined} onChange={(e) => setNodeForm({ ...nodeForm, region: e.target.value })} />
              </div>
              <div className="field">
                <label className="field-label">{t.nodes.publicAddrLabel}</label>
                <input className="input mono" value={nodeForm.publicAddr} placeholder={!nodeForm.editing ? "hk.example.com:4433" : undefined} onChange={(e) => setNodeForm({ ...nodeForm, publicAddr: e.target.value })} />
              </div>
            </div>
            <div className="grid-3">
              <div className="field">
                <label className="field-label">{t.nodes.weightLabel}</label>
                <input type="number" min={1} max={1000} className="input mono" value={nodeForm.weight} onChange={(e) => setNodeForm({ ...nodeForm, weight: e.target.value })} />
              </div>
              <div className="field">
                <label className="field-label">{t.nodes.maxBwLabel}</label>
                <input type="number" min={0} className="input mono" value={nodeForm.maxBw} onChange={(e) => setNodeForm({ ...nodeForm, maxBw: e.target.value })} />
              </div>
              <div className="field">
                <label className="field-label">{t.nodes.maxSessLabel}</label>
                <input type="number" min={1} max={100000} className="input mono" value={nodeForm.maxSess} onChange={(e) => setNodeForm({ ...nodeForm, maxSess: e.target.value })} />
              </div>
            </div>
            {nodeForm.editing ? (
              <SwitchRow checked={nodeForm.disabled} label={t.nodes.disabledSwitch} style={{ marginTop: "4px" }} onChange={(disabled) => setNodeForm({ ...nodeForm, disabled })} />
            ) : null}
            <div className="modal-foot">
              <button type="button" className="btn btn-secondary" disabled={busy} onClick={() => setNodeForm(null)}>{t.common.cancel}</button>
              <button type="submit" className="btn btn-primary" disabled={busy}>
                {nodeForm.editing ? (busy ? t.common.saving : t.common.save) : (busy ? t.common.creating : t.common.create)}
              </button>
            </div>
          </form>
        ) : null}
      </Modal>

      <Modal
        open={deployCreds !== null} title={t.nodes.deployTitle} maxWidth={680} onClose={() => setDeployCreds(null)}
        footer={<button type="button" className="btn btn-primary" onClick={() => setDeployCreds(null)}>{t.common.close}</button>}
      >
        {deployCreds ? (
          <div className="form-stack">
            <div className="alert alert-warn">{t.nodes.tokenOnceNotice}</div>
            <div className="field">
              <label className="field-label">{t.nodes.nodeTokenLabel}</label>
              <CopyBox text={deployCreds.nodeToken} label={t.common.copy} />
            </div>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "10px" }}>
              <div className="mode-pills">
                {([["run", "docker run"], ["compose", "docker-compose.yml"]] as const).map(([tab, label]) => (
                  <button key={tab} type="button" className={`mode-pill${snippetTab === tab ? " active" : ""}`} onClick={() => setSnippetTab(tab)}>{label}</button>
                ))}
              </div>
              <button type="button" className="btn btn-secondary btn-sm" onClick={() => void copy(snippetText)}><IconCopy /><span>{t.nodes.copySnippet}</span></button>
            </div>
            <pre className="code-snippet-box">{snippetText}</pre>
          </div>
        ) : null}
      </Modal>

      <Drawer open={detailNode !== null} title={detailNode?.name ?? ""} subtitle={detailNode?.id} onClose={() => { detailSeqRef.current += 1; detailAbortRef.current?.abort(); setDetailNode(null); setDetailSessions([]); setDetailLoading(false); }}>
        {detailNode ? (
          <>
            <KvGrid items={[
              { label: t.nodes.colStatus, value: statusBadge(detailNode) },
              { label: t.nodes.regionLabel, value: detailNode.region || "—" },
              { label: t.nodes.publicAddrLabel, value: detailNode.publicAddr || "—", cls: "mono" },
              { label: t.nodes.colBandwidth, value: formatBitrateBps(detailNode.currentBps), cls: "mono num" },
              { label: t.nodes.totalTrafficLabel, value: `${formatBytes(detailNode.relayTotalBytes)} / ${formatBytes(detailNode.fileTotalBytes)}`, cls: "small num" },
              { label: t.nodes.colHeartbeat, value: formatTimestamp(detailNode.lastHeartbeatAt, locale), cls: "small num" },
            ]} />
            <div>
              <div className="field-label" style={{ marginBottom: "6px" }}>{t.nodes.certFpLabel}</div>
              <CopyBox text={detailNode.certFp} />
            </div>
            <div>
              <div className="field-label" style={{ marginBottom: "8px" }}>{t.nodes.detailSessionsTitle} ({detailSessions.length})</div>
              {detailLoading ? <div className="empty-state">{t.common.loading}</div>
                : detailSessions.length === 0 ? <div className="empty-state">{t.common.empty}</div>
                : (
                  <div className="table-wrap">
                    <table className="table">
                      <thead><tr><th>{t.sessions.colSession}</th><th>{t.sessions.colHost}</th><th>{t.sessions.colCurrentBps}</th><th>{t.common.actions}</th></tr></thead>
                      <tbody>
                        {detailSessions.map((s) => (
                          <tr key={s.sessionId}>
                            <td className="mono small">{s.sessionId}</td>
                            <td>{s.hostName || s.hostCode}</td>
                            <td className="mono num small">{formatBitrateBps(s.currentBps)}</td>
                            <td>
                              <button
                                type="button" className="btn btn-danger btn-sm" disabled={busy}
                                onClick={() => void runAction(async () => {
                                  await api.adminKickSession(s.sessionId);
                                  if (detailNode) {
                                    const res = await api.adminNodeDetail(detailNode.id);
                                    setDetailNode(res.node);
                                    setDetailSessions(res.activeSessions);
                                  }
                                }, t.sessions.kickedToast)}
                              >{t.sessions.kickBtn}</button>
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
        open={resetting !== null} title={t.nodes.resetTokenTitle}
        body={t.nodes.resetTokenBody.replace("{name}", resetting?.name ?? "")}
        confirmLabel={t.nodes.resetTokenBtn} busy={busy}
        onConfirm={() => { if (resetting) void runAction(async () => {
          const res = await api.adminResetNodeToken(resetting.id);
          setResetting(null);
          setSnippetTab("run");
          setDeployCreds(res);
        }, t.nodes.tokenResetToast); }}
        onClose={() => setResetting(null)}
      />

      <ConfirmModal
        open={deleting !== null} title={t.nodes.deleteTitle}
        body={t.nodes.deleteBody.replace("{name}", deleting?.name ?? "")}
        confirmLabel={t.common.delete} busy={busy}
        onConfirm={() => { if (deleting) void runAction(async () => {
          await api.adminDeleteNode(deleting.id);
          setDeleting(null);
        }, t.nodes.deletedToast); }}
        onClose={() => setDeleting(null)}
      />
    </div>
  );
}
