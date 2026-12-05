import type {
  ActiveSessionSnapshot,
  AdminAuditLogsQuery,
  AdminBoundDeviceView,
  AdminConnectionLogsQuery,
  AdminDevicesQuery,
  AdminEmailLogsQuery,
  AdminHostDetail,
  AdminOverview,
  AdminRelayNode,
  AdminSessionsQuery,
  AdminUserDetail,
  AdminUsersQuery,
  AdminUserView,
  AuditLogEntry,
  AuthSessionResponse,
  BatchUsersAction,
  BatchUsersResult,
  ConnectionLogEntry,
  CreateNodePayload,
  CreateNodeResponse,
  DeviceGroupRecord,
  DevicesResponse,
  EmailLogsResponse,
  HealthInfo,
  InviteCodeView,
  LoginResponse,
  MaskedSettings,
  NodeDetailResponse,
  NodesListResponse,
  OAuthIdentityView,
  OAuthProviderName,
  OnlineHostSnapshot,
  OwnedDeviceView,
  PurgeLogsResult,
  SavedDeviceRecord,
  SendEmailCodeResponse,
  SettingsUpdate,
  SmtpConfigUpdate,
  StorageStats,
  TestSmtpResponse,
  UpdateNodePayload,
  UserRecord,
  UserSessionView,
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

export function isMutationMethod(method: string): boolean {
  const upper = method.toUpperCase();
  return upper === "POST" || upper === "PUT" || upper === "PATCH" || upper === "DELETE";
}

export function buildRequestHeaders(
  method: string,
  hasBody: boolean,
): Record<string, string> {
  const headers: Record<string, string> = {};
  if (hasBody) {
    headers["Content-Type"] = "application/json";
  }
  if (isMutationMethod(method)) {
    headers["X-Requested-With"] = "AirhandAdmin";
  }
  return headers;
}

export function buildQueryString(
  params: Record<string, string | number | undefined | null>,
): string {
  const qs = new URLSearchParams();
  for (const [key, val] of Object.entries(params)) {
    if (val === undefined || val === null) continue;
    if (typeof val === "string") {
      const trimmed = val.trim();
      if (!trimmed) continue;
      qs.set(key, trimmed);
    } else if (Number.isFinite(val)) {
      qs.set(key, String(val));
    }
  }
  const str = qs.toString();
  return str ? `?${str}` : "";
}

export function adminExportLogsUrl(
  kind: "audit" | "connections" | "email",
  params: AdminAuditLogsQuery | AdminConnectionLogsQuery | AdminEmailLogsQuery,
  format: "csv" | "json",
): string {
  const base =
    kind === "audit"
      ? "/api/admin/logs/audit/export"
      : kind === "connections"
        ? "/api/admin/logs/connections/export"
        : "/api/admin/logs/email/export";
  const qs = buildQueryString({
    ...(params as Record<string, string | number | undefined | null>),
    limit: undefined,
    offset: undefined,
    format,
  });
  return `${base}${qs}`;
}

export async function downloadFile(url: string, fallbackFilename: string): Promise<void> {
  const resp = await fetch(url, { credentials: "same-origin" });
  if (!resp.ok) {
    const text = await resp.text();
    let obj: { error?: unknown; message?: unknown } = {};
    if (text) {
      try {
        const parsed = JSON.parse(text);
        if (parsed && typeof parsed === "object") {
          obj = parsed as { error?: unknown; message?: unknown };
        }
      } catch {
        // ignore JSON parse failure
      }
    }
    const code = typeof obj.error === "string" ? obj.error : `http_${resp.status}`;
    const message =
      typeof obj.message === "string" ? obj.message : resp.statusText || "Request failed";
    throw new ApiRequestError(resp.status, code, message);
  }
  const blob = await resp.blob();
  const disp = resp.headers.get("content-disposition") || "";
  const match = disp.match(/filename="?([^";]+)"?/i);
  const filename = match?.[1] || fallbackFilename;
  const href = URL.createObjectURL(blob);
  try {
    const a = document.createElement("a");
    a.href = href;
    a.download = filename;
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
  let payload: unknown = null;
  if (text) {
    try {
      payload = JSON.parse(text);
    } catch {
      payload = null;
    }
  }

  if (!resp.ok) {
    const obj = (payload && typeof payload === "object" ? payload : {}) as {
      error?: unknown;
      message?: unknown;
    };
    const code = typeof obj.error === "string" ? obj.error : `http_${resp.status}`;
    const message =
      typeof obj.message === "string" ? obj.message : resp.statusText || "Request failed";
    throw new ApiRequestError(resp.status, code, message);
  }

  return (payload ?? {}) as T;
}

export function oauthStartUrl(
  provider: OAuthProviderName,
  opts?: {
    mode?: "login" | "link";
    ticketId?: string | null;
    inviteCode?: string | null;
    redirect?: string | null;
  },
): string {
  const params = new URLSearchParams();
  if (opts?.mode) params.set("mode", opts.mode);
  if (opts?.ticketId) params.set("ticketId", opts.ticketId);
  if (opts?.inviteCode) params.set("inviteCode", opts.inviteCode);
  if (opts?.redirect) params.set("redirect", opts.redirect);
  const qs = params.toString();
  return `/api/auth/oauth/${provider}/start${qs ? `?${qs}` : ""}`;
}

export const api = {
  // Public & Auth
  health: () => request<HealthInfo>("GET", "/api/health"),
  setupStatus: () => request<{ needsSetup: boolean }>("GET", "/api/setup/status"),
  completeSetup: (data: { username: string; password: string; displayName?: string }) =>
    request<AuthSessionResponse>("POST", "/api/setup", data),
  register: (data: {
    username: string;
    password: string;
    displayName?: string;
    inviteCode?: string;
    email?: string;
    emailCode?: string;
    ticketId?: string;
  }) => request<AuthSessionResponse>("POST", "/api/auth/register", data),
  login: (data: { username: string; password: string; ticketId?: string; lang?: string }) =>
    request<LoginResponse>("POST", "/api/auth/login", data),
  sendEmailCode: (data: {
    purpose: "register" | "login" | "reset_password";
    email?: string;
    challengeToken?: string;
    lang?: string;
  }) => request<SendEmailCodeResponse>("POST", "/api/auth/email/send-code", data),
  verifyLoginEmail: (data: { challengeToken: string; code: string; email?: string }) =>
    request<AuthSessionResponse>("POST", "/api/auth/login/verify", data),
  confirmPasswordReset: (data: { email: string; code: string; newPassword: string }) =>
    request<{ ok: boolean }>("POST", "/api/auth/password-reset/confirm", data),
  logout: () => request<{ ok: boolean }>("POST", "/api/auth/logout"),
  me: () => request<{ user: UserRecord }>("GET", "/api/auth/me"),
  approveTicket: (ticketId: string, clientName?: string) =>
    request<{ ok: boolean }>(
      "POST",
      `/api/auth/ticket/${encodeURIComponent(ticketId)}/approve`,
      clientName ? { clientName } : {},
    ),

  // Personal Account Portal
  updateProfile: (data: { displayName?: string; email?: string }) =>
    request<{ user: UserRecord }>("PATCH", "/api/account/profile", data),
  accountSendEmailCode: (data: { email?: string; lang?: string }) =>
    request<SendEmailCodeResponse>("POST", "/api/account/email/send-code", data),
  accountVerifyEmail: (data: { email?: string; code: string }) =>
    request<{ user: UserRecord }>("POST", "/api/account/email/verify", data),
  changePassword: (data: { currentPassword?: string; newPassword: string }) =>
    request<{ ok: boolean }>("POST", "/api/account/password", data),
  listOAuth: () => request<{ identities: OAuthIdentityView[] }>("GET", "/api/account/oauth"),
  unlinkOAuth: (provider: OAuthProviderName) =>
    request<{ ok: boolean }>("DELETE", `/api/account/oauth/${provider}`),
  listSessions: () => request<{ sessions: UserSessionView[] }>("GET", "/api/account/sessions"),
  revokeSession: (id: string) =>
    request<{ ok: boolean }>("DELETE", `/api/account/sessions/${encodeURIComponent(id)}`),
  listUserConnections: (limit = 50, offset = 0) =>
    request<{ logs: ConnectionLogEntry[] }>(
      "GET",
      `/api/account/connections?limit=${limit}&offset=${offset}`,
    ),

  // Personal Devices & Groups
  listDevices: () => request<DevicesResponse>("GET", "/api/devices"),
  updateOwnedDevice: (
    id: string,
    data: { alias?: string; groupId?: string | null; prefs?: Record<string, unknown> },
  ) =>
    request<{ device: OwnedDeviceView }>(
      "PATCH",
      `/api/devices/owned/${encodeURIComponent(id)}`,
      data,
    ),
  unbindOwnedDevice: (id: string) =>
    request<{ ok: boolean; code: number }>(
      "DELETE",
      `/api/devices/owned/${encodeURIComponent(id)}`,
    ),
  updateSavedDevice: (
    id: string,
    data: { alias?: string; groupId?: string | null; prefs?: Record<string, unknown> },
  ) =>
    request<{ device: SavedDeviceRecord }>(
      "PATCH",
      `/api/devices/saved/${encodeURIComponent(id)}`,
      data,
    ),
  deleteSavedDevice: (id: string) =>
    request<{ ok: boolean }>("DELETE", `/api/devices/saved/${encodeURIComponent(id)}`),
  createGroup: (data: { name: string; sortOrder?: number }) =>
    request<{ group: DeviceGroupRecord }>("POST", "/api/devices/groups", data),
  updateGroup: (id: string, data: { name?: string; sortOrder?: number }) =>
    request<{ group: DeviceGroupRecord }>(
      "PATCH",
      `/api/devices/groups/${encodeURIComponent(id)}`,
      data,
    ),
  deleteGroup: (id: string) =>
    request<{ ok: boolean }>("DELETE", `/api/devices/groups/${encodeURIComponent(id)}`),

  // Admin Console
  adminOverview: () => request<AdminOverview>("GET", "/api/admin/overview"),
  adminListUsers: (params?: string | AdminUsersQuery) => {
    const query: AdminUsersQuery = typeof params === "string" ? { q: params } : (params ?? {});
    return request<{ users: AdminUserView[]; total: number }>(
      "GET",
      `/api/admin/users${buildQueryString(query as Record<string, string | number | undefined | null>)}`,
    );
  },
  adminCreateUser: (data: {
    username: string;
    password: string;
    displayName?: string;
    email?: string;
    role?: "admin" | "user";
    emailVerified?: boolean;
  }) => request<{ user: UserRecord }>("POST", "/api/admin/users", data),
  adminUpdateUser: (
    id: string,
    data: {
      role?: "admin" | "user";
      disabled?: boolean;
      displayName?: string;
      email?: string;
      password?: string;
      emailVerified?: boolean;
    },
  ) => request<{ user: UserRecord }>("PATCH", `/api/admin/users/${encodeURIComponent(id)}`, data),
  adminDeleteUser: (id: string) =>
    request<{ ok: boolean; deletedDevices: string[] }>(
      "DELETE",
      `/api/admin/users/${encodeURIComponent(id)}`,
    ),
  adminUserDetail: (id: string) =>
    request<AdminUserDetail>("GET", `/api/admin/users/${encodeURIComponent(id)}/detail`),
  adminRevokeUserSessions: (id: string) =>
    request<{ ok: boolean; revoked: number; kickedActive: number }>(
      "POST",
      `/api/admin/users/${encodeURIComponent(id)}/revoke-sessions`,
      {},
    ),
  adminRevokeSingleUserSession: (userId: string, sessionId: string) =>
    request<{ ok: boolean }>(
      "DELETE",
      `/api/admin/users/${encodeURIComponent(userId)}/sessions/${encodeURIComponent(sessionId)}`,
    ),
  adminBatchUsers: (ids: string[], action: BatchUsersAction) =>
    request<BatchUsersResult>("POST", "/api/admin/users/batch", { ids, action }),
  adminListInvites: () => request<{ invites: InviteCodeView[] }>("GET", "/api/admin/invites"),
  adminCreateInvite: (data: { maxUses?: number; expiresInSecs?: number; note?: string }) =>
    request<{ invite: InviteCodeView }>("POST", "/api/admin/invites", data),
  adminDeleteInvite: (code: string) =>
    request<{ ok: boolean }>("DELETE", `/api/admin/invites/${encodeURIComponent(code)}`),
  adminListDevices: (params?: AdminDevicesQuery) =>
    request<{
      boundDevices: AdminBoundDeviceView[];
      boundTotal: number;
      onlineHosts: OnlineHostSnapshot[];
      onlineTotal: number;
    }>(
      "GET",
      `/api/admin/devices${buildQueryString((params ?? {}) as Record<string, string | number | undefined | null>)}`,
    ),
  adminUnbindDevice: (id: string) =>
    request<{ ok: boolean; ownerUserId: string; code: number }>(
      "DELETE",
      `/api/admin/devices/${encodeURIComponent(id)}`,
    ),
  adminBatchUnbindDevices: (ids: string[]) =>
    request<{ ok: boolean; unbound: number; skipped: number }>(
      "POST",
      "/api/admin/devices/batch-unbind",
      { ids },
    ),
  adminHostDetail: (code: number | string) =>
    request<AdminHostDetail>("GET", `/api/admin/hosts/${encodeURIComponent(String(code))}/detail`),
  adminKickHostSessions: (code: number | string) =>
    request<{ ok: boolean; kicked: number }>(
      "POST",
      `/api/admin/hosts/${encodeURIComponent(String(code))}/kick-sessions`,
      {},
    ),
  adminDisconnectHost: (code: number | string) =>
    request<{ ok: boolean }>(
      "POST",
      `/api/admin/hosts/${encodeURIComponent(String(code))}/disconnect`,
      {},
    ),
  adminListSessions: (params?: AdminSessionsQuery) =>
    request<{ sessions: ActiveSessionSnapshot[] }>(
      "GET",
      `/api/admin/sessions${buildQueryString((params ?? {}) as Record<string, string | number | undefined | null>)}`,
    ),
  adminKickSession: (sessionId: string) =>
    request<{ ok: boolean }>("DELETE", `/api/admin/sessions/${encodeURIComponent(sessionId)}`),
  adminBatchKickSessions: (sessionIds: string[]) =>
    request<{ ok: boolean; kicked: number; skipped: number }>(
      "POST",
      "/api/admin/sessions/batch-kick",
      { sessionIds },
    ),
  adminGetSettings: () => request<{ settings: MaskedSettings }>("GET", "/api/admin/settings"),
  adminUpdateSettings: (upd: SettingsUpdate) =>
    request<{ settings: MaskedSettings }>("PUT", "/api/admin/settings", upd),
  adminTestSmtp: (data: { toEmail: string; smtp?: SmtpConfigUpdate; lang?: string }) =>
    request<TestSmtpResponse>("POST", "/api/admin/settings/smtp/test", data),
  adminAuditLogs: (params?: AdminAuditLogsQuery) =>
    request<{ logs: AuditLogEntry[]; total: number }>(
      "GET",
      `/api/admin/logs/audit${buildQueryString((params ?? {}) as Record<string, string | number | undefined | null>)}`,
    ),
  adminConnectionLogs: (params?: AdminConnectionLogsQuery) =>
    request<{ logs: ConnectionLogEntry[]; total: number }>(
      "GET",
      `/api/admin/logs/connections${buildQueryString((params ?? {}) as Record<string, string | number | undefined | null>)}`,
    ),
  adminEmailLogs: (params?: AdminEmailLogsQuery) =>
    request<EmailLogsResponse>(
      "GET",
      `/api/admin/logs/email${buildQueryString((params ?? {}) as Record<string, string | number | undefined | null>)}`,
    ),
  adminPurgeLogs: (data: {
    target: "audit" | "connections" | "email" | "all";
    olderThanDays?: number;
  }) => request<PurgeLogsResult>("POST", "/api/admin/logs/purge", data),
  adminStorageStats: () => request<StorageStats>("GET", "/api/admin/storage-stats"),
  adminListNodes: () => request<NodesListResponse>("GET", "/api/admin/nodes"),
  adminCreateNode: (data: CreateNodePayload) =>
    request<CreateNodeResponse>("POST", "/api/admin/nodes", data),
  adminNodeDetail: (id: string) =>
    request<NodeDetailResponse>("GET", `/api/admin/nodes/${encodeURIComponent(id)}`),
  adminUpdateNode: (id: string, data: UpdateNodePayload) =>
    request<{ node: AdminRelayNode }>(
      "PATCH",
      `/api/admin/nodes/${encodeURIComponent(id)}`,
      data,
    ),
  adminDrainNode: (id: string, draining: boolean) =>
    request<{ node: AdminRelayNode }>(
      "POST",
      `/api/admin/nodes/${encodeURIComponent(id)}/drain`,
      { draining },
    ),
  adminResetNodeToken: (id: string) =>
    request<CreateNodeResponse>(
      "POST",
      `/api/admin/nodes/${encodeURIComponent(id)}/reset-token`,
      {},
    ),
  adminDeleteNode: (id: string) =>
    request<{ ok: boolean }>("DELETE", `/api/admin/nodes/${encodeURIComponent(id)}`),
};
