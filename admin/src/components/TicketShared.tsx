import { useEffect, useRef, type ClipboardEvent, type RefObject } from "react";
import { ApiRequestError } from "../lib/api.ts";
import { formatTimestamp } from "../lib/format.ts";
import { useI18n } from "../lib/i18n.ts";
import type { LocaleMessages } from "../locales/zh.ts";
import type {
  TicketAttachmentInput,
  TicketCategory,
  TicketMessageView,
  TicketPriority,
  TicketStatus,
} from "../lib/types.ts";
import { IconClose, IconCopy, IconImage } from "./Icons.tsx";
import { useCopyToast } from "./Ui.tsx";

export const MAX_TICKET_ATTACHMENTS = 3;
const MAX_RAW_UPLOAD_BYTES = 10 * 1024 * 1024;
const TARGET_UPLOAD_BYTES = 480 * 1024;
const DIRECT_SEND_BYTES = 400 * 1024;
const MAX_IMAGE_DIM = 1600;

export const TICKET_CATEGORIES: TicketCategory[] = [
  "connection",
  "display_input",
  "account_billing",
  "feature",
  "other",
];

export const TICKET_STATUSES: TicketStatus[] = [
  "open",
  "in_progress",
  "waiting_user",
  "resolved",
  "closed",
];

export const TICKET_PRIORITIES: TicketPriority[] = [
  "low",
  "normal",
  "high",
  "urgent",
];

export interface TicketAttachmentDraft {
  id: string;
  previewUrl: string;
  input: TicketAttachmentInput;
}

export function ticketCategoryLabel(category: string, t: LocaleMessages): string {
  const map: Record<string, string> = {
    connection: t.tickets.categories.connection,
    display_input: t.tickets.categories.display_input,
    account_billing: t.tickets.categories.account_billing,
    feature: t.tickets.categories.feature,
    other: t.tickets.categories.other,
  };
  return map[category] ?? category;
}

export function ticketStatusLabel(status: string, t: LocaleMessages): string {
  const map: Record<string, string> = {
    open: t.tickets.statuses.open,
    in_progress: t.tickets.statuses.in_progress,
    waiting_user: t.tickets.statuses.waiting_user,
    resolved: t.tickets.statuses.resolved,
    closed: t.tickets.statuses.closed,
  };
  return map[status] ?? status;
}

export function ticketStatusBadgeClass(status: string): string {
  switch (status) {
    case "open":
      return "badge badge-accent";
    case "in_progress":
      return "badge badge-teal";
    case "waiting_user":
      return "badge badge-warn";
    case "resolved":
      return "badge badge-good";
    default:
      return "badge badge-neutral";
  }
}

export function ticketPriorityLabel(priority: string, t: LocaleMessages): string {
  const map: Record<string, string> = {
    low: t.tickets.priorities.low,
    normal: t.tickets.priorities.normal,
    high: t.tickets.priorities.high,
    urgent: t.tickets.priorities.urgent,
  };
  return map[priority] ?? priority;
}

export function ticketPriorityBadgeClass(priority: string): string {
  switch (priority) {
    case "urgent":
      return "badge badge-danger";
    case "high":
      return "badge badge-warn";
    default:
      return "badge badge-neutral";
  }
}

export function formatTicketTime(unixSecs: number | null | undefined, lang: string): string {
  return formatTimestamp(unixSecs, lang === "zh" ? "zh-CN" : "en-US");
}

export function detectWebClientOs(): string {
  if (typeof navigator === "undefined") return "unknown";
  const raw = `${navigator.platform || ""} ${navigator.userAgent || ""}`;
  if (/Mac|Darwin/i.test(raw)) return "macOS";
  if (/Win/i.test(raw)) return "Windows";
  if (/Android/i.test(raw)) return "Android";
  if (/iPhone|iPad|iPod/i.test(raw)) return "iOS";
  if (/Linux|X11/i.test(raw)) return "Linux";
  return navigator.platform?.trim() || "unknown";
}

function arrayBufferToBase64(buf: ArrayBuffer): string {
  const bytes = new Uint8Array(buf);
  const chunk = 0x8000;
  let binary = "";
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

function estimateBase64Bytes(dataUrl: string): number {
  const idx = dataUrl.indexOf("base64,");
  const b64 = idx >= 0 ? dataUrl.slice(idx + 7) : dataUrl;
  return Math.floor((b64.length * 3) / 4);
}

function loadHtmlImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new ApiRequestError(400, "invalid_attachment", "failed to decode image"));
    img.src = src;
  });
}

function replaceExt(name: string, ext: string): string {
  const clean = name.trim().replace(/[\\/:*?"<>|]/g, "_");
  if (!clean) return `screenshot.${ext}`;
  const dot = clean.lastIndexOf(".");
  return dot > 0 ? `${clean.slice(0, dot)}.${ext}` : `${clean}.${ext}`;
}

export async function prepareTicketImage(file: File): Promise<TicketAttachmentInput> {
  if (!file.type || !/^image\/(png|jpeg|jpg|webp|gif)$/i.test(file.type)) {
    throw new ApiRequestError(400, "unsupported_attachment_type", "unsupported_attachment_type");
  }
  if (file.size === 0) {
    throw new ApiRequestError(400, "invalid_attachment", "invalid_attachment");
  }
  if (file.size > MAX_RAW_UPLOAD_BYTES) {
    throw new ApiRequestError(400, "attachment_too_large", "attachment_too_large");
  }

  const normalizedMime = file.type.toLowerCase() === "image/jpg" ? "image/jpeg" : file.type.toLowerCase();
  if (normalizedMime === "image/gif") {
    if (file.size > TARGET_UPLOAD_BYTES) {
      throw new ApiRequestError(400, "attachment_too_large", "attachment_too_large");
    }
    const buf = await file.arrayBuffer();
    return {
      filename: file.name || "screenshot.gif",
      mimeType: "image/gif",
      dataBase64: arrayBufferToBase64(buf),
    };
  }

  const objUrl = URL.createObjectURL(file);
  try {
    const img = await loadHtmlImage(objUrl);
    const maxSide = Math.max(img.naturalWidth || 0, img.naturalHeight || 0);
    if (file.size <= DIRECT_SEND_BYTES && maxSide > 0 && maxSide <= MAX_IMAGE_DIM) {
      const buf = await file.arrayBuffer();
      return {
        filename: file.name || replaceExt("screenshot", normalizedMime.split("/")[1] || "png"),
        mimeType: normalizedMime,
        dataBase64: arrayBufferToBase64(buf),
      };
    }

    const scale = maxSide > MAX_IMAGE_DIM ? MAX_IMAGE_DIM / maxSide : 1;
    let w = Math.max(1, Math.round(img.naturalWidth * scale));
    let h = Math.max(1, Math.round(img.naturalHeight * scale));
    const canvas = document.createElement("canvas");
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new ApiRequestError(400, "invalid_attachment", "canvas unavailable");

    for (let shrink = 0; shrink < 3; shrink += 1) {
      canvas.width = w;
      canvas.height = h;
      ctx.clearRect(0, 0, w, h);
      ctx.drawImage(img, 0, 0, w, h);

      for (const mime of ["image/webp", "image/jpeg"] as const) {
        for (const q of [0.85, 0.72, 0.58]) {
          const dataUrl = canvas.toDataURL(mime, q);
          const idx = dataUrl.indexOf("base64,");
          if (idx < 0) continue;
          const actualMime = dataUrl.slice(5, idx - 1);
          if (actualMime !== mime) continue;
          if (estimateBase64Bytes(dataUrl) <= TARGET_UPLOAD_BYTES) {
            return {
              filename: replaceExt(file.name || "screenshot", mime === "image/webp" ? "webp" : "jpg"),
              mimeType: mime,
              dataBase64: dataUrl.slice(idx + 7),
            };
          }
        }
      }
      w = Math.max(1, Math.round(w * 0.75));
      h = Math.max(1, Math.round(h * 0.75));
    }
    throw new ApiRequestError(400, "attachment_too_large", "attachment_too_large");
  } finally {
    URL.revokeObjectURL(objUrl);
  }
}

export function extractClipboardImages(e: ClipboardEvent): File[] {
  const items = e.clipboardData?.items;
  if (!items) return [];
  const files: File[] = [];
  for (let i = 0; i < items.length; i += 1) {
    const item = items[i];
    if (item && item.kind === "file" && item.type.startsWith("image/")) {
      const f = item.getAsFile();
      if (f) files.push(f);
    }
  }
  return files;
}

export function TicketAttachmentPicker({
  drafts,
  disabled,
  onAddFiles,
  onRemove,
}: {
  drafts: TicketAttachmentDraft[];
  disabled?: boolean;
  onAddFiles: (files: FileList | File[]) => void;
  onRemove: (id: string) => void;
}) {
  const { t } = useI18n();
  const inputRef = useRef<HTMLInputElement>(null);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "8px" }}>
      <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: "8px" }}>
        <input
          ref={inputRef}
          type="file"
          accept="image/png,image/jpeg,image/webp,image/gif"
          multiple
          hidden
          disabled={disabled || drafts.length >= MAX_TICKET_ATTACHMENTS}
          onChange={(e) => {
            if (e.target.files && e.target.files.length > 0) {
              onAddFiles(e.target.files);
            }
            e.target.value = "";
          }}
        />
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          disabled={disabled || drafts.length >= MAX_TICKET_ATTACHMENTS}
          onClick={() => inputRef.current?.click()}
        >
          <IconImage />
          <span>{t.tickets.addScreenshot}</span>
        </button>
        <span className="small muted">
          {t.tickets.attachmentCount
            .replace("{count}", String(drafts.length))
            .replace("{max}", String(MAX_TICKET_ATTACHMENTS))}
          {" · "}
          {t.tickets.attachmentHint}
        </span>
      </div>
      {drafts.length > 0 ? (
        <div className="ticket-att-draft-list">
          {drafts.map((d) => (
            <div key={d.id} className="ticket-att-draft-chip">
              <img src={d.previewUrl} alt={d.input.filename || "screenshot"} />
              <span className="ellipsis" style={{ maxWidth: "120px" }}>
                {d.input.filename || "screenshot"}
              </span>
              <button
                type="button"
                className="icon-btn"
                title={t.tickets.removeAttachment}
                aria-label={t.tickets.removeAttachment}
                disabled={disabled}
                onClick={() => onRemove(d.id)}
              >
                <IconClose />
              </button>
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}

export function TicketDiagnosticsPanel({
  clientPlatform,
  clientVersion,
  clientOs,
  diagnosticsJson,
  diagnosticsLog,
}: {
  clientPlatform?: string;
  clientVersion?: string;
  clientOs?: string;
  diagnosticsJson?: string;
  diagnosticsLog?: string;
}) {
  const { t } = useI18n();
  const copyToast = useCopyToast();

  const hasMeta = Boolean(clientPlatform || clientVersion || clientOs);
  const hasJson = Boolean(diagnosticsJson && diagnosticsJson.trim());
  const hasLog = Boolean(diagnosticsLog && diagnosticsLog.trim());
  if (!hasMeta && !hasJson && !hasLog) return null;

  let formattedJson = diagnosticsJson?.trim() || "";
  if (formattedJson) {
    try {
      formattedJson = JSON.stringify(JSON.parse(formattedJson), null, 2);
    } catch {
      // Keep original text when payload is non-JSON diagnostics text.
    }
  }

  return (
    <details className="ticket-diagnostics">
      <summary>{t.tickets.diagnosticsTitle}</summary>
      <div className="ticket-diagnostics-body">
        {hasMeta ? (
          <div style={{ display: "flex", flexWrap: "wrap", gap: "8px" }}>
            {clientPlatform ? (
              <span className="badge badge-neutral mono">
                {t.tickets.clientPlatform}: {clientPlatform}
              </span>
            ) : null}
            {clientVersion ? (
              <span className="badge badge-neutral mono">
                {t.tickets.clientVersion}: {clientVersion}
              </span>
            ) : null}
            {clientOs ? (
              <span className="badge badge-neutral">
                {t.tickets.clientOs}: {clientOs}
              </span>
            ) : null}
          </div>
        ) : null}

        {hasJson ? (
          <div>
            <div className="ticket-diag-section-head">
              <span className="small muted">{t.tickets.systemInfo}</span>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => void copyToast(formattedJson)}
              >
                <IconCopy />
                <span>{t.common.copy}</span>
              </button>
            </div>
            <pre className="ticket-diag-pre">{formattedJson}</pre>
          </div>
        ) : null}

        {hasLog ? (
          <div>
            <div className="ticket-diag-section-head">
              <span className="small muted">{t.tickets.diagnosticsLog}</span>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => void copyToast(diagnosticsLog || "")}
              >
                <IconCopy />
                <span>{t.common.copy}</span>
              </button>
            </div>
            <pre className="ticket-diag-pre">{diagnosticsLog}</pre>
          </div>
        ) : null}
      </div>
    </details>
  );
}

export function TicketMessageTimeline({
  ticketId,
  messages,
  viewerRole,
  attachmentUrl,
  onPreviewImage,
  endRef,
}: {
  ticketId: string;
  messages: TicketMessageView[];
  viewerRole: "admin" | "user";
  attachmentUrl: (ticketId: string, attId: string) => string;
  onPreviewImage: (src: string, alt: string) => void;
  endRef?: RefObject<HTMLDivElement | null>;
}) {
  const { lang, t } = useI18n();

  return (
    <div className="ticket-timeline">
      {messages.map((m) => {
        if (m.senderRole === "system") {
          return (
            <div key={m.id} className="ticket-msg-row system">
              <div className="ticket-msg-system-pill">
                {m.body} · {formatTicketTime(m.createdAt, lang)}
              </div>
            </div>
          );
        }

        const isMine =
          (viewerRole === "admin" && (m.senderRole === "admin" || m.isInternal)) ||
          (viewerRole === "user" && m.senderRole === "user");
        const rowClass = `ticket-msg-row ${isMine ? "mine" : "peer"}`;
        const bubbleClass = `ticket-msg-bubble${m.isInternal ? " internal" : ""}`;
        const defaultName =
          m.senderRole === "admin"
            ? t.tickets.senderAdmin
            : m.senderRole === "user"
              ? t.tickets.senderUser
              : t.tickets.senderSystem;

        return (
          <div key={m.id} className={rowClass}>
            <div className="ticket-msg-head">
              <strong>{m.senderName || defaultName}</strong>
              {m.isInternal ? (
                <span className="badge badge-warn">{t.tickets.internalBadge}</span>
              ) : null}
              <span>{formatTicketTime(m.createdAt, lang)}</span>
            </div>
            <div className={bubbleClass}>
              {m.body ? <div>{m.body}</div> : null}
              {m.attachments.length > 0 ? (
                <div className="ticket-attachments">
                  {m.attachments.map((att) => {
                    const src = attachmentUrl(ticketId, att.id);
                    return (
                      <button
                        key={att.id}
                        type="button"
                        className="ticket-att-thumb"
                        title={att.filename}
                        onClick={() => onPreviewImage(src, att.filename)}
                      >
                        <img src={src} alt={att.filename} loading="lazy" />
                      </button>
                    );
                  })}
                </div>
              ) : null}
            </div>
          </div>
        );
      })}
      <div ref={endRef} />
    </div>
  );
}

export function TicketLightbox({
  image,
  onClose,
}: {
  image: { src: string; alt: string } | null;
  onClose: () => void;
}) {
  const { t } = useI18n();

  useEffect(() => {
    if (!image) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [image, onClose]);

  if (!image) return null;

  return (
    <div
      className="ticket-lightbox"
      role="dialog"
      aria-modal="true"
      aria-label={image.alt}
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <button
        type="button"
        className="btn btn-secondary btn-sm ticket-lightbox-close"
        onClick={onClose}
        aria-label={t.tickets.previewClose}
      >
        <IconClose />
        <span>{t.tickets.previewClose}</span>
      </button>
      <div className="ticket-lightbox-inner">
        <img src={image.src} alt={image.alt} />
        <span className="small" style={{ color: "#e2e8f0" }}>
          {image.alt}
        </span>
      </div>
    </div>
  );
}
