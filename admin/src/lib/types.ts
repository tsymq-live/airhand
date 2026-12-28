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
  subscription?: UserSubscriptionBadge;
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
  planId?: string | null;
  planName?: string | null;
  planDurationDays?: number | null;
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
  hostIp?: string;
  controllerUserId: string | null;
  controllerUsername: string | null;
  controllerName: string;
  controllerIp: string;
  sameAccount: boolean;
  guestThrottled: boolean;
  throttleKbps?: number | null;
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
  alipay: MaskedAlipaySettings;
  oauthGoogle: MaskedOAuthProviderConfig;
  oauthGithub: MaskedOAuthProviderConfig;
  oauthWechat: MaskedOAuthProviderConfig;
}

export interface MaskedAlipaySettings {
  enabled: boolean;
  appId: string;
  hasAppPrivateKey: boolean;
  appPrivateKeyHint: string;
  hasAlipayPublicKey: boolean;
  alipayPublicKeyHint: string;
  sellerId: string;
  sellerEmail: string;
  notifyUrl: string;
}

export interface AlipaySettingsUpdate {
  enabled: boolean;
  appId: string;
  appPrivateKey?: string;
  alipayPublicKey?: string;
  sellerId: string;
  sellerEmail: string;
  notifyUrl: string;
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
  alipay?: AlipaySettingsUpdate;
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
  planDistribution?: OverviewPlanItem[];
  nodeLoads?: OverviewNodeLoad[];
  recentConnections?: ConnectionLogEntry[];
  storageStats?: StorageStats;
  ticketStats?: TicketStats;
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

export type BatchUsersAction = "disable" | "enable" | "revoke_sessions" | "assign_plan";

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
  subscription?: UserSubscriptionDetail;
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
  planId?: string;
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
  | "ticket_notify"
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

export interface NodeLatencyItem {
  nodeId: string;
  rttMs: number;
}

export interface QuicLinkStats {
  localAddr: string | null;
  remoteAddr: string | null;
  rttMs: number;
  minRttMs: number;
  cwndBytes: number;
  currentMtu: number;
  sentPackets: number;
  lostPackets: number;
  lostBytes: number;
  lossPct: number;
  congestionEvents: number;
  blackHolesDetected: number;
  udpTxDatagrams: number;
  udpTxBytes: number;
  udpRxDatagrams: number;
  udpRxBytes: number;
  dataBlocked: number;
  streamDataBlocked: number;
  streamsBlockedUni: number;
  resetStreams: number;
}

export interface HostStreamDebug {
  stream: number;
  display: number;
  codec: string | null;
  encoderName: string | null;
  hardware: boolean | null;
  width: number;
  height: number;
  targetFps: number;
  encodedFps: number;
  adaptive: boolean;
  targetBitrateKbps: number;
  appliedBitrateKbps: number;
  estimatedCapacityKbps: number | null;
  srttMs: number;
  minRttMs: number;
  queueDelayMs: number | null;
  inflightFrames: number;
  inflightBytes: number;
  windowBytes: number;
  ackStalled: boolean;
  recovering: boolean;
  activeFrameStreams: number;
  lastReportFrames: number;
  lastReportStalled: number;
  lossEstimatePct: number | null;
  captureWaitMs: number | null;
  captureWaitMaxMs: number | null;
  encodeMs: number | null;
  encodeMaxMs: number | null;
  flowWaitMs: number | null;
  flowWaitMaxMs: number | null;
  sendQueueMs: number | null;
  lastFrameBytes: number;
  avgFrameBytes: number;
}

export interface HostDirectDebug {
  enabled: boolean;
  state: string;
  round: number;
  failures: number;
  observedAddr: string | null;
  localCandidates: string[];
  peerCandidates: string[];
  mediaPath: string;
  selectorRelayRttMs: number | null;
  selectorDirectRttMs: number | null;
  directPeerAddr: string | null;
  directQuic: QuicLinkStats | null;
  natType?: string | null;
  portMappedAddr?: string | null;
  directMethod?: string | null;
  prflxDiscovered?: number;
  activeDirectKind?: string | null;
  altDirectPeerAddr?: string | null;
  altDirectKind?: string | null;
  altDirectQuic?: QuicLinkStats | null;
  selectorAltDirectRttMs?: number | null;
  selectorRelayScoreMs?: number | null;
  selectorDirectScoreMs?: number | null;
  selectorAltDirectScoreMs?: number | null;
}

export interface HostSessionDebug {
  hostname: string;
  os: string;
  version: string;
  platform: string;
  sessionKind: string;
  uptimeSecs: number;
  socks5Proxy: boolean;
  relayNodeId: string | null;
  relayQuic: QuicLinkStats | null;
  direct: HostDirectDebug;
  audioEnabled: boolean;
  micActive: boolean;
  awdlActive: boolean | null;
  streams: HostStreamDebug[];
  nodeLatencies: NodeLatencyItem[];
  tunDetected?: boolean | null;
  tunIface?: string | null;
  physicalUplink?: string | null;
  tunBypassStatus?: string | null;
  signalingPathKind?: string | null;
}

export interface ControllerStreamDebug {
  stream: number;
  heldFrames: number;
  heldBytes: number;
  reorderWaitAvgMs: number;
  reorderWaitMaxMs: number;
  lostReports: number;
  keyframeRequests: number;
  skippedFrames: number;
  stalledFrames: number;
  deliveredFrames: number;
}

export interface ControllerFrontendDebug {
  frontendKind: string | null;
  decodeMs: number | null;
  decodeMaxMs: number | null;
  decodeQueueSize: number | null;
  renderMs: number | null;
  enhanceLevel: string | null;
  wsRttMs: number | null;
  avSyncEnabled: boolean | null;
  avSyncVideoDelayMs: number | null;
  avSyncExtraAudioMs: number | null;
  avSyncSkewMs: number | null;
  audioEnabled: boolean | null;
  audioBufferedMs: number | null;
  audioTargetMs: number | null;
  audioUnderruns: number | null;
  audioSkips: number | null;
  reportedAgeMs: number | null;
}

export interface ControllerSessionDebug {
  name: string;
  os: string;
  version: string;
  uptimeSecs: number;
  socks5Proxy: boolean;
  mediaPath: string;
  observedAddr: string | null;
  localCandidates: string[];
  peerCandidates: string[];
  relayNodeId: string | null;
  relayQuic: QuicLinkStats | null;
  directConnected: boolean;
  directPeerAddr: string | null;
  directQuic: QuicLinkStats | null;
  natType?: string | null;
  portMappedAddr?: string | null;
  directMethod?: string | null;
  prflxDiscovered?: number;
  fps: number;
  kbps: number;
  appRttMs: number | null;
  appMinRttMs: number | null;
  appJitterMs: number | null;
  stallPct: number;
  width: number;
  height: number;
  totalFrames: number;
  skippedFrames: number;
  streams: ControllerStreamDebug[];
  frontend: ControllerFrontendDebug | null;
  nodeLatencies: NodeLatencyItem[];
  tunDetected?: boolean | null;
  tunIface?: string | null;
  physicalUplink?: string | null;
  tunBypassStatus?: string | null;
  signalingPathKind?: string | null;
  activeDirectKind?: string | null;
  altDirectPeerAddr?: string | null;
  altDirectKind?: string | null;
  altDirectQuic?: QuicLinkStats | null;
}

export interface RelaySessionDebug {
  nodeId: string;
  nodeName: string;
  region: string;
  publicAddr: string;
  isEdge: boolean;
  pathMode: string;
  durationSecs: number;
  relayBytes: number;
  fileBytes: number;
  currentBps: number;
  hostAddr: string | null;
  ctrlAddr: string | null;
  hostQuic: QuicLinkStats | null;
  ctrlQuic: QuicLinkStats | null;
  hostOpenFrameStreams: number;
  ctrlOpenFrameStreams: number;
  hostOpenFileStreams: number;
  ctrlOpenFileStreams: number;
  guestThrottled: boolean;
  throttleKbps: number | null;
  lastVideoAgoMs: number | null;
}

export interface SessionDebugMeta {
  sessionId: string;
  hostCode: number;
  hostName: string;
  hostOs: string;
  hostIp: string;
  hostDeviceId: string | null;
  hostUserId: string | null;
  controllerName: string;
  controllerUsername: string | null;
  controllerUserId: string | null;
  controllerIp: string;
  sameAccount: boolean;
  guestThrottled: boolean;
  throttleKbps: number | null;
  fileLimitBytes: number | null;
  pathMode: string;
  routedToEdge: boolean;
  centerActivated: boolean;
  relayNodeId: string | null;
  relayNodeName: string;
  startedAt: number;
  durationSecs: number;
  relayBytes: number;
  fileBytes: number;
  currentBps: number;
}

export interface EndpointSummary {
  hostPublicIp: string;
  hostSignalingRemote: string;
  hostSignalingLocal: string | null;
  hostObservedAddr: string | null;
  hostNatType?: string | null;
  hostPortMappedAddr?: string | null;
  hostDirectMethod?: string | null;
  hostLocalCandidates: string[];
  hostDirectPeerAddr: string | null;
  hostSocks5Proxy: boolean | null;
  controllerPublicIp: string;
  controllerSignalingRemote: string;
  controllerSignalingLocal: string | null;
  controllerObservedAddr: string | null;
  controllerNatType?: string | null;
  controllerPortMappedAddr?: string | null;
  controllerDirectMethod?: string | null;
  controllerLocalCandidates: string[];
  controllerDirectPeerAddr: string | null;
  controllerSocks5Proxy: boolean | null;
  relayNodeId: string | null;
  relayNodeName: string;
  relayRegion: string;
  relayPublicAddr: string | null;
  relayHostAddr: string | null;
  relayCtrlAddr: string | null;
  candidateNodeIds: string[];
  effectiveMediaPath: string;
}

export interface CenterSignalingDebug {
  hostQuic: QuicLinkStats;
  controllerQuic: QuicLinkStats;
  hostOpenFrameStreams: number;
  ctrlOpenFrameStreams: number;
  hostOpenFileStreams: number;
  ctrlOpenFileStreams: number;
  lastVideoAgoMs: number | null;
}

export interface RelayNodeMatrixEntry {
  nodeId: string;
  nodeName: string;
  region: string;
  publicAddr: string;
  hostRttMs: number | null;
  ctrlRttMs: number | null;
  combinedRttMs: number | null;
  selected: boolean;
}

export interface LatencyStage {
  id: string;
  label: string;
  avgMs: number | null;
  maxMs: number | null;
  sharePct: number;
  detail: string;
}

export interface LatencyBreakdown {
  stages: LatencyStage[];
  estimatedTotalMs: number | null;
  networkOneWayMs: number | null;
  directVsRelayDiffMs: number | null;
  bottleneckStage: string | null;
}

export interface DiagnosticFinding {
  severity: "critical" | "warning" | "info";
  code: string;
  title: string;
  detail: string;
  suggestion: string;
}

export interface SessionDebugResponse {
  collectedAt: number;
  collectedAtIso: string;
  collectionMs: number;
  session: SessionDebugMeta;
  endpoints: EndpointSummary;
  centerSignaling: CenterSignalingDebug;
  relay: RelaySessionDebug | null;
  relayError: string | null;
  host: HostSessionDebug | null;
  hostError: string | null;
  hostProbeMs: number | null;
  controller: ControllerSessionDebug | null;
  controllerError: string | null;
  controllerProbeMs: number | null;
  latencyMatrix: RelayNodeMatrixEntry[];
  breakdown: LatencyBreakdown;
  findings: DiagnosticFinding[];
  aiReport: string;
}

export interface ReleaseAssetInfo {
  name: string;
  size: number;
  downloadUrl: string;
}

export interface LatestReleaseInfo {
  repo: string;
  tagName: string | null;
  name: string | null;
  publishedAt: string | null;
  releaseUrl: string;
  fallbackUrl: string;
  assets: ReleaseAssetInfo[];
}

export type BillingPeriod = "free" | "monthly" | "quarterly" | "yearly" | "lifetime" | "custom_days";
export type FileLimitMode = "inherit" | "unlimited" | "disabled" | "custom";

export interface PlanFeatureItem {
  label: string;
  value: string;
  included: boolean;
}

export interface SubscriptionPlanRecord {
  id: string;
  slug: string;
  name: string;
  description: string;
  badge: string;
  priceCents: number;
  currency: string;
  billingPeriod: BillingPeriod;
  durationDays: number | null;
  maxOwnedDevices: number | null;
  maxRelayKbps: number | null;
  fileLimitMode: FileLimitMode;
  fileLimitBytes: number | null;
  maxConcurrentSessions: number | null;
  features: PlanFeatureItem[];
  sortOrder: number;
  enabled: boolean;
  isDefault: boolean;
  createdAt: number;
  updatedAt: number;
}

export interface PaymentOrderRecord {
  outTradeNo: string;
  userId: string;
  planId: string;
  planName: string;
  totalAmountCents: number;
  status: "pending" | "paid" | "closed" | "refunded";
  alipayTradeNo: string;
  createdAt: number;
  updatedAt: number;
  paidAt: number | null;
}

export interface AdminPlanView extends SubscriptionPlanRecord {
  activeSubscriberCount: number;
  effectiveUserCount: number;
}

export interface UserSubscriptionBadge {
  planId: string;
  planName: string;
  planBadge: string;
  status: string;
  expiresAt: number | null;
  isDefault: boolean;
  adminExempt: boolean;
}

export interface UserSubscriptionRecord {
  userId: string;
  planId: string;
  planName: string;
  status: string;
  startedAt: number;
  expiresAt: number | null;
  assignedBy: string | null;
  assignedByUsername: string | null;
  note: string;
  createdAt: number;
  updatedAt: number;
}

export interface SubscriptionEventEntry {
  id: number;
  createdAt: number;
  userId: string;
  planId: string | null;
  planName: string;
  action: string;
  previousPlanId: string | null;
  previousPlanName: string;
  expiresAt: number | null;
  actorUserId: string | null;
  actorUsername: string;
  note: string;
}

export interface ResolvedQuotas {
  maxOwnedDevices: number | null;
  maxRelayKbps: number | null;
  fileLimitBytes: number | null;
  maxConcurrentSessions: number | null;
  adminExempt: boolean;
}

export interface SubscriptionUsage {
  boundDevices: number;
  activeSessions: number;
}

export interface UserSubscriptionDetail {
  effectivePlan: SubscriptionPlanRecord;
  assignment: UserSubscriptionRecord | null;
  status: string;
  adminExempt: boolean;
  resolvedQuotas: ResolvedQuotas;
  usage: SubscriptionUsage;
  events: SubscriptionEventEntry[];
}

export interface OverviewPlanItem {
  planId: string;
  planName: string;
  badge: string;
  isDefault: boolean;
  activeSubscribers: number;
  effectiveUsers: number;
}

export interface CreatePlanPayload {
  slug?: string;
  name: string;
  description?: string;
  badge?: string;
  priceCents?: number;
  currency?: string;
  billingPeriod?: BillingPeriod;
  durationDays?: number | null;
  maxOwnedDevices?: number | null;
  maxRelayKbps?: number | null;
  fileLimitMode?: FileLimitMode;
  fileLimitBytes?: number | null;
  maxConcurrentSessions?: number | null;
  features?: PlanFeatureItem[];
  sortOrder?: number;
  enabled?: boolean;
  isDefault?: boolean;
}

export interface UpdatePlanPayload {
  slug?: string;
  name?: string;
  description?: string;
  badge?: string;
  priceCents?: number;
  currency?: string;
  billingPeriod?: BillingPeriod;
  durationDays?: number | null;
  maxOwnedDevices?: number | null;
  maxRelayKbps?: number | null;
  fileLimitMode?: FileLimitMode;
  fileLimitBytes?: number | null;
  maxConcurrentSessions?: number | null;
  features?: PlanFeatureItem[];
  sortOrder?: number;
  enabled?: boolean;
  isDefault?: boolean;
}

export interface AssignSubscriptionPayload {
  planId: string;
  mode?: "assign" | "renew";
  durationDays?: number | null;
  expiresAt?: number | null;
  permanent?: boolean;
  note?: string;
}

export type TicketCategory =
  | "connection"
  | "display_input"
  | "account_billing"
  | "feature"
  | "other";

export type TicketStatus =
  | "open"
  | "in_progress"
  | "waiting_user"
  | "resolved"
  | "closed";

export type TicketPriority = "low" | "normal" | "high" | "urgent";

export interface TicketAttachmentInput {
  filename?: string;
  mimeType?: string;
  dataBase64: string;
}

export interface TicketAttachmentView {
  id: string;
  filename: string;
  mimeType: string;
  sizeBytes: number;
  createdAt: number;
}

export interface TicketMessageView {
  id: string;
  ticketId: string;
  senderId: string | null;
  senderRole: string;
  senderName: string;
  body: string;
  isInternal: boolean;
  createdAt: number;
  attachments: TicketAttachmentView[];
}

export interface TicketSummary {
  id: string;
  ticketNo: number;
  category: TicketCategory | string;
  status: TicketStatus | string;
  priority: TicketPriority | string;
  subject: string;
  clientPlatform: string;
  clientVersion: string;
  clientOs: string;
  hasDiagnostics: boolean;
  lastMessageAt: number;
  lastMessagePreview: string;
  lastReplyBy: string;
  userUnread: number;
  closedAt: number | null;
  createdAt: number;
  updatedAt: number;
}

export interface TicketDetail extends TicketSummary {
  diagnosticsJson: string;
  diagnosticsLog: string;
  messages: TicketMessageView[];
}

export interface TicketListResponse {
  tickets: TicketSummary[];
  total: number;
  unreadCount: number;
  openCount: number;
}

export interface TicketUnreadSummary {
  unreadCount: number;
  openCount: number;
}

export interface TicketReplyResponse {
  ticket: TicketSummary;
  message: TicketMessageView;
}

export interface TicketStats {
  open: number;
  inProgress: number;
  waitingUser: number;
  resolved: number;
  closed: number;
  unread: number;
  active: number;
}

export interface AdminTicketSummary {
  id: string;
  ticketNo: number;
  userId: string;
  username: string;
  displayName: string;
  email: string;
  planName: string;
  planBadge: string;
  category: TicketCategory | string;
  status: TicketStatus | string;
  priority: TicketPriority | string;
  subject: string;
  clientPlatform: string;
  clientVersion: string;
  clientOs: string;
  hasDiagnostics: boolean;
  lastMessageAt: number;
  lastMessagePreview: string;
  lastReplyBy: string;
  userUnread: number;
  adminUnread: number;
  closedAt: number | null;
  closedBy: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface AdminTicketDetail extends AdminTicketSummary {
  diagnosticsJson: string;
  diagnosticsLog: string;
  messages: TicketMessageView[];
}

export interface AdminTicketListResponse {
  tickets: AdminTicketSummary[];
  total: number;
  stats: TicketStats;
}

export interface AdminTicketReplyResponse {
  ticket: AdminTicketSummary;
  message: TicketMessageView;
  stats: TicketStats;
}

export interface UserTicketsQuery {
  status?: string;
  q?: string;
  limit?: number;
  offset?: number;
}

export interface CreateMyTicketPayload {
  category: TicketCategory;
  subject: string;
  body: string;
  clientPlatform?: string;
  clientVersion?: string;
  clientOs?: string;
  attachments?: TicketAttachmentInput[];
  lang?: string;
}

export interface ReplyMyTicketPayload {
  body: string;
  attachments?: TicketAttachmentInput[];
  lang?: string;
}

export interface AdminTicketsQuery {
  status?: string;
  category?: string;
  priority?: string;
  unreadOnly?: boolean;
  q?: string;
  limit?: number;
  offset?: number;
}

export interface AdminReplyTicketPayload {
  body: string;
  isInternal?: boolean;
  status?: TicketStatus;
  attachments?: TicketAttachmentInput[];
  lang?: string;
}

export interface AdminUpdateTicketPayload {
  status?: TicketStatus;
  priority?: TicketPriority;
  category?: TicketCategory;
}
