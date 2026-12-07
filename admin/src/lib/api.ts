import type {
  ActiveSessionSnapshot, AdminAuditLogsQuery, AdminBoundDeviceView, AdminConnectionLogsQuery,
  AdminDevicesQuery, AdminEmailLogsQuery, AdminHostDetail, AdminOverview, AdminRelayNode,
  AdminSessionsQuery, AdminUserDetail, AdminUsersQuery, AdminUserView, AuditLogEntry,
  AuthSessionResponse, BatchUsersAction, BatchUsersResult, ConnectionLogEntry, CreateNodePayload,
  CreateNodeResponse, DeviceGroupRecord, DevicesResponse, EmailLogsResponse, HealthInfo,
  InviteCodeView, LatestReleaseInfo, LoginResponse, MaskedSettings, NodeDetailResponse, NodesListResponse,
  OAuthIdentityView, OAuthProviderName, OnlineHostSnapshot, OwnedDeviceView, PurgeLogsResult,
  SavedDeviceRecord, SendEmailCodeResponse, SessionDebugResponse, SettingsUpdate, SmtpConfigUpdate, StorageStats,
  TestSmtpResponse, UpdateNodePayload, UserRecord, UserSessionView,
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
  if (!resp.ok) throwRespError(resp, await resp.text());
  const blob = await resp.blob();
  const match = (resp.headers.get("content-disposition") || "").match(/filename="?([^";]+)"?/i);
  const href = URL.createObjectURL(blob);
  try {
    const a = Object.assign(document.createElement("a"), { href, download: match?.[1] || fallbackFilename });
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
  } finally {
    URL.revokeObjectURL(href);
  }
}

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const hasBody = body !== undefined;
  const resp = await fetch(path, {
    method,
    credentials: "same-origin",
    headers: buildRequestHeaders(method, hasBody),
    body: hasBody ? JSON.stringify(body) : undefined,
  });
  const text = await resp.text();
  if (!resp.ok) throwRespError(resp, text);
  if (!text) return {} as T;
  try { return JSON.parse(text) as T; } catch { return {} as T; }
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
  health: () => request<HealthInfo>("GET", "/api/health"),
  latestRelease: () => request<LatestReleaseInfo>("GET", "/api/releases/latest"),
  setupStatus: () => request<{ needsSetup: boolean }>("GET", "/api/setup/status"),
  completeSetup: (d: { username: string; password: string; displayName?: string }) => request<AuthSessionResponse>("POST", "/api/setup", d),
  register: (d: { username: string; password: string; displayName?: string; inviteCode?: string; email?: string; emailCode?: string; ticketId?: string }) =>
    request<AuthSessionResponse>("POST", "/api/auth/register", d),
  login: (d: { username: string; password: string; ticketId?: string; lang?: string }) => request<LoginResponse>("POST", "/api/auth/login", d),
  sendEmailCode: (d: { purpose: "register" | "login" | "reset_password"; email?: string; challengeToken?: string; lang?: string }) =>
    request<SendEmailCodeResponse>("POST", "/api/auth/email/send-code", d),
  verifyLoginEmail: (d: { challengeToken: string; code: string; email?: string }) => request<AuthSessionResponse>("POST", "/api/auth/login/verify", d),
  confirmPasswordReset: (d: { email: string; code: string; newPassword: string }) => request<{ ok: boolean }>("POST", "/api/auth/password-reset/confirm", d),
  logout: () => request<{ ok: boolean }>("POST", "/api/auth/logout"),
  me: () => request<{ user: UserRecord }>("GET", "/api/auth/me"),
  approveTicket: (ticketId: string, clientName?: string) =>
    request<{ ok: boolean }>("POST", `/api/auth/ticket/${enc(ticketId)}/approve`, clientName ? { clientName } : {}),

  updateProfile: (d: { displayName?: string; email?: string }) => request<{ user: UserRecord }>("PATCH", "/api/account/profile", d),
  accountSendEmailCode: (d: { email?: string; lang?: string }) => request<SendEmailCodeResponse>("POST", "/api/account/email/send-code", d),
  accountVerifyEmail: (d: { email?: string; code: string }) => request<{ user: UserRecord }>("POST", "/api/account/email/verify", d),
  changePassword: (d: { currentPassword?: string; newPassword: string }) => request<{ ok: boolean }>("POST", "/api/account/password", d),
  listOAuth: () => request<{ identities: OAuthIdentityView[] }>("GET", "/api/account/oauth"),
  unlinkOAuth: (provider: OAuthProviderName) => request<{ ok: boolean }>("DELETE", `/api/account/oauth/${provider}`),
  listSessions: () => request<{ sessions: UserSessionView[] }>("GET", "/api/account/sessions"),
  revokeSession: (id: string) => request<{ ok: boolean }>("DELETE", `/api/account/sessions/${enc(id)}`),
  listUserConnections: (limit = 50, offset = 0) => request<{ logs: ConnectionLogEntry[] }>("GET", `/api/account/connections?limit=${limit}&offset=${offset}`),

  listDevices: () => request<DevicesResponse>("GET", "/api/devices"),
  updateOwnedDevice: (id: string, d: { alias?: string; groupId?: string | null; prefs?: Record<string, unknown> }) =>
    request<{ device: OwnedDeviceView }>("PATCH", `/api/devices/owned/${enc(id)}`, d),
  unbindOwnedDevice: (id: string) => request<{ ok: boolean; code: number }>("DELETE", `/api/devices/owned/${enc(id)}`),
  updateSavedDevice: (id: string, d: { alias?: string; groupId?: string | null; prefs?: Record<string, unknown> }) =>
    request<{ device: SavedDeviceRecord }>("PATCH", `/api/devices/saved/${enc(id)}`, d),
  deleteSavedDevice: (id: string) => request<{ ok: boolean }>("DELETE", `/api/devices/saved/${enc(id)}`),
  createGroup: (d: { name: string; sortOrder?: number }) => request<{ group: DeviceGroupRecord }>("POST", "/api/devices/groups", d),
  updateGroup: (id: string, d: { name?: string; sortOrder?: number }) => request<{ group: DeviceGroupRecord }>("PATCH", `/api/devices/groups/${enc(id)}`, d),
  deleteGroup: (id: string) => request<{ ok: boolean }>("DELETE", `/api/devices/groups/${enc(id)}`),

  adminOverview: () => request<AdminOverview>("GET", "/api/admin/overview"),
  adminListUsers: (params?: string | AdminUsersQuery) =>
    request<{ users: AdminUserView[]; total: number }>("GET", `/api/admin/users${q(typeof params === "string" ? { q: params } : params)}`),
  adminCreateUser: (d: { username: string; password: string; displayName?: string; email?: string; role?: "admin" | "user"; emailVerified?: boolean }) =>
    request<{ user: UserRecord }>("POST", "/api/admin/users", d),
  adminUpdateUser: (id: string, d: { role?: "admin" | "user"; disabled?: boolean; displayName?: string; email?: string; password?: string; emailVerified?: boolean }) =>
    request<{ user: UserRecord }>("PATCH", `/api/admin/users/${enc(id)}`, d),
  adminDeleteUser: (id: string) => request<{ ok: boolean; deletedDevices: string[] }>("DELETE", `/api/admin/users/${enc(id)}`),
  adminUserDetail: (id: string) => request<AdminUserDetail>("GET", `/api/admin/users/${enc(id)}/detail`),
  adminRevokeUserSessions: (id: string) => request<{ ok: boolean; revoked: number; kickedActive: number }>("POST", `/api/admin/users/${enc(id)}/revoke-sessions`, {}),
  adminRevokeSingleUserSession: (userId: string, sessionId: string) => request<{ ok: boolean }>("DELETE", `/api/admin/users/${enc(userId)}/sessions/${enc(sessionId)}`),
  adminBatchUsers: (ids: string[], action: BatchUsersAction) => request<BatchUsersResult>("POST", "/api/admin/users/batch", { ids, action }),
  adminListInvites: () => request<{ invites: InviteCodeView[] }>("GET", "/api/admin/invites"),
  adminCreateInvite: (d: { maxUses?: number; expiresInSecs?: number; note?: string }) => request<{ invite: InviteCodeView }>("POST", "/api/admin/invites", d),
  adminDeleteInvite: (code: string) => request<{ ok: boolean }>("DELETE", `/api/admin/invites/${enc(code)}`),
  adminListDevices: (params?: AdminDevicesQuery) =>
    request<{ boundDevices: AdminBoundDeviceView[]; boundTotal: number; onlineHosts: OnlineHostSnapshot[]; onlineTotal: number }>("GET", `/api/admin/devices${q(params)}`),
  adminUnbindDevice: (id: string) => request<{ ok: boolean; ownerUserId: string; code: number }>("DELETE", `/api/admin/devices/${enc(id)}`),
  adminBatchUnbindDevices: (ids: string[]) => request<{ ok: boolean; unbound: number; skipped: number }>("POST", "/api/admin/devices/batch-unbind", { ids }),
  adminHostDetail: (code: number | string) => request<AdminHostDetail>("GET", `/api/admin/hosts/${enc(String(code))}/detail`),
  adminKickHostSessions: (code: number | string) => request<{ ok: boolean; kicked: number }>("POST", `/api/admin/hosts/${enc(String(code))}/kick-sessions`, {}),
  adminDisconnectHost: (code: number | string) => request<{ ok: boolean }>("POST", `/api/admin/hosts/${enc(String(code))}/disconnect`, {}),
  adminListSessions: (params?: AdminSessionsQuery) => request<{ sessions: ActiveSessionSnapshot[] }>("GET", `/api/admin/sessions${q(params)}`),
  adminSessionDebug: (sessionId: string) => request<SessionDebugResponse>("GET", `/api/admin/sessions/${enc(sessionId)}/debug`),
  adminKickSession: (sessionId: string) => request<{ ok: boolean }>("DELETE", `/api/admin/sessions/${enc(sessionId)}`),
  adminBatchKickSessions: (sessionIds: string[]) => request<{ ok: boolean; kicked: number; skipped: number }>("POST", "/api/admin/sessions/batch-kick", { sessionIds }),
  adminGetSettings: () => request<{ settings: MaskedSettings }>("GET", "/api/admin/settings"),
  adminUpdateSettings: (upd: SettingsUpdate) => request<{ settings: MaskedSettings }>("PUT", "/api/admin/settings", upd),
  adminTestSmtp: (d: { toEmail: string; smtp?: SmtpConfigUpdate; lang?: string }) => request<TestSmtpResponse>("POST", "/api/admin/settings/smtp/test", d),
  adminAuditLogs: (params?: AdminAuditLogsQuery) => request<{ logs: AuditLogEntry[]; total: number }>("GET", `/api/admin/logs/audit${q(params)}`),
  adminConnectionLogs: (params?: AdminConnectionLogsQuery) => request<{ logs: ConnectionLogEntry[]; total: number }>("GET", `/api/admin/logs/connections${q(params)}`),
  adminEmailLogs: (params?: AdminEmailLogsQuery) => request<EmailLogsResponse>("GET", `/api/admin/logs/email${q(params)}`),
  adminPurgeLogs: (d: { target: "audit" | "connections" | "email" | "all"; olderThanDays?: number }) => request<PurgeLogsResult>("POST", "/api/admin/logs/purge", d),
  adminStorageStats: () => request<StorageStats>("GET", "/api/admin/storage-stats"),
  adminListNodes: () => request<NodesListResponse>("GET", "/api/admin/nodes"),
  adminCreateNode: (d: CreateNodePayload) => request<CreateNodeResponse>("POST", "/api/admin/nodes", d),
  adminNodeDetail: (id: string) => request<NodeDetailResponse>("GET", `/api/admin/nodes/${enc(id)}`),
  adminUpdateNode: (id: string, d: UpdateNodePayload) => request<{ node: AdminRelayNode }>("PATCH", `/api/admin/nodes/${enc(id)}`, d),
  adminDrainNode: (id: string, draining: boolean) => request<{ node: AdminRelayNode }>("POST", `/api/admin/nodes/${enc(id)}/drain`, { draining }),
  adminResetNodeToken: (id: string) => request<CreateNodeResponse>("POST", `/api/admin/nodes/${enc(id)}/reset-token`, {}),
  adminDeleteNode: (id: string) => request<{ ok: boolean }>("DELETE", `/api/admin/nodes/${enc(id)}`),
};
