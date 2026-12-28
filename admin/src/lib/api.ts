import type {
  ActiveSessionSnapshot, AdminAuditLogsQuery, AdminBoundDeviceView, AdminConnectionLogsQuery,
  AdminDevicesQuery, AdminEmailLogsQuery, AdminHostDetail, AdminOverview, AdminPlanView, AdminRelayNode,
  AdminReplyTicketPayload, AdminSessionsQuery, AdminTicketDetail, AdminTicketListResponse,
  AdminTicketReplyResponse, AdminTicketsQuery, AdminTicketSummary, AdminUpdateTicketPayload,
  AdminUserDetail, AdminUsersQuery, AdminUserView, AssignSubscriptionPayload,
  AuditLogEntry, AuthSessionResponse, BatchUsersAction, BatchUsersResult, ConnectionLogEntry,
  CreateMyTicketPayload, CreateNodePayload, CreateNodeResponse, CreatePlanPayload, DeviceGroupRecord,
  DevicesResponse, EmailLogsResponse, HealthInfo, InviteCodeView, LatestReleaseInfo, LoginResponse,
  MaskedSettings, NodeDetailResponse, NodesListResponse, OAuthIdentityView, OAuthProviderName,
  OnlineHostSnapshot, OwnedDeviceView, PaymentOrderRecord, PurgeLogsResult, ReplyMyTicketPayload, SavedDeviceRecord,
  SendEmailCodeResponse, SessionDebugResponse, SettingsUpdate, SmtpConfigUpdate, StorageStats,
  SubscriptionPlanRecord, TestSmtpResponse, TicketDetail, TicketListResponse, TicketReplyResponse,
  TicketStats, TicketSummary, TicketUnreadSummary, UpdateNodePayload, UpdatePlanPayload, UserRecord,
  UserSessionView, UserSubscriptionDetail, UserTicketsQuery,
} from "./types.ts";

export class ApiRequestError extends Error {
  status: number;
  code: string;
  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = "ApiRequestError";
    this.status = status;
    this.code = code;
  }
}

export const isMutationMethod = (method: string) => ["POST", "PUT", "PATCH", "DELETE"].includes(method.toUpperCase());

export function buildRequestHeaders(method: string, hasBody: boolean): Record<string, string> {
  const headers: Record<string, string> = {};
  if (hasBody) headers["Content-Type"] = "application/json";
  if (isMutationMethod(method)) headers["X-Requested-With"] = "AirhandAdmin";
  return headers;
}

export function buildQueryString(params: Record<string, string | number | undefined | null>): string {
  const qs = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v === undefined || v === null) continue;
    if (typeof v === "string") { if (v.trim()) qs.set(k, v.trim()); }
    else if (Number.isFinite(v)) qs.set(k, String(v));
  }
  const s = qs.toString();
  return s ? `?${s}` : "";
}

export function adminExportLogsUrl(
  kind: "audit" | "connections" | "email",
  params: AdminAuditLogsQuery | AdminConnectionLogsQuery | AdminEmailLogsQuery,
  format: "csv" | "json",
): string {
  return `/api/admin/logs/${kind}/export${buildQueryString({ ...(params as Record<string, string | number | undefined | null>), limit: undefined, offset: undefined, format })}`;
}

const unauthorizedListeners = new Set<() => void>();

export function onUnauthorized(cb: () => void): () => void {
  unauthorizedListeners.add(cb);
  return () => {
    unauthorizedListeners.delete(cb);
  };
}

export function isAbortError(err: unknown): boolean {
  return (
    (err instanceof DOMException && err.name === "AbortError") ||
    (typeof err === "object" && err !== null && (err as { name?: unknown }).name === "AbortError")
  );
}

const AUTH_401_EXEMPT = new Set([
  "/api/health",
  "/api/setup",
  "/api/setup/status",
  "/api/auth/me",
  "/api/auth/login",
  "/api/auth/register",
  "/api/auth/login/verify",
  "/api/auth/password-reset/confirm",
  "/api/auth/email/send-code",
]);

function notifyUnauthorizedIfNeeded(path: string, status: number): void {
  if (status !== 401) return;
  const qIdx = path.indexOf("?");
  const basePath = qIdx >= 0 ? path.slice(0, qIdx) : path;
  if (AUTH_401_EXEMPT.has(basePath)) return;
  for (const cb of [...unauthorizedListeners]) {
    try {
      cb();
    } catch {   }
  }
}

function throwRespError(resp: Response, rawText: string): never {
  let obj: { error?: unknown; message?: unknown } = {};
  if (rawText) {
    try {
      const p = JSON.parse(rawText);
      if (p && typeof p === "object") obj = p as typeof obj;
    } catch {   }
  }
  throw new ApiRequestError(
    resp.status,
    typeof obj.error === "string" ? obj.error : `http_${resp.status}`,
    typeof obj.message === "string" ? obj.message : resp.statusText || "Request failed",
  );
}

export async function downloadFile(url: string, fallbackFilename: string): Promise<void> {
  const resp = await fetch(url, { credentials: "same-origin" });
  if (!resp.ok) {
    const raw = await resp.text();
    notifyUnauthorizedIfNeeded(url, resp.status);
    throwRespError(resp, raw);
  }
  const blob = await resp.blob();
  const match = (resp.headers.get("content-disposition") || "").match(/filename="?([^";]+)"?/i);
  const href = URL.createObjectURL(blob);
  const a = Object.assign(document.createElement("a"), { href, download: match?.[1] || fallbackFilename });
  try {
    document.body.appendChild(a);
    a.click();
  } finally {
    document.body.removeChild(a);
    window.setTimeout(() => URL.revokeObjectURL(href), 60_000);
  }
}

async function request<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const hasBody = body !== undefined;
  const resp = await fetch(path, {
    method,
    credentials: "same-origin",
    headers: buildRequestHeaders(method, hasBody),
    body: hasBody ? JSON.stringify(body) : undefined,
    signal,
  });
  const text = await resp.text();
  if (!resp.ok) {
    notifyUnauthorizedIfNeeded(path, resp.status);
    throwRespError(resp, text);
  }
  if (!text) return {} as T;
  try {
    return JSON.parse(text) as T;
  } catch {
    throw new ApiRequestError(resp.status, "invalid_json", "Invalid JSON response from server");
  }
}

const enc = encodeURIComponent;
const q = (p?: object) => buildQueryString((p ?? {}) as Record<string, string | number | undefined | null>);

export function oauthStartUrl(
  provider: OAuthProviderName,
  opts?: { mode?: "login" | "link"; ticketId?: string | null; inviteCode?: string | null; redirect?: string | null },
): string {
  const p = new URLSearchParams();
  if (opts?.mode) p.set("mode", opts.mode);
  if (opts?.ticketId) p.set("ticketId", opts.ticketId);
  if (opts?.inviteCode) p.set("inviteCode", opts.inviteCode);
  if (opts?.redirect) p.set("redirect", opts.redirect);
  const s = p.toString();
  return `/api/auth/oauth/${provider}/start${s ? `?${s}` : ""}`;
}

export const api = {
  health: (signal?: AbortSignal) => request<HealthInfo>("GET", "/api/health", undefined, signal),
  latestRelease: (signal?: AbortSignal) => request<LatestReleaseInfo>("GET", "/api/releases/latest", undefined, signal),
  setupStatus: (signal?: AbortSignal) => request<{ needsSetup: boolean }>("GET", "/api/setup/status", undefined, signal),
  completeSetup: (d: { username: string; password: string; displayName?: string }) => request<AuthSessionResponse>("POST", "/api/setup", d),
  register: (d: { username: string; password: string; displayName?: string; inviteCode?: string; email?: string; emailCode?: string; ticketId?: string }) =>
    request<AuthSessionResponse>("POST", "/api/auth/register", d),
  login: (d: { username: string; password: string; ticketId?: string; lang?: string }) => request<LoginResponse>("POST", "/api/auth/login", d),
  sendEmailCode: (d: { purpose: "register" | "login" | "reset_password"; email?: string; challengeToken?: string; lang?: string }) =>
    request<SendEmailCodeResponse>("POST", "/api/auth/email/send-code", d),
  verifyLoginEmail: (d: { challengeToken: string; code: string; email?: string }) => request<AuthSessionResponse>("POST", "/api/auth/login/verify", d),
  confirmPasswordReset: (d: { email: string; code: string; newPassword: string }) => request<{ ok: boolean }>("POST", "/api/auth/password-reset/confirm", d),
  logout: () => request<{ ok: boolean }>("POST", "/api/auth/logout"),
  me: (signal?: AbortSignal) => request<{ user: UserRecord }>("GET", "/api/auth/me", undefined, signal),
  approveTicket: (ticketId: string, clientName?: string) =>
    request<{ ok: boolean }>("POST", `/api/auth/ticket/${enc(ticketId)}/approve`, clientName ? { clientName } : {}),

  updateProfile: (d: { displayName?: string; email?: string }) => request<{ user: UserRecord }>("PATCH", "/api/account/profile", d),
  accountSendEmailCode: (d: { email?: string; lang?: string }) => request<SendEmailCodeResponse>("POST", "/api/account/email/send-code", d),
  accountVerifyEmail: (d: { email?: string; code: string }) => request<{ user: UserRecord }>("POST", "/api/account/email/verify", d),
  changePassword: (d: { currentPassword?: string; newPassword: string }) => request<{ ok: boolean }>("POST", "/api/account/password", d),
  listOAuth: (signal?: AbortSignal) => request<{ identities: OAuthIdentityView[] }>("GET", "/api/account/oauth", undefined, signal),
  startOAuthLink: (provider: OAuthProviderName, redirect = "/manage/account/security") =>
    request<{ authorizeUrl: string }>("POST", `/api/auth/oauth/${provider}/start${q({ mode: "link", redirect, format: "json" })}`),
  unlinkOAuth: (provider: OAuthProviderName) => request<{ ok: boolean }>("DELETE", `/api/account/oauth/${provider}`),
  listSessions: (signal?: AbortSignal) => request<{ sessions: UserSessionView[] }>("GET", "/api/account/sessions", undefined, signal),
  revokeSession: (id: string) => request<{ ok: boolean }>("DELETE", `/api/account/sessions/${enc(id)}`),
  listUserConnections: (limit = 50, offset = 0, signal?: AbortSignal) =>
    request<{ logs: ConnectionLogEntry[] }>("GET", `/api/account/connections?limit=${limit}&offset=${offset}`, undefined, signal),
  accountSubscription: (signal?: AbortSignal) =>
    request<{ subscription: UserSubscriptionDetail }>("GET", "/api/account/subscription", undefined, signal),
  accountPaidPlans: (signal?: AbortSignal) =>
    request<{ plans: SubscriptionPlanRecord[] }>("GET", "/api/account/payment-plans", undefined, signal),
  createPaymentCheckout: (planId: string) =>
    request<{ qrCode: string; order: PaymentOrderRecord }>("POST", "/api/account/payments/checkout", { planId }),
  accountPaymentOrder: (outTradeNo: string, signal?: AbortSignal) =>
    request<{ order: PaymentOrderRecord }>("GET", `/api/account/payments/order${q({ outTradeNo })}`, undefined, signal),

  listDevices: (signal?: AbortSignal) => request<DevicesResponse>("GET", "/api/devices", undefined, signal),
  updateOwnedDevice: (id: string, d: { alias?: string; groupId?: string | null; prefs?: Record<string, unknown> }) =>
    request<{ device: OwnedDeviceView }>("PATCH", `/api/devices/owned/${enc(id)}`, d),
  unbindOwnedDevice: (id: string) => request<{ ok: boolean; code: number }>("DELETE", `/api/devices/owned/${enc(id)}`),
  updateSavedDevice: (id: string, d: { alias?: string; groupId?: string | null; prefs?: Record<string, unknown> }) =>
    request<{ device: SavedDeviceRecord }>("PATCH", `/api/devices/saved/${enc(id)}`, d),
  deleteSavedDevice: (id: string) => request<{ ok: boolean }>("DELETE", `/api/devices/saved/${enc(id)}`),
  createGroup: (d: { name: string; sortOrder?: number }) => request<{ group: DeviceGroupRecord }>("POST", "/api/devices/groups", d),
  updateGroup: (id: string, d: { name?: string; sortOrder?: number }) => request<{ group: DeviceGroupRecord }>("PATCH", `/api/devices/groups/${enc(id)}`, d),
  deleteGroup: (id: string) => request<{ ok: boolean }>("DELETE", `/api/devices/groups/${enc(id)}`),

  adminOverview: (signal?: AbortSignal) => request<AdminOverview>("GET", "/api/admin/overview", undefined, signal),
  adminListPlans: (signal?: AbortSignal) => request<{ plans: AdminPlanView[] }>("GET", "/api/admin/plans", undefined, signal),
  adminCreatePlan: (d: CreatePlanPayload) => request<{ plan: SubscriptionPlanRecord }>("POST", "/api/admin/plans", d),
  adminUpdatePlan: (id: string, d: UpdatePlanPayload) => request<{ plan: SubscriptionPlanRecord }>("PATCH", `/api/admin/plans/${enc(id)}`, d),
  adminSetDefaultPlan: (id: string) => request<{ plan: SubscriptionPlanRecord }>("POST", `/api/admin/plans/${enc(id)}/default`, {}),
  adminDeletePlan: (id: string) => request<{ ok: boolean }>("DELETE", `/api/admin/plans/${enc(id)}`),
  adminListUsers: (params?: string | AdminUsersQuery, signal?: AbortSignal) =>
    request<{ users: AdminUserView[]; total: number }>("GET", `/api/admin/users${q(typeof params === "string" ? { q: params } : params)}`, undefined, signal),
  adminCreateUser: (d: { username: string; password: string; displayName?: string; email?: string; role?: "admin" | "user"; emailVerified?: boolean }) =>
    request<{ user: UserRecord }>("POST", "/api/admin/users", d),
  adminUpdateUser: (id: string, d: { role?: "admin" | "user"; disabled?: boolean; displayName?: string; email?: string; password?: string; emailVerified?: boolean }) =>
    request<{ user: UserRecord }>("PATCH", `/api/admin/users/${enc(id)}`, d),
  adminDeleteUser: (id: string) => request<{ ok: boolean; deletedDevices: string[] }>("DELETE", `/api/admin/users/${enc(id)}`),
  adminUserDetail: (id: string, signal?: AbortSignal) => request<AdminUserDetail>("GET", `/api/admin/users/${enc(id)}/detail`, undefined, signal),
  adminAssignUserSubscription: (userId: string, d: AssignSubscriptionPayload) =>
    request<{ subscription: UserSubscriptionDetail }>("PUT", `/api/admin/users/${enc(userId)}/subscription`, d),
  adminRevokeUserSubscription: (userId: string, note?: string) =>
    request<{ subscription: UserSubscriptionDetail }>("DELETE", `/api/admin/users/${enc(userId)}/subscription`, note ? { note } : {}),
  adminRevokeUserSessions: (id: string) => request<{ ok: boolean; revoked: number; kickedActive: number }>("POST", `/api/admin/users/${enc(id)}/revoke-sessions`, {}),
  adminRevokeSingleUserSession: (userId: string, sessionId: string) => request<{ ok: boolean }>("DELETE", `/api/admin/users/${enc(userId)}/sessions/${enc(sessionId)}`),
  adminBatchUsers: (
    ids: string[],
    action: BatchUsersAction,
    extra?: { planId?: string; durationDays?: number | null; expiresAt?: number | null; permanent?: boolean; note?: string },
  ) => request<BatchUsersResult>("POST", "/api/admin/users/batch", { ids, action, ...(extra ?? {}) }),
  adminListInvites: (signal?: AbortSignal) => request<{ invites: InviteCodeView[] }>("GET", "/api/admin/invites", undefined, signal),
  adminCreateInvite: (d: { maxUses?: number; expiresInSecs?: number; note?: string; planId?: string; planDurationDays?: number | null }) =>
    request<{ invite: InviteCodeView }>("POST", "/api/admin/invites", d),
  adminDeleteInvite: (code: string) => request<{ ok: boolean }>("DELETE", `/api/admin/invites/${enc(code)}`),
  adminListDevices: (params?: AdminDevicesQuery, signal?: AbortSignal) =>
    request<{ boundDevices: AdminBoundDeviceView[]; boundTotal: number; onlineHosts: OnlineHostSnapshot[]; onlineTotal: number }>("GET", `/api/admin/devices${q(params)}`, undefined, signal),
  adminUnbindDevice: (id: string) => request<{ ok: boolean; ownerUserId: string; code: number }>("DELETE", `/api/admin/devices/${enc(id)}`),
  adminBatchUnbindDevices: (ids: string[]) => request<{ ok: boolean; unbound: number; skipped: number }>("POST", "/api/admin/devices/batch-unbind", { ids }),
  adminHostDetail: (code: number | string, signal?: AbortSignal) => request<AdminHostDetail>("GET", `/api/admin/hosts/${enc(String(code))}/detail`, undefined, signal),
  adminKickHostSessions: (code: number | string) => request<{ ok: boolean; kicked: number }>("POST", `/api/admin/hosts/${enc(String(code))}/kick-sessions`, {}),
  adminDisconnectHost: (code: number | string) => request<{ ok: boolean }>("POST", `/api/admin/hosts/${enc(String(code))}/disconnect`, {}),
  adminListSessions: (params?: AdminSessionsQuery, signal?: AbortSignal) => request<{ sessions: ActiveSessionSnapshot[] }>("GET", `/api/admin/sessions${q(params)}`, undefined, signal),
  adminSessionDebug: (sessionId: string, signal?: AbortSignal) => request<SessionDebugResponse>("GET", `/api/admin/sessions/${enc(sessionId)}/debug`, undefined, signal),
  adminKickSession: (sessionId: string) => request<{ ok: boolean }>("DELETE", `/api/admin/sessions/${enc(sessionId)}`),
  adminBatchKickSessions: (sessionIds: string[]) => request<{ ok: boolean; kicked: number; skipped: number }>("POST", "/api/admin/sessions/batch-kick", { sessionIds }),
  adminGetSettings: (signal?: AbortSignal) => request<{ settings: MaskedSettings }>("GET", "/api/admin/settings", undefined, signal),
  adminUpdateSettings: (upd: SettingsUpdate) => request<{ settings: MaskedSettings }>("PUT", "/api/admin/settings", upd),
  adminTestSmtp: (d: { toEmail: string; smtp?: SmtpConfigUpdate; lang?: string }) => request<TestSmtpResponse>("POST", "/api/admin/settings/smtp/test", d),
  adminAuditLogs: (params?: AdminAuditLogsQuery, signal?: AbortSignal) => request<{ logs: AuditLogEntry[]; total: number }>("GET", `/api/admin/logs/audit${q(params)}`, undefined, signal),
  adminConnectionLogs: (params?: AdminConnectionLogsQuery, signal?: AbortSignal) => request<{ logs: ConnectionLogEntry[]; total: number }>("GET", `/api/admin/logs/connections${q(params)}`, undefined, signal),
  adminEmailLogs: (params?: AdminEmailLogsQuery, signal?: AbortSignal) => request<EmailLogsResponse>("GET", `/api/admin/logs/email${q(params)}`, undefined, signal),
  adminPurgeLogs: (d: { target: "audit" | "connections" | "email" | "all"; olderThanDays?: number }) => request<PurgeLogsResult>("POST", "/api/admin/logs/purge", d),
  adminStorageStats: (signal?: AbortSignal) => request<StorageStats>("GET", "/api/admin/storage-stats", undefined, signal),
  adminListNodes: (signal?: AbortSignal) => request<NodesListResponse>("GET", "/api/admin/nodes", undefined, signal),
  adminCreateNode: (d: CreateNodePayload) => request<CreateNodeResponse>("POST", "/api/admin/nodes", d),
  adminNodeDetail: (id: string, signal?: AbortSignal) => request<NodeDetailResponse>("GET", `/api/admin/nodes/${enc(id)}`, undefined, signal),
  adminUpdateNode: (id: string, d: UpdateNodePayload) => request<{ node: AdminRelayNode }>("PATCH", `/api/admin/nodes/${enc(id)}`, d),
  adminDrainNode: (id: string, draining: boolean) => request<{ node: AdminRelayNode }>("POST", `/api/admin/nodes/${enc(id)}/drain`, { draining }),
  adminResetNodeToken: (id: string) => request<CreateNodeResponse>("POST", `/api/admin/nodes/${enc(id)}/reset-token`, {}),
  adminDeleteNode: (id: string) => request<{ ok: boolean }>("DELETE", `/api/admin/nodes/${enc(id)}`),

  listMyTickets: (params: UserTicketsQuery = {}, signal?: AbortSignal) =>
    request<TicketListResponse>(
      "GET",
      `/api/tickets${buildQueryString(params as Record<string, string | number | undefined | null>)}`,
      undefined,
      signal,
    ),
  myTicketSummary: (signal?: AbortSignal) =>
    request<TicketUnreadSummary>("GET", "/api/tickets/summary", undefined, signal),
  createMyTicket: (d: CreateMyTicketPayload) =>
    request<{ ticket: TicketDetail }>("POST", "/api/tickets", d),
  getMyTicket: (id: string, signal?: AbortSignal) =>
    request<{ ticket: TicketDetail }>("GET", `/api/tickets/${enc(id)}`, undefined, signal),
  replyMyTicket: (id: string, d: ReplyMyTicketPayload) =>
    request<TicketReplyResponse>("POST", `/api/tickets/${enc(id)}/messages`, d),
  updateMyTicketStatus: (id: string, status: "resolved" | "open") =>
    request<{ ticket: TicketSummary }>("PATCH", `/api/tickets/${enc(id)}`, { status }),
  markMyTicketRead: (id: string) =>
    request<{ ok: boolean; unreadCount: number }>("POST", `/api/tickets/${enc(id)}/read`, {}),
  userTicketAttachmentUrl: (ticketId: string, attId: string) =>
    `/api/tickets/${enc(ticketId)}/attachments/${enc(attId)}`,

  adminListTickets: (params: AdminTicketsQuery = {}, signal?: AbortSignal) => {
    const qs = buildQueryString({
      status: params.status,
      category: params.category,
      priority: params.priority,
      unreadOnly: params.unreadOnly ? "1" : undefined,
      q: params.q,
      limit: params.limit,
      offset: params.offset,
    });
    return request<AdminTicketListResponse>("GET", `/api/admin/tickets${qs}`, undefined, signal);
  },
  adminTicketSummary: (signal?: AbortSignal) =>
    request<TicketStats>("GET", "/api/admin/tickets/summary", undefined, signal),
  adminGetTicket: (id: string, signal?: AbortSignal) =>
    request<{ ticket: AdminTicketDetail }>("GET", `/api/admin/tickets/${enc(id)}`, undefined, signal),
  adminReplyTicket: (id: string, d: AdminReplyTicketPayload) =>
    request<AdminTicketReplyResponse>("POST", `/api/admin/tickets/${enc(id)}/messages`, d),
  adminUpdateTicket: (id: string, d: AdminUpdateTicketPayload) =>
    request<{ ticket: AdminTicketSummary }>("PATCH", `/api/admin/tickets/${enc(id)}`, d),
  adminMarkTicketRead: (id: string) =>
    request<{ ok: boolean; stats: TicketStats }>("POST", `/api/admin/tickets/${enc(id)}/read`, {}),
  adminDeleteTicket: (id: string) =>
    request<{ ok: boolean; ticketNo: number }>("DELETE", `/api/admin/tickets/${enc(id)}`),
  adminTicketAttachmentUrl: (ticketId: string, attId: string) =>
    `/api/admin/tickets/${enc(ticketId)}/attachments/${enc(attId)}`,
};
