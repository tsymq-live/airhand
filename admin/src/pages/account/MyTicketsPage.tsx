import { useCallback, useEffect, useRef, useState, type ClipboardEvent, type FormEvent, type KeyboardEvent } from "react";
import { FilterBar } from "../../components/FilterBar.tsx";
import { IconMessageSquare, IconPlus, IconRefresh, IconSend } from "../../components/Icons.tsx";
import { Pagination } from "../../components/Pagination.tsx";
import {
  detectWebClientOs,
  extractClipboardImages,
  formatTicketTime,
  MAX_TICKET_ATTACHMENTS,
  prepareTicketImage,
  TICKET_CATEGORIES,
  TICKET_STATUSES,
  TicketAttachmentPicker,
  type TicketAttachmentDraft,
  ticketCategoryLabel,
  TicketDiagnosticsPanel,
  TicketLightbox,
  TicketMessageTimeline,
  ticketStatusBadgeClass,
  ticketStatusLabel,
} from "../../components/TicketShared.tsx";
import { useToast } from "../../components/Toast.tsx";
import { PageHeader } from "../../components/Ui.tsx";
import { api, isAbortError } from "../../lib/api.ts";
import { apiErrorMessage, useI18n } from "../../lib/i18n.ts";
import type { TicketCategory, TicketDetail, TicketSummary } from "../../lib/types.ts";

interface MyTicketsPageProps {
  onUnreadChange?: (unreadCount: number) => void;
}

export function MyTicketsPage({ onUnreadChange }: MyTicketsPageProps) {
  const { lang, t } = useI18n();
  const tRef = useRef(t);
  tRef.current = t;
  const { toast } = useToast();

  const [tickets, setTickets] = useState<TicketSummary[]>([]);
  const [total, setTotal] = useState(0);
  const [statusFilter, setStatusFilter] = useState<string>("all");
  const [searchInput, setSearchInput] = useState("");
  const [query, setQuery] = useState("");
  const [limit, setLimit] = useState(20);
  const [offset, setOffset] = useState(0);

  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<TicketDetail | null>(null);
  const [creating, setCreating] = useState(false);

  const [loadingList, setLoadingList] = useState(true);
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [listError, setListError] = useState<string | null>(null);

  const [newCategory, setNewCategory] = useState<TicketCategory>("connection");
  const [newSubject, setNewSubject] = useState("");
  const [newBody, setNewBody] = useState("");
  const [createDrafts, setCreateDrafts] = useState<TicketAttachmentDraft[]>([]);
  const [busyCreate, setBusyCreate] = useState(false);

  const [replyBody, setReplyBody] = useState("");
  const [replyDrafts, setReplyDrafts] = useState<TicketAttachmentDraft[]>([]);
  const [busyReply, setBusyReply] = useState(false);
  const [busyStatus, setBusyStatus] = useState(false);

  const [lightbox, setLightbox] = useState<{ src: string; alt: string } | null>(null);

  const listAbortRef = useRef<AbortController | null>(null);
  const detailAbortRef = useRef<AbortController | null>(null);
  const timelineEndRef = useRef<HTMLDivElement | null>(null);
  const createDraftsRef = useRef(createDrafts);
  createDraftsRef.current = createDrafts;
  const replyDraftsRef = useRef(replyDrafts);
  replyDraftsRef.current = replyDrafts;

  const clearDraftList = useCallback((which: "create" | "reply") => {
    const setter = which === "create" ? setCreateDrafts : setReplyDrafts;
    setter((prev) => {
      for (const item of prev) URL.revokeObjectURL(item.previewUrl);
      return [];
    });
  }, []);

  useEffect(() => {
    return () => {
      for (const item of createDraftsRef.current) URL.revokeObjectURL(item.previewUrl);
      for (const item of replyDraftsRef.current) URL.revokeObjectURL(item.previewUrl);
    };
  }, []);

  const loadList = useCallback(
    async (silent = false) => {
      listAbortRef.current?.abort();
      const ctrl = new AbortController();
      listAbortRef.current = ctrl;
      if (!silent) setLoadingList(true);
      try {
        const res = await api.listMyTickets(
          {
            status: statusFilter !== "all" ? statusFilter : undefined,
            q: query || undefined,
            limit,
            offset,
          },
          ctrl.signal,
        );
        setTickets(res.tickets);
        setTotal(res.total);
        onUnreadChange?.(res.unreadCount);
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
    [statusFilter, query, limit, offset, onUnreadChange],
  );

  const loadDetail = useCallback(
    async (id: string, opts?: { silent?: boolean; scrollToBottom?: boolean }) => {
      detailAbortRef.current?.abort();
      const ctrl = new AbortController();
      detailAbortRef.current = ctrl;
      if (!opts?.silent) setLoadingDetail(true);
      try {
        const res = await api.getMyTicket(id, ctrl.signal);
        setDetail(res.ticket);
        if (res.ticket.userUnread > 0) {
          try {
            const readRes = await api.markMyTicketRead(id);
            onUnreadChange?.(readRes.unreadCount);
            setDetail((prev) => (prev && prev.id === id ? { ...prev, userUnread: 0 } : prev));
            setTickets((prev) => prev.map((item) => (item.id === id ? { ...item, userUnread: 0 } : item)));
          } catch {
            // Non-fatal; retried on next view.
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
    [onUnreadChange, toast],
  );

  useEffect(() => {
    void loadList(false);
    return () => listAbortRef.current?.abort();
  }, [loadList]);

  useEffect(() => {
    if (creating || !selectedId) {
      detailAbortRef.current?.abort();
      if (!selectedId) setDetail(null);
      return;
    }
    void loadDetail(selectedId, { silent: false, scrollToBottom: true });
    return () => detailAbortRef.current?.abort();
  }, [creating, selectedId, loadDetail]);

  useEffect(() => {
    const id = window.setInterval(() => {
      if (document.visibilityState !== "visible") return;
      void loadList(true);
      if (!creating && selectedId) void loadDetail(selectedId, { silent: true });
    }, 20_000);
    return () => window.clearInterval(id);
  }, [creating, selectedId, loadList, loadDetail]);

  const addFilesFor = async (which: "create" | "reply", files: FileList | File[]) => {
    const current = which === "create" ? createDraftsRef.current : replyDraftsRef.current;
    const setter = which === "create" ? setCreateDrafts : setReplyDrafts;
    const incoming = Array.from(files);
    const remaining = MAX_TICKET_ATTACHMENTS - current.length;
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
        setter((prev) => (prev.length >= MAX_TICKET_ATTACHMENTS ? prev : [...prev, draft]));
      } catch (err) {
        toast(apiErrorMessage(err, t), "danger");
      }
    }
  };

  const removeDraftFor = (which: "create" | "reply", id: string) => {
    const setter = which === "create" ? setCreateDrafts : setReplyDrafts;
    setter((prev) => {
      const target = prev.find((item) => item.id === id);
      if (target) URL.revokeObjectURL(target.previewUrl);
      return prev.filter((item) => item.id !== id);
    });
  };

  const handleCreateSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (busyCreate) return;
    const subject = newSubject.trim();
    const body = newBody.trim();
    if (subject.length < 2 || subject.length > 120) {
      toast(t.tickets.validationSubject, "danger");
      return;
    }
    if (!body) {
      toast(t.tickets.validationBody, "danger");
      return;
    }
    setBusyCreate(true);
    try {
      const res = await api.createMyTicket({
        category: newCategory,
        subject,
        body,
        clientPlatform: "web_portal",
        clientOs: detectWebClientOs(),
        attachments: createDrafts.map((d) => d.input),
        lang,
      });
      setNewSubject("");
      setNewBody("");
      clearDraftList("create");
      setCreating(false);
      setDetail(res.ticket);
      setSelectedId(res.ticket.id);
      toast(t.tickets.createdToast, "good");
      void loadList(true);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusyCreate(false);
    }
  };

  const handleSendReply = async () => {
    if (!detail || busyReply) return;
    const trimmed = replyBody.trim();
    if (!trimmed && replyDrafts.length === 0) {
      toast(t.tickets.validationReplyEmpty, "danger");
      return;
    }
    setBusyReply(true);
    try {
      const res = await api.replyMyTicket(detail.id, {
        body: trimmed,
        attachments: replyDrafts.map((d) => d.input),
        lang,
      });
      setReplyBody("");
      clearDraftList("reply");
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
      toast(t.tickets.repliedToast, "good");
      window.requestAnimationFrame(() => {
        timelineEndRef.current?.scrollIntoView({ behavior: "smooth" });
      });
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusyReply(false);
    }
  };

  const handleToggleResolve = async (nextStatus: "resolved" | "open") => {
    if (!detail || busyStatus) return;
    setBusyStatus(true);
    try {
      const res = await api.updateMyTicketStatus(detail.id, nextStatus);
      setDetail((prev) => (prev && prev.id === res.ticket.id ? { ...prev, ...res.ticket } : prev));
      setTickets((prev) => prev.map((item) => (item.id === res.ticket.id ? res.ticket : item)));
      toast(nextStatus === "resolved" ? t.tickets.resolvedToast : t.tickets.reopenedToast, "good");
      void loadDetail(detail.id, { silent: true });
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusyStatus(false);
    }
  };

  const handlePasteFor = (which: "create" | "reply") => (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const imgs = extractClipboardImages(e);
    if (imgs.length > 0) {
      e.preventDefault();
      void addFilesFor(which, imgs);
    }
  };

  const handleReplyKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
      e.preventDefault();
      void handleSendReply();
    }
  };

  return (
    <div>
      <PageHeader title={t.tickets.portalTitle} desc={t.tickets.portalDesc} style={{ marginBottom: "14px" }}>
        <button
          type="button"
          className="btn btn-primary btn-sm"
          onClick={() => setCreating(true)}
        >
          <IconPlus />
          <span>{t.tickets.newBtn}</span>
        </button>
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          onClick={() => {
            void loadList(false);
            if (!creating && selectedId) void loadDetail(selectedId, { silent: false });
          }}
        >
          <IconRefresh />
          <span>{t.common.refresh}</span>
        </button>
      </PageHeader>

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
        onReset={() => {
          setStatusFilter("all");
          setSearchInput("");
          setQuery("");
          setOffset(0);
        }}
      >
        <input
          type="text"
          className="input input-sm"
          style={{ minWidth: "240px", flex: "1 1 240px" }}
          placeholder={t.tickets.searchPlaceholder}
          value={searchInput}
          onChange={(e) => setSearchInput(e.target.value)}
        />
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
              <div className="empty-state">{t.tickets.emptyPortalHint}</div>
            ) : (
              tickets.map((tk) => {
                const isSelected = !creating && tk.id === selectedId;
                const isUnread = tk.userUnread > 0;
                return (
                  <button
                    key={tk.id}
                    type="button"
                    className={`ticket-list-item${isSelected ? " active" : ""}${isUnread ? " unread" : ""}`}
                    onClick={() => {
                      setCreating(false);
                      setSelectedId(tk.id);
                    }}
                  >
                    <div className="ticket-list-item-top">
                      <span className="ticket-list-item-no mono">#{tk.ticketNo}</span>
                      <div style={{ display: "inline-flex", alignItems: "center", gap: "6px" }}>
                        {isUnread ? <span className="ticket-unread-dot num">{tk.userUnread}</span> : null}
                        <span className={ticketStatusBadgeClass(tk.status)}>
                          {ticketStatusLabel(tk.status, t)}
                        </span>
                      </div>
                    </div>
                    <div className="ticket-list-item-title">{tk.subject}</div>
                    <div className="ticket-list-item-meta">
                      <span className="badge badge-neutral">{ticketCategoryLabel(tk.category, t)}</span>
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
          {creating ? (
            <form
              className="form-stack"
              style={{ padding: "18px", overflowY: "auto", flex: "1 1 auto" }}
              onSubmit={(e) => void handleCreateSubmit(e)}
            >
              <div className="ticket-detail-title-row">
                <h2 className="ticket-detail-subject">{t.tickets.newTitle}</h2>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  disabled={busyCreate}
                  onClick={() => setCreating(false)}
                >
                  {t.tickets.cancelCreate}
                </button>
              </div>

              <div className="field">
                <label className="label" htmlFor="portal-ticket-category">
                  {t.tickets.fieldCategory}
                </label>
                <select
                  id="portal-ticket-category"
                  className="select"
                  disabled={busyCreate}
                  value={newCategory}
                  onChange={(e) => setNewCategory(e.target.value as TicketCategory)}
                >
                  {TICKET_CATEGORIES.map((cat) => (
                    <option key={cat} value={cat}>
                      {ticketCategoryLabel(cat, t)}
                    </option>
                  ))}
                </select>
              </div>

              <div className="field">
                <label className="label" htmlFor="portal-ticket-subject">
                  {t.tickets.fieldSubject}
                </label>
                <input
                  id="portal-ticket-subject"
                  type="text"
                  className="input"
                  maxLength={120}
                  disabled={busyCreate}
                  placeholder={t.tickets.subjectPlaceholder}
                  value={newSubject}
                  onChange={(e) => setNewSubject(e.target.value)}
                />
              </div>

              <div className="field">
                <label className="label" htmlFor="portal-ticket-body">
                  {t.tickets.fieldBody}
                </label>
                <textarea
                  id="portal-ticket-body"
                  className="textarea"
                  rows={7}
                  maxLength={8000}
                  disabled={busyCreate}
                  placeholder={t.tickets.bodyPlaceholder}
                  value={newBody}
                  onChange={(e) => setNewBody(e.target.value)}
                  onPaste={handlePasteFor("create")}
                />
              </div>

              <TicketAttachmentPicker
                drafts={createDrafts}
                disabled={busyCreate}
                onAddFiles={(files) => void addFilesFor("create", files)}
                onRemove={(id) => removeDraftFor("create", id)}
              />

              <div style={{ display: "flex", justifyContent: "flex-end", gap: "10px", marginTop: "6px" }}>
                <button
                  type="button"
                  className="btn btn-secondary"
                  disabled={busyCreate}
                  onClick={() => setCreating(false)}
                >
                  {t.tickets.cancelCreate}
                </button>
                <button type="submit" className="btn btn-primary" disabled={busyCreate}>
                  <IconSend />
                  <span>{busyCreate ? t.tickets.submitting : t.tickets.submitBtn}</span>
                </button>
              </div>
            </form>
          ) : loadingDetail && !detail ? (
            <div className="empty-state">{t.common.loading}</div>
          ) : !detail ? (
            <div className="empty-state">
              <IconMessageSquare />
              <div style={{ marginTop: "8px" }}>{t.tickets.emptyPortalHint}</div>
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
                    <div className="ticket-user-meta" style={{ marginTop: "6px" }}>
                      <span className={ticketStatusBadgeClass(detail.status)}>
                        {ticketStatusLabel(detail.status, t)}
                      </span>
                      <span className="badge badge-neutral">{ticketCategoryLabel(detail.category, t)}</span>
                      <span className="num">{formatTicketTime(detail.createdAt, lang)}</span>
                    </div>
                  </div>
                  {detail.status === "resolved" ? (
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      disabled={busyStatus}
                      onClick={() => void handleToggleResolve("open")}
                    >
                      {t.tickets.reopenTicket}
                    </button>
                  ) : detail.status !== "closed" ? (
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      disabled={busyStatus}
                      onClick={() => void handleToggleResolve("resolved")}
                    >
                      {t.tickets.markResolved}
                    </button>
                  ) : null}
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
                viewerRole="user"
                attachmentUrl={api.userTicketAttachmentUrl}
                onPreviewImage={(src, alt) => setLightbox({ src, alt })}
                endRef={timelineEndRef}
              />

              {detail.status === "closed" ? (
                <div className="ticket-composer">
                  <div className="small muted">{t.tickets.closedNotice}</div>
                </div>
              ) : (
                <div className="ticket-composer">
                  <textarea
                    className="textarea"
                    rows={3}
                    maxLength={8000}
                    disabled={busyReply}
                    value={replyBody}
                    placeholder={t.tickets.replyPlaceholder}
                    onChange={(e) => setReplyBody(e.target.value)}
                    onPaste={handlePasteFor("reply")}
                    onKeyDown={handleReplyKeyDown}
                  />
                  <div className="ticket-composer-actions">
                    <TicketAttachmentPicker
                      drafts={replyDrafts}
                      disabled={busyReply}
                      onAddFiles={(files) => void addFilesFor("reply", files)}
                      onRemove={(id) => removeDraftFor("reply", id)}
                    />
                    <div style={{ display: "inline-flex", alignItems: "center", gap: "10px", marginLeft: "auto" }}>
                      <span className="small muted">{t.tickets.shortcutHint}</span>
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        disabled={busyReply || (!replyBody.trim() && replyDrafts.length === 0)}
                        onClick={() => void handleSendReply()}
                      >
                        <IconSend />
                        <span>{busyReply ? t.tickets.sending : t.tickets.sendReply}</span>
                      </button>
                    </div>
                  </div>
                </div>
              )}
            </>
          )}
        </div>
      </div>

      <TicketLightbox image={lightbox} onClose={() => setLightbox(null)} />
    </div>
  );
}
