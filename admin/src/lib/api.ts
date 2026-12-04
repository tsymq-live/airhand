import type {
  ActiveSessionSnapshot,
  AdminBoundDeviceView,
  AdminOverview,
  AdminUserView,
  AuditLogEntry,
  AuthSessionResponse,
  ConnectionLogEntry,
  DeviceGroupRecord,
  DevicesResponse,
  HealthInfo,
  InviteCodeView,
  MaskedSettings,
  OAuthIdentityView,
  OAuthProviderName,
  OnlineHostSnapshot,
  OwnedDeviceView,
  SavedDeviceRecord,
  SettingsUpdate,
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
    ticketId?: string;
  }) => request<AuthSessionResponse>("POST", "/api/auth/register", data),
  login: (data: { username: string; password: string; ticketId?: string }) =>
    request<AuthSessionResponse>("POST", "/api/auth/login", data),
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
  adminListUsers: (q?: string) =>
    request<{ users: AdminUserView[] }>(
      "GET",
      `/api/admin/users${q?.trim() ? `?q=${encodeURIComponent(q.trim())}` : ""}`,
    ),
  adminCreateUser: (data: {
    username: string;
    password: string;
    displayName?: string;
    email?: string;
    role?: "admin" | "user";
  }) => request<{ user: UserRecord }>("POST", "/api/admin/users", data),
  adminUpdateUser: (
    id: string,
    data: {
      role?: "admin" | "user";
      disabled?: boolean;
      displayName?: string;
      email?: string;
      password?: string;
    },
  ) => request<{ user: UserRecord }>("PATCH", `/api/admin/users/${encodeURIComponent(id)}`, data),
  adminDeleteUser: (id: string) =>
    request<{ ok: boolean; deletedDevices: string[] }>(
      "DELETE",
      `/api/admin/users/${encodeURIComponent(id)}`,
    ),
  adminListInvites: () => request<{ invites: InviteCodeView[] }>("GET", "/api/admin/invites"),
  adminCreateInvite: (data: { maxUses?: number; expiresInSecs?: number; note?: string }) =>
    request<{ invite: InviteCodeView }>("POST", "/api/admin/invites", data),
  adminDeleteInvite: (code: string) =>
    request<{ ok: boolean }>("DELETE", `/api/admin/invites/${encodeURIComponent(code)}`),
  adminListDevices: () =>
    request<{ boundDevices: AdminBoundDeviceView[]; onlineHosts: OnlineHostSnapshot[] }>(
      "GET",
      "/api/admin/devices",
    ),
  adminUnbindDevice: (id: string) =>
    request<{ ok: boolean; ownerUserId: string; code: number }>(
      "DELETE",
      `/api/admin/devices/${encodeURIComponent(id)}`,
    ),
  adminListSessions: () =>
    request<{ sessions: ActiveSessionSnapshot[] }>("GET", "/api/admin/sessions"),
  adminKickSession: (sessionId: string) =>
    request<{ ok: boolean }>("DELETE", `/api/admin/sessions/${encodeURIComponent(sessionId)}`),
  adminGetSettings: () => request<{ settings: MaskedSettings }>("GET", "/api/admin/settings"),
  adminUpdateSettings: (upd: SettingsUpdate) =>
    request<{ settings: MaskedSettings }>("PUT", "/api/admin/settings", upd),
  adminAuditLogs: (limit = 50, offset = 0) =>
    request<{ logs: AuditLogEntry[] }>(
      "GET",
      `/api/admin/audit-logs?limit=${limit}&offset=${offset}`,
    ),
  adminConnectionLogs: (limit = 50, offset = 0) =>
    request<{ logs: ConnectionLogEntry[] }>(
      "GET",
      `/api/admin/connection-logs?limit=${limit}&offset=${offset}`,
    ),
};
