import { useCallback, useEffect, useRef, useState, type ClipboardEvent, type KeyboardEvent } from "react";
import { FilterBar } from "../../components/FilterBar.tsx";
import { IconMessageSquare, IconRefresh, IconSend, IconTrash } from "../../components/Icons.tsx";
import { ConfirmModal } from "../../components/Modal.tsx";
import { Pagination } from "../../components/Pagination.tsx";
import {
  extractClipboardImages,
  formatTicketTime,
  MAX_TICKET_ATTACHMENTS,
  prepareTicketImage,
  TICKET_CATEGORIES,
  TICKET_PRIORITIES,
  TICKET_STATUSES,
  TicketAttachmentPicker,
  type TicketAttachmentDraft,
  ticketCategoryLabel,
  TicketDiagnosticsPanel,
  TicketLightbox,
  TicketMessageTimeline,
  ticketPriorityBadgeClass,
  ticketPriorityLabel,
  ticketStatusBadgeClass,
  ticketStatusLabel,
} from "../../components/TicketShared.tsx";
import { useToast } from "../../components/Toast.tsx";
import { PageHeader, SwitchRow } from "../../components/Ui.tsx";
import { api, isAbortError } from "../../lib/api.ts";
import { apiErrorMessage, useI18n } from "../../lib/i18n.ts";
import type {
  AdminTicketDetail,
  AdminTicketSummary,
  TicketCategory,
  TicketPriority,
  TicketStats,
  TicketStatus,
} from "../../lib/types.ts";

interface TicketsPageProps {
  onTicketStatsChange?: (stats: TicketStats) => void;
}

const EMPTY_STATS: TicketStats = {
  open: 0,
  inProgress: 0,
  waitingUser: 0,
  resolved: 0,
  closed: 0,
  unread: 0,
  active: 0,
};

export function TicketsPage({ onTicketStatsChange }: TicketsPageProps) {
  const { lang, t } = useI18n();
  const tRef = useRef(t);
  tRef.current = t;
  const { toast } = useToast();

  const [tickets, setTickets] = useState<AdminTicketSummary[]>([]);
  const [total, setTotal] = useState(0);
  const [stats, setStats] = useState<TicketStats>(EMPTY_STATS);
  const [statusFilter, setStatusFilter] = useState<string>("all");
  const [categoryFilter, setCategoryFilter] = useState<string>("all");
  const [priorityFilter, setPriorityFilter] = useState<string>("all");
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [searchInput, setSearchInput] = useState("");
  const [query, setQuery] = useState("");
  const [limit, setLimit] = useState(20);
  const [offset, setOffset] = useState(0);

  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<AdminTicketDetail | null>(null);
  const [loadingList, setLoadingList] = useState(true);
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [listError, setListError] = useState<string | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(true);

  const [busyMeta, setBusyMeta] = useState(false);
  const [busyReply, setBusyReply] = useState(false);
  const [busyDelete, setBusyDelete] = useState(false);
  const [deleteConfirmOpen, setDeleteConfirmOpen] = useState(false);

  const [replyBody, setReplyBody] = useState("");
  const [isInternal, setIsInternal] = useState(false);
  const [postStatus, setPostStatus] = useState<TicketStatus | "">("waiting_user");
  const [drafts, setDrafts] = useState<TicketAttachmentDraft[]>([]);
  const [lightbox, setLightbox] = useState<{ src: string; alt: string } | null>(null);

  const listAbortRef = useRef<AbortController | null>(null);
  const detailAbortRef = useRef<AbortController | null>(null);
  const timelineEndRef = useRef<HTMLDivElement | null>(null);
  const draftsRef = useRef<TicketAttachmentDraft[]>(drafts);
  draftsRef.current = drafts;

  const clearDrafts = useCallback(() => {
    setDrafts((prev) => {
      for (const item of prev) URL.revokeObjectURL(item.previewUrl);
      return [];
    });
  }, []);

  useEffect(() => {
    return () => {
      for (const item of draftsRef.current) {
        URL.revokeObjectURL(item.previewUrl);
      }
    };
  }, []);

  const syncStats = useCallback(
    (next: TicketStats) => {
      setStats(next);
      onTicketStatsChange?.(next);
    },
    [onTicketStatsChange],
  );

  const loadList = useCallback(
    async (silent = false) => {
      listAbortRef.current?.abort();
      const ctrl = new AbortController();
      listAbortRef.current = ctrl;
      if (!silent) setLoadingList(true);
      try {
        const res = await api.adminListTickets(
          {
            status: statusFilter !== "all" ? statusFilter : undefined,
            category: categoryFilter !== "all" ? categoryFilter : undefined,
            priority: priorityFilter !== "all" ? priorityFilter : undefined,
            unreadOnly,
            q: query || undefined,
            limit,
            offset,
          },
          ctrl.signal,
        );
        setTickets(res.tickets);
        setTotal(res.total);
        syncStats(res.stats);
        setListError(null);
        setSelectedId((prev) => {
          if (prev && res.tickets.some((item) => item.id === prev)) return prev;
          return res.tickets[0]?.id ?? null;
        });
      } catch (err) {
        if (!isAbortError(err)) {
          setListError(apiErrorMessage(err, tRef.current));
        }
      } finally {
        if (listAbortRef.current === ctrl) setLoadingList(false);
      }
    },
    [statusFilter, categoryFilter, priorityFilter, unreadOnly, query, limit, offset, syncStats],
  );

  const loadDetail = useCallback(
    async (id: string, opts?: { silent?: boolean; scrollToBottom?: boolean }) => {
      detailAbortRef.current?.abort();
      const ctrl = new AbortController();
      detailAbortRef.current = ctrl;
      if (!opts?.silent) setLoadingDetail(true);
      try {
        const res = await api.adminGetTicket(id, ctrl.signal);
        setDetail(res.ticket);
        if (res.ticket.adminUnread > 0) {
          try {
            const readRes = await api.adminMarkTicketRead(id);
            syncStats(readRes.stats);
            setDetail((prev) => (prev && prev.id === id ? { ...prev, adminUnread: 0 } : prev));
            setTickets((prev) => prev.map((item) => (item.id === id ? { ...item, adminUnread: 0 } : item)));
          } catch {
            // Non-fatal; next refresh will retry read status.
          }
        }
        if (opts?.scrollToBottom) {
          window.requestAnimationFrame(() => {
            timelineEndRef.current?.scrollIntoView({ behavior: "smooth" });
          });
        }
      } catch (err) {
        if (!isAbortError(err) && !opts?.silent) {
          toast(apiErrorMessage(err, tRef.current), "danger");
        }
      } finally {
        if (detailAbortRef.current === ctrl) setLoadingDetail(false);
      }
    },
    [syncStats, toast],
  );

  useEffect(() => {
    void loadList(false);
    return () => listAbortRef.current?.abort();
  }, [loadList]);

  useEffect(() => {
    if (!selectedId) {
      detailAbortRef.current?.abort();
      setDetail(null);
      return;
    }
    void loadDetail(selectedId, { silent: false, scrollToBottom: true });
    return () => detailAbortRef.current?.abort();
  }, [selectedId, loadDetail]);

  useEffect(() => {
    if (!autoRefresh) return;
    const id = window.setInterval(() => {
      if (document.visibilityState !== "visible") return;
      void loadList(true);
      if (selectedId) void loadDetail(selectedId, { silent: true });
    }, 15_000);
    return () => window.clearInterval(id);
  }, [autoRefresh, loadList, loadDetail, selectedId]);

  const handleAddFiles = async (files: FileList | File[]) => {
    const incoming = Array.from(files);
    const remaining = MAX_TICKET_ATTACHMENTS - draftsRef.current.length;
    if (remaining <= 0) {
      toast(t.errors.too_many_attachments, "danger");
      return;
    }
    const slice = incoming.slice(0, remaining);
    if (incoming.length > remaining) {
      toast(t.errors.too_many_attachments, "danger");
    }
    for (const file of slice) {
      try {
        const input = await prepareTicketImage(file);
        const previewUrl = `data:${input.mimeType || "image/webp"};base64,${input.dataBase64}`;
        const draft: TicketAttachmentDraft = {
          id: `${Date.now()}-${Math.random().toString(36).slice(2)}`,
          previewUrl,
          input,
        };
        setDrafts((prev) => (prev.length >= MAX_TICKET_ATTACHMENTS ? prev : [...prev, draft]));
      } catch (err) {
        toast(apiErrorMessage(err, t), "danger");
      }
    }
  };

  const handleRemoveDraft = (id: string) => {
    setDrafts((prev) => {
      const target = prev.find((item) => item.id === id);
      if (target) URL.revokeObjectURL(target.previewUrl);
      return prev.filter((item) => item.id !== id);
    });
  };

  const handleUpdateMeta = async (patch: {
    status?: TicketStatus;
    priority?: TicketPriority;
    category?: TicketCategory;
  }) => {
    if (!detail || busyMeta) return;
    setBusyMeta(true);
    try {
      const res = await api.adminUpdateTicket(detail.id, patch);
      setDetail((prev) => (prev && prev.id === res.ticket.id ? { ...prev, ...res.ticket } : prev));
      setTickets((prev) => prev.map((item) => (item.id === res.ticket.id ? res.ticket : item)));
      toast(t.tickets.updatedToast, "good");
      try {
        const nextStats = await api.adminTicketSummary();
        syncStats(nextStats);
      } catch {
        // Ignore transient summary poll failure.
      }
      if (patch.status && statusFilter !== "all" && patch.status !== statusFilter) {
        void loadList(true);
      }
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusyMeta(false);
    }
  };

  const handleSendReply = async () => {
    if (!detail || busyReply) return;
    const trimmed = replyBody.trim();
    if (!trimmed && drafts.length === 0) {
      toast(t.tickets.validationReplyEmpty, "danger");
      return;
    }
    setBusyReply(true);
    try {
      const res = await api.adminReplyTicket(detail.id, {
        body: trimmed,
        isInternal,
        status: !isInternal && postStatus ? postStatus : undefined,
        attachments: drafts.map((d) => d.input),
        lang,
      });
      setReplyBody("");
      clearDrafts();
      syncStats(res.stats);
      setDetail((prev) =>
        prev && prev.id === res.ticket.id
          ? {
              ...prev,
              ...res.ticket,
              messages: [...prev.messages, res.message],
            }
          : prev,
      );
      setTickets((prev) => {
        const others = prev.filter((item) => item.id !== res.ticket.id);
        return [res.ticket, ...others];
      });
      toast(isInternal ? t.tickets.internalSavedToast : t.tickets.repliedToast, "good");
      window.requestAnimationFrame(() => {
        timelineEndRef.current?.scrollIntoView({ behavior: "smooth" });
      });
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusyReply(false);
    }
  };

  const handleDeleteTicket = async () => {
    if (!detail || busyDelete) return;
    setBusyDelete(true);
    try {
      await api.adminDeleteTicket(detail.id);
      toast(t.tickets.deletedToast, "good");
      setDeleteConfirmOpen(false);
      setSelectedId(null);
      setDetail(null);
      clearDrafts();
      await loadList(false);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusyDelete(false);
    }
  };

  const handleTextareaPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const imgs = extractClipboardImages(e);
    if (imgs.length > 0) {
      e.preventDefault();
      void handleAddFiles(imgs);
    }
  };

  const handleTextareaKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
      e.preventDefault();
      void handleSendReply();
    }
  };

  const statPills: Array<{
    key: string;
    label: string;
    val: number;
    active: boolean;
    onClick: () => void;
  }> = [
    {
      key: "active",
      label: t.tickets.statActive,
      val: stats.active,
      active: statusFilter === "all" && !unreadOnly,
      onClick: () => {
        setStatusFilter("all");
        setUnreadOnly(false);
        setOffset(0);
      },
    },
    {
      key: "unread",
      label: t.tickets.statUnread,
      val: stats.unread,
      active: unreadOnly,
      onClick: () => {
        setStatusFilter("all");
        setUnreadOnly((v) => !v);
        setOffset(0);
      },
    },
    {
      key: "open",
      label: t.tickets.statOpen,
      val: stats.open,
      active: statusFilter === "open" && !unreadOnly,
      onClick: () => {
        setStatusFilter("open");
        setUnreadOnly(false);
        setOffset(0);
      },
    },
    {
      key: "in_progress",
      label: t.tickets.statInProgress,
      val: stats.inProgress,
      active: statusFilter === "in_progress" && !unreadOnly,
      onClick: () => {
        setStatusFilter("in_progress");
        setUnreadOnly(false);
        setOffset(0);
      },
    },
    {
      key: "waiting_user",
      label: t.tickets.statWaitingUser,
      val: stats.waitingUser,
      active: statusFilter === "waiting_user" && !unreadOnly,
      onClick: () => {
        setStatusFilter("waiting_user");
        setUnreadOnly(false);
        setOffset(0);
      },
    },
    {
      key: "resolved",
      label: t.tickets.statResolved,
      val: stats.resolved,
      active: statusFilter === "resolved" && !unreadOnly,
      onClick: () => {
        setStatusFilter("resolved");
        setUnreadOnly(false);
        setOffset(0);
      },
    },
    {
      key: "closed",
      label: t.tickets.statClosed,
      val: stats.closed,
      active: statusFilter === "closed" && !unreadOnly,
      onClick: () => {
        setStatusFilter("closed");
        setUnreadOnly(false);
        setOffset(0);
      },
    },
  ];

  const handleReset = () => {
    setStatusFilter("all");
    setCategoryFilter("all");
    setPriorityFilter("all");
    setUnreadOnly(false);
    setSearchInput("");
    setQuery("");
    setOffset(0);
  };

  return (
    <div>
      <PageHeader title={t.tickets.adminTitle} desc={t.tickets.adminDesc} style={{ marginBottom: "14px" }}>
        <SwitchRow checked={autoRefresh} onChange={setAutoRefresh} label={t.tickets.autoRefresh15s} muted />
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          onClick={() => {
            void loadList(false);
            if (selectedId) void loadDetail(selectedId, { silent: false });
          }}
        >
          <IconRefresh />
          <span>{t.common.refresh}</span>
        </button>
      </PageHeader>

      <div className="ticket-stats-bar">
        {statPills.map((p) => (
          <button
            key={p.key}
            type="button"
            className={`ticket-stat-pill${p.active ? " active" : ""}`}
            onClick={p.onClick}
          >
            <span>{p.label}</span>
            <strong>{p.val}</strong>
          </button>
        ))}
      </div>

      <div className="tabs" style={{ marginBottom: "12px" }}>
        <button
          type="button"
          className={`tab-btn${statusFilter === "all" ? " active" : ""}`}
          onClick={() => {
            setStatusFilter("all");
            setOffset(0);
          }}
        >
          {t.tickets.allStatuses}
        </button>
        {TICKET_STATUSES.map((st) => (
          <button
            key={st}
            type="button"
            className={`tab-btn${statusFilter === st ? " active" : ""}`}
            onClick={() => {
              setStatusFilter(st);
              setOffset(0);
            }}
          >
            {ticketStatusLabel(st, t)}
          </button>
        ))}
      </div>

      <FilterBar
        onSubmit={() => {
          setQuery(searchInput.trim());
          setOffset(0);
        }}
        onReset={handleReset}
      >
        <input
          type="text"
          className="input input-sm"
          style={{ minWidth: "240px", flex: "1 1 240px" }}
          placeholder={t.tickets.searchPlaceholder}
          value={searchInput}
          onChange={(e) => setSearchInput(e.target.value)}
        />
        <select
          className="select select-sm"
          value={categoryFilter}
          onChange={(e) => {
            setCategoryFilter(e.target.value);
            setOffset(0);
          }}
        >
          <option value="all">{t.tickets.allCategories}</option>
          {TICKET_CATEGORIES.map((c) => (
            <option key={c} value={c}>
              {ticketCategoryLabel(c, t)}
            </option>
          ))}
        </select>
        <select
          className="select select-sm"
          value={priorityFilter}
          onChange={(e) => {
            setPriorityFilter(e.target.value);
            setOffset(0);
          }}
        >
          <option value="all">{t.tickets.allPriorities}</option>
          {TICKET_PRIORITIES.map((p) => (
            <option key={p} value={p}>
              {ticketPriorityLabel(p, t)}
            </option>
          ))}
        </select>
        <label style={{ display: "inline-flex", alignItems: "center", gap: "6px", fontSize: "12.5px", cursor: "pointer" }}>
          <input
            type="checkbox"
            checked={unreadOnly}
            onChange={(e) => {
              setUnreadOnly(e.target.checked);
              setOffset(0);
            }}
          />
          <span>{t.tickets.unreadOnly}</span>
        </label>
      </FilterBar>

      {listError ? (
        <div className="alert alert-danger" style={{ marginTop: "12px" }}>
          {listError}
        </div>
      ) : null}

      <div className="ticket-workbench" style={{ marginTop: "14px" }}>
        <div className="ticket-list-pane">
          <div className="ticket-list-scroll">
            {loadingList && tickets.length === 0 ? (
              <div className="empty-state">{t.common.loading}</div>
            ) : tickets.length === 0 ? (
              <div className="empty-state">{t.tickets.emptyList}</div>
            ) : (
              tickets.map((tk) => {
                const isSelected = tk.id === selectedId;
                const isUnread = tk.adminUnread > 0;
                return (
                  <button
                    key={tk.id}
                    type="button"
                    className={`ticket-list-item${isSelected ? " active" : ""}${isUnread ? " unread" : ""}`}
                    onClick={() => setSelectedId(tk.id)}
                  >
                    <div className="ticket-list-item-top">
                      <span className="ticket-list-item-no mono">
                        #{tk.ticketNo} · {tk.displayName || tk.username}
                      </span>
                      <div style={{ display: "inline-flex", alignItems: "center", gap: "6px" }}>
                        {isUnread ? <span className="ticket-unread-dot num">{tk.adminUnread}</span> : null}
                        <span className={ticketStatusBadgeClass(tk.status)}>
                          {ticketStatusLabel(tk.status, t)}
                        </span>
                      </div>
                    </div>
                    <div className="ticket-list-item-title">{tk.subject}</div>
                    <div className="ticket-list-item-meta">
                      <span className="badge badge-neutral">{ticketCategoryLabel(tk.category, t)}</span>
                      {tk.priority === "high" || tk.priority === "urgent" ? (
                        <span className={ticketPriorityBadgeClass(tk.priority)}>
                          {ticketPriorityLabel(tk.priority, t)}
                        </span>
                      ) : null}
                      {tk.planBadge || tk.planName ? (
                        <span className="badge badge-neutral">{tk.planBadge || tk.planName}</span>
                      ) : null}
                    </div>
                    <div className="ticket-list-item-top">
                      <span className="ticket-list-item-preview">{tk.lastMessagePreview}</span>
                      <span className="ticket-list-item-no num">{formatTicketTime(tk.lastMessageAt, lang)}</span>
                    </div>
                  </button>
                );
              })
            )}
          </div>
          <div style={{ padding: "8px 12px", borderTop: "1px solid var(--border)" }}>
            <Pagination
              total={total}
              limit={limit}
              offset={offset}
              loading={loadingList}
              pageSizes={[20, 50]}
              onChange={(nextOffset, nextLimit) => {
                setOffset(nextOffset);
                setLimit(nextLimit);
              }}
            />
          </div>
        </div>

        <div className="ticket-detail-pane">
          {loadingDetail && !detail ? (
            <div className="empty-state">{t.common.loading}</div>
          ) : !detail ? (
            <div className="empty-state">
              <IconMessageSquare />
              <div style={{ marginTop: "8px" }}>{t.tickets.emptySelection}</div>
            </div>
          ) : (
            <>
              <div className="ticket-detail-head">
                <div className="ticket-detail-title-row">
                  <div style={{ minWidth: 0, flex: "1 1 auto" }}>
                    <h2 className="ticket-detail-subject">
                      <span className="mono muted" style={{ marginRight: "8px" }}>
                        #{detail.ticketNo}
                      </span>
                      {detail.subject}
                    </h2>
                    <div className="ticket-user-meta" style={{ marginTop: "4px" }}>
                      <strong>{detail.displayName || detail.username}</strong>
                      <span className="mono">@{detail.username}</span>
                      {detail.email ? <span>{detail.email}</span> : null}
                      <span className="badge badge-neutral">
                        {detail.planBadge || detail.planName || t.tickets.planFallback}
                      </span>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn btn-danger btn-sm"
                    disabled={busyDelete}
                    onClick={() => setDeleteConfirmOpen(true)}
                  >
                    <IconTrash />
                    <span>{t.tickets.deleteBtn}</span>
                  </button>
                </div>
              </div>

              <div className="ticket-meta-bar">
                <div className="ticket-meta-field">
                  <label htmlFor="admin-ticket-status">{t.tickets.fieldStatus}</label>
                  <select
                    id="admin-ticket-status"
                    className="select select-sm"
                    disabled={busyMeta}
                    value={detail.status}
                    onChange={(e) => void handleUpdateMeta({ status: e.target.value as TicketStatus })}
                  >
                    {TICKET_STATUSES.map((st) => (
                      <option key={st} value={st}>
                        {ticketStatusLabel(st, t)}
                      </option>
                    ))}
                  </select>
                </div>
                <div className="ticket-meta-field">
                  <label htmlFor="admin-ticket-priority">{t.tickets.fieldPriority}</label>
                  <select
                    id="admin-ticket-priority"
                    className="select select-sm"
                    disabled={busyMeta}
                    value={detail.priority}
                    onChange={(e) => void handleUpdateMeta({ priority: e.target.value as TicketPriority })}
                  >
                    {TICKET_PRIORITIES.map((pr) => (
                      <option key={pr} value={pr}>
                        {ticketPriorityLabel(pr, t)}
                      </option>
                    ))}
                  </select>
                </div>
                <div className="ticket-meta-field">
                  <label htmlFor="admin-ticket-category">{t.tickets.fieldCategory}</label>
                  <select
                    id="admin-ticket-category"
                    className="select select-sm"
                    disabled={busyMeta}
                    value={detail.category}
                    onChange={(e) => void handleUpdateMeta({ category: e.target.value as TicketCategory })}
                  >
                    {TICKET_CATEGORIES.map((cat) => (
                      <option key={cat} value={cat}>
                        {ticketCategoryLabel(cat, t)}
                      </option>
                    ))}
                  </select>
                </div>
              </div>

              <TicketDiagnosticsPanel
                clientPlatform={detail.clientPlatform}
                clientVersion={detail.clientVersion}
                clientOs={detail.clientOs}
                diagnosticsJson={detail.diagnosticsJson}
                diagnosticsLog={detail.diagnosticsLog}
              />

              <TicketMessageTimeline
                ticketId={detail.id}
                messages={detail.messages}
                viewerRole="admin"
                attachmentUrl={api.adminTicketAttachmentUrl}
                onPreviewImage={(src, alt) => setLightbox({ src, alt })}
                endRef={timelineEndRef}
              />

              <div className={`ticket-composer${isInternal ? " internal" : ""}`}>
                <div className="ticket-composer-toolbar">
                  <div className="tabs">
                    <button
                      type="button"
                      className={`tab-btn${!isInternal ? " active" : ""}`}
                      onClick={() => setIsInternal(false)}
                    >
                      {t.tickets.replyPublic}
                    </button>
                    <button
                      type="button"
                      className={`tab-btn${isInternal ? " active" : ""}`}
                      onClick={() => setIsInternal(true)}
                    >
                      {t.tickets.replyInternal}
                    </button>
                  </div>
                  {!isInternal ? (
                    <div className="ticket-meta-field">
                      <label htmlFor="admin-post-reply-status">{t.tickets.postReplyStatus}</label>
                      <select
                        id="admin-post-reply-status"
                        className="select select-sm"
                        value={postStatus}
                        disabled={busyReply}
                        onChange={(e) => setPostStatus(e.target.value as TicketStatus | "")}
                      >
                        <option value="">{t.tickets.postReplyKeep}</option>
                        <option value="waiting_user">{ticketStatusLabel("waiting_user", t)}</option>
                        <option value="in_progress">{ticketStatusLabel("in_progress", t)}</option>
                        <option value="resolved">{ticketStatusLabel("resolved", t)}</option>
                        <option value="closed">{ticketStatusLabel("closed", t)}</option>
                      </select>
                    </div>
                  ) : (
                    <span className="small muted">{t.tickets.internalHint}</span>
                  )}
                </div>

                <textarea
                  className="textarea"
                  rows={3}
                  maxLength={8000}
                  disabled={busyReply}
                  value={replyBody}
                  placeholder={isInternal ? t.tickets.internalPlaceholder : t.tickets.replyPlaceholder}
                  onChange={(e) => setReplyBody(e.target.value)}
                  onPaste={handleTextareaPaste}
                  onKeyDown={handleTextareaKeyDown}
                />

                <div className="ticket-composer-actions">
                  <TicketAttachmentPicker
                    drafts={drafts}
                    disabled={busyReply}
                    onAddFiles={(files) => void handleAddFiles(files)}
                    onRemove={handleRemoveDraft}
                  />
                  <div style={{ display: "inline-flex", alignItems: "center", gap: "10px", marginLeft: "auto" }}>
                    <span className="small muted">{t.tickets.shortcutHint}</span>
                    <button
                      type="button"
                      className="btn btn-primary btn-sm"
                      disabled={busyReply || (!replyBody.trim() && drafts.length === 0)}
                      onClick={() => void handleSendReply()}
                    >
                      <IconSend />
                      <span>
                        {busyReply
                          ? t.tickets.sending
                          : isInternal
                            ? t.tickets.saveInternalNote
                            : t.tickets.sendReply}
                      </span>
                    </button>
                  </div>
                </div>
              </div>
            </>
          )}
        </div>
      </div>

      <ConfirmModal
        open={deleteConfirmOpen && Boolean(detail)}
        title={detail ? t.tickets.deleteTitle.replace("{no}", String(detail.ticketNo)) : ""}
        body={
          detail
            ? t.tickets.deleteBody
                .replace("{no}", String(detail.ticketNo))
                .replace("{subject}", detail.subject)
            : ""
        }
        danger
        busy={busyDelete}
        onConfirm={handleDeleteTicket}
        onClose={() => setDeleteConfirmOpen(false)}
      />

      <TicketLightbox image={lightbox} onClose={() => setLightbox(null)} />
    </div>
  );
}
