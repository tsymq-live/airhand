import { useCallback, useEffect, useState, type FormEvent } from "react";
import {
  IconCopy,
  IconEdit,
  IconFolder,
  IconPlus,
  IconRefresh,
  IconTrash,
  IconUnlink,
} from "../../components/Icons";
import { ConfirmModal, Modal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import { formatControlCode, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type {
  DeviceGroupRecord,
  OwnedDeviceView,
  SavedDeviceRecord,
} from "../../lib/types";

type DeviceEditTarget =
  | { kind: "owned"; device: OwnedDeviceView }
  | { kind: "saved"; device: SavedDeviceRecord };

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

export function MyDevicesPage() {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [owned, setOwned] = useState<OwnedDeviceView[]>([]);
  const [saved, setSaved] = useState<SavedDeviceRecord[]>([]);
  const [groups, setGroups] = useState<DeviceGroupRecord[]>([]);
  const [selectedGroup, setSelectedGroup] = useState<string>("all");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [groupModalOpen, setGroupModalOpen] = useState(false);
  const [editingGroup, setEditingGroup] = useState<DeviceGroupRecord | null>(null);
  const [groupName, setGroupName] = useState("");
  const [groupSortOrder, setGroupSortOrder] = useState("0");
  const [deletingGroup, setDeletingGroup] = useState<DeviceGroupRecord | null>(null);

  const [editDevice, setEditDevice] = useState<DeviceEditTarget | null>(null);
  const [deviceAlias, setDeviceAlias] = useState("");
  const [deviceGroupId, setDeviceGroupId] = useState<string>("");

  const [unbindingOwned, setUnbindingOwned] = useState<OwnedDeviceView | null>(null);
  const [deletingSaved, setDeletingSaved] = useState<SavedDeviceRecord | null>(null);

  const [saving, setSaving] = useState(false);
  const [modalError, setModalError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.listDevices();
      setOwned(res.ownedDevices);
      setSaved(res.savedDevices);
      setGroups(res.groups);
      setError(null);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    void load();
  }, [load]);

  const groupNameMap = new Map(groups.map((g) => [g.id, g.name]));

  const matchesGroup = (groupId: string | null) => {
    if (selectedGroup === "all") return true;
    if (selectedGroup === "ungrouped") return groupId === null;
    return groupId === selectedGroup;
  };

  const filteredOwned = owned.filter((d) => matchesGroup(d.groupId));
  const filteredSaved = saved.filter((d) => matchesGroup(d.groupId));

  const openCreateGroup = () => {
    setEditingGroup(null);
    setGroupName("");
    setGroupSortOrder(String(groups.length));
    setModalError(null);
    setGroupModalOpen(true);
  };

  const openEditGroup = (group: DeviceGroupRecord) => {
    setEditingGroup(group);
    setGroupName(group.name);
    setGroupSortOrder(String(group.sortOrder));
    setModalError(null);
    setGroupModalOpen(true);
  };

  const handleSaveGroup = async (e: FormEvent) => {
    e.preventDefault();
    setModalError(null);
    const sortOrder = Number.parseInt(groupSortOrder, 10) || 0;
    setSaving(true);
    try {
      if (editingGroup) {
        await api.updateGroup(editingGroup.id, {
          name: groupName.trim(),
          sortOrder,
        });
        toast(t.myDevices.groupUpdatedToast, "good");
      } else {
        await api.createGroup({
          name: groupName.trim(),
          sortOrder,
        });
        toast(t.myDevices.groupCreatedToast, "good");
      }
      setGroupModalOpen(false);
      await load();
    } catch (err) {
      setModalError(apiErrorMessage(err, t));
    } finally {
      setSaving(false);
    }
  };

  const handleDeleteGroup = async () => {
    if (!deletingGroup) return;
    setSaving(true);
    try {
      await api.deleteGroup(deletingGroup.id);
      if (selectedGroup === deletingGroup.id) {
        setSelectedGroup("all");
      }
      setDeletingGroup(null);
      toast(t.myDevices.groupDeletedToast, "good");
      await load();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setSaving(false);
    }
  };

  const openEditDevice = (target: DeviceEditTarget) => {
    setEditDevice(target);
    setDeviceAlias(target.device.alias);
    setDeviceGroupId(target.device.groupId ?? "");
    setModalError(null);
  };

  const handleSaveDevice = async (e: FormEvent) => {
    if (!editDevice) return;
    e.preventDefault();
    setModalError(null);
    setSaving(true);
    try {
      const payload = {
        alias: deviceAlias.trim(),
        groupId: deviceGroupId || null,
      };
      if (editDevice.kind === "owned") {
        await api.updateOwnedDevice(editDevice.device.id, payload);
      } else {
        await api.updateSavedDevice(editDevice.device.id, payload);
      }
      setEditDevice(null);
      toast(t.myDevices.updatedToast, "good");
      await load();
    } catch (err) {
      setModalError(apiErrorMessage(err, t));
    } finally {
      setSaving(false);
    }
  };

  const handleUnbindOwned = async () => {
    if (!unbindingOwned) return;
    setSaving(true);
    try {
      await api.unbindOwnedDevice(unbindingOwned.id);
      setUnbindingOwned(null);
      toast(t.myDevices.unboundToast, "good");
      await load();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setSaving(false);
    }
  };

  const handleDeleteSaved = async () => {
    if (!deletingSaved) return;
    setSaving(true);
    try {
      await api.deleteSavedDevice(deletingSaved.id);
      setDeletingSaved(null);
      toast(t.myDevices.savedDeletedToast, "good");
      await load();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setSaving(false);
    }
  };

  const handleCopyCode = async (code: number) => {
    const raw = String(code).padStart(6, "0");
    const ok = await copyText(raw);
    toast(ok ? t.common.copied : t.common.copyFailed, ok ? "good" : "danger");
  };

  return (
    <div>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t.myDevices.title}</h1>
          <p className="page-desc">{t.myDevices.desc}</p>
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
          <button
            type="button"
            className="btn btn-primary btn-sm"
            onClick={openCreateGroup}
          >
            <IconPlus />
            <span>{t.myDevices.newGroupBtn}</span>
          </button>
        </div>
      </div>

      {error ? (
        <div className="alert alert-danger" style={{ marginBottom: "16px" }}>
          {error}
        </div>
      ) : null}

      <div className="card" style={{ marginBottom: "18px", padding: "14px 16px" }}>
        <div className="preset-group">
          <button
            type="button"
            className={`chip${selectedGroup === "all" ? " active" : ""}`}
            onClick={() => setSelectedGroup("all")}
          >
            {t.myDevices.allGroups} ({owned.length + saved.length})
          </button>
          <button
            type="button"
            className={`chip${selectedGroup === "ungrouped" ? " active" : ""}`}
            onClick={() => setSelectedGroup("ungrouped")}
          >
            {t.myDevices.ungrouped}
          </button>
          {groups.map((g) => (
            <div
              key={g.id}
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: "4px",
              }}
            >
              <button
                type="button"
                className={`chip${selectedGroup === g.id ? " active" : ""}`}
                onClick={() => setSelectedGroup(g.id)}
              >
                <IconFolder style={{ marginRight: "5px", verticalAlign: "-3px" }} />
                <span>{g.name}</span>
              </button>
              <button
                type="button"
                className="icon-btn"
                title={t.myDevices.editGroupTitle}
                aria-label={`${t.myDevices.editGroupTitle} ${g.name}`}
                onClick={() => openEditGroup(g)}
              >
                <IconEdit />
              </button>
              <button
                type="button"
                className="icon-btn"
                title={t.myDevices.deleteGroupTitle}
                aria-label={`${t.myDevices.deleteGroupTitle} ${g.name}`}
                onClick={() => setDeletingGroup(g)}
              >
                <IconTrash />
              </button>
            </div>
          ))}
        </div>
      </div>

      {loading && owned.length === 0 && saved.length === 0 ? (
        <div className="card">
          <div className="empty-state">{t.common.loading}</div>
        </div>
      ) : (
        <div className="form-stack" style={{ gap: "20px" }}>
          <section className="card">
            <div className="card-header">
              <h2 className="card-title">
                {t.myDevices.ownedSectionTitle} ({filteredOwned.length})
              </h2>
            </div>

            {filteredOwned.length === 0 ? (
              <div className="empty-state">{t.common.empty}</div>
            ) : (
              <div className="device-grid">
                {filteredOwned.map((d) => {
                  const title = d.alias || d.liveName || d.hostname;
                  const osLabel = d.liveOs || d.os;
                  const gName = d.groupId ? groupNameMap.get(d.groupId) : null;
                  return (
                    <div key={d.id} className="device-card">
                      <div className="device-head">
                        <div>
                          <div style={{ fontWeight: 650, fontSize: "15px" }}>
                            {title}
                          </div>
                          <div className="small muted">
                            {d.hostname}
                            {osLabel ? ` · ${osLabel}` : ""}
                          </div>
                        </div>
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
                      </div>

                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: "10px",
                        }}
                      >
                        <div className="device-code num">
                          {formatControlCode(d.code)}
                        </div>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() => void handleCopyCode(d.code)}
                        >
                          <IconCopy />
                          <span>{t.common.copy}</span>
                        </button>
                      </div>

                      <div
                        style={{
                          display: "flex",
                          flexWrap: "wrap",
                          gap: "6px",
                          alignItems: "center",
                        }}
                      >
                        <span className="badge badge-neutral">
                          {gName ?? t.myDevices.ungrouped}
                        </span>
                        {d.activeSessions > 0 ? (
                          <span className="badge badge-teal num">
                            {t.myDevices.activeSessions.replace(
                              "{n}",
                              String(d.activeSessions)
                            )}
                          </span>
                        ) : null}
                      </div>

                      <div className="small muted num">
                        {t.myDevices.lastSeen.replace(
                          "{time}",
                          formatTimestamp(d.lastSeenAt, locale)
                        )}
                      </div>

                      <div className="row-actions" style={{ marginTop: "4px" }}>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() =>
                            openEditDevice({ kind: "owned", device: d })
                          }
                        >
                          <IconEdit />
                          <span>{t.common.edit}</span>
                        </button>
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          onClick={() => setUnbindingOwned(d)}
                        >
                          <IconUnlink />
                          <span>{t.myDevices.unbindBtn}</span>
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </section>

          <section className="card">
            <div className="card-header">
              <h2 className="card-title">
                {t.myDevices.savedSectionTitle} ({filteredSaved.length})
              </h2>
            </div>

            {filteredSaved.length === 0 ? (
              <div className="empty-state">{t.common.empty}</div>
            ) : (
              <div className="device-grid">
                {filteredSaved.map((s) => {
                  const title = s.alias || s.hostName || formatControlCode(s.code);
                  const gName = s.groupId ? groupNameMap.get(s.groupId) : null;
                  return (
                    <div key={s.id} className="device-card">
                      <div className="device-head">
                        <div>
                          <div style={{ fontWeight: 650, fontSize: "15px" }}>
                            {title}
                          </div>
                          <div className="small muted">
                            {s.hostName || "—"}
                            {s.hostOs ? ` · ${s.hostOs}` : ""}
                          </div>
                        </div>
                        <span className="badge badge-neutral">
                          {gName ?? t.myDevices.ungrouped}
                        </span>
                      </div>

                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: "10px",
                        }}
                      >
                        <div className="device-code num">
                          {formatControlCode(s.code)}
                        </div>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() => void handleCopyCode(s.code)}
                        >
                          <IconCopy />
                          <span>{t.common.copy}</span>
                        </button>
                      </div>

                      <div className="row-actions" style={{ marginTop: "4px" }}>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() =>
                            openEditDevice({ kind: "saved", device: s })
                          }
                        >
                          <IconEdit />
                          <span>{t.common.edit}</span>
                        </button>
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          onClick={() => setDeletingSaved(s)}
                        >
                          <IconTrash />
                          <span>{t.common.delete}</span>
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </section>
        </div>
      )}

      <Modal
        open={groupModalOpen}
        title={
          editingGroup
            ? t.myDevices.editGroupTitle
            : t.myDevices.newGroupTitle
        }
        onClose={() => setGroupModalOpen(false)}
        footer={
          <>
            <button
              type="button"
              className="btn btn-secondary"
              disabled={saving}
              onClick={() => setGroupModalOpen(false)}
            >
              {t.common.cancel}
            </button>
            <button
              type="submit"
              form="group-form"
              className="btn btn-primary"
              disabled={saving}
            >
              {saving ? t.common.saving : t.common.save}
            </button>
          </>
        }
      >
        <form
          id="group-form"
          className="form-stack"
          onSubmit={(e) => void handleSaveGroup(e)}
        >
          {modalError ? <div className="alert alert-danger">{modalError}</div> : null}
          <div className="field">
            <label className="field-label" htmlFor="grp-name">
              {t.myDevices.groupName}
            </label>
            <input
              id="grp-name"
              className="input"
              value={groupName}
              onChange={(e) => setGroupName(e.target.value)}
              required
              maxLength={48}
            />
          </div>
          <div className="field">
            <label className="field-label" htmlFor="grp-sort">
              {t.myDevices.sortOrder}
            </label>
            <input
              id="grp-sort"
              type="number"
              className="input num"
              value={groupSortOrder}
              onChange={(e) => setGroupSortOrder(e.target.value)}
            />
          </div>
        </form>
      </Modal>

      <Modal
        open={editDevice !== null}
        title={t.myDevices.editDeviceTitle}
        onClose={() => setEditDevice(null)}
        footer={
          <>
            <button
              type="button"
              className="btn btn-secondary"
              disabled={saving}
              onClick={() => setEditDevice(null)}
            >
              {t.common.cancel}
            </button>
            <button
              type="submit"
              form="edit-device-form"
              className="btn btn-primary"
              disabled={saving}
            >
              {saving ? t.common.saving : t.common.save}
            </button>
          </>
        }
      >
        <form
          id="edit-device-form"
          className="form-stack"
          onSubmit={(e) => void handleSaveDevice(e)}
        >
          {modalError ? <div className="alert alert-danger">{modalError}</div> : null}
          <div className="field">
            <label className="field-label" htmlFor="dev-alias">
              {t.myDevices.deviceAlias}
            </label>
            <input
              id="dev-alias"
              className="input"
              value={deviceAlias}
              onChange={(e) => setDeviceAlias(e.target.value)}
              maxLength={64}
            />
          </div>
          <div className="field">
            <label className="field-label" htmlFor="dev-group">
              {t.myDevices.deviceGroup}
            </label>
            <select
              id="dev-group"
              className="select"
              value={deviceGroupId}
              onChange={(e) => setDeviceGroupId(e.target.value)}
            >
              <option value="">{t.myDevices.ungrouped}</option>
              {groups.map((g) => (
                <option key={g.id} value={g.id}>
                  {g.name}
                </option>
              ))}
            </select>
          </div>
        </form>
      </Modal>

      <ConfirmModal
        open={deletingGroup !== null}
        title={t.myDevices.deleteGroupTitle}
        body={t.myDevices.deleteGroupBody.replace(
          "{name}",
          deletingGroup?.name ?? ""
        )}
        confirmLabel={t.common.delete}
        busy={saving}
        onConfirm={handleDeleteGroup}
        onClose={() => setDeletingGroup(null)}
      />

      <ConfirmModal
        open={unbindingOwned !== null}
        title={t.myDevices.unbindTitle}
        body={t.myDevices.unbindBody.replace(
          "{name}",
          unbindingOwned
            ? unbindingOwned.alias || unbindingOwned.hostname
            : ""
        )}
        confirmLabel={t.myDevices.unbindBtn}
        busy={saving}
        onConfirm={handleUnbindOwned}
        onClose={() => setUnbindingOwned(null)}
      />

      <ConfirmModal
        open={deletingSaved !== null}
        title={t.myDevices.deleteSavedTitle}
        body={t.myDevices.deleteSavedBody.replace(
          "{name}",
          deletingSaved ? deletingSaved.alias || deletingSaved.hostName : ""
        )}
        confirmLabel={t.common.delete}
        busy={saving}
        onConfirm={handleDeleteSaved}
        onClose={() => setDeletingSaved(null)}
      />
    </div>
  );
}
