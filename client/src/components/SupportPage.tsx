import { useCallback, useEffect, useMemo, useRef, useState, type ClipboardEvent, type KeyboardEvent } from "react";
import {
  createTicket,
  getTicket,
  getTicketAttachment,
  listTickets,
  markTicketRead,
  replyTicket,
  updateTicketStatus,
} from "../lib/actions";
import {
  api,
  type TicketAttachmentInput,
  type TicketAttachmentView,
  type TicketCategory,
  type TicketDetail,
  type TicketSummary,
} from "../lib/api";
import { getLang, useT, type MsgKey } from "../lib/i18n";
import { accountErrorText } from "../lib/messages";
import { APP_VERSION } from "../lib/platform";
import { store, useStore } from "../lib/store";
import { collectClientDiagnostics, prepareTicketImage } from "../lib/ticket-images";
import {
  IconCheck,
  IconArrowLeft,
  IconChevron,
  IconClose,
  IconCopy,
  IconImage,
  IconPlus,
  IconRefresh,
  IconSearch,
  IconSend,
  IconSupport,
  IconWarn,
} from "./Icons";

const CATEGORIES: readonly TicketCategory[] = ["connection", "display_input", "account_billing", "feature", "other"];
const MAX_ATTACHMENTS = 3;
type FilterTab = "all" | "active" | "resolved_or_closed";

function categoryLabelKey(cat: string): MsgKey {
  switch (cat) {
    case "connection":
      return "support.category.connection";
    case "display_input":
      return "support.category.display_input";
    case "account_billing":
      return "support.category.account_billing";
    case "feature":
      return "support.category.feature";
    default:
      return "support.category.other";
  }
}

function statusLabelKey(st: string): MsgKey {
  switch (st) {
    case "open":
      return "support.status.open";
    case "in_progress":
      return "support.status.in_progress";
    case "waiting_user":
      return "support.status.waiting_user";
    case "resolved":
      return "support.status.resolved";
    case "closed":
      return "support.status.closed";
    default:
      return "support.status.open";
  }
}

function formatRelTime(unixSecs: number, t: ReturnType<typeof useT>): string {
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - unixSecs);
  if (diff < 60) return t("support.justNow");
  if (diff < 3600) return t("support.minsAgo", { n: Math.floor(diff / 60) });
  if (diff < 86400) return t("support.hoursAgo", { n: Math.floor(diff / 3600) });
  if (diff < 7 * 86400) return t("support.daysAgo", { n: Math.floor(diff / 86400) });
  return new Date(unixSecs * 1000).toLocaleDateString(getLang() === "zh" ? "zh-CN" : "en-US");
}

function formatFullTime(unixSecs: number): string {
  return new Date(unixSecs * 1000).toLocaleString(getLang() === "zh" ? "zh-CN" : "en-US", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function parseDiagEntries(rawJson: string): [string, string][] {
  if (!rawJson.trim()) return [];
  try {
    const obj = JSON.parse(rawJson);
    if (!obj || typeof obj !== "object" || Array.isArray(obj)) return [];
    return Object.entries(obj).map(([k, v]) => [k, Array.isArray(v) ? v.join(", ") : String(v ?? "—")]);
  } catch {
    return [];
  }
}

function attachmentErrorText(err: unknown): string {
  if (err instanceof Error) {
    const mapped = accountErrorText({ code: err.message, message: err.message });
    return mapped;
  }
  return accountErrorText(err);
}

function TicketAttachmentThumb({
  ticketId,
  att,
  cache,
  onLoaded,
  onZoom,
}: {
  ticketId: string;
  att: TicketAttachmentView;
  cache: Record<string, string>;
  onLoaded: (key: string, url: string) => void;
  onZoom: (url: string, alt: string) => void;
}) {
  const t = useT();
  const key = `${ticketId}:${att.id}`;
  const cached = cache[key];
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (cached) return;
    let cancelled = false;
    setFailed(false);
    void getTicketAttachment(ticketId, att.id)
      .then((res) => {
        if (!cancelled && res.dataUrl) onLoaded(key, res.dataUrl);
      })
      .catch(() => {
        if (!cancelled) setFailed(true);
      });
    return () => {
      cancelled = true;
    };
  }, [ticketId, att.id, key, cached, onLoaded]);

  if (failed) {
    return <span className="support-att-fallback">{att.filename || t("support.imageFailed")}</span>;
  }
  if (!cached) {
    return <span className="support-att-fallback">{t("support.loadingImage")}</span>;
  }
  return (
    <button
      type="button"
      className="support-att-thumb"
      title={att.filename}
      onClick={() => onZoom(cached, att.filename)}
    >
      <img src={cached} alt={att.filename} />
    </button>
  );
}

export function SupportPage() {
  const t = useT();
  const signedIn = useStore((s) => Boolean(s.account?.signedIn));
  const accountUser = useStore((s) => s.account?.user ?? null);
  const appInfo = useStore((s) => s.app);
  const server = useStore((s) => s.server);
  const decoders = useStore((s) => s.decoders);

  const [tickets, setTickets] = useState<TicketSummary[]>([]);
  const [listLoading, setListLoading] = useState(false);
  const [filter, setFilter] = useState<FilterTab>("all");
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [composing, setComposing] = useState(false);

  const [detail, setDetail] = useState<TicketDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [diagOpen, setDiagOpen] = useState(false);
  const [copiedLog, setCopiedLog] = useState(false);

  // Compose state
  const [category, setCategory] = useState<TicketCategory>("connection");
  const [subject, setSubject] = useState("");
  const [body, setBody] = useState("");
  const [includeDiag, setIncludeDiag] = useState(true);
  const [draftImages, setDraftImages] = useState<TicketAttachmentInput[]>([]);
  const [submitting, setSubmitting] = useState(false);

  // Reply state
  const [replyBody, setReplyBody] = useState("");
  const [replyImages, setReplyImages] = useState<TicketAttachmentInput[]>([]);
  const [sendingReply, setSendingReply] = useState(false);
  const [statusBusy, setStatusBusy] = useState(false);

  const [error, setError] = useState<string | null>(null);
  const [attCache, setAttCache] = useState<Record<string, string>>({});
  const [zoomImg, setZoomImg] = useState<{ url: string; alt: string } | null>(null);

  const composeFileRef = useRef<HTMLInputElement>(null);
  const replyFileRef = useRef<HTMLInputElement>(null);
  const threadEndRef = useRef<HTMLDivElement>(null);
  const selectedIdRef = useRef<string | null>(selectedId);
  selectedIdRef.current = selectedId;

  const onAttLoaded = useCallback((key: string, url: string) => {
    setAttCache((prev) => (prev[key] ? prev : { ...prev, [key]: url }));
  }, []);

  const loadList = useCallback(async (opts?: { silent?: boolean; autoSelect?: boolean }) => {
    if (!store.get().account?.signedIn) return;
    if (!opts?.silent) setListLoading(true);
    try {
      const res = await listTickets({
        status: filter,
        q: query.trim() || undefined,
        limit: 100,
      });
      setTickets(res.tickets);
      if (opts?.autoSelect && !selectedIdRef.current && res.tickets.length > 0) {
        setSelectedId(res.tickets[0].id);
      }
      setError(null);
    } catch (err) {
      if (!opts?.silent) setError(accountErrorText(err));
    } finally {
      if (!opts?.silent) setListLoading(false);
    }
  }, [filter, query]);

  const loadDetail = useCallback(async (id: string, opts?: { silent?: boolean }) => {
    if (!store.get().account?.signedIn) return;
    if (!opts?.silent) setDetailLoading(true);
    try {
      const next = await getTicket(id);
      if (selectedIdRef.current !== id) return;
      setDetail(next);
      setError(null);
      if (next.userUnread > 0) {
        void markTicketRead(id).then(() => {
          setTickets((prev) => prev.map((tk) => (tk.id === id ? { ...tk, userUnread: 0 } : tk)));
          setDetail((prev) => (prev && prev.id === id ? { ...prev, userUnread: 0 } : prev));
        }).catch(() => {});
      }
    } catch (err) {
      if (!opts?.silent) setError(accountErrorText(err));
    } finally {
      if (!opts?.silent) setDetailLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!signedIn) {
      setTickets([]);
      setDetail(null);
      setSelectedId(null);
      setComposing(false);
      return;
    }
    void loadList({ autoSelect: !composing });
  }, [signedIn, loadList]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!signedIn || !selectedId || composing) {
      if (!selectedId) setDetail(null);
      return;
    }
    setDiagOpen(false);
    void loadDetail(selectedId);
  }, [signedIn, selectedId, composing, loadDetail]);

  // Auto-poll every 15s while mounted and visible
  useEffect(() => {
    if (!signedIn) return;
    const id = window.setInterval(() => {
      if (document.visibilityState !== "visible") return;
      void loadList({ silent: true });
      if (selectedIdRef.current && !composing) {
        void loadDetail(selectedIdRef.current, { silent: true });
      }
    }, 15_000);
    return () => window.clearInterval(id);
  }, [signedIn, composing, loadList, loadDetail]);

  useEffect(() => {
    if (!composing && detail?.messages.length) {
      threadEndRef.current?.scrollIntoView({ block: "end" });
    }
  }, [detail?.id, detail?.messages.length, composing]);

  useEffect(() => {
    if (!zoomImg) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") setZoomImg(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [zoomImg]);

  const addImages = async (
    files: File[],
    cur: TicketAttachmentInput[],
    setter: (next: TicketAttachmentInput[]) => void,
  ) => {
    const imgs = files.filter((f) => f.type.startsWith("image/"));
    if (imgs.length === 0) return;
    if (cur.length + imgs.length > MAX_ATTACHMENTS) {
      setError(t("account.errAttachmentTooMany"));
      return;
    }
    setError(null);
    const prepared: TicketAttachmentInput[] = [];
    for (const f of imgs) {
      try {
        prepared.push(await prepareTicketImage(f));
      } catch (err) {
        setError(attachmentErrorText(err));
        return;
      }
    }
    setter([...cur, ...prepared]);
  };

  const handlePaste = (
    e: ClipboardEvent<HTMLTextAreaElement>,
    cur: TicketAttachmentInput[],
    setter: (next: TicketAttachmentInput[]) => void,
  ) => {
    const items = [...(e.clipboardData?.items ?? [])];
    const files: File[] = [];
    for (const item of items) {
      if (item.kind === "file" && item.type.startsWith("image/")) {
        const f = item.getAsFile();
        if (f) files.push(f);
      }
    }
    if (files.length > 0) {
      e.preventDefault();
      void addImages(files, cur, setter);
    }
  };

  const handleCreateSubmit = async () => {
    if (submitting) return;
    const cleanSubj = subject.trim();
    const cleanBody = body.trim();
    if (cleanSubj.length < 2) {
      setError(t("account.errTicketSubject"));
      return;
    }
    if (!cleanBody) {
      setError(t("account.errTicketBody"));
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      const diag = await collectClientDiagnostics({
        includeLogs: includeDiag,
        platform: api.kind,
        appVersion: appInfo?.version || APP_VERSION,
        hostname: appInfo?.hostname,
        lang: getLang(),
        serverState: server,
        decoders,
        readLogs: api.logs ? () => api.logs!.read("all", 32768) : undefined,
      });
      const created = await createTicket({
        category,
        subject: cleanSubj,
        body: cleanBody,
        clientPlatform: diag.clientPlatform,
        clientVersion: diag.clientVersion,
        clientOs: diag.clientOs,
        diagnosticsJson: includeDiag ? diag.diagnosticsJson : "",
        diagnosticsLog: includeDiag ? diag.diagnosticsLog : "",
        attachments: draftImages,
        lang: getLang(),
      });
      setSubject("");
      setBody("");
      setDraftImages([]);
      setComposing(false);
      setSelectedId(created.id);
      setDetail(created);
      await loadList({ silent: true });
    } catch (err) {
      setError(accountErrorText(err));
    } finally {
      setSubmitting(false);
    }
  };

  const handleSendReply = async () => {
    if (sendingReply || !detail) return;
    const clean = replyBody.trim();
    if (!clean && replyImages.length === 0) {
      setError(t("account.errTicketBody"));
      return;
    }
    setSendingReply(true);
    setError(null);
    try {
      const res = await replyTicket(detail.id, {
        body: clean,
        attachments: replyImages,
        lang: getLang(),
      });
      setReplyBody("");
      setReplyImages([]);
      setDetail((prev) =>
        prev && prev.id === detail.id
          ? { ...prev, ...res.ticket, messages: [...prev.messages, res.message] }
          : prev,
      );
      setTickets((prev) => {
        const rest = prev.filter((tk) => tk.id !== detail.id);
        return [res.ticket, ...rest];
      });
    } catch (err) {
      setError(accountErrorText(err));
    } finally {
      setSendingReply(false);
    }
  };

  const handleStatusToggle = async (target: "resolved" | "open") => {
    if (statusBusy || !detail) return;
    setStatusBusy(true);
    setError(null);
    try {
      const updated = await updateTicketStatus(detail.id, target);
      setDetail((prev) => (prev && prev.id === detail.id ? { ...prev, ...updated } : prev));
      setTickets((prev) => prev.map((tk) => (tk.id === detail.id ? updated : tk)));
    } catch (err) {
      setError(accountErrorText(err));
    } finally {
      setStatusBusy(false);
    }
  };

  const handleCopyDiagLog = () => {
    if (!detail?.diagnosticsLog) return;
    void navigator.clipboard?.writeText(detail.diagnosticsLog).then(() => {
      setCopiedLog(true);
      window.setTimeout(() => setCopiedLog(false), 1800);
    }).catch(() => {});
  };

  const diagEntries = useMemo(
    () => (detail ? parseDiagEntries(detail.diagnosticsJson) : []),
    [detail],
  );

  if (!signedIn) {
    return (
      <div className="support-page">
        <div className="dl-header">
          <span className="dl-header-icon"><IconSupport size={24} /></span>
          <h1>{t("home.nav.support")}</h1>
        </div>
        <div className="nt-card support-signin-card">
          <div className="support-signin-icon"><IconSupport size={30} /></div>
          <h2>{t("support.signInTitle")}</h2>
          <p className="muted">{t("support.signInHint")}</p>
          <button type="button" className="primary-btn" onClick={() => store.openAuth("login")}>
            {t("account.signInNow")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="support-page">
      <div className="support-header">
        <div className="dl-header">
          <span className="dl-header-icon"><IconSupport size={24} /></span>
          <div>
            <h1>{t("home.nav.support")}</h1>
            <div className="muted small">{t("support.subtitle")}</div>
          </div>
        </div>
        <div className="support-header-actions">
          <button
            type="button"
            className="dl-refresh-btn"
            title={t("support.refresh")}
            aria-label={t("support.refresh")}
            onClick={() => {
              void loadList();
              if (selectedId && !composing) void loadDetail(selectedId);
            }}
          >
            <IconRefresh size={18} className={listLoading ? "spin" : undefined} />
          </button>
          <button
            type="button"
            className="primary-btn support-new-btn"
            onClick={() => {
              setError(null);
              setComposing(true);
            }}
          >
            <IconPlus size={16} />
            <span>{t("support.newTicket")}</span>
          </button>
        </div>
      </div>

      {error && (
        <div className="error-box" role="alert">
          <IconWarn size={15} />
          <span>{error}</span>
          <button type="button" className="support-err-close" onClick={() => setError(null)} aria-label={t("logs.close")}>
            <IconClose size={13} />
          </button>
        </div>
      )}

      <div className="support-layout">
        {(!selectedId || composing) && <aside className="support-sidebar">
          <label className="dl-search-pill support-search">
            <IconSearch size={16} />
            <input
              value={query}
              placeholder={t("support.searchPlaceholder")}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === "Escape" && setQuery("")}
            />
            {query && (
              <button type="button" className="dl-search-clear" onClick={() => setQuery("")} aria-label={t("connect.clear")}>
                <IconClose size={13} />
              </button>
            )}
          </label>

          <div className="support-filter-row" role="tablist">
            {(
              [
                ["all", "support.filter.all"],
                ["active", "support.filter.active"],
                ["resolved_or_closed", "support.filter.resolved"],
              ] as const
            ).map(([id, key]) => (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={filter === id}
                className={`dl-chip ${filter === id ? "active" : ""}`}
                onClick={() => setFilter(id)}
              >
                {t(key)}
              </button>
            ))}
          </div>

          <div className="support-list">
            {tickets.length === 0 ? (
              <div className="support-empty-list">
                <div className="support-empty-title">{listLoading ? t("logs.loading") : t("support.emptyList")}</div>
                {!listLoading && <div className="muted small">{t("support.emptyListHint")}</div>}
              </div>
            ) : (
              tickets.map((tk) => {
                const active = !composing && selectedId === tk.id;
                return (
                  <button
                    key={tk.id}
                    type="button"
                    className={`support-item ${active ? "active" : ""}`}
                    onClick={() => {
                      setComposing(false);
                      setSelectedId(tk.id);
                      setError(null);
                    }}
                  >
                    <div className="support-item-top">
                      <span className="mono muted">#{tk.ticketNo}</span>
                      <span className={`support-status-badge st-${tk.status}`}>{t(statusLabelKey(tk.status))}</span>
                      {tk.userUnread > 0 && <span className="support-unread-pill">{tk.userUnread}</span>}
                    </div>
                    <div className="support-item-subject ellipsis">{tk.subject}</div>
                    <div className="support-item-preview ellipsis">
                      {tk.lastMessagePreview || t("support.imagePlaceholder")}
                    </div>
                    <div className="support-item-foot">
                      <span className="support-cat-tag">{t(categoryLabelKey(tk.category))}</span>
                      <span className="muted tiny">{formatRelTime(tk.lastMessageAt, t)}</span>
                    </div>
                  </button>
                );
              })
            )}
          </div>
        </aside>}

        <section className="support-main">
          {composing ? (
            <div className="support-compose">
              <div className="support-detail-head">
                <div className="support-detail-title">
                  {tickets.length > 0 && <button type="button" className="support-back-btn" onClick={() => setComposing(false)} aria-label={t("action.back")}><IconArrowLeft size={18} /></button>}
                  <h2>{t("support.composeTitle")}</h2>
                </div>
                {tickets.length > 0 && (
                  <button type="button" className="ghost-btn" onClick={() => setComposing(false)}>
                    {t("support.cancel")}
                  </button>
                )}
              </div>

              <div className="support-field">
                <span className="support-field-label">{t("support.categoryLabel")}</span>
                <div className="support-cat-picks">
                  {CATEGORIES.map((cat) => (
                    <button
                      key={cat}
                      type="button"
                      className={`dl-chip ${category === cat ? "active" : ""}`}
                      onClick={() => setCategory(cat)}
                    >
                      {t(categoryLabelKey(cat))}
                    </button>
                  ))}
                </div>
              </div>

              <label className="support-field">
                <span className="support-field-label">{t("support.subjectLabel")}</span>
                <input
                  className="support-input"
                  value={subject}
                  maxLength={120}
                  placeholder={t("support.subjectPlaceholder")}
                  onChange={(e) => setSubject(e.target.value)}
                />
              </label>

              <label className="support-field">
                <span className="support-field-label">{t("support.bodyLabel")}</span>
                <textarea
                  className="support-textarea"
                  rows={6}
                  value={body}
                  maxLength={8000}
                  placeholder={t("support.bodyPlaceholder")}
                  onChange={(e) => setBody(e.target.value)}
                  onPaste={(e) => handlePaste(e, draftImages, setDraftImages)}
                />
              </label>

              <div className="support-att-picker">
                <input
                  ref={composeFileRef}
                  type="file"
                  accept="image/png,image/jpeg,image/webp,image/gif"
                  multiple
                  hidden
                  onChange={(e) => {
                    const files = e.target.files ? [...e.target.files] : [];
                    e.target.value = "";
                    void addImages(files, draftImages, setDraftImages);
                  }}
                />
                <button
                  type="button"
                  className="secondary-btn support-img-btn"
                  disabled={draftImages.length >= MAX_ATTACHMENTS}
                  onClick={() => composeFileRef.current?.click()}
                >
                  <IconImage size={15} />
                  <span>{t("support.addImage")}</span>
                </button>
                <span className="muted small">{t("support.imageLimitHint", { max: MAX_ATTACHMENTS })}</span>
              </div>

              {draftImages.length > 0 && (
                <div className="support-pending-atts">
                  {draftImages.map((img, i) => (
                    <div key={i} className="support-pending-item">
                      <img src={`data:${img.mimeType || "image/png"};base64,${img.dataBase64}`} alt={img.filename || "screenshot"} />
                      <button
                        type="button"
                        className="support-pending-rm"
                        aria-label={t("support.removeImage")}
                        onClick={() => setDraftImages((prev) => prev.filter((_, idx) => idx !== i))}
                      >
                        <IconClose size={12} />
                      </button>
                    </div>
                  ))}
                </div>
              )}

              <label className="support-diag-check">
                <input
                  type="checkbox"
                  checked={includeDiag}
                  onChange={(e) => setIncludeDiag(e.target.checked)}
                />
                <span>{t("support.includeDiagnostics")}</span>
              </label>

              <div className="support-compose-actions">
                <button
                  type="button"
                  className="primary-btn"
                  disabled={submitting}
                  onClick={() => void handleCreateSubmit()}
                >
                  {submitting ? <span className="spinner" /> : <IconSend size={15} />}
                  <span>{submitting ? t("support.submitting") : t("support.submit")}</span>
                </button>
              </div>
            </div>
          ) : detailLoading && !detail ? (
            <div className="support-placeholder muted">{t("logs.loading")}</div>
          ) : detail ? (
            <div className="support-detail">
              <div className="support-detail-head">
                <div className="support-detail-title">
                  <button type="button" className="support-back-btn" onClick={() => { setSelectedId(null); setDetail(null); }} aria-label={t("action.back")}>
                    <IconArrowLeft size={18} />
                  </button>
                  <div className="support-detail-meta">
                    <span className="mono muted">#{detail.ticketNo}</span>
                    <span className={`support-status-badge st-${detail.status}`}>{t(statusLabelKey(detail.status))}</span>
                    <span className="support-cat-tag">{t(categoryLabelKey(detail.category))}</span>
                  </div>
                  <h2>{detail.subject}</h2>
                </div>
                <div className="support-detail-btns">
                  {detail.status === "resolved" ? (
                    <button
                      type="button"
                      className="secondary-btn support-status-btn"
                      disabled={statusBusy}
                      onClick={() => void handleStatusToggle("open")}
                    >
                      <span>{t("support.reopen")}</span>
                    </button>
                  ) : detail.status !== "closed" ? (
                    <button
                      type="button"
                      className="secondary-btn support-status-btn"
                      disabled={statusBusy}
                      onClick={() => void handleStatusToggle("resolved")}
                    >
                      <IconCheck size={14} />
                      <span>{t("support.markResolved")}</span>
                    </button>
                  ) : null}
                </div>
              </div>

              {detail.hasDiagnostics && (
                <div className="support-diag-box">
                  <button
                    type="button"
                    className="support-diag-toggle"
                    onClick={() => setDiagOpen((v) => !v)}
                  >
                    <span>
                      {t("support.diagnosticsTitle")} · {[detail.clientPlatform, detail.clientVersion ? `v${detail.clientVersion}` : "", detail.clientOs].filter(Boolean).join(" / ")}
                    </span>
                    <IconChevron size={15} className={diagOpen ? "rotated" : undefined} />
                  </button>
                  {diagOpen && (
                    <div className="support-diag-body">
                      {diagEntries.length > 0 && (
                        <div className="support-diag-kv">
                          {diagEntries.map(([k, v]) => (
                            <div key={k} className="support-diag-kv-row">
                              <span className="muted tiny">{k}</span>
                              <span className="mono tiny">{v}</span>
                            </div>
                          ))}
                        </div>
                      )}
                      {detail.diagnosticsLog && (
                        <div className="support-diag-log-wrap">
                          <div className="support-diag-log-head">
                            <span className="muted tiny">{t("support.diagnosticsLog")}</span>
                            <button type="button" className="text-btn small" onClick={handleCopyDiagLog}>
                              <IconCopy size={12} />
                              <span>{copiedLog ? t("support.copiedLog") : t("support.copyLog")}</span>
                            </button>
                          </div>
                          <pre className="support-diag-pre">{detail.diagnosticsLog}</pre>
                        </div>
                      )}
                    </div>
                  )}
                </div>
              )}

              <div className="support-thread">
                {detail.messages.map((msg) => {
                  const isUser = msg.senderRole === "user";
                  const author = isUser
                    ? accountUser?.displayName || accountUser?.username || msg.senderName || t("support.meBadge")
                    : msg.senderName || t("support.developerBadge");
                  return (
                    <div key={msg.id} className={`support-msg-row ${isUser ? "mine" : "dev"}`}>
                      <div className="support-bubble">
                        <div className="support-bubble-meta">
                          <span className="support-bubble-sender">{author}</span>
                          {!isUser && <span className="support-dev-badge">{t("support.developerBadge")}</span>}
                          <span className="muted tiny">{formatFullTime(msg.createdAt)}</span>
                        </div>
                        {msg.body && <div className="support-bubble-text">{msg.body}</div>}
                        {msg.attachments.length > 0 && (
                          <div className="support-bubble-atts">
                            {msg.attachments.map((att) => (
                              <TicketAttachmentThumb
                                key={att.id}
                                ticketId={detail.id}
                                att={att}
                                cache={attCache}
                                onLoaded={onAttLoaded}
                                onZoom={(url, alt) => setZoomImg({ url, alt })}
                              />
                            ))}
                          </div>
                        )}
                      </div>
                    </div>
                  );
                })}
                <div ref={threadEndRef} />
              </div>

              {detail.status === "closed" ? (
                <div className="support-closed-bar">
                  <span className="muted small">{t("support.closedNotice")}</span>
                  <button
                    type="button"
                    className="primary-btn support-new-btn"
                    onClick={() => {
                      setError(null);
                      setComposing(true);
                    }}
                  >
                    <IconPlus size={15} />
                    <span>{t("support.newTicket")}</span>
                  </button>
                </div>
              ) : (
                <div className="support-composer">
                  {replyImages.length > 0 && (
                    <div className="support-pending-atts">
                      {replyImages.map((img, i) => (
                        <div key={i} className="support-pending-item">
                          <img src={`data:${img.mimeType || "image/png"};base64,${img.dataBase64}`} alt={img.filename || "screenshot"} />
                          <button
                            type="button"
                            className="support-pending-rm"
                            aria-label={t("support.removeImage")}
                            onClick={() => setReplyImages((prev) => prev.filter((_, idx) => idx !== i))}
                          >
                            <IconClose size={12} />
                          </button>
                        </div>
                      ))}
                    </div>
                  )}
                  <textarea
                    className="support-reply-textarea"
                    rows={3}
                    value={replyBody}
                    maxLength={8000}
                    placeholder={t("support.replyPlaceholder")}
                    onChange={(e) => setReplyBody(e.target.value)}
                    onPaste={(e) => handlePaste(e, replyImages, setReplyImages)}
                    onKeyDown={(e: KeyboardEvent<HTMLTextAreaElement>) => {
                      if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                        e.preventDefault();
                        void handleSendReply();
                      }
                    }}
                  />
                  <div className="support-composer-bar">
                    <input
                      ref={replyFileRef}
                      type="file"
                      accept="image/png,image/jpeg,image/webp,image/gif"
                      multiple
                      hidden
                      onChange={(e) => {
                        const files = e.target.files ? [...e.target.files] : [];
                        e.target.value = "";
                        void addImages(files, replyImages, setReplyImages);
                      }}
                    />
                    <button
                      type="button"
                      className="secondary-btn support-img-btn"
                      disabled={replyImages.length >= MAX_ATTACHMENTS}
                      onClick={() => replyFileRef.current?.click()}
                    >
                      <IconImage size={15} />
                      <span>{t("support.addImage")}</span>
                    </button>
                    <button
                      type="button"
                      className="primary-btn support-send-btn"
                      disabled={sendingReply || (!replyBody.trim() && replyImages.length === 0)}
                      onClick={() => void handleSendReply()}
                    >
                      {sendingReply ? <span className="spinner" /> : <IconSend size={15} />}
                      <span>{sendingReply ? t("support.sending") : t("support.sendReply")}</span>
                    </button>
                  </div>
                </div>
              )}
            </div>
          ) : (
            <div className="support-placeholder">
              <div className="muted">{t("support.noSelection")}</div>
              <button
                type="button"
                className="primary-btn"
                onClick={() => {
                  setError(null);
                  setComposing(true);
                }}
              >
                <IconPlus size={16} />
                <span>{t("support.newTicket")}</span>
              </button>
            </div>
          )}
        </section>
      </div>

      {zoomImg && (
        <div className="support-lightbox" role="dialog" aria-modal="true" onClick={() => setZoomImg(null)}>
          <button type="button" className="support-lightbox-close" aria-label={t("logs.close")} onClick={() => setZoomImg(null)}>
            <IconClose size={18} />
          </button>
          <img src={zoomImg.url} alt={zoomImg.alt} onClick={(e) => e.stopPropagation()} />
        </div>
      )}
    </div>
  );
}
