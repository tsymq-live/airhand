import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { BatchActionBar } from "../../components/BatchActionBar";
import { Drawer } from "../../components/Drawer";
import { FilterBar } from "../../components/FilterBar";
import { DeviceOsIcon, IconEye, IconPower, IconRefresh, IconTrash, IconUnlink } from "../../components/Icons";
import { ConfirmModal } from "../../components/Modal";
import { Pagination } from "../../components/Pagination";
import { useToast } from "../../components/Toast";
import { KvGrid, OnlineBadge, PageHeader, useSelection } from "../../components/Ui";
import { api, isAbortError } from "../../lib/api";
import { formatBitrateBps, formatBytes, formatControlCode, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { AdminBoundDeviceView, AdminHostDetail, OnlineHostSnapshot } from "../../lib/types";

type HostDetailTab = "overview" | "sessions" | "connections";
const OS_OPTIONS = ["Windows", "macOS", "Linux", "Android", "iOS"];

function DetailTable({ len, emptyText, headers, children }: { len: number; emptyText: string; headers: string[]; children: ReactNode }) {
  if (len === 0) return <div className="empty-state">{emptyText}</div>;
  return (
    <div className="table-wrap">
      <table className="table">
        <thead><tr>{headers.map((h, i) => <th key={i}>{h}</th>)}</tr></thead>
        <tbody>{children}</tbody>
      </table>
    </div>
  );
}

export function DevicesPage() {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";
  const { selected: selectedIds, toggle: toggleSelect, toggleAll, clear: clearSel } = useSelection();

  const [tab, setTab] = useState<"bound" | "online">("bound");
  const [boundDevices, setBoundDevices] = useState<AdminBoundDeviceView[]>([]);
  const [boundTotal, setBoundTotal] = useState(0);
  const [onlineHosts, setOnlineHosts] = useState<OnlineHostSnapshot[]>([]);
  const [onlineTotal, setOnlineTotal] = useState(0);
  const [searchInput, setSearchInput] = useState("");
  const [appliedSearch, setAppliedSearch] = useState("");
  const [osFilter, setOsFilter] = useState("all");
  const [statusFilter, setStatusFilter] = useState("all");
  const [ownerTypeFilter, setOwnerTypeFilter] = useState("all");
  const [limit, setLimit] = useState(25);
  const [offset, setOffset] = useState(0);
  const [batchUnbindIds, setBatchUnbindIds] = useState<string[] | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [unbinding, setUnbinding] = useState<AdminBoundDeviceView | null>(null);
  const [kickHostCode, setKickHostCode] = useState<number | null>(null);
  const [disconnectHostCode, setDisconnectHostCode] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [detailCode, setDetailCode] = useState<number | null>(null);
  const [detailTab, setDetailTab] = useState<HostDetailTab>("overview");
  const [detailData, setDetailData] = useState<AdminHostDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);

  const tRef = useRef(t);
  tRef.current = t;
  const listAbortRef = useRef<AbortController | null>(null);
  const listSeqRef = useRef(0);
  const detailAbortRef = useRef<AbortController | null>(null);
  const detailSeqRef = useRef(0);

  useEffect(() => () => {
    listAbortRef.current?.abort();
    detailAbortRef.current?.abort();
  }, []);

  const load = useCallback(async () => {
    const seq = ++listSeqRef.current;
    listAbortRef.current?.abort();
    const ac = new AbortController();
    listAbortRef.current = ac;
    setLoading(true);
    try {
      const res = await api.adminListDevices({
        tab, q: appliedSearch || undefined,
        os: osFilter === "all" ? undefined : osFilter,
        status: statusFilter === "all" ? undefined : statusFilter,
        ownerType: tab === "online" && ownerTypeFilter !== "all" ? ownerTypeFilter : undefined,
        limit, offset,
      }, ac.signal);
      if (seq !== listSeqRef.current) return;
      const activeLen = tab === "bound" ? res.boundDevices.length : res.onlineHosts.length;
      const activeTotal = tab === "bound" ? res.boundTotal : res.onlineTotal;
      if (activeLen === 0 && offset > 0) {
        const maxOffset = activeTotal > 0 ? Math.floor((activeTotal - 1) / limit) * limit : 0;
        const nextOffset = maxOffset < offset ? maxOffset : Math.max(0, offset - limit);
        setOffset(nextOffset);
        return;
      }
      setBoundDevices(res.boundDevices);
      setBoundTotal(res.boundTotal);
      setOnlineHosts(res.onlineHosts);
      setOnlineTotal(res.onlineTotal);
      clearSel();
      setError(null);
    } catch (err) {
      if (isAbortError(err) || seq !== listSeqRef.current) return;
      setError(apiErrorMessage(err, tRef.current));
    } finally {
      if (seq === listSeqRef.current) setLoading(false);
    }
  }, [tab, appliedSearch, osFilter, statusFilter, ownerTypeFilter, limit, offset]);

  useEffect(() => { void load(); }, [load]);

  const loadDetail = useCallback(async (code: number) => {
    const seq = ++detailSeqRef.current;
    detailAbortRef.current?.abort();
    const ac = new AbortController();
    detailAbortRef.current = ac;
    setDetailLoading(true);
    try {
      const data = await api.adminHostDetail(code, ac.signal);
      if (seq !== detailSeqRef.current) return;
      setDetailData(data);
      setDetailError(null);
    } catch (err) {
      if (isAbortError(err) || seq !== detailSeqRef.current) return;
      setDetailError(apiErrorMessage(err, tRef.current));
    } finally {
      if (seq === detailSeqRef.current) setDetailLoading(false);
    }
  }, []);

  const openDetail = (code: number) => {
    setDetailCode(code);
    setDetailTab("overview");
    setDetailData(null);
    setDetailError(null);
    void loadDetail(code);
  };

  const runBusy = async (fn: () => Promise<number | null | void>, toastMsg?: (r: number | null | void) => string) => {
    setBusy(true);
    try {
      const code = await fn();
      if (toastMsg) toast(toastMsg(code), "good");
      await load();
      if (typeof code === "number" && detailCode === code) void loadDetail(code);
    } catch (err) { toast(apiErrorMessage(err, t), "danger"); }
    finally { setBusy(false); }
  };

  const handleTabChange = (nextTab: "bound" | "online") => {
    setTab(nextTab);
    setStatusFilter("all");
    setOwnerTypeFilter("all");
    setOffset(0);
    clearSel();
  };

  const handleReset = () => {
    setSearchInput("");
    setAppliedSearch("");
    setOsFilter("all");
    setStatusFilter("all");
    setOwnerTypeFilter("all");
    setOffset(0);
  };

  const handleKickDrawerSession = async (sessionId: string) => {
    try {
      await api.adminKickSession(sessionId);
      toast(t.sessions.kickedToast, "good");
      if (detailCode !== null) await loadDetail(detailCode);
      await load();
    } catch (err) { toast(apiErrorMessage(err, t), "danger"); }
  };

  const allBoundSelected = boundDevices.length > 0 && boundDevices.every((d) => selectedIds.includes(d.id));

  return (
    <div>
      <PageHeader title={t.adminDevices.title} desc={t.adminDevices.desc}>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void load()}><IconRefresh /><span>{t.common.refresh}</span></button>
      </PageHeader>

      <div className="card">
        <div className="tabs" style={{ marginBottom: "14px" }}>
          {([["bound", `${t.adminDevices.tabBound} (${boundTotal})`], ["online", `${t.adminDevices.tabOnlineHosts} (${onlineTotal})`]] as const).map(([k, label]) => (
            <button key={k} type="button" className={`tab-btn${tab === k ? " active" : ""}`} onClick={() => handleTabChange(k)}>{label}</button>
          ))}
        </div>

        <FilterBar onSubmit={() => { setOffset(0); setAppliedSearch(searchInput.trim()); }} onReset={handleReset}>
          <div className="search-box">
            <input className="input input-sm" value={searchInput} onChange={(e) => setSearchInput(e.target.value)} placeholder={t.adminDevices.searchPlaceholder} aria-label={t.common.search} />
          </div>
          <select className="select select-sm" value={osFilter} aria-label={t.adminDevices.colOs} onChange={(e) => { setOsFilter(e.target.value); setOffset(0); }}>
            <option value="all">{t.adminDevices.osAll}</option>
            {OS_OPTIONS.map((os) => <option key={os} value={os}>{os}</option>)}
          </select>

          {tab === "bound" ? (
            <select className="select select-sm" value={statusFilter} aria-label={t.adminDevices.colStatus} onChange={(e) => { setStatusFilter(e.target.value); setOffset(0); }}>
              <option value="all">{t.adminDevices.statusAll}</option>
              <option value="online">{t.common.online}</option>
              <option value="offline">{t.common.offline}</option>
            </select>
          ) : (
            <>
              <select className="select select-sm" value={ownerTypeFilter} aria-label={t.adminDevices.colOwner} onChange={(e) => { setOwnerTypeFilter(e.target.value); setOffset(0); }}>
                <option value="all">{t.adminDevices.ownerAll}</option>
                <option value="bound">{t.adminDevices.ownerBound}</option>
                <option value="guest">{t.adminDevices.ownerGuest}</option>
              </select>
              <select className="select select-sm" value={statusFilter} aria-label={t.adminDevices.colStatus} onChange={(e) => { setStatusFilter(e.target.value); setOffset(0); }}>
                <option value="all">{t.adminDevices.statusAll}</option>
                <option value="busy">{t.adminDevices.statusBusy}</option>
                <option value="idle">{t.adminDevices.statusIdle}</option>
              </select>
            </>
          )}
        </FilterBar>

        {tab === "bound" ? (
          <BatchActionBar count={selectedIds.length} onClear={clearSel}>
            <button type="button" className="btn btn-danger btn-sm" onClick={() => setBatchUnbindIds([...selectedIds])}><IconUnlink /><span>{t.adminDevices.batchUnbind}</span></button>
          </BatchActionBar>
        ) : null}

        {error ? <div className="alert alert-danger" style={{ marginBottom: "14px" }}>{error}</div> : null}

        {loading && boundDevices.length === 0 && onlineHosts.length === 0 ? <div className="empty-state">{t.common.loading}</div>
          : tab === "bound" ? (
            boundDevices.length === 0 ? <div className="empty-state">{t.common.empty}</div>
              : (
                <div className="table-wrap">
                  <table className="table">
                    <thead>
                      <tr>
                        <th className="table-check-col">
                          <input type="checkbox" className="table-check" checked={allBoundSelected} onChange={() => toggleAll(boundDevices.map((d) => d.id), allBoundSelected)} aria-label={t.common.selectAll} />
                        </th>
                        <th>{t.adminDevices.colOwner}</th><th>{t.adminDevices.colDevice}</th><th>{t.adminDevices.colCode}</th>
                        <th>{t.adminDevices.colOs}</th><th>{t.adminDevices.colStatus}</th><th>{t.adminDevices.colSessions}</th>
                        <th>{t.adminDevices.colLastSeen}</th><th>{t.common.actions}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {boundDevices.map((d) => (
                        <tr key={d.id}>
                          <td className="table-check-col">
                            <input type="checkbox" className="table-check" checked={selectedIds.includes(d.id)} onChange={() => toggleSelect(d.id)} aria-label={d.alias || d.hostname} />
                          </td>
                          <td className="mono small">@{d.ownerUsername}</td>
                          <td>
                            <div className="device-cell">
                              <DeviceOsIcon os={d.os} hostname={d.hostname} name={d.alias} size={30} />
                              <div>
                                <button type="button" className="link-btn" onClick={() => openDetail(d.code)}>{d.alias || d.hostname}</button>
                                {d.alias && d.alias !== d.hostname ? <div className="small muted">{d.hostname}</div> : null}
                              </div>
                            </div>
                          </td>
                          <td><button type="button" className="link-btn mono num" onClick={() => openDetail(d.code)}>{formatControlCode(d.code)}</button></td>
                          <td className="small">{d.os || "—"}</td>
                          <td><OnlineBadge online={d.online} onlineText={t.common.online} offlineText={t.common.offline} /></td>
                          <td className="num">{d.activeSessions}</td>
                          <td className="small muted num">{formatTimestamp(d.lastSeenAt, locale)}</td>
                          <td>
                            <div className="row-actions">
                              <button type="button" className="btn btn-secondary btn-sm" onClick={() => openDetail(d.code)} aria-label={t.common.viewDetail} title={t.common.viewDetail}><IconEye /></button>
                              <button type="button" className="btn btn-danger btn-sm" onClick={() => setUnbinding(d)}><IconUnlink /><span>{t.adminDevices.unbindBtn}</span></button>
                            </div>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )
          ) : onlineHosts.length === 0 ? <div className="empty-state">{t.common.empty}</div>
          : (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th>{t.adminDevices.colCode}</th><th>{t.adminDevices.colDevice}</th><th>{t.adminDevices.colOs}</th>
                    <th>{t.adminDevices.colOwner}</th><th>{t.adminDevices.colSessions}</th><th>{t.common.actions}</th>
                  </tr>
                </thead>
                <tbody>
                  {onlineHosts.map((h) => (
                    <tr key={h.code}>
                      <td><button type="button" className="link-btn mono num" onClick={() => openDetail(h.code)}>{formatControlCode(h.code)}</button></td>
                      <td>
                        <div className="device-cell">
                          <DeviceOsIcon os={h.os} hostname={h.name} size={30} />
                          <button type="button" className="link-btn" onClick={() => openDetail(h.code)}>{h.name || "—"}</button>
                        </div>
                      </td>
                      <td className="small">{h.os || "—"}</td>
                      <td>{h.username ? <span className="mono small">@{h.username}</span> : <span className="badge badge-neutral">{t.adminDevices.guestHost}</span>}</td>
                      <td className="num">{h.activeSessions}</td>
                      <td>
                        <div className="row-actions">
                          <button type="button" className="btn btn-secondary btn-sm" onClick={() => openDetail(h.code)} aria-label={t.common.viewDetail} title={t.common.viewDetail}><IconEye /></button>
                          <button type="button" className="btn btn-secondary btn-sm" disabled={h.activeSessions === 0} onClick={() => setKickHostCode(h.code)}><IconTrash /><span>{t.adminDevices.kickSessionsBtn}</span></button>
                          <button type="button" className="btn btn-danger btn-sm" onClick={() => setDisconnectHostCode(h.code)}><IconPower /><span>{t.adminDevices.disconnectHostBtn}</span></button>
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}

        <Pagination total={tab === "bound" ? boundTotal : onlineTotal} limit={limit} offset={offset} loading={loading} onChange={(nextOffset, nextLimit) => { setLimit(nextLimit); setOffset(nextOffset); }} />
      </div>

      <Drawer
        open={detailCode !== null}
        title={detailCode !== null ? `${t.adminDevices.detailTitle} (${formatControlCode(detailCode)})` : t.adminDevices.detailTitle}
        subtitle={detailData?.onlineHost?.name ?? detailData?.boundDevice?.hostname ?? undefined}
        onClose={() => { detailSeqRef.current += 1; detailAbortRef.current?.abort(); setDetailCode(null); setDetailData(null); setDetailError(null); setDetailLoading(false); }}
        headerActions={detailCode !== null ? (
          <>
            {detailData?.onlineHost ? (
              <>
                <button type="button" className="btn btn-secondary btn-sm" disabled={detailData.activeSessions.length === 0} onClick={() => setKickHostCode(detailCode)}>
                  <IconTrash /><span>{t.adminDevices.kickSessionsBtn}</span>
                </button>
                <button type="button" className="btn btn-danger btn-sm" onClick={() => setDisconnectHostCode(detailCode)}>
                  <IconPower /><span>{t.adminDevices.disconnectHostBtn}</span>
                </button>
              </>
            ) : null}
            <button type="button" className="btn btn-secondary btn-sm" disabled={detailLoading} onClick={() => void loadDetail(detailCode)}><IconRefresh /></button>
          </>
        ) : null}
      >
        {detailError ? <div className="alert alert-danger">{detailError}</div> : null}
        {detailLoading && !detailData ? <div className="empty-state">{t.common.loading}</div>
          : detailData ? (
            <>
              <div className="tabs">
                {([
                  ["overview", t.adminDevices.tabOverview],
                  ["sessions", `${t.adminDevices.tabActiveSessions} (${detailData.activeSessions.length})`],
                  ["connections", `${t.adminDevices.tabRecentConnections} (${detailData.recentConnections.length})`],
                ] as Array<[HostDetailTab, string]>).map(([k, label]) => (
                  <button key={k} type="button" className={`tab-btn${detailTab === k ? " active" : ""}`} onClick={() => setDetailTab(k)}>{label}</button>
                ))}
              </div>

              {detailTab === "overview" ? (
                <KvGrid items={[
                  { label: t.adminDevices.colCode, value: formatControlCode(detailCode), cls: "mono num" },
                  { label: t.adminDevices.colStatus, value: <OnlineBadge online={Boolean(detailData.onlineHost)} onlineText={t.adminDevices.hostOnline} offlineText={t.adminDevices.hostOffline} /> },
                  { label: t.adminDevices.colDevice, value: detailData.onlineHost?.name || detailData.boundDevice?.alias || detailData.boundDevice?.hostname || "—" },
                  {
                    label: t.adminDevices.colOs,
                    value: (() => {
                      const osStr = detailData.onlineHost?.os || detailData.boundDevice?.os || "";
                      const hostStr = detailData.onlineHost?.name || detailData.boundDevice?.hostname || "";
                      return (
                        <span className="os-cell">
                          <DeviceOsIcon os={osStr} hostname={hostStr} name={detailData.boundDevice?.alias} size={24} badgeRing="var(--surface-2)" />
                          <span>{osStr || "—"}</span>
                        </span>
                      );
                    })(),
                  },
                  {
                    label: t.adminDevices.colOwner, cls: "mono",
                    value: detailData.boundDevice ? `@${detailData.boundDevice.ownerUsername}` : detailData.onlineHost?.username ? `@${detailData.onlineHost.username}` : t.adminDevices.guestHost,
                  },
                  { label: t.adminDevices.colSessions, value: detailData.onlineHost?.activeSessions ?? detailData.activeSessions.length, cls: "num" },
                  detailData.boundDevice && { label: t.adminDevices.colLastSeen, value: formatTimestamp(detailData.boundDevice.lastSeenAt, locale), cls: "num" },
                  detailData.boundDevice && { label: "Device ID", value: detailData.boundDevice.id, cls: "mono small" },
                ]} />
              ) : detailTab === "sessions" ? (
                <DetailTable len={detailData.activeSessions.length} emptyText={t.common.empty} headers={[t.sessions.colController, t.sessions.colCurrentBps, t.sessions.colTraffic, t.common.actions]}>
                  {detailData.activeSessions.map((s) => (
                    <tr key={s.sessionId}>
                      <td><div>{s.controllerName}</div><div className="mono small muted">{s.controllerIp}</div></td>
                      <td className={`mono small num${s.currentBps > 0 ? " bps-active" : ""}`}>{formatBitrateBps(s.currentBps)}</td>
                      <td className="num small">{formatBytes(s.relayBytes)} / {formatBytes(s.fileBytes)}</td>
                      <td><button type="button" className="btn btn-danger btn-sm" onClick={() => void handleKickDrawerSession(s.sessionId)}>{t.sessions.kickBtn}</button></td>
                    </tr>
                  ))}
                </DetailTable>
              ) : (
                <DetailTable len={detailData.recentConnections.length} emptyText={t.common.empty} headers={[t.logs.colTime, t.logs.colController, t.logs.colTraffic, t.logs.colEndReason]}>
                  {detailData.recentConnections.map((c) => (
                    <tr key={c.id}>
                      <td className="small muted num">{formatTimestamp(c.startedAt, locale)}</td>
                      <td className="small"><div>{c.controllerName}</div><div className="mono muted">{c.controllerIp}</div></td>
                      <td className="num small">{formatBytes(c.relayBytes)} / {formatBytes(c.fileBytes)}</td>
                      <td className="mono small muted">{c.endedAt === null ? t.logs.ongoing : c.endReason || "—"}</td>
                    </tr>
                  ))}
                </DetailTable>
              )}
            </>
          ) : null}
      </Drawer>

      <ConfirmModal
        open={unbinding !== null} title={t.adminDevices.unbindTitle}
        body={t.adminDevices.unbindBody.replace("{name}", unbinding ? unbinding.alias || unbinding.hostname : "")}
        confirmLabel={t.adminDevices.unbindBtn} busy={busy}
        onConfirm={() => { if (unbinding) void runBusy(async () => {
          const code = unbinding.code;
          await api.adminUnbindDevice(unbinding.id);
          setUnbinding(null);
          return code;
        }, () => t.adminDevices.unboundToast); }}
        onClose={() => setUnbinding(null)}
      />

      <ConfirmModal
        open={batchUnbindIds !== null} title={t.adminDevices.batchUnbindTitle}
        body={t.adminDevices.batchUnbindBody.replace("{n}", String(batchUnbindIds?.length ?? 0))}
        confirmLabel={t.adminDevices.batchUnbind} busy={busy}
        onConfirm={async () => {
          const ids = batchUnbindIds;
          if (!ids || ids.length === 0) return;
          setBusy(true);
          try {
            const res = await api.adminBatchUnbindDevices(ids);
            setBatchUnbindIds(null);
            toast(tRef.current.adminDevices.batchUnbindToast.replace("{unbound}", String(res.unbound)).replace("{skipped}", String(res.skipped)), "good");
            await load();
          } catch (err) { toast(apiErrorMessage(err, tRef.current), "danger"); }
          finally { setBusy(false); }
        }}
        onClose={() => setBatchUnbindIds(null)}
      />

      <ConfirmModal
        open={kickHostCode !== null} title={t.adminDevices.kickSessionsTitle}
        body={t.adminDevices.kickSessionsBody.replace("{code}", formatControlCode(kickHostCode))}
        confirmLabel={t.adminDevices.kickSessionsBtn} busy={busy}
        onConfirm={async () => {
          if (kickHostCode === null) return;
          setBusy(true);
          try {
            const code = kickHostCode;
            const res = await api.adminKickHostSessions(code);
            setKickHostCode(null);
            toast(t.adminDevices.kickSessionsToast.replace("{kicked}", String(res.kicked)), "good");
            await load();
            if (detailCode === code) void loadDetail(code);
          } catch (err) { toast(apiErrorMessage(err, t), "danger"); }
          finally { setBusy(false); }
        }}
        onClose={() => setKickHostCode(null)}
      />

      <ConfirmModal
        open={disconnectHostCode !== null} title={t.adminDevices.disconnectHostTitle}
        body={t.adminDevices.disconnectHostBody.replace("{code}", formatControlCode(disconnectHostCode))}
        confirmLabel={t.adminDevices.disconnectHostBtn} busy={busy}
        onConfirm={() => disconnectHostCode !== null ? runBusy(async () => {
          const code = disconnectHostCode;
          await api.adminDisconnectHost(code);
          setDisconnectHostCode(null);
          return code;
        }, () => t.adminDevices.disconnectHostToast) : undefined}
        onClose={() => setDisconnectHostCode(null)}
      />
    </div>
  );
}
