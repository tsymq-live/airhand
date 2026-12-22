import {
  toProblem,
  type FileError,
  type GamepadSupport,
  type Platform,
  type Problem,
  type RemoteNotice,
  type UpdateProblem,
} from "./api";
import { t, type MsgKey } from "./i18n";
import type { Session } from "./store";

export type LocalNotice =
  | { kind: "noCommonCodec" }
  | { kind: "h264Undecodable" }
  | { kind: "codecFallback"; codec: string; to: string }
  | { kind: "encoderFallback"; codec: string; to: string }
  | { kind: "noOpus" }
  | { kind: "androidNoInput" }
  | { kind: "iosViewOnly" }
  | { kind: "fileError"; name: string; error: FileError }
  | { kind: "filesUnsupported" }
  | { kind: "gamepadUnavailable"; state: GamepadSupport; platform: Platform | null; detail: string | null }
  | { kind: "unlockSucceeded" }
  | { kind: "unlockFailed" }
  | { kind: "unlockBlocked" }
  | { kind: "unlockUnsupported" };

export type RecoveredNotice = Extract<RemoteNotice, { kind: "captureRecovered" | "audioRecovered" }>;

export const RECOVERS: Record<RecoveredNotice["kind"], SessionNotice["kind"]> = {
  captureRecovered: "captureFailed",
  audioRecovered: "audioFailed",
};

export type SessionNotice = Exclude<RemoteNotice, RecoveredNotice> | LocalNotice;

export const PAIRING_PROBLEMS = new Set(["pairingRequired", "pairingFailed", "pairingUnavailable", "hostKeyChanged"]);

const URL_RE = /\b(?:https?|wss?):\/\/[^\s"'<>()]+/gi;
const IPV6_BRACKET_RE = /\[(?=[0-9a-f:]*:[0-9a-f:]*:)[0-9a-f:.]+\](?::\d{1,5})?/gi;
const IPV4_PORT_RE = /\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?::\d{1,5})?\b/g;
const HOST_PORT_RE = /\b(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}:\d{1,5}\b/gi;
const LOCALHOST_PORT_RE = /\blocalhost:\d{1,5}\b/gi;

export function sanitizeServerAddress(text: string): string {
  return text
    .replace(URL_RE, "server")
    .replace(IPV6_BRACKET_RE, "server")
    .replace(IPV4_PORT_RE, "server")
    .replace(HOST_PORT_RE, "server")
    .replace(LOCALHOST_PORT_RE, "server");
}

const ACCOUNT_ERROR_KEYS: Record<string, MsgKey> = {
  invalid_credentials: "account.errInvalidCredentials",
  username_taken: "account.errUsernameTaken",
  invalid_username: "account.errUsernameRule",
  invalid_password: "account.errPasswordLength",
  invite_required: "account.errInviteRequired",
  invalid_invite_code: "account.errInvalidInvite",
  invite_expired: "account.errInviteExpired",
  invite_exhausted: "account.errInviteExhausted",
  registration_disabled: "account.errRegistrationDisabled",
  account_disabled: "account.errAccountDisabled",
  rate_limited: "account.errRateLimited",
  setup_completed: "account.errSetupCompleted",
  email_required: "account.errEmailRequired",
  invalid_email: "account.errInvalidEmail",
  email_taken: "account.errEmailTaken",
  email_code_required: "account.errEmailCodeRequired",
  email_code_invalid: "account.errEmailCodeInvalid",
  email_code_expired: "account.errEmailCodeExpired",
  email_code_too_many_attempts: "account.errEmailCodeTooManyAttempts",
  email_cooldown: "account.errEmailCooldown",
  email_send_failed: "account.errEmailSendFailed",
  smtp_not_configured: "account.errSmtpNotConfigured",
  invalid_login_challenge: "account.errInvalidLoginChallenge",
  ambiguous_email: "account.errAmbiguousEmail",
  device_limit_reached: "account.errDeviceLimitReached",
  invalid_ticket_subject: "account.errTicketSubject",
  invalid_ticket_body: "account.errTicketBody",
  invalid_ticket_category: "account.errTicketCategory",
  invalid_ticket_status: "account.errTicketStatus",
  ticket_closed: "account.errTicketClosed",
  ticket_limit_reached: "account.errTicketLimit",
  unsupported_attachment_type: "account.errAttachmentType",
  attachment_too_large: "account.errAttachmentLarge",
  too_many_attachments: "account.errAttachmentTooMany",
  invalid_attachment: "account.errAttachmentInvalid",
  diagnostics_too_large: "account.errDiagnosticsLarge",
  network_error: "account.errNetwork",
  tls_error: "account.errNetwork",
  invalid_server: "account.errNetwork",
  invalid_url: "account.errNetwork",
  proxy_error: "account.errNetwork",
  redirect_blocked: "account.errRequestFailed",
  decode_error: "account.errRequestFailed",
  http_error: "account.errRequestFailed",
  open_browser_failed: "account.errRequestFailed",
  internal_error: "account.errRequestFailed",
  config_error: "account.errRequestFailed",
};

export function accountErrorText(err: unknown): string {
  if (typeof err === "object" && err !== null && typeof (err as { code?: unknown }).code === "string") {
    const e = err as { code: string; message?: unknown };
    const key = ACCOUNT_ERROR_KEYS[e.code];
    if (key) return t(key);
    return sanitizeServerAddress(typeof e.message === "string" ? e.message : e.code);
  }
  return sanitizeServerAddress(err instanceof Error ? err.message : String(err));
}

export function problemText(p: Problem): string {
  const { kind, ...params } = p;
  if (p.kind === "failed") {
    return t("problem.failed", { detail: sanitizeServerAddress(p.detail) });
  }
  return t(`problem.${kind}` as const, params);
}

export function updateProblemText(p: UpdateProblem): string {
  const { kind, ...params } = p;
  return t(`update.problem.${kind}` as const, params);
}

export function gamepadHint(state: GamepadSupport, platform: Platform | null, detail: string | null): string {
  switch (state) {
    case "ready":
      return t("gamepad.ready");
    case "noDriver":
      return t(platform === "linux" ? "gamepad.noDriverLinux" : "gamepad.noDriverWindows");
    case "noPermission":
      return t("gamepad.noPermission");
    case "failed":
      return t("gamepad.failed", { detail: detail ?? "—" });
    case "unsupported":
      return t(platform === "mac" ? "gamepad.unsupportedMac" : "gamepad.unsupported");
  }
}

export function noticeText(n: SessionNotice, platform: Platform | null = null): string {
  if (n.kind === "fileError") return t("notice.fileError", { name: n.name, reason: t(`fileError.${n.error}` as const) });
  if (n.kind === "gamepadUnavailable") {
    return t("notice.gamepadUnavailable", { reason: gamepadHint(n.state, n.platform, n.detail) });
  }
  if (n.kind === "missingPermissions" && platform === "linux") {
    if (n.screen) return t("notice.waylandWaiting");
    return n.input ? t("notice.waylandInput") : "";
  }
  const { kind, ...params } = n;
  return t(`notice.${kind}` as const, params);
}

export function sessionStateText(s: Session): string {
  switch (s.state) {
    case "live": {
      if (s.kind === "terminal") return `${t("terminal.label")} · ${s.rttMs != null ? Math.round(s.rttMs) : "—"} ms`;
      return `${Math.round(s.stats.fps)} fps · ${s.stats.rttMs != null ? Math.round(s.stats.rttMs) : "—"} ms`;
    }
    case "reconnecting":
      return t("common.reconnecting");
    case "waiting":
      return t("common.waiting");
    case "connecting":
      return t("common.connecting");
    case "closed":
      return s.closedReason ? problemText(s.closedReason) : t("common.disconnected");
  }
}

export function errorText(e: unknown): string {
  return problemText(toProblem(e));
}
