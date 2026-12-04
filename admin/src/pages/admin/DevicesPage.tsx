import { useCallback, useEffect, useState } from "react";
import { BatchActionBar } from "../../components/BatchActionBar";
import { Drawer } from "../../components/Drawer";
import { FilterBar } from "../../components/FilterBar";
import {
  IconEye,
  IconPower,
  IconRefresh,
  IconTrash,
  IconUnlink,
} from "../../components/Icons";
import { ConfirmModal } from "../../components/Modal";
import { Pagination } from "../../components/Pagination";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import {
  formatBitrateBps,
  formatBytes,
  formatControlCode,
  formatTimestamp,
} from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type {
  AdminBoundDeviceView,
  AdminHostDetail,
  OnlineHostSnapshot,
} from "../../lib/types";

type HostDetailTab = "overview" | "sessions" | "connections";

const OS_OPTIONS = ["Windows", "macOS", "Linux", "Android", "iOS"];

export function DevicesPage() {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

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

  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [batchUnbindOpen, setBatchUnbindOpen] = useState(false);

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

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.adminListDevices({
        tab,
        q: appliedSearch || undefined,
        os: osFilter === "all" ? undefined : osFilter,
        status: statusFilter === "all" ? undefined : statusFilter,
        ownerType: tab === "online" && ownerTypeFilter !== "all" ? ownerTypeFilter : undefined,
        limit,
        offset,
      });
      setBoundDevices(res.boundDevices);
      setBoundTotal(res.boundTotal);
      setOnlineHosts(res.onlineHosts);
      setOnlineTotal(res.onlineTotal);
      setSelectedIds([]);
      setError(null);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setLoading(false);
    }
  }, [tab, appliedSearch, osFilter, statusFilter, ownerTypeFilter, limit, offset, t]);

  useEffect(() => {
    void load();
  }, [load]);

  const loadDetail = useCallback(
    async (code: number) => {
      setDetailLoading(true);
      try {
        const res = await api.adminHostDetail(code);
        setDetailData(res);
        setDetailError(null);
      } catch (err) {
        setDetailError(apiErrorMessage(err, t));
      } finally {
        setDetailLoading(false);
      }
    },
    [t]
  );

  const openDetail = (code: number) => {
    setDetailCode(code);
    setDetailTab("overview");
    setDetailData(null);
    setDetailError(null);
    void loadDetail(code);
  };

  const handleTabChange = (nextTab: "bound" | "online") => {
    setTab(nextTab);
    setStatusFilter("all");
    setOwnerTypeFilter("all");
    setOffset(0);
    setSelectedIds([]);
  };

  const handleSearch = () => {
    setOffset(0);
    setAppliedSearch(searchInput.trim());
  };

  const handleReset = () => {
    setSearchInput("");
    setAppliedSearch("");
    setOsFilter("all");
    setStatusFilter("all");
    setOwnerTypeFilter("all");
    setOffset(0);
  };

  const toggleSelect = (id: string) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id]
    );
  };

  const allBoundSelected =
    boundDevices.length > 0 && boundDevices.every((d) => selectedIds.includes(d.id));

  const toggleSelectAllBound = () => {
    if (allBoundSelected) {
      setSelectedIds([]);
    } else {
      setSelectedIds(boundDevices.map((d) => d.id));
    }
  };

  const handleUnbind = async () => {
    if (!unbinding) return;
    setBusy(true);
    try {
      await api.adminUnbindDevice(unbinding.id);
      const code = unbinding.code;
      setUnbinding(null);
      toast(t.adminDevices.unboundToast, "good");
      await load();
      if (detailCode === code) {
        void loadDetail(code);
      }
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const handleBatchUnbind = async () => {
    if (selectedIds.length === 0) return;
    setBusy(true);
    try {
      const res = await api.adminBatchUnbindDevices(selectedIds);
      setBatchUnbindOpen(false);
      toast(
        t.adminDevices.batchUnbindToast
          .replace("{unbound}", String(res.unbound))
          .replace("{skipped}", String(res.skipped)),
        "good"
      );
      await load();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const handleKickHostSessions = async () => {
    if (kickHostCode === null) return;
    setBusy(true);
    try {
      const code = kickHostCode;
      const res = await api.adminKickHostSessions(code);
      setKickHostCode(null);
      toast(
        t.adminDevices.kickSessionsToast.replace("{kicked}", String(res.kicked)),
        "good"
      );
      await load();
      if (detailCode === code) {
        void loadDetail(code);
      }
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const handleDisconnectHost = async () => {
    if (disconnectHostCode === null) return;
    setBusy(true);
    try {
      const code = disconnectHostCode;
      await api.adminDisconnectHost(code);
      setDisconnectHostCode(null);
      toast(t.adminDevices.disconnectHostToast, "good");
      await load();
      if (detailCode === code) {
        void loadDetail(code);
      }
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  const handleKickDrawerSession = async (sessionId: string) => {
    try {
      await api.adminKickSession(sessionId);
      toast(t.sessions.kickedToast, "good");
      if (detailCode !== null) {
        await loadDetail(detailCode);
      }
      await load();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    }
  };

  const activeTotal = tab === "bound" ? boundTotal : onlineTotal;

  return (
    <div>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t.adminDevices.title}</h1>
          <p className="page-desc">{t.adminDevices.desc}</p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void load()}
          >
            <IconRefresh />
            <span>{t.common.refresh}</span>
          </button>
        </div>
      </div>

      <div className="card">
        <div className="tabs" style={{ marginBottom: "14px" }}>
          <button
            type="button"
            className={`tab-btn${tab === "bound" ? " active" : ""}`}
            onClick={() => handleTabChange("bound")}
          >
            {t.adminDevices.tabBound} ({boundTotal})
          </button>
          <button
            type="button"
            className={`tab-btn${tab === "online" ? " active" : ""}`}
            onClick={() => handleTabChange("online")}
          >
            {t.adminDevices.tabOnlineHosts} ({onlineTotal})
          </button>
        </div>

        <FilterBar onSubmit={handleSearch} onReset={handleReset}>
          <div className="search-box">
            <input
              className="input input-sm"
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
              placeholder={t.adminDevices.searchPlaceholder}
              aria-label={t.common.search}
            />
          </div>
          <select
            className="select select-sm"
            value={osFilter}
            aria-label={t.adminDevices.colOs}
            onChange={(e) => {
              setOsFilter(e.target.value);
              setOffset(0);
            }}
          >
            <option value="all">{t.adminDevices.osAll}</option>
            {OS_OPTIONS.map((os) => (
              <option key={os} value={os}>
                {os}
              </option>
            ))}
          </select>

          {tab === "bound" ? (
            <select
              className="select select-sm"
              value={statusFilter}
              aria-label={t.adminDevices.colStatus}
              onChange={(e) => {
                setStatusFilter(e.target.value);
                setOffset(0);
              }}
            >
              <option value="all">{t.adminDevices.statusAll}</option>
              <option value="online">{t.common.online}</option>
              <option value="offline">{t.common.offline}</option>
            </select>
          ) : (
            <>
              <select
                className="select select-sm"
                value={ownerTypeFilter}
                aria-label={t.adminDevices.colOwner}
                onChange={(e) => {
                  setOwnerTypeFilter(e.target.value);
                  setOffset(0);
                }}
              >
                <option value="all">{t.adminDevices.ownerAll}</option>
                <option value="bound">{t.adminDevices.ownerBound}</option>
                <option value="guest">{t.adminDevices.ownerGuest}</option>
              </select>
              <select
                className="select select-sm"
                value={statusFilter}
                aria-label={t.adminDevices.colStatus}
                onChange={(e) => {
                  setStatusFilter(e.target.value);
                  setOffset(0);
                }}
              >
                <option value="all">{t.adminDevices.statusAll}</option>
                <option value="busy">{t.adminDevices.statusBusy}</option>
                <option value="idle">{t.adminDevices.statusIdle}</option>
              </select>
            </>
          )}
        </FilterBar>

        {tab === "bound" ? (
          <BatchActionBar
            count={selectedIds.length}
            onClear={() => setSelectedIds([])}
          >
            <button
              type="button"
              className="btn btn-danger btn-sm"
              onClick={() => setBatchUnbindOpen(true)}
            >
              <IconUnlink />
              <span>{t.adminDevices.batchUnbind}</span>
            </button>
          </BatchActionBar>
        ) : null}

        {error ? (
          <div className="alert alert-danger" style={{ marginBottom: "14px" }}>
            {error}
          </div>
        ) : null}

        {loading && boundDevices.length === 0 && onlineHosts.length === 0 ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : tab === "bound" ? (
          boundDevices.length === 0 ? (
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
                        checked={allBoundSelected}
                        onChange={toggleSelectAllBound}
                        aria-label={t.common.selectAll}
                      />
                    </th>
                    <th>{t.adminDevices.colOwner}</th>
                    <th>{t.adminDevices.colDevice}</th>
                    <th>{t.adminDevices.colCode}</th>
                    <th>{t.adminDevices.colOs}</th>
                    <th>{t.adminDevices.colStatus}</th>
                    <th>{t.adminDevices.colSessions}</th>
                    <th>{t.adminDevices.colLastSeen}</th>
                    <th>{t.common.actions}</th>
                  </tr>
                </thead>
                <tbody>
                  {boundDevices.map((d) => (
                    <tr key={d.id}>
                      <td className="table-check-col">
                        <input
                          type="checkbox"
                          className="table-check"
                          checked={selectedIds.includes(d.id)}
                          onChange={() => toggleSelect(d.id)}
                          aria-label={d.alias || d.hostname}
                        />
                      </td>
                      <td className="mono small">@{d.ownerUsername}</td>
                      <td>
                        <button
                          type="button"
                          className="link-btn"
                          onClick={() => openDetail(d.code)}
                        >
                          {d.alias || d.hostname}
                        </button>
                        {d.alias && d.alias !== d.hostname ? (
                          <div className="small muted">{d.hostname}</div>
                        ) : null}
                      </td>
                      <td>
                        <button
                          type="button"
                          className="link-btn mono num"
                          onClick={() => openDetail(d.code)}
                        >
                          {formatControlCode(d.code)}
                        </button>
                      </td>
                      <td className="small">{d.os || "—"}</td>
                      <td>
                        <span
                          className={`badge ${
                            d.online ? "badge-good" : "badge-neutral"
                          }`}
                        >
                          <span className="dot" />
                          <span>
                            {d.online ? t.common.online : t.common.offline}
                          </span>
                        </span>
                      </td>
                      <td className="num">{d.activeSessions}</td>
                      <td className="small muted num">
                        {formatTimestamp(d.lastSeenAt, locale)}
                      </td>
                      <td>
                        <div className="row-actions">
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            onClick={() => openDetail(d.code)}
                            aria-label={t.common.viewDetail}
                            title={t.common.viewDetail}
                          >
                            <IconEye />
                          </button>
                          <button
                            type="button"
                            className="btn btn-danger btn-sm"
                            onClick={() => setUnbinding(d)}
                          >
                            <IconUnlink />
                            <span>{t.adminDevices.unbindBtn}</span>
                          </button>
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )
        ) : onlineHosts.length === 0 ? (
          <div className="empty-state">{t.common.empty}</div>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>{t.adminDevices.colCode}</th>
                  <th>{t.adminDevices.colDevice}</th>
                  <th>{t.adminDevices.colOs}</th>
                  <th>{t.adminDevices.colOwner}</th>
                  <th>{t.adminDevices.colSessions}</th>
                  <th>{t.common.actions}</th>
                </tr>
              </thead>
              <tbody>
                {onlineHosts.map((h) => (
                  <tr key={h.code}>
                    <td>
                      <button
                        type="button"
                        className="link-btn mono num"
                        onClick={() => openDetail(h.code)}
                      >
                        {formatControlCode(h.code)}
                      </button>
                    </td>
                    <td>
                      <button
                        type="button"
                        className="link-btn"
                        onClick={() => openDetail(h.code)}
                      >
                        {h.name || "—"}
                      </button>
                    </td>
                    <td className="small">{h.os || "—"}</td>
                    <td>
                      {h.username ? (
                        <span className="mono small">@{h.username}</span>
                      ) : (
                        <span className="badge badge-neutral">
                          {t.adminDevices.guestHost}
                        </span>
                      )}
                    </td>
                    <td className="num">{h.activeSessions}</td>
                    <td>
                      <div className="row-actions">
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() => openDetail(h.code)}
                          aria-label={t.common.viewDetail}
                          title={t.common.viewDetail}
                        >
                          <IconEye />
                        </button>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          disabled={h.activeSessions === 0}
                          onClick={() => setKickHostCode(h.code)}
                        >
                          <IconTrash />
                          <span>{t.adminDevices.kickSessionsBtn}</span>
                        </button>
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          onClick={() => setDisconnectHostCode(h.code)}
                        >
                          <IconPower />
                          <span>{t.adminDevices.disconnectHostBtn}</span>
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        <Pagination
          total={activeTotal}
          limit={limit}
          offset={offset}
          loading={loading}
          onChange={(nextOffset, nextLimit) => {
            setLimit(nextLimit);
            setOffset(nextOffset);
          }}
        />
      </div>

      <Drawer
        open={detailCode !== null}
        title={
          detailCode !== null
            ? `${t.adminDevices.detailTitle} (${formatControlCode(detailCode)})`
            : t.adminDevices.detailTitle
        }
        subtitle={detailData?.onlineHost?.name ?? detailData?.boundDevice?.hostname ?? undefined}
        onClose={() => setDetailCode(null)}
        headerActions={
          detailCode !== null ? (
            <>
              {detailData?.onlineHost ? (
                <>
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    disabled={detailData.activeSessions.length === 0}
                    onClick={() => setKickHostCode(detailCode)}
                  >
                    <IconTrash />
                    <span>{t.adminDevices.kickSessionsBtn}</span>
                  </button>
                  <button
                    type="button"
                    className="btn btn-danger btn-sm"
                    onClick={() => setDisconnectHostCode(detailCode)}
                  >
                    <IconPower />
                    <span>{t.adminDevices.disconnectHostBtn}</span>
                  </button>
                </>
              ) : null}
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                disabled={detailLoading}
                onClick={() => void loadDetail(detailCode)}
              >
                <IconRefresh />
              </button>
            </>
          ) : null
        }
      >
        {detailError ? <div className="alert alert-danger">{detailError}</div> : null}
        {detailLoading && !detailData ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : detailData ? (
          <>
            <div className="tabs">
              <button
                type="button"
                className={`tab-btn${detailTab === "overview" ? " active" : ""}`}
                onClick={() => setDetailTab("overview")}
              >
                {t.adminDevices.tabOverview}
              </button>
              <button
                type="button"
                className={`tab-btn${detailTab === "sessions" ? " active" : ""}`}
                onClick={() => setDetailTab("sessions")}
              >
                {t.adminDevices.tabActiveSessions} ({detailData.activeSessions.length})
              </button>
              <button
                type="button"
                className={`tab-btn${detailTab === "connections" ? " active" : ""}`}
                onClick={() => setDetailTab("connections")}
              >
                {t.adminDevices.tabRecentConnections} ({detailData.recentConnections.length})
              </button>
            </div>

            {detailTab === "overview" ? (
              <div className="drawer-kv-grid">
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.adminDevices.colCode}</div>
                  <div className="drawer-kv-value mono num">
                    {formatControlCode(detailCode)}
                  </div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.adminDevices.colStatus}</div>
                  <div className="drawer-kv-value">
                    {detailData.onlineHost ? (
                      <span className="badge badge-good">
                        <span className="dot" />
                        <span>{t.adminDevices.hostOnline}</span>
                      </span>
                    ) : (
                      <span className="badge badge-neutral">
                        {t.adminDevices.hostOffline}
                      </span>
                    )}
                  </div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.adminDevices.colDevice}</div>
                  <div className="drawer-kv-value">
                    {detailData.onlineHost?.name ||
                      detailData.boundDevice?.alias ||
                      detailData.boundDevice?.hostname ||
                      "—"}
                  </div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.adminDevices.colOs}</div>
                  <div className="drawer-kv-value">
                    {detailData.onlineHost?.os || detailData.boundDevice?.os || "—"}
                  </div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.adminDevices.colOwner}</div>
                  <div className="drawer-kv-value mono">
                    {detailData.boundDevice
                      ? `@${detailData.boundDevice.ownerUsername}`
                      : detailData.onlineHost?.username
                      ? `@${detailData.onlineHost.username}`
                      : t.adminDevices.guestHost}
                  </div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.adminDevices.colSessions}</div>
                  <div className="drawer-kv-value num">
                    {detailData.onlineHost?.activeSessions ?? detailData.activeSessions.length}
                  </div>
                </div>
                {detailData.boundDevice ? (
                  <>
                    <div className="drawer-kv-item">
                      <div className="drawer-kv-label">{t.adminDevices.colLastSeen}</div>
                      <div className="drawer-kv-value num">
                        {formatTimestamp(detailData.boundDevice.lastSeenAt, locale)}
                      </div>
                    </div>
                    <div className="drawer-kv-item">
                      <div className="drawer-kv-label">Device ID</div>
                      <div className="drawer-kv-value mono small">
                        {detailData.boundDevice.id}
                      </div>
                    </div>
                  </>
                ) : null}
              </div>
            ) : detailTab === "sessions" ? (
              detailData.activeSessions.length === 0 ? (
                <div className="empty-state">{t.common.empty}</div>
              ) : (
                <div className="table-wrap">
                  <table className="table">
                    <thead>
                      <tr>
                        <th>{t.sessions.colController}</th>
                        <th>{t.sessions.colCurrentBps}</th>
                        <th>{t.sessions.colTraffic}</th>
                        <th>{t.common.actions}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {detailData.activeSessions.map((s) => (
                        <tr key={s.sessionId}>
                          <td>
                            <div>{s.controllerName}</div>
                            <div className="mono small muted">{s.controllerIp}</div>
                          </td>
                          <td className={`mono small num${s.currentBps > 0 ? " bps-active" : ""}`}>
                            {formatBitrateBps(s.currentBps)}
                          </td>
                          <td className="num small">
                            {formatBytes(s.relayBytes)} / {formatBytes(s.fileBytes)}
                          </td>
                          <td>
                            <button
                              type="button"
                              className="btn btn-danger btn-sm"
                              onClick={() => void handleKickDrawerSession(s.sessionId)}
                            >
                              {t.sessions.kickBtn}
                            </button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )
            ) : detailData.recentConnections.length === 0 ? (
              <div className="empty-state">{t.common.empty}</div>
            ) : (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>{t.logs.colTime}</th>
                      <th>{t.logs.colController}</th>
                      <th>{t.logs.colTraffic}</th>
                      <th>{t.logs.colEndReason}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {detailData.recentConnections.map((c) => (
                      <tr key={c.id}>
                        <td className="small muted num">
                          {formatTimestamp(c.startedAt, locale)}
                        </td>
                        <td className="small">
                          <div>{c.controllerName}</div>
                          <div className="mono muted">{c.controllerIp}</div>
                        </td>
                        <td className="num small">
                          {formatBytes(c.relayBytes)} / {formatBytes(c.fileBytes)}
                        </td>
                        <td className="mono small muted">
                          {c.endedAt === null ? t.logs.ongoing : c.endReason || "—"}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </>
        ) : null}
      </Drawer>

      <ConfirmModal
        open={unbinding !== null}
        title={t.adminDevices.unbindTitle}
        body={t.adminDevices.unbindBody.replace(
          "{name}",
          unbinding ? unbinding.alias || unbinding.hostname : ""
        )}
        confirmLabel={t.adminDevices.unbindBtn}
        busy={busy}
        onConfirm={handleUnbind}
        onClose={() => setUnbinding(null)}
      />

      <ConfirmModal
        open={batchUnbindOpen}
        title={t.adminDevices.batchUnbindTitle}
        body={t.adminDevices.batchUnbindBody.replace(
          "{n}",
          String(selectedIds.length)
        )}
        confirmLabel={t.adminDevices.batchUnbind}
        busy={busy}
        onConfirm={handleBatchUnbind}
        onClose={() => setBatchUnbindOpen(false)}
      />

      <ConfirmModal
        open={kickHostCode !== null}
        title={t.adminDevices.kickSessionsTitle}
        body={t.adminDevices.kickSessionsBody.replace(
          "{code}",
          formatControlCode(kickHostCode)
        )}
        confirmLabel={t.adminDevices.kickSessionsBtn}
        busy={busy}
        onConfirm={handleKickHostSessions}
        onClose={() => setKickHostCode(null)}
      />

      <ConfirmModal
        open={disconnectHostCode !== null}
        title={t.adminDevices.disconnectHostTitle}
        body={t.adminDevices.disconnectHostBody.replace(
          "{code}",
          formatControlCode(disconnectHostCode)
        )}
        confirmLabel={t.adminDevices.disconnectHostBtn}
        busy={busy}
        onConfirm={handleDisconnectHost}
        onClose={() => setDisconnectHostCode(null)}
      />
    </div>
  );
}
