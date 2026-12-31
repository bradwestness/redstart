/** Core strongly-typed domain model for Redstart's vanilla TypeScript Web UI. */
import type { GitStatusSummary } from '@rs/git_visuals';

export type { GitStatusSummary };

export type JsonValue = string | number | boolean | null | JsonValue[] | {
  [key: string]: JsonValue;
};
export type JsonObject = { [key: string]: JsonValue | undefined };
export interface DiffFileBoundary {
  path: string;
  oldPath: string | null;
}
export type DiffLineRole = 'hunk' | 'meta' | 'add' | 'del' | '';
export interface ParsedDiffFile {
  path: string;
  oldPath: string | null;
  badge: string;
  added: number;
  removed: number;
  lines: string[];
  lineIndices: number[];
}
export interface SemanticHighlight {
  language: string;
  lines: number[][][];
  intraline?: number[][][];
  folds?: number[][];
}
export interface AgentDescriptor {
  id: string;
  label?: string;
  name?: string;
  binary?: string;
  available?: boolean;
  remote_host_id?: string;
  remote_host_name?: string;
  remote_agent_id?: string;
}
export interface SessionRecord {
  sessionId: string;
  id?: string;
  title?: string | null;
  cwd?: string | null;
  agentId?: string | null;
  updatedAt?: string | number | null;
  updated_at?: string | number | null;
  createdAt?: string | number | null;
  created_at?: string | number | null;
  sessionRole?: string | null;
  parentSessionId?: string | null;
  liveState?: string | null;
  messageCount?: number | null;
  revisionCount?: number | null;
}

import type { SessionMetaRecord } from '@rs/session_badges';
import type { UserAttachment } from '@rs/user_attachments';
export type { SessionMetaRecord, UserAttachment };
export interface ConfigOptionChoice {
  value: string;
  name: string;
  description?: string;
}
export interface ConfigOptionGroup {
  group: string;
  name?: string;
  options: ConfigOptionChoice[];
}
export interface ConfigOption {
  id: string;
  configId?: string;
  name?: string;
  category?: string;
  currentValue?: string | boolean | null;
  options?: Array<ConfigOptionChoice | ConfigOptionGroup>;
  _meta?: Record<string, { available?: boolean; chipPrefix?: string } | undefined>;
}

export interface RateLimitInfo {
  label: string | null;
  status: string | null;
  utilization: number | null;
  resetsAt: string | null;
}

export interface SessionUsage {
  used: number;
  hasUsed: boolean;
  max: number;
  inputTokens: number | null;
  outputTokens: number | null;
  thoughtTokens: number | null;
  cachedReadTokens: number | null;
  cachedWriteTokens: number | null;
  costAmount: number | null;
  costCurrency: string | null;
  rateLimit: RateLimitInfo | null;
}

export interface PlanStep {
  content: string;
  title?: string;
  status: string;
  priority?: string;
}

export interface PermissionOption {
  optionId: string;
  name: string;
  kind?: string;
}
export interface AskQuestionOption {
  label: string;
  description?: string;
}
export interface AskQuestionItem {
  question: string;
  header?: string;
  multiSelect?: boolean;
  options: AskQuestionOption[];
}
export interface ElicitationOption {
  value: string;
  rawValue: unknown;
  label: string;
  description: string;
}
export interface ElicitationField {
  name: string;
  title: string;
  description: string;
  fieldType: string;
  required: boolean;
  options: ElicitationOption[];
  defaultValue: unknown;
}

export interface ToolUiCard {
  hideFromTimeline?: boolean;
  cardType?: string;
  kind?: string;
  title?: string;
  subtitle?: string;
  body?: string;
  summary?: string;
  badge?: string;
  pills?: string[];
  status?: string;
  items?: Array<{ label?: string; value?: string; status?: string }>;
  steps?: Array<{ content: string; status: string }>;
}

export interface UserTimelineItem {
  type: 'user';
  body: string;
  attachments?: UserAttachment[];
  images?: PendingImage[];
  files?: PendingFile[];
  _optimisticId?: number;
  _steered?: boolean;
  _dispatchToken?: number;
  _fromUserChunk?: boolean;
  _echoTextCursor?: number;
  _echoAttCount?: number;
}

export interface AgentTimelineItem {
  type: 'agent';
  thought: string;
  body: string;
  _chunks?: string[];
  _thoughtChunks?: string[];
}

export interface ToolTimelineItem {
  type: 'tool';
  toolCallId: string;
  title: string;
  kind: string;
  status: string;
  detail: string;
  rawObj?: Record<string, unknown> | null;
  uiCard?: ToolUiCard | null;
}

export interface SubagentTimelineItem {
  type: 'subagent';
  subagentId: string;
  role: string;
  agentType: string;
  model: string;
  status: string;
  summary: string;
  toolCount: number;
}

export interface PermissionTimelineItem {
  type: 'permission';
  sessionId: string | null;
  requestId: string | number;
  title: string;
  toolKind?: string;
  detail?: string;
  options: PermissionOption[];
  questions: AskQuestionItem[];
  resolved?: string | null;
}

export interface ElicitationTimelineItem {
  type: 'elicitation';
  sessionId: string | null;
  requestId: string | number;
  mode: 'form' | 'url';
  message: string;
  elicitationId: string | null;
  url: string | null;
  fields: ElicitationField[];
  resolved: string | null;
}

export interface AuthRequiredTimelineItem {
  type: 'auth_required';
  id: string;
  message: string;
  methods: AuthMethodInfo[];
  errorNote?: string;
  resolved?: string | null;
}

export type DividerTimelineItem = { type: 'divider'; label: string };
export type SharedMediaTimelineItem = {
  type: 'shared_media';
  id: string;
  cwd: string;
  path: string;
  filename: string;
  label: string;
};
export type TimelineItem =
  | UserTimelineItem
  | AgentTimelineItem
  | ToolTimelineItem
  | SubagentTimelineItem
  | PermissionTimelineItem
  | ElicitationTimelineItem
  | AuthRequiredTimelineItem
  | DividerTimelineItem
  | SharedMediaTimelineItem;

export interface PendingImage {
  name: string;
  mimeType: string;
  data: string;
  size?: number;
  isAudio?: boolean;
}

export interface PendingFile {
  name: string;
  kind?: string;
  path?: string;
  serverPath?: string;
  mimeType?: string;
  data?: string;
  text?: string;
  content?: string;
  size?: number;
  uploading?: boolean;
  error?: string;
  uploadedPath?: string;
}

export interface QueuedPrompt {
  id: string;
  text: string;
  displayLabel?: string;
  attachmentCount?: number;
  images?: PendingImage[];
  files?: PendingFile[];
  blocks?: Record<string, unknown>[];
  createdAt?: number;
  _enqueueing?: boolean;
  _sendNowRequested?: boolean;
  _cancelled?: boolean;
  _persisted?: boolean;
}

export interface SessionDraft {
  text: string;
  images: PendingImage[];
  files: PendingFile[];
  agentId?: string | null;
}

export interface SessionCacheEntry {
  items: TimelineItem[];
  planSteps: PlanStep[];
  configOptions: ConfigOption[];
  usage: SessionUsage | null;
  scrollTop: number;
  scrollAnchor?: { key: string; groupKey: string | null; offset: number } | null;
  isPinnedToBottom: boolean;
  expandedDetails: string[];
  expandedTopLevelDetails: string[];
}

export interface ActiveTurnInfo {
  session_id: string;
  label: string;
  agent_id: string | null;
  started_at?: number;
}

export interface SlashCommandEntry {
  name: string;
  description?: string;
  input?: { hint?: string };
  local?: boolean;
}

export interface AuthMethodInfo {
  id: string;
  name: string;
  description: string;
}

export interface AuthCapabilities {
  supportsLogout: boolean;
  methods: AuthMethodInfo[];
}

export interface ServerHandshake {
  serverVersion: string | null;
  apiVersion: number;
  minClientApiVersion: number;
  legacyUnversioned: boolean;
  softVersionDrift?: boolean;
  hardIncompatible: boolean;
  hostOs: string | null;
  hostId?: string | null;
  hostName?: string | null;
  tailnetDnsName?: string | null;
  capabilities: string[];
}

export interface SavedClientState {
  active_agent_id: string | null;
  active_session_id: string | null;
  active_cwd: string | null;
  busy_send_mode?: string | null;
  last_sessions_by_agent: Record<string, string>;
}

export interface DirListing {
  current_dir: string;
  parent_dir: string | null;
  entries: Array<{ path: string }>;
}

export interface RpcPendingEntry {
  resolve: (value: unknown) => void;
  reject: (reason: Error) => void;
  sessionId: string | null;
}

export interface RpcErrorLike {
  message?: string;
  code?: number;
  data?: string | { details?: string; message?: string; reason?: string };
}

export interface PendingInteractiveIdSnapshot {
  perms: Set<string | number>;
  elicits: Set<string | number>;
}

export interface ToolMediaTarget {
  fileName: string;
  ext: string;
  mime: string;
  kind: 'image' | 'audio' | 'video';
  cacheKey: string;
  candidates: Array<[string, string]>;
}

export interface ResolvedWorkspaceMedia {
  key: string;
  mediaKind: 'image' | 'svg' | 'audio' | 'video';
  mime: string;
  badge: string;
  fileName: string;
  fetchCwd: string;
  fetchPath: string;
}

export interface VoicePrefs {
  enterToSend: boolean;
  pttAutoSend: boolean;
  voiceReplies: boolean;
  conciseMode: boolean;
  pttRawAudio: boolean;
  ttsVoice: string;
  ttsRate: number;
  browserNotifications: boolean;
  busySendMode: 'queue' | 'interrupt';
  autoArchiveDays: '0' | '7' | '14' | '30';
}

export interface WebState {
  cwd: string;
  agents: AgentDescriptor[];
  activeAgentId: string | null;
  sessions: SessionRecord[];
  meta: Record<string, SessionMetaRecord>;
  searchSnippets: Record<string, string>;
  filter: string;
  searchQuery: string;
  sessionId: string | null;
  configOptions: ConfigOption[];
  openConfigId: string | null;
  usage: SessionUsage | null;
  replayUsage: SessionUsage | null;
  usagePopoverOpen: boolean;
  agentTier: string | null;
  items: TimelineItem[];
  replayBuffer: TimelineItem[] | null;
  replayPlanSteps: PlanStep[] | null;
  replayConfigOptions: ConfigOption[] | null;
  sessionCache: Map<string, SessionCacheEntry>;
  inspectorScroll: Record<string, number>;
  inspectorPanelSigs: Record<string, string>;
  planSteps: PlanStep[];
  planExpanded: boolean;
  planVisibleOverride: boolean | null;
  isGenerating: boolean;
  activityLabel: string | null;
  pendingImages: PendingImage[];
  pendingFiles: PendingFile[];
  promptQueues: Map<string, QueuedPrompt[]>;
  drafts: Map<string, SessionDraft>;
  expandedDetails: Set<string>;
  expandedTopLevelDetails: Set<string>;
  isPinnedToBottom: boolean;
  autoScrollingUntil: number;
  unseenUpdates: number;
  inspectorTab: string;
  gitStatus: GitStatusSummary | null;
  wsFiles: string[];
  wsFilesCwd: string;
  wsFileQuery: string;
  wsFileSearchTimer?: ReturnType<typeof setTimeout> | null;
  wsExpandedDirs: Set<string>;
  wsNestedChildren: Record<string, string[]>;
  wsExpandedNestedFiles: Set<string>;
  wsCollapsedNestedFiles: Set<string>;
  wsCompactFolders: boolean;
  wsNestedExpandDefault: boolean;
  wsExcludedCount: number;
  wsIncludeExcluded: boolean;
  gitHistory: unknown;
  historyPath: string | null;
  historyIncludeCheckpoints?: boolean;
  hostStats: unknown;
  hostWindow?: string | null;
  slashCommands: SlashCommandEntry[];
  dirListing: DirListing | null;
  recentOrder: Map<string, number>;
  activeTurns: Map<string, ActiveTurnInfo>;
  localPromptSessions: Map<string, number>;
  promptDispatchSeq: number;
  loadingSessions: Map<string, number>;
  pendingPermissions: Map<string, PermissionTimelineItem[]>;
  pendingElicitations: Map<string, ElicitationTimelineItem[]>;
  resolvedInteractiveIds: Set<string>;
  authCaps: AuthCapabilities | null;
  serverHandshake: ServerHandshake | null;
  compatBannerDismissedKey: string | null;
  serverUpdateBusy: boolean;
  serverUpdateAvailable: boolean;
  queueFetchSeq: Map<string, number>;
  activeTurnsTimer: ReturnType<typeof setTimeout> | null;
  clearedActiveTurnsAt: Map<string, number>;
  lastActiveTurnsSig: string;
  openSessionPromise: Promise<unknown> | null;
  reconnectSendPromise: Promise<boolean> | null;
  reconnectSendTarget?: { agent: string | null; sessionId: string | null } | null;
  ws: WebSocket | null;
  rpcId: number;
  pendingRpc: Map<number, RpcPendingEntry>;
  isReplaying: boolean;
  renderRaf: number | null;
  savedState: SavedClientState;
}
