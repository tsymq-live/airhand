import type { LogsSnapshot, ServerState, TicketAttachmentInput } from "./api";

const MAX_RAW_UPLOAD_BYTES = 10 * 1024 * 1024;
const TARGET_UPLOAD_BYTES = 480 * 1024;
const DIRECT_SEND_BYTES = 400 * 1024;
const MAX_IMAGE_DIM = 1600;
const MAX_LOG_BYTES = 48 * 1024;

export function redactDiagnosticsText(raw: string): string {
  const cleaned = raw.replace(/\0/g, "").trim();
  if (!cleaned) return "";
  const out = cleaned
    .replace(/\b(Bearer\s+)[^\s"',;)]+/gi, "$1[REDACTED]")
    .replace(
      /\b(password|token|secret|authorization)\b(\s*(?:["']?\s*[:=]\s*))(["'])([^"'\r\n]*)\3/gi,
      (_m, k: string, sep: string, q: string) => `${k}${sep}${q}[REDACTED]${q}`,
    )
    .replace(
      /\b(password|token|secret|authorization)\b(\s*[:=]\s*)([^\s"',;&\r\n]+)/gi,
      (_m, k: string, sep: string) => `${k}${sep}[REDACTED]`,
    );

  const enc = new TextEncoder();
  const encoded = enc.encode(out);
  if (encoded.length <= MAX_LOG_BYTES) return out;

  const prefix = "[truncated]\n";
  const keep = MAX_LOG_BYTES - enc.encode(prefix).length;
  const tail = new TextDecoder().decode(encoded.slice(encoded.length - keep)).replace(/^\uFFFD+/, "");
  return `${prefix}${tail}`;
}

function detectClientOs(): string {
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
    img.onerror = () => reject(new Error("failed to decode image"));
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
    throw new Error("unsupported_attachment_type");
  }
  if (file.size === 0) {
    throw new Error("invalid_attachment");
  }
  if (file.size > MAX_RAW_UPLOAD_BYTES) {
    throw new Error("attachment_too_large");
  }

  const normalizedMime = file.type.toLowerCase() === "image/jpg" ? "image/jpeg" : file.type.toLowerCase();

  if (normalizedMime === "image/gif") {
    if (file.size > TARGET_UPLOAD_BYTES) throw new Error("attachment_too_large");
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
    if (!ctx) throw new Error("canvas unavailable");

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
    throw new Error("attachment_too_large");
  } finally {
    URL.revokeObjectURL(objUrl);
  }
}

export async function collectClientDiagnostics(opts: {
  includeLogs: boolean;
  platform: string;
  appVersion?: string | null;
  hostname?: string | null;
  lang?: string;
  serverState: ServerState;
  decoders: string[];
  readLogs?: () => Promise<LogsSnapshot>;
}): Promise<{
  clientPlatform: string;
  clientVersion: string;
  clientOs: string;
  diagnosticsJson: string;
  diagnosticsLog: string;
}> {
  const clientPlatform = opts.platform;
  const clientVersion = opts.appVersion?.trim() || "—";
  const clientOs = detectClientOs();
  const diagnostics = {
    platform: clientPlatform,
    version: clientVersion,
    os: clientOs,
    hostname: opts.hostname || "",
    lang: opts.lang || "",
    serverState: opts.serverState.state,
    decoders: opts.decoders,
    userAgent: typeof navigator !== "undefined" ? navigator.userAgent.slice(0, 200) : "",
    capturedAt: new Date().toISOString(),
  };

  let diagnosticsLog = "";
  if (opts.includeLogs && opts.readLogs) {
    try {
      const snap = await opts.readLogs();
      if (snap.content) {
        diagnosticsLog = redactDiagnosticsText(snap.content);
      }
    } catch {
      diagnosticsLog = "";
    }
  }

  return {
    clientPlatform,
    clientVersion,
    clientOs,
    diagnosticsJson: JSON.stringify(diagnostics),
    diagnosticsLog,
  };
}
