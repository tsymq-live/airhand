import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { DeviceOsIcon, IconCopy, IconEdit, IconFolder, IconPlus, IconRefresh, IconTrash, IconUnlink } from "../../components/Icons";
import { ConfirmModal, Modal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { OnlineBadge, PageHeader, useCopyToast } from "../../components/Ui";
import { api, isAbortError } from "../../lib/api";
import { formatControlCode, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { DeviceGroupRecord, OwnedDeviceView, SavedDeviceRecord } from "../../lib/types";

type DeviceEditTarget = { kind: "owned"; device: OwnedDeviceView } | { kind: "saved"; device: SavedDeviceRecord };

function ModalFooter({ saving, cancelLabel, saveLabel, savingLabel, formId, onClose }: {
  saving: boolean; cancelLabel: string; saveLabel: string; savingLabel: string; formId: string; onClose: () => void;
}) {
  return (
    <>
      <button type="button" className="btn btn-secondary" disabled={saving} onClick={onClose}>{cancelLabel}</button>
      <button type="submit" form={formId} className="btn btn-primary" disabled={saving}>{saving ? savingLabel : saveLabel}</button>
    </>
  );
}

export function MyDevicesPage() {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const tRef = useRef(t);
  tRef.current = t;
  const locale = lang === "zh" ? "zh-CN" : "en-US";
  const copy = useCopyToast();

  const [owned, setOwned] = useState<OwnedDeviceView[]>([]);
  const [saved, setSaved] = useState<SavedDeviceRecord[]>([]);
  const [groups, setGroups] = useState<DeviceGroupRecord[]>([]);
  const [selectedGroup, setSelectedGroup] = useState("all");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [groupModalOpen, setGroupModalOpen] = useState(false);
  const [editingGroup, setEditingGroup] = useState<DeviceGroupRecord | null>(null);
  const [groupName, setGroupName] = useState("");
  const [groupSortOrder, setGroupSortOrder] = useState("0");
  const [deletingGroup, setDeletingGroup] = useState<DeviceGroupRecord | null>(null);
  const [editDevice, setEditDevice] = useState<DeviceEditTarget | null>(null);
  const [deviceAlias, setDeviceAlias] = useState("");
  const [deviceGroupId, setDeviceGroupId] = useState("");
  const [unbindingOwned, setUnbindingOwned] = useState<OwnedDeviceView | null>(null);
  const [deletingSaved, setDeletingSaved] = useState<SavedDeviceRecord | null>(null);
  const [saving, setSaving] = useState(false);
  const [modalError, setModalError] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const reqSeqRef = useRef(0);

  const load = useCallback(async () => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    const seq = ++reqSeqRef.current;
    setLoading(true);
    try {
      const res = await api.listDevices(ac.signal);
      if (reqSeqRef.current !== seq) return;
      setOwned(res.ownedDevices);
      setSaved(res.savedDevices);
      setGroups(res.groups);
      setError(null);
    } catch (err) {
      if (isAbortError(err) || reqSeqRef.current !== seq) return;
      setError(apiErrorMessage(err, tRef.current));
    } finally {
      if (reqSeqRef.current === seq) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
    return () => {
      reqSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
    };
  }, [load]);

  const groupNameMap = new Map(groups.map((g) => [g.id, g.name]));
  const matchesGroup = (groupId: string | null) =>
    selectedGroup === "all" || (selectedGroup === "ungrouped" ? groupId === null : groupId === selectedGroup);
  const filteredOwned = owned.filter((d) => matchesGroup(d.groupId));
  const filteredSaved = saved.filter((d) => matchesGroup(d.groupId));

  const runAction = async (fn: () => Promise<void>, toastMsg?: string, onModalError?: boolean) => {
    setSaving(true);
    try {
      await fn();
      if (toastMsg) toast(toastMsg, "good");
      await load();
    } catch (err) {
      const msg = apiErrorMessage(err, t);
      if (onModalError) setModalError(msg); else toast(msg, "danger");
    } finally { setSaving(false); }
  };

  const openGroupModal = (group: DeviceGroupRecord | null) => {
    setEditingGroup(group);
    setGroupName(group?.name ?? "");
    setGroupSortOrder(String(group ? group.sortOrder : groups.length));
    setModalError(null);
    setGroupModalOpen(true);
  };

  const handleSaveGroup = (e: FormEvent) => {
    e.preventDefault();
    setModalError(null);
    const payload = { name: groupName.trim(), sortOrder: Number.parseInt(groupSortOrder, 10) || 0 };
    void runAction(async () => {
      if (editingGroup) await api.updateGroup(editingGroup.id, payload);
      else await api.createGroup(payload);
      setGroupModalOpen(false);
    }, editingGroup ? t.myDevices.groupUpdatedToast : t.myDevices.groupCreatedToast, true);
  };

  const openEditDevice = (target: DeviceEditTarget) => {
    setEditDevice(target);
    setDeviceAlias(target.device.alias);
    setDeviceGroupId(target.device.groupId ?? "");
    setModalError(null);
  };

  const handleSaveDevice = (e: FormEvent) => {
    if (!editDevice) return;
    e.preventDefault();
    setModalError(null);
    const payload = { alias: deviceAlias.trim(), groupId: deviceGroupId || null };
    void runAction(async () => {
      if (editDevice.kind === "owned") await api.updateOwnedDevice(editDevice.device.id, payload);
      else await api.updateSavedDevice(editDevice.device.id, payload);
      setEditDevice(null);
    }, t.myDevices.updatedToast, true);
  };

  const renderCard = (
    id: string, icon: ReactNode, title: string, subtitle: string, code: number,
    headRight: ReactNode, extra: ReactNode, onEdit: () => void,
    dangerIcon: ReactNode, dangerLabel: string, onDanger: () => void,
  ) => (
    <div key={id} className="device-card">
      <div className="device-head">
        <div className="device-head-main">
          {icon}
          <div style={{ minWidth: 0 }}>
            <div className="ellipsis" style={{ fontWeight: 650, fontSize: "15px" }}>{title}</div>
            <div className="small muted ellipsis">{subtitle}</div>
          </div>
        </div>
        {headRight}
      </div>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "10px" }}>
        <div className="device-code num">{formatControlCode(code)}</div>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void copy(String(code).padStart(6, "0"))}>
          <IconCopy /><span>{t.common.copy}</span>
        </button>
      </div>
      {extra}
      <div className="row-actions" style={{ marginTop: "4px" }}>
        <button type="button" className="btn btn-secondary btn-sm" onClick={onEdit}><IconEdit /><span>{t.common.edit}</span></button>
        <button type="button" className="btn btn-danger btn-sm" onClick={onDanger}>{dangerIcon}<span>{dangerLabel}</span></button>
      </div>
    </div>
  );

  return (
    <div>
      <PageHeader title={t.myDevices.title} desc={t.myDevices.desc}>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void load()}><IconRefresh /><span>{t.common.refresh}</span></button>
        <button type="button" className="btn btn-primary btn-sm" onClick={() => openGroupModal(null)}><IconPlus /><span>{t.myDevices.newGroupBtn}</span></button>
      </PageHeader>

      {error ? <div className="alert alert-danger" style={{ marginBottom: "16px" }}>{error}</div> : null}

      <div className="card" style={{ marginBottom: "18px", padding: "14px 16px" }}>
        <div className="preset-group">
          <button type="button" className={`chip${selectedGroup === "all" ? " active" : ""}`} onClick={() => setSelectedGroup("all")}>
            {t.myDevices.allGroups} ({owned.length + saved.length})
          </button>
          <button type="button" className={`chip${selectedGroup === "ungrouped" ? " active" : ""}`} onClick={() => setSelectedGroup("ungrouped")}>
            {t.myDevices.ungrouped}
          </button>
          {groups.map((g) => (
            <div key={g.id} style={{ display: "inline-flex", alignItems: "center", gap: "4px" }}>
              <button type="button" className={`chip${selectedGroup === g.id ? " active" : ""}`} onClick={() => setSelectedGroup(g.id)}>
                <IconFolder style={{ marginRight: "5px", verticalAlign: "-3px" }} /><span>{g.name}</span>
              </button>
              <button type="button" className="icon-btn" title={t.myDevices.editGroupTitle} aria-label={`${t.myDevices.editGroupTitle} ${g.name}`} onClick={() => openGroupModal(g)}><IconEdit /></button>
              <button type="button" className="icon-btn" title={t.myDevices.deleteGroupTitle} aria-label={`${t.myDevices.deleteGroupTitle} ${g.name}`} onClick={() => setDeletingGroup(g)}><IconTrash /></button>
            </div>
          ))}
        </div>
      </div>

      {loading && owned.length === 0 && saved.length === 0 ? (
        <div className="card"><div className="empty-state">{t.common.loading}</div></div>
      ) : (
        <div className="form-stack" style={{ gap: "20px" }}>
          <section className="card">
            <div className="card-header"><h2 className="card-title">{t.myDevices.ownedSectionTitle} ({filteredOwned.length})</h2></div>
            {filteredOwned.length === 0 ? (
              <div className="empty-state">{t.common.empty}</div>
            ) : (
              <div className="device-grid">
                {filteredOwned.map((d) => {
                  const osLabel = d.liveOs || d.os;
                  const hostLabel = d.liveName || d.hostname;
                  const gName = d.groupId ? groupNameMap.get(d.groupId) : null;
                  return renderCard(
                    d.id,
                    <DeviceOsIcon os={osLabel} hostname={hostLabel} name={d.alias} size={36} />,
                    d.alias || hostLabel,
                    `${d.hostname}${osLabel ? ` · ${osLabel}` : ""}`, d.code,
                    <OnlineBadge online={d.online} onlineText={t.common.online} offlineText={t.common.offline} />,
                    <>
                      <div style={{ display: "flex", flexWrap: "wrap", gap: "6px", alignItems: "center" }}>
                        <span className="badge badge-neutral">{gName ?? t.myDevices.ungrouped}</span>
                        {d.activeSessions > 0 ? <span className="badge badge-teal num">{t.myDevices.activeSessions.replace("{n}", String(d.activeSessions))}</span> : null}
                      </div>
                      <div className="small muted num">{t.myDevices.lastSeen.replace("{time}", formatTimestamp(d.lastSeenAt, locale))}</div>
                    </>,
                    () => openEditDevice({ kind: "owned", device: d }),
                    <IconUnlink />, t.myDevices.unbindBtn, () => setUnbindingOwned(d),
                  );
                })}
              </div>
            )}
          </section>

          <section className="card">
            <div className="card-header"><h2 className="card-title">{t.myDevices.savedSectionTitle} ({filteredSaved.length})</h2></div>
            {filteredSaved.length === 0 ? (
              <div className="empty-state">{t.common.empty}</div>
            ) : (
              <div className="device-grid">
                {filteredSaved.map((s) => {
                  const gName = s.groupId ? groupNameMap.get(s.groupId) : null;
                  return renderCard(
                    s.id,
                    <DeviceOsIcon os={s.hostOs} hostname={s.hostName} name={s.alias} size={36} />,
                    s.alias || s.hostName || formatControlCode(s.code),
                    `${s.hostName || "—"}${s.hostOs ? ` · ${s.hostOs}` : ""}`, s.code,
                    <span className="badge badge-neutral">{gName ?? t.myDevices.ungrouped}</span>,
                    null,
                    () => openEditDevice({ kind: "saved", device: s }),
                    <IconTrash />, t.common.delete, () => setDeletingSaved(s),
                  );
                })}
              </div>
            )}
          </section>
        </div>
      )}

      <Modal
        open={groupModalOpen} title={editingGroup ? t.myDevices.editGroupTitle : t.myDevices.newGroupTitle}
        onClose={() => setGroupModalOpen(false)}
        footer={<ModalFooter saving={saving} cancelLabel={t.common.cancel} saveLabel={t.common.save} savingLabel={t.common.saving} formId="group-form" onClose={() => setGroupModalOpen(false)} />}
      >
        <form id="group-form" className="form-stack" onSubmit={handleSaveGroup}>
          {modalError ? <div className="alert alert-danger">{modalError}</div> : null}
          <div className="field">
            <label className="field-label" htmlFor="grp-name">{t.myDevices.groupName}</label>
            <input id="grp-name" className="input" value={groupName} onChange={(e) => setGroupName(e.target.value)} required maxLength={48} />
          </div>
          <div className="field">
            <label className="field-label" htmlFor="grp-sort">{t.myDevices.sortOrder}</label>
            <input id="grp-sort" type="number" className="input num" value={groupSortOrder} onChange={(e) => setGroupSortOrder(e.target.value)} />
          </div>
        </form>
      </Modal>

      <Modal
        open={editDevice !== null} title={t.myDevices.editDeviceTitle}
        onClose={() => setEditDevice(null)}
        footer={<ModalFooter saving={saving} cancelLabel={t.common.cancel} saveLabel={t.common.save} savingLabel={t.common.saving} formId="edit-device-form" onClose={() => setEditDevice(null)} />}
      >
        <form id="edit-device-form" className="form-stack" onSubmit={handleSaveDevice}>
          {modalError ? <div className="alert alert-danger">{modalError}</div> : null}
          <div className="field">
            <label className="field-label" htmlFor="dev-alias">{t.myDevices.deviceAlias}</label>
            <input id="dev-alias" className="input" value={deviceAlias} onChange={(e) => setDeviceAlias(e.target.value)} maxLength={64} />
          </div>
          <div className="field">
            <label className="field-label" htmlFor="dev-group">{t.myDevices.deviceGroup}</label>
            <select id="dev-group" className="select" value={deviceGroupId} onChange={(e) => setDeviceGroupId(e.target.value)}>
              <option value="">{t.myDevices.ungrouped}</option>
              {groups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
            </select>
          </div>
        </form>
      </Modal>

      <ConfirmModal
        open={deletingGroup !== null} title={t.myDevices.deleteGroupTitle}
        body={t.myDevices.deleteGroupBody.replace("{name}", deletingGroup?.name ?? "")}
        confirmLabel={t.common.delete} busy={saving}
        onConfirm={() => { if (deletingGroup) void runAction(async () => {
          await api.deleteGroup(deletingGroup.id);
          if (selectedGroup === deletingGroup.id) setSelectedGroup("all");
          setDeletingGroup(null);
        }, t.myDevices.groupDeletedToast); }}
        onClose={() => setDeletingGroup(null)}
      />

      <ConfirmModal
        open={unbindingOwned !== null} title={t.myDevices.unbindTitle}
        body={t.myDevices.unbindBody.replace("{name}", unbindingOwned ? unbindingOwned.alias || unbindingOwned.hostname : "")}
        confirmLabel={t.myDevices.unbindBtn} busy={saving}
        onConfirm={() => { if (unbindingOwned) void runAction(async () => {
          await api.unbindOwnedDevice(unbindingOwned.id);
          setUnbindingOwned(null);
        }, t.myDevices.unboundToast); }}
        onClose={() => setUnbindingOwned(null)}
      />

      <ConfirmModal
        open={deletingSaved !== null} title={t.myDevices.deleteSavedTitle}
        body={t.myDevices.deleteSavedBody.replace("{name}", deletingSaved ? deletingSaved.alias || deletingSaved.hostName : "")}
        confirmLabel={t.common.delete} busy={saving}
        onConfirm={() => { if (deletingSaved) void runAction(async () => {
          await api.deleteSavedDevice(deletingSaved.id);
          setDeletingSaved(null);
        }, t.myDevices.savedDeletedToast); }}
        onClose={() => setDeletingSaved(null)}
      />
    </div>
  );
}
