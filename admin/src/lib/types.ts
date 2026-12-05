export type RegistrationMode = "open" | "invite" | "admin_only";
export type OAuthProviderName = "google" | "github" | "wechat";
export type ServerMode = "full" | "control" | "relay";

export interface EmailStatus {
  configured: boolean;
  verifyOnRegister: boolean;
  verifyOnLogin: boolean;
  passwordResetEnabled: boolean;
}

export interface HealthInfo {
  ok: boolean;
  version: string;
  signalVersion: number;
  serverMode?: ServerMode;
  needsSetup: boolean;
  registrationMode: RegistrationMode;
  fileLimitBytes: number | null;
  guestFileLimitBytes: number | null;
  guestRelayKbps: number;
  publicApiUrl: string | null;
  oauth: {
    google: boolean;
    github: boolean;
    wechat: boolean;
  };
  email?: EmailStatus;
}

export interface UserRecord {
  id: string;
  username: string;
  displayName: string;
  email: string;
  emailVerified?: boolean;
  role: string;
  disabled: boolean;
  hasPassword: boolean;
  createdAt: number;
  updatedAt: number;
  lastLoginAt: number | null;
}

export interface AdminUserView extends UserRecord {
  deviceCount: number;
  oauthProviders: string[];
}

export interface UserSessionView {
  id: string;
  clientType: string;
  clientName: string;
  ip: string;
  createdAt: number;
  lastUsedAt: number;
  expiresAt: number;
  isCurrent: boolean;
}

export interface AuthSessionResponse {
  user: UserRecord;
  sessionToken: string;
  session: UserSessionView;
}

export interface OAuthIdentityView {
  id: string;
  provider: OAuthProviderName;
  providerUid: string;
  providerUsername: string;
  providerEmail: string;
  avatarUrl: string;
  createdAt: number;
}

export interface InviteCodeView {
  code: string;
  createdBy: string | null;
  createdByUsername: string | null;
  maxUses: number;
  usedCount: number;
  expiresAt: number | null;
  note: string;
  createdAt: number;
}

export interface OwnedDeviceView {
  id: string;
  userId: string;
  ownerUsername: string;
  groupId: string | null;
  code: number;
  hostname: string;
  os: string;
  alias: string;
  hostKey: string;
  prefs: Record<string, unknown>;
  preferredNodeId?: string | null;
  createdAt: number;
  lastSeenAt: number;
  online: boolean;
  activeSessions: number;
  liveName?: string | null;
  liveOs?: string | null;
}

export interface DeviceGroupRecord {
  id: string;
  name: string;
  sortOrder: number;
  createdAt: number;
}

export interface SavedDeviceRecord {
  id: string;
  groupId: string | null;
  code: number;
  alias: string;
  hostName: string;
  hostOs: string;
  hostKey: string;
  resumeToken: number[] | null;
  prefs: Record<string, unknown>;
  preferredNodeId?: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface DevicesResponse {
  ownedDevices: OwnedDeviceView[];
  savedDevices: SavedDeviceRecord[];
  groups: DeviceGroupRecord[];
}

export interface AdminBoundDeviceView {
  id: string;
  userId: string;
  ownerUsername: string;
  groupId: string | null;
  code: number;
  hostname: string;
  os: string;
  alias: string;
  hostKey: string;
  prefs: Record<string, unknown>;
  preferredNodeId?: string | null;
  createdAt: number;
  lastSeenAt: number;
  online: boolean;
  activeSessions: number;
}

export interface OnlineHostSnapshot {
  code: number;
  name: string;
  os: string;
  deviceId: string | null;
  userId: string | null;
  username: string | null;
  activeSessions: number;
}

export interface ActiveSessionSnapshot {
  sessionId: string;
  hostCode: number;
  hostDeviceId: string | null;
  hostUserId: string | null;
  hostName: string;
  controllerUserId: string | null;
  controllerUsername: string | null;
  controllerName: string;
  controllerIp: string;
  sameAccount: boolean;
  guestThrottled: boolean;
  relayNodeId?: string | null;
  relayNodeName?: string;
  pathMode: string;
  startedAt: number;
  durationSecs: number;
  relayBytes: number;
  fileBytes: number;
  currentBps: number;
}

export interface BandwidthPoint {
  ts: number;
  bytesPerSec: number;
}

export interface MaskedOAuthProviderConfig {
  enabled: boolean;
  clientId: string;
  hasClientSecret: boolean;
  clientSecretHint: string;
}

export type SmtpSecurity = "tls" | "starttls" | "none";

export interface MaskedSmtpConfig {
  enabled: boolean;
  host: string;
  port: number;
  security: SmtpSecurity;
  username: string;
  hasPassword: boolean;
  passwordHint: string;
  fromEmail: string;
  fromName: string;
}

export interface SmtpConfigUpdate {
  enabled: boolean;
  host: string;
  port: number;
  security: SmtpSecurity;
  username: string;
  password?: string;
  fromEmail: string;
  fromName: string;
}

export interface MaskedSettings {
  registrationMode: RegistrationMode;
  guestRelayKbps: number;
  fileLimitBytes: number | null;
  guestFileLimitBytes: number | null;
  publicApiUrl: string | null;
  auditLogRetentionDays: number;
  connectionLogRetentionDays: number;
  emailLogRetentionDays: number;
  emailVerifyRegister: boolean;
  emailVerifyLogin: boolean;
  smtp: MaskedSmtpConfig;
  oauthGoogle: MaskedOAuthProviderConfig;
  oauthGithub: MaskedOAuthProviderConfig;
  oauthWechat: MaskedOAuthProviderConfig;
}

export interface OAuthProviderUpdate {
  enabled: boolean;
  clientId: string;
  clientSecret?: string;
}

export interface SettingsUpdate {
  registrationMode?: RegistrationMode;
  guestRelayKbps?: number;
  fileLimitBytes?: number | null;
  guestFileLimitBytes?: number | null;
  publicApiUrl?: string | null;
  auditLogRetentionDays?: number;
  connectionLogRetentionDays?: number;
  emailLogRetentionDays?: number;
  emailVerifyRegister?: boolean;
  emailVerifyLogin?: boolean;
  smtp?: SmtpConfigUpdate;
  oauthGoogle?: OAuthProviderUpdate;
  oauthGithub?: OAuthProviderUpdate;
  oauthWechat?: OAuthProviderUpdate;
}

export interface OverviewTrendBucket {
  bucketTs: number;
  connections: number;
  accountConnections: number;
  guestConnections: number;
  relayBytes: number;
  fileBytes: number;
}

export interface OverviewCountItem {
  key: string;
  count: number;
}

export interface OverviewConnectionStats {
  hourly24h: OverviewTrendBucket[];
  daily7d: OverviewTrendBucket[];
  connections24h: number;
  connections7d: number;
  accountConnections7d: number;
  guestConnections7d: number;
  relayBytes7d: number;
  fileBytes7d: number;
  endReasons7d: OverviewCountItem[];
}

export interface OverviewSessionBreakdown {
  direct: number;
  relay: number;
  sameAccount: number;
  guestThrottled: number;
  authenticated: number;
  guest: number;
}

export interface OverviewOsItem {
  os: string;
  online: number;
  bound: number;
}

export interface OverviewNodeLoad {
  id: string;
  name: string;
  region: string;
  status: string;
  connected: boolean;
  draining: boolean;
  activeSessions: number;
  maxSessions: number;
  currentBps: number;
  maxBandwidthMbps: number;
  relayTotalBytes: number;
  fileTotalBytes: number;
}

export interface AdminOverview {
  uptimeSecs: number;
  certFingerprint: string;
  serverMode?: ServerMode;
  nodesSummary?: NodesSummary;
  stats: {
    hosts: number;
    sessions: number;
    starting: number;
    fixed: number;
    retired: number;
  };
  userCount: number;
  boundDeviceCount: number;
  onlineHostCount: number;
  activeSessionCount: number;
  relayTotalBytes: number;
  relayedFileBytes: number;
  bandwidthCurrentBps: number;
  bandwidthHistory: BandwidthPoint[];
  connectionStats?: OverviewConnectionStats;
  sessionBreakdown?: OverviewSessionBreakdown;
  osDistribution?: OverviewOsItem[];
  nodeLoads?: OverviewNodeLoad[];
  recentConnections?: ConnectionLogEntry[];
  storageStats?: StorageStats;
  settings: MaskedSettings;
}

export interface NodesSummary {
  total: number;
  online: number;
  draining: number;
  offline: number;
  totalBps: number;
  totalActiveSessions: number;
}

export interface AdminRelayNode {
  id: string;
  name: string;
  region: string;
  publicAddr: string;
  certFp: string;
  weight: number;
  maxBandwidthMbps: number;
  maxSessions: number;
  draining: boolean;
  disabled: boolean;
  status: string;
  version: string;
  lastHeartbeatAt: number | null;
  createdAt: number;
  activeSessions: number;
  currentBps: number;
  relayTotalBytes: number;
  fileTotalBytes: number;
  connected: boolean;
}

export interface NodesListResponse {
  serverMode: ServerMode;
  controlUrl: string | null;
  controlCertFp: string;
  nodes: AdminRelayNode[];
  summary: NodesSummary;
}

export interface CreateNodePayload {
  name: string;
  region?: string;
  publicAddr?: string;
  weight?: number;
  maxBandwidthMbps?: number;
  maxSessions?: number;
}

export interface UpdateNodePayload {
  name?: string;
  region?: string;
  publicAddr?: string;
  weight?: number;
  maxBandwidthMbps?: number;
  maxSessions?: number;
  draining?: boolean;
  disabled?: boolean;
}

export interface CreateNodeResponse {
  node: AdminRelayNode;
  nodeToken: string;
  controlUrl: string | null;
  controlCertFp: string;
}

export interface NodeDetailResponse {
  node: AdminRelayNode;
  activeSessions: ActiveSessionSnapshot[];
}

export interface AuditLogEntry {
  id: number;
  createdAt: number;
  actorUserId: string | null;
  actorUsername: string;
  action: string;
  target: string;
  ip: string;
  detail: string;
}

export interface ConnectionLogEntry {
  id: number;
  sessionId: string;
  hostCode: number;
  hostDeviceId: string | null;
  hostUserId: string | null;
  hostName: string;
  controllerUserId: string | null;
  controllerName: string;
  controllerIp: string;
  sameAccount: boolean;
  guestThrottled: boolean;
  relayNodeId?: string | null;
  relayNodeName?: string;
  startedAt: number;
  endedAt: number | null;
  relayBytes: number;
  fileBytes: number;
  endReason: string | null;
}

export type OwnedDeviceRecord = Omit<AdminBoundDeviceView, "online" | "activeSessions">;

export type BatchUsersAction = "disable" | "enable" | "revoke_sessions";

export interface BatchUsersResult {
  affected: number;
  skipped: number;
}

export interface AdminUserDetail {
  user: AdminUserView;
  boundDevices: AdminBoundDeviceView[];
  sessions: UserSessionView[];
  oauthIdentities: OAuthIdentityView[];
  recentConnections: ConnectionLogEntry[];
  recentAudits: AuditLogEntry[];
}

export interface AdminHostDetail {
  onlineHost: OnlineHostSnapshot | null;
  boundDevice: OwnedDeviceRecord | null;
  activeSessions: ActiveSessionSnapshot[];
  recentConnections: ConnectionLogEntry[];
}

export interface PurgeLogsResult {
  deletedAudit: number;
  deletedConnections: number;
  deletedEmail?: number;
}

export interface StorageStats {
  dbBytes: number;
  walBytes: number;
  auditLogCount: number;
  connectionLogCount: number;
  emailLogCount?: number;
}

export interface AdminUsersQuery {
  q?: string;
  role?: string;
  status?: string;
  limit?: number;
  offset?: number;
}

export interface AdminDevicesQuery {
  tab?: "bound" | "online";
  q?: string;
  status?: string;
  os?: string;
  ownerType?: string;
  limit?: number;
  offset?: number;
}

export interface AdminSessionsQuery {
  q?: string;
  pathMode?: string;
  throttled?: string;
  nodeId?: string;
  sort?: string;
}

export interface AdminAuditLogsQuery {
  q?: string;
  actor?: string;
  action?: string;
  ip?: string;
  fromTs?: number;
  toTs?: number;
  limit?: number;
  offset?: number;
}

export interface AdminConnectionLogsQuery {
  q?: string;
  user?: string;
  hostCode?: string | number;
  ip?: string;
  nodeId?: string;
  endReason?: string;
  fromTs?: number;
  toTs?: number;
  limit?: number;
  offset?: number;
}

export interface LoginChallengeResponse {
  requiresEmailVerification: true;
  challengeToken: string;
  maskedEmail: string;
  needsEmailBinding: boolean;
  expiresInSecs: number;
  cooldownSecs: number;
}

export type LoginResponse = AuthSessionResponse | LoginChallengeResponse;

export function isLoginChallenge(
  resp: LoginResponse,
): resp is LoginChallengeResponse {
  return (
    "requiresEmailVerification" in resp &&
    resp.requiresEmailVerification === true
  );
}

export type EmailPurpose =
  | "register"
  | "login"
  | "reset_password"
  | "verify_email"
  | "test";

export interface EmailLogEntry {
  id: number;
  createdAt: number;
  purpose: EmailPurpose | string;
  toEmail: string;
  fromEmail: string;
  subject: string;
  status: "sent" | "failed" | string;
  errorMessage: string;
  userId: string | null;
  username: string;
  ip: string;
  smtpHost: string;
  durationMs: number;
}

export interface EmailLogSummary {
  totalSent: number;
  totalFailed: number;
}

export interface EmailLogsResponse {
  logs: EmailLogEntry[];
  total: number;
  summary: EmailLogSummary;
}

export interface AdminEmailLogsQuery {
  q?: string;
  toEmail?: string;
  purpose?: string;
  status?: string;
  fromTs?: number;
  toTs?: number;
  limit?: number;
  offset?: number;
}

export interface SendEmailCodeResponse {
  ok: boolean;
  expiresInSecs: number;
  cooldownSecs: number;
}

export interface TestSmtpResponse {
  ok: boolean;
  log?: EmailLogEntry;
  error?: string;
  message?: string;
}
